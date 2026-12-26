//! Geometry for the desktop maps: where yabai's split lines are, which window is next to which,
//! and where a dragged window would land.
//!
//! yabai doesn't report its split tree, so dividers are worked out from the tiled windows'
//! frames, checked against each window's `split-type` / `split-child`. Two tiled windows that
//! face each other across a narrow gap are divided by exactly one split line (their lowest
//! common ancestor's), and resizing the near edge of any window touching that line moves it.
//! Where frames alone can't tell one long line from two shorter ones, or a window's own split
//! line isn't found, no divider is shown rather than a wrong one.

use super::model::{Child, Frame, Snapshot, Split, Window, is_tiled};
use super::{Dir, Edge};

/// The widest gap between two tiled windows still read as one split line (yabai's
/// `window_gap`, in points).
const MAX_GAP: f32 = 64.0;
/// Positions closer than this are the same line.
const SAME: f32 = 1.5;
/// How far a drop near an edge still places beside rather than swapping (share of the size).
pub(crate) const EDGE_ZONE: f32 = 0.28;

/// One split line between tiled windows, in global points.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Divider {
    /// A vertical line, between windows side by side (drag it left and right).
    pub vertical: bool,
    /// Its x (vertical) or y, in the middle of the gap.
    pub pos: f32,
    /// Where it starts and ends along its length.
    pub start: f32,
    pub end: f32,
    /// The windows left of (above) it, and right of (below) it.
    pub before: Vec<u32>,
    pub after: Vec<u32>,
    /// The gap between the windows on either side.
    pub gap: f32,
    /// How far it may move, so no window next to it gets too small.
    pub min: f32,
    pub max: f32,
}

impl Divider {
    /// The window whose right (bottom) edge is this line; yabai resizes by that edge.
    pub(crate) fn handle(&self) -> u32 {
        self.before[0]
    }

    pub(crate) fn edge(&self) -> Edge {
        if self.vertical {
            Edge::Right
        } else {
            Edge::Bottom
        }
    }

    /// `frame` of a window next to this line, were the line moved to `pos`.
    pub(crate) fn moved(&self, id: u32, frame: Frame, pos: f32) -> Frame {
        let half = self.gap / 2.0;
        let mut f = frame;
        if self.before.contains(&id) {
            if self.vertical {
                f.w = (pos - half - f.x).max(1.0);
            } else {
                f.h = (pos - half - f.y).max(1.0);
            }
        } else if self.after.contains(&id) {
            if self.vertical {
                let right = f.right();
                f.x = pos + half;
                f.w = (right - f.x).max(1.0);
            } else {
                let bottom = f.bottom();
                f.y = pos + half;
                f.h = (bottom - f.y).max(1.0);
            }
        }
        f
    }
}

/// A piece of a split line between one pair of windows.
struct Piece {
    vertical: bool,
    pos: f32,
    start: f32,
    end: f32,
    gap: f32,
    before: u32,
    after: u32,
}

