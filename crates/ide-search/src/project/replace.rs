//! Replace with a full preview (ticket B-05, ADR 0162): edits are computed per file from the
//! text that was searched, shown, then applied by the caller as one undoable operation per
//! file. Nothing is replaced in a file whose content changed since the search.

use std::fs;
use std::io;
use std::path::Path;

use super::engine::{Overlay, Source, Span, count_lf};
use super::query::CompiledQuery;

/// A file to replace in: a file index and the [`Source`] the search reported for it
/// (`FileHits::file`, `FileHits::source`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaceTarget {
    /// Index of the file in the searched file list.
    pub file: u32,
    /// What the search read.
    pub source: Source,
}

/// Why a file is not part of a plan, or why applying it was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictReason {
    /// The file on disk is not the content that was searched (or planned).
    ChangedOnDisk,
    /// The open document is at another version than the one searched (or planned).
    BufferChanged {
        /// The version the plan is based on.
        expected: u64,
        /// The version found (`None`: the document is no longer open / no overlay given).
        found: Option<u64>,
    },
    /// The file no longer exists.
    Deleted,
    /// The file could not be read or written.
    Io(io::ErrorKind),
    /// The file is write-protected: nothing was written (offer "Make writable and
    /// replace?").
    ReadOnly,
    /// The target came from a buffer and cannot be applied to disk (apply it through the
    /// editor), or vice versa.
    WrongSource,
}

/// A refused file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// Index of the file in the searched file list.
    pub file: u32,
    /// Why.
    pub reason: ConflictReason,
}

/// One replacement in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlannedEdit {
    /// Byte range replaced, in the file's text (no byte order mark; ide-doc coordinates).
    pub range: Span,
    /// 0-based line of `range.start`.
    pub line: u32,
    /// Range of the replacement bytes (see [`FilePlan::replacement`]).
    pub replacement: Span,
    /// Whether the edit is applied (the preview lets the user untick single matches).
    pub enabled: bool,
}

/// The replacements for one file, with the text they apply to.
///
/// Invariants: `edits` are sorted and non-overlapping; `original` is the exact text that was
/// searched (BOM stripped, `bom` records it), so [`new_text`](Self::new_text), the preview
/// and the edits all describe the same result.
#[derive(Clone, Debug)]
pub struct FilePlan {
    /// Index of the file in the searched file list.
    pub file: u32,
    /// What was searched (and must still hold when applying).
    pub source: Source,
    bom: bool,
    original: Vec<u8>,
    edits: Vec<PlannedEdit>,
    text: Vec<u8>,
}

/// One line of a replace preview: the line before and after, with the changed ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewLine {
    /// 0-based line number (in the original text).
    pub line: u32,
    /// The line before, as a range into [`Preview::text`].
    pub before: Span,
    /// The line after.
    pub after: Span,
    /// Ranges (into [`Preview::ranges`]) of the replaced bytes, relative to `before`'s start.
    pub removed: Span,
    /// Ranges (into [`Preview::ranges`]) of the inserted bytes, relative to `after`'s start.
    pub inserted: Span,
}

/// A file's preview, filled by [`FilePlan::preview_into`] (reuse it between files).
#[derive(Clone, Debug, Default)]
pub struct Preview {
    /// Lines with at least one enabled edit.
    pub lines: Vec<PreviewLine>,
    /// Text arena.
    pub text: Vec<u8>,
    /// Range arena.
    pub ranges: Vec<Span>,
}

impl Preview {
    /// Bytes of `s` in the text arena.
    pub fn text(&self, s: Span) -> &[u8] {
        &self.text[s.range()]
    }

    /// Ranges of `s` in the range arena.
    pub fn ranges(&self, s: Span) -> &[Span] {
        &self.ranges[s.range()]
    }
}

/// A replace operation over many files: plans for the files that can be replaced safely,
/// conflicts for the rest.
#[derive(Clone, Debug, Default)]
pub struct ReplacePlan {
    /// Files to change.
    pub files: Vec<FilePlan>,
    /// Files left out.
    pub conflicts: Vec<Conflict>,
}

impl ReplacePlan {
    /// Builds the plan: for each target, re-reads its text (the overlay for buffers, the
    /// disk for files), refuses it if it no longer is what was searched, and computes the
    /// replacements with the same matching the search used. `replacement` expands `$1`,
    /// `${name}` and `$$` for regex queries and is used verbatim for literal ones.
    pub fn new<P: AsRef<Path>>(
        query: &CompiledQuery,
        replacement: &str,
        files: &[P],
        targets: &[ReplaceTarget],
        overlays: &[Overlay],
    ) -> ReplacePlan {
        let mut plan = ReplacePlan::default();
        for t in targets {
            match FilePlan::build(query, replacement, files, t, overlays) {
                Ok(Some(f)) => plan.files.push(f),
                Ok(None) => {}
                Err(reason) => plan.conflicts.push(Conflict {
                    file: t.file,
                    reason,
                }),
            }
        }
        plan
    }

    /// Total enabled edits.
    pub fn edit_count(&self) -> usize {
        self.files
            .iter()
            .map(|f| f.edits.iter().filter(|e| e.enabled).count())
            .sum()
    }
}

