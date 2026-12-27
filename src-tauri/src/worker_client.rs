//! Cliente IPC supervisionado para o processo isolado `cerne-indexer-worker`.
//!
//! Mantém isolamento estrito de dependências: `cerne-desktop` NÃO depende em tempo de compilação
//! de `indexer-worker`, `extractors` ou `epub-sanitize`. Toda comunicação ocorre por frames
//! `[u32 BE len][JSON]` com timeout rígido, `env_clear()` e `kill()` garantido em caso de trava.

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const MAX_IPC_FRAME_BYTES: usize = 16 * 1024 * 1024;
const READ_CHUNK_BYTES: usize = 64 * 1024;
const WORKER_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum WorkerReq<'a> {
    ExtractFile {
        path: &'a str,
        format: &'a str,
        max_text_bytes: usize,
    },
    SanitizeHtml {
        html: &'a str,
    },
    Shutdown {},
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum WorkerResp {
    Extracted {
        text: String,
        #[allow(dead_code)]
        is_truncated: bool,
    },
    Sanitized {
        output: String,
    },
    Bye,
    Error {
        code: String,
        message: String,
    },
}

fn is_safe_worker_binary(p: &Path) -> bool {
    if !p.is_absolute() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(p) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if meta.permissions().mode() & 0o022 != 0 {
            return false;
        }
        let bin_uid = meta.uid();
        if bin_uid != 0 {
            let self_uid = std::fs::symlink_metadata("/proc/self")
                .map(|m| m.uid())
                .unwrap_or(u32::MAX);
            if bin_uid != self_uid {
                return false;
            }
        }
    }
    true
}

fn find_worker_binary() -> Option<PathBuf> {
    if let Some(env_path) = std::env::var_os("CERNE_WORKER_BIN") {
        let p = PathBuf::from(env_path);
        if is_safe_worker_binary(&p) {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("cerne-indexer-worker");
            if is_safe_worker_binary(&sibling) {
                return Some(sibling);
            }
        }
    }
    None
}

fn write_framed<W: Write, T: Serialize>(w: &mut W, msg: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(msg).map_err(|_| "falha ao serializar requisição IPC")?;
    if payload.len() > MAX_IPC_FRAME_BYTES {
        return Err("requisição IPC excede 16 MiB".to_string());
    }
    let len = (payload.len() as u32).to_be_bytes();
    w.write_all(&len)
        .and_then(|_| w.write_all(&payload))
        .and_then(|_| w.flush())
        .map_err(|_| "falha ao enviar frame ao worker isolado".to_string())
}

fn read_framed<R: Read>(r: &mut R) -> Result<WorkerResp, String> {
    let mut len_buf = [0u8; 4];
    let mut got = 0usize;
    while got < 4 {
        match r.read(&mut len_buf[got..]) {
            Ok(0) => return Err("worker encerrou antes de responder".to_string()),
            Ok(n) => got += n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err("falha ao ler cabeçalho do worker".to_string()),
        }
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_IPC_FRAME_BYTES {
        return Err("frame de resposta do worker inválido".to_string());
    }
    let mut payload = Vec::new();
    let mut remaining = len;
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while remaining > 0 {
        let want = remaining.min(chunk.len());
        match r.read(&mut chunk[..want]) {
            Ok(0) => return Err("resposta truncada do worker".to_string()),
            Ok(n) => {
                payload
                    .try_reserve(n)
                    .map_err(|_| "memória insuficiente para resposta do worker".to_string())?;
                payload.extend_from_slice(&chunk[..n]);
                remaining -= n;
            }
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return Err("falha ao ler payload do worker".to_string()),
        }
    }
    serde_json::from_slice(&payload).map_err(|_| "JSON inválido do worker".to_string())
}

fn run_single_request(req: &WorkerReq<'_>) -> Result<WorkerResp, String> {
    let bin = find_worker_binary()
        .ok_or_else(|| "binário cerne-indexer-worker não encontrado".to_string())?;
    let mut cmd = Command::new(bin);
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|_| "falha ao iniciar cerne-indexer-worker".to_string())?;

    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "stdin do worker indisponível".to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "stdout do worker indisponível".to_string())?;

    let serialized_req =
        serde_json::to_vec(req).map_err(|_| "falha ao serializar requisição".to_string())?;
    if serialized_req.len() > MAX_IPC_FRAME_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return Err("requisição IPC excede 16 MiB".to_string());
    }

    // Executa I/O em thread dedicada com watchdog de tempo limite (WORKER_TIMEOUT).
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let res = (|| {
            let len = (serialized_req.len() as u32).to_be_bytes();
            stdin
                .write_all(&len)
                .and_then(|_| stdin.write_all(&serialized_req))
                .and_then(|_| stdin.flush())
                .map_err(|_| "falha ao enviar frame ao worker".to_string())?;
            let resp = read_framed(&mut stdout)?;
            let _ = write_framed(&mut stdin, &WorkerReq::Shutdown {});
            Ok(resp)
        })();
        let _ = tx.send(res);
    });

    let outcome = match rx.recv_timeout(WORKER_TIMEOUT) {
        Ok(res) => res,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timeout aguardando cerne-indexer-worker".to_string());
        }
    };

    // Tenta encerramento limpo quando houve resposta válida; força kill apenas se necessário.
    if outcome.is_ok() {
        if let Ok(None) = child.try_wait() {
            std::thread::sleep(Duration::from_millis(15));
            if let Ok(None) = child.try_wait() {
                let _ = child.kill();
            }
        }
    } else {
        let _ = child.kill();
    }
    let _ = child.wait();
    outcome
}

/// Extrai texto de um arquivo local em processo isolado (`plain`, `html`, `epub`).
pub fn extract_file_isolated(
    path: &Path,
    format: &str,
    max_text_bytes: usize,
) -> Result<String, String> {
    let path_str = path
        .to_str()
        .ok_or_else(|| "caminho de arquivo não é UTF-8".to_string())?;
    match run_single_request(&WorkerReq::ExtractFile {
        path: path_str,
        format,
        max_text_bytes,
    })? {
        WorkerResp::Extracted { text, .. } => Ok(text),
        WorkerResp::Error { code, message } => Err(format!("{code}: {message}")),
        _ => Err("resposta inesperada do worker".to_string()),
    }
}

/// Sanitiza HTML/XHTML de capítulos EPUB no processo isolado.
pub fn sanitize_html_isolated(html: &str) -> Result<String, String> {
    match run_single_request(&WorkerReq::SanitizeHtml { html })? {
        WorkerResp::Sanitized { output } => Ok(output),
        WorkerResp::Error { code, message } => Err(format!("{code}: {message}")),
        _ => Err("resposta inesperada do worker".to_string()),
    }
}
