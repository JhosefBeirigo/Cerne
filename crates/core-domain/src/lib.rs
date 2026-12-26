//! Entidades fundamentais, HLC e regras puras de domínio do Cerne.
//! Este crate não tem dependências de I/O, rede ou UI.

use std::fmt;

/// Identificador de dispositivo no Cofre (16 bytes aleatórios; nunca o `device_id` público).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VaultDeviceId(pub [u8; 16]);

/// Hybrid Logical Clock com ordenação lexicográfica total.
///
/// Regra: o clamp de +24 h aplica-se exclusivamente ao avançar o relógio local,
/// nunca durante a comparação de entradas já gravadas (preserva convergência no merge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hlc {
    pub wall_ms: u64,
    pub counter: u32,
    pub node: [u8; 16],
}

impl Hlc {
    pub const MAX_FUTURE_DRIFT_MS: u64 = 24 * 60 * 60 * 1000;

    /// Avança o relógio local para um novo evento.
    pub fn tick(&self, now_ms: u64, local_node: [u8; 16]) -> Self {
        if now_ms > self.wall_ms {
            Self {
                wall_ms: now_ms,
                counter: 0,
                node: local_node,
            }
        } else {
            Self {
                wall_ms: self.wall_ms,
                counter: self.counter.saturating_add(1),
                node: local_node,
            }
        }
    }

    /// Atualiza o relógio local ao receber um timestamp remoto.
    /// Retorna `(novo_hlc, drift_clamped)`.
    pub fn merge_remote(&self, remote: &Self, now_ms: u64, local_node: [u8; 16]) -> (Self, bool) {
        let max_allowed = now_ms.saturating_add(Self::MAX_FUTURE_DRIFT_MS);
        let (remote_wall, clamped) = if remote.wall_ms > max_allowed {
            (max_allowed, true)
        } else {
            (remote.wall_ms, false)
        };

        let next_wall = self.wall_ms.max(remote_wall).max(now_ms);
        let next_counter = if next_wall == self.wall_ms && next_wall == remote_wall {
            self.counter.max(remote.counter).saturating_add(1)
        } else if next_wall == self.wall_ms {
            self.counter.saturating_add(1)
        } else if next_wall == remote_wall {
            remote.counter.saturating_add(1)
        } else {
            0
        };

        (
            Self {
                wall_ms: next_wall,
                counter: next_counter,
                node: local_node,
            },
            clamped,
        )
    }
}

/// Tipos de conflito suportados na Zona Pública.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictType {
    EditVsEdit,
    EditVsDelete,
    CreateVsCreate,
    RenameVsRename,
    RenameVsEdit,
}

/// Erro de validação de caminho lógico.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathValidationError {
    Empty,
    LeadingOrTrailingSlash,
    ControlChar,
    InvalidSegment(String),
}

impl fmt::Display for PathValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "caminho vazio"),
            Self::LeadingOrTrailingSlash => write!(f, "caminho não pode iniciar ou terminar com '/'"),
            Self::ControlChar => write!(f, "caminho contém caractere de controle ou NUL"),
            Self::InvalidSegment(s) => write!(f, "segmento inválido: {s}"),
        }
    }
}

impl std::error::Error for PathValidationError {}

/// Valida um caminho lógico relativo (Zona Pública ou Cofre).
/// Normalização Unicode NFC será aplicada quando a dependência `unicode-normalization` entrar na Fase 1.
pub fn validate_logical_path(path: &str) -> Result<(), PathValidationError> {
    if path.is_empty() {
        return Err(PathValidationError::Empty);
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(PathValidationError::LeadingOrTrailingSlash);
    }
    if path.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(PathValidationError::ControlChar);
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PathValidationError::InvalidSegment(seg.to_string()));
        }
    }
    Ok(())
}

/// Gera o sufixo determinístico de conflito para `CREATE_VS_CREATE`,
/// preservando dotfiles sem extensão (ex.: `.gitignore`) e inserindo antes do último ponto.
pub fn deterministic_conflict_path(logical_path: &str, id_hex_prefix8: &str) -> String {
    let suffix = format!(" (conflito-criacao-{id_hex_prefix8})");
    let (dir, name) = match logical_path.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, logical_path),
    };

    let renamed = match name.rsplit_once('.') {
        // Dotfile sem extensão (ex.: ".gitignore") ou sem ponto -> sufixo no final.
        Some(("", _)) | None => format!("{name}{suffix}"),
        Some((stem, ext)) => format!("{stem}{suffix}.{ext}"),
    };

    match dir {
        Some(d) => format!("{d}/{renamed}"),
        None => renamed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlc_tick_and_clamp() {
        let node = [1u8; 16];
        let other = [2u8; 16];
        let a = Hlc {
            wall_ms: 1_000,
            counter: 0,
            node,
        };
        let b = a.tick(1_000, node);
        assert_eq!(b.wall_ms, 1_000);
        assert_eq!(b.counter, 1);

        let far_future = Hlc {
            wall_ms: 1_000 + Hlc::MAX_FUTURE_DRIFT_MS + 999_999,
            counter: 5,
            node: other,
        };
        let (merged, clamped) = b.merge_remote(&far_future, 1_000, node);
        assert!(clamped);
        assert_eq!(merged.wall_ms, 1_000 + Hlc::MAX_FUTURE_DRIFT_MS);
        assert_eq!(merged.counter, 6);
    }

    #[test]
    fn path_validation_rejects_traversal_and_controls() {
        assert!(validate_logical_path("Notas/ideias.md").is_ok());
        assert!(validate_logical_path(".gitignore").is_ok());
        assert!(validate_logical_path("").is_err());
        assert!(validate_logical_path("/abs.md").is_err());
        assert!(validate_logical_path("a/../b.md").is_err());
        assert!(validate_logical_path("a/./b.md").is_err());
        assert!(validate_logical_path("a//b.md").is_err());
        assert!(validate_logical_path("a\0b.md").is_err());
    }

    #[test]
    fn conflict_path_handles_extensions_and_dotfiles() {
        assert_eq!(
            deterministic_conflict_path("Notas/ideias.md", "deadbeef"),
            "Notas/ideias (conflito-criacao-deadbeef).md"
        );
        assert_eq!(
            deterministic_conflict_path("README", "12345678"),
            "README (conflito-criacao-12345678)"
        );
        assert_eq!(
            deterministic_conflict_path(".gitignore", "abcdef01"),
            ".gitignore (conflito-criacao-abcdef01)"
        );
        assert_eq!(
            deterministic_conflict_path("backup/dados.tar.gz", "00112233"),
            "backup/dados.tar (conflito-criacao-00112233).gz"
        );
    }
}
