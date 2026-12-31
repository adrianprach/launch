//! Settings → Notch: the virtual notch's visibility, displays, panel trigger and hotkey,
//! and which events it shows.

use launch_core::{
    NotchAlignment, NotchColorVariant, NotchDisplays, NotchOpenOn, NotchPosition, NotchSettings,
    NotchTile, NotchWidget, NotchWithoutNotch,
};
use rune::{Color, El, TextStyle, Tx, el, row, text};

use super::{
    SettingsState, group, persist_settings_prefs, segmented_control, setting_row, settings_card,
    toggle_switch,
};
use crate::shortcut_ui::render_shortcut_recorder_hug;
use crate::theme::{Palette, rgb_to_color};

pub(super) const KEYWORDS: &[&str] = &[
    "notch",
    "volume",
    "sound",
    "brightness",
    "betterdisplay",
    "island",
    "status",
    "caffeinate",
    "toast",
    "pill",
    "displays",
    "side",
    "taskbar",
    "edge",
    "left",
    "right",
    "bottom",
    "position",
    "alignment",
    "widgets",
    "tiles",
    "panel",
    "reorder",
    "last copied",
    "quick launch",
    "music",
    "spotify",
    "now playing",
    "player",
    "color",
    "colour",
    "variant",
    "style",
    "tint",
    "tinted",
    "theme",
    "appearance",
    "waybar",
    "bar",
    "tray",
    "hyprland",
    "hyprsunset",
    "night light",
    "gamma",
    "keyboard layout",
];

/// Linux: the panel drops down under the bar, opened by `launch --panel`. Hover and the
/// built-in/all-displays choice don't apply (it opens on the focused monitor), and the hotkey
/// is a compositor binding rather than a recorded shortcut.
const LINUX: bool = cfg!(target_os = "linux");
const WINDOWS: bool = cfg!(target_os = "windows");

/// A Waybar module that opens the panel (`~/.config/waybar/config.jsonc`).
fn waybar_module(launch: &str) -> String {
    let command = serde_json::Value::from(format!("{launch} --panel"));
    format!(
        r#""custom/launch": {{
  "format": "󰀻",
  "tooltip-format": "Launch",
  "on-click": {command}
}}"#
    )
}

/// A Hyprland (Lua config) binding for the panel.
fn hyprland_panel_bind(launch: &str) -> String {
    let command = serde_json::Value::from(format!("{launch} --panel"));
    format!(r#"hl.bind("ALT + SHIFT + P", hl.dsp.exec_cmd({command}))"#)
}

/// How a bar or key binding should start this Launch.
fn launch_command() -> String {
    #[cfg(target_os = "linux")]
    {
        crate::hyprland::launch_command()
    }
    #[cfg(not(target_os = "linux"))]
    {
        "launch".to_owned()
    }
}

#[cfg(target_os = "linux")]
pub(super) const ROW_LABELS: &[&str] = &[
    "Show notch panel",
    "Colour variant",
    "Position",
    "Edge alignment",
    "Open from your bar",
    "Key binding",
    "Caffeinate",
    "Copy confirmations",
    "Snippet expansions",
    "Caffeinate controls",
    "Now playing",
    "Sound and brightness",
    "Quick launch tiles",
    "Last copied",
    "Clipboard tile",
    "Snippets tile",
    "Notes tile",
    "Quicklinks tile",
    "At rest",
    "Software brightness (hyprsunset)",
];

#[cfg(target_os = "windows")]
pub(super) const ROW_LABELS: &[&str] = &[
    "Show virtual notch",
    "Colour variant",
    "Position",
    "Edge alignment",
    "Open panel on",
    "Panel hotkey",
    "Caffeinate",
    "Copy confirmations",
    "Snippet expansions",
    "Caffeinate controls",
    "Now playing",
    "Sound and brightness",
    "Quick launch tiles",
    "Last copied",
    "Clipboard tile",
    "Snippets tile",
    "Notes tile",
    "Quicklinks tile",
];

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) const ROW_LABELS: &[&str] = &[
    "Show virtual notch",
    "Colour variant",
    "Show on",
    "Position",
    "Edge alignment",
    "Open panel on",
    "Panel hotkey",
    "Caffeinate",
    "Copy confirmations",
    "Snippet expansions",
    "Caffeinate controls",
    "Now playing",
    "Sound and brightness",
    "Quick launch tiles",
    "Last copied",
    "Clipboard tile",
    "Snippets tile",
    "Notes tile",
    "Quicklinks tile",
    "Displays without a notch",
];

