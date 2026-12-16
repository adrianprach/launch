//! Sleep Schedule: the launcher screen that lists routines and when they run next, and the
//! runner that warns on the notch, then quits the chosen apps, pauses music and sleeps.
//!
//! The engine (when things run) is in `sleep_schedule`; this file does the work. Apps are quit
//! the same way as Kill Process (`processes`, main thread on macOS), music is paused through
//! `now_playing` (Apple Events / media keys on a background thread), and sleep goes through
//! `system_cmd`, so nothing here needs new permissions, processes or network.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use launch_core::{
    RoutineAction, SleepRoutine, SystemCommand, next_routine_id, routine_targets_app,
};
use rune::{AppHandle, Color, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el};
use rune::{row, text, text_input};

use crate::icons::{Glyph, render_tile_glyph};
use crate::notch::BedtimeSnap;
use crate::processes::{self, ProcessEntry};
use crate::routine_script;
use crate::sleep_schedule::{self, Pending, QUIT_GRACE_SECS, Scheduler, WakeTimer};
use crate::theme::Palette;
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char};

/// Tile colour slot for Sleep Schedule.
pub(crate) const SLEEP_TILE: usize = 5;

/// How often a running routine checks whether its apps have quit.
const QUIT_CHECK_SECS: i64 = 2;

/// A routine that is running its "run first" step, or whose apps are quitting.
struct ActiveRun {
    routine: SleepRoutine,
    targets: Vec<ProcessEntry>,
    /// While `script_pending`: when to stop waiting for the step. Then: when to stop waiting
    /// for the apps.
    finish_at: i64,
    /// The "run first" step hasn't finished yet; nothing has been quit.
    script_pending: bool,
}

/// Sleep Schedule state (lives in `Launcher::bedtime`).
pub(crate) struct BedtimeUi {
    pub(crate) query: TextEdit,
    pub(crate) picked: usize,
    flash: Option<String>,
    scheduler: Scheduler,
    timer: Option<WakeTimer>,
    /// For the "run first" thread to report back (real runs only).
    handle: Option<AppHandle<Launcher>>,
    run: Option<ActiveRun>,
    /// What the notch shows (so it's only told about changes).
    shown: Option<(u64, BedtimeSnap)>,
    /// Pins "now" for headless scenes and tests.
    fixed_now: Option<i64>,
}

impl Default for BedtimeUi {
    fn default() -> Self {
        Self {
            query: TextEdit::default(),
            picked: 0,
            flash: None,
            scheduler: Scheduler::new(sleep_schedule::now_unix_secs()),
            timer: None,
            handle: None,
            run: None,
            shown: None,
            fixed_now: None,
        }
    }
}

fn now(s: &Launcher) -> i64 {
    s.bedtime
        .fixed_now
        .unwrap_or_else(sleep_schedule::now_unix_secs)
}

fn targets(routine: &SleepRoutine, entry: &ProcessEntry) -> bool {
    let exe = entry
        .bundle_path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str());
    routine_targets_app(routine, &entry.name, entry.bundle_id.as_deref(), exe)
}

/// Pauses whatever is playing (never starts anything that's paused).
fn pause_music() {
    if cfg!(test) || rune::is_headless() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("launch-sleep-pause".to_owned())
        .spawn(|| {
            if let crate::now_playing::Lookup::Track(t) = crate::now_playing::lookup(None)
                && t.playing
            {
                crate::now_playing::control(t.player, crate::now_playing::Control::PlayPause);
            }
        });
}

fn clock(unix: i64, fmt: launch_core::TimeFormat) -> String {
    let Ok(ts) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let z = ts.to_zoned_datetime(TimeZone::system());
    match fmt {
        launch_core::TimeFormat::H24 => z.strftime("%H:%M").to_string(),
        launch_core::TimeFormat::H12 => z.strftime("%-I:%M %p").to_string(),
    }
}

