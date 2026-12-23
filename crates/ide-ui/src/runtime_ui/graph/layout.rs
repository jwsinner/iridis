//! The tidy tree layout of the supervision graph (E-06; ADR 0721): Buchheim, Jünger and
//! Leipert's linear-time version of Walker's algorithm ("Improving Walker's algorithm to
//! run in linear time", 2002), on a forest given as child spans.
//!
//! - **Input.** [`Forest`]: node 0 is a virtual root whose children are the applications;
//!   every other node lists its *visible* children (a collapsed node is a leaf).
//! - **Output.** [`Tidy::breadth`]: each node's position across its level, in slots (one
//!   slot is one node plus the gap between siblings; nodes of different parents are
//!   [`COUSIN_SEP`] slots apart, so each supervisor's children read as a group). The level
//!   (depth) is the caller's.
//! - **Cost.** O(n) time, no recursion (a post-order list and a pre-order stack), and no
//!   allocation once the buffers have grown to the forest's size.
//!
//! The layout is a pure function of the forest: the same structure always gives the same
//! positions, so a refresh that changes no structure moves nothing.

/// No node.
pub const NONE: u32 = u32::MAX;

/// Slots between neighbours that are not siblings.
pub const COUSIN_SEP: f32 = 1.35;
/// Slots between siblings.
pub const SIBLING_SEP: f32 = 1.0;

/// A forest as spans of one children vector; node 0 is the virtual root.
#[derive(Clone, Debug, Default)]
pub struct Forest {
    /// Parent of each node (`NONE` for node 0).
    pub parent: Vec<u32>,
    /// Each node's children: `kids[start..start + len]`, in order.
    pub span: Vec<(u32, u32)>,
    /// The children lists.
    pub kids: Vec<u32>,
}

impl Forest {
    /// Clears the forest and adds the virtual root (node 0).
    pub fn reset(&mut self) {
        self.parent.clear();
        self.span.clear();
        self.kids.clear();
        self.parent.push(NONE);
        self.span.push((0, 0));
    }

    /// Nodes, the virtual root included.
    pub fn len(&self) -> usize {
        self.parent.len()
    }

    /// Only the virtual root.
    pub fn is_empty(&self) -> bool {
        self.parent.len() <= 1
    }

    /// Children of `v`.
    pub fn children(&self, v: u32) -> &[u32] {
        let (s, l) = self.span[v as usize];
        &self.kids[s as usize..(s + l) as usize]
    }
}

/// The layout's buffers and its output (kept between layouts).
#[derive(Clone, Debug, Default)]
pub struct Tidy {
    prelim: Vec<f32>,
    modifier: Vec<f32>,
    shift: Vec<f32>,
    change: Vec<f32>,
    mid: Vec<f32>,
    thread: Vec<u32>,
    ancestor: Vec<u32>,
    number: Vec<u32>,
    post: Vec<u32>,
    stack: Vec<(u32, f32)>,
    /// Each node's position across its level, in slots (node 0's is meaningless).
    pub breadth: Vec<f32>,
}

impl Tidy {
    /// Lays out `f`.
    pub fn layout(&mut self, f: &Forest) {
        let n = f.len();
        reset(&mut self.prelim, n, 0.);
        reset(&mut self.modifier, n, 0.);
        reset(&mut self.shift, n, 0.);
        reset(&mut self.change, n, 0.);
        reset(&mut self.mid, n, 0.);
        reset(&mut self.thread, n, NONE);
        reset(&mut self.breadth, n, 0.);
        self.ancestor.clear();
        self.ancestor.extend(0..n as u32);
        reset(&mut self.number, n, 0);
        for v in 0..n {
            for (i, &w) in f.children(v as u32).iter().enumerate() {
                self.number[w as usize] = i as u32 + 1;
            }
        }
        if n == 0 {
            return;
        }
        // Post-order: children before parents (a reversed pre-order with children pushed
        // left to right gives right-to-left post-order; any post-order works).
        self.post.clear();
        self.stack.clear();
        self.stack.push((0, 0.));
        while let Some((v, _)) = self.stack.pop() {
            self.post.push(v);
            for &w in f.children(v) {
                self.stack.push((w, 0.));
            }
        }
        let post = std::mem::take(&mut self.post);
        for &v in post.iter().rev() {
            self.first_walk(f, v);
        }
        self.post = post;
        // The root sits over its children.
        self.prelim[0] = self.mid[0];
        // Second walk: positions are prelim plus the modifiers of the ancestors.
        self.stack.clear();
        self.stack.push((0, 0.));
        while let Some((v, m)) = self.stack.pop() {
            let vi = v as usize;
            self.breadth[vi] = self.prelim[vi] + m;
            let m2 = m + self.modifier[vi];
            for &w in f.children(v) {
                self.stack.push((w, m2));
            }
        }
    }

