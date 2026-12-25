//! Reading documents from disk, saving them, and disk stamps for external-change detection.

use std::fs;
use std::io::{self, Read as _, Seek as _, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ropey::Rope;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

use crate::id::Version;
use crate::text::{Encoding, LineEndings};

/// The content hash used by [`DiskStamp`] and recovery snapshots (xxh3-64): for B-06 to
/// compare bytes it read itself.
pub fn content_hash(bytes: &[u8]) -> u64 {
    xxh3_64(bytes)
}

/// What a file looked like when we last read or wrote it (ADR 0124).
///
/// Invariants: `len` and `hash` describe the exact bytes of the file, including any byte
/// order mark; `hash` is xxh3-64, a stable algorithm, so stamps can be stored across
/// sessions (B-06 session restore) and compared by a later build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskStamp {
    /// Length in bytes.
    pub len: u64,
    /// Modification time, if the platform reports one.
    pub modified: Option<SystemTime>,
    /// xxh3-64 of the file's bytes.
    pub hash: u64,
}

impl DiskStamp {
    /// The stamp of `bytes` read from a file whose modification time was `modified`. The
    /// length is the bytes' own, never a separate `stat`'s (ADR 1072).
    fn of_bytes(modified: Option<SystemTime>, bytes: &[u8]) -> DiskStamp {
        DiskStamp {
            len: bytes.len() as u64,
            modified,
            hash: xxh3_64(bytes),
        }
    }

    /// Nanoseconds since the Unix epoch of `modified`, or `None` (no time, or before 1970).
    pub fn modified_unix_ns(&self) -> Option<u128> {
        self.modified
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
    }
}

/// How a file on disk relates to a [`DiskStamp`] (the hook B-06's watcher and conflict
/// handling call through [`Document::check_disk`](crate::Document::check_disk)).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskState {
    /// Same length and modification time, or the same content.
    Unchanged,
    /// Modification time changed but the content is the same (e.g. `touch`, a checkout
    /// that rewrote identical bytes). Carries the new stamp to adopt.
    Touched(DiskStamp),
    /// The content differs. Carries the stamp of what is on disk now.
    Modified(DiskStamp),
    /// The file no longer exists.
    Deleted,
}

/// Compares the file at `path` with `stamp`: a `stat` first, the content hash only when the
/// length or modification time differ.
pub fn disk_state(path: &Path, stamp: &DiskStamp) -> io::Result<DiskState> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DiskState::Deleted),
        Err(e) => return Err(e),
    };
    if meta.len() == stamp.len
        && meta.modified().ok() == stamp.modified
        && time_is_fine(stamp.modified)
    {
        return Ok(DiskState::Unchanged);
    }
    let (bytes, now) = match read_stamped(path) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(DiskState::Deleted),
        Err(e) => return Err(e),
    };
    drop(bytes);
    if now.len == stamp.len && now.hash == stamp.hash {
        Ok(DiskState::Touched(now))
    } else {
        Ok(DiskState::Modified(now))
    }
}

/// Whether a modification time is fine enough to trust (length, time) alone (JB-04,
/// ADR 1072). File systems with whole-second or two-second times (FAT, exFAT, HFS+, many
/// SMB and VM shares) give a same-length rewrite within that second the same stamp, so a
/// time with no fraction of a second means: compare the bytes. On nanosecond file systems
/// a whole-second time is a one-in-a-billion chance, and then it costs one read.
pub fn time_is_fine(t: Option<SystemTime>) -> bool {
    t.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .is_some_and(|d| d.subsec_nanos() != 0)
}

/// Reads `path` through one handle and stamps exactly the bytes read (VSC-06, ADR 1072):
/// the length and hash are the bytes' own, and the modification time is the handle's,
/// taken before and after the read. If the file changed during the read (another program
/// rewriting it in place), it is read again; if it keeps changing, the stamp carries no
/// time, so the next comparison hashes the file instead of trusting length and time.
pub(crate) fn read_stamped(path: &Path) -> io::Result<(Vec<u8>, DiskStamp)> {
    let mut f = fs::File::open(path)?;
    let mut bytes = Vec::new();
    for _ in 0..4 {
        let before = f.metadata()?;
        bytes.clear();
        bytes.reserve(before.len() as usize);
        f.read_to_end(&mut bytes)?;
        let after = f.metadata()?;
        let t0 = before.modified().ok();
        let t1 = after.modified().ok();
        if t0 == t1 && before.len() == after.len() && after.len() == bytes.len() as u64 {
            let stamp = DiskStamp::of_bytes(t1, &bytes);
            return Ok((bytes, stamp));
        }
        f.seek(io::SeekFrom::Start(0))?;
    }
    let stamp = DiskStamp::of_bytes(None, &bytes);
    Ok((bytes, stamp))
}

