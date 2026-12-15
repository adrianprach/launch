//! Windows shell backend: the `shell:AppsFolder` app list, shell item icons, opening files and
//! links (`ShellExecuteExW`) and starting packaged apps (`IApplicationActivationManager`).
//!
//! Shell COM objects want a single-threaded apartment, and the thread that calls the public API
//! may not have one (or may be Rune's UI thread, whose apartment Launch must not choose). So
//! every call runs on one of two long-lived worker threads that initialise COM as STA once: one
//! for icons (many small requests while the list scrolls) and one for everything else, so an
//! icon backlog never delays a launch. The shell starts apps itself; Launch starts no process.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, BHID_EnumItems, FOLDERID_AppsFolder,
    IApplicationActivationManager, IEnumShellItems, IShellItem, IShellItemImageFactory,
    KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHCreateItemFromParsingName,
    SHELLEXECUTEINFOW, SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, SIIGBF_ICONONLY, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::{AppsFolderEntry, ShellIcon};

type Job = Box<dyn FnOnce() + Send>;

static SHELL_WORKER: OnceLock<Option<Sender<Job>>> = OnceLock::new();
static ICON_WORKER: OnceLock<Option<Sender<Job>>> = OnceLock::new();

/// The sender of a worker thread with an STA apartment, started on first use.
fn worker(
    slot: &'static OnceLock<Option<Sender<Job>>>,
    name: &str,
) -> Option<&'static Sender<Job>> {
    slot.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                init_sta();
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .ok()
            .map(|_| tx)
    })
    .as_ref()
}

#[allow(unsafe_code)]
fn init_sta() {
    // SAFETY: called once at the start of a thread this module owns, before any COM use on it;
    // the apartment lives as long as the thread (never uninitialised, as the thread never ends).
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
}

/// Runs `f` on the shell worker and waits up to `timeout` for its result.
fn run_on_shell<R: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> R + Send + 'static,
) -> Option<R> {
    let (tx, rx) = mpsc::channel();
    worker(&SHELL_WORKER, "launch-shell")?
        .send(Box::new(move || {
            let _ = tx.send(f());
        }))
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Every app in the Start menu's "All apps" list (`shell:AppsFolder`): Store/UWP apps by their
/// AppUserModelID and desktop apps by their parsing name. Empty when the shell can't list them.
pub(crate) fn apps_folder_entries() -> Vec<AppsFolderEntry> {
    run_on_shell(Duration::from_secs(10), || {
        enumerate_apps_folder().unwrap_or_default()
    })
    .unwrap_or_default()
}

#[allow(unsafe_code)]
fn enumerate_apps_folder() -> windows::core::Result<Vec<AppsFolderEntry>> {
    // SAFETY: COM is initialised on this (worker) thread; the GUID is a static known-folder ID
    // and the default token (None) means the current user.
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)? };
    // SAFETY: `folder` is a live shell item; BHID_EnumItems asks for its child enumerator.
    let items: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems)? };
    let mut out = Vec::new();
    loop {
        let mut slot: [Option<IShellItem>; 1] = [None];
        let mut fetched = 0u32;
        // SAFETY: `slot` holds room for exactly the one item requested and `fetched` is a
        // writable u32; the enumerator hands over ownership of any item it returns.
        let next = unsafe { items.Next(&mut slot, Some(&mut fetched)) };
        if next.is_err() || fetched == 0 {
            break;
        }
        let Some(item) = slot[0].take() else { break };
        let (Some(name), Some(parsing_name)) = (
            display_name(&item, SIGDN_NORMALDISPLAY),
            display_name(&item, SIGDN_PARENTRELATIVEPARSING),
        ) else {
            continue;
        };
        out.push(AppsFolderEntry { name, parsing_name });
    }
    Ok(out)
}

#[allow(unsafe_code)]
fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: `item` is a live shell item; the returned string is CoTaskMemAlloc'd and ours.
    let raw = unsafe { item.GetDisplayName(kind) }.ok()?;
    if raw.is_null() {
        return None;
    }
    // SAFETY: `raw` is a non-null, NUL-terminated UTF-16 string from GetDisplayName.
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: `raw` was allocated by the shell with CoTaskMemAlloc and is not used afterwards.
    unsafe { CoTaskMemFree(Some(raw.0 as *const _)) };
    text.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

/// Queues an icon request on the icon worker; `on_done` runs there with the result.
pub(crate) fn request_shell_icon(
    item: PathBuf,
    px: u32,
    on_done: impl FnOnce(Option<ShellIcon>) + Send + 'static,
) -> bool {
    let Some(tx) = worker(&ICON_WORKER, "launch-shell-icons") else {
        return false;
    };
    tx.send(Box::new(move || on_done(shell_icon(item.as_os_str(), px))))
        .is_ok()
}

