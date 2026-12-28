//! Arrange: one desktop large, to rearrange its windows. A strip of desktops runs along the
//! top, the selected desktop's map fills the middle and its window list and layout controls
//! sit at the side.
//!
//! On the map, dragging a tiled window onto another places it beside that one (near an edge)
//! or swaps the two (the middle); split lines drag to resize; floating windows drag to move
//! and by their corner to resize. Dropping any window on a desktop in the strip sends it
//! there. Frames are yabai's global points; the map converts with [`MapGeom`].

use rune::{Color, Cursor, Drag, El, Phase, ScrollSpec, TextStyle, Tx, col, el, row, text};

use super::{
    LAYOUTS, Sel, SpacesAction, SpacesUi, app_icon, body_width, caption_h, desk_color,
    execute_spaces_action, map_frames, map_size, render_card, space_hit, space_name, window_hit,
};
use crate::Launcher;
use crate::icons::{Glyph, render_glyph};
use crate::theme::Palette;
use crate::yabai::layout::{self, Divider, MapGeom};
use crate::yabai::model::{self, Frame, Layout, Space, Split, Window};
use crate::yabai::{Axis, Cmd, Dir, Plan};

/// The side panel's width.
const SIDE_W: f32 = 262.0;
/// A desktop in the strip.
const STRIP_CARD: f32 = 98.0;
/// Between the map and the side panel.
const GAP: f32 = 12.0;
/// A split line's handle, across.
const HANDLE: f32 = 12.0;
/// A floating window's resize corner.
const CORNER: f32 = 16.0;
/// Option+arrow moves a split line by this share of the display.
const NUDGE: f32 = 0.04;
/// The smallest a floating window is made, as a share of the display.
const MIN_FREE: f32 = 0.12;

/// Which of the screen's two views shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Overview,
    Arrange,
}

/// A split line or floating window being moved on the large map.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Gesture {
    /// A split line, now at `pos` (global points).
    Divider { line: Divider, pos: f32 },
    /// A floating window moved, or resized by its corner, to `frame`.
    Free {
        window: u32,
        resize: bool,
        from: Frame,
        frame: Frame,
    },
}

impl Gesture {
    /// Where `w` is while this gesture is under way, if it moves it.
    pub(super) fn frame_of(&self, w: &Window) -> Option<Frame> {
        match self {
            Gesture::Divider { line, pos } => (line.before.contains(&w.id)
                || line.after.contains(&w.id))
            .then(|| line.moved(w.id, w.frame, *pos)),
            Gesture::Free { window, frame, .. } => (*window == w.id).then_some(*frame),
        }
    }
}

/// `v` kept within `lo`..`hi` (`lo` when the range is empty).
fn within(v: f32, lo: f32, hi: f32) -> f32 {
    v.min(hi).max(lo)
}

/// Whether `w` moves freely on `space`: floating, or any window on a floating desktop.
fn is_free(w: &Window, space: &Space) -> bool {
    !space.native_fullscreen && space.layout != Layout::Stack && !model::is_tiled(w, space)
}

/// The footer while a split line is dragged: how it shares the space either side.
pub(super) fn gesture_context(ui: &SpacesUi) -> Option<String> {
    let Some(Gesture::Divider { line, pos }) = &ui.gesture else {
        return None;
    };
    let snap = ui.snap.as_ref()?;
    let frames = |ids: &[u32]| -> Vec<Frame> {
        ids.iter()
            .filter_map(|id| snap.window(*id))
            .map(|w| w.frame)
            .collect()
    };
    let (before, after) = (frames(&line.before), frames(&line.after));
    let (lo, hi) = if line.vertical {
        (
            before.iter().map(|f| f.x).fold(f32::INFINITY, f32::min),
            after
                .iter()
                .map(|f| f.right())
                .fold(f32::NEG_INFINITY, f32::max),
        )
    } else {
        (
            before.iter().map(|f| f.y).fold(f32::INFINITY, f32::min),
            after
                .iter()
                .map(|f| f.bottom())
                .fold(f32::NEG_INFINITY, f32::max),
        )
    };
    if hi <= lo || !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    let share = (((pos - lo) / (hi - lo)) * 100.0).round().clamp(0.0, 100.0) as i32;
    let (a, b) = if line.vertical {
        ("Left", "Right")
    } else {
        ("Top", "Bottom")
    };
    Some(format!("{a} {share}% · {b} {}%", 100 - share))
}

