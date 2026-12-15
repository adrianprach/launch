//! Sleep Schedule engine: works out when each routine runs next, when to warn, and what was
//! missed, plus the one timer thread that wakes the launcher for it.
//!
//! No `rune` here. The launcher owns a [`Scheduler`] and calls [`Scheduler::tick`] whenever
//! [`WakeTimer`] fires (or prefs change); the tick says which routine to warn about, which to
//! run now and when to wake next.
//!
//! Launch can't wake the computer, so a routine only runs while Launch is running and the
//! computer is awake. A run that comes due while asleep is missed, not run late: opening the
//! lid at 23:31 must never put the computer straight back to sleep. A routine with a warning
//! runs only if its warning was shown; one without runs if Launch notices within
//! [`MISSED_GRACE_SECS`].

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use launch_core::SleepRoutine;

/// How late a routine without a warning may still run.
pub const MISSED_GRACE_SECS: i64 = 90;
/// How long quitting apps get before the routine moves on (and force quits, when asked).
pub const QUIT_GRACE_SECS: i64 = 20;
/// What Snooze adds.
pub const SNOOZE_SECS: i64 = 15 * 60;
/// The timer thread re-reads the wall clock at least this often, so system sleep or a clock
/// change never leaves it waiting on a stale deadline.
const MAX_WAIT: Duration = Duration::from_secs(30);

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// The routine's first run time strictly after `after` (unix seconds), in `tz`. `None` when it
/// has no days.
pub fn next_occurrence(r: &SleepRoutine, after: i64, tz: &TimeZone) -> Option<i64> {
    if r.days & launch_core::sleep_schedule::EVERY_DAY == 0 {
        return None;
    }
    let start = Timestamp::from_second(after)
        .ok()?
        .to_zoned_datetime(tz.clone());
    let mut date = start.date();
    // A week and a day covers every day of the week, plus DST gaps that skip a time.
    for _ in 0..9 {
        let weekday = date.weekday().to_monday_zero_offset() as u8;
        if r.runs_on(weekday)
            && let Ok(at) = date
                .at(r.hour as i8, r.minute as i8, 0, 0)
                .to_zoned_datetime(tz.clone())
        {
            let secs = at.timestamp().as_second();
            if secs > after {
                return Some(secs);
            }
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// One routine's next run as the scheduler sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub routine_id: u64,
    /// Its scheduled time (unix seconds): the key for skips and snoozes.
    pub scheduled: i64,
    /// When it actually runs: `scheduled`, or later when snoozed.
    pub run_at: i64,
    /// When its warning starts (`run_at` when it has none).
    pub warn_from: i64,
}

/// What a tick decided.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TickOutcome {
    /// The routine counting down now (the soonest), for the notch.
    pub warning: Option<Pending>,
    /// Routines to run now.
    pub run: Vec<Pending>,
    /// When to tick again (unix seconds).
    pub next_wake: Option<i64>,
}

/// Skips, snoozes and which warnings were shown. Kept in memory only: a restart forgets a
/// skip, but also never runs anything already past.
#[derive(Debug, Default)]
pub struct Scheduler {
    /// Occurrences at or before this time never run: Launch's start, or the last prefs change
    /// (editing a routine to 23:30 at 23:31 mustn't run it at once).
    floor: i64,
    /// The last occurrence of each routine that ran or was skipped.
    handled: HashMap<u64, i64>,
    /// Snoozed occurrences: routine id → (scheduled, new run time).
    snoozed: HashMap<u64, (i64, i64)>,
    /// The last occurrence of each routine whose warning was shown.
    warned: HashMap<u64, i64>,
}

impl Scheduler {
    pub fn new(now: i64) -> Self {
        Self {
            floor: now,
            ..Self::default()
        }
    }

    /// Routines changed: nothing at or before `now` runs.
    pub fn routines_changed(&mut self, now: i64, routines: &[SleepRoutine]) {
        self.floor = self.floor.max(now);
        self.handled
            .retain(|id, _| routines.iter().any(|r| r.id == *id));
        self.snoozed
            .retain(|id, _| routines.iter().any(|r| r.id == *id));
        self.warned
            .retain(|id, _| routines.iter().any(|r| r.id == *id));
    }

    /// The routine's next run that hasn't been handled, counting late ones still in grace.
    pub fn pending(&self, r: &SleepRoutine, now: i64, tz: &TimeZone) -> Option<Pending> {
        if !r.enabled {
            return None;
        }
        let warn = i64::from(r.warn_minutes) * 60;
        let mut after = self
            .handled
            .get(&r.id)
            .copied()
            .unwrap_or(i64::MIN)
            .max(self.floor);
        if let Some(&(scheduled, run_at)) = self.snoozed.get(&r.id)
            && scheduled > after
        {
            return Some(Pending {
                routine_id: r.id,
                scheduled,
                run_at,
                warn_from: run_at - warn,
            });
        }
        // Long past ones are gone (a snooze above may still be pending).
        after = after.max(now - MISSED_GRACE_SECS - 1);
        if warn > 0 {
            // A warned routine whose warning was never shown is missed; still-upcoming ones
            // (the warning may be showing) stay.
            let shown = self.warned.get(&r.id).copied();
            let mut s = next_occurrence(r, after, tz)?;
            while s <= now && shown != Some(s) {
                s = next_occurrence(r, s, tz)?;
            }
            return Some(Pending {
                routine_id: r.id,
                scheduled: s,
                run_at: s,
                warn_from: s - warn,
            });
        }
        let s = next_occurrence(r, after, tz)?;
        Some(Pending {
            routine_id: r.id,
            scheduled: s,
            run_at: s,
            warn_from: s,
        })
    }

    /// Decides what happens at `now`, marking runs as handled and warnings as shown.
    pub fn tick(&mut self, routines: &[SleepRoutine], now: i64, tz: &TimeZone) -> TickOutcome {
        let mut out = TickOutcome::default();
        let wake = |t: i64, out: &mut TickOutcome| {
            out.next_wake = Some(out.next_wake.map_or(t, |w: i64| w.min(t)));
        };
        for r in routines {
            let Some(p) = self.pending(r, now, tz) else {
                continue;
            };
            if now >= p.run_at {
                if now > p.run_at + MISSED_GRACE_SECS {
                    // A snooze that came due while asleep: missed.
                    self.mark_handled(p);
                    if let Some(next) = self.pending(r, now, tz) {
                        wake(next.warn_from.max(now + 1), &mut out);
                    }
                    continue;
                }
                self.mark_handled(p);
                out.run.push(p);
                if let Some(next) = self.pending(r, now, tz) {
                    wake(next.warn_from.max(now + 1), &mut out);
                }
            } else if now >= p.warn_from {
                self.warned.insert(r.id, p.scheduled);
                if out.warning.is_none_or(|w| p.run_at < w.run_at) {
                    out.warning = Some(p);
                }
                wake(p.run_at, &mut out);
            } else {
                wake(p.warn_from, &mut out);
            }
        }
        out
    }

    fn mark_handled(&mut self, p: Pending) {
        self.handled.insert(p.routine_id, p.scheduled);
        self.snoozed.remove(&p.routine_id);
    }

    /// Skips the routine's next run (whether or not it's counting down yet).
    pub fn skip(&mut self, r: &SleepRoutine, now: i64, tz: &TimeZone) -> Option<Pending> {
        let p = self.pending(r, now, tz)?;
        self.mark_handled(p);
        Some(p)
    }

    /// Puts the routine's next run [`SNOOZE_SECS`] later than it would have been (or than now).
    pub fn snooze(&mut self, r: &SleepRoutine, now: i64, tz: &TimeZone) -> Option<Pending> {
        let p = self.pending(r, now, tz)?;
        let run_at = p.run_at.max(now) + SNOOZE_SECS;
        self.snoozed.insert(r.id, (p.scheduled, run_at));
        // The snoozed run counts as warned: a lid opened right at the new time still runs it.
        self.warned.insert(r.id, p.scheduled);
        self.pending(r, now, tz)
    }

    /// Whether the routine's next run is a snooze.
    #[cfg(test)]
    pub fn is_snoozed(&self, r: &SleepRoutine, now: i64, tz: &TimeZone) -> bool {
        self.pending(r, now, tz)
            .is_some_and(|p| p.run_at != p.scheduled)
    }
}

// ----- timer thread --------------------------------------------------------------------------

struct TimerState {
    due: Option<i64>,
    /// Bumped on every `set`, so the thread notices a new deadline while waiting.
    generation: u64,
    running: bool,
}

/// Wakes the launcher at one wall-clock time (unix seconds). One thread, started on the first
/// deadline; it waits on a `Condvar` in at most [`MAX_WAIT`] steps (a monotonic wait doesn't
/// count time asleep), so it fires on time while awake and re-checks soon after a wake.
#[derive(Clone)]
pub struct WakeTimer {
    inner: Arc<(Mutex<TimerState>, Condvar)>,
    fire: Arc<dyn Fn() + Send + Sync>,
}

impl WakeTimer {
    pub fn new(fire: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            inner: Arc::new((
                Mutex::new(TimerState {
                    due: None,
                    generation: 0,
                    running: false,
                }),
                Condvar::new(),
            )),
            fire: Arc::new(fire),
        }
    }

    /// Fires `fire` at `due` (replacing any earlier deadline); `None` stops waiting.
    pub fn set(&self, due: Option<i64>) {
        let (lock, cvar) = &*self.inner;
        let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
        if st.due == due {
            return;
        }
        st.due = due;
        st.generation = st.generation.wrapping_add(1);
        if due.is_some() && !st.running {
            let inner = Arc::clone(&self.inner);
            let fire = Arc::clone(&self.fire);
            let spawned = std::thread::Builder::new()
                .name("launch-sleep-schedule".to_owned())
                .spawn(move || run_timer(&inner, &*fire));
            st.running = spawned.is_ok();
        }
        cvar.notify_all();
    }
}

