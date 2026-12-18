//! Precomputed candidate arrays for quick-open (struct of arrays, ADR 0160).

use std::sync::atomic::{AtomicU64, Ordering};

use super::score::{BONUS_BASENAME_CHAR, char_bag, position_bonus};

/// How a candidate's text is split into a "basename" (the part a match prefers) and the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CandidateKind {
    /// A file path: the basename is after the last `/` or `\`; the stem ends at the first
    /// `.` after its first byte (`account` in `account.ex`).
    Path,
    /// An Elixir symbol label as `ide_index::SymbolTable::label_into` writes it:
    /// `Mod.Sub` (basename `Sub`), `Mod.fun/2` and `Mod.fun/1..3` (basename `fun/2`, stem
    /// `fun`), `ModTest "test name"` (basename and stem: the name inside the quotes).
    Symbol,
    /// Plain text (command titles, aliases): the whole text is the basename.
    Plain,
}

/// The largest number of candidates one set holds (indices are packed into 24 bits of the
/// ranking key, see `key`).
pub const MAX_CANDIDATES: usize = (1 << 24) - 1;

static NEXT_SET_ID: AtomicU64 = AtomicU64::new(1);

/// An append-only set of quick-open candidates, stored once as flat arrays.
///
/// Invariants:
/// - `text` holds every candidate's bytes back to back; candidate `i` is
///   `text[starts[i]..starts[i + 1]]` (so `starts.len() == len() + 1`).
/// - `lower` is `text` with ASCII lowercased and `\` mapped to `/` (same length, same
///   offsets: match positions index both); `bonus` holds one precomputed boundary bonus per
///   byte. The matcher's inner loop reads only `lower` and `bonus`.
/// - `bags[i]` is the character bag of `lower` for candidate `i`: a query whose bag is not a
///   subset is rejected with one AND, before touching the text.
/// - `base[i]`/`stem[i]` are offsets relative to the candidate's start, `base <= stem <= len`.
/// - [`Candidates::revision`] changes on every mutation; [`QuickOpen`](super::QuickOpen)
///   uses it to drop narrowing state computed for an older revision.
#[derive(Debug)]
pub struct Candidates {
    id: u64,
    revision: u64,
    text: Vec<u8>,
    lower: Vec<u8>,
    bonus: Vec<u8>,
    starts: Vec<u32>,
    base: Vec<u32>,
    stem: Vec<u32>,
    bags: Vec<u64>,
    bias: Vec<i16>,
    scratch: String,
}

impl Default for Candidates {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Candidates {
    fn clone(&self) -> Self {
        Candidates {
            id: NEXT_SET_ID.fetch_add(1, Ordering::Relaxed),
            revision: self.revision,
            text: self.text.clone(),
            lower: self.lower.clone(),
            bonus: self.bonus.clone(),
            starts: self.starts.clone(),
            base: self.base.clone(),
            stem: self.stem.clone(),
            bags: self.bags.clone(),
            bias: self.bias.clone(),
            scratch: String::new(),
        }
    }
}

impl Candidates {
    /// An empty set.
    pub fn new() -> Self {
        Self::with_capacity(0, 0)
    }

    /// An empty set with room for `count` candidates of `bytes` total length.
    pub fn with_capacity(count: usize, bytes: usize) -> Self {
        let mut starts = Vec::with_capacity(count + 1);
        starts.push(0);
        Candidates {
            id: NEXT_SET_ID.fetch_add(1, Ordering::Relaxed),
            revision: 0,
            text: Vec::with_capacity(bytes),
            lower: Vec::with_capacity(bytes),
            bonus: Vec::with_capacity(bytes),
            starts,
            base: Vec::with_capacity(count),
            stem: Vec::with_capacity(count),
            bags: Vec::with_capacity(count),
            bias: Vec::with_capacity(count),
            scratch: String::new(),
        }
    }

    /// A set of paths (see [`CandidateKind::Path`]).
    pub fn from_paths<'a>(paths: impl IntoIterator<Item = &'a str>) -> Self {
        let mut c = Self::new();
        for p in paths {
            c.push(CandidateKind::Path, p);
        }
        c
    }

