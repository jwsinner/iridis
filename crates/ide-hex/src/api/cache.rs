//! Response cache (ADR 0231): a small in-memory map in front of one file per URL under the
//! OS cache directory (`~/.cache/iridis/hex`, `~/Library/Caches/Iridis/hex`,
//! `%LOCALAPPDATA%\Iridis\cache\hex`). Entries keep the raw body, the ETag and the fetch
//! time, so a stale entry can be revalidated with `If-None-Match` or shown offline with
//! its age.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Entries kept in memory (search pages are up to ~0.3 MB each).
const MEM_ENTRIES: usize = 64;
/// Files kept on disk; the oldest are removed beyond this.
const DISK_ENTRIES: usize = 1000;
/// Format version, part of the file names, so an incompatible build never reads them.
const FORMAT: u32 = 1;

/// One cached response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The URL.
    pub url: String,
    /// The response's ETag.
    pub etag: Option<String>,
    /// When the body was fetched (or last revalidated).
    pub fetched_at: SystemTime,
    /// HTTP status (200 or 404: a missing package is cached too).
    pub status: u16,
    /// Raw body.
    pub body: Arc<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    url: String,
    etag: Option<String>,
    fetched_at_ms: u64,
    status: u16,
}

/// The default cache directory, or `None` without a home directory.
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
    base.map(|b| b.join("hex"))
}

/// The cache. `Send + Sync`; cheap to share behind the client.
pub struct Cache {
    dir: Option<PathBuf>,
    mem: Mutex<HashMap<String, Entry>>,
}

fn ms(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

impl Cache {
    /// A cache under `dir` (created on first write), or memory only with `None`.
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            mem: Mutex::new(HashMap::new()),
        }
    }

    /// The directory, if on disk.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn file(&self, url: &str) -> Option<PathBuf> {
        let h = ide_doc::content_hash(url.as_bytes());
        self.dir
            .as_ref()
            .map(|d| d.join(format!("v{FORMAT}-{h:016x}.cache")))
    }

    /// The entry for `url`, from memory or disk.
    pub fn get(&self, url: &str) -> Option<Entry> {
        if let Some(e) = self.mem.lock().unwrap_or_else(|e| e.into_inner()).get(url) {
            return Some(e.clone());
        }
        let bytes = std::fs::read(self.file(url)?).ok()?;
        let nl = bytes.iter().position(|b| *b == b'\n')?;
        let h: Header = serde_json::from_slice(&bytes[..nl]).ok()?;
        if h.url != url {
            return None; // hash collision: treat as absent
        }
        let e = Entry {
            url: h.url,
            etag: h.etag,
            fetched_at: UNIX_EPOCH + Duration::from_millis(h.fetched_at_ms),
            status: h.status,
            body: Arc::new(bytes[nl + 1..].to_vec()),
        };
        self.remember(e.clone());
        Some(e)
    }

    fn remember(&self, e: Entry) {
        let mut m = self.mem.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() >= MEM_ENTRIES && !m.contains_key(&e.url) {
            // Evict the oldest fetch.
            if let Some(k) = m
                .iter()
                .min_by_key(|(_, v)| v.fetched_at)
                .map(|(k, _)| k.clone())
            {
                m.remove(&k);
            }
        }
        m.insert(e.url.clone(), e);
    }

    /// Stores `e` in memory and on disk (atomically; disk errors are ignored: the cache is
    /// an optimisation).
    pub fn put(&self, e: Entry) {
        if let Some(f) = self.file(&e.url) {
            let _ = write_entry(&f, &e);
            if let Some(d) = &self.dir {
                prune(d);
            }
        }
        self.remember(e);
    }

    /// Updates the fetch time of `url` after a `304 Not Modified`.
    pub fn touch(&self, url: &str, now: SystemTime) -> Option<Entry> {
        let mut e = self.get(url)?;
        e.fetched_at = now;
        self.put(e.clone());
        Some(e)
    }
}

fn write_entry(f: &Path, e: &Entry) -> io::Result<()> {
    let dir = f.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let h = Header {
        url: e.url.clone(),
        etag: e.etag.clone(),
        fetched_at_ms: ms(e.fetched_at),
        status: e.status,
    };
    let mut bytes = serde_json::to_vec(&h).map_err(io::Error::other)?;
    bytes.push(b'\n');
    bytes.extend_from_slice(&e.body);
    let tmp = f.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, f).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Keeps at most [`DISK_ENTRIES`] files, removing the least recently modified.
fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".cache"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= DISK_ENTRIES {
        return;
    }
    files.sort();
    let excess = files.len() - DISK_ENTRIES * 9 / 10;
    for (_, p) in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_disk() {
        let d = std::env::temp_dir().join(format!("ide-hex-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let c = Cache::new(Some(d.clone()));
        let t = UNIX_EPOCH + Duration::from_millis(1_797_580_680_123);
        c.put(Entry {
            url: "https://hex.pm/api/packages/jason".into(),
            etag: Some("abc".into()),
            fetched_at: t,
            status: 200,
            body: Arc::new(b"{\"name\":\"jason\"}\n".to_vec()),
        });
        let fresh = Cache::new(Some(d.clone()));
        let e = fresh.get("https://hex.pm/api/packages/jason").unwrap();
        assert_eq!(e.etag.as_deref(), Some("abc"));
        assert_eq!(e.fetched_at, t);
        assert_eq!(&e.body[..], b"{\"name\":\"jason\"}\n");
        assert!(fresh.get("https://hex.pm/api/packages/plug").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
