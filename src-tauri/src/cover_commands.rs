//! Comandos e protocolo binário nativo (`cerne-cover://`) para capas de livros.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use base64::Engine as _;
use core_domain::validate_entity_id;
use tauri::{Manager, State};

use crate::{AppState, open_readonly_safe, reading_sync, write_private_file_atomic};

pub const MAX_COVER_DATA_URL_BYTES: usize = 6 * 1024 * 1024; // 6 MiB base64 (~4.5 MiB imagem)

pub fn safe_cover_file_path(data_dir: &Path, file_id: &str) -> Result<PathBuf, String> {
    validate_entity_id(file_id).map_err(|_| "identificador de arquivo inválido".to_string())?;
    let covers_dir = data_dir.join("covers");
    let candidate = covers_dir.join(format!("{file_id}.cover"));
    if candidate.parent() != Some(covers_dir.as_path()) {
        return Err("caminho de capa fora do diretório de dados".to_string());
    }
    Ok(candidate)
}

pub fn is_valid_cover_data_url(url: &str) -> bool {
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

pub fn read_cover_data_url(data_dir: &Path, file_id: &str) -> Option<String> {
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

pub fn read_cover_binary(data_dir: &Path, file_id: &str) -> Option<(&'static str, Vec<u8>)> {
    let data_url = read_cover_data_url(data_dir, file_id)?;
    let (mime, b64) = if let Some(b) = data_url.strip_prefix("data:image/webp;base64,") {
        ("image/webp", b)
    } else if let Some(b) = data_url.strip_prefix("data:image/jpeg;base64,") {
        ("image/jpeg", b)
    } else {
        let b = data_url.strip_prefix("data:image/png;base64,")?;
        ("image/png", b)
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some((mime, bytes))
}

pub fn list_cover_versions(data_dir: &Path) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    let covers_dir = data_dir.join("covers");
    let Ok(entries) = fs::read_dir(&covers_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if let Some(id) = name_str.strip_suffix(".cover")
            && !id.is_empty()
        {
            let mtime_ms = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
                .unwrap_or(1)
                .max(1);
            map.insert(id.to_string(), mtime_ms);
        }
    }
    map
}

pub fn handle_cover_protocol_request(
    ctx: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let raw_id = request.uri().path().trim_matches('/').to_string();
    let Some(state) = ctx.app_handle().try_state::<AppState>() else {
        let resp = tauri::http::Response::builder()
            .status(503)
            .body(Vec::new())
            .unwrap_or_default();
        responder.respond(resp);
        return;
    };
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resp = if validate_entity_id(&raw_id).is_ok()
            && let Some((mime, bytes)) = read_cover_binary(&data_dir, &raw_id)
        {
            tauri::http::Response::builder()
                .status(200)
                .header("Content-Type", mime)
                .header("Cache-Control", "public, max-age=31536000, immutable")
                .body(bytes)
                .unwrap_or_default()
        } else {
            tauri::http::Response::builder()
                .status(404)
                .body(Vec::new())
                .unwrap_or_default()
        };
        responder.respond(resp);
    });
}

#[tauri::command]
pub async fn get_cover(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Option<String>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || Ok(read_cover_data_url(&data_dir, &file_id)))
        .await
        .map_err(|_| "falha ao ler capa local".to_string())?
}

#[tauri::command]
pub async fn save_cover(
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
    let write_res = tauri::async_runtime::spawn_blocking(move || {
        write_private_file_atomic(&cover_path, cover_data_url.as_bytes())
    })
    .await
    .map_err(|_| "falha na tarefa de gravação de capa".to_string())?;
    write_res?;
    if let Ok(mut db) = state.db.lock() {
        let ts = reading_sync::hlc_tick_ms(&mut db);
        reading_sync::set_setting_ts(
            &mut db,
            &format!("{}{}", reading_sync::SETTING_COVER_TS_PREFIX, file_id),
            ts,
        );
    }
    Ok(())
}