// ----- entering, picking, keys ---------------------------------------------------------------

impl Launcher {
    /// Arrange desktop `index` (⌘E, or its Arrange button in the overview).
    pub(crate) fn spaces_arrange(&mut self, index: u32, tx: &mut Tx) {
        let Some(space) = self.spaces.space(index) else {
            return;
        };
        if space.native_fullscreen {
            self.spaces
                .show_toast("yabai can’t rearrange a full-screen desktop");
            return;
        }
        self.spaces.view = View::Arrange;
        if self.spaces.sel.space != index {
            self.spaces.sel = Sel {
                space: index,
                window: None,
            };
        }
        self.spaces.confirm = None;
        self.spaces.hovered = None;
        self.refocus_active_input(Some(tx));
    }

    /// Back to the overview (Esc or ⌘E).
    pub(crate) fn spaces_leave_arrange(&mut self, tx: &mut Tx) {
        self.spaces.view = View::Overview;
        self.spaces.gesture = None;
        self.spaces.drag = None;
        self.spaces.hover_win = None;
        tx.scroll_into_view(format!("space-card-{}", self.spaces.sel.space));
        self.refocus_active_input(Some(tx));
    }

    /// A click on a desktop in the strip picks it to arrange.
    pub(super) fn spaces_pick_for_arrange(&mut self, index: u32, tx: &mut Tx) {
        self.spaces_select(
            Sel {
                space: index,
                window: None,
            },
            tx,
        );
    }

    /// The selected window and its desktop, when it is tiled on a tiling desktop.
    fn tiled_selection(&mut self) -> Option<(u32, u32)> {
        let Some(id) = self.spaces.sel.window else {
            self.spaces.show_toast("Select a window first with Tab");
            return None;
        };
        let snap = self.spaces.snap.as_ref()?;
        let w = snap.window(id)?;
        let space = snap.space(w.space)?;
        model::is_tiled(w, space).then_some((id, space.index))
    }

    /// Shift+arrow: swap the selected window with its neighbour that way.
    pub(super) fn spaces_swap_toward(&mut self, dir: Dir) {
        let Some((id, _)) = self.tiled_selection() else {
            return;
        };
        let Some(other) = self
            .spaces
            .snap
            .as_ref()
            .and_then(|snap| layout::neighbour(snap, id, dir))
        else {
            return;
        };
        self.send_spaces_then(Cmd::Swap(id, other).into(), None);
    }

    /// Option+arrow: move the split line beside the selected window that way.
    pub(super) fn spaces_nudge(&mut self, dir: Dir) {
        if self.spaces.sel.window.is_none() {
            self.spaces.show_toast("Select a window first with Tab");
            return;
        }
        let nothing = "Nothing to resize in that direction";
        let Some((id, index)) = self.tiled_selection() else {
            self.spaces.show_toast(nothing);
            return;
        };
        let Some(snap) = self.spaces.snap.as_ref() else {
            return;
        };
        let horizontal = matches!(dir, Dir::East | Dir::West);
        // When the lines are known, there must be one beside the window along that axis.
        if let Some(lines) = layout::dividers(snap, index)
            && !lines.iter().any(|l| {
                l.vertical == horizontal && (l.before.contains(&id) || l.after.contains(&id))
            })
        {
            self.spaces.show_toast(nothing);
            return;
        }
        let Some(display) = snap.space(index).and_then(|s| snap.display_of(s)) else {
            return;
        };
        let span = if horizontal {
            display.frame.w
        } else {
            display.frame.h
        };
        let step = (span * NUDGE).round().max(1.0) as i32;
        let delta = if matches!(dir, Dir::East | Dir::South) {
            step
        } else {
            -step
        };
        let edge = layout::nudge_edge(snap, id, horizontal);
        self.send_spaces_then(
            Cmd::Resize {
                window: id,
                edge,
                delta,
            }
            .into(),
            None,
        );
    }
}

// ----- dragging on the large map -------------------------------------------------------------

