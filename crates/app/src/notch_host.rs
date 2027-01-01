//! Hosts the virtual notch: one Rune overlay per display slot, fed through a cloneable
//! [`NotchLink`]. AppKit hover and screen/Space changes arrive through `launch-macos-ffi`
//! (the only crate allowed `unsafe`); everything here is safe.
//!
//! Windows has no notch, so the primary display gets an "island" of [`ISLAND`] size at its top
//! centre that behaves like one: a topmost overlay with no taskbar button that doesn't take
//! focus when it shows, opening on hover (the overlay's own pointer enter/leave) or the notch
//! hotkey. Sound, brightness and now playing come from Core Audio, DDC/CI or WMI, and WinRT's
//! media sessions.

use std::cell::RefCell;
use std::rc::Rc;
#[cfg(target_os = "linux")]
use std::sync::atomic::AtomicU64;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use launch_core::{NotchAlignment, NotchDisplays, NotchPosition, NotchSettings, NotchWithoutNotch};
use launch_macos_ffi::ScreenInfo;
use rune::{
    App, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlaySpec, Tx,
};

use crate::notch::{
    Anchor, BedtimeSnap, CafSnapshot, CommandSink, NotchCommand, NotchState, ScheduleAccess,
    ScheduleSnap, SlotPlacement, Toast, ToastKind, notch_view,
};
use crate::schedule_view;
use crate::url_open;
use launch_quicklinks::OpenTarget;

/// Overlays made at startup. Rune can't add overlays later, so displays plugged in afterwards
/// reuse spare slots.
pub const SLOTS: usize = 3;
/// Menu-bar height assumed for a pill when AppKit reports none but the bar is up.
const FALLBACK_MENU_BAR: f32 = 24.0;
/// Width and height of the Windows island at rest, in points: narrower than a MacBook notch so
/// it covers little of a maximised window's title bar.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub const ISLAND: (f32, f32) = (160.0, 24.0);

/// A Windows screen with the island as its "notch", centred at the top.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn with_island(mut screen: ScreenInfo) -> ScreenInfo {
    screen.notch = Some(launch_macos_ffi::NotchRect {
        x: ((screen.width - ISLAND.0) / 2.0).max(0.0).round(),
        width: ISLAND.0,
        height: ISLAND.1,
    });
    screen
}

/// What one slot shows: a display and where on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotAssignment {
    pub placement: SlotPlacement,
    pub menu_bar_hidden: bool,
}

/// Picks the displays that show the notch and where, for up to `slots` overlays. Built-in only
/// falls back to the main display when no built-in screen is connected (lid closed), so status
/// stays visible.
pub fn assign_slots(
    screens: &[ScreenInfo],
    settings: &NotchSettings,
    slots: usize,
) -> Vec<Option<SlotAssignment>> {
    assign_slots_on(screens, settings, slots, cfg!(target_os = "linux"))
}

/// [`assign_slots`] for a platform. On Linux (`linux`) the overlay is a layer-shell surface
/// that the compositor already keeps below the bar, so there is no menu-bar offset and the
/// bar is never "hidden"; and "Hide" there means panel only: nothing at rest, but the panel
/// still opens from `launch --panel`, the tray or the hotkey.
pub fn assign_slots_on(
    screens: &[ScreenInfo],
    settings: &NotchSettings,
    slots: usize,
    linux: bool,
) -> Vec<Option<SlotAssignment>> {
    let mut out = vec![None; slots];
    if !settings.enabled {
        return out;
    }
    let chosen: Vec<&ScreenInfo> = match settings.displays {
        NotchDisplays::All => screens.iter().collect(),
        NotchDisplays::BuiltIn => {
            let builtin: Vec<&ScreenInfo> = screens.iter().filter(|s| s.builtin).collect();
            if builtin.is_empty() {
                screens.first().into_iter().collect()
            } else {
                builtin
            }
        }
    };
    let mut i = 0;
    for screen in chosen {
        if i >= slots {
            break;
        }
        let menu_bar = if linux {
            0.0
        } else if screen.menu_bar_height > 0.0 {
            screen.menu_bar_height
        } else {
            FALLBACK_MENU_BAR
        };
        let bar_hidden = !linux && screen.menu_bar_height <= 0.0;
        let assignment = if settings.position != NotchPosition::Top {
            if !linux && screen.notch.is_none() && settings.without_notch == NotchWithoutNotch::Hide
            {
                continue;
            }
            SlotAssignment {
                placement: SlotPlacement {
                    display_id: screen.display_id,
                    anchor: Anchor::Edge {
                        edge: settings.position,
                        alignment: settings.alignment,
                        screen_w: screen.width,
                        screen_h: screen.height,
                        menu_bar,
                    },
                },
                menu_bar_hidden: screen.notch.is_none() && bar_hidden,
            }
        } else if let Some(n) = screen.notch {
            SlotAssignment {
                placement: SlotPlacement {
                    display_id: screen.display_id,
                    anchor: Anchor::Notch {
                        x: n.x,
                        width: n.width,
                        height: n.height,
                    },
                },
                // Fullscreen Spaces are handled by the window's collection behaviour; the
                // notch area itself is always black.
                menu_bar_hidden: false,
            }
        } else {
            match settings.without_notch {
                NotchWithoutNotch::Hide if !linux => continue,
                NotchWithoutNotch::FloatingPill | NotchWithoutNotch::Hide => SlotAssignment {
                    placement: SlotPlacement {
                        display_id: screen.display_id,
                        anchor: Anchor::Pill {
                            screen_w: screen.width,
                            menu_bar,
                            // The macOS pill sits where the notch would; Linux bars often
                            // use their centre, so the panel follows Edge alignment there.
                            alignment: if linux {
                                settings.alignment
                            } else {
                                NotchAlignment::Center
                            },
                        },
                    },
                    menu_bar_hidden: bar_hidden,
                },
                NotchWithoutNotch::EdgeBar => SlotAssignment {
                    placement: SlotPlacement {
                        display_id: screen.display_id,
                        anchor: Anchor::Edge {
                            edge: NotchPosition::Top,
                            alignment: settings.alignment,
                            screen_w: screen.width,
                            screen_h: screen.height,
                            menu_bar,
                        },
                    },
                    menu_bar_hidden: bar_hidden,
                },
            }
        };
        out[i] = Some(assignment);
        i += 1;
    }
    out
}

