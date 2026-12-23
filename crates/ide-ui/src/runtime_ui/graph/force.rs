//! The links-and-monitors overlay's small force layout (E-06; ADRs 0711, 0726): only for the
//! selected node's neighbourhood. Nodes of the tree stay where the tidy layout put them;
//! processes outside it (a linked port owner, an unsupervised process) are placed around
//! the selected node by springs and repulsion, a few dozen nodes for a fixed number of
//! steps: O(k²) on a k of at most [`MAX_SATELLITES`].

use super::scene::Pt;

/// At most this many processes outside the tree are drawn around a node.
pub const MAX_SATELLITES: usize = 24;
/// Rest length of a satellite's spring to the centre, in world units.
const REST: f32 = 190.;
const STEPS: usize = 120;

/// Positions for `n` satellites around `center`, kept away from `fixed` (other nodes in
/// view, by centre). Deterministic: the same inputs give the same places.
pub fn place(center: Pt, n: usize, fixed: &[Pt], out: &mut Vec<Pt>) {
    out.clear();
    let n = n.min(MAX_SATELLITES);
    // Start on a circle, from the top, clockwise.
    for i in 0..n {
        let a = std::f32::consts::TAU * i as f32 / n.max(1) as f32 - std::f32::consts::FRAC_PI_2;
        out.push(Pt {
            x: center.x + REST * a.cos(),
            y: center.y + REST * a.sin(),
        });
    }
    let mut force = vec![Pt::default(); n];
    for step in 0..STEPS {
        let cool = 1. - step as f32 / STEPS as f32;
        for f in force.iter_mut() {
            *f = Pt::default();
        }
        for i in 0..n {
            let p = out[i];
            // Spring to the centre.
            let (dx, dy) = (p.x - center.x, p.y - center.y);
            let d = (dx * dx + dy * dy).sqrt().max(1.);
            let k = (d - REST) / d * 0.2;
            force[i].x -= dx * k;
            force[i].y -= dy * k;
            // Repulsion from the other satellites and the fixed nodes.
            let mut push = |q: Pt, strength: f32| {
                let (rx, ry) = (p.x - q.x, p.y - q.y);
                let d2 = (rx * rx + ry * ry).max(25.);
                let s = strength / d2;
                force[i].x += rx * s;
                force[i].y += ry * s;
            };
            for (j, q) in out.iter().enumerate() {
                if j != i {
                    push(*q, 700.);
                }
            }
            push(center, 1_000.);
            for q in fixed {
                push(*q, 400.);
            }
        }
        for i in 0..n {
            let (fx, fy) = (force[i].x.clamp(-30., 30.), force[i].y.clamp(-30., 30.));
            out[i].x += fx * cool;
            out[i].y += fy * cool;
        }
    }
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn satellites_spread_around_the_node_and_stay_close() {
        let c = Pt { x: 100., y: 100. };
        let mut out = Vec::new();
        place(c, 8, &[Pt { x: 400., y: 100. }], &mut out);
        assert_eq!(out.len(), 8);
        for (i, p) in out.iter().enumerate() {
            let d = ((p.x - c.x).powi(2) + (p.y - c.y).powi(2)).sqrt();
            assert!((80. ..400.).contains(&d), "{i}: {d}");
            for q in &out[i + 1..] {
                let e = ((p.x - q.x).powi(2) + (p.y - q.y).powi(2)).sqrt();
                assert!(e > 40., "{e}");
            }
        }
        let mut again = Vec::new();
        place(c, 8, &[Pt { x: 400., y: 100. }], &mut again);
        assert_eq!(out, again);
        place(c, 500, &[], &mut out);
        assert_eq!(out.len(), MAX_SATELLITES);
    }
}
