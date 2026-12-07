//! Hosts the virtual notch: one Rune overlay per display slot, fed through a cloneable
//! [`NotchLink`]. AppKit hover and screen/Space changes arrive through `launch-macos-ffi`
//! (the only crate allowed `unsafe`); everything here is safe.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use launch_core::{NotchDisplays, NotchPosition, NotchSettings, NotchWithoutNotch};
use launch_macos_ffi::ScreenInfo;
use rune::{
    App, KeyPolicy, OverlayHandle, OverlayInput, OverlayLevel, OverlayOptions, OverlaySpec, Tx,
};

use crate::notch::{
    Anchor, CafSnapshot, CommandSink, NotchCommand, NotchState, SlotPlacement, Toast, ToastKind,
    notch_view,
};

/// Overlays made at startup. Rune can't add overlays later, so displays plugged in afterwards
/// reuse spare slots.
pub const SLOTS: usize = 3;
/// Menu-bar height assumed for a pill when AppKit reports none but the bar is up.
const FALLBACK_MENU_BAR: f32 = 24.0;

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
        let menu_bar = if screen.menu_bar_height > 0.0 {
            screen.menu_bar_height
        } else {
            FALLBACK_MENU_BAR
        };
        let assignment = if settings.position != NotchPosition::Top {
            if screen.notch.is_none() && settings.without_notch == NotchWithoutNotch::Hide {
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
                menu_bar_hidden: screen.notch.is_none() && screen.menu_bar_height <= 0.0,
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
                NotchWithoutNotch::FloatingPill => SlotAssignment {
                    placement: SlotPlacement {
                        display_id: screen.display_id,
                        anchor: Anchor::Pill {
                            screen_w: screen.width,
                            menu_bar,
                        },
                    },
                    menu_bar_hidden: screen.menu_bar_height <= 0.0,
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
                    menu_bar_hidden: screen.menu_bar_height <= 0.0,
                },
                NotchWithoutNotch::Hide => continue,
            }
        };
        out[i] = Some(assignment);
        i += 1;
    }
    out
}

struct Inner {
    slots: Mutex<Vec<OverlayHandle<NotchState>>>,
    settings: Mutex<NotchSettings>,
    shortcut: Mutex<Option<rune::ShortcutId>>,
    player: PlayerLink,
}

/// Longer side of the artwork handed to the notch, in pixels (48 pt at 2×, with headroom).
const ARTWORK_PX: u32 = 160;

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
    fn apply_brightness_reply(&self, object: &str) {
        if let Some((display_id, level)) = crate::betterdisplay::parse_get_reply(object) {
            self.broadcast(move |s, _| s.set_brightness_reply(display_id, level));
        }
    }

    /// Sound and brightness commands are handled here (they need neither the launcher nor its
    /// state); everything else goes to `rest`.
    fn media_sink(&self, rest: CommandSink) -> CommandSink {
        let link = self.clone();
        let seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
        Arc::new(move |cmd| match cmd {
            NotchCommand::RefreshMedia { display_id } => {
                link.refresh_volume();
                let n = seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                launch_macos_ffi::post_distributed_notification(
                    crate::betterdisplay::REQUEST,
                    &crate::betterdisplay::get_request(display_id, n),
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
                    crate::betterdisplay::REQUEST,
                    &crate::betterdisplay::set_request(display_id, level),
                );
            }
            NotchCommand::RefreshNowPlaying => link.refresh_now_playing(),
            NotchCommand::Player(player, control) => {
                // Apple Events wait for the player (and the first time for the Automation
                // prompt), so they never run on the UI thread.
                let _ = std::thread::Builder::new()
                    .name("launch-now-playing".to_owned())
                    .spawn(move || crate::now_playing::control(player, control));
            }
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

    /// Shows a toast if the user enabled that kind (Settings → Notch → What it shows).
    pub fn push_toast(&self, kind: ToastKind, text: impl Into<String>) {
        let settings = self.settings();
        let wanted = settings.enabled
            && match kind {
                ToastKind::Copied => settings.show_copies,
                ToastKind::Snippet => settings.show_snippets,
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

    /// Applies new Settings → Notch values and re-places every slot.
    pub fn set_settings(&self, settings: NotchSettings) {
        *self
            .inner
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = settings;
        self.refresh_displays();
    }

    /// The panel hotkey: closes an open panel, else opens (taking the keys) the first slot
    /// that shows something.
    pub fn toggle_panel(&self) {
        toggle_chain(Arc::new(self.handles()), 0, false);
    }

    /// Registers `next` as the global panel hotkey on the launcher's event loop, replacing the
    /// previous binding (`None` unbinds).
    pub fn rebind_shortcut(
        &self,
        launcher: &rune::AppHandle<crate::Launcher>,
        next: Option<&rune::Shortcut>,
    ) -> Result<(), String> {
        let tolerate = |err: &rune::ShortcutError| {
            matches!(err, rune::ShortcutError::NotRunning) && (cfg!(test) || rune::is_headless())
        };
        let new_id = match next {
            Some(sc) => match launcher.register_shortcut(sc.clone(), toggle_from_launcher) {
                Ok(id) => Some(id),
                Err(err) if tolerate(&err) => None,
                Err(err) => return Err(format!("Could not register {sc}: {err}")),
            },
            None => None,
        };
        let mut guard = self
            .inner
            .shortcut
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(old) = guard.take()
            && let Err(err) = launcher.unregister_shortcut(old)
            && !tolerate(&err)
        {
            if let Some(id) = new_id {
                let _ = launcher.unregister_shortcut(id);
            }
            *guard = Some(old);
            return Err("Could not release the previous notch shortcut.".to_owned());
        }
        *guard = new_id;
        Ok(())
    }

    /// Re-reads the screens (main thread only; off it, nothing changes) and re-places slots.
    pub fn refresh_displays(&self) {
        let screens = launch_macos_ffi::screens();
        if screens.is_empty() {
            return;
        }
        let settings = self.settings();
        let handles = self.handles();
        let assignments = assign_slots(&screens, &settings, handles.len());
        for (handle, assignment) in handles.iter().zip(assignments) {
            let settings = settings.clone();
            handle.update(move |s, tx| {
                s.settings = settings;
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
pub fn install<S: 'static>(
    app: &mut App<S>,
    link: &NotchLink,
    prefs: &launch_core::UserPrefs,
    data_dir: &std::path::Path,
    commands: CommandSink,
) {
    let palette = crate::theme::bundled_palette(prefs.theme.as_str(), prefs.accent_slot);
    let commands = link.media_sink(commands);
    let mut handles = Vec::with_capacity(SLOTS);
    for slot in 0..SLOTS {
        let cell: Rc<RefCell<Option<OverlayHandle<NotchState>>>> = Rc::new(RefCell::new(None));
        let hover_cell = Rc::clone(&cell);
        let spec = OverlaySpec::new("Launch Notch", (200.0, 32.0), notch_view)
            .options(OverlayOptions {
                level: OverlayLevel::AboveStatus,
                keys: KeyPolicy::OnDemand,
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
        let on_reply = link.clone();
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
                menu_bar: 25.0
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
