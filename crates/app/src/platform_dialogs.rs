use std::path::PathBuf;

/// Opens a native file picker and returns the selected file path, if confirmed.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn pick_file(title: &str) -> Option<PathBuf> {
    if cfg!(test) || rune::is_headless() {
        return None;
    }
    platform::pick_file(title)
}

/// Opens a native file picker allowing multiple files and returns all selected paths.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn pick_files(title: &str) -> Vec<PathBuf> {
    if cfg!(test) || rune::is_headless() {
        return Vec::new();
    }
    platform::pick_files(title)
}

/// Opens a native folder picker and returns the selected directory path, if confirmed.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    if cfg!(test) || rune::is_headless() {
        return None;
    }
    platform::pick_folder(title)
}

/// Opens a native application picker starting in `/Applications`.
///
/// Returns `(bundle_id, display_name)` for the selected `.app` bundle, or `None` if cancelled or
/// if the chosen item does not have a bundle identifier. macOS only: see [`app_dialog`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn pick_application(title: &str) -> Option<(String, String)> {
    if cfg!(test) || rune::is_headless() {
        return None;
    }
    platform::pick_application(title)
}

/// Finds the installed `.app` bundle for `bundle_id` through Launch Services (NSWorkspace, no
/// child process). Returns `None` in unit tests so results never depend on the machine.
pub fn locate_application(bundle_id: &str) -> Option<PathBuf> {
    if cfg!(test) || bundle_id.trim().is_empty() {
        return None;
    }
    platform::locate_application(bundle_id)
}

/// The file dialog for choosing an application where there is no native picker: an `.exe` on
/// Windows, a `.desktop` file on Linux.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub fn app_dialog(title: &str) -> rune::FileDialogOptions {
    let extension = if cfg!(target_os = "linux") {
        "desktop"
    } else {
        "exe"
    };
    let directory = cfg!(target_os = "linux").then(|| PathBuf::from("/usr/share/applications"));
    rune::FileDialogOptions {
        title: title.to_owned(),
        directory: directory.filter(|d| d.is_dir()),
        ..rune::FileDialogOptions::default()
    }
    .filter("Applications", &[extension])
}

/// What a quicklink keeps for the app at `path`: how to open it, and its name.
pub fn picked_app(path: &std::path::Path) -> (String, String) {
    let shown = path.display().to_string();
    let entry_name = path
        .extension()
        .is_some_and(|e| e == "desktop")
        .then(|| std::fs::read_to_string(path).ok())
        .flatten()
        .and_then(|text| {
            launch_search::desktop_entries::DesktopEntry::parse(
                &text,
                &launch_search::desktop_entries::locale_fallbacks(),
            )
        })
        .map(|entry| entry.name);
    let name = entry_name
        .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| shown.clone());
    (shown, name)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::PathBuf;

    use objc2::MainThreadMarker;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel, NSWorkspace};
    use objc2_foundation::{NSBundle, NSString, NSURL};

    pub(super) fn locate_application(bundle_id: &str) -> Option<PathBuf> {
        autoreleasepool(|_| {
            NSWorkspace::sharedWorkspace()
                .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_id))?
                .path()
                .map(|path| PathBuf::from(path.to_string()))
        })
    }

    pub(super) fn pick_file(title: &str) -> Option<PathBuf> {
        let mtm = MainThreadMarker::new()?;
        autoreleasepool(|_| {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setTitle(Some(&NSString::from_str(title)));
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            if panel.runModal() == NSModalResponseOK {
                panel
                    .URL()?
                    .path()
                    .map(|path| PathBuf::from(path.to_string()))
            } else {
                None
            }
        })
    }

    pub(super) fn pick_files(title: &str) -> Vec<PathBuf> {
        let Some(mtm) = MainThreadMarker::new() else {
            return Vec::new();
        };
        autoreleasepool(|_| {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setTitle(Some(&NSString::from_str(title)));
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(true);
            if panel.runModal() == NSModalResponseOK {
                panel
                    .URLs()
                    .iter()
                    .filter_map(|url| url.path().map(|path| PathBuf::from(path.to_string())))
                    .collect()
            } else {
                Vec::new()
            }
        })
    }

    pub(super) fn pick_folder(title: &str) -> Option<PathBuf> {
        let mtm = MainThreadMarker::new()?;
        autoreleasepool(|_| {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setTitle(Some(&NSString::from_str(title)));
            panel.setCanChooseFiles(false);
            panel.setCanChooseDirectories(true);
            panel.setAllowsMultipleSelection(false);
            if panel.runModal() == NSModalResponseOK {
                panel
                    .URL()?
                    .path()
                    .map(|path| PathBuf::from(path.to_string()))
            } else {
                None
            }
        })
    }

    pub(super) fn pick_application(title: &str) -> Option<(String, String)> {
        let mtm = MainThreadMarker::new()?;
        autoreleasepool(|_| {
            let panel = NSOpenPanel::openPanel(mtm);
            panel.setTitle(Some(&NSString::from_str(title)));
            panel.setCanChooseFiles(true);
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            panel.setTreatsFilePackagesAsDirectories(false);
            let apps_dir = NSURL::fileURLWithPath(&NSString::from_str("/Applications"));
            panel.setDirectoryURL(Some(&apps_dir));
            if panel.runModal() != NSModalResponseOK {
                return None;
            }
            let url = panel.URL()?;
            let bundle = NSBundle::bundleWithURL(&url)?;
            let bundle_id = bundle.bundleIdentifier()?.to_string();
            let raw_name = url
                .lastPathComponent()
                .map(|name| name.to_string())
                .unwrap_or_default();
            let stripped = raw_name.strip_suffix(".app").unwrap_or(&raw_name);
            let display_name = if stripped.is_empty() {
                bundle_id.clone()
            } else {
                stripped.to_owned()
            };
            Some((bundle_id, display_name))
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use std::path::PathBuf;

    pub(super) fn locate_application(_bundle_id: &str) -> Option<PathBuf> {
        #[cfg(target_os = "linux")]
        {
            crate::processes::desktop_app_for_class(_bundle_id).map(|(_, path)| path)
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub(super) fn pick_file(_title: &str) -> Option<PathBuf> {
        None
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub(super) fn pick_files(_title: &str) -> Vec<PathBuf> {
        Vec::new()
    }

    #[cfg_attr(target_os = "windows", allow(dead_code))]
    pub(super) fn pick_folder(_title: &str) -> Option<PathBuf> {
        None
    }

    #[allow(dead_code)]
    pub(super) fn pick_application(_title: &str) -> Option<(String, String)> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_are_no_op_in_tests() {
        assert!(pick_file("Select File").is_none());
        assert!(pick_files("Select Files").is_empty());
        assert!(pick_folder("Select Folder").is_none());
        assert!(pick_application("Select Application").is_none());
        assert!(locate_application("com.apple.finder").is_none());
    }
}
