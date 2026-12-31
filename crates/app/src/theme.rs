use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use launch_core::theme_file::{
    DerivedNotchPalette, DerivedPalette, GhosttyTheme, GhosttyThemeSpec, Rgb,
    parse_ghostty_config_theme,
};
use launch_core::{
    IconTheme, MIN_PANEL_OPACITY, NotchColorVariant, ThemeRef, ThemeSource, UserPrefs,
};

use crate::desktop_theme::{self, DesktopEnv, DesktopTheme, Fingerprint};
use rune::color::srgb_decode;
use rune::{Color, Family};

#[allow(dead_code)]
pub const MONO_FAMILY: Family = Family::Named("JetBrains Mono, Menlo");

const TOKYO_NIGHT_CONF: &str = include_str!("../themes/TokyoNight.conf");
const ADVENTURE_CONF: &str = include_str!("../themes/Adventure.conf");
const GRAPHITE_CONF: &str = include_str!("../themes/Graphite.conf");
const LIGHT_CONF: &str = include_str!("../themes/Light.conf");
const NIGHT_CITY_CONF: &str = include_str!("../themes/NightCity.conf");
const ROSE_PINE_CONF: &str = include_str!("../themes/RosePine.conf");
const CATPPUCCIN_MOCHA_CONF: &str = include_str!("../themes/CatppuccinMocha.conf");
const HYPR_AURORA_CONF: &str = include_str!("../themes/HyprAurora.conf");
const ORCHIS_DARK_CONF: &str = include_str!("../themes/OrchisDark.conf");

pub(crate) const MAX_THEME_FILE_BYTES: u64 = 512 * 1024;

#[cfg(not(target_os = "linux"))]
const GHOSTTY_APP_THEMES_DIR: &str = "/Applications/Ghostty.app/Contents/Resources/ghostty/themes";
/// Where distro packages put Ghostty's bundled themes (Arch: `ghostty`).
#[cfg(target_os = "linux")]
const GHOSTTY_APP_THEMES_DIR: &str = "/usr/share/ghostty/themes";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color,
    /// The launcher panel's own background and its bottom bar: `bg` and `surface` at the
    /// chosen opacity. Everything drawn over the panel's content stays opaque.
    pub panel: Color,
    pub panel_bar: Color,
    pub text: Color,
    pub surface: Color,
    pub hover: Color,
    pub separator: Color,
    pub border: Color,
    pub badge_bg: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub danger: Color,
    pub success: Color,
    pub warning: Color,
    pub tiles: [Color; 6],
    pub tile_fg: [Color; 6],
    pub raw_tiles: [Color; 6],
    pub icon_theme: IconTheme,
    pub derived: DerivedPalette,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotchColors {
    pub shell: Color,
    pub shell_border: Option<Color>,
    pub card: Color,
    pub card_hover: Color,
    pub subtle_row: Color,
    pub subtle_row_hover: Color,
    pub row_hover: Color,
    pub chip_bg: Color,
    pub chip_active_bg: Color,
    pub chip_active_fg: Color,
    pub control_bg: Color,
    pub track_inactive_bg: Color,
    pub toggle_off_bg: Color,
    pub toggle_on_bg: Color,
    pub toggle_on_knob: Color,
    pub toggle_off_knob: Color,
    pub keycap_bg: Color,
    pub art_bg: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub icon: Color,
    pub focus_ring: Color,
    pub slider_fill: Color,
    pub progress_fill: Color,
    pub caffeinate: Color,
    pub danger: Color,
    pub success: Color,
    pub grabber: Color,
    pub grabber_hover: Color,
    pub tiles: [Color; 6],
    pub tile_fg: [Color; 6],
}

impl NotchColors {
    pub fn from_derived(d: DerivedNotchPalette) -> Self {
        Self {
            shell: rgb_to_color(d.shell),
            shell_border: d.shell_border.map(rgb_to_color),
            card: rgb_to_color(d.card),
            card_hover: rgb_to_color(d.card_hover),
            subtle_row: rgb_to_color(d.subtle_row),
            subtle_row_hover: rgb_to_color(d.subtle_row_hover),
            row_hover: rgb_to_color(d.row_hover),
            chip_bg: rgb_to_color(d.chip_bg),
            chip_active_bg: rgb_to_color(d.chip_active_bg),
            chip_active_fg: rgb_to_color(d.chip_active_fg),
            control_bg: rgb_to_color(d.control_bg),
            track_inactive_bg: rgb_to_color(d.track_inactive_bg),
            toggle_off_bg: rgb_to_color(d.toggle_off_bg),
            toggle_on_bg: rgb_to_color(d.toggle_on_bg),
            toggle_on_knob: rgb_to_color(d.toggle_on_knob),
            toggle_off_knob: rgb_to_color(d.toggle_off_knob),
            keycap_bg: rgb_to_color(d.keycap_bg),
            art_bg: rgb_to_color(d.art_bg),
            text: rgb_to_color(d.text),
            text_secondary: rgb_to_color(d.text_secondary),
            text_muted: rgb_to_color(d.text_muted),
            text_faint: rgb_to_color(d.text_faint),
            icon: rgb_to_color(d.icon),
            focus_ring: rgb_to_color(d.focus_ring),
            slider_fill: rgb_to_color(d.slider_fill),
            progress_fill: rgb_to_color(d.progress_fill),
            caffeinate: rgb_to_color(d.caffeinate),
            danger: rgb_to_color(d.danger),
            success: rgb_to_color(d.success),
            grabber: rgb_to_color(d.grabber),
            grabber_hover: rgb_to_color(d.grabber_hover),
            tiles: d.tiles.map(rgb_to_color),
            tile_fg: d.tile_fg.map(rgb_to_color),
        }
    }

    pub fn tile_pair(&self, idx: usize) -> (Color, Color) {
        let i = idx % self.tiles.len();
        (self.tiles[i], self.tile_fg[i])
    }
}

pub fn rgb_to_color(rgb: Rgb) -> Color {
    Color {
        r: srgb_decode(f32::from(rgb.r) / 255.0),
        g: srgb_decode(f32::from(rgb.g) / 255.0),
        b: srgb_decode(f32::from(rgb.b) / 255.0),
        a: 1.0,
    }
}

