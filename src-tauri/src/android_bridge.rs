//! Ponte nativa segura (zero `unsafe`) entre Rust e `CerneAndroidPlugin.kt` no Android.
//! Permite que `kwallet.rs`, `gdrive_sync.rs` e `cloud_providers.rs` usem o
//! **Android Keystore (AES-256-GCM)** e abram o navegador do sistema para OAuth.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use tauri::Wry;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use zeroize::Zeroizing;

static PLUGIN_HANDLE: OnceLock<PluginHandle<Wry>> = OnceLock::new();

#[derive(Serialize)]
struct KeyArg<'a> {
    key: &'a str,
}

#[derive(Serialize)]
struct SaveArg<'a> {
    key: &'a str,
    value: &'a str,
}

#[derive(Serialize)]
struct OpenUrlArg<'a> {
    url: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WriteTreeFileArg<'a> {
    rel_path: &'a str,
    content: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CopyToTreeArg<'a> {
    src_path: &'a str,
    rel_path: &'a str,
    mime_type: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenExternalFileArg<'a> {
    file_path: &'a str,
    mime_type: &'a str,
    page: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PdfPageCountArg<'a> {
    file_path: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RenderPdfPageArg<'a> {
    file_path: &'a str,
    page: i32,
    dpi: i32,
}

#[derive(Deserialize)]
struct PdfCountResp {
    count: u32,
}

#[derive(Deserialize)]
struct PdfRenderResp {
    path: Option<String>,
}

#[derive(Deserialize)]
struct LoadResp {
    value: Option<String>,
}

#[derive(Deserialize)]
struct OkResp {
    ok: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PickDirResp {
    path: Option<String>,
    display_path: Option<String>,
}

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("cerne-android")
        .setup(|_app, api| {
            let handle = api.register_android_plugin("org.cerne.library", "CerneAndroidPlugin")?;
            let _ = PLUGIN_HANDLE.set(handle);
            Ok(())
        })
        .build()
}

pub fn is_ready() -> bool {
    PLUGIN_HANDLE.get().is_some()
}

pub fn store_secret(key: &str, value: &str) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android Keystore não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin("storeSecret", SaveArg { key, value })
        .map_err(|e| format!("Android Keystore recusou gravação: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("Android Keystore recusou gravação".to_string())
    }
}

pub fn load_secret(key: &str) -> Result<Option<Zeroizing<String>>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android Keystore não inicializado".to_string())?;
    let resp: LoadResp = handle
        .run_mobile_plugin("loadSecret", KeyArg { key })
        .map_err(|e| format!("Android Keystore falhou na leitura: {e}"))?;
    Ok(resp.value.filter(|s| !s.is_empty()).map(Zeroizing::new))
}

pub fn delete_secret(key: &str) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android Keystore não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin("deleteSecret", KeyArg { key })
        .map_err(|e| format!("Android Keystore falhou ao limpar: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("Android Keystore falhou ao limpar".to_string())
    }
}

pub fn open_oauth_url(url: &str) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin("openOAuthUrl", OpenUrlArg { url })
        .map_err(|e| format!("falha ao abrir navegador Android: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("não foi possível abrir o navegador Android".to_string())
    }
}

pub fn pick_directory() -> Result<Option<(String, Option<String>)>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: PickDirResp = handle
        .run_mobile_plugin("pickDirectory", serde_json::json!({}))
        .map_err(|e| format!("falha ao abrir seletor de pastas Android: {e}"))?;
    Ok(resp
        .path
        .filter(|s| !s.trim().is_empty())
        .map(|p| (p, resp.display_path.filter(|d| !d.trim().is_empty()))))
}

pub fn refresh_picked_tree() -> Result<Option<(String, Option<String>)>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: PickDirResp = handle
        .run_mobile_plugin("refreshPickedTree", serde_json::json!({}))
        .map_err(|e| format!("falha ao atualizar pasta Syncthing Android: {e}"))?;
    Ok(resp
        .path
        .filter(|s| !s.trim().is_empty())
        .map(|p| (p, resp.display_path.filter(|d| !d.trim().is_empty()))))
}

pub fn refresh_picked_progress() -> Result<Option<(String, Option<String>)>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: PickDirResp = handle
        .run_mobile_plugin("refreshPickedProgress", serde_json::json!({}))
        .map_err(|e| format!("falha ao atualizar progresso Syncthing Android: {e}"))?;
    Ok(resp
        .path
        .filter(|s| !s.trim().is_empty())
        .map(|p| (p, resp.display_path.filter(|d| !d.trim().is_empty()))))
}

pub fn write_file_to_picked_tree(rel_path: &str, content: &str) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin(
            "writeFileToPickedTree",
            WriteTreeFileArg { rel_path, content },
        )
        .map_err(|e| format!("falha ao gravar arquivo na pasta Syncthing Android: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("falha ao gravar arquivo na pasta Syncthing Android".to_string())
    }
}

pub fn copy_file_to_picked_tree(
    src_path: &str,
    rel_path: &str,
    mime_type: &str,
) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin(
            "copyFileToPickedTree",
            CopyToTreeArg {
                src_path,
                rel_path,
                mime_type,
            },
        )
        .map_err(|e| format!("falha ao copiar arquivo para Syncthing Android: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("falha ao copiar arquivo para Syncthing Android".to_string())
    }
}

pub fn open_external_file(file_path: &str, mime_type: &str, page: u32) -> Result<(), String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: OkResp = handle
        .run_mobile_plugin(
            "openExternalFile",
            OpenExternalFileArg {
                file_path,
                mime_type,
                page: page.min(i32::MAX as u32) as i32,
            },
        )
        .map_err(|e| format!("falha ao abrir visualizador externo no Android: {e}"))?;
    if resp.ok {
        Ok(())
    } else {
        Err("não foi possível abrir o arquivo em outro aplicativo".to_string())
    }
}

pub fn pdf_page_count(file_path: &str) -> Result<Option<u32>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: PdfCountResp = handle
        .run_mobile_plugin("pdfPageCount", PdfPageCountArg { file_path })
        .map_err(|e| format!("falha ao contar páginas no Android: {e}"))?;
    Ok((resp.count > 0).then_some(resp.count))
}

pub fn render_pdf_page(file_path: &str, page: u32, dpi: u32) -> Result<Vec<u8>, String> {
    let handle = PLUGIN_HANDLE
        .get()
        .ok_or_else(|| "plugin Android não inicializado".to_string())?;
    let resp: PdfRenderResp = handle
        .run_mobile_plugin(
            "renderPdfPage",
            RenderPdfPageArg {
                file_path,
                page: page.max(1).min(i32::MAX as u32) as i32,
                dpi: dpi.clamp(72, 160) as i32,
            },
        )
        .map_err(|e| format!("falha ao renderizar PDF no Android: {e}"))?;
    let path = resp
        .path
        .ok_or_else(|| "caminho da página renderizada vazio".to_string())?;
    let bytes =
        std::fs::read(&path).map_err(|_| "falha ao ler imagem renderizada do PDF".to_string())?;
    let _ = std::fs::remove_file(&path);
    Ok(bytes)
}
