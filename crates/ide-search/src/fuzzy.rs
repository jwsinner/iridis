//! Fuzzy subsequence matching for quick-open, the command palette and go-to-symbol.
//!
//! Speed of light (informal, B-04 formalizes it): one query against N candidates must touch each
//! candidate's bytes at most a small constant number of times. The matcher does three linear
//! passes over the candidate (forward to find the shortest match end, backward to find its
//! latest start, forward again inside that window to score) and allocates nothing per candidate.
//!
//! Matching is case-insensitive for ASCII. Candidates with a `/` are matched against their
//! last path component first; a match there scores higher than one spread over the path.

/// One matched candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    /// Index of the candidate in the iterator passed to [`FuzzyMatcher::filter`].
    pub index: u32,
    /// Higher is better.
    pub score: i32,
    /// Candidate length in bytes (shorter wins ties).
    pub len: u32,
}

/// A reusable fuzzy matcher. Set the query once, then score many candidates.
#[derive(Clone, Debug, Default)]
pub struct FuzzyMatcher {
    /// Query bytes, ASCII-lowercased, spaces removed.
    query: Vec<u8>,
}

const SCORE_MATCH: i32 = 16;
const BONUS_BOUNDARY: i32 = 10;
const BONUS_CAMEL: i32 = 8;
const BONUS_CONSECUTIVE: i32 = 6;
const BONUS_FIRST_CHAR: i32 = 8;
const BONUS_BASENAME: i32 = 24;
const PENALTY_GAP_START: i32 = 3;
const PENALTY_GAP_EXT: i32 = 1;

#[inline]
fn lower(b: u8) -> u8 {
    b.to_ascii_lowercase()
}

#[inline]
fn is_sep(b: u8) -> bool {
    matches!(
        b,
        b'/' | b'\\' | b'_' | b'-' | b'.' | b' ' | b':' | b'(' | b'#'
    )
}

impl FuzzyMatcher {
    /// A matcher for `query`.
    pub fn new(query: &str) -> Self {
        let mut m = Self::default();
        m.set_query(query);
        m
    }

    /// Replace the query (reuses the buffer).
    pub fn set_query(&mut self, query: &str) {
        self.query.clear();
        self.query
            .extend(query.bytes().filter(|b| *b != b' ').map(lower));
    }

    /// Whether the query is empty (everything matches with score 0).
    pub fn is_empty(&self) -> bool {
        self.query.is_empty()
    }

    /// Score `candidate`, or `None` if the query is not a subsequence of it.
    pub fn score(&self, candidate: &str) -> Option<i32> {
        self.score_impl(candidate.as_bytes(), None)
    }

    /// Score `candidate` and write the matched byte offsets into `positions` (cleared first).
    pub fn match_positions(&self, candidate: &str, positions: &mut Vec<u32>) -> Option<i32> {
        positions.clear();
        self.score_impl(candidate.as_bytes(), Some(positions))
    }

    /// Match every candidate and keep the best `limit` in `out` (cleared first), sorted by
    /// score (desc), then length (asc), then index (asc). With an empty query every candidate
    /// matches in its original order.
    pub fn filter<'a, I>(&self, candidates: I, limit: usize, out: &mut Vec<Match>)
    where
        I: IntoIterator<Item = &'a str>,
    {
        out.clear();
        if self.query.is_empty() {
            out.extend(
                candidates
                    .into_iter()
                    .take(limit)
                    .enumerate()
                    .map(|(i, c)| Match {
                        index: i as u32,
                        score: 0,
                        len: c.len() as u32,
                    }),
            );
            return;
        }
        for (i, c) in candidates.into_iter().enumerate() {
            if let Some(score) = self.score(c) {
                out.push(Match {
                    index: i as u32,
                    score,
                    len: c.len() as u32,
                });
            }
        }
        let order = |a: &Match, b: &Match| {
            b.score
                .cmp(&a.score)
                .then(a.len.cmp(&b.len))
                .then(a.index.cmp(&b.index))
        };
        if out.len() > limit {
            if limit == 0 {
                out.clear();
                return;
            }
            out.select_nth_unstable_by(limit - 1, order);
            out.truncate(limit);
        }
        out.sort_unstable_by(order);
    }

    fn score_impl(&self, cand: &[u8], mut positions: Option<&mut Vec<u32>>) -> Option<i32> {
        let q = &self.query;
        if q.is_empty() {
            return Some(0);
        }
        if q.len() > cand.len() {
            return None;
        }
        // Basename first, when the candidate looks like a path.
        let base_start = cand
            .iter()
            .rposition(|&b| b == b'/' || b == b'\\')
            .map(|p| p + 1);
        if let Some(bs) = base_start
            && let Some((s, e)) = window(q, &cand[bs..])
        {
            let score =
                score_window(q, cand, bs + s, bs + e, positions.as_deref_mut()) + BONUS_BASENAME;
            return Some(score);
        }
        let (s, e) = window(q, cand)?;
        Some(score_window(q, cand, s, e, positions))
    }
}