impl Palette {
    pub fn from_derived(d: DerivedPalette) -> Self {
        Self {
            dark: d.dark,
            bg: rgb_to_color(d.bg),
            panel: rgb_to_color(d.bg),
            panel_bar: rgb_to_color(d.surface),
            text: rgb_to_color(d.text),
            surface: rgb_to_color(d.surface),
            hover: rgb_to_color(d.hover),
            separator: rgb_to_color(d.separator),
            border: rgb_to_color(d.border),
            badge_bg: rgb_to_color(d.badge_bg),
            text_muted: rgb_to_color(d.text_muted),
            text_faint: rgb_to_color(d.text_faint),
            accent: rgb_to_color(d.accent),
            accent_text: rgb_to_color(d.accent_text),
            danger: rgb_to_color(d.danger),
            success: rgb_to_color(d.success),
            warning: rgb_to_color(d.warning),
            tiles: d.tiles.map(rgb_to_color),
            tile_fg: d.tile_fg.map(rgb_to_color),
            raw_tiles: d.raw_tiles.map(rgb_to_color),
            icon_theme: d.icon_theme,
            derived: d,
        }
    }

    /// With the launcher panel at `percent` opacity.
    fn with_panel_opacity(mut self, percent: u8) -> Self {
        let alpha = f32::from(percent.clamp(MIN_PANEL_OPACITY, 100)) / 100.0;
        self.panel.a = alpha;
        self.panel_bar.a = alpha;
        self
    }

    #[allow(dead_code)]
    pub fn tile(&self, idx: usize) -> Color {
        self.tiles[idx % self.tiles.len()]
    }

    /// Background and foreground colour pair for a list/sidebar/command icon tile.
    pub fn tile_pair(&self, idx: usize) -> (Color, Color) {
        let i = idx % self.tiles.len();
        (self.tiles[i], self.tile_fg[i])
    }

    /// Hover overlay colour for selectable launcher rows, keeping unselected hover lighter than selection.
    pub fn row_hover(&self, selected: bool) -> Color {
        if selected {
            self.hover
        } else {
            self.hover.alpha(0.55)
        }
    }

    /// Background and foreground colour pair tuned for the pure-black Notch panel.
    pub fn notch_tile_pair(&self, idx: usize) -> (Color, Color) {
        let i = idx % self.raw_tiles.len();
        match self.icon_theme {
            IconTheme::Colourful => (
                self.raw_tiles[i],
                Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                },
            ),
            IconTheme::Tinted => {
                let raw = self.raw_tiles[i];
                (Color { a: 0.22, ..raw }, raw)
            }
            IconTheme::Accent => (
                Color {
                    a: 0.22,
                    ..self.accent
                },
                self.accent,
            ),
            IconTheme::Mono => (
                Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.14,
                },
                Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.90,
                },
            ),
        }
    }

    /// Resolved colour tokens for the virtual notch according to `variant`.
    pub fn notch_colors(&self, variant: NotchColorVariant) -> NotchColors {
        match variant {
            NotchColorVariant::Black => {
                let black = Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 1.0,
                };
                let white = |a: f32| Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a,
                };
                let mut tiles = [black; 6];
                let mut tile_fg = [black; 6];
                for i in 0..6 {
                    let (bg, fg) = self.notch_tile_pair(i);
                    tiles[i] = bg;
                    tile_fg[i] = fg;
                }
                NotchColors {
                    shell: black,
                    shell_border: None,
                    card: white(0.07),
                    card_hover: white(0.12),
                    subtle_row: white(0.05),
                    subtle_row_hover: white(0.10),
                    row_hover: white(0.08),
                    chip_bg: white(0.08),
                    chip_active_bg: self.warning,
                    chip_active_fg: black,
                    control_bg: white(0.14),
                    track_inactive_bg: white(0.07),
                    toggle_off_bg: white(0.18),
                    toggle_on_bg: self.warning,
                    toggle_on_knob: white(0.95),
                    toggle_off_knob: white(0.95),
                    keycap_bg: white(0.12),
                    art_bg: white(0.10),
                    text: white(0.94),
                    text_secondary: white(0.75),
                    text_muted: white(0.55),
                    text_faint: white(0.45),
                    icon: white(0.85),
                    focus_ring: self.accent,
                    slider_fill: white(0.90),
                    progress_fill: white(0.75),
                    caffeinate: self.warning,
                    danger: self.danger,
                    success: self.success,
                    grabber: white(0.30),
                    grabber_hover: white(0.65),
                    tiles,
                    tile_fg,
                }
            }
            NotchColorVariant::Theme | NotchColorVariant::Tinted | NotchColorVariant::Accent => {
                NotchColors::from_derived(self.derived.derive_notch(variant))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: String,
    pub label: String,
    pub bundled: bool,
    pub path: Option<PathBuf>,
}

struct DesktopSources {
    fingerprint: Fingerprint,
    sources: Vec<desktop_theme::Source>,
}

thread_local! {
    /// Desktop sources found last time, with what that depended on: the theme list is built on
    /// every Settings render while Themes shows and on each launcher catalog rebuild.
    static DESKTOP_SOURCES: std::cell::RefCell<Option<DesktopSources>> =
        const { std::cell::RefCell::new(None) };
}

/// The desktop sources that have colours now, re-detected only when their files change.
fn available_desktop_sources(paths: &ThemePaths, env: &DesktopEnv) -> Vec<desktop_theme::Source> {
    DESKTOP_SOURCES.with_borrow_mut(|cache| {
        if let Some(cached) = cache.as_ref()
            && cached.fingerprint.is_current(env, None)
        {
            return cached.sources.clone();
        }
        let (found, read) =
            desktop_theme::record_reads(|| desktop_theme::available(env, &ghostty_lookup(paths)));
        let sources: Vec<_> = found.into_iter().map(|(source, _)| source).collect();
        *cache = Some(DesktopSources {
            fingerprint: Fingerprint::new(env, &read, None),
            sources: sources.clone(),
        });
        sources
    })
}

