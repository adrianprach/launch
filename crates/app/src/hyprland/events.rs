//! Hyprland's event socket (`<instance dir>/.socket2.sock`): one background thread reads its
//! `EVENT>>DATA` lines and counts the ones Launch cares about, so cached replies (the theme's
//! border and window shape, the window and workspace lists, keyboard layouts, monitor sizes)
//! are refreshed when something changes instead of being re-read on every show. Event-driven,
//! no polling; the thread ends when Hyprland closes the socket.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::companion_socket;

/// What changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Topic {
    /// The config was reloaded (border colour, rounding, gaps, binds may differ).
    Config,
    /// A window opened, closed, moved or changed state.
    Windows,
    /// Workspaces were created, removed, renamed or switched.
    Workspaces,
    Monitors,
    /// The keyboard layout changed.
    Layout,
}

const TOPICS: usize = 5;

impl Topic {
    fn index(self) -> usize {
        self as usize
    }
}

/// The topics an event touches. Title changes are left out on purpose: terminals send them
/// on every keystroke.
fn topics(event: &str) -> &'static [Topic] {
    match event {
        "configreloaded" => &[Topic::Config],
        "openwindow" | "closewindow" | "movewindow" | "movewindowv2" => {
            &[Topic::Windows, Topic::Workspaces]
        }
        "changefloatingmode" | "fullscreen" | "pin" | "minimized" => &[Topic::Windows],
        "workspace" | "workspacev2" | "createworkspace" | "createworkspacev2"
        | "destroyworkspace" | "destroyworkspacev2" | "renameworkspace" | "activespecial"
        | "activespecialv2" | "moveworkspace" | "moveworkspacev2" => &[Topic::Workspaces],
        "focusedmon" | "focusedmonv2" => &[Topic::Workspaces, Topic::Monitors],
        "monitoradded" | "monitoraddedv2" | "monitorremoved" | "monitorremovedv2" => {
            &[Topic::Monitors, Topic::Workspaces]
        }
        "activelayout" => &[Topic::Layout],
        _ => &[],
    }
}

/// Change counters, one per [`Topic`], bumped by the listener thread.
#[derive(Default)]
pub struct Revisions {
    counts: [AtomicU64; TOPICS],
    running: AtomicBool,
}

impl Revisions {
    pub fn get(&self, topic: Topic) -> u64 {
        self.counts[topic.index()].load(Ordering::Acquire)
    }

    /// Whether the listener is connected; while it isn't, callers re-read instead of trusting
    /// their caches.
    pub fn running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn bump(&self, topic: Topic) {
        self.counts[topic.index()].fetch_add(1, Ordering::AcqRel);
    }
}

/// Starts the listener; `on_change` runs (on the listener thread) after each counted event.
/// `None` off Hyprland.
/// `on_custom` gets the name and data of events sent with `hl.dsp.event("name,data")`, which is
/// how Launch's own hotkeys and snippet keywords report back.
pub fn listen(
    on_change: impl Fn(Topic) + Send + 'static,
    on_custom: impl Fn(&str, &str) + Send + 'static,
) -> Option<Arc<Revisions>> {
    let path = companion_socket(".socket2.sock")?;
    let stream = UnixStream::connect(path).ok()?;
    let revisions = Arc::new(Revisions::default());
    revisions.running.store(true, Ordering::Release);
    let shared = Arc::clone(&revisions);
    let spawned = std::thread::Builder::new()
        .name("launch-hypr-events".to_owned())
        .spawn(move || {
            for line in BufReader::new(stream).lines() {
                let Ok(line) = line else { break };
                let (event, data) = line.split_once(">>").unwrap_or((line.as_str(), ""));
                if event == "custom" {
                    let (name, data) = data.split_once(',').unwrap_or((data, ""));
                    on_custom(name, data);
                }
                for &topic in topics(event) {
                    shared.bump(topic);
                    on_change(topic);
                }
            }
            shared.running.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        return None;
    }
    Some(revisions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_map_to_topics_and_titles_are_ignored() {
        assert_eq!(topics("configreloaded"), [Topic::Config]);
        assert_eq!(topics("openwindow"), [Topic::Windows, Topic::Workspaces]);
        assert_eq!(topics("focusedmon"), [Topic::Workspaces, Topic::Monitors]);
        assert_eq!(topics("activelayout"), [Topic::Layout]);
        assert!(topics("windowtitlev2").is_empty());
        assert!(topics("activewindow").is_empty());
        let r = Revisions::default();
        r.bump(Topic::Layout);
        assert_eq!(r.get(Topic::Layout), 1);
        assert_eq!(r.get(Topic::Config), 0);
    }
}
