//! Sanitização defensiva por **allowlist estrita** para HTML/XHTML e CSS de EPUBs.
//!
//! Política de segurança:
//! - Apenas tags estruturais/tipográficas seguras são emitidas (`ALLOWED_TAGS`).
//! - Elementos perigosos/raw-text (`script`, `style`, `svg`, `math`, `iframe`, `object`, `embed`,
//!   `form`, `textarea`, `button`, `noscript`, `head`, `title`, etc.) têm tag e corpo descartados
//!   usando pilha/contador de profundidade (com tratamento correto de tags void como `embed`).
//! - Apenas atributos explicitamente permitidos por tag são emitidos (`href` somente em `a`,
//!   `src`/`alt` somente em `img`, etc.).
//! - URLs (`is_unsafe_url`) usam **allowlist estrita**: somente `""`, `#fragmento` ou caminhos
//!   relativos locais seguros (sem `:`, sem `\`, sem `/` inicial, sem `..` mesmo após decodificar
//!   entidades HTML e percent-encoding).
//! - CSS (`sanitize_css`): remove comentários `/*...*/`, rejeita qualquer escape `\`, e permite
//!   apenas propriedades tipográficas seguras sem `url()`, `image-set()`, `expression()`, `@import`, etc.

use std::fmt;

pub const MAX_SANITIZE_INPUT_BYTES: usize = 8 * 1024 * 1024; // 8 MiB

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizeError {
    InputTooLarge(usize),
}

impl fmt::Display for SanitizeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputTooLarge(n) => {
                write!(
                    f,
                    "entrada excede o teto de sanitização ({MAX_SANITIZE_INPUT_BYTES} B): {n}"
                )
            }
        }
    }
}

impl std::error::Error for SanitizeError {}

const ALLOWED_TAGS: &[&str] = &[
    "html", "body", "article", "section", "nav", "aside", "header", "footer", "main", "h1", "h2",
    "h3", "h4", "h5", "h6", "p", "div", "span", "em", "strong", "i", "b", "u", "s", "small",
    "mark", "sup", "sub", "abbr", "cite", "q", "blockquote", "pre", "code", "ul", "ol", "li",
    "dl", "dt", "dd", "table", "caption", "thead", "tbody", "tfoot", "tr", "th", "td", "figure",
    "figcaption", "a", "img", "br", "hr",
];

const VOID_TAGS: &[&str] = &["br", "hr", "img", "embed", "base", "link", "meta", "input", "param", "source", "track", "area", "col", "wbr"];

/// Tags cujo **corpo inteiro** deve ser descartado (não-void).
const SKIP_BODY_TAGS: &[&str] = &[
    "script", "style", "iframe", "object", "applet", "noembed", "noscript", "noframes", "svg",
    "math", "form", "textarea", "button", "select", "template", "title", "xmp", "head", "frameset",
    "frame", "portal", "video", "audio",
];

/// Propriedades CSS tipográficas seguras permitidas em `style` e `sanitize_css`.
const ALLOWED_CSS_PROPS: &[&str] = &[
    "color",
    "background-color",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "letter-spacing",
    "word-spacing",
    "line-height",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "vertical-align",
    "white-space",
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
    "border-color",
    "border-style",
    "border-width",
    "border-radius",
    "border-collapse",
    "border-spacing",
    "list-style",
    "list-style-type",
    "list-style-position",
    "display",
    "width",
    "max-width",
    "min-width",
    "height",
    "max-height",
    "min-height",
    "break-before",
    "break-after",
    "break-inside",
    "page-break-before",
    "page-break-after",
    "page-break-inside",
];

