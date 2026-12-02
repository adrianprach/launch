use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::ZonedDateTime;
use jiff::fmt::strtime;

static UUID_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgumentSpec {
    pub name: String,
    pub default: Option<String>,
}

pub struct TemplateContext<'a> {
    pub now: &'a ZonedDateTime,
    pub clipboard: Option<&'a str>,
    pub arguments: &'a HashMap<String, String>,
}

/// Callback resolving `{snippet:NAME}` to a snippet's raw content.
pub type SnippetLookup<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// Callback encoding substituted template values (e.g. URL percent-encoding).
pub type ValueEncoder<'a> = dyn Fn(&str) -> String + 'a;

/// Optional extras for [`render_template_with`]. The defaults keep plain snippet behaviour:
/// `{selection}` and `{snippet:...}` pass through untouched and values are inserted as-is.
#[derive(Default)]
pub struct RenderOptions<'a> {
    /// Text for `{selection}`. `None` leaves the token in place.
    pub selection: Option<&'a str>,
    /// Resolves `{snippet:NAME}` to a snippet's raw content (by keyword or title).
    /// `None` leaves the token in place. Nested snippets are rendered once, without
    /// further `{snippet:...}` expansion, so a snippet can never include itself forever.
    pub snippet_lookup: Option<&'a SnippetLookup<'a>>,
    /// Applied to every substituted value (not to literal template text), e.g. URL encoding.
    pub encode_value: Option<&'a ValueEncoder<'a>>,
}

