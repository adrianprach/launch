//! Keeps the Mac awake without spawning `caffeinate` or `pmset`.
//!
//! No `rune` imports here, so the launcher, Settings, tray and notch all share this state.
//! Nothing runs while inactive; while active, one worker thread blocks on a `Condvar` inside
//! `NSProcessInfo::performActivityWithOptions_reason_usingBlock`.

use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jiff::{Timestamp, ZonedDateTime};
use launch_core::{Action, CaffeinateDuration, TimeFormat};
use launch_search::{parse_duration_minutes, parse_until_time};

/// Whether an active Caffeinate session runs until manually stopped or until a deadline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaffeinateMode {
    #[default]
    Indefinite,
    Timed,
}

/// Pure snapshot of Caffeinate state, suitable for rendering in any UI or testing at a fixed clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaffeinateState {
    pub active: bool,
    pub mode: CaffeinateMode,
    pub started_at: Option<i64>,
    pub deadline: Option<i64>,
    pub keep_display: bool,
}

impl Default for CaffeinateState {
    fn default() -> Self {
        Self::inactive(true)
    }
}

impl CaffeinateState {
    pub const fn inactive(keep_display: bool) -> Self {
        Self {
            active: false,
            mode: CaffeinateMode::Indefinite,
            started_at: None,
            deadline: None,
            keep_display,
        }
    }

    /// Returns `true` when Caffeinate is active and (if timed) has not yet expired at `now_secs`.
    pub fn is_active_at(&self, now_secs: i64) -> bool {
        self.active
            && match (self.mode, self.deadline) {
                (CaffeinateMode::Indefinite, _) => true,
                (CaffeinateMode::Timed, Some(deadline)) => deadline > now_secs,
                (CaffeinateMode::Timed, None) => false,
            }
    }

    /// Remaining seconds for an active timed session at `now_secs`, or `None` if inactive/indefinite.
    pub fn remaining_secs(&self, now_secs: i64) -> Option<i64> {
        if !self.active || self.mode != CaffeinateMode::Timed {
            return None;
        }
        let deadline = self.deadline?;
        (deadline > now_secs).then(|| (deadline - now_secs).max(0))
    }

    /// Human-readable status string for an active session at `now_secs`, or `None` when inactive.
    pub fn status_label(&self, now_secs: i64) -> Option<String> {
        if !self.is_active_at(now_secs) {
            return None;
        }
        match self.mode {
            CaffeinateMode::Indefinite => Some("Awake until stopped".to_owned()),
            CaffeinateMode::Timed => {
                let rem = self.remaining_secs(now_secs)?;
                let rem_u64 = u64::try_from(rem).ok()?;
                if rem_u64 < 60 {
                    Some("Awake · < 1 min left".to_owned())
                } else {
                    let mins = rem_u64.div_ceil(60);
                    if mins < 60 {
                        Some(format!("Awake · {mins} min left"))
                    } else if mins.is_multiple_of(60) {
                        Some(format!("Awake · {} h left", mins / 60))
                    } else {
                        Some(format!("Awake · {}h {}m left", mins / 60, mins % 60))
                    }
                }
            }
        }
    }
}

/// Callback invoked whenever the Caffeinate state changes.
#[allow(dead_code)]
pub type ChangeListener = Arc<dyn Fn(&CaffeinateState) + Send + Sync>;

/// Opaque handle returned by [`CaffeinateLink::subscribe`] for later removal.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SubscriptionId(u64);

struct Inner {
    enable_os: bool,
    state: CaffeinateState,
    revision: u64,
    session_id: u64,
    next_sub_id: u64,
    listeners: Vec<(SubscriptionId, ChangeListener)>,
    guard: Option<platform::AssertionGuard>,
    #[cfg(test)]
    backend_starts: usize,
    #[cfg(test)]
    backend_stops: usize,
}

impl Inner {
    fn snapshot_listeners(&self) -> Vec<ChangeListener> {
        self.listeners
            .iter()
            .map(|(_, listener)| Arc::clone(listener))
            .collect()
    }
}

/// Thread-safe, cloneable handle to the Caffeinate sleep-assertion engine and subscriber list.
///
/// Subscribers are always notified *after* releasing the internal mutex and *after* dropping any
/// previous OS assertion worker, so reading `link.state()` or calling `link` methods from inside
/// a listener callback will never deadlock.
#[derive(Clone)]
pub struct CaffeinateLink {
    inner: Arc<Mutex<Inner>>,
}

