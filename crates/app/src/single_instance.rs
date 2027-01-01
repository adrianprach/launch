//! Linux: one Launch per session, driven by compositor key bindings.
//!
//! Wayland compositors such as Hyprland, Sway, niri and river bind keys to commands, so the
//! hotkey is `launch --toggle` (Hyprland: `bind = ALT, SPACE, exec, launch --toggle`). That
//! process hands its command to the running instance over a Unix socket and exits; the
//! compositor starts it, Launch never spawns anything. Local socket only, owner-only (`0600`).
//! The xdg GlobalShortcuts portal stays registered too, but on Hyprland 0.57 (xdph 1.5) its
//! shortcuts never reach the app, so the socket is the reliable path there.
//!
//! The command line also carries the caller's activation token (`XDG_ACTIVATION_TOKEN`, or
//! `DESKTOP_STARTUP_ID`) when it has one, so compositors with focus-stealing prevention
//! (GNOME) let the launcher take focus: `toggle <token>`.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set once any `launch --…` command has reached this instance, so Settings can tell whether
/// the compositor's key binding works (Hyprland doesn't report what a Lua binding runs).
static COMMAND_RECEIVED: AtomicBool = AtomicBool::new(false);

/// Whether a compositor key binding (`launch --toggle` …) has reached this instance yet.
pub fn command_received() -> bool {
    COMMAND_RECEIVED.load(Ordering::Acquire)
}

/// Notes that a key binding Launch added to Hyprland itself fired.
pub fn mark_command_received() {
    COMMAND_RECEIVED.store(true, Ordering::Release);
}

/// What a `launch --…` invocation asks the running instance to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Show or hide the launcher (`--toggle`).
    Toggle,
    /// Open clipboard history (`--clipboard`).
    Clipboard,
    /// Open snippets (`--snippets`).
    Snippets,
    /// Show or hide the sticky note (`--notes`).
    Notes,
    /// Open or close the notch panel (`--panel`), for a bar button such as a Waybar module.
    Panel,
}

impl Command {
    const ALL: [Command; 5] = [
        Command::Toggle,
        Command::Clipboard,
        Command::Snippets,
        Command::Notes,
        Command::Panel,
    ];

    fn word(self) -> &'static str {
        match self {
            Command::Toggle => "toggle",
            Command::Clipboard => "clipboard",
            Command::Snippets => "snippets",
            Command::Notes => "notes",
            Command::Panel => "panel",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.word() == word.trim())
    }

    /// One request line: the command word, then the activation token if any.
    fn parse_line(line: &str) -> Option<(Self, Option<String>)> {
        let mut words = line.split_whitespace();
        let command = Self::parse(words.next()?)?;
        let token = words.next().filter(|t| valid_token(t)).map(str::to_owned);
        Some((command, token))
    }

    /// The first `--toggle` / `--clipboard` / `--snippets` / `--notes` / `--panel` among the process arguments.
    pub fn from_args<S: AsRef<str>>(args: &[S]) -> Option<Self> {
        args.iter()
            .find_map(|a| a.as_ref().strip_prefix("--").and_then(Self::parse))
    }
}

/// `$LAUNCH_DATA_DIR/launch.sock` (dev builds and tests stay isolated), else
/// `$XDG_RUNTIME_DIR/launch.sock`, else the data dir.
pub fn socket_path(data_dir: &Path) -> PathBuf {
    socket_path_from(
        std::env::var_os("LAUNCH_DATA_DIR").map(PathBuf::from),
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        data_dir,
    )
}

fn socket_path_from(
    override_dir: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
    data_dir: &Path,
) -> PathBuf {
    override_dir
        .filter(|d| !d.as_os_str().is_empty())
        .or(runtime_dir.filter(|d| !d.as_os_str().is_empty()))
        .unwrap_or_else(|| data_dir.to_path_buf())
        .join("launch.sock")
}

/// Tokens are opaque compositor strings; anything with whitespace or control characters, or
/// absurdly long, isn't one and is dropped.
fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 512 && token.chars().all(|c| c.is_ascii_graphic())
}

/// The activation token this process was started with (`XDG_ACTIVATION_TOKEN` on Wayland,
/// `DESKTOP_STARTUP_ID` on X11), when the desktop gave one.
pub fn own_activation_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
        .into_iter()
        .find_map(|k| std::env::var(k).ok().filter(|t| valid_token(t)))
}

