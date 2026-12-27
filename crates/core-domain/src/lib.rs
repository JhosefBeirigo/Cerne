//! Entidades fundamentais, HLC e regras puras de domínio do Cerne.
//! Este crate não tem dependências de I/O, rede ou UI.

use std::fmt;

use unicode_normalization::{UnicodeNormalization, is_nfc};

/// Tamanho máximo (em bytes UTF-8) de um segmento de caminho lógico.
pub const MAX_SEGMENT_BYTES: usize = 255;

/// Tamanho máximo (em bytes UTF-8) de um caminho lógico completo.
pub const MAX_PATH_BYTES: usize = 4096;

/// Tamanho máximo (em bytes ASCII) de um identificador de entidade (`file_id`, `folder_id`).
pub const MAX_ENTITY_ID_BYTES: usize = 128;

/// Identificador de dispositivo no Cofre (16 bytes aleatórios; nunca o `device_id` público).
/// `Debug` é redigido para evitar vazamento acidental em logs.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VaultDeviceId(pub [u8; 16]);

impl fmt::Debug for VaultDeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultDeviceId(<redacted>)")
    }
}

/// Erro ao avançar o relógio lógico em `wall_ms == u64::MAX` e `counter == u32::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HlcOverflowError;

impl fmt::Display for HlcOverflowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "overflow do Hybrid Logical Clock (wall_ms e counter no máximo)"
        )
    }
}

impl std::error::Error for HlcOverflowError {}

/// Hybrid Logical Clock com ordenação lexicográfica total.
///
/// Regra: o clamp de +24 h aplica-se exclusivamente ao avançar o relógio local,
/// nunca durante a comparação de entradas já gravadas (preserva convergência no merge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hlc {
    pub wall_ms: u64,
    pub counter: u32,
    pub node: VaultDeviceId,
}

impl Hlc {
    pub const MAX_FUTURE_DRIFT_MS: u64 = 24 * 60 * 60 * 1000;

    fn bump_counter(wall_ms: u64, counter: u32) -> Result<(u64, u32), HlcOverflowError> {
        match counter.checked_add(1) {
            Some(c) => Ok((wall_ms, c)),
            None => match wall_ms.checked_add(1) {
                Some(w) => Ok((w, 0)),
                None => Err(HlcOverflowError),
            },
        }
    }

    /// Avança o relógio local para um novo evento preservando monotonicidade estrita.
    pub fn tick(&self, now_ms: u64, local_node: VaultDeviceId) -> Result<Self, HlcOverflowError> {
        let (wall_ms, counter) = if now_ms > self.wall_ms {
            (now_ms, 0)
        } else {
            Self::bump_counter(self.wall_ms, self.counter)?
        };
        Ok(Self {
            wall_ms,
            counter,
            node: local_node,
        })
    }

