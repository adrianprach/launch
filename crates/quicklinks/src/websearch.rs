//! Embedded web search: a static bang table and the default search engine.
//!
//! Everything here is offline. A URL is built only when the user picks a row, and the app
//! opens it with NSWorkspace; nothing is fetched to suggest results.

use serde::{Deserialize, Serialize};

use crate::url_encode;

/// One `!bang` shortcut. `url` holds `{query}` where the encoded terms go; `home` opens
/// when the bang is used with no terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bang {
    pub trigger: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub home: &'static str,
}

const fn bang(
    trigger: &'static str,
    name: &'static str,
    url: &'static str,
    home: &'static str,
) -> Bang {
    Bang {
        trigger,
        name,
        url,
        home,
    }
}

/// The embedded bang catalogue (triggers are lowercase, matched case-insensitively).
pub const BANGS: &[Bang] = &[
    bang(
        "g",
        "Google",
        "https://www.google.com/search?q={query}",
        "https://www.google.com",
    ),
    bang(
        "ddg",
        "DuckDuckGo",
        "https://duckduckgo.com/?q={query}",
        "https://duckduckgo.com",
    ),
    bang(
        "k",
        "Kagi",
        "https://kagi.com/search?q={query}",
        "https://kagi.com",
    ),
    bang(
        "b",
        "Brave Search",
        "https://search.brave.com/search?q={query}",
        "https://search.brave.com",
    ),
    bang(
        "bing",
        "Bing",
        "https://www.bing.com/search?q={query}",
        "https://www.bing.com",
    ),
    bang(
        "yt",
        "YouTube",
        "https://www.youtube.com/results?search_query={query}",
        "https://www.youtube.com",
    ),
    bang(
        "gh",
        "GitHub",
        "https://github.com/search?q={query}",
        "https://github.com",
    ),
    bang(
        "gl",
        "GitLab",
        "https://gitlab.com/search?search={query}",
        "https://gitlab.com",
    ),
    bang(
        "w",
        "Wikipedia",
        "https://en.wikipedia.org/wiki/Special:Search?search={query}",
        "https://en.wikipedia.org",
    ),
    bang(
        "wt",
        "Wiktionary",
        "https://en.wiktionary.org/wiki/Special:Search?search={query}",
        "https://en.wiktionary.org",
    ),
    bang(
        "mdn",
        "MDN Web Docs",
        "https://developer.mozilla.org/en-US/search?q={query}",
        "https://developer.mozilla.org",
    ),
    bang(
        "npm",
        "npm",
        "https://www.npmjs.com/search?q={query}",
        "https://www.npmjs.com",
    ),
    bang(
        "crates",
        "crates.io",
        "https://crates.io/search?q={query}",
        "https://crates.io",
    ),
    bang(
        "docs.rs",
        "Docs.rs",
        "https://docs.rs/releases/search?query={query}",
        "https://docs.rs",
    ),
    bang(
        "rust",
        "Rust std docs",
        "https://doc.rust-lang.org/std/?search={query}",
        "https://doc.rust-lang.org/std/",
    ),
    bang(
        "pypi",
        "PyPI",
        "https://pypi.org/search/?q={query}",
        "https://pypi.org",
    ),
    bang(
        "so",
        "Stack Overflow",
        "https://stackoverflow.com/search?q={query}",
        "https://stackoverflow.com",
    ),
    bang(
        "maps",
        "Apple Maps",
        "https://maps.apple.com/?q={query}",
        "https://maps.apple.com",
    ),
    bang(
        "gm",
        "Google Maps",
        "https://www.google.com/maps/search/{query}",
        "https://www.google.com/maps",
    ),
    bang(
        "img",
        "Google Images",
        "https://www.google.com/search?tbm=isch&q={query}",
        "https://images.google.com",
    ),
    bang("x", "X", "https://x.com/search?q={query}", "https://x.com"),
    bang(
        "reddit",
        "Reddit",
        "https://www.reddit.com/search/?q={query}",
        "https://www.reddit.com",
    ),
    bang(
        "hn",
        "Hacker News",
        "https://hn.algolia.com/?q={query}",
        "https://news.ycombinator.com",
    ),
    bang(
        "amazon",
        "Amazon",
        "https://www.amazon.com/s?k={query}",
        "https://www.amazon.com",
    ),
    bang(
        "ebay",
        "eBay",
        "https://www.ebay.com/sch/i.html?_nkw={query}",
        "https://www.ebay.com",
    ),
    bang(
        "imdb",
        "IMDb",
        "https://www.imdb.com/find/?q={query}",
        "https://www.imdb.com",
    ),
    bang(
        "spotify",
        "Spotify",
        "https://open.spotify.com/search/{query}",
        "https://open.spotify.com",
    ),
    bang(
        "gt",
        "Google Translate",
        "https://translate.google.com/?sl=auto&tl=en&text={query}",
        "https://translate.google.com",
    ),
    bang(
        "deepl",
        "DeepL",
        "https://www.deepl.com/translator#auto/en/{query}",
        "https://www.deepl.com/translator",
    ),
    bang(
        "wa",
        "Wolfram Alpha",
        "https://www.wolframalpha.com/input?i={query}",
        "https://www.wolframalpha.com",
    ),
    bang(
        "apple",
        "Apple Developer",
        "https://developer.apple.com/search/?q={query}",
        "https://developer.apple.com",
    ),
    bang(
        "hf",
        "Hugging Face",
        "https://huggingface.co/search/full-text?q={query}",
        "https://huggingface.co",
    ),
    bang(
        "arxiv",
        "arXiv",
        "https://arxiv.org/search/?query={query}&searchtype=all",
        "https://arxiv.org",
    ),
    bang(
        "scholar",
        "Google Scholar",
        "https://scholar.google.com/scholar?q={query}",
        "https://scholar.google.com",
    ),
    bang(
        "brew",
        "Homebrew Formulae",
        "https://formulae.brew.sh/formula/{query}",
        "https://formulae.brew.sh",
    ),
    bang(
        "caniuse",
        "Can I use",
        "https://caniuse.com/?search={query}",
        "https://caniuse.com",
    ),
];

