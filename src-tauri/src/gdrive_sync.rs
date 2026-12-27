//! Integração Google Drive BYOC (`drive.file`) no `src-tauri`:
//! - OAuth 2.0 PKCE via `LoopbackOAuthServer` (`127.0.0.1:0`) + `xdg-open`
//! - Transporte HTTP `ReqwestTransport` (`rustls-tls`, sem follow-redirects)
//! - Tokens persistidos exclusivamente no **KWallet** (via `crate::kwallet`, nunca em texto claro)

use std::process::{Command, Stdio};
use std::time::Duration;

use gdrive_provider::{
    GDriveClient, LoopbackOAuthServer, OAuthConfig, PkceChallenge, ReqwestTransport, TokenSet,
    build_authorization_url, exchange_code, refresh_access_token,
};
use serde::{Deserialize, Serialize};
use tauri::State;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::{AppState, kwallet, now_ms};

const SETTING_CLIENT_ID: &str = "gdrive.client_id";
const SETTING_ROOT_FOLDER_ID: &str = "gdrive.root_folder_id";
const OAUTH_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct StoredOAuthPayload {
    client_id: String,
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GDriveStatusDto {
    pub connected: bool,
    pub keyring_backend: String,
    pub client_id: String,
    pub root_folder_id: Option<String>,
}

fn open_browser_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://accounts.google.com/") {
        return Err("URL de autorização inválida".to_string());
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "falha ao abrir navegador (xdg-open)".to_string())?;
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = url;
        Err("abertura automática de navegador implementada apenas no Linux".to_string())
    }
}

fn load_valid_access_token(
    transport: &mut ReqwestTransport,
    client_secret: Option<Zeroizing<String>>,
) -> Result<Zeroizing<String>, String> {
    let raw = kwallet::load_secret()?
        .ok_or_else(|| "Google Drive não conectado (nenhum token no KWallet)".to_string())?;
    let stored: StoredOAuthPayload =
        serde_json::from_str(&raw).map_err(|_| "token armazenado inválido".to_string())?;
    let now = u64::try_from(now_ms()).unwrap_or(0);
    let current = TokenSet::new(
        stored.access_token.clone(),
        stored.refresh_token.clone(),
        stored.expires_at_ms,
    );
    if !current.is_expired(now, 60_000) {
        return Ok(Zeroizing::new(current.access_token().to_string()));
    }
    let refresh = current
        .refresh_token()
        .ok_or_else(|| "sessão expirada sem refresh_token; reconecte o Google Drive".to_string())?;
    let mut cfg = OAuthConfig::new(&stored.client_id, "http://127.0.0.1:0/callback");
    cfg.client_secret = client_secret;
    let refreshed = refresh_access_token(transport, &cfg, refresh, now)
        .map_err(|e| format!("falha ao renovar token OAuth: {e}"))?;
    let updated = StoredOAuthPayload {
        client_id: stored.client_id.clone(),
        access_token: refreshed.access_token().to_string(),
        refresh_token: refreshed.refresh_token().map(ToString::to_string),
        expires_at_ms: refreshed.expires_at_ms(),
    };
    let json = Zeroizing::new(
        serde_json::to_string(&updated).map_err(|_| "falha ao serializar token renovado")?,
    );
    kwallet::store_secret(&json)?;
    Ok(Zeroizing::new(refreshed.access_token().to_string()))
}

#[tauri::command]
pub fn gdrive_status(state: State<'_, AppState>) -> Result<GDriveStatusDto, String> {
    let (backend, _) = kwallet::detect_backend();
    let connected = kwallet::load_secret().unwrap_or(None).is_some();
    let (client_id, root_folder_id) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let cid = db.get_setting(SETTING_CLIENT_ID).ok().flatten().unwrap_or_default();
        let root = db.get_setting(SETTING_ROOT_FOLDER_ID).ok().flatten();
        (cid, root)
    };
    Ok(GDriveStatusDto {
        connected,
        keyring_backend: backend.as_label().to_string(),
        client_id,
        root_folder_id,
    })
}

#[tauri::command]
pub async fn gdrive_connect(
    state: State<'_, AppState>,
    client_id: String,
    client_secret: Option<String>,
) -> Result<GDriveStatusDto, String> {
    let clean_id = client_id.trim().to_string();
    if clean_id.is_empty() {
        return Err("informe o OAuth Client ID do Google Cloud".to_string());
    }
    let secret = client_secret
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(Zeroizing::new);

    let (backend, _) = kwallet::detect_backend();
    let secret_for_task = secret.clone();
    let cid_for_task = clean_id.clone();

    let stored_json = tauri::async_runtime::spawn_blocking(move || -> Result<Zeroizing<String>, String> {
        let server = LoopbackOAuthServer::bind().map_err(|e| e.to_string())?;
        let mut cfg = OAuthConfig::new(&cid_for_task, server.redirect_uri());
        cfg.client_secret = secret_for_task;
        let pkce = PkceChallenge::generate().map_err(|e| e.to_string())?;
        let auth_url = build_authorization_url(&cfg, &pkce).map_err(|e| e.to_string())?;
        open_browser_url(&auth_url)?;

        let code = server
            .wait_for_code(&cfg, pkce.state(), OAUTH_TIMEOUT)
            .map_err(|e| e.to_string())?;
        let mut transport = ReqwestTransport::default_drive().map_err(|e| e.to_string())?;
        let now = u64::try_from(now_ms()).unwrap_or(0);
        let tokens = exchange_code(&mut transport, &cfg, &pkce, &code, now)
            .map_err(|e| format!("falha ao trocar código OAuth: {e}"))?;

        let payload = StoredOAuthPayload {
            client_id: cid_for_task,
            access_token: tokens.access_token().to_string(),
            refresh_token: tokens.refresh_token().map(ToString::to_string),
            expires_at_ms: tokens.expires_at_ms(),
        };
        let json = serde_json::to_string(&payload).map_err(|_| "falha ao serializar token OAuth")?;
        Ok(Zeroizing::new(json))
    })
    .await
    .map_err(|_| "falha na tarefa OAuth".to_string())??;

    kwallet::store_secret(&stored_json)?;

    {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let _ = db.set_setting(SETTING_CLIENT_ID, &clean_id);
    }

    Ok(GDriveStatusDto {
        connected: true,
        keyring_backend: backend.as_label().to_string(),
        client_id: clean_id,
        root_folder_id: None,
    })
}

#[tauri::command]
pub fn gdrive_disconnect() -> Result<(), String> {
    kwallet::delete_secret()
}

#[tauri::command]
pub async fn gdrive_ensure_layout(state: State<'_, AppState>) -> Result<String, String> {
    let root_id = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let mut transport = ReqwestTransport::default_drive().map_err(|e| e.to_string())?;
        let access_token = load_valid_access_token(&mut transport, None)?;
        let mut client = GDriveClient::new(transport, access_token.as_str().to_string());
        let layout = client
            .ensure_root_layout()
            .map_err(|e| format!("falha ao criar árvore Cerne no Drive: {e}"))?;
        Ok(layout.root_id)
    })
    .await
    .map_err(|_| "falha na tarefa de layout do Drive".to_string())??;

    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    let _ = db.set_setting(SETTING_ROOT_FOLDER_ID, &root_id);
    Ok(root_id)
}