    /// Atualiza o relógio local ao receber um timestamp remoto.
    /// Retorna `(novo_hlc, drift_clamped)`.
    ///
    /// Quando o timestamp remoto excede `now_ms + MAX_FUTURE_DRIFT_MS` (ou está na fronteira
    /// exata com `counter == u32::MAX`), o contador remoto **não** é adotado.
    pub fn merge_remote(
        &self,
        remote: &Self,
        now_ms: u64,
        local_node: VaultDeviceId,
    ) -> Result<(Self, bool), HlcOverflowError> {
        let max_allowed_u128 = u128::from(now_ms) + u128::from(Self::MAX_FUTURE_DRIFT_MS);
        let remote_u128 = u128::from(remote.wall_ms);
        let (remote_wall, remote_counter, clamped) = if remote_u128 > max_allowed_u128
            || (remote_u128 == max_allowed_u128 && remote.counter == u32::MAX)
        {
            (
                max_allowed_u128.min(u128::from(u64::MAX)) as u64,
                None,
                true,
            )
        } else {
            (remote.wall_ms, Some(remote.counter), false)
        };

        let next_wall = self.wall_ms.max(remote_wall).max(now_ms);
        let (wall_ms, counter) = match remote_counter {
            Some(rc) if next_wall == self.wall_ms && next_wall == remote_wall => {
                Self::bump_counter(next_wall, self.counter.max(rc))?
            }
            Some(rc) if next_wall == remote_wall => Self::bump_counter(next_wall, rc)?,
            _ if next_wall == self.wall_ms => Self::bump_counter(next_wall, self.counter)?,
            _ => (next_wall, 0),
        };

        Ok((
            Self {
                wall_ms,
                counter,
                node: local_node,
            },
            clamped,
        ))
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

/// Erro de validação de caminho lógico ou sufixo de conflito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathValidationError {
    Empty,
    LeadingOrTrailingSlash,
    ControlChar,
    BidiOrFormatChar,
    BackslashNotAllowed,
    InvalidSegment,
    SegmentTooLong,
    PathTooLong,
    NotNormalizedNfc,
    InvalidConflictId,
    InvalidEntityId,
}

impl fmt::Display for PathValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "caminho vazio"),
            Self::LeadingOrTrailingSlash => {
                write!(f, "caminho não pode iniciar ou terminar com '/'")
            }
            Self::ControlChar => write!(f, "caminho contém caractere de controle ou NUL"),
            Self::BidiOrFormatChar => {
                write!(f, "caminho contém caractere de formatação/bidi proibido")
            }
            Self::BackslashNotAllowed => write!(f, "caminho não pode conter '\\'"),
            Self::InvalidSegment => write!(f, "segmento inválido no caminho"),
            Self::SegmentTooLong => write!(f, "segmento excede {MAX_SEGMENT_BYTES} bytes UTF-8"),
            Self::PathTooLong => write!(f, "caminho completo excede {MAX_PATH_BYTES} bytes UTF-8"),
            Self::NotNormalizedNfc => write!(f, "caminho deve estar normalizado em Unicode NFC"),
            Self::InvalidConflictId => write!(
                f,
                "identificador de conflito deve ter 8 caracteres hex minúsculos"
            ),
            Self::InvalidEntityId => write!(f, "identificador de entidade inválido"),
        }
    }
}

impl std::error::Error for PathValidationError {}

fn is_forbidden_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{061C}'
            | '\u{200B}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
    )
}

/// Normaliza um caminho lógico para Unicode NFC.
pub fn normalize_logical_path_nfc(path: &str) -> String {
    path.nfc().collect()
}

/// Valida um identificador de entidade (`file_id`, `folder_id`), bloqueando path traversal,
/// separadores, espaços e caracteres fora de `[A-Za-z0-9_-]`.
pub fn validate_entity_id(id: &str) -> Result<(), PathValidationError> {
    if id.is_empty() || id.len() > MAX_ENTITY_ID_BYTES || id == "." || id == ".." {
        return Err(PathValidationError::InvalidEntityId);
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(PathValidationError::InvalidEntityId);
    }
    Ok(())
}

/// Valida um caminho lógico relativo (Zona Pública ou Cofre), exigindo normalização Unicode NFC.
pub fn validate_logical_path(path: &str) -> Result<(), PathValidationError> {
    if path.is_empty() {
        return Err(PathValidationError::Empty);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(PathValidationError::PathTooLong);
    }
    if !is_nfc(path) {
        return Err(PathValidationError::NotNormalizedNfc);
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(PathValidationError::LeadingOrTrailingSlash);
    }
    for c in path.chars() {
        if c == '\0' || c.is_control() {
            return Err(PathValidationError::ControlChar);
        }
        if is_forbidden_format_char(c) {
            return Err(PathValidationError::BidiOrFormatChar);
        }
        if c == '\\' {
            return Err(PathValidationError::BackslashNotAllowed);
        }
    }
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return Err(PathValidationError::InvalidSegment);
        }
        if seg.len() > MAX_SEGMENT_BYTES {
            return Err(PathValidationError::SegmentTooLong);
        }
    }
    Ok(())
}

