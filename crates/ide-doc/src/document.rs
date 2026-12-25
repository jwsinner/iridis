//! One open document: text, version, history, change log, file metadata.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ropey::{LineType, Rope, RopeSlice};

use crate::DiskState;
use crate::diff::{common_prefix, common_suffix};
use crate::history::{History, HistoryLimits};
use crate::id::{DocId, Version};
use crate::io::{DiskStamp, LoadedFile, SaveDone, SaveError, SaveGate, SaveJob, disk_state};
use crate::log::{ChangeLog, Changes, LogLimits};
use crate::text::{Encoding, LineEnding, LineEndings, Pos};

/// Result of a committed change.
///
/// Invariants: `new == old` when nothing changed (an empty transaction), otherwise
/// `new == old.next()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Applied {
    /// The document.
    pub doc: DocId,
    /// Version before the change.
    pub old: Version,
    /// Version after it.
    pub new: Version,
}

impl Applied {
    /// Something changed.
    pub fn changed(&self) -> bool {
        self.new != self.old
    }
}

/// Why an edit was refused. The document is unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The range is reversed or extends past the end of the text.
    OutOfBounds {
        /// Requested range.
        range: Range<usize>,
        /// Text length at that point.
        len: usize,
    },
    /// An offset is inside a multi-byte UTF-8 character.
    NotCharBoundary {
        /// The offending offset.
        offset: usize,
    },
    /// The document is read-only (a lossy decode of a non-UTF-8 file).
    ReadOnly,
    /// An editor view owns this document's edits: apply the change through the view, it
    /// reaches the document through [`Document::sync_from_view`] (ADR 0121).
    ViewAttached,
}

impl std::fmt::Display for EditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EditError::OutOfBounds { range, len } => {
                write!(f, "edit range {range:?} out of bounds (len {len})")
            }
            EditError::NotCharBoundary { offset } => {
                write!(f, "offset {offset} is not on a character boundary")
            }
            EditError::ReadOnly => f.write_str("the document is read-only"),
            EditError::ViewAttached => f.write_str("the document is edited through its view"),
        }
    }
}

impl std::error::Error for EditError {}

/// Why a view sync was refused (B-02 then calls [`Document::resync_from_view`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    /// No view is attached; use transactions.
    NoView,
    /// An edit's ranges do not fit the document or its `after` text. Edits before it were
    /// applied (and versioned); the document is consistent but may lag the view.
    Mismatch {
        /// Index of the offending edit in the batch.
        index: usize,
    },
    /// The view's text differs from the file it was loaded from (`open_viewed`,
    /// `reload_from_view`): the editor changed the text on load.
    ViewDiffers,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::NoView => f.write_str("no view is attached"),
            SyncError::Mismatch { index } => write!(f, "view edit {index} does not fit"),
            SyncError::ViewDiffers => f.write_str("the view's text differs from the file"),
        }
    }
}

impl std::error::Error for SyncError {}

/// A byte located in its line; see `Document::locate`.
struct Located<'a> {
    byte: usize,
    line: usize,
    start: usize,
    /// `text[start..byte]`, when it lies in one chunk.
    prefix: Option<&'a str>,
}

/// One change reported by an editor view, as gpui-kit's `InputEditsEvent` gives it: bytes
/// `start..old_end` of the text before became `start..new_end` of `after`, the view's
/// complete text after this edit.
#[derive(Clone, Copy, Debug)]
pub struct ViewEdit<'r> {
    /// First replaced byte.
    pub start: usize,
    /// One past the last replaced byte, in the text before.
    pub old_end: usize,
    /// One past the last inserted byte, in `after`.
    pub new_end: usize,
    /// The view's text after the edit.
    pub after: &'r Rope,
}

/// A point-in-time copy of a document for background work (save, recovery, formatting):
/// O(1) to take, `Send`, never changes.
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// The document.
    pub doc: DocId,
    /// Version of `rope`.
    pub version: Version,
    /// The text.
    pub rope: Rope,
    /// Encoding to write it with.
    pub encoding: Encoding,
    /// The document's path, if any (shared, so taking a snapshot allocates nothing).
    pub path: Option<Arc<Path>>,
    /// The file as last read or saved.
    pub disk: Option<DiskStamp>,
}

/// Replacements longer than this (on both sides) are narrowed to the bytes that differ
/// before being logged, so a whole-text replacement from the view (IME commit, format,
/// reload) reaches consumers as the small edit it usually is.
const NARROW_MIN: usize = 256;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct RecoveryState {
    /// Version of the last snapshot queued (or written).
    pub queued: Option<Version>,
    /// A snapshot job is in flight.
    pub in_flight: bool,
    /// Version seen at the previous tick (idle detection).
    pub seen_at_tick: Option<Version>,
    /// A snapshot exists on disk (or is queued) and must be deleted when clean.
    pub on_disk: bool,
    /// Version of the last snapshot the writer acknowledged as written (`None` once it is
    /// deleted): [`DocStore::snapshot_all`](crate::DocStore::snapshot_all) counts only these.
    pub written: Option<Version>,
    /// Stable key naming the recovery file.
    pub key: u64,
}