impl Launcher {
    /// The large map's geometry for the arranged desktop.
    fn arrange_geom(&self) -> Option<MapGeom> {
        let snap = self.spaces.snap.as_ref()?;
        let space = snap.space(self.spaces.sel.space)?;
        let display = snap.display_of(space)?;
        let [_, _, w, h] = self.spaces.big;
        (w > 0.0 && h > 0.0).then(|| MapGeom::new(display.frame, w, h))
    }

    /// A window point over the large map, in global points.
    fn arrange_point(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let [bx, by, bw, bh] = self.spaces.big;
        if x < bx || y < by || x >= bx + bw || y >= by + bh {
            return None;
        }
        Some(self.arrange_geom()?.global_point(x - bx, y - by))
    }

    /// Where dragging tiled window `id` to window point (`x`, `y`) would put it: beside the
    /// tiled window under the pointer, or (`None`) swapped with it.
    fn arrange_zone(&self, id: u32, x: f32, y: f32) -> Option<(u32, Option<Dir>)> {
        let snap = self.spaces.snap.as_ref()?;
        let space = snap.space(self.spaces.sel.space)?;
        let w = snap.window(id)?;
        if w.space != space.index || !model::is_tiled(w, space) {
            return None;
        }
        let (gx, gy) = self.arrange_point(x, y)?;
        let target = snap
            .windows_on(space.index)
            .into_iter()
            .rev()
            .filter(|t| t.id != id && model::is_tiled(t, space))
            .find(|t| t.frame.contains(gx, gy))?;
        Some((target.id, layout::drop_zone(target.frame, gx, gy)))
    }

    /// A tiled (or stacked) window dragged on the large map.
    fn arrange_tile_drag(&mut self, id: u32, d: &mut Drag, tx: &mut Tx) {
        let [x, y] = d.window_point();
        match d.phase {
            Phase::Move => {
                let zone = self.arrange_zone(id, x, y);
                self.spaces_drag(id, d, tx);
                // Over the large map its zone wins; elsewhere a desktop card's (if any).
                if let Some(g) = self.spaces.drag.as_mut() {
                    g.zone = if g.moved { zone.or(g.zone) } else { None };
                }
            }
            Phase::Up if !d.cancelled() => {
                let moved = self.spaces.drag.is_some_and(|g| g.moved);
                let zone = self.arrange_zone(id, x, y);
                match zone.filter(|_| moved && self.spaces.card_at(x, y).is_none()) {
                    Some((target, dir)) => {
                        self.spaces.drag = None;
                        let plan = match dir {
                            Some(dir) => Plan::Place {
                                window: id,
                                target,
                                dir,
                            },
                            None => Cmd::Swap(id, target).into(),
                        };
                        self.send_spaces_then(plan, None);
                    }
                    None => self.spaces_drag(id, d, tx),
                }
            }
            _ => self.spaces_drag(id, d, tx),
        }
    }

    /// A floating window dragged to move it, or by its corner (`resize`) to size it.
    fn arrange_free_drag(&mut self, id: u32, resize: bool, d: &mut Drag, tx: &mut Tx) {
        let [x, y] = d.window_point();
        match d.phase {
            Phase::Down => {
                let Some(w) = self.spaces.snap.as_ref().and_then(|n| n.window(id)) else {
                    return;
                };
                let from = self.spaces.shown_frame(w);
                self.spaces.gesture = Some(Gesture::Free {
                    window: id,
                    resize,
                    from,
                    frame: from,
                });
                if !resize {
                    self.spaces_drag(id, d, tx);
                }
            }
            Phase::Move => {
                if let Some(geom) = self.arrange_geom()
                    && let Some(Gesture::Free { from, frame, .. }) = self.spaces.gesture.as_mut()
                {
                    let (dx, dy) = (geom.dx_to_global(d.dx), geom.dy_to_global(d.dy));
                    let screen = geom.display;
                    if resize {
                        frame.w = within(from.w + dx, screen.w * MIN_FREE, screen.right() - from.x);
                        frame.h =
                            within(from.h + dy, screen.h * MIN_FREE, screen.bottom() - from.y);
                    } else {
                        frame.x = within(from.x + dx, screen.x, screen.right() - from.w);
                        frame.y = within(from.y + dy, screen.y, screen.bottom() - from.h);
                    }
                }
                if !resize {
                    self.spaces_drag(id, d, tx);
                }
            }
            Phase::Up => {
                let gesture = self.spaces.gesture.take();
                let over_card = !resize && self.spaces.card_at(x, y).is_some();
                if !resize {
                    // Sends the window if it was let go over another desktop.
                    self.spaces_drag(id, d, tx);
                }
                if d.cancelled() || over_card {
                    return;
                }
                let Some(Gesture::Free { from, frame, .. }) = gesture else {
                    return;
                };
                let cmd = if resize {
                    ((frame.w - from.w).abs() >= 1.0 || (frame.h - from.h).abs() >= 1.0).then(
                        || Cmd::SizeTo {
                            window: id,
                            w: frame.w.round() as i32,
                            h: frame.h.round() as i32,
                        },
                    )
                } else {
                    ((frame.x - from.x).abs() >= 1.0 || (frame.y - from.y).abs() >= 1.0).then(
                        || Cmd::MoveTo {
                            window: id,
                            x: frame.x.round() as i32,
                            y: frame.y.round() as i32,
                        },
                    )
                };
                if let Some(cmd) = cmd {
                    self.spaces.preview.insert(id, frame);
                    self.send_spaces_then(cmd.into(), None);
                }
            }
        }
    }

