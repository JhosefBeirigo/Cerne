//! Provedores nativos **WebDAV** (Koofr, InfiniCLOUD, Nextcloud, Disroot) e
//! **S3-compatível** (Cloudflare R2, Backblaze B2, MinIO) em Rust puro (sem SDKs pesados).
//!
//! Invariantes:
//! - Todos os comandos de rede rodam em `spawn_blocking` (nunca bloqueiam a main thread da UI).
//! - Exige `https://` (permite `http://` apenas em loopback para testes locais).
//! - Credenciais ficam somente no keyring nativo — nunca em `library.db`.
//! - Leituras locais usam `open_readonly_safe` (`O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`) com teto.
//! - Caminhos remotos usam `{id}-{filename}` para evitar colisão entre pastas distintas.
//! - Zero código `unsafe` (HMAC-SHA256 RFC 2104 puro sobre `sha2::Sha256`).

use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Method;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::reading_sync;
use crate::{AppState, kwallet, open_readonly_safe};

const WEBDAV_KWALLET_ENTRY: &str = "webdav-credentials";
const WEBDAV_SECRET_ACCOUNT: &str = "webdav-sync";
const WEBDAV_SECRET_LABEL: &str = "Cerne — WebDAV Sync";
const S3_KWALLET_ENTRY: &str = "s3-credentials";
const S3_SECRET_ACCOUNT: &str = "s3-sync";
const S3_SECRET_LABEL: &str = "Cerne — S3 Sync";

const HTTP_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;

static WEBDAV_SYNC_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static S3_SYNC_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct SyncGuard(&'static std::sync::atomic::AtomicBool);
impl Drop for SyncGuard {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::Release);
    }
}

fn try_acquire_sync(flag: &'static std::sync::atomic::AtomicBool) -> Result<SyncGuard, String> {
    if flag
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_err()
    {
        return Err("já existe uma sincronização em andamento".to_string());
    }
    Ok(SyncGuard(flag))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct WebDavCreds {
    url: String,
    username: String,
    password: String,
}

impl Drop for WebDavCreds {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct S3Creds {
    endpoint: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
}

impl Drop for S3Creds {
    fn drop(&mut self) {
        self.access_key.zeroize();
        self.secret_key.zeroize();
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatusDto {
    pub connected: bool,
    pub endpoint: String,
    pub account: String,
    pub region: Option<String>,
    pub keyring_available: bool,
    pub keyring_backend: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudSyncReportDto {
    pub uploaded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub progress_updated: usize,
    pub last_error: Option<String>,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncProgressEvent {
    pub provider: String,
    pub phase: String,
    pub current: usize,
    pub total: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub filename: String,
    pub done: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn emit_sync_progress(
    app: &AppHandle,
    provider: &str,
    phase: &str,
    current: usize,
    total: usize,
    succeeded: usize,
    skipped: usize,
    failed: usize,
    filename: &str,
    done: bool,
) {
    let _ = app.emit(
        "sync-progress",
        SyncProgressEvent {
            provider: provider.to_string(),
            phase: phase.to_string(),
            current,
            total,
            succeeded,
            skipped,
            failed,
            filename: filename.to_string(),
            done,
        },
    );
}

fn validate_endpoint_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|_| "URL inválida".to_string())?;
    let host = parsed.host_str().unwrap_or("");
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]");
    if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_loopback) {
        return Err("URL deve usar https:// (http:// permitido apenas em localhost)".to_string());
    }
    if host.is_empty()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err("URL inválida ou com credenciais/query/fragmento".to_string());
    }
    Ok(parsed)
}

fn validate_region(raw: &str) -> Result<String, String> {
    let clean = raw.trim().to_ascii_lowercase();
    if clean.is_empty() {
        return Ok("auto".to_string());
    }
    if clean.len() > 32
        || !clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("Região S3 inválida (use apenas a-z, 0-9 e '-')".to_string());
    }
    Ok(clean)
}

fn validate_bucket_name(raw: &str) -> Result<String, String> {
    let clean = raw.trim().trim_matches('/').to_string();
    if clean.is_empty() || clean.len() > 63 {
        return Err("Nome de bucket inválido (1–63 caracteres)".to_string());
    }
    if clean.contains("..")
        || !clean
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err("Nome de bucket deve usar apenas a-z, 0-9, '-' e '.'".to_string());
    }
    Ok(clean)
}

