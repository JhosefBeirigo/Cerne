//! Shell desktop Tauri v2 do Cerne.
//!
//! Conecta a interface React (`app/`) ao núcleo Rust:
//! - Zona Pública: `storage-db` (SQLite bundled WAL + FTS5)
//! - Cofre E2EE: `vault-crypto` (`CVHD` 226 B, Recovery Key, `vault_state.enc` `CVST`)
//!
//! Nota arquitetural: `src-tauri` NÃO depende de `extractors` nem `epub-sanitize`
//! (gate `cargo tree` da Seção 9.4).

#[cfg(target_os = "android")]
mod android_bridge;
mod cloud_providers;
mod gdrive_sync;
mod kwallet;
mod reading_sync;
mod syncthing_bundle;
mod vault_store;
mod worker_client;

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use core_domain::{normalize_logical_path_nfc, validate_entity_id, validate_logical_path};
use rand::RngCore;
use serde::Serialize;
use sha2::{Digest, Sha256};
use storage_db::{NewLocalFile, StorageDb};
use subtle::ConstantTimeEq;
use tauri::{Emitter, Manager, State};
use vault_crypto::{
    Argon2Params, Dek, HEADER_LEN, NameKey, RecoveryKey, Rkw, StateKey, VaultCryptoError,
    VaultHeader, VaultStateEnvelope, VaultStateV1, decode_recovery_key, derive_name_key,
    derive_state_key, load_state, save_state_atomic,
};
use zeroize::Zeroizing;

const MAX_NOTE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
const MAX_COVER_DATA_URL_BYTES: usize = 6 * 1024 * 1024; // 6 MiB base64 (~4.5 MiB imagem)
const MAX_PASSWORD_BYTES: usize = 1024;
const MIN_PASSWORD_CHARS: usize = 10;
const VAULT_AUTO_LOCK_MS: i64 = 5 * 60 * 1000; // 5 min de inatividade

struct UnlockedVault {
    dek: Dek,
    name_key: NameKey,
    state_key: StateKey,
    _rkw: Rkw,
    _header: VaultHeader,
    state: VaultStateV1,
    last_activity_ms: i64,
}

impl UnlockedVault {
    fn is_idle_expired(&self, now: i64) -> bool {
        now.saturating_sub(self.last_activity_ms) >= VAULT_AUTO_LOCK_MS
    }

    fn touch(&mut self, now: i64) {
        self.last_activity_ms = now;
    }
}

fn active_vault_mut(guard: &mut VaultSlot) -> Result<&mut UnlockedVault, String> {
    let now = now_ms();
    let expired = guard
        .session
        .as_ref()
        .is_some_and(|s| s.is_idle_expired(now));
    if expired {
        guard.epoch = guard.epoch.wrapping_add(1);
        guard.session = None;
        return Err("Cofre E2EE trancado automaticamente por inatividade".to_string());
    }
    let session = guard
        .session
        .as_mut()
        .ok_or_else(|| "Cofre E2EE está trancado".to_string())?;
    session.touch(now);
    Ok(session)
}

struct VaultSlot {
    epoch: u64,
    session: Option<UnlockedVault>,
}

struct AppState {
    data_dir: PathBuf,
    db: Mutex<StorageDb>,
    vault: Mutex<VaultSlot>,
    vault_setup_lock: Mutex<()>,
    gdrive_epoch: Mutex<u64>,
    gdrive_sync_active: std::sync::atomic::AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderDto {
    pub id: String,
    pub name: String,
    pub zone: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct DocumentDto {
    pub id: String,
    pub zone: &'static str,
    pub title: String,
    pub logical_path: String,
    pub folder: String,
    pub format: String,
    pub size_bytes: i64,
    pub updated_at_ms: i64,
    pub reading_updated_at_ms: Option<i64>,
    pub reading_percent: f64,
    pub current_page: Option<u32>,
    pub total_pages: Option<u32>,
    pub downloaded: bool,
    pub excerpt: String,
    pub cover_url: Option<String>,
    pub has_cover: bool,
    pub deleted_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibrarySnapshot {
    pub folders: Vec<FolderDto>,
    pub documents: Vec<DocumentDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHitDto {
    pub file_id: String,
    pub relative_path: String,
    pub filename: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct VaultStatus {
    pub has_header: bool,
    pub unlocked: bool,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn random_hex_id(bytes_len: usize) -> Result<String, String> {
    let mut buf = vec![0u8; bytes_len];
    rand::rngs::OsRng
        .try_fill_bytes(&mut buf)
        .map_err(|_| "falha ao obter entropia".to_string())?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn safe_local_file_path(data_dir: &Path, file_id: &str) -> Result<PathBuf, String> {
    validate_entity_id(file_id).map_err(|_| "identificador de arquivo inválido".to_string())?;
    let files_dir = data_dir.join("files");
    let candidate = files_dir.join(file_id);
    if candidate.parent() != Some(files_dir.as_path()) {
        return Err("caminho de arquivo fora do diretório de dados".to_string());
    }
    Ok(candidate)
}

fn safe_cover_file_path(data_dir: &Path, file_id: &str) -> Result<PathBuf, String> {
    validate_entity_id(file_id).map_err(|_| "identificador de arquivo inválido".to_string())?;
    let covers_dir = data_dir.join("covers");
    let candidate = covers_dir.join(format!("{file_id}.cover"));
    if candidate.parent() != Some(covers_dir.as_path()) {
        return Err("caminho de capa fora do diretório de dados".to_string());
    }
    Ok(candidate)
}

fn open_readonly_safe(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    opts.open(path)
}

fn is_valid_cover_data_url(url: &str) -> bool {
    if url.len() > MAX_COVER_DATA_URL_BYTES {
        return false;
    }
    // Verifica prefixo + assinatura mágica base64 (PNG=iVBORw0K, JPEG=/9j/, WebP=UklGR).
    if let Some(b64) = url.strip_prefix("data:image/png;base64,") {
        return b64.starts_with("iVBORw0K");
    }
    if let Some(b64) = url.strip_prefix("data:image/jpeg;base64,") {
        return b64.starts_with("/9j/");
    }
    if let Some(b64) = url.strip_prefix("data:image/webp;base64,") {
        return b64.starts_with("UklGR");
    }
    false
}

fn read_cover_data_url(data_dir: &Path, file_id: &str) -> Option<String> {
    let path = safe_cover_file_path(data_dir, file_id).ok()?;
    let file = open_readonly_safe(&path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    file.take(MAX_COVER_DATA_URL_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() > MAX_COVER_DATA_URL_BYTES {
        return None;
    }
    String::from_utf8(buf)
        .ok()
        .filter(|s| is_valid_cover_data_url(s))
}

fn parse_page_position(pos_ref: Option<&str>) -> (Option<u32>, Option<u32>) {
    let Some(raw) = pos_ref else {
        return (None, None);
    };
    let Some(rest) = raw.strip_prefix("page:") else {
        return (None, None);
    };
    let Some((cur, tot)) = rest.split_once('/') else {
        return (None, None);
    };
    match (cur.parse::<u32>().ok(), tot.parse::<u32>().ok()) {
        (Some(c), Some(t)) if c >= 1 && t >= 1 && c <= t => (Some(c), Some(t)),
        _ => (None, None),
    }
}

fn default_data_dir() -> Result<PathBuf, String> {
    if let Some(custom) = std::env::var_os("CERNE_DATA_DIR") {
        let p = PathBuf::from(custom);
        if p.as_os_str().is_empty() || !p.is_absolute() {
            return Err("CERNE_DATA_DIR deve ser um caminho absoluto não-vazio".to_string());
        }
        return Ok(p);
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        let p = PathBuf::from(xdg);
        if !p.as_os_str().is_empty() && p.is_absolute() {
            return Ok(p.join("cerne"));
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let p = PathBuf::from(home);
        if !p.as_os_str().is_empty() && p.is_absolute() {
            return Ok(p.join(".local/share/cerne"));
        }
    }
    Err("não foi possível determinar o diretório de dados do usuário".to_string())
}

fn ensure_private_dir(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err("diretório de dados inválido".to_string());
            }
        }
        Err(_) => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(path)
                .map_err(|_| "falha ao criar diretório de dados".to_string())?;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)
            .map_err(|_| "diretório de dados inválido".to_string())?;
        dir.set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(|_| "falha ao proteger permissões do diretório de dados".to_string())?;
    }
    Ok(())
}

fn write_private_file_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| "caminho de arquivo inválido".to_string())?;
    ensure_private_dir(parent)?;

    let suffix = random_hex_id(8)?;
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp_path = parent.join(format!(".{fname}.{suffix}.tmp"));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("falha ao gravar arquivo local".to_string());
    }

    if fs::rename(&tmp_path, path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        return Err("falha ao finalizar gravação atômica".to_string());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(parent)
            .map_err(|_| "falha ao abrir diretório pai".to_string())?;
        dir.sync_all()
            .map_err(|_| "falha ao sincronizar diretório pai".to_string())?;
    }
    Ok(())
}

fn read_header_bounded(path: &Path) -> Result<[u8; HEADER_LEN], String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts
        .open(path)
        .map_err(|_| "Cofre ainda não inicializado".to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| "falha ao ler metadados do header".to_string())?;
    if !meta.is_file() {
        return Err("header do Cofre inválido".to_string());
    }
    let mut buf = Vec::with_capacity(HEADER_LEN + 1);
    file.take(HEADER_LEN as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "falha ao ler header do Cofre".to_string())?;
    let arr: [u8; HEADER_LEN] = buf
        .try_into()
        .map_err(|_| "header do Cofre inválido".to_string())?;
    Ok(arr)
}

fn read_note_excerpt(data_dir: &Path, file_id: &str) -> String {
    let Ok(path) = safe_local_file_path(data_dir, file_id) else {
        return String::new();
    };
    let Ok(file) = open_readonly_safe(&path) else {
        return String::new();
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return String::new();
    }
    let mut buf = Vec::with_capacity(512);
    if file.take(512).read_to_end(&mut buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).chars().take(160).collect()
}

fn ext_to_format(ext: &str) -> String {
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => "PDF",
        "epub" => "EPUB",
        "docx" => "DOCX",
        "odt" => "ODT",
        "xlsx" => "XLSX",
        "ods" => "ODS",
        "xls" => "XLS",
        "html" | "xhtml" | "htm" => "HTML",
        "md" => "MD",
        _ => "TXT",
    }
    .to_string()
}

fn ext_to_mime(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "pdf" => "application/pdf",
        "epub" => "application/epub+zip",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "odt" => "application/vnd.oasis.opendocument.text",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "xls" => "application/vnd.ms-excel",
        "html" | "xhtml" => "application/xhtml+xml",
        "htm" => "text/html",
        "md" => "text/markdown",
        _ => "text/plain",
    }
}

fn header_cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("vault_header.cache")
}

fn state_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("vault_state.enc")
}

fn display_title_from_filename(filename: &str) -> String {
    match filename.rsplit_once('.') {
        Some(("", _)) | None => filename.to_string(),
        Some((stem, _)) => stem.to_string(),
    }
}

fn ensure_default_folders(db: &mut StorageDb) -> Result<(), String> {
    let existing = db
        .list_user_folders()
        .map_err(|_| "falha ao consultar pastas".to_string())?;
    if !existing.is_empty() {
        return Ok(());
    }
    let t = now_ms();
    for (id, name) in [
        ("livros", "Livros"),
        ("artigos", "Artigos"),
        ("notas", "Notas"),
    ] {
        db.create_user_folder(id, name, t)
            .map_err(|_| "falha ao criar pasta inicial".to_string())?;
    }
    Ok(())
}

