//! The ⌘K entries an app gets beyond opening it: what right-clicking its icon in a dock or
//! app menu offers.
//!
//! - Linux: the actions the app lists in its `.desktop` file (New Private Window, New Document …).
//! - macOS and Windows: no system API hands another app's Dock menu or jump list to Launch, so
//!   browsers with command-line switches for it get New Window and New Private Window.
//! - Everywhere: Quit, while the app has windows open (on Linux, on Hyprland).

use std::path::{Path, PathBuf};

use crate::processes::{self, ProcessEntry};

/// One extra entry for an app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppAction {
    pub label: String,
    pub run: AppActionRun,
}

#[derive(Clone, Debug, PartialEq, Eq)]
// Each platform makes only some of these.
#[allow(dead_code)]
pub(crate) enum AppActionRun {
    /// The `.desktop` file's action with this id.
    Desktop { path: PathBuf, id: String },
    /// The app (an `.app`, or an `.exe`) started with one switch. Browsers pass it on to the
    /// copy already running.
    Switch { app: PathBuf, switch: &'static str },
    /// Asks the running app to quit; it may ask to save first.
    Quit(Vec<ProcessEntry>),
}

/// The extra entries for the app at `path`, in menu order. Reads the app's file and the window
/// list, so call it when the menu opens rather than on every frame.
pub(crate) fn for_app(path: &Path) -> Vec<AppAction> {
    let mut actions = own_actions(path);
    let has_quit = actions.iter().any(
        |a| matches!(&a.run, AppActionRun::Desktop { id, .. } if id.eq_ignore_ascii_case("quit")),
    );
    // The Dock has no Quit for Finder either: macOS starts it again.
    let is_finder = cfg!(target_os = "macos") && path.ends_with("Finder.app");
    if !has_quit && !is_finder {
        let running = processes::running_at(&program_of(path));
        if !running.is_empty() {
            actions.push(AppAction {
                label: "Quit".to_owned(),
                run: AppActionRun::Quit(running),
            });
        }
    }
    actions
}

#[cfg(target_os = "linux")]
fn own_actions(path: &Path) -> Vec<AppAction> {
    use launch_search::desktop_entries::{DesktopEntry, locale_fallbacks};
    if path.extension().is_none_or(|e| e != "desktop") {
        return Vec::new();
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| DesktopEntry::parse(&text, &locale_fallbacks()))
        .map(|entry| entry.actions)
        .unwrap_or_default()
        .into_iter()
        .map(|action| AppAction {
            label: action.name,
            run: AppActionRun::Desktop {
                path: path.to_path_buf(),
                id: action.id,
            },
        })
        .collect()
}

#[cfg(not(target_os = "linux"))]
fn own_actions(path: &Path) -> Vec<AppAction> {
    // A shortcut with its own arguments is a web app or a profile, not the plain browser.
    #[cfg(target_os = "windows")]
    if shortcut(path).is_some_and(|link| !link.arguments.trim().is_empty()) {
        return Vec::new();
    }
    let app = program_of(path);
    let Some(name) = app.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    browser_switches(name)
        .into_iter()
        .flatten()
        .map(|(label, switch)| AppAction {
            label: label.to_owned(),
            run: AppActionRun::Switch {
                app: app.clone(),
                switch,
            },
        })
        .collect()
}

/// What a running app's process is matched by: a Windows shortcut's target, else the path itself.
fn program_of(path: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    if let Some(target) = shortcut(path).and_then(|link| link.target) {
        return target;
    }
    path.to_path_buf()
}

#[cfg(target_os = "windows")]
fn shortcut(path: &Path) -> Option<launch_search::windows_apps::LinkTarget> {
    path.extension().filter(|e| e.eq_ignore_ascii_case("lnk"))?;
    let bytes = std::fs::read(path).ok()?;
    launch_search::windows_apps::parse_lnk(&bytes, &|name| std::env::var(name).ok())
}

/// The menu label and switch for a new window and a private one, for a browser named `name`:
/// its `.app` on macOS, its `.exe` on Windows, without the extension.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn browser_switches(name: &str) -> Option<[(&'static str, &'static str); 2]> {
    let private = match name.to_lowercase().as_str() {
        "google chrome"
        | "google chrome beta"
        | "google chrome dev"
        | "google chrome canary"
        | "chromium"
        | "chrome" => ("New Incognito Window", "--incognito"),
        "brave browser" | "brave" | "vivaldi" => ("New Private Window", "--incognito"),
        "microsoft edge" | "msedge" => ("New InPrivate Window", "--inprivate"),
        "opera" => ("New Private Window", "--private"),
        "firefox"
        | "firefox developer edition"
        | "firefox nightly"
        | "zen"
        | "zen browser"
        | "librewolf"
        | "waterfox" => ("New Private Window", "--private-window"),
        _ => return None,
    };
    Some([("New Window", "--new-window"), private])
}

