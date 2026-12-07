//! Settings → Permissions: every macOS privacy permission Launch uses, with live status and
//! one button that asks for all of them, so the user can allow them in a single pass.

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
];

pub(super) const ROW_LABELS: &[&str] = &["Accessibility", "Input Monitoring", "Calendar"];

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
        if cfg!(test) || rune::is_headless() {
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
