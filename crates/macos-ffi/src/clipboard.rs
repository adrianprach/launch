//! The Windows clipboard for Launch's clipboard history: a change listener and a raw reader.
//!
//! Windows only; everywhere else [`listen`] and [`read`] return `None`. Parsing what was read
//! (text, DIB images, `CF_HDROP` file lists, the "don't record this" markers) is plain Rust in
//! `launch-clipboard`, so it is unit-tested on every platform.

/// One format on the clipboard: its number and its name (`CF_UNICODETEXT` style for the
/// predefined ones, the registered name for the rest, such as `PNG`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFormat {
    pub id: u32,
    pub name: String,
}

/// Predefined clipboard format numbers (`winuser.h`).
pub mod formats {
    pub const CF_BITMAP: u32 = 2;
    pub const CF_TIFF: u32 = 6;
    pub const CF_DIB: u32 = 8;
    pub const CF_UNICODETEXT: u32 = 13;
    pub const CF_HDROP: u32 = 15;
    pub const CF_DIBV5: u32 = 17;
}

/// Keeps the clipboard listener running; dropping it stops the listener thread and waits for it.
pub struct ClipboardListener {
    #[cfg(target_os = "windows")]
    _inner: crate::windows_clipboard::ListenerInner,
}

/// Calls `on_change` on a dedicated thread each time the clipboard's contents change, woken by
/// `WM_CLIPBOARDUPDATE` (`AddClipboardFormatListener` on a message-only window; no polling).
/// The contents present when it starts are not reported. `None` off Windows or if the window
/// can't be created.
#[allow(unused_variables)]
pub fn listen(on_change: impl FnMut() + Send + 'static) -> Option<ClipboardListener> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_clipboard::listen(Box::new(on_change))
            .map(|inner| ClipboardListener { _inner: inner })
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Opens the clipboard (retrying briefly while another app holds it), lists its formats and
/// hands `f` the list plus a reader: `read(format, byte_limit)` copies that format's bytes, or
/// gives `None` when it is missing, not memory-backed or larger than `byte_limit`. The
/// clipboard stays open only while `f` runs, so `f` should copy bytes and return. `None` off
/// Windows or if the clipboard can't be opened.
#[allow(unused_variables)]
pub fn read<T>(
    f: impl FnOnce(&[ClipboardFormat], &mut dyn FnMut(u32, usize) -> Option<Vec<u8>>) -> T,
) -> Option<T> {
    #[cfg(target_os = "windows")]
    {
        crate::windows_clipboard::read(f)
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// The clipboard's change counter (`GetClipboardSequenceNumber`); 0 off Windows.
pub fn sequence_number() -> u32 {
    #[cfg(target_os = "windows")]
    {
        crate::windows_clipboard::sequence_number()
    }
    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}

/// Whether some window has the clipboard open right now (a write in progress); `false` off
/// Windows.
pub fn is_open_elsewhere() -> bool {
    #[cfg(target_os = "windows")]
    {
        crate::windows_clipboard::is_open_elsewhere()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}
