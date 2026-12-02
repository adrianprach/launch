//! Pure-Rust Ghostty theme parser and semantic palette derivation.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Parses `#rrggbb`, `rrggbb`, `#rgb`, or `rgb` (case-insensitive, surrounding whitespace ignored).
    pub fn from_hex(s: &str) -> Option<Self> {
        let hex = s.trim();
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some(Self { r, g, b })
            }
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                Some(Self { r, g, b })
            }
            _ => None,
        }
    }

    /// Formats as lowercase `#rrggbb`.
    pub fn to_hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Per-channel sRGB mix: `a * t + b * (1 - t)`.
    pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
        let mix_ch = |ca: u8, cb: u8| -> u8 {
            (f32::from(ca) * t + f32::from(cb) * (1.0 - t))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Rgb {
            r: mix_ch(a.r, b.r),
            g: mix_ch(a.g, b.g),
            b: mix_ch(a.b, b.b),
        }
    }

    /// WCAG 2.1 relative luminance in `[0.0, 1.0]`.
    pub fn relative_luminance(self) -> f64 {
        let linearize = |ch: u8| -> f64 {
            let c = f64::from(ch) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linearize(self.r) + 0.7152 * linearize(self.g) + 0.0722 * linearize(self.b)
    }

    /// WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
    pub fn contrast_ratio(a: Rgb, b: Rgb) -> f64 {
        let la = a.relative_luminance();
        let lb = b.relative_luminance();
        let (l_max, l_min) = if la >= lb { (la, lb) } else { (lb, la) };
        (l_max + 0.05) / (l_min + 0.05)
    }

    /// Mixes `fg` toward `bg` starting at `start_t`, raising `t` in `0.04` steps until
    /// contrast against `bg` meets `min_contrast` or `t` reaches `1.0`.
    pub fn mix_with_contrast(fg: Rgb, bg: Rgb, start_t: f32, min_contrast: f64) -> Rgb {
        let mut t = start_t.clamp(0.0, 1.0);
        loop {
            let candidate = Rgb::mix(fg, bg, t);
            if Rgb::contrast_ratio(candidate, bg) >= min_contrast || t >= 1.0 {
                return candidate;
            }
            t = (t + 0.04).min(1.0);
        }
    }

    /// Derives a row hover/selection background from `selection_bg` toward `bg`, stepping `t`
    /// down from `0.55` to `0.10` in `0.05` increments until `fg` achieves at least `4.5:1`
    /// contrast. Falls back to `Rgb::mix(fg, bg, 0.10)` if no step passes.
    pub fn derive_hover(selection_bg: Rgb, fg: Rgb, bg: Rgb) -> Rgb {
        for step in (2..=11).rev() {
            let t = step as f32 * 0.05;
            let candidate = Rgb::mix(selection_bg, bg, t);
            if Rgb::contrast_ratio(fg, candidate) >= 4.5 {
                return candidate;
            }
        }
        Rgb::mix(fg, bg, 0.10)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhosttyTheme {
    pub background: Rgb,
    pub foreground: Rgb,
    pub palette: [Rgb; 16],
    pub selection_background: Rgb,
    pub selection_foreground: Rgb,
    pub cursor_color: Rgb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivedPalette {
    pub dark: bool,
    pub bg: Rgb,
    pub text: Rgb,
    pub surface: Rgb,
    pub hover: Rgb,
    pub separator: Rgb,
    pub border: Rgb,
    pub badge_bg: Rgb,
    pub text_muted: Rgb,
    pub text_faint: Rgb,
    pub accent: Rgb,
    pub accent_text: Rgb,
    pub danger: Rgb,
    pub success: Rgb,
    pub warning: Rgb,
    pub tiles: [Rgb; 6],
    pub tile_fg: [Rgb; 6],
    pub raw_tiles: [Rgb; 6],
    pub icon_theme: crate::IconTheme,
}

impl GhosttyTheme {
    pub fn tokyo_night_defaults() -> Self {
        Self {
            background: Rgb::new(0x1a, 0x1b, 0x26),
            foreground: Rgb::new(0xc0, 0xca, 0xf5),
            palette: [
                Rgb::new(0x15, 0x16, 0x1e),
                Rgb::new(0xf7, 0x76, 0x8e),
                Rgb::new(0x9e, 0xce, 0x6a),
                Rgb::new(0xe0, 0xaf, 0x68),
                Rgb::new(0x7a, 0xa2, 0xf7),
                Rgb::new(0xbb, 0x9a, 0xf7),
                Rgb::new(0x7d, 0xcf, 0xff),
                Rgb::new(0xa9, 0xb1, 0xd6),
                Rgb::new(0x41, 0x48, 0x68),
                Rgb::new(0xf7, 0x76, 0x8e),
                Rgb::new(0x9e, 0xce, 0x6a),
                Rgb::new(0xe0, 0xaf, 0x68),
                Rgb::new(0x7a, 0xa2, 0xf7),
                Rgb::new(0xbb, 0x9a, 0xf7),
                Rgb::new(0x7d, 0xcf, 0xff),
                Rgb::new(0xc0, 0xca, 0xf5),
            ],
            selection_background: Rgb::new(0x33, 0x46, 0x7c),
            selection_foreground: Rgb::new(0xc0, 0xca, 0xf5),
            cursor_color: Rgb::new(0xc0, 0xca, 0xf5),
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut theme = Self::tokyo_night_defaults();
        let mut has_bg = false;
        let mut has_fg = false;
        let mut has_sel_bg = false;
        let mut has_sel_fg = false;
        let mut has_cursor = false;

        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let val = strip_matching_quotes(raw_val.trim());

            match key {
                "background" => {
                    if let Some(rgb) = Rgb::from_hex(val) {
                        theme.background = rgb;
                        has_bg = true;
                    }
                }
                "foreground" => {
                    if let Some(rgb) = Rgb::from_hex(val) {
                        theme.foreground = rgb;
                        has_fg = true;
                    }
                }
                "selection-background" => {
                    if let Some(rgb) = Rgb::from_hex(val) {
                        theme.selection_background = rgb;
                        has_sel_bg = true;
                    }
                }
                "selection-foreground" => {
                    if let Some(rgb) = Rgb::from_hex(val) {
                        theme.selection_foreground = rgb;
                        has_sel_fg = true;
                    }
                }
                "cursor-color" => {
                    if let Some(rgb) = Rgb::from_hex(val) {
                        theme.cursor_color = rgb;
                        has_cursor = true;
                    }
                }
                "palette" => {
                    if let Some((slot_raw, color_raw)) = val.split_once('=')
                        && let Ok(slot) = slot_raw.trim().parse::<usize>()
                        && slot < 16
                        && let Some(rgb) = Rgb::from_hex(strip_matching_quotes(color_raw.trim()))
                    {
                        theme.palette[slot] = rgb;
                    }
                }
                _ => {}
            }
        }

        if !has_sel_bg && (has_bg || has_fg) {
            theme.selection_background = Rgb::mix(theme.foreground, theme.background, 0.25);
        }
        if !has_sel_fg {
            theme.selection_foreground = theme.foreground;
        }
        if !has_cursor {
            theme.cursor_color = theme.foreground;
        }

        theme
    }

    pub fn derive(&self, accent_slot: u8) -> DerivedPalette {
        self.derive_with_icons(accent_slot, crate::IconTheme::Colourful)
    }

    pub fn derive_with_icons(
        &self,
        accent_slot: u8,
        icon_theme: crate::IconTheme,
    ) -> DerivedPalette {
        let bg = self.background;
        let fg = self.foreground;
        let dark = bg.relative_luminance() < 0.5;
        let slot = usize::from(accent_slot.clamp(1, 6));
        let accent = self.palette[slot];
        let badge_bg = Rgb::mix(fg, bg, 0.11);
        let raw_tiles = [
            self.palette[4],
            self.palette[2],
            self.palette[5],
            self.palette[1],
            self.palette[3],
            self.palette[6],
        ];
        let tile_bg_t = if dark { 0.20 } else { 0.14 };
        let accent_bg_t = if dark { 0.22 } else { 0.15 };

        let (tiles, tile_fg) = match icon_theme {
            crate::IconTheme::Colourful => (raw_tiles, [bg; 6]),
            crate::IconTheme::Tinted => {
                let mut bgs = [bg; 6];
                let mut fgs = [fg; 6];
                for i in 0..6 {
                    let tile_bg = Rgb::mix(raw_tiles[i], bg, tile_bg_t);
                    bgs[i] = tile_bg;
                    fgs[i] = tinted_fg_for_tile(raw_tiles[i], tile_bg, fg, 0.92);
                }
                (bgs, fgs)
            }
            crate::IconTheme::Accent => {
                let tile_bg = Rgb::mix(accent, bg, accent_bg_t);
                let tile_fg_c = tinted_fg_for_tile(accent, tile_bg, fg, 0.95);
                ([tile_bg; 6], [tile_fg_c; 6])
            }
            crate::IconTheme::Mono => {
                let tile_fg_c = Rgb::mix_with_contrast(fg, badge_bg, 0.85, 4.5);
                ([badge_bg; 6], [tile_fg_c; 6])
            }
        };

        DerivedPalette {
            dark,
            bg,
            text: fg,
            surface: Rgb::mix(fg, bg, 0.05),
            hover: Rgb::derive_hover(self.selection_background, fg, bg),
            separator: Rgb::mix(fg, bg, 0.08),
            border: Rgb::mix(fg, bg, 0.14),
            badge_bg,
            text_muted: Rgb::mix_with_contrast(fg, bg, 0.62, 4.5),
            text_faint: Rgb::mix_with_contrast(fg, bg, 0.48, 3.5),
            accent,
            accent_text: bg,
            danger: self.palette[1],
            success: self.palette[2],
            warning: self.palette[3],
            tiles,
            tile_fg,
            raw_tiles,
            icon_theme,
        }
    }
}

fn tinted_fg_for_tile(hue: Rgb, tile_bg: Rgb, ink: Rgb, start_t: f32) -> Rgb {
    let cand = Rgb::mix_with_contrast(hue, tile_bg, start_t, 4.5);
    if Rgb::contrast_ratio(cand, tile_bg) >= 4.5 {
        return cand;
    }
    for step in (1..=20).rev() {
        let u = step as f32 * 0.05;
        let tinted_ink = Rgb::mix(hue, ink, u);
        if Rgb::contrast_ratio(tinted_ink, tile_bg) >= 4.5 {
            return tinted_ink;
        }
    }
    ink
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhosttyThemeSpec {
    Single(String),
    LightDark { light: String, dark: String },
}

/// Parses the effective `theme = ...` directive from a Ghostty config file.
///
/// The last `theme =` line in the file wins; an empty value resets to `None`.
/// Supports both single theme names and `light:X,dark:Y` / `dark:Y,light:X`.
pub fn parse_ghostty_config_theme(config_text: &str) -> Option<GhosttyThemeSpec> {
    let mut active: Option<GhosttyThemeSpec> = None;

    for raw_line in config_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('=') else {
            continue;
        };
        if raw_key.trim() != "theme" {
            continue;
        }
        let val = strip_matching_quotes(raw_val.trim()).trim();
        if val.is_empty() {
            active = None;
            continue;
        }

        if let Some(ld) = parse_light_dark_spec(val) {
            active = Some(ld);
        } else {
            active = Some(GhosttyThemeSpec::Single(val.to_owned()));
        }
    }

    active
}

fn parse_light_dark_spec(val: &str) -> Option<GhosttyThemeSpec> {
    let mut light: Option<String> = None;
    let mut dark: Option<String> = None;

    for part in val.split(',') {
        let trimmed = part.trim();
        if let Some(rest) = trimmed.strip_prefix("light:") {
            let name = strip_matching_quotes(rest.trim()).trim();
            if !name.is_empty() {
                light = Some(name.to_owned());
            }
        } else {
            let rest = trimmed.strip_prefix("dark:")?;
            let name = strip_matching_quotes(rest.trim()).trim();
            if !name.is_empty() {
                dark = Some(name.to_owned());
            }
        }
    }

    Some(GhosttyThemeSpec::LightDark {
        light: light?,
        dark: dark?,
    })
}

fn strip_matching_quotes(s: &str) -> &str {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO_NIGHT_CONF: &str = "\
palette = 0=#15161e
palette = 1=#f7768e
palette = 2=#9ece6a
palette = 3=#e0af68
palette = 4=#7aa2f7
palette = 5=#bb9af7
palette = 6=#7dcfff
palette = 7=#a9b1d6
palette = 8=#414868
palette = 9=#f7768e
palette = 10=#9ece6a
palette = 11=#e0af68
palette = 12=#7aa2f7
palette = 13=#bb9af7
palette = 14=#7dcfff
palette = 15=#c0caf5
background = #1a1b26
foreground = #c0caf5
cursor-color = #c0caf5
cursor-text = #15161e
selection-background = #33467c
selection-foreground = #c0caf5
";

    const ADVENTURE_CONF: &str = "\
palette = 0=#040404
palette = 1=#d84a33
palette = 2=#5da602
palette = 3=#eebb6e
palette = 4=#417ab3
palette = 5=#e5c499
palette = 6=#bdcfe5
palette = 7=#dbded8
palette = 8=#685656
palette = 9=#d76b42
palette = 10=#99b52c
palette = 11=#ffb670
palette = 12=#97d7ef
palette = 13=#aa7900
palette = 14=#bdcfe5
palette = 15=#e4d5c7
background = #040404
foreground = #feffff
cursor-color = #feffff
cursor-text = #000000
selection-background = #606060
selection-foreground = #ffffff
";

    #[test]
    fn rgb_from_hex_and_to_hex() {
        assert_eq!(Rgb::from_hex("#1a1b26"), Some(Rgb::new(0x1a, 0x1b, 0x26)));
        assert_eq!(Rgb::from_hex("C0CAF5"), Some(Rgb::new(0xc0, 0xca, 0xf5)));
        assert_eq!(Rgb::from_hex("  #abc  "), Some(Rgb::new(0xaa, 0xbb, 0xcc)));
        assert_eq!(Rgb::from_hex("0f8"), Some(Rgb::new(0x00, 0xff, 0x88)));
        assert_eq!(Rgb::from_hex("#12345"), None);
        assert_eq!(Rgb::from_hex("zzzzzz"), None);
        assert_eq!(Rgb::new(0x1a, 0x1b, 0x26).to_hex(), "#1a1b26");
    }

    #[test]
    fn tokyo_night_derivation_matches_spec_table_exactly() {
        let theme = GhosttyTheme::parse(TOKYO_NIGHT_CONF);
        assert_eq!(theme, GhosttyTheme::tokyo_night_defaults());

        let p = theme.derive(4);
        assert!(p.dark);
        assert_eq!(p.bg.to_hex(), "#1a1b26");
        assert_eq!(p.text.to_hex(), "#c0caf5");
        assert_eq!(p.surface.to_hex(), "#222430");
        assert_eq!(p.hover.to_hex(), "#283355");
        assert_eq!(p.separator.to_hex(), "#272937");
        assert_eq!(p.border.to_hex(), "#313443");
        assert_eq!(p.badge_bg.to_hex(), "#2c2e3d");
        assert_eq!(p.text_muted.to_hex(), "#8188a6");
        assert_eq!(p.text_faint.to_hex(), "#707692");
        assert_eq!(p.accent.to_hex(), "#7aa2f7");
        assert_eq!(p.accent_text.to_hex(), "#1a1b26");
        assert_eq!(p.danger.to_hex(), "#f7768e");
        assert_eq!(p.success.to_hex(), "#9ece6a");
        assert_eq!(p.warning.to_hex(), "#e0af68");
        assert_eq!(
            p.tiles.map(Rgb::to_hex),
            [
                "#7aa2f7", "#9ece6a", "#bb9af7", "#f7768e", "#e0af68", "#7dcfff"
            ]
        );
    }

    #[test]
    fn adventure_parses_and_derives_correctly() {
        let theme = GhosttyTheme::parse(ADVENTURE_CONF);
        assert_eq!(theme.background.to_hex(), "#040404");
        assert_eq!(theme.foreground.to_hex(), "#feffff");
        assert_eq!(theme.selection_background.to_hex(), "#606060");
        assert_eq!(theme.selection_foreground.to_hex(), "#ffffff");
        assert_eq!(theme.palette[1].to_hex(), "#d84a33");
        assert_eq!(theme.palette[4].to_hex(), "#417ab3");

        let p = theme.derive(4);
        assert!(p.dark);
        assert_eq!(p.bg.to_hex(), "#040404");
        assert_eq!(p.text.to_hex(), "#feffff");
        assert_eq!(p.accent.to_hex(), "#417ab3");
        assert_eq!(p.danger.to_hex(), "#d84a33");
        assert_eq!(p.success.to_hex(), "#5da602");
        assert_eq!(p.warning.to_hex(), "#eebb6e");
        assert!(Rgb::contrast_ratio(p.text_muted, p.bg) >= 4.5);
        assert!(Rgb::contrast_ratio(p.text_faint, p.bg) >= 3.5);
    }

    #[test]
    fn missing_fields_use_expected_fallbacks() {
        let empty = GhosttyTheme::parse("# comment only\nunknown-key = foo\n");
        assert_eq!(empty, GhosttyTheme::tokyo_night_defaults());

        let partial = GhosttyTheme::parse("background = #101010\nforeground = #eeeeee\n");
        assert_eq!(partial.background, Rgb::new(0x10, 0x10, 0x10));
        assert_eq!(partial.foreground, Rgb::new(0xee, 0xee, 0xee));
        assert_eq!(
            partial.selection_background,
            Rgb::mix(partial.foreground, partial.background, 0.25)
        );
        assert_eq!(partial.selection_foreground, partial.foreground);
        assert_eq!(partial.cursor_color, partial.foreground);
        // Unspecified palette slots keep Tokyo Night defaults.
        assert_eq!(
            partial.palette[4],
            GhosttyTheme::tokyo_night_defaults().palette[4]
        );
    }

    #[test]
    fn contrast_guard_steps_t_up_and_terminates_for_low_contrast_themes() {
        // Medium-contrast theme where t=0.48 and t=0.62 fail 3.5:1 / 4.5:1,
        // while full foreground (#b0b0b0 on #2a2a2a, ~6.4:1) succeeds.
        let theme = GhosttyTheme::parse("background = #2a2a2a\nforeground = #b0b0b0\n");
        let bg = theme.background;
        let fg = theme.foreground;
        assert!(Rgb::contrast_ratio(Rgb::mix(fg, bg, 0.62), bg) < 4.5);
        assert!(Rgb::contrast_ratio(Rgb::mix(fg, bg, 0.48), bg) < 3.5);

        let p = theme.derive(4);
        assert!(
            Rgb::contrast_ratio(p.text_muted, p.bg) >= 4.5,
            "expected text_muted contrast >= 4.5, got {}",
            Rgb::contrast_ratio(p.text_muted, p.bg)
        );
        assert!(
            Rgb::contrast_ratio(p.text_faint, p.bg) >= 3.5,
            "expected text_faint contrast >= 3.5, got {}",
            Rgb::contrast_ratio(p.text_faint, p.bg)
        );

        // Impossible low-contrast theme must terminate cleanly at t = 1.0 (fg).
        let impossible = GhosttyTheme::parse("background = #444444\nforeground = #555555\n");
        let imp = impossible.derive(4);
        assert_eq!(imp.text_muted, impossible.foreground);
        assert_eq!(imp.text_faint, impossible.foreground);
    }

    #[test]
    fn hover_contrast_guard_protects_cyberpunk_and_terminates() {
        let theme = GhosttyTheme::parse(
            "background = #332a57\nforeground = #e5e5e5\nselection-background = #c1deff\n",
        );
        let raw_hover = Rgb::mix(theme.selection_background, theme.background, 0.55);
        assert!(
            Rgb::contrast_ratio(theme.foreground, raw_hover) < 4.5,
            "expected raw hover contrast < 4.5, got {}",
            Rgb::contrast_ratio(theme.foreground, raw_hover)
        );

        let p = theme.derive(4);
        assert!(
            Rgb::contrast_ratio(p.text, p.hover) >= 4.5,
            "expected guarded hover contrast >= 4.5, got {}",
            Rgb::contrast_ratio(p.text, p.hover)
        );

        let impossible = GhosttyTheme::parse(
            "background = #444444\nforeground = #555555\nselection-background = #ffffff\n",
        );
        let imp = impossible.derive(4);
        assert_eq!(
            imp.hover,
            Rgb::mix(impossible.foreground, impossible.background, 0.10)
        );
    }

    #[test]
    fn parse_ghostty_config_theme_handles_single_override_reset_and_light_dark() {
        let single = "\
# comment
font-size = 13
theme = TokyoNight
";
        assert_eq!(
            parse_ghostty_config_theme(single),
            Some(GhosttyThemeSpec::Single("TokyoNight".to_owned()))
        );

        let last_wins = "\
theme = Adventure
theme = \"Catppuccin Mocha\"
";
        assert_eq!(
            parse_ghostty_config_theme(last_wins),
            Some(GhosttyThemeSpec::Single("Catppuccin Mocha".to_owned()))
        );

        let reset = "\
theme = Adventure
theme =
";
        assert_eq!(parse_ghostty_config_theme(reset), None);

        let ld_normal = "theme = light:GitHub Light,dark:TokyoNight\n";
        assert_eq!(
            parse_ghostty_config_theme(ld_normal),
            Some(GhosttyThemeSpec::LightDark {
                light: "GitHub Light".to_owned(),
                dark: "TokyoNight".to_owned(),
            })
        );

        let ld_reversed_quoted = "theme = \"dark: 'Tokyo Night' , light: 'Catppuccin Latte'\"\n";
        assert_eq!(
            parse_ghostty_config_theme(ld_reversed_quoted),
            Some(GhosttyThemeSpec::LightDark {
                light: "Catppuccin Latte".to_owned(),
                dark: "Tokyo Night".to_owned(),
            })
        );
    }

    #[test]
    fn icon_theme_variants_meet_contrast_on_dark_and_light_themes() {
        let dark_theme = GhosttyTheme::tokyo_night_defaults();
        let light_theme = GhosttyTheme::parse(
            "background = #fafafa\nforeground = #1f2328\n\
             palette = 1=#cf222e\npalette = 2=#1a7f37\n\
             palette = 3=#d79921\npalette = 4=#0969da\n\
             palette = 5=#8250df\npalette = 6=#1b7c83\n",
        );

        for theme in [&dark_theme, &light_theme] {
            let colourful = theme.derive_with_icons(4, crate::IconTheme::Colourful);
            assert_eq!(colourful.tiles, colourful.raw_tiles);
            assert_eq!(colourful.tile_fg, [theme.background; 6]);

            for icon_theme in [
                crate::IconTheme::Tinted,
                crate::IconTheme::Accent,
                crate::IconTheme::Mono,
            ] {
                let d = theme.derive_with_icons(4, icon_theme);
                assert_eq!(d.icon_theme, icon_theme);
                for i in 0..6 {
                    let ratio = Rgb::contrast_ratio(d.tile_fg[i], d.tiles[i]);
                    assert!(
                        ratio >= 4.5,
                        "expected contrast >= 4.5 for {icon_theme:?} slot {i}, got {ratio}"
                    );
                }
            }
        }
    }
}
