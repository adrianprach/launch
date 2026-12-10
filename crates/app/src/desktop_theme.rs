//! The "Desktop" themes: Launch's palette taken from whatever the Linux desktop is themed with.
//!
//! Every [`Source`] can be picked on its own ("Desktop:gtk" …); plain "Desktop" takes the
//! first one found, in [`Source::ALL`] order. All plain file reads, plus Hyprland IPC:
//! - Omarchy's current theme (`~/.config/omarchy/current/theme/`): `colors.toml`, else its
//!   `ghostty.conf` / `kitty.conf` / `alacritty.toml`; the accent from `colors.toml`,
//!   `walker.css` (`@define-color selected-text`) or `hyprland.conf` (`$activeBorderColor`).
//! - pywal / wallust's pywal-compatible output (`~/.cache/wal/colors.json`).
//! - base16 schemes: Stylix (`~/.config/stylix/palette.json`) and tinty (its current scheme).
//! - The terminal's colours: Ghostty, kitty, Alacritty, foot (their XDG config files).
//! - GTK (`gtk-4.0` / `gtk-3.0` `gtk.css` and `colors.css`: libadwaita and GTK 3 named
//!   colours; matugen and wallust GTK templates land here).
//! - Waybar's `style.css`, and the launchers walker, wofi and rofi (`@define-color`, CSS
//!   `--vars` and rofi `name: value;`, following `@import`).
//!
//! With "Hyprland border as accent" on, Hyprland's `general:col.active_border` is the accent,
//! but only when the user set it (`"set": true`), so Hyprland's stock white border never wins.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use launch_core::theme_file::{GhosttyTheme, Rgb, ThemeColors, parse_ghostty_config_theme};

const MAX_FILE_BYTES: u64 = crate::theme::MAX_THEME_FILE_BYTES;
const MAX_INCLUDE_DEPTH: u8 = 3;
/// The terminal configs an Omarchy theme ships, in the order they're tried.
const OMARCHY_TERMINALS: [(Source, &str); 3] = [
    (Source::Ghostty, "ghostty.conf"),
    (Source::Kitty, "kitty.conf"),
    (Source::Alacritty, "alacritty.toml"),
];

/// Where to look. Built from the process environment on Linux; tests build it by hand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopEnv {
    pub config_home: PathBuf,
    pub cache_home: PathBuf,
    pub data_home: PathBuf,
}

impl DesktopEnv {
    /// `$XDG_CONFIG_HOME` / `$XDG_CACHE_HOME`, else `~/.config` / `~/.cache`.
    pub fn from_process() -> Option<Self> {
        use launch_core::xdg;
        Some(Self {
            config_home: xdg::config_home()?,
            cache_home: xdg::cache_home()?,
            data_home: xdg::data_home()?,
        })
    }

    fn omarchy_theme_dir(&self) -> PathBuf {
        self.config_home.join("omarchy/current/theme")
    }

    /// Every file detection may read, so a change to any of them (or a new one appearing)
    /// can be noticed with a handful of `stat`s.
    /// Every file any source reads directly, for [`fingerprint`].
    fn candidate_files(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = Source::ALL
            .into_iter()
            .flat_map(|source| source.files(self))
            .collect();
        let mut seen = std::collections::HashSet::new();
        files.retain(|f| seen.insert(f.clone()));
        files
    }

    fn pywal_colors(&self) -> PathBuf {
        self.cache_home.join("wal/colors.json")
    }

    fn stylix_palette(&self) -> PathBuf {
        self.config_home.join("stylix/palette.json")
    }

    fn tinty_dir(&self) -> PathBuf {
        self.data_home.join("tinted-theming/tinty")
    }

    fn gtk_files(&self) -> Vec<PathBuf> {
        [
            "gtk-4.0/gtk.css",
            "gtk-4.0/colors.css",
            "gtk-3.0/gtk.css",
            "gtk-3.0/colors.css",
        ]
        .iter()
        .map(|f| self.config_home.join(f))
        .collect()
    }

    /// Terminal config files, by the terminal source that reads them.
    fn terminal_configs(&self) -> Vec<(Source, PathBuf)> {
        let c = &self.config_home;
        vec![
            (Source::Ghostty, c.join("ghostty/config.ghostty")),
            (Source::Ghostty, c.join("ghostty/config")),
            (Source::Kitty, c.join("kitty/kitty.conf")),
            (Source::Alacritty, c.join("alacritty/alacritty.toml")),
            (Source::Foot, c.join("foot/foot.ini")),
        ]
    }
}

/// One place desktop colours can come from; each is a theme in the picker ("Desktop:<key>").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Omarchy,
    Pywal,
    Base16,
    Ghostty,
    Kitty,
    Alacritty,
    Foot,
    Gtk,
    Waybar,
    Walker,
    Wofi,
    Rofi,
}

impl Source {
    /// Every source, in the order plain "Desktop" tries them.
    pub const ALL: [Source; 12] = [
        Source::Omarchy,
        Source::Pywal,
        Source::Base16,
        Source::Ghostty,
        Source::Kitty,
        Source::Alacritty,
        Source::Foot,
        Source::Gtk,
        Source::Waybar,
        Source::Walker,
        Source::Wofi,
        Source::Rofi,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Source::Omarchy => "omarchy",
            Source::Pywal => "pywal",
            Source::Base16 => "base16",
            Source::Ghostty => "ghostty",
            Source::Kitty => "kitty",
            Source::Alacritty => "alacritty",
            Source::Foot => "foot",
            Source::Gtk => "gtk",
            Source::Waybar => "waybar",
            Source::Walker => "walker",
            Source::Wofi => "wofi",
            Source::Rofi => "rofi",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Omarchy => "Omarchy",
            Source::Pywal => "pywal",
            Source::Base16 => "base16",
            Source::Ghostty => "Ghostty",
            Source::Kitty => "kitty",
            Source::Alacritty => "Alacritty",
            Source::Foot => "foot",
            Source::Gtk => "GTK",
            Source::Waybar => "Waybar",
            Source::Walker => "Walker",
            Source::Wofi => "wofi",
            Source::Rofi => "rofi",
        }
    }

    /// The files this source reads directly (not what they include), so a change to any of
    /// them re-resolves the theme.
    fn files(self, env: &DesktopEnv) -> Vec<PathBuf> {
        let c = &env.config_home;
        match self {
            Source::Omarchy => {
                let dir = env.omarchy_theme_dir();
                let mut files: Vec<PathBuf> = ["colors.toml", "walker.css", "hyprland.conf"]
                    .into_iter()
                    .chain(OMARCHY_TERMINALS.map(|(_, file)| file))
                    .map(|f| dir.join(f))
                    .collect();
                files.push(c.join("omarchy/current/theme.name"));
                files
            }
            Source::Pywal => vec![env.pywal_colors()],
            Source::Base16 => {
                let current = env.tinty_dir().join("current_scheme");
                let mut files = vec![env.stylix_palette(), current];
                files.extend(tinty_scheme(env));
                files
            }
            Source::Ghostty | Source::Kitty | Source::Alacritty | Source::Foot => env
                .terminal_configs()
                .into_iter()
                .filter(|(term, _)| *term == self)
                .map(|(_, path)| path)
                .collect(),
            Source::Gtk => env.gtk_files(),
            Source::Waybar => vec![c.join("waybar/style.css")],
            Source::Walker => {
                let mut files = vec![c.join("walker/config.toml")];
                files.extend(walker_files(env));
                files
            }
            Source::Wofi => vec![c.join("wofi/style.css")],
            Source::Rofi => rofi_files(env),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|s| s.key().eq_ignore_ascii_case(key.trim()))
    }
}

