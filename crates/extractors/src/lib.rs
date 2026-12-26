//! Extratores defensivos de texto para indexação FTS5 (Texto puro, Markdown, HTML/XHTML e EPUB).
//!
//! Impõe tetos rígidos contra ZIP bombs (orçamento global descomprimido, razão de compressão,
//! tamanho máximo do arquivo ZIP, `by_index` sem duplicatas e `take(max + 1)`).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::fmt;
use std::io::{Read, Seek, SeekFrom};

use zip::ZipArchive;

pub const DEFAULT_MAX_TEXT_BYTES: usize = 8 * 1024 * 1024; // 8 MiB (alinhado com epub-sanitize)
pub const DEFAULT_MAX_EPUB_ENTRIES: usize = 4_096;
pub const DEFAULT_MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB por capítulo
pub const DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB
pub const DEFAULT_MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
pub const DEFAULT_MAX_ENTRY_NAME_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    pub max_text_bytes: usize,
    pub max_epub_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_decompressed_bytes: u64,
    pub max_archive_bytes: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_text_bytes: DEFAULT_MAX_TEXT_BYTES,
            max_epub_entries: DEFAULT_MAX_EPUB_ENTRIES,
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            max_total_decompressed_bytes: DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES,
            max_archive_bytes: DEFAULT_MAX_ARCHIVE_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    InvalidUtf8,
    ZipError(String),
    ArchiveTooLarge(u64),
    TooManyEntries(usize),
    EntryTooLarge { name: String, size: u64 },
    BudgetExceeded,
    Sanitize(String),
}

impl fmt::Display for ExtractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUtf8 => write!(f, "entrada não é UTF-8 válido"),
            Self::ZipError(msg) => write!(f, "erro ao ler arquivo EPUB/ZIP: {msg}"),
            Self::ArchiveTooLarge(n) => write!(f, "arquivo EPUB excede teto permitido: {n} B"),
            Self::TooManyEntries(n) => write!(f, "EPUB excede limite de entradas: {n}"),
            Self::EntryTooLarge { name, size } => {
                write!(f, "capítulo '{name}' excede limite de bytes: {size}")
            }
            Self::BudgetExceeded => write!(f, "orçamento de extração excedido"),
            Self::Sanitize(msg) => write!(f, "falha ao sanitizar conteúdo: {msg}"),
        }
    }
}

impl std::error::Error for ExtractError {}

/// Substitui caracteres reservados (`NUL`, `STX`, `ETX`) por espaço para segurança no FTS5.
/// Evita alocação quando nenhum caractere reservado estiver presente.
fn strip_reserved(s: &str) -> Cow<'_, str> {
    if !s.contains(['\0', '\x02', '\x03']) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| {
                if matches!(c, '\0' | '\x02' | '\x03') {
                    ' '
                } else {
                    c
                }
            })
            .collect(),
    )
}

fn sanitize_error_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars().take(128) {
        if ch.is_control() {
            out.push('?');
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_safe_epub_chapter_name(name: &str) -> bool {
    if name.len() > DEFAULT_MAX_ENTRY_NAME_BYTES
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.starts_with("__MACOSX/")
        || name.contains(':')
    {
        return false;
    }
    if name.split('/').any(|seg| seg == ".." || seg == ".") {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm")
}

/// Extrai texto puro de bytes UTF-8 (`.txt`, `.md`, `.csv`, etc.) respeitando o orçamento.
pub fn extract_plain_text(bytes: &[u8], limits: ExtractLimits) -> Result<String, ExtractError> {
    if bytes.len() > limits.max_text_bytes {
        return Err(ExtractError::BudgetExceeded);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::InvalidUtf8)?;
    Ok(strip_reserved(text).into_owned())
}

/// Extrai texto limpo de HTML/XHTML usando `epub-sanitize`, validando tamanho **antes** da sanitização.
pub fn extract_html_text(bytes: &[u8], limits: ExtractLimits) -> Result<String, ExtractError> {
    if bytes.len() as u64 > limits.max_entry_bytes || bytes.len() > epub_sanitize::MAX_SANITIZE_INPUT_BYTES {
        return Err(ExtractError::BudgetExceeded);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::InvalidUtf8)?;
    let plain = epub_sanitize::html_to_plain_text(text)
        .map_err(|e| ExtractError::Sanitize(e.to_string()))?;
    if plain.len() > limits.max_text_bytes {
        return Err(ExtractError::BudgetExceeded);
    }
    Ok(strip_reserved(&plain).into_owned())
}

/// Extrai texto de um EPUB (`Read + Seek`) protegendo contra ZIP bombs, entradas duplicadas e orçamento global.
pub fn extract_epub_text<R: Read + Seek>(
    mut reader: R,
    limits: ExtractLimits,
) -> Result<String, ExtractError> {
    let archive_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive_len > limits.max_archive_bytes {
        return Err(ExtractError::ArchiveTooLarge(archive_len));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;

    let mut archive =
        ZipArchive::new(reader).map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive.len() > limits.max_epub_entries {
        return Err(ExtractError::TooManyEntries(archive.len()));
    }

    let mut seen_names = BTreeSet::new();
    let mut seen_offsets = BTreeSet::new();
    let mut chapters: Vec<(usize, String)> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        if !entry.is_file() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let Some(name_str) = enclosed.to_str() else {
            continue;
        };
        let name = name_str.to_string();
        if !is_safe_epub_chapter_name(&name) {
            continue;
        }
        if !seen_names.insert(name.clone()) || !seen_offsets.insert(entry.header_start()) {
            continue;
        }
        chapters.push((i, name));
    }
    chapters.sort_by(|a, b| a.1.cmp(&b.1));

    let mut combined = String::new();
    let mut total_decompressed: u64 = 0;
    let max_read = limits.max_entry_bytes.saturating_add(1);

    for (idx, name) in chapters {
        let entry = archive
            .by_index(idx)
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        if entry.size() > limits.max_entry_bytes {
            return Err(ExtractError::EntryTooLarge {
                name: sanitize_error_name(&name),
                size: entry.size(),
            });
        }
        let mut raw = Vec::new();
        entry
            .take(max_read)
            .read_to_end(&mut raw)
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        if raw.len() as u64 > limits.max_entry_bytes {
            return Err(ExtractError::EntryTooLarge {
                name: sanitize_error_name(&name),
                size: raw.len() as u64,
            });
        }

        // Contabiliza bytes descomprimidos mesmo se o capítulo gerar texto vazio (anti-ZIP-bomb lógica).
        total_decompressed = total_decompressed.saturating_add(raw.len() as u64);
        if total_decompressed > limits.max_total_decompressed_bytes {
            return Err(ExtractError::BudgetExceeded);
        }

        let html = std::str::from_utf8(&raw).map_err(|_| ExtractError::InvalidUtf8)?;
        let plain = epub_sanitize::html_to_plain_text(html)
            .map_err(|e| ExtractError::Sanitize(e.to_string()))?;
        if !plain.is_empty() {
            let needed = plain.len() + usize::from(!combined.is_empty());
            if combined.len().saturating_add(needed) > limits.max_text_bytes {
                return Err(ExtractError::BudgetExceeded);
            }
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&strip_reserved(&plain));
        }
    }

    Ok(combined)
}