/// The split lines on desktop `space`, or `None` when they can't be worked out reliably.
/// Desktops that don't tile, or tile one window, have none.
pub(crate) fn dividers(snap: &Snapshot, space: u32) -> Option<Vec<Divider>> {
    let desk = snap.space(space)?;
    let tiled: Vec<&Window> = snap
        .windows_on(space)
        .into_iter()
        .filter(|w| is_tiled(w, desk))
        .collect();
    if tiled.len() < 2 {
        return Some(Vec::new());
    }
    let mut pieces = Vec::new();
    for a in &tiled {
        for b in &tiled {
            if a.id == b.id {
                continue;
            }
            let (fa, fb) = (a.frame, b.frame);
            let gap_x = fb.x - fa.right();
            let overlap_y = fa.bottom().min(fb.bottom()) - fa.y.max(fb.y);
            if (-SAME..=MAX_GAP).contains(&gap_x) && overlap_y > 1.0 {
                pieces.push(Piece {
                    vertical: true,
                    pos: fa.right() + gap_x / 2.0,
                    start: fa.y.max(fb.y),
                    end: fa.bottom().min(fb.bottom()),
                    gap: gap_x.max(0.0),
                    before: a.id,
                    after: b.id,
                });
            }
            let gap_y = fb.y - fa.bottom();
            let overlap_x = fa.right().min(fb.right()) - fa.x.max(fb.x);
            if (-SAME..=MAX_GAP).contains(&gap_y) && overlap_x > 1.0 {
                pieces.push(Piece {
                    vertical: false,
                    pos: fa.bottom() + gap_y / 2.0,
                    start: fa.x.max(fb.x),
                    end: fa.right().min(fb.right()),
                    gap: gap_y.max(0.0),
                    before: a.id,
                    after: b.id,
                });
            }
        }
    }

    // Pieces that share a window on the same side of the same line are one line.
    let mut group: Vec<usize> = (0..pieces.len()).collect();
    fn root(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    for i in 0..pieces.len() {
        for j in i + 1..pieces.len() {
            let (p, q) = (&pieces[i], &pieces[j]);
            if p.vertical == q.vertical
                && (p.pos - q.pos).abs() < SAME
                && (p.before == q.before || p.after == q.after)
            {
                let (ri, rj) = (root(&mut group, i), root(&mut group, j));
                group[rj] = ri;
            }
        }
    }
    let mut lines: Vec<Divider> = Vec::new();
    let mut roots: Vec<usize> = Vec::new();
    for (i, p) in pieces.iter().enumerate() {
        let r = root(&mut group, i);
        let at = match roots.iter().position(|x| *x == r) {
            Some(at) => at,
            None => {
                roots.push(r);
                lines.push(Divider {
                    vertical: p.vertical,
                    pos: p.pos,
                    start: p.start,
                    end: p.end,
                    before: Vec::new(),
                    after: Vec::new(),
                    gap: p.gap,
                    min: f32::MIN,
                    max: f32::MAX,
                });
                lines.len() - 1
            }
        };
        let line = &mut lines[at];
        line.start = line.start.min(p.start);
        line.end = line.end.max(p.end);
        if !line.before.contains(&p.before) {
            line.before.push(p.before);
        }
        if !line.after.contains(&p.after) {
            line.after.push(p.after);
        }
    }

    // Two lines end to end across a gap, with no window in common, could be one line yabai
    // keeps together or two it moves apart. A line is still certain when a window beside it is
    // a direct child of that split (its `split-type` says so) and as long as the line: the
    // split's node is then exactly that window's width (height). Otherwise neither is shown.
    let confirmed = |line: &Divider| {
        tiled.iter().any(|w| {
            let side = if line.before.contains(&w.id) {
                Child::First
            } else if line.after.contains(&w.id) {
                Child::Second
            } else {
                return false;
            };
            let along = if line.vertical {
                Split::Vertical
            } else {
                Split::Horizontal
            };
            let (from, to) = if line.vertical {
                (w.frame.y, w.frame.bottom())
            } else {
                (w.frame.x, w.frame.right())
            };
            w.split == along
                && w.child == side
                && (line.start - from).abs() < SAME
                && (line.end - to).abs() < SAME
        })
    };
    let ambiguous: Vec<usize> = (0..lines.len())
        .filter(|&i| {
            !confirmed(&lines[i])
                && (0..lines.len()).any(|j| {
                    let (a, b) = (&lines[i], &lines[j]);
                    i != j
                        && a.vertical == b.vertical
                        && (a.pos - b.pos).abs() < SAME
                        && (b.start - a.end).abs().min((a.start - b.end).abs()) <= MAX_GAP
                })
        })
        .collect();
    let (unsure, lines): (Vec<_>, Vec<_>) = lines
        .into_iter()
        .enumerate()
        .partition(|(i, _)| ambiguous.contains(i));
    let unsure: Vec<Divider> = unsure.into_iter().map(|(_, l)| l).collect();
    let mut lines: Vec<Divider> = lines.into_iter().map(|(_, l)| l).collect();

    // Each window's own split line has to be there: a vertical first child has one on its
    // right edge, a second child on its left, and so on. Otherwise the frames don't say what
    // the tree is (a window mid-animation, an unusual padding), and nothing is shown.
    for w in &tiled {
        let f = w.frame;
        let want = match (w.split, w.child) {
            (Split::Vertical, Child::First) => Some((true, f.right())),
            (Split::Vertical, Child::Second) => Some((true, f.x)),
            (Split::Horizontal, Child::First) => Some((false, f.bottom())),
            (Split::Horizontal, Child::Second) => Some((false, f.y)),
            _ => None,
        };
        let Some((vertical, edge)) = want else {
            continue;
        };
        // An unsure line is still a line.
        let found = lines.iter().chain(&unsure).any(|l| {
            l.vertical == vertical
                && (l.pos - edge).abs() <= l.gap / 2.0 + SAME
                && (l.before.contains(&w.id) || l.after.contains(&w.id))
        });
        if !found {
            return None;
        }
    }

    // How far each line may move: keep the windows beside it at least a tenth of the display
    // (yabai itself keeps split ratios within 0.1–0.9).
    let display = snap.display_of(desk)?.frame;
    for line in &mut lines {
        let min_side = if line.vertical {
            display.w * 0.1
        } else {
            display.h * 0.1
        };
        let frames = |ids: &[u32]| -> Vec<Frame> {
            ids.iter()
                .filter_map(|id| tiled.iter().find(|w| w.id == *id).map(|w| w.frame))
                .collect()
        };
        let before = frames(&line.before);
        let after = frames(&line.after);
        line.min = before
            .iter()
            .map(|f| if line.vertical { f.x } else { f.y })
            .fold(f32::MIN, f32::max)
            + min_side;
        line.max = after
            .iter()
            .map(|f| if line.vertical { f.right() } else { f.bottom() })
            .fold(f32::MAX, f32::min)
            - min_side;
        line.before.sort_unstable();
        line.after.sort_unstable();
    }
    lines.sort_by(|a, b| a.vertical.cmp(&b.vertical).then(a.pos.total_cmp(&b.pos)));
    Some(lines)
}

/// The tiled window next to `from` in `dir` on its desktop: the nearest one entirely on that
/// side.
pub(crate) fn neighbour(snap: &Snapshot, from: u32, dir: Dir) -> Option<u32> {
    let a = snap.window(from)?;
    let desk = snap.space(a.space)?;
    let fa = a.frame;
    let (ax, ay) = fa.center();
    snap.windows_on(a.space)
        .into_iter()
        .filter(|w| w.id != from && is_tiled(w, desk))
        .filter(|w| {
            let f = w.frame;
            match dir {
                Dir::West => f.right() <= fa.x + SAME,
                Dir::East => f.x >= fa.right() - SAME,
                Dir::North => f.bottom() <= fa.y + SAME,
                Dir::South => f.y >= fa.bottom() - SAME,
            }
        })
        .min_by(|p, q| {
            let d = |w: &Window| {
                let (x, y) = w.frame.center();
                (x - ax).hypot(y - ay)
            };
            d(p).total_cmp(&d(q))
        })
        .map(|w| w.id)
}

/// Where a window dropped at global point (`x`, `y`) on `target` goes: beside it (near an
/// edge) or swapped with it (the middle).
pub(crate) fn drop_zone(target: Frame, x: f32, y: f32) -> Option<Dir> {
    let u = ((x - target.x) / target.w.max(1.0)).clamp(0.0, 1.0);
    let v = ((y - target.y) / target.h.max(1.0)).clamp(0.0, 1.0);
    let (dir, d) = [
        (Dir::West, u),
        (Dir::East, 1.0 - u),
        (Dir::North, v),
        (Dir::South, 1.0 - v),
    ]
    .into_iter()
    .min_by(|a, b| a.1.total_cmp(&b.1))?;
    (d < EDGE_ZONE).then_some(dir)
}

/// The part of `target` a drop zone highlights.
pub(crate) fn zone_frame(target: Frame, dir: Option<Dir>) -> Frame {
    let Frame { x, y, w, h } = target;
    match dir {
        None => target,
        Some(Dir::West) => Frame::new(x, y, w / 2.0, h),
        Some(Dir::East) => Frame::new(x + w / 2.0, y, w / 2.0, h),
        Some(Dir::North) => Frame::new(x, y, w, h / 2.0),
        Some(Dir::South) => Frame::new(x, y + h / 2.0, w, h / 2.0),
    }
}

/// The edge Option+arrow moves for `window`: the split line beside it along that axis, so the
/// arrow moves the line that way (it grows or shrinks the window, as in yabai's own resize).
pub(crate) fn nudge_edge(snap: &Snapshot, window: u32, horizontal: bool) -> Edge {
    let (near, far) = if horizontal {
        (Edge::Right, Edge::Left)
    } else {
        (Edge::Bottom, Edge::Top)
    };
    let Some(w) = snap.window(window) else {
        return near;
    };
    let along = if horizontal {
        Split::Vertical
    } else {
        Split::Horizontal
    };
    if w.split == along {
        return if w.child == Child::Second { far } else { near };
    }
    // Its parent splits the other way: use whichever line the frames show beside it.
    let lines = dividers(snap, w.space).unwrap_or_default();
    let beside = |edge: f32| {
        lines.iter().any(|l| {
            l.vertical == horizontal
                && (l.pos - edge).abs() <= l.gap / 2.0 + SAME
                && (l.before.contains(&window) || l.after.contains(&window))
        })
    };
    let (near_edge, far_edge) = if horizontal {
        (w.frame.right(), w.frame.x)
    } else {
        (w.frame.bottom(), w.frame.y)
    };
    if !beside(near_edge) && beside(far_edge) {
        far
    } else {
        near
    }
}

/// Maps a display's frames onto a map `w` × `h` points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct MapGeom {
    pub display: Frame,
    pub w: f32,
    pub h: f32,
}

