use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use launch_core::theme_file::{
    DerivedPalette, GhosttyTheme, GhosttyThemeSpec, Rgb, parse_ghostty_config_theme,
};
use launch_core::{ThemeRef, ThemeSource, UserPrefs};
use rune::color::srgb_decode;
use rune::{Color, Family};

#[allow(dead_code)]
pub const MONO_FAMILY: Family = Family::Named("JetBrains Mono, Menlo");

const TOKYO_NIGHT_CONF: &str = include_str!("../themes/TokyoNight.conf");
const ADVENTURE_CONF: &str = include_str!("../themes/Adventure.conf");
const GRAPHITE_CONF: &str = include_str!("../themes/Graphite.conf");
const LIGHT_CONF: &str = include_str!("../themes/Light.conf");

const GHOSTTY_APP_THEMES_DIR: &str = "/Applications/Ghostty.app/Contents/Resources/ghostty/themes";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    pub bg: Color,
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
        }
    }

    #[allow(dead_code)]
    pub fn tile(&self, idx: usize) -> Color {
        self.tiles[idx % self.tiles.len()]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: String,
    pub label: String,
    pub bundled: bool,
    pub path: Option<PathBuf>,
}

/// Lists the 4 bundled themes first, followed by alphabetically sorted custom theme files
/// from `<data_dir>/themes` (stripping `.conf` if present and deduplicating case-insensitively).
pub fn list_available_themes(data_dir: &Path) -> Vec<ThemeEntry> {
    let mut entries = Vec::with_capacity(ThemeRef::BUNDLED.len());
    let mut seen = HashSet::new();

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
}

impl ThemePaths {
    pub fn for_app(data_dir: &Path) -> Self {
        let launch_themes = data_dir.join("themes");
        if cfg!(test) || rune::is_headless() {
            return Self {
                ghostty_config: None,
                search_dirs: vec![launch_themes],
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
        }
    }

    #[allow(dead_code)]
    pub fn custom(ghostty_config: Option<PathBuf>, search_dirs: Vec<PathBuf>) -> Self {
        Self {
            ghostty_config,
            search_dirs,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ThemeCacheKey {
    theme: ThemeRef,
    theme_source: ThemeSource,
    match_system_appearance: bool,
    theme_dark: ThemeRef,
    theme_light: ThemeRef,
    accent_slot: u8,
    data_dir: PathBuf,
}

impl ThemeCacheKey {
    fn from_prefs(prefs: &UserPrefs, data_dir: &Path) -> Self {
        Self {
            theme: prefs.theme.clone(),
            theme_source: prefs.theme_source,
            match_system_appearance: prefs.match_system_appearance,
            theme_dark: prefs.theme_dark.clone(),
            theme_light: prefs.theme_light.clone(),
            accent_slot: prefs.accent_slot.clamp(1, 6),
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

    /// Re-`stat`s the active theme file (and Ghostty config when `ThemeSource::Ghostty`)
    /// when the panel is shown, refreshing the cache only if the path or mtime changed.
    pub fn recheck_on_show(&mut self, prefs: &UserPrefs, data_dir: &Path, system_dark: bool) {
        self.preview_cache.clear();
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
        let (theme, _, _, _) = load_theme_by_name(&paths, theme_name);
        let palette = Palette::from_derived(theme.derive(slot));
        self.preview_cache.insert(cache_key, palette);
        palette
    }

    fn resolve_and_cache(&mut self, prefs: &UserPrefs, data_dir: &Path, system_dark: bool) {
        let paths = self.paths_for(data_dir);
        let (requested_name, config_mtime) = resolve_requested_theme(prefs, &paths, system_dark);
        let (theme, resolved_name, source_path, source_mtime) =
            load_theme_by_name(&paths, &requested_name);
        let palette = Palette::from_derived(theme.derive(prefs.accent_slot));

        self.cached_key = Some((ThemeCacheKey::from_prefs(prefs, data_dir), system_dark));
        self.cached_palette = Some(palette);
        self.cached_name = resolved_name;
        self.requested_name = requested_name;
        self.source_path = source_path;
        self.source_mtime = source_mtime;
        self.config_mtime = config_mtime;
    }
}

#[allow(dead_code)]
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
    let (_, conf) = match_bundled(name).unwrap_or((ThemeRef::TOKYO_NIGHT, TOKYO_NIGHT_CONF));
    Palette::from_derived(GhosttyTheme::parse(conf).derive(accent_slot))
}

fn ghostty_config_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("ghostty"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join(".config").join("ghostty"));
        }
    }
    None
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
        _ => None,
    }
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

        let entries = list_available_themes(&root);
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "TokyoNight",
                "Adventure",
                "Graphite",
                "Light",
                "Alpha",
                "Zebra"
            ]
        );
        assert!(entries[0].bundled);
        assert_eq!(entries[0].label, "Tokyo Night");
        assert!(!entries[4].bundled);
        assert!(entries[4].path.is_some());

        let _ = std::fs::remove_dir_all(&root);
    }
}