/// A resolved desktop palette.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopTheme {
    pub theme: GhosttyTheme,
    /// The desktop's own accent; overrides Launch's accent swatch when present.
    pub accent: Option<Rgb>,
    /// Where it came from, for Settings ("Omarchy · tokyo-night", "pywal", "kitty", …).
    pub source: String,
}

/// What detection depends on: the candidate files (resolved through symlinks, with mtimes)
/// and Hyprland's border. Compared on each launcher show to decide whether to re-resolve.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fingerprint {
    files: Vec<(PathBuf, Option<PathBuf>, Option<SystemTime>)>,
    border: Option<Rgb>,
}

pub fn fingerprint(env: &DesktopEnv, border: Option<Rgb>) -> Fingerprint {
    let files = env
        .candidate_files()
        .into_iter()
        .map(|path| {
            let real = std::fs::canonicalize(&path).ok();
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            (path, real, mtime)
        })
        .collect();
    Fingerprint { files, border }
}

/// Finds a desktop palette: from `choice`, or the first source found when `None`. `border` is
/// Hyprland's active border (already `None` when the user turned that off); when set it is
/// the accent. `ghostty_theme` resolves a Ghostty `theme = Name` to the theme file's text.
pub fn detect(
    env: &DesktopEnv,
    choice: Option<Source>,
    border: Option<Rgb>,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<DesktopTheme> {
    let mut found = match choice {
        Some(source) => detect_source(env, source, ghostty_theme),
        None => Source::ALL
            .into_iter()
            .find_map(|source| detect_source(env, source, ghostty_theme)),
    }?;
    if border.is_some() {
        found.accent = border;
    }
    Some(found)
}

/// The sources that have colours right now, for the theme picker.
pub fn available(
    env: &DesktopEnv,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Vec<(Source, String)> {
    Source::ALL
        .into_iter()
        .filter_map(|source| Some((source, detect_source(env, source, ghostty_theme)?.source)))
        .collect()
}

pub fn detect_source(
    env: &DesktopEnv,
    source: Source,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<DesktopTheme> {
    match source {
        Source::Ghostty | Source::Kitty | Source::Alacritty | Source::Foot => {
            detect_terminal(env, source, ghostty_theme)
        }
        Source::Omarchy => detect_omarchy(env, ghostty_theme),
        Source::Pywal => detect_pywal(env),
        Source::Base16 => detect_base16(env),
        Source::Walker => detect_css(Source::Walker, &walker_files(env)),
        Source::Gtk | Source::Waybar | Source::Wofi | Source::Rofi => {
            detect_css(source, &source.files(env))
        }
    }
}

fn detect_omarchy(
    env: &DesktopEnv,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<DesktopTheme> {
    let dir = env.omarchy_theme_dir();
    if !dir.is_dir() {
        return None;
    }
    let (theme, mut accent) = if let Some((theme, accent)) =
        read_small(&dir.join("colors.toml")).and_then(|t| parse_colors_toml(&t))
    {
        (theme, accent)
    } else {
        let theme = OMARCHY_TERMINALS
            .into_iter()
            .find_map(|(term, file)| terminal_theme(term, &dir.join(file), ghostty_theme))?;
        (theme, None)
    };
    if accent.is_none() {
        accent = read_small(&dir.join("walker.css")).and_then(|css| {
            let vars = parse_css_vars(&css);
            ["selected-text", "accent", "border"]
                .iter()
                .find_map(|k| resolve_var(&vars, k))
        });
    }
    if accent.is_none() {
        accent = read_small(&dir.join("hyprland.conf")).and_then(|t| parse_hypr_active_border(&t));
    }

    let name = read_small(&env.config_home.join("omarchy/current/theme.name"))
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| {
            std::fs::canonicalize(&dir)
                .ok()?
                .file_name()?
                .to_str()
                .map(str::to_owned)
        });
    let source = match name {
        Some(n) if n != "theme" => format!("Omarchy · {n}"),
        _ => "Omarchy".to_owned(),
    };
    Some(DesktopTheme {
        theme,
        accent,
        source,
    })
}

fn detect_pywal(env: &DesktopEnv) -> Option<DesktopTheme> {
    let text = read_small(&env.pywal_colors())?;
    Some(DesktopTheme {
        theme: parse_pywal_json(&text)?,
        accent: None,
        source: "pywal".to_owned(),
    })
}

fn detect_terminal(
    env: &DesktopEnv,
    term: Source,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<DesktopTheme> {
    term.files(env).into_iter().find_map(|path| {
        Some(DesktopTheme {
            theme: terminal_theme(term, &path, ghostty_theme)?,
            accent: None,
            source: term.label().to_owned(),
        })
    })
}

/// The colours in a terminal's config file, read the way that terminal reads it.
fn terminal_theme(
    term: Source,
    path: &Path,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<GhosttyTheme> {
    match term {
        Source::Ghostty => read_small(path).and_then(|t| ghostty_colors(&t, ghostty_theme)),
        Source::Kitty => kitty_theme(path),
        Source::Alacritty => alacritty_theme(path),
        Source::Foot => read_small(path).and_then(|t| parse_foot_ini(&t)),
        _ => None,
    }
}

/// base16: Stylix's generated `palette.json`, else tinty's current scheme file.
fn detect_base16(env: &DesktopEnv) -> Option<DesktopTheme> {
    if let Some(text) = read_small(&env.stylix_palette())
        && let Some((theme, accent)) = parse_base16(&text)
    {
        return Some(DesktopTheme {
            theme,
            accent: Some(accent),
            source: "base16 · Stylix".to_owned(),
        });
    }
    let (name, path) = tinty_current(env)?;
    let (theme, accent) = parse_base16(&read_small(&path)?)?;
    Some(DesktopTheme {
        theme,
        accent: Some(accent),
        source: format!("base16 · {name}"),
    })
}

/// tinty's current scheme: its name and the scheme YAML that exists for it.
fn tinty_current(env: &DesktopEnv) -> Option<(String, PathBuf)> {
    let dir = env.tinty_dir();
    let current = read_small(&dir.join("current_scheme"))?;
    let (system, name) = current.trim().split_once('-')?;
    let schemes = dir.join("repos/schemes").join(system);
    let path = ["yaml", "yml"]
        .iter()
        .map(|ext| schemes.join(format!("{name}.{ext}")))
        .find(|p| p.is_file())?;
    Some((name.to_owned(), path))
}

fn tinty_scheme(env: &DesktopEnv) -> Option<PathBuf> {
    tinty_current(env).map(|(_, path)| path)
}

/// Colours from CSS-like files (GTK, Waybar, walker, wofi, rofi).
fn detect_css(source: Source, files: &[PathBuf]) -> Option<DesktopTheme> {
    let mut vars = Vec::new();
    for file in files {
        css_read(file, &mut vars, 0);
    }
    let (theme, accent) = theme_from_vars(&vars)?;
    Some(DesktopTheme {
        theme,
        accent,
        source: source.label().to_owned(),
    })
}

fn css_read(path: &Path, vars: &mut Vec<(String, String)>, depth: u8) {
    let Some(text) = read_small(path) else {
        return;
    };
    if depth < MAX_INCLUDE_DEPTH {
        let dir = path.parent().unwrap_or(Path::new("/"));
        for import in css_imports(&text) {
            css_read(&resolve_relative(dir, &import), vars, depth + 1);
        }
    }
    for (name, value) in parse_css_vars(&text) {
        vars.retain(|(n, _)| *n != name);
        vars.push((name, value));
    }
}

/// walker's theme: `theme = "name"` in `config.toml` → `themes/<name>.css` or
/// `themes/<name>/style.css`; else its `style.css`.
fn walker_files(env: &DesktopEnv) -> Vec<PathBuf> {
    let dir = env.config_home.join("walker");
    let name = read_small(&dir.join("config.toml")).and_then(|t| {
        t.lines()
            .filter_map(toml_kv)
            .find(|(k, _)| k == "theme")
            .map(|(_, v)| v)
    });
    let mut files = Vec::new();
    if let Some(name) = name {
        files.push(dir.join(format!("themes/{name}.css")));
        files.push(dir.join(format!("themes/{name}/style.css")));
    }
    files.push(dir.join("style.css"));
    files.retain(|f| f.is_file());
    files.truncate(1);
    files
}

/// rofi: `config.rasi`, the theme it names with `@theme "name"` (user, data or system
/// themes), and what either `@import`s.
fn rofi_files(env: &DesktopEnv) -> Vec<PathBuf> {
    let config = env.config_home.join("rofi/config.rasi");
    let mut files = Vec::new();
    if let Some(text) = read_small(&config) {
        let theme = text.lines().find_map(|l| {
            let rest = l.trim().strip_prefix("@theme")?;
            Some(
                rest.trim()
                    .trim_end_matches(';')
                    .trim_matches('"')
                    .to_owned(),
            )
        });
        if let Some(theme) = theme.filter(|t| !t.is_empty()) {
            let file = if theme.ends_with(".rasi") {
                theme
            } else {
                format!("{theme}.rasi")
            };
            let candidates = [
                resolve_relative(&env.config_home.join("rofi"), &file),
                env.config_home.join("rofi/themes").join(&file),
                env.data_home.join("rofi/themes").join(&file),
                PathBuf::from("/usr/share/rofi/themes").join(&file),
            ];
            files.extend(candidates.into_iter().find(|p| p.is_file()));
        }
    }
    files.push(config);
    files
}

/// Reads `general:col.active_border` from the running Hyprland, when the user set it.
#[cfg(target_os = "linux")]
pub fn hyprland_border() -> Option<Rgb> {
    parse_hypr_option_reply(&crate::hyprland::get_option(
        crate::hyprland::ACTIVE_BORDER,
    )?)
}

#[cfg(not(target_os = "linux"))]
pub fn hyprland_border() -> Option<Rgb> {
    None
}

/// Reads a config or theme file, skipping anything over [`MAX_FILE_BYTES`].
pub(crate) fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

// ---------------------------------------------------------------------------------------------
// Colour tokens
// ---------------------------------------------------------------------------------------------

/// `#rrggbb`, `#rgb`, `rrggbb`, `0xrrggbb`, `rgb(rrggbb)`, `rgba(rrggbbaa)`, `#rrggbbaa`, and
/// Hyprland's `aarrggbb` (8 digits with no `#`/`rgba(`, as `getoption` prints).
pub fn parse_color(raw: &str) -> Option<Rgb> {
    let s = raw.trim().trim_end_matches(';').trim();
    let s = s.trim_matches(|c| c == '"' || c == '\'');
    if let Some(inner) = s
        .strip_prefix("rgba(")
        .or_else(|| s.strip_prefix("rgb("))
        .and_then(|r| r.strip_suffix(')'))
    {
        // CSS `rgb(30, 30, 46)` / `rgba(30, 30, 46, 0.9)` / `rgb(30 30 46 / 90%)`.
        let parts: Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 3 && parts[..3].iter().all(|p| p.parse::<f32>().is_ok()) {
            let ch = |p: &str| p.parse::<f32>().map(|v| v.round().clamp(0.0, 255.0) as u8);
            return Some(Rgb::new(
                ch(parts[0]).ok()?,
                ch(parts[1]).ok()?,
                ch(parts[2]).ok()?,
            ));
        }
        let hex = inner.trim().trim_start_matches('#');
        return match hex.len() {
            6 | 8 => Rgb::from_hex(&hex[..6]),
            _ => None,
        };
    }
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return match hex.len() {
            6 => Rgb::from_hex(hex),
            8 => Rgb::from_hex(&hex[2..]),
            _ => None,
        };
    }
    if let Some(hex) = s.strip_prefix('#') {
        return match hex.len() {
            3 | 6 => Rgb::from_hex(hex),
            8 => Rgb::from_hex(&hex[..6]),
            _ => None,
        };
    }
    match s.len() {
        6 => Rgb::from_hex(s),
        8 if s.chars().all(|c| c.is_ascii_hexdigit()) => Rgb::from_hex(&s[2..]),
        _ => None,
    }
}

/// The handful of colours every source can supply, turned into a `GhosttyTheme`.
#[derive(Default)]
struct Colors {
    bg: Option<Rgb>,
    fg: Option<Rgb>,
    sel_bg: Option<Rgb>,
    sel_fg: Option<Rgb>,
    cursor: Option<Rgb>,
    palette: [Option<Rgb>; 16],
}

impl Colors {
    fn into_theme(self) -> Option<GhosttyTheme> {
        // A bright slot falls back to its normal one and vice versa (`i ^ 8`).
        let palette = std::array::from_fn(|i| self.palette[i].or(self.palette[i ^ 8]));
        Some(GhosttyTheme::from_colors(ThemeColors {
            background: Some(self.bg?),
            foreground: Some(self.fg?),
            selection_background: self.sel_bg,
            selection_foreground: self.sel_fg,
            cursor: self.cursor,
            palette,
        }))
    }
}

fn color_index(key: &str, prefix: &str) -> Option<usize> {
    key.strip_prefix(prefix)?
        .parse::<usize>()
        .ok()
        .filter(|&i| i < 16)
}

// ---------------------------------------------------------------------------------------------
// Parsers
// ---------------------------------------------------------------------------------------------

/// Omarchy's `colors.toml`: flat `key = "#hex"` lines (`background`, `foreground`, `cursor`,
/// `selection_background`, `selection_foreground`, `accent`, `color0`…`color15`).
pub fn parse_colors_toml(text: &str) -> Option<(GhosttyTheme, Option<Rgb>)> {
    let mut c = Colors::default();
    let mut accent = None;
    for raw_line in text.lines() {
        let Some((k, v)) = toml_kv(raw_line) else {
            continue;
        };
        let Some(color) = parse_color(&v) else {
            continue;
        };
        match k.as_str() {
            "background" => c.bg = Some(color),
            "foreground" => c.fg = Some(color),
            "cursor" => c.cursor = Some(color),
            "selection_background" => c.sel_bg = Some(color),
            "selection_foreground" => c.sel_fg = Some(color),
            "accent" => accent = Some(color),
            _ => {
                if let Some(i) = color_index(&k, "color") {
                    c.palette[i] = Some(color);
                }
            }
        }
    }
    Some((c.into_theme()?, accent))
}

/// One `key = value` TOML line with the value's quotes and trailing comment removed.
fn toml_kv(raw_line: &str) -> Option<(String, String)> {
    let line = raw_line.trim();
    if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
        return None;
    }
    let (k, v) = line.split_once('=')?;
    let k = k.trim().trim_matches('"').to_owned();
    let v = v.trim();
    let v = if let Some(rest) = v.strip_prefix('"') {
        rest.split('"').next()?.to_owned()
    } else if let Some(rest) = v.strip_prefix('\'') {
        rest.split('\'').next()?.to_owned()
    } else {
        v.split('#').next()?.trim().to_owned()
    };
    Some((k, v))
}

/// pywal's `colors.json` (`special.background/foreground/cursor`, `colors.color0…15`).
pub fn parse_pywal_json(text: &str) -> Option<GhosttyTheme> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let get = |section: &str, key: &str| v.get(section)?.get(key)?.as_str().and_then(parse_color);
    let mut c = Colors {
        bg: get("special", "background"),
        fg: get("special", "foreground"),
        cursor: get("special", "cursor"),
        ..Colors::default()
    };
    for (i, slot) in c.palette.iter_mut().enumerate() {
        *slot = get("colors", &format!("color{i}"));
    }
    c.into_theme()
}

/// Ghostty config: inline colours (`background = …`, `palette = N=…`), else `theme = Name`
/// (the light/dark form picks the dark theme; desktops theme the dark side).
fn ghostty_colors(
    text: &str,
    ghostty_theme: &dyn Fn(&str) -> Option<String>,
) -> Option<GhosttyTheme> {
    let mut has_bg = false;
    let mut has_fg = false;
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once('=')
            && !v.trim().is_empty()
        {
            match k.trim() {
                "background" => has_bg = true,
                "foreground" => has_fg = true,
                _ => {}
            }
        }
    }
    if has_bg && has_fg {
        return Some(GhosttyTheme::parse(text));
    }
    let name = match parse_ghostty_config_theme(text)? {
        launch_core::theme_file::GhosttyThemeSpec::Single(n) => n,
        launch_core::theme_file::GhosttyThemeSpec::LightDark { dark, .. } => dark,
    };
    let mut theme_text = ghostty_theme(&name)?;
    // Inline colours after the theme line still win.
    theme_text.push('\n');
    theme_text.push_str(text);
    Some(GhosttyTheme::parse(&theme_text))
}

/// kitty's config: `background #hex`, `color0 #hex`, …, following `include` lines.
fn kitty_theme(path: &Path) -> Option<GhosttyTheme> {
    let mut c = Colors::default();
    kitty_read(path, &mut c, 0);
    c.into_theme()
}

fn kitty_read(path: &Path, c: &mut Colors, depth: u8) {
    let Some(text) = read_small(path) else {
        return;
    };
    let dir = path.parent().unwrap_or(Path::new("/"));
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(inc) = line.strip_prefix("include ")
            && depth < MAX_INCLUDE_DEPTH
        {
            kitty_read(&resolve_relative(dir, inc.trim()), c, depth + 1);
            continue;
        }
        parse_kitty_line(line, c);
    }
}

