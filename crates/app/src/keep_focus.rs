//! Hyprland: the launcher stays open while the pointer crosses other windows on its way to it.
//!
//! With `input:follow_mouse = 1`, the default, the window under the pointer takes the keyboard,
//! which would close the launcher. Losing focus that way makes it take a focus grab instead; the
//! grab ends with a click outside, which closes it. Focus lost to a click or a shortcut with the
//! pointer at rest closes the launcher as before, as does any loss of focus off Hyprland.

use std::cell::RefCell;

use launch_macos_ffi::focus_grab::FocusGrab;
use rune::{AppHandle, DisplayQueueWatch, WindowHandle};

use crate::Launcher;
use crate::hyprland::{self, windows};

#[derive(Default)]
enum Slot {
    /// Not asked for yet.
    #[default]
    Unset,
    /// The compositor has no focus grabs.
    Unsupported,
    Ready {
        grab: FocusGrab,
        _watch: DisplayQueueWatch,
    },
}

/// What this showing of the launcher needs to remember.
#[derive(Default)]
struct Showing {
    /// Where the pointer was just before it opened.
    pointer: Option<String>,
    /// The address of the window that had focus then.
    opened_over: Option<String>,
    /// A grab was taken. Another can't follow it: when it ends, the launcher closes.
    grabbed: bool,
}

thread_local! {
    // Wayland objects on the UI thread's connection, so they live here and not in `Launcher`.
    static SLOT: RefCell<Slot> = RefCell::default();
    static SHOWING: RefCell<Showing> = RefCell::default();
}

/// Call just before the launcher shows.
pub(crate) fn about_to_show() {
    let showing = if cfg!(test) || hyprland::socket().is_none() {
        Showing::default()
    } else {
        Showing {
            pointer: hyprland::query("j/cursorpos"),
            opened_over: windows::most_recent().map(|w| w.address),
            grabbed: false,
        }
    };
    SHOWING.set(showing);
}

/// The launcher lost the keyboard: takes it back and returns true when that was only the pointer
/// crossing another window.
pub(crate) fn keep(window: &WindowHandle, launcher: &AppHandle<Launcher>) -> bool {
    // Hyprland can take the keyboard and hand it straight back when the pointer comes in from
    // another window. The grab's own event says when it is over.
    if SLOT.with_borrow(|slot| matches!(slot, Slot::Ready { grab, .. } if grab.is_held())) {
        return true;
    }
    let hovered = SHOWING.with_borrow(|s| {
        !s.grabbed
            && pointer_took_focus(
                hyprland::get_option("input:follow_mouse").as_deref(),
                s.pointer.as_deref(),
                hyprland::query("j/cursorpos").as_deref(),
            )
    });
    if !hovered {
        return false;
    }
    let held = SLOT.with_borrow_mut(|slot| {
        if matches!(slot, Slot::Unset) {
            *slot = connect(window, launcher);
        }
        match slot {
            Slot::Ready { grab, .. } => window.with_raw_handle(|raw| grab.hold(raw)) == Ok(true),
            _ => false,
        }
    });
    SHOWING.with_borrow_mut(|s| s.grabbed = held);
    held
}

/// Whether the pointer moving is what gave another window the keyboard. Hyprland doesn't say
/// why focus moved, but without `follow_mouse = 1`, or with the pointer where it was when the
/// launcher opened, it was a click or a shortcut.
fn pointer_took_focus(follow_mouse: Option<&str>, opened: Option<&str>, now: Option<&str>) -> bool {
    follow_mouse.and_then(hyprland::option_number) == Some(1.0)
        && opened.is_some()
        && now.is_some()
        && opened != now
}

/// The window the launcher opened over, when the pointer has since given focus to another.
pub(crate) fn opened_over() -> Option<String> {
    SHOWING.with_borrow(|s| s.opened_over.clone().filter(|_| s.grabbed))
}

/// Lets another window take the keyboard.
pub(crate) fn release() {
    SLOT.with_borrow_mut(|slot| {
        if let Slot::Ready { grab, .. } = slot {
            grab.release();
        }
    });
}

/// Drops the Wayland objects; call before the display connection closes.
pub(crate) fn disconnect() {
    SLOT.take();
}

fn connect(window: &WindowHandle, launcher: &AppHandle<Launcher>) -> Slot {
    let grab = window.with_raw_display_handle(FocusGrab::connect);
    let Ok(Some(grab)) = grab else {
        return Slot::Unsupported;
    };
    let launcher = launcher.clone();
    let watch = rune::watch_display_queue(
        || {
            SLOT.with_borrow(|slot| match slot {
                Slot::Ready { grab, .. } => grab.has_events(),
                _ => false,
            })
        },
        move || {
            let clicked_outside = SLOT.with_borrow_mut(|slot| match slot {
                Slot::Ready { grab, .. } => grab.clicked_outside(),
                _ => false,
            });
            // Clicking the desktop or a bar gives no other window the keyboard, so losing focus
            // alone wouldn't tell.
            if clicked_outside {
                launcher.update(Launcher::close_on_focus_lost);
            }
        },
    );
    Slot::Ready {
        grab,
        _watch: watch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_moving_pointer_with_follow_mouse_counts_as_hovering() {
        let follow = |n: u8| format!(r#"{{"option": "input:follow_mouse", "int": {n}}}"#);
        let (a, b) = (r#"{"x": 1, "y": 2}"#, r#"{"x": 9, "y": 2}"#);
        assert!(pointer_took_focus(Some(&follow(1)), Some(a), Some(b)));
        // A click or a shortcut with the pointer at rest.
        assert!(!pointer_took_focus(Some(&follow(1)), Some(a), Some(a)));
        // Settings where hovering never moves the keyboard.
        for n in [0, 2, 3] {
            assert!(!pointer_took_focus(Some(&follow(n)), Some(a), Some(b)));
        }
        assert!(!pointer_took_focus(None, Some(a), Some(b)));
        assert!(!pointer_took_focus(Some(&follow(1)), None, Some(b)));
    }
}