impl RecoveryState {
    /// What the snapshot records besides the text (the path, the disk stamp) changed: the
    /// snapshot of the current version is no longer current, and is written again at the
    /// next tick or `snapshot_all` (ADRs 1360, 1361). A write in flight is not counted as
    /// written when it lands (`DocStore::on_ack` checks `queued`); the file keeps its key, so
    /// the new write replaces the old snapshot.
    pub fn stale(&mut self) {
        self.queued = None;
        self.written = None;
    }
}

/// An open document: the canonical text and everything known about it (spec §8.2, §8.6
/// `SourceDocument`).
///
/// Invariants:
/// - `rope` is the current text; `version` increases by one per committed change.
/// - The change log replays every change from any logged version to `version` exactly.
/// - With a view attached (`has_view`), the text changes only through
///   [`sync_from_view`](Self::sync_from_view)/[`resync_from_view`](Self::resync_from_view)
///   and the view's undo is authoritative; otherwise only through transactions, undo and
///   redo here (ADR 0121).
/// - A lossy (non-UTF-8) document is read-only and can never be saved.
pub struct Document {
    id: DocId,
    rope: Rope,
    version: Version,
    path: Option<Arc<Path>>,
    encoding: Encoding,
    line_endings: LineEndings,
    lossy: bool,
    disk: Option<DiskStamp>,
    /// Version and text last loaded or saved (for undo-aware dirty tracking).
    saved: Option<(Version, Rope)>,
    dirty: bool,
    history: History,
    log: ChangeLog,
    view: bool,
    pub(crate) recovery: RecoveryState,
    /// Serialises this document's saves (ADR 1073).
    save_gate: Arc<SaveGate>,
    /// The newest version a finished save recorded: an older save finishing later is
    /// ignored.
    finished: Option<Version>,
    /// The capture number of the newest save as recorded: a save captured before it ends
    /// at a file that is no longer the document's (ADR 1401).
    save_as_seq: Option<u64>,
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Document")
            .field("id", &self.id)
            .field("version", &self.version)
            .field("len", &self.rope.len())
            .field("path", &self.path)
            .field("dirty", &self.dirty)
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl Document {
    pub(crate) fn from_parts(id: DocId, file: LoadedFile, rope: Rope, view: bool) -> Document {
        let saved = file.stamp.map(|_| (Version::INITIAL, rope.clone()));
        let dirty = saved.is_none() && rope.len() > 0;
        let mut history = History::new();
        history.enabled = !view;
        Document {
            id,
            version: Version::INITIAL,
            log: ChangeLog::new(Version::INITIAL),
            rope,
            path: file.path.map(Arc::from),
            encoding: file.encoding,
            line_endings: file.line_endings,
            lossy: file.lossy,
            disk: file.stamp,
            saved,
            dirty,
            history,
            view,
            recovery: RecoveryState::default(),
            save_gate: Arc::default(),
            finished: None,
            save_as_seq: None,
        }
    }

    /// A headless document from text (tests, tools, untitled buffers). Not dirty-tracked
    /// against any file.
    pub fn from_text(id: DocId, text: &str) -> Document {
        Document::from_parts(id, LoadedFile::untitled(""), Rope::from_str(text), false)
    }

    // ----- identity and text -----

    /// The document's id.
    pub fn id(&self) -> DocId {
        self.id
    }

    /// The current version.
    pub fn version(&self) -> Version {
        self.version
    }

    /// The current text. Cloning it is O(1) (a persistent tree); hold clones briefly, since
    /// the next edit to a shared leaf copies that leaf's path once.
    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.rope.len()
    }

    /// The text is empty.
    pub fn is_empty(&self) -> bool {
        self.rope.len() == 0
    }

