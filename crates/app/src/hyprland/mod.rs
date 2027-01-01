//! Linux: talking to Hyprland over its IPC socket
//! (`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`).
//!
//! Launch starts apps by asking Hyprland to run their `.desktop` `Exec` line
//! (`hl.dsp.exec_cmd`, Hyprland 0.57+ Lua dispatchers), so the compositor spawns them and
//! Launch never creates a child process. Local Unix socket only. Off Hyprland, launching apps
//! goes through the session bus instead (`desktop_launch`).
//!
//! Pasting a clipboard item works the same way: Launch puts it on the clipboard, hides, and asks
//! Hyprland to send the paste shortcut to the window that gets focus back (`hl.dsp.send_shortcut`).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use launch_search::desktop_entries::{DesktopEntry, locale_fallbacks, on_path, shell_quote};

pub mod binds;
pub mod config;
pub mod devices;
pub mod events;
pub mod expand;
pub mod hotkeys;
pub mod notes;
pub mod options;
pub mod paper;
pub mod sunset;
pub mod thumbs;
pub mod windows;

/// The running Hyprland instance's runtime folder (`$XDG_RUNTIME_DIR/hypr/<signature>`), where
/// it and its companion tools (hyprsunset, hyprpaper) keep their sockets.
pub fn instance_dir() -> Option<PathBuf> {
    let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.is_empty() && !s.contains('/'))?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)?;
    Some(runtime.join("hypr").join(signature))
}

/// The running Hyprland's request socket, when this session is Hyprland.
pub fn socket() -> Option<PathBuf> {
    companion_socket(".socket.sock")
}

/// A socket in the instance folder, when it exists (`.socket2.sock`, `.hyprsunset.sock` …).
pub fn companion_socket(name: &str) -> Option<PathBuf> {
    let path = instance_dir()?.join(name);
    path.exists().then_some(path)
}

/// Sends one request (`/dispatch …`, `j/clients`, …) and returns Hyprland's reply.
pub fn request(socket: &Path, request: &str) -> std::io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(request.as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Sends a query (`j/clients`, `j/getoption …`) to the running Hyprland; `None` off Hyprland
/// or when it doesn't answer.
pub fn query(req: &str) -> Option<String> {
    request(&socket()?, req).ok()
}

/// The reply to `j/getoption <name>` (JSON), for the caller to read the field it needs.
pub fn get_option(name: &str) -> Option<String> {
    let [reply] = get_options([name]);
    reply
}

/// Several `j/getoption` replies in one request (`[[BATCH]]`), in the order asked.
pub fn get_options<const N: usize>(names: [&str; N]) -> [Option<String>; N] {
    let req = format!(
        "[[BATCH]]{}",
        names.map(|name| format!("j/getoption {name}")).join(";")
    );
    split_options(query(&req).as_deref().unwrap_or_default(), names)
}

/// Hyprland answers a batch with the JSON objects one after another, so the reply is read as a
/// JSON stream and each object matched to its option by name.
fn split_options<const N: usize>(reply: &str, names: [&str; N]) -> [Option<String>; N] {
    let mut out = std::array::from_fn(|_| None);
    for value in serde_json::Deserializer::from_str(reply).into_iter::<serde_json::Value>() {
        let Ok(value) = value else { break };
        let slot = value
            .get("option")
            .and_then(serde_json::Value::as_str)
            .and_then(|option| names.iter().position(|name| *name == option));
        if let Some(i) = slot {
            out[i] = Some(value.to_string());
        }
    }
    out
}

/// Sends a `/dispatch …` request; Hyprland answers `ok` when it ran.
pub(crate) fn dispatch(socket: &Path, req: &str) -> Result<(), String> {
    let reply = request(socket, req).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" => Ok(()),
        other => Err(format!("Hyprland: {other}")),
    }
}

/// Runs Lua in Hyprland's config state (`eval`, 0.57+); it answers `ok` or the error.
pub(crate) fn eval(lua: &str) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    let reply = request(&socket, &format!("eval {lua}")).map_err(|e| e.to_string())?;
    match reply.trim() {
        "ok" | "" => Ok(()),
        other => Err(format!("Hyprland: {other}")),
    }
}