fn validate_password_policy(password: &str) -> Result<(), String> {
    if password.len() > MAX_PASSWORD_BYTES {
        return Err("senha-mestra excede o tamanho máximo permitido".to_string());
    }
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(format!(
            "a senha-mestra deve ter pelo menos {MIN_PASSWORD_CHARS} caracteres"
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn harden_linux_process() {
    use rustix::process::{Resource, Rlimit, setrlimit};
    let _ = setrlimit(
        Resource::Core,
        Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    );
    #[cfg(not(debug_assertions))]
    {
        let _ =
            rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
    }
}

#[cfg(not(target_os = "linux"))]
fn harden_linux_process() {}

#[tauri::command]
fn list_library(state: State<'_, AppState>) -> Result<LibrarySnapshot, String> {
    let (folders, mut files) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let folders = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?;
        let mut active = db
            .list_active_files()
            .map_err(|_| "falha ao listar arquivos".to_string())?;
        let trashed = db
            .list_trashed_files()
            .map_err(|_| "falha ao listar lixeira".to_string())?;
        active.extend(trashed);
        (folders, active)
    };
    let folder_dtos = folders
        .into_iter()
        .map(|f| FolderDto {
            id: f.id,
            name: f.name,
            zone: "public",
        })
        .collect();
    let doc_dtos = files
        .drain(..)
        .map(|f| {
            let excerpt = if !f.is_deleted
                && matches!(f.extension.to_ascii_lowercase().as_str(), "md" | "txt")
            {
                read_note_excerpt(&state.data_dir, &f.id)
            } else {
                String::new()
            };
            let (current_page, total_pages) =
                parse_page_position(f.reading_position_ref.as_deref());
            let has_cover = !f.is_deleted
                && safe_cover_file_path(&state.data_dir, &f.id)
                    .map(|p| p.is_file())
                    .unwrap_or(false);
            DocumentDto {
                id: f.id,
                zone: "public",
                title: display_title_from_filename(&f.filename),
                logical_path: f.relative_path,
                folder: f.parent_folder_id.unwrap_or_default(),
                format: ext_to_format(&f.extension),
                size_bytes: f.size_bytes,
                updated_at_ms: f.local_mtime_ms.unwrap_or(0),
                reading_updated_at_ms: f.reading_updated_at_ms,
                reading_percent: f.reading_percent,
                current_page,
                total_pages,
                downloaded: f.is_downloaded,
                excerpt,
                // Capas são carregadas sob demanda via `get_cover` para evitar JSON de dezenas de MB no IPC.
                cover_url: None,
                has_cover,
                deleted_at: if f.is_deleted {
                    Some("Lixeira".to_string())
                } else {
                    None
                },
            }
        })
        .collect();
    Ok(LibrarySnapshot {
        folders: folder_dtos,
        documents: doc_dtos,
    })
}

#[tauri::command]
fn search_library(state: State<'_, AppState>, query: String) -> Result<Vec<SearchHitDto>, String> {
    let db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let hits = db
        .search_combined_literal(&query, 50)
        .map_err(|_| "consulta de busca inválida".to_string())?;
    Ok(hits
        .into_iter()
        .map(|h| SearchHitDto {
            file_id: h.file_id,
            relative_path: h.relative_path,
            filename: h.filename,
            snippet: h.snippet,
        })
        .collect())
}

#[tauri::command]
fn create_folder(state: State<'_, AppState>, name: String) -> Result<FolderDto, String> {
    let clean = normalize_logical_path_nfc(name.trim());
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let id = format!("fld-{}", random_hex_id(8)?);
    let rec = db
        .create_user_folder(&id, &clean, now_ms())
        .map_err(|_| "nome de pasta inválido ou já existente".to_string())?;
    Ok(FolderDto {
        id: rec.id,
        name: rec.name,
        zone: "public",
    })
}

#[tauri::command]
fn rename_folder(
    state: State<'_, AppState>,
    folder_id: String,
    name: String,
) -> Result<(), String> {
    validate_entity_id(&folder_id).map_err(|_| "identificador de pasta inválido".to_string())?;
    let clean = normalize_logical_path_nfc(name.trim());
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.rename_user_folder(&folder_id, &clean)
        .map_err(|_| "não foi possível renomear a pasta".to_string())
}

#[tauri::command]
fn delete_folder(state: State<'_, AppState>, folder_id: String) -> Result<(), String> {
    validate_entity_id(&folder_id).map_err(|_| "identificador de pasta inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let now = now_ms();
    let deleted_ids = db
        .soft_delete_user_folder(&folder_id, now)
        .map_err(|_| "não foi possível excluir a pasta".to_string())?;
    for id in deleted_ids {
        let _ = db.enqueue_outbox_file("TRASH", &id, None, now);
    }
    Ok(())
}

#[tauri::command]
fn create_note(
    state: State<'_, AppState>,
    title: String,
    content: String,
    folder_id: String,
) -> Result<DocumentDto, String> {
    validate_entity_id(&folder_id).map_err(|_| "pasta selecionada inválida".to_string())?;
    let clean_title = normalize_logical_path_nfc(title.trim());
    if clean_title.is_empty()
        || clean_title == "."
        || clean_title == ".."
        || clean_title.contains('/')
        || clean_title.contains('\\')
    {
        return Err("título de nota inválido".to_string());
    }
    let bytes = content.as_bytes();
    if bytes.len() > MAX_NOTE_BYTES {
        return Err("a nota excede o limite de 2 MiB".to_string());
    }
    let size_bytes = i64::try_from(bytes.len()).map_err(|_| "tamanho inválido".to_string())?;

    let folder = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let folders = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?;
        folders
            .into_iter()
            .find(|f| f.id == folder_id)
            .ok_or_else(|| "pasta selecionada não encontrada".to_string())?
    };

    let filename = if clean_title.to_ascii_lowercase().ends_with(".md") {
        clean_title.clone()
    } else {
        format!("{clean_title}.md")
    };
    let relative_path = format!("{}/{filename}", folder.logical_path);
    validate_logical_path(&relative_path).map_err(|_| "caminho lógico inválido".to_string())?;

    let id = format!("doc-{}", random_hex_id(16)?);
    let digest = sha256_hex(bytes);
    let target_file = safe_local_file_path(&state.data_dir, &id)?;
    write_private_file_atomic(&target_file, bytes)?;

    let now = now_ms();
    let insert_res = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let r = db.insert_local_file(&NewLocalFile {
            id: &id,
            parent_folder_id: Some(&folder.id),
            relative_path: &relative_path,
            filename: &filename,
            extension: "md",
            mime_type: ext_to_mime("md"),
            size_bytes,
            sha256: &digest,
            now_ms: now,
            body_text: Some(&content),
        });
        if r.is_ok() {
            let _ = db.enqueue_outbox_file("UPLOAD", &id, None, now);
        }
        r
    };
    if insert_res.is_err() {
        let _ = fs::remove_file(&target_file);
        return Err("não foi possível registrar a nota".to_string());
    }

    Ok(DocumentDto {
        id,
        zone: "public",
        title: display_title_from_filename(&filename),
        logical_path: relative_path,
        folder: folder.id,
        format: "MD".to_string(),
        size_bytes,
        updated_at_ms: now,
        reading_updated_at_ms: None,
        reading_percent: 0.0,
        current_page: None,
        total_pages: None,
        downloaded: true,
        excerpt: content.chars().take(160).collect(),
        cover_url: None,
        has_cover: false,
        deleted_at: None,
    })
}

fn decode_b64_chunk(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut buf = [0u8; 4];
    let mut len = 0usize;
    let mut pad = 0usize;
    for &b in bytes {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            buf[len] = 0;
            len += 1;
        } else if let Some(v) = val(b) {
            buf[len] = v;
            len += 1;
        } else {
            return Err("chunk base64 inválido".to_string());
        }
        if len == 4 {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            if pad < 2 {
                out.push((buf[1] << 4) | (buf[2] >> 2));
            }
            if pad < 1 {
                out.push((buf[2] << 6) | buf[3]);
            }
            len = 0;
            pad = 0;
        }
    }
    if len != 0 {
        return Err("chunk base64 incompleto".to_string());
    }
    Ok(out)
}

fn safe_upload_tmp_path(data_dir: &Path, upload_id: &str) -> Result<PathBuf, String> {
    if !upload_id.starts_with("up-")
        || upload_id.len() > 48
        || !upload_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
    {
        return Err("identificador de upload inválido".to_string());
    }
    let dir = data_dir.join("tmp");
    fs::create_dir_all(&dir).map_err(|_| "falha ao criar pasta temporária".to_string())?;
    Ok(dir.join(upload_id))
}

#[tauri::command]
fn import_file_init(state: State<'_, AppState>) -> Result<String, String> {
    let id = format!("up-{}", random_hex_id(16)?);
    let path = safe_upload_tmp_path(&state.data_dir, &id)?;
    fs::File::create(&path).map_err(|_| "falha ao iniciar upload temporário".to_string())?;
    Ok(id)
}

#[tauri::command]
fn import_file_chunk(
    state: State<'_, AppState>,
    upload_id: String,
    chunk_b64: String,
) -> Result<(), String> {
    use std::io::Write;
    let path = safe_upload_tmp_path(&state.data_dir, &upload_id)?;
    let decoded = decode_b64_chunk(&chunk_b64)?;
    let meta = fs::metadata(&path).map_err(|_| "upload temporário não encontrado".to_string())?;
    if meta.len().saturating_add(decoded.len() as u64) > MAX_IMPORT_BYTES as u64 {
        let _ = fs::remove_file(&path);
        return Err("arquivo excede o limite de 64 MiB".to_string());
    }
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|_| "falha ao gravar chunk temporário".to_string())?;
    f.write_all(&decoded)
        .map_err(|_| "falha ao gravar dados do arquivo".to_string())?;
    Ok(())
}

