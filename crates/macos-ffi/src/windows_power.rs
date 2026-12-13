//! Windows Caffeinate: a power request (`PowerCreateRequest` + `PowerSetRequest`) that keeps
//! the system awake (`PowerRequestSystemRequired`) and, when asked, the display on
//! (`PowerRequestDisplayRequired`). `powercfg /requests` lists it as "Launch Caffeinate".

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Power::{
    POWER_REQUEST_TYPE, PowerClearRequest, PowerCreateRequest, PowerRequestDisplayRequired,
    PowerRequestSystemRequired, PowerSetRequest,
};
use windows::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows::core::PWSTR;

use crate::windows_usage::OwnedHandle;

/// A set power request; dropping it clears what it set and closes the handle.
pub struct SleepInhibitor {
    /// The request handle as an integer, so the guard can move to the timer thread (a raw
    /// `HANDLE` is not `Send`). Kernel handles are process-wide, not thread-bound.
    handle: isize,
    keep_display: bool,
}

/// Keeps the system awake, and with `keep_display` the display on, until the returned guard
/// is dropped. `None` when Windows refuses the request.
#[allow(unsafe_code)]
pub fn inhibit_sleep(keep_display: bool) -> Option<SleepInhibitor> {
    let mut reason: Vec<u16> = "Launch Caffeinate".encode_utf16().chain([0]).collect();
    let context = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(reason.as_mut_ptr()),
        },
    };
    // SAFETY: `context` is a valid simple-string REASON_CONTEXT whose string (`reason`)
    // outlives the call; Windows copies it.
    let handle = OwnedHandle(unsafe { PowerCreateRequest(&context) }.ok()?);
    let set = |kind: POWER_REQUEST_TYPE| {
        // SAFETY: `handle` is the live power request created above.
        unsafe { PowerSetRequest(handle.0, kind) }.is_ok()
    };
    if !set(PowerRequestSystemRequired) || (keep_display && !set(PowerRequestDisplayRequired)) {
        // Dropping `handle` closes the request, which also drops anything already set.
        return None;
    }
    let raw = handle.0.0 as isize;
    std::mem::forget(handle);
    Some(SleepInhibitor {
        handle: raw,
        keep_display,
    })
}

impl Drop for SleepInhibitor {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        let handle = OwnedHandle(HANDLE(self.handle as *mut core::ffi::c_void));
        // SAFETY: `handle` is the power request `inhibit_sleep` created and set; this guard
        // owns it and drops it once (`OwnedHandle` closes it right after).
        unsafe {
            let _ = PowerClearRequest(handle.0, PowerRequestSystemRequired);
            if self.keep_display {
                let _ = PowerClearRequest(handle.0, PowerRequestDisplayRequired);
            }
        }
    }
}