    /// A split line dragged to resize the windows either side.
    fn arrange_divider_drag(&mut self, line: &Divider, d: &mut Drag) {
        match d.phase {
            Phase::Down => {
                self.spaces.gesture = Some(Gesture::Divider {
                    line: line.clone(),
                    pos: line.pos,
                });
            }
            Phase::Move => {
                let Some(geom) = self.arrange_geom() else {
                    return;
                };
                let moved = if line.vertical {
                    geom.dx_to_global(d.dx)
                } else {
                    geom.dy_to_global(d.dy)
                };
                if let Some(Gesture::Divider { pos, .. }) = self.spaces.gesture.as_mut() {
                    *pos = within(line.pos + moved, line.min, line.max);
                }
            }
            Phase::Up => {
                let gesture = self.spaces.gesture.take();
                if d.cancelled() {
                    return;
                }
                let Some(Gesture::Divider { line, pos }) = gesture else {
                    return;
                };
                let delta = (pos - line.pos).round() as i32;
                if delta == 0 {
                    return;
                }
                // Keep the windows where they were let go until yabai's next answer.
                if let Some(snap) = self.spaces.snap.as_ref() {
                    for id in line.before.iter().chain(&line.after) {
                        if let Some(w) = snap.window(*id) {
                            self.spaces
                                .preview
                                .insert(*id, line.moved(*id, w.frame, pos));
                        }
                    }
                }
                self.send_spaces_then(
                    Cmd::Resize {
                        window: line.handle(),
                        edge: line.edge(),
                        delta,
                    }
                    .into(),
                    None,
                );
            }
        }
    }
}

// ----- rendering -----------------------------------------------------------------------------

/// The strip's height: its tallest card.
fn strip_height(s: &Launcher, scale: f32) -> f32 {
    let Some(snap) = s.spaces.snap.as_ref() else {
        return 0.0;
    };
    let map_h = snap
        .spaces
        .iter()
        .map(|sp| map_size(snap, sp, STRIP_CARD - 8.0).1)
        .fold(0.0, f32::max);
    (map_h + 8.0 + caption_h(scale)).ceil()
}

/// Desktops in a row, displays one after another with a little room between.
fn render_strip(s: &Launcher, height: f32, scale: f32, p: &Palette) -> El {
    let snap = s.spaces.snap.as_ref().expect("the strip needs a snapshot");
    let mut order: Vec<&Space> = Vec::new();
    for d in &snap.displays {
        order.extend(snap.spaces.iter().filter(|sp| sp.display == d.index));
    }
    order.extend(
        snap.spaces
            .iter()
            .filter(|sp| !snap.displays.iter().any(|d| d.index == sp.display)),
    );
    let mut strip = row()
        .key("arr-strip")
        .w_full()
        .h(height)
        .gap(4.0)
        .scroll_x();
    let mut last = None;
    for sp in order {
        if last.is_some_and(|d| d != sp.display) {
            strip = strip.child(el().w(10.0).h(1.0));
        }
        last = Some(sp.display);
        strip = strip.child(render_card(s, sp, STRIP_CARD, true, scale, p));
    }
    strip
}

