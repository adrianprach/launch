//! Spaces (macOS, powered by yabai): a Mission Control-like overview inside the launcher.
//! Desktops are grouped by display, each a small map of its windows drawn from their frames
//! with the apps' icons. Clicking an app focuses that window (switching desktop) and hides
//! Launch; clicking a desktop goes there. Typing filters windows by app or title and desktops
//! by number or label.
//!
//! yabai is asked when the screen opens, after each action and when the active desktop
//! changes; never while the screen is hidden. Tests and headless scenes use
//! [`yabai::model::sample`] and record what they would send.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{
    Color, Cursor, Drag, El, Key, KeyEvent, Phase, ScrollSpec, TextEdit, TextStyle, Tx, col, el,
    row, spacer, text, text_input,
};

mod arrange;

pub(crate) use arrange::View;

use crate::theme::Palette;
use crate::yabai::model::{self, Frame, Layout, Snapshot, Space, Split, Window};
use crate::yabai::worker::{Outcome, Worker};
use crate::yabai::{Axis, Cmd, Dir, Error, Plan, Unavailable};
use crate::{Launcher, LauncherMode, PanelActionId, PanelActionItem, is_cmd_char};

/// Tile colour slot for the Spaces command.
pub(crate) const SPACES_TILE: usize = 5;

/// Desktops per row in the overview.
const COLUMNS: usize = 5;
/// How long a toast stays.
const TOAST_FOR: Duration = Duration::from_millis(2600);
/// How far the pointer travels before pressing on a window becomes dragging it.
const DRAG_START: f32 = 5.0;

/// ⌃1 … ⌃9, the keycaps for "Move to" desktops 1–9.
const CTRL_DIGITS: [&[&str]; 9] = [
    &["⌃", "1"],
    &["⌃", "2"],
    &["⌃", "3"],
    &["⌃", "4"],
    &["⌃", "5"],
    &["⌃", "6"],
    &["⌃", "7"],
    &["⌃", "8"],
    &["⌃", "9"],
];

thread_local! {
    static RECORDED: RefCell<Vec<Plan>> = const { RefCell::new(Vec::new()) };
}

/// What tests and headless runs would have sent.
#[cfg(test)]
pub(crate) fn take_recorded() -> Vec<Plan> {
    RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

/// What the screen shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    /// Waiting for the first answer.
    #[default]
    Loading,
    Ready,
    Unavailable(Unavailable),
}

/// The selected desktop (by index) and, optionally, one of its windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sel {
    pub space: u32,
    pub window: Option<u32>,
}

/// A window being dragged onto another desktop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WinDrag {
    pub window: u32,
    /// Past [`DRAG_START`]: a drag rather than a click.
    pub moved: bool,
    /// The pointer, in window points.
    pub at: [f32; 2],
    /// The desktop card under the pointer.
    pub over: Option<u32>,
    /// Arrange: the tiled window under the pointer on the large map, and where beside it the
    /// dragged one would go (`None`: swap with it).
    pub zone: Option<(u32, Option<Dir>)>,
}

/// Launcher-side state for the Spaces screen (lives in `Launcher::spaces`).
#[derive(Default)]
pub(crate) struct SpacesUi {
    pub(crate) query: TextEdit,
    pub(crate) status: Status,
    pub(crate) snap: Option<Snapshot>,
    pub(crate) sel: Sel,
    /// Overview, or one desktop large to arrange.
    pub(crate) view: View,
    /// Arrange: a split line or floating window being moved.
    pub(crate) gesture: Option<arrange::Gesture>,
    /// Arrange: where windows were just put, shown until yabai's next answer.
    preview: HashMap<u32, Frame>,
    /// Arrange: the large map's rect in window points.
    big: [f32; 4],
    /// Arrange: the window under the pointer on the large map.
    hover_win: Option<u32>,
    /// A short message over the panel (yabai's errors, what an action did) and when it goes.
    pub(crate) toast: Option<(String, Instant)>,
    /// The "go" action waiting for yabai; the launcher hides when it succeeds.
    going: Option<u64>,
    /// The desktop under the pointer.
    hovered: Option<u32>,
    /// A desktop waiting for ↵ to be removed.
    pub(crate) confirm: Option<u32>,
    pub(crate) drag: Option<WinDrag>,
    /// Each desktop card's rect in window points, for dropping windows on them.
    cards: HashMap<u32, [f32; 4]>,
    /// Each card's map rect in window points, for dropping a window onto another.
    maps: HashMap<u32, [f32; 4]>,
    /// The panel's origin in window points (overlays are placed inside it).
    origin: [f32; 2],
    /// What to say once yabai has done an action, by its id.
    after: HashMap<u64, String>,
    /// Display names, by yabai's display index.
    display_names: HashMap<u32, String>,
    /// App bundles for icons, by pid.
    icons: HashMap<i32, PathBuf>,
    worker: Worker,
}

impl SpacesUi {
    pub(crate) fn reset(&mut self) {
        let worker = std::mem::take(&mut self.worker);
        *self = Self {
            worker,
            ..Self::default()
        };
    }

    pub(crate) fn set_waker(&self, waker: rune::Waker) {
        self.worker.set_waker(waker);
    }
}

/// Talks to the running yabai, or uses samples in tests and headless scenes.
fn live() -> bool {
    !cfg!(test) && !rune::is_headless()
}

// ----- names, filtering ----------------------------------------------------------------------

/// A desktop's name: its label, "Full screen" or "Desktop n".
pub(crate) fn space_name(space: &Space) -> String {
    if !space.label.is_empty() {
        space.label.clone()
    } else if space.native_fullscreen {
        "Full screen".to_owned()
    } else {
        format!("Desktop {}", space.index)
    }
}

fn words(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
}

/// A desktop matches one word that is its number, or the start of its label.
fn space_hit(space: &Space, words: &[String]) -> bool {
    match words {
        [w] => {
            *w == space.index.to_string()
                || (!space.label.is_empty() && space.label.to_lowercase().starts_with(w.as_str()))
        }
        _ => false,
    }
}

/// A window matches when every word is in its app name or title.
fn window_hit(w: &Window, words: &[String]) -> bool {
    let hay = format!("{} {}", w.app, w.title).to_lowercase();
    words.iter().all(|word| hay.contains(word.as_str()))
}

impl SpacesUi {
    fn words(&self) -> Vec<String> {
        words(&self.query.text)
    }

    /// Matches for the query, desktops first, in order.
    pub(crate) fn hits(&self) -> Vec<Sel> {
        let words = self.words();
        let Some(snap) = &self.snap else {
            return Vec::new();
        };
        if words.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<Sel> = snap
            .spaces
            .iter()
            .filter(|s| space_hit(s, &words))
            .map(|s| Sel {
                space: s.index,
                window: None,
            })
            .collect();
        for s in &snap.spaces {
            for w in snap.windows_in_order(s.index) {
                if window_hit(w, &words) {
                    out.push(Sel {
                        space: s.index,
                        window: Some(w.id),
                    });
                }
            }
        }
        out
    }

    fn space(&self, index: u32) -> Option<&Space> {
        self.snap.as_ref()?.space(index)
    }

    fn selected_space(&self) -> Option<&Space> {
        self.space(self.sel.space)
    }

    fn selected_window(&self) -> Option<&Window> {
        let id = self.sel.window?;
        self.snap.as_ref()?.window(id)
    }

    fn focused_index(&self) -> Option<u32> {
        self.snap.as_ref()?.focused_space().map(|s| s.index)
    }

