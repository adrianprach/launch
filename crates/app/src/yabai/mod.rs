//! macOS: talking to yabai (the tiling window manager) over its local Unix socket,
//! `/tmp/yabai_$USER.socket`, for the Spaces screen.
//!
//! A request is what `yabai -m` would get on its command line: a native-endian `i32` length,
//! then each argument followed by a NUL, then one more NUL (the length counts everything after
//! itself). Launch then shuts down its write side and reads the reply to EOF. A reply that starts
//! with `0x07` is an error and the rest is yabai's message; anything else is the answer (JSON for
//! queries, empty for commands). There is no child process and no `yabai` binary call; the
//! binary's path is only looked at to tell "not installed" from "not running".
//!
//! Calls run on [`worker`]'s background thread with timeouts, never on the UI thread. Tests
//! and headless scenes never connect: they use [`model::sample`] and record what they would send.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) mod layout;
pub(crate) mod model;
pub(crate) mod worker;

use model::{Frame, Layout, Snapshot};

/// The first byte of an error reply.
const FAILURE: u8 = 0x07;
/// How long one request may take. A desktop switch with its animation answers well inside it.
const TIMEOUT: Duration = Duration::from_secs(3);
/// Replies past this are cut off (a window list is a few kilobytes per hundred windows).
const MAX_REPLY: u64 = 16 << 20;

/// Why yabai can't be reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unavailable {
    /// No socket and no `yabai` binary in the usual places.
    NotInstalled,
    /// Installed, but nothing answers on the socket.
    NotRunning,
    /// The socket exists but talking to it failed (timeout, permission, a broken reply).
    Failed(String),
}

impl Unavailable {
    pub(crate) fn title(&self) -> &'static str {
        match self {
            Unavailable::NotInstalled => "yabai isn't installed",
            Unavailable::NotRunning => "yabai isn't running",
            Unavailable::Failed(_) => "Couldn't reach yabai",
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Unavailable::NotInstalled => {
                "Spaces uses the yabai window manager. Install it (brew install koekeishiya/formulae/yabai), start it, then try again."
                    .to_owned()
            }
            Unavailable::NotRunning => {
                "Start it with yabai --start-service, then try again.".to_owned()
            }
            Unavailable::Failed(why) => why.clone(),
        }
    }
}

/// A request that didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    Unavailable(Unavailable),
    /// yabai answered with an error (its own words).
    Refused(String),
}

impl Error {
    /// What the toast says.
    pub(crate) fn message(&self) -> String {
        match self {
            Error::Unavailable(u) => u.title().to_owned(),
            Error::Refused(msg) => explain(msg),
        }
    }
}

/// yabai's message, with a hint when it is the scripting addition (or SIP) that's missing.
pub(crate) fn explain(msg: &str) -> String {
    let lower = msg.trim().to_ascii_lowercase();
    let mut chars = msg.trim().chars();
    let msg: String = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "yabai refused".to_owned(),
    };
    if lower.contains("scripting-addition") || lower.contains("scripting addition") {
        format!("{msg} (needs yabai's scripting addition)")
    } else {
        format!("yabai: {msg}")
    }
}

/// `/tmp/yabai_$USER.socket`, as yabai names it.
pub(crate) fn socket_path() -> PathBuf {
    let user = std::env::var("USER")
        .ok()
        .filter(|u| !u.is_empty() && !u.contains('/'))
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .and_then(|h| h.file_name().map(|n| n.to_string_lossy().into_owned()))
        })
        .unwrap_or_default();
    PathBuf::from(format!("/tmp/yabai_{user}.socket"))
}

/// Where Homebrew (Apple silicon and Intel) and nix put the binary. Only checked for existence.
fn installed() -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    [
        Some(PathBuf::from("/opt/homebrew/bin/yabai")),
        Some(PathBuf::from("/usr/local/bin/yabai")),
        Some(PathBuf::from("/run/current-system/sw/bin/yabai")),
        home.map(|h| h.join(".nix-profile/bin/yabai")),
    ]
    .into_iter()
    .flatten()
    .any(|p| p.exists())
}

/// The bytes of one request for `args` (the words after `yabai -m`).
pub(crate) fn encode<S: AsRef<str>>(args: &[S]) -> Vec<u8> {
    let mut body = Vec::new();
    for arg in args {
        // A NUL would end the argument early; none of Launch's arguments have one.
        body.extend(arg.as_ref().bytes().filter(|b| *b != 0));
        body.push(0);
    }
    body.push(0);
    let len = i32::try_from(body.len()).unwrap_or(i32::MAX);
    let mut out = len.to_ne_bytes().to_vec();
    out.extend(body);
    out
}