/// A small button on a window: change split direction, float or tile.
fn tool(
    key: String,
    glyph: Glyph,
    label: &str,
    p: &Palette,
    f: impl Fn(&mut Launcher, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .role("button")
        .label(label.to_owned())
        .size(24.0, 24.0)
        .radius(6.0)
        .fill(p.badge_bg)
        .hover(p.hover)
        .center()
        .cursor(Cursor::Pointer)
        .preserve_focus_on_press(true)
        .on_press_tx(f)
        .child(render_glyph(glyph, 14.0, p.text))
}

/// Selects window `id` and opens the actions for it (right-click).
fn menu_for(s: &mut Launcher, id: u32, at: [f32; 2], tx: &mut Tx) {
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
    s.open_action_panel_at(Some(at), tx);
}

/// One window on the large map.
fn render_big_window(
    s: &Launcher,
    space: &Space,
    win: &Window,
    f: Frame,
    scale: f32,
    p: &Palette,
) -> El {
    let words = s.spaces.words();
    let filtering = !words.is_empty();
    let hit = filtering && !space_hit(space, &words) && window_hit(win, &words);
    let dim = filtering && !space_hit(space, &words) && !hit;
    let full = space.native_fullscreen;
    let free = is_free(win, space);
    let id = win.id;
    let selected = s.spaces.sel.window == Some(id);
    let inset = if full { 0.0 } else { 2.0 };
    let (x, y) = (f.x + inset, f.y + inset);
    let (w, h) = ((f.w - 2.0 * inset).max(4.0), (f.h - 2.0 * inset).max(4.0));
    let border = if selected || hit {
        p.accent
    } else if free {
        p.text_faint
    } else {
        p.border
    };
    let mut tile = el()
        .key(format!("arr-win-{id}"))
        .role("button")
        .label(format!("{} — {}", win.app, win.label()))
        .absolute(x, y)
        .size(w, h)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(if selected { p.hover } else { p.surface })
        .border(if selected { 2.0 } else { 1.0 }, border)
        .center()
        .cursor(Cursor::Grab)
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut Launcher, tx| s.spaces_go_to_window(id, tx))
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            menu_for(s, id, [press.x, press.y], tx)
        })
        .on_hover_change(move |s: &mut Launcher, on, _| {
            if on {
                s.spaces.hover_win = Some(id);
            } else if s.spaces.hover_win == Some(id) {
                s.spaces.hover_win = None;
            }
        })
        .on_drag(move |s: &mut Launcher, d, tx| {
            if free {
                s.arrange_free_drag(id, false, d, tx);
            } else {
                s.arrange_tile_drag(id, d, tx);
            }
        });
    if free {
        tile = tile.shadow(3.0, 10.0, Color::BLACK.alpha(0.4));
    }
    let lifted = !free && s.spaces.drag.is_some_and(|g| g.moved && g.window == id);
    if dim {
        tile = tile.opacity(0.22);
    } else if lifted {
        tile = tile.opacity(0.35);
    }

    // The app's icon, and its name when there is room.
    let icon = (32.0 * scale).round().min(w - 8.0).min(h - 8.0).floor();
    let mut face = col().center().gap(5.0).max_w(w - 8.0);
    if icon >= 10.0 {
        face = face.child(app_icon(s, win, icon, p));
    }
    if w >= 64.0 && h >= 64.0 {
        face = face.child(
            text(win.app.clone())
                .font(TextStyle::new(11.5 * scale, 400.0))
                .color(p.text)
                .truncate()
                .max_w(w - 12.0),
        );
    }
    tile = tile.child(face);

    // Change split direction and float/tile, on the hovered or selected window.
    let shown = selected || s.spaces.hover_win == Some(id);
    if shown && space.layout == Layout::Bsp && !full && w >= 64.0 && h >= 36.0 {
        let mut tools = row().pin(None, Some(4.0), Some(4.0), None).gap(3.0);
        if model::is_tiled(win, space) && win.split != Split::None {
            tools = tools.child(tool(
                format!("arr-split-{id}"),
                Glyph::Split,
                "Change split direction",
                p,
                move |s: &mut Launcher, _| s.send_spaces_then(Cmd::ToggleSplit(id).into(), None),
            ));
        }
        let float_label = if win.floating {
            "Tile this window"
        } else {
            "Float this window"
        };
        tools = tools.child(tool(
            format!("arr-float-{id}"),
            Glyph::Float,
            float_label,
            p,
            move |s: &mut Launcher, _| s.send_spaces_then(Cmd::ToggleFloat(id).into(), None),
        ));
        tile = tile.child(tools);
    }

    // A floating window's resize corner.
    if free && w >= 36.0 && h >= 36.0 {
        let mark = p.text_faint;
        tile = tile.child(
            el().key(format!("arr-corner-{id}"))
                .role("button")
                .label("Resize window")
                .pin(None, None, Some(0.0), Some(0.0))
                .size(CORNER, CORNER)
                .cursor(Cursor::ResizeNwse)
                .on_drag(move |s: &mut Launcher, d, tx| s.arrange_free_drag(id, true, d, tx))
                .child(
                    el().pin(None, None, Some(3.0), Some(3.0))
                        .size(9.0, 2.0)
                        .radius(1.0)
                        .fill(mark),
                )
                .child(
                    el().pin(None, None, Some(3.0), Some(3.0))
                        .size(2.0, 9.0)
                        .radius(1.0)
                        .fill(mark),
                ),
        );
    }
    tile
}