/// A file read and decoded, ready to become a [`Document`](crate::Document).
///
/// Invariants: `text` is the file's content without the byte order mark; when the file was
/// valid UTF-8, `encoding.bom() + text` is byte-identical to the file. When it was not,
/// `lossy` is set, `text` has U+FFFD replacements, and the document opens read-only so the
/// lossy text can never be written back.
#[derive(Debug)]
pub struct LoadedFile {
    pub(crate) path: Option<PathBuf>,
    pub(crate) text: String,
    pub(crate) encoding: Encoding,
    pub(crate) line_endings: LineEndings,
    pub(crate) lossy: bool,
    pub(crate) not_text: Option<NotText>,
    pub(crate) stamp: Option<DiskStamp>,
}

/// What a file that is not plain UTF-8 text looks like, for the editor's notice (VSC-25,
/// JB-35, ADR 1113). Only UTF-8 (with or without a BOM) is ever edited and saved; the
/// others open read-only, except [`NotText::Nul`], whose bytes are valid UTF-8 and so round
/// trip exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotText {
    /// Starts with the UTF-16 little-endian byte order mark `FF FE`.
    Utf16Le,
    /// Starts with the UTF-16 big-endian byte order mark `FE FF`.
    Utf16Be,
    /// Starts with the UTF-32 little-endian byte order mark `FF FE 00 00`.
    Utf32Le,
    /// Starts with the UTF-32 big-endian byte order mark `00 00 FE FF`.
    Utf32Be,
    /// Valid UTF-8 with NUL bytes in its first 8,000 bytes (git's test for binary): likely
    /// binary, or UTF-16 without a byte order mark. Editable: the bytes round trip.
    Nul,
    /// Not valid UTF-8, no known byte order mark: an 8-bit encoding (Latin-1, Windows-1252,
    /// Shift JIS) or binary data.
    Invalid,
}

impl NotText {
    /// The kind of `bytes` (the whole file, byte order mark included); `None` for UTF-8
    /// text. `valid`: the bytes after any UTF-8 byte order mark are valid UTF-8.
    fn of(bytes: &[u8], valid: bool) -> Option<NotText> {
        if bytes.starts_with(b"\xFF\xFE\x00\x00") {
            Some(NotText::Utf32Le)
        } else if bytes.starts_with(b"\x00\x00\xFE\xFF") {
            Some(NotText::Utf32Be)
        } else if bytes.starts_with(b"\xFF\xFE") {
            Some(NotText::Utf16Le)
        } else if bytes.starts_with(b"\xFE\xFF") {
            Some(NotText::Utf16Be)
        } else if !valid {
            Some(NotText::Invalid)
        } else if memchr::memchr(0, &bytes[..bytes.len().min(8000)]).is_some() {
            Some(NotText::Nul)
        } else {
            None
        }
    }

    /// The editor's notice when a file of this kind is opened.
    pub fn notice(self) -> &'static str {
        match self {
            NotText::Utf16Le | NotText::Utf16Be => {
                "File is UTF-16, not UTF-8: opened read-only so it is never saved garbled"
            }
            NotText::Utf32Le | NotText::Utf32Be => {
                "File is UTF-32, not UTF-8: opened read-only so it is never saved garbled"
            }
            NotText::Nul => "File contains NUL bytes: it may be binary",
            NotText::Invalid => "File is not valid UTF-8: opened read-only",
        }
    }
}

impl LoadedFile {
    /// Reads `path` through one handle, then decodes it, stamped from the bytes read
    /// ([`read_stamped`]).
    pub fn read(path: impl Into<PathBuf>) -> io::Result<LoadedFile> {
        let path = path.into();
        let (bytes, stamp) = read_stamped(&path)?;
        Ok(LoadedFile::decode(Some(path), bytes, Some(stamp)))
    }

