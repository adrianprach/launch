//! What yabai reports: displays, desktops (spaces) and windows, parsed from the JSON replies to
//! `query --displays`, `query --spaces` and `query --windows`.
//!
//! Frames are global screen coordinates in points (the primary display's top-left is 0, 0),
//! as yabai gives them. Fields this screen doesn't use are ignored, and missing ones fall back to
//! defaults, so older and newer yabai versions both parse.

use serde::Deserialize;

/// A rectangle in global screen points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
pub(crate) struct Frame {
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub w: f32,
    #[serde(default)]
    pub h: f32,
}

impl Frame {
    pub(crate) const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub(crate) fn right(&self) -> f32 {
        self.x + self.w
    }

    pub(crate) fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub(crate) fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x <= self.right() && y >= self.y && y <= self.bottom()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Display {
    pub index: u32,
    pub frame: Frame,
    /// Its desktops' indexes, left to right.
    pub spaces: Vec<u32>,
    pub has_focus: bool,
}

/// A desktop's layout (`type` in the query).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Layout {
    #[default]
    Bsp,
    Stack,
    Float,
}

impl Layout {
    pub(crate) fn arg(self) -> &'static str {
        match self {
            Layout::Bsp => "bsp",
            Layout::Stack => "stack",
            Layout::Float => "float",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Layout::Bsp => "Tiled",
            Layout::Stack => "Stacked",
            Layout::Float => "Floating",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "stack" => Layout::Stack,
            "float" => Layout::Float,
            _ => Layout::Bsp,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Space {
    /// Mission Control's number for the desktop, 1-based across all displays.
    pub index: u32,
    pub label: String,
    pub layout: Layout,
    pub display: u32,
    /// The window ids yabai lists on it (sticky windows appear on every desktop).
    pub windows: Vec<u32>,
    pub has_focus: bool,
    pub is_visible: bool,
    pub native_fullscreen: bool,
}

/// How a tiled window's parent node is split (`split-type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Split {
    #[default]
    None,
    /// Side by side, divided by a vertical line.
    Vertical,
    /// One above the other, divided by a horizontal line.
    Horizontal,
}

/// Which child of its parent a tiled window is (`split-child`); `None` when it isn't tiled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Child {
    #[default]
    None,
    First,
    Second,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Window {
    pub id: u32,
    pub pid: i32,
    pub app: String,
    pub title: String,
    pub frame: Frame,
    pub space: u32,
    pub display: u32,
    pub split: Split,
    pub child: Child,
    pub stack_index: u32,
    pub floating: bool,
    pub minimized: bool,
    pub hidden: bool,
    pub visible: bool,
    pub has_focus: bool,
    pub sticky: bool,
    pub can_move: bool,
    pub can_resize: bool,
    pub native_fullscreen: bool,
}

impl Window {
    /// The title, or the app's name for windows without one.
    pub(crate) fn label(&self) -> &str {
        if self.title.trim().is_empty() {
            &self.app
        } else {
            &self.title
        }
    }
}

/// Everything one refresh read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub displays: Vec<Display>,
    /// By index.
    pub spaces: Vec<Space>,
    pub windows: Vec<Window>,
}

impl Snapshot {
    pub(crate) fn parse(displays: &str, spaces: &str, windows: &str) -> Result<Self, String> {
        let displays: Vec<RawDisplay> =
            serde_json::from_str(displays).map_err(|e| format!("yabai's display list: {e}"))?;
        let spaces: Vec<RawSpace> =
            serde_json::from_str(spaces).map_err(|e| format!("yabai's desktop list: {e}"))?;
        let windows: Vec<RawWindow> =
            serde_json::from_str(windows).map_err(|e| format!("yabai's window list: {e}"))?;
        let mut snap = Snapshot {
            displays: displays.into_iter().map(RawDisplay::into_display).collect(),
            spaces: spaces.into_iter().map(RawSpace::into_space).collect(),
            windows: windows.into_iter().map(RawWindow::into_window).collect(),
        };
        snap.displays.sort_by_key(|d| d.index);
        snap.spaces.sort_by_key(|s| s.index);
        Ok(snap)
    }

    pub(crate) fn space(&self, index: u32) -> Option<&Space> {
        self.spaces.iter().find(|s| s.index == index)
    }

