//! Bounded greedy O((N+M)·D) diff (E. W. Myers, "An O(ND) Difference Algorithm and Its
//! Variations", Algorithmica 1(2), 1986, §2–3) over line hashes, for the marker engine's
//! small re-diff windows.
//!
//! Written from the paper. All buffers live in [`Myers`] and are reused, so a diff of a
//! window that fits the bounds allocates nothing once the buffers have grown. When the
//! edit distance exceeds [`Myers::MAX_D`], the caller gets `false` and treats the window as
//! one replaced block (still a correct diff, only a coarser one).

/// A run of changed lines: `a` lines of the old side replaced by `b` lines of the new side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Run {
    pub a_start: u32,
    pub a_end: u32,
    pub b_start: u32,
    pub b_end: u32,
}

/// Reusable diff buffers.
#[derive(Default, Debug)]
pub(crate) struct Myers {
    /// `V` arrays of every step `d`, `2d + 1` entries each, starting at `d²`.
    trace: Vec<i32>,
    v: Vec<i32>,
    removed: Vec<bool>,
    added: Vec<bool>,
}

impl Myers {
    /// Largest edit distance searched; the trace then holds at most `(MAX_D + 1)²` values
    /// (66,049 `i32`, 264 KB).
    pub(crate) const MAX_D: usize = 256;

    /// A side this short is matched in order instead of searched.
    const SMALL_SIDE: usize = 8;
    /// ... when the other side is longer than this (below it the search is cheap and
    /// minimal).
    const LONG_SIDE: usize = 64;

    /// Marks lines for a common subsequence found greedily: each line of the shorter side
    /// matches the first equal line of the longer side after the previous match.
    fn match_in_order(&mut self, a: &[u64], b: &[u64]) {
        self.removed.clear();
        self.removed.resize(a.len(), true);
        self.added.clear();
        self.added.resize(b.len(), true);
        let a_short = a.len() <= b.len();
        let (short, long) = if a_short { (a, b) } else { (b, a) };
        let mut from = 0;
        for (i, h) in short.iter().enumerate() {
            if let Some(j) = long[from..].iter().position(|x| x == h) {
                let j = from + j;
                let (ai, bj) = if a_short { (i, j) } else { (j, i) };
                self.removed[ai] = false;
                self.added[bj] = false;
                from = j + 1;
            }
        }
    }

    /// Diffs `a` against `b` and appends the changed runs (offset by `a_off`, `b_off`) to
    /// `out`. Returns `false` (and appends nothing) if the distance exceeds [`Self::MAX_D`].
    pub(crate) fn diff(
        &mut self,
        a: &[u64],
        b: &[u64],
        a_off: u32,
        b_off: u32,
        out: &mut Vec<Run>,
    ) -> bool {
        // Common prefix and suffix cost no search.
        let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let (a, b) = (&a[pre..], &b[pre..]);
        let suf = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let (a, b) = (&a[..a.len() - suf], &b[..b.len() - suf]);
        let (a_off, b_off) = (a_off + pre as u32, b_off + pre as u32);
        if a.is_empty() && b.is_empty() {
            return true;
        }
        if a.is_empty() || b.is_empty() {
            out.push(Run {
                a_start: a_off,
                a_end: a_off + a.len() as u32,
                b_start: b_off,
                b_end: b_off + b.len() as u32,
            });
            return true;
        }
        if a.len().min(b.len()) <= Self::SMALL_SIDE && a.len().max(b.len()) > Self::LONG_SIDE {
            // A few lines against many (one base line retyped as a long insertion): the
            // search costs about D² steps with D ≥ |N − M|, so it would be slow or fail.
            // Matching the short side in order is O(N·M) with N ≤ SMALL_SIDE, and exact
            // when the short side is one line.
            self.match_in_order(a, b);
        } else {
            if a.len().abs_diff(b.len()) > Self::MAX_D {
                // D ≥ |N − M|: the bounded search cannot succeed.
                return false;
            }
            let Some(d_end) = self.search(a, b) else {
                return false;
            };
            self.backtrack(a, b, d_end);
        }
        collect_runs(&self.removed, &self.added, a_off, b_off, out);
        true
    }

    /// Forward search; returns the edit distance, keeping every step's `V` in `trace`.
    fn search(&mut self, a: &[u64], b: &[u64]) -> Option<usize> {
        let (n, m) = (a.len() as i32, b.len() as i32);
        let max_d = (a.len() + b.len()).min(Self::MAX_D);
        let off = max_d as i32 + 1;
        self.v.clear();
        self.v.resize(2 * max_d + 3, 0);
        self.trace.clear();
        for d in 0..=max_d as i32 {
            let mut k = -d;
            while k <= d {
                let down = k == -d
                    || (k != d && self.v[(off + k - 1) as usize] < self.v[(off + k + 1) as usize]);
                let mut x = if down {
                    self.v[(off + k + 1) as usize]
                } else {
                    self.v[(off + k - 1) as usize] + 1
                };
                let mut y = x - k;
                while x < n && y < m && a[x as usize] == b[y as usize] {
                    x += 1;
                    y += 1;
                }
                self.v[(off + k) as usize] = x;
                if x >= n && y >= m {
                    self.trace
                        .extend_from_slice(&self.v[(off - d) as usize..=(off + d) as usize]);
                    return Some(d as usize);
                }
                k += 2;
            }
            self.trace
                .extend_from_slice(&self.v[(off - d) as usize..=(off + d) as usize]);
        }
        None
    }

