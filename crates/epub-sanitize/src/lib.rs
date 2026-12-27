//! Sanitizador defensivo por **allowlist estrita** para XHTML/HTML e CSS de EPUBs.
//!
//! Construído sobre parsers dedicados (`quick-xml` em streaming O(n) + `cssparser`),
//! eliminando risco de DoS quadrático e bypass de `skip_stack`:
//! - Tags permitidas: apenas marcação semântica e tipográfica segura.
//! - `<head>`: preserva estrutura injetando `<meta http-equiv="Content-Security-Policy" .../>`
//!   como primeiro filho e descartando `<link>`, `<meta>`, `<script>`, `<style>` hostis.
//! - Atributos permitidos: apenas lista explícita por tag (sem `on*`, `xml:base`, `srcset`, etc.).
//! - URLs: decodificação de entidades HTML + percent-encoding; `http(s):`/`mailto:` somente
//!   em `<a href>`; recursos (`img src`) apenas relativos dentro do pacote sem `..`.
//! - CSS: tokenizado via `cssparser`, removendo comentários, `@import`, `url()`, `expression()`,
//!   escapes `\`, `position` e `z-index`.

use std::collections::BTreeSet;
use std::fmt;

use cssparser::{Parser, ParserInput, Token};
use quick_xml::Reader;
use quick_xml::events::Event;

pub const MAX_SANITIZE_INPUT_BYTES: usize = 8 * 1024 * 1024; // 8 MiB
pub const MAX_SANITIZE_OUTPUT_BYTES: usize = 16 * 1024 * 1024; // 16 MiB (anti-amplificação)
pub const EPUB_CSP_META: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; script-src 'none'; img-src blob: data:; style-src 'unsafe-inline' blob:; font-src blob:;\" />";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizeError {
    InputTooLarge(usize),
    MalformedXml(String),
}

impl fmt::Display for SanitizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge(n) => {
                write!(
                    f,
                    "entrada HTML/CSS excede limite de {MAX_SANITIZE_INPUT_BYTES} B: {n}"
                )
            }
            Self::MalformedXml(msg) => write!(f, "XHTML malformado rejeitado: {msg}"),
        }
    }
}

impl std::error::Error for SanitizeError {}

const ALLOWED_TAGS: &[&str] = &[
    "html",
    "head",
    "title",
    "body",
    "article",
    "section",
    "nav",
    "aside",
    "header",
    "footer",
    "main",
    "div",
    "span",
    "p",
    "br",
    "hr",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "blockquote",
    "pre",
    "code",
    "em",
    "strong",
    "i",
    "b",
    "u",
    "s",
    "small",
    "sub",
    "sup",
    "mark",
    "abbr",
    "cite",
    "q",
    "ul",
    "ol",
    "li",
    "dl",
    "dt",
    "dd",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "tr",
    "th",
    "td",
    "caption",
    "colgroup",
    "col",
    "figure",
    "figcaption",
    "a",
    "img",
    "ruby",
    "rt",
    "rp",
    "bdi",
    "bdo",
    "wbr",
];

const VOID_TAGS: &[&str] = &[
    "br", "hr", "img", "wbr", "col", "meta", "link", "base", "input", "embed",
];

const SKIP_BODY_TAGS: &[&str] = &[
    "script", "style", "iframe", "object", "embed", "applet", "noscript", "template", "svg",
    "math", "form", "input", "button", "select", "textarea", "option", "audio", "video", "canvas",
    "link", "meta", "base",
];

const ALLOWED_CSS_PROPS: &[&str] = &[
    "color",
    "background-color",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "font-variant",
    "line-height",
    "letter-spacing",
    "word-spacing",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "margin",
    "margin-top",
    "margin-right",
    "margin-bottom",
    "margin-left",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "border",
    "border-top",
    "border-right",
    "border-bottom",
    "border-left",
    "border-collapse",
    "width",
    "max-width",
    "height",
    "max-height",
    "display",
    "vertical-align",
    "list-style-type",
    "white-space",
    "page-break-before",
    "page-break-after",
    "break-before",
    "break-after",
];

fn is_allowed_tag(tag: &str) -> bool {
    ALLOWED_TAGS.contains(&tag)
}

fn is_void_tag(tag: &str) -> bool {
    VOID_TAGS.contains(&tag)
}

fn is_skip_body_tag(tag: &str) -> bool {
    SKIP_BODY_TAGS.contains(&tag)
}

