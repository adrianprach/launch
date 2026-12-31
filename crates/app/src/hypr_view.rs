//! Hyprland screens (Linux): one searchable list used for open windows, key bindings,
//! workspaces, actions on the last window, keyboard layouts, wallpapers and config errors.
//! Each list builds [`HyprRow`]s; filtering, keys, the ⌘K panel and rendering are shared.
//! Headless scenes and tests use sample data, never the running Hyprland.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::PathBuf;

use rune::{
    Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, row, spacer, text,
    text_input,
};

use crate::hyprland::windows::{WindowAction, Workspace, workspace_label};
use crate::hyprland::{
    self, Client, binds, config, devices, options, paper, sunset, thumbs, windows,
};
use crate::icons::{Glyph, render_tile_glyph};
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char};

/// Tile colour slot for the Hyprland screens.
pub(crate) const HYPR_TILE: usize = 4;

thread_local! {
    static RECORDED: RefCell<Vec<RowAction>> = const { RefCell::new(Vec::new()) };
}

fn record_hypr_action(action: RowAction) {
    RECORDED.with(|r| r.borrow_mut().push(action));
}

#[cfg(test)]
pub(crate) fn take_recorded_actions() -> Vec<RowAction> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// Which list the screen shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HyprList {
    #[default]
    Windows,
    Binds,
    Workspaces,
    /// Actions on one window (the last focused, or one picked in Windows).
    WindowActions,
    Layouts,
    Wallpapers,
    /// Hyprland's own options, changed live.
    Settings,
    ConfigErrors,
}

impl HyprList {
    fn title(self) -> &'static str {
        match self {
            HyprList::Windows => "Windows",
            HyprList::Binds => "Key Bindings",
            HyprList::Workspaces => "Workspaces",
            HyprList::WindowActions => "Window Actions",
            HyprList::Layouts => "Keyboard Layouts",
            HyprList::Wallpapers => "Wallpapers",
            HyprList::Settings => "Hyprland Settings",
            HyprList::ConfigErrors => "Hyprland Config",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            HyprList::Windows => "Search windows by title or app…",
            HyprList::Binds => "Search key bindings…",
            HyprList::Workspaces => "Search workspaces…",
            HyprList::WindowActions => "Search window actions…",
            HyprList::Layouts => "Search layouts…",
            HyprList::Wallpapers => "Search wallpapers…",
            HyprList::Settings => "Search Hyprland settings…",
            HyprList::ConfigErrors => "Search config errors…",
        }
    }

    /// Whether a change of this event topic means the list is stale.
    fn follows(self, topic: hyprland::events::Topic) -> bool {
        use hyprland::events::Topic;
        match self {
            HyprList::Windows | HyprList::WindowActions => {
                matches!(topic, Topic::Windows | Topic::Workspaces)
            }
            HyprList::Workspaces => matches!(topic, Topic::Workspaces | Topic::Windows),
            HyprList::Layouts => topic == Topic::Layout,
            HyprList::Binds | HyprList::Settings | HyprList::ConfigErrors => topic == Topic::Config,
            HyprList::Wallpapers => false,
        }
    }
}

