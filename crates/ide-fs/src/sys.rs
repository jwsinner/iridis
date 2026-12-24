//! Directory listing per OS (docs/perf/b-03-walk.md).
//!
//! - Linux/Android: `getdents64` into one reused 64 KiB buffer (rustix `RawDir`, no
//!   allocation per entry), directories opened with `openat` relative to their parent's
//!   descriptor (no path re-resolution), `d_type` for the kind (a `statx` only for
//!   `DT_UNKNOWN` and symlinks).
//! - Elsewhere (Windows, macOS): `std::fs::read_dir` (Windows: `FindFirstFileExW` with
//!   `FindExInfoBasic`; macOS: `getdirentries64`), kind from the listing itself.
//!
//! Both produce the same [`Listing`]; `tests` check they agree on Linux.

use std::io;
use std::path::Path;

use crate::tree::{DirStamp, RACY_NS};

/// What a directory entry is, as far as the walk cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Dir,
    /// A symlink (or Windows junction) to a directory: listed, not followed by default.
    LinkDir,
    /// A symlink to a file, or a broken symlink.
    LinkFile,
}

/// Names of one directory, stored once in a byte arena.
#[derive(Default)]
pub(crate) struct Listing {
    pub(crate) names: String,
    /// `(start, len, kind)` into `names`.
    pub(crate) items: Vec<(u32, u32, Kind)>,
    /// Entries skipped because their name is not valid UTF-8.
    pub(crate) skipped: u32,
}

impl Listing {
    pub(crate) fn clear(&mut self) {
        self.names.clear();
        self.items.clear();
        self.skipped = 0;
    }

    pub(crate) fn name(&self, i: usize) -> &str {
        let (s, l, _) = self.items[i];
        &self.names[s as usize..(s + l) as usize]
    }

    fn push(&mut self, name: &str, kind: Kind) {
        let s = self.names.len() as u32;
        self.names.push_str(name);
        self.items.push((s, name.len() as u32, kind));
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod imp {
    use super::*;
    use rustix::fd::OwnedFd;
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, RawDir, StatxFlags};
    use std::mem::MaybeUninit;

    /// An open directory.
    pub(crate) struct DirHandle(OwnedFd);

    const FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);

    pub(crate) fn open(path: &Path) -> io::Result<DirHandle> {
        rustix::fs::open(path, FLAGS, Mode::empty())
            .map(DirHandle)
            .map_err(io::Error::from)
    }

    /// [`open`] following a symbolic link (a linked folder loaded on request).
    pub(crate) fn open_follow(path: &Path) -> io::Result<DirHandle> {
        rustix::fs::open(path, FLAGS.difference(OFlags::NOFOLLOW), Mode::empty())
            .map(DirHandle)
            .map_err(io::Error::from)
    }

    /// `follow`: the child is a symbolic link to a folder that was loaded on request
    /// (JB-19); without it a link is refused (`ELOOP`), so a walk never leaves the tree by
    /// itself.
    pub(crate) fn open_child(
        parent: &DirHandle,
        _parent_path: &Path,
        name: &str,
        follow: bool,
    ) -> io::Result<DirHandle> {
        let flags = if follow {
            FLAGS.difference(OFlags::NOFOLLOW)
        } else {
            FLAGS
        };
        rustix::fs::openat(&parent.0, name, flags, Mode::empty())
            .map(DirHandle)
            .map_err(io::Error::from)
    }

    /// The open directory's stamp (`fstat`: no path lookup).
    pub(crate) fn stamp(dir: &DirHandle) -> Option<DirStamp> {
        let st = rustix::fs::fstat(&dir.0).ok()?;
        Some(super::make_stamp(
            st.st_mtime as i64 * 1_000_000_000 + st.st_mtime_nsec as i64,
            st.st_ctime as i64 * 1_000_000_000 + st.st_ctime_nsec as i64,
            st.st_ino as u64,
        ))
    }

    /// Reused getdents buffer.
    pub(crate) struct Buf(Vec<MaybeUninit<u8>>);

    impl Buf {
        pub(crate) fn new() -> Self {
            Buf(vec![MaybeUninit::uninit(); 64 * 1024])
        }
    }

    fn kind_at(dir: &DirHandle, name: &std::ffi::CStr, follow: bool) -> Option<FileType> {
        let flags = if follow {
            AtFlags::empty()
        } else {
            AtFlags::SYMLINK_NOFOLLOW
        };
        rustix::fs::statx(&dir.0, name, flags, StatxFlags::TYPE)
            .ok()
            .map(|s| FileType::from_raw_mode(s.stx_mode.into()))
    }

    pub(crate) fn list(
        dir: &DirHandle,
        _path: &Path,
        buf: &mut Buf,
        out: &mut Listing,
    ) -> io::Result<()> {
        out.clear();
        let mut it = RawDir::new(&dir.0, &mut buf.0);
        while let Some(ent) = it.next() {
            let ent = ent.map_err(io::Error::from)?;
            let cname = ent.file_name();
            let bytes = cname.to_bytes();
            if bytes == b"." || bytes == b".." {
                continue;
            }
            let Ok(name) = std::str::from_utf8(bytes) else {
                out.skipped += 1;
                continue;
            };
            let mut ft = ent.file_type();
            if ft == FileType::Unknown {
                ft = kind_at(dir, cname, false).unwrap_or(FileType::RegularFile);
            }
            let kind = match ft {
                FileType::Directory => Kind::Dir,
                FileType::Symlink => match kind_at(dir, cname, true) {
                    Some(FileType::Directory) => Kind::LinkDir,
                    _ => Kind::LinkFile,
                },
                _ => Kind::File,
            };
            out.push(name, kind);
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
mod imp {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// An open directory (a path: `read_dir` opens it).
    pub(crate) struct DirHandle(PathBuf);

    pub(crate) fn open(path: &Path) -> io::Result<DirHandle> {
        let m = fs::metadata(path)?;
        if !m.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "not a directory",
            ));
        }
        Ok(DirHandle(path.to_path_buf()))
    }

