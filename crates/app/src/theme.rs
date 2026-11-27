use launch_core::ThemePreset;
use rune::color::{oklch, oklcha};
use rune::{Color, El, LineCap, Shape, el};

/// Calibrated semantic color palette for Launch's Blueprint design system.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub preset: ThemePreset,
    pub dark: bool,
    pub bg: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub border: Color,
    pub border_strong: Color,
    pub separator: Color,
    pub grid_minor: Color,
    pub grid_major: Color,
    pub text: Color,
    pub text_muted: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub accent_fill: Color,
    pub accent_border: Color,
    pub badge_bg: Color,
    pub badge_fg: Color,
    pub today_bg: Color,
    pub hover: Color,
}

/// Resolves a `ThemePreset` and current OS dark-mode flag into a calibrated `Palette`.
pub fn palette(preset: ThemePreset, system_dark: bool) -> Palette {
    let resolved = match preset {
        ThemePreset::System => {
            if system_dark {
                ThemePreset::Blueprint
            } else {
                ThemePreset::Vellum
            }
        }
        other => other,
    };

    let mut p = match resolved {
        ThemePreset::Blueprint | ThemePreset::System => blueprint_dark(),
        ThemePreset::Vellum => vellum_light(),
        ThemePreset::Graphite => graphite_dark(),
        ThemePreset::Paper => paper_light(),
    };
    p.preset = preset;
    p
}

/// Returns preview `(background, accent)` swatch colors for rendering a preset chip.
pub fn swatch_colors(preset: ThemePreset, system_dark: bool) -> (Color, Color) {
    let p = palette(preset, system_dark);
    (p.bg, p.accent)
}

/// Builds an inert full-bleed blueprint grid overlay with 24pt minor lines, 96pt major lines,
/// and subtle corner registration ticks.
pub fn blueprint_backdrop(width: f32, height: f32, p: &Palette) -> El {
    let mut shape = Shape::new();
    let minor = 24.0;
    let major = 96.0;

    let mut x = minor;
    while x < width {
        let is_major = (x % major).abs() < 0.1;
        let color = if is_major { p.grid_major } else { p.grid_minor };
        shape = shape.line([x, 0.0], [x, height], 1.0, LineCap::Butt, color);
        x += minor;
    }

    let mut y = minor;
    while y < height {
        let is_major = (y % major).abs() < 0.1;
        let color = if is_major { p.grid_major } else { p.grid_minor };
        shape = shape.line([0.0, y], [width, y], 1.0, LineCap::Butt, color);
        y += minor;
    }

    // Corner drafting registration L-marks inside the rounded panel border.
    let inset = 8.0;
    let arm = 6.0;
    let tick = p.grid_major;
    shape = shape
        .line(
            [inset, inset],
            [inset + arm, inset],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [inset, inset],
            [inset, inset + arm],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [width - inset - arm, inset],
            [width - inset, inset],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [width - inset, inset],
            [width - inset, inset + arm],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [inset, height - inset],
            [inset + arm, height - inset],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [inset, height - inset - arm],
            [inset, height - inset],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [width - inset - arm, height - inset],
            [width - inset, height - inset],
            1.0,
            LineCap::Butt,
            tick,
        )
        .line(
            [width - inset, height - inset - arm],
            [width - inset, height - inset],
            1.0,
            LineCap::Butt,
            tick,
        );

    el().key("blueprint-grid")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .inert()
        .shape(shape)
}

fn blueprint_dark() -> Palette {
    Palette {
        preset: ThemePreset::Blueprint,
        dark: true,
        bg: oklch(0.215, 0.048, 250.0),
        surface: oklch(0.252, 0.044, 250.0),
        surface_alt: oklcha(0.68, 0.08, 240.0, 0.14),
        border: oklcha(0.76, 0.075, 232.0, 0.24),
        border_strong: oklcha(0.78, 0.12, 226.0, 0.55),
        separator: oklcha(0.76, 0.08, 232.0, 0.22),
        grid_minor: oklcha(0.75, 0.09, 230.0, 0.075),
        grid_major: oklcha(0.78, 0.10, 228.0, 0.16),
        text: oklch(0.955, 0.014, 235.0),
        text_muted: oklch(0.76, 0.045, 235.0),
        text_faint: oklch(0.56, 0.035, 238.0),
        accent: oklch(0.77, 0.14, 218.0),
        accent_text: oklch(0.85, 0.12, 216.0),
        accent_fill: oklcha(0.74, 0.135, 220.0, 0.16),
        accent_border: oklcha(0.78, 0.145, 218.0, 0.85),
        badge_bg: oklcha(0.74, 0.135, 220.0, 0.22),
        badge_fg: oklch(0.90, 0.10, 215.0),
        today_bg: oklcha(0.75, 0.09, 230.0, 0.20),
        hover: oklcha(0.78, 0.09, 228.0, 0.085),
    }
}