fn remote_object_name(id: &str, filename: &str) -> String {
    let safe_id = urlencoding_path_segment(id);
    let safe_name = urlencoding_path_segment(filename);
    format!("{safe_id}-{safe_name}")
}

fn ensure_webdav_collection(
    client: &Client,
    url: &str,
    username: &str,
    password: &str,
) -> Result<(), String> {
    let mkcol = Method::from_bytes(b"MKCOL").map_err(|_| "método inválido".to_string())?;
    let resp = client
        .request(mkcol, url)
        .basic_auth(username, Some(password))
        .send()
        .map_err(|_| "falha ao criar pasta remota WebDAV".to_string())?;
    let code = resp.status().as_u16();
    if matches!(code, 200 | 201 | 204 | 405) {
        Ok(())
    } else {
        Err(format!(
            "Servidor WebDAV não permitiu criar pasta remota (HTTP {code})"
        ))
    }
}

fn open_local_file_for_stream(path: &Path) -> Option<(std::fs::File, u64)> {
    let file = open_readonly_safe(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_UPLOAD_BYTES {
        return None;
    }
    Some((file, meta.len()))
}

fn s3_is_aws_virtual_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "s3.amazonaws.com" || (h.starts_with("s3.") && h.ends_with(".amazonaws.com"))
}

fn build_client() -> Result<Client, String> {
    Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("Cerne/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "falha ao inicializar cliente HTTP".to_string())
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = Sha256::digest(key);
        k[..32].copy_from_slice(&hashed);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    hex_lower(&Sha256::digest(data))
}

/// Converte timestamp Unix em `(YYYYMMDD, YYYYMMDDTHHMMSSZ)` sem crate externa (algoritmo civil de Howard Hinnant).
fn utc_sigv4_timestamps() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;
    let date = format!("{year:04}{m:02}{d:02}");
    let datetime = format!("{date}T{hour:02}{min:02}{sec:02}Z");
    (date, datetime)
}

fn s3_sign_headers_hash(
    creds: &S3Creds,
    method: &str,
    host: &str,
    canonical_uri: &str,
    payload_hash: &str,
) -> (String, String, String) {
    let (date, amz_date) = utc_sigv4_timestamps();
    let canonical_headers =
        format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n");
    let signed_headers = "host;x-amz-content-sha256;x-amz-date";
    let canonical_request = format!(
        "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date}/{}/s3/aws4_request", creds.region);
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let secret_prefixed = Zeroizing::new(format!("AWS4{}", creds.secret_key));
    let k_date = Zeroizing::new(hmac_sha256(secret_prefixed.as_bytes(), date.as_bytes()));
    let k_region = Zeroizing::new(hmac_sha256(k_date.as_ref(), creds.region.as_bytes()));
    let k_service = Zeroizing::new(hmac_sha256(k_region.as_ref(), b"s3"));
    let k_signing = Zeroizing::new(hmac_sha256(k_service.as_ref(), b"aws4_request"));
    let sig = hex_lower(&hmac_sha256(k_signing.as_ref(), string_to_sign.as_bytes()));
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={sig}",
        creds.access_key
    );
    (amz_date, payload_hash.to_string(), auth)
}

fn s3_sign_headers(
    creds: &S3Creds,
    method: &str,
    host: &str,
    canonical_uri: &str,
    payload: &[u8],
) -> (String, String, String) {
    let payload_hash = sha256_hex(payload);
    s3_sign_headers_hash(creds, method, host, canonical_uri, &payload_hash)
}

fn load_webdav_creds() -> Option<WebDavCreds> {
    let raw = kwallet::load_named_secret(WEBDAV_KWALLET_ENTRY, WEBDAV_SECRET_ACCOUNT)
        .ok()
        .flatten()?;
    serde_json::from_str::<WebDavCreds>(&raw).ok()
}

fn load_s3_creds() -> Option<S3Creds> {
    let raw = kwallet::load_named_secret(S3_KWALLET_ENTRY, S3_SECRET_ACCOUNT)
        .ok()
        .flatten()?;
    serde_json::from_str::<S3Creds>(&raw).ok()
}

fn urlencoding_path_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