/// `s` as a window address (`0x55d0…`), safe to put in a request.
fn hex_address(s: &str) -> Option<String> {
    let s = s.trim();
    let digits = s.strip_prefix("0x").unwrap_or(s);
    (!digits.is_empty() && digits.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("0x{digits}"))
}

/// Whether the session is locked. Unknown counts as locked: it guards typing into windows.
fn session_locked() -> bool {
    query("j/locked")
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
        .and_then(|v| v.get("locked")?.as_bool())
        .unwrap_or(true)
}

/// The focused window's app, for clipboard history: its desktop-file ID (or the window class
/// when no installed app matches) and name. `None` when nothing is focused, or Launch is.
pub fn focused_app() -> Option<(String, String)> {
    let (_, class) = active_window(&query("j/activewindow")?)?;
    if class.is_empty() || class == crate::LINUX_APP_ID {
        return None;
    }
    let app = crate::processes::desktop_app_for_class(&class)
        .and_then(|(name, path)| Some((path.file_stem()?.to_str()?.to_owned(), name)));
    Some(app.unwrap_or_else(|| (class.clone(), class)))
}

/// `hl.dsp.exec_cmd(<command>)` with the command in a Lua long string, so nothing in it needs
/// escaping.
pub fn exec_request(command: &str) -> String {
    format!("/dispatch hl.dsp.exec_cmd({})", lua_long_string(command))
}

pub(crate) fn lua_long_string(s: &str) -> String {
    let level = (0..)
        .find(|n| !s.contains(&format!("]{}]", "=".repeat(*n))))
        .unwrap_or(0);
    let eq = "=".repeat(level);
    format!("[{eq}[{s}]{eq}]")
}

/// The shell command for a `.desktop` file: its `Exec` line, wrapped in a terminal for
/// `Terminal=true` entries.
pub fn desktop_command(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let entry = DesktopEntry::parse(&text, &locale_fallbacks())
        .ok_or_else(|| format!("{}: not a desktop entry", path.display()))?;
    let command = entry
        .command_line()
        .ok_or_else(|| format!("{}: no Exec line", entry.name))?;
    if !entry.terminal {
        return Ok(command);
    }
    in_terminal(&command)
        .ok_or_else(|| format!("{} needs a terminal, and none was found", entry.name))
}

/// `command` run in the user's terminal; `None` when there is none.
pub fn in_terminal(command: &str) -> Option<String> {
    let terminal_env = std::env::var("TERMINAL")
        .ok()
        .filter(|t| !t.trim().is_empty());
    terminal_command(command, terminal_env.as_deref(), on_path)
}

/// Wraps `command` for a terminal: `$TERMINAL -e`, else the first of `xdg-terminal-exec` and
/// common terminals on `PATH`.
fn terminal_command(
    command: &str,
    terminal_env: Option<&str>,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let wrapped = shell_quote(command);
    if let Some(t) = terminal_env {
        // `$TERMINAL` may carry its own flags (`kitty --single-instance`); each word is quoted
        // so nothing else in it reaches the shell.
        let t = t.split_whitespace().map(shell_quote).collect::<Vec<_>>();
        return (!t.is_empty()).then(|| format!("{} -e sh -c {wrapped}", t.join(" ")));
    }
    [
        "xdg-terminal-exec",
        "kitty",
        "foot",
        "alacritty",
        "ghostty",
        "wezterm",
        // GNOME (Ubuntu 25.10+ ships Ptyxis; older releases GNOME Terminal), then KDE.
        "ptyxis",
        "gnome-terminal",
        "kgx",
        "konsole",
    ]
    .into_iter()
    .find(|t| exists(t))
    .map(|t| match t {
        "xdg-terminal-exec" => format!("{t} sh -c {wrapped}"),
        "wezterm" => format!("{t} start -- sh -c {wrapped}"),
        "ptyxis" | "gnome-terminal" | "kgx" => format!("{t} -- sh -c {wrapped}"),
        _ => format!("{t} -e sh -c {wrapped}"),
    })
}

