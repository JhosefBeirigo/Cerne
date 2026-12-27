//! Protocolo IPC e núcleo do processo isolado `cerne-indexer-worker`.
//!
//! Executa extração (`extractors`) e sanitização (`epub-sanitize`) fora do processo principal
//! `cerne-desktop`, comunicando-se via frames `[u32 BE len][JSON]` com teto estrito de memória.

use std::fmt;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use extractors::{
    DEFAULT_MAX_ARCHIVE_BYTES, DEFAULT_MAX_ENTRY_BYTES, DEFAULT_MAX_TEXT_BYTES, ExtractLimits,
    extract_docx_text, extract_epub_text_truncating, extract_html_text, extract_odt_text,
    extract_plain_text_truncating, extract_spreadsheet_text,
};
use serde::{Deserialize, Serialize};

/// Tamanho máximo de um único frame IPC (16 MiB).
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
/// Limite padrão de descritores de arquivo abertos do worker Linux.
pub const DEFAULT_WORKER_MAX_NOFILE: u64 = 64;
const READ_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractFormat {
    Plain,
    Html,
    Epub,
    Docx,
    Odt,
    Spreadsheet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum WorkerRequest {
    ExtractFile {
        path: String,
        format: ExtractFormat,
        #[serde(default)]
        max_text_bytes: Option<usize>,
    },
    SanitizeHtml {
        html: String,
    },
    SanitizeCss {
        css: String,
        #[serde(default)]
        stylesheet: bool,
    },
    Shutdown {},
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorkerResponse {
    Extracted {
        text: String,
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

#[derive(Debug)]
pub enum FrameError {
    Eof,
    EmptyFrame,
    FrameTooLarge(usize),
    AllocationFailed,
    Io(std::io::Error),
    Json(serde_json::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Eof => write!(f, "fim de stream IPC"),
            Self::EmptyFrame => write!(f, "frame IPC vazio (comprimento 0)"),
            Self::FrameTooLarge(n) => {
                write!(f, "frame IPC excede {MAX_FRAME_BYTES} B: {n}")
            }
            Self::AllocationFailed => write!(f, "falha ao reservar memória para frame IPC"),
            Self::Io(e) => write!(f, "erro de I/O IPC: {e}"),
            Self::Json(e) => write!(f, "erro de JSON IPC: {e}"),
        }
    }
}

impl std::error::Error for FrameError {}

/// Lê um frame `[u32 BE len][payload JSON]` de forma incremental (sem pré-alocar 16 MiB
/// antes de receber bytes reais) e retentando `EINTR`.
pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> Result<T, FrameError> {
    let mut len_buf = [0u8; 4];
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        match reader.read(&mut len_buf[read_so_far..]) {
            Ok(0) => {
                if read_so_far == 0 {
                    return Err(FrameError::Eof);
                }
                return Err(FrameError::Io(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "cabeçalho de frame truncado",
                )));
            }
            Ok(n) => read_so_far += n,
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(FrameError::Io(e)),
        }
    }

    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    if len > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge(len));
    }

    let mut payload = Vec::new();
    let mut remaining = len;
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    while remaining > 0 {
        let want = remaining.min(chunk.len());
        match reader.read(&mut chunk[..want]) {
            Ok(0) => {
                return Err(FrameError::Io(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "payload de frame truncado",
                )));
            }
            Ok(n) => {
                payload
                    .try_reserve(n)
                    .map_err(|_| FrameError::AllocationFailed)?;
                payload.extend_from_slice(&chunk[..n]);
                remaining -= n;
            }
            Err(ref e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(FrameError::Io(e)),
        }
    }

    serde_json::from_slice(&payload).map_err(FrameError::Json)
}

struct BoundedVecWriter {
    buf: Vec<u8>,
    limit: usize,
    overflowed: bool,
}