fn is_allowed_attr(tag: &str, attr: &str) -> bool {
    match attr {
        "id" | "class" | "title" | "lang" | "dir" | "style" => true,
        "href" => tag == "a",
        "src" | "alt" | "width" | "height" => tag == "img",
        "colspan" | "rowspan" | "scope" => matches!(tag, "td" | "th"),
        _ => false,
    }
}

fn decode_named_entity(name: &str) -> Option<&'static str> {
    match name {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "colon" => Some(":"),
        "tab" => Some("\t"),
        "newline" => Some("\n"),
        "nbsp" => Some("\u{00A0}"),
        "ndash" => Some("\u{2013}"),
        "mdash" => Some("\u{2014}"),
        "lsquo" => Some("\u{2018}"),
        "rsquo" => Some("\u{2019}"),
        "ldquo" => Some("\u{201C}"),
        "rdquo" => Some("\u{201D}"),
        "hellip" => Some("\u{2026}"),
        "laquo" => Some("\u{00AB}"),
        "raquo" => Some("\u{00BB}"),
        "copy" => Some("\u{00A9}"),
        "reg" => Some("\u{00AE}"),
        "trade" => Some("\u{2122}"),
        "deg" => Some("\u{00B0}"),
        "sect" => Some("\u{00A7}"),
        "ordm" => Some("\u{00BA}"),
        "ordf" => Some("\u{00AA}"),
        // Entidades PT-BR / latinas comuns em EPUBs
        "aacute" => Some("á"),
        "Aacute" => Some("Á"),
        "agrave" => Some("à"),
        "Agrave" => Some("À"),
        "acirc" => Some("â"),
        "Acirc" => Some("Â"),
        "atilde" => Some("ã"),
        "Atilde" => Some("Ã"),
        "auml" => Some("ä"),
        "Auml" => Some("Ä"),
        "eacute" => Some("é"),
        "Eacute" => Some("É"),
        "egrave" => Some("è"),
        "Egrave" => Some("È"),
        "ecirc" => Some("ê"),
        "Ecirc" => Some("Ê"),
        "iacute" => Some("í"),
        "Iacute" => Some("Í"),
        "oacute" => Some("ó"),
        "Oacute" => Some("Ó"),
        "ograve" => Some("ò"),
        "Ograve" => Some("Ò"),
        "ocirc" => Some("ô"),
        "Ocirc" => Some("Ô"),
        "otilde" => Some("õ"),
        "Otilde" => Some("Õ"),
        "uacute" => Some("ú"),
        "Uacute" => Some("Ú"),
        "uuml" => Some("ü"),
        "Uuml" => Some("Ü"),
        "ccedil" => Some("ç"),
        "Ccedil" => Some("Ç"),
        "ntilde" => Some("ñ"),
        "Ntilde" => Some("Ñ"),
        _ => None,
    }
}

/// Decodifica entidades HTML numéricas (`&#123;`, `&#x7a;`) e nomeadas (incluindo acentos PT-BR).
pub fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i + 1..].find(';').filter(|&p| p <= 16) {
                let entity = &input[i + 1..i + 1 + semi_rel];
                if let Some(decoded) = decode_entity(entity) {
                    out.push_str(&decoded);
                    i += semi_rel + 2;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(rest) = entity.strip_prefix('#') {
        let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            rest.parse::<u32>().ok()?
        };
        let ch = char::from_u32(code)?;
        if ch == '\0' || ch == '\x7f' || (ch.is_control() && !matches!(ch, '\t' | '\n' | '\r')) {
            return None;
        }
        return Some(ch.to_string());
    }
    decode_named_entity(entity).map(ToString::to_string)
}

