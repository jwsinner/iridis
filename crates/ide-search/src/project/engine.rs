//! The project search engine: a fixed pool of workers over the caller's file list, whole-file
//! buffers, the regex crate's literal-accelerated search, results streamed in batches
//! (ADR 0161, docs/perf/b-05-search.md).

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ide_doc::Rope;

use super::filter::PathFilter;
use super::query::{CompiledQuery, SearchCache};

/// A byte range `start..end` (into a file's text, or into a batch's arrays).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    /// First byte (or item).
    pub start: u32,
    /// One past the last.
    pub end: u32,
}

impl Span {
    /// As a `usize` range.
    pub fn range(self) -> std::ops::Range<usize> {
        self.start as usize..self.end as usize
    }

    /// Length.
    pub fn len(self) -> usize {
        (self.end - self.start) as usize
    }

    /// Whether empty.
    pub fn is_empty(self) -> bool {
        self.end == self.start
    }
}

/// Cooperative cancellation shared between the caller and a running search.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the search to stop; workers stop at the next file (or within 4,096 matches of a
    /// huge file), and [`ProjectSearch::run`] returns with `cancelled` set.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`cancel`](Self::cancel) was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// An open document's text, searched instead of the file on disk (dirty buffers, ADR 0121:
/// ide-doc is canonical for open documents).
#[derive(Clone, Debug)]
pub struct Overlay {
    /// Index of the file in the searched file list.
    pub file: u32,
    /// The text (an O(1) clone of the document's rope).
    pub rope: Rope,
    /// The document version the text belongs to.
    pub version: u64,
}

impl Overlay {
    /// The overlay for file `file` from an ide-doc snapshot (`doc.snapshot()`, O(1)).
    pub fn from_snapshot(file: u32, s: &ide_doc::Snapshot) -> Self {
        Overlay {
            file,
            rope: s.rope.clone(),
            version: s.version.get(),
        }
    }
}

/// Where a file's searched text came from; replace refuses to touch it if this no longer
/// holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The file's bytes on disk: length and xxh3-64 of every byte, byte order mark included
    /// (the same hash as `ide_doc::DiskStamp::hash`).
    Disk {
        /// Length in bytes.
        len: u64,
        /// `ide_doc::content_hash` of the bytes.
        hash: u64,
    },
    /// An open document at this version.
    Buffer {
        /// `ide_doc::Version::get()`.
        version: u64,
    },
}

/// One file's matches inside a [`SearchBatch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHits {
    /// Index of the file in the searched file list.
    pub file: u32,
    /// What was searched.
    pub source: Source,
    /// Range into [`SearchBatch::lines`].
    pub lines: Span,
}

/// One matching line.
///
/// Offsets are bytes into the file's *text*: for files on disk the byte order mark is not
/// part of it, matching ide-doc's coordinates, so a hit jumps to the same place in an open
/// editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineHit {
    /// 0-based line number.
    pub line: u32,
    /// Byte offset of the line's first byte.
    pub offset: u32,
    /// Range into [`SearchBatch::preview`]: the line without its terminator, or a window of
    /// it around the first match when the line is longer than the preview limit.
    pub preview: Span,
    /// Byte column (in the line) of the preview's first byte (0 unless windowed).
    pub preview_col: u32,
    /// Range into [`SearchBatch::submatches`]: the matches starting on this line, in order.
    pub submatches: Span,
}

/// A batch of results, streamed to the caller as workers produce them.
///
/// Invariants: all of one file's hits are in one batch, in text order; batches (and files
/// in them) arrive in no particular order across files: order by [`FileHits::file`] for
/// display. Submatch spans are absolute byte offsets in the file's text (a multi-line
/// match's end may lie on a later line).
#[derive(Clone, Debug, Default)]
pub struct SearchBatch {
    /// Files with matches.
    pub files: Vec<FileHits>,
    /// Matching lines.
    pub lines: Vec<LineHit>,
    /// Matches.
    pub submatches: Vec<Span>,
    /// Preview text (lines may not be valid UTF-8; display with `String::from_utf8_lossy`).
    pub preview: Vec<u8>,
}

impl SearchBatch {
    /// The lines of `f`.
    pub fn lines_of(&self, f: &FileHits) -> &[LineHit] {
        &self.lines[f.lines.range()]
    }