impl Write for BoundedVecWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.limit {
            self.overflowed = true;
            return Err(std::io::Error::new(
                ErrorKind::WriteZero,
                "frame excedeu MAX_FRAME_BYTES durante serialização",
            ));
        }
        self.buf
            .try_reserve(data.len())
            .map_err(|_| std::io::Error::new(ErrorKind::OutOfMemory, "oom"))?;
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Serializa com teto estrito `MAX_FRAME_BYTES` (sem alocar além do limite) e escreve o frame.
pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), FrameError> {
    let mut bounded = BoundedVecWriter {
        buf: Vec::new(),
        limit: MAX_FRAME_BYTES,
        overflowed: false,
    };
    if let Err(err) = serde_json::to_writer(&mut bounded, value) {
        if bounded.overflowed {
            return Err(FrameError::FrameTooLarge(MAX_FRAME_BYTES + 1));
        }
        return Err(FrameError::Json(err));
    }
    let len = bounded.buf.len() as u32;
    writer
        .write_all(&len.to_be_bytes())
        .map_err(FrameError::Io)?;
    writer.write_all(&bounded.buf).map_err(FrameError::Io)?;
    writer.flush().map_err(FrameError::Io)?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardeningStatus {
    Applied { nofile_limit: u64 },
    Unsupported,
}

/// Aplica endurecimento de processo no Linux via `rustix` (100% safe, sem `unsafe`) em modo
/// **fail-closed** para controles obrigatórios:
/// - `PR_SET_DUMPABLE = 0` e `RLIMIT_CORE = 0` (sem core dumps / ptrace)
/// - `RLIMIT_NOFILE` reduzido (sem tentar exceder o hard limit herdado)
///
/// Nota arquitetural (Seção 2): `RLIMIT_AS` e `RLIMIT_CPU` NÃO são usados no worker
/// persistente (PDFium PartitionAlloc e cumulatividade por processo); o controle de RSS
/// e tempo por tarefa é feito pelo supervisor via cgroup v2 / watchdog.
#[cfg(target_os = "linux")]
pub fn apply_linux_hardening() -> Result<HardeningStatus, String> {
    use rustix::process::{
        DumpableBehavior, Resource, Rlimit, getrlimit, set_dumpable_behavior, setrlimit,
    };
    set_dumpable_behavior(DumpableBehavior::NotDumpable)
        .map_err(|e| format!("falha em PR_SET_DUMPABLE=0: {e}"))?;
    setrlimit(
        Resource::Core,
        Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    )
    .map_err(|e| format!("falha em RLIMIT_CORE=0: {e}"))?;

    let cur_nofile = getrlimit(Resource::Nofile);
    let target_nofile = cur_nofile
        .maximum
        .map_or(DEFAULT_WORKER_MAX_NOFILE, |m| m.min(DEFAULT_WORKER_MAX_NOFILE));
    setrlimit(
        Resource::Nofile,
        Rlimit {
            current: Some(target_nofile),
            maximum: Some(target_nofile),
        },
    )
    .map_err(|e| format!("falha em RLIMIT_NOFILE={target_nofile}: {e}"))?;
    Ok(HardeningStatus::Applied {
        nofile_limit: target_nofile,
    })
}

#[cfg(not(target_os = "linux"))]
pub fn apply_linux_hardening() -> Result<HardeningStatus, String> {
    Ok(HardeningStatus::Unsupported)
}

fn is_forbidden_virtual_path(path: &Path) -> bool {
    let check = |p: &Path| {
        p.starts_with("/proc") || p.starts_with("/sys") || p.starts_with("/dev")
    };
    if check(path) {
        return true;
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        if check(&canon) {
            return true;
        }
    }
    false
}

fn open_regular_nofollow(
    path: &Path,
    max_file_bytes: u64,
) -> Result<std::fs::File, (&'static str, String)> {
    if !path.is_absolute() {
        return Err(("invalid_path", "caminho deve ser absoluto".to_string()));
    }
    if is_forbidden_virtual_path(path) {
        return Err((
            "forbidden_path",
            "leitura de arquivos virtuais do sistema (/proc, /sys, /dev) é bloqueada".to_string(),
        ));
    }
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW rejeita symlinks; O_NONBLOCK evita bloqueio permanente em FIFOs; O_NOCTTY/O_CLOEXEC endurecem fd.
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC);
    }
    let file = opts.open(path).map_err(|e| {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return ("symlink_rejected", "symlink rejeitado (O_NOFOLLOW)".to_string());
        }
        match e.kind() {
            ErrorKind::NotFound => ("not_found", "arquivo não encontrado".to_string()),
            ErrorKind::PermissionDenied => {
                ("permission_denied", "permissão negada ao abrir arquivo".to_string())
            }
            _ => ("io_error", "não foi possível abrir o arquivo".to_string()),
        }
    })?;
    let meta = file
        .metadata()
        .map_err(|_| ("io_error", "falha ao ler metadados do arquivo".to_string()))?;
    if !meta.is_file() {
        return Err(("invalid_file", "alvo não é um arquivo regular".to_string()));
    }
    if meta.len() > max_file_bytes {
        return Err((
            "file_too_large",
            format!("arquivo excede teto de {max_file_bytes} bytes"),
        ));
    }
    Ok(file)
}

fn read_bounded_file(
    file: std::fs::File,
    max_bytes: u64,
) -> Result<Vec<u8>, (&'static str, String)> {
    let mut raw = Vec::new();
    let cap = max_bytes.saturating_add(1);
    if file.take(cap).read_to_end(&mut raw).is_err() {
        return Err(("io_error", "falha ao ler arquivo".to_string()));
    }
    if raw.len() as u64 > max_bytes {
        return Err((
            "file_too_large",
            format!("arquivo excede teto de {max_bytes} bytes"),
        ));
    }
    Ok(raw)
}