#[tauri::command]
pub async fn webdav_status() -> Result<ProviderStatusDto, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let (backend, _) = kwallet::detect_backend();
        match load_webdav_creds() {
            Some(c) => ProviderStatusDto {
                connected: true,
                endpoint: c.url.clone(),
                account: c.username.clone(),
                region: None,
                keyring_available: backend.is_available(),
                keyring_backend: backend.as_label().to_string(),
            },
            None => ProviderStatusDto {
                connected: false,
                endpoint: String::new(),
                account: String::new(),
                region: None,
                keyring_available: backend.is_available(),
                keyring_backend: backend.as_label().to_string(),
            },
        }
    })
    .await
    .map_err(|_| "consulta WebDAV cancelada".to_string())
}

#[tauri::command]
pub async fn webdav_connect(
    url: String,
    username: String,
    password: String,
) -> Result<ProviderStatusDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let parsed = validate_endpoint_url(&url)?;
        let user = username.trim().to_string();
        if user.is_empty() || password.is_empty() {
            return Err("Usuário e senha de app são obrigatórios".to_string());
        }
        let (detected, _) = kwallet::detect_backend();
        if !detected.is_available() {
            return Err(detected.as_label().to_string());
        }
        let clean_url = parsed.as_str().trim_end_matches('/').to_string();
        let client = build_client()?;
        let propfind =
            Method::from_bytes(b"PROPFIND").map_err(|_| "método inválido".to_string())?;
        let resp = client
            .request(propfind, format!("{clean_url}/"))
            .header("Depth", "0")
            .basic_auth(&user, Some(&password))
            .send()
            .map_err(|_| "falha ao conectar ao servidor WebDAV".to_string())?;
        if !resp.status().is_success() && resp.status().as_u16() != 207 {
            return Err(format!(
                "Servidor WebDAV recusou a conexão (HTTP {})",
                resp.status().as_u16()
            ));
        }
        ensure_webdav_collection(&client, &format!("{clean_url}/Cerne/"), &user, &password)?;
        let creds = WebDavCreds {
            url: clean_url.clone(),
            username: user.clone(),
            password,
        };
        let serialized = Zeroizing::new(
            serde_json::to_string(&creds).map_err(|_| "falha ao serializar".to_string())?,
        );
        let backend = kwallet::store_named_secret_labeled(
            WEBDAV_KWALLET_ENTRY,
            WEBDAV_SECRET_ACCOUNT,
            WEBDAV_SECRET_LABEL,
            &serialized,
        )?;
        Ok(ProviderStatusDto {
            connected: true,
            endpoint: clean_url,
            account: user,
            region: None,
            keyring_available: true,
            keyring_backend: backend.as_label().to_string(),
        })
    })
    .await
    .map_err(|_| "tarefa WebDAV cancelada".to_string())?
}

#[tauri::command]
pub async fn webdav_disconnect() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        kwallet::delete_named_secret(WEBDAV_KWALLET_ENTRY, WEBDAV_SECRET_ACCOUNT)
    })
    .await
    .map_err(|_| "desconexão WebDAV cancelada".to_string())?
}

