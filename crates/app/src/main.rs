// A GUI app on Windows: without this, starting launch.exe opens a console window, and
// closing that console kills Launch. Tooling builds keep the console for headless
// `--scene` / `--snap` / `--tree` output, and test builds keep it for the harness.
#![cfg_attr(
    all(target_os = "windows", not(feature = "tooling"), not(test)),
    windows_subsystem = "windows"
)]

mod ai_view;
mod answer_card;
#[cfg(target_os = "macos")]
mod betterdisplay;
mod caffeinate;
mod caffeinate_view;
mod calc_history_view;
mod clipboard_view;
mod currency_rates;
#[cfg(target_os = "linux")]
mod desktop_launch;
mod desktop_theme;
mod dictionary_view;
mod displays;
mod displays_view;
mod emoji_view;
#[cfg(target_os = "linux")]
mod hypr_view;
#[cfg(target_os = "linux")]
mod hyprland;
mod icons;
#[cfg(target_os = "linux")]
mod keep_focus;
mod library;
mod notch;
mod notch_host;
mod notes_view;
mod now_playing;
mod platform_dialogs;
mod ports;
mod ports_view;
mod process_view;
mod processes;
mod quicklinks_view;
mod quit_guard;
mod raycast_import;
mod routine_script;
mod schedule_view;
#[cfg(target_os = "linux")]
mod self_update;
mod settings;
mod shortcut_ui;
#[cfg(target_os = "linux")]
mod single_instance;
mod sleep_schedule;
mod sleep_view;
mod snippets_view;
#[cfg(target_os = "macos")]
mod spaces_view;
mod system_cmd;
mod theme;
mod tray_glyph;
mod updates;
mod url_open;
#[cfg(target_os = "windows")]
mod windows_icons;
#[cfg(target_os = "macos")]
mod yabai;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use jiff::ZonedDateTime;
use launch_ai::AiConversationStore;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
use launch_clipboard::post_cmd_v_delayed;
use launch_clipboard::{
    ClipboardConfig, ClipboardFilter, ClipboardItem, ClipboardKind, ClipboardStore,
    ClipboardWatcher, current_change_count, now_unix_secs, write_files_to_pasteboard,
    write_gif_to_pasteboard, write_png_to_pasteboard, write_text_to_pasteboard,
};
#[cfg(target_os = "linux")]
use launch_core::HyprCommand;
use launch_core::{
    Action, AnswerCard, AnswerKind, ClipboardOpGuard, ClipboardPrimaryAction, DataDir, IconRef,
    ItemId, ItemKind, LauncherStyle, NavStyle, RecentsStore, SearchItem, SystemCommand, ThemeRef,
    UserPrefs, WindowMode, WindowPosition, default_app_search_paths, load_prefs, load_recents,
    save_prefs, save_recents,
};
use launch_quicklinks::{OpenTarget, QuicklinkStore, resolve_target};
use launch_search::{AppCatalog, CalendarOptions, SearchOutput, apps, evaluate_answer_at_with};
use launch_snippets::{
    ExpansionStatus, KeywordExpander, Snippet, SnippetDraft, SnippetFilter, SnippetStore,
    TemplateContext, deactivate_if_panel_key, extract_arguments, frontmost_external_app_pid,
    has_input_monitoring_access, has_post_event_access, parse_tags_csv, read_clipboard_text,
    release_app_focus, render_template, request_post_event_access, sample_snippets,
    write_expanded_to_pasteboard,
};
use nucleo_matcher::{Config, Matcher};
use rune::tok;
use rune::{
    Align, AnyWindowSpec, App, AppHandle, AppSpec, ClipboardContent, ClipboardImage, Color, Cursor,
    Cx, DisplayTarget, Drag, DragItem, DragOutcome, El, GpuMemoryPolicy, GrowthSpec, Image,
    ImageCache, Key, KeyEvent, Latest, OverlayPlacement, Phase, RunOptions, ScreenEdge, ScrollSpec,
    Shortcut, SurfaceFit, TextEdit, TextStyle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx,
    Waker, WindowHandle, WindowOptions, WindowSpec, col, el, row, spacer, text, text_input,
};

use ai_view::{AI_TILE, AiSubview, AiUi};
use caffeinate::{CaffeinateLink, CaffeinateMode, CaffeinateState};
use caffeinate_view::{CAFFEINATE_TILE, CaffeinateUi};
use calc_history_view::CalcHistoryUi;
use dictionary_view::DictionaryUi;
use displays_view::DisplaysUi;
use emoji_view::EmojiUi;
use ports_view::PortsUi;
use process_view::{ProcessSort, ProcessUi};
use quicklinks_view::{QuicklinksLink, QuicklinksUi};
use schedule_view::ScheduleUi;
use settings::{SettingsSection, SettingsState, SettingsUiState, settings_view};
use shortcut_ui::{AppShortcutSlot, ShortcutRecorderModel, ShortcutRegistry, format_shortcut_hint};
use snippets_view::{SnippetArgPrompt, SnippetEditorState, SnippetSubview};
use theme::{Palette, ThemeCache, list_available_themes};

/// The default panel width (the user can drag it wider or narrower; see `launcher_width`).
#[cfg(test)]
pub(crate) const LAUNCHER_WIDTH: f32 = launch_core::LAUNCHER_DEFAULT_WIDTH as f32;
pub(crate) const LAUNCHER_HEIGHT: f32 = 474.0;
/// The panel grows to this while clipboard Quick Look is open, so images read larger. It
/// still fits a 13" MacBook's visible area; Rune keeps the frame on screen.
pub(crate) const CLIP_ZOOM_WIDTH: f32 = 1120.0;
pub(crate) const CLIP_ZOOM_HEIGHT: f32 = 760.0;
pub(crate) const SETTINGS_WIDTH: f32 = 860.0;
pub(crate) const SETTINGS_HEIGHT: f32 = 680.0;
const ICON_LRU_CAP: usize = 128;
const CLIP_IMAGE_LRU_CAP: usize = 24;
pub(crate) const ROW_HEIGHT: f32 = 40.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct BuiltinCommandMeta {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub glyph: icons::Glyph,
    pub tile_idx: usize,
}

const RESCAN_APPS_ID: &str = "builtin:rescan-apps";

pub(crate) const BUILTIN_COMMANDS: &[BuiltinCommandMeta] = &[
    BuiltinCommandMeta {
        id: "builtin:clipboard",
        title: "Clipboard History",
        subtitle: "Search copied text, links, images & files",
        glyph: icons::Glyph::Clipboard,
        tile_idx: 1,
    },
    BuiltinCommandMeta {
        id: "builtin:snippets",
        title: "Snippets",
        subtitle: "Search, create & expand text snippets",
        glyph: icons::Glyph::Code,
        tile_idx: 4,
    },
    BuiltinCommandMeta {
        id: "builtin:new-snippet",
        title: "New Snippet",
        subtitle: "Create a snippet with keyword & shortcut",
        glyph: icons::Glyph::Plus,
        tile_idx: 2,
    },
    BuiltinCommandMeta {
        id: "builtin:search-quicklinks",
        title: "Search Quicklinks",
        subtitle: "Browse, open & edit saved links",
        glyph: icons::Glyph::Link,
        tile_idx: quicklinks_view::QUICKLINKS_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:create-quicklink",
        title: "Create Quicklink",
        subtitle: "Save a URL with {argument} placeholders",
        glyph: icons::Glyph::Plus,
        tile_idx: quicklinks_view::QUICKLINKS_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:open-notes",
        title: "Open Notes",
        subtitle: "Show the floating notes window",
        glyph: icons::Glyph::TextLines,
        tile_idx: notes_view::NOTES_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:new-note",
        title: "New Note",
        subtitle: "Start a fresh note in the notes window",
        glyph: icons::Glyph::Plus,
        tile_idx: notes_view::NOTES_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:search-notes",
        title: "Search Notes",
        subtitle: "Find a note and open it",
        glyph: icons::Glyph::TextLines,
        tile_idx: notes_view::NOTES_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:toggle-caffeinate",
        title: "Toggle Caffeinate",
        subtitle: if cfg!(target_os = "macos") {
            "Keep this Mac awake or let it sleep"
        } else {
            "Keep this computer awake or let it sleep"
        },
        glyph: icons::Glyph::Cup,
        tile_idx: CAFFEINATE_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:caffeinate-for",
        title: "Caffeinate for…",
        subtitle: if cfg!(target_os = "macos") {
            "Keep Mac awake for a chosen duration"
        } else {
            "Keep this computer awake for a chosen duration"
        },
        glyph: icons::Glyph::Cup,
        tile_idx: CAFFEINATE_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:decaffeinate",
        title: "Decaffeinate",
        subtitle: if cfg!(target_os = "macos") {
            "Allow this Mac to sleep again"
        } else {
            "Allow this computer to sleep again"
        },
        glyph: icons::Glyph::Cup,
        tile_idx: CAFFEINATE_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:system-monitor",
        title: "System Monitor",
        subtitle: "CPU & memory use of running apps",
        glyph: icons::Glyph::Activity,
        tile_idx: process_view::MONITOR_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:open-ports",
        title: "Open Ports",
        subtitle: "Listening ports, port forwards & connections",
        glyph: icons::Glyph::Globe,
        tile_idx: ports_view::PORTS_TILE,
    },
    BuiltinCommandMeta {
        id: displays_view::COMMAND_ID,
        title: "Displays",
        subtitle: "Brightness, contrast, gamma & colour of every monitor",
        glyph: icons::Glyph::Sun,
        tile_idx: displays_view::DISPLAYS_TILE,
    },
    #[cfg(target_os = "macos")]
    BuiltinCommandMeta {
        id: spaces_view::COMMAND_ID,
        title: "Spaces",
        subtitle: "Desktops and their windows, powered by yabai",
        glyph: icons::Glyph::Spaces,
        tile_idx: spaces_view::SPACES_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:define-word",
        title: "Define Word",
        subtitle: "Look up meanings, usage & origins",
        glyph: icons::Glyph::Book,
        tile_idx: dictionary_view::DICTIONARY_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:my-schedule",
        title: "My Schedule",
        subtitle: "Upcoming events from Calendar",
        glyph: icons::Glyph::Calendar,
        tile_idx: schedule_view::SCHEDULE_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:sleep-schedule",
        title: "Sleep Schedule",
        subtitle: "Quit browsers, pause music & sleep at bedtime",
        glyph: icons::Glyph::Moon,
        tile_idx: sleep_view::SLEEP_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:sleep-timer",
        title: "Sleep in 30 Minutes",
        subtitle: "Quit browsers & sleep in 30 min, or type “sleep in 45m”",
        glyph: icons::Glyph::Moon,
        tile_idx: sleep_view::SLEEP_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:emoji",
        title: "Search Emoji & Symbols",
        subtitle: "Search, browse, copy & paste emojis and symbols",
        glyph: icons::Glyph::Smile,
        tile_idx: emoji_view::EMOJI_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:calculator-history",
        title: "Calculator History",
        subtitle: "Copy, paste or edit past calculations",
        glyph: icons::Glyph::Grid,
        tile_idx: calc_history_view::CALC_HISTORY_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:quick-ai",
        title: "Quick AI",
        subtitle: "Ask an AI model and stream the answer",
        glyph: icons::Glyph::Sparkle,
        tile_idx: AI_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:search-ai-chats",
        title: "Search AI Chats",
        subtitle: "Browse, resume & pin saved AI conversations",
        glyph: icons::Glyph::Sparkle,
        tile_idx: AI_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:kill-process",
        title: "Kill Process",
        subtitle: "Quit or force quit a running app",
        glyph: icons::Glyph::XCircle,
        tile_idx: process_view::KILL_TILE,
    },
    BuiltinCommandMeta {
        id: "builtin:settings",
        title: "Launch Settings",
        subtitle: "Configure preferences, themes & commands",
        glyph: icons::Glyph::Gear,
        tile_idx: 0,
    },
    BuiltinCommandMeta {
        id: "builtin:quit-launch",
        title: "Quit Launch",
        subtitle: "Exit the launcher and release its shortcuts",
        glyph: icons::Glyph::Power,
        tile_idx: 0,
    },
    BuiltinCommandMeta {
        id: "builtin:setup-permissions",
        title: "Set Up Permissions",
        subtitle: if cfg!(target_os = "macos") {
            "Allow Accessibility, Input Monitoring & Calendar in one go"
        } else {
            "Check status of hotkeys, clipboard, paste and system features"
        },
        glyph: icons::Glyph::Shield,
        tile_idx: 4,
    },
    BuiltinCommandMeta {
        id: RESCAN_APPS_ID,
        title: "Rescan Applications",
        subtitle: "Find newly installed apps",
        glyph: icons::Glyph::Restart,
        tile_idx: 0,
    },
    BuiltinCommandMeta {
        id: "builtin:cycle-theme",
        title: "Cycle Theme",
        subtitle: "Switch to the next available color theme",
        glyph: icons::Glyph::Palette,
        tile_idx: 5,
    },
    BuiltinCommandMeta {
        id: "builtin:import-raycast",
        title: "Import from Raycast",
        subtitle: "Import snippets, quicklinks, notes & hotkeys",
        glyph: icons::Glyph::Download,
        tile_idx: 1,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:windows",
        title: "Switch Windows",
        subtitle: "Search and focus open Hyprland windows",
        glyph: icons::Glyph::Window,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:binds",
        title: "Key Bindings",
        subtitle: "Search your Hyprland key bindings",
        glyph: icons::Glyph::Keyboard,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:workspaces",
        title: "Workspaces",
        subtitle: "Switch workspaces and scratchpads",
        glyph: icons::Glyph::Grid,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:window-actions",
        title: "Window Actions",
        subtitle: "Float, fullscreen, pin, centre or move the last window",
        glyph: icons::Glyph::Expand,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:layouts",
        title: "Keyboard Layouts",
        subtitle: "Switch the active keyboard layout",
        glyph: icons::Glyph::Keyboard,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:wallpapers",
        title: "Wallpapers",
        subtitle: "Pick a wallpaper with hyprpaper",
        glyph: icons::Glyph::Image,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:config-errors",
        title: "Hyprland Config",
        subtitle: "Check config errors and reload Hyprland",
        glyph: icons::Glyph::Info,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:scratchpad",
        title: "Toggle Scratchpad",
        subtitle: "Show or hide the Hyprland special workspace",
        glyph: icons::Glyph::EyeOff,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:reload-config",
        title: "Reload Hyprland Config",
        subtitle: "Re-read your Hyprland configuration",
        glyph: icons::Glyph::Restart,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:toggle-gaps",
        title: "Toggle Gaps",
        subtitle: "Turn Hyprland window gaps off or back on",
        glyph: icons::Glyph::Grid,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:toggle-animations",
        title: "Toggle Animations",
        subtitle: "Turn Hyprland animations off or back on",
        glyph: icons::Glyph::Sparkle,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(target_os = "linux")]
    BuiltinCommandMeta {
        id: "hypr:night-light",
        title: "Toggle Night Light",
        subtitle: "Toggle warmer display colours via hyprsunset",
        glyph: icons::Glyph::Moon,
        tile_idx: hypr_view::HYPR_TILE,
    },
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    BuiltinCommandMeta {
        id: "system:lock-screen",
        title: "Lock Screen",
        subtitle: "Lock this session",
        glyph: icons::Glyph::Lock,
        tile_idx: 4,
    },
    BuiltinCommandMeta {
        id: "system:log-out",
        title: "Log Out",
        subtitle: if cfg!(target_os = "macos") {
            "Log out of the current macOS account"
        } else {
            "End this desktop session"
        },
        glyph: icons::Glyph::LogOut,
        tile_idx: 3,
    },
    BuiltinCommandMeta {
        id: "system:restart",
        title: "Restart",
        subtitle: if cfg!(target_os = "macos") {
            "Restart this Mac"
        } else {
            "Restart this computer"
        },
        glyph: icons::Glyph::Restart,
        tile_idx: 3,
    },
    BuiltinCommandMeta {
        id: "system:shut-down",
        title: "Shut Down",
        subtitle: if cfg!(target_os = "macos") {
            "Shut down this Mac"
        } else {
            "Shut down this computer"
        },
        glyph: icons::Glyph::Power,
        tile_idx: 0,
    },
    BuiltinCommandMeta {
        id: "system:sleep",
        title: "Sleep",
        subtitle: if cfg!(target_os = "macos") {
            "Put this Mac to sleep"
        } else {
            "Suspend this computer"
        },
        glyph: icons::Glyph::Moon,
        tile_idx: 4,
    },
    #[cfg(target_os = "macos")]
    BuiltinCommandMeta {
        id: "system:screen-saver",
        title: "Start Screen Saver",
        subtitle: "Start the macOS screen saver",
        glyph: icons::Glyph::Monitor,
        tile_idx: 1,
    },
    BuiltinCommandMeta {
        id: "system:empty-trash",
        title: if cfg!(target_os = "windows") {
            "Empty Recycle Bin"
        } else {
            "Empty Trash"
        },
        subtitle: if cfg!(target_os = "macos") {
            "Empty the macOS Trash"
        } else if cfg!(target_os = "windows") {
            "Empty the Recycle Bin on every drive"
        } else {
            "Empty the Trash"
        },
        glyph: icons::Glyph::Trash,
        tile_idx: 0,
    },
    BuiltinCommandMeta {
        id: "system:quit-all-apps",
        title: "Quit All Apps",
        subtitle: "Quit all open applications",
        glyph: icons::Glyph::XCircle,
        tile_idx: 0,
    },
    #[cfg(target_os = "macos")]
    BuiltinCommandMeta {
        id: "system:hide-all-apps",
        title: "Hide All Apps",
        subtitle: "Hide all open windows to show the desktop",
        glyph: icons::Glyph::EyeOff,
        tile_idx: 2,
    },
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LauncherMode {
    #[default]
    Root,
    Clipboard,
    Snippets,
    Notes,
    Quicklinks,
    Caffeinate,
    Processes,
    Ports,
    Displays,
    Dictionary,
    Schedule,
    Sleep,
    Emoji,
    CalcHistory,
    QuickAi,
    #[cfg(target_os = "linux")]
    Hypr,
    #[cfg(target_os = "macos")]
    Spaces,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ActionPanelState {
    pub(crate) open: bool,
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) anchor: Option<[f32; 2]>,
}

impl ActionPanelState {
    pub(crate) fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.query.focused = false;
        self.picked = 0;
        self.anchor = None;
    }
}

/// What Rune's text slots hold at launch.
const SANS_FAMILY: &str = "Inter";
const MONO_SLOT: &str = "ui-monospace";

struct ImageLru<K> {
    cap: usize,
    order: VecDeque<K>,
    entries: HashMap<K, Image>,
}

impl<K: Eq + Hash + Clone> ImageLru<K> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            order: VecDeque::new(),
            entries: HashMap::new(),
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }

    fn get_or_load(&mut self, key: K, load_fn: impl FnOnce(&K) -> Image) -> Image {
        if let Some(img) = self.entries.get(&key) {
            let img = img.clone();
            if let Some(pos) = self.order.iter().position(|k| k == &key)
                && let Some(moved) = self.order.remove(pos)
            {
                self.order.push_back(moved);
            }
            return img;
        }
        let img = load_fn(&key);
        if self.order.len() >= self.cap
            && let Some(evicted) = self.order.pop_front()
        {
            self.entries.remove(&evicted);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, img.clone());
        img
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct HyprShowSnapshot {
    config_rev: u64,
    border: Option<launch_core::theme_file::Rgb>,
    rounding: Option<f32>,
}

pub struct Launcher {
    mode: LauncherMode,
    query: TextEdit,
    root_apps: Vec<SearchItem>,
    items: Arc<Vec<SearchItem>>,
    app_count: usize,
    filtered: Vec<usize>,
    pinned_count: usize,
    answer: Option<AnswerCard>,
    filter_version: u64,
    picked: usize,
    me: AppHandle<Launcher>,
    settings: AppHandle<SettingsState>,
    icon_cache: Option<ImageCache>,
    icon_lru: RefCell<ImageLru<PathBuf>>,
    clip_image_lru: RefCell<ImageLru<PathBuf>>,
    search: Latest<SearchOutput>,
    fx: currency_rates::FxRates,
    updates: updates::Updates,
    use_latest: bool,
    fixed_now: Option<ZonedDateTime>,
    prefs: UserPrefs,
    data_dir: PathBuf,
    persist_prefs: bool,
    recents: RecentsStore,
    last_hidden_at: Option<Instant>,
    last_window_size: Cell<(f32, f32)>,
    /// The panel's frame in global screen points (`El::on_screen_layout`), so Quick Look can
    /// grow it around its centre.
    screen_rect: Cell<Option<[f32; 4]>>,
    /// While a side edge is dragged: the width and pointer x (screen points) at the press.
    width_drag: Option<(f32, f32)>,
    pub(crate) theme_cache: RefCell<ThemeCache>,
    /// GTK's font and icon theme, re-read with the theme on each show.
    gtk_look: RefCell<theme::GtkLook>,
    /// The icon theme the loaded app icons came from.
    shown_icon_theme: Option<String>,
    last_system_dark: Cell<bool>,
    /// Linux: Hyprland's window rounding while "Match Hyprland corners and gaps" is on; read
    /// each time the launcher shows (or reused when the live event thread says config hasn't reloaded).
    hypr_rounding: Cell<Option<f32>>,
    #[cfg(target_os = "linux")]
    pub(crate) hypr: hypr_view::HyprUi,
    #[cfg(target_os = "macos")]
    pub(crate) spaces: spaces_view::SpacesUi,
    #[cfg(target_os = "linux")]
    pub(crate) hypr_events: Option<Arc<hyprland::events::Revisions>>,
    #[cfg(target_os = "linux")]
    pub(crate) hypr_top: Option<SearchItem>,
    #[cfg(target_os = "linux")]
    pub(crate) hypr_config_errors: usize,
    #[cfg(target_os = "linux")]
    hypr_show_cache: RefCell<Option<HyprShowSnapshot>>,
    pending_system_confirm: Option<SystemCommand>,
    /// An activation token forwarded by `launch --toggle` (Linux), used by the next show so
    /// compositors with focus-stealing prevention (GNOME) let the launcher take focus.
    pending_activation: Option<String>,
    /// The native launcher window, once Rune has created it (never in headless runs).
    window: Option<WindowHandle>,
    /// Linux without data-control (GNOME): a hash of the clipboard as it was when the launcher
    /// last opened, so an unchanged clipboard isn't saved again on every open.
    #[cfg(target_os = "linux")]
    seen_clipboard_on_open: Option<u64>,
    root_flash: Option<String>,
    pub(crate) clipboard_query: TextEdit,
    pub(crate) clipboard_store: Arc<Mutex<ClipboardStore>>,
    pub(crate) clipboard_revision: Arc<AtomicU64>,
    seen_clipboard_revision: u64,
    pub(crate) clipboard_filter: ClipboardFilter,
    pub(crate) clipboard_filter_open: bool,
    /// A global shortcut opens Clipboard History without a parent page.
    clipboard_from_shortcut: bool,
    /// In-app Quick Look: the clipboard item fills the whole panel (⌘L).
    pub(crate) clip_zoom: bool,
    pub(crate) clipboard_filtered: Vec<usize>,
    pub(crate) clipboard_filter_version: u64,
    pub(crate) clipboard_picked: usize,
    watcher: ClipboardWatcher,
    watcher_waker: Option<Waker>,
    pub(crate) snippet_query: TextEdit,
    pub(crate) snippet_store: Arc<Mutex<SnippetStore>>,
    pub(crate) snippet_revision: Arc<AtomicU64>,
    seen_snippet_revision: u64,
    pub(crate) snippet_filter: SnippetFilter,
    pub(crate) snippet_filter_open: bool,
    pub(crate) snippet_filtered: Vec<usize>,
    pub(crate) snippet_filter_version: u64,
    pub(crate) snippet_picked: usize,
    pub(crate) snippet_subview: SnippetSubview,
    pub(crate) expansion_status: ExpansionStatus,
    keyword_expander: KeywordExpander,
    shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
    tray_slot: Arc<Mutex<Option<Tray>>>,
    pub(crate) action_panel: ActionPanelState,
    pub(crate) notes: notes_view::NotesLink,
    pub(crate) notes_search: notes_view::NotesSearch,
    pub(crate) ql_link: QuicklinksLink,
    pub(crate) ql: QuicklinksUi,
    seen_quicklink_revision: u64,
    pub(crate) caffeine: CaffeinateLink,
    pub(crate) caff: CaffeinateUi,
    pub(crate) procs: ProcessUi,
    pub(crate) ports: PortsUi,
    pub(crate) displays: DisplaysUi,
    pub(crate) dict: DictionaryUi,
    pub(crate) schedule: ScheduleUi,
    pub(crate) bedtime: sleep_view::BedtimeUi,
    pub(crate) emoji: EmojiUi,
    pub(crate) calc: CalcHistoryUi,
    pub(crate) ai: AiUi,
    pub(crate) ai_revision: Arc<AtomicU64>,
    seen_ai_revision: u64,
    seen_caffeine_revision: u64,
    pub(crate) caff_top: Option<SearchItem>,
    /// Virtual notch overlays: toasts, Caffeinate status, panel hotkey.
    pub(crate) notch: notch_host::NotchLink,
    /// Web search rows above (`!bang`) and below (fallback) the filtered items.
    pub(crate) web_top: Vec<SearchItem>,
    pub(crate) web_bottom: Vec<SearchItem>,
    /// True while a native OS drag-out session (e.g. clipboard image/file drag) is active.
    pub(crate) dragging_out: bool,
    /// True while a native file dialog owned by the launcher window is open (so focus loss
    /// doesn't close the launcher and cancel the dialog).
    pub(crate) picking_file: bool,
    /// Deferred focus-loss hide requested while `dragging_out` was active.
    pub(crate) close_after_drag: bool,
    /// PID of the last frontmost external app observed before or while Launch opened.
    pub(crate) last_active_app_pid: Option<i32>,
    /// The app that was frontmost when the user last switched desktops (Spaces). Until another
    /// app comes to the front it may only have windows on the old desktop, so closing the
    /// launcher must not activate it (macOS would switch back to that desktop).
    space_stale_pid: Option<i32>,
    /// What to do with AppKit key-window focus right after the launcher panel orders out.
    pub(crate) close_focus_policy: CloseFocusPolicy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CloseFocusPolicy {
    /// Leave focus with whatever window/app just took it (blur click, Settings, Notes).
    #[default]
    LeaveFocus,
    /// Return key-window focus to the previously active external app (paste, copy, Esc, toggle).
    RestorePrevious,
    /// Drop stray key focus from Launch's non-activating panels without pulling focus back to the
    /// old app (when launching another app, URL, file, or system command).
    DeactivateIfPanelKey,
}

/// Whether a built-in command can run in this session: Hyprland's commands (and Quit All Apps,
/// which closes windows through it) are left out on other Linux desktops such as GNOME, and
/// My Schedule is macOS-only in live runs.
fn command_works_here(id: &str) -> bool {
    if id == "builtin:my-schedule" {
        return cfg!(target_os = "macos") || cfg!(test) || rune::is_headless();
    }
    !(cfg!(target_os = "linux") && (id.starts_with("hypr:") || id == "system:quit-all-apps"))
        || hyprland_session()
}

/// Running under Hyprland. Tests and headless scenes count as Hyprland so its screens show.
pub(crate) fn hyprland_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        cfg!(test) || rune::is_headless() || hyprland::socket().is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[cfg(target_os = "linux")]
fn hypr_command_for_id(id: &str, night_light_kelvin: u32) -> Option<HyprCommand> {
    Some(match id {
        "hypr:windows" => HyprCommand::SwitchWindows,
        "hypr:binds" => HyprCommand::KeyBindings,
        "hypr:workspaces" => HyprCommand::Workspaces,
        "hypr:window-actions" => HyprCommand::WindowActions,
        "hypr:layouts" => HyprCommand::KeyboardLayouts,
        "hypr:wallpapers" => HyprCommand::Wallpapers,
        "hypr:config-errors" => HyprCommand::ConfigErrors,
        "hypr:scratchpad" => HyprCommand::ToggleScratchpad,
        "hypr:reload-config" => HyprCommand::ReloadConfig,
        "hypr:toggle-gaps" => HyprCommand::ToggleGaps,
        "hypr:toggle-animations" => HyprCommand::ToggleAnimations,
        "hypr:night-light" => HyprCommand::ToggleNightLight {
            kelvin: night_light_kelvin,
        },
        _ => return None,
    })
}

#[cfg(test)]
fn builtin_command_items(
    data_dir: &Path,
    prefs: &UserPrefs,
    caffeine: &CaffeinateLink,
    now_secs: i64,
) -> Vec<SearchItem> {
    builtin_command_items_with(data_dir, prefs, caffeine, now_secs, 0)
}

fn builtin_command_items_with(
    data_dir: &Path,
    prefs: &UserPrefs,
    caffeine: &CaffeinateLink,
    now_secs: i64,
    hypr_config_errors: usize,
) -> Vec<SearchItem> {
    let caff_status = caffeine.state_at(now_secs).status_label(now_secs);
    let mut items: Vec<SearchItem> = list_available_themes(data_dir)
        .into_iter()
        .filter_map(|entry| {
            let id_lower = entry.id.to_ascii_lowercase();
            let item_id = format!("theme:{id_lower}");
            if !prefs.command_pref(&item_id).enabled {
                return None;
            }
            let label_lower = entry.label.to_ascii_lowercase();
            let subtitle = if entry.bundled {
                "Bundled".to_owned()
            } else {
                "Custom".to_owned()
            };
            Some(SearchItem {
                id: ItemId(item_id),
                kind: ItemKind::App,
                title: format!("Theme: {}", entry.label),
                subtitle,
                icon: IconRef::Symbol("T"),
                keywords: vec![
                    "theme".to_owned(),
                    id_lower,
                    label_lower,
                    "appearance".to_owned(),
                ],
                actions: vec![Action::SetTheme(ThemeRef::new(entry.id))],
            })
        })
        .collect();

    for meta in BUILTIN_COMMANDS {
        if !prefs.command_pref(meta.id).enabled || !command_works_here(meta.id) {
            continue;
        }
        let (keywords, action, symbol) = match meta.id {
            "builtin:clipboard" => (
                vec![
                    "clipboard".to_owned(),
                    "history".to_owned(),
                    "paste".to_owned(),
                    "copy".to_owned(),
                ],
                Action::OpenClipboardHistory,
                "C",
            ),
            "builtin:snippets" => (
                vec![
                    "snippets".to_owned(),
                    "snippet".to_owned(),
                    "expand".to_owned(),
                    "template".to_owned(),
                ],
                Action::OpenSnippets,
                "S",
            ),
            "builtin:new-snippet" => (
                vec![
                    "new snippet".to_owned(),
                    "create snippet".to_owned(),
                    "add snippet".to_owned(),
                ],
                Action::CreateSnippet,
                "+",
            ),
            "builtin:search-quicklinks" => (
                vec![
                    "quicklinks".to_owned(),
                    "quicklink".to_owned(),
                    "links".to_owned(),
                    "bookmarks".to_owned(),
                ],
                Action::SearchQuicklinks,
                "Q",
            ),
            "builtin:create-quicklink" => (
                vec![
                    "new quicklink".to_owned(),
                    "create quicklink".to_owned(),
                    "add quicklink".to_owned(),
                    "bookmark".to_owned(),
                ],
                Action::CreateQuicklink,
                "+",
            ),
            "builtin:open-notes" => (
                vec![
                    "notes".to_owned(),
                    "note".to_owned(),
                    "sticky".to_owned(),
                    "scratchpad".to_owned(),
                ],
                Action::OpenNotes,
                "N",
            ),
            "builtin:new-note" => (
                vec![
                    "new note".to_owned(),
                    "create note".to_owned(),
                    "add note".to_owned(),
                ],
                Action::CreateNote,
                "+",
            ),
            "builtin:search-notes" => (
                vec![
                    "search notes".to_owned(),
                    "find note".to_owned(),
                    "browse notes".to_owned(),
                    "notes".to_owned(),
                ],
                Action::SearchNotes,
                "N",
            ),
            "builtin:toggle-caffeinate" => (
                vec![
                    "caffeinate".to_owned(),
                    "awake".to_owned(),
                    "sleep".to_owned(),
                    "coffee".to_owned(),
                    "amphetamine".to_owned(),
                ],
                Action::ToggleCaffeinate,
                "caff",
            ),
            "builtin:caffeinate-for" => (
                vec![
                    "caffeinate".to_owned(),
                    "awake".to_owned(),
                    "timer".to_owned(),
                    "duration".to_owned(),
                    "keep awake".to_owned(),
                ],
                Action::CaffeinateMenu,
                "caff",
            ),
            "builtin:decaffeinate" => (
                vec![
                    "decaffeinate".to_owned(),
                    "sleep".to_owned(),
                    "stop caffeinate".to_owned(),
                    "allow sleep".to_owned(),
                ],
                Action::Decaffeinate,
                "caff",
            ),
            "builtin:system-monitor" => (
                vec![
                    "system monitor".to_owned(),
                    "activity monitor".to_owned(),
                    "cpu".to_owned(),
                    "memory".to_owned(),
                    "ram".to_owned(),
                    "usage".to_owned(),
                    "task manager".to_owned(),
                ],
                Action::SystemMonitor,
                "M",
            ),
            "builtin:open-ports" => (
                vec![
                    "ports".to_owned(),
                    "open ports".to_owned(),
                    "listening".to_owned(),
                    "network".to_owned(),
                    "localhost".to_owned(),
                    "port forwarding".to_owned(),
                    "tunnel".to_owned(),
                    "lsof".to_owned(),
                    "netstat".to_owned(),
                ],
                Action::OpenPorts,
                "P",
            ),
            displays_view::COMMAND_ID => (
                [
                    "displays",
                    "brightness",
                    "monitor brightness",
                    "screen brightness",
                    "gamma",
                    "contrast",
                    "colour temperature",
                    "color temperature",
                    "warmth",
                    "dim",
                    "external monitor",
                    "ddc",
                    "betterdisplay",
                ]
                .map(str::to_owned)
                .to_vec(),
                Action::Displays,
                "D",
            ),
            #[cfg(target_os = "macos")]
            spaces_view::COMMAND_ID => (
                vec![
                    "spaces".to_owned(),
                    "yabai".to_owned(),
                    "mission control".to_owned(),
                    "desktops".to_owned(),
                    "windows".to_owned(),
                    "switch window".to_owned(),
                    "tiling".to_owned(),
                ],
                Action::Spaces,
                "S",
            ),
            "builtin:define-word" => (
                vec![
                    "define".to_owned(),
                    "define word".to_owned(),
                    "dictionary".to_owned(),
                    "definition".to_owned(),
                    "meaning".to_owned(),
                    "lookup".to_owned(),
                    "look up".to_owned(),
                    "dict".to_owned(),
                ],
                Action::Define,
                "D",
            ),
            "builtin:my-schedule" => (
                vec![
                    "schedule".to_owned(),
                    "my schedule".to_owned(),
                    "agenda".to_owned(),
                    "calendar".to_owned(),
                    "events".to_owned(),
                    "meetings".to_owned(),
                    "upcoming".to_owned(),
                ],
                Action::MySchedule,
                "S",
            ),
            "builtin:sleep-schedule" => (
                vec![
                    "sleep schedule".to_owned(),
                    "bedtime".to_owned(),
                    "sleep".to_owned(),
                    "routine".to_owned(),
                    "schedule".to_owned(),
                    "wind down".to_owned(),
                    "quit browsers".to_owned(),
                    "close browsers".to_owned(),
                    "night".to_owned(),
                ],
                Action::SleepSchedule,
                "Z",
            ),
            "builtin:sleep-timer" => (
                vec![
                    "sleep timer".to_owned(),
                    "sleep in".to_owned(),
                    "sleep later".to_owned(),
                    "timer".to_owned(),
                    "bedtime".to_owned(),
                    "close browsers".to_owned(),
                ],
                Action::SleepTimerIn(sleep_view::DEFAULT_TIMER_MINUTES),
                "Z",
            ),
            "builtin:emoji" => (
                vec![
                    "emoji".to_owned(),
                    "emojis".to_owned(),
                    "symbol".to_owned(),
                    "symbols".to_owned(),
                    "smiley".to_owned(),
                    "smilies".to_owned(),
                    "emoticon".to_owned(),
                    "unicode".to_owned(),
                    "picker".to_owned(),
                    "character".to_owned(),
                    "glyph".to_owned(),
                ],
                Action::SearchEmoji,
                "E",
            ),
            "builtin:calculator-history" => (
                vec![
                    "calculator history".to_owned(),
                    "calculator".to_owned(),
                    "calc".to_owned(),
                    "calculations".to_owned(),
                    "math".to_owned(),
                    "history".to_owned(),
                    "results".to_owned(),
                ],
                Action::CalculatorHistory,
                "C",
            ),
            "builtin:quick-ai" => (
                vec![
                    "ai".to_owned(),
                    "quick ai".to_owned(),
                    "ask ai".to_owned(),
                    "chat".to_owned(),
                    "llm".to_owned(),
                    "gpt".to_owned(),
                    "prompt".to_owned(),
                ],
                Action::QuickAi,
                "A",
            ),
            "builtin:search-ai-chats" => (
                vec![
                    "ai".to_owned(),
                    "chats".to_owned(),
                    "conversations".to_owned(),
                    "history".to_owned(),
                    "pinned".to_owned(),
                    "ask ai".to_owned(),
                ],
                Action::SearchAiChats,
                "H",
            ),
            "builtin:kill-process" => (
                vec![
                    "kill".to_owned(),
                    "kill process".to_owned(),
                    "force quit".to_owned(),
                    "quit app".to_owned(),
                    "process".to_owned(),
                    "task manager".to_owned(),
                ],
                Action::KillProcess,
                "K",
            ),
            "builtin:settings" => (
                vec![
                    "settings".to_owned(),
                    "preferences".to_owned(),
                    "config".to_owned(),
                    "configure".to_owned(),
                ],
                Action::OpenSettings,
                "G",
            ),
            "builtin:quit-launch" => (
                vec!["quit".to_owned(), "exit".to_owned()],
                Action::QuitLaunch,
                "Q",
            ),
            "builtin:setup-permissions" => (
                vec![
                    "permissions".to_owned(),
                    "set up permissions".to_owned(),
                    "setup".to_owned(),
                    "accessibility".to_owned(),
                    "input monitoring".to_owned(),
                    "privacy".to_owned(),
                    "allow".to_owned(),
                    "grant".to_owned(),
                ],
                Action::SetUpPermissions,
                "P",
            ),
            RESCAN_APPS_ID => (
                vec![
                    "rescan".to_owned(),
                    "rescan apps".to_owned(),
                    "refresh apps".to_owned(),
                    "reload apps".to_owned(),
                    "reindex".to_owned(),
                    "applications".to_owned(),
                    "find apps".to_owned(),
                ],
                Action::RescanApps,
                "R",
            ),
            "builtin:cycle-theme" => (
                vec![
                    "cycle theme".to_owned(),
                    "next theme".to_owned(),
                    "switch theme".to_owned(),
                    "theme".to_owned(),
                ],
                Action::CycleTheme,
                "T",
            ),
            "builtin:import-raycast" => (
                vec![
                    "import".to_owned(),
                    "raycast".to_owned(),
                    "snippets".to_owned(),
                    "quicklinks".to_owned(),
                    "migrate".to_owned(),
                ],
                Action::ImportFromRaycast,
                "I",
            ),
            "system:lock-screen" => (
                vec![
                    "lock".to_owned(),
                    "lock screen".to_owned(),
                    "screen lock".to_owned(),
                    "system".to_owned(),
                    "session".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::LockScreen),
                "L",
            ),
            "system:log-out" => (
                vec![
                    "log out".to_owned(),
                    "logout".to_owned(),
                    "sign out".to_owned(),
                    "system".to_owned(),
                    "session".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::LogOut),
                "L",
            ),
            "system:restart" => (
                vec![
                    "restart".to_owned(),
                    "reboot".to_owned(),
                    "system".to_owned(),
                    "power".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::Restart),
                "R",
            ),
            "system:shut-down" => (
                vec![
                    "shut down".to_owned(),
                    "shutdown".to_owned(),
                    "power off".to_owned(),
                    "turn off".to_owned(),
                    "halt".to_owned(),
                    "system".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::ShutDown),
                "P",
            ),
            "system:sleep" => (
                vec![
                    "sleep".to_owned(),
                    "suspend".to_owned(),
                    "standby".to_owned(),
                    "system".to_owned(),
                    "power".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::Sleep),
                "Z",
            ),
            "system:screen-saver" => (
                vec![
                    "screen saver".to_owned(),
                    "screensaver".to_owned(),
                    "saver".to_owned(),
                    "system".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::ScreenSaver),
                "S",
            ),
            "system:empty-trash" => (
                {
                    let mut kws = vec![
                        "empty trash".to_owned(),
                        "trash".to_owned(),
                        "bin".to_owned(),
                        "clean".to_owned(),
                        "system".to_owned(),
                    ];
                    if cfg!(target_os = "windows") {
                        kws.extend(["empty recycle bin".to_owned(), "recycle bin".to_owned()]);
                    }
                    kws
                },
                Action::SystemCommand(SystemCommand::EmptyTrash),
                "T",
            ),
            "system:quit-all-apps" => (
                vec![
                    "quit all".to_owned(),
                    "quit all apps".to_owned(),
                    "close all".to_owned(),
                    "close apps".to_owned(),
                    "system".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::QuitAllApps),
                "Q",
            ),
            "system:hide-all-apps" => (
                vec![
                    "hide all".to_owned(),
                    "hide all apps".to_owned(),
                    "show desktop".to_owned(),
                    "desktop".to_owned(),
                    "minimize".to_owned(),
                    "system".to_owned(),
                ],
                Action::SystemCommand(SystemCommand::HideAllApps),
                "H",
            ),
            #[cfg(target_os = "linux")]
            id if id.starts_with("hypr:") => {
                let Some(cmd) = hypr_command_for_id(id, prefs.notch.night_light_kelvin) else {
                    continue;
                };
                let kws: Vec<&str> = match id {
                    "hypr:windows" => vec![
                        "windows",
                        "switch windows",
                        "window switcher",
                        "focus",
                        "hyprland",
                    ],
                    "hypr:binds" => vec![
                        "key bindings",
                        "keybindings",
                        "keybinds",
                        "shortcuts",
                        "binds",
                        "hyprland",
                    ],
                    "hypr:workspaces" => vec![
                        "workspaces",
                        "workspace",
                        "scratchpad",
                        "special",
                        "hyprland",
                    ],
                    "hypr:window-actions" => vec![
                        "window actions",
                        "float",
                        "fullscreen",
                        "pin",
                        "center",
                        "move window",
                        "hyprland",
                    ],
                    "hypr:layouts" => vec![
                        "keyboard layout",
                        "layouts",
                        "xkb",
                        "keymap",
                        "input",
                        "hyprland",
                    ],
                    "hypr:wallpapers" => vec![
                        "wallpaper",
                        "wallpapers",
                        "background",
                        "hyprpaper",
                        "hyprland",
                    ],
                    "hypr:config-errors" => vec![
                        "hyprland config",
                        "config errors",
                        "errors",
                        "reload",
                        "hyprland",
                    ],
                    "hypr:scratchpad" => vec![
                        "scratchpad",
                        "special workspace",
                        "toggle scratchpad",
                        "hyprland",
                    ],
                    "hypr:reload-config" => vec!["reload config", "reload hyprland", "hyprland"],
                    "hypr:toggle-gaps" => vec!["toggle gaps", "gaps", "hyprland"],
                    "hypr:toggle-animations" => vec!["toggle animations", "animations", "hyprland"],
                    "hypr:night-light" => vec![
                        "night light",
                        "hyprsunset",
                        "blue light",
                        "temperature",
                        "warm",
                        "hyprland",
                    ],
                    _ => vec!["hyprland"],
                };
                (
                    kws.into_iter().map(str::to_owned).collect(),
                    Action::Hypr(cmd),
                    "H",
                )
            }
            _ => continue,
        };
        if let Action::SystemCommand(cmd) = action
            && !system_cmd::supported(cmd)
        {
            continue;
        }
        let subtitle = match (meta.id, caff_status.as_deref()) {
            ("builtin:toggle-caffeinate", Some(label)) => {
                format!("{label} — press Enter to stop")
            }
            ("builtin:decaffeinate", Some(label)) => format!("Stop ({label})"),
            ("hypr:config-errors", _) if hypr_config_errors == 1 => {
                "Hyprland config has 1 error".to_owned()
            }
            ("hypr:config-errors", _) if hypr_config_errors > 1 => {
                format!("Hyprland config has {hypr_config_errors} errors")
            }
            _ => meta.subtitle.to_owned(),
        };
        let kind = if matches!(action, Action::SystemCommand(_)) {
            ItemKind::SystemCommand
        } else {
            ItemKind::Builtin
        };
        items.push(SearchItem {
            id: ItemId(meta.id.to_owned()),
            kind,
            title: meta.title.to_owned(),
            subtitle,
            icon: IconRef::Symbol(symbol),
            keywords,
            actions: vec![action],
        });
    }
    items
}

fn aliases_map(prefs: &UserPrefs) -> HashMap<String, String> {
    prefs
        .commands
        .iter()
        .filter_map(|(id, pref)| {
            let alias = pref.alias.trim();
            (pref.enabled && !alias.is_empty()).then(|| (id.clone(), alias.to_owned()))
        })
        .collect()
}

fn snippet_search_items(store: &Arc<Mutex<SnippetStore>>) -> Vec<SearchItem> {
    let guard = store.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .items()
        .iter()
        .map(|s| {
            let mut kws = Vec::new();
            if !s.keyword.is_empty() {
                kws.push(s.keyword.clone());
            }
            kws.extend(s.tags.iter().cloned());

            let subtitle = match (
                (!s.keyword.is_empty()).then_some(s.keyword.as_str()),
                s.shortcut.as_deref().filter(|sc| !sc.is_empty()),
            ) {
                (Some(kw), Some(sc)) => {
                    format!("Snippet · {kw} · {}", format_shortcut_hint(sc))
                }
                (Some(kw), None) => format!("Snippet · {kw}"),
                (None, Some(sc)) => format!("Snippet · {}", format_shortcut_hint(sc)),
                (None, None) => "Snippet".to_owned(),
            };

            SearchItem {
                id: ItemId(format!("snippet:{}", s.id)),
                kind: ItemKind::Snippet,
                title: s.title.clone(),
                subtitle,
                icon: IconRef::Symbol("S"),
                keywords: kws,
                actions: vec![Action::RunSnippet(s.id.clone())],
            }
        })
        .collect()
}

/// The Rescan command says how many apps the last scan found, so a rescan shows its result.
fn rescan_subtitle(app_count: usize) -> String {
    match app_count {
        1 => "1 app found · look again for newly installed apps".to_owned(),
        n => format!("{n} apps found · look again for newly installed apps"),
    }
}

#[expect(clippy::too_many_arguments)]
fn merge_items(
    apps: &[SearchItem],
    snippet_store: &Arc<Mutex<SnippetStore>>,
    ql_link: &QuicklinksLink,
    caffeine: &CaffeinateLink,
    now_secs: i64,
    data_dir: &Path,
    prefs: &UserPrefs,
    hypr_config_errors: usize,
    update_items: Vec<SearchItem>,
) -> (usize, Arc<Vec<SearchItem>>) {
    let app_count = apps.len();
    let mut combined = apps.to_vec();
    combined.extend(
        builtin_command_items_with(data_dir, prefs, caffeine, now_secs, hypr_config_errors)
            .into_iter()
            .map(|mut item| {
                if item.id.0 == RESCAN_APPS_ID {
                    item.subtitle = rescan_subtitle(app_count);
                }
                item
            }),
    );
    combined.extend(snippet_search_items(snippet_store));
    combined.extend(quicklinks_view::quicklink_search_items(ql_link));
    combined.extend(update_items);
    if cfg!(any(target_os = "macos", test)) {
        combined.extend(launch_search::system_settings::items());
    }
    (app_count, Arc::new(combined))
}

pub(crate) fn is_compact_collapsed(s: &Launcher) -> bool {
    s.prefs.window_mode == WindowMode::Compact
        && s.mode == LauncherMode::Root
        && s.query.text.trim().is_empty()
        && !s.action_panel.open
        && s.ql.prompt.is_none()
}

/// The root view's sizes for a launcher style, already scaled. Minimal is walker / wofi /
/// fuzzel-like: a tighter header, short icon-and-name rows and an accent border.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LauncherMetrics {
    pub minimal: bool,
    pub header_h: f32,
    pub header_px: f32,
    pub query_size: f32,
    pub query_lh: f32,
    pub row_h: f32,
    pub row_px: f32,
    pub row_radius: f32,
    pub title_size: f32,
    pub icon_scale: f32,
    /// Padding around the result list, and the gap between its sections.
    pub body_pad: f32,
    pub body_gap: f32,
    pub panel_radius: f32,
    pub border_w: f32,
}

impl LauncherMetrics {
    pub(crate) fn for_style(style: LauncherStyle, scale: f32) -> Self {
        match style {
            LauncherStyle::Standard => Self {
                minimal: false,
                header_h: (56.0 * scale).round(),
                header_px: 18.0,
                query_size: 17.0 * scale,
                query_lh: 24.0 * scale,
                row_h: (ROW_HEIGHT * scale).round(),
                row_px: 10.0,
                row_radius: 8.0,
                title_size: 14.0 * scale,
                icon_scale: scale,
                body_pad: 8.0,
                body_gap: 6.0,
                panel_radius: 12.0,
                border_w: 1.0,
            },
            LauncherStyle::Minimal => Self {
                minimal: true,
                header_h: (44.0 * scale).round(),
                header_px: 14.0,
                query_size: 15.0 * scale,
                query_lh: 22.0 * scale,
                row_h: (30.0 * scale).round(),
                row_px: 8.0,
                row_radius: 4.0,
                title_size: 13.5 * scale,
                icon_scale: scale * 0.82,
                body_pad: 6.0,
                body_gap: 2.0,
                panel_radius: 8.0,
                border_w: 2.0,
            },
        }
    }

    /// The collapsed Compact-mode panel: the header plus its border.
    pub(crate) fn collapsed_height(self) -> f32 {
        self.header_h + 2.0 * self.border_w
    }
}

pub(crate) fn should_pop_to_root(
    timeout_secs: u32,
    hidden_at: Option<Instant>,
    now: Instant,
) -> bool {
    timeout_secs > 0
        && hidden_at
            .is_some_and(|t| now.saturating_duration_since(t).as_secs() >= u64::from(timeout_secs))
}

pub(crate) fn is_nav_down(ev: &KeyEvent, style: NavStyle) -> bool {
    ev.key == Key::Down
        || (style == NavStyle::Vim
            && (is_ctrl_char(ev, 'j', "\u{000a}") || is_ctrl_char(ev, 'n', "\u{000e}")))
}

pub(crate) fn is_nav_up(ev: &KeyEvent, style: NavStyle) -> bool {
    ev.key == Key::Up
        || (style == NavStyle::Vim
            && (is_ctrl_char(ev, 'k', "\u{000b}") || is_ctrl_char(ev, 'p', "\u{0010}")))
}

pub(crate) fn clipboard_paste_on_enter(s: &Launcher, shift: bool) -> bool {
    (s.prefs.clipboard_primary == ClipboardPrimaryAction::Paste) ^ shift
}

pub(crate) fn snippet_paste_on_enter(s: &Launcher, shift: bool) -> bool {
    (s.prefs.snippets_primary == ClipboardPrimaryAction::Paste) ^ shift
}

/// Whether a synthetic ⌘V will reach the active app. Without post-event access macOS drops it
/// silently, so this asks for it (a system prompt the first time) and the caller copies instead.
/// Opens an http(s)/mailto link. Rune's `open_url` runs `xdg-open` itself on Linux (a child
/// process), so there Hyprland opens it instead (`url_open`).
pub(crate) fn open_web_link(tx: &mut Tx, url: &str) {
    #[cfg(target_os = "linux")]
    if !cfg!(test) && !rune::is_headless() {
        if let Err(err) = url_open::open(&launch_quicklinks::OpenTarget::Url(url.to_owned()), None)
        {
            eprintln!("launch: {err}");
        }
        return;
    }
    let _ = tx.open_url(url);
}

/// Whether Launch can paste into other apps: Accessibility (post-event access) on macOS,
/// Hyprland sending the shortcut on Linux.
pub(crate) fn paste_access() -> bool {
    #[cfg(target_os = "linux")]
    {
        !rune::is_headless() && hyprland::socket().is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        has_post_event_access()
    }
}

/// Whether Launch can notice keys typed in other apps (snippet keywords): Input Monitoring on
/// macOS. Wayland never lets an app see another app's keystrokes, so never on Linux; Windows
/// has no keyword watcher yet.
pub(crate) fn keystroke_access() -> bool {
    cfg!(not(any(target_os = "linux", target_os = "windows"))) && has_input_monitoring_access()
}

/// Snippet keyword expansion needs [`keystroke_access`], which Linux/Wayland doesn't offer
/// (and Windows doesn't have yet).
pub(crate) const KEYWORD_EXPANSION_SUPPORTED: bool =
    cfg!(not(any(target_os = "linux", target_os = "windows")));

pub(crate) fn can_post_paste() -> bool {
    // Linux: Hyprland sends the paste shortcut (`hyprland::paste_into_active_window`).
    #[cfg(target_os = "linux")]
    if !rune::is_headless() {
        return paste_access();
    }
    static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    has_post_event_access() || {
        // Ask once per run: the system prompt takes keyboard focus, so asking on every paste
        // would swallow whatever the user types next. Set Up Permissions asks again on demand.
        if !ASKED.swap(true, Ordering::AcqRel) {
            let _ = request_post_event_access();
        }
        false
    }
}

impl Launcher {
    #[expect(clippy::too_many_arguments)]
    fn new(
        apps_items: Vec<SearchItem>,
        me: AppHandle<Launcher>,
        settings: AppHandle<SettingsState>,
        prefs: UserPrefs,
        data_dir: PathBuf,
        persist_prefs: bool,
        clipboard_store: Arc<Mutex<ClipboardStore>>,
        clipboard_revision: Arc<AtomicU64>,
        snippet_store: Arc<Mutex<SnippetStore>>,
        snippet_revision: Arc<AtomicU64>,
        shortcut_registry: Arc<Mutex<ShortcutRegistry>>,
        tray_slot: Arc<Mutex<Option<Tray>>>,
        notes: notes_view::NotesLink,
        ql_link: QuicklinksLink,
        caffeine: CaffeinateLink,
        ai_store: Arc<Mutex<AiConversationStore>>,
        ai_revision: Arc<AtomicU64>,
    ) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        let recents = if persist_prefs {
            load_recents(&data_dir)
        } else {
            RecentsStore::default()
        };
        let updates = updates::Updates::default();
        let (app_count, items) = merge_items(
            &apps_items,
            &snippet_store,
            &ql_link,
            &caffeine,
            caffeinate::now_unix_secs(),
            &data_dir,
            &prefs,
            0,
            updates.command_items(&prefs),
        );
        let (initial_filtered, pinned_count) =
            recents.home_indices(&items, app_count, prefs.show_suggestions);
        let initial_clip_indices = {
            let store = clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
            (0..store.items().len()).collect()
        };
        let initial_snip_indices = {
            let store = snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            (0..store.items().len()).collect()
        };
        let seen_clip_rev = clipboard_revision.load(Ordering::Acquire);
        let seen_snip_rev = snippet_revision.load(Ordering::Acquire);
        let seen_ql_rev = ql_link.revision();
        let seen_caff_rev = caffeine.revision();
        let seen_ai_rev = ai_revision.load(Ordering::Acquire);
        let initial_width = launch_core::clamp_launcher_width(prefs.launcher_width) as f32;
        Self {
            mode: LauncherMode::Root,
            query,
            root_apps: apps_items,
            items,
            app_count,
            filtered: initial_filtered,
            pinned_count,
            answer: None,
            filter_version: 1,
            picked: 0,
            me,
            settings,
            icon_cache: None,
            icon_lru: RefCell::new(ImageLru::new(ICON_LRU_CAP)),
            clip_image_lru: RefCell::new(ImageLru::new(CLIP_IMAGE_LRU_CAP)),
            search: Latest::default(),
            fx: currency_rates::FxRates::default(),
            updates,
            use_latest: false,
            fixed_now: None,
            prefs,
            data_dir,
            persist_prefs,
            recents,
            last_hidden_at: None,
            last_window_size: Cell::new((initial_width, LAUNCHER_HEIGHT)),
            screen_rect: Cell::new(None),
            width_drag: None,
            theme_cache: RefCell::new(ThemeCache::default()),
            gtk_look: RefCell::default(),
            shown_icon_theme: None,
            last_system_dark: Cell::new(true),
            hypr_rounding: Cell::new(None),
            #[cfg(target_os = "linux")]
            hypr: hypr_view::HyprUi::default(),
            #[cfg(target_os = "macos")]
            spaces: spaces_view::SpacesUi::default(),
            #[cfg(target_os = "linux")]
            hypr_events: None,
            #[cfg(target_os = "linux")]
            hypr_top: None,
            #[cfg(target_os = "linux")]
            hypr_config_errors: 0,
            #[cfg(target_os = "linux")]
            hypr_show_cache: RefCell::new(None),
            pending_system_confirm: None,
            pending_activation: None,
            window: None,
            #[cfg(target_os = "linux")]
            seen_clipboard_on_open: None,
            root_flash: None,
            clipboard_query: TextEdit::new(""),
            clipboard_store,
            clipboard_revision,
            seen_clipboard_revision: seen_clip_rev,
            clipboard_filter: ClipboardFilter::All,
            clipboard_filter_open: false,
            clipboard_from_shortcut: false,
            clip_zoom: false,
            clipboard_filtered: initial_clip_indices,
            clipboard_filter_version: 1,
            clipboard_picked: 0,
            watcher: ClipboardWatcher::new(),
            watcher_waker: None,
            snippet_query: TextEdit::new(""),
            snippet_store,
            snippet_revision,
            seen_snippet_revision: seen_snip_rev,
            snippet_filter: SnippetFilter::All,
            snippet_filter_open: false,
            snippet_filtered: initial_snip_indices,
            snippet_filter_version: 1,
            snippet_picked: 0,
            snippet_subview: SnippetSubview::Browse,
            expansion_status: ExpansionStatus::IdleNoKeywords,
            keyword_expander: KeywordExpander::new(),
            shortcut_registry,
            tray_slot,
            action_panel: ActionPanelState::default(),
            notes,
            notes_search: notes_view::NotesSearch::default(),
            ql_link,
            ql: QuicklinksUi::default(),
            seen_quicklink_revision: seen_ql_rev,
            caffeine,
            caff: CaffeinateUi::default(),
            procs: ProcessUi::default(),
            ports: PortsUi::default(),
            displays: DisplaysUi::default(),
            dict: DictionaryUi::default(),
            schedule: ScheduleUi::default(),
            bedtime: sleep_view::BedtimeUi::default(),
            emoji: EmojiUi::default(),
            calc: CalcHistoryUi::default(),
            ai: AiUi::new(ai_store),
            ai_revision,
            seen_ai_revision: seen_ai_rev,
            seen_caffeine_revision: seen_caff_rev,
            caff_top: None,
            notch: notch_host::NotchLink::default(),
            web_top: Vec::new(),
            web_bottom: Vec::new(),
            dragging_out: false,
            picking_file: false,
            close_after_drag: false,
            last_active_app_pid: None,
            space_stale_pid: None,
            close_focus_policy: CloseFocusPolicy::LeaveFocus,
        }
    }

    pub(crate) fn capture_active_app(&mut self) {
        if !cfg!(test) && !rune::is_headless() {
            self.last_active_app_pid = frontmost_external_app_pid();
            if self.last_active_app_pid.is_some()
                && self.last_active_app_pid != self.space_stale_pid
            {
                self.space_stale_pid = None;
            }
        }
    }

    pub(crate) fn refresh_active_app_if_external(&mut self) {
        if !cfg!(test)
            && !rune::is_headless()
            && let Some(pid) = frontmost_external_app_pid()
        {
            self.last_active_app_pid = Some(pid);
        }
    }

    /// The user switched to another desktop (Space) while the launcher was open: hide it
    /// without handing focus back to the app it was opened over. That app can live on the
    /// old desktop, and activating it would pull the user back there; hidden, the next
    /// hotkey press shows the launcher on the desktop they are on now.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn on_active_space_changed(&mut self, tx: &mut Tx) {
        let front = if cfg!(test) || rune::is_headless() {
            None
        } else {
            frontmost_external_app_pid()
        };
        self.space_stale_pid = front.or(self.last_active_app_pid);
        if !self.me.is_visible() || self.picking_file || self.dragging_out {
            return;
        }
        // Spaces stays open and shows the desktops as they are now, unless it is the one
        // switching desktop (then it hides as usual).
        #[cfg(target_os = "macos")]
        if self.mode == LauncherMode::Spaces && !self.spaces_desktop_changed() {
            return;
        }
        self.keyword_expander.set_suppressed(false);
        self.last_hidden_at = Some(Instant::now());
        self.last_active_app_pid = None;
        self.close_focus_policy = CloseFocusPolicy::LeaveFocus;
        tx.close_window();
    }

    /// Runs on the main thread right after `Host::close` orders out the launcher panel.
    pub(crate) fn on_launcher_closed(&mut self) {
        self.clipboard_from_shortcut = false;
        let policy = std::mem::take(&mut self.close_focus_policy);
        if cfg!(test) || rune::is_headless() {
            return;
        }
        match policy {
            CloseFocusPolicy::LeaveFocus => {}
            CloseFocusPolicy::DeactivateIfPanelKey => {
                deactivate_if_panel_key();
            }
            CloseFocusPolicy::RestorePrevious => {
                if let Some(pid) = self
                    .last_active_app_pid
                    .filter(|&pid| Some(pid) != self.space_stale_pid)
                {
                    release_app_focus(Some(pid));
                } else {
                    deactivate_if_panel_key();
                }
            }
        }
    }

    pub(crate) fn paste_target_pid(&self) -> Option<i32> {
        if cfg!(test) || rune::is_headless() {
            None
        } else {
            frontmost_external_app_pid().or(self.last_active_app_pid)
        }
    }

    /// Asks macOS for every permission Launch needs and shows Settings → Permissions, where
    /// each one's status updates as the user switches it on.
    pub(crate) fn open_permissions_setup(&mut self) {
        self.settings.update(|st, _| {
            st.ui.section = settings::SettingsSection::Permissions;
            st.ui.open_dropdown = None;
            st.request_all_permissions();
        });
        self.show_settings();
    }

    /// Shows the Settings window and hands it the keyboard.
    pub(crate) fn show_settings(&self) {
        #[cfg(target_os = "linux")]
        keep_focus::release();
        self.settings.open();
        self.settings.focus();
    }

    /// Another window took the keyboard.
    fn on_focus_lost(&mut self, tx: &mut Tx) {
        #[cfg(target_os = "linux")]
        if !self.dragging_out
            && !self.picking_file
            && let Some(window) = &self.window
            && keep_focus::keep(window, &self.me)
        {
            return;
        }
        self.close_on_focus_lost(tx);
    }

    /// Closes the launcher now that the user has moved on to another window.
    pub(crate) fn close_on_focus_lost(&mut self, tx: &mut Tx) {
        if self.dragging_out {
            self.close_after_drag = true;
        } else if self.picking_file {
            // Keep the launcher open while a modal file dialog owns focus.
        } else {
            self.last_hidden_at = Some(Instant::now());
            tx.close_window();
        }
    }

    pub(crate) fn ensure_post_paste_access(&self) -> bool {
        // Windows: no permission to ask for, but keys can't reach an app run as administrator.
        #[cfg(target_os = "windows")]
        if !cfg!(test)
            && !rune::is_headless()
            && self
                .paste_target_pid()
                .is_some_and(launch_clipboard::paste_blocked_to)
        {
            self.notch.push_toast(
                notch::ToastKind::Copied,
                launch_clipboard::PasteFallback::Elevated.toast(),
            );
            return false;
        }
        if can_post_paste() {
            true
        } else {
            self.settings.update(|st, _| {
                st.post_access_granted = false;
            });
            if !cfg!(test) && !rune::is_headless() {
                self.notch.push_toast(
                    notch::ToastKind::Copied,
                    "Copied · allow Accessibility to paste (Set Up Permissions)",
                );
            }
            false
        }
    }

    pub(crate) fn target_launcher_height(&self) -> f32 {
        if is_compact_collapsed(self) {
            LauncherMetrics::for_style(self.prefs.launcher_style, self.prefs.text_scale.factor())
                .collapsed_height()
        } else {
            LAUNCHER_HEIGHT
        }
    }

    /// Whether clipboard Quick Look is showing, which enlarges the panel.
    pub(crate) fn clip_zoom_active(&self) -> bool {
        self.clip_zoom && self.mode == LauncherMode::Clipboard
    }

    /// The panel's content size: the Quick Look size while it is open, else the launcher's.
    pub(crate) fn target_launcher_size(&self) -> (f32, f32) {
        if self.clip_zoom_active() {
            (CLIP_ZOOM_WIDTH, CLIP_ZOOM_HEIGHT)
        } else {
            (self.launcher_width(), self.target_launcher_height())
        }
    }

    /// The panel's width: the user's (dragged) width, kept inside the display it is on.
    pub(crate) fn launcher_width(&self) -> f32 {
        let width = launch_core::clamp_launcher_width(self.prefs.launcher_width) as f32;
        width.min(self.display_width_limit())
    }

    /// The widest the panel may be on its display (40 pt short of the edges); unlimited until
    /// the panel knows where it is.
    fn display_width_limit(&self) -> f32 {
        let Some([x, y, w, _]) = self.screen_rect.get() else {
            return f32::INFINITY;
        };
        let center_x = x + w / 2.0;
        rune::displays()
            .into_iter()
            .find_map(|d| {
                let [bx, by, bw, bh] = d.native_bounds().map(|v| v as f32);
                (center_x >= bx && center_x < bx + bw && y >= by && y < by + bh)
                    .then_some(bw - 40.0)
            })
            .unwrap_or(f32::INFINITY)
            .max(launch_core::LAUNCHER_MIN_WIDTH as f32)
    }

    /// Dragging either side edge resizes the panel around its centre, so both edges follow
    /// the pointer. A double-click restores the default width. The width is saved on release.
    fn drag_launcher_width(&mut self, right: bool, d: &Drag, tx: &mut Tx) {
        // Screen points: the panel moves while it grows, so window-relative travel would drift.
        let pointer_x = d
            .screen_point()
            .map_or(d.start_x + d.dx, |(px, _)| px as f32 / tx.scale());
        match d.phase {
            Phase::Down if d.clicks >= 2 => {
                self.width_drag = None;
                self.set_launcher_width(launch_core::LAUNCHER_DEFAULT_WIDTH, tx);
                self.save_launcher_width();
            }
            Phase::Down => self.width_drag = Some((self.launcher_width(), pointer_x)),
            Phase::Move => {
                let Some((start_w, start_x)) = self.width_drag else {
                    return;
                };
                let travel = pointer_x - start_x;
                let width = start_w + if right { 2.0 * travel } else { -2.0 * travel };
                let width = width
                    .min(self.display_width_limit())
                    .max(launch_core::LAUNCHER_MIN_WIDTH as f32);
                self.set_launcher_width(width.round() as u32, tx);
            }
            Phase::Up => {
                if self.width_drag.take().is_some() {
                    self.save_launcher_width();
                }
            }
        }
    }

    fn set_launcher_width(&mut self, width: u32, tx: &mut Tx) {
        self.prefs.launcher_width = launch_core::clamp_launcher_width(width);
        self.sync_window_size(tx);
    }

    fn save_launcher_width(&mut self) {
        let width = self.prefs.launcher_width;
        if self.persist_prefs {
            let _ = save_prefs(&self.data_dir, &self.prefs);
        }
        // Settings keeps its own copy of the prefs and saves it whole; keep it current.
        self.settings
            .update(move |st, _| st.prefs.launcher_width = width);
    }

    pub(crate) fn sync_window_size(&self, tx: &mut Tx) {
        // Every change of screen comes through here. A list keeps its scroll position while
        // another screen covers it, but its selection starts over.
        self.reveal_selection(tx);
        let (target_w, target_h) = self.target_launcher_size();
        let (last_w, last_h) = self.last_window_size.get();
        if (last_w - target_w).abs() > 0.5 || (last_h - target_h).abs() > 0.5 {
            self.last_window_size.set((target_w, target_h));
            if (last_w - target_w).abs() > 0.5 {
                // Entering or leaving Quick Look, or an edge drag: grow/shrink around the
                // panel's centre.
                self.place_centered((target_w, target_h));
            }
            // Always jump: a spring can overshoot below the launcher width and get left there
            // when the panel hides or idles mid-flight.
            tx.resize_window_instant((target_w, target_h));
        }
    }

    /// Moves the panel to `size` keeping its horizontal centre and top edge, kept on the
    /// display it is on. A no-op until the panel has reported where it is on screen.
    fn place_centered(&self, (w, h): (f32, f32)) {
        let Some([x, y, cur_w, _]) = self.screen_rect.get() else {
            return;
        };
        let center_x = x + cur_w / 2.0;
        let mut new_x = center_x - w / 2.0;
        let mut new_y = y;
        let display = rune::displays().into_iter().find_map(|d| {
            let [bx, by, bw, bh] = d.native_bounds().map(|v| v as f32);
            (center_x >= bx && center_x < bx + bw && y >= by && y < by + bh)
                .then_some([bx, by, bw, bh])
        });
        if let Some([bx, by, bw, bh]) = display {
            new_x = new_x.min(bx + bw - w).max(bx);
            new_y = new_y.min(by + bh - h).max(by);
        }
        let (new_x, new_y) = (new_x.round(), new_y.round());
        self.screen_rect.set(Some([new_x, new_y, w, h]));
        self.me.place(
            DisplayTarget::Primary,
            OverlayPlacement::Rect {
                x: new_x,
                y: new_y,
                width: w,
                height: h,
            },
        );
    }

    /// Shows the launcher window, with the activation token from `launch --toggle` or from the
    /// global shortcut that fired, when there is one (Wayland focus-stealing prevention).
    /// Applies the "Check for updates" setting, checks if that is due, and lists the update when
    /// one is already known.
    fn sync_updates(&mut self) {
        let changed = self
            .updates
            .sync_enabled(self.prefs.update_checks, &self.data_dir);
        self.check_for_updates_if_due();
        if changed {
            self.refresh_items_from_prefs();
        }
    }

    fn check_for_updates_if_due(&mut self) {
        let now = self.current_now_secs();
        self.updates.check_if_due(now, self.use_latest);
    }

    /// The user picked the update, from the banner or the command.
    fn pick_update(&mut self, tx: &mut Tx) {
        match self.updates.pick(&self.data_dir) {
            Some(updates::Picked::Installing) => {
                // Back to the home screen, where the banner shows how it goes.
                self.query.clear();
                self.recompute_filter_sync();
                self.sync_window_size(tx);
            }
            Some(updates::Picked::Restart) => self.restart_updated(tx),
            Some(updates::Picked::OpenPage(url)) => self.open_web_url(&url, tx),
            None => {}
        }
    }

    /// Quits as usual, so everything is saved, then comes back as the installed version.
    fn restart_updated(&self, tx: &mut Tx) {
        self.updates.restart_after_quit();
        tx.quit();
    }

    /// A finished check or install. Restarts into an installed update by itself unless the user
    /// is in the middle of something; then the banner offers it.
    fn on_updates_changed(&mut self, tx: &mut Tx) {
        if self.updates.ready_to_restart()
            && self.mode == LauncherMode::Root
            && self.query.text.is_empty()
            && self.ql.prompt.is_none()
        {
            self.restart_updated(tx);
        }
        self.refresh_items_from_prefs();
    }

    pub(crate) fn open_me(&mut self, tx: &Tx) {
        #[cfg(target_os = "linux")]
        if !self.me.is_visible() {
            keep_focus::about_to_show();
        }
        self.check_for_updates_if_due();
        // macOS can tie the panel to one desktop (Space); Rune's own reset on show doesn't free
        // it, so it would open there instead of on the desktop the user is on.
        if let Some(number) = self.window.as_ref().and_then(WindowHandle::window_number) {
            launch_macos_ffi::rejoin_all_spaces(number);
        }
        let token = self
            .pending_activation
            .take()
            .or_else(|| tx.activation_token().map(str::to_owned));
        match token {
            Some(token) => self.me.activate(token),
            None => self.me.open(),
        }
    }

    fn place_launcher(&self) {
        let (target, placement) =
            launcher_placement_for(self.prefs.window_position, self.target_launcher_height());
        self.me.place(target, placement);
    }

    fn record_recent(&mut self, item_id: &str) {
        self.recents.record_use(item_id, now_unix_secs());
        self.save_recents();
    }

    fn save_recents(&self) {
        if self.persist_prefs {
            let _ = save_recents(&self.data_dir, &self.recents);
        }
    }

    /// Only catalogue rows survive a restart. Query-specific actions (e.g. "sleep in 5m")
    /// can also be built-ins, but have no entry in the catalogue.
    fn picked_pin_target(&self) -> Option<&str> {
        let index = self
            .picked
            .checked_sub(self.answer_slots() + self.list_prefix_len())?;
        let item = self.items.get(*self.filtered.get(index)?)?;
        matches!(
            item.kind,
            ItemKind::App | ItemKind::Builtin | ItemKind::SystemCommand | ItemKind::SystemSetting
        )
        .then_some(item.id.0.as_str())
    }

    fn toggle_root_pin(&mut self, tx: &mut Tx) {
        let Some(id) = self.picked_pin_target().map(str::to_owned) else {
            return;
        };
        let pins = &mut self.recents.pinned;
        if pins.contains(&id) {
            pins.retain(|pin| pin != &id);
        } else {
            pins.push(id.clone());
        }
        self.save_recents();
        if self.query.text.trim().is_empty() {
            self.recompute_filter_sync();
            self.select_root_item_by_id(&id);
            self.reveal_selection(tx);
        }
    }

    pub(crate) fn refocus_active_input(&mut self, mut tx: Option<&mut Tx>) {
        self.clear_all_field_focus();
        // Esc clears a search through here, which puts the selection back on the first row.
        if let Some(tx) = tx.as_deref_mut() {
            self.reveal_selection(tx);
        }
        if self.action_panel.open {
            self.action_panel.query.focused = true;
            if let Some(tx) = tx {
                tx.focus_when_shown("action-panel-query", false);
            }
            return;
        }
        match self.mode {
            LauncherMode::Root => {
                if let Some(prompt) = self.ql.prompt.as_mut() {
                    let idx = prompt.active;
                    prompt.focus(idx, tx);
                    return;
                }
                self.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("query", false);
                }
            }
            LauncherMode::Quicklinks => {
                if let Some(ed) = self.ql.editor.as_deref_mut() {
                    let field = ed.active;
                    ed.focus(field, tx);
                } else {
                    self.ql.query.focused = true;
                    if let Some(tx) = tx {
                        tx.focus_when_shown("ql-query", false);
                    }
                }
            }
            LauncherMode::Clipboard => {
                self.clipboard_query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("clip-query", false);
                }
            }
            LauncherMode::Notes => {
                self.notes_search.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("notes-query", false);
                }
            }
            LauncherMode::Caffeinate => {
                self.caff.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("caff-query", false);
                }
            }
            LauncherMode::Processes => {
                self.procs.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("proc-query", false);
                }
            }
            LauncherMode::Ports => {
                self.ports.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("ports-query", false);
                }
            }
            LauncherMode::Displays => {
                self.displays.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("displays-query", false);
                }
            }
            LauncherMode::Dictionary => {
                self.dict.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("dict-query", false);
                }
            }
            LauncherMode::Schedule => {
                self.schedule.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("schedule-query", false);
                }
            }
            LauncherMode::Sleep => {
                self.bedtime.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("sleep-query", false);
                }
            }
            LauncherMode::Emoji => {
                self.emoji.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("emoji-query", false);
                }
            }
            LauncherMode::CalcHistory => {
                self.calc.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("calc-query", false);
                }
            }
            LauncherMode::QuickAi => match self.ai.subview {
                AiSubview::Chat => {
                    self.ai.input.focused = true;
                    if let Some(tx) = tx {
                        tx.focus_when_shown("ai-input", false);
                    }
                }
                AiSubview::History => {
                    self.ai.history_query.focused = true;
                    if let Some(tx) = tx {
                        tx.focus_when_shown("ai-history-query", false);
                    }
                }
            },
            #[cfg(target_os = "linux")]
            LauncherMode::Hypr => {
                self.hypr.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("hypr-query", false);
                }
            }
            #[cfg(target_os = "macos")]
            LauncherMode::Spaces => {
                self.spaces.query.focused = true;
                if let Some(tx) = tx {
                    tx.focus_when_shown("spaces-query", false);
                }
            }
            LauncherMode::Snippets => match &mut self.snippet_subview {
                SnippetSubview::Browse => {
                    self.snippet_query.focused = true;
                    if let Some(tx) = tx {
                        tx.focus_when_shown("snip-query", false);
                    }
                }
                SnippetSubview::Edit(ed) => {
                    let field = ed.active_field;
                    ed.focus_field(field, tx);
                }
                SnippetSubview::PromptArgs(prompt) => {
                    let idx = prompt.active_idx;
                    prompt.focus_idx(idx, tx);
                }
            },
        }
    }

    pub(crate) fn prepare_reopen_at(&mut self, now: Instant, mut tx: Option<&mut Tx>) {
        self.pending_system_confirm = None;
        self.root_flash = None;
        self.recheck_theme_on_show();
        if let Some(tx) = tx.as_deref_mut() {
            self.apply_desktop_look(tx);
        }
        let should_reset =
            should_pop_to_root(self.prefs.pop_to_root_secs, self.last_hidden_at, now);
        self.last_hidden_at = None;
        self.clip_zoom = false;
        if should_reset {
            self.reset_to_root(tx);
        } else {
            if self.mode == LauncherMode::Processes {
                // Apps may have launched or quit while the panel was hidden.
                self.resume_process_sampling(tx.as_deref_mut());
            } else if self.mode == LauncherMode::Ports {
                self.resume_ports_scan(tx.as_deref_mut());
            } else if self.mode == LauncherMode::Displays {
                // The monitor's own buttons may have changed something meanwhile.
                self.displays.model.refresh();
            } else {
                #[cfg(target_os = "macos")]
                if self.mode == LauncherMode::Spaces {
                    self.resume_spaces();
                }
                #[cfg(target_os = "linux")]
                if self.mode == LauncherMode::Hypr {
                    self.resume_hypr();
                }
            }
            self.refocus_active_input(tx.as_deref_mut());
            if let Some(tx) = tx {
                self.sync_window_size(tx);
            }
        }
    }

    /// Runs a system command from its hotkey. On Linux and Windows, Log Out / Restart / Shut
    /// Down and Quit All Apps ask first, like the launcher's ↵: the launcher opens on that command with "Press ↵ again", so one
    /// stray key press never ends the session.
    fn run_system_command_from_shortcut(&mut self, cmd: SystemCommand, tx: &mut Tx) {
        if !(cfg!(any(target_os = "linux", target_os = "windows")) && cmd.confirms_on_linux()) {
            if let Err(err) = system_cmd::run(cmd, false) {
                // Say why in the launcher rather than failing silently.
                self.last_hidden_at = None;
                self.recheck_theme_on_show();
                self.reset_to_root(Some(tx));
                self.root_flash = Some(err);
                self.sync_window_size(tx);
                self.place_launcher();
                self.open_me(tx);
            }
            return;
        }
        self.last_hidden_at = None;
        self.recheck_theme_on_show();
        self.reset_to_root(Some(tx));
        self.query = TextEdit::new(cmd.primary_label().trim_end_matches('…'));
        self.query.focused = true;
        self.recompute_filter_sync();
        let pos = (0..self.list_len()).find(|&i| {
            matches!(
                self.list_item(i).and_then(|it| it.actions.first()),
                Some(Action::SystemCommand(c)) if *c == cmd
            )
        });
        if let Some(pos) = pos {
            self.picked = self.answer_slots() + pos;
            self.pending_system_confirm = Some(cmd);
        }
        self.sync_window_size(tx);
        self.place_launcher();
        self.open_me(tx);
    }

    /// Back to the root search with an empty query, as after the pop-to-root timeout.
    fn reset_to_root(&mut self, tx: Option<&mut Tx>) {
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.mode = LauncherMode::Root;
        self.snippet_subview = SnippetSubview::Browse;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.ql.flash = None;
        self.clipboard_query.clear();
        self.snippet_query.clear();
        self.caff.query.clear();
        self.caff.picked = 0;
        self.procs.reset();
        self.ports.reset();
        self.displays.reset();
        self.dict.reset();
        self.emoji.reset_view();
        self.ai.reset_view();
        #[cfg(target_os = "linux")]
        self.hypr.reset();
        #[cfg(target_os = "macos")]
        self.spaces.reset();
        self.query.clear();
        self.search.cancel();
        self.clear_all_field_focus();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            tx.focus_when_shown("query", false);
            self.sync_window_size(tx);
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn invalidate_hypr_show_cache(&self) {
        *self.hypr_show_cache.borrow_mut() = None;
    }

    pub(crate) fn recheck_theme_on_show(&self) {
        // Linux: Hyprland's border and window shape come in one request per show, unless the
        // live event listener says the config hasn't reloaded since the last read.
        #[cfg(target_os = "linux")]
        let border = {
            let wanted = self.prefs.hyprland_accent || self.prefs.hyprland_shape;
            if !wanted || rune::is_headless() {
                self.hypr_rounding.set(None);
                Some(None)
            } else {
                let running_rev = self
                    .hypr_events
                    .as_ref()
                    .filter(|e| e.running())
                    .map(|ev| ev.get(hyprland::events::Topic::Config));
                let cached = running_rev.and_then(|rev| {
                    self.hypr_show_cache
                        .borrow()
                        .as_ref()
                        .filter(|s| s.config_rev == rev)
                        .map(|s| (s.border, s.rounding))
                });
                let (border, rounding) = cached.unwrap_or_else(|| {
                    let opts = crate::hyprland::show_options();
                    let rounding = opts.shape.map(|s| s.rounding);
                    let border = opts
                        .border
                        .as_deref()
                        .and_then(crate::desktop_theme::parse_hypr_option_reply);
                    if let Some(rev) = running_rev {
                        *self.hypr_show_cache.borrow_mut() = Some(HyprShowSnapshot {
                            config_rev: rev,
                            border,
                            rounding,
                        });
                    }
                    (border, rounding)
                });
                self.hypr_rounding
                    .set(rounding.filter(|_| self.prefs.hyprland_shape));
                Some(border.filter(|_| self.prefs.hyprland_accent))
            }
        };
        #[cfg(not(target_os = "linux"))]
        let border = None;
        self.theme_cache.borrow_mut().recheck_on_show_with(
            &self.prefs,
            &self.data_dir,
            self.last_system_dark.get(),
            border,
        );
        let look = self
            .theme_cache
            .borrow()
            .gtk_look(&self.prefs, &self.data_dir);
        self.gtk_look.replace(look);
    }

    /// Takes up the GTK look [`Self::recheck_theme_on_show`] found: its font goes behind every
    /// window's text (one that isn't installed falls back to Launch's own), and app icons load
    /// again after an icon theme change. Costs nothing when neither changed.
    fn apply_desktop_look(&mut self, tx: &mut Tx) {
        if !cfg!(target_os = "linux") || rune::is_headless() {
            return;
        }
        let look = self.gtk_look.borrow().clone();
        if look.icon_theme != self.shown_icon_theme {
            // The cache hands out an icon it still holds by path alone, so it goes too.
            if let Some(waker) = &self.watcher_waker {
                self.icon_cache = Some(ImageCache::new(waker.clone()));
                self.icon_lru.borrow_mut().clear();
            }
            self.shown_icon_theme = look.icon_theme;
        }
        let sans = match look.font {
            Some(font) => format!("\"{font}\", {SANS_FAMILY}"),
            None => SANS_FAMILY.to_owned(),
        };
        tx.set_font_families(sans, MONO_SLOT);
    }

    pub(crate) fn toggle_action_panel(&mut self, tx: &mut Tx) {
        if self.action_panel.open {
            self.close_action_panel(Some(tx));
            return;
        }
        self.open_action_panel_at(None, tx);
    }

    pub(crate) fn open_action_panel_at(&mut self, anchor: Option<[f32; 2]>, tx: &mut Tx) {
        if matches!(self.mode, LauncherMode::Snippets)
            && !matches!(self.snippet_subview, SnippetSubview::Browse)
        {
            return;
        }
        if self.mode == LauncherMode::Quicklinks && self.ql.editor.is_some() {
            return;
        }
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.action_panel.open = true;
        self.action_panel.anchor = anchor;
        self.action_panel.query.clear();
        self.action_panel.query.focused = true;
        self.action_panel.picked = 0;
        self.sync_window_size(tx);
        tx.focus_when_shown("action-panel-query", false);
    }

    pub(crate) fn select_root_item_by_id(&mut self, id: &str) -> bool {
        self.pending_system_confirm = None;
        self.root_flash = None;
        if let Some(pos) =
            (0..self.list_len()).position(|j| self.list_item(j).is_some_and(|it| it.id.0 == id))
        {
            self.picked = pos + self.answer_slots();
            true
        } else {
            false
        }
    }

    pub(crate) fn select_clipboard_by_id(&mut self, id: &str) -> bool {
        let target_pos = {
            let store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            self.clipboard_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == id)
        };
        if let Some(pos) = target_pos {
            self.clipboard_picked = pos;
            true
        } else {
            false
        }
    }

    pub(crate) fn select_snippet_by_id(&mut self, id: &str) -> bool {
        let target_pos = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            self.snippet_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == id)
        };
        if let Some(pos) = target_pos {
            self.snippet_picked = pos;
            true
        } else {
            false
        }
    }

    pub(crate) fn select_note_by_id(&mut self, id: &str) -> bool {
        let target_pos = {
            let store = self.notes.lock();
            self.notes_search
                .filtered
                .iter()
                .position(|&idx| store.notes().get(idx).is_some_and(|n| n.id == id))
        };
        if let Some(pos) = target_pos {
            self.notes_search.picked = pos;
            true
        } else {
            false
        }
    }

    pub(crate) fn close_action_panel(&mut self, tx: Option<&mut Tx>) {
        let was_open = self.action_panel.open;
        self.action_panel.close();
        if !was_open {
            return;
        }
        self.clear_all_field_focus();
        if self.mode == LauncherMode::Root && self.ql.prompt.is_some() {
            if let Some(tx) = tx {
                self.sync_window_size(tx);
                self.refocus_active_input(Some(tx));
            }
            return;
        }
        let focus_key = match self.mode {
            LauncherMode::Root => {
                self.query.focused = true;
                Some("query")
            }
            LauncherMode::Quicklinks => {
                self.ql.query.focused = true;
                Some("ql-query")
            }
            LauncherMode::Clipboard => {
                self.clipboard_query.focused = true;
                Some("clip-query")
            }
            LauncherMode::Notes => {
                self.notes_search.query.focused = true;
                Some("notes-query")
            }
            LauncherMode::Caffeinate => {
                self.caff.query.focused = true;
                Some("caff-query")
            }
            LauncherMode::Processes => {
                self.procs.query.focused = true;
                Some("proc-query")
            }
            LauncherMode::Ports => {
                self.ports.query.focused = true;
                Some("ports-query")
            }
            LauncherMode::Displays => {
                self.displays.query.focused = true;
                Some("displays-query")
            }
            #[cfg(target_os = "macos")]
            LauncherMode::Spaces => {
                self.spaces.query.focused = true;
                Some("spaces-query")
            }
            LauncherMode::Dictionary => {
                self.dict.query.focused = true;
                Some("dict-query")
            }
            LauncherMode::Schedule => {
                self.schedule.query.focused = true;
                Some("schedule-query")
            }
            LauncherMode::Sleep => {
                self.bedtime.query.focused = true;
                Some("sleep-query")
            }
            LauncherMode::Emoji => {
                self.emoji.query.focused = true;
                Some("emoji-query")
            }
            LauncherMode::CalcHistory => {
                self.calc.query.focused = true;
                Some("calc-query")
            }
            LauncherMode::QuickAi => match self.ai.subview {
                AiSubview::Chat => {
                    self.ai.input.focused = true;
                    Some("ai-input")
                }
                AiSubview::History => {
                    self.ai.history_query.focused = true;
                    Some("ai-history-query")
                }
            },
            #[cfg(target_os = "linux")]
            LauncherMode::Hypr => {
                self.hypr.query.focused = true;
                Some("hypr-query")
            }
            LauncherMode::Snippets => match self.snippet_subview {
                SnippetSubview::Browse => {
                    self.snippet_query.focused = true;
                    Some("snip-query")
                }
                _ => None,
            },
        };
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            if let Some(key) = focus_key {
                tx.focus_when_shown(key, false);
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_action_panel_open(&self) -> bool {
        self.action_panel.open
    }

    pub(crate) fn apply_prefs_from_settings(&mut self, prefs: UserPrefs, tx: &mut Tx) {
        let clip_enabled_changed = self.prefs.clipboard_enabled != prefs.clipboard_enabled;
        let clip_cfg_changed = clip_enabled_changed
            || self.prefs.clipboard_max_items != prefs.clipboard_max_items
            || self.prefs.clipboard_retention_days != prefs.clipboard_retention_days
            || self.prefs.clipboard_skip_concealed != prefs.clipboard_skip_concealed
            || self.prefs.clipboard_blacklist != prefs.clipboard_blacklist;
        let snip_exp_changed = self.prefs.snippets_expansion_enabled
            != prefs.snippets_expansion_enabled
            || self.prefs.snippets_expand_trigger != prefs.snippets_expand_trigger
            || self.prefs.snippets_restore_clipboard != prefs.snippets_restore_clipboard;
        let commands_changed = self.prefs.commands != prefs.commands
            || self.prefs.notch.night_light_kelvin != prefs.notch.night_light_kelvin;
        #[cfg(target_os = "linux")]
        let (desktop_look_changed, wallpaper_dir_changed) = (
            self.prefs.hyprland_accent != prefs.hyprland_accent
                || self.prefs.hyprland_shape != prefs.hyprland_shape
                || self.prefs.theme != prefs.theme
                || self.prefs.theme_source != prefs.theme_source
                || self.prefs.match_system_appearance != prefs.match_system_appearance
                || self.prefs.match_desktop_theme != prefs.match_desktop_theme
                || self.prefs.desktop_font != prefs.desktop_font,
            self.prefs.wallpaper_dir != prefs.wallpaper_dir,
        );
        let ai_retention_changed = self.prefs.ai.retention_days != prefs.ai.retention_days;
        let search_or_cal_changed = self.prefs.search_sensitivity != prefs.search_sensitivity
            || self.prefs.show_suggestions != prefs.show_suggestions
            || self.prefs.answer_cards != prefs.answer_cards
            || self.prefs.currency_conversion != prefs.currency_conversion
            || self.prefs.update_checks != prefs.update_checks
            || self.prefs.place_nicknames != prefs.place_nicknames
            || self.prefs.week_start != prefs.week_start
            || self.prefs.time_format != prefs.time_format;
        let sleep_changed = self.prefs.sleep_routines != prefs.sleep_routines
            || self.prefs.time_format != prefs.time_format;
        self.prefs = prefs;
        if sleep_changed {
            self.on_sleep_routines_changed();
        }
        #[cfg(target_os = "linux")]
        {
            if desktop_look_changed {
                self.invalidate_hypr_show_cache();
                self.recheck_theme_on_show();
                self.apply_desktop_look(tx);
            }
            if wallpaper_dir_changed
                && self.mode == LauncherMode::Hypr
                && self.hypr.list == hypr_view::HyprList::Wallpapers
            {
                self.reload_hypr_rows();
            }
        }
        self.fx
            .sync_enabled(self.prefs.currency_conversion, &self.data_dir);
        self.sync_updates();
        sync_place_nicknames(&self.prefs);
        tx.color_motion(tok::motion::CALM);
        self.caffeine.set_keep_display(
            self.prefs.caffeinate_keep_display_awake,
            self.current_now_secs(),
        );
        self.sync_tray_visibility();
        self.refresh_tray_menu();
        if clip_cfg_changed {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut cfg = store.config().clone();
            cfg.enabled = self.prefs.clipboard_enabled;
            cfg.max_items = self.prefs.clipboard_max_items;
            cfg.retention_days = self.prefs.clipboard_retention_days;
            cfg.skip_concealed = self.prefs.clipboard_skip_concealed;
            cfg.app_blacklist = self.prefs.clipboard_blacklist.clone();
            store.update_config(cfg, now_unix_secs());
        }
        if ai_retention_changed {
            let now = self.current_now_secs();
            let removed = self
                .ai
                .store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set_retention_days(self.prefs.ai.retention_days, now);
            if removed > 0 {
                self.ai_revision.fetch_add(1, Ordering::AcqRel);
            }
            self.seen_ai_revision = self.ai_revision.load(Ordering::Acquire);
            self.recompute_ai_history_filter();
        }
        if clip_enabled_changed && !rune::is_headless() {
            if self.prefs.clipboard_enabled {
                self.start_watcher_if_ready();
            } else {
                self.watcher.stop();
            }
        }
        if snip_exp_changed {
            self.sync_keyword_expander();
        }
        if commands_changed {
            self.refresh_items_from_prefs();
        } else if search_or_cal_changed {
            self.recompute_filter_sync();
        }
        self.sync_window_size(tx);
    }

    fn config_errors_count(&self) -> usize {
        #[cfg(target_os = "linux")]
        {
            self.hypr_config_errors
        }
        #[cfg(not(target_os = "linux"))]
        {
            0
        }
    }

    pub(crate) fn refresh_items_from_prefs(&mut self) {
        let now_secs = self.current_now_secs();
        let (app_count, combined) = merge_items(
            &self.root_apps,
            &self.snippet_store,
            &self.ql_link,
            &self.caffeine,
            now_secs,
            &self.data_dir,
            &self.prefs,
            self.config_errors_count(),
            self.updates.command_items(&self.prefs),
        );
        self.app_count = app_count;
        self.items = combined;
        self.recompute_filter_sync();
    }

    pub(crate) fn rescan_apps(&mut self) {
        let catalog = AppCatalog::discover_in(&self.prefs.app_search_paths);
        let count = catalog.items.len();
        let ms = catalog.discovery_ms;
        self.root_apps = catalog.items;
        self.refresh_items_from_prefs();
        self.settings.update(move |st, _| {
            st.app_count = count;
            st.discovery_ms = ms;
        });
    }

    /// Shows the launcher on the screen that `enter` switches to.
    fn open_screen_from_shortcut(&mut self, tx: &mut Tx, enter: fn(&mut Self, &mut Tx)) {
        self.recheck_theme_on_show();
        self.last_hidden_at = None;
        enter(self, tx);
        self.place_launcher();
        self.open_me(tx);
    }

    pub(crate) fn trigger_command_by_shortcut(&mut self, command_id: &str, tx: &mut Tx) {
        if !self.prefs.command_pref(command_id).enabled {
            return;
        }
        self.capture_active_app();
        match command_id {
            "builtin:clipboard" => self.show_clipboard_from_shortcut(tx),
            "builtin:snippets" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_snippets_mode(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:new-snippet" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.open_new_snippet_editor(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:settings" => {
                self.show_settings();
            }
            "builtin:quit-launch" => tx.quit(),
            "builtin:setup-permissions" => self.open_permissions_setup(),
            "builtin:import-raycast" => {
                self.settings.update(|st, _| {
                    st.ui.section = settings::SettingsSection::Advanced;
                    st.ui.open_dropdown = None;
                });
                self.show_settings();
            }
            "builtin:search-quicklinks" | "builtin:create-quicklink" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                if command_id == "builtin:create-quicklink" {
                    self.enter_quicklinks_mode(Some(tx));
                    self.open_quicklink_editor(None, Some(tx));
                } else {
                    self.enter_quicklinks_mode(Some(tx));
                }
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:cycle-theme" => {
                self.cycle_theme(tx);
            }
            RESCAN_APPS_ID => self.rescan_apps(),
            "builtin:toggle-caffeinate" => {
                self.toggle_caffeinate(tx);
            }
            "builtin:caffeinate-for" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_caffeinate_mode(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:decaffeinate" => {
                self.stop_caffeinate(tx);
            }
            "builtin:emoji" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_emoji_mode(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:calculator-history" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_calc_history_mode(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:quick-ai" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_ai_mode(None, Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:search-ai-chats" => {
                self.recheck_theme_on_show();
                self.last_hidden_at = None;
                self.enter_ai_history_mode(Some(tx));
                self.place_launcher();
                self.open_me(tx);
            }
            "builtin:open-notes" => {
                self.notes.open();
                reset_and_close_for_own_window(self, tx);
            }
            "builtin:new-note" => self.new_note_from_launcher(tx),
            "builtin:sleep-timer" => {
                let minutes = i64::from(sleep_view::DEFAULT_TIMER_MINUTES);
                self.start_sleep_timer(self.current_now_secs() + minutes * 60, tx);
            }
            "builtin:search-notes" => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_notes_mode(Some(tx)));
            }
            "builtin:system-monitor" => self.open_screen_from_shortcut(tx, |s, tx| {
                s.enter_process_mode(ProcessSort::Cpu, Some(tx));
            }),
            "builtin:kill-process" => self.open_screen_from_shortcut(tx, |s, tx| {
                s.enter_process_mode(ProcessSort::Name, Some(tx));
            }),
            "builtin:open-ports" => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_ports_mode(Some(tx)));
            }
            displays_view::COMMAND_ID => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_displays_mode(Some(tx)));
            }
            #[cfg(target_os = "macos")]
            spaces_view::COMMAND_ID => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_spaces_mode(Some(tx)));
            }
            "builtin:define-word" => self.open_screen_from_shortcut(tx, |s, tx| {
                s.enter_dictionary_mode(None, Some(tx));
            }),
            "builtin:my-schedule" => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_schedule_mode(Some(tx)));
            }
            "builtin:sleep-schedule" => {
                self.open_screen_from_shortcut(tx, |s, tx| s.enter_sleep_mode(Some(tx)));
            }
            "system:lock-screen" => {
                self.run_system_command_from_shortcut(SystemCommand::LockScreen, tx);
            }
            "system:log-out" => {
                self.run_system_command_from_shortcut(SystemCommand::LogOut, tx);
            }
            "system:restart" => {
                self.run_system_command_from_shortcut(SystemCommand::Restart, tx);
            }
            "system:shut-down" => {
                self.run_system_command_from_shortcut(SystemCommand::ShutDown, tx);
            }
            "system:sleep" => {
                self.run_system_command_from_shortcut(SystemCommand::Sleep, tx);
            }
            "system:screen-saver" => {
                self.run_system_command_from_shortcut(SystemCommand::ScreenSaver, tx);
            }
            "system:empty-trash" => {
                self.run_system_command_from_shortcut(SystemCommand::EmptyTrash, tx);
            }
            "system:quit-all-apps" => {
                self.run_system_command_from_shortcut(SystemCommand::QuitAllApps, tx);
            }
            "system:hide-all-apps" => {
                self.run_system_command_from_shortcut(SystemCommand::HideAllApps, tx);
            }
            #[cfg(target_os = "linux")]
            id if id.starts_with("hypr:") => {
                if let Some(cmd) = hypr_command_for_id(id, self.prefs.notch.night_light_kelvin) {
                    if let Some(list) = hypr_view::list_for(cmd) {
                        self.recheck_theme_on_show();
                        self.last_hidden_at = None;
                        self.enter_hypr_mode(list, Some(tx));
                        self.place_launcher();
                        self.open_me(tx);
                    } else if hypr_view::run_quick_command(cmd).is_ok()
                        && !cfg!(test)
                        && !rune::is_headless()
                        && cmd == HyprCommand::ReloadConfig
                    {
                        self.hypr_config_errors = hyprland::config::errors().len();
                        self.invalidate_hypr_show_cache();
                        self.refresh_items_from_prefs();
                    }
                }
            }
            _ => {}
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_theme_from_settings(&mut self, theme: ThemeRef, tx: &mut Tx) {
        self.prefs.theme = theme;
        tx.color_motion(tok::motion::CALM);
    }

    #[allow(dead_code)]
    pub(crate) fn update_prefs_from_settings(&mut self, prefs: UserPrefs) {
        self.prefs = prefs;
        self.sync_tray_visibility();
        self.refresh_tray_menu();
    }

    #[allow(dead_code)]
    pub(crate) fn set_clipboard_enabled(&mut self, enabled: bool) {
        self.prefs.clipboard_enabled = enabled;
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut cfg = store.config().clone();
            cfg.enabled = enabled;
            store.update_config(cfg, now_unix_secs());
        }
        if !rune::is_headless() {
            if enabled {
                self.start_watcher_if_ready();
            } else {
                self.watcher.stop();
            }
        }
    }

    #[allow(dead_code)]
    pub(crate) fn set_snippets_expansion_enabled(&mut self, enabled: bool) {
        self.prefs.snippets_expansion_enabled = enabled;
        self.sync_keyword_expander();
    }

    fn show_clipboard_from_shortcut(&mut self, tx: &mut Tx) {
        self.recheck_theme_on_show();
        self.last_hidden_at = None;
        self.enter_clipboard_mode(Some(tx));
        self.clipboard_from_shortcut = true;
        self.place_launcher();
        self.open_me(tx);
    }

    pub(crate) fn enter_clipboard_mode(&mut self, tx: Option<&mut Tx>) {
        self.clipboard_from_shortcut = false;
        self.mode = LauncherMode::Clipboard;
        self.action_panel.close();
        self.clip_zoom = false;
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.clipboard_query.clear();
        self.clipboard_query.focused = true;
        self.clipboard_filter = ClipboardFilter::All;
        self.clipboard_picked = 0;
        self.recompute_clipboard_filter();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("clip-query", false);
        }
    }

    pub(crate) fn exit_clipboard_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clip_zoom = false;
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.clipboard_query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn enter_snippets_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Snippets;
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.clear();
        self.snippet_query.focused = true;
        self.snippet_filter = SnippetFilter::All;
        self.snippet_picked = 0;
        self.recompute_snippet_filter();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("snip-query", false);
        }
    }

    pub(crate) fn exit_snippets_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.clear();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    fn clear_all_field_focus(&mut self) {
        self.query.focused = false;
        self.clipboard_query.focused = false;
        self.snippet_query.focused = false;
        self.notes_search.query.focused = false;
        self.ql.clear_focus();
        self.caff.clear_focus();
        self.procs.query.focused = false;
        self.ports.query.focused = false;
        self.displays.query.focused = false;
        self.dict.query.focused = false;
        self.bedtime.query.focused = false;
        self.emoji.query.focused = false;
        self.ai.clear_focus();
        #[cfg(target_os = "linux")]
        {
            self.hypr.query.focused = false;
        }
        #[cfg(target_os = "macos")]
        {
            self.spaces.query.focused = false;
        }
        self.action_panel.query.focused = false;
        match &mut self.snippet_subview {
            SnippetSubview::Browse => {}
            SnippetSubview::Edit(ed) => {
                ed.title.focused = false;
                ed.keyword.focused = false;
                ed.tags.focused = false;
                ed.content.focused = false;
            }
            SnippetSubview::PromptArgs(prompt) => {
                for input in &mut prompt.inputs {
                    input.focused = false;
                }
            }
        }
    }

    pub(crate) fn open_new_snippet_editor(&mut self, mut tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Snippets;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        if let Some(tx) = tx.as_deref_mut() {
            self.sync_window_size(tx);
        }
        let mut ed = SnippetEditorState::from_snippet(None);
        ed.focus_field(snippets_view::SnippetEditorField::Title, tx);
        self.snippet_subview = SnippetSubview::Edit(Box::new(ed));
    }

    pub(crate) fn open_selected_snippet_editor(&mut self, mut tx: Option<&mut Tx>) {
        let Some(selected) = self.selected_snippet() else {
            return;
        };
        self.mode = LauncherMode::Snippets;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        if let Some(tx) = tx.as_deref_mut() {
            self.sync_window_size(tx);
        }
        let mut ed = SnippetEditorState::from_snippet(Some(&selected));
        ed.focus_field(snippets_view::SnippetEditorField::Title, tx);
        self.snippet_subview = SnippetSubview::Edit(Box::new(ed));
    }

    pub(crate) fn cancel_snippet_subview(&mut self, tx: Option<&mut Tx>) {
        self.snippet_subview = SnippetSubview::Browse;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.clear_all_field_focus();
        self.snippet_query.focused = true;
        self.recompute_snippet_filter();
        if let Some(tx) = tx {
            tx.focus_when_shown("snip-query", false);
        }
    }

    pub(crate) fn save_snippet_editor(&mut self, tx: &mut Tx) {
        let SnippetSubview::Edit(ed) = self.snippet_subview.clone() else {
            return;
        };
        let editing_id = ed.editing_id.clone();
        let proposed_sc = ed.shortcut.shortcut.clone();

        if let Some(sc) = proposed_sc.as_ref()
            && let Some(msg) = self.check_app_shortcut_conflict(sc)
        {
            if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                cur.error = Some(msg.clone());
                cur.shortcut.error = Some(msg);
            }
            return;
        }

        let canon_sc = ed.shortcut.canonical();
        let draft = SnippetDraft {
            title: ed.title.text.clone(),
            keyword: ed.keyword.text.clone(),
            content: ed.content.text.clone(),
            shortcut: (!canon_sc.is_empty()).then_some(canon_sc),
            tags: parse_tags_csv(&ed.tags.text),
            pinned: ed.pinned,
        };

        let prev_snapshot = editing_id.as_deref().and_then(|id| {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        });

        let now = launch_snippets::now_unix_secs();
        let saved_res = {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(id) = editing_id.as_deref() {
                store.update(id, draft, now)
            } else {
                store.create(draft, now)
            }
        };

        let saved = match saved_res {
            Ok(s) => s,
            Err(err) => {
                if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                    cur.error = Some(err);
                }
                return;
            }
        };

        let bind_res = {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.rebind_snippet(&self.me, &saved.id, proposed_sc.as_ref())
        };

        if let Err(err) = bind_res {
            {
                let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(old) = prev_snapshot {
                    let _ = store.update(
                        &old.id,
                        SnippetDraft {
                            title: old.title,
                            keyword: old.keyword,
                            content: old.content,
                            shortcut: old.shortcut,
                            tags: old.tags,
                            pinned: old.pinned,
                        },
                        old.updated_at_secs,
                    );
                } else {
                    let _ = store.delete(&saved.id);
                }
            }
            if let SnippetSubview::Edit(cur) = &mut self.snippet_subview {
                cur.error = Some(err.clone());
                cur.shortcut.error = Some(err);
            }
            return;
        }

        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.snippet_subview = SnippetSubview::Browse;
        self.clear_all_field_focus();
        self.snippet_query.focused = true;
        self.recompute_snippet_filter();
        if let Some(pos) = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            self.snippet_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == saved.id)
        } {
            self.snippet_picked = pos;
        }
        tx.focus_when_shown("snip-query", false);
    }

    fn check_app_shortcut_conflict(&self, sc: &Shortcut) -> Option<String> {
        let canon = sc.to_string();
        let caps = crate::shortcut_ui::join_keycaps(&sc.keycaps());
        let matches = |raw: &str| {
            let trimmed = raw.trim();
            !trimmed.is_empty()
                && (trimmed == canon || trimmed.parse::<Shortcut>().is_ok_and(|other| &other == sc))
        };
        if matches(&self.prefs.launcher_shortcut) {
            return Some(format!("{caps} is already used by Open Launcher."));
        }
        if matches(&self.prefs.clipboard_shortcut) {
            return Some(format!("{caps} is already used by Clipboard History."));
        }
        if matches(&self.prefs.snippets_shortcut) {
            return Some(format!("{caps} is already used by Snippets."));
        }
        if matches(&self.prefs.caffeinate_shortcut) {
            return Some(format!("{caps} is already used by Toggle Caffeinate."));
        }
        if matches(&self.notes.settings().shortcut) {
            return Some(format!("{caps} is already used by Notes."));
        }
        if matches(&self.prefs.notch.shortcut) {
            return Some(format!("{caps} is already used by Virtual Notch."));
        }
        for (cmd_id, pref) in &self.prefs.commands {
            if pref.enabled && matches(&pref.hotkey) {
                let label = BUILTIN_COMMANDS
                    .iter()
                    .find(|m| m.id == cmd_id)
                    .map_or(cmd_id.as_str(), |m| m.title);
                return Some(format!("{caps} is already used by {label}."));
            }
        }
        None
    }

    pub(crate) fn set_snippet_filter(&mut self, filter: SnippetFilter) {
        self.snippet_filter = filter;
        self.snippet_filter_open = false;
        self.action_panel.close();
        self.recompute_snippet_filter_inner(false);
    }

    pub(crate) fn recompute_snippet_filter(&mut self) {
        self.recompute_snippet_filter_inner(true);
    }

    fn recompute_snippet_filter_inner(&mut self, preserve_selected: bool) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let prev_id = if preserve_selected {
            self.selected_snippet().map(|i| i.id)
        } else {
            None
        };
        let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        self.snippet_filtered =
            store.search(&mut matcher, &self.snippet_query.text, self.snippet_filter);
        self.snippet_filter_version = self.snippet_filter_version.wrapping_add(1);
        if self.snippet_filtered.is_empty() || !preserve_selected {
            self.snippet_picked = 0;
        } else if let Some(prev) = prev_id
            && let Some(pos) = self
                .snippet_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == prev)
        {
            self.snippet_picked = pos;
        } else {
            self.snippet_picked = self.snippet_picked.min(self.snippet_filtered.len() - 1);
        }
    }

    pub(crate) fn selected_snippet(&self) -> Option<Snippet> {
        let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        let &idx = self.snippet_filtered.get(self.snippet_picked)?;
        store.get(idx).cloned()
    }

    pub(crate) fn toggle_pin_selected_snippet(&mut self) {
        let Some(id) = self.selected_snippet().map(|s| s.id) else {
            return;
        };
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.toggle_pin(&id, launch_snippets::now_unix_secs());
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.recompute_snippet_filter();
    }

    pub(crate) fn delete_selected_snippet(&mut self) {
        let Some(id) = self.selected_snippet().map(|s| s.id) else {
            return;
        };
        let prev_pos = self.snippet_picked;
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.delete(&id);
        }
        {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reg.unregister_snippet(&self.me, &id);
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.recompute_snippet_filter();
        if !self.snippet_filtered.is_empty() {
            self.snippet_picked = prev_pos.min(self.snippet_filtered.len() - 1);
        }
    }

    pub(crate) fn trigger_snippet_by_shortcut(&mut self, id: &str, tx: &mut Tx) {
        self.capture_active_app();
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        };
        let Some(snippet) = snippet else {
            return;
        };
        let specs = extract_arguments(&snippet.content);
        if specs.is_empty() {
            self.deliver_snippet(&snippet, &HashMap::new(), tx, true);
        } else {
            self.mode = LauncherMode::Snippets;
            self.last_hidden_at = None;
            self.clear_all_field_focus();
            self.sync_window_size(tx);
            let mut prompt = SnippetArgPrompt::new(&snippet, specs, true);
            prompt.focus_idx(0, Some(tx));
            self.snippet_subview = SnippetSubview::PromptArgs(prompt);
            self.place_launcher();
            self.open_me(tx);
        }
    }

    pub(crate) fn execute_snippet_by_id(&mut self, id: &str, tx: &mut Tx, paste: bool) -> bool {
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(id).cloned()
        };
        let Some(snippet) = snippet else {
            return false;
        };
        let specs = extract_arguments(&snippet.content);
        if specs.is_empty() {
            self.deliver_snippet(&snippet, &HashMap::new(), tx, paste);
            return true;
        }
        self.mode = LauncherMode::Snippets;
        self.clear_all_field_focus();
        self.sync_window_size(tx);
        let mut prompt = SnippetArgPrompt::new(&snippet, specs, paste);
        prompt.focus_idx(0, Some(tx));
        self.snippet_subview = SnippetSubview::PromptArgs(prompt);
        true
    }

    pub(crate) fn confirm_snippet_arg_prompt(&mut self, tx: &mut Tx) {
        let SnippetSubview::PromptArgs(prompt) = self.snippet_subview.clone() else {
            return;
        };
        let snippet = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.get_by_id(&prompt.snippet_id).cloned()
        };
        let Some(snippet) = snippet else {
            self.cancel_snippet_subview(Some(tx));
            return;
        };
        let arg_map = prompt.collect_map();
        self.deliver_snippet(&snippet, &arg_map, tx, prompt.paste);
    }

    fn deliver_snippet(
        &mut self,
        snippet: &Snippet,
        args: &HashMap<String, String>,
        tx: &mut Tx,
        paste: bool,
    ) {
        let now = self.current_now();
        let clipboard = if cfg!(test) || rune::is_headless() {
            None
        } else {
            read_clipboard_text()
        };
        let rendered = render_template(
            &snippet.content,
            &TemplateContext {
                now: &now,
                clipboard: clipboard.as_deref(),
                arguments: args,
            },
        );
        {
            let mut store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            let _ = store.record_use(&snippet.id, launch_snippets::now_unix_secs());
        }
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();

        let target_pid = self.paste_target_pid();
        if paste && !cfg!(test) && !rune::is_headless() && self.ensure_post_paste_access() {
            let restore = self.prefs.snippets_restore_clipboard;
            paste_rendered_after_hide(self, tx, rendered, restore, target_pid);
        } else {
            if let Some(html) = &rendered.html
                && !cfg!(test)
                && !rune::is_headless()
                && write_expanded_to_pasteboard(&rendered.plain, Some(html), false)
            {
                reset_and_close(self, tx);
                return;
            }
            tx.copy(&rendered.plain);
            reset_and_close(self, tx);
        }
    }

    fn on_snippets_changed(&mut self) {
        self.seen_snippet_revision = self.snippet_revision.load(Ordering::Acquire);
        let now_secs = self.current_now_secs();
        let (app_count, combined) = merge_items(
            &self.root_apps,
            &self.snippet_store,
            &self.ql_link,
            &self.caffeine,
            now_secs,
            &self.data_dir,
            &self.prefs,
            self.config_errors_count(),
            self.updates.command_items(&self.prefs),
        );
        self.app_count = app_count;
        self.items = combined;
        self.sync_keyword_expander();
    }

    pub(crate) fn sync_snippets_from_settings(&mut self) {
        self.snippet_revision.fetch_add(1, Ordering::AcqRel);
        self.on_snippets_changed();
        self.recompute_snippet_filter();
        self.recompute_filter_sync();
    }

    pub(crate) fn sync_keyword_expander(&mut self) {
        if rune::is_headless() || cfg!(test) {
            return;
        }
        let snippets = {
            let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
            store.items().to_vec()
        };
        let store_ref = Arc::clone(&self.snippet_store);
        let rev_ref = Arc::clone(&self.snippet_revision);
        let waker_opt = self.watcher_waker.clone();
        let notch = self.notch.clone();
        self.keyword_expander.sync(
            &snippets,
            self.prefs.snippets_expansion_enabled,
            self.prefs.snippets_expand_trigger,
            self.prefs.snippets_restore_clipboard,
            Arc::new(move |snippet_id| {
                let mut keyword = None;
                if let Ok(mut store) = store_ref.lock() {
                    let _ = store.record_use(snippet_id, launch_snippets::now_unix_secs());
                    keyword = store
                        .items()
                        .iter()
                        .find(|s| s.id == snippet_id)
                        .map(|s| s.keyword.clone());
                }
                if let Some(keyword) = keyword {
                    notch.push_toast(notch::ToastKind::Snippet, keyword);
                }
                rev_ref.fetch_add(1, Ordering::AcqRel);
                if let Some(w) = &waker_opt {
                    w();
                }
            }),
        );
        self.expansion_status = self.keyword_expander.status();
        let status = self.expansion_status;
        let post_ok = paste_access();
        let input_ok = keystroke_access();
        self.settings.update(move |st, _| {
            st.expansion_status = status;
            st.post_access_granted = post_ok;
            st.input_access_granted = input_ok;
        });
    }

    fn register_startup_shortcuts(&mut self) {
        let mut init_errors: HashMap<AppShortcutSlot, String> = HashMap::new();
        let mut command_errors: HashMap<String, String> = HashMap::new();
        {
            let mut reg = self
                .shortcut_registry
                .lock()
                .unwrap_or_else(|e| e.into_inner());

            for (slot, raw) in [
                (
                    AppShortcutSlot::Launcher,
                    self.prefs.launcher_shortcut.as_str(),
                ),
                (
                    AppShortcutSlot::Clipboard,
                    self.prefs.clipboard_shortcut.as_str(),
                ),
                (
                    AppShortcutSlot::Snippets,
                    self.prefs.snippets_shortcut.as_str(),
                ),
                (
                    AppShortcutSlot::Caffeinate,
                    self.prefs.caffeinate_shortcut.as_str(),
                ),
            ] {
                let parsed = raw.trim().parse::<Shortcut>().ok();
                if let Some(sc) = parsed
                    && let Err(err) = reg.rebind_app_slot(&self.me, slot, Some(&sc))
                {
                    init_errors.insert(slot, err);
                }
            }

            let snippet_bindings: Vec<(String, Shortcut)> = {
                let store = self.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                store
                    .items()
                    .iter()
                    .filter_map(|s| {
                        let raw = s.shortcut.as_deref()?.trim();
                        let sc = raw.parse::<Shortcut>().ok()?;
                        Some((s.id.clone(), sc))
                    })
                    .collect()
            };
            for (id, sc) in snippet_bindings {
                let _ = reg.rebind_snippet(&self.me, &id, Some(&sc));
            }

            for (cmd_id, pref) in &self.prefs.commands {
                if !pref.enabled {
                    continue;
                }
                let raw = pref.hotkey.trim();
                if let Ok(sc) = raw.parse::<Shortcut>()
                    && let Err(err) = reg.rebind_command(&self.me, cmd_id, Some(&sc))
                {
                    command_errors.insert(cmd_id.clone(), err);
                }
            }
        }

        let notes_error = notes_view::register_startup_shortcut(&self.notes).err();
        let notch_error = self
            .prefs
            .notch
            .shortcut
            .trim()
            .parse::<Shortcut>()
            .ok()
            .and_then(|sc| self.notch.rebind_shortcut(&self.me, Some(&sc)).err());

        for (slot, err) in &init_errors {
            eprintln!("launch: {slot:?} shortcut not registered: {err}");
        }
        if !init_errors.is_empty()
            || !command_errors.is_empty()
            || notes_error.is_some()
            || notch_error.is_some()
        {
            self.settings.update(move |st, _| {
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Launcher) {
                    st.launcher_recorder.error = Some(err);
                    st.launcher_recorder.unregistered = true;
                }
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Clipboard) {
                    st.clipboard_recorder.error = Some(err);
                    st.clipboard_recorder.unregistered = true;
                }
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Snippets) {
                    st.snippets_recorder.error = Some(err);
                    st.snippets_recorder.unregistered = true;
                }
                if let Some(err) = init_errors.remove(&AppShortcutSlot::Caffeinate) {
                    st.caffeinate_recorder.error = Some(err);
                    st.caffeinate_recorder.unregistered = true;
                }
                if let Some(err) = notes_error {
                    st.notes_recorder.error = Some(err);
                    st.notes_recorder.unregistered = true;
                }
                if let Some(err) = notch_error {
                    st.notch_recorder.error = Some(err);
                    st.notch_recorder.unregistered = true;
                }
                for (cmd_id, err) in command_errors {
                    let init = st.prefs.command_pref(&cmd_id).hotkey;
                    let rec = st
                        .ui
                        .command_recorders
                        .entry(cmd_id)
                        .or_insert_with(|| ShortcutRecorderModel::from_accel(&init));
                    rec.error = Some(err);
                    rec.unregistered = true;
                }
            });
        }
    }

    fn sync_tray_visibility(&self) {
        if cfg!(test) || rune::is_headless() {
            return;
        }
        let Ok(mut guard) = self.tray_slot.lock() else {
            return;
        };
        if self.prefs.show_menu_bar {
            if guard.is_none() {
                *guard = create_tray(
                    self.me.clone(),
                    self.settings.clone(),
                    &self.prefs,
                    self.caffeine.clone(),
                );
            }
        } else {
            drop(guard.take());
        }
    }

    pub(crate) fn refresh_tray_menu(&self) {
        if let Ok(guard) = self.tray_slot.lock()
            && let Some(tray) = guard.as_ref()
        {
            let now_secs = self.current_now_secs();
            let state = self.caffeine.state_at(now_secs);
            tray.set_menu(build_tray_menu(&self.prefs, state, now_secs));
            let tooltip = if let Some(label) = state.status_label(now_secs) {
                format!("Launch — {label}")
            } else {
                format!(
                    "Launch — {}",
                    format_shortcut_hint(&self.prefs.launcher_shortcut)
                )
            };
            tray.set_tooltip(tooltip);
        }
    }

    pub(crate) fn sync_clipboard_view(&mut self) {
        self.seen_clipboard_revision = self.clipboard_revision.load(Ordering::Acquire);
        self.recompute_clipboard_filter();
    }

    pub(crate) fn set_clipboard_filter(&mut self, filter: ClipboardFilter) {
        self.clipboard_filter = filter;
        self.clipboard_filter_open = false;
        self.action_panel.close();
        self.recompute_clipboard_filter_inner(false);
    }

    pub(crate) fn recompute_clipboard_filter(&mut self) {
        self.recompute_clipboard_filter_inner(true);
    }

    fn recompute_clipboard_filter_inner(&mut self, preserve_selected: bool) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let prev_id = if preserve_selected {
            self.selected_clipboard_item().map(|i| i.id)
        } else {
            None
        };
        let store = self
            .clipboard_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        self.clipboard_filtered = store.search(
            &mut matcher,
            &self.clipboard_query.text,
            self.clipboard_filter,
        );
        self.clipboard_filter_version = self.clipboard_filter_version.wrapping_add(1);
        if self.clipboard_filtered.is_empty() || !preserve_selected {
            self.clipboard_picked = 0;
        } else if let Some(prev) = prev_id
            && let Some(pos) = self
                .clipboard_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == prev)
        {
            self.clipboard_picked = pos;
        } else {
            self.clipboard_picked = self.clipboard_picked.min(self.clipboard_filtered.len() - 1);
        }
    }

    pub(crate) fn selected_clipboard_item(&self) -> Option<ClipboardItem> {
        let store = self
            .clipboard_store
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let &idx = self.clipboard_filtered.get(self.clipboard_picked)?;
        store.get(idx).cloned()
    }

    pub(crate) fn toggle_pin_selected_clipboard(&mut self) {
        let Some(id) = self.selected_clipboard_item().map(|i| i.id) else {
            return;
        };
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.toggle_pin(&id, now_unix_secs());
        }
        self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
        self.sync_clipboard_view();
    }

    pub(crate) fn delete_selected_clipboard(&mut self) {
        let Some(id) = self.selected_clipboard_item().map(|i| i.id) else {
            return;
        };
        let prev_pos = self.clipboard_picked;
        {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let _ = store.delete(&id);
        }
        self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
        self.sync_clipboard_view();
        if !self.clipboard_filtered.is_empty() {
            self.clipboard_picked = prev_pos.min(self.clipboard_filtered.len() - 1);
        }
    }

    pub(crate) fn clear_unpinned_clipboard(&mut self) {
        let removed = {
            let mut store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.clear_unpinned()
        };
        if removed > 0 {
            self.clipboard_revision.fetch_add(1, Ordering::AcqRel);
            self.sync_clipboard_view();
        }
    }

    pub(crate) fn on_clip_drag_start(&mut self) {
        self.dragging_out = true;
        self.close_after_drag = false;
    }

    pub(crate) fn on_clip_drag_end(&mut self, outcome: DragOutcome, tx: &mut Tx) {
        self.dragging_out = false;
        let should_close = self.close_after_drag || outcome != DragOutcome::Cancelled;
        self.close_after_drag = false;
        if should_close {
            self.last_hidden_at = Some(Instant::now());
            self.close_focus_policy = CloseFocusPolicy::DeactivateIfPanelKey;
            tx.close_window();
        }
    }

    pub(crate) fn clipboard_drag_item(&self, item_id: &str) -> Option<DragItem> {
        let (item, abs_path) = {
            let store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let item = store.items().iter().find(|i| i.id == item_id)?.clone();
            let path = if item.kind == ClipboardKind::Image {
                store.resolve_image_path(&item)
            } else {
                None
            };
            (item, path)
        };

        match item.kind {
            ClipboardKind::Image => {
                let abs_path = abs_path?;
                if !abs_path.is_file() {
                    return None;
                }
                let mut drag = DragItem::new().file(&abs_path);
                if std::fs::metadata(&abs_path).is_ok_and(|m| m.len() <= 32 * 1024 * 1024)
                    && let Ok(bytes) = std::fs::read(&abs_path)
                {
                    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                        drag = drag.png(bytes);
                    } else if let Some(ext) = abs_path.extension().and_then(|e| e.to_str()) {
                        match ext.to_ascii_lowercase().as_str() {
                            "jpg" | "jpeg" => drag = drag.data("image/jpeg", bytes),
                            "tif" | "tiff" => drag = drag.data("image/tiff", bytes),
                            "webp" => drag = drag.data("image/webp", bytes),
                            "gif" => drag = drag.data("image/gif", bytes),
                            _ => {}
                        }
                    }
                }
                Some(drag)
            }
            ClipboardKind::File => {
                let paths: Vec<PathBuf> = item
                    .file_paths()
                    .into_iter()
                    .filter(|p| p.exists())
                    .collect();
                if paths.is_empty() {
                    return None;
                }
                let mut drag = DragItem::new();
                for path in paths {
                    drag = drag.file(path);
                }
                Some(drag)
            }
            ClipboardKind::Text | ClipboardKind::Link => {
                (!item.content.is_empty()).then(|| DragItem::new().text(&item.content))
            }
        }
    }

    pub(crate) fn preview_selected_clipboard(&mut self, tx: &mut Tx) -> bool {
        let Some(item) = self.selected_clipboard_item() else {
            return false;
        };
        let result = match item.kind {
            ClipboardKind::Image => {
                let abs_path = {
                    let store = self
                        .clipboard_store
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    store.resolve_image_path(&item)
                };
                let Some(path) = abs_path.filter(|p| p.is_file()) else {
                    return false;
                };
                let target = OpenTarget::File(path);
                let preview_app = cfg!(target_os = "macos").then_some(MACOS_PREVIEW_BUNDLE_ID);
                if let Some(app) = preview_app {
                    url_open::open(&target, Some(app)).or_else(|_| url_open::open(&target, None))
                } else {
                    url_open::open(&target, None)
                }
            }
            ClipboardKind::File => {
                let Some(first_path) = item.file_paths().into_iter().find(|p| p.exists()) else {
                    return false;
                };
                let target = OpenTarget::File(first_path.clone());
                if cfg!(target_os = "macos") && is_macos_preview_extension(&first_path) {
                    url_open::open(&target, Some(MACOS_PREVIEW_BUNDLE_ID))
                        .or_else(|_| url_open::open(&target, None))
                } else {
                    url_open::open(&target, None)
                }
            }
            ClipboardKind::Link => {
                let target = resolve_target(&item.content)
                    .unwrap_or_else(|| OpenTarget::Url(item.content.clone()));
                url_open::open(&target, None)
            }
            ClipboardKind::Text => {
                let sanitized: String = item
                    .id
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .collect();
                let stem = if sanitized.is_empty() {
                    "entry"
                } else {
                    sanitized.as_str()
                };
                let preview_dir = self.data_dir.join("preview");
                let path = preview_dir.join(format!("clip-{stem}.txt"));
                if !cfg!(test) && !rune::is_headless() {
                    if std::fs::create_dir_all(&preview_dir).is_err() {
                        return false;
                    }
                    if std::fs::write(&path, item.content.as_bytes()).is_err() {
                        return false;
                    }
                }
                url_open::open(&OpenTarget::File(path), None)
            }
        };
        if result.is_ok() {
            self.action_panel.close();
            self.clip_zoom = false;
            self.sync_window_size(tx);
            self.last_hidden_at = Some(Instant::now());
            self.close_focus_policy = CloseFocusPolicy::DeactivateIfPanelKey;
            tx.close_window();
            true
        } else {
            false
        }
    }

    /// ⌘L: shows the selected clipboard item across the whole panel, or goes back to the list.
    pub(crate) fn toggle_clip_zoom(&mut self, tx: &mut Tx) -> bool {
        if self.clip_zoom {
            self.clip_zoom = false;
        } else if self.selected_clipboard_item().is_some() {
            self.clip_zoom = true;
            self.action_panel.close();
            self.clipboard_filter_open = false;
        } else {
            return false;
        }
        self.sync_window_size(tx);
        self.refocus_active_input(Some(tx));
        true
    }

    /// The image the Quick Look view draws: an image entry, or the first file of a file entry
    /// when it is a raster image Rune can decode.
    pub(crate) fn clip_zoom_image_for(&self, item: &ClipboardItem) -> Option<Image> {
        match item.kind {
            ClipboardKind::Image => self.clip_image_for(item),
            ClipboardKind::File => {
                let path = item
                    .file_paths()
                    .into_iter()
                    .find(|p| is_decodable_image_extension(p) && p.is_file())?;
                let cache = self.icon_cache.as_ref()?;
                Some(self.clip_image_lru.borrow_mut().get_or_load(path, |p| {
                    let img = cache.file(p, 720.0, 2.0);
                    if cfg!(test) || rune::is_headless() {
                        let _ = img.wait();
                    }
                    img
                }))
            }
            ClipboardKind::Text | ClipboardKind::Link => None,
        }
    }

    pub(crate) fn clip_image_for(&self, item: &ClipboardItem) -> Option<Image> {
        let abs_path = {
            let store = self
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.resolve_image_path(item)?
        };
        let cache = self.icon_cache.as_ref()?;
        Some(self.clip_image_lru.borrow_mut().get_or_load(abs_path, |p| {
            let img = cache.file(p, 260.0, 2.0);
            if cfg!(test) || rune::is_headless() {
                let _ = img.wait();
            }
            img
        }))
    }

    fn apply_theme(&mut self, theme: ThemeRef, tx: &mut Tx) {
        self.prefs.theme = theme.clone();
        // A theme picked by hand replaces following the system, as in Settings.
        self.prefs.match_system_appearance = false;
        self.recheck_theme_on_show();
        self.apply_desktop_look(tx);
        self.notch.set_theme_prefs(&self.prefs);
        tx.color_motion(tok::motion::CALM);
        if self.persist_prefs {
            let _ = save_prefs(&self.data_dir, &self.prefs);
        }
        self.settings.update(move |st, st_tx| {
            st.prefs.theme = theme;
            st.prefs.match_system_appearance = false;
            st_tx.color_motion(tok::motion::CALM);
        });
    }

    fn cycle_theme(&mut self, tx: &mut Tx) {
        let themes = list_available_themes(&self.data_dir);
        if themes.is_empty() {
            return;
        }
        let next_idx = themes
            .iter()
            .position(|entry| entry.id.eq_ignore_ascii_case(self.prefs.theme.as_str()))
            .map_or(0, |idx| (idx + 1) % themes.len());
        self.apply_theme(ThemeRef::new(themes[next_idx].id.clone()), tx);
    }

    fn setup(&mut self, waker: Waker) {
        self.icon_cache = Some(ImageCache::new(waker.clone()));
        #[cfg(target_os = "windows")]
        windows_icons::set_waker(waker.clone());
        self.search.set_waker(waker.clone());
        self.fx.set_waker(waker.clone());
        self.updates.set_waker(waker.clone());
        self.dict.set_waker(waker.clone());
        self.schedule.set_waker(waker.clone());
        self.ports.set_waker(waker.clone());
        #[cfg(target_os = "macos")]
        self.spaces.set_waker(waker.clone());
        self.procs.set_waker(waker.clone());
        self.displays.model.start(&self.data_dir, waker.clone());
        self.watcher_waker = Some(waker);
        self.use_latest = !rune::is_headless();
        self.fx
            .sync_enabled(self.prefs.currency_conversion, &self.data_dir);
        self.sync_updates();
        sync_place_nicknames(&self.prefs);
        // Real dictionary offline; headless scenes install a sample lookup themselves.
        if self.use_latest {
            // macOS: Dictionary Services. Linux & Windows: installed StarDict dictionaries.
            let lookup: launch_search::dictionary::LookupFn = if cfg!(not(target_os = "macos")) {
                launch_search::stardict::installed_lookup
            } else {
                launch_macos_ffi::dictionary_definition
            };
            launch_search::dictionary::set_lookup(Some(lookup));
            // Spelling suggestions: local word lists, read on the first miss.
            launch_search::dictionary::set_words(Some(launch_search::dictionary::system_words));
            if self.prefs.clipboard_enabled {
                self.start_watcher_if_ready();
            }
            self.sync_keyword_expander();
        }
    }

    /// Linux desktops without a data-control protocol (GNOME) only let the focused app read the
    /// clipboard, so clipboard history saves what's on it each time the launcher takes focus.
    #[cfg(target_os = "linux")]
    fn save_clipboard_on_open(&mut self, tx: &mut Tx) {
        if cfg!(test)
            || rune::is_headless()
            || !self.prefs.clipboard_enabled
            || launch_clipboard::history_supported()
        {
            return;
        }
        tx.read_clipboard(|s: &mut Launcher, content, tx| {
            let Some((hash, capture)) = clipboard_capture_from(content) else {
                return;
            };
            if s.seen_clipboard_on_open == Some(hash) {
                return;
            }
            s.seen_clipboard_on_open = Some(hash);
            let saved = s
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ingest(capture, launch_clipboard::now_unix_secs())
                .is_some();
            if saved {
                s.clipboard_revision.fetch_add(1, Ordering::AcqRel);
                s.notch
                    .set_last_copied(newest_clip_preview(&s.clipboard_store));
                tx.instant();
            }
        });
    }

    fn start_watcher_if_ready(&mut self) {
        let Some(waker) = self.watcher_waker.clone() else {
            return;
        };
        let store = Arc::clone(&self.clipboard_store);
        let rev = Arc::clone(&self.clipboard_revision);
        let notch = self.notch.clone();
        let notch_store = Arc::clone(&self.clipboard_store);
        self.watcher.start(store, rev, move || {
            waker();
            notch.set_last_copied(newest_clip_preview(&notch_store));
            notch.push_toast(notch::ToastKind::Copied, "Copied");
        });
    }

    fn current_now(&self) -> ZonedDateTime {
        self.fixed_now.clone().unwrap_or_else(ZonedDateTime::now)
    }

    fn icon_for(&self, item: &SearchItem) -> Option<Image> {
        let IconRef::AppBundle(path) = &item.icon else {
            return None;
        };
        self.app_icon_at(path)
    }

    /// The icon of the app bundle at `path`, cached like the root list's app icons.
    pub(crate) fn app_icon_at(&self, path: &Path) -> Option<Image> {
        let cache = self.icon_cache.as_ref()?;
        // Windows: the shell's icon (shortcuts, Store apps), once its worker has it.
        #[cfg(target_os = "windows")]
        if !rune::is_headless() {
            let (w, h, rgba) = windows_icons::icon(path)?;
            return Some(
                self.icon_lru
                    .borrow_mut()
                    .get_or_load(path.to_path_buf(), |_| cache.rgba(w, h, rgba)),
            );
        }
        Some(
            self.icon_lru
                .borrow_mut()
                .get_or_load(path.to_path_buf(), |p| cache.app_icon_scaled(p, 22.0, 2.0)),
        )
    }

    fn refresh_caff_top(&mut self) {
        self.caff_top = caffeinate_view::query_search_item(
            &self.query.text,
            &self.current_now(),
            self.prefs.time_format,
        )
        .or_else(|| sleep_view::query_search_item(self, &self.query.text));
    }

    fn refresh_hypr_top(&mut self) {
        #[cfg(target_os = "linux")]
        {
            self.hypr_top = hyprland_session()
                .then(|| hypr_view::query_workspace_item(&self.query.text))
                .flatten();
        }
    }

    fn has_hypr_top(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.hypr_top.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    fn hypr_top_item(&self) -> Option<&SearchItem> {
        #[cfg(target_os = "linux")]
        {
            self.hypr_top.as_ref()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    fn recompute_filter_sync(&mut self) {
        let mut matcher = Matcher::new(Config::DEFAULT);
        let now = self.current_now();
        let cal_opts = CalendarOptions {
            week_start: self.prefs.week_start,
            time_format: self.prefs.time_format,
        };
        self.answer = if self.prefs.answer_cards {
            evaluate_answer_at_with(&self.query.text, &now, cal_opts)
        } else {
            None
        };
        self.fx.after_evaluate(&now, self.use_latest);
        self.refresh_caff_top();
        self.refresh_hypr_top();
        self.refresh_web_rows();
        if self.query.text.trim().is_empty() {
            (self.filtered, self.pinned_count) =
                self.recents
                    .home_indices(&self.items, self.app_count, self.prefs.show_suggestions);
        } else {
            self.pinned_count = 0;
            let aliases = self.all_aliases();
            self.filtered = apps::filter_items_with_options(
                &mut matcher,
                &self.items,
                &self.query.text,
                self.prefs.search_sensitivity,
                &aliases,
            );
        }
        self.filter_version = self.filter_version.wrapping_add(1);
        self.picked = 0;
    }

    /// Command aliases plus quicklink aliases, keyed by item id.
    fn all_aliases(&self) -> HashMap<String, String> {
        let mut aliases = aliases_map(&self.prefs);
        aliases.extend(quicklinks_view::quicklink_aliases(&self.ql_link));
        aliases
    }

    pub(crate) fn request_filter(&mut self) {
        self.pinned_count = 0;
        let q = self.query.text.clone();
        if !self.use_latest || q.trim().is_empty() {
            self.search.cancel();
            self.recompute_filter_sync();
            return;
        }
        let items = Arc::clone(&self.items);
        let now = self.current_now();
        let answer_cards = self.prefs.answer_cards;
        let cal_opts = CalendarOptions {
            week_start: self.prefs.week_start,
            time_format: self.prefs.time_format,
        };
        let sensitivity = self.prefs.search_sensitivity;
        let aliases = self.all_aliases();
        self.refresh_caff_top();
        self.refresh_hypr_top();
        self.refresh_web_rows();
        self.search.request(q, move |query| {
            let mut matcher = Matcher::new(Config::DEFAULT);
            let answer = if answer_cards {
                evaluate_answer_at_with(&query, &now, cal_opts)
            } else {
                None
            };
            let indices = apps::filter_items_with_options(
                &mut matcher,
                &items,
                &query,
                sensitivity,
                &aliases,
            );
            SearchOutput {
                query,
                answer,
                indices,
            }
        });
    }

    fn apply_items(&mut self, items: Vec<SearchItem>) {
        self.root_apps = items;
        let now_secs = self.current_now_secs();
        let (app_count, combined) = merge_items(
            &self.root_apps,
            &self.snippet_store,
            &self.ql_link,
            &self.caffeine,
            now_secs,
            &self.data_dir,
            &self.prefs,
            self.config_errors_count(),
            self.updates.command_items(&self.prefs),
        );
        self.app_count = app_count;
        self.items = combined;
        self.recompute_filter_sync();
    }

    fn answer_slots(&self) -> usize {
        usize::from(self.answer.is_some())
    }

    fn total_slots(&self) -> usize {
        self.answer_slots() + self.list_len()
    }

    fn list_prefix_len(&self) -> usize {
        usize::from(self.caff_top.is_some()) + usize::from(self.has_hypr_top()) + self.web_top.len()
    }

    pub(crate) fn list_len(&self) -> usize {
        self.list_prefix_len() + self.filtered.len() + self.web_bottom.len()
    }

    pub(crate) fn list_item(&self, i: usize) -> Option<&SearchItem> {
        let mut i = i;
        if let Some(caff) = self.caff_top.as_ref() {
            if i == 0 {
                return Some(caff);
            }
            i -= 1;
        }
        if let Some(hypr) = self.hypr_top_item() {
            if i == 0 {
                return Some(hypr);
            }
            i -= 1;
        }
        if let Some(item) = self.web_top.get(i) {
            return Some(item);
        }
        let i = i - self.web_top.len();
        if let Some(&idx) = self.filtered.get(i) {
            return self.items.get(idx);
        }
        self.web_bottom.get(i - self.filtered.len())
    }

    /// Tile colour slot for row `i`: the item's catalogue index, so colours stay put.
    fn list_tile_idx(&self, i: usize) -> usize {
        i.checked_sub(self.list_prefix_len())
            .and_then(|j| self.filtered.get(j).copied())
            .unwrap_or(i)
    }

    pub(crate) fn picked_app_item(&self) -> Option<&SearchItem> {
        let app_pos = self.picked.checked_sub(self.answer_slots())?;
        self.list_item(app_pos)
    }

    fn current_scroll_key(&self) -> Option<String> {
        if self.answer.is_some() && self.picked == 0 {
            return None;
        }
        self.picked_app_item().map(|item| item.id.0.clone())
    }
}

/// How far a page of text (a definition, an AI conversation) is scrolled, so that ↑ and ↓ can
/// move it while the query field keeps the focus.
#[derive(Clone, Default)]
pub(crate) struct TextScroll(Rc<Cell<f32>>);

impl TextScroll {
    /// One press of an arrow key, as Rune scrolls a focused scroll view.
    const LINE: f32 = 40.0;

    /// Follows the scroll view `view`.
    pub(crate) fn track(&self, view: El) -> El {
        let offset = Rc::clone(&self.0);
        view.on_scroll_offset(move |at| offset.set(at.offset[1]))
    }

    /// Scrolls the view keyed `key` when `ev` is ↑ or ↓ (or their Vim keys).
    pub(crate) fn handle_key(
        &self,
        key: &str,
        ev: &KeyEvent,
        style: NavStyle,
        tx: &mut Tx,
    ) -> bool {
        let by = if is_nav_down(ev, style) {
            Self::LINE
        } else if is_nav_up(ev, style) {
            -Self::LINE
        } else {
            return false;
        };
        let to = (self.0.get() + by).max(0.0);
        // Two presses can land before the next frame reports the offset.
        self.0.set(to);
        tx.scroll_to_y(key, to);
        true
    }
}

/// The list a screen's keyboard selection moves through.
pub(crate) struct SelectedRow {
    /// Key of the scroll view around the list.
    list: &'static str,
    /// Key of the selected row; `None` while the selection is above the list (an answer card).
    row: Option<String>,
    /// The first row: shown with whatever heads the list (padding, a section title).
    first: bool,
}

impl SelectedRow {
    pub(crate) fn indexed(list: &'static str, row: &str, picked: usize) -> Self {
        Self {
            list,
            row: Some(format!("{row}-{picked}")),
            first: picked == 0,
        }
    }

    /// Scrolls the list just far enough to show the row.
    pub(crate) fn reveal(self, tx: &mut Tx) {
        match self.row {
            Some(row) if !self.first => tx.scroll_into_view_in(self.list, row),
            _ => tx.scroll_to(self.list, 0.0, 0.0),
        }
    }
}

impl Launcher {
    /// The selected row of the list on screen, if this screen has one.
    fn selected_row(&self) -> Option<SelectedRow> {
        let indexed = SelectedRow::indexed;
        if self.action_panel.open {
            return Some(indexed(
                "action-panel-scroll",
                "action-panel-row",
                self.action_panel.picked,
            ));
        }
        Some(match self.mode {
            LauncherMode::Root => SelectedRow {
                list: "results-scroll",
                row: self.current_scroll_key(),
                first: self.picked <= self.answer_slots(),
            },
            LauncherMode::Clipboard => SelectedRow {
                list: "clip-list-scroll",
                row: Some(self.selected_clipboard_item()?.id),
                first: self.clipboard_picked == 0,
            },
            LauncherMode::Snippets => SelectedRow {
                list: "snip-list-scroll",
                row: Some(self.selected_snippet()?.id),
                first: self.snippet_picked == 0,
            },
            LauncherMode::Notes => indexed(
                "notes-search-scroll",
                "notes-search-row",
                self.notes_search.picked,
            ),
            LauncherMode::Quicklinks => indexed("ql-scroll", "ql-row", self.ql.picked),
            LauncherMode::Caffeinate => indexed("caff-scroll", "caff-row", self.caff.picked),
            LauncherMode::Processes => indexed("proc-scroll", "proc-row", self.procs.picked),
            LauncherMode::Ports => indexed("ports-scroll", "port-row", self.ports.picked),
            LauncherMode::Displays => {
                indexed("displays-scroll", "display-row", self.displays.picked)
            }
            LauncherMode::Schedule => {
                indexed("schedule-scroll", "schedule-row", self.schedule.picked)
            }
            LauncherMode::Sleep => indexed("sleep-scroll", "sleep-row", self.bedtime.picked),
            LauncherMode::CalcHistory => indexed("calc-scroll", "calc-row", self.calc.picked),
            LauncherMode::QuickAi if self.ai.subview == AiSubview::History => indexed(
                "ai-history-scroll",
                "ai-history-row",
                self.ai.history_picked,
            ),
            #[cfg(target_os = "linux")]
            LauncherMode::Hypr => indexed("hypr-scroll", "hypr-row", self.hypr.picked),
            // Emoji and Spaces lay out more than one item per row and scroll themselves.
            _ => return None,
        })
    }

    /// Keeps the keyboard selection on screen. Every handler that moves the selection or changes
    /// what is listed calls this, so the mouse is never needed to find it.
    pub(crate) fn reveal_selection(&self, tx: &mut Tx) {
        if let Some(selected) = self.selected_row() {
            selected.reveal(tx);
        }
    }
}

pub(crate) const MACOS_PREVIEW_BUNDLE_ID: &str = "com.apple.Preview";

/// Raster formats Rune's image decoder handles (what Quick Look can draw for a file).
fn is_decodable_image_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        matches!(
            e.to_ascii_lowercase().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "tif" | "tiff"
        )
    })
}

fn is_macos_preview_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "heic"
            | "heif"
            | "tiff"
            | "tif"
            | "bmp"
            | "pdf"
            | "psd"
            | "icns"
            | "ico"
            | "svg"
    )
}

pub(crate) fn clipboard_preview_action_label(item: &ClipboardItem) -> &'static str {
    match item.kind {
        ClipboardKind::Image => {
            if cfg!(target_os = "macos") {
                "Open in Preview"
            } else {
                "Open Image"
            }
        }
        ClipboardKind::File => {
            if cfg!(target_os = "macos")
                && item
                    .file_paths()
                    .first()
                    .is_some_and(|p| is_macos_preview_extension(p))
            {
                "Open in Preview"
            } else {
                "Open File"
            }
        }
        ClipboardKind::Link => "Open Link",
        ClipboardKind::Text => "Open Full Text",
    }
}

fn scene_fixed_now() -> ZonedDateTime {
    jiff::civil::date(2026, 11, 27)
        .at(14, 30, 0, 0)
        .in_tz("Australia/Adelaide")
        .unwrap_or_else(|_| ZonedDateTime::now())
}

/// The display the launcher opens on for the Top and Center positions. macOS: the one under
/// the mouse pointer, as Spotlight does, so it follows the screen being worked on; the
/// primary display when that can't be read (off the main thread, so in tests). Elsewhere the
/// primary display, as before (Hyprland and GNOME place it on the focused monitor).
fn launcher_display_target() -> DisplayTarget {
    #[cfg(target_os = "macos")]
    if let Some(id) = launch_macos_ffi::pointer_display() {
        return DisplayTarget::Native(rune::NativeDisplayId::MacOS(id));
    }
    DisplayTarget::Primary
}

pub(crate) fn launcher_placement_for(
    pos: WindowPosition,
    height: f32,
) -> (DisplayTarget, OverlayPlacement) {
    match pos {
        WindowPosition::Cursor => (
            DisplayTarget::UnderPointer,
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 140.0,
                align: Align::Center,
                inset: 0.0,
            },
        ),
        WindowPosition::Top => (
            launcher_display_target(),
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 48.0,
                align: Align::Center,
                inset: 0.0,
            },
        ),
        WindowPosition::Center => {
            let target = launcher_display_target();
            let displays = rune::displays();
            let shown_on = match &target {
                DisplayTarget::Native(id) => displays.iter().find(|d| d.native_id() == Some(*id)),
                _ => None,
            }
            .or_else(|| displays.iter().find(|d| d.primary))
            .or_else(|| displays.first());
            let center_margin = shown_on
                .map(|d| {
                    let scale = if d.scale > 0.0 { d.scale as f32 } else { 1.0 };
                    let disp_h = d.size.1 as f32 / scale;
                    ((disp_h - height) * 0.5).max(48.0)
                })
                .unwrap_or(260.0);
            (
                target,
                OverlayPlacement::Edge {
                    edge: ScreenEdge::Top,
                    margin: center_margin,
                    align: Align::Center,
                    inset: 0.0,
                },
            )
        }
    }
}

/// A Windows Store/AppsFolder app (`shell:AppsFolder\\<AUMID>`), which has no file of its own.
fn is_apps_folder_app(path: &Path) -> bool {
    launch_search::windows_apps::apps_folder_id(path).is_some()
}

/// What the launcher read off the clipboard as a history capture, with a hash of its content
/// (files, else image, else text, as the store ranks them). `None` when it holds nothing.
#[cfg(target_os = "linux")]
fn clipboard_capture_from(
    content: &rune::ClipboardContent,
) -> Option<(u64, launch_clipboard::ClipboardCapture)> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut capture = launch_clipboard::ClipboardCapture::default();
    if !content.files().is_empty() {
        content.files().hash(&mut hasher);
        capture.pasteboard_types.push("text/uri-list".to_owned());
        capture.files = content.files().to_vec();
    } else if let Some(image) = content.image() {
        image.png().hash(&mut hasher);
        capture.pasteboard_types.push("image/png".to_owned());
        capture.image = Some(launch_clipboard::CapturedImage {
            bytes: image.png().to_vec(),
            format: launch_clipboard::ImageFormat::Png,
        });
    } else if !content.text().is_empty() {
        content.text().hash(&mut hasher);
        capture
            .pasteboard_types
            .push("text/plain;charset=utf-8".to_owned());
        capture.text = Some(content.text().to_owned());
    } else {
        return None;
    }
    Some((hasher.finish(), capture))
}

/// Opens an app item: macOS bundles through Rune (`NSWorkspace`); on Linux a `.desktop` entry
/// is started through Hyprland, or the session bus elsewhere (`desktop_launch`); on Windows
/// shortcuts open through Rune (`ShellExecuteW`) and Store apps through the shell's activation
/// manager. Headless runs record the request instead.
fn open_app_path(tx: &mut Tx, path: &Path) {
    #[cfg(target_os = "linux")]
    if !rune::is_headless() && path.extension().is_some_and(|e| e == "desktop") {
        desktop_launch::launch_desktop_entry(path);
        return;
    }
    // Windows: a Store/AppsFolder app; shortcuts and `.exe` files open as files below.
    #[cfg(target_os = "windows")]
    if !rune::is_headless()
        && let Some(app_id) = launch_search::windows_apps::apps_folder_id(path)
    {
        launch_macos_ffi::activate_app(app_id);
        return;
    }
    let _ = tx.open_path(path);
}

thread_local! {
    /// Main-thread AppKit observers the launcher keeps for the app's lifetime.
    #[cfg(target_os = "macos")]
    static LAUNCHER_OBSERVERS: std::cell::RefCell<Vec<launch_macos_ffi::Observer>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn toggle_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() {
        s.keyword_expander.set_suppressed(false);
        s.last_hidden_at = Some(Instant::now());
        s.close_focus_policy = CloseFocusPolicy::RestorePrevious;
        tx.close_window();
    } else {
        s.capture_active_app();
        s.prepare_reopen_at(Instant::now(), Some(tx));
        s.place_launcher();
        s.open_me(tx);
    }
}

pub(crate) fn open_clipboard_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() && s.mode == LauncherMode::Clipboard {
        s.keyword_expander.set_suppressed(false);
        s.last_hidden_at = Some(Instant::now());
        s.close_focus_policy = CloseFocusPolicy::RestorePrevious;
        tx.close_window();
    } else {
        s.capture_active_app();
        s.show_clipboard_from_shortcut(tx);
    }
}

pub(crate) fn open_snippets_launcher(s: &mut Launcher, tx: &mut Tx) {
    if s.me.is_visible() && s.mode == LauncherMode::Snippets {
        s.keyword_expander.set_suppressed(false);
        s.last_hidden_at = Some(Instant::now());
        s.close_focus_policy = CloseFocusPolicy::RestorePrevious;
        tx.close_window();
    } else {
        s.capture_active_app();
        s.recheck_theme_on_show();
        s.last_hidden_at = None;
        s.enter_snippets_mode(Some(tx));
        s.place_launcher();
        s.open_me(tx);
    }
}

/// Plain copy of the Caffeinate state for the notch.
fn notch_snapshot(state: &CaffeinateState) -> notch::CafSnapshot {
    notch::CafSnapshot {
        active: state.active,
        started_at: state.started_at,
        deadline: if state.mode == CaffeinateMode::Timed {
            state.deadline
        } else {
            None
        },
        keep_display: state.keep_display,
    }
}

/// The newest clipboard entry's preview (the notch's "Last copied" row).
fn newest_clip_preview(store: &Mutex<ClipboardStore>) -> Option<String> {
    let store = store.lock().unwrap_or_else(|e| e.into_inner());
    store
        .items()
        .iter()
        .max_by_key(|i| i.updated_at_secs)
        .map(|i| i.preview.clone())
}

/// Keycaps for the notch's quick-launch tiles (Clipboard, Snippets, Notes, Quicklinks).
pub(crate) fn notch_tile_hotkeys(prefs: &UserPrefs, notes: &notes_view::NotesLink) -> [String; 4] {
    // Compositor key bindings, not Launch, own hotkeys on Linux: no keycaps to show there.
    let caps = |raw: &str| {
        if cfg!(target_os = "linux") || raw.trim().is_empty() {
            String::new()
        } else {
            format_shortcut_hint(raw)
        }
    };
    [
        caps(&prefs.clipboard_shortcut),
        caps(&prefs.snippets_shortcut),
        caps(&notes.settings().shortcut),
        String::new(),
    ]
}

/// Opens the launcher on one of the notch's quick-launch views.
fn open_launcher_for(s: &mut Launcher, tx: &mut Tx, target: notch::QuickTarget) {
    s.capture_active_app();
    s.recheck_theme_on_show();
    s.last_hidden_at = None;
    match target {
        notch::QuickTarget::Clipboard => s.enter_clipboard_mode(Some(tx)),
        notch::QuickTarget::Snippets => s.enter_snippets_mode(Some(tx)),
        notch::QuickTarget::Notes => s.enter_notes_mode(Some(tx)),
        notch::QuickTarget::Quicklinks => s.enter_quicklinks_mode(Some(tx)),
    }
    s.place_launcher();
    s.open_me(tx);
}

/// Runs the notch panel's commands on the launcher's event loop (it owns Caffeinate prefs,
/// the clipboard and the launcher window).
fn notch_commands(launcher: AppHandle<Launcher>) -> notch::CommandSink {
    Arc::new(move |cmd| {
        launcher.update(move |s, tx| {
            let now = s.current_now_secs();
            match cmd {
                // Sound, brightness and the player are handled in notch_host before reaching here.
                notch::NotchCommand::RefreshMedia { .. }
                | notch::NotchCommand::SetVolume(_)
                | notch::NotchCommand::SetMuted(_)
                | notch::NotchCommand::SetBrightness { .. }
                | notch::NotchCommand::SetNightLight(_)
                | notch::NotchCommand::RefreshLayout
                | notch::NotchCommand::CycleKeyboardLayout
                | notch::NotchCommand::RefreshNowPlaying
                | notch::NotchCommand::Player(..)
                | notch::NotchCommand::RefreshSchedule
                | notch::NotchCommand::RequestCalendarAccess
                | notch::NotchCommand::OpenScheduleEvent(_) => {}
                notch::NotchCommand::ToggleCaffeinate => {
                    s.caffeine.toggle(
                        s.prefs.caffeinate_default_duration,
                        s.prefs.caffeinate_keep_display_awake,
                        now,
                    );
                    s.on_caffeinate_changed();
                }
                notch::NotchCommand::StartCaffeinate(minutes) => {
                    s.caffeine
                        .start(minutes, s.prefs.caffeinate_keep_display_awake, now);
                    s.on_caffeinate_changed();
                }
                notch::NotchCommand::SetKeepDisplay(on) => {
                    if on != s.prefs.caffeinate_keep_display_awake {
                        s.toggle_caffeinate_keep_display();
                    } else {
                        s.caffeine.set_keep_display(on, now);
                    }
                    s.on_caffeinate_changed();
                }
                notch::NotchCommand::Open(target) => open_launcher_for(s, tx, target),
                notch::NotchCommand::OpenMySchedule => {
                    s.capture_active_app();
                    s.enter_schedule_mode(Some(tx));
                    s.place_launcher();
                    s.open_me(tx);
                }
                notch::NotchCommand::PasteLastCopied => {
                    paste_newest_clipboard(s, tx);
                }
                notch::NotchCommand::SnoozeBedtime => s.snooze_counting_down_routine(),
                notch::NotchCommand::SkipBedtime => s.skip_counting_down_routine(),
            }
        });
    })
}

pub(crate) fn toggle_caffeinate_launcher(s: &mut Launcher, tx: &mut Tx) {
    s.toggle_caffeinate(tx);
}

/// Hides Launch and pastes `rendered` into the app that gets focus back: Linux copies it and
/// has Hyprland send the paste shortcut; Windows copies it and sends Ctrl+V to `target_pid`'s
/// window; macOS posts ⌘V to `target_pid`, restoring the clipboard afterwards when `restore`.
pub(crate) fn paste_rendered_after_hide(
    s: &mut Launcher,
    tx: &mut Tx,
    rendered: launch_snippets::RenderedSnippet,
    restore: bool,
    target_pid: Option<i32>,
) {
    #[cfg(target_os = "linux")]
    {
        // No restore: Wayland apps read the clipboard whenever they like after the paste
        // shortcut, so putting the old contents back could paste those instead.
        let _ = (restore, target_pid);
        tx.copy(&rendered.plain);
        reset_and_close(s, tx);
        hyprland::paste_into_active_window();
    }
    #[cfg(target_os = "windows")]
    {
        // No restore either: putting the old contents back could race the target's paste.
        // The copy is Launch's own, so it stays out of clipboard history (as on macOS).
        let _ = restore;
        s.watcher.suppress_text(&rendered.plain);
        match &rendered.html {
            Some(html) => {
                tx.copy_rich(ClipboardContent::new(&rendered.plain).with_html(html.as_str()));
            }
            None => tx.copy(&rendered.plain),
        }
        reset_and_close(s, tx);
        windows_paste(s, target_pid, rendered.cursor_rewind_chars);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        reset_and_close(s, tx);
        launch_snippets::paste_rendered_delayed(rendered, restore, target_pid);
    }
}

/// Windows: sends Ctrl+V to `target_pid`'s window once Launch has hidden; when it can't, the
/// item stays copied and the toast says so.
#[cfg(target_os = "windows")]
fn windows_paste(s: &Launcher, target_pid: Option<i32>, cursor_rewind: usize) {
    let notch = s.notch.clone();
    launch_clipboard::paste_into_window(target_pid, cursor_rewind, move |why| {
        notch.push_toast(notch::ToastKind::Copied, why.toast());
    });
}

/// Pastes what's already on the clipboard into the app that gets focus once Launch has hidden.
pub(crate) fn post_paste_after_hide(s: &Launcher, target_pid: Option<i32>) {
    #[cfg(target_os = "linux")]
    {
        let _ = (s, target_pid);
        hyprland::paste_into_active_window();
    }
    #[cfg(target_os = "windows")]
    windows_paste(s, target_pid, 0);
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = s;
        post_cmd_v_delayed(target_pid);
    }
}

pub(crate) fn reset_and_close(s: &mut Launcher, tx: &mut Tx) {
    reset_and_close_with_policy(s, tx, CloseFocusPolicy::RestorePrevious);
}

pub(crate) fn reset_and_close_launching(s: &mut Launcher, tx: &mut Tx) {
    reset_and_close_with_policy(s, tx, CloseFocusPolicy::DeactivateIfPanelKey);
}

pub(crate) fn reset_and_close_for_own_window(s: &mut Launcher, tx: &mut Tx) {
    reset_and_close_with_policy(s, tx, CloseFocusPolicy::LeaveFocus);
}

fn reset_and_close_with_policy(s: &mut Launcher, tx: &mut Tx, policy: CloseFocusPolicy) {
    s.pending_system_confirm = None;
    s.root_flash = None;
    s.keyword_expander.set_suppressed(false);
    s.action_panel.close();
    s.clip_zoom = false;
    s.sync_window_size(tx);
    s.ql.prompt = None;
    s.ql.editor = None;
    s.clipboard_filter_open = false;
    s.snippet_filter_open = false;
    s.caff.query.clear();
    s.caff.picked = 0;
    s.procs.reset();
    s.ports.reset();
    s.displays.reset();
    s.dict.reset();
    s.emoji.reset_view();
    s.calc.reset_view();
    s.ai.cancel_stream();
    #[cfg(target_os = "linux")]
    s.hypr.reset();
    #[cfg(target_os = "macos")]
    s.spaces.reset();
    let reset_mode = matches!(
        s.mode,
        LauncherMode::Processes
            | LauncherMode::Ports
            | LauncherMode::Displays
            | LauncherMode::Dictionary
            | LauncherMode::Schedule
            | LauncherMode::Sleep
            | LauncherMode::Emoji
            | LauncherMode::CalcHistory
            | LauncherMode::QuickAi
    ) || {
        #[cfg(target_os = "linux")]
        {
            s.mode == LauncherMode::Hypr
        }
        #[cfg(target_os = "macos")]
        {
            s.mode == LauncherMode::Spaces
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            false
        }
    };
    if reset_mode {
        s.mode = LauncherMode::Root;
    }
    s.exit_snippets_mode(Some(tx));
    s.query.clear();
    let caff_rev = s.caffeine.revision();
    if caff_rev != s.seen_caffeine_revision {
        s.seen_caffeine_revision = caff_rev;
        s.refresh_items_from_prefs();
    } else {
        s.recompute_filter_sync();
    }
    s.sync_window_size(tx);
    s.last_hidden_at = Some(Instant::now());
    s.close_focus_policy = policy;
    tx.close_window();
}

fn copy_answer(s: &mut Launcher, tx: &mut Tx, alt: bool) -> bool {
    let Some(card) = s.answer.as_ref() else {
        return false;
    };
    let text = if alt {
        card.alt_copy_value.as_deref().unwrap_or(&card.copy_value)
    } else {
        &card.copy_value
    }
    .to_owned();
    s.record_calculation();
    tx.copy(text);
    reset_and_close(s, tx);
    true
}

/// Tab on a calculator card: the answer replaces the query, so the next calculation can
/// build on it (`96.6` → `96.6 * 2`).
fn use_answer_as_query(s: &mut Launcher, tx: &mut Tx) -> bool {
    let Some(value) = s
        .answer
        .as_ref()
        .filter(|c| calc_history_view::is_calculator_card(c))
        .map(|c| c.copy_value.clone())
    else {
        return false;
    };
    s.record_calculation();
    s.query = TextEdit::new(&value);
    s.query.focused = true;
    s.recompute_filter_sync();
    s.sync_window_size(tx);
    tx.focus_when_shown("query", false);
    true
}

fn execute_picked(s: &mut Launcher, tx: &mut Tx, alt: bool) {
    if s.answer.is_some() && s.picked == 0 {
        if !alt
            && s.answer
                .as_ref()
                .is_some_and(|c| c.kind == AnswerKind::Definition)
        {
            s.open_answer_definition(tx);
            return;
        }
        if s.answer
            .as_ref()
            .is_some_and(|c| c.kind == AnswerKind::CurrencyOff)
        {
            s.open_settings_at(settings::SettingsSection::Advanced);
            reset_and_close(s, tx);
            return;
        }
        copy_answer(s, tx, alt);
        return;
    }
    let Some(item) = s.picked_app_item().cloned() else {
        return;
    };
    match item.actions.first() {
        Some(Action::OpenPath(path)) => {
            s.record_recent(&item.id.0);
            open_app_path(tx, path);
            reset_and_close_launching(s, tx);
        }
        Some(Action::SetTheme(theme)) => {
            s.record_recent(&item.id.0);
            s.apply_theme(theme.clone(), tx);
            s.query.clear();
            s.recompute_filter_sync();
            s.sync_window_size(tx);
        }
        Some(Action::RescanApps) => {
            s.record_recent(&item.id.0);
            s.rescan_apps();
            s.query.clear();
            s.recompute_filter_sync();
            s.sync_window_size(tx);
        }
        Some(Action::CycleTheme) => {
            s.record_recent(&item.id.0);
            s.cycle_theme(tx);
            s.query.clear();
            s.recompute_filter_sync();
            s.sync_window_size(tx);
        }
        Some(Action::OpenClipboardHistory) => {
            s.record_recent(&item.id.0);
            s.enter_clipboard_mode(Some(tx));
        }
        Some(Action::OpenSnippets) => {
            s.record_recent(&item.id.0);
            s.enter_snippets_mode(Some(tx));
        }
        Some(Action::CreateSnippet) => {
            s.record_recent(&item.id.0);
            s.open_new_snippet_editor(Some(tx));
        }
        Some(Action::RunSnippet(snippet_id)) => {
            s.record_recent(&item.id.0);
            let id = snippet_id.clone();
            let paste = snippet_paste_on_enter(s, alt);
            s.execute_snippet_by_id(&id, tx, paste);
        }
        Some(Action::QuitLaunch) => tx.quit(),
        Some(Action::UpdateLaunch) => s.pick_update(tx),
        Some(Action::OpenSettings) => {
            s.record_recent(&item.id.0);
            s.show_settings();
        }
        Some(Action::SetUpPermissions) => {
            s.record_recent(&item.id.0);
            s.open_permissions_setup();
        }
        Some(Action::ImportFromRaycast) => {
            s.record_recent(&item.id.0);
            s.settings.update(|st, _| {
                st.ui.section = settings::SettingsSection::Advanced;
                st.ui.open_dropdown = None;
            });
            s.show_settings();
        }
        Some(Action::OpenNotes) => {
            s.record_recent(&item.id.0);
            s.notes.open();
            reset_and_close_for_own_window(s, tx);
        }
        Some(Action::CreateNote) => {
            s.record_recent(&item.id.0);
            s.new_note_from_launcher(tx);
        }
        Some(Action::SearchNotes) => {
            s.record_recent(&item.id.0);
            s.enter_notes_mode(Some(tx));
        }
        Some(Action::CopyText(value)) => {
            s.record_recent(&item.id.0);
            tx.copy(value);
            reset_and_close(s, tx);
        }
        Some(Action::OpenQuicklink(id)) => {
            let id = id.clone();
            s.begin_quicklink(&id, tx);
        }
        Some(Action::CreateQuicklink) => {
            s.record_recent(&item.id.0);
            s.open_quicklink_editor(None, Some(tx));
        }
        Some(Action::SearchQuicklinks) => {
            s.record_recent(&item.id.0);
            s.enter_quicklinks_mode(Some(tx));
        }
        Some(Action::OpenUrl(url)) => {
            let url = url.clone();
            s.open_web_url(&url, tx);
        }
        Some(Action::OpenSystemSetting(url)) => {
            s.record_recent(&item.id.0);
            s.open_web_url(url, tx);
        }
        Some(Action::CompleteQuery(text_value)) => {
            let text_value = text_value.clone();
            s.complete_query(&text_value, tx);
        }
        Some(Action::ToggleCaffeinate) => {
            s.record_recent(&item.id.0);
            s.toggle_caffeinate(tx);
        }
        Some(Action::CaffeinateMenu) => {
            s.record_recent(&item.id.0);
            s.enter_caffeinate_mode(Some(tx));
        }
        Some(Action::CaffeinateFor(minutes)) => {
            let minutes = *minutes;
            s.start_caffeinate_for(minutes, tx);
        }
        Some(Action::CaffeinateUntil(deadline)) => {
            let deadline = *deadline;
            s.start_caffeinate_until(deadline, tx);
        }
        Some(Action::Decaffeinate) => {
            if item.id.0 == "builtin:decaffeinate" {
                s.record_recent(&item.id.0);
            }
            s.stop_caffeinate(tx);
        }
        Some(Action::KillProcess) => {
            s.record_recent(&item.id.0);
            s.enter_process_mode(ProcessSort::Name, Some(tx));
        }
        Some(Action::OpenPorts) => {
            s.record_recent(&item.id.0);
            s.enter_ports_mode(Some(tx));
        }
        Some(Action::Displays) => {
            s.record_recent(&item.id.0);
            s.enter_displays_mode(Some(tx));
        }
        #[cfg(target_os = "macos")]
        Some(Action::Spaces) => {
            s.record_recent(&item.id.0);
            s.enter_spaces_mode(Some(tx));
        }
        Some(Action::Define) => {
            s.record_recent(&item.id.0);
            s.enter_dictionary_mode(None, Some(tx));
        }
        Some(Action::MySchedule) => {
            s.record_recent(&item.id.0);
            s.enter_schedule_mode(Some(tx));
        }
        Some(Action::SleepSchedule) => {
            s.record_recent(&item.id.0);
            s.enter_sleep_mode(Some(tx));
        }
        Some(Action::SleepTimerIn(minutes)) => {
            if item.id.0 == "builtin:sleep-timer" {
                s.record_recent(&item.id.0);
            }
            let at = s.current_now_secs() + i64::from(*minutes) * 60;
            s.start_sleep_timer(at, tx);
        }
        Some(Action::SleepTimerAt(at)) => {
            let at = *at;
            s.start_sleep_timer(at, tx);
        }
        Some(Action::CancelSleepTimer) => s.cancel_sleep_timer(Some(tx)),
        Some(Action::SearchEmoji) => {
            s.record_recent(&item.id.0);
            s.enter_emoji_mode(Some(tx));
        }
        Some(Action::CalculatorHistory) => {
            s.record_recent(&item.id.0);
            s.enter_calc_history_mode(Some(tx));
        }
        Some(Action::QuickAi) => {
            s.record_recent(&item.id.0);
            s.enter_ai_mode(None, Some(tx));
        }
        Some(Action::SearchAiChats) => {
            s.record_recent(&item.id.0);
            s.enter_ai_history_mode(Some(tx));
        }
        Some(Action::SystemMonitor) => {
            s.record_recent(&item.id.0);
            s.enter_process_mode(ProcessSort::Cpu, Some(tx));
        }
        Some(Action::SystemCommand(cmd)) => {
            let cmd = *cmd;
            let immediate = alt && cmd.supports_immediate();
            if cfg!(any(target_os = "linux", target_os = "windows"))
                && !immediate
                && cmd.confirms_on_linux()
                && s.pending_system_confirm != Some(cmd)
            {
                s.pending_system_confirm = Some(cmd);
                return;
            }
            s.pending_system_confirm = None;
            // Run first: when it can't (logind refuses, no polkit agent …) the launcher stays
            // open and says why instead of closing on nothing.
            if let Err(err) = system_cmd::run(cmd, immediate) {
                s.root_flash = Some(err);
                return;
            }
            reset_and_close_launching(s, tx);
        }
        Some(Action::Hypr(cmd)) => {
            let cmd = *cmd;
            #[cfg(target_os = "linux")]
            {
                if let Some(list) = hypr_view::list_for(cmd) {
                    s.record_recent(&item.id.0);
                    s.enter_hypr_mode(list, Some(tx));
                } else {
                    match hypr_view::run_quick_command(cmd) {
                        Ok(_) => {
                            if !matches!(cmd, HyprCommand::FocusWorkspace(_)) {
                                s.record_recent(&item.id.0);
                            }
                            if !cfg!(test)
                                && !rune::is_headless()
                                && cmd == HyprCommand::ReloadConfig
                            {
                                s.hypr_config_errors = hyprland::config::errors().len();
                                s.invalidate_hypr_show_cache();
                                s.refresh_items_from_prefs();
                            }
                            reset_and_close_launching(s, tx);
                        }
                        Err(err) => {
                            s.root_flash = Some(err);
                        }
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = cmd;
                reset_and_close(s, tx);
            }
        }
        _ => {
            reset_and_close(s, tx);
        }
    }
}

pub(crate) fn has_only_cmd_mods(mods: rune::Mods, shift: bool) -> bool {
    let extra_ctrl = cfg!(target_os = "macos") && mods.ctrl;
    let extra_logo = !cfg!(target_os = "macos") && mods.logo;
    mods.shift == shift && !mods.alt && !extra_ctrl && !extra_logo
}

pub(crate) fn is_cmd_key(ev: &KeyEvent, key: Key) -> bool {
    ev.mods.cmd && has_only_cmd_mods(ev.mods, false) && ev.key == key
}

pub(crate) fn is_cmd_char(ev: &KeyEvent, ch: char) -> bool {
    has_only_cmd_mods(ev.mods, false)
        && (ev.is_command(ch)
            || (ev.mods.cmd
                && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()))))
}

fn digit_slot(ev: &KeyEvent) -> Option<usize> {
    let extra_ctrl = cfg!(target_os = "macos") && ev.mods.ctrl;
    let extra_logo = !cfg!(target_os = "macos") && ev.mods.logo;
    if ev.mods.alt || extra_ctrl || extra_logo {
        return None;
    }
    for (idx, digit) in ('1'..='9').enumerate() {
        let matched = ev.is_command(digit)
            || (ev.mods.cmd && matches!(&ev.key, Key::Text(t) if t == &digit.to_string()));
        if matched {
            return Some(idx);
        }
    }
    None
}

pub(crate) fn copy_or_paste_clipboard_picked(s: &mut Launcher, tx: &mut Tx, paste: bool) -> bool {
    let Some(item) = s.selected_clipboard_item() else {
        return false;
    };
    copy_or_paste_clipboard_item(s, tx, item, paste)
}

/// The notch's "Last copied ↵ paste": pastes the newest clipboard entry into the active app.
fn paste_newest_clipboard(s: &mut Launcher, tx: &mut Tx) -> bool {
    let item = {
        let store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        store
            .items()
            .iter()
            .max_by_key(|i| i.updated_at_secs)
            .cloned()
    };
    item.is_some_and(|item| copy_or_paste_clipboard_item(s, tx, item, true))
}

fn copy_or_paste_clipboard_item(
    s: &mut Launcher,
    tx: &mut Tx,
    item: ClipboardItem,
    paste: bool,
) -> bool {
    let target_pid = s.paste_target_pid();
    let will_paste = paste && !cfg!(test) && !rune::is_headless() && s.ensure_post_paste_access();
    // This screen's drag source listens for clipboard offers while it is open. One sent as the
    // window closes gets lost on the way, and the next one after that breaks the connection to
    // Hyprland and ends Launch. So close first, and copy once Hyprland no longer sends them here.
    #[cfg(target_os = "linux")]
    if !cfg!(test) && !rune::is_headless() && hyprland::socket().is_some() {
        reset_and_close(s, tx);
        let launcher = s.me.clone();
        hyprland::after_panel_closes("launch-copy", move || {
            launcher.update(move |s, tx| write_clipboard_item(s, tx, item, will_paste));
            if will_paste {
                // Rune copies on a thread of its own; pressing paste before it is done pastes
                // nothing.
                std::thread::sleep(std::time::Duration::from_millis(80));
                launcher.update(move |s, _| post_paste_after_hide(s, target_pid));
            }
        });
        return true;
    }
    write_clipboard_item(s, tx, item, will_paste);
    reset_and_close(s, tx);
    if will_paste {
        post_paste_after_hide(s, target_pid);
    }
    true
}

/// Puts a history item back on the clipboard.
fn write_clipboard_item(s: &mut Launcher, tx: &mut Tx, item: ClipboardItem, will_paste: bool) {
    // macOS writes the pasteboard itself before posting ⌘V; Linux and Windows copy through Rune
    // as a plain copy does, then send the paste shortcut (Hyprland; SendInput on Windows).
    let native_write = will_paste && cfg!(target_os = "macos");
    let (abs_image_path, touched) = {
        let mut store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        let path = store.resolve_image_path(&item);
        let touched = if s.prefs.clipboard_bump_on_use {
            store.touch_used(&item.id, now_unix_secs())
        } else {
            false
        };
        (path, touched)
    };
    if touched {
        s.clipboard_revision.fetch_add(1, Ordering::AcqRel);
    }
    s.watcher.suppress_fingerprint(&item.fingerprint);

    if native_write {
        let _guard = ClipboardOpGuard::acquire();
        let wrote = match item.kind {
            ClipboardKind::Text | ClipboardKind::Link => write_text_to_pasteboard(&item.content),
            ClipboardKind::File => write_files_to_pasteboard(&item.file_paths(), &item.content),
            ClipboardKind::Image => {
                let mut img_wrote = false;
                if let Some(path) = abs_image_path
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    let is_gif = path.extension().is_some_and(|e| e == "gif");
                    img_wrote = if is_gif {
                        write_gif_to_pasteboard(&path, &bytes, None)
                    } else {
                        write_png_to_pasteboard(&bytes)
                    };
                }
                if img_wrote {
                    true
                } else {
                    write_text_to_pasteboard(&item.preview)
                }
            }
        };
        if wrote {
            s.watcher.suppress_change_count(current_change_count());
        } else {
            tx.copy(item.content.clone());
        }
    } else {
        match item.kind {
            ClipboardKind::Text | ClipboardKind::Link => {
                tx.copy(item.content.clone());
            }
            ClipboardKind::File => {
                tx.copy_rich(ClipboardContent::new(&item.content).with_files(item.file_paths()));
            }
            ClipboardKind::Image => {
                let mut wrote = false;
                if let Some(path) = abs_image_path
                    && let Ok(bytes) = std::fs::read(&path)
                {
                    let is_gif = path.extension().is_some_and(|e| e == "gif");
                    if is_gif && !cfg!(test) && !rune::is_headless() {
                        let _guard = ClipboardOpGuard::acquire();
                        wrote = write_gif_to_pasteboard(&path, &bytes, None);
                    } else if let Some(clip_img) = ClipboardImage::from_png(bytes) {
                        tx.copy_rich(ClipboardContent::default().with_image(clip_img));
                        wrote = true;
                    }
                }
                if !wrote {
                    tx.copy(item.preview.clone());
                }
            }
        }
    }
}

pub(crate) fn run_selected_snippet(s: &mut Launcher, tx: &mut Tx, paste: bool) -> bool {
    let Some(item) = s.selected_snippet() else {
        return false;
    };
    s.execute_snippet_by_id(&item.id, tx, paste)
}

fn move_clipboard_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.clipboard_filtered.len();
    if n == 0 {
        return;
    }
    s.clipboard_picked = ((s.clipboard_picked as isize + delta).rem_euclid(n as isize)) as usize;
    s.reveal_selection(tx);
}

fn move_snippet_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = s.snippet_filtered.len();
    if n == 0 {
        return;
    }
    s.snippet_picked = ((s.snippet_picked as isize + delta).rem_euclid(n as isize)) as usize;
    s.reveal_selection(tx);
}

/// Text and link entries can be sent to Quick AI (images and files can't).
fn clip_can_ask_ai(item: &ClipboardItem) -> bool {
    matches!(item.kind, ClipboardKind::Text | ClipboardKind::Link)
        && !item.content.trim().is_empty()
}

/// Hands the world clock the user's place nicknames (Settings → Advanced).
fn sync_place_nicknames(prefs: &UserPrefs) {
    launch_search::set_place_nicknames(
        prefs
            .place_nicknames
            .iter()
            .map(|n| (n.nickname.clone(), n.place.clone())),
    );
}

/// Opens Quick AI about the picked Clipboard History entry (`preset`: send that one now).
fn ask_ai_about_picked_clip(s: &mut Launcher, preset: Option<usize>, tx: &mut Tx) {
    let Some(item) = s.selected_clipboard_item().filter(clip_can_ask_ai) else {
        return;
    };
    s.action_panel.close();
    s.ask_ai_about_text(&item.content, preset, tx);
}

pub(crate) fn handle_clipboard_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_nav_down(ev, s.prefs.nav_style) {
        move_clipboard_selection(s, 1, tx);
        return true;
    }
    if is_nav_up(ev, s.prefs.nav_style) {
        move_clipboard_selection(s, -1, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        s.set_clipboard_filter(s.clipboard_filter.next());
        s.reveal_selection(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'v') {
        s.exit_clipboard_mode(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 's') {
        s.enter_snippets_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_selected_clipboard();
        s.reveal_selection(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'a') {
        ask_ai_about_picked_clip(s, None, tx);
        return true;
    }
    if is_cmd_char(ev, 'y') {
        s.preview_selected_clipboard(tx);
        return true;
    }
    if is_cmd_char(ev, 'l') {
        s.toggle_clip_zoom(tx);
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_selected_clipboard();
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift {
        let paste = clipboard_paste_on_enter(s, true);
        return copy_or_paste_clipboard_picked(s, tx, paste);
    }
    if let Some(slot) = digit_slot(ev) {
        if slot < s.clipboard_filtered.len() {
            s.clipboard_picked = slot;
            let paste = clipboard_paste_on_enter(s, ev.mods.shift);
            return copy_or_paste_clipboard_picked(s, tx, paste);
        }
        return true;
    }
    if ev.is_command(',') {
        s.show_settings();
        return true;
    }
    if ev.key == Key::Escape {
        if s.clip_zoom {
            s.clip_zoom = false;
            s.sync_window_size(tx);
            s.refocus_active_input(Some(tx));
        } else if s.clipboard_filter_open {
            s.clipboard_filter_open = false;
            s.refocus_active_input(Some(tx));
        } else if !s.clipboard_query.text.is_empty() {
            s.clipboard_query.clear();
            s.recompute_clipboard_filter();
            s.refocus_active_input(Some(tx));
        } else if s.clipboard_from_shortcut {
            reset_and_close(s, tx);
        } else {
            s.exit_clipboard_mode(Some(tx));
        }
        return true;
    }
    false
}

pub(crate) fn handle_snippet_browse_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_nav_down(ev, s.prefs.nav_style) {
        move_snippet_selection(s, 1, tx);
        return true;
    }
    if is_nav_up(ev, s.prefs.nav_style) {
        move_snippet_selection(s, -1, tx);
        return true;
    }
    if ev.key == Key::Tab && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
        s.set_snippet_filter(s.snippet_filter.next());
        s.reveal_selection(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 's') {
        s.exit_snippets_mode(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 'v') {
        s.enter_clipboard_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.open_new_snippet_editor(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'e') {
        s.open_selected_snippet_editor(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'p') {
        s.toggle_pin_selected_snippet();
        s.reveal_selection(tx);
        return true;
    }
    if (ev.key == Key::Backspace || ev.key == Key::Delete) && ev.mods.cmd {
        s.delete_selected_snippet();
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift {
        let paste = snippet_paste_on_enter(s, true);
        return run_selected_snippet(s, tx, paste);
    }
    if let Some(slot) = digit_slot(ev) {
        if slot < s.snippet_filtered.len() {
            s.snippet_picked = slot;
            let paste = snippet_paste_on_enter(s, ev.mods.shift);
            return run_selected_snippet(s, tx, paste);
        }
        return true;
    }
    if ev.is_command(',') {
        s.show_settings();
        return true;
    }
    if ev.key == Key::Escape {
        if s.snippet_filter_open {
            s.snippet_filter_open = false;
            s.refocus_active_input(Some(tx));
        } else if !s.snippet_query.text.is_empty() {
            s.snippet_query.clear();
            s.recompute_snippet_filter();
            s.refocus_active_input(Some(tx));
        } else {
            s.exit_snippets_mode(Some(tx));
        }
        return true;
    }
    false
}

fn move_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    s.pending_system_confirm = None;
    s.root_flash = None;
    let n = s.total_slots();
    if n == 0 {
        return;
    }
    s.picked = ((s.picked as isize + delta).rem_euclid(n as isize)) as usize;
    s.reveal_selection(tx);
}

fn is_ctrl_char(ev: &KeyEvent, ch: char, ctrl_byte: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        ev.mods.ctrl
            && !ev.mods.cmd
            && !ev.mods.alt
            && !ev.mods.shift
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()) || t == ctrl_byte)
    }
    #[cfg(not(target_os = "macos"))]
    {
        ev.mods.ctrl
            && !ev.mods.alt
            && !ev.mods.shift
            && !ev.mods.logo
            && (ev.is_command(ch)
                || matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()) || t == ctrl_byte))
    }
}

pub(crate) fn is_cmd_shift_char(ev: &KeyEvent, ch: char) -> bool {
    has_only_cmd_mods(ev.mods, true)
        && (ev.is_command(ch)
            || (ev.mods.cmd
                && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case(&ch.to_string()))))
}

pub(crate) fn render_keycap(label: &str, scale: f32, p: &Palette) -> El {
    #[cfg(target_os = "windows")]
    let label = match label {
        "⌘" => "Ctrl",
        "⌃" => "Ctrl",
        "⌥" => "Alt",
        "⌫" => "Del",
        other => other,
    };
    let cap_h = (20.0 * scale).round();
    el().min_w(cap_h)
        .h(cap_h)
        .px(6.0)
        .radius(5.0)
        .fill(p.badge_bg)
        .center()
        .child(
            text(label)
                .font(TextStyle::new(11.0 * scale, 500.0))
                .color(p.text_muted),
        )
}

#[allow(dead_code)]
pub(crate) fn render_back_button(
    key: &'static str,
    label: &'static str,
    scale: f32,
    p: &Palette,
    on_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    let btn_size = (28.0 * scale).round();
    el().key(key)
        .size(btn_size, btn_size)
        .radius(6.0)
        .fill(p.surface)
        .border(1.0, p.border)
        .hover(p.hover)
        .role("button")
        .label(label)
        .center()
        .on_press_tx(on_press)
        .child(icons::render_glyph(
            icons::Glyph::ChevronLeft,
            (15.0 * scale).round(),
            p.text_muted,
        ))
}

pub(crate) fn render_section_header(title: &str, scale: f32, p: &Palette) -> El {
    row().h((28.0 * scale).round()).px(12.0).center_y().child(
        text(title)
            .font(TextStyle::new(12.0 * scale, 500.0))
            .color(p.text_muted),
    )
}

pub(crate) fn render_action_bar(
    context: impl Into<String>,
    primary_label: &str,
    primary_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
    scale: f32,
    p: &Palette,
) -> El {
    render_action_bar_with_icon(None, context, primary_label, primary_press, scale, p)
}

pub(crate) fn render_action_bar_with_icon(
    leading: Option<El>,
    context: impl Into<String>,
    primary_label: &str,
    primary_press: impl Fn(&mut Launcher, &mut Tx) + 'static,
    scale: f32,
    p: &Palette,
) -> El {
    let primary_label_owned = primary_label.to_owned();
    let footer_h = (40.0 * scale).round();
    let mut left = row().min_w(0.0).grow(1.0).shrink().gap(8.0).center_y();
    if let Some(icon) = leading {
        left = left.child(icon);
    }
    left = left.child(
        text(context.into())
            .font(TextStyle::new(12.0 * scale, 400.0))
            .color(p.text_muted)
            .truncate(),
    );
    col()
        .w_full()
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(
            row()
                .key("footer")
                .h(footer_h)
                .w_full()
                .px(14.0)
                .gap(10.0)
                .center_y()
                .fill(p.panel_bar)
                .child(left)
                .child(
                    row()
                        .key("action-bar-primary")
                        .role("button")
                        .label(primary_label_owned.clone())
                        .px(6.0)
                        .py(3.0)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .hover(p.hover)
                        .on_press_tx(primary_press)
                        .child(
                            text(primary_label_owned)
                                .font(TextStyle::new(12.0 * scale, 500.0))
                                .color(p.text),
                        )
                        .child(render_keycap("↵", scale, p)),
                )
                .child(el().w(1.0).h((14.0 * scale).round()).fill(p.separator))
                .child(
                    row()
                        .key("action-bar-actions")
                        .role("button")
                        .label("Actions")
                        .px(6.0)
                        .py(3.0)
                        .gap(6.0)
                        .center_y()
                        .radius(6.0)
                        .hover(p.hover)
                        .on_press_tx(|s: &mut Launcher, tx| s.toggle_action_panel(tx))
                        .child(
                            text("Actions")
                                .font(TextStyle::new(12.0 * scale, 500.0))
                                .color(p.text_muted),
                        )
                        .child(
                            row()
                                .gap(3.0)
                                .center_y()
                                .child(render_keycap("⌘", scale, p))
                                .child(render_keycap("K", scale, p)),
                        ),
                ),
        )
}

#[derive(Clone, Debug)]
enum PanelActionId {
    RootCopyAnswer {
        alt: bool,
    },
    RootExecutePicked {
        alt: bool,
    },
    RootRevealInFinder(PathBuf),
    RootCopyPath(PathBuf),
    RootTogglePin,
    CycleTheme,
    OpenClipboardHistory,
    OpenSnippets,
    OpenSettings,
    ClipCopy,
    ClipPaste,
    ClipTogglePin,
    /// Quick AI about the picked entry: `None` waits for a question, `Some(i)` sends preset `i`.
    ClipAskAi(Option<usize>),
    ClipPreview,
    ClipQuickLook,
    ClipOpenUrl(String),
    ClipRevealInFinder(PathBuf),
    ClipDelete,
    ClipClearUnpinned,
    SnipCopy,
    SnipPaste,
    SnipEdit,
    SnipTogglePin,
    SnipNew,
    SnipDelete,
    NoteOpen,
    NoteNew,
    NoteTogglePin,
    NoteCopy,
    NoteDelete,
    QlOpen(String),
    QlOpenWith(String),
    QlCopyUrl(String),
    QlEdit(String),
    QlDuplicate(String),
    QlDelete(String),
    QlNew,
    WebOpen(String),
    WebCopyUrl(String),
    CaffStart(Option<u32>),
    CaffUntil(i64),
    CaffToggleDisplay,
    CaffStop,
    ProcQuit,
    ProcForceQuit,
    ProcCycleSort,
    ProcReload,
    PortOpen,
    PortCopy,
    PortShowInMonitor,
    PortStop,
    PortForceStop,
    PortReload,
    DisplayMethod(displays::Method),
    DisplayToggleSettings,
    DisplayReset,
    DisplayReload,
    DictCopyDefinition,
    DictCopyEntry,
    DictCopyWord,
    DictOpenApp,
    ScheduleOpen,
    ScheduleJoin,
    ScheduleCopy,
    ScheduleReload,
    SchedulePrivacy,
    SleepToggle,
    SleepSkip,
    SleepSnooze,
    SleepRunNow,
    SleepNew,
    SleepTimer,
    SleepEdit,
    EmojiPaste,
    EmojiCopy,
    EmojiCopyName,
    EmojiCopyShortcode,
    EmojiCopyUnicode,
    EmojiTogglePin,
    EmojiTogglePrimary,
    EmojiCycleSkinTone,
    EmojiSetSkinTone(launch_search::emoji::SkinTonePref),
    EmojiResetFrequent,
    RootUseAnswer,
    OpenCalcHistory,
    CalcCopy,
    CalcPaste,
    CalcEdit,
    CalcContinue,
    CalcCopyQuestion,
    CalcDelete,
    CalcClear,
    AiCopyAnswer,
    AiCopyConversation,
    AiRetry,
    AiStop,
    AiTogglePin,
    AiBrowseHistory,
    AiNewChat,
    AiOpenConversation,
    AiDeleteConversation,
    AiOpenSettings,
    #[cfg(target_os = "linux")]
    Hypr(usize),
    #[cfg(target_os = "macos")]
    Spaces(spaces_view::SpacesAction),
}

#[derive(Clone, Debug)]
struct PanelActionItem {
    id: PanelActionId,
    group: u8,
    label: String,
    keycaps: &'static [&'static str],
    destructive: bool,
}

fn root_primary_action_label(s: &Launcher) -> &'static str {
    if s.answer.is_some() && s.picked == 0 {
        if let Some(preview) = s.answer.as_ref().and_then(|c| c.definition.as_ref()) {
            return if preview.definition.is_some() {
                "Show Entry"
            } else if !preview.suggestions.is_empty() {
                "Look Up Suggestion"
            } else {
                dictionary_view::MISSING_ENTRY_ACTION
            };
        }
        if s.answer
            .as_ref()
            .is_some_and(|c| c.kind == AnswerKind::CurrencyOff)
        {
            return "Open Settings";
        }
        return "Copy Answer";
    }
    match s.picked_app_item().and_then(|item| item.actions.first()) {
        Some(Action::OpenPath(_)) => "Open Application",
        Some(Action::SetTheme(_)) => "Apply Theme",
        Some(Action::CycleTheme) => "Cycle Theme",
        Some(Action::RescanApps) => "Rescan Applications",
        Some(Action::OpenClipboardHistory) => "Open Clipboard",
        Some(Action::OpenSnippets) => "Open Snippets",
        Some(Action::CreateSnippet) => "New Snippet",
        Some(Action::RunSnippet(_)) => "Copy Snippet",
        Some(Action::OpenSettings) => "Open Settings",
        Some(Action::QuitLaunch) => "Quit Launch",
        Some(Action::UpdateLaunch) => "Update Launch",
        Some(Action::ImportFromRaycast) => "Import",
        Some(Action::OpenNotes) => "Open Notes",
        Some(Action::CreateNote) => "New Note",
        Some(Action::SearchNotes) => "Search Notes",
        Some(Action::CopyText(_)) => "Copy",
        Some(Action::OpenQuicklink(_)) => "Open Quicklink",
        Some(Action::CreateQuicklink) => "Create Quicklink",
        Some(Action::SearchQuicklinks) => "Search Quicklinks",
        Some(Action::OpenUrl(_)) => "Open in Browser",
        Some(Action::OpenSystemSetting(_)) => "Open System Settings",
        Some(Action::CompleteQuery(_)) => "Use Bang",
        Some(Action::ToggleCaffeinate) => "Toggle Caffeinate",
        Some(Action::CaffeinateMenu) => "Choose Duration",
        Some(Action::CaffeinateFor(_)) | Some(Action::CaffeinateUntil(_)) => "Keep Awake",
        Some(Action::Decaffeinate) => "Decaffeinate",
        Some(Action::KillProcess) => "Choose App",
        Some(Action::SystemMonitor) => "Open Monitor",
        Some(Action::OpenPorts) => "Show Ports",
        Some(Action::Displays) => "Show Displays",
        Some(Action::Spaces) => "Open Spaces",
        Some(Action::Define) => "Define Word",
        Some(Action::MySchedule) => "My Schedule",
        Some(Action::SleepSchedule) => "Open Schedule",
        Some(Action::SleepTimerIn(_) | Action::SleepTimerAt(_)) => "Start Timer",
        Some(Action::CancelSleepTimer) => "Cancel Timer",
        Some(Action::SearchEmoji) => "Search Emoji",
        Some(Action::CalculatorHistory) => "Show History",
        Some(Action::QuickAi) => "Open Quick AI",
        Some(Action::SearchAiChats) => "Browse Chats",
        Some(Action::SetUpPermissions) => "Allow All",
        Some(Action::SystemCommand(cmd)) => {
            if cfg!(any(target_os = "linux", target_os = "windows"))
                && s.pending_system_confirm == Some(*cmd)
            {
                "Confirm"
            } else {
                cmd.primary_label()
            }
        }
        Some(Action::Hypr(cmd)) => cmd.primary_label(),
        _ => "Open",
    }
}

fn build_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    match s.mode {
        LauncherMode::Root => {
            if let Some(card) = s.answer.as_ref()
                && s.picked == 0
            {
                if card.kind == AnswerKind::Definition {
                    let open_label = if card
                        .definition
                        .as_ref()
                        .is_some_and(|d| d.definition.is_some())
                    {
                        "Show Full Entry"
                    } else {
                        dictionary_view::MISSING_ENTRY_ACTION
                    };
                    actions.push(PanelActionItem {
                        id: PanelActionId::RootExecutePicked { alt: false },
                        group: 0,
                        label: open_label.to_owned(),
                        keycaps: &["↵"],
                        destructive: false,
                    });
                    actions.push(PanelActionItem {
                        id: PanelActionId::RootCopyAnswer { alt: false },
                        group: 0,
                        label: "Copy Definition".to_owned(),
                        keycaps: &["⌘", "C"],
                        destructive: false,
                    });
                    if card.alt_copy_value.is_some() {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootCopyAnswer { alt: true },
                            group: 0,
                            label: "Copy Full Entry".to_owned(),
                            keycaps: &["⇧", "↵"],
                            destructive: false,
                        });
                    }
                } else {
                    actions.push(PanelActionItem {
                        id: PanelActionId::RootCopyAnswer { alt: false },
                        group: 0,
                        label: "Copy Answer".to_owned(),
                        keycaps: &["↵"],
                        destructive: false,
                    });
                    if card.alt_copy_value.is_some() {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootCopyAnswer { alt: true },
                            group: 0,
                            label: "Copy ISO / Alt".to_owned(),
                            keycaps: &["⇧", "↵"],
                            destructive: false,
                        });
                    }
                    if calc_history_view::is_calculator_card(card) {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootUseAnswer,
                            group: 0,
                            label: "Calculate with Answer".to_owned(),
                            keycaps: &["Tab"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenCalcHistory,
                            group: 1,
                            label: "Calculator History".to_owned(),
                            keycaps: &["⌘", "Y"],
                            destructive: false,
                        });
                    }
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::CycleTheme,
                    group: 1,
                    label: "Cycle Theme".to_owned(),
                    keycaps: &["⌘", "⇧", "T"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 1,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                return (card.primary.clone(), actions);
            }

            if let Some(id) = s.selected_quicklink_id() {
                return quicklinks_view::quicklink_panel_actions(s, &id);
            }
            if let Some(item) = s.picked_app_item()
                && item.kind == ItemKind::WebSearch
            {
                return quicklinks_view::web_panel_actions(item);
            }
            if let Some(item) = s.picked_app_item() {
                match item.actions.first() {
                    Some(Action::OpenPath(path)) => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: "Open Application".to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        // A Windows Store app has no file to show or copy.
                        if !is_apps_folder_app(path) {
                            actions.push(PanelActionItem {
                                id: PanelActionId::RootRevealInFinder(path.clone()),
                                group: 0,
                                label: if cfg!(target_os = "macos") {
                                    "Reveal in Finder"
                                } else if cfg!(target_os = "windows") {
                                    "Open File Location"
                                } else {
                                    "Show in Files"
                                }
                                .to_owned(),
                                keycaps: &["⌘", "↵"],
                                destructive: false,
                            });
                            actions.push(PanelActionItem {
                                id: PanelActionId::RootCopyPath(path.clone()),
                                group: 0,
                                label: "Copy Path".to_owned(),
                                keycaps: &["⌘", "⇧", "C"],
                                destructive: false,
                            });
                        }
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenClipboardHistory,
                            group: 1,
                            label: "Clipboard History".to_owned(),
                            keycaps: &["⌘", "⇧", "V"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSnippets,
                            group: 1,
                            label: "Snippets".to_owned(),
                            keycaps: &["⌘", "⇧", "S"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                    Some(Action::RunSnippet(_)) => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: "Copy Snippet".to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: true },
                            group: 0,
                            label: "Paste Snippet".to_owned(),
                            keycaps: &["⇧", "↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSnippets,
                            group: 1,
                            label: "Edit Snippets".to_owned(),
                            keycaps: &["⌘", "⇧", "S"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                    Some(
                        Action::ToggleCaffeinate
                        | Action::CaffeinateMenu
                        | Action::CaffeinateFor(_)
                        | Action::CaffeinateUntil(_)
                        | Action::Decaffeinate,
                    ) => {
                        let now_secs = s.current_now_secs();
                        let is_active = s.caffeine.state_at(now_secs).is_active_at(now_secs);
                        let is_stop = matches!(item.actions.first(), Some(Action::Decaffeinate));
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: root_primary_action_label(s).to_owned(),
                            keycaps: &["↵"],
                            destructive: is_stop,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::CaffToggleDisplay,
                            group: 1,
                            label: if s.prefs.caffeinate_keep_display_awake {
                                "Allow Display to Sleep".to_owned()
                            } else {
                                "Keep Display Awake".to_owned()
                            },
                            keycaps: &["⌘", "D"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                        if is_active && !is_stop {
                            actions.push(PanelActionItem {
                                id: PanelActionId::CaffStop,
                                group: 2,
                                label: "Decaffeinate".to_owned(),
                                keycaps: &[],
                                destructive: true,
                            });
                        }
                    }
                    Some(Action::SystemCommand(cmd)) => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: cmd.primary_label().to_owned(),
                            keycaps: &["↵"],
                            destructive: matches!(
                                cmd,
                                SystemCommand::EmptyTrash | SystemCommand::QuitAllApps
                            ),
                        });
                        if let Some(imm_label) = cmd.immediate_label() {
                            actions.push(PanelActionItem {
                                id: PanelActionId::RootExecutePicked { alt: true },
                                group: 0,
                                label: imm_label.to_owned(),
                                keycaps: &["⇧", "↵"],
                                destructive: true,
                            });
                        }
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                    _ => {
                        actions.push(PanelActionItem {
                            id: PanelActionId::RootExecutePicked { alt: false },
                            group: 0,
                            label: root_primary_action_label(s).to_owned(),
                            keycaps: &["↵"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::CycleTheme,
                            group: 1,
                            label: "Cycle Theme".to_owned(),
                            keycaps: &["⌘", "⇧", "T"],
                            destructive: false,
                        });
                        actions.push(PanelActionItem {
                            id: PanelActionId::OpenSettings,
                            group: 1,
                            label: "Open Settings".to_owned(),
                            keycaps: &["⌘", ","],
                            destructive: false,
                        });
                    }
                }
                if let Some(id) = s.picked_pin_target() {
                    let pinned = s.recents.pinned.iter().any(|pin| pin == id);
                    let pos = actions.partition_point(|action| action.group == 0);
                    actions.insert(
                        pos,
                        PanelActionItem {
                            id: PanelActionId::RootTogglePin,
                            group: 1,
                            label: if pinned { "Unpin" } else { "Pin" }.to_owned(),
                            keycaps: if !cfg!(target_os = "macos")
                                && s.prefs.nav_style == NavStyle::Vim
                            {
                                &[]
                            } else {
                                &["⌘", "P"]
                            },
                            destructive: false,
                        },
                    );
                }
                (item.title.clone(), actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::CycleTheme,
                    group: 0,
                    label: "Cycle Theme".to_owned(),
                    keycaps: &["⌘", "⇧", "T"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 0,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Actions".to_owned(), actions)
            }
        }
        LauncherMode::Clipboard => {
            if let Some(item) = s.selected_clipboard_item() {
                let title = item
                    .preview
                    .lines()
                    .next()
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .unwrap_or("Clipboard Entry")
                    .to_owned();
                if s.prefs.clipboard_primary == ClipboardPrimaryAction::Paste {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipPaste,
                        group: 0,
                        label: "Paste to Active App".to_owned(),
                        keycaps: &["↵"],
                        destructive: false,
                    });
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipCopy,
                        group: 0,
                        label: "Copy to Clipboard".to_owned(),
                        keycaps: &["⇧", "↵"],
                        destructive: false,
                    });
                } else {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipCopy,
                        group: 0,
                        label: "Copy to Clipboard".to_owned(),
                        keycaps: &["↵"],
                        destructive: false,
                    });
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipPaste,
                        group: 0,
                        label: "Paste to Active App".to_owned(),
                        keycaps: &["⇧", "↵"],
                        destructive: false,
                    });
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipTogglePin,
                    group: 1,
                    label: if item.pinned {
                        "Unpin".to_owned()
                    } else {
                        "Pin".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipQuickLook,
                    group: 1,
                    label: "Quick Look".to_owned(),
                    keycaps: &["⌘", "L"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipPreview,
                    group: 1,
                    label: clipboard_preview_action_label(&item).to_owned(),
                    keycaps: &["⌘", "Y"],
                    destructive: false,
                });
                if clip_can_ask_ai(&item) {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipAskAi(None),
                        group: 1,
                        label: "Ask AI…".to_owned(),
                        keycaps: &["⌘", "⇧", "A"],
                        destructive: false,
                    });
                    for (i, preset) in s.prefs.ai.presets.iter().enumerate() {
                        actions.push(PanelActionItem {
                            id: PanelActionId::ClipAskAi(Some(i)),
                            group: 1,
                            label: format!("AI: {}", preset.name),
                            keycaps: &[],
                            destructive: false,
                        });
                    }
                }
                if item.kind == ClipboardKind::Link {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipOpenUrl(item.content.clone()),
                        group: 1,
                        label: "Open URL".to_owned(),
                        keycaps: &[],
                        destructive: false,
                    });
                } else if item.kind == ClipboardKind::File
                    && let Some(first_path) = item.file_paths().into_iter().next()
                {
                    actions.push(PanelActionItem {
                        id: PanelActionId::ClipRevealInFinder(first_path),
                        group: 1,
                        label: if cfg!(target_os = "macos") {
                            "Reveal in Finder"
                        } else if cfg!(target_os = "windows") {
                            "Open File Location"
                        } else {
                            "Show in Files"
                        }
                        .to_owned(),
                        keycaps: &[],
                        destructive: false,
                    });
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipDelete,
                    group: 2,
                    label: "Delete Entry".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::ClipClearUnpinned,
                    group: 2,
                    label: "Clear Unpinned".to_owned(),
                    keycaps: &[],
                    destructive: true,
                });
                (title, actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 0,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Clipboard History".to_owned(), actions)
            }
        }
        LauncherMode::Snippets => {
            if let Some(item) = s.selected_snippet() {
                let paste_first = snippet_paste_on_enter(s, false);
                let (copy_keys, paste_keys): (&[&str], &[&str]) = if paste_first {
                    (&["⇧", "↵"], &["↵"])
                } else {
                    (&["↵"], &["⇧", "↵"])
                };
                let copy = PanelActionItem {
                    id: PanelActionId::SnipCopy,
                    group: 0,
                    label: "Copy Snippet".to_owned(),
                    keycaps: copy_keys,
                    destructive: false,
                };
                let paste = PanelActionItem {
                    id: PanelActionId::SnipPaste,
                    group: 0,
                    label: "Paste to Active App".to_owned(),
                    keycaps: paste_keys,
                    destructive: false,
                };
                if paste_first {
                    actions.extend([paste, copy]);
                } else {
                    actions.extend([copy, paste]);
                }
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipEdit,
                    group: 1,
                    label: "Edit Snippet".to_owned(),
                    keycaps: &["⌘", "E"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipTogglePin,
                    group: 1,
                    label: if item.pinned {
                        "Unpin".to_owned()
                    } else {
                        "Pin".to_owned()
                    },
                    keycaps: &["⌘", "P"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipNew,
                    group: 1,
                    label: "New Snippet".to_owned(),
                    keycaps: &["⌘", "N"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipDelete,
                    group: 2,
                    label: "Delete Snippet".to_owned(),
                    keycaps: &["⌘", "⌫"],
                    destructive: true,
                });
                (item.title, actions)
            } else {
                actions.push(PanelActionItem {
                    id: PanelActionId::SnipNew,
                    group: 0,
                    label: "New Snippet".to_owned(),
                    keycaps: &["⌘", "N"],
                    destructive: false,
                });
                actions.push(PanelActionItem {
                    id: PanelActionId::OpenSettings,
                    group: 1,
                    label: "Open Settings".to_owned(),
                    keycaps: &["⌘", ","],
                    destructive: false,
                });
                ("Snippets".to_owned(), actions)
            }
        }
        LauncherMode::Notes => notes_view::build_notes_panel_actions(s),
        LauncherMode::Quicklinks => match s.selected_quicklink_id() {
            Some(id) => quicklinks_view::quicklink_panel_actions(s, &id),
            None => {
                actions.push(PanelActionItem {
                    id: PanelActionId::QlNew,
                    group: 0,
                    label: "Create Quicklink".to_owned(),
                    keycaps: &["⌘", "N"],
                    destructive: false,
                });
                ("Quicklinks".to_owned(), actions)
            }
        },
        LauncherMode::Caffeinate => caffeinate_view::caffeinate_panel_actions(s),
        LauncherMode::Processes => process_view::process_panel_actions(s),
        LauncherMode::Ports => ports_view::ports_panel_actions(s),
        LauncherMode::Displays => displays_view::displays_panel_actions(s),
        LauncherMode::Dictionary => dictionary_view::dictionary_panel_actions(s),
        LauncherMode::Schedule => schedule_view::schedule_panel_actions(s),
        LauncherMode::Sleep => sleep_view::sleep_panel_actions(s),
        LauncherMode::Emoji => emoji_view::emoji_panel_actions(s),
        LauncherMode::CalcHistory => calc_history_view::calc_history_panel_actions(s),
        LauncherMode::QuickAi => ai_view::ai_panel_actions(s),
        #[cfg(target_os = "linux")]
        LauncherMode::Hypr => hypr_view::hypr_panel_actions(s),
        #[cfg(target_os = "macos")]
        LauncherMode::Spaces => spaces_view::spaces_panel_actions(s),
    }
}

fn filtered_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let (title, all) = build_panel_actions(s);
    let q = s.action_panel.query.text.trim().to_ascii_lowercase();
    if q.is_empty() {
        return (title, all);
    }
    let filtered = all
        .into_iter()
        .filter(|a| a.label.to_ascii_lowercase().contains(&q))
        .collect();
    (title, filtered)
}

fn move_action_panel_selection(s: &mut Launcher, delta: isize, tx: &mut Tx) {
    let n = filtered_panel_actions(s).1.len();
    if n == 0 {
        s.action_panel.picked = 0;
        return;
    }
    s.action_panel.picked =
        ((s.action_panel.picked as isize + delta).rem_euclid(n as isize)) as usize;
    s.reveal_selection(tx);
}

fn execute_panel_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    s.close_action_panel(Some(tx));
    match action {
        PanelActionId::RootCopyAnswer { alt } => {
            copy_answer(s, tx, alt);
        }
        PanelActionId::RootExecutePicked { alt } => {
            execute_picked(s, tx, alt);
        }
        PanelActionId::RootTogglePin => s.toggle_root_pin(tx),
        PanelActionId::RootRevealInFinder(path) => {
            let _ = tx.reveal_path(&path);
            reset_and_close_launching(s, tx);
        }
        PanelActionId::RootCopyPath(path) => {
            tx.copy(path.display().to_string());
            reset_and_close(s, tx);
        }
        PanelActionId::CycleTheme => {
            s.cycle_theme(tx);
        }
        PanelActionId::OpenClipboardHistory => {
            s.enter_clipboard_mode(Some(tx));
        }
        PanelActionId::OpenSnippets => {
            s.enter_snippets_mode(Some(tx));
        }
        PanelActionId::OpenSettings => {
            s.show_settings();
        }
        PanelActionId::ClipCopy => {
            copy_or_paste_clipboard_picked(s, tx, false);
        }
        PanelActionId::ClipPaste => {
            copy_or_paste_clipboard_picked(s, tx, true);
        }
        PanelActionId::ClipTogglePin => {
            s.toggle_pin_selected_clipboard();
        }
        PanelActionId::ClipAskAi(preset) => {
            ask_ai_about_picked_clip(s, preset, tx);
        }
        PanelActionId::ClipPreview => {
            s.preview_selected_clipboard(tx);
        }
        PanelActionId::ClipQuickLook => {
            s.action_panel.close();
            s.toggle_clip_zoom(tx);
        }
        PanelActionId::ClipOpenUrl(url) => {
            open_web_link(tx, &url);
            reset_and_close_launching(s, tx);
        }
        PanelActionId::ClipRevealInFinder(path) => {
            let _ = tx.reveal_path(&path);
            reset_and_close_launching(s, tx);
        }
        PanelActionId::ClipDelete => {
            s.delete_selected_clipboard();
        }
        PanelActionId::ClipClearUnpinned => {
            s.clear_unpinned_clipboard();
        }
        PanelActionId::SnipCopy => {
            run_selected_snippet(s, tx, false);
        }
        PanelActionId::SnipPaste => {
            run_selected_snippet(s, tx, true);
        }
        PanelActionId::SnipEdit => {
            s.open_selected_snippet_editor(Some(tx));
        }
        PanelActionId::SnipTogglePin => {
            s.toggle_pin_selected_snippet();
        }
        PanelActionId::SnipNew => {
            s.open_new_snippet_editor(Some(tx));
        }
        PanelActionId::SnipDelete => {
            s.delete_selected_snippet();
        }
        PanelActionId::NoteOpen => s.open_picked_note(tx),
        PanelActionId::NoteNew => s.new_note_from_launcher(tx),
        PanelActionId::NoteTogglePin => s.toggle_pin_picked_note(),
        PanelActionId::NoteCopy => s.copy_picked_note(tx),
        PanelActionId::NoteDelete => s.delete_picked_note(),
        other @ (PanelActionId::QlOpen(_)
        | PanelActionId::QlOpenWith(_)
        | PanelActionId::QlCopyUrl(_)
        | PanelActionId::QlEdit(_)
        | PanelActionId::QlDuplicate(_)
        | PanelActionId::QlDelete(_)
        | PanelActionId::QlNew
        | PanelActionId::WebOpen(_)
        | PanelActionId::WebCopyUrl(_)) => {
            quicklinks_view::execute_quicklink_action(s, other, tx);
        }
        other @ (PanelActionId::CaffStart(_)
        | PanelActionId::CaffUntil(_)
        | PanelActionId::CaffToggleDisplay
        | PanelActionId::CaffStop) => {
            caffeinate_view::execute_caffeinate_action(s, other, tx);
        }
        other @ (PanelActionId::ProcQuit
        | PanelActionId::ProcForceQuit
        | PanelActionId::ProcCycleSort
        | PanelActionId::ProcReload) => {
            process_view::execute_process_action(s, other, tx);
        }
        other @ (PanelActionId::PortOpen
        | PanelActionId::PortCopy
        | PanelActionId::PortShowInMonitor
        | PanelActionId::PortStop
        | PanelActionId::PortForceStop
        | PanelActionId::PortReload) => {
            ports_view::execute_ports_action(s, other, tx);
        }
        other @ (PanelActionId::DisplayMethod(_)
        | PanelActionId::DisplayToggleSettings
        | PanelActionId::DisplayReset
        | PanelActionId::DisplayReload) => {
            displays_view::execute_displays_action(s, other, tx);
        }
        other @ (PanelActionId::DictCopyDefinition
        | PanelActionId::DictCopyEntry
        | PanelActionId::DictCopyWord
        | PanelActionId::DictOpenApp) => {
            dictionary_view::execute_dictionary_action(s, other, tx);
        }
        other @ (PanelActionId::ScheduleOpen
        | PanelActionId::ScheduleJoin
        | PanelActionId::ScheduleCopy
        | PanelActionId::ScheduleReload
        | PanelActionId::SchedulePrivacy) => {
            schedule_view::execute_schedule_action(s, other, tx);
        }
        other @ (PanelActionId::SleepToggle
        | PanelActionId::SleepSkip
        | PanelActionId::SleepSnooze
        | PanelActionId::SleepRunNow
        | PanelActionId::SleepNew
        | PanelActionId::SleepTimer
        | PanelActionId::SleepEdit) => {
            sleep_view::execute_sleep_action(s, other, tx);
        }
        other @ (PanelActionId::EmojiPaste
        | PanelActionId::EmojiCopy
        | PanelActionId::EmojiCopyName
        | PanelActionId::EmojiCopyShortcode
        | PanelActionId::EmojiCopyUnicode
        | PanelActionId::EmojiTogglePin
        | PanelActionId::EmojiTogglePrimary
        | PanelActionId::EmojiCycleSkinTone
        | PanelActionId::EmojiSetSkinTone(_)
        | PanelActionId::EmojiResetFrequent) => {
            emoji_view::execute_emoji_action(s, other, tx);
        }
        PanelActionId::RootUseAnswer => {
            use_answer_as_query(s, tx);
        }
        PanelActionId::OpenCalcHistory => s.enter_calc_history_mode(Some(tx)),
        other @ (PanelActionId::CalcCopy
        | PanelActionId::CalcPaste
        | PanelActionId::CalcEdit
        | PanelActionId::CalcContinue
        | PanelActionId::CalcCopyQuestion
        | PanelActionId::CalcDelete
        | PanelActionId::CalcClear) => {
            calc_history_view::execute_calc_history_action(s, other, tx);
        }
        other @ (PanelActionId::AiCopyAnswer
        | PanelActionId::AiCopyConversation
        | PanelActionId::AiRetry
        | PanelActionId::AiStop
        | PanelActionId::AiTogglePin
        | PanelActionId::AiBrowseHistory
        | PanelActionId::AiNewChat
        | PanelActionId::AiOpenConversation
        | PanelActionId::AiDeleteConversation
        | PanelActionId::AiOpenSettings) => {
            ai_view::execute_ai_action(s, other, tx);
        }
        #[cfg(target_os = "linux")]
        PanelActionId::Hypr(i) => {
            hypr_view::execute_hypr_action(s, i, tx);
        }
        #[cfg(target_os = "macos")]
        PanelActionId::Spaces(action) => {
            spaces_view::execute_spaces_action(s, action, tx);
        }
    }
}

fn execute_picked_panel_action(s: &mut Launcher, tx: &mut Tx) {
    let (_, actions) = filtered_panel_actions(s);
    if actions.is_empty() {
        return;
    }
    let idx = s.action_panel.picked.min(actions.len() - 1);
    let action_id = actions[idx].id.clone();
    execute_panel_action(s, action_id, tx);
}

fn render_action_panel_overlay(s: &Launcher, p: &Palette) -> Option<El> {
    if !s.action_panel.open {
        return None;
    }
    let scale = s.prefs.text_scale.factor();
    let (target_title, actions) = filtered_panel_actions(s);
    let picked = if actions.is_empty() {
        0
    } else {
        s.action_panel.picked.min(actions.len() - 1)
    };

    let header = row().w_full().px(12.0).py(10.0).center_y().child(
        text(target_title)
            .font(TextStyle::new(12.0 * scale, 600.0))
            .color(p.text_muted)
            .truncate(),
    );

    let mut list_content = col().w_full().padding(6.0).gap(2.0);
    if actions.is_empty() {
        list_content = list_content.child(
            el().h((40.0 * scale).round()).w_full().center().child(
                text("No matching actions")
                    .font(TextStyle::new(12.5 * scale, 400.0))
                    .color(p.text_faint),
            ),
        );
    } else {
        let mut prev_group: Option<u8> = None;
        for (idx, item) in actions.into_iter().enumerate() {
            if let Some(pg) = prev_group
                && pg != item.group
            {
                list_content = list_content.child(
                    col()
                        .w_full()
                        .py(4.0)
                        .child(el().h(1.0).w_full().fill(p.separator)),
                );
            }
            prev_group = Some(item.group);

            let selected = idx == picked;
            let action_id = item.id.clone();
            let mut action_row = row()
                .key(format!("action-panel-row-{idx}"))
                .role("option")
                .label(item.label.clone())
                .h((32.0 * scale).round())
                .w_full()
                .px(10.0)
                .gap(8.0)
                .radius(6.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.hover)
                .on_press_tx(move |s: &mut Launcher, tx| {
                    execute_panel_action(s, action_id.clone(), tx);
                })
                .child(
                    text(item.label)
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(if item.destructive { p.danger } else { p.text })
                        .truncate(),
                )
                .child(spacer());

            if !item.keycaps.is_empty() {
                let mut caps = row().gap(3.0).center_y();
                for cap in item.keycaps {
                    caps = caps.child(render_keycap(cap, scale, p));
                }
                action_row = action_row.child(caps);
            }
            list_content = list_content.child(action_row);
        }
    }

    let list_scroll = col()
        .key("action-panel-scroll")
        .w_full()
        .shrink()
        .max_h(232.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list_content);

    let search_input = text_input(&s.action_panel.query, TextStyle::new(13.0 * scale, 400.0))
        .key("action-panel-query")
        .label("Search for actions")
        .single_line()
        .grow(1.0)
        .color(p.text)
        .placeholder("Search for actions…", p.text_faint)
        .on_edit(|s: &mut Launcher| &mut s.action_panel.query)
        .on_input_change(|s: &mut Launcher, tx| {
            s.action_panel.picked = 0;
            s.reveal_selection(tx);
        })
        .on_input_key(|s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx| {
            if is_nav_down(ev, s.prefs.nav_style) {
                move_action_panel_selection(s, 1, tx);
                return true;
            }
            if is_nav_up(ev, s.prefs.nav_style) {
                move_action_panel_selection(s, -1, tx);
                return true;
            }
            if ev.key == Key::Escape || is_cmd_char(ev, 'k') {
                s.close_action_panel(Some(tx));
                return true;
            }
            false
        })
        .on_submit(|s: &mut Launcher, tx| {
            execute_picked_panel_action(s, tx);
        });

    let search_row = row()
        .h((36.0 * scale).round())
        .w_full()
        .px(12.0)
        .center_y()
        .child(search_input);

    let bottom_pin = (40.0 * scale).round() + 6.0;
    let mut overlay = col()
        .key("action-panel")
        .role("dialog")
        .label("Actions")
        .w(300.0)
        .max_h(320.0);
    if let Some([ax, ay]) = s.action_panel.anchor {
        let (_, all_actions) = build_panel_actions(s);
        let row_h = (32.0 * scale).round();
        let dividers = all_actions
            .windows(2)
            .filter(|w| w[0].group != w[1].group)
            .count();
        let content_h = if all_actions.is_empty() {
            12.0 + (40.0 * scale).round()
        } else {
            let items = all_actions.len();
            let slots = items + dividers;
            12.0 + items as f32 * row_h
                + dividers as f32 * 9.0
                + slots.saturating_sub(1) as f32 * 2.0
        };
        let scroll_h = content_h.min(232.0);
        let header_h = 20.0 + (16.0 * scale).round();
        let search_h = (36.0 * scale).round();
        let est_h = (header_h + 2.0 + scroll_h + search_h).min(320.0);
        let (panel_w, panel_h) = s.target_launcher_size();
        let max_x = (panel_w - 300.0 - 8.0).max(8.0);
        let max_y = (panel_h.max(LAUNCHER_HEIGHT) - 8.0 - est_h).max(8.0);
        overlay = overlay.pin(
            Some(ax.clamp(8.0, max_x)),
            Some(ay.clamp(8.0, max_y)),
            None,
            None,
        );
    } else {
        overlay = overlay.pin(None, None, Some(10.0), Some(bottom_pin));
    }

    Some(
        overlay
            .paint_order(100)
            .radius(10.0)
            .fill(p.surface)
            .border(1.0, p.border)
            .shadow(
                8.0,
                24.0,
                Color::BLACK.alpha(if p.dark { 0.45 } else { 0.16 }),
            )
            .modal_tx(true, |s: &mut Launcher, tx| s.close_action_panel(Some(tx)))
            .child(header)
            .child(el().h(1.0).w_full().fill(p.separator))
            .child(list_scroll)
            .child(el().h(1.0).w_full().fill(p.separator))
            .child(search_row),
    )
}

fn row_subtitle(item: &SearchItem, is_active_theme: bool, alias: Option<&str>) -> String {
    let base = if matches!(item.actions.first(), Some(Action::SetTheme(_))) {
        if is_active_theme {
            "Active".to_owned()
        } else {
            String::new()
        }
    } else if cfg!(any(target_os = "linux", target_os = "windows")) && item.kind == ItemKind::App {
        // `.desktop` entries carry their GenericName or Comment; Windows shortcuts their
        // Start Menu folder.
        if item.subtitle.is_empty() {
            "Application".to_owned()
        } else {
            item.subtitle.clone()
        }
    } else if item.kind == ItemKind::App
        && let Some(Action::OpenPath(path)) = item.actions.first()
    {
        path.parent()
            .and_then(|d| d.file_name())
            .and_then(|n| n.to_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("Application")
            .to_owned()
    } else if item.kind == ItemKind::Snippet {
        item.subtitle
            .strip_prefix("Snippet · ")
            .unwrap_or(if item.subtitle == "Snippet" {
                ""
            } else {
                &item.subtitle
            })
            .to_owned()
    } else {
        item.subtitle.clone()
    };

    match alias.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) if base.is_empty() => format!("Alias: {a}"),
        Some(a) => format!("Alias: {a} · {base}"),
        None => base,
    }
}

fn row_accessory(item: &SearchItem) -> &'static str {
    if matches!(item.actions.first(), Some(Action::SetTheme(_))) {
        return "Theme";
    }
    match item.kind {
        ItemKind::App => "Application",
        ItemKind::Builtin => "Command",
        ItemKind::SystemCommand => "System",
        ItemKind::SystemSetting => "Setting",
        ItemKind::Snippet => "Snippet",
        ItemKind::QuickLink => "Quicklink",
        ItemKind::WebSearch => "Web Search",
        _ => "Result",
    }
}

/// Glyph and tile colour slot of a System Settings row (icon names from
/// `launch_search::system_settings`).
fn setting_glyph(icon: &IconRef) -> (icons::Glyph, usize) {
    use icons::Glyph;
    let IconRef::Symbol(name) = icon else {
        return (Glyph::Gear, 0);
    };
    match *name {
        "network" => (Glyph::Globe, 1),
        "link" => (Glyph::Link, 1),
        "power" => (Glyph::Power, 3),
        "info" => (Glyph::Info, 0),
        "update" => (Glyph::Download, 0),
        "calendar" => (Glyph::Calendar, 2),
        "accessibility" => (Glyph::Eye, 1),
        "palette" => (Glyph::Palette, 4),
        "image" => (Glyph::Image, 4),
        "sparkle" => (Glyph::Sparkle, 4),
        "display" => (Glyph::Monitor, 1),
        "brightness" => (Glyph::Sun, 3),
        "search" => (Glyph::Search, 0),
        "sound" => (Glyph::Speaker, 2),
        "moon" => (Glyph::Moon, 4),
        "lock" => (Glyph::Lock, 0),
        "privacy" => (Glyph::Shield, 1),
        "keyboard" => (Glyph::Keyboard, 0),
        "document" => (Glyph::Document, 0),
        _ => (Glyph::Gear, 0),
    }
}

fn item_icon(
    s: &Launcher,
    icon: Option<Image>,
    item: &SearchItem,
    item_idx: usize,
    scale: f32,
    p: &Palette,
) -> El {
    let tile_size = (22.0 * scale).round();
    if let Some(Action::SetTheme(theme_ref)) = item.actions.first() {
        let preview = s.theme_cache.borrow_mut().preview_palette(
            theme_ref.as_str(),
            &s.data_dir,
            s.prefs.accent_slot,
        );
        let dot_size = (9.0 * scale).round();
        return el()
            .size(tile_size, tile_size)
            .radius(6.0)
            .fill(preview.bg)
            .border(1.0, p.border)
            .center()
            .child(
                el().size(dot_size, dot_size)
                    .radius(dot_size * 0.5)
                    .fill(preview.accent),
            );
    }
    if let Some(img) = icon.as_ref().filter(|i| i.size().is_some()) {
        return el()
            .size(tile_size, tile_size)
            .radius(6.0)
            .clip_rounded(6.0)
            .pixels_fit(img.pixels(), SurfaceFit::Fit);
    }
    if let Some(meta) = BUILTIN_COMMANDS.iter().find(|m| m.id == item.id.0) {
        let (tile_bg, tile_fg) = p.tile_pair(meta.tile_idx);
        return icons::render_tile_glyph(meta.glyph, tile_size, 6.0, tile_bg, tile_fg);
    }
    if matches!(item.icon, IconRef::Symbol("sleep")) {
        let (tile_bg, tile_fg) = p.tile_pair(sleep_view::SLEEP_TILE);
        return icons::render_tile_glyph(icons::Glyph::Moon, tile_size, 6.0, tile_bg, tile_fg);
    }
    if matches!(item.icon, IconRef::Symbol("caff")) {
        let (tile_bg, tile_fg) = p.tile_pair(CAFFEINATE_TILE);
        return icons::render_tile_glyph(icons::Glyph::Cup, tile_size, 6.0, tile_bg, tile_fg);
    }
    #[cfg(target_os = "linux")]
    if matches!(item.icon, IconRef::Symbol("hypr")) {
        let (tile_bg, tile_fg) = p.tile_pair(hypr_view::HYPR_TILE);
        return icons::render_tile_glyph(icons::Glyph::Grid, tile_size, 6.0, tile_bg, tile_fg);
    }
    if let Some(tile) = quicklinks_view::root_item_tile(item, tile_size, p) {
        return tile;
    }
    if item.kind == ItemKind::SystemSetting {
        let (glyph, tile) = setting_glyph(&item.icon);
        let (tile_bg, tile_fg) = p.tile_pair(tile);
        return icons::render_tile_glyph(glyph, tile_size, 6.0, tile_bg, tile_fg);
    }
    if item.kind == ItemKind::Snippet {
        let (tile_bg, tile_fg) = p.tile_pair(4);
        return icons::render_tile_glyph(icons::Glyph::Code, tile_size, 6.0, tile_bg, tile_fg);
    }
    let symbol = match item.icon {
        IconRef::Symbol(sym) => {
            if sym.chars().count() == 1 {
                sym.to_owned()
            } else {
                sym.chars().next().unwrap_or('•').to_uppercase().to_string()
            }
        }
        _ => item
            .title
            .chars()
            .next()
            .unwrap_or('•')
            .to_uppercase()
            .to_string(),
    };
    let (tile_bg, tile_fg) = p.tile_pair(item_idx);
    el().size(tile_size, tile_size)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(tile_bg)
        .center()
        .child(
            text(symbol)
                .font(TextStyle::new(11.5 * scale, 600.0))
                .color(tile_fg),
        )
}

fn launcher_view(s: &Launcher, cx: &mut Cx<Launcher>) -> El {
    let system_dark = cx.system_dark();
    s.last_system_dark.set(system_dark);
    let p = s
        .theme_cache
        .borrow_mut()
        .palette(&s.prefs, &s.data_dir, system_dark);

    let base = match s.mode {
        LauncherMode::Clipboard => clipboard_view::render_clipboard_view(s, system_dark, &p),
        LauncherMode::Snippets => snippets_view::render_snippets_view(s, system_dark, &p),
        LauncherMode::Notes => notes_view::render_notes_search_view(s, &p),
        LauncherMode::Quicklinks => quicklinks_view::render_quicklinks_view(s, &p),
        LauncherMode::Caffeinate => caffeinate_view::render_caffeinate_view(s, &p),
        LauncherMode::Processes => process_view::render_process_view(s, &p),
        LauncherMode::Ports => ports_view::render_ports_view(s, &p),
        LauncherMode::Displays => displays_view::render_displays_view(s, &p),
        LauncherMode::Dictionary => dictionary_view::render_dictionary_view(s, &p),
        LauncherMode::Schedule => schedule_view::render_schedule_view(s, &p),
        LauncherMode::Sleep => sleep_view::render_sleep_view(s, &p),
        LauncherMode::Emoji => emoji_view::render_emoji_view(s, &p),
        LauncherMode::CalcHistory => calc_history_view::render_calc_history_view(s, &p),
        LauncherMode::QuickAi => ai_view::render_ai_view(s, &p),
        #[cfg(target_os = "linux")]
        LauncherMode::Hypr => hypr_view::render_hypr_view(s, &p),
        #[cfg(target_os = "macos")]
        LauncherMode::Spaces => spaces_view::render_spaces_view(s, &p),
        LauncherMode::Root => render_root_launcher_view(s, &p),
    };

    let mut root = el()
        .key("launcher-root")
        .w_full()
        .h_full()
        // Any spot no control takes moves the panel, not only the strip above the query.
        .window_drag()
        .on_screen_layout(|s: &mut Launcher, rect| s.screen_rect.set(Some(rect)))
        .child(base);
    if !s.clip_zoom_active() {
        root = root
            .child(render_width_handle(false))
            .child(render_width_handle(true));
    }
    if let Some(overlay) = render_action_panel_overlay(s, &p) {
        root = root.child(overlay);
    }
    root
}

/// A query field that grows from one line to `QUERY_MAX_LINES` as the text wraps, then
/// scrolls. Key and handlers must already be on `field`.
pub(crate) fn wrapping_query_field(field: El) -> El {
    el().grow(1.0)
        .min_w(0.0)
        .child(rune::auto_grow(field, 1, QUERY_MAX_LINES))
}

/// Vertical padding that keeps a one-line query field (`line_h` tall) centred in a `header_h`
/// header.
pub(crate) fn query_field_pad_y(header_h: f32, line_h: f32) -> f32 {
    ((header_h - line_h) / 2.0).max(0.0).floor()
}

pub(crate) const QUERY_MAX_LINES: usize = 4;

/// An invisible strip along a side edge that resizes the panel's width when dragged.
fn render_width_handle(right: bool) -> El {
    let (left, right_pin) = if right {
        (None, Some(0.0))
    } else {
        (Some(0.0), None)
    };
    el().key(if right {
        "launcher-resize-right"
    } else {
        "launcher-resize-left"
    })
    .role("separator")
    .label("Resize launcher width")
    .w(6.0)
    .pin(left, Some(12.0), right_pin, Some(12.0))
    .paint_order(60)
    .cursor(Cursor::ResizeEw)
    .no_window_drag()
    .on_drag(move |s: &mut Launcher, d: &mut Drag, tx: &mut Tx| {
        s.drag_launcher_width(right, d, tx);
    })
}

fn handle_root_pin_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_cmd_char(ev, 'p') || s.picked_pin_target().is_none() {
        return false;
    }
    if !tx.key_repeat() {
        execute_panel_action(s, PanelActionId::RootTogglePin, tx);
    }
    true
}

fn handle_root_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_nav_down(ev, s.prefs.nav_style) {
        move_selection(s, 1, tx);
        return true;
    }
    if is_nav_up(ev, s.prefs.nav_style) {
        move_selection(s, -1, tx);
        return true;
    }
    if handle_root_pin_key(s, ev, tx) || quicklinks_view::handle_root_quicklink_key(s, ev, tx) {
        return true;
    }
    if ev.key == Key::Tab
        && !ev.mods.cmd
        && !ev.mods.ctrl
        && !ev.mods.alt
        && !ev.mods.shift
        && s.picked == 0
        && use_answer_as_query(s, tx)
    {
        return true;
    }
    if ev.key == Key::Tab
        && !ev.mods.cmd
        && !ev.mods.ctrl
        && !ev.mods.alt
        && !ev.mods.shift
        && s.prefs.ai.enabled
        && !s.query.text.trim().is_empty()
    {
        s.ask_ai_from_root(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 't') {
        s.cycle_theme(tx);
        return true;
    }
    if is_cmd_shift_char(ev, 'v') {
        s.enter_clipboard_mode(Some(tx));
        return true;
    }
    if is_cmd_shift_char(ev, 's') {
        s.enter_snippets_mode(Some(tx));
        return true;
    }
    if is_cmd_char(ev, 'y') {
        s.enter_calc_history_mode(Some(tx));
        return true;
    }
    if ev.key == Key::Enter
        && ev.mods.cmd
        && !ev.mods.shift
        && let Some(Action::OpenPath(path)) = s
            .picked_app_item()
            .and_then(|it| it.actions.first())
            .cloned()
        && !is_apps_folder_app(&path)
    {
        let _ = tx.reveal_path(&path);
        reset_and_close_launching(s, tx);
        return true;
    }
    if ev.key == Key::Enter && ev.mods.shift {
        if s.answer.is_some() && s.picked == 0 {
            return copy_answer(s, tx, true);
        }
        if s.picked_app_item()
            .is_some_and(|it| match it.actions.first() {
                Some(Action::RunSnippet(_)) => true,
                Some(Action::SystemCommand(cmd)) => cmd.supports_immediate(),
                _ => false,
            })
        {
            execute_picked(s, tx, true);
            return true;
        }
    }
    if is_cmd_shift_char(ev, 'c') {
        if s.answer.is_some() {
            return copy_answer(s, tx, true);
        }
        if let Some(Action::OpenPath(path)) = s
            .picked_app_item()
            .and_then(|it| it.actions.first())
            .cloned()
            && !is_apps_folder_app(&path)
        {
            tx.copy(path.display().to_string());
            reset_and_close(s, tx);
            return true;
        }
    }
    if ev.is_command('c')
        && !ev.mods.shift
        && s.query.selected().is_empty()
        && s.answer.is_some()
        && s.picked == 0
    {
        return copy_answer(s, tx, false);
    }
    if ev.key == Key::Escape {
        if s.pending_system_confirm.take().is_some() {
            return true;
        }
        s.action_panel.close();
        s.last_hidden_at = Some(Instant::now());
        s.close_focus_policy = CloseFocusPolicy::RestorePrevious;
        tx.close_window();
        return true;
    }
    if ev.is_command(',') {
        s.show_settings();
        return true;
    }
    false
}

impl Launcher {
    /// Window-level keyboard fallback so `Esc`, action-panel shortcuts, and view navigation work
    /// even when focus has moved away from a `text_input` (e.g. after clicking a button or pane).
    pub(crate) fn handle_window_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.action_panel.open {
            if is_nav_down(ev, self.prefs.nav_style) {
                move_action_panel_selection(self, 1, tx);
                return true;
            }
            if is_nav_up(ev, self.prefs.nav_style) {
                move_action_panel_selection(self, -1, tx);
                return true;
            }
            if ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
                execute_picked_panel_action(self, tx);
                return true;
            }
            if ev.key == Key::Escape || is_cmd_char(ev, 'k') {
                self.close_action_panel(Some(tx));
                return true;
            }
            return self.mode == LauncherMode::Root
                && self.ql.prompt.is_none()
                && handle_root_pin_key(self, ev, tx);
        }

        if self.mode == LauncherMode::Clipboard
            && self.clipboard_filter_open
            && ev.key == Key::Escape
        {
            self.clipboard_filter_open = false;
            self.refocus_active_input(Some(tx));
            return true;
        }
        if self.mode == LauncherMode::Snippets
            && matches!(self.snippet_subview, SnippetSubview::Browse)
            && self.snippet_filter_open
            && ev.key == Key::Escape
        {
            self.snippet_filter_open = false;
            self.refocus_active_input(Some(tx));
            return true;
        }

        let plain_enter =
            ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;

        match self.mode {
            LauncherMode::Clipboard => {
                if handle_clipboard_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    let paste = clipboard_paste_on_enter(self, false);
                    return copy_or_paste_clipboard_picked(self, tx, paste);
                }
                false
            }
            LauncherMode::Snippets => match self.snippet_subview {
                SnippetSubview::Browse => {
                    if handle_snippet_browse_key(self, ev, tx) {
                        return true;
                    }
                    if plain_enter {
                        let paste = snippet_paste_on_enter(self, false);
                        return run_selected_snippet(self, tx, paste);
                    }
                    false
                }
                SnippetSubview::Edit(_) => {
                    snippets_view::handle_snippet_editor_key(self, None, ev, tx)
                }
                SnippetSubview::PromptArgs(_) => {
                    snippets_view::handle_snippet_arg_key(self, None, ev, tx)
                }
            },
            LauncherMode::Notes => {
                if notes_view::handle_notes_search_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.open_picked_note(tx);
                    return true;
                }
                false
            }
            LauncherMode::Quicklinks => {
                if self.ql.editor.is_some() {
                    quicklinks_view::handle_editor_key(self, None, ev, tx)
                } else {
                    if quicklinks_view::handle_browse_key(self, ev, tx) {
                        return true;
                    }
                    if plain_enter {
                        self.open_picked_browse_quicklink(tx);
                        return true;
                    }
                    false
                }
            }
            LauncherMode::Caffeinate => {
                if caffeinate_view::handle_caffeinate_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.execute_picked_caffeinate_option(tx);
                    return true;
                }
                false
            }
            LauncherMode::Processes => {
                if process_view::handle_process_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.kill_picked_process(false);
                    return true;
                }
                false
            }
            LauncherMode::Ports => {
                if ports_view::handle_ports_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_port_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::Displays => {
                if displays_view::handle_displays_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.apply_typed_display_value();
                    return true;
                }
                false
            }
            LauncherMode::Dictionary => {
                if dictionary_view::handle_dictionary_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_dictionary_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::Schedule => {
                if schedule_view::handle_schedule_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_schedule_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::Sleep => {
                if sleep_view::handle_sleep_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_sleep_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::Emoji => {
                if emoji_view::handle_emoji_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_emoji_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::CalcHistory => {
                if calc_history_view::handle_calc_history_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_calc_history_action(tx);
                    return true;
                }
                false
            }
            LauncherMode::QuickAi => {
                if ai_view::handle_ai_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    match self.ai.subview {
                        AiSubview::Chat => self.primary_ai_chat_action(tx),
                        AiSubview::History => self.open_picked_ai_conversation(Some(tx)),
                    }
                    return true;
                }
                false
            }
            #[cfg(target_os = "linux")]
            LauncherMode::Hypr => {
                if hypr_view::handle_hypr_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.primary_hypr_action(tx);
                    return true;
                }
                false
            }
            #[cfg(target_os = "macos")]
            LauncherMode::Spaces => {
                if spaces_view::handle_spaces_key(self, ev, tx) {
                    return true;
                }
                if plain_enter {
                    self.spaces_go(tx);
                    return true;
                }
                false
            }
            LauncherMode::Root => {
                if self.ql.prompt.is_some() {
                    if quicklinks_view::handle_prompt_key(self, None, ev, tx) {
                        return true;
                    }
                    if ev.key == Key::Enter && !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt {
                        self.confirm_quicklink_prompt(tx);
                        return true;
                    }
                    false
                } else {
                    if handle_root_key(self, ev, tx) {
                        return true;
                    }
                    if plain_enter {
                        execute_picked(self, tx, false);
                        return true;
                    }
                    false
                }
            }
        }
    }
}

fn render_root_launcher_view(s: &Launcher, p: &Palette) -> El {
    let p = *p;
    let scale = s.prefs.text_scale.factor();
    let m = LauncherMetrics::for_style(s.prefs.launcher_style, scale);
    let minimal = m.minimal;
    let (header_h, row_h, query_lh) = (m.header_h, m.row_h, m.query_lh);
    let panel_border = (m.border_w, if minimal { p.accent } else { p.border });
    // Hyprland's rounding, when the user matches it (capped so the corners never eat content).
    let panel_radius = s
        .hypr_rounding
        .get()
        .map_or(m.panel_radius, |r| r.clamp(0.0, 24.0));

    let field = text_input(&s.query, TextStyle::new(m.query_size, 400.0).lh(query_lh))
        .key("query")
        .label("Search apps, snippets, math, or dates")
        .color(p.text)
        .placeholder("Search apps, snippets, math, or dates…", p.text_faint)
        .on_edit(|s: &mut Launcher| &mut s.query)
        .on_input_change(|s: &mut Launcher, tx| {
            s.pending_system_confirm = None;
            s.root_flash = None;
            s.request_filter();
            s.sync_window_size(tx);
        })
        .on_input_key(handle_root_key)
        .on_submit(|s: &mut Launcher, tx| execute_picked(s, tx, false));
    // Long queries (often a question for Quick AI) wrap onto up to four lines, then scroll.
    let field = wrapping_query_field(field);

    let prompt = s.ql.prompt.as_ref();
    let mut header = row()
        .key("header")
        .min_h(header_h)
        .py(query_field_pad_y(header_h, query_lh))
        .px(m.header_px)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(field);
    let ql_pills = quicklinks_view::render_hint_pills(s, scale, &p);
    let has_ql_pills = ql_pills.is_some();
    if let Some(pills) = ql_pills {
        header = header.child(pills);
    }
    if let Some(prompt) = prompt {
        header = quicklinks_view::render_prompt_header(s, prompt, scale, &p);
    }

    if let Some(card) = s.answer.as_ref().filter(|_| prompt.is_none()) {
        let context_tag = match card.kind {
            AnswerKind::Math | AnswerKind::Unit | AnswerKind::Base | AnswerKind::CurrencyOff => {
                "Calculator"
            }
            AnswerKind::Date
            | AnswerKind::Duration
            | AnswerKind::TimeZone
            | AnswerKind::CalendarMonth => "Calendar",
            AnswerKind::Definition => "Dictionary",
        };
        header = header.child(
            text(context_tag)
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        );
    } else if prompt.is_none()
        && !has_ql_pills
        && s.prefs.ai.enabled
        && !s.query.text.trim().is_empty()
    {
        header = header.child(
            row()
                .key("root-ask-ai-hint")
                .role("button")
                .label("Ask AI")
                .focusable(true)
                .h((26.0 * scale).round())
                .px(6.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .hover(p.hover)
                .on_press_tx(|s: &mut Launcher, tx| s.ask_ai_from_root(tx))
                .child(
                    text("Ask AI")
                        .font(TextStyle::new(12.5 * scale, 500.0))
                        .color(p.text_muted),
                )
                .child(render_keycap("Tab", scale, &p)),
        );
    }

    if is_compact_collapsed(s) {
        return col()
            .key("panel")
            .w_full()
            .h(m.collapsed_height())
            .radius(panel_radius)
            .clip_rounded(panel_radius)
            .fill(p.panel)
            .border(panel_border.0, panel_border.1)
            .child(header);
    }

    let answer_slot = s.answer_slots();
    let active_theme = s.prefs.theme.clone();
    // Keep section headers in the scrolling list, outside the selectable item indices.
    let pins = if minimal { 0 } else { s.pinned_count };
    let headers = usize::from(pins > 0) + usize::from(pins > 0 && pins < s.list_len());
    enum ResultRow {
        Header(&'static str),
        Item(usize),
    }
    let result_row = move |i: usize| {
        if pins == 0 {
            ResultRow::Item(i)
        } else if i == 0 {
            ResultRow::Header("Pinned")
        } else if i == pins + 1 {
            ResultRow::Header("Suggestions")
        } else {
            ResultRow::Item(i - 1 - usize::from(i > pins))
        }
    };
    let app_list = if s.list_len() > 0 {
        Some(
            col()
                .key("results-scroll")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .grow(1.0)
                .min_h(0.0)
                .child(
                    col()
                        .key("results")
                        .role("listbox")
                        .label("Search results")
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            s.list_len() + headers,
                            row_h,
                            move |s: &Launcher, i| {
                                Cow::Borrowed(match result_row(i) {
                                    ResultRow::Header(title) => title,
                                    ResultRow::Item(idx) => s.list_item(idx).map_or("", |it| it.id.0.as_str()),
                                })
                            },
                            move |s: &Launcher, i| {
                                let i = match result_row(i) {
                                    ResultRow::Header(title) => return render_section_header(title, scale, &p),
                                    ResultRow::Item(idx) => idx,
                                };
                                let item_idx = s.list_tile_idx(i);
                                let Some(item) = s.list_item(i) else {
                                    return el();
                                };
                                let press_id = item.id.0.clone();
                                let double_id = item.id.0.clone();
                                let secondary_id = item.id.0.clone();
                                let on = (i + answer_slot) == s.picked;
                                let icon = s.icon_for(item);
                                let is_active_theme = matches!(
                                    item.actions.first(),
                                    Some(Action::SetTheme(theme))
                                        if theme.as_str().eq_ignore_ascii_case(active_theme.as_str())
                                );
                                let alias = s
                                    .prefs
                                    .commands
                                    .get(&item.id.0)
                                    .filter(|c| c.enabled)
                                    .map(|c| c.alias.as_str());
                                let subtitle = row_subtitle(item, is_active_theme, alias);
                                let accessory = row_accessory(item);

                                let mut r = row()
                                    .key(item.id.0.as_str())
                                    .role("option")
                                    .label(item.title.clone())
                                    .h(row_h)
                                    .px(m.row_px)
                                    .gap(m.row_px)
                                    .radius(m.row_radius)
                                    .center_y()
                                    .fill(if on { p.hover } else { Color::TRANSPARENT })
                                    .hover(p.row_hover(on))
                                    .preserve_focus_on_press(true)
                                    .on_press_tx(move |s: &mut Launcher, _| {
                                        s.select_root_item_by_id(&press_id);
                                    })
                                    .on_double_press_tx(move |s: &mut Launcher, tx| {
                                        if s.select_root_item_by_id(&double_id) {
                                            execute_picked(s, tx, false);
                                        }
                                    })
                                    .on_secondary_press(move |s: &mut Launcher, press, tx| {
                                        if s.select_root_item_by_id(&secondary_id) {
                                            s.open_action_panel_at(Some([press.x, press.y]), tx);
                                        }
                                    })
                                    .child(item_icon(s, icon, item, item_idx, m.icon_scale, &p))
                                    .child(
                                        text(item.title.clone())
                                            .font(TextStyle::new(m.title_size, 500.0))
                                            .color(if minimal && on { p.accent } else { p.text })
                                            .truncate(),
                                    );
                                if minimal {
                                    // walker / wofi rows: icon and name only.
                                    return r;
                                }
                                if !subtitle.is_empty() {
                                    r = r.child(
                                        text(subtitle)
                                            .font(TextStyle::new(13.0 * scale, 400.0))
                                            .color(p.text_faint)
                                            .truncate(),
                                    );
                                }
                                r.child(spacer()).child(
                                    text(accessory)
                                        .font(TextStyle::new(13.0 * scale, 400.0))
                                        .color(p.text_faint),
                                )
                            },
                        )
                        .virtual_rows_version((s.filter_version, pins)),
                ),
        )
    } else if s.answer.is_none() {
        let empty_msg = if s.query.text.trim().is_empty() && !s.prefs.show_suggestions {
            "Type to search apps, commands, or math…".to_owned()
        } else {
            format!("No results for \"{}\"", s.query.text)
        };
        Some(
            el().key("empty").grow(1.0).center().child(
                text(empty_msg)
                    .font(TextStyle::new(14.0 * scale, 400.0))
                    .color(p.text_muted),
            ),
        )
    } else {
        None
    };

    let mut body = col()
        .key("body")
        .grow(1.0)
        .min_h(0.0)
        .px(m.body_pad)
        .py(m.body_pad)
        .gap(m.body_gap);
    if let Some(card) = &s.answer {
        body = body.child(answer_card::render_answer_card(
            card,
            s.picked == 0,
            scale,
            &p,
            |s: &mut Launcher, _| {
                s.picked = 0;
            },
            |s: &mut Launcher, tx| {
                s.picked = 0;
                copy_answer(s, tx, false);
            },
            |s: &mut Launcher, press, tx| {
                s.picked = 0;
                s.open_action_panel_at(Some([press.x, press.y]), tx);
            },
        ));
    }
    #[cfg(target_os = "linux")]
    if s.hypr_config_errors > 0 && s.query.text.trim().is_empty() && !minimal && prompt.is_none() {
        let label = match s.hypr_config_errors {
            1 => "Hyprland config has 1 error".to_owned(),
            n => format!("Hyprland config has {n} errors"),
        };
        body = body.child(
            row()
                .key("hypr-config-errors-banner")
                .role("button")
                .label(label.clone())
                .w_full()
                .h((30.0 * scale).round())
                .px(10.0)
                .gap(8.0)
                .radius(6.0)
                .fill(p.surface)
                .border(1.0, p.warning.alpha(0.45))
                .hover(p.hover)
                .center_y()
                .on_press_tx(|s: &mut Launcher, tx| {
                    s.enter_hypr_mode(hypr_view::HyprList::ConfigErrors, Some(tx));
                })
                .child(icons::render_glyph(
                    icons::Glyph::Info,
                    (14.0 * scale).round(),
                    p.warning,
                ))
                .child(
                    text(label)
                        .font(TextStyle::new(12.5 * scale, 500.0))
                        .color(p.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    text("Show")
                        .font(TextStyle::new(12.0 * scale, 500.0))
                        .color(p.warning),
                ),
        );
    }
    if let Some(banner) = s.updates.banner()
        && s.query.text.trim().is_empty()
        && !minimal
        && prompt.is_none()
    {
        body = body.child(render_update_banner(banner, scale, &p));
    }
    if s.list_len() > 0 && !minimal && pins == 0 {
        let section_title = if s.query.text.trim().is_empty() {
            "Suggestions"
        } else if !s.filtered.is_empty()
            && s.caff_top.is_none()
            && !s.has_hypr_top()
            && s.web_top.is_empty()
            && s.filtered.iter().all(|&idx| {
                matches!(
                    s.items[idx].kind,
                    ItemKind::Builtin | ItemKind::SystemCommand
                ) || matches!(s.items[idx].actions.first(), Some(Action::SetTheme(_)))
            })
        {
            "Commands"
        } else {
            "Results"
        };
        body = body.child(render_section_header(section_title, scale, &p));
    }
    if let Some(list) = app_list {
        body = body.child(list);
    } else {
        body = body.child(spacer());
    }

    if let Some(prompt) = prompt {
        body = quicklinks_view::render_prompt_body(s, prompt, scale, &p);
    }

    let context_left = match (&s.answer, s.list_len()) {
        (Some(card), 0) => match card.kind {
            AnswerKind::Math | AnswerKind::Unit | AnswerKind::Base | AnswerKind::CurrencyOff => {
                "Calculator".to_owned()
            }
            AnswerKind::Definition => "Dictionary".to_owned(),
            _ => "Calendar".to_owned(),
        },
        (Some(_), n) => format!("1 answer · {n} results"),
        (None, 0) if s.query.text.trim().is_empty() && !s.prefs.show_suggestions => {
            "Ready".to_owned()
        }
        (None, n) if s.query.text.trim().is_empty() && s.pinned_count == 0 => {
            format!("{n} applications")
        }
        (None, 1) => "1 result".to_owned(),
        (None, n) => format!("{n} results"),
    };
    let confirm_line = s.pending_system_confirm.and_then(|cmd| {
        matches!(
            s.picked_app_item().and_then(|it| it.actions.first()),
            Some(Action::SystemCommand(picked)) if *picked == cmd
        )
        .then(|| {
            let what = match cmd {
                SystemCommand::LogOut => "log out",
                SystemCommand::Restart => "restart",
                SystemCommand::ShutDown => "shut down",
                SystemCommand::QuitAllApps => "quit all apps",
                _ => "continue",
            };
            format!("Press ↵ again to {what} (Esc to cancel)")
        })
    });
    let context_left = confirm_line
        .or_else(|| s.root_flash.clone())
        .or_else(|| s.ql.flash.clone())
        .unwrap_or(context_left);
    let primary_label = if prompt.is_some() {
        "Open Quicklink"
    } else {
        root_primary_action_label(s)
    };

    let footer = render_action_bar(
        context_left,
        primary_label,
        |s: &mut Launcher, tx| {
            if s.ql.prompt.is_some() {
                s.confirm_quicklink_prompt(tx);
            } else {
                execute_picked(s, tx, false);
            }
        },
        scale,
        &p,
    );

    let panel = col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(panel_radius)
        .clip_rounded(panel_radius)
        .fill(p.panel)
        .border(panel_border.0, panel_border.1)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body);
    if minimal && s.pending_system_confirm.is_none() && s.root_flash.is_none() {
        // No footer: ⌘K / ⌃K still opens the actions panel.
        panel
    } else {
        panel.child(footer)
    }
}

fn tray_icon() -> TrayIcon {
    tray_glyph::tray_icon()
}

fn build_tray_menu(prefs: &UserPrefs, state: CaffeinateState, now_secs: i64) -> Vec<TrayItem> {
    let mut items = vec![
        TrayItem::action(
            "open",
            format!(
                "Open Launch ({})",
                format_shortcut_hint(&prefs.launcher_shortcut)
            ),
        ),
        TrayItem::action(
            "clipboard",
            format!(
                "Clipboard History ({})",
                format_shortcut_hint(&prefs.clipboard_shortcut)
            ),
        ),
        TrayItem::action(
            "snippets",
            format!(
                "Snippets ({})",
                format_shortcut_hint(&prefs.snippets_shortcut)
            ),
        ),
        TrayItem::Separator,
    ];
    if let Some(label) = state.status_label(now_secs) {
        items.push(TrayItem::check("caff_status", label, true).enabled(false));
        items.push(TrayItem::action("caff_stop", "Stop Caffeinate"));
    } else {
        let label = match prefs.caffeinate_default_duration.minutes() {
            None => "Caffeinate".to_owned(),
            Some(_) => format!(
                "Caffeinate for {}",
                prefs.caffeinate_default_duration.label()
            ),
        };
        items.push(TrayItem::action("caff_start", label));
    }
    items.extend([
        TrayItem::Separator,
        TrayItem::action("cycle_theme", "Cycle Theme"),
        TrayItem::action("settings", "Settings…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Launch"),
    ]);
    items
}

fn create_tray(
    launcher_handle: AppHandle<Launcher>,
    settings_handle: AppHandle<SettingsState>,
    prefs: &UserPrefs,
    caffeine: CaffeinateLink,
) -> Option<Tray> {
    let l_tray = launcher_handle.clone();
    let clip_tray = launcher_handle.clone();
    let snip_tray = launcher_handle.clone();
    let caff_tray = launcher_handle.clone();
    let c_tray = launcher_handle.clone();
    let s_tray = settings_handle;
    let q_tray = launcher_handle;
    let now_secs = caffeinate::now_unix_secs();
    let initial_state = caffeine.state_at(now_secs);
    let initial_tooltip = if let Some(label) = initial_state.status_label(now_secs) {
        format!("Launch — {label}")
    } else {
        format!(
            "Launch — {}",
            format_shortcut_hint(&prefs.launcher_shortcut)
        )
    };
    let spec = TraySpec::new("dev.launch.app", "Launch", tray_icon())
        .tooltip(initial_tooltip)
        .menu(build_tray_menu(prefs, initial_state, now_secs));
    match Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            // Linux bars have no notch: a click on the tray icon opens the notch panel there
            // (when it's on), the launcher otherwise.
            l_tray.update(|s, tx| {
                if cfg!(target_os = "linux") && s.notch.enabled() {
                    s.notch.toggle_panel();
                } else {
                    toggle_launcher(s, tx);
                }
            });
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => {
                l_tray.update(|s, tx| {
                    s.capture_active_app();
                    s.prepare_reopen_at(Instant::now(), Some(tx));
                    s.place_launcher();
                    s.open_me(tx);
                });
            }
            "clipboard" => {
                clip_tray.update(|s, tx| {
                    s.capture_active_app();
                    s.recheck_theme_on_show();
                    s.last_hidden_at = None;
                    s.enter_clipboard_mode(Some(tx));
                    s.place_launcher();
                    s.open_me(tx);
                });
            }
            "snippets" => {
                snip_tray.update(|s, tx| {
                    s.capture_active_app();
                    s.recheck_theme_on_show();
                    s.last_hidden_at = None;
                    s.enter_snippets_mode(Some(tx));
                    s.place_launcher();
                    s.open_me(tx);
                });
            }
            "caff_stop" => {
                caff_tray.update(|s, _| {
                    s.caffeine.stop();
                    s.seen_caffeine_revision = s.caffeine.revision();
                    s.refresh_items_from_prefs();
                    s.on_caffeinate_changed();
                });
            }
            "caff_start" => {
                caff_tray.update(|s, _| {
                    let now_secs = s.current_now_secs();
                    s.caffeine.start(
                        s.prefs.caffeinate_default_duration.minutes(),
                        s.prefs.caffeinate_keep_display_awake,
                        now_secs,
                    );
                    s.seen_caffeine_revision = s.caffeine.revision();
                    s.refresh_items_from_prefs();
                    s.on_caffeinate_changed();
                });
            }
            "cycle_theme" => {
                c_tray.update(|s, tx| s.cycle_theme(tx));
            }
            "settings" => {
                s_tray.open();
                s_tray.focus();
            }
            "quit" => q_tray.quit(),
            _ => {}
        },
        _ => {}
    }) {
        Ok(tray) => Some(tray),
        Err(err) => {
            eprintln!("launch: tray unavailable: {err}");
            None
        }
    }
}

fn set_scene_query(s: &mut Launcher, text: &str, pin_clock: bool) {
    s.action_panel.close();
    s.clipboard_filter_open = false;
    s.snippet_filter_open = false;
    s.fixed_now = pin_clock.then(scene_fixed_now);
    s.query = TextEdit::new(text);
    s.query.focused = true;
    s.recompute_filter_sync();
}

fn load_clipboard_scene(s: &mut Launcher, theme: ThemeRef, picked: usize) {
    let scene_dir =
        std::env::temp_dir().join(format!("launch-clipboard-scene-{}", std::process::id()));
    let img_dir = scene_dir.join("clipboard-images");
    let items = launch_clipboard::sample_items(Some(&img_dir));
    {
        let mut store = s.clipboard_store.lock().unwrap_or_else(|e| e.into_inner());
        *store = ClipboardStore::in_memory(items, Some(img_dir), ClipboardConfig::default());
    }
    s.prefs.theme = theme;
    s.fixed_now = Some(scene_fixed_now());
    s.enter_clipboard_mode(None);
    if !s.clipboard_filtered.is_empty() {
        s.clipboard_picked = picked.min(s.clipboard_filtered.len() - 1);
    }
}

fn load_snippets_scene(s: &mut Launcher, theme: ThemeRef, picked: usize, editing: bool) {
    {
        let mut store = s.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
        *store = SnippetStore::in_memory(sample_snippets());
    }
    s.prefs.theme = theme;
    s.fixed_now = Some(scene_fixed_now());
    s.expansion_status = ExpansionStatus::Active;
    s.enter_snippets_mode(None);
    if !s.snippet_filtered.is_empty() {
        s.snippet_picked = picked.min(s.snippet_filtered.len() - 1);
    }
    if editing {
        s.open_selected_snippet_editor(None);
    }
}

fn maybe_run_cli_import() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pos = args.iter().position(|a| a == "--import-raycast")?;
    let files: Vec<PathBuf> = args[pos + 1..]
        .iter()
        .take_while(|a| !a.starts_with("--"))
        .map(PathBuf::from)
        .collect();
    if files.is_empty() {
        eprintln!("Usage: launch --import-raycast <FILE.json>...");
        return Some(2);
    }

    let data_dir = DataDir::resolve();
    match raycast_import::import_raycast_files_into_data_dir(&files, &data_dir) {
        Ok(report) => {
            println!("{}", report.summary());
            Some(0)
        }
        Err(err) => {
            eprintln!("{err}");
            Some(1)
        }
    }
}

/// Matches the macOS bundle identifier (`packaging/Info.plist.template`).
pub(crate) const LINUX_APP_ID: &str = "dev.launch.app";

/// "Launch 1.2.3 is available", above the suggestions on the home screen.
fn render_update_banner(banner: updates::Banner, scale: f32, p: &Palette) -> El {
    let button = |key: &'static str, label: &'static str, color: Color| {
        row()
            .key(key)
            .role("button")
            .label(label)
            .h((22.0 * scale).round())
            .px(8.0)
            .radius(5.0)
            .hover(p.hover)
            .center()
            .child(
                text(label)
                    .font(TextStyle::new(12.0 * scale, 500.0))
                    .color(color),
            )
    };
    let mut bar = row()
        .key("update-banner")
        .w_full()
        .h((30.0 * scale).round())
        .px(10.0)
        .gap(8.0)
        .radius(6.0)
        .fill(p.surface)
        .border(1.0, p.accent.alpha(0.45))
        .center_y()
        .child(icons::render_glyph(
            icons::Glyph::Download,
            (14.0 * scale).round(),
            p.accent,
        ))
        .child(
            text(banner.text)
                .font(TextStyle::new(12.5 * scale, 500.0))
                .color(p.text)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        );
    if banner.can_dismiss {
        bar = bar.child(button("update-later", "Later", p.text_muted).on_press_tx(
            |s: &mut Launcher, _| {
                s.updates.dismiss(&s.data_dir);
            },
        ));
    }
    if let Some(label) = banner.button {
        bar = bar.child(
            button("update-now", label, p.accent)
                .on_press_tx(|s: &mut Launcher, tx| s.pick_update(tx)),
        );
    }
    bar
}

fn main() {
    if let Some(code) = maybe_run_cli_import() {
        std::process::exit(code);
    }
    // Wayland `app_id` / X11 `WM_CLASS`, and the id the GlobalShortcuts portal files our
    // shortcuts under (Hyprland: `bind = …, global, dev.launch.app:toggle`).
    rune::tooling::set_app_id(LINUX_APP_ID);
    let headless = rune::is_headless();
    let data_dir = DataDir::resolve();
    // Linux: `launch --toggle` from a compositor key binding hands off to the running instance.
    #[cfg(target_os = "linux")]
    let (ipc_socket, startup_command) = {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let command = single_instance::Command::from_args(&args);
        let socket = single_instance::socket_path(&data_dir);
        if !headless {
            if let Some(command) = command
                && single_instance::send(
                    &socket,
                    command,
                    single_instance::own_activation_token().as_deref(),
                )
            {
                std::process::exit(0);
            }
            if command.is_none() && single_instance::is_running(&socket) {
                eprintln!("launch: already running (use `launch --toggle` to show it)");
                std::process::exit(0);
            }
        }
        (socket, command)
    };
    #[cfg(target_os = "windows")]
    let (win_startup_background, win_startup_command, win_instance_lock) = {
        use launch_macos_ffi::single_instance::InstanceCommand;
        let args: Vec<String> = std::env::args().skip(1).collect();
        let background = args.iter().any(|a| a == "--background");
        let command = args.iter().find_map(|a| match a.as_str() {
            "--toggle" => Some(InstanceCommand::Toggle),
            "--clipboard" => Some(InstanceCommand::Clipboard),
            "--snippets" => Some(InstanceCommand::Snippets),
            "--panel" => Some(InstanceCommand::Panel),
            _ => None,
        });
        let lock = if !headless {
            let notify_cmd = command.unwrap_or(InstanceCommand::Show);
            let Some(lock) =
                launch_macos_ffi::single_instance::try_acquire_or_notify(&data_dir, notify_cmd)
            else {
                std::process::exit(0);
            };
            Some(lock)
        } else {
            None
        };
        (background, command, lock)
    };
    let clipboard_dir = DataDir::resolve_clipboard();
    let initial_prefs = if headless {
        UserPrefs::default()
    } else {
        load_prefs(&data_dir)
    };
    let persist_prefs = !headless;

    let clip_cfg = ClipboardConfig {
        enabled: initial_prefs.clipboard_enabled,
        max_items: initial_prefs.clipboard_max_items,
        retention_days: initial_prefs.clipboard_retention_days,
        skip_concealed: initial_prefs.clipboard_skip_concealed,
        app_blacklist: initial_prefs.clipboard_blacklist.clone(),
    };
    let initial_clip_store = if headless {
        ClipboardStore::in_memory(Vec::new(), None, clip_cfg)
    } else {
        ClipboardStore::open(clipboard_dir, clip_cfg)
    };
    let clipboard_store = Arc::new(Mutex::new(initial_clip_store));
    let clipboard_revision = Arc::new(AtomicU64::new(1));

    let initial_snip_store = if headless {
        SnippetStore::in_memory(Vec::new())
    } else {
        library::open_snippets(&data_dir, &initial_prefs)
    };
    let snippet_store = Arc::new(Mutex::new(initial_snip_store));
    let snippet_revision = Arc::new(AtomicU64::new(1));
    let note_store = Arc::new(Mutex::new(if headless {
        launch_notes::NoteStore::in_memory(Vec::new())
    } else {
        library::open_notes(&data_dir, &initial_prefs)
    }));
    let ql_link = QuicklinksLink::new(if headless {
        QuicklinkStore::in_memory(Vec::new())
    } else {
        library::open_quicklinks(&data_dir, &initial_prefs)
    });
    let ai_store = Arc::new(Mutex::new(if headless {
        AiConversationStore::in_memory(Vec::new())
    } else {
        AiConversationStore::open(
            data_dir.clone(),
            initial_prefs.ai.retention_days,
            launch_ai::now_unix_secs(),
        )
    }));
    let ai_revision = Arc::new(AtomicU64::new(1));
    // Real power assertions only for the interactive app; headless scenes and tests never touch them.
    let caffeine = CaffeinateLink::new(!headless);
    let notes_window: Arc<Mutex<Option<rune::WindowHandle>>> = Arc::new(Mutex::new(None));
    let notes_shortcut_id = Arc::new(Mutex::new(None));
    let shortcut_registry = Arc::new(Mutex::new(ShortcutRegistry::default()));

    // Headless scenes always list the sample apps, so snapshots and recordings look the same
    // on every machine and never show what's installed on this one.
    let mut catalog = if headless {
        AppCatalog {
            items: Vec::new(),
            discovery_ms: 0.0,
        }
    } else {
        AppCatalog::discover_in(&initial_prefs.app_search_paths)
    };
    if headless
        || (cfg!(target_os = "macos")
            && catalog.items.is_empty()
            && initial_prefs.app_search_paths == default_app_search_paths())
    {
        catalog.items = apps::sample_apps();
    }
    let app_count = catalog.items.len();
    let discovery_ms = catalog.discovery_ms;
    let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));
    let tray_holder = Arc::clone(&tray_slot);
    #[cfg(target_os = "windows")]
    let win_instance_slot: Arc<
        Mutex<Option<launch_macos_ffi::single_instance::InstanceGuard>>,
    > = Arc::new(Mutex::new(None));
    #[cfg(target_os = "windows")]
    let win_instance_holder = Arc::clone(&win_instance_slot);

    rune::fast_exit(|| {
        displays::restore();
        #[cfg(target_os = "linux")]
        self_update::restart_if_asked();
    });
    rune::run_windows_with(RunOptions { accessory: true }, move |_displays| {
        let root_items = catalog.items;

        let settings_spec = AppSpec::<SettingsState> {
            #[cfg(target_os = "macos")]
            on_key: Some(SettingsState::handle_window_key),
            setup: Some(|st, waker| {
                st.ai_ui.set_waker(waker.clone());
                st.ui.sleep_ai.set_waker(waker.clone());
                st.ui.icon_cache = Some(ImageCache::new(waker));
            }),
            poll: Some(|st, _, _| {
                let models = st.ai_ui.poll_models_fetch();
                settings::poll_sleep_ai(st) || models
            }),
            scenes: &[
                ("general", |st| {
                    st.ui.section = SettingsSection::General;
                }),
                ("sleep-ai", settings::load_sleep_ai_scene),
                ("themes", |st| {
                    st.ui.section = SettingsSection::Themes;
                }),
                ("themes-match-system", |st| {
                    st.ui.section = SettingsSection::Themes;
                    st.prefs.match_system_appearance = true;
                    st.prefs.theme_source = launch_core::ThemeSource::Launch;
                }),
                ("search-clip", |st| {
                    st.ui.sidebar_query = rune::TextEdit::new("clip");
                    st.ui.section = SettingsSection::Clipboard;
                }),
                ("clipboard", |st| {
                    st.ui.section = SettingsSection::Clipboard;
                }),
                ("snippets", |st| {
                    st.ui.section = SettingsSection::Snippets;
                    {
                        let mut store = st.snippet_store.lock().unwrap_or_else(|e| e.into_inner());
                        *store = SnippetStore::in_memory(sample_snippets());
                    }
                    st.expansion_status = ExpansionStatus::Active;
                }),
                ("quicklinks", |st| {
                    st.ui.section = SettingsSection::Quicklinks;
                    *st.quicklinks.lock() =
                        QuicklinkStore::in_memory(launch_quicklinks::sample_quicklinks());
                    st.ql_ui = settings::QuicklinksSettingsUi::default();
                }),
                ("permissions", |st| {
                    st.ui.section = SettingsSection::Permissions;
                    st.post_access_granted = false;
                    st.input_access_granted = true;
                }),
                ("caffeinate", |st| {
                    st.ui.section = SettingsSection::Caffeinate;
                    st.caffeine.set_scene_state(CaffeinateState {
                        active: true,
                        mode: CaffeinateMode::Indefinite,
                        started_at: Some(caffeinate::now_unix_secs()),
                        deadline: None,
                        keep_display: st.prefs.caffeinate_keep_display_awake,
                    });
                }),
                ("notch", |st| {
                    st.ui.section = SettingsSection::Notch;
                }),
                ("notes", |st| {
                    st.ui.section = SettingsSection::Notes;
                    if let Some(link) = &st.notes {
                        *link.lock() =
                            launch_notes::NoteStore::in_memory(launch_notes::sample_notes());
                    }
                }),
                ("ai", |st| {
                    st.ui.section = SettingsSection::Ai;
                    st.prefs.ai.enabled = true;
                    *st.ai_store.lock().unwrap_or_else(|e| e.into_inner()) =
                        AiConversationStore::in_memory(launch_ai::sample_conversations(
                            notes_view::SCENE_NOW_SECS,
                        ));
                    st.ai_ui.base_url = rune::TextEdit::new(&st.prefs.ai.base_url);
                    st.ai_ui.model = rune::TextEdit::new(&st.prefs.ai.model);
                    st.ai_ui.api_key = rune::TextEdit::new("sk-launch-demo-key").secure();
                    st.ai_ui.system_prompt = rune::TextEdit::new(&st.prefs.ai.system_prompt);
                    st.ai_ui.presets = st
                        .prefs
                        .ai
                        .presets
                        .iter()
                        .map(|p| (rune::TextEdit::new(&p.name), rune::TextEdit::new(&p.prompt)))
                        .collect();
                    st.ai_ui.key_present = true;
                    st.ai_ui.loaded = true;
                }),
                ("commands", |st| {
                    st.ui.section = SettingsSection::Commands;
                }),
                ("advanced", |st| {
                    st.ui.section = SettingsSection::Advanced;
                }),
                ("place-nicknames", |st| {
                    st.ui.section = SettingsSection::Advanced;
                    st.prefs.place_nicknames = vec![
                        launch_core::PlaceNickname::new("pp", "Phnom Penh"),
                        launch_core::PlaceNickname::new("home", "Adelaide"),
                        launch_core::PlaceNickname::new("fam", "usa"),
                        launch_core::PlaceNickname::new("work", "Sydnee"),
                    ];
                }),
                ("data-folder", |st| {
                    st.ui.section = SettingsSection::Advanced;
                    st.prefs.library_dir = Some(PathBuf::from("/Users/me/Sync/Launch"));
                    st.ui.library_pending = Some(settings::LibraryChoice {
                        target: Some(PathBuf::from("/Users/me/Dropbox/Launch")),
                        contents: library::Contents {
                            snippets: 12,
                            quicklinks: 4,
                            notes: 31,
                        },
                    });
                }),
                ("about", |st| {
                    st.ui.section = SettingsSection::About;
                }),
            ],
            ..AppSpec::new(
                "Launch Settings",
                (SETTINGS_WIDTH, SETTINGS_HEIGHT),
                || unreachable!(),
                settings_view,
            )
        };
        let settings_app = App::new(settings_spec)
            .windowless()
            .keep_running()
            .release_gpu_when_closed()
            .gpu_memory_policy(GpuMemoryPolicy::MemoryUsage);

        let launcher_spec = AppSpec::<Launcher> {
            on_key: Some(Launcher::handle_window_key),
            setup: Some(Launcher::setup),
            poll: Some(|s, _, tx| {
                let mut changed = false;
                if let Some(out) = s.search.take()
                    && out.query == s.query.text
                {
                    s.answer = out.answer;
                    s.filtered = out.indices;
                    s.filter_version = s.filter_version.wrapping_add(1);
                    s.picked = 0;
                    if s.mode == LauncherMode::Root {
                        s.reveal_selection(tx);
                    }
                    tx.instant();
                    changed = true;
                    let now = s.current_now();
                    s.fx.after_evaluate(&now, s.use_latest);
                }
                let now = s.current_now();
                if s.fx.take_landed(&s.data_dir, &now) && !s.query.text.trim().is_empty() {
                    s.request_filter();
                }
                let now_secs = s.current_now_secs();
                if s.updates.take_landed(&s.data_dir, now_secs) {
                    s.on_updates_changed(tx);
                    changed = true;
                }
                let clip_rev = s.clipboard_revision.load(Ordering::Acquire);
                if clip_rev != s.seen_clipboard_revision {
                    s.seen_clipboard_revision = clip_rev;
                    s.recompute_clipboard_filter();
                    tx.instant();
                    changed = true;
                }
                let ql_rev = s.ql_link.revision();
                if ql_rev != s.seen_quicklink_revision {
                    s.seen_quicklink_revision = ql_rev;
                    s.refresh_items_from_prefs();
                    s.recompute_quicklinks_filter();
                    tx.instant();
                    changed = true;
                }
                let caff_rev = s.caffeine.revision();
                if caff_rev != s.seen_caffeine_revision {
                    s.seen_caffeine_revision = caff_rev;
                    s.refresh_items_from_prefs();
                    s.refresh_tray_menu();
                    tx.instant();
                    changed = true;
                }
                let snip_rev = s.snippet_revision.load(Ordering::Acquire);
                if snip_rev != s.seen_snippet_revision {
                    s.seen_snippet_revision = snip_rev;
                    let now_secs = s.current_now_secs();
                    let (app_count, combined) = merge_items(
                        &s.root_apps,
                        &s.snippet_store,
                        &s.ql_link,
                        &s.caffeine,
                        now_secs,
                        &s.data_dir,
                        &s.prefs,
                        s.config_errors_count(),
                        s.updates.command_items(&s.prefs),
                    );
                    s.app_count = app_count;
                    s.items = combined;
                    s.recompute_snippet_filter();
                    tx.instant();
                    changed = true;
                }
                let ai_rev = s.ai_revision.load(Ordering::Acquire);
                if ai_rev != s.seen_ai_revision {
                    s.seen_ai_revision = ai_rev;
                    s.recompute_ai_history_filter();
                    tx.instant();
                    changed = true;
                }
                if s.poll_process_usage(tx)
                    || s.poll_ports(tx)
                    || s.poll_displays()
                    || s.poll_dictionary()
                    || s.poll_schedule(tx)
                {
                    tx.instant();
                    changed = true;
                }
                #[cfg(target_os = "linux")]
                if s.poll_hypr() {
                    tx.instant();
                    changed = true;
                }
                #[cfg(target_os = "macos")]
                if s.poll_spaces(tx) {
                    tx.instant();
                    changed = true;
                }
                changed
            }),
            scenes: &[
                ("root", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    s.fixed_now = None;
                    s.query.clear();
                    s.recompute_filter_sync();
                }),
                ("night-city", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::night_city();
                    let seeded = apps::seeded_query_apps(&s.root_apps);
                    s.apply_items(seeded);
                    set_scene_query(s, "", false);
                }),
                ("compact", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    s.prefs.window_mode = WindowMode::Compact;
                    s.action_panel.close();
                    s.fixed_now = None;
                    s.query.clear();
                    s.query.focused = true;
                    s.recompute_filter_sync();
                }),
                ("query", |s| {
                    s.mode = LauncherMode::Root;
                    let seeded = apps::seeded_query_apps(&s.root_apps);
                    s.apply_items(seeded);
                    set_scene_query(s, "saf", false);
                }),
                ("calc", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("unit", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "10 km in miles", false);
                }),
                ("currency", |s| {
                    // Fixed sample rates: the scene never touches the network or data folder.
                    let sample = "<Cube time='2026-12-04'><Cube currency='USD' rate='1.0800'/>\
                                  <Cube currency='GBP' rate='0.8400'/></Cube>";
                    if let Some(rates) = launch_search::currency::RateTable::parse_ecb(sample) {
                        launch_search::currency::set_enabled(true);
                        launch_search::currency::set_rates(rates);
                    }
                    // Keep it on when setup applies the preference after the scene.
                    s.prefs.currency_conversion = true;
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "100 usd to eur", false);
                }),
                ("currency-vnd", |s| {
                    // Fixed sample rates (ECB plus ExchangeRate-API); never the network.
                    let ecb = "<Cube time='2026-12-04'><Cube currency='USD' rate='1.0800'/></Cube>";
                    let er = r#"{"result":"success","base_code":"EUR",
                        "time_last_update_unix":1796342521,"time_next_update_unix":1796428921,
                        "rates":{"EUR":1,"USD":1.07,"VND":27000}}"#;
                    if let (Some(rates), Some(extra)) = (
                        launch_search::currency::RateTable::parse_ecb(ecb),
                        launch_search::currency::ExtraRates::parse_er_api(er),
                    ) {
                        launch_search::currency::set_enabled(true);
                        launch_search::currency::set_rates(rates);
                        launch_search::currency::set_extra_rates(extra);
                    }
                    s.prefs.currency_conversion = true;
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "2m vnd to usd", false);
                }),
                ("calendar", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "next week", true);
                }),
                ("calendar-month", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "december 2026", true);
                }),
                ("clock-zone", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "now in tokyo + 3h", true);
                }),
                ("long-query", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(
                        s,
                        "how do I convert a list of timestamps from UTC into each teammate's \
                         local time zone and then group the meetings so nobody gets a call \
                         before nine in the morning",
                        true,
                    );
                }),
                ("quick-ai-long-prompt", |s| {
                    ai_view::load_ai_chat_scene(s);
                    s.ai.input = TextEdit::new(
                        "Rewrite this paragraph so it reads more naturally, keeps every number \
                         and name exactly as written, and fits in about half the length without \
                         losing the main point about the release schedule",
                    );
                    s.ai.input.focused = true;
                }),
                ("clock-country", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "time in usa", true);
                }),
                ("clock-country-offset", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "now in us + 10 hrs", true);
                }),
                ("clock-at-city", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "10pm at pp", true);
                }),
                ("clock-city", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "time in ulaanbaatar", true);
                }),
                ("clock-offset", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "now - 9.5h", true);
                }),
                ("countdown", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "days until dec 25", true);
                }),
                ("time-span", |s| {
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "5 pm to 1:30am", true);
                }),
                ("light", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::light();
                    set_scene_query(s, "next week", true);
                }),
                ("graphite", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::graphite();
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("adventure", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::adventure();
                    set_scene_query(s, "(12*7)+15%", false);
                }),
                ("actions", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    let seeded = apps::seeded_query_apps(&s.root_apps);
                    s.apply_items(seeded);
                    set_scene_query(s, "saf", false);
                    s.action_panel.open = true;
                    s.action_panel.query.clear();
                    s.action_panel.query.focused = true;
                    s.action_panel.picked = 0;
                }),
                ("system", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    set_scene_query(s, "system", false);
                }),
                ("theme-search", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    set_scene_query(s, "theme", false);
                }),
                ("clipboard", |s| {
                    load_clipboard_scene(s, ThemeRef::tokyo_night(), 0);
                }),
                ("clipboard-light", |s| {
                    load_clipboard_scene(s, ThemeRef::light(), 2);
                }),
                ("clipboard-zoom-image", |s| {
                    load_clipboard_scene(s, ThemeRef::tokyo_night(), 2);
                    s.clip_zoom = true;
                }),
                ("clipboard-zoom-text", |s| {
                    load_clipboard_scene(s, ThemeRef::tokyo_night(), 0);
                    s.clip_zoom = true;
                }),
                ("snippets", |s| {
                    load_snippets_scene(s, ThemeRef::tokyo_night(), 0, false);
                }),
                ("snippets-light", |s| {
                    load_snippets_scene(s, ThemeRef::light(), 2, false);
                }),
                ("snippet-edit", |s| {
                    load_snippets_scene(s, ThemeRef::tokyo_night(), 0, true);
                }),
                ("notes-search", |s| {
                    notes_view::load_notes_search_scene(s, ThemeRef::tokyo_night(), "");
                }),
                ("notes-search-query", |s| {
                    notes_view::load_notes_search_scene(s, ThemeRef::tokyo_night(), "launch");
                }),
                ("quicklinks", |s| {
                    quicklinks_view::load_browse_scene(s, ThemeRef::tokyo_night());
                }),
                ("quicklink-prompt", quicklinks_view::load_prompt_scene),
                ("quicklink-edit", quicklinks_view::load_edit_scene),
                ("websearch", |s| {
                    quicklinks_view::load_websearch_scene(s, "!gh rune");
                }),
                ("websearch-fallback", |s| {
                    quicklinks_view::load_websearch_scene(s, "rust borrow checker");
                }),
                ("caffeinate-on", caffeinate_view::load_caffeinate_on_scene),
                (
                    "caffeinate-durations",
                    caffeinate_view::load_caffeinate_durations_scene,
                ),
                ("kill-process", process_view::load_kill_process_scene),
                ("system-monitor", process_view::load_system_monitor_scene),
                ("open-ports", ports_view::load_ports_scene),
                ("displays", displays_view::load_displays_scene),
                #[cfg(target_os = "macos")]
                ("spaces", spaces_view::load_spaces_scene),
                #[cfg(target_os = "macos")]
                ("spaces-filtered", spaces_view::load_spaces_filtered_scene),
                #[cfg(target_os = "macos")]
                ("spaces-off", spaces_view::load_spaces_off_scene),
                #[cfg(target_os = "macos")]
                ("spaces-arrange", spaces_view::load_spaces_arrange_scene),
                ("dictionary", dictionary_view::load_dictionary_scene),
                ("define", |s| {
                    // Answer-card preview (not the full Dictionary screen).
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    launch_search::dictionary::set_lookup(Some(dictionary_view::sample_lookup));
                    set_scene_query(s, "define ephemeral", false);
                }),
                ("currency-off", |s| {
                    s.mode = LauncherMode::Root;
                    launch_search::currency::set_enabled(false);
                    s.prefs.currency_conversion = false;
                    set_scene_query(s, "100 usd to eur", true);
                }),
                ("define-typo", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    launch_search::dictionary::set_lookup(Some(dictionary_view::sample_lookup));
                    launch_search::dictionary::set_words(Some(dictionary_view::sample_words));
                    set_scene_query(s, "define ephemral", false);
                }),
                (
                    "dictionary-typo",
                    dictionary_view::load_dictionary_typo_scene,
                ),
                ("schedule", schedule_view::load_schedule_scene),
                ("sleep", sleep_view::load_sleep_scene),
                ("sleep-timer", |s| {
                    sleep_view::load_sleep_scene(s);
                    s.set_sleep_timer(s.bedtime.fixed_now.unwrap_or(0) + 40 * 60);
                }),
                ("sleep-timer-query", |s| {
                    sleep_view::load_sleep_scene(s);
                    s.mode = LauncherMode::Root;
                    set_scene_query(s, "sleep in 45m", false);
                }),
                ("emoji", emoji_view::load_emoji_scene),
                ("calc-history", calc_history_view::load_calc_history_scene),
                ("emoji-search", emoji_view::load_emoji_search_scene),
                ("root-ai-hint", |s| {
                    s.mode = LauncherMode::Root;
                    s.prefs.theme = ThemeRef::tokyo_night();
                    s.prefs.ai.enabled = true;
                    set_scene_query(s, "What is Launch Quick AI?", false);
                    s.answer = None;
                }),
                ("quick-ai", ai_view::load_ai_chat_scene),
                ("quick-ai-error", ai_view::load_ai_error_scene),
                ("quick-ai-markdown", ai_view::load_ai_markdown_scene),
                ("quick-ai-streaming", ai_view::load_ai_streaming_scene),
                ("quick-ai-clipboard", ai_view::load_ai_clipboard_scene),
                (
                    "quick-ai-clipboard-turn",
                    ai_view::load_ai_clipboard_turn_scene,
                ),
                ("quick-ai-history", ai_view::load_ai_history_scene),
                (
                    "quick-ai-history-pinned-empty",
                    ai_view::load_ai_history_pinned_empty_scene,
                ),
                #[cfg(target_os = "linux")]
                ("hypr-windows", hypr_view::load_windows_scene),
                #[cfg(target_os = "linux")]
                ("hypr-binds", hypr_view::load_binds_scene),
                ("stress", |s| {
                    s.mode = LauncherMode::Root;
                    s.fixed_now = None;
                    s.query.clear();
                    s.query.focused = true;
                    s.apply_items(apps::stress_apps(10_000));
                }),
            ],
            ..AppSpec::new(
                "Launch",
                (
                    launch_core::clamp_launcher_width(initial_prefs.launcher_width) as f32,
                    LAUNCHER_HEIGHT,
                ),
                || unreachable!(),
                launcher_view,
            )
        };

        let mut launcher_app = App::new(launcher_spec)
            .windowless()
            .keep_running()
            .on_quit_request(quit_guard::on_quit_request)
            .gpu_memory_policy(GpuMemoryPolicy::MemoryUsage);
        let notch_link = notch_host::NotchLink::new(initial_prefs.notch.clone());

        let notes_app = notes_view::build_notes_app();
        let notes_handle = notes_app.handle();
        let notes_link = notes_view::NotesLink {
            store: Arc::clone(&note_store),
            handle: notes_handle.clone(),
            shortcut_id: Arc::clone(&notes_shortcut_id),
        };
        let launcher_handle = launcher_app.handle();
        let settings_handle = settings_app.handle();
        if !headless && notch_host::supported() {
            notch_host::install(
                &mut launcher_app,
                &notch_link,
                &initial_prefs,
                &data_dir,
                notch_commands(launcher_handle.clone()),
            );
        }
        let l_for_s = launcher_handle.clone();
        let s_for_l = settings_handle.clone();
        let l_for_l = launcher_handle.clone();
        let s_dir = data_dir.clone();
        let n_dir = data_dir.clone();
        let l_dir = data_dir;
        let s_clip_store = Arc::clone(&clipboard_store);
        let clipboard_store_for_notch = Arc::clone(&clipboard_store);
        let l_clip_store = clipboard_store;
        let s_clip_rev = Arc::clone(&clipboard_revision);
        let l_clip_rev = clipboard_revision;
        let s_snip_store = Arc::clone(&snippet_store);
        let l_snip_store = snippet_store;
        let l_snip_rev = snippet_revision;
        let s_reg = Arc::clone(&shortcut_registry);
        let l_reg = shortcut_registry;
        let l_tray_slot = Arc::clone(&tray_holder);
        let s_prefs = initial_prefs.clone();
        let l_prefs = initial_prefs.clone();
        let s_notes = notes_link.clone();
        let l_notes = notes_link.clone();
        let s_ql = ql_link.clone();
        let l_ql = ql_link.clone();
        let s_ai_store = Arc::clone(&ai_store);
        let l_ai_store = ai_store;
        let s_ai_rev = Arc::clone(&ai_revision);
        let l_ai_rev = ai_revision;
        let s_caff = caffeine.clone();
        let l_caff = caffeine.clone();
        let s_notch = notch_link.clone();
        let l_notch = notch_link.clone();
        let n_prefs = initial_prefs.clone();
        let n_store = Arc::clone(&note_store);
        let n_window = Arc::clone(&notes_window);
        let n_handle = notes_handle.clone();
        #[cfg(target_os = "linux")]
        let ev_notes = notes_handle.clone();
        let n_settings = settings_handle.clone();

        let s_ai_ui = if !headless {
            settings::AiSettingsUi::from_disk(&s_prefs.ai, &s_dir)
        } else {
            settings::AiSettingsUi::default()
        };

        let settings_app = settings_app
            .init(move || SettingsState {
                app_count,
                discovery_ms,
                launcher: l_for_s,
                launcher_recorder: ShortcutRecorderModel::from_accel(&s_prefs.launcher_shortcut),
                clipboard_recorder: ShortcutRecorderModel::from_accel(&s_prefs.clipboard_shortcut),
                snippets_recorder: ShortcutRecorderModel::from_accel(&s_prefs.snippets_shortcut),
                caffeinate_recorder: ShortcutRecorderModel::from_accel(
                    &s_prefs.caffeinate_shortcut,
                ),
                caffeine: s_caff,
                notch: s_notch,
                notch_recorder: ShortcutRecorderModel::from_accel(&s_prefs.notch.shortcut),
                prefs: s_prefs,
                data_dir: s_dir,
                persist_prefs,
                theme_cache: RefCell::new(ThemeCache::default()),
                ui: SettingsUiState::default(),
                notes_recorder: ShortcutRecorderModel::from_accel(&s_notes.settings().shortcut),
                notes: Some(s_notes),
                quicklinks: s_ql,
                ql_ui: settings::QuicklinksSettingsUi::default(),
                ai_ui: s_ai_ui,
                ai_store: s_ai_store,
                ai_revision: s_ai_rev,
                clipboard_store: s_clip_store,
                clipboard_revision: s_clip_rev,
                snippet_store: s_snip_store,
                shortcut_registry: s_reg,
                expansion_status: ExpansionStatus::IdleNoKeywords,
                post_access_granted: paste_access(),
                input_access_granted: keystroke_access(),
            })
            .on_focus(|st, focused, _| {
                if focused && !cfg!(test) && !rune::is_headless() {
                    st.refresh_permissions();
                }
            });

        let launcher_app = launcher_app
            .init(move || {
                let mut launcher = Launcher::new(
                    root_items,
                    l_for_l,
                    s_for_l,
                    l_prefs,
                    l_dir,
                    persist_prefs,
                    l_clip_store,
                    l_clip_rev,
                    l_snip_store,
                    l_snip_rev,
                    l_reg,
                    l_tray_slot,
                    l_notes,
                    l_ql,
                    l_caff,
                    l_ai_store,
                    l_ai_rev,
                );
                launcher.notch = l_notch;
                launcher
            })
            .on_focus(|s, focused, tx| {
                s.keyword_expander.set_suppressed(focused);
                if focused {
                    s.close_focus_policy = CloseFocusPolicy::LeaveFocus;
                    s.refresh_active_app_if_external();
                    s.close_after_drag = false;
                    s.recheck_theme_on_show();
                    s.apply_desktop_look(tx);
                    #[cfg(target_os = "linux")]
                    s.save_clipboard_on_open(tx);
                    if !cfg!(test)
                        && !rune::is_headless()
                        && s.prefs.snippets_expansion_enabled
                        && !s.keyword_expander.is_running()
                    {
                        s.sync_keyword_expander();
                    }
                } else {
                    s.on_focus_lost(tx);
                }
            })
            .on_close(|s, _| {
                #[cfg(target_os = "linux")]
                keep_focus::release();
                s.on_launcher_closed();
            });
        #[cfg(target_os = "linux")]
        let launcher_app = launcher_app.on_display_close(keep_focus::disconnect);

        let launcher_opts = if cfg!(target_os = "macos") {
            WindowOptions::launcher_panel()
                .macos(|m| m.corner_radius(12.0).accepts_first_mouse(true))
        } else if cfg!(target_os = "windows") {
            // A topmost tool window: off the taskbar and Alt-Tab, but it still takes keyboard
            // focus when shown (no `no_activate`), so typing and dismiss-on-blur work.
            WindowOptions {
                visible: false,
                borderless: true,
                transparent: true,
                resizable: false,
                always_on_top: true,
                min_size: Some((360.0, 56.0)),
                ..Default::default()
            }
            .windows(
                rune::WindowsWindowOptions::default()
                    .tool_window(true)
                    .undecorated_shadow(false),
            )
        } else {
            WindowOptions {
                visible: false,
                borderless: true,
                transparent: true,
                resizable: false,
                min_size: Some((360.0, 56.0)),
                ..Default::default()
            }
            .into()
        };

        if !headless {
            if initial_prefs.show_menu_bar
                && let Some(tray) = create_tray(
                    launcher_handle.clone(),
                    settings_handle.clone(),
                    &initial_prefs,
                    caffeine.clone(),
                )
                && let Ok(mut guard) = tray_holder.lock()
            {
                *guard = Some(tray);
            }

            launcher_handle.update(|s, _| {
                s.register_startup_shortcuts();
            });
            #[cfg(target_os = "macos")]
            {
                let space_handle = launcher_handle.clone();
                if let Some(observer) = launch_macos_ffi::on_active_space_change(move || {
                    space_handle.update(|s, tx| s.on_active_space_changed(tx));
                }) {
                    LAUNCHER_OBSERVERS.with(|o| o.borrow_mut().push(observer));
                }
            }
            #[cfg(target_os = "windows")]
            {
                use launch_macos_ffi::single_instance::InstanceCommand;
                let run_win_cmd = move |handle: &AppHandle<Launcher>, command: InstanceCommand| {
                    handle.update(move |s, tx| match command {
                        InstanceCommand::Show => {
                            if !s.me.is_visible() {
                                s.capture_active_app();
                                s.prepare_reopen_at(Instant::now(), Some(tx));
                                s.place_launcher();
                            }
                            s.open_me(tx);
                        }
                        InstanceCommand::Toggle => toggle_launcher(s, tx),
                        InstanceCommand::Clipboard => open_clipboard_launcher(s, tx),
                        InstanceCommand::Snippets => open_snippets_launcher(s, tx),
                        InstanceCommand::Panel => s.notch.toggle_panel(),
                    });
                };
                if let Some(lock) = win_instance_lock {
                    let ipc_handle = launcher_handle.clone();
                    let guard = lock.listen(move |command| {
                        run_win_cmd(&ipc_handle, command);
                    });
                    if let Ok(mut slot) = win_instance_holder.lock() {
                        *slot = guard;
                    }
                }
                if let Some(command) = win_startup_command {
                    run_win_cmd(&launcher_handle, command);
                } else if !win_startup_background {
                    run_win_cmd(&launcher_handle, InstanceCommand::Show);
                }
            }
            #[cfg(target_os = "linux")]
            {
                let ipc_handle = launcher_handle.clone();
                let run = move |command, token: Option<String>| {
                    ipc_handle.update(move |s, tx| {
                        s.pending_activation = token;
                        match command {
                            single_instance::Command::Toggle => toggle_launcher(s, tx),
                            single_instance::Command::Clipboard => open_clipboard_launcher(s, tx),
                            single_instance::Command::Snippets => open_snippets_launcher(s, tx),
                            single_instance::Command::Panel => s.notch.toggle_panel(),
                        }
                        // A token is good for one show; a toggle that hid the launcher drops it.
                        s.pending_activation = None;
                    });
                };
                if let Some(command) = startup_command {
                    run(command, single_instance::own_activation_token());
                }
                if let Err(err) = single_instance::listen(&ipc_socket, run) {
                    eprintln!("launch: `launch --toggle` unavailable: {err}");
                }
                let err_count = hyprland::config::errors().len();
                if err_count > 0 {
                    launcher_handle.update(move |s, _| {
                        if s.hypr_config_errors != err_count {
                            s.hypr_config_errors = err_count;
                            s.refresh_items_from_prefs();
                        }
                    });
                }
                let ev_launcher = launcher_handle.clone();
                let ev_notch = notch_link.clone();
                let ev_settings = settings_handle.clone();
                let ev_notes = ev_notes.clone();
                let events = hyprland::events::listen(move |topic| {
                    use hyprland::events::Topic;
                    match topic {
                        Topic::Config => {
                            let errors = hyprland::config::errors().len();
                            ev_launcher.update(move |s, tx| {
                                s.invalidate_hypr_show_cache();
                                s.theme_cache.borrow_mut().invalidate();
                                s.recheck_theme_on_show();
                                s.apply_desktop_look(tx);
                                if s.hypr_config_errors != errors {
                                    s.hypr_config_errors = errors;
                                    s.refresh_items_from_prefs();
                                }
                                if s.poll_hypr() {
                                    tx.instant();
                                }
                            });
                            // Settings and Notes stay open across a theme switch.
                            ev_settings.update(|s, _| s.theme_cache.borrow_mut().invalidate());
                            ev_notes.update(|s, _| s.theme_cache.borrow_mut().invalidate());
                            ev_notch.on_hypr_config_reloaded();
                        }
                        Topic::Monitors => {
                            ev_notch.refresh_displays();
                        }
                        Topic::Layout => {
                            ev_notch.refresh_keyboard_layout();
                            ev_launcher.update(|s, tx| {
                                if s.poll_hypr() {
                                    tx.instant();
                                }
                            });
                        }
                        Topic::Windows | Topic::Workspaces => {
                            ev_launcher.update(|s, tx| {
                                if s.poll_hypr() {
                                    tx.instant();
                                }
                            });
                        }
                    }
                });
                let ev_copy = events.clone();
                launcher_handle.update(move |s, _| {
                    s.hypr_events = ev_copy;
                });
                notch_link.set_hypr_events(events);
            }
            // A timed session can end on the assertion worker thread; wake the launcher so the
            // root rows, tray menu and Settings pick up the new state.
            let caff_wake = launcher_handle.clone();
            caffeine.subscribe(Arc::new(move |_state| {
                caff_wake.update(|s, _| {
                    if s.caffeine.revision() != s.seen_caffeine_revision {
                        s.seen_caffeine_revision = s.caffeine.revision();
                        s.refresh_items_from_prefs();
                        s.on_caffeinate_changed();
                    }
                });
            }));
            // Virtual notch: Caffeinate status, last copied and tile hotkeys (its panel hotkey is
            // registered alongside Notes and Launcher once Rune attaches every host).
            let caff_notch = notch_link.clone();
            caffeine.subscribe(Arc::new(move |state| {
                caff_notch.set_caffeinate(notch_snapshot(state));
            }));
            notch_link.set_caffeinate(notch_snapshot(&caffeine.state()));
            notch_link.set_last_copied(newest_clip_preview(&clipboard_store_for_notch));
            notch_link.set_tile_hotkeys(notch_tile_hotkeys(&initial_prefs, &notes_link));
            notch_link.set_theme_prefs(&initial_prefs);
            // Sleep Schedule: one timer thread wakes the launcher to warn and run routines.
            let bedtime_handle = launcher_handle.clone();
            launcher_handle.update(move |s, _| s.install_bedtime_timer(bedtime_handle));
        }

        let window_slot = launcher_handle.clone();
        let windows: Vec<AnyWindowSpec> = vec![
            WindowSpec::from_app("launcher", launcher_app)
                .configured_options(launcher_opts)
                .on_created(move |window| window_slot.update(|s, _| s.window = Some(window)))
                .into(),
            WindowSpec::from_app("settings", settings_app).into(),
            notes_view::notes_window_spec(
                notes_app.init(move || {
                    notes_view::NotesState::new(
                        n_handle,
                        n_store,
                        Arc::clone(&n_window),
                        Some(n_settings),
                        n_prefs,
                        n_dir,
                        persist_prefs,
                    )
                }),
                &note_store,
                notes_window,
            ),
        ];
        let mut windows = windows;
        if headless {
            // `--window notch --scene notch-*`: overlays don't draw headless, so the notch view
            // is previewed in an ordinary window over a fake menu bar.
            windows.push(WindowSpec::from_app("notch", notch::build_preview_app()).into());
        }
        windows
    });

    #[cfg(target_os = "windows")]
    if let Ok(mut guard) = win_instance_slot.lock() {
        drop(guard.take());
    }
    if let Ok(mut guard) = tray_slot.lock() {
        drop(guard.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::{CommandPref, ItemKind, TimeFormat, WeekStart};
    use rune::accesskit::Role;
    use rune::{Env, Mods, PhysicalInput, PhysicalKeyCode, Runtime, Shell};
    use std::time::Duration;

    fn test_launcher_with_dirs(
        items: Vec<SearchItem>,
        query_text: &str,
        snippet_dir: Option<PathBuf>,
    ) -> Launcher {
        let l_app = App::new(AppSpec::<Launcher>::new(
            "Launch",
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            || unreachable!(),
            launcher_view,
        ));
        let s_app = App::new(AppSpec::<SettingsState>::new(
            "Launch Settings",
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            || unreachable!(),
            settings_view,
        ));
        let clip_store = Arc::new(Mutex::new(ClipboardStore::in_memory(
            launch_clipboard::sample_items(None),
            None,
            ClipboardConfig::default(),
        )));
        let clip_rev = Arc::new(AtomicU64::new(1));
        let snip_store = Arc::new(Mutex::new(match snippet_dir {
            Some(dir) => SnippetStore::open(dir),
            None => SnippetStore::in_memory(sample_snippets()),
        }));
        let snip_rev = Arc::new(AtomicU64::new(1));
        let reg = Arc::new(Mutex::new(ShortcutRegistry::default()));
        let tray = Arc::new(Mutex::new(None));
        let mut state = Launcher::new(
            items,
            l_app.handle(),
            s_app.handle(),
            UserPrefs::default(),
            PathBuf::new(),
            false,
            clip_store,
            clip_rev,
            snip_store,
            snip_rev,
            reg,
            tray,
            notes_view::detached_link(launch_notes::sample_notes()),
            QuicklinksLink::new(QuicklinkStore::in_memory(
                launch_quicklinks::sample_quicklinks(),
            )),
            CaffeinateLink::in_memory(),
            Arc::new(Mutex::new(AiConversationStore::in_memory(Vec::new()))),
            Arc::new(AtomicU64::new(1)),
        );
        state.fixed_now = Some(scene_fixed_now());
        state.query = TextEdit::new(query_text);
        state.query.focused = true;
        state.recompute_filter_sync();
        state
    }

    fn test_launcher(items: Vec<SearchItem>, query_text: &str) -> Launcher {
        test_launcher_with_dirs(items, query_text, None)
    }

    #[test]
    fn filter_ranks_safari_first() {
        let items = apps::seeded_query_apps(&[]);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let matches = apps::filter_items(&mut matcher, &items, "saf");
        assert!(!matches.is_empty(), "expected at least one match for 'saf'");
        assert_eq!(items[matches[0]].title, "Safari");
    }

    #[test]
    fn calc_card_renders_and_copies_on_enter() {
        let state = test_launcher(apps::sample_apps(), "(12*7)+15%");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        let tree = rt.accessibility_tree();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.role() == Role::ListBoxOption && n.label() == Some("MATH: 96.6")
            }),
            "expected calculator AnswerCard option in accessibility tree"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(board.text().as_deref().map(String::as_str), Some("96.6"));
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn calc_copy_records_history_and_history_screen_reuses_it() {
        let state = test_launcher(apps::sample_apps(), "(12*7)+15%");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        let entries = rt.state.calc.history.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].question, "(12*7)+15%");
        assert_eq!(entries[0].copy, "96.6");

        // Tab in Calculator History puts the expression back in the search field.
        rt.update(|s, tx| s.enter_calc_history_mode(Some(tx)));
        rt.frame(0.032);
        assert_eq!(rt.state.mode, LauncherMode::CalcHistory);
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.048);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_eq!(rt.state.query.text, "(12*7)+15%");
        assert!(rt.state.answer.is_some(), "calculator card shows again");

        // Tab on the card continues from the answer.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert_eq!(rt.state.query.text, "96.6");

        // ⌘Y opens the history; ↵ copies the answer.
        board.set_text("");
        rt.key(KeyEvent {
            key: Key::Command('y'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.08);
        assert_eq!(rt.state.mode, LauncherMode::CalcHistory);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.096);
        assert_eq!(board.text().as_deref().map(String::as_str), Some("96.6"));
    }

    #[test]
    fn switching_desktops_leaves_a_hidden_launcher_alone() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert!(!rt.state.me.is_visible());
        rt.update(|s, _| s.last_active_app_pid = Some(4242));
        rt.update(|s, tx| s.on_active_space_changed(tx));
        rt.frame(0.016);
        assert_eq!(rt.state.last_active_app_pid, Some(4242));
        assert_eq!(rt.shell_request, None);
        // That app may live on the old desktop: closing must not bring it back.
        assert_eq!(rt.state.space_stale_pid, Some(4242));
    }

    #[test]
    fn calendar_card_exposes_a11y_and_navigates_to_apps() {
        let mut items = apps::sample_apps();
        items.push(SearchItem {
            id: launch_core::ItemId("custom:next".to_owned()),
            kind: ItemKind::App,
            title: "Next Week Notes".to_owned(),
            subtitle: "/Applications/Next Week Notes.app".to_owned(),
            icon: IconRef::Symbol("N"),
            keywords: vec![],
            actions: vec![Action::OpenPath(PathBuf::from(
                "/Applications/Next Week Notes.app",
            ))],
        });

        let state = test_launcher(items, "next week");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        let tree = rt.accessibility_tree();
        assert!(
            tree.nodes.iter().any(|(_, n)| {
                n.role() == Role::ListBoxOption
                    && n.label() == Some("WEEK: Nov 30, 2026 – Dec 6, 2026")
            }),
            "expected WEEK AnswerCard in accessibility tree"
        );
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.picked, 1);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some("2026-11-30")
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn stress_10k_filter_and_frame_budget() {
        let items = apps::stress_apps(10_000);
        let mut matcher = Matcher::new(Config::DEFAULT);
        let started = Instant::now();
        let matches = apps::filter_items(&mut matcher, &items, "app 999");
        let filter_ms = started.elapsed().as_secs_f64() * 1000.0;
        println!(
            "stress 10k filter('app 999') = {:.3} ms ({} hits)",
            filter_ms,
            matches.len()
        );
        assert!(
            filter_ms < 10.0,
            "10k filter took {filter_ms:.3} ms (>= 10 ms)"
        );
        assert!(!matches.is_empty());

        let state = test_launcher(items, "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        let frame_start = Instant::now();
        rt.frame(0.0);
        let first_frame_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        let second_start = Instant::now();
        rt.frame(0.016);
        let second_frame_ms = second_start.elapsed().as_secs_f64() * 1000.0;
        let element_count = rt.elements().len();
        println!(
            "stress 10k frame0={first_frame_ms:.3}ms frame1={second_frame_ms:.3}ms mounted_elements={element_count}"
        );
        assert!(
            element_count < 200,
            "expected virtual_rows to mount only visible rows, got {element_count} elements"
        );
    }

    #[test]
    fn keyboard_navigation_wraps_and_escapes() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.picked, 1);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.picked, 0);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        rt.frame(0.048);
        assert_eq!(rt.state.picked, apps::sample_apps().len() - 1);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn theme_command_switches_theme_and_cycles_with_shortcut() {
        let state = test_launcher(apps::sample_apps(), "adventure");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);

        // Tokyo Night on macOS, the Desktop theme on Linux.
        assert_eq!(rt.state.prefs.theme, UserPrefs::default().theme);
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Theme: Adventure"),
            "expected 'adventure' query to select Theme: Adventure"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.prefs.theme, ThemeRef::adventure());
        assert_eq!(rt.shell_request, None);
        assert!(rt.state.query.text.is_empty());

        rt.key(KeyEvent {
            key: Key::Command('t'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.032);
        assert_eq!(rt.state.prefs.theme, ThemeRef::graphite());

        let temp_dir =
            std::env::temp_dir().join(format!("launch-app-theme-{}", std::process::id()));
        let l_app = App::new(AppSpec::<Launcher>::new(
            "Launch",
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            || unreachable!(),
            launcher_view,
        ));
        let prefs = UserPrefs::default();
        let settings_state = SettingsState {
            app_count: 6,
            discovery_ms: 0.4,
            launcher: l_app.handle(),
            launcher_recorder: ShortcutRecorderModel::from_accel(&prefs.launcher_shortcut),
            clipboard_recorder: ShortcutRecorderModel::from_accel(&prefs.clipboard_shortcut),
            snippets_recorder: ShortcutRecorderModel::from_accel(&prefs.snippets_shortcut),
            caffeinate_recorder: ShortcutRecorderModel::from_accel(&prefs.caffeinate_shortcut),
            caffeine: CaffeinateLink::in_memory(),
            notch: notch_host::NotchLink::default(),
            notch_recorder: ShortcutRecorderModel::from_accel(&prefs.notch.shortcut),
            prefs,
            data_dir: temp_dir.clone(),
            persist_prefs: true,
            theme_cache: RefCell::new(ThemeCache::default()),
            ui: SettingsUiState::default(),
            notes: None,
            notes_recorder: ShortcutRecorderModel::default(),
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
            quicklinks: QuicklinksLink::new(QuicklinkStore::in_memory(
                launch_quicklinks::sample_quicklinks(),
            )),
            ql_ui: settings::QuicklinksSettingsUi::default(),
            ai_store: Arc::new(Mutex::new(AiConversationStore::in_memory(Vec::new()))),
            ai_revision: Arc::new(AtomicU64::new(1)),
            ai_ui: settings::AiSettingsUi::default(),
        };
        let mut s_rt = Runtime::new(
            settings_state,
            settings_view,
            (SETTINGS_WIDTH, SETTINGS_HEIGHT),
            Env::new(true, 2.0),
        );
        s_rt.frame(0.0);
        assert!(
            s_rt.accessibility_action("settings-nav-themes", rune::accesskit::Action::Click, None),
            "expected Themes sidebar button accessibility click to fire"
        );
        s_rt.frame(0.008);
        let s_tree = s_rt.accessibility_tree();
        assert!(
            s_tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Button && n.label() == Some("Light")),
            "expected Light theme button in Settings accessibility tree"
        );
        assert!(
            s_rt.accessibility_action("theme-light", rune::accesskit::Action::Click, None),
            "expected Light theme button accessibility click to fire"
        );
        s_rt.frame(0.016);
        assert_eq!(s_rt.state.prefs.theme, ThemeRef::light());
        assert_eq!(load_prefs(&temp_dir).theme, ThemeRef::light());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn action_panel_opens_filters_executes_and_escapes() {
        let state = test_launcher(apps::seeded_query_apps(&[]), "saf");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        assert!(!rt.state.is_action_panel_open());
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Safari"),
            "expected 'saf' query to pick Safari"
        );

        // Open action panel via Cmd+K
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert!(rt.state.is_action_panel_open());
        assert!(
            rt.presented("action-panel-row-0")
                .is_some_and(|(rect, _)| rect[3] >= 30.0),
            "expected action panel rows to lay out with non-zero height"
        );

        // Escape closes action panel without closing launcher window
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert!(!rt.state.is_action_panel_open());
        assert_eq!(rt.shell_request, None);

        // Re-open with Cmd+K, filter to "Copy Path", and execute with Enter
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert!(rt.state.is_action_panel_open());

        rt.key(KeyEvent {
            key: Key::Text("Copy Path".into()),
            mods: Mods::default(),
        });
        rt.frame(0.064);
        assert_eq!(rt.state.action_panel.query.text, "Copy Path");
        let (_, filtered) = filtered_panel_actions(&rt.state);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].label, "Copy Path");

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.080);
        assert!(!rt.state.is_action_panel_open());
        assert!(
            board
                .text()
                .as_deref()
                .is_some_and(|text| text.ends_with("Safari.app")),
            "expected Copy Path action to copy Safari.app path, got {:?}",
            board.text()
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn clipboard_view_filters_pins_deletes_and_copies() {
        let state = test_launcher(apps::sample_apps(), "clipboard");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|item| item.title == "Clipboard History"),
            "expected 'clipboard' query to select Clipboard History command"
        );

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        assert_eq!(rt.shell_request, None);
        assert_eq!(rt.state.clipboard_filtered.len(), 5);

        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.clipboard_filter, ClipboardFilter::Pinned);
        assert_eq!(rt.state.clipboard_filtered.len(), 1);

        for i in 0..5 {
            rt.key(KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            });
            rt.frame(0.048 + (i as f64) * 0.016);
        }
        assert_eq!(rt.state.clipboard_filter, ClipboardFilter::All);
        assert_eq!(rt.state.clipboard_filtered.len(), 5);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        rt.frame(0.14);
        assert_eq!(
            rt.state.selected_clipboard_item().map(|i| i.kind),
            Some(ClipboardKind::Link)
        );
        rt.key(KeyEvent {
            key: Key::Command('p'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.16);
        assert!(
            rt.state.selected_clipboard_item().is_some_and(|i| i.pinned),
            "expected Cmd+P to pin the selected link item"
        );

        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.18);
        assert_eq!(rt.state.clipboard_filtered.len(), 4);

        let expected_first = rt.state.selected_clipboard_item().unwrap().content;
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.20);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some(expected_first.as_str())
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));

        rt.shell_request = None;
        rt.update(|s, tx| s.enter_clipboard_mode(Some(tx)));
        rt.frame(0.22);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.24);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_eq!(rt.shell_request, None);

        rt.key(KeyEvent {
            key: Key::Command('v'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.26);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        rt.key(KeyEvent {
            key: Key::Command('2'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.28);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn snippets_view_create_edit_filter_and_run_with_arguments() {
        let dir = std::env::temp_dir().join(format!("launch-app-snips-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = test_launcher_with_dirs(apps::sample_apps(), "", Some(dir.clone()));
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        // Open Snippets via Cmd+Shift+S
        rt.key(KeyEvent {
            key: Key::Command('s'),
            mods: Mods {
                cmd: true,
                shift: true,
                ..Mods::default()
            },
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Snippets);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));

        // Open New Snippet editor via Cmd+N
        rt.key(KeyEvent {
            key: Key::Command('n'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.032);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Edit(_)));

        // Populate fields & save via Cmd+S
        rt.update(|s, _| {
            if let SnippetSubview::Edit(ed) = &mut s.snippet_subview {
                ed.title.text = "Hello Greeting".to_owned();
                ed.keyword.text = ";hello".to_owned();
                ed.tags.text = "greeting, team".to_owned();
                ed.content.text = "Hello {argument name=\"who\" default=\"World\"}!".to_owned();
                ed.shortcut.shortcut = "alt+shift+h".parse().ok();
            }
        });
        rt.frame(0.048);
        rt.key(KeyEvent {
            key: Key::Command('s'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.064);

        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));
        let persisted = SnippetStore::open(dir.clone());
        assert_eq!(persisted.items().len(), 1);
        assert_eq!(persisted.items()[0].keyword, ";hello");
        assert_eq!(
            persisted.items()[0].shortcut.as_deref(),
            Some("alt+shift+h")
        );

        // Also test finding the snippet in Root search by keyword `;hello`.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.08);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        rt.update(|s, _| {
            s.query.text = ";hello".to_owned();
            s.recompute_filter_sync();
        });
        rt.frame(0.096);
        assert!(
            rt.state
                .picked_app_item()
                .is_some_and(|i| i.title == "Hello Greeting"),
            "expected ';hello' in Root search to match Hello Greeting snippet"
        );

        // Press Enter -> opens PromptArgs subview with default "World"
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.112);
        assert_eq!(rt.state.mode, LauncherMode::Snippets);
        assert!(matches!(
            rt.state.snippet_subview,
            SnippetSubview::PromptArgs(_)
        ));

        // Replace argument with "Launch" and press Enter -> copies resolved string!
        rt.update(|s, _| {
            if let SnippetSubview::PromptArgs(prompt) = &mut s.snippet_subview {
                prompt.inputs[0].text = "Launch".to_owned();
            }
        });
        rt.frame(0.128);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.144);
        assert_eq!(
            board.text().as_deref().map(String::as_str),
            Some("Hello Launch!")
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shortcut_recorder_state_captures_validates_clears_and_cancels() {
        let key_ev = |key: PhysicalKeyCode, mods: Mods, pressed: bool| PhysicalInput::Key {
            key,
            mods,
            consumed_mods: Mods::default(),
            pressed,
            repeat: false,
            text: None,
        };
        let mut model = ShortcutRecorderModel::from_accel("alt+space");
        assert_eq!(model.canonical(), "alt+space");

        model.begin();
        assert!(model.recording);

        // Reject unmodified key press cleanly.
        let step = model.handle_physical(&key_ev(PhysicalKeyCode::KeyA, Mods::default(), true));
        assert_eq!(step, shortcut_ui::RecorderStep::Consumed);
        assert!(model.error.is_some());
        assert!(model.recording);

        // Release KeyA (swallowed)
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::KeyA, Mods::default(), false));

        // Escape cancels recording and keeps prior chord.
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::Escape, Mods::default(), true));
        assert!(!model.recording);
        assert_eq!(model.canonical(), "alt+space");
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::Escape, Mods::default(), false));

        // Record Cmd+Shift+K.
        model.begin();
        let mods = Mods {
            cmd: true,
            shift: true,
            ..Mods::default()
        };
        let proposed = model.handle_physical(&key_ev(PhysicalKeyCode::KeyK, mods, true));
        let shortcut = match proposed {
            shortcut_ui::RecorderStep::Propose(Some(sc)) => sc,
            other => panic!("expected Propose(Some(_)), got {other:?}"),
        };
        // Rune's Cmd is Super on macOS and Ctrl elsewhere.
        let expected = if cfg!(target_os = "macos") {
            "shift+super+k"
        } else {
            "ctrl+shift+k"
        };
        assert_eq!(shortcut.to_string(), expected);
        model.finish(Some(shortcut), Ok(()));
        assert_eq!(model.canonical(), expected);
        assert!(!model.recording);

        // Release KeyK, then Backspace clears.
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::KeyK, mods, false));
        model.begin();
        let clear =
            model.handle_physical(&key_ev(PhysicalKeyCode::Backspace, Mods::default(), true));
        assert_eq!(clear, shortcut_ui::RecorderStep::Propose(None));
        model.finish(None, Ok(()));
        assert_eq!(model.canonical(), "");
    }

    #[test]
    fn shortcut_recorder_reproposes_same_chord_for_rebind() {
        let key_ev = |key: PhysicalKeyCode, mods: Mods, pressed: bool| PhysicalInput::Key {
            key,
            mods,
            consumed_mods: Mods::default(),
            pressed,
            repeat: false,
            text: None,
        };
        let ctrl_shift = Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        };

        let mut model = ShortcutRecorderModel::from_accel("ctrl+shift+n");
        assert_eq!(model.canonical(), "ctrl+shift+n");
        assert!(!model.unregistered);

        model.begin();
        let step = model.handle_physical(&key_ev(PhysicalKeyCode::KeyN, ctrl_shift, true));
        let sc = match step {
            shortcut_ui::RecorderStep::Propose(Some(sc)) => sc,
            other => panic!("expected Propose(Some(_)), got {other:?}"),
        };
        assert_eq!(sc.to_string(), "ctrl+shift+n");
        let _ = model.handle_physical(&key_ev(PhysicalKeyCode::KeyN, ctrl_shift, false));

        model.finish(Some(sc.clone()), Err("conflict".to_owned()));
        assert_eq!(model.error.as_deref(), Some("conflict"));
        assert_eq!(model.refused.as_ref(), Some(&sc));
        assert!(model.recording);

        model.finish(Some(sc), Ok(()));
        assert!(model.error.is_none());
        assert!(model.refused.is_none());
        assert!(!model.recording);
        assert!(!model.unregistered);
        assert_eq!(model.canonical(), "ctrl+shift+n");

        model.unregistered = true;
        model.begin();
        let step = model.handle_physical(&key_ev(PhysicalKeyCode::KeyN, ctrl_shift, true));
        let sc2 = match step {
            shortcut_ui::RecorderStep::Propose(Some(sc)) => sc,
            other => panic!("expected Propose(Some(_)), got {other:?}"),
        };
        assert_eq!(sc2.to_string(), "ctrl+shift+n");
        model.finish(Some(sc2), Ok(()));
        assert!(!model.unregistered);
    }

    #[test]
    fn app_shortcut_conflict_checks_notes_and_notch() {
        let mut launcher = test_launcher(apps::sample_apps(), "");
        let mut notes_settings = launcher.notes.settings();
        notes_settings.shortcut = "ctrl+shift+n".to_owned();
        launcher.notes.apply_settings(notes_settings);
        launcher.prefs.notch.shortcut = "ctrl+alt+p".to_owned();

        let notes_conflict = launcher
            .check_app_shortcut_conflict(&"ctrl+shift+n".parse().expect("notes chord"))
            .expect("notes shortcut conflicts");
        assert!(notes_conflict.contains("Notes"), "{notes_conflict}");

        let notch_conflict = launcher
            .check_app_shortcut_conflict(&"ctrl+alt+p".parse().expect("notch chord"))
            .expect("notch shortcut conflicts");
        assert!(notch_conflict.contains("Virtual Notch"), "{notch_conflict}");

        assert!(
            launcher
                .check_app_shortcut_conflict(&"ctrl+alt+z".parse().expect("free chord"))
                .is_none()
        );
    }

    #[test]
    fn nav_style_arrows_vs_vim() {
        let ctrl_key = |ch: &str| KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        };

        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.nav_style = NavStyle::Arrows;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.picked, 0);

        // Arrows mode ignores Ctrl+J/K/N/P.
        for (i, ch) in ["j", "n", "k", "p"].into_iter().enumerate() {
            rt.key(ctrl_key(ch));
            rt.frame(0.016 * (i + 1) as f64);
            assert_eq!(rt.state.picked, 0, "Arrows mode must ignore Ctrl+{ch}");
        }

        // Switch to Vim mode: Ctrl+J and Ctrl+N move down, Ctrl+K and Ctrl+P move up.
        rt.update(|s, _| s.prefs.nav_style = NavStyle::Vim);
        rt.frame(0.10);

        rt.key(ctrl_key("j"));
        rt.frame(0.12);
        assert_eq!(rt.state.picked, 1);

        rt.key(ctrl_key("n"));
        rt.frame(0.14);
        assert_eq!(rt.state.picked, 2);

        rt.key(ctrl_key("k"));
        rt.frame(0.16);
        assert_eq!(rt.state.picked, 1);

        rt.key(ctrl_key("p"));
        rt.frame(0.18);
        assert_eq!(rt.state.picked, 0);
    }

    #[test]
    fn minimal_style_is_dense_without_footer_or_section_header() {
        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.launcher_style = LauncherStyle::Minimal;
        state.prefs.window_mode = WindowMode::Compact;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.target_launcher_height(), 48.0);

        rt.key(KeyEvent {
            key: Key::Text("a".into()),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(rt.presented("body").is_some());
        assert!(rt.presented("footer").is_none());
        let first = rt.state.list_item(0).expect("a result").id.0.clone();
        let (rect, _) = rt.presented(&first).expect("first row presented");
        assert!(
            (rect[3] - LauncherMetrics::for_style(LauncherStyle::Minimal, 1.0).row_h).abs() < 1.5,
            "row height {}",
            rect[3]
        );
        let (header, _) = rt.presented("header").expect("header");
        assert!(
            (header[3] - 44.0).abs() < 1.5,
            "header height {}",
            header[3]
        );
    }

    #[test]
    fn compact_mode_collapses_when_empty_and_expands_on_query_or_cmd_k() {
        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.window_mode = WindowMode::Compact;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);

        assert!(is_compact_collapsed(&rt.state));
        assert_eq!(rt.state.target_launcher_height(), 58.0);
        assert!(rt.presented("body").is_none());
        assert!(rt.presented("footer").is_none());
        assert!(
            rt.presented("panel")
                .is_some_and(|(rect, _)| (rect[3] - 58.0).abs() < 1.5),
            "expected compact panel height ~58px"
        );

        // Typing a query expands to full height.
        rt.key(KeyEvent {
            key: Key::Text("saf".into()),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(!is_compact_collapsed(&rt.state));
        assert_eq!(rt.state.target_launcher_height(), LAUNCHER_HEIGHT);
        assert!(rt.presented("body").is_some());
        assert!(rt.presented("footer").is_some());

        // Clearing query collapses back.
        rt.update(|s, tx| {
            s.query.clear();
            s.recompute_filter_sync();
            s.sync_window_size(tx);
        });
        rt.frame(0.032);
        assert!(is_compact_collapsed(&rt.state));
        assert_eq!(rt.state.target_launcher_height(), 58.0);

        // Pressing Cmd+K expands to show the action panel.
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert!(rt.state.is_action_panel_open());
        assert!(!is_compact_collapsed(&rt.state));
        assert_eq!(rt.state.target_launcher_height(), LAUNCHER_HEIGHT);
        assert!(rt.presented("action-panel").is_some());
    }

    #[test]
    fn pop_to_root_respects_timeout_and_zero_never() {
        let t0 = Instant::now();
        assert!(!should_pop_to_root(
            0,
            Some(t0),
            t0 + Duration::from_secs(9_999)
        ));
        assert!(!should_pop_to_root(60, None, t0 + Duration::from_secs(120)));
        assert!(!should_pop_to_root(
            60,
            Some(t0),
            t0 + Duration::from_secs(59)
        ));
        assert!(should_pop_to_root(
            60,
            Some(t0),
            t0 + Duration::from_secs(60)
        ));
        assert!(should_pop_to_root(
            60,
            Some(t0),
            t0 + Duration::from_secs(120)
        ));

        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.pop_to_root_secs = 60;
        state.enter_clipboard_mode(None);
        state.clipboard_query = TextEdit::new("rust");
        state.last_hidden_at = Some(t0);

        // Reopen before timeout preserves clipboard mode and query.
        state.prepare_reopen_at(t0 + Duration::from_secs(30), None);
        assert_eq!(state.mode, LauncherMode::Clipboard);
        assert_eq!(state.clipboard_query.text, "rust");
        assert!(state.last_hidden_at.is_none());

        // Reopen after timeout pops back to root and clears queries.
        state.last_hidden_at = Some(t0);
        state.prepare_reopen_at(t0 + Duration::from_secs(60), None);
        assert_eq!(state.mode, LauncherMode::Root);
        assert!(state.clipboard_query.text.is_empty());
        assert!(state.query.text.is_empty());

        // Timeout 0 ("Never") preserves state indefinitely.
        state.prefs.pop_to_root_secs = 0;
        state.enter_clipboard_mode(None);
        state.clipboard_query = TextEdit::new("keep");
        state.last_hidden_at = Some(t0);
        state.prepare_reopen_at(t0 + Duration::from_secs(10_000), None);
        assert_eq!(state.mode, LauncherMode::Clipboard);
        assert_eq!(state.clipboard_query.text, "keep");
    }

    #[test]
    fn clipboard_primary_paste_swaps_enter_and_bump_on_use_toggle() {
        let mut state = test_launcher(apps::sample_apps(), "");
        state.enter_clipboard_mode(None);

        // Default: Paste on Enter, Copy on Shift+Enter.
        assert!(clipboard_paste_on_enter(&state, false));
        assert!(!clipboard_paste_on_enter(&state, true));
        let (_, actions_paste) = build_panel_actions(&state);
        assert_eq!(actions_paste[0].label, "Paste to Active App");
        assert_eq!(actions_paste[0].keycaps, &["↵"]);
        assert_eq!(actions_paste[1].label, "Copy to Clipboard");
        assert_eq!(actions_paste[1].keycaps, &["⇧", "↵"]);

        // Copy primary: Copy on Enter, Paste on Shift+Enter.
        state.prefs.clipboard_primary = ClipboardPrimaryAction::Copy;
        assert!(!clipboard_paste_on_enter(&state, false));
        assert!(clipboard_paste_on_enter(&state, true));
        let (_, actions_copy) = build_panel_actions(&state);
        assert_eq!(actions_copy[0].label, "Copy to Clipboard");
        assert_eq!(actions_copy[0].keycaps, &["↵"]);
        assert_eq!(actions_copy[1].label, "Paste to Active App");
        assert_eq!(actions_copy[1].keycaps, &["⇧", "↵"]);
        state.prefs.clipboard_primary = ClipboardPrimaryAction::Paste;

        // Test bump_on_use = false vs true.
        state.prefs.clipboard_bump_on_use = false;
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        rt.frame(0.0);

        // Pick last item (clip-005) and press Enter with bump_on_use = false.
        let last_idx = rt.state.clipboard_filtered.len() - 1;
        let target_id = {
            let store = rt
                .state
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            store.items()[rt.state.clipboard_filtered[last_idx]]
                .id
                .clone()
        };
        let rev_before = rt.state.clipboard_revision.load(Ordering::Acquire);
        rt.update(move |s, tx| {
            s.clipboard_picked = last_idx;
            copy_or_paste_clipboard_picked(s, tx, false);
        });
        rt.frame(0.016);
        assert_eq!(
            rt.state.clipboard_revision.load(Ordering::Acquire),
            rev_before,
            "bump_on_use=false must not touch clipboard item"
        );
        {
            let store = rt
                .state
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // clip-001 is pinned at index 0; clip-005 stays at end when not bumped.
            assert_eq!(
                store.items().last().map(|i| i.id.as_str()),
                Some(target_id.as_str())
            );
        }

        // Now enable bump_on_use = true and pick clip-005 again -> moves above unpinned items!
        rt.update(move |s, tx| {
            s.prefs.clipboard_bump_on_use = true;
            s.enter_clipboard_mode(Some(tx));
            s.clipboard_picked = s.clipboard_filtered.len() - 1;
            copy_or_paste_clipboard_picked(s, tx, false);
        });
        rt.frame(0.032);
        assert!(
            rt.state.clipboard_revision.load(Ordering::Acquire) > rev_before,
            "bump_on_use=true must touch clipboard item"
        );
        {
            let store = rt
                .state
                .clipboard_store
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            // Index 0 is pinned clip-001, index 1 is the most recently used unpinned item.
            assert_eq!(store.items()[1].id, target_id);
        }
    }

    #[test]
    fn answer_cards_off_suppresses_calc_and_calendar() {
        let mut state = test_launcher(apps::sample_apps(), "(12*7)+15%");
        assert!(state.answer.is_some());

        state.query = TextEdit::new("next week");
        state.recompute_filter_sync();
        assert_eq!(
            state.answer.as_ref().map(|a| a.primary.as_str()),
            Some("Nov 30, 2026 – Dec 6, 2026")
        );

        // WeekStart::Sunday & TimeFormat::H12 propagate to calendar evaluation.
        state.prefs.week_start = WeekStart::Sunday;
        state.recompute_filter_sync();
        assert_eq!(
            state.answer.as_ref().map(|a| a.primary.as_str()),
            Some("Nov 29, 2026 – Dec 5, 2026")
        );
        state.prefs.time_format = TimeFormat::H12;
        state.query = TextEdit::new("now");
        state.recompute_filter_sync();
        assert!(
            state
                .answer
                .as_ref()
                .is_some_and(|a| a.primary.starts_with("2:30 PM")),
            "expected H12 time format in answer card, got {:?}",
            state.answer.as_ref().map(|a| &a.primary)
        );

        // Disabling answer_cards suppresses both calculator and calendar cards.
        state.prefs.answer_cards = false;
        state.query = TextEdit::new("(12*7)+15%");
        state.recompute_filter_sync();
        assert!(state.answer.is_none());

        state.query = TextEdit::new("next week");
        state.recompute_filter_sync();
        assert!(state.answer.is_none());
    }

    #[test]
    fn system_settings_panes_search_open_and_pin() {
        let _ = url_open::take_requests();
        let mut state = test_launcher(apps::sample_apps(), "night shift");
        assert_eq!(state.picked_app_item().unwrap().id.0, "setting:night-shift");
        assert_eq!(root_primary_action_label(&state), "Open System Settings");
        assert_eq!(state.picked_pin_target(), Some("setting:night-shift"));

        // The app itself is still what "system settings" finds, and where Launch has a Lock
        // Screen command (not on macOS) it stays above the pane.
        for (query, id) in [
            ("system settings", "sample:System Settings"),
            ("lock screen", "system:lock-screen"),
        ] {
            if id == "system:lock-screen" && !system_cmd::supported(SystemCommand::LockScreen) {
                continue;
            }
            state.query = TextEdit::new(query);
            state.recompute_filter_sync();
            assert_eq!(state.picked_app_item().unwrap().id.0, id, "{query}");
        }

        state.query = TextEdit::new("wifi");
        state.recompute_filter_sync();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt.update(|s, tx| execute_picked(s, tx, false));
        let opened = url_open::take_requests();
        assert_eq!(opened.len(), 1);
        assert_eq!(
            opened[0].target,
            launch_quicklinks::OpenTarget::Url(
                "x-apple.systempreferences:com.apple.wifi-settings-extension".to_owned()
            )
        );
        // It now shows among the recents on the home screen.
        assert_eq!(rt.state.recents.entries[0].id, "setting:wifi");
    }

    #[test]
    fn quit_launch_requests_app_exit_from_search_and_shortcut() {
        let mut state = test_launcher(apps::sample_apps(), "");
        let id = "builtin:quit-launch";
        state.prefs.commands.entry(id.into()).or_default().alias = "bye".into();
        for query in ["quit", "exit", "quit launch", "bye"] {
            state.query = TextEdit::new(query);
            state.recompute_filter_sync();
            assert_eq!(state.picked_app_item().unwrap().id.0, id, "{query}");
        }

        assert_eq!(root_primary_action_label(&state), "Quit Launch");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.update(|s, tx| execute_picked(s, tx, false));
        assert_eq!(rt.shell_request.take(), Some(Shell::Quit));
        rt.update(|s, tx| s.trigger_command_by_shortcut(id, tx));
        assert_eq!(rt.shell_request.take(), Some(Shell::Quit));

        rt.update(|s, tx| {
            s.prefs.commands.get_mut(id).unwrap().enabled = false;
            s.refresh_items_from_prefs();
            s.trigger_command_by_shortcut(id, tx);
        });
        assert!(rt.shell_request.is_none());
        assert!(rt.state.items.iter().all(|item| item.id.0 != id));
    }

    /// A command's hotkey shows the same screen as picking it in the launcher does.
    #[test]
    fn every_command_with_a_screen_opens_it_from_its_hotkey() {
        let mut screens = Vec::new();
        for meta in BUILTIN_COMMANDS {
            let open = |by_hotkey: bool| {
                let mut state = test_launcher(apps::sample_apps(), "");
                state.query = TextEdit::new(meta.title);
                state.recompute_filter_sync();
                let pos = (0..state.list_len())
                    .find(|&i| state.list_item(i).is_some_and(|item| item.id.0 == meta.id));
                // Commands that don't apply right now aren't listed.
                state.picked = pos?;
                let mut rt = Runtime::new(
                    state,
                    launcher_view,
                    (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
                    Env::new(true, 2.0),
                );
                rt.update(|s, tx| {
                    if by_hotkey {
                        s.trigger_command_by_shortcut(meta.id, tx);
                    } else {
                        execute_picked(s, tx, false);
                    }
                });
                Some(rt.state.mode)
            };
            let picked = open(false);
            if picked.is_some_and(|mode| mode != LauncherMode::Root) {
                assert_eq!(open(true), picked, "{}", meta.id);
                screens.push(meta.id);
            }
        }
        for id in [
            displays_view::COMMAND_ID,
            "builtin:system-monitor",
            "builtin:kill-process",
            "builtin:open-ports",
            "builtin:search-notes",
        ] {
            assert!(screens.contains(&id), "{id} wasn't checked: {screens:?}");
        }
    }

    #[test]
    fn rescan_command_is_searchable_and_reports_the_new_app_count() {
        let mut state = test_launcher(apps::sample_apps(), "rescan");
        let sample_count = state.app_count;
        let picked = &state.items[state.filtered[0]];
        assert_eq!(picked.id.0, RESCAN_APPS_ID);
        assert_eq!(picked.actions.first(), Some(&Action::RescanApps));
        assert_eq!(picked.subtitle, rescan_subtitle(sample_count));

        // Rescanning an empty folder drops the sample apps and the subtitle says so.
        let dir = std::env::temp_dir().join(format!("launch-app-rescan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        state.prefs.app_search_paths = vec![dir.clone()];
        state.rescan_apps();
        assert_eq!(state.app_count, 0);
        let rescan = state
            .items
            .iter()
            .find(|item| item.id.0 == RESCAN_APPS_ID)
            .unwrap();
        assert_eq!(rescan.subtitle, rescan_subtitle(0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pin_from_search_and_unpin_from_home_actions() {
        let state = test_launcher(apps::sample_apps(), "clipboard");
        let matches = state.filtered.clone();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.frame(0.0);
        let mut t = 0.0;
        let mut press = |rt: &mut Runtime<Launcher>, key: Key| {
            let cmd = matches!(key, Key::Command(_));
            rt.key(KeyEvent {
                key,
                mods: Mods {
                    cmd,
                    ..Mods::default()
                },
            });
            t += 0.016;
            rt.frame(t);
            // Let outgoing rows finish animating before checking the presented headers.
            t += 0.3;
            rt.frame(t);
        };

        press(&mut rt, Key::Command('p'));
        assert_eq!(rt.state.filtered, matches);
        assert_eq!(rt.state.recents.pinned, ["builtin:clipboard"]);
        assert!(rt.presented("Pinned").is_none());
        press(&mut rt, Key::Command('a'));
        press(&mut rt, Key::Backspace);
        assert_eq!(rt.state.picked_pin_target(), Some("builtin:clipboard"));
        assert!(rt.presented("Pinned").is_some());
        assert!(rt.presented("Suggestions").is_some());

        // Navigation skips the section header, and pinning an app keeps it selected.
        press(&mut rt, Key::Down);
        assert_eq!(rt.state.picked_pin_target(), Some("sample:Safari"));
        press(&mut rt, Key::Command('p'));
        assert_eq!(rt.state.picked_pin_target(), Some("sample:Safari"));
        assert_eq!(rt.state.list_len(), rt.state.app_count + 1);
        rt.update(|s, _| {
            s.prefs.show_suggestions = false;
            s.recompute_filter_sync();
        });
        press(&mut rt, Key::Command('k'));
        assert_eq!(rt.state.list_len(), 2);
        assert!(rt.presented("Suggestions").is_none());
        press(&mut rt, Key::Text("unpin".into()));
        press(&mut rt, Key::Enter);
        assert_eq!(rt.state.recents.pinned, ["sample:Safari"]);
        press(&mut rt, Key::Command('k'));
        press(&mut rt, Key::Command('p'));
        assert!(!rt.state.action_panel.open);
        assert!(rt.state.filtered.is_empty());
        assert!(rt.presented("Pinned").is_none());
    }

    #[test]
    fn transient_actions_and_answers_cannot_be_pinned() {
        for query in ["2+2", "caffeinate 45m"] {
            let state = test_launcher(apps::sample_apps(), query);
            assert!(state.picked_pin_target().is_none());
            assert!(
                !build_panel_actions(&state)
                    .1
                    .iter()
                    .any(|a| matches!(a.id, PanelActionId::RootTogglePin))
            );
        }
    }

    #[test]
    fn show_suggestions_off_empties_root_and_recents_rank_first() {
        let mut state = test_launcher(apps::sample_apps(), "");
        assert!(!state.filtered.is_empty());

        // Turn off suggestions -> empty root list.
        state.prefs.show_suggestions = false;
        state.recompute_filter_sync();
        assert!(state.filtered.is_empty());

        // Turn suggestions back on and record a recent item -> ranks first.
        state.prefs.show_suggestions = true;
        state.record_recent("sample:Terminal");
        state.recompute_filter_sync();
        assert!(!state.filtered.is_empty());
        assert_eq!(state.items[state.filtered[0]].id.0, "sample:Terminal");
    }

    #[test]
    fn commands_disabled_hidden_and_exact_alias_ranks_first() {
        let mut state = test_launcher(apps::seeded_query_apps(&[]), "clipboard");
        assert!(
            state
                .items
                .iter()
                .any(|item| item.id.0 == "builtin:clipboard"),
            "expected builtin:clipboard to be present by default"
        );

        // Disable builtin:clipboard -> hidden from items and search results.
        state.prefs.commands.insert(
            "builtin:clipboard".to_owned(),
            CommandPref {
                enabled: false,
                alias: String::new(),
                hotkey: String::new(),
            },
        );
        state.refresh_items_from_prefs();
        assert!(
            !state
                .items
                .iter()
                .any(|item| item.id.0 == "builtin:clipboard"),
            "disabled command must be hidden"
        );

        // Assign alias "saf" to builtin:snippets -> exact alias ranks ahead of Safari.
        state.prefs.commands.insert(
            "builtin:snippets".to_owned(),
            CommandPref {
                enabled: true,
                alias: "saf".to_owned(),
                hotkey: String::new(),
            },
        );
        state.refresh_items_from_prefs();
        state.query = TextEdit::new("saf");
        state.recompute_filter_sync();
        assert_eq!(
            state.picked_app_item().map(|i| i.id.0.as_str()),
            Some("builtin:snippets")
        );
    }

    #[test]
    fn launcher_placement_for_supports_cursor_center_and_top() {
        let (target_cursor, place_cursor) =
            launcher_placement_for(WindowPosition::Cursor, LAUNCHER_HEIGHT);
        assert_eq!(target_cursor, DisplayTarget::UnderPointer);
        assert_eq!(
            place_cursor,
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 140.0,
                align: Align::Center,
                inset: 0.0,
            }
        );

        let (target_top, place_top) = launcher_placement_for(WindowPosition::Top, LAUNCHER_HEIGHT);
        assert_eq!(target_top, DisplayTarget::Primary);
        assert_eq!(
            place_top,
            OverlayPlacement::Edge {
                edge: ScreenEdge::Top,
                margin: 48.0,
                align: Align::Center,
                inset: 0.0,
            }
        );

        let (target_center, place_center) =
            launcher_placement_for(WindowPosition::Center, LAUNCHER_HEIGHT);
        assert_eq!(target_center, DisplayTarget::Primary);
        match place_center {
            OverlayPlacement::Edge {
                edge,
                margin,
                align,
                inset,
            } => {
                assert_eq!(edge, ScreenEdge::Top);
                assert!(margin >= 48.0);
                assert_eq!(align, Align::Center);
                assert_eq!(inset, 0.0);
            }
            other => panic!("expected Edge placement for Center, got {other:?}"),
        }
    }

    #[test]
    fn quicklink_alias_ranks_first_and_prompts_inline() {
        let _ = url_open::take_requests();
        let state = test_launcher(apps::sample_apps(), "gh");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);

        assert_eq!(
            rt.state.list_item(0).map(|item| item.title.as_str()),
            Some("Search GitHub"),
            "expected 'gh' alias to rank 'Search GitHub' first"
        );
        assert!(rt.state.ql.prompt.is_none());

        // Space on exact alias enters inline argument prompt.
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(
            rt.state.ql.prompt.is_some(),
            "expected Space on 'gh' to enter inline quicklink argument prompt"
        );

        // Type argument text into the active prompt input and submit with Enter.
        rt.key(KeyEvent {
            key: Key::Text("rune layout".into()),
            mods: Mods::default(),
        });
        rt.frame(0.032);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.048);

        let requests = url_open::take_requests();
        assert_eq!(requests.len(), 1, "expected one recorded open request");
        assert_eq!(
            requests[0].target,
            launch_quicklinks::OpenTarget::Url(
                "https://github.com/search?q=rune%20layout".to_owned()
            )
        );
    }

    #[test]
    fn websearch_bang_elevates_and_plain_query_has_last_fallback() {
        let mut state = test_launcher(apps::sample_apps(), "!gh rune");
        assert_eq!(
            state.list_item(0).map(|item| item.title.as_str()),
            Some("Search GitHub for \u{201c}rune\u{201d}"),
            "expected '!gh rune' bang row at index 0"
        );
        assert!(
            state.web_bottom.is_empty(),
            "expected no web fallback row when a bang matched"
        );

        state.query = TextEdit::new("rust borrow checker");
        state.recompute_filter_sync();
        let len = state.list_len();
        assert!(len > 0, "expected fallback web row in list");
        assert_eq!(
            state.list_item(len - 1).map(|item| item.title.as_str()),
            Some("Search DuckDuckGo for \u{201c}rust borrow checker\u{201d}"),
            "expected DuckDuckGo fallback row last"
        );
    }

    #[test]
    fn quicklinks_commands_enter_browse_and_editor() {
        let state = test_launcher(apps::sample_apps(), "Search Quicklinks");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Search Quicklinks")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Quicklinks);
        assert!(rt.state.ql.editor.is_none());

        let state = test_launcher(apps::sample_apps(), "Create Quicklink");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Create Quicklink")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Quicklinks);
        assert!(rt.state.ql.editor.is_some());
    }

    #[test]
    fn caffeinate_query_row_starts_session_and_tray_stays_minimal() {
        let state = test_launcher(apps::sample_apps(), "caffeinate 45m");
        assert_eq!(
            state.list_item(0).map(|item| item.title.as_str()),
            Some("Caffeinate for 45 minutes")
        );
        let now_secs = state.current_now_secs();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        let st = rt.state.caffeine.state_at(now_secs);
        assert!(st.active);
        assert_eq!(st.mode, CaffeinateMode::Timed);
        assert_eq!(st.deadline, Some(now_secs + 45 * 60));
        assert_eq!(
            rt.state.seen_caffeine_revision,
            rt.state.caffeine.revision()
        );

        // Root rows reflect the live session.
        let toggle = rt
            .state
            .items
            .iter()
            .find(|item| item.id.0 == "builtin:toggle-caffeinate")
            .expect("toggle command");
        assert!(toggle.subtitle.starts_with("Awake · 45 min left"));

        // Tray: status + Stop while active, a single start entry otherwise.
        let ids = |items: &[TrayItem]| {
            items
                .iter()
                .filter_map(|item| match item {
                    TrayItem::Action { id, .. } | TrayItem::Check { id, .. } => Some(id.clone()),
                    _ => None,
                })
                .filter(|id| id.starts_with("caff_"))
                .collect::<Vec<_>>()
        };
        let menu = build_tray_menu(&rt.state.prefs, st, now_secs);
        assert_eq!(ids(&menu), ["caff_status", "caff_stop"]);
        let menu = build_tray_menu(&rt.state.prefs, CaffeinateState::inactive(true), now_secs);
        assert_eq!(ids(&menu), ["caff_start"]);

        // "caffeinate stop" synthesises Decaffeinate.
        rt.state.query = TextEdit::new("caffeinate stop");
        rt.state.recompute_filter_sync();
        rt.frame(0.032);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.048);
        assert!(!rt.state.caffeine.state_at(now_secs).active);
    }

    #[test]
    fn kill_process_command_quits_and_force_quits_picked_app() {
        let _ = processes::take_requests();
        let state = test_launcher(apps::sample_apps(), "Kill Process");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Kill Process")
        );
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Processes);
        let first = rt.state.procs.entries[0].clone();
        assert_eq!(first.name, "Finder");

        // ↵ quits the picked app and keeps the list open without it.
        rt.key(enter.clone());
        rt.frame(0.032);
        assert_eq!(rt.state.mode, LauncherMode::Processes);
        assert!(rt.state.procs.entries.iter().all(|e| e.pid != first.pid));

        // Filter, then ⌘↵ force quits the match.
        rt.state.procs.query = TextEdit::new("terminal");
        rt.state.procs.query.focused = true;
        rt.frame(0.048);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.064);
        assert_eq!(
            processes::take_requests(),
            [
                processes::TerminateRequest {
                    pid: first.pid,
                    force: false
                },
                processes::TerminateRequest {
                    pid: 801,
                    force: true
                },
            ]
        );

        // ⌘R brings the full list back; Esc clears the filter, then leaves the mode.
        rt.key(KeyEvent {
            key: Key::Text("r".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.08);
        assert!(rt.state.procs.entries.iter().any(|e| e.pid == first.pid));
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(esc.clone());
        rt.frame(0.096);
        assert_eq!(rt.state.mode, LauncherMode::Processes);
        assert!(rt.state.procs.query.text.is_empty());
        rt.key(esc);
        rt.frame(0.112);
        assert_eq!(rt.state.mode, LauncherMode::Root);
    }

    #[test]
    fn system_monitor_ranks_apps_by_usage_and_can_quit_them() {
        let _ = processes::take_requests();
        let state = test_launcher(apps::sample_apps(), "System Monitor");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("System Monitor")
        );
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Processes);
        assert_eq!(rt.state.procs.sort, ProcessSort::Cpu);
        assert_eq!(rt.state.procs.usage.cpu_percent, Some(23.0));
        assert!(rt.state.procs.usage.memory.is_some());

        // Busiest first: Terminal (41.7 %) is picked, and ↵ quits it.
        rt.key(enter);
        rt.frame(0.032);
        assert_eq!(
            processes::take_requests(),
            [processes::TerminateRequest {
                pid: 801,
                force: false
            }]
        );

        // ⌘S: CPU → Memory puts Safari (1.2 GB) on top.
        let cmd_s = KeyEvent {
            key: Key::Text("s".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        rt.key(cmd_s);
        rt.frame(0.048);
        assert_eq!(rt.state.procs.sort, ProcessSort::Memory);
        rt.state.procs.picked = 0;
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.064);
        assert_eq!(
            processes::take_requests(),
            [processes::TerminateRequest {
                pid: 612,
                force: true
            }]
        );
    }

    #[test]
    fn open_ports_lists_listeners_and_stops_the_process_behind_one() {
        let _ = ports::take_requests();
        let state = test_launcher(apps::sample_apps(), "Open Ports");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Open Ports")
        );
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Ports);
        assert_eq!(rt.state.ports.rows[0].address_label(), "*:3000");

        // Filtering by port, then ↵ stops node (a plain process, so SIGTERM).
        rt.state.ports.query = TextEdit::new("3000");
        rt.state.ports.query.focused = true;
        rt.frame(0.032);
        rt.key(enter.clone());
        rt.frame(0.048);
        assert_eq!(
            ports::take_requests(),
            [ports::StopRequest {
                pid: 59446,
                force: false
            }]
        );
        assert!(rt.state.ports.rows.iter().all(|r| r.pid != 59446));

        // On an outgoing connection ↵ copies instead of killing the browser.
        rt.state.ports.query = TextEdit::new("17.253");
        rt.state.ports.query.focused = true;
        rt.state.ports.picked = 0;
        rt.frame(0.064);
        rt.key(enter);
        rt.frame(0.08);
        assert!(ports::take_requests().is_empty());
        assert_eq!(
            rt.state.ports.flash.as_deref(),
            Some("Copied 17.253.144.10:443")
        );

        // ⌘↵ force stops a listener.
        rt.state.ports.query = TextEdit::new("ssh tunnel");
        rt.state.ports.query.focused = true;
        rt.state.ports.picked = 0;
        rt.frame(0.096);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.112);
        assert_eq!(
            ports::take_requests(),
            [ports::StopRequest {
                pid: 2310,
                force: true
            }]
        );
    }

    /// Whether the selected row is drawn inside its list.
    #[track_caller]
    fn assert_selection_visible(rt: &Runtime<Launcher>, when: &str) {
        let selected = rt.state.selected_row().expect("a list");
        let (list, _) = rt.presented(selected.list).expect("scroll view");
        let row = selected.row.expect("a selected row");
        let drawn = rt.presented(&format!("{}/{row}", selected.list));
        let drawn = drawn.or_else(|| rt.presented(&row));
        let Some((r, _)) = drawn else {
            panic!("{when}: {row} isn't drawn");
        };
        assert!(
            r[1] >= list[1] - 0.5 && r[1] + r[3] <= list[1] + list[3] + 0.5,
            "{when}: {row} at {r:?} is outside {list:?}"
        );
    }

    #[test]
    fn keyboard_selection_stays_on_screen_in_every_list() {
        type Open = fn(&mut Launcher);
        let screens: &[(&str, &str, Open)] = &[
            ("root", "s", |_| {}),
            ("clipboard", "e", |s| s.enter_clipboard_mode(None)),
            ("snippets", "e", |s| s.enter_snippets_mode(None)),
            ("notes", "e", |s| s.enter_notes_mode(None)),
            ("quicklinks", "g", |s| s.enter_quicklinks_mode(None)),
            ("caffeinate", "", |s| s.enter_caffeinate_mode(None)),
            ("processes", "e", process_view::load_kill_process_scene),
            ("ports", "0", ports_view::load_ports_scene),
            ("displays", "", displays_view::load_displays_scene),
            ("schedule", "e", schedule_view::load_schedule_scene),
            ("sleep", "", sleep_view::load_sleep_scene),
            ("calc", "1", calc_history_view::load_calc_history_scene),
            ("ai history", "e", ai_view::load_ai_history_scene),
            #[cfg(target_os = "linux")]
            ("hypr", "e", hypr_view::load_binds_scene),
            ("actions", "", |s| s.action_panel.open = true),
        ];
        let run = |typed: &str, open: Open| {
            let mut state = test_launcher(apps::sample_apps(), "");
            open(&mut state);
            state.refocus_active_input(None);
            // Short enough that every screen's list overflows.
            let mut rt = Runtime::new(
                state,
                launcher_view,
                (LAUNCHER_WIDTH, 230.0),
                Env::new(true, 2.0),
            );
            rt.on_key = Some(Launcher::handle_window_key);
            let mut t = 0.0;
            let mut press = |rt: &mut Runtime<Launcher>, key| press_and_settle(rt, &mut t, key);
            rt.frame(0.0);
            let first = rt.state.selected_row().expect("a list").row;
            // Down the whole list and around to the top again.
            let mut n = 0;
            loop {
                press(&mut rt, Key::Down);
                n += 1;
                assert_selection_visible(&rt, &format!("down {n}"));
                if rt.state.selected_row().expect("a list").row == first || n == 60 {
                    break;
                }
            }
            assert!(n > 1, "only {n} row");
            press(&mut rt, Key::Up);
            assert_selection_visible(&rt, "up");
            if !typed.is_empty() {
                press(&mut rt, Key::Text(typed.into()));
                assert_selection_visible(&rt, "typed");
                press(&mut rt, Key::Up);
                press(&mut rt, Key::Escape);
                assert_selection_visible(&rt, "cleared");
            }
        };
        std::thread::scope(|scope| {
            for &(name, typed, open) in screens {
                let screen = std::thread::Builder::new().name(name.to_owned());
                screen
                    .spawn_scoped(scope, move || run(typed, open))
                    .expect("thread");
            }
        });
    }

    /// Presses `key`, then draws until everything has settled.
    fn press_and_settle(rt: &mut Runtime<Launcher>, t: &mut f64, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        for _ in 0..10 {
            *t += 0.1;
            rt.frame(*t);
        }
    }

    #[test]
    fn leaving_a_screen_shows_the_first_root_result() {
        let state = test_launcher(apps::sample_apps(), "s");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, 230.0),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.frame(0.0);
        let mut t = 0.0;
        for _ in 0..8 {
            press_and_settle(&mut rt, &mut t, Key::Down);
        }
        rt.update(|s, tx| s.enter_clipboard_mode(Some(tx)));
        press_and_settle(&mut rt, &mut t, Key::Escape);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_selection_visible(&rt, "back from Clipboard History");

        // Closing the launcher clears the search, for the next time it opens.
        for _ in 0..8 {
            press_and_settle(&mut rt, &mut t, Key::Down);
        }
        rt.update(reset_and_close);
        press_and_settle(&mut rt, &mut t, Key::Escape);
        assert_selection_visible(&rt, "opened again");
    }

    #[test]
    fn arrows_scroll_a_definition_and_an_ai_conversation() {
        launch_search::dictionary::set_lookup(Some(dictionary_view::sample_lookup));
        type Open = fn(&mut Launcher);
        let pages: [(&str, &str, Open); 2] = [
            ("dict-scroll", "dict", |s| {
                s.enter_dictionary_mode(Some("run"), None);
            }),
            ("ai-thread-scroll", "ai", ai_view::load_ai_markdown_scene),
        ];
        for (key, name, open) in pages {
            let mut state = test_launcher(apps::sample_apps(), "");
            open(&mut state);
            state.refocus_active_input(None);
            let mut rt = Runtime::new(
                state,
                launcher_view,
                (LAUNCHER_WIDTH, 230.0),
                Env::new(true, 2.0),
            );
            rt.on_key = Some(Launcher::handle_window_key);
            rt.frame(0.0);
            let mut t = 0.0;
            let at = |rt: &Runtime<Launcher>| {
                if name == "dict" {
                    rt.state.dict.scrolled()
                } else {
                    rt.state.ai.scrolled()
                }
            };
            // A conversation opens at its end, a definition at its start.
            for _ in 0..60 {
                press_and_settle(&mut rt, &mut t, Key::Up);
            }
            assert_eq!(at(&rt), 0.0, "{key}");
            press_and_settle(&mut rt, &mut t, Key::Down);
            assert_eq!(at(&rt), TextScroll::LINE, "{key}");
            press_and_settle(&mut rt, &mut t, Key::Up);
            assert_eq!(at(&rt), 0.0, "{key}");
        }
    }

    #[test]
    fn displays_opens_and_the_keyboard_moves_sliders() {
        use displays::Setting;

        let _ = displays::take_sent();
        let state = test_launcher(apps::sample_apps(), "brightness");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        let press = |key| KeyEvent {
            key,
            mods: Mods::default(),
        };
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Displays")
        );
        rt.key(press(Key::Enter));
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Displays);

        // The first slider is every display together; the next one the first display's.
        rt.key(press(Key::Down));
        rt.key(press(Key::Right));
        rt.frame(0.032);
        let brightness = |rt: &Runtime<Launcher>, i: usize| {
            rt.state.displays.model.list[i].position(Setting::Brightness)
        };
        assert_eq!(brightness(&rt, 0), Some(0.7));
        assert_eq!(
            brightness(&rt, 1),
            Some(1.0),
            "the others stay as they were"
        );

        // Only brightness shows until ⌘E brings in the rest, and the selection stays on its
        // display either way: here the last one's brightness, past the others' settings.
        let toggle = || KeyEvent {
            key: Key::Text("e".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        let row = |rt: &Runtime<Launcher>, i: usize| rt.find(&format!("display-row-{i}"));
        assert!(row(&rt, 3).is_some() && row(&rt, 4).is_none());
        rt.state.displays.picked = 3;
        rt.key(toggle());
        rt.frame(0.036);
        assert!(rt.state.displays.model.show_all);
        assert_eq!(rt.state.displays.picked, 9);
        assert!(row(&rt, 9).is_some() && row(&rt, 10).is_none());
        // From the second display's gamma back to its brightness.
        rt.state.displays.picked = 7;
        rt.key(toggle());
        rt.frame(0.04);
        assert_eq!(rt.state.displays.picked, 2);
        rt.state.displays.picked = 1;

        // A typed value, for every display.
        rt.key(press(Key::Up));
        rt.state.displays.query = TextEdit::new("30");
        rt.state.displays.query.focused = true;
        rt.frame(0.048);
        rt.key(press(Key::Enter));
        rt.frame(0.064);
        for i in 0..3 {
            let at = brightness(&rt, i).expect("level");
            assert!((at - 0.3).abs() < 1e-5, "display {i} is at {at}");
        }
        assert_eq!(displays::take_sent().len(), 4);

        rt.key(press(Key::Escape));
        rt.frame(0.08);
        assert_eq!(rt.state.mode, LauncherMode::Root);
    }

    #[test]
    fn define_word_opens_dictionary_and_looks_up_a_sample_entry() {
        let _ = dictionary_view::take_opened();
        // Install after the first launcher is built: a query like "Define Word" is itself a
        // dictionary lookup (`define` + `Word`), which would steal the answer-card slot.
        let state = test_launcher(apps::sample_apps(), "look up");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Define Word")
        );
        launch_search::dictionary::set_lookup(Some(dictionary_view::sample_lookup));
        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Dictionary);

        rt.state.dict.query = TextEdit::new("ephemeral");
        rt.state.dict.query.focused = true;
        rt.state.look_up_dictionary_query();
        rt.frame(0.032);
        let entry = rt.state.dict.entry().expect("sample entry");
        assert_eq!(entry.headword, "ephemeral");
        assert!(entry.first_sense().is_some());

        // ⌘O opens Dictionary.app with the headword, then closes the panel.
        rt.key(KeyEvent {
            key: Key::Text("o".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        rt.frame(0.048);
        assert_eq!(dictionary_view::take_opened(), ["ephemeral"]);
        assert!(!rt.state.me.is_visible());

        // A `define …` answer card's ↵ opens the full entry screen.
        launch_search::dictionary::set_lookup(Some(dictionary_view::sample_lookup));
        let state = test_launcher(apps::sample_apps(), "define ephemeral");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.answer.as_ref().map(|a| a.kind),
            Some(AnswerKind::Definition)
        );
        rt.key(enter);
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Dictionary);
        assert_eq!(rt.state.dict.term(), "ephemeral");
        assert!(rt.state.dict.entry().is_some());
    }

    #[test]
    fn caffeinate_for_command_opens_duration_picker() {
        let state = test_launcher(apps::sample_apps(), "Caffeinate for");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Caffeinate for…")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.mode, LauncherMode::Caffeinate);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.state.mode, LauncherMode::Root);
    }

    use launch_core::test_support::TempDir as LocalTempDir;

    #[test]
    fn clipboard_shortcut_esc_clears_search_then_dismisses() {
        let mut rt = Runtime::new(
            test_launcher(apps::sample_apps(), ""),
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.update(open_clipboard_launcher);
        rt.update(|s, _| {
            s.clipboard_query = TextEdit::new("rust");
            s.recompute_clipboard_filter();
        });
        rt.frame(0.0);
        let escape = || KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(escape());
        rt.frame(0.016);
        assert!(rt.state.clipboard_query.text.is_empty());
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        assert!(rt.shell_request.is_none());

        rt.key(escape());
        rt.frame(0.032);
        assert_eq!(rt.shell_request.take(), Some(Shell::Close));
        assert_eq!(
            rt.state.close_focus_policy,
            CloseFocusPolicy::RestorePrevious
        );
        assert_eq!(rt.state.mode, LauncherMode::Root);

        // A normal reopen can resume the page before the pop-to-root timeout.
        rt.update(|s, tx| {
            s.trigger_command_by_shortcut("builtin:clipboard", tx);
            s.on_launcher_closed();
            s.prepare_reopen_at(Instant::now(), Some(tx));
        });
        rt.frame(0.048);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        rt.key(escape());
        rt.frame(0.064);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert!(rt.shell_request.is_none());
    }

    #[test]
    fn esc_works_without_input_focus_across_modes_and_popovers() {
        let dir = LocalTempDir::new("esc-unfocused");
        let state = test_launcher_with_dirs(apps::sample_apps(), "saf", Some(dir.0.clone()));
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);

        let blur_at = |rt: &mut Runtime<Launcher>, x: f32, y: f32, t: &mut f64| {
            rt.pointer_down(x, y);
            *t += 0.016;
            rt.frame(*t);
            rt.pointer_up(x, y);
            *t += 0.016;
            rt.frame(*t);
            rt.update(|s, _| s.clear_all_field_focus());
            *t += 0.016;
            rt.frame(*t);
            assert_eq!(
                rt.presented_focus_key(),
                None,
                "expected no input focused after clicking ({x}, {y})"
            );
        };
        let press_esc = |rt: &mut Runtime<Launcher>, t: &mut f64| {
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            *t += 0.016;
            rt.frame(*t);
        };

        // 1. Action panel open in Root: window-level fallback closes action panel without focus.
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.is_action_panel_open());
        rt.update(|s, tx| {
            assert!(s.handle_window_key(
                &KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                },
                tx
            ));
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.is_action_panel_open());
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_eq!(rt.shell_request, None);

        // 2. Root unfocused -> Esc closes window.
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        rt.shell_request = None;

        // 4. Clipboard: filter popover -> query -> Root.
        rt.update(|s, tx| {
            s.enter_clipboard_mode(Some(tx));
            s.clipboard_query = TextEdit::new("clip");
            s.recompute_clipboard_filter();
        });
        t += 0.016;
        rt.frame(t);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        rt.update(|s, _| s.clipboard_filter_open = true);
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.presented_focus_key(), Some("clip-filter-popover"));
        press_esc(&mut rt, &mut t);
        assert!(!rt.state.clipboard_filter_open);
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);
        assert_eq!(rt.state.clipboard_query.text, "clip");
        assert_eq!(rt.presented_focus_key(), Some("clip-query"));

        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert!(rt.state.clipboard_query.text.is_empty());
        assert_eq!(rt.state.mode, LauncherMode::Clipboard);

        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        // 5. Snippets: filter popover -> Edit -> PromptArgs -> Browse -> Root.
        rt.update(|s, tx| s.enter_snippets_mode(Some(tx)));
        t += 0.016;
        rt.frame(t);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        rt.update(|s, _| s.snippet_filter_open = true);
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.presented_focus_key(), Some("snip-filter-popover"));
        press_esc(&mut rt, &mut t);
        assert!(!rt.state.snippet_filter_open);
        assert_eq!(rt.state.mode, LauncherMode::Snippets);

        rt.key(KeyEvent {
            key: Key::Command('n'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Edit(_)));
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));

        rt.key(KeyEvent {
            key: Key::Command('n'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        rt.update(|s, _| {
            if let SnippetSubview::Edit(ed) = &mut s.snippet_subview {
                ed.title.text = "Arg Test".to_owned();
                ed.keyword.text = ";arg".to_owned();
                ed.content.text = "Hi {argument name=\"who\" default=\"Ada\"}".to_owned();
            }
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Command('s'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert!(matches!(
            rt.state.snippet_subview,
            SnippetSubview::PromptArgs(_)
        ));
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert!(matches!(rt.state.snippet_subview, SnippetSubview::Browse));

        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        // 6. Quicklinks: Browse -> Root, Editor -> Browse, inline Prompt -> Root.
        rt.update(|s, tx| s.enter_quicklinks_mode(Some(tx)));
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Quicklinks);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        rt.update(|s, tx| s.enter_quicklinks_mode(Some(tx)));
        rt.update(|s, tx| s.open_quicklink_editor(None, Some(tx)));
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.ql.editor.is_some());
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert!(rt.state.ql.editor.is_none());
        assert_eq!(rt.state.mode, LauncherMode::Quicklinks);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        rt.update(|s, _| {
            s.query = TextEdit::new("gh");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.ql.prompt.is_some());
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert!(rt.state.ql.prompt.is_none());
        assert_eq!(rt.state.mode, LauncherMode::Root);

        // 7. Notes search mode -> Root.
        rt.update(|s, tx| s.enter_notes_mode(Some(tx)));
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Notes);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        // 8. Caffeinate duration picker -> Root.
        rt.update(|s, tx| s.enter_caffeinate_mode(Some(tx)));
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Caffeinate);
        blur_at(&mut rt, 2.0, 2.0, &mut t);
        press_esc(&mut rt, &mut t);
        assert_eq!(rt.state.mode, LauncherMode::Root);
    }

    #[test]
    fn clipboard_drag_out_provides_image_file_and_text_and_defers_close() {
        let dir = LocalTempDir::new("clip-drag");
        let img_dir = dir.0.join("images");
        let files_dir = dir.0.join("files");
        std::fs::create_dir_all(&img_dir).expect("create images dir");
        std::fs::create_dir_all(&files_dir).expect("create files dir");
        let mut store = launch_clipboard::ClipboardStore::in_memory(
            launch_clipboard::sample_items(Some(&img_dir)),
            Some(img_dir),
            launch_clipboard::ClipboardConfig::default(),
        );
        let pdf_path = files_dir.join("spec.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\n").expect("write pdf");
        let pdf_id = store
            .ingest(
                launch_clipboard::ClipboardCapture {
                    files: vec![pdf_path.clone()],
                    ..Default::default()
                },
                1_795_820_500,
            )
            .expect("ingest pdf");

        let mut state = test_launcher(apps::sample_apps(), "");
        state.icon_cache = Some(ImageCache::new(std::sync::Arc::new(|| {})));
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.update(|s, tx| {
            *s.clipboard_store.lock().unwrap() = store;
            s.clipboard_revision
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            s.enter_clipboard_mode(Some(tx));
        });
        rt.frame(0.016);

        let img_drag = rt
            .state
            .clipboard_drag_item("clip-003")
            .expect("image drag item");
        assert_eq!(img_drag.paths().len(), 1);
        assert!(img_drag.paths()[0].exists());
        assert_eq!(
            img_drag.paths()[0].extension().and_then(|e| e.to_str()),
            Some("png")
        );
        assert!(
            img_drag
                .png_data()
                .is_some_and(|b| b.starts_with(b"\x89PNG\r\n\x1a\n"))
        );

        let file_drag = rt
            .state
            .clipboard_drag_item(&pdf_id)
            .expect("file drag item");
        assert_eq!(file_drag.paths(), vec![pdf_path]);

        let text_drag = rt
            .state
            .clipboard_drag_item("clip-001")
            .expect("text drag item");
        assert!(text_drag.plain_text().is_some());

        rt.update(|s, _| {
            let store = s.clipboard_store.lock().unwrap();
            let pos = s
                .clipboard_filtered
                .iter()
                .position(|&idx| store.items()[idx].id == "clip-003")
                .expect("clip-003 filtered");
            s.clipboard_picked = pos;
        });
        rt.frame(0.032);

        let els = rt.elements();
        assert!(
            els.iter()
                .any(|e| e.key.as_deref() == Some("clip-image-preview") && e.drag_out),
            "expected clip-image-preview to expose drag_out"
        );
        assert!(
            els.iter()
                .any(|e| e.key.as_deref() == Some("clip-003") && e.drag_out),
            "expected clip-003 row to expose drag_out"
        );

        // Drag start + deferred focus loss + cancelled drop closes window afterwards.
        rt.update(|s, _| {
            s.on_clip_drag_start();
            assert!(s.dragging_out);
            s.close_after_drag = true;
        });
        rt.update(|s, tx| s.on_clip_drag_end(DragOutcome::Cancelled, tx));
        rt.frame(0.048);
        assert!(!rt.state.dragging_out);
        assert!(!rt.state.close_after_drag);
        assert_eq!(rt.shell_request, Some(Shell::Close));

        // Cancelled drop without focus loss keeps launcher open.
        rt.shell_request = None;
        rt.update(|s, tx| {
            s.on_clip_drag_start();
            s.on_clip_drag_end(DragOutcome::Cancelled, tx);
        });
        rt.frame(0.064);
        assert_eq!(rt.shell_request, None);

        // Accepted drop closes launcher even if focus never left first.
        rt.update(|s, tx| {
            s.on_clip_drag_start();
            s.on_clip_drag_end(DragOutcome::Copied, tx);
        });
        rt.frame(0.08);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn dragging_a_side_edge_resizes_the_launcher_width() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.016);
        let y = LAUNCHER_HEIGHT / 2.0;

        // Right edge 50 pt outwards: both sides grow, so the panel is 100 pt wider.
        let x = LAUNCHER_WIDTH - 3.0;
        rt.pointer_down(x, y);
        rt.frame(0.032);
        rt.pointer_move(x + 25.0, y);
        rt.frame(0.048);
        rt.pointer_move(x + 50.0, y);
        rt.frame(0.064);
        rt.pointer_up(x + 50.0, y);
        rt.frame(0.08);
        assert_eq!(rt.state.prefs.launcher_width, 850);
        assert_eq!(rt.state.last_window_size.get().0, 850.0);
        assert!(rt.state.width_drag.is_none());

        // Left edge far inwards stops at the minimum width.
        rt.pointer_down(3.0, y);
        rt.frame(0.1);
        rt.pointer_move(400.0, y);
        rt.frame(0.116);
        rt.pointer_up(400.0, y);
        rt.frame(0.132);
        assert_eq!(
            rt.state.prefs.launcher_width,
            launch_core::LAUNCHER_MIN_WIDTH
        );

        // A double-click restores the default.
        rt.update(|s, tx| s.set_launcher_width(1200, tx));
        rt.frame(0.148);
        pointer_double_click(&mut rt, 3.0, y);
        assert_eq!(
            rt.state.prefs.launcher_width,
            launch_core::LAUNCHER_DEFAULT_WIDTH
        );
    }

    #[test]
    fn clipboard_quick_look_toggles_with_shortcut_button_and_escape() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.update(|s, tx| s.enter_clipboard_mode(Some(tx)));
        let mut t = 0.016;
        rt.frame(t);
        assert!(!rt.state.clip_zoom);

        let cmd_l = KeyEvent {
            key: Key::Command('l'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };
        rt.key(cmd_l.clone());
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.clip_zoom, "Cmd+L opens Quick Look");
        assert_eq!(
            rt.state.last_window_size.get(),
            (CLIP_ZOOM_WIDTH, CLIP_ZOOM_HEIGHT),
            "Quick Look enlarges the panel"
        );
        assert!(rt.accessibility_action("clip-zoom-close", rune::accesskit::Action::Click, None));
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.clip_zoom, "Back button closes it");
        assert_eq!(
            rt.state.last_window_size.get(),
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            "and restores the launcher size"
        );

        rt.key(cmd_l);
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.clip_zoom);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.clip_zoom, "Esc closes Quick Look first");
        assert_eq!(rt.state.last_window_size.get().0, LAUNCHER_WIDTH);
        assert_eq!(
            rt.state.mode,
            LauncherMode::Clipboard,
            "and stays in history"
        );

        rt.update(|s, tx| {
            s.toggle_clip_zoom(tx);
            s.exit_clipboard_mode(Some(tx));
        });
        assert!(!rt.state.clip_zoom, "leaving clipboard mode resets it");
        assert_eq!(rt.state.last_window_size.get().0, LAUNCHER_WIDTH);
    }

    #[test]
    fn clipboard_preview_button_and_shortcut_open_macos_preview_and_targets() {
        let dir = LocalTempDir::new("clip-preview");
        let img_dir = dir.0.join("images");
        let files_dir = dir.0.join("files");
        std::fs::create_dir_all(&img_dir).expect("create images dir");
        std::fs::create_dir_all(&files_dir).expect("create files dir");
        let mut store = launch_clipboard::ClipboardStore::in_memory(
            launch_clipboard::sample_items(Some(&img_dir)),
            Some(img_dir),
            launch_clipboard::ClipboardConfig::default(),
        );
        let img_item = store
            .items()
            .iter()
            .find(|i| i.id == "clip-003")
            .cloned()
            .expect("sample image");
        let img_path = store
            .resolve_image_path(&img_item)
            .expect("resolved image path");

        let pdf_path = files_dir.join("deck.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\n").expect("write pdf");
        let pdf_id = store
            .ingest(
                launch_clipboard::ClipboardCapture {
                    files: vec![pdf_path.clone()],
                    ..Default::default()
                },
                1_795_820_500,
            )
            .expect("ingest pdf");

        let rs_path = files_dir.join("snippet.rs");
        std::fs::write(&rs_path, b"fn main() {}\n").expect("write rs");
        let rs_id = store
            .ingest(
                launch_clipboard::ClipboardCapture {
                    files: vec![rs_path.clone()],
                    ..Default::default()
                },
                1_795_820_501,
            )
            .expect("ingest rs");

        let mut state = test_launcher(apps::sample_apps(), "");
        state.data_dir = dir.0.clone();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.update(|s, tx| {
            *s.clipboard_store.lock().unwrap() = store;
            s.clipboard_revision
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            s.enter_clipboard_mode(Some(tx));
        });
        let mut t = 0.016;
        rt.frame(t);

        let select_clip = |rt: &mut Runtime<Launcher>, target_id: &str, t: &mut f64| {
            let target_id = target_id.to_owned();
            rt.update(move |s, _| {
                let store = s.clipboard_store.lock().unwrap();
                let pos = s
                    .clipboard_filtered
                    .iter()
                    .position(|&idx| store.items()[idx].id == target_id)
                    .expect("clip item present");
                s.clipboard_picked = pos;
            });
            *t += 0.016;
            rt.frame(*t);
        };
        let cmd_y = KeyEvent {
            key: Key::Command('y'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        };

        // 1. Image item -> Preview button & Cmd+Y both target Apple Preview on macOS, default viewer elsewhere.
        let expected_preview_app =
            cfg!(target_os = "macos").then(|| MACOS_PREVIEW_BUNDLE_ID.to_owned());
        select_clip(&mut rt, "clip-003", &mut t);
        let _ = url_open::take_requests();
        assert!(
            rt.accessibility_action("clip-preview-btn", rune::accesskit::Action::Click, None),
            "expected clip-preview-btn click to succeed"
        );
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            url_open::take_requests(),
            vec![url_open::OpenRequest {
                target: launch_quicklinks::OpenTarget::File(img_path.clone()),
                app: expected_preview_app.clone(),
            }]
        );

        let _ = url_open::take_requests();
        rt.key(cmd_y.clone());
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            url_open::take_requests(),
            vec![url_open::OpenRequest {
                target: launch_quicklinks::OpenTarget::File(img_path),
                app: expected_preview_app.clone(),
            }]
        );

        // 2. PDF file -> Apple Preview on macOS, default handler elsewhere.
        select_clip(&mut rt, &pdf_id, &mut t);
        let _ = url_open::take_requests();
        rt.key(cmd_y.clone());
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            url_open::take_requests(),
            vec![url_open::OpenRequest {
                target: launch_quicklinks::OpenTarget::File(pdf_path),
                app: expected_preview_app,
            }]
        );

        // 3. Non-Preview file (.rs) -> default handler (app: None).
        select_clip(&mut rt, &rs_id, &mut t);
        let _ = url_open::take_requests();
        rt.key(cmd_y.clone());
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            url_open::take_requests(),
            vec![url_open::OpenRequest {
                target: launch_quicklinks::OpenTarget::File(rs_path),
                app: None,
            }]
        );

        // 4. Link item via Cmd+K Action Panel -> OpenTarget::Url, app: None.
        select_clip(&mut rt, "clip-002", &mut t);
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        rt.update(|s, _| {
            s.action_panel.query = TextEdit::new("Open Link");
            s.action_panel.picked = 0;
        });
        t += 0.016;
        rt.frame(t);
        let _ = url_open::take_requests();
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        let reqs = url_open::take_requests();
        assert_eq!(reqs.len(), 1);
        assert!(matches!(
            reqs[0].target,
            launch_quicklinks::OpenTarget::Url(_)
        ));
        assert_eq!(reqs[0].app, None);

        // 5. Text item -> temp/preview .txt file with default handler (app: None).
        select_clip(&mut rt, "clip-001", &mut t);
        let _ = url_open::take_requests();
        rt.key(cmd_y);
        t += 0.016;
        rt.frame(t);
        let reqs = url_open::take_requests();
        assert_eq!(reqs.len(), 1);
        assert_eq!(reqs[0].app, None);
        match &reqs[0].target {
            launch_quicklinks::OpenTarget::File(path) => {
                assert_eq!(path.extension().and_then(|e| e.to_str()), Some("txt"));
            }
            other => panic!("expected File(.txt), got {other:?}"),
        }
    }

    fn pointer_click(rt: &mut Runtime<Launcher>, x: f32, y: f32) {
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.016);
    }

    fn pointer_double_click(rt: &mut Runtime<Launcher>, x: f32, y: f32) {
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.032);
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.016);
    }

    fn pointer_right_click(rt: &mut Runtime<Launcher>, x: f32, y: f32) {
        rt.secondary_down(x, y);
        rt.frame(0.016);
        rt.secondary_up(x, y);
        rt.frame(0.016);
    }

    fn assert_action_panel_in_bounds(rt: &Runtime<Launcher>) -> [f32; 4] {
        let (rect, _) = rt
            .presented("action-panel")
            .expect("expected action-panel to be presented");
        assert!(rect[0] >= 7.5, "action-panel left out of bounds: {rect:?}");
        assert!(rect[1] >= 7.5, "action-panel top out of bounds: {rect:?}");
        assert!(
            rect[0] + rect[2] <= LAUNCHER_WIDTH - 7.5,
            "action-panel right out of bounds: {rect:?}"
        );
        assert!(
            rect[1] + rect[3] <= LAUNCHER_HEIGHT - 7.5,
            "action-panel bottom out of bounds: {rect:?}"
        );
        rect
    }

    #[test]
    fn clipboard_mouse_select_preview_right_click_and_double_click() {
        let dir = LocalTempDir::new("clip-mouse");
        let img_dir = dir.0.join("images");
        let store = ClipboardStore::in_memory(
            launch_clipboard::sample_items(Some(&img_dir)),
            Some(img_dir),
            ClipboardConfig::default(),
        );
        let mut state = test_launcher(apps::sample_apps(), "");
        state.data_dir = dir.0.clone();
        state.icon_cache = Some(ImageCache::new(std::sync::Arc::new(|| {})));
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.use_clipboard(&board);
        rt.update(|s, tx| {
            *s.clipboard_store.lock().unwrap() = store;
            s.clipboard_revision
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            s.enter_clipboard_mode(Some(tx));
        });
        rt.frame(0.016);

        // Single-clicking row 2 (image entry "clip-003") selects it without copying or closing.
        let (ix, iy) = rt.find("clip-003").expect("clip-003 row");
        pointer_click(&mut rt, ix, iy);
        assert_eq!(
            rt.state.selected_clipboard_item().map(|i| i.id),
            Some("clip-003".to_owned())
        );
        assert!(board.text().is_none(), "single click must not copy");
        assert_eq!(rt.shell_request, None, "single click must not close");
        assert_eq!(rt.presented_focus_key(), Some("clip-query"));
        assert!(
            rt.presented("clip-image-preview").is_some(),
            "image preview must appear on single click"
        );

        // Double-clicking the image preview toggles Quick Look without copying or closing.
        let (px, py) = rt.find("clip-image-preview").expect("clip-image-preview");
        pointer_double_click(&mut rt, px, py);
        assert!(
            rt.state.clip_zoom,
            "double-click image must open Quick Look"
        );
        assert!(board.text().is_none());
        assert_eq!(rt.shell_request, None);

        // Double-clicking the zoomed image exits Quick Look back to split view.
        let (zx, zy) = rt.find("clip-zoom-image").expect("clip-zoom-image");
        pointer_double_click(&mut rt, zx, zy);
        assert!(
            !rt.state.clip_zoom,
            "double-click zoom image must close Quick Look"
        );

        // Right-clicking row "clip-001" selects it and opens Action Panel anchored near cursor.
        let (c1x, c1y) = rt.find("clip-001").expect("clip-001 row");
        pointer_right_click(&mut rt, c1x, c1y);
        assert_eq!(
            rt.state.selected_clipboard_item().map(|i| i.id),
            Some("clip-001".to_owned())
        );
        assert!(rt.state.is_action_panel_open());
        let rect = assert_action_panel_in_bounds(&rt);
        assert!(
            (rect[0] - c1x).abs() < 2.0 && (rect[1] - c1y).abs() < 2.0,
            "expected panel anchored near ({c1x}, {c1y}), got {rect:?}"
        );

        // Escape closes Action Panel and restores focus to clip-query.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(!rt.state.is_action_panel_open());
        assert_eq!(rt.presented_focus_key(), Some("clip-query"));

        // Right-clicking near bottom-right of clip-preview clamps the Action Panel inside bounds.
        let (prev_rect, _) = rt.presented("clip-preview").expect("clip-preview");
        let corner_x = prev_rect[0] + prev_rect[2] - 20.0;
        let corner_y = prev_rect[1] + prev_rect[3] - 20.0;
        pointer_right_click(&mut rt, corner_x, corner_y);
        assert!(rt.state.is_action_panel_open());
        let clamped_rect = assert_action_panel_in_bounds(&rt);
        assert!(clamped_rect[0] < corner_x);
        assert!(clamped_rect[1] < corner_y);

        // Close Action Panel, advance past double-click window, then double-click "clip-001" to trigger.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);
        let (c1x, c1y) = rt.find("clip-001").expect("clip-001 row");
        pointer_double_click(&mut rt, c1x, c1y);
        assert!(
            board
                .text()
                .is_some_and(|txt| txt.contains("ClipboardOpGuard")),
            "expected double-click on clip-001 to copy its text"
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn root_and_answer_card_mouse_interactions() {
        let state = test_launcher(apps::sample_apps(), "");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.use_clipboard(&board);
        rt.frame(0.016);

        // Single-clicking Terminal selects it without launching or blurring query.
        let _ = rt.take_path_requests();
        let (tx, ty) = rt.find("sample:Terminal").expect("Terminal row");
        pointer_click(&mut rt, tx, ty);
        assert_eq!(
            rt.state.picked_app_item().map(|i| i.id.0.as_str()),
            Some("sample:Terminal")
        );
        assert!(rt.take_path_requests().is_empty());
        assert_eq!(rt.shell_request, None);
        assert_eq!(rt.presented_focus_key(), Some("query"));

        // Right-clicking Safari (row 0) selects it and opens Action Panel right at the click point.
        let (sx, sy) = rt.find("sample:Safari").expect("Safari row");
        pointer_right_click(&mut rt, sx, sy);
        assert_eq!(
            rt.state.picked_app_item().map(|i| i.id.0.as_str()),
            Some("sample:Safari")
        );
        assert!(rt.state.is_action_panel_open());
        let rect = assert_action_panel_in_bounds(&rt);
        assert!(
            (rect[0] - sx).abs() < 2.0 && (rect[1] - sy).abs() < 2.0,
            "expected panel anchored near ({sx}, {sy}), got {rect:?}"
        );

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(!rt.state.is_action_panel_open());

        // Right-clicking Notes (lower row) selects Notes and clamps Action Panel inside window bounds.
        let (nx, ny) = rt.find("sample:Notes").expect("Notes row");
        pointer_right_click(&mut rt, nx, ny);
        assert_eq!(
            rt.state.picked_app_item().map(|i| i.id.0.as_str()),
            Some("sample:Notes")
        );
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);
        assert!(!rt.state.is_action_panel_open());

        // Double-clicking Safari launches it and closes the window.
        let (sx, sy) = rt.find("sample:Safari").expect("Safari row");
        pointer_double_click(&mut rt, sx, sy);
        let paths = rt.take_path_requests();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].path, PathBuf::from("/Applications/Safari.app"));
        assert_eq!(rt.shell_request, Some(Shell::Close));

        // Answer card: single-click selects without copying, right-click opens panel, double-click copies.
        rt.shell_request = None;
        rt.update(|s, _| {
            s.query = TextEdit::new("2 + 2");
            s.query.focused = true;
            s.recompute_filter_sync();
            s.picked = 1;
        });
        rt.frame(1.0);
        assert!(rt.state.answer.is_some());

        let (ax, ay) = rt.find("answer-card").expect("answer-card");
        pointer_click(&mut rt, ax, ay);
        assert_eq!(rt.state.picked, 0);
        assert!(board.text().is_none());
        assert_eq!(rt.shell_request, None);
        assert_eq!(rt.presented_focus_key(), Some("query"));

        pointer_right_click(&mut rt, ax, ay);
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);

        let (ax, ay) = rt.find("answer-card").expect("answer-card");
        pointer_double_click(&mut rt, ax, ay);
        assert_eq!(board.text().as_deref().map(String::as_str), Some("4"));
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn subview_rows_and_previews_mouse_interactions() {
        let state = test_launcher(apps::sample_apps(), "");
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.use_clipboard(&board);

        // 1. Snippets browse: single-click selects, right-click row/preview opens panel, double-click copies.
        rt.update(|s, tx| s.enter_snippets_mode(Some(tx)));
        rt.frame(0.016);
        let snip1_id = {
            let store = rt.state.snippet_store.lock().unwrap();
            let idx = rt.state.snippet_filtered[1];
            store.items()[idx].id.clone()
        };
        let snip0_id = {
            let store = rt.state.snippet_store.lock().unwrap();
            let idx = rt.state.snippet_filtered[0];
            store.items()[idx].id.clone()
        };
        let (s1x, s1y) = rt.find(&snip1_id).expect("snippet row 1");
        pointer_click(&mut rt, s1x, s1y);
        assert_eq!(rt.state.snippet_picked, 1);
        assert!(board.text().is_none());
        assert_eq!(rt.presented_focus_key(), Some("snip-query"));

        let (spx, spy) = rt.find("snip-preview").expect("snip-preview");
        pointer_right_click(&mut rt, spx, spy);
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.016);

        // First click selects snippet row 0, second click within double-click window copies it.
        let (s0x, s0y) = rt.find(&snip0_id).expect("snippet row 0");
        pointer_double_click(&mut rt, s0x, s0y);
        assert_eq!(rt.state.snippet_picked, 0);
        assert!(
            board.text().is_some(),
            "expected snippet copy on double-click"
        );
        assert_eq!(rt.shell_request, Some(Shell::Close));

        // 2. Quicklinks browse: single-click selects, right-click detail/row opens panel, double-click opens.
        rt.shell_request = None;
        rt.update(|s, tx| s.enter_quicklinks_mode(Some(tx)));
        rt.frame(1.0);
        let _ = url_open::take_requests();
        let (qx, qy) = rt.find("ql-row-1").expect("ql-row-1");
        pointer_click(&mut rt, qx, qy);
        assert_eq!(rt.state.ql.picked, 1);
        assert!(url_open::take_requests().is_empty());
        assert_eq!(rt.presented_focus_key(), Some("ql-query"));

        let (qdx, qdy) = rt.find("ql-detail").expect("ql-detail");
        pointer_right_click(&mut rt, qdx, qdy);
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);

        let (q0x, q0y) = rt.find("ql-row-0").expect("ql-row-0");
        pointer_double_click(&mut rt, q0x, q0y);
        assert_eq!(rt.state.ql.picked, 0);
        assert!(
            !url_open::take_requests().is_empty() || rt.state.ql.prompt.is_some(),
            "expected double-click on ql-row-0 to open or prompt"
        );

        // 3. Notes search: single-click selects, right-click preview opens panel, double-click opens note.
        rt.shell_request = None;
        rt.update(|s, tx| s.enter_notes_mode(Some(tx)));
        rt.frame(1.0);
        let (nx, ny) = rt.find("notes-search-row-1").expect("notes-search-row-1");
        pointer_click(&mut rt, nx, ny);
        assert_eq!(rt.state.notes_search.picked, 1);
        assert_eq!(rt.shell_request, None);
        assert_eq!(rt.presented_focus_key(), Some("notes-query"));

        let (npx, npy) = rt
            .find("notes-search-preview")
            .expect("notes-search-preview");
        pointer_right_click(&mut rt, npx, npy);
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);

        let (n0x, n0y) = rt.find("notes-search-row-0").expect("notes-search-row-0");
        pointer_double_click(&mut rt, n0x, n0y);
        assert_eq!(rt.state.notes_search.picked, 0);
        assert_eq!(rt.shell_request, Some(Shell::Close));

        // 4. Caffeinate durations: single-click selects, right-click opens panel, double-click activates.
        rt.shell_request = None;
        rt.update(|s, tx| s.enter_caffeinate_mode(Some(tx)));
        rt.frame(1.0);
        let (cx, cy) = rt.find("caff-row-1").expect("caff-row-1");
        pointer_click(&mut rt, cx, cy);
        assert_eq!(rt.state.caff.picked, 1);
        assert!(!rt.state.caffeine.state().active);
        assert_eq!(rt.presented_focus_key(), Some("caff-query"));

        let (c0x, c0y) = rt.find("caff-row-0").expect("caff-row-0");
        pointer_right_click(&mut rt, c0x, c0y);
        assert_eq!(rt.state.caff.picked, 0);
        assert!(rt.state.is_action_panel_open());
        assert_action_panel_in_bounds(&rt);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1.0);

        let (c0x, c0y) = rt.find("caff-row-0").expect("caff-row-0");
        pointer_double_click(&mut rt, c0x, c0y);
        assert!(rt.state.caffeine.state().active);
        assert_eq!(rt.shell_request, Some(Shell::Close));
    }

    #[test]
    fn sleep_timer_counts_down_then_runs_once() {
        let _ = system_cmd::take_requests();
        let mut s = test_launcher(Vec::new(), "");
        let t0 = 2_000_000_000;
        s.bedtime.fixed_now = Some(t0);
        s.prefs.sleep_routines = vec![launch_core::SleepRoutine {
            quit_browsers: false,
            pause_music: false,
            ..launch_core::SleepRoutine::default()
        }];
        s.set_sleep_timer(t0 + 30 * 60);

        let item = sleep_view::query_search_item(&s, "sleep in 45m").expect("timer row");
        assert_eq!(item.title, "Sleep in 45 min");
        assert_eq!(
            sleep_view::query_search_item(&s, "cancel sleep timer").map(|i| i.actions),
            Some(vec![Action::CancelSleepTimer])
        );

        // Last five minutes: the notch counts down, and +15 min moves it.
        s.bedtime.fixed_now = Some(t0 + 26 * 60);
        s.bedtime_tick();
        s.snooze_counting_down_routine();
        assert_eq!(s.bedtime.sleep_timer.map(|t| t.run_at), Some(t0 + 45 * 60));
        s.bedtime.fixed_now = Some(t0 + 45 * 60);
        s.bedtime_tick();
        assert!(s.bedtime.sleep_timer.is_none());
        let cmds = system_cmd::take_requests();
        assert_eq!(
            cmds.iter()
                .filter(|r| r.command == launch_core::SystemCommand::Sleep)
                .count(),
            1
        );
        s.bedtime_tick();
        assert!(system_cmd::take_requests().is_empty());

        // Skip on the notch cancels; one woken long after its time never runs.
        s.set_sleep_timer(t0 + 50 * 60);
        s.bedtime.fixed_now = Some(t0 + 48 * 60);
        s.bedtime_tick();
        s.skip_counting_down_routine();
        assert!(s.bedtime.sleep_timer.is_none());
        s.set_sleep_timer(t0 + 60 * 60);
        s.bedtime.fixed_now = Some(t0 + 90 * 60);
        s.bedtime_tick();
        assert!(s.bedtime.sleep_timer.is_none());
        assert!(system_cmd::take_requests().is_empty());
    }

    #[test]
    fn sleep_routine_runs_its_first_step_then_sleeps() {
        let _ = system_cmd::take_requests();
        let _ = routine_script::take_requests();
        let mut s = test_launcher(Vec::new(), "");
        s.start_routine(launch_core::SleepRoutine {
            run_first: "Wind Down".to_owned(),
            quit_browsers: false,
            pause_music: false,
            ..launch_core::SleepRoutine::default()
        });
        assert_eq!(
            routine_script::take_requests(),
            vec!["Wind Down".to_owned()]
        );
        let cmds = system_cmd::take_requests();
        assert!(
            cmds.iter()
                .any(|r| r.command == launch_core::SystemCommand::Sleep)
        );
    }

    #[test]
    fn system_commands_search_execute_immediate_and_prefs() {
        let _ = system_cmd::take_requests();
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);

        for (query, expected) in [
            ("lock screen", SystemCommand::LockScreen),
            ("log out", SystemCommand::LogOut),
            ("restart", SystemCommand::Restart),
            ("reboot", SystemCommand::Restart),
            ("shut down", SystemCommand::ShutDown),
            ("shutdown", SystemCommand::ShutDown),
            ("sleep", SystemCommand::Sleep),
            ("screen saver", SystemCommand::ScreenSaver),
            ("empty trash", SystemCommand::EmptyTrash),
            ("quit all", SystemCommand::QuitAllApps),
            ("hide all", SystemCommand::HideAllApps),
            ("show desktop", SystemCommand::HideAllApps),
        ] {
            if !system_cmd::supported(expected) {
                continue;
            }
            rt.update(|s, _| {
                s.query = TextEdit::new(query);
                s.recompute_filter_sync();
            });
            t += 0.016;
            rt.frame(t);
            let top = rt
                .state
                .picked_app_item()
                .unwrap_or_else(|| panic!("expected top match for '{query}'"));
            assert_eq!(top.kind, ItemKind::SystemCommand, "query '{query}'");
            assert_eq!(
                top.actions.first(),
                Some(&Action::SystemCommand(expected)),
                "query '{query}'"
            );
        }

        // On Linux and Windows the Restart hotkey asks first too: it opens on the command with
        // the confirm line instead of running it.
        if cfg!(any(target_os = "linux", target_os = "windows")) {
            rt.update(|s, tx| s.trigger_command_by_shortcut("system:restart", tx));
            t += 0.016;
            rt.frame(t);
            assert_eq!(
                rt.state.pending_system_confirm,
                Some(SystemCommand::Restart)
            );
            assert!(system_cmd::take_requests().is_empty());
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.state.pending_system_confirm, None);
            assert!(system_cmd::take_requests().is_empty());
        }

        // Enter executes non-immediate Restart without recording it in recents
        // (on Linux and Windows, session-ending commands ask for a second Enter unless
        // cancelled by Esc).
        rt.update(|s, _| {
            s.query = TextEdit::new("restart");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        if cfg!(any(target_os = "linux", target_os = "windows")) {
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.shell_request, None);
            assert_eq!(
                rt.state.pending_system_confirm,
                Some(SystemCommand::Restart)
            );
            assert!(system_cmd::take_requests().is_empty());

            // Escape cancels confirmation without closing the launcher.
            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.shell_request, None);
            assert_eq!(rt.state.pending_system_confirm, None);
            assert!(system_cmd::take_requests().is_empty());

            // Two Enters execute non-immediate Restart and close.
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(
                rt.state.pending_system_confirm,
                Some(SystemCommand::Restart)
            );
        }
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            system_cmd::take_requests(),
            vec![system_cmd::SystemCommandRequest {
                command: SystemCommand::Restart,
                immediate: false,
            }]
        );
        assert!(
            !rt.state
                .recents
                .entries
                .iter()
                .any(|e| e.id == "system:restart"),
            "system commands must not float into empty-query suggestions"
        );

        // Shift+Enter executes immediate Shut Down.
        rt.shell_request = None;
        rt.update(|s, _| {
            s.query = TextEdit::new("shut down");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            system_cmd::take_requests(),
            vec![system_cmd::SystemCommandRequest {
                command: SystemCommand::ShutDown,
                immediate: true,
            }]
        );

        // Action Panel offers "Log Out Immediately" for Log Out.
        rt.shell_request = None;
        rt.update(|s, _| {
            s.query = TextEdit::new("log out");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Command('k'),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.is_action_panel_open());
        rt.update(|s, _| {
            s.action_panel.query = TextEdit::new("Immediately");
            s.action_panel.picked = 0;
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            system_cmd::take_requests(),
            vec![system_cmd::SystemCommandRequest {
                command: SystemCommand::LogOut,
                immediate: true,
            }]
        );

        // Disabling and aliasing system commands via prefs works cleanly.
        rt.update(|s, _| {
            s.prefs.commands.insert(
                "system:sleep".to_owned(),
                CommandPref {
                    enabled: false,
                    alias: String::new(),
                    hotkey: String::new(),
                },
            );
            s.refresh_items_from_prefs();
            s.query = TextEdit::new("sleep");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        assert!(
            !rt.state
                .filtered
                .iter()
                .any(|&idx| rt.state.items[idx].id.0 == "system:sleep"),
            "disabled system:sleep must not appear in results"
        );

        rt.update(|s, _| {
            s.prefs.commands.insert(
                "system:sleep".to_owned(),
                CommandPref {
                    enabled: true,
                    alias: "zz".to_owned(),
                    hotkey: String::new(),
                },
            );
            s.refresh_items_from_prefs();
            s.query = TextEdit::new("zz");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            rt.state.picked_app_item().map(|i| i.id.0.as_str()),
            Some("system:sleep")
        );
    }

    #[test]
    fn emoji_picker_opens_navigates_grid_pins_tones_and_copies() {
        let tmp =
            std::env::temp_dir().join(format!("launch-app-emoji-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        let mut state = test_launcher(apps::sample_apps(), "emoji");
        state.data_dir = tmp.clone();
        let board = rune::clipboard::memory();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.use_clipboard(&board);
        let mut t = 0.0;
        rt.frame(t);

        assert_eq!(
            rt.state.picked_app_item().map(|item| item.title.as_str()),
            Some("Search Emoji & Symbols")
        );

        // Enter opens Emoji mode.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Emoji);

        // Type "point" into emoji search and rebuild grid.
        rt.update(|s, _| {
            s.emoji.query = TextEdit::new("point");
            s.emoji.query.focused = true;
            s.rebuild_emoji_grid(true);
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.emoji.flat_items.len() >= 10);
        assert_eq!(rt.state.emoji.picked, 0);

        // Right twice -> col 2; Down -> row 1 col 2 (index 10); Up -> row 0 col 2 (index 2).
        for key in [Key::Right, Key::Right] {
            rt.key(KeyEvent {
                key,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
        }
        assert_eq!(rt.state.emoji.picked, 2);

        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.emoji.picked, 10);

        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.emoji.picked, 2);

        // Select "🫵" and test skin tone cycling (⌘T) and pinning (⌘P).
        rt.update(|s, _| {
            let cat = launch_search::emoji::EmojiCatalog::default();
            if let Some(target_idx) = cat.index_of("🫵")
                && let Some(pos) = s
                    .emoji
                    .flat_items
                    .iter()
                    .position(|slot| slot.catalog_idx == target_idx)
            {
                s.emoji.picked = pos;
            }
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.emoji.picked_entry().map(|e| e.id), Some("🫵"));

        // ⌘T cycles skin tone -> Light ("🫵🏻").
        rt.key(KeyEvent {
            key: Key::Text("t".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            rt.state
                .emoji
                .picked_entry()
                .map(|e| e.glyph_for(rt.state.emoji.skin_tone())),
            Some("🫵🏻")
        );

        // ⌘P pins "🫵" and persists to <tmp>/emoji.json.
        rt.key(KeyEvent {
            key: Key::Text("p".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert!(tmp.join("emoji.json").exists());
        let reloaded = launch_search::emoji::EmojiStore::load(&tmp);
        assert!(reloaded.is_pinned("🫵"));
        assert_eq!(
            reloaded.skin_tone,
            launch_search::emoji::SkinTonePref::Light
        );

        // Tab cycles category from All to Pinned.
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            rt.state.emoji.category,
            launch_search::emoji::EmojiCategory::Pinned
        );

        // Esc 1 clears query ("point"), Esc 2 resets category to All, Esc 3 exits to Root.
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.emoji.query.text.is_empty());
        assert_eq!(rt.state.mode, LauncherMode::Emoji);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            rt.state.emoji.category,
            launch_search::emoji::EmojiCategory::All
        );
        assert_eq!(rt.state.mode, LauncherMode::Emoji);

        // Re-select pinned item and copy with ⌘C -> copies "🫵🏻" and closes panel.
        rt.key(KeyEvent {
            key: Key::Text("c".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(board.text().as_deref().map(String::as_str), Some("🫵🏻"));
        assert_eq!(rt.shell_request, Some(Shell::Close));

        // Esc from Emoji mode with empty query and All category exits to Root.
        rt.update(|s, _| s.enter_emoji_mode(None));
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Root);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn root_tab_opens_quick_ai_when_enabled_and_quicklinks_keep_priority() {
        let mut state = test_launcher(apps::sample_apps(), "explain rust lifetimes");
        state.prefs.ai.enabled = false;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        let mut t = 0.0;
        rt.frame(t);

        let has_hint = |rt: &Runtime<Launcher>| {
            rt.accessibility_tree()
                .nodes
                .iter()
                .any(|(_, n)| n.author_id() == Some("root-ask-ai-hint"))
        };
        assert!(!has_hint(&rt), "Ask AI pill stays hidden when disabled");

        rt.update(|s, _| {
            s.prefs.ai.enabled = true;
            s.answer = None;
        });
        t += 0.016;
        rt.frame(t);
        assert!(has_hint(&rt), "Ask AI [Tab] pill shows for non-empty query");

        // Tab opens Quick AI and creates the turn (no network call in tests).
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::QuickAi);
        assert_eq!(rt.state.ai.subview, AiSubview::Chat);
        assert!(rt.state.query.text.is_empty());
        let active = rt.state.ai.active.as_ref().expect("active conversation");
        assert_eq!(active.turns.len(), 1);
        assert_eq!(active.turns[0].prompt, "explain rust lifetimes");

        // Return to Root and pick a parameterized quicklink: Quicklink {argument} Tab still wins.
        rt.update(|s, tx| {
            s.exit_ai_mode(Some(tx));
            s.query = TextEdit::new("Rust std");
            s.query.focused = true;
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        assert!(
            rt.state.selected_quicklink_id().as_deref() == Some("ql-sample-docs"),
            "expected parameterized quicklink to be selected"
        );
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert!(
            rt.state.ql.prompt.is_some(),
            "Tab should enter Quicklink argument prompt before Quick AI"
        );
    }

    #[test]
    fn quick_ai_streaming_stop_retry_and_stale_generation() {
        let mut state = test_launcher(apps::sample_apps(), "");
        state.use_latest = true;
        state.prefs.ai.enabled = false;
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        let mut t = 0.0;
        rt.frame(t);

        // Disabled error message.
        rt.update(|s, tx| {
            s.enter_ai_mode(Some("hello".to_owned()), Some(tx));
        });
        t += 0.016;
        rt.frame(t);
        let err = rt
            .state
            .ai
            .active
            .as_ref()
            .and_then(|c| c.turns.last())
            .and_then(|turn| turn.error.as_deref());
        assert!(
            err.is_some_and(|m| m.contains("Quick AI is off")),
            "expected disabled error, got {err:?}"
        );
        assert!(!rt.state.ai.is_streaming());

        // Missing API key for OpenAI preset surfaces Settings error.
        rt.update(|s, tx| {
            s.prefs.ai.enabled = true;
            s.prefs.ai.provider = launch_core::AiProviderPreset::OpenAi;
            s.new_ai_chat(Some(tx));
            s.submit_ai_prompt("needs key".to_owned(), Some(tx));
        });
        t += 0.016;
        rt.frame(t);
        let key_err = rt
            .state
            .ai
            .active
            .as_ref()
            .and_then(|c| c.turns.last())
            .and_then(|turn| turn.error.as_deref());
        assert!(
            key_err.is_some_and(|m| m.contains("API key") && m.contains("Settings")),
            "expected missing API key error, got {key_err:?}"
        );

        // Ollama requires no API key -> enters streaming state (generation 1), ignores stale chunks.
        rt.update(|s, tx| {
            s.prefs.ai.provider = launch_core::AiProviderPreset::Ollama;
            s.prefs.ai.model = "llama3.2".to_owned();
            s.new_ai_chat(Some(tx));
            s.submit_ai_prompt("Summarize Rust".to_owned(), Some(tx));
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.ai.is_streaming());

        rt.update(|s, _| {
            s.on_ai_delta(999, "stale chunk ".to_owned());
            s.on_ai_delta(1, "Ownership ensures memory safety.".to_owned());
            s.on_ai_finished(999, Err("stale failure".to_owned()));
        });
        t += 0.016;
        rt.frame(t);
        assert!(rt.state.ai.is_streaming());
        assert_eq!(
            rt.state
                .ai
                .active
                .as_ref()
                .and_then(|c| c.turns.last())
                .map(|turn| (turn.response.as_str(), turn.error.as_deref())),
            Some(("Ownership ensures memory safety.", None))
        );

        rt.update(|s, _| {
            s.on_ai_finished(1, Ok(()));
        });
        t += 0.016;
        rt.frame(t);
        assert!(!rt.state.ai.is_streaming());
        assert_eq!(rt.state.ai.store.lock().unwrap().len(), 1);

        // Follow-up streams (generation 2), can be stopped, and retried (generation 3).
        rt.update(|s, tx| {
            s.submit_ai_prompt("Give an example".to_owned(), Some(tx));
        });
        assert!(rt.state.ai.is_streaming());
        rt.update(|s, _| {
            s.on_ai_delta(2, "Partial".to_owned());
            s.stop_ai_stream();
        });
        assert!(!rt.state.ai.is_streaming());
        assert_eq!(rt.state.ai.flash.as_deref(), Some("Stopped"));

        rt.update(|s, tx| {
            s.retry_last_ai_turn(Some(tx));
        });
        assert!(rt.state.ai.is_streaming());
        let turns = &rt.state.ai.active.as_ref().unwrap().turns;
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[1].prompt, "Give an example");
        assert!(turns[1].response.is_empty());
    }

    #[test]
    fn quick_ai_history_browse_pin_filter_resume_and_delete() {
        let fixed_now = scene_fixed_now().timestamp().as_second();
        let mut state = test_launcher(apps::sample_apps(), "");
        state.prefs.ai.enabled = true;
        *state.ai.store.lock().unwrap() =
            AiConversationStore::in_memory(launch_ai::sample_conversations(fixed_now));
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        let mut t = 0.0;
        rt.frame(t);

        rt.update(|s, tx| s.enter_ai_history_mode(Some(tx)));
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::QuickAi);
        assert_eq!(rt.state.ai.subview, AiSubview::History);
        assert_eq!(rt.state.ai.history_filtered.len(), 3);

        // Fuzzy search narrows to matching conversation.
        rt.update(|s, _| {
            s.ai.history_query = TextEdit::new("tokyo");
            s.ai.history_query.focused = true;
            s.recompute_ai_history_filter();
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.history_filtered.len(), 1);

        // Clear search and Tab to toggle Pinned filter.
        rt.update(|s, _| {
            s.ai.history_query.clear();
            s.ai.history_query.focused = true;
            s.recompute_ai_history_filter();
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.history_filter, ai_view::AiHistoryFilter::Pinned);
        assert_eq!(rt.state.ai.history_filtered.len(), 1);

        rt.key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.history_filter, ai_view::AiHistoryFilter::All);
        assert_eq!(rt.state.ai.history_filtered.len(), 3);

        // Move down to unpinned conversation and press ⌘P to pin it.
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Text("p".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.store.lock().unwrap().pinned_count(), 2);

        // Enter opens the selected conversation in Chat.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.subview, AiSubview::Chat);
        assert!(rt.state.ai.active.is_some());

        // ⌘H returns to History, and ⌘⌫ deletes the selected conversation.
        rt.key(KeyEvent {
            key: Key::Text("h".into()),
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.subview, AiSubview::History);
        rt.key(KeyEvent {
            key: Key::Backspace,
            mods: Mods {
                cmd: true,
                ..Mods::default()
            },
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.ai.store.lock().unwrap().len(), 2);
    }

    #[test]
    fn close_focus_policy_distinguishes_dismiss_launch_and_own_window() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.0);
        assert_eq!(rt.state.close_focus_policy, CloseFocusPolicy::LeaveFocus);

        rt.update(reset_and_close);
        assert_eq!(
            rt.state.close_focus_policy,
            CloseFocusPolicy::RestorePrevious
        );
        rt.state.on_launcher_closed();
        assert_eq!(rt.state.close_focus_policy, CloseFocusPolicy::LeaveFocus);

        rt.update(reset_and_close_launching);
        assert_eq!(
            rt.state.close_focus_policy,
            CloseFocusPolicy::DeactivateIfPanelKey
        );
        rt.state.on_launcher_closed();
        assert_eq!(rt.state.close_focus_policy, CloseFocusPolicy::LeaveFocus);

        rt.update(reset_and_close_for_own_window);
        assert_eq!(rt.state.close_focus_policy, CloseFocusPolicy::LeaveFocus);
        rt.frame(0.016);

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            rt.state.close_focus_policy,
            CloseFocusPolicy::RestorePrevious
        );
    }

    #[cfg(target_os = "macos")]
    fn open_spaces(rt: &mut Runtime<Launcher>, t: &mut f64) {
        rt.shell_request = None;
        rt.update(|s, _| {
            s.query = TextEdit::new("mission control");
            s.recompute_filter_sync();
        });
        *t += 0.016;
        rt.frame(*t);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        *t += 0.016;
        rt.frame(*t);
        assert_eq!(rt.state.mode, LauncherMode::Spaces);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spaces_overview_goes_to_windows_and_desktops() {
        use crate::yabai::{Cmd, Plan};
        let press = |rt: &mut Runtime<Launcher>, t: &mut f64, key: Key, mods: Mods| {
            rt.key(KeyEvent { key, mods });
            *t += 0.016;
            rt.frame(*t);
        };
        let _ = spaces_view::take_recorded();
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);

        // Opens on the sample desktops with the current one selected.
        open_spaces(&mut rt, &mut t);
        assert!(rt.find("space-card-1").is_some());
        assert!(rt.find("space-card-7").is_some(), "second display");
        assert_eq!(rt.state.spaces.sel.space, 1);

        // A click on an app focuses that window and hides.
        let (x, y) = rt.find("space-win-822").expect("Safari on desktop 2");
        pointer_click(&mut rt, x, y);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::FocusWindow(822))]
        );

        // → then ↵ goes to the next desktop.
        open_spaces(&mut rt, &mut t);
        press(&mut rt, &mut t, Key::Right, Mods::default());
        assert_eq!(rt.state.spaces.sel.space, 2);
        press(&mut rt, &mut t, Key::Enter, Mods::default());
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::FocusSpace(2))]
        );

        // ↓ moves down a row (to the second display); ↵ on the current desktop only hides.
        open_spaces(&mut rt, &mut t);
        press(&mut rt, &mut t, Key::Down, Mods::default());
        assert_eq!(rt.state.spaces.sel.space, 6);
        press(&mut rt, &mut t, Key::Up, Mods::default());
        assert_eq!(rt.state.spaces.sel.space, 1);
        press(&mut rt, &mut t, Key::Enter, Mods::default());
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert!(spaces_view::take_recorded().is_empty());

        // Tab steps through the desktop's windows; ↵ focuses the selected one.
        open_spaces(&mut rt, &mut t);
        press(&mut rt, &mut t, Key::Tab, Mods::default());
        let first = rt.state.spaces.sel.window.expect("a window on desktop 1");
        press(&mut rt, &mut t, Key::Tab, Mods::default());
        assert_ne!(rt.state.spaces.sel.window, Some(first));
        press(
            &mut rt,
            &mut t,
            Key::Tab,
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        assert_eq!(rt.state.spaces.sel.window, Some(first));
        press(&mut rt, &mut t, Key::Enter, Mods::default());
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::FocusWindow(first))]
        );

        // Typing filters; arrows step between matches; Esc clears, then leaves.
        open_spaces(&mut rt, &mut t);
        rt.update(|s, _| {
            s.spaces.query = TextEdit::new("safari");
            s.spaces_query_changed();
        });
        t += 0.016;
        rt.frame(t);
        let hits = rt.state.spaces.hits();
        assert_eq!(hits.len(), 3);
        assert_eq!(rt.state.spaces.sel, hits[0]);
        press(&mut rt, &mut t, Key::Down, Mods::default());
        assert_eq!(rt.state.spaces.sel, hits[1]);
        press(&mut rt, &mut t, Key::Up, Mods::default());
        press(&mut rt, &mut t, Key::Up, Mods::default());
        assert_eq!(rt.state.spaces.sel, hits[2], "wraps around");
        press(&mut rt, &mut t, Key::Escape, Mods::default());
        assert!(rt.state.spaces.query.text.is_empty());
        assert_eq!(rt.state.mode, LauncherMode::Spaces);
        press(&mut rt, &mut t, Key::Escape, Mods::default());
        assert_eq!(rt.state.mode, LauncherMode::Root);
        assert!(spaces_view::take_recorded().is_empty());

        // ⌘K opens the actions; Esc closes them and stays.
        open_spaces(&mut rt, &mut t);
        press(
            &mut rt,
            &mut t,
            Key::Command('k'),
            Mods {
                cmd: true,
                ..Mods::default()
            },
        );
        assert!(rt.state.is_action_panel_open());
        press(&mut rt, &mut t, Key::Escape, Mods::default());
        assert!(!rt.state.is_action_panel_open());
        assert_eq!(rt.state.mode, LauncherMode::Spaces);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spaces_sends_windows_between_desktops_and_runs_actions() {
        use crate::yabai::{Cmd, Plan};
        use spaces_view::SpacesAction;
        let press = |rt: &mut Runtime<Launcher>, t: &mut f64, key: Key, mods: Mods| {
            rt.key(KeyEvent { key, mods });
            *t += 0.016;
            rt.frame(*t);
        };
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let toast = |rt: &Runtime<Launcher>| rt.state.spaces.toast.as_ref().map(|t| t.0.clone());
        let _ = spaces_view::take_recorded();
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);
        open_spaces(&mut rt, &mut t);

        // ⌃3 needs a window.
        press(&mut rt, &mut t, Key::Text("3".into()), ctrl);
        assert_eq!(
            toast(&rt).as_deref(),
            Some("Select a window first with Tab")
        );
        assert!(spaces_view::take_recorded().is_empty());

        // Tab picks one; ⌃3 sends it to "chat" and says so.
        press(&mut rt, &mut t, Key::Tab, Mods::default());
        let id = rt.state.spaces.sel.window.expect("a window");
        let app = rt
            .state
            .spaces
            .snap
            .as_ref()
            .unwrap()
            .window(id)
            .unwrap()
            .app
            .clone();
        press(&mut rt, &mut t, Key::Text("3".into()), ctrl);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::SendToSpace {
                window: id,
                space: 3
            })]
        );
        assert_eq!(toast(&rt), Some(format!("{app} moved to chat")));
        assert_eq!(rt.state.mode, LauncherMode::Spaces, "stays open");

        // Not into a full-screen desktop, and not to its own desktop.
        press(&mut rt, &mut t, Key::Text("5".into()), ctrl);
        assert_eq!(
            toast(&rt).as_deref(),
            Some("yabai can’t move windows into a full-screen space")
        );
        press(&mut rt, &mut t, Key::Text("1".into()), ctrl);
        assert!(spaces_view::take_recorded().is_empty());

        // ⌘K on a window offers Move to each other desktop with its ⌃ digit.
        let (_, items) = spaces_view::spaces_panel_actions(&rt.state);
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Move to web"));
        assert!(!labels.contains(&"Move to Full screen"));
        assert!(!labels.contains(&"Move to code"));
        let web = items.iter().find(|i| i.label == "Move to web").unwrap();
        assert_eq!(web.keycaps, &["⌃", "2"]);
        assert!(labels.contains(&"Close Window"));

        // Dragging Safari onto desktop 3's name sends it there (and doesn't go to it).
        let (x, y) = rt.find("space-win-822").expect("Safari");
        let [kx, ky, kw, kh] = rt.presented("space-card-3").expect("desktop 3").0;
        let (cx, cy) = (kx + kw / 2.0, ky + kh - 8.0);
        rt.pointer_down(x, y);
        t += 0.016;
        rt.frame(t);
        for k in 1..=6 {
            let f = k as f32 / 6.0;
            rt.pointer_move(x + (cx - x) * f, y + (cy - y) * f);
            t += 0.016;
            rt.frame(t);
        }
        assert!(
            rt.find("spaces-ghost").is_some(),
            "a ghost follows the pointer"
        );
        assert_eq!(rt.state.spaces.sel.window, Some(822));
        rt.pointer_up(cx, cy);
        t += 0.016;
        rt.frame(t);
        assert!(rt.find("spaces-ghost").is_none());
        assert_eq!(rt.shell_request, None, "a drag doesn't go to the window");
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::SendToSpace {
                window: 822,
                space: 3
            })]
        );

        // Onto another desktop's window: near its edge puts it beside, its middle swaps.
        let drag_to = |rt: &mut Runtime<Launcher>, t: &mut f64, (tx, ty): (f32, f32)| {
            rt.pointer_down(x, y);
            *t += 0.016;
            rt.frame(*t);
            for k in 1..=5 {
                let f = k as f32 / 5.0;
                rt.pointer_move(x + (tx - x) * f, y + (ty - y) * f);
                *t += 0.016;
                rt.frame(*t);
            }
            rt.pointer_up(tx, ty);
            *t += 0.016;
            rt.frame(*t);
        };
        let [mx, my, mw, mh] = rt.presented("space-map-3").expect("desktop 3's map").0;
        // Mail is the right half of desktop 3: drop near its right edge.
        rt.pointer_down(x, y);
        rt.frame(t + 0.016);
        rt.pointer_move(mx + mw * 0.9, my + mh * 0.5);
        rt.frame(t + 0.032);
        rt.pointer_move(mx + mw * 0.97, my + mh * 0.5);
        t += 0.048;
        rt.frame(t);
        assert!(
            rt.find("space-zone-3").is_some(),
            "the drop zone shows on desktop 3"
        );
        rt.pointer_up(mx + mw * 0.97, my + mh * 0.5);
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::Place {
                window: 822,
                target: 850,
                dir: crate::yabai::Dir::East
            }]
        );
        assert_eq!(toast(&rt).as_deref(), Some("Safari moved to chat"));
        // Messages is the left half: its middle swaps.
        drag_to(&mut rt, &mut t, (mx + mw * 0.25, my + mh * 0.5));
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::Swap(822, 843))]
        );
        // An empty desktop has nothing to land on: the window just goes there.
        let [ex, ey, ew, eh] = rt.presented("space-map-4").expect("desktop 4's map").0;
        drag_to(&mut rt, &mut t, (ex + ew / 2.0, ey + eh / 2.0));
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::SendToSpace {
                window: 822,
                space: 4
            })]
        );
        assert_eq!(rt.shell_request, None);

        // Dropping on a full-screen desktop is refused.
        let (fx, fy) = rt.find("space-card-5").expect("full screen");
        rt.pointer_down(x, y);
        rt.frame(t + 0.016);
        rt.pointer_move(fx, fy);
        rt.frame(t + 0.032);
        rt.pointer_move(fx + 1.0, fy);
        rt.frame(t + 0.048);
        rt.pointer_up(fx + 1.0, fy);
        t += 0.064;
        rt.frame(t);
        assert!(spaces_view::take_recorded().is_empty());

        // Desktop actions run on the selected desktop.
        rt.update(|s, tx| {
            s.spaces.sel = spaces_view::Sel {
                space: 2,
                window: None,
            };
            spaces_view::execute_spaces_action(s, SpacesAction::Rotate, tx);
            spaces_view::execute_spaces_action(
                s,
                SpacesAction::Layout(crate::yabai::model::Layout::Stack),
                tx,
            );
        });
        assert_eq!(
            spaces_view::take_recorded(),
            vec![
                Plan::One(Cmd::Rotate(2)),
                Plan::One(Cmd::SetLayout(2, crate::yabai::model::Layout::Stack))
            ]
        );

        // Remove Desktop asks first: Esc keeps it, ↵ removes it.
        rt.update(|s, tx| spaces_view::execute_spaces_action(s, SpacesAction::RemoveDesktop, tx));
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.spaces.confirm, Some(2));
        press(&mut rt, &mut t, Key::Escape, Mods::default());
        assert_eq!(rt.state.spaces.confirm, None);
        assert_eq!(rt.state.mode, LauncherMode::Spaces);
        assert!(spaces_view::take_recorded().is_empty());
        rt.update(|s, tx| spaces_view::execute_spaces_action(s, SpacesAction::RemoveDesktop, tx));
        press(&mut rt, &mut t, Key::Enter, Mods::default());
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::DestroySpace(2))]
        );
        assert_eq!(rt.shell_request, None);

        // Full-screen desktops can't be rearranged or removed.
        rt.update(|s, tx| {
            s.spaces.sel = spaces_view::Sel {
                space: 5,
                window: None,
            };
            spaces_view::execute_spaces_action(s, SpacesAction::Balance, tx);
        });
        assert!(spaces_view::take_recorded().is_empty());
        let (_, items) = spaces_view::spaces_panel_actions(&rt.state);
        assert!(!items.iter().any(|i| i.label == "Remove Desktop"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spaces_arrange_resizes_places_swaps_and_moves_windows() {
        use crate::yabai::layout;
        use crate::yabai::{Cmd, Dir, Edge, Plan};
        let press = |rt: &mut Runtime<Launcher>, t: &mut f64, key: Key, mods: Mods| {
            rt.key(KeyEvent { key, mods });
            *t += 0.016;
            rt.frame(*t);
        };
        let cmd = |_: char| Mods {
            cmd: true,
            ..Mods::default()
        };
        let toast = |rt: &Runtime<Launcher>| rt.state.spaces.toast.as_ref().map(|t| t.0.clone());
        // Drags from (x, y) by (dx, dy) in a few steps.
        let drag =
            |rt: &mut Runtime<Launcher>, t: &mut f64, (x, y): (f32, f32), dx: f32, dy: f32| {
                rt.pointer_down(x, y);
                *t += 0.016;
                rt.frame(*t);
                for k in 1..=5 {
                    let f = k as f32 / 5.0;
                    rt.pointer_move(x + dx * f, y + dy * f);
                    *t += 0.016;
                    rt.frame(*t);
                }
                rt.pointer_up(x + dx, y + dy);
                *t += 0.016;
                rt.frame(*t);
            };
        let _ = spaces_view::take_recorded();
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);
        open_spaces(&mut rt, &mut t);

        // ⌘E arranges the selected desktop; Esc goes back to the overview.
        press(&mut rt, &mut t, Key::Command('e'), cmd('e'));
        assert_eq!(rt.state.spaces.view, spaces_view::View::Arrange);
        assert!(rt.find("arr-map").is_some());
        assert!(rt.find("arr-strip").is_some());
        assert!(rt.find("arr-row-801").is_some(), "the side list");

        // Dragging the vertical split line resizes Zed by its right edge.
        let snap = rt.state.spaces.snap.clone().unwrap();
        let lines = layout::dividers(&snap, 1).expect("lines on desktop 1");
        let k = lines
            .iter()
            .position(|l| l.vertical)
            .expect("a vertical line");
        let handle = rt.find(&format!("arr-div-{k}")).expect("its handle");
        rt.pointer_down(handle.0, handle.1);
        rt.frame(t + 0.016);
        rt.pointer_move(handle.0 + 20.0, handle.1);
        rt.frame(t + 0.032);
        rt.pointer_move(handle.0 + 40.0, handle.1);
        t += 0.048;
        rt.frame(t);
        assert!(
            rt.state.spaces.gesture.is_some(),
            "the line follows the pointer"
        );
        rt.pointer_up(handle.0 + 40.0, handle.1);
        t += 0.016;
        rt.frame(t);
        match spaces_view::take_recorded().as_slice() {
            [
                Plan::One(Cmd::Resize {
                    window: 801,
                    edge: Edge::Right,
                    delta,
                }),
            ] => assert!(*delta > 40, "map points are scaled to the display: {delta}"),
            other => panic!("expected a resize, got {other:?}"),
        }
        // The windows stay where they were let go until yabai answers.
        assert!(rt.state.spaces.gesture.is_none());

        // Dropping Zed near the right edge of the lower Terminal places it right of it.
        let rect = |rt: &Runtime<Launcher>, key: &str| rt.presented(key).expect(key).0;
        let zed = rt.find("arr-win-801").unwrap();
        let [x, y, w, h] = rect(&rt, "arr-win-815");
        drag(
            &mut rt,
            &mut t,
            zed,
            x + w * 0.95 - zed.0,
            y + h * 0.5 - zed.1,
        );
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::Place {
                window: 801,
                target: 815,
                dir: Dir::East
            }]
        );
        assert_eq!(rt.shell_request, None, "a drag doesn't go to the window");
        // …and in its middle swaps them.
        let zed = rt.find("arr-win-801").unwrap();
        let mid = rt.find("arr-win-815").unwrap();
        drag(&mut rt, &mut t, zed, mid.0 - zed.0, mid.1 - zed.1);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::Swap(801, 815))]
        );

        // Shift+arrow swaps with the neighbour; Option+arrow moves the line beside it.
        rt.update(|s, _| {
            s.spaces.sel = spaces_view::Sel {
                space: 1,
                window: Some(801),
            }
        });
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        press(&mut rt, &mut t, Key::Right, shift);
        assert!(matches!(
            spaces_view::take_recorded().as_slice(),
            [Plan::One(Cmd::Swap(801, 808 | 815))]
        ));
        press(&mut rt, &mut t, Key::Right, alt);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![Plan::One(Cmd::Resize {
                window: 801,
                edge: Edge::Right,
                delta: 60
            })]
        );
        press(&mut rt, &mut t, Key::Up, alt);
        assert_eq!(
            toast(&rt).as_deref(),
            Some("Nothing to resize in that direction")
        );
        assert!(spaces_view::take_recorded().is_empty());

        // ↓ steps through the windows; a desktop in the strip is picked, not gone to.
        press(&mut rt, &mut t, Key::Down, Mods::default());
        assert_ne!(rt.state.spaces.sel.window, Some(801));
        let web = rt.find("space-card-2").expect("desktop 2 in the strip");
        pointer_click(&mut rt, web.0, web.1 + 30.0);
        assert_eq!(rt.state.spaces.sel.space, 2);
        assert_eq!(rt.state.spaces.view, spaces_view::View::Arrange);
        assert_eq!(rt.shell_request, None);
        assert!(spaces_view::take_recorded().is_empty());

        // Floating Notes: drag to move it, its corner to resize it.
        t += 0.016;
        rt.frame(t);
        let notes = rt.find("arr-win-836").expect("floating Notes");
        drag(&mut rt, &mut t, notes, -30.0, -20.0);
        match spaces_view::take_recorded().as_slice() {
            [Plan::One(Cmd::MoveTo { window: 836, x, y })] => {
                assert!(*x < 540 && *y < 600, "moved up and left: {x}, {y}");
            }
            other => panic!("expected a move, got {other:?}"),
        }
        let corner = rt.find("arr-corner-836").expect("its corner");
        drag(&mut rt, &mut t, corner, 25.0, 15.0);
        match spaces_view::take_recorded().as_slice() {
            [Plan::One(Cmd::SizeTo { window: 836, w, h })] => {
                assert!(*w > 440 && *h > 330, "grew: {w} × {h}");
            }
            other => panic!("expected a resize, got {other:?}"),
        }

        // Layout and desktop buttons in the side panel.
        let (bx, by) = rt.find("arr-layout-stacked").expect("Stacked");
        pointer_click(&mut rt, bx, by);
        let (bx, by) = rt.find("arr-op-balance").expect("Balance");
        pointer_click(&mut rt, bx, by);
        assert_eq!(
            spaces_view::take_recorded(),
            vec![
                Plan::One(Cmd::SetLayout(2, crate::yabai::model::Layout::Stack)),
                Plan::One(Cmd::Balance(2))
            ]
        );

        // Esc goes back; full-screen desktops can't be arranged.
        press(&mut rt, &mut t, Key::Escape, Mods::default());
        assert_eq!(rt.state.spaces.view, spaces_view::View::Overview);
        assert_eq!(rt.state.mode, LauncherMode::Spaces);
        rt.update(|s, _| {
            s.spaces.sel = spaces_view::Sel {
                space: 5,
                window: None,
            }
        });
        press(&mut rt, &mut t, Key::Command('e'), cmd('e'));
        assert_eq!(rt.state.spaces.view, spaces_view::View::Overview);
        assert_eq!(
            toast(&rt).as_deref(),
            Some("yabai can’t rearrange a full-screen desktop")
        );

        // The Arrange button on the selected desktop's card.
        rt.update(|s, _| {
            s.spaces.sel = spaces_view::Sel {
                space: 3,
                window: None,
            }
        });
        t += 0.016;
        rt.frame(t);
        let (ax, ay) = rt.find("space-arrange-3").expect("Arrange on desktop 3");
        pointer_click(&mut rt, ax, ay);
        assert_eq!(rt.state.spaces.view, spaces_view::View::Arrange);
        assert_eq!(rt.state.spaces.sel.space, 3);
        assert_eq!(rt.shell_request, None);
        assert!(spaces_view::take_recorded().is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spaces_not_running_offers_try_again() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        rt.update(|s, _| spaces_view::load_spaces_off_scene(s));
        rt.frame(0.016);
        assert!(rt.find("space-card-1").is_none());
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.032);
        assert_eq!(rt.shell_request, None, "stays open");
        assert!(rt.find("space-card-1").is_some(), "tried again");
    }

    #[test]
    fn update_banner_suggests_waits_and_opens_the_release_page() {
        let _ = crate::url_open::take_requests();
        let mut state = test_launcher(apps::sample_apps(), "");
        let dir =
            std::env::temp_dir().join(format!("launch-app-update-banner-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        state.data_dir = dir.clone();
        state.updates.pretend_available("99.0.0", None);
        state.refresh_items_from_prefs();
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);
        assert!(rt.find("update-banner").is_some());

        // Enter on the home screen still runs the first suggestion, never the update.
        assert_ne!(
            rt.state
                .picked_app_item()
                .and_then(|i| i.actions.first().cloned()),
            Some(Action::UpdateLaunch)
        );

        // "Later" hides the banner; typing "update" still offers it.
        let (x, y) = rt.find("update-later").expect("update-later");
        pointer_click(&mut rt, x, y);
        t += 0.016;
        rt.frame(t);
        assert!(rt.find("update-banner").is_none());
        rt.update(|s, _| {
            s.query = TextEdit::new("update launch");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        let picked = rt.state.picked_app_item().expect("picked").clone();
        assert_eq!(picked.title, "Update Launch to 99.0.0");

        // This copy can't replace itself (a cargo build), so it opens the release page.
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        let opened = crate::url_open::take_requests();
        assert_eq!(opened.len(), 1);
        assert_eq!(
            opened[0].target,
            launch_quicklinks::OpenTarget::Url(format!(
                "{}/tag/v99.0.0",
                launch_core::LAUNCH_RELEASES_URL
            ))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_hypr_screens_commands_workspace_jump_and_error_banner() {
        let _ = hypr_view::take_recorded_actions();
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.on_key = Some(Launcher::handle_window_key);
        let mut t = 0.0;
        rt.frame(t);

        // Config errors banner appears on empty root query when errors > 0 and opens ConfigErrors.
        rt.update(|s, _| {
            s.hypr_config_errors = 2;
        });
        t += 0.016;
        rt.frame(t);
        let (bx, by) = rt
            .find("hypr-config-errors-banner")
            .expect("hypr-config-errors-banner");
        pointer_click(&mut rt, bx, by);
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Hypr);
        assert_eq!(rt.state.hypr.list, hypr_view::HyprList::ConfigErrors);
        assert!(!rt.state.hypr.rows.is_empty());

        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.mode, LauncherMode::Root);
        rt.update(|s, _| {
            s.hypr_config_errors = 0;
        });
        t += 0.016;
        rt.frame(t);

        // Every Hyprland list command opens its screen from root search with sample rows.
        for (query, expected) in [
            ("switch windows", hypr_view::HyprList::Windows),
            ("key bindings", hypr_view::HyprList::Binds),
            ("workspaces", hypr_view::HyprList::Workspaces),
            ("window actions", hypr_view::HyprList::WindowActions),
            ("keyboard layouts", hypr_view::HyprList::Layouts),
            ("wallpapers", hypr_view::HyprList::Wallpapers),
            ("hyprland config", hypr_view::HyprList::ConfigErrors),
        ] {
            rt.shell_request = None;
            rt.update(|s, _| {
                s.query = TextEdit::new(query);
                s.recompute_filter_sync();
            });
            t += 0.016;
            rt.frame(t);
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.state.mode, LauncherMode::Hypr, "query '{query}'");
            assert_eq!(rt.state.hypr.list, expected, "query '{query}'");
            assert!(
                !rt.state.hypr.rows.is_empty(),
                "expected sample rows for '{query}'"
            );
            assert!(
                rt.find("hypr-row-0").is_some(),
                "expected row 0 for '{query}'"
            );

            if expected == hypr_view::HyprList::Windows {
                // ⌘K opens the row action panel; Esc closes panel without leaving Hypr mode.
                rt.key(KeyEvent {
                    key: Key::Command('k'),
                    mods: Mods {
                        cmd: true,
                        ..Mods::default()
                    },
                });
                t += 0.016;
                rt.frame(t);
                assert!(rt.state.is_action_panel_open());
                rt.key(KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                });
                t += 0.016;
                rt.frame(t);
                assert!(!rt.state.is_action_panel_open());
                assert_eq!(rt.state.mode, LauncherMode::Hypr);
            }

            rt.key(KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.state.mode, LauncherMode::Root, "Esc exits '{query}'");
        }

        // Pressing Enter in Switch Windows records focusing the picked window and closes.
        let _ = hypr_view::take_recorded_actions();
        rt.update(|s, _| {
            s.query = TextEdit::new("switch windows");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        rt.shell_request = None;
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(rt.state.mode, LauncherMode::Root);
        let actions = hypr_view::take_recorded_actions();
        assert!(matches!(
            actions.as_slice(),
            [hypr_view::RowAction::Window(
                addr,
                crate::hyprland::windows::WindowAction::Focus
            )] if addr == "0x1"
        ));

        // Dynamic "ws 3" query places Go to Workspace 3 at top and runs it.
        rt.shell_request = None;
        rt.update(|s, _| {
            s.query = TextEdit::new("ws 3");
            s.recompute_filter_sync();
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            rt.state.picked_app_item().map(|i| i.title.as_str()),
            Some("Go to Workspace 3")
        );
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.shell_request, Some(Shell::Close));
        assert_eq!(
            hypr_view::take_recorded_actions(),
            vec![hypr_view::RowAction::Run("FocusWorkspace(3)".to_owned())]
        );

        // Quick Hyprland commands execute and record cleanly from Root.
        for (query, expected_debug) in [
            ("toggle gaps", "ToggleGaps"),
            ("toggle animations", "ToggleAnimations"),
            ("reload hyprland config", "ReloadConfig"),
            ("toggle scratchpad", "ToggleScratchpad"),
            ("toggle night light", "ToggleNightLight { kelvin: 4000 }"),
        ] {
            rt.shell_request = None;
            rt.update(|s, _| {
                s.query = TextEdit::new(query);
                s.recompute_filter_sync();
            });
            t += 0.016;
            rt.frame(t);
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            });
            t += 0.016;
            rt.frame(t);
            assert_eq!(rt.shell_request, Some(Shell::Close), "query '{query}'");
            assert_eq!(
                hypr_view::take_recorded_actions(),
                vec![hypr_view::RowAction::Run(expected_debug.to_owned())],
                "query '{query}'"
            );
        }
    }

    #[test]
    fn empty_launcher_space_moves_the_panel_but_the_query_keeps_its_press() {
        let state = test_launcher(apps::sample_apps(), "");
        let mut rt = Runtime::new(
            state,
            launcher_view,
            (LAUNCHER_WIDTH, LAUNCHER_HEIGHT),
            Env::new(true, 2.0),
        );
        rt.frame(0.016);
        rt.frame(1.0);
        let press = |rt: &mut Runtime<Launcher>, x: f32, y: f32| {
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            // Linux waits for the pointer to travel past Rune's drag threshold (8 pt) before
            // moving the window; macOS and Windows start on the press. Move on every platform.
            rt.pointer_move(x + 10.0, y);
            let action = rt.take_titlebar_action();
            rt.pointer_up(x + 10.0, y);
            action
        };
        // The empty strip under the results and the footer's left side: nothing takes those
        // presses, so they move the panel (before, only the strip above the query did).
        for (x, y) in [(100.0, 420.0), (20.0, 450.0)] {
            assert_eq!(
                press(&mut rt, x, y),
                Some(rune::TitlebarAction::Drag),
                "({x}, {y})"
            );
            rt.frame(2.0);
        }
        rt.frame(1.0);
        let ([qx, qy, qw, qh], _) = rt.presented("query").expect("query field");
        assert_eq!(press(&mut rt, qx + qw * 0.6, qy + qh / 2.0), None);
    }

    #[test]
    fn windows_shaped_ctrl_shortcuts_match_cmd_helpers() {
        let win_ctrl = Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        };
        let win_ctrl_shift = Mods {
            shift: true,
            ..win_ctrl
        };
        let win_logo = Mods {
            logo: true,
            ..win_ctrl
        };

        for ev in [
            KeyEvent {
                key: Key::Command('k'),
                mods: win_ctrl,
            },
            KeyEvent {
                key: Key::Text("k".into()),
                mods: win_ctrl,
            },
        ] {
            if cfg!(target_os = "macos") {
                assert!(!is_cmd_char(&ev, 'k'));
            } else {
                assert!(is_cmd_char(&ev, 'k'));
            }
        }

        let shift_ev = KeyEvent {
            key: Key::Command('c'),
            mods: win_ctrl_shift,
        };
        if cfg!(target_os = "macos") {
            assert!(!is_cmd_shift_char(&shift_ev, 'c'));
        } else {
            assert!(is_cmd_shift_char(&shift_ev, 'c'));
        }

        let enter_ev = KeyEvent {
            key: Key::Enter,
            mods: win_ctrl,
        };
        if cfg!(target_os = "macos") {
            assert!(!is_cmd_key(&enter_ev, Key::Enter));
        } else {
            assert!(is_cmd_key(&enter_ev, Key::Enter));
        }

        let slot_ev = KeyEvent {
            key: Key::Command('3'),
            mods: win_ctrl,
        };
        if cfg!(target_os = "macos") {
            assert_eq!(digit_slot(&slot_ev), None);
        } else {
            assert_eq!(digit_slot(&slot_ev), Some(2));
        }

        let logo_ev = KeyEvent {
            key: Key::Command('k'),
            mods: win_logo,
        };
        if !cfg!(target_os = "macos") {
            assert!(!is_cmd_char(&logo_ev, 'k'));
            assert!(!is_cmd_key(
                &KeyEvent {
                    key: Key::Enter,
                    mods: win_logo,
                },
                Key::Enter,
            ));
            assert_eq!(
                digit_slot(&KeyEvent {
                    key: Key::Command('1'),
                    mods: win_logo,
                }),
                None
            );
        }
    }
}
