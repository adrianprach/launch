//! Virtual notch: live status drawn as a black shape growing out of the camera notch.
//!
//! One Rune overlay per display slot draws a [`NotchState`]. Everything here is plain state and
//! view code; AppKit hover and screen/Space notifications come from `launch-macos-ffi` and are
//! wired in `notch_host.rs`. Zero idle CPU: no timer runs while idle; the only wakes are the
//! shape animation (≈0.3 s), a toast's expiry, hover dwell/leave grace, and one wake per minute
//! boundary while a timed Caffeinate session is shown.

use std::collections::VecDeque;
use std::f32::consts::PI;
use std::time::Duration;

use rune::{
    Color, Drag, El, Key, KeyEvent, LineCap, Shape, SurfaceFit, TextStyle, Tx, col, el, row, text,
};

use launch_core::{NotchTile, NotchWidget, NotchWithoutNotch};

use crate::icons::{Glyph, render_glyph, render_tile_glyph};
use crate::now_playing::{Control, Lookup, Player, Track};
use crate::theme::{MONO_FAMILY, NotchColors, Palette};

// --- Geometry (points) ------------------------------------------------------------------------

/// Extra width each side of the hardware notch while something is shown.
pub const WING: f32 = 56.0;
/// Extra width each side for a toast (≈340 pt total on a 188 pt notch).
pub const TOAST_WING: f32 = 75.0;
pub const RADIUS: f32 = 14.0;
pub const PANEL_W: f32 = 560.0;
pub const PANEL_RADIUS: f32 = 24.0;
/// Keeps the camera zone empty above the panel's content.
pub const PANEL_TOP: f32 = 46.0;
pub const PANEL_SIDE: f32 = 18.0;
pub const PANEL_BOTTOM: f32 = 18.0;
/// Top padding of a panel grown from the floating pill (no camera to avoid).
pub const PILL_PANEL_TOP: f32 = 16.0;
pub const PILL: (f32, f32) = (150.0, 28.0);
pub const PILL_TOAST_W: f32 = 200.0;
/// Gap between the menu bar and the floating pill.
pub const PILL_GAP: f32 = 6.0;

const CARD_H: f32 = 58.0;
const CHIPS_H: f32 = 30.0;
const TILES_H: f32 = 70.0;
const LAST_H: f32 = 36.0;
/// The sound and brightness row (two sliders side by side; stacked in a side drawer).
const MEDIA_H: f32 = 30.0;
const SECTION_GAP: f32 = 12.0;
/// Upcoming events shown in the Schedule widget.
pub(crate) const SCHEDULE_MAX_EVENTS: usize = 3;
const SCHEDULE_MAX: usize = SCHEDULE_MAX_EVENTS;
const SCHEDULE_HEADER_H: f32 = 20.0;
const SCHEDULE_ROW_H: f32 = 26.0;
const SCHEDULE_PAD: f32 = 10.0;
const SCHEDULE_INNER_GAP: f32 = 4.0;
/// Height of the panel's content below its top padding with the default widgets but no sound row
/// (Schedule shows its compact empty/status height).
#[cfg(all(test, target_os = "macos"))]
const PANEL_CONTENT_H: f32 = CARD_H
    + CHIPS_H
    + (SCHEDULE_PAD + SCHEDULE_HEADER_H + 6.0 + SCHEDULE_ROW_H + SCHEDULE_PAD)
    + TILES_H
    + LAST_H
    + 4.0 * SECTION_GAP;
/// The now-playing card: artwork, title and artist, and the transport buttons.
const NOW_H: f32 = 64.0;
/// Artwork size in points.
const ART: f32 = 48.0;
/// The note shown when every widget is hidden.
const EMPTY_H: f32 = 36.0;

// --- Edge taskbar / dock geometry (points) ----------------------------------------------------

pub const EDGE_TAB_THICK: f32 = 10.0;
pub const EDGE_TAB_LEN_H: f32 = 96.0;
pub const EDGE_TAB_LEN_V: f32 = 84.0;
pub const EDGE_TAB_RADIUS: f32 = 8.0;
pub const SIDE_CAF_SIZE: (f32, f32) = (44.0, 92.0);
pub const SIDE_TOAST_SIZE: (f32, f32) = (176.0, 34.0);
pub const BOTTOM_CAF_SIZE: (f32, f32) = (156.0, 30.0);
pub const BOTTOM_TOAST_SIZE: (f32, f32) = (210.0, 30.0);
pub const SIDE_PANEL_W: f32 = 340.0;
const SIDE_CHIPS_H: f32 = 26.0;
const SIDE_DISPLAY_H: f32 = 28.0;
const SIDE_TILE_H: f32 = 58.0;
const SIDE_TILE_GAP: f32 = 8.0;
const SIDE_GAP: f32 = 10.0;
const EDGE_MARGIN: f32 = 12.0;

// --- Timing (seconds) -------------------------------------------------------------------------

pub const TOAST_SECS: f64 = 1.5;
pub const HOVER_DWELL: f64 = 0.3;
pub const LEAVE_GRACE: f64 = 0.6;
const ANIM_SECS: f64 = 0.30;
/// Critically damped spring rate: ≈97 % of the way after 220 ms.
const SPRING_OMEGA: f64 = 24.5;
const PULSE_SECS: f64 = 1.2;
pub const ENDING_SECS: i64 = 5 * 60;
const MAX_QUEUED_TOASTS: usize = 3;

pub const DURATION_CHIPS: [(&str, Option<u32>); 6] = [
    ("15m", Some(15)),
    ("30m", Some(30)),
    ("1h", Some(60)),
    ("2h", Some(120)),
    ("4h", Some(240)),
    ("∞", None),
];

// --- Settings ---------------------------------------------------------------------------------

pub use launch_core::{
    NotchAlignment, NotchColorVariant, NotchOpenOn, NotchPosition, NotchSettings,
};

// --- Inputs from the rest of the app ----------------------------------------------------------

/// What the notch needs from a Caffeinate session (a plain copy of `CaffeinateState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CafSnapshot {
    pub active: bool,
    pub started_at: Option<i64>,
    pub deadline: Option<i64>,
    pub keep_display: bool,
}

impl CafSnapshot {
    pub fn is_active_at(&self, now: i64) -> bool {
        self.active && self.deadline.is_none_or(|d| d > now)
    }

    pub fn remaining_secs(&self, now: i64) -> Option<i64> {
        self.deadline.map(|d| (d - now).max(0))
    }

    /// Fraction of the session left, for the progress ring.
    pub fn fraction_left(&self, now: i64) -> f32 {
        match (self.started_at, self.deadline) {
            (Some(start), Some(end)) if end > start => {
                ((end - now) as f32 / (end - start) as f32).clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }
}

/// A Sleep Schedule routine about to run: the notch counts down and offers Snooze and Skip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BedtimeSnap {
    pub name: String,
    /// What it will do ("Quit browsers · pause music · sleep").
    pub summary: String,
    /// When it runs (unix seconds).
    pub run_at: i64,
    /// When the warning started (unix seconds), for the progress ring.
    pub warn_from: i64,
}

impl BedtimeSnap {
    pub fn remaining_secs(&self, now: i64) -> i64 {
        (self.run_at - now).max(0)
    }

    pub fn fraction_left(&self, now: i64) -> f32 {
        if self.run_at > self.warn_from {
            ((self.run_at - now) as f32 / (self.run_at - self.warn_from) as f32).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Copied,
    Snippet,
    /// A Sleep Schedule routine's step (always shown while the notch is on).
    Routine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Toast {
    pub kind: ToastKind,
    pub text: String,
}

/// Launcher views the quick-launch tiles open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickTarget {
    Clipboard,
    Snippets,
    Notes,
    Quicklinks,
}

pub const QUICK_TARGETS: [QuickTarget; 4] = [
    QuickTarget::Clipboard,
    QuickTarget::Snippets,
    QuickTarget::Notes,
    QuickTarget::Quicklinks,
];

impl QuickTarget {
    pub fn label(self) -> &'static str {
        match self {
            QuickTarget::Clipboard => "Clipboard",
            QuickTarget::Snippets => "Snippets",
            QuickTarget::Notes => "Notes",
            QuickTarget::Quicklinks => "Quicklinks",
        }
    }

    fn glyph(self) -> Glyph {
        match self {
            QuickTarget::Clipboard => Glyph::Clipboard,
            QuickTarget::Snippets => Glyph::Code,
            QuickTarget::Notes => Glyph::TextLines,
            QuickTarget::Quicklinks => Glyph::Link,
        }
    }

    /// Position in [`QUICK_TARGETS`]: the tile's focus id and hotkey slot.
    fn index(self) -> usize {
        match self {
            QuickTarget::Clipboard => 0,
            QuickTarget::Snippets => 1,
            QuickTarget::Notes => 2,
            QuickTarget::Quicklinks => 3,
        }
    }

    fn tile_index(self) -> usize {
        match self {
            QuickTarget::Clipboard => 4,
            QuickTarget::Snippets => 5,
            QuickTarget::Notes => 2,
            QuickTarget::Quicklinks => 1,
        }
    }
}

impl From<NotchTile> for QuickTarget {
    fn from(tile: NotchTile) -> Self {
        match tile {
            NotchTile::Clipboard => QuickTarget::Clipboard,
            NotchTile::Snippets => QuickTarget::Snippets,
            NotchTile::Notes => QuickTarget::Notes,
            NotchTile::Quicklinks => QuickTarget::Quicklinks,
        }
    }
}

/// Color temperatures for hyprsunset night light (kelvin).
pub const NIGHT_LIGHT_NEUTRAL: u32 = 6000;
pub const NIGHT_LIGHT_MIN: u32 = 2000;
const NIGHT_LIGHT_STEP: u32 = 200;

/// Active keyboard layout summary for the notch panel (Linux, shown when ≥ 2 layouts exist).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutSnap {
    pub short: String,
    pub full: String,
    pub active: usize,
    pub count: usize,
}

/// Slider position for a hyprsunset colour temperature: 0 at neutral (6000 K), 1 at warmest (2000 K).
pub fn night_light_fraction(kelvin: u32) -> f32 {
    let span = (NIGHT_LIGHT_NEUTRAL - NIGHT_LIGHT_MIN) as f32;
    ((NIGHT_LIGHT_NEUTRAL.saturating_sub(kelvin)) as f32 / span).clamp(0.0, 1.0)
}

/// Colour temperature for a 0..=1 slider position, snapped to 100 K steps.
pub fn kelvin_for_fraction(frac: f32) -> u32 {
    let span = (NIGHT_LIGHT_NEUTRAL - NIGHT_LIGHT_MIN) as f32;
    let raw = NIGHT_LIGHT_NEUTRAL as f32 - frac.clamp(0.0, 1.0) * span;
    ((raw / 100.0).round() as u32 * 100).clamp(NIGHT_LIGHT_MIN, NIGHT_LIGHT_NEUTRAL)
}

/// What the expanded panel asks the app to do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotchCommand {
    ToggleCaffeinate,
    StartCaffeinate(Option<u32>),
    SetKeepDisplay(bool),
    Open(QuickTarget),
    PasteLastCopied,
    /// The panel opened: read the volume and ask BetterDisplay for this display's brightness.
    RefreshMedia {
        display_id: u32,
    },
    SetVolume(f32),
    SetMuted(bool),
    SetBrightness {
        display_id: u32,
        level: f32,
    },
    /// Linux: set hyprsunset colour temperature (kelvin; 6000 = neutral / off).
    SetNightLight(u32),
    /// Linux: refresh keyboard layouts from Hyprland.
    RefreshLayout,
    /// Linux: cycle to the next keyboard layout.
    CycleKeyboardLayout,
    /// Ask Music and Spotify what they're playing (the panel opened, or a player changed).
    RefreshNowPlaying,
    Player(Player, Control),
    /// Ask EventKit for the next few Calendar events (the panel opened).
    RefreshSchedule,
    /// Open the launcher on My Schedule.
    OpenMySchedule,
    /// Open Calendar.app on the event at this index in the last Schedule snapshot.
    OpenScheduleEvent(u8),
    /// Prompt for Calendar access when the Schedule widget still needs it.
    RequestCalendarAccess,
    /// Push the Sleep Schedule routine that's counting down back by 15 minutes.
    SnoozeBedtime,
    /// Skip the Sleep Schedule routine that's counting down, this time only.
    SkipBedtime,
}

/// This display's brightness as far as the panel knows (it comes from BetterDisplay).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Brightness {
    #[default]
    Unknown,
    /// A request is out; waiting for BetterDisplay's reply.
    Asking,
    Level(f32),
    /// BetterDisplay didn't answer (not running, or its notification integration is off).
    NoReply,
}

/// After a button press on a browser tab's card, how long until its title is read again (the
/// tab needs a moment to load the next song).
const TAB_REFRESH_SECS: f64 = 1.2;
/// How long to wait for BetterDisplay before saying it didn't answer.
const BRIGHTNESS_REPLY_SECS: f64 = 1.5;
/// Why the brightness slider is off when nothing answered.
const NO_BRIGHTNESS_HINT: &str = if cfg!(target_os = "linux") {
    "No backlight"
} else if cfg!(target_os = "windows") {
    "No DDC/CI or panel control"
} else {
    "Needs BetterDisplay"
};
/// Slider steps: 1/16 for volume (the volume keys' step) and 1/20 for brightness.
const VOLUME_STEP: f32 = 1.0 / 16.0;
const BRIGHTNESS_STEP: f32 = 0.05;

pub type CommandSink = std::sync::Arc<dyn Fn(NotchCommand) + Send + Sync>;

/// Where a slot's shape sits on its display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    /// The hardware notch, from the display's left edge.
    Notch { x: f32, width: f32, height: f32 },
    /// A display without a notch: the floating pill under the menu bar (or, on Linux, under
    /// the bar), centred on macOS and placed by Edge alignment on Linux.
    Pill {
        screen_w: f32,
        menu_bar: f32,
        alignment: NotchAlignment,
    },
    /// Docked edge taskbar/tab along Top, Left, Right or Bottom, expanding inward.
    Edge {
        edge: NotchPosition,
        alignment: NotchAlignment,
        screen_w: f32,
        screen_h: f32,
        menu_bar: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotPlacement {
    pub display_id: u32,
    pub anchor: Anchor,
}

/// The window rect for a shape box, in points from the display's top-left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Where along an edge each alignment puts a shape's centre, as a fraction of the edge.
fn alignment_frac(alignment: NotchAlignment) -> f32 {
    match alignment {
        NotchAlignment::Start => 0.22,
        NotchAlignment::Center => 0.50,
        NotchAlignment::End => 0.78,
    }
}

/// Left edge of a `w`-wide shape placed along a `screen_w`-wide edge, kept off the corners.
fn along_edge(screen_w: f32, w: f32, alignment: NotchAlignment) -> f32 {
    let max_x = (screen_w - w - EDGE_MARGIN).max(0.0);
    let min_x = EDGE_MARGIN.min(max_x);
    (screen_w * alignment_frac(alignment) - w / 2.0)
        .clamp(min_x, max_x)
        .round()
}

/// The black shape's size and corner radius.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeBox {
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

impl ShapeBox {
    fn lerp(a: ShapeBox, b: ShapeBox, t: f32) -> ShapeBox {
        ShapeBox {
            w: a.w + (b.w - a.w) * t,
            h: a.h + (b.h - a.h) * t,
            r: a.r + (b.r - a.r) * t,
        }
    }

    fn union(a: ShapeBox, b: ShapeBox) -> ShapeBox {
        ShapeBox {
            w: a.w.max(b.w),
            h: a.h.max(b.h),
            r: a.r.max(b.r),
        }
    }

    fn rounded(self) -> ShapeBox {
        ShapeBox {
            w: self.w.round(),
            h: self.h.round(),
            r: self.r,
        }
    }
}

/// What the collapsed shape shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Face {
    Idle,
    Caffeinate {
        /// `None` = until stopped.
        remaining: Option<i64>,
        fraction: f32,
        ending: bool,
    },
    /// A Sleep Schedule routine is about to run.
    Bedtime {
        remaining: i64,
        fraction: f32,
    },
    Toast(Toast),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenedBy {
    Hover,
    Click,
    Hotkey,
}

#[derive(Clone, Copy, Debug)]
struct Anim {
    from: ShapeBox,
    to: ShapeBox,
    start: f64,
}

/// Total height of `heights` stacked with `gap` between them; an empty panel keeps room for
/// its "nothing to show" note.
fn stacked(heights: &[f32], gap: f32) -> f32 {
    if heights.is_empty() {
        return EMPTY_H;
    }
    heights.iter().sum::<f32>() + gap * (heights.len() - 1) as f32
}

/// Critically damped spring progress for `t` seconds.
fn spring(t: f64) -> f32 {
    if t >= ANIM_SECS {
        return 1.0;
    }
    let x = SPRING_OMEGA * t.max(0.0);
    (1.0 - (1.0 + x) * (-x).exp()) as f32
}

/// Focusable controls of the expanded panel, in reading order.
pub const FOCUS_TOGGLE: usize = 0;
pub const FOCUS_CHIP0: usize = 1;
pub const FOCUS_DISPLAY: usize = FOCUS_CHIP0 + DURATION_CHIPS.len();
pub const FOCUS_TILE0: usize = FOCUS_DISPLAY + 1;
pub const FOCUS_PASTE: usize = FOCUS_TILE0 + QUICK_TARGETS.len();
pub const FOCUS_VOLUME: usize = FOCUS_PASTE + 1;
pub const FOCUS_BRIGHTNESS: usize = FOCUS_VOLUME + 1;
pub const FOCUS_PREV: usize = FOCUS_BRIGHTNESS + 1;
pub const FOCUS_PLAY: usize = FOCUS_PREV + 1;
pub const FOCUS_NEXT: usize = FOCUS_PLAY + 1;
pub const FOCUS_SCHEDULE: usize = FOCUS_NEXT + 1;
pub const FOCUS_SCHED0: usize = FOCUS_SCHEDULE + 1;
pub const FOCUS_NIGHT_LIGHT: usize = FOCUS_SCHED0 + SCHEDULE_MAX;
pub const FOCUS_LAYOUT: usize = FOCUS_NIGHT_LIGHT + 1;

/// Calendar access as far as the Schedule widget knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScheduleAccess {
    #[default]
    Unknown,
    NeedPrompt,
    Denied,
    Ready,
}

/// One upcoming event shown in the Schedule widget.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduleEvent {
    pub title: String,
    /// Compact when-label, e.g. "10:00" or "Tomorrow · 3:00 PM".
    pub when: String,
    pub color: [f32; 4],
    pub id: String,
}

/// What the Schedule widget shows (filled by `notch_host` from EventKit).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScheduleSnap {
    pub access: ScheduleAccess,
    pub events: Vec<ScheduleEvent>,
}