#[tauri::command]
fn import_file_abort(state: State<'_, AppState>, upload_id: String) -> Result<(), String> {
    if let Ok(path) = safe_upload_tmp_path(&state.data_dir, &upload_id) {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[tauri::command]
async fn import_file_commit(
    state: State<'_, AppState>,
    upload_id: String,
    filename: String,
    folder_id: String,
) -> Result<DocumentDto, String> {
    let path = safe_upload_tmp_path(&state.data_dir, &upload_id)?;
    let bytes = fs::read(&path).map_err(|_| "falha ao ler arquivo temporário".to_string())?;
    let _ = fs::remove_file(&path);
    import_file(state, filename, bytes, folder_id).await
}

/// Importa um arquivo local (PDF, EPUB, DOCX, MD, TXT) para a Zona Pública, persiste em disco/SQLite
/// e extrai texto para o FTS5 usando o processo isolado `cerne-indexer-worker`.
#[tauri::command]
async fn import_file(
    state: State<'_, AppState>,
    filename: String,
    bytes: Vec<u8>,
    folder_id: String,
) -> Result<DocumentDto, String> {
    validate_entity_id(&folder_id).map_err(|_| "pasta selecionada inválida".to_string())?;
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("arquivo excede o limite de 64 MiB".to_string());
    }
    let clean_name = normalize_logical_path_nfc(filename.trim());
    if clean_name.is_empty()
        || clean_name == "."
        || clean_name == ".."
        || clean_name.contains('/')
        || clean_name.contains('\\')
    {
        return Err("nome de arquivo inválido".to_string());
    }
    let ext = clean_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "pdf"
            | "epub"
            | "docx"
            | "odt"
            | "xlsx"
            | "ods"
            | "xls"
            | "md"
            | "txt"
            | "html"
            | "xhtml"
            | "htm"
    ) {
        return Err("formato de arquivo não suportado".to_string());
    }
    let size_bytes = i64::try_from(bytes.len()).map_err(|_| "tamanho inválido".to_string())?;

    let (folder, relative_path) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let folder = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?
            .into_iter()
            .find(|f| f.id == folder_id)
            .ok_or_else(|| "pasta selecionada não encontrada".to_string())?;
        let relative_path = format!("{}/{clean_name}", folder.logical_path);
        validate_logical_path(&relative_path).map_err(|_| "caminho lógico inválido".to_string())?;
        if db
            .has_active_path(&relative_path)
            .map_err(|_| "falha ao validar duplicidade".to_string())?
        {
            return Err("já existe um arquivo com esse nome nesta pasta".to_string());
        }
        (folder, relative_path)
    };

    let id = format!("doc-{}", random_hex_id(16)?);
    let digest = sha256_hex(&bytes);
    let target_file = safe_local_file_path(&state.data_dir, &id)?;
    write_private_file_atomic(&target_file, &bytes)?;

    let inline_body = if matches!(ext.as_str(), "md" | "txt") && bytes.len() <= MAX_NOTE_BYTES {
        std::str::from_utf8(&bytes).ok().map(ToString::to_string)
    } else {
        None
    };

    let insert_res = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.insert_local_file(&NewLocalFile {
            id: &id,
            parent_folder_id: Some(&folder.id),
            relative_path: &relative_path,
            filename: &clean_name,
            extension: &ext,
            mime_type: ext_to_mime(&ext),
            size_bytes,
            sha256: &digest,
            now_ms: now_ms(),
            body_text: inline_body.as_deref(),
        })
    };
    if insert_res.is_err() {
        let _ = fs::remove_file(&target_file);
        return Err("não foi possível registrar o arquivo importado".to_string());
    }

    // Extração isolada fora do processo principal para EPUB/HTML/DOCX/ODT/planilhas (e texto se exceder inline).
    let worker_fmt = match ext.as_str() {
        "epub" => Some("epub"),
        "docx" => Some("docx"),
        "odt" => Some("odt"),
        "xlsx" | "ods" | "xls" => Some("spreadsheet"),
        "html" | "xhtml" | "htm" => Some("html"),
        "md" | "txt" if inline_body.is_none() => Some("plain"),
        _ => None,
    };
    let (max_index_bytes, allowed_formats) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        load_index_policy(&db)
    };
    let mut excerpt = inline_body
        .as_deref()
        .map(|s| s.chars().take(160).collect::<String>())
        .unwrap_or_default();

    if let Some(fmt_str) = worker_fmt.filter(|_| should_index_ext(&ext, &allowed_formats)) {
        let path_clone = target_file.clone();
        if let Ok(Ok(extracted)) = tauri::async_runtime::spawn_blocking(move || {
            worker_client::extract_file_isolated(&path_clone, fmt_str, max_index_bytes)
        })
        .await
        {
            if !extracted.is_empty() {
                excerpt = extracted.chars().take(160).collect();
                if let Ok(mut db) = state.db.lock() {
                    let _ = db.update_file_extracted_body(&id, &extracted);
                }
            }
        }
    }

    if let Ok(mut db) = state.db.lock() {
        let _ = db.enqueue_outbox_file("UPLOAD", &id, None, now_ms());
    }

    Ok(DocumentDto {
        id,
        zone: "public",
        title: display_title_from_filename(&clean_name),
        logical_path: relative_path,
        folder: folder.id,
        format: ext_to_format(&ext),
        size_bytes,
        updated_at_ms: now_ms(),
        reading_updated_at_ms: None,
        reading_percent: 0.0,
        current_page: None,
        total_pages: None,
        downloaded: true,
        excerpt,
        cover_url: None,
        has_cover: false,
        deleted_at: None,
    })
}

/// Lê os bytes brutos de um arquivo ativo da Zona Pública em `spawn_blocking` usando IPC binário nativo.
#[tauri::command]
async fn read_document_bytes(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<tauri::ipc::Response, String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let exists = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !exists {
        return Err("documento não encontrado".to_string());
    }
    let buf = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let file = open_readonly_safe(&target_file)
            .map_err(|_| "não foi possível abrir o arquivo local".to_string())?;
        let meta = file
            .metadata()
            .map_err(|_| "falha ao ler metadados do arquivo".to_string())?;
        if !meta.is_file() {
            return Err("arquivo local inválido".to_string());
        }
        if meta.len() > MAX_IMPORT_BYTES as u64 {
            return Err("arquivo excede o limite de leitura".to_string());
        }
        let mut buf = Vec::new();
        file.take(MAX_IMPORT_BYTES as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|_| "falha ao ler bytes do arquivo".to_string())?;
        if buf.len() > MAX_IMPORT_BYTES {
            return Err("arquivo excede o limite de leitura".to_string());
        }
        Ok(buf)
    })
    .await
    .map_err(|_| "falha na tarefa de leitura do arquivo".to_string())??;
    Ok(tauri::ipc::Response::new(buf))
}

#[tauri::command]
fn update_reading_progress(
    state: State<'_, AppState>,
    file_id: String,
    percent: f64,
    page: u32,
    total_pages: u32,
    cfi: Option<String>,
) -> Result<bool, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
        return Err("percentual de leitura inválido".to_string());
    }
    if page == 0 || total_pages == 0 || page > total_pages {
        return Err("intervalo de página inválido".to_string());
    }
    let clean_cfi = cfi
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 2048 && !s.chars().any(|c| c.is_control()))
        .map(ToOwned::to_owned);
    let pos_ref = format!("page:{page}/{total_pages}");
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;

    // Evita atualizar `updated_at_ms` quando o usuário apenas abriu o livro na mesma posição
    // já salva (impede que abrir um livro sem ler sobrescreva progresso mais recente de outro aparelho).
    let cfi_key = format!("reader.cfi.{file_id}");
    let existing_prog = db.get_reading_progress(&file_id).ok().flatten();
    let existing_cfi = db
        .get_setting(&cfi_key)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let same_progress = existing_prog
        .as_ref()
        .is_some_and(|(cur_pos, cur_pct, _)| {
            cur_pos == &pos_ref && (cur_pct - percent).abs() < 0.01
        });
    let same_cfi = match (&clean_cfi, &existing_cfi) {
        (Some(new_c), Some(old_c)) => new_c == old_c,
        (None, _) => true,
        (Some(_), None) => false,
    };
    if same_progress && same_cfi {
        return Ok(false);
    }

    let ok = db
        .upsert_reading_progress(&file_id, percent, &pos_ref, now_ms())
        .map_err(|_| "não foi possível salvar o progresso de leitura".to_string())?;
    if !ok {
        return Err("documento não encontrado".to_string());
    }
    if let Some(ref c) = clean_cfi {
        let _ = db.set_setting(&cfi_key, c);
    }
    Ok(true)
}

#[tauri::command]
async fn get_cover(state: State<'_, AppState>, file_id: String) -> Result<Option<String>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(read_cover_data_url(&data_dir, &file_id)))
        .await
        .map_err(|_| "falha ao ler capa local".to_string())?
}

#[tauri::command]
async fn save_cover(
    state: State<'_, AppState>,
    file_id: String,
    cover_data_url: String,
) -> Result<(), String> {
    let cover_path = safe_cover_file_path(&state.data_dir, &file_id)?;
    let exists = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !exists {
        return Err("documento não encontrado".to_string());
    }
    if cover_data_url.is_empty() {
        return tauri::async_runtime::spawn_blocking(move || match fs::remove_file(&cover_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err("falha ao remover capa local".to_string()),
        })
        .await
        .map_err(|_| "falha na tarefa de remoção de capa".to_string())?;
    }
    if !is_valid_cover_data_url(&cover_data_url) {
        return Err("capa inválida ou excede 6 MiB (use PNG, JPEG ou WebP)".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        write_private_file_atomic(&cover_path, cover_data_url.as_bytes())
    })
    .await
    .map_err(|_| "falha na tarefa de gravação de capa".to_string())?
}

#[tauri::command]
fn read_note_content(state: State<'_, AppState>, file_id: String) -> Result<String, String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let exists = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !exists {
        return Err("documento não encontrado".to_string());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = opts
        .open(&target_file)
        .map_err(|_| "não foi possível abrir o arquivo local".to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| "falha ao ler metadados do arquivo".to_string())?;
    if !meta.is_file() {
        return Err("arquivo local inválido".to_string());
    }
    let mut buf = Vec::new();
    file.take(MAX_NOTE_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "falha ao ler conteúdo do arquivo".to_string())?;
    if buf.len() > MAX_NOTE_BYTES {
        return Err("a nota excede o limite de 2 MiB".to_string());
    }
    String::from_utf8(buf).map_err(|_| "conteúdo do arquivo não é UTF-8 válido".to_string())
}

#[tauri::command]
fn update_note(state: State<'_, AppState>, file_id: String, content: String) -> Result<(), String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let bytes = content.as_bytes();
    if bytes.len() > MAX_NOTE_BYTES {
        return Err("a nota excede o limite de 2 MiB".to_string());
    }
    let size_bytes = i64::try_from(bytes.len()).map_err(|_| "tamanho inválido".to_string())?;
    let digest = sha256_hex(bytes);

    // Verifica existência ativa no DB ANTES de gravar no disco (evita arquivos órfãos).
    {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let active = db
            .has_active_file(&file_id)
            .map_err(|_| "falha ao consultar banco".to_string())?;
        if !active {
            return Err("documento não encontrado".to_string());
        }
    }
    write_private_file_atomic(&target_file, bytes)?;

    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let now = now_ms();
    db.update_file_content(&file_id, &content, size_bytes, &digest, now)
        .map_err(|_| "não foi possível atualizar a nota".to_string())?;
    let _ = db.enqueue_outbox_file("UPLOAD", &file_id, None, now);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SaveQuoteResult {
    pub note_id: String,
    pub note_title: String,
    pub created: bool,
}

fn sanitize_external_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '-',
            _ if c.is_control() => ' ',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "documento".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Salva uma citação de um livro em uma nota Markdown dedicada (`Citações — <Livro>.md`).
/// Se a nota daquele livro já existir, acrescenta a nova citação dentro dela.
#[tauri::command]
fn save_book_quote(
    state: State<'_, AppState>,
    book_title: String,
    quote: String,
    author: Option<String>,
    page: Option<u32>,
    comment: Option<String>,
) -> Result<SaveQuoteResult, String> {
    let clean_quote = quote.trim();
    if clean_quote.is_empty() {
        return Err("selecione um trecho para salvar como citação".to_string());
    }
    let mut clean_book = sanitize_external_filename(&book_title);
    while clean_book.len() > 100 {
        clean_book.pop();
    }
    let clean_book = clean_book.trim().to_string();
    let note_title = format!("Citações — {clean_book}");
    let target_filename = normalize_logical_path_nfc(&format!("{note_title}.md"));

    let mut meta_parts: Vec<String> = Vec::new();
    if let Some(p) = page.filter(|p| *p > 0) {
        meta_parts.push(format!("pág. {p}"));
    }
    let now = now_ms();
    let block_quote: String = clean_quote
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut entry = format!("\n{block_quote}\n");
    if !meta_parts.is_empty() {
        entry.push_str(&format!("> — {}\n", meta_parts.join(" · ")));
    }
    if let Some(c) = comment.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        entry.push_str(&format!("\n*Nota:* {c}\n"));
    }

    let existing = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let files = db
            .list_active_files()
            .map_err(|_| "falha ao listar arquivos".to_string())?;
        files.into_iter().find(|f| {
            f.extension.eq_ignore_ascii_case("md")
                && f.filename.eq_ignore_ascii_case(&target_filename)
        })
    };

    if let Some(existing_file) = existing {
        let target_path = safe_local_file_path(&state.data_dir, &existing_file.id)?;
        let current = fs::read_to_string(&target_path).unwrap_or_default();
        let separator = if current.trim_end().is_empty() {
            ""
        } else {
            "\n---\n"
        };
        let next_content = format!("{}{separator}{entry}", current.trim_end());
        let bytes = next_content.as_bytes();
        if bytes.len() > MAX_NOTE_BYTES {
            return Err("a nota de citações deste livro atingiu o limite de 2 MiB".to_string());
        }
        let size_bytes = i64::try_from(bytes.len()).map_err(|_| "tamanho inválido".to_string())?;
        let digest = sha256_hex(bytes);
        write_private_file_atomic(&target_path, bytes)?;
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.update_file_content(&existing_file.id, &next_content, size_bytes, &digest, now)
            .map_err(|_| "falha ao atualizar nota de citações".to_string())?;
        let _ = db.enqueue_outbox_file("UPLOAD", &existing_file.id, None, now);
        return Ok(SaveQuoteResult {
            note_id: existing_file.id,
            note_title,
            created: false,
        });
    }

    // Garante uma pasta de notas/citações existente.
    let folder = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let folders = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?;
        if let Some(f) = folders
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case("Citações") || f.name.eq_ignore_ascii_case("Citacoes"))
            .or_else(|| folders.iter().find(|f| f.name.eq_ignore_ascii_case("Notas")))
            .cloned()
        {
            f
        } else {
            let folder_id = format!("fld-{}", random_hex_id(8)?);
            db.create_user_folder(&folder_id, "Citações", now)
                .map_err(|_| "não foi possível criar pasta Citações".to_string())?;
            db.list_user_folders()
                .map_err(|_| "falha ao listar pastas".to_string())?
                .into_iter()
                .find(|f| f.id == folder_id)
                .or_else(|| folders.into_iter().next())
                .ok_or_else(|| "nenhuma pasta disponível para salvar citações".to_string())?
        }
    };

    let mut initial = format!("# {clean_book}\n");
    if let Some(a) = author.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        initial.push_str(&format!("*{a}*\n"));
    }
    initial.push_str(&entry);

    let bytes = initial.as_bytes();
    let size_bytes = i64::try_from(bytes.len()).map_err(|_| "tamanho inválido".to_string())?;
    let relative_path = normalize_logical_path_nfc(&format!("{}/{target_filename}", folder.logical_path));
    validate_logical_path(&relative_path).map_err(|_| "caminho lógico inválido".to_string())?;

    let id = format!("doc-{}", random_hex_id(16)?);
    let digest = sha256_hex(bytes);
    let target_file = safe_local_file_path(&state.data_dir, &id)?;
    write_private_file_atomic(&target_file, bytes)?;

    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.insert_local_file(&NewLocalFile {
        id: &id,
        parent_folder_id: Some(&folder.id),
        relative_path: &relative_path,
        filename: &target_filename,
        extension: "md",
        mime_type: ext_to_mime("md"),
        size_bytes,
        sha256: &digest,
        now_ms: now,
        body_text: Some(&initial),
    })
    .map_err(|_| {
        let _ = fs::remove_file(&target_file);
        "não foi possível registrar a nota de citações".to_string()
    })?;
    let _ = db.enqueue_outbox_file("UPLOAD", &id, None, now);

    Ok(SaveQuoteResult {
        note_id: id,
        note_title,
        created: true,
    })
}