#[tauri::command]
pub async fn webdav_sync_now(app: AppHandle) -> Result<CloudSyncReportDto, String> {
    let guard = try_acquire_sync(&WEBDAV_SYNC_ACTIVE)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        emit_sync_progress(&app, "WebDAV", "preparing", 0, 0, 0, 0, 0, "", false);
        let state = app.state::<AppState>();
        let creds = match load_webdav_creds() {
            Some(c) => c,
            None => {
                emit_sync_progress(&app, "WebDAV", "error", 0, 0, 0, 0, 1, "", true);
                return Err("WebDAV não conectado".to_string());
            }
        };
        let client = build_client()?;
        if let Err(e) = ensure_webdav_collection(
            &client,
            &format!("{}/Cerne/", creds.url),
            &creds.username,
            &creds.password,
        ) {
            emit_sync_progress(&app, "WebDAV", "error", 0, 0, 0, 0, 1, "", true);
            return Err(e);
        }
        if let Err(e) = ensure_webdav_collection(
            &client,
            &format!("{}/Cerne/public/", creds.url),
            &creds.username,
            &creds.password,
        ) {
            emit_sync_progress(&app, "WebDAV", "error", 0, 0, 0, 0, 1, "", true);
            return Err(e);
        }
        let files = {
            let db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            db.list_active_files()
                .map_err(|_| "falha ao listar arquivos".to_string())?
        };
        let total = files.len();
        emit_sync_progress(&app, "WebDAV", "preparing", 0, total, 0, 0, 0, "", false);
        let mut uploaded = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut last_error: Option<String> = None;
        for (idx, f) in files.into_iter().enumerate() {
            emit_sync_progress(
                &app,
                "WebDAV",
                "uploading",
                idx,
                total,
                uploaded,
                skipped,
                failed,
                &f.filename,
                false,
            );
            let Ok(path) = crate::safe_local_file_path(&state.data_dir, &f.id) else {
                skipped += 1;
                last_error.get_or_insert_with(|| format!("caminho inválido em {}", f.filename));
                continue;
            };
            let Some((file, len)) = open_local_file_for_stream(&path) else {
                skipped += 1;
                last_error.get_or_insert_with(|| {
                    format!("ignorado (>64 MiB ou ilegível): {}", f.filename)
                });
                continue;
            };
            let remote_name = remote_object_name(&f.id, &f.filename);
            let target = format!("{}/Cerne/public/{remote_name}", creds.url);
            match client
                .put(&target)
                .basic_auth(&creds.username, Some(&creds.password))
                .header("Content-Type", &f.mime_type)
                .body(reqwest::blocking::Body::sized(file, len))
                .send()
            {
                Ok(r) if r.status().is_success() => uploaded += 1,
                Ok(r) => {
                    failed += 1;
                    last_error = Some(format!("HTTP {} em {}", r.status().as_u16(), f.filename));
                }
                Err(_) => {
                    failed += 1;
                    last_error = Some(format!("falha de rede em {}", f.filename));
                }
            }
            emit_sync_progress(
                &app,
                "WebDAV",
                "uploading",
                idx + 1,
                total,
                uploaded,
                skipped,
                failed,
                &f.filename,
                false,
            );
        }
        let mut progress_updated = 0usize;
        if ensure_webdav_collection(
            &client,
            &format!("{}/Cerne/.meta/", creds.url),
            &creds.username,
            &creds.password,
        )
        .is_ok()
        {
            let state_url = format!("{}/Cerne/.meta/reading_state.json", creds.url);
            if let Ok(resp) = client
                .get(&state_url)
                .basic_auth(&creds.username, Some(&creds.password))
                .send()
            {
                if resp.status().is_success() {
                    if let Ok(bytes) = resp.bytes() {
                        if let Some(remote_state) = reading_sync::parse_reading_state_bytes(&bytes)
                        {
                            if let Ok(mut db) = state.db.lock() {
                                progress_updated = reading_sync::merge_remote_reading_states(
                                    &mut db,
                                    &[remote_state],
                                )
                                .unwrap_or(0);
                            }
                        }
                    }
                }
            }
            if let Ok(mut db) = state.db.lock() {
                if let Ok(local_state) = reading_sync::build_local_reading_state(&mut db) {
                    if let Ok(encoded) = serde_json::to_vec(&local_state) {
                        let _ = client
                            .put(&state_url)
                            .basic_auth(&creds.username, Some(&creds.password))
                            .header("Content-Type", "application/json")
                            .body(encoded)
                            .send();
                    }
                }
            }
        }
        emit_sync_progress(
            &app, "WebDAV", "done", total, total, uploaded, skipped, failed, "", true,
        );
        Ok(CloudSyncReportDto {
            uploaded,
            skipped,
            failed,
            progress_updated,
            last_error,
            provider: "WebDAV".to_string(),
        })
    })
    .await
    .map_err(|_| "sincronização WebDAV cancelada".to_string())?
}

#[tauri::command]
pub async fn s3_status() -> Result<ProviderStatusDto, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let (backend, _) = kwallet::detect_backend();
        match load_s3_creds() {
            Some(c) => ProviderStatusDto {
                connected: true,
                endpoint: c.endpoint.clone(),
                account: c.bucket.clone(),
                region: Some(c.region.clone()),
                keyring_available: backend.is_available(),
                keyring_backend: backend.as_label().to_string(),
            },
            None => ProviderStatusDto {
                connected: false,
                endpoint: String::new(),
                account: String::new(),
                region: Some("auto".to_string()),
                keyring_available: backend.is_available(),
                keyring_backend: backend.as_label().to_string(),
            },
        }
    })
    .await
    .map_err(|_| "consulta S3 cancelada".to_string())
}