impl CaffeinateLink {
    /// Creates a new link. Under `cfg!(test)`, OS sleep assertions are always disabled regardless
    /// of `enable_os_assertions`.
    pub fn new(enable_os_assertions: bool) -> Self {
        let enable_os = enable_os_assertions && !cfg!(test);
        Self {
            inner: Arc::new(Mutex::new(Inner {
                enable_os,
                state: CaffeinateState::default(),
                revision: 1,
                session_id: 0,
                next_sub_id: 1,
                listeners: Vec::new(),
                guard: None,
                #[cfg(test)]
                backend_starts: 0,
                #[cfg(test)]
                backend_stops: 0,
            })),
        }
    }

    /// Creates an in-memory link that never touches macOS power assertions.
    #[allow(dead_code)]
    pub fn in_memory() -> Self {
        Self::new(false)
    }

    /// Returns the current effective state at the system wall clock (pure read; does not mutate).
    #[allow(dead_code)]
    pub fn state(&self) -> CaffeinateState {
        self.state_at(now_unix_secs())
    }

    /// Returns the effective state evaluated at `now_secs` (pure read; does not mutate).
    pub fn state_at(&self, now_secs: i64) -> CaffeinateState {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let s = guard.state;
        if s.active && !s.is_active_at(now_secs) {
            CaffeinateState::inactive(s.keep_display)
        } else {
            s
        }
    }

    /// Monotonically increasing revision counter bumped on every state change.
    #[allow(dead_code)]
    pub fn revision(&self) -> u64 {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .revision
    }

    /// Registers a listener invoked on start, stop, extend, natural expiry, or `keep_display`
    /// changes. Listeners are called outside the internal lock.
    #[allow(dead_code)]
    pub fn subscribe(&self, listener: ChangeListener) -> SubscriptionId {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let id = SubscriptionId(inner.next_sub_id);
        inner.next_sub_id = inner.next_sub_id.wrapping_add(1).max(1);
        inner.listeners.push((id, listener));
        id
    }

