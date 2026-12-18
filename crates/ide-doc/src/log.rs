//! Change log: the edits of recent versions, for consumers that catch up at their own pace.
//!
//! Consumers (structural index, LSP client, search) keep a [`Cursor`] — just the last
//! version they processed — and pull the edits since then (ADR 0122). The log is one
//! `Vec` of records and one `String` of inserted text, shared by every consumer, so a
//! keystroke costs one record whatever the number of consumers, and nothing is allocated
//! once both have grown. Old versions are dropped when the log exceeds its limits; a
//! consumer that fell behind them gets [`Changes::Resync`] and re-reads the whole text.

use crate::id::{DocId, Version};

/// One replacement, in the coordinates of the text just before it: bytes
/// `start..old_end` became `text`.
///
/// A sequence of edits applies in order, each to the result of the previous one (as LSP
/// incremental changes and ide-index's `edit` do). `start` and `old_end` are on UTF-8 char
/// boundaries of that text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit<'a> {
    /// First replaced byte.
    pub start: usize,
    /// One past the last replaced byte.
    pub old_end: usize,
    /// Replacement text.
    pub text: &'a str,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    version: u64,
    start: usize,
    old_end: usize,
    /// Virtual offset of the text in the log's arena.
    text: usize,
    len: usize,
}

/// Limits of a document's change log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogLimits {
    /// Bytes of inserted text kept. A single change larger than this resets the log.
    pub max_bytes: usize,
    /// Edit records kept.
    pub max_entries: usize,
}

impl Default for LogLimits {
    fn default() -> Self {
        LogLimits {
            max_bytes: 4 << 20,
            max_entries: 64 << 10,
        }
    }
}

pub(crate) struct ChangeLog {
    entries: Vec<Entry>,
    text: String,
    text_base: usize,
    /// Consumers at a version `>= base` can catch up from the log.
    base: u64,
    /// A change at this version did not fit: its edits are not logged.
    overflowed: Option<u64>,
    pub limits: LogLimits,
}

impl ChangeLog {
    pub fn new(version: Version) -> ChangeLog {
        ChangeLog {
            entries: Vec::with_capacity(1024),
            text: String::with_capacity(16 << 10),
            text_base: 0,
            base: version.0,
            overflowed: None,
            limits: LogLimits::default(),
        }
    }

    /// Forgets everything before `version`: consumers older than it must resync.
    pub fn reset(&mut self, version: Version) {
        self.entries.clear();
        self.text.clear();
        self.text_base = 0;
        self.base = version.0;
        self.overflowed = None;
    }

    /// Appends one edit of the change that creates `version`; `chunks` are its text.
    pub fn push<'c>(
        &mut self,
        version: Version,
        start: usize,
        old_end: usize,
        len: usize,
        chunks: impl Iterator<Item = &'c str>,
    ) {
        if self.overflowed == Some(version.0) {
            return;
        }
        if len > self.limits.max_bytes {
            // Too big to keep: consumers re-read the text instead.
            self.reset(version);
            self.overflowed = Some(version.0);
            return;
        }
        let text = self.text_base + self.text.len();
        for c in chunks {
            self.text.push_str(c);
        }
        debug_assert_eq!(self.text_base + self.text.len() - text, len);
        self.entries.push(Entry {
            version: version.0,
            start,
            old_end,
            text,
            len,
        });
    }

    /// Removes the edits of `version` (a rolled-back transaction).
    pub fn truncate_version(&mut self, version: Version) {
        if self.overflowed == Some(version.0) {
            // The log was reset for this version; nothing older survives.
            self.overflowed = None;
            self.base = version.0 - 1;
            return;
        }
        while let Some(e) = self.entries.last() {
            if e.version != version.0 {
                break;
            }
            self.text.truncate(e.text - self.text_base);
            self.entries.pop();
        }
    }

    /// Drops the oldest versions when over a limit, down to half of it.
    pub fn compact(&mut self) {
        if self.text.len() <= self.limits.max_bytes && self.entries.len() <= self.limits.max_entries
        {
            return;
        }
        let end = self.text_base + self.text.len();
        let mut k = 0;
        while k < self.entries.len() {
            let rest_bytes = end - self.entries[k].text;
            let rest_entries = self.entries.len() - k;
            if rest_bytes <= self.limits.max_bytes / 2
                && rest_entries <= self.limits.max_entries / 2
            {
                break;
            }
            k += 1;
        }
        // Cut at a version boundary: drop every edit of the versions being dropped.
        while k > 0
            && k < self.entries.len()
            && self.entries[k].version == self.entries[k - 1].version
        {
            k += 1;
        }
        if k == 0 {
            return;
        }
        let new_base = self.entries[k - 1].version;
        let text = if k < self.entries.len() {
            self.entries[k].text
        } else {
            end
        };
        self.entries.drain(..k);
        self.text.drain(..text - self.text_base);
        self.text_base = text;
        self.base = new_base;
    }

    pub fn changes_since(&self, doc: DocId, seen: Version, current: Version) -> Changes<'_> {
        if seen == current {
            return Changes::UpToDate;
        }
        if seen.0 < self.base || seen > current {
            return Changes::Resync { doc, current };
        }
        let from = self.entries.partition_point(|e| e.version <= seen.0);
        Changes::Edits(EditIter {
            doc,
            old: seen,
            new: current,
            entries: &self.entries[from..],
            text: &self.text,
            text_base: self.text_base,
        })
    }
}

