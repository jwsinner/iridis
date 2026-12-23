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
        let (mut x, mut y) = match orientation {
            Orientation::LeftToRight => (level * (CARD_W + LEVEL_GAP_LTR), slot * SLOT_LTR),
            Orientation::TopDown => (slot * SLOT_TD, level * (CARD_H + LEVEL_GAP_TD)),
        };
        let parent = model.parent(v as u32);
        // Parents come first (breadth-first indices), so their offset is final.
        let (mut ox, mut oy) = if parent == NONE || parent == 0 {
            (0., 0.)
        } else {
            let p = parent as usize;
            (
                out.x[p] - tidy_x(model, tidy, orientation, p),
                out.y[p] - tidy_y(model, tidy, orientation, p),
            )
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

fn tidy_x(model: &GraphModel, tidy: &Tidy, o: Orientation, v: usize) -> f32 {
    let level = f32::from(model.nodes[v].depth.saturating_sub(1));
    let slot = tidy.breadth.get(v).copied().unwrap_or(0.);
    match o {
        Orientation::LeftToRight => level * (CARD_W + LEVEL_GAP_LTR),
        Orientation::TopDown => slot * SLOT_TD,
    }
}

fn tidy_y(model: &GraphModel, tidy: &Tidy, o: Orientation, v: usize) -> f32 {
    let level = f32::from(model.nodes[v].depth.saturating_sub(1));
    let slot = tidy.breadth.get(v).copied().unwrap_or(0.);
    match o {
        Orientation::LeftToRight => slot * SLOT_LTR,
        Orientation::TopDown => level * (CARD_H + LEVEL_GAP_TD),
    }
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
    pub fn to_screen(&self, p: Pt) -> Pt {
        Pt {
            x: p.x * self.zoom + self.pan.x,
            y: p.y * self.zoom + self.pan.y,
        }
    }

    pub fn to_world(&self, p: Pt) -> Pt {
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
            }
        });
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
}