impl ScheduleSnap {
    /// Builds a snapshot from EventKit events, keeping the next [`SCHEDULE_MAX`].
    pub fn from_events(
        access: ScheduleAccess,
        events: impl IntoIterator<Item = launch_macos_ffi::CalendarEvent>,
        now_unix: i64,
        time_24h: bool,
    ) -> Self {
        let mut events: Vec<_> = events.into_iter().collect();
        events.retain(|e| e.end_unix > now_unix || e.all_day);
        events.sort_by_key(|e| (e.start_unix, e.title.clone()));
        events.truncate(SCHEDULE_MAX);
        let events = events
            .into_iter()
            .map(|e| ScheduleEvent {
                when: format_schedule_when(&e, now_unix, time_24h),
                title: e.title,
                color: e.color_rgba,
                id: e.id,
            })
            .collect();
        Self { access, events }
    }
}

fn format_schedule_when(
    ev: &launch_macos_ffi::CalendarEvent,
    now_unix: i64,
    time_24h: bool,
) -> String {
    if ev.all_day {
        return match day_offset(ev.start_unix, now_unix) {
            0 => "All day".to_owned(),
            1 => "Tomorrow · All day".to_owned(),
            _ => format!("{} · All day", weekday_label(ev.start_unix)),
        };
    }
    let clock = format_schedule_clock(ev.start_unix, time_24h);
    match day_offset(ev.start_unix, now_unix) {
        0 => clock,
        1 => format!("Tomorrow · {clock}"),
        _ => format!("{} · {clock}", weekday_label(ev.start_unix)),
    }
}

fn format_schedule_clock(unix: i64, time_24h: bool) -> String {
    let Ok(ts) = jiff::Timestamp::from_second(unix) else {
        return String::new();
    };
    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
    if time_24h {
        z.strftime("%H:%M").to_string()
    } else {
        z.strftime("%-I:%M %p").to_string()
    }
}

fn day_start_unix(unix: i64) -> i64 {
    let Ok(ts) = jiff::Timestamp::from_second(unix) else {
        return unix;
    };
    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
    z.start_of_day()
        .map(|d| d.timestamp().as_second())
        .unwrap_or(unix)
}

fn day_offset(event_unix: i64, now_unix: i64) -> i64 {
    (day_start_unix(event_unix) - day_start_unix(now_unix)) / 86_400
}

fn weekday_label(unix: i64) -> String {
    let Ok(ts) = jiff::Timestamp::from_second(unix) else {
        return String::new();
    };
    ts.to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%a")
        .to_string()
}

fn schedule_height(snap: &ScheduleSnap) -> f32 {
    let n = match snap.access {
        ScheduleAccess::Ready if !snap.events.is_empty() => snap.events.len().min(SCHEDULE_MAX),
        _ => 1,
    };
    SCHEDULE_PAD
        + SCHEDULE_HEADER_H
        + 6.0
        + n as f32 * SCHEDULE_ROW_H
        + (n.saturating_sub(1) as f32) * SCHEDULE_INNER_GAP
        + SCHEDULE_PAD
}

/// The panel's focusable controls as rows, top to bottom, for the shown widgets and tiles.
/// Wide panels put the chips and "Display on" on one row and both sliders on one row; a side
/// drawer stacks them and lays the tiles out two per row.
fn focus_rows_for(
    settings: &NotchSettings,
    vertical: bool,
    track: bool,
    schedule: &ScheduleSnap,
    night_light: bool,
    has_layout: bool,
) -> Vec<Vec<usize>> {
    let mut rows = Vec::new();
    for widget in settings.panel_widgets() {
        match widget {
            NotchWidget::NowPlaying => {
                if track {
                    rows.push(vec![FOCUS_PREV, FOCUS_PLAY, FOCUS_NEXT]);
                }
            }
            NotchWidget::Schedule => {
                rows.push(vec![FOCUS_SCHEDULE]);
                if schedule.access == ScheduleAccess::Ready {
                    for i in 0..schedule.events.len().min(SCHEDULE_MAX) {
                        rows.push(vec![FOCUS_SCHED0 + i]);
                    }
                }
            }
            NotchWidget::Caffeinate => {
                rows.push(vec![FOCUS_TOGGLE]);
                let mut chips: Vec<usize> = (FOCUS_CHIP0..FOCUS_DISPLAY).collect();
                if vertical {
                    rows.push(chips);
                    rows.push(vec![FOCUS_DISPLAY]);
                } else {
                    chips.push(FOCUS_DISPLAY);
                    rows.push(chips);
                }
            }
            NotchWidget::Sound => {
                if vertical {
                    rows.push(vec![FOCUS_VOLUME]);
                    rows.push(vec![FOCUS_BRIGHTNESS]);
                } else {
                    rows.push(vec![FOCUS_VOLUME, FOCUS_BRIGHTNESS]);
                }
                if night_light {
                    rows.push(vec![FOCUS_NIGHT_LIGHT]);
                }
            }
            NotchWidget::QuickLaunch => {
                let ids: Vec<usize> = settings
                    .panel_tiles()
                    .into_iter()
                    .map(|t| FOCUS_TILE0 + QuickTarget::from(t).index())
                    .collect();
                if vertical {
                    rows.extend(ids.chunks(2).map(<[usize]>::to_vec));
                } else if !ids.is_empty() {
                    rows.push(ids);
                }
            }
            NotchWidget::LastCopied => rows.push(vec![FOCUS_PASTE]),
        }
    }
    if has_layout {
        rows.push(vec![FOCUS_LAYOUT]);
    }
    rows
}

fn focus_row_in(rows: &[Vec<usize>], idx: usize) -> Option<(usize, usize)> {
    rows.iter()
        .enumerate()
        .find_map(|(r, ids)| ids.iter().position(|&i| i == idx).map(|c| (r, c)))
}

/// Moves keyboard focus with the default widgets and no sound row, in a wide panel.
#[cfg(all(test, target_os = "macos"))]
pub fn move_focus(idx: usize, dx: i32, dy: i32) -> usize {
    move_focus_for(idx, dx, dy, false, false)
}

/// Moves keyboard focus with the default widgets, `media` choosing whether the sound row shows.
#[cfg(all(test, target_os = "macos"))]
fn move_focus_for(idx: usize, dx: i32, dy: i32, vertical: bool, media: bool) -> usize {
    let mut settings = NotchSettings::default();
    settings.set_widget_shown(NotchWidget::Sound, media);
    move_focus_in(
        &focus_rows_for(
            &settings,
            vertical,
            false,
            &ScheduleSnap::default(),
            false,
            false,
        ),
        idx,
        dx,
        dy,
    )
}

/// One slider step from `value` in direction `dir`, snapped to the step grid.
fn step_level(value: f32, dir: i32, step: f32) -> f32 {
    let snapped = (value / step).round() * step;
    (snapped + dir as f32 * step).clamp(0.0, 1.0)
}

/// Moves focus: `dx` within a row, `dy` between rows (keeping the relative column). A focus
/// that isn't on any row (its widget was hidden) lands on the first control.
fn move_focus_in(rows: &[Vec<usize>], idx: usize, dx: i32, dy: i32) -> usize {
    let Some((r, c)) = focus_row_in(rows, idx) else {
        return rows.first().map_or(idx, |r| r[0]);
    };
    let len = rows[r].len();
    if dy == 0 {
        let c = (c as i32 + dx).clamp(0, len as i32 - 1) as usize;
        return rows[r][c];
    }
    let nr = (r as i32 + dy).clamp(0, rows.len() as i32 - 1) as usize;
    if nr == r {
        return idx;
    }
    let nlen = rows[nr].len();
    let rel = if len <= 1 {
        0.0
    } else {
        c as f32 / (len - 1) as f32
    };
    let nc = (rel * (nlen.saturating_sub(1)) as f32).round() as usize;
    rows[nr][nc.min(nlen - 1)]
}

/// Tab order: every control row by row; wraps around.
fn tab_focus(rows: &[Vec<usize>], idx: usize, back: bool) -> usize {
    let flat: Vec<usize> = rows.iter().flatten().copied().collect();
    if flat.is_empty() {
        return idx;
    }
    let n = flat.len();
    match flat.iter().position(|&i| i == idx) {
        Some(at) if back => flat[(at + n - 1) % n],
        Some(at) => flat[(at + 1) % n],
        None => flat[0],
    }
}

/// What the view needs to resolve the theme palette itself.
pub struct NotchTheme {
    pub prefs: launch_core::UserPrefs,
    pub data_dir: std::path::PathBuf,
    pub cache: std::cell::RefCell<crate::theme::ThemeCache>,
}

// --- State ------------------------------------------------------------------------------------

/// What one overlay (or the headless preview window) draws.
pub struct NotchState {
    pub settings: NotchSettings,
    pub placement: Option<SlotPlacement>,
    /// Whether this display is allowed to show anything (Settings → Show on).
    pub enabled_here: bool,
    /// Hidden while the menu bar is hidden (fullscreen Space).
    pub menu_bar_hidden: bool,
    pub caf: CafSnapshot,
    /// The Sleep Schedule routine counting down, if any.
    pub bedtime: Option<BedtimeSnap>,
    pub now_secs: i64,
    /// Pins `now_secs` (headless scenes).
    pub fixed_now: Option<i64>,
    pub toast: Option<(Toast, f64)>,
    pub queue: VecDeque<Toast>,
    pub expanded: Option<OpenedBy>,
    pub hovering: bool,
    hover_due: Option<f64>,
    leave_due: Option<f64>,
    pub focus: usize,
    pub keyboard_focus: bool,
    pub has_keys: bool,
    /// The palette the last render resolved (a `Cell`: the view resolves it from `theme`).
    pub palette: std::cell::Cell<Palette>,
    /// Theme prefs to resolve the palette from in the view (follows light/dark); `None` keeps
    /// `palette` as set (scenes, tests).
    pub theme: Option<NotchTheme>,
    pub time_24h: bool,
    pub last_copied: Option<String>,
    pub tile_hotkeys: [String; 4],
    /// Linux: Hyprland's (rounding, outer gap) while the user matches its shape.
    pub hypr_shape: Option<(f32, f32)>,
    anim: Option<Anim>,
    /// The shape as drawn now.
    pub shape: ShapeBox,
    /// The window frame last requested.
    pub frame: Option<FrameRect>,
    pulse_start: Option<f64>,
    was_ending: bool,
    /// The clock the last poll or sync saw (drives the pulse; the view reads no clocks).
    last_clock: f64,
    /// Draws a fake desktop and menu bar behind the shape (headless snapshots only).
    pub scene_backdrop: bool,
    pub commands: Option<CommandSink>,
    pub host: Option<rune::OverlayHandle<NotchState>>,
    /// Output volume (0..=1) and mute; `None` without an output device.
    pub volume: Option<f32>,
    pub muted: bool,
    /// This display's brightness, through BetterDisplay.
    pub brightness: Brightness,
    brightness_due: Option<f64>,
    /// What Music or Spotify has loaded, and the clock it was read at.
    pub now_playing: Lookup,
    now_playing_at: f64,
    /// The current track's artwork, shared by every slot and filled by `notch_host`.
    pub artwork: rune::Pixels,
    has_artwork: bool,
    /// Upcoming Calendar events for the Schedule widget.
    pub schedule: ScheduleSnap,
    /// When to read a browser tab's title again after a button press.
    player_refresh_due: Option<f64>,
    /// Linux: current hyprsunset colour temperature (kelvin), `None` when hyprsunset isn't running.
    pub night_light: Option<u32>,
    /// Target warm colour temperature when night light is toggled back on.
    pub night_light_warm: u32,
    /// Linux: active keyboard layout when at least two layouts are configured.
    pub keyboard_layout: Option<LayoutSnap>,
}

impl NotchState {
    pub fn new(palette: Palette) -> Self {
        Self {
            settings: NotchSettings::default(),
            placement: None,
            enabled_here: true,
            menu_bar_hidden: false,
            caf: CafSnapshot::default(),
            bedtime: None,
            now_secs: 0,
            fixed_now: None,
            toast: None,
            queue: VecDeque::new(),
            expanded: None,
            hovering: false,
            hover_due: None,
            leave_due: None,
            focus: FOCUS_TOGGLE,
            keyboard_focus: false,
            has_keys: false,
            palette: std::cell::Cell::new(palette),
            theme: None,
            time_24h: true,
            last_copied: None,
            tile_hotkeys: Default::default(),
            hypr_shape: None,
            anim: None,
            shape: ShapeBox {
                w: 0.0,
                h: 0.0,
                r: RADIUS,
            },
            frame: None,
            pulse_start: None,
            was_ending: false,
            last_clock: 0.0,
            scene_backdrop: false,
            commands: None,
            host: None,
            volume: None,
            muted: false,
            brightness: Brightness::Unknown,
            brightness_due: None,
            now_playing: Lookup::Nothing,
            now_playing_at: 0.0,
            artwork: rune::Pixels::new(),
            has_artwork: false,
            schedule: ScheduleSnap::default(),
            player_refresh_due: None,
            night_light: None,
            night_light_warm: launch_core::DEFAULT_NIGHT_LIGHT_KELVIN,
            keyboard_layout: None,
        }
    }

    fn refresh_now(&mut self) {
        self.now_secs = self
            .fixed_now
            .unwrap_or_else(launch_clipboard::now_unix_secs);
    }

    fn is_pill(&self) -> bool {
        matches!(
            self.placement,
            Some(SlotPlacement {
                anchor: Anchor::Pill { .. },
                ..
            })
        )
    }

    fn is_edge(&self) -> bool {
        matches!(
            self.placement,
            Some(SlotPlacement {
                anchor: Anchor::Edge { .. },
                ..
            })
        )
    }

    fn edge_position(&self) -> NotchPosition {
        match self.placement.map(|p| p.anchor) {
            Some(Anchor::Edge { edge, .. }) => edge,
            _ => NotchPosition::Top,
        }
    }

    fn is_vertical_edge(&self) -> bool {
        matches!(
            self.edge_position(),
            NotchPosition::Left | NotchPosition::Right
        )
    }

    fn side_panel_height(&self) -> f32 {
        let tiles = self.settings.panel_tiles().len();
        let night_h = if self.night_light.is_some() {
            MEDIA_H + SIDE_GAP
        } else {
            0.0
        };
        let mut heights: Vec<f32> = self
            .settings
            .panel_widgets()
            .into_iter()
            .filter_map(|w| match w {
                NotchWidget::Caffeinate => {
                    Some(CARD_H + SIDE_CHIPS_H + SIDE_DISPLAY_H + 2.0 * SIDE_GAP)
                }
                NotchWidget::NowPlaying => self.has_player_card().then_some(NOW_H),
                NotchWidget::Schedule => Some(schedule_height(&self.schedule)),
                NotchWidget::Sound => Some(2.0 * MEDIA_H + SIDE_GAP + night_h),
                NotchWidget::QuickLaunch if tiles == 0 => None,
                NotchWidget::QuickLaunch => {
                    let rows = tiles.div_ceil(2) as f32;
                    Some(rows * SIDE_TILE_H + (rows - 1.0) * SIDE_TILE_GAP)
                }
                NotchWidget::LastCopied => Some(LAST_H),
            })
            .collect();
        if self.keyboard_layout.is_some() {
            heights.push(MEDIA_H);
        }
        if self.shows_bedtime_card() {
            heights.insert(0, CARD_H);
        }
        PILL_PANEL_TOP + stacked(&heights, SIDE_GAP) + PANEL_BOTTOM
    }

    /// Whether the expanded panel starts with the Sleep Schedule card.
    fn shows_bedtime_card(&self) -> bool {
        self.bedtime
            .as_ref()
            .is_some_and(|b| b.run_at > self.now_secs)
    }

    /// What the collapsed shape shows now.
    pub fn face(&self) -> Face {
        if let Some((toast, _)) = &self.toast {
            return Face::Toast(toast.clone());
        }
        if let Some(b) = self.bedtime.as_ref().filter(|b| b.run_at > self.now_secs) {
            return Face::Bedtime {
                remaining: b.remaining_secs(self.now_secs),
                fraction: b.fraction_left(self.now_secs),
            };
        }
        if self.settings.show_caffeinate && self.caf.is_active_at(self.now_secs) {
            let remaining = self.caf.remaining_secs(self.now_secs);
            return Face::Caffeinate {
                remaining,
                fraction: self.caf.fraction_left(self.now_secs),
                ending: remaining.is_some_and(|r| r <= ENDING_SECS),
            };
        }
        Face::Idle
    }

    fn panel_height(&self) -> f32 {
        if self.is_vertical_edge() {
            return self.side_panel_height();
        }
        let top = if self.is_pill() || self.is_edge() {
            PILL_PANEL_TOP
        } else {
            PANEL_TOP
        };
        let tiles = self.settings.panel_tiles().len();
        let night_h = if self.night_light.is_some() {
            MEDIA_H + SIDE_GAP
        } else {
            0.0
        };
        let mut heights: Vec<f32> = self
            .settings
            .panel_widgets()
            .into_iter()
            .filter_map(|w| match w {
                NotchWidget::Caffeinate => Some(CARD_H + SECTION_GAP + CHIPS_H),
                NotchWidget::NowPlaying => self.has_player_card().then_some(NOW_H),
                NotchWidget::Schedule => Some(schedule_height(&self.schedule)),
                NotchWidget::Sound => Some(MEDIA_H + night_h),
                NotchWidget::QuickLaunch if tiles == 0 => None,
                NotchWidget::QuickLaunch => Some(TILES_H),
                NotchWidget::LastCopied => Some(LAST_H),
            })
            .collect();
        if self.keyboard_layout.is_some() {
            heights.push(MEDIA_H);
        }
        if self.shows_bedtime_card() {
            heights.insert(0, CARD_H);
        }
        top + stacked(&heights, SECTION_GAP) + PANEL_BOTTOM
    }

    fn focus_rows(&self) -> Vec<Vec<usize>> {
        focus_rows_for(
            &self.settings,
            self.is_vertical_edge(),
            matches!(self.now_playing, Lookup::Track(_)),
            &self.schedule,
            self.night_light.is_some(),
            self.keyboard_layout.is_some(),
        )
    }

    /// Upcoming events from `notch_host`. Resizes the panel when the list grows or shrinks.
    pub fn set_schedule(&mut self, snap: ScheduleSnap, tx: &mut Tx) {
        let resize = schedule_height(&self.schedule) != schedule_height(&snap);
        self.schedule = snap;
        if resize && self.expanded.is_some() {
            self.sync(tx);
        }
    }

    /// Whether the now-playing card takes room: a track, or a permission note to show.
    fn has_player_card(&self) -> bool {
        !matches!(self.now_playing, Lookup::Nothing)
    }

    fn send(&self, cmd: NotchCommand) {
        if let Some(sink) = &self.commands {
            sink(cmd);
        }
    }

    /// What Music or Spotify has loaded, from `notch_host`. `clock` is when it was read, so
    /// the elapsed time can run on while the panel is open.
    pub fn set_now_playing(&mut self, lookup: Lookup, clock: f64, tx: &mut Tx) {
        let resize = self.has_player_card() != !matches!(lookup, Lookup::Nothing);
        self.now_playing = lookup;
        self.now_playing_at = clock;
        if self.expanded.is_some() && matches!(self.now_playing, Lookup::Track(ref t) if t.playing)
        {
            tx.wake_after(Duration::from_secs(1));
        }
        if resize {
            self.sync(tx);
        }
    }

