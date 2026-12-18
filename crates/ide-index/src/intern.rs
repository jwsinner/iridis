//! String interning: names stored once in an arena, referred to by `u32` IDs (tickets §3.4).

/// An interned name. Only meaningful with the [`Interner`] that produced it.
///
/// Invariant: IDs are dense, assigned in insertion order starting at 0;
/// [`NameId::NONE`] is never assigned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NameId(pub u32);

impl NameId {
    /// "No name" sentinel (e.g. the function of a module-only candidate).
    pub const NONE: NameId = NameId(u32::MAX);

    /// True unless this is [`NameId::NONE`].
    pub fn is_some(self) -> bool {
        self != Self::NONE
    }
}

/// A string arena with deduplication.
///
/// Invariants: `arena[ends[i-1]..ends[i]]` is name `i`; every name is stored once; `slots` is
/// an open-addressing table (power-of-two length, load ≤ 1/2) of `id + 1` (0 = empty) keyed by
/// a hash of the name bytes. No per-name heap allocation.
#[derive(Clone, Debug)]
pub struct Interner {
    arena: String,
    ends: Vec<u32>,
    slots: Vec<u32>,
}

impl Default for Interner {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
pub(crate) fn hash(bytes: &[u8]) -> u64 {
    // FxHash-style word mixing: fast for short identifiers, good enough for a private table.
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h: u64 = bytes.len() as u64;
    let (chunks, rest) = bytes.as_chunks::<8>();
    for c in chunks {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(*c)).wrapping_mul(K);
    }
    let mut tail = 0u64;
    for (i, &b) in rest.iter().enumerate() {
        tail |= (b as u64) << (i * 8);
    }
    h = (h.rotate_left(5) ^ tail).wrapping_mul(K);
    h ^ (h >> 29)
}

impl Interner {
    /// Creates an empty interner.
    pub fn new() -> Self {
        Self {
            arena: String::new(),
            ends: Vec::new(),
            slots: vec![0; 64],
        }
    }

    /// Creates an interner sized for `names` names totalling `bytes` bytes.
    pub(crate) fn with_capacity(names: usize, bytes: usize) -> Self {
        let slots = (names * 2).next_power_of_two().max(64);
        Self {
            arena: String::with_capacity(bytes),
            ends: Vec::with_capacity(names),
            slots: vec![0; slots],
        }
    }

    /// Appends `name` (hashed as [`hash`] would), which the caller guarantees is not
    /// interned yet.
    pub(crate) fn push_hashed(&mut self, name: &str, h: u64) -> NameId {
        debug_assert!(self.get(name).is_none(), "push_hashed of an interned name");
        debug_assert_eq!(h, hash(name.as_bytes()));
        if (self.ends.len() + 1) * 2 > self.slots.len() {
            self.grow();
        }
        let id = self.ends.len() as u32;
        self.arena.push_str(name);
        self.ends.push(self.arena.len() as u32);
        let mask = self.slots.len() - 1;
        let mut i = h as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = id + 1;
        NameId(id)
    }

    /// Number of distinct names.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    /// True if no names are interned.
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// Bytes used by name text.
    pub fn arena_bytes(&self) -> usize {
        self.arena.len()
    }

    /// The text of `id`. Panics on an ID from another interner that is out of range.
    pub fn resolve(&self, id: NameId) -> &str {
        let i = id.0 as usize;
        let start = if i == 0 { 0 } else { self.ends[i - 1] as usize };
        &self.arena[start..self.ends[i] as usize]
    }

    /// Looks `name` up without inserting.
    pub fn get(&self, name: &str) -> Option<NameId> {
        let mask = self.slots.len() - 1;
        let mut i = hash(name.as_bytes()) as usize & mask;
        loop {
            let s = self.slots[i];
            if s == 0 {
                return None;
            }
            let id = NameId(s - 1);
            if self.resolve(id) == name {
                return Some(id);
            }
            i = (i + 1) & mask;
        }
    }

    /// Returns the ID of `name`, inserting it if new.
    pub fn intern(&mut self, name: &str) -> NameId {
        if let Some(id) = self.get(name) {
            return id;
        }
        if (self.ends.len() + 1) * 2 > self.slots.len() {
            self.grow();
        }
        let id = self.ends.len() as u32;
        self.arena.push_str(name);
        self.ends.push(self.arena.len() as u32);
        self.insert_slot(name.as_bytes(), id);
        NameId(id)
    }

    fn insert_slot(&mut self, bytes: &[u8], id: u32) {
        let mask = self.slots.len() - 1;
        let mut i = hash(bytes) as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = id + 1;
    }

    fn grow(&mut self) {
        let new_len = self.slots.len() * 2;
        self.slots.clear();
        self.slots.resize(new_len, 0);
        for id in 0..self.ends.len() as u32 {
            let start = if id == 0 {
                0
            } else {
                self.ends[id as usize - 1] as usize
            };
            let end = self.ends[id as usize] as usize;
            let mask = new_len - 1;
            let mut i = hash(&self.arena.as_bytes()[start..end]) as usize & mask;
            while self.slots[i] != 0 {
                i = (i + 1) & mask;
            }
            self.slots[i] = id + 1;
        }
    }

    /// Iterates `(id, text)` in ID order.
    pub fn iter(&self) -> impl Iterator<Item = (NameId, &str)> + '_ {
        (0..self.ends.len() as u32).map(|i| (NameId(i), self.resolve(NameId(i))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_and_resolve() {
        let mut i = Interner::new();
        let mut ids = Vec::new();
        for n in 0..1000 {
            let s = n.to_string();
            ids.push(i.intern(&s));
        }
        for (n, &id) in ids.iter().enumerate() {
            let s = n.to_string();
            assert_eq!(i.intern(&s), id);
            assert_eq!(i.resolve(id), s);
            assert_eq!(i.get(&s), Some(id));
        }
        assert_eq!(i.len(), 1000);
        assert_eq!(i.get("missing"), None);
        assert_eq!(i.intern(""), NameId(1000));
        assert_eq!(i.resolve(NameId(1000)), "");
    }
}
