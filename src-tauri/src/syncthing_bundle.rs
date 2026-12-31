//! Pacote portável para **Syncthing** (`cerne-sync.json` + `files/` + `covers/`).
//!
//! Fluxo principal:
//! - No **PC (Linux)**: exporta a biblioteca pública completa para uma pasta compartilhada
//!   pelo Syncthing — livros, **capas já extraídas/buscadas**, **nomes sanitizados**,
//!   **pastas**, **progresso de leitura**, **favoritos** e **metadados online (`meta.<id>`)**.
//! - No **Android** (ou outro PC): importa diretamente dessa mesma pasta em uma única ação,
//!   pulando arquivos já presentes com o mesmo tamanho e emitindo `sync-progress` em tempo real.
//!
//! Segurança: zero código `unsafe`, validação estrita contra path traversal em todos os IDs e
//! caminhos do manifesto, escrita atômica de `cerne-sync.json` e execução em `spawn_blocking`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

static SYNCTHING_SYNC_LOCK: Mutex<()> = Mutex::new(());

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use storage_db::library::NewLocalFile;
use tauri::{AppHandle, Manager, State};

use crate::cloud_providers::emit_sync_progress;
use crate::reading_sync::{
    self, DeviceReadingState, MAX_READING_STATE_BYTES, ReadingProgressEntry,
};
use crate::{
    AppState, now_ms, pick_directory_native, safe_cover_file_path, safe_local_file_path,
    write_private_file_atomic,
};

const BUNDLE_FORMAT: &str = "cerne-syncthing-bundle";
const BUNDLE_VERSION: u32 = 1;
const MANIFEST_FILENAME: &str = "cerne-sync.json";
const SETTING_BUNDLE_DIR: &str = "syncthing.bundle_dir";
const SETTING_DISPLAY_DIR: &str = "syncthing.display_dir";
const SETTING_FAVORITES: &str = "ui.favorites";
const MAX_MANIFEST_BYTES: u64 = 64 * 1024 * 1024;

