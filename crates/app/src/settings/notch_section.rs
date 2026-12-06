//! Settings → Notch: the virtual notch's visibility, displays, panel trigger and hotkey,
//! and which events it shows.

use launch_core::{
    NotchAlignment, NotchDisplays, NotchOpenOn, NotchPosition, NotchSettings, NotchWithoutNotch,
};
use rune::El;

use super::{
    SettingsState, group, persist_settings_prefs, segmented_control, setting_row, settings_card,
    toggle_switch,
};
use crate::shortcut_ui::render_shortcut_recorder_hug;
use crate::theme::Palette;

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
];

pub(super) const ROW_LABELS: &[&str] = &[
    "Show virtual notch",
    "Show on",
    "Position",
    "Edge alignment",
    "Open panel on",
    "Panel hotkey",
    "Caffeinate",
    "Copy confirmations",
    "Snippet expansions",
    "Sound and brightness",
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
    let n = &s.prefs.notch;
    let on = n.enabled;

    let pos_idx = match n.position {
        NotchPosition::Top => 0,
        NotchPosition::Left => 1,
        NotchPosition::Right => 2,
        NotchPosition::Bottom => 3,
    };
    let pos_hint = match n.position {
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

    let main_card = settings_card(
        "notch-main-card",
        vec![
            setting_row(
                "Show virtual notch",
                Some("Live status beside the camera, or docked at a screen edge".to_owned()),
                toggle_switch(
                    "toggle-notch",
                    "Show virtual notch",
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
            ),
            setting_row(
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
            ),
            setting_row(
                "Edge alignment",
                Some(
                    "Position along the screen edge (hardware notch always stays centred)"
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
            ),
            setting_row(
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
            ),
            setting_row(
                "Panel hotkey",
                Some("Opens the panel with keyboard focus".to_owned()),
                render_shortcut_recorder_hug(
                    "shortcut-notch",
                    "Notch panel hotkey",
                    &s.notch_recorder,
                    p,
                    |st: &mut SettingsState| &mut st.notch_recorder,
                    |st: &mut SettingsState, next, _tx| {
                        st.notch.rebind_shortcut(&st.launcher, next)?;
                        let canonical = next.map(ToString::to_string).unwrap_or_default();
                        update_notch(st, |n| n.shortcut = canonical);
                        Ok(())
                    },
                ),
                on,
                p,
            ),
        ],
        p,
    );

    let shows_card = settings_card(
        "notch-shows-card",
        vec![
            setting_row(
                "Caffeinate",
                Some("Cup and time left while your Mac is kept awake".to_owned()),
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
            setting_row(
                "Sound and brightness",
                Some(
                    "Volume and mute in the panel; display brightness needs BetterDisplay running"
                        .to_owned(),
                ),
                toggle_switch(
                    "toggle-notch-media",
                    "Show sound and brightness",
                    n.show_media,
                    on,
                    p,
                    |st, _| update_notch(st, |n| n.show_media = !n.show_media),
                ),
                on,
                p,
            ),
        ],
        p,
    );

    let without_idx = match n.without_notch {
        NotchWithoutNotch::EdgeBar => 0,
        NotchWithoutNotch::FloatingPill => 1,
        NotchWithoutNotch::Hide => 2,
    };
    let displays_card = settings_card(
        "notch-displays-card",
        vec![setting_row(
            "Displays without a notch",
            Some(
                "Edge tab stays at the edge to reveal on hover; Floating pill shows only while active"
                    .to_owned(),
            ),
            segmented_control(
                "notch-without",
                &["Edge tab", "Floating pill", "Hide"],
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
        )],
        p,
    );

    vec![
        group("Virtual notch", main_card, p),
        group("What it shows", shows_card, p),
        group("Displays", displays_card, p),
    ]
}