    /// Removes a previously registered listener.
    #[allow(dead_code)]
    pub fn unsubscribe(&self, id: SubscriptionId) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.listeners.retain(|(sub_id, _)| *sub_id != id);
    }

    /// Starts Caffeinate indefinitely (`minutes == None`) or for `m` minutes (`minutes == Some(m)`).
    /// Passing `Some(0)` stops any active session and updates `keep_display`.
    pub fn start(
        &self,
        minutes: Option<u32>,
        keep_display: bool,
        now_secs: i64,
    ) -> CaffeinateState {
        match minutes {
            None => self.apply_active(
                CaffeinateMode::Indefinite,
                now_secs,
                None,
                None,
                keep_display,
            ),
            Some(0) => self.stop_with_keep_display(Some(keep_display)),
            Some(mins) => {
                let secs = i64::from(mins) * 60;
                let deadline = now_secs.saturating_add(secs);
                let dur = Duration::from_secs(u64::from(mins) * 60);
                self.apply_active(
                    CaffeinateMode::Timed,
                    now_secs,
                    Some(deadline),
                    Some(dur),
                    keep_display,
                )
            }
        }
    }

    /// Starts a timed Caffeinate session until `deadline_secs`. If `deadline_secs <= now_secs`,
    /// stops any active session and returns inactive.
    pub fn start_until(
        &self,
        deadline_secs: i64,
        keep_display: bool,
        now_secs: i64,
    ) -> CaffeinateState {
        if deadline_secs <= now_secs {
            return self.stop_with_keep_display(Some(keep_display));
        }
        let rem_secs = u64::try_from(deadline_secs - now_secs).unwrap_or(1).max(1);
        self.apply_active(
            CaffeinateMode::Timed,
            now_secs,
            Some(deadline_secs),
            Some(Duration::from_secs(rem_secs)),
            keep_display,
        )
    }

    /// Stops any active Caffeinate session and releases the macOS power assertion.
    pub fn stop(&self) -> CaffeinateState {
        self.stop_with_keep_display(None)
    }

    /// Extends the active timed session by `extra_minutes`, or starts a new timed session when
    /// inactive. Indefinite sessions remain indefinite.
    #[allow(dead_code)]
    pub fn extend(&self, extra_minutes: u32, now_secs: i64) -> CaffeinateState {
        if extra_minutes == 0 {
            return self.state_at(now_secs);
        }
        let extra_secs = i64::from(extra_minutes) * 60;
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if inner.state.is_active_at(now_secs) {
                match inner.state.mode {
                    CaffeinateMode::Indefinite => return inner.state,
                    CaffeinateMode::Timed => {
                        let base = inner.state.deadline.unwrap_or(now_secs).max(now_secs);
                        let new_deadline = base.saturating_add(extra_secs);
                        let started_at = inner.state.started_at.unwrap_or(now_secs);
                        let keep_display = inner.state.keep_display;
                        let rem_secs = u64::try_from((new_deadline - now_secs).max(1)).unwrap_or(1);
                        self.install_active_locked(
                            &mut inner,
                            CaffeinateMode::Timed,
                            started_at,
                            Some(new_deadline),
                            Some(Duration::from_secs(rem_secs)),
                            keep_display,
                        )
                    }
                }
            } else {
                let keep_display = inner.state.keep_display;
                let deadline = now_secs.saturating_add(extra_secs);
                let dur = Duration::from_secs(u64::from(extra_minutes) * 60);
                self.install_active_locked(
                    &mut inner,
                    CaffeinateMode::Timed,
                    now_secs,
                    Some(deadline),
                    Some(dur),
                    keep_display,
                )
            }
        };
        finish_transition(transition)
    }

    /// Toggles Caffeinate: stops if currently active at `now_secs`, otherwise starts with
    /// `default_duration` and `keep_display`.
    pub fn toggle(
        &self,
        default_duration: CaffeinateDuration,
        keep_display: bool,
        now_secs: i64,
    ) -> CaffeinateState {
        if self.state_at(now_secs).active {
            self.stop()
        } else {
            self.start(default_duration.minutes(), keep_display, now_secs)
        }
    }

    /// Updates `keep_display`. When a session is active at `now_secs` and the value changed,
    /// restarts the macOS sleep assertion with updated `NSActivityOptions` while preserving the
    /// current mode and deadline.
    pub fn set_keep_display(&self, keep_display: bool, now_secs: i64) -> CaffeinateState {
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let active_now = inner.state.is_active_at(now_secs);
            if inner.state.keep_display == keep_display {
                if inner.state.active && !active_now {
                    install_inactive_locked(&mut inner, keep_display)
                } else {
                    return inner.state;
                }
            } else if active_now {
                let mode = inner.state.mode;
                let started_at = inner.state.started_at.unwrap_or(now_secs);
                let deadline = inner.state.deadline;
                let duration = match (mode, deadline) {
                    (CaffeinateMode::Timed, Some(d)) => {
                        let rem = u64::try_from((d - now_secs).max(1)).unwrap_or(1);
                        Some(Duration::from_secs(rem))
                    }
                    _ => None,
                };
                self.install_active_locked(
                    &mut inner,
                    mode,
                    started_at,
                    deadline,
                    duration,
                    keep_display,
                )
            } else {
                install_inactive_locked(&mut inner, keep_display)
            }
        };
        finish_transition(transition)
    }

    /// Checks whether a timed session has reached its deadline at `now_secs`; if so, stops the
    /// backend, transitions to inactive, notifies subscribers, and returns `true`.
    #[allow(dead_code)]
    pub fn expire_if_due(&self, now_secs: i64) -> bool {
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if inner.state.active && !inner.state.is_active_at(now_secs) {
                let keep_display = inner.state.keep_display;
                Some(install_inactive_locked(&mut inner, keep_display))
            } else {
                None
            }
        };
        if let Some(transition) = transition {
            finish_transition(transition);
            true
        } else {
            false
        }
    }

    /// Replaces the state directly without acquiring any macOS power assertion (used for headless
    /// snapshot scenes and deterministic UI previews).
    pub fn set_scene_state(&self, state: CaffeinateState) {
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            inner.session_id = inner.session_id.wrapping_add(1);
            let old_guard = inner.guard.take();
            #[cfg(test)]
            if old_guard.is_some() {
                inner.backend_stops += 1;
            }
            inner.state = state;
            inner.revision = inner.revision.wrapping_add(1);
            Transition {
                old_guard,
                state,
                listeners: inner.snapshot_listeners(),
            }
        };
        finish_transition(transition);
    }

    /// Returns `(starts, stops)` of actual OS sleep-assertion workers spawned/stopped by this link.
    #[cfg(test)]
    pub fn backend_counts(&self) -> (usize, usize) {
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        (inner.backend_starts, inner.backend_stops)
    }

    fn apply_active(
        &self,
        mode: CaffeinateMode,
        started_at: i64,
        deadline: Option<i64>,
        duration: Option<Duration>,
        keep_display: bool,
    ) -> CaffeinateState {
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            self.install_active_locked(
                &mut inner,
                mode,
                started_at,
                deadline,
                duration,
                keep_display,
            )
        };
        finish_transition(transition)
    }

    fn stop_with_keep_display(&self, keep_display_override: Option<bool>) -> CaffeinateState {
        let transition = {
            let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            let keep_display = keep_display_override.unwrap_or(inner.state.keep_display);
            let next = CaffeinateState::inactive(keep_display);
            if inner.state == next && inner.guard.is_none() {
                return next;
            }
            install_inactive_locked(&mut inner, keep_display)
        };
        finish_transition(transition)
    }

    fn install_active_locked(
        &self,
        inner: &mut Inner,
        mode: CaffeinateMode,
        started_at: i64,
        deadline: Option<i64>,
        duration: Option<Duration>,
        keep_display: bool,
    ) -> Transition {
        inner.session_id = inner.session_id.wrapping_add(1);
        let my_session_id = inner.session_id;
        let old_guard = inner.guard.take();
        #[cfg(test)]
        if old_guard.is_some() {
            inner.backend_stops += 1;
        }
        if inner.enable_os {
            let weak_inner = Arc::downgrade(&self.inner);
            let on_expire = move || handle_natural_expiry(&weak_inner, my_session_id);
            inner.guard = platform::AssertionGuard::start(duration, keep_display, on_expire);
            #[cfg(test)]
            if inner.guard.is_some() {
                inner.backend_starts += 1;
            }
        }
        let state = CaffeinateState {
            active: true,
            mode,
            started_at: Some(started_at),
            deadline,
            keep_display,
        };
        inner.state = state;
        inner.revision = inner.revision.wrapping_add(1);
        Transition {
            old_guard,
            state,
            listeners: inner.snapshot_listeners(),
        }
    }
}