/// "Tonight 23:30", "Tomorrow 23:30", "Thu 23:30", or "in 4 min" while counting down.
fn when_label(run_at: i64, now: i64, fmt: launch_core::TimeFormat) -> String {
    let left = run_at - now;
    if (0..3600).contains(&left) {
        return format!("in {} min", (left + 59) / 60);
    }
    let tz = TimeZone::system();
    let (Ok(a), Ok(b)) = (Timestamp::from_second(run_at), Timestamp::from_second(now)) else {
        return String::new();
    };
    let (run_z, now_z) = (a.to_zoned_datetime(tz.clone()), b.to_zoned_datetime(tz));
    let days = (run_z.date() - now_z.date()).get_days();
    let day = match days {
        0 if run_z.hour() >= 17 => "Tonight".to_owned(),
        0 => "Today".to_owned(),
        1 => "Tomorrow".to_owned(),
        _ => run_z.strftime("%a").to_string(),
    };
    format!("{day} {}", clock(run_at, fmt))
}

impl Launcher {
    /// Starts the wake timer (real runs only) and does the first tick.
    pub(crate) fn install_bedtime_timer(&mut self, handle: AppHandle<Launcher>) {
        self.bedtime.handle = Some(handle.clone());
        self.bedtime.timer = Some(WakeTimer::new(move || {
            handle.update(|s, _| s.bedtime_tick());
        }));
        self.bedtime_tick();
    }

    /// Runs, warns and reschedules. Called by the timer, after prefs change, and after the
    /// user skips or snoozes.
    pub(crate) fn bedtime_tick(&mut self) {
        let now = now(self);
        let tz = TimeZone::system();
        let routines = self.prefs.sleep_routines.clone();
        let out = self.bedtime.scheduler.tick(&routines, now, &tz);
        let mut next_wake = out.next_wake;

        for p in &out.run {
            if let Some(r) = routines.iter().find(|r| r.id == p.routine_id) {
                self.start_routine(r.clone());
            }
        }
        if let Some(run) = self.bedtime.run.as_ref().filter(|r| r.script_pending) {
            if now >= run.finish_at {
                if let Some(run) = self.bedtime.run.take() {
                    self.quit_routine_apps(run.routine);
                }
            } else {
                next_wake = Some(next_wake.map_or(run.finish_at, |w| w.min(run.finish_at)));
            }
        }
        if let Some(run) = self.bedtime.run.as_ref().filter(|r| !r.script_pending) {
            let all_gone = {
                let running = processes::list();
                !run.targets
                    .iter()
                    .any(|t| running.iter().any(|e| e.pid == t.pid && e.name == t.name))
            };
            if all_gone || now >= run.finish_at {
                if let Some(run) = self.bedtime.run.take() {
                    self.finish_routine(run);
                }
            } else {
                let check = (now + QUIT_CHECK_SECS).min(run.finish_at);
                next_wake = Some(next_wake.map_or(check, |w| w.min(check)));
            }
        }

        let snap = out.warning.and_then(|w| {
            let r = routines.iter().find(|r| r.id == w.routine_id)?;
            Some((
                r.id,
                BedtimeSnap {
                    name: r.display_name().to_owned(),
                    summary: r.summary(),
                    run_at: w.run_at,
                    warn_from: w.warn_from,
                },
            ))
        });
        if self.bedtime.shown != snap {
            self.notch
                .set_bedtime(snap.as_ref().map(|(_, b)| b.clone()));
            self.bedtime.shown = snap;
        }
        if let Some(timer) = &self.bedtime.timer {
            timer.set(next_wake);
        }
    }

    /// Prefs changed (Settings or this screen): nothing already past runs, and the timer
    /// follows the new times.
    pub(crate) fn on_sleep_routines_changed(&mut self) {
        let now = now(self);
        let routines = self.prefs.sleep_routines.clone();
        self.bedtime.scheduler.routines_changed(now, &routines);
        self.bedtime_tick();
    }

