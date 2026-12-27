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

#[derive(Deserialize)]
struct LoadResp {
    value: Option<String>,
}

#[derive(Deserialize)]
struct OkResp {
    ok: bool,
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
