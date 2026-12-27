//! Cliente de protocolo Google Drive API v3 (`drive.file`) sobre `HttpTransport` injetável.
//!
//! Implementa:
//! - validação estrita de IDs (`validate_drive_id`) e `session_uri` anti-SSRF
//! - escaping seguro de literais em queries `q=`
//! - listagem paginada com detecção de ciclo e teto (`MAX_LIST_PAGES`)
//! - `ensure_root_layout` paginando duplicatas e elegendo pasta mais antiga por `createdTime`
//! - upload resumível em chunks de `256 KiB` respeitando `Range` em `308 Resume Incomplete`
//! - download integral limitado e por intervalo semi-aberto `[begin, end)` exigindo `206`
//! - `changes.list` com `spaces=drive`, detecção de `410`/`400 invalidPageToken` e `get_start_page_token`
//! - estimativa monotônica de `server_time_ms()` via cabeçalho HTTP `Date` (RFC 7231)

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io::Read;
use std::sync::Mutex;
use std::time::Instant;

use serde::Deserialize;
use sync_engine::{RemoteFileMeta, SyncEngineError, SyncProvider};
use url::Url;
use zeroize::{Zeroize, Zeroizing};

use crate::GDriveError;

pub const DRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";
pub const DRIVE_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3";
pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const RESUMABLE_CHUNK_SIZE: usize = 256 * 1024; // 256 KiB obrigatório no Drive
pub const DEFAULT_MAX_DOWNLOAD_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
pub const MAX_LIST_PAGES: usize = 1_000;
const MAX_DRIVE_ID_LEN: usize = 256;
const MAX_NO_PROGRESS_RETRIES: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
}

fn is_sensitive_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
        || name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("set-cookie")
}

/// Requisição HTTP com `Debug` redigido e zeroização automática de headers sensíveis e corpo no `Drop`.
#[derive(Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted_headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(k, v)| {
                if is_sensitive_header(k) {
                    (k.as_str(), "<redacted>")
                } else {
                    (k.as_str(), v.as_str())
                }
            })
            .collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &redacted_headers)
            .field("body_len", &self.body.len())
            .finish()
    }
}

