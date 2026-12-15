//! Windows backend for [`crate::clipboard`]: a message-only window on its own thread that
//! receives `WM_CLIPBOARDUPDATE` (`AddClipboardFormatListener`), and a raw clipboard reader
//! (`OpenClipboard` / `EnumClipboardFormats` / `GetClipboardData` / `GlobalLock`).

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use windows::Win32::Foundation::{HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
};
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
    // The app that just wrote (screenshots, remote desktop, browsers) may hold the clipboard
    // briefly while finishing large image writes.
    const DELAYS_MS: &[u64] = &[10, 10, 15, 20, 25, 30, 40, 50, 75, 100, 100, 125];
    for (attempt, &delay) in DELAYS_MS.iter().enumerate() {
        // SAFETY: opens the clipboard for this thread without an owner window.
        if unsafe { OpenClipboard(None) }.is_ok() {
            return Some(OpenClipboardGuard);
        }
        if attempt + 1 < DELAYS_MS.len() {
            std::thread::sleep(Duration::from_millis(delay));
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

/// Copies `CF_BITMAP` (`HBITMAP`) out as an uncompressed 32-bit top-down `CF_DIB` buffer.
#[allow(unsafe_code)]
fn read_bitmap_as_dib(bitmap: HBITMAP, limit: usize) -> Option<Vec<u8>> {
    const MAX_DIM: i32 = 8_192;
    const MAX_PIXELS: u64 = 32_000_000;
    let mut info = BITMAP::default();
    // SAFETY: `bitmap` is owned by the open clipboard; `info` receives one `BITMAP` struct.
    let read = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        )
    };
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    if read == 0
        || w <= 0
        || h <= 0
        || w > MAX_DIM
        || h > MAX_DIM
        || u64::from(w as u32) * u64::from(h as u32) > MAX_PIXELS
    {
        return None;
    }
    let pixel_bytes = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    let total = 40usize.checked_add(pixel_bytes)?;
    if total > limit {
        return None;
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            biSizeImage: pixel_bytes as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut out = vec![0u8; total];
    out[0..4].copy_from_slice(&40u32.to_le_bytes());
    out[4..8].copy_from_slice(&w.to_le_bytes());
    out[8..12].copy_from_slice(&(-h).to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes());
    out[14..16].copy_from_slice(&32u16.to_le_bytes());
    out[16..20].copy_from_slice(&BI_RGB.0.to_le_bytes());
    out[20..24].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());
    // SAFETY: screen-compatible memory DC, deleted below.
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return None;
    }
    // SAFETY: `bitmap` is live while the clipboard is open and `out[40..]` is `w*h*4` bytes
    // matching the 32-bit top-down `header`.
    let rows = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(out[40..].as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: `dc` was created above and is not used afterwards.
    unsafe {
        let _ = DeleteDC(dc);
    }
    (rows != 0).then_some(out)
}

/// Copies one clipboard format (`CF_BITMAP` via GDI `GetDIBits`, or memory-backed `HGLOBAL`)
/// while the clipboard is open.
#[allow(unsafe_code)]
fn read_format(id: u32, limit: usize) -> Option<Vec<u8>> {
    // SAFETY: the clipboard is open on this thread. `CF_BITMAP` yields a GDI bitmap handle
    // owned by the clipboard; all other formats requested are `HGLOBAL` blocks whose locked
    // slice is copied before unlocking.
    unsafe {
        let handle = GetClipboardData(id).ok()?;
        if id == crate::clipboard::formats::CF_BITMAP {
            return read_bitmap_as_dib(HBITMAP(handle.0), limit);
        }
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
