//! The editor groups' layout (B-08; ADR 0770): a tree of splits whose leaves are groups,
//! each split dividing its rectangle along one axis by fractions that sum to one.
//!
//! Pure data, no GPUI: splitting, closing, resizing, the neighbour in a direction (Ctrl+K
//! arrows, `<C-w>hjkl`), and the session encoding (`editor-groups` layout line, ADR 0775).
//! `Editors` owns one [`Layout`] and the groups' tabs (`split.rs`).

/// A group's id: stable while it exists, never reused within a window.
pub type GroupId = u32;

/// How a split lays out its children.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side (Split Right, `:vsp`).
    Row,
    /// Stacked (Split Down, `:sp`).
    Column,
}

/// A direction from a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Left,
    Right,
    Up,
    Down,
}

impl Dir {
    /// The axis a split in this direction uses, and whether the new child comes after.
    pub fn axis(self) -> (Axis, bool) {
        match self {
            Dir::Left => (Axis::Row, false),
            Dir::Right => (Axis::Row, true),
            Dir::Up => (Axis::Column, false),
            Dir::Down => (Axis::Column, true),
        }
    }
}

/// One node of the tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A group.
    Leaf(GroupId),
    /// Children along `axis`, each with its fraction of the split (they sum to 1).
    Split {
        axis: Axis,
        children: Vec<(f32, Node)>,
    },
}

/// A rectangle in the unit square (the editor area is 1 × 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What the session keeps per group (ADR 0775): its tab count, the active tab and how many
/// tabs at its start are pinned. The tabs themselves are the session's documents, group
/// after group in [`Layout::leaves`] order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LeafInfo {
    pub tabs: usize,
    pub active: usize,
    pub pinned: usize,
}

/// The tree of groups.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    root: Node,
}

impl Layout {
    /// One group.
    pub fn single(id: GroupId) -> Layout {
        Layout {
            root: Node::Leaf(id),
        }
    }

    /// The root node (for rendering).
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The groups in reading order (depth first: left to right, top to bottom). Ctrl+1/2/3
    /// and the session count groups in this order.
    pub fn leaves(&self) -> Vec<GroupId> {
        let mut out = Vec::new();
        fn walk(n: &Node, out: &mut Vec<GroupId>) {
            match n {
                Node::Leaf(id) => out.push(*id),
                Node::Split { children, .. } => {
                    for (_, c) in children {
                        walk(c, out);
                    }
                }
            }
        }
        walk(&self.root, &mut out);
        out
    }

    /// Puts `new` beside `target` in `dir`, taking half of `target`'s space. A split along
    /// the same axis gets one more child; otherwise `target` becomes a two-child split.
    /// Returns false when `target` is not in the layout.
    pub fn split(&mut self, target: GroupId, dir: Dir, new: GroupId) -> bool {
        let (axis, after) = dir.axis();
        fn go(n: &mut Node, target: GroupId, axis: Axis, after: bool, new: GroupId) -> bool {
            match n {
                Node::Leaf(id) if *id == target => {
                    let old = Node::Leaf(*id);
                    let fresh = Node::Leaf(new);
                    let children = if after {
                        vec![(0.5, old), (0.5, fresh)]
                    } else {
                        vec![(0.5, fresh), (0.5, old)]
                    };
                    *n = Node::Split { axis, children };
                    true
                }
                Node::Leaf(_) => false,
                Node::Split { axis: a, children } => {
                    let same = *a == axis;
                    if same
                        && let Some(i) = children
                            .iter()
                            .position(|(_, c)| matches!(c, Node::Leaf(id) if *id == target))
                    {
                        let half = children[i].0 / 2.0;
                        children[i].0 = half;
                        let at = if after { i + 1 } else { i };
                        children.insert(at, (half, Node::Leaf(new)));
                        return true;
                    }
                    children
                        .iter_mut()
                        .any(|(_, c)| go(c, target, axis, after, new))
                }
            }
        }
        go(&mut self.root, target, axis, after, new)
    }

    /// Removes group `id`; its space goes to its neighbours in proportion, and a split left
    /// with one child is replaced by it. The last group cannot be removed (false).
    pub fn remove(&mut self, id: GroupId) -> bool {
        if matches!(self.root, Node::Leaf(_)) {
            return false;
        }
        fn go(n: &mut Node, id: GroupId) -> bool {
            let Node::Split { children, .. } = n else {
                return false;
            };
            if let Some(i) = children
                .iter()
                .position(|(_, c)| matches!(c, Node::Leaf(g) if *g == id))
            {
                children.remove(i);
                normalize(children);
                if children.len() == 1 {
                    let (_, only) = children.remove(0);
                    *n = only;
                }
                return true;
            }
            let found = children.iter_mut().any(|(_, c)| go(c, id));
            if found {
                // A child split that collapsed into a split along our own axis merges in.
                flatten(n);
            }
            found
        }
        go(&mut self.root, id)
    }

