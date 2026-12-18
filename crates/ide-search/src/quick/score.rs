//! The quick-open scorer: an fzf-v2-style optimal alignment (dynamic programming over the
//! match window) with precomputed per-byte bonuses, a character-bag prefilter and a greedy
//! pass that rejects non-matches and bounds the window (ADR 0160).
//!
//! Score of an alignment of query `q` at candidate positions `p0 < p1 < … < pm-1`:
//! `Σ (SCORE_MATCH + bonus(pk))` with the first query byte's bonus doubled, consecutive
//! positions getting at least the bonus of the chunk's first byte (so a word matched at its
//! boundary keeps the boundary bonus for every byte), and each gap of length `L` between two
//! matched positions costing `GAP_START + (L - 1) × GAP_EXT`. Leading and trailing unmatched
//! bytes are free. The DP finds the maximum over all alignments in `O(m × w)` for a query of
//! `m` bytes and a window of `w` bytes (first possible start to last occurrence of the
//! query's last byte).

/// Points per matched byte.
pub(crate) const SCORE_MATCH: i32 = 16;
/// Opening a gap between matched bytes.
const GAP_START: i32 = -3;
/// Each further unmatched byte inside a gap.
const GAP_EXT: i32 = -1;
/// Word start after whitespace.
const BONUS_BOUNDARY_WHITE: u8 = 10;
/// Word start after a path or module separator (`/`, `\`, `.`, `:`, `,`, `;`, `|`).
const BONUS_BOUNDARY_DELIM: u8 = 9;
/// Word start after other punctuation (`_`, `-`, `"`, `(`…).
pub(crate) const BONUS_BOUNDARY: u8 = 8;
/// Matching a punctuation byte itself.
const BONUS_NON_WORD: u8 = 8;
/// camelCase hump or the first digit after a letter.
const BONUS_CAMEL: u8 = 7;
/// Minimum bonus of a byte matched right after the previous one.
const BONUS_CONSECUTIVE: u8 = 4;
/// The first query byte's bonus counts this many times.
const FIRST_CHAR_MULT: i32 = 2;
/// Added to every byte of the basename (baked into the bonus array): among otherwise equal
/// alignments, the one in the file name wins.
pub(crate) const BONUS_BASENAME_CHAR: u8 = 2;
/// The whole query matched inside the basename.
const BONUS_BASENAME: i32 = 24;
/// The query equals the basename or its stem (`account` for `account.ex`, `deposit` for
/// `Mod.deposit/2`): exact matches rank first.
const BONUS_EXACT: i32 = 1 << 12;
/// Windows larger than this (query bytes × window bytes) are scored greedily (the shortest
/// greedy alignment) instead: pathological candidates cannot stall a keystroke.
const MAX_CELLS: usize = 1 << 15;

const NEG: i32 = i32::MIN / 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    White,
    Delim,
    NonWord,
    Lower,
    Upper,
    Digit,
}

#[inline]
fn class(c: u8) -> Class {
    match c {
        b'a'..=b'z' | 0x80..=0xff => Class::Lower,
        b'A'..=b'Z' => Class::Upper,
        b'0'..=b'9' => Class::Digit,
        b' ' | b'\t' | b'\n' | b'\r' => Class::White,
        b'/' | b'\\' | b'.' | b':' | b',' | b';' | b'|' => Class::Delim,
        _ => Class::NonWord,
    }
}

/// The bonus for matching byte `cur` preceded by `prev` (`None` at the candidate's start,
/// which counts as after whitespace: the strongest boundary, so `GenServer` beats a test
/// named "translates GenServer crashes").
pub(crate) fn position_bonus(prev: Option<u8>, cur: u8) -> u8 {
    let pc = prev.map_or(Class::White, class);
    let cc = class(cur);
    match cc {
        Class::Lower | Class::Upper | Class::Digit => match pc {
            Class::White => BONUS_BOUNDARY_WHITE,
            Class::Delim => BONUS_BOUNDARY_DELIM,
            Class::NonWord => BONUS_BOUNDARY,
            Class::Lower if cc == Class::Upper => BONUS_CAMEL,
            Class::Lower | Class::Upper if cc == Class::Digit => BONUS_CAMEL,
            _ => 0,
        },
        _ => BONUS_NON_WORD,
    }
}

