//! Linux services from systemd-logind on the system bus (zbus, no child process):
//!
//! - Display brightness for a built-in panel: read from `/sys/class/backlight/<name>/`
//!   (`brightness`, `max_brightness`), set through
//!   `org.freedesktop.login1.Session.SetBrightness("backlight", name, value)`. logind lets the
//!   user who owns the active session change it, so no udev rule, `video` group or sudo is
//!   needed. External monitors (DDC/CI) aren't handled; with no backlight device the notch
//!   says so.
//! - Caffeinate: `org.freedesktop.login1.Manager.Inhibit` blocks sleep (and idle, which
//!   hypridle and other idle daemons honour, when the display should stay on) for as long as
//!   the returned file descriptor stays open.
//! - Power: `Manager.Suspend` / `Reboot` / `PowerOff` (interactive, so polkit may ask), and
//!   `Session.Lock` for this session, which the idle daemon (hypridle, swayidle) answers by
//!   starting its locker.

use std::path::{Path, PathBuf};

const SYSFS: &str = "/sys/class/backlight";

/// An open logind inhibitor lock; dropping it closes the descriptor and releases the lock.
pub struct SleepInhibitor {
    _fd: std::os::fd::OwnedFd,
}

/// Blocks system sleep, and with `keep_display` also idle actions (screen blanking, locking,
/// idle suspend), until the returned lock is dropped. `None` without logind.
pub fn inhibit_sleep(keep_display: bool) -> Option<SleepInhibitor> {
    let conn = zbus::blocking::Connection::system().ok()?;
    let manager = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .ok()?;
    let what = if keep_display { "sleep:idle" } else { "sleep" };
    let fd: zbus::zvariant::OwnedFd = manager
        .call("Inhibit", &(what, "Launch", "Caffeinate", "block"))
        .ok()?;
    Some(SleepInhibitor { _fd: fd.into() })
}

/// What [`power`] asks logind for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Suspend,
    Reboot,
    PowerOff,
    /// Lock this session's screen.
    Lock,
}

/// Asks logind to suspend, reboot, power off or lock. Errors carry logind's message (for
/// example polkit refusing).
pub fn power(action: PowerAction) -> Result<(), String> {
    let conn = zbus::blocking::Connection::system().map_err(|e| e.to_string())?;
    let (path, interface, method) = match action {
        PowerAction::Suspend => ("/org/freedesktop/login1", "Manager", "Suspend"),
        PowerAction::Reboot => ("/org/freedesktop/login1", "Manager", "Reboot"),
        PowerAction::PowerOff => ("/org/freedesktop/login1", "Manager", "PowerOff"),
        PowerAction::Lock => ("/org/freedesktop/login1/session/auto", "Session", "Lock"),
    };
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        path,
        format!("org.freedesktop.login1.{interface}"),
    )
    .map_err(|e| e.to_string())?;
    let reply = if action == PowerAction::Lock {
        proxy.call_method(method, &())
    } else {
        // `interactive = true`: polkit may ask the user instead of refusing.
        proxy.call_method(method, &(true,))
    };
    reply.map(|_| ()).map_err(|e| e.to_string())
}

/// What logind answers for a power action right now (`CanPowerOff`, `CanReboot`,
/// `CanSuspend`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerPermission {
    Yes,
    /// Allowed after polkit asks for a password (for example while another session is open).
    Challenge,
    /// Not allowed, or not supported by this machine.
    No,
}

/// Asks logind whether [`power`] would be allowed. `None` without logind. Quick: it never
/// waits for polkit.
pub fn power_permission(action: PowerAction) -> Option<PowerPermission> {
    let method = match action {
        PowerAction::Suspend => "CanSuspend",
        PowerAction::Reboot => "CanReboot",
        PowerAction::PowerOff => "CanPowerOff",
        PowerAction::Lock => return Some(PowerPermission::Yes),
    };
    let conn = zbus::blocking::Connection::system().ok()?;
    let manager = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .ok()?;
    let answer: String = manager.call(method, &()).ok()?;
    Some(permission_from(&answer))
}

