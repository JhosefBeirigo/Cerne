//! Integração Google Drive BYOC (`drive.file`) no `src-tauri`:
//! - OAuth 2.0 PKCE via `LoopbackOAuthServer` (`127.0.0.1:0`) + `xdg-open`
//! - Transporte HTTP `ReqwestTransport` (`rustls-tls`, sem follow-redirects)
//! - Tokens (+ `client_secret` Desktop) persistidos exclusivamente no **KWallet** (nunca em texto claro)
//! - Todos os comandos rodam em `spawn_blocking` com guarda `gdrive_epoch` contra corridas.

use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::Duration;

use gdrive_provider::{
    GDriveClient, LoopbackOAuthServer, OAuthConfig, PkceChallenge, ReqwestTransport, TokenSet,
    UploadOptions, build_authorization_url, exchange_code, refresh_access_token,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::reading_sync::{self, DeviceReadingState, MAX_READING_STATE_BYTES};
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
    pub builtin_oauth_configured: bool,
}

fn builtin_client_id() -> Option<&'static str> {
    option_env!("CERNE_GDRIVE_CLIENT_ID")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn builtin_client_secret() -> Option<&'static str> {
    option_env!("CERNE_GDRIVE_CLIENT_SECRET")
        .map(str::trim)
        .filter(|s| !s.is_empty())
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
    #[cfg(target_os = "android")]
    {
        return crate::android_bridge::open_oauth_url(url);
    }
    #[cfg(all(not(target_os = "linux"), not(target_os = "android")))]
    {
        let _ = url;
        Err("abertura automática de navegador implementada apenas no Linux e Android".to_string())
    }
}

async fn load_valid_access_token_async(
    expected_epoch: u64,
    state: &AppState,
) -> Result<Zeroizing<String>, String> {
    let (token, updated_json) = tauri::async_runtime::spawn_blocking(move || {
        let raw = kwallet::load_secret()?
            .ok_or_else(|| "Google Drive não conectado (nenhum token no keyring)".to_string())?;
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
        Ok((
            Zeroizing::new(refreshed.access_token().to_string()),
            Some(json),
        ))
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
        let cid = db
            .get_setting(SETTING_CLIENT_ID)
            .ok()
            .flatten()
            .unwrap_or_default();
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
        builtin_oauth_configured: builtin_client_id().is_some(),
    })
}

