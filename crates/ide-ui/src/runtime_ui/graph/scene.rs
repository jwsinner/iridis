//! Geometry of the supervision graph (E-06; ADRs 0721, 0724), without a window: where
//! each node sits in the world, the camera, what a frame draws (culled to the viewport,
//! with a level of detail per zoom), and what is under the pointer.
//!
//! Everything here reuses its buffers: a steady frame (pan, zoom) allocates nothing.

use std::collections::HashMap;

use super::layout::{NONE, Tidy};
use super::model::{GraphModel, Kind};

/// A card's size in world units (one unit is one pixel at zoom 1).
pub const CARD_W: f32 = 200.;
pub const CARD_H: f32 = 46.;
/// Gaps: between levels, and one slot across a level (a card and the gap to its sibling).
const LEVEL_GAP_LTR: f32 = 72.;
const SLOT_LTR: f32 = CARD_H + 12.;
const LEVEL_GAP_TD: f32 = 64.;
const SLOT_TD: f32 = CARD_W + 16.;

/// Zoom range.
pub const ZOOM_MIN: f32 = 0.03;
pub const ZOOM_MAX: f32 = 2.5;
/// Text is drawn at or above this zoom (a 12.5 px label is ~6 px here).
pub const TEXT_ZOOM: f32 = 0.5;
/// Cards are drawn at or above this zoom; below it, nodes are dots on a raster.
pub const CARD_ZOOM: f32 = 0.16;
/// Raster cell of the dot level, in screen pixels.
pub const DOT_CELL: f32 = 3.;

/// Which way the tree grows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orientation {
    /// Applications on the left, children to the right (Observer's convention).
    #[default]
    LeftToRight,
    /// Applications at the top.
    TopDown,
}

/// A point or a size in world units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

/// An axis-aligned rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, o: &Rect) -> Rect {
        let x = self.x.min(o.x);
        let y = self.y.min(o.y);
        Rect {
            x,
            y,
            w: (self.x + self.w).max(o.x + o.w) - x,
            h: (self.y + self.h).max(o.y + o.h) - y,
        }
    }
}

/// World positions: each node's card's top-left corner.
#[derive(Clone, Debug, Default)]
pub struct Placement {
    pub x: Vec<f32>,
    pub y: Vec<f32>,
    /// The node carries its own pin (it is drawn off its tidy place, so its edge is a
    /// curve, not part of its parent's bus).
    pub own_pin: Vec<bool>,
    /// All cards (the root excluded).
    pub bounds: Rect,
    pub orientation: Orientation,
}

impl Placement {
    /// Node `v`'s card.
    pub fn card(&self, v: u32) -> Rect {
        let i = v as usize;
        Rect {
            x: self.x[i],
            y: self.y[i],
            w: CARD_W,
            h: CARD_H,
        }
    }

    /// Node `v`'s centre.
    pub fn center(&self, v: u32) -> Pt {
        let i = v as usize;
        Pt {
            x: self.x[i] + CARD_W / 2.,
            y: self.y[i] + CARD_H / 2.,
        }
    }
}