fn validate_hex_tag8(id_hex8: &str) -> Result<(), PathValidationError> {
    if id_hex8.len() != 8
        || !id_hex8
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(PathValidationError::InvalidConflictId);
    }
    Ok(())
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Gera o sufixo determinístico de conflito para `CREATE_VS_CREATE`,
/// preservando dotfiles sem extensão (ex.: `.gitignore`) e inserindo antes do último ponto.
/// Garante que o nome resultante não ultrapasse `MAX_SEGMENT_BYTES` / `MAX_PATH_BYTES`.
///
/// `id_tag_hex8` deve ser exatamente os **últimos 8 hex** (bits aleatórios do UUIDv7)
/// do `app_uuid`, nunca o prefixo de timestamp.
pub fn deterministic_conflict_path(
    logical_path: &str,
    id_tag_hex8: &str,
) -> Result<String, PathValidationError> {
    validate_logical_path(logical_path)?;
    validate_hex_tag8(id_tag_hex8)?;

    let suffix = format!(" (conflito-criacao-{id_tag_hex8})");
    let (dir, name) = match logical_path.rsplit_once('/') {
        Some((d, n)) => (Some(d), n),
        None => (None, logical_path),
    };

    let renamed = match name.rsplit_once('.') {
        // Dotfile sem extensão (".gitignore"), ponto final ("foo.") ou sem ponto -> sufixo no final.
        Some(("", _)) | Some((_, "")) | None => {
            let max_name = MAX_SEGMENT_BYTES.saturating_sub(suffix.len());
            format!("{}{suffix}", truncate_utf8_bytes(name, max_name))
        }
        Some((stem, ext)) => {
            let tail_len = suffix.len() + 1 + ext.len();
            if tail_len >= MAX_SEGMENT_BYTES {
                let max_name = MAX_SEGMENT_BYTES.saturating_sub(suffix.len());
                format!("{}{suffix}", truncate_utf8_bytes(name, max_name))
            } else {
                let max_stem = MAX_SEGMENT_BYTES - tail_len;
                let truncated_stem = truncate_utf8_bytes(stem, max_stem);
                if truncated_stem.is_empty() {
                    let max_name = MAX_SEGMENT_BYTES.saturating_sub(suffix.len());
                    format!("{}{suffix}", truncate_utf8_bytes(name, max_name))
                } else {
                    format!("{truncated_stem}{suffix}.{ext}")
                }
            }
        }
    };

    let out = match dir {
        Some(d) => format!("{d}/{renamed}"),
        None => renamed,
    };
    if out.len() > MAX_PATH_BYTES {
        return Err(PathValidationError::PathTooLong);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlc_tick_all_branches_and_overflow() {
        let node = VaultDeviceId([1u8; 16]);
        let a = Hlc {
            wall_ms: 1_000,
            counter: 4,
            node,
        };
        let adv = a.tick(1_500, node).unwrap();
        assert_eq!((adv.wall_ms, adv.counter), (1_500, 0));

        let same = a.tick(1_000, node).unwrap();
        assert_eq!((same.wall_ms, same.counter), (1_000, 5));

        let past = a.tick(500, node).unwrap();
        assert_eq!((past.wall_ms, past.counter), (1_000, 5));

        let at_max_counter = Hlc {
            wall_ms: 1_000,
            counter: u32::MAX,
            node: VaultDeviceId([9u8; 16]),
        };
        let bumped = at_max_counter
            .tick(1_000, VaultDeviceId([1u8; 16]))
            .unwrap();
        assert_eq!((bumped.wall_ms, bumped.counter), (1_001, 0));
        assert!(bumped > at_max_counter);

        let maxed_out = Hlc {
            wall_ms: u64::MAX,
            counter: u32::MAX,
            node,
        };
        assert_eq!(maxed_out.tick(u64::MAX, node), Err(HlcOverflowError));
    }

    #[test]
    fn hlc_merge_remote_and_clamp_ignores_remote_counter() {
        let node = VaultDeviceId([1u8; 16]);
        let other = VaultDeviceId([2u8; 16]);
        assert_eq!(format!("{node:?}"), "VaultDeviceId(<redacted>)");
        let local = Hlc {
            wall_ms: 1_000,
            counter: 2,
            node,
        };

        // Exact boundary (not clamped)
        let boundary = Hlc {
            wall_ms: 1_000 + Hlc::MAX_FUTURE_DRIFT_MS,
            counter: 7,
            node: other,
        };
        let (merged, clamped) = local.merge_remote(&boundary, 1_000, node).unwrap();
        assert!(!clamped);
        assert_eq!(merged.wall_ms, boundary.wall_ms);
        assert_eq!(merged.counter, 8);

        // Exact boundary with u32::MAX counter must clamp (no +1 ms rollover past MAX_FUTURE_DRIFT_MS)
        let boundary_max = Hlc {
            wall_ms: 1_000 + Hlc::MAX_FUTURE_DRIFT_MS,
            counter: u32::MAX,
            node: other,
        };
        let (merged, clamped) = local.merge_remote(&boundary_max, 1_000, node).unwrap();
        assert!(clamped);
        assert_eq!(merged.wall_ms, boundary_max.wall_ms);
        assert_eq!(merged.counter, 0);

        // Far future (clamped) -> must NOT adopt remote.counter (prevents DoS lock at u32::MAX)
        let malicious = Hlc {
            wall_ms: u64::MAX,
            counter: u32::MAX,
            node: other,
        };
        let (merged, clamped) = local.merge_remote(&malicious, 1_000, node).unwrap();
        assert!(clamped);
        assert_eq!(merged.wall_ms, 1_000 + Hlc::MAX_FUTURE_DRIFT_MS);
        assert_eq!(merged.counter, 0);

        // Equal wall_ms takes max counter + 1
        let peer_same = Hlc {
            wall_ms: 1_000,
            counter: 10,
            node: other,
        };
        let (merged, clamped) = local.merge_remote(&peer_same, 500, node).unwrap();
        assert!(!clamped);
        assert_eq!((merged.wall_ms, merged.counter), (1_000, 11));

        // now_ms strictly dominates both local and remote
        let (merged, clamped) = local.merge_remote(&peer_same, 5_000, node).unwrap();
        assert!(!clamped);
        assert_eq!((merged.wall_ms, merged.counter), (5_000, 0));

        // Near u64::MAX must NOT falsely trigger drift clamp (u128 comparison)
        let near_max = Hlc {
            wall_ms: u64::MAX,
            counter: u32::MAX,
            node,
        };
        assert_eq!(
            near_max.merge_remote(&near_max, u64::MAX, node),
            Err(HlcOverflowError)
        );
    }

    #[test]
    fn path_validation_rejects_traversal_controls_bidi_backslash_and_long_segments() {
        assert!(validate_logical_path("Notas/ideias.md").is_ok());
        assert!(validate_logical_path(".gitignore").is_ok());
        assert!(validate_logical_path(".env.local").is_ok());
        assert!(validate_logical_path("").is_err());
        assert!(validate_logical_path("/abs.md").is_err());
        assert!(validate_logical_path("dir/").is_err());
        assert!(validate_logical_path("a/../b.md").is_err());
        assert!(validate_logical_path("a/./b.md").is_err());
        assert!(validate_logical_path("a//b.md").is_err());
        assert!(validate_logical_path("a\0b.md").is_err());
        assert!(validate_logical_path("a\nb.md").is_err());
        assert!(validate_logical_path("a\\b.md").is_err());
        assert!(validate_logical_path("a/\u{202E}txt.exe").is_err());
        assert!(validate_logical_path("a/\u{061C}b.md").is_err());
        assert!(validate_logical_path("a/\u{200E}b.md").is_err());
        assert!(validate_logical_path(".").is_err());
        assert!(validate_logical_path("..").is_err());
        assert!(validate_logical_path("a/\u{2028}b.md").is_err());
        let long_seg = "a".repeat(MAX_SEGMENT_BYTES + 1);
        assert_eq!(
            validate_logical_path(&long_seg),
            Err(PathValidationError::SegmentTooLong)
        );
        let exact_seg = "a".repeat(MAX_SEGMENT_BYTES);
        assert!(validate_logical_path(&exact_seg).is_ok());

        // Exact MAX_PATH_BYTES accepted, +1 rejected with PathTooLong
        let mut exact_path = String::new();
        while exact_path.len() + 201 < MAX_PATH_BYTES {
            if !exact_path.is_empty() {
                exact_path.push('/');
            }
            exact_path.push_str(&"d".repeat(200));
        }
        exact_path.push('/');
        exact_path.push_str(&"f".repeat(MAX_PATH_BYTES - exact_path.len()));
        assert_eq!(exact_path.len(), MAX_PATH_BYTES);
        assert!(validate_logical_path(&exact_path).is_ok());
        exact_path.push('x');
        assert_eq!(
            validate_logical_path(&exact_path),
            Err(PathValidationError::PathTooLong)
        );

        // NFD rejeitado; normalização NFC aceita
        let nfd = "Notas/Cafe\u{0301}.md";
        assert_eq!(
            validate_logical_path(nfd),
            Err(PathValidationError::NotNormalizedNfc)
        );
        let nfc = normalize_logical_path_nfc(nfd);
        assert!(validate_logical_path(&nfc).is_ok());

        // validate_entity_id bloqueia traversal e separadores
        assert!(validate_entity_id("doc-0123456789abcdef").is_ok());
        for bad in [
            "",
            ".",
            "..",
            "../vault_state.enc",
            "/etc/passwd",
            "a/b",
            "a\\b",
            "id 1",
        ] {
            assert_eq!(
                validate_entity_id(bad),
                Err(PathValidationError::InvalidEntityId)
            );
        }
    }

    #[test]
    fn conflict_path_handles_extensions_dotfiles_trailing_dot_and_validation() {
        assert_eq!(
            deterministic_conflict_path("Notas/ideias.md", "deadbeef").unwrap(),
            "Notas/ideias (conflito-criacao-deadbeef).md"
        );
        assert_eq!(
            deterministic_conflict_path("README", "12345678").unwrap(),
            "README (conflito-criacao-12345678)"
        );
        assert_eq!(
            deterministic_conflict_path(".gitignore", "abcdef01").unwrap(),
            ".gitignore (conflito-criacao-abcdef01)"
        );
        assert_eq!(
            deterministic_conflict_path(".env.local", "abcdef01").unwrap(),
            ".env (conflito-criacao-abcdef01).local"
        );
        assert_eq!(
            deterministic_conflict_path("a/foo.", "deadbeef").unwrap(),
            "a/foo. (conflito-criacao-deadbeef)"
        );
        assert_eq!(
            deterministic_conflict_path("backup/dados.tar.gz", "00112233").unwrap(),
            "backup/dados.tar (conflito-criacao-00112233).gz"
        );
        assert_eq!(
            deterministic_conflict_path("a/b.md", "DEADBEEF"),
            Err(PathValidationError::InvalidConflictId)
        );
        assert_eq!(
            deterministic_conflict_path("a/b/", "deadbeef"),
            Err(PathValidationError::LeadingOrTrailingSlash)
        );

        // max_stem = 255 - (28 + 1 + 3) = 223 (ímpar) -> exercita recuo de fronteira UTF-8 de "é" (2 B).
        let max_name = format!("{}.txt", "é".repeat(125)); // 254 bytes
        let out = deterministic_conflict_path(&max_name, "deadbeef").unwrap();
        assert!(out.len() <= MAX_SEGMENT_BYTES);
        assert!(out.ends_with(" (conflito-criacao-deadbeef).txt"));
        assert!(validate_logical_path(&out).is_ok());

        // Multibyte stem that would truncate to empty falls back cleanly.
        let mb_empty = format!("é.{}", "x".repeat(225)); // tail_len = 28+1+225 = 254, max_stem = 1 -> ""
        let out_mb = deterministic_conflict_path(&mb_empty, "deadbeef").unwrap();
        assert!(out_mb.len() <= MAX_SEGMENT_BYTES);
        assert!(out_mb.ends_with(" (conflito-criacao-deadbeef)"));
        assert!(!out_mb.starts_with(' '));
        assert!(validate_logical_path(&out_mb).is_ok());

        // Path at MAX_PATH_BYTES returns PathTooLong when adding suffix would exceed it.
        let dir = "a".repeat(200);
        let mut long_path = String::new();
        while long_path.len() + dir.len() + 1 < MAX_PATH_BYTES - 5 {
            if !long_path.is_empty() {
                long_path.push('/');
            }
            long_path.push_str(&dir);
        }
        long_path.push('/');
        long_path.push_str(&"b".repeat(MAX_PATH_BYTES - long_path.len() - 3));
        long_path.push_str(".md");
        assert_eq!(long_path.len(), MAX_PATH_BYTES);
        assert_eq!(
            deterministic_conflict_path(&long_path, "deadbeef"),
            Err(PathValidationError::PathTooLong)
        );

        // Extensão muito longa (tail_len >= MAX_SEGMENT_BYTES)
        let huge_ext = format!("a.{}", "x".repeat(240));
        let out2 = deterministic_conflict_path(&huge_ext, "deadbeef").unwrap();
        assert!(out2.len() <= MAX_SEGMENT_BYTES);
        assert!(out2.ends_with(" (conflito-criacao-deadbeef)"));
    }
}
