//! Sincronização bidirecional LWW (*last-write-wins*) de progresso de leitura,
//! posição exata EPUB (`reader.cfi.<id>`), marcadores/notas (`reader.notes.<id>`) e favoritos.
//!
//! Usado por todos os provedores de sincronização (Syncthing, Google Drive, WebDAV e S3)
//! para garantir que o ponto onde o usuário parou nos livros seja compartilhado entre
//! dispositivos (PC Linux, Android, etc.) sem sobrescrever progresso mais recente e sem
//! depender apenas do ID interno (usa `sha256` como fallback se o livro foi importado
//! separadamente em dois dispositivos).

use std::collections::{HashMap, HashSet};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use storage_db::StorageDb;

use crate::now_ms;

pub const READING_STATE_FORMAT: &str = "cerne-reading-state";
pub const READING_STATE_VERSION: u32 = 1;
const SETTING_DEVICE_ID: &str = "sync.device_id";
const SETTING_FAVORITES: &str = "ui.favorites";
pub const MAX_READING_STATE_BYTES: usize = 8 * 1024 * 1024;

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

        let has_progress = f.reading_percent > 0.0
            || f.reading_position_ref
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || cfi.is_some()
            || notes_json.is_some();

        if !has_progress {
            continue;
        }

        let updated_at_ms = f
            .reading_updated_at_ms
            .unwrap_or_else(|| f.local_mtime_ms.unwrap_or(1).max(1));

        entries.push(ReadingProgressEntry {
            file_id: f.id,
            sha256: f.local_sha256.filter(|s| !s.trim().is_empty()),
            filename: Some(f.filename),
            reading_percent: f.reading_percent,
            position_ref: f.reading_position_ref.unwrap_or_default(),
            updated_at_ms,
            cfi,
            notes_json,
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
        if should_write_notes && local_notes.as_deref() != Some(remote_notes) {
            if db.set_setting(&notes_key, remote_notes).is_ok() {
                changed = true;
            }
        }
    }

    changed
}

/// Mescla um ou mais snapshots `DeviceReadingState` remotos no banco local.
/// Retorna quantos livros tiveram seu progresso/CFI/notas atualizados.
pub fn merge_remote_reading_states(
    db: &mut StorageDb,
    states: &[DeviceReadingState],
) -> Result<usize, String> {
    if states.is_empty() {
        return Ok(0);
    }
    let active_files = db
        .list_active_files()
        .map_err(|_| "falha ao listar arquivos locais".to_string())?;
    let active_ids: HashSet<String> = active_files.iter().map(|f| f.id.clone()).collect();
    let mut sha_to_id: HashMap<String, String> = HashMap::new();
    let mut name_to_id: HashMap<String, String> = HashMap::new();
    for f in &active_files {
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

    let mut updated_books: HashSet<String> = HashSet::new();
    let mut favs_to_add: HashSet<String> = HashSet::new();

    for state in states {
        if state.format != READING_STATE_FORMAT {
            continue;
        }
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
                updated_books.insert(local_id);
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

    Ok(updated_books.len())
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
}