#[inline]
fn bag_bit(c: u8) -> u64 {
    match c {
        b'a'..=b'z' => 1 << (c - b'a'),
        b'0'..=b'9' => 1 << (26 + c - b'0'),
        _ => 1 << (36 + c % 28),
    }
}

/// Which byte values occur in `lower` (64 buckets: one per letter and digit, the rest hashed).
pub(crate) fn char_bag(lower: &[u8]) -> u64 {
    lower.iter().fold(0, |bag, &c| bag | bag_bit(c))
}

/// A prepared query: lowercased (ASCII), `\` mapped to `/`, spaces removed.
#[derive(Clone, Debug, Default)]
pub(crate) struct Query {
    pub bytes: Vec<u8>,
    pub bag: u64,
}

impl Query {
    pub fn set(&mut self, q: &str) {
        self.bytes.clear();
        self.bytes
            .extend(q.bytes().filter(|&b| b != b' ').map(|b| match b {
                b'\\' => b'/',
                b => b.to_ascii_lowercase(),
            }));
        self.bag = char_bag(&self.bytes);
    }
}

/// Reused buffers; grow to the largest window seen, then never allocate again.
#[derive(Clone, Debug, Default)]
pub(crate) struct Scratch {
    first: Vec<u32>,
    late: Vec<u32>,
    prev: Vec<i32>,
    cur: Vec<i32>,
    prev_chunk: Vec<u8>,
    cur_chunk: Vec<u8>,
    mat: Vec<i32>,
    mat_chunk: Vec<u8>,
    mat_diag: Vec<bool>,
}

use super::candidates::CandView;

/// Whether `q` can match `v` at all, by bag and length (one AND, one compare).
#[inline]
pub(crate) fn prefilter(q: &Query, bag: u64, len: u32) -> bool {
    q.bag & !bag == 0 && q.bytes.len() <= len as usize
}

/// Scores `v` against `q`, or `None` when `q` is not a subsequence of it.
#[inline]
pub(crate) fn score(q: &Query, v: CandView<'_>, s: &mut Scratch) -> Option<i32> {
    run::<false>(q, v, s, None)
}

/// Scores `v` and writes the matched byte offsets (ascending) into `out` (cleared first).
pub(crate) fn positions(
    q: &Query,
    v: CandView<'_>,
    s: &mut Scratch,
    out: &mut Vec<u32>,
) -> Option<i32> {
    out.clear();
    let r = run::<true>(q, v, s, Some(out));
    if r.is_none() {
        out.clear();
    }
    r
}

fn run<const TRACE: bool>(
    q: &Query,
    v: CandView<'_>,
    s: &mut Scratch,
    mut out: Option<&mut Vec<u32>>,
) -> Option<i32> {
    let qb = &q.bytes[..];
    if qb.is_empty() {
        return Some(0);
    }
    if qb.len() > v.lower.len() {
        return None;
    }
    let mut score = if let Some(sc) = align::<TRACE>(qb, v, v.base, s, out.as_deref_mut()) {
        sc + BONUS_BASENAME
    } else if v.base > 0 {
        align::<TRACE>(qb, v, 0, s, out)?
    } else {
        return None;
    };
    let base = &v.lower[v.base..];
    if base == qb || &v.lower[v.base..v.stem] == qb {
        score += BONUS_EXACT;
    }
    Some(score)
}