fn install_inactive_locked(inner: &mut Inner, keep_display: bool) -> Transition {
    inner.session_id = inner.session_id.wrapping_add(1);
    let old_guard = inner.guard.take();
    #[cfg(test)]
    if old_guard.is_some() {
        inner.backend_stops += 1;
    }
    let state = CaffeinateState::inactive(keep_display);
    inner.state = state;
    inner.revision = inner.revision.wrapping_add(1);
    Transition {
        old_guard,
        state,
        listeners: inner.snapshot_listeners(),
    }
}

struct Transition {
    old_guard: Option<platform::AssertionGuard>,
    state: CaffeinateState,
    listeners: Vec<ChangeListener>,
}

// Platforms Launch can't keep awake yet have a guard with nothing to release.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "linux", target_os = "windows")),
    allow(clippy::drop_non_drop)
)]
fn finish_transition(transition: Transition) -> CaffeinateState {
    // Drop the previous assertion worker outside the mutex so joining its thread cannot deadlock.
    drop(transition.old_guard);
    for listener in &transition.listeners {
        listener(&transition.state);
    }
    transition.state
}

fn handle_natural_expiry(weak_inner: &Weak<Mutex<Inner>>, session_id: u64) {
    let Some(arc_inner) = weak_inner.upgrade() else {
        return;
    };
    let transition = {
        let mut inner = arc_inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.session_id != session_id {
            return;
        }
        inner.session_id = inner.session_id.wrapping_add(1);
        let finished_guard = inner.guard.take();
        #[cfg(test)]
        if finished_guard.is_some() {
            inner.backend_stops += 1;
        }
        let state = CaffeinateState::inactive(inner.state.keep_display);
        inner.state = state;
        inner.revision = inner.revision.wrapping_add(1);
        Transition {
            old_guard: finished_guard,
            state,
            listeners: inner.snapshot_listeners(),
        }
    };
    finish_transition(transition);
}

// ----- safe platform assertion backend -------------------------------------------------------

#[cfg(target_os = "macos")]
mod platform {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use block2::StackBlock;
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    pub(super) struct AssertionGuard {
        pair: Arc<(Mutex<bool>, Condvar)>,
        handle: Option<JoinHandle<()>>,
    }

    impl AssertionGuard {
        pub(super) fn start(
            duration: Option<Duration>,
            keep_display: bool,
            on_natural_expire: impl FnOnce() + Send + 'static,
        ) -> Option<Self> {
            let pair = Arc::new((Mutex::new(false), Condvar::new()));
            let thread_pair = Arc::clone(&pair);
            let deadline_instant = duration.and_then(|d| Instant::now().checked_add(d));
            let mut options = NSActivityOptions::IdleSystemSleepDisabled;
            if keep_display {
                options |= NSActivityOptions::IdleDisplaySleepDisabled;
            }

            let handle = thread::Builder::new()
                .name("launch-caffeinate".to_owned())
                .spawn(move || {
                    let was_stopped = Arc::new(AtomicBool::new(false));
                    let block_pair = Arc::clone(&thread_pair);
                    let block_stopped = Arc::clone(&was_stopped);
                    let block = StackBlock::new(move || {
                        let (lock, cvar) = &*block_pair;
                        let mut stopped = lock.lock().unwrap_or_else(PoisonError::into_inner);
                        match deadline_instant {
                            None => {
                                stopped = cvar
                                    .wait_while(stopped, |is_stopped| !*is_stopped)
                                    .unwrap_or_else(PoisonError::into_inner);
                            }
                            Some(deadline) => {
                                while !*stopped {
                                    let now = Instant::now();
                                    if now >= deadline {
                                        break;
                                    }
                                    let remaining = deadline.saturating_duration_since(now);
                                    let (guard, _) = cvar
                                        .wait_timeout(stopped, remaining)
                                        .unwrap_or_else(PoisonError::into_inner);
                                    stopped = guard;
                                }
                            }
                        }
                        block_stopped.store(*stopped, Ordering::Release);
                    });

                    let process_info = NSProcessInfo::processInfo();
                    let reason = NSString::from_str("Launch Caffeinate sleep assertion");
                    process_info
                        .performActivityWithOptions_reason_usingBlock(options, &reason, &block);

                    if !was_stopped.load(Ordering::Acquire) {
                        on_natural_expire();
                    }
                })
                .ok()?;

            Some(Self {
                pair,
                handle: Some(handle),
            })
        }
    }