    /// Decodes bytes that did not come from [`LoadedFile::read`] (a new buffer, a test, a
    /// file read elsewhere). `stamp` is what the bytes on disk looked like, if any.
    pub fn decode(path: Option<PathBuf>, mut bytes: Vec<u8>, stamp: Option<DiskStamp>) -> Self {
        let bom = bytes.starts_with(Encoding::Utf8Bom.bom());
        let encoding = if bom {
            // One memmove, only for files with a BOM.
            bytes.drain(..3);
            Encoding::Utf8Bom
        } else {
            Encoding::Utf8
        };
        let line_endings = LineEndings::detect(&bytes);
        // One validation pass; invalid files fall back to a lossy (read-only) decode.
        let (text, lossy, not_text) = match String::from_utf8(bytes) {
            Ok(s) => {
                let not_text = if bom {
                    None
                } else {
                    NotText::of(s.as_bytes(), true)
                };
                (s, false, not_text)
            }
            Err(e) => {
                let not_text = NotText::of(e.as_bytes(), false);
                (
                    String::from_utf8_lossy(e.as_bytes()).into_owned(),
                    true,
                    not_text,
                )
            }
        };
        LoadedFile {
            path,
            text,
            encoding,
            line_endings,
            lossy,
            not_text,
            stamp,
        }
    }

    /// A new, empty, untitled buffer.
    pub fn untitled(text: impl Into<String>) -> LoadedFile {
        let text = text.into();
        LoadedFile {
            line_endings: LineEndings::detect(text.as_bytes()),
            path: None,
            text,
            encoding: Encoding::Utf8,
            lossy: false,
            not_text: None,
            stamp: None,
        }
    }

    /// The decoded text (no byte order mark).
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The path it was read from.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// UTF-8 with or without BOM.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// Line terminators found.
    pub fn line_endings(&self) -> LineEndings {
        self.line_endings
    }

    /// The file was not valid UTF-8: the text is a lossy decode and must not be saved.
    pub fn is_lossy(&self) -> bool {
        self.lossy
    }

    /// What the file is when it is not plain UTF-8 text (UTF-16, binary): for the notice.
    pub fn not_text(&self) -> Option<NotText> {
        self.not_text
    }

    /// Stamp of the bytes read.
    pub fn stamp(&self) -> Option<DiskStamp> {
        self.stamp
    }
}

/// Why a save failed. Nothing was written unless the variant says otherwise.
#[derive(Debug)]
pub enum SaveError {
    /// The document is read-only (a lossy decode of a non-UTF-8 file).
    ReadOnly,
    /// The document has no path (untitled); use `save_as`.
    NoPath,
    /// The file changed on disk since it was read or last saved (or was deleted, `current`
    /// is `None`). Retry with [`SaveJob::force`] to overwrite.
    Conflict {
        /// What is on disk now.
        current: Option<DiskStamp>,
    },
    /// An I/O error.
    Io(io::Error),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::ReadOnly => f.write_str("the document is read-only"),
            SaveError::NoPath => f.write_str("the document has no path"),
            SaveError::Conflict { current: Some(_) } => f.write_str("the file changed on disk"),
            SaveError::Conflict { current: None } => f.write_str("the file was deleted on disk"),
            SaveError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        SaveError::Io(e)
    }
}

/// A save captured from a document: an O(1) snapshot of the text plus where and how to
/// write it. `Send`, so it can run on a background thread while typing continues; hand the
/// result to [`Document::finish_save`](crate::Document::finish_save).
///
/// Saves of one document are serialised (VSC-01, ADR 1073): a job waits for any other save
/// of the same document to finish, an older version never overwrites a newer one already
/// written (it reports the newer save instead), and the document's own last write is never
/// taken for an external change.
#[derive(Debug, Clone)]
pub struct SaveJob {
    pub(crate) path: PathBuf,
    pub(crate) rope: Rope,
    pub(crate) version: Version,
    pub(crate) encoding: Encoding,
    pub(crate) expected: Option<DiskStamp>,
    pub(crate) force: bool,
    /// A save as: the document takes this path when it ends. Otherwise the save is of the
    /// document's own file, which may move before it ends (ADR 1380).
    pub(crate) save_as: bool,
    /// A save that wrote the document's old path after its file moved: put away once this
    /// job has put the same bytes where the file is now, if it is still that save's own
    /// file there (ADRs 1380, 1400).
    pub(crate) stray: Option<Box<SaveDone>>,
    /// When it was captured, in the order of this document's saves (ADR 1401).
    pub(crate) seq: u64,
    pub(crate) gate: Arc<SaveGate>,
}

/// One document's save lock and the last save it wrote (shared by its [`SaveJob`]s).
#[derive(Debug, Default)]
pub(crate) struct SaveGate {
    #[allow(clippy::disallowed_types)] // HOT-OK: taken once per save, never while typing
    last: std::sync::Mutex<Option<SaveDone>>,
    /// Numbers the document's saves as they are captured (ADR 1401).
    seq: std::sync::atomic::AtomicU64,
}