    /// A byte range of the text. Panics if out of bounds or not on char boundaries.
    pub fn slice(&self, range: Range<usize>) -> RopeSlice<'_> {
        self.rope.slice(range)
    }

    /// Appends the whole text to `out` (reuse the `String` to avoid allocating).
    pub fn write_text_into(&self, out: &mut String) {
        out.reserve(self.rope.len());
        for c in self.rope.chunks() {
            out.push_str(c);
        }
    }

    /// The whole text as a new `String` (allocates; for `didOpen` or `ParsedFile::new`).
    pub fn text_string(&self) -> String {
        let mut s = String::new();
        self.write_text_into(&mut s);
        s
    }

    /// An O(1) snapshot for background work.
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            doc: self.id,
            version: self.version,
            rope: self.rope.clone(),
            encoding: self.encoding,
            path: self.path.clone(),
            disk: self.disk,
        }
    }

    // ----- positions -----

    /// Number of lines (`\n` count + 1).
    pub fn line_count(&self) -> usize {
        self.rope.len_lines(LineType::LF)
    }

    /// Byte offset where `line` starts, or `None` past the last line.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        (line < self.line_count()).then(|| self.rope.line_to_byte_idx(line, LineType::LF))
    }

    /// End of `line`'s content: the offset of its `\n` (the `\r` of CRLF is content), or
    /// the end of the text for the last line.
    pub fn line_end(&self, line: usize) -> Option<usize> {
        self.line_start(line)?;
        Some(match self.line_start(line + 1) {
            Some(next) => next - 1,
            None => self.rope.len(),
        })
    }

    /// Finds the line of `byte` (clamped, floored to a char boundary) and, when the line's
    /// start is in the same chunk, the text between them: one chunk lookup and one line
    /// lookup instead of the four metric descents the naive conversion costs.
    fn locate(&self, byte: usize) -> Located<'_> {
        let byte = byte.min(self.rope.len());
        let (c, cs) = self.rope.chunk(byte);
        let mut off = byte - cs;
        while !c.is_char_boundary(off) {
            off -= 1;
        }
        let byte = cs + off;
        let line = self.rope.byte_to_line_idx(byte, LineType::LF);
        let head = &c[..off];
        match memchr::memrchr(b'\n', head.as_bytes()) {
            Some(i) => Located {
                byte,
                line,
                start: cs + i + 1,
                prefix: Some(&head[i + 1..]),
            },
            None if cs == 0 => Located {
                byte,
                line,
                start: 0,
                prefix: Some(head),
            },
            None => Located {
                byte,
                line,
                start: self.rope.line_to_byte_idx(line, LineType::LF),
                prefix: None,
            },
        }
    }

    /// Line and UTF-8 byte column of `byte` (clamped to the text length and floored to a
    /// char boundary).
    pub fn pos(&self, byte: usize) -> Pos {
        let l = self.locate(byte);
        Pos {
            line: l.line as u32,
            col: (l.byte - l.start) as u32,
        }
    }

    /// Byte offset of a line and UTF-8 byte column; `None` if the line does not exist, the
    /// column is past the line's content, or not on a char boundary.
    pub fn byte_of(&self, pos: Pos) -> Option<usize> {
        let line = pos.line as usize;
        let start = self.line_start(line)?;
        let b = start.checked_add(pos.col as usize)?;
        if b > self.rope.len() {
            return None;
        }
        let (c, cs) = self.rope.chunk(start);
        if b <= cs + c.len() {
            let seg = &c.as_bytes()[start - cs..b - cs];
            return (memchr::memchr(b'\n', seg).is_none() && c.is_char_boundary(b - cs))
                .then_some(b);
        }
        (self.rope.byte_to_line_idx(b, LineType::LF) == line && self.rope.is_char_boundary(b))
            .then_some(b)
    }

    /// Line and UTF-16 column of `byte` (LSP's default position encoding); `byte` is
    /// clamped to the text and floored to a char boundary.
    pub fn pos_utf16(&self, byte: usize) -> Pos {
        let l = self.locate(byte);
        let col = match l.prefix {
            Some(p) => p.encode_utf16().count(),
            None => self.rope.byte_to_utf16_idx(l.byte) - self.rope.byte_to_utf16_idx(l.start),
        };
        Pos {
            line: l.line as u32,
            col: col as u32,
        }
    }

    /// Byte offset of a line and UTF-16 column; `None` if the line does not exist or the
    /// column is past the line's content. A column inside a surrogate pair maps to the
    /// start of that character.
    pub fn byte_of_utf16(&self, pos: Pos) -> Option<usize> {
        self.byte_of_units(
            pos,
            char::len_utf16,
            |r, b| r.byte_to_utf16_idx(b),
            |r, u| r.utf16_to_byte_idx(u),
        )
    }

    /// Line and char (Unicode scalar) column of `byte`: the unit of gpui-base's
    /// `Position` (`EditorState::apply_lsp_edits`, `cursor_position`).
    pub fn pos_chars(&self, byte: usize) -> Pos {
        let l = self.locate(byte);
        let col = match l.prefix {
            Some(p) => p.chars().count(),
            None => self.rope.byte_to_char_idx(l.byte) - self.rope.byte_to_char_idx(l.start),
        };
        Pos {
            line: l.line as u32,
            col: col as u32,
        }
    }

    /// Byte offset of a line and char column; `None` if the line does not exist or the
    /// column is past the line's content.
    pub fn byte_of_chars(&self, pos: Pos) -> Option<usize> {
        self.byte_of_units(
            pos,
            |_| 1,
            |r, b| r.byte_to_char_idx(b),
            |r, u| r.char_to_byte_idx(u),
        )
    }

    /// Columns in some unit to a byte offset: walks the line's chars within its chunk when
    /// the column is short (the common case), else uses the rope's metric index.
    fn byte_of_units(
        &self,
        pos: Pos,
        unit: fn(char) -> usize,
        to_units: fn(&Rope, usize) -> usize,
        from_units: fn(&Rope, usize) -> usize,
    ) -> Option<usize> {
        let line = pos.line as usize;
        let start = self.line_start(line)?;
        let want = pos.col as usize;
        let (c, cs) = self.rope.chunk(start);
        let seg = &c[start - cs..];
        if want <= 256 {
            let mut units = 0usize;
            for (i, ch) in seg.char_indices() {
                if units == want {
                    return Some(start + i);
                }
                if ch == '\n' {
                    return None;
                }
                let u = unit(ch);
                if units + u > want {
                    return Some(start + i); // inside a surrogate pair
                }
                units += u;
            }
            if units == want && cs + c.len() == self.rope.len() {
                return Some(start + seg.len());
            }
            if cs + c.len() == self.rope.len() {
                return None;
            }
        }
        let end = self.line_end(line)?;
        let u = to_units(&self.rope, start) + want;
        if u > to_units(&self.rope, end) {
            return None;
        }
        Some(self.rope.floor_char_boundary(from_units(&self.rope, u)))
    }

    // ----- metadata -----

    /// Path on disk; `None` for an untitled buffer.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// UTF-8 with or without BOM.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Line terminators found when the text was loaded.
    pub fn line_endings(&self) -> LineEndings {
        self.line_endings
    }

    /// Terminator for new lines (the file's dominant one).
    pub fn newline(&self) -> LineEnding {
        self.line_endings.dominant()
    }

    /// Read-only: the file was not valid UTF-8 and the text is a lossy decode.
    pub fn is_read_only(&self) -> bool {
        self.lossy
    }

    /// The text differs from what was last loaded or saved. Cleared by
    /// [`refresh_dirty`](Self::refresh_dirty) when undo returns to that text.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Re-checks a dirty document against the text last loaded or saved (equal length
    /// first, then a chunk-wise compare: ~40 µs per MB). Call when typing pauses, not per
    /// keystroke. Returns the new dirty state.
    pub fn refresh_dirty(&mut self) -> bool {
        if self.dirty
            && let Some((v, saved)) = &mut self.saved
            && saved.len() == self.rope.len()
            && *saved == self.rope
        {
            *v = self.version;
            self.dirty = false;
        }
        self.dirty
    }

    /// The disk stamp of the last load or save.
    pub fn disk_stamp(&self) -> Option<DiskStamp> {
        self.disk
    }

    /// Compares the file on disk with the last load or save (B-06): `None` for an
    /// untitled document. Adopt a [`DiskState::Touched`] stamp with
    /// [`set_disk_stamp`](Self::set_disk_stamp).
    pub fn check_disk(&self) -> std::io::Result<Option<DiskState>> {
        match (&self.path, &self.disk) {
            (Some(p), Some(s)) => disk_state(p, s).map(Some),
            _ => Ok(None),
        }
    }

    /// Records that the file on disk is now `stamp` (after the user chose "keep mine", or
    /// for a touched file whose content is unchanged).
    pub fn set_disk_stamp(&mut self, stamp: Option<DiskStamp>) {
        if self.disk != stamp {
            self.recovery.stale();
        }
        self.disk = stamp;
    }

    /// Changes the document's path (save-as handles this itself): its file was moved there.
    /// The recovery snapshot follows at the next tick (ADR 1360).
    pub fn set_path(&mut self, path: Option<PathBuf>) {
        if self.path.as_deref() != path.as_deref() {
            self.recovery.stale();
        }
        self.path = path.map(Arc::from);
    }

    /// Sets history limits (memory bound of undo).
    pub fn set_history_limits(&mut self, limits: HistoryLimits) {
        self.history.limits = limits;
    }

    /// Sets change-log limits (how far behind a consumer can fall before resyncing).
    pub fn set_log_limits(&mut self, limits: LogLimits) {
        self.log.limits = limits;
    }

    // ----- consumers -----

    /// The edits from `seen` to the current version (see [`Changes`]). Allocation-free.
    pub fn changes_since(&self, seen: Version) -> Changes<'_> {
        self.log.changes_since(self.id, seen, self.version)
    }

    // ----- editing (headless) -----

    fn check_editable(&self) -> Result<(), EditError> {
        if self.lossy {
            Err(EditError::ReadOnly)
        } else if self.view {
            Err(EditError::ViewAttached)
        } else {
            Ok(())
        }
    }

    /// Starts a transaction: several edits, one version, one undo group. Edits apply
    /// immediately, each to the result of the previous one. Dropping the transaction
    /// without [`commit`](Transaction::commit) reverts its edits.
    pub fn transaction(&mut self) -> Result<Transaction<'_>, EditError> {
        self.check_editable()?;
        let old = self.version;
        Ok(Transaction {
            doc: self,
            old,
            edits: 0,
            begun: false,
            done: false,
        })
    }

    /// Replaces `range` with `text` as one change.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<Applied, EditError> {
        let mut tx = self.transaction()?;
        tx.replace(range, text)?;
        Ok(tx.commit())
    }

    /// Inserts `text` at byte `at` as one change.
    pub fn insert(&mut self, at: usize, text: &str) -> Result<Applied, EditError> {
        self.replace(at..at, text)
    }

    /// Deletes `range` as one change.
    pub fn delete(&mut self, range: Range<usize>) -> Result<Applied, EditError> {
        self.replace(range, "")
    }

    /// Ends the current undo group: the next edit starts a new one even if it would
    /// coalesce (call on cursor moves, focus changes, typing pauses).
    pub fn break_undo_group(&mut self) {
        self.history.break_group();
    }

    /// Something can be undone here (always `false` while a view owns undo).
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Something can be redone here.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Undo groups available to undo and to redo.
    pub fn undo_depth(&self) -> (usize, usize) {
        self.history.depth()
    }

    /// Bytes of text held by the undo history.
    pub fn history_bytes(&self) -> usize {
        self.history.bytes()
    }

    /// Reverts the last undo group as a new change (new version). `Ok(None)` when there is
    /// nothing to undo.
    pub fn undo(&mut self) -> Result<Option<Applied>, EditError> {
        self.check_editable()?;
        let Some(range) = self.history.undo() else {
            return Ok(None);
        };
        let new = self.version.next();
        for i in range.rev() {
            let e = self.history.edit(i);
            let (removed, _) = self.history.texts(&e);
            let end = e.start + e.inserted_len;
            self.log
                .push(new, e.start, end, removed.len(), std::iter::once(removed));
            if end > e.start {
                self.rope.remove(e.start..end);
            }
            if !removed.is_empty() {
                self.rope.insert(e.start, removed);
            }
        }
        Ok(Some(self.finish_change(new)))
    }

    /// Re-applies the last undone group as a new change. `Ok(None)` when there is nothing
    /// to redo.
    pub fn redo(&mut self) -> Result<Option<Applied>, EditError> {
        self.check_editable()?;
        let Some(range) = self.history.redo() else {
            return Ok(None);
        };
        let new = self.version.next();
        for i in range {
            let e = self.history.edit(i);
            let (_, inserted) = self.history.texts(&e);
            let end = e.start + e.removed_len;
            self.log
                .push(new, e.start, end, inserted.len(), std::iter::once(inserted));
            if end > e.start {
                self.rope.remove(e.start..end);
            }
            if !inserted.is_empty() {
                self.rope.insert(e.start, inserted);
            }
        }
        Ok(Some(self.finish_change(new)))
    }

    fn finish_change(&mut self, new: Version) -> Applied {
        let old = self.version;
        self.version = new;
        self.dirty = true;
        self.log.compact();
        Applied {
            doc: self.id,
            old,
            new,
        }
    }

    /// Replaces the text with a reloaded file (B-06 "reload from disk") as one undoable
    /// change narrowed to the bytes that differ; the document is clean afterwards.
    pub fn reload(&mut self, file: LoadedFile) -> Result<Applied, EditError> {
        if self.view {
            return Err(EditError::ViewAttached);
        }
        let new_rope = Rope::from_str(&file.text);
        let (start, old_end, new_end) =
            narrow(&self.rope, &new_rope, 0, self.rope.len(), new_rope.len());
        let lossy = file.lossy;
        self.lossy = false;
        let applied = {
            let mut tx = self.transaction()?;
            if start < old_end || start < new_end {
                tx.replace(start..old_end, &file.text[start..new_end])?;
            }
            tx.commit()
        };
        self.after_reload(file, lossy);
        Ok(applied)
    }

    fn after_reload(&mut self, file: LoadedFile, lossy: bool) {
        self.lossy = lossy;
        self.encoding = file.encoding;
        self.line_endings = file.line_endings;
        self.disk = file.stamp;
        if let Some(p) = file.path {
            self.path = Some(Arc::from(p));
        }
        self.saved = Some((self.version, self.rope.clone()));
        self.dirty = false;
    }

    // ----- view synchronization (ADR 0121) -----

    /// A view (editor) owns edits and undo from now on; this document's own history is
    /// dropped.
    pub fn attach_view(&mut self) {
        self.view = true;
        self.history.enabled = false;
        self.history.clear();
    }

    /// The view is gone; edits go through transactions again, with an empty history.
    pub fn detach_view(&mut self) {
        self.view = false;
        self.history.enabled = true;
        self.history.clear();
    }

    /// A view is attached.
    pub fn has_view(&self) -> bool {
        self.view
    }

    /// Applies the edits an editor view reports for one change and adopts the view's rope
    /// (no copy: the rope's nodes are shared). One version for the whole batch.
    ///
    /// Each edit is checked against the current length and its `after` text; an edit that
    /// does not fit stops the sync with [`SyncError::Mismatch`] (call
    /// [`resync_from_view`](Self::resync_from_view) with the view's text then).
    pub fn sync_from_view<'r>(
        &mut self,
        edits: impl IntoIterator<Item = ViewEdit<'r>>,
    ) -> Result<Applied, SyncError> {
        if !self.view {
            return Err(SyncError::NoView);
        }
        let new = self.version.next();
        let mut n = 0usize;
        let mut result = Ok(());
        for (index, e) in edits.into_iter().enumerate() {
            let len = self.rope.len();
            let fits = e.start <= e.old_end
                && e.old_end <= len
                && e.start <= e.new_end
                && e.new_end <= e.after.len()
                && e.after.len() == len - (e.old_end - e.start) + (e.new_end - e.start);
            if !fits {
                result = Err(SyncError::Mismatch { index });
                break;
            }
            let (start, old_end, new_end) =
                narrow(&self.rope, e.after, e.start, e.old_end, e.new_end);
            if start < old_end || start < new_end {
                let inserted = crate::diff::range_chunks(e.after, start..new_end);
                self.log
                    .push(new, start, old_end, new_end - start, inserted);
                n += 1;
            }
            self.rope = e.after.clone();
        }
        let applied = if n > 0 {
            self.finish_change(new)
        } else {
            Applied {
                doc: self.id,
                old: self.version,
                new: self.version,
            }
        };
        result.map(|()| applied)
    }

    /// Adopts the view's text wholesale, logging the difference as one narrowed edit. Use
    /// after a [`SyncError::Mismatch`] or whenever the view and the document may have
    /// diverged; costs a compare of the differing region (O(n) worst case).
    pub fn resync_from_view(&mut self, view_text: &Rope) -> Result<Applied, SyncError> {
        if !self.view {
            return Err(SyncError::NoView);
        }
        let (start, old_end, new_end) =
            narrow(&self.rope, view_text, 0, self.rope.len(), view_text.len());
        let new = self.version.next();
        let changed = start < old_end || start < new_end;
        if changed {
            let inserted = crate::diff::range_chunks(view_text, start..new_end);
            self.log
                .push(new, start, old_end, new_end - start, inserted);
        }
        self.rope = view_text.clone();
        Ok(if changed {
            self.finish_change(new)
        } else {
            Applied {
                doc: self.id,
                old: self.version,
                new: self.version,
            }
        })
    }

    /// After the view was reloaded with a file's text (`EditorState::set_value`), adopt the
    /// view's rope and the file's metadata; the document is clean afterwards.
    pub fn reload_from_view(
        &mut self,
        file: LoadedFile,
        view_text: &Rope,
    ) -> Result<Applied, SyncError> {
        if *view_text != file.text.as_str() {
            return Err(SyncError::ViewDiffers);
        }
        let lossy = file.lossy;
        let applied = self.resync_from_view(view_text)?;
        self.after_reload(file, lossy);
        Ok(applied)
    }

    // ----- saving -----

    /// Captures a save of the current text to the document's path (O(1); run it anywhere).
    pub fn save_job(&self) -> Result<SaveJob, SaveError> {
        if self.lossy {
            return Err(SaveError::ReadOnly);
        }
        let path = self
            .path
            .as_deref()
            .map(Path::to_path_buf)
            .ok_or(SaveError::NoPath)?;
        self.save_job_to(path)
    }

    /// Captures a save to another path ("save as"). Writing over an existing file other
    /// than the document's own is reported as a conflict unless forced.
    pub fn save_as_job(&self, path: impl Into<PathBuf>) -> Result<SaveJob, SaveError> {
        let mut job = self.save_job_to(path.into())?;
        job.save_as = true;
        Ok(job)
    }

    fn save_job_to(&self, path: PathBuf) -> Result<SaveJob, SaveError> {
        if self.lossy {
            return Err(SaveError::ReadOnly);
        }
        let expected = if self.path.as_deref() == Some(path.as_path()) {
            self.disk
        } else {
            None
        };
        Ok(SaveJob {
            path,
            rope: self.rope.clone(),
            version: self.version,
            encoding: self.encoding,
            expected,
            force: false,
            save_as: false,
            stray: None,
            seq: self.save_gate.next_seq(),
            gate: self.save_gate.clone(),
        })
    }

    /// The same save (text, version, `force`, capture number) to where the file is now, for
    /// a save of the document's own file that moved after it was captured (ADR 1380).
    fn moved_job(
        &self,
        rope: &Rope,
        version: Version,
        force: bool,
        seq: u64,
        stray: Option<SaveDone>,
    ) -> Option<SaveJob> {
        let path = self.path.as_deref()?.to_path_buf();
        Some(SaveJob {
            path,
            rope: rope.clone(),
            version,
            encoding: self.encoding,
            expected: self.disk,
            force,
            save_as: false,
            stray: stray.map(Box::new),
            seq,
            gate: self.save_gate.clone(),
        })
    }

    /// For a save of this document's own file (not a save as) that failed after the file
    /// moved (it ran after the move: the old path was gone): the same save to where the file
    /// is now. `None` if the document is still where the job wrote (ADR 1380).
    pub fn save_job_after_move(&self, job: &SaveJob) -> Option<SaveJob> {
        if job.save_as || self.lossy || self.path.as_deref() == Some(job.path.as_path()) {
            return None;
        }
        if self.save_as_seq.is_some_and(|s| s > job.seq) {
            // A save as since took the document elsewhere (ADR 1401).
            return None;
        }
        self.moved_job(&job.rope, job.version, job.force, job.seq, None)
    }

    /// Records a completed save: disk stamp and the saved text for dirty tracking, and for
    /// a save as the new path. The document stays dirty if it changed while the save ran.
    ///
    /// Finishing an older save after a newer one (saves end in any order) changes nothing.
    ///
    /// A save of the document's own file that ends after the file moved (a rename, a module
    /// move, `git mv` seen by the watcher) records nothing: the document stays where its file
    /// is, and [`Finished::Moved`] holds the same save to that path, to run and finish in its
    /// place (ADR 1380). It writes nothing if the move took the saved bytes along, and
    /// otherwise writes them there and puts the file the save left at the old path away
    /// (ADR 1400).
    ///
    /// A save captured before a save as that was recorded since is not of the document's
    /// file any more (the save as took the document elsewhere and left the old file alone):
    /// it records nothing and moves nothing (ADR 1401).
    pub fn finish_save(&mut self, done: SaveDone) -> Finished {
        let same_path = self.path.as_deref() == Some(done.path.as_path());
        if !done.save_as && self.save_as_seq.is_some_and(|s| s > done.seq) {
            return Finished::Saved;
        }
        if !same_path && !done.save_as && !self.lossy {
            let (rope, version, force, seq) =
                (done.rope.clone(), done.version, done.force, done.seq);
            if let Some(job) = self.moved_job(&rope, version, force, seq, Some(done)) {
                return Finished::Moved(job);
            }
            return Finished::Saved;
        }
        if same_path && self.finished.is_some_and(|v| v > done.version) {
            return Finished::Saved;
        }
        self.finished = Some(done.version);
        if done.save_as {
            self.save_as_seq = Some(self.save_as_seq.unwrap_or(0).max(done.seq));
        }
        if !same_path {
            self.path = Some(Arc::from(done.path));
        }
        // A snapshot of text typed during the save recorded the file before it: written
        // again with the saved file's stamp (ADR 1361).
        self.recovery.stale();
        self.disk = Some(done.stamp);
        self.dirty = done.version != self.version;
        self.saved = Some((done.version, done.rope));
        Finished::Saved
    }

    /// Saves on the calling thread (conflict-checked, atomic, fsynced). A file that moves
    /// while it is saved is followed (ADRs 1380, 1402): the document's path becomes where the
    /// file is, at most [`MOVES_CHASED`](crate::MOVES_CHASED) times (ADR 1403); a file
    /// still moving after that is an error: the last save is not recorded (the document
    /// stays dirty) and every file is left where it is.
    pub fn save(&mut self) -> Result<Version, SaveError> {
        let mut job = self.save_job()?;
        let v = job.version;
        for _ in 0..crate::io::MOVES_CHASED {
            let done = job.run()?;
            if let Some(to) = done.moved_to()
                && self.path.as_deref() == Some(done.path())
            {
                self.set_path(Some(to.to_path_buf()));
            }
            match self.finish_save(done) {
                Finished::Saved => return Ok(v),
                Finished::Moved(again) => job = again,
            }
        }
        Err(SaveError::Io(std::io::Error::other(
            "the file kept moving while it was saved",
        )))
    }
}