    pub(crate) fn start_routine(&mut self, routine: SleepRoutine) {
        if let Some(prev) = self.bedtime.run.take() {
            if prev.script_pending {
                self.quit_routine_apps(prev.routine);
                if let Some(prev) = self.bedtime.run.take() {
                    self.finish_routine(prev);
                }
            } else {
                self.finish_routine(prev);
            }
        }
        if routine.has_run_first() {
            let Some(handle) = self.bedtime.handle.clone() else {
                // Tests and headless runs: recorded, then straight on.
                if let Err(err) = routine_script::run(&routine.run_first) {
                    self.run_first_failed(&routine, err);
                }
                self.quit_routine_apps(routine);
                return;
            };
            let (id, spec) = (routine.id, routine.run_first.clone());
            let wait = if routine_script::waits_for_finish() {
                routine_script::RUN_FIRST_TIMEOUT_SECS
            } else {
                routine_script::RUN_FIRST_HEAD_START_SECS
            };
            self.bedtime.run = Some(ActiveRun {
                routine,
                targets: Vec::new(),
                // The thread reports back first; this is only a backstop.
                finish_at: now(self) + wait + 10,
                script_pending: true,
            });
            let spawned = std::thread::Builder::new()
                .name("launch-sleep-run-first".to_owned())
                .spawn(move || {
                    let result = routine_script::run(&spec);
                    if result.is_ok() && !routine_script::waits_for_finish() {
                        std::thread::sleep(std::time::Duration::from_secs(
                            routine_script::RUN_FIRST_HEAD_START_SECS as u64,
                        ));
                    }
                    handle.update(move |s, _| s.run_first_done(id, result));
                });
            if spawned.is_err()
                && let Some(run) = self.bedtime.run.take()
            {
                self.quit_routine_apps(run.routine);
            }
            return;
        }
        self.quit_routine_apps(routine);
    }

    /// The "run first" step of routine `id` finished (or failed): on to quitting apps.
    fn run_first_done(&mut self, id: u64, result: Result<(), String>) {
        let pending = self
            .bedtime
            .run
            .as_ref()
            .is_some_and(|r| r.script_pending && r.routine.id == id);
        if !pending {
            return;
        }
        let Some(run) = self.bedtime.run.take() else {
            return;
        };
        if let Err(err) = result {
            self.run_first_failed(&run.routine, err);
        }
        self.quit_routine_apps(run.routine);
        self.bedtime_tick();
    }

    fn run_first_failed(&mut self, routine: &SleepRoutine, err: String) {
        eprintln!("launch: sleep schedule: {err}");
        self.notch.push_toast(
            crate::notch::ToastKind::Routine,
            format!("“{}” didn't run", routine.run_first_label()),
        );
        self.bedtime.flash = Some(err);
    }

    /// Pauses music and asks the routine's apps to quit; [`Self::finish_routine`] follows.
    fn quit_routine_apps(&mut self, routine: SleepRoutine) {
        if routine.pause_music {
            pause_music();
        }
        let targets: Vec<ProcessEntry> = processes::list()
            .into_iter()
            .filter(|e| targets(&routine, e))
            .collect();
        for entry in &targets {
            if let Err(err) = processes::terminate_entry(entry, false) {
                eprintln!("launch: sleep schedule: {err}");
            }
        }
        let run = ActiveRun {
            routine,
            finish_at: now(self) + QUIT_GRACE_SECS,
            targets,
            script_pending: false,
        };
        if run.targets.is_empty() {
            self.finish_routine(run);
        } else {
            self.bedtime.run = Some(run);
        }
    }

    fn finish_routine(&mut self, run: ActiveRun) {
        if run.routine.force_quit && !run.targets.is_empty() {
            for entry in processes::list() {
                if run
                    .targets
                    .iter()
                    .any(|t| t.pid == entry.pid && t.name == entry.name)
                    && let Err(err) = processes::terminate_entry(&entry, true)
                {
                    eprintln!("launch: sleep schedule: {err}");
                }
            }
        }
        let command = match run.routine.action {
            RoutineAction::Sleep => Some(SystemCommand::Sleep),
            RoutineAction::Lock if crate::system_cmd::supported(SystemCommand::LockScreen) => {
                Some(SystemCommand::LockScreen)
            }
            RoutineAction::Lock => Some(SystemCommand::ScreenSaver),
            RoutineAction::Nothing => None,
        };
        if let Some(command) = command
            && let Err(err) = crate::system_cmd::run(command, false)
        {
            eprintln!("launch: sleep schedule: {err}");
            self.bedtime.flash = Some(err);
        }
    }

