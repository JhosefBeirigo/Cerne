//! Provedores nativos **WebDAV** (Koofr, InfiniCLOUD, Nextcloud, Disroot) e
//! **S3-compatível** (Cloudflare R2, Backblaze B2, MinIO) em Rust puro (sem SDKs pesados).
//!
//! Invariantes:
//! - Exige `https://` (permite `http://` apenas em loopback para testes locais).
//! - Credenciais ficam somente no keyring do sistema (`kwallet`/`secret-tool` no Linux;
//!   ponte `CerneAndroid` / Android Keystore no celular) — nunca em `library.db`.
//! - Zero código `unsafe` (HMAC-SHA256 RFC 2104 puro sobre `sha2::Sha256`).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::Method;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::State;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::{AppState, kwallet};

const WEBDAV_KWALLET_ENTRY: &str = "webdav-credentials";
const WEBDAV_SECRET_ACCOUNT: &str = "webdav-sync";
const S3_KWALLET_ENTRY: &str = "s3-credentials";
const S3_SECRET_ACCOUNT: &str = "s3-sync";

const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;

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
        self.secret_key.zeroize();
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderStatusDto {
    pub connected: bool,
    pub endpoint: String,
    pub account: String,
    pub keyring_backend: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CloudSyncReportDto {
    pub uploaded: usize,
    pub skipped: usize,
    pub provider: String,
}

fn validate_endpoint_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|_| "URL inválida".to_string())?;
    let host = parsed.host_str().unwrap_or("");
    let is_loopback = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_loopback) {
        return Err("URL deve usar https:// (http:// permitido apenas em localhost)".to_string());
    }
    if host.is_empty() {
        return Err("URL sem hostname válido".to_string());
    }
    Ok(parsed)
}