    /// The matches on `l`.
    pub fn submatches_of(&self, l: &LineHit) -> &[Span] {
        &self.submatches[l.submatches.range()]
    }

    /// The preview bytes of `l`.
    pub fn preview_of(&self, l: &LineHit) -> &[u8] {
        &self.preview[l.preview.range()]
    }

    /// Number of matches in the batch.
    pub fn match_count(&self) -> usize {
        self.submatches.len()
    }

    fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

/// Limits and tuning of a search.
#[derive(Clone, Debug)]
pub struct SearchOptions {
    /// Stop after this many matches; the summary then says `truncated` (default 20,000).
    pub max_matches: usize,
    /// Longest preview stored per line, in bytes (default 256).
    pub max_preview: usize,
    /// Worker threads; 0 = one per available core, at most 12 (default). 1 searches on the
    /// calling thread (deterministic order; benchmarks).
    pub threads: usize,
    /// Files larger than this are skipped (default 32 MiB; at most 4 GiB).
    pub max_file_bytes: u64,
    /// A worker hands over its batch once it holds this many lines (default 256)...
    pub batch_lines: usize,
    /// ...or once this long has passed since its last hand-over (default 15 ms). Each
    /// worker's first hit is handed over at once, so first results appear immediately.
    pub flush_interval: Duration,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            max_matches: 20_000,
            max_preview: 256,
            threads: 0,
            max_file_bytes: 32 << 20,
            batch_lines: 256,
            flush_interval: Duration::from_millis(15),
        }
    }
}

/// Totals of a finished (or stopped) search.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSummary {
    /// Files read and searched (disk or buffer).
    pub files_searched: usize,
    /// Files with at least one reported match.
    pub files_matched: usize,
    /// Matches reported (≤ `max_matches`).
    pub matches: usize,
    /// The match cap was reached: more matches exist than were reported.
    pub truncated: bool,
    /// The search was cancelled before it finished.
    pub cancelled: bool,
    /// Files skipped because a NUL byte appeared in their first 8 KiB.
    pub skipped_binary: usize,
    /// Files skipped because they exceed `max_file_bytes`.
    pub skipped_large: usize,
    /// Files the path filter excluded.
    pub skipped_filtered: usize,
    /// Files that could not be read (first 64 kept: file index and error kind).
    pub errors: Vec<(u32, io::ErrorKind)>,
    /// Number of unreadable files.
    pub error_count: usize,
}

impl SearchSummary {
    fn merge(&mut self, o: SearchSummary) {
        self.files_searched += o.files_searched;
        self.files_matched += o.files_matched;
        self.skipped_binary += o.skipped_binary;
        self.skipped_large += o.skipped_large;
        self.skipped_filtered += o.skipped_filtered;
        self.error_count += o.error_count;
        for e in o.errors {
            if self.errors.len() < 64 {
                self.errors.push(e);
            }
        }
    }
}

/// A project search over a caller-supplied file list.
///
/// The caller owns the walk (ide-fs) and passes the files as anything `AsRef<Path>`;
/// results refer to files by their index in that slice.
///
/// ```no_run
/// use ide_search::{CancelToken, PathFilter, ProjectSearch, SearchQuery};
/// let files = vec!["lib/a.ex".to_string(), "deps/x/lib/x.ex".to_string()];
/// let q = SearchQuery::literal("defmodule").compile().unwrap();
/// let filter = PathFilter::default(); // deps/, _build/, .git excluded
/// let summary = ProjectSearch::new(&q, &files)
///     .filter(&filter)
///     .run(&CancelToken::new(), |batch| {
///         for f in &batch.files {
///             for l in batch.lines_of(f) {
///                 let _ = (f.file, l.line, String::from_utf8_lossy(batch.preview_of(l)));
///             }
///         }
///     });
/// assert!(!summary.truncated);
/// ```
pub struct ProjectSearch<'a, P> {
    query: &'a CompiledQuery,
    files: &'a [P],
    root: Option<&'a Path>,
    filter: Option<&'a PathFilter>,
    overlays: &'a [Overlay],
    options: SearchOptions,
}