/// Exporta o documento para uma pasta temporária com sidecar `.sdr/metadata.<ext>.lua` (compatível
/// com KOReader) contendo a página/percentual atual, e abre em um visualizador externo.
#[tauri::command]
fn open_in_external_viewer(
    state: State<'_, AppState>,
    file_id: String,
    page: Option<u32>,
    percent: Option<f64>,
) -> Result<String, String> {
    let src_path = safe_local_file_path(&state.data_dir, &file_id)?;
    if !src_path.is_file() {
        return Err("arquivo local não encontrado".to_string());
    }
    let rec = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.list_active_files()
            .map_err(|_| "falha ao consultar biblioteca".to_string())?
            .into_iter()
            .find(|f| f.id == file_id)
            .ok_or_else(|| "documento não encontrado".to_string())?
    };

    let ext = rec.extension.to_ascii_lowercase();
    let safe_name = sanitize_external_filename(&rec.filename);
    let final_name = if safe_name.to_ascii_lowercase().ends_with(&format!(".{ext}")) {
        safe_name
    } else {
        format!("{safe_name}.{ext}")
    };
    let stem = Path::new(&final_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("documento");

    let ext_dir = state.data_dir.join("external_open");
    fs::create_dir_all(&ext_dir)
        .map_err(|_| "falha ao criar pasta temporária de abertura externa".to_string())?;
    let dst_path = ext_dir.join(&final_name);
    fs::copy(&src_path, &dst_path)
        .map_err(|_| "falha ao copiar arquivo para abertura externa".to_string())?;

    let (saved_page, _saved_total) = parse_page_position(rec.reading_position_ref.as_deref());
    let effective_page = page.filter(|p| *p > 0).or(saved_page).unwrap_or(0);
    let effective_pct = percent
        .unwrap_or(rec.reading_percent)
        .clamp(0.0, 100.0)
        / 100.0;

    // Exporta sidecar KOReader open-source (.sdr/metadata.<ext>.lua)
    let sdr_dir = ext_dir.join(format!("{stem}.sdr"));
    if fs::create_dir_all(&sdr_dir).is_ok() {
        let mut lua = String::from("-- Exportado pelo Cerne (compatível com KOReader)\nreturn {\n");
        lua.push_str(&format!("    [\"percent_finished\"] = {effective_pct:.6},\n"));
        lua.push_str("    [\"summary\"] = {\n        [\"status\"] = \"reading\",\n    },\n");
        if effective_page > 0 {
            lua.push_str(&format!("    [\"last_page\"] = {effective_page},\n"));
        }
        if let Some(pos) = rec.reading_position_ref.as_deref() {
            if pos.starts_with("epubcfi(") {
                let escaped = pos.replace('\\', "\\\\").replace('"', "\\\"");
                lua.push_str(&format!("    [\"cerne_epubcfi\"] = \"{escaped}\",\n"));
            }
        }
        lua.push_str("}\n");
        let _ = fs::write(sdr_dir.join(format!("metadata.{ext}.lua")), lua);
    }

    #[cfg(target_os = "android")]
    {
        android_bridge::open_external_file(
            &dst_path.to_string_lossy(),
            &rec.mime_type,
            effective_page,
        )?;
        return Ok("Aberto no seletor de visualizadores do Android".to_string());
    }

    #[cfg(not(target_os = "android"))]
    {
        use std::process::{Command, Stdio};
        let path_str = dst_path.to_string_lossy().to_string();

        // Em PDF com página conhecida, tenta leitores Linux que aceitam flag de página.
        if ext == "pdf" && effective_page > 0 {
            let page_str = effective_page.to_string();
            let candidates: &[(&str, &[&str])] = &[
                ("okular", &["-p", &page_str, &path_str]),
                ("evince", &["-p", &page_str, &path_str]),
                ("zathura", &["-P", &page_str, &path_str]),
                ("mupdf", &[&path_str, &page_str]),
            ];
            for (bin, args) in candidates {
                if let Ok(mut cmd) = Command::new(bin)
                    .args(*args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                {
                    if let Ok(Some(status)) = cmd.try_wait() {
                        if !status.success() {
                            continue;
                        }
                    }
                    return Ok(format!("Aberto em {bin} na página {effective_page}"));
                }
            }
        }

        Command::new("xdg-open")
            .arg(&path_str)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("falha ao abrir visualizador externo: {e}"))?;
        if effective_page > 0 {
            Ok(format!(
                "Aberto no aplicativo padrão (sidecar .sdr exportado com pág. {effective_page})"
            ))
        } else {
            Ok("Aberto no aplicativo padrão (sidecar .sdr exportado)".to_string())
        }
    }
}

#[tauri::command]
fn rename_document(
    state: State<'_, AppState>,
    file_id: String,
    title: String,
) -> Result<String, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let clean = normalize_logical_path_nfc(title.trim());
    if clean.is_empty() || clean.contains('/') || clean.contains('\\') {
        return Err("nome de documento inválido".to_string());
    }
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let now = now_ms();
    let new_rel = db
        .rename_file(&file_id, &clean, now)
        .map_err(|_| "não foi possível renomear o documento".to_string())?;
    let _ = db.enqueue_outbox_file("MOVE_RENAME", &file_id, None, now);
    Ok(new_rel)
}

#[tauri::command]
fn move_document(
    state: State<'_, AppState>,
    file_id: String,
    target_folder_id: String,
) -> Result<(), String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    validate_entity_id(&target_folder_id)
        .map_err(|_| "identificador de pasta inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.move_file_to_folder(&file_id, &target_folder_id)
        .map_err(|_| "não foi possível mover o documento".to_string())?;
    let _ = db.enqueue_outbox_file("MOVE_RENAME", &file_id, None, now_ms());
    Ok(())
}

/// Move o documento para a Lixeira (soft-delete no SQLite; preserva o arquivo local para restauração).
#[tauri::command]
fn trash_document(state: State<'_, AppState>, file_id: String) -> Result<bool, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let now = now_ms();
    let trashed = db
        .soft_delete_file(&file_id, now)
        .map_err(|_| "não foi possível mover o documento para a Lixeira".to_string())?;
    if trashed {
        let _ = db.enqueue_outbox_file("TRASH", &file_id, None, now);
    }
    Ok(trashed)
}

/// Restaura um documento da Lixeira.
#[tauri::command]
fn restore_document(state: State<'_, AppState>, file_id: String) -> Result<bool, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let restored = db
        .restore_file(&file_id)
        .map_err(|_| "não foi possível restaurar o documento".to_string())?;
    if restored {
        let _ = db.enqueue_outbox_file("UPLOAD", &file_id, None, now_ms());
    }
    Ok(restored)
}