impl FilePlan {
    fn build<P: AsRef<Path>>(
        query: &CompiledQuery,
        replacement: &str,
        files: &[P],
        t: &ReplaceTarget,
        overlays: &[Overlay],
    ) -> Result<Option<FilePlan>, ConflictReason> {
        let (bom, original) = match t.source {
            Source::Buffer { version } => {
                let o = overlays.iter().find(|o| o.file == t.file);
                match o {
                    Some(o) if o.version == version => {
                        let mut v = Vec::with_capacity(o.rope.len());
                        for c in o.rope.chunks() {
                            v.extend_from_slice(c.as_bytes());
                        }
                        (false, v)
                    }
                    o => {
                        return Err(ConflictReason::BufferChanged {
                            expected: version,
                            found: o.map(|o| o.version),
                        });
                    }
                }
            }
            Source::Disk { len, hash } => {
                let path = files
                    .get(t.file as usize)
                    .ok_or(ConflictReason::Io(io::ErrorKind::NotFound))?;
                let raw = read(path.as_ref())?;
                if raw.len() as u64 != len || ide_doc::content_hash(&raw) != hash {
                    return Err(ConflictReason::ChangedOnDisk);
                }
                let bom = raw.starts_with(b"\xEF\xBB\xBF");
                let mut raw = raw;
                if bom {
                    raw.drain(..3);
                }
                (bom, raw)
            }
        };
        // The replacement's line breaks take the file's ending (JB-14, ADR 1112), so a CRLF
        // file never gets bare `\n`s (nor an LF file `\r\n`s).
        let nl = ide_doc::LineEndings::detect(&original).dominant();
        let replacement: &str = &nl.convert(replacement);
        let mut edits = Vec::new();
        let mut text = Vec::new();
        let mut line = 0u32;
        let mut counted = 0usize;
        let mut cache = query.cache();
        let mut cache2 = query.cache();
        let mut caps = query.captures();
        query.for_each_match(&mut cache, &original, |s, e, hay_end| {
            line += count_lf(&original[counted..s]) as u32;
            counted = s;
            let r0 = text.len() as u32;
            query.expand(
                &mut cache2,
                &mut caps,
                &original,
                hay_end,
                s,
                replacement,
                &mut text,
            );
            edits.push(PlannedEdit {
                range: Span {
                    start: s as u32,
                    end: e as u32,
                },
                line,
                replacement: Span {
                    start: r0,
                    end: text.len() as u32,
                },
                enabled: true,
            });
            true
        });
        if edits.is_empty() {
            return Ok(None);
        }
        Ok(Some(FilePlan {
            file: t.file,
            source: t.source,
            bom,
            original,
            edits,
            text,
        }))
    }

    /// The edits (sorted by position, original coordinates). To apply them as one
    /// transaction in an editor whose edits use coordinates after the previous edit, apply
    /// the enabled ones in reverse order.
    pub fn edits(&self) -> &[PlannedEdit] {
        &self.edits
    }

    /// The replacement bytes of `e`.
    pub fn replacement(&self, e: &PlannedEdit) -> &[u8] {
        &self.text[e.replacement.range()]
    }

    /// The replacement of `e` as text (`None` only if a regex template produced invalid
    /// UTF-8 from a non-UTF-8 file).
    pub fn replacement_str(&self, e: &PlannedEdit) -> Option<&str> {
        std::str::from_utf8(self.replacement(e)).ok()
    }

    /// Enables or disables edit `i`.
    pub fn set_enabled(&mut self, i: usize, on: bool) {
        self.edits[i].enabled = on;
    }

    /// The text that was searched (no byte order mark).
    pub fn original(&self) -> &[u8] {
        &self.original
    }

