use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use launch_core::ClipboardOpGuard;

use crate::{ClipboardCapture, ClipboardStore, now_unix_secs};

#[cfg(not(target_os = "linux"))]
const POLL_INTERVAL: Duration = Duration::from_millis(600);
const SUPPRESS_WINDOW: Duration = Duration::from_secs(3);

#[cfg(not(target_os = "linux"))]
#[derive(Default)]
struct WatcherControl {
    stop: std::sync::atomic::AtomicBool,
    lock: Mutex<()>,
    cvar: std::sync::Condvar,
}

#[derive(Default)]
struct SuppressSlot {
    recent: Mutex<Option<(String, Instant)>>,
}

impl SuppressSlot {
    fn suppress(&self, fingerprint: String) {
        if let Ok(mut guard) = self.recent.lock() {
            *guard = Some((fingerprint, Instant::now() + SUPPRESS_WINDOW));
        }
    }

    fn take_if_matches(&self, fingerprint: &str) -> bool {
        let Ok(mut guard) = self.recent.lock() else {
            return false;
        };
        let Some((fp, until)) = guard.as_ref() else {
            return false;
        };
        if Instant::now() > *until {
            *guard = None;
            return false;
        }
        if fp == fingerprint {
            *guard = None;
            return true;
        }
        false
    }
}

/// Demand-driven clipboard watcher: polls the macOS pasteboard, or follows Wayland selection
/// events on Linux (`wayland.rs`).
/// Stops completely when disabled in Settings and exits cleanly on Drop.
pub struct ClipboardWatcher {
    #[cfg(not(target_os = "linux"))]
    control: Option<Arc<WatcherControl>>,
    join: Option<JoinHandle<()>>,
    suppress: Arc<SuppressSlot>,
    suppressed_change: Arc<AtomicIsize>,
    #[cfg(target_os = "linux")]
    cancel: Option<wl_clipboard_rs::watch::CancelHandle>,
}

