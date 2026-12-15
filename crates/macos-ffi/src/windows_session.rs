//! Windows session and app control, no child processes:
//!
//! - Running apps: processes that own an Alt-Tab style window (`EnumWindows`; visible,
//!   uncloaked, unowned, non-tool, titled, not the shell's desktop or taskbar).
//! - Quit posts `WM_CLOSE` to an app's windows (it may ask to save); Force Quit and stopping
//!   a windowless process use `TerminateProcess`.
//! - Power: `LockWorkStation`, `SetSuspendState`, `InitiateShutdownW` (after enabling
//!   `SeShutdownPrivilege` with `AdjustTokenPrivileges`) and `ExitWindowsEx(EWX_LOGOFF)`.
//! - `SHEmptyRecycleBinW` for every drive's Recycle Bin.
//! - Launch at login: a value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
//!   (safe `windows-registry`).

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NOT_ALL_ASSIGNED, GetLastError, HANDLE,
    HWND, LPARAM, LUID, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, SE_PRIVILEGE_ENABLED,
    SE_SHUTDOWN_NAME, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Power::SetSuspendState;
use windows::Win32::System::Shutdown::{
    EWX_FORCEIFHUNG, EWX_LOGOFF, ExitWindowsEx, InitiateShutdownW, LockWorkStation,
    SHTDN_REASON_FLAG_PLANNED, SHTDN_REASON_MAJOR_OTHER, SHTDN_REASON_MINOR_OTHER,
    SHUTDOWN_POWEROFF, SHUTDOWN_RESTART,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcessToken, PROCESS_TERMINATE, TerminateProcess,
};
use windows::Win32::UI::Shell::{SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHEmptyRecycleBinW};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW, GetWindowTextW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, PCWSTR};

use crate::SignalError;
use crate::windows_logic::{
    WindowTraits, from_wide_nul, is_app_window, is_protected_pid, run_value_for, run_value_matches,
};
use crate::windows_usage::{OwnedHandle, image_path, open_process, win32_code};

/// One app window: its owner process and title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppWindow {
    pub pid: i32,
    pub title: String,
}

/// An app window with its handle, as an integer so the list can cross threads.
struct Found {
    hwnd: isize,
    pid: u32,
    title: String,
}