    pub(crate) fn show_toast(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), Instant::now() + TOAST_FOR));
    }

    /// The desktop card under a window point.
    fn card_at(&self, x: f32, y: f32) -> Option<u32> {
        self.cards
            .iter()
            .find(|(i, [cx, cy, w, h])| {
                x >= *cx && x < cx + w && y >= *cy && y < cy + h && self.space(**i).is_some()
            })
            .map(|(i, _)| *i)
    }

    /// Dragging window `id` to window point (`x`, `y`) over a desktop card's map: the tiled
    /// window under the pointer there, and which side of it the dragged one would go (`None`:
    /// swap with it). Works across desktops.
    fn card_zone(&self, id: u32, x: f32, y: f32) -> Option<(u32, Option<Dir>)> {
        let snap = self.snap.as_ref()?;
        let w = snap.window(id)?;
        let from = snap.space(w.space)?;
        if from.native_fullscreen || w.native_fullscreen {
            return None;
        }
        let (index, [mx, my, mw, mh]) = self
            .maps
            .iter()
            .find(|(i, [mx, my, mw, mh])| {
                x >= *mx && x < mx + mw && y >= *my && y < my + mh && self.space(**i).is_some()
            })
            .map(|(i, r)| (*i, *r))?;
        let space = snap.space(index)?;
        // On its own desktop only a tiled window is placed; from elsewhere any window can be.
        if space.index == w.space && !model::is_tiled(w, space) {
            return None;
        }
        let display = snap.display_of(space)?;
        let geom = crate::yabai::layout::MapGeom::new(display.frame, mw, mh);
        let (gx, gy) = geom.global_point(x - mx, y - my);
        let target = snap
            .windows_on(index)
            .into_iter()
            .rev()
            .filter(|t| t.id != id && model::is_tiled(t, space))
            .find(|t| t.frame.contains(gx, gy))?;
        Some((
            target.id,
            crate::yabai::layout::drop_zone(target.frame, gx, gy),
        ))
    }
}

// ----- entering, refreshing, results ---------------------------------------------------------

impl Launcher {
    pub(crate) fn enter_spaces_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Spaces;
        self.action_panel.close();
        self.clipboard_filter_open = false;
        self.snippet_filter_open = false;
        self.ql.prompt = None;
        self.ql.editor = None;
        self.clear_all_field_focus();
        self.spaces.reset();
        self.spaces.query.focused = true;
        self.refresh_spaces();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("spaces-query", false);
        }
    }

    pub(crate) fn exit_spaces_mode(&mut self, tx: Option<&mut Tx>) {
        self.mode = LauncherMode::Root;
        self.action_panel.close();
        self.clear_all_field_focus();
        self.spaces.reset();
        self.query.focused = true;
        self.recompute_filter_sync();
        if let Some(tx) = tx {
            self.sync_window_size(tx);
            tx.focus_when_shown("query", false);
        }
    }

    /// Asks yabai again (or loads the samples).
    pub(crate) fn refresh_spaces(&mut self) {
        if live() {
            self.spaces.worker.refresh();
        } else {
            self.apply_spaces_snapshot(Ok(model::sample()));
        }
    }

    /// Reloads when the launcher is shown again on this screen: the query and selection start
    /// over, as the desktops may have changed while it was hidden.
    pub(crate) fn resume_spaces(&mut self) {
        self.spaces.query.clear();
        self.spaces.sel.window = None;
        self.spaces.sel.space = self.spaces.focused_index().unwrap_or(0);
        self.spaces.toast = None;
        self.spaces.going = None;
        self.refresh_spaces();
    }

    /// The active desktop changed: read the desktops again while the screen is showing.
    /// Returns whether the launcher should hide as usual (a "go" is on its way).
    pub(crate) fn spaces_desktop_changed(&mut self) -> bool {
        if self.spaces.going.is_some() {
            return true;
        }
        self.spaces.sel.space = 0;
        self.spaces.sel.window = None;
        self.refresh_spaces();
        false
    }

    fn apply_spaces_snapshot(&mut self, result: Result<Snapshot, Error>) {
        match result {
            Ok(snap) => {
                let first = self.spaces.snap.is_none();
                if live() {
                    self.spaces.icons = crate::processes::list()
                        .into_iter()
                        .filter_map(|p| Some((p.pid, p.bundle_path?)))
                        .collect();
                    self.spaces.display_names = display_names(&snap);
                } else {
                    self.spaces.icons = model::SAMPLE_APPS
                        .iter()
                        .filter_map(|(pid, _, path)| Some((*pid, PathBuf::from((*path)?))))
                        .collect();
                    self.spaces.display_names = [
                        (1, "Built-in display".to_owned()),
                        (2, "External display".to_owned()),
                    ]
                    .into();
                }
                let sel = self.spaces.sel;
                let focused = snap.focused_space().map_or(0, |s| s.index);
                let mut next = sel;
                if first || snap.space(sel.space).is_none() {
                    next = Sel {
                        space: focused,
                        window: None,
                    };
                }
                if let Some(id) = next.window {
                    match snap.window(id) {
                        Some(w) if snap.windows_on(w.space).iter().any(|x| x.id == id) => {
                            // A window sent to another desktop stays selected there.
                            next.space = w.space;
                        }
                        _ => next.window = None,
                    }
                }
                self.spaces.snap = Some(snap);
                self.spaces.sel = next;
                self.spaces.status = Status::Ready;
                self.spaces.preview.clear();
            }
            Err(Error::Unavailable(why)) => {
                self.spaces.status = Status::Unavailable(why);
                self.spaces.snap = None;
            }
            Err(Error::Refused(msg)) => {
                // A query yabai refused: keep what is showing and say why.
                self.spaces.show_toast(crate::yabai::explain(&msg));
                if self.spaces.snap.is_none() {
                    self.spaces.status =
                        Status::Unavailable(Unavailable::Failed(crate::yabai::explain(&msg)));
                }
            }
        }
    }

    /// Poll hook: takes yabai's answers and clears an old toast.
    pub(crate) fn poll_spaces(&mut self, tx: &mut Tx) -> bool {
        if self.mode != LauncherMode::Spaces {
            // Answers that land after the screen closed are dropped.
            let _ = self.spaces.worker.take();
            return false;
        }
        let mut changed = false;
        for outcome in self.spaces.worker.take() {
            changed = true;
            match outcome {
                Outcome::Snapshot(result) => self.apply_spaces_snapshot(result),
                Outcome::Ran { id, result } => self.spaces_ran(id, result, tx),
            }
        }
        if let Some((_, until)) = &self.spaces.toast {
            let now = Instant::now();
            if now >= *until {
                self.spaces.toast = None;
                changed = true;
            } else {
                tx.wake_after(*until - now);
            }
        }
        changed
    }

    fn spaces_ran(&mut self, id: u64, result: Result<(), Error>, tx: &mut Tx) {
        let going = self.spaces.going == Some(id);
        match result {
            Ok(()) if going => {
                self.spaces.going = None;
                crate::reset_and_close_launching(self, tx);
            }
            Ok(()) => {
                if let Some(message) = self.spaces.after.remove(&id) {
                    self.spaces.show_toast(message);
                }
            }
            Err(e) => {
                if going {
                    self.spaces.going = None;
                }
                self.spaces.after.remove(&id);
                self.spaces.show_toast(e.message());
            }
        }
    }

    /// Sends `plan` to yabai (recorded in tests and headless runs). Returns its id when live.
    pub(crate) fn send_spaces(&mut self, plan: Plan) -> Option<u64> {
        if live() {
            Some(self.spaces.worker.run(plan))
        } else {
            RECORDED.with(|r| r.borrow_mut().push(plan));
            None
        }
    }

    /// Sends `plan`, and says `done` once yabai has done it.
    fn send_spaces_then(&mut self, plan: Plan, done: Option<String>) {
        match (self.send_spaces(plan), done) {
            (Some(id), Some(message)) => {
                self.spaces.after.insert(id, message);
            }
            (None, Some(message)) => self.spaces.show_toast(message),
            (_, None) => {}
        }
    }

    /// Sends window `id` to desktop `to`, or says why it can't go.
    pub(crate) fn spaces_send_window(&mut self, id: u32, to: u32) {
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let Some(w) = snap.window(id) else {
            return;
        };
        let Some(target) = snap.space(to) else {
            self.spaces.show_toast(format!("There's no desktop {to}"));
            return;
        };
        if w.space == to {
            return;
        }
        if target.native_fullscreen {
            self.spaces
                .show_toast("yabai can’t move windows into a full-screen space");
            return;
        }
        if w.native_fullscreen || snap.space(w.space).is_some_and(|s| s.native_fullscreen) {
            self.spaces
                .show_toast("Leave full screen first to move this window");
            return;
        }
        let message = format!("{} moved to {}", w.app, space_name(target));
        self.spaces.confirm = None;
        self.send_spaces_then(
            Cmd::SendToSpace {
                window: id,
                space: to,
            }
            .into(),
            Some(message),
        );
    }

    /// Puts window `id` beside `target` (`dir`), or swaps the two (`None`); `target` may be on
    /// another desktop, which the window then moves to.
    pub(crate) fn spaces_place(&mut self, id: u32, target: u32, dir: Option<Dir>) {
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let (Some(w), Some(t)) = (snap.window(id), snap.window(target)) else {
            return;
        };
        if w.native_fullscreen || snap.space(w.space).is_some_and(|s| s.native_fullscreen) {
            self.spaces
                .show_toast("Leave full screen first to move this window");
            return;
        }
        let message = (w.space != t.space)
            .then(|| snap.space(t.space))
            .flatten()
            .map(|to| format!("{} moved to {}", w.app, space_name(to)));
        let plan = match dir {
            Some(dir) => Plan::Place {
                window: id,
                target,
                dir,
            },
            None => Cmd::Swap(id, target).into(),
        };
        self.spaces.confirm = None;
        self.send_spaces_then(plan, message);
    }

    /// A desktop's own action (rotate, flip, balance, layout), refused on full-screen ones.
    fn spaces_desktop_cmd(&mut self, cmd: impl FnOnce(u32) -> Cmd) {
        let Some(space) = self.spaces.selected_space() else {
            return;
        };
        if space.native_fullscreen {
            self.spaces
                .show_toast("yabai can’t rearrange a full-screen desktop");
            return;
        }
        let plan = cmd(space.index).into();
        self.send_spaces_then(plan, None);
    }

    /// Remove Desktop: asks first, and keeps one desktop on each display.
    fn spaces_ask_remove(&mut self) {
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let Some(space) = self.spaces.selected_space() else {
            return;
        };
        let others = snap
            .spaces
            .iter()
            .filter(|s| s.display == space.display && s.index != space.index)
            .filter(|s| !s.native_fullscreen)
            .count();
        if others == 0 {
            self.spaces
                .show_toast("Each display keeps at least one desktop");
            return;
        }
        self.spaces.confirm = Some(space.index);
    }

    /// ↵: focus the selected window (switching desktop), or go to the selected desktop; then
    /// hide. Not running: try again. Confirming: remove the desktop.
    pub(crate) fn spaces_go(&mut self, tx: &mut Tx) {
        if let Some(index) = self.spaces.confirm.take() {
            self.send_spaces_then(Cmd::DestroySpace(index).into(), None);
            return;
        }
        if matches!(self.spaces.status, Status::Unavailable(_)) {
            self.spaces.status = Status::Loading;
            self.refresh_spaces();
            return;
        }
        if !self.spaces.words().is_empty() && self.spaces.hits().is_empty() {
            return;
        }
        let plan = match (self.spaces.selected_window(), self.spaces.selected_space()) {
            (Some(w), _) => Some(Cmd::FocusWindow(w.id)),
            (None, Some(s)) if Some(s.index) != self.spaces.focused_index() => {
                Some(Cmd::FocusSpace(s.index))
            }
            (None, Some(_)) => None,
            (None, None) => return,
        };
        match plan.map(|cmd| self.send_spaces(cmd.into())) {
            // Hide once yabai has done it, so an error can still show here.
            Some(Some(id)) => self.spaces.going = Some(id),
            _ => crate::reset_and_close_launching(self, tx),
        }
    }

    /// Selects a window and goes to it (a click on its app).
    pub(crate) fn spaces_go_to_window(&mut self, id: u32, tx: &mut Tx) {
        let Some(space) = self
            .spaces
            .snap
            .as_ref()
            .and_then(|s| s.window(id))
            .map(|w| w.space)
        else {
            return;
        };
        self.spaces.sel = Sel {
            space,
            window: Some(id),
        };
        self.spaces.query.clear();
        self.spaces_go(tx);
    }

    /// Selects a desktop and goes there (a click on it in the overview).
    pub(crate) fn spaces_go_to_space(&mut self, index: u32, tx: &mut Tx) {
        self.spaces.sel = Sel {
            space: index,
            window: None,
        };
        self.spaces.query.clear();
        self.spaces_go(tx);
    }

    fn spaces_select(&mut self, sel: Sel, tx: &mut Tx) {
        self.spaces.sel = sel;
        self.spaces.confirm_clear();
        let key = match sel.window {
            Some(id) => format!("space-win-{id}"),
            None => format!("space-card-{}", sel.space),
        };
        tx.scroll_into_view(key);
    }
}

