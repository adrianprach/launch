pub mod ai;
pub mod notch;
pub mod raycast_import;
pub mod release;
pub mod sleep_schedule;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod theme_file;

/// What user-facing text calls the machine: "Mac" on macOS, "computer" elsewhere
/// ("Keep Mac awake", "Nothing leaves this computer").
pub const DEVICE: &str = if cfg!(target_os = "macos") {
    "Mac"
} else {
    "computer"
};

pub use ai::{
    AiPreset, AiProviderPreset, AiSettings, DEFAULT_AI_RETENTION_DAYS, DEFAULT_AI_SYSTEM_PROMPT,
    MAX_AI_PRESETS, default_ai_presets,
};
pub use notch::{
    DEFAULT_NIGHT_LIGHT_KELVIN, DEFAULT_NOTCH_SHORTCUT, NOTCH_TILES, NOTCH_WIDGETS, NotchAlignment,
    NotchColorVariant, NotchDisplays, NotchItem, NotchOpenOn, NotchPosition, NotchSettings,
    NotchTile, NotchWidget, NotchWithoutNotch,
};
pub use release::{LAUNCH_LATEST_RELEASE_API, LAUNCH_RELEASES_URL};
pub use sleep_schedule::{
    KNOWN_BROWSERS, KnownBrowser, MAX_RUN_FIRST_CHARS, MAX_SLEEP_ROUTINES, RoutineAction,
    SleepRoutine, next_routine_id, parse_routine_time, routine_targets_app,
    sanitized_sleep_routines,
};
pub mod xdg;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    pub const NIGHT_CITY: &'static str = "NightCity";
    pub const ROSE_PINE: &'static str = "RosePine";
    pub const CATPPUCCIN_MOCHA: &'static str = "CatppuccinMocha";
    /// Hyprland's cyan-to-green border on near-black.
    pub const HYPR_AURORA: &'static str = "HyprAurora";
    /// The Orchis Dark GTK theme's black and blue.
    pub const ORCHIS_DARK: &'static str = "OrchisDark";
    /// Follows the desktop's theme (Omarchy, pywal, terminal colours, Hyprland's border); Linux.
    pub const DESKTOP: &'static str = "Desktop";
    pub const BUNDLED: [&'static str; 9] = [
        Self::TOKYO_NIGHT,
        Self::ADVENTURE,
        Self::GRAPHITE,
        Self::LIGHT,
        Self::NIGHT_CITY,
        Self::ROSE_PINE,
        Self::CATPPUCCIN_MOCHA,
        Self::HYPR_AURORA,
        Self::ORCHIS_DARK,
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

    pub fn night_city() -> Self {
        Self(Self::NIGHT_CITY.to_owned())
    }

    pub fn desktop() -> Self {
        Self(Self::DESKTOP.to_owned())
    }

    /// "Desktop" (first source found) or "Desktop:<source>" (one source, e.g. `Desktop:gtk`).
    pub fn is_desktop(&self) -> bool {
        let prefix = self.0.get(..Self::DESKTOP.len()).unwrap_or("");
        prefix.eq_ignore_ascii_case(Self::DESKTOP)
            && matches!(
                self.0.as_bytes().get(Self::DESKTOP.len()),
                None | Some(b':')
            )
    }

    /// The source key of a "Desktop:<source>" theme; `None` for plain "Desktop" and others.
    pub fn desktop_source(&self) -> Option<&str> {
        if !self.is_desktop() {
            return None;
        }
        self.0
            .get(Self::DESKTOP.len() + 1..)
            .filter(|k| !k.is_empty())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn display_name(&self) -> &str {
        match self.0.as_str() {
            Self::TOKYO_NIGHT => "Tokyo Night",
            Self::NIGHT_CITY => "Night City",
            Self::ROSE_PINE => "Rosé Pine",
            Self::CATPPUCCIN_MOCHA => "Catppuccin Mocha",
            Self::HYPR_AURORA => "Hypr Aurora",
            Self::ORCHIS_DARK => "Orchis Dark",
            other => other,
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
            "nightcity" | "night city" | "night-city" => Some((Self::night_city(), false)),
            "desktop" => Some((Self::desktop(), false)),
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

/// Visual colour styling applied to command, sidebar, and list icon tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IconTheme {
    #[default]
    Colourful,
    Tinted,
    Accent,
    Mono,
}

impl IconTheme {
    pub const ALL: [IconTheme; 4] = [Self::Colourful, Self::Tinted, Self::Accent, Self::Mono];

    pub const fn id(&self) -> &'static str {
        match self {
            IconTheme::Colourful => "colourful",
            IconTheme::Tinted => "tinted",
            IconTheme::Accent => "accent",
            IconTheme::Mono => "mono",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "colourful" | "colorful" => Some(IconTheme::Colourful),
            "tinted" => Some(IconTheme::Tinted),
            "accent" => Some(IconTheme::Accent),
            "mono" | "monochrome" => Some(IconTheme::Mono),
            _ => None,
        }
    }

    pub const fn label(&self) -> &'static str {
        match self {
            IconTheme::Colourful => "Colourful",
            IconTheme::Tinted => "Tinted",
            IconTheme::Accent => "Accent",
            IconTheme::Mono => "Mono",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemCommand {
    LogOut,
    Restart,
    ShutDown,
    Sleep,
    ScreenSaver,
    EmptyTrash,
    QuitAllApps,
    HideAllApps,
    /// Lock the screen (Linux: through logind or hyprlock; Windows: `LockWorkStation`).
    LockScreen,
}

impl SystemCommand {
    /// Offers ⇧↵ ("… Immediately"). Same set as [`Self::ends_session`].
    pub const fn supports_immediate(self) -> bool {
        self.ends_session()
    }

    /// Ends the session or turns the machine off. macOS asks first itself; on Linux and
    /// Windows Launch asks for a second ↵ instead.
    pub const fn ends_session(self) -> bool {
        matches!(self, Self::LogOut | Self::Restart | Self::ShutDown)
    }

    /// Linux (and Windows, which doesn't ask either) asks for a second ↵ before running it:
    /// the session-ending commands, and Quit All Apps (it closes every window at once).
    pub const fn confirms_on_linux(self) -> bool {
        self.ends_session() || matches!(self, Self::QuitAllApps)
    }

    pub const fn primary_label(self) -> &'static str {
        match self {
            Self::LogOut => "Log Out…",
            Self::Restart => "Restart…",
            Self::ShutDown => "Shut Down…",
            Self::Sleep => "Sleep",
            Self::ScreenSaver => "Start Screen Saver",
            Self::EmptyTrash if cfg!(target_os = "windows") => "Empty Recycle Bin",
            Self::EmptyTrash => "Empty Trash",
            Self::QuitAllApps => "Quit All Apps",
            Self::HideAllApps => "Hide All Apps",
            Self::LockScreen => "Lock Screen",
        }
    }

    pub const fn immediate_label(self) -> Option<&'static str> {
        match self {
            Self::LogOut => Some("Log Out Immediately"),
            Self::Restart => Some("Restart Immediately"),
            Self::ShutDown => Some("Shut Down Immediately"),
            _ => None,
        }
    }
}

/// Hyprland commands (Linux): open a list screen or run a quick compositor action.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HyprCommand {
    SwitchWindows,
    KeyBindings,
    Workspaces,
    WindowActions,
    KeyboardLayouts,
    Wallpapers,
    NextWallpaper,
    Settings,
    ConfigErrors,
    ToggleScratchpad,
    FocusWorkspace(u32),
    ReloadConfig,
    ToggleGaps,
    ToggleAnimations,
    ToggleNightLight { kelvin: u32 },
}

impl HyprCommand {
    pub const fn primary_label(self) -> &'static str {
        match self {
            Self::SwitchWindows => "Switch Windows",
            Self::KeyBindings => "Show Bindings",
            Self::Workspaces => "Show Workspaces",
            Self::WindowActions => "Window Actions",
            Self::KeyboardLayouts => "Switch Layout",
            Self::Wallpapers => "Choose Wallpaper",
            Self::NextWallpaper => "Next Wallpaper",
            Self::Settings => "Change Settings",
            Self::ConfigErrors => "Show Config",
            Self::ToggleScratchpad => "Toggle Scratchpad",
            Self::FocusWorkspace(_) => "Go to Workspace",
            Self::ReloadConfig => "Reload Config",
            Self::ToggleGaps => "Toggle Gaps",
            Self::ToggleAnimations => "Toggle Animations",
            Self::ToggleNightLight { .. } => "Toggle Night Light",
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
    QuitLaunch,
    /// Install the newer Launch the update check found, or open its page.
    UpdateLaunch,
    ImportFromRaycast,
    SetTheme(ThemeRef),
    CycleTheme,
    OpenClipboardHistory,
    OpenSnippets,
    CreateSnippet,
    RunSnippet(String),
    OpenNotes,
    CreateNote,
    SearchNotes,
    /// Open a quicklink by id (prompting inline for `{argument}` values first).
    OpenQuicklink(String),
    CreateQuicklink,
    SearchQuicklinks,
    /// Open a macOS System Settings pane by its `x-apple.systempreferences:` link.
    OpenSystemSetting(String),
    /// Replace the root query with this text (completing a `!bang`).
    CompleteQuery(String),
    /// Toggle Caffeinate with the default duration.
    ToggleCaffeinate,
    /// Show the Caffeinate duration choices.
    CaffeinateMenu,
    /// Keep the Mac awake for this many minutes, or indefinitely for `None`.
    CaffeinateFor(Option<u32>),
    /// Keep the Mac awake until this Unix time (seconds).
    CaffeinateUntil(i64),
    Decaffeinate,
    /// Show the running apps to quit or force quit.
    KillProcess,
    /// Show running apps with live CPU and memory use.
    SystemMonitor,
    /// Show listening ports, port forwards and connections.
    OpenPorts,
    /// Show the connected displays' brightness and colour settings.
    Displays,
    /// Open Spaces (macOS, yabai): desktops and their windows.
    Spaces,
    /// Open the dictionary screen.
    Define,
    /// Open My Schedule (Calendar.app events for the next week).
    MySchedule,
    /// Open the Sleep Schedule screen (bedtime routines).
    SleepSchedule,
    /// One-off sleep timer: run the bedtime steps in this many minutes.
    SleepTimerIn(u32),
    /// One-off sleep timer: run the bedtime steps at this Unix time (seconds).
    SleepTimerAt(i64),
    /// Cancel the sleep timer.
    CancelSleepTimer,
    /// Open the Emoji & Symbols picker.
    SearchEmoji,
    /// Open Calculator History (past calculator answers).
    CalculatorHistory,
    /// Open Quick AI chat.
    QuickAi,
    /// Browse saved Quick AI conversations.
    SearchAiChats,
    /// Ask for every macOS permission Launch needs and open Settings → Permissions.
    SetUpPermissions,
    /// Look for newly installed or removed apps again.
    RescanApps,
    SystemCommand(SystemCommand),
    Hypr(HyprCommand),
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
    /// A dictionary entry (`define serendipity`).
    Definition,
    /// A currency conversion typed while currency conversion is off: Enter opens Settings.
    CurrencyOff,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeekStart {
    #[default]
    Monday,
    Sunday,
}

impl WeekStart {
    pub const fn id(&self) -> &'static str {
        match self {
            WeekStart::Monday => "monday",
            WeekStart::Sunday => "sunday",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "monday" | "mon" => Some(WeekStart::Monday),
            "sunday" | "sun" => Some(WeekStart::Sunday),
            _ => None,
        }
    }
}

/// Compact 7-column month preview attached to date/calendar answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarPreview {
    pub year: i16,
    pub month: i8,
    pub month_label: String,
    /// Weekday offset of day 1 of `month`, where Monday = 0 .. Sunday = 6.
    pub first_weekday_mon0: u8,
    pub week_start: WeekStart,
    pub days_in_month: u8,
    pub today_day: Option<u8>,
    pub highlight_start: Option<u8>,
    pub highlight_end: Option<u8>,
    pub week_numbers: Vec<i8>,
}

impl CalendarPreview {
    pub fn first_weekday_col0(&self) -> u8 {
        match self.week_start {
            WeekStart::Monday => self.first_weekday_mon0,
            WeekStart::Sunday => (self.first_weekday_mon0 + 1) % 7,
        }
    }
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
    /// The dictionary card's details, for `AnswerKind::Definition`.
    pub definition: Option<DefinitionPreview>,
    /// One clock per zone when a world-clock place spans several (`time in usa`); empty
    /// otherwise.
    pub zones: Vec<ZoneClock>,
}

/// One row of a multi-zone world clock card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneClock {
    /// "New York".
    pub place: String,
    /// "10:42 PM".
    pub time: String,
    /// "UTC−5 · 3h behind", with the weekday first when it differs from yours.
    pub detail: String,
}

