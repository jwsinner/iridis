//! Do a server's formatting edits plausibly leave the same program (EXP-04, ADR 1083)?
//!
//! Formatting edits are applied to the session's own copy of the document at the version
//! they were asked for, so an answer for an older version never applies. A server whose
//! *copy* of the document has drifted from the client's, with the version numbers still
//! equal (dropped notifications, a bug applying incremental changes), computes edits that
//! garble the text: lines duplicated or lost, stray brackets
//! (expert-lsp/expert#83, #694, #309). Two invariants of any formatter catch that, checked
//! over what the edits remove and what they insert (so the cost follows the size of the
//! change, not of the file):
//!
//! - **The same words.** A formatter moves whitespace, brackets, commas and quotes; it
//!   does not add, drop or repeat names, atoms, numbers, keywords (`do`, `end`, `fn`) or the
//!   words in strings and comments. The multiset of words (runs of ASCII letters, digits,
//!   `_` and non-ASCII characters, case folded, digit groups joined, without sigil names
//!   such as the `c` of `~c"…"`, which the formatter adds for charlists) removed must equal
//!   the multiset inserted. Plugins that reorder (class lists, aliases) keep it.
//! - **The same bracket balance.** A formatter adds or drops brackets only in pairs
//!   (`foo bar` → `foo(bar)`), so for each of `()`, `[]`, `{}` and `<>` the opening minus
//!   closing count removed equals the count inserted. A stray `(` breaks it.
//!
//! A formatter that really rewrites words (Styler's rewrites, `migrate: true`) fails the
//! check; the IDE then formats with `mix format` instead, which works on the exact buffer.

use std::collections::HashMap;

/// Order-independent summary of a text's words and bracket balance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Summary {
    words: u64,
    /// Sum and xor of the words' hashes (a multiset fingerprint).
    sum: u64,
    xor: u64,
    /// Opening minus closing: `()`, `[]`, `{}`, `<>`.
    balance: [i64; 4],
}

/// Calls `f` with the FNV-1a hash of each word of `text` (see the module docs), ASCII
/// case folded. No allocation: this runs on every formatting answer (`format.time`).
fn each_word(text: &str, mut f: impl FnMut(u64)) {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;
    let mut h = BASIS;
    let mut len = 0usize;
    let mut sigil = false;
    let mut number = false;
    let mut prev = 0u8;
    for &b in text.as_bytes().iter().chain(std::iter::once(&b' ')) {
        // Bytes of multi-byte characters count as word bytes: letters in any script.
        if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 {
            if len == 0 {
                sigil = prev == b'~';
                number = b.is_ascii_digit();
            }
            len += 1;
            // The formatter groups digits (`1000000` → `1_000_000`).
            if number && b == b'_' {
                continue;
            }
            h = (h ^ u64::from(b.to_ascii_lowercase())).wrapping_mul(PRIME);
        } else if len > 0 {
            if !sigil {
                f(h);
            }
            h = BASIS;
            len = 0;
        }
        prev = b;
    }
}

impl Summary {
    fn add(&mut self, text: &str) {
        each_word(text, |x| {
            // A finalizer spreads FNV's low-entropy high bits before summing.
            let x = x ^ (x >> 29);
            let x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
            self.words += 1;
            self.sum = self.sum.wrapping_add(x);
            self.xor ^= x;
        });
        for b in text.bytes() {
            let (i, d) = match b {
                b'(' => (0, 1),
                b')' => (0, -1),
                b'[' => (1, 1),
                b']' => (1, -1),
                b'{' => (2, 1),
                b'}' => (2, -1),
                b'<' => (3, 1),
                b'>' => (3, -1),
                _ => continue,
            };
            self.balance[i] += d;
        }
    }
}