impl Bang {
    pub fn search_url(&self, terms: &str) -> String {
        let terms = terms.trim();
        if terms.is_empty() {
            return self.home.to_owned();
        }
        self.url.replace("{query}", &url_encode(terms))
    }
}

/// Looks a trigger up (without the `!`), case-insensitively.
pub fn find_bang(trigger: &str) -> Option<&'static Bang> {
    let t = trigger.trim().trim_start_matches('!');
    if t.is_empty() {
        return None;
    }
    BANGS.iter().find(|b| b.trigger.eq_ignore_ascii_case(t))
}

/// A query that used a bang: `!gh rune` or `rune !gh`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BangQuery {
    pub bang: &'static Bang,
    pub terms: String,
}

impl BangQuery {
    pub fn url(&self) -> String {
        self.bang.search_url(&self.terms)
    }
}

/// Finds a known bang as the first or last whitespace-separated token.
pub fn parse_bang(query: &str) -> Option<BangQuery> {
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let first = *tokens.first()?;
    if let Some(rest) = first.strip_prefix('!')
        && let Some(bang) = find_bang(rest)
    {
        return Some(BangQuery {
            bang,
            terms: tokens[1..].join(" "),
        });
    }
    if tokens.len() > 1 {
        let last = tokens[tokens.len() - 1];
        if let Some(rest) = last.strip_prefix('!')
            && let Some(bang) = find_bang(rest)
        {
            return Some(BangQuery {
                bang,
                terms: tokens[..tokens.len() - 1].join(" "),
            });
        }
    }
    None
}

/// Bangs whose trigger starts with `prefix` (a lone `!` lists the first few).
pub fn suggest_bangs(prefix: &str, limit: usize) -> Vec<&'static Bang> {
    let p = prefix.trim().trim_start_matches('!').to_ascii_lowercase();
    let mut seen = std::collections::HashSet::new();
    BANGS
        .iter()
        .filter(|b| b.trigger.starts_with(&p) && seen.insert(b.trigger))
        .take(limit)
        .collect()
}