/// Decodifica entidades HTML comuns e numéricas (`&#106;`, `&#x6a;`, `&colon;`, `&lt;`, `&gt;`, `&amp;`, `&quot;`, `&apos;`, `&nbsp;`, `&sol;`).
pub fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';') else {
            out.push('&');
            out.push_str(after);
            return out;
        };
        if semi == 0 || semi > 12 {
            out.push('&');
            rest = after;
            continue;
        }
        let ent = &after[..semi];
        let decoded = if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
            u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = ent.strip_prefix('#') {
            dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            match ent.to_ascii_lowercase().as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "colon" => Some(':'),
                "sol" => Some('/'),
                "bsol" => Some('\\'),
                "tab" => Some('\t'),
                "newline" => Some('\n'),
                "period" => Some('.'),
                _ => None,
            }
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn percent_decode_lossy(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Remove comentários CSS `/* ... */`.
fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("*/") {
            Some(end) => rest = &after[end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Sanitiza declarações CSS (inline `style` ou folhas simples) usando **allowlist estrita de propriedades**.
/// Decodifica entidades HTML, remove comentários, rejeita escapes `\` e funções/URLs externas.
pub fn sanitize_css(css: &str) -> Result<String, SanitizeError> {
    if css.len() > MAX_SANITIZE_INPUT_BYTES {
        return Err(SanitizeError::InputTooLarge(css.len()));
    }
    let decoded = decode_html_entities(css);
    let no_comments = strip_css_comments(&decoded);

    let mut out = String::new();
    for decl in no_comments.split(';') {
        let trimmed = decl.trim();
        if trimmed.is_empty() || trimmed.contains('\\') || trimmed.contains('{') || trimmed.contains('}') {
            continue;
        }
        let Some((prop_raw, val_raw)) = trimmed.split_once(':') else {
            continue;
        };
        let prop = prop_raw.trim().to_ascii_lowercase();
        let val = val_raw.trim();
        let val_lower = val.to_ascii_lowercase();

        if !ALLOWED_CSS_PROPS.contains(&prop.as_str()) {
            continue;
        }
        if val.is_empty()
            || val_lower.contains("url(")
            || val_lower.contains("image-set(")
            || val_lower.contains("cross-fade(")
            || val_lower.contains("element(")
            || val_lower.contains("src(")
            || val_lower.contains("expression(")
            || val_lower.contains("javascript:")
            || val_lower.contains("vbscript:")
            || val_lower.contains("@import")
            || val_lower.contains("@namespace")
            || val_lower.contains("@charset")
            || val_lower.contains("behavior")
            || val_lower.contains("-moz-binding")
        {
            continue;
        }
        out.push_str(&prop);
        out.push_str(": ");
        out.push_str(val);
        out.push(';');
    }
    Ok(out)
}

/// Allowlist estrita de URLs para EPUB: permite apenas `""`, `#fragmento` ou caminho relativo
/// seguro dentro do pacote (sem esquemas `:`, sem `\`, sem `/` inicial, sem `..`).
pub fn is_unsafe_url(raw: &str) -> bool {
    let entity_decoded = decode_html_entities(raw);
    let filtered: String = entity_decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    if filtered.is_empty() {
        return false;
    }
    if filtered.starts_with('#') {
        return false;
    }
    let pct = percent_decode_lossy(&filtered);
    // Qualquer esquema (`:`), barra invertida (`\`), barra inicial (`/` ou `//`) é rejeitado.
    if pct.contains(':') || pct.contains('\\') || pct.starts_with('/') {
        return true;
    }
    // Rejeita qualquer segmento `..` antes ou depois da query/fragmento.
    let path_only = pct.split(['?', '#']).next().unwrap_or(&pct);
    if path_only.split('/').any(|seg| seg == "..") {
        return true;
    }
    // Rejeita se ainda houver `%` suspeito codificando `/` ou `\` ou `:`.
    let lower = filtered.to_ascii_lowercase();
    lower.contains("%2f") || lower.contains("%5c") || lower.contains("%3a")
}

fn is_valid_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_allowed_attr(tag: &str, attr: &str) -> bool {
    match attr {
        "class" | "id" | "lang" | "dir" | "style" | "role" | "title" => true,
        "href" => tag == "a",
        "src" | "alt" | "width" | "height" => tag == "img",
        "colspan" | "rowspan" | "scope" => matches!(tag, "td" | "th"),
        "start" | "type" => tag == "ol",
        _ => false,
    }
}

/// Encontra o próximo `>` respeitando aspas simples/duplas dentro de uma tag de abertura.
fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, b) in s.bytes().enumerate() {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

/// Escapa `&`, `<`, `>`, `"` para manter validade XHTML/XML.
fn push_escaped_attr(out: &mut String, val: &str) {
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

/// Sanitiza um documento XHTML/HTML de capítulo EPUB usando allowlist estrita de tags/atributos.
pub fn sanitize_html(html: &str) -> Result<String, SanitizeError> {
    if html.len() > MAX_SANITIZE_INPUT_BYTES {
        return Err(SanitizeError::InputTooLarge(html.len()));
    }

    let mut out = String::with_capacity(html.len());
    let mut i = 0usize;
    let bytes = html.as_bytes();
    let mut skip_stack: Vec<&'static str> = Vec::new();

    while i < bytes.len() {
        if bytes[i] != b'<' {
            let next_lt = html[i..].find('<').map_or(bytes.len(), |off| i + off);
            if skip_stack.is_empty() {
                out.push_str(&html[i..next_lt]);
            }
            i = next_lt;
            continue;
        }

        // Quando dentro de tag bloqueada (ex.: <script> ou <style>), ignora comentários/declarações
        // e procura apenas o fechamento correspondente.
        if let Some(&top) = skip_stack.last() {
            if html[i..].starts_with("</") {
                if let Some(gt_rel) = html[i..].find('>') {
                    let close_name = html[i + 2..i + gt_rel].trim().to_ascii_lowercase();
                    if close_name == top {
                        skip_stack.pop();
                    }
                    i += gt_rel + 1;
                    continue;
                }
                break;
            }
            // Se não for raw-text (<script>/<style>), empilha tags aninhadas de mesmo nome.
            if top != "script" && top != "style" && !html[i..].starts_with("<!") && !html[i..].starts_with("<?") {
                if let Some(gt_rel) = find_tag_end(&html[i..]) {
                    let tag_raw = html[i + 1..i + gt_rel].trim();
                    let name_end = tag_raw
                        .find(|c: char| c.is_whitespace() || c == '/')
                        .unwrap_or(tag_raw.len());
                    if tag_raw[..name_end].to_ascii_lowercase() == top && !tag_raw.ends_with('/') {
                        skip_stack.push(top);
                    }
                    i += gt_rel + 1;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        // Comentários HTML/XML.
        if html[i..].starts_with("<!--") {
            let after = &html[i + 4..];
            if after.starts_with('>') {
                i += 5;
            } else if after.starts_with("->") {
                i += 6;
            } else {
                let end = after.find("-->").map_or(bytes.len(), |off| i + 4 + off + 3);
                i = end;
            }
            continue;
        }

        // <!DOCTYPE ... [ ... ] > ou <?xml ... ?>
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            let mut bracket_depth = 0usize;
            let mut quote: Option<u8> = None;
            let mut end = bytes.len();
            for (off, b) in html[i + 2..].bytes().enumerate() {
                match quote {
                    Some(q) if b == q => quote = None,
                    Some(_) => {}
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'[' => bracket_depth += 1,
                    None if b == b']' && bracket_depth > 0 => bracket_depth -= 1,
                    None if b == b'>' && bracket_depth == 0 => {
                        end = i + 2 + off + 1;
                        break;
                    }
                    None => {}
                }
            }
            i = end;
            continue;
        }

        let Some(gt_rel) = find_tag_end(&html[i..]) else {
            // `<` solto sem `>` até o EOF: preserva como texto escapado.
            out.push_str("&lt;");
            i += 1;
            continue;
        };
        let tag_raw = &html[i + 1..i + gt_rel];
        i += gt_rel + 1;

        let trimmed = tag_raw.trim();
        let is_closing = trimmed.starts_with('/');
        let inner = if is_closing {
            trimmed[1..].trim()
        } else {
            trimmed
        };
        let tag_name_end = inner
            .find(|c: char| c.is_whitespace() || c == '/')
            .unwrap_or(inner.len());
        let tag_name = inner[..tag_name_end].to_ascii_lowercase();
        if !is_valid_name(&tag_name) {
            continue;
        }

        if let Some(&skip_tag) = SKIP_BODY_TAGS.iter().find(|&&t| t == tag_name.as_str()) {
            if !is_closing {
                skip_stack.push(skip_tag);
            }
            continue;
        }

        if !ALLOWED_TAGS.contains(&tag_name.as_str()) {
            continue;
        }

        if is_closing {
            if !VOID_TAGS.contains(&tag_name.as_str()) {
                out.push_str("</");
                out.push_str(&tag_name);
                out.push('>');
            }
            continue;
        }

        let self_closing = inner.ends_with('/') || VOID_TAGS.contains(&tag_name.as_str());
        let attrs_src = inner[tag_name_end..].trim();
        let attrs_src = if inner.ends_with('/') {
            attrs_src.strip_suffix('/').unwrap_or(attrs_src).trim()
        } else {
            attrs_src
        };
        let clean_attrs = sanitize_attributes(&tag_name, attrs_src);

        out.push('<');
        out.push_str(&tag_name);
        if !clean_attrs.is_empty() {
            out.push(' ');
            out.push_str(&clean_attrs);
        }
        if self_closing {
            out.push_str(" /");
        }
        out.push('>');
    }

    Ok(out)
}

fn sanitize_attributes(tag: &str, attrs: &str) -> String {
    let mut out = String::new();
    let mut rest = attrs;

    while !rest.is_empty() {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        if name_end == 0 {
            let step = rest.chars().next().map_or(1, char::len_utf8);
            rest = &rest[step..];
            continue;
        }
        let name_lower = rest[..name_end].to_ascii_lowercase();
        rest = rest[name_end..].trim_start();

        let value = if let Some(after_eq) = rest.strip_prefix('=') {
            let v_src = after_eq.trim_start();
            if let Some(q) = v_src.as_bytes().first().copied().filter(|&b| b == b'"' || b == b'\'') {
                let inner = &v_src[1..];
                match inner.find(q as char) {
                    Some(end) => {
                        rest = &inner[end + 1..];
                        Some(&inner[..end])
                    }
                    None => {
                        rest = "";
                        Some(inner)
                    }
                }
            } else {
                let v_end = v_src.find(char::is_whitespace).unwrap_or(v_src.len());
                rest = &v_src[v_end..];
                Some(&v_src[..v_end])
            }
        } else {
            None
        };

        if !is_valid_name(&name_lower) || !is_allowed_attr(tag, &name_lower) {
            continue;
        }

        if let Some(raw_val) = value {
            let decoded = decode_html_entities(raw_val);
            if matches!(name_lower.as_str(), "href" | "src") && is_unsafe_url(&decoded) {
                continue;
            }
            let rendered_val = if name_lower == "style" {
                match sanitize_css(&decoded) {
                    Ok(c) if !c.is_empty() => c,
                    _ => continue,
                }
            } else {
                decoded
            };
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(&name_lower);
            out.push_str("=\"");
            push_escaped_attr(&mut out, &rendered_val);
            out.push('"');
        }
    }
    out
}

/// Extrai texto puro de um fragmento XHTML/HTML sem executar `sanitize_css`,
/// descartando tags de corpo ignorado e decodificando entidades HTML.
pub fn html_to_plain_text(html: &str) -> Result<String, SanitizeError> {
    let clean = sanitize_html(html)?;
    let mut out = String::with_capacity(clean.len() / 2);
    let mut in_tag = false;
    let mut last_space = true;
    for ch in clean.chars() {
        match ch {
            '<' => {
                in_tag = true;
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => {
                if ch.is_whitespace() {
                    if !last_space {
                        out.push(' ');
                        last_space = true;
                    }
                } else {
                    out.push(ch);
                    last_space = false;
                }
            }
            _ => {}
        }
    }
    Ok(decode_html_entities(out.trim()))
}
