//! Quicklinks: saved URL templates with `{argument}`/`{clipboard}`/`{date}`/`{snippet:…}`
//! placeholders, plus the embedded web-search bang table (`websearch`).
//!
//! Placeholders are rendered by the snippets template engine (`launch_snippets`), with every
//! substituted value URL-encoded. Nothing here touches the network or AppKit: opening a URL is
//! the app's job (NSWorkspace, on explicit user action only).

pub mod store;
pub mod websearch;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::ZonedDateTime;
use launch_snippets::{
    ArgumentSpec, RenderOptions, SnippetLookup, TemplateContext, extract_arguments,
    render_template_with, uses_placeholder,
};
use serde::{Deserialize, Serialize};

pub use store::{QuicklinkSettings, QuicklinkStore};
pub use websearch::{BANGS, Bang, BangQuery, SearchEngine, WebRow, WebRows, parse_bang, web_rows};

/// Icon shown on a quicklink's 22pt tile. `Auto` draws the first letter of the name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuicklinkIcon {
    #[default]
    Auto,
    Link,
    Search,
    Globe,
    Code,
    Terminal,
    Document,
}

impl QuicklinkIcon {
    pub const ALL: [QuicklinkIcon; 7] = [
        QuicklinkIcon::Auto,
        QuicklinkIcon::Link,
        QuicklinkIcon::Search,
        QuicklinkIcon::Globe,
        QuicklinkIcon::Code,
        QuicklinkIcon::Terminal,
        QuicklinkIcon::Document,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            QuicklinkIcon::Auto => "Letter",
            QuicklinkIcon::Link => "Link",
            QuicklinkIcon::Search => "Search",
            QuicklinkIcon::Globe => "Globe",
            QuicklinkIcon::Code => "Code",
            QuicklinkIcon::Terminal => "Terminal",
            QuicklinkIcon::Document => "Document",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quicklink {
    pub id: String,
    pub name: String,
    pub url_template: String,
    /// Bundle id (`com.apple.Safari`) or `.app` path to open the URL with; `None` = default.
    #[serde(default)]
    pub open_with: Option<String>,
    /// Display name for `open_with`, remembered from the app picker.
    #[serde(default)]
    pub open_with_name: Option<String>,
    #[serde(default)]
    pub icon: QuicklinkIcon,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub created_at_secs: i64,
    #[serde(default)]
    pub updated_at_secs: i64,
}

impl Quicklink {
    /// Unique `{argument ...}` definitions in first-appearance order.
    pub fn arguments(&self) -> Vec<ArgumentSpec> {
        extract_arguments(&self.url_template)
    }

    /// The letter drawn on an `Auto` icon tile.
    pub fn letter(&self) -> String {
        self.name
            .chars()
            .find(|c| c.is_alphanumeric())
            .unwrap_or('•')
            .to_uppercase()
            .to_string()
    }

    /// Short "opens with" label for subtitles: the remembered app name, else the bundle id tail.
    pub fn open_with_label(&self) -> Option<String> {
        let raw = self.open_with.as_deref()?.trim();
        if raw.is_empty() {
            return None;
        }
        if let Some(name) = self
            .open_with_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
        {
            return Some(name.trim().to_owned());
        }
        let tail = raw
            .rsplit('/')
            .next()
            .unwrap_or(raw)
            .trim_end_matches(".app");
        let tail = tail.rsplit('.').next().unwrap_or(tail);
        Some(tail.to_owned())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuicklinkDraft {
    pub name: String,
    pub url_template: String,
    pub open_with: Option<String>,
    pub open_with_name: Option<String>,
    pub icon: QuicklinkIcon,
    pub alias: String,
}

impl QuicklinkDraft {
    pub fn from_quicklink(q: &Quicklink) -> Self {
        Self {
            name: q.name.clone(),
            url_template: q.url_template.clone(),
            open_with: q.open_with.clone(),
            open_with_name: q.open_with_name.clone(),
            icon: q.icon,
            alias: q.alias.clone(),
        }
    }
}

/// Everything placeholders may need when a quicklink is expanded. Clipboard and selection
/// are read by the caller only when the template uses them ([`uses_clipboard`],
/// [`uses_selection`]), and only at execution time.
pub struct ExpandInput<'a> {
    pub now: &'a ZonedDateTime,
    pub arguments: &'a HashMap<String, String>,
    pub clipboard: Option<&'a str>,
    pub selection: Option<&'a str>,
    pub snippet_lookup: Option<&'a SnippetLookup<'a>>,
}

/// Renders a URL template: placeholders through the snippets template engine, every
/// substituted value percent-encoded. A template that is a single placeholder and nothing
/// else (`{clipboard}`) is inserted raw so it can hold a whole URL.
pub fn expand_url(template: &str, input: &ExpandInput<'_>) -> String {
    let ctx = TemplateContext {
        now: input.now,
        clipboard: Some(input.clipboard.unwrap_or_default()),
        arguments: input.arguments,
    };
    let raw_whole = is_single_placeholder(template);
    let encoder = |v: &str| url_encode(v);
    let no_lookup = |_: &str| -> Option<String> { None };
    let opts = RenderOptions {
        selection: Some(input.selection.unwrap_or_default()),
        snippet_lookup: Some(input.snippet_lookup.unwrap_or(&no_lookup)),
        encode_value: if raw_whole { None } else { Some(&encoder) },
    };
    render_template_with(template.trim(), &ctx, &opts)
        .plain
        .trim()
        .to_owned()
}

/// Whether the template reads the clipboard (`{clipboard}`).
pub fn uses_clipboard(template: &str) -> bool {
    uses_placeholder(template, "clipboard")
}

/// Whether the template reads the selected text (`{selection}`).
pub fn uses_selection(template: &str) -> bool {
    uses_placeholder(template, "selection")
}

fn is_single_placeholder(template: &str) -> bool {
    let t = template.trim();
    t.starts_with('{') && t.ends_with('}') && t[1..t.len() - 1].find(['{', '}']).is_none()
}

/// Percent-encodes everything except RFC 3986 unreserved characters (`A-Z a-z 0-9 - . _ ~`).
/// Spaces become `%20`.
pub fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// What an expanded quicklink opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenTarget {
    Url(String),
    File(PathBuf),
}

impl OpenTarget {
    pub fn display(&self) -> String {
        match self {
            OpenTarget::Url(u) => u.clone(),
            OpenTarget::File(p) => p.display().to_string(),
        }
    }
}

/// Classifies an expanded quicklink: `~/…` and `/…` are files, `scheme:…` is a URL, and a
/// bare `host.tld/...` gets `https://`. Anything else (empty, spaces) can't be opened.
pub fn resolve_target(expanded: &str) -> Option<OpenTarget> {
    let t = expanded.trim();
    if t.is_empty() {
        return None;
    }
    if let Some(rest) = t.strip_prefix("~/") {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        return Some(OpenTarget::File(home.join(rest)));
    }
    if t == "~" {
        return std::env::var_os("HOME").map(|h| OpenTarget::File(PathBuf::from(h)));
    }
    if t.starts_with('/') {
        return Some(OpenTarget::File(PathBuf::from(t)));
    }
    if t.chars().any(char::is_whitespace) {
        return None;
    }
    if has_scheme(t) {
        return Some(OpenTarget::Url(t.to_owned()));
    }
    let host = t.split(['/', '?', '#']).next().unwrap_or_default();
    if host.contains('.') || host.starts_with("localhost") {
        return Some(OpenTarget::Url(format!("https://{t}")));
    }
    None
}

fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else {
        return false;
    };
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        // `localhost:3000` is a host and port, not a scheme.
        && !s[colon + 1..].chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// Validates an alias: empty or a single token with no whitespace, at most 32 characters.
pub fn validate_alias(raw: &str) -> Result<String, String> {
    let alias = raw.trim();
    if alias.is_empty() {
        return Ok(String::new());
    }
    if alias.chars().any(char::is_whitespace) {
        return Err("Alias can't contain spaces.".to_owned());
    }
    if alias.chars().count() > 32 {
        return Err("Alias is too long (32 characters at most).".to_owned());
    }
    Ok(alias.to_owned())
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn quicklink(
    now_secs: i64,
    id: &str,
    name: &str,
    url: &str,
    icon: QuicklinkIcon,
    alias: &str,
) -> Quicklink {
    Quicklink {
        id: id.to_owned(),
        name: name.to_owned(),
        url_template: url.to_owned(),
        open_with: None,
        open_with_name: None,
        icon,
        alias: alias.to_owned(),
        created_at_secs: now_secs,
        updated_at_secs: now_secs,
    }
}

/// The developer links every install starts with (and headless scenes show).
fn developer_quicklinks(now_secs: i64) -> Vec<Quicklink> {
    vec![
        quicklink(
            now_secs,
            "ql-default-github",
            "Search GitHub",
            "https://github.com/search?q={argument name=\"query\"}",
            QuicklinkIcon::Code,
            "gh",
        ),
        quicklink(
            now_secs,
            "ql-default-crates",
            "Search crates.io",
            "https://crates.io/search?q={argument name=\"crate\"}",
            QuicklinkIcon::Search,
            "crate",
        ),
        quicklink(
            now_secs,
            "ql-default-localhost",
            "Open Localhost",
            "http://localhost:{argument name=\"port\" default=\"3000\"}",
            QuicklinkIcon::Terminal,
            "lh",
        ),
    ]
}

/// The quicklinks seeded on first run: the developer links, everyday searches, and on Linux
/// the Arch Wiki and AUR.
pub fn default_quicklinks(now_secs: i64) -> Vec<Quicklink> {
    let mut links = developer_quicklinks(now_secs);
    links.extend([
        quicklink(
            now_secs,
            "ql-default-wikipedia",
            "Search Wikipedia",
            "https://en.wikipedia.org/w/index.php?search={argument name=\"query\"}",
            QuicklinkIcon::Globe,
            "wiki",
        ),
        quicklink(
            now_secs,
            "ql-default-youtube",
            "Search YouTube",
            "https://www.youtube.com/results?search_query={argument name=\"query\"}",
            QuicklinkIcon::Search,
            "yt",
        ),
        quicklink(
            now_secs,
            "ql-default-maps",
            "Search Maps",
            "https://www.google.com/maps/search/{argument name=\"place\"}",
            QuicklinkIcon::Globe,
            "maps",
        ),
        quicklink(
            now_secs,
            "ql-default-translate",
            "Translate",
            "https://translate.google.com/?sl=auto&tl=en&op=translate&text={argument name=\"text\"}",
            QuicklinkIcon::Globe,
            "tr",
        ),
    ]);
    if cfg!(target_os = "linux") {
        links.extend([
            quicklink(
                now_secs,
                "ql-default-archwiki",
                "Search Arch Wiki",
                "https://wiki.archlinux.org/index.php?search={argument name=\"query\"}",
                QuicklinkIcon::Document,
                "aw",
            ),
            quicklink(
                now_secs,
                "ql-default-aur",
                "Search AUR",
                "https://aur.archlinux.org/packages?K={argument name=\"package\"}",
                QuicklinkIcon::Code,
                "aur",
            ),
        ]);
    }
    links
}

/// Defaults plus a few extra rows for headless scenes.
pub fn sample_quicklinks() -> Vec<Quicklink> {
    let now = 1_795_820_400;
    let mut items = developer_quicklinks(now);
    items.push(Quicklink {
        id: "ql-sample-docs".to_owned(),
        name: "Rust std docs".to_owned(),
        url_template: "https://doc.rust-lang.org/std/?search={argument name=\"item\"}".to_owned(),
        open_with: Some("com.apple.Safari".to_owned()),
        open_with_name: Some("Safari".to_owned()),
        icon: QuicklinkIcon::Document,
        alias: "std".to_owned(),
        created_at_secs: now - 3_600,
        updated_at_secs: now - 3_600,
    });
    items.push(Quicklink {
        id: "ql-sample-standup".to_owned(),
        name: "Team stand-up notes".to_owned(),
        url_template: "https://notes.example.com/standup/{date:%Y-%m-%d}".to_owned(),
        open_with: None,
        open_with_name: None,
        icon: QuicklinkIcon::Auto,
        alias: String::new(),
        created_at_secs: now - 7_200,
        updated_at_secs: now - 7_200,
    });
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_quicklinks_have_unique_ids_and_valid_aliases() {
        let links = default_quicklinks(0);
        let mut ids = std::collections::HashSet::new();
        let mut aliases = std::collections::HashSet::new();
        for q in &links {
            assert!(ids.insert(q.id.clone()), "{}", q.id);
            assert_eq!(validate_alias(&q.alias).as_deref(), Ok(q.alias.as_str()));
            assert!(aliases.insert(q.alias.clone()), "{}", q.alias);
        }
        assert_eq!(
            links.iter().any(|q| q.id == "ql-default-aur"),
            cfg!(target_os = "linux")
        );
    }

    fn now() -> ZonedDateTime {
        jiff::civil::date(2026, 11, 27)
            .at(14, 30, 0, 0)
            .in_tz("Australia/Adelaide")
            .expect("tz")
    }

    fn expand(template: &str, args: &[(&str, &str)], clipboard: Option<&str>) -> String {
        let n = now();
        let map: HashMap<String, String> = args
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        expand_url(
            template,
            &ExpandInput {
                now: &n,
                arguments: &map,
                clipboard,
                selection: None,
                snippet_lookup: None,
            },
        )
    }

    #[test]
    fn expands_arguments_with_url_encoding() {
        assert_eq!(
            expand(
                "https://github.com/search?q={argument name=\"query\"}",
                &[("query", "rune ui & más")],
                None
            ),
            "https://github.com/search?q=rune%20ui%20%26%20m%C3%A1s"
        );
    }

    #[test]
    fn argument_defaults_apply_when_missing() {
        let t = "http://localhost:{argument name=\"port\" default=\"3000\"}/x";
        assert_eq!(expand(t, &[], None), "http://localhost:3000/x");
        assert_eq!(
            expand(t, &[("port", "8080")], None),
            "http://localhost:8080/x"
        );
        let args = Quicklink {
            id: "x".into(),
            name: "x".into(),
            url_template: t.into(),
            open_with: None,
            open_with_name: None,
            icon: QuicklinkIcon::Auto,
            alias: String::new(),
            created_at_secs: 0,
            updated_at_secs: 0,
        }
        .arguments();
        assert_eq!(args.len(), 1);
        assert_eq!(args[0].default.as_deref(), Some("3000"));
    }

    #[test]
    fn clipboard_date_and_snippet_placeholders() {
        assert_eq!(
            expand("https://x.test/?q={clipboard}", &[], Some("a b")),
            "https://x.test/?q=a%20b"
        );
        // A whole-URL placeholder is inserted raw.
        assert_eq!(
            expand("{clipboard}", &[], Some("https://example.com/a b")),
            "https://example.com/a b"
        );
        assert_eq!(
            expand("https://x.test/{date:%Y-%m-%d}", &[], None),
            "https://x.test/2026-11-27"
        );
        let n = now();
        let lookup = |name: &str| (name == "sig").then(|| "Hi {date:%d}".to_owned());
        let out = expand_url(
            "https://x.test/?t={snippet:sig}&u={snippet:missing}",
            &ExpandInput {
                now: &n,
                arguments: &HashMap::new(),
                clipboard: None,
                selection: Some("sel"),
                snippet_lookup: Some(&lookup),
            },
        );
        assert_eq!(out, "https://x.test/?t=Hi%2027&u=");
        assert!(uses_clipboard("a{clipboard}"));
        assert!(!uses_clipboard("a{argument name=\"clipboard\"}"));
        assert!(uses_selection("q={selection}"));
    }

    #[test]
    fn resolves_targets() {
        assert_eq!(
            resolve_target("https://a.test/x"),
            Some(OpenTarget::Url("https://a.test/x".into()))
        );
        assert_eq!(
            resolve_target("localhost:3000"),
            Some(OpenTarget::Url("https://localhost:3000".into()))
        );
        assert_eq!(
            resolve_target("example.com/a"),
            Some(OpenTarget::Url("https://example.com/a".into()))
        );
        assert_eq!(
            resolve_target("vscode://file/x"),
            Some(OpenTarget::Url("vscode://file/x".into()))
        );
        assert_eq!(
            resolve_target("/tmp"),
            Some(OpenTarget::File(PathBuf::from("/tmp")))
        );
        assert_eq!(resolve_target("not a url"), None);
        assert_eq!(resolve_target(""), None);
    }

    #[test]
    fn url_encode_keeps_unreserved() {
        assert_eq!(url_encode("aZ09-._~"), "aZ09-._~");
        assert_eq!(url_encode("a/b?c=d"), "a%2Fb%3Fc%3Dd");
    }

    #[test]
    fn alias_validation() {
        assert_eq!(validate_alias("  gh "), Ok("gh".to_owned()));
        assert!(validate_alias("g h").is_err());
        assert_eq!(validate_alias(""), Ok(String::new()));
    }
}