impl SaveGate {
    /// The next capture's number.
    pub(crate) fn next_seq(&self) -> u64 {
        self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    }
}

/// How many times a save follows its file when it keeps moving while it is saved, before it
/// gives up and says so (ADR 1403).
pub const MOVES_CHASED: usize = 8;

/// Where a stray file goes (ADR 1400): set once by the app (`ide_fs::delete::stray_to_trash`,
/// the system trash). Without one, strays are left where they are and reported.
static STRAY_BIN: std::sync::OnceLock<fn(&Path) -> io::Result<()>> = std::sync::OnceLock::new();

/// Sets where the file a save left at its document's old name goes once the same bytes are
/// where the file is now (ADR 1400): the app passes its trash, so a mistake can be undone.
/// The first call wins. Without it, such files are left and reported
/// ([`SaveDone::stray_left`]).
pub fn set_stray_bin(bin: fn(&Path) -> io::Result<()>) {
    let _ = STRAY_BIN.set(bin);
}

/// How editor saves name their temporary files.
const SAVE: ide_write::Options = ide_write::Options::new("iridis-save");

/// A completed save.
#[derive(Debug, Clone)]
pub struct SaveDone {
    pub(crate) path: PathBuf,
    pub(crate) rope: Rope,
    pub(crate) version: Version,
    pub(crate) stamp: DiskStamp,
    pub(crate) save_as: bool,
    pub(crate) force: bool,
    /// The capture number of the save this is the result of (ADR 1401).
    pub(crate) seq: u64,
    /// The written file's identity (ADR 1400); `None` when not known (a save that wrote
    /// nothing and was restamped where its file moved).
    pub(crate) id: Option<ide_write::FileId>,
    /// The file this save was to replace had moved here during the write (ADR 1402).
    pub(crate) moved_to: Option<PathBuf>,
    /// A stray file of an earlier save that was left where it is (ADR 1380, 1400).
    pub(crate) stray_left: Option<PathBuf>,
}

impl SaveDone {
    /// The version that was written.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Stamp of the written file.
    pub fn stamp(&self) -> DiskStamp {
        self.stamp
    }

    /// Where it was written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A file an earlier save of this document wrote at its old path after the file moved,
    /// which is its own but could not go to the trash (ADR 1380, 1400): it is left there,
    /// a duplicate of the saved file, worth a line in the log and a notice.
    pub fn stray_left(&self) -> Option<&Path> {
        self.stray_left.as_deref()
    }

    /// Where the file this save was to replace had been moved during the write (another
    /// program's rename landing inside it, ADR 1402): the save made a new file at
    /// [`path`](Self::path) instead. The document's file is now there: move the document
    /// (and its tab) to it before [`Document::finish_save`](crate::Document::finish_save),
    /// which then makes the save there and puts this one away. Linux and macOS.
    pub fn moved_to(&self) -> Option<&Path> {
        self.moved_to.as_deref()
    }

    /// This result, recognised as `job`'s at `job`'s path where the file moved with the
    /// bytes it wrote (ADR 1382), stamped `stamp` there. What kind of save it is comes from
    /// the job, not from the earlier write (ADR 1404): a save as restamped is no save as.
    fn restamped(&self, job: &SaveJob, stamp: DiskStamp) -> SaveDone {
        SaveDone {
            path: job.path.clone(),
            rope: self.rope.clone(),
            version: self.version,
            stamp,
            save_as: job.save_as,
            force: job.force,
            seq: job.seq,
            id: None,
            moved_to: None,
            stray_left: None,
        }
    }
}

/// The stamp of `path` if it holds exactly the bytes `stamp` describes (unchanged, or the
/// same bytes with another time).
fn holds(path: &Path, stamp: &DiskStamp) -> Option<DiskStamp> {
    match disk_state(path, stamp) {
        Ok(DiskState::Unchanged) => Some(*stamp),
        Ok(DiskState::Touched(now)) => Some(now),
        _ => None,
    }
}