/// Positions from the tidy layout, the orientation and the pinned offsets (by key; a pin
/// moves its whole subtree).
pub fn place(
    model: &GraphModel,
    tidy: &Tidy,
    orientation: Orientation,
    pins: &HashMap<u64, Pt>,
    out: &mut Placement,
) {
    let n = model.len();
    out.x.clear();
    out.y.clear();
    out.own_pin.clear();
    out.orientation = orientation;
    let mut b: Option<Rect> = None;
    for v in 0..n {
        let node = &model.nodes[v];
        let level = f32::from(node.depth.saturating_sub(1));
        let slot = tidy.breadth.get(v).copied().unwrap_or(0.);
        let Pt { mut x, mut y } = tidy_point(orientation, level, slot);
        let parent = model.parent(v as u32);
        // Parents come first (breadth-first indices), so their offset is final.
        let (mut ox, mut oy) = if parent == NONE || parent == 0 {
            (0., 0.)
        } else {
            let p = parent as usize;
            let t = tidy_of(model, tidy, orientation, p);
            (out.x[p] - t.x, out.y[p] - t.y)
        };
        let pin = pins.get(&node.key).filter(|_| v != 0);
        if let Some(p) = pin {
            ox += p.x;
            oy += p.y;
        }
        x += ox;
        y += oy;
        out.x.push(x);
        out.y.push(y);
        out.own_pin.push(pin.is_some());
        if v != 0 {
            let r = Rect {
                x,
                y,
                w: CARD_W,
                h: CARD_H,
            };
            b = Some(b.map_or(r, |b| b.union(&r)));
        }
    }
    out.bounds = b.unwrap_or_default();
}

/// The world position of a card at `level` and breadth `slot` (no pins).
pub fn tidy_point(o: Orientation, level: f32, slot: f32) -> Pt {
    match o {
        Orientation::LeftToRight => Pt {
            x: level * (CARD_W + LEVEL_GAP_LTR),
            y: slot * SLOT_LTR,
        },
        Orientation::TopDown => Pt {
            x: slot * SLOT_TD,
            y: level * (CARD_H + LEVEL_GAP_TD),
        },
    }
}

fn tidy_of(model: &GraphModel, tidy: &Tidy, o: Orientation, v: usize) -> Pt {
    let level = f32::from(model.nodes[v].depth.saturating_sub(1));
    let slot = tidy.breadth.get(v).copied().unwrap_or(0.);
    tidy_point(o, level, slot)
}

/// World → screen: `screen = world * zoom + pan` (relative to the canvas origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub pan: Pt,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            zoom: 1.,
            pan: Pt::default(),
        }
    }
}

impl Camera {
    pub fn to_screen(self, p: Pt) -> Pt {
        Pt {
            x: p.x * self.zoom + self.pan.x,
            y: p.y * self.zoom + self.pan.y,
        }
    }

    pub fn to_world(self, p: Pt) -> Pt {
        Pt {
            x: (p.x - self.pan.x) / self.zoom,
            y: (p.y - self.pan.y) / self.zoom,
        }
    }

    /// The world rectangle a `size` viewport shows.
    pub fn visible(&self, size: Pt) -> Rect {
        let a = self.to_world(Pt::default());
        Rect {
            x: a.x,
            y: a.y,
            w: size.x / self.zoom,
            h: size.y / self.zoom,
        }
    }

    /// Zooms by `factor` keeping the world point under `at` (screen) in place.
    pub fn zoom_at(&mut self, factor: f32, at: Pt) {
        let w = self.to_world(at);
        self.zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        self.pan = Pt {
            x: at.x - w.x * self.zoom,
            y: at.y - w.y * self.zoom,
        };
    }

    /// Shows `r` in a `size` viewport with `margin` pixels around it, at most at zoom
    /// `max_zoom`.
    pub fn fit(r: Rect, size: Pt, margin: f32, max_zoom: f32) -> Camera {
        let (w, h) = (
            (size.x - 2. * margin).max(1.),
            (size.y - 2. * margin).max(1.),
        );
        let zoom = (w / r.w.max(1.))
            .min(h / r.h.max(1.))
            .clamp(ZOOM_MIN, max_zoom);
        Camera {
            zoom,
            pan: Pt {
                x: size.x / 2. - (r.x + r.w / 2.) * zoom,
                y: size.y / 2. - (r.y + r.h / 2.) * zoom,
            },
        }
    }