    /// Number of candidates.
    pub fn len(&self) -> usize {
        self.bags.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.bags.is_empty()
    }

    /// Changes on every mutation of this set; unique across sets (two sets never share a
    /// `(id, revision)` pair).
    pub fn revision(&self) -> (u64, u64) {
        (self.id, self.revision)
    }

    /// Removes every candidate (keeps the buffers).
    pub fn clear(&mut self) {
        self.text.clear();
        self.lower.clear();
        self.bonus.clear();
        self.starts.truncate(1);
        self.base.clear();
        self.stem.clear();
        self.bags.clear();
        self.bias.clear();
        self.revision += 1;
    }

    /// Appends a candidate and returns its index. Panics past [`MAX_CANDIDATES`] or 4 GiB of
    /// text.
    pub fn push(&mut self, kind: CandidateKind, text: &str) -> u32 {
        let (base, stem) = split(kind, text.as_bytes());
        self.push_split(text, base, stem)
    }

    /// Appends a candidate whose text `write` produces into a reused buffer, e.g.
    /// `set.push_with(CandidateKind::Symbol, |s| table.label_into(c, s))`: no allocation per
    /// candidate.
    pub fn push_with(&mut self, kind: CandidateKind, write: impl FnOnce(&mut String)) -> u32 {
        let mut s = std::mem::take(&mut self.scratch);
        s.clear();
        write(&mut s);
        let i = self.push(kind, &s);
        self.scratch = s;
        i
    }

    /// Appends a candidate with an explicit basename and stem (byte offsets into `text`,
    /// clamped to `base <= stem <= text.len()`).
    pub fn push_split(&mut self, text: &str, base: usize, stem: usize) -> u32 {
        let index = self.len();
        assert!(index < MAX_CANDIDATES, "too many quick-open candidates");
        let b = text.as_bytes();
        let start = self.text.len();
        assert!(
            start + b.len() <= u32::MAX as usize,
            "candidate text over 4 GiB"
        );
        let base = base.min(b.len());
        let stem = stem.clamp(base, b.len());
        self.text.extend_from_slice(b);
        self.lower.extend(b.iter().map(|&c| match c {
            b'\\' => b'/',
            c => c.to_ascii_lowercase(),
        }));
        let mut prev = None;
        for (i, &c) in b.iter().enumerate() {
            let mut bonus = position_bonus(prev, c);
            if i >= base {
                bonus += BONUS_BASENAME_CHAR;
            }
            self.bonus.push(bonus);
            prev = Some(c);
        }
        self.bags.push(char_bag(&self.lower[start..]));
        self.starts.push(self.text.len() as u32);
        self.base.push(base as u32);
        self.stem.push(stem as u32);
        self.bias.push(0);
        self.revision += 1;
        index as u32
    }

    /// Sets a ranking bias for candidate `index` (added to its score when it matches; e.g.
    /// open or recently used files). Panics if `index` is out of range.
    pub fn set_bias(&mut self, index: u32, bias: i16) {
        self.bias[index as usize] = bias;
        self.revision += 1;
    }

    /// Candidate `index`'s text.
    pub fn get(&self, index: u32) -> &str {
        let r = self.range(index);
        // Always valid: the bytes were pushed from a `&str` and the range is one whole candidate.
        std::str::from_utf8(&self.text[r]).unwrap_or("")
    }

    /// Byte offset where candidate `index`'s basename starts.
    pub fn basename_start(&self, index: u32) -> usize {
        self.base[index as usize] as usize
    }

    #[inline]
    pub(crate) fn range(&self, index: u32) -> std::ops::Range<usize> {
        let i = index as usize;
        self.starts[i] as usize..self.starts[i + 1] as usize
    }

    #[inline]
    pub(crate) fn view(&self, index: u32) -> CandView<'_> {
        let i = index as usize;
        let r = self.range(index);
        CandView {
            lower: &self.lower[r.clone()],
            bonus: &self.bonus[r],
            base: self.base[i] as usize,
            stem: self.stem[i] as usize,
        }
    }

    #[inline]
    pub(crate) fn bag(&self, index: u32) -> u64 {
        self.bags[index as usize]
    }

    #[inline]
    pub(crate) fn bias(&self, index: u32) -> i16 {
        self.bias[index as usize]
    }

    #[inline]
    pub(crate) fn byte_len(&self, index: u32) -> u32 {
        let i = index as usize;
        self.starts[i + 1] - self.starts[i]
    }
}