/// What a row (or one of its ⌘K entries) does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowAction {
    Window(String, WindowAction),
    /// Switch to a workspace by selector.
    Workspace(String),
    /// Show or hide a scratchpad.
    Special(String),
    Layout(usize),
    /// Show an image on the monitors it suits, or on the named ones.
    Wallpaper(PathBuf, Option<Vec<String>>),
    NextWallpaper,
    /// Set a Hyprland option (key, Lua value) and keep it.
    SetOption(&'static str, String),
    /// Go back to what the config files say, for one option or all.
    ResetOption(Option<&'static str>),
    /// A shell command line, run by Hyprland.
    Run(String),
    Copy(String),
    /// Open Window Actions for this window.
    ActionsFor(Box<Client>),
    ReloadConfig,
}

impl RowAction {
    /// Whether the launcher hides after it ran (the user goes back to their windows).
    fn closes(&self) -> bool {
        match self {
            RowAction::Window(_, WindowAction::Close) => false,
            RowAction::Window(..)
            | RowAction::Workspace(_)
            | RowAction::Special(_)
            | RowAction::Run(_) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RowIcon {
    Glyph(Glyph),
    /// An app's `.desktop` file, for its icon.
    App(PathBuf, Glyph),
}

/// One row: what it shows, its primary action (↵) and the rest (⌘K).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HyprRow {
    key: String,
    title: String,
    subtitle: String,
    badges: Vec<String>,
    keycaps: Vec<String>,
    icon: RowIcon,
    section: Option<String>,
    primary: (String, RowAction),
    more: Vec<(String, RowAction, bool)>,
    haystack: String,
}

impl HyprRow {
    fn new(key: impl Into<String>, title: impl Into<String>, primary: (String, RowAction)) -> Self {
        Self {
            key: key.into(),
            title: title.into(),
            subtitle: String::new(),
            badges: Vec::new(),
            keycaps: Vec::new(),
            icon: RowIcon::Glyph(Glyph::Grid),
            section: None,
            primary,
            more: Vec::new(),
            haystack: String::new(),
        }
    }

    fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = s.into();
        self
    }

    fn icon(mut self, icon: RowIcon) -> Self {
        self.icon = icon;
        self
    }

    fn badge(mut self, b: impl Into<String>) -> Self {
        self.badges.push(b.into());
        self
    }

    fn section(mut self, s: impl Into<String>) -> Self {
        self.section = Some(s.into());
        self
    }

    fn more(mut self, label: impl Into<String>, action: RowAction, destructive: bool) -> Self {
        self.more.push((label.into(), action, destructive));
        self
    }

    /// Fills the search text once the row is built.
    fn indexed(mut self, extra: &str) -> Self {
        self.haystack = [
            self.title.as_str(),
            self.subtitle.as_str(),
            &self.badges.join(" "),
            &self.keycaps.join(" "),
            extra,
        ]
        .join(" ")
        .to_lowercase();
        self
    }
}

/// Launcher-side state for the Hyprland screens (lives in `Launcher::hypr`).
#[derive(Default)]
pub(crate) struct HyprUi {
    pub(crate) list: HyprList,
    pub(crate) query: rune::TextEdit,
    pub(crate) picked: usize,
    pub(crate) rows: Vec<HyprRow>,
    /// Footer message after an action, or the error it hit.
    pub(crate) flash: Option<String>,
    /// The window Window Actions apply to.
    pub(crate) target: Option<Client>,
    /// Where the list came from, so an event can tell it is stale.
    seen: u64,
    /// Previews of the wallpapers on screen.
    thumbs: RefCell<Option<crate::ImageLru<PathBuf>>>,
    /// The previous list, for Esc from Window Actions opened on a picked window.
    back_to: Option<HyprList>,
}

impl HyprUi {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// The data behind the lists: the running Hyprland, or samples in tests and headless scenes.
struct Source {
    live: bool,
}

impl Source {
    fn new() -> Self {
        Self {
            live: !cfg!(test) && !rune::is_headless(),
        }
    }

    fn windows(&self) -> Vec<Client> {
        if self.live {
            windows::windows()
        } else {
            windows::sample_windows()
        }
    }

    fn workspaces(&self) -> Vec<Workspace> {
        if self.live {
            windows::workspaces()
        } else {
            windows::sample_workspaces()
        }
    }

    fn binds(&self) -> Vec<binds::Bind> {
        if self.live {
            binds::binds()
        } else {
            binds::sample_binds()
        }
    }

    fn layouts(&self) -> Option<devices::Layouts> {
        if self.live {
            devices::layouts()
        } else {
            Some(devices::sample_layouts())
        }
    }

    fn monitors(&self) -> Vec<String> {
        if self.live {
            hyprland::monitors().into_iter().map(|m| m.name).collect()
        } else {
            vec!["eDP-1".to_owned()]
        }
    }

    fn options(&self) -> Vec<(&'static options::HyprOption, String)> {
        if self.live {
            options::current()
        } else {
            options::sample()
        }
    }

    fn config_errors(&self) -> Vec<String> {
        if self.live {
            config::errors()
        } else {
            vec!["hyprland.lua:42: unknown option 'decoration:blurr'".to_owned()]
        }
    }

    fn wallpapers(&self, chosen: Option<&std::path::Path>) -> Vec<PathBuf> {
        if self.live {
            paper::images(&paper::wallpaper_dirs(chosen))
        } else {
            ["dunes.jpg", "forest.png", "night-city.webp"]
                .iter()
                .map(|f| PathBuf::from("/home/me/Pictures/Wallpapers").join(f))
                .collect()
        }
    }
}

/// `~/…` for paths in the home folder.
fn tilde(path: &std::path::Path) -> String {
    match launch_core::xdg::home().and_then(|h| path.strip_prefix(h).ok().map(PathBuf::from)) {
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn window_title(c: &Client) -> String {
    if c.title.trim().is_empty() {
        c.class.clone()
    } else {
        c.title.clone()
    }
}

/// The window's app: its name and `.desktop` file, when installed.
fn app_of(c: &Client) -> (String, Option<PathBuf>) {
    match crate::processes::desktop_app_for_class(&c.class) {
        Some((name, path)) => (name, Some(path)),
        None => (c.class.clone(), None),
    }
}

fn window_state_badges(c: &Client) -> Vec<&'static str> {
    let mut out = Vec::new();
    if c.fullscreen {
        out.push("Fullscreen");
    }
    if c.floating {
        out.push("Floating");
    }
    if c.pinned {
        out.push("Pinned");
    }
    out
}

/// Every action on window `c`, with where it could move to.
fn window_actions(c: &Client, workspaces: &[Workspace], monitors: &[String]) -> Vec<WindowAction> {
    let mut out = vec![
        WindowAction::Focus,
        WindowAction::ToggleFloating,
        WindowAction::ToggleFullscreen,
        WindowAction::ToggleMaximized,
        WindowAction::TogglePinned,
        WindowAction::Center,
    ];
    let mut targets: Vec<String> = workspaces
        .iter()
        .filter(|w| !w.special() && w.id != c.workspace_id)
        .map(Workspace::selector)
        .collect();
    // The next empty workspace too, so there is always somewhere new to move to.
    let next = workspaces
        .iter()
        .filter(|w| !w.special())
        .map(|w| w.id)
        .max()
        .unwrap_or(0)
        + 1;
    targets.push(next.to_string());
    for workspace in targets {
        out.push(WindowAction::MoveToWorkspace {
            workspace: workspace.clone(),
            follow: false,
        });
        out.push(WindowAction::MoveToWorkspace {
            workspace,
            follow: true,
        });
    }
    let scratch = workspaces
        .iter()
        .find(|w| w.special())
        .map_or_else(|| "special:magic".to_owned(), Workspace::selector);
    if c.workspace_id >= 0 {
        out.push(WindowAction::MoveToWorkspace {
            workspace: scratch,
            follow: false,
        });
    }
    if monitors.len() > 1 {
        out.extend(
            monitors
                .iter()
                .map(|m| WindowAction::MoveToMonitor(m.clone())),
        );
    }
    out.push(WindowAction::Close);
    out
}

fn action_glyph(a: &WindowAction) -> Glyph {
    match a {
        WindowAction::Focus => Glyph::Window,
        WindowAction::Close => Glyph::XCircle,
        WindowAction::ToggleFloating | WindowAction::Center => Glyph::Expand,
        WindowAction::ToggleFullscreen | WindowAction::ToggleMaximized => Glyph::Expand,
        WindowAction::TogglePinned => Glyph::Check,
        WindowAction::MoveToWorkspace { .. } => Glyph::Grid,
        WindowAction::MoveToMonitor(_) => Glyph::Monitor,
    }
}

fn build_rows(
    list: HyprList,
    target: Option<&Client>,
    src: &Source,
    prefs: &launch_core::UserPrefs,
) -> Vec<HyprRow> {
    match list {
        HyprList::Windows => src
            .windows()
            .into_iter()
            .map(|c| {
                let (app, desktop) = app_of(&c);
                let title = window_title(&c);
                let ws = if c.workspace_name.is_empty() {
                    c.workspace_id.to_string()
                } else {
                    c.workspace_name.clone()
                };
                let mut r = HyprRow::new(
                    format!("win-{}", c.address),
                    title.clone(),
                    (
                        "Focus Window".to_owned(),
                        RowAction::Window(c.address.clone(), WindowAction::Focus),
                    ),
                )
                .subtitle(app.clone())
                .icon(match desktop {
                    Some(path) => RowIcon::App(path, Glyph::Window),
                    None => RowIcon::Glyph(Glyph::Window),
                })
                .badge(workspace_label(&ws));
                for b in window_state_badges(&c) {
                    r = r.badge(b);
                }
                r = r
                    .more(
                        "Window Actions…",
                        RowAction::ActionsFor(Box::new(c.clone())),
                        false,
                    )
                    .more(
                        "Toggle Floating",
                        RowAction::Window(c.address.clone(), WindowAction::ToggleFloating),
                        false,
                    )
                    .more(
                        "Toggle Fullscreen",
                        RowAction::Window(c.address.clone(), WindowAction::ToggleFullscreen),
                        false,
                    )
                    .more("Copy Title", RowAction::Copy(title), false)
                    .more(
                        "Close Window",
                        RowAction::Window(c.address.clone(), WindowAction::Close),
                        true,
                    );
                r.indexed(&format!("{} {}", c.class, app))
            })
            .collect(),
        HyprList::WindowActions => {
            let Some(c) = target else {
                return Vec::new();
            };
            let workspaces = src.workspaces();
            let subtitle = window_title(c);
            window_actions(c, &workspaces, &src.monitors())
                .into_iter()
                .map(|a| {
                    let label = a.label();
                    let destructive = a == WindowAction::Close;
                    let mut r = HyprRow::new(
                        format!("act-{label}"),
                        label.clone(),
                        (
                            label.clone(),
                            RowAction::Window(c.address.clone(), a.clone()),
                        ),
                    )
                    .subtitle(subtitle.clone())
                    .icon(RowIcon::Glyph(action_glyph(&a)));
                    if destructive {
                        r = r.badge("Closes the app's window");
                    }
                    r.indexed("")
                })
                .collect()
        }
        HyprList::Workspaces => {
            let workspaces = src.workspaces();
            let target = target.cloned();
            workspaces
                .iter()
                .map(|w| {
                    let selector = w.selector();
                    let label = workspace_label(&selector);
                    let primary = if w.special() {
                        (
                            "Toggle Scratchpad".to_owned(),
                            RowAction::Special(selector.clone()),
                        )
                    } else {
                        (
                            "Go to Workspace".to_owned(),
                            RowAction::Workspace(selector.clone()),
                        )
                    };
                    let count = match w.windows {
                        1 => "1 window".to_owned(),
                        n => format!("{n} windows"),
                    };
                    let subtitle = if w.last_title.is_empty() {
                        count
                    } else {
                        format!("{count} · {}", w.last_title)
                    };
                    let mut r = HyprRow::new(format!("ws-{}", w.id), label, primary)
                        .subtitle(subtitle)
                        .icon(RowIcon::Glyph(if w.special() {
                            Glyph::EyeOff
                        } else {
                            Glyph::Grid
                        }))
                        .section(if w.special() {
                            "Scratchpads"
                        } else {
                            "Workspaces"
                        });
                    if w.active {
                        r = r.badge("Showing");
                    }
                    if let Some(t) = target.as_ref().filter(|t| t.workspace_id != w.id) {
                        r = r.more(
                            format!("Move “{}” Here", window_title(t)),
                            RowAction::Window(
                                t.address.clone(),
                                WindowAction::MoveToWorkspace {
                                    workspace: selector.clone(),
                                    follow: false,
                                },
                            ),
                            false,
                        );
                    }
                    r.indexed(&format!("{} {}", w.name, w.monitor))
                })
                .collect()
        }
        HyprList::Binds => src
            .binds()
            .into_iter()
            .filter(|b| !b.mouse)
            .enumerate()
            .map(|(i, b)| {
                let keys = b.keys_label();
                let primary = match b.command() {
                    Some(cmd) => ("Run".to_owned(), RowAction::Run(cmd.to_owned())),
                    None => ("Copy Keys".to_owned(), RowAction::Copy(keys.clone())),
                };
                let subtitle = if b.description.trim().is_empty() {
                    String::new()
                } else {
                    b.action_label()
                };
                let mut r = HyprRow::new(format!("bind-{i}"), b.title(), primary)
                    .subtitle(subtitle)
                    .icon(RowIcon::Glyph(Glyph::Keyboard))
                    .more("Copy Keys", RowAction::Copy(keys), false)
                    .more("Copy Action", RowAction::Copy(b.action_label()), false);
                if !b.submap.is_empty() {
                    r = r.section(format!("Submap: {}", b.submap));
                }
                r.keycaps = b.keycaps();
                r.indexed(&b.action_label())
            })
            .collect(),
        HyprList::Layouts => {
            let Some(l) = src.layouts() else {
                return Vec::new();
            };
            l.layouts
                .iter()
                .enumerate()
                .map(|(i, layout)| {
                    let label = devices::Layouts::label(layout);
                    let mut r = HyprRow::new(
                        format!("layout-{i}"),
                        label,
                        ("Switch Layout".to_owned(), RowAction::Layout(i)),
                    )
                    .icon(RowIcon::Glyph(Glyph::Keyboard));
                    if l.active == Some(i) {
                        r = r.badge("Active").subtitle(l.active_name.clone());
                    }
                    r.indexed(&l.keyboard)
                })
                .collect()
        }
        HyprList::Wallpapers => {
            let monitors = src.monitors();
            src.wallpapers(prefs.wallpaper_dir.as_deref())
                .into_iter()
                .map(|path| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let folder = path.parent().map(tilde).unwrap_or_default();
                    let mut r = HyprRow::new(
                        format!("wp-{}", path.display()),
                        name,
                        (
                            "Set Wallpaper".to_owned(),
                            RowAction::Wallpaper(path.clone(), None),
                        ),
                    )
                    .subtitle(folder)
                    .icon(RowIcon::Glyph(Glyph::Image));
                    if monitors.len() > 1 {
                        for m in &monitors {
                            r = r.more(
                                format!("Set on {m}"),
                                RowAction::Wallpaper(path.clone(), Some(vec![m.clone()])),
                                false,
                            );
                        }
                        r = r.more(
                            "Set on Every Monitor",
                            RowAction::Wallpaper(path.clone(), Some(monitors.clone())),
                            false,
                        );
                    }
                    r.more("Next Wallpaper", RowAction::NextWallpaper, false)
                        .more(
                            "Copy Path",
                            RowAction::Copy(path.display().to_string()),
                            false,
                        )
                        .indexed("")
                })
                .collect()
        }
        HyprList::Settings => {
            let changed = &prefs.hyprland_options;
            src.options()
                .into_iter()
                .map(|(o, value)| {
                    let up = o.stepped(&value, true);
                    let down = o.stepped(&value, false);
                    let verb = match o.kind {
                        options::Kind::Toggle if value == "true" => "Turn Off",
                        options::Kind::Toggle => "Turn On",
                        options::Kind::Number { .. } => "Increase",
                        options::Kind::Choice(_) => "Next",
                    };
                    let mut r = HyprRow::new(
                        format!("opt-{}", o.key),
                        o.title,
                        (verb.to_owned(), RowAction::SetOption(o.key, up)),
                    )
                    .subtitle(o.key)
                    .icon(RowIcon::Glyph(Glyph::Gear))
                    .section(o.section);
                    if changed.contains_key(o.key) {
                        r = r.badge("Changed");
                    }
                    r = r.badge(o.label(&value));
                    match o.kind {
                        options::Kind::Toggle => {}
                        options::Kind::Number { .. } => {
                            r = r.more("Decrease", RowAction::SetOption(o.key, down), false);
                        }
                        options::Kind::Choice(_) => {
                            r = r.more("Previous", RowAction::SetOption(o.key, down), false);
                        }
                    }
                    r = r.more("Copy as Lua", RowAction::Copy(o.lua_line(&value)), false);
                    if changed.contains_key(o.key) {
                        r = r.more(
                            "Reset to Your Config",
                            RowAction::ResetOption(Some(o.key)),
                            false,
                        );
                    }
                    if !changed.is_empty() {
                        r = r.more(
                            "Reset All to Your Config",
                            RowAction::ResetOption(None),
                            true,
                        );
                    }
                    r.indexed(o.section)
                })
                .collect()
        }
        HyprList::ConfigErrors => {
            let mut rows = vec![
                HyprRow::new(
                    "reload",
                    "Reload Hyprland Config",
                    ("Reload".to_owned(), RowAction::ReloadConfig),
                )
                .subtitle("Re-read your config files")
                .icon(RowIcon::Glyph(Glyph::Restart))
                .indexed("reload"),
            ];
            rows.extend(src.config_errors().into_iter().enumerate().map(|(i, e)| {
                HyprRow::new(
                    format!("err-{i}"),
                    e.clone(),
                    ("Copy".to_owned(), RowAction::Copy(e)),
                )
                .icon(RowIcon::Glyph(Glyph::Info))
                .section("Errors")
                .indexed("")
            }));
            rows
        }
    }
}

fn visible_rows(s: &Launcher) -> Vec<usize> {
    let query = s.hypr.query.text.trim().to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    s.hypr
        .rows
        .iter()
        .enumerate()
        .filter(|(_, r)| words.iter().all(|w| r.haystack.contains(w)))
        .map(|(i, _)| i)
        .collect()
}

fn picked_row(s: &Launcher) -> Option<&HyprRow> {
    let rows = visible_rows(s);
    let idx = *rows.get(s.hypr.picked.min(rows.len().checked_sub(1)?))?;
    s.hypr.rows.get(idx)
}

/// What the footer says when nothing happened yet.
fn context_line(s: &Launcher) -> String {
    let n = s.hypr.rows.len();
    let plural = |one: &str, many: &str| {
        if n == 1 {
            one.to_owned()
        } else {
            format!("{n} {many}")
        }
    };
    match s.hypr.list {
        HyprList::Windows => plural("1 window", "windows"),
        HyprList::Binds => plural("1 key binding", "key bindings"),
        HyprList::Workspaces => plural("1 workspace", "workspaces"),
        HyprList::WindowActions => s
            .hypr
            .target
            .as_ref()
            .map_or_else(|| "No window".to_owned(), window_title),
        HyprList::Layouts => plural("1 layout", "layouts"),
        HyprList::Wallpapers => {
            if paper::available() || !Source::new().live {
                plural("1 image", "images")
            } else {
                "Neither hyprpaper nor awww is running, so wallpapers can't be set".to_owned()
            }
        }
        HyprList::Settings => match s.prefs.hyprland_options.len() {
            0 => "← → change a setting. Your config files stay as they are".to_owned(),
            1 => "1 setting changed here".to_owned(),
            n => format!("{n} settings changed here"),
        },
        HyprList::ConfigErrors => match n.saturating_sub(1) {
            0 => "No config errors".to_owned(),
            1 => "1 config error".to_owned(),
            e => format!("{e} config errors"),
        },
    }
}

fn empty_message(s: &Launcher) -> &'static str {
    if !s.hypr.rows.is_empty() {
        return "Nothing matches";
    }
    match s.hypr.list {
        HyprList::Windows => "No open windows",
        HyprList::Binds => "No key bindings found",
        HyprList::Workspaces => "No workspaces",
        HyprList::WindowActions => "No window to act on",
        HyprList::Layouts => "Only one keyboard layout is set up",
        HyprList::Wallpapers => {
            "No images in ~/Pictures/Wallpapers or the folder chosen in Settings"
        }
        HyprList::Settings => "Hyprland didn't answer",
        HyprList::ConfigErrors => "No config errors",
    }
}

impl Launcher {
    pub(crate) fn enter_hypr_mode(&mut self, list: HyprList, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Hypr;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        let target = (list == HyprList::WindowActions)
            .then(|| self.hypr_previous_window())
            .flatten();
        self.hypr.reset();
        self.hypr.list = list;
        self.hypr.target = target;
        self.reload_hypr_rows();
        self.hypr.query.focused = true;
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("hypr-query", false);
        }
    }

    pub(crate) fn exit_hypr_mode(&mut self, tx: Option<&mut Tx>) {
        if let Some(back) = self.hypr.back_to.take() {
            self.hypr.list = back;
            self.hypr.target = None;
            self.hypr.query.clear();
            self.hypr.picked = 0;
            self.reload_hypr_rows();
            self.refocus_active_input(tx);
            return;
        }
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.hypr.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    fn hypr_previous_window(&self) -> Option<Client> {
        if Source::new().live {
            windows::previous_window()
        } else {
            windows::sample_windows().into_iter().next()
        }
    }

    /// Re-reads the list, keeping the picked row when it's still there.
    pub(crate) fn reload_hypr_rows(&mut self) {
        let key = picked_row(self).map(|r| r.key.clone());
        let src = Source::new();
        self.hypr.rows = build_rows(self.hypr.list, self.hypr.target.as_ref(), &src, &self.prefs);
        self.hypr.seen = self.hypr_revision(self.hypr.list);
        let rows = visible_rows(self);
        self.hypr.picked = key
            .and_then(|k| rows.iter().position(|&i| self.hypr.rows[i].key == k))
            .unwrap_or(0);
    }

    /// The event counter that tells whether `list` is stale (0 without the event listener).
    fn hypr_revision(&self, list: HyprList) -> u64 {
        use hyprland::events::Topic;
        let Some(events) = self.hypr_events.as_ref() else {
            return 0;
        };
        [
            Topic::Config,
            Topic::Windows,
            Topic::Workspaces,
            Topic::Monitors,
            Topic::Layout,
        ]
        .into_iter()
        .filter(|t| list.follows(*t))
        .map(|t| events.get(t))
        .sum()
    }

    /// Poll hook: reloads the list when a Hyprland event made it stale.
    pub(crate) fn poll_hypr(&mut self) -> bool {
        if self.mode != LauncherMode::Hypr || !self.me.is_visible() {
            return false;
        }
        if self.hypr_revision(self.hypr.list) == self.hypr.seen {
            return false;
        }
        self.reload_hypr_rows();
        true
    }

    /// Reloads when the launcher is shown again on this screen.
    pub(crate) fn resume_hypr(&mut self) {
        if self.hypr.list == HyprList::WindowActions && self.hypr.back_to.is_none() {
            self.hypr.target = self.hypr_previous_window();
        }
        self.reload_hypr_rows();
    }

    pub(crate) fn primary_hypr_action(&mut self, tx: &mut Tx) {
        if let Some(action) = picked_row(self).map(|r| r.primary.1.clone()) {
            self.run_hypr_action(action, tx);
        }
    }

    /// Sets a Hyprland option now and keeps it for the next start and config reload.
    fn set_hypr_option(
        &mut self,
        key: &str,
        value: &str,
        live: bool,
    ) -> Result<Option<String>, String> {
        let option = options::option(key).ok_or("Unknown setting")?;
        if live {
            options::set(option, value)?;
        }
        self.prefs
            .hyprland_options
            .insert(key.to_owned(), value.to_owned());
        self.keep_hypr_options();
        Ok(None)
    }

    /// Forgets one changed option, or all, and reloads the config to bring its values back.
    fn reset_hypr_option(
        &mut self,
        key: Option<&str>,
        live: bool,
    ) -> Result<Option<String>, String> {
        match key {
            Some(key) => {
                self.prefs.hyprland_options.remove(key);
            }
            None => self.prefs.hyprland_options.clear(),
        }
        self.keep_hypr_options();
        if live {
            // The other changes are set again right away, not only once the event arrives, so
            // the list reads the final values.
            config::reload()?;
            options::reapply();
        }
        Ok(Some("Back to your config".to_owned()))
    }

    fn keep_hypr_options(&mut self) {
        self.invalidate_hypr_show_cache();
        options::set_overrides(&self.prefs.hyprland_options);
        let kept = self.prefs.hyprland_options.clone();
        self.settings
            .update(move |st, _| st.prefs.hyprland_options = kept);
        self.save_prefs_now();
    }

    fn run_hypr_action(&mut self, action: RowAction, tx: &mut Tx) {
        let live = Source::new().live;
        let result: Result<Option<String>, String> = match &action {
            RowAction::SetOption(key, value) => self.set_hypr_option(key, value, live),
            RowAction::ResetOption(key) => self.reset_hypr_option(*key, live),
            RowAction::ActionsFor(c) => {
                self.hypr.back_to = Some(self.hypr.list);
                self.hypr.list = HyprList::WindowActions;
                self.hypr.target = Some((**c).clone());
                self.hypr.query.clear();
                self.hypr.picked = 0;
                self.hypr.flash = None;
                self.reload_hypr_rows();
                self.refocus_active_input(Some(tx));
                return;
            }
            RowAction::Copy(text) => {
                tx.copy(text.clone());
                Ok(Some(format!("Copied {text}")))
            }
            _ if !live => {
                record_hypr_action(action.clone());
                Ok(None)
            }
            RowAction::Window(address, a) => windows::act(address, a).map(|()| None),
            RowAction::Workspace(sel) => windows::focus_workspace(sel).map(|()| None),
            RowAction::Special(sel) => windows::toggle_special(sel).map(|()| None),
            RowAction::Run(cmd) => hyprland::run(cmd).map(|()| None),
            RowAction::Layout(i) => {
                devices::switch_to(*i).map(|()| Some("Layout switched".to_owned()))
            }
            RowAction::Wallpaper(path, on) => paper::set_wallpaper(path, on.as_deref())
                .map(|on| Some(format!("Wallpaper set on {}", on.join(", ")))),
            RowAction::NextWallpaper => {
                paper::next_wallpaper().map(|()| Some("Next wallpaper".to_owned()))
            }
            RowAction::ReloadConfig => config::reload().map(|()| {
                self.hypr_config_errors = config::errors().len();
                self.invalidate_hypr_show_cache();
                self.recheck_theme_on_show();
                self.refresh_items_from_prefs();
                Some("Config reloaded".to_owned())
            }),
        };
        match result {
            Ok(_) if action.closes() => {
                crate::reset_and_close_launching(self, tx);
            }
            Ok(message) => {
                self.hypr.flash = message;
                if !matches!(action, RowAction::Copy(_)) {
                    self.reload_hypr_rows();
                }
                self.refocus_active_input(Some(tx));
            }
            Err(err) => {
                self.hypr.flash = Some(err);
                self.refocus_active_input(Some(tx));
            }
        }
    }
}

/// Dynamic root search result for `"ws <n>"` / `"workspace <n>"` / `"go to workspace <n>"`.
pub(crate) fn query_workspace_item(query: &str) -> Option<launch_core::SearchItem> {
    let q = query.trim().to_ascii_lowercase();
    let rest = ["go to workspace ", "workspace ", "ws "]
        .into_iter()
        .find_map(|prefix| q.strip_prefix(prefix))?;
    let n: u32 = rest.trim().parse().ok()?;
    if !(1..=99).contains(&n) {
        return None;
    }
    Some(launch_core::SearchItem {
        id: launch_core::ItemId(format!("hypr:go-workspace-{n}")),
        kind: launch_core::ItemKind::Builtin,
        title: format!("Go to Workspace {n}"),
        subtitle: "Switch Hyprland workspace".to_owned(),
        icon: launch_core::IconRef::Symbol("hypr"),
        keywords: vec!["workspace".to_owned(), format!("ws {n}"), n.to_string()],
        actions: vec![launch_core::Action::Hypr(
            launch_core::HyprCommand::FocusWorkspace(n),
        )],
    })
}

/// Runs a Hyprland command that needs no list (search results and hotkeys). The message to
/// show, or the error.
pub(crate) fn run_quick_command(cmd: launch_core::HyprCommand) -> Result<String, String> {
    use launch_core::HyprCommand;
    if cfg!(test) || rune::is_headless() {
        record_hypr_action(RowAction::Run(format!("{cmd:?}")));
        return Ok(String::new());
    }
    match cmd {
        HyprCommand::FocusWorkspace(n) => {
            windows::focus_workspace(&n.to_string()).map(|()| String::new())
        }
        HyprCommand::ToggleScratchpad => {
            // Prefer the default scratchpad (`special` / `special:scratchpad`) when several exist.
            let workspaces = windows::workspaces();
            let selector = workspaces
                .iter()
                .find(|w| {
                    w.special()
                        && (w.name == "special"
                            || w.name == "special:scratchpad"
                            || w.name.ends_with(":scratchpad"))
                })
                .or_else(|| workspaces.iter().find(|w| w.special()))
                .map_or_else(|| "special".to_owned(), Workspace::selector);
            windows::toggle_special(&selector).map(|()| String::new())
        }
        HyprCommand::ReloadConfig => {
            config::reload().map(|()| "Hyprland config reloaded".to_owned())
        }
        HyprCommand::ToggleGaps => {
            config::toggle_gaps().map(|on| if on { "Gaps on" } else { "Gaps off" }.to_owned())
        }
        HyprCommand::ToggleAnimations => config::toggle_animations().map(|on| {
            if on {
                "Animations on"
            } else {
                "Animations off"
            }
            .to_owned()
        }),
        HyprCommand::ToggleNightLight { kelvin } => {
            if !sunset::available() {
                return Err("Night light needs hyprsunset running".to_owned());
            }
            if sunset::night_light_on().unwrap_or(false) {
                sunset::neutral().map(|()| "Night light off".to_owned())
            } else {
                sunset::set_temperature(kelvin).map(|()| format!("Night light on ({kelvin} K)"))
            }
        }
        HyprCommand::NextWallpaper => paper::next_wallpaper().map(|()| String::new()),
        HyprCommand::SwitchWindows
        | HyprCommand::KeyBindings
        | HyprCommand::Workspaces
        | HyprCommand::WindowActions
        | HyprCommand::KeyboardLayouts
        | HyprCommand::Wallpapers
        | HyprCommand::Settings
        | HyprCommand::ConfigErrors => Err("Opens a list".to_owned()),
    }
}

/// The list a command opens, if it opens one.
pub(crate) fn list_for(cmd: launch_core::HyprCommand) -> Option<HyprList> {
    use launch_core::HyprCommand;
    Some(match cmd {
        HyprCommand::SwitchWindows => HyprList::Windows,
        HyprCommand::KeyBindings => HyprList::Binds,
        HyprCommand::Workspaces => HyprList::Workspaces,
        HyprCommand::WindowActions => HyprList::WindowActions,
        HyprCommand::KeyboardLayouts => HyprList::Layouts,
        HyprCommand::Wallpapers => HyprList::Wallpapers,
        HyprCommand::Settings => HyprList::Settings,
        HyprCommand::ConfigErrors => HyprList::ConfigErrors,
        _ => return None,
    })
}

// ----- ⌘K action panel -----------------------------------------------------------------------

pub(crate) fn hypr_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let Some(r) = picked_row(s) else {
        return (s.hypr.list.title().to_owned(), Vec::new());
    };
    let mut actions = vec![PanelActionItem {
        id: PanelActionId::Hypr(0),
        group: 0,
        label: r.primary.0.clone(),
        keycaps: &["↵"],
        destructive: false,
    }];
    for (i, (label, _, destructive)) in r.more.iter().enumerate() {
        actions.push(PanelActionItem {
            id: PanelActionId::Hypr(i + 1),
            group: if *destructive { 2 } else { 1 },
            label: label.clone(),
            keycaps: &[],
            destructive: *destructive,
        });
    }
    (r.title.clone(), actions)
}

pub(crate) fn execute_hypr_action(s: &mut Launcher, index: usize, tx: &mut Tx) {
    let action = picked_row(s).and_then(|r| match index {
        0 => Some(r.primary.1.clone()),
        i => r.more.get(i - 1).map(|m| m.1.clone()),
    });
    if let Some(action) = action {
        s.run_hypr_action(action, tx);
    }
}

/// What → (up) or ← does on a settings row.
fn arrow_action(r: &HyprRow, up: bool) -> Option<RowAction> {
    let back = r.more.iter().find_map(|(_, action, _)| match action {
        RowAction::SetOption(..) => Some(action.clone()),
        _ => None,
    });
    // An on/off switch has one step either way.
    if up {
        Some(r.primary.1.clone())
    } else {
        back.or_else(|| Some(r.primary.1.clone()))
    }
}

// ----- keyboard handling ---------------------------------------------------------------------

pub(crate) fn handle_hypr_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'r') {
        s.hypr.flash = None;
        s.reload_hypr_rows();
        return true;
    }
    // ← → change the picked setting, while they have no text to move through.
    if s.hypr.list == HyprList::Settings
        && s.hypr.query.text.is_empty()
        && matches!(ev.key, Key::Left | Key::Right)
    {
        if let Some(action) = picked_row(s).and_then(|r| arrow_action(r, ev.key == Key::Right)) {
            s.run_hypr_action(action, tx);
        }
        return true;
    }
    let step = if crate::is_nav_down(ev, s.prefs.nav_style) {
        Some(1)
    } else if crate::is_nav_up(ev, s.prefs.nav_style) {
        Some(-1)
    } else {
        None
    };
    if s.hypr.list == HyprList::Wallpapers {
        if is_cmd_char(ev, 'n') {
            s.run_hypr_action(RowAction::NextWallpaper, tx);
            return true;
        }
        let plain = !ev.mods.cmd && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift;
        let step = match ev.key {
            Key::Left if plain => Some(-1),
            Key::Right if plain => Some(1),
            _ => step.map(|s| s * WALL_COLS as isize),
        };
        if let Some(step) = step {
            let n = visible_rows(s).len();
            let next = s.hypr.picked as isize + step;
            if (0..n as isize).contains(&next) {
                s.hypr.picked = next as usize;
            } else if step > 1 && n > 0 {
                // Down from the row above a short last row.
                s.hypr.picked = n - 1;
            }
            tx.scroll_into_view(wall_row_key(s.hypr.picked / WALL_COLS));
            return true;
        }
    }
    if let Some(step) = step {
        let n = visible_rows(s).len();
        if n > 0 {
            s.hypr.picked = (s.hypr.picked as isize + step).rem_euclid(n as isize) as usize;
            tx.scroll_into_view(format!("hypr-row-{}", s.hypr.picked));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.hypr.query.text.is_empty() {
            s.exit_hypr_mode(Some(tx));
        } else {
            s.hypr.query.clear();
            s.hypr.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

fn badge(label: &str, p: &Palette, scale: f32) -> El {
    el().px(6.0).py(2.0).radius(4.0).fill(p.surface).child(
        text(label.to_owned())
            .font(TextStyle::new(11.0 * scale, 500.0))
            .color(p.text_muted),
    )
}

fn render_icon(s: &Launcher, icon: &RowIcon, size: f32, p: &Palette) -> El {
    let glyph = match icon {
        RowIcon::App(path, glyph) => {
            if let Some(img) = s.app_icon_at(path).filter(|img| img.size().is_some()) {
                return el()
                    .size(size, size)
                    .radius(6.0)
                    .clip_rounded(6.0)
                    .pixels_fit(img.pixels(), rune::SurfaceFit::Fit);
            }
            *glyph
        }
        RowIcon::Glyph(glyph) => *glyph,
    };
    let (bg, fg) = p.tile_pair(HYPR_TILE);
    render_tile_glyph(glyph, size, 6.0, bg, fg)
}

const WALL_COLS: usize = 4;
const WALL_TILE_H: f32 = 104.0;
const WALL_GAP: f32 = 10.0;
/// Previews kept decoded while the grid is open (about 0.5 MB each).
const WALL_THUMBS: usize = 60;

fn wall_row_key(row: usize) -> String {
    format!("wall-row-{row}")
}

fn render_wallpaper_grid(count: usize, scale: f32, p: &Palette) -> El {
    let p_row = *p;
    col()
        .key("hypr-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(10.0)
        .child(
            col()
                .key("wallpaper-grid")
                .role("grid")
                .label("Wallpapers")
                .w_full()
                .px(14.0)
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count.div_ceil(WALL_COLS),
                    ((WALL_TILE_H + WALL_GAP) * scale).round(),
                    |_: &Launcher, row| Cow::Owned(wall_row_key(row)),
                    move |s: &Launcher, row| render_wallpaper_row(s, row, scale, &p_row),
                ),
        )
}

fn render_wallpaper_row(s: &Launcher, row_idx: usize, scale: f32, p: &Palette) -> El {
    let rows = visible_rows(s);
    let picked = s.hypr.picked.min(rows.len().saturating_sub(1));
    let gap = (WALL_GAP * scale).round();
    let tile_h = (WALL_TILE_H * scale).round();
    let mut line = row().key(wall_row_key(row_idx)).w_full().pb(gap).gap(gap);
    for column in 0..WALL_COLS {
        let i = row_idx * WALL_COLS + column;
        line = line.child(match rows.get(i).map(|&at| &s.hypr.rows[at]) {
            Some(r) => render_wallpaper_tile(s, r, i, i == picked, tile_h, scale, p),
            None => el()
                .key(format!("wall-pad-{column}"))
                .grow(1.0)
                .min_w(0.0)
                .h(tile_h),
        });
    }
    line
}

fn render_wallpaper_tile(
    s: &Launcher,
    r: &HyprRow,
    i: usize,
    selected: bool,
    tile_h: f32,
    scale: f32,
    p: &Palette,
) -> El {
    let (k_press, k_double, k_menu) = (r.key.clone(), r.key.clone(), r.key.clone());
    let preview = match &r.primary.1 {
        RowAction::Wallpaper(path, _) => s.wallpaper_preview(path),
        _ => None,
    };
    let picture = el()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(7.0)
        .clip_rounded(7.0);
    let picture = match preview {
        Some(img) => picture.pixels_fit(img.pixels(), rune::SurfaceFit::Fill),
        None => picture
            .fill(p.surface)
            .center()
            .child(crate::icons::render_glyph(
                Glyph::Image,
                (20.0 * scale).round(),
                p.text_faint,
            )),
    };
    col()
        .key(format!("hypr-row-{i}"))
        .role("gridcell")
        .label(format!("{} {}", r.title, r.subtitle))
        .w(0.0)
        .grow(1.0)
        .min_w(0.0)
        .h(tile_h)
        .px(4.0)
        .py(4.0)
        .gap(3.0)
        .radius(10.0)
        .fill(if selected {
            p.hover
        } else {
            Color::TRANSPARENT
        })
        .border(
            1.5,
            if selected {
                p.accent
            } else {
                Color::TRANSPARENT
            },
        )
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut Launcher, _| {
            s.repick_hypr(&k_press);
        })
        .on_double_press_tx(move |s: &mut Launcher, tx| {
            if s.repick_hypr(&k_double) {
                s.primary_hypr_action(tx);
            }
        })
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            s.repick_hypr(&k_menu);
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .child(picture)
        .child(
            text(r.title.clone())
                .font(TextStyle::new(10.5 * scale, 400.0))
                .color(p.text_muted)
                .truncate()
                .w_full()
                .min_w(0.0),
        )
}

/// Renders the `LauncherMode::Hypr` screen.
pub(crate) fn render_hypr_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.hypr.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("hypr-query")
    .label(s.hypr.list.title())
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder(s.hypr.list.placeholder(), p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.hypr.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.hypr.picked = 0;
    })
    .on_input_key(handle_hypr_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_hypr_action(tx));

    let header = row()
        .key("hypr-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "hypr-back",
            "Back",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_hypr_mode(Some(tx)),
        ))
        .child(query);

    let rows = visible_rows(s);
    let picked_idx = s.hypr.picked.min(rows.len().saturating_sub(1));
    let body = if rows.is_empty() {
        el().key("hypr-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .center()
            .px(18.0)
            .child(
                text(empty_message(s))
                    .font(TextStyle::new(13.0 * scale, 400.0))
                    .color(p.text_muted),
            )
    } else if s.hypr.list == HyprList::Wallpapers {
        render_wallpaper_grid(rows.len(), scale, p)
    } else {
        let mut list = col()
            .key("hypr-results")
            .role("listbox")
            .label(s.hypr.list.title())
            .w_full()
            .px(8.0);
        let mut last_section: Option<&str> = None;
        for (i, &row_idx) in rows.iter().enumerate() {
            let r = &s.hypr.rows[row_idx];
            if let Some(section) = r.section.as_deref()
                && last_section != Some(section)
            {
                list = list.child(crate::render_section_header(section, scale, p));
                last_section = Some(section);
            }
            let selected = i == picked_idx;
            let mut accessories = row().gap(6.0).center_y();
            for b in &r.badges {
                accessories = accessories.child(badge(b, p, scale));
            }
            for k in &r.keycaps {
                accessories = accessories.child(crate::render_keycap(k, scale, p));
            }
            let (k_press, k_double, k_menu) = (r.key.clone(), r.key.clone(), r.key.clone());
            let mut line = row()
                .key(format!("hypr-row-{i}"))
                .role("option")
                .label(format!("{} {}", r.title, r.subtitle))
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.row_hover(selected))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.repick_hypr(&k_press);
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    if s.repick_hypr(&k_double) {
                        s.primary_hypr_action(tx);
                    }
                })
                .on_secondary_press(move |s: &mut Launcher, press, tx| {
                    s.repick_hypr(&k_menu);
                    s.open_action_panel_at(Some([press.x, press.y]), tx);
                })
                .child(render_icon(s, &r.icon, tile_size, p))
                .child(
                    text(r.title.clone())
                        .font(TextStyle::new(14.0 * scale, 600.0))
                        .color(p.text)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                );
            if !r.subtitle.is_empty() {
                line = line.child(
                    text(r.subtitle.clone())
                        .font(TextStyle::new(13.0 * scale, 400.0))
                        .color(p.text_faint)
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                );
            }
            list = list.child(line.child(spacer()).child(accessories));
        }
        col()
            .key("hypr-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .py(6.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list)
    };

    let context = s.hypr.flash.clone().unwrap_or_else(|| context_line(s));
    let primary_label = picked_row(s).map_or_else(String::new, |r| r.primary.0.clone());
    let footer = crate::render_action_bar(
        context,
        &primary_label,
        |s, tx| s.primary_hypr_action(tx),
        scale,
        p,
    );

    let panel_radius = s.hypr_rounding.get().map_or(12.0, |r| r.clamp(0.0, 24.0));
    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(panel_radius)
        .clip_rounded(panel_radius)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

