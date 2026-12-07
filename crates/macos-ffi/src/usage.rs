//! Read-only CPU and memory counters for the System Monitor (signed off in WS "System
//! Monitor"): `host_statistics` (`HOST_CPU_LOAD_INFO`), `host_statistics64` (`HOST_VM_INFO64`)
//! and `proc_pid_rusage` (`RUSAGE_INFO_V2`). Plain syscalls on caller-owned buffers: no
//! callbacks, no retained state beyond the host port and timebase, safe from any thread.

// libc marks its mach bindings deprecated in favour of the `mach2` crate; they are the same
// stable kernel ABI, and one more dependency is not worth two symbols.
#![allow(deprecated)]

use std::sync::OnceLock;

use objc2_foundation::NSProcessInfo;

use crate::{CpuTicks, MemoryUsage, ProcessUsage};

/// The host port, taken once and kept for the life of the process (one send right, never
/// released, so repeated samples do not leak a right each).
fn host() -> libc::mach_port_t {
    static HOST: OnceLock<libc::mach_port_t> = OnceLock::new();
    // SAFETY: `mach_host_self` takes no arguments and returns a send right to this host.
    #[allow(unsafe_code)]
    *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
}

/// `mach_absolute_time` units → nanoseconds. `proc_pid_rusage` reports CPU times in these
/// units on Apple Silicon (125/3) and 1/1 on Intel.
fn timebase() -> (u64, u64) {
    static TIMEBASE: OnceLock<(u64, u64)> = OnceLock::new();
    *TIMEBASE.get_or_init(|| {
        let mut info = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: `info` is a live, correctly sized out-parameter.
        #[allow(unsafe_code)]
        let status = unsafe { libc::mach_timebase_info(&mut info) };
        if status == 0 && info.numer > 0 && info.denom > 0 {
            (u64::from(info.numer), u64::from(info.denom))
        } else {
            (1, 1)
        }
    })
}

fn page_size() -> u64 {
    // SAFETY: `vm_page_size` is a read-only global the kernel sets before `main`.
    #[allow(unsafe_code)]
    let size = unsafe { libc::vm_page_size };
    (size as u64).max(4096)
}

pub(crate) fn cpu_ticks() -> Option<CpuTicks> {
    let mut info = libc::host_cpu_load_info {
        cpu_ticks: [0; libc::CPU_STATE_MAX as usize],
    };
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: `info` is a `host_cpu_load_info` and `count` holds its size in `integer_t`s,
    // so the kernel writes at most that many words into it.
    #[allow(unsafe_code)]
    let status = unsafe {
        libc::host_statistics(
            host(),
            libc::HOST_CPU_LOAD_INFO,
            (&raw mut info).cast(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    let t = info.cpu_ticks.map(u64::from);
    let idle = t[libc::CPU_STATE_IDLE as usize];
    let total: u64 = t.iter().sum();
    Some(CpuTicks {
        busy: total - idle,
        total,
    })
}

pub(crate) fn memory() -> Option<MemoryUsage> {
    // SAFETY: an all-zero `vm_statistics64` is a valid value (plain integers).
    #[allow(unsafe_code)]
    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = libc::HOST_VM_INFO64_COUNT;
    // SAFETY: `stats` is a `vm_statistics64` and `count` holds its size in `integer_t`s, so
    // the kernel writes at most that many words into it.
    #[allow(unsafe_code)]
    let status = unsafe {
        libc::host_statistics64(
            host(),
            libc::HOST_VM_INFO64,
            (&raw mut stats).cast(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    let page = page_size();
    // Activity Monitor's "Memory Used": app memory + wired + compressed.
    let app = u64::from(stats.internal_page_count).saturating_sub(u64::from(stats.purgeable_count));
    let used_pages = app + u64::from(stats.wire_count) + u64::from(stats.compressor_page_count);
    Some(MemoryUsage {
        used_bytes: used_pages * page,
        total_bytes: NSProcessInfo::processInfo().physicalMemory(),
    })
}

pub(crate) fn process(pid: i32) -> Option<ProcessUsage> {
    // SAFETY: an all-zero `rusage_info_v2` is a valid value (plain integers and bytes).
    #[allow(unsafe_code)]
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: `RUSAGE_INFO_V2` tells the kernel the buffer is a `rusage_info_v2`, which `info`
    // is; the API takes it as `rusage_info_t *` by convention. Unknown or foreign PIDs fail
    // with -1 and leave `info` untouched.
    #[allow(unsafe_code)]
    let status =
        unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&raw mut info).cast()) };
    if status != 0 {
        return None;
    }
    let (numer, denom) = timebase();
    let ticks = u128::from(info.ri_user_time) + u128::from(info.ri_system_time);
    Some(ProcessUsage {
        cpu_time_ns: (ticks * u128::from(numer) / u128::from(denom)) as u64,
        footprint_bytes: info.ri_phys_footprint,
    })
}
