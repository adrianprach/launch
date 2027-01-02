//! Linux desktop services on the user's session bus (zbus, no child process), for desktops
//! without Hyprland's IPC (GNOME first):
//!
//! - Starting apps: `org.freedesktop.Application.Activate` for `DBusActivatable` entries, else
//!   a transient service of the user's systemd (`org.freedesktop.systemd1.Manager.
//!   StartTransientUnit` in `app.slice`, as GNOME Shell does), so systemd spawns the app, not
//!   Launch.
//! - Links and files: the `org.freedesktop.portal.OpenURI` portal (`OpenURI` for links,
//!   `OpenFile` / `OpenDirectory` with a read-only descriptor for local paths).
//! - Log Out: `org.gnome.SessionManager.Logout`.
//!
//! Called only on an explicit user action, on a background thread.

use std::collections::HashMap;
use std::path::Path;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd, Value};

fn session() -> Result<Connection, String> {
    Connection::session().map_err(|e| format!("no session bus: {e}"))
}

fn proxy<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> Result<Proxy<'a>, String> {
    Proxy::new(conn, dest, path, iface).map_err(|e| e.to_string())
}

/// The D-Bus object path of a `DBusActivatable` app: its desktop-file ID with `.` as `/` and
/// `-` as `_` (`org.gnome.Nautilus` → `/org/gnome/Nautilus`).
pub fn application_object_path(app_id: &str) -> String {
    let mut path = String::with_capacity(app_id.len() + 1);
    for part in app_id.split('.') {
        path.push('/');
        path.extend(part.chars().map(|c| if c == '-' { '_' } else { c }));
    }
    path
}

/// A desktop-file ID is a valid bus name when it has two or more dot-separated parts of
/// letters, digits, `_` and `-`, none starting with a digit.
pub fn is_bus_name(app_id: &str) -> bool {
    let parts: Vec<&str> = app_id.split('.').collect();
    app_id.len() <= 255
        && parts.len() >= 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && !p.starts_with(|c: char| c.is_ascii_digit())
                && p.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        })
}

fn platform_data(token: Option<&str>) -> HashMap<&'static str, Value<'_>> {
    let mut data = HashMap::new();
    if let Some(token) = token {
        data.insert("activation-token", Value::from(token));
        data.insert("desktop-startup-id", Value::from(token));
    }
    data
}