/// Applies a change to the notch prefs: persists them and pushes them to the live overlays.
pub(super) fn update_notch(st: &mut SettingsState, f: impl FnOnce(&mut NotchSettings)) {
    f(&mut st.prefs.notch);
    persist_settings_prefs(st);
    st.notch.set_settings(st.prefs.notch.clone());
    let notch = st.prefs.notch.clone();
    st.launcher.update(move |l, _| l.prefs.notch = notch);
}

pub(super) fn render_notch_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    if !rune::is_headless() && !crate::notch_host::supported() {
        let row = setting_row(
            "Not available on GNOME",
            Some(
                "The notch panel needs a desktop that lets apps place panels on screen \
                 (layer-shell: Hyprland, KDE Plasma, Sway …). GNOME doesn't offer it."
                    .to_owned(),
            ),
            el(),
            true,
            p,
        );
        return vec![group(
            "Notch",
            settings_card("notch-unavailable-card", vec![row], p),
            p,
        )];
    }
    let n = &s.prefs.notch;
    let on = n.enabled;

    let pos_idx = match n.position {
        NotchPosition::Top => 0,
        NotchPosition::Left => 1,
        NotchPosition::Right => 2,
        NotchPosition::Bottom => 3,
    };
    let pos_hint = match n.position {
        NotchPosition::Top if LINUX => "Under your bar — drops down",
        NotchPosition::Left if LINUX => "Left edge — opens to the right",
        NotchPosition::Right if LINUX => "Right edge — opens to the left",
        NotchPosition::Bottom if LINUX => "Bottom edge — opens upward",
        NotchPosition::Top => "Camera notch or top edge — expands downward",
        NotchPosition::Left => "Left side taskbar — hovers open to the right",
        NotchPosition::Right => "Right side taskbar — hovers open to the left",
        NotchPosition::Bottom => "Bottom edge dock — hovers open upward",
    };
    let align_idx = match n.alignment {
        NotchAlignment::Start => 0,
        NotchAlignment::Center => 1,
        NotchAlignment::End => 2,
    };
    let align_labels = match n.position {
        NotchPosition::Left | NotchPosition::Right => ["Upper", "Centre", "Lower"],
        NotchPosition::Top | NotchPosition::Bottom => ["Left", "Centre", "Right"],
    };
    let color_hint = match n.color_variant {
        NotchColorVariant::Black => "Pure black — blends into the hardware camera notch",
        NotchColorVariant::Theme => "Matches your active theme's background and surfaces",
        NotchColorVariant::Tinted => "Active theme softly washed with your accent colour",
        NotchColorVariant::Accent => "Bold shell in your active theme's accent colour",
    };

    let mut main_rows = vec![
        setting_row(
            if LINUX {
                "Show notch panel"
            } else {
                "Show virtual notch"
            },
            Some(
                if LINUX {
                    "A drop-down panel under your bar, opened from a bar button, the tray \
                         icon or a key binding"
                } else if WINDOWS {
                    "A top-edge status island on your primary display"
                } else {
                    "Live status beside the camera, or docked at a screen edge"
                }
                .to_owned(),
            ),
            toggle_switch(
                "toggle-notch",
                if LINUX {
                    "Show notch panel"
                } else {
                    "Show virtual notch"
                },
                on,
                true,
                p,
                |st, _| {
                    update_notch(st, |n| n.enabled = !n.enabled);
                },
            ),
            true,
            p,
        ),
        setting_row(
            "Colour variant",
            Some(color_hint.to_owned()),
            color_variant_control(n.color_variant, on, p),
            on,
            p,
        ),
    ];
    if !LINUX && !WINDOWS {
        main_rows.push(setting_row(
            "Show on",
            Some("Built-in display only, or every connected display".to_owned()),
            segmented_control(
                "notch-displays",
                &["Built-in display", "All displays"],
                usize::from(n.displays == NotchDisplays::All),
                on,
                p,
                |st, idx, _| {
                    update_notch(st, |n| {
                        n.displays = if idx == 1 {
                            NotchDisplays::All
                        } else {
                            NotchDisplays::BuiltIn
                        };
                    });
                },
            ),
            on,
            p,
        ));
    }
    main_rows.push(setting_row(
        "Position",
        Some(pos_hint.to_owned()),
        segmented_control(
            "notch-position",
            &["Top", "Left", "Right", "Bottom"],
            pos_idx,
            on,
            p,
            |st, idx, _| {
                update_notch(st, |n| {
                    n.position = match idx {
                        1 => NotchPosition::Left,
                        2 => NotchPosition::Right,
                        3 => NotchPosition::Bottom,
                        _ => NotchPosition::Top,
                    };
                });
            },
        ),
        on,
        p,
    ));
    main_rows.push(setting_row(
        "Edge alignment",
        Some(
            if LINUX {
                "Where along the edge it opens"
            } else if WINDOWS {
                "Position along the screen edge (top island stays centred)"
            } else {
                "Position along the screen edge (hardware notch always stays centred)"
            }
            .to_owned(),
        ),
        segmented_control(
            "notch-alignment",
            &align_labels,
            align_idx,
            on,
            p,
            |st, idx, _| {
                update_notch(st, |n| {
                    n.alignment = match idx {
                        0 => NotchAlignment::Start,
                        2 => NotchAlignment::End,
                        _ => NotchAlignment::Center,
                    };
                });
            },
        ),
        on,
        p,
    ));
    if LINUX {
        let launch = launch_command();
        let module = waybar_module(&launch);
        let bind = hyprland_panel_bind(&launch);
        main_rows.push(setting_row(
            "Open from your bar",
            Some(
                "Run `launch --panel` from a bar button; the tray icon opens it too. Copies a \
                 Waybar module for ~/.config/waybar/config.jsonc"
                    .to_owned(),
            ),
            super::small_button(
                "notch-copy-waybar",
                "Copy Waybar module",
                p,
                move |_, tx| {
                    tx.copy(module.clone());
                },
            ),
            true,
            p,
        ));
        main_rows.push(setting_row(
            "Key binding",
            Some(format!("Hyprland: {bind}")),
            super::small_button("notch-copy-bind", "Copy", p, move |_, tx| {
                tx.copy(bind.clone());
            }),
            true,
            p,
        ));
    } else {
        main_rows.push(setting_row(
            "Open panel on",
            Some("Hover waits 300 ms before opening; click always works".to_owned()),
            segmented_control(
                "notch-open-on",
                &["Hover", "Click"],
                usize::from(n.open_on == NotchOpenOn::Click),
                on,
                p,
                |st, idx, _| {
                    update_notch(st, |n| {
                        n.open_on = if idx == 1 {
                            NotchOpenOn::Click
                        } else {
                            NotchOpenOn::Hover
                        };
                    });
                },
            ),
            on,
            p,
        ));
        main_rows.push(setting_row(
            "Panel hotkey",
            Some(
                if WINDOWS {
                    "Toggles the panel without taking focus from your current window"
                } else {
                    "Opens the panel with keyboard focus"
                }
                .to_owned(),
            ),
            render_shortcut_recorder_hug(
                "shortcut-notch",
                "Notch panel hotkey",
                &s.notch_recorder,
                p,
                |st: &mut SettingsState| &mut st.notch_recorder,
                |st: &mut SettingsState, next, _tx| {
                    if let Some(sc) = next {
                        super::check_shortcut_collision(st, super::ShortcutSlot::Notch, sc)?;
                    }
                    st.notch.rebind_shortcut(&st.launcher, next)?;
                    let canonical = next.map(ToString::to_string).unwrap_or_default();
                    update_notch(st, |n| n.shortcut = canonical);
                    Ok(())
                },
            ),
            on,
            p,
        ));
    }
    let main_card = settings_card("notch-main-card", main_rows, p);

    let shows_card = settings_card(
        "notch-shows-card",
        vec![
            setting_row(
                "Caffeinate",
                Some(
                    if LINUX {
                        "Cup and time left while sleep is blocked"
                    } else if WINDOWS {
                        "Cup and time left while Windows is kept awake"
                    } else {
                        "Cup and time left while your Mac is kept awake"
                    }
                    .to_owned(),
                ),
                toggle_switch(
                    "toggle-notch-caffeinate",
                    "Show Caffeinate",
                    n.show_caffeinate,
                    on,
                    p,
                    |st, _| update_notch(st, |n| n.show_caffeinate = !n.show_caffeinate),
                ),
                on,
                p,
            ),
            setting_row(
                "Copy confirmations",
                Some("A short “Copied” toast when the clipboard changes".to_owned()),
                toggle_switch(
                    "toggle-notch-copies",
                    "Show copy confirmations",
                    n.show_copies,
                    on,
                    p,
                    |st, _| update_notch(st, |n| n.show_copies = !n.show_copies),
                ),
                on,
                p,
            ),
            setting_row(
                "Snippet expansions",
                Some("A toast naming the keyword after it expands".to_owned()),
                toggle_switch(
                    "toggle-notch-snippets",
                    "Show snippet expansions",
                    n.show_snippets,
                    on,
                    p,
                    |st, _| update_notch(st, |n| n.show_snippets = !n.show_snippets),
                ),
                on,
                p,
            ),
        ],
        p,
    );

    let mut groups = vec![
        group("Virtual notch", main_card, p),
        group("What it shows", shows_card, p),
        group("Panel widgets", widgets_card(n, on, p), p),
        group("Quick launch tiles", tiles_card(n, on, p), p),
    ];
    if !WINDOWS {
        let without_idx = match n.without_notch {
            NotchWithoutNotch::EdgeBar => 0,
            NotchWithoutNotch::FloatingPill => 1,
            NotchWithoutNotch::Hide => 2,
        };
        let (without_label, without_hint, without_options) = if LINUX {
            (
                "At rest",
                "Panel only shows nothing until you open it; Status pill also shows Caffeinate \
                 and copies; Edge tab stays visible",
                ["Edge tab", "Status pill", "Panel only"],
            )
        } else {
            (
                "Displays without a notch",
                "Edge tab stays at the edge to reveal on hover; Floating pill shows only while active",
                ["Edge tab", "Floating pill", "Hide"],
            )
        };
        let mut display_rows = vec![setting_row(
            without_label,
            Some(without_hint.to_owned()),
            segmented_control(
                "notch-without",
                &without_options,
                without_idx,
                on,
                p,
                |st, idx, _| {
                    update_notch(st, |n| {
                        n.without_notch = match idx {
                            0 => NotchWithoutNotch::EdgeBar,
                            2 => NotchWithoutNotch::Hide,
                            _ => NotchWithoutNotch::FloatingPill,
                        };
                    });
                },
            ),
            on,
            p,
        )];
        if LINUX {
            display_rows.push(setting_row(
                "Software brightness (hyprsunset)",
                Some(
                    "Fall back to hyprsunset gamma when there is no laptop backlight (external \
                     monitors, VMs). Lowers colour accuracy."
                        .to_owned(),
                ),
                toggle_switch(
                    "toggle-notch-hyprsunset-brightness",
                    "Software brightness (hyprsunset)",
                    n.hyprsunset_brightness,
                    on,
                    p,
                    |st, _| {
                        update_notch(st, |n| {
                            n.hyprsunset_brightness = !n.hyprsunset_brightness;
                        });
                    },
                ),
                on,
                p,
            ));
        }
        let displays_card = settings_card("notch-displays-card", display_rows, p);
        groups.push(group(
            if LINUX { "Appearance" } else { "Displays" },
            displays_card,
            p,
        ));
    }
    groups
}

