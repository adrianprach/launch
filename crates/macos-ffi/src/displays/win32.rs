//! Windows displays, all through Windows' own calls:
//!
//! - `QueryDisplayConfig` names the connected displays, and the EDID Windows keeps in the
//!   registry identifies them wherever they are plugged in.
//! - DDC/CI (`dxva2`) for a monitor's own controls, WMI for a laptop panel's backlight.
//! - `SetDeviceGammaRamp` for software adjustments. Windows refuses tables that stray far from
//!   the normal one, which allows about half brightness, and keeps the last one even after the
//!   program that set it has ended, so the original goes back when this is dropped.
//! - A dark click-through window over the display, which can dim further than the table can.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_USB_TUNNEL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    DISPLAYCONFIG_OUTPUT_TECHNOLOGY_MIRACAST, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
    DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY, DestroyPhysicalMonitors, DisplayConfigGetDeviceInfo,
    GetDisplayConfigBufferSizes, GetNumberOfPhysicalMonitorsFromHMONITOR,
    GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
    QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig, SetVCPFeature,
};
use windows::Win32::Foundation::{
    COLORREF, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, CreateDCW, DeleteDC, EnumDisplayMonitors, GetMonitorInfoW, GetStockObject, HBRUSH,
    HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_TOPMOST,
    LWA_ALPHA, MSG, PBT_APMRESUMEAUTOMATIC, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
    RegisterClassW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetPropW,
    SetWindowPos, WINDOW_EX_STYLE, WM_APP, WM_DISPLAYCHANGE, WM_POWERBROADCAST, WM_QUIT, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    WS_OVERLAPPED, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};

use super::edid::Edid;
use super::tone::{Curves, Tone, close, from_words, is_ours, linear, over, to_words, within_half};
use super::{Control, DisplayInfo, Hardware, enum_key};
use crate::windows_display::{panel_level, set_panel_level};

const ATTEMPTS: u32 = 3;
const RETRY_WAIT: Duration = Duration::from_millis(50);
/// Entries per channel in a Windows gamma table.
const RAMP: usize = 256;

/// A GDI device name (`\\.\DISPLAY1`), NUL-terminated.
type Device = [u16; 32];

fn text(wide: &[u16]) -> String {
    let len = wide.iter().position(|c| *c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..len]).trim().to_owned()
}

// ---------------------------------------------------------------------------------------------
// Which displays there are
// ---------------------------------------------------------------------------------------------

/// A monitor that shows a part of the desktop.
struct Target {
    device: Device,
    /// The monitor's device path, which names its registry entry.
    path: String,
    name: String,
    technology: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY,
}

impl Target {
    fn is_panel(&self) -> bool {
        [
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
        ]
        .contains(&self.technology)
    }

    fn connection(&self) -> &'static str {
        if self.is_panel() {
            return "Built-in";
        }
        match self.technology {
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI => "HDMI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL => "DisplayPort",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_USB_TUNNEL => "USB-C",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI => "DVI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15 => "VGA",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_MIRACAST => "Wireless",
            _ => "",
        }
    }

    fn edid(&self) -> Option<Edid> {
        let key = windows_registry::LOCAL_MACHINE
            .open(enum_key(&self.path)?)
            .ok()?;
        Edid::parse(&key.get_value("EDID").ok()?)
    }
}

/// The active connections between the desktop and monitors.
fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    // The displays may change between asking for the size and for the list.
    for _ in 0..ATTEMPTS {
        let (mut paths, mut modes) = (0u32, 0u32);
        // SAFETY: both out-pointers are live locals.
        #[allow(unsafe_code)]
        let sized = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &raw mut paths, &raw mut modes)
        };
        if sized != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        // SAFETY: each buffer has the number of entries passed with it, and the call says how
        // many it filled. The topology isn't asked for, as `QDC_ONLY_ACTIVE_PATHS` requires.
        #[allow(unsafe_code)]
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &raw mut paths,
                path_list.as_mut_ptr(),
                &raw mut modes,
                mode_list.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_SUCCESS {
            path_list.truncate(paths as usize);
            return path_list;
        }
        if status != ERROR_INSUFFICIENT_BUFFER {
            return Vec::new();
        }
    }
    Vec::new()
}