/// Exclui permanentemente o documento do banco e remove o arquivo físico somente se a linha existia.
#[tauri::command]
fn delete_document(state: State<'_, AppState>, file_id: String) -> Result<(), String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let (found, remove_local) = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let sync_info = db.get_file_sync_info(&file_id).ok().flatten();
        let has_remote = sync_info
            .as_ref()
            .and_then(|info| info.drive_file_id.as_ref())
            .is_some();
        let already_deleted = sync_info.as_ref().is_some_and(|info| info.is_deleted);
        if has_remote {
            // Mantém a linha em soft-delete para que a FK de `outbox` preserve a operação TRASH até sincronizar.
            let ok = if already_deleted {
                let _ = db.enqueue_outbox_file("TRASH", &file_id, None, now_ms());
                true
            } else {
                let trashed = db
                    .soft_delete_file(&file_id, now_ms())
                    .map_err(|_| "não foi possível excluir o documento".to_string())?;
                if trashed {
                    let _ = db.enqueue_outbox_file("TRASH", &file_id, None, now_ms());
                }
                trashed
            };
            (ok, true)
        } else {
            let ok = db
                .purge_file(&file_id)
                .map_err(|_| "não foi possível excluir o documento".to_string())?;
            (ok, ok)
        }
    };
    if !found {
        return Err("documento não encontrado".to_string());
    }
    if remove_local {
        let _ = fs::remove_file(&target_file);
        if let Ok(cover_path) = safe_cover_file_path(&state.data_dir, &file_id) {
            let _ = fs::remove_file(&cover_path);
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct DuplicateFileDto {
    id: String,
    filename: String,
    relative_path: String,
    size_bytes: u64,
}

#[derive(Serialize)]
struct DuplicateGroupDto {
    sha256: String,
    size_bytes: u64,
    keep: DuplicateFileDto,
    duplicates: Vec<DuplicateFileDto>,
}

#[derive(Serialize)]
struct RemoveDuplicatesReport {
    removed_count: usize,
    freed_bytes: u64,
    permanent: bool,
}

/// Busca arquivos públicos exatamente duplicados por hash SHA-256 (`local_sha256`).
#[tauri::command]
fn find_duplicates(state: State<'_, AppState>) -> Result<Vec<DuplicateGroupDto>, String> {
    let db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let groups = db
        .find_duplicate_groups()
        .map_err(|_| "não foi possível buscar arquivos duplicados".to_string())?;
    Ok(groups
        .into_iter()
        .map(|g| DuplicateGroupDto {
            sha256: g.sha256,
            size_bytes: g.size_bytes.max(0) as u64,
            keep: DuplicateFileDto {
                id: g.keep.id,
                filename: g.keep.filename,
                relative_path: g.keep.relative_path,
                size_bytes: g.keep.size_bytes.max(0) as u64,
            },
            duplicates: g
                .duplicates
                .into_iter()
                .map(|d| DuplicateFileDto {
                    id: d.id,
                    filename: d.filename,
                    relative_path: d.relative_path,
                    size_bytes: d.size_bytes.max(0) as u64,
                })
                .collect(),
        })
        .collect())
}

/// Move cópias duplicadas selecionadas para a Lixeira (`permanent=false`) ou exclui definitivamente.
#[tauri::command]
fn remove_duplicates(
    state: State<'_, AppState>,
    file_ids: Vec<String>,
    permanent: bool,
) -> Result<RemoveDuplicatesReport, String> {
    if file_ids.is_empty() {
        return Ok(RemoveDuplicatesReport {
            removed_count: 0,
            freed_bytes: 0,
            permanent,
        });
    }
    if file_ids.len() > 5_000 {
        return Err("muitos arquivos selecionados de uma vez (limite: 5000)".to_string());
    }
    for id in &file_ids {
        validate_entity_id(id).map_err(|_| "identificador de documento inválido".to_string())?;
    }
    let now = now_ms();
    let mut removed_count = 0usize;
    let mut freed_bytes = 0u64;
    let mut files_to_unlink: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();

    {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        // Mapeia tamanhos ativos antes de remover para somar espaço liberado com precisão.
        let size_map: std::collections::HashMap<String, u64> = db
            .list_active_files()
            .map_err(|_| "falha ao consultar biblioteca".to_string())?
            .into_iter()
            .map(|f| (f.id, f.size_bytes.max(0) as u64))
            .collect();

        for id in &file_ids {
            let Some(&sz) = size_map.get(id) else {
                continue;
            };
            if permanent {
                let target_file = safe_local_file_path(&state.data_dir, id)?;
                let sync_info = db.get_file_sync_info(id).ok().flatten();
                let has_remote = sync_info
                    .as_ref()
                    .and_then(|info| info.drive_file_id.as_ref())
                    .is_some();
                let already_deleted = sync_info.as_ref().is_some_and(|info| info.is_deleted);
                let removed = if has_remote {
                    // Preserva a linha em soft-delete para que a FK de `outbox` propague TRASH ao Drive.
                    if already_deleted {
                        let _ = db.enqueue_outbox_file("TRASH", id, None, now);
                        true
                    } else {
                        let trashed = db
                            .soft_delete_file(id, now)
                            .map_err(|_| "não foi possível excluir duplicado".to_string())?;
                        if trashed {
                            let _ = db.enqueue_outbox_file("TRASH", id, None, now);
                        }
                        trashed
                    }
                } else {
                    db.purge_file(id)
                        .map_err(|_| "não foi possível excluir duplicado".to_string())?
                };
                if removed {
                    let cover = safe_cover_file_path(&state.data_dir, id).ok();
                    files_to_unlink.push((target_file, cover));
                    removed_count += 1;
                    freed_bytes = freed_bytes.saturating_add(sz);
                }
            } else {
                let trashed = db
                    .soft_delete_file(id, now)
                    .map_err(|_| "não foi possível mover duplicado para a Lixeira".to_string())?;
                if trashed {
                    let _ = db.enqueue_outbox_file("TRASH", id, None, now);
                    removed_count += 1;
                    freed_bytes = freed_bytes.saturating_add(sz);
                }
            }
        }
    }

    for (target_file, cover_path) in files_to_unlink {
        let _ = fs::remove_file(&target_file);
        if let Some(cp) = cover_path {
            let _ = fs::remove_file(&cp);
        }
    }

    Ok(RemoveDuplicatesReport {
        removed_count,
        freed_bytes,
        permanent,
    })
}

fn is_allowed_ui_setting_key(key: &str) -> bool {
    if key.starts_with("ui.") || key.starts_with("reader.") {
        return true;
    }
    if let Some(id) = key.strip_prefix("meta.") {
        return !id.is_empty()
            && id.len() <= 96
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    false
}

#[derive(Debug, Clone, Serialize)]
pub struct FolderImportReportDto {
    pub folder_id: String,
    pub folder_name: String,
    pub imported_count: usize,
    pub skipped_count: usize,
}

#[derive(Debug, Clone, Serialize)]
struct ImportProgressEvent {
    folder_name: String,
    current: usize,
    total: usize,
    filename: String,
    imported: usize,
    skipped: usize,
}

#[cfg(target_os = "linux")]
fn apply_clean_host_env(cmd: &mut std::process::Command) {
    // Em AppImage, o runtime injeta LD_LIBRARY_PATH/GTK/GIO/GDK apontando para bibliotecas
    // empacotadas, fazendo o `zenity`/`kdialog` do host falhar ou fechar silenciosamente.
    for (var, orig) in [
        ("LD_LIBRARY_PATH", "LD_LIBRARY_PATH_ORIG"),
        ("XDG_DATA_DIRS", "XDG_DATA_DIRS_ORIG"),
        ("GIO_MODULE_DIR", "GIO_MODULE_DIR_ORIG"),
        ("GTK_PATH", "GTK_PATH_ORIG"),
    ] {
        if let Ok(val) = std::env::var(orig) {
            if val.is_empty() {
                cmd.env_remove(var);
            } else {
                cmd.env(var, val);
            }
        } else if std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some() {
            cmd.env_remove(var);
        }
    }
    if std::env::var_os("APPIMAGE").is_some() || std::env::var_os("APPDIR").is_some() {
        for var in [
            "LD_PRELOAD",
            "GTK_EXE_PREFIX",
            "GTK_DATA_PREFIX",
            "GIO_EXTRA_MODULES",
            "GDK_PIXBUF_MODULE_FILE",
            "GDK_PIXBUF_MODULEDIR",
            "GSETTINGS_SCHEMA_DIR",
            "QT_PLUGIN_PATH",
            "QML2_IMPORT_PATH",
            "APPIMAGE",
            "APPDIR",
            "ARGV0",
        ] {
            cmd.env_remove(var);
        }
    }
}

fn pick_directory_native() -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "linux")]
    {
        let candidates: &[(&str, &[&str])] = &[
            (
                "/usr/bin/zenity",
                &[
                    "--file-selection",
                    "--directory",
                    "--title=Selecionar pasta no Cerne",
                ],
            ),
            ("/usr/bin/kdialog", &["--getexistingdirectory", "."]),
        ];

        let mut last_err: Option<String> = None;
        let mut found_any = false;

        for (bin, args) in candidates {
            if !Path::new(bin).is_file() {
                continue;
            }
            found_any = true;
            let mut cmd = std::process::Command::new(bin);
            cmd.args(*args);
            apply_clean_host_env(&mut cmd);
            let output = match cmd.output() {
                Ok(out) => out,
                Err(e) => {
                    last_err = Some(format!("falha ao abrir {bin}: {e}"));
                    continue;
                }
            };
            if output.status.success() {
                let path_str = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if path_str.is_empty() {
                    return Ok(None);
                }
                return Ok(Some(PathBuf::from(path_str)));
            }
            // Exit code 1 significa cancelamento pelo usuário no zenity e no kdialog.
            if output.status.code() == Some(1) {
                return Ok(None);
            }
            let stderr = String::from_utf8_lossy(&output.stderr);
            let summary = stderr.lines().next().unwrap_or("erro desconhecido").trim();
            last_err = Some(format!(
                "seletor {bin} falhou (código {:?}): {summary}",
                output.status.code()
            ));
        }

        if !found_any {
            return Err("nenhum seletor nativo encontrado (instale `zenity`)".to_string());
        }
        Err(last_err.unwrap_or_else(|| "falha ao abrir seletor de pasta nativo".to_string()))
    }
    #[cfg(target_os = "android")]
    {
        return android_bridge::pick_directory().map(|opt| opt.map(|(p, _)| PathBuf::from(p)));
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        Err("seletor nativo de pasta disponível apenas no Linux e Android".to_string())
    }
}

fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    let file = opts
        .open(path)
        .map_err(|_| "não foi possível abrir o arquivo".to_string())?;
    let meta = file
        .metadata()
        .map_err(|_| "falha ao ler metadados do arquivo".to_string())?;
    if !meta.is_file() {
        return Err("entrada não é um arquivo regular".to_string());
    }
    let mut buf = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|_| "falha ao ler o arquivo".to_string())?;
    if buf.len() > max_bytes {
        return Err("arquivo excede o tamanho máximo permitido".to_string());
    }
    Ok(buf)
}

const MAX_FOLDER_IMPORT_FILES: usize = 5_000;

fn collect_supported_files(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 8 || out.len() >= MAX_FOLDER_IMPORT_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_FOLDER_IMPORT_FILES {
            break;
        }
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_supported_files(&path, depth + 1, out);
        } else if meta.is_file() && meta.len() <= MAX_IMPORT_BYTES as u64 {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(
                ext.as_str(),
                "pdf"
                    | "epub"
                    | "docx"
                    | "odt"
                    | "xlsx"
                    | "ods"
                    | "xls"
                    | "html"
                    | "xhtml"
                    | "htm"
                    | "md"
                    | "txt"
            ) {
                out.push(path);
            }
        }
    }
}