/// Processa uma única requisição `WorkerRequest` de forma isolada e determinística.
pub fn handle_request(req: WorkerRequest) -> WorkerResponse {
    match req {
        WorkerRequest::Shutdown {} => WorkerResponse::Bye,
        WorkerRequest::SanitizeHtml { html } => match epub_sanitize::sanitize_html(&html) {
            Ok(output) => WorkerResponse::Sanitized { output },
            Err(e) => WorkerResponse::Error {
                code: "sanitize_error".to_string(),
                message: e.to_string(),
            },
        },
        WorkerRequest::SanitizeCss { css, stylesheet } => {
            let res = if stylesheet {
                epub_sanitize::sanitize_stylesheet(&css)
            } else {
                epub_sanitize::sanitize_css(&css)
            };
            match res {
                Ok(output) => WorkerResponse::Sanitized { output },
                Err(e) => WorkerResponse::Error {
                    code: "sanitize_error".to_string(),
                    message: e.to_string(),
                },
            }
        }
        WorkerRequest::ExtractFile {
            path,
            format,
            max_text_bytes,
        } => {
            let max_text = max_text_bytes
                .unwrap_or(DEFAULT_MAX_TEXT_BYTES)
                .min(DEFAULT_MAX_TEXT_BYTES);
            let limits = ExtractLimits {
                max_text_bytes: max_text,
                ..ExtractLimits::default()
            };
            let max_file_bytes = match format {
                ExtractFormat::Plain | ExtractFormat::Html => DEFAULT_MAX_ENTRY_BYTES,
                ExtractFormat::Epub
                | ExtractFormat::Docx
                | ExtractFormat::Odt
                | ExtractFormat::Spreadsheet => DEFAULT_MAX_ARCHIVE_BYTES,
            };
            let file = match open_regular_nofollow(Path::new(&path), max_file_bytes) {
                Ok(f) => f,
                Err((code, message)) => {
                    return WorkerResponse::Error {
                        code: code.to_string(),
                        message,
                    };
                }
            };
            match format {
                ExtractFormat::Plain => {
                    let raw = match read_bounded_file(file, DEFAULT_MAX_ENTRY_BYTES) {
                        Ok(r) => r,
                        Err((code, message)) => {
                            return WorkerResponse::Error {
                                code: code.to_string(),
                                message,
                            };
                        }
                    };
                    match extract_plain_text_truncating(&raw, limits) {
                        Ok(res) => WorkerResponse::Extracted {
                            text: res.text,
                            is_truncated: res.is_truncated,
                        },
                        Err(e) => WorkerResponse::Error {
                            code: "extract_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                }
                ExtractFormat::Html => {
                    let raw = match read_bounded_file(file, DEFAULT_MAX_ENTRY_BYTES) {
                        Ok(r) => r,
                        Err((code, message)) => {
                            return WorkerResponse::Error {
                                code: code.to_string(),
                                message,
                            };
                        }
                    };
                    match extract_html_text(&raw, limits) {
                        Ok(text) => WorkerResponse::Extracted {
                            text,
                            is_truncated: false,
                        },
                        Err(e) => WorkerResponse::Error {
                            code: "extract_error".to_string(),
                            message: e.to_string(),
                        },
                    }
                }
                ExtractFormat::Epub => match extract_epub_text_truncating(file, limits) {
                    Ok(res) => WorkerResponse::Extracted {
                        text: res.text,
                        is_truncated: res.is_truncated,
                    },
                    Err(e) => WorkerResponse::Error {
                        code: "extract_error".to_string(),
                        message: e.to_string(),
                    },
                },
                ExtractFormat::Docx => match extract_docx_text(file, limits) {
                    Ok(res) => WorkerResponse::Extracted {
                        text: res.text,
                        is_truncated: res.is_truncated,
                    },
                    Err(e) => WorkerResponse::Error {
                        code: "extract_error".to_string(),
                        message: e.to_string(),
                    },
                },
                ExtractFormat::Odt => match extract_odt_text(file, limits) {
                    Ok(res) => WorkerResponse::Extracted {
                        text: res.text,
                        is_truncated: res.is_truncated,
                    },
                    Err(e) => WorkerResponse::Error {
                        code: "extract_error".to_string(),
                        message: e.to_string(),
                    },
                },
                ExtractFormat::Spreadsheet => match extract_spreadsheet_text(file, limits) {
                    Ok(res) => WorkerResponse::Extracted {
                        text: res.text,
                        is_truncated: res.is_truncated,
                    },
                    Err(e) => WorkerResponse::Error {
                        code: "extract_error".to_string(),
                        message: e.to_string(),
                    },
                },
            }
        }
    }
}

/// Loop principal de atendimento sobre pares genéricos `Read` / `Write`.
pub fn serve_loop<R: Read, W: Write>(reader: &mut R, writer: &mut W) -> Result<(), FrameError> {
    loop {
        let req: WorkerRequest = match read_frame(reader) {
            Ok(r) => r,
            Err(FrameError::Eof) => return Ok(()),
            Err(FrameError::Io(e)) => return Err(FrameError::Io(e)),
            Err(e) => {
                let _ = write_frame(
                    writer,
                    &WorkerResponse::Error {
                        code: "protocol_error".to_string(),
                        message: e.to_string(),
                    },
                );
                return Err(e);
            }
        };
        let is_shutdown = matches!(req, WorkerRequest::Shutdown {});
        let resp = handle_request(req);
        write_frame(writer, &resp)?;
        if is_shutdown {
            return Ok(());
        }
    }
}
