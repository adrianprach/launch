//! Windows and workspaces: listing them (`j/clients`, `j/workspaces`, `j/activeworkspace`) and
//! acting on them through Hyprland 0.57's Lua dispatchers (`hl.dsp.focus`, `hl.dsp.window.*`,
//! `hl.dsp.workspace.toggle_special`). Requests only; Hyprland does the work.

use super::{Client, dispatch, lua_long_string, parse_clients, query, socket};

/// What can be done to one window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Focus,
    Close,
    ToggleFloating,
    ToggleFullscreen,
    ToggleMaximized,
    TogglePinned,
    Center,
    /// Move it to a workspace (a selector: `3`, `name:web`, `special:magic`); `follow` switches
    /// there too.
    MoveToWorkspace {
        workspace: String,
        follow: bool,
    },
    /// Move it to a monitor (by name), onto that monitor's active workspace.
    MoveToMonitor(String),
}

impl WindowAction {
    pub fn label(&self) -> String {
        match self {
            WindowAction::Focus => "Focus Window".to_owned(),
            WindowAction::Close => "Close Window".to_owned(),
            WindowAction::ToggleFloating => "Toggle Floating".to_owned(),
            WindowAction::ToggleFullscreen => "Toggle Fullscreen".to_owned(),
            WindowAction::ToggleMaximized => "Toggle Maximized".to_owned(),
            WindowAction::TogglePinned => "Toggle Pin (All Workspaces)".to_owned(),
            WindowAction::Center => "Center Window".to_owned(),
            WindowAction::MoveToWorkspace { workspace, follow } => {
                let name = workspace_label(workspace);
                if *follow {
                    format!("Move to {name} and Follow")
                } else {
                    format!("Move to {name}")
                }
            }
            WindowAction::MoveToMonitor(name) => format!("Move to Monitor {name}"),
        }
    }
}

/// "Workspace 3", "Workspace web", "Scratchpad magic" for a selector.
pub fn workspace_label(selector: &str) -> String {
    if let Some(name) = selector.strip_prefix("special:") {
        if name.is_empty() || name == "special" {
            "Scratchpad".to_owned()
        } else {
            format!("Scratchpad {name}")
        }
    } else {
        format!(
            "Workspace {}",
            selector.strip_prefix("name:").unwrap_or(selector)
        )
    }
}

/// A Lua value for a workspace selector: a number when it is one, else a string.
fn workspace_value(selector: &str) -> String {
    match selector.parse::<i64>() {
        Ok(n) => n.to_string(),
        Err(_) => lua_long_string(selector),
    }
}

/// The dispatch request for `action` on the window at `address`.
pub fn window_request(address: &str, action: &WindowAction) -> String {
    let window = lua_long_string(&format!("address:{address}"));
    let call = match action {
        WindowAction::Focus => format!("hl.dsp.focus({{ window = {window} }})"),
        WindowAction::Close => format!("hl.dsp.window.close({{ window = {window} }})"),
        WindowAction::ToggleFloating => {
            format!("hl.dsp.window.float({{ action = \"toggle\", window = {window} }})")
        }
        WindowAction::ToggleFullscreen => format!(
            "hl.dsp.window.fullscreen({{ mode = \"fullscreen\", action = \"toggle\", window = {window} }})"
        ),
        WindowAction::ToggleMaximized => format!(
            "hl.dsp.window.fullscreen({{ mode = \"maximized\", action = \"toggle\", window = {window} }})"
        ),
        WindowAction::TogglePinned => {
            format!("hl.dsp.window.pin({{ action = \"toggle\", window = {window} }})")
        }
        WindowAction::Center => format!("hl.dsp.window.center({{ window = {window} }})"),
        WindowAction::MoveToWorkspace { workspace, follow } => format!(
            "hl.dsp.window.move({{ workspace = {}, follow = {follow}, window = {window} }})",
            workspace_value(workspace)
        ),
        WindowAction::MoveToMonitor(monitor) => format!(
            "hl.dsp.window.move({{ monitor = {}, window = {window} }})",
            lua_long_string(monitor)
        ),
    };
    format!("/dispatch {call}")
}

/// Runs `action` on the window at `address`.
pub fn act(address: &str, action: &WindowAction) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    dispatch(&socket, &window_request(address, action))
}

/// The other apps' windows, most recently focused first (Launch's own are left out).
pub fn windows() -> Vec<Client> {
    query("j/clients")
        .map(|json| sorted_windows(parse_clients(&json)))
        .unwrap_or_default()
}