#[tauri::command]
pub async fn gdrive_connect(
    state: State<'_, AppState>,
    client_id: String,
    client_secret: Option<String>,
) -> Result<GDriveStatusDto, String> {
    let provided_id = client_id.trim();
    let (clean_id, use_builtin) = if !provided_id.is_empty() {
        (provided_id.to_string(), false)
    } else if let Some(bid) = builtin_client_id() {
        (bid.to_string(), true)
    } else {
        return Err(
            "informe o OAuth Client ID do Google Cloud (ou compile com CERNE_GDRIVE_CLIENT_ID)"
                .to_string(),
        );
    };
    let secret = client_secret
        .map(Zeroizing::new)
        .filter(|s| !s.trim().is_empty())
        .map(|s| Zeroizing::new(s.trim().to_string()))
        .or_else(|| {
            if use_builtin {
                builtin_client_secret().map(|s| Zeroizing::new(s.to_string()))
            } else {
                None
            }
        });

    // Fail-fast: não abre navegador nem emite refresh_token antes de confirmar keyring disponível.
    let (backend, _) = kwallet::detect_backend();
    if !backend.is_available() {
        return Err(
            "nenhum keyring disponível (instale `kwallet` no Arch Linux antes de conectar)"
                .to_string(),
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

    let json_secret =
        tauri::async_runtime::spawn_blocking(move || -> Result<Zeroizing<String>, String> {
            let server = LoopbackOAuthServer::bind().map_err(|e| e.to_string())?;
            let mut cfg = OAuthConfig::new(&cid_for_task, server.redirect_uri());
            cfg.client_secret = secret_for_task.clone();
            let pkce = PkceChallenge::generate().map_err(|e| e.to_string())?;
            let auth_url = build_authorization_url(&cfg, &pkce).map_err(|e| e.to_string())?;
            open_browser_url(&auth_url)?;

            let code = server
                .wait_for_code(&cfg, pkce.state(), OAUTH_TIMEOUT)
                .map_err(|e| e.to_string())?;
            let mut oauth_transport =
                ReqwestTransport::default_oauth().map_err(|e| e.to_string())?;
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
            let json =
                serde_json::to_string(&payload).map_err(|_| "falha ao serializar token OAuth")?;
            Ok(Zeroizing::new(json))
        })
        .await
        .map_err(|_| "falha na tarefa OAuth".to_string())??;

    let cur_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;
    if cur_epoch != expected_epoch {
        return Err("conexão cancelada por outra operação OAuth".to_string());
    }

    let used_backend =
        tauri::async_runtime::spawn_blocking(move || kwallet::store_secret(&json_secret))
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
        builtin_oauth_configured: builtin_client_id().is_some(),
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
    pub uploaded_count: usize,
    pub pulled_changes: usize,
    pub applied_changes: usize,
    pub conflict_count: usize,
    pub pending_outbox: usize,
    pub progress_updated: usize,
    pub last_sync_ms: i64,
    pub cursor_reset: bool,
    pub root_folder_id: String,
}

enum OutboxExecOutcome {
    Uploaded {
        outbox_id: i64,
        file_id: String,
        drive_file_id: String,
        remote_sha256: Option<String>,
    },
    Done {
        outbox_id: i64,
    },
    Failed {
        outbox_id: i64,
        error: String,
    },
}

struct PendingOutboxJob {
    outbox_id: i64,
    op: String,
    file_id: String,
    drive_file_id: Option<String>,
    filename: String,
    mime_type: String,
    is_deleted: bool,
    local_path: std::path::PathBuf,
}

struct SyncFlightGuard<'a>(&'a std::sync::atomic::AtomicBool);

impl Drop for SyncFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Orquestra um ciclo incremental de sincronização com o Google Drive:
/// 1. Garante single-flight (`gdrive_sync_active`) evitando uploads duplicados concorrentes.
/// 2. Renova token se necessário (guardado por `gdrive_epoch`).
/// 3. Garante a árvore `Cerne/public`, `.meta/*`, `vault/*`.
/// 4. Executa operações `PENDING` da `outbox` preservando causalidade no mesmo lote.
/// 5. Obtém `startPageToken` inicial ou consome `changes.list` sem descartar outcomes de uploads já concluídos.
#[tauri::command]
pub async fn gdrive_sync_now(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<SyncReportDto, String> {
    if state
        .gdrive_sync_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Err("sincronização já está em andamento".to_string());
    }
    let _flight = SyncFlightGuard(&state.gdrive_sync_active);

    let expected_epoch = *state
        .gdrive_epoch
        .lock()
        .map_err(|_| "erro de lock no sync".to_string())?;

    let (stored_token, jobs, local_reading_state) = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        let _ = db.enqueue_missing_uploads(now_ms());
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
        let raw_items = db.list_pending_outbox(now_ms(), 50).unwrap_or_default();
        let mut jobs = Vec::new();
        for item in raw_items {
            let Some(fid) = item.file_id else {
                continue;
            };
            let Ok(Some(info)) = db.get_file_sync_info(&fid) else {
                continue;
            };
            let Ok(local_path) = crate::safe_local_file_path(&state.data_dir, &fid) else {
                continue;
            };
            jobs.push(PendingOutboxJob {
                outbox_id: item.id,
                op: item.op,
                file_id: fid,
                drive_file_id: info.drive_file_id,
                filename: info.filename,
                mime_type: info.mime_type,
                is_deleted: info.is_deleted,
                local_path,
            });
        }
        let local_reading = reading_sync::build_local_reading_state(&mut db).ok();
        (tok, jobs, local_reading)
    };

    let total_jobs = jobs.len();
    crate::cloud_providers::emit_sync_progress(
        &app,
        "Google Drive",
        "preparing",
        0,
        total_jobs,
        0,
        0,
        0,
        "",
        false,
    );
    let app_for_worker = app.clone();
    let access_token = load_valid_access_token_async(expected_epoch, &state).await?;
    let (
        root_id,
        outcomes,
        remote_changes,
        remote_reading_states,
        new_token_to_save,
        pulled_changes,
        cursor_reset,
        changes_err,
    ) = tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
        let transport = ReqwestTransport::default_drive().map_err(|e| e.to_string())?;
        let mut client = GDriveClient::new(transport, access_token.as_str().to_string());
        let layout = client
            .ensure_root_layout()
            .map_err(|e| format!("falha ao preparar árvore Cerne no Drive: {e}"))?;
        let root_id = layout.root_id;
        let public_id = layout.public_id;
        let reading_state_folder_id = layout.meta_reading_state_id;

        let mut live_drive_ids: HashMap<String, String> = HashMap::new();
        let mut failed_uploads: HashSet<String> = HashSet::new();
        let mut outcomes = Vec::with_capacity(jobs.len());
        let mut ok_count = 0usize;
        let mut fail_count = 0usize;
        let mut skip_count = 0usize;

        for (idx, job) in jobs.into_iter().enumerate() {
            let job_name = job.filename.clone();
            crate::cloud_providers::emit_sync_progress(
                &app_for_worker,
                "Google Drive",
                "uploading",
                idx,
                total_jobs,
                ok_count,
                skip_count,
                fail_count,
                &job_name,
                false,
            );
            let before_len = outcomes.len();
            match job.op.as_str() {
                "UPLOAD" => {
                    if job.is_deleted {
                        outcomes.push(OutboxExecOutcome::Done {
                            outbox_id: job.outbox_id,
                        });
                        continue;
                    }
                    let mut opts = OpenOptions::new();
                    opts.read(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
                    }
                    let file = match opts.open(&job.local_path) {
                        Ok(f) => f,
                        Err(_) => {
                            failed_uploads.insert(job.file_id.clone());
                            outcomes.push(OutboxExecOutcome::Failed {
                                outbox_id: job.outbox_id,
                                error: "arquivo local ausente ou inválido".to_string(),
                            });
                            continue;
                        }
                    };
                    let len = match file.metadata() {
                        Ok(m) if m.is_file() => match usize::try_from(m.len()) {
                            Ok(n) => n,
                            Err(_) => {
                                failed_uploads.insert(job.file_id.clone());
                                outcomes.push(OutboxExecOutcome::Failed {
                                    outbox_id: job.outbox_id,
                                    error: "tamanho de arquivo excede limite".to_string(),
                                });
                                continue;
                            }
                        },
                        _ => {
                            failed_uploads.insert(job.file_id.clone());
                            outcomes.push(OutboxExecOutcome::Failed {
                                outbox_id: job.outbox_id,
                                error: "entrada local não é arquivo regular".to_string(),
                            });
                            continue;
                        }
                    };
                    let existing_did = live_drive_ids
                        .get(&job.file_id)
                        .cloned()
                        .or_else(|| job.drive_file_id.clone());
                    let is_md = job.filename.to_ascii_lowercase().ends_with(".md");
                    let upload_opts = UploadOptions {
                        app_properties: None,
                        keep_revision_forever: is_md,
                        resume_session_uri: None,
                    };
                    match client.upload_resumable_streaming(
                        &public_id,
                        existing_did.as_deref(),
                        &job.filename,
                        &job.mime_type,
                        len,
                        file,
                        &upload_opts,
                    ) {
                        Ok(meta) => {
                            live_drive_ids.insert(job.file_id.clone(), meta.id.clone());
                            outcomes.push(OutboxExecOutcome::Uploaded {
                                outbox_id: job.outbox_id,
                                file_id: job.file_id,
                                drive_file_id: meta.id,
                                remote_sha256: None,
                            });
                        }
                        Err(e) => {
                            failed_uploads.insert(job.file_id.clone());
                            outcomes.push(OutboxExecOutcome::Failed {
                                outbox_id: job.outbox_id,
                                error: format!("upload falhou: {e}"),
                            });
                        }
                    }
                }
                "TRASH" => {
                    let resolved_did = live_drive_ids
                        .get(&job.file_id)
                        .cloned()
                        .or_else(|| job.drive_file_id.clone());
                    if let Some(did) = resolved_did {
                        match client.trash_file(&did) {
                            Ok(()) => outcomes.push(OutboxExecOutcome::Done {
                                outbox_id: job.outbox_id,
                            }),
                            Err(e) => outcomes.push(OutboxExecOutcome::Failed {
                                outbox_id: job.outbox_id,
                                error: format!("lixeira remota falhou: {e}"),
                            }),
                        }
                    } else if failed_uploads.contains(&job.file_id) {
                        outcomes.push(OutboxExecOutcome::Failed {
                            outbox_id: job.outbox_id,
                            error: "aguardando upload anterior".to_string(),
                        });
                    } else {
                        outcomes.push(OutboxExecOutcome::Done {
                            outbox_id: job.outbox_id,
                        });
                    }
                }
                "MOVE_RENAME" => {
                    let resolved_did = live_drive_ids
                        .get(&job.file_id)
                        .cloned()
                        .or_else(|| job.drive_file_id.clone());
                    if let Some(did) = resolved_did {
                        match client.move_rename(&did, Some(&job.filename), None, None) {
                            Ok(_) => outcomes.push(OutboxExecOutcome::Done {
                                outbox_id: job.outbox_id,
                            }),
                            Err(e) => outcomes.push(OutboxExecOutcome::Failed {
                                outbox_id: job.outbox_id,
                                error: format!("renomeação remota falhou: {e}"),
                            }),
                        }
                    } else if failed_uploads.contains(&job.file_id) {
                        outcomes.push(OutboxExecOutcome::Failed {
                            outbox_id: job.outbox_id,
                            error: "aguardando upload anterior".to_string(),
                        });
                    } else {
                        outcomes.push(OutboxExecOutcome::Done {
                            outbox_id: job.outbox_id,
                        });
                    }
                }
                other => outcomes.push(OutboxExecOutcome::Failed {
                    outbox_id: job.outbox_id,
                    error: format!("operação de outbox ainda não suportada: {other}"),
                }),
            }
            if outcomes.len() > before_len {
                match outcomes.last() {
                    Some(OutboxExecOutcome::Uploaded { .. }) => ok_count += 1,
                    Some(OutboxExecOutcome::Done { .. }) => skip_count += 1,
                    Some(OutboxExecOutcome::Failed { .. }) => fail_count += 1,
                    None => {}
                }
            }
            crate::cloud_providers::emit_sync_progress(
                &app_for_worker,
                "Google Drive",
                "uploading",
                idx + 1,
                total_jobs,
                ok_count,
                skip_count,
                fail_count,
                &job_name,
                false,
            );
        }

        crate::cloud_providers::emit_sync_progress(
            &app_for_worker,
            "Google Drive",
            "checking",
            total_jobs,
            total_jobs,
            ok_count,
            skip_count,
            fail_count,
            "",
            false,
        );

        // Nunca descarta `outcomes` já concluídos caso `list_changes` ou `get_start_page_token` falhe.
        let (changes, new_tok, pulled, reset, changes_err) = if let Some(cursor) = stored_token {
            match client.list_changes(&cursor) {
                Ok(page) => {
                    let count = page.changes.len();
                    let next_tok = Some(page.new_start_page_token);
                    (page.changes, next_tok, count, false, None)
                }
                Err(gdrive_provider::GDriveError::TokenOrSessionExpired) => {
                    (Vec::new(), None, 0, true, None)
                }
                Err(e) => (
                    Vec::new(),
                    None,
                    0,
                    false,
                    Some(format!("falha ao listar alterações do Drive: {e}")),
                ),
            }
        } else {
            match client.get_start_page_token() {
                Ok(fresh) => (Vec::new(), Some(fresh), 0, false, None),
                Err(e) => (
                    Vec::new(),
                    None,
                    0,
                    false,
                    Some(format!("falha ao obter startPageToken inicial: {e}")),
                ),
            }
        };

        // Sincroniza progresso de leitura em `Cerne/.meta/reading_state/progress-<device_id>.json`.
        let mut remote_reading_states: Vec<DeviceReadingState> = Vec::new();
        if let Ok(children) = client.list_children_all_pages(&reading_state_folder_id) {
            let own_filename = local_reading_state
                .as_ref()
                .map(|s| format!("progress-{}.json", s.device_id));
            let mut own_drive_id: Option<String> = None;
            for child in &children {
                if !child.name.ends_with(".json") {
                    continue;
                }
                if own_filename.as_deref() == Some(child.name.as_str()) {
                    own_drive_id = Some(child.id.clone());
                    continue;
                }
                if let Ok(bytes) =
                    client.download_bytes_bounded(&child.id, MAX_READING_STATE_BYTES)
                {
                    if let Some(parsed) = reading_sync::parse_reading_state_bytes(&bytes) {
                        remote_reading_states.push(parsed);
                    }
                }
            }
            if let (Some(fname), Some(local_state)) = (own_filename, local_reading_state.as_ref()) {
                if let Ok(encoded) = serde_json::to_vec(local_state) {
                    let _ = client.upload_resumable(
                        &reading_state_folder_id,
                        own_drive_id.as_deref(),
                        &fname,
                        "application/json",
                        &encoded,
                    );
                }
            }
        }

        Ok((
            root_id,
            outcomes,
            changes,
            remote_reading_states,
            new_tok,
            pulled,
            reset,
            changes_err,
        ))
    })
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
    let mut uploaded_count = 0usize;
    let mut failed_count = 0usize;
    let mut skipped_count = 0usize;
    for outcome in &outcomes {
        match outcome {
            OutboxExecOutcome::Failed { .. } => failed_count += 1,
            OutboxExecOutcome::Done { .. } => skipped_count += 1,
            OutboxExecOutcome::Uploaded { .. } => {}
        }
    }
    let mut applied_changes = 0usize;
    let mut conflict_count = 0usize;
    let mut progress_updated = 0usize;
    let pending_outbox = {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        if !remote_reading_states.is_empty() {
            progress_updated =
                reading_sync::merge_remote_reading_states(&mut db, &remote_reading_states)
                    .unwrap_or(0);
        }
        for outcome in outcomes {
            match outcome {
                OutboxExecOutcome::Uploaded {
                    outbox_id,
                    file_id,
                    drive_file_id,
                    remote_sha256,
                } => {
                    match db.mark_file_synced(&file_id, &drive_file_id, remote_sha256.as_deref()) {
                        Ok(true) => {
                            db.mark_outbox_done(outbox_id)
                                .map_err(|_| "falha ao concluir item na outbox".to_string())?;
                            uploaded_count += 1;
                        }
                        Ok(false) => {
                            let _ = db.mark_outbox_done(outbox_id);
                        }
                        Err(_) => {
                            let _ = db.mark_outbox_failed(
                                outbox_id,
                                "falha ao vincular drive_file_id no SQLite",
                                sync_ts,
                            );
                        }
                    }
                }
                OutboxExecOutcome::Done { outbox_id } => {
                    let _ = db.mark_outbox_done(outbox_id);
                }
                OutboxExecOutcome::Failed { outbox_id, error } => {
                    let _ = db.mark_outbox_failed(outbox_id, &error, sync_ts);
                }
            }
        }
        // Reconcilia alterações remotas (`changes.list`) no SQLite local; só avança cursor se todas aplicarem sem erro.
        let mut all_applied_ok = true;
        for change in &remote_changes {
            if change.removed || change.trashed || change.explicitly_trashed {
                match db.apply_remote_trash_by_drive_id(&change.file_id, sync_ts) {
                    Ok(true) => applied_changes += 1,
                    Ok(false) => {}
                    Err(_) => all_applied_ok = false,
                }
                continue;
            }
            let remote_size = change.size.and_then(|s| i64::try_from(s).ok());
            let remote_mtime = change.modified_time_ms.and_then(|m| i64::try_from(m).ok());
            match db.apply_remote_metadata_by_drive_id(
                &change.file_id,
                change.sha256_checksum.as_deref(),
                remote_size,
                remote_mtime,
            ) {
                Ok(Some(is_conflict)) => {
                    applied_changes += 1;
                    if is_conflict {
                        conflict_count += 1;
                    }
                }
                Ok(None) => {}
                Err(_) => all_applied_ok = false,
            }
        }
        db.set_setting(SETTING_ROOT_FOLDER_ID, &root_id)
            .map_err(|_| "falha ao salvar root_folder_id".to_string())?;
        if cursor_reset {
            // Limpa cursor expirado para evitar loop infinito na próxima sincronização.
            let _ = db.clear_sync_state();
            let _ = db.set_setting(SETTING_START_PAGE_TOKEN, "");
        } else if all_applied_ok {
            if let Some(new_token) = new_token_to_save {
                db.set_sync_cursor("gdrive", &new_token, sync_ts)
                    .map_err(|_| "falha ao salvar cursor de sincronização".to_string())?;
                db.set_setting(SETTING_START_PAGE_TOKEN, &new_token)
                    .map_err(|_| "falha ao salvar startPageToken".to_string())?;
            }
        }
        db.set_setting(SETTING_LAST_SYNC_MS, &sync_ts.to_string())
            .map_err(|_| "falha ao salvar timestamp de sync".to_string())?;
        db.count_pending_outbox().unwrap_or(0)
    };

    if let Some(err) = changes_err {
        crate::cloud_providers::emit_sync_progress(
            &app,
            "Google Drive",
            "error",
            total_jobs,
            total_jobs,
            uploaded_count,
            skipped_count,
            failed_count,
            "",
            true,
        );
        return Err(err);
    }

    crate::cloud_providers::emit_sync_progress(
        &app,
        "Google Drive",
        "done",
        total_jobs,
        total_jobs,
        uploaded_count,
        skipped_count,
        failed_count,
        "",
        true,
    );

    Ok(SyncReportDto {
        uploaded_count,
        pulled_changes,
        applied_changes,
        conflict_count,
        pending_outbox,
        progress_updated,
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