#[cfg(target_os = "android")]
const ANDROID_CANDIDATE_DIRS: &[&str] = &[
    "/storage/emulated/0/Documents/Cerne",
    "/storage/emulated/0/Cerne",
    "/storage/emulated/0/Cerne-Sync",
    "/storage/emulated/0/Documents/Cerne-Sync",
    "/storage/emulated/0/Download/Cerne-Sync",
    "/storage/emulated/0/Syncthing/Cerne-Sync",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncthingBundleManifest {
    pub format: String,
    pub version: u32,
    pub exported_at_ms: i64,
    pub folders: Vec<BundleFolder>,
    #[serde(default)]
    pub favorites: Vec<String>,
    pub books: Vec<BundleBook>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleFolder {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BundleBook {
    pub id: String,
    pub folder_id: Option<String>,
    pub folder_name: Option<String>,
    pub relative_path: String,
    pub filename: String,
    pub extension: String,
    pub mime_type: String,
    pub size_bytes: i64,
    #[serde(default)]
    pub created_time_ms: Option<i64>,
    pub local_mtime_ms: Option<i64>,
    #[serde(default)]
    pub reading_percent: f64,
    #[serde(default)]
    pub position_ref: Option<String>,
    #[serde(default)]
    pub reading_updated_at_ms: Option<i64>,
    #[serde(default)]
    pub cfi: Option<String>,
    #[serde(default)]
    pub notes_json: Option<String>,
    #[serde(default)]
    pub has_cover: bool,
    #[serde(default)]
    pub cover_file: Option<String>,
    pub bundle_file: String,
    #[serde(default)]
    pub meta_json: Option<String>,
    #[serde(default)]
    pub favorite: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncthingBundleInfoDto {
    pub saved_dir: Option<String>,
    pub display_dir: Option<String>,
    pub detected_dir: Option<String>,
    pub has_manifest: bool,
    pub book_count: usize,
    pub cover_count: usize,
    pub exported_at_ms: Option<i64>,
    pub candidate_dirs: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncthingBundleReportDto {
    pub bundle_dir: String,
    pub total: usize,
    pub processed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub covers: usize,
    pub metadata: usize,
    pub progress_updated: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncthingProgressSyncDto {
    pub progress_updated: usize,
    pub metadata_updated: usize,
    pub covers_updated: usize,
    pub pushed_entries: usize,
}

fn is_safe_entity_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.contains("..")
}

fn is_safe_bundle_rel(rel: &str, expected_prefix: &str) -> bool {
    if !rel.starts_with(expected_prefix) || rel.contains('\\') || rel.contains('\0') {
        return false;
    }
    let path = Path::new(rel);
    if path.is_absolute() {
        return false;
    }
    path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|_| "falha ao abrir arquivo para hash".to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|_| "falha ao ler arquivo para hash".to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    Ok(out)
}

fn copy_file_if_changed(src: &Path, dst: &Path) -> Result<bool, String> {
    let src_len = fs::metadata(src)
        .map_err(|_| "arquivo de origem inacessível".to_string())?
        .len();
    if let Ok(dst_meta) = fs::metadata(dst) {
        if dst_meta.is_file() && dst_meta.len() == src_len {
            return Ok(false);
        }
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|_| "falha ao criar subpasta de destino".to_string())?;
    }
    let tmp = dst.with_extension("cerne_tmp");
    {
        let mut reader = File::open(src).map_err(|_| "falha ao ler origem".to_string())?;
        let mut writer = File::create(&tmp).map_err(|_| "falha ao criar destino".to_string())?;
        io::copy(&mut reader, &mut writer).map_err(|_| "falha ao copiar arquivo".to_string())?;
    }
    fs::rename(&tmp, dst).map_err(|_| {
        let _ = fs::remove_file(&tmp);
        "falha ao finalizar cópia de arquivo".to_string()
    })?;
    Ok(true)
}

fn read_manifest_summary(dir: &Path) -> Option<(usize, usize, Option<i64>)> {
    let manifest_path = dir.join(MANIFEST_FILENAME);
    let meta = fs::metadata(&manifest_path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let raw = fs::read(&manifest_path).ok()?;
    let manifest: SyncthingBundleManifest = serde_json::from_slice(&raw).ok()?;
    if manifest.format != BUNDLE_FORMAT {
        return None;
    }
    let cover_count = manifest.books.iter().filter(|b| b.has_cover).count();
    Some((
        manifest.books.len(),
        cover_count,
        Some(manifest.exported_at_ms),
    ))
}

fn read_progress_states_from_dir(dir: &Path) -> Vec<DeviceReadingState> {
    let mut out = Vec::new();
    let progress_dir = dir.join("progress");
    if let Ok(entries) = fs::read_dir(&progress_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.ends_with(".json") || name.ends_with(".cerne_tmp") {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() == 0 || meta.len() as usize > MAX_READING_STATE_BYTES {
                continue;
            }
            if let Ok(bytes) = fs::read(&path) {
                if let Some(state) = reading_sync::parse_reading_state_bytes(&bytes) {
                    out.push(state);
                }
            }
        }
    }
    out
}

fn read_manifest_as_reading_state(dir: &Path) -> Option<DeviceReadingState> {
    let manifest_path = dir.join(MANIFEST_FILENAME);
    let meta = fs::metadata(&manifest_path).ok()?;
    if !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let raw = fs::read(&manifest_path).ok()?;
    let manifest: SyncthingBundleManifest = serde_json::from_slice(&raw).ok()?;
    if manifest.format != BUNDLE_FORMAT {
        return None;
    }
    let entries: Vec<ReadingProgressEntry> = manifest
        .books
        .into_iter()
        .filter(|b| {
            b.reading_percent > 0.0
                || b.position_ref
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                || b.cfi.as_deref().is_some_and(|s| !s.trim().is_empty())
                || b.notes_json
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
        })
        .map(|b| ReadingProgressEntry {
            file_id: b.id,
            sha256: None,
            filename: Some(b.filename),
            reading_percent: b.reading_percent,
            position_ref: b.position_ref.unwrap_or_default(),
            // Nunca usa `manifest.exported_at_ms` como timestamp de leitura: uma re-exportação
            // da biblioteca no PC não deve sobrescrever o progresso real lido no Android.
            updated_at_ms: b.reading_updated_at_ms.unwrap_or(1).max(1),
            cfi: b.cfi,
            notes_json: b.notes_json,
            filename_updated_at_ms: None,
            folder_name: None,
            meta_json: None,
            meta_updated_at_ms: None,
            cover_updated_at_ms: None,
        })
        .collect();
    Some(DeviceReadingState {
        format: reading_sync::READING_STATE_FORMAT.to_string(),
        version: reading_sync::READING_STATE_VERSION,
        device_id: "bundle-manifest".to_string(),
        updated_at_ms: manifest.exported_at_ms,
        favorites: manifest.favorites,
        entries,
    })
}

fn atomic_copy_file(src: &Path, dst: &Path) -> bool {
    if let Some(parent) = dst.parent() {
        if fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let tmp = dst.with_extension("cerne_tmp");
    if fs::copy(src, &tmp).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, dst).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

/// Sincroniza capas atualizadas bidirecionalmente entre `data_dir/covers/` e `<bundle>/covers/`.
/// Retorna quantas capas locais foram atualizadas a partir de outros dispositivos.
fn sync_updated_covers_with_bundle(
    data_dir: &Path,
    bundle_dir: &Path,
    db: &mut storage_db::StorageDb,
    covers_to_pull: &[(String, String, i64)],
    local_entries: &[ReadingProgressEntry],
) -> usize {
    let mut pulled = 0usize;
    for (local_id, remote_id, remote_ts) in covers_to_pull {
        if !is_safe_entity_id(local_id) || !is_safe_entity_id(remote_id) {
            continue;
        }
        let src = bundle_dir.join(format!("covers/{remote_id}.cover"));
        if !src.is_file() {
            continue;
        }
        if let Ok(dst) = safe_cover_file_path(data_dir, local_id) {
            if atomic_copy_file(&src, &dst) {
                reading_sync::set_setting_ts(
                    db,
                    &format!("{}{local_id}", reading_sync::SETTING_COVER_TS_PREFIX),
                    *remote_ts,
                );
                pulled += 1;
            }
        }
    }

    for entry in local_entries {
        if entry.cover_updated_at_ms.unwrap_or(0) <= 0 || !is_safe_entity_id(&entry.file_id) {
            continue;
        }
        let Ok(src) = safe_cover_file_path(data_dir, &entry.file_id) else {
            continue;
        };
        if !src.is_file() {
            continue;
        }
        let rel = format!("covers/{}.cover", entry.file_id);
        let dst = bundle_dir.join(&rel);
        let copied = copy_if_newer(&src, &dst);
        #[cfg(target_os = "android")]
        if copied
            && bundle_dir
                .to_string_lossy()
                .contains("/cache/syncthing_bundle")
        {
            let _ = crate::android_bridge::copy_file_to_picked_tree(
                &src.to_string_lossy(),
                &rel,
                "application/octet-stream",
            );
        }
        let _ = copied;
    }

    pulled
}

fn copy_if_newer(src: &Path, dst: &Path) -> bool {
    let Ok(src_meta) = fs::metadata(src) else {
        return false;
    };
    if !src_meta.is_file() {
        return false;
    }
    let src_mtime = src_meta.modified().ok();
    let should_copy = match fs::metadata(dst) {
        Ok(dst_meta) => match (src_mtime, dst_meta.modified().ok()) {
            (Some(sm), Some(dm)) => sm > dm,
            _ => false,
        },
        Err(_) => true,
    };
    if should_copy {
        return atomic_copy_file(src, dst);
    }
    false
}

/// Sincronização bidirecional E2EE do Cofre pelo Syncthing.
/// Copia exclusivamente arquivos já cifrados (`vault_header.bin`, `vault_state.enc` e `vault_blobs/*`),
/// exige `vault_header.bin` idêntico antes de mesclar estado/blobs (impede corrupção se dois Cofres
/// distintos forem criados em paralelo) e escreve de volta via SAF no Android.
fn sync_vault_with_bundle(data_dir: &Path, bundle_dir: &Path) {
    let bundle_vault = bundle_dir.join("vault");
    let local_header = data_dir.join("vault_header.bin");
    let local_state = data_dir.join("vault_state.enc");
    let bundle_header = bundle_vault.join("vault_header.bin");
    let bundle_state = bundle_vault.join("vault_state.enc");
    #[cfg(target_os = "android")]
    let is_saf_mirror = bundle_dir
        .to_string_lossy()
        .contains("/cache/syncthing_bundle");

    if !local_header.is_file() && !bundle_header.is_file() {
        return;
    }
    if fs::create_dir_all(&bundle_vault).is_err() {
        return;
    }

    // Header (apenas copia se faltar em um dos lados)
    if local_header.is_file() && !bundle_header.is_file() {
        if atomic_copy_file(&local_header, &bundle_header) {
            #[cfg(target_os = "android")]
            if is_saf_mirror {
                let _ = crate::android_bridge::copy_file_to_picked_tree(
                    &bundle_header.to_string_lossy(),
                    "vault/vault_header.bin",
                    "application/octet-stream",
                );
            }
        }
    } else if !local_header.is_file() && bundle_header.is_file() {
        let _ = atomic_copy_file(&bundle_header, &local_header);
    }

    // Segurança: só sincroniza estado/blobs se ambos os dispositivos usam o MESMO Cofre (header idêntico).
    let (Ok(lh), Ok(bh)) = (fs::read(&local_header), fs::read(&bundle_header)) else {
        return;
    };
    if lh != bh {
        return;
    }

    // Estado cifrado (LWW bidirecional por mtime, escrita atômica)
    let pushed_state = copy_if_newer(&local_state, &bundle_state);
    #[cfg(target_os = "android")]
    if pushed_state && is_saf_mirror {
        let _ = crate::android_bridge::copy_file_to_picked_tree(
            &bundle_state.to_string_lossy(),
            "vault/vault_state.enc",
            "application/octet-stream",
        );
    }
    #[cfg(not(target_os = "android"))]
    let _ = pushed_state;
    let _ = copy_if_newer(&bundle_state, &local_state);

    // Blobs cifrados imutáveis (cópia incremental bidirecional)
    let local_blobs = data_dir.join("vault_blobs");
    let bundle_blobs = bundle_vault.join("vault_blobs");
    if local_blobs.is_dir() {
        let _ = fs::create_dir_all(&bundle_blobs);
        if let Ok(entries) = fs::read_dir(&local_blobs) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() {
                    if let Some(name) = p.file_name() {
                        let dst = bundle_blobs.join(name);
                        if !dst.is_file() && atomic_copy_file(&p, &dst) {
                            #[cfg(target_os = "android")]
                            if is_saf_mirror {
                                let rel = format!("vault/vault_blobs/{}", name.to_string_lossy());
                                let _ = crate::android_bridge::copy_file_to_picked_tree(
                                    &dst.to_string_lossy(),
                                    &rel,
                                    "application/octet-stream",
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    if bundle_blobs.is_dir() {
        let _ = fs::create_dir_all(&local_blobs);
        if let Ok(entries) = fs::read_dir(&bundle_blobs) {
            for ent in entries.flatten() {
                let p = ent.path();
                if p.is_file() {
                    if let Some(name) = p.file_name() {
                        let dst = local_blobs.join(name);
                        if !dst.is_file() {
                            let _ = atomic_copy_file(&p, &dst);
                        }
                    }
                }
            }
        }
    }
}

fn write_device_progress_file(dir: &Path, state: &DeviceReadingState) -> Result<(), String> {
    if !is_safe_entity_id(&state.device_id) {
        return Err("device_id inválido para progresso Syncthing".to_string());
    }
    let rel_path = format!("progress/{}.json", state.device_id);
    let encoded = serde_json::to_string_pretty(state)
        .map_err(|_| "falha ao serializar estado de leitura".to_string())?;

    #[cfg(target_os = "android")]
    {
        let dir_str = dir.to_string_lossy();
        let is_staged_cache = dir_str.contains("/cache/syncthing_bundle");
        if is_staged_cache {
            return crate::android_bridge::write_file_to_picked_tree(&rel_path, &encoded);
        }
        let progress_dir = dir.join("progress");
        if fs::create_dir_all(&progress_dir).is_ok()
            && write_private_file_atomic(&dir.join(&rel_path), encoded.as_bytes()).is_ok()
        {
            return Ok(());
        }
        return crate::android_bridge::write_file_to_picked_tree(&rel_path, &encoded);
    }

    #[cfg(not(target_os = "android"))]
    {
        fs::create_dir_all(dir.join("progress"))
            .map_err(|_| "não foi possível criar a pasta progress/ no destino".to_string())?;
        write_private_file_atomic(&dir.join(&rel_path), encoded.as_bytes())
    }
}

#[tauri::command]
pub async fn syncthing_get_bundle_info(
    state: State<'_, AppState>,
) -> Result<SyncthingBundleInfoDto, String> {
    let (saved_dir, display_dir) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let s = db
            .get_setting(SETTING_BUNDLE_DIR)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let d = db
            .get_setting(SETTING_DISPLAY_DIR)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        (s, d)
    };
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "android")]
        let candidates: Vec<String> = ANDROID_CANDIDATE_DIRS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        #[cfg(not(target_os = "android"))]
        let candidates: Vec<String> = Vec::new();

        let detected_dir = saved_dir
            .as_deref()
            .filter(|p| Path::new(p).join(MANIFEST_FILENAME).is_file())
            .map(ToOwned::to_owned)
            .or_else(|| {
                candidates
                    .iter()
                    .find(|p| Path::new(p.as_str()).join(MANIFEST_FILENAME).is_file())
                    .cloned()
            });

        let summary = detected_dir
            .as_deref()
            .and_then(|d| read_manifest_summary(Path::new(d)));

        Ok(SyncthingBundleInfoDto {
            saved_dir: saved_dir.clone(),
            display_dir: display_dir.or(saved_dir),
            detected_dir,
            has_manifest: summary.is_some(),
            book_count: summary.map(|s| s.0).unwrap_or(0),
            cover_count: summary.map(|s| s.1).unwrap_or(0),
            exported_at_ms: summary.and_then(|s| s.2),
            candidate_dirs: candidates,
        })
    })
    .await
    .map_err(|_| "falha ao consultar pasta Syncthing".to_string())?
}

#[tauri::command]
pub async fn syncthing_pick_bundle_dir(
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    let picked = tauri::async_runtime::spawn_blocking(crate::android_bridge::pick_directory)
        .await
        .map_err(|_| "falha ao abrir seletor de pasta Android".to_string())??;
    #[cfg(not(target_os = "android"))]
    let picked = tauri::async_runtime::spawn_blocking(|| {
        Ok::<Option<(String, Option<String>)>, String>(pick_directory_native()?.map(|p| {
            let s = p.to_string_lossy().into_owned();
            (s.clone(), Some(s))
        }))
    })
    .await
    .map_err(|_| "falha ao abrir seletor de pasta".to_string())??;

    let Some((actual_dir, display_opt)) = picked else {
        return Ok(None);
    };
    let display = display_opt.unwrap_or_else(|| actual_dir.clone());
    if let Ok(mut db) = state.db.lock() {
        let _ = db.set_setting(SETTING_BUNDLE_DIR, &actual_dir);
        let _ = db.set_setting(SETTING_DISPLAY_DIR, &display);
    }
    Ok(Some(display))
}

#[tauri::command]
pub async fn syncthing_export_bundle(
    app: AppHandle,
    target_dir: Option<String>,
) -> Result<Option<SyncthingBundleReportDto>, String> {
    let dir = match target_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(p) => PathBuf::from(p),
        None => {
            let picked = tauri::async_runtime::spawn_blocking(pick_directory_native)
                .await
                .map_err(|_| "falha ao abrir seletor de pasta".to_string())??;
            match picked {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };

    tauri::async_runtime::spawn_blocking(move || {
        let _sync_guard = SYNCTHING_SYNC_LOCK
            .lock()
            .map_err(|_| "erro de lock na sincronização Syncthing".to_string())?;
        let state = app.state::<AppState>();
        let data_dir = state.data_dir.clone();
        emit_sync_progress(&app, "Syncthing", "preparing", 0, 0, 0, 0, 0, "", false);

        fs::create_dir_all(dir.join("files"))
            .map_err(|_| "não foi possível criar a pasta files/ no destino".to_string())?;
        fs::create_dir_all(dir.join("covers"))
            .map_err(|_| "não foi possível criar a pasta covers/ no destino".to_string())?;
        let _ = fs::create_dir_all(dir.join("progress"));

        // Se já existe `cerne-sync.json` no destino (ex.: outro PC ou Android), importa
        // livros/pastas/capas novos antes de reexportar a união, evitando perda de livros.
        let mut imported_missing_books = 0usize;
        if let Ok(raw) = fs::read(dir.join(MANIFEST_FILENAME)) {
            if raw.len() as u64 <= MAX_MANIFEST_BYTES {
                if let Ok(existing_manifest) =
                    serde_json::from_slice::<SyncthingBundleManifest>(&raw)
                {
                    if existing_manifest.format == BUNDLE_FORMAT {
                        let ts = now_ms();
                        let mut folder_map: HashMap<String, (String, String)> = HashMap::new();
                        let mut folder_by_name: HashMap<String, (String, String)> = HashMap::new();
                        if let Ok(mut db) = state.db.lock() {
                            for existing in db.list_user_folders().unwrap_or_default() {
                                folder_by_name.insert(
                                    existing.name.to_lowercase(),
                                    (existing.id, existing.name),
                                );
                            }
                            for bf in &existing_manifest.folders {
                                if !is_safe_entity_id(&bf.id) || bf.name.trim().is_empty() {
                                    continue;
                                }
                                let key = bf.name.trim().to_lowercase();
                                if let Some(found) = folder_by_name.get(&key) {
                                    folder_map.insert(bf.id.clone(), found.clone());
                                } else if let Ok(created) =
                                    db.create_user_folder(&bf.id, bf.name.trim(), ts)
                                {
                                    let pair = (created.id, created.name);
                                    folder_by_name.insert(key, pair.clone());
                                    folder_map.insert(bf.id.clone(), pair);
                                }
                            }
                        }
                        for book in &existing_manifest.books {
                            if !is_safe_entity_id(&book.id)
                                || !is_safe_bundle_rel(&book.bundle_file, "files/")
                            {
                                continue;
                            }
                            let already_exists = state
                                .db
                                .lock()
                                .ok()
                                .and_then(|db| db.has_active_file(&book.id).ok())
                                .unwrap_or(true);
                            if already_exists {
                                continue;
                            }
                            let src_file = dir.join(&book.bundle_file);
                            if !src_file.is_file() {
                                continue;
                            }
                            let Ok(dst_file) = safe_local_file_path(&data_dir, &book.id) else {
                                continue;
                            };
                            if copy_file_if_changed(&src_file, &dst_file).is_err() {
                                continue;
                            }
                            if let Some(cover_rel) = &book.cover_file {
                                if is_safe_bundle_rel(cover_rel, "covers/") {
                                    let src_cover = dir.join(cover_rel);
                                    if src_cover.is_file() {
                                        if let Ok(dst_cover) =
                                            safe_cover_file_path(&data_dir, &book.id)
                                        {
                                            let _ = copy_file_if_changed(&src_cover, &dst_cover);
                                        }
                                    }
                                }
                            }
                            let resolved_folder = book
                                .folder_id
                                .as_deref()
                                .and_then(|fid| folder_map.get(fid).cloned())
                                .or_else(|| {
                                    book.folder_name.as_deref().and_then(|n| {
                                        folder_by_name.get(&n.trim().to_lowercase()).cloned()
                                    })
                                });
                            let size_bytes = fs::metadata(&dst_file)
                                .map(|m| i64::try_from(m.len()).unwrap_or(0))
                                .unwrap_or(book.size_bytes.max(0));
                            let sha256 = sha256_file_hex(&dst_file).unwrap_or_default();
                            let safe_rel = match &resolved_folder {
                                Some((_, fname)) => format!("{fname}/{}", book.filename),
                                None => book.filename.clone(),
                            };
                            if let Ok(mut db) = state.db.lock() {
                                let new_file = NewLocalFile {
                                    id: &book.id,
                                    parent_folder_id: resolved_folder
                                        .as_ref()
                                        .map(|(id, _)| id.as_str()),
                                    relative_path: &safe_rel,
                                    filename: &book.filename,
                                    extension: &book.extension,
                                    mime_type: &book.mime_type,
                                    size_bytes,
                                    sha256: &sha256,
                                    now_ms: book.local_mtime_ms.unwrap_or(ts),
                                    body_text: None,
                                };
                                if db.insert_local_file(&new_file).is_ok() {
                                    imported_missing_books += 1;
                                    if let Some(meta_json) = &book.meta_json {
                                        if !meta_json.trim().is_empty() {
                                            let _ = db.set_setting(
                                                &format!("meta.{}", book.id),
                                                meta_json,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Antes de exportar, mescla progresso, nomes sanitizados, metadados e capas mais recentes
        // vindos de outros dispositivos (ex.: Android) em `progress/*.json` e `cerne-sync.json`.
        let mut incoming_states = read_progress_states_from_dir(&dir);
        if let Some(manifest_state) = read_manifest_as_reading_state(&dir) {
            incoming_states.push(manifest_state);
        }
        let progress_updated = {
            let mut db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            let summary =
                reading_sync::merge_remote_reading_states_detailed(&mut db, &incoming_states)
                    .unwrap_or_default();
            let covers_pulled = sync_updated_covers_with_bundle(
                &data_dir,
                &dir,
                &mut db,
                &summary.covers_to_pull,
                &[],
            );
            summary.progress_updated + summary.metadata_updated + covers_pulled
        };

        let (
            folders,
            files,
            favorites,
            meta_map,
            cfi_map,
            notes_map,
            rename_ts_map,
            local_reading_state,
        ) = {
            let mut db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            let folders = db
                .list_user_folders()
                .map_err(|_| "falha ao listar pastas".to_string())?;
            let files = db
                .list_active_files()
                .map_err(|_| "falha ao listar arquivos".to_string())?;
            let fav_raw = db.get_setting(SETTING_FAVORITES).ok().flatten();
            let favorites: Vec<String> = fav_raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
                .unwrap_or_default();
            let mut meta_map = HashMap::new();
            let mut cfi_map = HashMap::new();
            let mut notes_map = HashMap::new();
            let mut rename_ts_map = HashMap::new();
            for f in &files {
                let key = format!("meta.{}", f.id);
                if let Ok(Some(val)) = db.get_setting(&key) {
                    if !val.trim().is_empty() {
                        meta_map.insert(f.id.clone(), val);
                    }
                }
                if let Ok(Some(cfi)) = db.get_setting(&format!("reader.cfi.{}", f.id)) {
                    let trimmed = cfi.trim();
                    if !trimmed.is_empty() {
                        cfi_map.insert(f.id.clone(), trimmed.to_string());
                    }
                }
                if let Ok(Some(notes)) = db.get_setting(&format!("reader.notes.{}", f.id)) {
                    if !notes.trim().is_empty() {
                        notes_map.insert(f.id.clone(), notes);
                    }
                }
                let rts = reading_sync::get_setting_ts(
                    &db,
                    &format!("{}{}", reading_sync::SETTING_RENAME_TS_PREFIX, f.id),
                );
                if rts > 0 {
                    rename_ts_map.insert(f.id.clone(), rts);
                }
            }
            let local_reading_state = reading_sync::build_local_reading_state(&mut db).ok();
            (
                folders,
                files,
                favorites,
                meta_map,
                cfi_map,
                notes_map,
                rename_ts_map,
                local_reading_state,
            )
        };

        let fav_set: HashSet<&str> = favorites.iter().map(String::as_str).collect();
        let folder_names: HashMap<&str, &str> = folders
            .iter()
            .map(|f| (f.id.as_str(), f.name.as_str()))
            .collect();

        let total = files.len();
        let mut books = Vec::with_capacity(total);
        let mut processed = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut covers_exported = 0usize;
        let mut metadata_exported = 0usize;

        for (idx, f) in files.iter().enumerate() {
            emit_sync_progress(
                &app,
                "Syncthing",
                "uploading",
                idx,
                total,
                processed,
                skipped,
                failed,
                &f.filename,
                false,
            );
            let Ok(src_file) = safe_local_file_path(&data_dir, &f.id) else {
                skipped += 1;
                continue;
            };
            if !src_file.is_file() {
                skipped += 1;
                continue;
            }
            let ext_clean = f.extension.trim().trim_start_matches('.').to_lowercase();
            let bundle_file_rel = if ext_clean.is_empty() {
                format!("files/{}", f.id)
            } else {
                format!("files/{}.{}", f.id, ext_clean)
            };
            let dst_file = dir.join(&bundle_file_rel);
            match copy_file_if_changed(&src_file, &dst_file) {
                Ok(true) => {
                    #[cfg(target_os = "android")]
                    if dir.to_string_lossy().contains("/cache/syncthing_bundle") {
                        let _ = crate::android_bridge::copy_file_to_picked_tree(
                            &src_file.to_string_lossy(),
                            &bundle_file_rel,
                            &f.mime_type,
                        );
                    }
                    processed += 1;
                }
                Ok(false) => skipped += 1,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            }

            let mut cover_file_rel = None;
            let mut has_cover = false;
            if let Ok(src_cover) = safe_cover_file_path(&data_dir, &f.id) {
                if src_cover.is_file() {
                    let rel = format!("covers/{}.cover", f.id);
                    if let Ok(copied_cover) = copy_file_if_changed(&src_cover, &dir.join(&rel)) {
                        #[cfg(target_os = "android")]
                        if copied_cover && dir.to_string_lossy().contains("/cache/syncthing_bundle")
                        {
                            let _ = crate::android_bridge::copy_file_to_picked_tree(
                                &src_cover.to_string_lossy(),
                                &rel,
                                "application/octet-stream",
                            );
                        }
                        let _ = copied_cover;
                        cover_file_rel = Some(rel);
                        has_cover = true;
                        covers_exported += 1;
                    }
                }
            }

            let meta_json = meta_map.get(&f.id).cloned();
            if meta_json.is_some() {
                metadata_exported += 1;
            }

            books.push(BundleBook {
                id: f.id.clone(),
                folder_id: f.parent_folder_id.clone(),
                folder_name: f
                    .parent_folder_id
                    .as_deref()
                    .and_then(|fid| folder_names.get(fid).copied())
                    .map(ToOwned::to_owned),
                relative_path: f.relative_path.clone(),
                filename: f.filename.clone(),
                extension: f.extension.clone(),
                mime_type: f.mime_type.clone(),
                size_bytes: f.size_bytes,
                created_time_ms: f.created_time_ms.or(f.local_mtime_ms),
                local_mtime_ms: Some(
                    rename_ts_map
                        .get(&f.id)
                        .copied()
                        .unwrap_or(0)
                        .max(f.local_mtime_ms.unwrap_or(0)),
                )
                .filter(|&t| t > 0),
                reading_percent: f.reading_percent,
                position_ref: f.reading_position_ref.clone(),
                reading_updated_at_ms: f.reading_updated_at_ms,
                cfi: cfi_map.get(&f.id).cloned(),
                notes_json: notes_map.get(&f.id).cloned(),
                has_cover,
                cover_file: cover_file_rel,
                bundle_file: bundle_file_rel,
                meta_json,
                favorite: fav_set.contains(f.id.as_str()),
            });

            emit_sync_progress(
                &app,
                "Syncthing",
                "uploading",
                idx + 1,
                total,
                processed,
                skipped,
                failed,
                &f.filename,
                false,
            );
        }

        let manifest = SyncthingBundleManifest {
            format: BUNDLE_FORMAT.to_string(),
            version: BUNDLE_VERSION,
            exported_at_ms: now_ms(),
            folders: folders
                .into_iter()
                .map(|f| BundleFolder {
                    id: f.id,
                    name: f.name,
                })
                .collect(),
            favorites,
            books,
        };
        let encoded = serde_json::to_vec_pretty(&manifest)
            .map_err(|_| "falha ao serializar manifesto Syncthing".to_string())?;
        write_private_file_atomic(&dir.join(MANIFEST_FILENAME), &encoded)?;
        #[cfg(target_os = "android")]
        if dir.to_string_lossy().contains("/cache/syncthing_bundle") {
            if let Ok(json_str) = std::str::from_utf8(&encoded) {
                let _ =
                    crate::android_bridge::write_file_to_picked_tree(MANIFEST_FILENAME, json_str);
            }
        }
        if let Some(ref reading_state) = local_reading_state {
            let _ = write_device_progress_file(&dir, reading_state);
        }
        // Sincroniza o Cofre E2EE (apenas arquivos já cifrados: header, state e blobs).
        sync_vault_with_bundle(&state.data_dir, &dir);

        let dir_str = dir.to_string_lossy().into_owned();
        if let Ok(mut db) = state.db.lock() {
            let _ = db.set_setting(SETTING_BUNDLE_DIR, &dir_str);
        }

        emit_sync_progress(
            &app,
            "Syncthing",
            "done",
            total,
            total,
            processed,
            skipped,
            failed,
            "",
            true,
        );

        Ok(Some(SyncthingBundleReportDto {
            bundle_dir: dir_str,
            total,
            processed: processed + imported_missing_books,
            skipped,
            failed,
            covers: covers_exported,
            metadata: metadata_exported,
            progress_updated,
        }))
    })
    .await
    .map_err(|_| "exportação Syncthing cancelada".to_string())?
}

#[tauri::command]
pub async fn syncthing_import_bundle(
    app: AppHandle,
    state: State<'_, AppState>,
    source_dir: Option<String>,
) -> Result<Option<SyncthingBundleReportDto>, String> {
    let saved_display_dir = state
        .db
        .lock()
        .ok()
        .and_then(|db| db.get_setting(SETTING_DISPLAY_DIR).ok().flatten())
        .filter(|s| !s.trim().is_empty());

    let dir = match source_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(p) => {
            #[cfg(target_os = "android")]
            {
                let mut resolved = PathBuf::from(p);
                let is_friendly_same = saved_display_dir.as_deref() == Some(p);
                if is_friendly_same
                    || p.contains("/cache/syncthing_bundle")
                    || !resolved.join(MANIFEST_FILENAME).is_file()
                {
                    if let Ok(Ok(Some((refreshed, _)))) = tauri::async_runtime::spawn_blocking(
                        crate::android_bridge::refresh_picked_tree,
                    )
                    .await
                    {
                        resolved = PathBuf::from(refreshed);
                    }
                }
                resolved
            }
            #[cfg(not(target_os = "android"))]
            {
                PathBuf::from(p)
            }
        }
        None => {
            let picked = tauri::async_runtime::spawn_blocking(pick_directory_native)
                .await
                .map_err(|_| "falha ao abrir seletor de pasta".to_string())??;
            match picked {
                Some(p) => p,
                None => return Ok(None),
            }
        }
    };

    tauri::async_runtime::spawn_blocking(move || {
        let _sync_guard = SYNCTHING_SYNC_LOCK
            .lock()
            .map_err(|_| "erro de lock na sincronização Syncthing".to_string())?;
        let state = app.state::<AppState>();
        let data_dir = state.data_dir.clone();
        emit_sync_progress(&app, "Syncthing", "preparing", 0, 0, 0, 0, 0, "", false);

        let manifest_path = dir.join(MANIFEST_FILENAME);
        let meta = match fs::metadata(&manifest_path) {
            Ok(m) if m.is_file() && m.len() <= MAX_MANIFEST_BYTES => m,
            _ => {
                emit_sync_progress(&app, "Syncthing", "error", 0, 0, 0, 0, 1, "", true);
                return Err(format!(
                    "Arquivo {MANIFEST_FILENAME} não encontrado em {}",
                    dir.to_string_lossy()
                ));
            }
        };
        let _ = meta;
        let raw = match fs::read(&manifest_path) {
            Ok(bytes) => bytes,
            Err(e) => {
                emit_sync_progress(&app, "Syncthing", "error", 0, 0, 0, 0, 1, "", true);
                return Err(format!(
                    "Sem permissão ou falha ao ler {MANIFEST_FILENAME}: {e}. Toque no botão Pasta e selecione a pasta novamente."
                ));
            }
        };
        let manifest: SyncthingBundleManifest = match serde_json::from_slice(&raw) {
            Ok(m) => m,
            Err(_) => {
                emit_sync_progress(&app, "Syncthing", "error", 0, 0, 0, 0, 1, "", true);
                return Err("manifesto cerne-sync.json inválido ou corrompido".to_string());
            }
        };
        if manifest.format != BUNDLE_FORMAT {
            emit_sync_progress(&app, "Syncthing", "error", 0, 0, 0, 0, 1, "", true);
            return Err("formato de manifesto Syncthing não reconhecido".to_string());
        }

        let ts = now_ms();
        // Garante pastas no banco (mapeia folder_id do manifesto -> folder_id local por nome)
        // e carrega snapshot dos arquivos locais para aplicar LWW sem sobrescrever nomes sanitizados.
        let mut folder_map: HashMap<String, (String, String)> = HashMap::new();
        let mut folder_by_name: HashMap<String, (String, String)> = HashMap::new();
        let mut local_files_by_id: HashMap<String, (String, Option<String>, i64)> = HashMap::new();
        {
            let mut db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            for existing in db.list_user_folders().unwrap_or_default() {
                folder_by_name.insert(existing.name.to_lowercase(), (existing.id, existing.name));
            }
            for f in db.list_active_files().unwrap_or_default() {
                let rename_ts = reading_sync::get_setting_ts(
                    &db,
                    &format!("{}{}", reading_sync::SETTING_RENAME_TS_PREFIX, f.id),
                );
                let eff_ts = rename_ts.max(f.local_mtime_ms.unwrap_or(0));
                local_files_by_id.insert(f.id, (f.filename, f.parent_folder_id, eff_ts));
            }
            for bf in &manifest.folders {
                if !is_safe_entity_id(&bf.id) || bf.name.trim().is_empty() {
                    continue;
                }
                let key = bf.name.trim().to_lowercase();
                if let Some(found) = folder_by_name.get(&key) {
                    folder_map.insert(bf.id.clone(), found.clone());
                } else if let Ok(created) = db.create_user_folder(&bf.id, bf.name.trim(), ts) {
                    let pair = (created.id, created.name);
                    folder_by_name.insert(key, pair.clone());
                    folder_map.insert(bf.id.clone(), pair);
                }
            }
        }

        let total = manifest.books.len();
        let mut processed = 0usize;
        let mut skipped = 0usize;
        let mut failed = 0usize;
        let mut covers_imported = 0usize;
        let mut metadata_imported = 0usize;
        let mut progress_updated = 0usize;
        let mut favs_to_add: HashSet<String> = manifest
            .favorites
            .into_iter()
            .filter(|id| is_safe_entity_id(id))
            .collect();

        for (idx, book) in manifest.books.iter().enumerate() {
            emit_sync_progress(
                &app,
                "Syncthing",
                "uploading",
                idx,
                total,
                processed,
                skipped,
                failed,
                &book.filename,
                false,
            );

            if !is_safe_entity_id(&book.id) || !is_safe_bundle_rel(&book.bundle_file, "files/") {
                skipped += 1;
                continue;
            }
            let src_file = dir.join(&book.bundle_file);
            if !src_file.is_file() {
                skipped += 1;
                continue;
            }
            let Ok(dst_file) = safe_local_file_path(&data_dir, &book.id) else {
                skipped += 1;
                continue;
            };

            let copied = match copy_file_if_changed(&src_file, &dst_file) {
                Ok(c) => c,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };

            // Copia a capa já pronta do pacote sem sobrescrever uma capa local mais recente.
            if let Some(cover_rel) = &book.cover_file {
                if is_safe_bundle_rel(cover_rel, "covers/") {
                    let src_cover = dir.join(cover_rel);
                    if src_cover.is_file() {
                        if let Ok(dst_cover) = safe_cover_file_path(&data_dir, &book.id) {
                            let should_copy = if dst_cover.is_file() {
                                copy_if_newer(&src_cover, &dst_cover)
                            } else {
                                copy_file_if_changed(&src_cover, &dst_cover).unwrap_or(false)
                            };
                            if should_copy {
                                covers_imported += 1;
                            }
                        }
                    }
                }
            }

            // Garante pasta do livro (caso venha em folder_name mas não em folders[]).
            let resolved_folder = book
                .folder_id
                .as_deref()
                .and_then(|fid| folder_map.get(fid).cloned())
                .or_else(|| {
                    book.folder_name
                        .as_deref()
                        .and_then(|n| folder_by_name.get(&n.trim().to_lowercase()).cloned())
                });

            let size_bytes = fs::metadata(&dst_file)
                .map(|m| i64::try_from(m.len()).unwrap_or(0))
                .unwrap_or(book.size_bytes.max(0));

            let sha256 = if copied {
                match sha256_file_hex(&dst_file) {
                    Ok(h) => h,
                    Err(_) => {
                        failed += 1;
                        continue;
                    }
                }
            } else {
                String::new()
            };

            let safe_rel = match &resolved_folder {
                Some((_, fname)) => format!("{fname}/{}", book.filename),
                None => book.filename.clone(),
            };

            let db_ok = {
                let mut db = state
                    .db
                    .lock()
                    .map_err(|_| "erro de lock no banco".to_string())?;
                let exists = db.has_active_file(&book.id).unwrap_or(false);
                if !exists {
                    let final_sha = if sha256.is_empty() {
                        sha256_file_hex(&dst_file).unwrap_or_default()
                    } else {
                        sha256
                    };
                    let new_file = NewLocalFile {
                        id: &book.id,
                        parent_folder_id: resolved_folder.as_ref().map(|(id, _)| id.as_str()),
                        relative_path: &safe_rel,
                        filename: &book.filename,
                        extension: &book.extension,
                        mime_type: &book.mime_type,
                        size_bytes,
                        sha256: &final_sha,
                        now_ms: book.created_time_ms.or(book.local_mtime_ms).unwrap_or(ts),
                        body_text: None,
                    };
                    db.insert_local_file(&new_file).is_ok()
                } else {
                    // LWW: só aplica nome/pasta do manifesto se o manifesto for estritamente mais
                    // recente que a última renomeação/sanitização local (nunca perde sanitizações).
                    let remote_ts = book.local_mtime_ms.unwrap_or(0);
                    let local_info = local_files_by_id.get(&book.id);
                    let local_eff_ts = local_info.map(|(_, _, t)| *t).unwrap_or(0);
                    let local_name = local_info.map(|(n, _, _)| n.as_str()).unwrap_or("");
                    let local_folder = local_info.and_then(|(_, fid, _)| fid.as_deref());
                    if remote_ts > local_eff_ts {
                        if book.filename != local_name
                            && db.rename_file(&book.id, &book.filename, remote_ts).is_ok()
                        {
                            reading_sync::set_setting_ts(
                                &mut db,
                                &format!("{}{}", reading_sync::SETTING_RENAME_TS_PREFIX, book.id),
                                remote_ts,
                            );
                        }
                        if let Some((fid, _)) = &resolved_folder {
                            if local_folder != Some(fid.as_str()) {
                                let _ = db.move_file_to_folder(&book.id, fid);
                            }
                        }
                    } else if local_folder.is_none() {
                        if let Some((fid, _)) = &resolved_folder {
                            let _ = db.move_file_to_folder(&book.id, fid);
                        }
                    }
                    true
                }
            };

            if !db_ok {
                failed += 1;
                continue;
            }

            {
                let mut db = state
                    .db
                    .lock()
                    .map_err(|_| "erro de lock no banco".to_string())?;
                let remote_ts = book.reading_updated_at_ms.unwrap_or(1).max(1);
                if reading_sync::merge_book_reading_entry(
                    &mut db,
                    &book.id,
                    book.reading_percent,
                    book.position_ref.as_deref(),
                    remote_ts,
                    book.cfi.as_deref(),
                    book.notes_json.as_deref(),
                    "bundle-manifest",
                ) {
                    progress_updated += 1;
                }
                if let Some(meta_json) = &book.meta_json {
                    if !meta_json.trim().is_empty() {
                        let meta_key = format!("meta.{}", book.id);
                        let meta_ts_key =
                            format!("{}{}", reading_sync::SETTING_META_TS_PREFIX, book.id);
                        let has_local_meta = db
                            .get_setting(&meta_key)
                            .ok()
                            .flatten()
                            .is_some_and(|s| !s.trim().is_empty());
                        let local_meta_ts = reading_sync::get_setting_ts(&db, &meta_ts_key);
                        let remote_meta_ts = book.local_mtime_ms.unwrap_or(1).max(1);
                        if (!has_local_meta || remote_meta_ts > local_meta_ts)
                            && db.set_setting(&meta_key, meta_json).is_ok()
                        {
                            reading_sync::set_setting_ts(&mut db, &meta_ts_key, remote_meta_ts);
                            metadata_imported += 1;
                        }
                    }
                }
            }

            if book.favorite {
                favs_to_add.insert(book.id.clone());
            }
            if copied {
                processed += 1;
            } else {
                skipped += 1;
            }

            emit_sync_progress(
                &app,
                "Syncthing",
                "uploading",
                idx + 1,
                total,
                processed,
                skipped,
                failed,
                &book.filename,
                false,
            );
        }

        // Mescla progresso, nomes sanitizados, pastas e metadados de todos os dispositivos em
        // `progress/*.json` (LWW) e grava o estado deste dispositivo de volta na pasta compartilhada.
        let remote_progress_states = read_progress_states_from_dir(&dir);
        let local_reading_state = {
            let mut db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            let summary =
                reading_sync::merge_remote_reading_states_detailed(&mut db, &remote_progress_states)
                    .unwrap_or_default();
            progress_updated += summary.progress_updated;
            metadata_imported += summary.metadata_updated;
            let mut merged: HashSet<String> = db
                .get_setting(SETTING_FAVORITES)
                .ok()
                .flatten()
                .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
                .unwrap_or_default()
                .into_iter()
                .collect();
            merged.extend(favs_to_add);
            if let Ok(json) = serde_json::to_string(&merged.into_iter().collect::<Vec<_>>()) {
                let _ = db.set_setting(SETTING_FAVORITES, &json);
            }
            let dir_str = dir.to_string_lossy().into_owned();
            let _ = db.set_setting(SETTING_BUNDLE_DIR, &dir_str);
            let local = reading_sync::build_local_reading_state(&mut db).ok();
            let local_entries = local
                .as_ref()
                .map(|s| s.entries.as_slice())
                .unwrap_or(&[]);
            covers_imported += sync_updated_covers_with_bundle(
                &data_dir,
                &dir,
                &mut db,
                &summary.covers_to_pull,
                local_entries,
            );
            local
        };
        if let Some(ref reading_state) = local_reading_state {
            let _ = write_device_progress_file(&dir, reading_state);
        }
        // Sincroniza o Cofre E2EE (apenas arquivos já cifrados: header, state e blobs).
        sync_vault_with_bundle(&state.data_dir, &dir);

        let dir_str = dir.to_string_lossy().into_owned();
        let display_out = saved_display_dir.unwrap_or_else(|| dir_str.clone());

        emit_sync_progress(
            &app,
            "Syncthing",
            "done",
            total,
            total,
            processed,
            skipped,
            failed,
            "",
            true,
        );

        Ok(Some(SyncthingBundleReportDto {
            bundle_dir: display_out,
            total,
            processed,
            skipped,
            failed,
            covers: covers_imported,
            metadata: metadata_imported,
            progress_updated,
        }))
    })
    .await
    .map_err(|_| "importação Syncthing cancelada".to_string())?
}

/// Sincronização rápida e leve apenas do progresso de leitura (`progress/<device_id>.json`),
/// sem copiar livros nem capas — ideal para rodar automaticamente ao virar páginas ou fechar um livro.
#[tauri::command]
pub async fn syncthing_sync_progress(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SyncthingProgressSyncDto, String> {
    let saved_dir = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.get_setting(SETTING_BUNDLE_DIR)
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    };
    let Some(saved_dir) = saved_dir else {
        return Ok(SyncthingProgressSyncDto {
            progress_updated: 0,
            metadata_updated: 0,
            covers_updated: 0,
            pushed_entries: 0,
        });
    };

    tauri::async_runtime::spawn_blocking(move || {
        // Non-blocking: se um import/export completo já está rodando, não disputa a mesma pasta.
        let Ok(_sync_guard) = SYNCTHING_SYNC_LOCK.try_lock() else {
            return Ok(SyncthingProgressSyncDto {
                progress_updated: 0,
                metadata_updated: 0,
                covers_updated: 0,
                pushed_entries: 0,
            });
        };
        #[cfg(target_os = "android")]
        let resolved_dir = {
            let mut p = PathBuf::from(&saved_dir);
            if let Ok(Some((refreshed, _))) = crate::android_bridge::refresh_picked_progress() {
                p = PathBuf::from(refreshed);
            }
            p
        };
        #[cfg(not(target_os = "android"))]
        let resolved_dir = PathBuf::from(&saved_dir);
        if !resolved_dir.is_dir() {
            return Ok(SyncthingProgressSyncDto {
                progress_updated: 0,
                metadata_updated: 0,
                covers_updated: 0,
                pushed_entries: 0,
            });
        }
        let state = app.state::<AppState>();
        let data_dir = state.data_dir.clone();
        let mut incoming = read_progress_states_from_dir(&resolved_dir);
        if let Some(manifest_state) = read_manifest_as_reading_state(&resolved_dir) {
            incoming.push(manifest_state);
        }
        let (progress_updated, metadata_updated, covers_updated, local_state) = {
            let mut db = state
                .db
                .lock()
                .map_err(|_| "erro de lock no banco".to_string())?;
            let summary = reading_sync::merge_remote_reading_states_detailed(&mut db, &incoming)
                .unwrap_or_default();
            let local = reading_sync::build_local_reading_state(&mut db)?;
            let covers_pulled = sync_updated_covers_with_bundle(
                &data_dir,
                &resolved_dir,
                &mut db,
                &summary.covers_to_pull,
                &local.entries,
            );
            (
                summary.progress_updated,
                summary.metadata_updated,
                covers_pulled,
                local,
            )
        };
        let pushed_entries = local_state.entries.len();
        write_device_progress_file(&resolved_dir, &local_state)?;
        Ok(SyncthingProgressSyncDto {
            progress_updated,
            metadata_updated,
            covers_updated,
            pushed_entries,
        })
    })
    .await
    .map_err(|_| "sincronização rápida de progresso cancelada".to_string())?
}