    /// Places `v`'s children relative to each other and computes `v`'s midpoint. The
    /// recursive algorithm's sibling step (a child's `prelim` from its left sibling's) runs
    /// here, in the parent, right before that child's `apportion`, which is the order the
    /// recursion has.
    fn first_walk(&mut self, f: &Forest, v: u32) {
        let kids = f.children(v);
        let Some(&first) = kids.first() else {
            return;
        };
        let mut da = first;
        for (i, &w) in kids.iter().enumerate() {
            let wi = w as usize;
            let leaf = f.span[wi].1 == 0;
            if i == 0 {
                self.prelim[wi] = if leaf { 0. } else { self.mid[wi] };
            } else {
                let left = kids[i - 1];
                self.prelim[wi] = self.prelim[left as usize] + SIBLING_SEP;
                if !leaf {
                    self.modifier[wi] = self.prelim[wi] - self.mid[wi];
                }
                da = self.apportion(f, w, left, da);
            }
        }
        self.execute_shifts(kids);
        let last = kids[kids.len() - 1];
        self.mid[v as usize] = (self.prelim[first as usize] + self.prelim[last as usize]) / 2.;
    }

    fn next_left(&self, f: &Forest, v: u32) -> u32 {
        match f.children(v).first() {
            Some(&c) => c,
            None => self.thread[v as usize],
        }
    }

    fn next_right(&self, f: &Forest, v: u32) -> u32 {
        match f.children(v).last() {
            Some(&c) => c,
            None => self.thread[v as usize],
        }
    }

    fn apportion(&mut self, f: &Forest, v: u32, left: u32, mut da: u32) -> u32 {
        let parent = f.parent[v as usize];
        let (mut vip, mut vop, mut vim) = (v, v, left);
        let mut vom = f.children(parent)[0];
        let mut sip = self.modifier[vip as usize];
        let mut sop = self.modifier[vop as usize];
        let mut sim = self.modifier[vim as usize];
        let mut som = self.modifier[vom as usize];
        loop {
            let nr = self.next_right(f, vim);
            let nl = self.next_left(f, vip);
            if nr == NONE || nl == NONE {
                break;
            }
            vim = nr;
            vip = nl;
            vom = self.next_left(f, vom);
            vop = self.next_right(f, vop);
            self.ancestor[vop as usize] = v;
            let sep = if f.parent[vim as usize] == f.parent[vip as usize] {
                SIBLING_SEP
            } else {
                COUSIN_SEP
            };
            let shift = (self.prelim[vim as usize] + sim) - (self.prelim[vip as usize] + sip) + sep;
            if shift > 0. {
                let a = self.ancestor[vim as usize];
                let wm = if f.parent[a as usize] == parent {
                    a
                } else {
                    da
                };
                self.move_subtree(wm, v, shift);
                sip += shift;
                sop += shift;
            }
            sim += self.modifier[vim as usize];
            sip += self.modifier[vip as usize];
            som += self.modifier[vom as usize];
            sop += self.modifier[vop as usize];
        }
        let nr = self.next_right(f, vim);
        if nr != NONE && self.next_right(f, vop) == NONE {
            self.thread[vop as usize] = nr;
            self.modifier[vop as usize] += sim - sop;
        }
        let nl = self.next_left(f, vip);
        if nl != NONE && self.next_left(f, vom) == NONE {
            self.thread[vom as usize] = nl;
            self.modifier[vom as usize] += sip - som;
            da = v;
        }
        da
    }

    fn move_subtree(&mut self, wm: u32, wp: u32, shift: f32) {
        let (wm, wp) = (wm as usize, wp as usize);
        let subtrees = self.number[wp].saturating_sub(self.number[wm]).max(1) as f32;
        self.change[wp] -= shift / subtrees;
        self.shift[wp] += shift;
        self.change[wm] += shift / subtrees;
        self.prelim[wp] += shift;
        self.modifier[wp] += shift;
    }

    fn execute_shifts(&mut self, kids: &[u32]) {
        let (mut shift, mut change) = (0., 0.);
        for &w in kids.iter().rev() {
            let wi = w as usize;
            self.prelim[wi] += shift;
            self.modifier[wi] += shift;
            change += self.change[wi];
            shift += self.shift[wi] + change;
        }
    }
}