/// The arranged desktop, large: its windows, split lines and the drop zone of a drag.
fn render_big_map(
    s: &Launcher,
    space: &Space,
    (mw, mh): (f32, f32),
    scale: f32,
    p: &Palette,
) -> El {
    let snap = s.spaces.snap.as_ref().expect("the map needs a snapshot");
    let live = s.spaces.focused_index() == Some(space.index);
    let mut map = el()
        .key("arr-map")
        .size(mw, mh)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(desk_color(p))
        .border(1.0, if live { p.accent } else { p.border })
        .on_layout_tx(|s: &mut Launcher, rect, tx| {
            s.spaces.big = rect;
            tx.live_only();
        });
    let frames = map_frames(&s.spaces, snap, space, mw, mh);
    if frames.is_empty() {
        return map.center().child(
            text("No windows on this desktop")
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        );
    }
    // Tiled windows, then the split lines between them, then floating windows over both.
    let (free, tiled): (Vec<_>, Vec<_>) = frames.into_iter().partition(|(w, _)| is_free(w, space));
    for (win, f) in tiled {
        map = map.child(render_big_window(s, space, win, f, scale, p));
    }
    let Some(display) = snap.display_of(space) else {
        return map;
    };
    let geom = MapGeom::new(display.frame, mw, mh);

    // Split lines, when they can be worked out from the frames.
    let free_gesture = matches!(s.spaces.gesture, Some(Gesture::Free { .. }));
    if space.layout == Layout::Bsp && !space.native_fullscreen && !free_gesture {
        for (k, line) in layout::dividers(snap, space.index)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
        {
            let (pos, active) = match &s.spaces.gesture {
                Some(Gesture::Divider { line: g, pos }) if *g == line => (*pos, true),
                _ => (line.pos, false),
            };
            let (x, y, w, h) = if line.vertical {
                let top = geom.y_to_map(line.start);
                (
                    geom.x_to_map(pos) - HANDLE / 2.0,
                    top,
                    HANDLE,
                    geom.y_to_map(line.end) - top,
                )
            } else {
                let left = geom.x_to_map(line.start);
                (
                    left,
                    geom.y_to_map(pos) - HANDLE / 2.0,
                    geom.x_to_map(line.end) - left,
                    HANDLE,
                )
            };
            let (pw, ph) = if line.vertical {
                (3.0, 26.0)
            } else {
                (26.0, 3.0)
            };
            let vertical = line.vertical;
            map = map.child(
                el().key(format!("arr-div-{k}"))
                    .role("slider")
                    .label(if vertical {
                        "Resize left and right"
                    } else {
                        "Resize top and bottom"
                    })
                    .absolute(x, y)
                    .size(w, h)
                    .radius(3.0)
                    .center()
                    .hover(p.accent.alpha(0.16))
                    .cursor(if vertical {
                        Cursor::ResizeEw
                    } else {
                        Cursor::ResizeNs
                    })
                    .on_drag(move |s: &mut Launcher, d, _| s.arrange_divider_drag(&line, d))
                    .child(el().size(pw, ph).radius(2.0).fill(if active {
                        p.accent
                    } else {
                        p.text_faint
                    })),
            );
        }
    }
    for (win, f) in free {
        map = map.child(render_big_window(s, space, win, f, scale, p));
    }

    // Where a dragged tiled window would go.
    if let Some((target, dir)) = s.spaces.drag.filter(|g| g.moved).and_then(|g| g.zone)
        && let Some(t) = snap.window(target).filter(|t| t.space == space.index)
    {
        let zf = geom.map_frame(layout::zone_frame(s.spaces.shown_frame(t), dir));
        let label = dir.map_or("Swap", Dir::place_label);
        map = map.child(
            el().key("arr-zone")
                .absolute(zf.x + 2.0, zf.y + 2.0)
                .size((zf.w - 4.0).max(4.0), (zf.h - 4.0).max(4.0))
                .radius(5.0)
                .border(2.0, p.accent)
                .fill(p.accent.alpha(0.35))
                .center()
                .child(
                    text(label)
                        .font(TextStyle::new(12.0 * scale, 600.0))
                        .color(p.text),
                ),
        );
    }
    map
}