fn parse_kitty_line(line: &str, c: &mut Colors) {
    if line.starts_with('#') {
        return;
    }
    let mut parts = line.split_whitespace();
    let (Some(k), Some(v)) = (parts.next(), parts.next()) else {
        return;
    };
    let Some(color) = parse_color(v) else {
        return;
    };
    match k {
        "background" => c.bg = Some(color),
        "foreground" => c.fg = Some(color),
        "cursor" => c.cursor = Some(color),
        "selection_background" => c.sel_bg = Some(color),
        "selection_foreground" => c.sel_fg = Some(color),
        _ => {
            if let Some(i) = color_index(k, "color") {
                c.palette[i] = Some(color);
            }
        }
    }
}

/// Parses kitty config text (no includes).
#[cfg(test)]
pub fn parse_kitty_conf(text: &str) -> Option<GhosttyTheme> {
    let mut c = Colors::default();
    for line in text.lines() {
        parse_kitty_line(line.trim(), &mut c);
    }
    c.into_theme()
}

/// Alacritty's TOML: `[colors.primary]`, `[colors.normal]`, `[colors.bright]`,
/// `[colors.cursor]`, `[colors.selection]`, following `import` / `general.import` files first
/// (the importing file's own colours win).
fn alacritty_theme(path: &Path) -> Option<GhosttyTheme> {
    let mut c = Colors::default();
    alacritty_read(path, &mut c, 0);
    c.into_theme()
}