/// Whether `content` contains the placeholder `{name}` (whitespace inside the braces ignored).
pub fn uses_placeholder(content: &str, name: &str) -> bool {
    let mut pos = 0;
    while let Some(rel_open) = content[pos..].find('{') {
        let open = pos + rel_open;
        let rest = &content[open + 1..];
        let Some(rel_close) = rest.find('}') else {
            break;
        };
        let inner = rest[..rel_close].trim();
        if inner == name || inner.starts_with(&format!("{name}:")) {
            return true;
        }
        pos = open + 1 + rel_close + 1;
    }
    false
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedSnippet {
    pub plain: String,
    pub html: Option<String>,
    pub cursor_rewind_chars: usize,
}

/// Extracts unique `{argument ...}` / `{arg ...}` definitions in first-appearance order.
pub fn extract_arguments(content: &str) -> Vec<ArgumentSpec> {
    let mut specs = Vec::new();
    let mut seen = HashSet::new();
    let mut pos = 0;

    while let Some(rel_open) = content[pos..].find('{') {
        let open = pos + rel_open;
        let rest = &content[open + 1..];
        let Some(rel_close) = rest.find('}') else {
            break;
        };
        let inner = rest[..rel_close].trim();
        if let Some(spec) = parse_argument_token(inner)
            && seen.insert(spec.name.clone())
        {
            specs.push(spec);
        }
        pos = open + 1 + rel_close + 1;
    }

    specs
}

/// Renders snippet placeholders (`{date}`, `{time}`, `{clipboard}`, `{uuid}`, `{cursor}`,
/// `{argument ...}`, `{link ...}`) against `ctx`.
pub fn render_template(content: &str, ctx: &TemplateContext<'_>) -> RenderedSnippet {
    render_template_with(content, ctx, &RenderOptions::default())
}

/// [`render_template`] with [`RenderOptions`]: `{selection}`, `{snippet:NAME}` and a value
/// encoder (quicklinks URL-encode every substituted value this way).
pub fn render_template_with(
    content: &str,
    ctx: &TemplateContext<'_>,
    opts: &RenderOptions<'_>,
) -> RenderedSnippet {
    let mut plain = String::with_capacity(content.len());
    let mut html_buf = String::with_capacity(content.len());
    let mut has_valid_link = false;
    let mut cursor_byte_offset: Option<usize> = None;
    let mut pos = 0;

    while let Some(rel_open) = content[pos..].find('{') {
        let open = pos + rel_open;
        if open > pos {
            let literal = &content[pos..open];
            plain.push_str(literal);
            push_html_text(&mut html_buf, literal);
        }

        let rest = &content[open + 1..];
        let Some(rel_close) = rest.find('}') else {
            let tail = &content[open..];
            plain.push_str(tail);
            push_html_text(&mut html_buf, tail);
            pos = content.len();
            break;
        };

        let inner = &rest[..rel_close];
        let raw_token = &content[open..=open + rel_close];

        match eval_token_with(inner.trim(), ctx, opts) {
            TokenOutcome::Text(val) => {
                let val = match opts.encode_value {
                    Some(encode) => encode(&val),
                    None => val,
                };
                plain.push_str(&val);
                push_html_text(&mut html_buf, &val);
            }
            TokenOutcome::Cursor => {
                if cursor_byte_offset.is_none() {
                    cursor_byte_offset = Some(plain.len());
                }
            }
            TokenOutcome::Link { text, url } => {
                has_valid_link = true;
                plain.push_str(&text);
                html_buf.push_str("<a href=\"");
                push_html_attr(&mut html_buf, &url);
                html_buf.push_str("\">");
                push_html_text(&mut html_buf, &text);
                html_buf.push_str("</a>");
            }
            TokenOutcome::RejectedLink { text } => {
                plain.push_str(&text);
                push_html_text(&mut html_buf, &text);
            }
            TokenOutcome::PassThrough => {
                plain.push_str(raw_token);
                push_html_text(&mut html_buf, raw_token);
            }
        }

        pos = open + 1 + rel_close + 1;
    }

    if pos < content.len() {
        let tail = &content[pos..];
        plain.push_str(tail);
        push_html_text(&mut html_buf, tail);
    }

    let cursor_rewind_chars =
        cursor_byte_offset.map_or(0, |offset| plain[offset..].chars().count());

    RenderedSnippet {
        plain,
        html: has_valid_link.then_some(html_buf),
        cursor_rewind_chars,
    }
}

enum TokenOutcome {
    Text(String),
    Cursor,
    Link { text: String, url: String },
    RejectedLink { text: String },
    PassThrough,
}

fn eval_token_with(
    token: &str,
    ctx: &TemplateContext<'_>,
    opts: &RenderOptions<'_>,
) -> TokenOutcome {
    if token == "selection" {
        return match opts.selection {
            Some(sel) => TokenOutcome::Text(sel.to_owned()),
            None => TokenOutcome::PassThrough,
        };
    }
    if let Some(name) = token.strip_prefix("snippet:") {
        let name = name.trim();
        return match opts.snippet_lookup.and_then(|lookup| lookup(name)) {
            Some(raw) if !name.is_empty() => {
                let nested = RenderOptions {
                    selection: opts.selection,
                    snippet_lookup: None,
                    encode_value: None,
                };
                TokenOutcome::Text(render_template_with(&raw, ctx, &nested).plain)
            }
            _ if opts.snippet_lookup.is_some() => TokenOutcome::Text(String::new()),
            _ => TokenOutcome::PassThrough,
        };
    }
    eval_token(token, ctx)
}

fn eval_token(token: &str, ctx: &TemplateContext<'_>) -> TokenOutcome {
    match token {
        "clipboard" => return TokenOutcome::Text(ctx.clipboard.unwrap_or_default().to_owned()),
        "date" => {
            return TokenOutcome::Text(format_zoned(ctx.now, "%Y-%m-%d").unwrap_or_default());
        }
        "time" => {
            return TokenOutcome::Text(format_zoned(ctx.now, "%H:%M").unwrap_or_default());
        }
        "datetime" => {
            return TokenOutcome::Text(format_zoned(ctx.now, "%Y-%m-%d %H:%M").unwrap_or_default());
        }
        "uuid" | "random:UUID" | "random:uuid" => {
            return TokenOutcome::Text(generate_uuid_v4(ctx.now));
        }
        "cursor" | "cursor-position" => return TokenOutcome::Cursor,
        _ => {}
    }

    if let Some(fmt) = token
        .strip_prefix("date:")
        .or_else(|| token.strip_prefix("time:"))
    {
        let fmt = fmt.trim();
        if !fmt.is_empty()
            && let Some(formatted) = format_zoned(ctx.now, fmt)
        {
            return TokenOutcome::Text(formatted);
        }
        return TokenOutcome::PassThrough;
    }

    if let Some(spec) = parse_argument_token(token) {
        let resolved = ctx
            .arguments
            .get(&spec.name)
            .cloned()
            .or(spec.default)
            .unwrap_or_default();
        return TokenOutcome::Text(resolved);
    }

    if let Some(args) = token.strip_prefix("link")
        && (args.is_empty() || args.starts_with(char::is_whitespace))
    {
        let url = parse_attr(args, "url").unwrap_or_default();
        let text_attr = parse_attr(args, "text");
        let label = text_attr
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(url.as_str())
            .to_owned();
        if is_safe_link_url(&url) {
            return TokenOutcome::Link {
                text: label,
                url: url.trim().to_owned(),
            };
        }
        return TokenOutcome::RejectedLink { text: label };
    }

    TokenOutcome::PassThrough
}

fn format_zoned(now: &ZonedDateTime, fmt: &str) -> Option<String> {
    strtime::format(fmt, now).ok()
}

fn generate_uuid_v4(now: &ZonedDateTime) -> String {
    let seq = UUID_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = now.timestamp().as_nanosecond();
    let pid = std::process::id();

    let mut hasher = blake3::Hasher::new();
    hasher.update(&nanos.to_le_bytes());
    hasher.update(&seq.to_le_bytes());
    hasher.update(&pid.to_le_bytes());
    let digest = hasher.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest.as_bytes()[..16]);

    // RFC 4122 version 4 and variant 10xx bits.
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0],
        b[1],
        b[2],
        b[3],
        b[4],
        b[5],
        b[6],
        b[7],
        b[8],
        b[9],
        b[10],
        b[11],
        b[12],
        b[13],
        b[14],
        b[15]
    )
}

