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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconRef {
    AppBundle(PathBuf),
    File(PathBuf),
    Symbol(&'static str),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemePreset {
    #[default]
    Blueprint,
    Vellum,
    System,
    Graphite,
    Paper,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 5] = [
        ThemePreset::Blueprint,
        ThemePreset::Vellum,
        ThemePreset::System,
        ThemePreset::Graphite,
        ThemePreset::Paper,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            ThemePreset::Blueprint => "blueprint",
            ThemePreset::Vellum => "vellum",
            ThemePreset::System => "system",
            ThemePreset::Graphite => "graphite",
            ThemePreset::Paper => "paper",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            ThemePreset::Blueprint => "Blueprint",
            ThemePreset::Vellum => "Vellum",
            ThemePreset::System => "System",
            ThemePreset::Graphite => "Graphite",
            ThemePreset::Paper => "Paper",
        }
    }

    pub const fn tag(self) -> &'static str {
        match self {
            ThemePreset::Blueprint => "BLUEPRINT",
            ThemePreset::Vellum => "VELLUM",
            ThemePreset::System => "SYSTEM",
            ThemePreset::Graphite => "GRAPHITE",
            ThemePreset::Paper => "PAPER",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            ThemePreset::Blueprint => "Dark · Cyanotype grid",
            ThemePreset::Vellum => "Light · Drafting paper",
            ThemePreset::System => "Auto · Matches macOS",
            ThemePreset::Graphite => "Dark · Slate monochrome",
            ThemePreset::Paper => "Light · Warm archival grid",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "blueprint" => Some(ThemePreset::Blueprint),
            "vellum" => Some(ThemePreset::Vellum),
            "system" => Some(ThemePreset::System),
            "graphite" => Some(ThemePreset::Graphite),
            "paper" => Some(ThemePreset::Paper),
            _ => None,
        }
    }

    pub const fn next(self) -> Self {
        match self {
            ThemePreset::Blueprint => ThemePreset::Vellum,
            ThemePreset::Vellum => ThemePreset::System,
            ThemePreset::System => ThemePreset::Graphite,
            ThemePreset::Graphite => ThemePreset::Paper,
            ThemePreset::Paper => ThemePreset::Blueprint,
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
    SetTheme(ThemePreset),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserPrefs {
    pub theme: ThemePreset,
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            theme: ThemePreset::Blueprint,
        }
    }
}

/// Loads persisted user preferences from `<dir>/settings.json`, falling back to defaults if
/// the file does not exist or cannot be parsed.
pub fn load_prefs(dir: &std::path::Path) -> UserPrefs {
    let path = dir.join("settings.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return UserPrefs::default();
    };
    let theme = extract_json_string_field(&raw, "theme")
        .and_then(|v| ThemePreset::from_id(&v))
        .unwrap_or_default();
    UserPrefs { theme }
}

/// Atomically writes `prefs` to `<dir>/settings.json` using a temporary sibling file and rename.
pub fn save_prefs(dir: &std::path::Path, prefs: &UserPrefs) -> std::io::Result<()> {
    use std::io::Write as _;

    std::fs::create_dir_all(dir)?;
    let path = dir.join("settings.json");
    let tmp = dir.join("settings.json.tmp");
    let body = format!(
        "{{\n  \"schema_version\": 1,\n  \"theme\": \"{}\"\n}}\n",
        prefs.theme.id()
    );
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(body.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

fn extract_json_string_field(raw: &str, target_key: &str) -> Option<String> {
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
                        if s == target_key && bytes.get(i) == Some(&b'"') {
                            let (val, _) = parse_json_string(raw, i)?;
                            return Some(val);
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
    fn load_prefs_returns_blueprint_when_missing_or_corrupt() {
        let dir = temp_dir("missing");
        assert_eq!(load_prefs(&dir), UserPrefs::default());
        assert_eq!(load_prefs(&dir).theme, ThemePreset::Blueprint);

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), "{not valid json!!!").unwrap();
        assert_eq!(load_prefs(&dir), UserPrefs::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_load_round_trips_every_theme_preset() {
        let dir = temp_dir("roundtrip");
        for preset in ThemePreset::ALL {
            let prefs = UserPrefs { theme: preset };
            save_prefs(&dir, &prefs).unwrap();
            assert!(!dir.join("settings.json.tmp").exists());
            assert_eq!(load_prefs(&dir), prefs);
        }
        let _ = std::fs::remove_dir_all(&dir);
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
        assert_eq!(load_prefs(&dir).theme, ThemePreset::Graphite);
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
}