fn build_client() -> Result<Client, String> {
    Client::builder()
        .timeout(HTTP_TIMEOUT)
        .user_agent("Cerne/1.2.0")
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

fn s3_sign_headers(
    creds: &S3Creds,
    method: &str,
    host: &str,
    canonical_uri: &str,
    payload: &[u8],
) -> (String, String, String) {
    let (date, amz_date) = utc_sigv4_timestamps();
    let payload_hash = sha256_hex(payload);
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
    let k_date = hmac_sha256(
        format!("AWS4{}", creds.secret_key).as_bytes(),
        date.as_bytes(),
    );
    let k_region = hmac_sha256(&k_date, creds.region.as_bytes());
    let k_service = hmac_sha256(&k_region, b"s3");
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let sig = hex_lower(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
    let auth = format!(
        "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={sig}",
        creds.access_key
    );
    (amz_date, payload_hash, auth)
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

#[tauri::command]
pub fn webdav_status() -> ProviderStatusDto {
    let (backend, _) = kwallet::detect_backend();
    match load_webdav_creds() {
        Some(c) => ProviderStatusDto {
            connected: true,
            endpoint: c.url.clone(),
            account: c.username.clone(),
            keyring_backend: backend.as_label().to_string(),
        },
        None => ProviderStatusDto {
            connected: false,
            endpoint: String::new(),
            account: String::new(),
            keyring_backend: backend.as_label().to_string(),
        },
    }
}

#[tauri::command]
pub fn webdav_connect(
    url: String,
    username: String,
    password: String,
) -> Result<ProviderStatusDto, String> {
    let parsed = validate_endpoint_url(&url)?;
    let user = username.trim().to_string();
    if user.is_empty() || password.is_empty() {
        return Err("Usuário e senha de app são obrigatórios".to_string());
    }
    let clean_url = parsed.as_str().trim_end_matches('/').to_string();
    let client = build_client()?;
    let propfind = Method::from_bytes(b"PROPFIND").map_err(|_| "método inválido".to_string())?;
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
    let creds = WebDavCreds {
        url: clean_url.clone(),
        username: user.clone(),
        password,
    };
    let serialized = Zeroizing::new(
        serde_json::to_string(&creds).map_err(|_| "falha ao serializar".to_string())?,
    );
    let backend =
        kwallet::store_named_secret(WEBDAV_KWALLET_ENTRY, WEBDAV_SECRET_ACCOUNT, &serialized)?;
    // Garante pasta raiz /Cerne/ sem falhar se já existir (405 Method Not Allowed).
    let mkcol = Method::from_bytes(b"MKCOL").map_err(|_| "método inválido".to_string())?;
    let _ = client
        .request(mkcol, format!("{clean_url}/Cerne/"))
        .basic_auth(&creds.username, Some(&creds.password))
        .send();
    Ok(ProviderStatusDto {
        connected: true,
        endpoint: clean_url,
        account: user,
        keyring_backend: backend.as_label().to_string(),
    })
}

#[tauri::command]
pub fn webdav_disconnect() -> Result<(), String> {
    kwallet::delete_named_secret(WEBDAV_KWALLET_ENTRY, WEBDAV_SECRET_ACCOUNT)
}

#[tauri::command]
pub fn webdav_sync_now(state: State<'_, AppState>) -> Result<CloudSyncReportDto, String> {
    let creds = load_webdav_creds().ok_or_else(|| "WebDAV não conectado".to_string())?;
    let client = build_client()?;
    let mkcol = Method::from_bytes(b"MKCOL").map_err(|_| "método inválido".to_string())?;
    let _ = client
        .request(mkcol, format!("{}/Cerne/public/", creds.url))
        .basic_auth(&creds.username, Some(&creds.password))
        .send();
    let files = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.list_active_files()
            .map_err(|_| "falha ao listar arquivos".to_string())?
    };
    let mut uploaded = 0usize;
    let mut skipped = 0usize;
    for f in files {
        let Ok(path) = crate::safe_local_file_path(&state.data_dir, &f.id) else {
            skipped += 1;
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            skipped += 1;
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_UPLOAD_BYTES {
            skipped += 1;
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            skipped += 1;
            continue;
        };
        let remote_name = urlencoding_path_segment(&f.filename);
        let target = format!("{}/Cerne/public/{remote_name}", creds.url);
        let ok = client
            .put(&target)
            .basic_auth(&creds.username, Some(&creds.password))
            .header("Content-Type", &f.mime_type)
            .body(bytes)
            .send()
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        if ok {
            uploaded += 1;
        } else {
            skipped += 1;
        }
    }
    Ok(CloudSyncReportDto {
        uploaded,
        skipped,
        provider: "WebDAV".to_string(),
    })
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
pub fn s3_status() -> ProviderStatusDto {
    let (backend, _) = kwallet::detect_backend();
    match load_s3_creds() {
        Some(c) => ProviderStatusDto {
            connected: true,
            endpoint: c.endpoint.clone(),
            account: c.bucket.clone(),
            keyring_backend: backend.as_label().to_string(),
        },
        None => ProviderStatusDto {
            connected: false,
            endpoint: String::new(),
            account: String::new(),
            keyring_backend: backend.as_label().to_string(),
        },
    }
}

#[tauri::command]
pub fn s3_connect(
    endpoint: String,
    bucket: String,
    region: Option<String>,
    access_key: String,
    secret_key: String,
) -> Result<ProviderStatusDto, String> {
    let parsed = validate_endpoint_url(&endpoint)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "endpoint sem host".to_string())?
        .to_string();
    let host_with_port = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    let clean_bucket = bucket.trim().trim_matches('/').to_string();
    let clean_region = region
        .unwrap_or_else(|| "auto".to_string())
        .trim()
        .to_string();
    let ak = access_key.trim().to_string();
    if clean_bucket.is_empty() || ak.is_empty() || secret_key.is_empty() {
        return Err("Bucket, Access Key e Secret Key são obrigatórios".to_string());
    }
    let clean_endpoint = parsed.as_str().trim_end_matches('/').to_string();
    let creds = S3Creds {
        endpoint: clean_endpoint.clone(),
        bucket: clean_bucket.clone(),
        region: if clean_region.is_empty() {
            "auto".to_string()
        } else {
            clean_region
        },
        access_key: ak,
        secret_key,
    };
    let canonical_uri = format!("/{clean_bucket}");
    let (amz_date, payload_hash, auth) =
        s3_sign_headers(&creds, "HEAD", &host_with_port, &canonical_uri, &[]);
    let client = build_client()?;
    let resp = client
        .head(format!("{clean_endpoint}{canonical_uri}"))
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
    let backend = kwallet::store_named_secret(S3_KWALLET_ENTRY, S3_SECRET_ACCOUNT, &serialized)?;
    Ok(ProviderStatusDto {
        connected: true,
        endpoint: clean_endpoint,
        account: clean_bucket,
        keyring_backend: backend.as_label().to_string(),
    })
}

#[tauri::command]
pub fn s3_disconnect() -> Result<(), String> {
    kwallet::delete_named_secret(S3_KWALLET_ENTRY, S3_SECRET_ACCOUNT)
}

#[tauri::command]
pub fn s3_sync_now(state: State<'_, AppState>) -> Result<CloudSyncReportDto, String> {
    let creds = load_s3_creds().ok_or_else(|| "S3 não conectado".to_string())?;
    let parsed = validate_endpoint_url(&creds.endpoint)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "endpoint sem host".to_string())?
        .to_string();
    let host_with_port = match parsed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    let client = build_client()?;
    let files = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.list_active_files()
            .map_err(|_| "falha ao listar arquivos".to_string())?
    };
    let mut uploaded = 0usize;
    let mut skipped = 0usize;
    for f in files {
        let Ok(path) = crate::safe_local_file_path(&state.data_dir, &f.id) else {
            skipped += 1;
            continue;
        };
        let Ok(meta) = std::fs::metadata(&path) else {
            skipped += 1;
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_UPLOAD_BYTES {
            skipped += 1;
            continue;
        }
        let Ok(bytes) = std::fs::read(&path) else {
            skipped += 1;
            continue;
        };
        let remote_name = urlencoding_path_segment(&f.filename);
        let canonical_uri = format!("/{}/Cerne/public/{remote_name}", creds.bucket);
        let (amz_date, payload_hash, auth) =
            s3_sign_headers(&creds, "PUT", &host_with_port, &canonical_uri, &bytes);
        let ok = client
            .put(format!("{}{canonical_uri}", creds.endpoint))
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header("Authorization", auth)
            .header("Content-Type", &f.mime_type)
            .body(bytes)
            .send()
            .map(|r| r.status().is_success())
            .unwrap_or(false);
        if ok {
            uploaded += 1;
        } else {
            skipped += 1;
        }
    }
    Ok(CloudSyncReportDto {
        uploaded,
        skipped,
        provider: "S3".to_string(),
    })
}