    fn routine_at(&self, idx: usize) -> Option<&SleepRoutine> {
        visible(self)
            .get(idx)
            .and_then(|&i| self.prefs.sleep_routines.get(i))
    }

    fn picked_routine(&self) -> Option<&SleepRoutine> {
        let n = visible(self).len();
        if n == 0 {
            return None;
        }
        self.routine_at(self.bedtime.picked.min(n - 1))
    }

    /// Saves routines changed from the launcher and tells Settings.
    fn save_sleep_routines(&mut self, routines: Vec<SleepRoutine>) {
        self.prefs.sleep_routines = launch_core::sanitized_sleep_routines(routines);
        if self.persist_prefs {
            let _ = launch_core::save_prefs(&self.data_dir, &self.prefs);
        }
        let list = self.prefs.sleep_routines.clone();
        self.settings.update(move |st, _| {
            st.prefs.sleep_routines = list;
            st.ui.sleep_edits = None;
        });
        self.on_sleep_routines_changed();
    }

    // ----- user actions ----------------------------------------------------------------------

    /// Skips the routine counting down on the notch.
    pub(crate) fn skip_counting_down_routine(&mut self) {
        if let Some((id, _)) = self.bedtime.shown.clone() {
            self.skip_routine(id);
        }
    }

    /// Snoozes the routine counting down on the notch.
    pub(crate) fn snooze_counting_down_routine(&mut self) {
        if let Some((id, _)) = self.bedtime.shown.clone() {
            self.snooze_routine(id);
        }
    }

    fn skip_routine(&mut self, id: u64) {
        let now = now(self);
        let tz = TimeZone::system();
        let Some(r) = self
            .prefs
            .sleep_routines
            .iter()
            .find(|r| r.id == id)
            .cloned()
        else {
            return;
        };
        if let Some(p) = self.bedtime.scheduler.skip(&r, now, &tz) {
            self.bedtime.flash = Some(format!(
                "Skipped {} ({})",
                r.display_name(),
                when_label(p.run_at, now, self.prefs.time_format)
            ));
        }
        self.bedtime_tick();
    }

    fn snooze_routine(&mut self, id: u64) {
        let now = now(self);
        let tz = TimeZone::system();
        let Some(r) = self
            .prefs
            .sleep_routines
            .iter()
            .find(|r| r.id == id)
            .cloned()
        else {
            return;
        };
        if let Some(p) = self.bedtime.scheduler.snooze(&r, now, &tz) {
            self.bedtime.flash = Some(format!(
                "{} snoozed to {}",
                r.display_name(),
                clock(p.run_at, self.prefs.time_format)
            ));
        }
        self.bedtime_tick();
    }

    fn toggle_picked_routine(&mut self) {
        let Some(id) = self.picked_routine().map(|r| r.id) else {
            return self.add_default_routine();
        };
        let mut list = self.prefs.sleep_routines.clone();
        if let Some(r) = list.iter_mut().find(|r| r.id == id) {
            r.enabled = !r.enabled;
            self.bedtime.flash = Some(format!(
                "{} turned {}",
                r.display_name(),
                if r.enabled { "on" } else { "off" }
            ));
        }
        self.save_sleep_routines(list);
    }

    fn add_default_routine(&mut self) {
        let mut list = self.prefs.sleep_routines.clone();
        if list.len() >= launch_core::MAX_SLEEP_ROUTINES {
            return;
        }
        let routine = SleepRoutine {
            id: next_routine_id(&list),
            name: if list.is_empty() {
                "Bedtime".to_owned()
            } else {
                format!("Routine {}", list.len() + 1)
            },
            ..SleepRoutine::default()
        };
        self.bedtime.flash = Some(format!(
            "Added {} · {} at {}",
            routine.display_name(),
            routine.days_label(),
            clock_hm(routine.hour, routine.minute, self.prefs.time_format)
        ));
        list.push(routine);
        self.save_sleep_routines(list);
        self.bedtime.picked = self.prefs.sleep_routines.len().saturating_sub(1);
    }

    fn run_picked_routine_now(&mut self, tx: &mut Tx) {
        let Some(r) = self.picked_routine().cloned() else {
            return;
        };
        crate::reset_and_close(self, tx);
        self.start_routine(r);
        self.bedtime_tick();
    }

