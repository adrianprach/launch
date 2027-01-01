//! Windows displays for the notch:
//!
//! - The primary display's size in points (desktop pixels over its DPI scale), for placing the
//!   island at its top centre.
//! - Brightness of the primary display: DDC/CI (`dxva2`: `GetPhysicalMonitorsFromHMONITOR`,
//!   VCP code 0x10 "luminance") for an external monitor, else WMI `root\WMI`
//!   (`WmiMonitorBrightness` / `WmiMonitorBrightnessMethods.WmiSetBrightness`) for a laptop's
//!   built-in panel. Both are slow-ish (tens of milliseconds), so callers use a worker thread.
//!
//! The pure helpers compile everywhere so their tests run on any host.

/// VCP code for luminance (brightness) in the MCCS standard.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const VCP_LUMINANCE: u8 = 0x10;

/// Points for `px` desktop pixels at `dpi` (96 = 100 %). A DPI of 0 reads as 96.
pub(crate) fn points(px: i32, dpi: u32) -> f32 {
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    px.max(0) as f32 / scale
}

/// A DDC/CI luminance reading as 0..=1. `None` when the monitor reports no range.
pub(crate) fn ddc_to_level(current: u32, maximum: u32) -> Option<f32> {
    (maximum > 0).then(|| current.min(maximum) as f32 / maximum as f32)
}

/// The DDC/CI luminance value for `level` (0..=1, NaN as 0) on a monitor whose range is
/// `0..=maximum`. `None` when it reports no range.
pub(crate) fn level_to_ddc(level: f32, maximum: u32) -> Option<u32> {
    let level = if level.is_nan() {
        0.0
    } else {
        level.clamp(0.0, 1.0)
    };
    (maximum > 0).then(|| ((level * maximum as f32).round() as u32).min(maximum))
}

/// The WMI brightness percentage for `level` (0..=1, NaN as 0).
pub(crate) fn level_to_percent(level: f32) -> u8 {
    let level = if level.is_nan() {
        0.0
    } else {
        level.clamp(0.0, 1.0)
    };
    (level * 100.0).round() as u8
}

/// A WMI brightness percentage as 0..=1 (above 100 reads as 100).
pub(crate) fn percent_to_level(percent: u32) -> f32 {
    percent.min(100) as f32 / 100.0
}

#[cfg(target_os = "windows")]
mod imp {
    use std::sync::atomic::{AtomicU8, Ordering};