#[tauri::command]
pub async fn s3_connect(
    endpoint: String,
    bucket: String,
    region: Option<String>,
    access_key: String,
    secret_key: String,
) -> Result<ProviderStatusDto, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let parsed = validate_endpoint_url(&endpoint)?;
        let host = parsed
            .host_str()
            .ok_or_else(|| "endpoint sem host".to_string())?
            .to_string();
        let host_with_port = match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let clean_bucket = validate_bucket_name(&bucket)?;
        let final_region = validate_region(region.as_deref().unwrap_or("auto"))?;
        let ak = access_key.trim().to_string();
        if ak.is_empty() || secret_key.is_empty() {
            return Err("Access Key e Secret Key são obrigatórios".to_string());
        }
        let (detected, _) = kwallet::detect_backend();
        if !detected.is_available() {
            return Err(detected.as_label().to_string());
        }
        let endpoint_path = parsed.path().trim_end_matches('/').to_string();
        let clean_endpoint = parsed.as_str().trim_end_matches('/').to_string();
        let use_vhost = s3_is_aws_virtual_host(&host);
        let req_host = if use_vhost {
            format!("{clean_bucket}.{host_with_port}")
        } else {
            host_with_port
        };
        let canonical_uri = if use_vhost {
            if endpoint_path.is_empty() {
                "/".to_string()
            } else {
                endpoint_path.clone()
            }
        } else {
            format!("{endpoint_path}/{clean_bucket}")
        };
        let origin = format!("{}://{req_host}", parsed.scheme());
        let creds = S3Creds {
            endpoint: clean_endpoint.clone(),
            bucket: clean_bucket.clone(),
            region: final_region.clone(),
            access_key: ak,
            secret_key,
        };
        let (amz_date, payload_hash, auth) =
            s3_sign_headers(&creds, "HEAD", &req_host, &canonical_uri, &[]);
        let client = build_client()?;
        let resp = client
            .head(format!("{origin}{canonical_uri}"))
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header("Authorization", auth)
            .send()
            .map_err(|_| "falha ao conectar ao bucket S3".to_string())?;
        if !resp.status().is_success() {
            return Err(format!(
                "Servidor S3 recusou o acesso ao bucket (HTTP {})",
                resp.status().as_u16()
            ));
        }
        let serialized = Zeroizing::new(
            serde_json::to_string(&creds).map_err(|_| "falha ao serializar".to_string())?,
        );
        let backend = kwallet::store_named_secret_labeled(
            S3_KWALLET_ENTRY,
            S3_SECRET_ACCOUNT,
            S3_SECRET_LABEL,
            &serialized,
        )?;
        Ok(ProviderStatusDto {
            connected: true,
            endpoint: clean_endpoint,
            account: clean_bucket,
            region: Some(final_region),
            keyring_available: true,
            keyring_backend: backend.as_label().to_string(),
        })
    })
    .await
    .map_err(|_| "tarefa S3 cancelada".to_string())?
}

#[tauri::command]
pub async fn s3_disconnect() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        kwallet::delete_named_secret(S3_KWALLET_ENTRY, S3_SECRET_ACCOUNT)
    })
    .await
    .map_err(|_| "desconexão S3 cancelada".to_string())?
}

