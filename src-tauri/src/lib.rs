//! Shell desktop Tauri v2 do Cerne.
//!
//! Conecta a interface React (`app/`) ao núcleo Rust:
//! - Zona Pública: `storage-db` (SQLite bundled WAL + FTS5)
//! - Cofre E2EE: `vault-crypto` (`CVHD` 226 B, Recovery Key, `vault_state.enc` `CVST`)
//!
//! Nota arquitetural: `src-tauri` NÃO depende de `extractors` nem `epub-sanitize`
//! (gate `cargo tree` da Seção 9.4).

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
use tauri::State;
use vault_crypto::{
    Argon2Params, Dek, HEADER_LEN, NameKey, RecoveryKey, Rkw, StateKey, VaultCryptoError,
    VaultHeader, VaultStateEnvelope, VaultStateV1, decode_recovery_key, derive_name_key,
    derive_state_key, load_state, save_state_atomic,
};
use zeroize::Zeroizing;

const MAX_NOTE_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_PASSWORD_BYTES: usize = 1024;
const MIN_PASSWORD_CHARS: usize = 10;

struct UnlockedVault {
    _dek: Dek,
    _name_key: NameKey,
    _state_key: StateKey,
    _rkw: Rkw,
    _header: VaultHeader,
    _state: VaultStateV1,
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
    pub reading_percent: f64,
    pub downloaded: bool,
    pub excerpt: String,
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
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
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
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let Ok(file) = opts.open(&path) else {
        return String::new();
    };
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
    for (id, name) in [("livros", "Livros"), ("artigos", "Artigos"), ("notas", "Notas")] {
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
        let _ = rustix::process::set_dumpable_behavior(
            rustix::process::DumpableBehavior::NotDumpable,
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn harden_linux_process() {}

#[tauri::command]
fn list_library(state: State<'_, AppState>) -> Result<LibrarySnapshot, String> {
    let (folders, files) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let folders = db
            .list_user_folders()
            .map_err(|_| "falha ao listar pastas".to_string())?;
        let files = db
            .list_active_files()
            .map_err(|_| "falha ao listar arquivos".to_string())?;
        (folders, files)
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
        .into_iter()
        .map(|f| {
            let excerpt = if matches!(f.extension.to_ascii_lowercase().as_str(), "md" | "txt") {
                read_note_excerpt(&state.data_dir, &f.id)
            } else {
                String::new()
            };
            DocumentDto {
                id: f.id,
                zone: "public",
                title: display_title_from_filename(&f.filename),
                logical_path: f.relative_path,
                folder: f.parent_folder_id.unwrap_or_default(),
                format: ext_to_format(&f.extension),
                size_bytes: f.size_bytes,
                reading_percent: f.reading_percent,
                downloaded: f.is_downloaded,
                excerpt,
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
    db.soft_delete_user_folder(&folder_id, now_ms())
        .map_err(|_| "não foi possível excluir a pasta".to_string())?;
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

    let insert_res = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.insert_local_file(&NewLocalFile {
            id: &id,
            parent_folder_id: Some(&folder.id),
            relative_path: &relative_path,
            filename: &filename,
            extension: "md",
            mime_type: ext_to_mime("md"),
            size_bytes,
            sha256: &digest,
            now_ms: now_ms(),
            body_text: Some(&content),
        })
    };
    if let Err(err) = insert_res {
        let _ = fs::remove_file(&target_file);
        return Err(format!("não foi possível registrar a nota: {err}"));
    }

    Ok(DocumentDto {
        id,
        zone: "public",
        title: display_title_from_filename(&filename),
        logical_path: relative_path,
        folder: folder.id,
        format: "MD".to_string(),
        size_bytes,
        reading_percent: 0.0,
        downloaded: true,
        excerpt: content.chars().take(160).collect(),
    })
}

#[tauri::command]
fn read_note_content(state: State<'_, AppState>, file_id: String) -> Result<String, String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let exists = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.list_active_files()
            .map_err(|_| "falha ao consultar documento".to_string())?
            .into_iter()
            .any(|f| f.id == file_id)
    };
    if !exists {
        return Err("documento não encontrado".to_string());
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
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
fn update_note(
    state: State<'_, AppState>,
    file_id: String,
    content: String,
) -> Result<(), String> {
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
            .list_active_files()
            .map_err(|_| "falha ao consultar banco".to_string())?
            .into_iter()
            .any(|f| f.id == file_id);
        if !active {
            return Err("documento não encontrado".to_string());
        }
    }
    write_private_file_atomic(&target_file, bytes)?;

    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.update_file_content(&file_id, &content, size_bytes, &digest, now_ms())
        .map_err(|_| "não foi possível atualizar a nota".to_string())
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
    db.rename_file(&file_id, &clean, now_ms())
        .map_err(|_| "não foi possível renomear o documento".to_string())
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
        .map_err(|_| "não foi possível mover o documento".to_string())
}

/// Move o documento para a Lixeira (soft-delete no SQLite; preserva o arquivo local para restauração).
#[tauri::command]
fn trash_document(state: State<'_, AppState>, file_id: String) -> Result<bool, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.soft_delete_file(&file_id, now_ms())
        .map_err(|_| "não foi possível mover o documento para a Lixeira".to_string())
}

/// Restaura um documento da Lixeira.
#[tauri::command]
fn restore_document(state: State<'_, AppState>, file_id: String) -> Result<bool, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.restore_file(&file_id)
        .map_err(|_| "não foi possível restaurar o documento".to_string())
}

/// Exclui permanentemente o documento do banco e remove o arquivo físico somente se a linha existia.
#[tauri::command]
fn delete_document(state: State<'_, AppState>, file_id: String) -> Result<(), String> {
    let target_file = safe_local_file_path(&state.data_dir, &file_id)?;
    let purged = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.purge_file(&file_id)
            .map_err(|_| "não foi possível excluir o documento".to_string())?
    };
    if !purged {
        return Err("documento não encontrado".to_string());
    }
    let _ = fs::remove_file(&target_file);
    Ok(())
}

#[tauri::command]
fn get_setting(state: State<'_, AppState>, key: String) -> Result<Option<String>, String> {
    let db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.get_setting(&key)
        .map_err(|_| "chave de configuração inválida".to_string())
}

#[tauri::command]
fn set_setting(state: State<'_, AppState>, key: String, value: String) -> Result<(), String> {
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.set_setting(&key, &value)
        .map_err(|_| "não foi possível salvar a configuração".to_string())
}

#[tauri::command]
fn vault_status(state: State<'_, AppState>) -> Result<VaultStatus, String> {
    let unlocked = state
        .vault
        .lock()
        .map_err(|_| "erro de lock no cofre".to_string())?
        .session
        .is_some();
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
            device_label: "Linux Desktop".to_string(),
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
        _dek: dek,
        _name_key: name_key,
        _state_key: state_key,
        _rkw: rkw,
        _header: header,
        _state: loaded_state,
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
        _dek: dek,
        _name_key: name_key,
        _state_key: state_key,
        _rkw: rkw,
        _header: header,
        _state: vstate,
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
            let rk = decode_recovery_key(&rk_str)
                .map_err(|_| "Recovery Key inválida".to_string())?;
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

pub fn run() {
    harden_linux_process();

    let data_dir = match default_data_dir() {
        Ok(d) => d,
        Err(err) => {
            eprintln!("cerne: {err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = ensure_private_dir(&data_dir) {
        eprintln!("cerne: {err}");
        std::process::exit(1);
    }
    let mut db = match StorageDb::open(data_dir.join("library.db")) {
        Ok(db) => db,
        Err(err) => {
            eprintln!("cerne: falha ao abrir library.db: {err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = ensure_default_folders(&mut db) {
        eprintln!("cerne: falha ao preparar pastas iniciais: {err}");
        std::process::exit(1);
    }

    let app_state = AppState {
        data_dir,
        db: Mutex::new(db),
        vault: Mutex::new(VaultSlot {
            epoch: 0,
            session: None,
        }),
        vault_setup_lock: Mutex::new(()),
    };

    if let Err(err) = tauri::Builder::default()
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            list_library,
            search_library,
            create_folder,
            rename_folder,
            delete_folder,
            create_note,
            read_note_content,
            update_note,
            rename_document,
            move_document,
            trash_document,
            restore_document,
            delete_document,
            get_setting,
            set_setting,
            vault_status,
            vault_setup,
            vault_unlock_password,
            vault_unlock_recovery,
            vault_lock,
        ])
        .run(tauri::generate_context!())
    {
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