/// Has Hyprland run a shell command line (`hl.dsp.exec_cmd`); Hyprland is its parent.
pub fn run(command: &str) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland for now")?;
    dispatch(&socket, &exec_request(command))
}

/// The command that opens a link or file: `xdg-open <target>`, or `<app> <target>` when the
/// quicklink names a program on `PATH`.
pub fn open_command(target: &str, app: Option<&str>) -> String {
    let program = app
        .filter(|a| on_path(a))
        .map_or_else(|| "xdg-open".to_owned(), shell_quote);
    format!("{program} {}", shell_quote(target))
}

/// One mapped window, from `j/clients`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Client {
    pub address: String,
    pub pid: i32,
    pub class: String,
    pub title: String,
    /// Its workspace: id (negative for special workspaces) and name.
    pub workspace_id: i64,
    pub workspace_name: String,
    pub monitor: i64,
    /// Its position and size, in logical pixels.
    pub at: (i64, i64),
    pub size: (i64, i64),
    pub floating: bool,
    pub pinned: bool,
    /// Fullscreen or maximized.
    pub fullscreen: bool,
    /// 0 for the focused window, 1 for the one before, …; -1 when never focused.
    pub focus_history: i64,
}

/// Hyprland's mapped windows; empty off Hyprland.
pub fn clients() -> Vec<Client> {
    query("j/clients")
        .map(|json| parse_clients(&json))
        .unwrap_or_default()
}

fn parse_clients(json: &str) -> Vec<Client> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    list.iter()
        .filter(|c| c.get("mapped").and_then(serde_json::Value::as_bool) != Some(false))
        .filter_map(|c| {
            let text = |key: &str| c.get(key).and_then(|v| v.as_str()).unwrap_or("").to_owned();
            let flag = |key: &str| c.get(key).and_then(serde_json::Value::as_bool) == Some(true);
            let workspace = c.get("workspace");
            let pair = |key: &str| {
                let at = |i: usize| c.get(key)?.get(i)?.as_i64();
                at(0).zip(at(1)).unwrap_or_default()
            };
            Some(Client {
                address: c.get("address")?.as_str()?.to_owned(),
                pid: i32::try_from(c.get("pid")?.as_i64()?)
                    .ok()
                    .filter(|p| *p > 0)?,
                class: text("class"),
                title: text("title"),
                workspace_id: workspace
                    .and_then(|w| w.get("id"))
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
                workspace_name: workspace
                    .and_then(|w| w.get("name"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                monitor: c
                    .get("monitor")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(0),
                at: pair("at"),
                size: pair("size"),
                floating: flag("floating"),
                pinned: flag("pinned"),
                // `fullscreen` is a mode number in current Hyprland (0 = none), a bool before.
                fullscreen: match c.get("fullscreen") {
                    Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
                    Some(serde_json::Value::Bool(b)) => *b,
                    _ => false,
                },
                focus_history: c
                    .get("focusHistoryID")
                    .and_then(serde_json::Value::as_i64)
                    .unwrap_or(-1),
            })
        })
        .collect()
}

/// A monitor's usable area in logical points: its size after scale and rotation, minus what
/// bars and docks reserve (`reserved`: left, top, right, bottom). A layer surface with no
/// exclusive zone is placed inside that area, so the notch measures from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    pub id: u32,
    pub name: String,
    /// The monitor's top-left corner in the desktop.
    pub origin: (f32, f32),
    /// The usable area's top-left corner in the desktop.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub focused: bool,
}

/// Hyprland's enabled monitors; empty off Hyprland.
pub fn monitors() -> Vec<Monitor> {
    query("j/monitors")
        .map(|json| parse_monitors(&json))
        .unwrap_or_default()
}