/// The hot fields of one candidate.
#[derive(Clone, Copy)]
pub(crate) struct CandView<'a> {
    pub lower: &'a [u8],
    pub bonus: &'a [u8],
    pub base: usize,
    pub stem: usize,
}

fn split(kind: CandidateKind, b: &[u8]) -> (usize, usize) {
    match kind {
        CandidateKind::Plain => (0, b.len()),
        CandidateKind::Path => {
            let base = b
                .iter()
                .rposition(|&c| c == b'/' || c == b'\\')
                .map_or(0, |p| p + 1);
            let stem = b[base..]
                .iter()
                .skip(1)
                .position(|&c| c == b'.')
                .map_or(b.len(), |p| base + 1 + p);
            (base, stem)
        }
        CandidateKind::Symbol => {
            // Test or describe: `Mod "name"`.
            if b.last() == Some(&b'"')
                && let Some(q) = memchr::memmem::find(b, b" \"")
            {
                let base = q + 2;
                return (base.min(b.len() - 1), b.len() - 1);
            }
            // Arity suffix: the last `/` followed only by digits and dots.
            let arity = b.iter().rposition(|&c| c == b'/').filter(|&p| {
                p + 1 < b.len() && b[p + 1..].iter().all(|c| c.is_ascii_digit() || *c == b'.')
            });
            let name_end = arity.unwrap_or(b.len());
            // `Kernel.//2`: the name may itself contain `/`; skip one byte before searching.
            let search_end = if arity.is_some() && name_end > 0 {
                name_end - 1
            } else {
                name_end
            };
            let base = b[..search_end]
                .iter()
                .rposition(|&c| c == b'.')
                .map_or(0, |p| p + 1);
            (base, name_end.max(base))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(kind: CandidateKind, s: &str) -> (&str, &str) {
        let (b, e) = split(kind, s.as_bytes());
        (&s[b..], &s[b..e])
    }

    #[test]
    fn splits() {
        use CandidateKind::*;
        assert_eq!(
            parts(Path, "lib/sample_bank/account.ex"),
            ("account.ex", "account")
        );
        assert_eq!(
            parts(Path, "lib\\a\\.formatter.exs"),
            (".formatter.exs", ".formatter")
        );
        assert_eq!(parts(Path, "mix.exs"), ("mix.exs", "mix"));
        assert_eq!(
            parts(Symbol, "SampleBank.Account.deposit/2"),
            ("deposit/2", "deposit")
        );
        assert_eq!(parts(Symbol, "SampleBank.Account"), ("Account", "Account"));
        assert_eq!(parts(Symbol, "Kernel.//2"), ("//2", "/"));
        assert_eq!(parts(Symbol, "Enum.map/1..3"), ("map/1..3", "map"));
        assert_eq!(
            parts(Symbol, "AccountTest \"deposits money\""),
            ("deposits money\"", "deposits money")
        );
        assert_eq!(parts(Plain, "Open IEx"), ("Open IEx", "Open IEx"));
    }

    #[test]
    fn arrays_line_up() {
        let mut c = Candidates::new();
        let a = c.push(CandidateKind::Path, "Lib\\Foo.ex");
        let b = c.push_with(CandidateKind::Symbol, |s| s.push_str("A.b/1"));
        assert_eq!((a, b), (0, 1));
        assert_eq!(c.get(0), "Lib\\Foo.ex");
        assert_eq!(c.view(0).lower, b"lib/foo.ex");
        assert_eq!(c.get(1), "A.b/1");
        assert_eq!(c.basename_start(1), 2);
        let r0 = c.revision();
        c.set_bias(1, 5);
        assert_ne!(c.revision(), r0);
        assert_ne!(c.clone().revision().0, c.revision().0);
    }
}