impl SpacesUi {
    /// Moving on cancels a pending Remove Desktop.
    fn confirm_clear(&mut self) {
        self.confirm = None;
    }
}

impl Launcher {
    /// A window tile's drag: past a few points it lifts, a ghost follows the pointer and the
    /// card under it lights up; letting go over another desktop sends the window there.
    fn spaces_drag(&mut self, id: u32, d: &mut Drag, _tx: &mut Tx) {
        let [x, y] = d.window_point();
        match d.phase {
            Phase::Down => {
                self.spaces.drag = Some(WinDrag {
                    window: id,
                    moved: false,
                    at: [x, y],
                    over: None,
                    zone: None,
                });
            }
            Phase::Move => {
                let over = self.spaces.card_at(x, y);
                let Some(g) = self.spaces.drag.as_mut() else {
                    return;
                };
                if !g.moved {
                    if d.dx.hypot(d.dy) < DRAG_START {
                        return;
                    }
                    g.moved = true;
                    if let Some(space) = self.spaces.snap.as_ref().and_then(|n| n.window(id)) {
                        self.spaces.sel = Sel {
                            space: space.space,
                            window: Some(id),
                        };
                    }
                    self.spaces.confirm = None;
                }
                g.at = [x, y];
                g.over = over;
                let zone = self.spaces.card_zone(id, x, y);
                if let Some(g) = self.spaces.drag.as_mut() {
                    g.zone = zone;
                }
            }
            Phase::Up => {
                let g = self.spaces.drag.take();
                if d.cancelled() || !g.is_some_and(|g| g.moved) {
                    return;
                }
                if let Some((target, dir)) = self.spaces.card_zone(id, x, y) {
                    self.spaces_place(id, target, dir);
                } else if let Some(to) = self.spaces.card_at(x, y) {
                    self.spaces_send_window(id, to);
                }
            }
        }
    }
}

/// Display names from the system, matched to yabai's displays by their origin.
fn display_names(snap: &Snapshot) -> HashMap<u32, String> {
    let system = rune::displays();
    snap.displays
        .iter()
        .filter_map(|d| {
            let name = system.iter().find_map(|sd| {
                let [x, y, _, _] = sd.native_bounds();
                ((x as f32 - d.frame.x).abs() < 1.0 && (y as f32 - d.frame.y).abs() < 1.0)
                    .then(|| sd.name.clone())
                    .flatten()
            })?;
            Some((d.index, name))
        })
        .collect()
}

// ----- keyboard ------------------------------------------------------------------------------