    /// The text after the enabled edits (no byte order mark).
    pub fn new_text(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.original.len());
        self.write_new_text(&mut out);
        out
    }

    fn write_new_text(&self, out: &mut Vec<u8>) {
        let mut at = 0;
        for e in self.edits.iter().filter(|e| e.enabled) {
            out.extend_from_slice(&self.original[at..e.range.start as usize]);
            out.extend_from_slice(self.replacement(e));
            at = e.range.end as usize;
        }
        out.extend_from_slice(&self.original[at..]);
    }

    /// The file's bytes after the enabled edits (byte order mark restored).
    pub fn new_file_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.original.len() + 3);
        if self.bom {
            out.extend_from_slice(b"\xEF\xBB\xBF");
        }
        self.write_new_text(&mut out);
        out
    }

    /// Checks that an open document still is what the plan is based on: its version for
    /// buffer sources; for disk sources (the file was opened after searching) its text must
    /// equal the searched text.
    pub fn check_buffer(&self, version: u64, text: &[u8]) -> Result<(), Conflict> {
        let ok = match self.source {
            Source::Buffer { version: v } => v == version,
            Source::Disk { .. } => text == self.original.as_slice(),
        };
        if ok {
            Ok(())
        } else {
            Err(self.conflict(match self.source {
                Source::Buffer { version: v } => ConflictReason::BufferChanged {
                    expected: v,
                    found: Some(version),
                },
                Source::Disk { .. } => ConflictReason::ChangedOnDisk,
            }))
        }
    }

    /// Checks that the file at `path` still holds exactly the bytes that were searched.
    pub fn check_disk(&self, path: &Path) -> Result<(), Conflict> {
        let Source::Disk { len, hash } = self.source else {
            return Err(self.conflict(ConflictReason::WrongSource));
        };
        let raw = read(path).map_err(|r| self.conflict(r))?;
        if raw.len() as u64 != len || ide_doc::content_hash(&raw) != hash {
            return Err(self.conflict(ConflictReason::ChangedOnDisk));
        }
        Ok(())
    }

    /// Writes the result to a file that is not open in an editor: checks the disk content
    /// first ([`check_disk`](Self::check_disk)), then writes through [`ide_write`]
    /// (temporary file next to the link's target, `fsync`, rename; a write-protected file is
    /// [`ConflictReason::ReadOnly`]; a write that cannot finish leaves the file untouched). Returns the new bytes' `(len, hash)` for the caller's disk stamp.
    ///
    /// For files open in an editor apply [`edits`](Self::edits) through the editor instead
    /// (one undo group) after [`check_buffer`](Self::check_buffer).
    pub fn apply_to_disk(&self, path: &Path) -> Result<(u64, u64), Conflict> {
        self.check_disk(path)?;
        let bytes = self.new_file_bytes();
        write_atomic(path, &bytes).map_err(|e| {
            self.conflict(if ide_write::is_read_only_file(&e) {
                ConflictReason::ReadOnly
            } else {
                ConflictReason::Io(e.kind())
            })
        })?;
        Ok((bytes.len() as u64, ide_doc::content_hash(&bytes)))
    }

    fn conflict(&self, reason: ConflictReason) -> Conflict {
        Conflict {
            file: self.file,
            reason,
        }
    }

    /// Fills `out` (cleared first) with the lines that change: before and after, with the
    /// replaced and inserted ranges.
    pub fn preview_into(&self, out: &mut Preview) {
        out.lines.clear();
        out.text.clear();
        out.ranges.clear();
        let src = &self.original;
        let mut i = 0;
        let edits = &self.edits;
        while i < edits.len() {
            if !edits[i].enabled {
                i += 1;
                continue;
            }
            let start = edits[i].range.start as usize;
            let ls = memchr::memrchr(b'\n', &src[..start]).map_or(0, |p| p + 1);
            // Edits whose range starts on this line (a multi-line match extends the line).
            let mut j = i;
            let mut le = line_end(src, start);
            let mut max_end = start;
            while j < edits.len() && (edits[j].range.start as usize) <= le {
                let end = edits[j].range.end as usize;
                max_end = max_end.max(end);
                le = le.max(line_end(src, end));
                j += 1;
            }
            // Without the line terminator's `\r`, unless an edit covers it.
            if le > ls && src[le - 1] == b'\r' && max_end < le {
                le -= 1;
            }
            let b0 = out.text.len();
            out.text.extend_from_slice(&src[ls..le]);
            let before = Span {
                start: b0 as u32,
                end: out.text.len() as u32,
            };
            let r0 = out.ranges.len();
            for e in edits[i..j].iter().filter(|e| e.enabled) {
                out.ranges.push(Span {
                    start: e.range.start - ls as u32,
                    end: e.range.end - ls as u32,
                });
            }
            let removed = Span {
                start: r0 as u32,
                end: out.ranges.len() as u32,
            };
            let a0 = out.text.len();
            let mut at = ls;
            let r1 = out.ranges.len();
            for e in edits[i..j].iter().filter(|e| e.enabled) {
                out.text.extend_from_slice(&src[at..e.range.start as usize]);
                let ins = out.text.len() - a0;
                out.text.extend_from_slice(self.replacement(e));
                out.ranges.push(Span {
                    start: ins as u32,
                    end: (out.text.len() - a0) as u32,
                });
                at = e.range.end as usize;
            }
            out.text.extend_from_slice(&src[at..le]);
            out.lines.push(PreviewLine {
                line: edits[i].line,
                before,
                after: Span {
                    start: a0 as u32,
                    end: out.text.len() as u32,
                },
                removed,
                inserted: Span {
                    start: r1 as u32,
                    end: out.ranges.len() as u32,
                },
            });
            i = j;
        }
    }
}

/// Index of the `\n` ending the line that contains `from` (or the text length).
fn line_end(src: &[u8], from: usize) -> usize {
    let from = from.min(src.len());
    memchr::memchr(b'\n', &src[from..]).map_or(src.len(), |p| from + p)
}

fn read(path: &Path) -> Result<Vec<u8>, ConflictReason> {
    fs::read(path).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => ConflictReason::Deleted,
        k => ConflictReason::Io(k),
    })
}

/// Replace in Files on closed files: through the one safe writer (ADR 1070). Symbolic links
/// are followed, a write-protected file is refused, and a write that cannot finish leaves
/// the file as it was (there is no buffer behind a closed file to recover from).
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-replace");
    ide_write::write(path, bytes, &OPTS).map(|_| ())
}
