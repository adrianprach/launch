//! Settings → Permissions: every macOS privacy permission Launch uses, with live status and
//! one button that asks for all of them, so the user can allow them in a single pass.
//!
//! Linux has no per-app permissions to grant: what works depends on the compositor. There the
//! section is a status page instead (`render_linux_status`), and nothing asks for a password.
//! Windows has no such permissions either; it gets its own status page
//! (`render_windows_status`).

use launch_macos_ffi::CalendarAccess;
use launch_snippets::{
    has_input_monitoring_access, has_post_event_access, request_input_monitoring_access,
    request_post_event_access,
};
use rune::{El, TextStyle, col, row, text};

use super::{
    SettingsState, group_with, open_privacy_pane, secondary_button, setting_row, settings_card,
    status_pill,
};
use crate::theme::Palette;

pub(super) const KEYWORDS: &[&str] = &[
    "permissions",
    "permission",
    "privacy",
    "accessibility",
    "input monitoring",
    "calendar",
    "access",
    "grant",
    "allow",
    "paste",
    "setup",
    "set up",
    "status",
    "wayland",
    "hyprland",
    "windows",
    "administrator",
];

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(super) const ROW_LABELS: &[&str] = &["Accessibility", "Input Monitoring", "Calendar"];
#[cfg(target_os = "windows")]
pub(super) const ROW_LABELS: &[&str] = &WINDOWS_LABELS;

/// The Windows status rows, `(key, label)`, in display order (`render_windows_status`).
const WINDOWS_ROWS: [(&str, &str); 4] = [
    ("status-clipboard", "Clipboard history"),
    ("status-paste", "Paste into apps"),
    ("status-snippet-keywords", "Snippet keywords"),
    ("status-calendar", "Calendar"),
];

#[cfg(target_os = "windows")]
const WINDOWS_LABELS: [&str; WINDOWS_ROWS.len()] = {
    let mut out = [""; WINDOWS_ROWS.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = WINDOWS_ROWS[i].1;
        i += 1;
    }
    out
};
#[cfg(target_os = "linux")]
pub(super) const ROW_LABELS: &[&str] = &LINUX_LABELS;

/// The Linux status rows, `(key, label)`, in display order; `render_linux_status` fills in each
/// row's hint and pill in the same order.
const LINUX_ROWS: [(&str, &str); 6] = [
    ("status-hotkey", "Launch hotkey"),
    ("status-clipboard", "Clipboard history"),
    ("status-paste", "Paste into apps"),
    ("status-open-apps", "Opening apps"),
    ("status-snippet-keywords", "Snippet keywords"),
    ("status-calendar", "Calendar"),
];

#[cfg(target_os = "linux")]
const LINUX_LABELS: [&str; LINUX_ROWS.len()] = {
    let mut out = [""; LINUX_ROWS.len()];
    let mut i = 0;
    while i < out.len() {
        out[i] = LINUX_ROWS[i].1;
        i += 1;
    }
    out
};

/// Pane anchors in System Settings → Privacy & Security.
const PANE_ACCESSIBILITY: &str = "Privacy_Accessibility";
const PANE_INPUT_MONITORING: &str = "Privacy_ListenEvent";
const PANE_CALENDARS: &str = "Privacy_Calendars";

fn calendar_status() -> CalendarAccess {
    if cfg!(test) || rune::is_headless() {
        CalendarAccess::NotDetermined
    } else {
        launch_macos_ffi::calendar_access()
    }
}

impl SettingsState {
    /// Asks macOS for every permission Launch still lacks in one go. Each request adds Launch to
    /// its list in System Settings (the first time, with a system prompt), so the user only has
    /// to switch them on; then the first pane still missing is opened.
    pub(crate) fn request_all_permissions(&mut self) {
        if cfg!(test)
            || rune::is_headless()
            || cfg!(any(target_os = "linux", target_os = "windows"))
        {
            return;
        }
        if !has_post_event_access() {
            let _ = request_post_event_access();
        }
        if !has_input_monitoring_access() {
            let _ = request_input_monitoring_access();
        }
        if calendar_status() == CalendarAccess::NotDetermined {
            launch_macos_ffi::request_calendar_access(|_| {});
        }
        self.refresh_permissions();
        if !self.post_access_granted {
            open_privacy_pane(PANE_ACCESSIBILITY);
        } else if !self.input_access_granted {
            open_privacy_pane(PANE_INPUT_MONITORING);
        }
    }