/// The overview's grid: each desktop's (row, column), rows counted across displays.
fn grid_cells(snap: &Snapshot) -> Vec<(u32, usize, usize)> {
    let mut out = Vec::new();
    let mut row = 0;
    for d in &snap.displays {
        let spaces: Vec<&Space> = snap
            .spaces
            .iter()
            .filter(|s| s.display == d.index)
            .collect();
        for (i, s) in spaces.iter().enumerate() {
            out.push((s.index, row + i / COLUMNS, i % COLUMNS));
        }
        row += spaces.len().div_ceil(COLUMNS).max(1);
    }
    // Desktops on a display yabai didn't list.
    for s in &snap.spaces {
        if !out.iter().any(|(i, _, _)| *i == s.index) {
            out.push((s.index, row, 0));
            row += 1;
        }
    }
    out
}

impl Launcher {
    fn spaces_arrow(&mut self, key: &Key, tx: &mut Tx) {
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let back = matches!(key, Key::Left | Key::Up);
        let hits = self.spaces.hits();
        if !self.spaces.words().is_empty() {
            if hits.is_empty() {
                return;
            }
            let at = hits.iter().position(|h| *h == self.spaces.sel);
            let n = hits.len() as isize;
            let next = match at {
                Some(i) => (i as isize + if back { -1 } else { 1 }).rem_euclid(n),
                None => 0,
            };
            self.spaces_select(hits[next as usize], tx);
            return;
        }
        let order: Vec<u32> = snap.spaces.iter().map(|s| s.index).collect();
        if order.is_empty() {
            return;
        }
        let at = order
            .iter()
            .position(|i| *i == self.spaces.sel.space)
            .unwrap_or(0);
        let target = match key {
            Key::Left | Key::Right => {
                let n = order.len() as isize;
                order[(at as isize + if back { -1 } else { 1 }).rem_euclid(n) as usize]
            }
            _ => {
                let cells = grid_cells(snap);
                let Some(&(_, r, c)) = cells.iter().find(|(i, _, _)| *i == self.spaces.sel.space)
                else {
                    return;
                };
                let want = if back { r.checked_sub(1) } else { Some(r + 1) };
                let Some(want) = want else {
                    return;
                };
                let Some(&(i, _, _)) = cells
                    .iter()
                    .filter(|(_, rr, _)| *rr == want)
                    .min_by_key(|(_, _, cc)| cc.abs_diff(c))
                else {
                    return;
                };
                i
            }
        };
        self.spaces_select(
            Sel {
                space: target,
                window: None,
            },
            tx,
        );
    }

    /// Tab: the next window on the selected desktop (after the last, the desktop itself).
    fn spaces_step(&mut self, delta: isize, tx: &mut Tx) {
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let mut list: Vec<Option<u32>> = vec![None];
        list.extend(
            snap.windows_in_order(self.spaces.sel.space)
                .iter()
                .map(|w| Some(w.id)),
        );
        let at = list
            .iter()
            .position(|w| *w == self.spaces.sel.window)
            .unwrap_or(0) as isize;
        let next = list[(at + delta).rem_euclid(list.len() as isize) as usize];
        let sel = Sel {
            space: self.spaces.sel.space,
            window: next,
        };
        self.spaces_select(sel, tx);
    }
}

/// ⌃1 … ⌃9: the desktop number.
fn ctrl_digit(ev: &KeyEvent) -> Option<u32> {
    let m = ev.mods;
    if !m.ctrl || m.cmd || m.alt || m.logo {
        return None;
    }
    let c = match &ev.key {
        Key::Command(c) => *c,
        Key::Text(t) if t.chars().count() == 1 => t.chars().next()?,
        _ => return None,
    };
    c.to_digit(10).filter(|n| (1..=9).contains(n))
}

pub(crate) fn handle_spaces_key(s: &mut Launcher, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(n) = ctrl_digit(ev) {
        match s.spaces.sel.window {
            Some(id) => s.spaces_send_window(id, n),
            None => s.spaces.show_toast("Select a window first with Tab"),
        }
        return true;
    }
    if is_cmd_char(ev, 'k') {
        s.toggle_action_panel(tx);
        return true;
    }
    if is_cmd_char(ev, 'r') {
        s.spaces.toast = None;
        s.refresh_spaces();
        return true;
    }
    if is_cmd_char(ev, 'e') {
        match s.spaces.view {
            View::Overview => s.spaces_arrange(s.spaces.sel.space, tx),
            View::Arrange => s.spaces_leave_arrange(tx),
        }
        return true;
    }
    let mods = ev.mods;
    let plain = !mods.cmd && !mods.ctrl && !mods.alt && !mods.logo;
    let arrow = match &ev.key {
        Key::Left => Some(Dir::West),
        Key::Right => Some(Dir::East),
        Key::Up => Some(Dir::North),
        Key::Down => Some(Dir::South),
        _ => None,
    };
    if let Some(dir) = arrow
        && !mods.cmd
        && !mods.ctrl
        && !mods.logo
        && (mods.shift || mods.alt)
    {
        if mods.alt {
            s.spaces_nudge(dir);
        } else {
            s.spaces_swap_toward(dir);
        }
        return true;
    }
    match &ev.key {
        Key::Escape if plain => {
            if s.spaces.confirm.take().is_some() {
                // Cancels Remove Desktop.
            } else if s.spaces.gesture.take().is_some() || s.spaces.drag.take().is_some() {
                // Drops a drag under way.
            } else if !s.spaces.query.text.is_empty() {
                s.spaces.query.clear();
                s.spaces.sel = Sel {
                    space: s.spaces.focused_index().unwrap_or(s.spaces.sel.space),
                    window: None,
                };
                s.refocus_active_input(Some(tx));
            } else if s.spaces.view == View::Arrange {
                s.spaces_leave_arrange(tx);
            } else {
                s.exit_spaces_mode(Some(tx));
            }
            true
        }
        Key::Up | Key::Down
            if plain
                && !mods.shift
                && s.spaces.view == View::Arrange
                && s.spaces.words().is_empty() =>
        {
            s.spaces_step(if ev.key == Key::Up { -1 } else { 1 }, tx);
            true
        }
        Key::Left | Key::Right | Key::Up | Key::Down if plain && !mods.shift => {
            s.spaces_arrow(&ev.key, tx);
            true
        }
        Key::Tab if plain => {
            s.spaces_step(if mods.shift { -1 } else { 1 }, tx);
            true
        }
        _ => false,
    }
}

impl Launcher {
    /// Typing: select the first match, or the current desktop when the query is cleared.
    pub(crate) fn spaces_query_changed(&mut self) {
        self.spaces.confirm = None;
        let hits = self.spaces.hits();
        if let Some(first) = hits.first() {
            self.spaces.sel = *first;
        } else if self.spaces.words().is_empty() {
            self.spaces.sel = Sel {
                space: self.spaces.focused_index().unwrap_or(self.spaces.sel.space),
                window: None,
            };
        }
    }
}

// ----- ⌘K action panel -----------------------------------------------------------------------

/// What a Spaces action-panel entry does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SpacesAction {
    Go,
    Arrange,
    MoveTo(u32),
    ToggleSplit,
    ToggleFloat,
    CloseWindow,
    Rotate,
    Mirror(Axis),
    Balance,
    Layout(Layout),
    NewDesktop,
    RemoveDesktop,
    Reload,
}

/// The layouts in the order they are offered.
const LAYOUTS: [Layout; 3] = [Layout::Bsp, Layout::Stack, Layout::Float];