fn percent_decode_ascii(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Verifica se uma URL para recursos internos (`img src`, etc.) é insegura.
/// Permite apenas âncoras `#...` ou caminhos relativos seguros sem `..`, esquema externo ou `\`.
pub fn is_unsafe_url(raw: &str) -> bool {
    is_unsafe_url_inner(raw, false)
}

fn is_unsafe_url_inner(raw: &str, allow_external_link: bool) -> bool {
    let decoded = decode_html_entities(raw);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with('#') {
        return false;
    }

    let normalized: String = trimmed
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    let lower = normalized.to_ascii_lowercase();
    let unescaped = percent_decode_ascii(&lower);

    if lower.starts_with("//")
        || lower.starts_with("\\\\")
        || lower.contains('\\')
        || unescaped.contains('\\')
    {
        return true;
    }

    let first_slash = lower.find('/').unwrap_or(lower.len());
    if let Some(colon) = lower.find(':') {
        if colon < first_slash {
            let scheme = &lower[..colon];
            if allow_external_link && matches!(scheme, "https" | "http" | "mailto") {
                return false;
            }
            return true;
        }
    }

    let check_traversal = |s: &str| {
        let without_q = s.split(['?', '#']).next().unwrap_or(s);
        without_q.starts_with('/')
            || without_q
                .split('/')
                .any(|seg| seg == ".." || seg == "." || seg.is_empty())
    };
    check_traversal(&lower) || check_traversal(&unescaped)
}

fn sanitize_css_declarations(raw: &str) -> String {
    let mut out = String::new();
    let mut input = ParserInput::new(raw);
    let mut parser = Parser::new(&mut input);

    while !parser.is_exhausted() {
        let start = parser.position();
        let prop_name = match parser.next() {
            Ok(Token::Ident(ident)) => ident.to_ascii_lowercase(),
            Ok(Token::Semicolon) => continue,
            Ok(_) => {
                // Pula até o próximo ';'
                while let Ok(tok) = parser.next() {
                    if matches!(tok, Token::Semicolon) {
                        break;
                    }
                }
                continue;
            }
            Err(_) => break,
        };

        if !matches!(parser.next(), Ok(Token::Colon)) {
            while let Ok(tok) = parser.next() {
                if matches!(tok, Token::Semicolon) {
                    break;
                }
            }
            continue;
        }

        let val_start = parser.position();
        let mut forbidden = !ALLOWED_CSS_PROPS.contains(&prop_name.as_str());
        let val_end = loop {
            let before = parser.position();
            match parser.next() {
                Ok(Token::Semicolon) => break before,
                Ok(
                    Token::UnquotedUrl(_)
                    | Token::AtKeyword(_)
                    | Token::CurlyBracketBlock
                    | Token::BadUrl(_)
                    | Token::BadString(_),
                ) => {
                    forbidden = true;
                }
                Ok(Token::Function(name)) => {
                    let lname = name.to_ascii_lowercase();
                    if !matches!(
                        lname.as_str(),
                        "rgb"
                            | "rgba"
                            | "hsl"
                            | "hsla"
                            | "calc"
                            | "min"
                            | "max"
                            | "clamp"
                            | "linear-gradient"
                            | "radial-gradient"
                    ) {
                        forbidden = true;
                    }
                }
                Ok(_) => {}
                Err(_) => break parser.position(),
            }
        };

        let raw_decl = parser.slice(start..val_end);
        if raw_decl.contains('\\') {
            forbidden = true;
        }
        let val_slice = parser.slice(val_start..val_end).trim();
        let val_lower = val_slice.to_ascii_lowercase();
        if val_slice.is_empty()
            || val_slice.contains('\\')
            || val_slice.contains("/*")
            || val_lower.contains("url(")
            || val_lower.contains("expression(")
            || val_lower.contains("javascript:")
            || val_lower.contains("@import")
        {
            forbidden = true;
        }

        if !forbidden {
            out.push_str(&prop_name);
            out.push_str(": ");
            out.push_str(val_slice);
            out.push(';');
        }
    }
    out
}

/// Sanitiza declarações CSS inline (`style="..."`) usando `cssparser`.
pub fn sanitize_css(css: &str) -> Result<String, SanitizeError> {
    if css.len() > MAX_SANITIZE_INPUT_BYTES {
        return Err(SanitizeError::InputTooLarge(css.len()));
    }
    Ok(sanitize_css_declarations(css))
}

/// Sanitiza uma folha de estilo `.css` completa usando `cssparser::StyleSheetParser` (Servo),
/// descartando at-rules (`@import`, `@font-face`, `@media`, etc.), seletores inseguros e
/// propriedades fora da allowlist.
pub fn sanitize_stylesheet(css: &str) -> Result<String, SanitizeError> {
    use cssparser::{AtRuleParser, CowRcStr, ParseError, QualifiedRuleParser, StyleSheetParser};

    if css.len() > MAX_SANITIZE_INPUT_BYTES {
        return Err(SanitizeError::InputTooLarge(css.len()));
    }

    struct RuleSanitizer;

    impl<'i> AtRuleParser<'i> for RuleSanitizer {
        type Prelude = ();
        type AtRule = Option<String>;
        type Error = ();

        fn parse_prelude<'t>(
            &mut self,
            _name: CowRcStr<'i>,
            _input: &mut Parser<'i, 't>,
        ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
            Err(_input.new_custom_error(()))
        }
    }

    impl<'i> QualifiedRuleParser<'i> for RuleSanitizer {
        type Prelude = String;
        type QualifiedRule = Option<String>;
        type Error = ();

        fn parse_prelude<'t>(
            &mut self,
            input: &mut Parser<'i, 't>,
        ) -> Result<Self::Prelude, ParseError<'i, Self::Error>> {
            let start = input.position();
            while input.next().is_ok() {}
            let sel = input.slice_from(start).trim().to_string();
            if sel.is_empty()
                || sel.starts_with('@')
                || sel.contains('\\')
                || sel.contains("/*")
                || sel.contains('<')
                || sel.contains('>')
                || sel.len() > 256
            {
                return Err(input.new_custom_error(()));
            }
            Ok(sel)
        }

        fn parse_block<'t>(
            &mut self,
            selector: Self::Prelude,
            _start: &cssparser::ParserState,
            input: &mut Parser<'i, 't>,
        ) -> Result<Self::QualifiedRule, ParseError<'i, Self::Error>> {
            let start = input.position();
            while input.next().is_ok() {}
            let block = input.slice_from(start);
            let decls = sanitize_css_declarations(block);
            if decls.is_empty() {
                Ok(None)
            } else {
                Ok(Some(format!("{selector} {{ {decls} }}\n")))
            }
        }
    }

    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    let mut sanitizer = RuleSanitizer;
    let mut out = String::new();
    for item in StyleSheetParser::new(&mut parser, &mut sanitizer) {
        if let Ok(Some(rule)) = item {
            out.push_str(&rule);
            if out.len() > MAX_SANITIZE_OUTPUT_BYTES {
                return Err(SanitizeError::InputTooLarge(out.len()));
            }
        }
    }
    Ok(out)
}