/// Best alignment of `q` inside `v.lower[from..]`.
fn align<const TRACE: bool>(
    q: &[u8],
    v: CandView<'_>,
    from: usize,
    s: &mut Scratch,
    out: Option<&mut Vec<u32>>,
) -> Option<i32> {
    let h = v.lower;
    let bo = v.bonus;
    let m = q.len();
    let n = h.len();
    if n - from < m {
        return None;
    }
    // Greedy forward pass: the first position each query byte can take (rejects
    // non-matches). `lower` is pre-lowered, so this is a memchr per query byte.
    s.first.clear();
    let mut qi = 0;
    let mut want = q[0];
    for (j, &c) in h[from..].iter().enumerate() {
        if c == want {
            s.first.push((from + j) as u32);
            qi += 1;
            if qi == m {
                break;
            }
            want = q[qi];
        }
    }
    if qi < m {
        return None;
    }
    let f0 = s.first[0] as usize;
    let fl = s.first[m - 1] as usize;
    // The last occurrence of the last query byte bounds the window on the right.
    let last = fl + h[fl..].iter().rposition(|&c| c == q[m - 1]).unwrap_or(0);
    if m == 1 && !TRACE {
        // One byte: the best single position, no DP.
        let mut best = 0u8;
        for (k, &c) in h[f0..=last].iter().enumerate() {
            if c == q[0] {
                best = best.max(bo[f0 + k]);
            }
        }
        return Some(SCORE_MATCH + FIRST_CHAR_MULT * best as i32);
    }
    let w = last - f0 + 1;
    if m * w > MAX_CELLS {
        return Some(greedy(bo, &s.first, out));
    }
    if TRACE {
        return Some(dp_trace(q, h, bo, f0, last, s, out.expect("trace output")));
    }
    if s.prev.len() < w {
        s.prev.resize(w, NEG);
        s.cur.resize(w, NEG);
        s.prev_chunk.resize(w, 0);
        s.cur_chunk.resize(w, 0);
    }
    // Latest position each query byte can take (backward greedy from `last`): row `i` of the
    // DP only spans `first[i]..=late[i]`; no alignment puts `q[i]` outside it.
    s.late.clear();
    s.late.resize(m, 0);
    s.late[m - 1] = last as u32;
    for i in (0..m - 1).rev() {
        let lim = s.late[i + 1] as usize;
        let p = h[..lim].iter().rposition(|&c| c == q[i]).unwrap_or(0);
        s.late[i] = p as u32;
    }
    // Row 0.
    let q0 = q[0];
    let l0 = s.late[0] as usize;
    for ((p, pc), (&c, &b)) in s.prev[..=l0 - f0]
        .iter_mut()
        .zip(s.prev_chunk[..=l0 - f0].iter_mut())
        .zip(h[f0..=l0].iter().zip(&bo[f0..=l0]))
    {
        if c == q0 {
            *p = SCORE_MATCH + FIRST_CHAR_MULT * b as i32;
            *pc = b;
        } else {
            *p = NEG;
        }
    }
    s.prev[l0 + 1 - f0..s.late[1] as usize - f0].fill(NEG);
    for i in 1..m {
        let qc = q[i];
        let cont = qc & 0xC0 == 0x80;
        let start = s.first[i] as usize;
        let li = s.late[i] as usize;
        let mut e = NEG;
        // E must see M[i-1][start-1] etc.: sweep from the previous row's first position.
        for &diag in &s.prev[s.first[i - 1] as usize - f0..start - 1 - f0] {
            e = (diag + GAP_START).max(e + GAP_EXT);
        }
        let diag_row = &s.prev[start - 1 - f0..li - f0];
        let chunk_row = &s.prev_chunk[start - 1 - f0..li - f0];
        let out = &mut s.cur[start - f0..=li - f0];
        let out_chunk = &mut s.cur_chunk[start - f0..=li - f0];
        for (((&diag, &pc), (&c, &b)), (o, oc)) in diag_row
            .iter()
            .zip(chunk_row)
            .zip(h[start..=li].iter().zip(&bo[start..=li]))
            .zip(out.iter_mut().zip(out_chunk.iter_mut()))
        {
            let mut best = NEG;
            let mut chunk = 0;
            if c == qc {
                if diag > NEG / 2 {
                    let nc = if b >= BONUS_BOUNDARY && b > pc { b } else { pc };
                    best = diag + SCORE_MATCH + b.max(nc).max(BONUS_CONSECUTIVE) as i32;
                    chunk = nc;
                }
                if !cont && e > NEG / 2 {
                    let g = e + SCORE_MATCH + b as i32;
                    if g > best {
                        best = g;
                        chunk = b;
                    }
                }
            }
            *o = best;
            *oc = chunk;
            e = (diag + GAP_START).max(e + GAP_EXT);
        }
        if i + 1 < m {
            s.cur[li + 1 - f0..s.late[i + 1] as usize - f0].fill(NEG);
        }
        std::mem::swap(&mut s.prev, &mut s.cur);
        std::mem::swap(&mut s.prev_chunk, &mut s.cur_chunk);
    }
    let lo = s.first[m - 1] as usize - f0;
    let best = s.prev[lo..=last - f0].iter().copied().max().unwrap_or(NEG);
    (best > NEG / 2).then_some(best)
}