impl<'a, P: AsRef<Path> + Sync> ProjectSearch<'a, P> {
    /// A search for `query` over `files` (absolute, or relative to the process's directory).
    pub fn new(query: &'a CompiledQuery, files: &'a [P]) -> Self {
        ProjectSearch {
            query,
            files,
            root: None,
            filter: None,
            overlays: &[],
            options: SearchOptions::default(),
        }
    }

    /// The project root: the filter sees paths relative to it.
    pub fn root(mut self, root: &'a Path) -> Self {
        self.root = Some(root);
        self
    }

    /// Restricts the files searched. Without a filter every listed file is searched (the
    /// caller already chose them).
    pub fn filter(mut self, filter: &'a PathFilter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Open documents whose text replaces the file on disk (dirty buffers).
    pub fn overlays(mut self, overlays: &'a [Overlay]) -> Self {
        self.overlays = overlays;
        self
    }

    /// Limits and tuning.
    pub fn options(mut self, options: SearchOptions) -> Self {
        self.options = options;
        self
    }

    /// Runs the search, calling `sink` on the calling thread with each batch as it arrives,
    /// and returns the totals when every worker is done (or stopped by the cap or `cancel`).
    pub fn run(&self, cancel: &CancelToken, mut sink: impl FnMut(SearchBatch)) -> SearchSummary {
        let mut overlay_index: Vec<(u32, u32)> = self
            .overlays
            .iter()
            .enumerate()
            .map(|(i, o)| (o.file, i as u32))
            .collect();
        overlay_index.sort_unstable();
        let shared = Shared {
            search: self,
            overlay_index,
            next: AtomicUsize::new(0),
            matches: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            truncated: AtomicBool::new(false),
            cancel,
        };
        let threads = match self.options.threads {
            0 => std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(12),
            n => n,
        }
        .min(self.files.len().max(1));
        let mut summary = SearchSummary::default();
        if threads <= 1 {
            let mut w = Worker::new(&shared);
            w.run(&mut sink);
            summary.merge(w.stats);
        } else {
            let (tx, rx) = mpsc::sync_channel::<SearchBatch>(threads * 2);
            std::thread::scope(|scope| {
                let handles: Vec<_> = (0..threads)
                    .map(|_| {
                        let tx = tx.clone();
                        let shared = &shared;
                        scope.spawn(move || {
                            let mut w = Worker::new(shared);
                            w.run(&mut |b| {
                                let _ = tx.send(b);
                            });
                            w.stats
                        })
                    })
                    .collect();
                drop(tx);
                for batch in rx {
                    sink(batch);
                }
                for h in handles {
                    if let Ok(s) = h.join() {
                        summary.merge(s);
                    }
                }
            });
        }
        summary.matches = shared
            .matches
            .load(Ordering::Relaxed)
            .min(self.options.max_matches);
        summary.truncated = shared.truncated.load(Ordering::Relaxed);
        summary.cancelled = cancel.is_cancelled();
        summary
    }
}

struct Shared<'s, 'a, P> {
    search: &'s ProjectSearch<'a, P>,
    overlay_index: Vec<(u32, u32)>,
    next: AtomicUsize,
    matches: AtomicUsize,
    stop: AtomicBool,
    truncated: AtomicBool,
    cancel: &'s CancelToken,
}

impl<P> Shared<'_, '_, P> {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.cancel.is_cancelled()
    }

    fn overlay(&self, file: u32) -> Option<&Overlay> {
        let i = self
            .overlay_index
            .binary_search_by_key(&file, |&(f, _)| f)
            .ok()?;
        Some(&self.search.overlays[self.overlay_index[i].1 as usize])
    }
}

/// Files handed to a worker per atomic increment.
const CHUNK: usize = 8;
/// Bytes inspected for a NUL to call a file binary (git's heuristic).
const BINARY_PROBE: usize = 8 << 10;

struct Worker<'w, 's, 'a, P> {
    shared: &'w Shared<'s, 'a, P>,
    cache: regex_automata::meta::Cache,
    buf: Vec<u8>,
    rel: String,
    batch: SearchBatch,
    stats: SearchSummary,
    last_flush: Instant,
    flushed_once: bool,
}

