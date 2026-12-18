//! The status engine's index stat data saved across opens (ticket P-03, ADR 0302).
//!
//! `git status` writes refreshed stat data back into `.git/index`; Iridis never writes
//! the index (ADR 0220), so what its tracked-file check learned (a racily clean file hashed
//! and found unchanged, a file touched but not modified) lived only in memory and was
//! hashed again after every restart. The engine now:
//!
//! - after a whole-worktree pass, sets its in-memory index timestamp to the pass's start
//!   (git's racy-git protocol: an entry whose file was last modified before that instant
//!   and whose stat data matches is clean without reading it), so the next refresh in the
//!   same session hashes nothing it already checked; and
//! - on close saves every entry's stat data and that timestamp, keyed by the on-disk
//!   index's checksum; on the next open, if `.git/index` still has that checksum, the
//!   saved stat data and timestamp replace the file's.
//!
//! The saved state is exactly what the engine held in memory, and a file changed while
//! closed fails the stat comparison as it would have in the running session. Any other
//! index (rewritten by git, skip-hash) discards the file.
//!
//! Format (`<dir>/<xxh3-128 of the git and work directories>.stat`, little-endian):
//!
//! ```text
//! header (64 bytes)
//!   0  magic   b"IRIDGITS"
//!   8  format  u32   FORMAT
//!  12  zero    u32
//!  16  key     [u8; 16]  xxh3-128 of the git directory, work directory and format
//!  32  zero    [u8; 16]
//!  48  len     u64   payload length
//!  56  check   u64   xxh3-64 of the payload
//! payload
//!   index checksum: length u32, 32 bytes (zero-padded)
//!   entries u32, zero u32, entry fingerprint u64, timestamp: seconds i64, nanoseconds u32,
//!   zero u32
//!   per entry: mtime s, mtime ns, ctime s, ctime ns, dev, ino, uid, gid, size (9 × u32)
//! ```

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

use crate::repo::RepoInfo;

/// Format revision; bump on any layout change.
pub const FORMAT: u32 = 1;
const MAGIC: &[u8; 8] = b"IRIDGITS";
const HEADER: usize = 64;
const FIXED: usize = 4 + 32 + 4 + 4 + 8 + 8 + 4 + 4;
const STAT_REC: usize = 36;

/// `$XDG_CACHE_HOME/iridis/git` or `~/.cache/iridis/git` (Linux),
/// `~/Library/Caches/Iridis/git` (macOS), `%LOCALAPPDATA%\Iridis\cache\git` (Windows):
/// the dependency index cache's base (ADR 0260). `None` without a home directory.
pub fn default_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").map(|p| p.join("Iridis").join("cache"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches/Iridis"))
    } else {
        var("XDG_CACHE_HOME")
            .map(|p| p.join("iridis"))
            .or_else(|| var("HOME").map(|h| h.join(".cache/iridis")))
    };
    base.map(|b| b.join("git"))
}