pub(crate) fn spaces_panel_actions(s: &Launcher) -> (String, Vec<PanelActionItem>) {
    let mut actions = Vec::new();
    let mut push = |action: SpacesAction,
                    group: u8,
                    label: String,
                    keycaps: &'static [&'static str],
                    destructive: bool| {
        actions.push(PanelActionItem {
            id: PanelActionId::Spaces(action),
            group,
            label,
            keycaps,
            destructive,
        })
    };
    let ui = &s.spaces;
    let snap = ui.snap.as_ref();
    let title = match (ui.selected_window(), ui.selected_space(), snap) {
        (Some(w), space, Some(snap)) => {
            push(
                SpacesAction::Go,
                0,
                "Go to Window".to_owned(),
                &["↵"],
                false,
            );
            let full = space.is_some_and(|s| s.native_fullscreen) || w.native_fullscreen;
            if let Some(space) = space.filter(|s| s.layout == Layout::Bsp && !full) {
                if model::is_tiled(w, space) && w.split != Split::None {
                    push(
                        SpacesAction::ToggleSplit,
                        1,
                        "Change Split Direction".to_owned(),
                        &[],
                        false,
                    );
                }
                let label = if w.floating {
                    "Tile Window"
                } else {
                    "Float Window"
                };
                push(SpacesAction::ToggleFloat, 1, label.to_owned(), &[], false);
            }
            if !full {
                for other in &snap.spaces {
                    if other.index == w.space || other.native_fullscreen {
                        continue;
                    }
                    let keycaps = CTRL_DIGITS
                        .get(other.index.wrapping_sub(1) as usize)
                        .copied()
                        .unwrap_or(&[]);
                    push(
                        SpacesAction::MoveTo(other.index),
                        2,
                        format!("Move to {}", space_name(other)),
                        keycaps,
                        false,
                    );
                }
            }
            push(
                SpacesAction::CloseWindow,
                3,
                "Close Window".to_owned(),
                &[],
                true,
            );
            format!("{} — {}", w.app, w.label())
        }
        (None, Some(space), Some(_)) => {
            push(
                SpacesAction::Go,
                0,
                "Go to Desktop".to_owned(),
                &["↵"],
                false,
            );
            if !space.native_fullscreen && ui.view == View::Overview {
                push(
                    SpacesAction::Arrange,
                    0,
                    "Arrange Desktop".to_owned(),
                    &["⌘", "E"],
                    false,
                );
            }
            if !space.native_fullscreen {
                if space.layout == Layout::Bsp {
                    push(SpacesAction::Rotate, 1, "Rotate".to_owned(), &[], false);
                    push(
                        SpacesAction::Mirror(Axis::Y),
                        1,
                        "Flip Left and Right".to_owned(),
                        &[],
                        false,
                    );
                    push(
                        SpacesAction::Mirror(Axis::X),
                        1,
                        "Flip Top and Bottom".to_owned(),
                        &[],
                        false,
                    );
                    push(
                        SpacesAction::Balance,
                        1,
                        "Balance Sizes".to_owned(),
                        &[],
                        false,
                    );
                }
                for layout in LAYOUTS {
                    if layout != space.layout {
                        push(
                            SpacesAction::Layout(layout),
                            1,
                            format!("Use {} Layout", layout.label()),
                            &[],
                            false,
                        );
                    }
                }
            }
            push(
                SpacesAction::NewDesktop,
                2,
                "New Desktop".to_owned(),
                &[],
                false,
            );
            if !space.native_fullscreen {
                push(
                    SpacesAction::RemoveDesktop,
                    2,
                    "Remove Desktop".to_owned(),
                    &[],
                    true,
                );
            }
            space_name(space)
        }
        _ => "Spaces".to_owned(),
    };
    push(
        SpacesAction::Reload,
        4,
        "Reload".to_owned(),
        &["⌘", "R"],
        false,
    );
    (title, actions)
}

pub(crate) fn execute_spaces_action(s: &mut Launcher, action: SpacesAction, tx: &mut Tx) {
    s.close_action_panel(Some(tx));
    s.spaces.confirm = None;
    let window = s.spaces.sel.window;
    match action {
        SpacesAction::Go => s.spaces_go(tx),
        SpacesAction::Arrange => s.spaces_arrange(s.spaces.sel.space, tx),
        SpacesAction::MoveTo(to) => {
            if let Some(id) = window {
                s.spaces_send_window(id, to);
            }
        }
        SpacesAction::ToggleSplit => {
            if let Some(id) = window {
                s.send_spaces_then(Cmd::ToggleSplit(id).into(), None);
            }
        }
        SpacesAction::ToggleFloat => {
            if let Some(id) = window {
                s.send_spaces_then(Cmd::ToggleFloat(id).into(), None);
            }
        }
        SpacesAction::CloseWindow => {
            if let Some(id) = window {
                s.send_spaces_then(Cmd::Close(id).into(), None);
            }
        }
        SpacesAction::Rotate => s.spaces_desktop_cmd(Cmd::Rotate),
        SpacesAction::Mirror(axis) => s.spaces_desktop_cmd(|n| Cmd::Mirror(n, axis)),
        SpacesAction::Balance => s.spaces_desktop_cmd(Cmd::Balance),
        SpacesAction::Layout(layout) => s.spaces_desktop_cmd(|n| Cmd::SetLayout(n, layout)),
        SpacesAction::NewDesktop => s.send_spaces_then(Cmd::CreateSpace.into(), None),
        SpacesAction::RemoveDesktop => s.spaces_ask_remove(),
        SpacesAction::Reload => {
            s.spaces.toast = None;
            s.refresh_spaces();
        }
    }
    if s.mode == LauncherMode::Spaces {
        s.refocus_active_input(Some(tx));
    }
}

// ----- rendering -----------------------------------------------------------------------------

/// The colour behind a desktop's map (darker than the panel, like a desktop picture).
fn desk_color(p: &Palette) -> Color {
    if p.dark {
        p.bg.mix(Color::BLACK, 0.4)
    } else {
        p.border.mix(p.text_muted, 0.12)
    }
}

/// An app's icon, or a coloured tile with its initial when it has none.
fn app_icon(s: &Launcher, w: &Window, size: f32, p: &Palette) -> El {
    let radius = (size * 0.25).round();
    let path = s.spaces.icons.get(&w.pid).cloned().or_else(|| {
        s.root_apps.iter().find_map(|item| match &item.icon {
            launch_core::IconRef::AppBundle(path) if item.title == w.app => Some(path.clone()),
            _ => None,
        })
    });
    if let Some(img) = path
        .and_then(|p| s.app_icon_at(&p))
        .filter(|img| img.size().is_some())
    {
        return el()
            .size(size, size)
            .shrink()
            .pixels_fit(img.pixels(), rune::SurfaceFit::Fit);
    }
    let slot = w
        .app
        .bytes()
        .fold(0usize, |h, b| h.wrapping_mul(31) + b as usize);
    let (bg, fg) = p.tile_pair(slot);
    let initial = w
        .app
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default();
    el().size(size, size)
        .shrink()
        .radius(radius)
        .fill(bg)
        .center()
        .child(
            text(initial)
                .font(TextStyle::new((size * 0.55).round(), 700.0))
                .color(fg),
        )
}

impl SpacesUi {
    /// Where a window is shown: moved by the gesture under way, or where it was just put,
    /// else where yabai says it is (global points).
    fn shown_frame(&self, w: &Window) -> Frame {
        if let Some(f) = self.gesture.as_ref().and_then(|g| g.frame_of(w)) {
            return f;
        }
        self.preview.get(&w.id).copied().unwrap_or(w.frame)
    }
}