    /// Whether `notch_host` has artwork for the current track in [`NotchState::artwork`].
    pub fn set_has_artwork(&mut self, has: bool) {
        self.has_artwork = has;
    }

    /// A player says its track or state changed: ask again if the panel is showing.
    pub fn on_player_changed(&mut self) {
        if self.expanded.is_some() && self.settings.shows(NotchWidget::NowPlaying) {
            self.send(NotchCommand::RefreshNowPlaying);
        }
    }

    /// Seconds into the track now, counting on from when it was read while it plays.
    fn track_position(&self, t: &Track) -> f64 {
        let run = if t.playing {
            (self.last_clock - self.now_playing_at).max(0.0)
        } else {
            0.0
        };
        let pos = t.position + run;
        if t.duration > 0.0 {
            pos.min(t.duration)
        } else {
            pos
        }
    }

    fn player_control(&mut self, control: Control) {
        let Lookup::Track(t) = &mut self.now_playing else {
            return;
        };
        let player = t.player;
        if !t.exact {
            // A browser tab says nothing when it changes: read its title again shortly.
            self.player_refresh_due = Some(self.last_clock + TAB_REFRESH_SECS);
        } else if control == Control::PlayPause {
            // Show the new state now; the player's change notification confirms it.
            t.position = (t.position
                + if t.playing {
                    (self.last_clock - self.now_playing_at).max(0.0)
                } else {
                    0.0
                })
            .min(if t.duration > 0.0 {
                t.duration
            } else {
                f64::MAX
            });
            t.playing = !t.playing;
            self.now_playing_at = self.last_clock;
        }
        self.send(NotchCommand::Player(player, control));
    }

    /// Where keyboard focus starts when the panel opens: its first control.
    fn first_focus(&self) -> usize {
        self.focus_rows().first().map_or(FOCUS_TOGGLE, |r| r[0])
    }

    fn display_id(&self) -> Option<u32> {
        self.placement.map(|p| p.display_id)
    }

    /// The panel just opened: refresh volume and ask for this display's brightness.
    fn on_opened(&mut self, clock: f64, tx: &mut Tx) {
        if cfg!(target_os = "linux") {
            self.send(NotchCommand::RefreshLayout);
        }
        if self.settings.shows(NotchWidget::NowPlaying) {
            self.send(NotchCommand::RefreshNowPlaying);
        }
        if self.settings.shows(NotchWidget::Schedule) {
            self.send(NotchCommand::RefreshSchedule);
        }
        if !self.settings.shows(NotchWidget::Sound) {
            return;
        }
        let Some(display_id) = self.display_id() else {
            return;
        };
        if !matches!(self.brightness, Brightness::Level(_)) {
            self.brightness = Brightness::Asking;
        }
        let due = clock + BRIGHTNESS_REPLY_SECS;
        self.brightness_due = Some(due);
        tx.wake_at(due);
        if let Some(sink) = &self.commands {
            sink(NotchCommand::RefreshMedia { display_id });
        }
    }

    pub fn set_volume_state(&mut self, volume: Option<f32>, muted: bool) {
        self.volume = volume;
        self.muted = muted;
    }

    /// BetterDisplay answered for `display_id`; other slots ignore it.
    pub fn set_brightness_reply(&mut self, display_id: u32, level: f32) {
        if self.display_id() == Some(display_id) {
            self.brightness = Brightness::Level(level);
            self.brightness_due = None;
        }
    }

    /// A slider was moved (pointer or keys): apply it now and tell the system.
    pub fn set_volume_level(&mut self, level: f32) {
        let level = level.clamp(0.0, 1.0);
        if self.volume == Some(level) && !self.muted {
            return;
        }
        self.volume = Some(level);
        let unmute = self.muted && level > 0.0;
        if unmute {
            self.muted = false;
        }
        if let Some(sink) = &self.commands {
            sink(NotchCommand::SetVolume(level));
            if unmute {
                sink(NotchCommand::SetMuted(false));
            }
        }
    }

    pub fn toggle_mute(&mut self) {
        if self.volume.is_none() {
            return;
        }
        self.muted = !self.muted;
        if let Some(sink) = &self.commands {
            sink(NotchCommand::SetMuted(self.muted));
        }
    }