/// yabai's reply: the answer, or its error message.
pub(crate) fn decode(reply: &[u8]) -> Result<String, Error> {
    match reply.split_first() {
        Some((&FAILURE, msg)) => Err(Error::Refused(
            String::from_utf8_lossy(msg).trim().to_owned(),
        )),
        _ => Ok(String::from_utf8_lossy(reply).into_owned()),
    }
}

/// Sends one request and waits for the reply.
pub(crate) fn request<S: AsRef<str>>(socket: &Path, args: &[S]) -> Result<String, Error> {
    let mut stream = UnixStream::connect(socket).map_err(|e| {
        Error::Unavailable(match e.kind() {
            std::io::ErrorKind::NotFound if !installed() => Unavailable::NotInstalled,
            std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                Unavailable::NotRunning
            }
            _ => Unavailable::Failed(format!("{}: {e}", socket.display())),
        })
    })?;
    let failed = |e: std::io::Error| {
        Error::Unavailable(Unavailable::Failed(match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
                "yabai didn't answer in time".to_owned()
            }
            _ => format!("yabai: {e}"),
        }))
    };
    stream.set_read_timeout(Some(TIMEOUT)).map_err(failed)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(failed)?;
    stream.write_all(&encode(args)).map_err(failed)?;
    stream.shutdown(std::net::Shutdown::Write).map_err(failed)?;
    let mut reply = Vec::new();
    stream
        .take(MAX_REPLY)
        .read_to_end(&mut reply)
        .map_err(failed)?;
    decode(&reply)
}

/// What carries requests: the socket, or a recorder in tests.
pub(crate) trait Transport {
    fn send(&mut self, args: &[String]) -> Result<String, Error>;
}

/// The real socket.
pub(crate) struct Socket(pub PathBuf);

impl Transport for Socket {
    fn send(&mut self, args: &[String]) -> Result<String, Error> {
        request(&self.0, args)
    }
}

/// Reads displays, desktops and windows.
pub(crate) fn query(t: &mut dyn Transport) -> Result<Snapshot, Error> {
    let ask =
        |t: &mut dyn Transport, what: &str| t.send(&["query".to_owned(), format!("--{what}")]);
    let displays = ask(t, "displays")?;
    let spaces = ask(t, "spaces")?;
    let windows = ask(t, "windows")?;
    Snapshot::parse(&displays, &spaces, &windows)
        .map_err(|e| Error::Unavailable(Unavailable::Failed(e)))
}

/// A direction for `--insert` and drop zones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dir {
    North,
    East,
    South,
    West,
}

impl Dir {
    fn arg(self) -> &'static str {
        match self {
            Dir::North => "north",
            Dir::East => "east",
            Dir::South => "south",
            Dir::West => "west",
        }
    }

    pub(crate) fn place_label(self) -> &'static str {
        match self {
            Dir::North => "Place above",
            Dir::East => "Place right",
            Dir::South => "Place below",
            Dir::West => "Place left",
        }
    }
}

/// The edge a tiled window is resized by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edge {
    Top,
    Right,
    Bottom,
    Left,
}

/// `--mirror` axis: `X` flips top and bottom, `Y` flips left and right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Axis {
    X,
    Y,
}

/// One `yabai -m …` command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Cmd {
    FocusWindow(u32),
    FocusSpace(u32),
    SendToSpace {
        window: u32,
        space: u32,
    },
    Swap(u32, u32),
    Insert(u32, Dir),
    Warp(u32, u32),
    /// Moves a tiled window's edge by `delta` points (the split ratio stays within 0.1–0.9).
    Resize {
        window: u32,
        edge: Edge,
        delta: i32,
    },
    MoveTo {
        window: u32,
        x: i32,
        y: i32,
    },
    SizeTo {
        window: u32,
        w: i32,
        h: i32,
    },
    ToggleSplit(u32),
    ToggleFloat(u32),
    Close(u32),
    Rotate(u32),
    Mirror(u32, Axis),
    Balance(u32),
    SetLayout(u32, Layout),
    CreateSpace,
    DestroySpace(u32),
}

