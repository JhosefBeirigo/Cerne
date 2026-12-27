//! Integração Google Drive BYOC (`drive.file`) no `src-tauri`:
//! - OAuth 2.0 PKCE via `LoopbackOAuthServer` (`127.0.0.1:0`) + `xdg-open`
//! - Transporte HTTP `ReqwestTransport` (`rustls-tls`, sem follow-redirects)
//! - Tokens (+ `client_secret` Desktop) persistidos exclusivamente no **KWallet** (nunca em texto claro)
//! - Todos os comandos rodam em `spawn_blocking` com guarda `gdrive_epoch` contra corridas.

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
const SETTING_START_PAGE_TOKEN: &str = "gdrive.start_page_token";
const SETTING_LAST_SYNC_MS: &str = "gdrive.last_sync_ms";
const REFRESH_DUMMY_REDIRECT: &str = "http://127.0.0.1:0/callback";
const OAUTH_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct StoredOAuthPayload {
    client_id: String,
    #[serde(default)]
    client_secret: Option<String>,
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GDriveStatusDto {
    pub connected: bool,
    pub keyring_available: bool,
    pub keyring_backend: String,
    pub client_id: String,
    pub root_folder_id: Option<String>,
}

fn open_browser_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://accounts.google.com/o/oauth2/") {
        return Err("URL de autorização inválida".to_string());
    }
    #[cfg(target_os = "linux")]
    {
        let mut child = Command::new("xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "falha ao abrir navegador (xdg-open)".to_string())?;
        // Colhe o processo filho em background para evitar zumbi.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = url;
        Err("abertura automática de navegador implementada apenas no Linux".to_string())
    }
}

async fn load_valid_access_token_async(
    expected_epoch: u64,
    state: &AppState,
) -> Result<Zeroizing<String>, String> {
    let (token, updated_json) = tauri::async_runtime::spawn_blocking(move || {
        let raw = kwallet::load_secret()?.ok_or_else(|| {
            "Google Drive não conectado (nenhum token no keyring)".to_string()
        })?;
        let stored: StoredOAuthPayload =
            serde_json::from_str(&raw).map_err(|_| "token armazenado inválido".to_string())?;
        let now = u64::try_from(now_ms()).unwrap_or(0);
        let current = TokenSet::new(
            stored.access_token.clone(),
            stored.refresh_token.clone(),
            stored.expires_at_ms,
        );
        if !current.is_expired(now, 60_000) {
            return Ok::<_, String>((Zeroizing::new(current.access_token().to_string()), None));
        }
        let refresh = current.refresh_token().ok_or_else(|| {
            "sessão expirada sem refresh_token; reconecte o Google Drive".to_string()
        })?;
        let mut cfg = OAuthConfig::new(&stored.client_id, REFRESH_DUMMY_REDIRECT);
        cfg.client_secret = stored.client_secret.clone().map(Zeroizing::new);
        let mut oauth_transport = ReqwestTransport::default_oauth().map_err(|e| e.to_string())?;
        let refreshed = refresh_access_token(&mut oauth_transport, &cfg, refresh, now)
            .map_err(|e| format!("falha ao renovar token OAuth: {e}"))?;

        let updated = StoredOAuthPayload {
            client_id: stored.client_id.clone(),
            client_secret: stored.client_secret.clone(),
            access_token: refreshed.access_token().to_string(),
            refresh_token: refreshed.refresh_token().map(ToString::to_string),
            expires_at_ms: refreshed.expires_at_ms(),
        };
        let json = Zeroizing::new(
            serde_json::to_string(&updated).map_err(|_| "falha ao serializar token renovado")?,
        );
        Ok((Zeroizing::new(refreshed.access_token().to_string()), Some(json)))
    })
    .await
    .map_err(|_| "falha na tarefa de token OAuth".to_string())??;

    if let Some(json) = updated_json {
        let cur_epoch = *state
            .gdrive_epoch
            .lock()
            .map_err(|_| "erro de lock no sync".to_string())?;
        if cur_epoch != expected_epoch {
            return Err("operação cancelada porque a conta foi desconectada".to_string());
        }
        tauri::async_runtime::spawn_blocking(move || kwallet::store_secret(&json))
            .await
            .map_err(|_| "falha ao salvar token renovado".to_string())??;
    }
    Ok(token)
}

