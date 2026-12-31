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
    /// How opaque the background is, in percent, when the theme says (`background-opacity`).
    pub opacity: Option<u8>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivedNotchPalette {
    pub shell: Rgb,
    pub shell_border: Option<Rgb>,
    pub card: Rgb,
    pub card_hover: Rgb,
    pub subtle_row: Rgb,
    pub subtle_row_hover: Rgb,
    pub row_hover: Rgb,
    pub chip_bg: Rgb,
    pub chip_active_bg: Rgb,
    pub chip_active_fg: Rgb,
    pub control_bg: Rgb,
    pub track_inactive_bg: Rgb,
    pub toggle_off_bg: Rgb,
    pub toggle_on_bg: Rgb,
    pub toggle_on_knob: Rgb,
    pub toggle_off_knob: Rgb,
    pub keycap_bg: Rgb,
    pub art_bg: Rgb,
    pub text: Rgb,
    pub text_secondary: Rgb,
    pub text_muted: Rgb,
    pub text_faint: Rgb,
    pub icon: Rgb,
    pub focus_ring: Rgb,
    pub slider_fill: Rgb,
    pub progress_fill: Rgb,
    pub caffeinate: Rgb,
    pub danger: Rgb,
    pub success: Rgb,
    pub grabber: Rgb,
    pub grabber_hover: Rgb,
    pub tiles: [Rgb; 6],
    pub tile_fg: [Rgb; 6],
}

/// The colours a theme source names; anything `None` gets [`GhosttyTheme::from_colors`]'s
/// defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ThemeColors {
    pub background: Option<Rgb>,
    pub foreground: Option<Rgb>,
    pub selection_background: Option<Rgb>,
    pub selection_foreground: Option<Rgb>,
    pub cursor: Option<Rgb>,
    pub palette: [Option<Rgb>; 16],
    pub opacity: Option<u8>,
}

