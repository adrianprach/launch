//! Windows backend for [`crate::clipboard`]: a message-only window on its own thread that
//! receives `WM_CLIPBOARDUPDATE` (`AddClipboardFormatListener`), and a raw clipboard reader
//! (`OpenClipboard` / `EnumClipboardFormats` / `GetClipboardData` / `GlobalLock`).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, CloseClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, GetOpenClipboardWindow, OpenClipboard,
    RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use crate::clipboard::ClipboardFormat;

const CLASS_NAME: PCWSTR = w!("LaunchClipboardListener");
/// Enough for any real clipboard; a runaway list is cut off here.
const MAX_FORMATS: usize = 256;

type Callback = Box<dyn FnMut() + Send>;

thread_local! {
    /// The listener thread's callback; the window procedure runs on that same thread.
    static ON_CHANGE: RefCell<Option<Callback>> = const { RefCell::new(None) };
    /// A change that arrived while the callback was already running (re-entrant dispatch).
    static PENDING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct ListenerInner {
    /// The message-only window, as an integer so the guard is `Send`.
    hwnd: isize,
    join: Option<JoinHandle<()>>,
}

impl Drop for ListenerInner {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: posting to a window handle is safe even if the window is already gone (the
        // call then fails); `WM_CLOSE` makes the listener thread remove the listener, destroy
        // its window and leave its message loop.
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

fn run_callback() {
    loop {
        let ran = ON_CHANGE.with(|cell| match cell.try_borrow_mut() {
            Ok(mut slot) => {
                if let Some(f) = slot.as_mut() {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
                }
                true
            }
            Err(_) => {
                PENDING.with(|p| p.set(true));
                false
            }
        });
        if !ran || !PENDING.with(Cell::take) {
            break;
        }
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_CLIPBOARDUPDATE => {
            run_callback();
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: `hwnd` is this thread's own listener window, passed in by Windows.
            unsafe {
                let _ = RemoveClipboardFormatListener(hwnd);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends this thread's message loop; takes no pointers.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the default procedure for every other message, with Windows' own arguments.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Registers the window class (once per process; a second registration just fails) and
/// creates the message-only listener window on the calling thread.
#[allow(unsafe_code)]
fn create_listener_window() -> Option<HWND> {
    // SAFETY: `GetModuleHandleW(None)` returns this executable's handle without a reference
    // count. The class struct lives across the call; `CLASS_NAME` is a static wide string.
    // `CreateWindowExW` with `HWND_MESSAGE` makes a hidden message-only window owned by this
    // thread; `AddClipboardFormatListener` only takes that handle.
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        let _ = RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("Launch clipboard listener"),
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
        .ok()?;
        if AddClipboardFormatListener(hwnd).is_err() {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        Some(hwnd)
    }
}

#[allow(unsafe_code)]
pub(crate) fn listen(on_change: Callback) -> Option<ListenerInner> {
    let (ready_tx, ready_rx) = mpsc::channel::<Option<isize>>();
    let join = std::thread::Builder::new()
        .name("launch-clipboard-listen".to_owned())
        .spawn(move || {
            ON_CHANGE.with(|cell| *cell.borrow_mut() = Some(on_change));
            let Some(hwnd) = create_listener_window() else {
                let _ = ready_tx.send(None);
                return;
            };
            let _ = ready_tx.send(Some(hwnd.0 as isize));
            let mut msg = MSG::default();
            // SAFETY: a standard message loop for this thread's windows; `msg` outlives each
            // call. `GetMessageW` returns 0 on WM_QUIT and -1 on error, both end the loop.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
            }
            ON_CHANGE.with(|cell| cell.borrow_mut().take());
        })
        .ok()?;
    match ready_rx.recv() {
        Ok(Some(hwnd)) => Some(ListenerInner {
            hwnd,
            join: Some(join),
        }),
        _ => {
            let _ = join.join();
            None
        }
    }
}

/// Closes the clipboard when dropped.
struct OpenClipboardGuard;

impl Drop for OpenClipboardGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: only built after `OpenClipboard` succeeded on this thread.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

#[allow(unsafe_code)]
fn open_clipboard() -> Option<OpenClipboardGuard> {
    // The app that just wrote may still hold the clipboard for a moment.
    for attempt in 0..10 {
        // SAFETY: opens the clipboard for this thread without an owner window.
        if unsafe { OpenClipboard(None) }.is_ok() {
            return Some(OpenClipboardGuard);
        }
        if attempt < 9 {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    None
}

fn predefined_name(id: u32) -> Option<&'static str> {
    Some(match id {
        1 => "CF_TEXT",
        2 => "CF_BITMAP",
        3 => "CF_METAFILEPICT",
        4 => "CF_SYLK",
        5 => "CF_DIF",
        6 => "CF_TIFF",
        7 => "CF_OEMTEXT",
        8 => "CF_DIB",
        9 => "CF_PALETTE",
        10 => "CF_PENDATA",
        11 => "CF_RIFF",
        12 => "CF_WAVE",
        13 => "CF_UNICODETEXT",
        14 => "CF_ENHMETAFILE",
        15 => "CF_HDROP",
        16 => "CF_LOCALE",
        17 => "CF_DIBV5",
        _ => return None,
    })
}

#[allow(unsafe_code)]
fn format_name(id: u32) -> String {
    if let Some(name) = predefined_name(id) {
        return name.to_owned();
    }
    let mut buf = [0u16; 256];
    // SAFETY: `buf` is a writable buffer whose length the wrapper passes along; the return
    // value is the number of characters written (0 when the format has no name).
    let len = unsafe { GetClipboardFormatNameW(id, &mut buf) };
    let len = usize::try_from(len).unwrap_or(0).min(buf.len());
    if len == 0 {
        format!("#{id}")
    } else {
        String::from_utf16_lossy(&buf[..len])
    }
}

#[allow(unsafe_code)]
fn list_formats() -> Vec<ClipboardFormat> {
    let mut out = Vec::new();
    let mut id = 0;
    while out.len() < MAX_FORMATS {
        // SAFETY: the clipboard is open on this thread (caller holds the guard).
        id = unsafe { EnumClipboardFormats(id) };
        if id == 0 {
            break;
        }
        out.push(ClipboardFormat {
            id,
            name: format_name(id),
        });
    }
    out
}

/// Copies one memory-backed format (`HGLOBAL`) while the clipboard is open.
#[allow(unsafe_code)]
fn read_format(id: u32, limit: usize) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open on this thread. Every format Launch asks for is stored
    // as an `HGLOBAL`; for anything else `GlobalSize` reports 0 and nothing is read. The
    // block stays locked while its `size` bytes are copied out, then is unlocked; the
    // clipboard keeps ownership of the handle.
    unsafe {
        let handle = GetClipboardData(id).ok()?;
        let global = HGLOBAL(handle.0);
        let size = GlobalSize(global);
        if size == 0 || size > limit {
            return None;
        }
        let ptr = GlobalLock(global).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
        let _ = GlobalUnlock(global);
        Some(bytes)
    }
}

pub(crate) fn read<T>(
    f: impl FnOnce(&[ClipboardFormat], &mut dyn FnMut(u32, usize) -> Option<Vec<u8>>) -> T,
) -> Option<T> {
    let _open = open_clipboard()?;
    let formats = list_formats();
    let mut reader = |id: u32, limit: usize| read_format(id, limit);
    Some(f(&formats, &mut reader))
}

#[allow(unsafe_code)]
pub(crate) fn sequence_number() -> u32 {
    // SAFETY: takes no arguments and only reads a counter.
    unsafe { GetClipboardSequenceNumber() }
}

#[allow(unsafe_code)]
pub(crate) fn is_open_elsewhere() -> bool {
    // SAFETY: takes no arguments; an error means no window has the clipboard open.
    unsafe { GetOpenClipboardWindow() }.is_ok()
}