/// Where each window sits on a map `w` × `h` points, as `(window, frame on the map)`, back to
/// front. Stacked desktops fan their windows out so each shows.
fn map_frames<'a>(
    ui: &SpacesUi,
    snap: &'a Snapshot,
    space: &Space,
    w: f32,
    h: f32,
) -> Vec<(&'a Window, model::Frame)> {
    let Some(display) = snap.display_of(space) else {
        return Vec::new();
    };
    let geom = crate::yabai::layout::MapGeom::new(display.frame, w, h);
    let windows = snap.windows_on(space.index);
    let n = windows.len().saturating_sub(1).min(4) as f32;
    windows
        .into_iter()
        .enumerate()
        .map(|(k, win)| {
            let mut f = geom.map_frame(ui.shown_frame(win));
            if space.native_fullscreen {
                f = model::Frame::new(0.0, 0.0, w, h);
            } else if space.layout == model::Layout::Stack {
                let k = (k as f32).min(4.0);
                f = model::Frame::new(
                    w * (0.02 + k * 0.06),
                    h * (0.03 + k * 0.09),
                    w * (0.96 - n * 0.06),
                    h * (0.94 - n * 0.09),
                );
            }
            (win, f)
        })
        .collect()
}

/// A desktop's map for the overview: its windows as tiles with their app icons.
fn render_small_map(
    s: &Launcher,
    space: &Space,
    (mw, mh): (f32, f32),
    icon_max: f32,
    p: &Palette,
) -> El {
    let snap = s.spaces.snap.as_ref().expect("a map needs a snapshot");
    let words = s.spaces.words();
    let filtering = !words.is_empty();
    let whole_desk = filtering && space_hit(space, &words);
    let live = s.spaces.focused_index() == Some(space.index);
    let index = space.index;
    let mut map = el()
        .key(format!("space-map-{index}"))
        .size(mw, mh)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(desk_color(p))
        .border(1.0, if live { p.accent } else { p.border })
        .on_layout_tx(move |s: &mut Launcher, rect, tx| {
            s.spaces.maps.insert(index, rect);
            tx.live_only();
        });
    let frames = map_frames(&s.spaces, snap, space, mw, mh);
    if frames.is_empty() {
        return map.center().child(
            text("Empty")
                .font(TextStyle::new(11.0, 400.0))
                .color(p.text_faint),
        );
    }
    let inset = if space.native_fullscreen { 0.0 } else { 1.0 };
    for (win, f) in frames {
        let selected = s.spaces.sel.window == Some(win.id);
        let hit = filtering && !whole_desk && window_hit(win, &words);
        let dim = filtering && !whole_desk && !hit;
        let loose = !model::is_tiled(win, space) && !space.native_fullscreen;
        let (x, y) = (f.x + inset, f.y + inset);
        let (w, h) = ((f.w - 2.0 * inset).max(2.0), (f.h - 2.0 * inset).max(2.0));
        let icon = icon_max.min(w - 4.0).min(h - 4.0).max(0.0).floor();
        let border = if selected || hit {
            p.accent
        } else if loose {
            p.text_faint
        } else {
            p.border
        };
        let id = win.id;
        let mut tile = el()
            .key(format!("space-win-{id}"))
            .role("button")
            .label(format!("{} — {}", win.app, win.label()))
            .absolute(x, y)
            .size(w, h)
            .radius(4.0)
            .clip_rounded(4.0)
            .fill(if selected { p.hover } else { p.surface })
            .border(if selected { 2.0 } else { 1.0 }, border)
            .center()
            .cursor(Cursor::Pointer)
            .preserve_focus_on_press(true)
            .on_press_tx(move |s: &mut Launcher, tx| s.spaces_go_to_window(id, tx))
            .on_drag(move |s: &mut Launcher, d, tx| s.spaces_drag(id, d, tx))
            .on_secondary_press(move |s: &mut Launcher, press, tx| {
                if let Some(space) = s
                    .spaces
                    .snap
                    .as_ref()
                    .and_then(|n| n.window(id))
                    .map(|w| w.space)
                {
                    s.spaces.sel = Sel {
                        space,
                        window: Some(id),
                    };
                }
                s.open_action_panel_at(Some([press.x, press.y]), tx);
            });
        if loose {
            tile = tile.shadow(2.0, 6.0, Color::BLACK.alpha(0.35));
        }
        let lifted = s.spaces.drag.is_some_and(|g| g.moved && g.window == id);
        if dim {
            tile = tile.opacity(0.22);
        } else if lifted {
            tile = tile.opacity(0.35);
        }
        if icon >= 7.0 {
            tile = tile.child(app_icon(s, win, icon, p));
        }
        map = map.child(tile);
    }
    // Where a dragged window would land on this desktop.
    if let Some((target, dir)) = s.spaces.drag.filter(|g| g.moved).and_then(|g| g.zone)
        && let Some(t) = snap.window(target).filter(|t| t.space == space.index)
        && let Some(display) = snap.display_of(space)
    {
        let geom = crate::yabai::layout::MapGeom::new(display.frame, mw, mh);
        let zf = geom.map_frame(crate::yabai::layout::zone_frame(
            s.spaces.shown_frame(t),
            dir,
        ));
        map = map.child(
            el().key(format!("space-zone-{}", space.index))
                .absolute(zf.x + 1.0, zf.y + 1.0)
                .size((zf.w - 2.0).max(2.0), (zf.h - 2.0).max(2.0))
                .radius(3.0)
                .border(1.5, p.accent)
                .fill(p.accent.alpha(0.35)),
        );
    }
    map
}

/// The size of a map for a desktop on `display` drawn `width` points wide.
fn map_size(snap: &Snapshot, space: &Space, width: f32) -> (f32, f32) {
    let aspect = snap
        .display_of(space)
        .map_or(0.625, |d| d.frame.h / d.frame.w.max(1.0))
        .clamp(0.3, 1.2);
    (width.floor(), (width * aspect).round())
}

/// A desktop caption's height.
fn caption_h(scale: f32) -> f32 {
    5.0 + (16.0 * scale).round()
}

/// A desktop's number, name and "Here" badge; in the overview, an Arrange button on the
/// hovered or selected desktop.
fn caption(s: &Launcher, space: &Space, strip: bool, scale: f32, p: &Palette) -> El {
    let live = s.spaces.focused_index() == Some(space.index);
    let index = space.index;
    let lh = (16.0 * scale).round();
    let mut line = row()
        .w_full()
        .h(caption_h(scale))
        .gap(5.0)
        .pt(5.0)
        .px(2.0)
        .center_y()
        .child(
            text(space.index.to_string())
                .font(TextStyle::new(12.0 * scale, 400.0).lh(lh))
                .color(p.text_muted),
        )
        .child(
            text(space_name(space))
                .font(TextStyle::new(12.0 * scale, 500.0).lh(lh))
                .color(p.text)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(spacer());
    let hovered = s.spaces.hovered == Some(index);
    let selected = s.spaces.sel.space == index;
    let arrange = !strip
        && !space.native_fullscreen
        && s.spaces.words().is_empty()
        && (hovered || (selected && !live));
    let badge = |label: &str, bg: Color, fg: Color| {
        el().px(5.0).radius(4.0).fill(bg).child(
            text(label.to_owned())
                .font(TextStyle::new(10.5 * scale, 500.0).lh(lh))
                .color(fg),
        )
    };
    if arrange {
        line = line.child(
            badge("Arrange", p.badge_bg, p.text)
                .key(format!("space-arrange-{index}"))
                .role("button")
                .label(format!("Arrange {}", space_name(space)))
                .px(6.0)
                .cursor(Cursor::Pointer)
                .hover(p.hover)
                .preserve_focus_on_press(true)
                .on_press_tx(move |s: &mut Launcher, tx| s.spaces_arrange(index, tx)),
        );
    } else if live {
        line = line.child(badge("Here", p.accent, p.accent_text));
    }
    line
}

/// One desktop card: its map and caption. In the overview a click goes there; in Arrange's
/// strip it picks the desktop to arrange.
fn render_card(
    s: &Launcher,
    space: &Space,
    width: f32,
    strip: bool,
    scale: f32,
    p: &Palette,
) -> El {
    let snap = s.spaces.snap.as_ref().expect("a card needs a snapshot");
    let words = s.spaces.words();
    let dim = !words.is_empty()
        && !space_hit(space, &words)
        && !snap
            .windows_on(space.index)
            .iter()
            .any(|w| window_hit(w, &words));
    let selected = if strip {
        s.spaces.sel.space == space.index
    } else {
        s.spaces.sel.space == space.index && s.spaces.sel.window.is_none()
    };
    let pad = if strip { 4.0 } else { 5.0 };
    let size = map_size(snap, space, width - 2.0 * pad);
    let index = space.index;
    // A window dragged over another desktop it can go to.
    let drop = !space.native_fullscreen
        && s.spaces.drag.is_some_and(|g| {
            g.moved
                && g.over == Some(index)
                && snap.window(g.window).is_some_and(|w| w.space != index)
        });
    let mut card = col()
        .key(format!("space-card-{index}"))
        .role("button")
        .label(format!("Desktop {index}, {}", space_name(space)))
        .w(width)
        .padding(pad)
        .radius(if strip { 8.0 } else { 10.0 })
        .fill(if selected || drop {
            p.hover
        } else {
            Color::TRANSPARENT
        })
        .border(2.0, if drop { p.accent } else { Color::TRANSPARENT })
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_layout_tx(move |s: &mut Launcher, rect, tx| {
            s.spaces.cards.insert(index, rect);
            tx.live_only();
        })
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            s.spaces.sel = Sel {
                space: index,
                window: None,
            };
            s.open_action_panel_at(Some([press.x, press.y]), tx);
        })
        .on_hover_change(move |s: &mut Launcher, on, _| {
            if on {
                s.spaces.hovered = Some(index);
            } else if s.spaces.hovered == Some(index) {
                s.spaces.hovered = None;
            }
        })
        .child(render_small_map(
            s,
            space,
            size,
            if strip { 14.0 } else { 20.0 },
            p,
        ))
        .child(caption(s, space, strip, scale, p));
    card = if strip {
        card.on_press_tx(move |s: &mut Launcher, tx| s.spaces_pick_for_arrange(index, tx))
    } else {
        card.on_press_tx(move |s: &mut Launcher, tx| s.spaces_go_to_space(index, tx))
    };
    if dim {
        card = card.opacity(0.3);
    }
    card
}