impl<'w, 's, 'a, P: AsRef<Path> + Sync> Worker<'w, 's, 'a, P> {
    fn new(shared: &'w Shared<'s, 'a, P>) -> Self {
        Worker {
            shared,
            cache: shared.search.query.cache(),
            buf: Vec::new(),
            rel: String::new(),
            batch: SearchBatch::default(),
            stats: SearchSummary::default(),
            last_flush: Instant::now(),
            flushed_once: false,
        }
    }

    fn run(&mut self, emit: &mut impl FnMut(SearchBatch)) {
        let files = self.shared.search.files;
        'outer: loop {
            let start = self.shared.next.fetch_add(CHUNK, Ordering::Relaxed);
            if start >= files.len() {
                break;
            }
            let end = (start + CHUNK).min(files.len());
            for (i, f) in files[start..end].iter().enumerate() {
                if self.shared.stopped() {
                    break 'outer;
                }
                self.file((start + i) as u32, f.as_ref());
                let opts = &self.shared.search.options;
                if !self.batch.is_empty()
                    && (!self.flushed_once
                        || self.batch.lines.len() >= opts.batch_lines
                        || self.last_flush.elapsed() >= opts.flush_interval)
                {
                    self.flush(emit);
                }
            }
        }
        if !self.batch.is_empty() {
            self.flush(emit);
        }
    }

    fn flush(&mut self, emit: &mut impl FnMut(SearchBatch)) {
        let cap = self.batch.lines.len().max(16);
        let full = std::mem::replace(
            &mut self.batch,
            SearchBatch {
                files: Vec::with_capacity(16),
                lines: Vec::with_capacity(cap),
                submatches: Vec::with_capacity(cap),
                preview: Vec::with_capacity(cap * 64),
            },
        );
        emit(full);
        self.flushed_once = true;
        self.last_flush = Instant::now();
    }

    fn allowed(&mut self, path: &Path) -> bool {
        let Some(filter) = self.shared.search.filter else {
            return true;
        };
        let rel = match self.shared.search.root {
            Some(root) => path.strip_prefix(root).unwrap_or(path),
            None => path,
        };
        self.rel.clear();
        let lossy;
        let s = match rel.to_str() {
            Some(s) => s,
            None => {
                lossy = rel.to_string_lossy();
                &lossy
            }
        };
        if std::path::MAIN_SEPARATOR == '\\' {
            self.rel
                .extend(s.chars().map(|c| if c == '\\' { '/' } else { c }));
        } else {
            self.rel.push_str(s);
        }
        filter.allows(&self.rel)
    }

    fn file(&mut self, index: u32, path: &Path) {
        if !self.allowed(path) {
            self.stats.skipped_filtered += 1;
            return;
        }
        let shared = self.shared;
        let source;
        let text_start;
        if let Some(o) = shared.overlay(index) {
            self.buf.clear();
            for chunk in o.rope.chunks() {
                self.buf.extend_from_slice(chunk.as_bytes());
            }
            source = Source::Buffer { version: o.version };
            text_start = 0;
        } else {
            match self.read(path) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    self.stats.error_count += 1;
                    if self.stats.errors.len() < 64 {
                        self.stats.errors.push((index, e.kind()));
                    }
                    return;
                }
            }
            if memchr::memchr(0, &self.buf[..self.buf.len().min(BINARY_PROBE)]).is_some() {
                self.stats.skipped_binary += 1;
                return;
            }
            // Hashed lazily below, only when the file has matches.
            source = Source::Disk { len: 0, hash: 0 };
            text_start = if self.buf.starts_with(b"\xEF\xBB\xBF") {
                3
            } else {
                0
            };
        }
        self.stats.files_searched += 1;
        let file_line_start = self.batch.lines.len();
        let file_sub_start = self.batch.submatches.len();
        let file_prev_start = self.batch.preview.len();
        let n = collect_hits(
            shared.search.query,
            &mut self.cache,
            &self.buf[text_start..],
            shared.search.options.max_preview,
            &mut self.batch,
            &shared.stop,
            shared.cancel,
        );
        if n == 0 {
            return;
        }
        let cap = shared.search.options.max_matches;
        let before = shared.matches.fetch_add(n, Ordering::Relaxed);
        let keep = cap.saturating_sub(before).min(n);
        if keep < n {
            shared.truncated.store(true, Ordering::Relaxed);
            shared.stop.store(true, Ordering::Relaxed);
            truncate_hits(
                &mut self.batch,
                file_line_start,
                file_sub_start,
                file_prev_start,
                keep,
            );
            if keep == 0 {
                return;
            }
        }
        let source = match source {
            Source::Disk { .. } => Source::Disk {
                len: self.buf.len() as u64,
                hash: ide_doc::content_hash(&self.buf),
            },
            s => s,
        };
        self.stats.files_matched += 1;
        self.batch.files.push(FileHits {
            file: index,
            source,
            lines: Span {
                start: file_line_start as u32,
                end: self.batch.lines.len() as u32,
            },
        });
    }

    /// Reads the file into `buf`; `Ok(false)` if it was skipped as too large.
    fn read(&mut self, path: &Path) -> io::Result<bool> {
        let mut f = File::open(path)?;
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let max = self
            .shared
            .search
            .options
            .max_file_bytes
            .min(u32::MAX as u64);
        if len > max {
            self.stats.skipped_large += 1;
            return Ok(false);
        }
        self.buf.clear();
        self.buf.reserve(len as usize + 1);
        f.read_to_end(&mut self.buf)?;
        if self.buf.len() as u64 > max {
            self.stats.skipped_large += 1;
            return Ok(false);
        }
        Ok(true)
    }
}

