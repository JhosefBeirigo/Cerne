//! Sincronização bidirecional LWW (*last-write-wins*) de progresso de leitura,
//! posição exata EPUB (`reader.cfi.<id>`), marcadores/notas (`reader.notes.<id>`) e favoritos.
//!
//! Usado por todos os provedores de sincronização (Syncthing, Google Drive, WebDAV e S3)
//! para garantir que o ponto onde o usuário parou nos livros seja compartilhado entre
//! dispositivos (PC Linux, Android, etc.) sem sobrescrever progresso mais recente e sem
//! depender apenas do ID interno (usa `sha256` como fallback se o livro foi importado
//! separadamente em dois dispositivos).

use std::collections::{HashMap, HashSet};

use core_domain::{Hlc, VaultDeviceId};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use storage_db::StorageDb;

use crate::now_ms;

pub const READING_STATE_FORMAT: &str = "cerne-reading-state";
pub const READING_STATE_VERSION: u32 = 1;
const SETTING_DEVICE_ID: &str = "sync.device_id";
const SETTING_HLC_STATE: &str = "sync.hlc_state";
const SETTING_FAVORITES: &str = "ui.favorites";
pub const SETTING_RENAME_TS_PREFIX: &str = "sync.rename_ts.";
pub const SETTING_COVER_TS_PREFIX: &str = "sync.cover_ts.";
pub const SETTING_META_TS_PREFIX: &str = "sync.meta_ts.";
pub const MAX_READING_STATE_BYTES: usize = 8 * 1024 * 1024;

fn local_hlc_node(db: &mut StorageDb) -> VaultDeviceId {
    let dev = get_or_create_device_id(db);
    let mut node = [0u8; 16];
    for (i, b) in dev.bytes().enumerate() {
        node[i % 16] ^= b;
    }
    VaultDeviceId(node)
}

fn load_local_hlc(db: &mut StorageDb) -> (Hlc, VaultDeviceId) {
    let node = local_hlc_node(db);
    let (wall_ms, counter) = db
        .get_setting(SETTING_HLC_STATE)
        .ok()
        .flatten()
        .and_then(|s| {
            let (w, c) = s.trim().split_once(':')?;
            Some((w.parse::<u64>().ok()?, c.parse::<u32>().ok()?))
        })
        .unwrap_or((0, 0));
    (
        Hlc {
            wall_ms,
            counter,
            node,
        },
        node,
    )
}

fn persist_local_hlc(db: &mut StorageDb, hlc: &Hlc) {
    let _ = db.set_setting(
        SETTING_HLC_STATE,
        &format!("{}:{}", hlc.wall_ms, hlc.counter),
    );
}

/// Avança o Hybrid Logical Clock (`core_domain::Hlc`) local de forma estritamente monotônica
/// e retorna o timestamp em milissegundos para gravações LWW (resistente a clock skew entre PC e Android).
pub fn hlc_tick_ms(db: &mut StorageDb) -> i64 {
    let wall = u64::try_from(now_ms().max(1)).unwrap_or(1);
    hlc_tick_ms_at(db, wall)
}

fn hlc_tick_ms_at(db: &mut StorageDb, wall_now_ms: u64) -> i64 {
    let (cur, node) = load_local_hlc(db);
    let next = cur.tick(wall_now_ms, node).unwrap_or(Hlc {
        wall_ms: cur.wall_ms.max(wall_now_ms).saturating_add(1),
        counter: 0,
        node,
    });
    // Garante estritamente maior que `cur.wall_ms` quando usado em colunas `i64` (ms).
    let effective_wall = if next.wall_ms <= cur.wall_ms {
        cur.wall_ms.saturating_add(1)
    } else {
        next.wall_ms
    };
    let stored = Hlc {
        wall_ms: effective_wall,
        counter: next.counter,
        node,
    };
    persist_local_hlc(db, &stored);
    i64::try_from(stored.wall_ms).unwrap_or(i64::MAX)
}

