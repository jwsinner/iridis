//! Model-wide string interner: the names in process rows and supervision trees outlive
//! the response [`TermTree`] they arrived in, so each model interns them once (hot-crate
//! rule, tickets.md §3.4: interned `u32` IDs, text stored once in one buffer, no
//! string-keyed hash map). Open addressing over FNV-1a, like the term decoder's atoms.

use crate::helper::term::{AtomId, TermTree, fnv1a};

/// An interned string of one [`Symbols`] table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sym(pub u32);

/// Interned strings. Invariant: every [`Sym`] it hands out indexes `spans`; text is never
/// removed (a session's names are bounded by the VM's atom table and the bounds).
#[derive(Clone, Debug, Default)]
pub struct Symbols {
    bytes: Vec<u8>,
    spans: Vec<(u32, u32)>,
    /// Slot = symbol index + 1; 0 = empty. Power-of-two length, at most half full.
    slots: Vec<u32>,
}

impl Symbols {
    /// An empty table.
    pub fn new() -> Symbols {
        Symbols::default()
    }

    /// Number of symbols.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// No symbols yet.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Text of `s`.
    pub fn get(&self, s: Sym) -> &str {
        let (start, len) = self.spans[s.0 as usize];
        // Only `&str` is ever interned.
        std::str::from_utf8(&self.bytes[start as usize..(start + len) as usize]).unwrap_or("?")
    }

    /// The symbol for `text`, if interned.
    pub fn find(&self, text: &str) -> Option<Sym> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = fnv1a(text.as_bytes()) as usize & mask;
        loop {
            match self.slots[i] {
                0 => return None,
                s if self.get(Sym(s - 1)) == text => return Some(Sym(s - 1)),
                _ => i = (i + 1) & mask,
            }
        }
    }

    /// Interns `text`.
    pub fn intern(&mut self, text: &str) -> Sym {
        if let Some(s) = self.find(text) {
            return s;
        }
        if (self.spans.len() + 1) * 2 > self.slots.len() {
            let n = (self.slots.len() * 2).max(64);
            self.slots.clear();
            self.slots.resize(n, 0);
            for i in 0..self.spans.len() {
                self.place(Sym(i as u32));
            }
        }
        let s = Sym(self.spans.len() as u32);
        self.spans
            .push((self.bytes.len() as u32, text.len() as u32));
        self.bytes.extend_from_slice(text.as_bytes());
        self.place(s);
        s
    }

    fn place(&mut self, s: Sym) {
        let mask = self.slots.len() - 1;
        let mut i = fnv1a(self.get(s).as_bytes()) as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = s.0 + 1;
    }

    /// Fills `out` with this table's symbol for every atom of `tree` (index = [`AtomId`]),
    /// interning as needed: one lookup per distinct atom of a response, not per row.
    pub fn map_atoms(&mut self, tree: &TermTree, out: &mut Vec<Sym>) {
        out.clear();
        out.reserve(tree.atom_count());
        for a in 0..tree.atom_count() {
            out.push(self.intern(tree.atom(AtomId(a as u32))));
        }
    }
}

/// ASCII case-insensitive substring test (`needle` must already be lowercase ASCII where it
/// is alphabetic). No allocation.
pub(crate) fn contains_ci(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len())
        .any(|w| w.iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interns_once_and_finds() {
        let mut s = Symbols::new();
        let a = s.intern("Elixir.OtpLab.Worker");
        let b = s.intern("gen_server");
        assert_eq!(s.intern("Elixir.OtpLab.Worker"), a);
        assert_ne!(a, b);
        for i in 0..1000 {
            let t = i.to_string();
            let x = s.intern(&t);
            assert_eq!(s.get(x), t);
        }
        assert_eq!(s.find("gen_server"), Some(b));
        assert_eq!(s.find("nope"), None);
        assert_eq!(s.len(), 1002);
    }

    #[test]
    fn case_insensitive_contains() {
        assert!(contains_ci("Elixir.OtpLab.Worker", "otplab.w"));
        assert!(contains_ci("x", ""));
        assert!(!contains_ci("abc", "abcd"));
        assert!(!contains_ci("Elixir.Foo", "bar"));
    }
}