/// Removes this file's hits beyond the first `keep` matches.
fn truncate_hits(b: &mut SearchBatch, line0: usize, sub0: usize, prev0: usize, keep: usize) {
    let sub_end = sub0 + keep;
    b.submatches.truncate(sub_end);
    let mut li = line0;
    while li < b.lines.len() && (b.lines[li].submatches.start as usize) < sub_end {
        let l = &mut b.lines[li];
        l.submatches.end = l.submatches.end.min(sub_end as u32);
        li += 1;
    }
    b.lines.truncate(li);
    let prev_end = b.lines.last().map_or(prev0, |l| l.preview.end as usize);
    b.preview.truncate(prev_end.max(prev0));
}

/// Line bookkeeping while walking matches in order.
struct Lines {
    line: u32,
    start: usize,
    /// End of the current line (index of its `\n`, or the text length).
    end: usize,
}

impl Lines {
    fn new(text: &[u8]) -> Self {
        Lines {
            line: 0,
            start: 0,
            end: memchr::memchr(b'\n', text).unwrap_or(text.len()),
        }
    }

    /// Moves to the line containing `pos` (`pos` ≥ the current line's start). Returns
    /// whether the line changed.
    #[inline]
    fn seek(&mut self, text: &[u8], pos: usize) -> bool {
        if pos <= self.end {
            return false;
        }
        let gap = &text[self.end..pos];
        self.line += count_lf(gap) as u32;
        self.start = self.end + memchr::memrchr(b'\n', gap).map_or(0, |p| p + 1);
        self.end = memchr::memchr(b'\n', &text[pos..]).map_or(text.len(), |p| pos + p);
        true
    }
}

/// Number of `\n` bytes (vectorized by LLVM: a compare-and-add over the slice).
#[inline]
pub(crate) fn count_lf(s: &[u8]) -> usize {
    s.iter().map(|&b| (b == b'\n') as usize).sum()
}

/// Appends `text`'s matches to `out` as line hits; returns the number of matches.
fn collect_hits(
    q: &CompiledQuery,
    cache: &mut regex_automata::meta::Cache,
    text: &[u8],
    max_preview: usize,
    out: &mut SearchBatch,
    stop: &AtomicBool,
    cancel: &CancelToken,
) -> usize {
    let mut lines = Lines::new(text);
    let mut n = 0usize;
    let mut have_line = false;
    q.for_each_match(cache, text, |s, e, _| {
        let changed = lines.seek(text, s);
        if changed || !have_line {
            have_line = true;
            let mut ls = lines.start;
            let mut le = lines.end;
            if le > ls && text[le - 1] == b'\r' {
                le -= 1;
            }
            let mut col = 0;
            if le - ls > max_preview {
                // A window around the first match, cut at character boundaries.
                let mut ws = s.saturating_sub(max_preview / 4).max(ls);
                while ws < s && text[ws] & 0xC0 == 0x80 {
                    ws += 1;
                }
                let mut we = (ws + max_preview).min(le);
                while we > ws && we < le && text[we] & 0xC0 == 0x80 {
                    we -= 1;
                }
                col = ws - ls;
                (ls, le) = (ws, we);
            }
            let p0 = out.preview.len() as u32;
            out.preview.extend_from_slice(&text[ls..le]);
            let sub = out.submatches.len() as u32;
            out.lines.push(LineHit {
                line: lines.line,
                offset: lines.start as u32,
                preview: Span {
                    start: p0,
                    end: out.preview.len() as u32,
                },
                preview_col: col as u32,
                submatches: Span {
                    start: sub,
                    end: sub,
                },
            });
        }
        out.submatches.push(Span {
            start: s as u32,
            end: e as u32,
        });
        if let Some(l) = out.lines.last_mut() {
            l.submatches.end = out.submatches.len() as u32;
        }
        n += 1;
        !(n.is_multiple_of(4096) && (stop.load(Ordering::Relaxed) || cancel.is_cancelled()))
    });
    n
}

