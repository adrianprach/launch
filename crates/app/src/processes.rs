//! Running-application listing and termination for the Kill Process command.
//!
//! Uses `NSWorkspace.runningApplications` and `NSRunningApplication.terminate` /
//! `forceTerminate` only: safe AppKit, zero child processes, no `kill(2)`. That limits the list
//! to apps and bundled agents in the user's session (what Activity Monitor calls "Applications"
//! plus menu-bar and background helpers); bare Unix daemons are out of reach by design.
//!
//! Unit tests and headless runs get a fixed sample list and record termination requests for
//! [`take_requests`] instead of touching the host OS.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

/// One running application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProcessEntry {
    pub pid: i32,
    pub name: String,
    pub bundle_id: Option<String>,
    /// The `.app` (or other bundle) path, used for the icon and Reveal in Finder.
    pub bundle_path: Option<PathBuf>,
    /// Menu-bar or background-only app (`activationPolicy` other than `Regular`).
    pub background: bool,
}

/// One recorded termination request from a unit test or headless run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TerminateRequest {
    pub pid: i32,
    pub force: bool,
}

thread_local! {
    static RECORDED: RefCell<Vec<TerminateRequest>> = const { RefCell::new(Vec::new()) };
}

/// Bundles whose termination would take the whole session down with them.
const PROTECTED_BUNDLE_IDS: &[&str] = &["com.apple.loginwindow"];

pub(crate) fn is_protected(bundle_id: Option<&str>) -> bool {
    bundle_id.is_some_and(|id| PROTECTED_BUNDLE_IDS.contains(&id))
}

fn simulated() -> bool {
    cfg!(test) || rune::is_headless()
}

/// Running applications other than Launch itself, foreground apps first, each group sorted by
/// name.
pub(crate) fn list() -> Vec<ProcessEntry> {
    let mut entries = if simulated() {
        sample_entries()
    } else {
        platform::list()
    };
    entries.retain(|e| !e.name.trim().is_empty() && !is_protected(e.bundle_id.as_deref()));
    sort_entries(&mut entries);
    entries
}

pub(crate) fn sort_entries(entries: &mut [ProcessEntry]) {
    entries.sort_by(|a, b| {
        a.background
            .cmp(&b.background)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then(a.pid.cmp(&b.pid))
    });
}

/// Asks the app with `pid` to quit (`force == false`, it may prompt to save) or kills it
/// outright (`force == true`).
pub(crate) fn terminate(pid: i32, force: bool) -> Result<(), String> {
    if simulated() {
        RECORDED.with(|r| r.borrow_mut().push(TerminateRequest { pid, force }));
        return Ok(());
    }
    platform::terminate(pid, force)
}

/// Takes and clears the termination requests recorded during tests or headless runs.
#[allow(dead_code)]
pub(crate) fn take_requests() -> Vec<TerminateRequest> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

// ----- usage sampling ------------------------------------------------------------------------

/// One app's usage over the last sampling interval.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AppUsage {
    /// Percent of one core (Activity Monitor's "% CPU", so it can exceed 100); `None` until
    /// two samples exist.
    pub cpu_percent: Option<f32>,
    pub memory_bytes: u64,
}

/// What the System Monitor shows: system-wide CPU and memory plus each app's usage.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct UsageSnapshot {
    pub cpu_percent: Option<f32>,
    pub memory: Option<launch_macos_ffi::MemoryUsage>,
    pub apps: HashMap<i32, AppUsage>,
}

/// Remembers the previous counters so each sample can turn cumulative CPU time into a rate.
#[derive(Default)]
pub(crate) struct UsageSampler {
    last_at: Option<Instant>,
    last_cpu: Option<launch_macos_ffi::CpuTicks>,
    last_proc: HashMap<i32, u64>,
}