fn escape_html_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn escape_attr_value(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn local_tag_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let local = s.rsplit(':').next().unwrap_or(&s);
    local.to_ascii_lowercase()
}

/// Sanitiza XHTML/HTML por allowlist estrita usando `quick-xml` (O(n) garantido).
/// Injeta `<meta http-equiv="Content-Security-Policy" ... />` como primeiro filho de `<head>`.
pub fn sanitize_html(html: &str) -> Result<String, SanitizeError> {
    if html.len() > MAX_SANITIZE_INPUT_BYTES {
        return Err(SanitizeError::InputTooLarge(html.len()));
    }

    let mut reader = Reader::from_str(html);
    reader.config_mut().check_end_names = false;
    reader.config_mut().expand_empty_elements = false;

    let mut out = String::with_capacity(html.len().min(65_536));
    let mut skip_stack: Vec<String> = Vec::new();
    let mut csp_injected = false;

    loop {
        if out.len() > MAX_SANITIZE_OUTPUT_BYTES {
            return Err(SanitizeError::InputTooLarge(out.len()));
        }
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let tag = local_tag_name(e.name().as_ref());
                if !skip_stack.is_empty() {
                    if !is_void_tag(&tag) {
                        skip_stack.push(tag);
                    }
                    continue;
                }
                if is_skip_body_tag(&tag) {
                    if !is_void_tag(&tag) {
                        skip_stack.push(tag);
                    }
                    continue;
                }
                if is_allowed_tag(&tag) {
                    emit_start_tag(&tag, &e, false, &mut out);
                    if tag == "head" && !csp_injected {
                        out.push_str(EPUB_CSP_META);
                        csp_injected = true;
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if !skip_stack.is_empty() {
                    continue;
                }
                let tag = local_tag_name(e.name().as_ref());
                if is_skip_body_tag(&tag) || !is_allowed_tag(&tag) {
                    continue;
                }
                if tag == "head" {
                    out.push_str("<head>");
                    if !csp_injected {
                        out.push_str(EPUB_CSP_META);
                        csp_injected = true;
                    }
                    out.push_str("</head>");
                } else {
                    emit_start_tag(&tag, &e, true, &mut out);
                }
            }
            Ok(Event::End(e)) => {
                let tag = local_tag_name(e.name().as_ref());
                if !skip_stack.is_empty() {
                    // Só fecha se corresponder ao topo da pilha (evita saída prematura em tags aninhadas).
                    if skip_stack.last().is_some_and(|top| top == &tag) {
                        skip_stack.pop();
                    }
                    continue;
                }
                if is_allowed_tag(&tag) && !is_void_tag(&tag) {
                    out.push_str("</");
                    out.push_str(&tag);
                    out.push('>');
                }
            }
            Ok(Event::Text(e)) => {
                if !skip_stack.is_empty() {
                    continue;
                }
                let raw = String::from_utf8_lossy(e.as_ref());
                let decoded = decode_html_entities(&raw);
                out.push_str(&escape_html_text(&decoded));
            }
            Ok(Event::CData(e)) => {
                if !skip_stack.is_empty() {
                    continue;
                }
                let raw = String::from_utf8_lossy(e.as_ref());
                out.push_str(&escape_html_text(&raw));
            }
            Ok(Event::GeneralRef(e)) => {
                if !skip_stack.is_empty() {
                    continue;
                }
                let entity = String::from_utf8_lossy(e.as_ref());
                if let Some(decoded) = decode_entity(&entity) {
                    out.push_str(&escape_html_text(&decoded));
                }
            }
            // Descarta comentários, DOCTYPE, PIs (`<?xml ...?>`) e declarações XXE.
            Ok(Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_)) => {}
            Err(_) => {
                // Erro de sintaxe XML (ex.: '<' solto): encerra sem loop quadrático.
                break;
            }
        }
    }

    if !csp_injected && !out.is_empty() {
        out.insert_str(0, EPUB_CSP_META);
    }

    Ok(out)
}