fn permission_from(answer: &str) -> PowerPermission {
    match answer {
        "yes" => PowerPermission::Yes,
        "challenge" => PowerPermission::Challenge,
        _ => PowerPermission::No,
    }
}

/// One backlight device: its sysfs name and the raw scale.
#[derive(Clone, Debug, PartialEq)]
struct Device {
    name: String,
    current: u32,
    max: u32,
}

fn read_u32(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// Firmware and platform interfaces are preferred over raw ones, as the kernel docs advise.
fn kind_rank(dir: &Path) -> u8 {
    match std::fs::read_to_string(dir.join("type"))
        .unwrap_or_default()
        .trim()
    {
        "firmware" => 0,
        "platform" => 1,
        _ => 2,
    }
}

fn device_in(root: &Path) -> Option<Device> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort_by_key(|d| (kind_rank(d), d.clone()));
    dirs.into_iter().find_map(|dir| {
        let max = read_u32(&dir.join("max_brightness")).filter(|m| *m > 0)?;
        let current = read_u32(&dir.join("brightness"))?;
        Some(Device {
            name: dir.file_name()?.to_str()?.to_owned(),
            current: current.min(max),
            max,
        })
    })
}

pub(crate) fn brightness() -> Option<f32> {
    let d = device_in(Path::new(SYSFS))?;
    Some(d.current as f32 / d.max as f32)
}

/// Raw value for `level`, never fully dark (1 at least) so the screen stays readable.
fn raw_for(level: f32, max: u32) -> u32 {
    ((level.clamp(0.0, 1.0) * max as f32).round() as u32).clamp(1, max)
}

pub(crate) fn set_brightness(level: f32) -> bool {
    let Some(d) = device_in(Path::new(SYSFS)) else {
        return false;
    };
    let Ok(conn) = zbus::blocking::Connection::system() else {
        return false;
    };
    let Ok(session) = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.login1",
        "/org/freedesktop/login1/session/auto",
        "org.freedesktop.login1.Session",
    ) else {
        return false;
    };
    session
        .call_method(
            "SetBrightness",
            &("backlight", d.name.as_str(), raw_for(level, d.max)),
        )
        .is_ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn power_permission_answers() {
        assert_eq!(permission_from("yes"), PowerPermission::Yes);
        assert_eq!(permission_from("challenge"), PowerPermission::Challenge);
        assert_eq!(permission_from("no"), PowerPermission::No);
        assert_eq!(permission_from("na"), PowerPermission::No);
    }

    use super::*;

    /// Talks to the real logind: `cargo test -p launch-macos-ffi -- --ignored live_inhibit`.
    #[test]
    #[ignore = "takes a logind inhibitor lock on the running system"]
    fn live_inhibit_lock_is_listed_until_dropped() {
        let lock = inhibit_sleep(true).expect("logind");
        let listed = std::fs::read_dir("/run/systemd/inhibit")
            .map(|d| d.count())
            .unwrap_or(0);
        assert!(listed > 0, "logind keeps a file per inhibitor");
        drop(lock);
    }

    #[test]
    fn picks_the_firmware_device_and_scales() {
        let tmp = launch_core::test_support::TempDir::new("backlight");
        let root = tmp.path().to_path_buf();
        for (name, kind, cur, max) in [
            ("acpi_video0", "firmware", "30", "60"),
            ("intel_backlight", "raw", "100", "1000"),
            ("broken", "firmware", "5", "0"),
        ] {
            let dir = root.join(name);
            std::fs::create_dir_all(&dir).expect("dir");
            std::fs::write(dir.join("type"), kind).expect("type");
            std::fs::write(dir.join("brightness"), cur).expect("cur");
            std::fs::write(dir.join("max_brightness"), max).expect("max");
        }
        let d = device_in(&root).expect("device");
        assert_eq!(
            d,
            Device {
                name: "acpi_video0".into(),
                current: 30,
                max: 60
            }
        );
        assert_eq!(device_in(&root.join("missing")), None);
        assert_eq!(raw_for(0.5, 60), 30);
        assert_eq!(raw_for(0.0, 60), 1);
        assert_eq!(raw_for(2.0, 60), 60);
    }
}
