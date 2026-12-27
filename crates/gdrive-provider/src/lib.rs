//! Provedor Google Drive API v3 (`drive.file`) e fluxo OAuth 2.0 PKCE (+ `state`).

pub mod drive;
pub mod loopback;
pub mod oauth;
#[cfg(feature = "reqwest-transport")]
pub mod reqwest_transport;

use std::fmt;

pub use drive::{
    ChangesPage, DEFAULT_MAX_DOWNLOAD_BYTES, DRIVE_API_BASE, DRIVE_UPLOAD_BASE, DriveChange,
    DriveRevision, FOLDER_MIME, GDriveClient, GDriveSyncAdapter, HttpMethod, HttpRequest,
    HttpResponse, HttpTransport, MAX_LIST_PAGES, RESUMABLE_CHUNK_SIZE, RootLayout, UploadOptions,
    escape_drive_query_literal, parse_http_date_ms, parse_rfc3339_ms, validate_drive_id,
    validate_upload_session_uri,
};
pub use loopback::LoopbackOAuthServer;
pub use oauth::{
    DRIVE_FILE_SCOPE, GOOGLE_AUTH_ENDPOINT, GOOGLE_TOKEN_ENDPOINT, OAuthConfig, PkceChallenge,
    TokenSet, build_authorization_url, exchange_code, refresh_access_token, validate_callback,
};
#[cfg(feature = "reqwest-transport")]
pub use reqwest_transport::ReqwestTransport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GDriveError {
    InvalidConfig(&'static str),
    RandomFailed,
    InvalidOAuthState,
    InvalidGrant,
    OAuthError(String),
    Unauthorized,
    NotFound,
    TokenOrSessionExpired,
    UploadSessionExpired,
    StorageQuotaExceeded,
    RateLimited { retry_after_secs: Option<u64> },
    ResponseTooLarge { max_bytes: usize },
    HttpStatus(u16),
    InvalidResponse(&'static str),
    PaginationLimitExceeded,
    Transport(String),
}

impl fmt::Display for GDriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "configuração OAuth/Drive inválida: {msg}"),
            Self::RandomFailed => write!(f, "falha ao obter entropia do SO"),
            Self::InvalidOAuthState => write!(f, "state OAuth divergente (possível CSRF)"),
            Self::InvalidGrant => write!(f, "grant OAuth revogado ou expirado (invalid_grant)"),
            Self::OAuthError(msg) => write!(f, "erro OAuth: {msg}"),
            Self::Unauthorized => write!(f, "token de acesso inválido ou expirado (401)"),
            Self::NotFound => write!(f, "recurso remoto não encontrado (404)"),
            Self::TokenOrSessionExpired => {
                write!(f, "startPageToken expirado ou inválido (410/400)")
            }
            Self::UploadSessionExpired => {
                write!(f, "sessão de upload resumível expirada (404/410)")
            }
            Self::StorageQuotaExceeded => {
                write!(f, "cota de armazenamento do Google Drive excedida")
            }
            Self::RateLimited { retry_after_secs } => match retry_after_secs {
                Some(s) => write!(f, "limite de taxa da API Google Drive (tentar após {s}s)"),
                None => write!(f, "limite de taxa da API Google Drive atingido"),
            },
            Self::ResponseTooLarge { max_bytes } => {
                write!(f, "resposta excede o limite de {max_bytes} bytes")
            }
            Self::HttpStatus(code) => write!(f, "erro HTTP do Google Drive: {code}"),
            Self::InvalidResponse(ctx) => {
                write!(f, "resposta JSON/HTTP inesperada do Google Drive: {ctx}")
            }
            Self::PaginationLimitExceeded => write!(f, "limite máximo de páginas excedido"),
            Self::Transport(msg) => write!(f, "erro de transporte HTTP: {msg}"),
        }
    }
}

impl std::error::Error for GDriveError {}