    /// Moves the camera the least so that `r` is in view (with `margin`).
    pub fn reveal(&mut self, r: Rect, size: Pt, margin: f32) {
        let a = self.to_screen(Pt { x: r.x, y: r.y });
        let b = self.to_screen(Pt {
            x: r.x + r.w,
            y: r.y + r.h,
        });
        if a.x < margin {
            self.pan.x += margin - a.x;
        } else if b.x > size.x - margin {
            self.pan.x -= b.x - (size.x - margin);
        }
        if a.y < margin {
            self.pan.y += margin - a.y;
        } else if b.y > size.y - margin {
            self.pan.y -= b.y - (size.y - margin);
        }
    }
}

/// A corner of the canvas the minimap can sit in (ADR 1169).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Corner {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
}

impl Corner {
    /// In the order they are preferred.
    pub const ALL: [Corner; 4] = [
        Corner::BottomRight,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::TopLeft,
    ];

    /// The minimap (`mm` big) in this corner of a canvas `size` big, `margin` from its
    /// edges; at the bottom it also keeps `bottom_clear` free on the left, where the
    /// footer is.
    pub fn rect(self, size: Pt, mm: Pt, margin: f32, bottom_clear: f32) -> Rect {
        let right = size.x - mm.x - margin;
        let bottom = size.y - mm.y - margin;
        let (x, y) = match self {
            Corner::BottomRight => (right, bottom),
            Corner::TopRight => (right, margin),
            Corner::BottomLeft => (margin, bottom - bottom_clear),
            Corner::TopLeft => (margin, margin),
        };
        Rect {
            x,
            y,
            w: mm.x,
            h: mm.y,
        }
    }
}

/// Where the minimap sits (ADR 1169): it stays in `prev` while no card in view is under
/// it; otherwise it moves to the allowed corner (`allowed`, in [`Corner::ALL`] order: the
/// legend takes the top left) with the fewest cards under it, the earliest on a tie, and
/// stays put when `prev` is as good as any. Allocates nothing.
#[allow(clippy::too_many_arguments)]
pub fn minimap_corner(
    place: &Placement,
    cam: &Camera,
    cards: &[u32],
    size: Pt,
    mm: Pt,
    margin: f32,
    bottom_clear: f32,
    allowed: [bool; 4],
    prev: Corner,
) -> Corner {
    let rects = Corner::ALL.map(|c| c.rect(size, mm, margin, bottom_clear));
    let mut under = [0u32; 4];
    for &v in cards {
        let c = place.card(v);
        let at = cam.to_screen(Pt { x: c.x, y: c.y });
        let r = Rect {
            x: at.x,
            y: at.y,
            w: c.w * cam.zoom,
            h: c.h * cam.zoom,
        };
        for (n, m) in under.iter_mut().zip(&rects) {
            if r.intersects(m) {
                *n += 1;
            }
        }
    }
    let ix = |c: Corner| Corner::ALL.iter().position(|&a| a == c).unwrap_or(0);
    let prev_n = if allowed[ix(prev)] {
        Some(under[ix(prev)])
    } else {
        None
    };
    if prev_n == Some(0) {
        return prev;
    }
    let mut best: Option<(u32, Corner)> = None;
    for (i, &c) in Corner::ALL.iter().enumerate() {
        if allowed[i] && best.is_none_or(|(n, _)| under[i] < n) {
            best = Some((under[i], c));
        }
    }
    match (best, prev_n) {
        (Some((n, _)), Some(p)) if p <= n => prev,
        (Some((_, c)), _) => c,
        (None, _) => prev,
    }
}

/// What a frame draws: node indices whose card or incoming edge is in view.
#[derive(Clone, Debug, Default)]
pub struct Visible {
    /// Cards in view, in index order (parents before children).
    pub cards: Vec<u32>,
    /// Nodes whose edge to their parent crosses the view.
    pub edges: Vec<u32>,
}