    pub(crate) fn all_required_permissions_granted(&self) -> bool {
        self.post_access_granted && self.input_access_granted
    }
}

fn permission_row(
    key: &'static str,
    label: &'static str,
    used_for: &'static str,
    granted: bool,
    optional_state: Option<&'static str>,
    pane: &'static str,
    p: &Palette,
) -> El {
    let (pill_label, pill_color) = match (granted, optional_state) {
        (true, _) => ("Allowed", p.success),
        (false, Some(state)) => (state, p.text_muted),
        (false, None) => ("Not allowed", p.warning),
    };
    let controls = row()
        .gap(8.0)
        .center_y()
        .child(status_pill(pill_label, pill_color, p))
        .child(secondary_button(
            key,
            "Open Settings",
            false,
            true,
            p,
            move |_, _| open_privacy_pane(pane),
        ));
    setting_row(label, Some(used_for.to_owned()), controls, true, p)
}

pub(super) fn render_permissions_section(s: &SettingsState, p: &Palette) -> Vec<El> {
    if cfg!(target_os = "linux") {
        render_linux_status(s, &linux_facts(), p)
    } else if cfg!(target_os = "windows") {
        render_windows_status(s, p)
    } else {
        render_macos_permissions(s, p)
    }
}

fn render_macos_permissions(s: &SettingsState, p: &Palette) -> Vec<El> {
    let calendar = calendar_status();
    let calendar_state = match calendar {
        CalendarAccess::Full => None,
        CalendarAccess::NotDetermined => Some("Not asked yet"),
        CalendarAccess::Denied => Some("Not allowed"),
        CalendarAccess::Restricted => Some("Restricted"),
        CalendarAccess::WriteOnly => Some("Add-only"),
    };

    let all_ok = s.all_required_permissions_granted();
    let summary = if all_ok {
        "Everything Launch needs is allowed."
    } else {
        "Click Allow All, then switch Launch on in each list System Settings opens."
    };
    let setup_card = settings_card(
        "permissions-setup-card",
        vec![setting_row(
            "Set up",
            Some(summary.to_owned()),
            row()
                .gap(8.0)
                .center_y()
                .child(status_pill(
                    if all_ok { "Ready" } else { "Action needed" },
                    if all_ok { p.success } else { p.warning },
                    p,
                ))
                .child(secondary_button(
                    "permissions-allow-all",
                    if all_ok { "Check Again" } else { "Allow All" },
                    false,
                    true,
                    p,
                    |st, _| {
                        if st.all_required_permissions_granted() {
                            st.refresh_permissions();
                        } else {
                            st.request_all_permissions();
                        }
                    },
                )),
            true,
            p,
        )],
        p,
    );

    let list_card = settings_card(
        "permissions-list-card",
        vec![
            permission_row(
                "permissions-open-accessibility",
                "Accessibility",
                "Paste clipboard items, snippets and emoji into the app you're using",
                s.post_access_granted,
                None,
                PANE_ACCESSIBILITY,
                p,
            ),
            permission_row(
                "permissions-open-input-monitoring",
                "Input Monitoring",
                "Notice snippet keywords as you type them in other apps",
                s.input_access_granted,
                None,
                PANE_INPUT_MONITORING,
                p,
            ),
            permission_row(
                "permissions-open-calendar",
                "Calendar",
                "Show your events in My Schedule (optional, read-only)",
                calendar == CalendarAccess::Full,
                calendar_state,
                PANE_CALENDARS,
                p,
            ),
        ],
        p,
    );

    let hint = col().w_full().px(2.0).child(
        text(
            "Switched on in System Settings but still shows Not allowed? macOS ties these \
             permissions to the exact app build. Select Launch in that list, remove it with −, \
             then add it again. Builds signed with a stable certificate \
             (scripts/make-signing-cert.sh) keep their permissions across updates.",
        )
        .font(TextStyle::new(11.5, 400.0).lh(17.0))
        .color(p.text_faint)
        .wrap()
        .w_full()
        .min_w(0.0),
    );

    vec![
        group_with("Setup", None, None, setup_card, p),
        group_with("Permissions", None, None, list_card, p),
        hint,
    ]
}