/// Hands `command` (and the activation token, if any) to a running instance. False when none
/// is listening.
pub fn send(path: &Path, command: Command, token: Option<&str>) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    match token.filter(|t| valid_token(t)) {
        Some(token) => writeln!(stream, "{} {token}", command.word()).is_ok(),
        None => writeln!(stream, "{}", command.word()).is_ok(),
    }
}

/// Whether another instance answers on `path`.
pub fn is_running(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Listens on `path` on a background thread, calling `on_command` for each command received
/// (with the caller's activation token, if it sent one). Replaces a stale socket left by a
/// crashed instance; fails if another instance is listening.
pub fn listen(
    path: &Path,
    on_command: impl Fn(Command, Option<String>) + Send + 'static,
) -> std::io::Result<()> {
    if path.exists() {
        if is_running(path) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AddrInUse,
                "another Launch is already running",
            ));
        }
        std::fs::remove_file(path)?;
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let listener = bind_private(path)?;
    std::thread::Builder::new()
        .name("launch-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut line = String::new();
                if BufReader::new(stream).read_line(&mut line).is_ok()
                    && let Some((command, token)) = Command::parse_line(&line)
                {
                    COMMAND_RECEIVED.store(true, Ordering::Release);
                    on_command(command, token);
                }
            }
        })?;
    Ok(())
}

/// Binds `path` with mode `0600` without a window where it's looser: the socket is made in a
/// fresh `0700` directory beside it (nobody else can reach it there), restricted, then renamed
/// into place.
fn bind_private(path: &Path) -> std::io::Result<UnixListener> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = path.parent().unwrap_or(Path::new("."));
    let staging = dir.join(format!(".launch-sock-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::DirBuilder::new().mode(0o700).create(&staging)?;
    let staged = staging.join("launch.sock");
    let result = UnixListener::bind(&staged).and_then(|listener| {
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&staged, path)?;
        Ok(listener)
    });
    let _ = std::fs::remove_dir_all(&staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn parses_flags_from_args() {
        assert_eq!(Command::from_args(&["--toggle"]), Some(Command::Toggle));
        assert_eq!(
            Command::from_args(&["-x", "--clipboard"]),
            Some(Command::Clipboard)
        );
        assert_eq!(Command::from_args(&["--snippets"]), Some(Command::Snippets));
        assert_eq!(Command::from_args(&["--panel"]), Some(Command::Panel));
        assert_eq!(Command::from_args(&["toggle", "--nope"]), None);
        assert_eq!(Command::from_args::<&str>(&[]), None);
    }

    #[test]
    fn request_lines_carry_an_optional_token() {
        assert_eq!(
            Command::parse_line("toggle\n"),
            Some((Command::Toggle, None))
        );
        assert_eq!(
            Command::parse_line("panel abc_123\n"),
            Some((Command::Panel, Some("abc_123".to_owned())))
        );
        assert_eq!(Command::parse_line("nope abc"), None);
        let long = format!("toggle {}", "x".repeat(600));
        assert_eq!(Command::parse_line(&long), Some((Command::Toggle, None)));
    }

    #[test]
    fn socket_prefers_override_then_runtime_dir() {
        let data = Path::new("/data");
        assert_eq!(
            socket_path_from(Some("/o".into()), Some("/run".into()), data),
            Path::new("/o/launch.sock")
        );
        assert_eq!(
            socket_path_from(None, Some("/run".into()), data),
            Path::new("/run/launch.sock")
        );
        assert_eq!(
            socket_path_from(Some("".into()), None, data),
            Path::new("/data/launch.sock")
        );
    }

    #[test]
    fn delivers_commands_and_refuses_a_second_listener() {
        let tmp = launch_core::test_support::TempDir::new("ipc");
        let dir = tmp.path().to_path_buf();
        let path = dir.join("launch.sock");
        assert!(!send(&path, Command::Toggle, None));

        let (tx, rx) = mpsc::channel();
        listen(&path, move |c, t| tx.send((c, t)).unwrap()).unwrap();
        assert!(is_running(&path));
        assert!(listen(&path, |_, _| {}).is_err());

        assert!(send(&path, Command::Clipboard, None));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            (Command::Clipboard, None)
        );
        assert!(send(
            &path,
            Command::Toggle,
            Some("gnome-shell/Launch/1234-0-host_TIME5")
        ));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            (
                Command::Toggle,
                Some("gnome-shell/Launch/1234-0-host_TIME5".to_owned())
            )
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
