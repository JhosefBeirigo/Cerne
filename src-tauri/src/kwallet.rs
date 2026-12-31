//! Armazenamento seguro de tokens OAuth no Linux com prioridade nativa para **KWallet**
//! (ideal para Arch Linux + Sway sem GNOME Keyring).
//!
//! Ordem de preferência:
//! 1. **KWallet** via `/usr/bin/kwallet-query` (`kdewallet`, pasta `Cerne`, entrada `gdrive-oauth-tokens`).
//! 2. Fallback: **FreeDesktop Secret Service** via `/usr/bin/secret-tool` (D-Bus `org.freedesktop.secrets`,
//!    ex.: KeePassXC ou ponte Secret Service do KWallet).
//!
//! Invariantes:
//! - Nunca grava tokens OAuth em arquivo de texto claro em disco.
//! - Verifica caminhos absolutos confiáveis (não segue diretórios relativos ou graváveis por terceiros).
//! - Todos os subprocessos rodam com timeout de 15 s e limpeza garantida (`kill` + `wait`).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use zeroize::Zeroizing;

const KWALLET_WALLET: &str = "kdewallet";
const KWALLET_FOLDER: &str = "Cerne";
const KWALLET_ENTRY: &str = "gdrive-oauth-tokens";

const SECRET_LABEL: &str = "Cerne — Google Drive OAuth";
const SECRET_ATTR_SERVICE: &str = "org.cerne.library";
const SECRET_ATTR_ACCOUNT: &str = "gdrive-oauth";

const KEYRING_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_SECRET_BYTES: usize = 64 * 1024; // 64 KiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyringBackend {
    KWallet,
    SecretService,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    AndroidKeystore,
    Unavailable,
}

impl KeyringBackend {
    pub fn as_label(self) -> &'static str {
        match self {
            Self::KWallet => "KWallet (nativo)",
            Self::SecretService => "Secret Service (D-Bus)",
            Self::AndroidKeystore => "Android Keystore (AES-256-GCM)",
            Self::Unavailable => "Indisponível (instale kwallet ou secret-service)",
        }
    }

    pub fn is_available(self) -> bool {
        self != Self::Unavailable
    }
}

fn is_safe_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let mode = meta.permissions().mode();
        // Exige ownership root, bit de execução e rejeita binários graváveis por grupo/outros.
        if meta.uid() != 0 || (mode & 0o111) == 0 || (mode & 0o022) != 0 {
            return false;
        }
    }
    true
}

fn find_trusted_bin(name: &str) -> Option<PathBuf> {
    for prefix in ["/usr/bin", "/usr/local/bin", "/bin"] {
        let candidate = Path::new(prefix).join(name);
        if is_safe_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

pub fn detect_backend() -> (KeyringBackend, Option<PathBuf>) {
    #[cfg(target_os = "android")]
    {
        if crate::android_bridge::is_ready() {
            return (KeyringBackend::AndroidKeystore, None);
        }
        return (KeyringBackend::Unavailable, None);
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Some(p) = find_trusted_bin("kwallet-query") {
            return (KeyringBackend::KWallet, Some(p));
        }
        if let Some(p) = find_trusted_bin("secret-tool") {
            return (KeyringBackend::SecretService, Some(p));
        }
        (KeyringBackend::Unavailable, None)
    }
}

fn run_with_timeout(
    bin: &Path,
    args: &[&str],
    stdin_data: Option<&str>,
) -> Result<(bool, Zeroizing<Vec<u8>>), String> {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(if stdin_data.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd
        .spawn()
        .map_err(|_| "falha ao executar utilitário do keyring".to_string())?;

    let stdin_payload = stdin_data.map(|s| Zeroizing::new(s.as_bytes().to_vec()));
    let mut stdin_pipe = child.stdin.take();
    let mut stdout_pipe = child.stdout.take();

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let write_ok = match (stdin_pipe.take(), stdin_payload) {
            (Some(mut s), Some(data)) => s.write_all(&data).and_then(|_| s.flush()).is_ok(),
            _ => true,
        };
        let mut out = Zeroizing::new(Vec::new());
        let read_ok = match stdout_pipe.take() {
            Some(s) => s
                .take(MAX_SECRET_BYTES as u64 + 1)
                .read_to_end(&mut out)
                .is_ok(),
            None => true,
        };
        let _ = tx.send((write_ok && read_ok, out));
    });

    let (io_ok, out) = match rx.recv_timeout(KEYRING_TIMEOUT) {
        Ok(res) => res,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "timeout aguardando resposta do keyring (verifique se o wallet está desbloqueado)"
                    .to_string(),
            );
        }
    };
    let status = child
        .wait()
        .map_err(|_| "falha ao aguardar utilitário do keyring".to_string())?;
    if !io_ok || out.len() > MAX_SECRET_BYTES {
        return Err("falha de I/O ao comunicar com o keyring".to_string());
    }
    Ok((status.success(), out))
}

pub fn store_secret(secret: &str) -> Result<KeyringBackend, String> {
    store_named_secret_labeled(KWALLET_ENTRY, SECRET_ATTR_ACCOUNT, SECRET_LABEL, secret)
}

pub fn load_secret() -> Result<Option<Zeroizing<String>>, String> {
    load_named_secret(KWALLET_ENTRY, SECRET_ATTR_ACCOUNT)
}

pub fn delete_secret() -> Result<(), String> {
    delete_named_secret(KWALLET_ENTRY, SECRET_ATTR_ACCOUNT)
}

