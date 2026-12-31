//! Comandos nativos de renderização e extração de capas de PDF (MuPDF / Poppler no Linux;
//! PdfRenderer nativo via `android_bridge` no Android).

#[cfg(target_os = "linux")]
use std::fs;
#[cfg(target_os = "linux")]
use std::io::Read;
#[cfg(target_os = "linux")]
use std::path::Path;

#[cfg(target_os = "linux")]
use base64::Engine as _;
use core_domain::validate_entity_id;
use tauri::State;

#[cfg(target_os = "android")]
use crate::android_bridge;
use crate::{AppState, safe_cover_file_path, safe_local_file_path};
#[cfg(target_os = "linux")]
use crate::{random_hex_id, read_file_bounded, write_private_file_atomic};

#[tauri::command]
pub async fn extract_pdf_cover_native(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Option<String>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;
    let cover_path = safe_cover_file_path(&state.data_dir, &file_id)?;

    tauri::async_runtime::spawn_blocking(move || -> Result<Option<String>, String> {
        #[cfg(target_os = "linux")]
        {
            if !Path::new("/usr/bin/pdftoppm").is_file() {
                return Ok(None);
            }
            let nonce = random_hex_id(6).unwrap_or_else(|_| "0".to_string());
            let tmp_prefix = cover_path.with_extension(format!("tmp_cov_{nonce}"));
            let mut cmd = std::process::Command::new("/usr/bin/pdftoppm");
            cmd.args([
                "-png",
                "-f",
                "1",
                "-l",
                "1",
                "-singlefile",
                "-scale-to",
                "360",
            ])
            .arg(&pdf_path)
            .arg(&tmp_prefix);
            let ok =
                run_cmd_timeout_bounded(&mut cmd, std::time::Duration::from_secs(20), 64 * 1024)
                    .is_some();
            let generated_png = tmp_prefix.with_extension("png");
            if !ok || !generated_png.is_file() {
                let _ = fs::remove_file(&generated_png);
                return Ok(None);
            }
            let png_bytes = read_file_bounded(&generated_png, 3 * 1024 * 1024);
            let _ = fs::remove_file(&generated_png);
            let Ok(bytes) = png_bytes else {
                return Ok(None);
            };
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let data_url = format!("data:image/png;base64,{b64}");
            let _ = write_private_file_atomic(&cover_path, data_url.as_bytes());
            Ok(Some(data_url))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pdf_path, cover_path);
            Ok(None)
        }
    })
    .await
    .map_err(|_| "falha ao extrair capa PDF nativa".to_string())?
}

#[cfg(target_os = "linux")]
fn run_cmd_timeout_bounded(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
    max_stdout: usize,
) -> Option<Vec<u8>> {
    static PDF_SEM: std::sync::OnceLock<(std::sync::Mutex<usize>, std::sync::Condvar)> =
        std::sync::OnceLock::new();
    const MAX_SLOTS: usize = 2;
    let (lock, cvar) =
        PDF_SEM.get_or_init(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()));
    let mut active = lock.lock().ok()?;
    while *active >= MAX_SLOTS {
        active = cvar.wait(active).ok()?;
    }
    *active += 1;
    drop(active);

    struct SlotGuard<'a>(&'a std::sync::Mutex<usize>, &'a std::sync::Condvar);
    impl Drop for SlotGuard<'_> {
        fn drop(&mut self) {
            if let Ok(mut n) = self.0.lock() {
                *n = n.saturating_sub(1);
                self.1.notify_one();
            }
        }
    }
    let _guard = SlotGuard(lock, cvar);

    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout_pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || -> Option<Vec<u8>> {
        let mut buf = Vec::new();
        stdout_pipe
            .by_ref()
            .take(max_stdout as u64 + 1)
            .read_to_end(&mut buf)
            .ok()?;
        if buf.len() > max_stdout {
            return None;
        }
        Some(buf)
    });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let bytes = reader.join().ok().flatten()?;
    if matches!(status, Some(s) if s.success()) {
        Some(bytes)
    } else {
        None
    }
}