/// One window in the side list.
fn render_row(s: &Launcher, space: &Space, w: &Window, scale: f32, p: &Palette) -> El {
    let id = w.id;
    let selected = s.spaces.sel.window == Some(id);
    let words = s.spaces.words();
    let dim = !words.is_empty() && !space_hit(space, &words) && !window_hit(w, &words);
    let mut names = col().grow(1.0).shrink().min_w(0.0).child(
        text(w.app.clone())
            .font(TextStyle::new(13.0 * scale, 500.0))
            .color(p.text)
            .truncate(),
    );
    if !w.title.trim().is_empty() {
        names = names.child(
            text(w.title.clone())
                .font(TextStyle::new(11.5 * scale, 400.0))
                .color(p.text_muted)
                .truncate(),
        );
    }
    let mut line = row()
        .key(format!("arr-row-{id}"))
        .role("button")
        .label(format!("{} — {}", w.app, w.label()))
        .w_full()
        .h((40.0 * scale).round())
        .px(8.0)
        .gap(9.0)
        .radius(8.0)
        .center_y()
        .fill(if selected {
            p.hover
        } else {
            Color::TRANSPARENT
        })
        .hover(p.row_hover(selected))
        .preserve_focus_on_press(true)
        .on_press_tx(move |s: &mut Launcher, tx| s.spaces_go_to_window(id, tx))
        .on_secondary_press(move |s: &mut Launcher, press, tx| {
            menu_for(s, id, [press.x, press.y], tx)
        })
        .on_drag(move |s: &mut Launcher, d, tx| s.spaces_drag(id, d, tx))
        .child(app_icon(s, w, (22.0 * scale).round(), p))
        .child(names);
    if space.layout == Layout::Bsp && w.floating {
        line = line.child(crate::render_keycap("Floating", scale, p));
    }
    if dim {
        line = line.opacity(0.3);
    }
    line
}

/// A layout or desktop button in the side panel.
fn side_button(key: String, label: &str, width: f32, on: bool, enabled: bool, p: &Palette) -> El {
    let mut b = el()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .w(width)
        .h(30.0)
        .radius(7.0)
        .border(1.0, if on { p.accent } else { p.border })
        .fill(if on { p.hover } else { p.surface })
        .center()
        .preserve_focus_on_press(true)
        .disabled(!enabled);
    if enabled {
        b = b.hover(p.hover).cursor(Cursor::Pointer);
    } else {
        b = b.opacity(0.35);
    }
    b
}

