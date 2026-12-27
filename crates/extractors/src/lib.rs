//! Extratores defensivos de texto para indexação FTS5 (Texto puro, Markdown, HTML/XHTML e EPUB).
//!
//! Impõe tetos rígidos contra ZIP bombs:
//! - tamanho máximo do arquivo ZIP (`max_archive_bytes`)
//! - contagem máxima de entradas (`max_epub_entries`)
//! - rejeição de entradas duplicadas ou sobrepostas (`seen_names`, `seen_offsets`)
//! - validação de razão de compressão (`max_compression_ratio`, padrão 100:1) em TODAS as entradas
//! - orçamento global de bytes descomprimidos (`max_total_decompressed_bytes`) e `take(max + 1)`
//! - leitura na ordem da `spine` do OPF (quando presente) e teto alinhado a 2 MiB (`storage-db`).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{Read, Seek, SeekFrom};

use quick_xml::Reader as XmlReader;
use quick_xml::events::Event as XmlEvent;
use zip::ZipArchive;

pub const DEFAULT_MAX_TEXT_BYTES: usize = 2 * 1024 * 1024; // 2 MiB (alinhado com storage-db::MAX_TEXT_BYTES)
pub const DEFAULT_MAX_EPUB_ENTRIES: usize = 4_096;
pub const DEFAULT_MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB por capítulo
pub const DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB
pub const DEFAULT_MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
pub const DEFAULT_MAX_ENTRY_NAME_BYTES: usize = 1024;
pub const DEFAULT_MAX_COMPRESSION_RATIO: u64 = 100;
const RATIO_MIN_UNCOMPRESSED_BYTES: u64 = 64 * 1024; // aplica razão acima de 64 KiB

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtractLimits {
    pub max_text_bytes: usize,
    pub max_epub_entries: usize,
    pub max_entry_bytes: u64,
    pub max_total_decompressed_bytes: u64,
    pub max_archive_bytes: u64,
    pub max_compression_ratio: u64,
}

impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_text_bytes: DEFAULT_MAX_TEXT_BYTES,
            max_epub_entries: DEFAULT_MAX_EPUB_ENTRIES,
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            max_total_decompressed_bytes: DEFAULT_MAX_TOTAL_DECOMPRESSED_BYTES,
            max_archive_bytes: DEFAULT_MAX_ARCHIVE_BYTES,
            max_compression_ratio: DEFAULT_MAX_COMPRESSION_RATIO,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedText {
    pub text: String,
    pub is_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtractError {
    InvalidUtf8,
    ZipError(String),
    ArchiveTooLarge(u64),
    TooManyEntries(usize),
    DuplicateEntry(String),
    CompressionRatioExceeded {
        name: String,
        compressed: u64,
        uncompressed: u64,
    },
    EntryTooLarge {
        name: String,
        size: u64,
    },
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
            Self::DuplicateEntry(name) => write!(f, "entrada ZIP duplicada ou sobreposta: {name}"),
            Self::CompressionRatioExceeded {
                name,
                compressed,
                uncompressed,
            } => write!(
                f,
                "razão de compressão excedida em '{name}' ({uncompressed} B / {compressed} B)"
            ),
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

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> (&str, bool) {
    if s.len() <= max_bytes {
        return (s, false);
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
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

fn check_compression_ratio(
    name: &str,
    compressed: u64,
    uncompressed: u64,
    max_ratio: u64,
) -> Result<(), ExtractError> {
    if uncompressed <= RATIO_MIN_UNCOMPRESSED_BYTES || max_ratio == 0 {
        return Ok(());
    }
    if compressed == 0 || uncompressed > compressed.saturating_mul(max_ratio) {
        return Err(ExtractError::CompressionRatioExceeded {
            name: sanitize_error_name(name),
            compressed,
            uncompressed,
        });
    }
    Ok(())
}

/// Extrai texto puro de bytes UTF-8 (`.txt`, `.md`, `.csv`) truncando no limite UTF-8.
pub fn extract_plain_text_truncating(
    bytes: &[u8],
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::InvalidUtf8)?;
    let cleaned = strip_reserved(text);
    let (sliced, is_truncated) = truncate_utf8_bytes(&cleaned, limits.max_text_bytes);
    Ok(ExtractedText {
        text: sliced.to_string(),
        is_truncated,
    })
}

/// Extrai texto puro de bytes UTF-8 (`.txt`, `.md`, `.csv`, etc.) respeitando o orçamento estrito.
pub fn extract_plain_text(bytes: &[u8], limits: ExtractLimits) -> Result<String, ExtractError> {
    if bytes.len() > limits.max_text_bytes {
        return Err(ExtractError::BudgetExceeded);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::InvalidUtf8)?;
    Ok(strip_reserved(text).into_owned())
}

/// Extrai texto limpo de HTML/XHTML usando `epub-sanitize`, validando tamanho **antes** da sanitização.
pub fn extract_html_text(bytes: &[u8], limits: ExtractLimits) -> Result<String, ExtractError> {
    if bytes.len() as u64 > limits.max_entry_bytes
        || bytes.len() > epub_sanitize::MAX_SANITIZE_INPUT_BYTES
    {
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

fn resolve_relative_zip_path(base_dir: &str, href: &str) -> String {
    let clean = href.split('#').next().unwrap_or(href).trim();
    if base_dir.is_empty() {
        clean.to_string()
    } else {
        format!("{base_dir}/{clean}")
    }
}

/// Tenta extrair a ordem de capítulos da `spine` do OPF (`META-INF/container.xml` -> `.opf`) usando `quick-xml`.
fn parse_opf_spine_order<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Option<Vec<String>> {
    let mut container_xml = String::new();
    {
        let entry = archive.by_name("META-INF/container.xml").ok()?;
        entry
            .take(64 * 1024)
            .read_to_string(&mut container_xml)
            .ok()?;
    }

    let mut opf_path: Option<String> = None;
    let mut r = XmlReader::from_str(&container_xml);
    loop {
        match r.read_event() {
            Ok(XmlEvent::Empty(e) | XmlEvent::Start(e)) => {
                let local = e.local_name();
                if local.as_ref() == b"rootfile" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"full-path" {
                            opf_path = Some(String::from_utf8_lossy(&attr.value).into_owned());
                            break;
                        }
                    }
                    if opf_path.is_some() {
                        break;
                    }
                }
            }
            Ok(XmlEvent::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let opf_path = opf_path?;
    let base_dir = opf_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");

    let mut opf_xml = String::new();
    {
        let entry = archive.by_name(&opf_path).ok()?;
        entry.take(512 * 1024).read_to_string(&mut opf_xml).ok()?;
    }

    let mut manifest: BTreeMap<String, String> = BTreeMap::new();
    let mut spine_ids: Vec<String> = Vec::new();
    let mut opf_reader = XmlReader::from_str(&opf_xml);
    loop {
        match opf_reader.read_event() {
            Ok(XmlEvent::Empty(e) | XmlEvent::Start(e)) => match e.local_name().as_ref() {
                b"item" => {
                    let mut id: Option<String> = None;
                    let mut href: Option<String> = None;
                    for attr in e.attributes().flatten() {
                        match attr.key.as_ref() {
                            b"id" => id = Some(String::from_utf8_lossy(&attr.value).into_owned()),
                            b"href" => {
                                href = Some(String::from_utf8_lossy(&attr.value).into_owned())
                            }
                            _ => {}
                        }
                    }
                    if let (Some(id), Some(href)) = (id, href) {
                        manifest.insert(id, resolve_relative_zip_path(base_dir, &href));
                    }
                }
                b"itemref" => {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"idref" {
                            spine_ids.push(String::from_utf8_lossy(&attr.value).into_owned());
                        }
                    }
                }
                _ => {}
            },
            Ok(XmlEvent::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let ordered: Vec<String> = spine_ids
        .into_iter()
        .filter_map(|id| manifest.get(&id).cloned())
        .collect();
    if ordered.is_empty() {
        None
    } else {
        Some(ordered)
    }
}

/// Extrai texto de um único membro XML dentro de um ZIP (`.docx` `word/document.xml` ou `.odt` `content.xml`)
/// com validação de razão de compressão, teto de tamanho e truncamento UTF-8.
fn extract_zip_xml_text<R: Read + Seek>(
    mut reader: R,
    entry_name: &str,
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    let archive_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive_len > limits.max_archive_bytes {
        return Err(ExtractError::ArchiveTooLarge(archive_len));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;

    let mut archive = ZipArchive::new(reader).map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive.len() > limits.max_epub_entries {
        return Err(ExtractError::TooManyEntries(archive.len()));
    }

    let entry = archive
        .by_name(entry_name)
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    let compressed = entry.compressed_size();
    let declared = entry.size();
    check_compression_ratio(
        entry_name,
        compressed,
        declared,
        limits.max_compression_ratio,
    )?;
    if declared > limits.max_entry_bytes {
        return Err(ExtractError::EntryTooLarge {
            name: sanitize_error_name(entry_name),
            size: declared,
        });
    }
    let mut raw = Vec::new();
    entry
        .take(limits.max_entry_bytes.saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if raw.len() as u64 > limits.max_entry_bytes {
        return Err(ExtractError::EntryTooLarge {
            name: sanitize_error_name(entry_name),
            size: raw.len() as u64,
        });
    }
    check_compression_ratio(
        entry_name,
        compressed,
        raw.len() as u64,
        limits.max_compression_ratio,
    )?;

    let xml = std::str::from_utf8(&raw).map_err(|_| ExtractError::InvalidUtf8)?;
    let mut xml_reader = XmlReader::from_str(xml);
    let mut out = String::new();
    let mut is_truncated = false;
    let mut last_was_space = true;

    loop {
        match xml_reader.read_event() {
            Ok(XmlEvent::Text(t)) => {
                let s = String::from_utf8_lossy(t.as_ref());
                let clean = strip_reserved(&s);
                for ch in clean.chars() {
                    let next_ch = if ch.is_whitespace() {
                        if last_was_space {
                            continue;
                        }
                        last_was_space = true;
                        ' '
                    } else {
                        last_was_space = false;
                        ch
                    };
                    if out.len() + next_ch.len_utf8() > limits.max_text_bytes {
                        is_truncated = true;
                        return Ok(ExtractedText {
                            text: out.trim().to_string(),
                            is_truncated,
                        });
                    }
                    out.push(next_ch);
                }
            }
            Ok(XmlEvent::End(e)) => {
                let local = e.local_name();
                if matches!(local.as_ref(), b"p" | b"h" | b"br" | b"tr") && !last_was_space {
                    if out.len() < limits.max_text_bytes {
                        out.push('\n');
                        last_was_space = true;
                    } else {
                        is_truncated = true;
                        break;
                    }
                }
            }
            Ok(XmlEvent::GeneralRef(e)) => {
                if let Ok(name) = std::str::from_utf8(e.as_ref()) {
                    let decoded = match name {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" => Some("\"".to_string()),
                        "apos" => Some("'".to_string()),
                        s if s.starts_with("#x") || s.starts_with("#X") => {
                            u32::from_str_radix(&s[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                                .map(|c| c.to_string())
                        }
                        s if s.starts_with('#') => s[1..]
                            .parse::<u32>()
                            .ok()
                            .and_then(char::from_u32)
                            .map(|c| c.to_string()),
                        _ => None,
                    };
                    if let Some(ch_str) = decoded {
                        let clean = strip_reserved(&ch_str);
                        if out.len() + clean.len() > limits.max_text_bytes {
                            is_truncated = true;
                            return Ok(ExtractedText {
                                text: out.trim().to_string(),
                                is_truncated,
                            });
                        }
                        out.push_str(&clean);
                        last_was_space = false;
                    }
                }
            }
            Ok(XmlEvent::Eof) => break,
            Err(e) => return Err(ExtractError::ZipError(e.to_string())),
            _ => {}
        }
    }

    Ok(ExtractedText {
        text: out.trim().to_string(),
        is_truncated,
    })
}

/// Extrai texto de um documento `.docx` (`word/document.xml`) usando `zip` + `quick-xml`.
pub fn extract_docx_text<R: Read + Seek>(
    reader: R,
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    extract_zip_xml_text(reader, "word/document.xml", limits)
}

/// Extrai texto de um documento `.odt` (`content.xml`) usando `zip` + `quick-xml`.
pub fn extract_odt_text<R: Read + Seek>(
    reader: R,
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    extract_zip_xml_text(reader, "content.xml", limits)
}

/// Extrai texto de planilhas (`.xlsx`, `.ods`, `.xls`) usando `calamine` (Rust puro),
/// respeitando teto de tamanho do arquivo e truncamento UTF-8 em `max_text_bytes`.
pub fn extract_spreadsheet_text<R: Read + Seek>(
    mut reader: R,
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    use calamine::{Reader, open_workbook_auto_from_rs};

    let archive_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive_len > limits.max_archive_bytes {
        return Err(ExtractError::ArchiveTooLarge(archive_len));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;

    let mut buf = Vec::new();
    let cap = limits.max_archive_bytes.min(64 * 1024 * 1024);
    reader
        .take(cap.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if buf.len() as u64 > cap {
        return Err(ExtractError::ArchiveTooLarge(buf.len() as u64));
    }

    // Pré-validação anti-ZIP-bomb em streaming (bytes REAIS descomprimidos) antes do calamine.
    if buf.starts_with(b"PK\x03\x04") {
        let mut zip = ZipArchive::new(std::io::Cursor::new(&buf))
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        if zip.len() > limits.max_epub_entries {
            return Err(ExtractError::TooManyEntries(zip.len()));
        }
        let mut seen_names = BTreeSet::new();
        let mut seen_offsets = BTreeSet::new();
        let mut total_actual: u64 = 0;
        for i in 0..zip.len() {
            let entry = zip
                .by_index(i)
                .map_err(|e| ExtractError::ZipError(e.to_string()))?;
            let name = entry.name().to_string();
            if entry.enclosed_name().is_none()
                || name.contains('\0')
                || name.starts_with('/')
                || name.contains('\\')
                || name.split('/').any(|seg| seg == "..")
            {
                return Err(ExtractError::DuplicateEntry(sanitize_error_name(&name)));
            }
            if !seen_names.insert(name.clone()) {
                return Err(ExtractError::DuplicateEntry(sanitize_error_name(&name)));
            }
            if !seen_offsets.insert(entry.data_start()) {
                return Err(ExtractError::DuplicateEntry(sanitize_error_name(&name)));
            }
            let compressed = entry.compressed_size();
            let remaining = limits
                .max_total_decompressed_bytes
                .saturating_sub(total_actual);
            let entry_cap = limits.max_entry_bytes.min(remaining);
            let actual = std::io::copy(
                &mut entry.take(entry_cap.saturating_add(1)),
                &mut std::io::sink(),
            )
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
            if actual > limits.max_entry_bytes {
                return Err(ExtractError::EntryTooLarge {
                    name: sanitize_error_name(&name),
                    size: actual,
                });
            }
            if actual > remaining {
                return Err(ExtractError::BudgetExceeded);
            }
            check_compression_ratio(&name, compressed, actual, limits.max_compression_ratio)?;
            total_actual = total_actual.saturating_add(actual);
        }
    }

    let mut workbook = open_workbook_auto_from_rs(std::io::Cursor::new(buf))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    let sheet_names = workbook.sheet_names().to_vec();

    let mut out = String::new();
    let mut is_truncated = false;
    'outer: for name in sheet_names {
        let Ok(range) = workbook.worksheet_range(&name) else {
            continue;
        };
        if !out.is_empty() {
            if out.len() + 1 > limits.max_text_bytes {
                is_truncated = true;
                break;
            }
            out.push('\n');
        }
        let header = format!("[{}]\n", strip_reserved(&name));
        if out.len() + header.len() > limits.max_text_bytes {
            let (part, _) =
                truncate_utf8_bytes(&header, limits.max_text_bytes.saturating_sub(out.len()));
            out.push_str(part);
            is_truncated = true;
            break;
        }
        out.push_str(&header);

        for row in range.rows() {
            let mut first_cell = true;
            for cell in row {
                let text = cell.to_string();
                if text.is_empty() {
                    continue;
                }
                let sep = if first_cell { "" } else { " " };
                first_cell = false;
                let clean = strip_reserved(&text);
                let needed = sep.len() + clean.len();
                if out.len() + needed > limits.max_text_bytes {
                    let rem = limits.max_text_bytes.saturating_sub(out.len());
                    if rem > sep.len() {
                        out.push_str(sep);
                        let (part, _) = truncate_utf8_bytes(&clean, rem - sep.len());
                        out.push_str(part);
                    }
                    is_truncated = true;
                    break 'outer;
                }
                out.push_str(sep);
                out.push_str(&clean);
            }
            if !first_cell {
                if out.len() + 1 > limits.max_text_bytes {
                    is_truncated = true;
                    break 'outer;
                }
                out.push('\n');
            }
        }
    }

    Ok(ExtractedText {
        text: out.trim().to_string(),
        is_truncated,
    })
}

/// Extrai texto de um EPUB (`Read + Seek`) com truncamento UTF-8 limpo no limite `max_text_bytes`.
pub fn extract_epub_text_truncating<R: Read + Seek>(
    reader: R,
    limits: ExtractLimits,
) -> Result<ExtractedText, ExtractError> {
    extract_epub_inner(reader, limits, true)
}

/// Extrai texto de um EPUB (`Read + Seek`) falhando com `BudgetExceeded` se exceder `max_text_bytes`.
pub fn extract_epub_text<R: Read + Seek>(
    reader: R,
    limits: ExtractLimits,
) -> Result<String, ExtractError> {
    extract_epub_inner(reader, limits, false).map(|r| r.text)
}

fn extract_epub_inner<R: Read + Seek>(
    mut reader: R,
    limits: ExtractLimits,
    allow_truncate: bool,
) -> Result<ExtractedText, ExtractError> {
    let archive_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive_len > limits.max_archive_bytes {
        return Err(ExtractError::ArchiveTooLarge(archive_len));
    }
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| ExtractError::ZipError(e.to_string()))?;

    let mut archive = ZipArchive::new(reader).map_err(|e| ExtractError::ZipError(e.to_string()))?;
    if archive.len() > limits.max_epub_entries {
        return Err(ExtractError::TooManyEntries(archive.len()));
    }

    // Pré-validação de TODAS as entradas do ZIP (duplicatas, offsets sobrepostos e razão de compressão).
    let mut seen_names = BTreeSet::new();
    let mut seen_offsets = BTreeSet::new();
    let mut chapter_map: BTreeMap<String, usize> = BTreeMap::new();
    let mut declared_total: u64 = 0;

    for i in 0..archive.len() {
        let entry = archive
            .by_index_raw(i)
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        if !entry.is_file() {
            continue;
        }
        let raw_name = entry.name().to_string();
        if !seen_names.insert(raw_name.clone()) || !seen_offsets.insert(entry.header_start()) {
            return Err(ExtractError::DuplicateEntry(sanitize_error_name(&raw_name)));
        }
        check_compression_ratio(
            &raw_name,
            entry.compressed_size(),
            entry.size(),
            limits.max_compression_ratio,
        )?;
        declared_total = declared_total.saturating_add(entry.size());
        if declared_total > limits.max_total_decompressed_bytes {
            return Err(ExtractError::BudgetExceeded);
        }

        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let Some(name_str) = enclosed.to_str() else {
            continue;
        };
        let name = name_str.to_string();
        if is_safe_epub_chapter_name(&name) {
            chapter_map.insert(name, i);
        }
    }

    // Ordena capítulos pela spine do OPF quando disponível; fallback determinístico por nome.
    let mut chapters: Vec<(usize, String)> = Vec::with_capacity(chapter_map.len());
    if let Some(spine) = parse_opf_spine_order(&mut archive) {
        for path in spine {
            if let Some(idx) = chapter_map.remove(&path) {
                chapters.push((idx, path));
            }
        }
    }
    for (name, idx) in chapter_map {
        chapters.push((idx, name));
    }

    let mut combined = String::new();
    let mut is_truncated = false;
    let mut total_decompressed: u64 = 0;
    let max_read = limits.max_entry_bytes.saturating_add(1);

    for (idx, name) in chapters {
        let entry = archive
            .by_index(idx)
            .map_err(|e| ExtractError::ZipError(e.to_string()))?;
        let compressed_sz = entry.compressed_size();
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
        check_compression_ratio(
            &name,
            compressed_sz,
            raw.len() as u64,
            limits.max_compression_ratio,
        )?;

        total_decompressed = total_decompressed.saturating_add(raw.len() as u64);
        if total_decompressed > limits.max_total_decompressed_bytes {
            return Err(ExtractError::BudgetExceeded);
        }

        let html = std::str::from_utf8(&raw).map_err(|_| ExtractError::InvalidUtf8)?;
        let plain = epub_sanitize::html_to_plain_text(html)
            .map_err(|e| ExtractError::Sanitize(e.to_string()))?;
        if !plain.is_empty() {
            let clean_plain = strip_reserved(&plain);
            let sep_len = usize::from(!combined.is_empty());
            let remaining = limits.max_text_bytes.saturating_sub(combined.len());
            if clean_plain.len().saturating_add(sep_len) > remaining {
                if !allow_truncate {
                    return Err(ExtractError::BudgetExceeded);
                }
                if remaining > sep_len {
                    if sep_len == 1 {
                        combined.push('\n');
                    }
                    let (part, _) = truncate_utf8_bytes(&clean_plain, remaining - sep_len);
                    combined.push_str(part);
                }
                is_truncated = true;
                break;
            }
            if sep_len == 1 {
                combined.push('\n');
            }
            combined.push_str(&clean_plain);
        }
    }

    Ok(ExtractedText {
        text: combined,
        is_truncated,
    })
}