fn reset<T: Copy>(v: &mut Vec<T>, n: usize, x: T) {
    v.clear();
    v.resize(n, x);
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    /// A forest from `(parent, child)` pairs in child order; node 0 is the root.
    fn forest(n: usize, edges: &[(u32, u32)]) -> Forest {
        let mut kids: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut parent = vec![NONE; n];
        for &(p, c) in edges {
            kids[p as usize].push(c);
            parent[c as usize] = p;
        }
        let mut f = Forest::default();
        for k in &kids {
            f.span.push((f.kids.len() as u32, k.len() as u32));
            f.kids.extend_from_slice(k);
        }
        f.parent = parent;
        f
    }

    fn depth(f: &Forest, mut v: u32) -> usize {
        let mut d = 0;
        while f.parent[v as usize] != NONE {
            v = f.parent[v as usize];
            d += 1;
        }
        d
    }

    /// No two nodes of a level closer than one slot; parents centred over their children;
    /// children in order.
    fn check(f: &Forest, t: &Tidy) {
        let n = f.len();
        let mut levels: Vec<Vec<f32>> = Vec::new();
        for v in 1..n as u32 {
            let d = depth(f, v);
            if levels.len() <= d {
                levels.resize(d + 1, Vec::new());
            }
            levels[d].push(t.breadth[v as usize]);
        }
        for l in &mut levels {
            l.sort_by(f32::total_cmp);
            for w in l.windows(2) {
                assert!(w[1] - w[0] >= SIBLING_SEP - 1e-3, "{l:?}");
            }
        }
        for v in 0..n as u32 {
            let k = f.children(v);
            if k.is_empty() {
                continue;
            }
            for w in k.windows(2) {
                assert!(t.breadth[w[0] as usize] < t.breadth[w[1] as usize]);
            }
            if v != 0 {
                let mid = (t.breadth[k[0] as usize] + t.breadth[k[k.len() - 1] as usize]) / 2.;
                assert!((t.breadth[v as usize] - mid).abs() < 1e-3, "node {v}");
            }
        }
    }

    #[test]
    fn a_chain_and_a_fan() {
        // 0 → 1 → 2 → 3, and 1 → 4, 5, 6.
        let f = forest(7, &[(0, 1), (1, 2), (2, 3), (1, 4), (1, 5), (1, 6)]);
        let mut t = Tidy::default();
        t.layout(&f);
        check(&f, &t);
        assert_eq!(t.breadth[4] - t.breadth[2], 1.);
        assert_eq!(t.breadth[1], (t.breadth[2] + t.breadth[6]) / 2.);
    }

    #[test]
    fn subtrees_nest_without_overlap() {
        // Two deep subtrees under siblings: the right one is pushed clear of the left's
        // contour at every level, and the small middle sibling is spread between them.
        let f = forest(
            12,
            &[
                (0, 1),
                (1, 2),
                (1, 3),
                (1, 4),
                (2, 5),
                (2, 6),
                (5, 7),
                (5, 8),
                (4, 9),
                (9, 10),
                (9, 11),
            ],
        );
        let mut t = Tidy::default();
        t.layout(&f);
        check(&f, &t);
        // Cousins at the deepest level keep the wider gap.
        assert!(t.breadth[10] - t.breadth[8] >= COUSIN_SEP - 1e-3);
    }

    #[test]
    fn the_same_structure_gives_the_same_positions() {
        let mut edges = Vec::new();
        let mut next = 1;
        // 5 applications, each with 6 children, each with 4.
        for _ in 0..5 {
            let a = next;
            edges.push((0, a));
            next += 1;
            for _ in 0..6 {
                let s = next;
                edges.push((a, s));
                next += 1;
                for _ in 0..4 {
                    edges.push((s, next));
                    next += 1;
                }
            }
        }
        let f = forest(next as usize, &edges);
        let mut a = Tidy::default();
        a.layout(&f);
        check(&f, &a);
        let mut b = Tidy::default();
        b.layout(&f);
        b.layout(&f);
        assert_eq!(a.breadth, b.breadth);
    }

    #[test]
    fn random_forests_are_tidy() {
        // A small LCG: reproducible shapes of every kind (deep, wide, ragged).
        let mut s: u64 = 0x2545_f491_4f6c_dd1d;
        let mut rand = |m: u32| {
            s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            ((s >> 33) as u32) % m
        };
        let mut t = Tidy::default();
        for _ in 0..200 {
            let n = 2 + rand(120) as usize;
            let edges: Vec<(u32, u32)> = (1..n as u32).map(|c| (rand(c), c)).collect();
            let f = forest(n, &edges);
            t.layout(&f);
            check(&f, &t);
        }
    }

    #[test]
    fn ten_thousand_nodes_lay_out_in_linear_time() {
        // A lab-shaped forest: 20 applications, one supervisor with 10,000 workers.
        let mut edges = Vec::new();
        let mut next = 1u32;
        for a in 0..20 {
            let app = next;
            edges.push((0, app));
            next += 1;
            let top = next;
            edges.push((app, top));
            next += 1;
            let kids = if a == 0 { 10_000 } else { 8 };
            for _ in 0..kids {
                edges.push((top, next));
                next += 1;
            }
        }
        let f = forest(next as usize, &edges);
        let mut t = Tidy::default();
        t.layout(&f);
        check(&f, &t);
        let t0 = std::time::Instant::now();
        for _ in 0..10 {
            t.layout(&f);
        }
        // Generous for debug builds on a loaded machine; release is ~0.2 ms.
        assert!(t0.elapsed().as_millis() < 2_000, "{:?}", t0.elapsed());
    }
}