    pub(crate) fn display(&self, index: u32) -> Option<&Display> {
        self.displays.iter().find(|d| d.index == index)
    }

    pub(crate) fn window(&self, id: u32) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    /// The display a desktop is on, or the first one.
    pub(crate) fn display_of(&self, space: &Space) -> Option<&Display> {
        self.display(space.display).or(self.displays.first())
    }

    /// The desktop the user is on (the focused display's visible one).
    pub(crate) fn focused_space(&self) -> Option<&Space> {
        self.spaces
            .iter()
            .find(|s| s.has_focus)
            .or_else(|| self.spaces.iter().find(|s| s.is_visible))
            .or(self.spaces.first())
    }

    /// Windows drawn on desktop `index`, back to front: minimised and hidden windows are left
    /// out (yabai still lists them), as are windows yabai says aren't on screen while their
    /// desktop is. A sticky window shows on the desktop it belongs to.
    pub(crate) fn windows_on(&self, index: u32) -> Vec<&Window> {
        let Some(space) = self.space(index) else {
            return Vec::new();
        };
        let mut out: Vec<&Window> = self
            .windows
            .iter()
            .filter(|w| w.space == index && shown(w, space))
            .collect();
        // yabai lists a desktop's windows front to back; draw the back ones first.
        let rank = |w: &Window| {
            space
                .windows
                .iter()
                .position(|id| *id == w.id)
                .unwrap_or(usize::MAX)
        };
        out.sort_by_key(|w| std::cmp::Reverse(rank(w)));
        match space.layout {
            Layout::Stack => out.sort_by_key(|w| (w.has_focus, w.stack_index)),
            // Tiled windows first, floating ones over them.
            _ => out.sort_by_key(|w| w.floating || !is_tiled(w, space)),
        }
        out
    }

    /// The windows on a desktop in reading order (left to right, then top to bottom), for the
    /// window list and Tab.
    pub(crate) fn windows_in_order(&self, index: u32) -> Vec<&Window> {
        let mut out = self.windows_on(index);
        let Some(space) = self.space(index) else {
            return out;
        };
        out.sort_by(|a, b| {
            let loose = |w: &Window| !is_tiled(w, space);
            loose(a)
                .cmp(&loose(b))
                .then(
                    (a.frame.x / 8.0)
                        .round()
                        .total_cmp(&(b.frame.x / 8.0).round()),
                )
                .then(a.frame.y.total_cmp(&b.frame.y))
                .then(a.id.cmp(&b.id))
        });
        out
    }
}

fn shown(w: &Window, space: &Space) -> bool {
    !w.minimized && !w.hidden && (w.visible || !space.is_visible)
}

