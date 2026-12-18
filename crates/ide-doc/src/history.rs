//! Undo history: groups of edits with their removed and inserted text in one arena.
//!
//! Layout (ADR 0122): `groups[..cursor]` can be undone, `groups[cursor..]` redone. Edits of
//! all groups sit in one `Vec` in commit order, their text in one `String`, both addressed by
//! *virtual* offsets (`edit_base`/`arena_base` are the virtual offsets of index 0), so
//! dropping the oldest groups is a `drain` from the front without rewriting any offset. The
//! edits of the transaction in progress ("pending") follow the committed ones; a rollback
//! truncates them. Nothing is allocated once the vectors have grown.

/// One edit as recorded: at `start`, `removed` was replaced by `inserted` (coordinates of
/// the document just before this edit).
#[derive(Clone, Copy, Debug)]
pub(crate) struct HistEdit {
    pub start: usize,
    /// Virtual arena offset of the removed text; the inserted text follows it directly.
    text: usize,
    pub removed_len: usize,
    pub inserted_len: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Group {
    /// Virtual index of the group's first edit.
    first: usize,
    len: usize,
}

/// Limits that bound the history's memory. When exceeded, the oldest groups are dropped
/// until the history is at half the limit (amortized O(1) per byte).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryLimits {
    /// Maximum bytes of removed + inserted text kept.
    pub max_bytes: usize,
    /// Maximum number of undo groups kept.
    pub max_groups: usize,
}

impl Default for HistoryLimits {
    fn default() -> Self {
        HistoryLimits {
            max_bytes: 32 << 20,
            max_groups: 10_000,
        }
    }
}

pub(crate) struct History {
    pub enabled: bool,
    groups: Vec<Group>,
    cursor: usize,
    edits: Vec<HistEdit>,
    arena: String,
    edit_base: usize,
    arena_base: usize,
    /// Virtual (edit index, arena offset) where the pending transaction starts.
    pending: Option<(usize, usize)>,
    /// The last group may absorb the next typing or deletion edit.
    open: bool,
    pub limits: HistoryLimits,
}

impl History {
    pub fn new() -> History {
        History {
            enabled: true,
            groups: Vec::with_capacity(256),
            cursor: 0,
            edits: Vec::with_capacity(1024),
            arena: String::with_capacity(16 << 10),
            edit_base: 0,
            arena_base: 0,
            pending: None,
            open: false,
            limits: HistoryLimits::default(),
        }
    }

    fn edits_end(&self) -> usize {
        self.edit_base + self.edits.len()
    }

    fn arena_end(&self) -> usize {
        self.arena_base + self.arena.len()
    }

    /// Forgets everything (on reload, or when a view takes over undo).
    pub fn clear(&mut self) {
        self.groups.clear();
        self.edits.clear();
        self.arena.clear();
        self.edit_base = 0;
        self.arena_base = 0;
        self.cursor = 0;
        self.pending = None;
        self.open = false;
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.groups.len()
    }

    /// Ends the open group: the next edit starts a new one.
    pub fn break_group(&mut self) {
        self.open = false;
    }

    /// Starts a transaction. A new change discards the redo groups.
    pub fn begin(&mut self) {
        debug_assert!(self.pending.is_none());
        if self.cursor < self.groups.len() {
            let first = self.groups[self.cursor].first;
            let text = self.edit(first).text;
            self.groups.truncate(self.cursor);
            self.edits.truncate(first - self.edit_base);
            self.arena.truncate(text - self.arena_base);
            self.open = false;
        }
        self.pending = Some((self.edits_end(), self.arena_end()));
    }

