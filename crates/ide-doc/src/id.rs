//! Document identities and versions.

/// Identity of an open document in a [`DocStore`](crate::DocStore).
///
/// Invariants: an id is never reused for another document while the store lives: the slot
/// index can be recycled after [`DocStore::close`](crate::DocStore::close), but the
/// generation then differs, so a stale id finds nothing instead of the wrong document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocId {
    pub(crate) index: u32,
    pub(crate) generation: u32,
}

impl DocId {
    /// Dense slot index (`0..` number of slots ever used). Usable as a `Vec` index for
    /// per-document side tables; check the generation (or keep the whole id) when slots
    /// can be recycled.
    pub fn index(self) -> u32 {
        self.index
    }

    /// Generation of the slot; bumped every time the slot is reused.
    pub fn generation(self) -> u32 {
        self.generation
    }
}

/// Version of a document's text.
///
/// Invariants: starts at [`Version::INITIAL`] when a document is opened and increases by
/// exactly one per committed change (transaction, view sync, undo, redo, reload); it never
/// decreases and never repeats for the same document, so it is what the LSP client
/// (`didOpen`/`didChange`) and the structural index see. Undo yields a *new* version, not
/// the old one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version(pub(crate) u64);

impl Version {
    /// The version of a freshly opened document.
    pub const INITIAL: Version = Version(1);

    /// The raw counter.
    pub fn get(self) -> u64 {
        self.0
    }

    /// The version as an LSP `integer` (`i32`), saturating at `i32::MAX` (more than two
    /// billion edits to one document; not reachable in practice).
    pub fn lsp(self) -> i32 {
        i32::try_from(self.0).unwrap_or(i32::MAX)
    }

    pub(crate) fn next(self) -> Version {
        Version(self.0 + 1)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