fn sorted_windows(mut list: Vec<Client>) -> Vec<Client> {
    list.retain(|c| c.class != crate::LINUX_APP_ID);
    // Never-focused windows (-1) go last, in Hyprland's order.
    list.sort_by_key(|c| (c.focus_history < 0, c.focus_history));
    list
}

/// The window that had focus before Launch: what window actions apply to.
pub fn previous_window() -> Option<Client> {
    let mut list = windows();
    // Hovering on the way to the launcher gives other windows focus too; skip those.
    let opened_over = crate::keep_focus::opened_over()
        .and_then(|address| list.iter().position(|w| w.address == address));
    (!list.is_empty()).then(|| list.swap_remove(opened_over.unwrap_or(0)))
}

/// The window with focus, or the last one that had it while one of Launch's own does.
pub(crate) fn most_recent() -> Option<Client> {
    windows().into_iter().next()
}

/// One workspace, from `j/workspaces`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub monitor: String,
    pub windows: u32,
    /// The title of its most recently focused window.
    pub last_title: String,
    /// Showing on its monitor right now.
    pub active: bool,
}

impl Workspace {
    pub fn special(&self) -> bool {
        self.id < 0
    }

    /// The selector that focuses it (`3`, `name:web`) or names its scratchpad (`special:x`).
    pub fn selector(&self) -> String {
        if self.special() {
            self.name.clone()
        } else if self.name == self.id.to_string() {
            self.id.to_string()
        } else {
            format!("name:{}", self.name)
        }
    }
}

/// Every workspace (regular ones by id, then scratchpads), with the active ones marked.
pub fn workspaces() -> Vec<Workspace> {
    let Some(socket) = socket() else {
        return Vec::new();
    };
    let reply = super::request(&socket, "[[BATCH]]j/workspaces;j/monitors").unwrap_or_default();
    parse_workspaces(&reply)
}

/// Reads a `j/workspaces;j/monitors` batch reply. A workspace is active when a monitor shows
/// it, as its regular or special workspace.
fn parse_workspaces(reply: &str) -> Vec<Workspace> {
    let mut values = serde_json::Deserializer::from_str(reply).into_iter::<serde_json::Value>();
    let Some(Ok(serde_json::Value::Array(list))) = values.next() else {
        return Vec::new();
    };
    let monitors = match values.next() {
        Some(Ok(serde_json::Value::Array(m))) => m,
        _ => Vec::new(),
    };
    let active: Vec<i64> = monitors
        .iter()
        .flat_map(|m| {
            ["activeWorkspace", "specialWorkspace"]
                .into_iter()
                .filter_map(|key| m.get(key)?.get("id")?.as_i64())
        })
        .filter(|id| *id != 0)
        .collect();
    let mut out: Vec<Workspace> = list
        .iter()
        .filter_map(|w| {
            let id = w.get("id")?.as_i64()?;
            let text = |key: &str| w.get(key).and_then(|v| v.as_str()).unwrap_or("").to_owned();
            Some(Workspace {
                id,
                name: text("name"),
                monitor: text("monitor"),
                windows: w
                    .get("windows")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(0),
                last_title: text("lastwindowtitle"),
                active: active.contains(&id),
            })
        })
        .collect();
    out.sort_by_key(|w| (w.special(), w.id.abs()));
    out
}

/// The selector of the workspace the user is on.
pub fn current_workspace() -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&query("j/activeworkspace")?).ok()?;
    let workspace = Workspace {
        id: v.get("id")?.as_i64()?,
        name: v.get("name")?.as_str()?.to_owned(),
        ..Workspace::default()
    };
    Some(workspace.selector())
}

/// Switches to a workspace (selector from [`Workspace::selector`]).
pub fn focus_workspace(selector: &str) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    dispatch(
        &socket,
        &format!(
            "/dispatch hl.dsp.focus({{ workspace = {} }})",
            workspace_value(selector)
        ),
    )
}

/// Shows or hides a scratchpad (`special:magic`, or `special` for the unnamed one).
pub fn toggle_special(selector: &str) -> Result<(), String> {
    let socket = socket().ok_or("needs Hyprland")?;
    let name = selector
        .strip_prefix("special:")
        .unwrap_or(selector)
        .trim_start_matches("special");
    dispatch(
        &socket,
        &format!(
            "/dispatch hl.dsp.workspace.toggle_special({})",
            lua_long_string(name)
        ),
    )
}

