//! Fluxo OAuth 2.0 PKCE (+ `state`) para Google Drive com escopo mínimo `drive.file`.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::GDriveError;
use crate::drive::{HttpMethod, HttpRequest, HttpTransport};

pub const GOOGLE_AUTH_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const DRIVE_FILE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file";

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthConfig {
    pub client_id: String,
    pub redirect_uri: String,
    /// Segredo opcional para clientes Desktop (Plano C do Google OAuth); nunca logado em `Debug`.
    pub client_secret: Option<Zeroizing<String>>,
    /// Host HTTPS explicitamente permitido para Android App Links (`assetlinks.json`), se usado.
    pub allowed_https_app_link_host: Option<String>,
}

impl fmt::Debug for OAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthConfig")
            .field("client_id", &self.client_id)
            .field("redirect_uri", &self.redirect_uri)
            .field("has_client_secret", &self.client_secret.is_some())
            .field(
                "allowed_https_app_link_host",
                &self.allowed_https_app_link_host,
            )
            .finish()
    }
}

impl OAuthConfig {
    pub fn new(client_id: impl Into<String>, redirect_uri: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            redirect_uri: redirect_uri.into(),
            client_secret: None,
            allowed_https_app_link_host: None,
        }
    }

    pub fn validate(&self) -> Result<(), GDriveError> {
        if self.client_id.is_empty() || self.client_id != self.client_id.trim() {
            return Err(GDriveError::InvalidConfig(
                "client_id vazio ou com espaços nas extremidades",
            ));
        }
        if self.client_id.chars().any(|c| c.is_control()) {
            return Err(GDriveError::InvalidConfig(
                "client_id contém caractere de controle",
            ));
        }
        let parsed = Url::parse(&self.redirect_uri)
            .map_err(|_| GDriveError::InvalidConfig("redirect_uri inválida"))?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(GDriveError::InvalidConfig(
                "redirect_uri não pode conter userinfo",
            ));
        }
        if parsed.fragment().is_some() {
            return Err(GDriveError::InvalidConfig(
                "redirect_uri não pode conter fragmento",
            ));
        }
        if parsed.query().is_some() {
            return Err(GDriveError::InvalidConfig(
                "redirect_uri não pode conter query string",
            ));
        }
        let scheme = parsed.scheme();
        let is_loopback =
            scheme == "http" && matches!(parsed.host_str(), Some("127.0.0.1" | "[::1]"));
        let is_allowed_app_link = scheme == "https"
            && self
                .allowed_https_app_link_host
                .as_deref()
                .is_some_and(|allowed| !allowed.is_empty() && parsed.host_str() == Some(allowed));
        // RFC 8252 §7.1: custom scheme nativo no formato reverse-DNS (contém '.' e apenas [a-z0-9.+-]).
        let is_reverse_dns_scheme = scheme.contains('.')
            && scheme
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_lowercase())
            && scheme.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')
            });
        if !is_loopback && !is_reverse_dns_scheme && !is_allowed_app_link {
            return Err(GDriveError::InvalidConfig(
                "redirect_uri deve ser loopback (127.0.0.1/[::1]), custom scheme reverse-DNS ou App Link HTTPS autorizado",
            ));
        }
        Ok(())
    }
}

/// Par PKCE S256 + `state` anti-CSRF (zeroizado no drop, `Debug` redigido).
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct PkceChallenge {
    verifier: String,
    #[zeroize(skip)]
    challenge: String,
    state: String,
}

impl fmt::Debug for PkceChallenge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PkceChallenge(<redacted>)")
    }
}

impl PkceChallenge {
    pub fn generate() -> Result<Self, GDriveError> {
        let mut verifier_bytes = Zeroizing::new([0u8; 48]);
        let mut state_bytes = Zeroizing::new([0u8; 32]);
        rand::rngs::OsRng
            .try_fill_bytes(verifier_bytes.as_mut())
            .map_err(|_| GDriveError::RandomFailed)?;
        rand::rngs::OsRng
            .try_fill_bytes(state_bytes.as_mut())
            .map_err(|_| GDriveError::RandomFailed)?;

        let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes.as_ref());
        let challenge_hash = Sha256::digest(verifier.as_bytes());
        let challenge = URL_SAFE_NO_PAD.encode(challenge_hash);
        let state = URL_SAFE_NO_PAD.encode(state_bytes.as_ref());
        Ok(Self {
            verifier,
            challenge,
            state,
        })
    }

    pub fn verifier(&self) -> &str {
        &self.verifier
    }

    pub fn challenge(&self) -> &str {
        &self.challenge
    }

    pub fn state(&self) -> &str {
        &self.state
    }
}