/// The DP with the full matrix kept, then a traceback for the positions.
fn dp_trace(
    q: &[u8],
    h: &[u8],
    bo: &[u8],
    f0: usize,
    last: usize,
    s: &mut Scratch,
    out: &mut Vec<u32>,
) -> i32 {
    let m = q.len();
    let w = last - f0 + 1;
    let cells = m * w;
    if s.mat.len() < cells {
        s.mat.resize(cells, NEG);
        s.mat_chunk.resize(cells, 0);
        s.mat_diag.resize(cells, false);
    }
    let (mat, mch, mdiag) = (&mut s.mat, &mut s.mat_chunk, &mut s.mat_diag);
    for j in f0..=last {
        let rel = j - f0;
        if h[j] == q[0] {
            mat[rel] = SCORE_MATCH + FIRST_CHAR_MULT * bo[j] as i32;
            mch[rel] = bo[j];
        } else {
            mat[rel] = NEG;
        }
        mdiag[rel] = false;
    }
    for i in 1..m {
        let qc = q[i];
        let cont = qc & 0xC0 == 0x80;
        let (row, prow) = (i * w, (i - 1) * w);
        let start = s.first[i] as usize;
        for rel in 0..(start - f0) {
            mat[row + rel] = NEG;
        }
        let mut e = NEG;
        for j in (s.first[i - 1] as usize + 1)..start {
            e = (mat[prow + j - 1 - f0] + GAP_START).max(e + GAP_EXT);
        }
        for j in start..=last {
            let rel = j - f0;
            let diag = mat[prow + rel - 1];
            let mut best = NEG;
            let mut chunk = 0;
            let mut from_diag = false;
            if h[j] == qc {
                let b = bo[j];
                if diag > NEG / 2 {
                    let pc = mch[prow + rel - 1];
                    let nc = if b >= BONUS_BOUNDARY && b > pc { b } else { pc };
                    best = diag + SCORE_MATCH + b.max(nc).max(BONUS_CONSECUTIVE) as i32;
                    chunk = nc;
                    from_diag = true;
                }
                if !cont && e > NEG / 2 {
                    let g = e + SCORE_MATCH + b as i32;
                    if g > best {
                        best = g;
                        chunk = b;
                        from_diag = false;
                    }
                }
            }
            mat[row + rel] = best;
            mch[row + rel] = chunk;
            mdiag[row + rel] = from_diag;
            e = (diag + GAP_START).max(e + GAP_EXT);
        }
    }
    // Best end in the last row (earliest on ties), then trace back.
    let lrow = (m - 1) * w;
    let lo = s.first[m - 1] as usize - f0;
    let mut rel = lo;
    for r in lo..w {
        if mat[lrow + r] > mat[lrow + rel] {
            rel = r;
        }
    }
    let best = mat[lrow + rel];
    let start_len = out.len();
    let mut i = m - 1;
    loop {
        out.push((f0 + rel) as u32);
        if i == 0 {
            break;
        }
        if mdiag[i * w + rel] {
            rel -= 1;
        } else {
            // The gap's other end: the k maximizing M[i-1][k] - gap cost (latest on ties).
            let prow = (i - 1) * w;
            let mut bk = 0;
            let mut bv = NEG;
            for k in 0..rel - 1 {
                let v = mat[prow + k] + GAP_START + GAP_EXT * (rel - 2 - k) as i32;
                if v >= bv {
                    bv = v;
                    bk = k;
                }
            }
            rel = bk;
        }
        i -= 1;
    }
    out[start_len..].reverse();
    best
}

