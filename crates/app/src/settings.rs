use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use launch_clipboard::{ClipboardStore, now_unix_secs};
use launch_core::{
    ClipboardPrimaryAction, DataDir, IconTheme, LauncherStyle, NavStyle, SearchSensitivity,
    SnippetExpandTrigger, TextScale, ThemeRef, ThemeSource, TimeFormat, UserPrefs, WeekStart,
    WindowMode, WindowPosition, save_prefs,
};
use launch_snippets::{
    ExpansionStatus, SnippetStore, has_input_monitoring_access, has_post_event_access,
    request_input_monitoring_access, request_post_event_access,
};
use rune::tok;
use rune::{
    Align, AppHandle, Color, Cx, El, Image, ImageCache, ScrollSpec, Shortcut, Side, SurfaceFit,
    TextEdit, TextStyle, Tx, col, edit_access, el, row, spacer, text,
};

use crate::Launcher;
use crate::icons::{self, Glyph};
use crate::shortcut_ui::{
    AppShortcutSlot, RECORDER_MIN_WIDTH, ShortcutRecorderModel, ShortcutRegistry,
    render_shortcut_recorder_hug,
};
use crate::theme::{
    MONO_FAMILY, Palette, ThemeCache, ThemeEntry, ghostty_detected_theme, import_theme_file,
    list_available_themes,
};

/// Whose Dark and Light mode "Match system appearance" follows.
const APPEARANCE_SOURCE: &str = if cfg!(target_os = "macos") {
    "macOS"
} else if cfg!(target_os = "windows") {
    "Windows"
} else {
    "the desktop's"
};

pub(super) const RETENTION_OPTIONS: &[(u32, &str)] = &[
    (1, "1 day"),
    (7, "7 days"),
    (30, "30 days"),
    (90, "90 days"),
    (0, "Unlimited"),
];

const MAX_ITEMS_OPTIONS: &[(usize, &str)] = &[
    (50, "50 items"),
    (100, "100 items"),
    (250, "250 items"),
    (500, "500 items"),
];

const POP_TO_ROOT_OPTIONS: &[(u32, &str)] = &[
    (0, "Never"),
    (15, "15 seconds"),
    (60, "1 minute"),
    (300, "5 minutes"),
    (600, "10 minutes"),
];

/// Theme library cards: the 593pt card minus 14pt padding each side leaves 565pt, so five 104pt
/// cards plus four 8pt gaps (552pt) fit cleanly in one row with room for the scroll gutter.
const THEME_CARD_WIDTH: f32 = 104.0;

/// Height of the empty strip above the sidebar search box that clears the
/// window's traffic lights (they overlay the transparent titlebar).
const SIDEBAR_TITLEBAR_H: f32 = 30.0;

/// Row geometry shared by every settings group.
const ROW_MIN_H: f32 = 44.0;
const ROW_PAD_X: f32 = 14.0;
const GROUP_RADIUS: f32 = 10.0;
const HINT_COMING_SOON: &str = "Coming soon";

/// Width of the alias column in the Built-in Commands table.
const ALIAS_FIELD_W: f32 = 80.0;

const ACCENT_SLOT_LABELS: [(u8, &str); 6] = [
    (1, "Red"),
    (2, "Green"),
    (3, "Yellow"),
    (4, "Blue"),
    (5, "Magenta"),
    (6, "Cyan"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsSection {
    #[default]
    General,
    Themes,
    Clipboard,
    Snippets,
    Quicklinks,
    Notes,
    Ai,
    Notch,
    Caffeinate,
    SleepSchedule,
    Commands,
    Permissions,
    Advanced,
    About,
}

impl SettingsSection {
    pub const ALL: [SettingsSection; 14] = [
        SettingsSection::General,
        SettingsSection::Themes,
        SettingsSection::Clipboard,
        SettingsSection::Snippets,
        SettingsSection::Quicklinks,
        SettingsSection::Notes,
        SettingsSection::Ai,
        SettingsSection::Notch,
        SettingsSection::Caffeinate,
        SettingsSection::SleepSchedule,
        SettingsSection::Commands,
        SettingsSection::Permissions,
        SettingsSection::Advanced,
        SettingsSection::About,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            SettingsSection::General => "settings-nav-general",
            SettingsSection::Themes => "settings-nav-themes",
            SettingsSection::Clipboard => "settings-nav-clipboard",
            SettingsSection::Snippets => "settings-nav-snippets",
            SettingsSection::Quicklinks => "settings-nav-quicklinks",
            SettingsSection::Notes => "settings-nav-notes",
            SettingsSection::Ai => "settings-nav-ai",
            SettingsSection::Notch => "settings-nav-notch",
            SettingsSection::Caffeinate => "settings-nav-caffeinate",
            SettingsSection::SleepSchedule => "settings-nav-sleep",
            SettingsSection::Commands => "settings-nav-commands",
            SettingsSection::Permissions => "settings-nav-permissions",
            SettingsSection::Advanced => "settings-nav-advanced",
            SettingsSection::About => "settings-nav-about",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            SettingsSection::General => "General",
            SettingsSection::Themes => "Themes",
            SettingsSection::Clipboard => "Clipboard History",
            SettingsSection::Snippets => "Snippets",
            SettingsSection::Quicklinks => "Quicklinks",
            SettingsSection::Notes => "Notes",
            SettingsSection::Ai => "Quick AI",
            SettingsSection::Notch => "Notch",
            SettingsSection::Caffeinate => "Caffeinate",
            SettingsSection::SleepSchedule => "Sleep Schedule",
            SettingsSection::Commands => "Commands",
            SettingsSection::Permissions => "Permissions",
            SettingsSection::Advanced => "Advanced",
            SettingsSection::About => "About",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            SettingsSection::General => "Startup, launcher hotkey and window behaviour.",
            SettingsSection::Themes => {
                "Ghostty-compatible colour themes, system appearance and accent."
            }
            SettingsSection::Clipboard => "Local clipboard capture, retention and storage.",
            SettingsSection::Snippets => "Text expansion, keyword triggers and shortcuts.",
            SettingsSection::Quicklinks => {
                "Saved URL templates, web search bangs and default search engine."
            }
            SettingsSection::Notes => "Floating sticky notes, toggle hotkey and local storage.",
            SettingsSection::Ai => {
                "OpenAI-compatible endpoint, model selection and local chat history."
            }
            SettingsSection::Notch => "Live status around the camera, toasts and the quick panel.",
            SettingsSection::Caffeinate => {
                if cfg!(target_os = "macos") {
                    "Keep your Mac awake without a background helper. State resets when Launch quits."
                } else {
                    "Keep your computer awake without a background helper. State resets when Launch quits."
                }
            }
            SettingsSection::SleepSchedule => {
                "Bedtime routines: quit browsers and apps, pause music, then sleep."
            }
            SettingsSection::Commands => {
                "Built-in commands, aliases, hotkeys and app search scope."
            }
            SettingsSection::Permissions if cfg!(target_os = "linux") => {
                "What Launch can do in this session. Linux has no permission prompts to answer."
            }
            SettingsSection::Permissions if cfg!(target_os = "windows") => {
                "What Launch can do in this session. Windows has no permission prompts to answer."
            }
            SettingsSection::Permissions => {
                "Accessibility, Input Monitoring and Calendar access, allowed in one pass."
            }
            SettingsSection::Advanced => "Search tuning, formatting and data management.",
            SettingsSection::About => "Version, updates, privacy guarantees and theme credits.",
        }
    }

    pub const fn tile_index(self) -> usize {
        match self {
            SettingsSection::General => 0,
            SettingsSection::Themes => 2,
            SettingsSection::Clipboard => 1,
            SettingsSection::Snippets => 4,
            SettingsSection::Quicklinks => crate::quicklinks_view::QUICKLINKS_TILE,
            SettingsSection::Notes => crate::notes_view::NOTES_TILE,
            SettingsSection::Ai => crate::ai_view::AI_TILE,
            SettingsSection::Notch => 3,
            SettingsSection::Caffeinate => crate::caffeinate_view::CAFFEINATE_TILE,
            SettingsSection::SleepSchedule => crate::sleep_view::SLEEP_TILE,
            SettingsSection::Commands => 3,
            SettingsSection::Permissions => 4,
            SettingsSection::Advanced => 5,
            SettingsSection::About => 0,
        }
    }

    pub const fn icon(self) -> Glyph {
        match self {
            SettingsSection::General => Glyph::Gear,
            SettingsSection::Themes => Glyph::Palette,
            SettingsSection::Clipboard => Glyph::Clipboard,
            SettingsSection::Snippets => Glyph::Code,
            SettingsSection::Quicklinks => Glyph::Link,
            SettingsSection::Notes => Glyph::TextLines,
            SettingsSection::Ai => Glyph::Sparkle,
            SettingsSection::Notch => Glyph::Notch,
            SettingsSection::Caffeinate => Glyph::Cup,
            SettingsSection::SleepSchedule => Glyph::Moon,
            SettingsSection::Commands => Glyph::Terminal,
            SettingsSection::Permissions => Glyph::Shield,
            SettingsSection::Advanced => Glyph::Sliders,
            SettingsSection::About => Glyph::Info,
        }
    }

    const fn keywords(self) -> &'static [&'static str] {
        match self {
            SettingsSection::General => &[
                "general",
                "startup",
                "hotkey",
                "shortcut",
                "login",
                "menu bar",
                "text size",
                "window",
                "position",
                "vim",
                "navigation",
            ],
            SettingsSection::Themes => &[
                "themes",
                "theme",
                "appearance",
                "dark",
                "light",
                "ghostty",
                "accent",
                "icon",
                "icons",
                "icon style",
                "colourful",
                "tinted",
                "mono",
                "monochrome",
                "color",
                "colour",
                "tokyo night",
                "adventure",
                "graphite",
                "night city",
                "import",
            ],
            SettingsSection::Clipboard => &[
                "clipboard",
                "history",
                "copy",
                "paste",
                "retention",
                "maximum",
                "items",
                "pinned",
                "concealed",
                "clear",
                "disabled applications",
                "blacklist",
            ],
            SettingsSection::Snippets => &[
                "snippets",
                "snippet",
                "expansion",
                "keyword",
                "delimiter",
                "input monitoring",
                "shortcut",
                "import",
                "raycast",
                "json",
            ],
            SettingsSection::Quicklinks => &[
                "quicklinks",
                "quicklink",
                "links",
                "urls",
                "web search",
                "bang",
                "bangs",
                "search engine",
                "duckduckgo",
                "google",
                "kagi",
                "brave",
                "fallback",
                "storage",
                "import",
                "raycast",
                "json",
            ],
            SettingsSection::Notes => &[
                "notes", "note", "sticky", "floating", "hotkey", "font", "markdown", "storage",
            ],
            SettingsSection::Ai => ai_section::KEYWORDS,
            SettingsSection::Notch => notch_section::KEYWORDS,
            SettingsSection::Caffeinate => &[
                "caffeinate",
                "awake",
                "sleep",
                "display",
                "screen",
                "battery",
                "decaffeinate",
                "hotkey",
                "duration",
                "power",
            ],
            SettingsSection::SleepSchedule => sleep_section::KEYWORDS,
            SettingsSection::Commands => &[
                "commands",
                "command",
                "system",
                "alias",
                "aliases",
                "application",
                "scope",
                "hotkey",
                "paths",
            ],
            SettingsSection::Permissions => permissions_section::KEYWORDS,
            SettingsSection::Advanced => &[
                "advanced",
                "search",
                "sensitivity",
                "suggestions",
                "answer cards",
                "week",
                "time format",
                "decimal",
                "nickname",
                "nicknames",
                "place",
                "world clock",
                "time zone",
                "raycast",
                "import",
                "export",
                "reset",
            ],
            SettingsSection::About => &[
                "about", "version", "privacy", "local", "license", "licenses", "credits", "quit",
                "update", "updates", "upgrade",
            ],
        }
    }

    /// Labels of the rows and groups on this screen, as rendered, for the sidebar search.
    /// Built-in command names are added separately (see [`search_settings`]).
    const fn row_labels(self) -> &'static [&'static str] {
        match self {
            SettingsSection::General => &[
                "Launch hotkey",
                "Launch at login",
                "Show in menu bar",
                "Text size",
                "Window mode",
                "Window position",
                "Pop to root search after",
                "Navigation keys",
            ],
            SettingsSection::Themes => &[
                "Theme source",
                "Match system appearance",
                "Follow the desktop's colours",
                "Accent colour",
                "Icon style",
                "Background opacity",
                "Use the desktop's font",
                "Wallpapers folder",
                "Theme library",
                "Themes folder",
            ],
            SettingsSection::Clipboard => &[
                "Hotkey",
                "Keep history for",
                "Maximum items",
                "Primary action",
                "Move item to top after use",
                "Skip concealed & transient items",
                "Disabled applications",
                "Local history",
            ],
            SettingsSection::Snippets => &[
                "Hotkey",
                "Keyword expansion",
                "Expansion status",
                "Expand when",
                "Restore clipboard after expanding",
                "Import from Raycast",
            ],
            SettingsSection::Quicklinks => &[
                "Default search engine",
                "Custom search URL",
                "Show web search fallback",
                "Saved quicklinks",
                "Import from Raycast",
                "Location",
            ],
            SettingsSection::Notes => &[
                "Hotkey",
                "Float above all windows",
                "Font size",
                "Location",
                "Saved notes",
            ],
            SettingsSection::Ai => ai_section::ROW_LABELS,
            SettingsSection::Notch => notch_section::ROW_LABELS,
            SettingsSection::Caffeinate => &[
                "Toggle Caffeinate hotkey",
                "Default duration",
                "Keep display awake",
                "Stop when battery below 20%",
                "Status",
            ],
            SettingsSection::SleepSchedule => sleep_section::ROW_LABELS,
            SettingsSection::Commands => &["Built-in commands", "Application search scope"],
            SettingsSection::Permissions => permissions_section::ROW_LABELS,
            SettingsSection::Advanced => &[
                "Search sensitivity",
                "Suggestions on empty search",
                "Answer cards",
                "Week starts on",
                "Time format",
                "Decimal separator",
                places_section::GROUP_LABEL,
                "Import from Raycast",
                "Settings backup",
            ],
            SettingsSection::About => &[
                "Check for updates",
                "No network requests",
                "No telemetry",
                "No cloud sync",
                "One native process",
                "Theme credits & licences",
            ],
        }
    }

    fn title_or_keyword_matches(self, q: &str) -> bool {
        self.title().to_ascii_lowercase().contains(q)
            || self.keywords().iter().any(|kw| kw.contains(q))
    }
}

/// One sidebar search result: a section plus the rows on it whose labels match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsSearchHit {
    pub section: SettingsSection,
    /// `(label, element key)` for each matching row, in screen order.
    pub rows: Vec<(String, String)>,
}

/// Matches `query` (case-insensitive substring) against section titles, section keywords and
/// row labels. Sections come back in sidebar order; an empty query matches every section.
pub fn search_settings(query: &str) -> Vec<SettingsSearchHit> {
    let q = query.trim().to_ascii_lowercase();
    SettingsSection::ALL
        .into_iter()
        .filter_map(|section| {
            if q.is_empty() {
                return Some(SettingsSearchHit {
                    section,
                    rows: Vec::new(),
                });
            }
            let mut rows: Vec<(String, String)> = Vec::new();
            if section == SettingsSection::Commands {
                for cmd in crate::BUILTIN_COMMANDS {
                    if cmd.title.to_ascii_lowercase().contains(&q) {
                        rows.push((cmd.title.to_owned(), command_row_key(cmd.id)));
                    }
                }
            }
            for label in section.row_labels() {
                if label.to_ascii_lowercase().contains(&q) {
                    rows.push(((*label).to_owned(), row_key(label)));
                }
            }
            (section.title_or_keyword_matches(&q) || !rows.is_empty())
                .then_some(SettingsSearchHit { section, rows })
        })
        .collect()
}

/// Stable element key for a settings row or group, derived from its label
/// ("Keep history for" → `row-keep-history-for`). Search jumps scroll to it.
pub(crate) fn row_key(label: &str) -> String {
    let mut key = String::from("row-");
    let mut pending_dash = false;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash {
                key.push('-');
                pending_dash = false;
            }
            key.push(ch.to_ascii_lowercase());
        } else if key.len() > 4 {
            pending_dash = true;
        }
    }
    key
}

fn command_row_key(cmd_id: &str) -> String {
    format!("cmd-row-{cmd_id}")
}

thread_local! {
    /// Lowercased sidebar query for the frame being built, so rows can mark matches without
    /// threading the query through every section renderer. Set by [`settings_view`].
    static ROW_QUERY: RefCell<String> = const { RefCell::new(String::new()) };
}

fn label_matches_query(label: &str) -> bool {
    ROW_QUERY.with(|q| {
        let q = q.borrow();
        !q.is_empty() && label.to_ascii_lowercase().contains(q.as_str())
    })
}

/// Jumps to the first sidebar search result: selects its section and scrolls to its first
/// matching row, if any.
fn jump_to_first_search_hit(st: &mut SettingsState, tx: &mut Tx) {
    let Some(hit) = search_settings(&st.ui.sidebar_query.text)
        .into_iter()
        .next()
    else {
        return;
    };
    st.ui.section = hit.section;
    st.ui.open_dropdown = None;
    if let Some((_, key)) = hit.rows.first() {
        tx.scroll_into_view(key.clone());
    }
}

/// Theme library filter above the theme cards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeFilter {
    #[default]
    All,
    Dark,
    Light,
}

/// Display name and bundle location for a bundle id in the Disabled applications list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppInfo {
    pub name: String,
    pub path: Option<PathBuf>,
}

/// Friendly names for bundle ids Launch ships in its defaults, used when the app can't be
/// located (headless runs, other machines).
const KNOWN_APP_NAMES: &[(&str, &str)] = &[
    ("com.apple.keychainaccess", "Keychain Access"),
    ("com.apple.Passwords", "Passwords"),
    ("com.1password.1password", "1Password"),
    ("com.bitwarden.desktop", "Bitwarden"),
    ("1Password.exe", "1Password"),
    ("Bitwarden.exe", "Bitwarden"),
    ("KeePassXC.exe", "KeePassXC"),
    ("KeePass.exe", "KeePass"),
];

fn resolve_app_info(bundle_id: &str) -> AppInfo {
    let path = crate::platform_dialogs::locate_application(bundle_id);
    let from_path = path
        .as_ref()
        .map(|p| crate::platform_dialogs::picked_app(p).1)
        .filter(|name| !name.is_empty());
    let is_windows_app = bundle_id.contains('\\')
        || bundle_id.contains('/')
        || bundle_id
            .get(bundle_id.len().saturating_sub(4)..)
            .is_some_and(|ext| ext.eq_ignore_ascii_case(".exe"));
    let name = from_path
        .or_else(|| {
            KNOWN_APP_NAMES
                .iter()
                .find(|(id, _)| id.eq_ignore_ascii_case(bundle_id))
                .map(|(_, name)| (*name).to_owned())
        })
        .or_else(|| {
            is_windows_app
                .then(|| {
                    std::path::Path::new(bundle_id)
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default()
                })
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| {
            let tail = bundle_id.rsplit('.').next().unwrap_or(bundle_id);
            let mut chars = tail.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        });
    AppInfo { name, path }
}

/// Replaces the user's home directory prefix with `~` for display.
pub(super) fn abbreviate_home(path: &std::path::Path) -> String {
    let shown = path.display().to_string();
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME")
    };
    if let Some(home) = home.map(PathBuf::from)
        && !home.as_os_str().is_empty()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_owned()
        } else {
            format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display())
        };
    }
    shown
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsDropdown {
    ThemeDark,
    ThemeLight,
    Retention,
    MaxItems,
    PopToRoot,
    DefaultSearchEngine,
    CaffeinateDuration,
    AiProvider,
    AiRetention,
    AiFetchedModels,
}

#[derive(Default)]
pub struct QuicklinksSettingsUi {
    pub custom_url: TextEdit,
    pub custom_url_loaded: bool,
    pub editing: Option<SettingsQuicklinkEditor>,
}

#[derive(Default)]
pub struct SettingsQuicklinkEditor {
    pub editing_id: Option<String>,
    pub name: TextEdit,
    pub url: TextEdit,
    pub alias: TextEdit,
    pub open_with: Option<(String, String)>,
    pub icon: launch_quicklinks::QuicklinkIcon,
    pub error: Option<String>,
}

impl SettingsQuicklinkEditor {
    pub fn from_quicklink(q: Option<&launch_quicklinks::Quicklink>) -> Self {
        match q {
            Some(q) => Self {
                editing_id: Some(q.id.clone()),
                name: TextEdit::new(&q.name),
                url: TextEdit::new(&q.url_template),
                alias: TextEdit::new(&q.alias),
                open_with: q.open_with.clone().map(|id| {
                    let label = q.open_with_label().unwrap_or_else(|| id.clone());
                    (id, label)
                }),
                icon: q.icon,
                error: None,
            },
            None => Self::default(),
        }
    }

    fn draft(&self) -> launch_quicklinks::QuicklinkDraft {
        launch_quicklinks::QuicklinkDraft {
            name: self.name.text.clone(),
            url_template: self.url.text.clone(),
            open_with: self.open_with.as_ref().map(|(id, _)| id.clone()),
            open_with_name: self.open_with.as_ref().map(|(_, name)| name.clone()),
            icon: self.icon,
            alias: self.alias.text.clone(),
        }
    }
}

pub struct SettingsUiState {
    pub section: SettingsSection,
    pub sidebar_query: TextEdit,
    pub open_dropdown: Option<SettingsDropdown>,
    /// Theme library filter (All / Dark / Light).
    pub theme_filter: ThemeFilter,
    /// App icon loader, created in the settings app's setup hook (None in unit tests).
    pub icon_cache: Option<ImageCache>,
    /// Resolved names and bundle paths for Disabled applications rows, keyed by bundle id.
    pub app_info: RefCell<HashMap<String, AppInfo>>,
    /// Live icon handles for those rows, kept so icons aren't re-rasterised every frame.
    pub app_icons: RefCell<HashMap<PathBuf, Image>>,
    /// Lazily created per-command alias editors, keyed by command id.
    pub command_alias_edits: HashMap<String, TextEdit>,
    /// Lazily created per-command hotkey recorders, keyed by command id.
    pub command_recorders: HashMap<String, ShortcutRecorderModel>,
    /// Last theme import result: status text and whether it is an error.
    pub theme_import_status: Option<(String, bool)>,
    /// Last Raycast import result: status text and whether it is an error.
    pub raycast_import_status: Option<(String, bool)>,
    /// True while dragging a `.json` file over the Settings window.
    pub raycast_drop_hover: bool,
    /// A data folder picked but not applied yet: asking whether to bring the items along.
    pub library_pending: Option<LibraryChoice>,
    /// Last data-folder change: status text and whether it is an error.
    pub library_status: Option<(String, bool)>,
    /// Place nickname editors (nickname, place), created from prefs on first edit.
    pub place_nickname_edits: Option<Vec<(TextEdit, TextEdit)>>,
    /// Sleep Schedule routine editors, created from prefs on first edit.
    pub sleep_edits: Option<Vec<sleep_section::RoutineEdits>>,
    /// Sleep Schedule "Write with AI" draft.
    pub sleep_ai: sleep_section::SleepAi,
    /// Windows: whether the `HKCU\...\Run` value starts this copy of Launch.
    #[cfg(target_os = "windows")]
    pub launch_at_login: bool,
    /// Windows: why the last launch-at-login change failed.
    #[cfg(target_os = "windows")]
    pub launch_at_login_error: Option<String>,
}

/// A data folder change waiting for the user's answer (`None` = back to the default place).
#[derive(Clone, Debug)]
pub struct LibraryChoice {
    pub target: Option<PathBuf>,
    pub contents: crate::library::Contents,
}

impl Default for SettingsUiState {
    fn default() -> Self {
        Self {
            section: SettingsSection::default(),
            sidebar_query: TextEdit::new(""),
            open_dropdown: None,
            theme_filter: ThemeFilter::default(),
            icon_cache: None,
            app_info: RefCell::new(HashMap::new()),
            app_icons: RefCell::new(HashMap::new()),
            command_alias_edits: HashMap::new(),
            command_recorders: HashMap::new(),
            theme_import_status: None,
            raycast_import_status: None,
            raycast_drop_hover: false,
            library_pending: None,
            library_status: None,
            place_nickname_edits: None,
            sleep_edits: None,
            sleep_ai: sleep_section::SleepAi::default(),
            #[cfg(target_os = "windows")]
            launch_at_login: !(cfg!(test) || rune::is_headless())
                && launch_macos_ffi::launch_at_login(),
            #[cfg(target_os = "windows")]
            launch_at_login_error: None,
        }
    }
}

#[path = "settings/ai_section.rs"]
mod ai_section;
#[path = "settings/notch_section.rs"]
mod notch_section;
#[path = "settings/permissions_section.rs"]
mod permissions_section;
#[path = "settings/places_section.rs"]
mod places_section;
#[path = "settings/sleep_section.rs"]
mod sleep_section;
pub(crate) use sleep_section::{load_sleep_ai_scene, poll_sleep_ai};

pub use ai_section::AiSettingsUi;

pub struct SettingsState {
    pub app_count: usize,
    pub discovery_ms: f64,
    pub launcher: AppHandle<Launcher>,
    pub prefs: UserPrefs,
    pub data_dir: std::path::PathBuf,
    pub persist_prefs: bool,
    pub(crate) theme_cache: RefCell<ThemeCache>,
    pub ui: SettingsUiState,
    pub clipboard_store: Arc<Mutex<ClipboardStore>>,
    pub clipboard_revision: Arc<AtomicU64>,
    pub snippet_store: Arc<Mutex<SnippetStore>>,
    pub shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
    pub expansion_status: ExpansionStatus,
    pub post_access_granted: bool,
    pub input_access_granted: bool,
    pub launcher_recorder: ShortcutRecorderModel,
    pub clipboard_recorder: ShortcutRecorderModel,
    pub snippets_recorder: ShortcutRecorderModel,
    /// Notes window link (None in unit tests that don't build the notes app).
    pub notes: Option<crate::notes_view::NotesLink>,
    pub notes_recorder: ShortcutRecorderModel,
    pub quicklinks: crate::quicklinks_view::QuicklinksLink,
    pub ql_ui: QuicklinksSettingsUi,
    pub caffeine: crate::caffeinate::CaffeinateLink,
    pub caffeinate_recorder: ShortcutRecorderModel,
    /// Live virtual-notch overlays.
    pub notch: crate::notch_host::NotchLink,
    pub notch_recorder: ShortcutRecorderModel,
    pub ai_store: Arc<Mutex<launch_ai::AiConversationStore>>,
    pub ai_revision: Arc<AtomicU64>,
    pub ai_ui: AiSettingsUi,
}

// A composing field gets first refusal before the window's Cmd-W fallback.
fn text_input(edit: &TextEdit, style: TextStyle) -> El {
    let field = rune::text_input(edit, style);
    #[cfg(any(target_os = "macos", test))]
    if edit.preedit().is_some() {
        return field.on_input_key(|_: &mut SettingsState, ev, _| crate::is_cmd_char(ev, 'w'));
    }
    field
}

impl SettingsState {
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn handle_window_key(&mut self, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
        // Rune delivers physical shortcuts to the focused recorder before this fallback.
        if !crate::is_cmd_char(ev, 'w') || self.ui.open_dropdown.is_some() {
            return false;
        }
        tx.close_window();
        true
    }

    pub(crate) fn refresh_permissions(&mut self) {
        self.post_access_granted = crate::paste_access();
        self.input_access_granted = crate::keystroke_access();
        self.launcher.update(|launcher, _| {
            launcher.sync_keyword_expander();
        });
    }
}

fn open_privacy_pane(pane: &str) {
    if cfg!(test) || rune::is_headless() {
        return;
    }
    let url = format!("x-apple.systempreferences:com.apple.preference.security?{pane}");
    let _ = crate::url_open::open(&launch_quicklinks::OpenTarget::Url(url), None);
}

fn sync_quicklinks_to_launcher(st: &mut SettingsState) {
    st.quicklinks.bump();
    st.launcher.update(|l, _| {
        l.refresh_items_from_prefs();
        l.recompute_quicklinks_filter();
        l.refresh_web_rows();
    });
}