fn targets() -> Vec<Target> {
    active_paths()
        .iter()
        .filter_map(|path| {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: each pointer is to a whole request packet that starts with its header,
            // whose type and size say which packet it is.
            #[allow(unsafe_code)]
            let named = unsafe {
                DisplayConfigGetDeviceInfo((&raw mut source).cast()) == 0
                    && DisplayConfigGetDeviceInfo((&raw mut target).cast()) == 0
            };
            named.then(|| Target {
                device: source.viewGdiDeviceName,
                path: text(&target.monitorDevicePath),
                name: text(&target.monitorFriendlyDeviceName),
                technology: target.outputTechnology,
            })
        })
        .collect()
}

/// A desktop monitor and where it is, in the calling thread's coordinates.
struct Area {
    monitor: HMONITOR,
    device: Device,
    rect: RECT,
}

#[allow(unsafe_code)]
unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    list: LPARAM,
) -> BOOL {
    // SAFETY: `list` is the `Vec` that `areas` passes, alive for the whole enumeration, which
    // runs on that same thread.
    unsafe { (*(list.0 as *mut Vec<HMONITOR>)).push(monitor) };
    BOOL(1)
}

fn areas() -> Vec<Area> {
    let mut monitors: Vec<HMONITOR> = Vec::new();
    // SAFETY: the callback gets the address of `monitors`, which outlives this synchronous call.
    #[allow(unsafe_code)]
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(collect_monitor),
            LPARAM(&raw mut monitors as isize),
        )
    };
    monitors
        .into_iter()
        .filter_map(|monitor| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: a whole `MONITORINFOEXW` whose `cbSize` says so, as the extended form of
            // the call requires. The pointer covers all of it, not only its first field.
            #[allow(unsafe_code)]
            let ok = unsafe { GetMonitorInfoW(monitor, (&raw mut info).cast()) }.as_bool();
            ok.then_some(Area {
                monitor,
                device: info.szDevice,
                rect: info.monitorInfo.rcMonitor,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// DDC/CI
// ---------------------------------------------------------------------------------------------

/// One monitor's DDC/CI handle, closed when dropped.
struct Ddc(PHYSICAL_MONITOR);

impl Drop for Ddc {
    fn drop(&mut self) {
        // SAFETY: the handle came from `GetPhysicalMonitorsFromHMONITOR` and is closed once.
        #[allow(unsafe_code)]
        let _ = unsafe { DestroyPhysicalMonitors(&[self.0]) };
    }
}

impl Ddc {
    /// The monitors showing one desktop monitor: several when they are mirrored.
    fn of(monitor: HMONITOR) -> Vec<Self> {
        let mut count = 0u32;
        // SAFETY: a monitor handle (a stale one fails) and a live out-value.
        #[allow(unsafe_code)]
        let counted =
            unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &raw mut count) }.is_ok();
        if !counted || count == 0 {
            return Vec::new();
        }
        let mut list = vec![PHYSICAL_MONITOR::default(); count as usize];
        // SAFETY: the list has the number of entries just asked for, passed with it.
        #[allow(unsafe_code)]
        let listed = unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut list) }.is_ok();
        if !listed {
            return Vec::new();
        }
        list.into_iter().map(Self).collect()
    }

    /// The current value and the maximum.
    fn get(&self, code: u8) -> Option<(u32, u32)> {
        for attempt in 0..ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(RETRY_WAIT);
            }
            let (mut current, mut max) = (0u32, 0u32);
            // SAFETY: a live handle owned by `self` and two live out-values.
            #[allow(unsafe_code)]
            let ok = unsafe {
                GetVCPFeatureAndVCPFeatureReply(
                    self.0.hPhysicalMonitor,
                    code,
                    None,
                    &raw mut current,
                    Some(&raw mut max),
                )
            } != 0;
            if ok && max > 0 {
                return Some((current, max));
            }
        }
        None
    }

    fn set(&self, code: u8, value: u32) -> bool {
        (0..ATTEMPTS).any(|attempt| {
            if attempt > 0 {
                std::thread::sleep(RETRY_WAIT);
            }
            // SAFETY: a live handle owned by `self`, and plain values.
            #[allow(unsafe_code)]
            unsafe {
                SetVCPFeature(self.0.hPhysicalMonitor, code, value) != 0
            }
        })
    }
}