fn widget_hint(widget: NotchWidget) -> &'static str {
    match widget {
        NotchWidget::Caffeinate => "Keep-awake switch, durations and Display on",
        NotchWidget::NowPlaying if WINDOWS => {
            "Current media from Windows media sessions, with previous, play/pause and next"
        }
        NotchWidget::NowPlaying => {
            "What Music or Spotify is playing, with previous, play/pause and next"
        }
        NotchWidget::Schedule => "Upcoming Calendar events; opens My Schedule",
        NotchWidget::Sound if LINUX => {
            "Volume and mute (PipeWire or PulseAudio); screen brightness and night light (hyprsunset)"
        }
        NotchWidget::Sound if WINDOWS => {
            "Default output volume and mute; primary display brightness (DDC/CI or laptop panel)"
        }
        NotchWidget::Sound => "Volume and mute; display brightness needs BetterDisplay running",
        NotchWidget::QuickLaunch => "Open Clipboard, Snippets, Notes or Quicklinks",
        NotchWidget::LastCopied => "Your newest clipboard item, pasted on click",
    }
}

fn widget_key(widget: NotchWidget) -> &'static str {
    match widget {
        NotchWidget::Caffeinate => "caffeinate",
        NotchWidget::NowPlaying => "now-playing",
        NotchWidget::Schedule => "schedule",
        NotchWidget::Sound => "sound",
        NotchWidget::QuickLaunch => "quick-launch",
        NotchWidget::LastCopied => "last-copied",
    }
}