/// What this Linux session offers Launch.
struct LinuxFacts {
    /// The compositor shares the clipboard (a data-control protocol).
    clipboard: bool,
    /// Running under Hyprland, which opens apps and sends the paste shortcut for Launch.
    hyprland: bool,
    /// A compositor key binding (`launch --toggle` …) has reached Launch since it started.
    hotkey_seen: bool,
    /// The command a key binding should run to reach this Launch.
    launch_command: String,
}

#[cfg(target_os = "linux")]
fn linux_facts() -> LinuxFacts {
    if cfg!(test) || rune::is_headless() {
        return LinuxFacts {
            clipboard: true,
            hyprland: true,
            hotkey_seen: false,
            launch_command: crate::hyprland::launch_command(),
        };
    }
    LinuxFacts {
        clipboard: launch_clipboard::history_supported(),
        hyprland: crate::hyprland::socket().is_some(),
        hotkey_seen: crate::single_instance::command_received(),
        launch_command: crate::hyprland::launch_command(),
    }
}

#[cfg(not(target_os = "linux"))]
fn linux_facts() -> LinuxFacts {
    LinuxFacts {
        clipboard: false,
        hyprland: false,
        hotkey_seen: false,
        launch_command: "launch".to_owned(),
    }
}

/// Linux: one row per capability, saying whether it works here and, if not, what would make it.
fn render_linux_status(s: &SettingsState, facts: &LinuxFacts, p: &Palette) -> Vec<El> {
    let bind_hint = format!(
        "Bind a key to `{launch} --toggle` in your compositor (also `--clipboard`, \
         `--snippets`, `--notes`). Hyprland: hl.bind(\"ALT + SPACE\", hl.dsp.exec_cmd({command}))",
        launch = facts.launch_command,
        command = serde_json::Value::from(format!("{} --toggle", facts.launch_command)),
    );
    let hotkey = if facts.hotkey_seen {
        (
            "Your compositor's key binding reaches Launch.",
            ("Working", p.success),
        )
    } else if facts.hyprland && s.prefs.hyprland_hotkeys {
        (
            "Hyprland listens for the hotkeys you set in Launch. Keys your own config binds stay \
             yours.",
            ("Via Hyprland", p.success),
        )
    } else if facts.hyprland {
        (bind_hint.as_str(), ("Not used yet", p.text_muted))
    } else {
        (
            "GNOME 48 and later ask once to allow Launch's shortcuts. Otherwise add one in \
             Settings → Keyboard → Custom Shortcuts that runs `launch --toggle` (the installer \
             does this for you).",
            ("Not used yet", p.text_muted),
        )
    };
    let clipboard = if !s.prefs.clipboard_enabled {
        ("Turned off in Clipboard History.", ("Off", p.text_muted))
    } else if facts.clipboard {
        (
            "Launch sees each copy through the compositor. Nothing to allow.",
            ("Available", p.success),
        )
    } else {
        (
            "This desktop (GNOME) doesn't share each copy with apps, so Launch saves what's on \
             the clipboard each time it opens. Copies replaced before then aren't kept.",
            ("When Launch opens", p.text_muted),
        )
    };
    let (paste, open_apps) = if facts.hyprland {
        (
            (
                "Hyprland sends Ctrl+V (Ctrl+Shift+V in terminals) to the app you were using.",
                ("Via Hyprland", p.success),
            ),
            (
                "Hyprland starts the apps you pick.",
                ("Via Hyprland", p.success),
            ),
        )
    } else {
        (
            (
                "Outside Hyprland, items are copied and you paste them yourself.",
                ("Copy only", p.text_muted),
            ),
            (
                "Your session's systemd starts the apps you pick.",
                ("Via systemd", p.success),
            ),
        )
    };

    let states: [(&str, (&str, rune::Color)); LINUX_ROWS.len()] = [
        hotkey,
        clipboard,
        paste,
        open_apps,
        if !facts.hyprland {
            (
                "Outside Hyprland, apps can't see what you type in other apps, so typed keywords \
                 don't expand. Run snippets from the Snippets view.",
                ("Not on Wayland", p.text_muted),
            )
        } else if s.prefs.hyprland_key_watch {
            (
                "Hyprland tells Launch when you type a snippet's keyword.",
                ("Via Hyprland", p.success),
            )
        } else {
            (
                "Turn on \"Let Hyprland watch for keywords\" in Snippets to expand keywords as \
                 you type.",
                ("Off", p.text_muted),
            )
        },
        (
            "My Schedule reads the macOS calendar; Linux calendars aren't supported yet.",
            ("Not yet", p.text_muted),
        ),
    ];
    let rows = LINUX_ROWS
        .iter()
        .zip(states)
        .map(|(&(key, label), (hint, (pill, color)))| {
            setting_row(
                label,
                Some(hint.to_owned()),
                row().key(key).center_y().child(status_pill(pill, color, p)),
                true,
                p,
            )
        })
        .collect();
    let card = settings_card("permissions-status-card", rows, p);

    let hint = col().w_full().px(2.0).child(
        text(
            "Linux has no per-app permission prompts like macOS: what Launch can do depends on \
             your compositor, and none of it needs your password.",
        )
        .font(TextStyle::new(11.5, 400.0).lh(17.0))
        .color(p.text_faint)
        .wrap()
        .w_full()
        .min_w(0.0),
    );

    vec![group_with("Status", None, None, card, p), hint]
}