/// What [`Document::finish_save`] did with a save's result.
#[must_use = "a save that moved must be run again where the file is now"]
#[derive(Debug)]
pub enum Finished {
    /// Recorded (or older than one already recorded).
    Saved,
    /// The document's file moved after the save was captured, so nothing was recorded: run
    /// this job (off the UI thread, it may write) and finish its result instead (ADR 1380).
    Moved(SaveJob),
}

/// Narrows a replacement of `old[start..old_end]` by `new[start..new_end]` (the rest of the
/// two texts being equal) to the bytes that differ, when it is large.
fn narrow(
    old: &Rope,
    new: &Rope,
    start: usize,
    old_end: usize,
    new_end: usize,
) -> (usize, usize, usize) {
    if old_end - start < NARROW_MIN || new_end - start < NARROW_MIN {
        return (start, old_end, new_end);
    }
    let a = old.slice(start..old_end);
    let b = new.slice(start..new_end);
    let p = common_prefix(a, b);
    let s = common_suffix(a, b, (old_end - start - p).min(new_end - start - p));
    (start + p, old_end - s, new_end - s)
}

/// Edits of one change; see [`Document::transaction`].
///
/// Invariant: while it lives, the document holds the transaction's edits applied; commit
/// makes them one version and one undo group, drop without commit reverts them.
pub struct Transaction<'d> {
    doc: &'d mut Document,
    old: Version,
    edits: usize,
    begun: bool,
    done: bool,
}

