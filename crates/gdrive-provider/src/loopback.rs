//! Servidor loopback OAuth 2.0 temporário (`127.0.0.1:0`, RFC 8252 §7.3).
//!
//! Escuta apenas em `127.0.0.1` numa porta efêmera, ignora requisições acessórias (ex.: `/favicon.ico`)
//! até o deadline, responde com página HTML endurecida e valida `state` em tempo constante.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::GDriveError;
use crate::oauth::{OAuthConfig, validate_callback};

const MAX_HTTP_REQ_BYTES: usize = 8 * 1024;
const MAX_ACCEPT_ATTEMPTS: usize = 32;
const SUCCESS_HTML: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Cerne</title></head><body style=\"font-family:system-ui;padding:2rem;text-align:center\"><h2>Conexão concluída</h2><p>Você já pode fechar esta aba e voltar ao Cerne.</p></body></html>";
const SECURITY_HEADERS: &str = "Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\n";

pub struct LoopbackOAuthServer {
    listener: TcpListener,
    redirect_uri: String,
}

impl LoopbackOAuthServer {
    /// Abre um socket TCP efêmero exclusivamente em `127.0.0.1:0`.
    pub fn bind() -> Result<Self, GDriveError> {
        let addr: SocketAddr = ([127, 0, 0, 1], 0).into();
        let listener = TcpListener::bind(addr)
            .map_err(|e| GDriveError::Transport(format!("falha ao abrir loopback OAuth: {e}")))?;
        let local_port = listener
            .local_addr()
            .map_err(|e| GDriveError::Transport(e.to_string()))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| GDriveError::Transport(e.to_string()))?;
        Ok(Self {
            listener,
            redirect_uri: format!("http://127.0.0.1:{local_port}/callback"),
        })
    }

    pub fn redirect_uri(&self) -> &str {
        &self.redirect_uri
    }

    /// Aguarda o callback OAuth válido até `timeout` (ignorando `/favicon.ico` e conexões vazias).
    pub fn wait_for_code(
        self,
        config: &OAuthConfig,
        expected_state: &str,
        timeout: Duration,
    ) -> Result<Zeroizing<String>, GDriveError> {
        let deadline = Instant::now() + timeout;
        let base = self
            .redirect_uri
            .strip_suffix("/callback")
            .unwrap_or(&self.redirect_uri);
        let mut attempts = 0usize;

        loop {
            if Instant::now() >= deadline || attempts >= MAX_ACCEPT_ATTEMPTS {
                return Err(GDriveError::OAuthError(
                    "tempo limite aguardando autorização no navegador".to_string(),
                ));
            }
            let mut stream = match self.listener.accept() {
                Ok((s, _peer)) => s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                Err(e) => {
                    return Err(GDriveError::Transport(format!(
                        "falha ao aceitar callback OAuth: {e}"
                    )));
                }
            };
            attempts += 1;

            let _ = stream.set_nonblocking(false);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

            let mut buf = Zeroizing::new(Vec::with_capacity(1024));
            let mut tmp = [0u8; 1024];
            while buf.len() < MAX_HTTP_REQ_BYTES {
                match stream.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => {
                        let take = n.min(MAX_HTTP_REQ_BYTES - buf.len());
                        buf.extend_from_slice(&tmp[..take]);
                        if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            if buf.is_empty() {
                continue;
            }
            let Ok(req_str) = std::str::from_utf8(&buf) else {
                let _ = stream.write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            };
            let Some(request_line) = req_str.lines().next() else {
                continue;
            };
            let mut parts = request_line.split_whitespace();
            let method = parts.next().unwrap_or("");
            let target = parts.next().unwrap_or("");
            if method != "GET" || !target.starts_with('/') {
                let _ = stream.write_all(
                    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }
            // Ignora requisições acessórias do navegador (ex.: /favicon.ico) e caminhos fora de /callback.
            if target != "/callback" && !target.starts_with("/callback?") {
                let _ = stream.write_all(
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                continue;
            }

            let full_url = Zeroizing::new(format!("{base}{target}"));
            let result = validate_callback(config, &full_url, expected_state);

            let response = if result.is_ok() {
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n{SECURITY_HEADERS}\r\n{SUCCESS_HTML}",
                    SUCCESS_HTML.len()
                )
            } else {
                let body = "Falha na autenticacao OAuth.";
                format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\n{SECURITY_HEADERS}\r\n{body}",
                    body.len()
                )
            };
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            return result;
        }
    }
}