/// Conjunto de tokens OAuth protegido em memória com `ZeroizeOnDrop` e `Debug` redigido.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct TokenSet {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: u64,
}

impl TokenSet {
    pub fn new(access_token: String, refresh_token: Option<String>, expires_at_ms: u64) -> Self {
        Self {
            access_token,
            refresh_token,
            expires_at_ms,
        }
    }

    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    pub fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_deref()
    }

    pub fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    pub fn is_expired(&self, now_ms: u64, skew_ms: u64) -> bool {
        now_ms.saturating_add(skew_ms) >= self.expires_at_ms
    }
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("access_token", &"<redacted>")
            .field("has_refresh_token", &self.refresh_token.is_some())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

/// Constrói a URL de autorização OAuth 2.0 PKCE com escopo estrito `drive.file`.
pub fn build_authorization_url(
    config: &OAuthConfig,
    pkce: &PkceChallenge,
) -> Result<String, GDriveError> {
    config.validate()?;
    let mut url = Url::parse(GOOGLE_AUTH_ENDPOINT)
        .map_err(|_| GDriveError::InvalidConfig("endpoint de autorização inválido"))?;
    url.query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &config.redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", DRIVE_FILE_SCOPE)
        .append_pair("code_challenge", pkce.challenge())
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", pkce.state())
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent");
    Ok(url.into())
}

fn sanitize_oauth_error_code(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// Valida o callback OAuth conferindo correspondência com `config.redirect_uri`,
/// ausência de parâmetros duplicados e igualdade de `state` em tempo constante
/// **antes** de inspecionar `error` ou `code`.
pub fn validate_callback(
    config: &OAuthConfig,
    callback_url: &str,
    expected_state: &str,
) -> Result<Zeroizing<String>, GDriveError> {
    config.validate()?;
    if expected_state.is_empty() {
        return Err(GDriveError::InvalidConfig("expected_state vazio"));
    }

    let expected_redirect = Url::parse(&config.redirect_uri)
        .map_err(|_| GDriveError::InvalidConfig("redirect_uri inválida"))?;
    let parsed = Url::parse(callback_url)
        .map_err(|_| GDriveError::OAuthError("callback URL malformada".to_string()))?;

    if parsed.fragment().is_some() {
        return Err(GDriveError::OAuthError(
            "callback URL não pode conter fragmento".to_string(),
        ));
    }
    if parsed.scheme() != expected_redirect.scheme()
        || parsed.host_str() != expected_redirect.host_str()
        || parsed.port_or_known_default() != expected_redirect.port_or_known_default()
        || parsed.path() != expected_redirect.path()
    {
        return Err(GDriveError::OAuthError(
            "callback URL não corresponde ao redirect_uri configurado".to_string(),
        ));
    }

    let mut code: Option<Zeroizing<String>> = None;
    let mut state: Option<Zeroizing<String>> = None;
    let mut error: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "code" => {
                if code.is_some() {
                    return Err(GDriveError::OAuthError(
                        "parâmetro 'code' duplicado".to_string(),
                    ));
                }
                code = Some(Zeroizing::new(v.into_owned()));
            }
            "state" => {
                if state.is_some() {
                    return Err(GDriveError::InvalidOAuthState);
                }
                state = Some(Zeroizing::new(v.into_owned()));
            }
            "error" => {
                if error.is_some() {
                    return Err(GDriveError::OAuthError(
                        "parâmetro 'error' duplicado".to_string(),
                    ));
                }
                error = Some(v.into_owned());
            }
            _ => {}
        }
    }

    // Valida `state` ANTES de inspecionar `error` (evita DoS/login CSRF por callback forjado).
    let received_state = state.ok_or(GDriveError::InvalidOAuthState)?;
    if received_state.is_empty()
        || !bool::from(received_state.as_bytes().ct_eq(expected_state.as_bytes()))
    {
        return Err(GDriveError::InvalidOAuthState);
    }

    if let Some(err) = error {
        let safe_err = sanitize_oauth_error_code(&err);
        return Err(GDriveError::OAuthError(format!(
            "autorização negada: {safe_err}"
        )));
    }

    let auth_code = code.filter(|c| !c.is_empty()).ok_or_else(|| {
        GDriveError::OAuthError("parâmetro 'code' ausente no callback".to_string())
    })?;
    Ok(auth_code)
}