/// Puts away `stray` (a save's file at its document's old path, ADR 1380) once `done` put
/// the same bytes at the document's path, only if it is still that save's own file there
/// (ADR 1400): the same identity as the file that save wrote, a regular file with no other
/// name, not the file now at the document's path (another name of it: a case-only rename,
/// a linked folder), and exactly what that save wrote (bytes and time). Anything else at
/// the old name is the user's and is left alone. It goes to the app's bin (the trash), never
/// removed outright. `Some` with its path if it is ours and was left (no bin, or the bin
/// refused it).
fn put_away_stray(stray: &SaveDone, done: &SaveDone) -> Option<PathBuf> {
    if stray.path == done.path
        || stray.stamp.len != done.stamp.len
        || stray.stamp.hash != done.stamp.hash
    {
        return None;
    }
    // Without the written file's identity nothing proves the file there is ours.
    let id = stray.id?;
    let ours = match ide_write::entry(&stray.path) {
        Ok(Some(e)) => e.is_file && e.links == 1 && e.id == Some(id),
        Ok(None) | Err(_) => false,
    };
    if !ours {
        return None;
    }
    // The document's file itself under another name.
    if ide_write::entry(&done.path).is_ok_and(|e| e.is_some_and(|e| e.id == Some(id))) {
        return None;
    }
    let same = holds(&stray.path, &stray.stamp)
        .is_some_and(|now| now.modified.is_some() && now.modified == stray.stamp.modified);
    if !same {
        return None;
    }
    match STRAY_BIN.get().map(|bin| bin(&stray.path)) {
        Some(Ok(())) => None,
        Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => None,
        Some(Err(_)) | None => Some(stray.path.clone()),
    }
}

/// `moved` (where the system says a file is, links in its folders resolved) in the terms of
/// `path` (the name it had): under the nearest folder of `path` that resolves to a folder of
/// `moved`. A project opened through a linked folder keeps its own names.
fn in_terms_of(path: &Path, moved: PathBuf) -> PathBuf {
    for dir in path.ancestors().skip(1) {
        if let Ok(real) = fs::canonicalize(dir)
            && let Ok(rest) = moved.strip_prefix(&real)
        {
            return dir.join(rest);
        }
    }
    moved
}

impl SaveJob {
    /// Overwrite even if the file changed on disk (the user chose "Overwrite").
    pub fn force(mut self) -> SaveJob {
        self.force = true;
        self
    }

    /// The version being saved.
    pub fn version(&self) -> Version {
        self.version
    }

    /// Where it will be written.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes the file: waits for any other save of this document, conflict check (unless
    /// forced), then BOM + text through [`ide_write`]: a temporary file in the target's
    /// folder (symbolic links followed), `fsync`, rename, folder `fsync`. A save that cannot
    /// finish (disk full, quota, read-only file) leaves the file as it was.
    ///
    /// If a newer version of this document was already written, or this version was and the
    /// file is still as written, nothing is written and that save is returned (finishing it
    /// again is harmless).
    pub fn run(self) -> Result<SaveDone, SaveError> {
        let mut last = self
            .gate
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The document's own last write: to this path, or (a save of the document's own
        // file) to the path it had, the file having moved here with those bytes since
        // (ADR 1380). Its stamp is the file's here. A save as captured after this job took
        // the document away from its file: its write is not this file's (ADR 1401).
        let ours = last.as_ref().and_then(|w| {
            if w.path == self.path {
                Some((w, w.stamp, false))
            } else if !self.save_as && !(w.save_as && w.seq > self.seq) {
                holds(&self.path, &w.stamp).map(|now| (w, now, true))
            } else {
                None
            }
        });
        if let Some((w, now, moved)) = ours {
            // A newer version is already written; or this very version is, and the file is
            // still as written (a second Ctrl+S, or waiting at close for a save in flight).
            let same_on_disk = || {
                moved
                    || matches!(
                        disk_state(&self.path, &w.stamp),
                        Ok(DiskState::Unchanged | DiskState::Touched(_))
                    )
            };
            if w.version > self.version
                || (w.version == self.version && !self.force && same_on_disk())
            {
                let mut done = if moved {
                    w.restamped(&self, now)
                } else {
                    w.clone()
                };
                if moved {
                    *last = Some(done.clone());
                }
                done.stray_left = self.stray.as_deref().and_then(|s| put_away_stray(s, &done));
                return Ok(done);
            }
        }
        if !self.force {
            check_unchanged(&self.path, self.expected, ours.map(|(_, now, _)| now))?;
        }
        let w = ide_write::write_with(&self.path, &SAVE, |mut out| {
            write_rope(&mut out, self.encoding.bom(), &self.rope)
        })?;
        let (len, hash) = w.value;
        // Only for the path itself: through a link the system names the link's target.
        let moved_to = w
            .moved_to
            .filter(|_| w.path == self.path)
            .map(|m| in_terms_of(&self.path, m));
        let mut done = SaveDone {
            path: self.path,
            rope: self.rope,
            version: self.version,
            stamp: DiskStamp {
                len,
                modified: w.modified,
                hash,
            },
            save_as: self.save_as,
            force: self.force,
            seq: self.seq,
            id: w.id,
            moved_to,
            stray_left: None,
        };
        *last = Some(done.clone());
        done.stray_left = self.stray.as_deref().and_then(|s| put_away_stray(s, &done));
        Ok(done)
    }
}