/// The shell's icon for a file, shortcut or parsing name (`shell:AppsFolder\<AUMID>`), as
/// straight-alpha RGBA rows, top row first.
#[allow(unsafe_code)]
fn shell_icon(item: &OsStr, px: u32) -> Option<ShellIcon> {
    let side = px.clamp(16, 256) as i32;
    let name = wide(item);
    // SAFETY: `name` is NUL-terminated and outlives the call; no bind context is passed.
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.ok()?;
    // SAFETY: `factory` is live; ICONONLY never starts a thumbnail extractor, and the returned
    // bitmap is ours to delete.
    let bitmap = unsafe {
        factory.GetImage(
            SIZE { cx: side, cy: side },
            // Scaled to `side` (no BIGGERSIZEOK: a 256 px jumbo icon is 256 KB to keep).
            SIIGBF_ICONONLY,
        )
    }
    .ok()?;
    let pixels = bitmap_rgba(bitmap);
    // SAFETY: `bitmap` came from GetImage above, is owned by this function and not used again.
    unsafe {
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
    }
    pixels
}

/// Reads a 32-bit shell bitmap as straight-alpha RGBA (the shell hands out premultiplied BGRA).
#[allow(unsafe_code)]
fn bitmap_rgba(bitmap: HBITMAP) -> Option<ShellIcon> {
    let mut info = BITMAP::default();
    // SAFETY: `bitmap` is a live HBITMAP and `info` has room for exactly one BITMAP.
    let read = unsafe {
        GetObjectW(
            HGDIOBJ(bitmap.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        )
    };
    let (w, h) = (info.bmWidth, info.bmHeight.abs());
    if read == 0 || w <= 0 || h <= 0 || w > 1024 || h > 1024 {
        return None;
    }
    let mut header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // negative: rows top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: a null DC asks for a memory DC compatible with the screen, deleted below.
    let dc = unsafe { CreateCompatibleDC(None) };
    // SAFETY: `bitmap` is live and `w`×`h`; `pixels` holds `w * h * 4` writable bytes, which is
    // what a 32-bpp top-down `header` of that size asks for.
    let rows = unsafe {
        GetDIBits(
            dc,
            bitmap,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        )
    };
    // SAFETY: `dc` came from CreateCompatibleDC above and is not used again.
    unsafe {
        let _ = DeleteDC(dc);
    }
    if rows == 0 {
        return None;
    }
    crate::unpremultiply_bgra(&mut pixels);
    Some(ShellIcon {
        width: w as u32,
        height: h as u32,
        rgba: pixels,
    })
}

/// Opens `target` (a file, folder, shortcut or URL of any scheme) with its default handler, or
/// with `program` (an `.exe` path or App Paths name) given `target` as its argument.
pub(crate) fn shell_open(target: &OsStr, program: Option<&OsStr>) -> Result<(), String> {
    if worker(&SHELL_WORKER, "launch-shell").is_none() {
        return Err("Launch couldn't reach the Windows shell.".to_owned());
    }
    let target = target.to_owned();
    let program = program.map(OsStr::to_owned);
    // ShellExecuteEx waits for DDE and the like; past a second, assume it's on its way rather
    // than keep the launcher waiting.
    run_on_shell(Duration::from_secs(1), move || {
        execute(&target, program.as_deref())
    })
    .unwrap_or(Ok(()))
}

#[allow(unsafe_code)]
fn execute(target: &OsStr, program: Option<&OsStr>) -> Result<(), String> {
    let (file, params) = match program {
        Some(program) => (
            wide(program),
            Some(wide(OsStr::new(&crate::quote_windows_arg(
                &target.to_string_lossy(),
            )))),
        ),
        None => (wide(target), None),
    };
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // Finish before returning and surface failures directly to Launch instead of popping
        // up a blocking Explorer dialog.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params
            .as_ref()
            .map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `info` is fully initialised with its own size; `file` and `params` are
    // NUL-terminated and outlive the call; a null verb means the item's default verb.
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| format!("Windows couldn't open it: {e}"))
}

/// Starts the app with AppUserModelID or AppsFolder parsing name `app_id` on the shell worker:
/// packaged apps (`Family!App`) through `IApplicationActivationManager`, anything else (and a
/// failed activation) as `shell:AppsFolder\<app_id>`. Doesn't wait for the app to start.
pub(crate) fn activate_app(app_id: &str) -> bool {
    let app_id = app_id.to_owned();
    let Some(tx) = worker(&SHELL_WORKER, "launch-shell") else {
        return false;
    };
    tx.send(Box::new(move || {
        if app_id.contains('!') && activate_packaged(&app_id).is_ok() {
            return;
        }
        let item = OsString::from(format!(r"shell:AppsFolder\{app_id}"));
        if let Err(err) = execute(&item, None) {
            eprintln!("launch: couldn't start {app_id}: {err}");
        }
    }))
    .is_ok()
}

#[allow(unsafe_code)]
fn activate_packaged(app_id: &str) -> windows::core::Result<u32> {
    let id = wide(OsStr::new(app_id));
    // SAFETY: COM is initialised on this worker; the CLSID is the system's activation manager.
    let manager: IApplicationActivationManager =
        unsafe { CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)? };
    // SAFETY: `id` is NUL-terminated and outlives the call; no arguments are passed.
    unsafe { manager.ActivateApplication(PCWSTR(id.as_ptr()), PCWSTR::null(), AO_NONE) }
}