#[tauri::command]
pub async fn gdrive_status(state: State<'_, AppState>) -> Result<GDriveStatusDto, String> {
    let (backend, connected) = tauri::async_runtime::spawn_blocking(|| {
        let (backend, _) = kwallet::detect_backend();
        let connected = kwallet::load_secret()
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<StoredOAuthPayload>(&raw).ok())
            .is_some();
        (backend, connected)
    })
    .await
    .map_err(|_| "falha ao consultar status do keyring".to_string())?;

    let (client_id, root_folder_id) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let cid = db.get_setting(SETTING_CLIENT_ID).ok().flatten().unwrap_or_default();
        let root = db
            .get_setting(SETTING_ROOT_FOLDER_ID)
            .ok()
            .flatten()
            .filter(|s| !s.is_empty());
        (cid, root)
    };
    Ok(GDriveStatusDto {
        connected,
        keyring_available: backend.is_available(),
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
        .map(Zeroizing::new)
        .filter(|s| !s.trim().is_empty())
        .map(|s| Zeroizing::new(s.trim().to_string()));

    // Fail-fast: não abre navegador nem emite refresh_token antes de confirmar keyring disponível.
    let (backend, _) = kwallet::detect_backend();
    if !backend.is_available() {
        return Err(
            "nenhum keyring disponível (instale `kwallet` no Arch Linux antes de conectar)".to_string(),
        );
    }

    let expected_epoch = {
        let mut g = state
            .gdrive_epoch
            .lock()
            .map_err(|_| "erro de lock no sync".to_string())?;
        *g = g.wrapping_add(1);
        *g
    };

    let secret_for_task = secret.clone();
    let cid_for_task = clean_id.clone();

    let json_secret = tauri::async_runtime::spawn_blocking(
        move || -> Result<Zeroizing<String>, String> {
            let server = LoopbackOAuthServer::bind().map_err(|e| e.to_string())?;
            let mut cfg = OAuthConfig::new(&cid_for_task, server.redirect_uri());
            cfg.client_secret = secret_for_task.clone();
            let pkce = PkceChallenge::generate().map_err(|e| e.to_string())?;
            let auth_url = build_authorization_url(&cfg, &pkce).map_err(|e| e.to_string())?;
            open_browser_url(&auth_url)?;

            let code = server
                .wait_for_code(&cfg, pkce.state(), OAUTH_TIMEOUT)
                .map_err(|e| e.to_string())?;
            let mut oauth_transport = ReqwestTransport::default_oauth().map_err(|e| e.to_string())?;
            let now = u64::try_from(now_ms()).unwrap_or(0);
            let tokens = exchange_code(&mut oauth_transport, &cfg, &pkce, &code, now)
                .map_err(|e| format!("falha ao trocar código OAuth: {e}"))?;

            let payload = StoredOAuthPayload {
                client_id: cid_for_task,
                client_secret: secret_for_task.map(|s| s.as_str().to_string()),
                access_token: tokens.access_token().to_string(),
                refresh_token: tokens.refresh_token().map(ToString::to_string),
                expires_at_ms: tokens.expires_at_ms(),
            };
            let json = serde_json::to_string(&payload)
                .map_err(|_| "falha ao serializar token OAuth")?;
            Ok(Zeroizing::new(json))
        },
    )
    .await
    .map_err(|_| "falha na tarefa OAuth".to_string())??;

    let cur_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;
    if cur_epoch != expected_epoch {
        return Err("conexão cancelada por outra operação OAuth".to_string());
    }

    let used_backend = tauri::async_runtime::spawn_blocking(move || kwallet::store_secret(&json_secret))
        .await
        .map_err(|_| "falha na tarefa de keyring".to_string())??;

    {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.set_setting(SETTING_CLIENT_ID, &clean_id)
            .map_err(|_| "falha ao salvar client_id".to_string())?;
        db.set_setting(SETTING_ROOT_FOLDER_ID, "")
            .map_err(|_| "falha ao limpar root_folder_id anterior".to_string())?;
        let _ = db.set_setting(SETTING_START_PAGE_TOKEN, "");
        let _ = db.set_setting(SETTING_LAST_SYNC_MS, "");
        let _ = db.clear_sync_state();
    }

    Ok(GDriveStatusDto {
        connected: true,
        keyring_available: used_backend.is_available(),
        keyring_backend: used_backend.as_label().to_string(),
        client_id: clean_id,
        root_folder_id: None,
    })
}

#[tauri::command]
pub async fn gdrive_disconnect(state: State<'_, AppState>) -> Result<(), String> {
    {
        let mut g = state
            .gdrive_epoch
            .lock()
            .map_err(|_| "erro de lock no sync".to_string())?;
        *g = g.wrapping_add(1);
    }
    tauri::async_runtime::spawn_blocking(kwallet::delete_secret)
        .await
        .map_err(|_| "falha na tarefa de desconexão".to_string())??;
    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.set_setting(SETTING_ROOT_FOLDER_ID, "")
        .map_err(|_| "falha ao limpar estado do Drive".to_string())?;
    let _ = db.set_setting(SETTING_START_PAGE_TOKEN, "");
    let _ = db.set_setting(SETTING_LAST_SYNC_MS, "");
    db.clear_sync_state()
        .map_err(|_| "falha ao limpar cursores e fila de sincronização".to_string())?;
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReportDto {
    pub pulled_changes: usize,
    pub pending_outbox: usize,
    pub last_sync_ms: i64,
    pub cursor_reset: bool,
    pub root_folder_id: String,
}

/// Orquestra um ciclo incremental de sincronização com o Google Drive:
/// 1. Renova token se necessário (guardado por `gdrive_epoch`).
/// 2. Garante `root_folder_id` (`Cerne/public`, `.meta/*`, `vault/*`).
/// 3. Obtém `startPageToken` inicial ou consome `changes.list` (resetando o cursor em `410`/`400`).
/// 4. Persiste novo `startPageToken` e `last_sync_ms` em `app_settings`.
#[tauri::command]
pub async fn gdrive_sync_now(state: State<'_, AppState>) -> Result<SyncReportDto, String> {
    let expected_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;

    let (stored_root, stored_token, pending_outbox) = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let root = db
            .get_setting(SETTING_ROOT_FOLDER_ID)
            .ok()
            .flatten()
            .filter(|s| !s.is_empty());
        let tok = db
            .get_sync_cursor("gdrive")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                db.get_setting(SETTING_START_PAGE_TOKEN)
                    .ok()
                    .flatten()
                    .filter(|s| !s.is_empty())
            });
        let pending = db
            .list_pending_outbox(now_ms(), 500)
            .map(|v| v.len())
            .unwrap_or(0);
        (root, tok, pending)
    };

    let access_token = load_valid_access_token_async(expected_epoch, &state).await?;
    let (root_id, new_token_to_save, pulled_changes, cursor_reset) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(String, Option<String>, usize, bool), String> {
            let transport = ReqwestTransport::default_drive().map_err(|e| e.to_string())?;
            let mut client = GDriveClient::new(transport, access_token.as_str().to_string());
            let root_id = match stored_root {
                Some(r) => r,
                None => client
                    .ensure_root_layout()
                    .map_err(|e| format!("falha ao preparar árvore Cerne no Drive: {e}"))?
                    .root_id,
            };

            if let Some(cursor) = stored_token {
                match client.list_changes(&cursor) {
                    Ok(page) => {
                        let count = page.changes.len();
                        // Não avança o cursor enquanto houver alterações remotas não aplicadas ao banco local,
                        // evitando perda silenciosa de eventos entre ciclos de sync.
                        let next_tok = if count == 0 {
                            Some(page.new_start_page_token)
                        } else {
                            None
                        };
                        Ok((root_id, next_tok, count, false))
                    }
                    Err(gdrive_provider::GDriveError::TokenOrSessionExpired) => {
                        // Sinaliza necessidade de reconciliação completa antes de sobrescrever o cursor.
                        Ok((root_id, None, 0, true))
                    }
                    Err(e) => Err(format!("falha ao sincronizar alterações do Drive: {e}")),
                }
            } else {
                let fresh = client
                    .get_start_page_token()
                    .map_err(|e| format!("falha ao obter startPageToken inicial: {e}"))?;
                Ok((root_id, Some(fresh), 0, false))
            }
        },
    )
    .await
    .map_err(|_| "falha na tarefa de sincronização".to_string())??;

    let cur_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;
    if cur_epoch != expected_epoch {
        return Err("sincronização cancelada porque a conta foi desconectada".to_string());
    }

    let sync_ts = now_ms();
    {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.set_setting(SETTING_ROOT_FOLDER_ID, &root_id)
            .map_err(|_| "falha ao salvar root_folder_id".to_string())?;
        if let Some(new_token) = new_token_to_save {
            db.set_sync_cursor("gdrive", &new_token, sync_ts)
                .map_err(|_| "falha ao salvar cursor de sincronização".to_string())?;
            db.set_setting(SETTING_START_PAGE_TOKEN, &new_token)
                .map_err(|_| "falha ao salvar startPageToken".to_string())?;
        }
        db.set_setting(SETTING_LAST_SYNC_MS, &sync_ts.to_string())
            .map_err(|_| "falha ao salvar timestamp de sync".to_string())?;
    }

    Ok(SyncReportDto {
        pulled_changes,
        pending_outbox,
        last_sync_ms: sync_ts,
        cursor_reset,
        root_folder_id: root_id,
    })
}

#[tauri::command]
pub async fn gdrive_ensure_layout(state: State<'_, AppState>) -> Result<String, String> {
    let expected_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;

    let access_token = load_valid_access_token_async(expected_epoch, &state).await?;
    let root_id = tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let transport = ReqwestTransport::default_drive().map_err(|e| e.to_string())?;
        let mut client = GDriveClient::new(transport, access_token.as_str().to_string());
        let layout = client
            .ensure_root_layout()
            .map_err(|e| format!("falha ao criar árvore Cerne no Drive: {e}"))?;
        Ok(layout.root_id)
    })
    .await
    .map_err(|_| "falha na tarefa de layout do Drive".to_string())??;

    let cur_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;
    if cur_epoch != expected_epoch {
        return Err("operação cancelada porque a conta foi desconectada".to_string());
    }

    let mut db = state
        .db
        .lock()
        .map_err(|_| "erro de lock no banco".to_string())?;
    db.set_setting(SETTING_ROOT_FOLDER_ID, &root_id)
        .map_err(|_| "falha ao salvar root_folder_id".to_string())?;
    Ok(root_id)
}
