//! Transporte HTTP real (`reqwest` + `rustls-tls`) para `gdrive-provider`.
//!
//! Garantias de segurança:
//! - `redirect::Policy::none()`: NUNCA segue redirecionamentos repassando `Authorization: Bearer`
//!   e devolve `308 Resume Incomplete` intacto para o protocolo resumível.
//! - `https_only(true)`: recusa downgrade para HTTP em texto claro.
//! - Leitura de corpo limitada em streaming (`take(max_response_bytes + 1)`), protegendo contra OOM.

use std::io::Read;
use std::time::Duration;

use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;

use crate::GDriveError;
use crate::drive::{
    DEFAULT_MAX_DOWNLOAD_BYTES, HttpMethod, HttpRequest, HttpResponse, HttpTransport,
};

pub const DEFAULT_MAX_OAUTH_RESPONSE_BYTES: usize = 64 * 1024; // 64 KiB

pub struct ReqwestTransport {
    client: Client,
    max_response_bytes: usize,
}

impl ReqwestTransport {
    pub fn new(timeout: Duration, max_response_bytes: usize) -> Result<Self, GDriveError> {
        let client = Client::builder()
            .redirect(Policy::none())
            .https_only(true)
            .timeout(timeout)
            .connect_timeout(Duration::from_secs(15))
            .user_agent(concat!("Cerne/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| GDriveError::Transport(format!("falha ao criar cliente HTTP: {e}")))?;
        Ok(Self {
            client,
            max_response_bytes: max_response_bytes.max(1024),
        })
    }

    pub fn default_drive() -> Result<Self, GDriveError> {
        Self::new(Duration::from_secs(60), DEFAULT_MAX_DOWNLOAD_BYTES)
    }

    /// Cliente restrito para chamadas OAuth `/token` (timeout 20s, resposta máx. 64 KiB).
    pub fn default_oauth() -> Result<Self, GDriveError> {
        Self::new(Duration::from_secs(20), DEFAULT_MAX_OAUTH_RESPONSE_BYTES)
    }
}

impl HttpTransport for ReqwestTransport {
    fn execute(&mut self, mut request: HttpRequest) -> Result<HttpResponse, GDriveError> {
        let method = match request.method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Patch => reqwest::Method::PATCH,
        };
        let mut header_map = HeaderMap::new();
        for (k, v) in &request.headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|_| GDriveError::InvalidConfig("nome de cabeçalho HTTP inválido"))?;
            let val = HeaderValue::from_str(v)
                .map_err(|_| GDriveError::InvalidConfig("valor de cabeçalho HTTP inválido"))?;
            header_map.append(name, val);
        }

        let mut builder = self
            .client
            .request(method, &request.url)
            .headers(header_map);
        if !request.body.is_empty() {
            // Move o body sem clonar (evita cópia extra de segredos OAuth no heap).
            let body = std::mem::take(&mut request.body);
            builder = builder.body(body);
        }

        let resp = builder.send().map_err(|e| {
            let kind = if e.is_timeout() {
                "timeout na requisição HTTPS"
            } else if e.is_connect() {
                "falha de conexão HTTPS"
            } else {
                "falha de transporte HTTPS"
            };
            GDriveError::Transport(kind.to_string())
        })?;
        let status = resp.status().as_u16();
        let headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .filter_map(|(k, v)| {
                v.to_str()
                    .ok()
                    .map(|s| (k.as_str().to_string(), s.to_string()))
            })
            .collect();

        let mut body = Vec::new();
        let cap = (self.max_response_bytes as u64).saturating_add(1);
        resp.take(cap)
            .read_to_end(&mut body)
            .map_err(|_| GDriveError::Transport("falha ao ler resposta HTTP".to_string()))?;
        if body.len() > self.max_response_bytes {
            return Err(GDriveError::ResponseTooLarge {
                max_bytes: self.max_response_bytes,
            });
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}