fn alacritty_read(path: &Path, c: &mut Colors, depth: u8) {
    let Some(text) = read_small(path) else {
        return;
    };
    if depth < MAX_INCLUDE_DEPTH {
        let dir = path.parent().unwrap_or(Path::new("/"));
        for import in alacritty_imports(&text) {
            alacritty_read(&resolve_relative(dir, &import), c, depth + 1);
        }
    }
    parse_alacritty_into(&text, c);
}

fn alacritty_imports(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut section = String::new();
    let mut in_array = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_owned();
            continue;
        }
        let collect = |s: &str, out: &mut Vec<String>| {
            for piece in s.split(',') {
                let p = piece
                    .trim()
                    .trim_matches(|ch| ch == '[' || ch == ']')
                    .trim();
                let p = p.trim_matches(|ch| ch == '"' || ch == '\'');
                if !p.is_empty() {
                    out.push(p.to_owned());
                }
            }
        };
        if in_array {
            collect(line, &mut out);
            in_array = !line.contains(']');
            continue;
        }
        if (section.is_empty() || section == "general")
            && let Some((k, v)) = line.split_once('=')
            && k.trim() == "import"
        {
            collect(v, &mut out);
            in_array = v.contains('[') && !v.contains(']');
        }
    }
    out
}

const ALACRITTY_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