/// Runs an action. Tests and headless runs start nothing.
pub(crate) fn run(action: &AppActionRun) -> Result<(), String> {
    match action {
        AppActionRun::Quit(entries) => entries
            .iter()
            .try_for_each(|entry| processes::terminate_entry(entry, false)),
        _ if cfg!(test) || rune::is_headless() => Ok(()),
        #[cfg(target_os = "linux")]
        AppActionRun::Desktop { path, id } => {
            crate::desktop_launch::launch_desktop_action(path, id);
            Ok(())
        }
        #[cfg(target_os = "macos")]
        AppActionRun::Switch { app, switch } => {
            open_with_switch(app, switch);
            Ok(())
        }
        #[cfg(target_os = "windows")]
        AppActionRun::Switch { app, switch } => {
            launch_macos_ffi::shell_open(switch.as_ref(), Some(app.as_os_str()))
        }
        #[allow(unreachable_patterns)]
        _ => Ok(()),
    }
}

/// Starts a second copy of the app with `switch`, as `open -n --args` does: macOS gives
/// arguments only to a new copy, and browsers hand them to the one already running.
#[cfg(target_os = "macos")]
fn open_with_switch(app: &Path, switch: &str) {
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSArray, NSString, NSURL};

    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&app.to_string_lossy()));
        let config = NSWorkspaceOpenConfiguration::configuration();
        config.setArguments(&NSArray::from_retained_slice(&[NSString::from_str(switch)]));
        config.setCreatesNewApplicationInstance(true);
        NSWorkspace::sharedWorkspace()
            .openApplicationAtURL_configuration_completionHandler(&url, &config, None);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browsers_get_their_own_private_switch() {
        let private = |name| browser_switches(name).map(|[_, private]| private);
        assert_eq!(
            private("Google Chrome"),
            Some(("New Incognito Window", "--incognito"))
        );
        assert_eq!(
            private("msedge"),
            Some(("New InPrivate Window", "--inprivate"))
        );
        assert_eq!(
            private("Firefox"),
            Some(("New Private Window", "--private-window"))
        );
        assert_eq!(private("Safari"), None);
        assert_eq!(private("chrome_proxy"), None);
    }

    #[test]
    fn a_running_app_can_be_quit() {
        let music = Path::new("/System/Applications/Music.app");
        let actions = for_app(music);
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].label, "Quit");
        processes::take_requests();
        run(&actions[0].run).unwrap();
        assert_eq!(
            processes::take_requests(),
            [processes::TerminateRequest {
                pid: 733,
                force: false
            }]
        );
        assert!(for_app(Path::new("/Applications/Not Running.app")).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_actions_come_from_the_apps_own_file() {
        let tmp = launch_core::test_support::TempDir::new("app-actions");
        let path = tmp.path().join("browser.desktop");
        std::fs::write(
            &path,
            "[Desktop Entry]\nType=Application\nName=Browser\nExec=browser\nActions=private;\n\
             [Desktop Action private]\nName=New Private Window\nExec=browser --private\n",
        )
        .unwrap();
        assert_eq!(
            for_app(&path),
            [AppAction {
                label: "New Private Window".to_owned(),
                run: AppActionRun::Desktop {
                    path: path.clone(),
                    id: "private".to_owned()
                }
            }]
        );
    }
}
