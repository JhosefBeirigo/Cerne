use std::io::{Cursor, Write};

use extractors::{
    ExtractError, ExtractLimits, extract_epub_text, extract_html_text, extract_plain_text,
};
use zip::write::SimpleFileOptions;

fn build_epub(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();
        for &(name, data) in entries {
            zip.start_file(name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn plain_and_html_extract_strip_reserved_and_enforce_budget() {
    let text = extract_plain_text(b"ol\xc3\xa1\0mundo\x02!\x03", ExtractLimits::default()).unwrap();
    assert_eq!(text, "olá mundo ! ");

    assert!(matches!(
        extract_plain_text(
            b"123456",
            ExtractLimits {
                max_text_bytes: 5,
                ..Default::default()
            }
        ),
        Err(ExtractError::BudgetExceeded)
    ));
    assert!(matches!(
        extract_html_text(
            b"<p>123456</p>",
            ExtractLimits {
                max_entry_bytes: 5,
                ..Default::default()
            }
        ),
        Err(ExtractError::BudgetExceeded)
    ));
    assert!(matches!(
        extract_plain_text(&[0xFF, 0xFE], ExtractLimits::default()),
        Err(ExtractError::InvalidUtf8)
    ));

    let html = b"<p>Cap 1</p><script>evil()</script><p>Texto</p>";
    let out = extract_html_text(html, ExtractLimits::default()).unwrap();
    assert_eq!(out, "Cap 1 Texto");
}

#[test]
fn epub_extract_reads_chapters_and_blocks_zip_bombs() {
    let epub = build_epub(&[
        ("mimetype", b"application/epub+zip"),
        (
            "OEBPS/ch1.xhtml",
            b"<html><body><h1>Cap\xc3\xadtulo 1</h1><script>x()</script><p>In\xc3\xadcio</p></body></html>",
        ),
        ("OEBPS/ch2.xhtml", b"<html><body><p>Fim</p></body></html>"),
        ("OEBPS/../evil.xhtml", b"<p>traversal</p>"),
        ("__MACOSX/._ch1.xhtml", b"<p>junk</p>"),
    ]);

    let text = extract_epub_text(Cursor::new(&epub), ExtractLimits::default()).unwrap();
    assert_eq!(text, "Capítulo 1 Início\nFim");
    assert!(!text.contains("traversal"));
    assert!(!text.contains("junk"));
    assert!(!text.contains("x()"));

    // Orçamento global de bytes descomprimidos mesmo quando plain == "".
    let empty_text_bomb = build_epub(&[
        ("OEBPS/c1.xhtml", b"<!-- 12345678901234567890 -->"),
        ("OEBPS/c2.xhtml", b"<!-- 12345678901234567890 -->"),
    ]);
    assert!(matches!(
        extract_epub_text(
            Cursor::new(&empty_text_bomb),
            ExtractLimits {
                max_total_decompressed_bytes: 30,
                ..Default::default()
            }
        ),
        Err(ExtractError::BudgetExceeded)
    ));

    // Limite de entradas e tamanho do arquivo.
    assert!(matches!(
        extract_epub_text(
            Cursor::new(&epub),
            ExtractLimits {
                max_epub_entries: 2,
                ..Default::default()
            }
        ),
        Err(ExtractError::TooManyEntries(5))
    ));
    assert!(matches!(
        extract_epub_text(
            Cursor::new(&epub),
            ExtractLimits {
                max_archive_bytes: 10,
                ..Default::default()
            }
        ),
        Err(ExtractError::ArchiveTooLarge(_))
    ));

    // max_entry_bytes = u64::MAX não faz overflow/panic.
    assert!(
        extract_epub_text(
            Cursor::new(&epub),
            ExtractLimits {
                max_entry_bytes: u64::MAX,
                ..Default::default()
            }
        )
        .is_ok()
    );
}