fn parse_alacritty_into(text: &str, c: &mut Colors) {
    let mut section = String::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_owned();
            continue;
        }
        let Some((k, v)) = toml_kv(line) else {
            continue;
        };
        let Some(color) = parse_color(&v) else {
            continue;
        };
        let k = k.as_str();
        match section.as_str() {
            "colors.primary" => match k {
                "background" => c.bg = Some(color),
                "foreground" => c.fg = Some(color),
                _ => {}
            },
            "colors.cursor" if k == "cursor" => c.cursor = Some(color),
            "colors.selection" => match k {
                "background" => c.sel_bg = Some(color),
                "text" => c.sel_fg = Some(color),
                _ => {}
            },
            "colors.normal" | "colors.bright" => {
                let base = if section == "colors.bright" { 8 } else { 0 };
                if let Some(i) = ALACRITTY_NAMES.iter().position(|n| *n == k) {
                    c.palette[base + i] = Some(color);
                }
            }
            _ => {}
        }
    }
}

/// Parses Alacritty TOML text (no imports).
#[cfg(test)]
pub fn parse_alacritty_toml(text: &str) -> Option<GhosttyTheme> {
    let mut c = Colors::default();
    parse_alacritty_into(text, &mut c);
    c.into_theme()
}

/// foot's `foot.ini`: `[colors]` (or foot 1.24's `[colors-dark]`) with `background`,
/// `foreground`, `regular0…7`, `bright0…7`, `selection-background/foreground`, `cursor`.
pub fn parse_foot_ini(text: &str) -> Option<GhosttyTheme> {
    let mut c = Colors::default();
    let mut in_colors = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_colors = matches!(name.trim(), "colors" | "colors-dark");
            continue;
        }
        if !in_colors {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.split('#').next().unwrap_or("").trim();
        if k == "cursor" {
            // `cursor=<text> <cursor>`
            c.cursor = v.split_whitespace().nth(1).and_then(parse_color);
            continue;
        }
        let Some(color) = parse_color(v) else {
            continue;
        };
        match k {
            "background" => c.bg = Some(color),
            "foreground" => c.fg = Some(color),
            "selection-background" => c.sel_bg = Some(color),
            "selection-foreground" => c.sel_fg = Some(color),
            _ => {
                if let Some(i) = color_index(k, "regular").filter(|&i| i < 8) {
                    c.palette[i] = Some(color);
                } else if let Some(i) = color_index(k, "bright").filter(|&i| i < 8) {
                    c.palette[i + 8] = Some(color);
                }
            }
        }
    }
    c.into_theme()
}

/// GTK-style `@define-color name value;` lines (walker, waybar, swayosd, mako css).
/// Later definitions win; a value naming another colour (`@foo`) is resolved by [`lookup`].
pub fn parse_gtk_css_colors(css: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for raw_line in css.lines() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("@define-color") else {
            continue;
        };
        let rest = rest.trim().trim_end_matches(';').trim();
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        out.retain(|(n, _)| n != name);
        out.push((name.to_owned(), value.trim().to_owned()));
    }
    out
}

/// Colour variables from CSS-like text: GTK `@define-color name value;`, CSS custom
/// properties `--name: value;` and rofi's `name: value;` (only values that are colours or
/// references to other variables). Later definitions win.
pub fn parse_css_vars(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = parse_gtk_css_colors(text);
    for raw in text.split(['\n', ';', '{', '}']) {
        let line = raw.trim();
        if line.starts_with('@') || line.starts_with("//") || line.starts_with("/*") {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().trim_start_matches("--");
        let value = value.trim().trim_end_matches("!important").trim();
        if name.is_empty()
            || name.contains(char::is_whitespace)
            || !(parse_color(value).is_some() || var_ref(value).is_some())
        {
            continue;
        }
        out.retain(|(n, _)| n != name);
        out.push((name.to_owned(), value.to_owned()));
    }
    out
}

/// `@name` (GTK, rofi) or `var(--name)` (CSS).
fn var_ref(value: &str) -> Option<&str> {
    let v = value.trim();
    if let Some(name) = v.strip_prefix('@') {
        return Some(name.trim());
    }
    v.strip_prefix("var(")?
        .strip_suffix(')')
        .map(|n| n.trim().trim_start_matches("--"))
}

/// `@import "file.css";` / `@import url("file.css");` / rofi `@import "file"`.
fn css_imports(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let rest = l
                .trim()
                .strip_prefix("@import")?
                .trim()
                .trim_end_matches(';');
            let rest = rest
                .strip_prefix("url(")
                .and_then(|r| r.strip_suffix(')'))
                .unwrap_or(rest);
            let file = rest.trim().trim_matches(|c| c == '"' || c == '\'');
            (!file.is_empty()).then(|| {
                if file.contains('.') {
                    file.to_owned()
                } else {
                    format!("{file}.rasi")
                }
            })
        })
        .collect()
}

/// Background names, most specific first (libadwaita, GTK 3, CSS/rofi, Catppuccin, matugen).
const BG_NAMES: &[&str] = &[
    "window_bg_color",
    "theme_bg_color",
    "background",
    "background-color",
    "bg",
    "bg0",
    "base",
    "surface",
    "view_bg_color",
    "bg_color",
];
const FG_NAMES: &[&str] = &[
    "window_fg_color",
    "theme_fg_color",
    "foreground",
    "foreground-color",
    "text-color",
    "fg",
    "fg0",
    "text",
    "on_surface",
    "on_background",
    "view_fg_color",
    "fg_color",
];
const ACCENT_NAMES: &[&str] = &[
    "accent_bg_color",
    "accent_color",
    "accent",
    "primary",
    "selected-text",
    "theme_selected_bg_color",
    "selected_bg_color",
    "selected",
    "selected-normal-background",
    "active",
    "border-color",
    "border",
    "blue",
];
const SEL_FG_NAMES: &[&str] = &[
    "accent_fg_color",
    "theme_selected_fg_color",
    "selected_fg_color",
    "on_primary",
    "selected-normal-foreground",
];

/// Resolves a variable, following `@name` / `var(--name)` references.
fn resolve_var(vars: &[(String, String)], name: &str) -> Option<Rgb> {
    let mut name = name.to_owned();
    for _ in 0..8 {
        let value = &vars.iter().find(|(n, _)| *n == name)?.1;
        match var_ref(value) {
            Some(next) => name = next.to_owned(),
            None => return parse_color(value),
        }
    }
    None
}

/// A theme from named colour variables: needs a background and a foreground.
fn theme_from_vars(vars: &[(String, String)]) -> Option<(GhosttyTheme, Option<Rgb>)> {
    let first = |names: &[&str]| names.iter().find_map(|n| resolve_var(vars, n));
    let accent = first(ACCENT_NAMES);
    let c = Colors {
        bg: first(BG_NAMES),
        fg: first(FG_NAMES),
        sel_bg: accent,
        sel_fg: first(SEL_FG_NAMES),
        cursor: accent,
        ..Colors::default()
    };
    Some((c.into_theme()?, accent))
}