// ---------------------------------------------------------------------------------------------
// Gamma tables
// ---------------------------------------------------------------------------------------------

type Ramp = [[u16; RAMP]; 3];

/// A device context for one display, which its gamma table is reached through.
struct Screen(HDC);

impl Screen {
    fn open(device: &Device) -> Option<Self> {
        // SAFETY: `device` is a NUL-terminated name that outlives the call.
        #[allow(unsafe_code)]
        let dc = unsafe {
            CreateDCW(
                PCWSTR::null(),
                PCWSTR::from_raw(device.as_ptr()),
                PCWSTR::null(),
                None,
            )
        };
        (!dc.is_invalid()).then_some(Self(dc))
    }

    fn table(&self) -> Option<Ramp> {
        let mut ramp: Ramp = [[0; RAMP]; 3];
        // SAFETY: the call fills three curves of 256 words, which is what `ramp` is.
        #[allow(unsafe_code)]
        let ok = unsafe { GetDeviceGammaRamp(self.0, (&raw mut ramp).cast()) }.as_bool();
        ok.then_some(ramp)
    }

    /// Sets the table and checks it arrived: a refused one may be reported as a success.
    fn set_table(&self, wanted: &Ramp) -> bool {
        // SAFETY: the call reads three curves of 256 words, which is what `wanted` is.
        #[allow(unsafe_code)]
        let ok = unsafe { SetDeviceGammaRamp(self.0, (&raw const *wanted).cast()) }.as_bool();
        ok && self.table().is_some_and(|now| {
            let [now, wanted] = [&now, wanted].map(|r| from_words(&r.each_ref().map(|c| &c[..])));
            close(&now, &wanted)
        })
    }

    fn show(&self, curves: &Curves) -> bool {
        self.set_table(&ramp(curves)) || self.set_table(&ramp(&within_half(curves)))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the context came from `CreateDCW` and is deleted once.
        #[allow(unsafe_code)]
        let _ = unsafe { DeleteDC(self.0) };
    }
}

fn ramp(curves: &Curves) -> Ramp {
    let words = to_words(curves);
    std::array::from_fn(|c| std::array::from_fn(|i| words[c].get(i).copied().unwrap_or(0)))
}

// ---------------------------------------------------------------------------------------------
// The overlay
// ---------------------------------------------------------------------------------------------

enum Shade {
    /// Cover the display with this key, now on `device`, this darkly. 0 uncovers it.
    Set {
        key: String,
        device: Device,
        alpha: u8,
    },
    /// These displays are connected; uncover any others.
    Keep(Vec<String>),
}

/// The overlay windows, on a thread of their own, because a window belongs to the thread that
/// made it and needs it to handle messages.
struct Shades {
    commands: Sender<Shade>,
    thread: u32,
}

