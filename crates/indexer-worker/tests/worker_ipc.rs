use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use indexer_worker::{
    ExtractFormat, FrameError, MAX_FRAME_BYTES, WorkerRequest, WorkerResponse, handle_request,
    read_frame, write_frame,
};
use zip::write::SimpleFileOptions;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempFileGuard(PathBuf);

impl TempFileGuard {
    fn new(name: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        Self(std::env::temp_dir().join(format!("cerne-worker-{pid}-{seq}-{name}")))
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn framed_protocol_edge_cases_and_path_hardening() {
    // Frame vazio (len == 0) retorna EmptyFrame
    let mut empty = Cursor::new(0u32.to_be_bytes().to_vec());
    let res: Result<WorkerRequest, FrameError> = read_frame(&mut empty);
    assert!(matches!(res, Err(FrameError::EmptyFrame)));

    // Frame acima do limite falha antes de alocar
    let too_big = ((MAX_FRAME_BYTES as u32) + 1).to_be_bytes();
    let mut cur = Cursor::new(too_big.to_vec());
    let res: Result<WorkerRequest, FrameError> = read_frame(&mut cur);
    assert!(matches!(res, Err(FrameError::FrameTooLarge(_))));

    // Cabeçalho truncado (2 bytes) retorna Io(UnexpectedEof)
    let mut partial_hdr = Cursor::new(vec![0u8, 1u8]);
    let res: Result<WorkerRequest, FrameError> = read_frame(&mut partial_hdr);
    assert!(matches!(res, Err(FrameError::Io(_))));

    // Campo JSON desconhecido rejeitado por deny_unknown_fields
    let bad_json = br#"{"op":"shutdown","extra":123}"#;
    let mut framed = Vec::new();
    framed.extend_from_slice(&(bad_json.len() as u32).to_be_bytes());
    framed.extend_from_slice(bad_json);
    let mut bad_cur = Cursor::new(framed);
    let res: Result<WorkerRequest, FrameError> = read_frame(&mut bad_cur);
    assert!(matches!(res, Err(FrameError::Json(_))));

    // Caminho relativo rejeitado
    let resp = handle_request(WorkerRequest::ExtractFile {
        path: "relative/file.txt".to_string(),
        format: ExtractFormat::Plain,
        max_text_bytes: None,
    });
    assert!(matches!(resp, WorkerResponse::Error { ref code, .. } if code == "invalid_path"));

    // Caminho virtual (/proc/self/environ) bloqueado
    let proc_resp = handle_request(WorkerRequest::ExtractFile {
        path: "/proc/self/environ".to_string(),
        format: ExtractFormat::Plain,
        max_text_bytes: None,
    });
    assert!(
        matches!(proc_resp, WorkerResponse::Error { ref code, .. } if code == "forbidden_path")
    );

    // Amplificação <head/> repetido injeta CSP apenas 1 vez
    let repeated_heads = "<head/>".repeat(100);
    let san = handle_request(WorkerRequest::SanitizeHtml {
        html: repeated_heads,
    });
    match san {
        WorkerResponse::Sanitized { output } => {
            assert_eq!(output.matches("Content-Security-Policy").count(), 1);
        }
        other => panic!("esperado Sanitized, obtido {other:?}"),
    }

    // SanitizeCss inline e stylesheet
    let css_resp = handle_request(WorkerRequest::SanitizeCss {
        css: "p { color: red; background: url(http://evil); }".to_string(),
        stylesheet: true,
    });
    match css_resp {
        WorkerResponse::Sanitized { output } => {
            assert!(output.contains("color: red;"));
            assert!(!output.contains("url("));
        }
        other => panic!("esperado Sanitized, obtido {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn worker_rejects_symlink_with_eloop_code() {
    let real_file = TempFileGuard::new("real.txt");
    let link_file = TempFileGuard::new("link.txt");
    std::fs::write(&real_file.0, b"segredo").unwrap();
    std::os::unix::fs::symlink(&real_file.0, &link_file.0).unwrap();

    let resp = handle_request(WorkerRequest::ExtractFile {
        path: link_file.0.to_string_lossy().into_owned(),
        format: ExtractFormat::Plain,
        max_text_bytes: None,
    });
    assert!(matches!(resp, WorkerResponse::Error { ref code, .. } if code == "symlink_rejected"));
}

#[test]
fn child_process_extracts_epub_plain_sanitizes_and_shuts_down_cleanly() {
    let epub_path = TempFileGuard::new("sample.epub");
    let txt_path = TempFileGuard::new("note.txt");
    std::fs::write(&txt_path.0, "Olá mundo Cerne".as_bytes()).unwrap();
    {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            zip.start_file("mimetype", opts).unwrap();
            zip.write_all(b"application/epub+zip").unwrap();
            zip.start_file("OEBPS/ch1.xhtml", opts).unwrap();
            zip.write_all(
                b"<html><body><h1>Ol&aacute;</h1><script>xss()</script><p>Cerne</p></body></html>",
            )
            .unwrap();
            zip.finish().unwrap();
        }
        std::fs::write(&epub_path.0, buf.into_inner()).unwrap();
    }

    let mut child = Command::new(env!("CARGO_BIN_EXE_cerne-indexer-worker"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn cerne-indexer-worker");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();

    // 1. Extração EPUB no processo isolado
    write_frame(
        &mut stdin,
        &WorkerRequest::ExtractFile {
            path: epub_path.0.to_string_lossy().into_owned(),
            format: ExtractFormat::Epub,
            max_text_bytes: Some(1024),
        },
    )
    .unwrap();
    let r1: WorkerResponse = read_frame(&mut stdout).unwrap();
    assert_eq!(
        r1,
        WorkerResponse::Extracted {
            text: "Olá Cerne".to_string(),
            is_truncated: false,
        }
    );

    // 2. Extração Plain no processo isolado com truncamento
    write_frame(
        &mut stdin,
        &WorkerRequest::ExtractFile {
            path: txt_path.0.to_string_lossy().into_owned(),
            format: ExtractFormat::Plain,
            max_text_bytes: Some(5),
        },
    )
    .unwrap();
    let r_plain: WorkerResponse = read_frame(&mut stdout).unwrap();
    assert_eq!(
        r_plain,
        WorkerResponse::Extracted {
            text: "Olá ".to_string(),
            is_truncated: true,
        }
    );

    // 3. Sanitização HTML no processo isolado
    write_frame(
        &mut stdin,
        &WorkerRequest::SanitizeHtml {
            html: "<head></head><p onclick='x()'>Seguro</p><script>bad()</script>".to_string(),
        },
    )
    .unwrap();
    let r2: WorkerResponse = read_frame(&mut stdout).unwrap();
    match r2 {
        WorkerResponse::Sanitized { output } => {
            assert!(output.contains("Seguro"));
            assert!(output.contains("Content-Security-Policy"));
            assert!(output.contains("script-src 'none'"));
            assert!(!output.contains("<script"));
            assert!(!output.contains("onclick"));
        }
        other => panic!("esperado Sanitized, obtido {other:?}"),
    }

    // 4. Shutdown limpo
    write_frame(&mut stdin, &WorkerRequest::Shutdown {}).unwrap();
    let r3: WorkerResponse = read_frame(&mut stdout).unwrap();
    assert_eq!(r3, WorkerResponse::Bye);

    let status = child.wait().unwrap();
    assert!(status.success());
}