/// The bounding box of `v`'s edge to its parent (bus and stub; a curve's box for a node
/// with its own pin).
pub fn edge_box(model: &GraphModel, place: &Placement, v: u32) -> Option<Rect> {
    let p = model.parent(v);
    if p == NONE || p == 0 {
        return None;
    }
    let (a, b) = (place.card(p), place.card(v));
    let (pa, pb) = ports(place.orientation, &a, &b);
    let x = pa.x.min(pb.x);
    let y = pa.y.min(pb.y);
    Some(Rect {
        x,
        y,
        w: (pa.x.max(pb.x) - x).max(1.),
        h: (pa.y.max(pb.y) - y).max(1.),
    })
}

/// The parent's out port and the child's in port.
pub fn ports(o: Orientation, parent: &Rect, child: &Rect) -> (Pt, Pt) {
    match o {
        Orientation::LeftToRight => (
            Pt {
                x: parent.x + parent.w,
                y: parent.y + parent.h / 2.,
            },
            Pt {
                x: child.x,
                y: child.y + child.h / 2.,
            },
        ),
        Orientation::TopDown => (
            Pt {
                x: parent.x + parent.w / 2.,
                y: parent.y + parent.h,
            },
            Pt {
                x: child.x + child.w / 2.,
                y: child.y,
            },
        ),
    }
}

/// Fills `out` with what a `size` viewport shows through `cam` (a linear pass: 10,000
/// nodes take tens of microseconds; no index to keep up to date).
pub fn cull(model: &GraphModel, place: &Placement, cam: &Camera, size: Pt, out: &mut Visible) {
    out.cards.clear();
    out.edges.clear();
    if place.x.len() != model.len() {
        return;
    }
    // A card's width of margin, so a card entering the view is drawn whole.
    let v = cam.visible(size);
    let view = Rect {
        x: v.x - CARD_W,
        y: v.y - CARD_H,
        w: v.w + 2. * CARD_W,
        h: v.h + 2. * CARD_H,
    };
    for i in 1..model.len() as u32 {
        if place.card(i).intersects(&view) {
            out.cards.push(i);
            out.edges.push(i);
        } else if let Some(b) = edge_box(model, place, i)
            && b.intersects(&view)
        {
            out.edges.push(i);
        }
    }
}

/// The node whose card holds world point `p` (the last drawn wins).
pub fn hit(model: &GraphModel, place: &Placement, p: Pt) -> Option<u32> {
    if place.x.len() != model.len() {
        return None;
    }
    (1..model.len() as u32)
        .rev()
        .find(|&i| model.nodes[i as usize].kind != Kind::Root && place.card(i).contains(p))
}

/// A screen raster for the dot level: at most one dot per [`DOT_CELL`] square, so a frame
/// showing 10,000 nodes at once paints as many dots as there are distinct cells.
#[derive(Clone, Debug, Default)]
pub struct Raster {
    cols: usize,
    rows: usize,
    bits: Vec<u64>,
}

impl Raster {
    /// Clears the raster for a `size` viewport.
    pub fn reset(&mut self, size: Pt) {
        self.cols = (size.x / DOT_CELL).ceil().max(1.) as usize;
        self.rows = (size.y / DOT_CELL).ceil().max(1.) as usize;
        let words = (self.cols * self.rows).div_ceil(64);
        self.bits.clear();
        self.bits.resize(words, 0);
    }

    /// Claims the cell under screen point `p`: true the first time (draw a dot there).
    pub fn claim(&mut self, p: Pt) -> bool {
        if p.x < 0. || p.y < 0. {
            return false;
        }
        let (c, r) = ((p.x / DOT_CELL) as usize, (p.y / DOT_CELL) as usize);
        if c >= self.cols || r >= self.rows {
            return false;
        }
        let i = r * self.cols + c;
        let (w, b) = (i / 64, 1u64 << (i % 64));
        let fresh = self.bits[w] & b == 0;
        self.bits[w] |= b;
        fresh
    }
}

/// The node next to `v` in direction `dir` for keyboard navigation: along the tree (parent,
/// first child, previous and next sibling), with the arrow keys mapped to the orientation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