impl Shades {
    fn start() -> Option<Self> {
        let (commands, queue) = channel();
        let (ready, started) = channel();
        std::thread::Builder::new()
            .name("launch-display-shade".to_owned())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: plain values and a live local. Asking for a message creates this
                // thread's queue, which must exist before anyone posts to it.
                #[allow(unsafe_code)]
                let thread = unsafe {
                    SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
                    let _ = PeekMessageW(&raw mut msg, None, 0, 0, PM_NOREMOVE);
                    GetCurrentThreadId()
                };
                let _ = ready.send(thread);
                run_shades(&queue);
            })
            .ok()?;
        Some(Self {
            commands,
            thread: started.recv().ok()?,
        })
    }

    fn send(&self, command: Shade) -> bool {
        self.commands.send(command).is_ok() && self.post(WM_APP)
    }

    fn post(&self, message: u32) -> bool {
        // SAFETY: plain values; a thread that has ended makes the call fail.
        #[allow(unsafe_code)]
        unsafe {
            PostThreadMessageW(self.thread, message, WPARAM(0), LPARAM(0)).is_ok()
        }
    }
}

impl Drop for Shades {
    fn drop(&mut self) {
        self.post(WM_QUIT);
    }
}

fn run_shades(commands: &Receiver<Shade>) {
    let mut windows: HashMap<String, HWND> = HashMap::new();
    let mut msg = MSG::default();
    loop {
        // SAFETY: a live local for this thread's own messages; 0 is WM_QUIT, -1 an error.
        #[allow(unsafe_code)]
        let more = unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0;
        if !more {
            break;
        }
        if msg.message != WM_APP || !msg.hwnd.is_invalid() {
            // SAFETY: the message `GetMessageW` just filled in.
            #[allow(unsafe_code)]
            unsafe {
                DispatchMessageW(&raw const msg);
            }
            continue;
        }
        for command in commands.try_iter() {
            match command {
                Shade::Set { key, device, alpha } => {
                    let area = areas().into_iter().find(|a| a.device == device);
                    match area.filter(|_| alpha > 0) {
                        Some(area) => {
                            let window = windows.get(&key).copied().or_else(shade_window);
                            if let Some(window) = window {
                                cover(window, area.rect, alpha);
                                windows.insert(key, window);
                            }
                        }
                        None => {
                            if let Some(window) = windows.remove(&key) {
                                destroy(window);
                            }
                        }
                    }
                }
                Shade::Keep(keys) => {
                    for (_, window) in windows.extract_if(|key, _| !keys.contains(key)) {
                        destroy(window);
                    }
                }
            }
        }
    }
    windows.into_values().for_each(destroy);
}