    fn edit_sleep_routines_in_settings(&mut self, tx: &mut Tx) {
        self.open_settings_at(crate::settings::SettingsSection::SleepSchedule);
        crate::reset_and_close(self, tx);
    }

    pub(crate) fn enter_sleep_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Sleep;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.bedtime.query.clear();
        self.bedtime.picked = 0;
        self.bedtime.flash = None;
        self.bedtime.query.focused = true;
        self.bedtime_tick();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("sleep-query", false);
        }
    }

    pub(crate) fn exit_sleep_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.bedtime.query.clear();
        self.bedtime.flash = None;
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    pub(crate) fn primary_sleep_action(&mut self, _tx: &mut Tx) {
        self.toggle_picked_routine();
    }
}

fn clock_hm(hour: u8, minute: u8, fmt: launch_core::TimeFormat) -> String {
    match fmt {
        launch_core::TimeFormat::H24 => format!("{hour:02}:{minute:02}"),
        launch_core::TimeFormat::H12 => {
            let h = match hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{h}:{minute:02} {}", if hour < 12 { "AM" } else { "PM" })
        }
    }
}

fn visible(s: &Launcher) -> Vec<usize> {
    let q = s.bedtime.query.text.trim().to_lowercase();
    s.prefs
        .sleep_routines
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            q.is_empty()
                || r.display_name().to_lowercase().contains(&q)
                || r.summary().to_lowercase().contains(&q)
                || r.days_label().to_lowercase().contains(&q)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The right-hand status of a routine row.
fn status(s: &Launcher, r: &SleepRoutine) -> (String, bool) {
    if !r.enabled {
        return ("Off".to_owned(), false);
    }
    if r.days == 0 {
        return ("No days picked".to_owned(), false);
    }
    let now = now(s);
    let tz = TimeZone::system();
    let Some(p): Option<Pending> = s.bedtime.scheduler.pending(r, now, &tz) else {
        return ("—".to_owned(), false);
    };
    let label = when_label(p.run_at, now, s.prefs.time_format);
    if p.run_at != p.scheduled {
        (format!("Snoozed · {label}"), true)
    } else {
        (label, true)
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

pub(crate) fn sleep_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let picked = s.picked_routine();
    if let Some(r) = picked {
        actions.push(PanelActionItem {
            id: PanelActionId::SleepToggle,
            group: 0,
            label: if r.enabled { "Turn Off" } else { "Turn On" }.to_owned(),
            keycaps: &["↵"],
            destructive: false,
        });
        if r.enabled && r.days != 0 {
            actions.push(PanelActionItem {
                id: PanelActionId::SleepSkip,
                group: 0,
                label: "Skip Next Run".to_owned(),
                keycaps: &["⌘", "S"],
                destructive: false,
            });
            actions.push(PanelActionItem {
                id: PanelActionId::SleepSnooze,
                group: 0,
                label: "Snooze 15 Minutes".to_owned(),
                keycaps: &["⌘", "Z"],
                destructive: false,
            });
        }
        actions.push(PanelActionItem {
            id: PanelActionId::SleepRunNow,
            group: 1,
            label: "Run Now".to_owned(),
            keycaps: &[],
            destructive: true,
        });
    }
    actions.push(PanelActionItem {
        id: PanelActionId::SleepNew,
        group: 2,
        label: "New Routine".to_owned(),
        keycaps: &["⌘", "N"],
        destructive: false,
    });
    actions.push(PanelActionItem {
        id: PanelActionId::SleepEdit,
        group: 2,
        label: "Edit in Settings".to_owned(),
        keycaps: &["⌘", "E"],
        destructive: false,
    });
    let title = picked
        .map(|r| r.display_name().to_owned())
        .unwrap_or_else(|| "Sleep Schedule".to_owned());
    (title, actions)
}

pub(crate) fn execute_sleep_action(s: &mut Launcher, action: PanelActionId, tx: &mut Tx) {
    let picked = s.picked_routine().map(|r| r.id);
    match action {
        PanelActionId::SleepToggle => s.toggle_picked_routine(),
        PanelActionId::SleepSkip => {
            if let Some(id) = picked {
                s.skip_routine(id);
            }
        }
        PanelActionId::SleepSnooze => {
            if let Some(id) = picked {
                s.snooze_routine(id);
            }
        }
        PanelActionId::SleepRunNow => return s.run_picked_routine_now(tx),
        PanelActionId::SleepNew => s.add_default_routine(),
        PanelActionId::SleepEdit => return s.edit_sleep_routines_in_settings(tx),
        _ => return,
    }
    s.refocus_active_input(Some(tx));
}

// ----- keyboard ------------------------------------------------------------------------------

pub(crate) fn handle_sleep_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    let picked = s.picked_routine().map(|r| r.id);
    if is_cmd_char(ev, 's') {
        if let Some(id) = picked {
            s.skip_routine(id);
        }
        return true;
    }
    if is_cmd_char(ev, 'z') && s.bedtime.query.anchor == s.bedtime.query.focus {
        if let Some(id) = picked {
            s.snooze_routine(id);
        }
        return true;
    }
    if is_cmd_char(ev, 'n') {
        s.add_default_routine();
        return true;
    }
    if is_cmd_char(ev, 'e') {
        s.edit_sleep_routines_in_settings(tx);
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
            s.bedtime.picked = (s.bedtime.picked as isize + step).rem_euclid(n as isize) as usize;
            tx.scroll_into_view(format!("sleep-row-{}", s.bedtime.picked));
        }
        return true;
    }
    if ev.key == Key::Escape {
        if s.bedtime.query.text.is_empty() {
            s.exit_sleep_mode(Some(tx));
        } else {
            s.bedtime.query.clear();
            s.bedtime.picked = 0;
            s.refocus_active_input(Some(tx));
        }
        return true;
    }
    false
}