    use windows::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetNumberOfPhysicalMonitorsFromHMONITOR,
        GetPhysicalMonitorsFromHMONITOR, GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR,
        SetVCPFeature,
    };
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromPoint,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
        RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
    use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VT_UI1, VT_UI4, VariantClear};
    use windows::Win32::System::Wmi::{
        IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
        WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE, WbemLocator,
    };
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    use windows::core::{BSTR, PCWSTR, w};

    use super::{
        VCP_LUMINANCE, ddc_to_level, level_to_ddc, level_to_percent, percent_to_level, points,
    };
    use crate::ScreenInfo;

    #[allow(unsafe_code)]
    fn primary_monitor() -> HMONITOR {
        // SAFETY: plain value call; `MONITOR_DEFAULTTOPRIMARY` always returns a handle.
        unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) }
    }

    /// The primary display. Its size comes out in points whether or not the process is DPI
    /// aware yet: an unaware process sees scaled coordinates and a DPI of 96.
    #[allow(unsafe_code)]
    pub(crate) fn primary_screen() -> Option<ScreenInfo> {
        let monitor = primary_monitor();
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: `info` is a `MONITORINFOEXW` whose `cbSize` says so, as the extended form of
        // `GetMonitorInfoW` requires; it lives across the call.
        if !unsafe { GetMonitorInfoW(monitor, &raw mut info.monitorInfo) }.as_bool() {
            return None;
        }
        let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
        // SAFETY: `monitor` is a live handle and both out-pointers are locals.
        if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi_x, &raw mut dpi_y) }
            .is_err()
        {
            dpi_x = 96;
            dpi_y = 96;
        }
        let rc = info.monitorInfo.rcMonitor;
        let len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let name = String::from_utf16_lossy(&info.szDevice[..len]);
        Some(ScreenInfo {
            // Only the primary display carries the island; the id just has to be stable.
            display_id: 1,
            name: name.trim_start_matches(r"\\.\").to_owned(),
            builtin: true,
            width: points(rc.right - rc.left, dpi_x),
            height: points(rc.bottom - rc.top, dpi_y),
            menu_bar_height: 0.0,
            notch: None,
        })
    }

    /// The physical monitors behind the primary display, destroyed on drop.
    struct Physical(Vec<PHYSICAL_MONITOR>);

    impl Physical {
        #[allow(unsafe_code)]
        fn of_primary() -> Option<Self> {
            let monitor = primary_monitor();
            let mut count = 0u32;
            // SAFETY: `monitor` is a live handle and `count` a local out-value.
            unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &raw mut count) }.ok()?;
            if count == 0 {
                return None;
            }
            let mut list = vec![PHYSICAL_MONITOR::default(); count as usize];
            // SAFETY: `list` has exactly the `count` entries asked for; the slice length is
            // passed along with the pointer.
            unsafe { GetPhysicalMonitorsFromHMONITOR(monitor, &mut list) }.ok()?;
            Some(Self(list))
        }
    }

    impl Drop for Physical {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: the handles came from `GetPhysicalMonitorsFromHMONITOR` and are destroyed
            // exactly once, here.
            let _ = unsafe { DestroyPhysicalMonitors(&self.0) };
        }
    }

    /// `(current, maximum)` luminance of the first physical monitor that answers DDC/CI.
    #[allow(unsafe_code)]
    fn ddc_read(monitors: &Physical) -> Option<(usize, u32, u32)> {
        monitors.0.iter().enumerate().find_map(|(i, m)| {
            let (mut current, mut maximum) = (0u32, 0u32);
            // SAFETY: `m.hPhysicalMonitor` is a live physical-monitor handle owned by
            // `monitors`; both out-pointers are locals. Returns non-zero on success.
            let ok = unsafe {
                GetVCPFeatureAndVCPFeatureReply(
                    m.hPhysicalMonitor,
                    VCP_LUMINANCE,
                    None,
                    &raw mut current,
                    Some(&raw mut maximum),
                )
            } != 0;
            (ok && maximum > 0).then_some((i, current, maximum))
        })
    }

    fn ddc_level() -> Option<f32> {
        let monitors = Physical::of_primary()?;
        let (_, current, maximum) = ddc_read(&monitors)?;
        ddc_to_level(current, maximum)
    }

    #[allow(unsafe_code)]
    fn ddc_set(level: f32) -> bool {
        let Some(monitors) = Physical::of_primary() else {
            return false;
        };
        let Some((i, _, maximum)) = ddc_read(&monitors) else {
            return false;
        };
        let Some(value) = level_to_ddc(level, maximum) else {
            return false;
        };
        // SAFETY: the handle is live (owned by `monitors`); a plain value write.
        unsafe { SetVCPFeature(monitors.0[i].hPhysicalMonitor, VCP_LUMINANCE, value) != 0 }
    }

    /// A VARIANT cleared on drop.
    struct Variant(VARIANT);

    impl Variant {
        #[allow(unsafe_code)]
        fn as_u32(&self) -> Option<u32> {
            // SAFETY: the union field read matches the tag (`vt`) checked just before.
            unsafe {
                let inner = &self.0.Anonymous.Anonymous;
                match inner.vt {
                    VT_UI1 => Some(u32::from(inner.Anonymous.bVal)),
                    VT_I4 => u32::try_from(inner.Anonymous.lVal).ok(),
                    VT_UI4 => Some(inner.Anonymous.ulVal),
                    _ => None,
                }
            }
        }

        #[allow(unsafe_code)]
        fn as_bstr(&self) -> Option<BSTR> {
            // SAFETY: the union field read matches the tag checked just before; the BSTR is
            // cloned, so the copy inside the VARIANT is still freed once by `VariantClear`.
            unsafe {
                let inner = &self.0.Anonymous.Anonymous;
                (inner.vt == VT_BSTR).then(|| (*inner.Anonymous.bstrVal).clone())
            }
        }

        #[allow(unsafe_code)]
        fn from_u8(v: u8) -> Self {
            let mut out = VARIANT::default();
            // SAFETY: writes the tag and the matching union field of a zeroed VARIANT.
            unsafe {
                (*out.Anonymous.Anonymous).vt = VT_UI1;
                (*out.Anonymous.Anonymous).Anonymous.bVal = v;
            }
            Self(out)
        }

        #[allow(unsafe_code)]
        fn from_i32(v: i32) -> Self {
            let mut out = VARIANT::default();
            // SAFETY: writes the tag and the matching union field of a zeroed VARIANT.
            unsafe {
                (*out.Anonymous.Anonymous).vt = VT_I4;
                (*out.Anonymous.Anonymous).Anonymous.lVal = v;
            }
            Self(out)
        }
    }

    impl Drop for Variant {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: the VARIANT was zero-initialized or filled by WMI; clearing frees what it
            // owns (a BSTR) exactly once.
            let _ = unsafe { VariantClear(&mut self.0) };
        }
    }

    #[allow(unsafe_code)]
    fn get(object: &IWbemClassObject, name: PCWSTR) -> Option<Variant> {
        let mut value = Variant(VARIANT::default());
        // SAFETY: `object` is live, `name` a static wide string, and `value` an initialized
        // VARIANT for WMI to fill; type and flavour aren't asked for.
        unsafe { object.Get(name, 0, &mut value.0, None, None) }.ok()?;
        Some(value)
    }

    /// `root\WMI`, with the proxy allowed to impersonate (WMI's brightness classes need it).
    #[allow(unsafe_code)]
    fn wmi() -> Option<IWbemServices> {
        if !crate::windows_com::ensure() {
            return None;
        }
        // SAFETY: COM is initialized on this thread. The locator is the documented in-process
        // class; `ConnectServer` takes owned BSTRs (empty = current user, local machine) and
        // `CoSetProxyBlanket` adjusts only the returned proxy's security.
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\WMI"),
                    &BSTR::new(),
                    &BSTR::new(),
                    &BSTR::new(),
                    0,
                    &BSTR::new(),
                    None,
                )
                .ok()?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .ok()?;
            Some(services)
        }
    }

    /// The first object `query` returns.
    #[allow(unsafe_code)]
    fn first(services: &IWbemServices, query: &str) -> Option<IWbemClassObject> {
        // SAFETY: `services` is live; the query strings are owned BSTRs. `Next` fills one slot
        // of a local array and reports how many it filled.
        unsafe {
            let rows = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(query),
                    WBEM_GENERIC_FLAG_TYPE(
                        WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0,
                    ),
                    None,
                )
                .ok()?;
            let mut row = [None];
            let mut returned = 0u32;
            rows.Next(WBEM_INFINITE, &mut row, &raw mut returned)
                .ok()
                .ok()?;
            if returned == 0 {
                return None;
            }
            row[0].take()
        }
    }

    fn wmi_level() -> Option<f32> {
        let services = wmi()?;
        let row = first(
            &services,
            "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE",
        )?;
        let percent = get(&row, w!("CurrentBrightness"))?.as_u32()?;
        Some(percent_to_level(percent))
    }

    #[allow(unsafe_code)]
    fn wmi_set(level: f32) -> bool {
        let Some(services) = wmi() else {
            return false;
        };
        let Some(row) = first(
            &services,
            "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE",
        ) else {
            return false;
        };
        let Some(path) = get(&row, w!("__PATH")).and_then(|v| v.as_bstr()) else {
            return false;
        };
        // SAFETY: `services` is live; out-pointers are locals that WMI fills with owned
        // interfaces; the in-parameters object is spawned from the method's own signature and
        // the VARIANTs put into it live across each `Put` (WMI copies them).
        unsafe {
            let mut class = None;
            if services
                .GetObject(
                    &BSTR::from("WmiMonitorBrightnessMethods"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    Some(&mut class),
                    None,
                )
                .is_err()
            {
                return false;
            }
            let Some(class) = class else {
                return false;
            };
            let mut signature = None;
            if class
                .GetMethod(
                    w!("WmiSetBrightness"),
                    0,
                    &mut signature,
                    std::ptr::null_mut(),
                )
                .is_err()
            {
                return false;
            }
            let Some(params) = signature.and_then(|s| s.SpawnInstance(0).ok()) else {
                return false;
            };
            // `Timeout` is a uint32 (WMI carries it as VT_I4), `Brightness` a uint8.
            let timeout = Variant::from_i32(0);
            let brightness = Variant::from_u8(level_to_percent(level));
            if params.Put(w!("Timeout"), 0, &timeout.0, 0).is_err()
                || params.Put(w!("Brightness"), 0, &brightness.0, 0).is_err()
            {
                return false;
            }
            services
                .ExecMethod(
                    &path,
                    &BSTR::from("WmiSetBrightness"),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    &params,
                    None,
                    None,
                )
                .is_ok()
        }
    }

    /// The built-in panel's backlight, whichever display is the primary one.
    pub(crate) fn panel_level() -> Option<f32> {
        wmi_level()
    }

    pub(crate) fn set_panel_level(level: f32) -> bool {
        wmi_set(level)
    }

    /// Which backend answered last, so a slider drag doesn't probe the other one every step.
    static LAST: AtomicU8 = AtomicU8::new(NONE);
    const NONE: u8 = 0;
    const DDC: u8 = 1;
    const WMI: u8 = 2;

    pub(crate) fn brightness() -> Option<f32> {
        let order = if LAST.load(Ordering::Relaxed) == WMI {
            [WMI, DDC]
        } else {
            [DDC, WMI]
        };
        for backend in order {
            let level = if backend == DDC {
                ddc_level()
            } else {
                wmi_level()
            };
            if let Some(level) = level {
                LAST.store(backend, Ordering::Relaxed);
                return Some(level);
            }
        }
        LAST.store(NONE, Ordering::Relaxed);
        None
    }

    pub(crate) fn set_brightness(level: f32) -> bool {
        match LAST.load(Ordering::Relaxed) {
            DDC if ddc_set(level) => true,
            WMI if wmi_set(level) => true,
            _ => {
                if ddc_set(level) {
                    LAST.store(DDC, Ordering::Relaxed);
                    true
                } else if wmi_set(level) {
                    LAST.store(WMI, Ordering::Relaxed);
                    true
                } else {
                    false
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub(crate) use imp::{brightness, panel_level, primary_screen, set_brightness, set_panel_level};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_pixels_become_points() {
        assert_eq!(points(1920, 96), 1920.0);
        assert_eq!(points(2880, 144), 1920.0);
        assert_eq!(points(3840, 192), 1920.0);
        assert_eq!(points(1366, 0), 1366.0);
        assert_eq!(points(-5, 96), 0.0);
    }

    #[test]
    fn ddc_values_scale_to_the_monitor_range() {
        assert_eq!(ddc_to_level(50, 100), Some(0.5));
        assert_eq!(ddc_to_level(120, 100), Some(1.0));
        assert_eq!(ddc_to_level(5, 0), None);
        assert_eq!(level_to_ddc(0.5, 100), Some(50));
        assert_eq!(level_to_ddc(0.5, 255), Some(128));
        assert_eq!(level_to_ddc(1.5, 80), Some(80));
        assert_eq!(level_to_ddc(f32::NAN, 100), Some(0));
        assert_eq!(level_to_ddc(0.3, 0), None);
        for v in 0..=100u32 {
            let level = ddc_to_level(v, 100).expect("range");
            assert_eq!(level_to_ddc(level, 100), Some(v));
        }
    }

    #[test]
    fn wmi_percentages() {
        assert_eq!(level_to_percent(0.62), 62);
        assert_eq!(level_to_percent(-1.0), 0);
        assert_eq!(level_to_percent(f32::NAN), 0);
        assert_eq!(level_to_percent(3.0), 100);
        assert_eq!(percent_to_level(40), 0.4);
        assert_eq!(percent_to_level(400), 1.0);
    }
}