/// `Ok` if the file is as `expected` (or as this document last wrote it, `own`).
fn check_unchanged(
    path: &Path,
    expected: Option<DiskStamp>,
    own: Option<DiskStamp>,
) -> Result<(), SaveError> {
    if let Some(own) = own
        && matches!(
            disk_state(path, &own)?,
            DiskState::Unchanged | DiskState::Touched(_)
        )
    {
        return Ok(());
    }
    let current = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(SaveError::Io(e)),
        Ok(_) => match expected {
            Some(exp) => match disk_state(path, &exp)? {
                DiskState::Unchanged | DiskState::Touched(_) => return Ok(()),
                DiskState::Modified(now) => Some(now),
                DiskState::Deleted => None,
            },
            None => {
                // A new file must not exist yet.
                Some(read_stamped(path)?.1)
            }
        },
    };
    match (expected, current) {
        (None, None) => Ok(()),
        (_, current) => Err(SaveError::Conflict { current }),
    }
}

/// Streams `prefix` and the rope's chunks through a 256 KiB buffer into `w`, returning the
/// byte count and xxh3-64 of what was written.
pub(crate) fn write_rope(w: &mut impl Write, prefix: &[u8], rope: &Rope) -> io::Result<(u64, u64)> {
    let mut h = Xxh3Default::new();
    let mut buf = io::BufWriter::with_capacity(256 << 10, w);
    h.update(prefix);
    buf.write_all(prefix)?;
    for c in rope.chunks() {
        h.update(c.as_bytes());
        buf.write_all(c.as_bytes())?;
    }
    buf.flush()?;
    Ok((prefix.len() as u64 + rope.len() as u64, h.digest()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_bom_and_lossy() {
        let f = LoadedFile::decode(None, b"\xEF\xBB\xBFa\r\nb".to_vec(), None);
        assert_eq!(f.text(), "a\r\nb");
        assert_eq!(f.encoding(), Encoding::Utf8Bom);
        assert!(!f.is_lossy());
        assert_eq!(f.line_endings().crlf, 1);
        let f = LoadedFile::decode(None, b"a\xFFb".to_vec(), None);
        assert!(f.is_lossy());
        assert_eq!(f.text(), "a\u{FFFD}b");
        let f = LoadedFile::decode(None, b"\xEF\xBB\xBF\xFF".to_vec(), None);
        assert!(f.is_lossy());
        assert_eq!(f.encoding(), Encoding::Utf8Bom);
    }

    #[test]
    fn files_that_are_not_utf8_text_are_named() {
        let kind = |b: &[u8]| LoadedFile::decode(None, b.to_vec(), None).not_text();
        assert_eq!(kind(b"\xFF\xFEa\x00b\x00"), Some(NotText::Utf16Le));
        assert_eq!(kind(b"\xFE\xFF\x00a\x00b"), Some(NotText::Utf16Be));
        assert_eq!(
            kind(b"\xFF\xFE\x00\x00a\x00\x00\x00"),
            Some(NotText::Utf32Le)
        );
        assert_eq!(
            kind(b"\x00\x00\xFE\xFF\x00\x00\x00a"),
            Some(NotText::Utf32Be)
        );
        assert_eq!(kind(b"caf\xE9"), Some(NotText::Invalid));
        // UTF-16 without a byte order mark of ASCII text is valid UTF-8 with NULs.
        assert_eq!(kind(b"a\x00b\x00"), Some(NotText::Nul));
        assert_eq!(kind("défi\r\n".as_bytes()), None);
        assert_eq!(kind(b"\xEF\xBB\xBFx"), None);
        assert_eq!(kind(b""), None);
        for b in [&b"\xFF\xFEa\x00"[..], b"\xFE\xFF\x00a", b"caf\xE9"] {
            assert!(
                LoadedFile::decode(None, b.to_vec(), None).is_lossy(),
                "{b:?}"
            );
        }
        assert!(!LoadedFile::decode(None, b"a\x00".to_vec(), None).is_lossy());
    }
}
