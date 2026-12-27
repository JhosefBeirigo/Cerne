//! Armazenamento seguro de tokens OAuth no Linux com prioridade nativa para **KWallet**
//! (ideal para Arch Linux + Sway sem GNOME Keyring).
//!
//! Ordem de preferência:
//! 1. **KWallet** via `kwallet-query` (`kdewallet`, pasta `Cerne`, entrada `gdrive-oauth-tokens`).
//! 2. Fallback: **FreeDesktop Secret Service** via `secret-tool` (D-Bus `org.freedesktop.secrets`,
//!    ex.: KeePassXC ou ponte Secret Service do KWallet).
//!
//! Invariante: **nunca** grava tokens OAuth em arquivo de texto claro em disco.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use zeroize::Zeroizing;

const KWALLET_WALLET: &str = "kdewallet";
const KWALLET_FOLDER: &str = "Cerne";
const KWALLET_ENTRY: &str = "gdrive-oauth-tokens";

const SECRET_LABEL: &str = "Cerne — Google Drive OAuth";
const SECRET_ATTR_SERVICE: &str = "org.cerne.library";
const SECRET_ATTR_ACCOUNT: &str = "gdrive-oauth";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringBackend {
    KWallet,
    SecretService,
    Unavailable,
}

impl KeyringBackend {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::KWallet => "KWallet (nativo)",
            Self::SecretService => "Secret Service (D-Bus)",
            Self::Unavailable => "Indisponível (instale kwallet ou secret-service)",
        }
    }
}

fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(bin);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn detect_backend() -> (KeyringBackend, Option<PathBuf>) {
    if let Some(p) = find_in_path("kwallet-query") {
        return (KeyringBackend::KWallet, Some(p));
    }
    if let Some(p) = find_in_path("secret-tool") {
        return (KeyringBackend::SecretService, Some(p));
    }
    (KeyringBackend::Unavailable, None)
}

fn kwallet_write(bin: &Path, secret: &str) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args([
            "-w",
            KWALLET_ENTRY,
            "-f",
            KWALLET_FOLDER,
            KWALLET_WALLET,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "falha ao iniciar kwallet-query".to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(secret.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|_| "falha ao gravar segredo no KWallet".to_string())?;
    }
    let status = child
        .wait()
        .map_err(|_| "falha ao aguardar kwallet-query".to_string())?;
    if !status.success() {
        return Err("KWallet recusou a gravação do token (verifique se o wallet está aberto)".to_string());
    }
    Ok(())
}

fn kwallet_read(bin: &Path) -> Result<Option<Zeroizing<String>>, String> {
    let output = Command::new(bin)
        .args([
            "-r",
            KWALLET_ENTRY,
            "-f",
            KWALLET_FOLDER,
            KWALLET_WALLET,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "falha ao consultar kwallet-query".to_string())?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| "conteúdo inválido retornado pelo KWallet".to_string())?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(Zeroizing::new(trimmed.to_string())))
}

fn kwallet_delete(bin: &Path) -> Result<(), String> {
    // Sobrescreve a entrada com vazio para remover o segredo com segurança.
    let _ = kwallet_write(bin, "");
    Ok(())
}

fn secret_tool_write(bin: &Path, secret: &str) -> Result<(), String> {
    let mut child = Command::new(bin)
        .args([
            "store",
            "--label",
            SECRET_LABEL,
            "service",
            SECRET_ATTR_SERVICE,
            "account",
            SECRET_ATTR_ACCOUNT,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "falha ao iniciar secret-tool".to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(secret.as_bytes())
            .and_then(|_| stdin.flush())
            .map_err(|_| "falha ao gravar segredo no Secret Service".to_string())?;
    }
    let status = child
        .wait()
        .map_err(|_| "falha ao aguardar secret-tool".to_string())?;
    if !status.success() {
        return Err("Secret Service recusou a gravação do token".to_string());
    }
    Ok(())
}

fn secret_tool_read(bin: &Path) -> Result<Option<Zeroizing<String>>, String> {
    let output = Command::new(bin)
        .args([
            "lookup",
            "service",
            SECRET_ATTR_SERVICE,
            "account",
            SECRET_ATTR_ACCOUNT,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| "falha ao consultar secret-tool".to_string())?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|_| "conteúdo inválido retornado pelo Secret Service".to_string())?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return Ok(None);
    }
    Ok(Some(Zeroizing::new(trimmed.to_string())))
}

fn secret_tool_delete(bin: &Path) -> Result<(), String> {
    let _ = Command::new(bin)
        .args([
            "clear",
            "service",
            SECRET_ATTR_SERVICE,
            "account",
            SECRET_ATTR_ACCOUNT,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

pub fn store_secret(secret: &str) -> Result<KeyringBackend, String> {
    let (backend, bin) = detect_backend();
    let Some(path) = bin else {
        return Err(
            "nenhum keyring encontrado (instale `kwallet` no Arch Linux para armazenamento nativo)"
                .to_string(),
        );
    };
    match backend {
        KeyringBackend::KWallet => kwallet_write(&path, secret)?,
        KeyringBackend::SecretService => secret_tool_write(&path, secret)?,
        KeyringBackend::Unavailable => unreachable!(),
    }
    Ok(backend)
}

pub fn load_secret() -> Result<Option<Zeroizing<String>>, String> {
    let (backend, bin) = detect_backend();
    let Some(path) = bin else {
        return Ok(None);
    };
    match backend {
        KeyringBackend::KWallet => kwallet_read(&path),
        KeyringBackend::SecretService => secret_tool_read(&path),
        KeyringBackend::Unavailable => Ok(None),
    }
}

pub fn delete_secret() -> Result<(), String> {
    let (backend, bin) = detect_backend();
    let Some(path) = bin else {
        return Ok(());
    };
    match backend {
        KeyringBackend::KWallet => kwallet_delete(&path),
        KeyringBackend::SecretService => secret_tool_delete(&path),
        KeyringBackend::Unavailable => Ok(()),
    }
}