fn display_header(s: &Launcher, d: &model::Display, scale: f32, p: &Palette) -> El {
    let name = s
        .spaces
        .display_names
        .get(&d.index)
        .cloned()
        .unwrap_or_else(|| format!("Display {}", d.index));
    row()
        .gap(8.0)
        .px(4.0)
        .pt(2.0)
        .pb(7.0)
        .center_y()
        .child(
            text(name)
                .font(TextStyle::new(12.0 * scale, 600.0))
                .color(p.text_muted),
        )
        .child(
            text(format!("{} × {}", d.frame.w.round(), d.frame.h.round()))
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        )
}

/// Width available for the overview's grid.
fn body_width(s: &Launcher) -> f32 {
    s.launcher_width() - 28.0
}

fn render_overview(s: &Launcher, scale: f32, p: &Palette) -> El {
    let snap = s
        .spaces
        .snap
        .as_ref()
        .expect("the overview needs a snapshot");
    let gap = 8.0;
    let width = ((body_width(s) - gap * (COLUMNS as f32 - 1.0)) / COLUMNS as f32).floor();
    let mut body = col().key("spaces-overview").w_full();
    let mut shown: Vec<u32> = Vec::new();
    let section = |body: El, header: Option<El>, spaces: Vec<&Space>| -> El {
        let mut body = body;
        if let Some(h) = header {
            body = body.child(h);
        }
        let mut grid = col().w_full().gap(gap).mb(10.0);
        for chunk in spaces.chunks(COLUMNS) {
            let mut line = row().gap(gap);
            for space in chunk {
                line = line.child(render_card(s, space, width, false, scale, p));
            }
            grid = grid.child(line);
        }
        body.child(grid)
    };
    for d in &snap.displays {
        let spaces: Vec<&Space> = snap
            .spaces
            .iter()
            .filter(|x| x.display == d.index)
            .collect();
        shown.extend(spaces.iter().map(|x| x.index));
        body = section(body, Some(display_header(s, d, scale, p)), spaces);
    }
    let rest: Vec<&Space> = snap
        .spaces
        .iter()
        .filter(|x| !shown.contains(&x.index))
        .collect();
    if !rest.is_empty() {
        body = section(body, None, rest);
    }
    body
}

/// A centred title and a line under it (not running, nothing matches, loading).
fn render_message(title: &str, detail: &str, scale: f32, p: &Palette) -> El {
    col()
        .key("spaces-message")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .gap(7.0)
        .px(32.0)
        .child(
            text(title.to_owned())
                .font(TextStyle::new(15.0 * scale, 600.0))
                .color(p.text),
        )
        .child(
            text(detail.to_owned())
                .font(TextStyle::new(13.0 * scale, 400.0))
                .color(p.text_muted)
                .wrap()
                .align(rune::Align::Center),
        )
}

/// What the footer says.
fn context_line(s: &Launcher) -> String {
    let ui = &s.spaces;
    match &ui.status {
        Status::Loading => return "Asking yabai…".to_owned(),
        Status::Unavailable(Unavailable::Failed(_)) => {
            return crate::yabai::socket_path().display().to_string();
        }
        Status::Unavailable(_) => {
            return format!("Nothing on {}", crate::yabai::socket_path().display());
        }
        Status::Ready => {}
    }
    let Some(snap) = ui.snap.as_ref() else {
        return String::new();
    };
    if let Some(line) = arrange::gesture_context(ui) {
        return line;
    }
    if let Some(line) = drag_context(ui) {
        return line;
    }
    if let Some(space) = ui.confirm.and_then(|i| snap.space(i)) {
        return format!(
            "Remove {}? Its windows move to another desktop. Esc to keep it",
            space_name(space)
        );
    }
    let window = ui.selected_window();
    if !ui.words().is_empty() {
        let n = ui.hits().len();
        let mut line = format!("{n} match{}", if n == 1 { "" } else { "es" });
        if let (Some(w), Some(space)) = (window, ui.selected_space()) {
            line.push_str(&format!(" · {} on {}", w.app, space_name(space)));
        }
        return line;
    }
    if let Some(w) = window {
        return format!("{} — {}", w.app, w.label());
    }
    let Some(space) = ui.selected_space() else {
        return String::new();
    };
    let mut apps: Vec<&str> = Vec::new();
    for w in snap.windows_in_order(space.index) {
        if !apps.contains(&w.app.as_str()) {
            apps.push(&w.app);
        }
    }
    if apps.is_empty() {
        format!("{} · no windows", space_name(space))
    } else {
        format!("{} · {}", space_name(space), apps.join(", "))
    }
}

/// The footer while a window is dragged: what letting go would do.
fn drag_context(ui: &SpacesUi) -> Option<String> {
    let g = ui.drag.filter(|g| g.moved)?;
    let snap = ui.snap.as_ref()?;
    let w = snap.window(g.window)?;
    if let Some((target, dir)) = g.zone {
        let t = snap.window(target)?;
        let side = match dir {
            Some(Dir::West) => "left of",
            Some(Dir::East) => "right of",
            Some(Dir::North) => "above",
            Some(Dir::South) => "below",
            None => "",
        };
        let line = if dir.is_some() {
            format!("Put {} {side} {}", w.app, t.app)
        } else {
            format!("Swap {} with {}", w.app, t.app)
        };
        return Some(match snap.space(t.space).filter(|s| s.index != w.space) {
            Some(to) => format!("{line} on {}", space_name(to)),
            None => line,
        });
    }
    let to = snap.space(g.over?)?;
    if to.index == w.space {
        return None;
    }
    if to.native_fullscreen {
        return Some("yabai can’t move windows into a full-screen space".to_owned());
    }
    Some(format!("Move {} to {}", w.app, space_name(to)))
}