    pub fn set_brightness_level(&mut self, level: f32) {
        let level = level.clamp(0.0, 1.0);
        let (Brightness::Level(current), Some(display_id)) = (self.brightness, self.display_id())
        else {
            return;
        };
        if (current - level).abs() < 0.005 {
            return;
        }
        self.brightness = Brightness::Level(level);
        if let Some(sink) = &self.commands {
            sink(NotchCommand::SetBrightness { display_id, level });
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_night_light_state(&mut self, kelvin: Option<u32>, tx: &mut Tx) {
        let resize = self.night_light.is_some() != kelvin.is_some();
        self.night_light = kelvin;
        if let Some(k) = kelvin.filter(|&k| k < NIGHT_LIGHT_NEUTRAL) {
            self.night_light_warm = k.clamp(NIGHT_LIGHT_MIN, NIGHT_LIGHT_NEUTRAL - 100);
        }
        if resize && self.expanded.is_some() {
            self.sync(tx);
        }
    }

    pub fn toggle_night_light(&mut self) {
        let Some(cur) = self.night_light else {
            return;
        };
        let next = if cur < NIGHT_LIGHT_NEUTRAL {
            NIGHT_LIGHT_NEUTRAL
        } else {
            self.night_light_warm
                .clamp(NIGHT_LIGHT_MIN, NIGHT_LIGHT_NEUTRAL - 100)
        };
        self.night_light = Some(next);
        self.send(NotchCommand::SetNightLight(next));
    }

    pub fn set_night_light_fraction(&mut self, frac: f32) {
        if self.night_light.is_none() {
            return;
        }
        let next = kelvin_for_fraction(frac);
        if self.night_light == Some(next) {
            return;
        }
        self.night_light = Some(next);
        if next < NIGHT_LIGHT_NEUTRAL {
            self.night_light_warm = next;
        }
        self.send(NotchCommand::SetNightLight(next));
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_keyboard_layout(&mut self, layout: Option<LayoutSnap>, tx: &mut Tx) {
        let resize = self.keyboard_layout.is_some() != layout.is_some();
        self.keyboard_layout = layout;
        if resize && self.expanded.is_some() {
            self.sync(tx);
        }
    }

    pub fn cycle_keyboard_layout(&mut self) {
        if self.keyboard_layout.is_some() {
            self.send(NotchCommand::CycleKeyboardLayout);
        }
    }

    /// The shape this slot should settle on, or `None` when it shows nothing.
    /// The open panel's corner radius: Hyprland's rounding when matched (kept within reach of
    /// the content's own corners), else the notch's own.
    fn panel_radius(&self) -> f32 {
        self.hypr_shape.map_or(PANEL_RADIUS, |(rounding, _)| {
            rounding.clamp(0.0, PANEL_RADIUS)
        })
    }

    pub fn target_box(&self) -> Option<ShapeBox> {
        let placement = self.placement?;
        if !self.settings.enabled || !self.enabled_here || self.menu_bar_hidden {
            return None;
        }
        let face = self.face();
        match placement.anchor {
            Anchor::Notch { width, height, .. } => Some(if self.expanded.is_some() {
                ShapeBox {
                    w: PANEL_W.max(width + 2.0 * WING),
                    h: self.panel_height(),
                    r: self.panel_radius(),
                }
            } else {
                let w = match face {
                    Face::Idle => width,
                    Face::Caffeinate { .. } | Face::Bedtime { .. } => width + 2.0 * WING,
                    Face::Toast(_) => width + 2.0 * TOAST_WING,
                };
                ShapeBox {
                    w,
                    h: height,
                    r: RADIUS,
                }
            }),
            Anchor::Pill { .. } => {
                if self.expanded.is_some() {
                    Some(ShapeBox {
                        w: PANEL_W,
                        h: self.panel_height(),
                        r: self.panel_radius(),
                    })
                } else if cfg!(target_os = "linux")
                    && self.settings.without_notch == NotchWithoutNotch::Hide
                {
                    // Linux "panel only": nothing at rest, no status pill.
                    None
                } else {
                    match face {
                        Face::Idle => None,
                        Face::Caffeinate { .. } | Face::Bedtime { .. } => Some(ShapeBox {
                            w: PILL.0,
                            h: PILL.1,
                            r: PILL.1 / 2.0,
                        }),
                        Face::Toast(_) => Some(ShapeBox {
                            w: PILL_TOAST_W,
                            h: PILL.1,
                            r: PILL.1 / 2.0,
                        }),
                    }
                }
            }
            Anchor::Edge { edge, .. } => {
                let vertical = matches!(edge, NotchPosition::Left | NotchPosition::Right);
                if self.expanded.is_some() {
                    Some(ShapeBox {
                        w: if vertical { SIDE_PANEL_W } else { PANEL_W },
                        h: self.panel_height(),
                        r: self.panel_radius(),
                    })
                } else if vertical {
                    Some(match face {
                        Face::Idle => ShapeBox {
                            w: EDGE_TAB_THICK,
                            h: EDGE_TAB_LEN_V,
                            r: EDGE_TAB_RADIUS,
                        },
                        Face::Caffeinate { .. } | Face::Bedtime { .. } => ShapeBox {
                            w: SIDE_CAF_SIZE.0,
                            h: SIDE_CAF_SIZE.1,
                            r: RADIUS,
                        },
                        Face::Toast(_) => ShapeBox {
                            w: SIDE_TOAST_SIZE.0,
                            h: SIDE_TOAST_SIZE.1,
                            r: RADIUS,
                        },
                    })
                } else {
                    Some(match face {
                        Face::Idle => ShapeBox {
                            w: EDGE_TAB_LEN_H,
                            h: EDGE_TAB_THICK,
                            r: EDGE_TAB_RADIUS,
                        },
                        Face::Caffeinate { .. } | Face::Bedtime { .. } => ShapeBox {
                            w: BOTTOM_CAF_SIZE.0,
                            h: BOTTOM_CAF_SIZE.1,
                            r: RADIUS,
                        },
                        Face::Toast(_) => ShapeBox {
                            w: BOTTOM_TOAST_SIZE.0,
                            h: BOTTOM_TOAST_SIZE.1,
                            r: RADIUS,
                        },
                    })
                }
            }
        }
    }

    /// The window rect that holds `b` on this slot's display.
    pub fn frame_for(&self, b: ShapeBox) -> Option<FrameRect> {
        let placement = self.placement?;
        let w = b.w.round();
        let h = b.h.round();
        match placement.anchor {
            Anchor::Notch { x, width, .. } => Some(FrameRect {
                x: (x + width / 2.0 - w / 2.0).round(),
                y: 0.0,
                w,
                h,
            }),
            Anchor::Pill {
                screen_w,
                menu_bar,
                alignment,
            } => Some(FrameRect {
                x: along_edge(screen_w, w, alignment),
                y: menu_bar
                    + self
                        .hypr_shape
                        .map_or(PILL_GAP, |(_, gap)| gap.clamp(0.0, 40.0)),
                w,
                h,
            }),
            Anchor::Edge {
                edge,
                alignment,
                screen_w,
                screen_h,
                menu_bar,
            } => {
                let frac = alignment_frac(alignment);
                let (x, y) = match edge {
                    NotchPosition::Top | NotchPosition::Bottom => {
                        let x = along_edge(screen_w, w, alignment);
                        let y = if edge == NotchPosition::Top {
                            0.0
                        } else {
                            (screen_h - h).max(0.0).round()
                        };
                        (x, y)
                    }
                    NotchPosition::Left | NotchPosition::Right => {
                        let usable_top = menu_bar;
                        let min_y = usable_top + EDGE_MARGIN;
                        let max_y = (screen_h - h - EDGE_MARGIN).max(min_y);
                        let cy = usable_top + (screen_h - usable_top).max(0.0) * frac;
                        let y = (cy - h / 2.0).clamp(min_y, max_y).round();
                        let x = if edge == NotchPosition::Left {
                            0.0
                        } else {
                            (screen_w - w).max(0.0).round()
                        };
                        (x, y)
                    }
                };
                Some(FrameRect { x, y, w, h })
            }
        }
    }

    /// Re-targets the shape after any state change: starts the spring, grows the window first
    /// (shrinking it only once the spring lands, see `poll`), and shows or hides the slot.
    pub fn sync(&mut self, tx: &mut Tx) {
        self.refresh_now();
        let clock = tx.clock();
        self.last_clock = clock;
        let ending = matches!(self.face(), Face::Caffeinate { ending: true, .. });
        if ending && !self.was_ending {
            self.pulse_start = Some(clock);
            tx.wake_after(Duration::ZERO);
        }
        self.was_ending = ending;

        let Some(target) = self.target_box() else {
            self.anim = None;
            self.hide();
            return;
        };
        let target = target.rounded();
        let current_target = self.anim.map_or(self.shape, |a| a.to);
        let shown = self.frame.is_some();
        if !shown {
            // Appearing: start from the notch (or a narrower pill) and grow.
            let from = match self.placement.map(|p| p.anchor) {
                Some(Anchor::Notch { width, height, .. }) => ShapeBox {
                    w: width,
                    h: height,
                    r: RADIUS,
                },
                Some(Anchor::Edge {
                    edge: NotchPosition::Left | NotchPosition::Right,
                    ..
                }) => ShapeBox {
                    w: EDGE_TAB_THICK,
                    h: EDGE_TAB_LEN_V,
                    r: EDGE_TAB_RADIUS,
                },
                Some(Anchor::Edge { .. }) => ShapeBox {
                    w: EDGE_TAB_LEN_H,
                    h: EDGE_TAB_THICK,
                    r: EDGE_TAB_RADIUS,
                },
                _ => ShapeBox {
                    w: target.w * 0.6,
                    ..target
                },
            };
            self.shape = from;
            self.start_anim(from, target, clock, tx);
            self.apply_frame(ShapeBox::union(from, target));
            self.show();
        } else if current_target != target {
            let from = self.shape;
            self.start_anim(from, target, clock, tx);
            self.apply_frame(ShapeBox::union(from, target));
        } else if self.anim.is_none() {
            // Same target, but the placement may have moved (display change).
            self.apply_frame(target);
        }
        self.schedule_tick(tx);
    }

    fn start_anim(&mut self, from: ShapeBox, to: ShapeBox, clock: f64, tx: &mut Tx) {
        if from == to {
            self.anim = None;
            self.shape = to;
            return;
        }
        self.anim = Some(Anim {
            from,
            to,
            start: clock,
        });
        tx.wake_after(Duration::ZERO);
    }

    fn apply_frame(&mut self, b: ShapeBox) {
        let Some(frame) = self.frame_for(b) else {
            return;
        };
        if self.frame == Some(frame) {
            return;
        }
        self.frame = Some(frame);
        if let (Some(host), Some(_placement)) = (&self.host, self.placement) {
            // On Linux the layer surface is made again on every show with no output named, so
            // the compositor puts it on the focused monitor (the one `refresh_displays` sized).
            // On Windows the island is on the primary display, Rune's default target.
            #[cfg(target_os = "macos")]
            host.set_display(rune::DisplayTarget::Native(rune::NativeDisplayId::MacOS(
                _placement.display_id,
            )));
            host.set_placement(Some(rune::OverlayPlacement::Rect {
                x: frame.x,
                y: frame.y,
                width: frame.w,
                height: frame.h,
            }));
        }
    }

    fn show(&mut self) {
        if let Some(host) = &self.host {
            host.set_input(rune::OverlayInput::All);
            host.show();
        }
    }

    fn hide(&mut self) {
        if self.frame.take().is_some()
            && let Some(host) = &self.host
        {
            host.release_keys();
            host.hide();
        }
        self.has_keys = false;
    }

    /// Asks for one wake when the countdown's minute label next changes. Nothing while idle or
    /// until-stopped.
    fn schedule_tick(&self, tx: &mut Tx) {
        if self.fixed_now.is_some() {
            return;
        }
        let remaining = match self.face() {
            Face::Caffeinate {
                remaining: Some(r), ..
            }
            | Face::Bedtime { remaining: r, .. } => Some(r),
            _ => None,
        };
        if let Some(r) = remaining {
            let r = r.max(0);
            let next = if r > 60 {
                // The label shows ceil(r/60) minutes; it changes when r crosses a multiple of 60.
                let rem = r % 60;
                if rem == 0 { 60 } else { rem }
            } else {
                r.max(1)
            };
            tx.wake_after(Duration::from_secs(next as u64));
        }
    }

    /// Rune's poll: steps the spring and fires due timers. Returns whether to commit.
    pub fn poll(&mut self, clock: f64, tx: &mut Tx) -> bool {
        let mut changed = false;
        let mut resync = false;
        self.last_clock = clock;

        if let Some(anim) = self.anim {
            let t = spring(clock - anim.start);
            self.shape = ShapeBox::lerp(anim.from, anim.to, t);
            changed = true;
            if t >= 1.0 {
                self.shape = anim.to;
                self.anim = None;
                // Landed: shrink the window to the shape so nothing beyond it takes clicks.
                self.apply_frame(anim.to);
            } else {
                tx.wake_after(Duration::ZERO);
            }
        }

        if let Some(start) = self.pulse_start {
            if clock - start >= PULSE_SECS {
                self.pulse_start = None;
            } else {
                tx.wake_after(Duration::ZERO);
            }
            changed = true;
        }

        if let Some((_, until)) = &self.toast {
            if clock >= *until {
                self.toast = self.queue.pop_front().map(|t| (t, clock + TOAST_SECS));
                if let Some((_, until)) = &self.toast {
                    tx.wake_at(*until);
                }
                resync = true;
            } else {
                tx.wake_at(*until);
            }
        }

        if let Some(due) = self.hover_due {
            if !self.hovering {
                self.hover_due = None;
            } else if clock >= due {
                self.hover_due = None;
                if self.expanded.is_none() {
                    self.expanded = Some(OpenedBy::Hover);
                    self.focus = self.first_focus();
                    self.keyboard_focus = false;
                    self.on_opened(clock, tx);
                    resync = true;
                }
            } else {
                tx.wake_at(due);
            }
        }

        if let Some(due) = self.brightness_due {
            if clock >= due {
                self.brightness_due = None;
                if self.brightness == Brightness::Asking {
                    self.brightness = Brightness::NoReply;
                    changed = true;
                }
            } else {
                tx.wake_at(due);
            }
        }

        if let Some(due) = self.player_refresh_due {
            if self.expanded.is_none() {
                self.player_refresh_due = None;
            } else if clock >= due {
                self.player_refresh_due = None;
                self.send(NotchCommand::RefreshNowPlaying);
            } else {
                tx.wake_at(due);
            }
        }

        // The elapsed time runs on once a second, only while the panel shows a playing track.
        if self.expanded.is_some()
            && self.settings.shows(NotchWidget::NowPlaying)
            && matches!(&self.now_playing, Lookup::Track(t) if t.playing)
        {
            changed = true;
            tx.wake_after(Duration::from_secs(1));
        }

        if let Some(due) = self.leave_due {
            if self.hovering || self.expanded.is_none() {
                self.leave_due = None;
            } else if clock >= due {
                self.leave_due = None;
                self.collapse_inner(true);
                resync = true;
            } else {
                tx.wake_at(due);
            }
        }

        // Minute ticks and session expiry land here too.
        let before = self.now_secs;
        self.refresh_now();
        if before / 60 != self.now_secs / 60
            || self.caf.deadline.is_some_and(|d| d <= self.now_secs)
            || self
                .bedtime
                .as_ref()
                .is_some_and(|b| b.run_at <= self.now_secs)
        {
            resync = true;
        }

        if resync {
            self.sync(tx);
            changed = true;
        }
        changed
    }

    pub fn set_caffeinate(&mut self, caf: CafSnapshot, tx: &mut Tx) {
        self.caf = caf;
        self.sync(tx);
    }

    pub fn set_bedtime(&mut self, bedtime: Option<BedtimeSnap>, tx: &mut Tx) {
        if self.bedtime == bedtime {
            return;
        }
        self.bedtime = bedtime;
        self.sync(tx);
    }

    pub fn push_toast(&mut self, toast: Toast, tx: &mut Tx) {
        if self.toast.is_none() {
            let until = tx.clock() + TOAST_SECS;
            self.toast = Some((toast, until));
            tx.wake_at(until);
        } else {
            if self.queue.len() >= MAX_QUEUED_TOASTS {
                self.queue.pop_front();
            }
            self.queue.push_back(toast);
        }
        self.sync(tx);
    }

    /// The pointer entered or left the overlay (from the `NSTrackingArea`).
    pub fn set_hover(&mut self, inside: bool, tx: &mut Tx) {
        self.hovering = inside;
        let clock = tx.clock();
        if inside {
            self.leave_due = None;
            if self.expanded.is_none()
                && self.settings.open_on == NotchOpenOn::Hover
                && self.target_box().is_some()
            {
                let due = clock + HOVER_DWELL;
                self.hover_due = Some(due);
                tx.wake_at(due);
            }
        } else {
            self.hover_due = None;
            if self.expanded.is_some() {
                let due = clock + LEAVE_GRACE;
                self.leave_due = Some(due);
                tx.wake_at(due);
            }
        }
    }

    pub fn expand(&mut self, by: OpenedBy, tx: &mut Tx) {
        if self.target_box().is_none() && !self.is_pill() {
            return;
        }
        self.expanded = Some(by);
        self.focus = self.first_focus();
        // The Windows island never takes keys (see `notch_host::install`): no focus ring there.
        self.keyboard_focus = by == OpenedBy::Hotkey && !cfg!(target_os = "windows");
        self.hover_due = None;
        if self.keyboard_focus
            && let Some(host) = &self.host
        {
            host.request_keys();
        }
        self.on_opened(tx.clock(), tx);
        self.sync(tx);
    }

    fn collapse_inner(&mut self, release_focus: bool) {
        self.expanded = None;
        self.keyboard_focus = false;
        self.leave_due = None;
        self.hover_due = None;
        if self.has_keys {
            if let Some(host) = &self.host {
                host.release_keys();
            }
            self.has_keys = false;
            if release_focus && !cfg!(test) && !rune::is_headless() {
                launch_snippets::deactivate_if_panel_key();
            }
        }
    }

    pub fn collapse(&mut self, tx: &mut Tx) {
        self.collapse_with_focus(tx, true);
    }

    fn collapse_with_focus(&mut self, tx: &mut Tx, release_focus: bool) {
        if self.expanded.is_none() {
            return;
        }
        self.collapse_inner(release_focus);
        self.sync(tx);
    }

    pub fn on_focus(&mut self, focused: bool, tx: &mut Tx) {
        self.has_keys = focused;
        if !focused {
            // A click outside: the panel lost the keys.
            self.collapse(tx);
        } else if self.expanded.is_none() {
            // A collapsed notch never takes keyboard input. If AppKit handed key-window status to
            // this visible panel after another Launch panel hid, release focus immediately so
            // keystrokes and synthetic pastes reach the active app instead.
            self.has_keys = false;
            if !cfg!(test) && !rune::is_headless() {
                launch_snippets::deactivate_if_panel_key();
            }
        }
    }

    fn run(&mut self, cmd: NotchCommand, tx: &mut Tx) {
        let opens_launcher = matches!(cmd, NotchCommand::Open(_) | NotchCommand::OpenMySchedule);
        let closes = opens_launcher
            || matches!(
                cmd,
                NotchCommand::PasteLastCopied | NotchCommand::OpenScheduleEvent(_)
            );
        if closes {
            self.collapse_with_focus(tx, !opens_launcher);
        }
        if let Some(sink) = &self.commands {
            sink(cmd);
        }
    }

    fn activate(&mut self, idx: usize, tx: &mut Tx) {
        let cmd = match idx {
            FOCUS_TOGGLE => NotchCommand::ToggleCaffeinate,
            i if (FOCUS_CHIP0..FOCUS_DISPLAY).contains(&i) => {
                NotchCommand::StartCaffeinate(DURATION_CHIPS[i - FOCUS_CHIP0].1)
            }
            FOCUS_DISPLAY => NotchCommand::SetKeepDisplay(!self.caf.keep_display),
            i if (FOCUS_TILE0..FOCUS_PASTE).contains(&i) => {
                NotchCommand::Open(QUICK_TARGETS[i - FOCUS_TILE0])
            }
            FOCUS_VOLUME => {
                self.focus = idx;
                self.toggle_mute();
                return;
            }
            FOCUS_BRIGHTNESS => {
                self.focus = idx;
                return;
            }
            FOCUS_NIGHT_LIGHT => {
                self.focus = idx;
                self.toggle_night_light();
                return;
            }
            FOCUS_LAYOUT => {
                self.focus = idx;
                self.cycle_keyboard_layout();
                return;
            }
            FOCUS_PREV | FOCUS_PLAY | FOCUS_NEXT => {
                self.focus = idx;
                self.player_control(match idx {
                    FOCUS_PREV => Control::Previous,
                    FOCUS_NEXT => Control::Next,
                    _ => Control::PlayPause,
                });
                return;
            }
            FOCUS_SCHEDULE => match self.schedule.access {
                ScheduleAccess::NeedPrompt => NotchCommand::RequestCalendarAccess,
                _ => NotchCommand::OpenMySchedule,
            },
            i if (FOCUS_SCHED0..FOCUS_SCHED0 + SCHEDULE_MAX).contains(&i) => {
                NotchCommand::OpenScheduleEvent((i - FOCUS_SCHED0) as u8)
            }
            _ => NotchCommand::PasteLastCopied,
        };
        self.focus = idx;
        self.run(cmd, tx);
    }

    /// Keyboard in the expanded panel: arrows move focus, Enter activates, Esc closes.
    pub fn on_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.expanded.is_none() {
            return false;
        }
        // On a slider, left and right change its value instead of moving focus.
        let slider_dir = match ev.key {
            Key::Left => -1,
            Key::Right => 1,
            _ => 0,
        };
        if slider_dir != 0 && self.settings.shows(NotchWidget::Sound) {
            if self.focus == FOCUS_VOLUME {
                let level = step_level(self.volume.unwrap_or(0.0), slider_dir, VOLUME_STEP);
                self.set_volume_level(level);
                self.keyboard_focus = true;
                return true;
            }
            if self.focus == FOCUS_BRIGHTNESS
                && let Brightness::Level(current) = self.brightness
            {
                self.set_brightness_level(step_level(current, slider_dir, BRIGHTNESS_STEP));
                self.keyboard_focus = true;
                return true;
            }
            if self.focus == FOCUS_NIGHT_LIGHT
                && let Some(kelvin) = self.night_light
            {
                let delta = -(slider_dir * NIGHT_LIGHT_STEP as i32);
                let next = (kelvin as i32 + delta)
                    .clamp(NIGHT_LIGHT_MIN as i32, NIGHT_LIGHT_NEUTRAL as i32)
                    as u32;
                self.night_light = Some(next);
                if next < NIGHT_LIGHT_NEUTRAL {
                    self.night_light_warm = next;
                }
                self.send(NotchCommand::SetNightLight(next));
                self.keyboard_focus = true;
                return true;
            }
        }
        let (dx, dy) = match ev.key {
            Key::Left => (-1, 0),
            Key::Right => (1, 0),
            Key::Up => (0, -1),
            Key::Down => (0, 1),
            Key::Tab => {
                self.focus = tab_focus(&self.focus_rows(), self.focus, ev.mods.shift);
                self.keyboard_focus = true;
                return true;
            }
            Key::Enter => {
                // The focused control's widget may have been hidden while the panel was open.
                if focus_row_in(&self.focus_rows(), self.focus).is_some() {
                    self.activate(self.focus, tx);
                }
                return true;
            }
            Key::Escape => {
                self.collapse(tx);
                return true;
            }
            _ => return false,
        };
        self.focus = move_focus_in(&self.focus_rows(), self.focus, dx, dy);
        self.keyboard_focus = true;
        true
    }

    fn ending_glow(&self, clock_progress: Option<f32>) -> f32 {
        // Steady 1 px glow; one brighter pulse when the session enters its last five minutes.
        match clock_progress {
            Some(t) => 0.45 + 0.55 * (t * PI).sin(),
            None => 0.45,
        }
    }
}

/// Minutes label: `42m`, `1h 05m` for long sessions, `<1m` under a minute.
pub fn remaining_label(secs: i64) -> String {
    let mins = (secs.max(0) + 59) / 60;
    if secs <= 0 {
        "0m".to_owned()
    } else if mins >= 100 {
        format!("{}h {:02}m", mins / 60, mins % 60)
    } else {
        format!("{mins}m")
    }
}

fn clock_label(unix: i64, time_24h: bool) -> String {
    let Ok(ts) = jiff::Timestamp::from_second(unix) else {
        return String::new();
    };
    let zoned = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
    if time_24h {
        zoned.strftime("%H:%M").to_string()
    } else {
        zoned.strftime("%-I:%M %p").to_string()
    }
}

// --- View -------------------------------------------------------------------------------------

const BLACK: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn with_alpha(c: Color, a: f32) -> Color {
    Color { a: c.a * a, ..c }
}

fn label(s: impl Into<String>, size: f32, weight: f32, color: Color) -> El {
    text(s.into())
        .font(TextStyle::new(size, weight).features("'tnum' 1"))
        .color(color)
        .shrink()
}

fn ring_svg(fraction: f32) -> String {
    // Arc from 12 o'clock clockwise, in a 24×24 box with radius 9.
    let f = fraction.clamp(0.0, 0.9999);
    let a = f * 2.0 * PI;
    let (cx, cy, r) = (12.0_f32, 12.0_f32, 9.0_f32);
    let (x0, y0) = (cx, cy - r);
    let (x1, y1) = (cx + r * a.sin(), cy - r * a.cos());
    let large = if f > 0.5 { 1 } else { 0 };
    format!("M {x0} {y0} A {r} {r} 0 {large} 1 {x1} {y1}")
}

fn progress_ring(fraction: f32, size: f32, color: Color) -> El {
    let stroke = (size * 2.2 / 24.0).max(1.6);
    let track = Shape::new().view_box(24.0, 24.0).stroke_svg(
        "M 21 12 A 9 9 0 1 0 3 12 A 9 9 0 1 0 21 12 Z",
        stroke,
        LineCap::Round,
        with_alpha(color, 0.25),
    );
    let arc = Shape::new().view_box(24.0, 24.0).stroke_svg(
        &ring_svg(fraction),
        stroke,
        LineCap::Round,
        color,
    );
    el().size(size, size)
        .shrink()
        .shape(track)
        .child(el().size(size, size).absolute(0.0, 0.0).shape(arc))
}

/// The two wings beside the notch, the pill's single row, or a side-edge indicator.
fn collapsed_content(s: &NotchState, b: ShapeBox, nc: &NotchColors) -> El {
    let (notch_w, h) = match s.placement.map(|p| p.anchor) {
        Some(Anchor::Notch { width, height, .. }) => (width, height),
        _ => (0.0, b.h),
    };
    let vertical = s.is_vertical_edge();
    let (left, right): (El, El) = match s.face() {
        Face::Idle => {
            if !s.is_edge() {
                return el();
            }
            let grabber_color = if s.hovering {
                nc.grabber_hover
            } else {
                nc.grabber
            };
            let grabber = if vertical {
                el().w(3.0).h(32.0).radius(1.5).fill(grabber_color)
            } else {
                el().w(36.0).h(3.0).radius(1.5).fill(grabber_color)
            };
            return el().w(b.w).h(b.h).center().child(grabber);
        }
        Face::Caffeinate {
            remaining,
            fraction,
            ending,
        } => {
            let cup = render_glyph(
                Glyph::Cup,
                if vertical { 15.0 } else { 16.0 },
                nc.caffeinate,
            );
            if vertical {
                let mut stack = col().gap(6.0).center().child(cup);
                stack = match remaining {
                    None => stack.child(label("∞", 15.0, 500.0, nc.text)),
                    Some(r) => {
                        let color = if ending { nc.danger } else { nc.text };
                        let ring_color = if ending { nc.danger } else { nc.caffeinate };
                        stack
                            .child(progress_ring(fraction, 14.0, ring_color))
                            .child(label(remaining_label(r), 11.0, 600.0, color))
                    }
                };
                return el().w(b.w).h(b.h).center().child(stack);
            }
            let right = match remaining {
                None => row().child(label("∞", 16.0, 500.0, nc.text)),
                Some(r) => {
                    let color = if ending { nc.danger } else { nc.text };
                    row()
                        .gap(5.0)
                        .center_y()
                        .child(progress_ring(
                            fraction,
                            13.0,
                            if ending { nc.danger } else { nc.caffeinate },
                        ))
                        .child(label(remaining_label(r), 12.5, 600.0, color))
                }
            };
            (cup, right)
        }
        Face::Bedtime {
            remaining,
            fraction,
        } => {
            let moon = render_glyph(Glyph::Moon, if vertical { 15.0 } else { 16.0 }, nc.text);
            let color = if remaining <= 60 { nc.danger } else { nc.text };
            let ring = progress_ring(fraction, if vertical { 14.0 } else { 13.0 }, nc.danger);
            if vertical {
                let stack = col().gap(6.0).center().child(moon).child(ring).child(label(
                    remaining_label(remaining),
                    11.0,
                    600.0,
                    color,
                ));
                return el().w(b.w).h(b.h).center().child(stack);
            }
            let right = row().gap(5.0).center_y().child(ring).child(label(
                remaining_label(remaining),
                12.5,
                600.0,
                color,
            ));
            (moon, right)
        }
        Face::Toast(t) => {
            let glyph = match t.kind {
                ToastKind::Copied => Glyph::Check,
                ToastKind::Snippet => Glyph::Code,
                ToastKind::Routine => Glyph::Moon,
            };
            let icon = render_glyph(glyph, 15.0, nc.success);
            if vertical {
                return row()
                    .w(b.w)
                    .h(b.h)
                    .px(12.0)
                    .gap(8.0)
                    .center_y()
                    .child(icon)
                    .child(
                        text(t.text)
                            .font(TextStyle::new(12.5, 500.0))
                            .color(nc.text)
                            .single_line()
                            .truncate()
                            .grow(1.0)
                            .min_w(0.0),
                    );
            }
            (icon, label(t.text, 12.5, 500.0, nc.text))
        }
    };
    if notch_w > 0.0 {
        // Wings: content centred in each side strip, never under the camera.
        let wing = ((b.w - notch_w) / 2.0).max(0.0);
        row()
            .w(b.w)
            .h(h)
            .child(el().w(wing).h(h).center().child(left))
            .child(el().w(notch_w).h(h))
            .child(el().w(wing).h(h).center().child(right))
    } else {
        row()
            .w(b.w)
            .h(b.h)
            .px(12.0)
            .center_y()
            .justify_between()
            .child(left)
            .child(right)
    }
}

fn focus_ring(on: bool, nc: &NotchColors, radius: f32) -> impl Fn(El) -> El {
    let color = nc.focus_ring;
    move |e: El| {
        if on {
            e.outline(2.0, 1.0, color).radius(radius)
        } else {
            e
        }
    }
}

fn panel_toggle(on: bool, nc: &NotchColors) -> El {
    let knob = el().size(18.0, 18.0).radius(9.0).fill(if on {
        nc.toggle_on_knob
    } else {
        nc.toggle_off_knob
    });
    let track = row()
        .w(40.0)
        .h(24.0)
        .px(3.0)
        .center_y()
        .radius(12.0)
        .fill(if on {
            nc.toggle_on_bg
        } else {
            nc.toggle_off_bg
        });
    if on {
        track.child(el().grow(1.0)).child(knob)
    } else {
        track.child(knob).child(el().grow(1.0))
    }
}

fn keycaps(hint: &str, nc: &NotchColors) -> El {
    let mut r = row().gap(3.0);
    for cap in hint.chars().filter(|c| !c.is_whitespace()) {
        r = r.child(
            el().min_w(16.0)
                .h(16.0)
                .px(3.0)
                .radius(4.0)
                .fill(nc.keycap_bg)
                .center()
                .child(label(cap.to_string(), 10.0, 500.0, nc.text_secondary)),
        );
    }
    r
}

fn render_quick_tile(
    nc: &NotchColors,
    target: QuickTarget,
    hint: &str,
    focused: bool,
    tile_h: f32,
) -> El {
    let i = target.index();
    let idx = FOCUS_TILE0 + i;
    let (py, gap) = if tile_h <= SIDE_TILE_H {
        (7.0, 4.0)
    } else {
        (9.0, 6.0)
    };
    let (tile_bg, tile_fg) = nc.tile_pair(target.tile_index());
    let tile = col()
        .key(format!("notch-tile-{i}"))
        .role("button")
        .label(format!("Open {}", target.label()))
        .grow(1.0)
        .min_w(0.0)
        .h(tile_h)
        .px(10.0)
        .py(py)
        .gap(gap)
        .radius(14.0)
        .fill(nc.card)
        .hover(nc.card_hover)
        .child(
            row()
                .center_y()
                .justify_between()
                .child(render_tile_glyph(
                    target.glyph(),
                    24.0,
                    7.0,
                    tile_bg,
                    tile_fg,
                ))
                .child(if hint.is_empty() {
                    el()
                } else {
                    keycaps(hint, nc)
                }),
        )
        .child(label(target.label(), 12.5, 600.0, nc.text))
        .on_press_tx(move |s: &mut NotchState, tx| s.activate(idx, tx));
    focus_ring(focused, nc, 14.0)(tile)
}

/// A Control Center–style slider: a rounded track filled to `value`. Pointer press and drag set
/// it; `None` draws an empty, inert track with an optional hint inside.
fn media_slider(
    key: &'static str,
    a11y: &'static str,
    value: Option<f32>,
    hint: Option<&'static str>,
    nc: &NotchColors,
    on_set: fn(&mut NotchState, f32),
) -> El {
    let mut track = row()
        .key(key)
        .role("slider")
        .label(a11y)
        .grow(1.0)
        .min_w(0.0)
        .h(22.0)
        .radius(11.0)
        .clip_rounded(11.0)
        .fill(if value.is_some() {
            nc.control_bg
        } else {
            nc.track_inactive_bg
        });
    match value {
        Some(v) => {
            track = track
                .range_value(f64::from(v), 0.0, 1.0)
                .child(el().w_frac(v.clamp(0.0, 1.0)).h_full().fill(nc.slider_fill))
                .on_drag(move |s: &mut NotchState, d: &mut Drag, tx: &mut Tx| {
                    let v = (d.x / d.w.max(1.0)).clamp(0.0, 1.0);
                    on_set(s, (v * 100.0).round() / 100.0);
                    tx.instant();
                });
        }
        None => {
            if let Some(hint) = hint {
                track = track.justify_center().center_y().child(label(
                    hint,
                    11.0,
                    500.0,
                    nc.text_faint,
                ));
            }
        }
    }
    track
}

fn percent(v: f32) -> String {
    format!("{}%", (v * 100.0).round() as i32)
}

/// Sound and brightness: volume (the speaker mutes) and this display's brightness through
/// BetterDisplay. Side by side in a wide panel, stacked in a side drawer.
fn media_controls(s: &NotchState, nc: &NotchColors, vertical: bool) -> El {
    let kf = s.keyboard_focus;
    let focused = |i: usize| kf && s.focus == i;
    let value_label = |text: String| {
        el().w(38.0)
            .shrink()
            .child(label(text, 11.5, 600.0, nc.text_secondary))
    };

    let speaker = el()
        .key("notch-mute")
        .role("button")
        .label(if s.muted { "Unmute" } else { "Mute" })
        .size(22.0, 22.0)
        .shrink()
        .center()
        .radius(11.0)
        .hover(nc.card_hover)
        .child(render_glyph(
            if s.muted || s.volume == Some(0.0) {
                Glyph::SpeakerOff
            } else {
                Glyph::Speaker
            },
            15.0,
            nc.icon,
        ))
        .on_press_tx(|s: &mut NotchState, _| s.toggle_mute());
    let volume_shown = if s.muted { Some(0.0) } else { s.volume };
    let volume = focus_ring(focused(FOCUS_VOLUME), nc, 13.0)(
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(MEDIA_H)
            .gap(8.0)
            .center_y()
            .child(speaker)
            .child(media_slider(
                "notch-volume",
                "Volume",
                volume_shown,
                Some("No output device"),
                nc,
                NotchState::set_volume_level,
            ))
            .child(value_label(match (s.volume, s.muted) {
                (None, _) => "—".to_owned(),
                (Some(_), true) => "Muted".to_owned(),
                (Some(v), false) => percent(v),
            })),
    );

    let no_brightness_hint = if cfg!(target_os = "linux") && s.settings.hyprsunset_brightness {
        "No backlight or hyprsunset"
    } else {
        NO_BRIGHTNESS_HINT
    };
    let (level, hint, text) = match s.brightness {
        Brightness::Level(v) => (Some(v), None, percent(v)),
        Brightness::Asking => (None, None, "…".to_owned()),
        Brightness::NoReply => (None, Some(no_brightness_hint), "—".to_owned()),
        Brightness::Unknown => (None, None, "—".to_owned()),
    };
    let brightness = focus_ring(focused(FOCUS_BRIGHTNESS), nc, 13.0)(
        row()
            .grow(1.0)
            .min_w(0.0)
            .h(MEDIA_H)
            .gap(8.0)
            .center_y()
            .child(el().size(22.0, 22.0).shrink().center().child(render_glyph(
                Glyph::Sun,
                15.0,
                nc.icon,
            )))
            .child(media_slider(
                "notch-brightness",
                "Display brightness",
                level,
                hint,
                nc,
                NotchState::set_brightness_level,
            ))
            .child(value_label(text)),
    );

    let base = if vertical {
        col().gap(SIDE_GAP).child(volume).child(brightness)
    } else {
        row().h(MEDIA_H).gap(16.0).child(volume).child(brightness)
    };
    let Some(kelvin) = s.night_light else {
        return base;
    };
    let warm = kelvin < NIGHT_LIGHT_NEUTRAL;
    let nl_toggle = el()
        .key("notch-night-light-toggle")
        .role("button")
        .label("Toggle night light")
        .size(22.0, 22.0)
        .shrink()
        .center()
        .radius(11.0)
        .hover(nc.card_hover)
        .child(render_glyph(
            Glyph::Moon,
            15.0,
            if warm { nc.caffeinate } else { nc.icon },
        ))
        .on_press_tx(|s: &mut NotchState, _| s.toggle_night_light());
    let nl_row = focus_ring(focused(FOCUS_NIGHT_LIGHT), nc, 13.0)(
        row()
            .h(MEDIA_H)
            .gap(8.0)
            .center_y()
            .child(nl_toggle)
            .child(media_slider(
                "notch-night-light",
                "Night light",
                Some(night_light_fraction(kelvin)),
                None,
                nc,
                NotchState::set_night_light_fraction,
            ))
            .child(el().w(42.0).shrink().child(label(
                if kelvin >= NIGHT_LIGHT_NEUTRAL {
                    "Off".to_owned()
                } else {
                    format!("{kelvin}K")
                },
                11.5,
                600.0,
                nc.text_secondary,
            ))),
    );
    col().gap(SIDE_GAP).child(base).child(nl_row)
}

fn layout_row(s: &NotchState, layout: &LayoutSnap, nc: &NotchColors) -> El {
    let focused = s.keyboard_focus && s.focus == FOCUS_LAYOUT;
    focus_ring(focused, nc, 10.0)(
        row()
            .key("notch-keyboard-layout")
            .role("button")
            .label(format!(
                "Keyboard layout: {} (click to switch)",
                layout.full
            ))
            .h(MEDIA_H)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(10.0)
            .fill(nc.subtle_row)
            .hover(nc.subtle_row_hover)
            .child(render_glyph(Glyph::Keyboard, 14.0, nc.icon))
            .child(
                label(layout.full.clone(), 12.0, 500.0, nc.text)
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(
                el().px(6.0)
                    .py(2.0)
                    .radius(5.0)
                    .fill(nc.keycap_bg)
                    .child(label(layout.short.clone(), 11.0, 600.0, nc.text_secondary)),
            )
            .child(label("Switch", 11.0, 500.0, nc.text_faint))
            .on_press_tx(|s: &mut NotchState, _| s.cycle_keyboard_layout()),
    )
}

fn expanded_content(s: &NotchState, b: ShapeBox, nc: &NotchColors) -> El {
    let kf = s.keyboard_focus;
    let focused = |i: usize| kf && s.focus == i;
    let active = s.caf.is_active_at(s.now_secs);
    let vertical = s.is_vertical_edge();
    let top = if s.is_pill() || s.is_edge() {
        PILL_PANEL_TOP
    } else {
        PANEL_TOP
    };

    // 1. Caffeinate card.
    let status = if !active {
        "Asleep normally".to_owned()
    } else {
        match (s.caf.deadline, s.caf.remaining_secs(s.now_secs)) {
            (Some(d), Some(r)) => format!(
                "Until {} · {} left",
                clock_label(d, s.time_24h),
                remaining_label(r).replace('m', " min")
            ),
            _ => "Until you stop it".to_owned(),
        }
    };
    let card = row()
        .key("notch-card")
        .h(CARD_H)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(14.0)
        .fill(nc.card)
        .child(render_tile_glyph(
            Glyph::Cup,
            34.0,
            9.0,
            if active {
                nc.chip_active_bg
            } else {
                nc.control_bg
            },
            if active { nc.chip_active_fg } else { nc.icon },
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(
                    if active { "Awake" } else { "Asleep normally" },
                    14.0,
                    600.0,
                    nc.text,
                ))
                .child(
                    text(if active {
                        status
                    } else {
                        "Caffeinate is off".to_owned()
                    })
                    .font(TextStyle::new(12.0, 400.0).features("'tnum' 1"))
                    .color(nc.text_muted)
                    .truncate()
                    .w_full()
                    .min_w(0.0),
                ),
        )
        .child(focus_ring(focused(FOCUS_TOGGLE), nc, 12.0)(
            el().key("notch-caf-toggle")
                .role("switch")
                .label("Caffeinate")
                .checked(active)
                .child(panel_toggle(active, nc))
                .on_press_tx(|s: &mut NotchState, tx| s.activate(FOCUS_TOGGLE, tx)),
        ));

    // 2. Duration chips and Display on.
    let selected_chip = if active {
        match (s.caf.started_at, s.caf.deadline) {
            (Some(a), Some(d)) => {
                let mins = ((d - a) / 60) as u32;
                DURATION_CHIPS.iter().position(|(_, m)| *m == Some(mins))
            }
            (_, None) => Some(DURATION_CHIPS.len() - 1),
            _ => None,
        }
    } else {
        None
    };

    // 4. Last copied.
    let last = s.last_copied.as_deref().map(|t| {
        t.lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(80)
            .collect::<String>()
    });
    let last_row = focus_ring(focused(FOCUS_PASTE), nc, 10.0)(
        row()
            .key("notch-last-copied")
            .role("button")
            .label("Paste last copied")
            .h(LAST_H)
            .px(12.0)
            .gap(10.0)
            .center_y()
            .radius(10.0)
            .fill(nc.subtle_row)
            .hover(nc.subtle_row_hover)
            .child(label("Last copied", 11.5, 500.0, nc.text_faint))
            .child(
                text(last.clone().unwrap_or_else(|| "Nothing yet".to_owned()))
                    .font(TextStyle::new(12.0, 400.0).family(MONO_FAMILY))
                    .color(if last.is_some() {
                        nc.text
                    } else {
                        nc.text_faint
                    })
                    .truncate()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(label("↵ paste", 11.5, 500.0, nc.text_muted))
            .on_press_tx(|s: &mut NotchState, tx| s.activate(FOCUS_PASTE, tx)),
    );

    if vertical {
        let mut chips_row = row().h(SIDE_CHIPS_H).gap(5.0).center_y();
        for (i, (name, _)) in DURATION_CHIPS.iter().enumerate() {
            let sel = selected_chip == Some(i);
            let idx = FOCUS_CHIP0 + i;
            chips_row = chips_row.child(focus_ring(focused(idx), nc, 8.0)(
                el().key(format!("notch-chip-{i}"))
                    .role("button")
                    .label(format!("Caffeinate for {name}"))
                    .grow(1.0)
                    .min_w(0.0)
                    .h(26.0)
                    .px(4.0)
                    .radius(8.0)
                    .center()
                    .fill(if sel { nc.chip_active_bg } else { nc.chip_bg })
                    .child(label(
                        *name,
                        12.0,
                        600.0,
                        if sel { nc.chip_active_fg } else { nc.text },
                    ))
                    .on_press_tx(move |s: &mut NotchState, tx| s.activate(idx, tx)),
            ));
        }

        let display_row = focus_ring(focused(FOCUS_DISPLAY), nc, 8.0)(
            row()
                .key("notch-display-on")
                .role("switch")
                .label("Display on")
                .checked(s.caf.keep_display)
                .h(SIDE_DISPLAY_H)
                .px(4.0)
                .center_y()
                .justify_between()
                .child(label("Display on", 12.0, 500.0, nc.text_secondary))
                .child(panel_toggle(s.caf.keep_display, nc))
                .on_press_tx(|s: &mut NotchState, tx| s.activate(FOCUS_DISPLAY, tx)),
        );

        let tiles = s.settings.panel_tiles();
        let mut tiles_grid = col().gap(SIDE_TILE_GAP);
        for pair in tiles.chunks(2) {
            let mut tiles_row = row().h(SIDE_TILE_H).gap(SIDE_TILE_GAP);
            for &tile in pair {
                let target = QuickTarget::from(tile);
                tiles_row = tiles_row.child(render_quick_tile(
                    nc,
                    target,
                    &s.tile_hotkeys[target.index()],
                    focused(FOCUS_TILE0 + target.index()),
                    SIDE_TILE_H,
                ));
            }
            if pair.len() == 1 {
                // A lone last tile keeps half the width, like the ones above it.
                tiles_row = tiles_row.child(el().grow(1.0).min_w(0.0).px(10.0));
            }
            tiles_grid = tiles_grid.child(tiles_row);
        }

        let mut drawer = col()
            .w(b.w)
            .pt(top)
            .px(PANEL_SIDE)
            .pb(PANEL_BOTTOM)
            .gap(SIDE_GAP);
        if s.shows_bedtime_card() {
            drawer = drawer.child(bedtime_card(s, nc));
        }
        let mut caffeinate = Some(
            col()
                .gap(SIDE_GAP)
                .child(card)
                .child(chips_row)
                .child(display_row),
        );
        let mut tiles_grid = (!tiles.is_empty()).then_some(tiles_grid);
        let mut last_row = Some(last_row);
        let widgets = s.settings.panel_widgets();
        for widget in &widgets {
            let part = match widget {
                NotchWidget::Caffeinate => caffeinate.take(),
                NotchWidget::NowPlaying => now_playing_card(s, nc),
                NotchWidget::Schedule => Some(schedule_card(s, nc)),
                NotchWidget::Sound => Some(media_controls(s, nc, true)),
                NotchWidget::QuickLaunch => tiles_grid.take(),
                NotchWidget::LastCopied => last_row.take(),
            };
            if let Some(part) = part {
                drawer = drawer.child(part);
            }
        }
        if let Some(layout) = &s.keyboard_layout {
            drawer = drawer.child(layout_row(s, layout, nc));
        }
        if widgets.is_empty() && s.keyboard_layout.is_none() {
            drawer = drawer.child(empty_note(nc));
        }
        return drawer;
    }

    let mut chips = row().h(CHIPS_H).gap(6.0).center_y();
    for (i, (name, _)) in DURATION_CHIPS.iter().enumerate() {
        let sel = selected_chip == Some(i);
        let idx = FOCUS_CHIP0 + i;
        chips = chips.child(focus_ring(focused(idx), nc, 8.0)(
            el().key(format!("notch-chip-{i}"))
                .role("button")
                .label(format!("Caffeinate for {name}"))
                .h(26.0)
                .min_w(42.0)
                .px(10.0)
                .radius(8.0)
                .center()
                .fill(if sel { nc.chip_active_bg } else { nc.chip_bg })
                .child(label(
                    *name,
                    12.0,
                    600.0,
                    if sel { nc.chip_active_fg } else { nc.text },
                ))
                .on_press_tx(move |s: &mut NotchState, tx| s.activate(idx, tx)),
        ));
    }
    chips = chips
        .child(el().grow(1.0))
        .child(focus_ring(focused(FOCUS_DISPLAY), nc, 8.0)(
            row()
                .key("notch-display-on")
                .role("switch")
                .label("Display on")
                .checked(s.caf.keep_display)
                .gap(8.0)
                .center_y()
                .child(label("Display on", 12.0, 500.0, nc.text_secondary))
                .child(panel_toggle(s.caf.keep_display, nc))
                .on_press_tx(|s: &mut NotchState, tx| s.activate(FOCUS_DISPLAY, tx)),
        ));

    // 3. Quick-launch tiles.
    let tiles = s.settings.panel_tiles();
    let mut tiles_row = row().h(TILES_H).gap(8.0);
    for &tile in &tiles {
        let target = QuickTarget::from(tile);
        tiles_row = tiles_row.child(render_quick_tile(
            nc,
            target,
            &s.tile_hotkeys[target.index()],
            focused(FOCUS_TILE0 + target.index()),
            TILES_H,
        ));
    }

    let mut panel = col()
        .w(b.w)
        .pt(top)
        .px(PANEL_SIDE)
        .pb(PANEL_BOTTOM)
        .gap(SECTION_GAP);
    if s.shows_bedtime_card() {
        panel = panel.child(bedtime_card(s, nc));
    }
    let mut caffeinate = Some(col().gap(SECTION_GAP).child(card).child(chips));
    let mut tiles_row = (!tiles.is_empty()).then_some(tiles_row);
    let mut last_row = Some(last_row);
    let widgets = s.settings.panel_widgets();
    for widget in &widgets {
        let part = match widget {
            NotchWidget::Caffeinate => caffeinate.take(),
            NotchWidget::NowPlaying => now_playing_card(s, nc),
            NotchWidget::Schedule => Some(schedule_card(s, nc)),
            NotchWidget::Sound => Some(media_controls(s, nc, false)),
            NotchWidget::QuickLaunch => tiles_row.take(),
            NotchWidget::LastCopied => last_row.take(),
        };
        if let Some(part) = part {
            panel = panel.child(part);
        }
    }
    if let Some(layout) = &s.keyboard_layout {
        panel = panel.child(layout_row(s, layout, nc));
    }
    if widgets.is_empty() && s.keyboard_layout.is_none() {
        panel = panel.child(empty_note(nc));
    }
    panel
}

/// "Sleeping at 23:30 · 4 min" with Snooze and Skip (pointer only; the routine also shows in
/// the launcher's Sleep Schedule screen for the keyboard).
fn bedtime_card(s: &NotchState, nc: &NotchColors) -> El {
    let Some(b) = s.bedtime.as_ref() else {
        return el();
    };
    let remaining = b.remaining_secs(s.now_secs);
    let title = format!(
        "{} at {} · {}",
        b.name,
        clock_label(b.run_at, s.time_24h),
        remaining_label(remaining).replace('m', " min")
    );
    let button = |key: &'static str, text_label: &'static str, cmd: NotchCommand, danger: bool| {
        el().key(key)
            .role("button")
            .label(text_label)
            .h(28.0)
            .px(12.0)
            .radius(8.0)
            .center()
            .fill(nc.chip_bg)
            .hover(nc.card_hover)
            .child(label(
                text_label,
                12.0,
                600.0,
                if danger { nc.danger } else { nc.text },
            ))
            .on_press_tx(move |s: &mut NotchState, tx| s.run(cmd, tx))
    };
    row()
        .key("notch-bedtime")
        .h(CARD_H)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(14.0)
        .fill(nc.card)
        .child(render_tile_glyph(
            Glyph::Moon,
            34.0,
            9.0,
            nc.chip_active_bg,
            nc.chip_active_fg,
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title)
                        .font(TextStyle::new(13.5, 600.0).features("'tnum' 1"))
                        .color(nc.text)
                        .truncate()
                        .w_full()
                        .min_w(0.0),
                )
                .child(
                    text(b.summary.clone())
                        .font(TextStyle::new(12.0, 400.0))
                        .color(nc.text_muted)
                        .truncate()
                        .w_full()
                        .min_w(0.0),
                ),
        )
        .child(button(
            "notch-bedtime-snooze",
            "+15 min",
            NotchCommand::SnoozeBedtime,
            false,
        ))
        .child(button(
            "notch-bedtime-skip",
            "Skip",
            NotchCommand::SkipBedtime,
            true,
        ))
}

fn schedule_color(rgba: [f32; 4]) -> Color {
    Color {
        r: rune::color::srgb_decode(rgba[0].clamp(0.0, 1.0)),
        g: rune::color::srgb_decode(rgba[1].clamp(0.0, 1.0)),
        b: rune::color::srgb_decode(rgba[2].clamp(0.0, 1.0)),
        a: rgba[3].clamp(0.0, 1.0),
    }
}

/// Upcoming Calendar events: header opens My Schedule; each row opens that event.
fn schedule_card(s: &NotchState, nc: &NotchColors) -> El {
    let focused = |idx| s.keyboard_focus && s.focus == idx;
    let (status, action_label) = match s.schedule.access {
        ScheduleAccess::NeedPrompt => ("Calendar access needed", "Allow"),
        ScheduleAccess::Denied => ("Calendar access denied", "Settings"),
        ScheduleAccess::Unknown => ("Loading…", "Open"),
        ScheduleAccess::Ready if s.schedule.events.is_empty() => ("No upcoming events", "Open"),
        ScheduleAccess::Ready => ("", "Open"),
    };

    let header = focus_ring(focused(FOCUS_SCHEDULE), nc, 8.0)(
        row()
            .key("notch-schedule-header")
            .role("button")
            .label(format!("{action_label} My Schedule"))
            .h(SCHEDULE_HEADER_H)
            .gap(8.0)
            .center_y()
            .child(render_glyph(Glyph::Calendar, 14.0, nc.icon))
            .child(label("Schedule", 13.0, 600.0, nc.text).grow(1.0))
            .child(label(action_label, 11.0, 500.0, nc.text_faint))
            .on_press_tx(|s: &mut NotchState, tx| s.activate(FOCUS_SCHEDULE, tx)),
    );

    let mut body = col().gap(SCHEDULE_INNER_GAP);
    if s.schedule.access == ScheduleAccess::Ready && !s.schedule.events.is_empty() {
        for (i, ev) in s.schedule.events.iter().take(SCHEDULE_MAX).enumerate() {
            let idx = FOCUS_SCHED0 + i;
            let title = ev.title.clone();
            body = body.child(focus_ring(focused(idx), nc, 8.0)(
                row()
                    .key(format!("notch-schedule-{i}"))
                    .role("button")
                    .label(format!("Open {}", ev.title))
                    .h(SCHEDULE_ROW_H)
                    .px(4.0)
                    .gap(8.0)
                    .center_y()
                    .radius(8.0)
                    .hover(nc.row_hover)
                    .child(
                        el().size(8.0, 8.0)
                            .shrink()
                            .radius(4.0)
                            .fill(schedule_color(ev.color)),
                    )
                    .child(label(title, 12.0, 500.0, nc.text).grow(1.0).min_w(0.0))
                    .child(label(ev.when.clone(), 11.0, 500.0, nc.text_muted).shrink())
                    .on_press_tx(move |s: &mut NotchState, tx| s.activate(idx, tx)),
            ));
        }
    } else {
        body = body.child(row().h(SCHEDULE_ROW_H).px(4.0).center_y().child(label(
            status,
            12.0,
            500.0,
            nc.text_muted,
        )));
    }

    col()
        .key("notch-schedule")
        .py(SCHEDULE_PAD)
        .px(10.0)
        .gap(6.0)
        .radius(14.0)
        .fill(nc.card)
        .child(header)
        .child(body)
}

/// `m:ss` (or `h:mm:ss`) for a track time.
fn track_time(secs: f64) -> String {
    let t = secs.max(0.0).floor() as u64;
    let (h, m, s) = (t / 3600, (t / 60) % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn transport_button(
    s: &NotchState,
    nc: &NotchColors,
    idx: usize,
    glyph: Glyph,
    a11y: &str,
    size: f32,
) -> El {
    let on = s.keyboard_focus && s.focus == idx;
    focus_ring(on, nc, 15.0)(
        el().key(format!("notch-player-{idx}"))
            .role("button")
            .label(a11y)
            .size(30.0, 30.0)
            .shrink()
            .center()
            .radius(15.0)
            .hover(nc.card_hover)
            .child(render_glyph(glyph, size, nc.text))
            .on_press_tx(move |s: &mut NotchState, tx| s.activate(idx, tx)),
    )
}

/// The track Music or Spotify has loaded: artwork (Music only), title, artist and album, the
/// elapsed time, and previous / play-pause / next. `None` when no player has a track.
fn now_playing_card(s: &NotchState, nc: &NotchColors) -> Option<El> {
    let art_placeholder = || {
        el().size(ART, ART)
            .shrink()
            .radius(9.0)
            .fill(nc.art_bg)
            .center()
            .child(render_glyph(Glyph::Music, 22.0, nc.text_muted))
    };
    let card = || {
        row()
            .key("notch-now-playing")
            .h(NOW_H)
            .pl(8.0)
            .pr(10.0)
            .gap(12.0)
            .center_y()
            .radius(14.0)
            .fill(nc.card)
    };
    let track = match &s.now_playing {
        Lookup::Nothing => return None,
        Lookup::NotPermitted(player) => {
            return Some(
                card().child(art_placeholder()).child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(label(
                            format!("Allow Launch to read {}", player.label()),
                            13.5,
                            600.0,
                            nc.text,
                        ))
                        .child(
                            text("System Settings → Privacy & Security → Automation")
                                .font(TextStyle::new(12.0, 400.0))
                                .color(nc.text_muted)
                                .truncate()
                                .w_full()
                                .min_w(0.0),
                        ),
                ),
            );
        }
        Lookup::Track(t) => t,
    };

    let art = if s.has_artwork && track.player.local_artwork() {
        el().size(ART, ART)
            .shrink()
            .radius(9.0)
            .clip_rounded(9.0)
            .pixels_fit(&s.artwork, SurfaceFit::Fill)
    } else {
        art_placeholder()
    };
    let subtitle = [track.artist.as_str(), track.album.as_str()]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" — ");
    let source = match track.via {
        // A Windows media session: the app's own name says it.
        Some(app) if track.player == Player::Session => app.to_owned(),
        Some(browser) => format!("{} · {browser}", track.player.label()),
        None => track.player.label().to_owned(),
    };
    // With nothing else to say, the second line names the source (and the third goes).
    let bare = subtitle.is_empty();
    let subtitle = if bare { source.clone() } else { subtitle };

    let pos = s.track_position(track);
    let time_style = TextStyle::new(10.5, 500.0).features("'tnum' 1");
    let progress = if !track.exact {
        // A browser tab: no state or time to show, so say where it plays.
        if bare {
            el()
        } else {
            row().child(text(source).font(time_style).color(nc.text_muted))
        }
    } else if track.duration > 0.0 {
        let frac = (pos / track.duration).clamp(0.0, 1.0) as f32;
        row()
            .gap(8.0)
            .center_y()
            .child(text(track_time(pos)).font(time_style).color(nc.text_muted))
            .child(
                el().grow(1.0)
                    .min_w(0.0)
                    .h(3.0)
                    .radius(1.5)
                    .clip_rounded(1.5)
                    .fill(nc.control_bg)
                    .child(el().w_frac(frac).h_full().fill(nc.progress_fill)),
            )
            .child(
                text(format!("-{}", track_time(track.duration - pos)))
                    .font(time_style)
                    .color(nc.text_muted),
            )
    } else {
        row().child(text(track_time(pos)).font(time_style).color(nc.text_muted))
    };

    let info = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(track.title.clone())
                .font(TextStyle::new(13.5, 600.0))
                .color(nc.text)
                .truncate()
                .w_full()
                .min_w(0.0),
        )
        .child(
            text(subtitle)
                .font(TextStyle::new(12.0, 400.0))
                .color(nc.text_muted)
                .truncate()
                .w_full()
                .min_w(0.0),
        )
        .child(progress);

    let controls = row()
        .gap(2.0)
        .center_y()
        .shrink()
        .child(transport_button(
            s,
            nc,
            FOCUS_PREV,
            Glyph::Previous,
            "Previous track",
            17.0,
        ))
        .child(transport_button(
            s,
            nc,
            FOCUS_PLAY,
            if !track.exact {
                Glyph::PlayPause
            } else if track.playing {
                Glyph::Pause
            } else {
                Glyph::Play
            },
            if !track.exact {
                "Play or pause"
            } else if track.playing {
                "Pause"
            } else {
                "Play"
            },
            19.0,
        ))
        .child(transport_button(
            s,
            nc,
            FOCUS_NEXT,
            Glyph::Next,
            "Next track",
            17.0,
        ));

    Some(card().child(art).child(info).child(controls))
}

/// Shown when every widget is hidden, so the panel never opens blank.
fn empty_note(nc: &NotchColors) -> El {
    row().key("notch-empty").h(EMPTY_H).center().child(label(
        "No widgets — choose some in Settings → Notch",
        12.0,
        500.0,
        nc.text_muted,
    ))
}

/// The shape at its current animated size, docked to the configured screen edge.
fn shape_el(s: &NotchState) -> El {
    let b = s.shape;
    let nc = s.palette.get().notch_colors(s.settings.color_variant);
    let idle_hw_notch = matches!(s.placement.map(|p| p.anchor), Some(Anchor::Notch { .. }))
        && s.expanded.is_none()
        && s.face() == Face::Idle
        && s.anim.is_none();
    let corners = match s.placement.map(|p| p.anchor) {
        Some(Anchor::Pill { .. }) => [b.r; 4],
        Some(Anchor::Edge {
            edge: NotchPosition::Bottom,
            ..
        }) => [b.r, b.r, 0.0, 0.0],
        Some(Anchor::Edge {
            edge: NotchPosition::Left,
            ..
        }) => [0.0, b.r, b.r, 0.0],
        Some(Anchor::Edge {
            edge: NotchPosition::Right,
            ..
        }) => [b.r, 0.0, 0.0, b.r],
        Some(
            Anchor::Notch { .. }
            | Anchor::Edge {
                edge: NotchPosition::Top,
                ..
            },
        )
        | None => [0.0, 0.0, b.r, b.r],
    };
    let mut shape = el()
        .key("notch-shape")
        .label("Notch")
        .w(b.w)
        .h(b.h)
        .corners(corners)
        .continuous_corners()
        .fill(if idle_hw_notch { BLACK } else { nc.shell })
        .clip_corners(corners)
        .on_press_tx(|s: &mut NotchState, tx| {
            if s.expanded.is_none() {
                s.expand(OpenedBy::Click, tx);
            }
        });
    if let Face::Caffeinate { ending: true, .. } = s.face()
        && s.expanded.is_none()
    {
        let progress = s
            .pulse_start
            .map(|start| ((s.last_clock - start) / PULSE_SECS).clamp(0.0, 1.0) as f32);
        let glow = s.ending_glow(progress);
        shape = shape.border(1.0, with_alpha(nc.danger, glow)).shadow(
            0.0,
            6.0,
            with_alpha(nc.danger, glow * 0.6),
        );
    } else if !idle_hw_notch && let Some(border) = nc.shell_border {
        shape = shape.border(1.0, border);
    }
    let content = if s.expanded.is_some() {
        // Content appears once the panel is most of the way open.
        let open = s.anim.map_or(1.0, |a| {
            let dw = (a.to.w - a.from.w).abs();
            let dh = (a.to.h - a.from.h).abs();
            if dw > dh {
                ((b.w - a.from.w) / (a.to.w - a.from.w).max(1.0)).clamp(0.0, 1.0)
            } else {
                ((b.h - a.from.h) / (a.to.h - a.from.h).max(1.0)).clamp(0.0, 1.0)
            }
        });
        expanded_content(s, s.anim.map_or(b, |a| a.to), &nc).opacity(open)
    } else {
        collapsed_content(s, b, &nc)
    };
    shape.child(content)
}

pub fn notch_view(s: &NotchState, cx: &mut rune::Cx<NotchState>) -> El {
    if let Some(theme) = &s.theme {
        let palette =
            theme
                .cache
                .borrow_mut()
                .palette(&theme.prefs, &theme.data_dir, cx.system_dark());
        s.palette.set(palette);
    }
    let shape = match s.placement.map(|p| p.anchor) {
        Some(Anchor::Edge {
            edge: NotchPosition::Bottom,
            ..
        }) => col()
            .w_full()
            .h_full()
            .justify_end()
            .items_center()
            .child(shape_el(s)),
        Some(Anchor::Edge {
            edge: NotchPosition::Left,
            ..
        }) => row()
            .w_full()
            .h_full()
            .justify_start()
            .center_y()
            .child(shape_el(s)),
        Some(Anchor::Edge {
            edge: NotchPosition::Right,
            ..
        }) => row()
            .w_full()
            .h_full()
            .justify_end()
            .center_y()
            .child(shape_el(s)),
        _ => el()
            .w_full()
            .h_full()
            .items_start()
            .child(row().w_full().justify_center().child(shape_el(s))),
    };
    // macOS reports hover through an AppKit tracking area (`notch_host::install`); Linux and
    // Windows have none, so the overlay's own pointer enter/leave drives it (Windows sends
    // pointer moves to a topmost window that isn't focused): leaving an open panel closes it
    // after the same grace period.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let shape = shape.on_hover_change(|s: &mut NotchState, inside, tx| s.set_hover(inside, tx));
    if !s.scene_backdrop {
        return shape;
    }
    scene_backdrop(s, shape)
}

/// Headless snapshots: a plain desktop with a translucent menu bar and the hardware notch, so
/// the black shape reads in context.
fn scene_backdrop(s: &NotchState, overlay: El) -> El {
    let p = &s.palette.get();
    let (menu_h, hw) = match s.placement.map(|p| p.anchor) {
        Some(Anchor::Notch { width, height, .. }) => (height, Some(width)),
        Some(Anchor::Pill { menu_bar, .. } | Anchor::Edge { menu_bar, .. }) => (menu_bar, None),
        None => (24.0, None),
    };
    let mut bar = row()
        .w_full()
        .h(menu_h)
        .px(14.0)
        .center_y()
        .justify_between()
        .fill(with_alpha(p.surface, 0.85))
        .child(
            row()
                .gap(16.0)
                .child(label("Finder", 13.0, 700.0, p.text))
                .child(label("File", 13.0, 400.0, p.text))
                .child(label("Edit", 13.0, 400.0, p.text))
                .child(label("View", 13.0, 400.0, p.text)),
        )
        .child(label("Tue 1 Dec  22:54", 13.0, 500.0, p.text));
    if let Some(w) = hw {
        bar = bar.child(
            el().absolute(0.0, 0.0).w_full().h(menu_h).child(
                row().w_full().justify_center().child(
                    el().w(w)
                        .h(menu_h)
                        .corners([0.0, 0.0, 10.0, 10.0])
                        .fill(BLACK),
                ),
            ),
        );
    }
    let overlay_layer = if let Some(f) = s.frame {
        el().absolute(f.x, f.y).w(f.w).h(f.h).child(overlay)
    } else {
        el().absolute(0.0, 0.0).w_full().h_full().child(overlay)
    };
    el().w_full()
        .h_full()
        .linear_gradient(160.0, [(0.0, p.accent), (1.0, p.bg)])
        .child(bar)
        .child(overlay_layer)
}

// --- Headless preview ---------------------------------------------------------------------------

pub const PREVIEW_SIZE: (f32, f32) = (900.0, 580.0);
const PREVIEW_NOTCH: (f32, f32) = (188.0, 37.0);

impl NotchState {
    /// Lands the shape and frame on the current target at once (scenes and tests have no `Tx`).
    pub fn settle(&mut self) {
        self.refresh_now();
        self.anim = None;
        match self.target_box() {
            Some(b) => {
                let b = b.rounded();
                self.shape = b;
                self.frame = self.frame_for(b);
            }
            None => self.frame = None,
        }
    }
}

/// 23:00 today on the system clock, so scene labels read like the design.
fn scene_now() -> i64 {
    let now = jiff::ZonedDateTime::now();
    now.with()
        .hour(23)
        .minute(0)
        .second(0)
        .subsec_nanosecond(0)
        .build()
        .map_or_else(
            |_| now.timestamp().as_second(),
            |z| z.timestamp().as_second(),
        )
}

fn load_scene(s: &mut NotchState, pill: bool) {
    s.palette.set(crate::theme::bundled_palette(
        launch_core::ThemeRef::tokyo_night().as_str(),
        4,
    ));
    s.scene_backdrop = true;
    s.settings = NotchSettings::default();
    let now = scene_now();
    s.fixed_now = Some(now);
    s.placement = Some(SlotPlacement {
        display_id: 1,
        anchor: if pill {
            Anchor::Pill {
                screen_w: PREVIEW_SIZE.0,
                menu_bar: 25.0,
                alignment: NotchAlignment::Center,
            }
        } else {
            Anchor::Notch {
                x: (PREVIEW_SIZE.0 - PREVIEW_NOTCH.0) / 2.0,
                width: PREVIEW_NOTCH.0,
                height: PREVIEW_NOTCH.1,
            }
        },
    });
    s.tile_hotkeys = ["⌥⇧V".into(), "⌥⇧S".into(), "⌥⇧N".into(), String::new()];
    s.last_copied = Some("cargo test --workspace --release".into());
    s.volume = Some(0.45);
    s.brightness = Brightness::Level(0.62);
    load_schedule(s);
}

fn timed(s: &mut NotchState, elapsed_min: i64, left_min: i64) {
    let now = s.fixed_now.unwrap_or_default();
    s.caf = CafSnapshot {
        active: true,
        started_at: Some(now - elapsed_min * 60),
        deadline: Some(now + left_min * 60),
        keep_display: true,
    };
}

fn load_edge_scene(s: &mut NotchState, edge: NotchPosition, alignment: NotchAlignment) {
    load_scene(s, true);
    s.settings.position = edge;
    s.settings.alignment = alignment;
    s.settings.without_notch = launch_core::NotchWithoutNotch::EdgeBar;
    s.placement = Some(SlotPlacement {
        display_id: 1,
        anchor: Anchor::Edge {
            edge,
            alignment,
            screen_w: PREVIEW_SIZE.0,
            screen_h: PREVIEW_SIZE.1,
            menu_bar: 25.0,
        },
    });
}

/// A playing Music track with generated artwork, for the preview scenes.
fn load_player(s: &mut NotchState) {
    s.now_playing = Lookup::Track(Track {
        player: Player::Music,
        playing: true,
        title: "Weightless Afternoon".into(),
        artist: "The Quiet Hours".into(),
        album: "Low Light".into(),
        duration: 245.0,
        position: 83.0,
        id: "scene".into(),
        via: None,
        exact: true,
    });
    let n = 96u32;
    let mut rgba = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let t = (x + y) as f32 / (2 * n) as f32;
            rgba.extend_from_slice(&[
                (240.0 - 120.0 * t) as u8,
                (120.0 + 40.0 * t) as u8,
                (90.0 + 140.0 * t) as u8,
                255,
            ]);
        }
    }
    s.artwork.set(n, n, rgba);
    s.has_artwork = true;
}