impl UsageSampler {
    /// Reads current counters for the system and `pids`.
    pub(crate) fn sample(&mut self, pids: impl IntoIterator<Item = i32>) -> UsageSnapshot {
        if simulated() {
            return sample_usage(pids);
        }
        let now = Instant::now();
        let elapsed_ns = self
            .last_at
            .map(|t| now.duration_since(t).as_nanos() as u64)
            .filter(|&ns| ns > 0);

        let cpu = launch_macos_ffi::cpu_ticks();
        let cpu_percent = match (self.last_cpu, cpu) {
            (Some(prev), Some(cur)) => system_cpu_percent(prev, cur),
            _ => None,
        };

        let mut apps = HashMap::new();
        let mut proc_times = HashMap::new();
        for pid in pids {
            let Some(usage) = launch_macos_ffi::process_usage(pid) else {
                continue;
            };
            let cpu_percent = match (self.last_proc.get(&pid), elapsed_ns) {
                (Some(&prev), Some(ns)) => Some(process_cpu_percent(prev, usage.cpu_time_ns, ns)),
                _ => None,
            };
            proc_times.insert(pid, usage.cpu_time_ns);
            apps.insert(
                pid,
                AppUsage {
                    cpu_percent,
                    memory_bytes: usage.footprint_bytes,
                },
            );
        }

        self.last_at = Some(now);
        self.last_cpu = cpu;
        self.last_proc = proc_times;
        UsageSnapshot {
            cpu_percent,
            memory: launch_macos_ffi::memory_usage(),
            apps,
        }
    }
}

/// Share of all cores busy between two tick samples, 0..=100.
pub(crate) fn system_cpu_percent(
    prev: launch_macos_ffi::CpuTicks,
    cur: launch_macos_ffi::CpuTicks,
) -> Option<f32> {
    let total = cur.total.checked_sub(prev.total).filter(|&t| t > 0)?;
    let busy = cur.busy.saturating_sub(prev.busy).min(total);
    Some(busy as f32 / total as f32 * 100.0)
}

/// Percent of one core a process used: CPU time gained over wall time elapsed.
pub(crate) fn process_cpu_percent(prev_ns: u64, cur_ns: u64, elapsed_ns: u64) -> f32 {
    cur_ns.saturating_sub(prev_ns) as f32 / elapsed_ns.max(1) as f32 * 100.0
}

/// `412 MB`, `1.4 GB`.
pub(crate) fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

fn sample_usage(pids: impl IntoIterator<Item = i32>) -> UsageSnapshot {
    const MB: u64 = 1024 * 1024;
    let apps = pids
        .into_iter()
        .map(|pid| {
            let (cpu, mem) = match pid {
                612 => (18.4, 1_240 * MB),
                733 => (2.1, 310 * MB),
                745 => (0.3, 96 * MB),
                801 => (41.7, 88 * MB),
                420 => (0.8, 182 * MB),
                433 => (1.2, 64 * MB),
                451 => (0.0, 52 * MB),
                _ => (0.0, 24 * MB),
            };
            (
                pid,
                AppUsage {
                    cpu_percent: Some(cpu),
                    memory_bytes: mem,
                },
            )
        })
        .collect();
    UsageSnapshot {
        cpu_percent: Some(23.0),
        memory: Some(launch_macos_ffi::MemoryUsage {
            used_bytes: 11 * 1024 * MB + 300 * MB,
            total_bytes: 16 * 1024 * MB,
        }),
        apps,
    }
}