#[derive(Deserialize, Zeroize, ZeroizeOnDrop)]
struct TokenEndpointSuccess {
    access_token: String,
    token_type: String,
    expires_in: u64,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
struct TokenEndpointError {
    error: String,
}

fn parse_token_response(
    status: u16,
    body: &[u8],
    now_ms: u64,
    fallback_refresh_token: Option<&str>,
    require_scope: bool,
) -> Result<TokenSet, GDriveError> {
    if status != 200 {
        if let Ok(err) = serde_json::from_slice::<TokenEndpointError>(body) {
            if err.error == "invalid_grant" {
                return Err(GDriveError::InvalidGrant);
            }
            let safe = sanitize_oauth_error_code(&err.error);
            return Err(GDriveError::OAuthError(safe));
        }
        return Err(GDriveError::HttpStatus(status));
    }

    let mut dto: TokenEndpointSuccess = serde_json::from_slice(body)
        .map_err(|_| GDriveError::InvalidResponse("JSON de token inválido"))?;
    if dto.access_token.is_empty() {
        return Err(GDriveError::InvalidResponse("access_token vazio"));
    }
    if !dto.token_type.eq_ignore_ascii_case("Bearer") {
        return Err(GDriveError::InvalidResponse("token_type não é Bearer"));
    }
    if dto.expires_in == 0 {
        return Err(GDriveError::InvalidResponse("expires_in inválido"));
    }
    match dto.scope.as_deref() {
        Some(scope_str) => {
            if !scope_str.split_whitespace().any(|s| s == DRIVE_FILE_SCOPE) {
                return Err(GDriveError::OAuthError(
                    "escopo drive.file não concedido".to_string(),
                ));
            }
        }
        None if require_scope => {
            return Err(GDriveError::OAuthError(
                "escopo ausente na resposta de token".to_string(),
            ));
        }
        None => {}
    }

    let refresh = dto
        .refresh_token
        .take()
        .filter(|s| !s.is_empty())
        .or_else(|| fallback_refresh_token.map(ToString::to_string));
    let access_token = std::mem::take(&mut dto.access_token);
    let expires_at_ms = now_ms.saturating_add(dto.expires_in.saturating_mul(1_000));
    Ok(TokenSet::new(access_token, refresh, expires_at_ms))
}

/// Troca `authorization_code` + `code_verifier` PKCE por um `TokenSet`.
pub fn exchange_code<T: HttpTransport>(
    transport: &mut T,
    config: &OAuthConfig,
    pkce: &PkceChallenge,
    code: &str,
    now_ms: u64,
) -> Result<TokenSet, GDriveError> {
    config.validate()?;
    if code.is_empty() {
        return Err(GDriveError::InvalidConfig("authorization code vazio"));
    }
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", &config.redirect_uri)
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", code)
        .append_pair("code_verifier", pkce.verifier());
    if let Some(ref secret) = config.client_secret {
        form.append_pair("client_secret", secret.as_str());
    }
    let body = form.finish();
    let resp = transport.execute(HttpRequest {
        method: HttpMethod::Post,
        url: GOOGLE_TOKEN_ENDPOINT.to_string(),
        headers: vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )],
        body: body.into_bytes(),
    })?;
    parse_token_response(resp.status, &resp.body, now_ms, None, true)
}

/// Renova `access_token` usando `refresh_token`, preservando-o se omitido na resposta.
pub fn refresh_access_token<T: HttpTransport>(
    transport: &mut T,
    config: &OAuthConfig,
    refresh_token: &str,
    now_ms: u64,
) -> Result<TokenSet, GDriveError> {
    config.validate()?;
    if refresh_token.is_empty() {
        return Err(GDriveError::InvalidConfig("refresh_token vazio"));
    }
    let mut form = url::form_urlencoded::Serializer::new(String::new());
    form.append_pair("client_id", &config.client_id)
        .append_pair("grant_type", "refresh_token")
        .append_pair("refresh_token", refresh_token);
    if let Some(ref secret) = config.client_secret {
        form.append_pair("client_secret", secret.as_str());
    }
    let body = form.finish();
    let resp = transport.execute(HttpRequest {
        method: HttpMethod::Post,
        url: GOOGLE_TOKEN_ENDPOINT.to_string(),
        headers: vec![(
            "Content-Type".to_string(),
            "application/x-www-form-urlencoded".to_string(),
        )],
        body: body.into_bytes(),
    })?;
    parse_token_response(resp.status, &resp.body, now_ms, Some(refresh_token), false)
}