/// The screens the notch can use now. On Linux: Hyprland's focused monitor (the layer surface
/// appears on the focused output), its usable area below any bar; a 1280×800 stand-in off
/// Hyprland so the panel still opens. Elsewhere: AppKit's screens (main thread only).
fn current_screens() -> Vec<ScreenInfo> {
    #[cfg(target_os = "linux")]
    {
        let monitors = crate::hyprland::monitors();
        let monitor = monitors
            .iter()
            .find(|m| m.focused)
            .or_else(|| monitors.first());
        let (display_id, name, width, height) = monitor.map_or_else(
            || (0, "Display".to_owned(), 1280.0, 800.0),
            |m| (m.id, m.name.clone(), m.width, m.height),
        );
        vec![ScreenInfo {
            display_id,
            name,
            builtin: true,
            width,
            height,
            menu_bar_height: 0.0,
            notch: None,
        }]
    }
    #[cfg(target_os = "windows")]
    {
        launch_macos_ffi::screens()
            .into_iter()
            .map(with_island)
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        launch_macos_ffi::screens()
    }
}

struct Inner {
    slots: Mutex<Vec<OverlayHandle<NotchState>>>,
    settings: Mutex<NotchSettings>,
    shortcut: Mutex<Option<(rune::Shortcut, rune::ShortcutId)>>,
    player: PlayerLink,
    schedule: ScheduleLink,
    /// "Match Hyprland corners and gaps" (Linux), from the theme prefs.
    match_hypr_shape: AtomicBool,
    #[cfg(target_os = "linux")]
    hypr_events: Mutex<Option<Arc<crate::hyprland::events::Revisions>>>,
    #[cfg(target_os = "linux")]
    seen_monitors_rev: AtomicU64,
    #[cfg(target_os = "linux")]
    seen_config_rev: AtomicU64,
}

/// Longer side of the artwork handed to the notch, in pixels (48 pt at 2×, with headroom).
const ARTWORK_PX: u32 = 160;
/// Days of Calendar events the Schedule widget asks EventKit for.
const SCHEDULE_AGENDA_DAYS: i64 = 7;

/// Now-playing bookkeeping shared by the lookup thread and the observers.
#[derive(Default)]
struct PlayerLink {
    /// A lookup thread is running.
    busy: AtomicBool,
    /// Another lookup was asked for while one ran.
    again: AtomicBool,
    /// The player that last posted a change: preferred when none is playing.
    recent: Mutex<Option<crate::now_playing::Player>>,
    /// The track the artwork is for (player, id, title).
    art_key: Mutex<Option<(crate::now_playing::Player, String, String)>>,
    /// The artwork, shared with every slot.
    artwork: rune::Pixels,
}

/// Schedule bookkeeping: last EventKit fetch, shared by the refresh thread and open-event.
#[derive(Default)]
struct ScheduleLink {
    busy: AtomicBool,
    again: AtomicBool,
    /// Full EventKit rows for the last snapshot (so OpenScheduleEvent can deep-link).
    events: Mutex<Vec<launch_macos_ffi::CalendarEvent>>,
}

/// Cloneable, thread-safe handle the launcher, Settings and Caffeinate use to drive the notch.
/// A link with no slots (headless, notch never built) ignores everything.
#[derive(Clone)]
pub struct NotchLink {
    inner: Arc<Inner>,
}

impl Default for NotchLink {
    fn default() -> Self {
        Self::new(NotchSettings::default())
    }
}

impl NotchLink {
    pub fn new(settings: NotchSettings) -> Self {
        Self {
            inner: Arc::new(Inner {
                slots: Mutex::new(Vec::new()),
                settings: Mutex::new(settings),
                shortcut: Mutex::new(None),
                player: PlayerLink::default(),
                schedule: ScheduleLink::default(),
                match_hypr_shape: AtomicBool::new(true),
                #[cfg(target_os = "linux")]
                hypr_events: Mutex::new(None),
                #[cfg(target_os = "linux")]
                seen_monitors_rev: AtomicU64::new(u64::MAX),
                #[cfg(target_os = "linux")]
                seen_config_rev: AtomicU64::new(u64::MAX),
            }),
        }
    }

