//! Quick-open queries with incremental narrowing and top-k selection (ADR 0160).

use super::candidates::Candidates;
use super::score::{self, Query, Scratch};
use crate::Match;

/// Narrowing levels kept (one per distinct query prefix typed); deeper queries narrow from
/// the deepest level.
const MAX_LEVELS: usize = 32;

/// Packs a ranking key: larger is better. Score (24 bits, offset), then shorter candidate
/// (16 bits), then lower index (24 bits). Keys are unique per candidate, so sorting them is
/// a total, deterministic order: ranking is a pure function of (query, candidate set).
#[inline]
pub(crate) fn key(score: i32, len: u32, index: u32) -> u64 {
    let s = (score as i64 + (1 << 23)).clamp(0, (1 << 24) - 1) as u64;
    let l = 0xFFFF - len.min(0xFFFF) as u64;
    let i = 0xFF_FFFF - (index as u64 & 0xFF_FFFF);
    (s << 40) | (l << 24) | i
}

#[inline]
pub(crate) fn key_score(key: u64) -> i32 {
    ((key >> 40) as i64 - (1 << 23)) as i32
}

#[inline]
pub(crate) fn key_index(key: u64) -> u32 {
    0xFF_FFFF - (key & 0xFF_FFFF) as u32
}

/// Keeps the best `limit` keys of `keys`, sorted best first (`select_nth` then a sort of
/// `limit` items: O(n + k log k), never a sort of every match).
pub(crate) fn top_k(keys: &mut Vec<u64>, limit: usize) {
    if keys.len() > limit {
        if limit == 0 {
            keys.clear();
            return;
        }
        keys.select_nth_unstable_by(limit - 1, |a, b| b.cmp(a));
        keys.truncate(limit);
    }
    keys.sort_unstable_by(|a, b| b.cmp(a));
}

/// One quick-open picker's query state over a [`Candidates`] set.
///
/// Each [`update`](Self::update) with a query that extends a previous one (typing) scores
/// only the candidates that matched the longest previous prefix of it; backspace returns to
/// a kept level without rescoring the whole set. Results are the best `limit` matches by
/// score (desc), candidate length (asc), index (asc): deterministic, so ranking is stable
/// across keystrokes and identical to scoring from scratch.
///
/// Invariants: `levels[k] = (query_len, end)`; level `k` holds the ranking keys (in
/// ascending candidate order; the key embeds the index) of every candidate matching
/// `stack[..query_len]`, in `arena[levels[k-1].end..end]`, for the candidate set revision
/// `seen`. Returning to a level (backspace) reuses its keys without scoring. A candidate matching a query matches every prefix of it,
/// so each level is a superset of the next.
///
/// Steady state allocates nothing: every buffer grows to the largest result seen and is
/// reused.
#[derive(Clone, Debug)]
pub struct QuickOpen {
    limit: usize,
    query: Query,
    scratch: Scratch,
    stack: Vec<u8>,
    levels: Vec<(u32, u32)>,
    arena: Vec<u64>,
    keys: Vec<u64>,
    results: Vec<Match>,
    total: usize,
    seen: Option<(u64, u64)>,
    /// Prepared query of `results`, valid when `cached`.
    last: Vec<u8>,
    cached: bool,
}

impl QuickOpen {
    /// A picker state returning at most `limit` results per query.
    pub fn new(limit: usize) -> Self {
        QuickOpen {
            limit,
            query: Query::default(),
            scratch: Scratch::default(),
            stack: Vec::new(),
            levels: Vec::with_capacity(MAX_LEVELS),
            arena: Vec::new(),
            keys: Vec::new(),
            results: Vec::with_capacity(limit),
            total: 0,
            seen: None,
            last: Vec::new(),
            cached: false,
        }
    }

    /// Runs `query` against `cands` and returns the best matches. Spaces in the query are
    /// ignored; matching is case-insensitive for ASCII and treats `\` as `/`. An empty query
    /// returns the first `limit` candidates by bias, then index.
    pub fn update(&mut self, cands: &Candidates, query: &str) -> &[Match] {
        if self.seen != Some(cands.revision()) {
            self.reset();
            self.seen = Some(cands.revision());
        }
        self.query.set(query);
        if self.cached && self.last == self.query.bytes {
            return &self.results;
        }
        self.keys.clear();
        if self.query.bytes.is_empty() {
            self.levels.clear();
            self.stack.clear();
            self.arena.clear();
            for i in 0..cands.len() as u32 {
                self.keys.push(key(cands.bias(i) as i32, 0, i));
            }
            self.total = cands.len();
        } else {
            self.narrow(cands);
        }
        top_k(&mut self.keys, self.limit);
        self.results.clear();
        for &k in &self.keys {
            let index = key_index(k);
            self.results.push(Match {
                index,
                score: key_score(k),
                len: cands.byte_len(index),
            });
        }
        self.last.clear();
        self.last.extend_from_slice(&self.query.bytes);
        self.cached = true;
        &self.results
    }

