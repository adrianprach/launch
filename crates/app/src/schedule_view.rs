//! My Schedule: today's and upcoming Calendar.app events (Raycast-style agenda).
//! ↵ opens the event in Calendar, ⌘C copies its summary, ⌘O opens a meeting URL when
//! present. Events load off the UI thread through `Latest`; headless scenes use samples.

use std::time::{Duration, Instant};

use jiff::{Timestamp, ZonedDateTime};
use launch_core::TimeFormat;
use launch_macos_ffi::{CalendarAccess, CalendarEvent};
use launch_quicklinks::OpenTarget;
use rune::color::srgb_decode;
use rune::{
    Color, El, Key, KeyEvent, Latest, ScrollSpec, TextEdit, TextStyle, Tx, Waker, col, el, row,
    text, text_input,
};

use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char, url_open};

/// Tile colour slot for My Schedule.
pub(crate) const SCHEDULE_TILE: usize = 3;

/// How often the list refreshes while the screen is showing.
const SCAN_INTERVAL: Duration = Duration::from_secs(30);

/// Days of agenda to show, starting at local midnight today.
const AGENDA_DAYS: i64 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccessUi {
    Checking,
    NeedPrompt,
    WaitingPrompt,
    Denied,
    Ready,
}

/// Launcher-side state for My Schedule (lives in `Launcher::schedule`).
pub(crate) struct ScheduleUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    pub(crate) events: Vec<CalendarEvent>,
    pub(crate) flash: Option<String>,
    access: AccessUi,
    fetches: Latest<Vec<CalendarEvent>>,
    next_scan: Option<Instant>,
    /// Fixed "now" for headless scenes / tests.
    fixed_now: Option<ZonedDateTime>,
}

impl Default for ScheduleUi {
    fn default() -> Self {
        Self {
            query: TextEdit::default(),
            picked: 0,
            events: Vec::new(),
            flash: None,
            access: AccessUi::Checking,
            fetches: Latest::default(),
            next_scan: None,
            fixed_now: None,
        }
    }
}

impl ScheduleUi {
    pub(crate) fn reset(&mut self) {
        self.fetches.cancel();
        *self = Self::default();
    }

    pub(crate) fn set_waker(&self, waker: Waker) {
        self.fetches.set_waker(waker);
    }
}

fn now_zoned(s: &Launcher) -> ZonedDateTime {
    s.schedule
        .fixed_now
        .clone()
        .unwrap_or_else(ZonedDateTime::now)
}

fn day_start_unix(z: &ZonedDateTime) -> i64 {
    z.start_of_day()
        .map(|d| d.timestamp().as_second())
        .unwrap_or_else(|_| z.timestamp().as_second())
}

fn agenda_range(s: &Launcher) -> (i64, i64) {
    let now = now_zoned(s);
    let start = day_start_unix(&now);
    let end = start + AGENDA_DAYS * 24 * 60 * 60;
    (start, end)
}

fn matches(ev: &CalendarEvent, query: &str) -> bool {
    query.is_empty()
        || ev.title.to_lowercase().contains(query)
        || ev.calendar_name.to_lowercase().contains(query)
        || ev
            .location
            .as_ref()
            .is_some_and(|l| l.to_lowercase().contains(query))
}

fn visible(s: &Launcher) -> Vec<usize> {
    let q = s.schedule.query.text.trim().to_lowercase();
    s.schedule
        .events
        .iter()
        .enumerate()
        .filter(|(_, e)| matches(e, &q))
        .map(|(i, _)| i)
        .collect()
}

fn picked_event(s: &Launcher) -> Option<&CalendarEvent> {
    let rows = visible(s);
    let idx = *rows.get(s.schedule.picked.min(rows.len().checked_sub(1)?))?;
    s.schedule.events.get(idx)
}

fn format_clock(unix: i64, fmt: TimeFormat) -> String {
    let Ok(ts) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
    match fmt {
        TimeFormat::H24 => z.strftime("%H:%M").to_string(),
        TimeFormat::H12 => z.strftime("%-I:%M %p").to_string(),
    }
}

fn format_when(ev: &CalendarEvent, fmt: TimeFormat) -> String {
    if ev.all_day {
        "All day".to_owned()
    } else {
        format!(
            "{} – {}",
            format_clock(ev.start_unix, fmt),
            format_clock(ev.end_unix, fmt)
        )
    }
}