impl Cmd {
    pub(crate) fn args(&self) -> Vec<String> {
        let win = |id: &u32, rest: &[&str]| {
            let mut v = vec!["window".to_owned(), id.to_string()];
            v.extend(rest.iter().map(|s| (*s).to_owned()));
            v
        };
        let space = |n: &u32, rest: &[&str]| {
            let mut v = vec!["space".to_owned(), n.to_string()];
            v.extend(rest.iter().map(|s| (*s).to_owned()));
            v
        };
        let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect();
        match self {
            Cmd::FocusWindow(id) => words(&["window", "--focus", &id.to_string()]),
            Cmd::FocusSpace(n) => words(&["space", "--focus", &n.to_string()]),
            Cmd::SendToSpace { window, space: n } => win(window, &["--space", &n.to_string()]),
            Cmd::Swap(a, b) => win(a, &["--swap", &b.to_string()]),
            Cmd::Insert(id, dir) => win(id, &["--insert", dir.arg()]),
            Cmd::Warp(a, b) => win(a, &["--warp", &b.to_string()]),
            Cmd::Resize {
                window,
                edge,
                delta,
            } => {
                let spec = match edge {
                    Edge::Top => format!("top:0:{delta}"),
                    Edge::Right => format!("right:{delta}:0"),
                    Edge::Bottom => format!("bottom:0:{delta}"),
                    Edge::Left => format!("left:{delta}:0"),
                };
                win(window, &["--resize", &spec])
            }
            Cmd::MoveTo { window, x, y } => win(window, &["--move", &format!("abs:{x}:{y}")]),
            Cmd::SizeTo { window, w, h } => win(window, &["--resize", &format!("abs:{w}:{h}")]),
            Cmd::ToggleSplit(id) => win(id, &["--toggle", "split"]),
            Cmd::ToggleFloat(id) => win(id, &["--toggle", "float"]),
            Cmd::Close(id) => win(id, &["--close"]),
            Cmd::Rotate(n) => space(n, &["--rotate", "270"]),
            Cmd::Mirror(n, Axis::X) => space(n, &["--mirror", "x-axis"]),
            Cmd::Mirror(n, Axis::Y) => space(n, &["--mirror", "y-axis"]),
            Cmd::Balance(n) => space(n, &["--balance"]),
            Cmd::SetLayout(n, layout) => space(n, &["--layout", layout.arg()]),
            Cmd::CreateSpace => words(&["space", "--create"]),
            Cmd::DestroySpace(n) => space(n, &["--destroy"]),
        }
    }

    /// The command as `yabai -m` would be typed, for logs and tests.
    #[cfg(test)]
    pub(crate) fn line(&self) -> String {
        self.args().join(" ")
    }
}

/// What one action sends: usually one command; placing a window beside another takes a few
/// steps and a check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    One(Cmd),
    /// Put `window` on the `dir` side of `target`, on the same desktop.
    Place {
        window: u32,
        target: u32,
        dir: Dir,
    },
}

impl From<Cmd> for Plan {
    fn from(cmd: Cmd) -> Self {
        Plan::One(cmd)
    }
}

/// Runs a plan's commands in order.
///
/// Placing: `window B --insert <dir>`, then `window A --warp B`. Within one desktop, yabai's
/// warp picks the side nearest to where the window came from, which can override the insert,
/// so the two frames are read back and the windows swapped if A landed on the other side. If
/// the warp fails, the insert is sent again: it toggles off, which clears yabai's marker.
pub(crate) fn run_plan(t: &mut dyn Transport, plan: &Plan) -> Result<(), Error> {
    match plan {
        Plan::One(cmd) => t.send(&cmd.args()).map(drop),
        Plan::Place {
            window,
            target,
            dir,
        } => {
            t.send(&Cmd::Insert(*target, *dir).args())?;
            if let Err(e) = t.send(&Cmd::Warp(*window, *target).args()) {
                let _ = t.send(&Cmd::Insert(*target, *dir).args());
                return Err(e);
            }
            let frame = |t: &mut dyn Transport, id: u32| -> Option<Frame> {
                let json = t
                    .send(&[
                        "query".to_owned(),
                        "--windows".to_owned(),
                        "--window".to_owned(),
                        id.to_string(),
                    ])
                    .ok()?;
                let v: serde_json::Value = serde_json::from_str(&json).ok()?;
                serde_json::from_value(v.get("frame")?.clone()).ok()
            };
            if let (Some(a), Some(b)) = (frame(t, *window), frame(t, *target))
                && landed_opposite(a, b, *dir)
            {
                t.send(&Cmd::Swap(*window, *target).args())?;
            }
            Ok(())
        }
    }
}