    /// The same: `read_dir` follows links anyway.
    pub(crate) fn open_follow(path: &Path) -> io::Result<DirHandle> {
        open(path)
    }

    pub(crate) fn open_child(
        _parent: &DirHandle,
        parent_path: &Path,
        name: &str,
        _follow: bool,
    ) -> io::Result<DirHandle> {
        Ok(DirHandle(parent_path.join(name)))
    }

    /// The directory's stamp.
    pub(crate) fn stamp(dir: &DirHandle) -> Option<DirStamp> {
        super::stamp_path(&dir.0).map(|(s, _)| s)
    }

    /// No buffer is needed on this path.
    pub(crate) struct Buf;

    impl Buf {
        pub(crate) fn new() -> Self {
            Buf
        }
    }

    pub(crate) fn list(
        dir: &DirHandle,
        _path: &Path,
        _buf: &mut Buf,
        out: &mut Listing,
    ) -> io::Result<()> {
        super::list_std(&dir.0, out)
    }
}

/// The portable listing (also used by tests on Linux to cross-check the fast path).
#[cfg_attr(any(target_os = "linux", target_os = "android"), allow(dead_code))]
pub(crate) fn list_std(path: &Path, out: &mut Listing) -> io::Result<()> {
    out.clear();
    for ent in std::fs::read_dir(path)? {
        let Ok(ent) = ent else { continue };
        let Ok(ft) = ent.file_type() else { continue };
        let name = ent.file_name();
        let Some(name) = name.to_str() else {
            out.skipped += 1;
            continue;
        };
        let kind = if ft.is_symlink() {
            match std::fs::metadata(ent.path()) {
                Ok(m) if m.is_dir() => Kind::LinkDir,
                _ => Kind::LinkFile,
            }
        } else if ft.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        };
        out.push(name, kind);
    }
    Ok(())
}

pub(crate) use imp::{Buf, DirHandle, list, open, open_child, open_follow, stamp};

/// A stamp from its parts, marked racy if taken within [`RACY_NS`] of the last change.
pub(crate) fn make_stamp(mtime_ns: i64, ctime_ns: i64, ino: u64) -> DirStamp {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |d| d.as_nanos() as i64);
    DirStamp {
        mtime_ns,
        ctime_ns,
        ino,
        racy: now.saturating_sub(mtime_ns.max(ctime_ns)) < RACY_NS,
    }
}

/// `stat` of `path` (links followed, as opening a directory does): its stamp and whether
/// it is a directory.
pub(crate) fn stamp_path(path: &Path) -> Option<(DirStamp, bool)> {
    let m = std::fs::metadata(path).ok()?;
    let is_dir = m.is_dir();
    #[cfg(unix)]
    let s = {
        use std::os::unix::fs::MetadataExt;
        make_stamp(
            m.mtime() * 1_000_000_000 + m.mtime_nsec(),
            m.ctime() * 1_000_000_000 + m.ctime_nsec(),
            m.ino(),
        )
    };
    #[cfg(windows)]
    let s = {
        use std::os::windows::fs::MetadataExt;
        // FILETIME: 100 ns units since 1601.
        let ns = |t: u64| (t as i64 - 116_444_736_000_000_000).saturating_mul(100);
        make_stamp(ns(m.last_write_time()), ns(m.creation_time()), 0)
    };
    #[cfg(not(any(unix, windows)))]
    let s = {
        let ns = |t: io::Result<std::time::SystemTime>| {
            t.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as i64)
        };
        make_stamp(ns(m.modified()), ns(m.created()), 0)
    };
    Some((s, is_dir))
}

#[cfg(all(test, any(target_os = "linux", target_os = "android")))]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn fast_path_matches_std() {
        let d = TempDir::new();
        for p in ["a/b.ex", "c d/é.ex", "f.txt"] {
            let path = d.path().join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        std::os::unix::fs::symlink(d.path().join("a"), d.path().join("link-dir")).unwrap();
        std::os::unix::fs::symlink(d.path().join("f.txt"), d.path().join("link-file")).unwrap();
        std::os::unix::fs::symlink(d.path().join("nope"), d.path().join("broken")).unwrap();
        let mut a = Listing::default();
        let mut b = Listing::default();
        let h = open(d.path()).unwrap();
        list(&h, d.path(), &mut Buf::new(), &mut a).unwrap();
        list_std(d.path(), &mut b).unwrap();
        let sorted = |l: &Listing| {
            let mut v: Vec<_> = (0..l.items.len())
                .map(|i| (l.name(i).to_owned(), l.items[i].2))
                .collect();
            v.sort_by(|x, y| x.0.cmp(&y.0));
            v
        };
        assert_eq!(sorted(&a), sorted(&b));
        assert_eq!(a.items.len(), 6);
    }
}
