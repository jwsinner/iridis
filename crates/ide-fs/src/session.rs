//! The session file: what to reopen (UX-02, spec §8.6 "plain files"; ADR 0144).
//!
//! The core keeps the project root, the open documents in tab order with their disk
//! stamps, the active document, and UI state it does not interpret (cursor and scroll per
//! document, window layout) as opaque strings the UI writes and reads back.
//!
//! Format: one JSON file per project root, `<dir>/<xxh3 of the root path>.json`, plus
//! `<dir>/last.json` naming the most recent root. Writes are atomic (temporary file in the
//! same directory, fsync, rename), so a crash leaves the previous session intact. The read
//! path is one `read` + one parse, measured in `benches/wall_fs.rs` (`session_load`: tens of
//! microseconds for 50 documents), so it fits before the first frame.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ide_doc::{DiskStamp, content_hash};
use serde::{Deserialize, Serialize};

/// Current file format version. Readers accept files with the same major version and
/// ignore unknown fields (additive changes only).
pub const FORMAT: u32 = 1;

/// A saved session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Format version ([`FORMAT`]).
    #[serde(default)]
    pub format: u32,
    /// The project root.
    pub root: PathBuf,
    /// Open documents in tab order.
    #[serde(default)]
    pub documents: Vec<SessionDoc>,
    /// Index into `documents` of the active one.
    #[serde(default)]
    pub active: Option<usize>,
    /// UI layout (panes, sizes, expanded folders...), opaque to the core.
    #[serde(default)]
    pub layout: String,
}

/// One open document.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionDoc {
    /// The file.
    pub path: PathBuf,
    /// Cursor, selections and scroll position, opaque to the core.
    #[serde(default)]
    pub view: String,
    /// The disk stamp when the session was saved, to tell on restore whether the file
    /// changed while the IDE was closed.
    #[serde(default)]
    pub stamp: Option<SavedStamp>,
}

/// A [`DiskStamp`] in a stable, serializable form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedStamp {
    /// Length in bytes.
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch, if known.
    pub mtime_ns: Option<u64>,
    /// xxh3-64 of the content.
    pub hash: u64,
}

impl From<DiskStamp> for SavedStamp {
    fn from(s: DiskStamp) -> Self {
        SavedStamp {
            len: s.len,
            mtime_ns: s.modified_unix_ns().and_then(|n| u64::try_from(n).ok()),
            hash: s.hash,
        }
    }
}

impl SavedStamp {
    /// Whether `bytes` (the file as read now) still match this stamp.
    pub fn matches(&self, bytes: &[u8]) -> bool {
        self.len == bytes.len() as u64 && self.hash == content_hash(bytes)
    }
}

impl Session {
    /// An empty session for `root`.
    pub fn new(root: impl Into<PathBuf>) -> Session {
        Session {
            format: FORMAT,
            root: root.into(),
            ..Session::default()
        }
    }

    /// The active document, if any.
    pub fn active_doc(&self) -> Option<&SessionDoc> {
        self.active.and_then(|i| self.documents.get(i))
    }
}

/// Where session files live (the UI passes `<app data>/sessions`).
#[derive(Clone, Debug)]
pub struct SessionStore {
    dir: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Last {
    root: PathBuf,
}

impl SessionStore {
    /// A store in `dir` (created on first save).
    pub fn new(dir: impl Into<PathBuf>) -> SessionStore {
        SessionStore { dir: dir.into() }
    }

    /// The directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The session file for `root`.
    pub fn path_for(&self, root: &Path) -> PathBuf {
        let h = content_hash(root.as_os_str().as_encoded_bytes());
        let mut name = String::with_capacity(21);
        for i in (0..16).rev() {
            let nib = ((h >> (i * 4)) & 0xF) as u8;
            name.push(char::from(if nib < 10 {
                b'0' + nib
            } else {
                b'a' + nib - 10
            }));
        }
        name.push_str(".json");
        self.dir.join(name)
    }

    /// Reads the session for `root`; `Ok(None)` if there is none, or if the file is
    /// unreadable as a session (a newer major format, corruption): the IDE then starts
    /// empty rather than failing.
    pub fn load(&self, root: &Path) -> io::Result<Option<Session>> {
        let bytes = match fs::read(self.path_for(root)) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(parse(&bytes).filter(|s| s.root == root))
    }

    /// The most recently saved session (for "reopen last project" at startup).
    pub fn load_last(&self) -> io::Result<Option<Session>> {
        let bytes = match fs::read(self.dir.join("last.json")) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        match serde_json::from_slice::<Last>(&bytes) {
            Ok(l) => self.load(&l.root),
            Err(_) => Ok(None),
        }
    }