/// Whether `a` ended up on the side of `b` opposite to `dir`.
fn landed_opposite(a: Frame, b: Frame, dir: Dir) -> bool {
    let (ax, ay) = a.center();
    let (bx, by) = b.center();
    match dir {
        Dir::East => ax < bx - 1.0,
        Dir::West => ax > bx + 1.0,
        Dir::South => ay < by - 1.0,
        Dir::North => ay > by + 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// Records what would be sent and answers from a script.
    #[derive(Default)]
    struct Script {
        sent: Vec<String>,
        replies: VecDeque<Result<String, Error>>,
    }

    impl Transport for Script {
        fn send(&mut self, args: &[String]) -> Result<String, Error> {
            self.sent.push(args.join(" "));
            self.replies.pop_front().unwrap_or(Ok(String::new()))
        }
    }

    #[test]
    fn encodes_like_the_yabai_client() {
        let bytes = encode(&["query", "--spaces"]);
        let body = b"query\0--spaces\0\0";
        assert_eq!(&bytes[..4], &(body.len() as i32).to_ne_bytes());
        assert_eq!(&bytes[4..], body);
        // An empty request is just the closing NUL.
        assert_eq!(
            encode::<&str>(&[]),
            [1i32.to_ne_bytes().as_slice(), b"\0"].concat()
        );
        // Stray NULs can't end an argument early.
        assert_eq!(&encode(&["a\0b"])[4..], b"ab\0\0");
    }

    #[test]
    fn decodes_answers_and_errors() {
        assert_eq!(decode(b"[]").unwrap(), "[]");
        assert_eq!(decode(b"").unwrap(), "");
        assert_eq!(
            decode(b"\x07could not locate window with the specified id '1'.\n"),
            Err(Error::Refused(
                "could not locate window with the specified id '1'.".to_owned()
            ))
        );
    }

    #[test]
    fn explains_errors() {
        assert_eq!(
            explain("could not locate the window to act on!"),
            "yabai: Could not locate the window to act on!"
        );
        assert!(
            explain("cannot create space due to an error with the scripting-addition.")
                .ends_with("(needs yabai's scripting addition)")
        );
        assert_eq!(explain(""), "yabai: yabai refused");
    }

    #[test]
    fn missing_socket_is_not_running_or_not_installed() {
        let dir = std::env::temp_dir().join(format!("launch-yabai-{}", std::process::id()));
        let err = request(&dir.join("none.socket"), &["query", "--spaces"]).unwrap_err();
        assert!(matches!(
            err,
            Error::Unavailable(Unavailable::NotRunning | Unavailable::NotInstalled)
        ));
        assert!(socket_path().to_string_lossy().starts_with("/tmp/yabai_"));
    }

    #[test]
    fn talks_to_a_socket_like_yabai_does() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("launch-yabai-sock-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("y.socket");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let mut got = Vec::new();
            for reply in [&b"[{\"index\":1}]"[..], b"\x07unknown command"] {
                let (mut conn, _) = listener.accept().unwrap();
                let mut req = Vec::new();
                conn.read_to_end(&mut req).unwrap();
                got.push(req);
                conn.write_all(reply).unwrap();
            }
            got
        });
        assert_eq!(
            request(&path, &["query", "--displays"]).unwrap(),
            "[{\"index\":1}]"
        );
        assert_eq!(
            request(&path, &["space", "--frobnicate"]),
            Err(Error::Refused("unknown command".to_owned()))
        );
        let got = server.join().unwrap();
        assert_eq!(got[0], encode(&["query", "--displays"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_lines() {
        let lines: Vec<String> = [
            Cmd::FocusWindow(7),
            Cmd::FocusSpace(3),
            Cmd::SendToSpace {
                window: 7,
                space: 2,
            },
            Cmd::Swap(1, 2),
            Cmd::Insert(2, Dir::West),
            Cmd::Warp(1, 2),
            Cmd::Resize {
                window: 1,
                edge: Edge::Right,
                delta: -40,
            },
            Cmd::Resize {
                window: 1,
                edge: Edge::Bottom,
                delta: 25,
            },
            Cmd::MoveTo {
                window: 1,
                x: 1600,
                y: 40,
            },
            Cmd::SizeTo {
                window: 1,
                w: 800,
                h: 600,
            },
            Cmd::ToggleSplit(1),
            Cmd::ToggleFloat(1),
            Cmd::Close(1),
            Cmd::Rotate(2),
            Cmd::Mirror(2, Axis::X),
            Cmd::Mirror(2, Axis::Y),
            Cmd::Balance(2),
            Cmd::SetLayout(2, Layout::Stack),
            Cmd::CreateSpace,
            Cmd::DestroySpace(4),
        ]
        .iter()
        .map(Cmd::line)
        .collect();
        assert_eq!(
            lines,
            [
                "window --focus 7",
                "space --focus 3",
                "window 7 --space 2",
                "window 1 --swap 2",
                "window 2 --insert west",
                "window 1 --warp 2",
                "window 1 --resize right:-40:0",
                "window 1 --resize bottom:0:25",
                "window 1 --move abs:1600:40",
                "window 1 --resize abs:800:600",
                "window 1 --toggle split",
                "window 1 --toggle float",
                "window 1 --close",
                "space 2 --rotate 270",
                "space 2 --mirror x-axis",
                "space 2 --mirror y-axis",
                "space 2 --balance",
                "space 2 --layout stack",
                "space --create",
                "space 4 --destroy",
            ]
        );
    }

    fn frame_json(x: f32, y: f32) -> Result<String, Error> {
        Ok(format!(
            r#"{{"id":1,"frame":{{"x":{x},"y":{y},"w":100.0,"h":100.0}}}}"#
        ))
    }

    #[test]
    fn placing_fixes_a_warp_that_landed_on_the_wrong_side() {
        let place = Plan::Place {
            window: 1,
            target: 2,
            dir: Dir::East,
        };
        // Landed left of the target: swapped.
        let mut t = Script {
            replies: [
                Ok(String::new()),
                Ok(String::new()),
                frame_json(0.0, 0.0),
                frame_json(200.0, 0.0),
            ]
            .into(),
            ..Script::default()
        };
        run_plan(&mut t, &place).unwrap();
        assert_eq!(
            t.sent,
            [
                "window 2 --insert east",
                "window 1 --warp 2",
                "query --windows --window 1",
                "query --windows --window 2",
                "window 1 --swap 2",
            ]
        );

        // Landed where asked: no swap.
        let mut t = Script {
            replies: [
                Ok(String::new()),
                Ok(String::new()),
                frame_json(200.0, 0.0),
                frame_json(0.0, 0.0),
            ]
            .into(),
            ..Script::default()
        };
        run_plan(&mut t, &place).unwrap();
        assert_eq!(t.sent.len(), 4);
    }

    #[test]
    fn a_failed_warp_clears_the_insert_marker() {
        let mut t = Script {
            replies: [Ok(String::new()), Err(Error::Refused("nope".to_owned()))].into(),
            ..Script::default()
        };
        let err = run_plan(
            &mut t,
            &Plan::Place {
                window: 1,
                target: 2,
                dir: Dir::North,
            },
        )
        .unwrap_err();
        assert_eq!(err, Error::Refused("nope".to_owned()));
        assert_eq!(
            t.sent,
            [
                "window 2 --insert north",
                "window 1 --warp 2",
                "window 2 --insert north",
            ]
        );
    }

    #[test]
    fn queries_all_three_lists() {
        let mut t = Script {
            replies: [
                Ok("[]".to_owned()),
                Ok("[]".to_owned()),
                Ok("[]".to_owned()),
            ]
            .into(),
            ..Script::default()
        };
        assert_eq!(query(&mut t).unwrap(), Snapshot::default());
        assert_eq!(
            t.sent,
            ["query --displays", "query --spaces", "query --windows"]
        );
    }

    /// Reads the running yabai, if there is one (read-only queries). `cargo test -- --ignored
    /// reads_the_running_yabai --nocapture`.
    #[test]
    #[ignore = "talks to the running yabai"]
    fn reads_the_running_yabai() {
        let snap = query(&mut Socket(socket_path())).expect("yabai answers");
        for s in &snap.spaces {
            let wins = snap.windows_on(s.index);
            let lines = layout::dividers(&snap, s.index);
            println!(
                "desktop {} on display {} ({:?}{}): {} windows, {} dividers",
                s.index,
                s.display,
                s.layout,
                if s.native_fullscreen {
                    ", full screen"
                } else {
                    ""
                },
                wins.len(),
                lines.map_or_else(|| "no reliable".to_owned(), |d| d.len().to_string()),
            );
        }
    }
}