impl MapGeom {
    pub(crate) fn new(display: Frame, w: f32, h: f32) -> Self {
        Self { display, w, h }
    }

    fn sx(&self) -> f32 {
        self.w / self.display.w.max(1.0)
    }

    fn sy(&self) -> f32 {
        self.h / self.display.h.max(1.0)
    }

    /// `f` in map points, clipped to the map.
    pub(crate) fn map_frame(&self, f: Frame) -> Frame {
        let x0 = ((f.x - self.display.x) * self.sx()).clamp(0.0, self.w);
        let y0 = ((f.y - self.display.y) * self.sy()).clamp(0.0, self.h);
        let x1 = ((f.right() - self.display.x) * self.sx()).clamp(0.0, self.w);
        let y1 = ((f.bottom() - self.display.y) * self.sy()).clamp(0.0, self.h);
        Frame::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }

    pub(crate) fn x_to_map(&self, x: f32) -> f32 {
        (x - self.display.x) * self.sx()
    }

    pub(crate) fn y_to_map(&self, y: f32) -> f32 {
        (y - self.display.y) * self.sy()
    }

    /// A map point in global points.
    pub(crate) fn global_point(&self, x: f32, y: f32) -> (f32, f32) {
        (
            self.display.x + x / self.sx(),
            self.display.y + y / self.sy(),
        )
    }