    /// Records one edit of the pending transaction.
    pub fn record<'c>(
        &mut self,
        start: usize,
        removed: impl Iterator<Item = &'c str>,
        inserted: &str,
    ) {
        debug_assert!(self.pending.is_some());
        let text = self.arena_end();
        for chunk in removed {
            self.arena.push_str(chunk);
        }
        let removed_len = self.arena_end() - text;
        self.arena.push_str(inserted);
        self.edits.push(HistEdit {
            start,
            text,
            removed_len,
            inserted_len: inserted.len(),
        });
    }

    /// The pending transaction's edits, newest last (virtual indices).
    pub fn pending_range(&self) -> std::ops::Range<usize> {
        match self.pending {
            Some((first, _)) => first..self.edits_end(),
            None => 0..0,
        }
    }

    /// Discards the pending transaction (after the caller has reverted its edits).
    pub fn rollback(&mut self) {
        if let Some((first, text)) = self.pending.take() {
            self.edits.truncate(first - self.edit_base);
            self.arena.truncate(text - self.arena_base);
        }
    }

    /// Commits the pending transaction as an undo group, coalescing typing and deletions
    /// into the open group.
    pub fn commit(&mut self) {
        let Some((first, text_start)) = self.pending.take() else {
            return;
        };
        let n = self.edits_end() - first;
        if n == 0 {
            return;
        }
        if !self.enabled {
            self.edits.truncate(first - self.edit_base);
            self.arena.truncate(text_start - self.arena_base);
            return;
        }
        let p = self.edit(first);
        let p_kind = if n == 1 { self.kind(&p) } else { Kind::Other };
        let mut merged = false;
        if self.open && p_kind != Kind::Other && self.cursor == self.groups.len() {
            let g = self.groups.len() - 1;
            let last_ix = self.groups[g].first + self.groups[g].len - 1;
            let l = self.edit(last_ix);
            match (self.kind(&l), p_kind) {
                (Kind::Typing, Kind::Typing)
                    if l.start + l.inserted_len == p.start
                        && l.text + l.removed_len + l.inserted_len == p.text =>
                {
                    // Contiguous in the arena: extend the previous insertion.
                    self.edits[last_ix - self.edit_base].inserted_len += p.inserted_len;
                    self.edits.pop();
                    merged = true;
                }
                (Kind::Deleting, Kind::Deleting)
                    if p.start + p.removed_len == l.start || p.start == l.start =>
                {
                    self.groups[g].len += 1;
                    merged = true;
                }
                _ => {}
            }
        }
        if !merged {
            self.groups.push(Group { first, len: n });
            self.cursor = self.groups.len();
        }
        self.open = p_kind != Kind::Other;
        self.enforce_limits();
    }

    fn kind(&self, e: &HistEdit) -> Kind {
        let (removed, inserted) = self.texts(e);
        if e.removed_len == 0 && e.inserted_len > 0 && !inserted.contains('\n') {
            Kind::Typing
        } else if e.inserted_len == 0 && e.removed_len > 0 && !removed.contains('\n') {
            Kind::Deleting
        } else {
            Kind::Other
        }
    }

    fn enforce_limits(&mut self) {
        let over = |h: &History| {
            h.arena.len() > h.limits.max_bytes || h.groups.len() > h.limits.max_groups
        };
        if !over(self) {
            return;
        }
        // Drop the oldest groups until both measures are at most half their limit.
        let mut k = 0;
        while k < self.cursor {
            let rest_groups = self.groups.len() - k;
            let rest_bytes = self.arena_end() - self.edit(self.groups[k].first).text;
            if rest_groups <= self.limits.max_groups / 2 && rest_bytes <= self.limits.max_bytes / 2
            {
                break;
            }
            k += 1;
        }
        if k == self.groups.len() {
            self.clear();
            return;
        }
        let first = self.groups[k].first;
        let text = self.edit(first).text;
        self.groups.drain(..k);
        self.edits.drain(..first - self.edit_base);
        self.arena.drain(..text - self.arena_base);
        self.edit_base = first;
        self.arena_base = text;
        self.cursor -= k;
    }

    pub fn edit(&self, virtual_ix: usize) -> HistEdit {
        self.edits[virtual_ix - self.edit_base]
    }

    /// Removed and inserted text of `e`.
    pub fn texts(&self, e: &HistEdit) -> (&str, &str) {
        let a = e.text - self.arena_base;
        let b = a + e.removed_len;
        (&self.arena[a..b], &self.arena[b..b + e.inserted_len])
    }

    /// Moves the cursor back one group and returns the virtual range of its edits.
    pub fn undo(&mut self) -> Option<std::ops::Range<usize>> {
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        self.open = false;
        let g = self.groups[self.cursor];
        Some(g.first..g.first + g.len)
    }

    /// Moves the cursor forward one group and returns the virtual range of its edits.
    pub fn redo(&mut self) -> Option<std::ops::Range<usize>> {
        if self.cursor == self.groups.len() {
            return None;
        }
        let g = self.groups[self.cursor];
        self.cursor += 1;
        self.open = false;
        Some(g.first..g.first + g.len)
    }

    /// Number of groups that can be undone and redone (for tests and diagnostics).
    pub fn depth(&self) -> (usize, usize) {
        (self.cursor, self.groups.len() - self.cursor)
    }

    /// Bytes of text held.
    pub fn bytes(&self) -> usize {
        self.arena.len()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Typing,
    Deleting,
    Other,
}