/// What a dictionary answer card shows. `definition` is `None` when the dictionary had no
/// entry for `term`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionPreview {
    /// What was looked up, as typed.
    pub term: String,
    /// The entry's word (`run` for `ran`).
    pub headword: String,
    pub pronunciation: Option<String>,
    pub part_of_speech: Option<String>,
    pub definition: Option<String>,
    pub example: Option<String>,
    /// Further senses in the full entry.
    pub more: usize,
    /// With no entry: close spellings the dictionary does have ("receive" for "recieve").
    pub suggestions: Vec<String>,
}

pub trait SyncSearchProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn search(&self, query: &str) -> Vec<SearchItem>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextScale {
    #[default]
    Default,
    Large,
}

impl TextScale {
    pub const fn id(&self) -> &'static str {
        match self {
            TextScale::Default => "default",
            TextScale::Large => "large",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(TextScale::Default),
            "large" => Some(TextScale::Large),
            _ => None,
        }
    }

    pub const fn factor(self) -> f32 {
        match self {
            TextScale::Default => 1.0,
            TextScale::Large => 1.15,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Default,
    Compact,
}

impl WindowMode {
    pub const fn id(&self) -> &'static str {
        match self {
            WindowMode::Default => "default",
            WindowMode::Compact => "compact",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Some(WindowMode::Default),
            "compact" => Some(WindowMode::Compact),
            _ => None,
        }
    }
}

/// How the launcher list looks. `Minimal` is the dense single list of walker / wofi / fuzzel:
/// tight rows, no subtitles, section headers or footer, a small radius and an accent border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherStyle {
    #[default]
    Standard,
    Minimal,
}