pub fn step(model: &GraphModel, o: Orientation, v: u32, dir: Dir) -> Option<u32> {
    #[derive(PartialEq)]
    enum Move {
        Parent,
        Child,
        Prev,
        Next,
    }
    let m = match (o, dir) {
        (Orientation::LeftToRight, Dir::Left) | (Orientation::TopDown, Dir::Up) => Move::Parent,
        (Orientation::LeftToRight, Dir::Right) | (Orientation::TopDown, Dir::Down) => Move::Child,
        (Orientation::LeftToRight, Dir::Up) | (Orientation::TopDown, Dir::Left) => Move::Prev,
        (Orientation::LeftToRight, Dir::Down) | (Orientation::TopDown, Dir::Right) => Move::Next,
    };
    let p = model.parent(v);
    match m {
        Move::Parent => (p != NONE && p != 0).then_some(p),
        Move::Child => model.children(v).first().copied(),
        Move::Prev | Move::Next => {
            if p == NONE {
                return None;
            }
            let sib = model.children(p);
            let i = sib.iter().position(|&s| s == v)?;
            if m == Move::Prev {
                i.checked_sub(1).map(|j| sib[j])
            } else {
                sib.get(i + 1).copied()
            }
        }
    }
}

/// Chords a quadratic curve is split into to find where it meets a rectangle.
const CLIP_CHORDS: usize = 32;

