use epub_sanitize::{
    MAX_SANITIZE_INPUT_BYTES, SanitizeError, decode_html_entities, html_to_plain_text,
    is_unsafe_url, sanitize_css, sanitize_html,
};

#[test]
fn sanitize_html_allowlist_and_bypasses() {
    let hostile = r##"
        <?xml version="1.0"?>
        <!DOCTYPE html [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
        <html xmlns="http://www.w3.org/1999/xhtml">
          <head><link rel="stylesheet" href="https://evil.com/a.css"/><meta http-equiv="refresh" content="0;url=https://evil.com"/></head>
          <body onload="alert(1)">
            <script><!-- comment -->alert('xss')</script>
            <iframe src="https://evil.com"><iframe src="x">nested</iframe>still-blocked</iframe>
            <svg><animate attributeName="href" values="javascript:alert(1)"/></svg>
            <form action="https://evil.com"><input name="x"/><textarea>secret</textarea><button>ok</button></form>
            <embed src="x.swf">
            <p class="texto" xml:base="https://evil.com/" style="color: red; @/**/import 'x'; background: url('https://evil.com/track.png'); width: exp/**/ression(alert(1))">
              Olá <a href="java&#x73;cript&colon;alert(1)">ruim</a> e <a href="#cap2">bom</a>!
            </p>
            <img src="../fora.png" srcset="https://evil.com/x.png" onerror="boom()"/>
          </body>
        </html>
    "##;

    let clean = sanitize_html(hostile).unwrap();
    assert!(!clean.contains("script"));
    assert!(!clean.contains("alert"));
    assert!(!clean.contains("iframe"));
    assert!(!clean.contains("still-blocked"));
    assert!(!clean.contains("svg"));
    assert!(!clean.contains("animate"));
    assert!(!clean.contains("form"));
    assert!(!clean.contains("secret"));
    assert!(!clean.contains("embed"));
    assert!(!clean.contains("onload"));
    assert!(!clean.contains("onerror"));
    assert!(!clean.contains("xml:base"));
    assert!(!clean.contains("srcset"));
    assert!(!clean.contains("javascript"));
    assert!(!clean.contains("https://evil.com"));
    assert!(!clean.contains("expression"));
    assert!(!clean.contains("../fora.png"));
    assert!(!clean.contains("]>"));
    assert!(clean.contains("href=\"#cap2\""));
    assert!(clean.contains("color: red;"));
    assert!(clean.contains("class=\"texto\""));

    let plain = html_to_plain_text(hostile).unwrap();
    assert!(plain.contains("Olá"));
    assert!(plain.contains("bom"));
    assert!(!plain.contains("]>"));
    assert!(!plain.contains("secret"));
    assert!(!plain.contains("still-blocked"));
}

#[test]
fn sanitize_css_entities_and_url_allowlist() {
    let css = "@/**/import url('https://evil.com/x.css'); color: #222; background: url(https://x.com/p); width: exp/**/ression(1); font-size: 14px; position: fixed; z-index: 999;";
    let clean = sanitize_css(css).unwrap();
    assert_eq!(clean, "color: #222;font-size: 14px;");
    assert!(sanitize_css("color: \\72 ed; font-size: 12px;").unwrap().contains("font-size: 12px;"));
    assert!(!sanitize_css("color: \\72 ed;").unwrap().contains("color"));

    assert_eq!(decode_html_entities("java&#x73;cript&colon;1"), "javascript:1");

    assert!(is_unsafe_url("JaVaScRiPt:alert(1)"));
    assert!(is_unsafe_url("java&#x73;cript&colon;alert(1)"));
    assert!(is_unsafe_url("https://example.com"));
    assert!(is_unsafe_url("//example.com/a.png"));
    assert!(is_unsafe_url("\\\\example.com/a.png"));
    assert!(is_unsafe_url("tauri://localhost/secret"));
    assert!(is_unsafe_url("../secret"));
    assert!(is_unsafe_url("%2e%2e%2fsecret"));
    assert!(is_unsafe_url("data:text/html,<script>"));
    assert!(!is_unsafe_url(""));
    assert!(!is_unsafe_url("#secao-1"));
    assert!(!is_unsafe_url("chap2.xhtml"));

    let huge = "a".repeat(MAX_SANITIZE_INPUT_BYTES + 1);
    assert!(matches!(
        sanitize_html(&huge),
        Err(SanitizeError::InputTooLarge(_))
    ));
}
