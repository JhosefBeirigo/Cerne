use std::io::{Cursor, Write};

use extractors::{
    ExtractError, ExtractLimits, extract_docx_text, extract_epub_text,
    extract_epub_text_truncating, extract_html_text, extract_odt_text, extract_plain_text,
    extract_plain_text_truncating,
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

    let trunc = extract_plain_text_truncating(
        "olá mundo".as_bytes(),
        ExtractLimits {
            max_text_bytes: 5,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(trunc.is_truncated);
    assert_eq!(trunc.text, "olá ");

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
fn epub_extract_respects_opf_spine_and_blocks_zip_bombs_and_duplicates() {
    // Spine ordena ch2 ANTES de ch1!
    let container_xml = br#"<?xml version="1.0"?><container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
    let opf_xml = br#"<package><manifest><item id="c1" href="ch1.xhtml"/><item id="c2" href="ch2.xhtml"/></manifest><spine><itemref idref="c2"/><itemref idref="c1"/></spine></package>"#;

    let epub = build_epub(&[
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", container_xml),
        ("OEBPS/content.opf", opf_xml),
        (
            "OEBPS/ch1.xhtml",
            b"<html><body><h1>Cap\xc3\xadtulo 1</h1><script>x()</script><p>In\xc3\xadcio</p></body></html>",
        ),
        ("OEBPS/ch2.xhtml", b"<html><body><p>Pr\xc3\xb3logo</p></body></html>"),
        ("OEBPS/../evil.xhtml", b"<p>traversal</p>"),
        ("__MACOSX/._ch1.xhtml", b"<p>junk</p>"),
    ]);

    let text = extract_epub_text(Cursor::new(&epub), ExtractLimits::default()).unwrap();
    assert_eq!(text, "Prólogo\nCapítulo 1 Início");
    assert!(!text.contains("traversal"));
    assert!(!text.contains("junk"));
    assert!(!text.contains("x()"));

    // Truncamento limpo retorna is_truncated = true
    let trunc = extract_epub_text_truncating(
        Cursor::new(&epub),
        ExtractLimits {
            max_text_bytes: 10,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(trunc.is_truncated);
    assert!(trunc.text.len() <= 10);

    // Razão de compressão > 100:1 bloqueada (200 KiB de 'a' comprime para ~250 bytes -> ~800:1)
    let ratio_payload = vec![b'a'; 200 * 1024];
    let ratio_bomb = build_epub(&[("OEBPS/bomb.xhtml", &ratio_payload)]);
    assert!(matches!(
        extract_epub_text(Cursor::new(&ratio_bomb), ExtractLimits::default()),
        Err(ExtractError::CompressionRatioExceeded { .. })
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
        Err(ExtractError::TooManyEntries(7))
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
}

#[test]
fn docx_and_odt_extract_text_via_quick_xml() {
    let docx = build_epub(&[(
        "word/document.xml",
        br#"<w:document><w:body><w:p><w:r><w:t>Ol&aacute; </w:t></w:r><w:r><w:t>DOCX</w:t></w:r></w:p><w:p><w:r><w:t>Cerne</w:t></w:r></w:p></w:body></w:document>"#,
    )]);
    let docx_res = extract_docx_text(Cursor::new(&docx), ExtractLimits::default()).unwrap();
    assert!(!docx_res.is_truncated);
    assert!(docx_res.text.contains("DOCX"));
    assert!(docx_res.text.contains("Cerne"));

    let odt = build_epub(&[(
        "content.xml",
        br#"<office:document-content><office:body><office:text><text:p>Texto ODT</text:p></office:text></office:body></office:document-content>"#,
    )]);
    let odt_res = extract_odt_text(Cursor::new(&odt), ExtractLimits::default()).unwrap();
    assert_eq!(odt_res.text, "Texto ODT");
}