pub fn store_named_secret_labeled(
    kwallet_entry: &str,
    secret_account: &str,
    label: &str,
    secret: &str,
) -> Result<KeyringBackend, String> {
    #[cfg(target_os = "android")]
    {
        let _ = (secret_account, label);
        crate::android_bridge::store_secret(kwallet_entry, secret)?;
        return Ok(KeyringBackend::AndroidKeystore);
    }
    #[cfg(not(target_os = "android"))]
    {
        let (backend, bin) = detect_backend();
        let Some(path) = bin else {
            return Err(
            "nenhum keyring encontrado (instale `kwallet` no Arch Linux para armazenamento nativo)"
                .to_string(),
        );
        };
        match backend {
            KeyringBackend::KWallet => {
                let (ok, _) = run_with_timeout(
                    &path,
                    &["-w", kwallet_entry, "-f", KWALLET_FOLDER, KWALLET_WALLET],
                    Some(secret),
                )?;
                if !ok {
                    // Fallback em runtime: se o daemon KWallet estiver offline mas Secret Service estiver disponível.
                    if let Some(st) = find_trusted_bin("secret-tool") {
                        let (st_ok, _) = run_with_timeout(
                            &st,
                            &[
                                "store",
                                "--label",
                                label,
                                "service",
                                SECRET_ATTR_SERVICE,
                                "account",
                                secret_account,
                            ],
                            Some(secret),
                        )?;
                        if st_ok {
                            return Ok(KeyringBackend::SecretService);
                        }
                    }
                    return Err(
                    "KWallet recusou a gravação (verifique se o wallet está aberto e a pasta 'Cerne' existe)"
                        .to_string(),
                );
                }
            }
            KeyringBackend::SecretService => {
                let (ok, _) = run_with_timeout(
                    &path,
                    &[
                        "store",
                        "--label",
                        label,
                        "service",
                        SECRET_ATTR_SERVICE,
                        "account",
                        secret_account,
                    ],
                    Some(secret),
                )?;
                if !ok {
                    return Err("Secret Service recusou a gravação da credencial".to_string());
                }
            }
            KeyringBackend::AndroidKeystore | KeyringBackend::Unavailable => unreachable!(),
        }
        Ok(backend)
    }
}

pub fn load_named_secret(
    kwallet_entry: &str,
    secret_account: &str,
) -> Result<Option<Zeroizing<String>>, String> {
    #[cfg(target_os = "android")]
    {
        let _ = secret_account;
        return crate::android_bridge::load_secret(kwallet_entry);
    }
    #[cfg(not(target_os = "android"))]
    {
        let (backend, bin) = detect_backend();
        let Some(path) = bin else {
            return Ok(None);
        };
        let (ok, mut out) = match backend {
            KeyringBackend::KWallet => {
                let kw_res = run_with_timeout(
                    &path,
                    &["-r", kwallet_entry, "-f", KWALLET_FOLDER, KWALLET_WALLET],
                    None,
                )?;
                let has_nonempty_kw = kw_res.0
                    && kw_res
                        .1
                        .iter()
                        .any(|b| !matches!(b, b'\r' | b'\n' | b' ' | b'\t'));
                if has_nonempty_kw {
                    kw_res
                } else if let Some(st) = find_trusted_bin("secret-tool") {
                    run_with_timeout(
                        &st,
                        &[
                            "lookup",
                            "service",
                            SECRET_ATTR_SERVICE,
                            "account",
                            secret_account,
                        ],
                        None,
                    )?
                } else {
                    kw_res
                }
            }
            KeyringBackend::SecretService => run_with_timeout(
                &path,
                &[
                    "lookup",
                    "service",
                    SECRET_ATTR_SERVICE,
                    "account",
                    secret_account,
                ],
                None,
            )?,
            KeyringBackend::AndroidKeystore | KeyringBackend::Unavailable => return Ok(None),
        };
        if !ok {
            return Ok(None);
        }
        let raw_bytes = std::mem::take(&mut *out);
        let mut text = String::from_utf8(raw_bytes).map_err(|e| {
            let mut bad = e.into_bytes();
            zeroize::Zeroize::zeroize(&mut bad);
            "conteúdo inválido retornado pelo keyring".to_string()
        })?;
        while text.ends_with(['\r', '\n']) {
            text.pop();
        }
        if text.is_empty() {
            return Ok(None);
        }
        Ok(Some(Zeroizing::new(text)))
    }
}

pub fn delete_named_secret(kwallet_entry: &str, secret_account: &str) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let _ = secret_account;
        return crate::android_bridge::delete_secret(kwallet_entry);
    }
    #[cfg(not(target_os = "android"))]
    {
        let (active, _) = detect_backend();
        let mut active_err: Option<String> = None;
        if let Some(kw) = find_trusted_bin("kwallet-query") {
            let res = run_with_timeout(
                &kw,
                &["-w", kwallet_entry, "-f", KWALLET_FOLDER, KWALLET_WALLET],
                Some(""),
            );
            match res {
                Ok((true, _)) => {}
                Ok((false, _)) if active == KeyringBackend::KWallet => {
                    active_err = Some(
                    "KWallet recusou a remoção da credencial (verifique se o wallet está aberto)"
                        .to_string(),
                );
                }
                Err(e) if active == KeyringBackend::KWallet => active_err = Some(e),
                _ => {}
            }
        }
        let mut st_ok = false;
        if let Some(st) = find_trusted_bin("secret-tool") {
            let res = run_with_timeout(
                &st,
                &[
                    "clear",
                    "service",
                    SECRET_ATTR_SERVICE,
                    "account",
                    secret_account,
                ],
                None,
            );
            match res {
                Ok((true, _)) => st_ok = true,
                Ok((false, _)) if active == KeyringBackend::SecretService => {
                    active_err = Some("Secret Service recusou a remoção da credencial".to_string());
                }
                Err(e) if active == KeyringBackend::SecretService => active_err = Some(e),
                _ => {}
            }
        }
        if st_ok {
            return Ok(());
        }
        match active_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}
