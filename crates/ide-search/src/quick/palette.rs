//! Command-palette matching with aliases (spec UX-01, C0: "repl" and "console" find IEx).

use super::candidates::{CandidateKind, Candidates};
use super::open::{key, key_index, key_score, top_k};
use super::score::{self, Query, Scratch};

/// A palette result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteMatch {
    /// The command, as returned by [`CommandPalette::add`].
    pub command: u32,
    /// Higher is better (includes the command's bias).
    pub score: i32,
    /// `Some(i)` when the best match was the command's `i`-th alias rather than its title
    /// (show it as a hint, e.g. "Open IEx — repl").
    pub alias: Option<u32>,
}

/// Commands with titles and aliases, matched with the quick-open scorer.
///
/// Every title and alias is one candidate; a command's score is its best candidate's score.
/// An alias match scores one point less than the same title match, so the title (and its
/// highlight) wins ties. Results are ordered by score (desc), title length (asc), command
/// (asc). An empty query lists commands by bias (e.g. recency), then registration order.
///
/// Invariants: `owner[c]` is the command of candidate `c`; `first[k]` is command `k`'s title
/// candidate and its aliases follow it contiguously. After warm-up, [`update`](Self::update)
/// allocates nothing.
#[derive(Clone, Debug, Default)]
pub struct CommandPalette {
    cands: Candidates,
    owner: Vec<u32>,
    first: Vec<u32>,
    bias: Vec<i16>,
    query: Query,
    scratch: Scratch,
    best: Vec<u64>,
    via: Vec<u32>,
    touched: Vec<u32>,
    keys: Vec<u64>,
    results: Vec<PaletteMatch>,
}

impl CommandPalette {
    /// An empty palette.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a command and returns its id (ids are dense, from 0).
    pub fn add(&mut self, title: &str, aliases: &[&str]) -> u32 {
        let command = self.first.len() as u32;
        self.first.push(self.cands.len() as u32);
        self.bias.push(0);
        self.best.push(0);
        self.via.push(0);
        self.cands.push(CandidateKind::Plain, title);
        self.owner.push(command);
        for a in aliases {
            self.cands.push(CandidateKind::Plain, a);
            self.owner.push(command);
        }
        command
    }

    /// Number of commands.
    pub fn len(&self) -> usize {
        self.first.len()
    }

    /// Whether no command is registered.
    pub fn is_empty(&self) -> bool {
        self.first.is_empty()
    }

    /// Sets a command's ranking bias (e.g. recently used commands first).
    pub fn set_bias(&mut self, command: u32, bias: i16) {
        self.bias[command as usize] = bias;
    }

    /// A command's title.
    pub fn title(&self, command: u32) -> &str {
        self.cands.get(self.first[command as usize])
    }

    /// The text a result matched: its alias, or the title.
    pub fn matched_text(&self, m: &PaletteMatch) -> &str {
        self.cands.get(self.candidate(m))
    }

    fn candidate(&self, m: &PaletteMatch) -> u32 {
        self.first[m.command as usize] + m.alias.map_or(0, |a| a + 1)
    }

    /// Runs `query`; returns the best `limit` commands.
    pub fn update(&mut self, query: &str, limit: usize) -> &[PaletteMatch] {
        self.query.set(query);
        self.keys.clear();
        if self.query.bytes.is_empty() {
            for (k, &b) in self.bias.iter().enumerate() {
                self.keys.push(key(b as i32, 0, k as u32));
                self.via[k] = self.first[k];
            }
        } else {
            for &k in &self.touched {
                self.best[k as usize] = 0;
            }
            self.touched.clear();
            for c in 0..self.cands.len() as u32 {
                let len = self.cands.byte_len(c);
                if !score::prefilter(&self.query, self.cands.bag(c), len) {
                    continue;
                }
                let Some(mut s) = score::score(&self.query, self.cands.view(c), &mut self.scratch)
                else {
                    continue;
                };
                let k = self.owner[c as usize];
                if c != self.first[k as usize] {
                    s -= 1;
                }
                s += self.bias[k as usize] as i32;
                let title_len = self.cands.byte_len(self.first[k as usize]);
                let kk = key(s, title_len, k);
                let slot = &mut self.best[k as usize];
                if *slot == 0 {
                    self.touched.push(k);
                }
                if kk > *slot {
                    *slot = kk;
                    self.via[k as usize] = c;
                }
            }
            for &k in &self.touched {
                self.keys.push(self.best[k as usize]);
            }
        }
        top_k(&mut self.keys, limit);
        self.results.clear();
        for &kk in &self.keys {
            let command = key_index(kk);
            let c = self.via[command as usize];
            let first = self.first[command as usize];
            self.results.push(PaletteMatch {
                command,
                score: key_score(kk),
                alias: (c != first).then(|| c - first - 1),
            });
        }
        &self.results
    }

    /// The results of the last [`update`](Self::update).
    pub fn results(&self) -> &[PaletteMatch] {
        &self.results
    }

    /// Matched byte offsets in [`matched_text`](Self::matched_text) of `m` for the current
    /// query.
    pub fn positions(&mut self, m: &PaletteMatch, out: &mut Vec<u32>) -> Option<i32> {
        let c = self.candidate(m);
        score::positions(&self.query, self.cands.view(c), &mut self.scratch, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> CommandPalette {
        let mut p = CommandPalette::new();
        p.add("Open IEx", &["repl", "console", "iex shell"]);
        p.add("Run Tests", &["exunit", "mix test"]);
        p.add("Format Document", &["mix format"]);
        p.add("Open Explorer", &["files", "tree"]);
        p
    }

    fn first(p: &mut CommandPalette, q: &str) -> (String, Option<String>) {
        let m = p.update(q, 10)[0];
        let alias = m.alias.map(|_| p.matched_text(&m).to_owned());
        (p.title(m.command).to_owned(), alias)
    }

    #[test]
    fn aliases_find_iex() {
        let mut p = palette();
        assert_eq!(first(&mut p, "iex"), ("Open IEx".into(), None));
        assert_eq!(
            first(&mut p, "repl"),
            ("Open IEx".into(), Some("repl".into()))
        );
        assert_eq!(
            first(&mut p, "console"),
            ("Open IEx".into(), Some("console".into()))
        );
        assert_eq!(first(&mut p, "test").0, "Run Tests");
        assert_eq!(first(&mut p, "fmt").0, "Format Document");
        // One row per command even when title and aliases all match.
        let n = p.update("e", 10).len();
        assert_eq!(n, 4.min(p.len()));
    }

    #[test]
    fn empty_query_lists_by_bias_then_order() {
        let mut p = palette();
        p.set_bias(2, 5);
        let ids: Vec<u32> = p.update("", 10).iter().map(|m| m.command).collect();
        assert_eq!(ids, [2, 0, 1, 3]);
        let mut pos = Vec::new();
        let m = p.update("repl", 10)[0];
        p.positions(&m, &mut pos);
        assert_eq!(pos, [0, 1, 2, 3]);
    }
}
