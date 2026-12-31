//! The sticky note on Hyprland. Wayland lets no app place its own window, and Hyprland would
//! tile the note like any other, so Launch gives the running Hyprland a window rule for it
//! (`eval hl.window_rule(…)`, nothing is written to the config): always floating, and each
//! time it opens, at the place and size it was left.

use launch_notes::WindowFrame;

use super::windows::{self, WindowAction};
use super::{Client, Monitor, clients, eval, lua_long_string, monitors, socket};

/// The note window's title (`notes_view::build_notes_app`).
pub const TITLE: &str = "Launch Notes";

/// Where a note goes the first time: this far from the top and right edges, as on macOS.
const MARGIN_TOP: f32 = 72.0;
const MARGIN_RIGHT: f32 = 32.0;

/// Whether this module places the note.
pub fn active() -> bool {
    !cfg!(test) && !rune::is_headless() && socket().is_some()
}

fn install(effects: &str) {
    // One name, so each call replaces the rule before it.
    let rule = format!(
        "hl.window_rule({{ name = \"launch-notes\", match = {{ class = \"^{}$\", title = \"^{TITLE}$\" }}, float = true{effects} }})",
        crate::LINUX_APP_ID.replace('.', "[.]"),
    );
    if let Err(err) = eval(&rule) {
        eprintln!("launch: notes: {err}");
    }
}

/// Makes the note float wherever it opens: at start and after a config reload.
pub fn always_float() {
    if active() {
        install("");
    }
}

/// The usable area of each monitor, the focused one first.
pub fn areas() -> Vec<[f32; 4]> {
    let mut list = monitors();
    list.sort_by_key(|m| !m.focused);
    list.iter().map(|m| [m.x, m.y, m.width, m.height]).collect()
}

/// Has the note open at `frame` (desktop coordinates), or at the top right of the focused
/// monitor.
pub fn open_at(frame: Option<WindowFrame>) {
    install(&placement(frame, &monitors()));
}

fn placement(frame: Option<WindowFrame>, monitors: &[Monitor]) -> String {
    let on = frame.and_then(|f| {
        let (cx, cy) = (f.x + f.width / 2.0, f.y + f.height / 2.0);
        let inside =
            |m: &&Monitor| cx >= m.x && cx < m.x + m.width && cy >= m.y && cy < m.y + m.height;
        Some((f, monitors.iter().find(inside)?))
    });
    let (width, height) = frame.map_or(
        (WindowFrame::DEFAULT_WIDTH, WindowFrame::DEFAULT_HEIGHT),
        |f| (f.width, f.height),
    );
    let (monitor, x, y) = match on {
        Some((f, m)) => (Some(m), f.x - m.origin.0, f.y - m.origin.1),
        None => {
            let Some(m) = monitors.iter().find(|m| m.focused).or(monitors.first()) else {
                return String::new();
            };
            let left = m.x - m.origin.0;
            (
                Some(m),
                left + (m.width - MARGIN_RIGHT - width).max(0.0),
                m.y - m.origin.1 + MARGIN_TOP.min((m.height - height).max(0.0)),
            )
        }
    };
    let monitor = monitor.map_or_else(String::new, |m| {
        format!(", monitor = {}", lua_long_string(&m.name))
    });
    format!(
        ", size = {{ {}, {} }}, move = {{ {}, {} }}{monitor}",
        width.round(),
        height.round(),
        x.round(),
        y.round(),
    )
}

fn window() -> Option<Client> {
    clients()
        .into_iter()
        .find(|c| c.class == crate::LINUX_APP_ID && c.title == TITLE)
}

/// Where the open note is.
pub fn frame() -> Option<WindowFrame> {
    let c = window()?;
    (!c.fullscreen).then_some(WindowFrame {
        x: c.at.0 as f32,
        y: c.at.1 as f32,
        width: c.size.0 as f32,
        height: c.size.1 as f32,
    })
}

/// Whether the open note is on a workspace that is showing; `None` when it isn't open.
pub fn on_shown_workspace() -> Option<bool> {
    let note = window()?;
    let shown = windows::workspaces()
        .iter()
        .any(|w| w.active && w.id == note.workspace_id);
    Some(shown || note.pinned)
}

/// Brings the open note to the workspace the user is on and focuses it.
pub fn bring_here() -> Result<(), String> {
    let Some(note) = window() else {
        return Ok(());
    };
    if on_shown_workspace() == Some(false)
        && let Some(here) = windows::current_workspace()
    {
        let action = WindowAction::MoveToWorkspace {
            workspace: here,
            follow: false,
        };
        windows::act(&note.address, &action)?;
    }
    windows::act(&note.address, &WindowAction::Focus)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: f32, focused: bool) -> Monitor {
        Monitor {
            id: 0,
            name: name.to_owned(),
            origin: (x, 0.0),
            x,
            y: 30.0,
            width: 1920.0,
            height: 1050.0,
            focused,
        }
    }

    #[test]
    fn a_note_opens_where_it_was_left() {
        let monitors = [monitor("DP-1", 0.0, true), monitor("DP-2", 1920.0, false)];
        let frame = WindowFrame {
            x: 2000.0,
            y: 100.0,
            width: 400.0,
            height: 300.0,
        };
        assert_eq!(
            placement(Some(frame), &monitors),
            ", size = { 400, 300 }, move = { 80, 100 }, monitor = [[DP-2]]"
        );
    }

    #[test]
    fn a_new_note_opens_at_the_top_right_below_the_bar() {
        let monitors = [monitor("DP-1", 0.0, false), monitor("DP-2", 1920.0, true)];
        assert_eq!(
            placement(None, &monitors),
            ", size = { 420, 480 }, move = { 1468, 102 }, monitor = [[DP-2]]"
        );
        assert_eq!(placement(None, &[]), "");
    }
}