/// Score of the greedy alignment `pos` (fallback for oversized windows).
fn greedy(bo: &[u8], pos: &[u32], out: Option<&mut Vec<u32>>) -> i32 {
    let mut score = 0;
    let mut chunk = 0u8;
    for (i, &p) in pos.iter().enumerate() {
        let p = p as usize;
        let b = bo[p];
        if i == 0 {
            score += SCORE_MATCH + FIRST_CHAR_MULT * b as i32;
            chunk = b;
            continue;
        }
        let prev = pos[i - 1] as usize;
        if prev + 1 == p {
            if b >= BONUS_BOUNDARY && b > chunk {
                chunk = b;
            }
            score += SCORE_MATCH + b.max(chunk).max(BONUS_CONSECUTIVE) as i32;
        } else {
            score += GAP_START + GAP_EXT * (p - prev - 2) as i32 + SCORE_MATCH + b as i32;
            chunk = b;
        }
    }
    if let Some(out) = out {
        out.extend_from_slice(pos);
    }
    score
}

#[cfg(test)]
mod tests {
    use super::super::candidates::{CandidateKind, Candidates};
    use super::*;

    fn sc(q: &str, c: &str) -> Option<i32> {
        let mut set = Candidates::new();
        set.push(CandidateKind::Path, c);
        let mut query = Query::default();
        query.set(q);
        score(&query, set.view(0), &mut Scratch::default())
    }

    fn pos(q: &str, kind: CandidateKind, c: &str) -> Vec<u32> {
        let mut set = Candidates::new();
        set.push(kind, c);
        let mut query = Query::default();
        query.set(q);
        let mut out = Vec::new();
        let a = positions(&query, set.view(0), &mut Scratch::default(), &mut out);
        let b = score(&query, set.view(0), &mut Scratch::default());
        assert_eq!(a, b, "trace and score agree");
        out
    }

    #[test]
    fn optimal_not_greedy() {
        // Greedy would take the `a` of `bar`; the optimal alignment takes the word start.
        assert_eq!(pos("ab", CandidateKind::Plain, "xa_ab"), [3, 4]);
        assert_eq!(
            pos(
                "sbad",
                CandidateKind::Symbol,
                "SampleBank.Account.deposit/2"
            ),
            [0, 6, 11, 19]
        );
        assert_eq!(
            pos("acc", CandidateKind::Path, "lib/a/account.ex"),
            [6, 7, 8]
        );
    }

    #[test]
    fn rejects_and_accepts() {
        assert!(sc("xyz", "lib/x_y.ex").is_none());
        assert!(sc("lxe", "lib/x.ex").is_some());
        assert!(sc("LIB\\X", "lib/x.ex").is_some());
        assert!(sc("é", "café.ex").is_some());
        // Multi-byte query characters match whole characters, not scattered bytes: `é` is
        // C3 A9; `Ã©` is C3 83 C2 A9.
        assert!(sc("é", "cÃ©").is_none());
    }

    #[test]
    fn exact_and_basename_bonuses() {
        assert!(sc("account", "lib/account.ex") > sc("account", "lib/accounts.ex"));
        assert!(sc("account", "lib/x/account.ex") > sc("account", "lib/account/x.ex"));
        assert!(sc("ex", "lib/ex.ex").unwrap() > 1 << 12);
    }
}