    /// Each group's rectangle in the unit square.
    pub fn rects(&self) -> Vec<(GroupId, Rect)> {
        let mut out = Vec::new();
        fn walk(n: &Node, r: Rect, out: &mut Vec<(GroupId, Rect)>) {
            match n {
                Node::Leaf(id) => out.push((*id, r)),
                Node::Split { axis, children } => {
                    let mut at = 0.0;
                    for (f, c) in children {
                        let cr = match axis {
                            Axis::Row => Rect {
                                x: r.x + at * r.w,
                                w: f * r.w,
                                ..r
                            },
                            Axis::Column => Rect {
                                y: r.y + at * r.h,
                                h: f * r.h,
                                ..r
                            },
                        };
                        walk(c, cr, out);
                        at += f;
                    }
                }
            }
        }
        let unit = Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        walk(&self.root, unit, &mut out);
        out
    }

    /// The group next to `from` in `dir`: of those whose edge touches `from`'s on that side
    /// and that overlap it across, the one overlapping most (then the nearer to its middle).
    pub fn neighbor(&self, from: GroupId, dir: Dir) -> Option<GroupId> {
        const EPS: f32 = 1e-4;
        let rects = self.rects();
        let a = rects.iter().find(|(id, _)| *id == from)?.1;
        let mut best: Option<(f32, f32, GroupId)> = None;
        for (id, b) in &rects {
            if *id == from {
                continue;
            }
            let touches = match dir {
                Dir::Left => (b.x + b.w - a.x).abs() < EPS,
                Dir::Right => (a.x + a.w - b.x).abs() < EPS,
                Dir::Up => (b.y + b.h - a.y).abs() < EPS,
                Dir::Down => (a.y + a.h - b.y).abs() < EPS,
            };
            if !touches {
                continue;
            }
            let (lo, hi, blo, bhi) = match dir {
                Dir::Left | Dir::Right => (a.y, a.y + a.h, b.y, b.y + b.h),
                Dir::Up | Dir::Down => (a.x, a.x + a.w, b.x, b.x + b.w),
            };
            let overlap = hi.min(bhi) - lo.max(blo);
            if overlap <= EPS {
                continue;
            }
            let dist = ((lo + hi) / 2.0 - (blo + bhi) / 2.0).abs();
            let better = match best {
                None => true,
                Some((o, d, _)) => overlap > o + EPS || ((overlap - o).abs() <= EPS && dist < d),
            };
            if better {
                best = Some((overlap, dist, *id));
            }
        }
        best.map(|(_, _, id)| id)
    }

    /// Moves the boundary after child `boundary` of the split at `path` (child indices from
    /// the root) to `at` (0..1 along that split), changing only the two children beside
    /// it, each kept at `min` or more. Returns whether anything changed.
    pub fn resize(&mut self, path: &[usize], boundary: usize, at: f32, min: f32) -> bool {
        let mut n = &mut self.root;
        for &i in path {
            let Node::Split { children, .. } = n else {
                return false;
            };
            let Some((_, c)) = children.get_mut(i) else {
                return false;
            };
            n = c;
        }
        let Node::Split { children, .. } = n else {
            return false;
        };
        if boundary + 1 >= children.len() || !at.is_finite() {
            return false;
        }
        let start: f32 = children[..boundary].iter().map(|(f, _)| f).sum();
        let span = children[boundary].0 + children[boundary + 1].0;
        let min = min.clamp(0.0, span / 2.0);
        let first = (at - start).clamp(min, span - min);
        if (children[boundary].0 - first).abs() < 1e-6 {
            return false;
        }
        children[boundary].0 = first;
        children[boundary + 1].0 = span - first;
        true
    }

    /// Gives every child of every split an equal share (Vim's `<C-w>=`).
    pub fn equalize(&mut self) {
        fn go(n: &mut Node) {
            if let Node::Split { children, .. } = n {
                let f = 1.0 / children.len() as f32;
                for (cf, c) in children.iter_mut() {
                    *cf = f;
                    go(c);
                }
            }
        }
        go(&mut self.root);
    }