    /// A length along x (or y) on the map in global points.
    pub(crate) fn dx_to_global(&self, dx: f32) -> f32 {
        dx / self.sx()
    }

    pub(crate) fn dy_to_global(&self, dy: f32) -> f32 {
        dy / self.sy()
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::{self, Display, Layout, Space};
    use super::*;

    fn win(id: u32, f: Frame, split: Split, child: Child) -> Window {
        Window {
            id,
            app: format!("app{id}"),
            frame: f,
            space: 1,
            display: 1,
            split,
            child,
            visible: true,
            can_move: true,
            can_resize: true,
            ..Window::default()
        }
    }

    fn desk(windows: Vec<Window>) -> Snapshot {
        Snapshot {
            displays: vec![Display {
                index: 1,
                frame: Frame::new(0.0, 0.0, 1000.0, 600.0),
                spaces: vec![1],
                has_focus: true,
            }],
            spaces: vec![Space {
                index: 1,
                label: String::new(),
                layout: Layout::Bsp,
                display: 1,
                windows: windows.iter().map(|w| w.id).collect(),
                has_focus: true,
                is_visible: true,
                native_fullscreen: false,
            }],
            windows,
        }
    }

    use Child::{First, Second};
    use Split::{Horizontal, Vertical};

    #[test]
    fn one_line_beside_a_column_split_in_two() {
        // A | (B over C), 10 pt gaps.
        let snap = desk(vec![
            win(1, Frame::new(10.0, 40.0, 485.0, 550.0), Vertical, First),
            win(2, Frame::new(505.0, 40.0, 485.0, 270.0), Horizontal, First),
            win(
                3,
                Frame::new(505.0, 320.0, 485.0, 270.0),
                Horizontal,
                Second,
            ),
        ]);
        let lines = dividers(&snap, 1).unwrap();
        assert_eq!(lines.len(), 2);
        let v = lines.iter().find(|l| l.vertical).unwrap();
        assert_eq!((v.pos, v.start, v.end), (500.0, 40.0, 590.0));
        assert_eq!(
            (v.before.as_slice(), v.after.as_slice()),
            (&[1][..], &[2, 3][..])
        );
        assert_eq!(v.handle(), 1);
        assert_eq!((v.min, v.max), (110.0, 890.0));
        let h = lines.iter().find(|l| !l.vertical).unwrap();
        assert_eq!((h.pos, h.start, h.end), (315.0, 505.0, 990.0));

        // Moving the vertical line moves the edges on both sides, keeping the gap.
        assert_eq!(
            v.moved(1, snap.window(1).unwrap().frame, 600.0),
            Frame::new(10.0, 40.0, 585.0, 550.0)
        );
        assert_eq!(
            v.moved(3, snap.window(3).unwrap().frame, 600.0),
            Frame::new(605.0, 320.0, 385.0, 270.0)
        );
    }

    #[test]
    fn two_rows_split_at_the_same_height_show_no_lines_they_cant_be_sure_of() {
        // Columns L1/L2 and R1/R2, both split at the same height: frames alone can't tell
        // one tree from the other.
        let snap = desk(vec![
            win(1, Frame::new(10.0, 40.0, 485.0, 270.0), Horizontal, First),
            win(2, Frame::new(10.0, 320.0, 485.0, 270.0), Horizontal, Second),
            win(3, Frame::new(505.0, 40.0, 485.0, 270.0), Horizontal, First),
            win(
                4,
                Frame::new(505.0, 320.0, 485.0, 270.0),
                Horizontal,
                Second,
            ),
        ]);
        let lines = dividers(&snap, 1).unwrap();
        assert!(
            lines.iter().all(|l| !l.vertical),
            "the vertical line could be one or two"
        );
        assert_eq!(lines.len(), 2, "each column's own horizontal line");
    }

    #[test]
    fn a_window_whose_split_line_is_missing_shows_none() {
        // Says it's a vertical first child, but nothing is on its right.
        let snap = desk(vec![
            win(1, Frame::new(10.0, 40.0, 300.0, 550.0), Vertical, First),
            win(2, Frame::new(500.0, 40.0, 490.0, 550.0), Vertical, Second),
        ]);
        assert_eq!(dividers(&snap, 1), None);
    }

    #[test]
    fn sample_desktops_have_the_lines_they_should() {
        let snap = model::sample();
        let count = |i| dividers(&snap, i).map(|l| l.len());
        assert_eq!(count(1), Some(2), "code: Zed | (test over log)");
        assert_eq!(count(2), Some(1), "web: two tiled, Notes floats");
        assert_eq!(count(4), Some(0), "empty");
        assert_eq!(count(5), Some(0), "full screen");
        assert_eq!(count(6), Some(3), "design");
        assert_eq!(count(7), Some(0), "stacked");
    }

    #[test]
    fn neighbours_by_direction() {
        let snap = model::sample();
        assert_eq!(neighbour(&snap, 801, Dir::East), Some(808));
        assert_eq!(neighbour(&snap, 808, Dir::South), Some(815));
        assert_eq!(neighbour(&snap, 815, Dir::West), Some(801));
        assert_eq!(neighbour(&snap, 801, Dir::West), None);
        assert_eq!(
            neighbour(&snap, 822, Dir::East),
            Some(829),
            "floating Notes isn't one"
        );
    }

    #[test]
    fn drop_zones() {
        let f = Frame::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(drop_zone(f, 5.0, 50.0), Some(Dir::West));
        assert_eq!(drop_zone(f, 95.0, 40.0), Some(Dir::East));
        assert_eq!(drop_zone(f, 50.0, 10.0), Some(Dir::North));
        assert_eq!(drop_zone(f, 50.0, 90.0), Some(Dir::South));
        assert_eq!(drop_zone(f, 50.0, 50.0), None, "the middle swaps");
        assert_eq!(
            zone_frame(f, Some(Dir::East)),
            Frame::new(50.0, 0.0, 50.0, 100.0)
        );
    }

    #[test]
    fn option_arrow_moves_the_line_beside_the_window() {
        let snap = model::sample();
        // Zed is a vertical first child: its line is on the right.
        assert_eq!(nudge_edge(&snap, 801, true), Edge::Right);
        // The lower terminal is a horizontal second child: its line is above it.
        assert_eq!(nudge_edge(&snap, 815, false), Edge::Top);
        // Its parent splits top/bottom, so left/right uses the line the frames show: Zed's.
        assert_eq!(nudge_edge(&snap, 815, true), Edge::Left);
    }

    #[test]
    fn maps_frames_both_ways() {
        let m = MapGeom::new(Frame::new(1512.0, -458.0, 2560.0, 1440.0), 256.0, 144.0);
        assert_eq!(
            m.map_frame(Frame::new(1512.0, -458.0, 1280.0, 720.0)),
            Frame::new(0.0, 0.0, 128.0, 72.0)
        );
        assert_eq!(m.global_point(128.0, 72.0), (2792.0, 262.0));
        assert_eq!(m.dx_to_global(10.0), 100.0);
        // Clipped to the map.
        assert_eq!(
            m.map_frame(Frame::new(0.0, 0.0, 100.0, 100.0)).w,
            0.0,
            "a window on another display"
        );
    }
}
