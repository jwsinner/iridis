//! Recovery snapshots: unsaved text written to plain files by a background thread (UX-02,
//! spec §8.6, ADR 0123), and read back after a crash.
//!
//! One file per document, `<dir>/<key>.snap`, `key` being 16 hex digits (xxh3 of the path,
//! or a random-ish value for untitled buffers). Format — a short text header, a blank line,
//! then the text bytes exactly:
//!
//! ```text
//! iridis-recovery 1
//! version 42
//! hash 0123456789abcdef           xxh3-64 of the text bytes
//! len 1212922                     text bytes
//! encoding utf8                   or utf8-bom
//! disk 1212900 1734480000000000000 fedcba9876543210   (len, mtime ns or -, hash) or `disk -`
//! path /home/me/app/lib/a.ex      UTF-8 path without newlines; else `path-hex <hex>`; or `path -`
//!
//! <text>
//! ```
//!
//! Files are written to a temporary name, fsynced and renamed, so a crash during a write
//! leaves the previous snapshot intact.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use ropey::Rope;
use xxhash_rust::xxh3::xxh3_64;

use crate::id::{DocId, Version};
use crate::io::{DiskStamp, write_rope};
use crate::text::Encoding;

const MAGIC: &str = "iridis-recovery 1";
const QUEUE: usize = 16;

pub(crate) struct SnapshotJob {
    pub key: u64,
    pub doc: DocId,
    pub version: Version,
    pub rope: Rope,
    pub encoding: Encoding,
    pub path: Option<std::sync::Arc<Path>>,
    pub disk: Option<DiskStamp>,
}

pub(crate) enum Job {
    Write(SnapshotJob),
    Delete {
        key: u64,
    },
    /// Writes the snapshot to `to` (another folder, a name of its own), then deletes the
    /// document's own snapshot if that write succeeded (`DocStore::close_keeping`).
    Keep {
        job: SnapshotJob,
        to: PathBuf,
    },
}

pub(crate) struct Ack {
    pub doc: DocId,
    pub version: Version,
    pub ok: bool,
    /// The acknowledgement of a [`Job::Keep`] (its document has left the store).
    pub held: bool,
}

/// The background writer: one thread, a bounded queue of jobs, acknowledgements back.
pub(crate) struct RecoveryWriter {
    dir: PathBuf,
    tx: Option<SyncSender<Job>>,
    acks: Receiver<Ack>,
    thread: Option<JoinHandle<()>>,
}