/// Abre um seletor nativo de diretório (Linux: `zenity`/`kdialog`) e importa
/// recursivamente todos os arquivos suportados diretamente no Rust (sem IPC JSON gigante).
#[tauri::command]
async fn import_folder_dialog(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<FolderImportReportDto>, String> {
    let selected = tauri::async_runtime::spawn_blocking(pick_directory_native)
        .await
        .map_err(|_| "falha na tarefa de seleção de pasta".to_string())??;
    let Some(dir) = selected else {
        return Ok(None);
    };
    let meta = fs::symlink_metadata(&dir).map_err(|_| "pasta selecionada inválida".to_string())?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("caminho selecionado não é um diretório válido".to_string());
    }

    let folder_name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| normalize_logical_path_nfc(s.trim()))
        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
        .unwrap_or_else(|| "Importados".to_string());

    let folder = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        if let Some(existing) = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?
            .into_iter()
            .find(|f| f.name.eq_ignore_ascii_case(&folder_name))
        {
            existing
        } else {
            let new_id = format!("fld-{}", random_hex_id(8)?);
            db.create_user_folder(&new_id, &folder_name, now_ms())
                .map_err(|_| "não foi possível criar a pasta".to_string())?
        }
    };

    let data_dir = state.data_dir.clone();
    let app_for_task = app.clone();
    let folder_for_task = folder.clone();

    let (imported_count, skipped_count) = tauri::async_runtime::spawn_blocking(move || {
        let app_state = app_for_task.state::<AppState>();
        let mut files = Vec::new();
        collect_supported_files(&dir, 0, &mut files);
        let total = files.len();
        let emit_step = if total <= 50 { 1 } else { 5 };
        let mut imported_count = 0usize;
        let mut skipped_count = 0usize;

        let _ = app_for_task.emit(
            "import-progress",
            ImportProgressEvent {
                folder_name: folder_for_task.name.clone(),
                current: 0,
                total,
                filename: String::new(),
                imported: 0,
                skipped: 0,
            },
        );

        for (idx, src_path) in files.into_iter().enumerate() {
            let current = idx + 1;
            let raw_name = src_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let clean_name = normalize_logical_path_nfc(raw_name.trim());
            let ext = src_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();

            let mut ok = false;
            if !clean_name.is_empty() {
                let relative_path = format!("{}/{}", folder_for_task.logical_path, clean_name);
                let already_exists = app_state
                    .db
                    .lock()
                    .ok()
                    .and_then(|db| db.has_active_path(&relative_path).ok())
                    .unwrap_or(false);
                if !already_exists && validate_logical_path(&relative_path).is_ok() {
                    if let (Ok(bytes), Ok(id)) = (
                        read_file_bounded(&src_path, MAX_IMPORT_BYTES),
                        random_hex_id(16),
                    ) {
                        let doc_id = format!("doc-{id}");
                        if let Ok(target_file) = safe_local_file_path(&data_dir, &doc_id) {
                            if write_private_file_atomic(&target_file, &bytes).is_ok() {
                                let size_bytes = i64::try_from(bytes.len()).unwrap_or(0);
                                let digest = sha256_hex(&bytes);
                                let inline_body = if matches!(ext.as_str(), "md" | "txt")
                                    && bytes.len() <= MAX_NOTE_BYTES
                                {
                                    String::from_utf8(bytes).ok()
                                } else {
                                    None
                                };
                                let now = now_ms();
                                let inserted = {
                                    if let Ok(mut db) = app_state.db.lock() {
                                        let r = db.insert_local_file(&NewLocalFile {
                                            id: &doc_id,
                                            parent_folder_id: Some(&folder_for_task.id),
                                            relative_path: &relative_path,
                                            filename: &clean_name,
                                            extension: &ext,
                                            mime_type: ext_to_mime(&ext),
                                            size_bytes,
                                            sha256: &digest,
                                            now_ms: now,
                                            body_text: inline_body.as_deref(),
                                        });
                                        if r.is_ok() {
                                            let _ = db
                                                .enqueue_outbox_file("UPLOAD", &doc_id, None, now);
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                };
                                if inserted {
                                    // Extração isolada de corpo para FTS5 (EPUB/DOCX/ODT/planilhas/HTML).
                                    let worker_fmt = match ext.as_str() {
                                        "epub" => Some("epub"),
                                        "docx" => Some("docx"),
                                        "odt" => Some("odt"),
                                        "xlsx" | "ods" | "xls" => Some("spreadsheet"),
                                        "html" | "xhtml" | "htm" => Some("html"),
                                        "md" | "txt" if inline_body.is_none() => Some("plain"),
                                        _ => None,
                                    };
                                    if let Some(fmt_str) = worker_fmt {
                                        let (max_index_bytes, allowed_formats) = app_state
                                            .db
                                            .lock()
                                            .ok()
                                            .map(|db| load_index_policy(&db))
                                            .unwrap_or((MAX_NOTE_BYTES, None));
                                        if should_index_ext(&ext, &allowed_formats) {
                                            if let Ok(extracted) =
                                                worker_client::extract_file_isolated(
                                                    &target_file,
                                                    fmt_str,
                                                    max_index_bytes,
                                                )
                                            {
                                                if !extracted.is_empty() {
                                                    if let Ok(mut db) = app_state.db.lock() {
                                                        let _ = db.update_file_extracted_body(
                                                            &doc_id, &extracted,
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    ok = true;
                                } else {
                                    let _ = fs::remove_file(&target_file);
                                }
                            }
                        }
                    }
                }
            }
            if ok {
                imported_count += 1;
            } else {
                skipped_count += 1;
            }

            if current == 1 || current == total || current % emit_step == 0 {
                let _ = app_for_task.emit(
                    "import-progress",
                    ImportProgressEvent {
                        folder_name: folder_for_task.name.clone(),
                        current,
                        total,
                        filename: clean_name,
                        imported: imported_count,
                        skipped: skipped_count,
                    },
                );
            }
        }
        (imported_count, skipped_count)
    })
    .await
    .map_err(|_| "falha na tarefa de importação da pasta".to_string())?;

    Ok(Some(FolderImportReportDto {
        folder_id: folder.id,
        folder_name: folder.name,
        imported_count,
        skipped_count,
    }))
}

#[tauri::command]
async fn extract_pdf_cover_native(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Option<String>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;
    let cover_path = safe_cover_file_path(&state.data_dir, &file_id)?;

    tauri::async_runtime::spawn_blocking(move || -> Result<Option<String>, String> {
        #[cfg(target_os = "linux")]
        {
            if !Path::new("/usr/bin/pdftoppm").is_file() {
                return Ok(None);
            }
            let nonce = random_hex_id(6).unwrap_or_else(|_| "0".to_string());
            let tmp_prefix = cover_path.with_extension(format!("tmp_cov_{nonce}"));
            let mut cmd = std::process::Command::new("/usr/bin/pdftoppm");
            cmd.args([
                "-png",
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-scale-to",
                "360",
            ])
            .arg(&pdf_path)
            .arg(&tmp_prefix);
            let ok =
                run_cmd_timeout_bounded(&mut cmd, std::time::Duration::from_secs(20), 64 * 1024)
                    .is_some();
            let generated_png = tmp_prefix.with_extension("png");
            if !ok || !generated_png.is_file() {
                let _ = fs::remove_file(&generated_png);
                return Ok(None);
            }
            let png_bytes = read_file_bounded(&generated_png, 3 * 1024 * 1024);
            let _ = fs::remove_file(&generated_png);
            let Ok(bytes) = png_bytes else {
                return Ok(None);
            };
            // Reutiliza o mesmo helper base64 simples sem novas dependências.
            const B64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut b64 = String::with_capacity(bytes.len().div_ceil(3) * 4);
            for chunk in bytes.chunks(3) {
                let b0 = chunk[0] as u32;
                let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
                let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
                let n = (b0 << 16) | (b1 << 8) | b2;
                b64.push(B64[((n >> 18) & 63) as usize] as char);
                b64.push(B64[((n >> 12) & 63) as usize] as char);
                b64.push(if chunk.len() > 1 {
                    B64[((n >> 6) & 63) as usize] as char
                } else {
                    '='
                });
                b64.push(if chunk.len() > 2 {
                    B64[(n & 63) as usize] as char
                } else {
                    '='
                });
            }
            let data_url = format!("data:image/png;base64,{b64}");
            let _ = write_private_file_atomic(&cover_path, data_url.as_bytes());
            Ok(Some(data_url))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pdf_path, cover_path);
            Ok(None)
        }
    })
    .await
    .map_err(|_| "falha ao extrair capa PDF nativa".to_string())?
}

#[cfg(target_os = "linux")]
fn run_cmd_timeout_bounded(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
    max_stdout: usize,
) -> Option<Vec<u8>> {
    // Limita concorrência de subprocessos PDF (máx. 2 simultâneos) para evitar saturação de CPU/RAM.
    static PDF_SEM: std::sync::OnceLock<(std::sync::Mutex<usize>, std::sync::Condvar)> =
        std::sync::OnceLock::new();
    const MAX_SLOTS: usize = 2;
    let (lock, cvar) =
        PDF_SEM.get_or_init(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()));
    let mut active = lock.lock().ok()?;
    while *active >= MAX_SLOTS {
        active = cvar.wait(active).ok()?;
    }
    *active += 1;
    drop(active);

    struct SlotGuard<'a>(&'a std::sync::Mutex<usize>, &'a std::sync::Condvar);
    impl Drop for SlotGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut n) = self.0.lock() {
                *n = n.saturating_sub(1);
                self.1.notify_one();
            }
        }
    }
    let _guard = SlotGuard(lock, cvar);

    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout_pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || -> Option<Vec<u8>> {
        let mut buf = Vec::new();
        stdout_pipe
            .by_ref()
            .take(max_stdout as u64 + 1)
            .read_to_end(&mut buf)
            .ok()?;
        if buf.len() > max_stdout {
            return None;
        }
        Some(buf)
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok().flatten()?;
    if matches!(status, Some(s) if s.success()) {
        Some(bytes)
    } else {
        None
    }
}

#[tauri::command]
async fn pdf_page_count(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Option<u32>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;

    tauri::async_runtime::spawn_blocking(move || -> Result<Option<u32>, String> {
        #[cfg(target_os = "linux")]
        {
            let timeout = std::time::Duration::from_secs(15);
            const MAX_META_BYTES: usize = 64 * 1024;
            // Prioriza MuPDF (`mutool`, mesmo motor do SumatraPDF, AGPLv3).
            if Path::new("/usr/bin/mutool").is_file() {
                if let Some(pdf_str) = pdf_path.to_str() {
                    let mut cmd = std::process::Command::new("/usr/bin/mutool");
                    cmd.args(["show", pdf_str, "trailer/Root/Pages/Count"]);
                    if let Some(stdout) = run_cmd_timeout_bounded(&mut cmd, timeout, MAX_META_BYTES)
                    {
                        if let Ok(n) = String::from_utf8_lossy(&stdout).trim().parse::<u32>() {
                            if n > 0 {
                                return Ok(Some(n));
                            }
                        }
                    }
                }
            }
            // Fallback nativo: Poppler (`pdfinfo`).
            if Path::new("/usr/bin/pdfinfo").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/pdfinfo");
                cmd.arg(&pdf_path);
                if let Some(stdout) = run_cmd_timeout_bounded(&mut cmd, timeout, MAX_META_BYTES) {
                    for line in String::from_utf8_lossy(&stdout).lines() {
                        if let Some(rest) = line.strip_prefix("Pages:") {
                            if let Ok(n) = rest.trim().parse::<u32>() {
                                if n > 0 {
                                    return Ok(Some(n));
                                }
                            }
                        }
                    }
                }
            }
            Ok(None)
        }
        #[cfg(target_os = "android")]
        {
            return android_bridge::pdf_page_count(&pdf_path.to_string_lossy());
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = pdf_path;
            Ok(None)
        }
    })
    .await
    .map_err(|_| "falha ao contar páginas do PDF".to_string())?
}

/// Renderiza uma única página PDF nativamente em PNG via IPC binário (`tauri::ipc::Response`).
/// Prioriza **MuPDF** (`mutool draw`, mesmo motor C do SumatraPDF) com fallback automático para Poppler (`pdftoppm`).
#[tauri::command]
async fn render_pdf_page(
    state: State<'_, AppState>,
    file_id: String,
    page: u32,
    dpi: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let safe_page = page.max(1);
    let safe_dpi = dpi.unwrap_or(130).clamp(72, 220);

    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;

    let png_bytes = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        #[cfg(target_os = "linux")]
        {
            let page_str = safe_page.to_string();
            let dpi_str = safe_dpi.to_string();
            let timeout = std::time::Duration::from_secs(20);
            const MAX_RENDERED_PAGE_BYTES: usize = 16 * 1024 * 1024;

            // 1) MuPDF (`mutool draw`) — motor C nativo do SumatraPDF.
            if Path::new("/usr/bin/mutool").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/mutool");
                cmd.args(["draw", "-q", "-F", "png", "-r", &dpi_str, "-o", "-"])
                    .arg(&pdf_path)
                    .arg(&page_str);
                if let Some(stdout) =
                    run_cmd_timeout_bounded(&mut cmd, timeout, MAX_RENDERED_PAGE_BYTES)
                {
                    if !stdout.is_empty() {
                        return Ok(stdout);
                    }
                }
            }

            // 2) Fallback nativo: Poppler (`pdftoppm -png`).
            if Path::new("/usr/bin/pdftoppm").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/pdftoppm");
                cmd.args([
                    "-png",
                    "-r",
                    &dpi_str,
                    "-f",
                    &page_str,
                    "-l",
                    &page_str,
                    "-singlefile",
                ])
                .arg(&pdf_path);
                if let Some(stdout) =
                    run_cmd_timeout_bounded(&mut cmd, timeout, MAX_RENDERED_PAGE_BYTES)
                {
                    if !stdout.is_empty() {
                        return Ok(stdout);
                    }
                }
            }

            Err("nenhum renderizador PDF nativo disponível (instale `mupdf-tools`)".to_string())
        }
        #[cfg(target_os = "android")]
        {
            return android_bridge::render_pdf_page(
                &pdf_path.to_string_lossy(),
                safe_page,
                safe_dpi,
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = (pdf_path, safe_page, safe_dpi);
            Err("renderização PDF nativa disponível apenas no Linux/Android".to_string())
        }
    })
    .await
    .map_err(|_| "falha na tarefa de renderização PDF".to_string())??;

    Ok(tauri::ipc::Response::new(png_bytes))
}