fn primary_label(s: &Launcher) -> &'static str {
    if s.spaces.confirm.is_some() {
        return "Remove Desktop";
    }
    match s.spaces.status {
        Status::Unavailable(_) => "Try Again",
        Status::Loading => "Go to Desktop",
        Status::Ready if s.spaces.sel.window.is_some() => "Go to Window",
        Status::Ready => "Go to Desktop",
    }
}

/// What follows the pointer while a window is dragged: its icon and app name.
fn render_ghost(s: &Launcher, w: &Window, at: [f32; 2], scale: f32, p: &Palette) -> El {
    let [ox, oy] = s.spaces.origin;
    row()
        .key("spaces-ghost")
        .pin(Some(at[0] - ox + 12.0), Some(at[1] - oy + 10.0), None, None)
        .gap(6.0)
        .px(8.0)
        .py(5.0)
        .radius(8.0)
        .center_y()
        .fill(p.badge_bg)
        .border(1.0, p.accent)
        .shadow(6.0, 16.0, Color::BLACK.alpha(0.35))
        .child(app_icon(s, w, (18.0 * scale).round(), p))
        .child(
            text(w.app.clone())
                .font(TextStyle::new(12.0 * scale, 500.0))
                .color(p.text),
        )
}

fn render_toast(message: &str, scale: f32, p: &Palette) -> El {
    row()
        .key("spaces-toast")
        .pin(Some(0.0), Some(66.0), Some(0.0), None)
        .justify_center()
        .child(
            el().px(13.0)
                .py(7.0)
                .radius(9.0)
                .fill(p.badge_bg)
                .border(1.0, p.border)
                .shadow(6.0, 18.0, Color::BLACK.alpha(0.3))
                .child(
                    text(message.to_owned())
                        .font(TextStyle::new(13.0 * scale, 500.0))
                        .color(p.text),
                ),
        )
}

/// Renders the `LauncherMode::Spaces` screen.
pub(crate) fn render_spaces_view(s: &Launcher, p: &Palette) -> El {
    let scale = s.prefs.text_scale.factor();
    let header_h = (56.0 * scale).round();

    let query = text_input(
        &s.spaces.query,
        TextStyle::new(17.0 * scale, 400.0).lh(24.0 * scale),
    )
    .key("spaces-query")
    .label("Search windows and desktops")
    .single_line()
    .grow(1.0)
    .color(p.text)
    .placeholder("Search windows and desktops…", p.text_faint)
    .on_edit(|s: &mut Launcher| &mut s.spaces.query)
    .on_input_change(|s: &mut Launcher, tx| {
        s.spaces_query_changed();
        s.spaces_select(s.spaces.sel, tx);
    })
    .on_input_key(handle_spaces_key)
    .on_submit(|s: &mut Launcher, tx| s.spaces_go(tx));

    let header = row()
        .key("spaces-header")
        .h(header_h)
        .px(18.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(crate::render_back_button(
            "spaces-back",
            "Back",
            scale,
            p,
            |s: &mut Launcher, tx| {
                if s.spaces.query.text.is_empty() && s.spaces.view == View::Arrange {
                    s.spaces_leave_arrange(tx);
                } else if s.spaces.query.text.is_empty() {
                    s.exit_spaces_mode(Some(tx));
                } else {
                    s.spaces.query.clear();
                    s.spaces_query_changed();
                    s.refocus_active_input(Some(tx));
                }
            },
        ))
        .child(query);

    let body = match &s.spaces.status {
        Status::Loading => render_message("Asking yabai…", "", scale, p),
        Status::Unavailable(why) => render_message(why.title(), &why.detail(), scale, p),
        Status::Ready if s.spaces.view == View::Arrange => col()
            .key("spaces-arrange")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(14.0)
            .py(10.0)
            .child(arrange::render_arrange(s, scale, p)),
        Status::Ready if !s.spaces.words().is_empty() && s.spaces.hits().is_empty() => {
            render_message(
                "No matching windows",
                "Try an app name, a window title or a desktop number.",
                scale,
                p,
            )
        }
        Status::Ready => col()
            .key("spaces-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(14.0)
            .py(10.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(render_overview(s, scale, p)),
    };

    let footer = crate::render_action_bar(
        context_line(s),
        primary_label(s),
        |s, tx| s.spaces_go(tx),
        scale,
        p,
    );

    let mut panel = col()
        .key("panel")
        .w_full()
        .h_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(p.panel)
        .border(1.0, p.border)
        .on_layout_tx(|s: &mut Launcher, [x, y, _, _], tx| {
            s.spaces.origin = [x, y];
            tx.live_only();
        })
        .child(header)
        .child(el().h(1.0).w_full().fill(p.separator))
        .child(body)
        .child(footer);
    let ghost = s.spaces.drag.filter(|g| g.moved).and_then(|g| {
        let w = s.spaces.snap.as_ref()?.window(g.window)?;
        Some(render_ghost(s, w, g.at, scale, p))
    });
    if let Some(ghost) = ghost {
        panel = panel.child(ghost);
    }
    if let Some((message, _)) = &s.spaces.toast {
        panel = panel.child(render_toast(message, scale, p));
    }
    panel
}

// ----- the launcher command ------------------------------------------------------------------

pub(crate) const COMMAND_ID: &str = "builtin:spaces";

// ----- headless scenes -----------------------------------------------------------------------

pub(crate) fn load_spaces_scene(s: &mut Launcher) {
    s.prefs.theme = launch_core::ThemeRef::tokyo_night();
    s.enter_spaces_mode(None);
}

pub(crate) fn load_spaces_filtered_scene(s: &mut Launcher) {
    load_spaces_scene(s);
    s.spaces.query = TextEdit::new("safari");
    s.spaces.query.focused = true;
    s.spaces_query_changed();
}

/// Arrange on the current desktop, a Terminal window selected.
pub(crate) fn load_spaces_arrange_scene(s: &mut Launcher) {
    load_spaces_scene(s);
    s.spaces.view = View::Arrange;
    s.spaces.sel = Sel {
        space: 1,
        window: Some(808),
    };
}

pub(crate) fn load_spaces_off_scene(s: &mut Launcher) {
    load_spaces_scene(s);
    s.spaces.snap = None;
    s.spaces.status = Status::Unavailable(Unavailable::NotRunning);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_windows_by_app_or_title_and_desktops_by_number_or_label() {
        let mut ui = SpacesUi {
            snap: Some(model::sample()),
            ..SpacesUi::default()
        };
        ui.query = TextEdit::new("safari");
        let hits = ui.hits();
        assert_eq!(hits.len(), 3, "two on web, one on design");
        assert!(hits.iter().all(|h| h.window.is_some()));

        ui.query = TextEdit::new("3");
        assert_eq!(
            ui.hits()[0],
            Sel {
                space: 3,
                window: None
            }
        );
        ui.query = TextEdit::new("des");
        assert_eq!(ui.hits()[0].space, 6, "label prefix");
        ui.query = TextEdit::new("cargo test");
        assert_eq!(ui.hits().len(), 1, "every word");
        ui.query = TextEdit::new("nothing here");
        assert!(ui.hits().is_empty());
    }

    #[test]
    fn grid_rows_continue_across_displays() {
        let cells = grid_cells(&model::sample());
        assert_eq!(cells[0], (1, 0, 0));
        assert_eq!(cells[4], (5, 0, 4));
        assert_eq!(cells[5], (6, 1, 0), "the external display starts a new row");
    }

    #[test]
    fn names() {
        let snap = model::sample();
        assert_eq!(space_name(snap.space(1).unwrap()), "code");
        assert_eq!(space_name(snap.space(4).unwrap()), "Desktop 4");
        assert_eq!(space_name(snap.space(5).unwrap()), "Full screen");
    }
}