fn run_timer(inner: &(Mutex<TimerState>, Condvar), fire: &(dyn Fn() + Send + Sync)) {
    let (lock, cvar) = inner;
    let mut st = lock.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let Some(due) = st.due else {
            st = cvar.wait(st).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let now = now_unix_secs();
        if now >= due {
            st.due = None;
            drop(st);
            fire();
            st = lock.lock().unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        let left = Duration::from_secs(u64::try_from(due - now).unwrap_or(1));
        let generation = st.generation;
        let (next, _) = cvar
            .wait_timeout_while(st, left.min(MAX_WAIT), |s| s.generation == generation)
            .unwrap_or_else(PoisonError::into_inner);
        st = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use launch_core::sleep_schedule::WEEKNIGHTS;

    fn tz() -> TimeZone {
        TimeZone::UTC
    }

    /// 2026-12-14 is a Monday.
    fn at(day: i8, h: i8, m: i8) -> i64 {
        jiff::civil::date(2026, 12, day)
            .at(h, m, 0, 0)
            .to_zoned_datetime(tz())
            .unwrap()
            .timestamp()
            .as_second()
    }

    fn routine() -> SleepRoutine {
        SleepRoutine {
            id: 1,
            hour: 23,
            minute: 30,
            warn_minutes: 5,
            ..SleepRoutine::default()
        }
    }

    #[test]
    fn next_occurrence_respects_days() {
        let mut r = routine();
        assert_eq!(
            next_occurrence(&r, at(14, 12, 0), &tz()),
            Some(at(14, 23, 30))
        );
        assert_eq!(
            next_occurrence(&r, at(14, 23, 30), &tz()),
            Some(at(15, 23, 30))
        );
        r.days = WEEKNIGHTS;
        // Friday 18th after its run → Monday 21st.
        assert_eq!(
            next_occurrence(&r, at(18, 23, 45), &tz()),
            Some(at(21, 23, 30))
        );
        r.days = 0;
        assert_eq!(next_occurrence(&r, at(14, 12, 0), &tz()), None);
    }

    #[test]
    fn warns_then_runs_once() {
        let r = [routine()];
        let mut s = Scheduler::new(at(14, 20, 0));
        let o = s.tick(&r, at(14, 21, 0), &tz());
        assert_eq!(o.next_wake, Some(at(14, 23, 25)));
        assert!(o.warning.is_none() && o.run.is_empty());

        let o = s.tick(&r, at(14, 23, 25), &tz());
        assert_eq!(o.warning.map(|w| w.run_at), Some(at(14, 23, 30)));
        assert_eq!(o.next_wake, Some(at(14, 23, 30)));

        let o = s.tick(&r, at(14, 23, 30), &tz());
        assert_eq!(o.run.len(), 1);
        assert!(o.warning.is_none());
        assert_eq!(o.next_wake, Some(at(15, 23, 25)));

        let o = s.tick(&r, at(14, 23, 30) + 5, &tz());
        assert!(o.run.is_empty());
    }

    #[test]
    fn unwarned_run_after_wake_is_missed() {
        let r = [routine()];
        let mut s = Scheduler::new(at(14, 20, 0));
        // Asleep through the warning and the run; the lid opens at 23:31.
        let o = s.tick(&r, at(14, 23, 31), &tz());
        assert!(o.run.is_empty());
        assert!(o.warning.is_none());
        assert_eq!(o.next_wake, Some(at(15, 23, 25)));
    }

    #[test]
    fn no_warning_routine_runs_within_grace_only() {
        let mut r = routine();
        r.warn_minutes = 0;
        let r = [r];
        let mut s = Scheduler::new(at(14, 20, 0));
        assert_eq!(s.tick(&r, at(14, 23, 30) + 30, &tz()).run.len(), 1);
        let mut s = Scheduler::new(at(14, 20, 0));
        assert!(s.tick(&r, at(14, 23, 35), &tz()).run.is_empty());
    }

    #[test]
    fn nothing_before_start_or_edit_runs() {
        let mut r = routine();
        r.warn_minutes = 0;
        let r = [r];
        // Launch started at 23:30:10, just after the run time.
        let mut s = Scheduler::new(at(14, 23, 30) + 10);
        assert!(s.tick(&r, at(14, 23, 30) + 20, &tz()).run.is_empty());
    }

    #[test]
    fn skip_and_snooze() {
        let r = [routine()];
        let mut s = Scheduler::new(at(14, 20, 0));
        s.tick(&r, at(14, 23, 26), &tz());
        let p = s.snooze(&r[0], at(14, 23, 26), &tz()).unwrap();
        assert_eq!(p.run_at, at(14, 23, 45));
        assert!(s.is_snoozed(&r[0], at(14, 23, 26), &tz()));
        // Quiet until its warning comes round again.
        let o = s.tick(&r, at(14, 23, 30), &tz());
        assert!(o.run.is_empty() && o.warning.is_none());
        assert_eq!(o.next_wake, Some(at(14, 23, 40)));
        let o = s.tick(&r, at(14, 23, 40), &tz());
        assert_eq!(o.warning.map(|w| w.run_at), Some(at(14, 23, 45)));
        assert_eq!(s.tick(&r, at(14, 23, 45), &tz()).run.len(), 1);

        // Skip tomorrow's ahead of time.
        let skipped = s.skip(&r[0], at(15, 12, 0), &tz()).unwrap();
        assert_eq!(skipped.scheduled, at(15, 23, 30));
        let o = s.tick(&r, at(15, 23, 30), &tz());
        assert!(o.run.is_empty());
        assert_eq!(o.next_wake, Some(at(16, 23, 25)));
    }

    #[test]
    fn snooze_that_came_due_asleep_is_missed() {
        let r = [routine()];
        let mut s = Scheduler::new(at(14, 20, 0));
        s.tick(&r, at(14, 23, 26), &tz());
        s.snooze(&r[0], at(14, 23, 26), &tz());
        let o = s.tick(&r, at(15, 7, 0), &tz());
        assert!(o.run.is_empty());
        assert_eq!(o.next_wake, Some(at(15, 23, 25)));
    }

    #[test]
    fn disabled_routines_never_run() {
        let mut r = routine();
        r.enabled = false;
        let mut s = Scheduler::new(at(14, 20, 0));
        let o = s.tick(&[r], at(14, 23, 30), &tz());
        assert_eq!(o, TickOutcome::default());
    }

    #[test]
    fn timer_fires() {
        let (tx, rx) = std::sync::mpsc::channel();
        let timer = WakeTimer::new(move || {
            let _ = tx.send(());
        });
        timer.set(Some(now_unix_secs()));
        assert!(rx.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