/// A base16 scheme (Stylix `palette.json`, a tinty/base16 YAML file): `base00`…`base0F`.
/// Background base00, text base05, selection base02, accent base0D (blue).
pub fn parse_base16(text: &str) -> Option<(GhosttyTheme, Rgb)> {
    let mut base: [Option<Rgb>; 16] = [None; 16];
    for raw in text.split([',', '\n', '{', '}']) {
        let Some((k, v)) = raw.split_once(':') else {
            continue;
        };
        let k = k.trim().trim_matches('"').to_ascii_lowercase();
        let Some(i) = k
            .strip_prefix("base0")
            .and_then(|d| u8::from_str_radix(d, 16).ok())
        else {
            continue;
        };
        let v = v.trim().trim_matches(|c| c == '"' || c == '\'');
        if let Some(c) = parse_color(v) {
            base[usize::from(i)] = Some(c);
        }
    }
    let b = |i: usize| base[i];
    let accent = b(0xD)?;
    let c = Colors {
        bg: b(0x0),
        fg: b(0x5),
        sel_bg: b(0x2),
        sel_fg: b(0x5),
        cursor: b(0x5),
        palette: [
            b(0x1).or(b(0x0)),
            b(0x8),
            b(0xB),
            b(0xA),
            b(0xD),
            b(0xE),
            b(0xC),
            b(0x5),
            b(0x3),
            b(0x8),
            b(0xB),
            b(0xA),
            b(0xD),
            b(0xE),
            b(0xC),
            b(0x7),
        ],
    };
    Some((c.into_theme()?, accent))
}

/// Omarchy's `hyprland.conf`: `$activeBorderColor = rgb(…)` (first colour of a gradient), else
/// a literal `col.active_border = …`.
pub fn parse_hypr_active_border(text: &str) -> Option<Rgb> {
    let mut var = None;
    let mut literal = None;
    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let first = || v.split_whitespace().find_map(parse_color);
        match k.trim() {
            "$activeBorderColor" => var = first(),
            "col.active_border" => literal = literal.or_else(first),
            _ => {}
        }
    }
    var.or(literal)
}

/// `j/getoption general:col.active_border` → the first gradient colour, only when `"set": true`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_hypr_option_reply(reply: &str) -> Option<Rgb> {
    let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
    if v.get("set").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    if let Some(grad) = v.get("gradient").and_then(serde_json::Value::as_str) {
        return grad.split_whitespace().find_map(parse_color);
    }
    match v.get("int").or_else(|| v.get("color")) {
        Some(serde_json::Value::Number(n)) => {
            let argb = n.as_u64()?;
            Some(Rgb::new((argb >> 16) as u8, (argb >> 8) as u8, argb as u8))
        }
        Some(serde_json::Value::String(s)) => parse_color(s),
        _ => None,
    }
}