fn day_section_label(unix: i64, today_start: i64) -> String {
    let Ok(ts) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
    let day = day_start_unix(&z);
    if day == today_start {
        "Today".to_owned()
    } else if day == today_start + 24 * 60 * 60 {
        "Tomorrow".to_owned()
    } else {
        z.strftime("%A, %-d %b").to_string()
    }
}

pub(crate) fn event_open_url(ev: &CalendarEvent) -> String {
    // Calendar.app deep link for a specific occurrence.
    let mut enc = String::new();
    for b in ev.id.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                enc.push(b as char)
            }
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    format!("ical://ekevent/{enc}?method=show&options=more")
}

fn color_from_rgba(rgba: [f32; 4]) -> Color {
    Color {
        r: srgb_decode(rgba[0].clamp(0.0, 1.0)),
        g: srgb_decode(rgba[1].clamp(0.0, 1.0)),
        b: srgb_decode(rgba[2].clamp(0.0, 1.0)),
        a: rgba[3].clamp(0.0, 1.0),
    }
}

impl Launcher {
    pub(crate) fn enter_schedule_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Schedule;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.schedule.reset();
        self.schedule.query.focused = true;
        self.bootstrap_schedule_access();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("schedule-query", false);
        }
    }

    pub(crate) fn exit_schedule_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.schedule.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    fn bootstrap_schedule_access(&mut self) {
        if !self.use_latest {
            // Headless / tests: sample events, no TCC prompt.
            self.schedule.access = AccessUi::Ready;
            self.schedule.events = sample_events(&now_zoned(self));
            return;
        }
        match launch_macos_ffi::calendar_access() {
            CalendarAccess::Full => {
                self.schedule.access = AccessUi::Ready;
                self.refresh_schedule_events();
            }
            CalendarAccess::NotDetermined => {
                self.schedule.access = AccessUi::NeedPrompt;
            }
            _ => {
                self.schedule.access = AccessUi::Denied;
            }
        }
    }

    fn request_schedule_access(&mut self, _tx: &mut Tx) {
        if self.schedule.access != AccessUi::NeedPrompt {
            return;
        }
        self.schedule.access = AccessUi::WaitingPrompt;
        let Some(waker) = self.watcher_waker.clone() else {
            self.schedule.access = AccessUi::Denied;
            return;
        };
        launch_macos_ffi::request_calendar_access(move |_ok| {
            // Wake the UI; poll_schedule picks up the new status.
            waker();
        });
    }

    fn refresh_schedule_events(&mut self) {
        if self.schedule.access != AccessUi::Ready {
            return;
        }
        let (start, end) = agenda_range(self);
        if self.use_latest {
            self.schedule.fetches.request((start, end), |(start, end)| {
                let mut events = launch_macos_ffi::calendar_events(start, end);
                events.sort_by_key(|e| (e.start_unix, e.end_unix, e.title.clone()));
                events
            });
        } else {
            self.schedule.events = sample_events(&now_zoned(self));
        }
        self.schedule.next_scan = Some(Instant::now() + SCAN_INTERVAL);
    }

    /// Poll hook: access prompt results and finished fetches.
    pub(crate) fn poll_schedule(&mut self, tx: &mut Tx) -> bool {
        if self.mode != LauncherMode::Schedule {
            return false;
        }
        let mut changed = false;

        if self.schedule.access == AccessUi::WaitingPrompt {
            match launch_macos_ffi::calendar_access() {
                CalendarAccess::Full => {
                    self.schedule.access = AccessUi::Ready;
                    self.refresh_schedule_events();
                    changed = true;
                }
                CalendarAccess::NotDetermined => {
                    // Still waiting on the system sheet.
                    tx.wake_after(Duration::from_millis(250));
                }
                _ => {
                    self.schedule.access = AccessUi::Denied;
                    changed = true;
                }
            }
        }

        if let Some(events) = self.schedule.fetches.take() {
            let key = picked_event(self).map(|e| e.id.clone());
            self.schedule.events = events;
            let rows = visible(self);
            self.schedule.picked = key
                .and_then(|id| rows.iter().position(|&i| self.schedule.events[i].id == id))
                .unwrap_or(0);
            changed = true;
        }

        if self.schedule.access == AccessUi::Ready
            && let Some(due) = self.schedule.next_scan
        {
            let now = Instant::now();
            if now >= due {
                self.refresh_schedule_events();
                changed = true;
            } else {
                tx.wake_after(due - now);
            }
        }

        changed
    }

    fn open_picked_schedule_event(&mut self, tx: &mut Tx) {
        let Some(ev) = picked_event(self).cloned() else {
            return;
        };
        let url = event_open_url(&ev);
        let _ = url_open::open(&OpenTarget::Url(url), None);
        crate::reset_and_close_launching(self, tx);
    }

    fn open_picked_meeting_url(&mut self, tx: &mut Tx) {
        let Some(url) = picked_event(self).and_then(|e| e.url.clone()) else {
            return;
        };
        let _ = url_open::open(&OpenTarget::Url(url), None);
        crate::reset_and_close_launching(self, tx);
    }

    fn copy_picked_schedule_event(&mut self, tx: &mut Tx) {
        let Some(ev) = picked_event(self) else {
            return;
        };
        let when = format_when(ev, self.prefs.time_format);
        let mut text = format!("{}\n{}", ev.title, when);
        if let Some(loc) = &ev.location {
            text.push('\n');
            text.push_str(loc);
        }
        if let Some(url) = &ev.url {
            text.push('\n');
            text.push_str(url);
        }
        tx.copy(text);
        self.schedule.flash = Some(format!("Copied “{}”", ev.title));
    }

    fn open_calendar_privacy_settings(&mut self, tx: &mut Tx) {
        if cfg!(target_os = "macos") {
            let url = "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
                .to_owned();
            let _ = url_open::open(&OpenTarget::Url(url), None);
            self.schedule.flash = Some("Opened Calendar privacy settings".to_owned());
        } else {
            self.schedule.flash =
                Some("Calendar access isn't supported on this platform yet.".to_owned());
        }
        tx.instant();
    }

    pub(crate) fn primary_schedule_action(&mut self, tx: &mut Tx) {
        match self.schedule.access {
            AccessUi::NeedPrompt => self.request_schedule_access(tx),
            AccessUi::Denied => self.open_calendar_privacy_settings(tx),
            AccessUi::Ready if picked_event(self).is_some() => self.open_picked_schedule_event(tx),
            _ => {}
        }
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

pub(crate) fn schedule_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    if let Some(ev) = picked_event(s) {
        actions.push(PanelActionItem {
            id: PanelActionId::ScheduleOpen,
            group: 0,
            label: "Open in Calendar".to_owned(),
            keycaps: &["↵"],
            destructive: false,
        });
        if ev.url.is_some() {
            actions.push(PanelActionItem {
                id: PanelActionId::ScheduleJoin,
                group: 0,
                label: "Open Meeting Link".to_owned(),
                keycaps: &["⌘", "O"],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::ScheduleCopy,
            group: 0,
            label: "Copy Event".to_owned(),
            keycaps: &["⌘", "C"],
            destructive: false,
        });
    }
    if s.schedule.access == AccessUi::Ready {
        actions.push(PanelActionItem {
            id: PanelActionId::ScheduleReload,
            group: 1,
            label: "Reload".to_owned(),
            keycaps: &["⌘", "R"],
            destructive: false,
        });
    }
    if s.schedule.access == AccessUi::Denied {
        actions.push(PanelActionItem {
            id: PanelActionId::SchedulePrivacy,
            group: 1,
            label: "Open Calendar Privacy Settings".to_owned(),
            keycaps: &["↵"],
            destructive: false,
        });
    }
    let title = picked_event(s)
        .map(|e| e.title.clone())
        .unwrap_or_else(|| "My Schedule".to_owned());
    (title, actions)
}

pub(crate) fn execute_schedule_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    match action {
        PanelActionId::ScheduleOpen => return s.open_picked_schedule_event(tx),
        PanelActionId::ScheduleJoin => return s.open_picked_meeting_url(tx),
        PanelActionId::SchedulePrivacy => return s.open_calendar_privacy_settings(tx),
        PanelActionId::ScheduleCopy => s.copy_picked_schedule_event(tx),
        PanelActionId::ScheduleReload => {
            s.schedule.flash = None;
            s.refresh_schedule_events();
        }
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard ------------------------------------------------------------------------------

pub(crate) fn handle_schedule_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'r') && s.schedule.access == AccessUi::Ready {
        s.schedule.flash = None;
        s.refresh_schedule_events();
        return true;
    }
    if is_cmd_char(ev, 'o') {
        s.open_picked_meeting_url(tx);
        return true;
    }
    if is_cmd_char(ev, 'c') && s.schedule.query.anchor == s.schedule.query.focus {
        s.copy_picked_schedule_event(tx);
        return true;
    }
    let step = if crate::is_nav_down(ev, s.prefs.nav_style) {
        Some(1)
    } else if crate::is_nav_up(ev, s.prefs.nav_style) {
        Some(-1)
    } else {
        None
    };
    if let Some(step) = step {
        let n = visible(s).len();
        if n > 0 {
            s.schedule.picked = (s.schedule.picked as isize + step).rem_euclid(n as isize) as usize;
            s.reveal_selection(tx);
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.schedule.query.text.is_empty() {
            s.exit_schedule_mode(Some(tx));
        } else {
            s.schedule.query.clear();
            s.schedule.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

/// Renders the `LauncherMode::Schedule` screen.
pub(crate) fn render_schedule_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.schedule.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("schedule-query")
    .label("Filter schedule")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Filter by title, calendar or place…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.schedule.query)
    .on_input_change(|s: &mut Launcher, tx| {
        s.schedule.picked = 0;
        s.reveal_selection(tx);
    })
    .on_input_key(handle_schedule_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_schedule_action(tx));

    let header = row()
        .key("schedule-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "schedule-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_schedule_mode(Some(tx)),
        ))
        .child(query);

    let body = match s.schedule.access {
        AccessUi::Checking | AccessUi::WaitingPrompt => {
            empty_state("Checking Calendar access…", scale, p)
        }
        AccessUi::NeedPrompt => empty_state(
            "Launch needs Calendar access to show your schedule.\nPress ↵ to allow.",
            scale,
            p,
        ),
        AccessUi::Denied => empty_state(
            if cfg!(target_os = "macos") {
                "Calendar access is off. Press ↵ to open Privacy settings."
            } else {
                "Calendar access isn't available on this platform yet."
            },
            scale,
            p,
        ),
        AccessUi::Ready => render_event_list(s, scale, row_h, tile_size, p),
    };

    let footer_left = s
        .schedule
        .flash
        .clone()
        .unwrap_or_else(|| match s.schedule.access {
            AccessUi::Ready => {
                let n = visible(s).len();
                match n {
                    0 if s.schedule.events.is_empty() => "No events this week".to_owned(),
                    0 => "No matching events".to_owned(),
                    1 => "1 event".to_owned(),
                    n => format!("{n} events"),
                }
            }
            AccessUi::NeedPrompt => "Calendar access required".to_owned(),
            AccessUi::Denied => "Calendar access denied".to_owned(),
            AccessUi::WaitingPrompt | AccessUi::Checking => "My Schedule".to_owned(),
        });

    let primary = match s.schedule.access {
        AccessUi::NeedPrompt => "Allow Access",
        AccessUi::Denied => "Open Settings",
        AccessUi::Ready if picked_event(s).is_some() => "Open in Calendar",
        _ => "My Schedule",
    };
    let footer = crate::render_action_bar(
        footer_left,
        primary,
        |s, tx| s.primary_schedule_action(tx),
        scale,
        p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

fn empty_state(message: &str, scale: f32, p: &Palette) -> El {
    el().key("schedule-empty")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .px(24.0)
        .child(
            text(message.to_owned())
                .font(TextStyle::new(13.0 * scale, 400.0).lh(19.0 * scale))
                .color(p.text_muted)
                .wrap(),
        )
}

fn render_event_list(s: &Launcher, scale: f32, row_h: f32, tile_size: f32, p: &Palette) -> El {
    let rows = visible(s);
    if rows.is_empty() {
        let message = if s.schedule.events.is_empty() {
            "Nothing on your calendars for the next 7 days"
        } else {
            "No matching events"
        };
        return empty_state(message, scale, p);
    }

    let picked_idx = s.schedule.picked.min(rows.len().saturating_sub(1));
    let today_start = day_start_unix(&now_zoned(s));
    let mut list = col()
        .key("schedule-results")
        .role("listbox")
        .label("Schedule")
        .w_full()
        .px(8.0);

    let mut last_day = None::<i64>;
    for (i, &row_idx) in rows.iter().enumerate() {
        let ev = &s.schedule.events[row_idx];
        let day = {
            let Ok(ts) = Timestamp::from_second(ev.start_unix) else {
                continue;
            };
            day_start_unix(&ts.to_zoned_datetime(jiff::tz::TimeZone::system()))
        };
        if last_day != Some(day) {
            let section = day_section_label(ev.start_unix, today_start);
            list = list.child(crate::render_section_header(&section, scale, p));
            last_day = Some(day);
        }

        let selected = i == picked_idx;
        let bg = if selected {
            p.hover
        } else {
            Color::TRANSPARENT
        };
        let when = format_when(ev, s.prefs.time_format);
        let mut secondary = when;
        if !ev.calendar_name.is_empty() {
            secondary.push_str("  ·  ");
            secondary.push_str(&ev.calendar_name);
        }
        if let Some(loc) = &ev.location {
            secondary.push_str("  ·  ");
            secondary.push_str(loc);
        }

        let color = color_from_rgba(ev.color_rgba);
        let tile = el()
            .size(tile_size, tile_size)
            .radius(6.0)
            .fill(color.alpha(0.22))
            .center()
            .child(
                el().w(4.0 * scale)
                    .h(tile_size * 0.55)
                    .radius(2.0)
                    .fill(color),
            );

        list = list.child(
            row()
                .key(format!("schedule-row-{i}"))
                .role("option")
                .label(ev.title.clone())
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(bg)
                .hover(p.row_hover(selected))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.schedule.picked = i;
                })
                .on_double_press_tx(move |s: &mut Launcher, tx| {
                    s.schedule.picked = i;
                    s.open_picked_schedule_event(tx);
                })
                .child(tile)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(ev.title.clone())
                                .font(TextStyle::new(14.0 * scale, 500.0))
                                .color(p.text)
                                .truncate(),
                        )
                        .child(
                            text(secondary)
                                .font(TextStyle::new(12.0 * scale, 400.0))
                                .color(p.text_muted)
                                .truncate(),
                        ),
                ),
        );
    }

    col()
        .key("schedule-scroll")
        // Keeps the day above the selected event in view.
        .scroll_margin(crate::ROW_HEIGHT * scale)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(6.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

// ----- headless samples ----------------------------------------------------------------------

fn sample_events(now: &ZonedDateTime) -> Vec<CalendarEvent> {
    let start = day_start_unix(now);
    let morning = start + 10 * 3600;
    let lunch = start + 12 * 3600 + 30 * 60;
    let tomorrow = start + 24 * 3600 + 15 * 3600;
    vec![
        CalendarEvent {
            id: "sample-standup".to_owned(),
            title: "Standup".to_owned(),
            start_unix: morning,
            end_unix: morning + 30 * 60,
            all_day: false,
            calendar_name: "Work".to_owned(),
            color_rgba: [0.25, 0.55, 0.95, 1.0],
            location: Some("Zoom".to_owned()),
            url: Some("https://example.com/standup".to_owned()),
        },
        CalendarEvent {
            id: "sample-lunch".to_owned(),
            title: "Lunch with Alex".to_owned(),
            start_unix: lunch,
            end_unix: lunch + 3600,
            all_day: false,
            calendar_name: "Personal".to_owned(),
            color_rgba: [0.95, 0.45, 0.25, 1.0],
            location: Some("Cafe Nero".to_owned()),
            url: None,
        },
        CalendarEvent {
            id: "sample-focus".to_owned(),
            title: "Focus block".to_owned(),
            start_unix: tomorrow,
            end_unix: tomorrow + 2 * 3600,
            all_day: false,
            calendar_name: "Work".to_owned(),
            color_rgba: [0.25, 0.55, 0.95, 1.0],
            location: None,
            url: None,
        },
        CalendarEvent {
            id: "sample-offsite".to_owned(),
            title: "Team offsite".to_owned(),
            start_unix: start + 2 * 24 * 3600,
            end_unix: start + 3 * 24 * 3600,
            all_day: true,
            calendar_name: "Work".to_owned(),
            color_rgba: [0.35, 0.75, 0.45, 1.0],
            location: Some("Harbour Pavilion".to_owned()),
            url: None,
        },
    ]
}

/// Headless scene: sample agenda with no EventKit.
pub(crate) fn load_schedule_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_schedule_mode(None);
    // Pin "now" so the day labels stay stable in snaps.
    s.schedule.fixed_now = jiff::civil::date(2026, 12, 7)
        .at(9, 30, 0, 0)
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .ok();
    s.schedule.access = AccessUi::Ready;
    s.schedule.events = sample_events(&now_zoned(s));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_agenda_covers_several_days() {
        let now = jiff::civil::date(2026, 12, 7)
            .at(9, 0, 0, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap();
        let events = sample_events(&now);
        assert!(events.len() >= 3);
        assert!(events.iter().any(|e| e.all_day));
        assert!(events.iter().any(|e| e.url.is_some()));
    }
}