impl Transaction<'_> {
    /// Replaces `range` (in the text as left by the previous edits) with `text`.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), EditError> {
        let doc = &mut *self.doc;
        let len = doc.rope.len();
        if range.start > range.end || range.end > len {
            return Err(EditError::OutOfBounds { range, len });
        }
        if range.is_empty() {
            // Pure insertion (typing): the rope checks the boundary during its own descent.
            if text.is_empty() {
                return Ok(());
            }
            if doc.rope.try_insert(range.start, text).is_err() {
                return Err(EditError::NotCharBoundary {
                    offset: range.start,
                });
            }
            if !self.begun {
                doc.history.begin();
                self.begun = true;
            }
            let new = self.old.next();
            doc.history.record(range.start, std::iter::empty(), text);
            doc.log.push(
                new,
                range.start,
                range.start,
                text.len(),
                std::iter::once(text),
            );
            self.edits += 1;
            return Ok(());
        }
        // One chunk lookup checks both boundaries and yields the removed text when the
        // range lies in one leaf (the keystroke case).
        let (c, cs) = doc.rope.chunk(range.start);
        let in_chunk = range.end <= cs + c.len();
        if !c.is_char_boundary(range.start - cs) {
            return Err(EditError::NotCharBoundary {
                offset: range.start,
            });
        }
        let end_ok = if in_chunk {
            c.is_char_boundary(range.end - cs)
        } else {
            doc.rope.is_char_boundary(range.end)
        };
        if !end_ok {
            return Err(EditError::NotCharBoundary { offset: range.end });
        }
        if !self.begun {
            doc.history.begin();
            self.begun = true;
        }
        let new = self.old.next();
        let removed = if in_chunk {
            crate::diff::SliceChunks::One(Some(&c[range.start - cs..range.end - cs]))
        } else {
            crate::diff::range_chunks(&doc.rope, range.clone())
        };
        doc.history.record(range.start, removed, text);
        doc.log.push(
            new,
            range.start,
            range.end,
            text.len(),
            std::iter::once(text),
        );
        doc.rope.remove(range.clone());
        if !text.is_empty() {
            doc.rope.insert(range.start, text);
        }
        self.edits += 1;
        Ok(())
    }

    /// Inserts `text` at byte `at`.
    pub fn insert(&mut self, at: usize, text: &str) -> Result<(), EditError> {
        self.replace(at..at, text)
    }

    /// Deletes `range`.
    pub fn delete(&mut self, range: Range<usize>) -> Result<(), EditError> {
        self.replace(range, "")
    }

    /// The text as left by the edits so far.
    pub fn rope(&self) -> &Rope {
        &self.doc.rope
    }

    /// Commits: one new version (none if there were no edits) and one undo group.
    pub fn commit(mut self) -> Applied {
        self.done = true;
        let doc = &mut *self.doc;
        if self.edits == 0 {
            doc.history.rollback();
            return Applied {
                doc: doc.id,
                old: self.old,
                new: self.old,
            };
        }
        doc.history.commit();
        doc.finish_change(self.old.next())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let doc = &mut *self.doc;
        let range = doc.history.pending_range();
        for i in range.rev() {
            let e = doc.history.edit(i);
            let (removed, _) = doc.history.texts(&e);
            let end = e.start + e.inserted_len;
            if end > e.start {
                doc.rope.remove(e.start..end);
            }
            if !removed.is_empty() {
                doc.rope.insert(e.start, removed);
            }
        }
        doc.history.rollback();
        doc.log.truncate_version(self.old.next());
    }
}