#[tauri::command]
pub async fn s3_sync_now(app: AppHandle) -> Result<CloudSyncReportDto, String> {
    let guard = try_acquire_sync(&S3_SYNC_ACTIVE)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let state = app.state::<AppState>();
        let creds = load_s3_creds().ok_or_else(|| "S3 não conectado".to_string())?;
        let parsed = validate_endpoint_url(&creds.endpoint)?;
        let host = parsed
            .host_str()
            .ok_or_else(|| "endpoint sem host".to_string())?
            .to_string();
        let host_with_port = match parsed.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let endpoint_path = parsed.path().trim_end_matches('/').to_string();
        let use_vhost = s3_is_aws_virtual_host(&host);
        let req_host = if use_vhost {
            format!("{}.{}", creds.bucket, host_with_port)
        } else {
            host_with_port
        };
        let origin = format!("{}://{req_host}", parsed.scheme());
        let client = build_client()?;
        let files = {
            let db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            db.list_active_files()
                .map_err(|_| "falha ao listar arquivos".to_string())?
        };
        let total = files.len();
        emit_sync_progress(&app, "S3", "preparing", 0, total, 0, 0, 0, "", false);
        let mut uploaded = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut last_error: Option<String> = None;
        for (idx, f) in files.into_iter().enumerate() {
            emit_sync_progress(
                &app,
                "S3",
                "uploading",
                idx,
                total,
                uploaded,
                skipped,
                failed,
                &f.filename,
                false,
            );
            let Ok(path) = crate::safe_local_file_path(&state.data_dir, &f.id) else {
                skipped += 1;
                last_error.get_or_insert_with(|| format!("caminho inválido em {}", f.filename));
                continue;
            };
            let Some((file, len)) = open_local_file_for_stream(&path) else {
                skipped += 1;
                last_error.get_or_insert_with(|| {
                    format!("ignorado (>64 MiB ou ilegível): {}", f.filename)
                });
                continue;
            };
            let remote_name = remote_object_name(&f.id, &f.filename);
            let canonical_uri = if use_vhost {
                format!("{endpoint_path}/Cerne/public/{remote_name}")
            } else {
                format!(
                    "{endpoint_path}/{}/Cerne/public/{remote_name}",
                    creds.bucket
                )
            };
            let (amz_date, payload_hash, auth) =
                s3_sign_headers_hash(&creds, "PUT", &req_host, &canonical_uri, "UNSIGNED-PAYLOAD");
            match client
                .put(format!("{origin}{canonical_uri}"))
                .header("x-amz-date", amz_date)
                .header("x-amz-content-sha256", payload_hash)
                .header("Authorization", auth)
                .header("Content-Type", &f.mime_type)
                .body(reqwest::blocking::Body::sized(file, len))
                .send()
            {
                Ok(r) if r.status().is_success() => uploaded += 1,
                Ok(r) => {
                    failed += 1;
                    last_error = Some(format!("HTTP {} em {}", r.status().as_u16(), f.filename));
                }
                Err(_) => {
                    failed += 1;
                    last_error = Some(format!("falha de rede em {}", f.filename));
                }
            }
            emit_sync_progress(
                &app,
                "S3",
                "uploading",
                idx + 1,
                total,
                uploaded,
                skipped,
                failed,
                &f.filename,
                false,
            );
        }
        let mut progress_updated = 0usize;
        let state_uri = if use_vhost {
            format!("{endpoint_path}/Cerne/.meta/reading_state.json")
        } else {
            format!(
                "{endpoint_path}/{}/Cerne/.meta/reading_state.json",
                creds.bucket
            )
        };
        let (get_date, get_hash, get_auth) =
            s3_sign_headers(&creds, "GET", &req_host, &state_uri, &[]);
        if let Ok(resp) = client
            .get(format!("{origin}{state_uri}"))
            .header("x-amz-date", get_date)
            .header("x-amz-content-sha256", get_hash)
            .header("Authorization", get_auth)
            .send()
        {
            if resp.status().is_success() {
                if let Ok(bytes) = resp.bytes() {
                    if let Some(remote_state) = reading_sync::parse_reading_state_bytes(&bytes) {
                        if let Ok(mut db) = state.db.lock() {
                            progress_updated = reading_sync::merge_remote_reading_states(
                                &mut db,
                                &[remote_state],
                            )
                            .unwrap_or(0);
                        }
                    }
                }
            }
        }
        if let Ok(mut db) = state.db.lock() {
            if let Ok(local_state) = reading_sync::build_local_reading_state(&mut db) {
                if let Ok(encoded) = serde_json::to_vec(&local_state) {
                    let (put_date, put_hash, put_auth) =
                        s3_sign_headers(&creds, "PUT", &req_host, &state_uri, &encoded);
                    let _ = client
                        .put(format!("{origin}{state_uri}"))
                        .header("x-amz-date", put_date)
                        .header("x-amz-content-sha256", put_hash)
                        .header("Authorization", put_auth)
                        .header("Content-Type", "application/json")
                        .body(encoded)
                        .send();
                }
            }
        }
        emit_sync_progress(
            &app, "S3", "done", total, total, uploaded, skipped, failed, "", true,
        );
        Ok(CloudSyncReportDto {
            uploaded,
            skipped,
            failed,
            progress_updated,
            last_error,
            provider: "S3".to_string(),
        })
    })
    .await
    .map_err(|_| "sincronização S3 cancelada".to_string())?
}