fn persist_settings_prefs(st: &SettingsState) {
    if st.persist_prefs {
        let _ = save_prefs(&st.data_dir, &st.prefs);
    }
    // Theme, accent and time-format changes all pass through here.
    st.notch.set_theme_prefs(&st.prefs);
    if let Some(notes) = &st.notes {
        st.notch
            .set_tile_hotkeys(crate::notch_tile_hotkeys(&st.prefs, notes));
    }
}

pub(super) fn sync_prefs_and_launcher(st: &mut SettingsState, tx: &mut Tx) {
    persist_settings_prefs(st);
    tx.color_motion(tok::motion::CALM);
    let prefs_copy = st.prefs.clone();
    st.launcher.update(move |launcher, l_tx| {
        launcher.apply_prefs_from_settings(prefs_copy, l_tx);
    });
}

fn update_clipboard_store_config(st: &mut SettingsState, tx: &mut Tx) {
    {
        let mut store = st.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut cfg = store.config().clone();
        cfg.enabled = st.prefs.clipboard_enabled;
        cfg.max_items = st.prefs.clipboard_max_items;
        cfg.retention_days = st.prefs.clipboard_retention_days;
        cfg.skip_concealed = st.prefs.clipboard_skip_concealed;
        cfg.app_blacklist = st.prefs.clipboard_blacklist.clone();
        store.update_config(cfg, now_unix_secs());
    }
    st.clipboard_revision.fetch_add(1, Ordering::AcqRel);
    sync_prefs_and_launcher(st, tx);
    st.launcher.update(|launcher, _| {
        launcher.sync_clipboard_view();
    });
}

/// Saves prefs, pushes them to the launcher and rebuilds the launcher's item list so changes
/// to commands, aliases, themes and answer settings show up immediately.
fn sync_prefs_and_refresh_items(st: &mut SettingsState, tx: &mut Tx) {
    sync_prefs_and_launcher(st, tx);
    st.launcher
        .update(|launcher, _| launcher.refresh_items_from_prefs());
}

/// Pushes prefs and rescans the application catalog with the current search scope.
fn sync_prefs_and_rescan(st: &mut SettingsState, tx: &mut Tx) {
    sync_prefs_and_launcher(st, tx);
    st.launcher.update(|launcher, _| launcher.rescan_apps());
}

/// Opens the launcher at the user's chosen window position.
pub(super) fn open_launcher_at_pref_position(st: &SettingsState) {
    let (target, placement) =
        crate::launcher_placement_for(st.prefs.window_position, crate::LAUNCHER_HEIGHT);
    st.launcher.place(target, placement);
    st.launcher.open();
}

/// Adds `bundle_id` to the clipboard blacklist unless it is empty or already present
/// (case-insensitive). Returns whether the list changed.
fn add_blacklist_entry(prefs: &mut UserPrefs, bundle_id: &str) -> bool {
    let trimmed = bundle_id.trim();
    if trimmed.is_empty()
        || prefs
            .clipboard_blacklist
            .iter()
            .any(|b| b.eq_ignore_ascii_case(trimmed))
    {
        return false;
    }
    prefs.clipboard_blacklist.push(trimmed.to_owned());
    true
}

/// Removes every case-insensitive match of `bundle_id` from the clipboard blacklist.
fn remove_blacklist_entry(prefs: &mut UserPrefs, bundle_id: &str) -> bool {
    let before = prefs.clipboard_blacklist.len();
    prefs
        .clipboard_blacklist
        .retain(|b| !b.eq_ignore_ascii_case(bundle_id));
    prefs.clipboard_blacklist.len() != before
}

/// Adds `path` to the application search scope unless it is empty or already present.
fn add_search_path(prefs: &mut UserPrefs, path: PathBuf) -> bool {
    if path.as_os_str().is_empty() || prefs.app_search_paths.contains(&path) {
        return false;
    }
    prefs.app_search_paths.push(path);
    true
}

/// Which hotkey a recorder is rebinding, so collision checks skip the slot itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ShortcutSlot<'a> {
    App(AppShortcutSlot),
    Command(&'a str),
    Notes,
    Notch,
}

/// Whether the stored accelerator `raw` names the same chord as `next`.
fn same_shortcut(raw: &str, next: &Shortcut) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed == next.to_string() || trimmed.parse::<Shortcut>().is_ok_and(|sc| &sc == next)
}

fn builtin_command_title(id: &str) -> &str {
    crate::BUILTIN_COMMANDS
        .iter()
        .find(|meta| meta.id == id)
        .map_or(id, |meta| meta.title)
}

pub(super) fn check_shortcut_collision(
    st: &SettingsState,
    slot: ShortcutSlot<'_>,
    next: &Shortcut,
) -> Result<(), String> {
    let caps = crate::shortcut_ui::join_keycaps(&next.keycaps());
    let app_slots = [
        (
            AppShortcutSlot::Launcher,
            st.prefs.launcher_shortcut.as_str(),
            "Open Launcher",
        ),
        (
            AppShortcutSlot::Clipboard,
            st.prefs.clipboard_shortcut.as_str(),
            "Clipboard History",
        ),
        (
            AppShortcutSlot::Snippets,
            st.prefs.snippets_shortcut.as_str(),
            "Snippets",
        ),
        (
            AppShortcutSlot::Caffeinate,
            st.prefs.caffeinate_shortcut.as_str(),
            "Toggle Caffeinate",
        ),
    ];
    for (app_slot, raw, owner) in app_slots {
        if slot != ShortcutSlot::App(app_slot) && same_shortcut(raw, next) {
            return Err(format!("{caps} is already used by {owner}."));
        }
    }
    if slot != ShortcutSlot::Notes
        && let Some(notes) = &st.notes
        && same_shortcut(&notes.settings().shortcut, next)
    {
        return Err(format!("{caps} is already used by Notes."));
    }
    if slot != ShortcutSlot::Notch && same_shortcut(&st.prefs.notch.shortcut, next) {
        return Err(format!("{caps} is already used by Virtual Notch."));
    }
    for (cmd_id, pref) in &st.prefs.commands {
        if !pref.enabled || slot == ShortcutSlot::Command(cmd_id.as_str()) {
            continue;
        }
        if same_shortcut(&pref.hotkey, next) {
            return Err(format!(
                "{caps} is already used by {}.",
                builtin_command_title(cmd_id)
            ));
        }
    }
    let store = st.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(conflict) = store.items().iter().find(|s| {
        s.shortcut
            .as_deref()
            .is_some_and(|raw| same_shortcut(raw, next))
    }) {
        return Err(format!(
            "{caps} is already used by snippet \"{}\".",
            conflict.title
        ));
    }
    Ok(())
}

fn handle_app_shortcut_change(
    st: &mut SettingsState,
    slot: AppShortcutSlot,
    next: Option<&Shortcut>,
    tx: &mut Tx,
) -> Result<(), String> {
    if let Some(sc) = next {
        check_shortcut_collision(st, ShortcutSlot::App(slot), sc)?;
    }
    {
        let mut reg = st
            .shortcut_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        reg.rebind_app_slot(&st.launcher, slot, next)?;
    }

    let canon = next.map(ToString::to_string).unwrap_or_default();
    match slot {
        AppShortcutSlot::Launcher => st.prefs.launcher_shortcut = canon,
        AppShortcutSlot::Clipboard => st.prefs.clipboard_shortcut = canon,
        AppShortcutSlot::Snippets => st.prefs.snippets_shortcut = canon,
        AppShortcutSlot::Caffeinate => st.prefs.caffeinate_shortcut = canon,
    }
    sync_prefs_and_launcher(st, tx);
    Ok(())
}

fn handle_command_shortcut_change(
    st: &mut SettingsState,
    cmd_id: &str,
    next: Option<&Shortcut>,
    tx: &mut Tx,
) -> Result<(), String> {
    if let Some(sc) = next {
        check_shortcut_collision(st, ShortcutSlot::Command(cmd_id), sc)?;
    }
    let enabled = st.prefs.command_pref(cmd_id).enabled;
    {
        let mut reg = st
            .shortcut_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if enabled {
            reg.rebind_command(&st.launcher, cmd_id, next)?;
        } else {
            // Disabled commands keep their saved hotkey but hold no OS registration.
            reg.unregister_command(&st.launcher, cmd_id);
        }
    }
    let canon = next.map(ToString::to_string).unwrap_or_default();
    st.prefs
        .commands
        .entry(cmd_id.to_owned())
        .or_default()
        .hotkey = canon;
    sync_prefs_and_refresh_items(st, tx);
    Ok(())
}

/// Flips a command's `enabled` flag and registers or releases its global hotkey to match.
fn toggle_command_enabled(st: &mut SettingsState, cmd_id: &str, tx: &mut Tx) {
    let entry = st.prefs.commands.entry(cmd_id.to_owned()).or_default();
    entry.enabled = !entry.enabled;
    let enabled = entry.enabled;
    let hotkey = entry.hotkey.trim().parse::<Shortcut>().ok();
    let result = {
        let mut reg = st
            .shortcut_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match (&hotkey, enabled) {
            (Some(sc), true) => reg.rebind_command(&st.launcher, cmd_id, Some(sc)),
            _ => {
                reg.unregister_command(&st.launcher, cmd_id);
                Ok(())
            }
        }
    };
    if let Some(recorder) = st.ui.command_recorders.get_mut(cmd_id) {
        match result {
            Ok(()) => {
                recorder.error = None;
                recorder.unregistered = false;
            }
            Err(err) => {
                recorder.error = Some(err);
                recorder.unregistered = true;
            }
        }
    }
    sync_prefs_and_refresh_items(st, tx);
}

fn save_command_alias(st: &mut SettingsState, cmd_id: &str, tx: &mut Tx) {
    let alias = st
        .ui
        .command_alias_edits
        .get(cmd_id)
        .map(|edit| edit.text.trim().to_owned())
        .unwrap_or_default();
    let entry = st.prefs.commands.entry(cmd_id.to_owned()).or_default();
    if entry.alias == alias {
        return;
    }
    entry.alias = alias;
    sync_prefs_and_refresh_items(st, tx);
}

fn section_label(title: &'static str, p: &Palette) -> El {
    text(title)
        .font(TextStyle::new(12.0, 500.0))
        .color(p.text_muted)
}

/// A titled settings group: a sentence-case header (12/500 `text_muted`) over its card.
pub(super) fn group(title: &'static str, card: El, p: &Palette) -> El {
    group_with(title, None, None, card, p)
}

/// [`group`] with an optional faint hint after the title and trailing header controls.
pub(super) fn group_with(
    title: &'static str,
    hint: Option<String>,
    trailing: Option<El>,
    card: El,
    p: &Palette,
) -> El {
    let mut header = row()
        .w_full()
        .min_h(22.0)
        .px(2.0)
        .gap(8.0)
        .center_y()
        .child(section_label(title, p));
    if let Some(hint) = hint {
        header = header.child(
            text(hint)
                .font(TextStyle::new(11.5, 400.0))
                .color(p.text_faint)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    header = header.child(spacer());
    if let Some(trailing) = trailing {
        header = header.child(trailing);
    }
    col()
        .key(row_key(title))
        .w_full()
        .gap(8.0)
        .child(header)
        .child(card)
}

pub(super) fn settings_card(key: &'static str, rows: Vec<El>, p: &Palette) -> El {
    let mut card = col()
        .key(key)
        .w_full()
        .radius(GROUP_RADIUS)
        .clip_rounded(GROUP_RADIUS)
        .fill(p.surface)
        .border(1.0, p.border);
    for (idx, row_el) in rows.into_iter().enumerate() {
        if idx > 0 {
            card = card.child(el().h(1.0).w_full().fill(p.separator));
        }
        card = card.child(row_el);
    }
    card
}

pub(super) fn setting_row(
    label: impl Into<String>,
    hint: Option<String>,
    control: El,
    enabled: bool,
    p: &Palette,
) -> El {
    setting_row_styled_hint(label, hint, false, control, enabled, p)
}

pub(super) fn setting_row_styled_hint(
    label: impl Into<String>,
    hint: Option<String>,
    mono_hint: bool,
    control: El,
    enabled: bool,
    p: &Palette,
) -> El {
    let label = label.into();
    let highlighted = label_matches_query(&label);
    let key = row_key(&label);
    let mut left = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .child(text(label).font(TextStyle::new(13.0, 400.0)).color(p.text));
    if let Some(hint_text) = hint {
        let mut style = TextStyle::new(11.5, 400.0);
        if mono_hint {
            style = style.family(MONO_FAMILY);
            left = left.child(
                text(hint_text)
                    .font(style)
                    .color(p.text_faint)
                    .truncate_middle()
                    .w_full()
                    .min_w(0.0),
            );
        } else {
            left = left.child(text(hint_text).font(style).color(p.text_faint).wrap());
        }
    }

    // A disabled row dims its text only; the control draws its own neutral disabled look,
    // so the two never compound into an unreadable control.
    if !enabled {
        left = left.dim(0.5);
    }
    let mut r = row()
        .key(key)
        .w_full()
        .min_h(ROW_MIN_H)
        .px(ROW_PAD_X)
        .py(7.0)
        .gap(12.0)
        .center_y()
        .child(left)
        .child(control);
    if highlighted {
        r = r.fill(p.hover);
    }
    r
}

/// A setting row whose switch flips one `bool` pref (`field`), then saves it and updates the
/// launcher.
fn pref_toggle_row(
    key: &'static str,
    label: &'static str,
    hint: &str,
    on: bool,
    field: fn(&mut UserPrefs) -> &mut bool,
    p: &Palette,
) -> El {
    let switch = toggle_switch(key, label, on, true, p, move |st, tx| {
        let value = field(&mut st.prefs);
        *value = !*value;
        sync_prefs_and_launcher(st, tx);
    });
    setting_row(label, Some(hint.to_owned()), switch, true, p)
}

pub(super) fn toggle_switch(
    key: impl Into<String>,
    a11y_label: impl Into<String>,
    on: bool,
    enabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    // A disabled switch never reads as "on": it renders off and neutral.
    let visual_on = on && enabled;
    let knob = el().w(14.0).h(14.0).radius(7.0).fill(if visual_on {
        p.accent_text
    } else if enabled {
        p.text
    } else {
        p.text_muted
    });

    let mut sw = row()
        .key(key.into())
        .role("switch")
        .label(a11y_label.into())
        .checked(visual_on)
        .focusable(enabled)
        .disabled(!enabled)
        .w(32.0)
        .h(18.0)
        .px(2.0)
        .center_y()
        .radius(9.0)
        .fill(if visual_on { p.accent } else { p.badge_bg })
        .border(1.0, if visual_on { p.accent } else { p.border });

    sw = if visual_on {
        sw.child(spacer()).child(knob)
    } else {
        sw.child(knob).child(spacer())
    };

    if enabled {
        sw.on_press_tx(move |st: &mut SettingsState, tx| {
            st.ui.open_dropdown = None;
            on_press(st, tx);
        })
    } else {
        sw
    }
}

fn segmented_control(
    key_prefix: &'static str,
    options: &[&'static str],
    active_idx: usize,
    enabled: bool,
    p: &Palette,
    on_select: impl Fn(&mut SettingsState, usize, &mut Tx) + 'static,
) -> El {
    let callback = std::rc::Rc::new(on_select);
    let mut bar = row()
        .key(key_prefix)
        .h(28.0)
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border);

    for (idx, &opt) in options.iter().enumerate() {
        let active = idx == active_idx;
        let mut seg = row()
            .key(format!("{key_prefix}-{idx}"))
            .role("button")
            .label(opt)
            .focusable(enabled)
            .disabled(!enabled)
            .h(22.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .fill(if active {
                if enabled { p.hover } else { p.badge_bg }
            } else {
                Color::TRANSPARENT
            })
            .child(
                text(opt)
                    .font(TextStyle::new(
                        12.0,
                        if active && enabled { 600.0 } else { 400.0 },
                    ))
                    .color(if active && enabled {
                        p.text
                    } else {
                        p.text_muted
                    }),
            );
        if enabled {
            let cb = std::rc::Rc::clone(&callback);
            seg = seg
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.ui.open_dropdown = None;
                    cb(st, idx, tx);
                });
        }
        bar = bar.child(seg);
    }

    bar
}

pub(super) fn dropdown_trigger(
    key: &'static str,
    a11y_label: &'static str,
    value_text: String,
    is_open: bool,
    dropdown_id: Option<SettingsDropdown>,
    enabled: bool,
    p: &Palette,
) -> El {
    dropdown_trigger_prefixed(
        key,
        a11y_label,
        None,
        value_text,
        is_open,
        dropdown_id,
        enabled,
        p,
    )
}

/// [`dropdown_trigger`] with an optional muted `prefix` ("Dark:") before the value, used for
/// compact inline pickers.
#[allow(clippy::too_many_arguments)]
fn dropdown_trigger_prefixed(
    key: &'static str,
    a11y_label: &'static str,
    prefix: Option<&'static str>,
    value_text: String,
    is_open: bool,
    dropdown_id: Option<SettingsDropdown>,
    enabled: bool,
    p: &Palette,
) -> El {
    let mut btn = row()
        .key(key)
        .role("button")
        .label(format!("{a11y_label}: {value_text}"))
        .focusable(enabled)
        .disabled(!enabled)
        .h(28.0)
        .min_w(if prefix.is_some() { 0.0 } else { 130.0 })
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, if is_open { p.accent } else { p.border });
    if let Some(prefix) = prefix {
        btn = btn.child(
            text(prefix)
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text_muted),
        );
    }
    btn = btn
        .child(
            text(value_text)
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text)
                .grow(if prefix.is_some() { 0.0 } else { 1.0 }),
        )
        .child(dropdown_chevron(p.text_muted));

    if enabled && let Some(id) = dropdown_id {
        btn = btn.hover(p.hover).on_press(move |st: &mut SettingsState| {
            st.ui.open_dropdown = if st.ui.open_dropdown == Some(id) {
                None
            } else {
                Some(id)
            };
        });
    }
    btn
}

/// Small vector "▾" chevron drawn with a stroked path so it stays crisp at any scale.
fn dropdown_chevron(color: Color) -> El {
    el().size(10.0, 10.0)
        .shrink()
        .shape(rune::Shape::new().view_box(10.0, 10.0).stroke_svg(
            "M 2 3.5 L 5 6.5 L 8 3.5",
            1.4,
            rune::LineCap::Round,
            color,
        ))
}

pub(super) fn dropdown_popover(
    menu_key: &'static str,
    trigger_key: &'static str,
    menu_label: &'static str,
    options: Vec<(String, bool)>,
    p: &Palette,
    on_select: impl Fn(&mut SettingsState, usize, &mut Tx) + 'static,
) -> El {
    let callback = std::rc::Rc::new(on_select);
    let mut list = col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .gap(2.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });

    for (idx, (label, selected)) in options.into_iter().enumerate() {
        let cb = std::rc::Rc::clone(&callback);
        let check = if selected { "✓" } else { "" };
        list = list.child(
            row()
                .key(format!("{menu_key}-opt-{idx}"))
                .role("button")
                .label(label.clone())
                .focusable(true)
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(5.0)
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.ui.open_dropdown = None;
                    cb(st, idx, tx);
                })
                .child(
                    text(check)
                        .w(12.0)
                        .font(TextStyle::new(11.5, 600.0))
                        .color(p.accent),
                )
                .child(
                    text(label)
                        .font(TextStyle::new(12.5, if selected { 500.0 } else { 400.0 }))
                        .color(p.text),
                ),
        );
    }

    col()
        .key(menu_key)
        .role("menu")
        .label(menu_label)
        .min_w(168.0)
        .max_h(240.0)
        .padding(4.0)
        .radius(8.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .shadow(
            8.0,
            20.0,
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.32,
            },
        )
        .anchored_fit(trigger_key, Side::Bottom, Align::End, 4.0)
        .modal_tx(true, |st: &mut SettingsState, _| {
            st.ui.open_dropdown = None;
        })
        .child(list)
}

pub(super) fn secondary_button(
    key: impl Into<String>,
    label: impl Into<String>,
    destructive: bool,
    enabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let mut btn = row()
        .key(key.into())
        .role("button")
        .label(label.clone())
        .focusable(enabled)
        .disabled(!enabled)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            text(label)
                .font(TextStyle::new(12.5, 500.0))
                .color(if !enabled {
                    p.text_muted
                } else if destructive {
                    p.danger
                } else {
                    p.text
                }),
        );

    if enabled {
        btn = btn.hover(p.hover).on_press_tx(on_press);
    } else {
        btn = btn.dim(0.45);
    }
    btn
}

/// Compact 24pt secondary button for group headers and list rows.
pub(super) fn small_button(
    key: impl Into<String>,
    label: impl Into<String>,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    row()
        .key(key.into())
        .role("button")
        .label(label.clone())
        .focusable(true)
        .h(24.0)
        .px(10.0)
        .center()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .hover(p.hover)
        .on_press_tx(on_press)
        .child(text(label).font(TextStyle::new(12.0, 500.0)).color(p.text))
}

/// Borderless text button ("Remove") that sits faint at rest and brightens while its row
/// (the nearest `hover_group`) is hovered or focused.
fn text_button(
    key: impl Into<String>,
    label: &'static str,
    a11y_label: String,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(a11y_label)
        .focusable(true)
        .h(22.0)
        .px(6.0)
        .center()
        .radius(5.0)
        .hover(p.hover)
        .on_press_tx(on_press)
        .child(
            text(label)
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_faint)
                .group_color(p.danger),
        )
}