/// Observa um timestamp remoto no HLC local (com clamp de +24h do `core_domain::Hlc`),
/// garantindo que futuras alterações locais sempre superem o estado remoto mesclado.
pub fn hlc_observe_remote_ms(db: &mut StorageDb, remote_ms: i64) {
    let wall = u64::try_from(now_ms().max(1)).unwrap_or(1);
    hlc_observe_remote_ms_at(db, remote_ms, wall);
}

fn hlc_observe_remote_ms_at(db: &mut StorageDb, remote_ms: i64, wall_now_ms: u64) {
    if remote_ms <= 0 {
        return;
    }
    let (cur, node) = load_local_hlc(db);
    let remote = Hlc {
        wall_ms: u64::try_from(remote_ms).unwrap_or(0),
        counter: 0,
        node: VaultDeviceId([0u8; 16]),
    };
    if let Ok((merged, _clamped)) = cur.merge_remote(&remote, wall_now_ms, node) {
        persist_local_hlc(db, &merged);
    }
}

pub fn get_setting_ts(db: &StorageDb, key: &str) -> i64 {
    db.get_setting(key)
        .ok()
        .flatten()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

pub fn set_setting_ts(db: &mut StorageDb, key: &str, ts: i64) {
    if ts > 0 {
        let _ = db.set_setting(key, &ts.to_string());
    }
}

#[derive(Debug, Clone, Default)]
pub struct MergeRemoteSummary {
    pub progress_updated: usize,
    pub metadata_updated: usize,
    /// `(local_file_id, remote_file_id, remote_cover_updated_at_ms)`
    pub covers_to_pull: Vec<(String, String, i64)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceReadingState {
    pub format: String,
    pub version: u32,
    pub device_id: String,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub favorites: Vec<String>,
    #[serde(default)]
    pub entries: Vec<ReadingProgressEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReadingProgressEntry {
    pub file_id: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub filename: Option<String>,
    pub reading_percent: f64,
    #[serde(default)]
    pub position_ref: String,
    #[serde(default)]
    pub updated_at_ms: i64,
    #[serde(default)]
    pub cfi: Option<String>,
    #[serde(default)]
    pub notes_json: Option<String>,
    #[serde(default)]
    pub filename_updated_at_ms: Option<i64>,
    #[serde(default)]
    pub folder_name: Option<String>,
    #[serde(default)]
    pub meta_json: Option<String>,
    #[serde(default)]
    pub meta_updated_at_ms: Option<i64>,
    #[serde(default)]
    pub cover_updated_at_ms: Option<i64>,
}

pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.contains("..")
}

/// Retorna o identificador persistente deste dispositivo (gerado uma única vez por instalação).
pub fn get_or_create_device_id(db: &mut StorageDb) -> String {
    if let Ok(Some(existing)) = db.get_setting(SETTING_DEVICE_ID) {
        let trimmed = existing.trim();
        if is_safe_id(trimmed) {
            return trimmed.to_string();
        }
    }
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    #[cfg(target_os = "android")]
    let id = format!("android-{}", &hex[..16]);
    #[cfg(not(target_os = "android"))]
    let id = format!("desktop-{}", &hex[..16]);
    let _ = db.set_setting(SETTING_DEVICE_ID, &id);
    id
}

/// Constrói o snapshot completo do estado de leitura local (progresso, CFI, notas e favoritos).
pub fn build_local_reading_state(db: &mut StorageDb) -> Result<DeviceReadingState, String> {
    let device_id = get_or_create_device_id(db);
    let files = db
        .list_active_files()
        .map_err(|_| "falha ao listar arquivos para estado de leitura".to_string())?;
    let folder_names: HashMap<String, String> = db
        .list_user_folders()
        .unwrap_or_default()
        .into_iter()
        .map(|f| (f.id, f.name))
        .collect();
    let favorites: Vec<String> = db
        .get_setting(SETTING_FAVORITES)
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default();

    let mut entries = Vec::new();
    for f in files {
        let cfi = db
            .get_setting(&format!("reader.cfi.{}", f.id))
            .ok()
            .flatten()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let notes_json = db
            .get_setting(&format!("reader.notes.{}", f.id))
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let meta_json = db
            .get_setting(&format!("meta.{}", f.id))
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty());
        let rename_ts = get_setting_ts(db, &format!("{SETTING_RENAME_TS_PREFIX}{}", f.id));
        let meta_ts = get_setting_ts(db, &format!("{SETTING_META_TS_PREFIX}{}", f.id));
        let cover_ts = get_setting_ts(db, &format!("{SETTING_COVER_TS_PREFIX}{}", f.id));

        let has_progress = f.reading_percent > 0.0
            || f.reading_position_ref
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || cfi.is_some()
            || notes_json.is_some();
        let has_catalog_changes = rename_ts > 0 || meta_json.is_some() || cover_ts > 0;

        if !has_progress && !has_catalog_changes {
            continue;
        }

        let updated_at_ms = if has_progress {
            f.reading_updated_at_ms
                .unwrap_or_else(|| f.local_mtime_ms.unwrap_or(1).max(1))
        } else {
            0
        };
        let folder_name = f
            .parent_folder_id
            .as_deref()
            .and_then(|fid| folder_names.get(fid).cloned());

        entries.push(ReadingProgressEntry {
            file_id: f.id,
            sha256: f.local_sha256.filter(|s| !s.trim().is_empty()),
            filename: Some(f.filename),
            reading_percent: f.reading_percent,
            position_ref: f.reading_position_ref.unwrap_or_default(),
            updated_at_ms,
            cfi,
            notes_json,
            filename_updated_at_ms: (rename_ts > 0).then_some(rename_ts),
            folder_name,
            meta_json,
            meta_updated_at_ms: (meta_ts > 0).then_some(meta_ts),
            cover_updated_at_ms: (cover_ts > 0).then_some(cover_ts),
        });
    }

    Ok(DeviceReadingState {
        format: READING_STATE_FORMAT.to_string(),
        version: READING_STATE_VERSION,
        device_id,
        updated_at_ms: now_ms(),
        favorites,
        entries,
    })
}

/// Mescla uma única entrada de progresso de leitura no banco local (LWW por `updated_at_ms`).
/// Retorna `true` se houve alteração efetiva no progresso ou CFI local.
#[allow(clippy::too_many_arguments)]
pub fn merge_book_reading_entry(
    db: &mut StorageDb,
    local_file_id: &str,
    reading_percent: f64,
    position_ref: Option<&str>,
    updated_at_ms: i64,
    cfi: Option<&str>,
    notes_json: Option<&str>,
    source_device_id: &str,
) -> bool {
    let mut changed = false;
    let pos = position_ref.unwrap_or("").trim();
    let has_progress = reading_percent > 0.0 || !pos.is_empty();
    let effective_ts = updated_at_ms.max(1);

    let progress_won = if has_progress {
        db.merge_reading_progress(
            local_file_id,
            reading_percent.clamp(0.0, 100.0),
            pos,
            effective_ts,
            source_device_id,
        )
        .unwrap_or(false)
    } else {
        false
    };

    if progress_won {
        changed = true;
        let cfi_key = format!("reader.cfi.{local_file_id}");
        if let Some(remote_cfi) = cfi.map(str::trim).filter(|s| !s.is_empty()) {
            let _ = db.set_setting(&cfi_key, remote_cfi);
        } else {
            // Se o progresso mais recente não trouxe CFI (ex.: versão antiga ou PDF),
            // limpa um CFI obsoleto para não puxar o EPUB de volta para a posição antiga.
            if db
                .get_setting(&cfi_key)
                .ok()
                .flatten()
                .is_some_and(|s| !s.trim().is_empty())
            {
                let _ = db.set_setting(&cfi_key, "");
            }
        }
    } else if let Some(remote_cfi) = cfi.map(str::trim).filter(|s| !s.is_empty()) {
        // Mesmo se o percentual empatou, preenche CFI se este dispositivo ainda não tinha um.
        let cfi_key = format!("reader.cfi.{local_file_id}");
        let has_local_cfi = db
            .get_setting(&cfi_key)
            .ok()
            .flatten()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_local_cfi && db.set_setting(&cfi_key, remote_cfi).is_ok() {
            changed = true;
        }
    }

    if let Some(remote_notes) = notes_json.filter(|s| !s.trim().is_empty()) {
        let notes_key = format!("reader.notes.{local_file_id}");
        let local_notes = db.get_setting(&notes_key).ok().flatten();
        let should_write_notes = progress_won
            || local_notes
                .as_deref()
                .is_none_or(|s| s.trim().is_empty() || s.trim() == r#"{"bookmarks":[],"note":""}"#);
        if should_write_notes
            && local_notes.as_deref() != Some(remote_notes)
            && db.set_setting(&notes_key, remote_notes).is_ok()
        {
            changed = true;
        }
    }

    changed
}

/// Mescla um ou mais snapshots `DeviceReadingState` remotos no banco local.
/// Retorna quantos livros tiveram seu progresso/CFI/notas/metadados atualizados.
pub fn merge_remote_reading_states(
    db: &mut StorageDb,
    states: &[DeviceReadingState],
) -> Result<usize, String> {
    let summary = merge_remote_reading_states_detailed(db, states)?;
    Ok(summary.progress_updated + summary.metadata_updated)
}

/// Mescla snapshots remotos (LWW) de progresso, CFI, notas, nomes sanitizados, pastas,
/// metadados online (`meta.<id>`) e indica capas mais recentes a copiar do bundle.
pub fn merge_remote_reading_states_detailed(
    db: &mut StorageDb,
    states: &[DeviceReadingState],
) -> Result<MergeRemoteSummary, String> {
    if states.is_empty() {
        return Ok(MergeRemoteSummary::default());
    }
    let active_files = db
        .list_active_files()
        .map_err(|_| "falha ao listar arquivos locais".to_string())?;
    let active_ids: HashSet<String> = active_files.iter().map(|f| f.id.clone()).collect();
    let mut current_filename: HashMap<String, String> = HashMap::new();
    let mut current_folder_id: HashMap<String, Option<String>> = HashMap::new();
    let mut sha_to_id: HashMap<String, String> = HashMap::new();
    let mut name_to_id: HashMap<String, String> = HashMap::new();
    for f in &active_files {
        current_filename.insert(f.id.clone(), f.filename.clone());
        current_folder_id.insert(f.id.clone(), f.parent_folder_id.clone());
        if let Some(sha) = f.local_sha256.as_deref().filter(|s| !s.trim().is_empty()) {
            sha_to_id
                .entry(sha.to_ascii_lowercase())
                .or_insert_with(|| f.id.clone());
        }
        let norm_name = f.filename.trim().to_ascii_lowercase();
        if !norm_name.is_empty() {
            name_to_id.entry(norm_name).or_insert_with(|| f.id.clone());
        }
    }
    let mut folder_by_name: HashMap<String, String> = db
        .list_user_folders()
        .unwrap_or_default()
        .into_iter()
        .map(|f| (f.name.trim().to_lowercase(), f.id))
        .collect();

    let mut updated_progress_books: HashSet<String> = HashSet::new();
    let mut updated_meta_books: HashSet<String> = HashSet::new();
    let mut best_cover_pull: HashMap<String, (String, i64)> = HashMap::new();
    let mut favs_to_add: HashSet<String> = HashSet::new();

    for state in states {
        if state.format != READING_STATE_FORMAT {
            continue;
        }
        let mut max_remote_ts = state.updated_at_ms;
        for entry in &state.entries {
            max_remote_ts = max_remote_ts
                .max(entry.updated_at_ms)
                .max(entry.filename_updated_at_ms.unwrap_or(0))
                .max(entry.meta_updated_at_ms.unwrap_or(0))
                .max(entry.cover_updated_at_ms.unwrap_or(0));
        }
        hlc_observe_remote_ms(db, max_remote_ts);
        for fav in &state.favorites {
            if active_ids.contains(fav) {
                favs_to_add.insert(fav.clone());
            }
        }
        for entry in &state.entries {
            let local_id = if active_ids.contains(&entry.file_id) {
                Some(entry.file_id.clone())
            } else {
                entry
                    .sha256
                    .as_deref()
                    .and_then(|sha| sha_to_id.get(&sha.to_ascii_lowercase()).cloned())
                    .or_else(|| {
                        entry
                            .filename
                            .as_deref()
                            .and_then(|n| name_to_id.get(&n.trim().to_ascii_lowercase()).cloned())
                    })
            };
            let Some(local_id) = local_id else {
                continue;
            };
            let has_reading_data = entry.reading_percent > 0.0
                || !entry.position_ref.trim().is_empty()
                || entry.cfi.as_deref().is_some_and(|s| !s.trim().is_empty())
                || entry
                    .notes_json
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
            if has_reading_data {
                let ts = if entry.updated_at_ms > 0 {
                    entry.updated_at_ms
                } else {
                    state.updated_at_ms.max(1)
                };
                if merge_book_reading_entry(
                    db,
                    &local_id,
                    entry.reading_percent,
                    Some(&entry.position_ref),
                    ts,
                    entry.cfi.as_deref(),
                    entry.notes_json.as_deref(),
                    &state.device_id,
                ) {
                    updated_progress_books.insert(local_id.clone());
                }
            }

            // Sincronização LWW de nome sanitizado e pasta.
            if let Some(remote_rename_ts) = entry.filename_updated_at_ms.filter(|&t| t > 0) {
                let rename_key = format!("{SETTING_RENAME_TS_PREFIX}{local_id}");
                let local_rename_ts = get_setting_ts(db, &rename_key);
                if remote_rename_ts > local_rename_ts {
                    let mut catalog_changed = false;
                    if let Some(remote_name) = entry
                        .filename
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
                    {
                        let cur_name = current_filename
                            .get(&local_id)
                            .map(String::as_str)
                            .unwrap_or("");
                        if remote_name != cur_name
                            && db
                                .rename_file(&local_id, remote_name, remote_rename_ts)
                                .is_ok()
                        {
                            current_filename.insert(local_id.clone(), remote_name.to_string());
                            catalog_changed = true;
                        }
                    }
                    if let Some(remote_folder) = entry
                        .folder_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.contains('/') && !s.contains('\\'))
                    {
                        let folder_key = remote_folder.to_lowercase();
                        let target_fid = if let Some(existing_fid) = folder_by_name.get(&folder_key)
                        {
                            Some(existing_fid.clone())
                        } else {
                            let mut bytes = [0u8; 8];
                            rand::rngs::OsRng.fill_bytes(&mut bytes);
                            let mut hex = String::with_capacity(16);
                            for b in bytes {
                                use std::fmt::Write;
                                let _ = write!(&mut hex, "{b:02x}");
                            }
                            let new_fid = format!("fld_{hex}");
                            db.create_user_folder(&new_fid, remote_folder, remote_rename_ts)
                                .ok()
                                .map(|created| {
                                    folder_by_name.insert(folder_key, created.id.clone());
                                    created.id
                                })
                        };
                        if let Some(fid) = target_fid {
                            let cur_fid =
                                current_folder_id.get(&local_id).and_then(|o| o.as_deref());
                            if cur_fid != Some(fid.as_str())
                                && db.move_file_to_folder(&local_id, &fid).is_ok()
                            {
                                current_folder_id.insert(local_id.clone(), Some(fid));
                                catalog_changed = true;
                            }
                        }
                    }
                    set_setting_ts(db, &rename_key, remote_rename_ts);
                    if catalog_changed {
                        updated_meta_books.insert(local_id.clone());
                    }
                }
            }

            // Sincronização LWW de metadados online (`meta.<id>`).
            if let Some(remote_meta) = entry.meta_json.as_deref().filter(|s| !s.trim().is_empty()) {
                let meta_key = format!("meta.{local_id}");
                let meta_ts_key = format!("{SETTING_META_TS_PREFIX}{local_id}");
                let local_meta = db.get_setting(&meta_key).ok().flatten();
                let has_local_meta = local_meta.as_deref().is_some_and(|s| !s.trim().is_empty());
                let local_meta_ts = get_setting_ts(db, &meta_ts_key);
                let remote_meta_ts = entry
                    .meta_updated_at_ms
                    .or(entry.filename_updated_at_ms)
                    .unwrap_or(1)
                    .max(1);
                if (!has_local_meta || remote_meta_ts > local_meta_ts)
                    && local_meta.as_deref() != Some(remote_meta)
                    && db.set_setting(&meta_key, remote_meta).is_ok()
                {
                    set_setting_ts(db, &meta_ts_key, remote_meta_ts);
                    updated_meta_books.insert(local_id.clone());
                }
            }

            // Agenda pull de capa mais recente se outro dispositivo atualizou a capa.
            if let Some(remote_cover_ts) = entry.cover_updated_at_ms.filter(|&t| t > 0) {
                let cover_ts_key = format!("{SETTING_COVER_TS_PREFIX}{local_id}");
                let local_cover_ts = get_setting_ts(db, &cover_ts_key);
                if remote_cover_ts > local_cover_ts {
                    let should_replace = best_cover_pull
                        .get(&local_id)
                        .is_none_or(|(_, prev_ts)| remote_cover_ts > *prev_ts);
                    if should_replace {
                        best_cover_pull
                            .insert(local_id.clone(), (entry.file_id.clone(), remote_cover_ts));
                    }
                }
            }
        }
    }

    if !favs_to_add.is_empty() {
        let mut merged: HashSet<String> = db
            .get_setting(SETTING_FAVORITES)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
        let before = merged.len();
        merged.extend(favs_to_add);
        if merged.len() > before {
            if let Ok(json) = serde_json::to_string(&merged.into_iter().collect::<Vec<_>>()) {
                let _ = db.set_setting(SETTING_FAVORITES, &json);
            }
        }
    }

    let covers_to_pull = best_cover_pull
        .into_iter()
        .map(|(local_id, (remote_id, ts))| (local_id, remote_id, ts))
        .collect();

    Ok(MergeRemoteSummary {
        progress_updated: updated_progress_books.len(),
        metadata_updated: updated_meta_books.len(),
        covers_to_pull,
    })
}

pub fn parse_reading_state_bytes(bytes: &[u8]) -> Option<DeviceReadingState> {
    if bytes.is_empty() || bytes.len() > MAX_READING_STATE_BYTES {
        return None;
    }
    let state: DeviceReadingState = serde_json::from_slice(bytes).ok()?;
    if state.format != READING_STATE_FORMAT {
        return None;
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage_db::library::NewLocalFile;

    fn make_db_with_book(id: &str, sha256: &str) -> StorageDb {
        let mut db = StorageDb::open_in_memory().unwrap();
        let book = NewLocalFile {
            id,
            parent_folder_id: None,
            relative_path: "livro.epub",
            filename: "livro.epub",
            extension: "epub",
            mime_type: "application/epub+zip",
            size_bytes: 1024,
            sha256,
            now_ms: 1_000,
            body_text: None,
        };
        db.insert_local_file(&book).unwrap();
        db
    }

    #[test]
    fn two_devices_lww_syncs_cfi_notes_favorites_and_never_regresses() {
        let mut pc = make_db_with_book("book-1", "aabbcc");
        let mut android = make_db_with_book("book-1", "aabbcc");

        // PC lê até 35% com CFI exato em t=2000 e salva favorito + nota.
        pc.upsert_reading_progress("book-1", 35.0, "page:7/20", 2_000)
            .unwrap();
        pc.set_setting("reader.cfi.book-1", "epubcfi(/6/14!/4/2/8/1:0)")
            .unwrap();
        pc.set_setting(
            "reader.notes.book-1",
            r#"{"bookmarks":[{"page":7,"label":"Cap. 7","createdAt":2000}],"note":"Ótimo capítulo"}"#,
        )
        .unwrap();
        pc.set_setting("ui.favorites", r#"["book-1"]"#).unwrap();

        let pc_state = build_local_reading_state(&mut pc).unwrap();
        let pc_json = serde_json::to_vec(&pc_state).unwrap();
        let pc_parsed = parse_reading_state_bytes(&pc_json).unwrap();

        // Android importa estado do PC: recebe 35%, CFI, notas e favorito.
        let updated = merge_remote_reading_states(&mut android, &[pc_parsed]).unwrap();
        assert_eq!(updated, 1);
        assert_eq!(
            android.get_reading_progress("book-1").unwrap(),
            Some(("page:7/20".to_string(), 35.0, 2_000))
        );
        assert_eq!(
            android.get_setting("reader.cfi.book-1").unwrap().as_deref(),
            Some("epubcfi(/6/14!/4/2/8/1:0)")
        );
        assert!(
            android
                .get_setting("ui.favorites")
                .unwrap()
                .unwrap_or_default()
                .contains("book-1")
        );

        // Android continua lendo até 72% em t=5000 com novo CFI.
        android
            .upsert_reading_progress("book-1", 72.0, "page:15/20", 5_000)
            .unwrap();
        android
            .set_setting("reader.cfi.book-1", "epubcfi(/6/30!/4/2/12/1:0)")
            .unwrap();

        // PC sincroniza o estado do Android: PC avança para 72% + novo CFI.
        let android_state = build_local_reading_state(&mut android).unwrap();
        let pc_updated = merge_remote_reading_states(&mut pc, &[android_state]).unwrap();
        assert_eq!(pc_updated, 1);
        assert_eq!(
            pc.get_reading_progress("book-1").unwrap(),
            Some(("page:15/20".to_string(), 72.0, 5_000))
        );
        assert_eq!(
            pc.get_setting("reader.cfi.book-1").unwrap().as_deref(),
            Some("epubcfi(/6/30!/4/2/12/1:0)")
        );

        // Reimportar o estado antigo do PC (t=2000) NÃO regride o Android (t=5000).
        let stale_pc = parse_reading_state_bytes(&pc_json).unwrap();
        let regressed = merge_remote_reading_states(&mut android, &[stale_pc]).unwrap();
        assert_eq!(regressed, 0);
        assert_eq!(
            android.get_reading_progress("book-1").unwrap(),
            Some(("page:15/20".to_string(), 72.0, 5_000))
        );
    }

    #[test]
    fn sha256_fallback_syncs_same_book_with_different_ids() {
        let mut pc = make_db_with_book("pc-uuid-1", "deadbeef1234");
        let mut android = make_db_with_book("android-uuid-9", "deadbeef1234");

        pc.upsert_reading_progress("pc-uuid-1", 60.0, "page:12/20", 3_000)
            .unwrap();
        pc.set_setting("reader.cfi.pc-uuid-1", "epubcfi(/6/24!/4/2/4/1:0)")
            .unwrap();

        let pc_state = build_local_reading_state(&mut pc).unwrap();
        let updated = merge_remote_reading_states(&mut android, &[pc_state]).unwrap();
        assert_eq!(updated, 1);
        assert_eq!(
            android.get_reading_progress("android-uuid-9").unwrap(),
            Some(("page:12/20".to_string(), 60.0, 3_000))
        );
        assert_eq!(
            android
                .get_setting("reader.cfi.android-uuid-9")
                .unwrap()
                .as_deref(),
            Some("epubcfi(/6/24!/4/2/4/1:0)")
        );
    }

    #[test]
    fn sanitized_names_metadata_and_covers_sync_bidirectionally_lww() {
        let mut pc = make_db_with_book("book-1", "cafebabe");
        let mut android = make_db_with_book("book-1", "cafebabe");

        // Android sanitiza o nome, salva metadados e atualiza a capa em t=4000 (mesmo com 0% lido).
        android
            .rename_file("book-1", "Dom Casmurro - Machado de Assis.epub", 4_000)
            .unwrap();
        set_setting_ts(
            &mut android,
            &format!("{SETTING_RENAME_TS_PREFIX}book-1"),
            4_000,
        );
        android
            .set_setting(
                "meta.book-1",
                r#"{"title":"Dom Casmurro","author":"Machado de Assis"}"#,
            )
            .unwrap();
        set_setting_ts(
            &mut android,
            &format!("{SETTING_META_TS_PREFIX}book-1"),
            4_000,
        );
        set_setting_ts(
            &mut android,
            &format!("{SETTING_COVER_TS_PREFIX}book-1"),
            4_000,
        );

        let android_state = build_local_reading_state(&mut android).unwrap();
        assert_eq!(android_state.entries.len(), 1);

        // PC importa estado do Android: recebe nome sanitizado, meta e agenda pull da capa.
        let summary =
            merge_remote_reading_states_detailed(&mut pc, std::slice::from_ref(&android_state))
                .unwrap();
        assert_eq!(summary.metadata_updated, 1);
        assert_eq!(
            summary.covers_to_pull,
            vec![("book-1".to_string(), "book-1".to_string(), 4_000)]
        );
        let pc_files = pc.list_active_files().unwrap();
        assert_eq!(pc_files[0].filename, "Dom Casmurro - Machado de Assis.epub");
        assert_eq!(
            pc.get_setting("meta.book-1").unwrap().as_deref(),
            Some(r#"{"title":"Dom Casmurro","author":"Machado de Assis"}"#)
        );

        // Um estado antigo do PC (t=2000) NÃO sobrescreve o nome sanitizado no Android (t=4000).
        let stale_pc = DeviceReadingState {
            format: READING_STATE_FORMAT.to_string(),
            version: READING_STATE_VERSION,
            device_id: "desktop-old".to_string(),
            updated_at_ms: 2_000,
            favorites: vec![],
            entries: vec![ReadingProgressEntry {
                file_id: "book-1".to_string(),
                sha256: Some("cafebabe".to_string()),
                filename: Some("livro_baguncado_v2.epub".to_string()),
                reading_percent: 0.0,
                position_ref: String::new(),
                updated_at_ms: 0,
                cfi: None,
                notes_json: None,
                filename_updated_at_ms: Some(2_000),
                folder_name: None,
                meta_json: Some(r#"{"title":"Antigo"}"#.to_string()),
                meta_updated_at_ms: Some(2_000),
                cover_updated_at_ms: Some(2_000),
            }],
        };
        let stale_summary =
            merge_remote_reading_states_detailed(&mut android, &[stale_pc]).unwrap();
        assert_eq!(stale_summary.metadata_updated, 0);
        assert!(stale_summary.covers_to_pull.is_empty());
        assert_eq!(
            android.list_active_files().unwrap()[0].filename,
            "Dom Casmurro - Machado de Assis.epub"
        );
    }

    #[test]
    fn hlc_prevents_clock_skew_from_losing_local_updates() {
        let mut slow_device = StorageDb::open_in_memory().unwrap();
        // Relógio remoto 10 minutos adiantado em relação ao relógio local (1_000_000 ms).
        let local_wall = 1_000_000u64;
        let remote_future = 1_600_000i64;
        hlc_observe_remote_ms_at(&mut slow_device, remote_future, local_wall);

        // Próxima gravação local mesmo com relógio atrasado produz timestamp > remote_future.
        let ts1 = hlc_tick_ms_at(&mut slow_device, local_wall);
        let ts2 = hlc_tick_ms_at(&mut slow_device, local_wall);
        assert!(ts1 > remote_future, "esperado {ts1} > {remote_future}");
        assert!(ts2 > ts1, "esperado monotonicidade estrita: {ts2} > {ts1}");
    }
}