fn parse_argument_token(inner: &str) -> Option<ArgumentSpec> {
    let rest = inner
        .strip_prefix("argument")
        .or_else(|| inner.strip_prefix("arg"))?;
    if rest.trim().is_empty() {
        return Some(ArgumentSpec {
            name: "query".to_owned(),
            default: None,
        });
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let trimmed = rest.trim();

    let name = if let Some(quoted) = parse_attr(trimmed, "name") {
        quoted
    } else if let Some(first_word) = trimmed.split_whitespace().next()
        && !first_word.contains('=')
    {
        first_word.to_owned()
    } else {
        return None;
    };

    let name = name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let default = parse_attr(trimmed, "default");
    Some(ArgumentSpec { name, default })
}

fn parse_attr(attrs: &str, key: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let k_start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'-')
        {
            i += 1;
        }
        let found_key = &attrs[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b'=') {
            i += 1;
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(&quote) = bytes.get(i) else {
            break;
        };
        if quote == b'"' || quote == b'\'' {
            i += 1;
            let val_start = i;
            let mut val = String::new();
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    val.push_str(&attrs[val_start..i]);
                    let esc = bytes[i + 1] as char;
                    val.push(esc);
                    i += 2;
                    return if found_key == key {
                        // Continue scanning if more text follows escape.
                        let tail = scan_quoted_tail(&attrs[i..], quote)?;
                        val.push_str(&tail);
                        Some(val)
                    } else {
                        break;
                    };
                }
                if bytes[i] == quote {
                    if found_key == key {
                        val.push_str(&attrs[val_start..i]);
                        return Some(val);
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            if val_start >= i {
                break;
            }
        } else {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if found_key == key {
                return Some(attrs[val_start..i].to_owned());
            }
        }
    }

    None
}

fn scan_quoted_tail(rest: &str, quote: u8) -> Option<String> {
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((_, ch)) = chars.next() {
        if ch as u32 == u32::from(quote) {
            return Some(out);
        }
        if ch == '\\'
            && let Some((_, esc)) = chars.next()
        {
            out.push(esc);
            continue;
        }
        out.push(ch);
    }
    None
}

fn is_safe_link_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
}

fn push_html_text(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
}

fn push_html_attr(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}