fn vellum_light() -> Palette {
    Palette {
        preset: ThemePreset::Vellum,
        dark: false,
        bg: oklch(0.968, 0.012, 236.0),
        surface: oklch(0.992, 0.005, 236.0),
        surface_alt: oklcha(0.50, 0.08, 244.0, 0.09),
        border: oklcha(0.45, 0.085, 245.0, 0.22),
        border_strong: oklcha(0.44, 0.14, 248.0, 0.50),
        separator: oklcha(0.46, 0.09, 245.0, 0.20),
        grid_minor: oklcha(0.48, 0.10, 244.0, 0.07),
        grid_major: oklcha(0.45, 0.11, 246.0, 0.15),
        text: oklch(0.22, 0.045, 250.0),
        text_muted: oklch(0.46, 0.045, 246.0),
        text_faint: oklch(0.66, 0.03, 245.0),
        accent: oklch(0.49, 0.165, 252.0),
        accent_text: oklch(0.42, 0.165, 252.0),
        accent_fill: oklcha(0.52, 0.155, 250.0, 0.11),
        accent_border: oklcha(0.48, 0.165, 252.0, 0.85),
        badge_bg: oklcha(0.52, 0.15, 250.0, 0.14),
        badge_fg: oklch(0.39, 0.16, 252.0),
        today_bg: oklcha(0.52, 0.12, 248.0, 0.13),
        hover: oklcha(0.45, 0.09, 246.0, 0.065),
    }
}

fn graphite_dark() -> Palette {
    Palette {
        preset: ThemePreset::Graphite,
        dark: true,
        bg: oklch(0.19, 0.005, 260.0),
        surface: oklch(0.236, 0.006, 260.0),
        surface_alt: oklcha(0.86, 0.005, 260.0, 0.11),
        border: oklcha(0.88, 0.005, 260.0, 0.17),
        border_strong: oklcha(0.88, 0.02, 250.0, 0.45),
        separator: oklcha(0.90, 0.005, 260.0, 0.15),
        grid_minor: oklcha(0.92, 0.004, 260.0, 0.055),
        grid_major: oklcha(0.92, 0.006, 260.0, 0.115),
        text: oklch(0.95, 0.004, 260.0),
        text_muted: oklch(0.71, 0.008, 260.0),
        text_faint: oklch(0.52, 0.008, 260.0),
        accent: oklch(0.78, 0.095, 232.0),
        accent_text: oklch(0.85, 0.09, 230.0),
        accent_fill: oklcha(0.78, 0.075, 235.0, 0.14),
        accent_border: oklcha(0.82, 0.09, 232.0, 0.78),
        badge_bg: oklcha(0.80, 0.075, 235.0, 0.18),
        badge_fg: oklch(0.90, 0.065, 230.0),
        today_bg: oklcha(0.85, 0.02, 250.0, 0.15),
        hover: oklcha(0.92, 0.005, 260.0, 0.065),
    }
}

fn paper_light() -> Palette {
    Palette {
        preset: ThemePreset::Paper,
        dark: false,
        bg: oklch(0.962, 0.011, 88.0),
        surface: oklch(0.988, 0.006, 88.0),
        surface_alt: oklcha(0.30, 0.015, 70.0, 0.08),
        border: oklcha(0.32, 0.015, 70.0, 0.19),
        border_strong: oklcha(0.32, 0.02, 65.0, 0.42),
        separator: oklcha(0.32, 0.015, 70.0, 0.17),
        grid_minor: oklcha(0.45, 0.02, 75.0, 0.065),
        grid_major: oklcha(0.42, 0.025, 75.0, 0.13),
        text: oklch(0.21, 0.012, 65.0),
        text_muted: oklch(0.47, 0.015, 70.0),
        text_faint: oklch(0.65, 0.012, 75.0),
        accent: oklch(0.50, 0.145, 38.0),
        accent_text: oklch(0.42, 0.145, 38.0),
        accent_fill: oklcha(0.52, 0.13, 38.0, 0.11),
        accent_border: oklcha(0.49, 0.145, 38.0, 0.80),
        badge_bg: oklcha(0.52, 0.13, 38.0, 0.14),
        badge_fg: oklch(0.40, 0.14, 38.0),
        today_bg: oklcha(0.52, 0.09, 45.0, 0.13),
        hover: oklcha(0.30, 0.015, 70.0, 0.06),
    }
}