/// Asks a `DBusActivatable` app to show itself (`org.freedesktop.Application.Activate`); the
/// bus starts it if it isn't running.
pub fn activate_application(app_id: &str, token: Option<&str>) -> Result<(), String> {
    if !is_bus_name(app_id) {
        return Err(format!("{app_id} isn't a D-Bus name"));
    }
    let conn = session()?;
    let path = application_object_path(app_id);
    let app = proxy(&conn, app_id, &path, "org.freedesktop.Application")?;
    app.call_method("Activate", &(platform_data(token),))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Runs one of a `DBusActivatable` app's own actions (a `[Desktop Action …]` id) over the bus,
/// with no parameters.
pub fn activate_application_action(app_id: &str, action: &str) -> Result<(), String> {
    if !is_bus_name(app_id) {
        return Err(format!("{app_id} isn't a D-Bus name"));
    }
    let conn = session()?;
    let path = application_object_path(app_id);
    let app = proxy(&conn, app_id, &path, "org.freedesktop.Application")?;
    let parameters: Vec<zbus::zvariant::Value<'_>> = Vec::new();
    app.call_method("ActivateAction", &(action, parameters, platform_data(None)))
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A systemd unit-name-safe form of `s` (systemd's `unit_name_escape` rules: ASCII letters,
/// digits, `:`, `_` and `.` stay; everything else becomes `\xNN`), cut to keep the name short.
fn escape_unit_part(s: &str) -> String {
    let mut out = String::new();
    for (i, b) in s.bytes().enumerate() {
        let keep = b.is_ascii_alphanumeric() || b == b':' || b == b'_' || (b == b'.' && i > 0);
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("\\x{b:02x}"));
        }
        if out.len() > 100 {
            break;
        }
    }
    out
}

/// The transient unit name for an app start: `app-launch-<id>-<nanos>.service`, unique per
/// start, like GNOME's `app-gnome-<id>-<pid>.scope`.
pub fn unit_name(app_id: &str, nonce: u128) -> String {
    let id = if app_id.is_empty() { "app" } else { app_id };
    format!("app-launch-{}-{nonce}.service", escape_unit_part(id))
}

/// Starts `argv` as a transient service of the user's systemd (`app.slice`), so systemd is the
/// app's parent. `app_id` names the unit (desktop-file ID or program name); `token` is passed
/// as `XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID` so the app may take focus.
pub fn start_transient(app_id: &str, argv: &[String], token: Option<&str>) -> Result<(), String> {
    let program = argv
        .first()
        .filter(|p| !p.is_empty())
        .ok_or("nothing to run")?;
    let conn = session()?;
    let manager = proxy(
        &conn,
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
    )?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = unit_name(app_id, nonce);

    let exec: Vec<(&str, Vec<&str>, bool)> = vec![(
        program.as_str(),
        argv.iter().map(String::as_str).collect(),
        false,
    )];
    let mut env: Vec<String> = Vec::new();
    if let Some(token) = token {
        env.push(format!("XDG_ACTIVATION_TOKEN={token}"));
        env.push(format!("DESKTOP_STARTUP_ID={token}"));
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
    let description = format!("{app_id} (started by Launch)");
    let properties: Vec<(&str, Value<'_>)> = vec![
        ("Description", Value::from(description.as_str())),
        ("Slice", Value::from("app.slice")),
        ("Type", Value::from("exec")),
        // An app that forks and exits its first process (many launch scripts) keeps running.
        ("ExitType", Value::from("cgroup")),
        ("CollectMode", Value::from("inactive-or-failed")),
        ("WorkingDirectory", Value::from(home.as_str())),
        ("Environment", Value::from(env)),
        ("ExecStart", Value::from(exec)),
    ];
    let aux: Vec<(&str, Vec<(&str, Value<'_>)>)> = Vec::new();
    manager
        .call_method(
            "StartTransientUnit",
            &(name.as_str(), "fail", properties, aux),
        )
        .map(|_| ())
        .map_err(|e| format!("systemd: {e}"))
}

fn open_uri_proxy(conn: &Connection) -> Result<Proxy<'_>, String> {
    proxy(
        conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.OpenURI",
    )
}

fn portal_options(token: Option<&str>) -> HashMap<&'static str, Value<'_>> {
    let mut options = HashMap::new();
    if let Some(token) = token {
        options.insert("activation_token", Value::from(token));
    }
    options
}

/// Opens a link (`https:`, `mailto:`, `vscode:` …) in the user's default handler through the
/// OpenURI portal.
pub fn open_uri(uri: &str, token: Option<&str>) -> Result<(), String> {
    let conn = session()?;
    let portal = open_uri_proxy(&conn)?;
    portal
        .call_method("OpenURI", &("", uri, portal_options(token)))
        .map(|_| ())
        .map_err(|e| format!("portal: {e}"))
}

/// Opens a local file or folder with its default app through the OpenURI portal, which takes
/// a read-only descriptor rather than a path.
pub fn open_path(path: &Path, token: Option<&str>) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let is_dir = file.metadata().is_ok_and(|m| m.is_dir());
    let fd = OwnedFd::from(std::os::fd::OwnedFd::from(file));
    let conn = session()?;
    let portal = open_uri_proxy(&conn)?;
    let method = if is_dir { "OpenDirectory" } else { "OpenFile" };
    portal
        .call_method(method, &("", fd, portal_options(token)))
        .map(|_| ())
        .map_err(|e| format!("portal: {e}"))
}

/// Ends the GNOME session without GNOME's own confirmation dialog (Launch asks first):
/// `org.gnome.SessionManager.Logout(1)`.
pub fn gnome_logout() -> Result<(), String> {
    let conn = session()?;
    let manager = proxy(
        &conn,
        "org.gnome.SessionManager",
        "/org/gnome/SessionManager",
        "org.gnome.SessionManager",
    )?;
    manager
        .call_method("Logout", &(1u32,))
        .map(|_| ())
        .map_err(|e| format!("GNOME session: {e}"))
}

/// Whether GNOME's session manager is on the bus (so Log Out can use it).
pub fn has_gnome_session() -> bool {
    let Ok(conn) = session() else { return false };
    let Ok(dbus) = proxy(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    ) else {
        return false;
    };
    dbus.call::<_, _, bool>("NameHasOwner", &("org.gnome.SessionManager",))
        .unwrap_or(false)
}

/// The bus-name prefix MPRIS media players own (`org.mpris.MediaPlayer2.spotify`,
/// `org.mpris.MediaPlayer2.firefox.instance_1_42` …).
const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";

/// Whether `name` is an MPRIS player's bus name.
pub fn is_mpris_player(name: &str) -> bool {
    name.len() > MPRIS_PREFIX.len() && name.starts_with(MPRIS_PREFIX)
}

/// Pauses every MPRIS player that is playing (Spotify, mpv, browsers playing a tab …) and
/// returns how many it paused. Players that are paused or stopped are left alone, so nothing
/// starts playing. Blocking; call off the UI thread.
pub fn pause_playing_players() -> Result<usize, String> {
    let conn = session()?;
    let dbus = proxy(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )?;
    let names: Vec<String> = dbus
        .call("ListNames", &())
        .map_err(|e| format!("session bus: {e}"))?;
    let mut paused = 0;
    for name in names.iter().filter(|n| is_mpris_player(n)) {
        let Ok(player) = proxy(
            &conn,
            name,
            "/org/mpris/MediaPlayer2",
            "org.mpris.MediaPlayer2.Player",
        ) else {
            continue;
        };
        let playing = player
            .get_property::<String>("PlaybackStatus")
            .is_ok_and(|s| s == "Playing");
        if playing && player.call_method("Pause", &()).is_ok() {
            paused += 1;
        }
    }
    Ok(paused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_mpris_names() {
        assert!(is_mpris_player("org.mpris.MediaPlayer2.spotify"));
        assert!(is_mpris_player(
            "org.mpris.MediaPlayer2.firefox.instance_1_42"
        ));
        assert!(!is_mpris_player("org.mpris.MediaPlayer2."));
        assert!(!is_mpris_player("org.freedesktop.DBus"));
    }

    #[test]
    fn object_paths_follow_the_spec() {
        assert_eq!(
            application_object_path("org.gnome.Nautilus"),
            "/org/gnome/Nautilus"
        );
        assert_eq!(
            application_object_path("org.gnome.Text-Editor"),
            "/org/gnome/Text_Editor"
        );
    }

    #[test]
    fn bus_names() {
        assert!(is_bus_name("org.gnome.Nautilus"));
        assert!(is_bus_name("org.gnome.Text-Editor"));
        assert!(!is_bus_name("firefox"));
        assert!(!is_bus_name("org..x"));
        assert!(!is_bus_name("org.2x"));
        assert!(!is_bus_name("org.x y"));
    }

    #[test]
    fn unit_names_are_escaped_and_unique() {
        assert_eq!(
            unit_name("org.gnome.Nautilus", 7),
            "app-launch-org.gnome.Nautilus-7.service"
        );
        assert_eq!(
            unit_name("my app-1", 7),
            "app-launch-my\\x20app\\x2d1-7.service"
        );
        assert_eq!(unit_name("", 1), "app-launch-app-1.service");
        assert!(unit_name(&"x".repeat(500), 1).len() < 140);
    }
}