    /// The session form (ADR 0775): `1 <focused leaf index> <node>`, where a node is
    /// `g <tabs> <active> <pinned>` or `h|v <children> (<fraction> <node>)*` (`h`: side by
    /// side). Fractions have four decimals.
    pub fn encode(&self, focused: GroupId, info: impl Fn(GroupId) -> LeafInfo) -> String {
        let focus = self
            .leaves()
            .iter()
            .position(|g| *g == focused)
            .unwrap_or(0);
        let mut out = format!("1 {focus}");
        fn go(n: &Node, info: &dyn Fn(GroupId) -> LeafInfo, out: &mut String) {
            use std::fmt::Write as _;
            match n {
                Node::Leaf(id) => {
                    let i = info(*id);
                    let _ = write!(out, " g {} {} {}", i.tabs, i.active, i.pinned);
                }
                Node::Split { axis, children } => {
                    let a = match axis {
                        Axis::Row => 'h',
                        Axis::Column => 'v',
                    };
                    let _ = write!(out, " {a} {}", children.len());
                    for (f, c) in children {
                        let _ = write!(out, " {f:.4}");
                        go(c, info, out);
                    }
                }
            }
        }
        go(&self.root, &info, &mut out);
        out
    }

    /// Parses [`Self::encode`]'s form, numbering the groups `first..` in leaf order.
    /// Returns the layout, the focused group and each group's [`LeafInfo`] in leaf order;
    /// `None` for anything malformed (the caller then restores one group).
    pub fn decode(s: &str, first: GroupId) -> Option<(Layout, GroupId, Vec<LeafInfo>)> {
        let mut it = s.split_ascii_whitespace();
        if it.next()? != "1" {
            return None;
        }
        let focus: usize = it.next()?.parse().ok()?;
        let mut infos = Vec::new();
        fn node<'a>(
            it: &mut impl Iterator<Item = &'a str>,
            next: &mut GroupId,
            infos: &mut Vec<LeafInfo>,
            depth: usize,
        ) -> Option<Node> {
            if depth > 16 {
                return None;
            }
            match it.next()? {
                "g" => {
                    let mut num = || -> Option<usize> { it.next()?.parse().ok() };
                    let (tabs, active, pinned) = (num()?, num()?, num()?);
                    if tabs == 0 || active >= tabs || pinned > tabs {
                        return None;
                    }
                    infos.push(LeafInfo {
                        tabs,
                        active,
                        pinned,
                    });
                    let id = *next;
                    *next += 1;
                    Some(Node::Leaf(id))
                }
                a @ ("h" | "v") => {
                    let axis = if a == "h" { Axis::Row } else { Axis::Column };
                    let n: usize = it.next()?.parse().ok()?;
                    if !(2..=64).contains(&n) {
                        return None;
                    }
                    let mut children = Vec::with_capacity(n);
                    for _ in 0..n {
                        let f: f32 = it.next()?.parse().ok()?;
                        if !f.is_finite() || f <= 0.0 {
                            return None;
                        }
                        children.push((f, node(it, next, infos, depth + 1)?));
                    }
                    normalize(&mut children);
                    Some(Node::Split { axis, children })
                }
                _ => None,
            }
        }
        let mut next = first;
        let root = node(&mut it, &mut next, &mut infos, 0)?;
        if it.next().is_some() || focus >= infos.len() {
            return None;
        }
        let layout = Layout { root };
        let focused = layout.leaves()[focus];
        Some((layout, focused, infos))
    }
}

/// Scales `children`'s fractions to sum to 1.
fn normalize(children: &mut [(f32, Node)]) {
    let sum: f32 = children.iter().map(|(f, _)| *f).sum();
    if sum > 0.0 && sum.is_finite() {
        for (f, _) in children.iter_mut() {
            *f /= sum;
        }
    } else {
        let f = 1.0 / children.len().max(1) as f32;
        for (cf, _) in children.iter_mut() {
            *cf = f;
        }
    }
}