fn cover(window: HWND, r: RECT, alpha: u8) {
    // SAFETY: a window of this thread's, and plain values.
    #[allow(unsafe_code)]
    unsafe {
        let _ = SetLayeredWindowAttributes(window, COLORREF(0), alpha, LWA_ALPHA);
        let _ = SetWindowPos(
            window,
            Some(HWND_TOPMOST),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

fn destroy(window: HWND) {
    // SAFETY: a window this thread made, destroyed once.
    #[allow(unsafe_code)]
    let _ = unsafe { DestroyWindow(window) };
}

#[allow(unsafe_code)]
unsafe extern "system" fn plain_window(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: the default procedure, with Windows' own arguments.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn shade_window() -> Option<HWND> {
    let style =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    // SAFETY: the class and window names are static strings, and the class struct outlives the
    // call (registering it again just fails). The stock brush is never freed. The property
    // tells the taskbar this isn't a full-screen app, so it stays where it is.
    #[allow(unsafe_code)]
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(plain_window),
            hInstance: instance.into(),
            lpszClassName: w!("LaunchDisplayShade"),
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            ..Default::default()
        };
        let _ = RegisterClassW(&raw const class);
        let window = CreateWindowExW(
            style,
            w!("LaunchDisplayShade"),
            w!("Launch display shade"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let _ = SetPropW(
            window,
            w!("NonRudeHWND"),
            Some(HANDLE(std::ptr::without_provenance_mut(1))),
        );
        Some(window)
    }
}

// ---------------------------------------------------------------------------------------------
// The backend
// ---------------------------------------------------------------------------------------------

struct Display {
    key: String,
    device: Device,
    panel: bool,
    ddc: Option<Ddc>,
    /// Each feature's maximum, from its last reading.
    max: HashMap<u8, u32>,
}

pub(super) struct Backend {
    displays: Vec<Display>,
    /// The tables the adjusted displays had before, to adjust from and go back to.
    originals: HashMap<String, Curves>,
    shades: Option<Shades>,
}

impl Backend {
    pub(super) fn new() -> Self {
        Self {
            displays: Vec::new(),
            originals: HashMap::new(),
            shades: None,
        }
    }

    pub(super) fn refresh(&mut self) -> Vec<DisplayInfo> {
        // Close the old handles before opening new ones.
        self.displays.clear();
        let areas = areas();
        // Mirrored monitors share a device and are told apart by their order.
        let mut ddc: HashMap<Device, std::vec::IntoIter<Ddc>> = HashMap::new();
        let mut out: Vec<DisplayInfo> = Vec::new();
        for target in targets() {
            let edid = target.edid();
            let mut key = match &edid {
                Some(edid) => edid.key(),
                None => target.path.clone(),
            };
            if out.iter().any(|d| d.key == key) {
                // Two of the same monitor without serial numbers.
                key = format!("{key}@{}", target.path);
            }
            let panel = target.is_panel() && panel_level().is_some();
            let channel = ddc
                .entry(target.device)
                .or_insert_with(|| {
                    let area = areas.iter().find(|a| a.device == target.device);
                    area.map(|a| Ddc::of(a.monitor))
                        .unwrap_or_default()
                        .into_iter()
                })
                .next();
            let hardware = if panel {
                Hardware::Panel
            } else if target.is_panel() {
                Hardware::None(None)
            } else if channel.is_some() {
                Hardware::Monitor
            } else {
                Hardware::None(Some("this connection doesn't carry its own controls"))
            };
            let name = [Some(target.name.clone()), edid.and_then(|e| e.name)]
                .into_iter()
                .flatten()
                .find(|n| !n.is_empty())
                .unwrap_or_else(|| match target.is_panel() {
                    true => "Built-in display".to_owned(),
                    false => text(&target.device).trim_start_matches(r"\\.\").to_owned(),
                });
            out.push(DisplayInfo {
                key: key.clone(),
                name,
                connection: target.connection().to_owned(),
                hardware,
                ramp: Screen::open(&target.device).is_some_and(|s| s.table().is_some()),
                shade: true,
            });
            self.displays.push(Display {
                key,
                device: target.device,
                panel,
                ddc: channel,
                max: HashMap::new(),
            });
        }
        if let Some(shades) = &self.shades {
            shades.send(Shade::Keep(out.iter().map(|d| d.key.clone()).collect()));
        }
        out
    }

    fn display(&mut self, key: &str) -> Option<&mut Display> {
        self.displays.iter_mut().find(|d| d.key == key)
    }

    pub(super) fn read(&mut self, key: &str, control: Control) -> Option<f32> {
        let d = self.display(key)?;
        if d.panel {
            return (control == Control::Brightness).then(panel_level).flatten();
        }
        let code = control.code();
        let (current, max) = d.ddc.as_ref()?.get(code)?;
        d.max.insert(code, max);
        Some(current.min(max) as f32 / max as f32)
    }

    pub(super) fn write(&mut self, key: &str, control: Control, level: f32) -> bool {
        let Some(d) = self.display(key) else {
            return false;
        };
        if d.panel {
            return control == Control::Brightness && set_panel_level(level);
        }
        let code = control.code();
        let max = d.max.get(&code).copied().unwrap_or(100);
        let value = (level.clamp(0.0, 1.0) * max as f32).round() as u32;
        d.ddc.as_ref().is_some_and(|ddc| ddc.set(code, value))
    }

    pub(super) fn set_tone(&mut self, key: &str, tone: &Tone) -> bool {
        let Some(device) = self.display(key).map(|d| d.device) else {
            return false;
        };
        if tone.is_neutral() && !self.originals.contains_key(key) {
            return true;
        }
        let Some(screen) = Screen::open(&device) else {
            return false;
        };
        if tone.is_neutral() {
            return match self.originals.remove(key) {
                Some(original) => screen.show(&original),
                None => true,
            };
        }
        if !self.originals.contains_key(key) {
            let Some(now) = screen.table() else {
                return false;
            };
            let now = from_words(&now.each_ref().map(|c| &c[..]));
            // Left behind by a Launch that was killed: not what to go back to.
            let original = if is_ours(tone, &now) {
                linear(RAMP)
            } else {
                now
            };
            self.originals.insert(key.to_owned(), original);
        }
        self.originals
            .get(key)
            .is_some_and(|original| screen.show(&over(tone, original)))
    }

    pub(super) fn set_shade(&mut self, key: &str, opacity: f32) -> bool {
        let Some(device) = self.display(key).map(|d| d.device) else {
            return false;
        };
        if self.shades.is_none() {
            if opacity <= 0.0 {
                return true;
            }
            self.shades = Shades::start();
        }
        self.shades.as_ref().is_some_and(|shades| {
            shades.send(Shade::Set {
                key: key.to_owned(),
                device,
                alpha: (opacity * 255.0).round() as u8,
            })
        })
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        for d in &self.displays {
            if let Some(original) = self.originals.remove(&d.key)
                && let Some(screen) = Screen::open(&d.device)
            {
                screen.show(&original);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------------------------------

thread_local! {
    /// What to call on a change; the window procedure runs on the thread that sets it.
    static ON_CHANGE: std::cell::OnceCell<Box<dyn Fn()>> = const { std::cell::OnceCell::new() };
}

#[allow(unsafe_code)]
unsafe extern "system" fn watch_window(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let woke = msg == WM_POWERBROADCAST && wparam.0 == PBT_APMRESUMEAUTOMATIC as usize;
    if msg == WM_DISPLAYCHANGE || woke {
        ON_CHANGE.with(|f| {
            if let Some(f) = f.get() {
                f();
            }
        });
    }
    // SAFETY: the default procedure, with Windows' own arguments.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Calls `f` when the displays change or the computer wakes up, from a thread with a hidden
/// window. Not a message-only one: those aren't told about either.
pub(super) fn watch(f: impl Fn() + Send + 'static) -> bool {
    let (ready, started) = channel();
    let spawned = std::thread::Builder::new()
        .name("launch-display-watch".to_owned())
        .spawn(move || {
            ON_CHANGE.with(|slot| {
                let _ = slot.set(Box::new(f));
            });
            // SAFETY: static names, a class struct that outlives the call, and a window that is
            // never shown and lives as long as this thread's message loop.
            #[allow(unsafe_code)]
            let window = unsafe {
                GetModuleHandleW(None).and_then(|instance| {
                    let class = WNDCLASSW {
                        lpfnWndProc: Some(watch_window),
                        hInstance: instance.into(),
                        lpszClassName: w!("LaunchDisplayWatch"),
                        ..Default::default()
                    };
                    let _ = RegisterClassW(&raw const class);
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("LaunchDisplayWatch"),
                        w!("Launch display watch"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        None,
                        None,
                        Some(instance.into()),
                        None,
                    )
                })
            };
            let _ = ready.send(window.is_ok());
            if window.is_err() {
                return;
            }
            let mut msg = MSG::default();
            // SAFETY: a live local for this thread's own messages.
            #[allow(unsafe_code)]
            unsafe {
                while GetMessageW(&raw mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&raw const msg);
                }
            }
        });
    spawned.is_ok() && started.recv().unwrap_or(false)
}