impl Launcher {
    /// The wallpaper's preview, once a worker has made it.
    fn wallpaper_preview(&self, path: &std::path::Path) -> Option<rune::Image> {
        if !Source::new().live {
            return None;
        }
        let (cache, waker) = (self.icon_cache.as_ref()?, self.watcher_waker.as_ref()?);
        let mut slot = self.hypr.thumbs.borrow_mut();
        let thumbs = slot.get_or_insert_with(|| crate::ImageLru::new(WALL_THUMBS));
        if let Some(img) = thumbs.get(path) {
            return img.size().is_some().then_some(img);
        }
        if let thumbs::Preview::Ready(t) = thumbs::take(path, waker) {
            thumbs.get_or_load(path.to_path_buf(), |_| {
                cache.rgba(t.width, t.height, t.rgba)
            });
        }
        None
    }

    /// Picks the row with `key`; whether it was found.
    fn repick_hypr(&mut self, key: &str) -> bool {
        let rows = visible_rows(self);
        match rows.iter().position(|&i| self.hypr.rows[i].key == key) {
            Some(pos) => {
                self.hypr.picked = pos;
                true
            }
            None => false,
        }
    }
}

// ----- headless scenes -----------------------------------------------------------------------

pub(crate) fn load_windows_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_hypr_mode(HyprList::Windows, None);
}