    fn narrow(&mut self, cands: &Candidates) {
        let q = &self.query.bytes;
        let common = self
            .stack
            .iter()
            .zip(q.iter())
            .take_while(|(a, b)| a == b)
            .count();
        while let Some(&(qlen, _)) = self.levels.last() {
            if qlen as usize <= common {
                break;
            }
            self.levels.pop();
        }
        let top_end = self.levels.last().map_or(0, |l| l.1 as usize);
        self.arena.truncate(top_end);
        let (from, to) = match self.levels.len() {
            0 => (None, 0),
            n => {
                let start = if n >= 2 {
                    self.levels[n - 2].1 as usize
                } else {
                    0
                };
                (Some(start), top_end)
            }
        };
        // Back to a kept level (backspace, or the same query again): its keys are reused.
        if let Some(start) = from
            && self.levels.last().is_some_and(|l| l.0 as usize == q.len())
        {
            self.keys.extend_from_slice(&self.arena[start..to]);
            self.total = to - start;
            return;
        }
        let query = &self.query;
        let scratch = &mut self.scratch;
        let mut visit = |i: u32, arena: &mut Vec<u64>| {
            let len = cands.byte_len(i);
            if !score::prefilter(query, cands.bag(i), len) {
                return;
            }
            if let Some(s) = score::score(query, cands.view(i), scratch) {
                arena.push(key(s + cands.bias(i) as i32, len, i));
            }
        };
        match from {
            None => {
                for i in 0..cands.len() as u32 {
                    visit(i, &mut self.arena);
                }
            }
            Some(start) => {
                for k in start..to {
                    let i = key_index(self.arena[k]);
                    visit(i, &mut self.arena);
                }
            }
        }
        self.keys.extend_from_slice(&self.arena[to..]);
        self.total = self.arena.len() - to;
        if self.levels.len() < MAX_LEVELS {
            self.levels.push((q.len() as u32, self.arena.len() as u32));
            self.stack.clear();
            self.stack.extend_from_slice(q);
        } else {
            self.arena.truncate(to);
        }
    }

    /// The results of the last [`update`](Self::update).
    pub fn results(&self) -> &[Match] {
        &self.results
    }

    /// How many candidates matched the last query (results are capped at `limit`).
    pub fn total_matches(&self) -> usize {
        self.total
    }

    /// The result limit.
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// The matched byte offsets of candidate `index` for the current query (for
    /// highlighting; call it for visible rows only). Returns the score without bias, or
    /// `None` if the candidate does not match.
    pub fn positions(&mut self, cands: &Candidates, index: u32, out: &mut Vec<u32>) -> Option<i32> {
        score::positions(&self.query, cands.view(index), &mut self.scratch, out)
    }

    /// Forgets the narrowing levels and cached results (done automatically when the
    /// candidate set changes).
    pub fn reset(&mut self) {
        self.levels.clear();
        self.stack.clear();
        self.arena.clear();
        self.results.clear();
        self.total = 0;
        self.seen = None;
        self.cached = false;
    }
}

#[cfg(test)]
mod tests {
    use super::super::candidates::CandidateKind;
    use super::*;

    #[test]
    fn keys_roundtrip_and_order() {
        let k = key(-5, 10, 7);
        assert_eq!((key_score(k), key_index(k)), (-5, 7));
        assert!(key(10, 50, 3) > key(9, 1, 0));
        assert!(key(10, 5, 3) > key(10, 6, 0));
        assert!(key(10, 5, 2) > key(10, 5, 3));
    }

    #[test]
    fn narrowing_equals_fresh() {
        let mut c = Candidates::new();
        for p in [
            "lib/sample_bank/account.ex",
            "lib/sample_bank/ledger.ex",
            "test/sample_bank/account_test.exs",
            "lib/accounts/manager.ex",
            "mix.exs",
        ] {
            c.push(CandidateKind::Path, p);
        }
        let mut inc = QuickOpen::new(10);
        for q in ["a", "ac", "acc", "acct", "acc", "a", "", "le", "led"] {
            let a = inc.update(&c, q).to_vec();
            let b = QuickOpen::new(10).update(&c, q).to_vec();
            assert_eq!(a, b, "query {q:?}");
        }
        c.push(CandidateKind::Path, "lib/led.ex");
        let r = inc.update(&c, "led").to_vec();
        assert_eq!(c.get(r[0].index), "lib/led.ex");
    }
}