#[tauri::command]
pub async fn pdf_page_count(
    state: State<'_, AppState>,
    file_id: String,
) -> Result<Option<u32>, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;

    tauri::async_runtime::spawn_blocking(move || -> Result<Option<u32>, String> {
        #[cfg(target_os = "linux")]
        {
            let timeout = std::time::Duration::from_secs(15);
            const MAX_META_BYTES: usize = 64 * 1024;
            if Path::new("/usr/bin/mutool").is_file() {
                if let Some(pdf_str) = pdf_path.to_str() {
                    let mut cmd = std::process::Command::new("/usr/bin/mutool");
                    cmd.args(["show", pdf_str, "trailer/Root/Pages/Count"]);
                    if let Some(stdout) = run_cmd_timeout_bounded(&mut cmd, timeout, MAX_META_BYTES)
                    {
                        if let Ok(n) = String::from_utf8_lossy(&stdout).trim().parse::<u32>() {
                            if n > 0 {
                                return Ok(Some(n));
                            }
                        }
                    }
                }
            }
            if Path::new("/usr/bin/pdfinfo").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/pdfinfo");
                cmd.arg(&pdf_path);
                if let Some(stdout) = run_cmd_timeout_bounded(&mut cmd, timeout, MAX_META_BYTES) {
                    for line in String::from_utf8_lossy(&stdout).lines() {
                        if let Some(rest) = line.strip_prefix("Pages:") {
                            if let Ok(n) = rest.trim().parse::<u32>() {
                                if n > 0 {
                                    return Ok(Some(n));
                                }
                            }
                        }
                    }
                }
            }
            Ok(None)
        }
        #[cfg(target_os = "android")]
        {
            return android_bridge::pdf_page_count(&pdf_path.to_string_lossy());
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = pdf_path;
            Ok(None)
        }
    })
    .await
    .map_err(|_| "falha ao contar páginas do PDF".to_string())?
}

/// Renderiza uma única página PDF nativamente em PNG via IPC binário (`tauri::ipc::Response`).
#[tauri::command]
pub async fn render_pdf_page(
    state: State<'_, AppState>,
    file_id: String,
    page: u32,
    dpi: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    validate_entity_id(&file_id).map_err(|_| "identificador de documento inválido".to_string())?;
    let safe_page = page.max(1);
    let safe_dpi = dpi.unwrap_or(130).clamp(72, 220);

    let active = {
        let db = state
            .db
            .lock()
            .map_err(|_| "erro de lock no banco".to_string())?;
        db.has_active_file(&file_id)
            .map_err(|_| "falha ao consultar documento".to_string())?
    };
    if !active {
        return Err("documento não encontrado".to_string());
    }
    let pdf_path = safe_local_file_path(&state.data_dir, &file_id)?;

    let png_bytes = tauri::async_runtime::spawn_blocking(move || -> Result<Vec<u8>, String> {
        #[cfg(target_os = "linux")]
        {
            let page_str = safe_page.to_string();
            let dpi_str = safe_dpi.to_string();
            let timeout = std::time::Duration::from_secs(20);
            const MAX_RENDERED_PAGE_BYTES: usize = 16 * 1024 * 1024;

            if Path::new("/usr/bin/mutool").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/mutool");
                cmd.args(["draw", "-q", "-F", "png", "-r", &dpi_str, "-o", "-"])
                    .arg(&pdf_path)
                    .arg(&page_str);
                if let Some(stdout) =
                    run_cmd_timeout_bounded(&mut cmd, timeout, MAX_RENDERED_PAGE_BYTES)
                {
                    if !stdout.is_empty() {
                        return Ok(stdout);
                    }
                }
            }

            if Path::new("/usr/bin/pdftoppm").is_file() {
                let mut cmd = std::process::Command::new("/usr/bin/pdftoppm");
                cmd.args([
                    "-png",
                    "-r",
                    &dpi_str,
                    "-f",
                    &page_str,
                    "-l",
                    &page_str,
                    "-singlefile",
                ])
                .arg(&pdf_path);
                if let Some(stdout) =
                    run_cmd_timeout_bounded(&mut cmd, timeout, MAX_RENDERED_PAGE_BYTES)
                {
                    if !stdout.is_empty() {
                        return Ok(stdout);
                    }
                }
            }

            Err("nenhum renderizador PDF nativo disponível (instale `mupdf-tools`)".to_string())
        }
        #[cfg(target_os = "android")]
        {
            return android_bridge::render_pdf_page(
                &pdf_path.to_string_lossy(),
                safe_page,
                safe_dpi,
            );
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        {
            let _ = (pdf_path, safe_page, safe_dpi);
            Err("renderização PDF nativa disponível apenas no Linux/Android".to_string())
        }
    })
    .await
    .map_err(|_| "falha na tarefa de renderização PDF".to_string())??;

    Ok(tauri::ipc::Response::new(png_bytes))
}