/// The arranged desktop's windows and layout controls.
fn render_side(s: &Launcher, space: &Space, height: f32, scale: f32, p: &Palette) -> El {
    let snap = s.spaces.snap.as_ref().expect("the side needs a snapshot");
    let windows = snap.windows_in_order(space.index);
    let n = windows.len();
    let header = row()
        .gap(8.0)
        .px(4.0)
        .pt(2.0)
        .pb(7.0)
        .center_y()
        .child(
            text(space_name(space))
                .font(TextStyle::new(12.0 * scale, 600.0))
                .color(p.text_muted)
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .child(
            text(format!("{n} window{}", if n == 1 { "" } else { "s" }))
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_faint),
        );
    let mut list = col()
        .key("arr-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        });
    for w in &windows {
        list = list.child(render_row(s, space, w, scale, p));
    }
    if windows.is_empty() {
        list = list.child(
            el().px(8.0).py(6.0).child(
                text("No windows")
                    .font(TextStyle::new(12.0 * scale, 400.0))
                    .color(p.text_faint),
            ),
        );
    }
    let mut side = col()
        .key("arr-side")
        .w(SIDE_W)
        .h(height)
        .child(header)
        .child(list);
    if space.native_fullscreen {
        return side.child(
            text("yabai can’t rearrange a full-screen desktop.")
                .font(TextStyle::new(12.0 * scale, 400.0))
                .color(p.text_muted)
                .wrap()
                .mt(6.0),
        );
    }

    // Tiled / Stacked / Floating.
    let bw = ((SIDE_W - 8.0) / 3.0).floor();
    let mut layouts = row().gap(4.0).mt(6.0).role("group").label("Desktop layout");
    for layout in LAYOUTS {
        let on = space.layout == layout;
        layouts = layouts.child(
            side_button(
                format!("arr-layout-{}", layout.label().to_lowercase()),
                &format!("{} layout", layout.label()),
                bw,
                on,
                true,
                p,
            )
            .on_press_tx(move |s: &mut Launcher, tx| {
                execute_spaces_action(s, SpacesAction::Layout(layout), tx)
            })
            .child(
                text(layout.label())
                    .font(TextStyle::new(12.0 * scale, 500.0))
                    .color(if on { p.text } else { p.text_muted }),
            ),
        );
    }

    // Rotate, flip both ways, balance: tiling desktops only.
    let bsp = space.layout == Layout::Bsp;
    let ow = ((SIDE_W - 12.0) / 4.0).floor();
    let mut ops = row().gap(4.0).mt(6.0);
    for (k, glyph, label, action) in [
        ("rotate", Glyph::Rotate, "Rotate", SpacesAction::Rotate),
        (
            "flip-lr",
            Glyph::FlipH,
            "Flip left and right",
            SpacesAction::Mirror(Axis::Y),
        ),
        (
            "flip-tb",
            Glyph::FlipV,
            "Flip top and bottom",
            SpacesAction::Mirror(Axis::X),
        ),
        (
            "balance",
            Glyph::Balance,
            "Balance sizes",
            SpacesAction::Balance,
        ),
    ] {
        let mut b = side_button(format!("arr-op-{k}"), label, ow, false, bsp, p)
            .child(render_glyph(glyph, 16.0, p.text_muted));
        if bsp {
            b = b.on_press_tx(move |s: &mut Launcher, tx| {
                execute_spaces_action(s, action.clone(), tx)
            });
        }
        ops = ops.child(b);
    }
    side = side.child(layouts).child(ops);
    side
}

/// The Arrange view: the strip, the large map and the side panel.
pub(super) fn render_arrange(s: &Launcher, scale: f32, p: &Palette) -> El {
    let snap = s.spaces.snap.as_ref().expect("arrange needs a snapshot");
    let Some(space) = snap
        .space(s.spaces.sel.space)
        .or_else(|| snap.spaces.first())
    else {
        return col();
    };
    let width = body_width(s);
    let header_h = (56.0 * scale).round();
    let footer_h = (40.0 * scale).round();
    let body_h = s.target_launcher_height() - header_h - 1.0 - footer_h - 20.0;
    let strip_h = strip_height(s, scale);
    let avail_h = (body_h - strip_h - 8.0).floor().max(80.0);
    let avail_w = (width - SIDE_W - GAP).max(120.0);
    let aspect = snap
        .display_of(space)
        .map_or(0.625, |d| d.frame.h / d.frame.w.max(1.0))
        .clamp(0.3, 1.2);
    let mw = avail_w.min(avail_h / aspect).floor();
    let mh = (mw * aspect).floor();
    col()
        .w_full()
        .gap(8.0)
        .child(render_strip(s, strip_h, scale, p))
        .child(
            row()
                .w_full()
                .h(avail_h)
                .gap(GAP)
                .child(
                    row()
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .justify_center()
                        .child(render_big_map(s, space, (mw, mh), scale, p)),
                )
                .child(render_side(s, space, avail_h, scale, p)),
        )
}