/// An opacity from 0 to 1 (`0.85`), as terminals write it, in percent.
pub fn parse_opacity(raw: &str) -> Option<u8> {
    let value: f32 = raw.trim().parse().ok()?;
    (0.0..=1.0)
        .contains(&value)
        .then(|| (value * 100.0).round() as u8)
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
            opacity: None,
        }
    }

    pub fn parse(text: &str) -> Self {
        let mut colors = ThemeColors::default();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let val = strip_matching_quotes(raw_val.trim());
            let slot = match raw_key.trim() {
                "background" => &mut colors.background,
                "foreground" => &mut colors.foreground,
                "selection-background" => &mut colors.selection_background,
                "selection-foreground" => &mut colors.selection_foreground,
                "cursor-color" => &mut colors.cursor,
                "background-opacity" => {
                    colors.opacity = parse_opacity(val);
                    continue;
                }
                "palette" => {
                    if let Some((slot_raw, color_raw)) = val.split_once('=')
                        && let Ok(slot) = slot_raw.trim().parse::<usize>()
                        && slot < 16
                        && let Some(rgb) = Rgb::from_hex(strip_matching_quotes(color_raw.trim()))
                    {
                        colors.palette[slot] = Some(rgb);
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(rgb) = Rgb::from_hex(val) {
                *slot = Some(rgb);
            }
        }
        Self::from_colors(colors)
    }

    /// A theme from whichever colours are known. Missing ones get Tokyo Night's (palette,
    /// background, foreground), a selection mixed from foreground and background, and the
    /// foreground for selection text and cursor, as for a theme file.
    pub fn from_colors(colors: ThemeColors) -> Self {
        let mut theme = Self::tokyo_night_defaults();
        if let Some(bg) = colors.background {
            theme.background = bg;
        }
        if let Some(fg) = colors.foreground {
            theme.foreground = fg;
        }
        for (slot, c) in theme.palette.iter_mut().zip(colors.palette) {
            if let Some(c) = c {
                *slot = c;
            }
        }
        theme.selection_background = match colors.selection_background {
            Some(c) => c,
            None if colors.background.is_some() || colors.foreground.is_some() => {
                Rgb::mix(theme.foreground, theme.background, 0.25)
            }
            None => theme.selection_background,
        };
        theme.selection_foreground = colors.selection_foreground.unwrap_or(theme.foreground);
        theme.cursor_color = colors.cursor.unwrap_or(theme.foreground);
        theme.opacity = colors.opacity;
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
        let slot = usize::from(accent_slot.clamp(1, 6));
        self.derive_with_accent(self.palette[slot], icon_theme)
    }

    /// Like [`Self::derive_with_icons`], with an accent colour that need not be a palette slot
    /// (a desktop theme's own accent).
    pub fn derive_with_accent(&self, accent: Rgb, icon_theme: crate::IconTheme) -> DerivedPalette {
        let bg = self.background;
        let fg = self.foreground;
        let dark = bg.relative_luminance() < 0.5;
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

fn best_ink(bg: Rgb, cand_a: Rgb, cand_b: Rgb) -> Rgb {
    let ca = Rgb::contrast_ratio(cand_a, bg);
    let cb = Rgb::contrast_ratio(cand_b, bg);
    let (best, best_ratio) = if ca >= cb { (cand_a, ca) } else { (cand_b, cb) };
    if best_ratio >= 4.5 {
        return best;
    }
    let white = Rgb::new(0xff, 0xff, 0xff);
    let dark = Rgb::new(0x0a, 0x0a, 0x0c);
    let cw = Rgb::contrast_ratio(white, bg);
    let cd = Rgb::contrast_ratio(dark, bg);
    if cw.max(cd) >= 4.5 {
        if cw >= cd { white } else { dark }
    } else {
        let black = Rgb::new(0x00, 0x00, 0x00);
        if cw >= Rgb::contrast_ratio(black, bg) {
            white
        } else {
            black
        }
    }
}

fn ensure_contrast(fg: Rgb, bg: Rgb, fallback_ink: Rgb, min_contrast: f64) -> Rgb {
    if Rgb::contrast_ratio(fg, bg) >= min_contrast {
        return fg;
    }
    for step in (1..=17).rev() {
        let t = step as f32 * 0.05;
        let cand = Rgb::mix(fg, fallback_ink, t);
        if Rgb::contrast_ratio(cand, bg) >= min_contrast {
            return cand;
        }
    }
    fallback_ink
}

fn mix_with_contrast_both(fg: Rgb, bg_a: Rgb, bg_b: Rgb, start_t: f32, min_contrast: f64) -> Rgb {
    let mut t = start_t.clamp(0.0, 1.0);
    loop {
        let cand = Rgb::mix(fg, bg_a, t);
        if (Rgb::contrast_ratio(cand, bg_a) >= min_contrast
            && Rgb::contrast_ratio(cand, bg_b) >= min_contrast)
            || t >= 1.0
        {
            return cand;
        }
        t = (t + 0.04).min(1.0);
    }
}

fn guarded_surface_mix(toward: Rgb, base: Rgb, ink: Rgb, start_t: f32, min_contrast: f64) -> Rgb {
    let mut t = start_t.clamp(0.0, 1.0);
    loop {
        let cand = Rgb::mix(toward, base, t);
        if Rgb::contrast_ratio(ink, cand) >= min_contrast {
            return cand;
        }
        if t <= 0.0 {
            return base;
        }
        t = (t - 0.02).max(0.0);
    }
}

fn derive_notch_tiles(
    d: &DerivedPalette,
    card: Rgb,
    ink: Rgb,
    control_bg: Rgb,
    on_accent_shell: bool,
) -> ([Rgb; 6], [Rgb; 6]) {
    let dark_card = card.relative_luminance() < 0.5;
    let mut bgs = [card; 6];
    let mut fgs = [ink; 6];

    if !on_accent_shell {
        let tile_bg_t = if dark_card { 0.22 } else { 0.16 };
        let accent_bg_t = if dark_card { 0.24 } else { 0.16 };
        match d.icon_theme {
            crate::IconTheme::Colourful => {
                for i in 0..6 {
                    let raw = d.raw_tiles[i];
                    bgs[i] = raw;
                    fgs[i] = best_ink(raw, d.bg, d.text);
                }
            }
            crate::IconTheme::Tinted => {
                for i in 0..6 {
                    let tile_bg = guarded_surface_mix(d.raw_tiles[i], card, ink, tile_bg_t, 4.5);
                    bgs[i] = tile_bg;
                    fgs[i] = tinted_fg_for_tile(d.raw_tiles[i], tile_bg, ink, 0.92);
                }
            }
            crate::IconTheme::Accent => {
                let tile_bg = guarded_surface_mix(d.accent, card, ink, accent_bg_t, 4.5);
                let tile_fg = tinted_fg_for_tile(d.accent, tile_bg, ink, 0.95);
                bgs = [tile_bg; 6];
                fgs = [tile_fg; 6];
            }
            crate::IconTheme::Mono => {
                let tile_bg = guarded_surface_mix(ink, card, ink, 0.12, 4.5);
                let tile_fg = Rgb::mix_with_contrast(ink, tile_bg, 0.85, 4.5);
                bgs = [tile_bg; 6];
                fgs = [tile_fg; 6];
            }
        }
    } else {
        match d.icon_theme {
            crate::IconTheme::Colourful => {
                for i in 0..6 {
                    let raw = d.raw_tiles[i];
                    if Rgb::contrast_ratio(raw, card) >= 1.35 {
                        bgs[i] = raw;
                        fgs[i] = best_ink(raw, d.bg, d.text);
                    } else {
                        bgs[i] = control_bg;
                        fgs[i] = best_ink(control_bg, ink, d.bg);
                    }
                }
            }
            crate::IconTheme::Tinted => {
                for i in 0..6 {
                    bgs[i] = control_bg;
                    fgs[i] = ensure_contrast(d.raw_tiles[i], control_bg, ink, 4.5);
                }
            }
            crate::IconTheme::Accent | crate::IconTheme::Mono => {
                let tile_fg = Rgb::mix_with_contrast(ink, control_bg, 0.90, 4.5);
                bgs = [control_bg; 6];
                fgs = [tile_fg; 6];
            }
        }
    }

    (bgs, fgs)
}

impl DerivedPalette {
    pub fn derive_notch(&self, variant: crate::NotchColorVariant) -> DerivedNotchPalette {
        match variant {
            crate::NotchColorVariant::Black => {
                let shell = Rgb::new(0x00, 0x00, 0x00);
                let card = Rgb::new(0x18, 0x18, 0x18);
                let control_bg = Rgb::new(0x26, 0x26, 0x26);
                let text = Rgb::new(0xf2, 0xf2, 0xf2);
                let (tiles, tile_fg) = derive_notch_tiles(self, card, text, control_bg, false);
                DerivedNotchPalette {
                    shell,
                    shell_border: None,
                    card,
                    card_hover: Rgb::new(0x24, 0x24, 0x24),
                    subtle_row: Rgb::new(0x12, 0x12, 0x12),
                    subtle_row_hover: Rgb::new(0x1e, 0x1e, 0x1e),
                    row_hover: Rgb::new(0x1c, 0x1c, 0x1c),
                    chip_bg: Rgb::new(0x1a, 0x1a, 0x1a),
                    chip_active_bg: self.warning,
                    chip_active_fg: best_ink(
                        self.warning,
                        Rgb::new(0x00, 0x00, 0x00),
                        Rgb::new(0xff, 0xff, 0xff),
                    ),
                    control_bg,
                    track_inactive_bg: Rgb::new(0x16, 0x16, 0x16),
                    toggle_off_bg: Rgb::new(0x30, 0x30, 0x30),
                    toggle_on_bg: self.warning,
                    toggle_on_knob: text,
                    toggle_off_knob: text,
                    keycap_bg: Rgb::new(0x22, 0x22, 0x22),
                    art_bg: Rgb::new(0x1c, 0x1c, 0x1c),
                    text,
                    text_secondary: Rgb::new(0xbf, 0xbf, 0xbf),
                    text_muted: Rgb::new(0x94, 0x94, 0x94),
                    text_faint: Rgb::new(0x78, 0x78, 0x78),
                    icon: Rgb::new(0xd9, 0xd9, 0xd9),
                    focus_ring: ensure_contrast(self.accent, shell, text, 3.0),
                    slider_fill: Rgb::new(0xe6, 0xe6, 0xe6),
                    progress_fill: Rgb::new(0xbf, 0xbf, 0xbf),
                    caffeinate: ensure_contrast(self.warning, shell, text, 3.0),
                    danger: ensure_contrast(self.danger, shell, text, 3.5),
                    success: ensure_contrast(self.success, shell, text, 3.0),
                    grabber: Rgb::new(0x4d, 0x4d, 0x4d),
                    grabber_hover: Rgb::new(0xa6, 0xa6, 0xa6),
                    tiles,
                    tile_fg,
                }
            }
            crate::NotchColorVariant::Theme => {
                let shell = self.bg;
                let ink = self.text;
                let card = if self.dark {
                    guarded_surface_mix(ink, self.bg, ink, 0.07, 4.5)
                } else {
                    self.surface
                };
                let control_bg = self.border;
                let slider_fill = ensure_contrast(self.accent, control_bg, ink, 3.0);
                let (tiles, tile_fg) = derive_notch_tiles(self, card, ink, control_bg, false);
                DerivedNotchPalette {
                    shell,
                    shell_border: Some(self.border),
                    card,
                    card_hover: self.hover,
                    subtle_row: self.surface,
                    subtle_row_hover: self.hover,
                    row_hover: self.hover,
                    chip_bg: self.badge_bg,
                    chip_active_bg: self.warning,
                    chip_active_fg: best_ink(self.warning, self.bg, ink),
                    control_bg,
                    track_inactive_bg: self.surface,
                    toggle_off_bg: Rgb::mix(ink, self.bg, 0.18),
                    toggle_on_bg: self.warning,
                    toggle_on_knob: best_ink(self.warning, self.bg, Rgb::new(0xff, 0xff, 0xff)),
                    toggle_off_knob: ink,
                    keycap_bg: self.badge_bg,
                    art_bg: self.badge_bg,
                    text: ink,
                    text_secondary: mix_with_contrast_both(ink, card, shell, 0.78, 4.5),
                    text_muted: mix_with_contrast_both(ink, card, shell, 0.62, 4.5),
                    text_faint: mix_with_contrast_both(ink, card, shell, 0.50, 3.5),
                    icon: mix_with_contrast_both(ink, card, shell, 0.85, 4.5),
                    focus_ring: ensure_contrast(self.accent, shell, ink, 3.0),
                    slider_fill,
                    progress_fill: slider_fill,
                    caffeinate: ensure_contrast(self.warning, shell, ink, 3.0),
                    danger: ensure_contrast(self.danger, shell, ink, 3.5),
                    success: ensure_contrast(self.success, shell, ink, 3.0),
                    grabber: Rgb::mix(ink, shell, 0.32),
                    grabber_hover: Rgb::mix(ink, shell, 0.68),
                    tiles,
                    tile_fg,
                }
            }
            crate::NotchColorVariant::Tinted => {
                let (
                    shell,
                    ink,
                    card,
                    card_hover,
                    subtle_row,
                    subtle_row_hover,
                    row_hover,
                    shell_border,
                    chip_bg,
                    control_bg,
                    track_inactive_bg,
                    toggle_off_bg,
                    keycap_bg,
                    art_bg,
                ) = if self.dark {
                    let shell = Rgb::mix(self.accent, self.bg, 0.18);
                    let ink = best_ink(shell, self.text, self.bg);
                    let card = guarded_surface_mix(ink, shell, ink, 0.08, 4.5);
                    let card_hover = guarded_surface_mix(ink, shell, ink, 0.15, 4.5);
                    let subtle_row = guarded_surface_mix(ink, shell, ink, 0.05, 4.5);
                    let chip_bg = guarded_surface_mix(ink, shell, ink, 0.11, 4.5);
                    let control_bg = Rgb::mix(ink, shell, 0.16);
                    let keycap_bg = Rgb::mix(ink, card, 0.10);
                    (
                        shell,
                        ink,
                        card,
                        card_hover,
                        subtle_row,
                        card_hover,
                        card_hover,
                        Some(Rgb::mix(self.accent, shell, 0.38)),
                        chip_bg,
                        control_bg,
                        subtle_row,
                        Rgb::mix(ink, shell, 0.20),
                        keycap_bg,
                        keycap_bg,
                    )
                } else {
                    let shell = Rgb::mix(self.accent, self.bg, 0.14);
                    let ink = best_ink(shell, self.text, self.bg);
                    let card = guarded_surface_mix(self.accent, self.bg, ink, 0.05, 4.5);
                    let card_hover = guarded_surface_mix(self.accent, self.bg, ink, 0.22, 4.5);
                    let subtle_row = guarded_surface_mix(self.accent, self.bg, ink, 0.07, 4.5);
                    let row_hover = guarded_surface_mix(self.accent, self.bg, ink, 0.18, 4.5);
                    let control_bg = Rgb::mix(ink, shell, 0.14);
                    let keycap_bg = Rgb::mix(ink, card, 0.08);
                    (
                        shell,
                        ink,
                        card,
                        card_hover,
                        subtle_row,
                        card_hover,
                        row_hover,
                        Some(Rgb::mix(self.accent, self.bg, 0.34)),
                        card,
                        control_bg,
                        Rgb::mix(ink, shell, 0.06),
                        Rgb::mix(ink, shell, 0.18),
                        keycap_bg,
                        keycap_bg,
                    )
                };
                let slider_fill = ensure_contrast(self.accent, control_bg, ink, 3.0);
                let (tiles, tile_fg) = derive_notch_tiles(self, card, ink, control_bg, false);
                DerivedNotchPalette {
                    shell,
                    shell_border,
                    card,
                    card_hover,
                    subtle_row,
                    subtle_row_hover,
                    row_hover,
                    chip_bg,
                    chip_active_bg: self.warning,
                    chip_active_fg: best_ink(self.warning, self.bg, self.text),
                    control_bg,
                    track_inactive_bg,
                    toggle_off_bg,
                    toggle_on_bg: self.warning,
                    toggle_on_knob: best_ink(self.warning, self.bg, Rgb::new(0xff, 0xff, 0xff)),
                    toggle_off_knob: ink,
                    keycap_bg,
                    art_bg,
                    text: ink,
                    text_secondary: mix_with_contrast_both(ink, card, shell, 0.78, 4.5),
                    text_muted: mix_with_contrast_both(ink, card, shell, 0.62, 4.5),
                    text_faint: mix_with_contrast_both(ink, card, shell, 0.50, 3.5),
                    icon: mix_with_contrast_both(ink, card, shell, 0.85, 4.5),
                    focus_ring: ensure_contrast(self.accent, shell, ink, 3.0),
                    slider_fill,
                    progress_fill: slider_fill,
                    caffeinate: ensure_contrast(self.warning, shell, ink, 3.0),
                    danger: ensure_contrast(self.danger, shell, ink, 3.5),
                    success: ensure_contrast(self.success, shell, ink, 3.0),
                    grabber: Rgb::mix(ink, shell, 0.34),
                    grabber_hover: Rgb::mix(ink, shell, 0.72),
                    tiles,
                    tile_fg,
                }
            }
            crate::NotchColorVariant::Accent => {
                let shell = self.accent;
                let ink = best_ink(shell, self.bg, self.text);
                let ink_is_light = ink.relative_luminance() > shell.relative_luminance();
                let dark_mix = |t: f32| Rgb::mix(Rgb::new(0x00, 0x00, 0x00), shell, t);
                let light_mix = |t: f32| Rgb::mix(Rgb::new(0xff, 0xff, 0xff), shell, t);
                let guard_card = |cand: Rgb| {
                    if Rgb::contrast_ratio(ink, cand) >= 4.5 {
                        cand
                    } else {
                        shell
                    }
                };
                let (card, card_hover, subtle_row, control_bg) = if ink_is_light {
                    (
                        guard_card(dark_mix(0.14)),
                        guard_card(dark_mix(0.22)),
                        guard_card(dark_mix(0.09)),
                        guard_card(dark_mix(0.24)),
                    )
                } else if shell.relative_luminance() > 0.55 {
                    (
                        guarded_surface_mix(ink, shell, ink, 0.10, 4.5),
                        guarded_surface_mix(ink, shell, ink, 0.17, 4.5),
                        guarded_surface_mix(ink, shell, ink, 0.07, 4.5),
                        guarded_surface_mix(ink, shell, ink, 0.20, 4.5),
                    )
                } else {
                    (
                        guard_card(light_mix(0.14)),
                        guard_card(light_mix(0.22)),
                        guard_card(light_mix(0.09)),
                        guard_card(light_mix(0.24)),
                    )
                };
                let (tiles, tile_fg) = derive_notch_tiles(self, card, ink, control_bg, true);
                DerivedNotchPalette {
                    shell,
                    shell_border: Some(Rgb::mix(ink, shell, 0.22)),
                    card,
                    card_hover,
                    subtle_row,
                    subtle_row_hover: card_hover,
                    row_hover: card_hover,
                    chip_bg: card,
                    chip_active_bg: ink,
                    chip_active_fg: shell,
                    control_bg,
                    track_inactive_bg: subtle_row,
                    toggle_off_bg: control_bg,
                    toggle_on_bg: ink,
                    toggle_on_knob: shell,
                    toggle_off_knob: ink,
                    keycap_bg: control_bg,
                    art_bg: control_bg,
                    text: ink,
                    text_secondary: mix_with_contrast_both(ink, card, shell, 0.78, 4.5),
                    text_muted: mix_with_contrast_both(ink, card, shell, 0.62, 4.5),
                    text_faint: mix_with_contrast_both(ink, card, shell, 0.50, 3.5),
                    icon: mix_with_contrast_both(ink, card, shell, 0.85, 4.5),
                    focus_ring: ink,
                    slider_fill: ink,
                    progress_fill: ink,
                    caffeinate: ensure_contrast(self.warning, shell, ink, 3.5),
                    danger: ensure_contrast(self.danger, shell, ink, 3.5),
                    success: ensure_contrast(self.success, shell, ink, 3.5),
                    grabber: Rgb::mix(ink, shell, 0.40),
                    grabber_hover: Rgb::mix(ink, shell, 0.78),
                    tiles,
                    tile_fg,
                }
            }
        }
    }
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

    #[test]
    fn notch_color_variants_meet_contrast_across_themes_and_accents() {
        let graphite_conf = "\
palette = 1=#ff6b6b
palette = 2=#5bd69a
palette = 3=#f2c94c
palette = 4=#7aa2ff
palette = 5=#c29bff
palette = 6=#6fd3e0
background = #1e1e21
foreground = #ededef
selection-background = #3a3a3e
";
        let light_conf = "\
palette = 1=#d9363e
palette = 2=#2f9e5b
palette = 3=#b7791f
palette = 4=#2f6fd6
palette = 5=#8e5bd6
palette = 6=#1c8fa0
background = #f4f4f5
foreground = #1d1d20
selection-background = #c9d6ee
";
        let night_city_conf = "\
palette = 1=#ff2a6d
palette = 2=#05ffa1
palette = 3=#fcee0a
palette = 4=#00e5ff
palette = 5=#d300c5
palette = 6=#7b61ff
background = #0a0a12
foreground = #e6e8f5
selection-background = #2b1640
";
        let themes = [
            ("TokyoNight", GhosttyTheme::parse(TOKYO_NIGHT_CONF)),
            ("Adventure", GhosttyTheme::parse(ADVENTURE_CONF)),
            ("Graphite", GhosttyTheme::parse(graphite_conf)),
            ("Light", GhosttyTheme::parse(light_conf)),
            ("NightCity", GhosttyTheme::parse(night_city_conf)),
        ];

        for (name, theme) in &themes {
            for slot in 1..=6 {
                for icon_theme in crate::IconTheme::ALL {
                    let d = theme.derive_with_icons(slot, icon_theme);
                    let mut shells = Vec::new();
                    for variant in crate::NotchColorVariant::ALL {
                        let np = d.derive_notch(variant);
                        shells.push(np.shell);

                        for (label, fg, bg, min) in [
                            ("text/shell", np.text, np.shell, 4.5),
                            ("text/card", np.text, np.card, 4.5),
                            ("text/card_hover", np.text, np.card_hover, 4.5),
                            ("text/subtle_row", np.text, np.subtle_row, 4.5),
                            ("text_sec/card", np.text_secondary, np.card, 4.5),
                            ("text_sec/shell", np.text_secondary, np.shell, 4.5),
                            ("text_muted/card", np.text_muted, np.card, 4.5),
                            ("text_muted/shell", np.text_muted, np.shell, 4.5),
                            ("text_faint/card", np.text_faint, np.card, 3.5),
                            ("text_faint/shell", np.text_faint, np.shell, 3.5),
                            ("icon/card", np.icon, np.card, 4.5),
                            ("icon/shell", np.icon, np.shell, 4.5),
                            ("chip_active", np.chip_active_fg, np.chip_active_bg, 4.5),
                            ("caffeinate/shell", np.caffeinate, np.shell, 3.0),
                            ("danger/shell", np.danger, np.shell, 3.5),
                            ("success/shell", np.success, np.shell, 3.0),
                            ("focus/shell", np.focus_ring, np.shell, 3.0),
                            ("slider/ctrl", np.slider_fill, np.control_bg, 3.0),
                        ] {
                            let ratio = Rgb::contrast_ratio(fg, bg);
                            assert!(
                                ratio >= min,
                                "{name} slot={slot} icon={icon_theme:?} variant={variant:?} {label}: \
                                 fg={} bg={} ratio={ratio:.2} < {min}",
                                fg.to_hex(),
                                bg.to_hex(),
                            );
                        }

                        for i in 0..6 {
                            let ratio = Rgb::contrast_ratio(np.tile_fg[i], np.tiles[i]);
                            assert!(
                                ratio >= 4.5,
                                "{name} slot={slot} icon={icon_theme:?} variant={variant:?} tile[{i}]: \
                                 fg={} bg={} ratio={ratio:.2} < 4.5",
                                np.tile_fg[i].to_hex(),
                                np.tiles[i].to_hex(),
                            );
                        }
                    }

                    // All 4 variants should yield distinct shell colours for every theme & slot.
                    for i in 0..shells.len() {
                        for j in (i + 1)..shells.len() {
                            assert_ne!(
                                shells[i], shells[j],
                                "{name} slot={slot}: duplicate shell colour between variants {i} and {j}"
                            );
                        }
                    }
                }
            }
        }
    }
}