fn tile_name(tile: NotchTile) -> (&'static str, &'static str) {
    match tile {
        NotchTile::Clipboard => ("Clipboard tile", "clipboard"),
        NotchTile::Snippets => ("Snippets tile", "snippets"),
        NotchTile::Notes => ("Notes tile", "notes"),
        NotchTile::Quicklinks => ("Quicklinks tile", "quicklinks"),
    }
}

/// The panel's sections in order: a switch each, and arrows to move them up or down.
fn widgets_card(n: &NotchSettings, on: bool, p: &Palette) -> El {
    let mut list = n.widget_list();
    // My Schedule reads the macOS calendar.
    if !cfg!(target_os = "macos") {
        list.retain(|e| e.item != NotchWidget::Schedule);
    }
    let last = list.len().saturating_sub(1);
    let rows = list
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let widget = entry.item;
            let key = widget_key(widget);
            let name = widget.label();
            let controls = reorder_controls(
                key,
                name,
                entry.shown,
                on,
                (i > 0, i < last),
                ("Move up", "Move down"),
                p,
                move |st, by| {
                    update_notch(st, |n| {
                        n.move_widget(widget, by);
                    })
                },
                move |st| update_notch(st, |n| n.set_widget_shown(widget, !n.shows(widget))),
            );
            setting_row(name, Some(widget_hint(widget).to_owned()), controls, on, p)
        })
        .collect();
    settings_card("notch-widgets-card", rows, p)
}

