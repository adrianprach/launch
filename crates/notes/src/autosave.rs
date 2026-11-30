//! Debounced autosave bookkeeping without timers.
//!
//! The UI calls [`Autosave::touch`] on every edit and arms **one** one-shot wake-up for
//! [`Autosave::deadline`]. When it fires it calls [`Autosave::take_due`]; a newer edit simply
//! pushes the deadline out, so a stale wake-up is a no-op. When nothing is dirty there is no
//! deadline and therefore nothing scheduled. Hide / quit / note switch call
//! [`Autosave::take_dirty`] to flush immediately.

use std::time::{Duration, Instant};

/// Quiet period after the last keystroke before a note is written to disk.
pub const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug)]
pub struct Autosave {
    debounce: Duration,
    last_edit: Option<Instant>,
}

impl Default for Autosave {
    fn default() -> Self {
        Self::new(AUTOSAVE_DEBOUNCE)
    }
}

impl Autosave {
    pub const fn new(debounce: Duration) -> Self {
        Self {
            debounce,
            last_edit: None,
        }
    }

    /// Records an edit. Returns `true` when this edit made the state dirty (the caller should
    /// arm a wake-up); later edits while already dirty return `false` and the pending wake-up
    /// re-checks [`Self::deadline`] when it fires.
    pub fn touch(&mut self, now: Instant) -> bool {
        let was_clean = self.last_edit.is_none();
        self.last_edit = Some(now);
        was_clean
    }

    pub const fn is_dirty(&self) -> bool {
        self.last_edit.is_some()
    }

    /// When the pending save becomes due; `None` when clean.
    pub fn deadline(&self) -> Option<Instant> {
        self.last_edit.map(|t| t + self.debounce)
    }

    /// `Ok(true)` (and clears the dirty flag) once the debounce has elapsed. `Err(remaining)`
    /// when still settling — re-arm a wake-up for that long. `Ok(false)` when clean.
    pub fn take_due(&mut self, now: Instant) -> Result<bool, Duration> {
        match self.deadline() {
            None => Ok(false),
            Some(due) if now >= due => {
                self.last_edit = None;
                Ok(true)
            }
            Some(due) => Err(due - now),
        }
    }

    /// Flush-now path (hide, quit, switching notes): returns whether a save is needed.
    pub fn take_dirty(&mut self) -> bool {
        self.last_edit.take().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_state_has_no_deadline() {
        let mut a = Autosave::default();
        assert!(!a.is_dirty());
        assert_eq!(a.deadline(), None);
        assert_eq!(a.take_due(Instant::now()), Ok(false));
        assert!(!a.take_dirty());
    }

    #[test]
    fn debounce_extends_with_each_edit() {
        let t0 = Instant::now();
        let mut a = Autosave::new(Duration::from_millis(500));
        assert!(a.touch(t0));
        assert!(!a.touch(t0 + Duration::from_millis(300)));
        // First wake-up at t0+500 is early because of the second edit.
        assert_eq!(
            a.take_due(t0 + Duration::from_millis(500)),
            Err(Duration::from_millis(300))
        );
        assert_eq!(a.take_due(t0 + Duration::from_millis(800)), Ok(true));
        assert!(!a.is_dirty());
        assert_eq!(a.take_due(t0 + Duration::from_millis(900)), Ok(false));
    }

    #[test]
    fn take_dirty_flushes_immediately() {
        let mut a = Autosave::default();
        a.touch(Instant::now());
        assert!(a.take_dirty());
        assert!(!a.take_dirty());
        assert_eq!(a.deadline(), None);
    }
}
