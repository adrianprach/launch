//! System commands (zero child processes).
//!
//! macOS: safe AppKit / Foundation APIs. Linux: logind over D-Bus for sleep, restart, shut down
//! and locking; Hyprland for logging out and closing windows; plain file removal for the trash.
//! Windows: Win32 through `launch_macos_ffi` (`LockWorkStation`, `SetSuspendState`,
//! `InitiateShutdownW`, `ExitWindowsEx`, `SHEmptyRecycleBinW`, `WM_CLOSE` to app windows).
//!
//! Power and Finder commands send standard Apple Events (`NSAppleEventDescriptor`) on a
//! short-lived background thread so a first-time macOS Automation permission prompt never
//! stalls the UI thread. Unit tests and headless runs record requests for [`take_requests`]
//! instead of touching the host OS.

use std::cell::RefCell;

use launch_core::SystemCommand;

/// One recorded system command request from a unit test or headless run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemCommandRequest {
    pub command: SystemCommand,
    pub immediate: bool,
}

thread_local! {
    static RECORDED: RefCell<Vec<SystemCommandRequest>> = const { RefCell::new(Vec::new()) };
}

/// Converts a 4-byte ASCII Apple Event code (e.g. `*b"aevt"`) to its big-endian `OSType`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) const fn four_cc(bytes: [u8; 4]) -> u32 {
    u32::from_be_bytes(bytes)
}

/// Executes `command` natively on macOS.
///
/// When `immediate` is `true` and `command.supports_immediate()` holds (`Log Out`, `Restart`,
/// `Shut Down`), macOS skips the confirmation prompt.
pub fn run(command: SystemCommand, immediate: bool) -> Result<(), String> {
    let immediate = immediate && command.supports_immediate();
    if cfg!(test) || rune::is_headless() {
        RECORDED.with(|r| {
            r.borrow_mut()
                .push(SystemCommandRequest { command, immediate });
        });
        return Ok(());
    }
    platform::run(command, immediate)
}

/// Whether `command` exists on this platform (the rest are hidden from search and Settings).
// The arms differ per platform; on one with none of them they would all read `false`.
#[allow(clippy::match_like_matches_macro)]
pub fn supported(command: SystemCommand) -> bool {
    match command {
        SystemCommand::LockScreen => cfg!(any(target_os = "linux", target_os = "windows")),
        SystemCommand::ScreenSaver | SystemCommand::HideAllApps => cfg!(target_os = "macos"),
        _ => true,
    }
}

/// Takes and clears the system command requests recorded during tests or headless runs.
#[allow(dead_code)]
pub fn take_requests() -> Vec<SystemCommandRequest> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