impl Default for ClipboardWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardWatcher {
    pub fn new() -> Self {
        Self {
            #[cfg(not(target_os = "linux"))]
            control: None,
            join: None,
            suppress: Arc::new(SuppressSlot::default()),
            suppressed_change: Arc::new(AtomicIsize::new(isize::MIN)),
            #[cfg(target_os = "linux")]
            cancel: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.join.is_some()
    }

    /// Suppresses ingest of `fingerprint` for a brief window so internal re-copies via
    /// async shell workers do not overwrite the original entry's source metadata.
    pub fn suppress_fingerprint(&self, fingerprint: &str) {
        self.suppress.suppress(fingerprint.to_owned());
    }

    /// Suppresses ingest for a specific pasteboard `changeCount` produced by an internal write.
    pub fn suppress_change_count(&self, change_count: isize) {
        self.suppressed_change
            .store(change_count, Ordering::Release);
    }

    pub fn start<F>(
        &mut self,
        store: Arc<Mutex<ClipboardStore>>,
        revision: Arc<AtomicU64>,
        on_change: F,
    ) where
        F: Fn() + Send + 'static,
    {
        if self.is_running() {
            return;
        }

        #[cfg(target_os = "linux")]
        {
            let suppress = Arc::clone(&self.suppress);
            let config_store = Arc::clone(&store);
            let skip_concealed = move || {
                config_store
                    .lock()
                    .map(|s| s.config().skip_concealed)
                    .unwrap_or(true)
            };
            let on_capture = move |capture: ClipboardCapture| {
                if !ClipboardOpGuard::is_suppressed() && ingest_capture(capture, &store, &suppress)
                {
                    revision.fetch_add(1, Ordering::AcqRel);
                    on_change();
                }
            };
            if let Some((cancel, join)) = crate::wayland::spawn(skip_concealed, on_capture) {
                self.cancel = Some(cancel);
                self.join = Some(join);
            }
        }
        #[cfg(not(target_os = "linux"))]
        self.start_polling(store, revision, on_change);
    }

    #[cfg(not(target_os = "linux"))]
    fn start_polling<F>(
        &mut self,
        store: Arc<Mutex<ClipboardStore>>,
        revision: Arc<AtomicU64>,
        on_change: F,
    ) where
        F: Fn() + Send + 'static,
    {
        let control = Arc::new(WatcherControl::default());
        let ctl = Arc::clone(&control);
        let suppress = Arc::clone(&self.suppress);
        let suppressed_change = Arc::clone(&self.suppressed_change);

        let Ok(handle) = std::thread::Builder::new()
            .name("launch-clipboard-watch".to_owned())
            .spawn(move || {
                let mut last_change = current_change_count();
                loop {
                    let guard = ctl.lock.lock().unwrap_or_else(|e| e.into_inner());
                    let _ = ctl.cvar.wait_timeout(guard, POLL_INTERVAL);
                    if ctl.stop.load(Ordering::Acquire) {
                        break;
                    }

                    let now_change = current_change_count();
                    if now_change == last_change {
                        continue;
                    }
                    last_change = now_change;

                    if suppressed_change.load(Ordering::Acquire) == now_change {
                        continue;
                    }
                    if ClipboardOpGuard::is_suppressed() {
                        continue;
                    }
                    let skip_concealed = store
                        .lock()
                        .map(|s| s.config().skip_concealed)
                        .unwrap_or(true);
                    let Some(capture) = read_pasteboard_capture(skip_concealed) else {
                        continue;
                    };

                    if ingest_capture(capture, &store, &suppress) {
                        revision.fetch_add(1, Ordering::AcqRel);
                        on_change();
                    }
                }
            })
        else {
            return;
        };

        self.control = Some(control);
        self.join = Some(handle);
    }

    pub fn stop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        #[cfg(not(target_os = "linux"))]
        if let Some(ctl) = self.control.take() {
            ctl.stop.store(true, Ordering::Release);
            ctl.cvar.notify_all();
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for ClipboardWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Saves `capture` unless Launch itself just wrote it (`suppress_fingerprint`); whether the
/// history changed.
fn ingest_capture(
    capture: ClipboardCapture,
    store: &Mutex<ClipboardStore>,
    suppress: &SuppressSlot,
) -> bool {
    let Ok(mut st) = store.lock() else {
        return false;
    };
    let preview_fp = preview_fingerprint(&capture);
    if preview_fp
        .as_deref()
        .is_some_and(|fp| suppress.take_if_matches(fp))
    {
        return false;
    }
    st.ingest(capture, now_unix_secs()).is_some()
}

fn preview_fingerprint(capture: &ClipboardCapture) -> Option<String> {
    if !capture.files.is_empty() {
        let joined = capture
            .files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return Some(blake3::hash(joined.as_bytes()).to_hex().to_string());
        }
    }
    if let Some(img) = &capture.image {
        return Some(blake3::hash(&img.bytes).to_hex().to_string());
    }
    capture
        .text
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| blake3::hash(s.as_bytes()).to_hex().to_string())
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::{Path, PathBuf};

    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSApplicationActivationOptions, NSBitmapImageRep, NSPasteboard, NSPasteboardItem,
        NSPasteboardWriting, NSRunningApplication, NSWorkspace,
    };
    use objc2_core_graphics::{
        CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGKeyCode,
    };
    use objc2_foundation::{NSArray, NSData, NSProcessInfo, NSString, NSURL};

    use crate::filter::has_concealed_marker;
    use crate::{CapturedImage, ClipboardCapture, ImageFormat};

    const KEY_V: CGKeyCode = 9;

    pub fn current_change_count() -> isize {
        autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
    }

