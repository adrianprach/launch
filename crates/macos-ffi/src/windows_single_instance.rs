//! Windows single-instance guard and IPC handoff over a named mutex and message-only window.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FindWindowExW, GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_DESTROY,
    WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::single_instance::InstanceCommand;
use crate::windows_logic::instance_key;

const CLASS_NAME: PCWSTR = w!("LaunchSingleInstance");
const IPC_CMD_MSG: u32 = WM_APP + 1;

type CommandHandler = Box<dyn Fn(InstanceCommand) + Send>;

thread_local! {
    static ON_COMMAND: RefCell<Option<CommandHandler>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(crate) struct MutexHandle(isize);

impl Drop for MutexHandle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `self.0` was returned by `CreateMutexW` and is closed once here.
        unsafe {
            let _ = CloseHandle(HANDLE(self.0 as *mut c_void));
        }
    }
}

pub(crate) struct ListenerInner {
    hwnd: isize,
    join: Option<JoinHandle<()>>,
    _mutex: MutexHandle,
}

impl Drop for ListenerInner {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: posting `WM_CLOSE` to our own message-only window tears it down cleanly.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(self.hwnd as *mut c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        IPC_CMD_MSG => {
            if let Some(cmd) = InstanceCommand::from_usize(wparam.0) {
                ON_COMMAND.with(|cell| {
                    if let Some(handler) = cell.borrow().as_ref() {
                        let _ =
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(cmd)));
                    }
                });
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: `hwnd` is this thread's own message-only window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: exits this thread's `GetMessageW` loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: standard default window handling for all other messages.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(unsafe_code)]
fn create_ipc_window(window_title: &[u16]) -> Option<HWND> {
    // SAFETY: `GetModuleHandleW(None)` borrows the current module handle; `CLASS_NAME` is static
    // wide text and `window_title` is NUL-terminated and outlives `CreateWindowExW`.
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&class);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            PCWSTR(window_title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
        .ok()
    }
}

#[allow(unsafe_code)]
fn notify_existing(window_title: &[u16], command: InstanceCommand) {
    // Retry briefly in case the primary instance acquired the mutex just before creating its IPC window.
    for attempt in 0..8 {
        // SAFETY: `HWND_MESSAGE` is a valid parent sentinel and `CLASS_NAME` / `window_title` are NUL-terminated.
        let found = unsafe {
            FindWindowExW(
                Some(HWND_MESSAGE),
                None,
                CLASS_NAME,
                PCWSTR(window_title.as_ptr()),
            )
        };
        if let Ok(hwnd) = found
            && !hwnd.is_invalid()
        {
            let mut pid = 0u32;
            // SAFETY: `pid` is a valid writable u32; `hwnd` was just found.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            if pid != 0 {
                // SAFETY: grants the existing instance permission to take foreground when showing.
                let _ = unsafe { AllowSetForegroundWindow(pid) };
            }
            // SAFETY: asynchronous message post to existing instance's message window.
            let _ = unsafe {
                PostMessageW(Some(hwnd), IPC_CMD_MSG, WPARAM(command as usize), LPARAM(0))
            };
            return;
        }
        if attempt < 7 {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub(crate) struct LockInner {
    window_title: String,
    mutex: MutexHandle,
}

#[allow(unsafe_code)]
pub(crate) fn try_acquire_or_notify(
    data_dir: &Path,
    command: InstanceCommand,
) -> Option<LockInner> {
    let key = instance_key(data_dir);
    let mutex_name = wide(&format!("Local\\LaunchInstance-{key}"));
    let window_title = format!("LaunchInstance-{key}");
    // SAFETY: `mutex_name` is a NUL-terminated UTF-16 string; no security attributes passed.
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }.ok()?;
    // SAFETY: reads thread-local last error immediately after `CreateMutexW`.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Close duplicate handle cleanly before signaling the primary instance.
        drop(MutexHandle(handle.0 as isize));
        notify_existing(&wide(&window_title), command);
        return None;
    }
    Some(LockInner {
        window_title,
        mutex: MutexHandle(handle.0 as isize),
    })
}

#[allow(unsafe_code)]
pub(crate) fn listen(
    lock: LockInner,
    on_command: impl Fn(InstanceCommand) + Send + 'static,
) -> Option<ListenerInner> {
    let title = wide(&lock.window_title);
    let (ready_tx, ready_rx) = mpsc::channel::<Option<isize>>();
    let join = std::thread::Builder::new()
        .name("launch-instance-ipc".to_owned())
        .spawn(move || {
            ON_COMMAND.with(|cell| *cell.borrow_mut() = Some(Box::new(on_command)));
            let Some(hwnd) = create_ipc_window(&title) else {
                let _ = ready_tx.send(None);
                ON_COMMAND.with(|cell| cell.borrow_mut().take());
                return;
            };
            let _ = ready_tx.send(Some(hwnd.0 as isize));
            let mut msg = MSG::default();
            // SAFETY: standard message loop for this thread's hidden window; exits on `WM_QUIT` or error.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
            ON_COMMAND.with(|cell| cell.borrow_mut().take());
        })
        .ok()?;

    match ready_rx.recv() {
        Ok(Some(hwnd)) => Some(ListenerInner {
            hwnd,
            join: Some(join),
            _mutex: lock.mutex,
        }),
        _ => {
            let _ = join.join();
            None
        }
    }
}