pub(crate) fn load_binds_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_hypr_mode(HyprList::Binds, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::UserPrefs;

    #[test]
    fn rows_build_from_samples() {
        let src = Source { live: false };
        let wins = build_rows(HyprList::Windows, None, &src, &UserPrefs::default());
        assert_eq!(wins.len(), 4);
        assert_eq!(wins[0].title, "Hyprland Wiki — Mozilla Firefox");
        assert!(wins[1].badges.contains(&"Floating".to_owned()));
        assert_eq!(
            wins[0].primary.1,
            RowAction::Window("0x1".into(), WindowAction::Focus)
        );

        let target = windows::sample_windows().remove(0);
        let acts = build_rows(
            HyprList::WindowActions,
            Some(&target),
            &src,
            &UserPrefs::default(),
        );
        let labels: Vec<&str> = acts.iter().map(|r| r.title.as_str()).collect();
        assert!(labels.contains(&"Move to Workspace 2"));
        assert!(
            labels.contains(&"Move to Workspace 4 and Follow"),
            "next empty one"
        );
        assert!(labels.contains(&"Move to Scratchpad magic"));
        assert_eq!(labels.last(), Some(&"Close Window"));

        let ws = build_rows(HyprList::Workspaces, None, &src, &UserPrefs::default());
        assert_eq!(ws[0].badges, ["Showing"]);
        assert_eq!(ws[3].primary.1, RowAction::Special("special:magic".into()));

        let binds = build_rows(HyprList::Binds, None, &src, &UserPrefs::default());
        assert_eq!(binds.len(), 6, "mouse binds are left out");
        assert_eq!(binds[0].primary.1, RowAction::Run("foot".into()));
        assert_eq!(binds[0].keycaps, ["SUPER", "Q"]);

        let errors = build_rows(HyprList::ConfigErrors, None, &src, &UserPrefs::default());
        assert_eq!(errors[0].primary.1, RowAction::ReloadConfig);
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn search_matches_every_word() {
        let src = Source { live: false };
        let rows = build_rows(HyprList::Binds, None, &src, &UserPrefs::default());
        let hits: Vec<&str> = rows
            .iter()
            .filter(|r| ["super", "term"].iter().all(|w| r.haystack.contains(w)))
            .map(|r| r.title.as_str())
            .collect();
        assert_eq!(hits, ["Terminal"]);
    }

    #[test]
    fn workspace_query_matches_numbers_1_to_99() {
        for q in ["ws 3", "workspace 12", "Go to Workspace 2"] {
            let item = query_workspace_item(q).expect(q);
            assert!(matches!(
                item.actions.as_slice(),
                [launch_core::Action::Hypr(
                    launch_core::HyprCommand::FocusWorkspace(_)
                )]
            ));
        }
        assert!(query_workspace_item("ws 0").is_none());
        assert!(query_workspace_item("ws 100").is_none());
        assert!(query_workspace_item("workspace").is_none());
    }

    #[test]
    fn settings_rows_step_both_ways_and_reset_only_what_changed() {
        let src = Source::new();
        let mut prefs = UserPrefs::default();
        let rows = build_rows(HyprList::Settings, None, &src, &prefs);
        assert!(!rows.is_empty());
        let resets = |r: &HyprRow| {
            r.more
                .iter()
                .any(|(_, a, _)| matches!(a, RowAction::ResetOption(Some(_))))
        };
        assert!(!rows.iter().any(resets));
        let first = &rows[0];
        let Some(RowAction::SetOption(key, up)) = arrow_action(first, true) else {
            panic!("a settings row changes its option");
        };
        assert!(matches!(
            arrow_action(first, false),
            Some(RowAction::SetOption(k, _)) if k == key
        ));
        prefs.hyprland_options.insert(key.to_owned(), up);
        let rows = build_rows(HyprList::Settings, None, &src, &prefs);
        assert_eq!(rows.iter().filter(|r| resets(r)).count(), 1);
    }
}