impl RecoveryWriter {
    pub fn spawn(dir: PathBuf) -> io::Result<RecoveryWriter> {
        fs::create_dir_all(&dir)?;
        let (tx, rx) = sync_channel::<Job>(QUEUE);
        let (ack_tx, acks) = std::sync::mpsc::channel();
        let wdir = dir.clone();
        let thread = std::thread::Builder::new()
            .name("ide-doc-recovery".into())
            .spawn(move || {
                for job in rx {
                    match job {
                        Job::Write(j) => {
                            let ok = write_snapshot(&wdir, &j).is_ok();
                            let (doc, version) = (j.doc, j.version);
                            // Release the rope before acknowledging, so the next keystroke
                            // on the input thread finds its leaves unshared.
                            drop(j);
                            let ack = Ack {
                                doc,
                                version,
                                ok,
                                held: false,
                            };
                            if ack_tx.send(ack).is_err() {
                                break;
                            }
                        }
                        Job::Delete { key } => {
                            let _ = fs::remove_file(snapshot_path(&wdir, key));
                        }
                        Job::Keep { job, to } => {
                            // The document has left the store: this write is its text's only
                            // copy. If `to` cannot be written (its folder unwritable, a quota),
                            // the text goes to this instance's folder under a name no document
                            // uses; that folder outlives the session while it holds a
                            // snapshot, and the next start's triage offers it. Only once the
                            // text is on disk does the older snapshot go.
                            let kept = write_snapshot_to(&job, &to).is_ok()
                                || write_kept_fallback(&wdir, &job).is_ok();
                            if kept {
                                let _ = fs::remove_file(snapshot_path(&wdir, job.key));
                            }
                            let ack = Ack {
                                doc: job.doc,
                                version: job.version,
                                ok: kept,
                                held: true,
                            };
                            drop(job);
                            if ack_tx.send(ack).is_err() {
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(RecoveryWriter {
            dir,
            tx: Some(tx),
            acks,
            thread: Some(thread),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Queues a job without blocking; `false` (job dropped, retried at a later tick) when
    /// the queue is full.
    pub fn try_send(&self, job: Job) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.try_send(job).is_ok())
    }

    /// Queues a job, waiting for room (close and shutdown paths only).
    pub fn send(&self, job: Job) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(job);
        }
    }

    pub fn try_ack(&self) -> Option<Ack> {
        self.acks.try_recv().ok()
    }

    pub fn ack_timeout(&self, d: Duration) -> Option<Ack> {
        self.acks.recv_timeout(d).ok()
    }
}

impl Drop for RecoveryWriter {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Stable recovery key for a document path.
pub(crate) fn key_for_path(path: &Path) -> u64 {
    xxh3_64(path.as_os_str().as_encoded_bytes())
}

/// Recovery key for an untitled buffer: unique per process, document and time.
pub(crate) fn key_for_untitled(doc: DocId) -> u64 {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut seed = [0u8; 32];
    seed[..4].copy_from_slice(&std::process::id().to_le_bytes());
    seed[4..8].copy_from_slice(&doc.index.to_le_bytes());
    seed[8..12].copy_from_slice(&doc.generation.to_le_bytes());
    seed[16..32].copy_from_slice(&now.to_le_bytes());
    xxh3_64(&seed)
}

fn hex16(v: u64, out: &mut Vec<u8>) {
    const D: &[u8; 16] = b"0123456789abcdef";
    for i in (0..16).rev() {
        out.push(D[((v >> (i * 4)) & 0xF) as usize]);
    }
}

fn file_name(key: u64, suffix: &str) -> String {
    let mut b = Vec::with_capacity(24);
    hex16(key, &mut b);
    let mut s = String::from_utf8(b).unwrap_or_default();
    s.push_str(suffix);
    s
}

pub(crate) fn snapshot_path(dir: &Path, key: u64) -> PathBuf {
    dir.join(file_name(key, ".snap"))
}

fn write_header(j: &SnapshotJob, text_hash: u64, out: &mut Vec<u8>) {
    let _ = writeln!(out, "{MAGIC}");
    let _ = writeln!(out, "version {}", j.version.get());
    out.extend_from_slice(b"hash ");
    hex16(text_hash, out);
    let _ = writeln!(out, "\nlen {}", j.rope.len());
    out.extend_from_slice(match j.encoding {
        Encoding::Utf8 => b"encoding utf8\n",
        Encoding::Utf8Bom => b"encoding utf8-bom\n",
    });
    match &j.disk {
        Some(s) => {
            let _ = write!(out, "disk {} ", s.len);
            match s.modified_unix_ns() {
                Some(ns) => {
                    let _ = write!(out, "{ns} ");
                }
                None => out.extend_from_slice(b"- "),
            }
            hex16(s.hash, out);
            out.push(b'\n');
        }
        None => out.extend_from_slice(b"disk -\n"),
    }
    match &j.path {
        Some(p) => match p.to_str() {
            Some(s) if !s.contains(['\n', '\r']) => {
                let _ = writeln!(out, "path {s}");
            }
            _ => {
                out.extend_from_slice(b"path-hex ");
                for b in p.as_os_str().as_encoded_bytes() {
                    const D: &[u8; 16] = b"0123456789abcdef";
                    out.push(D[(b >> 4) as usize]);
                    out.push(D[(b & 0xF) as usize]);
                }
                out.push(b'\n');
            }
        },
        None => out.extend_from_slice(b"path -\n"),
    }
    out.push(b'\n');
}

fn rope_hash(rope: &Rope) -> u64 {
    let mut h = xxhash_rust::xxh3::Xxh3Default::new();
    for c in rope.chunks() {
        h.update(c.as_bytes());
    }
    h.digest()
}

fn write_snapshot(dir: &Path, j: &SnapshotJob) -> io::Result<()> {
    let target = snapshot_path(dir, j.key);
    let tmp = dir.join(file_name(j.key, ".snap.tmp"));
    write_snapshot_at(j, &target, &tmp)
}

/// [`Job::Keep`]'s fallback: `<dir>/kept-<key>-<n>.snap`, the first free `n`.
fn write_kept_fallback(dir: &Path, j: &SnapshotJob) -> io::Result<()> {
    let stem = file_name(j.key, "");
    for n in 0u32..1000 {
        let mut name = String::with_capacity(32);
        name.push_str("kept-");
        name.push_str(&stem);
        name.push('-');
        name.push_str(&n.to_string());
        name.push_str(".snap");
        let to = dir.join(name);
        if !to.exists() {
            return write_snapshot_to(j, &to);
        }
    }
    Err(io::Error::other("no free name for a kept snapshot"))
}

/// A kept snapshot at `to` (its folder made if needed), through `<to>.tmp`.
fn write_snapshot_to(j: &SnapshotJob, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut tmp = to.as_os_str().to_owned();
    tmp.push(".tmp");
    write_snapshot_at(j, to, Path::new(&tmp))
}

fn write_snapshot_at(j: &SnapshotJob, target: &Path, tmp: &Path) -> io::Result<()> {
    let mut header = Vec::with_capacity(512);
    write_header(j, rope_hash(&j.rope), &mut header);
    let mut f = fs::File::create(tmp)?;
    write_rope(&mut f, &header, &j.rope)?;
    f.sync_all()?;
    drop(f);
    if let Err(e) = fs::rename(tmp, target) {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(())
}

/// A snapshot read back from the recovery directory.
///
/// Invariant: `text` hashed to the header's hash and has the header's length, so it is
/// exactly the unsaved text at `version`.
#[derive(Debug, Clone)]
pub struct Recovered {
    /// The snapshot file.
    pub file: PathBuf,
    /// The document's path (`None`: an untitled buffer).
    pub path: Option<PathBuf>,
    /// Document version the snapshot was taken at (in the session that crashed).
    pub version: u64,
    /// Encoding to save it with.
    pub encoding: Encoding,
    /// The file on disk as the document knew it; compare with [`Recovered::disk_changed`].
    pub disk: Option<DiskStamp>,
    /// The unsaved text.
    pub text: String,
}

impl Recovered {
    /// The file on disk differs from what the document had loaded or saved (someone
    /// changed it after the crash): offer compare / keep instead of a silent restore.
    pub fn disk_changed(&self) -> io::Result<bool> {
        match (&self.path, &self.disk) {
            (Some(p), Some(s)) => {
                Ok(crate::io::disk_state(p, s)? != crate::io::DiskState::Unchanged)
            }
            (Some(p), None) => Ok(p.exists()),
            (None, _) => Ok(false),
        }
    }

    /// Deletes the snapshot file (after restoring or when the user declines).
    pub fn discard(&self) -> io::Result<()> {
        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Why a snapshot file could not be read back.
#[derive(Debug)]
pub enum RecoveryError {
    /// The file could not be read.
    Io(io::Error),
    /// The header is malformed or the text does not match its length or hash (a torn or
    /// foreign file).
    Corrupt(&'static str),
}

impl std::fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecoveryError::Io(e) => e.fmt(f),
            RecoveryError::Corrupt(why) => write!(f, "corrupt recovery snapshot: {why}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

/// Lists the snapshots in `dir` (ignores temporary files). A missing directory is empty.
pub fn scan(dir: &Path) -> io::Result<Vec<(PathBuf, Result<Recovered, RecoveryError>)>> {
    let mut out = Vec::new();
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e),
    };
    for entry in rd {
        let p = entry?.path();
        if p.extension().is_some_and(|e| e == "snap") {
            let r = read(&p);
            out.push((p, r));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Reads and verifies one snapshot file.
pub fn read(file: &Path) -> Result<Recovered, RecoveryError> {
    let bytes = fs::read(file).map_err(RecoveryError::Io)?;
    parse(file, &bytes)
}

fn parse(file: &Path, bytes: &[u8]) -> Result<Recovered, RecoveryError> {
    use RecoveryError::Corrupt;
    let split = memchr::memmem::find(bytes, b"\n\n").ok_or(Corrupt("no header end"))?;
    let header = std::str::from_utf8(&bytes[..split]).map_err(|_| Corrupt("header not UTF-8"))?;
    let body = &bytes[split + 2..];
    let mut lines = header.lines();
    if lines.next() != Some(MAGIC) {
        return Err(Corrupt("unknown format"));
    }
    let (mut version, mut hash, mut len) = (None, None, None);
    let mut encoding = None;
    let mut disk = None;
    let mut path = None;
    for line in lines {
        let (k, v) = line.split_once(' ').ok_or(Corrupt("header line"))?;
        match k {
            "version" => version = v.parse::<u64>().ok(),
            "hash" => hash = u64::from_str_radix(v, 16).ok(),
            "len" => len = v.parse::<usize>().ok(),
            "encoding" => {
                encoding = match v {
                    "utf8" => Some(Encoding::Utf8),
                    "utf8-bom" => Some(Encoding::Utf8Bom),
                    _ => return Err(Corrupt("encoding")),
                }
            }
            "disk" => disk = Some(parse_disk(v).ok_or(Corrupt("disk"))?),
            "path" => path = Some((v != "-").then(|| PathBuf::from(v))),
            "path-hex" => path = Some(Some(parse_path_hex(v).ok_or(Corrupt("path-hex"))?)),
            _ => {} // unknown keys are ignored (forward compatible within format 1)
        }
    }
    let version = version.ok_or(Corrupt("version"))?;
    let hash = hash.ok_or(Corrupt("hash"))?;
    let len = len.ok_or(Corrupt("len"))?;
    if body.len() != len {
        return Err(Corrupt("length mismatch"));
    }
    if xxh3_64(body) != hash {
        return Err(Corrupt("hash mismatch"));
    }
    let text = String::from_utf8(body.to_vec()).map_err(|_| Corrupt("text not UTF-8"))?;
    Ok(Recovered {
        file: file.to_path_buf(),
        path: path.ok_or(Corrupt("path"))?,
        version,
        encoding: encoding.ok_or(Corrupt("encoding"))?,
        disk: disk.ok_or(Corrupt("disk"))?,
        text,
    })
}

fn parse_disk(v: &str) -> Option<Option<DiskStamp>> {
    if v == "-" {
        return Some(None);
    }
    let mut it = v.split(' ');
    let len = it.next()?.parse::<u64>().ok()?;
    let mtime = it.next()?;
    let modified = if mtime == "-" {
        None
    } else {
        let ns = mtime.parse::<u128>().ok()?;
        let secs = u64::try_from(ns / 1_000_000_000).ok()?;
        let nanos = (ns % 1_000_000_000) as u32;
        Some(SystemTime::UNIX_EPOCH + Duration::new(secs, nanos))
    };
    let hash = u64::from_str_radix(it.next()?, 16).ok()?;
    Some(Some(DiskStamp {
        len,
        modified,
        hash,
    }))
}

fn parse_path_hex(v: &str) -> Option<PathBuf> {
    if !v.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(v.len() / 2);
    for i in (0..v.len()).step_by(2) {
        bytes.push(u8::from_str_radix(v.get(i..i + 2)?, 16).ok()?);
    }
    // The bytes came from `as_encoded_bytes` on this platform (snapshots never move
    // between machines); still, only accept them when they are valid for an OsStr here.
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let j = SnapshotJob {
            key: 7,
            doc: DocId {
                index: 0,
                generation: 0,
            },
            version: Version(42),
            rope: Rope::from_str("héllo\r\nworld\n\n"),
            encoding: Encoding::Utf8Bom,
            path: Some(std::sync::Arc::from(Path::new("/tmp/x y/a.ex"))),
            disk: Some(DiskStamp {
                len: 3,
                modified: Some(SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123)),
                hash: 0xdead_beef,
            }),
        };
        let mut buf = Vec::new();
        write_header(&j, rope_hash(&j.rope), &mut buf);
        let mut text = Vec::new();
        write_rope(&mut text, &[], &j.rope).unwrap();
        buf.extend_from_slice(&text);
        let r = parse(Path::new("k.snap"), &buf).unwrap();
        assert_eq!(r.text, "héllo\r\nworld\n\n");
        assert_eq!(r.version, 42);
        assert_eq!(r.encoding, Encoding::Utf8Bom);
        assert_eq!(r.path.as_deref(), Some(Path::new("/tmp/x y/a.ex")));
        assert_eq!(r.disk, j.disk);
        // A flipped byte is caught.
        let n = buf.len();
        buf[n - 3] ^= 1;
        assert!(matches!(
            parse(Path::new("k.snap"), &buf),
            Err(RecoveryError::Corrupt("hash mismatch"))
        ));
        // A truncated file is caught.
        assert!(parse(Path::new("k.snap"), &buf[..n - 1]).is_err());
    }
}