    fn settings(&self) -> NotchSettings {
        self.inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn handles(&self) -> Vec<OverlayHandle<NotchState>> {
        self.inner
            .slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Reads the output volume and pushes it to every slot.
    fn refresh_volume(&self) {
        let volume = launch_macos_ffi::output_volume();
        self.broadcast(move |s, _| {
            s.set_volume_state(volume.map(|v| v.level), volume.is_some_and(|v| v.muted));
        });
    }

    /// A brightness reply from BetterDisplay, for whichever slot shows that display.
    #[cfg(target_os = "macos")]
    fn apply_brightness_reply(&self, object: &str) {
        if let Some((display_id, level)) = crate::betterdisplay::parse_get_reply(object) {
            self.broadcast(move |s, _| s.set_brightness_reply(display_id, level));
        }
    }

    /// Sound and brightness commands are handled here (they need neither the launcher nor its
    /// state); everything else goes to `rest`.
    fn media_sink(&self, rest: CommandSink) -> CommandSink {
        let link = self.clone();
        let media = media::Worker::start(link.clone());
        Arc::new(move |cmd| match cmd {
            cmd @ (NotchCommand::RefreshMedia { .. }
            | NotchCommand::SetVolume(_)
            | NotchCommand::SetMuted(_)
            | NotchCommand::SetBrightness { .. }
            | NotchCommand::SetNightLight(_)
            | NotchCommand::RefreshLayout
            | NotchCommand::CycleKeyboardLayout) => media.send(cmd),
            NotchCommand::RefreshNowPlaying => link.refresh_now_playing(),
            NotchCommand::Player(player, control) => {
                // Apple Events wait for the player (and the first time for the Automation
                // prompt), so they never run on the UI thread.
                let _ = std::thread::Builder::new()
                    .name("launch-now-playing".to_owned())
                    .spawn(move || crate::now_playing::control(player, control));
            }
            NotchCommand::RefreshSchedule => link.refresh_schedule(),
            NotchCommand::RequestCalendarAccess => link.request_calendar_access(),
            NotchCommand::OpenScheduleEvent(i) => link.open_schedule_event(i),
            other => rest(other),
        })
    }

    /// Asks Music and Spotify what they're playing on a background thread, then pushes the
    /// answer (and, for a new Music track, its artwork) to every slot. One lookup at a time:
    /// a request while one runs makes it run once more when done.
    fn refresh_now_playing(&self) {
        let player = &self.inner.player;
        if player.busy.swap(true, Ordering::AcqRel) {
            player.again.store(true, Ordering::Release);
            return;
        }
        let link = self.clone();
        let spawned = std::thread::Builder::new()
            .name("launch-now-playing".to_owned())
            .spawn(move || {
                let player = &link.inner.player;
                loop {
                    player.again.store(false, Ordering::Release);
                    link.look_up_now_playing();
                    if player.again.load(Ordering::Acquire) {
                        continue;
                    }
                    player.busy.store(false, Ordering::Release);
                    // A request that came in after the check above but before `busy` cleared
                    // saw a busy thread and only set `again`: take it on unless a new thread has.
                    if !player.again.load(Ordering::Acquire)
                        || player.busy.swap(true, Ordering::AcqRel)
                    {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            player.busy.store(false, Ordering::Release);
        }
    }

    fn look_up_now_playing(&self) {
        use crate::now_playing::{Lookup, artwork, lookup};
        let player = &self.inner.player;
        let recent = *player.recent.lock().unwrap_or_else(|e| e.into_inner());
        let found = lookup(recent);
        let art_key = match &found {
            Lookup::Track(t) => Some((t.player, t.id.clone(), t.title.clone())),
            _ => None,
        };
        let mut last = player.art_key.lock().unwrap_or_else(|e| e.into_inner());
        if *last != art_key {
            let has = match &art_key {
                Some((p, _, _)) => match artwork(*p, ARTWORK_PX) {
                    Some((w, h, rgba)) => {
                        player.artwork.set(w, h, rgba);
                        true
                    }
                    None => false,
                },
                None => false,
            };
            *last = art_key;
            self.broadcast(move |s, _| s.set_has_artwork(has));
        }
        drop(last);
        let found = Arc::new(found);
        self.broadcast(move |s, tx| {
            let clock = tx.clock();
            s.set_now_playing((*found).clone(), clock, tx);
        });
    }

    /// A Windows media session appeared, went, or changed track or state.
    #[cfg(target_os = "windows")]
    fn on_media_sessions_changed(&self) {
        self.broadcast(|s, _| s.on_player_changed());
    }

    /// A player posted its change notification.
    fn on_player_changed(&self, player: crate::now_playing::Player) {
        *self
            .inner
            .player
            .recent
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(player);
        self.broadcast(|s, _| s.on_player_changed());
    }

    /// Asks EventKit for the next few days of events on a background thread.
    fn refresh_schedule(&self) {
        let schedule = &self.inner.schedule;
        if schedule.busy.swap(true, Ordering::AcqRel) {
            schedule.again.store(true, Ordering::Release);
            return;
        }
        let link = self.clone();
        let spawned = std::thread::Builder::new()
            .name("launch-schedule".to_owned())
            .spawn(move || {
                let schedule = &link.inner.schedule;
                loop {
                    schedule.again.store(false, Ordering::Release);
                    link.look_up_schedule();
                    if schedule.again.load(Ordering::Acquire) {
                        continue;
                    }
                    schedule.busy.store(false, Ordering::Release);
                    if !schedule.again.load(Ordering::Acquire)
                        || schedule.busy.swap(true, Ordering::AcqRel)
                    {
                        break;
                    }
                }
            });
        if spawned.is_err() {
            schedule.busy.store(false, Ordering::Release);
        }
    }

    fn look_up_schedule(&self) {
        use launch_macos_ffi::{CalendarAccess, calendar_access, calendar_events};
        let access = match calendar_access() {
            CalendarAccess::Full => ScheduleAccess::Ready,
            CalendarAccess::NotDetermined => ScheduleAccess::NeedPrompt,
            _ => ScheduleAccess::Denied,
        };
        let now = launch_clipboard::now_unix_secs();
        let mut events = if access == ScheduleAccess::Ready {
            let start = jiff::Timestamp::from_second(now)
                .ok()
                .map(|ts| {
                    let z = ts.to_zoned_datetime(jiff::tz::TimeZone::system());
                    z.start_of_day()
                        .map(|d| d.timestamp().as_second())
                        .unwrap_or(now)
                })
                .unwrap_or(now);
            let end = start + SCHEDULE_AGENDA_DAYS * 24 * 60 * 60;
            calendar_events(start, end)
        } else {
            Vec::new()
        };
        // Keep the same upcoming slice the widget shows, so OpenScheduleEvent indexes match.
        events.retain(|e| e.end_unix > now || e.all_day);
        events.sort_by_key(|e| (e.start_unix, e.title.clone()));
        events.truncate(crate::notch::SCHEDULE_MAX_EVENTS);
        *self
            .inner
            .schedule
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = events.clone();
        let events = Arc::new(events);
        self.broadcast(move |s, tx| {
            let snap = ScheduleSnap::from_events(access, (*events).clone(), now, s.time_24h);
            s.set_schedule(snap, tx);
        });
    }

    fn request_calendar_access(&self) {
        let link = self.clone();
        launch_macos_ffi::request_calendar_access(move |ok| {
            if ok {
                link.refresh_schedule();
            } else {
                link.broadcast(|s, tx| {
                    s.set_schedule(
                        ScheduleSnap {
                            access: ScheduleAccess::Denied,
                            events: Vec::new(),
                        },
                        tx,
                    );
                });
            }
        });
    }

    fn open_schedule_event(&self, index: u8) {
        let events = self
            .inner
            .schedule
            .events
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(ev) = events.get(index as usize) else {
            return;
        };
        let url = schedule_view::event_open_url(ev);
        let _ = url_open::open(&OpenTarget::Url(url), None);
    }

    fn broadcast(&self, f: impl Fn(&mut NotchState, &mut Tx) + Send + Sync + 'static) {
        let f = Arc::new(f);
        for handle in self.handles() {
            let f = Arc::clone(&f);
            handle.update(move |s, tx| f(s, tx));
        }
    }

    pub fn set_caffeinate(&self, caf: CafSnapshot) {
        self.broadcast(move |s, tx| s.set_caffeinate(caf, tx));
    }

    /// Shows (or clears) the Sleep Schedule countdown on every slot.
    pub fn set_bedtime(&self, bedtime: Option<BedtimeSnap>) {
        self.broadcast(move |s, tx| s.set_bedtime(bedtime.clone(), tx));
    }

    /// Shows a toast if the user enabled that kind (Settings → Notch → What it shows).
    pub fn push_toast(&self, kind: ToastKind, text: impl Into<String>) {
        let settings = self.settings();
        let wanted = settings.enabled
            && match kind {
                ToastKind::Copied => settings.show_copies,
                ToastKind::Snippet => settings.show_snippets,
                ToastKind::Routine => true,
            };
        if !wanted {
            return;
        }
        let toast = Toast {
            kind,
            text: text.into(),
        };
        self.broadcast(move |s, tx| s.push_toast(toast.clone(), tx));
    }

    pub fn set_last_copied(&self, text: Option<String>) {
        self.broadcast(move |s, _| s.last_copied = text.clone());
    }

    /// New theme or time-format prefs: each overlay re-resolves its palette on its next render.
    pub fn set_theme_prefs(&self, prefs: &launch_core::UserPrefs) {
        self.inner
            .match_hypr_shape
            .store(prefs.hyprland_shape, Ordering::Relaxed);
        let prefs = prefs.clone();
        self.broadcast(move |s, _| {
            s.time_24h = prefs.time_format == launch_core::TimeFormat::H24;
            if let Some(theme) = &mut s.theme {
                theme.prefs = prefs.clone();
                theme.cache.borrow_mut().invalidate();
            }
        });
    }

    pub fn set_tile_hotkeys(&self, hotkeys: [String; 4]) {
        self.broadcast(move |s, _| s.tile_hotkeys = hotkeys.clone());
    }

    /// Whether Settings → Notch is on.
    pub fn enabled(&self) -> bool {
        self.settings().enabled
    }

    /// Applies new Settings → Notch values and re-places every slot.
    pub fn set_settings(&self, settings: NotchSettings) {
        let warm = settings.night_light_kelvin;
        *self
            .inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = settings;
        self.broadcast(move |s, _| {
            if !s
                .night_light
                .is_some_and(|k| k < crate::notch::NIGHT_LIGHT_NEUTRAL)
            {
                s.night_light_warm = warm;
            }
        });
        self.refresh_displays();
    }

    #[cfg(target_os = "linux")]
    pub fn set_hypr_events(&self, events: Option<Arc<crate::hyprland::events::Revisions>>) {
        *self
            .inner
            .hypr_events
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = events;
    }

    #[cfg(target_os = "linux")]
    pub fn on_hypr_config_reloaded(&self) {
        if let Some(ev) = self
            .inner
            .hypr_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            self.inner.seen_config_rev.store(
                ev.get(crate::hyprland::events::Topic::Config),
                Ordering::Release,
            );
        }
        let shape = self
            .inner
            .match_hypr_shape
            .load(Ordering::Relaxed)
            .then(crate::hyprland::shape)
            .flatten()
            .map(|s| (s.rounding, s.gaps_out));
        self.broadcast(move |s, _| {
            s.hypr_shape = shape;
            if let Some(theme) = &mut s.theme {
                theme.cache.borrow_mut().invalidate();
            }
        });
    }

    #[cfg(target_os = "linux")]
    pub fn refresh_keyboard_layout(&self) {
        let snap = crate::hyprland::devices::layouts().and_then(|l| layout_snap(&l));
        self.broadcast(move |s, tx| s.set_keyboard_layout(snap.clone(), tx));
    }

    /// The panel hotkey: closes an open panel, else opens (taking the keys) the first slot
    /// that shows something.
    pub fn toggle_panel(&self) {
        // Hyprland: use the live event counters when running so opening the panel avoids IPC
        // round trips; otherwise re-read monitor geometry and shape on each open.
        #[cfg(target_os = "linux")]
        {
            let events = self
                .inner
                .hypr_events
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let (monitors_stale, config_stale) = match events.as_ref().filter(|e| e.running()) {
                Some(ev) => {
                    use crate::hyprland::events::Topic;
                    let m = ev.get(Topic::Monitors);
                    let c = ev.get(Topic::Config);
                    let prev_m = self.inner.seen_monitors_rev.swap(m, Ordering::AcqRel);
                    let prev_c = self.inner.seen_config_rev.swap(c, Ordering::AcqRel);
                    (prev_m != m, prev_c != c)
                }
                None => (true, true),
            };
            if monitors_stale {
                self.refresh_displays();
            }
            if config_stale {
                let shape = self
                    .inner
                    .match_hypr_shape
                    .load(Ordering::Relaxed)
                    .then(crate::hyprland::shape)
                    .flatten()
                    .map(|s| (s.rounding, s.gaps_out));
                self.broadcast(move |s, _| s.hypr_shape = shape);
            }
        }
        // Windows: no display-change notification reaches Launch, so re-read the primary
        // display (a quick Win32 call) on each toggle.
        #[cfg(target_os = "windows")]
        self.refresh_displays();
        toggle_chain(Arc::new(self.handles()), 0, false);
    }

    /// Registers `next` as the global panel hotkey on the launcher's event loop, replacing the
    /// previous binding (`None` unbinds).
    pub fn rebind_shortcut(
        &self,
        launcher: &rune::AppHandle<crate::Launcher>,
        next: Option<&rune::Shortcut>,
    ) -> Result<(), String> {
        crate::shortcut_ui::rebind_shortcut_slot(
            "Notch panel",
            launcher,
            &self.inner.shortcut,
            next,
            toggle_from_launcher,
            "Could not release the previous notch shortcut.",
        )
    }

    /// Re-reads the screens (main thread only; off it, nothing changes) and re-places slots.
    pub fn refresh_displays(&self) {
        #[cfg(target_os = "linux")]
        if let Some(ev) = self
            .inner
            .hypr_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            self.inner.seen_monitors_rev.store(
                ev.get(crate::hyprland::events::Topic::Monitors),
                Ordering::Release,
            );
        }
        let screens = current_screens();
        if screens.is_empty() {
            return;
        }
        let settings = self.settings();
        let handles = self.handles();
        let assignments = assign_slots(&screens, &settings, handles.len());
        for (handle, assignment) in handles.iter().zip(assignments) {
            let settings = settings.clone();
            handle.update(move |s, tx| {
                let color_changed = s.settings.color_variant != settings.color_variant;
                s.settings = settings;
                if color_changed {
                    tx.color_motion(rune::tok::motion::CALM);
                }
                let placement = assignment.map(|a| a.placement);
                if s.placement != placement {
                    // A new display: drop the old frame so the shape re-enters there.
                    s.placement = placement;
                    s.frame = None;
                    if let Some(host) = &s.host {
                        host.hide();
                    }
                }
                s.menu_bar_hidden = assignment.is_some_and(|a| a.menu_bar_hidden);
                s.sync(tx);
            });
        }
    }
}

fn toggle_from_launcher(s: &mut crate::Launcher, _tx: &mut Tx) {
    s.notch.toggle_panel();
}

/// Walks the slots in order on their own threads' turns: first looking for an open panel to
/// close, then for the first placed slot to open.
fn toggle_chain(handles: Arc<Vec<OverlayHandle<NotchState>>>, i: usize, opening: bool) {
    let Some(handle) = handles.get(i).cloned() else {
        if !opening {
            toggle_chain(handles, 0, true);
        }
        return;
    };
    handle.update(move |s, tx| {
        if !opening && s.expanded.is_some() {
            s.collapse(tx);
        } else if opening
            && s.placement.is_some()
            && (s.frame.is_some()
                || s.target_box().is_some()
                || (s.settings.enabled && s.enabled_here && !s.menu_bar_hidden))
        {
            s.expand(crate::notch::OpenedBy::Hotkey, tx);
        } else {
            toggle_chain(handles, i + 1, opening);
        }
    });
}

thread_local! {
    /// Main-thread AppKit objects that must outlive startup: hover trackers per slot and the
    /// screen/Space observers.
    static TRACKERS: RefCell<Vec<Option<launch_macos_ffi::HoverTracker>>> = const { RefCell::new(Vec::new()) };
    static OBSERVERS: RefCell<Vec<launch_macos_ffi::Observer>> = const { RefCell::new(Vec::new()) };
}

/// Adds the notch overlays to `app` and wires hover, screen and Space notifications. Call on the
/// main thread before the event loop runs (not in headless runs: overlays don't draw there).
/// Whether this desktop can show the notch: everywhere but GNOME, whose compositor has no
/// layer-shell, so Rune could only show it as an ordinary window it can't place or keep on top.
pub fn supported() -> bool {
    !cfg!(target_os = "linux")
        || !launch_search::desktop_entries::current_desktops()
            .iter()
            .any(|d| d.eq_ignore_ascii_case("GNOME"))
}

pub fn install<S: 'static>(
    app: &mut App<S>,
    link: &NotchLink,
    prefs: &launch_core::UserPrefs,
    data_dir: &std::path::Path,
    commands: CommandSink,
) {
    let palette = crate::theme::bundled_palette_with_icons(
        prefs.theme.as_str(),
        prefs.accent_slot,
        prefs.icon_theme,
    );
    let commands = link.media_sink(commands);
    let mut handles = Vec::with_capacity(SLOTS);
    for slot in 0..SLOTS {
        let cell: Rc<RefCell<Option<OverlayHandle<NotchState>>>> = Rc::new(RefCell::new(None));
        let hover_cell = Rc::clone(&cell);
        let spec = OverlaySpec::new("Launch Notch", (200.0, 32.0), notch_view)
            .options(OverlayOptions {
                level: OverlayLevel::AboveStatus,
                // Windows: never take focus (`WS_EX_NOACTIVATE`), so a click on the island
                // doesn't pull the foreground from a game or a fullscreen video. The hotkey
                // still toggles the panel there, without arrow-key navigation.
                keys: if cfg!(target_os = "windows") {
                    KeyPolicy::None
                } else {
                    KeyPolicy::OnDemand
                },
                input: OverlayInput::All,
                exclude_from_capture: false,
                ..Default::default()
            })
            .poll(|s, clock, tx| s.poll(clock, tx))
            .on_key(|s, ev, tx| s.on_key(ev, tx))
            .on_focus(|s, focused, tx| s.on_focus(focused, tx))
            .on_created(move |created| {
                let Some(number) = created.window_number else {
                    return;
                };
                // Stay off fullscreen Spaces (the menu bar is hidden there).
                launch_macos_ffi::set_shows_in_fullscreen(number, false);
                let Some(handle) = hover_cell.borrow().clone() else {
                    return;
                };
                let tracker = launch_macos_ffi::track_hover(number, move |inside| {
                    handle.update(move |s, tx| s.set_hover(inside, tx));
                });
                TRACKERS.with(|t| {
                    let mut t = t.borrow_mut();
                    if t.len() <= slot {
                        t.resize_with(slot + 1, || None);
                    }
                    t[slot] = tracker;
                });
            });
        let mut state = NotchState::new(palette);
        state.settings = link.settings();
        state.time_24h = prefs.time_format == launch_core::TimeFormat::H24;
        state.theme = Some(crate::notch::NotchTheme {
            prefs: prefs.clone(),
            data_dir: data_dir.to_path_buf(),
            cache: RefCell::new(crate::theme::ThemeCache::default()),
        });
        state.commands = Some(Arc::clone(&commands));
        state.artwork = link.inner.player.artwork.clone();
        let handle = app.overlay(spec, state);
        *cell.borrow_mut() = Some(handle.clone());
        let me = handle.clone();
        handle.update(move |s, _| s.host = Some(me));
        handles.push(handle);
    }
    *link.inner.slots.lock().unwrap_or_else(|e| e.into_inner()) = handles;

    let on_screens = link.clone();
    let on_space = link.clone();
    OBSERVERS.with(|o| {
        let mut o = o.borrow_mut();
        o.extend(launch_macos_ffi::on_screen_parameters_change(move || {
            on_screens.refresh_displays();
        }));
        o.extend(launch_macos_ffi::on_active_space_change(move || {
            on_space.refresh_displays();
        }));
        for player in crate::now_playing::PLAYERS {
            let Some(name) = player.changed_notification() else {
                continue;
            };
            let on_change = link.clone();
            o.extend(launch_macos_ffi::on_distributed_notification(
                name,
                move |_| on_change.on_player_changed(player),
            ));
        }
        #[cfg(target_os = "windows")]
        {
            let on_media = link.clone();
            o.extend(launch_macos_ffi::on_media_change(move || {
                on_media.on_media_sessions_changed();
            }));
        }
        #[cfg(target_os = "macos")]
        let on_reply = link.clone();
        #[cfg(target_os = "macos")]
        o.extend(launch_macos_ffi::on_distributed_notification(
            crate::betterdisplay::RESPONSE,
            move |object| {
                if let Some(object) = object {
                    on_reply.apply_brightness_reply(&object);
                }
            },
        ));
    });
    link.refresh_displays();
}

#[cfg(target_os = "linux")]
use linux_media as media;
#[cfg(target_os = "macos")]
use mac_media as media;
#[cfg(target_os = "windows")]
use windows_media as media;

/// macOS sound and brightness: CoreAudio calls are quick, so they run right away; brightness
/// goes to BetterDisplay as a distributed notification (its reply arrives through the
/// observer).
#[cfg(target_os = "macos")]
mod mac_media {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::NotchLink;
    use crate::betterdisplay;
    use crate::notch::NotchCommand;

    pub(super) struct Worker {
        link: NotchLink,
        /// Numbers BetterDisplay requests so replies can be told apart.
        seq: AtomicU64,
    }

    impl Worker {
        pub(super) fn start(link: NotchLink) -> Self {
            Self {
                link,
                seq: AtomicU64::new(0),
            }
        }

        pub(super) fn send(&self, cmd: NotchCommand) {
            match cmd {
                NotchCommand::RefreshMedia { display_id } => {
                    self.link.refresh_volume();
                    let n = self.seq.fetch_add(1, Ordering::Relaxed);
                    launch_macos_ffi::post_distributed_notification(
                        betterdisplay::REQUEST,
                        &betterdisplay::get_request(display_id, n),
                    );
                }
                NotchCommand::SetVolume(level) => {
                    launch_macos_ffi::set_output_volume(level);
                }
                NotchCommand::SetMuted(muted) => {
                    launch_macos_ffi::set_output_muted(muted);
                }
                NotchCommand::SetBrightness { display_id, level } => {
                    launch_macos_ffi::post_distributed_notification(
                        betterdisplay::REQUEST,
                        &betterdisplay::set_request(display_id, level),
                    );
                }
                _ => {}
            }
        }
    }
}

/// Windows sound and brightness run on one worker thread: DDC/CI and WMI take tens of
/// milliseconds a call, and a dragged slider sends many values, so only the latest of each is
/// applied. Brightness is the primary display's (the one the island is on).
#[cfg(target_os = "windows")]
mod windows_media {
    use std::sync::mpsc::{Receiver, Sender, channel};

    use super::NotchLink;
    use crate::notch::NotchCommand;

    pub(super) struct Worker(Sender<NotchCommand>);

    impl Worker {
        pub(super) fn start(link: NotchLink) -> Self {
            let (tx, rx) = channel();
            let _ = std::thread::Builder::new()
                .name("launch-notch-media".to_owned())
                .spawn(move || run(&link, &rx));
            Self(tx)
        }

        pub(super) fn send(&self, cmd: NotchCommand) {
            let _ = self.0.send(cmd);
        }
    }

    #[derive(Default)]
    struct Pending {
        refresh: Option<u32>,
        volume: Option<f32>,
        muted: Option<bool>,
        brightness: Option<f32>,
    }

    fn take(p: &mut Pending, cmd: NotchCommand) {
        match cmd {
            NotchCommand::RefreshMedia { display_id } => p.refresh = Some(display_id),
            NotchCommand::SetVolume(level) => p.volume = Some(level),
            NotchCommand::SetMuted(muted) => p.muted = Some(muted),
            NotchCommand::SetBrightness { level, .. } => p.brightness = Some(level),
            // Night light and keyboard layouts are Hyprland's.
            _ => {}
        }
    }

    fn run(link: &NotchLink, rx: &Receiver<NotchCommand>) {
        while let Ok(first) = rx.recv() {
            let mut p = Pending::default();
            take(&mut p, first);
            while let Ok(more) = rx.try_recv() {
                take(&mut p, more);
            }
            if let Some(level) = p.volume {
                launch_macos_ffi::set_output_volume(level);
            }
            if let Some(muted) = p.muted {
                launch_macos_ffi::set_output_muted(muted);
            }
            if let Some(level) = p.brightness {
                launch_macos_ffi::set_backlight_level(level);
            }
            if let Some(display_id) = p.refresh {
                link.refresh_volume();
                if let Some(level) = launch_macos_ffi::backlight_level() {
                    link.broadcast(move |s, _| s.set_brightness_reply(display_id, level));
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn layout_snap(l: &crate::hyprland::devices::Layouts) -> Option<crate::notch::LayoutSnap> {
    if l.layouts.len() < 2 {
        return None;
    }
    let active = l.active.unwrap_or(0).min(l.layouts.len() - 1);
    let short = crate::hyprland::devices::Layouts::label(&l.layouts[active]);
    let full = if l.active_name.trim().is_empty() {
        short.clone()
    } else {
        l.active_name.clone()
    };
    Some(crate::notch::LayoutSnap {
        short,
        full,
        active,
        count: l.layouts.len(),
    })
}

/// Linux sound and brightness run on one worker thread: the PulseAudio socket and logind can
/// take a moment, and a dragged slider sends many values, so only the latest of each is applied.
#[cfg(target_os = "linux")]
mod linux_media {
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::time::Duration;

    use super::NotchLink;
    use crate::notch::NotchCommand;

    pub(super) struct Worker(Sender<NotchCommand>);

    impl Worker {
        pub(super) fn start(link: NotchLink) -> Self {
            let (tx, rx) = channel();
            let _ = std::thread::Builder::new()
                .name("launch-notch-media".to_owned())
                .spawn(move || run(&link, &rx));
            Self(tx)
        }

        pub(super) fn send(&self, cmd: NotchCommand) {
            let _ = self.0.send(cmd);
        }
    }

    #[derive(Default)]
    struct Pending {
        refresh: Option<u32>,
        volume: Option<f32>,
        muted: Option<bool>,
        brightness: Option<f32>,
        night_light: Option<u32>,
        refresh_layout: bool,
        cycle_layout: bool,
    }

    fn take(p: &mut Pending, cmd: NotchCommand) {
        match cmd {
            NotchCommand::RefreshMedia { display_id } => p.refresh = Some(display_id),
            NotchCommand::SetVolume(level) => p.volume = Some(level),
            NotchCommand::SetMuted(muted) => p.muted = Some(muted),
            NotchCommand::SetBrightness { level, .. } => p.brightness = Some(level),
            NotchCommand::SetNightLight(kelvin) => p.night_light = Some(kelvin),
            NotchCommand::RefreshLayout => p.refresh_layout = true,
            NotchCommand::CycleKeyboardLayout => p.cycle_layout = true,
            _ => {}
        }
    }

    /// How long the sound-server connection stays open after the last command.
    const IDLE: Duration = Duration::from_secs(10);

    fn run(link: &NotchLink, rx: &Receiver<NotchCommand>) {
        // Whether a command ran since the connection was last released: only then is there
        // something to close, so an idle worker blocks without waking.
        let mut busy = false;
        loop {
            let next = if busy {
                rx.recv_timeout(IDLE)
            } else {
                rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let first = match next {
                Ok(cmd) => cmd,
                Err(RecvTimeoutError::Timeout) => {
                    launch_macos_ffi::release_output_volume_connection();
                    busy = false;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            busy = true;
            let mut p = Pending::default();
            take(&mut p, first);
            while let Ok(more) = rx.try_recv() {
                take(&mut p, more);
            }
            if let Some(level) = p.volume {
                launch_macos_ffi::set_output_volume(level);
            }
            if let Some(muted) = p.muted {
                launch_macos_ffi::set_output_muted(muted);
            }
            if let Some(level) = p.brightness
                && !launch_macos_ffi::set_backlight_level(level)
                && link.settings().hyprsunset_brightness
                && let Err(err) = crate::hyprland::sunset::set_gamma(level)
            {
                eprintln!("launch: hyprsunset gamma: {err}");
            }
            if let Some(kelvin) = p.night_light
                && let Err(err) = crate::hyprland::sunset::set_temperature(kelvin)
            {
                eprintln!("launch: hyprsunset temperature: {err}");
            }
            if p.cycle_layout {
                if let Some(l) = crate::hyprland::devices::layouts()
                    && l.layouts.len() > 1
                {
                    let next = (l.active.unwrap_or(0) + 1) % l.layouts.len();
                    let _ = crate::hyprland::devices::switch_to(next);
                    link.refresh_keyboard_layout();
                }
            } else if p.refresh_layout {
                link.refresh_keyboard_layout();
            }
            if let Some(display_id) = p.refresh {
                link.refresh_volume();
                // No backlight (a desktop monitor, a VM): opt-in fallback to hyprsunset gamma.
                let level = launch_macos_ffi::backlight_level().or_else(|| {
                    link.settings()
                        .hyprsunset_brightness
                        .then(crate::hyprland::sunset::gamma)
                        .flatten()
                });
                if let Some(level) = level {
                    link.broadcast(move |s, _| s.set_brightness_reply(display_id, level));
                }
                let temp = crate::hyprland::sunset::temperature();
                link.broadcast(move |s, tx| s.set_night_light_state(temp, tx));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_macos_ffi::NotchRect;

    fn builtin() -> ScreenInfo {
        ScreenInfo {
            display_id: 1,
            name: "Built-in".into(),
            builtin: true,
            width: 1512.0,
            height: 982.0,
            menu_bar_height: 32.0,
            notch: Some(NotchRect {
                x: 662.0,
                width: 188.0,
                height: 32.0,
            }),
        }
    }

    /// The macOS rules; Linux has its own test below.
    fn assign_slots(
        screens: &[ScreenInfo],
        settings: &NotchSettings,
        slots: usize,
    ) -> Vec<Option<SlotAssignment>> {
        assign_slots_on(screens, settings, slots, false)
    }

    #[test]
    fn windows_island_sits_at_the_top_centre_like_a_notch() {
        let primary = with_island(ScreenInfo {
            display_id: 1,
            name: "DISPLAY1".into(),
            builtin: true,
            width: 1920.0,
            height: 1080.0,
            menu_bar_height: 0.0,
            notch: None,
        });
        assert_eq!(
            primary.notch,
            Some(NotchRect {
                x: 880.0,
                width: ISLAND.0,
                height: ISLAND.1,
            })
        );
        let slots = assign_slots(&[primary], &NotchSettings::default(), SLOTS);
        let first = slots[0].expect("the primary display shows the island");
        assert!(!first.menu_bar_hidden);
        assert_eq!(
            first.placement.anchor,
            Anchor::Notch {
                x: 880.0,
                width: ISLAND.0,
                height: ISLAND.1,
            }
        );
        assert!(slots[1..].iter().all(Option::is_none));
    }

    #[test]
    fn linux_keeps_a_panel_slot_below_the_bar_even_when_hidden() {
        let screen = ScreenInfo {
            menu_bar_height: 0.0,
            ..external(0.0)
        };
        for without_notch in [NotchWithoutNotch::FloatingPill, NotchWithoutNotch::Hide] {
            let settings = NotchSettings {
                without_notch,
                ..Default::default()
            };
            let a = assign_slots_on(std::slice::from_ref(&screen), &settings, 1, true);
            let a = a[0].expect("a panel slot");
            assert!(!a.menu_bar_hidden);
            assert_eq!(
                a.placement.anchor,
                Anchor::Pill {
                    screen_w: 1920.0,
                    menu_bar: 0.0,
                    alignment: NotchAlignment::Center,
                }
            );
        }
        let right = NotchSettings {
            position: NotchPosition::Right,
            without_notch: NotchWithoutNotch::Hide,
            ..Default::default()
        };
        let a = assign_slots_on(std::slice::from_ref(&screen), &right, 1, true);
        assert!(matches!(
            a[0].expect("edge slot").placement.anchor,
            Anchor::Edge { menu_bar: 0.0, .. }
        ));
    }

    fn external(menu: f32) -> ScreenInfo {
        ScreenInfo {
            display_id: 2,
            name: "External".into(),
            builtin: false,
            width: 1920.0,
            height: 1080.0,
            menu_bar_height: menu,
            notch: None,
        }
    }

    #[test]
    fn built_in_only_by_default() {
        let a = assign_slots(&[external(25.0), builtin()], &NotchSettings::default(), 3);
        assert_eq!(a.iter().flatten().count(), 1);
        let first = a[0].expect("slot 0");
        assert_eq!(first.placement.display_id, 1);
        assert!(matches!(first.placement.anchor, Anchor::Notch { width, .. } if width == 188.0));
    }

    #[test]
    fn all_displays_gives_external_a_pill() {
        let settings = NotchSettings {
            displays: NotchDisplays::All,
            ..Default::default()
        };
        let a = assign_slots(&[external(25.0), builtin()], &settings, 3);
        let pill = a[0].expect("slot 0");
        assert_eq!(
            pill.placement.anchor,
            Anchor::Pill {
                screen_w: 1920.0,
                menu_bar: 25.0,
                alignment: NotchAlignment::Center,
            }
        );
        assert!(!pill.menu_bar_hidden);
        assert!(a[1].is_some() && a[2].is_none());
    }

    #[test]
    fn hide_mode_skips_displays_without_a_notch() {
        let settings = NotchSettings {
            displays: NotchDisplays::All,
            without_notch: NotchWithoutNotch::Hide,
            ..Default::default()
        };
        let a = assign_slots(&[external(25.0), builtin()], &settings, 3);
        assert_eq!(a.iter().flatten().count(), 1);
        assert_eq!(a[0].expect("slot").placement.display_id, 1);
    }

    #[test]
    fn lid_closed_falls_back_to_the_main_display() {
        let a = assign_slots(&[external(25.0)], &NotchSettings::default(), 3);
        assert_eq!(a[0].expect("slot").placement.display_id, 2);
    }

    #[test]
    fn hidden_menu_bar_hides_the_pill() {
        let settings = NotchSettings {
            displays: NotchDisplays::All,
            ..Default::default()
        };
        let a = assign_slots(&[external(0.0)], &settings, 1);
        assert!(a[0].expect("slot").menu_bar_hidden);
    }

    #[test]
    fn disabled_assigns_nothing() {
        let settings = NotchSettings {
            enabled: false,
            ..Default::default()
        };
        assert!(
            assign_slots(&[builtin()], &settings, 3)
                .iter()
                .all(Option::is_none)
        );
    }

    #[test]
    fn assign_slots_edge_positions_and_edge_bar() {
        let left_all = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Left,
            without_notch: NotchWithoutNotch::EdgeBar,
            ..Default::default()
        };
        let left_slots = assign_slots(&[external(25.0), builtin()], &left_all, 3);
        assert!(matches!(
            left_slots[0].expect("external").placement.anchor,
            Anchor::Edge {
                edge: NotchPosition::Left,
                ..
            }
        ));
        assert!(matches!(
            left_slots[1].expect("builtin").placement.anchor,
            Anchor::Edge {
                edge: NotchPosition::Left,
                ..
            }
        ));

        let right_hide = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Right,
            without_notch: NotchWithoutNotch::Hide,
            ..Default::default()
        };
        let right_slots = assign_slots(&[external(25.0), builtin()], &right_hide, 3);
        assert_eq!(right_slots.iter().flatten().count(), 1);
        assert_eq!(
            right_slots[0].expect("builtin only").placement.display_id,
            1
        );

        let bottom_all = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Bottom,
            ..Default::default()
        };
        let bottom_slots = assign_slots(&[external(25.0), builtin()], &bottom_all, 3);
        assert!(matches!(
            bottom_slots[0].expect("bottom external").placement.anchor,
            Anchor::Edge {
                edge: NotchPosition::Bottom,
                ..
            }
        ));

        let top_edge_bar = NotchSettings {
            displays: NotchDisplays::All,
            position: NotchPosition::Top,
            without_notch: NotchWithoutNotch::EdgeBar,
            ..Default::default()
        };
        let top_slots = assign_slots(&[external(25.0), builtin()], &top_edge_bar, 3);
        assert!(matches!(
            top_slots[0].expect("external top edge").placement.anchor,
            Anchor::Edge {
                edge: NotchPosition::Top,
                ..
            }
        ));
        assert!(matches!(
            top_slots[1].expect("builtin notch").placement.anchor,
            Anchor::Notch { .. }
        ));
    }
}