fn load_index_policy(db: &StorageDb) -> (usize, Option<Vec<String>>) {
    let raw = db.get_setting("ui.settings").ok().flatten();
    let Some(json_str) = raw else {
        return (MAX_NOTE_BYTES, None);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&json_str) else {
        return (MAX_NOTE_BYTES, None);
    };
    let max_bytes = val
        .get("maxIndexMb")
        .and_then(|v| v.as_u64())
        // Margem de 4 MiB abaixo de MAX_IPC_FRAME_BYTES (16 MiB) para envelope JSON e escaping UTF-8.
        .map(|mb| (mb.clamp(2, 12) as usize) * 1024 * 1024)
        .unwrap_or(MAX_NOTE_BYTES);
    let formats = val
        .get("indexedFormats")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_ascii_uppercase()))
                .collect::<Vec<_>>()
        });
    (max_bytes, formats)
}

fn should_index_ext(ext: &str, allowed: &Option<Vec<String>>) -> bool {
    let Some(list) = allowed else {
        return true;
    };
    let fmt = ext_to_format(ext);
    // Só aplica a allowlist aos formatos expostos na UI de Configurações (não desativa ODT/XLSX/ODS/XLS/HTML).
    if !matches!(fmt.as_str(), "PDF" | "EPUB" | "DOCX" | "MD" | "TXT") {
        return true;
    }
    list.iter().any(|item| item == &fmt)
}

#[tauri::command]
async fn sanitize_epub_chapter(html: String) -> Result<String, String> {
    if html.len() > 8 * 1024 * 1024 {
        return Err("capítulo EPUB excede o tamanho máximo permitido".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || worker_client::sanitize_html_isolated(&html))
        .await
        .map_err(|_| "falha na tarefa de sanitização EPUB".to_string())?
}

#[tauri::command]
fn get_setting(state: State<'_, AppState>, key: String) -> Result<Option<String>, String> {
    if !is_allowed_ui_setting_key(&key) {
        return Err("chave de configuração não permitida".to_string());
    }
    let db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.get_setting(&key)
        .map_err(|_| "chave de configuração inválida".to_string())
}

#[tauri::command]
fn set_setting(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
    if !is_allowed_ui_setting_key(&key) {
        return Err("chave de configuração não permitida".to_string());
    }
    if key.starts_with("meta.") {
        let parsed: serde_json::Value =
            serde_json::from_str(&value).map_err(|_| "metadados JSON inválidos".to_string())?;
        if !parsed.is_object() {
            return Err("metadados devem ser um objeto JSON".to_string());
        }
    }
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.set_setting(&key, &value)
        .map_err(|_| "não foi possível salvar a configuração".to_string())
}

#[tauri::command]
fn vault_status(state: State<'_, AppState>) -> Result<VaultStatus, String> {
    let mut guard = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?;
    let now = now_ms();
    if guard
        .session
        .as_ref()
        .is_some_and(|s| s.is_idle_expired(now))
    {
        guard.epoch = guard.epoch.wrapping_add(1);
        guard.session = None;
    }
    let unlocked = guard.session.is_some();
    drop(guard);
    let has_header = fs::symlink_metadata(header_cache_path(&state.data_dir))
        .is_ok_and(|m| m.is_file())
        && fs::symlink_metadata(state_file_path(&state.data_dir)).is_ok_and(|m| m.is_file());
    Ok(VaultStatus {
        has_header,
        unlocked,
    })
}

#[tauri::command]
async fn vault_setup(state: State<'_, AppState>, password: String) -> Result<String, String> {
    let pw = Zeroizing::new(password);
    validate_password_policy(&pw)?;

    let data_dir = state.data_dir.clone();
    let hdr_path = header_cache_path(&data_dir);
    let st_path = state_file_path(&data_dir);
    {
        let _setup_guard = state
            .vault_setup_lock
            .lock()
            .map_err(|_| "erro de lock no cofre".to_string())?;
        if fs::symlink_metadata(&hdr_path).is_ok() || fs::symlink_metadata(&st_path).is_ok() {
            return Err("o Cofre já foi inicializado neste dispositivo".to_string());
        }
    }

    // Executa Argon2id fora da main/UI thread.
    let created = tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
        let rk = RecoveryKey::generate().map_err(|_| "falha ao gerar Recovery Key".to_string())?;
        let rk_display = rk.encode();
        let (header, dek, vault_id) =
            VaultHeader::create_new(pw.as_bytes(), &rk, Argon2Params::default())
                .map_err(|_| "falha ao inicializar o Cofre".to_string())?;
        let name_key = derive_name_key(&dek);
        let state_key = derive_state_key(&dek);
        let rkw = rk.derive_rkw();

        let mut device_id = [0u8; 16];
        rand::rngs::OsRng
            .try_fill_bytes(&mut device_id)
            .map_err(|_| "falha ao obter entropia".to_string())?;

        let vstate = VaultStateV1 {
            vault_id,
            vault_folder_id: None,
            vault_device_id: device_id,
            device_label: if cfg!(target_os = "android") {
                "Android".to_string()
            } else {
                "Linux Desktop".to_string()
            },
            rkw: *rkw.as_bytes(),
            last_vault_sync_ms: None,
            next_seq_catalog: 1,
            next_seq_reading: 1,
            catalog_drive_id: None,
            reading_drive_id: None,
            hwms: Vec::new(),
            header_hwm_version: header.header_version,
            staging_map: Vec::new(),
            upload_queue: Vec::new(),
            orphan_since: Vec::new(),
            import_progress: None,
        };
        Ok((rk_display, header, dek, name_key, state_key, rkw, vstate))
    })
    .await
    .map_err(|_| "falha na tarefa de inicialização do Cofre".to_string())??;

    let (rk_display, header, dek, name_key, state_key, rkw, vstate) = created;

    let _setup_guard = state
        .vault_setup_lock
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?;
    if fs::symlink_metadata(&hdr_path).is_ok() || fs::symlink_metadata(&st_path).is_ok() {
        return Err("o Cofre já foi inicializado neste dispositivo".to_string());
    }

    write_private_file_atomic(&hdr_path, &header.to_bytes())?;
    if save_state_atomic(&st_path, &state_key, &VaultStateEnvelope::V1(vstate)).is_err() {
        let _ = fs::remove_file(&hdr_path);
        return Err("falha ao salvar estado cifrado do Cofre".to_string());
    }

    let VaultStateEnvelope::V1(loaded_state) = match load_state(&st_path, &state_key) {
        Ok(env) => env,
        Err(_) => {
            let _ = fs::remove_file(&hdr_path);
            let _ = fs::remove_file(&st_path);
            return Err("falha ao verificar estado cifrado do Cofre".to_string());
        }
    };

    let mut guard = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?;
    guard.epoch = guard.epoch.wrapping_add(1);
    guard.session = Some(UnlockedVault {
        dek,
        name_key,
        state_key,
        _rkw: rkw,
        _header: header,
        state: loaded_state,
        last_activity_ms: now_ms(),
    });
    Ok(rk_display.as_str().to_string())
}

fn finalize_unlock(
    state: &AppState,
    expected_epoch: u64,
    header: VaultHeader,
    dek: Dek,
    unlocked_vault_id: [u8; 16],
) -> Result<(), String> {
    let name_key = derive_name_key(&dek);
    let state_key = derive_state_key(&dek);
    let st_path = state_file_path(&state.data_dir);
    let VaultStateEnvelope::V1(mut vstate) = load_state(&st_path, &state_key)
        .map_err(|_| "falha ao abrir estado do Cofre".to_string())?;

    if !bool::from(unlocked_vault_id.ct_eq(&vstate.vault_id)) {
        return Err("vault_id do header diverge do estado local".to_string());
    }
    let prev_hwm = vstate.header_hwm_version;
    vstate
        .check_and_update_header_hwm(header.header_version)
        .map_err(|_| {
            "header mais antigo que o high-water mark local (downgrade bloqueado)".to_string()
        })?;
    if vstate.header_hwm_version > prev_hwm {
        save_state_atomic(&st_path, &state_key, &VaultStateEnvelope::V1(vstate))
            .map_err(|_| "falha ao persistir high-water mark do Cofre".to_string())?;
        let VaultStateEnvelope::V1(reloaded) = load_state(&st_path, &state_key)
            .map_err(|_| "falha ao recarregar estado do Cofre".to_string())?;
        vstate = reloaded;
    }

    let rkw = vstate.rkw();
    let mut guard = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?;
    if guard.epoch != expected_epoch {
        return Err("desbloqueio cancelado porque o Cofre foi trancado".to_string());
    }
    guard.session = Some(UnlockedVault {
        dek,
        name_key,
        state_key,
        _rkw: rkw,
        _header: header,
        state: vstate,
        last_activity_ms: now_ms(),
    });
    Ok(())
}

#[tauri::command]
async fn vault_unlock_password(
    state: State<'_, AppState>,
    password: String,
    confirm_expensive: Option<bool>,
) -> Result<(), String> {
    let pw = Zeroizing::new(password);
    if pw.len() > MAX_PASSWORD_BYTES {
        return Err("senha-mestra excede o tamanho máximo permitido".to_string());
    }
    let expected_epoch = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?
        .epoch;
    let hdr_path = header_cache_path(&state.data_dir);
    let allow_expensive = confirm_expensive.unwrap_or(false);

    let (header, dek, vault_id) =
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let raw = read_header_bounded(&hdr_path)?;
            let header = VaultHeader::from_bytes(&raw)
                .map_err(|_| "header do Cofre inválido".to_string())?;
            let unlocked = if allow_expensive {
                header
                    .unlock_with_password_confirmed(pw.as_bytes())
                    .map_err(|_| "senha-mestra incorreta ou header inválido".to_string())?
            } else {
                match header.unlock_with_password(pw.as_bytes()) {
                    Ok(u) => u,
                    Err(VaultCryptoError::Argon2ConfirmationRequired { .. }) => {
                        return Err(
                            "ARGON2_CONFIRMATION_REQUIRED: parâmetros Argon2id do header exigem confirmação explícita"
                                .to_string(),
                        );
                    }
                    Err(_) => {
                        return Err("senha-mestra incorreta ou header inválido".to_string());
                    }
                }
            };
            let dek = Dek::from_bytes(*unlocked.dek.as_bytes());
            let vault_id = unlocked.vault_id;
            Ok((header, dek, vault_id))
        })
        .await
        .map_err(|_| "falha na tarefa de desbloqueio do Cofre".to_string())??;

    finalize_unlock(&state, expected_epoch, header, dek, vault_id)
}

