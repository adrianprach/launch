//! Clipboard history on Linux/Wayland: watches the regular selection through the compositor's
//! data-control protocol (`ext-data-control-v1` or `wlr-data-control`, via `wl-clipboard-rs`),
//! so copies are seen without Launch having keyboard focus. One Wayland connection on its own
//! thread, woken by the compositor (no polling); data arrives over a pipe from the copying app.
//! No child processes, no `unsafe`.

use std::io::Read;
use std::path::PathBuf;
use std::thread::JoinHandle;

use wl_clipboard_rs::paste::Seat;
use wl_clipboard_rs::watch::{CancelHandle, ClipboardEvent, ClipboardType, Watcher};

use crate::filter::has_concealed_marker;
use crate::{CapturedImage, ClipboardCapture, ImageFormat, MAX_IMAGE_BYTES, MAX_TEXT_LENGTH};

/// Text mime types in preference order (Wayland names first, then the X11 ones XWayland apps offer).
const TEXT_TYPES: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];

/// Image mime types in the same order the macOS reader prefers.
const IMAGE_TYPES: &[(&str, ImageFormat)] = &[
    ("image/gif", ImageFormat::Gif),
    ("image/png", ImageFormat::Png),
    ("image/jpeg", ImageFormat::Jpeg),
    ("image/webp", ImageFormat::Webp),
    ("image/tiff", ImageFormat::Tiff),
];

/// Whether this session's compositor offers clipboard access to Launch (a data-control
/// protocol); asked once over a short-lived connection, then remembered.
pub fn history_supported() -> bool {
    *SUPPORTED.get_or_init(|| {
        std::env::var_os("WAYLAND_DISPLAY").is_some()
            && Watcher::new(ClipboardType::Regular, Seat::Unspecified).is_ok()
    })
}

/// Whether the compositor offers data-control. Set by the first `spawn` (so asking later opens
/// no extra Wayland connection) or by `history_supported` itself.
static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Starts the watcher thread. `skip_concealed` is asked on each change; `on_capture` gets each
/// new selection (the selection present at start is skipped, as on macOS). `None` when there is
/// no Wayland session or the compositor has no data-control protocol.
pub(crate) fn spawn(
    skip_concealed: impl Fn() -> bool + Send + 'static,
    on_capture: impl Fn(ClipboardCapture) + Send + 'static,
) -> Option<(CancelHandle, JoinHandle<()>)> {
    std::env::var_os("WAYLAND_DISPLAY")?;
    let mut watcher = match Watcher::new(ClipboardType::Regular, Seat::Unspecified) {
        Ok(w) => {
            let _ = SUPPORTED.set(true);
            w
        }
        Err(err) => {
            let _ = SUPPORTED.set(false);
            eprintln!("launch: clipboard history unavailable: {err}");
            return None;
        }
    };
    let cancel = watcher.cancel_handle();
    let join = std::thread::Builder::new()
        .name("launch-clipboard-watch".to_owned())
        .spawn(move || {
            let mut initial = true;
            loop {
                let event = match watcher.next_event() {
                    Ok(Some(event)) => event,
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("launch: clipboard watcher stopped: {err}");
                        break;
                    }
                };
                if std::mem::take(&mut initial) {
                    continue;
                }
                let ClipboardEvent::Changed {
                    mime_types,
                    mut offer,
                    ..
                } = event
                else {
                    continue;
                };
                // Launch's own copies are dropped anyway; don't pipe them back first.
                if launch_core::ClipboardOpGuard::is_suppressed()
                    || mime_types.is_empty()
                    || (skip_concealed() && has_concealed_marker(&mime_types))
                {
                    continue;
                }
                let mut read = |mime: &str, limit: usize| -> Option<Vec<u8>> {
                    let pipe = offer.receive(mime).ok()?;
                    let mut bytes = Vec::new();
                    pipe.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
                    (bytes.len() <= limit).then_some(bytes)
                };
                if let Some(capture) = capture_from(&mime_types, &mut read) {
                    on_capture(capture);
                }
            }
        })
        .ok()?;
    Some((cancel, join))
}