/// Words of `texts` with their counts (only to explain a failure).
fn counts<'a>(texts: impl Iterator<Item = &'a str>) -> HashMap<String, i64> {
    let mut m = HashMap::new();
    for t in texts {
        let mut word = String::new();
        let mut prev = ' ';
        let mut sigil = false;
        for c in t.chars().chain(std::iter::once(' ')) {
            if c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii() {
                if word.is_empty() {
                    sigil = prev == '~';
                }
                if !(c == '_' && word.starts_with(|d: char| d.is_ascii_digit())) {
                    word.push(c.to_ascii_lowercase());
                }
            } else if !word.is_empty() {
                if !sigil {
                    *m.entry(std::mem::take(&mut word)).or_default() += 1;
                }
                word.clear();
            }
            prev = c;
        }
    }
    m
}

/// `Ok` if edits that remove the texts `removed` and insert the texts `inserted` are
/// plausibly a formatter's; else why not, as a clause.
pub fn edits_plausible(removed: &[&str], inserted: &[&str]) -> Result<(), String> {
    let (mut a, mut b) = (Summary::default(), Summary::default());
    for t in removed {
        a.add(t);
    }
    for t in inserted {
        b.add(t);
    }
    if (a.words, a.sum, a.xor) != (b.words, b.sum, b.xor) {
        // Only on failure: name a few of the words.
        let (ca, cb) = (
            counts(removed.iter().copied()),
            counts(inserted.iter().copied()),
        );
        let mut gone: Vec<&str> = ca
            .iter()
            .filter(|(w, n)| cb.get(*w).copied().unwrap_or(0) < **n)
            .map(|(w, _)| w.as_str())
            .collect();
        let mut added: Vec<&str> = cb
            .iter()
            .filter(|(w, n)| ca.get(*w).copied().unwrap_or(0) < **n)
            .map(|(w, _)| w.as_str())
            .collect();
        gone.sort_unstable();
        added.sort_unstable();
        let mut why = String::from("its edits change words");
        if !gone.is_empty() {
            gone.truncate(3);
            why.push_str(&format!(", dropping `{}`", gone.join("`, `")));
        }
        if !added.is_empty() {
            added.truncate(3);
            why.push_str(&format!(", adding `{}`", added.join("`, `")));
        }
        return Err(why);
    }
    if a.balance != b.balance {
        return Err("its edits unbalance the brackets".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(old: &str, new: &str) -> bool {
        edits_plausible(&[old], &[new]).is_ok()
    }

    #[test]
    fn formatter_changes_pass() {
        // Whitespace, parentheses added in pairs, commas, quoted atoms and keys,
        // charlist sigils, number case.
        assert!(ok("def  f( x ),do:  x+1", "def f(x), do: x + 1\n"));
        assert!(ok("foo bar, baz", "foo(bar, baz)\n"));
        assert!(ok("[a: 1,]", "[a: 1]\n"));
        assert!(ok("x = :\"ok\"\ny = %{\"k\": 1}", "x = :ok\ny = %{k: 1}\n"));
        assert!(ok("x = 'abc'", "x = ~c\"abc\"\n"));
        assert!(ok("x = 1.0E10", "x = 1.0e10\n"));
        assert!(ok("[1111111111, 0xffff]", "[1_111_111_111, 0xFFFF]\n"));
        assert!(!ok("x = _a", "x = a\n"));
        // Reordered words (a class-sorting plugin) keep the multiset.
        assert!(ok("<div class=\"b a\"/>", "<div class=\"a b\" />\n"));
        // Several edits, words moved between them.
        assert!(edits_plausible(&["foo(a,", ")"], &["foo(\n", "a)"]).is_ok());
    }

    #[test]
    fn garbles_fail() {
        // A line applied twice (edits computed for an older copy).
        let e = edits_plausible(&["    x + 1\n"], &["    x + 1\n    x + 1\n"]).unwrap_err();
        assert!(e.contains("adding `1`, `x`"), "{e}");
        // A line replaced by another one (its copy had a line more above).
        let e = edits_plausible(&["  def f(x) do\n"], &["    x + 1\n"]).unwrap_err();
        assert!(e.contains("dropping `def`, `do`, `f`"), "{e}");
        // A stray bracket: same words.
        let e = edits_plausible(&["    x + 1\n"], &["    (x + 1\n"]).unwrap_err();
        assert_eq!(e, "its edits unbalance the brackets");
        // A lost `end`.
        assert!(!ok("  end\nend\n", "end\n"));
    }
}
