//! Opens quicklink and web search targets through `NSWorkspace` (no `open` child process), or
//! on Linux by asking Hyprland to run `xdg-open`, or elsewhere through the OpenURI portal.
//!
//! Rune's `Tx::open_url` only takes `http`, `https` and `mailto`; quicklinks may use any
//! scheme (`vscode://`, `raycast://`), local files, and a chosen application, so they go
//! through here. Called only on an explicit user action. Unit tests and headless runs never
//! open anything: requests are recorded for [`take_requests`] instead.

use std::cell::RefCell;

use launch_quicklinks::OpenTarget;

/// One recorded open request: the target and the application it was sent to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenRequest {
    pub target: OpenTarget,
    pub app: Option<String>,
}

thread_local! {
    static RECORDED: RefCell<Vec<OpenRequest>> = const { RefCell::new(Vec::new()) };
}

/// Opens `target`, with the application `app` (bundle id or `.app` path) when given.
pub fn open(target: &OpenTarget, app: Option<&str>) -> Result<(), String> {
    let app = app.map(str::trim).filter(|a| !a.is_empty());
    if cfg!(test) || rune::is_headless() {
        RECORDED.with(|r| {
            r.borrow_mut().push(OpenRequest {
                target: target.clone(),
                app: app.map(str::to_owned),
            });
        });
        return Ok(());
    }
    platform::open(target, app)
}

/// Takes the requests recorded by tests and headless runs.
#[allow(dead_code)]
pub fn take_requests() -> Vec<OpenRequest> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

#[cfg(target_os = "macos")]
mod platform {
    use launch_quicklinks::OpenTarget;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{NSArray, NSString, NSURL};

    pub(super) fn open(target: &OpenTarget, app: Option<&str>) -> Result<(), String> {
        autoreleasepool(|_| {
            let url = match target {
                OpenTarget::Url(raw) => NSURL::URLWithString(&NSString::from_str(raw))
                    .ok_or_else(|| format!("Not a valid URL: {raw}"))?,
                OpenTarget::File(path) => {
                    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
                }
            };
            let workspace = NSWorkspace::sharedWorkspace();
            let Some(app) = app else {
                return if workspace.openURL(&url) {
                    Ok(())
                } else {
                    Err("macOS couldn't open the link.".to_owned())
                };
            };
            let app_url = if app.starts_with('/') {
                if !std::path::Path::new(app).exists() {
                    return Err(format!("Application {app} isn't installed."));
                }
                NSURL::fileURLWithPath(&NSString::from_str(app))
            } else {
                workspace
                    .URLForApplicationWithBundleIdentifier(&NSString::from_str(app))
                    .ok_or_else(|| format!("Application {app} isn't installed."))?
            };
            let urls = NSArray::from_retained_slice(&[url]);
            let config = NSWorkspaceOpenConfiguration::configuration();
            workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
                &urls, &app_url, &config, None,
            );
            Ok(())
        })
    }
}

/// Linux: Hyprland runs `xdg-open` (or the quicklink's program) on the target; elsewhere the
/// OpenURI portal opens it (or the user's systemd starts the program). Launch spawns nothing.
#[cfg(target_os = "linux")]
mod platform {
    use crate::desktop_launch::{Target, open as open_target};
    use launch_quicklinks::OpenTarget;

    pub(super) fn open(target: &OpenTarget, app: Option<&str>) -> Result<(), String> {
        let target = match target {
            OpenTarget::Url(raw) => Target::Url(raw),
            OpenTarget::File(path) => Target::Path(path.clone()),
        };
        open_target(target, app).map_err(|err| format!("Couldn't open the link: {err}"))
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod platform {
    use launch_quicklinks::OpenTarget;

    pub(super) fn open(_target: &OpenTarget, _app: Option<&str>) -> Result<(), String> {
        Err("Opening links is only supported on macOS.".to_owned())
    }
}