/// Default search engine for the fallback row and engine-less searches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Kagi,
    Brave,
    Custom,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 5] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Google,
        SearchEngine::Kagi,
        SearchEngine::Brave,
        SearchEngine::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Google => "Google",
            SearchEngine::Kagi => "Kagi",
            SearchEngine::Brave => "Brave Search",
            SearchEngine::Custom => "Custom",
        }
    }

    const fn template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q={query}",
            SearchEngine::Google => "https://www.google.com/search?q={query}",
            SearchEngine::Kagi => "https://kagi.com/search?q={query}",
            SearchEngine::Brave => "https://search.brave.com/search?q={query}",
            SearchEngine::Custom => "",
        }
    }

    /// Display name for rows ("Search DuckDuckGo for …"); a custom engine uses its host.
    pub fn display_name(self, custom_url: &str) -> String {
        if self != SearchEngine::Custom {
            return self.label().to_owned();
        }
        let after_scheme = custom_url
            .split_once("://")
            .map_or(custom_url, |(_, rest)| rest);
        let host = after_scheme
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default();
        let host = host.strip_prefix("www.").unwrap_or(host);
        if host.is_empty() {
            "the web".to_owned()
        } else {
            host.to_owned()
        }
    }

    /// Search URL for `query`. A custom template marks the terms with `{query}` or `%s`; an
    /// unusable custom template falls back to DuckDuckGo.
    pub fn search_url(self, custom_url: &str, query: &str) -> String {
        let encoded = url_encode(query.trim());
        if self == SearchEngine::Custom {
            let t = custom_url.trim();
            if t.contains("{query}") {
                return t.replace("{query}", &encoded);
            }
            if t.contains("%s") {
                return t.replace("%s", &encoded);
            }
            return SearchEngine::DuckDuckGo.search_url("", query);
        }
        self.template().replace("{query}", &encoded)
    }
}

/// One web search row in root search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebRow {
    /// `!gh rune`: search GitHub for "rune" (elevated to the top).
    Bang { bang: &'static Bang, terms: String },
    /// `!g` (typed, no space yet): a bang the user may mean; Enter completes it.
    Suggestion { bang: &'static Bang },
    /// "Search DuckDuckGo for …", always the last row.
    Fallback {
        engine: String,
        query: String,
        url: String,
    },
}

impl WebRow {
    pub fn title(&self) -> String {
        match self {
            WebRow::Bang { bang, terms } if terms.trim().is_empty() => {
                format!("Open {}", bang.name)
            }
            WebRow::Bang { bang, terms } => {
                format!("Search {} for \u{201c}{terms}\u{201d}", bang.name)
            }
            WebRow::Suggestion { bang } => format!("Search {}", bang.name),
            WebRow::Fallback { engine, query, .. } => {
                format!("Search {engine} for \u{201c}{query}\u{201d}")
            }
        }
    }

    pub fn subtitle(&self) -> String {
        match self {
            WebRow::Bang { bang, .. } | WebRow::Suggestion { bang } => format!("!{}", bang.trigger),
            WebRow::Fallback { .. } => String::new(),
        }
    }

    /// URL to open; `None` for a suggestion (Enter completes the bang instead).
    pub fn url(&self) -> Option<String> {
        match self {
            WebRow::Bang { bang, terms } => Some(bang.search_url(terms)),
            WebRow::Suggestion { .. } => None,
            WebRow::Fallback { url, .. } => Some(url.clone()),
        }
    }

    pub fn id(&self) -> String {
        match self {
            WebRow::Bang { bang, .. } => format!("web:bang:{}", bang.trigger),
            WebRow::Suggestion { bang } => format!("web:suggest:{}", bang.trigger),
            WebRow::Fallback { .. } => "web:fallback".to_owned(),
        }
    }
}

/// Web rows for a root query: `top` goes above every other result, `fallback` below.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebRows {
    pub top: Vec<WebRow>,
    pub fallback: Option<WebRow>,
}