/// Merges children that are splits along `n`'s own axis into `n` (after a removal turned
/// a grandchild split into a child).
fn flatten(n: &mut Node) {
    let Node::Split { axis, children } = n else {
        return;
    };
    if !children
        .iter()
        .any(|(_, c)| matches!(c, Node::Split { axis: a, .. } if a == axis))
    {
        return;
    }
    let old = std::mem::take(children);
    for (f, c) in old {
        match c {
            Node::Split {
                axis: a,
                children: inner,
            } if a == *axis => {
                for (g, gc) in inner {
                    children.push((f * g, gc));
                }
            }
            c => children.push((f, c)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Axis, Dir, Layout, LeafInfo, Node};

    fn info(_: u32) -> LeafInfo {
        LeafInfo {
            tabs: 1,
            active: 0,
            pinned: 0,
        }
    }

    #[test]
    fn split_right_then_down_then_neighbours() {
        let mut l = Layout::single(1);
        assert!(l.split(1, Dir::Right, 2));
        assert!(l.split(2, Dir::Down, 3));
        assert!(l.split(1, Dir::Right, 4));
        // 1 | 4 | (2 over 3)
        assert_eq!(l.leaves(), vec![1, 4, 2, 3]);
        let Node::Split { axis, children } = l.root() else {
            panic!()
        };
        assert_eq!(*axis, Axis::Row);
        let fr: Vec<f32> = children.iter().map(|(f, _)| *f).collect();
        assert_eq!(fr, vec![0.25, 0.25, 0.5]);
        assert_eq!(l.neighbor(1, Dir::Right), Some(4));
        assert_eq!(l.neighbor(4, Dir::Right), Some(2));
        assert_eq!(l.neighbor(3, Dir::Up), Some(2));
        assert_eq!(l.neighbor(3, Dir::Left), Some(4));
        assert_eq!(l.neighbor(1, Dir::Left), None);
        assert_eq!(l.neighbor(2, Dir::Down), Some(3));
        assert!(!l.split(9, Dir::Left, 5));
    }

    #[test]
    fn remove_collapses_and_merges() {
        let mut l = Layout::single(1);
        l.split(1, Dir::Right, 2);
        l.split(2, Dir::Down, 3);
        l.split(3, Dir::Right, 4);
        // 1 | (2 over (3 | 4)): removing 2 leaves 1 | (3 | 4), merged into one row.
        assert!(l.remove(2));
        assert_eq!(l.leaves(), vec![1, 3, 4]);
        let Node::Split { axis, children } = l.root() else {
            panic!()
        };
        assert_eq!(*axis, Axis::Row);
        assert_eq!(children.len(), 3);
        let sum: f32 = children.iter().map(|(f, _)| f).sum();
        assert!((sum - 1.0).abs() < 1e-5);
        assert!(l.remove(3));
        assert!(l.remove(4));
        assert_eq!(l, Layout::single(1));
        assert!(!l.remove(1));
    }

    #[test]
    fn resize_moves_one_boundary_and_keeps_a_minimum() {
        let mut l = Layout::single(1);
        l.split(1, Dir::Right, 2);
        l.split(2, Dir::Right, 3);
        // fractions 0.5, 0.25, 0.25
        assert!(l.resize(&[], 1, 0.9, 0.05));
        let Node::Split { children, .. } = l.root() else {
            panic!()
        };
        let fr: Vec<f32> = children.iter().map(|(f, _)| *f).collect();
        assert!((fr[0] - 0.5).abs() < 1e-5);
        assert!((fr[1] - 0.4).abs() < 1e-5);
        assert!((fr[2] - 0.1).abs() < 1e-5);
        assert!(l.resize(&[], 0, -3.0, 0.05));
        let Node::Split { children, .. } = l.root() else {
            panic!()
        };
        assert!((children[0].0 - 0.05).abs() < 1e-5);
        assert!(!l.resize(&[], 2, 0.5, 0.05));
        assert!(!l.resize(&[7], 0, 0.5, 0.05));
        l.equalize();
        let Node::Split { children, .. } = l.root() else {
            panic!()
        };
        assert!(children.iter().all(|(f, _)| (*f - 1.0 / 3.0).abs() < 1e-5));
    }

    #[test]
    fn encode_decode_round_trip() {
        let mut l = Layout::single(1);
        l.split(1, Dir::Right, 2);
        l.split(2, Dir::Down, 3);
        l.resize(&[], 0, 0.3, 0.05);
        let s = l.encode(3, |g| LeafInfo {
            tabs: g as usize,
            active: g as usize - 1,
            pinned: 1,
        });
        assert_eq!(
            s,
            "1 2 h 2 0.3000 g 1 0 1 0.7000 v 2 0.5000 g 2 1 1 0.5000 g 3 2 1"
        );
        let (back, focused, infos) = Layout::decode(&s, 10).unwrap();
        assert_eq!(back.leaves(), vec![10, 11, 12]);
        assert_eq!(focused, 12);
        assert_eq!(infos.iter().map(|i| i.tabs).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(back.encode(12, |_| info(0)).len(), l.encode(3, info).len());
        let one = Layout::single(5).encode(5, info);
        assert_eq!(one, "1 0 g 1 0 0");
        assert!(Layout::decode(&one, 1).is_some());
    }

    #[test]
    fn decode_rejects_malformed() {
        for bad in [
            "",
            "2 0 g 1 0 0",
            "1 1 g 1 0 0",
            "1 0 g 0 0 0",
            "1 0 g 2 2 0",
            "1 0 g 1 0 2",
            "1 0 h 1 1.0 g 1 0 0",
            "1 0 h 2 0.5 g 1 0 0",
            "1 0 h 2 0.5 g 1 0 0 nan g 1 0 0",
            "1 0 h 2 0.5 g 1 0 0 0.5 g 1 0 0 extra",
            "1 0 x",
        ] {
            assert!(Layout::decode(bad, 1).is_none(), "{bad:?}");
        }
    }
}