    /// Walks the trace back from `(N, M)`, marking removed and added lines.
    fn backtrack(&mut self, a: &[u64], b: &[u64], d_end: usize) {
        self.removed.clear();
        self.removed.resize(a.len(), false);
        self.added.clear();
        self.added.resize(b.len(), false);
        let at = |trace: &[i32], d: i32, k: i32| trace[(d * d + k + d) as usize];
        let (mut x, mut y) = (a.len() as i32, b.len() as i32);
        let mut d = d_end as i32;
        while d > 0 {
            let k = x - y;
            let down = k == -d
                || (k != d && at(&self.trace, d - 1, k - 1) < at(&self.trace, d - 1, k + 1));
            let pk = if down { k + 1 } else { k - 1 };
            let px = at(&self.trace, d - 1, pk);
            let py = px - pk;
            // The non-diagonal step, then the snake back to (x, y).
            if down {
                self.added[py as usize] = true;
            } else {
                self.removed[px as usize] = true;
            }
            x = px;
            y = py;
            d -= 1;
        }
    }
}

/// Turns removed/added flags into runs.
fn collect_runs(removed: &[bool], added: &[bool], a_off: u32, b_off: u32, out: &mut Vec<Run>) {
    let (mut i, mut j) = (0usize, 0usize);
    while i < removed.len() || j < added.len() {
        if i < removed.len() && j < added.len() && !removed[i] && !added[j] {
            i += 1;
            j += 1;
            continue;
        }
        let (si, sj) = (i, j);
        while i < removed.len() && removed[i] {
            i += 1;
        }
        while j < added.len() && added[j] {
            j += 1;
        }
        if i == si && j == sj {
            // Only one side left (cannot happen for a consistent trace); stop safely.
            break;
        }
        out.push(Run {
            a_start: a_off + si as u32,
            a_end: a_off + i as u32,
            b_start: b_off + sj as u32,
            b_end: b_off + j as u32,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies runs to `a` using `b`'s lines and checks the result is `b`; returns the
    /// number of changed lines.
    fn check(a: &[u64], b: &[u64]) -> usize {
        let mut m = Myers::default();
        let mut out = Vec::new();
        assert!(m.diff(a, b, 0, 0, &mut out));
        let mut rebuilt = Vec::new();
        let mut ai = 0usize;
        let mut cost = 0;
        for r in &out {
            rebuilt.extend_from_slice(&a[ai..r.a_start as usize]);
            rebuilt.extend_from_slice(&b[r.b_start as usize..r.b_end as usize]);
            cost += (r.a_end - r.a_start + r.b_end - r.b_start) as usize;
            ai = r.a_end as usize;
        }
        rebuilt.extend_from_slice(&a[ai..]);
        assert_eq!(rebuilt, b, "a={a:?} b={b:?} runs={out:?}");
        // Unchanged lines must really be equal: walk both sides.
        cost
    }

    #[test]
    fn small_cases() {
        assert_eq!(check(&[], &[]), 0);
        assert_eq!(check(&[1, 2, 3], &[1, 2, 3]), 0);
        assert_eq!(check(&[1, 2, 3], &[1, 3]), 1);
        assert_eq!(check(&[1, 3], &[1, 2, 3]), 1);
        assert_eq!(check(&[1, 2, 3], &[1, 9, 3]), 2);
        assert_eq!(check(&[1, 2, 3, 4, 5], &[5, 4, 3, 2, 1]), 8);
        assert_eq!(check(&[1, 2, 1, 2], &[2, 1, 2, 1]), 2);
    }

    #[test]
    fn random_against_lcs() {
        // Minimal edit distance = N + M - 2·LCS.
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..500 {
            let la = (rnd() % 12) as usize;
            let lb = (rnd() % 12) as usize;
            let a: Vec<u64> = (0..la).map(|_| rnd() % 4).collect();
            let b: Vec<u64> = (0..lb).map(|_| rnd() % 4).collect();
            let mut t = vec![vec![0usize; lb + 1]; la + 1];
            for i in (0..la).rev() {
                for j in (0..lb).rev() {
                    t[i][j] = if a[i] == b[j] {
                        t[i + 1][j + 1] + 1
                    } else {
                        t[i + 1][j].max(t[i][j + 1])
                    };
                }
            }
            assert_eq!(check(&a, &b), la + lb - 2 * t[0][0]);
        }
    }

    #[test]
    fn bounded() {
        let a: Vec<u64> = (0..400).collect();
        let b: Vec<u64> = (1000..1400).collect();
        let mut m = Myers::default();
        let mut out = Vec::new();
        assert!(!m.diff(&a, &b, 0, 0, &mut out));
        assert!(out.is_empty());
        // Length difference beyond the bound: refused without searching.
        let a: Vec<u64> = (0..20).collect();
        let b: Vec<u64> = (1000..1300).collect();
        assert!(!m.diff(&a, &b, 0, 0, &mut out));
    }

    #[test]
    fn short_side_against_long() {
        // One base line split by a long insertion typed in the middle of it.
        let a = [7u64];
        let mut b: Vec<u64> = (100..400).collect();
        b.insert(150, 7);
        assert_eq!(check(&a, &b), 300);
        assert_eq!(check(&b, &a), 300);
        // A few lines, some kept, against many.
        let a = [1u64, 2, 3, 4, 5];
        let mut b: Vec<u64> = (100..600).collect();
        b[10] = 2;
        b[300] = 4;
        assert_eq!(check(&a, &b), 3 + 498);
        // No common line: one replaced block.
        let a = [1u64, 2];
        let b: Vec<u64> = (100..200).collect();
        assert_eq!(check(&a, &b), 102);
    }
}
