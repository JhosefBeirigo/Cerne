//! Servidor loopback OAuth 2.0 temporário (`127.0.0.1:0`, RFC 8252 §7.3).
//!
//! Escuta apenas em `127.0.0.1` numa porta efêmera, aceita uma única requisição GET `/callback?...`,
//! responde com página HTML limpa de confirmação e valida o `state` em tempo constante.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::GDriveError;
use crate::oauth::{OAuthConfig, validate_callback};

const MAX_HTTP_REQ_BYTES: usize = 8 * 1024;
const SUCCESS_HTML: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Cerne</title></head><body style=\"font-family:system-ui;padding:2rem;text-align:center\"><h2>Conexão concluída</h2><p>Você já pode fechar esta aba e voltar ao Cerne.</p></body></html>";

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

    /// Aguarda uma única requisição de callback até `timeout`, responde HTML e valida `state`/`code`.
    pub fn wait_for_code(
        self,
        config: &OAuthConfig,
        expected_state: &str,
        timeout: Duration,
    ) -> Result<Zeroizing<String>, GDriveError> {
        let deadline = Instant::now() + timeout;
        let mut stream = loop {
            match self.listener.accept() {
                Ok((s, _peer)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(GDriveError::OAuthError(
                            "tempo limite aguardando autorização no navegador".to_string(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    return Err(GDriveError::Transport(format!(
                        "falha ao aceitar callback OAuth: {e}"
                    )));
                }
            }
        };

        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

        let mut buf = vec![0u8; MAX_HTTP_REQ_BYTES];
        let n = stream
            .read(&mut buf)
            .map_err(|_| GDriveError::OAuthError("falha ao ler callback HTTP".to_string()))?;
        let req_str = std::str::from_utf8(&buf[..n])
            .map_err(|_| GDriveError::OAuthError("requisição callback não é UTF-8".to_string()))?;
        let request_line = req_str
            .lines()
            .next()
            .ok_or_else(|| GDriveError::OAuthError("linha HTTP vazia no callback".to_string()))?;
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("");
        if method != "GET" || !target.starts_with('/') {
            let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
            return Err(GDriveError::OAuthError("método ou alvo HTTP inválido no callback".to_string()));
        }

        let base = self
            .redirect_uri
            .strip_suffix("/callback")
            .unwrap_or(&self.redirect_uri);
        let full_url = format!("{base}{target}");
        let result = validate_callback(config, &full_url, expected_state);

        let response = if result.is_ok() {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{SUCCESS_HTML}",
                SUCCESS_HTML.len()
            )
        } else {
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\nFalha na autenticacao OAuth."
                .to_string()
        };
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        result
    }
}