/// Lists the bundled themes first, followed by alphabetically sorted custom theme files
/// from `<data_dir>/themes` (stripping `.conf` if present and deduplicating case-insensitively).
pub fn list_available_themes(data_dir: &Path) -> Vec<ThemeEntry> {
    let mut entries = Vec::with_capacity(ThemeRef::BUNDLED.len() + 1);
    let mut seen = HashSet::new();

    if cfg!(target_os = "linux") {
        seen.insert(ThemeRef::DESKTOP.to_ascii_lowercase());
        entries.push(ThemeEntry {
            id: ThemeRef::DESKTOP.to_owned(),
            label: ThemeRef::DESKTOP.to_owned(),
            bundled: true,
            path: None,
        });
        // One entry per desktop source that has colours now ("Desktop · GTK", …), so the user
        // can follow a particular one instead of the first found.
        let paths = ThemePaths::for_app(data_dir);
        if let Some(env) = &paths.desktop {
            for source in available_desktop_sources(&paths, env) {
                let id = format!("{}:{}", ThemeRef::DESKTOP, source.key());
                seen.insert(id.to_ascii_lowercase());
                entries.push(ThemeEntry {
                    id,
                    label: format!("Desktop · {}", source.label()),
                    bundled: true,
                    path: None,
                });
            }
        }
    }

    for id in ThemeRef::BUNDLED {
        seen.insert(id.to_ascii_lowercase());
        entries.push(ThemeEntry {
            id: id.to_owned(),
            label: ThemeRef::new(id).display_name().to_owned(),
            bundled: true,
            path: None,
        });
    }

    let themes_dir = data_dir.join("themes");
    if let Ok(read_dir) = std::fs::read_dir(&themes_dir) {
        let mut custom = Vec::new();
        for dir_entry in read_dir.flatten() {
            let path = dir_entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if file_name.starts_with('.') {
                continue;
            }
            let stem = strip_conf_ext(file_name).trim();
            if stem.is_empty() {
                continue;
            }
            let lower = stem.to_ascii_lowercase();
            if seen.insert(lower) {
                custom.push(ThemeEntry {
                    id: stem.to_owned(),
                    label: stem.to_owned(),
                    bundled: false,
                    path: Some(path),
                });
            }
        }
        custom.sort_by(|a, b| {
            a.id.to_ascii_lowercase()
                .cmp(&b.id.to_ascii_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
        entries.extend(custom);
    }

    entries
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemePaths {
    pub ghostty_config: Option<PathBuf>,
    pub search_dirs: Vec<PathBuf>,
    /// Where the "Desktop" theme looks (Linux, real runs only).
    pub desktop: Option<DesktopEnv>,
}

impl ThemePaths {
    pub fn for_app(data_dir: &Path) -> Self {
        let launch_themes = data_dir.join("themes");
        if cfg!(test) || rune::is_headless() {
            return Self {
                ghostty_config: None,
                search_dirs: vec![launch_themes],
                desktop: None,
            };
        }

        let ghostty_dir = ghostty_config_dir();
        let ghostty_config = ghostty_dir.as_ref().map(|d| d.join("config"));
        let mut search_dirs = vec![launch_themes];
        if let Some(dir) = ghostty_dir {
            search_dirs.push(dir.join("themes"));
        }
        search_dirs.push(PathBuf::from(GHOSTTY_APP_THEMES_DIR));

        Self {
            ghostty_config,
            search_dirs,
            desktop: if cfg!(target_os = "linux") {
                DesktopEnv::from_process()
            } else {
                None
            },
        }
    }

    #[allow(dead_code)]
    pub fn custom(ghostty_config: Option<PathBuf>, search_dirs: Vec<PathBuf>) -> Self {
        Self {
            ghostty_config,
            search_dirs,
            desktop: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThemeCacheKey {
    theme: ThemeRef,
    theme_source: ThemeSource,
    match_system_appearance: bool,
    match_desktop_theme: bool,
    theme_dark: ThemeRef,
    theme_light: ThemeRef,
    accent_slot: u8,
    icon_theme: IconTheme,
    hyprland_accent: bool,
    panel_opacity: Option<u8>,
    data_dir: PathBuf,
}

impl ThemeCacheKey {
    fn from_prefs(prefs: &UserPrefs, data_dir: &Path) -> Self {
        Self {
            theme: prefs.theme.clone(),
            theme_source: prefs.theme_source,
            match_system_appearance: prefs.match_system_appearance,
            match_desktop_theme: prefs.match_desktop_theme,
            theme_dark: prefs.theme_dark.clone(),
            theme_light: prefs.theme_light.clone(),
            accent_slot: prefs.accent_slot.clamp(1, 6),
            icon_theme: prefs.icon_theme,
            hyprland_accent: prefs.hyprland_accent,
            panel_opacity: prefs.panel_opacity,
            data_dir: data_dir.to_path_buf(),
        }
    }
}

#[derive(Default)]
pub struct ThemeCache {
    custom_paths: Option<ThemePaths>,
    cached_key: Option<(ThemeCacheKey, bool)>,
    cached_palette: Option<Palette>,
    cached_name: String,
    requested_name: String,
    source_path: Option<PathBuf>,
    source_mtime: Option<SystemTime>,
    config_mtime: Option<SystemTime>,
    preview_cache: HashMap<(String, PathBuf, u8), Palette>,
    /// Hyprland's active border, asked at most once per show (and per `preview_cache` lifetime).
    live_border: Option<Option<launch_core::theme_file::Rgb>>,
    /// What the "Desktop" theme was resolved from, and where it came from (for Settings).
    desktop_fingerprint: Option<Fingerprint>,
    desktop_source: Option<String>,
}

impl ThemeCache {
    #[allow(dead_code)]
    pub fn with_paths(paths: ThemePaths) -> Self {
        Self {
            custom_paths: Some(paths),
            ..Self::default()
        }
    }

    fn paths_for(&self, data_dir: &Path) -> ThemePaths {
        self.custom_paths
            .clone()
            .unwrap_or_else(|| ThemePaths::for_app(data_dir))
    }

    pub fn invalidate(&mut self) {
        self.cached_key = None;
        self.cached_palette = None;
        self.preview_cache.clear();
        self.live_border = None;
    }

    /// Re-`stat`s the active theme file (and Ghostty config when `ThemeSource::Ghostty`)
    /// when the panel is shown, refreshing the cache only if the path or mtime changed.
    pub fn recheck_on_show(&mut self, prefs: &UserPrefs, data_dir: &Path, system_dark: bool) {
        self.recheck_on_show_with(prefs, data_dir, system_dark, None);
    }

    /// [`Self::recheck_on_show`] with Hyprland's border already read (`Some`), so it isn't asked
    /// for again.
    pub fn recheck_on_show_with(
        &mut self,
        prefs: &UserPrefs,
        data_dir: &Path,
        system_dark: bool,
        border: Option<Option<launch_core::theme_file::Rgb>>,
    ) {
        self.preview_cache.clear();
        self.live_border = border;
        let key = ThemeCacheKey::from_prefs(prefs, data_dir);
        if self.cached_key.as_ref() != Some(&(key, system_dark)) || self.cached_palette.is_none() {
            self.resolve_and_cache(prefs, data_dir, system_dark);
            return;
        }

        let paths = self.paths_for(data_dir);
        if prefs.theme_source == ThemeSource::Ghostty {
            let current_cfg_mtime = paths.ghostty_config.as_deref().and_then(file_mtime);
            if current_cfg_mtime != self.config_mtime {
                self.resolve_and_cache(prefs, data_dir, system_dark);
                return;
            }
        }

        if ThemeRef::new(self.requested_name.as_str()).is_desktop() {
            if let Some(env) = &paths.desktop {
                let border = self.border(prefs);
                let current = self
                    .desktop_fingerprint
                    .as_ref()
                    .is_some_and(|print| print.is_current(env, border));
                if !current {
                    self.resolve_and_cache(prefs, data_dir, system_dark);
                }
            }
            return;
        }

        let current_path = if self.requested_name.is_empty() {
            None
        } else {
            locate_theme_file(&paths, &self.requested_name)
        };
        if current_path != self.source_path {
            self.resolve_and_cache(prefs, data_dir, system_dark);
            return;
        }
        if let Some(path) = &self.source_path {
            let current_mtime = file_mtime(path);
            if current_mtime != self.source_mtime {
                self.resolve_and_cache(prefs, data_dir, system_dark);
            }
        }
    }

    /// Returns the active `Palette`, reusing the cache with zero filesystem calls on steady frames.
    pub fn palette(&mut self, prefs: &UserPrefs, data_dir: &Path, system_dark: bool) -> Palette {
        let key = ThemeCacheKey::from_prefs(prefs, data_dir);
        if self.cached_key.as_ref() == Some(&(key, system_dark))
            && let Some(palette) = self.cached_palette
        {
            return palette;
        }
        self.resolve_and_cache(prefs, data_dir, system_dark);
        self.cached_palette
            .expect("resolve_and_cache always populates cached_palette")
    }

    pub fn resolved_name(
        &mut self,
        prefs: &UserPrefs,
        data_dir: &Path,
        system_dark: bool,
    ) -> String {
        let _ = self.palette(prefs, data_dir, system_dark);
        self.cached_name.clone()
    }

    pub fn preview_palette(
        &mut self,
        theme_name: &str,
        data_dir: &Path,
        accent_slot: u8,
    ) -> Palette {
        let slot = accent_slot.clamp(1, 6);
        let cache_key = (theme_name.to_owned(), data_dir.to_path_buf(), slot);
        if let Some(&cached) = self.preview_cache.get(&cache_key) {
            return cached;
        }
        let paths = self.paths_for(data_dir);
        let palette = if ThemeRef::new(theme_name).is_desktop() {
            let border = self.live_border();
            let found = load_desktop(&paths, &ThemeRef::new(theme_name), border);
            Palette::from_derived(derive_desktop(found.as_ref(), slot, IconTheme::Colourful))
        } else {
            let (theme, _, _, _) = load_theme_by_name(&paths, theme_name);
            Palette::from_derived(theme.derive(slot))
        };
        self.preview_cache.insert(cache_key, palette);
        palette
    }

    fn live_border(&mut self) -> Option<launch_core::theme_file::Rgb> {
        // Tests bring their own desktop; the Hyprland they run under must not colour it.
        if cfg!(test) {
            return None;
        }
        *self
            .live_border
            .get_or_insert_with(desktop_theme::hyprland_border)
    }

    /// Hyprland's active border when the user wants it as the accent.
    fn border(&mut self, prefs: &UserPrefs) -> Option<launch_core::theme_file::Rgb> {
        if prefs.hyprland_accent {
            self.live_border()
        } else {
            None
        }
    }

    fn resolve_and_cache(&mut self, prefs: &UserPrefs, data_dir: &Path, system_dark: bool) {
        let paths = self.paths_for(data_dir);
        let (requested_name, config_mtime) = resolve_requested_theme(prefs, &paths, system_dark);
        let requested = ThemeRef::new(requested_name.as_str());
        let (derived, opacity, resolved_name, source_path, source_mtime) = if requested.is_desktop()
        {
            let border = self.border(prefs);
            let (found, read) =
                desktop_theme::record_reads(|| load_desktop(&paths, &requested, border));
            let fingerprint = paths
                .desktop
                .as_ref()
                .map(|env| Fingerprint::new(env, &read, border));
            let derived = derive_desktop(found.as_ref(), prefs.accent_slot, prefs.icon_theme);
            self.desktop_fingerprint = fingerprint;
            let opacity = found.as_ref().and_then(|f| f.theme.opacity);
            self.desktop_source = found.map(|f| f.source);
            (derived, opacity, requested_name.clone(), None, None)
        } else {
            self.desktop_fingerprint = None;
            self.desktop_source = None;
            let (theme, resolved_name, source_path, source_mtime) =
                load_theme_by_name(&paths, &requested_name);
            let derived = theme.derive_with_icons(prefs.accent_slot, prefs.icon_theme);
            (
                derived,
                theme.opacity,
                resolved_name,
                source_path,
                source_mtime,
            )
        };

        let palette = Palette::from_derived(derived)
            .with_panel_opacity(prefs.panel_opacity.or(opacity).unwrap_or(100));

        self.cached_key = Some((ThemeCacheKey::from_prefs(prefs, data_dir), system_dark));
        self.cached_palette = Some(palette);
        self.cached_name = resolved_name;
        self.requested_name = requested_name;
        self.source_path = source_path;
        self.source_mtime = source_mtime;
        self.config_mtime = config_mtime;
    }
}

/// The parts of the desktop's GTK look besides colours.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GtkLook {
    /// The interface font, when the theme follows the desktop and the user wants its font too.
    pub font: Option<String>,
    pub icon_theme: Option<String>,
}

impl ThemeCache {
    /// GTK's font and icon theme as they are now, for the theme resolved last.
    pub fn gtk_look(&self, prefs: &UserPrefs, data_dir: &Path) -> GtkLook {
        let Some(env) = self.paths_for(data_dir).desktop else {
            return GtkLook::default();
        };
        let follows = ThemeRef::new(self.requested_name.as_str()).is_desktop();
        GtkLook {
            font: (follows && prefs.desktop_font)
                .then(|| desktop_theme::gtk_font(&env))
                .flatten(),
            icon_theme: desktop_theme::gtk_icon_theme(&env),
        }
    }

    /// Where the "Desktop" theme's colours came from ("Omarchy · tokyo-night", "pywal", …),
    /// once it has been resolved; `None` when it fell back to a bundled theme.
    pub fn desktop_source(&self) -> Option<&str> {
        self.desktop_source.as_deref()
    }
}

/// Reads a Ghostty theme file by name from Launch's theme search dirs.
fn ghostty_lookup(paths: &ThemePaths) -> impl Fn(&str) -> Option<String> + '_ {
    move |name: &str| desktop_theme::read_small(&locate_theme_file(paths, name)?)
}

/// Resolves a desktop theme ("Desktop" or "Desktop:<source>") and the fingerprint of
/// everything it read. An unknown or vanished source falls back to the first one found.
/// The desktop palette `theme` names, falling back to the first source found when the chosen
/// one has no colours.
fn load_desktop(
    paths: &ThemePaths,
    theme: &ThemeRef,
    border: Option<launch_core::theme_file::Rgb>,
) -> Option<DesktopTheme> {
    let env = paths.desktop.as_ref()?;
    let lookup = ghostty_lookup(paths);
    let choice = theme
        .desktop_source()
        .and_then(desktop_theme::Source::from_key);
    desktop_theme::detect(env, choice, border, &lookup)
        .or_else(|| choice.and_then(|_| desktop_theme::detect(env, None, border, &lookup)))
}

/// The desktop palette, with its own accent when it has one; Tokyo Night when nothing was found.
fn derive_desktop(
    found: Option<&DesktopTheme>,
    accent_slot: u8,
    icon_theme: IconTheme,
) -> DerivedPalette {
    match found {
        Some(DesktopTheme {
            theme,
            accent: Some(accent),
            ..
        }) => theme.derive_with_accent(*accent, icon_theme),
        Some(found) => found.theme.derive_with_icons(accent_slot, icon_theme),
        None => GhosttyTheme::parse(TOKYO_NIGHT_CONF).derive_with_icons(accent_slot, icon_theme),
    }
}

pub fn ghostty_detected_theme(system_dark: bool) -> Option<String> {
    if cfg!(test) || rune::is_headless() {
        return None;
    }
    let config_path = ghostty_config_dir()?.join("config");
    let raw = std::fs::read_to_string(config_path).ok()?;
    match parse_ghostty_config_theme(&raw)? {
        GhosttyThemeSpec::Single(name) => Some(name),
        GhosttyThemeSpec::LightDark { light, dark } => Some(if system_dark { dark } else { light }),
    }
}

#[allow(dead_code)]
pub fn bundled_palette(name: &str, accent_slot: u8) -> Palette {
    bundled_palette_with_icons(name, accent_slot, IconTheme::Colourful)
}

#[allow(dead_code)]
pub fn bundled_palette_with_icons(name: &str, accent_slot: u8, icon_theme: IconTheme) -> Palette {
    let (_, conf) = match_bundled(name).unwrap_or((ThemeRef::TOKYO_NIGHT, TOKYO_NIGHT_CONF));
    Palette::from_derived(GhosttyTheme::parse(conf).derive_with_icons(accent_slot, icon_theme))
}

fn ghostty_config_dir() -> Option<PathBuf> {
    Some(launch_core::xdg::config_home()?.join("ghostty"))
}

fn resolve_requested_theme(
    prefs: &UserPrefs,
    paths: &ThemePaths,
    system_dark: bool,
) -> (String, Option<SystemTime>) {
    if prefs.theme_source == ThemeSource::Ghostty
        && let Some(cfg_path) = paths.ghostty_config.as_deref()
    {
        let cfg_mtime = file_mtime(cfg_path);
        if let Ok(raw) = std::fs::read_to_string(cfg_path)
            && let Some(spec) = parse_ghostty_config_theme(&raw)
        {
            let name = match spec {
                GhosttyThemeSpec::Single(s) => s,
                GhosttyThemeSpec::LightDark { light, dark } => {
                    if system_dark {
                        dark
                    } else {
                        light
                    }
                }
            };
            return (name, cfg_mtime);
        }
        return (launch_theme_name(prefs, system_dark), cfg_mtime);
    }

    (launch_theme_name(prefs, system_dark), None)
}

fn launch_theme_name(prefs: &UserPrefs, system_dark: bool) -> String {
    if prefs.match_system_appearance {
        if prefs.match_desktop_theme {
            // A source picked in the theme grid ("Desktop · GTK") stays the one followed.
            return if prefs.theme.is_desktop() {
                prefs.theme.as_str().to_owned()
            } else {
                ThemeRef::DESKTOP.to_owned()
            };
        }
        if system_dark {
            prefs.theme_dark.as_str().to_owned()
        } else {
            prefs.theme_light.as_str().to_owned()
        }
    } else {
        prefs.theme.as_str().to_owned()
    }
}

fn load_theme_by_name(
    paths: &ThemePaths,
    name: &str,
) -> (GhosttyTheme, String, Option<PathBuf>, Option<SystemTime>) {
    if let Some(path) = locate_theme_file(paths, name)
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let mtime = file_mtime(&path);
        let resolved_name = strip_conf_ext(name.trim()).to_owned();
        return (GhosttyTheme::parse(&text), resolved_name, Some(path), mtime);
    }

    let (canonical, conf) =
        match_bundled(name).unwrap_or((ThemeRef::TOKYO_NIGHT, TOKYO_NIGHT_CONF));
    (GhosttyTheme::parse(conf), canonical.to_owned(), None, None)
}

fn locate_theme_file(paths: &ThemePaths, name: &str) -> Option<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_conf_ext = trimmed
        .get(trimmed.len().saturating_sub(5)..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(".conf"));

    for dir in &paths.search_dirs {
        let exact = dir.join(trimmed);
        if exact.is_file() {
            return Some(exact);
        }
        if !has_conf_ext {
            let with_conf = dir.join(format!("{trimmed}.conf"));
            if with_conf.is_file() {
                return Some(with_conf);
            }
        }
    }
    None
}

fn match_bundled(name: &str) -> Option<(&'static str, &'static str)> {
    let norm: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .flat_map(char::to_lowercase)
        .collect();
    match norm.as_str() {
        "tokyonight" => Some((ThemeRef::TOKYO_NIGHT, TOKYO_NIGHT_CONF)),
        "adventure" => Some((ThemeRef::ADVENTURE, ADVENTURE_CONF)),
        "graphite" => Some((ThemeRef::GRAPHITE, GRAPHITE_CONF)),
        "light" => Some((ThemeRef::LIGHT, LIGHT_CONF)),
        "nightcity" => Some((ThemeRef::NIGHT_CITY, NIGHT_CITY_CONF)),
        "rosepine" => Some((ThemeRef::ROSE_PINE, ROSE_PINE_CONF)),
        "catppuccinmocha" => Some((ThemeRef::CATPPUCCIN_MOCHA, CATPPUCCIN_MOCHA_CONF)),
        "hypraurora" => Some((ThemeRef::HYPR_AURORA, HYPR_AURORA_CONF)),
        "orchisdark" => Some((ThemeRef::ORCHIS_DARK, ORCHIS_DARK_CONF)),
        _ => None,
    }
}

/// Validates and copies a Ghostty theme file into `<data_dir>/themes`.
pub fn import_theme_file(src: &Path, data_dir: &Path) -> Result<ThemeEntry, String> {
    if !src.is_file() {
        return Err("Selected path is not a regular file.".to_owned());
    }
    let meta = std::fs::metadata(src)
        .map_err(|err| format!("Could not read theme file metadata: {err}"))?;
    if meta.len() > MAX_THEME_FILE_BYTES {
        return Err("Theme file exceeds the 512 KiB size limit.".to_owned());
    }

    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Theme file has an invalid filename.".to_owned())?;
    if file_name.starts_with('.') {
        return Err("Hidden files cannot be imported as themes.".to_owned());
    }
    let stem = strip_conf_ext(file_name).trim();
    if stem.is_empty() {
        return Err("Theme filename cannot be empty.".to_owned());
    }

    let text = std::fs::read_to_string(src)
        .map_err(|err| format!("Theme file must be valid UTF-8: {err}"))?;
    if text.len() as u64 > MAX_THEME_FILE_BYTES {
        return Err("Theme file exceeds the 512 KiB size limit.".to_owned());
    }
    if !has_ghostty_theme_setting(&text) {
        return Err("File does not contain any recognized Ghostty theme settings.".to_owned());
    }

    let themes_dir = data_dir.join("themes");
    std::fs::create_dir_all(&themes_dir)
        .map_err(|err| format!("Could not create themes directory: {err}"))?;
    let dest = themes_dir.join(file_name);
    std::fs::write(&dest, &text)
        .map_err(|err| format!("Could not write imported theme file: {err}"))?;

    Ok(ThemeEntry {
        id: stem.to_owned(),
        label: stem.to_owned(),
        bundled: false,
        path: Some(dest),
    })
}

fn has_ghostty_theme_setting(text: &str) -> bool {
    text.lines().any(|raw_line| {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            return false;
        };
        if raw_val.trim().is_empty() {
            return false;
        }
        matches!(
            raw_key.trim(),
            "background"
                | "foreground"
                | "palette"
                | "selection-background"
                | "selection-foreground"
                | "cursor-color"
        )
    })
}

fn strip_conf_ext(name: &str) -> &str {
    if name.len() >= 5 && name[name.len() - 5..].eq_ignore_ascii_case(".conf") {
        &name[..name.len() - 5]
    } else {
        name
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "launch-app-theme-{label}-{}-{n}",
            std::process::id()
        ))
    }

    #[test]
    fn resolution_order_prefers_data_themes_then_ghostty_then_bundled() {
        let root = temp_dir("resolution-order");
        let data_themes = root.join("data").join("themes");
        let ghostty_themes = root.join("ghostty").join("themes");
        std::fs::create_dir_all(&data_themes).unwrap();
        std::fs::create_dir_all(&ghostty_themes).unwrap();

        let paths = ThemePaths::custom(None, vec![data_themes.clone(), ghostty_themes.clone()]);
        let mut cache = ThemeCache::with_paths(paths);
        let prefs = UserPrefs {
            theme: ThemeRef::tokyo_night(),
            ..UserPrefs::default()
        };

        // 1. Neither directory has TokyoNight -> bundled TokyoNight (#1a1b26).
        let bundled = cache.palette(&prefs, &root.join("data"), true);
        assert_eq!(bundled.bg, rgb_to_color(Rgb::new(0x1a, 0x1b, 0x26)));

        // 2. Add TokyoNight in Ghostty themes dir -> overrides bundled.
        std::fs::write(
            ghostty_themes.join("TokyoNight"),
            "background = #112233\nforeground = #eeeeee\n",
        )
        .unwrap();
        cache.recheck_on_show(&prefs, &root.join("data"), true);
        let from_ghostty = cache.palette(&prefs, &root.join("data"), true);
        assert_eq!(from_ghostty.bg, rgb_to_color(Rgb::new(0x11, 0x22, 0x33)));

        // 3. Add TokyoNight.conf in <data>/themes -> overrides Ghostty themes dir.
        let data_file = data_themes.join("TokyoNight.conf");
        std::fs::write(&data_file, "background = #332211\nforeground = #eeeeee\n").unwrap();
        // Force a fresh resolution by creating a new cache with the same paths.
        let mut cache2 = ThemeCache::with_paths(ThemePaths::custom(
            None,
            vec![data_themes.clone(), ghostty_themes.clone()],
        ));
        let from_data = cache2.palette(&prefs, &root.join("data"), true);
        assert_eq!(from_data.bg, rgb_to_color(Rgb::new(0x33, 0x22, 0x11)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn recheck_on_show_refreshes_on_mtime_change_while_palette_uses_cache() {
        let root = temp_dir("mtime-cache");
        let data_dir = root.join("data");
        let themes_dir = data_dir.join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();

        let custom_file = themes_dir.join("MyTheme.conf");
        std::fs::write(&custom_file, "background = #101010\nforeground = #f0f0f0\n").unwrap();
        let initial_mtime = file_mtime(&custom_file).unwrap();

        let prefs = UserPrefs {
            theme: ThemeRef::new("MyTheme"),
            ..UserPrefs::default()
        };
        let mut cache = ThemeCache::default();

        // First call loads from disk.
        let p1 = cache.palette(&prefs, &data_dir, true);
        assert_eq!(p1.bg, rgb_to_color(Rgb::new(0x10, 0x10, 0x10)));

        // Edit the file and advance its mtime by +2s.
        std::fs::write(&custom_file, "background = #223344\nforeground = #f0f0f0\n").unwrap();
        let bumped_mtime = initial_mtime + Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(&custom_file)
            .unwrap()
            .set_modified(bumped_mtime)
            .unwrap();

        // Calling palette() alone MUST reuse the cached palette without re-reading.
        let p_cached = cache.palette(&prefs, &data_dir, true);
        assert_eq!(p_cached.bg, rgb_to_color(Rgb::new(0x10, 0x10, 0x10)));

        // Calling recheck_on_show() detects the mtime change and updates the palette.
        cache.recheck_on_show(&prefs, &data_dir, true);
        let p_refreshed = cache.palette(&prefs, &data_dir, true);
        assert_eq!(p_refreshed.bg, rgb_to_color(Rgb::new(0x22, 0x33, 0x44)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_available_themes_includes_bundled_and_sorted_custom_themes() {
        let root = temp_dir("list-themes");
        let themes_dir = root.join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();
        std::fs::create_dir_all(themes_dir.join("subdir")).unwrap();
        std::fs::write(themes_dir.join(".hidden.conf"), "background = #000000\n").unwrap();
        std::fs::write(themes_dir.join("Zebra.conf"), "background = #000000\n").unwrap();
        std::fs::write(themes_dir.join("Alpha"), "background = #000000\n").unwrap();
        // Duplicate of bundled name (case-insensitive) should be deduplicated.
        std::fs::write(themes_dir.join("tokyonight.conf"), "background = #000000\n").unwrap();

        let mut entries = list_available_themes(&root);
        if cfg!(target_os = "linux") {
            assert_eq!(entries.remove(0).id, ThemeRef::DESKTOP);
        }
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "TokyoNight",
                "Adventure",
                "Graphite",
                "Light",
                "NightCity",
                "RosePine",
                "CatppuccinMocha",
                "HyprAurora",
                "OrchisDark",
                "Alpha",
                "Zebra"
            ]
        );
        assert!(entries[0].bundled);
        assert_eq!(entries[0].label, "Tokyo Night");
        assert!(entries[4].bundled);
        assert_eq!(entries[4].label, "Night City");
        assert!(!entries[9].bundled);
        assert!(entries[9].path.is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn night_city_bundled_palette_and_cache_loading() {
        let root = temp_dir("night-city");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();

        let direct = bundled_palette("NightCity", 4);
        assert!(direct.dark);
        assert_eq!(direct.bg, rgb_to_color(Rgb::new(0x0a, 0x0a, 0x12)));
        assert_eq!(direct.accent, rgb_to_color(Rgb::new(0x00, 0xe5, 0xff)));

        let prefs = UserPrefs {
            theme: ThemeRef::night_city(),
            accent_slot: 4,
            ..UserPrefs::default()
        };
        let mut cache = ThemeCache::default();
        let loaded = cache.palette(&prefs, &data_dir, true);
        assert_eq!(loaded, direct);
        assert_eq!(cache.resolved_name(&prefs, &data_dir, true), "NightCity");

        // Invalidate forces a reload when an override file appears on disk.
        let themes_dir = data_dir.join("themes");
        std::fs::create_dir_all(&themes_dir).unwrap();
        std::fs::write(
            themes_dir.join("NightCity.conf"),
            "background = #123456\nforeground = #ffffff\n",
        )
        .unwrap();
        assert_eq!(cache.palette(&prefs, &data_dir, true), direct);
        cache.invalidate();
        let reloaded = cache.palette(&prefs, &data_dir, true);
        assert_eq!(reloaded.bg, rgb_to_color(Rgb::new(0x12, 0x34, 0x56)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_theme_file_validates_and_copies_into_data_dir() {
        let root = temp_dir("import-theme");
        let src_dir = root.join("src");
        let data_dir = root.join("data");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::create_dir_all(&data_dir).unwrap();

        let valid_src = src_dir.join("CyberCustom.conf");
        let valid_content = "# Custom theme\nbackground = #101820\nforeground = #f2aa4c\n";
        std::fs::write(&valid_src, valid_content).unwrap();

        let entry = import_theme_file(&valid_src, &data_dir).expect("valid theme should import");
        let expected_dest = data_dir.join("themes").join("CyberCustom.conf");
        assert_eq!(entry.id, "CyberCustom");
        assert_eq!(entry.label, "CyberCustom");
        assert!(!entry.bundled);
        assert_eq!(entry.path.as_deref(), Some(expected_dest.as_path()));
        assert_eq!(
            std::fs::read_to_string(&expected_dest).unwrap(),
            valid_content
        );

        // Reject empty file.
        let empty_src = src_dir.join("Empty.conf");
        std::fs::write(&empty_src, "   \n# just a comment\n").unwrap();
        assert!(import_theme_file(&empty_src, &data_dir).is_err());

        // Reject file with no recognized Ghostty theme setting keys.
        let invalid_src = src_dir.join("NotATheme.conf");
        std::fs::write(&invalid_src, "font-size = 14\nfoo = bar\n").unwrap();
        assert!(import_theme_file(&invalid_src, &data_dir).is_err());

        // Reject hidden file.
        let hidden_src = src_dir.join(".Hidden.conf");
        std::fs::write(&hidden_src, "background = #000000\n").unwrap();
        assert!(import_theme_file(&hidden_src, &data_dir).is_err());

        // Reject oversized file (> 512 KiB).
        let huge_src = src_dir.join("Huge.conf");
        let mut huge_content = String::from("background = #000000\n");
        huge_content.push_str(&"a".repeat(512 * 1024 + 1));
        std::fs::write(&huge_src, huge_content).unwrap();
        assert!(import_theme_file(&huge_src, &data_dir).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_theme_uses_desktop_colours_and_accent_then_falls_back() {
        let root = temp_dir("desktop");
        let env = DesktopEnv {
            config_home: root.join("config"),
            cache_home: root.join("cache"),
            data_home: root.join("share"),
        };
        let mut paths = ThemePaths::custom(None, vec![root.join("data").join("themes")]);
        paths.desktop = Some(env.clone());
        let mut cache = ThemeCache::with_paths(paths);
        let prefs = UserPrefs {
            theme: ThemeRef::desktop(),
            ..UserPrefs::default()
        };
        let data_dir = root.join("data");

        // Nothing on disk: Tokyo Night, with the user's accent slot.
        let fallback = cache.palette(&prefs, &data_dir, true);
        assert_eq!(
            fallback,
            bundled_palette(ThemeRef::TOKYO_NIGHT, prefs.accent_slot)
        );
        assert_eq!(
            cache.resolved_name(&prefs, &data_dir, true),
            ThemeRef::DESKTOP
        );
        assert_eq!(cache.desktop_source(), None);

        let colors = env.config_home.join("omarchy/current/theme/colors.toml");
        std::fs::create_dir_all(colors.parent().unwrap()).unwrap();
        std::fs::write(
            &colors,
            "accent = \"#e0af68\"\nbackground = \"#fafafa\"\nforeground = \"#202020\"\n",
        )
        .unwrap();
        cache.recheck_on_show(&prefs, &data_dir, true);
        let palette = cache.palette(&prefs, &data_dir, true);
        assert!(!palette.dark);
        assert_eq!(palette.derived.bg, Rgb::new(0xfa, 0xfa, 0xfa));
        assert_eq!(palette.derived.accent, Rgb::new(0xe0, 0xaf, 0x68));
        assert_eq!(cache.desktop_source(), Some("Omarchy"));
        let preview = cache.preview_palette(ThemeRef::DESKTOP, &data_dir, 1);
        assert_eq!(preview.derived.accent, Rgb::new(0xe0, 0xaf, 0x68));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_bundled_theme_has_its_own_readable_palette() {
        let mut seen = HashSet::new();
        for id in ThemeRef::BUNDLED {
            let (canonical, conf) = match_bundled(id).expect(id);
            assert_eq!(canonical, id);
            let theme = GhosttyTheme::parse(conf);
            assert!(
                Rgb::contrast_ratio(theme.foreground, theme.background) >= 7.0,
                "{id}"
            );
            assert!(
                seen.insert(format!("{theme:?}")),
                "{id} repeats another theme"
            );
        }
    }

    #[test]
    fn matching_the_system_follows_desktop_colours_and_their_changes() {
        let root = temp_dir("match-desktop");
        let env = DesktopEnv {
            config_home: root.join("config"),
            cache_home: root.join("cache"),
            data_home: root.join("share"),
        };
        let mut paths = ThemePaths::custom(None, vec![root.join("data").join("themes")]);
        paths.desktop = Some(env.clone());
        let mut cache = ThemeCache::with_paths(paths);
        let data_dir = root.join("data");
        let kitty = env.config_home.join("kitty");
        std::fs::create_dir_all(&kitty).unwrap();
        std::fs::write(kitty.join("kitty.conf"), "include theme.conf\n").unwrap();
        let theme_file = kitty.join("theme.conf");
        std::fs::write(&theme_file, "background #1e1e2e\nforeground #cdd6f4\n").unwrap();

        let mut prefs = UserPrefs {
            theme: ThemeRef::graphite(),
            match_system_appearance: true,
            match_desktop_theme: true,
            ..UserPrefs::default()
        };
        for dark in [true, false] {
            let p = cache.palette(&prefs, &data_dir, dark);
            assert_eq!(p.derived.bg, Rgb::new(0x1e, 0x1e, 0x2e));
        }

        // A theme switcher rewrites only the included file.
        std::fs::write(&theme_file, "background #191724\nforeground #e0def4\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&theme_file)
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        cache.recheck_on_show(&prefs, &data_dir, false);
        let p = cache.palette(&prefs, &data_dir, false);
        assert_eq!(p.derived.bg, Rgb::new(0x19, 0x17, 0x24));

        // Off: the Dark and Light picks are used again.
        prefs.match_desktop_theme = false;
        let light = cache.resolved_name(&prefs, &data_dir, false);
        assert_eq!(light, ThemeRef::LIGHT);
        let dark = cache.resolved_name(&prefs, &data_dir, true);
        assert_eq!(dark, ThemeRef::TOKYO_NIGHT);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn panel_opacity_is_the_users_else_the_themes() {
        let root = temp_dir("panel-opacity");
        let themes = root.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(
            themes.join("Glass.conf"),
            "background = #101010\nforeground = #f0f0f0\nbackground-opacity = 0.7\n",
        )
        .unwrap();
        let mut cache = ThemeCache::default();
        let mut prefs = UserPrefs {
            theme: ThemeRef::new("Glass"),
            ..UserPrefs::default()
        };
        let p = cache.palette(&prefs, &root, true);
        assert_eq!((p.panel.a, p.panel_bar.a, p.bg.a), (0.7, 0.7, 1.0));
        prefs.panel_opacity = Some(100);
        assert_eq!(cache.palette(&prefs, &root, true).panel.a, 1.0);
        prefs.panel_opacity = None;
        prefs.theme = ThemeRef::tokyo_night();
        assert_eq!(cache.palette(&prefs, &root, true).panel.a, 1.0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn desktop_entry_is_listed_first_on_linux_only() {
        let root = temp_dir("desktop-list");
        let first = list_available_themes(&root).remove(0);
        assert_eq!(first.id == ThemeRef::DESKTOP, cfg!(target_os = "linux"));
    }
}