/// Builds the web rows for `query`:
/// - a known bang (`!gh rune`, `rune !gh`) becomes one elevated row and replaces the
///   fallback (it already is the web search);
/// - a bang still being typed (`!g`, no space) suggests up to 5 matching bangs;
/// - any other non-empty query gets the "Search <engine> for …" fallback, last, when
///   `show_fallback` is on.
pub fn web_rows(
    query: &str,
    engine: SearchEngine,
    custom_url: &str,
    show_fallback: bool,
) -> WebRows {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return WebRows::default();
    }
    if let Some(bq) = parse_bang(trimmed) {
        return WebRows {
            top: vec![WebRow::Bang {
                bang: bq.bang,
                terms: bq.terms,
            }],
            fallback: None,
        };
    }
    let mut rows = WebRows::default();
    if trimmed.starts_with('!') && !trimmed.contains(char::is_whitespace) {
        rows.top = suggest_bangs(trimmed, 5)
            .into_iter()
            .map(|bang| WebRow::Suggestion { bang })
            .collect();
    }
    if show_fallback {
        rows.fallback = Some(WebRow::Fallback {
            engine: engine.display_name(custom_url),
            query: trimmed.to_owned(),
            url: engine.search_url(custom_url, trimmed),
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue_is_sizeable_and_lowercase() {
        let unique: std::collections::HashSet<_> = BANGS.iter().map(|b| b.trigger).collect();
        assert!(unique.len() >= 30, "{} bangs", unique.len());
        for b in BANGS {
            assert_eq!(b.trigger, b.trigger.to_ascii_lowercase());
            assert!(b.url.contains("{query}"), "{}", b.trigger);
            assert!(b.home.starts_with("https://"));
        }
        for t in [
            "g", "ddg", "k", "yt", "gh", "w", "mdn", "npm", "crates", "docs.rs", "so", "maps",
            "img", "x", "reddit", "hn", "amazon",
        ] {
            assert!(find_bang(t).is_some(), "missing !{t}");
        }
    }

    #[test]
    fn parses_leading_and_trailing_bangs() {
        let bq = parse_bang("!gh rune ui").expect("leading");
        assert_eq!(bq.bang.trigger, "gh");
        assert_eq!(bq.terms, "rune ui");
        assert_eq!(bq.url(), "https://github.com/search?q=rune%20ui");

        let bq = parse_bang("rust book !DDG").expect("trailing, any case");
        assert_eq!(bq.bang.trigger, "ddg");
        assert_eq!(bq.terms, "rust book");

        assert_eq!(parse_bang("!gh").expect("bare").url(), "https://github.com");
        assert_eq!(
            parse_bang("!arxiv attention").expect("arxiv").url(),
            "https://arxiv.org/search/?query=attention&searchtype=all"
        );
        assert!(parse_bang("!nope rune").is_none());
        assert!(parse_bang("hello world").is_none());
        assert!(parse_bang("a !gh b").is_none(), "only first or last token");
    }

    #[test]
    fn bang_elevates_and_replaces_fallback() {
        let rows = web_rows("!gh rune", SearchEngine::DuckDuckGo, "", true);
        assert_eq!(rows.top.len(), 1);
        assert!(
            matches!(&rows.top[0], WebRow::Bang { bang, terms } if bang.trigger == "gh" && terms == "rune")
        );
        assert_eq!(
            rows.top[0].title(),
            "Search GitHub for \u{201c}rune\u{201d}"
        );
        assert!(rows.fallback.is_none());
    }

    #[test]
    fn fallback_is_last_and_respects_setting() {
        let rows = web_rows("rune layout", SearchEngine::Google, "", true);
        assert!(rows.top.is_empty());
        let fb = rows.fallback.expect("fallback");
        assert_eq!(fb.title(), "Search Google for \u{201c}rune layout\u{201d}");
        assert_eq!(
            fb.url().as_deref(),
            Some("https://www.google.com/search?q=rune%20layout")
        );
        assert!(
            web_rows("rune", SearchEngine::Google, "", false)
                .fallback
                .is_none()
        );
        assert_eq!(
            web_rows("  ", SearchEngine::Google, "", true),
            WebRows::default()
        );
    }

    #[test]
    fn partial_bang_suggests() {
        let rows = web_rows("!g", SearchEngine::DuckDuckGo, "", true);
        // "!g" is itself a bang, so it elevates (opens Google's home page).
        assert!(matches!(rows.top[0], WebRow::Bang { .. }));
        let rows = web_rows("!cr", SearchEngine::DuckDuckGo, "", true);
        assert!(
            rows.top
                .iter()
                .any(|r| matches!(r, WebRow::Suggestion { bang } if bang.trigger == "crates"))
        );
        assert!(rows.fallback.is_some());
    }

    #[test]
    fn engines_build_urls() {
        assert_eq!(
            SearchEngine::Kagi.search_url("", "a b"),
            "https://kagi.com/search?q=a%20b"
        );
        assert_eq!(
            SearchEngine::Custom.search_url("https://s.test/?q=%s", "a"),
            "https://s.test/?q=a"
        );
        assert_eq!(
            SearchEngine::Custom.search_url("https://www.s.test/find?q={query}", "a"),
            "https://www.s.test/find?q=a"
        );
        assert_eq!(
            SearchEngine::Custom.display_name("https://www.s.test/find?q={query}"),
            "s.test"
        );
        assert_eq!(
            SearchEngine::Custom.search_url("bad", "a"),
            "https://duckduckgo.com/?q=a"
        );
    }
}