// ----- rendering -----------------------------------------------------------------------------

/// Renders the `LauncherMode::Sleep` screen.
pub(crate) fn render_sleep_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();
    let row_h = (crate::ROW_HEIGHT * scale).round();
    let tile_size = (22.0 * scale).round();

    let query = text_input(
        &s.bedtime.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("sleep-query")
    .label("Filter sleep routines")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Sleep Schedule", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.bedtime.query)
    .on_input_change(|s: &mut Launcher, _| {
        s.bedtime.picked = 0;
    })
    .on_input_key(handle_sleep_key)
    .on_submit(|s: &mut Launcher, tx| s.primary_sleep_action(tx));

    let header = row()
        .key("sleep-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "sleep-back",
            "Back to launcher",
            scale,
            p,
            |s: &mut Launcher, tx| s.exit_sleep_mode(Some(tx)),
        ))
        .child(query);

    let rows = visible(s);
    let body = if s.prefs.sleep_routines.is_empty() {
        empty_state(
            "No sleep routines yet.\nPress ↵ to add “Bedtime”: every day at 23:30, quit your \
             browsers, pause music and sleep. Change it in Settings (⌘E).",
            scale,
            p,
        )
    } else if rows.is_empty() {
        empty_state("No matching routines", scale, p)
    } else {
        render_routine_list(s, &rows, scale, row_h, tile_size, p)
    };

    let footer_left = s.bedtime.flash.clone().unwrap_or_else(|| {
        let next = s
            .prefs
            .sleep_routines
            .iter()
            .filter_map(|r| {
                s.bedtime
                    .scheduler
                    .pending(r, now(s), &TimeZone::system())
                    .map(|p| (p.run_at, r))
            })
            .min_by_key(|(t, _)| *t);
        match next {
            Some((at, r)) => format!(
                "Next: {} {}",
                r.display_name(),
                when_label(at, now(s), s.prefs.time_format)
            ),
            None => "Runs only while Launch is open and the computer is awake".to_owned(),
        }
    });
    let primary = match s.picked_routine() {
        None => "Add Bedtime",
        Some(r) if r.enabled => "Turn Off",
        Some(_) => "Turn On",
    };
    let footer = crate::render_action_bar(
        footer_left,
        primary,
        |s, tx| s.primary_sleep_action(tx),
        scale,
        p,
    );

    col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.bg)
        .border(1.0, p.border)
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer)
}

