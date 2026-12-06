//! Native macOS system commands using safe AppKit / Foundation APIs (zero child processes).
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
            | SystemCommand::HideAllApps => None,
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
            SystemCommand::LogOut
            | SystemCommand::Restart
            | SystemCommand::ShutDown
            | SystemCommand::Sleep
            | SystemCommand::EmptyTrash => unreachable!("handled via Apple Events"),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use launch_core::SystemCommand;

    pub(super) fn run(_command: SystemCommand, _immediate: bool) -> Result<(), String> {
        Err("System commands are only supported on macOS.".to_owned())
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
