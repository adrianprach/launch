//! Windows backend for [`crate::foreground`]: `GetForegroundWindow` / `SetForegroundWindow`,
//! the target process's token elevation, and `SendInput` keystrokes.
//!
//! Foreground lock: Windows lets a process take the foreground only in some cases, such as
//! when it is the foreground process or received the last input event. Launch pastes right
//! after the user pressed a key in its own launcher window, so `SetForegroundWindow` is
//! normally allowed. When it is refused anyway (another app grabbed the lock in between),
//! [`focus_window`] briefly attaches this thread's input queue to the current foreground
//! window's thread (`AttachThreadInput`), which shares its foreground right, and tries once
//! more. No ALT-key tricks and no system-wide setting changes.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, E_ACCESSDENIED, HANDLE, HWND};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcess,
    OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LEFT, VK_LWIN,
    VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GA_ROOT, GetAncestor, GetForegroundWindow, GetWindowThreadProcessId,
    IsIconic, IsWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows::core::PWSTR;

/// Marks Launch's synthetic keys (`dwExtraInfo`), so a keyboard hook can tell them apart.
const LAUNCH_INPUT_TAG: usize = 0x4C41_554E;

fn hwnd(window: i32) -> HWND {
    // Sign-extends, as Windows does for 32-bit handles (see `crate::foreground`).
    HWND(window as isize as *mut c_void)
}

fn window_id(hwnd: HWND) -> Option<i32> {
    i32::try_from(hwnd.0 as isize).ok().filter(|id| *id != 0)
}

/// Closes a kernel handle when dropped.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned open by `OpenProcess` / `OpenProcessToken` and is
        // closed exactly once, here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[allow(unsafe_code)]
fn window_pid(window: HWND) -> Option<u32> {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer for the call; an invalid window gives 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

#[allow(unsafe_code)]
pub(crate) fn foreground_window() -> Option<i32> {
    // SAFETY: no arguments; returns a null handle when no window is in the foreground.
    let front = unsafe { GetForegroundWindow() };
    if front.is_invalid() {
        return None;
    }
    // SAFETY: `front` was just returned by Windows; `GetAncestor` on a stale handle gives null.
    let root = unsafe { GetAncestor(front, GA_ROOT) };
    let top = if root.is_invalid() { front } else { root };
    // SAFETY: no arguments.
    let own = unsafe { GetCurrentProcessId() };
    if window_pid(top)? == own {
        return None;
    }
    window_id(top)
}

#[allow(unsafe_code)]
fn open_process(pid: u32) -> windows::core::Result<OwnedHandle> {
    // SAFETY: asks for the least access there is; the handle is closed by `OwnedHandle`.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.map(OwnedHandle)
}

#[allow(unsafe_code)]
pub(crate) fn window_process_name(window: i32) -> Option<String> {
    let process = open_process(window_pid(hwnd(window))?).ok()?;
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is writable for `len` UTF-16 units and `len` is updated to the count
    // written; `process` is open with PROCESS_QUERY_LIMITED_INFORMATION as the call needs.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
    let name = path.rsplit(['\\', '/']).next().unwrap_or(&path);
    (!name.is_empty()).then(|| name.to_owned())
}

/// The process token's elevation: `Ok(true)` elevated, `Err` when the token can't be read.
#[allow(unsafe_code)]
fn token_elevated(process: HANDLE) -> windows::core::Result<bool> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is a valid out pointer; on success it is closed by `OwnedHandle`.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }?;
    let token = OwnedHandle(token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: `elevation` is a writable TOKEN_ELEVATION and its exact size is passed.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut elevation).cast::<c_void>()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    }?;
    Ok(elevation.TokenIsElevated != 0)
}

#[allow(unsafe_code)]
fn launch_is_elevated() -> bool {
    // SAFETY: the current-process pseudo handle needs no closing.
    token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
}