fn parse_monitors(json: &str) -> Vec<Monitor> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    list.iter()
        .filter(|m| m.get("disabled").and_then(serde_json::Value::as_bool) != Some(true))
        .filter_map(|m| {
            let num = |key: &str| m.get(key).and_then(serde_json::Value::as_f64);
            let scale = num("scale").filter(|s| *s > 0.0).unwrap_or(1.0);
            let (mut w, mut h) = (num("width")? / scale, num("height")? / scale);
            // Transforms 1, 3, 5 and 7 turn the monitor a quarter.
            if num("transform").is_some_and(|t| t as i64 % 2 == 1) {
                std::mem::swap(&mut w, &mut h);
            }
            let reserved: Vec<f64> = m
                .get("reserved")
                .and_then(serde_json::Value::as_array)
                .map(|r| r.iter().filter_map(serde_json::Value::as_f64).collect())
                .unwrap_or_default();
            let at = |i: usize| reserved.get(i).copied().unwrap_or(0.0);
            let (x, y) = (num("x").unwrap_or(0.0), num("y").unwrap_or(0.0));
            Some(Monitor {
                id: u32::try_from(m.get("id")?.as_u64()?).ok()?,
                name: m.get("name")?.as_str()?.to_owned(),
                origin: (x as f32, y as f32),
                x: (x + at(0)) as f32,
                y: (y + at(1)) as f32,
                width: (w - at(0) - at(2)).max(1.0) as f32,
                height: (h - at(1) - at(3)).max(1.0) as f32,
                focused: m.get("focused").and_then(serde_json::Value::as_bool) == Some(true),
            })
        })
        .collect()
}

/// Hyprland's window shape, so Launch's corners and spacing can match the user's windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    /// `decoration:rounding`, in logical pixels.
    pub rounding: f32,
    /// The top value of `general:gaps_out`.
    pub gaps_out: f32,
}

const ROUNDING: &str = "decoration:rounding";
const GAPS_OUT: &str = "general:gaps_out";
pub const ACTIVE_BORDER: &str = "general:col.active_border";

/// Reads the window rounding and outer gap from the running Hyprland; `None` off Hyprland.
pub fn shape() -> Option<Shape> {
    let [rounding, gaps] = get_options([ROUNDING, GAPS_OUT]);
    shape_from(rounding, gaps)
}

fn shape_from(rounding: Option<String>, gaps: Option<String>) -> Option<Shape> {
    Some(Shape {
        rounding: option_number(&rounding?)?,
        gaps_out: gaps.as_deref().and_then(option_number).unwrap_or(0.0),
    })
}

/// What the launcher reads from Hyprland each time it shows, in one request.
pub struct ShowOptions {
    /// The `general:col.active_border` reply, for `desktop_theme::parse_hypr_option_reply`.
    pub border: Option<String>,
    pub shape: Option<Shape>,
}

pub fn show_options() -> ShowOptions {
    let [border, rounding, gaps] = get_options([ACTIVE_BORDER, ROUNDING, GAPS_OUT]);
    ShowOptions {
        border,
        shape: shape_from(rounding, gaps),
    }
}

/// A numeric `getoption` reply: `int`, `float`, or the first value of `css` ("8 8 8 8").
pub(crate) fn option_number(reply: &str) -> Option<f32> {
    let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
    if let Some(n) = v
        .get("int")
        .or_else(|| v.get("float"))
        .and_then(serde_json::Value::as_f64)
    {
        return Some(n as f32);
    }
    v.get("css")?
        .as_str()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// An on/off `getoption` reply: `bool` (Hyprland 0.57), or a number in older versions.
fn option_flag(reply: &str) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(reply.trim()).ok()?;
    v.get("bool")
        .and_then(serde_json::Value::as_bool)
        .or_else(|| option_number(reply).map(|n| n != 0.0))
}

/// The shell command that runs this Launch from a key binding or bar button: its full path,
/// because Hyprland's `PATH` usually lacks `~/.local/bin`.
pub fn launch_command() -> String {
    if cfg!(test) || rune::is_headless() {
        return "launch".to_owned();
    }
    std::env::current_exe().map_or_else(|_| "launch".to_owned(), |exe| exe_command(&exe))
}

fn exe_command(exe: &Path) -> String {
    let path = exe.to_string_lossy();
    // Linux adds this when an update replaced the file while Launch was running.
    shell_quote(path.strip_suffix(" (deleted)").unwrap_or(&path))
}

