//! The Windows foreground window, for pasting into the app the user was in: remember it when the
//! launcher opens, give it focus back, then send Ctrl+V with `SendInput`.
//!
//! A window is passed around as an `i32`, the same slot macOS uses for a process id. Windows
//! keeps window handles 32-bit significant on 64-bit systems so 32- and 64-bit apps can share
//! them ("Interprocess Communication Between 32-bit and 64-bit Applications"), so narrowing to
//! `i32` and sign-extending back is lossless.
//!
//! Windows only; everywhere else queries return `None` / `false` and actions do nothing.

use std::time::Duration;

/// The foreground top-level window when it belongs to another process (not Launch).
pub fn foreground_window() -> Option<i32> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::foreground_window()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// The executable file name of the process that owns `window`, such as `notepad.exe`.
#[allow(unused_variables)]
pub fn window_process_name(window: i32) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::window_process_name(window)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Whether Windows will drop Launch's synthetic keys aimed at `window`: User Interface
/// Privilege Isolation blocks input from a normal process into an elevated (administrator) one.
/// `false` when Launch itself runs elevated, and off Windows.
#[allow(unused_variables)]
pub fn input_blocked_to(window: i32) -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::input_blocked_to(window)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Restores `window` if minimised and brings it to the foreground; whether it now is.
#[allow(unused_variables)]
pub fn focus_window(window: i32) -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::focus_window(window)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Waits up to `timeout` for `window` to be the foreground window; whether it became so.
#[allow(unused_variables)]
pub fn wait_for_foreground(window: i32, timeout: Duration) -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::wait_for_foreground(window, timeout)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Waits up to `timeout` for Shift, Alt and the Windows keys to be released, so a key the user
/// still holds (Shift+Enter) doesn't turn Ctrl+V into another shortcut.
#[allow(unused_variables)]
pub fn wait_for_modifiers_released(timeout: Duration) {
    #[cfg(target_os = "windows")]
    crate::windows_foreground::wait_for_modifiers_released(timeout);
}

/// Sends Ctrl+V to the foreground window with `SendInput`; `false` when Windows injected fewer
/// events than sent (input blocked) or off Windows.
pub fn send_paste() -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::send_paste()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// Sends `count` Left Arrow presses (a snippet's cursor position); `false` if any was dropped.
#[allow(unused_variables)]
pub fn send_left_arrows(count: usize) -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_foreground::send_left_arrows(count)
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}