impl Drop for HttpRequest {
    fn drop(&mut self) {
        for (k, v) in &mut self.headers {
            if is_sensitive_header(k) {
                v.zeroize();
            }
        }
        self.body.zeroize();
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Retorna o valor único do cabeçalho `name`, falhando se houver valores duplicados conflitantes.
    pub fn single_header(&self, name: &str) -> Result<Option<&str>, GDriveError> {
        let mut found: Option<&str> = None;
        for (k, v) in &self.headers {
            if k.eq_ignore_ascii_case(name) {
                if let Some(prev) = found {
                    if prev != v.as_str() {
                        return Err(GDriveError::InvalidResponse(
                            "cabeçalho crítico duplicado com valores conflitantes",
                        ));
                    }
                } else {
                    found = Some(v.as_str());
                }
            }
        }
        Ok(found)
    }
}

/// Abstração de transporte HTTP (permite testes offline determinísticos e plug-in `reqwest`).
///
/// **Requisitos de segurança da implementação:**
/// 1. NÃO seguir redirecionamentos automaticamente (`301`/`302`/`303`/`307`/`308`) repassando `Authorization`.
/// 2. Repassar respostas `308 Resume Incomplete` intactas ao chamador.
/// 3. Impor limite de tamanho no stream de resposta e não incluir segredos em `GDriveError::Transport`.
pub trait HttpTransport {
    fn execute(&mut self, request: HttpRequest) -> Result<HttpResponse, GDriveError>;
}

/// Valida um ID de arquivo/pasta do Google Drive (ou `"root"`), impedindo path traversal e injeção.
pub fn validate_drive_id(id: &str) -> Result<&str, GDriveError> {
    if id.is_empty() || id.len() > MAX_DRIVE_ID_LEN {
        return Err(GDriveError::InvalidConfig(
            "file_id/parent_id vazio ou longo demais",
        ));
    }
    if id == "." || id == ".." {
        return Err(GDriveError::InvalidConfig("file_id inválido"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(GDriveError::InvalidConfig(
            "file_id/parent_id contém caracteres fora de [A-Za-z0-9_-]",
        ));
    }
    Ok(id)
}

/// Valida estritamente a `Location` retornada na abertura de upload resumível (anti-SSRF/anti-vazamento de Bearer).
pub fn validate_upload_session_uri(raw: &str) -> Result<String, GDriveError> {
    let parsed =
        Url::parse(raw).map_err(|_| GDriveError::InvalidResponse("Location de upload inválida"))?;
    if parsed.scheme() != "https" {
        return Err(GDriveError::InvalidResponse(
            "Location de upload deve usar https",
        ));
    }
    if parsed.host_str() != Some("www.googleapis.com") {
        return Err(GDriveError::InvalidResponse(
            "Location de upload fora do host www.googleapis.com",
        ));
    }
    if !matches!(parsed.port(), None | Some(443)) {
        return Err(GDriveError::InvalidResponse(
            "porta inválida na Location de upload",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(GDriveError::InvalidResponse(
            "Location de upload contém userinfo",
        ));
    }
    if parsed.fragment().is_some() {
        return Err(GDriveError::InvalidResponse(
            "Location de upload contém fragmento",
        ));
    }
    if !parsed.path().starts_with("/upload/drive/v3/files") {
        return Err(GDriveError::InvalidResponse(
            "Location de upload fora do prefixo /upload/drive/v3/files",
        ));
    }
    Ok(parsed.into())
}

fn validate_no_control_chars(value: &str, field: &'static str) -> Result<(), GDriveError> {
    if value.is_empty() || value.chars().any(|c| c.is_control()) {
        return Err(GDriveError::InvalidConfig(field));
    }
    Ok(())
}

/// Escapa literal de string para cláusulas `q=` da API v3 do Google Drive (`\` e `'`).
pub fn escape_drive_query_literal(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if c.is_control() => {}
            other => out.push(other),
        }
    }
    out
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

/// Faz parse de cabeçalho HTTP `Date` (IMF-fixdate RFC 7231, ex.: `Sat, 26 Dec 2026 22:00:00 GMT`) para epoch ms.
pub fn parse_http_date_ms(header: &str) -> Option<u64> {
    let parts: Vec<&str> = header.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    if !matches!(
        parts[0],
        "Mon," | "Tue," | "Wed," | "Thu," | "Fri," | "Sat," | "Sun,"
    ) {
        return None;
    }
    if parts[1].len() != 2 || parts[3].len() != 4 {
        return None;
    }
    let day: u32 = parts[1].parse().ok()?;
    let month: u32 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i32 = parts[3].parse().ok()?;
    if year < 1970 {
        return None;
    }
    let max_day = days_in_month(year, month)?;
    if !(1..=max_day).contains(&day) {
        return None;
    }
    let time_parts: Vec<&str> = parts[4].split(':').collect();
    if time_parts.len() != 3 || time_parts.iter().any(|p| p.len() != 2) {
        return None;
    }
    let hour: u32 = time_parts[0].parse().ok()?;
    let min: u32 = time_parts[1].parse().ok()?;
    let sec: u32 = time_parts[2].parse().ok()?;
    if hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let total_secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(u64::from(hour) * 3600 + u64::from(min) * 60 + u64::from(sec))?;
    total_secs.checked_mul(1_000)
}

/// Parse estrito de RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SS(.f{1,9})Z`) preservando milissegundos.
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let trimmed = s.strip_suffix('Z')?;
    let (date, time) = trimmed.split_once('T')?;
    let d: Vec<&str> = date.split('-').collect();
    if d.len() != 3 || d[0].len() != 4 || d[1].len() != 2 || d[2].len() != 2 {
        return None;
    }
    let year: i32 = d[0].parse().ok()?;
    let month: u32 = d[1].parse().ok()?;
    let day: u32 = d[2].parse().ok()?;
    if year < 1970 {
        return None;
    }
    let max_day = days_in_month(year, month)?;
    if !(1..=max_day).contains(&day) {
        return None;
    }

    let (hms, frac_ms) = match time.split_once('.') {
        Some((base, frac)) => {
            if frac.is_empty() || frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut ms: u64 = 0;
            for (idx, b) in frac.bytes().take(3).enumerate() {
                let digit = u64::from(b - b'0');
                let mult = match idx {
                    0 => 100,
                    1 => 10,
                    _ => 1,
                };
                ms += digit * mult;
            }
            (base, ms)
        }
        None => (time, 0),
    };

    let t: Vec<&str> = hms.split(':').collect();
    if t.len() != 3 || t.iter().any(|p| p.len() != 2) {
        return None;
    }
    let hour: u32 = t[0].parse().ok()?;
    let min: u32 = t[1].parse().ok()?;
    let sec: u32 = t[2].parse().ok()?;
    if hour > 23 || min > 59 || sec > 59 {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    let secs = (days as u64)
        .checked_mul(86_400)?
        .checked_add(u64::from(hour) * 3600 + u64::from(min) * 60 + u64::from(sec))?;
    secs.checked_mul(1_000)?.checked_add(frac_ms)
}

/// Algoritmo de Howard Hinnant para converter data civil UTC (ano >= 1970) em dias desde 1970-01-01.
fn days_from_civil(year: i32, month: u32, day: u32) -> Option<i64> {
    let y = i64::from(year) - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    if days < 0 { None } else { Some(days) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootLayout {
    pub root_id: String,
    pub public_id: String,
    pub meta_id: String,
    pub meta_index_cache_id: String,
    pub meta_reading_state_id: String,
    pub vault_id: String,
    pub vault_header_id: String,
    pub vault_catalog_id: String,
    pub vault_reading_id: String,
    pub vault_blobs_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveChange {
    pub change_type: Option<String>,
    pub file_id: String,
    pub removed: bool,
    pub trashed: bool,
    pub explicitly_trashed: bool,
    pub name: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub parents: Vec<String>,
    pub created_time_ms: Option<u64>,
    pub modified_time_ms: Option<u64>,
    pub head_revision_id: Option<String>,
    pub sha256_checksum: Option<String>,
    pub app_properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveRevision {
    pub id: String,
    pub modified_time_ms: Option<u64>,
    pub keep_forever: bool,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct UploadOptions<'a> {
    pub app_properties: Option<&'a BTreeMap<String, String>>,
    pub keep_revision_forever: bool,
    pub resume_session_uri: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangesPage {
    pub changes: Vec<DriveChange>,
    pub new_start_page_token: String,
}

#[derive(Deserialize)]
struct DriveFileDto {
    id: String,
    name: String,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    trashed: bool,
    #[serde(rename = "createdTime", default)]
    created_time: Option<String>,
}

#[derive(Deserialize)]
struct DriveListDto {
    #[serde(default)]
    files: Vec<DriveFileDto>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct DriveChangesDto {
    #[serde(default)]
    changes: Vec<DriveChangeDto>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    #[serde(rename = "newStartPageToken")]
    new_start_page_token: Option<String>,
}

#[derive(Deserialize)]
struct DriveChangeDto {
    #[serde(rename = "changeType", default)]
    change_type: Option<String>,
    #[serde(rename = "fileId")]
    file_id: String,
    #[serde(default)]
    removed: bool,
    file: Option<DriveChangeFileDto>,
}

#[derive(Deserialize)]
struct DriveChangeFileDto {
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "mimeType", default)]
    mime_type: Option<String>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    parents: Vec<String>,
    #[serde(rename = "createdTime", default)]
    created_time: Option<String>,
    #[serde(rename = "modifiedTime", default)]
    modified_time: Option<String>,
    #[serde(rename = "headRevisionId", default)]
    head_revision_id: Option<String>,
    #[serde(rename = "sha256Checksum", default)]
    sha256_checksum: Option<String>,
    #[serde(rename = "appProperties", default)]
    app_properties: BTreeMap<String, String>,
    #[serde(default)]
    trashed: bool,
    #[serde(rename = "explicitlyTrashed", default)]
    explicitly_trashed: bool,
}

#[derive(Deserialize)]
struct GoogleErrorEnvelope {
    error: Option<GoogleErrorBody>,
}

#[derive(Deserialize)]
struct GoogleErrorBody {
    #[serde(default)]
    errors: Vec<GoogleErrorItem>,
}

#[derive(Deserialize)]
struct GoogleErrorItem {
    #[serde(default)]
    reason: String,
}

fn extract_google_error_reason(body: &[u8]) -> Option<String> {
    let env: GoogleErrorEnvelope = serde_json::from_slice(body).ok()?;
    env.error?.errors.into_iter().next().map(|e| e.reason)
}

fn dto_to_meta(dto: DriveFileDto, fallback_parent: &str) -> Result<RemoteFileMeta, GDriveError> {
    validate_drive_id(&dto.id).map_err(|_| GDriveError::InvalidResponse("file.id inválido"))?;
    let parent_id = dto
        .parents
        .into_iter()
        .next()
        .unwrap_or_else(|| fallback_parent.to_string());
    let size = match dto.size.as_deref() {
        Some(s) => s
            .parse::<u64>()
            .map_err(|_| GDriveError::InvalidResponse("file.size não numérico"))?,
        None => 0,
    };
    // Ausência/falha de createdTime usa u64::MAX (nunca 0) para não vencer eleições de pasta mais antiga.
    let created_time_ms = dto
        .created_time
        .as_deref()
        .and_then(parse_rfc3339_ms)
        .unwrap_or(u64::MAX);
    Ok(RemoteFileMeta {
        id: dto.id,
        parent_id,
        name: dto.name,
        created_time_ms,
        size,
        trashed: dto.trashed,
    })
}

fn build_file_url(base: &str, file_id: Option<&str>) -> Result<Url, GDriveError> {
    let mut url = Url::parse(base).map_err(|_| GDriveError::InvalidConfig("URL base inválida"))?;
    {
        let mut segs = url
            .path_segments_mut()
            .map_err(|_| GDriveError::InvalidConfig("URL base sem path"))?;
        segs.push("files");
        if let Some(id) = file_id {
            validate_drive_id(id)?;
            segs.push(id);
        }
    }
    Ok(url)
}

/// Parseia `Range: bytes=0-N` de uma resposta `308 Resume Incomplete`, retornando `N`.
fn parse_resumable_range_end(header: &str) -> Option<usize> {
    let rest = header.trim().strip_prefix("bytes=0-")?;
    rest.parse::<usize>().ok()
}

/// Parseia `Content-Range: bytes <start>-<end>/<total|*>` de uma resposta `206 Partial Content`.
fn parse_content_range(header: &str) -> Option<(u64, u64)> {
    let rest = header.trim().strip_prefix("bytes ")?;
    let (span, _total) = rest.split_once('/')?;
    let (s, e) = span.split_once('-')?;
    let start: u64 = s.parse().ok()?;
    let end: u64 = e.parse().ok()?;
    if start > end {
        return None;
    }
    Some((start, end))
}

pub struct GDriveClient<T: HttpTransport> {
    transport: T,
    access_token: Zeroizing<String>,
    server_clock_anchor: Option<(u64, Instant)>,
}

impl<T: HttpTransport> GDriveClient<T> {
    pub fn new(transport: T, access_token: String) -> Self {
        Self {
            transport,
            access_token: Zeroizing::new(access_token),
            server_clock_anchor: None,
        }
    }

    pub fn update_access_token(&mut self, token: String) {
        self.access_token = Zeroizing::new(token);
    }

    fn auth_header(&self) -> (String, String) {
        (
            "Authorization".to_string(),
            format!("Bearer {}", self.access_token.as_str()),
        )
    }

    fn send(&mut self, mut req: HttpRequest) -> Result<HttpResponse, GDriveError> {
        req.headers.push(self.auth_header());
        let resp = self.transport.execute(req)?;
        if (200..400).contains(&resp.status) {
            if let Some(date) = resp.header("Date").and_then(parse_http_date_ms) {
                let current_est = self.last_server_time_ms().unwrap_or(0);
                if date >= current_est {
                    self.server_clock_anchor = Some((date, Instant::now()));
                }
            }
        }
        let retry_after = resp
            .header("Retry-After")
            .and_then(|v| v.trim().parse::<u64>().ok());
        match resp.status {
            401 => Err(GDriveError::Unauthorized),
            403 => match extract_google_error_reason(&resp.body).as_deref() {
                Some("rateLimitExceeded" | "userRateLimitExceeded") => {
                    Err(GDriveError::RateLimited {
                        retry_after_secs: retry_after,
                    })
                }
                Some("storageQuotaExceeded") => Err(GDriveError::StorageQuotaExceeded),
                _ => Err(GDriveError::HttpStatus(403)),
            },
            404 => Err(GDriveError::NotFound),
            410 => Err(GDriveError::TokenOrSessionExpired),
            429 => Err(GDriveError::RateLimited {
                retry_after_secs: retry_after,
            }),
            503 => Err(GDriveError::RateLimited {
                retry_after_secs: retry_after,
            }),
            s if s >= 500 => Err(GDriveError::HttpStatus(s)),
            _ => Ok(resp),
        }
    }

    fn list_files_by_query(
        &mut self,
        q: &str,
        fallback_parent: &str,
    ) -> Result<Vec<RemoteFileMeta>, GDriveError> {
        let mut all = Vec::new();
        let mut page_token: Option<String> = None;
        let mut seen_tokens: HashSet<String> = HashSet::new();

        for _ in 0..MAX_LIST_PAGES {
            let mut url = build_file_url(DRIVE_API_BASE, None)?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("q", q);
                pairs.append_pair("spaces", "drive");
                pairs.append_pair(
                    "fields",
                    "nextPageToken,files(id,name,parents,size,trashed,createdTime)",
                );
                pairs.append_pair("pageSize", "1000");
                if let Some(ref tok) = page_token {
                    pairs.append_pair("pageToken", tok);
                }
            }
            let resp = self.send(HttpRequest {
                method: HttpMethod::Get,
                url: url.into(),
                headers: Vec::new(),
                body: Vec::new(),
            })?;
            if resp.status != 200 {
                return Err(GDriveError::HttpStatus(resp.status));
            }
            let parsed: DriveListDto = serde_json::from_slice(&resp.body)
                .map_err(|_| GDriveError::InvalidResponse("JSON de listagem inválido"))?;
            for dto in parsed.files {
                all.push(dto_to_meta(dto, fallback_parent)?);
            }
            match parsed.next_page_token {
                Some(tok) if !tok.is_empty() => {
                    if !seen_tokens.insert(tok.clone()) {
                        return Err(GDriveError::InvalidResponse(
                            "ciclo detectado em nextPageToken",
                        ));
                    }
                    page_token = Some(tok);
                }
                _ => return Ok(all),
            }
        }
        Err(GDriveError::PaginationLimitExceeded)
    }

    /// Lista todos os filhos ativos de `parent_id`, paginando `nextPageToken` até `MAX_LIST_PAGES`.
    pub fn list_children_all_pages(
        &mut self,
        parent_id: &str,
    ) -> Result<Vec<RemoteFileMeta>, GDriveError> {
        validate_drive_id(parent_id)?;
        let escaped_parent = escape_drive_query_literal(parent_id);
        let q = format!("'{escaped_parent}' in parents and trashed = false");
        self.list_files_by_query(&q, parent_id)
    }

    /// Garante a existência de uma subpasta nomeada sob `parent_id` (ou raiz se `None`),
    /// gravando `appProperties.app_role` quando fornecido e elegendo a de menor `createdTime`.
    pub fn ensure_folder(
        &mut self,
        parent_id: Option<&str>,
        name: &str,
    ) -> Result<String, GDriveError> {
        self.ensure_folder_with_role(parent_id, name, None)
    }

    pub fn ensure_folder_with_role(
        &mut self,
        parent_id: Option<&str>,
        name: &str,
        app_role: Option<&str>,
    ) -> Result<String, GDriveError> {
        validate_no_control_chars(name, "nome de pasta inválido")?;
        if let Some(pid) = parent_id {
            validate_drive_id(pid)?;
        }
        let escaped_name = escape_drive_query_literal(name);
        let q = match parent_id {
            Some(pid) => {
                let escaped_pid = escape_drive_query_literal(pid);
                format!(
                    "name = '{escaped_name}' and mimeType = '{FOLDER_MIME}' and '{escaped_pid}' in parents and trashed = false"
                )
            }
            None => format!(
                "name = '{escaped_name}' and mimeType = '{FOLDER_MIME}' and 'root' in parents and trashed = false"
            ),
        };
        let mut candidates = self.list_files_by_query(&q, parent_id.unwrap_or("root"))?;
        if !candidates.is_empty() {
            candidates.sort_by(|a, b| {
                a.created_time_ms
                    .cmp(&b.created_time_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            return Ok(candidates[0].id.clone());
        }

        let mut meta_obj = serde_json::Map::new();
        meta_obj.insert(
            "name".to_string(),
            serde_json::Value::String(name.to_string()),
        );
        meta_obj.insert(
            "mimeType".to_string(),
            serde_json::Value::String(FOLDER_MIME.to_string()),
        );
        if let Some(pid) = parent_id {
            meta_obj.insert(
                "parents".to_string(),
                serde_json::Value::Array(vec![serde_json::Value::String(pid.to_string())]),
            );
        }
        if let Some(role) = app_role {
            let mut props = serde_json::Map::new();
            props.insert(
                "app_role".to_string(),
                serde_json::Value::String(role.to_string()),
            );
            meta_obj.insert(
                "appProperties".to_string(),
                serde_json::Value::Object(props),
            );
        }
        let meta_body = serde_json::Value::Object(meta_obj);
        let mut create_url = build_file_url(DRIVE_API_BASE, None)?;
        create_url.query_pairs_mut().append_pair("fields", "id");
        let create_resp = self.send(HttpRequest {
            method: HttpMethod::Post,
            url: create_url.into(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: serde_json::to_vec(&meta_body)
                .map_err(|_| GDriveError::InvalidResponse("falha ao serializar pasta"))?,
        })?;
        if create_resp.status != 200 && create_resp.status != 201 {
            return Err(GDriveError::HttpStatus(create_resp.status));
        }
        #[derive(Deserialize)]
        struct IdOnly {
            id: String,
        }
        let created: IdOnly = serde_json::from_slice(&create_resp.body)
            .map_err(|_| GDriveError::InvalidResponse("resposta de criação de pasta inválida"))?;
        validate_drive_id(&created.id)
            .map_err(|_| GDriveError::InvalidResponse("id criado inválido"))?;
        Ok(created.id)
    }

    /// Garante toda a árvore raiz do Cerne no Google Drive (`Cerne/public`, `Cerne/.meta/*`, `Cerne/vault/*`)
    /// marcando cada pasta estrutural com `appProperties.app_role`.
    pub fn ensure_root_layout(&mut self) -> Result<RootLayout, GDriveError> {
        let root_id = self.ensure_folder_with_role(None, "Cerne", Some("library_root"))?;
        let public_id = self.ensure_folder_with_role(Some(&root_id), "public", Some("public"))?;
        let meta_id = self.ensure_folder_with_role(Some(&root_id), ".meta", Some("meta"))?;
        let meta_index_cache_id =
            self.ensure_folder_with_role(Some(&meta_id), "index_cache", Some("index_cache"))?;
        let meta_reading_state_id =
            self.ensure_folder_with_role(Some(&meta_id), "reading_state", Some("reading_state"))?;
        let vault_id = self.ensure_folder_with_role(Some(&root_id), "vault", Some("vault"))?;
        let vault_header_id =
            self.ensure_folder_with_role(Some(&vault_id), "header", Some("vault_header"))?;
        let vault_catalog_id =
            self.ensure_folder_with_role(Some(&vault_id), "catalog", Some("vault_catalog"))?;
        let vault_reading_id =
            self.ensure_folder_with_role(Some(&vault_id), "reading", Some("vault_reading"))?;
        let vault_blobs_id =
            self.ensure_folder_with_role(Some(&vault_id), "blobs", Some("vault_blobs"))?;
        Ok(RootLayout {
            root_id,
            public_id,
            meta_id,
            meta_index_cache_id,
            meta_reading_state_id,
            vault_id,
            vault_header_id,
            vault_catalog_id,
            vault_reading_id,
            vault_blobs_id,
        })
    }

    /// Consulta o próximo offset confirmado de uma sessão de upload resumível (`Content-Range: bytes */total`).
    /// Retorna `Ok(Some(next_offset))` em `308`, `Ok(None)` se concluído (`200`/`201`), ou `UploadSessionExpired` em `404`/`410`.
    pub fn query_upload_offset(
        &mut self,
        session_uri: &str,
        total_len: usize,
    ) -> Result<Option<usize>, GDriveError> {
        let safe_uri = validate_upload_session_uri(session_uri)?;
        let resp = match self.send(HttpRequest {
            method: HttpMethod::Put,
            url: safe_uri,
            headers: vec![("Content-Range".to_string(), format!("bytes */{total_len}"))],
            body: Vec::new(),
        }) {
            Ok(r) => r,
            Err(GDriveError::NotFound | GDriveError::TokenOrSessionExpired) => {
                return Err(GDriveError::UploadSessionExpired);
            }
            Err(e) => return Err(e),
        };
        match resp.status {
            308 => match resp.header("Range") {
                Some(r) => {
                    let last = parse_resumable_range_end(r).ok_or(GDriveError::InvalidResponse(
                        "Range inválido no 308 de retomada",
                    ))?;
                    let next = last.checked_add(1).filter(|&n| n <= total_len).ok_or(
                        GDriveError::InvalidResponse("offset de Range fora dos limites"),
                    )?;
                    Ok(Some(next))
                }
                None => Ok(Some(0)),
            },
            200 | 201 => Ok(None),
            code => Err(GDriveError::HttpStatus(code)),
        }
    }

    /// Upload resumível em streaming (lê chunks de 256 KiB sob demanda via `Read` sem carregar o arquivo todo em RAM),
    /// suportando `appProperties`, `keepRevisionForever` e retomada via `resume_session_uri`.
    #[allow(clippy::too_many_arguments)]
    pub fn upload_resumable_streaming<R: Read>(
        &mut self,
        parent_id: &str,
        existing_id: Option<&str>,
        name: &str,
        mime_type: &str,
        total_len: usize,
        mut reader: R,
        options: &UploadOptions<'_>,
    ) -> Result<RemoteFileMeta, GDriveError> {
        validate_drive_id(parent_id)?;
        validate_no_control_chars(name, "nome de arquivo inválido")?;
        validate_no_control_chars(mime_type, "mime_type inválido")?;
        if let Some(id) = existing_id {
            validate_drive_id(id)?;
        }

        let session_uri = if let Some(resume_uri) = options.resume_session_uri {
            validate_upload_session_uri(resume_uri)?
        } else {
            let mut meta_obj = serde_json::Map::new();
            meta_obj.insert(
                "name".to_string(),
                serde_json::Value::String(name.to_string()),
            );
            if existing_id.is_none() {
                meta_obj.insert(
                    "parents".to_string(),
                    serde_json::Value::Array(vec![serde_json::Value::String(
                        parent_id.to_string(),
                    )]),
                );
            }
            if let Some(props) = options.app_properties {
                let map = props
                    .iter()
                    .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
                    .collect();
                meta_obj.insert("appProperties".to_string(), serde_json::Value::Object(map));
            }
            let (method, mut init_url) = match existing_id {
                Some(id) => (
                    HttpMethod::Patch,
                    build_file_url(DRIVE_UPLOAD_BASE, Some(id))?,
                ),
                None => (HttpMethod::Post, build_file_url(DRIVE_UPLOAD_BASE, None)?),
            };
            {
                let mut pairs = init_url.query_pairs_mut();
                pairs.append_pair("uploadType", "resumable");
                pairs.append_pair("fields", "id,name,parents,size,trashed,createdTime");
                if options.keep_revision_forever {
                    pairs.append_pair("keepRevisionForever", "true");
                }
            }
            let init_resp = self.send(HttpRequest {
                method,
                url: init_url.into(),
                headers: vec![
                    (
                        "Content-Type".to_string(),
                        "application/json; charset=UTF-8".to_string(),
                    ),
                    ("X-Upload-Content-Type".to_string(), mime_type.to_string()),
                    ("X-Upload-Content-Length".to_string(), total_len.to_string()),
                ],
                body: serde_json::to_vec(&serde_json::Value::Object(meta_obj))
                    .map_err(|_| GDriveError::InvalidResponse("falha ao serializar metadados"))?,
            })?;
            if init_resp.status != 200 {
                return Err(GDriveError::HttpStatus(init_resp.status));
            }
            let raw_location =
                init_resp
                    .single_header("Location")?
                    .ok_or(GDriveError::InvalidResponse(
                        "Location ausente no init resumível",
                    ))?;
            validate_upload_session_uri(raw_location)?
        };

        if total_len == 0 {
            let final_resp = match self.send(HttpRequest {
                method: HttpMethod::Put,
                url: session_uri,
                headers: vec![
                    ("Content-Type".to_string(), mime_type.to_string()),
                    ("Content-Range".to_string(), "bytes */0".to_string()),
                ],
                body: Vec::new(),
            }) {
                Ok(r) => r,
                Err(GDriveError::NotFound | GDriveError::TokenOrSessionExpired) => {
                    return Err(GDriveError::UploadSessionExpired);
                }
                Err(e) => return Err(e),
            };
            if final_resp.status != 200 && final_resp.status != 201 {
                return Err(GDriveError::HttpStatus(final_resp.status));
            }
            let dto: DriveFileDto = serde_json::from_slice(&final_resp.body)
                .map_err(|_| GDriveError::InvalidResponse("JSON final de upload vazio inválido"))?;
            return dto_to_meta(dto, parent_id);
        }

        let mut offset = 0usize;
        if options.resume_session_uri.is_some() {
            match self.query_upload_offset(&session_uri, total_len)? {
                Some(confirmed) => {
                    let mut to_skip = confirmed;
                    let mut sink = [0u8; 8192];
                    while to_skip > 0 {
                        let step = to_skip.min(sink.len());
                        let n = reader
                            .read(&mut sink[..step])
                            .map_err(|e| GDriveError::Transport(e.to_string()))?;
                        if n == 0 {
                            return Err(GDriveError::InvalidConfig(
                                "leitor terminou antes do offset de retomada",
                            ));
                        }
                        to_skip -= n;
                    }
                    offset = confirmed;
                }
                None => {
                    return Err(GDriveError::InvalidResponse(
                        "upload retomado já foi finalizado no servidor; reconcilie antes de reenviar",
                    ));
                }
            }
        }
        let mut buf = Vec::with_capacity(RESUMABLE_CHUNK_SIZE);
        let mut buffered_start = offset;
        let mut no_progress_retries = 0usize;

        while offset < total_len {
            let want = (total_len - offset).min(RESUMABLE_CHUNK_SIZE);
            // Garante que `buf` contém a partir de `offset` com até `want` bytes.
            if offset > buffered_start {
                let drop_n = (offset - buffered_start).min(buf.len());
                buf.drain(..drop_n);
                buffered_start += drop_n;
            }
            while buf.len() < want {
                let need = want - buf.len();
                let mut tmp = vec![0u8; need];
                let n = reader
                    .read(&mut tmp)
                    .map_err(|e| GDriveError::Transport(e.to_string()))?;
                if n == 0 {
                    return Err(GDriveError::InvalidConfig(
                        "leitor terminou antes de total_len",
                    ));
                }
                buf.extend_from_slice(&tmp[..n]);
            }

            let end = offset + want;
            let content_range = format!("bytes {offset}-{}/{total_len}", end - 1);
            let resp = match self.send(HttpRequest {
                method: HttpMethod::Put,
                url: session_uri.clone(),
                headers: vec![
                    ("Content-Type".to_string(), mime_type.to_string()),
                    ("Content-Range".to_string(), content_range),
                ],
                body: buf[..want].to_vec(),
            }) {
                Ok(r) => r,
                Err(GDriveError::NotFound | GDriveError::TokenOrSessionExpired) => {
                    return Err(GDriveError::UploadSessionExpired);
                }
                Err(e) => return Err(e),
            };

            match resp.status {
                308 => {
                    let confirmed_next = match resp.header("Range") {
                        Some(r) => {
                            let last = parse_resumable_range_end(r)
                                .ok_or(GDriveError::InvalidResponse("Range malformado no 308"))?;
                            let next = last
                                .checked_add(1)
                                .ok_or(GDriveError::InvalidResponse("overflow de Range no 308"))?;
                            if next > end || next > total_len {
                                return Err(GDriveError::InvalidResponse(
                                    "Range no 308 ultrapassa bytes enviados",
                                ));
                            }
                            next
                        }
                        None => 0,
                    };
                    if confirmed_next <= offset {
                        no_progress_retries += 1;
                        if no_progress_retries > MAX_NO_PROGRESS_RETRIES {
                            return Err(GDriveError::InvalidResponse(
                                "upload resumível sem progresso após 308 repetidos",
                            ));
                        }
                    } else {
                        no_progress_retries = 0;
                        offset = confirmed_next;
                    }
                }
                200 | 201 => {
                    if end < total_len {
                        return Err(GDriveError::InvalidResponse(
                            "servidor finalizou upload antes do último chunk",
                        ));
                    }
                    let dto: DriveFileDto = serde_json::from_slice(&resp.body).map_err(|_| {
                        GDriveError::InvalidResponse("JSON final de upload inválido")
                    })?;
                    return dto_to_meta(dto, parent_id);
                }
                code => return Err(GDriveError::HttpStatus(code)),
            }
        }
        Err(GDriveError::InvalidResponse(
            "loop de upload encerrado sem 200/201",
        ))
    }

    /// Upload resumível a partir de um slice em memória (delega para `upload_resumable_streaming`).
    pub fn upload_resumable(
        &mut self,
        parent_id: &str,
        existing_id: Option<&str>,
        name: &str,
        mime_type: &str,
        data: &[u8],
    ) -> Result<RemoteFileMeta, GDriveError> {
        self.upload_resumable_streaming(
            parent_id,
            existing_id,
            name,
            mime_type,
            data.len(),
            std::io::Cursor::new(data),
            &UploadOptions::default(),
        )
    }

    pub fn get_file(&mut self, file_id: &str) -> Result<RemoteFileMeta, GDriveError> {
        let mut url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        url.query_pairs_mut()
            .append_pair("fields", "id,name,parents,size,trashed,createdTime");
        let resp = self.send(HttpRequest {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        let dto: DriveFileDto = serde_json::from_slice(&resp.body)
            .map_err(|_| GDriveError::InvalidResponse("JSON de files.get inválido"))?;
        dto_to_meta(dto, "")
    }

    pub fn move_rename(
        &mut self,
        file_id: &str,
        new_name: Option<&str>,
        add_parent: Option<&str>,
        remove_parent: Option<&str>,
    ) -> Result<RemoteFileMeta, GDriveError> {
        let mut url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("fields", "id,name,parents,size,trashed,createdTime");
            if let Some(add) = add_parent {
                validate_drive_id(add)?;
                pairs.append_pair("addParents", add);
            }
            if let Some(rem) = remove_parent {
                validate_drive_id(rem)?;
                pairs.append_pair("removeParents", rem);
            }
        }
        let mut body_obj = serde_json::Map::new();
        if let Some(n) = new_name {
            validate_no_control_chars(n, "novo nome inválido")?;
            body_obj.insert("name".to_string(), serde_json::Value::String(n.to_string()));
        }
        let resp = self.send(HttpRequest {
            method: HttpMethod::Patch,
            url: url.into(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: serde_json::to_vec(&serde_json::Value::Object(body_obj))
                .map_err(|_| GDriveError::InvalidResponse("falha ao serializar move_rename"))?,
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        let dto: DriveFileDto = serde_json::from_slice(&resp.body)
            .map_err(|_| GDriveError::InvalidResponse("JSON de move_rename inválido"))?;
        dto_to_meta(dto, add_parent.unwrap_or(""))
    }

    pub fn untrash_file(&mut self, file_id: &str) -> Result<(), GDriveError> {
        let url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        let resp = self.send(HttpRequest {
            method: HttpMethod::Patch,
            url: url.into(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: br#"{"trashed":false}"#.to_vec(),
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        Ok(())
    }

    pub fn list_revisions(&mut self, file_id: &str) -> Result<Vec<DriveRevision>, GDriveError> {
        #[derive(Deserialize)]
        struct RevDto {
            id: String,
            #[serde(rename = "modifiedTime", default)]
            modified_time: Option<String>,
            #[serde(rename = "keepForever", default)]
            keep_forever: bool,
            #[serde(default)]
            size: Option<String>,
        }
        #[derive(Deserialize)]
        struct RevListDto {
            #[serde(default)]
            revisions: Vec<RevDto>,
            #[serde(rename = "nextPageToken", default)]
            next_page_token: Option<String>,
        }

        let mut all = Vec::new();
        let mut page_token: Option<String> = None;
        let mut seen_tokens = std::collections::BTreeSet::new();
        let mut pages = 0usize;

        loop {
            pages += 1;
            if pages > MAX_LIST_PAGES {
                return Err(GDriveError::InvalidResponse(
                    "paginação de revisões excedeu o limite",
                ));
            }
            let mut url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
            {
                let mut segs = url
                    .path_segments_mut()
                    .map_err(|_| GDriveError::InvalidConfig("URL base sem path"))?;
                segs.push("revisions");
            }
            {
                let mut qp = url.query_pairs_mut();
                qp.append_pair(
                    "fields",
                    "nextPageToken,revisions(id,modifiedTime,keepForever,size)",
                );
                qp.append_pair("pageSize", "100");
                if let Some(ref tok) = page_token {
                    qp.append_pair("pageToken", tok);
                }
            }
            let resp = self.send(HttpRequest {
                method: HttpMethod::Get,
                url: url.into(),
                headers: Vec::new(),
                body: Vec::new(),
            })?;
            if resp.status != 200 {
                return Err(GDriveError::HttpStatus(resp.status));
            }
            let parsed: RevListDto = serde_json::from_slice(&resp.body)
                .map_err(|_| GDriveError::InvalidResponse("JSON de revisões inválido"))?;
            for r in parsed.revisions {
                all.push(DriveRevision {
                    id: r.id,
                    modified_time_ms: r.modified_time.as_deref().and_then(parse_rfc3339_ms),
                    keep_forever: r.keep_forever,
                    size: r.size.as_deref().and_then(|s| s.parse::<u64>().ok()),
                });
            }
            if let Some(next) = parsed.next_page_token.filter(|s| !s.is_empty()) {
                if !seen_tokens.insert(next.clone()) {
                    return Err(GDriveError::InvalidResponse(
                        "ciclo detectado em nextPageToken de revisões",
                    ));
                }
                page_token = Some(next);
            } else {
                break;
            }
        }
        Ok(all)
    }

    pub fn download_bytes(&mut self, file_id: &str) -> Result<Vec<u8>, GDriveError> {
        self.download_bytes_bounded(file_id, DEFAULT_MAX_DOWNLOAD_BYTES)
    }

    pub fn download_bytes_bounded(
        &mut self,
        file_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, GDriveError> {
        let mut url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        url.query_pairs_mut().append_pair("alt", "media");
        let resp = self.send(HttpRequest {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        if resp.body.len() > max_bytes {
            return Err(GDriveError::ResponseTooLarge { max_bytes });
        }
        Ok(resp.body)
    }

    /// Baixa o intervalo semi-aberto `[begin, end_exclusive)` exigindo `206 Partial Content`
    /// e validando `Content-Range` e `max_bytes`.
    pub fn download_range(
        &mut self,
        file_id: &str,
        begin: u64,
        end_exclusive: u64,
        max_bytes: usize,
    ) -> Result<Vec<u8>, GDriveError> {
        if begin >= end_exclusive {
            return Err(GDriveError::InvalidConfig(
                "intervalo semi-aberto [begin, end_exclusive) inválido",
            ));
        }
        let requested_len = end_exclusive - begin;
        if requested_len > max_bytes as u64 {
            return Err(GDriveError::ResponseTooLarge { max_bytes });
        }
        let end_inclusive = end_exclusive - 1;
        let mut url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        url.query_pairs_mut().append_pair("alt", "media");

        let resp = self.send(HttpRequest {
            method: HttpMethod::Get,
            url: url.into(),
            headers: vec![(
                "Range".to_string(),
                format!("bytes={begin}-{end_inclusive}"),
            )],
            body: Vec::new(),
        })?;
        if resp.status != 206 {
            return Err(GDriveError::InvalidResponse(
                "download_range exige 206 Partial Content",
            ));
        }
        let cr = resp
            .header("Content-Range")
            .and_then(parse_content_range)
            .ok_or(GDriveError::InvalidResponse(
                "Content-Range ausente ou inválido em 206",
            ))?;
        if cr.0 != begin || cr.1 > end_inclusive {
            return Err(GDriveError::InvalidResponse(
                "Content-Range divergente do intervalo solicitado",
            ));
        }
        let expected_len =
            cr.1.checked_sub(cr.0)
                .and_then(|d| d.checked_add(1))
                .ok_or(GDriveError::InvalidResponse("overflow em Content-Range"))?;
        if resp.body.len() > max_bytes {
            return Err(GDriveError::ResponseTooLarge { max_bytes });
        }
        if resp.body.len() as u64 != expected_len {
            return Err(GDriveError::InvalidResponse(
                "tamanho do corpo diverge do Content-Range",
            ));
        }
        Ok(resp.body)
    }

    pub fn trash_file(&mut self, file_id: &str) -> Result<(), GDriveError> {
        let url = build_file_url(DRIVE_API_BASE, Some(file_id))?;
        let resp = self.send(HttpRequest {
            method: HttpMethod::Patch,
            url: url.into(),
            headers: vec![("Content-Type".to_string(), "application/json".to_string())],
            body: br#"{"trashed":true}"#.to_vec(),
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        Ok(())
    }

    /// Obtém o `startPageToken` inicial da API `changes.getStartPageToken`.
    pub fn get_start_page_token(&mut self) -> Result<String, GDriveError> {
        let mut url = Url::parse(&format!("{DRIVE_API_BASE}/changes/startPageToken"))
            .map_err(|_| GDriveError::InvalidConfig("URL base inválida"))?;
        url.query_pairs_mut()
            .append_pair("fields", "startPageToken");
        let resp = self.send(HttpRequest {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        })?;
        if resp.status != 200 {
            return Err(GDriveError::HttpStatus(resp.status));
        }
        #[derive(Deserialize)]
        struct StartTokenDto {
            #[serde(rename = "startPageToken")]
            start_page_token: String,
        }
        let dto: StartTokenDto = serde_json::from_slice(&resp.body)
            .map_err(|_| GDriveError::InvalidResponse("startPageToken JSON inválido"))?;
        if dto.start_page_token.is_empty() {
            return Err(GDriveError::InvalidResponse("startPageToken vazio"));
        }
        Ok(dto.start_page_token)
    }

    /// Consome todas as páginas de `changes.list` a partir de `start_page_token`.
    pub fn list_changes(&mut self, start_page_token: &str) -> Result<ChangesPage, GDriveError> {
        if start_page_token.is_empty() {
            return Err(GDriveError::InvalidConfig("start_page_token vazio"));
        }
        let mut token = start_page_token.to_string();
        let mut seen_tokens: HashSet<String> = HashSet::new();
        seen_tokens.insert(token.clone());
        let mut all_changes = Vec::new();

        for _ in 0..MAX_LIST_PAGES {
            let mut url = Url::parse(&format!("{DRIVE_API_BASE}/changes"))
                .map_err(|_| GDriveError::InvalidConfig("URL base inválida"))?;
            url.query_pairs_mut()
                .append_pair("pageToken", &token)
                .append_pair("spaces", "drive")
                .append_pair("includeRemoved", "true")
                .append_pair("pageSize", "1000")
                .append_pair(
                    "fields",
                    "nextPageToken,newStartPageToken,changes(changeType,fileId,removed,file(id,name,mimeType,size,parents,createdTime,modifiedTime,headRevisionId,sha256Checksum,appProperties,trashed,explicitlyTrashed))",
                );
            let resp = self.send(HttpRequest {
                method: HttpMethod::Get,
                url: url.into(),
                headers: Vec::new(),
                body: Vec::new(),
            })?;
            if resp.status == 400
                && matches!(
                    extract_google_error_reason(&resp.body).as_deref(),
                    Some("invalidPageToken" | "invalid")
                )
            {
                return Err(GDriveError::TokenOrSessionExpired);
            }
            if resp.status != 200 {
                return Err(GDriveError::HttpStatus(resp.status));
            }
            let dto: DriveChangesDto = serde_json::from_slice(&resp.body)
                .map_err(|_| GDriveError::InvalidResponse("JSON de changes inválido"))?;
            for c in dto.changes {
                validate_drive_id(&c.file_id)?;
                let file = c.file;
                all_changes.push(DriveChange {
                    change_type: c.change_type,
                    file_id: c.file_id,
                    removed: c.removed,
                    trashed: file.as_ref().is_some_and(|f| f.trashed),
                    explicitly_trashed: file.as_ref().is_some_and(|f| f.explicitly_trashed),
                    name: file.as_ref().and_then(|f| f.name.clone()),
                    mime_type: file.as_ref().and_then(|f| f.mime_type.clone()),
                    size: file
                        .as_ref()
                        .and_then(|f| f.size.as_deref())
                        .and_then(|s| s.parse::<u64>().ok()),
                    parents: file.as_ref().map(|f| f.parents.clone()).unwrap_or_default(),
                    created_time_ms: file
                        .as_ref()
                        .and_then(|f| f.created_time.as_deref())
                        .and_then(parse_rfc3339_ms),
                    modified_time_ms: file
                        .as_ref()
                        .and_then(|f| f.modified_time.as_deref())
                        .and_then(parse_rfc3339_ms),
                    head_revision_id: file.as_ref().and_then(|f| f.head_revision_id.clone()),
                    sha256_checksum: file.as_ref().and_then(|f| f.sha256_checksum.clone()),
                    app_properties: file.map(|f| f.app_properties).unwrap_or_default(),
                });
            }
            if let Some(next) = dto.next_page_token.filter(|s| !s.is_empty()) {
                if !seen_tokens.insert(next.clone()) {
                    return Err(GDriveError::InvalidResponse(
                        "ciclo detectado em nextPageToken de changes",
                    ));
                }
                token = next;
                continue;
            }
            let new_token = dto.new_start_page_token.filter(|s| !s.is_empty()).ok_or(
                GDriveError::InvalidResponse(
                    "newStartPageToken ausente na última página de changes",
                ),
            )?;
            return Ok(ChangesPage {
                changes: all_changes,
                new_start_page_token: new_token,
            });
        }
        Err(GDriveError::PaginationLimitExceeded)
    }

    /// Estimativa monotônica do tempo do servidor em ms com base no último cabeçalho `Date` + `Instant::elapsed()`.
    pub fn last_server_time_ms(&self) -> Option<u64> {
        let (anchor_ms, instant) = self.server_clock_anchor?;
        let elapsed_ms = u64::try_from(instant.elapsed().as_millis()).unwrap_or(u64::MAX);
        Some(anchor_ms.saturating_add(elapsed_ms))
    }
}

/// Adaptador `SyncProvider` thread-safe (`Mutex`) sobre `GDriveClient<T>`.
pub struct GDriveSyncAdapter<T: HttpTransport> {
    client: Mutex<GDriveClient<T>>,
}

impl<T: HttpTransport> GDriveSyncAdapter<T> {
    pub fn new(client: GDriveClient<T>) -> Self {
        Self {
            client: Mutex::new(client),
        }
    }

    fn lock_client(&self) -> Result<std::sync::MutexGuard<'_, GDriveClient<T>>, SyncEngineError> {
        self.client
            .lock()
            .map_err(|_| SyncEngineError::Provider("mutex do GDriveClient envenenado".to_string()))
    }
}

fn map_gdrive_error(err: GDriveError) -> SyncEngineError {
    match err {
        GDriveError::Unauthorized => SyncEngineError::ProviderUnauthorized,
        GDriveError::InvalidGrant => SyncEngineError::ProviderInvalidGrant,
        GDriveError::NotFound => SyncEngineError::ProviderNotFound,
        GDriveError::StorageQuotaExceeded => SyncEngineError::ProviderQuotaExceeded,
        GDriveError::TokenOrSessionExpired => SyncEngineError::ProviderCursorExpired,
        GDriveError::UploadSessionExpired => SyncEngineError::ProviderUploadSessionExpired,
        GDriveError::RateLimited { retry_after_secs } => {
            SyncEngineError::ProviderRateLimited { retry_after_secs }
        }
        other => SyncEngineError::Provider(other.to_string()),
    }
}

impl<T: HttpTransport> SyncProvider for GDriveSyncAdapter<T> {
    fn list_children(&self, parent_id: &str) -> Result<Vec<RemoteFileMeta>, SyncEngineError> {
        self.lock_client()?
            .list_children_all_pages(parent_id)
            .map_err(map_gdrive_error)
    }

    fn download_bytes(&self, file_id: &str) -> Result<Vec<u8>, SyncEngineError> {
        self.lock_client()?
            .download_bytes(file_id)
            .map_err(map_gdrive_error)
    }

    fn upload_bytes(
        &mut self,
        parent_id: &str,
        existing_id: Option<&str>,
        name: &str,
        data: &[u8],
    ) -> Result<RemoteFileMeta, SyncEngineError> {
        self.lock_client()?
            .upload_resumable(
                parent_id,
                existing_id,
                name,
                "application/octet-stream",
                data,
            )
            .map_err(map_gdrive_error)
    }

    fn trash_file(&mut self, file_id: &str) -> Result<(), SyncEngineError> {
        self.lock_client()?
            .trash_file(file_id)
            .map_err(map_gdrive_error)
    }

    fn server_time_ms(&self) -> Result<u64, SyncEngineError> {
        self.lock_client()?.last_server_time_ms().ok_or_else(|| {
            SyncEngineError::Provider("cabeçalho Date ainda não observado".to_string())
        })
    }
}