/// The part of the quadratic curve `p0`, `c`, `p2` (screen units) that `view` can show, as
/// a quadratic of its own: the same points from the first chord that meets `view` to the
/// last one. `None` when no chord meets it. Stroking and binning a curve cost by its length
/// on screen, and zoomed in, an overlay edge to a far process is tens of thousands of
/// pixels long (ADR 0936). Grow `view` by the stroke's width: a chord is within
/// |p0 − 2c + p2| / (4 · 32²) of the curve.
pub fn clip_quad(p0: Pt, c: Pt, p2: Pt, view: Rect) -> Option<(Pt, Pt, Pt)> {
    let at = |t: f32| {
        let u = 1. - t;
        Pt {
            x: u * u * p0.x + 2. * u * t * c.x + t * t * p2.x,
            y: u * u * p0.y + 2. * u * t * c.y + t * t * p2.y,
        }
    };
    let meets = |a: Pt, b: Pt| {
        let r = Rect {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        };
        // The chord's box must meet the view, and the view's corners must not all lie on
        // one side of the chord.
        if r.x > view.x + view.w
            || view.x > r.x + r.w
            || r.y > view.y + view.h
            || view.y > r.y + r.h
        {
            return false;
        }
        let side = |x: f32, y: f32| (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x);
        let corners = [
            side(view.x, view.y),
            side(view.x + view.w, view.y),
            side(view.x, view.y + view.h),
            side(view.x + view.w, view.y + view.h),
        ];
        !(corners.iter().all(|&v| v > 0.) || corners.iter().all(|&v| v < 0.))
    };
    let step = 1. / CLIP_CHORDS as f32;
    let mut first = None;
    let mut last = 0;
    let mut a = p0;
    for i in 0..CLIP_CHORDS {
        let b = at((i + 1) as f32 * step);
        if meets(a, b) {
            first.get_or_insert(i);
            last = i;
        }
        a = b;
    }
    let first = first?;
    if first == 0 && last == CLIP_CHORDS - 1 {
        return Some((p0, c, p2));
    }
    let (t0, t1) = (first as f32 * step, (last + 1) as f32 * step);
    // De Casteljau: the control point of [t0, t1] is B(t0) + (t1 − t0) · B'(t0) / 2.
    let q0 = at(t0);
    let d = Pt {
        x: (1. - t0) * (c.x - p0.x) + t0 * (p2.x - c.x),
        y: (1. - t0) * (c.y - p0.y) + t0 * (p2.y - c.y),
    };
    let q1 = Pt {
        x: q0.x + (t1 - t0) * d.x,
        y: q0.y + (t1 - t0) * d.y,
    };
    Some((q0, q1, at(t1)))
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::super::model::tests::lab;
    use super::super::model::{ViewState, build};
    use super::*;

    fn laid_out(workers: u32, pages: u32) -> (GraphModel, Placement) {
        let t = lab(workers);
        let mut m = GraphModel::default();
        let mut v = ViewState::default();
        build(&t, &v, &mut m);
        let ws = m.nodes.iter().find(|n| n.group).map(|n| n.key);
        if let Some(k) = ws {
            v.pages.insert(k, pages);
            build(&t, &v, &mut m);
        }
        let mut tidy = Tidy::default();
        tidy.layout(&m.forest);
        let mut p = Placement::default();
        place(&m, &tidy, Orientation::LeftToRight, &HashMap::new(), &mut p);
        (m, p)
    }

    #[test]
    fn cards_do_not_overlap_and_children_are_to_the_right() {
        let (m, p) = laid_out(200, 4);
        for a in 1..m.len() as u32 {
            for b in a + 1..m.len() as u32 {
                assert!(!p.card(a).intersects(&p.card(b)), "{a} {b}");
            }
            let par = m.parent(a);
            if par != 0 {
                assert!(p.x[a as usize] > p.x[par as usize]);
            }
        }
    }

    #[test]
    fn a_pin_moves_the_subtree_and_only_it() {
        let t = lab(10);
        let mut m = GraphModel::default();
        build(&t, &ViewState::default(), &mut m);
        let mut tidy = Tidy::default();
        tidy.layout(&m.forest);
        let mut a = Placement::default();
        place(&m, &tidy, Orientation::LeftToRight, &HashMap::new(), &mut a);
        let ws = m
            .nodes
            .iter()
            .position(|n| n.label.as_ref() == "OtpLab.WorkerSup")
            .unwrap() as u32;
        let mut pins = HashMap::new();
        pins.insert(m.nodes[ws as usize].key, Pt { x: 40., y: -300. });
        let mut b = Placement::default();
        place(&m, &tidy, Orientation::LeftToRight, &pins, &mut b);
        for v in 1..m.len() as u32 {
            let moved = (
                b.x[v as usize] - a.x[v as usize],
                b.y[v as usize] - a.y[v as usize],
            );
            if m.is_within(v, ws) {
                assert_eq!(moved, (40., -300.));
            } else {
                assert_eq!(moved, (0., 0.));
            }
        }
        assert!(b.own_pin[ws as usize]);
        assert!(!b.own_pin[m.children(ws)[0] as usize]);
    }

    #[test]
    fn culling_keeps_what_is_in_view_and_edges_that_cross_it() {
        let (m, p) = laid_out(200, 4);
        let size = Pt { x: 1200., y: 800. };
        let cam = Camera::fit(p.bounds, size, 24., 1.);
        let mut vis = Visible::default();
        cull(&m, &p, &cam, size, &mut vis);
        assert_eq!(vis.cards.len(), m.len() - 1, "fitted: everything");
        // Zoomed in on one worker, far from its parent: its edge is drawn, few cards are.
        let w = m.children(m.nodes.iter().position(|n| n.group).unwrap() as u32)[150];
        let mut cam = Camera {
            zoom: 2.,
            pan: Pt::default(),
        };
        let c = p.center(w);
        cam.pan = Pt {
            x: size.x / 2. - c.x * cam.zoom,
            y: size.y / 2. - c.y * cam.zoom,
        };
        cull(&m, &p, &cam, size, &mut vis);
        assert!(
            vis.cards.contains(&w) && vis.cards.len() < 20,
            "{}",
            vis.cards.len()
        );
        assert!(vis.edges.len() >= vis.cards.len());
        // Hit test: the centre of a card is that card; a gap is nothing.
        assert_eq!(hit(&m, &p, c), Some(w));
        assert_eq!(
            hit(
                &m,
                &p,
                Pt {
                    x: c.x,
                    y: c.y + CARD_H / 2. + 5.
                }
            ),
            None
        );
    }

    #[test]
    fn steady_frames_allocate_nothing() {
        let (m, p) = laid_out(2000, 40);
        let size = Pt { x: 1200., y: 800. };
        let mut vis = Visible::default();
        let mut raster = Raster::default();
        let mut cam = Camera::fit(p.bounds, size, 24., 1.);
        let mut corner = Corner::default();
        cull(&m, &p, &cam, size, &mut vis);
        raster.reset(size);
        ide_perf::assert_allocs!(0, || {
            for i in 0..50 {
                cam.pan.x += i as f32;
                cam.zoom_at(1.01, Pt { x: 600., y: 400. });
                cull(&m, &p, &cam, size, &mut vis);
                raster.reset(size);
                for &v in &vis.cards {
                    let _ = raster.claim(cam.to_screen(p.center(v)));
                }
                corner = minimap_corner(
                    &p,
                    &cam,
                    &vis.cards,
                    size,
                    Pt { x: 196., y: 128. },
                    12.,
                    36.,
                    [true; 4],
                    corner,
                );
            }
        });
    }

    /// ADR 1169: the minimap leaves the bottom right when cards are under it there, goes
    /// where none are, and does not hop back and forth while the view moves a little.
    #[test]
    fn the_minimap_sits_where_no_card_is() {
        let (m, p) = laid_out(40, 0);
        let size = Pt { x: 900., y: 500. };
        let mm = Pt { x: 196., y: 128. };
        let mut vis = Visible::default();
        let under = |cam: &Camera, vis: &Visible, c: Corner| {
            let r = c.rect(size, mm, 12., 36.);
            vis.cards
                .iter()
                .filter(|&&v| {
                    let k = p.card(v);
                    let at = cam.to_screen(Pt { x: k.x, y: k.y });
                    r.intersects(&Rect {
                        x: at.x,
                        y: at.y,
                        w: k.w * cam.zoom,
                        h: k.h * cam.zoom,
                    })
                })
                .count()
        };
        // A card right under the bottom-right corner, as when the view is panned so the
        // workers' column runs down the right side.
        let v = (m.len() - 1) as u32;
        let br = Corner::BottomRight.rect(size, mm, 12., 36.);
        let k = p.card(v);
        let cam = Camera {
            zoom: 1.,
            pan: Pt {
                x: br.x + 20. - k.x,
                y: br.y + 20. - k.y,
            },
        };
        cull(&m, &p, &cam, size, &mut vis);
        let c = minimap_corner(
            &p,
            &cam,
            &vis.cards,
            size,
            mm,
            12.,
            36.,
            [true; 4],
            Corner::BottomRight,
        );
        let at_bottom_right = under(&cam, &vis, Corner::BottomRight);
        assert!(at_bottom_right > 0, "cards under the bottom right");
        assert_ne!(c, Corner::BottomRight);
        let best = Corner::ALL
            .iter()
            .map(|&k| under(&cam, &vis, k))
            .min()
            .unwrap();
        assert_eq!(under(&cam, &vis, c), best, "{c:?}");
        // A clear corner is kept while it stays clear.
        assert_eq!(
            minimap_corner(&p, &cam, &vis.cards, size, mm, 12., 36., [true; 4], c),
            c
        );
        // No cards in view: the minimap stays where it is.
        let empty = Visible::default();
        for k in Corner::ALL {
            assert_eq!(
                minimap_corner(&p, &cam, &empty.cards, size, mm, 12., 36., [true; 4], k),
                k
            );
        }
        // A corner that is not allowed (the legend's) is left.
        let no_tl = [true, true, true, false];
        assert_ne!(
            minimap_corner(
                &p,
                &cam,
                &empty.cards,
                size,
                mm,
                12.,
                36.,
                no_tl,
                Corner::TopLeft
            ),
            Corner::TopLeft
        );
    }

    #[test]
    fn the_camera_round_trips_and_zooms_about_the_pointer() {
        let mut c = Camera::default();
        let at = Pt { x: 300., y: 200. };
        let w = c.to_world(at);
        c.zoom_at(1.7, at);
        let back = c.to_screen(w);
        assert!((back.x - at.x).abs() < 1e-3 && (back.y - at.y).abs() < 1e-3);
        c.zoom_at(1e6, at);
        assert_eq!(c.zoom, ZOOM_MAX);
    }

    #[test]
    fn arrows_follow_the_tree() {
        let (m, _) = laid_out(3, 0);
        let config = m
            .nodes
            .iter()
            .position(|n| n.label.as_ref() == "OtpLab.Config")
            .unwrap() as u32;
        let top = m.parent(config);
        let o = Orientation::LeftToRight;
        assert_eq!(step(&m, o, config, Dir::Left), Some(top));
        assert_eq!(step(&m, o, top, Dir::Right), Some(config));
        let next = step(&m, o, config, Dir::Down).unwrap();
        assert_eq!(m.nodes[next as usize].label.as_ref(), "OtpLab.WorkerSup");
        assert_eq!(step(&m, o, next, Dir::Up), Some(config));
        assert_eq!(step(&m, Orientation::TopDown, config, Dir::Up), Some(top));
    }

    #[test]
    fn clip_quad_keeps_the_part_on_screen() {
        let view = Rect {
            x: 0.,
            y: 0.,
            w: 100.,
            h: 100.,
        };
        let p = |x: f32, y: f32| Pt { x, y };
        // Wholly inside: unchanged.
        let inside = (p(10., 10.), p(50., 20.), p(90., 90.));
        assert_eq!(clip_quad(inside.0, inside.1, inside.2, view), Some(inside));
        // Wholly outside: below the view, and around its corner (the curve's box meets
        // the view, no chord does).
        assert_eq!(
            clip_quad(p(-50., 150.), p(-60., 400.), p(150., 400.), view),
            None
        );
        assert_eq!(
            clip_quad(p(-50., 50.), p(-50., -50.), p(50., -50.), view),
            None
        );
        // From inside to 100,000 px away: the kept curve starts at the same point, ends
        // just past the view, and lies on the original curve.
        let (a, c, b) = (p(50., 50.), p(50_000., 0.), p(100_000., 50.));
        let (q0, q1, q2) = clip_quad(a, c, b, view).expect("on screen");
        assert_eq!(q0, a);
        assert!(q2.x > 100. && q2.x < 100_000. / 32. + 100., "{q2:?}");
        // The kept curve's midpoint is the original's at the middle t.
        let t1 = 1. / 32.;
        let mid = |p0: Pt, c: Pt, p2: Pt, t: f32| {
            let u = 1. - t;
            Pt {
                x: u * u * p0.x + 2. * u * t * c.x + t * t * p2.x,
                y: u * u * p0.y + 2. * u * t * c.y + t * t * p2.y,
            }
        };
        let want = mid(a, c, b, t1 / 2.);
        let got = mid(q0, q1, q2, 0.5);
        assert!(
            (want.x - got.x).abs() < 0.01 && (want.y - got.y).abs() < 0.01,
            "{want:?} {got:?}"
        );
        // Passing across: both ends off screen, the middle kept.
        let (q0, _, q2) =
            clip_quad(p(-10_000., 50.), p(50., 50.), p(10_000., 50.), view).expect("crosses");
        assert!(q0.x > -10_000. && q0.x <= 0., "{q0:?}");
        assert!(q2.x < 10_000. && q2.x >= 100., "{q2:?}");
    }
}