    pub fn read_pasteboard_capture(skip_concealed: bool) -> Option<ClipboardCapture> {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let types: Vec<String> = pb
                .types()
                .map(|arr| {
                    (0..arr.count())
                        .map(|i| arr.objectAtIndex(i).to_string())
                        .collect()
                })
                .unwrap_or_default();

            if types.is_empty() || (skip_concealed && has_concealed_marker(&types)) {
                return None;
            }

            let (source_bundle_id, source_name) = NSWorkspace::sharedWorkspace()
                .frontmostApplication()
                .map(|app| {
                    (
                        app.bundleIdentifier().map(|s| s.to_string()),
                        app.localizedName().map(|s| s.to_string()),
                    )
                })
                .unwrap_or((None, None));

            let files = read_files(&pb);
            if !files.is_empty() {
                return Some(ClipboardCapture {
                    pasteboard_types: types,
                    text: None,
                    files,
                    image: None,
                    source_bundle_id,
                    source_name,
                });
            }

            let image = read_image(&pb);
            let text = if image.is_none() {
                pb.stringForType(&NSString::from_str("public.utf8-plain-text"))
                    .map(|s| s.to_string())
            } else {
                None
            };

            if image.is_none() && text.is_none() {
                return None;
            }

            Some(ClipboardCapture {
                pasteboard_types: types,
                text,
                files: Vec::new(),
                image,
                source_bundle_id,
                source_name,
            })
        })
    }

    fn read_files(pb: &NSPasteboard) -> Vec<PathBuf> {
        let Some(items) = pb.pasteboardItems() else {
            return Vec::new();
        };
        let ty = NSString::from_str("public.file-url");
        let mut out = Vec::new();
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            let Some(url_str) = item.stringForType(&ty) else {
                continue;
            };
            let Some(url) = NSURL::URLWithString(&url_str) else {
                continue;
            };
            if !url.isFileURL() {
                continue;
            }
            if let Some(path) = url.path() {
                let s = path.to_string();
                if !s.is_empty() {
                    out.push(PathBuf::from(s));
                }
            }
        }
        out
    }

    fn read_image(pb: &NSPasteboard) -> Option<CapturedImage> {
        let candidates = [
            ("com.compuserve.gif", ImageFormat::Gif),
            ("public.png", ImageFormat::Png),
            ("public.jpeg", ImageFormat::Jpeg),
            ("org.webmproject.webp", ImageFormat::Webp),
            ("public.tiff", ImageFormat::Tiff),
        ];
        for (uti, format) in candidates {
            if let Some(data) = pb.dataForType(&NSString::from_str(uti)) {
                let bytes = data.to_vec();
                if !bytes.is_empty() {
                    return Some(CapturedImage { bytes, format });
                }
            }
        }
        None
    }

    pub fn write_text_to_pasteboard(text: &str) -> bool {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let item = NSPasteboardItem::new();
            if !item.setString_forType(
                &NSString::from_str(text),
                &NSString::from_str("public.utf8-plain-text"),
            ) {
                return false;
            }
            pb.clearContents();
            let proto: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(item);
            let array = NSArray::from_retained_slice(&[proto]);
            pb.writeObjects(&array)
        })
    }

    pub fn write_files_to_pasteboard(paths: &[PathBuf], fallback_text: &str) -> bool {
        if paths.is_empty() {
            return !fallback_text.is_empty() && write_text_to_pasteboard(fallback_text);
        }
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let mut objects: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> =
                Vec::with_capacity(paths.len());
            for path in paths {
                let Some(path_str) = path.to_str() else {
                    continue;
                };
                let Some(url_str) =
                    NSURL::fileURLWithPath(&NSString::from_str(path_str)).absoluteString()
                else {
                    continue;
                };
                let item = NSPasteboardItem::new();
                if !item.setString_forType(&url_str, &NSString::from_str("public.file-url")) {
                    continue;
                }
                if objects.is_empty() && !fallback_text.is_empty() {
                    let _ = item.setString_forType(
                        &NSString::from_str(fallback_text),
                        &NSString::from_str("public.utf8-plain-text"),
                    );
                }
                objects.push(ProtocolObject::from_retained(item));
            }
            if objects.is_empty() {
                return false;
            }
            pb.clearContents();
            let array = NSArray::from_retained_slice(&objects);
            pb.writeObjects(&array)
        })
    }

    pub fn write_png_to_pasteboard(png_bytes: &[u8]) -> bool {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let item = NSPasteboardItem::new();
            let ns_data = NSData::with_bytes(png_bytes);
            if !item.setData_forType(&ns_data, &NSString::from_str("public.png")) {
                return false;
            }
            if let Some(rep) = NSBitmapImageRep::imageRepWithData(&ns_data)
                && let Some(tiff) = rep.TIFFRepresentation()
            {
                let _ = item.setData_forType(&tiff, &NSString::from_str("public.tiff"));
            }
            pb.clearContents();
            let proto: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(item);
            let array = NSArray::from_retained_slice(&[proto]);
            pb.writeObjects(&array)
        })
    }

    fn frontmost_external_app_pid() -> Option<i32> {
        autoreleasepool(|_| {
            let own_pid = NSRunningApplication::currentApplication().processIdentifier();
            let front = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            if front.isTerminated() {
                return None;
            }
            let pid = front.processIdentifier();
            (pid != own_pid).then_some(pid)
        })
    }

    fn activate_options() -> NSApplicationActivationOptions {
        if NSProcessInfo::processInfo()
            .operatingSystemVersion()
            .majorVersion
            >= 14
        {
            NSApplicationActivationOptions::empty()
        } else {
            #[allow(deprecated)]
            NSApplicationActivationOptions::ActivateIgnoringOtherApps
        }
    }

    fn activate_app_and_wait(target_pid: Option<i32>) {
        // Give Rune's Host::close() and on_close focus release a moment to order out the
        // floating panel and deactivate Launch's panels first.
        std::thread::sleep(std::time::Duration::from_millis(40));

        let (self_active, cur_front) = autoreleasepool(|_| {
            (
                NSRunningApplication::currentApplication().isActive(),
                frontmost_external_app_pid(),
            )
        });

        if self_active || (target_pid.is_some() && cur_front != target_pid) {
            let wait_pid = autoreleasepool(|_| {
                let mut wait_pid = None;
                if let Some(pid) = target_pid
                    && let Some(app) =
                        NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                    && !app.isTerminated()
                    && app.activateWithOptions(activate_options())
                {
                    wait_pid = Some(pid);
                }
                wait_pid
            });

            for _ in 0..15 {
                let ready = autoreleasepool(|_| {
                    !NSRunningApplication::currentApplication().isActive()
                        && (wait_pid.is_none() || frontmost_external_app_pid() == wait_pid)
                });
                if ready {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        } else {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    pub fn write_gif_to_pasteboard(
        file_path: &Path,
        gif_bytes: &[u8],
        png_fallback: Option<&[u8]>,
    ) -> bool {
        autoreleasepool(|_| {
            let pb = NSPasteboard::generalPasteboard();
            let item = NSPasteboardItem::new();
            let gif_ok = item.setData_forType(
                &NSData::with_bytes(gif_bytes),
                &NSString::from_str("com.compuserve.gif"),
            );
            if !gif_ok {
                return false;
            }
            if let Some(path_str) = file_path.to_str()
                && let Some(url_str) =
                    NSURL::fileURLWithPath(&NSString::from_str(path_str)).absoluteString()
            {
                let _ = item.setString_forType(&url_str, &NSString::from_str("public.file-url"));
            }
            if let Some(png) = png_fallback {
                let _ = item
                    .setData_forType(&NSData::with_bytes(png), &NSString::from_str("public.png"));
            }
            pb.clearContents();
            let proto: Retained<ProtocolObject<dyn NSPasteboardWriting>> =
                ProtocolObject::from_retained(item);
            let array = NSArray::from_retained_slice(&[proto]);
            pb.writeObjects(&array)
        })
    }

    pub fn post_cmd_v_delayed(target_pid: Option<i32>) {
        let _ = std::thread::Builder::new()
            .name("launch-paste-cmdv".to_owned())
            .spawn(move || {
                activate_app_and_wait(target_pid);
                let Some(source) = CGEventSource::new(CGEventSourceStateID::Private) else {
                    return;
                };
                if let Some(down) = CGEvent::new_keyboard_event(Some(&source), KEY_V, true) {
                    CGEvent::set_flags(Some(&down), CGEventFlags::MaskCommand);
                    CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&down));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                if let Some(up) = CGEvent::new_keyboard_event(Some(&source), KEY_V, false) {
                    CGEvent::set_flags(Some(&up), CGEventFlags::MaskCommand);
                    CGEvent::post(CGEventTapLocation::SessionEventTap, Some(&up));
                }
            });
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::path::{Path, PathBuf};

    pub fn current_change_count() -> isize {
        0
    }

    #[cfg(not(target_os = "linux"))]
    pub fn read_pasteboard_capture(_skip_concealed: bool) -> Option<crate::ClipboardCapture> {
        None
    }

    pub fn write_text_to_pasteboard(_text: &str) -> bool {
        false
    }

    pub fn write_files_to_pasteboard(_paths: &[PathBuf], _fallback_text: &str) -> bool {
        false
    }

    pub fn write_png_to_pasteboard(_png_bytes: &[u8]) -> bool {
        false
    }

    pub fn write_gif_to_pasteboard(
        _file_path: &Path,
        _gif_bytes: &[u8],
        _png_fallback: Option<&[u8]>,
    ) -> bool {
        false
    }

    pub fn post_cmd_v_delayed(_target_pid: Option<i32>) {}
}

pub use imp::{
    current_change_count, post_cmd_v_delayed, write_files_to_pasteboard, write_gif_to_pasteboard,
    write_png_to_pasteboard, write_text_to_pasteboard,
};

#[cfg(not(target_os = "linux"))]
fn read_pasteboard_capture(skip_concealed: bool) -> Option<ClipboardCapture> {
    imp::read_pasteboard_capture(skip_concealed)
}