#[tauri::command]
async fn vault_unlock_recovery(
    state: State<'_, AppState>,
    recovery_key: String,
) -> Result<(), String> {
    let rk_str = Zeroizing::new(recovery_key);
    let expected_epoch = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?
        .epoch;
    let hdr_path = header_cache_path(&state.data_dir);

    let (header, dek, vault_id) =
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let rk =
                decode_recovery_key(&rk_str).map_err(|_| "Recovery Key inválida".to_string())?;
            let raw = read_header_bounded(&hdr_path)?;
            let header = VaultHeader::from_bytes(&raw)
                .map_err(|_| "header do Cofre inválido".to_string())?;
            let unlocked = header
                .unlock_with_recovery(&rk)
                .map_err(|_| "Recovery Key incorreta".to_string())?;
            let dek = Dek::from_bytes(*unlocked.dek.as_bytes());
            let vault_id = unlocked.vault_id;
            Ok((header, dek, vault_id))
        })
        .await
        .map_err(|_| "falha na tarefa de desbloqueio por Recovery Key".to_string())??;

    finalize_unlock(&state, expected_epoch, header, dek, vault_id)
}

#[tauri::command]
fn vault_lock(state: State<'_, AppState>) -> Result<(), String> {
    let mut guard = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?;
    guard.epoch = guard.epoch.wrapping_add(1);
    guard.session = None;
    Ok(())
}

fn vault_folder_id_for_name(folder_name: &str) -> String {
    let digest = blake3::hash(folder_name.as_bytes());
    let hex: String = digest.as_bytes()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("vfld-{hex}")
}

fn entry_to_vault_doc(
    data_dir: &Path,
    entry: &sync_engine::CatalogEntry,
) -> (FolderDto, DocumentDto) {
    let (folder_name, filename) = match entry.logical_path.split_once('/') {
        Some((dir, rest)) => (dir, rest.rsplit('/').next().unwrap_or(rest)),
        None => ("Cofre", entry.logical_path.as_str()),
    };
    let folder_id = vault_folder_id_for_name(folder_name);
    let ext = filename
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_else(|| "txt".to_string());
    let doc = DocumentDto {
        id: vault_store::hex16(&entry.entry_uuid),
        zone: "vault",
        title: display_title_from_filename(filename),
        logical_path: entry.logical_path.clone(),
        folder: folder_id.clone(),
        format: ext_to_format(&ext),
        size_bytes: vault_store::blob_ciphertext_size(data_dir, &entry.head_blob_uuid),
        updated_at_ms: 0,
        reading_updated_at_ms: None,
        reading_percent: 0.0,
        current_page: None,
        total_pages: None,
        downloaded: true,
        excerpt: String::new(),
        cover_url: None,
        has_cover: false,
        deleted_at: None,
    };
    let folder = FolderDto {
        id: folder_id,
        name: folder_name.to_string(),
        zone: "vault",
    };
    (folder, doc)
}

#[tauri::command]
async fn vault_list(app: tauri::AppHandle) -> Result<LibrarySnapshot, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut guard = state
            .vault
            .lock()
            .map_err(|_| "erro de lock no cofre".to_string())?;
        let session = active_vault_mut(&mut guard)?;
        let catalog = vault_store::load_local_catalog(
            &state.data_dir,
            &session.dek,
            &session.name_key,
            &session.state,
        )?;

        let mut folders: Vec<FolderDto> = Vec::new();
        let mut documents: Vec<DocumentDto> = Vec::new();
        for entry in catalog.entries.iter().filter(|e| e.deleted.is_none()) {
            let (folder, doc) = entry_to_vault_doc(&state.data_dir, entry);
            if !folders.iter().any(|f| f.id == folder.id) {
                folders.push(folder);
            }
            documents.push(doc);
        }
        if folders.is_empty() {
            folders.push(FolderDto {
                id: vault_folder_id_for_name("Cofre"),
                name: "Cofre".to_string(),
                zone: "vault",
            });
        }
        Ok(LibrarySnapshot { folders, documents })
    })
    .await
    .map_err(|_| "falha ao listar Cofre E2EE".to_string())?
}

#[tauri::command]
async fn vault_put_file(
    app: tauri::AppHandle,
    logical_path: String,
    bytes: Vec<u8>,
    entry_id: Option<String>,
) -> Result<DocumentDto, String> {
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err("arquivo do Cofre excede 64 MiB".to_string());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut guard = state
            .vault
            .lock()
            .map_err(|_| "erro de lock no cofre".to_string())?;
        let session = active_vault_mut(&mut guard)?;
        let entry = vault_store::upsert_vault_entry(
            &state.data_dir,
            &session.dek,
            &session.name_key,
            &session.state_key,
            &mut session.state,
            entry_id.as_deref(),
            &logical_path,
            &bytes,
        )?;
        let (_, doc) = entry_to_vault_doc(&state.data_dir, &entry);
        Ok(doc)
    })
    .await
    .map_err(|_| "falha ao gravar arquivo no Cofre E2EE".to_string())?
}

#[tauri::command]
async fn vault_put_file_commit(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    upload_id: String,
    logical_path: String,
    entry_id: Option<String>,
) -> Result<DocumentDto, String> {
    let path = safe_upload_tmp_path(&state.data_dir, &upload_id)?;
    let bytes = fs::read(&path).map_err(|_| "falha ao ler arquivo temporário do Cofre".to_string())?;
    let _ = fs::remove_file(&path);
    vault_put_file(app, logical_path, bytes, entry_id).await
}

#[tauri::command]
async fn vault_read_file(
    app: tauri::AppHandle,
    entry_id: String,
) -> Result<tauri::ipc::Response, String> {
    let target_uuid = vault_store::parse_hex16(&entry_id)?;
    let plain_vec = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        let state = app.state::<AppState>();
        let mut guard = state
            .vault
            .lock()
            .map_err(|_| "erro de lock no cofre".to_string())?;
        let session = active_vault_mut(&mut guard)?;
        let catalog = vault_store::load_local_catalog(
            &state.data_dir,
            &session.dek,
            &session.name_key,
            &session.state,
        )?;
        let entry = catalog
            .entries
            .iter()
            .find(|e| e.entry_uuid == target_uuid && e.deleted.is_none())
            .ok_or_else(|| "arquivo do Cofre não encontrado".to_string())?;
        let plain =
            vault_store::read_vault_blob(&state.data_dir, &session.dek, entry.head_blob_uuid)?;
        Ok(plain.as_slice().to_vec())
    })
    .await
    .map_err(|_| "falha ao ler arquivo do Cofre E2EE".to_string())??;
    Ok(tauri::ipc::Response::new(plain_vec))
}

#[tauri::command]
async fn vault_delete_entry(app: tauri::AppHandle, entry_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mut guard = state
            .vault
            .lock()
            .map_err(|_| "erro de lock no cofre".to_string())?;
        let session = active_vault_mut(&mut guard)?;
        vault_store::delete_vault_entry(
            &state.data_dir,
            &session.dek,
            &session.name_key,
            &session.state_key,
            &mut session.state,
            &entry_id,
        )
    })
    .await
    .map_err(|_| "falha ao remover item do Cofre E2EE".to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "android")]
    {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("Cerne"),
        );
        log::info!("cerne: iniciando aplicativo Android");
    }

    harden_linux_process();

    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_bridge::init());
    if let Err(err) = builder
        .setup(|app| {
            let data_dir = if cfg!(target_os = "android") {
                app.path()
                    .app_data_dir()
                    .map_err(|e| format!("falha ao obter diretório Android: {e}"))?
                    .join("files")
            } else {
                default_data_dir().or_else(|_| {
                    app.path()
                        .app_data_dir()
                        .map_err(|e| format!("falha ao obter diretório de dados: {e}"))
                })?
            };
            fs::create_dir_all(&data_dir).map_err(|e| format!("falha ao criar data_dir: {e}"))?;
            #[cfg(target_os = "android")]
            {
                let tmp_dir = data_dir.join("tmp");
                let _ = fs::create_dir_all(&tmp_dir);
                log::info!("cerne: data_dir={}", data_dir.display());
            }
            #[cfg(not(target_os = "android"))]
            {
                ensure_private_dir(&data_dir)?;
            }
            let db_path = data_dir.join("library.db");
            #[cfg(target_os = "android")]
            {
                let probe = data_dir.join(".rw_probe");
                let fs_res = fs::write(&probe, b"ok");
                let _ = fs::remove_file(&probe);
                let canon = fs::canonicalize(&data_dir);
                log::info!(
                    "cerne: data_dir={} canon={:?} fs_write_ok={}",
                    data_dir.display(),
                    canon,
                    fs_res.is_ok()
                );
            }
            let mut db = StorageDb::open(&db_path).map_err(|e| {
                #[cfg(target_os = "android")]
                log::error!(
                    "cerne: StorageDb::open({}) falhou: {e} (exists={}, dir_exists={})",
                    db_path.display(),
                    db_path.exists(),
                    data_dir.exists()
                );
                format!("falha ao abrir library.db: {e}")
            })?;
            if !db.is_read_only_future_schema() {
                ensure_default_folders(&mut db)
                    .map_err(|e| format!("falha ao preparar pastas iniciais: {e}"))?;
            }
            let app_state = AppState {
                data_dir,
                db: Mutex::new(db),
                vault: Mutex::new(VaultSlot {
                    epoch: 0,
                    session: None,
                }),
                vault_setup_lock: Mutex::new(()),
                gdrive_epoch: Mutex::new(0),
                gdrive_sync_active: std::sync::atomic::AtomicBool::new(false),
            };
            app.manage(app_state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_library,
            search_library,
            create_folder,
            rename_folder,
            delete_folder,
            create_note,
            import_file,
            import_file_init,
            import_file_chunk,
            import_file_abort,
            import_file_commit,
            import_folder_dialog,
            read_note_content,
            read_document_bytes,
            update_note,
            save_book_quote,
            open_in_external_viewer,
            update_reading_progress,
            get_cover,
            save_cover,
            extract_pdf_cover_native,
            pdf_page_count,
            render_pdf_page,
            rename_document,
            move_document,
            trash_document,
            restore_document,
            delete_document,
            find_duplicates,
            remove_duplicates,
            sanitize_epub_chapter,
            get_setting,
            set_setting,
            vault_status,
            vault_setup,
            vault_unlock_password,
            vault_unlock_recovery,
            vault_lock,
            vault_list,
            vault_put_file,
            vault_put_file_commit,
            vault_read_file,
            vault_delete_entry,
            gdrive_sync::gdrive_status,
            gdrive_sync::gdrive_connect,
            gdrive_sync::gdrive_disconnect,
            cloud_providers::webdav_status,
            cloud_providers::webdav_connect,
            cloud_providers::webdav_disconnect,
            cloud_providers::webdav_sync_now,
            cloud_providers::s3_status,
            cloud_providers::s3_connect,
            cloud_providers::s3_disconnect,
            cloud_providers::s3_sync_now,
            syncthing_bundle::syncthing_get_bundle_info,
            syncthing_bundle::syncthing_pick_bundle_dir,
            syncthing_bundle::syncthing_export_bundle,
            syncthing_bundle::syncthing_import_bundle,
            syncthing_bundle::syncthing_sync_progress,
            gdrive_sync::gdrive_ensure_layout,
            gdrive_sync::gdrive_sync_now,
        ])
        .run(tauri::generate_context!())
    {
        #[cfg(target_os = "android")]
        log::error!("cerne: erro ao executar aplicativo Tauri: {err}");
        eprintln!("cerne: erro ao executar aplicativo Tauri: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_local_file_path_blocks_path_traversal() {
        let base = Path::new("/tmp/cerne-test-data");
        assert_eq!(
            safe_local_file_path(base, "doc-0123456789abcdef").unwrap(),
            PathBuf::from("/tmp/cerne-test-data/files/doc-0123456789abcdef")
        );
        for malicious in [
            "../vault_state.enc",
            "../library.db",
            "/etc/passwd",
            "..",
            ".",
            "sub/file",
            "sub\\file",
            "",
        ] {
            assert!(
                safe_local_file_path(base, malicious).is_err(),
                "esperado bloqueio para {malicious:?}"
            );
        }
    }
}