/// Sample windows for headless scenes and tests.
pub fn sample_windows() -> Vec<Client> {
    let window = |address: &str, class: &str, title: &str, ws: i64, history: i64| Client {
        address: address.to_owned(),
        pid: 1000 + history as i32,
        class: class.to_owned(),
        title: title.to_owned(),
        workspace_id: ws,
        workspace_name: ws.to_string(),
        monitor: 0,
        focus_history: history,
        ..Client::default()
    };
    vec![
        window("0x1", "firefox", "Hyprland Wiki — Mozilla Firefox", 1, 0),
        Client {
            floating: true,
            ..window("0x2", "foot", "~/dev/launch — nvim", 2, 1)
        },
        window("0x3", "org.gnome.Nautilus", "Downloads", 2, 2),
        Client {
            pinned: true,
            floating: true,
            ..window("0x4", "mpv", "talk.mkv — mpv", 3, 3)
        },
    ]
}

/// Sample workspaces for headless scenes and tests.
pub fn sample_workspaces() -> Vec<Workspace> {
    let ws = |id: i64, name: &str, windows: u32, title: &str, active: bool| Workspace {
        id,
        name: name.to_owned(),
        monitor: "eDP-1".to_owned(),
        windows,
        last_title: title.to_owned(),
        active,
    };
    vec![
        ws(1, "1", 1, "Hyprland Wiki — Mozilla Firefox", true),
        ws(2, "2", 2, "~/dev/launch — nvim", false),
        ws(3, "3", 1, "talk.mkv — mpv", false),
        ws(-98, "special:magic", 1, "notes", false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_requests_use_lua_dispatchers() {
        assert_eq!(
            window_request("0x55", &WindowAction::Focus),
            "/dispatch hl.dsp.focus({ window = [[address:0x55]] })"
        );
        assert_eq!(
            window_request("0x55", &WindowAction::ToggleMaximized),
            "/dispatch hl.dsp.window.fullscreen({ mode = \"maximized\", action = \"toggle\", window = [[address:0x55]] })"
        );
        assert_eq!(
            window_request(
                "0x55",
                &WindowAction::MoveToWorkspace {
                    workspace: "3".into(),
                    follow: false
                }
            ),
            "/dispatch hl.dsp.window.move({ workspace = 3, follow = false, window = [[address:0x55]] })"
        );
        assert_eq!(
            window_request(
                "0x55",
                &WindowAction::MoveToWorkspace {
                    workspace: "special:magic".into(),
                    follow: true
                }
            ),
            "/dispatch hl.dsp.window.move({ workspace = [[special:magic]], follow = true, window = [[address:0x55]] })"
        );
        assert_eq!(
            window_request("0x55", &WindowAction::MoveToMonitor("DP-1".into())),
            "/dispatch hl.dsp.window.move({ monitor = [[DP-1]], window = [[address:0x55]] })"
        );
    }

    #[test]
    fn windows_sort_by_focus_and_skip_launch() {
        let list = vec![
            Client {
                address: "a".into(),
                focus_history: -1,
                ..Client::default()
            },
            Client {
                address: "launch".into(),
                class: crate::LINUX_APP_ID.into(),
                focus_history: 0,
                ..Client::default()
            },
            Client {
                address: "b".into(),
                focus_history: 2,
                ..Client::default()
            },
            Client {
                address: "c".into(),
                focus_history: 1,
                ..Client::default()
            },
        ];
        let order: Vec<String> = sorted_windows(list)
            .into_iter()
            .map(|c| c.address)
            .collect();
        assert_eq!(order, ["c", "b", "a"]);
    }

    #[test]
    fn workspaces_parse_with_active_and_specials_last() {
        let reply = r#"[
            {"id": 2, "name": "2", "monitor": "eDP-1", "windows": 3, "lastwindowtitle": "nvim"},
            {"id": -98, "name": "special:magic", "monitor": "eDP-1", "windows": 1, "lastwindowtitle": ""},
            {"id": 1, "name": "web", "monitor": "eDP-1", "windows": 1, "lastwindowtitle": "Firefox"}
        ]


        [{"name": "eDP-1", "activeWorkspace": {"id": 1, "name": "web"},
          "specialWorkspace": {"id": 0, "name": ""}}]"#;
        let list = parse_workspaces(reply);
        let ids: Vec<i64> = list.iter().map(|w| w.id).collect();
        assert_eq!(ids, [1, 2, -98]);
        assert!(list[0].active && !list[1].active && !list[2].active);
        assert_eq!(list[0].selector(), "name:web");
        assert_eq!(list[1].selector(), "2");
        assert_eq!(list[2].selector(), "special:magic");
        assert_eq!(workspace_label("special:magic"), "Scratchpad magic");
        assert_eq!(workspace_label("name:web"), "Workspace web");
        assert!(parse_workspaces("nope").is_empty());
    }
}
