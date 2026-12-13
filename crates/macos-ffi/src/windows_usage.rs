//! Windows backends for the System Monitor and the process helpers the rest of the crate
//! shares: system CPU (`GetSystemTimes`), memory (`GlobalMemoryStatusEx`), per-process CPU
//! time (`GetProcessTimes`) and memory (`K32GetProcessMemoryInfo`), the process list
//! (`CreateToolhelp32Snapshot`), image paths (`QueryFullProcessImageNameW`) and an exe's
//! display name (its version resource's `FileDescription`). Read-only, any thread.
//!
//! Memory per process: macOS's "footprint" (Activity Monitor's Memory column) is the private
//! memory a process dirtied, compressed pages included. The Windows counter that Task Manager
//! shows in its Memory column is the *private working set* (`PrivateWorkingSetSize` in
//! `PROCESS_MEMORY_COUNTERS_EX2`, Windows 10 21H2 and later), so that is used; older builds
//! fall back to `PrivateUsage` (private commit), which also counts paged-out private pages.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetProcessTimes, GetSystemTimes, OpenProcess, PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::core::{PCWSTR, PWSTR};

use crate::windows_logic::{cpu_ticks_from, exe_stem, from_wide_nul};
use crate::{CpuTicks, MemoryUsage, ProcessUsage};

fn filetime_u64(ft: FILETIME) -> u64 {
    crate::windows_logic::filetime(ft.dwLowDateTime, ft.dwHighDateTime)
}

/// A kernel handle closed on drop.
pub(crate) struct OwnedHandle(pub(crate) HANDLE);

impl Drop for OwnedHandle {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: `self.0` came from a successful Open*/Create* call, is owned by this value
        // alone and is closed exactly once, here.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Opens process `pid` with `access`; the error is the Win32 error code.
#[allow(unsafe_code)]
pub(crate) fn open_process(pid: u32, access: PROCESS_ACCESS_RIGHTS) -> Result<OwnedHandle, u32> {
    // SAFETY: plain call with value arguments; the returned handle is owned by `OwnedHandle`.
    unsafe { OpenProcess(access, false, pid) }
        .map(OwnedHandle)
        .map_err(|e| win32_code(&e))
}

/// The Win32 error code inside an `HRESULT` from `HRESULT_FROM_WIN32`.
pub(crate) fn win32_code(err: &windows::core::Error) -> u32 {
    let hr = err.code().0 as u32;
    if hr & 0xFFFF_0000 == 0x8007_0000 {
        hr & 0xFFFF
    } else {
        hr
    }
}

/// Cumulative system CPU time (all cores), in 100 ns units.
#[allow(unsafe_code)]
pub(crate) fn cpu_ticks() -> Option<CpuTicks> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: the three out-pointers are valid, writable `FILETIME`s on this stack frame.
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    cpu_ticks_from(filetime_u64(idle), filetime_u64(kernel), filetime_u64(user))
}

/// Physical memory in use (`total − available`, what Task Manager calls "In use") and
/// installed memory.
#[allow(unsafe_code)]
pub(crate) fn memory() -> Option<MemoryUsage> {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is a valid MEMORYSTATUSEX with `dwLength` set, as the API requires.
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    (status.ullTotalPhys > 0).then(|| MemoryUsage {
        used_bytes: status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
        total_bytes: status.ullTotalPhys,
    })
}

/// CPU time (kernel + user) and private memory of `pid`.
#[allow(unsafe_code)]
pub(crate) fn process(pid: i32) -> Option<ProcessUsage> {
    let pid = u32::try_from(pid).ok().filter(|&p| p != 0)?;
    let handle = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut times = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut times;
    // SAFETY: `handle` is an open process handle with query rights; the four out-pointers
    // are distinct, valid FILETIMEs.
    unsafe { GetProcessTimes(handle.0, created, exited, kernel, user) }.ok()?;
    let cpu_100ns = filetime_u64(times[2]).saturating_add(filetime_u64(times[3]));

    let mut ex2 = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
        ..Default::default()
    };
    // SAFETY: `ex2` is writable and `cb` is its true size; EX2 starts with the
    // PROCESS_MEMORY_COUNTERS layout, so the pointer cast is what the API documents.
    let footprint = if unsafe {
        K32GetProcessMemoryInfo(
            handle.0,
            (&raw mut ex2).cast::<PROCESS_MEMORY_COUNTERS>(),
            ex2.cb,
        )
    }
    .as_bool()
    {
        // A build that accepts the EX2 size but predates the field leaves it 0.
        match ex2.PrivateWorkingSetSize {
            0 => ex2.PrivateUsage as u64,
            private => private as u64,
        }
    } else {
        let mut ex = PROCESS_MEMORY_COUNTERS_EX {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: as above, with the older EX struct and its own size.
        let ok = unsafe {
            K32GetProcessMemoryInfo(
                handle.0,
                (&raw mut ex).cast::<PROCESS_MEMORY_COUNTERS>(),
                ex.cb,
            )
        };
        if ok.as_bool() {
            ex.PrivateUsage as u64
        } else {
            0
        }
    };
    Some(ProcessUsage {
        cpu_time_ns: cpu_100ns.saturating_mul(100),
        footprint_bytes: footprint,
    })
}