#[cfg(target_os = "macos")]
mod platform {
    use launch_core::SystemCommand;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace};
    use objc2_foundation::{NSAppleEventDescriptor, NSAppleEventSendOptions, NSString, NSURL};

    use super::four_cc;

    const SCREEN_SAVER_APP_PATH: &str = "/System/Library/CoreServices/ScreenSaverEngine.app";
    const LOGINWINDOW_BUNDLE_ID: &str = "com.apple.loginwindow";
    const FINDER_BUNDLE_ID: &str = "com.apple.finder";

    fn apple_event_spec(
        command: SystemCommand,
        immediate: bool,
    ) -> Option<(&'static str, [u8; 4], [u8; 4])> {
        match command {
            SystemCommand::LogOut => Some((
                LOGINWINDOW_BUNDLE_ID,
                *b"aevt",
                if immediate { *b"rlgo" } else { *b"logo" },
            )),
            SystemCommand::Restart => Some((
                LOGINWINDOW_BUNDLE_ID,
                *b"aevt",
                if immediate { *b"rest" } else { *b"rrst" },
            )),
            SystemCommand::ShutDown => Some((
                LOGINWINDOW_BUNDLE_ID,
                *b"aevt",
                if immediate { *b"shut" } else { *b"rsdn" },
            )),
            SystemCommand::Sleep => Some((LOGINWINDOW_BUNDLE_ID, *b"aevt", *b"slep")),
            SystemCommand::EmptyTrash => Some((FINDER_BUNDLE_ID, *b"fndr", *b"empt")),
            SystemCommand::ScreenSaver
            | SystemCommand::QuitAllApps
            | SystemCommand::HideAllApps
            | SystemCommand::LockScreen => None,
        }
    }

    fn for_each_other_regular_app(mut f: impl FnMut(&NSRunningApplication)) {
        autoreleasepool(|_| {
            let current = NSRunningApplication::currentApplication();
            let apps = NSWorkspace::sharedWorkspace().runningApplications();
            for app in apps.iter() {
                if app.activationPolicy() != NSApplicationActivationPolicy::Regular
                    || app.isTerminated()
                    || *app == *current
                {
                    continue;
                }
                f(&app);
            }
        });
    }

    pub(super) fn run(command: SystemCommand, immediate: bool) -> Result<(), String> {
        if let Some((bundle_id, event_class, event_id)) = apple_event_spec(command, immediate) {
            std::thread::Builder::new()
                .name("launch-system-cmd".to_owned())
                .spawn(move || {
                    autoreleasepool(|_| {
                        let target = NSAppleEventDescriptor::descriptorWithBundleIdentifier(
                            &NSString::from_str(bundle_id),
                        );
                        let event = NSAppleEventDescriptor::appleEventWithEventClass_eventID_targetDescriptor_returnID_transactionID(
                            four_cc(event_class),
                            four_cc(event_id),
                            Some(&target),
                            -1,
                            0,
                        );
                        let options = NSAppleEventSendOptions::NoReply
                            | NSAppleEventSendOptions::CanInteract
                            | NSAppleEventSendOptions::CanSwitchLayer;
                        let _ = event.sendEventWithOptions_timeout_error(options, 30.0);
                    });
                })
                .map_err(|err| format!("Failed to dispatch system command: {err}"))?;
            return Ok(());
        }

        match command {
            SystemCommand::ScreenSaver => autoreleasepool(|_| {
                let url = NSURL::fileURLWithPath(&NSString::from_str(SCREEN_SAVER_APP_PATH));
                if NSWorkspace::sharedWorkspace().openURL(&url) {
                    Ok(())
                } else {
                    Err("macOS couldn't start the screen saver.".to_owned())
                }
            }),
            SystemCommand::QuitAllApps => {
                for_each_other_regular_app(|app| {
                    let is_finder = app
                        .bundleIdentifier()
                        .is_some_and(|id| id.to_string() == FINDER_BUNDLE_ID);
                    if !is_finder {
                        let _ = app.terminate();
                    }
                });
                Ok(())
            }
            SystemCommand::HideAllApps => {
                for_each_other_regular_app(|app| {
                    let _ = app.hide();
                });
                Ok(())
            }
            SystemCommand::LockScreen => Err("Lock Screen isn't available on macOS.".to_owned()),
            SystemCommand::LogOut
            | SystemCommand::Restart
            | SystemCommand::ShutDown
            | SystemCommand::Sleep
            | SystemCommand::EmptyTrash => unreachable!("handled via Apple Events"),
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use launch_core::SystemCommand;
    use launch_macos_ffi::{PowerAction, PowerPermission, power, power_permission};

    /// Runs `f` on a short-lived thread (logind may wait for a polkit answer), logging errors.
    fn in_background(
        f: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        std::thread::Builder::new()
            .name("launch-system-cmd".to_owned())
            .spawn(move || {
                if let Err(err) = f() {
                    eprintln!("launch: system command: {err}");
                }
            })
            .map(|_| ())
            .map_err(|err| format!("Failed to dispatch system command: {err}"))
    }

    pub(super) fn run(command: SystemCommand, _immediate: bool) -> Result<(), String> {
        match command {
            SystemCommand::Sleep => power_command(PowerAction::Suspend, "sleep"),
            SystemCommand::Restart => power_command(PowerAction::Reboot, "restart"),
            SystemCommand::ShutDown => power_command(PowerAction::PowerOff, "shut down"),
            SystemCommand::LockScreen => in_background(lock),
            SystemCommand::LogOut => in_background(log_out),
            SystemCommand::EmptyTrash => in_background(empty_trash),
            // GNOME and most desktops give other apps no way to close windows cleanly.
            SystemCommand::QuitAllApps if crate::hyprland::socket().is_none() => {
                Err("Quit All Apps needs Hyprland for now.".to_owned())
            }
            SystemCommand::QuitAllApps => in_background(close_all_windows),
            SystemCommand::ScreenSaver | SystemCommand::HideAllApps => {
                Err("Not available on Linux.".to_owned())
            }
        }
    }

    /// Asks logind first (quick, no polkit wait) so a refusal shows in the launcher instead of
    /// nothing happening: "challenge" means polkit wants a password, which only works with a
    /// polkit agent running to ask for it.
    fn power_command(action: PowerAction, what: &'static str) -> Result<(), String> {
        match power_permission(action) {
            None => return Err(format!("Can't {what}: systemd-logind isn't reachable.")),
            Some(PowerPermission::No) => {
                return Err(format!(
                    "This computer doesn't let you {what} it from here."
                ));
            }
            Some(PowerPermission::Challenge) if !polkit_agent_running() => {
                return Err(format!(
                    "To {what}, logind wants your password (another session may be open), \
                     but no polkit agent is running. Start one, e.g. hyprpolkitagent."
                ));
            }
            Some(_) => {}
        }
        in_background(move || power(action))
    }

    /// Whether one of the user's processes is a polkit authentication agent
    /// (hyprpolkitagent, polkit-gnome/kde/mate agents, lxpolkit, soteria …).
    fn polkit_agent_running() -> bool {
        launch_macos_ffi::own_process_ids().into_iter().any(|pid| {
            launch_macos_ffi::process_name(pid).is_some_and(|name| {
                let name = name.to_ascii_lowercase();
                (name.contains("polkit") && name != "polkitd") || name == "soteria"
            })
        })
    }

    /// With an idle daemon running (hypridle, swayidle), logind's Lock reaches its locker;
    /// without one, Hyprland starts hyprlock when it's installed.
    fn lock() -> Result<(), String> {
        let idle_daemon = launch_macos_ffi::own_process_ids().into_iter().any(|pid| {
            launch_macos_ffi::process_name(pid)
                .is_some_and(|name| matches!(name.as_str(), "hypridle" | "swayidle"))
        });
        if !idle_daemon
            && crate::hyprland::socket().is_some()
            && launch_search::desktop_entries::on_path("hyprlock")
        {
            return crate::hyprland::run("hyprlock");
        }
        power(PowerAction::Lock)
    }

    /// Hyprland's `hyprshutdown` closes apps gracefully first when it's installed; otherwise
    /// Hyprland exits right away. On GNOME the session manager logs out.
    fn log_out() -> Result<(), String> {
        let Some(socket) = crate::hyprland::socket() else {
            if launch_macos_ffi::linux_session::has_gnome_session() {
                return launch_macos_ffi::linux_session::gnome_logout();
            }
            return Err("Log Out needs Hyprland or GNOME for now.".to_owned());
        };
        if launch_search::desktop_entries::on_path("hyprshutdown") {
            return crate::hyprland::run("hyprshutdown");
        }
        crate::hyprland::dispatch(&socket, "/dispatch hl.dsp.exit()")
    }

    fn close_all_windows() -> Result<(), String> {
        use crate::hyprland::windows::{WindowAction, act, windows};

        for window in windows() {
            act(&window.address, &WindowAction::Close)?;
        }
        Ok(())
    }

    /// Empties the freedesktop trash (`$XDG_DATA_HOME/Trash`): its files and their info.
    fn empty_trash() -> Result<(), String> {
        let trash = launch_core::xdg::data_home()
            .ok_or("No home folder.")?
            .join("Trash");
        super::empty_trash_at(&trash).map_err(|e| format!("Couldn't empty the trash: {e}"))
    }
}

/// Removes everything inside `trash/files` and `trash/info` (and the size cache), keeping the
/// folders themselves.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn empty_trash_at(trash: &std::path::Path) -> std::io::Result<()> {
    for sub in ["files", "info", "expunged"] {
        let Ok(entries) = std::fs::read_dir(trash.join(sub)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // `symlink_metadata`: a link to a folder is removed, never followed.
            let is_dir = std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
            if is_dir {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    match std::fs::remove_file(trash.join("directorysizes")) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Windows: power and session calls block (Sleep until the machine wakes, the Recycle Bin
/// while it empties), so they run on a short-lived thread. Windows doesn't ask before
/// restarting, shutting down or signing out, so Launch asks for a second ↵ as on Linux.
#[cfg(target_os = "windows")]
mod platform {
    use launch_core::SystemCommand;
    use launch_macos_ffi::{PowerAction, power};

    fn in_background(
        f: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        std::thread::Builder::new()
            .name("launch-system-cmd".to_owned())
            .spawn(move || {
                if let Err(err) = f() {
                    eprintln!("launch: system command: {err}");
                }
            })
            .map(|_| ())
            .map_err(|err| format!("Failed to dispatch system command: {err}"))
    }

    pub(super) fn run(command: SystemCommand, _immediate: bool) -> Result<(), String> {
        match command {
            // Quick and their errors are worth showing in the launcher.
            SystemCommand::LockScreen => power(PowerAction::Lock),
            SystemCommand::LogOut => power(PowerAction::LogOff),
            SystemCommand::Restart => power(PowerAction::Reboot),
            SystemCommand::ShutDown => power(PowerAction::PowerOff),
            SystemCommand::Sleep => in_background(|| power(PowerAction::Suspend)),
            SystemCommand::EmptyTrash => in_background(launch_macos_ffi::empty_recycle_bin),
            SystemCommand::QuitAllApps => {
                launch_macos_ffi::close_all_app_windows();
                Ok(())
            }
            SystemCommand::ScreenSaver | SystemCommand::HideAllApps => {
                Err("Not available on Windows.".to_owned())
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod platform {
    use launch_core::SystemCommand;

    pub(super) fn run(_command: SystemCommand, _immediate: bool) -> Result<(), String> {
        Err("System commands aren't supported on this platform yet.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_cc_matches_macos_apple_event_codes() {
        assert_eq!(four_cc(*b"aevt"), 0x6165_7674);
        assert_eq!(four_cc(*b"logo"), 0x6c6f_676f);
        assert_eq!(four_cc(*b"rlgo"), 0x726c_676f);
        assert_eq!(four_cc(*b"rrst"), 0x7272_7374);
        assert_eq!(four_cc(*b"rest"), 0x7265_7374);
        assert_eq!(four_cc(*b"rsdn"), 0x7273_646e);
        assert_eq!(four_cc(*b"shut"), 0x7368_7574);
        assert_eq!(four_cc(*b"slep"), 0x736c_6570);
        assert_eq!(four_cc(*b"fndr"), 0x666e_6472);
        assert_eq!(four_cc(*b"empt"), 0x656d_7074);
    }

    #[test]
    fn empty_trash_removes_contents_only() {
        let tmp = launch_core::test_support::TempDir::new("trash");
        let trash = tmp.join("Trash");
        std::fs::create_dir_all(trash.join("files/folder/inner")).unwrap();
        std::fs::create_dir_all(trash.join("info")).unwrap();
        std::fs::write(trash.join("files/a.txt"), b"x").unwrap();
        std::fs::write(trash.join("info/a.txt.trashinfo"), b"x").unwrap();
        std::fs::write(trash.join("directorysizes"), b"x").unwrap();
        empty_trash_at(&trash).unwrap();
        assert!(trash.join("files").is_dir() && trash.join("info").is_dir());
        assert_eq!(std::fs::read_dir(trash.join("files")).unwrap().count(), 0);
        assert_eq!(std::fs::read_dir(trash.join("info")).unwrap().count(), 0);
        assert!(!trash.join("directorysizes").exists());
        empty_trash_at(&tmp.join("missing")).unwrap();
    }

    #[test]
    fn platform_support() {
        assert!(supported(SystemCommand::Restart));
        assert_eq!(
            supported(SystemCommand::LockScreen),
            cfg!(any(target_os = "linux", target_os = "windows"))
        );
        assert_eq!(
            supported(SystemCommand::ScreenSaver),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn run_records_requests_in_test_mode_and_clamps_immediate() {
        let _ = take_requests();
        run(SystemCommand::Restart, false).unwrap();
        run(SystemCommand::Restart, true).unwrap();
        run(SystemCommand::Sleep, true).unwrap();

        assert_eq!(
            take_requests(),
            vec![
                SystemCommandRequest {
                    command: SystemCommand::Restart,
                    immediate: false,
                },
                SystemCommandRequest {
                    command: SystemCommand::Restart,
                    immediate: true,
                },
                SystemCommandRequest {
                    command: SystemCommand::Sleep,
                    immediate: false,
                },
            ]
        );
        assert!(take_requests().is_empty());
    }
}