/// The quick-launch tiles in order, left to right.
fn tiles_card(n: &NotchSettings, on: bool, p: &Palette) -> El {
    let enabled = on && n.shows(NotchWidget::QuickLaunch);
    let list = n.tile_list();
    let last = list.len().saturating_sub(1);
    let rows = list
        .iter()
        .enumerate()
        .map(|(i, entry)| {
            let tile = entry.item;
            let (name, key) = tile_name(tile);
            let controls = reorder_controls(
                key,
                name,
                entry.shown,
                enabled,
                (i > 0, i < last),
                ("Move left", "Move right"),
                p,
                move |st, by| {
                    update_notch(st, |n| {
                        n.move_tile(tile, by);
                    })
                },
                move |st| {
                    update_notch(st, |n| {
                        let shown = n.panel_tiles().contains(&tile);
                        n.set_tile_shown(tile, !shown);
                    })
                },
            );
            let hint = if i == 0 {
                Some("Tiles run left to right; in a side drawer, two per row".to_owned())
            } else {
                None
            };
            setting_row(name, hint, controls, enabled, p)
        })
        .collect();
    settings_card("notch-tiles-card", rows, p)
}

/// "↑ ↓" (or "← →") buttons and a show/hide switch for one list entry.
#[expect(clippy::too_many_arguments)]
fn reorder_controls(
    key: &'static str,
    name: &'static str,
    shown: bool,
    enabled: bool,
    (can_up, can_down): (bool, bool),
    (up_label, down_label): (&'static str, &'static str),
    p: &Palette,
    on_move: impl Fn(&mut SettingsState, i32) + Clone + 'static,
    on_toggle: impl Fn(&mut SettingsState) + 'static,
) -> El {
    let arrows = if up_label == "Move up" {
        ("↑", "↓")
    } else {
        ("←", "→")
    };
    let up_move = on_move.clone();
    row()
        .gap(6.0)
        .center_y()
        .child(arrow_button(
            format!("notch-{key}-up"),
            format!("{up_label}: {name}"),
            arrows.0,
            enabled && can_up,
            p,
            move |st, _| up_move(st, -1),
        ))
        .child(arrow_button(
            format!("notch-{key}-down"),
            format!("{down_label}: {name}"),
            arrows.1,
            enabled && can_down,
            p,
            move |st, _| on_move(st, 1),
        ))
        .child(el_gap())
        .child(toggle_switch(
            format!("toggle-notch-{key}"),
            format!("Show {name}"),
            shown,
            enabled,
            p,
            move |st, _| on_toggle(st),
        ))
}