/// Asks Hyprland to close every window of `pid`, as clicking close would (the app may ask to
/// save). Whether any window was found.
pub fn close_windows_of(pid: i32) -> Result<bool, String> {
    let socket = socket().ok_or("needs Hyprland")?;
    let windows: Vec<Client> = clients().into_iter().filter(|c| c.pid == pid).collect();
    for window in &windows {
        let request = format!(
            "/dispatch hl.dsp.window.close({{ window = {} }})",
            lua_long_string(&format!("address:{}", window.address))
        );
        dispatch(&socket, &request)?;
    }
    Ok(!windows.is_empty())
}

/// Window classes that paste with Ctrl+Shift+V (terminals), compared case-insensitively.
const TERMINAL_CLASSES: &[&str] = &[
    "foot",
    "footclient",
    "kitty",
    "alacritty",
    "com.mitchellh.ghostty",
    "org.wezfurlong.wezterm",
    "org.gnome.terminal",
    "org.gnome.ptyxis",
    "org.kde.konsole",
    "xterm",
];

/// Pastes into the window Hyprland focuses once Launch's panel has gone: Ctrl+V, or
/// Ctrl+Shift+V in a terminal.
pub fn paste_into_active_window() {
    after_launch_loses_focus("launch-paste", |socket, address, class| {
        dispatch(socket, &paste_request(address, class))
    });
}

/// Hides behind the caller: once Launch's panel has gone, puts `rendered` into the window that
/// gets focus, leaving the cursor where the snippet wants it. With `restore` the clipboard is
/// put back afterwards.
pub fn paste_rendered(rendered: launch_snippets::RenderedSnippet, restore: bool) {
    after_launch_loses_focus("launch-snippet-paste", move |_, address, class| {
        insert_text(address, class, &rendered, 0, restore)
    });
}

/// Deletes `backspaces` characters in the window at `address`, pastes `rendered` there and
/// moves the cursor to its `{cursor}`. Blocks until done.
fn insert_text(
    address: &str,
    class: &str,
    rendered: &launch_snippets::RenderedSnippet,
    backspaces: usize,
    restore: bool,
) -> Result<(), String> {
    // Launch's own copies stay out of clipboard history.
    let _guard = launch_core::ClipboardOpGuard::acquire();
    let saved = restore.then(launch_clipboard::save).flatten();
    launch_clipboard::write(&rendered.plain, rendered.html.as_deref(), restore)?;
    if backspaces > 0 {
        eval(&expand::press_script(address, "", "BackSpace", backspaces))?;
    }
    let socket = socket().ok_or("needs Hyprland")?;
    dispatch(&socket, &paste_request(address, class))?;
    if rendered.cursor_rewind_chars > 0 {
        std::thread::sleep(Duration::from_millis(120));
        eval(&expand::press_script(
            address,
            "",
            "Left",
            rendered.cursor_rewind_chars,
        ))?;
    }
    std::thread::sleep(expand::RESTORE_AFTER);
    if let Some(saved) = saved {
        saved.restore();
        // The watcher hears about it a moment later, while the guard still holds.
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

/// On a background thread, waits (up to two seconds) for focus to leave Launch's panel, then
/// runs `then` with the socket and the newly focused window's address and class. If the pointer
/// crossed other windows while Launch was open, the one it opened over gets focus first, not
/// whichever is under the pointer now. Errors and a
/// timed-out wait are logged (paste / focus hand-off can't surface in the UI once we're hidden).
pub(crate) fn after_launch_loses_focus(
    thread: &str,
    then: impl FnOnce(&Path, &str, &str) -> Result<(), String> + Send + 'static,
) {
    let Some(socket) = socket() else {
        return;
    };
    let mut opened_over = crate::keep_focus::opened_over();
    let name = thread.to_owned();
    let _ = std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            for attempt in 0..40 {
                if attempt > 0 {
                    std::thread::sleep(Duration::from_millis(50));
                }
                if let Some(address) = &opened_over {
                    if clients().iter().any(is_launcher_panel) {
                        continue;
                    }
                    // Fails when that window has closed; the focused one will do then.
                    let _ = dispatch(
                        &socket,
                        &windows::window_request(address, &windows::WindowAction::Focus),
                    );
                    opened_over = None;
                }
                let Ok(reply) = request(&socket, "j/activewindow") else {
                    eprintln!("{name}: active window query failed");
                    return;
                };
                if let Some((address, class)) = active_window(&reply)
                    && class != crate::LINUX_APP_ID
                {
                    if let Err(err) = then(&socket, &address, &class) {
                        eprintln!("{name}: {err}");
                    }
                    return;
                }
            }
            eprintln!("{name}: timed out waiting for focus to leave Launch");
        });
}

