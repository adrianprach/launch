//! Linux: starting apps and opening links, on whichever desktop is running.
//!
//! On Hyprland the compositor runs the command (`hyprland::run`). Elsewhere (GNOME, KDE …)
//! the session bus does: `DBusActivatable` apps get `org.freedesktop.Application.Activate`,
//! other apps start as a transient service of the user's systemd, and links and files go to
//! the OpenURI portal (`launch_macos_ffi::linux_session`). Launch never spawns a child.

use std::path::{Path, PathBuf};

use launch_macos_ffi::linux_session;
use launch_search::desktop_entries::{DesktopEntry, locale_fallbacks};

/// Starts the app a `.desktop` file describes, on a background thread.
pub fn launch_desktop_entry(path: &Path) {
    launch(path, None);
}

/// Runs one of a `.desktop` file's own actions (New Private Window …), on a background thread.
pub fn launch_desktop_action(path: &Path, action: &str) {
    launch(path, Some(action.to_owned()));
}

fn launch(path: &Path, action: Option<String>) {
    let path = path.to_path_buf();
    let _ = std::thread::Builder::new()
        .name("launch-app".into())
        .spawn(move || {
            if let Err(err) = start(&path, action.as_deref()) {
                eprintln!("launch: couldn't start {}: {err}", path.display());
            }
        });
}

fn start(path: &Path, action: Option<&str>) -> Result<(), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let entry = DesktopEntry::parse(&text, &locale_fallbacks())
        .ok_or_else(|| format!("{}: not a desktop entry", path.display()))?;
    let entry = match action {
        Some(action) => entry
            .for_action(action)
            .ok_or_else(|| format!("{}: no action {action}", entry.name))?,
        None => entry,
    };
    let id = desktop_file_id(path);
    // Hyprland runs the Exec line; an action without one can only go over the bus.
    if crate::hyprland::socket().is_some() && (action.is_none() || entry.exec.is_some()) {
        return crate::hyprland::desktop_command(path, action)
            .and_then(|c| crate::hyprland::run(&c));
    }
    if entry.dbus_activatable && linux_session::is_bus_name(&id) {
        let activated = match action {
            Some(action) => linux_session::activate_application_action(&id, action),
            None => linux_session::activate_application(&id, None),
        };
        match activated {
            Ok(()) => return Ok(()),
            // Some entries say DBusActivatable but ship no D-Bus service; fall back to Exec.
            Err(err) => eprintln!("launch: {id}: D-Bus activation failed ({err}), using Exec"),
        }
    }
    let argv = if entry.terminal {
        let command = crate::hyprland::desktop_command(path, action)?;
        vec!["/bin/sh".to_owned(), "-c".to_owned(), command]
    } else {
        entry
            .argv()
            .ok_or_else(|| format!("{}: no Exec line", entry.name))?
    };
    linux_session::start_transient(&id, &argv, None)
}

/// The desktop-file ID: the file name without `.desktop` (`org.gnome.Nautilus`). The spec
/// also prefixes subfolders of `applications/` with `-`, which matters only for a handful of
/// legacy KDE entries; the plain name is enough to name the unit and the bus.
fn desktop_file_id(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What to open: a link (any scheme) or a local path.
pub enum Target<'a> {
    Url(&'a str),
    Path(PathBuf),
}

/// Opens a link or file, with the program `app` when it names one on `PATH`.
pub fn open(target: Target<'_>, app: Option<&str>) -> Result<(), String> {
    let text = match &target {
        Target::Url(url) => (*url).to_owned(),
        Target::Path(path) => path.to_string_lossy().into_owned(),
    };
    if crate::hyprland::socket().is_some() {
        return crate::hyprland::run(&crate::hyprland::open_command(&text, app));
    }
    if let Some(app) = app.filter(|a| launch_search::desktop_entries::on_path(a)) {
        return linux_session::start_transient(app, &[app.to_owned(), text], None);
    }
    match target {
        Target::Url(url) => linux_session::open_uri(url, None),
        Target::Path(path) => linux_session::open_path(&path, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_file_ids_drop_the_extension() {
        assert_eq!(
            desktop_file_id(Path::new(
                "/usr/share/applications/org.gnome.Nautilus.desktop"
            )),
            "org.gnome.Nautilus"
        );
        assert_eq!(desktop_file_id(Path::new("firefox.desktop")), "firefox");
    }
}