fn emit_start_tag(
    tag: &str,
    e: &quick_xml::events::BytesStart<'_>,
    self_closing: bool,
    out: &mut String,
) {
    out.push('<');
    out.push_str(tag);

    let mut seen_attrs = BTreeSet::new();
    for attr in e.attributes().flatten() {
        let name = String::from_utf8_lossy(attr.key.as_ref()).to_ascii_lowercase();
        if !is_allowed_attr(tag, &name) || !seen_attrs.insert(name.clone()) {
            continue;
        }
        let raw_val = String::from_utf8_lossy(attr.value.as_ref());
        let val = decode_html_entities(&raw_val);
        let cleaned = match name.as_str() {
            "href" => {
                if is_unsafe_url_inner(&val, true) {
                    continue;
                }
                val.chars().filter(|c| !c.is_control()).collect()
            }
            "src" => {
                if is_unsafe_url_inner(&val, false) {
                    continue;
                }
                val.chars().filter(|c| !c.is_control()).collect()
            }
            "style" => {
                let css = sanitize_css_declarations(&val);
                if css.is_empty() {
                    continue;
                }
                css
            }
            _ => val,
        };
        out.push(' ');
        out.push_str(&name);
        out.push_str("=\"");
        out.push_str(&escape_attr_value(&cleaned));
        out.push('"');
    }

    if self_closing || is_void_tag(tag) {
        out.push_str(" />");
    } else {
        out.push('>');
    }
}

/// Extrai texto puro de XHTML/HTML (via `sanitize_html` + `quick-xml`) para indexação FTS5.
pub fn html_to_plain_text(html: &str) -> Result<String, SanitizeError> {
    let clean = sanitize_html(html)?;
    let mut reader = Reader::from_str(&clean);
    reader.config_mut().check_end_names = false;

    let mut out = String::with_capacity(clean.len().min(65_536));
    let mut in_head = false;
    let mut last_was_space = true;

    let push_word_text = |text: &str, out: &mut String, last_was_space: &mut bool| {
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !*last_was_space {
                    out.push(' ');
                    *last_was_space = true;
                }
            } else {
                out.push(ch);
                *last_was_space = false;
            }
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Eof) => break,
            Ok(Event::Start(e)) => {
                let tag = local_tag_name(e.name().as_ref());
                if tag == "head" {
                    in_head = true;
                } else if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            Ok(Event::End(e)) => {
                let tag = local_tag_name(e.name().as_ref());
                if tag == "head" {
                    in_head = false;
                } else if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            Ok(Event::Empty(_)) => {
                if !last_was_space {
                    out.push(' ');
                    last_was_space = true;
                }
            }
            Ok(Event::Text(e)) if !in_head => {
                let raw = String::from_utf8_lossy(e.as_ref());
                let decoded = decode_html_entities(&raw);
                push_word_text(&decoded, &mut out, &mut last_was_space);
            }
            Ok(Event::GeneralRef(e)) if !in_head => {
                let entity = String::from_utf8_lossy(e.as_ref());
                if let Some(decoded) = decode_entity(&entity) {
                    push_word_text(&decoded, &mut out, &mut last_was_space);
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }

    Ok(out.trim().to_string())
}