/// Builds a capture from the offered types, reading through `read(mime, byte_limit)`: files
/// first, then an image, then text (as the macOS reader does).
fn capture_from(
    mime_types: &[String],
    read: &mut dyn FnMut(&str, usize) -> Option<Vec<u8>>,
) -> Option<ClipboardCapture> {
    let offered = |ty: &str| mime_types.iter().any(|m| m == ty);
    let base = ClipboardCapture {
        pasteboard_types: mime_types.to_vec(),
        ..ClipboardCapture::default()
    };

    if offered("text/uri-list")
        && let Some(bytes) = read("text/uri-list", 1024 * 1024)
    {
        let files = file_paths_from_uri_list(&String::from_utf8_lossy(&bytes));
        if !files.is_empty() {
            return Some(ClipboardCapture { files, ..base });
        }
    }

    for (mime, format) in IMAGE_TYPES {
        if offered(mime)
            && let Some(bytes) = read(mime, MAX_IMAGE_BYTES)
            && !bytes.is_empty()
        {
            return Some(ClipboardCapture {
                image: Some(CapturedImage {
                    bytes,
                    format: *format,
                }),
                ..base
            });
        }
    }

    let text_type = TEXT_TYPES.iter().find(|ty| offered(ty))?;
    // UTF-8 is at most 4 bytes a char; the store trims to MAX_TEXT_LENGTH chars.
    let bytes = read(text_type, MAX_TEXT_LENGTH * 4)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.is_empty() {
        return None;
    }
    Some(ClipboardCapture {
        text: Some(text),
        ..base
    })
}

/// Local file paths from a `text/uri-list` (RFC 2483): `file://` URIs, `#` comments skipped.
fn file_paths_from_uri_list(list: &str) -> Vec<PathBuf> {
    list.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| {
            let rest = uri.strip_prefix("file://")?;
            let path = rest.strip_prefix("localhost").unwrap_or(rest);
            path.starts_with('/')
                .then(|| PathBuf::from(percent_decode(path)))
        })
        .collect()
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = s.get(i + 1..i + 3)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn uri_list_gives_decoded_local_paths() {
        let list = "# copied\r\nfile:///home/dev/My%20Notes.txt\r\nfile://localhost/tmp/a\r\nhttps://x.dev/\r\n";
        assert_eq!(
            file_paths_from_uri_list(list),
            vec![
                PathBuf::from("/home/dev/My Notes.txt"),
                PathBuf::from("/tmp/a")
            ]
        );
    }

    #[test]
    fn prefers_files_then_image_then_text() {
        let offered = types(&["text/plain", "image/png", "text/uri-list"]);
        let mut read = |mime: &str, _: usize| -> Option<Vec<u8>> {
            Some(match mime {
                "text/uri-list" => b"file:///tmp/x.png\n".to_vec(),
                "image/png" => vec![1, 2, 3],
                _ => b"hello".to_vec(),
            })
        };
        let cap = capture_from(&offered, &mut read).unwrap();
        assert_eq!(cap.files, vec![PathBuf::from("/tmp/x.png")]);

        let offered = types(&["text/plain", "image/png"]);
        let cap = capture_from(&offered, &mut read).unwrap();
        assert_eq!(cap.image.unwrap().format, ImageFormat::Png);

        let offered = types(&["UTF8_STRING", "text/plain;charset=utf-8"]);
        let mut seen = String::new();
        let mut read_text = |mime: &str, _: usize| -> Option<Vec<u8>> {
            seen = mime.to_owned();
            Some(b"hello".to_vec())
        };
        let cap = capture_from(&offered, &mut read_text).unwrap();
        assert_eq!(cap.text.as_deref(), Some("hello"));
        assert_eq!(seen, "text/plain;charset=utf-8");
    }

    #[test]
    fn nothing_readable_gives_none() {
        let offered = types(&["application/x-thing"]);
        assert!(capture_from(&offered, &mut |_: &str, _: usize| None).is_none());
    }
}