/// One row of the Toolhelp process snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessRow {
    pub pid: u32,
    /// The exe file name (`chrome.exe`).
    pub exe: String,
}

/// Every process on the machine (PID and exe file name).
#[allow(unsafe_code)]
pub(crate) fn processes() -> Vec<ProcessRow> {
    // SAFETY: plain call; the snapshot handle is owned by `OwnedHandle`.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let snapshot = OwnedHandle(snapshot);
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut out = Vec::new();
    // SAFETY: `snapshot` is a live process snapshot; `entry` is writable with `dwSize` set.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) }.is_ok();
    while more {
        out.push(ProcessRow {
            pid: entry.th32ProcessID,
            exe: from_wide_nul(&entry.szExeFile),
        });
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) }.is_ok();
    }
    out
}

/// The Remote Desktop session `pid` runs in (services run in session 0).
#[allow(unsafe_code)]
pub(crate) fn session_of(pid: u32) -> Option<u32> {
    let mut session = 0u32;
    // SAFETY: `session` is a valid out-pointer.
    unsafe { ProcessIdToSessionId(pid, &mut session) }.ok()?;
    Some(session)
}

/// PIDs of the processes in Launch's own session, i.e. the signed-in user's desktop.
pub(crate) fn own_pids() -> Vec<i32> {
    let Some(mine) = session_of(std::process::id()) else {
        return Vec::new();
    };
    processes()
        .into_iter()
        .filter(|p| p.pid != 0 && session_of(p.pid) == Some(mine))
        .filter_map(|p| i32::try_from(p.pid).ok())
        .collect()
}

/// Full Win32 path of `pid`'s executable.
#[allow(unsafe_code)]
pub(crate) fn image_path(pid: i32) -> Option<PathBuf> {
    let pid = u32::try_from(pid).ok().filter(|&p| p != 0)?;
    let handle = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()?;
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` writable UTF-16 units; the API writes at most that many and
    // stores the written length (without the NUL) back into `len`.
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    buf.truncate(len as usize);
    Some(PathBuf::from(OsString::from_wide(&buf)))
}

/// The short name of `pid`: its exe file name without `.exe` (`node`, `Code`).
pub(crate) fn process_name(pid: i32) -> Option<String> {
    image_path(pid).and_then(|p| exe_stem(&p))
}

/// The `FileDescription` from `exe`'s version resource ("Google Chrome"), in the first
/// language the file lists.
#[allow(unsafe_code)]
pub(crate) fn file_description(exe: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    let wide = to_wide(exe.as_os_str());
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call.
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` has exactly `size` writable bytes, as the API was told.
    unsafe { GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast()) }
        .ok()?;

    let query = |sub: &str| -> Option<&[u8]> {
        let sub = to_wide(std::ffi::OsStr::new(sub));
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: `data` is the version block GetFileVersionInfoW filled; on success `ptr`
        // points inside it (VerQueryValueW returns pointers into the block) for `len` units.
        let ok = unsafe {
            VerQueryValueW(
                data.as_ptr().cast(),
                PCWSTR(sub.as_ptr()),
                &mut ptr,
                &mut len,
            )
        };
        if !ok.as_bool() || ptr.is_null() {
            return None;
        }
        let start = (ptr as usize).checked_sub(data.as_ptr() as usize)?;
        data.get(start..)
            .map(|rest| &rest[..rest.len().min(len as usize * 2)])
    };

    let lang = query(r"\VarFileInfo\Translation")
        .filter(|t| t.len() >= 4)
        .map(|t| {
            let lang = u16::from_le_bytes([t[0], t[1]]);
            let page = u16::from_le_bytes([t[2], t[3]]);
            format!("{lang:04x}{page:04x}")
        });
    let candidates = lang
        .into_iter()
        .chain(["040904b0".to_owned(), "040904e4".to_owned()]);
    for code in candidates {
        let Some(bytes) = query(&format!(r"\StringFileInfo\{code}\FileDescription")) else {
            continue;
        };
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        let text = from_wide_nul(&units);
        let text = text.trim();
        if !text.is_empty() {
            return Some(text.to_owned());
        }
    }
    None
}

/// NUL-terminated UTF-16 copy of `s`.
pub(crate) fn to_wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}