/// Windows: nothing to allow; one row per capability saying what works.
fn render_windows_status(s: &SettingsState, p: &Palette) -> Vec<El> {
    let clipboard = if s.prefs.clipboard_enabled {
        (
            "Windows tells Launch about each copy. Copies that password managers mark as \
             private are skipped while Skip concealed & transient items is on.",
            ("Available", p.success),
        )
    } else {
        ("Turned off in Clipboard History.", ("Off", p.text_muted))
    };
    let states: [(&str, (&str, rune::Color)); WINDOWS_ROWS.len()] = [
        clipboard,
        (
            "Launch sends Ctrl+V to the window you were using. Apps running as administrator \
             don't accept keys from Launch: there the item is copied and you paste it yourself.",
            ("Available", p.success),
        ),
        (
            "Typed keywords don't expand on Windows yet. Run snippets from the Snippets view.",
            ("Not on Windows yet", p.text_muted),
        ),
        (
            "My Schedule reads the macOS calendar; Windows calendars aren't supported yet.",
            ("Not yet", p.text_muted),
        ),
    ];
    let rows = WINDOWS_ROWS
        .iter()
        .zip(states)
        .map(|(&(key, label), (hint, (pill, color)))| {
            setting_row(
                label,
                Some(hint.to_owned()),
                row().key(key).center_y().child(status_pill(pill, color, p)),
                true,
                p,
            )
        })
        .collect();
    let card = settings_card("permissions-status-card", rows, p);

    let hint = col().w_full().px(2.0).child(
        text(
            "Windows has no per-app permission prompts like macOS: clipboard history and \
             pasting work without any setup.",
        )
        .font(TextStyle::new(11.5, 400.0).lh(17.0))
        .color(p.text_faint)
        .wrap()
        .w_full()
        .min_w(0.0),
    );

    vec![group_with("Status", None, None, card, p), hint]
}