#[allow(unsafe_code)]
unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut Vec<HWND>` `top_level_windows` passed to EnumWindows,
    // which calls back synchronously while that borrow is alive.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<HWND>) };
    out.push(hwnd);
    BOOL(1)
}

/// Every top-level window, in Z order.
#[allow(unsafe_code)]
fn top_level_windows() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    // SAFETY: `collect` only pushes into `out`, which outlives the synchronous enumeration.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(&raw mut out as isize)) };
    out
}

/// The top-level windows that count as app windows (the Alt-Tab rule).
#[allow(unsafe_code)]
fn app_windows_raw() -> Vec<Found> {
    top_level_windows()
        .into_iter()
        .filter_map(|hwnd| {
            // SAFETY: (this block and the calls below) `hwnd` came from EnumWindows; the
            // calls only read window state, and a window destroyed meanwhile just makes
            // them fail or return 0.
            let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            if !visible {
                return None;
            }
            let mut cloaked = 0u32;
            // SAFETY: `cloaked` is a writable u32, the size DWMWA_CLOAKED returns.
            let _ = unsafe {
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&raw mut cloaked).cast(),
                    std::mem::size_of::<u32>() as u32,
                )
            };
            // SAFETY: see above.
            let owned = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|o| !o.is_invalid());
            // SAFETY: see above.
            let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
            let mut class = [0u16; 256];
            // SAFETY: the slice is the buffer; the API writes at most its length.
            let n = unsafe { GetClassNameW(hwnd, &mut class) };
            let class = from_wide_nul(&class[..n.max(0) as usize]);
            let mut title = [0u16; 512];
            // SAFETY: as above.
            let n = unsafe { GetWindowTextW(hwnd, &mut title) };
            let title = from_wide_nul(&title[..n.max(0) as usize]);
            let traits = WindowTraits {
                visible,
                cloaked: cloaked != 0,
                owned,
                tool_window: ex_style & WS_EX_TOOLWINDOW.0 != 0,
                class: &class,
                title: &title,
            };
            if !is_app_window(traits) {
                return None;
            }
            let mut pid = 0u32;
            // SAFETY: `pid` is a valid out-pointer.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            (pid != 0).then_some(Found {
                hwnd: hwnd.0 as isize,
                pid,
                title,
            })
        })
        .collect()
}

/// App windows of every process, Launch's own included, front to back.
pub fn app_windows() -> Vec<AppWindow> {
    app_windows_raw()
        .into_iter()
        .filter_map(|w| {
            Some(AppWindow {
                pid: i32::try_from(w.pid).ok()?,
                title: w.title,
            })
        })
        .collect()
}

#[allow(unsafe_code)]
fn post_close(hwnd: isize) -> bool {
    // SAFETY: posting a message is safe for any window handle; a stale one just fails.
    unsafe {
        PostMessageW(
            Some(HWND(hwnd as *mut core::ffi::c_void)),
            WM_CLOSE,
            WPARAM(0),
            LPARAM(0),
        )
    }
    .is_ok()
}

/// Asks process `pid` to quit by posting `WM_CLOSE` to its app windows. `Ok(false)` when it
/// has none. Refuses PID 0, 4 and Launch itself.
pub fn close_app_windows(pid: i32) -> Result<bool, SignalError> {
    if is_protected_pid(pid, std::process::id()) {
        return Err(SignalError::Refused);
    }
    let mut any = false;
    for w in app_windows_raw() {
        if i32::try_from(w.pid).is_ok_and(|p| p == pid) {
            any |= post_close(w.hwnd);
        }
    }
    Ok(any)
}

/// Quit All Apps: `WM_CLOSE` to every app window except Launch's and File Explorer's (as
/// macOS keeps Finder). Returns how many windows were asked.
pub fn close_all_app_windows() -> usize {
    let me = std::process::id();
    let mut explorer: std::collections::HashMap<u32, bool> = Default::default();
    app_windows_raw()
        .into_iter()
        .filter(|w| w.pid != me)
        .filter(|w| {
            !*explorer.entry(w.pid).or_insert_with(|| {
                image_path(w.pid as i32)
                    .and_then(|p| p.file_name()?.to_str().map(str::to_ascii_lowercase))
                    .is_some_and(|name| name == "explorer.exe")
            })
        })
        .filter(|w| post_close(w.hwnd))
        .count()
}

/// `TerminateProcess(pid, 1)`, the Windows `SIGKILL`.
#[allow(unsafe_code)]
pub(crate) fn terminate(pid: i32) -> Result<(), SignalError> {
    if is_protected_pid(pid, std::process::id()) {
        return Err(SignalError::Refused);
    }
    let map = |code: u32| match code {
        c if c == ERROR_INVALID_PARAMETER.0 => SignalError::NoSuchProcess,
        c if c == ERROR_ACCESS_DENIED.0 => SignalError::NotPermitted,
        _ => SignalError::Refused,
    };
    let handle = open_process(pid as u32, PROCESS_TERMINATE).map_err(map)?;
    // SAFETY: `handle` is an open process handle with PROCESS_TERMINATE.
    unsafe { TerminateProcess(handle.0, 1) }.map_err(|e| map(win32_code(&e)))
}

/// Stops one process: without `force`, `WM_CLOSE` to its windows when it has any, otherwise
/// (and with `force`) `TerminateProcess`. Windows has no polite signal for windowless
/// processes.
pub(crate) fn signal(pid: i32, force: bool) -> Result<(), SignalError> {
    if !force && close_app_windows(pid)? {
        return Ok(());
    }
    terminate(pid)
}

// ----- power ---------------------------------------------------------------------------------

/// What [`power`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Suspend,
    Reboot,
    PowerOff,
    LogOff,
}

/// Turns on `SeShutdownPrivilege` for Launch's own token (every standard user holds it,
/// disabled by default); `InitiateShutdownW` and `SetSuspendState` need it enabled.
#[allow(unsafe_code)]
fn enable_shutdown_privilege() -> Result<(), String> {
    let mut token = HANDLE::default();
    // SAFETY: the current-process pseudo handle needs no closing; `token` is a valid
    // out-pointer and is closed by `OwnedHandle`.
    unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
            &mut token,
        )
    }
    .map_err(|e| format!("Couldn't open Launch's token: {e}"))?;
    let token = OwnedHandle(token);
    let mut luid = LUID::default();
    // SAFETY: SE_SHUTDOWN_NAME is a static NUL-terminated string; `luid` is writable.
    unsafe { LookupPrivilegeValueW(PCWSTR::null(), SE_SHUTDOWN_NAME, &mut luid) }
        .map_err(|e| format!("Couldn't look up the shutdown privilege: {e}"))?;
    let privileges = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `token` was opened with TOKEN_ADJUST_PRIVILEGES; `privileges` is a valid
    // one-entry TOKEN_PRIVILEGES and no previous state is requested.
    unsafe { AdjustTokenPrivileges(token.0, false, Some(&privileges), 0, None, None) }
        .map_err(|e| format!("Couldn't enable the shutdown privilege: {e}"))?;
    // SAFETY: plain call; reports whether the privilege was actually assigned.
    if unsafe { GetLastError() } == ERROR_NOT_ALL_ASSIGNED {
        return Err("Windows doesn't let this account shut down the computer.".to_owned());
    }
    Ok(())
}

/// Locks, sleeps, restarts, shuts down or signs out. Restart and shut down let apps object
/// (unsaved work) the way the Start menu does; only hung apps are closed without asking.
/// Sleep blocks until the machine wakes, so call it off the UI thread.
#[allow(unsafe_code)]
pub fn power(action: PowerAction) -> Result<(), String> {
    let reason = SHTDN_REASON_MAJOR_OTHER | SHTDN_REASON_MINOR_OTHER | SHTDN_REASON_FLAG_PLANNED;
    match action {
        // SAFETY: plain call, no arguments.
        PowerAction::Lock => {
            unsafe { LockWorkStation() }.map_err(|e| format!("Windows didn't lock the screen: {e}"))
        }
        PowerAction::LogOff => {
            // SAFETY: plain call with flag values.
            unsafe { ExitWindowsEx(EWX_LOGOFF | EWX_FORCEIFHUNG, reason) }
                .map_err(|e| format!("Windows didn't sign out: {e}"))
        }
        PowerAction::Suspend => {
            enable_shutdown_privilege()?;
            // SAFETY: plain call: sleep (not hibernate), not forced, wake events allowed.
            if unsafe { SetSuspendState(false, false, false) } {
                Ok(())
            } else {
                // SAFETY: plain call.
                let err = unsafe { GetLastError() };
                Err(format!(
                    "Windows didn't go to sleep (error {}). Sleep may be turned off in \
                     Power Options.",
                    err.0
                ))
            }
        }
        PowerAction::Reboot | PowerAction::PowerOff => {
            enable_shutdown_privilege()?;
            let flags = if action == PowerAction::Reboot {
                SHUTDOWN_RESTART
            } else {
                SHUTDOWN_POWEROFF
            };
            // SAFETY: null machine name (this computer) and message; grace period 0.
            let rc = unsafe { InitiateShutdownW(PCWSTR::null(), PCWSTR::null(), 0, flags, reason) };
            if rc == 0 {
                Ok(())
            } else {
                Err(format!(
                    "Windows didn't start the {} (error {rc}).",
                    if action == PowerAction::Reboot {
                        "restart"
                    } else {
                        "shutdown"
                    }
                ))
            }
        }
    }
}

/// Empties the Recycle Bin of every drive, without Explorer's confirmation or progress
/// window. An already-empty bin is not an error.
#[allow(unsafe_code)]
pub fn empty_recycle_bin() -> Result<(), String> {
    // SAFETY: no owner window, null root path (all drives), flag values only.
    match unsafe {
        SHEmptyRecycleBinW(
            None,
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI,
        )
    } {
        Ok(()) => Ok(()),
        // E_UNEXPECTED: the bin was already empty.
        Err(e) if e.code().0 as u32 == 0x8000_FFFF => Ok(()),
        Err(e) => Err(format!("Couldn't empty the Recycle Bin: {e}")),
    }
}

// ----- launch at login -----------------------------------------------------------------------

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Launch";

/// Whether the `Run` value starts this copy of Launch.
pub fn launch_at_login() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    windows_registry::CURRENT_USER
        .open(RUN_KEY)
        .and_then(|key| key.get_string(RUN_VALUE))
        .is_ok_and(|value| run_value_matches(&value, &exe))
}

/// Adds (pointing at the running exe) or removes the `Run` value.
pub fn set_launch_at_login(enabled: bool) -> Result<(), String> {
    let key = windows_registry::CURRENT_USER
        .create(RUN_KEY)
        .map_err(|e| format!("Couldn't open the startup list: {e}"))?;
    if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("Couldn't find Launch: {e}"))?;
        key.set_string(RUN_VALUE, run_value_for(&exe))
            .map_err(|e| format!("Couldn't add Launch to startup: {e}"))
    } else {
        match key.remove_value(RUN_VALUE) {
            // ERROR_FILE_NOT_FOUND: already off.
            Err(e) if win32_code(&e) != 2 => {
                Err(format!("Couldn't remove Launch from startup: {e}"))
            }
            _ => Ok(()),
        }
    }
}

/// Whether Windows uses the light system taskbar/tray theme (`SystemUsesLightTheme == 1`).
pub fn taskbar_is_light() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|value| value == 1)
}