/// fzf v1: the first window `[start, end)` of `hay` containing `q` as a subsequence, shrunk
/// from the left to its latest start.
fn window(q: &[u8], hay: &[u8]) -> Option<(usize, usize)> {
    let mut qi = 0;
    let mut end = 0;
    for (i, &b) in hay.iter().enumerate() {
        if lower(b) == q[qi] {
            qi += 1;
            if qi == q.len() {
                end = i + 1;
                break;
            }
        }
    }
    if qi < q.len() {
        return None;
    }
    let mut qi = q.len();
    let mut start = 0;
    for i in (0..end).rev() {
        if lower(hay[i]) == q[qi - 1] {
            qi -= 1;
            if qi == 0 {
                start = i;
                break;
            }
        }
    }
    Some((start, end))
}

fn score_window(
    q: &[u8],
    cand: &[u8],
    start: usize,
    end: usize,
    mut positions: Option<&mut Vec<u32>>,
) -> i32 {
    let mut score = 0;
    let mut qi = 0;
    let mut prev_match: Option<usize> = None;
    let mut in_gap = false;
    for i in start..end {
        if qi == q.len() {
            break;
        }
        let b = cand[i];
        if lower(b) == q[qi] {
            let mut s = SCORE_MATCH;
            let prev = if i == 0 { None } else { Some(cand[i - 1]) };
            let boundary = match prev {
                None => true,
                Some(p) => is_sep(p),
            };
            let camel = matches!(prev, Some(p) if p.is_ascii_lowercase() && b.is_ascii_uppercase());
            if boundary {
                s += BONUS_BOUNDARY;
            } else if camel {
                s += BONUS_CAMEL;
            }
            if prev_match == Some(i.wrapping_sub(1)) {
                s += BONUS_CONSECUTIVE;
            }
            if qi == 0 && (boundary || camel) {
                s += BONUS_FIRST_CHAR;
            }
            score += s;
            prev_match = Some(i);
            in_gap = false;
            qi += 1;
            if let Some(p) = positions.as_deref_mut() {
                p.push(i as u32);
            }
        } else {
            score -= if in_gap {
                PENALTY_GAP_EXT
            } else {
                PENALTY_GAP_START
            };
            in_gap = true;
        }
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best<'a>(q: &str, cands: &[&'a str]) -> Vec<&'a str> {
        let m = FuzzyMatcher::new(q);
        let mut out = Vec::new();
        m.filter(cands.iter().copied(), 10, &mut out);
        out.iter().map(|m| cands[m.index as usize]).collect()
    }

    #[test]
    fn subsequence_and_case() {
        let m = FuzzyMatcher::new("ACC");
        assert!(m.score("lib/sample_bank/account.ex").is_some());
        assert!(m.score("lib/sample_bank/ledger.ex").is_none());
        assert_eq!(FuzzyMatcher::new("").score("x"), Some(0));
        assert_eq!(FuzzyMatcher::new("xyz").score("xy"), None);
    }

    #[test]
    fn prefers_basename_and_boundaries() {
        let cands = [
            "lib/accounts/manager.ex",
            "lib/sample_bank/account.ex",
            "test/sample_bank/account_test.exs",
        ];
        assert_eq!(best("account", &cands)[0], "lib/sample_bank/account.ex");
        assert_eq!(
            best("acctest", &cands)[0],
            "test/sample_bank/account_test.exs"
        );
        let syms = ["SampleBank.Account.deposit/2", "SampleBank.Ledger.post/3"];
        assert_eq!(best("sbad", &syms)[0], "SampleBank.Account.deposit/2");
    }

    #[test]
    fn positions_and_limit() {
        let m = FuzzyMatcher::new("ae");
        let mut pos = Vec::new();
        assert!(m.match_positions("lib/account.ex", &mut pos).is_some());
        assert_eq!(pos, [4, 12]);
        let cands: Vec<String> = (0..100)
            .map(|i| ["file", &i.to_string(), ".ex"].concat())
            .collect();
        let mut out = Vec::new();
        FuzzyMatcher::new("f").filter(cands.iter().map(String::as_str), 5, &mut out);
        assert_eq!(out.len(), 5);
        // Ties broken by length, then index: file0..file9 are the shortest.
        assert_eq!(out[0].index, 0);
        let mut empty = Vec::new();
        FuzzyMatcher::new("").filter(cands.iter().map(String::as_str), 3, &mut empty);
        assert_eq!(empty.iter().map(|m| m.index).collect::<Vec<_>>(), [0, 1, 2]);
    }
}