/// Searches one text in memory (no files, no threads): the same matching and line
/// bookkeeping as [`ProjectSearch`], for a single buffer (e.g. find in the current file).
/// Appends to `out` as file `file` with `source`; returns the number of matches.
pub fn search_text(
    query: &CompiledQuery,
    cache: &mut SearchCache,
    text: &[u8],
    file: u32,
    source: Source,
    max_preview: usize,
    out: &mut SearchBatch,
) -> usize {
    let line0 = out.lines.len() as u32;
    let n = collect_hits(
        query,
        &mut cache.0,
        text,
        max_preview,
        out,
        &AtomicBool::new(false),
        &CancelToken::new(),
    );
    if n > 0 {
        out.files.push(FileHits {
            file,
            source,
            lines: Span {
                start: line0,
                end: out.lines.len() as u32,
            },
        });
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SearchQuery;

    #[test]
    fn line_numbers_previews_and_crlf() {
        let q = SearchQuery::literal("ab").compile().unwrap();
        let mut b = SearchBatch::default();
        let text = b"x\r\nab ab\r\n\r\nzab\n";
        let n = search_text(
            &q,
            &mut q.search_cache(),
            text,
            0,
            Source::Buffer { version: 1 },
            256,
            &mut b,
        );
        assert_eq!(n, 3);
        let ls = b.lines_of(&b.files[0]);
        assert_eq!(ls.len(), 2);
        assert_eq!((ls[0].line, ls[0].offset), (1, 3));
        assert_eq!(b.preview_of(&ls[0]), b"ab ab");
        assert_eq!(
            b.submatches_of(&ls[0]),
            [Span { start: 3, end: 5 }, Span { start: 6, end: 8 }]
        );
        assert_eq!((ls[1].line, b.preview_of(&ls[1])), (3, &b"zab"[..]));
    }

    #[test]
    fn long_lines_are_windowed() {
        let q = SearchQuery::literal("needle").compile().unwrap();
        let mut text = "é".repeat(500);
        text.push_str("needle");
        text.push_str(&"x".repeat(500));
        let mut b = SearchBatch::default();
        search_text(
            &q,
            &mut q.search_cache(),
            text.as_bytes(),
            0,
            Source::Buffer { version: 1 },
            64,
            &mut b,
        );
        let l = b.lines[0];
        let p = std::str::from_utf8(b.preview_of(&l)).expect("cut at char boundaries");
        assert!(p.contains("needle") && p.len() <= 64);
        let s = b.submatches_of(&l)[0];
        assert_eq!(&text[s.range()], "needle");
        assert_eq!(&text[l.preview_col as usize..][..p.len()], p);
    }

    #[test]
    fn truncation_keeps_exactly_the_cap() {
        let q = SearchQuery::literal("a").compile().unwrap();
        let mut b = SearchBatch::default();
        search_text(
            &q,
            &mut q.search_cache(),
            b"aa\naaa\na",
            0,
            Source::Buffer { version: 1 },
            256,
            &mut b,
        );
        truncate_hits(&mut b, 0, 0, 0, 4);
        assert_eq!(b.submatches.len(), 4);
        assert_eq!(b.lines.len(), 2);
        assert_eq!(b.lines[1].submatches, Span { start: 2, end: 4 });
        assert_eq!(b.preview, b"aaaaa");
    }
}