fn el_gap() -> El {
    rune::el().w(4.0)
}

/// A small square arrow button; disabled ones stay in place, faded, so rows line up.
fn arrow_button(
    key: String,
    a11y_label: String,
    arrow: &'static str,
    enabled: bool,
    p: &Palette,
    on_press: impl Fn(&mut SettingsState, &mut Tx) + 'static,
) -> El {
    let btn = row()
        .key(key)
        .role("button")
        .label(a11y_label)
        .focusable(enabled)
        .disabled(!enabled)
        .size(24.0, 24.0)
        .center()
        .radius(6.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(
            text(arrow)
                .font(TextStyle::new(12.5, 600.0))
                .color(if enabled { p.text } else { p.text_muted }),
        );
    if enabled {
        btn.hover(p.hover)
            .on_press_tx(move |st: &mut SettingsState, tx| {
                st.ui.open_dropdown = None;
                on_press(st, tx);
            })
    } else {
        btn.dim(0.45)
    }
}

/// Segmented control for the notch colour variant, each option paired with a live swatch
/// derived from the active theme.
fn color_variant_control(active: NotchColorVariant, enabled: bool, p: &Palette) -> El {
    let mut bar = row()
        .key("notch-color-variant")
        .h(28.0)
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(7.0)
        .fill(p.bg)
        .border(1.0, p.border);

    for (idx, variant) in NotchColorVariant::ALL.iter().copied().enumerate() {
        let is_active = variant == active;
        let swatch_color = rgb_to_color(p.derived.derive_notch(variant).shell);
        let swatch = el()
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(swatch_color)
            .border(1.0, p.border);
        let swatch = if enabled { swatch } else { swatch.dim(0.45) };

        let mut seg = row()
            .key(format!("notch-color-variant-{idx}"))
            .role("button")
            .label(variant.label())
            .focusable(enabled)
            .disabled(!enabled)
            .h(22.0)
            .px(8.0)
            .gap(5.0)
            .center()
            .radius(5.0)
            .fill(if is_active {
                if enabled { p.hover } else { p.badge_bg }
            } else {
                Color::TRANSPARENT
            })
            .child(swatch)
            .child(
                text(variant.label())
                    .font(TextStyle::new(
                        12.0,
                        if is_active && enabled { 600.0 } else { 400.0 },
                    ))
                    .color(if is_active && enabled {
                        p.text
                    } else {
                        p.text_muted
                    }),
            );
        if enabled {
            seg = seg
                .hover(p.hover)
                .on_press_tx(move |st: &mut SettingsState, _| {
                    st.ui.open_dropdown = None;
                    update_notch(st, |n| n.color_variant = variant);
                });
        }
        bar = bar.child(seg);
    }

    bar
}