/// A full-width result line under a card's rows: a dot and the message, green for success,
/// red for an error (`(message, is_error)`).
fn status_message_row(key: &str, (msg, is_err): &(String, bool), p: &Palette) -> El {
    let color = if *is_err { p.danger } else { p.success };
    row()
        .key(key)
        .w_full()
        .min_h(36.0)
        .px(ROW_PAD_X)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(el().w(6.0).h(6.0).radius(3.0).fill(color))
        .child(
            text(msg.clone())
                .font(TextStyle::new(12.0, 400.0))
                .color(color)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}

fn status_pill(label: impl Into<String>, color: Color, p: &Palette) -> El {
    row()
        .h(24.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(5.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(el().w(6.0).h(6.0).radius(3.0).fill(color))
        .child(
            text(label.into())
                .font(TextStyle::new(11.5, 500.0))
                .color(color),
        )
}

pub(super) fn format_retention_label(days: u32) -> String {
    for &(value, label) in RETENTION_OPTIONS {
        if value == days {
            return label.to_owned();
        }
    }
    if days == 1 {
        "1 day".to_owned()
    } else {
        format!("{days} days")
    }
}

fn format_max_items_label(max_items: usize) -> String {
    for &(value, label) in MAX_ITEMS_OPTIONS {
        if value == max_items {
            return label.to_owned();
        }
    }
    format!("{max_items} items")
}

fn accent_swatch_color(slot: u8, p: &Palette) -> Color {
    match slot {
        1 => p.danger,
        2 => p.success,
        3 => p.warning,
        4 => p.tiles[0],
        5 => p.tiles[2],
        6 => p.tiles[5],
        _ => p.accent,
    }
}

fn theme_card(entry: &ThemeEntry, preview: Palette, active: bool, p: &Palette) -> El {
    let theme_id = entry.id.clone();
    let mode_label = if preview.dark { "Dark" } else { "Light" };

    let preview_box = col()
        .w_full()
        .h(50.0)
        .padding(6.0)
        .gap(4.0)
        .radius(6.0)
        .fill(preview.bg)
        .border(1.0, preview.border)
        .child(
            row()
                .w_full()
                .h(14.0)
                .px(5.0)
                .gap(4.0)
                .center_y()
                .radius(4.0)
                .fill(preview.surface)
                .child(el().w(18.0).h(5.0).radius(2.5).fill(preview.accent))
                .child(el().w(34.0).h(4.0).radius(2.0).fill(preview.text_faint)),
        )
        .child(
            row()
                .w_full()
                .h(12.0)
                .px(4.0)
                .gap(4.0)
                .center_y()
                .radius(3.0)
                .fill(preview.hover)
                .child(el().w(6.0).h(6.0).radius(2.0).fill(preview.tiles[0]))
                .child(el().w(46.0).h(4.0).radius(2.0).fill(preview.text)),
        )
        .child(
            row()
                .w_full()
                .h(10.0)
                .px(4.0)
                .gap(4.0)
                .center_y()
                .child(el().w(6.0).h(6.0).radius(2.0).fill(preview.tiles[1]))
                .child(el().w(36.0).h(4.0).radius(2.0).fill(preview.text_faint)),
        );

    let mut meta_row = row()
        .w_full()
        .center_y()
        .child(
            text(mode_label)
                .font(TextStyle::new(11.0, 400.0))
                .color(p.text_faint),
        )
        .child(spacer());

    if active {
        meta_row = meta_row.child(
            el().px(5.0).py(1.5).radius(4.0).fill(p.accent).child(
                text("Active")
                    .font(TextStyle::new(9.5, 600.0))
                    .color(p.accent_text),
            ),
        );
    }

    col()
        .key(format!("theme-{}", entry.id.to_ascii_lowercase()))
        .role("button")
        .label(entry.label.clone())
        .focusable(true)
        .w(THEME_CARD_WIDTH)
        .padding(8.0)
        .gap(6.0)
        .radius(8.0)
        .fill(if active { p.hover } else { p.bg })
        .border(
            if active { 1.5 } else { 1.0 },
            if active { p.accent } else { p.border },
        )
        .hover(p.hover)
        .on_press_tx(move |st: &mut SettingsState, tx| {
            st.prefs.theme = ThemeRef::new(theme_id.clone());
            st.prefs.theme_source = ThemeSource::Launch;
            st.prefs.match_system_appearance = false;
            st.ui.open_dropdown = None;
            sync_prefs_and_launcher(st, tx);
        })
        .child(preview_box)
        .child(
            col()
                .w_full()
                .gap(3.0)
                .child(
                    text(entry.label.clone())
                        .font(TextStyle::new(11.5, 600.0))
                        .color(p.text)
                        .truncate(),
                )
                .child(meta_row),
        )
}

/// The strip above the sidebar search box. On macOS it clears the traffic lights over the
/// transparent titlebar. Linux compositors such as Hyprland draw no window frame, so it carries
/// a close button there. Either way it drags the window.
fn sidebar_titlebar(p: &Palette) -> El {
    let strip = row()
        .key("settings-sidebar-titlebar")
        .w_full()
        .h(SIDEBAR_TITLEBAR_H)
        .center_y()
        .window_drag();
    if !cfg!(target_os = "linux") {
        return strip;
    }
    strip.child(
        row()
            .key("settings-close")
            .role("button")
            .label("Close Settings")
            .focusable(true)
            .w(22.0)
            .h(22.0)
            .center()
            .radius(11.0)
            .hover(p.hover)
            .on_press_tx(|_: &mut SettingsState, tx: &mut Tx| tx.close_window())
            .child(
                text("×")
                    .font(TextStyle::new(17.0, 400.0))
                    .color(p.text_muted),
            ),
    )
}

fn render_sidebar(s: &SettingsState, p: &Palette) -> El {
    let query = s.ui.sidebar_query.text.as_str();
    let searching = !query.trim().is_empty();
    let search_box = row()
        .key("settings-search-box")
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(6.0)
        .mb(8.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(icons::render_glyph(Glyph::Search, 13.0, p.text_faint))
        .child(
            text_input(&s.ui.sidebar_query, TextStyle::new(12.5, 400.0))
                .key("settings-search")
                .label("Search settings")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(p.text)
                .placeholder("Search settings", p.text_faint)
                .on_edit(|st: &mut SettingsState| &mut st.ui.sidebar_query)
                .on_input_change(|st: &mut SettingsState, _| {
                    st.ui.open_dropdown = None;
                    // Keep the content pane on a result while typing.
                    let hits = search_settings(&st.ui.sidebar_query.text);
                    if !hits.iter().any(|h| h.section == st.ui.section)
                        && let Some(first) = hits.first()
                    {
                        st.ui.section = first.section;
                    }
                })
                .on_submit(jump_to_first_search_hit),
        );

    let mut nav = col()
        .key("settings-sidebar")
        .w(210.0)
        .h_full()
        .fill(p.surface)
        .px(10.0)
        .pb(14.0)
        .gap(2.0)
        // Keeps the search box clear of the traffic lights, which sit over
        // the transparent titlebar, and lets the strip drag the window.
        .child(sidebar_titlebar(p))
        .child(search_box);

    let hits = search_settings(query);
    for hit in &hits {
        let section = hit.section;
        let selected = s.ui.section == section;
        nav = nav.child(
            row()
                .key(section.key())
                .role("button")
                .label(section.title())
                .focusable(true)
                .w_full()
                .h(32.0)
                .px(8.0)
                .gap(10.0)
                .radius(7.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press(move |st: &mut SettingsState| {
                    st.ui.section = section;
                    st.ui.open_dropdown = None;
                })
                .child({
                    let (tile_bg, tile_fg) = p.tile_pair(section.tile_index());
                    icons::render_tile_glyph(section.icon(), 20.0, 5.0, tile_bg, tile_fg)
                })
                .child(
                    text(section.title())
                        .font(TextStyle::new(13.0, if selected { 500.0 } else { 400.0 }))
                        .color(p.text),
                ),
        );
        if searching {
            for (idx, (label, row_key)) in hit.rows.iter().take(4).enumerate() {
                let target = row_key.clone();
                nav = nav.child(
                    row()
                        .key(format!("{}-hit-{idx}", section.key()))
                        .role("button")
                        .label(format!("{} › {label}", section.title()))
                        .focusable(true)
                        .w_full()
                        .h(24.0)
                        .pl(38.0)
                        .pr(8.0)
                        .radius(6.0)
                        .center_y()
                        .hover(p.hover)
                        .on_press_tx(move |st: &mut SettingsState, tx| {
                            st.ui.section = section;
                            st.ui.open_dropdown = None;
                            tx.scroll_into_view(target.clone());
                        })
                        .child(
                            text(label.clone())
                                .font(TextStyle::new(12.0, 400.0))
                                .color(p.text_muted)
                                .truncate()
                                .min_w(0.0),
                        ),
                );
            }
        }
    }

    if hits.is_empty() {
        nav = nav.child(
            text("No settings found")
                .key("settings-search-empty")
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text_faint)
                .px(8.0)
                .py(8.0),
        );
    }

    nav
}

fn render_header(section: SettingsSection, right_control: Option<El>, p: &Palette) -> El {
    let left = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(
            text(section.title())
                .key("settings-section-title")
                .role("heading")
                .font(TextStyle::new(20.0, 600.0))
                .color(p.text),
        )
        .child(
            text(section.description())
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text_muted),
        );

    let mut header = row().w_full().center_y().gap(16.0).child(left);
    if let Some(ctrl) = right_control {
        header = header.child(ctrl);
    }
    header
}

fn format_pop_to_root_label(secs: u32) -> String {
    for &(value, label) in POP_TO_ROOT_OPTIONS {
        if value == secs {
            return label.to_owned();
        }
    }
    match secs {
        0 => "Never".to_owned(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

fn render_general_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut startup_rows = vec![
        setting_row(
            "Launch hotkey",
            Some("Global shortcut to toggle Launch anywhere".to_owned()),
            render_shortcut_recorder_hug(
                "shortcut-launcher",
                "Launch hotkey",
                &s.launcher_recorder,
                p,
                |st: &mut SettingsState| &mut st.launcher_recorder,
                |st: &mut SettingsState, next, tx| {
                    handle_app_shortcut_change(st, AppShortcutSlot::Launcher, next, tx)
                },
            ),
            true,
            p,
        ),
        #[cfg(not(target_os = "windows"))]
        setting_row(
            "Launch at login",
            Some(HINT_COMING_SOON.to_owned()),
            toggle_switch(
                "toggle-launch-at-login",
                "Launch at login",
                false,
                false,
                p,
                |_, _| {},
            ),
            false,
            p,
        ),
        #[cfg(target_os = "windows")]
        setting_row(
            "Launch at login",
            Some(
                s.ui.launch_at_login_error
                    .clone()
                    .unwrap_or_else(|| "Start Launch when you sign in to Windows".to_owned()),
            ),
            toggle_switch(
                "toggle-launch-at-login",
                "Launch at login",
                s.ui.launch_at_login,
                true,
                p,
                |st, _| {
                    let next = !st.ui.launch_at_login;
                    // Tests and headless runs never touch the real registry.
                    let result = if cfg!(test) || rune::is_headless() {
                        Ok(())
                    } else {
                        launch_macos_ffi::set_launch_at_login(next)
                    };
                    match result {
                        Ok(()) => {
                            st.ui.launch_at_login = next;
                            st.ui.launch_at_login_error = None;
                        }
                        Err(err) => st.ui.launch_at_login_error = Some(err),
                    }
                },
            ),
            true,
            p,
        ),
        pref_toggle_row(
            "toggle-show-menu-bar",
            "Show in menu bar",
            &crate::shortcut_ui::key_text("When hidden, open Launch with the hotkey or ⌘,"),
            s.prefs.show_menu_bar,
            |prefs| &mut prefs.show_menu_bar,
            p,
        ),
    ];
    #[cfg(target_os = "linux")]
    if crate::hyprland_session() {
        startup_rows.push(pref_toggle_row(
            "toggle-hyprland-hotkeys",
            "Bind hotkeys in Hyprland",
            "Hyprland listens for the hotkeys you set in Launch. Keys your own config binds are \
             left alone, and no file is changed",
            s.prefs.hyprland_hotkeys,
            |prefs| &mut prefs.hyprland_hotkeys,
            p,
        ));
    }
    let startup_card = settings_card("general-startup-card", startup_rows, p);

    let text_size_idx = usize::from(s.prefs.text_scale == TextScale::Large);
    let window_mode_idx = usize::from(s.prefs.window_mode == WindowMode::Compact);
    let launcher_style_idx = usize::from(s.prefs.launcher_style == LauncherStyle::Minimal);
    let window_pos_idx = match s.prefs.window_position {
        WindowPosition::Cursor => 0,
        WindowPosition::Center => 1,
        WindowPosition::Top => 2,
    };
    let nav_idx = usize::from(s.prefs.nav_style == NavStyle::Vim);

    let behavior_card = settings_card(
        "general-behavior-card",
        vec![
            setting_row(
                "Text size",
                Some("Adjust launcher typography and row density".to_owned()),
                segmented_control(
                    "seg-text-size",
                    &["Default", "Large"],
                    text_size_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.text_scale = if idx == 1 {
                            TextScale::Large
                        } else {
                            TextScale::Default
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Window mode",
                Some("Compact shows only the search bar until you type".to_owned()),
                segmented_control(
                    "seg-window-mode",
                    &["Default", "Compact"],
                    window_mode_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.window_mode = if idx == 1 {
                            WindowMode::Compact
                        } else {
                            WindowMode::Default
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Launcher style",
                Some(
                    "Minimal is a dense list with an accent border, like walker or wofi".to_owned(),
                ),
                segmented_control(
                    "seg-launcher-style",
                    &["Standard", "Minimal"],
                    launcher_style_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.launcher_style = if idx == 1 {
                            LauncherStyle::Minimal
                        } else {
                            LauncherStyle::Standard
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Window position",
                Some("Choose where the launcher panel opens".to_owned()),
                segmented_control(
                    "seg-window-position",
                    &["Cursor", "Center", "Top"],
                    window_pos_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.window_position = match idx {
                            1 => WindowPosition::Center,
                            2 => WindowPosition::Top,
                            _ => WindowPosition::Cursor,
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Pop to root search after",
                Some("Return to root search when reopening after inactivity".to_owned()),
                dropdown_trigger(
                    "dropdown-pop-to-root",
                    "Pop to root search after",
                    format_pop_to_root_label(s.prefs.pop_to_root_secs),
                    s.ui.open_dropdown == Some(SettingsDropdown::PopToRoot),
                    Some(SettingsDropdown::PopToRoot),
                    true,
                    p,
                ),
                true,
                p,
            ),
            setting_row(
                "Navigation keys",
                Some(
                    crate::shortcut_ui::key_text("Optionally enable ⌃J / ⌃K / ⌃N / ⌃P navigation")
                        .into_owned(),
                ),
                segmented_control(
                    "seg-nav-keys",
                    &["Arrows", "+ Vim"],
                    nav_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.nav_style = if idx == 1 {
                            NavStyle::Vim
                        } else {
                            NavStyle::Arrows
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    vec![
        group("Startup & shortcut", startup_card, p),
        group("Appearance & behaviour", behavior_card, p),
    ]
}

/// Linux, while matching the system: whether that means the desktop's colours or a Dark and a
/// Light theme.
fn match_desktop_row(s: &SettingsState, p: &Palette) -> Option<El> {
    (cfg!(target_os = "linux") && s.prefs.match_system_appearance).then(|| {
        pref_toggle_row(
            "toggle-match-desktop",
            "Follow the desktop's colours",
            "Change with your Hyprland, terminal or GTK theme. Off: pick a Dark and a Light theme",
            s.prefs.match_desktop_theme,
            |prefs| &mut prefs.match_desktop_theme,
            p,
        )
    })
}

/// Linux: how much of Hyprland's own look Launch follows. Nothing elsewhere.
fn hyprland_theme_rows(s: &SettingsState, p: &Palette) -> Vec<El> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    vec![
        pref_toggle_row(
            "toggle-desktop-font",
            "Use the desktop's font",
            "While the theme follows the desktop, text uses your GTK interface font",
            s.prefs.desktop_font,
            |prefs| &mut prefs.desktop_font,
            p,
        ),
        pref_toggle_row(
            "toggle-hyprland-accent",
            "Hyprland border as accent",
            "Use your active window border colour (when you've set one) instead of the \
             theme's accent or the swatch above",
            s.prefs.hyprland_accent,
            |prefs| &mut prefs.hyprland_accent,
            p,
        ),
        pref_toggle_row(
            "toggle-hyprland-shape",
            "Match Hyprland corners and gaps",
            "The launcher and notch panel use your window rounding, and the panel sits your \
             outer gap below the bar",
            s.prefs.hyprland_shape,
            |prefs| &mut prefs.hyprland_shape,
            p,
        ),
        setting_row(
            "Wallpapers folder",
            Some(match &s.prefs.wallpaper_dir {
                Some(dir) => abbreviate_home(dir),
                None => "Default · ~/Pictures/Wallpapers, Omarchy, ~/.local/share/backgrounds"
                    .to_owned(),
            }),
            {
                let mut controls = row().gap(8.0).center_y().child(secondary_button(
                    "themes-wallpaper-choose",
                    "Choose…",
                    false,
                    s.persist_prefs,
                    p,
                    choose_wallpaper_folder,
                ));
                if s.prefs.wallpaper_dir.is_some() {
                    controls = controls.child(secondary_button(
                        "themes-wallpaper-default",
                        "Use default",
                        false,
                        true,
                        p,
                        |st, tx| {
                            st.prefs.wallpaper_dir = None;
                            sync_prefs_and_launcher(st, tx);
                        },
                    ));
                }
                controls
            },
            true,
            p,
        ),
    ]
}

fn choose_wallpaper_folder(st: &mut SettingsState, tx: &mut Tx) {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        let options = rune::FileDialogOptions {
            title: "Choose a wallpapers folder".to_owned(),
            directory: st.prefs.wallpaper_dir.clone(),
            ..rune::FileDialogOptions::default()
        };
        tx.open_folder(options, |st: &mut SettingsState, result, tx| {
            if let Ok(Some(dir)) = result {
                st.prefs.wallpaper_dir = Some(dir);
                sync_prefs_and_launcher(st, tx);
            }
        });
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (st, tx);
    }
}

/// The choices of the "Background opacity" row, in its order.
const PANEL_OPACITIES: [Option<u8>; 5] = [None, Some(50), Some(70), Some(85), Some(100)];

fn render_themes_section(
    s: &SettingsState,
    available_themes: &[ThemeEntry],
    system_dark: bool,
    p: &Palette,
) -> Vec<El> {
    let source_idx = if s.prefs.theme_source == ThemeSource::Ghostty {
        1
    } else {
        0
    };
    let source_hint = if s.prefs.theme_source == ThemeSource::Ghostty {
        match ghostty_detected_theme(system_dark) {
            Some(name) => format!("Detected: {name}"),
            None => "No theme set in ~/.config/ghostty/config".to_owned(),
        }
    } else if ThemeRef::new(s.theme_cache.borrow_mut().resolved_name(
        &s.prefs,
        &s.data_dir,
        system_dark,
    ))
    .is_desktop()
    {
        match s.theme_cache.borrow().desktop_source() {
            Some(source) => format!("Desktop colours from {source}"),
            None => "No desktop theme found (Omarchy, pywal, base16, terminal, GTK, Waybar, \
                 launcher); using Tokyo Night"
                .to_owned(),
        }
    } else {
        "Bundled and imported Ghostty-format themes".to_owned()
    };

    let active_slot = s.prefs.accent_slot.clamp(1, 6);
    let mut swatches = row().key("accent-swatches").gap(4.0).center_y();
    for (slot, name) in ACCENT_SLOT_LABELS {
        let is_selected = slot == active_slot;
        let color = accent_swatch_color(slot, p);
        // 22pt disc inside a 28pt hit target; the selected one gets a 2pt `text` ring.
        swatches = swatches.child(
            el().key(format!("accent-slot-{slot}"))
                .role("button")
                .label(format!("Accent {name}"))
                .checked(is_selected)
                .focusable(true)
                .w(28.0)
                .h(28.0)
                .radius(14.0)
                .center()
                .border(
                    2.0,
                    if is_selected {
                        p.text
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .on_press_tx(move |st: &mut SettingsState, tx| {
                    st.prefs.accent_slot = slot;
                    st.ui.open_dropdown = None;
                    sync_prefs_and_launcher(st, tx);
                })
                .child(el().w(22.0).h(22.0).radius(11.0).fill(color)),
        );
    }

    let match_on = s.prefs.match_system_appearance;
    let match_desktop = match_on && s.prefs.match_desktop_theme;
    let mut match_controls = row().gap(8.0).center_y();
    if match_on && !match_desktop {
        match_controls = match_controls
            .child(dropdown_trigger_prefixed(
                "dropdown-theme-dark",
                "Dark appearance theme",
                Some("Dark:"),
                theme_label(available_themes, s.prefs.theme_dark.as_str()),
                s.ui.open_dropdown == Some(SettingsDropdown::ThemeDark),
                Some(SettingsDropdown::ThemeDark),
                true,
                p,
            ))
            .child(dropdown_trigger_prefixed(
                "dropdown-theme-light",
                "Light appearance theme",
                Some("Light:"),
                theme_label(available_themes, s.prefs.theme_light.as_str()),
                s.ui.open_dropdown == Some(SettingsDropdown::ThemeLight),
                Some(SettingsDropdown::ThemeLight),
                true,
                p,
            ));
    }
    match_controls = match_controls.child(toggle_switch(
        "toggle-match-system",
        "Match system appearance",
        match_on,
        true,
        p,
        |st, tx| {
            st.prefs.match_system_appearance = !st.prefs.match_system_appearance;
            if st.prefs.match_system_appearance {
                // Match system appearance only applies to Launch-sourced themes.
                st.prefs.theme_source = ThemeSource::Launch;
            } else {
                st.ui.open_dropdown = None;
            }
            sync_prefs_and_launcher(st, tx);
        },
    ));

    let source_card = settings_card(
        "themes-source-card",
        vec![
            setting_row(
                "Theme source",
                Some(source_hint),
                segmented_control(
                    "seg-theme-source",
                    &["Launch", "Ghostty"],
                    source_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.theme_source = if idx == 1 {
                            ThemeSource::Ghostty
                        } else {
                            ThemeSource::Launch
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Match system appearance",
                Some(if match_desktop {
                    "Follows your desktop's own theme".to_owned()
                } else if match_on {
                    format!("Follows {APPEARANCE_SOURCE} Dark and Light mode")
                } else {
                    format!("Switch themes with {APPEARANCE_SOURCE} Dark and Light mode")
                }),
                match_controls,
                true,
                p,
            ),
        ]
        .into_iter()
        .chain(match_desktop_row(s, p))
        .chain([
            setting_row(
                "Accent colour",
                Some("Used for highlights and controls".to_owned()),
                swatches,
                true,
                p,
            ),
            setting_row(
                "Icon style",
                Some("Colour variant for sidebar, command and list icons".to_owned()),
                segmented_control(
                    "seg-icon-theme",
                    &["Colourful", "Tinted", "Accent", "Mono"],
                    IconTheme::ALL
                        .iter()
                        .position(|t| *t == s.prefs.icon_theme)
                        .unwrap_or(0),
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.icon_theme = IconTheme::ALL[idx.min(IconTheme::ALL.len() - 1)];
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Background opacity",
                Some(
                    "How see-through the launcher is. Theme: what the theme or your terminal uses"
                        .to_owned(),
                ),
                segmented_control(
                    "seg-panel-opacity",
                    &["Theme", "50%", "70%", "85%", "100%"],
                    PANEL_OPACITIES
                        .iter()
                        .position(|o| *o == s.prefs.panel_opacity)
                        .unwrap_or(0),
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.panel_opacity = PANEL_OPACITIES[idx];
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
        ])
        .chain(hyprland_theme_rows(s, p))
        .collect(),
        p,
    );

    let resolved_name =
        s.theme_cache
            .borrow_mut()
            .resolved_name(&s.prefs, &s.data_dir, system_dark);
    let mut grid = row().key("theme-picker").w_full().flex_wrap().gap(8.0);
    let mut shown = 0usize;
    for entry in available_themes {
        let preview =
            s.theme_cache
                .borrow_mut()
                .preview_palette(&entry.id, &s.data_dir, s.prefs.accent_slot);
        let visible = match s.ui.theme_filter {
            ThemeFilter::All => true,
            ThemeFilter::Dark => preview.dark,
            ThemeFilter::Light => !preview.dark,
        };
        if !visible {
            continue;
        }
        shown += 1;
        let active = resolved_name.eq_ignore_ascii_case(&entry.id);
        grid = grid.child(theme_card(entry, preview, active, p));
    }
    if shown == 0 {
        grid = grid.child(
            text("No themes match this filter")
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text_faint)
                .py(8.0),
        );
    }

    let filter_idx = match s.ui.theme_filter {
        ThemeFilter::All => 0,
        ThemeFilter::Dark => 1,
        ThemeFilter::Light => 2,
    };
    let library_card = col()
        .key("themes-library-card")
        .w_full()
        .padding(ROW_PAD_X)
        .gap(12.0)
        .radius(GROUP_RADIUS)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            row()
                .w_full()
                .center_y()
                .child(segmented_control(
                    "seg-theme-filter",
                    &["All", "Dark", "Light"],
                    filter_idx,
                    true,
                    p,
                    |st, idx, _| {
                        st.ui.theme_filter = match idx {
                            1 => ThemeFilter::Dark,
                            2 => ThemeFilter::Light,
                            _ => ThemeFilter::All,
                        };
                    },
                ))
                .child(spacer())
                .child(
                    text(format!(
                        "{shown} {}",
                        if shown == 1 { "theme" } else { "themes" }
                    ))
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.text_faint),
                ),
        )
        .child(grid);

    let themes_dir = s.data_dir.join("themes");
    let folder_controls = row()
        .gap(8.0)
        .center_y()
        .child(secondary_button(
            "import-theme-btn",
            "Import…",
            false,
            true,
            p,
            |st, tx| {
                #[cfg(target_os = "windows")]
                let _ = st;
                #[cfg(target_os = "windows")]
                {
                    if cfg!(test) || rune::is_headless() {
                        return;
                    }
                    let options = rune::FileDialogOptions {
                        title: "Import Ghostty Theme".to_owned(),
                        ..rune::FileDialogOptions::default()
                    };
                    tx.open_file(options, |st: &mut SettingsState, result, tx| {
                        if let Ok(Some(src_path)) = result {
                            import_theme_into_settings(st, &src_path, tx);
                        }
                    });
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let Some(src_path) = crate::platform_dialogs::pick_file("Import Ghostty Theme")
                    else {
                        return;
                    };
                    import_theme_into_settings(st, &src_path, tx);
                }
            },
        ))
        .child(secondary_button(
            "reveal-themes-folder",
            "Reveal",
            false,
            true,
            p,
            |st, tx| {
                let dir = st.data_dir.join("themes");
                let _ = std::fs::create_dir_all(&dir);
                let _ = tx.reveal_path(dir);
            },
        ));

    let mut folder_rows = vec![setting_row_styled_hint(
        "Themes folder",
        Some(abbreviate_home(&themes_dir)),
        true,
        folder_controls,
        true,
        p,
    )];
    if let Some(status) = &s.ui.theme_import_status {
        folder_rows.push(status_message_row("theme-import-status", status, p));
    }
    let folder_card = settings_card("themes-folder-card", folder_rows, p);

    vec![
        group("Appearance", source_card, p),
        group_with(
            "Theme library",
            Some(
                if cfg!(target_os = "macos") {
                    "⌘⇧T cycles themes from anywhere"
                } else {
                    "Ctrl+Shift+T cycles themes from anywhere"
                }
                .to_owned(),
            ),
            None,
            library_card,
            p,
        ),
        group("Custom themes", folder_card, p),
    ]
}

/// Display label for a theme id, falling back to the id itself.
fn theme_label(available_themes: &[ThemeEntry], id: &str) -> String {
    available_themes
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(id))
        .map_or_else(
            || ThemeRef::new(id.to_owned()).display_name().to_owned(),
            |e| e.label.clone(),
        )
}

/// Copies a Ghostty theme into `<data>/themes`, activates it and reports the outcome inline.
fn import_theme_into_settings(st: &mut SettingsState, src_path: &std::path::Path, tx: &mut Tx) {
    match import_theme_file(src_path, &st.data_dir) {
        Ok(entry) => {
            st.theme_cache.borrow_mut().invalidate();
            st.prefs.theme = ThemeRef::new(entry.id.clone());
            st.prefs.theme_source = ThemeSource::Launch;
            st.prefs.match_system_appearance = false;
            st.ui.theme_import_status = Some((format!("Imported \"{}\"", entry.label), false));
            sync_prefs_and_refresh_items(st, tx);
        }
        Err(err) => {
            st.ui.theme_import_status = Some((err, true));
        }
    }
}

fn render_clipboard_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let (clip_total, clip_pinned) = {
        let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        (store.items().len(), store.pinned_count())
    };

    let limits_card = settings_card(
        "clipboard-limits-card",
        vec![
            setting_row(
                "Hotkey",
                Some("Global shortcut to open Clipboard History".to_owned()),
                render_shortcut_recorder_hug(
                    "shortcut-clipboard",
                    "Clipboard History hotkey",
                    &s.clipboard_recorder,
                    p,
                    |st: &mut SettingsState| &mut st.clipboard_recorder,
                    |st: &mut SettingsState, next, tx| {
                        handle_app_shortcut_change(st, AppShortcutSlot::Clipboard, next, tx)
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Keep history for",
                Some("Pinned entries are never expired automatically".to_owned()),
                dropdown_trigger(
                    "dropdown-clip-retention",
                    "Keep history for",
                    format_retention_label(s.prefs.clipboard_retention_days),
                    s.ui.open_dropdown == Some(SettingsDropdown::Retention),
                    Some(SettingsDropdown::Retention),
                    true,
                    p,
                ),
                true,
                p,
            ),
            setting_row(
                "Maximum items",
                Some("Oldest unpinned items are pruned past this limit".to_owned()),
                dropdown_trigger(
                    "dropdown-clip-max-items",
                    "Maximum items",
                    format_max_items_label(s.prefs.clipboard_max_items),
                    s.ui.open_dropdown == Some(SettingsDropdown::MaxItems),
                    Some(SettingsDropdown::MaxItems),
                    true,
                    p,
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let primary_idx = usize::from(s.prefs.clipboard_primary == ClipboardPrimaryAction::Paste);
    let mut behavior_rows = vec![
        setting_row(
            "Primary action",
            Some(
                crate::shortcut_ui::key_text("Swaps ↵ and ⇧↵ when activating a clipboard item")
                    .into_owned(),
            ),
            segmented_control(
                "seg-clip-primary",
                &["Copy", "Paste"],
                primary_idx,
                true,
                p,
                |st, idx, tx| {
                    st.prefs.clipboard_primary = if idx == 1 {
                        ClipboardPrimaryAction::Paste
                    } else {
                        ClipboardPrimaryAction::Copy
                    };
                    sync_prefs_and_launcher(st, tx);
                },
            ),
            true,
            p,
        ),
        pref_toggle_row(
            "toggle-clip-bump",
            "Move item to top after use",
            "Bring recently pasted entries back to the top",
            s.prefs.clipboard_bump_on_use,
            |prefs| &mut prefs.clipboard_bump_on_use,
            p,
        ),
        setting_row(
            "Skip concealed & transient items",
            Some("Ignore password managers and temporary pasteboard entries".to_owned()),
            toggle_switch(
                "toggle-clip-concealed",
                "Skip concealed & transient items",
                s.prefs.clipboard_skip_concealed,
                true,
                p,
                |st, tx| {
                    st.prefs.clipboard_skip_concealed = !st.prefs.clipboard_skip_concealed;
                    update_clipboard_store_config(st, tx);
                },
            ),
            true,
            p,
        ),
    ];
    // macOS only: on Linux nothing can be granted (Hyprland pastes, elsewhere Launch copies),
    // and Settings → Permissions says which.
    if cfg!(target_os = "macos")
        && !s.post_access_granted
        && s.prefs.clipboard_primary == ClipboardPrimaryAction::Paste
    {
        behavior_rows.push(setting_row(
            "Paste permission",
            Some(
                "Accessibility is required to paste into other apps (remove & re-add Launch after updates)".to_owned(),
            ),
            row()
                .gap(8.0)
                .center_y()
                .child(status_pill("Needs Accessibility", p.warning, p))
                .child(secondary_button(
                    "grant-clipboard-access",
                    "Grant Access",
                    false,
                    true,
                    p,
                    |st, _| {
                        let post_ok =
                            request_post_event_access() || has_post_event_access();
                        st.post_access_granted = post_ok;
                        if !post_ok {
                            open_privacy_pane("Privacy_Accessibility");
                        }
                        st.launcher.update(|l, _| l.sync_keyword_expander());
                    },
                )),
            true,
            p,
        ));
    }
    let behavior_card = settings_card("clipboard-behavior-card", behavior_rows, p);

    let mut blacklist_rows: Vec<El> = Vec::new();
    if s.prefs.clipboard_blacklist.is_empty() {
        blacklist_rows.push(
            row()
                .key("clip-bl-empty")
                .w_full()
                .min_h(40.0)
                .px(ROW_PAD_X)
                .center_y()
                .child(
                    text("No disabled applications")
                        .font(TextStyle::new(12.5, 400.0))
                        .color(p.text_faint),
                ),
        );
    }
    for (idx, bundle_id) in s.prefs.clipboard_blacklist.iter().enumerate() {
        blacklist_rows.push(render_disabled_app_row(s, idx, bundle_id, p));
    }
    let blacklist_card = settings_card("clipboard-blacklist-card", blacklist_rows, p);
    let add_app_button = small_button("clip-bl-choose", "+ Add Application…", p, |st, tx| {
        #[cfg(target_os = "windows")]
        let _ = st;
        #[cfg(target_os = "windows")]
        {
            if cfg!(test) || rune::is_headless() {
                return;
            }
            let options = rune::FileDialogOptions {
                title: "Choose Disabled Application".to_owned(),
                ..rune::FileDialogOptions::default()
            }
            .filter("Applications", &["exe", "lnk"]);
            tx.open_file(options, |st: &mut SettingsState, result, tx| {
                let Ok(Some(picked)) = result else {
                    return;
                };
                let resolved = if picked
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                {
                    std::fs::read(&picked)
                        .ok()
                        .and_then(|bytes| {
                            launch_search::windows_apps::parse_lnk(&bytes, &|k| {
                                std::env::var(k).ok()
                            })
                        })
                        .and_then(|lnk| lnk.target)
                } else {
                    None
                };
                let target_path = resolved.as_deref().unwrap_or(&picked);
                let bundle_id = if target_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                {
                    let Some(stem) = target_path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                    else {
                        return;
                    };
                    format!("{stem}.exe")
                } else {
                    let Some(name) = target_path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|n| !n.is_empty())
                    else {
                        return;
                    };
                    name
                };
                let mut info = resolve_app_info(&bundle_id);
                if resolved.is_some()
                    || target_path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    info.path = Some(target_path.to_path_buf());
                }
                if add_blacklist_entry(&mut st.prefs, &bundle_id) {
                    st.ui.app_info.borrow_mut().insert(bundle_id, info);
                    update_clipboard_store_config(st, tx);
                }
            });
        }
        #[cfg(target_os = "linux")]
        {
            let _ = st;
            if cfg!(test) || rune::is_headless() {
                return;
            }
            let options = crate::platform_dialogs::app_dialog("Choose Disabled Application");
            tx.open_file(options, |st: &mut SettingsState, result, tx| {
                let Ok(Some(path)) = result else {
                    return;
                };
                let (_, name) = crate::platform_dialogs::picked_app(&path);
                // Copies carry the app's desktop-file ID (`hyprland::focused_app`).
                let Some(id) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
                    return;
                };
                if add_blacklist_entry(&mut st.prefs, &id) {
                    let info = AppInfo {
                        name,
                        path: Some(path),
                    };
                    st.ui.app_info.borrow_mut().insert(id, info);
                    update_clipboard_store_config(st, tx);
                }
            });
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        if let Some((bundle_id, name)) =
            crate::platform_dialogs::pick_application("Choose Disabled Application")
            && add_blacklist_entry(&mut st.prefs, &bundle_id)
        {
            st.ui.app_info.borrow_mut().insert(
                bundle_id.clone(),
                AppInfo {
                    name,
                    path: crate::platform_dialogs::locate_application(&bundle_id),
                },
            );
            update_clipboard_store_config(st, tx);
        }
    });

    let storage_controls = row()
        .gap(8.0)
        .center_y()
        .child(secondary_button(
            "open-clipboard-btn",
            "Open Clipboard",
            false,
            true,
            p,
            |st, _| {
                st.launcher.update(|launcher, tx| {
                    launcher.enter_clipboard_mode(Some(tx));
                });
                open_launcher_at_pref_position(st);
            },
        ))
        .child(secondary_button(
            "reveal-clipboard-folder",
            "Reveal",
            false,
            true,
            p,
            |_, tx| {
                let _ = tx.reveal_path(DataDir::resolve_clipboard());
            },
        ))
        .child(secondary_button(
            "clear-clipboard-btn",
            "Clear Unpinned",
            true,
            true,
            p,
            |st, _| {
                let removed = {
                    let mut store = st.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
                    store.clear_unpinned()
                };
                if removed > 0 {
                    st.clipboard_revision.fetch_add(1, Ordering::AcqRel);
                    st.launcher.update(|launcher, _| {
                        launcher.sync_clipboard_view();
                    });
                }
            },
        ));

    let storage_card = settings_card(
        "clipboard-storage-card",
        vec![setting_row(
            "Local history",
            Some(format!("{clip_total} saved · {clip_pinned} pinned")),
            storage_controls,
            true,
            p,
        )],
        p,
    );

    vec![
        group("Capture & limits", limits_card, p),
        group("Behaviour", behavior_card, p),
        group_with(
            "Disabled applications",
            Some("Nothing copied in these apps is recorded".to_owned()),
            Some(add_app_button),
            blacklist_card,
            p,
        ),
        group("Storage", storage_card, p),
    ]
}

/// One Disabled applications row: app icon (or a lettered tile), display name, bundle id in
/// faint mono, and a Remove button.
fn render_disabled_app_row(s: &SettingsState, idx: usize, bundle_id: &str, p: &Palette) -> El {
    let info =
        s.ui.app_info
            .borrow_mut()
            .entry(bundle_id.to_owned())
            .or_insert_with(|| resolve_app_info(bundle_id))
            .clone();
    let icon = app_icon_el(s, &info, idx, p);
    let target = bundle_id.to_owned();
    row()
        .key(format!("clip-bl-row-{idx}"))
        .w_full()
        .min_h(40.0)
        .px(ROW_PAD_X)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .child(icon)
        .child(
            text(info.name.clone())
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(bundle_id.to_owned())
                .font(TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
                .color(p.text_faint)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(small_button(
            format!("clip-bl-rm-{idx}"),
            "Remove",
            p,
            move |st, tx| {
                if remove_blacklist_entry(&mut st.prefs, &target) {
                    update_clipboard_store_config(st, tx);
                }
            },
        ))
}

/// The Finder icon for a resolved app at 20pt, or a lettered tile when there is no bundle or
/// no icon cache (unit tests).
fn app_icon_el(s: &SettingsState, info: &AppInfo, idx: usize, p: &Palette) -> El {
    const SIZE: f32 = 20.0;
    if let (Some(cache), Some(path)) = (s.ui.icon_cache.as_ref(), info.path.as_ref()) {
        let img =
            s.ui.app_icons
                .borrow_mut()
                .entry(path.clone())
                .or_insert_with(|| {
                    let img = cache.app_icon_scaled(path, SIZE, 2.0);
                    if rune::is_headless() {
                        let _ = img.wait();
                    }
                    img
                })
                .clone();
        if img.size().is_some() && !img.is_not_found() {
            return el()
                .size(SIZE, SIZE)
                .shrink()
                .pixels_fit(img.pixels(), SurfaceFit::Fit);
        }
    }
    let initial = info
        .name
        .chars()
        .next()
        .unwrap_or('•')
        .to_uppercase()
        .to_string();
    let (tile_bg, tile_fg) = p.tile_pair(idx);
    el().size(SIZE, SIZE)
        .shrink()
        .radius(5.0)
        .fill(tile_bg)
        .center()
        .child(
            text(initial)
                .font(TextStyle::new(11.0, 600.0))
                .color(tile_fg),
        )
}

fn render_snippets_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let (snip_total, snip_kw, snip_sc) = {
        let store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        (
            store.items().len(),
            store.keyword_count(),
            store.shortcut_count(),
        )
    };

    let expansion_supported = crate::keyword_expansion_supported();
    // Linux: one switch below, and pasting needs nothing.
    let linux = cfg!(target_os = "linux");
    let needs_both = expansion_supported
        && !linux
        && s.prefs.snippets_expansion_enabled
        && snip_kw > 0
        && !s.input_access_granted
        && !s.post_access_granted;
    let (status_label, status_color) = if !expansion_supported {
        ("Unavailable", p.text_muted)
    } else if needs_both {
        ("Needs Permissions", p.warning)
    } else {
        match s.expansion_status {
            ExpansionStatus::Active => ("Active", p.success),
            ExpansionStatus::Paused => ("Paused", p.text_muted),
            ExpansionStatus::IdleNoKeywords => ("Idle", p.text_muted),
            ExpansionStatus::NeedsInputMonitoring if linux => ("Off", p.text_muted),
            ExpansionStatus::NeedsInputMonitoring => ("Needs Input Monitoring", p.warning),
            ExpansionStatus::NeedsAccessibility => ("Needs Accessibility", p.warning),
        }
    };

    let access_needed = expansion_supported
        && !linux
        && (!s.post_access_granted
            || (snip_kw > 0 && !s.input_access_granted)
            || matches!(
                s.expansion_status,
                ExpansionStatus::NeedsInputMonitoring | ExpansionStatus::NeedsAccessibility
            ));

    let counts_summary = format!(
        "{snip_total} {} · {snip_kw} {} · {snip_sc} {}",
        if snip_total == 1 {
            "snippet"
        } else {
            "snippets"
        },
        if snip_kw == 1 { "keyword" } else { "keywords" },
        if snip_sc == 1 {
            "shortcut"
        } else {
            "shortcuts"
        },
    );
    let status_subtitle = if access_needed {
        let mut missing = Vec::new();
        if (snip_kw > 0 && !s.input_access_granted)
            || s.expansion_status == ExpansionStatus::NeedsInputMonitoring
        {
            missing.push("Input Monitoring");
        }
        if !s.post_access_granted || s.expansion_status == ExpansionStatus::NeedsAccessibility {
            missing.push("Accessibility");
        }
        if missing.is_empty() {
            counts_summary
        } else {
            format!(
                "{counts_summary} · Missing {} (remove & re-add Launch in System Settings after updates)",
                missing.join(" & ")
            )
        }
    } else {
        counts_summary
    };

    let mut status_controls = row()
        .gap(8.0)
        .center_y()
        .child(status_pill(status_label, status_color, p))
        .child(secondary_button(
            "open-snippets-btn",
            "Open Snippets",
            false,
            true,
            p,
            |st, _| {
                st.launcher.update(|launcher, tx| {
                    launcher.enter_snippets_mode(Some(tx));
                });
                open_launcher_at_pref_position(st);
            },
        ));

    if access_needed {
        status_controls = status_controls.child(secondary_button(
            "grant-snippet-access",
            "Grant Access",
            false,
            true,
            p,
            |st, _| {
                let input_ok = if st.input_access_granted {
                    true
                } else {
                    request_input_monitoring_access() || has_input_monitoring_access()
                };
                let post_ok = if st.post_access_granted {
                    true
                } else {
                    request_post_event_access() || has_post_event_access()
                };
                let snip_kw = st
                    .snippet_store
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .keyword_count();
                st.input_access_granted = has_input_monitoring_access() || input_ok;
                st.post_access_granted = has_post_event_access() || post_ok;
                if snip_kw > 0 && !st.input_access_granted {
                    open_privacy_pane("Privacy_ListenEvent");
                } else if !st.post_access_granted {
                    open_privacy_pane("Privacy_Accessibility");
                }
                st.launcher.update(|launcher, _| {
                    launcher.sync_keyword_expander();
                });
            },
        ));
    }

    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut main_rows = vec![
        setting_row(
            "Hotkey",
            Some("Global shortcut to open Snippets".to_owned()),
            render_shortcut_recorder_hug(
                "shortcut-snippets",
                "Snippets hotkey",
                &s.snippets_recorder,
                p,
                |st: &mut SettingsState| &mut st.snippets_recorder,
                |st: &mut SettingsState, next, tx| {
                    handle_app_shortcut_change(st, AppShortcutSlot::Snippets, next, tx)
                },
            ),
            true,
            p,
        ),
        setting_row(
            "Keyword expansion",
            Some(
                if expansion_supported {
                    "Expand typed snippet keywords in any app"
                } else if cfg!(target_os = "windows") {
                    "Not available on Windows yet. Run snippets from the Snippets view instead"
                } else {
                    "On Linux this needs Hyprland: elsewhere apps can't see what you type in \
                         other apps. Run snippets from the Snippets view instead"
                }
                .to_owned(),
            ),
            toggle_switch(
                "toggle-snippet-expansion",
                "Keyword expansion",
                s.prefs.snippets_expansion_enabled,
                expansion_supported,
                p,
                |st, _| {
                    st.prefs.snippets_expansion_enabled = !st.prefs.snippets_expansion_enabled;
                    let enabled = st.prefs.snippets_expansion_enabled;
                    persist_settings_prefs(st);
                    st.launcher.update(move |launcher, _| {
                        launcher.set_snippets_expansion_enabled(enabled);
                    });
                },
            ),
            true,
            p,
        ),
        setting_row(
            "Expansion status",
            Some(status_subtitle),
            status_controls,
            true,
            p,
        ),
    ];
    #[cfg(target_os = "linux")]
    if expansion_supported {
        main_rows.insert(
            2,
            pref_toggle_row(
                "toggle-hyprland-key-watch",
                "Let Hyprland watch for keywords",
                "Hyprland checks each key you press, in any app, against your keywords. Launch \
                 only hears which keyword matched, and nothing you type is saved",
                s.prefs.hyprland_key_watch,
                |prefs| &mut prefs.hyprland_key_watch,
                p,
            ),
        );
    }
    let main_card = settings_card("snippets-main-card", main_rows, p);

    let trigger_idx =
        usize::from(s.prefs.snippets_expand_trigger == SnippetExpandTrigger::AfterDelimiter);
    let behavior_card = settings_card(
        "snippets-behavior-card",
        vec![
            setting_row(
                "Primary action",
                Some(
                    crate::shortcut_ui::key_text(
                        "Swaps ↵ and ⇧↵ when running a snippet from the launcher",
                    )
                    .into_owned(),
                ),
                segmented_control(
                    "seg-snip-primary",
                    &["Copy", "Paste"],
                    usize::from(s.prefs.snippets_primary == ClipboardPrimaryAction::Paste),
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.snippets_primary = if idx == 1 {
                            ClipboardPrimaryAction::Paste
                        } else {
                            ClipboardPrimaryAction::Copy
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Expand when",
                Some("Immediately, or after a space or punctuation".to_owned()),
                segmented_control(
                    "seg-snip-trigger",
                    &["As typed", "After delimiter"],
                    trigger_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.snippets_expand_trigger = if idx == 0 {
                            SnippetExpandTrigger::AsTyped
                        } else {
                            SnippetExpandTrigger::AfterDelimiter
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            pref_toggle_row(
                "toggle-snip-restore-clip",
                "Restore clipboard after expanding",
                if cfg!(target_os = "windows") {
                    "macOS only: on Windows the pasted text stays on the clipboard"
                } else {
                    "Put back what you had copied after pasting"
                },
                s.prefs.snippets_restore_clipboard,
                |prefs| &mut prefs.snippets_restore_clipboard,
                p,
            ),
        ],
        p,
    );

    let import_card = settings_card(
        "snippets-import-card",
        render_raycast_import_rows(
            s,
            p,
            "snip-raycast-choose",
            "Import a Raycast snippets JSON export — or drop files here",
        ),
        p,
    );

    vec![
        group("Expansion & shortcut", main_card, p),
        group("Behaviour", behavior_card, p),
        group("Import", import_card, p),
    ]
}

pub(super) fn compact_input_box(width: f32, p: &Palette, input: El) -> El {
    row()
        .w(width)
        .h(28.0)
        .px(8.0)
        .center_y()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(input)
}

fn render_command_row(s: &SettingsState, cmd: &crate::BuiltinCommandMeta, p: &Palette) -> El {
    let pref = s.prefs.command_pref(cmd.id);
    let fallback_alias = TextEdit::new(pref.alias.as_str());
    let alias_edit =
        s.ui.command_alias_edits
            .get(cmd.id)
            .unwrap_or(&fallback_alias);
    let fallback_rec = ShortcutRecorderModel::from_accel(&pref.hotkey);
    let recorder = s.ui.command_recorders.get(cmd.id).unwrap_or(&fallback_rec);

    let id_edit = cmd.id.to_owned();
    let id_change = cmd.id.to_owned();
    let id_access = cmd.id.to_owned();
    let id_hotkey = cmd.id.to_owned();
    let id_toggle = cmd.id.to_owned();

    let alias_input = text_input(alias_edit, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key(format!("cmd-alias-{}", cmd.id))
        .label(format!("{} alias", cmd.title))
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("alias", p.text_faint)
        .on_edit(edit_access(move |st: &mut SettingsState| {
            let init = st.prefs.command_pref(&id_edit).alias;
            st.ui
                .command_alias_edits
                .entry(id_edit.clone())
                .or_insert_with(|| TextEdit::new(init))
        }))
        .on_input_change(move |st: &mut SettingsState, tx| {
            save_command_alias(st, &id_change, tx);
        });

    let hotkey = render_shortcut_recorder_hug(
        format!("cmd-hotkey-{}", cmd.id),
        format!("{} hotkey", cmd.title),
        recorder,
        p,
        move |st: &mut SettingsState| {
            let init = st.prefs.command_pref(&id_access).hotkey;
            st.ui
                .command_recorders
                .entry(id_access.clone())
                .or_insert_with(|| ShortcutRecorderModel::from_accel(&init))
        },
        move |st: &mut SettingsState, next, tx| {
            handle_command_shortcut_change(st, &id_hotkey, next, tx)
        },
    );

    let mut r = row()
        .key(command_row_key(cmd.id))
        .w_full()
        .min_h(40.0)
        .px(ROW_PAD_X)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .child({
            let (tile_bg, tile_fg) = p.tile_pair(cmd.tile_idx);
            icons::render_tile_glyph(cmd.glyph, 18.0, 5.0, tile_bg, tile_fg)
        })
        .child(
            text(cmd.title)
                .font(TextStyle::new(13.0, 400.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(compact_input_box(ALIAS_FIELD_W, p, alias_input))
        .child(hotkey)
        .child(toggle_switch(
            format!("cmd-enable-{}", cmd.id),
            format!("Enable {}", cmd.title),
            pref.enabled,
            true,
            p,
            move |st, tx| toggle_command_enabled(st, &id_toggle, tx),
        ));
    if label_matches_query(cmd.title) {
        r = r.fill(p.hover);
    }
    if pref.enabled { r } else { r.dim(0.6) }
}

fn render_commands_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let column_label = |label: &'static str| {
        text(label)
            .font(TextStyle::new(11.0, 500.0))
            .color(p.text_faint)
    };
    let table_header = |key: &'static str| {
        row()
            .key(key)
            .w_full()
            .h(28.0)
            .px(ROW_PAD_X)
            .gap(10.0)
            .center_y()
            .child(column_label("Command").grow(1.0).min_w(0.0))
            .child(column_label("Alias").w(ALIAS_FIELD_W))
            .child(column_label("Hotkey").w(RECORDER_MIN_WIDTH))
            .child(column_label("On").w(32.0))
    };

    let mut command_rows = vec![table_header("cmd-list-header")];
    let mut hypr_rows = vec![table_header("cmd-hyprland-list-header")];
    let mut system_rows = vec![table_header("cmd-system-list-header")];
    for cmd in crate::BUILTIN_COMMANDS {
        let target = if cmd.id.starts_with("system:") {
            &mut system_rows
        } else if cmd.id.starts_with("hypr:") {
            &mut hypr_rows
        } else {
            &mut command_rows
        };
        target.push(render_command_row(s, cmd, p));
    }
    let commands_card = settings_card("commands-builtin-card", command_rows, p);
    let system_card = settings_card("commands-system-card", system_rows, p);

    let mut scope_rows: Vec<El> = Vec::new();
    if s.prefs.app_search_paths.is_empty() {
        scope_rows.push(
            row()
                .key("cmd-scope-empty")
                .w_full()
                .min_h(34.0)
                .px(ROW_PAD_X)
                .center_y()
                .child(
                    text("No folders — no applications will be indexed")
                        .font(TextStyle::new(12.5, 400.0))
                        .color(p.text_faint),
                ),
        );
    }
    for (idx, path) in s.prefs.app_search_paths.iter().enumerate() {
        let shown = abbreviate_home(path);
        scope_rows.push(
            row()
                .key(format!("cmd-scope-row-{idx}"))
                .w_full()
                .h(34.0)
                .pl(ROW_PAD_X)
                .pr(8.0)
                .gap(12.0)
                .center_y()
                .hover_group()
                .child(
                    text(shown.clone())
                        .font(TextStyle::new(12.0, 400.0).family(MONO_FAMILY))
                        .color(p.text)
                        .truncate_middle()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text_button(
                    format!("cmd-scope-rm-{idx}"),
                    "Remove",
                    format!("Remove {shown}"),
                    p,
                    move |st, tx| {
                        if idx < st.prefs.app_search_paths.len() {
                            st.prefs.app_search_paths.remove(idx);
                            sync_prefs_and_rescan(st, tx);
                        }
                    },
                )),
        );
    }
    let scope_card = settings_card("commands-scope-card", scope_rows, p);
    let scope_controls = row()
        .gap(6.0)
        .center_y()
        .child(small_button("cmd-scope-rescan", "Rescan", p, |st, _| {
            st.launcher.update(|launcher, _| launcher.rescan_apps());
        }))
        .child(small_button(
            "cmd-scope-add-folder",
            "Add Folder…",
            p,
            |st, tx| {
                #[cfg(target_os = "windows")]
                {
                    let _ = st;
                    if cfg!(test) || rune::is_headless() {
                        return;
                    }
                    let options = rune::FileDialogOptions {
                        title: "Add Application Search Folder".to_owned(),
                        ..rune::FileDialogOptions::default()
                    };
                    tx.open_folder(options, |st: &mut SettingsState, result, tx| {
                        if let Ok(Some(dir)) = result
                            && add_search_path(&mut st.prefs, dir)
                        {
                            sync_prefs_and_rescan(st, tx);
                        }
                    });
                }
                #[cfg(not(target_os = "windows"))]
                if let Some(dir) =
                    crate::platform_dialogs::pick_folder("Add Application Search Folder")
                    && add_search_path(&mut st.prefs, dir)
                {
                    sync_prefs_and_rescan(st, tx);
                }
            },
        ));

    let mut sections = vec![group_with(
        "Built-in commands",
        Some("Exact aliases rank first · hotkeys work globally".to_owned()),
        None,
        commands_card,
        p,
    )];
    if hypr_rows.len() > 1 {
        let hypr_card = settings_card("commands-hyprland-card", hypr_rows, p);
        sections.push(group_with(
            "Hyprland",
            Some("Window switcher, bindings, workspaces, layouts, wallpapers & config".to_owned()),
            None,
            hypr_card,
            p,
        ));
    }
    sections.push(group_with(
        "System commands",
        Some(
            if cfg!(target_os = "linux") {
                "Lock, log out, restart, shut down, sleep & session utilities"
            } else if cfg!(target_os = "windows") {
                "Lock, sign out, restart, shut down, sleep & Windows utilities"
            } else {
                "Log out, restart, shut down, sleep & macOS utilities"
            }
            .to_owned(),
        ),
        None,
        system_card,
        p,
    ));
    sections.push(group_with(
        "Application search scope",
        Some(format!(
            "{} apps · indexed in {:.1} ms",
            s.app_count, s.discovery_ms
        )),
        Some(scope_controls),
        scope_card,
        p,
    ));
    sections
}

fn render_advanced_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let sensitivity_idx = match s.prefs.search_sensitivity {
        SearchSensitivity::Low => 0,
        SearchSensitivity::Medium => 1,
        SearchSensitivity::High => 2,
    };
    let search_card = settings_card(
        "advanced-search-card",
        vec![
            setting_row(
                "Search sensitivity",
                Some("How loosely fuzzy search matches apps and commands".to_owned()),
                segmented_control(
                    "seg-search-sensitivity",
                    &["Low", "Medium", "High"],
                    sensitivity_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.search_sensitivity = match idx {
                            0 => SearchSensitivity::Low,
                            2 => SearchSensitivity::High,
                            _ => SearchSensitivity::Medium,
                        };
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Suggestions on empty search",
                Some("Show frequently used apps and commands before you type".to_owned()),
                toggle_switch(
                    "toggle-suggestions",
                    "Suggestions on empty search",
                    s.prefs.show_suggestions,
                    true,
                    p,
                    |st, tx| {
                        st.prefs.show_suggestions = !st.prefs.show_suggestions;
                        sync_prefs_and_refresh_items(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Answer cards",
                Some("Calculator, unit conversions and natural-language dates".to_owned()),
                toggle_switch(
                    "toggle-answer-cards",
                    "Answer cards",
                    s.prefs.answer_cards,
                    true,
                    p,
                    |st, tx| {
                        st.prefs.answer_cards = !st.prefs.answer_cards;
                        sync_prefs_and_refresh_items(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Currency conversion",
                Some(
                    "Convert currencies in the calculator (100 usd to eur, 2m vnd to usd). \
                     Downloads ECB's daily rates when you convert, at most once per working \
                     day, and ExchangeRate-API's for currencies ECB doesn't publish, at most \
                     once a day; offline it uses the last saved rates."
                        .to_owned(),
                ),
                toggle_switch(
                    "toggle-currency-conversion",
                    "Currency conversion",
                    s.prefs.currency_conversion,
                    s.prefs.answer_cards,
                    p,
                    |st, tx| {
                        st.prefs.currency_conversion = !st.prefs.currency_conversion;
                        sync_prefs_and_refresh_items(st, tx);
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let week_idx = usize::from(s.prefs.week_start == WeekStart::Sunday);
    let time_idx = usize::from(s.prefs.time_format == TimeFormat::H12);
    let locale_card = settings_card(
        "advanced-locale-card",
        vec![
            setting_row(
                "Week starts on",
                Some("First column used in inline calendar previews".to_owned()),
                segmented_control(
                    "seg-week-start",
                    &["Monday", "Sunday"],
                    week_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.week_start = if idx == 1 {
                            WeekStart::Sunday
                        } else {
                            WeekStart::Monday
                        };
                        sync_prefs_and_refresh_items(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Time format",
                Some("Format used by world clock and date answer cards".to_owned()),
                segmented_control(
                    "seg-time-format",
                    &["24-hour", "12-hour"],
                    time_idx,
                    true,
                    p,
                    |st, idx, tx| {
                        st.prefs.time_format = if idx == 1 {
                            TimeFormat::H12
                        } else {
                            TimeFormat::H24
                        };
                        sync_prefs_and_refresh_items(st, tx);
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Decimal separator",
                Some(HINT_COMING_SOON.to_owned()),
                segmented_control("seg-decimal-sep", &[".", ","], 0, false, p, |_, _, _| {}),
                false,
                p,
            ),
        ],
        p,
    );

    let mut data_rows = render_raycast_import_rows(
        s,
        p,
        "adv-raycast-choose",
        "Import Raycast snippet or quicklink JSON exports — or drop files anywhere in Settings",
    );

    data_rows.push(setting_row(
        "Settings backup",
        Some(HINT_COMING_SOON.to_owned()),
        row()
            .gap(8.0)
            .center_y()
            .child(secondary_button(
                "adv-import-btn",
                "Import…",
                false,
                false,
                p,
                |_, _| {},
            ))
            .child(secondary_button(
                "adv-export-btn",
                "Export…",
                false,
                false,
                p,
                |_, _| {},
            ))
            .child(secondary_button(
                "adv-reset-btn",
                "Reset…",
                true,
                false,
                p,
                |_, _| {},
            )),
        false,
        p,
    ));

    let data_card = settings_card("advanced-data-card", data_rows, p);
    let library_card = settings_card("advanced-library-card", library_rows(s, p), p);

    vec![
        group("Storage", library_card, p),
        group("Search & answer cards", search_card, p),
        group("Calendar & calculator", locale_card, p),
        places_section::render_place_nicknames_group(s, p),
        group("Import, export & reset", data_card, p),
    ]
}

/// Settings → Advanced → Storage: where snippets, quicklinks and notes live.
fn library_rows(s: &SettingsState, p: &Palette) -> Vec<El> {
    let place = match &s.prefs.library_dir {
        Some(dir) => format!(
            "{} · notes are Markdown files in its Notes folder",
            dir.display()
        ),
        None => format!("Default · {}", s.data_dir.display()),
    };
    let mut controls = row().gap(8.0).center_y().child(secondary_button(
        "adv-library-choose",
        "Choose…",
        false,
        s.persist_prefs,
        p,
        choose_library_folder,
    ));
    if s.prefs.library_dir.is_some() {
        controls = controls.child(secondary_button(
            "adv-library-default",
            "Use default",
            false,
            true,
            p,
            |st, _| {
                st.ui.library_status = None;
                propose_library(st, None);
            },
        ));
    }
    let mut rows = vec![setting_row(
        "Data folder",
        Some(format!(
            "Where snippets, quicklinks and notes are kept, e.g. a synced folder. {place}"
        )),
        controls,
        true,
        p,
    )];

    if let Some(choice) = &s.ui.library_pending {
        let where_ = crate::library::place_label(choice.target.as_deref());
        let where_ = where_[..1].to_uppercase() + &where_[1..];
        let (msg, keep_label, bring_label) = if choice.contents.is_empty() {
            (
                format!("{where_} is empty. Move your snippets, quicklinks and notes there?"),
                "Start empty",
                "Move my items here",
            )
        } else {
            (
                format!(
                    "{where_} already has {}. Use it as it is, or merge your current items in?",
                    choice.contents.summary()
                ),
                "Use what's there",
                "Merge mine in",
            )
        };
        rows.push(
            col()
                .key("adv-library-confirm")
                .w_full()
                .px(ROW_PAD_X)
                .py(10.0)
                .gap(8.0)
                .child(
                    text(format!("{msg} Nothing is deleted from where they are now."))
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.text)
                        .wrap(),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(secondary_button(
                            "adv-library-bring",
                            bring_label,
                            false,
                            true,
                            p,
                            |st, tx| apply_library_choice(st, true, tx),
                        ))
                        .child(secondary_button(
                            "adv-library-keep",
                            keep_label,
                            false,
                            true,
                            p,
                            |st, tx| apply_library_choice(st, false, tx),
                        ))
                        .child(secondary_button(
                            "adv-library-cancel",
                            "Cancel",
                            false,
                            true,
                            p,
                            |st, _| st.ui.library_pending = None,
                        )),
                ),
        );
    }

    if let Some(status) = &s.ui.library_status {
        rows.push(status_message_row("adv-library-status", status, p));
    }
    rows
}

/// Opens the folder picker (AppKit on macOS, the FileChooser portal on Linux).
fn choose_library_folder(st: &mut SettingsState, tx: &mut Tx) {
    st.ui.library_status = None;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        let options = rune::FileDialogOptions {
            title: "Choose a data folder".to_owned(),
            directory: st.prefs.library_dir.clone(),
            ..rune::FileDialogOptions::default()
        };
        tx.open_folder(
            options,
            |st: &mut SettingsState, result, _tx| match result {
                Ok(Some(dir)) => propose_library_folder(st, &dir),
                Ok(None) => {}
                Err(e) => {
                    st.ui.library_status =
                        Some((format!("Couldn't open the folder picker: {e}"), true))
                }
            },
        );
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = tx;
        if let Some(dir) = crate::platform_dialogs::pick_folder("Choose a data folder") {
            propose_library_folder(st, &dir);
        }
    }
}

fn propose_library_folder(st: &mut SettingsState, picked: &Path) {
    let target = crate::library::normalize_choice(&st.data_dir, picked);
    propose_library(st, target);
}

/// Asks what to do with the items before switching to `target` (no-op when it's the current place).
fn propose_library(st: &mut SettingsState, target: Option<PathBuf>) {
    if target == st.prefs.library_dir {
        st.ui.library_pending = None;
        return;
    }
    let contents = crate::library::contents(&st.data_dir, target.as_deref());
    st.ui.library_pending = Some(LibraryChoice { target, contents });
}

/// Switches to the pending data folder, first copying the current items there when `bring`.
fn apply_library_choice(st: &mut SettingsState, bring: bool, tx: &mut Tx) {
    let Some(choice) = st.ui.library_pending.take() else {
        return;
    };
    let data_dir = st.data_dir.clone();
    if bring {
        let result = {
            let snippets = st.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let quicklinks = st.quicklinks.lock();
            let mut notes = st.notes.as_ref().map(|n| n.lock());
            let mut fallback = launch_notes::NoteStore::in_memory(Vec::new());
            let notes = notes.as_deref_mut().unwrap_or(&mut fallback);
            crate::library::bring_items(
                &data_dir,
                choice.target.as_deref(),
                &snippets,
                &quicklinks,
                notes,
            )
        };
        if let Err(e) = result {
            st.ui.library_status = Some((e, true));
            return;
        }
    }
    st.prefs.library_dir = choice.target.clone();
    if let Some(notes) = &st.notes {
        let mut store = notes.lock();
        let _ = store.flush();
        *store = crate::library::open_notes(&data_dir, &st.prefs);
    }
    *st.snippet_store.lock().unwrap_or_else(|e| e.into_inner()) =
        crate::library::open_snippets(&data_dir, &st.prefs);
    *st.quicklinks.lock() = crate::library::open_quicklinks(&data_dir, &st.prefs);
    st.quicklinks.bump();
    if let Some(notes) = &st.notes {
        notes.reload();
    }
    sync_prefs_and_refresh_items(st, tx);
    st.launcher.update(|l, _| {
        l.sync_snippets_from_settings();
        l.sync_keyword_expander();
        l.recompute_notes_filter();
    });
    sync_quicklinks_to_launcher(st);
    let now = crate::library::contents(&data_dir, choice.target.as_deref());
    let place = crate::library::place_label(choice.target.as_deref());
    st.ui.library_status = Some((format!("Using {place} · {}", now.summary()), false));
}

fn render_raycast_import_rows(
    s: &SettingsState,
    p: &Palette,
    choose_key: &str,
    hint: &str,
) -> Vec<El> {
    let mut rows = vec![setting_row(
        "Import from Raycast",
        Some(hint.to_owned()),
        secondary_button(choose_key, "Choose files…", false, true, p, |st, tx| {
            #[cfg(target_os = "windows")]
            {
                let _ = st;
                if cfg!(test) || rune::is_headless() {
                    return;
                }
                let options = rune::FileDialogOptions {
                    title: "Import from Raycast".to_owned(),
                    ..rune::FileDialogOptions::default()
                }
                .filter("JSON", &["json"]);
                tx.open_files(options, |st: &mut SettingsState, result, tx| {
                    if let Ok(Some(paths)) = result
                        && !paths.is_empty()
                    {
                        start_raycast_import_from_paths(st, paths, tx);
                    }
                });
            }
            #[cfg(not(target_os = "windows"))]
            {
                let paths = crate::platform_dialogs::pick_files("Import from Raycast");
                if paths.is_empty() {
                    return;
                }
                start_raycast_import_from_paths(st, paths, tx);
            }
        }),
        true,
        p,
    )];

    if let Some(status) = &s.ui.raycast_import_status {
        rows.push(status_message_row("adv-raycast-status", status, p));
    }

    rows
}

#[cfg(test)]
fn start_raycast_import_from_path(st: &mut SettingsState, src_path: PathBuf, tx: &mut Tx) {
    start_raycast_import_from_paths(st, vec![src_path], tx);
}

fn apply_raycast_bytes_to_state(
    st: &mut SettingsState,
    bytes: &[u8],
) -> Result<crate::raycast_import::RaycastApplyReport, String> {
    let val =
        launch_core::raycast_import::parse_raycast_json(bytes).map_err(|err| err.to_string())?;
    let bundle = launch_core::raycast_import::parse_raycast_value(&val);
    let mut next_prefs = st.prefs.clone();
    let report = {
        let mut snip_store = st.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        let mut ql_store = st.quicklinks.lock();
        let mut notes_guard = st.notes.as_ref().map(|link| link.lock());
        crate::raycast_import::apply_raycast_bundle(
            &bundle,
            &mut next_prefs,
            &mut snip_store,
            &mut ql_store,
            notes_guard.as_deref_mut(),
            launch_snippets::now_unix_secs(),
        )
    };
    st.prefs = next_prefs;
    Ok(report)
}

fn finalize_raycast_apply(
    st: &mut SettingsState,
    old_launcher: &str,
    old_clipboard: &str,
    old_snippets: &str,
    old_notes: Option<&str>,
    old_commands: &std::collections::BTreeMap<String, launch_core::CommandPref>,
    tx: &mut Tx,
) {
    if st.prefs.launcher_shortcut != old_launcher {
        st.launcher_recorder = ShortcutRecorderModel::from_accel(&st.prefs.launcher_shortcut);
    }
    if st.prefs.clipboard_shortcut != old_clipboard {
        st.clipboard_recorder = ShortcutRecorderModel::from_accel(&st.prefs.clipboard_shortcut);
    }
    if st.prefs.snippets_shortcut != old_snippets {
        st.snippets_recorder = ShortcutRecorderModel::from_accel(&st.prefs.snippets_shortcut);
    }
    if let Some(notes) = &st.notes {
        let settings = notes.settings();
        if old_notes != Some(settings.shortcut.as_str()) {
            st.notes_recorder = ShortcutRecorderModel::from_accel(&settings.shortcut);
        }
        notes.apply_settings(settings);
    }
    for (cmd_id, pref) in &st.prefs.commands {
        let prev = old_commands.get(cmd_id);
        let prev_hk = prev.map_or("", |p| p.hotkey.as_str());
        let prev_en = prev.is_none_or(|p| p.enabled);
        if prev_hk != pref.hotkey || prev_en != pref.enabled {
            st.ui.command_recorders.remove(cmd_id);
        }
    }
    st.ui.command_alias_edits.clear();

    rebind_imported_shortcuts(
        st,
        old_launcher,
        old_clipboard,
        old_snippets,
        old_notes,
        old_commands,
    );

    sync_prefs_and_refresh_items(st, tx);
    st.launcher.update(|l, _| {
        l.sync_snippets_from_settings();
        l.recompute_notes_filter();
    });
    sync_quicklinks_to_launcher(st);
}

fn start_raycast_import_from_paths(st: &mut SettingsState, paths: Vec<PathBuf>, tx: &mut Tx) {
    if paths.is_empty() {
        return;
    }

    let old_launcher = st.prefs.launcher_shortcut.clone();
    let old_clipboard = st.prefs.clipboard_shortcut.clone();
    let old_snippets = st.prefs.snippets_shortcut.clone();
    let old_notes = st.notes.as_ref().map(|n| n.settings().shortcut);
    let old_commands = st.prefs.commands.clone();

    let mut total = crate::raycast_import::RaycastApplyReport::default();
    let mut applied_any = false;
    let mut errors: Vec<String> = Vec::new();

    for src_path in paths {
        let fname = src_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_owned();
        let bytes = match std::fs::read(&src_path) {
            Ok(b) => b,
            Err(err) => {
                errors.push(format!("{fname}: {err}"));
                continue;
            }
        };
        match apply_raycast_bytes_to_state(st, &bytes) {
            Ok(report) => {
                total.merge_from(&report);
                applied_any = true;
            }
            Err(err) => errors.push(format!("{fname}: {err}")),
        }
    }

    if applied_any {
        finalize_raycast_apply(
            st,
            &old_launcher,
            &old_clipboard,
            &old_snippets,
            old_notes.as_deref(),
            &old_commands,
            tx,
        );
    }

    if applied_any && errors.is_empty() {
        st.ui.raycast_import_status = Some((total.summary(), false));
    } else if applied_any {
        st.ui.raycast_import_status = Some((
            format!(
                "{} (some files failed: {})",
                total.summary(),
                errors.join("; ")
            ),
            false,
        ));
    } else if !errors.is_empty() {
        st.ui.raycast_import_status = Some((errors.join("; "), true));
    }
}

fn rebind_imported_shortcuts(
    st: &mut SettingsState,
    old_launcher: &str,
    old_clipboard: &str,
    old_snippets: &str,
    old_notes: Option<&str>,
    old_commands: &std::collections::BTreeMap<String, launch_core::CommandPref>,
) {
    let parse_opt = |raw: &str| {
        let t = raw.trim();
        if t.is_empty() {
            None
        } else {
            t.parse::<Shortcut>().ok()
        }
    };
    let mut slot_errors: Vec<(AppShortcutSlot, String)> = Vec::new();
    let mut command_errors: Vec<(String, String, String)> = Vec::new();
    {
        let mut reg = st
            .shortcut_registry
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for (slot, old, new) in [
            (
                AppShortcutSlot::Launcher,
                old_launcher,
                st.prefs.launcher_shortcut.as_str(),
            ),
            (
                AppShortcutSlot::Clipboard,
                old_clipboard,
                st.prefs.clipboard_shortcut.as_str(),
            ),
            (
                AppShortcutSlot::Snippets,
                old_snippets,
                st.prefs.snippets_shortcut.as_str(),
            ),
        ] {
            if old != new {
                let sc = parse_opt(new);
                if let Err(err) = reg.rebind_app_slot(&st.launcher, slot, sc.as_ref()) {
                    slot_errors.push((slot, err));
                }
            }
        }
        for (cmd_id, pref) in &st.prefs.commands {
            let prev = old_commands.get(cmd_id);
            let prev_hk = prev.map_or("", |p| p.hotkey.as_str());
            let prev_en = prev.is_none_or(|p| p.enabled);
            if prev_hk != pref.hotkey || prev_en != pref.enabled {
                if pref.enabled {
                    let sc = parse_opt(&pref.hotkey);
                    if let Err(err) = reg.rebind_command(&st.launcher, cmd_id, sc.as_ref()) {
                        command_errors.push((cmd_id.clone(), pref.hotkey.clone(), err));
                    }
                } else {
                    reg.unregister_command(&st.launcher, cmd_id);
                }
            }
        }
    }
    for (slot, err) in slot_errors {
        let rec = match slot {
            AppShortcutSlot::Launcher => &mut st.launcher_recorder,
            AppShortcutSlot::Clipboard => &mut st.clipboard_recorder,
            AppShortcutSlot::Snippets => &mut st.snippets_recorder,
            AppShortcutSlot::Caffeinate => &mut st.caffeinate_recorder,
        };
        rec.error = Some(err);
        rec.unregistered = true;
    }
    for (cmd_id, hotkey, err) in command_errors {
        let rec = st
            .ui
            .command_recorders
            .entry(cmd_id)
            .or_insert_with(|| ShortcutRecorderModel::from_accel(&hotkey));
        rec.error = Some(err);
        rec.unregistered = true;
    }
    if let Some(notes) = &st.notes {
        let new_notes = notes.settings().shortcut;
        if old_notes != Some(new_notes.as_str()) {
            let sc = parse_opt(&new_notes);
            if let Err(err) = notes.rebind_shortcut(sc.as_ref()) {
                st.notes_recorder.error = Some(err);
                st.notes_recorder.unregistered = true;
            }
        }
    }
}

fn render_about_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let app_card = row()
        .key("about-app-card")
        .w_full()
        .padding(ROW_PAD_X)
        .gap(14.0)
        .center_y()
        .radius(GROUP_RADIUS)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(
            el().w(42.0)
                .h(42.0)
                .radius(10.0)
                .fill(p.accent)
                .center()
                .child(icons::render_glyph(Glyph::Terminal, 24.0, p.accent_text)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text("Launch")
                                .font(TextStyle::new(16.0, 600.0))
                                .color(p.text),
                        )
                        .child(
                            el().px(6.0).py(2.0).radius(5.0).fill(p.badge_bg).child(
                                text(concat!("v", env!("CARGO_PKG_VERSION")))
                                    .font(TextStyle::new(11.0, 500.0).family(MONO_FAMILY))
                                    .color(p.text_muted),
                            ),
                        ),
                )
                .child(
                    text(if cfg!(target_os = "macos") {
                        "A local-first launcher for macOS, written in Rust"
                    } else {
                        "A local-first launcher for Linux, written in Rust"
                    })
                    .font(TextStyle::new(12.5, 400.0))
                    .color(p.text_muted),
                ),
        )
        .child(secondary_button(
            "quit-app",
            "Quit Launch",
            true,
            true,
            p,
            |_, tx| tx.quit(),
        ));

    let updates_card = settings_card(
        "about-updates-card",
        vec![pref_toggle_row(
            "toggle-update-checks",
            "Check for updates",
            if cfg!(target_os = "linux") {
                "Asks GitHub once a day whether a newer Launch is out and suggests it in the \
                 launcher. Nothing is installed until you pick it."
            } else {
                "Asks GitHub once a day whether a newer Launch is out and suggests it in the \
                 launcher, with a link to download it."
            },
            s.prefs.update_checks,
            |prefs| &mut prefs.update_checks,
            p,
        )],
        p,
    );

    let privacy_rows = [
        (
            "No network requests",
            if cfg!(target_os = "macos") {
                "Nothing leaves this Mac"
            } else {
                "Nothing leaves this computer"
            },
        ),
        ("No telemetry", "No analytics or crash reporting"),
        ("No cloud sync", "History, snippets and notes stay local"),
        ("One native process", "No helper apps or child processes"),
    ]
    .into_iter()
    .map(|(label, hint)| {
        row()
            .key(row_key(label))
            .w_full()
            .min_h(36.0)
            .px(ROW_PAD_X)
            .py(6.0)
            .gap(10.0)
            .center_y()
            .fill(if label_matches_query(label) {
                p.hover
            } else {
                Color::TRANSPARENT
            })
            .child(icons::render_glyph(Glyph::Check, 15.0, p.success))
            .child(text(label).font(TextStyle::new(13.0, 400.0)).color(p.text))
            .child(spacer())
            .child(
                text(hint)
                    .font(TextStyle::new(11.5, 400.0))
                    .color(p.text_faint)
                    .truncate()
                    .min_w(0.0),
            )
    })
    .collect();
    let privacy_card = settings_card("about-privacy-card", privacy_rows, p);

    let ghostty_caption = "From Ghostty's theme set (iTerm2-Color-Schemes)";
    let made_for_launch = "Made for Launch";
    let licence_badge = |licence: Option<&'static str>| match licence {
        Some(licence) => el().px(6.0).py(2.0).radius(5.0).fill(p.badge_bg).child(
            text(licence)
                .font(TextStyle::new(11.0, 500.0).family(MONO_FAMILY))
                .color(p.text_muted),
        ),
        None => el(),
    };
    let credits_card = settings_card(
        "about-credits-card",
        [
            ("Tokyo Night", ghostty_caption, Some("MIT")),
            ("Adventure", ghostty_caption, Some("MIT")),
            ("Graphite", made_for_launch, None),
            ("Light", made_for_launch, None),
            ("Night City", made_for_launch, None),
        ]
        .into_iter()
        .map(|(name, caption, licence)| {
            setting_row(
                name,
                Some(caption.to_owned()),
                licence_badge(licence),
                true,
                p,
            )
        })
        .collect(),
        p,
    );

    vec![
        app_card,
        group("Updates", updates_card, p),
        group("Privacy", privacy_card, p),
        group("Theme credits & licences", credits_card, p),
    ]
}

fn render_open_dropdown(
    s: &SettingsState,
    available_themes: &[ThemeEntry],
    p: &Palette,
) -> Option<El> {
    match (s.ui.section, s.ui.open_dropdown) {
        (SettingsSection::Themes, Some(SettingsDropdown::ThemeDark))
            if s.prefs.match_system_appearance =>
        {
            let ids: Vec<String> = available_themes.iter().map(|e| e.id.clone()).collect();
            let options = available_themes
                .iter()
                .map(|e| {
                    (
                        e.label.clone(),
                        s.prefs.theme_dark.as_str().eq_ignore_ascii_case(&e.id),
                    )
                })
                .collect();
            Some(dropdown_popover(
                "menu-theme-dark",
                "dropdown-theme-dark",
                "Dark appearance theme",
                options,
                p,
                move |st, idx, tx| {
                    if let Some(id) = ids.get(idx) {
                        st.prefs.theme_dark = ThemeRef::new(id.clone());
                        st.prefs.theme_source = ThemeSource::Launch;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Themes, Some(SettingsDropdown::ThemeLight))
            if s.prefs.match_system_appearance =>
        {
            let ids: Vec<String> = available_themes.iter().map(|e| e.id.clone()).collect();
            let options = available_themes
                .iter()
                .map(|e| {
                    (
                        e.label.clone(),
                        s.prefs.theme_light.as_str().eq_ignore_ascii_case(&e.id),
                    )
                })
                .collect();
            Some(dropdown_popover(
                "menu-theme-light",
                "dropdown-theme-light",
                "Light appearance theme",
                options,
                p,
                move |st, idx, tx| {
                    if let Some(id) = ids.get(idx) {
                        st.prefs.theme_light = ThemeRef::new(id.clone());
                        st.prefs.theme_source = ThemeSource::Launch;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Clipboard, Some(SettingsDropdown::Retention)) => {
            let options = RETENTION_OPTIONS
                .iter()
                .map(|&(days, label)| (label.to_owned(), s.prefs.clipboard_retention_days == days))
                .collect();
            Some(dropdown_popover(
                "menu-clip-retention",
                "dropdown-clip-retention",
                "Keep history for",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(days, _)) = RETENTION_OPTIONS.get(idx) {
                        st.prefs.clipboard_retention_days = days;
                        update_clipboard_store_config(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Clipboard, Some(SettingsDropdown::MaxItems)) => {
            let options = MAX_ITEMS_OPTIONS
                .iter()
                .map(|&(count, label)| (label.to_owned(), s.prefs.clipboard_max_items == count))
                .collect();
            Some(dropdown_popover(
                "menu-clip-max-items",
                "dropdown-clip-max-items",
                "Maximum items",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(count, _)) = MAX_ITEMS_OPTIONS.get(idx) {
                        st.prefs.clipboard_max_items = count;
                        update_clipboard_store_config(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::General, Some(SettingsDropdown::PopToRoot)) => {
            let options = POP_TO_ROOT_OPTIONS
                .iter()
                .map(|&(secs, label)| (label.to_owned(), s.prefs.pop_to_root_secs == secs))
                .collect();
            Some(dropdown_popover(
                "menu-pop-to-root",
                "dropdown-pop-to-root",
                "Pop to root search after",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&(secs, _)) = POP_TO_ROOT_OPTIONS.get(idx) {
                        st.prefs.pop_to_root_secs = secs;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Quicklinks, Some(SettingsDropdown::DefaultSearchEngine)) => {
            let current = s.quicklinks.lock().settings().default_engine;
            let options = launch_quicklinks::SearchEngine::ALL
                .iter()
                .map(|&engine| (engine.label().to_owned(), engine == current))
                .collect();
            Some(dropdown_popover(
                "menu-default-engine",
                "dropdown-default-engine",
                "Default search engine",
                options,
                p,
                |st, idx, _| {
                    if let Some(&engine) = launch_quicklinks::SearchEngine::ALL.get(idx) {
                        {
                            let mut store = st.quicklinks.lock();
                            let mut settings = store.settings().clone();
                            settings.default_engine = engine;
                            store.set_settings(settings);
                        }
                        sync_quicklinks_to_launcher(st);
                    }
                },
            ))
        }
        (SettingsSection::Caffeinate, Some(SettingsDropdown::CaffeinateDuration)) => {
            let options = launch_core::CaffeinateDuration::ALL
                .iter()
                .map(|&dur| {
                    (
                        dur.label().to_owned(),
                        s.prefs.caffeinate_default_duration == dur,
                    )
                })
                .collect();
            Some(dropdown_popover(
                "menu-caff-duration",
                "dropdown-caff-duration",
                "Default duration",
                options,
                p,
                |st, idx, tx| {
                    if let Some(&dur) = launch_core::CaffeinateDuration::ALL.get(idx) {
                        st.prefs.caffeinate_default_duration = dur;
                        sync_prefs_and_launcher(st, tx);
                    }
                },
            ))
        }
        (SettingsSection::Ai, _) => ai_section::render_ai_dropdown(s, p),
        _ => None,
    }
}

pub fn settings_view(s: &SettingsState, cx: &mut Cx<SettingsState>) -> El {
    let system_dark = cx.system_dark();
    let p = s
        .theme_cache
        .borrow_mut()
        .palette(&s.prefs, &s.data_dir, system_dark);

    let available_themes = if s.ui.section == SettingsSection::Themes {
        list_available_themes(&s.data_dir)
    } else {
        Vec::new()
    };

    let header_control = match s.ui.section {
        SettingsSection::Clipboard => Some(toggle_switch(
            "toggle-clipboard-capture",
            "Enable clipboard history",
            s.prefs.clipboard_enabled,
            true,
            &p,
            |st, _| {
                st.prefs.clipboard_enabled = !st.prefs.clipboard_enabled;
                let enabled = st.prefs.clipboard_enabled;
                persist_settings_prefs(st);
                st.launcher.update(move |launcher, _| {
                    launcher.set_clipboard_enabled(enabled);
                });
            },
        )),
        _ => None,
    };

    ROW_QUERY.with(|q| {
        *q.borrow_mut() = s.ui.sidebar_query.text.trim().to_ascii_lowercase();
    });
    let section_blocks = match s.ui.section {
        SettingsSection::General => render_general_section(s, &p),
        SettingsSection::Themes => render_themes_section(s, &available_themes, system_dark, &p),
        SettingsSection::Clipboard => render_clipboard_section(s, &p),
        SettingsSection::Snippets => render_snippets_section(s, &p),
        SettingsSection::Quicklinks => render_quicklinks_section(s, &p),
        SettingsSection::Notes => render_notes_section(s, &p),
        SettingsSection::Ai => ai_section::render_ai_section(s, &p),
        SettingsSection::Notch => notch_section::render_notch_section(s, &p),
        SettingsSection::Caffeinate => render_caffeinate_section(s, &p),
        SettingsSection::SleepSchedule => sleep_section::render_sleep_section(s, &p),
        SettingsSection::Commands => render_commands_section(s, &p),
        SettingsSection::Permissions => permissions_section::render_permissions_section(s, &p),
        SettingsSection::Advanced => render_advanced_section(s, &p),
        SettingsSection::About => render_about_section(s, &p),
    };

    let mut content = col()
        .key("settings-content")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .px(28.0)
        .py(24.0)
        .gap(18.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(render_header(s.ui.section, header_control, &p));

    for block in section_blocks {
        content = content.child(block);
    }

    let mut root = row()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(p.bg)
        .child(render_sidebar(s, &p))
        .child(el().w(1.0).h_full().fill(p.separator))
        .child(content)
        .accepts_extensions(&["json"])
        .on_drop_hover(|st: &mut SettingsState, over, _| {
            st.ui.raycast_drop_hover = over;
        })
        .on_drop_files(|st: &mut SettingsState, paths: &[PathBuf], tx: &mut Tx| {
            st.ui.raycast_drop_hover = false;
            start_raycast_import_from_paths(st, paths.to_vec(), tx);
            if !matches!(
                st.ui.section,
                SettingsSection::Advanced | SettingsSection::Snippets | SettingsSection::Quicklinks
            ) {
                st.ui.section = SettingsSection::Advanced;
            }
        });
    if s.ui.raycast_drop_hover {
        root = root.outline(2.0, -2.0, p.accent);
    }

    if let Some(popover) = render_open_dropdown(s, &available_themes, &p) {
        root = root.child(popover);
    }

    root
}

// ----- Quicklinks ---------------------------------------------------------------------------

fn save_settings_quicklink(st: &mut SettingsState) {
    let Some(ed) = st.ql_ui.editing.as_ref() else {
        return;
    };
    let draft = ed.draft();
    let editing_id = ed.editing_id.clone();
    let now = launch_quicklinks::now_unix_secs();
    let result = {
        let mut store = st.quicklinks.lock();
        match editing_id.as_deref() {
            Some(id) => store.update(id, draft, now),
            None => store.create(draft, now),
        }
    };
    match result {
        Ok(_) => {
            st.ql_ui.editing = None;
            sync_quicklinks_to_launcher(st);
        }
        Err(err) => {
            if let Some(ed) = st.ql_ui.editing.as_mut() {
                ed.error = Some(err);
            }
        }
    }
}

fn render_quicklink_editor_card(ed: &SettingsQuicklinkEditor, p: &Palette) -> El {
    let title = if ed.editing_id.is_some() {
        "Edit Quicklink"
    } else {
        "New Quicklink"
    };
    let field_label = |label: &'static str| {
        text(label)
            .font(TextStyle::new(11.5, 500.0))
            .color(p.text_muted)
    };
    let input_box = |input: El| {
        row()
            .w_full()
            .h(28.0)
            .px(8.0)
            .center_y()
            .radius(6.0)
            .fill(p.bg)
            .border(1.0, p.border)
            .child(input)
    };

    let name_input = text_input(&ed.name, TextStyle::new(12.5, 400.0))
        .key("ql-settings-edit-name")
        .label("Quicklink name")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("Search GitHub", p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            match st.ql_ui.editing.as_mut() {
                Some(ed) => &mut ed.name,
                None => &mut st.ui.sidebar_query,
            }
        }))
        .on_input_change(|st: &mut SettingsState, _| {
            if let Some(ed) = st.ql_ui.editing.as_mut() {
                ed.error = None;
            }
        })
        .on_submit(|st: &mut SettingsState, _| save_settings_quicklink(st));

    let alias_input = text_input(&ed.alias, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key("ql-settings-edit-alias")
        .label("Quicklink alias")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("gh", p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            match st.ql_ui.editing.as_mut() {
                Some(ed) => &mut ed.alias,
                None => &mut st.ui.sidebar_query,
            }
        }))
        .on_input_change(|st: &mut SettingsState, _| {
            if let Some(ed) = st.ql_ui.editing.as_mut() {
                ed.error = None;
            }
        })
        .on_submit(|st: &mut SettingsState, _| save_settings_quicklink(st));

    let name_alias_row = row()
        .w_full()
        .gap(10.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(field_label("Name"))
                .child(input_box(name_input)),
        )
        .child(
            col()
                .w(140.0)
                .gap(4.0)
                .child(field_label("Alias (optional)"))
                .child(compact_input_box(140.0, p, alias_input)),
        );

    let url_input = text_input(&ed.url, TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
        .key("ql-settings-edit-url")
        .label("Quicklink URL")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder(
            "https://github.com/search?q={argument name=\"query\"}",
            p.text_faint,
        )
        .on_edit(edit_access(|st: &mut SettingsState| {
            match st.ql_ui.editing.as_mut() {
                Some(ed) => &mut ed.url,
                None => &mut st.ui.sidebar_query,
            }
        }))
        .on_input_change(|st: &mut SettingsState, _| {
            if let Some(ed) = st.ql_ui.editing.as_mut() {
                ed.error = None;
            }
        })
        .on_submit(|st: &mut SettingsState, _| save_settings_quicklink(st));

    let url_block = col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(field_label("URL"))
                .child(spacer())
                .child(
                    text("{argument name=\"query\"} · {clipboard} · {date}")
                        .font(TextStyle::new(11.0, 400.0).family(MONO_FAMILY))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                ),
        )
        .child(input_box(url_input));

    let app_label = ed
        .open_with
        .as_ref()
        .map_or_else(|| "Default browser".to_owned(), |(_, name)| name.clone());
    let mut app_controls = row().w_full().gap(6.0).center_y().child(
        row()
            .key("ql-settings-edit-app")
            .role("button")
            .label(format!("Open with: {app_label}"))
            .focusable(true)
            .grow(1.0)
            .min_w(0.0)
            .h(28.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(6.0)
            .fill(p.bg)
            .border(1.0, p.border)
            .hover(p.hover)
            .on_press_tx(|st: &mut SettingsState, tx| {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                {
                    let _ = st;
                    if cfg!(test) || rune::is_headless() {
                        return;
                    }
                    let options = crate::platform_dialogs::app_dialog("Open Quicklink With");
                    tx.open_file(options, |st: &mut SettingsState, result, _| {
                        if let Ok(Some(path)) = result
                            && let Some(ed) = st.ql_ui.editing.as_mut()
                        {
                            ed.open_with = Some(crate::platform_dialogs::picked_app(&path));
                        }
                    });
                }
                #[cfg(not(any(target_os = "linux", target_os = "windows")))]
                {
                    let _ = tx;
                    if let Some((bundle_id, name)) =
                        crate::platform_dialogs::pick_application("Open Quicklink With")
                        && let Some(ed) = st.ql_ui.editing.as_mut()
                    {
                        ed.open_with = Some((bundle_id, name));
                    }
                }
            })
            .child(
                text(app_label)
                    .font(TextStyle::new(12.5, 400.0))
                    .color(if ed.open_with.is_some() {
                        p.text
                    } else {
                        p.text_muted
                    })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                text("Choose…")
                    .font(TextStyle::new(11.5, 500.0))
                    .color(p.text_faint),
            ),
    );
    if ed.open_with.is_some() {
        app_controls = app_controls.child(small_button(
            "ql-settings-edit-app-clear",
            "Clear",
            p,
            |st, _| {
                if let Some(ed) = st.ql_ui.editing.as_mut() {
                    ed.open_with = None;
                }
            },
        ));
    }

    let name_for_tile = if ed.name.text.trim().is_empty() {
        "Q".to_owned()
    } else {
        ed.name.text.clone()
    };
    let mut icons_row = row().gap(4.0).center_y();
    for icon in launch_quicklinks::QuicklinkIcon::ALL {
        let selected = icon == ed.icon;
        icons_row = icons_row.child(
            el().key(format!(
                "ql-settings-edit-icon-{}",
                icon.label().to_ascii_lowercase()
            ))
            .role("radio")
            .label(format!("Icon: {}", icon.label()))
            .checked(selected)
            .focusable(true)
            .padding(2.0)
            .radius(7.0)
            .border(
                1.5,
                if selected {
                    p.accent
                } else {
                    Color::TRANSPARENT
                },
            )
            .hover(p.hover)
            .on_press(move |st: &mut SettingsState| {
                if let Some(ed) = st.ql_ui.editing.as_mut() {
                    ed.icon = icon;
                }
            })
            .child(crate::quicklinks_view::render_quicklink_tile(
                icon,
                &name_for_tile,
                22.0,
                5.0,
                p,
            )),
        );
    }

    let app_icon_row = row()
        .w_full()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(field_label("Open with"))
                .child(app_controls),
        )
        .child(col().gap(4.0).child(field_label("Icon")).child(icons_row));

    let mut card = col()
        .key("ql-settings-editor-card")
        .w_full()
        .padding(ROW_PAD_X)
        .gap(10.0)
        .radius(GROUP_RADIUS)
        .fill(p.surface)
        .border(1.0, p.border)
        .child(text(title).font(TextStyle::new(13.0, 600.0)).color(p.text))
        .child(name_alias_row)
        .child(url_block)
        .child(app_icon_row);

    if let Some(err) = &ed.error {
        card = card.child(
            row()
                .key("ql-settings-edit-error")
                .w_full()
                .px(10.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .radius(6.0)
                .fill(p.bg)
                .border(1.0, p.danger)
                .child(el().w(6.0).h(6.0).radius(3.0).fill(p.danger))
                .child(
                    text(err.clone())
                        .font(TextStyle::new(12.0, 400.0))
                        .color(p.danger)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }

    let save_btn = row()
        .key("ql-settings-edit-save")
        .role("button")
        .label("Save Quicklink")
        .focusable(true)
        .h(28.0)
        .px(14.0)
        .center()
        .radius(6.0)
        .fill(p.accent)
        .on_press(|st: &mut SettingsState| save_settings_quicklink(st))
        .child(
            text(if ed.editing_id.is_some() {
                "Save Changes"
            } else {
                "Save"
            })
            .font(TextStyle::new(12.5, 600.0))
            .color(p.accent_text),
        );

    card.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(spacer())
            .child(secondary_button(
                "ql-settings-edit-cancel",
                "Cancel",
                false,
                true,
                p,
                |st, _| {
                    st.ql_ui.editing = None;
                },
            ))
            .child(save_btn),
    )
}

fn render_quicklinks_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let (settings, items, path) = {
        let store = s.quicklinks.lock();
        (
            store.settings().clone(),
            store.items().to_vec(),
            store.store_path(),
        )
    };
    let total = items.len();

    let mut web_rows = vec![setting_row(
        "Default search engine",
        Some("Used for plain-query web search fallback".to_owned()),
        dropdown_trigger(
            "dropdown-default-engine",
            "Default search engine",
            settings.default_engine.label().to_owned(),
            s.ui.open_dropdown == Some(SettingsDropdown::DefaultSearchEngine),
            Some(SettingsDropdown::DefaultSearchEngine),
            true,
            p,
        ),
        true,
        p,
    )];

    if settings.default_engine == launch_quicklinks::SearchEngine::Custom {
        let fallback_custom_url = TextEdit::new(&settings.custom_engine_url);
        let custom_url_edit = if s.ql_ui.custom_url_loaded {
            &s.ql_ui.custom_url
        } else {
            &fallback_custom_url
        };
        let custom_url_input = text_input(
            custom_url_edit,
            TextStyle::new(11.5, 400.0).family(MONO_FAMILY),
        )
        .key("input-custom-engine-url")
        .label("Custom search URL")
        .single_line()
        .w_full()
        .color(p.text)
        .placeholder("https://search.example/?q={query}", p.text_faint)
        .on_edit(edit_access(|st: &mut SettingsState| {
            if !st.ql_ui.custom_url_loaded {
                let init = st.quicklinks.lock().settings().custom_engine_url.clone();
                st.ql_ui.custom_url = TextEdit::new(init);
                st.ql_ui.custom_url_loaded = true;
            }
            &mut st.ql_ui.custom_url
        }))
        .on_input_change(|st: &mut SettingsState, _| {
            let next_url = st.ql_ui.custom_url.text.trim().to_owned();
            {
                let mut store = st.quicklinks.lock();
                let mut next = store.settings().clone();
                next.custom_engine_url = next_url;
                store.set_settings(next);
            }
            sync_quicklinks_to_launcher(st);
        });
        web_rows.push(setting_row(
            "Custom search URL",
            Some("Use {query} or %s for the search terms".to_owned()),
            compact_input_box(260.0, p, custom_url_input),
            true,
            p,
        ));
    }

    web_rows.push(setting_row(
        "Show web search fallback",
        Some("Add a search row at the bottom of root results".to_owned()),
        toggle_switch(
            "toggle-web-fallback",
            "Show web search fallback",
            settings.show_web_fallback,
            true,
            p,
            |st, _| {
                {
                    let mut store = st.quicklinks.lock();
                    let mut next = store.settings().clone();
                    next.show_web_fallback = !next.show_web_fallback;
                    store.set_settings(next);
                }
                sync_quicklinks_to_launcher(st);
            },
        ),
        true,
        p,
    ));

    let web_card = settings_card("quicklinks-web-card", web_rows, p);

    let mut list_rows: Vec<El> = Vec::new();
    if items.is_empty() {
        list_rows.push(
            row()
                .key("ql-settings-empty")
                .w_full()
                .min_h(ROW_MIN_H)
                .px(ROW_PAD_X)
                .center_y()
                .child(
                    text("No quicklinks saved yet. Click + New Quicklink to add one.")
                        .font(TextStyle::new(12.5, 400.0))
                        .color(p.text_faint),
                ),
        );
    } else {
        for (idx, q) in items.iter().enumerate() {
            let mut title_row = row().w_full().gap(6.0).center_y().child(
                text(q.name.clone())
                    .font(TextStyle::new(13.0, 400.0))
                    .color(p.text)
                    .truncate()
                    .shrink()
                    .min_w(0.0),
            );
            if !q.alias.is_empty() {
                title_row = title_row.child(
                    el().px(5.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(p.badge_bg)
                        .shrink()
                        .child(
                            text(q.alias.clone())
                                .font(TextStyle::new(11.0, 500.0).family(MONO_FAMILY))
                                .color(p.text_muted),
                        ),
                );
            }
            if let Some(app_label) = q.open_with_label() {
                title_row = title_row.child(
                    text(format!("· {app_label}"))
                        .font(TextStyle::new(11.5, 400.0))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                );
            }

            let edit_q = q.clone();
            let delete_id = q.id.clone();
            let row_controls = row()
                .gap(6.0)
                .center_y()
                .shrink()
                .child(small_button(
                    format!("ql-settings-edit-{idx}"),
                    "Edit",
                    p,
                    move |st, tx| {
                        st.ui.open_dropdown = None;
                        st.ql_ui.editing =
                            Some(SettingsQuicklinkEditor::from_quicklink(Some(&edit_q)));
                        tx.focus_when_shown("ql-settings-edit-name", false);
                    },
                ))
                .child(text_button(
                    format!("ql-settings-delete-{idx}"),
                    "Delete",
                    format!("Delete {}", q.name),
                    p,
                    move |st, _| {
                        if st.quicklinks.lock().delete(&delete_id) {
                            if st
                                .ql_ui
                                .editing
                                .as_ref()
                                .and_then(|ed| ed.editing_id.as_deref())
                                == Some(delete_id.as_str())
                            {
                                st.ql_ui.editing = None;
                            }
                            sync_quicklinks_to_launcher(st);
                        }
                    },
                ));

            list_rows.push(
                row()
                    .key(format!("ql-settings-row-{idx}"))
                    .w_full()
                    .min_h(ROW_MIN_H)
                    .px(ROW_PAD_X)
                    .py(7.0)
                    .gap(10.0)
                    .center_y()
                    .hover_group()
                    .child(crate::quicklinks_view::render_quicklink_tile(
                        q.icon, &q.name, 22.0, 6.0, p,
                    ))
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .min_w(0.0)
                            .gap(2.0)
                            .child(title_row)
                            .child(
                                text(crate::quicklinks_view::display_template(&q.url_template))
                                    .font(TextStyle::new(11.5, 400.0).family(MONO_FAMILY))
                                    .color(p.text_faint)
                                    .truncate()
                                    .w_full()
                                    .min_w(0.0),
                            ),
                    )
                    .child(row_controls),
            );
        }
    }

    let list_card = settings_card("ql-settings-list-card", list_rows, p);
    let saved_body = if let Some(ed) = &s.ql_ui.editing {
        col()
            .w_full()
            .gap(10.0)
            .child(render_quicklink_editor_card(ed, p))
            .child(list_card)
    } else {
        list_card
    };
    let new_btn = small_button("ql-settings-new", "+ New Quicklink", p, |st, tx| {
        st.ui.open_dropdown = None;
        st.ql_ui.editing = Some(SettingsQuicklinkEditor::from_quicklink(None));
        tx.focus_when_shown("ql-settings-edit-name", false);
    });

    let path_label = path
        .as_ref()
        .map_or_else(|| "In-memory (preview)".to_owned(), |p| abbreviate_home(p));
    let storage_card = settings_card(
        "quicklinks-storage-card",
        vec![setting_row_styled_hint(
            "Location",
            Some(path_label),
            true,
            secondary_button(
                "ql-settings-reveal",
                "Reveal",
                false,
                path.is_some(),
                p,
                |st, tx| {
                    if let Some(path) = st.quicklinks.lock().store_path() {
                        let _ = tx.reveal_path(path);
                    }
                },
            ),
            true,
            p,
        )],
        p,
    );

    let import_card = settings_card(
        "quicklinks-import-card",
        render_raycast_import_rows(
            s,
            p,
            "ql-raycast-choose",
            "Import a Raycast quicklinks JSON export — or drop files here",
        ),
        p,
    );

    vec![
        group_with(
            "Web search",
            Some("Type !g, !gh, !crates, !mdn or 30+ bangs in root search".to_owned()),
            None,
            web_card,
            p,
        ),
        group_with(
            "Saved quicklinks",
            Some(format!(
                "{total} {}",
                if total == 1 {
                    "quicklink"
                } else {
                    "quicklinks"
                }
            )),
            Some(new_btn),
            saved_body,
            p,
        ),
        group("Import", import_card, p),
        group("Storage", storage_card, p),
    ]
}

// ----- Notes --------------------------------------------------------------------------------

const NOTES_FONT_SIZES: [f32; 4] = [12.0, 14.0, 16.0, 18.0];

fn update_notes_settings(st: &mut SettingsState, f: impl FnOnce(&mut launch_notes::NotesSettings)) {
    if let Some(link) = &st.notes {
        let mut settings = link.settings();
        f(&mut settings);
        link.apply_settings(settings);
        st.notch
            .set_tile_hotkeys(crate::notch_tile_hotkeys(&st.prefs, link));
    }
}

fn render_notes_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let Some(link) = &s.notes else {
        return vec![settings_card(
            "notes-unavailable-card",
            vec![setting_row(
                "Notes",
                Some("The notes window is not running.".to_owned()),
                el(),
                false,
                p,
            )],
            p,
        )];
    };
    let (settings, total, pinned, path) = {
        let store = link.lock();
        (
            store.settings().clone(),
            store.len(),
            store.notes().iter().filter(|n| n.pinned).count(),
            store.store_path(),
        )
    };
    let font_idx = NOTES_FONT_SIZES
        .iter()
        .position(|f| (*f - settings.font_size).abs() < 0.5)
        .unwrap_or(1);

    let main_card = settings_card(
        "notes-main-card",
        vec![
            setting_row(
                "Hotkey",
                Some("Global shortcut to show or hide notes".to_owned()),
                render_shortcut_recorder_hug(
                    "shortcut-notes",
                    "Notes hotkey",
                    &s.notes_recorder,
                    p,
                    |st: &mut SettingsState| &mut st.notes_recorder,
                    |st: &mut SettingsState, next, _tx| {
                        let Some(link) = st.notes.clone() else {
                            return Err("The notes window is not running.".to_owned());
                        };
                        if let Some(sc) = next {
                            check_shortcut_collision(st, ShortcutSlot::Notes, sc)?;
                        }
                        link.rebind_shortcut(next)?;
                        let canonical = next.map(ToString::to_string).unwrap_or_default();
                        update_notes_settings(st, |n| n.shortcut = canonical);
                        Ok(())
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Float above all windows",
                Some("Keep the notes window on top of other apps".to_owned()),
                toggle_switch(
                    "toggle-notes-float",
                    "Float above all windows",
                    settings.float_on_top,
                    true,
                    p,
                    |st, _| update_notes_settings(st, |n| n.float_on_top = !n.float_on_top),
                ),
                true,
                p,
            ),
            setting_row(
                "Font size",
                Some("Editor text size in points".to_owned()),
                segmented_control(
                    "notes-font-size",
                    &["12", "14", "16", "18"],
                    font_idx,
                    true,
                    p,
                    |st, idx, _| {
                        let size = NOTES_FONT_SIZES[idx.min(NOTES_FONT_SIZES.len() - 1)];
                        update_notes_settings(st, |n| n.font_size = size);
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let path_label = path
        .as_ref()
        .map_or_else(|| "In-memory (preview)".to_owned(), |p| abbreviate_home(p));
    let storage_card = settings_card(
        "notes-storage-card",
        vec![
            setting_row_styled_hint(
                "Location",
                Some(path_label),
                true,
                secondary_button(
                    "notes-reveal",
                    "Reveal",
                    false,
                    path.is_some(),
                    p,
                    |st, tx| {
                        if let Some(path) = st.notes.as_ref().and_then(|l| l.lock().store_path()) {
                            let _ = tx.reveal_path(path);
                        }
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Saved notes",
                Some(format!(
                    "{total} {} · {pinned} pinned",
                    if total == 1 { "note" } else { "notes" }
                )),
                secondary_button("notes-open", "Open Notes", false, true, p, |st, _| {
                    if let Some(link) = &st.notes {
                        link.open();
                    }
                }),
                true,
                p,
            ),
        ],
        p,
    );

    vec![
        group("Notes window", main_card, p),
        group("Storage", storage_card, p),
    ]
}

// ----- Caffeinate ---------------------------------------------------------------------------

fn render_caffeinate_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    let session_card = settings_card(
        "caffeinate-session-card",
        vec![
            setting_row(
                "Toggle Caffeinate hotkey",
                Some("Global shortcut to toggle Caffeinate on or off".to_owned()),
                render_shortcut_recorder_hug(
                    "shortcut-caffeinate",
                    "Toggle Caffeinate hotkey",
                    &s.caffeinate_recorder,
                    p,
                    |st: &mut SettingsState| &mut st.caffeinate_recorder,
                    |st: &mut SettingsState, next, tx| {
                        handle_app_shortcut_change(st, AppShortcutSlot::Caffeinate, next, tx)
                    },
                ),
                true,
                p,
            ),
            setting_row(
                "Default duration",
                Some("Used by Toggle Caffeinate and the hotkey".to_owned()),
                dropdown_trigger(
                    "dropdown-caff-duration",
                    "Default duration",
                    s.prefs.caffeinate_default_duration.label().to_owned(),
                    s.ui.open_dropdown == Some(SettingsDropdown::CaffeinateDuration),
                    Some(SettingsDropdown::CaffeinateDuration),
                    true,
                    p,
                ),
                true,
                p,
            ),
            setting_row(
                "Keep display awake",
                Some("Also prevent the screen from dimming and sleeping".to_owned()),
                toggle_switch(
                    "toggle-caff-display",
                    "Keep display awake",
                    s.prefs.caffeinate_keep_display_awake,
                    true,
                    p,
                    |st, tx| {
                        st.prefs.caffeinate_keep_display_awake =
                            !st.prefs.caffeinate_keep_display_awake;
                        let keep = st.prefs.caffeinate_keep_display_awake;
                        st.caffeine
                            .set_keep_display(keep, crate::caffeinate::now_unix_secs());
                        sync_prefs_and_launcher(st, tx);
                    },
                ),
                true,
                p,
            ),
        ],
        p,
    );

    let safeguards_card = settings_card(
        "caffeinate-safeguards-card",
        vec![setting_row(
            "Stop when battery below 20%",
            Some(HINT_COMING_SOON.to_owned()),
            toggle_switch(
                "toggle-caff-battery",
                "Stop when battery below 20%",
                false,
                false,
                p,
                |_, _| {},
            ),
            false,
            p,
        )],
        p,
    );

    let now = crate::caffeinate::now_unix_secs();
    let state = s.caffeine.state_at(now);
    let active_label = state.status_label(now);
    let status_controls = row()
        .gap(8.0)
        .center_y()
        .child(status_pill(
            active_label.unwrap_or_else(|| "Inactive".to_owned()),
            if state.active {
                p.success
            } else {
                p.text_muted
            },
            p,
        ))
        .child(secondary_button(
            "caff-settings-toggle",
            if state.active { "Stop" } else { "Start" },
            state.active,
            true,
            p,
            |st, tx| {
                st.caffeine.toggle(
                    st.prefs.caffeinate_default_duration,
                    st.prefs.caffeinate_keep_display_awake,
                    crate::caffeinate::now_unix_secs(),
                );
                st.launcher.update(|l, _| l.on_caffeinate_changed());
                tx.instant();
            },
        ));

    let status_card = settings_card(
        "caffeinate-status-card",
        vec![setting_row(
            "Status",
            Some("Active state is not persisted across app restarts".to_owned()),
            status_controls,
            true,
            p,
        )],
        p,
    );

    vec![
        group_with(
            "Awake session",
            Some("Sleep assertions end automatically if Launch quits".to_owned()),
            None,
            session_card,
            p,
        ),
        group("Power safeguards", safeguards_card, p),
        group("Current session", status_card, p),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_clipboard::ClipboardConfig;
    use launch_core::load_prefs;
    use rune::accesskit::{Action, ActionData, Toggled};
    use rune::{App, AppSpec, Env, Mods, PhysicalInput, PhysicalKeyCode, Runtime};

    struct Harness {
        rt: Runtime<SettingsState>,
        t: f64,
        dir: PathBuf,
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Harness {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "launch-settings-{name}-{}-{}",
                std::process::id(),
                now_unix_secs()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp data dir");
            let l_app = App::new(AppSpec::<Launcher>::new(
                "Launch",
                (crate::LAUNCHER_WIDTH, crate::LAUNCHER_HEIGHT),
                || unreachable!(),
                crate::launcher_view,
            ));
            let prefs = UserPrefs::default();
            let state = SettingsState {
                app_count: 6,
                discovery_ms: 0.4,
                launcher: l_app.handle(),
                launcher_recorder: ShortcutRecorderModel::from_accel(&prefs.launcher_shortcut),
                clipboard_recorder: ShortcutRecorderModel::from_accel(&prefs.clipboard_shortcut),
                snippets_recorder: ShortcutRecorderModel::from_accel(&prefs.snippets_shortcut),
                caffeinate_recorder: ShortcutRecorderModel::from_accel(&prefs.caffeinate_shortcut),
                notch: crate::notch_host::NotchLink::default(),
                notch_recorder: ShortcutRecorderModel::from_accel(&prefs.notch.shortcut),
                prefs,
                data_dir: dir.clone(),
                persist_prefs: true,
                theme_cache: RefCell::new(ThemeCache::default()),
                ui: SettingsUiState::default(),
                notes: None,
                notes_recorder: ShortcutRecorderModel::default(),
                quicklinks: crate::quicklinks_view::QuicklinksLink::new(
                    launch_quicklinks::QuicklinkStore::in_memory(
                        launch_quicklinks::sample_quicklinks(),
                    ),
                ),
                ql_ui: QuicklinksSettingsUi::default(),
                caffeine: crate::caffeinate::CaffeinateLink::in_memory(),
                clipboard_store: Arc::new(Mutex::new(ClipboardStore::in_memory(
                    Vec::new(),
                    None,
                    ClipboardConfig::default(),
                ))),
                clipboard_revision: Arc::new(AtomicU64::new(1)),
                snippet_store: Arc::new(Mutex::new(SnippetStore::in_memory(Vec::new()))),
                shortcut_registry: Arc::new(Mutex::new(ShortcutRegistry::default())),
                expansion_status: ExpansionStatus::IdleNoKeywords,
                post_access_granted: true,
                input_access_granted: true,
                ai_store: Arc::new(Mutex::new(launch_ai::AiConversationStore::in_memory(
                    Vec::new(),
                ))),
                ai_revision: Arc::new(AtomicU64::new(1)),
                ai_ui: AiSettingsUi::default(),
            };
            let mut rt = Runtime::new(
                state,
                settings_view,
                (crate::SETTINGS_WIDTH, crate::SETTINGS_HEIGHT),
                Env::new(true, 2.0),
            );
            rt.frame(0.0);
            Self { rt, t: 0.0, dir }
        }

        fn frame(&mut self) {
            self.t += 0.016;
            // Tests also mutate state directly; rebuild the view so the tree reflects it.
            self.rt.invalidate();
            self.rt.frame(self.t);
        }

        fn click(&mut self, key: &str) {
            assert!(
                self.rt.accessibility_action(key, Action::Click, None),
                "expected `{key}` to accept an accessibility click"
            );
            self.frame();
        }

        fn open_section(&mut self, section: SettingsSection) {
            self.click(section.key());
            assert_eq!(self.rt.state.ui.section, section);
        }

        fn has_key(&self, key: &str) -> bool {
            self.rt
                .accessibility_tree()
                .nodes
                .iter()
                .any(|(_, n)| n.author_id() == Some(key))
        }

        fn toggled(&self, key: &str) -> Option<Toggled> {
            self.rt
                .accessibility_tree()
                .nodes
                .iter()
                .find(|(_, n)| n.author_id() == Some(key))
                .and_then(|(_, n)| n.toggled())
        }

        fn saved(&self) -> UserPrefs {
            load_prefs(&self.dir)
        }

        fn store_config(&self) -> ClipboardConfig {
            self.rt
                .state
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .config()
                .clone()
        }
    }

    #[test]
    fn cmd_w_closes_only_settings_and_respects_composition_and_dropdowns() {
        let mut h = Harness::new("close-settings");
        h.rt.on_key = Some(SettingsState::handle_window_key);
        let cmd_w = || rune::KeyEvent {
            key: rune::Key::Command('w'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        let (x, y) = h.rt.find("shortcut-launcher").unwrap();
        h.rt.pointer_down(x, y);
        h.rt.pointer_up(x, y);
        h.frame();
        assert!(h.rt.state.launcher_recorder.recording);
        h.rt.key_with(cmd_w(), PhysicalKeyCode::KeyW, Some('w'));
        h.frame();
        assert!(h.rt.shell_request.is_none());

        h.click("dropdown-pop-to-root");
        h.rt.key(cmd_w());
        h.frame();
        assert!(h.rt.shell_request.is_none());
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::PopToRoot)
        );
        h.click("menu-pop-to-root-opt-1");

        h.rt.update(|_, tx| tx.focus("settings-search", false));
        h.frame();
        h.rt.ime(rune::Ime::Preedit("ni".into(), None, Vec::new()));
        h.frame();
        assert!(h.rt.state.ui.sidebar_query.preedit().is_some());
        h.rt.key(cmd_w());
        h.frame();
        assert!(h.rt.shell_request.is_none());
        h.rt.ime(rune::Ime::Preedit(String::new(), None, Vec::new()));
        h.frame();
        h.rt.key(cmd_w());
        h.frame();
        assert_eq!(h.rt.shell_request, Some(rune::Shell::Close));
    }

    #[test]
    fn sections_expose_vector_icons() {
        let icons: Vec<Glyph> = SettingsSection::ALL.iter().map(|s| s.icon()).collect();
        assert_eq!(
            icons,
            vec![
                Glyph::Gear,
                Glyph::Palette,
                Glyph::Clipboard,
                Glyph::Code,
                Glyph::Link,
                Glyph::TextLines,
                Glyph::Sparkle,
                Glyph::Notch,
                Glyph::Cup,
                Glyph::Moon,
                Glyph::Terminal,
                Glyph::Shield,
                Glyph::Sliders,
                Glyph::Info,
            ]
        );
    }

    #[test]
    fn notch_section_toggles_persist_and_is_searchable() {
        let mut h = Harness::new("notch");
        h.rt.state.ui.section = SettingsSection::Notch;
        h.frame();
        assert!(h.rt.state.prefs.notch.show_copies);
        assert!(h.rt.accessibility_action("toggle-notch-copies", Action::Click, None));
        h.frame();
        assert!(!h.rt.state.prefs.notch.show_copies);
        assert!(!h.saved().notch.show_copies, "persisted to settings.json");

        let hits = search_settings("island");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].section, SettingsSection::Notch);
        let rows = search_settings("copy confirmations");
        assert_eq!(rows[0].rows[0].1, "row-copy-confirmations");
    }

    #[test]
    fn general_section_controls_are_live_and_persist() {
        let mut h = Harness::new("general");
        assert_eq!(h.rt.state.ui.section, SettingsSection::General);
        assert!(
            !h.has_key("open-launcher"),
            "General must not show the leftover Open Launcher button"
        );

        h.click("seg-text-size-1");
        assert_eq!(h.rt.state.prefs.text_scale, TextScale::Large);
        h.click("seg-window-mode-1");
        assert_eq!(h.rt.state.prefs.window_mode, WindowMode::Compact);
        h.click("seg-window-position-1");
        assert_eq!(h.rt.state.prefs.window_position, WindowPosition::Center);
        h.click("seg-nav-keys-1");
        assert_eq!(h.rt.state.prefs.nav_style, NavStyle::Vim);

        assert_eq!(h.toggled("toggle-show-menu-bar"), Some(Toggled::True));
        h.click("toggle-show-menu-bar");
        assert!(!h.rt.state.prefs.show_menu_bar);
        assert_eq!(h.toggled("toggle-show-menu-bar"), Some(Toggled::False));

        h.click("dropdown-pop-to-root");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::PopToRoot)
        );
        h.click("menu-pop-to-root-opt-1");
        assert_eq!(h.rt.state.prefs.pop_to_root_secs, 15);
        assert_eq!(h.rt.state.ui.open_dropdown, None);

        let saved = h.saved();
        assert_eq!(saved.text_scale, TextScale::Large);
        assert_eq!(saved.window_mode, WindowMode::Compact);
        assert_eq!(saved.window_position, WindowPosition::Center);
        assert_eq!(saved.nav_style, NavStyle::Vim);
        assert!(!saved.show_menu_bar);
        assert_eq!(saved.pop_to_root_secs, 15);
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn disabled_launch_at_login_reads_off_and_ignores_clicks() {
        let mut h = Harness::new("login");
        assert_eq!(h.toggled("toggle-launch-at-login"), Some(Toggled::False));
        let before = h.rt.state.prefs.clone();
        let _ =
            h.rt.accessibility_action("toggle-launch-at-login", Action::Click, None);
        h.frame();
        assert_eq!(h.toggled("toggle-launch-at-login"), Some(Toggled::False));
        assert_eq!(h.rt.state.prefs, before);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn launch_at_login_toggles_without_touching_the_registry_in_tests() {
        let mut h = Harness::new("login");
        assert_eq!(h.toggled("toggle-launch-at-login"), Some(Toggled::False));
        for expected in [Toggled::True, Toggled::False] {
            let _ =
                h.rt.accessibility_action("toggle-launch-at-login", Action::Click, None);
            h.frame();
            assert_eq!(h.toggled("toggle-launch-at-login"), Some(expected));
        }
    }

    #[test]
    fn clipboard_behavior_and_blacklist_update_prefs_and_store() {
        let mut h = Harness::new("clipboard");
        h.open_section(SettingsSection::Clipboard);

        h.click("seg-clip-primary-1");
        assert_eq!(
            h.rt.state.prefs.clipboard_primary,
            ClipboardPrimaryAction::Paste
        );
        h.click("toggle-clip-bump");
        assert!(!h.rt.state.prefs.clipboard_bump_on_use);
        h.click("toggle-clip-concealed");
        assert!(!h.rt.state.prefs.clipboard_skip_concealed);
        assert!(!h.store_config().skip_concealed);

        // Apps are added through the native picker only (no raw bundle-id field). The picker
        // is a no-op under test, so the button must not change anything.
        assert!(h.has_key("clip-bl-choose"));
        assert!(!h.has_key("clip-bl-input"));
        let before = h.rt.state.prefs.clipboard_blacklist.clone();
        h.click("clip-bl-choose");
        assert_eq!(h.rt.state.prefs.clipboard_blacklist, before);

        assert!(add_blacklist_entry(
            &mut h.rt.state.prefs,
            "  com.example.Test  "
        ));
        // Case-insensitive duplicates are rejected.
        assert!(!add_blacklist_entry(
            &mut h.rt.state.prefs,
            "COM.EXAMPLE.TEST"
        ));
        h.frame();
        assert!(
            h.rt.state
                .prefs
                .clipboard_blacklist
                .contains(&"com.example.Test".to_owned())
        );
        // Default bundle ids resolve to friendly names even without Launch Services.
        let names: Vec<String> =
            h.rt.state
                .ui
                .app_info
                .borrow()
                .values()
                .map(|info| info.name.clone())
                .collect();
        let expected_default = if cfg!(any(target_os = "linux", target_os = "windows")) {
            "1Password"
        } else {
            "Keychain Access"
        };
        assert!(names.contains(&expected_default.to_owned()), "{names:?}");
        assert!(names.contains(&"Test".to_owned()), "{names:?}");

        let idx =
            h.rt.state
                .prefs
                .clipboard_blacklist
                .iter()
                .position(|b| b == "com.example.Test")
                .expect("added bundle id");
        h.click(&format!("clip-bl-rm-{idx}"));
        assert!(
            !h.rt
                .state
                .prefs
                .clipboard_blacklist
                .iter()
                .any(|b| b.eq_ignore_ascii_case("com.example.Test"))
        );
        assert!(
            !h.store_config()
                .app_blacklist
                .iter()
                .any(|b| b.eq_ignore_ascii_case("com.example.Test"))
        );

        let saved = h.saved();
        assert_eq!(saved.clipboard_primary, ClipboardPrimaryAction::Paste);
        assert!(!saved.clipboard_bump_on_use);
        assert!(!saved.clipboard_skip_concealed);
        assert_eq!(
            saved.clipboard_blacklist,
            h.rt.state.prefs.clipboard_blacklist
        );
    }

    #[test]
    fn snippets_behavior_controls_update_prefs() {
        let mut h = Harness::new("snippets");
        h.open_section(SettingsSection::Snippets);
        h.click("seg-snip-trigger-0");
        assert_eq!(
            h.rt.state.prefs.snippets_expand_trigger,
            SnippetExpandTrigger::AsTyped
        );
        h.click("seg-snip-primary-0");
        assert_eq!(
            h.rt.state.prefs.snippets_primary,
            ClipboardPrimaryAction::Copy
        );
        h.click("toggle-snip-restore-clip");
        assert!(!h.rt.state.prefs.snippets_restore_clipboard);
        let saved = h.saved();
        assert_eq!(saved.snippets_expand_trigger, SnippetExpandTrigger::AsTyped);
        assert!(!saved.snippets_restore_clipboard);
        assert_eq!(saved.snippets_primary, ClipboardPrimaryAction::Copy);
    }

    #[test]
    fn commands_toggle_alias_and_search_paths_update_prefs() {
        let mut h = Harness::new("commands");
        h.open_section(SettingsSection::Commands);
        assert!(h.has_key("commands-builtin-card"));
        assert!(h.has_key("commands-system-card"));
        assert!(h.has_key("cmd-list-header"));
        assert!(h.has_key("cmd-system-list-header"));
        for cmd in crate::BUILTIN_COMMANDS {
            assert!(h.has_key(&format!("cmd-enable-{}", cmd.id)));
            assert!(h.has_key(&format!("cmd-hotkey-{}", cmd.id)));
            assert!(h.has_key(&format!("cmd-alias-{}", cmd.id)));
        }

        h.click("cmd-enable-builtin:clipboard");
        assert!(!h.rt.state.prefs.command_pref("builtin:clipboard").enabled);
        assert_eq!(
            h.toggled("cmd-enable-builtin:clipboard"),
            Some(Toggled::False)
        );
        assert!(!h.saved().command_pref("builtin:clipboard").enabled);
        h.click("cmd-enable-builtin:clipboard");
        assert!(h.rt.state.prefs.command_pref("builtin:clipboard").enabled);

        assert!(h.rt.accessibility_action(
            "cmd-alias-builtin:snippets",
            Action::SetValue,
            Some(ActionData::Value("  sn ".into())),
        ));
        h.frame();
        assert_eq!(
            h.rt.state.prefs.command_pref("builtin:snippets").alias,
            "sn"
        );
        assert_eq!(h.saved().command_pref("builtin:snippets").alias, "sn");

        // Folders are added only through the native picker (a no-op under test).
        assert!(h.has_key("cmd-scope-add-folder"));
        assert!(h.has_key("cmd-scope-rescan"));
        assert!(!h.has_key("cmd-scope-input"));
        let path = PathBuf::from("/tmp/launch-settings-test-apps");
        assert!(add_search_path(&mut h.rt.state.prefs, path.clone()));
        assert!(!add_search_path(&mut h.rt.state.prefs, path.clone()));
        h.frame();
        assert!(h.rt.state.prefs.app_search_paths.contains(&path));

        let idx =
            h.rt.state
                .prefs
                .app_search_paths
                .iter()
                .position(|p| p == &path)
                .expect("added search path");
        h.click(&format!("cmd-scope-rm-{idx}"));
        assert!(!h.rt.state.prefs.app_search_paths.contains(&path));
        assert!(!h.saved().app_search_paths.contains(&path));
    }

    #[test]
    fn shortcut_collisions_cover_app_slots_and_enabled_commands() {
        let mut h = Harness::new("collisions");
        let st = &mut h.rt.state;
        let launcher_sc: Shortcut = st.prefs.launcher_shortcut.parse().expect("launcher accel");
        assert!(
            check_shortcut_collision(st, ShortcutSlot::Command("builtin:clipboard"), &launcher_sc)
                .is_err()
        );
        assert!(
            check_shortcut_collision(
                st,
                ShortcutSlot::App(AppShortcutSlot::Launcher),
                &launcher_sc
            )
            .is_ok()
        );

        let cmd_sc: Shortcut = "cmd+shift+k".parse().expect("command accel");
        st.prefs
            .commands
            .entry("builtin:snippets".to_owned())
            .or_default()
            .hotkey = cmd_sc.to_string();
        let err = check_shortcut_collision(st, ShortcutSlot::Command("builtin:clipboard"), &cmd_sc)
            .expect_err("enabled command hotkey collides");
        assert!(err.contains("Snippets"), "{err}");
        assert!(
            check_shortcut_collision(st, ShortcutSlot::Command("builtin:snippets"), &cmd_sc)
                .is_ok()
        );
        assert!(
            check_shortcut_collision(st, ShortcutSlot::App(AppShortcutSlot::Clipboard), &cmd_sc)
                .is_err()
        );

        st.prefs
            .commands
            .entry("builtin:snippets".to_owned())
            .or_default()
            .enabled = false;
        assert!(
            check_shortcut_collision(st, ShortcutSlot::Command("builtin:clipboard"), &cmd_sc)
                .is_ok()
        );
    }

    #[test]
    fn data_folder_asks_then_moves_items_and_back() {
        let mut h = Harness::new("library");
        h.rt.state
            .snippet_store
            .lock()
            .unwrap()
            .create(
                launch_snippets::SnippetDraft {
                    title: "Hello".into(),
                    keyword: ";hi".into(),
                    content: "Hello there".into(),
                    ..Default::default()
                },
                1,
            )
            .unwrap();
        h.open_section(SettingsSection::Advanced);
        assert!(h.has_key("adv-library-choose"));
        assert!(!h.has_key("adv-library-default"));

        // An empty folder: offered to move the items there.
        let folder = h.dir.join("Sync");
        let f = folder.clone();
        h.rt.update(move |st, _| propose_library_folder(st, &f));
        h.frame();
        assert!(h.has_key("adv-library-confirm"));
        h.click("adv-library-cancel");
        assert!(h.rt.state.prefs.library_dir.is_none());
        let f = folder.clone();
        h.rt.update(move |st, _| propose_library_folder(st, &f));
        h.frame();
        assert!(
            h.rt.state
                .ui
                .library_pending
                .as_ref()
                .unwrap()
                .contents
                .is_empty()
        );
        h.click("adv-library-bring");
        assert_eq!(
            h.rt.state.prefs.library_dir.as_deref(),
            Some(folder.as_path())
        );
        assert!(folder.join("snippets.json").exists());
        assert!(matches!(h.rt.state.ui.library_status, Some((_, false))));
        assert_eq!(
            h.rt.state
                .snippet_store
                .lock()
                .unwrap()
                .items()
                .iter()
                .filter(|s| s.keyword == ";hi")
                .count(),
            1
        );
        assert_eq!(
            load_prefs(&h.dir).library_dir.as_deref(),
            Some(folder.as_path())
        );

        // Back to the default place (empty here: the harness keeps its stores in memory);
        // "Start empty" switches without copying.
        h.click("adv-library-default");
        assert!(
            h.rt.state
                .ui
                .library_pending
                .as_ref()
                .unwrap()
                .contents
                .is_empty()
        );
        h.click("adv-library-keep");
        assert!(h.rt.state.prefs.library_dir.is_none());
        assert!(
            folder.join("snippets.json").exists(),
            "the folder keeps its copy"
        );
    }

    #[test]
    fn advanced_controls_update_prefs_and_phase3_stays_disabled() {
        let mut h = Harness::new("advanced");
        h.open_section(SettingsSection::Advanced);
        h.click("seg-search-sensitivity-2");
        assert_eq!(h.rt.state.prefs.search_sensitivity, SearchSensitivity::High);
        h.click("toggle-suggestions");
        assert!(!h.rt.state.prefs.show_suggestions);
        h.click("toggle-answer-cards");
        assert!(!h.rt.state.prefs.answer_cards);
        h.click("seg-week-start-1");
        assert_eq!(h.rt.state.prefs.week_start, WeekStart::Sunday);
        h.click("seg-time-format-1");
        assert_eq!(h.rt.state.prefs.time_format, TimeFormat::H12);

        let before = h.rt.state.prefs.clone();
        let _ =
            h.rt.accessibility_action("seg-decimal-sep-1", Action::Click, None);
        let _ =
            h.rt.accessibility_action("adv-reset-btn", Action::Click, None);
        h.frame();
        assert_eq!(h.rt.state.prefs, before);

        let saved = h.saved();
        assert_eq!(saved.search_sensitivity, SearchSensitivity::High);
        assert!(!saved.show_suggestions);
        assert!(!saved.answer_cards);
        assert_eq!(saved.week_start, WeekStart::Sunday);
        assert_eq!(saved.time_format, TimeFormat::H12);
    }

    #[test]
    fn row_keys_are_stable_slugs() {
        assert_eq!(row_key("Keep history for"), "row-keep-history-for");
        assert_eq!(
            row_key("Skip concealed & transient items"),
            "row-skip-concealed-transient-items"
        );
        assert_eq!(row_key("  Accent colour  "), "row-accent-colour");
    }

    #[test]
    fn search_matches_section_titles_and_row_labels() {
        let hits = search_settings("clip");
        let sections: Vec<SettingsSection> = hits.iter().map(|h| h.section).collect();
        let mut expected = vec![
            SettingsSection::Clipboard,
            SettingsSection::Snippets,
            // Its "Clipboard presets" row.
            SettingsSection::Ai,
            // Its "Clipboard tile" row.
            SettingsSection::Notch,
            SettingsSection::Commands,
        ];
        if cfg!(any(target_os = "linux", target_os = "windows")) {
            // The status page's "Clipboard history" row.
            expected.push(SettingsSection::Permissions);
        }
        assert_eq!(sections, expected);
        let snippets = &hits[1];
        assert_eq!(
            snippets.rows,
            vec![(
                "Restore clipboard after expanding".to_owned(),
                "row-restore-clipboard-after-expanding".to_owned()
            )]
        );
        assert_eq!(
            hits[2].rows,
            vec![(
                "Clipboard presets".to_owned(),
                "row-clipboard-presets".to_owned()
            )]
        );
        assert_eq!(
            hits[3].rows,
            vec![("Clipboard tile".to_owned(), "row-clipboard-tile".to_owned())]
        );
        assert!(
            hits[4]
                .rows
                .iter()
                .any(|(label, key)| label == "Clipboard History"
                    && key == "cmd-row-builtin:clipboard")
        );

        let accent = search_settings("ACCENT");
        assert_eq!(accent.len(), 1);
        assert_eq!(accent[0].section, SettingsSection::Themes);
        assert_eq!(accent[0].rows[0].1, "row-accent-colour");

        assert!(search_settings("zzzz-nothing").is_empty());
        assert_eq!(search_settings("  ").len(), SettingsSection::ALL.len());
    }

    #[test]
    fn sidebar_search_filters_sections_and_selects_a_result() {
        let mut h = Harness::new("search");
        // Sidebar order: General, Themes, Clipboard History, Snippets, Quicklinks, Notes,
        // Quick AI, Notch, Caffeinate, Sleep Schedule, Commands, Permissions, Advanced, About.
        assert_eq!(
            SettingsSection::ALL.map(SettingsSection::title),
            [
                "General",
                "Themes",
                "Clipboard History",
                "Snippets",
                "Quicklinks",
                "Notes",
                "Quick AI",
                "Notch",
                "Caffeinate",
                "Sleep Schedule",
                "Commands",
                "Permissions",
                "Advanced",
                "About"
            ]
        );
        assert!(h.rt.accessibility_action(
            "settings-search",
            Action::SetValue,
            Some(ActionData::Value("clip".into())),
        ));
        h.frame();
        assert!(h.has_key(SettingsSection::Clipboard.key()));
        assert!(h.has_key(SettingsSection::Snippets.key()));
        assert!(!h.has_key(SettingsSection::General.key()));
        assert!(!h.has_key(SettingsSection::About.key()));
        // The content pane follows the first result when the current section drops out.
        assert_eq!(h.rt.state.ui.section, SettingsSection::Clipboard);
        // Row results jump to their section.
        assert!(h.has_key("settings-nav-snippets-hit-0"));
        h.click("settings-nav-snippets-hit-0");
        assert_eq!(h.rt.state.ui.section, SettingsSection::Snippets);
        assert!(h.has_key("row-restore-clipboard-after-expanding"));

        assert!(h.rt.accessibility_action(
            "settings-search",
            Action::SetValue,
            Some(ActionData::Value("qqqq".into())),
        ));
        h.frame();
        assert!(h.has_key("settings-search-empty"));
        assert!(!h.has_key(SettingsSection::Snippets.key()));
    }

    #[test]
    fn theme_filter_and_inline_appearance_dropdowns() {
        let mut h = Harness::new("theme-filter");
        h.open_section(SettingsSection::Themes);
        assert!(!h.has_key("dropdown-theme-dark"));
        assert!(!h.has_key("dropdown-theme-light"));

        h.click("seg-theme-filter-2");
        assert_eq!(h.rt.state.ui.theme_filter, ThemeFilter::Light);
        assert!(h.has_key("theme-light"));
        assert!(!h.has_key(&format!(
            "theme-{}",
            ThemeRef::TOKYO_NIGHT.to_ascii_lowercase()
        )));
        h.click("seg-theme-filter-1");
        assert!(!h.has_key("theme-light"));
        h.click("seg-theme-filter-0");
        assert!(h.has_key("theme-light"));

        h.click("toggle-match-system");
        if cfg!(target_os = "linux") {
            assert!(!h.has_key("dropdown-theme-dark"));
            h.click("toggle-match-desktop");
        }
        assert!(h.has_key("dropdown-theme-dark"));
        assert!(h.has_key("dropdown-theme-light"));
        h.click("dropdown-theme-light");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::ThemeLight)
        );
        let light_idx = list_available_themes(&h.dir)
            .iter()
            .position(|e| e.id.eq_ignore_ascii_case(ThemeRef::LIGHT))
            .expect("bundled Light theme");
        h.click(&format!("menu-theme-light-opt-{light_idx}"));
        assert_eq!(h.rt.state.ui.open_dropdown, None);
        assert!(
            h.rt.state
                .prefs
                .theme_light
                .as_str()
                .eq_ignore_ascii_case(ThemeRef::LIGHT)
        );
        h.click("toggle-match-system");
        assert!(!h.has_key("dropdown-theme-dark"));
        assert_eq!(h.rt.state.ui.open_dropdown, None);
    }

    #[test]
    fn about_has_privacy_checks_and_no_open_launcher() {
        let mut h = Harness::new("about");
        h.open_section(SettingsSection::About);
        assert!(!h.has_key("about-open-launcher"));
        assert!(!h.rt.state.prefs.update_checks, "off until asked for");
        h.click("toggle-update-checks");
        assert!(h.rt.state.prefs.update_checks);
        for label in [
            "No network requests",
            "No telemetry",
            "No cloud sync",
            "One native process",
        ] {
            assert!(h.has_key(&row_key(label)), "missing privacy row {label}");
        }
        for theme in [
            "Tokyo Night",
            "Adventure",
            "Graphite",
            "Light",
            "Night City",
        ] {
            assert!(h.has_key(&row_key(theme)), "missing credit row {theme}");
        }
        assert!(!h.has_key(&row_key("Ghostty theme format")));
        assert!(h.has_key("quit-app"));
    }

    #[test]
    fn home_paths_are_abbreviated() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        assert_eq!(
            abbreviate_home(&home.join("Applications")),
            "~/Applications"
        );
        assert_eq!(abbreviate_home(&home), "~");
        assert_eq!(
            abbreviate_home(std::path::Path::new("/Applications")),
            "/Applications"
        );
    }

    #[test]
    fn match_system_appearance_forces_launch_source() {
        let mut h = Harness::new("themes");
        h.rt.state.prefs.theme_source = ThemeSource::Ghostty;
        h.open_section(SettingsSection::Themes);
        assert!(!h.rt.state.prefs.match_system_appearance);
        h.click("toggle-match-system");
        assert!(h.rt.state.prefs.match_system_appearance);
        assert_eq!(h.rt.state.prefs.theme_source, ThemeSource::Launch);
        for id in ThemeRef::BUNDLED {
            assert!(
                h.has_key(&format!("theme-{}", id.to_ascii_lowercase())),
                "missing bundled theme card {id}"
            );
        }
        assert!(h.has_key("import-theme-btn"));
        assert!(h.has_key("reveal-themes-folder"));
    }

    #[test]
    fn quicklinks_sidebar_search_matches_keywords_and_rows() {
        let ql_hits = search_settings("quicklinks");
        assert!(
            ql_hits
                .iter()
                .any(|hit| hit.section == SettingsSection::Quicklinks)
        );
        let bang_hits = search_settings("bang");
        assert_eq!(bang_hits.len(), 1);
        assert_eq!(bang_hits[0].section, SettingsSection::Quicklinks);

        let engine_hits = search_settings("search engine");
        assert_eq!(engine_hits.len(), 1);
        assert_eq!(engine_hits[0].section, SettingsSection::Quicklinks);
        assert!(engine_hits[0].rows.contains(&(
            "Default search engine".to_owned(),
            "row-default-search-engine".to_owned(),
        )));

        let mut h = Harness::new("ql-search");
        assert!(h.rt.accessibility_action(
            "settings-search",
            Action::SetValue,
            Some(ActionData::Value("bang".into())),
        ));
        h.frame();
        assert!(h.has_key(SettingsSection::Quicklinks.key()));
        assert_eq!(h.rt.state.ui.section, SettingsSection::Quicklinks);
    }

    #[test]
    fn quicklinks_web_search_engine_custom_url_and_fallback() {
        use launch_quicklinks::SearchEngine;

        let mut h = Harness::new("ql-web");
        h.open_section(SettingsSection::Quicklinks);
        assert_eq!(
            h.rt.state.quicklinks.lock().settings().default_engine,
            SearchEngine::DuckDuckGo
        );
        assert!(!h.has_key("input-custom-engine-url"));
        assert_eq!(h.toggled("toggle-web-fallback"), Some(Toggled::True));
        assert!(h.has_key("ql-settings-reveal"));

        // Switch default engine to Kagi (index 2 in SearchEngine::ALL).
        h.click("dropdown-default-engine");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::DefaultSearchEngine)
        );
        h.click("menu-default-engine-opt-2");
        assert_eq!(h.rt.state.ui.open_dropdown, None);
        assert_eq!(
            h.rt.state.quicklinks.lock().settings().default_engine,
            SearchEngine::Kagi
        );
        assert!(!h.has_key("input-custom-engine-url"));

        // Switch default engine to Custom (index 4 in SearchEngine::ALL) and set custom URL.
        h.click("dropdown-default-engine");
        h.click("menu-default-engine-opt-4");
        assert_eq!(
            h.rt.state.quicklinks.lock().settings().default_engine,
            SearchEngine::Custom
        );
        assert!(h.has_key("input-custom-engine-url"));
        assert!(h.rt.accessibility_action(
            "input-custom-engine-url",
            Action::SetValue,
            Some(ActionData::Value(
                "https://search.example/?q={query}".into()
            )),
        ));
        h.frame();
        assert!(h.rt.state.ql_ui.custom_url_loaded);
        assert_eq!(
            h.rt.state.quicklinks.lock().settings().custom_engine_url,
            "https://search.example/?q={query}"
        );

        // Toggle web search fallback off and back on.
        h.click("toggle-web-fallback");
        assert!(!h.rt.state.quicklinks.lock().settings().show_web_fallback);
        assert_eq!(h.toggled("toggle-web-fallback"), Some(Toggled::False));
        h.click("toggle-web-fallback");
        assert!(h.rt.state.quicklinks.lock().settings().show_web_fallback);
        assert_eq!(h.toggled("toggle-web-fallback"), Some(Toggled::True));
    }

    #[test]
    fn quicklinks_create_edit_and_delete_in_settings() {
        use launch_quicklinks::QuicklinkIcon;

        let mut h = Harness::new("ql-crud");
        h.open_section(SettingsSection::Quicklinks);
        let initial_len = h.rt.state.quicklinks.lock().len();
        assert!(initial_len >= 3);
        assert!(!h.has_key("ql-settings-editor-card"));

        // Open create form; empty save surfaces validation error.
        h.click("ql-settings-new");
        assert!(h.has_key("ql-settings-editor-card"));
        h.click("ql-settings-edit-save");
        assert!(h.has_key("ql-settings-edit-error"));
        assert!(h.rt.state.ql_ui.editing.is_some());

        // Populate fields, pick Globe icon, and save.
        assert!(h.rt.accessibility_action(
            "ql-settings-edit-name",
            Action::SetValue,
            Some(ActionData::Value("Docs.rs".into())),
        ));
        assert!(h.rt.accessibility_action(
            "ql-settings-edit-url",
            Action::SetValue,
            Some(ActionData::Value(
                "https://docs.rs/{argument name=\"crate\"}".into()
            )),
        ));
        assert!(h.rt.accessibility_action(
            "ql-settings-edit-alias",
            Action::SetValue,
            Some(ActionData::Value("drs".into())),
        ));
        h.frame();
        h.click("ql-settings-edit-icon-globe");
        h.click("ql-settings-edit-save");
        assert!(!h.has_key("ql-settings-editor-card"));
        assert_eq!(h.rt.state.quicklinks.lock().len(), initial_len + 1);

        let (idx, created_id) = {
            let store = h.rt.state.quicklinks.lock();
            let pos = store
                .items()
                .iter()
                .position(|q| q.name == "Docs.rs")
                .expect("created quicklink");
            let q = &store.items()[pos];
            assert_eq!(q.alias, "drs");
            assert_eq!(q.icon, QuicklinkIcon::Globe);
            (pos, q.id.clone())
        };

        // Edit the created quicklink.
        h.click(&format!("ql-settings-edit-{idx}"));
        assert!(h.has_key("ql-settings-editor-card"));
        assert_eq!(
            h.rt.state
                .ql_ui
                .editing
                .as_ref()
                .and_then(|ed| ed.editing_id.as_deref()),
            Some(created_id.as_str())
        );
        assert!(h.rt.accessibility_action(
            "ql-settings-edit-name",
            Action::SetValue,
            Some(ActionData::Value("Docs.rs Search".into())),
        ));
        h.frame();
        h.click("ql-settings-edit-save");
        assert!(!h.has_key("ql-settings-editor-card"));
        assert_eq!(
            h.rt.state
                .quicklinks
                .lock()
                .get_by_id(&created_id)
                .expect("updated quicklink")
                .name,
            "Docs.rs Search"
        );

        // Open edit on the same row and delete it; editor should close cleanly.
        let del_idx =
            h.rt.state
                .quicklinks
                .lock()
                .items()
                .iter()
                .position(|q| q.id == created_id)
                .expect("quicklink index");
        h.click(&format!("ql-settings-edit-{del_idx}"));
        assert!(h.rt.state.ql_ui.editing.is_some());
        h.click(&format!("ql-settings-delete-{del_idx}"));
        assert!(h.rt.state.ql_ui.editing.is_none());
        assert_eq!(h.rt.state.quicklinks.lock().len(), initial_len);
        assert!(
            h.rt.state
                .quicklinks
                .lock()
                .get_by_id(&created_id)
                .is_none()
        );
    }

    #[test]
    fn caffeinate_settings_controls_persist_and_toggle_session() {
        use launch_core::CaffeinateDuration;

        let mut h = Harness::new("caffeinate");
        h.open_section(SettingsSection::Caffeinate);
        assert!(h.has_key("shortcut-caffeinate"));
        assert!(h.has_key("dropdown-caff-duration"));
        assert!(h.has_key("caff-settings-toggle"));
        assert_eq!(
            h.rt.state.prefs.caffeinate_default_duration,
            CaffeinateDuration::Indefinite
        );
        assert!(h.rt.state.prefs.caffeinate_keep_display_awake);
        assert_eq!(h.toggled("toggle-caff-display"), Some(Toggled::True));
        assert_eq!(h.toggled("toggle-caff-battery"), Some(Toggled::False));

        // Open default duration dropdown and select 1 hour (index 3 in CaffeinateDuration::ALL).
        h.click("dropdown-caff-duration");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::CaffeinateDuration)
        );
        h.click("menu-caff-duration-opt-3");
        assert_eq!(h.rt.state.ui.open_dropdown, None);
        assert_eq!(
            h.rt.state.prefs.caffeinate_default_duration,
            CaffeinateDuration::Hours1
        );
        assert_eq!(
            h.saved().caffeinate_default_duration,
            CaffeinateDuration::Hours1
        );

        // Start a session with the configured default duration and keep_display_awake=true.
        assert!(!h.rt.state.caffeine.state().active);
        h.click("caff-settings-toggle");
        let started = h.rt.state.caffeine.state();
        assert!(started.active);
        assert_eq!(started.mode, crate::caffeinate::CaffeinateMode::Timed);
        assert!(started.keep_display);

        // Toggle keep_display_awake off; persists and updates the active caffeine session.
        h.click("toggle-caff-display");
        assert!(!h.rt.state.prefs.caffeinate_keep_display_awake);
        assert_eq!(h.toggled("toggle-caff-display"), Some(Toggled::False));
        assert!(!h.saved().caffeinate_keep_display_awake);
        let updated = h.rt.state.caffeine.state();
        assert!(updated.active);
        assert!(!updated.keep_display);

        // Disabled battery safeguard toggle stays off and ignores clicks.
        let before = h.rt.state.prefs.clone();
        let _ =
            h.rt.accessibility_action("toggle-caff-battery", Action::Click, None);
        h.frame();
        assert_eq!(h.toggled("toggle-caff-battery"), Some(Toggled::False));
        assert_eq!(h.rt.state.prefs, before);

        // Stop the active session.
        h.click("caff-settings-toggle");
        assert!(!h.rt.state.caffeine.state().active);
    }

    #[test]
    fn caffeinate_sidebar_search_and_shortcut_collision() {
        let caff_hits = search_settings("caffeinate");
        let caff_hit = caff_hits
            .iter()
            .find(|hit| hit.section == SettingsSection::Caffeinate)
            .expect("caffeinate search finds Caffeinate section");
        assert!(caff_hit.rows.contains(&(
            "Toggle Caffeinate hotkey".to_owned(),
            "row-toggle-caffeinate-hotkey".to_owned(),
        )));

        let battery_hits = search_settings("battery");
        let battery_hit = battery_hits
            .iter()
            .find(|hit| hit.section == SettingsSection::Caffeinate)
            .expect("battery search finds Caffeinate section");
        assert!(battery_hit.rows.contains(&(
            "Stop when battery below 20%".to_owned(),
            "row-stop-when-battery-below-20".to_owned(),
        )));

        let mut h = Harness::new("caff-collision");
        let st = &mut h.rt.state;
        let caff_sc: Shortcut = "cmd+shift+c".parse().expect("caffeinate accel");
        st.prefs.caffeinate_shortcut = caff_sc.to_string();

        let err =
            check_shortcut_collision(st, ShortcutSlot::App(AppShortcutSlot::Launcher), &caff_sc)
                .expect_err("caffeinate shortcut collides with launcher");
        assert!(err.contains("Toggle Caffeinate"), "{err}");
        assert!(
            check_shortcut_collision(st, ShortcutSlot::Command("builtin:clipboard"), &caff_sc)
                .is_err()
        );
        assert!(
            check_shortcut_collision(st, ShortcutSlot::App(AppShortcutSlot::Caffeinate), &caff_sc)
                .is_ok()
        );

        let launcher_sc: Shortcut = st.prefs.launcher_shortcut.parse().expect("launcher accel");
        assert!(
            check_shortcut_collision(
                st,
                ShortcutSlot::App(AppShortcutSlot::Caffeinate),
                &launcher_sc,
            )
            .is_err()
        );
    }

    #[test]
    fn raycast_importer_search_and_json_import() {
        let hits = search_settings("raycast");
        assert!(
            hits.iter()
                .any(|hit| hit.section == SettingsSection::Advanced),
            "expected 'raycast' search query to hit Advanced settings"
        );

        let mut h = Harness::new("raycast-import");
        h.open_section(SettingsSection::Advanced);
        assert!(h.has_key("adv-raycast-choose"));

        let json_bytes = br#"{
            "builtin_command_hotkey": {
                "builtin_package_clipboardHistory": {
                    "hotkey": "Command-Shift-B"
                }
            },
            "builtInExportedData": {
                "snippets": [
                    {
                        "name": "Raycast Greeting",
                        "keyword": ";rcgreet",
                        "text": "Hello {cursor}"
                    }
                ],
                "quicklinks": [
                    {
                        "name": "Raycast Docs",
                        "link": "https://manual.raycast.com/?q={argument name=\"query\"}"
                    }
                ],
                "notes": [
                    {
                        "title": "Imported Note",
                        "content": "Captured from Raycast"
                    }
                ]
            }
        }"#;
        // A non-JSON file (e.g. an encrypted .rayconfig) is rejected with an error.
        let bad_path = h.dir.join("sample.rayconfig");
        std::fs::write(&bad_path, [0xe8u8; 64]).expect("write bad file");
        h.rt.update(move |st, tx| start_raycast_import_from_path(st, bad_path, tx));
        h.frame();
        assert!(
            matches!(h.rt.state.ui.raycast_import_status, Some((_, true))),
            "expected error status for non-JSON file, got {:?}",
            h.rt.state.ui.raycast_import_status
        );

        let cfg_path = h.dir.join("sample.json");
        std::fs::write(&cfg_path, json_bytes).expect("write json export");
        h.rt.update(move |st, tx| start_raycast_import_from_path(st, cfg_path, tx));
        h.frame();

        assert!(
            matches!(
                &h.rt.state.ui.raycast_import_status,
                Some((msg, false)) if msg.contains("Imported")
            ),
            "expected Imported success status, got {:?}",
            h.rt.state.ui.raycast_import_status
        );
        assert!(
            h.rt.state
                .snippet_store
                .lock()
                .unwrap()
                .items()
                .iter()
                .any(|s| s.keyword == ";rcgreet")
        );
        assert!(
            h.rt.state
                .quicklinks
                .lock()
                .items()
                .iter()
                .any(|q| q.name == "Raycast Docs")
        );
        assert_eq!(h.saved().clipboard_shortcut, "shift+super+b");
    }

    #[test]
    fn icon_theme_control_updates_and_persists() {
        let mut h = Harness::new("icon-theme");
        h.open_section(SettingsSection::Themes);
        assert_eq!(h.rt.state.prefs.icon_theme, IconTheme::Colourful);

        h.click("seg-icon-theme-1");
        assert_eq!(h.rt.state.prefs.icon_theme, IconTheme::Tinted);
        assert_eq!(h.saved().icon_theme, IconTheme::Tinted);

        h.click("seg-icon-theme-2");
        assert_eq!(h.rt.state.prefs.icon_theme, IconTheme::Accent);

        h.click("seg-icon-theme-3");
        assert_eq!(h.rt.state.prefs.icon_theme, IconTheme::Mono);
        assert_eq!(h.saved().icon_theme, IconTheme::Mono);
    }

    #[test]
    fn notch_position_alignment_and_without_notch_controls_persist() {
        use launch_core::{NotchAlignment, NotchPosition, NotchWithoutNotch};

        let mut h = Harness::new("notch-edge");
        h.open_section(SettingsSection::Notch);

        h.click("notch-position-1");
        h.click("notch-alignment-0");
        if !cfg!(target_os = "windows") {
            h.click("notch-without-0");
        } else {
            assert!(!h.has_key("notch-without-0"));
        }

        let saved = h.saved().notch;
        assert_eq!(h.rt.state.prefs.notch.position, NotchPosition::Left);
        assert_eq!(saved.position, NotchPosition::Left);
        assert_eq!(saved.alignment, NotchAlignment::Start);
        if !cfg!(target_os = "windows") {
            assert_eq!(saved.without_notch, NotchWithoutNotch::EdgeBar);
        }
    }

    #[test]
    fn notch_color_variant_persists_and_is_searchable() {
        use launch_core::NotchColorVariant;

        let mut h = Harness::new("notch-color-variant");
        h.open_section(SettingsSection::Notch);
        assert_eq!(
            h.rt.state.prefs.notch.color_variant,
            NotchColorVariant::Black
        );

        for (idx, expected) in [
            (1, NotchColorVariant::Theme),
            (2, NotchColorVariant::Tinted),
            (3, NotchColorVariant::Accent),
            (0, NotchColorVariant::Black),
        ] {
            h.click(&format!("notch-color-variant-{idx}"));
            assert_eq!(h.rt.state.prefs.notch.color_variant, expected);
            assert_eq!(h.saved().notch.color_variant, expected);
        }

        let hits = search_settings("colour variant");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].section, SettingsSection::Notch);
        assert_eq!(hits[0].rows[0].1, "row-colour-variant");
    }

    #[test]
    fn multi_file_raycast_import_and_drop_files() {
        let mut h = Harness::new("multi-drop");
        let ql_path = h.dir.join("quicklinks.json");
        let snip_path = h.dir.join("snippets.json");
        std::fs::write(
            &ql_path,
            r#"[{"name":"Google Arg","link":"https://google.com/search?q={argument}"}]"#,
        )
        .expect("write quicklinks json");
        std::fs::write(
            &snip_path,
            r#"[{"name":"Drop Snippet","keyword":"!drop","text":"hello world"}]"#,
        )
        .expect("write snippets json");

        // Multi-file import via Snippets import path.
        h.open_section(SettingsSection::Snippets);
        assert!(h.has_key("snip-raycast-choose"));
        let ql_arg = ql_path.clone();
        let snip_arg = snip_path.clone();
        h.rt.update(move |st, tx| {
            start_raycast_import_from_paths(st, vec![ql_arg, snip_arg], tx);
        });
        h.frame();
        assert!(
            matches!(
                &h.rt.state.ui.raycast_import_status,
                Some((msg, false)) if msg.contains("Imported")
            ),
            "expected multi-file success status, got {:?}",
            h.rt.state.ui.raycast_import_status
        );
        assert!(
            h.rt.state
                .quicklinks
                .lock()
                .items()
                .iter()
                .any(|q| q.name == "Google Arg"
                    && q.url_template == "https://google.com/search?q={argument name=\"query\"}")
        );
        assert!(
            h.rt.state
                .snippet_store
                .lock()
                .unwrap()
                .items()
                .iter()
                .any(|s| s.keyword == "!drop")
        );

        // Drag-and-drop onto General switches to Advanced and runs the importer cleanly.
        let ql2 = h.dir.join("quicklinks2.json");
        std::fs::write(
            &ql2,
            r#"[{"name":"Dropped Link","link":"https://example.com/{arg}"}]"#,
        )
        .expect("write dropped quicklinks json");
        h.open_section(SettingsSection::General);
        h.rt.drop_files(vec![ql2], None);
        h.t += 0.016;
        h.rt.frame(h.t);
        h.frame();
        assert_eq!(h.rt.state.ui.section, SettingsSection::Advanced);
        assert!(
            h.rt.state
                .quicklinks
                .lock()
                .items()
                .iter()
                .any(|q| q.name == "Dropped Link")
        );
        assert!(matches!(
            h.rt.state.ui.raycast_import_status,
            Some((_, false))
        ));
    }

    #[test]
    fn notes_and_notch_shortcut_recording_persistence_and_collisions() {
        let mut h = Harness::new("notes-notch-shortcuts");
        let notes_app = crate::notes_view::build_notes_app();
        let notes_store = Arc::new(Mutex::new(launch_notes::NoteStore::open(h.dir.clone())));
        let notes_link = crate::notes_view::NotesLink {
            store: Arc::clone(&notes_store),
            handle: notes_app.handle(),
            shortcut_id: Arc::new(Mutex::new(None)),
        };
        let initial_notes = notes_link.settings().shortcut;
        h.rt.state.notes_recorder = ShortcutRecorderModel::from_accel(&initial_notes);
        h.rt.state.notes = Some(notes_link);
        h.frame();

        h.open_section(SettingsSection::Notes);
        assert!(h.has_key("shortcut-notes"));

        let record_ctrl_shift_n = |h: &mut Harness| {
            let (x, y) = h.rt.find("shortcut-notes").expect("shortcut-notes bounds");
            h.rt.pointer_down(x, y);
            h.rt.pointer_up(x, y);
            h.frame();
            assert!(h.rt.state.notes_recorder.recording);

            let ctrl_shift = Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            };
            h.rt.physical_input(PhysicalInput::Key {
                key: PhysicalKeyCode::KeyN,
                mods: ctrl_shift,
                consumed_mods: Mods::default(),
                pressed: true,
                repeat: false,
                text: None,
            });
            h.frame();
            h.rt.physical_input(PhysicalInput::Key {
                key: PhysicalKeyCode::KeyN,
                mods: ctrl_shift,
                consumed_mods: Mods::default(),
                pressed: false,
                repeat: false,
                text: None,
            });
            h.frame();
        };

        // Record Ctrl+Shift+N and verify it persists to notes.json.
        record_ctrl_shift_n(&mut h);
        assert!(!h.rt.state.notes_recorder.recording);
        assert!(h.rt.state.notes_recorder.error.is_none());
        assert_eq!(h.rt.state.notes_recorder.canonical(), "ctrl+shift+n");
        assert_eq!(
            launch_notes::NoteStore::open(h.dir.clone())
                .settings()
                .shortcut,
            "ctrl+shift+n"
        );

        // Re-recording the exact same chord (both registered and unregistered) succeeds directly
        // without switching to another key first.
        record_ctrl_shift_n(&mut h);
        assert!(!h.rt.state.notes_recorder.recording);
        assert!(h.rt.state.notes_recorder.error.is_none());
        assert_eq!(h.rt.state.notes_recorder.canonical(), "ctrl+shift+n");

        h.rt.state.notes_recorder.unregistered = true;
        h.rt.state.notes_recorder.error = Some("stale error".to_owned());
        h.frame();
        record_ctrl_shift_n(&mut h);
        assert!(!h.rt.state.notes_recorder.recording);
        assert!(!h.rt.state.notes_recorder.unregistered);
        assert!(h.rt.state.notes_recorder.error.is_none());
        assert_eq!(h.rt.state.notes_recorder.canonical(), "ctrl+shift+n");

        // Collision checks cover Notes and Virtual Notch across slots.
        let notes_sc: Shortcut = "ctrl+shift+n".parse().expect("notes accel");
        let notch_sc: Shortcut =
            h.rt.state
                .prefs
                .notch
                .shortcut
                .parse()
                .expect("notch accel");
        let launcher_sc: Shortcut =
            h.rt.state
                .prefs
                .launcher_shortcut
                .parse()
                .expect("launcher accel");

        let err = check_shortcut_collision(
            &h.rt.state,
            ShortcutSlot::App(AppShortcutSlot::Launcher),
            &notes_sc,
        )
        .expect_err("notes shortcut collides with launcher");
        assert!(err.contains("Notes"), "{err}");
        assert!(check_shortcut_collision(&h.rt.state, ShortcutSlot::Notch, &notes_sc).is_err());
        assert!(
            check_shortcut_collision(
                &h.rt.state,
                ShortcutSlot::Command("builtin:clipboard"),
                &notes_sc,
            )
            .is_err()
        );
        assert!(check_shortcut_collision(&h.rt.state, ShortcutSlot::Notes, &notes_sc).is_ok());

        let err = check_shortcut_collision(&h.rt.state, ShortcutSlot::Notes, &notch_sc)
            .expect_err("notch shortcut collides with notes");
        assert!(err.contains("Virtual Notch"), "{err}");
        assert!(
            check_shortcut_collision(
                &h.rt.state,
                ShortcutSlot::App(AppShortcutSlot::Launcher),
                &notch_sc,
            )
            .is_err()
        );
        assert!(check_shortcut_collision(&h.rt.state, ShortcutSlot::Notch, &notch_sc).is_ok());

        assert!(check_shortcut_collision(&h.rt.state, ShortcutSlot::Notes, &launcher_sc).is_err());

        // Recording a colliding shortcut in the Notes recorder rejects it and preserves disk state.
        h.rt.state.prefs.launcher_shortcut = "alt+space".to_owned();
        let (x, y) = h.rt.find("shortcut-notes").expect("shortcut-notes bounds");
        h.rt.pointer_down(x, y);
        h.rt.pointer_up(x, y);
        h.frame();
        let alt_mods = Mods {
            alt: true,
            ..Mods::default()
        };
        h.rt.physical_input(PhysicalInput::Key {
            key: PhysicalKeyCode::Space,
            mods: alt_mods,
            consumed_mods: Mods::default(),
            pressed: true,
            repeat: false,
            text: None,
        });
        h.frame();
        assert!(h.rt.state.notes_recorder.recording);
        assert!(h.rt.state.notes_recorder.error.is_some());
        assert_eq!(
            launch_notes::NoteStore::open(h.dir.clone())
                .settings()
                .shortcut,
            "ctrl+shift+n"
        );
    }

    #[test]
    fn ai_section_provider_key_retention_and_search() {
        let mut h = Harness::new("ai");

        let or_hits = search_settings("openrouter");
        assert!(
            or_hits.iter().any(|hit| hit.section == SettingsSection::Ai),
            "expected `openrouter` to find Quick AI settings"
        );
        let ai_hits = search_settings("quick ai");
        assert_eq!(ai_hits[0].section, SettingsSection::Ai);

        h.open_section(SettingsSection::Ai);
        assert!(!h.rt.state.prefs.ai.enabled);

        h.click("toggle-ai-enabled");
        assert!(h.rt.state.prefs.ai.enabled);
        assert!(
            h.saved().ai.enabled,
            "ai.enabled persisted to settings.json"
        );

        h.click("toggle-ai-save-history");
        assert!(!h.rt.state.prefs.ai.save_history);
        h.click("toggle-ai-save-history");
        assert!(h.rt.state.prefs.ai.save_history);

        // Select OpenRouter via provider dropdown.
        h.click("dropdown-ai-provider");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::AiProvider)
        );
        h.click("menu-ai-provider-opt-1");
        assert_eq!(
            h.rt.state.prefs.ai.provider,
            launch_core::AiProviderPreset::OpenRouter
        );
        assert_eq!(
            h.rt.state.prefs.ai.base_url,
            launch_core::AiProviderPreset::OpenRouter.default_base_url()
        );
        assert_eq!(
            h.rt.state.prefs.ai.model,
            launch_core::AiProviderPreset::OpenRouter.default_model()
        );

        // Enter API key -> persisted in <data_dir>/ai_key with 0600 perms, absent from settings.json.
        assert!(h.rt.accessibility_action(
            "input-ai-api-key",
            Action::SetValue,
            Some(ActionData::Value("sk-secret-test-key".into())),
        ));
        h.frame();
        assert_eq!(launch_ai::load_api_key(&h.dir), "sk-secret-test-key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(h.dir.join("ai_key"))
                .expect("ai_key metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        let settings_raw =
            std::fs::read_to_string(h.dir.join("settings.json")).expect("read settings.json");
        assert!(
            !settings_raw.contains("sk-secret-test-key"),
            "API key must never be written to settings.json"
        );

        // Clear API key button wipes ai_key.
        h.click("ai-clear-key");
        assert!(!launch_ai::has_api_key(&h.dir));
        assert!(!h.rt.state.ai_ui.key_present);

        // Seed conversations of mixed ages/pins and test 7-day retention + Clear Unpinned.
        let now = launch_ai::now_unix_secs();
        *h.rt.state.ai_store.lock().unwrap() = launch_ai::AiConversationStore::in_memory(vec![
            launch_ai::AiConversation {
                id: "old-pinned".to_owned(),
                title: "Pinned old".to_owned(),
                model: "gpt-4o-mini".to_owned(),
                pinned: true,
                turns: vec![launch_ai::AiTurn {
                    context: None,
                    prompt: "Old pinned".to_owned(),
                    response: "Kept".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now - 20 * 86_400,
                }],
                created_at_secs: now - 20 * 86_400,
                updated_at_secs: now - 20 * 86_400,
            },
            launch_ai::AiConversation {
                id: "old-unpinned".to_owned(),
                title: "Old unpinned".to_owned(),
                model: "gpt-4o-mini".to_owned(),
                pinned: false,
                turns: vec![launch_ai::AiTurn {
                    context: None,
                    prompt: "Old unpinned".to_owned(),
                    response: "Pruned".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now - 20 * 86_400,
                }],
                created_at_secs: now - 20 * 86_400,
                updated_at_secs: now - 20 * 86_400,
            },
            launch_ai::AiConversation {
                id: "recent-unpinned".to_owned(),
                title: "Recent unpinned".to_owned(),
                model: "gpt-4o-mini".to_owned(),
                pinned: false,
                turns: vec![launch_ai::AiTurn {
                    context: None,
                    prompt: "Recent".to_owned(),
                    response: "Kept for now".to_owned(),
                    model: "gpt-4o-mini".to_owned(),
                    error: None,
                    created_at_secs: now - 3_600,
                }],
                created_at_secs: now - 3_600,
                updated_at_secs: now - 3_600,
            },
        ]);
        h.frame();

        h.click("dropdown-ai-retention");
        assert_eq!(
            h.rt.state.ui.open_dropdown,
            Some(SettingsDropdown::AiRetention)
        );
        // RETENTION_OPTIONS index 1 is 7 days.
        h.click("menu-ai-retention-opt-1");
        assert_eq!(h.rt.state.prefs.ai.retention_days, 7);
        {
            let store = h.rt.state.ai_store.lock().unwrap();
            assert_eq!(store.len(), 2);
            assert!(store.get("old-pinned").is_some(), "pinned never expires");
            assert!(store.get("old-unpinned").is_none(), "old unpinned pruned");
            assert!(store.get("recent-unpinned").is_some());
        }

        h.click("ai-clear-unpinned");
        {
            let store = h.rt.state.ai_store.lock().unwrap();
            assert_eq!(store.len(), 1);
            assert_eq!(store.pinned_count(), 1);
            assert!(store.get("old-pinned").is_some());
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn snippets_section_shows_accessibility_status_and_grant_button() {
        let mut h = Harness::new("snip-access");
        h.open_section(SettingsSection::Snippets);
        assert!(!h.has_key("grant-snippet-access"));

        h.rt.state.post_access_granted = false;
        h.rt.state.expansion_status = ExpansionStatus::NeedsAccessibility;
        h.frame();

        assert!(h.has_key("grant-snippet-access"));
        let tree = h.rt.accessibility_tree();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.label() == Some("Needs Accessibility") || n.value() == Some("Needs Accessibility")
            }),
            "expected Needs Accessibility status pill in snippets settings"
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn permissions_section_lists_each_permission_and_offers_allow_all() {
        let mut h = Harness::new("permissions");
        h.open_section(SettingsSection::Permissions);
        for key in [
            "permissions-allow-all",
            "permissions-open-accessibility",
            "permissions-open-input-monitoring",
            "permissions-open-calendar",
        ] {
            assert!(h.has_key(key), "missing {key}");
        }
        assert!(h.rt.state.all_required_permissions_granted());

        h.rt.state.post_access_granted = false;
        h.frame();
        assert!(!h.rt.state.all_required_permissions_granted());
        // Headless: Allow All asks nothing of macOS and keeps the state it was given.
        h.click("permissions-allow-all");
        assert!(!h.rt.state.post_access_granted);

        let hits = search_settings("accessibility");
        assert!(
            hits.iter()
                .any(|hit| hit.section == SettingsSection::Permissions)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn clipboard_section_shows_grant_button_only_when_paste_lacks_accessibility() {
        let mut h = Harness::new("clip-access");
        h.open_section(SettingsSection::Clipboard);
        assert!(!h.has_key("grant-clipboard-access"));

        h.rt.state.post_access_granted = false;
        h.rt.state.prefs.clipboard_primary = ClipboardPrimaryAction::Paste;
        h.frame();
        assert!(h.has_key("grant-clipboard-access"));

        h.rt.state.prefs.clipboard_primary = ClipboardPrimaryAction::Copy;
        h.frame();
        assert!(!h.has_key("grant-clipboard-access"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_permissions_section_is_a_status_page_without_prompts() {
        let mut h = Harness::new("linux-status");
        h.open_section(SettingsSection::Permissions);
        for key in [
            "status-hotkey",
            "status-clipboard",
            "status-paste",
            "status-open-apps",
            "status-snippet-keywords",
            "status-calendar",
        ] {
            assert!(h.has_key(key), "missing {key}");
        }
        assert!(!h.has_key("permissions-allow-all"));
        assert!(
            search_settings("wayland")
                .iter()
                .any(|hit| hit.section == SettingsSection::Permissions)
        );
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn windows_permissions_section_is_a_status_page_without_prompts() {
        let mut h = Harness::new("windows-status");
        h.open_section(SettingsSection::Permissions);
        for key in [
            "status-clipboard",
            "status-paste",
            "status-snippet-keywords",
            "status-calendar",
        ] {
            assert!(h.has_key(key), "missing {key}");
        }
        assert!(!h.has_key("permissions-allow-all"));
        assert!(
            search_settings("windows")
                .iter()
                .any(|hit| hit.section == SettingsSection::Permissions)
        );
    }

    #[test]
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    fn linux_snippets_and_clipboard_never_ask_for_access() {
        let mut h = Harness::new("linux-no-grant");
        h.rt.state.post_access_granted = false;
        h.rt.state.input_access_granted = false;
        h.rt.state.prefs.clipboard_primary = ClipboardPrimaryAction::Paste;
        h.open_section(SettingsSection::Snippets);
        assert!(!h.has_key("grant-snippet-access"));
        // Hyprland can match keywords, once the user turns it on.
        #[cfg(target_os = "linux")]
        {
            assert!(!h.rt.state.prefs.hyprland_key_watch);
            h.click("toggle-hyprland-key-watch");
            assert!(h.saved().hyprland_key_watch);
        }
        #[cfg(target_os = "windows")]
        {
            let tree = h.rt.accessibility_tree();
            assert!(
                tree.nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some("Unavailable")
                        || n.value() == Some("Unavailable")),
                "keyword expansion should read as unavailable"
            );
        }
        h.open_section(SettingsSection::Clipboard);
        assert!(!h.has_key("grant-clipboard-access"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_hyprland_and_hyprsunset_settings_render_and_persist() {
        let mut h = Harness::new("linux-hypr-settings");

        h.open_section(SettingsSection::Notch);
        assert!(h.has_key("toggle-notch-hyprsunset-brightness"));
        assert!(!h.rt.state.prefs.notch.hyprsunset_brightness);
        h.click("toggle-notch-hyprsunset-brightness");
        assert!(h.rt.state.prefs.notch.hyprsunset_brightness);
        assert!(h.saved().notch.hyprsunset_brightness);
        assert!(
            search_settings("hyprsunset")
                .iter()
                .any(|hit| hit.section == SettingsSection::Notch)
        );

        h.open_section(SettingsSection::Commands);
        assert!(h.has_key("commands-hyprland-card"));

        h.open_section(SettingsSection::Themes);
        assert!(h.has_key("themes-wallpaper-choose"));

        h.open_section(SettingsSection::General);
        h.click("toggle-hyprland-hotkeys");
        assert!(!h.saved().hyprland_hotkeys);
    }
}
