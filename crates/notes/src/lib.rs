//! Launch Notes: local floating sticky notes (Raycast Notes style).
//!
//! Pure data crate: model, JSON store with atomic writes and corrupt-file recovery,
//! debounced autosave bookkeeping (no timers), fuzzy search, and a markdown-lite line
//! classifier the UI uses for styling. No AppKit, no network, no child processes.

pub mod autosave;
pub mod markdown;
pub mod md_dir;
pub mod store;

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub use autosave::{AUTOSAVE_DEBOUNCE, Autosave};
pub use markdown::{
    InlineKind, InlineSpan, LineInfo, LineKind, ListContinuation, analyze, classify_line,
    continue_list, inline_spans, line_index_at, toggle_checkbox_at_line,
};
pub use store::{
    DEFAULT_FONT_SIZE, DEFAULT_SHORTCUT, MAX_FONT_SIZE, MIN_FONT_SIZE, NoteStore, NotesSettings,
    STORE_FILE, WindowFrame,
};

/// Title used when a note has no non-blank line.
pub const UNTITLED: &str = "Untitled Note";
/// Titles are clipped to this many characters (an ellipsis is appended).
pub const TITLE_MAX_CHARS: usize = 80;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    /// Derived from the first non-blank line of `body`; recomputed on every edit and on load.
    #[serde(default)]
    pub title: String,
    /// Markdown text.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub created_at_secs: i64,
    #[serde(default)]
    pub updated_at_secs: i64,
    #[serde(default)]
    pub pinned: bool,
}

impl Note {
    pub fn new(id: String, body: String, now_secs: i64) -> Self {
        let title = derive_title(&body);
        Self {
            id,
            title,
            body,
            created_at_secs: now_secs,
            updated_at_secs: now_secs,
            pinned: false,
        }
    }

    pub fn is_blank(&self) -> bool {
        self.body.trim().is_empty()
    }

    /// Short single-line excerpt of the text after the title line (for list subtitles).
    pub fn preview(&self, max_chars: usize) -> String {
        let mut lines = self.body.lines().map(str::trim).filter(|l| !l.is_empty());
        let _title = lines.next();
        let joined = lines
            .map(strip_line_markers)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        clip_chars(&joined, max_chars)
    }

    pub fn char_count(&self) -> usize {
        self.body.chars().count()
    }

    pub fn word_count(&self) -> usize {
        self.body.split_whitespace().count()
    }
}

/// Derives a note title from the first non-blank line, stripping markdown markers
/// (`#`, `-`, `*`, `>`, `1.`, `- [ ]`) and inline code backticks.
pub fn derive_title(body: &str) -> String {
    let Some(line) = body.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return UNTITLED.to_owned();
    };
    let stripped = strip_line_markers(line);
    let cleaned: String = stripped.chars().filter(|c| *c != '`').collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return UNTITLED.to_owned();
    }
    clip_chars(cleaned, TITLE_MAX_CHARS)
}

fn strip_line_markers(line: &str) -> &str {
    let info = classify_line(line);
    line.get(info.content_start..).unwrap_or("").trim()
}

fn clip_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out = out.trim_end().to_owned();
    out.push('…');
    out
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// "just now", "5m ago", "3h ago", "2d ago".
pub fn format_relative_age(now_secs: i64, then_secs: i64) -> String {
    let delta = now_secs.saturating_sub(then_secs);
    if delta < 45 {
        "just now".to_owned()
    } else if delta < 3_600 {
        format!("{}m ago", (delta / 60).max(1))
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else {
        format!("{}d ago", delta / 86_400)
    }
}

/// Deterministic notes for headless scenes and tests.
pub fn sample_notes() -> Vec<Note> {
    let base = 1_795_820_400_i64;
    let mk = |id: &str, body: &str, updated: i64, pinned: bool| {
        let mut n = Note::new(id.to_owned(), body.to_owned(), base - 86_400);
        n.updated_at_secs = base - updated;
        n.pinned = pinned;
        n
    };
    vec![
        mk(
            "note-001",
            "# Launch v0.2 checklist\n\nShip the notes window before Friday.\n\n- [x] Store + autosave\n- [x] Fuzzy search\n- [ ] Floating window + hotkey\n- [ ] Settings screen\n\n## Notes\n- Keep `LAUNCH_DATA_DIR` for every dev run\n- No timers when idle\n",
            120,
            true,
        ),
        mk(
            "note-002",
            "Groceries\n- oat milk\n- coffee beans\n- [ ] lemons\n",
            3_600,
            false,
        ),
        mk(
            "note-003",
            "## Meeting with design\n> Footer actions should match the launcher.\n1. Titlebar switcher\n2. Keycaps in footer\n",
            86_400 * 2,
            false,
        ),
        mk(
            "note-004",
            "Snippet ideas: `;sig`, `;addr`, `;date`\n",
            86_400 * 5,
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_from_first_non_blank_line() {
        assert_eq!(derive_title("\n\n  Hello world  \nsecond"), "Hello world");
        assert_eq!(derive_title("# Heading one\nbody"), "Heading one");
        assert_eq!(derive_title("### Deep"), "Deep");
        assert_eq!(derive_title("- [ ] buy milk"), "buy milk");
        assert_eq!(derive_title("- [x] done thing"), "done thing");
        assert_eq!(derive_title("* bullet"), "bullet");
        assert_eq!(derive_title("> quoted"), "quoted");
        assert_eq!(derive_title("12. numbered"), "numbered");
        assert_eq!(derive_title("use `cargo test`"), "use cargo test");
    }

    #[test]
    fn title_falls_back_to_untitled() {
        assert_eq!(derive_title(""), UNTITLED);
        assert_eq!(derive_title("   \n\t\n"), UNTITLED);
        assert_eq!(derive_title("#"), UNTITLED);
        assert_eq!(derive_title("- [ ]"), UNTITLED);
    }

    #[test]
    fn hashtag_without_space_is_not_a_heading() {
        assert_eq!(derive_title("#tag line"), "#tag line");
    }

    #[test]
    fn long_titles_are_clipped_with_ellipsis() {
        let long = "x".repeat(200);
        let title = derive_title(&long);
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn preview_skips_title_and_markers() {
        let n = Note::new("a".into(), "# Title\n\n- one\n- [ ] two\n".into(), 0);
        assert_eq!(n.preview(80), "one · two");
        assert_eq!(n.word_count(), 8);
    }

    #[test]
    fn relative_age_buckets() {
        assert_eq!(format_relative_age(100, 90), "just now");
        assert_eq!(format_relative_age(1_000, 0), "16m ago");
        assert_eq!(format_relative_age(7_200, 0), "2h ago");
        assert_eq!(format_relative_age(3 * 86_400, 0), "3d ago");
    }
}