impl LauncherStyle {
    pub const fn id(&self) -> &'static str {
        match self {
            LauncherStyle::Standard => "standard",
            LauncherStyle::Minimal => "minimal",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "standard" => Some(LauncherStyle::Standard),
            "minimal" => Some(LauncherStyle::Minimal),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowPosition {
    #[default]
    Cursor,
    Center,
    Top,
}

impl WindowPosition {
    pub const fn id(&self) -> &'static str {
        match self {
            WindowPosition::Cursor => "cursor",
            WindowPosition::Center => "center",
            WindowPosition::Top => "top",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cursor" => Some(WindowPosition::Cursor),
            "center" => Some(WindowPosition::Center),
            "top" => Some(WindowPosition::Top),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NavStyle {
    #[default]
    Arrows,
    Vim,
}

impl NavStyle {
    pub const fn id(&self) -> &'static str {
        match self {
            NavStyle::Arrows => "arrows",
            NavStyle::Vim => "vim",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "arrows" => Some(NavStyle::Arrows),
            "vim" => Some(NavStyle::Vim),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardPrimaryAction {
    #[default]
    Copy,
    Paste,
}

impl ClipboardPrimaryAction {
    pub const fn id(&self) -> &'static str {
        match self {
            ClipboardPrimaryAction::Copy => "copy",
            ClipboardPrimaryAction::Paste => "paste",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "copy" => Some(ClipboardPrimaryAction::Copy),
            "paste" => Some(ClipboardPrimaryAction::Paste),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnippetExpandTrigger {
    AsTyped,
    #[default]
    AfterDelimiter,
}

impl SnippetExpandTrigger {
    pub const fn id(&self) -> &'static str {
        match self {
            SnippetExpandTrigger::AsTyped => "as_typed",
            SnippetExpandTrigger::AfterDelimiter => "after_delimiter",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "as_typed" => Some(SnippetExpandTrigger::AsTyped),
            "after_delimiter" => Some(SnippetExpandTrigger::AfterDelimiter),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchSensitivity {
    Low,
    #[default]
    Medium,
    High,
}

impl SearchSensitivity {
    pub const fn id(&self) -> &'static str {
        match self {
            SearchSensitivity::Low => "low",
            SearchSensitivity::Medium => "medium",
            SearchSensitivity::High => "high",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(SearchSensitivity::Low),
            "medium" => Some(SearchSensitivity::Medium),
            "high" => Some(SearchSensitivity::High),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeFormat {
    #[default]
    H24,
    H12,
}

impl TimeFormat {
    pub const fn id(&self) -> &'static str {
        match self {
            TimeFormat::H24 => "h24",
            TimeFormat::H12 => "h12",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "h24" | "24h" => Some(TimeFormat::H24),
            "h12" | "12h" => Some(TimeFormat::H12),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaffeinateDuration {
    #[default]
    Indefinite,
    Minutes15,
    Minutes30,
    Hours1,
    Hours2,
    Hours4,
}

impl CaffeinateDuration {
    pub const ALL: [CaffeinateDuration; 6] = [
        Self::Indefinite,
        Self::Minutes15,
        Self::Minutes30,
        Self::Hours1,
        Self::Hours2,
        Self::Hours4,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Indefinite => "indefinite",
            Self::Minutes15 => "15m",
            Self::Minutes30 => "30m",
            Self::Hours1 => "1h",
            Self::Hours2 => "2h",
            Self::Hours4 => "4h",
        }
    }

    pub fn from_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "indefinite" | "indefinitely" | "forever" | "none" => Some(Self::Indefinite),
            "15m" | "15" | "15 min" | "15min" | "15 mins" | "15 minutes" | "15minutes" => {
                Some(Self::Minutes15)
            }
            "30m" | "30" | "30 min" | "30min" | "30 mins" | "30 minutes" | "30minutes" => {
                Some(Self::Minutes30)
            }
            "1h" | "1 h" | "1hr" | "1 hr" | "1 hour" | "1hour" | "60" | "60m" | "60 min"
            | "60min" | "60 minutes" => Some(Self::Hours1),
            "2h" | "2 h" | "2hr" | "2 hr" | "2 hours" | "2hours" | "120" | "120m" | "120 min"
            | "120min" => Some(Self::Hours2),
            "4h" | "4 h" | "4hr" | "4 hr" | "4 hours" | "4hours" | "240" | "240m" | "240 min"
            | "240min" => Some(Self::Hours4),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Indefinite => "Indefinitely",
            Self::Minutes15 => "15 minutes",
            Self::Minutes30 => "30 minutes",
            Self::Hours1 => "1 hour",
            Self::Hours2 => "2 hours",
            Self::Hours4 => "4 hours",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Indefinite => "Indefinite",
            Self::Minutes15 => "15 min",
            Self::Minutes30 => "30 min",
            Self::Hours1 => "1 h",
            Self::Hours2 => "2 h",
            Self::Hours4 => "4 h",
        }
    }

    pub const fn minutes(self) -> Option<u32> {
        match self {
            Self::Indefinite => None,
            Self::Minutes15 => Some(15),
            Self::Minutes30 => Some(30),
            Self::Hours1 => Some(60),
            Self::Hours2 => Some(120),
            Self::Hours4 => Some(240),
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CommandPref {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub hotkey: String,
}

impl Default for CommandPref {
    fn default() -> Self {
        Self {
            enabled: true,
            alias: String::new(),
            hotkey: String::new(),
        }
    }
}

pub fn default_clipboard_blacklist() -> Vec<String> {
    if cfg!(target_os = "windows") {
        vec![
            "1Password.exe".to_owned(),
            "Bitwarden.exe".to_owned(),
            "KeePassXC.exe".to_owned(),
            "KeePass.exe".to_owned(),
        ]
    } else if cfg!(target_os = "linux") {
        // Desktop-file IDs (or window classes, for apps without one), in any case.
        vec![
            "org.keepassxc.KeePassXC".to_owned(),
            "1Password".to_owned(),
            "Bitwarden".to_owned(),
            "com.bitwarden.desktop".to_owned(),
        ]
    } else {
        vec![
            "com.apple.keychainaccess".to_owned(),
            "com.apple.Passwords".to_owned(),
        ]
    }
}

/// Where apps are discovered: `.app` bundle folders on macOS, the XDG `applications`
/// directories (`.desktop` entries) on Linux, the Start Menu `Programs` folders (`.lnk`
/// shortcuts) on Windows.
pub fn default_app_search_paths() -> Vec<PathBuf> {
    if cfg!(target_os = "linux") {
        xdg_application_dirs()
    } else if cfg!(target_os = "windows") {
        windows_start_menu_dirs_from(
            std::env::var("ProgramData").ok().as_deref(),
            std::env::var("APPDATA").ok().as_deref(),
        )
    } else {
        macos_app_search_paths()
    }
}

/// `Programs` in the all-users Start Menu (`%ProgramData%`) then the user's (`%APPDATA%`).
pub fn windows_start_menu_dirs_from(
    program_data: Option<&str>,
    appdata: Option<&str>,
) -> Vec<PathBuf> {
    [program_data, appdata]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|root| {
            PathBuf::from(root)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        })
        .collect()
}

/// `$XDG_DATA_HOME/applications` then each `$XDG_DATA_DIRS/applications`, in precedence order.
pub fn xdg_application_dirs() -> Vec<PathBuf> {
    xdg_application_dirs_from(xdg::data_home(), std::env::var("XDG_DATA_DIRS").ok())
}

/// [`xdg_application_dirs`] from explicit values (the resolved data home, `$XDG_DATA_DIRS`).
pub fn xdg_application_dirs_from(
    data_home: Option<PathBuf>,
    data_dirs: Option<String>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = data_home.into_iter().collect();
    let data_dirs = data_dirs
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    dirs.extend(
        data_dirs
            .split(':')
            .map(PathBuf::from)
            .filter(|p| p.is_absolute()),
    );
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter()
        .map(|d| d.join("applications"))
        .filter(|d| seen.insert(d.clone()))
        .collect()
}

fn macos_app_search_paths() -> Vec<PathBuf> {
    let mut paths = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Utilities"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
        PathBuf::from("/System/Library/CoreServices/Applications"),
    ];
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            paths.push(PathBuf::from(trimmed).join("Applications"));
        }
    }
    paths
}

/// The launcher panel's default width, and the range dragging its edges allows (points).
/// A name of the user's own for a place in the world clock (`pp` for Phnom Penh).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceNickname {
    pub nickname: String,
    /// Any place the world clock knows: a city, country, zone name or UTC offset.
    pub place: String,
}

impl PlaceNickname {
    pub fn new(nickname: impl Into<String>, place: impl Into<String>) -> Self {
        Self {
            nickname: nickname.into(),
            place: place.into(),
        }
    }
}

pub const MAX_PLACE_NICKNAMES: usize = 50;

/// Trimmed, without empty or repeated nicknames (the first wins), at most
/// [`MAX_PLACE_NICKNAMES`].
pub fn sanitized_place_nicknames(list: Vec<PlaceNickname>) -> Vec<PlaceNickname> {
    let mut out: Vec<PlaceNickname> = Vec::new();
    for n in list {
        let nickname = n.nickname.trim();
        let place = n.place.trim();
        if nickname.is_empty()
            || place.is_empty()
            || out
                .iter()
                .any(|o| o.nickname.eq_ignore_ascii_case(nickname))
        {
            continue;
        }
        out.push(PlaceNickname::new(nickname, place));
        if out.len() == MAX_PLACE_NICKNAMES {
            break;
        }
    }
    out
}

pub const LAUNCHER_DEFAULT_WIDTH: u32 = 750;
pub const LAUNCHER_MIN_WIDTH: u32 = 560;
pub const LAUNCHER_MAX_WIDTH: u32 = 1600;

/// The least opaque the launcher's background gets: text on it has to stay readable.
pub const MIN_PANEL_OPACITY: u8 = 50;

pub fn clamp_launcher_width(width: u32) -> u32 {
    width.clamp(LAUNCHER_MIN_WIDTH, LAUNCHER_MAX_WIDTH)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserPrefs {
    pub theme: ThemeRef,
    pub theme_source: ThemeSource,
    pub match_system_appearance: bool,
    /// Linux: matching the system means the desktop's own colours (the "Desktop" theme), not
    /// `theme_dark` / `theme_light`.
    pub match_desktop_theme: bool,
    pub theme_dark: ThemeRef,
    pub theme_light: ThemeRef,
    pub accent_slot: u8,
    pub icon_theme: IconTheme,
    pub clipboard_enabled: bool,
    pub clipboard_max_items: usize,
    pub clipboard_retention_days: u32,
    pub launcher_shortcut: String,
    pub clipboard_shortcut: String,
    pub snippets_shortcut: String,
    pub snippets_expansion_enabled: bool,
    // General
    pub show_menu_bar: bool,
    pub text_scale: TextScale,
    pub window_mode: WindowMode,
    pub launcher_style: LauncherStyle,
    /// Linux: use Hyprland's active border colour (when set) as the accent.
    pub hyprland_accent: bool,
    /// Linux: follow Hyprland's corner rounding (launcher, notch) and outer gap (notch panel).
    pub hyprland_shape: bool,
    /// Linux: bind Launch's hotkeys in the running Hyprland, where the keys are free.
    pub hyprland_hotkeys: bool,
    /// Linux: the user allowed Hyprland to watch for snippet keywords (its own consent, like
    /// macOS' Input Monitoring; off until asked for).
    pub hyprland_key_watch: bool,
    /// Linux: Hyprland options changed from Launch, option → Lua value, put back after each
    /// config reload.
    pub hyprland_options: BTreeMap<String, String>,
    pub window_position: WindowPosition,
    /// The launcher panel's width in points, set by dragging its side edges.
    pub launcher_width: u32,
    /// The launcher background's opacity in percent; `None` takes the theme's.
    pub panel_opacity: Option<u8>,
    /// Linux: while the theme follows the desktop, so does the interface font (GTK's).
    pub desktop_font: bool,
    pub pop_to_root_secs: u32,
    pub nav_style: NavStyle,
    // Clipboard
    pub clipboard_primary: ClipboardPrimaryAction,
    pub clipboard_bump_on_use: bool,
    pub clipboard_skip_concealed: bool,
    pub clipboard_blacklist: Vec<String>,
    // Snippets
    pub snippets_expand_trigger: SnippetExpandTrigger,
    pub snippets_restore_clipboard: bool,
    /// What ↵ does on a snippet (⇧↵ does the other).
    pub snippets_primary: ClipboardPrimaryAction,
    // Commands
    pub commands: BTreeMap<String, CommandPref>,
    pub app_search_paths: Vec<PathBuf>,
    /// Folder that holds snippets, quicklinks and notes (Markdown); `None` keeps them in the data dir.
    pub library_dir: Option<PathBuf>,
    /// Linux: folder searched for wallpapers alongside the default places.
    pub wallpaper_dir: Option<PathBuf>,
    // Advanced
    pub search_sensitivity: SearchSensitivity,
    pub show_suggestions: bool,
    pub answer_cards: bool,
    /// Currency conversion in the calculator, from ECB's daily rates. Downloads
    /// one small file per ECB working day, when you convert.
    pub currency_conversion: bool,
    /// Ask GitHub once a day whether a newer Launch is out.
    pub update_checks: bool,
    pub week_start: WeekStart,
    pub time_format: TimeFormat,
    /// The user's own names for world-clock places.
    pub place_nicknames: Vec<PlaceNickname>,
    // Caffeinate
    pub caffeinate_default_duration: CaffeinateDuration,
    pub caffeinate_keep_display_awake: bool,
    pub caffeinate_shortcut: String,
    // Sleep Schedule
    pub sleep_routines: Vec<SleepRoutine>,
    // Virtual notch
    pub notch: NotchSettings,
    // Quick AI
    pub ai: AiSettings,
}

impl UserPrefs {
    /// Where snippets, quicklinks and notes live: the chosen data folder, else `data_dir`.
    pub fn library_root(&self, data_dir: &Path) -> PathBuf {
        self.library_dir
            .clone()
            .unwrap_or_else(|| data_dir.to_path_buf())
    }

    pub fn command_pref(&self, id: &str) -> CommandPref {
        self.commands.get(id).cloned().unwrap_or_default()
    }
}

impl Default for UserPrefs {
    fn default() -> Self {
        Self {
            theme: if cfg!(target_os = "linux") {
                ThemeRef::desktop()
            } else {
                ThemeRef::tokyo_night()
            },
            theme_source: ThemeSource::Launch,
            match_system_appearance: false,
            match_desktop_theme: cfg!(target_os = "linux"),
            theme_dark: ThemeRef::tokyo_night(),
            theme_light: ThemeRef::light(),
            accent_slot: 4,
            icon_theme: IconTheme::Colourful,
            clipboard_enabled: true,
            clipboard_max_items: 500,
            clipboard_retention_days: 30,
            // On Windows the registered hotkey takes Alt+Space ahead of the window menu, and
            // Ctrl+Space is often swallowed by input methods and apps with keyboard hooks.
            launcher_shortcut: "alt+space".to_owned(),
            clipboard_shortcut: "alt+shift+v".to_owned(),
            snippets_shortcut: "alt+shift+s".to_owned(),
            snippets_expansion_enabled: true,
            show_menu_bar: true,
            text_scale: TextScale::Default,
            window_mode: WindowMode::Default,
            launcher_style: LauncherStyle::Standard,
            hyprland_accent: true,
            hyprland_shape: true,
            hyprland_hotkeys: true,
            hyprland_key_watch: false,
            hyprland_options: BTreeMap::new(),
            launcher_width: LAUNCHER_DEFAULT_WIDTH,
            panel_opacity: None,
            desktop_font: true,
            window_position: WindowPosition::Cursor,
            pop_to_root_secs: 60,
            nav_style: NavStyle::Arrows,
            clipboard_primary: ClipboardPrimaryAction::Paste,
            clipboard_bump_on_use: true,
            clipboard_skip_concealed: true,
            clipboard_blacklist: default_clipboard_blacklist(),
            snippets_expand_trigger: SnippetExpandTrigger::AfterDelimiter,
            snippets_restore_clipboard: true,
            snippets_primary: ClipboardPrimaryAction::Paste,
            commands: BTreeMap::new(),
            app_search_paths: default_app_search_paths(),
            library_dir: None,
            wallpaper_dir: None,
            search_sensitivity: SearchSensitivity::Medium,
            show_suggestions: true,
            answer_cards: true,
            currency_conversion: false,
            update_checks: false,
            week_start: WeekStart::Monday,
            time_format: TimeFormat::H24,
            place_nicknames: Vec::new(),
            caffeinate_default_duration: CaffeinateDuration::Indefinite,
            caffeinate_keep_display_awake: true,
            caffeinate_shortcut: String::new(),
            sleep_routines: Vec::new(),
            notch: NotchSettings::default(),
            ai: AiSettings::default(),
        }
    }
}

fn json_str<'a>(obj: &'a serde_json::Map<String, serde_json::Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(serde_json::Value::as_str)
}

fn json_bool(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<bool> {
    obj.get(key).and_then(serde_json::Value::as_bool)
}

fn json_u64(obj: &serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(serde_json::Value::as_u64)
}

fn json_string_vec(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<Vec<String>> {
    let arr = obj.get(key)?.as_array()?;
    arr.iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()
}

fn json_commands_map(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<BTreeMap<String, CommandPref>> {
    let map = obj.get(key)?.as_object()?;
    let mut out = BTreeMap::new();
    for (id, value) in map {
        if let Some(entry) = value.as_object() {
            let pref = CommandPref {
                enabled: json_bool(entry, "enabled").unwrap_or(true),
                alias: json_str(entry, "alias").unwrap_or_default().to_owned(),
                hotkey: json_str(entry, "hotkey").unwrap_or_default().to_owned(),
            };
            out.insert(id.clone(), pref);
        }
    }
    Some(out)
}

/// Loads persisted user preferences from `<dir>/settings.json`, falling back to defaults if
/// the file does not exist or cannot be parsed.
pub fn load_prefs(dir: &std::path::Path) -> UserPrefs {
    let defaults = UserPrefs::default();
    let path = dir.join("settings.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return defaults;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return defaults;
    };
    let Some(obj) = value.as_object() else {
        return defaults;
    };

    let (theme, legacy_system) = json_str(obj, "theme")
        .and_then(ThemeRef::from_id_or_legacy)
        .unwrap_or((defaults.theme, false));
    let theme_source = json_str(obj, "theme_source")
        .and_then(ThemeSource::from_id)
        .unwrap_or(defaults.theme_source);
    let match_system_appearance =
        json_bool(obj, "match_system_appearance").unwrap_or(if legacy_system {
            true
        } else {
            defaults.match_system_appearance
        });
    // Files from before this setting that already matched the system keep their two themes.
    let match_desktop_theme = json_bool(obj, "match_desktop_theme")
        .unwrap_or(defaults.match_desktop_theme && !match_system_appearance);
    let theme_dark = json_str(obj, "theme_dark")
        .and_then(ThemeRef::from_id_or_legacy)
        .map(|(t, is_sys)| if is_sys { ThemeRef::tokyo_night() } else { t })
        .unwrap_or(defaults.theme_dark);
    let theme_light = json_str(obj, "theme_light")
        .and_then(ThemeRef::from_id_or_legacy)
        .map(|(t, is_sys)| if is_sys { ThemeRef::light() } else { t })
        .unwrap_or(defaults.theme_light);
    let accent_slot = json_u64(obj, "accent_slot")
        .and_then(|v| u8::try_from(v).ok())
        .map(|slot| slot.clamp(1, 6))
        .unwrap_or(defaults.accent_slot);
    let icon_theme = json_str(obj, "icon_theme")
        .and_then(IconTheme::from_id)
        .unwrap_or(defaults.icon_theme);
    let clipboard_enabled =
        json_bool(obj, "clipboard_enabled").unwrap_or(defaults.clipboard_enabled);
    let clipboard_max_items = json_u64(obj, "clipboard_max_items")
        .and_then(|v| usize::try_from(v).ok())
        .map(|n| n.clamp(50, 500))
        .unwrap_or(defaults.clipboard_max_items);
    let clipboard_retention_days = json_u64(obj, "clipboard_retention_days")
        .and_then(|v| u32::try_from(v).ok())
        .map(|d| d.min(3_650))
        .unwrap_or(defaults.clipboard_retention_days);
    let launcher_shortcut = json_str(obj, "launcher_shortcut")
        .map(str::to_owned)
        .unwrap_or(defaults.launcher_shortcut);
    let clipboard_shortcut = json_str(obj, "clipboard_shortcut")
        .map(str::to_owned)
        .unwrap_or(defaults.clipboard_shortcut);
    let snippets_shortcut = json_str(obj, "snippets_shortcut")
        .map(str::to_owned)
        .unwrap_or(defaults.snippets_shortcut);
    let snippets_expansion_enabled =
        json_bool(obj, "snippets_expansion_enabled").unwrap_or(defaults.snippets_expansion_enabled);

    let show_menu_bar = json_bool(obj, "show_menu_bar").unwrap_or(defaults.show_menu_bar);
    let text_scale = json_str(obj, "text_scale")
        .and_then(TextScale::from_id)
        .unwrap_or(defaults.text_scale);
    let window_mode = json_str(obj, "window_mode")
        .and_then(WindowMode::from_id)
        .unwrap_or(defaults.window_mode);
    let launcher_style = json_str(obj, "launcher_style")
        .and_then(LauncherStyle::from_id)
        .unwrap_or(defaults.launcher_style);
    let hyprland_accent = json_bool(obj, "hyprland_accent").unwrap_or(defaults.hyprland_accent);
    let hyprland_shape = json_bool(obj, "hyprland_shape").unwrap_or(defaults.hyprland_shape);
    let hyprland_hotkeys = json_bool(obj, "hyprland_hotkeys").unwrap_or(defaults.hyprland_hotkeys);
    let hyprland_key_watch =
        json_bool(obj, "hyprland_key_watch").unwrap_or(defaults.hyprland_key_watch);
    let hyprland_options = obj
        .get("hyprland_options")
        .and_then(serde_json::Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default();
    let window_position = json_str(obj, "window_position")
        .and_then(WindowPosition::from_id)
        .unwrap_or(defaults.window_position);
    let launcher_width = json_u64(obj, "launcher_width")
        .and_then(|v| u32::try_from(v).ok())
        .map(clamp_launcher_width)
        .unwrap_or(defaults.launcher_width);
    let panel_opacity = json_u64(obj, "panel_opacity")
        .and_then(|v| u8::try_from(v).ok())
        .map(|v| v.clamp(MIN_PANEL_OPACITY, 100));
    let desktop_font = json_bool(obj, "desktop_font").unwrap_or(defaults.desktop_font);
    let pop_to_root_secs = json_u64(obj, "pop_to_root_secs")
        .and_then(|v| u32::try_from(v).ok())
        .map(|s| s.min(86_400))
        .unwrap_or(defaults.pop_to_root_secs);
    let nav_style = json_str(obj, "nav_style")
        .and_then(NavStyle::from_id)
        .unwrap_or(defaults.nav_style);

    // Schema 1 files always wrote `clipboard_primary`, so the old "copy" default stuck after
    // the default became "paste"; those files start over from the current default.
    let schema_version = json_u64(obj, "schema_version").unwrap_or(0);
    let clipboard_primary = json_str(obj, "clipboard_primary")
        .filter(|_| schema_version >= SETTINGS_SCHEMA_VERSION)
        .and_then(ClipboardPrimaryAction::from_id)
        .unwrap_or(defaults.clipboard_primary);
    let clipboard_bump_on_use =
        json_bool(obj, "clipboard_bump_on_use").unwrap_or(defaults.clipboard_bump_on_use);
    let clipboard_skip_concealed =
        json_bool(obj, "clipboard_skip_concealed").unwrap_or(defaults.clipboard_skip_concealed);
    let clipboard_blacklist =
        json_string_vec(obj, "clipboard_blacklist").unwrap_or(defaults.clipboard_blacklist);

    let snippets_expand_trigger = json_str(obj, "snippets_expand_trigger")
        .and_then(SnippetExpandTrigger::from_id)
        .unwrap_or(defaults.snippets_expand_trigger);
    let snippets_restore_clipboard =
        json_bool(obj, "snippets_restore_clipboard").unwrap_or(defaults.snippets_restore_clipboard);
    let snippets_primary = json_str(obj, "snippets_primary")
        .and_then(ClipboardPrimaryAction::from_id)
        .unwrap_or(defaults.snippets_primary);

    let commands = json_commands_map(obj, "commands").unwrap_or(defaults.commands);
    let app_search_paths = json_string_vec(obj, "app_search_paths")
        .map(|v| v.into_iter().map(PathBuf::from).collect())
        .unwrap_or(defaults.app_search_paths);
    let library_dir = json_str(obj, "library_dir")
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let wallpaper_dir = json_str(obj, "wallpaper_dir")
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());

    let search_sensitivity = json_str(obj, "search_sensitivity")
        .and_then(SearchSensitivity::from_id)
        .unwrap_or(defaults.search_sensitivity);
    let show_suggestions = json_bool(obj, "show_suggestions").unwrap_or(defaults.show_suggestions);
    let answer_cards = json_bool(obj, "answer_cards").unwrap_or(defaults.answer_cards);
    let currency_conversion =
        json_bool(obj, "currency_conversion").unwrap_or(defaults.currency_conversion);
    let update_checks = json_bool(obj, "update_checks").unwrap_or(defaults.update_checks);
    let place_nicknames = obj
        .get("place_nicknames")
        .and_then(|v| serde_json::from_value::<Vec<PlaceNickname>>(v.clone()).ok())
        .map(sanitized_place_nicknames)
        .unwrap_or(defaults.place_nicknames);
    let sleep_routines = obj
        .get("sleep_routines")
        .and_then(|v| serde_json::from_value::<Vec<SleepRoutine>>(v.clone()).ok())
        .map(sanitized_sleep_routines)
        .unwrap_or(defaults.sleep_routines);
    let week_start = json_str(obj, "week_start")
        .and_then(WeekStart::from_id)
        .unwrap_or(defaults.week_start);
    let time_format = json_str(obj, "time_format")
        .and_then(TimeFormat::from_id)
        .unwrap_or(defaults.time_format);
    let caffeinate_default_duration = obj
        .get("caffeinate_default_duration")
        .and_then(|value| {
            value
                .as_str()
                .and_then(CaffeinateDuration::from_id)
                .or_else(|| serde_json::from_value::<CaffeinateDuration>(value.clone()).ok())
        })
        .unwrap_or(defaults.caffeinate_default_duration);
    let caffeinate_keep_display_awake = json_bool(obj, "caffeinate_keep_display_awake")
        .unwrap_or(defaults.caffeinate_keep_display_awake);
    let caffeinate_shortcut = json_str(obj, "caffeinate_shortcut")
        .map(str::to_owned)
        .unwrap_or(defaults.caffeinate_shortcut);
    // Missing or partly invalid objects fall back field by field (`#[serde(default)]`).
    let notch = obj
        .get("notch")
        .and_then(|v| {
            let mut notch = serde_json::from_value::<NotchSettings>(v.clone()).ok()?;
            // Before widgets could be chosen, `show_media: false` hid the sound row.
            if v.get("widgets").is_none()
                && v.get("show_media").and_then(serde_json::Value::as_bool) == Some(false)
            {
                notch.set_widget_shown(notch::NotchWidget::Sound, false);
            }
            Some(notch)
        })
        .unwrap_or(defaults.notch);
    let ai = obj
        .get("ai")
        .and_then(|v| serde_json::from_value::<AiSettings>(v.clone()).ok())
        .map(AiSettings::sanitized)
        .unwrap_or(defaults.ai);

    UserPrefs {
        theme,
        theme_source,
        match_system_appearance,
        match_desktop_theme,
        theme_dark,
        theme_light,
        accent_slot,
        icon_theme,
        clipboard_enabled,
        clipboard_max_items,
        clipboard_retention_days,
        launcher_shortcut,
        clipboard_shortcut,
        snippets_shortcut,
        snippets_expansion_enabled,
        show_menu_bar,
        text_scale,
        window_mode,
        launcher_style,
        hyprland_accent,
        hyprland_shape,
        hyprland_hotkeys,
        hyprland_key_watch,
        hyprland_options,
        window_position,
        launcher_width,
        panel_opacity,
        desktop_font,
        pop_to_root_secs,
        nav_style,
        clipboard_primary,
        clipboard_bump_on_use,
        clipboard_skip_concealed,
        clipboard_blacklist,
        snippets_expand_trigger,
        snippets_restore_clipboard,
        snippets_primary,
        commands,
        app_search_paths,
        library_dir,
        wallpaper_dir,
        search_sensitivity,
        show_suggestions,
        answer_cards,
        currency_conversion,
        update_checks,
        week_start,
        time_format,
        place_nicknames,
        caffeinate_default_duration,
        caffeinate_keep_display_awake,
        caffeinate_shortcut,
        sleep_routines,
        notch,
        ai,
    }
}

/// Version written to `settings.json`. 2: `clipboard_primary` from older files is dropped.
const SETTINGS_SCHEMA_VERSION: u64 = 2;

#[derive(Serialize)]
struct SettingsFile<'a> {
    schema_version: u64,
    theme: &'a str,
    theme_source: &'a str,
    match_system_appearance: bool,
    match_desktop_theme: bool,
    theme_dark: &'a str,
    theme_light: &'a str,
    accent_slot: u8,
    icon_theme: IconTheme,
    clipboard_enabled: bool,
    clipboard_max_items: usize,
    clipboard_retention_days: u32,
    launcher_shortcut: &'a str,
    clipboard_shortcut: &'a str,
    snippets_shortcut: &'a str,
    snippets_expansion_enabled: bool,
    show_menu_bar: bool,
    text_scale: TextScale,
    window_mode: WindowMode,
    launcher_style: LauncherStyle,
    hyprland_accent: bool,
    hyprland_shape: bool,
    hyprland_hotkeys: bool,
    hyprland_key_watch: bool,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    hyprland_options: &'a BTreeMap<String, String>,
    window_position: WindowPosition,
    launcher_width: u32,
    panel_opacity: Option<u8>,
    desktop_font: bool,
    pop_to_root_secs: u32,
    nav_style: NavStyle,
    clipboard_primary: ClipboardPrimaryAction,
    clipboard_bump_on_use: bool,
    clipboard_skip_concealed: bool,
    clipboard_blacklist: &'a [String],
    snippets_expand_trigger: SnippetExpandTrigger,
    snippets_restore_clipboard: bool,
    snippets_primary: ClipboardPrimaryAction,
    commands: &'a BTreeMap<String, CommandPref>,
    app_search_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    library_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wallpaper_dir: Option<String>,
    search_sensitivity: SearchSensitivity,
    show_suggestions: bool,
    answer_cards: bool,
    currency_conversion: bool,
    update_checks: bool,
    week_start: WeekStart,
    time_format: TimeFormat,
    #[serde(skip_serializing_if = "<[PlaceNickname]>::is_empty")]
    place_nicknames: &'a [PlaceNickname],
    caffeinate_default_duration: &'a str,
    caffeinate_keep_display_awake: bool,
    caffeinate_shortcut: &'a str,
    #[serde(skip_serializing_if = "<[SleepRoutine]>::is_empty")]
    sleep_routines: &'a [SleepRoutine],
    notch: &'a NotchSettings,
    ai: &'a AiSettings,
}

/// Writes `bytes` to `path` through `<file name>.tmp` beside it (synced, then renamed into
/// place), so a crash never leaves a half-written file. Creates the parent directory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    write_atomic_via(path, Path::new(&tmp), bytes)
}

/// [`write_atomic`] through a temporary file of the caller's choosing (same directory).
pub fn write_atomic_via(path: &Path, tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::File::create(tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

/// `value` as pretty-printed JSON with a trailing newline, through [`write_atomic`].
pub fn write_json_atomic(path: &Path, value: &impl Serialize) -> std::io::Result<()> {
    let mut json = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    json.push(b'\n');
    write_atomic(path, &json)
}

/// Atomically writes `prefs` to `<dir>/settings.json` using a temporary sibling file and rename.
pub fn save_prefs(dir: &std::path::Path, prefs: &UserPrefs) -> std::io::Result<()> {
    let payload = SettingsFile {
        schema_version: SETTINGS_SCHEMA_VERSION,
        theme: prefs.theme.as_str(),
        theme_source: prefs.theme_source.id(),
        match_system_appearance: prefs.match_system_appearance,
        match_desktop_theme: prefs.match_desktop_theme,
        theme_dark: prefs.theme_dark.as_str(),
        theme_light: prefs.theme_light.as_str(),
        accent_slot: prefs.accent_slot.clamp(1, 6),
        icon_theme: prefs.icon_theme,
        clipboard_enabled: prefs.clipboard_enabled,
        clipboard_max_items: prefs.clipboard_max_items.clamp(50, 500),
        clipboard_retention_days: prefs.clipboard_retention_days.min(3_650),
        launcher_shortcut: &prefs.launcher_shortcut,
        clipboard_shortcut: &prefs.clipboard_shortcut,
        snippets_shortcut: &prefs.snippets_shortcut,
        snippets_expansion_enabled: prefs.snippets_expansion_enabled,
        show_menu_bar: prefs.show_menu_bar,
        text_scale: prefs.text_scale,
        window_mode: prefs.window_mode,
        launcher_style: prefs.launcher_style,
        hyprland_accent: prefs.hyprland_accent,
        hyprland_shape: prefs.hyprland_shape,
        hyprland_hotkeys: prefs.hyprland_hotkeys,
        hyprland_key_watch: prefs.hyprland_key_watch,
        hyprland_options: &prefs.hyprland_options,
        window_position: prefs.window_position,
        launcher_width: clamp_launcher_width(prefs.launcher_width),
        panel_opacity: prefs.panel_opacity,
        desktop_font: prefs.desktop_font,
        pop_to_root_secs: prefs.pop_to_root_secs.min(86_400),
        nav_style: prefs.nav_style,
        clipboard_primary: prefs.clipboard_primary,
        clipboard_bump_on_use: prefs.clipboard_bump_on_use,
        clipboard_skip_concealed: prefs.clipboard_skip_concealed,
        clipboard_blacklist: &prefs.clipboard_blacklist,
        snippets_expand_trigger: prefs.snippets_expand_trigger,
        snippets_restore_clipboard: prefs.snippets_restore_clipboard,
        snippets_primary: prefs.snippets_primary,
        commands: &prefs.commands,
        app_search_paths: prefs
            .app_search_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        library_dir: prefs
            .library_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        wallpaper_dir: prefs
            .wallpaper_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        search_sensitivity: prefs.search_sensitivity,
        show_suggestions: prefs.show_suggestions,
        answer_cards: prefs.answer_cards,
        currency_conversion: prefs.currency_conversion,
        update_checks: prefs.update_checks,
        week_start: prefs.week_start,
        time_format: prefs.time_format,
        place_nicknames: &prefs.place_nicknames,
        caffeinate_default_duration: prefs.caffeinate_default_duration.id(),
        caffeinate_keep_display_awake: prefs.caffeinate_keep_display_awake,
        caffeinate_shortcut: &prefs.caffeinate_shortcut,
        sleep_routines: &prefs.sleep_routines,
        notch: &prefs.notch,
        ai: &prefs.ai,
    };
    write_json_atomic(&dir.join("settings.json"), &payload)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentEntry {
    pub id: String,
    pub count: u64,
    pub last_used_secs: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentsStore {
    pub entries: Vec<RecentEntry>,
    /// In pin order, independent of the usage history and its size limit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned: Vec<String>,
}

impl RecentsStore {
    pub const MAX_ENTRIES: usize = 64;

    pub fn record_use(&mut self, id: &str, now_secs: i64) {
        if let Some(existing) = self.entries.iter_mut().find(|entry| entry.id == id) {
            existing.count = existing.count.saturating_add(1);
            existing.last_used_secs = now_secs;
        } else {
            self.entries.push(RecentEntry {
                id: id.to_owned(),
                count: 1,
                last_used_secs: now_secs,
            });
        }
        self.entries.sort_by(|a, b| {
            b.last_used_secs
                .cmp(&a.last_used_secs)
                .then_with(|| b.count.cmp(&a.count))
                .then_with(|| a.id.cmp(&b.id))
        });
        self.entries.truncate(Self::MAX_ENTRIES);
    }

    pub fn rank_indices(&self, items: &[SearchItem], app_count: usize) -> Vec<usize> {
        self.home_indices(items, app_count, true).0
    }

    /// Empty-query rows and the number of visible pins at the front of the list.
    pub fn home_indices(
        &self,
        items: &[SearchItem],
        app_count: usize,
        show_suggestions: bool,
    ) -> (Vec<usize>, usize) {
        if !show_suggestions && self.pinned.is_empty() {
            return (Vec::new(), 0);
        }
        let mut id_to_idx: HashMap<&str, usize> = HashMap::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            id_to_idx.entry(item.id.0.as_str()).or_insert(idx);
        }

        let mut included = vec![false; items.len()];
        let limit = app_count.min(items.len());
        let mut out = Vec::with_capacity(if show_suggestions {
            limit + self.entries.len()
        } else {
            self.pinned.len()
        });
        for id in &self.pinned {
            if let Some(&idx) = id_to_idx.get(id.as_str())
                && !included[idx]
            {
                included[idx] = true;
                out.push(idx);
            }
        }
        let pinned_count = out.len();
        if !show_suggestions {
            return (out, pinned_count);
        }

        let mut sorted_entries: Vec<&RecentEntry> = self.entries.iter().collect();
        sorted_entries.sort_by(|a, b| {
            b.last_used_secs
                .cmp(&a.last_used_secs)
                .then_with(|| b.count.cmp(&a.count))
        });

        for entry in sorted_entries {
            if let Some(&idx) = id_to_idx.get(entry.id.as_str())
                && !included[idx]
            {
                included[idx] = true;
                out.push(idx);
            }
        }

        for (idx, flag) in included.iter_mut().enumerate().take(limit) {
            if !*flag {
                *flag = true;
                out.push(idx);
            }
        }

        (out, pinned_count)
    }
}

/// Loads persisted recent item usage from `<dir>/recents.json`, falling back to an empty store
/// if the file does not exist or cannot be parsed.
pub fn load_recents(dir: &std::path::Path) -> RecentsStore {
    let path = dir.join("recents.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return RecentsStore::default();
    };
    serde_json::from_str::<RecentsStore>(&raw).unwrap_or_default()
}

/// Atomically writes `store` to `<dir>/recents.json` using a temporary sibling file and rename.
pub fn save_recents(dir: &std::path::Path, store: &RecentsStore) -> std::io::Result<()> {
    write_json_atomic(&dir.join("recents.json"), store)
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
    fn windows_start_menu_dirs_come_from_program_data_then_appdata() {
        let programs = |root: &str| {
            PathBuf::from(root)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
        };
        assert_eq!(
            windows_start_menu_dirs_from(Some(r" C:\ProgramData "), Some(r"C:\Users\me\AppData")),
            vec![
                programs(r"C:\ProgramData"),
                programs(r"C:\Users\me\AppData")
            ]
        );
        assert_eq!(
            windows_start_menu_dirs_from(Some(r"C:\ProgramData"), Some("  ")),
            vec![programs(r"C:\ProgramData")]
        );
        assert!(windows_start_menu_dirs_from(None, None).is_empty());
    }

    fn make_item(id: &str, kind: ItemKind) -> SearchItem {
        SearchItem {
            id: ItemId(id.to_owned()),
            kind,
            title: id.to_owned(),
            subtitle: String::new(),
            icon: IconRef::Symbol("app"),
            keywords: Vec::new(),
            actions: Vec::new(),
        }
    }

    #[test]
    fn theme_ref_registers_night_city() {
        assert_eq!(ThemeRef::BUNDLED.len(), 9);
        assert!(ThemeRef::BUNDLED.contains(&ThemeRef::NIGHT_CITY));
        assert_eq!(ThemeRef::night_city().as_str(), "NightCity");
        assert_eq!(ThemeRef::night_city().display_name(), "Night City");
        assert_eq!(ThemeRef::tokyo_night().display_name(), "Tokyo Night");
        assert_eq!(ThemeRef::graphite().display_name(), "Graphite");

        for raw in ["nightcity", "night city", "night-city", "Night City"] {
            assert_eq!(
                ThemeRef::from_id_or_legacy(raw),
                Some((ThemeRef::night_city(), false)),
                "raw={raw}"
            );
        }
    }

    #[test]
    fn load_prefs_returns_tokyo_night_when_missing_or_corrupt() {
        let dir = temp_dir("missing");
        assert_eq!(load_prefs(&dir), UserPrefs::default());
        let expected = if cfg!(target_os = "linux") {
            ThemeRef::desktop()
        } else {
            ThemeRef::tokyo_night()
        };
        assert_eq!(load_prefs(&dir).theme, expected);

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
                ..UserPrefs::default()
            };
            save_prefs(&dir, &prefs).unwrap();
            assert!(!dir.join("settings.json.tmp").exists());
            assert_eq!(load_prefs(&dir), prefs);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_and_load_round_trips_all_p2_fields() {
        let dir = temp_dir("p2-roundtrip");
        let mut commands = BTreeMap::new();
        commands.insert(
            "builtin.clipboard".to_owned(),
            CommandPref {
                enabled: false,
                alias: "cb".to_owned(),
                hotkey: "cmd+opt+v".to_owned(),
            },
        );
        commands.insert(
            "builtin.snippets".to_owned(),
            CommandPref {
                enabled: true,
                alias: "sn".to_owned(),
                hotkey: String::new(),
            },
        );

        let prefs = UserPrefs {
            theme: ThemeRef::night_city(),
            theme_source: ThemeSource::Ghostty,
            match_system_appearance: true,
            match_desktop_theme: !UserPrefs::default().match_desktop_theme,
            theme_dark: ThemeRef::night_city(),
            theme_light: ThemeRef::light(),
            accent_slot: 6,
            icon_theme: IconTheme::Tinted,
            clipboard_enabled: false,
            clipboard_max_items: 250,
            clipboard_retention_days: 90,
            launcher_shortcut: "cmd+space".to_owned(),
            clipboard_shortcut: "cmd+shift+v".to_owned(),
            snippets_shortcut: "cmd+shift+s".to_owned(),
            snippets_expansion_enabled: false,
            show_menu_bar: false,
            text_scale: TextScale::Large,
            window_mode: WindowMode::Compact,
            launcher_style: LauncherStyle::Minimal,
            hyprland_accent: false,
            hyprland_shape: false,
            hyprland_hotkeys: false,
            hyprland_key_watch: true,
            hyprland_options: BTreeMap::from([("general.gaps_in".to_owned(), "4".to_owned())]),
            window_position: WindowPosition::Top,
            launcher_width: 900,
            panel_opacity: Some(85),
            desktop_font: false,
            pop_to_root_secs: 300,
            nav_style: NavStyle::Vim,
            clipboard_primary: ClipboardPrimaryAction::Copy,
            clipboard_bump_on_use: false,
            clipboard_skip_concealed: false,
            clipboard_blacklist: vec!["com.1password.1password".to_owned()],
            snippets_expand_trigger: SnippetExpandTrigger::AsTyped,
            snippets_restore_clipboard: false,
            snippets_primary: ClipboardPrimaryAction::Copy,
            commands,
            app_search_paths: vec![PathBuf::from("/Applications"), PathBuf::from("/opt/apps")],
            // Absolute on every platform (Windows wants a drive letter).
            library_dir: Some(PathBuf::from(if cfg!(windows) {
                "C:/Users/me/Sync/Launch"
            } else {
                "/Users/me/Sync/Launch"
            })),
            wallpaper_dir: Some(PathBuf::from(if cfg!(windows) {
                "C:/Users/me/Wallpapers"
            } else {
                "/Users/me/Wallpapers"
            })),
            search_sensitivity: SearchSensitivity::High,
            show_suggestions: false,
            answer_cards: false,
            currency_conversion: true,
            update_checks: true,
            week_start: WeekStart::Sunday,
            time_format: TimeFormat::H12,
            place_nicknames: vec![
                PlaceNickname::new("pp", "Phnom Penh"),
                PlaceNickname::new("home", "Adelaide"),
            ],
            caffeinate_default_duration: CaffeinateDuration::Hours2,
            caffeinate_keep_display_awake: false,
            caffeinate_shortcut: "ctrl+opt+c".to_owned(),
            sleep_routines: vec![SleepRoutine {
                id: 7,
                name: "Weeknights".to_owned(),
                days: sleep_schedule::WEEKNIGHTS,
                hour: 0,
                minute: 15,
                quit_apps: vec!["Slack".to_owned()],
                force_quit: true,
                run_first: "Wind Down".to_owned(),
                action: RoutineAction::Lock,
                warn_minutes: 10,
                ..SleepRoutine::default()
            }],
            notch: NotchSettings {
                displays: NotchDisplays::All,
                open_on: NotchOpenOn::Click,
                show_snippets: true,
                without_notch: NotchWithoutNotch::Hide,
                color_variant: NotchColorVariant::Tinted,
                ..NotchSettings::default()
            },
            ai: AiSettings::default(),
        };

        save_prefs(&dir, &prefs).unwrap();
        assert!(!dir.join("settings.json.tmp").exists());
        let loaded = load_prefs(&dir);
        assert_eq!(loaded, prefs);
        assert_eq!(loaded.command_pref("builtin.clipboard").alias, "cb");
        assert!(!loaded.command_pref("builtin.clipboard").enabled);
        assert_eq!(loaded.command_pref("unknown.cmd"), CommandPref::default());
        assert_eq!(loaded.text_scale.factor(), 1.15);
        assert_eq!(TextScale::Default.factor(), 1.0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_1_copy_primary_migrates_to_paste_but_schema_2_keeps_it() {
        let dir = temp_dir("primary-migration");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        std::fs::write(&path, r#"{"schema_version":1,"clipboard_primary":"copy"}"#).unwrap();
        let loaded = load_prefs(&dir);
        assert_eq!(loaded.clipboard_primary, ClipboardPrimaryAction::Paste);
        assert_eq!(loaded.snippets_primary, ClipboardPrimaryAction::Paste);

        std::fs::write(
            &path,
            r#"{"schema_version":2,"clipboard_primary":"copy","snippets_primary":"copy"}"#,
        )
        .unwrap();
        let loaded = load_prefs(&dir);
        assert_eq!(loaded.clipboard_primary, ClipboardPrimaryAction::Copy);
        assert_eq!(loaded.snippets_primary, ClipboardPrimaryAction::Copy);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_the_desktop_is_off_for_files_that_already_matched_dark_and_light() {
        let dir = temp_dir("match-desktop");
        std::fs::create_dir_all(&dir).unwrap();
        let load = |json: &str| {
            std::fs::write(dir.join("settings.json"), json).unwrap();
            load_prefs(&dir).match_desktop_theme
        };
        assert!(!load(
            r#"{"schema_version":2,"match_system_appearance":true}"#
        ));
        assert_eq!(
            load(r#"{"schema_version":2,"match_system_appearance":false}"#),
            cfg!(target_os = "linux")
        );
        assert!(load(
            r#"{"schema_version":2,"match_system_appearance":true,"match_desktop_theme":true}"#
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_prefs_legacy_phase1_file_fills_p2_defaults() {
        let dir = temp_dir("legacy-phase1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{
                "schema_version": 1,
                "theme": "Adventure",
                "theme_source": "launch",
                "match_system_appearance": false,
                "theme_dark": "TokyoNight",
                "theme_light": "Light",
                "accent_slot": 3,
                "clipboard_enabled": true,
                "clipboard_max_items": 300,
                "clipboard_retention_days": 15,
                "launcher_shortcut": "alt+space",
                "clipboard_shortcut": "alt+shift+v",
                "snippets_shortcut": "alt+shift+s",
                "snippets_expansion_enabled": true
            }"#,
        )
        .unwrap();

        let loaded = load_prefs(&dir);
        let defaults = UserPrefs::default();
        assert_eq!(loaded.theme, ThemeRef::adventure());
        assert_eq!(loaded.accent_slot, 3);
        assert_eq!(loaded.clipboard_max_items, 300);
        assert_eq!(loaded.clipboard_retention_days, 15);
        assert!(loaded.show_menu_bar);
        assert_eq!(loaded.text_scale, TextScale::Default);
        assert_eq!(loaded.window_mode, WindowMode::Default);
        assert_eq!(loaded.window_position, WindowPosition::Cursor);
        assert_eq!(loaded.pop_to_root_secs, 60);
        assert_eq!(loaded.nav_style, NavStyle::Arrows);
        assert_eq!(loaded.clipboard_primary, ClipboardPrimaryAction::Paste);
        assert!(loaded.clipboard_bump_on_use);
        assert!(loaded.clipboard_skip_concealed);
        assert_eq!(loaded.clipboard_blacklist, default_clipboard_blacklist());
        assert_eq!(
            loaded.snippets_expand_trigger,
            SnippetExpandTrigger::AfterDelimiter
        );
        assert!(loaded.snippets_restore_clipboard);
        assert!(loaded.commands.is_empty());
        assert_eq!(loaded.app_search_paths, defaults.app_search_paths);
        assert_eq!(loaded.search_sensitivity, SearchSensitivity::Medium);
        assert!(loaded.show_suggestions);
        assert!(loaded.answer_cards);
        assert!(!loaded.currency_conversion);
        assert!(!loaded.update_checks);
        assert_eq!(loaded.week_start, WeekStart::Monday);
        assert_eq!(loaded.time_format, TimeFormat::H24);
        assert_eq!(
            loaded.caffeinate_default_duration,
            CaffeinateDuration::Indefinite
        );
        assert!(loaded.caffeinate_keep_display_awake);
        assert!(loaded.caffeinate_shortcut.is_empty());
        assert_eq!(loaded.icon_theme, IconTheme::Colourful);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icon_theme_round_trips_and_parses_aliases() {
        assert_eq!(IconTheme::from_id("colourful"), Some(IconTheme::Colourful));
        assert_eq!(IconTheme::from_id("colorful"), Some(IconTheme::Colourful));
        assert_eq!(IconTheme::from_id("tinted"), Some(IconTheme::Tinted));
        assert_eq!(IconTheme::from_id("accent"), Some(IconTheme::Accent));
        assert_eq!(IconTheme::from_id("mono"), Some(IconTheme::Mono));
        assert_eq!(IconTheme::from_id("monochrome"), Some(IconTheme::Mono));
        assert_eq!(IconTheme::from_id("unknown"), None);

        let dir = temp_dir("icon-theme-rt");
        for variant in IconTheme::ALL {
            let prefs = UserPrefs {
                icon_theme: variant,
                ..UserPrefs::default()
            };
            save_prefs(&dir, &prefs).unwrap();
            assert_eq!(load_prefs(&dir).icon_theme, variant);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caffeinate_duration_metadata_and_aliases() {
        assert_eq!(CaffeinateDuration::ALL.len(), 6);
        assert_eq!(
            CaffeinateDuration::default(),
            CaffeinateDuration::Indefinite
        );

        for duration in CaffeinateDuration::ALL {
            assert_eq!(CaffeinateDuration::from_id(duration.id()), Some(duration));
            assert!(!duration.label().is_empty());
            assert!(!duration.short_label().is_empty());
        }

        assert_eq!(CaffeinateDuration::Indefinite.minutes(), None);
        assert_eq!(CaffeinateDuration::Minutes15.minutes(), Some(15));
        assert_eq!(CaffeinateDuration::Minutes30.minutes(), Some(30));
        assert_eq!(CaffeinateDuration::Hours1.minutes(), Some(60));
        assert_eq!(CaffeinateDuration::Hours2.minutes(), Some(120));
        assert_eq!(CaffeinateDuration::Hours4.minutes(), Some(240));

        assert_eq!(
            CaffeinateDuration::from_id("indefinitely"),
            Some(CaffeinateDuration::Indefinite)
        );
        assert_eq!(
            CaffeinateDuration::from_id(" 15 min "),
            Some(CaffeinateDuration::Minutes15)
        );
        assert_eq!(
            CaffeinateDuration::from_id("15"),
            Some(CaffeinateDuration::Minutes15)
        );
        assert_eq!(
            CaffeinateDuration::from_id("30"),
            Some(CaffeinateDuration::Minutes30)
        );
        assert_eq!(
            CaffeinateDuration::from_id("60m"),
            Some(CaffeinateDuration::Hours1)
        );
        assert_eq!(
            CaffeinateDuration::from_id("2h"),
            Some(CaffeinateDuration::Hours2)
        );
        assert_eq!(
            CaffeinateDuration::from_id("4h"),
            Some(CaffeinateDuration::Hours4)
        );
        assert_eq!(CaffeinateDuration::from_id("invalid"), None);
    }

    #[test]
    fn save_and_load_round_trips_caffeinate_prefs_and_legacy_fallbacks() {
        let dir = temp_dir("caffeinate-prefs");
        for duration in CaffeinateDuration::ALL {
            let prefs = UserPrefs {
                caffeinate_default_duration: duration,
                caffeinate_keep_display_awake: false,
                caffeinate_shortcut: "alt+shift+c".to_owned(),
                ..UserPrefs::default()
            };
            save_prefs(&dir, &prefs).unwrap();
            assert!(!dir.join("settings.json.tmp").exists());
            assert_eq!(load_prefs(&dir), prefs);
        }

        // Legacy settings.json missing all caffeinate keys falls back to defaults.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"theme":"TokyoNight"}"#,
        )
        .unwrap();
        let legacy = load_prefs(&dir);
        assert_eq!(
            legacy.caffeinate_default_duration,
            CaffeinateDuration::Indefinite
        );
        assert!(legacy.caffeinate_keep_display_awake);
        assert_eq!(legacy.caffeinate_shortcut, "");

        // Legacy serde snake_case values (e.g. "minutes15", "hours1") also deserialize cleanly.
        for (raw, expected) in [
            ("indefinite", CaffeinateDuration::Indefinite),
            ("minutes15", CaffeinateDuration::Minutes15),
            ("minutes30", CaffeinateDuration::Minutes30),
            ("hours1", CaffeinateDuration::Hours1),
            ("hours2", CaffeinateDuration::Hours2),
            ("hours4", CaffeinateDuration::Hours4),
        ] {
            std::fs::write(
                dir.join("settings.json"),
                format!(
                    r#"{{"schema_version":1,"caffeinate_default_duration":"{raw}","caffeinate_keep_display_awake":false,"caffeinate_shortcut":"cmd+opt+k"}}"#
                ),
            )
            .unwrap();
            let loaded = load_prefs(&dir);
            assert_eq!(loaded.caffeinate_default_duration, expected, "raw={raw}");
            assert!(!loaded.caffeinate_keep_display_awake);
            assert_eq!(loaded.caffeinate_shortcut, "cmd+opt+k");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_prefs_preserves_explicit_empty_arrays_over_defaults() {
        let dir = temp_dir("empty-arrays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"clipboard_blacklist":[],"app_search_paths":[]}"#,
        )
        .unwrap();

        let loaded = load_prefs(&dir);
        assert!(loaded.clipboard_blacklist.is_empty());
        assert!(loaded.app_search_paths.is_empty());

        // Non-string array elements fall back to defaults.
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"clipboard_blacklist":[123],"app_search_paths":["/Applications", 42]}"#,
        )
        .unwrap();
        let fallback = load_prefs(&dir);
        assert_eq!(fallback.clipboard_blacklist, default_clipboard_blacklist());
        assert_eq!(fallback.app_search_paths, default_app_search_paths());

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
    fn load_prefs_keeps_a_hidden_legacy_sound_row_hidden() {
        let dir = temp_dir("legacy-show-media");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{"schema_version":1,"notch":{"enabled":false,"show_media":false}}"#,
        )
        .unwrap();
        let loaded = load_prefs(&dir);
        assert!(!loaded.notch.enabled);
        assert!(!loaded.notch.shows(notch::NotchWidget::Sound));
        assert!(loaded.notch.shows(notch::NotchWidget::NowPlaying));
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
            r#"{"schema_version":1,"clipboard_max_items":1000,"pop_to_root_secs":999999}"#,
        )
        .unwrap();
        let loaded = load_prefs(&dir);
        assert_eq!(loaded.clipboard_max_items, 500);
        assert_eq!(loaded.pop_to_root_secs, 86_400);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pins_survive_history_eviction_and_skip_missing_items() {
        let dir = temp_dir("pinned");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("recents.json"),
            r#"{"entries":[{"id":"app.a","count":2,"last_used_secs":10}]}"#,
        )
        .unwrap();
        let mut store = load_recents(&dir);
        assert_eq!(store.entries[0].count, 2);
        assert!(store.pinned.is_empty());
        store.pinned = vec!["cmd".into(), "missing".into(), "app.b".into(), "cmd".into()];
        for i in 0..=RecentsStore::MAX_ENTRIES {
            store.record_use(&format!("other.{i}"), i as i64);
        }
        store.record_use("app.b", 100);
        store.record_use("app.a", 200);
        save_recents(&dir, &store).unwrap();
        let loaded = load_recents(&dir);
        assert_eq!(loaded, store);
        let items = [
            make_item("app.a", ItemKind::App),
            make_item("app.b", ItemKind::App),
            make_item("cmd", ItemKind::Builtin),
        ];
        assert_eq!(loaded.home_indices(&items, 2, true), (vec![2, 1, 0], 2));
        assert_eq!(loaded.home_indices(&items, 2, false), (vec![2, 1], 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn recents_store_round_trips_caps_at_64_and_ranks_indices() {
        let dir = temp_dir("recents");
        assert_eq!(load_recents(&dir), RecentsStore::default());

        let mut store = RecentsStore::default();
        for i in 0..80_i64 {
            store.record_use(&format!("item.{i}"), 1_000 + i);
        }
        assert_eq!(store.entries.len(), 64);
        assert_eq!(store.entries[0].id, "item.79");
        assert_eq!(store.entries[63].id, "item.16");

        save_recents(&dir, &store).unwrap();
        assert!(!dir.join("recents.json.tmp").exists());
        assert_eq!(load_recents(&dir), store);

        // Ranking test with apps (indices 0..3) and a builtin command (index 3).
        let items = vec![
            make_item("app.safari", ItemKind::App),
            make_item("app.notes", ItemKind::App),
            make_item("app.terminal", ItemKind::App),
            make_item("builtin.settings", ItemKind::Builtin),
        ];
        let mut rank_store = RecentsStore::default();
        rank_store.record_use("app.terminal", 100);
        rank_store.record_use("builtin.settings", 200);
        rank_store.record_use("missing.item", 300);
        // Same timestamp tie-break by count desc:
        rank_store.record_use("app.notes", 200);
        rank_store.record_use("app.notes", 200);

        // Expected order:
        // 1. app.notes (idx 1, ts=200, count=2)
        // 2. builtin.settings (idx 3, ts=200, count=1)
        // 3. app.terminal (idx 2, ts=100, count=1)
        // 4. remaining apps from 0..3: app.safari (idx 0)
        assert_eq!(rank_store.rank_indices(&items, 3), vec![1, 3, 2, 0]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calendar_preview_first_weekday_col0_handles_monday_and_sunday() {
        let mut cal = CalendarPreview {
            year: 2026,
            month: 11,
            month_label: "November 2026".to_owned(),
            first_weekday_mon0: 6, // Sunday
            week_start: WeekStart::Monday,
            days_in_month: 30,
            today_day: Some(29),
            highlight_start: None,
            highlight_end: None,
            week_numbers: Vec::new(),
        };
        assert_eq!(cal.first_weekday_col0(), 6);
        cal.week_start = WeekStart::Sunday;
        assert_eq!(cal.first_weekday_col0(), 0);

        cal.first_weekday_mon0 = 0; // Monday
        cal.week_start = WeekStart::Monday;
        assert_eq!(cal.first_weekday_col0(), 0);
        cal.week_start = WeekStart::Sunday;
        assert_eq!(cal.first_weekday_col0(), 1);

        cal.first_weekday_mon0 = 5; // Saturday
        cal.week_start = WeekStart::Sunday;
        assert_eq!(cal.first_weekday_col0(), 6);
    }

    #[test]
    fn save_and_load_round_trips_ai_prefs() {
        let dir = temp_dir("ai-prefs");
        let mut prefs = UserPrefs::default();
        assert!(!prefs.ai.enabled);
        prefs.ai = AiSettings {
            enabled: true,
            provider: AiProviderPreset::OpenRouter,
            base_url: "https://openrouter.ai/api/v1/".to_owned(),
            model: "  anthropic/claude-sonnet-4 ".to_owned(),
            system_prompt: "Be brief.".to_owned(),
            save_history: false,
            retention_days: 7,
            presets: vec![AiPreset::new("Shorten", "Make it shorter.")],
        };
        save_prefs(&dir, &prefs).unwrap();
        let loaded = load_prefs(&dir);
        assert!(loaded.ai.enabled);
        assert_eq!(loaded.ai.provider, AiProviderPreset::OpenRouter);
        assert_eq!(loaded.ai.base_url, "https://openrouter.ai/api/v1");
        assert_eq!(loaded.ai.model, "anthropic/claude-sonnet-4");
        assert_eq!(
            loaded.ai.presets,
            vec![AiPreset::new("Shorten", "Make it shorter.")]
        );
        assert_eq!(loaded.ai.system_prompt, "Be brief.");
        assert!(!loaded.ai.save_history);
        assert_eq!(loaded.ai.retention_days, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

pub struct DataDir;

/// Where data lives without `LAUNCH_DATA_DIR`: `~/Library/Application Support/Launch` on
/// macOS, `$XDG_DATA_HOME/launch` (`~/.local/share/launch`) on Linux, `%APPDATA%\Launch`
/// on Windows (there `home` is `%APPDATA%`, see [`home_dir_env`]).
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn default_data_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("Launch")
}

#[cfg(target_os = "linux")]
fn default_data_dir(home: &Path) -> PathBuf {
    xdg::data_home_from(Some(home.to_path_buf()))
        .unwrap_or_else(|| home.join(".local/share"))
        .join("launch")
}

#[cfg(target_os = "windows")]
fn default_data_dir(appdata: &Path) -> PathBuf {
    appdata.join("Launch")
}

/// The base folder handed to [`default_data_dir`] / [`default_clipboard_dir`]: `HOME` on
/// macOS and Linux, `APPDATA` (the roaming profile folder) on Windows.
fn home_dir_env() -> Option<String> {
    if cfg!(target_os = "windows") {
        std::env::var("APPDATA").ok()
    } else {
        std::env::var("HOME").ok()
    }
}

/// Clipboard history without `LAUNCH_DATA_DIR`: `~/Library/Logs/Launch/clipboard` on macOS,
/// `$XDG_STATE_HOME/launch/clipboard` (`~/.local/state/launch/clipboard`) on Linux,
/// `%APPDATA%\Launch\clipboard` on Windows.
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn default_clipboard_dir(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Logs")
        .join("Launch")
        .join("clipboard")
}

#[cfg(target_os = "linux")]
fn default_clipboard_dir(home: &Path) -> PathBuf {
    xdg::state_home_from(Some(home.to_path_buf()))
        .unwrap_or_else(|| home.join(".local/state"))
        .join("launch")
        .join("clipboard")
}

#[cfg(target_os = "windows")]
fn default_clipboard_dir(appdata: &Path) -> PathBuf {
    appdata.join("Launch").join("clipboard")
}

impl DataDir {
    /// Resolves Launch's local storage directory, preferring `LAUNCH_DATA_DIR`
    /// so tests and dev builds never touch the real data folder.
    pub fn resolve_from(env_override: Option<&str>, home: Option<&str>) -> PathBuf {
        if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(dir);
        }
        if let Some(home_dir) = home.map(str::trim).filter(|s| !s.is_empty()) {
            return default_data_dir(Path::new(home_dir));
        }
        std::env::temp_dir().join("Launch")
    }

    pub fn resolve() -> PathBuf {
        let override_dir = std::env::var("LAUNCH_DATA_DIR").ok();
        let home = home_dir_env();
        Self::resolve_from(override_dir.as_deref(), home.as_deref())
    }

    /// Resolves Launch's ephemeral clipboard log directory, isolating under
    /// `<LAUNCH_DATA_DIR>/logs/clipboard` when `LAUNCH_DATA_DIR` is set and otherwise
    /// targeting `~/Library/Logs/Launch/clipboard` (macOS) or
    /// `~/.local/state/launch/clipboard` (Linux).
    pub fn resolve_clipboard_from(env_override: Option<&str>, home: Option<&str>) -> PathBuf {
        if let Some(dir) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(dir).join("logs").join("clipboard");
        }
        if let Some(home_dir) = home.map(str::trim).filter(|s| !s.is_empty()) {
            return default_clipboard_dir(Path::new(home_dir));
        }
        std::env::temp_dir()
            .join("Launch")
            .join("logs")
            .join("clipboard")
    }

    /// Resolves Launch's clipboard log directory from the current process environment.
    pub fn resolve_clipboard() -> PathBuf {
        let override_dir = std::env::var("LAUNCH_DATA_DIR").ok();
        let home = home_dir_env();
        Self::resolve_clipboard_from(override_dir.as_deref(), home.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_nicknames_are_cleaned_up() {
        let cleaned = sanitized_place_nicknames(vec![
            PlaceNickname::new(" pp ", " Phnom Penh "),
            PlaceNickname::new("PP", "Paris"),
            PlaceNickname::new("", "Tokyo"),
            PlaceNickname::new("home", " "),
        ]);
        assert_eq!(cleaned, vec![PlaceNickname::new("pp", "Phnom Penh")]);
        let many = (0..80)
            .map(|i| PlaceNickname::new(format!("n{i}"), "Tokyo"))
            .collect();
        assert_eq!(sanitized_place_nicknames(many).len(), MAX_PLACE_NICKNAMES);
    }

    #[test]
    fn data_dir_prefers_env_override() {
        let resolved =
            DataDir::resolve_from(Some("  /tmp/launch-test-data "), Some("/Users/example"));
        assert_eq!(resolved, PathBuf::from("/tmp/launch-test-data"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_data_dirs_follow_xdg() {
        let home = PathBuf::from("/home/u");
        assert_eq!(
            xdg::data_home_from(Some(home.clone())).map(|p| p.join("launch")),
            Some(PathBuf::from("/home/u/.local/share/launch"))
        );
        assert_eq!(
            xdg::state_home_from(Some(home.clone())).map(|p| p.join("launch").join("clipboard")),
            Some(PathBuf::from("/home/u/.local/state/launch/clipboard"))
        );
        let data = DataDir::resolve_from(None, Some("/home/u"));
        assert!(data.ends_with("launch") && !data.to_string_lossy().contains("Library"));
        let clip = DataDir::resolve_clipboard_from(None, Some("/home/u"));
        assert!(clip.ends_with("launch/clipboard"));
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn data_dir_falls_back_to_appdata_launch() {
        let appdata = r"C:\Users\u\AppData\Roaming";
        assert_eq!(
            DataDir::resolve_from(None, Some(appdata)),
            Path::new(appdata).join("Launch")
        );
        assert_eq!(
            DataDir::resolve_clipboard_from(None, Some(appdata)),
            Path::new(appdata).join("Launch").join("clipboard")
        );
    }

    #[test]
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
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
    #[cfg(target_os = "macos")]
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
