//! Linux: one Launch per session, driven by compositor key bindings.
//!
//! Wayland compositors such as Hyprland, Sway, niri and river bind keys to commands, so the
//! hotkey is `launch --toggle` (Hyprland: `bind = ALT, SPACE, exec, launch --toggle`). That
//! process hands its command to the running instance over a Unix socket and exits; the
//! compositor starts it, Launch never spawns anything. Local socket only, owner-only (`0600`).
//! The xdg GlobalShortcuts portal stays registered too, but on Hyprland 0.57 (xdph 1.5) its
//! shortcuts never reach the app, so the socket is the reliable path there.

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

/// What a `launch --…` invocation asks the running instance to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Show or hide the launcher (`--toggle`).
    Toggle,
    /// Open clipboard history (`--clipboard`).
    Clipboard,
    /// Open snippets (`--snippets`).
    Snippets,
    /// Open or close the notch panel (`--panel`), for a bar button such as a Waybar module.
    Panel,
}

impl Command {
    const ALL: [Command; 4] = [
        Command::Toggle,
        Command::Clipboard,
        Command::Snippets,
        Command::Panel,
    ];

    fn word(self) -> &'static str {
        match self {
            Command::Toggle => "toggle",
            Command::Clipboard => "clipboard",
            Command::Snippets => "snippets",
            Command::Panel => "panel",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.word() == word.trim())
    }

    /// The first `--toggle` / `--clipboard` / `--snippets` / `--panel` among the process arguments.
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

/// Hands `command` to a running instance. False when none is listening.
pub fn send(path: &Path, command: Command) -> bool {
    let Ok(mut stream) = UnixStream::connect(path) else {
        return false;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    writeln!(stream, "{}", command.word()).is_ok()
}

/// Whether another instance answers on `path`.
pub fn is_running(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Listens on `path` on a background thread, calling `on_command` for each command received.
/// Replaces a stale socket left by a crashed instance; fails if another instance is listening.
pub fn listen(path: &Path, on_command: impl Fn(Command) + Send + 'static) -> std::io::Result<()> {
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
                    && let Some(command) = Command::parse(&line)
                {
                    COMMAND_RECEIVED.store(true, Ordering::Release);
                    on_command(command);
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
        assert!(!send(&path, Command::Toggle));

        let (tx, rx) = mpsc::channel();
        listen(&path, move |c| tx.send(c).unwrap()).unwrap();
        assert!(is_running(&path));
        assert!(listen(&path, |_| {}).is_err());

        assert!(send(&path, Command::Clipboard));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Command::Clipboard
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
