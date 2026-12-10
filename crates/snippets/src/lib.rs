pub mod macos;
pub mod matcher;
pub mod store;
pub mod template;

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use macos::{
    ExpansionStatus, KeywordExpander, activate_app_and_wait, deactivate_if_panel_key,
    frontmost_external_app_pid, has_input_monitoring_access, has_post_event_access,
    paste_rendered_delayed, read_clipboard_text, release_app_focus,
    request_input_monitoring_access, request_post_event_access, write_expanded_to_pasteboard,
};
pub use matcher::{DelimiterKind, ExpansionMatch, KeyInput, KeywordEngine, KeywordTable};
pub use store::{ImportSummary, SnippetStore};
pub use template::{
    ArgumentSpec, RenderOptions, RenderedSnippet, SnippetLookup, TemplateContext, ValueEncoder,
    extract_arguments, render_template, render_template_with, uses_placeholder,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub id: String,
    pub title: String,
    pub keyword: String,
    pub content: String,
    pub shortcut: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub use_count: u64,
    pub created_at_secs: i64,
    pub updated_at_secs: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnippetDraft {
    pub title: String,
    pub keyword: String,
    pub content: String,
    pub shortcut: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SnippetFilter {
    #[default]
    All,
    Pinned,
    Keywords,
    Shortcuts,
}

impl SnippetFilter {
    pub const ALL: [SnippetFilter; 4] = [
        SnippetFilter::All,
        SnippetFilter::Pinned,
        SnippetFilter::Keywords,
        SnippetFilter::Shortcuts,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            SnippetFilter::All => "ALL",
            SnippetFilter::Pinned => "PIN",
            SnippetFilter::Keywords => "KW",
            SnippetFilter::Shortcuts => "KEY",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            SnippetFilter::All => SnippetFilter::Pinned,
            SnippetFilter::Pinned => SnippetFilter::Keywords,
            SnippetFilter::Keywords => SnippetFilter::Shortcuts,
            SnippetFilter::Shortcuts => SnippetFilter::All,
        }
    }

    pub fn matches(self, snippet: &Snippet) -> bool {
        match self {
            SnippetFilter::All => true,
            SnippetFilter::Pinned => snippet.pinned,
            SnippetFilter::Keywords => !snippet.keyword.trim().is_empty(),
            SnippetFilter::Shortcuts => snippet
                .shortcut
                .as_deref()
                .is_some_and(|sc| !sc.trim().is_empty()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeywordValidationError {
    ForbiddenQuote,
    ContainsWhitespace,
    TooLong(usize),
}

impl KeywordValidationError {
    pub fn message(&self) -> String {
        match self {
            KeywordValidationError::ForbiddenQuote => {
                "Keywords cannot contain ', \", or backticks.".to_owned()
            }
            KeywordValidationError::ContainsWhitespace => {
                "Keywords cannot contain whitespace.".to_owned()
            }
            KeywordValidationError::TooLong(len) => {
                format!("Keyword is too long ({len} chars; max 64).")
            }
        }
    }
}

pub fn validate_keyword(raw: &str) -> Result<String, KeywordValidationError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(KeywordValidationError::ContainsWhitespace);
    }
    if trimmed.chars().any(|c| matches!(c, '"' | '\'' | '`')) {
        return Err(KeywordValidationError::ForbiddenQuote);
    }
    let char_count = trimmed.chars().count();
    if char_count > 64 {
        return Err(KeywordValidationError::TooLong(char_count));
    }
    Ok(trimmed.to_owned())
}

pub fn normalize_shortcut(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn parse_tags_csv(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut tags = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_lowercase()) {
            tags.push(trimmed.to_owned());
        }
    }
    tags
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The snippets seeded on first run: everyday text with each template feature shown once
/// (date, time, clipboard, arguments, cursor, UUID), so the editor has examples to copy from.
pub fn default_snippets(now_secs: i64) -> Vec<Snippet> {
    let make = |id: &str, title: &str, keyword: &str, content: &str, tags: &[&str]| Snippet {
        id: id.to_owned(),
        title: title.to_owned(),
        keyword: keyword.to_owned(),
        content: content.to_owned(),
        shortcut: None,
        tags: tags.iter().map(|t| (*t).to_owned()).collect(),
        pinned: false,
        use_count: 0,
        created_at_secs: now_secs,
        updated_at_secs: now_secs,
    };
    vec![
        make(
            "snip-default-date",
            "Today's Date",
            ";date",
            "{date}",
            &["date"],
        ),
        make(
            "snip-default-time",
            "Current Time",
            ";time",
            "{time}",
            &["date"],
        ),
        make(
            "snip-default-datetime",
            "Date and Time",
            ";now",
            "{datetime}",
            &["date"],
        ),
        make(
            "snip-default-signoff",
            "Email Sign-off",
            ";br",
            "Best regards,\n{cursor-position}",
            &["email"],
        ),
        make(
            "snip-default-meeting",
            "Meeting Notes",
            ";meeting",
            "## {argument name=\"topic\" default=\"Meeting\"} · {date:%b %d, %Y}\n\n\
             Attendees:\n- \n\nNotes:\n- {cursor-position}\n\nAction items:\n- [ ] ",
            &["notes", "template"],
        ),
        make(
            "snip-default-codeblock",
            "Clipboard as Code Block",
            ";code",
            "```\n{clipboard}\n```",
            &["markdown"],
        ),
        make("snip-default-uuid", "New UUID", ";uuid", "{uuid}", &["dev"]),
        make(
            "snip-default-shrug",
            "Shrug",
            ";shrug",
            "¯\\_(ツ)_/¯",
            &["fun"],
        ),
    ]
}

pub fn sample_snippets() -> Vec<Snippet> {
    let base = 1_795_820_400_i64;
    vec![
        Snippet {
            id: "snip-001".to_owned(),
            title: "Work Email Signature".to_owned(),
            keyword: ";email".to_owned(),
            content: "Best regards,\nAlex Rivera · alex@launch.dev".to_owned(),
            shortcut: Some("alt+shift+e".to_owned()),
            tags: vec!["email".to_owned(), "signature".to_owned()],
            pinned: true,
            use_count: 14,
            created_at_secs: base - 7_200,
            updated_at_secs: base - 120,
        },
        Snippet {
            id: "snip-002".to_owned(),
            title: "ISO Date Stamp".to_owned(),
            keyword: ";date".to_owned(),
            content: "{date} ({time})".to_owned(),
            shortcut: None,
            tags: vec!["date".to_owned(), "log".to_owned()],
            pinned: false,
            use_count: 9,
            created_at_secs: base - 6_400,
            updated_at_secs: base - 300,
        },
        Snippet {
            id: "snip-003".to_owned(),
            title: "Meeting Notes Header".to_owned(),
            keyword: ";meeting".to_owned(),
            content: "## {argument name=\"topic\" default=\"Weekly Sync\"} — {date:%b %d}\n\nNotes:\n- {cursor-position}".to_owned(),
            shortcut: None,
            tags: vec!["notes".to_owned(), "template".to_owned()],
            pinned: false,
            use_count: 6,
            created_at_secs: base - 5_000,
            updated_at_secs: base - 600,
        },
        Snippet {
            id: "snip-004".to_owned(),
            title: "Launch Blueprint Docs Link".to_owned(),
            keyword: ";docs".to_owned(),
            content: "Reference: {link text=\"Launch Docs\" url=\"https://launch.dev/docs\"}".to_owned(),
            shortcut: None,
            tags: vec!["docs".to_owned(), "link".to_owned()],
            pinned: false,
            use_count: 4,
            created_at_secs: base - 4_000,
            updated_at_secs: base - 1_200,
        },
        Snippet {
            id: "snip-005".to_owned(),
            title: "Wrap Clipboard in Code Fence".to_owned(),
            keyword: ";code".to_owned(),
            content: "```text\n{clipboard}\n```".to_owned(),
            shortcut: None,
            tags: vec!["markdown".to_owned()],
            pinned: false,
            use_count: 2,
            created_at_secs: base - 3_000,
            updated_at_secs: base - 2_400,
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use jiff::ZonedDateTime;
    use launch_core::SnippetExpandTrigger;
    use nucleo_matcher::{Config, Matcher};

    use super::*;

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "launch-snippets-{label}-{}-{n}",
            std::process::id()
        ))
    }

    #[test]
    fn default_snippets_are_valid_and_render_fully() {
        let defaults = default_snippets(1_000);
        let mut keywords = HashSet::new();
        let args = HashMap::new();
        let now = fixed_now();
        for snip in &defaults {
            assert_eq!(
                validate_keyword(&snip.keyword).ok().as_deref(),
                Some(snip.keyword.as_str()),
                "{}",
                snip.title
            );
            assert!(
                keywords.insert(snip.keyword.to_lowercase()),
                "{}",
                snip.keyword
            );
            let ctx = TemplateContext {
                now: &now,
                clipboard: Some("x"),
                arguments: &args,
            };
            let out = render_template(&snip.content, &ctx);
            assert!(!out.plain.contains('{'), "{}: {}", snip.title, out.plain);
        }
    }

    #[test]
    fn first_run_seeds_default_snippets_once() {
        let dir = temp_dir("defaults");
        let mut store = SnippetStore::open_with_defaults(dir.clone());
        assert_eq!(store.items().len(), default_snippets(0).len());
        let ids: Vec<String> = store.items().iter().map(|s| s.id.clone()).collect();
        for id in ids {
            assert!(store.delete(&id));
        }
        assert!(
            SnippetStore::open_with_defaults(dir.clone())
                .items()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fixed_now() -> ZonedDateTime {
        jiff::civil::date(2026, 11, 28)
            .at(14, 5, 9, 0)
            .in_tz("UTC")
            .unwrap()
    }

    #[test]
    fn keyword_validation_rejects_quotes_backticks_spaces_and_overlong() {
        assert_eq!(validate_keyword("  ;email "), Ok(";email".to_owned()));
        assert_eq!(validate_keyword("   "), Ok(String::new()));
        assert_eq!(
            validate_keyword(";bad quote"),
            Err(KeywordValidationError::ContainsWhitespace)
        );
        for bad in ["\"hi", "it's", "`cmd"] {
            assert_eq!(
                validate_keyword(bad),
                Err(KeywordValidationError::ForbiddenQuote),
                "expected quote error for {bad}"
            );
        }
        let long = "a".repeat(65);
        assert_eq!(
            validate_keyword(&long),
            Err(KeywordValidationError::TooLong(65))
        );
    }

    #[test]
    fn keyword_engine_matches_symbols_wrappers_backspaces_and_dedupe_window() {
        let snippets = vec![Snippet {
            id: "s1".to_owned(),
            title: "Email".to_owned(),
            keyword: ";email".to_owned(),
            content: "alex@launch.dev".to_owned(),
            shortcut: None,
            tags: vec![],
            pinned: false,
            use_count: 0,
            created_at_secs: 100,
            updated_at_secs: 100,
        }];
        let table = KeywordTable::build_from_snippets(&snippets);
        let mut engine = KeywordEngine::new();
        let t0 = Instant::now();

        // Type "(;emx<BS>ail " -> matches `;email` with backspaces = 7 (6 chars + space).
        for ch in ['(', ';', 'e', 'm', 'x'] {
            assert!(engine.feed_at(KeyInput::Char(ch), &table, t0).is_none());
        }
        assert!(engine.feed_at(KeyInput::Backspace, &table, t0).is_none());
        for ch in ['a', 'i', 'l'] {
            assert!(engine.feed_at(KeyInput::Char(ch), &table, t0).is_none());
        }
        let hit = engine
            .feed_at(KeyInput::Delimiter(DelimiterKind::Space), &table, t0)
            .expect("expected keyword expansion");
        assert_eq!(hit.snippet_id, "s1");
        assert_eq!(hit.backspaces, 7);

        // Within 400ms dedupe window -> suppressed.
        for ch in ";email".chars() {
            assert!(
                engine
                    .feed_at(KeyInput::Char(ch), &table, t0 + Duration::from_millis(100))
                    .is_none()
            );
        }
        assert!(
            engine
                .feed_at(
                    KeyInput::Delimiter(DelimiterKind::Tab),
                    &table,
                    t0 + Duration::from_millis(120)
                )
                .is_none()
        );

        // After dedupe window -> fires again.
        let t_later = t0 + Duration::from_millis(500);
        for ch in ";EMAIL".chars() {
            assert!(
                engine
                    .feed_at(KeyInput::Char(ch), &table, t_later)
                    .is_none()
            );
        }
        assert!(
            engine
                .feed_at(KeyInput::Delimiter(DelimiterKind::Return), &table, t_later)
                .is_some()
        );

        // Navigation/Cmd reset breaks token buffer.
        for ch in ";ema".chars() {
            assert!(
                engine
                    .feed_at(KeyInput::Char(ch), &table, t_later)
                    .is_none()
            );
        }
        assert!(engine.feed_at(KeyInput::Reset, &table, t_later).is_none());
        for ch in "il".chars() {
            assert!(
                engine
                    .feed_at(KeyInput::Char(ch), &table, t_later)
                    .is_none()
            );
        }
        assert!(
            engine
                .feed_at(KeyInput::Delimiter(DelimiterKind::Space), &table, t_later)
                .is_none()
        );
    }

    #[test]
    fn template_engine_renders_dates_clipboard_uuid_cursor_args_and_links() {
        let now = fixed_now();
        let mut args = HashMap::new();
        args.insert("topic".to_owned(), "Blueprint Launch".to_owned());

        let tpl = "Hi {argument name=\"topic\" default=\"Sync\"} on {date:%Y/%m/%d} {time} [{clipboard}] {cursor-position} -- {link text=\"A&B <Docs>\" url=\"https://launch.dev/?a=1&b=2\"} {uuid}";
        let specs = extract_arguments(tpl);
        assert_eq!(
            specs,
            vec![ArgumentSpec {
                name: "topic".to_owned(),
                default: Some("Sync".to_owned()),
            }]
        );

        let ctx = TemplateContext {
            now: &now,
            clipboard: Some("CLIP"),
            arguments: &args,
        };
        let rendered = render_template(tpl, &ctx);
        assert!(
            rendered
                .plain
                .starts_with("Hi Blueprint Launch on 2026/11/28 14:05 [CLIP]  -- A&B <Docs> ")
        );
        let html = rendered
            .html
            .as_deref()
            .expect("expected HTML output for link");
        assert!(
            html.contains("<a href=\"https://launch.dev/?a=1&amp;b=2\">A&amp;B &lt;Docs&gt;</a>")
        );

        // Verify UUID is 36-char RFC 4122 v4 and rewind matches trailing UTF-8 char count.
        let tail_after_cursor = rendered
            .plain
            .split("[CLIP] ")
            .nth(1)
            .expect("expected marker split");
        assert_eq!(
            rendered.cursor_rewind_chars,
            tail_after_cursor.chars().count()
        );
        let uuid_part = rendered.plain.rsplit(' ').next().unwrap();
        assert_eq!(uuid_part.len(), 36);
        assert_eq!(&uuid_part[14..15], "4");

        // Unsafe URL scheme is rejected from producing <a href>.
        let bad_link = render_template(
            "{link text=\"Click\" url=\"javascript:alert(1)\"}",
            &TemplateContext {
                now: &now,
                clipboard: None,
                arguments: &HashMap::new(),
            },
        );
        assert_eq!(bad_link.plain, "Click");
        assert!(bad_link.html.is_none());

        let bare = extract_arguments("https://google.com/search?q={argument}&x={arg}");
        assert_eq!(
            bare,
            vec![ArgumentSpec {
                name: "query".to_owned(),
                default: None,
            }]
        );
        let mut bare_args = HashMap::new();
        bare_args.insert("query".to_owned(), "rust".to_owned());
        let bare_rendered = render_template(
            "https://google.com/search?q={argument}",
            &TemplateContext {
                now: &now,
                clipboard: None,
                arguments: &bare_args,
            },
        );
        assert_eq!(bare_rendered.plain, "https://google.com/search?q=rust");
    }

    #[test]
    fn snippet_store_persists_recovers_searches_and_roundtrips_json() {
        let dir = temp_dir("store");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("snippets.json"), "{broken json").unwrap();

        let mut store = SnippetStore::open(dir.clone());
        assert!(store.items().is_empty());
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("snippets.json.corrupt.")
        }));

        let s1 = store
            .create(
                SnippetDraft {
                    title: "Work Email".to_owned(),
                    keyword: ";email".to_owned(),
                    content: "alex@launch.dev".to_owned(),
                    shortcut: Some("alt+shift+e".to_owned()),
                    tags: vec!["work".to_owned()],
                    pinned: false,
                },
                1_000,
            )
            .unwrap();
        assert_eq!(s1.keyword, ";email");

        // Reject duplicate keyword (case-insensitive) and duplicate shortcut.
        assert!(
            store
                .create(
                    SnippetDraft {
                        title: "Other".to_owned(),
                        keyword: ";EMAIL".to_owned(),
                        content: "hi".to_owned(),
                        shortcut: None,
                        tags: vec![],
                        pinned: false,
                    },
                    1_001,
                )
                .is_err()
        );
        assert!(
            store
                .create(
                    SnippetDraft {
                        title: "Other Shortcut".to_owned(),
                        keyword: ";other".to_owned(),
                        content: "hi".to_owned(),
                        shortcut: Some("alt+shift+e".to_owned()),
                        tags: vec![],
                        pinned: false,
                    },
                    1_002,
                )
                .is_err()
        );

        let exported = store.export_json().unwrap();
        let reopened = SnippetStore::open(dir.clone());
        assert_eq!(reopened.items().len(), 1);
        assert_eq!(reopened.items()[0].shortcut.as_deref(), Some("alt+shift+e"));

        let mut matcher = Matcher::new(Config::DEFAULT);
        let hits = reopened.search(&mut matcher, ";email", SnippetFilter::All);
        assert_eq!(hits.len(), 1);

        let target_dir = temp_dir("import");
        let mut imported_store = SnippetStore::open(target_dir.clone());
        let first_import = imported_store.import_json_merge(&exported, 2_000).unwrap();
        assert_eq!(first_import.added, 1);
        assert_eq!(first_import.skipped, 0);
        let second_import = imported_store.import_json_merge(&exported, 2_001).unwrap();
        assert_eq!(second_import.added, 0);
        assert_eq!(second_import.skipped, 1);

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&target_dir);
    }

    #[test]
    fn keyword_engine_as_typed_expands_immediately_without_delimiter() {
        let snippets = vec![Snippet {
            id: "s1".to_owned(),
            title: "Email".to_owned(),
            keyword: ";email".to_owned(),
            content: "alex@launch.dev".to_owned(),
            shortcut: None,
            tags: vec![],
            pinned: false,
            use_count: 0,
            created_at_secs: 100,
            updated_at_secs: 100,
        }];
        let table = KeywordTable::build_from_snippets(&snippets);
        let mut engine = KeywordEngine::new();
        let t0 = Instant::now();

        // Typing ";email" fires immediately on the final 'l' with backspaces == 6 (no delimiter).
        for ch in ";emai".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t0
                    )
                    .is_none()
            );
        }
        let hit = engine
            .feed_with_trigger(
                KeyInput::Char('l'),
                &table,
                SnippetExpandTrigger::AsTyped,
                t0,
            )
            .expect("expected immediate AsTyped expansion");
        assert_eq!(hit.snippet_id, "s1");
        assert_eq!(hit.keyword, ";email");
        assert_eq!(hit.backspaces, ";email".chars().count());

        // Within 400ms dedupe window -> suppressed.
        let t_dedupe = t0 + Duration::from_millis(150);
        for ch in ";email".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_dedupe
                    )
                    .is_none()
            );
        }

        // After 400ms dedupe window, wrapped "(;email" triggers immediately on 'l'.
        let t_later = t0 + Duration::from_millis(500);
        for ch in "(;emai".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_later
                    )
                    .is_none()
            );
        }
        let wrapped_hit = engine
            .feed_with_trigger(
                KeyInput::Char('l'),
                &table,
                SnippetExpandTrigger::AsTyped,
                t_later,
            )
            .expect("expected wrapped AsTyped expansion");
        assert_eq!(wrapped_hit.snippet_id, "s1");
        assert_eq!(wrapped_hit.backspaces, ";email".chars().count());

        // Whitespace resets the buffer.
        let t_ws = t_later + Duration::from_millis(500);
        for ch in ";ema".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_ws
                    )
                    .is_none()
            );
        }
        assert!(
            engine
                .feed_with_trigger(
                    KeyInput::Char(' '),
                    &table,
                    SnippetExpandTrigger::AsTyped,
                    t_ws
                )
                .is_none()
        );
        for ch in "il".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_ws
                    )
                    .is_none()
            );
        }

        // Delimiter resets the buffer and never triggers expansion in AsTyped mode.
        for ch in ";ema".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_ws
                    )
                    .is_none()
            );
        }
        assert!(
            engine
                .feed_with_trigger(
                    KeyInput::Delimiter(DelimiterKind::Space),
                    &table,
                    SnippetExpandTrigger::AsTyped,
                    t_ws
                )
                .is_none()
        );
        for ch in "il".chars() {
            assert!(
                engine
                    .feed_with_trigger(
                        KeyInput::Char(ch),
                        &table,
                        SnippetExpandTrigger::AsTyped,
                        t_ws
                    )
                    .is_none()
            );
        }
    }

    #[test]
    fn expander_does_not_start_when_zero_snippets_have_keywords() {
        let mut expander = KeywordExpander::new();
        let no_kw = vec![Snippet {
            id: "s-nokw".to_owned(),
            title: "No keyword".to_owned(),
            keyword: "   ".to_owned(),
            content: "plain content".to_owned(),
            shortcut: Some("alt+shift+k".to_owned()),
            tags: vec![],
            pinned: false,
            use_count: 0,
            created_at_secs: 100,
            updated_at_secs: 100,
        }];
        expander.sync(
            &no_kw,
            true,
            SnippetExpandTrigger::AfterDelimiter,
            true,
            Arc::new(|_| {}),
        );
        assert!(!expander.is_running());
        assert_eq!(expander.status(), ExpansionStatus::IdleNoKeywords);
    }

    #[test]
    fn needs_accessibility_badge_and_suppressed_toggle_are_consistent() {
        assert_eq!(ExpansionStatus::NeedsAccessibility.badge(), "[EXP: ACCESS]");
        let expander = KeywordExpander::new();
        expander.set_suppressed(true);
        expander.set_suppressed(false);
    }
}