fn empty_state(message: &str, scale: f32, p: &Palette) -> El {
    el().key("sleep-empty")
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

fn render_routine_list(
    s: &Launcher,
    rows: &[usize],
    scale: f32,
    row_h: f32,
    tile_size: f32,
    p: &Palette,
) -> El {
    let picked_idx = s.bedtime.picked.min(rows.len().saturating_sub(1));
    let (tile_bg, tile_fg) = p.tile_pair(SLEEP_TILE);
    let mut list = col()
        .key("sleep-results")
        .role("listbox")
        .label("Sleep routines")
        .w_full()
        .px(8.0)
        .child(crate::render_section_header("Routines", scale, p));

    for (i, &idx) in rows.iter().enumerate() {
        let r = &s.prefs.sleep_routines[idx];
        let selected = i == picked_idx;
        let (status_text, on) = status(s, r);
        let secondary = format!(
            "{} at {}  ·  {}",
            r.days_label(),
            clock_hm(r.hour, r.minute, s.prefs.time_format),
            r.summary()
        );
        let (bg, fg) = if r.enabled {
            (tile_bg, tile_fg)
        } else {
            (p.hover, p.text_faint)
        };
        list = list.child(
            row()
                .key(format!("sleep-row-{i}"))
                .role("option")
                .label(r.display_name().to_owned())
                .w_full()
                .h(row_h)
                .px(10.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(if selected {
                    p.hover
                } else {
                    Color::TRANSPARENT
                })
                .hover(p.row_hover(selected))
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, _| {
                    s.bedtime.picked = i;
                })
                .on_double_press_tx(move |s: &mut Launcher, _| {
                    s.bedtime.picked = i;
                    s.toggle_picked_routine();
                })
                .child(render_tile_glyph(Glyph::Moon, tile_size, 6.0, bg, fg))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(r.display_name().to_owned())
                                .font(TextStyle::new(14.0 * scale, 500.0))
                                .color(if r.enabled { p.text } else { p.text_muted })
                                .truncate(),
                        )
                        .child(
                            text(secondary)
                                .font(TextStyle::new(12.0 * scale, 400.0))
                                .color(p.text_muted)
                                .truncate(),
                        ),
                )
                .child(
                    text(status_text)
                        .font(TextStyle::new(12.0 * scale, 500.0).features("'tnum' 1"))
                        .color(if on { p.text_muted } else { p.text_faint })
                        .single_line(),
                ),
        );
    }

    col()
        .key("sleep-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .py(6.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

// ----- headless scenes -----------------------------------------------------------------------

/// Headless scene: two routines, one counting down.
pub(crate) fn load_sleep_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    let now = jiff::civil::date(2026, 12, 14)
        .at(23, 26, 0, 0)
        .to_zoned_datetime(TimeZone::system())
        .map(|z| z.timestamp().as_second())
        .unwrap_or(0);
    s.bedtime.fixed_now = Some(now);
    s.bedtime.scheduler = Scheduler::new(now - 3600);
    s.prefs.sleep_routines = vec![
        SleepRoutine {
            id: 1,
            name: "Bedtime".to_owned(),
            quit_apps: vec!["Slack".to_owned()],
            ..SleepRoutine::default()
        },
        SleepRoutine {
            id: 2,
            name: "Weekend wind-down".to_owned(),
            enabled: false,
            days: launch_core::sleep_schedule::WEEKENDS,
            hour: 1,
            minute: 0,
            pause_music: false,
            action: RoutineAction::Lock,
            ..SleepRoutine::default()
        },
    ];
    s.enter_sleep_mode(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats() {
        assert_eq!(clock_hm(23, 5, launch_core::TimeFormat::H24), "23:05");
        assert_eq!(clock_hm(0, 30, launch_core::TimeFormat::H12), "12:30 AM");
        assert_eq!(clock_hm(13, 0, launch_core::TimeFormat::H12), "1:00 PM");
    }

    #[test]
    fn counting_down_reads_in_minutes() {
        assert_eq!(
            when_label(1_000 + 4 * 60 + 10, 1_000, launch_core::TimeFormat::H24),
            "in 5 min"
        );
    }
}