/// What a consumer has to do to catch up with a document.
#[derive(Debug)]
pub enum Changes<'a> {
    /// Nothing changed since the consumer's version.
    UpToDate,
    /// Apply these edits, in order, to the text at the consumer's version to get the
    /// current text.
    Edits(EditIter<'a>),
    /// The consumer's version is older than the log (or unknown): re-read the whole text
    /// ([`Document::rope`](crate::Document::rope)).
    Resync {
        /// The document.
        doc: DocId,
        /// The version of the current text.
        current: Version,
    },
}

/// The edits from one version to another (see [`Changes::Edits`]); borrowed from the
/// document, so it allocates nothing.
#[derive(Clone, Debug)]
pub struct EditIter<'a> {
    doc: DocId,
    old: Version,
    new: Version,
    entries: &'a [Entry],
    text: &'a str,
    text_base: usize,
}

impl<'a> EditIter<'a> {
    /// The document.
    pub fn doc(&self) -> DocId {
        self.doc
    }

    /// The version the edits start from (the consumer's version).
    pub fn old_version(&self) -> Version {
        self.old
    }

    /// The version the edits lead to (the document's current version).
    pub fn new_version(&self) -> Version {
        self.new
    }

    /// Number of edits remaining.
    pub fn remaining(&self) -> usize {
        self.entries.len()
    }
}

impl<'a> Iterator for EditIter<'a> {
    type Item = Edit<'a>;

    fn next(&mut self) -> Option<Edit<'a>> {
        let (e, rest) = self.entries.split_first()?;
        self.entries = rest;
        let a = e.text - self.text_base;
        Some(Edit {
            start: e.start,
            old_end: e.old_end,
            text: &self.text[a..a + e.len],
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.entries.len(), Some(self.entries.len()))
    }
}

impl ExactSizeIterator for EditIter<'_> {}

/// A consumer's position in a document's history: the last version it processed.
///
/// 16 bytes, no allocation; one per consumer per document. Typical use: after a change
/// (or when a debounce timer fires), `match cursor.poll(doc)` and feed the edits to the
/// index or the LSP client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    doc: DocId,
    seen: Version,
}

impl Cursor {
    /// A cursor that has seen `doc` at its current version (the consumer has just read the
    /// whole text, e.g. for `didOpen` or `ParsedFile::new`).
    pub fn new(doc: &crate::Document) -> Cursor {
        Cursor {
            doc: doc.id(),
            seen: doc.version(),
        }
    }

    /// The document this cursor follows.
    pub fn doc(&self) -> DocId {
        self.doc
    }

    /// The last version processed.
    pub fn seen(&self) -> Version {
        self.seen
    }

    /// The changes since the last poll, and marks the current version as seen. The caller
    /// must process them before polling again (the borrow of `doc` ensures the document
    /// cannot change in between). A cursor polled on another document gets `Resync`.
    pub fn poll<'d>(&mut self, doc: &'d crate::Document) -> Changes<'d> {
        let current = doc.version();
        let changes = if doc.id() == self.doc {
            doc.changes_since(self.seen)
        } else {
            Changes::Resync {
                doc: doc.id(),
                current,
            }
        };
        self.doc = doc.id();
        self.seen = current;
        changes
    }
}