    /// Saves atomically and records the root as the most recent one.
    pub fn save(&self, session: &Session) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let mut s = session.clone();
        s.format = FORMAT;
        let bytes = serde_json::to_vec_pretty(&s).map_err(io::Error::other)?;
        write_atomic(&self.path_for(&session.root), &bytes)?;
        let last = serde_json::to_vec(&Last {
            root: session.root.clone(),
        })
        .map_err(io::Error::other)?;
        write_atomic(&self.dir.join("last.json"), &last)
    }

    /// Deletes the session for `root`.
    pub fn remove(&self, root: &Path) -> io::Result<()> {
        match fs::remove_file(self.path_for(root)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// Parses session bytes; `None` for a different major format or invalid JSON.
pub fn parse(bytes: &[u8]) -> Option<Session> {
    let s: Session = serde_json::from_slice(bytes).ok()?;
    (s.format == FORMAT).then_some(s)
}

/// A new file per save (`.<name>.iridis-session-<pid>-<seq>`), fsync, rename over the
/// target, fsync of the folder: the one safe writer (ADR 1070), so two saves at once never
/// share a temporary file (VSC-15, ADR 1154).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-session");
    ide_write::write(path, bytes, &OPTS).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn round_trip_and_last() {
        let d = TempDir::new();
        let store = SessionStore::new(d.path().join("sessions"));
        let root = d.path().join("my project ü");
        assert_eq!(store.load(&root).unwrap(), None);
        assert_eq!(store.load_last().unwrap(), None);
        let mut s = Session::new(&root);
        s.documents.push(SessionDoc {
            path: root.join("lib/a b.ex"),
            view: "{\"cursor\":[3,4]}".into(),
            stamp: Some(SavedStamp {
                len: 3,
                mtime_ns: Some(1),
                hash: content_hash(b"abc"),
            }),
        });
        s.documents.push(SessionDoc {
            path: root.join("mix.exs"),
            ..SessionDoc::default()
        });
        s.active = Some(1);
        s.layout = "sidebar=240".into();
        store.save(&s).unwrap();
        let back = store.load(&root).unwrap().unwrap();
        assert_eq!(back, s);
        assert_eq!(back.active_doc().unwrap().path, root.join("mix.exs"));
        assert!(back.documents[0].stamp.unwrap().matches(b"abc"));
        assert_eq!(store.load_last().unwrap().unwrap().root, root);
        // Unknown fields are ignored; another major format is not loaded.
        let p = store.path_for(&root);
        let text = fs::read_to_string(&p)
            .unwrap()
            .replacen("{", "{\"future\": 1,", 1);
        fs::write(&p, text).unwrap();
        assert!(store.load(&root).unwrap().is_some());
        fs::write(&p, "{\"format\": 2, \"root\": \"x\"}").unwrap();
        assert_eq!(store.load(&root).unwrap(), None);
        fs::write(&p, "garbage").unwrap();
        assert_eq!(store.load(&root).unwrap(), None);
        store.remove(&root).unwrap();
        store.remove(&root).unwrap();
    }

    /// VSC-15: two saves at once (two windows of one Iridis, or a save on quit racing the
    /// periodic one) shared the temporary name `<file>.tmp-<pid>` on main: one save renamed
    /// the other's half-written file into place, or failed because the other had renamed
    /// it already. Each save now has its own temporary file, and every save succeeds with a
    /// whole file in place.
    #[test]
    #[allow(clippy::disallowed_macros)] // HOT-OK: tests only
    fn concurrent_saves_each_land_whole() {
        let d = TempDir::new();
        let store = SessionStore::new(d.path().join("sessions"));
        let roots: Vec<PathBuf> = (0..2).map(|i| d.path().join(format!("p{i}"))).collect();
        let errors = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for t in 0..4 {
                let (store, root, errors) = (&store, &roots[t % 2], &errors);
                sc.spawn(move || {
                    for i in 0..200 {
                        let mut s = Session::new(root);
                        s.layout = "x".repeat(1000 + (i * 37 + t * 101) % 4000);
                        if store.save(&s).is_err() {
                            errors.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        assert_eq!(errors.into_inner(), 0, "saves failed");
        for r in &roots {
            assert!(
                store.load(r).unwrap().is_some(),
                "{} unreadable",
                r.display()
            );
        }
        assert!(store.load_last().unwrap().is_some());
        let left: Vec<_> = fs::read_dir(store.dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| n != "last.json" && !n.to_string_lossy().ends_with(".json"))
            .collect();
        assert!(left.is_empty(), "temporary files left: {left:?}");
    }
}