fn key(info: &RepoInfo) -> [u8; 16] {
    let mut h = Xxh3Default::new();
    for part in [
        &MAGIC[..],
        &FORMAT.to_le_bytes(),
        env!("CARGO_PKG_VERSION").as_bytes(),
        info.git_dir.as_os_str().as_encoded_bytes(),
        info.workdir.as_os_str().as_encoded_bytes(),
    ] {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.digest128().to_le_bytes()
}

/// The file for a repository in `dir`.
pub fn file(dir: &Path, info: &RepoInfo) -> PathBuf {
    let k = key(info);
    let mut name = String::with_capacity(37);
    for b in k {
        for n in [b >> 4, b & 15] {
            name.push(char::from(if n < 10 { b'0' + n } else { b'a' + n - 10 }));
        }
    }
    name.push_str(".stat");
    dir.join(name)
}

/// Stat data read back, applied to the index when it is read.
#[derive(Debug)]
pub(crate) struct SavedStats {
    checksum: Vec<u8>,
    fingerprint: u64,
    timestamp: SystemTime,
    stats: Vec<gix::index::entry::Stat>,
}

impl SavedStats {
    /// Replaces `index`'s stat data and timestamp if it is the index these were saved
    /// for; false (nothing changed) otherwise.
    pub(crate) fn apply(self, index: &mut gix::index::File, fingerprint: u64) -> bool {
        let same = index
            .checksum()
            .is_some_and(|c| c.as_bytes() == &self.checksum[..])
            && index.entries().len() == self.stats.len()
            && fingerprint == self.fingerprint;
        if !same {
            return false;
        }
        for (e, s) in index.entries_mut().iter_mut().zip(self.stats) {
            e.stat = s;
        }
        index.set_timestamp(self.timestamp.into());
        true
    }
}

/// The bytes to save for `index` (`None` without a checksum: nothing to key them by).
pub(crate) fn encode(
    info: &RepoInfo,
    index: &gix::index::File,
    fingerprint: u64,
) -> Option<Vec<u8>> {
    let checksum = index.checksum()?;
    let cs = checksum.as_bytes();
    if cs.len() > 32 {
        return None;
    }
    let ts = SystemTime::from(index.timestamp())
        .duration_since(UNIX_EPOCH)
        .ok()?;
    let entries = index.entries();
    let mut p = Vec::with_capacity(FIXED + entries.len() * STAT_REC);
    p.extend_from_slice(&(cs.len() as u32).to_le_bytes());
    p.extend_from_slice(cs);
    p.resize(4 + 32, 0);
    p.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes());
    p.extend_from_slice(&fingerprint.to_le_bytes());
    p.extend_from_slice(&(ts.as_secs() as i64).to_le_bytes());
    p.extend_from_slice(&ts.subsec_nanos().to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes());
    for e in entries {
        let s = &e.stat;
        for v in [
            s.mtime.secs,
            s.mtime.nsecs,
            s.ctime.secs,
            s.ctime.nsecs,
            s.dev,
            s.ino,
            s.uid,
            s.gid,
            s.size,
        ] {
            p.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut out = Vec::with_capacity(HEADER + p.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&key(info));
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&(p.len() as u64).to_le_bytes());
    out.extend_from_slice(&xxh3_64(&p).to_le_bytes());
    out.extend_from_slice(&p);
    Some(out)
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// Decodes a saved file; `None` if it is not a complete, consistent file for `info`.
pub(crate) fn decode(info: &RepoInfo, bytes: &[u8]) -> Option<SavedStats> {
    if bytes.len() < HEADER + FIXED
        || &bytes[..8] != MAGIC
        || u32_at(bytes, 8) != FORMAT
        || u32_at(bytes, 12) != 0
        || bytes[16..32] != key(info)
        || bytes[32..48] != [0; 16]
    {
        return None;
    }
    let p = &bytes[HEADER..];
    if u64_at(bytes, 48) != p.len() as u64 || xxh3_64(p) != u64_at(bytes, 56) {
        return None;
    }
    let cs_len = u32_at(p, 0) as usize;
    let n = u32_at(p, 36) as usize;
    let secs = u64_at(p, 52) as i64;
    let nanos = u32_at(p, 60);
    if cs_len == 0
        || cs_len > 32
        || p[4 + cs_len..36].iter().any(|&b| b != 0)
        || u32_at(p, 40) != 0
        || u32_at(p, 64) != 0
        || secs < 0
        || nanos >= 1_000_000_000
        || n.checked_mul(STAT_REC)? != p.len() - FIXED
    {
        return None;
    }
    let stats = p[FIXED..]
        .as_chunks::<STAT_REC>()
        .0
        .iter()
        .map(|r| {
            let v = |i: usize| u32_at(r, i * 4);
            gix::index::entry::Stat {
                mtime: gix::index::entry::stat::Time {
                    secs: v(0),
                    nsecs: v(1),
                },
                ctime: gix::index::entry::stat::Time {
                    secs: v(2),
                    nsecs: v(3),
                },
                dev: v(4),
                ino: v(5),
                uid: v(6),
                gid: v(7),
                size: v(8),
            }
        })
        .collect();
    Some(SavedStats {
        checksum: p[4..4 + cs_len].to_vec(),
        fingerprint: u64_at(p, 44),
        timestamp: UNIX_EPOCH + Duration::new(secs as u64, nanos),
        stats,
    })
}

/// Reads the file for `info` in `dir`; a file that fails a check is deleted.
pub(crate) fn load(dir: &Path, info: &RepoInfo) -> Option<SavedStats> {
    let path = file(dir, info);
    let bytes = fs::read(&path).ok()?;
    let saved = decode(info, &bytes);
    if saved.is_none() {
        let _ = fs::remove_file(&path);
    }
    saved
}

/// Writes `bytes` for `info` in `dir` atomically (temporary file, then rename).
pub(crate) fn store(dir: &Path, info: &RepoInfo, bytes: &[u8]) -> io::Result<()> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    fs::create_dir_all(dir)?;
    let path = file(dir, info);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    tmp.push(std::process::id().to_string()); // HOT-OK: once per save
    tmp.push(".");
    tmp.push(SEQ.fetch_add(1, Ordering::Relaxed).to_string()); // HOT-OK: once per save
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}