/// Sample agenda for headless notch scenes (no EventKit). Scene clock is 23:00, so these
/// sit later tonight and tomorrow.
fn load_schedule(s: &mut NotchState) {
    let now = s.fixed_now.unwrap_or_else(launch_clipboard::now_unix_secs);
    let tonight = now + 30 * 60;
    let tomorrow_am = day_start_unix(now) + 24 * 3600 + 10 * 3600;
    let tomorrow_pm = day_start_unix(now) + 24 * 3600 + 15 * 3600;
    s.schedule = ScheduleSnap::from_events(
        ScheduleAccess::Ready,
        [
            launch_macos_ffi::CalendarEvent {
                id: "scene-wrap".into(),
                title: "Wrap-up call".into(),
                start_unix: tonight,
                end_unix: tonight + 30 * 60,
                all_day: false,
                calendar_name: "Work".into(),
                color_rgba: [0.25, 0.55, 0.95, 1.0],
                location: None,
                url: None,
            },
            launch_macos_ffi::CalendarEvent {
                id: "scene-standup".into(),
                title: "Standup".into(),
                start_unix: tomorrow_am,
                end_unix: tomorrow_am + 30 * 60,
                all_day: false,
                calendar_name: "Work".into(),
                color_rgba: [0.25, 0.55, 0.95, 1.0],
                location: None,
                url: None,
            },
            launch_macos_ffi::CalendarEvent {
                id: "scene-design".into(),
                title: "Design review".into(),
                start_unix: tomorrow_pm,
                end_unix: tomorrow_pm + 3600,
                all_day: false,
                calendar_name: "Personal".into(),
                color_rgba: [0.95, 0.45, 0.25, 1.0],
                location: None,
                url: None,
            },
        ],
        now,
        s.time_24h,
    );
}