/// Runs `then` on a background thread once Hyprland has closed Launch's panel (or after two
/// seconds).
pub(crate) fn after_panel_closes(thread: &str, then: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name(thread.to_owned())
        .spawn(move || {
            for _ in 0..200 {
                if !clients().iter().any(is_launcher_panel) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            then();
        });
}

fn is_launcher_panel(window: &Client) -> bool {
    window.class == crate::LINUX_APP_ID && window.title == "Launch"
}

/// `(address, class)` from a `j/activewindow` reply; `None` when nothing is focused.
fn active_window(json: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let address = value.get("address")?.as_str()?.to_owned();
    let class = value.get("class")?.as_str()?.to_owned();
    (!address.is_empty()).then_some((address, class))
}

fn paste_request(address: &str, class: &str) -> String {
    let mods = if TERMINAL_CLASSES.contains(&class.to_ascii_lowercase().as_str()) {
        "CTRL SHIFT"
    } else {
        "CTRL"
    };
    format!(
        "/dispatch hl.dsp.send_shortcut({{ mods = \"{mods}\", key = \"V\", window = {} }})",
        lua_long_string(&format!("address:{address}"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_options_parse_int_and_css() {
        assert_eq!(
            option_number(r#"{"option": "decoration:rounding", "int": 8, "set": true }"#),
            Some(8.0)
        );
        assert_eq!(
            option_number(r#"{"option": "general:gaps_out", "css": "12 8 8 8", "set": true }"#),
            Some(12.0)
        );
        assert_eq!(option_number("not json"), None);
    }

    #[test]
    fn flags_parse_bool_and_numeric_replies() {
        let flag = |value: &str| {
            option_flag(&format!(
                r#"{{"option": "animations:enabled", {value}, "set": true }}"#
            ))
        };
        assert_eq!(flag(r#""bool": true"#), Some(true));
        assert_eq!(flag(r#""bool": false"#), Some(false));
        assert_eq!(flag(r#""int": 1"#), Some(true));
        assert_eq!(flag(r#""int": 0"#), Some(false));
        assert_eq!(option_flag("not json"), None);
    }

    #[test]
    fn launch_command_is_the_quoted_full_path() {
        assert_eq!(
            exe_command(Path::new("/home/dev/.local/bin/launch")),
            "/home/dev/.local/bin/launch"
        );
        assert_eq!(
            exe_command(Path::new("/home/dev/.local/bin/launch (deleted)")),
            "/home/dev/.local/bin/launch"
        );
        assert_eq!(
            exe_command(Path::new("/my apps/launch")),
            "'/my apps/launch'"
        );
    }

    #[test]
    fn batch_replies_are_split_by_option_name() {
        let reply = "{\"option\": \"decoration:rounding\", \"int\": 8, \"set\": true }\n\n\n\
                     {\"option\": \"general:gaps_out\", \"css\": \"8 8 8 8\", \"set\": true }";
        let [gaps, border, rounding] = split_options(reply, [GAPS_OUT, ACTIVE_BORDER, ROUNDING]);
        assert_eq!(gaps.as_deref().and_then(option_number), Some(8.0));
        assert_eq!(border, None);
        assert_eq!(rounding.as_deref().and_then(option_number), Some(8.0));
        let [none] = split_options("unknown request", [ROUNDING]);
        assert_eq!(none, None);
    }

    #[test]
    fn monitors_use_the_usable_logical_area() {
        let json = r#"[
            {"id": 0, "name": "eDP-1", "width": 2880, "height": 1800, "scale": 2,
             "x": 1440, "y": 0, "transform": 0, "reserved": [0, 32, 0, 0], "focused": true, "disabled": false},
            {"id": 1, "name": "DP-1", "width": 2560, "height": 1440, "scale": 1,
             "transform": 1, "reserved": [0, 0, 0, 0], "focused": false},
            {"id": 2, "name": "HDMI-A-1", "width": 1920, "height": 1080, "disabled": true}
        ]"#;
        assert_eq!(
            parse_monitors(json),
            vec![
                Monitor {
                    id: 0,
                    name: "eDP-1".into(),
                    origin: (1440.0, 0.0),
                    x: 1440.0,
                    y: 32.0,
                    width: 1440.0,
                    height: 868.0,
                    focused: true
                },
                Monitor {
                    id: 1,
                    name: "DP-1".into(),
                    origin: (0.0, 0.0),
                    x: 0.0,
                    y: 0.0,
                    width: 1440.0,
                    height: 2560.0,
                    focused: false
                },
            ]
        );
        assert!(parse_monitors("nope").is_empty());
    }

    #[test]
    fn exec_request_uses_a_long_string_that_cannot_close_early() {
        assert_eq!(exec_request("foot"), "/dispatch hl.dsp.exec_cmd([[foot]])");
        assert_eq!(
            exec_request("echo ']]' x"),
            "/dispatch hl.dsp.exec_cmd([=[echo ']]' x]=])"
        );
        assert_eq!(lua_long_string("a]]b]=]c"), "[==[a]]b]=]c]==]");
    }

    #[test]
    fn paste_shortcut_targets_the_window_and_knows_terminals() {
        let json = r#"{"address": "0x55d0", "class": "foot", "title": "~"}"#;
        assert_eq!(
            active_window(json),
            Some(("0x55d0".to_owned(), "foot".to_owned()))
        );
        assert_eq!(active_window("{}"), None);
        assert_eq!(
            paste_request("0x55d0", "foot"),
            r#"/dispatch hl.dsp.send_shortcut({ mods = "CTRL SHIFT", key = "V", window = [[address:0x55d0]] })"#
        );
        assert!(paste_request("0x1", "org.xfce.mousepad").contains(r#"mods = "CTRL","#));
    }

    #[test]
    fn clients_parse_from_hyprland_json() {
        let json = r#"[{"address":"0xa","mapped":true,"pid":398,"class":"foot","title":"~"},
            {"address":"0xb","mapped":false,"pid":12,"class":"x","title":""},
            {"address":"0xc","pid":-1,"class":"y","title":""}]"#;
        assert_eq!(
            parse_clients(json),
            vec![Client {
                address: "0xa".into(),
                pid: 398,
                class: "foot".into(),
                title: "~".into(),
                focus_history: -1,
                ..Client::default()
            }]
        );
        assert!(parse_clients("nope").is_empty());
    }

    #[test]
    fn open_command_quotes_the_target() {
        assert_eq!(
            open_command("https://x.dev/?q=a b&c", None),
            "xdg-open 'https://x.dev/?q=a b&c'"
        );
        assert_eq!(
            open_command("https://x.dev", Some("com.apple.Safari")),
            "xdg-open https://x.dev"
        );
    }

    #[test]
    fn terminal_wrapping() {
        let has = |names: &'static [&'static str]| move |t: &str| names.contains(&t);
        assert_eq!(
            terminal_command("htop", Some("kitty"), has(&[])).as_deref(),
            Some("kitty -e sh -c htop")
        );
        assert_eq!(
            terminal_command("nvim -R", None, has(&["foot", "kitty"])).as_deref(),
            Some("kitty -e sh -c 'nvim -R'")
        );
        assert_eq!(
            terminal_command("htop", None, has(&["xdg-terminal-exec", "foot"])).as_deref(),
            Some("xdg-terminal-exec sh -c htop")
        );
        assert_eq!(
            terminal_command("htop", None, has(&["wezterm"])).as_deref(),
            Some("wezterm start -- sh -c htop")
        );
        assert_eq!(
            terminal_command("htop", None, has(&["ptyxis"])).as_deref(),
            Some("ptyxis -- sh -c htop")
        );
        assert_eq!(terminal_command("htop", None, has(&[])), None);
        assert_eq!(
            terminal_command("htop", Some("kitty --single-instance; id"), has(&[])).as_deref(),
            Some("kitty '--single-instance;' id -e sh -c htop")
        );
    }
}