pub(crate) fn input_blocked_to(window: i32) -> bool {
    if launch_is_elevated() {
        return false;
    }
    let Some(pid) = window_pid(hwnd(window)) else {
        return false;
    };
    // A normal process may not read an elevated process's token: access denied means a
    // higher-integrity target, which UIPI shields from Launch's input.
    let process = match open_process(pid) {
        Ok(process) => process,
        Err(err) => return err.code() == E_ACCESSDENIED,
    };
    match token_elevated(process.0) {
        Ok(elevated) => elevated,
        Err(err) => err.code() == E_ACCESSDENIED,
    }
}

#[allow(unsafe_code)]
fn is_foreground(target: HWND) -> bool {
    // SAFETY: no arguments.
    let front = unsafe { GetForegroundWindow() };
    if front == target {
        return true;
    }
    // SAFETY: `GetAncestor` on any handle value is safe; a stale one gives null.
    let root = unsafe { GetAncestor(front, GA_ROOT) };
    !root.is_invalid() && root == target
}

/// Detaches the input queues joined in `attach` when dropped.
struct InputAttachment {
    this_thread: u32,
    other_thread: u32,
}

impl Drop for InputAttachment {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: undoes the `AttachThreadInput` that created this value.
        unsafe {
            let _ = AttachThreadInput(self.this_thread, self.other_thread, false);
        }
    }
}

#[allow(unsafe_code)]
fn attach_to_foreground_thread() -> Option<InputAttachment> {
    // SAFETY: no pointers; a null foreground window gives thread id 0, rejected below.
    unsafe {
        let front = GetForegroundWindow();
        let other_thread = GetWindowThreadProcessId(front, None);
        let this_thread = GetCurrentThreadId();
        if other_thread == 0 || other_thread == this_thread {
            return None;
        }
        AttachThreadInput(this_thread, other_thread, true)
            .as_bool()
            .then_some(InputAttachment {
                this_thread,
                other_thread,
            })
    }
}

#[allow(unsafe_code)]
pub(crate) fn focus_window(window: i32) -> bool {
    let target = hwnd(window);
    // SAFETY: `IsWindow` accepts any handle value.
    if !unsafe { IsWindow(Some(target)) }.as_bool() {
        return false;
    }
    // SAFETY: `target` is a live top-level window; restoring a minimised window and asking
    // for the foreground take no pointers.
    unsafe {
        if IsIconic(target).as_bool() {
            let _ = ShowWindow(target, SW_RESTORE);
        }
        if is_foreground(target) || SetForegroundWindow(target).as_bool() {
            return true;
        }
    }
    // Foreground lock refused us: share the foreground thread's input state and retry.
    let _attached = attach_to_foreground_thread();
    // SAFETY: as above; the attachment is undone when `_attached` drops.
    unsafe {
        let _ = BringWindowToTop(target);
        SetForegroundWindow(target).as_bool() || is_foreground(target)
    }
}

pub(crate) fn wait_for_foreground(window: i32, timeout: Duration) -> bool {
    let target = hwnd(window);
    let deadline = Instant::now() + timeout;
    loop {
        if is_foreground(target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[allow(unsafe_code)]
fn key_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: reads one key's state; no pointers. The high bit means "down now".
    let state = unsafe { GetAsyncKeyState(i32::from(key.0)) };
    state < 0
}

pub(crate) fn wait_for_modifiers_released(timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .any(key_down)
        && Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn key(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: LAUNCH_INPUT_TAG,
            },
        },
    }
}

#[allow(unsafe_code)]
fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: `inputs` is a slice of fully initialised keyboard INPUTs and the size passed is
    // that of one INPUT, as the call requires.
    let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
    sent as usize == inputs.len()
}

pub(crate) fn send_paste() -> bool {
    let up = KEYEVENTF_KEYUP;
    let none = KEYBD_EVENT_FLAGS(0);
    send(&[
        key(VK_CONTROL, none),
        key(VK_V, none),
        key(VK_V, up),
        key(VK_CONTROL, up),
    ])
}

pub(crate) fn send_left_arrows(count: usize) -> bool {
    let mut ok = true;
    for _ in 0..count {
        ok &= send(&[
            key(VK_LEFT, KEYEVENTF_EXTENDEDKEY),
            key(VK_LEFT, KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP),
        ]);
        std::thread::sleep(Duration::from_millis(3));
    }
    ok
}