fn sample_entries() -> Vec<ProcessEntry> {
    let app = |pid: i32, name: &str, id: &str, path: &str, background: bool| ProcessEntry {
        pid,
        name: name.to_owned(),
        bundle_id: Some(id.to_owned()),
        bundle_path: Some(PathBuf::from(path)),
        background,
    };
    vec![
        app(
            612,
            "Safari",
            "com.apple.Safari",
            "/Applications/Safari.app",
            false,
        ),
        app(
            733,
            "Music",
            "com.apple.Music",
            "/System/Applications/Music.app",
            false,
        ),
        app(
            745,
            "Notes",
            "com.apple.Notes",
            "/System/Applications/Notes.app",
            false,
        ),
        app(
            801,
            "Terminal",
            "com.apple.Terminal",
            "/System/Applications/Utilities/Terminal.app",
            false,
        ),
        app(
            420,
            "Finder",
            "com.apple.finder",
            "/System/Library/CoreServices/Finder.app",
            false,
        ),
        app(
            433,
            "Control Center",
            "com.apple.controlcenter",
            "/System/Library/CoreServices/ControlCenter.app",
            true,
        ),
        app(
            451,
            "Spotlight",
            "com.apple.Spotlight",
            "/System/Library/CoreServices/Spotlight.app",
            true,
        ),
        app(
            399,
            "loginwindow",
            "com.apple.loginwindow",
            "/System/Library/CoreServices/loginwindow.app",
            true,
        ),
    ]
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;

    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};

    use super::ProcessEntry;

    pub(super) fn list() -> Vec<ProcessEntry> {
        autoreleasepool(|_| {
            let current_pid = NSRunningApplication::currentApplication().processIdentifier();
            NSWorkspace::sharedWorkspace()
                .runningApplications()
                .iter()
                .filter(|app| !app.isTerminated() && app.processIdentifier() != current_pid)
                .filter_map(|app| {
                    let name = app.localizedName()?.to_string();
                    let bundle_path = app
                        .bundleURL()
                        .and_then(|url| url.path())
                        .map(|p| PathBuf::from(p.to_string()));
                    Some(ProcessEntry {
                        pid: app.processIdentifier(),
                        name,
                        bundle_id: app.bundleIdentifier().map(|id| id.to_string()),
                        bundle_path,
                        background: app.activationPolicy()
                            != NSApplicationActivationPolicy::Regular,
                    })
                })
                .collect()
        })
    }

    pub(super) fn terminate(pid: i32, force: bool) -> Result<(), String> {
        autoreleasepool(|_| {
            let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            else {
                // Already gone: that is what the user wanted.
                return Ok(());
            };
            if super::is_protected(app.bundleIdentifier().map(|id| id.to_string()).as_deref()) {
                return Err("Launch won't quit loginwindow.".to_owned());
            }
            let sent = if force {
                app.forceTerminate()
            } else {
                app.terminate()
            };
            if sent || app.isTerminated() {
                Ok(())
            } else {
                let name = app
                    .localizedName()
                    .map_or_else(|| format!("PID {pid}"), |n| n.to_string());
                Err(format!("macOS refused to quit {name}."))
            }
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::ProcessEntry;

    pub(super) fn list() -> Vec<ProcessEntry> {
        Vec::new()
    }

    pub(super) fn terminate(_pid: i32, _force: bool) -> Result<(), String> {
        Err("Kill Process is only supported on macOS.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_puts_foreground_apps_first_and_hides_loginwindow() {
        let entries = list();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Finder",
                "Music",
                "Notes",
                "Safari",
                "Terminal",
                "Control Center",
                "Spotlight"
            ]
        );
        assert!(!names.contains(&"loginwindow"));
    }

    #[test]
    fn cpu_percent_math() {
        use launch_macos_ffi::CpuTicks;
        let prev = CpuTicks {
            busy: 100,
            total: 1_000,
        };
        let cur = CpuTicks {
            busy: 350,
            total: 2_000,
        };
        assert_eq!(system_cpu_percent(prev, cur), Some(25.0));
        assert_eq!(system_cpu_percent(cur, cur), None, "no time passed");
        // 1.5 s of CPU in 1 s of wall time: one and a half cores.
        assert_eq!(
            process_cpu_percent(500_000_000, 2_000_000_000, 1_000_000_000),
            150.0
        );
        assert_eq!(
            process_cpu_percent(10, 5, 100),
            0.0,
            "pid reuse never goes negative"
        );
    }

    #[test]
    fn formats_bytes_like_activity_monitor() {
        assert_eq!(format_bytes(96 * 1024 * 1024), "96 MB");
        assert_eq!(format_bytes(1_240 * 1024 * 1024), "1.2 GB");
        assert_eq!(format_bytes(512 * 1024), "512 KB");
    }

    #[test]
    fn terminate_records_requests_in_test_mode() {
        let _ = take_requests();
        terminate(612, false).unwrap();
        terminate(733, true).unwrap();
        assert_eq!(
            take_requests(),
            [
                TerminateRequest {
                    pid: 612,
                    force: false
                },
                TerminateRequest {
                    pid: 733,
                    force: true
                },
            ]
        );
        assert!(take_requests().is_empty());
    }
}
