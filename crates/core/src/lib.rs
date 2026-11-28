pub mod theme_file;

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemId(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    App,
    Calculator,
    Calendar,
    SystemSetting,
    File,
    SystemCommand,
    QuickLink,
    WebSearch,
    Builtin,
    Snippet,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRef {
    AppBundle(PathBuf),
    File(PathBuf),
    Symbol(&'static str),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThemeRef(pub String);

impl ThemeRef {
    pub const TOKYO_NIGHT: &'static str = "TokyoNight";
    pub const ADVENTURE: &'static str = "Adventure";
    pub const GRAPHITE: &'static str = "Graphite";
    pub const LIGHT: &'static str = "Light";
    pub const BUNDLED: [&'static str; 4] = [
        Self::TOKYO_NIGHT,
        Self::ADVENTURE,
        Self::GRAPHITE,
        Self::LIGHT,
    ];

    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn tokyo_night() -> Self {
        Self(Self::TOKYO_NIGHT.to_owned())
    }

    pub fn adventure() -> Self {
        Self(Self::ADVENTURE.to_owned())
    }

    pub fn graphite() -> Self {
        Self(Self::GRAPHITE.to_owned())
    }

    pub fn light() -> Self {
        Self(Self::LIGHT.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn display_name(&self) -> &str {
        if self.0 == Self::TOKYO_NIGHT {
            "Tokyo Night"
        } else {
            self.0.as_str()
        }
    }

    /// Parses a theme id or legacy `ThemePreset` value into `(ThemeRef, is_legacy_system)`.
    pub fn from_id_or_legacy(raw: &str) -> Option<(Self, bool)> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "blueprint" => Some((Self::tokyo_night(), false)),
            "vellum" => Some((Self::light(), false)),
            "graphite" => Some((Self::graphite(), false)),
            "paper" => Some((Self::light(), false)),
            "system" => Some((Self::tokyo_night(), true)),
            "tokyonight" | "tokyo night" | "tokyo-night" => Some((Self::tokyo_night(), false)),
            "adventure" => Some((Self::adventure(), false)),
            "light" => Some((Self::light(), false)),
            _ => Some((Self(trimmed.to_owned()), false)),
        }
    }
}

impl Default for ThemeRef {
    fn default() -> Self {
        Self::tokyo_night()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeSource {
    #[default]
    Launch,
    Ghostty,
}

impl ThemeSource {
    pub const fn id(&self) -> &'static str {
        match self {
            ThemeSource::Launch => "launch",
            ThemeSource::Ghostty => "ghostty",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "launch" => Some(ThemeSource::Launch),
            "ghostty" => Some(ThemeSource::Ghostty),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenPath(PathBuf),
    OpenUrl(String),
    CopyText(String),
    RevealInFinder(PathBuf),
    OpenSettings,
    SetTheme(ThemeRef),
    OpenClipboardHistory,
    OpenSnippets,
    CreateSnippet,
    RunSnippet(String),
}

static CLIPBOARD_SUPPRESS_DEPTH: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Scoped guard that suppresses clipboard history capture while Launch writes
/// transient items or pasted content onto the system pasteboard.
pub struct ClipboardOpGuard {
    _private: (),
}

impl ClipboardOpGuard {
    pub fn acquire() -> Self {
        CLIPBOARD_SUPPRESS_DEPTH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self { _private: () }
    }

    pub fn is_suppressed() -> bool {
        CLIPBOARD_SUPPRESS_DEPTH.load(std::sync::atomic::Ordering::SeqCst) > 0
    }
}

impl Drop for ClipboardOpGuard {
    fn drop(&mut self) {
        CLIPBOARD_SUPPRESS_DEPTH.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchItem {
    pub id: ItemId,
    pub kind: ItemKind,
    pub title: String,
    pub subtitle: String,
    pub icon: IconRef,
    pub keywords: Vec<String>,
    pub actions: Vec<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerKind {
    Math,
    Unit,
    Base,
    Date,
    Duration,
    TimeZone,
    CalendarMonth,
}

/// Compact 7-column Mon–Sun month preview attached to date/calendar answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarPreview {
    pub year: i16,
    pub month: i8,
    pub month_label: String,
    /// Weekday offset of day 1 of `month`, where Monday = 0 .. Sunday = 6.
    pub first_weekday_mon0: u8,
    pub days_in_month: u8,
    pub today_day: Option<u8>,
    pub highlight_start: Option<u8>,
    pub highlight_end: Option<u8>,
    pub week_numbers: Vec<i8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnswerCard {
    pub kind: AnswerKind,
    pub badge: &'static str,
    pub input_echo: String,
    pub primary: String,
    pub secondary: String,
    pub copy_value: String,
    pub alt_copy_value: Option<String>,
    pub calendar: Option<CalendarPreview>,
}

pub trait SyncSearchProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, query: &str) -> Vec<SearchItem>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPrefs {
    pub theme: ThemeRef,
    pub theme_source: ThemeSource,
    pub match_system_appearance: bool,
    pub theme_dark: ThemeRef,
    pub theme_light: ThemeRef,
    pub accent_slot: u8,
    pub clipboard_enabled: bool,
    pub clipboard_max_items: usize,
    pub clipboard_retention_days: u32,
    pub launcher_shortcut: String,
    pub clipboard_shortcut: String,
    pub snippets_shortcut: String,
    pub snippets_expansion_enabled: bool,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            theme: ThemeRef::tokyo_night(),
            theme_source: ThemeSource::Launch,
            match_system_appearance: false,
            theme_dark: ThemeRef::tokyo_night(),
            theme_light: ThemeRef::light(),
            accent_slot: 4,
            clipboard_enabled: true,
            clipboard_max_items: 500,
            clipboard_retention_days: 30,
            launcher_shortcut: "alt+space".to_owned(),
            clipboard_shortcut: "alt+shift+v".to_owned(),
            snippets_shortcut: "alt+shift+s".to_owned(),
            snippets_expansion_enabled: true,
        }
    }
}

fn parse_bool_scalar(v: String) -> Option<bool> {
    match v.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn escape_json_str(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

/// Loads persisted user preferences from `<dir>/settings.json`, falling back to defaults if
/// the file does not exist or cannot be parsed.
pub fn load_prefs(dir: &std::path::Path) -> UserPrefs {
    let defaults = UserPrefs::default();
    let path = dir.join("settings.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return defaults;
    };
    let (theme, legacy_system) = extract_json_string_field(&raw, "theme")
        .and_then(|v| ThemeRef::from_id_or_legacy(&v))
        .unwrap_or((defaults.theme, false));
    let theme_source = extract_json_string_field(&raw, "theme_source")
        .and_then(|v| ThemeSource::from_id(&v))
        .unwrap_or(defaults.theme_source);
    let match_system_appearance = extract_json_scalar_field(&raw, "match_system_appearance")
        .and_then(parse_bool_scalar)
        .unwrap_or(if legacy_system {
            true
        } else {
            defaults.match_system_appearance
        });
    let theme_dark = extract_json_string_field(&raw, "theme_dark")
        .and_then(|v| ThemeRef::from_id_or_legacy(&v))
        .map(|(t, is_sys)| if is_sys { ThemeRef::tokyo_night() } else { t })
        .unwrap_or(defaults.theme_dark);
    let theme_light = extract_json_string_field(&raw, "theme_light")
        .and_then(|v| ThemeRef::from_id_or_legacy(&v))
        .map(|(t, is_sys)| if is_sys { ThemeRef::light() } else { t })
        .unwrap_or(defaults.theme_light);
    let accent_slot = extract_json_scalar_field(&raw, "accent_slot")
        .and_then(|v| v.parse::<u8>().ok())
        .map(|slot| slot.clamp(1, 6))
        .unwrap_or(defaults.accent_slot);
    let clipboard_enabled = extract_json_scalar_field(&raw, "clipboard_enabled")
        .and_then(parse_bool_scalar)
        .unwrap_or(defaults.clipboard_enabled);
    let clipboard_max_items = extract_json_scalar_field(&raw, "clipboard_max_items")
        .and_then(|v| v.parse::<usize>().ok())
        .map(|n| n.clamp(50, 500))
        .unwrap_or(defaults.clipboard_max_items);
    let clipboard_retention_days = extract_json_scalar_field(&raw, "clipboard_retention_days")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|d| d.min(3_650))
        .unwrap_or(defaults.clipboard_retention_days);
    let launcher_shortcut =
        extract_json_string_field(&raw, "launcher_shortcut").unwrap_or(defaults.launcher_shortcut);
    let clipboard_shortcut = extract_json_string_field(&raw, "clipboard_shortcut")
        .unwrap_or(defaults.clipboard_shortcut);
    let snippets_shortcut =
        extract_json_string_field(&raw, "snippets_shortcut").unwrap_or(defaults.snippets_shortcut);
    let snippets_expansion_enabled = extract_json_scalar_field(&raw, "snippets_expansion_enabled")
        .and_then(parse_bool_scalar)
        .unwrap_or(defaults.snippets_expansion_enabled);
    UserPrefs {
        theme,
        theme_source,
        match_system_appearance,
        theme_dark,
        theme_light,
        accent_slot,
        clipboard_enabled,
        clipboard_max_items,
        clipboard_retention_days,
        launcher_shortcut,
        clipboard_shortcut,
        snippets_shortcut,
        snippets_expansion_enabled,
    }
}

/// Atomically writes `prefs` to `<dir>/settings.json` using a temporary sibling file and rename.
pub fn save_prefs(dir: &std::path::Path, prefs: &UserPrefs) -> std::io::Result<()> {
    use std::io::Write as _;

    std::fs::create_dir_all(dir)?;
    let path = dir.join("settings.json");
    let tmp = dir.join("settings.json.tmp");
    let body = format!(
        "{{\n  \"schema_version\": 1,\n  \"theme\": \"{}\",\n  \"theme_source\": \"{}\",\n  \"match_system_appearance\": {},\n  \"theme_dark\": \"{}\",\n  \"theme_light\": \"{}\",\n  \"accent_slot\": {},\n  \"clipboard_enabled\": {},\n  \"clipboard_max_items\": {},\n  \"clipboard_retention_days\": {},\n  \"launcher_shortcut\": \"{}\",\n  \"clipboard_shortcut\": \"{}\",\n  \"snippets_shortcut\": \"{}\",\n  \"snippets_expansion_enabled\": {}\n}}\n",
        escape_json_str(prefs.theme.as_str()),
        escape_json_str(prefs.theme_source.id()),
        prefs.match_system_appearance,
        escape_json_str(prefs.theme_dark.as_str()),
        escape_json_str(prefs.theme_light.as_str()),
        prefs.accent_slot.clamp(1, 6),
        prefs.clipboard_enabled,
        prefs.clipboard_max_items.clamp(50, 500),
        prefs.clipboard_retention_days.min(3_650),
        escape_json_str(&prefs.launcher_shortcut),
        escape_json_str(&prefs.clipboard_shortcut),
        escape_json_str(&prefs.snippets_shortcut),
        prefs.snippets_expansion_enabled,
    );
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

enum JsonField {
    Str(String),
    Scalar(String),
}

fn extract_json_string_field(raw: &str, target_key: &str) -> Option<String> {
    match extract_json_field(raw, target_key)? {
        JsonField::Str(s) => Some(s),
        JsonField::Scalar(_) => None,
    }
}

fn extract_json_scalar_field(raw: &str, target_key: &str) -> Option<String> {
    match extract_json_field(raw, target_key)? {
        JsonField::Scalar(s) => Some(s),
        JsonField::Str(_) => None,
    }
}

fn extract_json_field(raw: &str, target_key: &str) -> Option<JsonField> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    let mut depth: usize = 0;
    let mut expecting_key = false;

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
            }
            b'{' => {
                depth += 1;
                expecting_key = depth == 1;
                i += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                expecting_key = false;
                i += 1;
            }
            b',' => {
                expecting_key = depth == 1;
                i += 1;
            }
            b'"' => {
                let (s, next) = parse_json_string(raw, i)?;
                i = next;
                if depth == 1 && expecting_key {
                    expecting_key = false;
                    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if bytes.get(i) == Some(&b':') {
                        i += 1;
                        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                            i += 1;
                        }
                        if s == target_key {
                            if bytes.get(i) == Some(&b'"') {
                                let (val, _) = parse_json_string(raw, i)?;
                                return Some(JsonField::Str(val));
                            }
                            let start = i;
                            while i < bytes.len()
                                && !matches!(bytes[i], b',' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
                            {
                                i += 1;
                            }
                            if i > start {
                                return Some(JsonField::Scalar(raw[start..i].to_owned()));
                            }
                            return None;
                        }
                    }
                }
            }
            _ => {
                expecting_key = false;
                i += 1;
            }
        }
    }
    None
}

fn parse_json_string(raw: &str, start_quote: usize) -> Option<(String, usize)> {
    let rest = raw.get(start_quote + 1..)?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '"' => return Some((out, start_quote + 1 + idx + 1)),
            '\\' => {
                let (_, esc) = chars.next()?;
                out.push(match esc {
                    '"' => '"',
                    '\\' => '\\',
                    '/' => '/',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    other => other,
                });
            }
            other => out.push(other),
        }
    }
    None
}

#[cfg(test)]
mod prefs_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("launch-core-{label}-{}-{n}", std::process::id()))
    }

    #[test]
    fn load_prefs_returns_tokyo_night_when_missing_or_corrupt() {
        let dir = temp_dir("missing");
        assert_eq!(load_prefs(&dir), UserPrefs::default());
        assert_eq!(load_prefs(&dir).theme, ThemeRef::tokyo_night());

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{not valid json!!!").unwrap();
        assert_eq!(load_prefs(&dir), UserPrefs::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_load_round_trips_all_theme_fields() {
        let dir = temp_dir("roundtrip");
        for bundled in ThemeRef::BUNDLED {
            let prefs = UserPrefs {
                theme: ThemeRef::new(bundled),
                theme_source: ThemeSource::Ghostty,
                match_system_appearance: true,
                theme_dark: ThemeRef::adventure(),
                theme_light: ThemeRef::new("Catppuccin Latte"),
                accent_slot: 5,
                clipboard_enabled: false,
                clipboard_max_items: 420,
                clipboard_retention_days: 14,
                launcher_shortcut: "cmd+shift+space".to_owned(),
                clipboard_shortcut: String::new(),
                snippets_shortcut: "ctrl+opt+s".to_owned(),
                snippets_expansion_enabled: false,
            };
            save_prefs(&dir, &prefs).unwrap();
            assert!(!dir.join("settings.json.tmp").exists());
            assert_eq!(load_prefs(&dir), prefs);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_prefs_migrates_legacy_theme_presets() {
        let dir = temp_dir("legacy-migration");
        std::fs::create_dir_all(&dir).unwrap();

        let cases = [
            ("blueprint", ThemeRef::tokyo_night(), false),
            ("vellum", ThemeRef::light(), false),
            ("graphite", ThemeRef::graphite(), false),
            ("paper", ThemeRef::light(), false),
            ("system", ThemeRef::tokyo_night(), true),
        ];
        for (legacy, expected_theme, expected_match_sys) in cases {
            std::fs::write(
                dir.join("settings.json"),
                format!(r#"{{"schema_version":1,"theme":"{legacy}"}}"#),
            )
            .unwrap();
            let loaded = load_prefs(&dir);
            assert_eq!(loaded.theme, expected_theme, "legacy={legacy}");
            assert_eq!(
                loaded.match_system_appearance, expected_match_sys,
                "legacy={legacy}"
            );
            assert_eq!(loaded.theme_dark, ThemeRef::tokyo_night());
            assert_eq!(loaded.theme_light, ThemeRef::light());
            assert_eq!(loaded.theme_source, ThemeSource::Launch);
            assert_eq!(loaded.accent_slot, 4);

            // Round-trip saving migrated prefs preserves everything cleanly.
            save_prefs(&dir, &loaded).unwrap();
            assert_eq!(load_prefs(&dir), loaded);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_prefs_preserves_explicit_empty_shortcut_over_defaults() {
        let dir = temp_dir("empty-shortcut");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"launcher_shortcut":"","snippets_expansion_enabled":false}"#,
        )
        .unwrap();
        let loaded = load_prefs(&dir);
        assert_eq!(loaded.launcher_shortcut, "");
        assert_eq!(loaded.clipboard_shortcut, "alt+shift+v");
        assert_eq!(loaded.snippets_shortcut, "alt+shift+s");
        assert!(!loaded.snippets_expansion_enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_op_guard_nests_and_clears_on_drop() {
        assert!(!ClipboardOpGuard::is_suppressed());
        {
            let _outer = ClipboardOpGuard::acquire();
            assert!(ClipboardOpGuard::is_suppressed());
            {
                let _inner = ClipboardOpGuard::acquire();
                assert!(ClipboardOpGuard::is_suppressed());
            }
            assert!(ClipboardOpGuard::is_suppressed());
        }
        assert!(!ClipboardOpGuard::is_suppressed());
    }

    #[test]
    fn load_prefs_ignores_nested_fake_theme_keys() {
        let dir = temp_dir("nested");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"nested": {"theme": "paper"}, "theme": "graphite"}"#,
        )
        .unwrap();
        assert_eq!(load_prefs(&dir).theme, ThemeRef::graphite());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_prefs_clamps_legacy_clipboard_max_items_to_500() {
        let dir = temp_dir("clamp-max-items");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"clipboard_max_items":1000}"#,
        )
        .unwrap();
        assert_eq!(load_prefs(&dir).clipboard_max_items, 500);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub struct DataDir;

impl DataDir {
    /// Resolves Launch's local storage directory, preferring `LAUNCH_DATA_DIR`
    /// so tests and dev builds never touch `~/Library/Application Support/Launch`.
    pub fn resolve_from(env_override: Option<&str>, home: Option<&str>) -> PathBuf {
        if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(dir);
        }
        if let Some(home_dir) = home.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(home_dir)
                .join("Library")
                .join("Application Support")
                .join("Launch");
        }
        std::env::temp_dir().join("Launch")
    }

    pub fn resolve() -> PathBuf {
        let override_dir = std::env::var("LAUNCH_DATA_DIR").ok();
        let home = std::env::var("HOME").ok();
        Self::resolve_from(override_dir.as_deref(), home.as_deref())
    }

    /// Resolves Launch's ephemeral clipboard log directory, isolating under
    /// `<LAUNCH_DATA_DIR>/logs/clipboard` when `LAUNCH_DATA_DIR` is set and otherwise
    /// targeting `~/Library/Logs/Launch/clipboard`.
    pub fn resolve_clipboard_from(env_override: Option<&str>, home: Option<&str>) -> PathBuf {
        if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(dir).join("logs").join("clipboard");
        }
        if let Some(home_dir) = home.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(home_dir)
                .join("Library")
                .join("Logs")
                .join("Launch")
                .join("clipboard");
        }
        std::env::temp_dir()
            .join("Launch")
            .join("logs")
            .join("clipboard")
    }

    /// Resolves Launch's clipboard log directory from the current process environment.
    pub fn resolve_clipboard() -> PathBuf {
        let override_dir = std::env::var("LAUNCH_DATA_DIR").ok();
        let home = std::env::var("HOME").ok();
        Self::resolve_clipboard_from(override_dir.as_deref(), home.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_prefers_env_override() {
        let resolved =
            DataDir::resolve_from(Some("  /tmp/launch-test-data "), Some("/Users/example"));
        assert_eq!(resolved, PathBuf::from("/tmp/launch-test-data"));
    }

    #[test]
    fn data_dir_falls_back_to_macos_application_support_launch() {
        let resolved = DataDir::resolve_from(Some("   "), Some("/Users/example"));
        assert_eq!(
            resolved,
            PathBuf::from("/Users/example/Library/Application Support/Launch")
        );

        let none_override = DataDir::resolve_from(None, Some("/Users/example"));
        assert_eq!(
            none_override,
            PathBuf::from("/Users/example/Library/Application Support/Launch")
        );
    }

    #[test]
    fn clipboard_dir_prefers_env_override_under_logs() {
        let resolved = DataDir::resolve_clipboard_from(
            Some("  /tmp/launch-test-data "),
            Some("/Users/example"),
        );
        assert_eq!(
            resolved,
            PathBuf::from("/tmp/launch-test-data/logs/clipboard")
        );
    }

    #[test]
    fn clipboard_dir_falls_back_to_macos_logs_launch() {
        let resolved = DataDir::resolve_clipboard_from(Some("   "), Some("/Users/example"));
        assert_eq!(
            resolved,
            PathBuf::from("/Users/example/Library/Logs/Launch/clipboard")
        );

        let none_override = DataDir::resolve_clipboard_from(None, Some("/Users/example"));
        assert_eq!(
            none_override,
            PathBuf::from("/Users/example/Library/Logs/Launch/clipboard")
        );
    }
}