/// A rearranged panel for the preview scenes.
fn customize(s: &mut NotchState) {
    s.settings.move_widget(NotchWidget::Sound, -1);
    s.settings.set_widget_shown(NotchWidget::LastCopied, false);
    s.settings.set_tile_shown(NotchTile::Snippets, false);
    s.settings.move_tile(NotchTile::Notes, -1);
    s.settings.move_tile(NotchTile::Notes, -1);
}

fn load_variant_scene(s: &mut NotchState, theme_id: &str, variant: NotchColorVariant) {
    load_scene(s, false);
    s.palette.set(crate::theme::bundled_palette(theme_id, 4));
    s.settings.color_variant = variant;
    timed(s, 18, 42);
    load_player(s);
    s.expanded = Some(OpenedBy::Hover);
    s.settle();
}

pub fn build_preview_app() -> rune::App<NotchState> {
    let spec = rune::AppSpec::<NotchState> {
        scenes: &[
            ("notch-idle", |s| {
                load_scene(s, false);
                s.settle();
            }),
            ("notch-caffeinate", |s| {
                load_scene(s, false);
                s.caf = CafSnapshot {
                    active: true,
                    started_at: s.fixed_now,
                    deadline: None,
                    keep_display: true,
                };
                s.settle();
            }),
            ("notch-timed", |s| {
                load_scene(s, false);
                timed(s, 18, 42);
                s.settle();
            }),
            ("notch-ending", |s| {
                load_scene(s, false);
                timed(s, 56, 4);
                s.settle();
            }),
            ("notch-toast", |s| {
                load_scene(s, false);
                timed(s, 18, 42);
                s.toast = Some((
                    Toast {
                        kind: ToastKind::Copied,
                        text: "Copied".into(),
                    },
                    f64::MAX,
                ));
                s.settle();
            }),
            ("notch-expanded", |s| {
                load_scene(s, false);
                timed(s, 18, 42);
                s.expanded = Some(OpenedBy::Hotkey);
                s.keyboard_focus = true;
                s.focus = FOCUS_CHIP0 + 2;
                s.settle();
            }),
            ("notch-pill", |s| {
                load_scene(s, true);
                timed(s, 18, 42);
                s.settle();
            }),
            ("notch-top-edge", |s| {
                load_edge_scene(s, NotchPosition::Top, NotchAlignment::Center);
                s.settle();
            }),
            ("notch-left", |s| {
                load_edge_scene(s, NotchPosition::Left, NotchAlignment::Center);
                timed(s, 18, 42);
                s.settle();
            }),
            ("notch-left-expanded", |s| {
                load_edge_scene(s, NotchPosition::Left, NotchAlignment::Center);
                timed(s, 18, 42);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-right-expanded", |s| {
                load_edge_scene(s, NotchPosition::Right, NotchAlignment::Center);
                timed(s, 18, 42);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-player", |s| {
                load_scene(s, false);
                timed(s, 18, 42);
                load_player(s);
                s.expanded = Some(OpenedBy::Hotkey);
                s.keyboard_focus = true;
                s.focus = FOCUS_PLAY;
                s.settle();
            }),
            ("notch-youtube", |s| {
                load_scene(s, false);
                s.now_playing = Lookup::Track(Track {
                    player: Player::YouTubeMusic,
                    playing: false,
                    title: "Weightless Afternoon".into(),
                    artist: "The Quiet Hours".into(),
                    album: String::new(),
                    duration: 0.0,
                    position: 0.0,
                    id: "scene".into(),
                    via: Some("Zen"),
                    exact: false,
                });
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-left-player", |s| {
                load_edge_scene(s, NotchPosition::Left, NotchAlignment::Center);
                load_player(s);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-player-permission", |s| {
                load_scene(s, false);
                s.now_playing = Lookup::NotPermitted(Player::Spotify);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-custom", |s| {
                // Sound first, three tiles, no Last copied row.
                load_scene(s, false);
                timed(s, 18, 42);
                customize(s);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-left-custom", |s| {
                load_edge_scene(s, NotchPosition::Left, NotchAlignment::Center);
                timed(s, 18, 42);
                customize(s);
                s.settings.set_widget_shown(NotchWidget::Caffeinate, false);
                s.settings.set_widget_shown(NotchWidget::LastCopied, true);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-bottom-expanded", |s| {
                load_edge_scene(s, NotchPosition::Bottom, NotchAlignment::Center);
                timed(s, 18, 42);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
            ("notch-theme", |s| {
                load_variant_scene(
                    s,
                    launch_core::ThemeRef::TOKYO_NIGHT,
                    NotchColorVariant::Theme,
                );
            }),
            ("notch-tinted", |s| {
                load_variant_scene(
                    s,
                    launch_core::ThemeRef::TOKYO_NIGHT,
                    NotchColorVariant::Tinted,
                );
            }),
            ("notch-accent", |s| {
                load_variant_scene(
                    s,
                    launch_core::ThemeRef::TOKYO_NIGHT,
                    NotchColorVariant::Accent,
                );
            }),
            ("notch-light-theme", |s| {
                load_variant_scene(s, launch_core::ThemeRef::LIGHT, NotchColorVariant::Theme);
            }),
            ("notch-light-tinted", |s| {
                load_variant_scene(s, launch_core::ThemeRef::LIGHT, NotchColorVariant::Tinted);
            }),
            ("notch-light-accent", |s| {
                load_variant_scene(s, launch_core::ThemeRef::LIGHT, NotchColorVariant::Accent);
            }),
            ("notch-left-tinted", |s| {
                load_edge_scene(s, NotchPosition::Left, NotchAlignment::Center);
                s.settings.color_variant = NotchColorVariant::Tinted;
                timed(s, 18, 42);
                load_player(s);
                s.expanded = Some(OpenedBy::Hover);
                s.settle();
            }),
        ],
        ..rune::AppSpec::new(
            "Launch Notch",
            PREVIEW_SIZE,
            || NotchState::new(crate::theme::bundled_palette("tokyo-night", 4)),
            notch_view,
        )
    };
    rune::App::new(spec).windowless()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(anchor: Anchor) -> NotchState {
        let mut s = NotchState::new(crate::theme::bundled_palette("tokyo-night", 4));
        s.fixed_now = Some(1_000_000);
        s.now_secs = 1_000_000;
        s.placement = Some(SlotPlacement {
            display_id: 1,
            anchor,
        });
        s
    }

    const NOTCH: Anchor = Anchor::Notch {
        x: 662.0,
        width: 188.0,
        height: 37.0,
    };

    #[test]
    fn idle_is_exactly_the_hardware_notch() {
        let mut s = state(NOTCH);
        s.settle();
        assert_eq!(s.face(), Face::Idle);
        assert_eq!(
            s.frame,
            Some(FrameRect {
                x: 662.0,
                y: 0.0,
                w: 188.0,
                h: 37.0
            })
        );
    }

    #[test]
    fn caffeinate_adds_wings_and_frame_matches_shape() {
        let mut s = state(NOTCH);
        s.caf = CafSnapshot {
            active: true,
            started_at: Some(999_000),
            deadline: None,
            keep_display: false,
        };
        s.settle();
        let f = s.frame.expect("shown");
        assert_eq!((f.w, f.h), (188.0 + 2.0 * WING, 37.0));
        assert_eq!(f.x + f.w / 2.0, 662.0 + 94.0, "stays centred on the notch");
        assert_eq!(s.shape.w, f.w);
    }

    #[test]
    fn caffeinate_hidden_when_setting_off() {
        let mut s = state(NOTCH);
        s.settings.show_caffeinate = false;
        s.caf = CafSnapshot {
            active: true,
            ..Default::default()
        };
        assert_eq!(s.face(), Face::Idle);
    }

    #[test]
    fn last_five_minutes_turn_ending() {
        let mut s = state(NOTCH);
        s.caf = CafSnapshot {
            active: true,
            started_at: Some(1_000_000 - 3600),
            deadline: Some(1_000_000 + 240),
            keep_display: false,
        };
        assert!(matches!(
            s.face(),
            Face::Caffeinate {
                remaining: Some(240),
                ending: true,
                ..
            }
        ));
        s.caf.deadline = Some(1_000_000 + 301);
        assert!(matches!(s.face(), Face::Caffeinate { ending: false, .. }));
        s.caf.deadline = Some(1_000_000);
        assert_eq!(s.face(), Face::Idle, "expired sessions are not shown");
    }

    #[test]
    fn toast_wins_over_caffeinate_and_is_wider() {
        let mut s = state(NOTCH);
        s.caf = CafSnapshot {
            active: true,
            ..Default::default()
        };
        s.toast = Some((
            Toast {
                kind: ToastKind::Copied,
                text: "Copied".into(),
            },
            1.5,
        ));
        s.settle();
        assert!(matches!(s.face(), Face::Toast(_)));
        assert_eq!(s.shape.w, 188.0 + 2.0 * TOAST_WING);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn linux_panel_has_no_schedule_widget() {
        let s = NotchSettings::default();
        assert!(!s.shows(NotchWidget::Schedule));
        assert!(!s.panel_widgets().contains(&NotchWidget::Schedule));
        assert!(s.panel_widgets().contains(&NotchWidget::Sound));
    }

    #[test]
    fn pill_only_while_something_runs() {
        let pill = Anchor::Pill {
            screen_w: 1920.0,
            menu_bar: 25.0,
            alignment: NotchAlignment::Center,
        };
        let mut s = state(pill);
        s.settle();
        assert_eq!(s.frame, None, "idle pill is hidden");
        s.caf = CafSnapshot {
            active: true,
            ..Default::default()
        };
        s.settle();
        assert_eq!(
            s.frame,
            Some(FrameRect {
                x: 885.0,
                y: 25.0 + PILL_GAP,
                w: 150.0,
                h: 28.0
            })
        );
    }

    fn with_sink(s: &mut NotchState) -> std::sync::Arc<std::sync::Mutex<Vec<NotchCommand>>> {
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = std::sync::Arc::clone(&sent);
        s.commands = Some(std::sync::Arc::new(move |cmd| {
            log.lock().unwrap().push(cmd)
        }));
        sent
    }

    #[test]
    fn volume_slider_sets_level_unmutes_and_mutes() {
        let mut s = state(NOTCH);
        let sent = with_sink(&mut s);
        s.set_volume_state(Some(0.25), true);

        // Moving the slider while muted sets the level and unmutes, like the volume keys.
        s.set_volume_level(0.5);
        assert_eq!((s.volume, s.muted), (Some(0.5), false));
        assert_eq!(
            *sent.lock().unwrap(),
            vec![NotchCommand::SetVolume(0.5), NotchCommand::SetMuted(false)]
        );
        // Same value again sends nothing; out-of-range values clamp.
        s.set_volume_level(0.5);
        s.set_volume_level(3.0);
        assert_eq!(
            sent.lock().unwrap().last(),
            Some(&NotchCommand::SetVolume(1.0))
        );
        assert_eq!(sent.lock().unwrap().len(), 3);

        s.toggle_mute();
        assert!(s.muted);
        assert_eq!(
            sent.lock().unwrap().last(),
            Some(&NotchCommand::SetMuted(true))
        );

        // No output device: mute does nothing.
        s.set_volume_state(None, false);
        s.toggle_mute();
        assert!(!s.muted);
    }

    #[test]
    fn brightness_follows_this_displays_replies_only() {
        let mut s = state(NOTCH); // display 1
        let sent = with_sink(&mut s);

        // Until BetterDisplay answers, the slider is inert.
        s.brightness = Brightness::Asking;
        s.set_brightness_level(0.8);
        assert!(sent.lock().unwrap().is_empty());

        s.set_brightness_reply(2, 0.3);
        assert_eq!(s.brightness, Brightness::Asking, "another display's reply");
        s.set_brightness_reply(1, 0.62);
        assert_eq!(s.brightness, Brightness::Level(0.62));

        s.set_brightness_level(0.8);
        assert_eq!(s.brightness, Brightness::Level(0.8));
        assert_eq!(
            *sent.lock().unwrap(),
            vec![NotchCommand::SetBrightness {
                display_id: 1,
                level: 0.8
            }]
        );
    }

    #[test]
    fn slider_steps_snap_to_the_grid() {
        assert_eq!(step_level(0.5, 1, VOLUME_STEP), 0.5625);
        assert_eq!(step_level(0.51, -1, VOLUME_STEP), 0.4375);
        assert_eq!(step_level(0.98, 1, BRIGHTNESS_STEP), 1.0);
        assert_eq!(step_level(0.01, -1, BRIGHTNESS_STEP), 0.0);
    }

    #[test]
    fn panel_follows_the_chosen_widgets_and_tiles() {
        let mut s = state(NOTCH);
        // Tiles first, then Last copied; everything else hidden; only two tiles.
        s.settings.set_widget_shown(NotchWidget::Caffeinate, false);
        s.settings.set_widget_shown(NotchWidget::NowPlaying, false);
        s.settings.set_widget_shown(NotchWidget::Schedule, false);
        s.settings.set_widget_shown(NotchWidget::Sound, false);
        s.settings.move_widget(NotchWidget::QuickLaunch, -1);
        s.settings.move_widget(NotchWidget::QuickLaunch, -1);
        s.settings.set_tile_shown(NotchTile::Snippets, false);
        s.settings.set_tile_shown(NotchTile::Notes, false);
        for _ in 0..3 {
            s.settings.move_tile(NotchTile::Quicklinks, -1);
        }

        let quicklinks = FOCUS_TILE0 + QuickTarget::Quicklinks.index();
        let clipboard = FOCUS_TILE0 + QuickTarget::Clipboard.index();
        assert_eq!(
            s.focus_rows(),
            vec![vec![quicklinks, clipboard], vec![FOCUS_PASTE]]
        );
        assert_eq!(
            s.first_focus(),
            quicklinks,
            "focus starts on the first control"
        );
        s.expanded = Some(OpenedBy::Click);
        s.settle();
        assert_eq!(
            s.frame.expect("shown").h,
            (PANEL_TOP + TILES_H + SECTION_GAP + LAST_H + PANEL_BOTTOM).round()
        );
        assert_eq!(tab_focus(&s.focus_rows(), FOCUS_PASTE, false), quicklinks);

        // Side drawer: three tiles make two rows, the last one alone.
        s.settings.set_tile_shown(NotchTile::Notes, true);
        let side = focus_rows_for(&s.settings, true, false, &s.schedule, false, false);
        assert_eq!(side.len(), 3);
        assert_eq!(side[1].len(), 1);
    }

    fn playing(s: &mut NotchState, position: f64) {
        s.now_playing = Lookup::Track(Track {
            player: Player::Music,
            playing: true,
            title: "Song".into(),
            artist: "Artist".into(),
            album: String::new(),
            duration: 200.0,
            position,
            id: "1".into(),
            via: None,
            exact: true,
        });
    }

    #[test]
    fn player_card_shows_only_with_a_track_or_a_permission_note() {
        let mut s = state(NOTCH);
        s.expanded = Some(OpenedBy::Click);
        s.settle();
        let without = s.frame.expect("shown").h;
        assert!(!s.focus_rows().iter().any(|r| r.contains(&FOCUS_PLAY)));

        playing(&mut s, 0.0);
        s.settle();
        assert_eq!(s.frame.expect("shown").h, without + NOW_H + SECTION_GAP);
        // Right under the Caffeinate rows, by default.
        assert_eq!(s.focus_rows()[2], vec![FOCUS_PREV, FOCUS_PLAY, FOCUS_NEXT]);

        // A permission note takes the room but has no buttons.
        s.now_playing = Lookup::NotPermitted(Player::Music);
        s.settle();
        assert_eq!(s.frame.expect("shown").h, without + NOW_H + SECTION_GAP);
        assert!(!s.focus_rows().iter().any(|r| r.contains(&FOCUS_PLAY)));

        // Hidden in Settings: no room even with a track.
        playing(&mut s, 0.0);
        s.settings.set_widget_shown(NotchWidget::NowPlaying, false);
        s.settle();
        assert_eq!(s.frame.expect("shown").h, without);
    }

    #[test]
    fn transport_buttons_send_commands_and_play_pause_flips_at_once() {
        let mut s = state(NOTCH);
        let sent = with_sink(&mut s);
        playing(&mut s, 50.0);
        s.now_playing_at = 10.0;
        s.last_clock = 14.0;
        let Lookup::Track(t) = &s.now_playing else {
            unreachable!()
        };
        assert_eq!(s.track_position(t), 54.0, "time runs on while playing");

        s.player_control(Control::PlayPause);
        let Lookup::Track(t) = &s.now_playing else {
            unreachable!()
        };
        assert!(!t.playing);
        s.last_clock = 30.0;
        assert_eq!(s.track_position(t), 54.0, "and stops when paused");

        s.player_control(Control::Next);
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                NotchCommand::Player(Player::Music, Control::PlayPause),
                NotchCommand::Player(Player::Music, Control::Next)
            ]
        );
        // The position never runs past the end.
        playing(&mut s, 199.0);
        s.now_playing_at = 0.0;
        s.last_clock = 60.0;
        let Lookup::Track(t) = &s.now_playing else {
            unreachable!()
        };
        assert_eq!(s.track_position(t), 200.0);
    }

    #[test]
    fn browser_tab_buttons_reread_the_tab_instead_of_guessing() {
        let mut s = state(NOTCH);
        let sent = with_sink(&mut s);
        playing(&mut s, 0.0);
        if let Lookup::Track(t) = &mut s.now_playing {
            t.player = Player::YouTubeMusic;
            t.exact = false;
        }
        s.last_clock = 5.0;
        s.player_control(Control::PlayPause);
        let Lookup::Track(t) = &s.now_playing else {
            unreachable!()
        };
        assert!(t.playing, "unknown state is left alone");
        assert_eq!(s.player_refresh_due, Some(5.0 + TAB_REFRESH_SECS));
        assert_eq!(
            *sent.lock().unwrap(),
            vec![NotchCommand::Player(
                Player::YouTubeMusic,
                Control::PlayPause
            )]
        );
    }

    #[test]
    fn track_times_read_like_a_player() {
        assert_eq!(track_time(0.0), "0:00");
        assert_eq!(track_time(83.9), "1:23");
        assert_eq!(track_time(3725.0), "1:02:05");
        assert_eq!(track_time(-3.0), "0:00");
    }

    #[test]
    fn empty_panel_keeps_room_for_its_note() {
        let mut s = state(NOTCH);
        for w in launch_core::NOTCH_WIDGETS {
            s.settings.set_widget_shown(w, false);
        }
        assert!(s.focus_rows().is_empty());
        s.expanded = Some(OpenedBy::Click);
        s.settle();
        assert_eq!(
            s.frame.expect("shown").h,
            (PANEL_TOP + EMPTY_H + PANEL_BOTTOM).round()
        );
        // Arrows and Tab have nowhere to go.
        assert_eq!(
            move_focus_in(&s.focus_rows(), FOCUS_TOGGLE, 0, 1),
            FOCUS_TOGGLE
        );
        assert_eq!(
            tab_focus(&s.focus_rows(), FOCUS_TOGGLE, false),
            FOCUS_TOGGLE
        );
    }

    #[test]
    fn hidden_when_disabled_or_menu_bar_hidden() {
        let mut s = state(NOTCH);
        s.settings.enabled = false;
        assert_eq!(s.target_box(), None);
        s.settings.enabled = true;
        s.menu_bar_hidden = true;
        assert_eq!(s.target_box(), None);
    }

    #[test]
    fn remaining_labels() {
        assert_eq!(remaining_label(42 * 60), "42m");
        assert_eq!(remaining_label(41 * 60 + 1), "42m");
        assert_eq!(remaining_label(30), "1m");
        assert_eq!(remaining_label(0), "0m");
        assert_eq!(remaining_label(125 * 60), "2h 05m");
    }

    #[test]
    fn spring_lands_and_is_monotonic() {
        let mut last = 0.0;
        for i in 0..=40 {
            let v = spring(i as f64 * 0.01);
            assert!(v >= last && v <= 1.0);
            last = v;
        }
        assert!(spring(0.22) > 0.95);
        assert_eq!(spring(ANIM_SECS), 1.0);
    }

    #[test]
    fn ring_arc_ends_where_expected() {
        assert_eq!(ring_svg(0.25), "M 12 3 A 9 9 0 0 1 21 12");
        assert!(ring_svg(0.75).contains(" 0 1 1 "), "large arc past half");
    }

    #[test]
    fn edge_alignment_start_center_end_and_clamping() {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for alignment in [
            NotchAlignment::Start,
            NotchAlignment::Center,
            NotchAlignment::End,
        ] {
            let mut hb = state(Anchor::Edge {
                edge: NotchPosition::Bottom,
                alignment,
                screen_w: 1920.0,
                screen_h: 1080.0,
                menu_bar: 25.0,
            });
            hb.expanded = Some(OpenedBy::Click);
            hb.settle();
            xs.push(hb.frame.expect("bottom frame").x);

            let mut hl = state(Anchor::Edge {
                edge: NotchPosition::Left,
                alignment,
                screen_w: 1920.0,
                screen_h: 1080.0,
                menu_bar: 25.0,
            });
            hl.expanded = Some(OpenedBy::Click);
            hl.settle();
            ys.push(hl.frame.expect("left frame").y);
        }
        assert!(
            xs[0] < xs[1] && xs[1] < xs[2],
            "expected Start < Center < End x: {xs:?}"
        );
        assert!(
            ys[0] < ys[1] && ys[1] < ys[2],
            "expected Start < Center < End y: {ys:?}"
        );

        // Tiny screen must clamp safely without panicking.
        for edge in [NotchPosition::Left, NotchPosition::Bottom] {
            let mut tiny = state(Anchor::Edge {
                edge,
                alignment: NotchAlignment::End,
                screen_w: 200.0,
                screen_h: 200.0,
                menu_bar: 25.0,
            });
            tiny.expanded = Some(OpenedBy::Click);
            tiny.settle();
            assert!(tiny.frame.is_some());
        }
    }

    #[test]
    fn notch_tile_pair_handles_all_icon_themes() {
        let colourful = crate::theme::bundled_palette_with_icons(
            launch_core::ThemeRef::tokyo_night().as_str(),
            4,
            launch_core::IconTheme::Colourful,
        );
        let tinted = crate::theme::bundled_palette_with_icons(
            launch_core::ThemeRef::tokyo_night().as_str(),
            4,
            launch_core::IconTheme::Tinted,
        );
        let accent = crate::theme::bundled_palette_with_icons(
            launch_core::ThemeRef::tokyo_night().as_str(),
            4,
            launch_core::IconTheme::Accent,
        );
        let mono = crate::theme::bundled_palette_with_icons(
            launch_core::ThemeRef::tokyo_night().as_str(),
            4,
            launch_core::IconTheme::Mono,
        );

        for p in [&colourful, &tinted, &accent, &mono] {
            let (bg, fg) = p.notch_tile_pair(0);
            assert!(bg.a > 0.0 && fg.a > 0.0);
            assert_ne!(bg, fg);
        }
        assert_ne!(colourful.notch_tile_pair(0), tinted.notch_tile_pair(0));
        assert_eq!(accent.notch_tile_pair(0), accent.notch_tile_pair(1));
        let (_, mono_fg) = mono.notch_tile_pair(2);
        assert!((mono_fg.r - mono_fg.g).abs() < 1e-6 && (mono_fg.g - mono_fg.b).abs() < 1e-6);
    }

    #[test]
    fn notch_colors_differ_across_variants_and_themes() {
        let dark = crate::theme::bundled_palette(launch_core::ThemeRef::TOKYO_NIGHT, 4);
        let light = crate::theme::bundled_palette(launch_core::ThemeRef::LIGHT, 4);

        for p in [&dark, &light] {
            let black = p.notch_colors(NotchColorVariant::Black);
            let theme = p.notch_colors(NotchColorVariant::Theme);
            let tinted = p.notch_colors(NotchColorVariant::Tinted);
            let accent = p.notch_colors(NotchColorVariant::Accent);

            assert_eq!(black.shell, BLACK);
            assert!(black.shell_border.is_none());
            assert_eq!(theme.shell, p.bg);
            assert_eq!(accent.shell, p.accent);
            assert!(theme.shell_border.is_some());
            assert!(tinted.shell_border.is_some());
            assert!(accent.shell_border.is_some());

            let shells = [black.shell, theme.shell, tinted.shell, accent.shell];
            for i in 0..shells.len() {
                for j in (i + 1)..shells.len() {
                    assert_ne!(shells[i], shells[j], "variant {i} and {j} shells match");
                }
            }
        }
    }

    #[test]
    fn collapsed_notch_rejects_stray_focus_and_clears_has_keys_on_collapse() {
        let mut rt = rune::Runtime::new(
            state(NOTCH),
            notch_view,
            (320.0, 260.0),
            rune::Env::new(true, 2.0),
        );
        rt.frame(0.0);

        // Stray focus while collapsed must immediately drop `has_keys`.
        rt.update(|s, tx| s.on_focus(true, tx));
        assert!(!rt.state.has_keys);

        // Expanding and gaining focus keeps `has_keys` until collapse clears it.
        rt.update(|s, tx| {
            s.expand(OpenedBy::Hotkey, tx);
            s.on_focus(true, tx);
        });
        assert!(rt.state.has_keys);
        rt.update(|s, tx| s.collapse(tx));
        assert!(!rt.state.has_keys);
        assert!(rt.state.expanded.is_none());
    }

    /// The macOS panel layout, which has the Schedule row (not on Linux or Windows).
    #[cfg(target_os = "macos")]
    mod macos_layout {
        use super::*;

        #[test]
        fn expanded_panel_is_560_wide_with_camera_padding() {
            let mut s = state(NOTCH);
            s.expanded = Some(OpenedBy::Click);
            s.settle();
            let f = s.frame.expect("shown");
            assert_eq!(f.w, PANEL_W);
            assert_eq!(
                f.h,
                (PANEL_TOP + PANEL_CONTENT_H + MEDIA_H + SECTION_GAP + PANEL_BOTTOM).round()
            );
            assert_eq!(s.shape.r, PANEL_RADIUS);

            // Hiding sound and brightness gives the row's height back.
            s.settings.set_widget_shown(NotchWidget::Sound, false);
            s.settle();
            assert_eq!(
                s.frame.expect("shown").h,
                (PANEL_TOP + PANEL_CONTENT_H + PANEL_BOTTOM).round()
            );
        }

        fn rows(vertical: bool, media: bool) -> Vec<Vec<usize>> {
            let mut settings = NotchSettings::default();
            settings.set_widget_shown(NotchWidget::Sound, media);
            focus_rows_for(
                &settings,
                vertical,
                false,
                &ScheduleSnap::default(),
                false,
                false,
            )
        }

        #[test]
        fn arrow_keys_reach_the_sound_and_brightness_row() {
            let wide = &rows(false, true);
            // Schedule sits between Caffeinate and Sound.
            assert_eq!(move_focus_in(wide, FOCUS_CHIP0, 0, 1), FOCUS_SCHEDULE);
            assert_eq!(move_focus_in(wide, FOCUS_DISPLAY, 0, 1), FOCUS_SCHEDULE);
            assert_eq!(move_focus_in(wide, FOCUS_SCHEDULE, 0, 1), FOCUS_VOLUME);
            assert_eq!(move_focus_in(wide, FOCUS_VOLUME, 0, 1), FOCUS_TILE0);
            assert_eq!(move_focus_in(wide, FOCUS_BRIGHTNESS, 0, 1), FOCUS_TILE0 + 3);

            let side = &rows(true, true);
            assert_eq!(move_focus_in(side, FOCUS_DISPLAY, 0, 1), FOCUS_SCHEDULE);
            assert_eq!(move_focus_in(side, FOCUS_SCHEDULE, 0, 1), FOCUS_VOLUME);
            assert_eq!(move_focus_in(side, FOCUS_VOLUME, 0, 1), FOCUS_BRIGHTNESS);
            assert_eq!(move_focus_in(side, FOCUS_BRIGHTNESS, 0, 1), FOCUS_TILE0);

            // Sound hidden: Schedule still sits above the tiles.
            assert_eq!(
                move_focus_in(&rows(false, false), FOCUS_CHIP0, 0, 1),
                FOCUS_SCHEDULE
            );
            assert_eq!(
                move_focus_in(&rows(false, false), FOCUS_SCHEDULE, 0, 1),
                FOCUS_TILE0
            );
        }

        #[test]
        fn arrow_keys_move_between_rows_and_columns() {
            assert_eq!(move_focus(FOCUS_TOGGLE, 0, 1), FOCUS_CHIP0);
            assert_eq!(move_focus(FOCUS_CHIP0, 1, 0), FOCUS_CHIP0 + 1);
            assert_eq!(
                move_focus(FOCUS_CHIP0, -1, 0),
                FOCUS_CHIP0,
                "clamps at the row start"
            );
            assert_eq!(move_focus(FOCUS_DISPLAY, 0, 1), FOCUS_SCHEDULE);
            assert_eq!(move_focus(FOCUS_SCHEDULE, 0, 1), FOCUS_TILE0);
            assert_eq!(move_focus(FOCUS_TILE0 + 1, 0, 1), FOCUS_PASTE);
            assert_eq!(move_focus(FOCUS_PASTE, 0, 1), FOCUS_PASTE);
            assert_eq!(move_focus(FOCUS_PASTE, 0, -1), FOCUS_TILE0);
        }

        #[test]
        fn edge_anchors_position_and_pop_out_direction() {
            for edge in [
                NotchPosition::Top,
                NotchPosition::Bottom,
                NotchPosition::Left,
                NotchPosition::Right,
            ] {
                let mut s = state(Anchor::Edge {
                    edge,
                    alignment: NotchAlignment::Center,
                    screen_w: 1920.0,
                    screen_h: 1080.0,
                    menu_bar: 25.0,
                });
                s.settle();
                let idle = s.frame.expect("idle edge tab stays mounted");
                match edge {
                    NotchPosition::Left => {
                        assert_eq!(idle.x, 0.0);
                        assert_eq!(idle.w, EDGE_TAB_THICK);
                        assert_eq!(idle.h, EDGE_TAB_LEN_V);
                    }
                    NotchPosition::Right => {
                        assert_eq!(idle.x + idle.w, 1920.0);
                        assert_eq!(idle.w, EDGE_TAB_THICK);
                        assert_eq!(idle.h, EDGE_TAB_LEN_V);
                    }
                    NotchPosition::Bottom => {
                        assert_eq!(idle.y + idle.h, 1080.0);
                        assert_eq!(idle.w, EDGE_TAB_LEN_H);
                        assert_eq!(idle.h, EDGE_TAB_THICK);
                    }
                    NotchPosition::Top => {
                        assert_eq!(idle.y, 0.0);
                        assert_eq!(idle.w, EDGE_TAB_LEN_H);
                        assert_eq!(idle.h, EDGE_TAB_THICK);
                    }
                }

                s.expanded = Some(OpenedBy::Click);
                s.settle();
                let open = s.frame.expect("expanded edge drawer");
                match edge {
                    NotchPosition::Left => {
                        assert_eq!(open.x, 0.0);
                        assert_eq!(open.w, SIDE_PANEL_W);
                    }
                    NotchPosition::Right => {
                        assert_eq!(open.x + open.w, 1920.0);
                        assert_eq!(open.w, SIDE_PANEL_W);
                    }
                    NotchPosition::Bottom => {
                        assert_eq!(open.y + open.h, 1080.0);
                        assert_eq!(open.w, PANEL_W);
                    }
                    NotchPosition::Top => {
                        assert_eq!(open.y, 0.0);
                        assert_eq!(open.w, PANEL_W);
                        assert_eq!(
                            open.h,
                            (PILL_PANEL_TOP
                                + PANEL_CONTENT_H
                                + MEDIA_H
                                + SECTION_GAP
                                + PANEL_BOTTOM)
                                .round()
                        );
                    }
                }
            }
        }

        #[test]
        fn vertical_focus_navigation_covers_six_rows() {
            assert_eq!(move_focus_for(FOCUS_TOGGLE, 0, 1, true, false), FOCUS_CHIP0);
            assert_eq!(
                move_focus_for(FOCUS_CHIP0, 0, 1, true, false),
                FOCUS_DISPLAY
            );
            assert_eq!(
                move_focus_for(FOCUS_DISPLAY, 0, 1, true, false),
                FOCUS_SCHEDULE
            );
            assert_eq!(
                move_focus_for(FOCUS_SCHEDULE, 0, 1, true, false),
                FOCUS_TILE0
            );
            assert_eq!(
                move_focus_for(FOCUS_TILE0 + 1, 0, 1, true, false),
                FOCUS_TILE0 + 3
            );
            assert_eq!(
                move_focus_for(FOCUS_TILE0 + 3, -1, 0, true, false),
                FOCUS_TILE0 + 2
            );
            assert_eq!(
                move_focus_for(FOCUS_TILE0 + 2, 0, 1, true, false),
                FOCUS_PASTE
            );
            assert_eq!(
                move_focus_for(FOCUS_PASTE, 0, -1, true, false),
                FOCUS_TILE0 + 2
            );
        }
    }

    #[test]
    fn night_light_and_keyboard_layout_controls_resize_and_emit_commands() {
        assert_eq!(night_light_fraction(NIGHT_LIGHT_NEUTRAL), 0.0);
        assert_eq!(night_light_fraction(NIGHT_LIGHT_MIN), 1.0);
        assert!((night_light_fraction(4000) - 0.5).abs() < 1e-6);
        assert_eq!(kelvin_for_fraction(0.0), NIGHT_LIGHT_NEUTRAL);
        assert_eq!(kelvin_for_fraction(1.0), NIGHT_LIGHT_MIN);
        assert_eq!(kelvin_for_fraction(0.5), 4000);
        assert_eq!(kelvin_for_fraction(-1.0), NIGHT_LIGHT_NEUTRAL);
        assert_eq!(kelvin_for_fraction(2.0), NIGHT_LIGHT_MIN);

        let mut rt = rune::Runtime::new(
            state(NOTCH),
            notch_view,
            (640.0, 480.0),
            rune::Env::new(true, 2.0),
        );
        rt.on_key = Some(NotchState::on_key);
        let sent = with_sink(&mut rt.state);
        let mut t = 0.0;
        rt.frame(t);
        rt.update(|s, _| {
            s.expanded = Some(OpenedBy::Click);
            s.settle();
        });
        let base_h = rt.state.frame.expect("expanded base frame").h;

        // Receiving hyprsunset temperature expands height and puts FOCUS_NIGHT_LIGHT into focus_rows.
        rt.update(|s, tx| {
            s.set_night_light_state(Some(4000), tx);
            s.settle();
        });
        assert!(
            rt.state
                .focus_rows()
                .iter()
                .any(|r| r.contains(&FOCUS_NIGHT_LIGHT))
        );
        let night_h = rt.state.frame.expect("frame with night light").h;
        assert_eq!(night_h, (base_h + MEDIA_H + SIDE_GAP).round());

        // Toggle night light alternates between neutral (6000 K) and night_light_warm (4000 K).
        rt.update(|s, _| s.toggle_night_light());
        assert_eq!(rt.state.night_light, Some(NIGHT_LIGHT_NEUTRAL));
        rt.update(|s, _| s.toggle_night_light());
        assert_eq!(rt.state.night_light, Some(4000));
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                NotchCommand::SetNightLight(NIGHT_LIGHT_NEUTRAL),
                NotchCommand::SetNightLight(4000),
            ]
        );

        // Left/Right arrows step colour temperature when FOCUS_NIGHT_LIGHT is focused.
        sent.lock().unwrap().clear();
        rt.update(|s, _| {
            s.focus = FOCUS_NIGHT_LIGHT;
        });
        rt.key(KeyEvent {
            key: Key::Right,
            mods: rune::Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.night_light, Some(3800));
        rt.key(KeyEvent {
            key: Key::Left,
            mods: rune::Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(rt.state.night_light, Some(4000));
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                NotchCommand::SetNightLight(3800),
                NotchCommand::SetNightLight(4000),
            ]
        );

        // Keyboard layout row increases height further and Enter on FOCUS_LAYOUT cycles layout.
        sent.lock().unwrap().clear();
        rt.update(|s, tx| {
            s.set_keyboard_layout(
                Some(LayoutSnap {
                    short: "US".to_owned(),
                    full: "English (US)".to_owned(),
                    active: 0,
                    count: 2,
                }),
                tx,
            );
            s.settle();
        });
        let layout_h = rt.state.frame.expect("frame with layout").h;
        assert_eq!(
            layout_h,
            (base_h + MEDIA_H + SIDE_GAP + MEDIA_H + SECTION_GAP).round()
        );
        assert!(
            rt.state
                .focus_rows()
                .iter()
                .any(|r| r.contains(&FOCUS_LAYOUT))
        );

        rt.update(|s, _| {
            s.focus = FOCUS_LAYOUT;
        });
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: rune::Mods::default(),
        });
        t += 0.016;
        rt.frame(t);
        assert_eq!(
            *sent.lock().unwrap(),
            vec![NotchCommand::CycleKeyboardLayout]
        );
    }
}