    impl Drop for AssertionGuard {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.pair;
            {
                let mut stopped = lock.lock().unwrap_or_else(PoisonError::into_inner);
                *stopped = true;
            }
            cvar.notify_all();
            if let Some(handle) = self.handle.take()
                && handle.thread().id() != thread::current().id()
            {
                let _ = handle.join();
            }
        }
    }
}

/// Linux: a logind inhibitor lock; Windows: a power request (`PowerSetRequest`). Either is
/// held by a timer thread until stopped or the time runs out.
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod platform {
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    pub(super) struct AssertionGuard {
        pair: Arc<(Mutex<bool>, Condvar)>,
        handle: Option<JoinHandle<()>>,
    }

    impl AssertionGuard {
        pub(super) fn start(
            duration: Option<Duration>,
            keep_display: bool,
            on_natural_expire: impl FnOnce() + Send + 'static,
        ) -> Option<Self> {
            let lock = launch_macos_ffi::inhibit_sleep(keep_display)?;
            let pair = Arc::new((Mutex::new(false), Condvar::new()));
            let thread_pair = Arc::clone(&pair);
            let deadline = duration.and_then(|d| Instant::now().checked_add(d));
            let handle = thread::Builder::new()
                .name("launch-caffeinate".to_owned())
                .spawn(move || {
                    let (mutex, cvar) = &*thread_pair;
                    let mut stopped = mutex.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*stopped {
                        match deadline {
                            None => {
                                stopped =
                                    cvar.wait(stopped).unwrap_or_else(PoisonError::into_inner);
                            }
                            Some(deadline) => {
                                let now = Instant::now();
                                if now >= deadline {
                                    break;
                                }
                                stopped = cvar
                                    .wait_timeout(stopped, deadline - now)
                                    .unwrap_or_else(PoisonError::into_inner)
                                    .0;
                            }
                        }
                    }
                    let natural = !*stopped;
                    drop(stopped);
                    drop(lock);
                    if natural {
                        on_natural_expire();
                    }
                })
                .ok()?;
            Some(Self {
                pair,
                handle: Some(handle),
            })
        }
    }

    impl Drop for AssertionGuard {
        fn drop(&mut self) {
            let (mutex, cvar) = &*self.pair;
            *mutex.lock().unwrap_or_else(PoisonError::into_inner) = true;
            cvar.notify_all();
            if let Some(handle) = self.handle.take()
                && handle.thread().id() != thread::current().id()
            {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod platform {
    use std::time::Duration;

    pub(super) struct AssertionGuard;

    impl AssertionGuard {
        pub(super) fn start(
            _duration: Option<Duration>,
            _keep_display: bool,
            _on_natural_expire: impl FnOnce() + Send + 'static,
        ) -> Option<Self> {
            None
        }
    }
}

// ----- natural-language parsing & formatting helpers -----------------------------------------

/// Current Unix timestamp in whole seconds.
pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// Formats `target`'s local clock time according to `fmt` (`17:00` vs `5:00 PM`).
pub fn format_clock_time(target: &ZonedDateTime, fmt: TimeFormat) -> String {
    let hour = target.hour();
    let minute = target.minute();
    match fmt {
        TimeFormat::H24 => format!("{hour:02}:{minute:02}"),
        TimeFormat::H12 => {
            let suffix = if hour < 12 { "AM" } else { "PM" };
            let h12 = match hour % 12 {
                0 => 12,
                n => n,
            };
            format!("{h12}:{minute:02} {suffix}")
        }
    }
}

/// Formats a whole-minute duration for titles and subtitles (`"15 minutes"`, `"1 hour"`, `"1h 30m"`, `"2 hours"`).
pub fn format_duration_minutes(mins: u32) -> String {
    if mins < 60 {
        if mins == 1 {
            "1 minute".to_owned()
        } else {
            format!("{mins} minutes")
        }
    } else if mins.is_multiple_of(60) {
        let hours = mins / 60;
        if hours == 1 {
            "1 hour".to_owned()
        } else {
            format!("{hours} hours")
        }
    } else {
        format!("{}h {}m", mins / 60, mins % 60)
    }
}

/// Converts a Unix timestamp in seconds into a [`ZonedDateTime`] in `now`'s time zone.
pub fn target_time_from_secs(secs: i64, now: &ZonedDateTime) -> Option<ZonedDateTime> {
    let ts = Timestamp::from_second(secs).ok()?;
    Some(ts.to_zoned_datetime(now.time_zone().clone()))
}

/// Synthesised Caffeinate command parsed from a natural-language query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaffeinateQueryMatch {
    pub title: String,
    pub subtitle: String,
    pub action: Action,
}

/// Parses a root launcher query prefixed with `"caffeinate "`, `"caff "`, or `"keep awake "`.
pub fn parse_caffeinate_query(
    query: &str,
    now: &ZonedDateTime,
    fmt: TimeFormat,
) -> Option<CaffeinateQueryMatch> {
    let lower_norm = normalise_lower(query);
    let rest = lower_norm
        .strip_prefix("caffeinate ")
        .or_else(|| lower_norm.strip_prefix("caff "))
        .or_else(|| lower_norm.strip_prefix("keep awake "))?;
    parse_caffeinate_expr(rest, now, fmt)
}

/// Parses a bare Caffeinate duration/target expression (without requiring the `"caffeinate "`
/// prefix), used both by [`parse_caffeinate_query`] and the `"Caffeinate for…"` picker input.
pub(crate) fn parse_caffeinate_expr(
    input: &str,
    now: &ZonedDateTime,
    fmt: TimeFormat,
) -> Option<CaffeinateQueryMatch> {
    let lower_norm = normalise_lower(input);
    let rest = lower_norm.as_str();
    if rest.is_empty() {
        return None;
    }

    match rest {
        "indefinitely" | "forever" | "indefinite" | "on" => {
            return Some(CaffeinateQueryMatch {
                title: "Caffeinate Indefinitely".to_owned(),
                subtitle: format!("Keep {} awake until stopped", launch_core::DEVICE),
                action: Action::CaffeinateFor(None),
            });
        }
        "off" | "stop" => {
            return Some(CaffeinateQueryMatch {
                title: "Decaffeinate".to_owned(),
                subtitle: format!("Stop keeping this {} awake", launch_core::DEVICE),
                action: Action::Decaffeinate,
            });
        }
        _ => {}
    }

    if let Some(until_expr) = rest
        .strip_prefix("until ")
        .or_else(|| rest.strip_prefix("till "))
        .or_else(|| rest.strip_prefix("til "))
        .or_else(|| rest.strip_prefix("to "))
    {
        return build_until_match(until_expr, now, fmt);
    }

    if let Some(for_expr) = rest.strip_prefix("for ") {
        return build_duration_match(for_expr, now, fmt);
    }

    if let Some(matched) = build_duration_match(rest, now, fmt) {
        return Some(matched);
    }

    build_until_match(rest, now, fmt)
}

fn normalise_lower(input: &str) -> String {
    input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn build_duration_match(
    expr: &str,
    now: &ZonedDateTime,
    fmt: TimeFormat,
) -> Option<CaffeinateQueryMatch> {
    let mins = parse_duration_minutes(expr)?;
    let target_secs = now
        .timestamp()
        .as_second()
        .saturating_add(i64::from(mins) * 60);
    let subtitle = match target_time_from_secs(target_secs, now) {
        Some(target) => format!(
            "Keep {} awake until {}",
            launch_core::DEVICE,
            format_clock_time(&target, fmt)
        ),
        None => format!("Keep {} awake", launch_core::DEVICE),
    };
    Some(CaffeinateQueryMatch {
        title: format!("Caffeinate for {}", format_duration_minutes(mins)),
        subtitle,
        action: Action::CaffeinateFor(Some(mins)),
    })
}

fn build_until_match(
    expr: &str,
    now: &ZonedDateTime,
    fmt: TimeFormat,
) -> Option<CaffeinateQueryMatch> {
    let target = parse_until_time(expr, now)?;
    let target_secs = target.timestamp().as_second();
    let now_secs = now.timestamp().as_second();
    let delta_secs = (target_secs - now_secs).max(0);
    let delta_mins = u32::try_from((delta_secs + 59) / 60)
        .unwrap_or(u32::MAX)
        .max(1);
    Some(CaffeinateQueryMatch {
        title: format!("Caffeinate until {}", format_clock_time(&target, fmt)),
        subtitle: format!(
            "Keep {} awake · {}",
            launch_core::DEVICE,
            format_duration_minutes(delta_mins)
        ),
        action: Action::CaffeinateUntil(target_secs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn fixed_now() -> ZonedDateTime {
        date(2026, 11, 27)
            .at(14, 30, 0, 0)
            .in_tz("Australia/Adelaide")
            .expect("valid test timezone")
    }

    #[test]
    fn parse_caffeinate_query_handles_durations_until_times_and_controls() {
        let now = fixed_now(); // Fri Nov 27, 2026 14:30 Australia/Adelaide

        let m45 = parse_caffeinate_query("caffeinate 45m", &now, TimeFormat::H24).unwrap();
        assert_eq!(m45.title, "Caffeinate for 45 minutes");
        assert_eq!(
            m45.subtitle,
            format!("Keep {} awake until 15:15", launch_core::DEVICE)
        );
        assert_eq!(m45.action, Action::CaffeinateFor(Some(45)));

        let for_90 =
            parse_caffeinate_query("caffeinate for 1h 30m", &now, TimeFormat::H12).unwrap();
        assert_eq!(for_90.title, "Caffeinate for 1h 30m");
        assert_eq!(
            for_90.subtitle,
            format!("Keep {} awake until 4:00 PM", launch_core::DEVICE)
        );
        assert_eq!(for_90.action, Action::CaffeinateFor(Some(90)));

        let until_5pm =
            parse_caffeinate_query("caffeinate until 5pm", &now, TimeFormat::H12).unwrap();
        assert_eq!(until_5pm.title, "Caffeinate until 5:00 PM");
        assert_eq!(
            until_5pm.subtitle,
            format!("Keep {} awake · 2h 30m", launch_core::DEVICE)
        );
        let expected_5pm = date(2026, 11, 27)
            .at(17, 0, 0, 0)
            .in_tz("Australia/Adelaide")
            .unwrap()
            .timestamp()
            .as_second();
        assert_eq!(until_5pm.action, Action::CaffeinateUntil(expected_5pm));

        let indef = parse_caffeinate_query("caff indefinitely", &now, TimeFormat::H24).unwrap();
        assert_eq!(indef.title, "Caffeinate Indefinitely");
        assert_eq!(
            indef.subtitle,
            format!("Keep {} awake until stopped", launch_core::DEVICE)
        );
        assert_eq!(indef.action, Action::CaffeinateFor(None));

        let keep_2330 =
            parse_caffeinate_query("keep awake until 23:30", &now, TimeFormat::H24).unwrap();
        assert_eq!(keep_2330.title, "Caffeinate until 23:30");
        assert_eq!(
            keep_2330.subtitle,
            format!("Keep {} awake · 9 hours", launch_core::DEVICE)
        );
        let expected_2330 = date(2026, 11, 27)
            .at(23, 30, 0, 0)
            .in_tz("Australia/Adelaide")
            .unwrap()
            .timestamp()
            .as_second();
        assert_eq!(keep_2330.action, Action::CaffeinateUntil(expected_2330));

        let stop = parse_caffeinate_query("caffeinate stop", &now, TimeFormat::H24).unwrap();
        assert_eq!(stop.title, "Decaffeinate");
        assert_eq!(
            stop.subtitle,
            format!("Stop keeping this {} awake", launch_core::DEVICE)
        );
        assert_eq!(stop.action, Action::Decaffeinate);

        let tomorrow_9am =
            parse_caffeinate_query("caffeinate tomorrow 9am", &now, TimeFormat::H24).unwrap();
        assert_eq!(tomorrow_9am.title, "Caffeinate until 09:00");
        assert!(matches!(tomorrow_9am.action, Action::CaffeinateUntil(_)));

        for invalid in [
            "",
            "caffeinate",
            "caffeinate   ",
            "caff",
            "safari",
            "45m",
            "until 5pm",
            "caffeinate banana",
            "caffeinate for 0m",
            "caffeinate for 5pm",
            "caffeinate until yesterday 5pm",
        ] {
            assert_eq!(
                parse_caffeinate_query(invalid, &now, TimeFormat::H24),
                None,
                "expected None for '{invalid}'"
            );
        }
    }

    #[test]
    fn status_label_formats_indefinite_subminute_minutes_hours_and_mixed() {
        let now = 1_700_000_000_i64;

        let inactive = CaffeinateState::inactive(true);
        assert_eq!(inactive.status_label(now), None);

        let indef = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Indefinite,
            started_at: Some(now),
            deadline: None,
            keep_display: true,
        };
        assert_eq!(
            indef.status_label(now).as_deref(),
            Some("Awake until stopped")
        );

        let sub_min = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Timed,
            started_at: Some(now - 60),
            deadline: Some(now + 45),
            keep_display: true,
        };
        assert_eq!(
            sub_min.status_label(now).as_deref(),
            Some("Awake · < 1 min left")
        );

        let mins_42 = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Timed,
            started_at: Some(now - 18 * 60),
            deadline: Some(now + 42 * 60),
            keep_display: true,
        };
        assert_eq!(
            mins_42.status_label(now).as_deref(),
            Some("Awake · 42 min left")
        );

        let hours_2 = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Timed,
            started_at: Some(now),
            deadline: Some(now + 120 * 60),
            keep_display: true,
        };
        assert_eq!(
            hours_2.status_label(now).as_deref(),
            Some("Awake · 2 h left")
        );

        let mixed = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Timed,
            started_at: Some(now),
            deadline: Some(now + 75 * 60),
            keep_display: true,
        };
        assert_eq!(
            mixed.status_label(now).as_deref(),
            Some("Awake · 1h 15m left")
        );

        let expired = CaffeinateState {
            active: true,
            mode: CaffeinateMode::Timed,
            started_at: Some(now - 120),
            deadline: Some(now),
            keep_display: true,
        };
        assert!(!expired.is_active_at(now));
        assert_eq!(expired.remaining_secs(now), None);
        assert_eq!(expired.status_label(now), None);
    }

    #[test]
    fn caffeinate_link_transitions_expiry_subscriptions_and_zero_os_assertions() {
        // Even when requesting OS assertions, cfg!(test) must suppress them completely.
        let link = CaffeinateLink::new(true);
        let t0 = 1_795_820_400_i64;

        let callback_hits = Arc::new(AtomicUsize::new(0));
        let callback_hits_clone = Arc::clone(&callback_hits);
        let link_for_cb = link.clone();
        let sub_id = link.subscribe(Arc::new(move |_state| {
            // Re-entering link.state() inside a listener must not deadlock.
            let _ = link_for_cb.state();
            callback_hits_clone.fetch_add(1, Ordering::SeqCst);
        }));

        // Start timed for 30 minutes
        let s1 = link.start(Some(30), true, t0);
        assert!(s1.active);
        assert_eq!(s1.mode, CaffeinateMode::Timed);
        assert_eq!(s1.started_at, Some(t0));
        assert_eq!(s1.deadline, Some(t0 + 1800));
        assert!(s1.keep_display);
        assert_eq!(s1.remaining_secs(t0 + 600), Some(1200));
        assert_eq!(callback_hits.load(Ordering::SeqCst), 1);

        // Extend by 15 minutes
        let s2 = link.extend(15, t0 + 600);
        assert!(s2.active);
        assert_eq!(s2.deadline, Some(t0 + 2700));
        assert_eq!(callback_hits.load(Ordering::SeqCst), 2);

        // Toggle keep_display while active preserves deadline & mode
        let s3 = link.set_keep_display(false, t0 + 600);
        assert!(s3.active);
        assert!(!s3.keep_display);
        assert_eq!(s3.deadline, Some(t0 + 2700));
        assert_eq!(callback_hits.load(Ordering::SeqCst), 3);

        // No-op set_keep_display does not emit a redundant notification
        let s3_same = link.set_keep_display(false, t0 + 600);
        assert_eq!(s3_same, s3);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 3);

        // Expire when clock passes deadline
        assert!(!link.expire_if_due(t0 + 2699));
        assert!(link.expire_if_due(t0 + 2700));
        assert!(!link.state_at(t0 + 2700).active);
        assert!(!link.state_at(t0 + 2700).keep_display);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 4);

        // Toggle starts using default duration when inactive, and stops when active
        let s4 = link.toggle(CaffeinateDuration::Hours1, true, t0 + 3000);
        assert!(s4.active);
        assert_eq!(s4.mode, CaffeinateMode::Timed);
        assert_eq!(s4.deadline, Some(t0 + 3000 + 3600));
        assert!(s4.keep_display);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 5);

        let s5 = link.toggle(CaffeinateDuration::Hours1, true, t0 + 3100);
        assert!(!s5.active);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 6);

        // Extend while inactive starts a new timed session keeping current keep_display
        let s6 = link.extend(20, t0 + 4000);
        assert!(s6.active);
        assert_eq!(s6.deadline, Some(t0 + 4000 + 1200));
        assert_eq!(callback_hits.load(Ordering::SeqCst), 7);

        // start_until with past deadline stops cleanly
        let s7 = link.start_until(t0 + 3999, true, t0 + 4000);
        assert!(!s7.active);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 8);

        // Unsubscribe stops further notifications
        link.unsubscribe(sub_id);
        let s8 = link.start(None, true, t0 + 5000);
        assert!(s8.active);
        assert_eq!(s8.mode, CaffeinateMode::Indefinite);
        assert_eq!(link.extend(15, t0 + 5100).mode, CaffeinateMode::Indefinite);
        assert_eq!(callback_hits.load(Ordering::SeqCst), 8);

        // Zero OS assertions were ever spawned or stopped under cfg!(test)
        assert_eq!(link.backend_counts(), (0, 0));
    }
}