fn resolve_relative(dir: &Path, raw: &str) -> PathBuf {
    let raw = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    dir.join(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::test_support::TempDir;

    /// An empty desktop under a temp dir (removed when the `TempDir` drops).
    fn temp_env(label: &str) -> (TempDir, DesktopEnv) {
        let root = TempDir::new(&format!("desktop-theme-{label}"));
        let env = DesktopEnv {
            config_home: root.join("config"),
            cache_home: root.join("cache"),
            data_home: root.join("data"),
        };
        (root, env)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn no_ghostty(_: &str) -> Option<String> {
        None
    }

    const RED: Rgb = Rgb::new(0xff, 0, 0);

    #[test]
    fn css_rgb_decimal_and_vars() {
        assert_eq!(
            parse_color("rgba(30, 30, 46, 0.9)"),
            Some(Rgb::new(30, 30, 46))
        );
        assert_eq!(
            parse_color("rgb(30 30 46 / 90%)"),
            Some(Rgb::new(30, 30, 46))
        );
        let vars = parse_css_vars(
            ":root { --bg: #101010; --fg: var(--text); --text: #eeeeee; }\n\
             * { background: @bg0; bg0: #202020; selected: #ff8800; }",
        );
        assert_eq!(resolve_var(&vars, "fg"), Some(Rgb::new(0xee, 0xee, 0xee)));
        assert_eq!(
            resolve_var(&vars, "background"),
            Some(Rgb::new(0x20, 0x20, 0x20))
        );
        assert_eq!(
            resolve_var(&vars, "selected"),
            Some(Rgb::new(0xff, 0x88, 0))
        );
    }

    #[test]
    fn each_source_can_be_picked_and_listed() {
        let (_root, env) = temp_env("sources");
        // libadwaita named colours (what matugen's GTK template writes).
        write(
            &env.config_home.join("gtk-4.0/gtk.css"),
            "@import 'colors.css';\n",
        );
        write(
            &env.config_home.join("gtk-4.0/colors.css"),
            "@define-color window_bg_color #1e1e2e;\n@define-color window_fg_color #cdd6f4;\n\
             @define-color accent_bg_color #89b4fa;\n",
        );
        // Catppuccin-style Waybar colours behind an @import.
        write(
            &env.config_home.join("waybar/style.css"),
            "@import \"mocha.css\";\n* { font-family: sans; }\n",
        );
        write(
            &env.config_home.join("waybar/mocha.css"),
            "@define-color base #11111b;\n@define-color text #ffffff;\n@define-color mauve #cba6f7;\n\
             @define-color accent @mauve;\n",
        );
        // rofi theme named from config.rasi.
        write(
            &env.config_home.join("rofi/config.rasi"),
            "configuration { }\n@theme \"nord\"\n",
        );
        write(
            &env.config_home.join("rofi/themes/nord.rasi"),
            "* {\n  background: #2e3440;\n  foreground: #eceff4;\n  selected: #88c0d0;\n}\n",
        );
        // Stylix's base16 palette.
        write(
            &env.config_home.join("stylix/palette.json"),
            r#"{"base00":"282828","base02":"504945","base05":"ebdbb2","base0D":"83a598","base08":"fb4934"}"#,
        );

        let listed: Vec<Source> = available(&env, &no_ghostty)
            .into_iter()
            .map(|(s, _)| s)
            .collect();
        assert_eq!(
            listed,
            vec![Source::Base16, Source::Gtk, Source::Waybar, Source::Rofi]
        );

        let gtk = detect(&env, Some(Source::Gtk), None, &no_ghostty).unwrap();
        assert_eq!(gtk.theme.background, Rgb::new(0x1e, 0x1e, 0x2e));
        assert_eq!(gtk.accent, Some(Rgb::new(0x89, 0xb4, 0xfa)));

        let bar = detect(&env, Some(Source::Waybar), None, &no_ghostty).unwrap();
        assert_eq!(bar.theme.background, Rgb::new(0x11, 0x11, 0x1b));
        assert_eq!(bar.accent, Some(Rgb::new(0xcb, 0xa6, 0xf7)));

        let rofi = detect(&env, Some(Source::Rofi), None, &no_ghostty).unwrap();
        assert_eq!(rofi.theme.foreground, Rgb::new(0xec, 0xef, 0xf4));
        assert_eq!(rofi.accent, Some(Rgb::new(0x88, 0xc0, 0xd0)));

        let auto = detect(&env, None, None, &no_ghostty).unwrap();
        assert_eq!(auto.source, "base16 · Stylix");
        assert_eq!(auto.accent, Some(Rgb::new(0x83, 0xa5, 0x98)));
        // The Hyprland border, when wanted, beats the source's accent.
        let bordered = detect(&env, Some(Source::Gtk), Some(RED), &no_ghostty).unwrap();
        assert_eq!(bordered.accent, Some(RED));
        // A source with nothing there gives nothing (the cache then falls back to auto).
        assert!(detect(&env, Some(Source::Wofi), None, &no_ghostty).is_none());
        assert_eq!(Source::from_key("GTK"), Some(Source::Gtk));
    }

    #[test]
    fn tinty_current_scheme_yaml() {
        let (_root, env) = temp_env("tinty");
        let dir = env.data_home.join("tinted-theming/tinty");
        write(&dir.join("current_scheme"), "base16-nord\n");
        write(
            &dir.join("repos/schemes/base16/nord.yaml"),
            "system: \"base16\"\nname: \"Nord\"\npalette:\n  base00: \"#2E3440\"\n  \
             base05: \"#E5E9F0\"\n  base0D: \"#81A1C1\"\n",
        );
        let found = detect(&env, Some(Source::Base16), None, &no_ghostty).unwrap();
        assert_eq!(found.source, "base16 · nord");
        assert_eq!(found.theme.background, Rgb::new(0x2e, 0x34, 0x40));
        assert_eq!(found.accent, Some(Rgb::new(0x81, 0xa1, 0xc1)));
    }

    #[test]
    fn color_tokens() {
        let c = Rgb::new(0x7a, 0xa2, 0xf7);
        for raw in [
            "#7aa2f7",
            "7aa2f7",
            "0x7aa2f7",
            "rgb(7aa2f7)",
            "rgba(7aa2f7ee)",
            "#7aa2f7ff",
            "ff7aa2f7",
            "'#7aa2f7'",
            "#7aa2f7;",
        ] {
            assert_eq!(parse_color(raw), Some(c), "{raw}");
        }
        assert_eq!(parse_color("#fff"), Some(Rgb::new(255, 255, 255)));
        assert_eq!(parse_color("45deg"), None);
        assert_eq!(parse_color("@accent"), None);
    }

    #[test]
    fn omarchy_colors_toml() {
        let (theme, accent) = parse_colors_toml(
            "# Tokyo Night\naccent = \"#7aa2f7\"\nbackground = \"#1a1b26\"\nforeground = '#a9b1d6' # fg\n\
             selection_background = \"#7aa2f7\"\ncolor1 = \"#f7768e\"\ncolor12 = \"#7aa2f7\"\n",
        )
        .unwrap();
        assert_eq!(accent, Some(Rgb::new(0x7a, 0xa2, 0xf7)));
        assert_eq!(theme.background, Rgb::new(0x1a, 0x1b, 0x26));
        assert_eq!(theme.foreground, Rgb::new(0xa9, 0xb1, 0xd6));
        assert_eq!(theme.selection_background, Rgb::new(0x7a, 0xa2, 0xf7));
        assert_eq!(theme.palette[1], Rgb::new(0xf7, 0x76, 0x8e));
        // A missing bright colour borrows its normal twin and vice versa.
        assert_eq!(theme.palette[9], Rgb::new(0xf7, 0x76, 0x8e));
        assert_eq!(theme.palette[4], Rgb::new(0x7a, 0xa2, 0xf7));
        assert!(parse_colors_toml("accent = \"#ffffff\"").is_none());
    }

    #[test]
    fn pywal_json() {
        let json = r##"{"wallpaper":"/x.png","special":{"background":"#0f1117","foreground":"#d4d6dc","cursor":"#d4d6dc"},
            "colors":{"color0":"#0f1117","color1":"#a35d5d","color2":"#5da35d","color4":"#5d7da3","color15":"#d4d6dc"}}"##;
        let theme = parse_pywal_json(json).unwrap();
        assert_eq!(theme.background, Rgb::new(0x0f, 0x11, 0x17));
        assert_eq!(theme.palette[1], Rgb::new(0xa3, 0x5d, 0x5d));
        assert_eq!(theme.palette[4], Rgb::new(0x5d, 0x7d, 0xa3));
        assert!(parse_pywal_json("{}").is_none());
        assert!(parse_pywal_json("not json").is_none());
    }

    #[test]
    fn kitty_conf() {
        let theme = parse_kitty_conf(
            "# theme\nforeground #c0caf5\nbackground   #1a1b26\nselection_background #283457\n\
             color1 #f7768e\ncolor4 #7aa2f7\nfont_size 12\n",
        )
        .unwrap();
        assert_eq!(theme.foreground, Rgb::new(0xc0, 0xca, 0xf5));
        assert_eq!(theme.selection_background, Rgb::new(0x28, 0x34, 0x57));
        assert_eq!(theme.palette[4], Rgb::new(0x7a, 0xa2, 0xf7));
    }

    #[test]
    fn kitty_follows_include() {
        let (_root, env) = temp_env("kitty");
        let dir = env.config_home.join("kitty");
        write(
            &dir.join("kitty.conf"),
            "font_size 11\ninclude current-theme.conf\ncolor1 #ff0000\n",
        );
        write(
            &dir.join("current-theme.conf"),
            "background #282828\nforeground #ebdbb2\ncolor1 #cc241d\n",
        );
        let found = detect(&env, None, None, &no_ghostty).unwrap();
        assert_eq!(found.source, "kitty");
        assert_eq!(found.theme.background, Rgb::new(0x28, 0x28, 0x28));
        assert_eq!(
            found.theme.palette[1], RED,
            "later lines override the include"
        );
    }

    #[test]
    fn alacritty_toml_sections_and_imports() {
        let text = "[colors.primary]\nbackground = '#1e1e2e'\nforeground = \"0xcdd6f4\"\n\
                    [colors.normal]\nred = '#f38ba8'\nblue = '#89b4fa'\n[colors.bright]\nblue = '#74c7ec'\n\
                    [colors.selection]\nbackground = '#585b70'\ntext = '#cdd6f4'\n";
        let theme = parse_alacritty_toml(text).unwrap();
        assert_eq!(theme.background, Rgb::new(0x1e, 0x1e, 0x2e));
        assert_eq!(theme.foreground, Rgb::new(0xcd, 0xd6, 0xf4));
        assert_eq!(theme.palette[1], Rgb::new(0xf3, 0x8b, 0xa8));
        assert_eq!(theme.palette[12], Rgb::new(0x74, 0xc7, 0xec));
        assert_eq!(theme.selection_background, Rgb::new(0x58, 0x5b, 0x70));

        assert_eq!(
            alacritty_imports("[general]\nimport = [\n  \"~/.config/a.toml\",\n  'b.toml'\n]\n"),
            vec!["~/.config/a.toml".to_owned(), "b.toml".to_owned()]
        );
        assert_eq!(
            alacritty_imports("import = [\"x.toml\"]"),
            vec!["x.toml".to_owned()]
        );

        let (_root, env) = temp_env("alacritty");
        let dir = env.config_home.join("alacritty");
        write(
            &dir.join("alacritty.toml"),
            "[general]\nimport = [\"theme.toml\"]\n",
        );
        write(&dir.join("theme.toml"), text);
        let found = detect(&env, None, Some(RED), &no_ghostty).unwrap();
        assert_eq!(found.source, "Alacritty");
        assert_eq!(
            found.accent,
            Some(RED),
            "Hyprland's border is the accent when given"
        );
    }

    #[test]
    fn foot_ini() {
        let theme = parse_foot_ini(
            "[main]\nfont=monospace:size=11\nbackground=000000\n[colors]\nbackground=242424\n\
             foreground=ffffff # white\nregular1=f62b5a\nbright4=4fc5ff\ncursor=111111 cccccc\n",
        )
        .unwrap();
        assert_eq!(theme.background, Rgb::new(0x24, 0x24, 0x24));
        assert_eq!(theme.palette[1], Rgb::new(0xf6, 0x2b, 0x5a));
        assert_eq!(theme.palette[12], Rgb::new(0x4f, 0xc5, 0xff));
        assert_eq!(theme.cursor_color, Rgb::new(0xcc, 0xcc, 0xcc));
        assert!(parse_foot_ini("[main]\nbackground=000000\nforeground=ffffff\n").is_none());
    }

    #[test]
    fn gtk_css_define_color() {
        let vars = parse_gtk_css_colors(
            "@define-color selected-text #7dcfff;\n@define-color text #cfc9c2;\n\
             @define-color border @selected-text;\n@define-color base   #1a1b26 ;\n* { color: @text; }\n",
        );
        assert_eq!(
            resolve_var(&vars, "selected-text"),
            Some(Rgb::new(0x7d, 0xcf, 0xff))
        );
        assert_eq!(
            resolve_var(&vars, "border"),
            Some(Rgb::new(0x7d, 0xcf, 0xff))
        );
        assert_eq!(resolve_var(&vars, "base"), Some(Rgb::new(0x1a, 0x1b, 0x26)));
        assert_eq!(resolve_var(&vars, "missing"), None);
        let looped = parse_gtk_css_colors("@define-color a @b;\n@define-color b @a;\n");
        assert_eq!(resolve_var(&looped, "a"), None);
    }

    #[test]
    fn hypr_conf_and_ipc_reply() {
        assert_eq!(
            parse_hypr_active_border(
                "$activeBorderColor = rgb(33ccff) rgb(00ff99) 45deg\n\ngeneral {\n    col.active_border = $activeBorderColor\n}\n"
            ),
            Some(Rgb::new(0x33, 0xcc, 0xff))
        );
        assert_eq!(
            parse_hypr_active_border("general {\n col.active_border = rgba(ee33ccff) 45deg\n}"),
            Some(Rgb::new(0xee, 0x33, 0xcc))
        );
        assert_eq!(
            parse_hypr_option_reply(
                r#"{"option": "general:col.active_border", "gradient": "ee33ccff 66ee66ff 45deg", "set": true }"#
            ),
            Some(Rgb::new(0x33, 0xcc, 0xff))
        );
        assert_eq!(
            parse_hypr_option_reply(
                r#"{"option": "general:col.active_border", "gradient": "ffffffff 0deg", "set": false }"#
            ),
            None,
            "Hyprland's stock border is not an accent"
        );
        assert_eq!(parse_hypr_option_reply("unknown request"), None);
    }

    #[cfg(unix)]
    #[test]
    fn omarchy_wins_and_reads_accent_from_walker() {
        let (_root, env) = temp_env("omarchy");
        let themes = env.config_home.join("omarchy/themes/tokyo-night");
        write(
            &themes.join("ghostty.conf"),
            "background = #1a1b26\nforeground = #a9b1d6\npalette = 4=#7aa2f7\n",
        );
        write(
            &themes.join("walker.css"),
            "@define-color selected-text #7dcfff;\n",
        );
        std::fs::create_dir_all(env.config_home.join("omarchy/current")).unwrap();
        std::os::unix::fs::symlink(&themes, env.omarchy_theme_dir()).unwrap();
        // A terminal config also exists; Omarchy still wins.
        write(
            &env.config_home.join("kitty/kitty.conf"),
            "background #000000\nforeground #ffffff\n",
        );
        write(&env.cache_home.join("wal/colors.json"), "{}");

        let found = detect(&env, None, None, &no_ghostty).unwrap();
        assert_eq!(found.source, "Omarchy · tokyo-night");
        assert_eq!(found.theme.background, Rgb::new(0x1a, 0x1b, 0x26));
        assert_eq!(found.accent, Some(Rgb::new(0x7d, 0xcf, 0xff)));

        // Switching Omarchy themes re-points the symlink, which the fingerprint sees even
        // when the new files carry the same mtimes.
        let before = fingerprint(&env, None);
        let other = env.config_home.join("omarchy/themes/gruvbox");
        write(
            &other.join("ghostty.conf"),
            "background = #282828\nforeground = #ebdbb2\n",
        );
        std::fs::remove_file(env.omarchy_theme_dir()).unwrap();
        std::os::unix::fs::symlink(&other, env.omarchy_theme_dir()).unwrap();
        assert_ne!(before, fingerprint(&env, None));
        assert_ne!(fingerprint(&env, None), fingerprint(&env, Some(RED)));
        let found = detect(&env, None, Some(RED), &no_ghostty).unwrap();
        assert_eq!(found.source, "Omarchy · gruvbox");
        assert_eq!(found.accent, Some(RED));
    }

    #[test]
    fn pywal_beats_terminal_and_ghostty_theme_lookup() {
        let (_root, env) = temp_env("pywal");
        write(
            &env.config_home.join("ghostty/config"),
            "font-size = 12\ntheme = light:Day,dark:Night\n",
        );
        let lookup_theme = |name: &str| {
            (name == "Night").then(|| "background = #101010\nforeground = #eeeeee\n".to_owned())
        };
        let found = detect(&env, None, None, &lookup_theme).unwrap();
        assert_eq!(found.source, "Ghostty");
        assert_eq!(found.theme.background, Rgb::new(0x10, 0x10, 0x10));

        write(
            &env.cache_home.join("wal/colors.json"),
            r##"{"special":{"background":"#222222","foreground":"#dddddd"},"colors":{}}"##,
        );
        let found = detect(&env, None, None, &lookup_theme).unwrap();
        assert_eq!(found.source, "pywal");
        assert_eq!(found.theme.background, Rgb::new(0x22, 0x22, 0x22));
    }

    #[test]
    fn nothing_found() {
        let (_root, env) = temp_env("empty");
        assert!(detect(&env, None, Some(RED), &no_ghostty).is_none());
    }
}