/// Whether yabai tiles `w` on `space` (it has a place in the split tree).
pub(crate) fn is_tiled(w: &Window, space: &Space) -> bool {
    space.layout == Layout::Bsp && !w.floating && w.child != Child::None && !space.native_fullscreen
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawDisplay {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    frame: Frame,
    #[serde(default)]
    spaces: Vec<u32>,
    #[serde(default)]
    has_focus: bool,
}

impl RawDisplay {
    fn into_display(self) -> Display {
        Display {
            index: self.index,
            frame: self.frame,
            spaces: self.spaces,
            has_focus: self.has_focus,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawSpace {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    label: String,
    #[serde(default, rename = "type")]
    kind: String,
    #[serde(default)]
    display: u32,
    #[serde(default)]
    windows: Vec<u32>,
    #[serde(default)]
    has_focus: bool,
    #[serde(default)]
    is_visible: bool,
    #[serde(default)]
    is_native_fullscreen: bool,
}

impl RawSpace {
    fn into_space(self) -> Space {
        Space {
            index: self.index,
            label: self.label,
            layout: Layout::parse(&self.kind),
            display: self.display,
            windows: self.windows,
            has_focus: self.has_focus,
            is_visible: self.is_visible,
            native_fullscreen: self.is_native_fullscreen,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct RawWindow {
    id: u32,
    #[serde(default)]
    pid: i32,
    #[serde(default)]
    app: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    frame: Frame,
    #[serde(default)]
    space: u32,
    #[serde(default)]
    display: u32,
    #[serde(default)]
    split_type: String,
    #[serde(default)]
    split_child: String,
    #[serde(default)]
    stack_index: u32,
    #[serde(default)]
    is_floating: bool,
    #[serde(default)]
    is_minimized: bool,
    #[serde(default)]
    is_hidden: bool,
    #[serde(default)]
    is_visible: bool,
    #[serde(default)]
    has_focus: bool,
    #[serde(default)]
    is_sticky: bool,
    #[serde(default = "yes")]
    can_move: bool,
    #[serde(default = "yes")]
    can_resize: bool,
    #[serde(default)]
    is_native_fullscreen: bool,
}

fn yes() -> bool {
    true
}

impl RawWindow {
    fn into_window(self) -> Window {
        Window {
            id: self.id,
            pid: self.pid,
            app: self.app,
            title: self.title,
            frame: self.frame,
            space: self.space,
            display: self.display,
            split: match self.split_type.as_str() {
                "vertical" => Split::Vertical,
                "horizontal" => Split::Horizontal,
                _ => Split::None,
            },
            child: match self.split_child.as_str() {
                "first_child" => Child::First,
                "second_child" => Child::Second,
                _ => Child::None,
            },
            stack_index: self.stack_index,
            floating: self.is_floating,
            minimized: self.is_minimized,
            hidden: self.is_hidden,
            visible: self.is_visible,
            has_focus: self.has_focus,
            sticky: self.is_sticky,
            can_move: self.can_move,
            can_resize: self.can_resize,
            native_fullscreen: self.is_native_fullscreen,
        }
    }
}

// ----- sample data (tests and headless scenes) -----------------------------------------------

/// The built-in display's size in the sample, and the external one beside it.
const BUILT_IN: Frame = Frame::new(0.0, 0.0, 1512.0, 982.0);
const EXTERNAL: Frame = Frame::new(1512.0, -458.0, 2560.0, 1440.0);

/// Window gap and padding in the sample (yabai's `window_gap` / `*_padding`).
const GAP: f32 = 10.0;
/// Menu bar plus top padding.
const TOP: f32 = 43.0;

/// The app each sample pid belongs to, with its bundle when macOS ships it.
pub(crate) const SAMPLE_APPS: &[(i32, &str, Option<&str>)] = &[
    (
        501,
        "Terminal",
        Some("/System/Applications/Utilities/Terminal.app"),
    ),
    (502, "Zed", None),
    (503, "Safari", Some("/Applications/Safari.app")),
    (504, "Messages", Some("/System/Applications/Messages.app")),
    (505, "Mail", Some("/System/Applications/Mail.app")),
    (506, "Calendar", Some("/System/Applications/Calendar.app")),
    (507, "Notes", Some("/System/Applications/Notes.app")),
    (508, "Figma", None),
    (509, "Music", Some("/System/Applications/Music.app")),
    (
        510,
        "Finder",
        Some("/System/Library/CoreServices/Finder.app"),
    ),
    (511, "Preview", Some("/System/Applications/Preview.app")),
];

fn sample_pid(app: &str) -> i32 {
    SAMPLE_APPS
        .iter()
        .find(|(_, name, _)| *name == app)
        .map_or(0, |(pid, _, _)| *pid)
}

struct W {
    id: u32,
    app: &'static str,
    title: &'static str,
    frame: Frame,
    split: Split,
    child: Child,
}

fn tiled(
    id: u32,
    app: &'static str,
    title: &'static str,
    frame: Frame,
    split: Split,
    child: Child,
) -> W {
    W {
        id,
        app,
        title,
        frame,
        split,
        child,
    }
}

fn loose(id: u32, app: &'static str, title: &'static str, frame: Frame) -> W {
    tiled(id, app, title, frame, Split::None, Child::None)
}

/// A desktop's usable area on `d` (inside the padding, below the menu bar).
fn area(d: Frame) -> Frame {
    Frame::new(d.x + GAP, d.y + TOP, d.w - 2.0 * GAP, d.h - TOP - GAP)
}

/// Splits `f` side by side at `ratio`, leaving the gap between.
fn split_v(f: Frame, ratio: f32) -> (Frame, Frame) {
    let left = ((f.w - GAP) * ratio).round();
    (
        Frame::new(f.x, f.y, left, f.h),
        Frame::new(f.x + left + GAP, f.y, f.w - left - GAP, f.h),
    )
}

/// Splits `f` one above the other at `ratio`.
fn split_h(f: Frame, ratio: f32) -> (Frame, Frame) {
    let top = ((f.h - GAP) * ratio).round();
    (
        Frame::new(f.x, f.y, f.w, top),
        Frame::new(f.x, f.y + top + GAP, f.w, f.h - top - GAP),
    )
}

/// Seven desktops on two displays: tiled, a floating window, an empty one, a native
/// full-screen one, and a stacked one; the user is on desktop 1.
pub(crate) fn sample() -> Snapshot {
    use Child::{First, Second};
    use Split::{Horizontal, Vertical};
    let built_in = area(BUILT_IN);
    let external = area(EXTERNAL);

    let (code_left, code_right) = split_v(built_in, 0.55);
    let (code_top, code_bottom) = split_h(code_right, 0.5);
    let (web_left, web_right) = split_v(built_in, 0.5);
    let (design_left, design_right) = split_v(external, 0.6);
    let (design_top, design_bottom) = split_h(design_right, 0.5);
    let (design_bl, design_br) = split_v(design_bottom, 0.5);

    let desktops: Vec<(&str, Layout, u32, bool, Vec<W>)> = vec![
        (
            "code",
            Layout::Bsp,
            1,
            false,
            vec![
                tiled(
                    801,
                    "Zed",
                    "spaces_view.rs — launch",
                    code_left,
                    Vertical,
                    First,
                ),
                tiled(
                    808,
                    "Terminal",
                    "cargo test --workspace",
                    code_top,
                    Horizontal,
                    First,
                ),
                tiled(815, "Terminal", "git log", code_bottom, Horizontal, Second),
            ],
        ),
        (
            "web",
            Layout::Bsp,
            1,
            false,
            vec![
                tiled(
                    822,
                    "Safari",
                    "yabai wiki — Commands",
                    web_left,
                    Vertical,
                    First,
                ),
                tiled(
                    829,
                    "Safari",
                    "Rune — Layout guide",
                    web_right,
                    Vertical,
                    Second,
                ),
                loose(
                    836,
                    "Notes",
                    "Spaces feature ideas",
                    Frame::new(540.0, 600.0, 440.0, 330.0),
                ),
            ],
        ),
        ("chat", Layout::Bsp, 1, false, {
            let (l, r) = split_v(built_in, 0.5);
            vec![
                tiled(843, "Messages", "Family", l, Vertical, First),
                tiled(850, "Mail", "Inbox — 3 unread", r, Vertical, Second),
            ]
        }),
        ("", Layout::Bsp, 1, false, vec![]),
        (
            "",
            Layout::Bsp,
            1,
            true,
            vec![loose(857, "Preview", "thesis-draft.pdf", BUILT_IN)],
        ),
        (
            "design",
            Layout::Bsp,
            2,
            false,
            vec![
                tiled(
                    864,
                    "Figma",
                    "Launch — Spaces",
                    design_left,
                    Vertical,
                    First,
                ),
                tiled(871, "Safari", "Rune docs", design_top, Horizontal, First),
                tiled(878, "Calendar", "December 2026", design_bl, Vertical, First),
                tiled(885, "Finder", "launch", design_br, Vertical, Second),
            ],
        ),
        (
            "media",
            Layout::Stack,
            2,
            false,
            vec![
                tiled(
                    892,
                    "Music",
                    "Now Playing",
                    external,
                    Split::None,
                    Child::None,
                ),
                tiled(
                    899,
                    "Calendar",
                    "Week 52",
                    external,
                    Split::None,
                    Child::None,
                ),
            ],
        ),
    ];

    let mut snap = Snapshot {
        displays: vec![
            Display {
                index: 1,
                frame: BUILT_IN,
                spaces: vec![1, 2, 3, 4, 5],
                has_focus: true,
            },
            Display {
                index: 2,
                frame: EXTERNAL,
                spaces: vec![6, 7],
                has_focus: false,
            },
        ],
        ..Snapshot::default()
    };
    for (i, (label, layout, display, fullscreen, windows)) in desktops.into_iter().enumerate() {
        let index = i as u32 + 1;
        let visible = index == 1 || index == 6;
        snap.spaces.push(Space {
            index,
            label: label.to_owned(),
            layout,
            display,
            windows: windows.iter().rev().map(|w| w.id).collect(),
            has_focus: index == 1,
            is_visible: visible,
            native_fullscreen: fullscreen,
        });
        for (k, w) in windows.into_iter().enumerate() {
            let stacked = layout == Layout::Stack;
            snap.windows.push(Window {
                id: w.id,
                pid: sample_pid(w.app),
                app: w.app.to_owned(),
                title: w.title.to_owned(),
                frame: w.frame,
                space: index,
                display,
                split: w.split,
                child: if stacked { Child::First } else { w.child },
                stack_index: if stacked { k as u32 + 1 } else { 0 },
                floating: !fullscreen && !stacked && w.child == Child::None,
                visible,
                has_focus: index == 1 && k == 0,
                can_move: true,
                can_resize: true,
                native_fullscreen: fullscreen,
                ..Window::default()
            });
        }
    }
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shaped like a real yabai 7.1 reply (made-up titles), including fields this screen
    /// ignores, a sticky window listed on every desktop, a minimised window and one without an
    /// Accessibility reference.
    const DISPLAYS: &str = r#"[{
        "id":3, "uuid":"A5517A78", "index":1, "label":"",
        "frame":{"x":0.0000,"y":0.0000,"w":1920.0000,"h":1080.0000},
        "spaces":[1, 2], "has-focus":true
    },{
        "id":1, "uuid":"37D8832A", "index":2, "label":"",
        "frame":{"x":1920.0000,"y":98.0000,"w":1512.0000,"h":982.0000},
        "spaces":[3], "has-focus":false
    }]"#;

    const SPACES: &str = r#"[{
        "id":7, "uuid":"4895", "index":1, "label":"code", "type":"bsp", "display":1,
        "windows":[20840, 21221, 8510, 99], "first-window":20840, "last-window":21221,
        "has-focus":true, "is-visible":true, "is-native-fullscreen":false
    },{
        "id":6, "uuid":"B987", "index":2, "label":"", "type":"stack", "display":1,
        "windows":[2857, 99], "first-window":2857, "last-window":2857,
        "has-focus":false, "is-visible":false, "is-native-fullscreen":false
    },{
        "id":8, "uuid":"EF06", "index":3, "label":"", "type":"float", "display":2,
        "windows":[20994, 99], "has-focus":false, "is-visible":true, "is-native-fullscreen":true
    }]"#;

    const WINDOWS: &str = r#"[{
        "id":20840, "pid":37637, "app":"Zen", "title":"Docs",
        "scratchpad":"", "frame":{"x":12.0,"y":43.0,"w":942.0,"h":1025.0},
        "role":"AXWindow", "subrole":"AXStandardWindow", "root-window":true,
        "display":1, "space":1, "level":0, "sub-level":0, "layer":"normal",
        "sub-layer":"normal", "opacity":1.0, "split-type":"vertical",
        "split-child":"first_child", "stack-index":0, "can-move":true, "can-resize":true,
        "has-focus":true, "has-shadow":true, "has-parent-zoom":false,
        "has-fullscreen-zoom":false, "has-ax-reference":true, "is-native-fullscreen":false,
        "is-visible":true, "is-minimized":false, "is-hidden":false, "is-floating":false,
        "is-sticky":false, "is-grabbed":false
    },{
        "id":21221, "pid":40001, "app":"Obsidian", "title":"",
        "frame":{"x":966.0,"y":43.0,"w":942.0,"h":1025.0},
        "display":1, "space":1, "split-type":"vertical", "split-child":"second_child",
        "stack-index":0, "is-visible":true, "is-floating":false
    },{
        "id":8510, "pid":40002, "app":"Docker Desktop", "title":"Containers",
        "frame":{"x":12.0,"y":562.0,"w":1191.0,"h":600.0},
        "display":1, "space":1, "split-type":"none", "split-child":"none",
        "is-visible":false, "is-minimized":true
    },{
        "id":99, "pid":40003, "app":"Claude", "title":"",
        "frame":{"x":510.0,"y":206.0,"w":900.0,"h":700.0},
        "display":1, "space":2, "split-type":"none", "split-child":"none",
        "is-visible":false, "is-sticky":true, "is-floating":true,
        "can-move":false, "has-ax-reference":false
    },{
        "id":2857, "pid":40004, "app":"Notes", "title":"Ideas",
        "frame":{"x":12.0,"y":43.0,"w":1896.0,"h":1025.0},
        "display":1, "space":2, "split-type":"none", "split-child":"second_child",
        "stack-index":1, "is-visible":false
    },{
        "id":20994, "pid":40005, "app":"Telegram", "title":"Chats",
        "frame":{"x":1920.0,"y":98.0,"w":1512.0,"h":982.0},
        "display":2, "space":3, "split-type":"none", "split-child":"none",
        "is-visible":true, "is-native-fullscreen":true
    }]"#;

    #[test]
    fn parses_a_real_shaped_reply() {
        let snap = Snapshot::parse(DISPLAYS, SPACES, WINDOWS).unwrap();
        assert_eq!(snap.displays.len(), 2);
        assert_eq!(
            snap.displays[1].frame,
            Frame::new(1920.0, 98.0, 1512.0, 982.0)
        );
        assert_eq!(snap.displays[0].spaces, [1, 2]);

        assert_eq!(snap.spaces.len(), 3);
        let code = snap.space(1).unwrap();
        assert_eq!(
            (code.label.as_str(), code.layout, code.has_focus),
            ("code", Layout::Bsp, true)
        );
        assert_eq!(snap.space(2).unwrap().layout, Layout::Stack);
        assert!(snap.space(3).unwrap().native_fullscreen);

        let zen = snap.window(20840).unwrap();
        assert_eq!(zen.split, Split::Vertical);
        assert_eq!(zen.child, Child::First);
        assert!(zen.has_focus && zen.can_move);
        assert_eq!(snap.window(21221).unwrap().label(), "Obsidian", "no title");
        assert!(!snap.window(99).unwrap().can_move);
        assert_eq!(snap.focused_space().map(|s| s.index), Some(1));
    }

    #[test]
    fn leaves_out_minimised_hidden_and_off_screen_windows() {
        let snap = Snapshot::parse(DISPLAYS, SPACES, WINDOWS).unwrap();
        let ids = |i| snap.windows_on(i).iter().map(|w| w.id).collect::<Vec<_>>();
        // Docker is minimised; the sticky Claude window belongs to desktop 2 only.
        assert_eq!(ids(1), [21221, 20840]);
        // Desktop 2 isn't showing, so its windows count even though yabai says not visible.
        assert_eq!(ids(2), [99, 2857]);
        assert_eq!(ids(3), [20994]);
        assert!(ids(9).is_empty());
        let order: Vec<u32> = snap.windows_in_order(1).iter().map(|w| w.id).collect();
        assert_eq!(order, [20840, 21221], "left to right");
    }

    #[test]
    fn rejects_replies_that_arent_json_lists() {
        assert!(Snapshot::parse("{}", "[]", "[]").is_err());
        assert!(Snapshot::parse("[]", "nope", "[]").is_err());
        let empty = Snapshot::parse("[]", "[]", "[]").unwrap();
        assert!(empty.focused_space().is_none());
    }

    #[test]
    fn sample_covers_every_state() {
        let snap = sample();
        assert_eq!(snap.spaces.len(), 7);
        assert_eq!(snap.displays.len(), 2);
        assert!(snap.windows_on(4).is_empty(), "an empty desktop");
        assert!(snap.space(5).unwrap().native_fullscreen);
        assert_eq!(snap.space(7).unwrap().layout, Layout::Stack);
        let web = snap.space(2).unwrap();
        let notes = snap.window(836).unwrap();
        assert!(notes.floating && !is_tiled(notes, web));
        assert!(is_tiled(snap.window(822).unwrap(), web));
        for w in &snap.windows {
            let d = snap.display(w.display).unwrap();
            assert!(
                w.frame.x >= d.frame.x && w.frame.right() <= d.frame.right() + 0.5,
                "{} fits its display",
                w.id
            );
        }
    }
}
