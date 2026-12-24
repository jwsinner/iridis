//! The freedesktop.org Trash specification 1.0 (ADR 1091).
//!
//! - **Which trash.** An item on the same device as the home trash
//!   (`$XDG_DATA_HOME/Trash`, default `~/.local/share/Trash`) goes there, with an absolute
//!   `Path`. Otherwise its mount's top directory is found (the highest ancestor on the same
//!   device) and `$topdir/.Trash/$uid` is used when `$topdir/.Trash` is a real directory
//!   with the sticky bit (made by an administrator), else `$topdir/.Trash-$uid`; `Path` is
//!   relative to `$topdir` there, so removable media keep working under another mount
//!   point. A trash directory that is a symlink, or not ours, is never used.
//! - **How.** `info/<name>.trashinfo` is created first with `O_EXCL` (the spec's lock
//!   against other trashing programs), then the item is renamed into `files/<name>` with
//!   `RENAME_NOREPLACE`. A taken name gets `.2`, `.3`, … (as GLib does). If the rename
//!   fails, the info file is removed and nothing else changed.
//! - **Never a copy.** A trash on another device would mean copying (a big folder: slow,
//!   not atomic, half-done on failure): that is [`TrashError::Unavailable`], and the user
//!   is asked whether to delete permanently instead.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use super::TrashError;

/// File names longer than this many bytes are refused by Linux file systems.
const NAME_MAX: usize = 255;
const INFO_EXT: &str = ".trashinfo";

#[derive(Clone, Debug)]
pub(super) struct Imp {
    /// The home trash (`$XDG_DATA_HOME/Trash`); `None` without a usable home.
    pub(super) home: Option<PathBuf>,
    uid: u32,
    /// Directories treated as the top of a separate mount (tests).
    pub(super) fake_mounts: Vec<PathBuf>,
}

/// A trash directory chosen for an item.
struct Target {
    dir: PathBuf,
    /// The mount's top directory (`Path` is relative to it), or `None` for the home trash.
    topdir: Option<PathBuf>,
}

fn unavailable(why: impl Into<String>) -> TrashError {
    TrashError::Unavailable(why.into())
}

impl Imp {
    pub(super) fn system() -> Imp {
        let env_abs = |k: &str| {
            std::env::var_os(k)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = env_abs("IRIDIS_TRASH_DIR")
            .or_else(|| env_abs("XDG_DATA_HOME").map(|d| d.join("Trash")))
            .or_else(|| env_abs("HOME").map(|h| h.join(".local/share/Trash")));
        Imp {
            home,
            uid: rustix::process::getuid().as_raw(),
            fake_mounts: Vec::new(),
        }
    }

    pub(super) fn at(home: PathBuf) -> Imp {
        Imp {
            home: Some(home),
            uid: rustix::process::getuid().as_raw(),
            fake_mounts: Vec::new(),
        }
    }

    /// Moves `abs` (absolute; its parent exists) into the trash. Returns the `files/` and
    /// `info/` paths.
    pub(super) fn put(
        &self,
        abs: &Path,
        _is_dir: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), TrashError> {
        let name = abs
            .file_name()
            .ok_or_else(|| unavailable("it has no name"))?;
        let parent = abs
            .parent()
            .ok_or_else(|| unavailable("it has no folder"))?;
        // The folder it is really in (the item itself is not resolved: a link stays a link).
        let real_parent = fs::canonicalize(parent).map_err(|e| unavailable(e.to_string()))?;
        let real = real_parent.join(name);
        let dev = fs::metadata(&real_parent)
            .map_err(|e| unavailable(e.to_string()))?
            .dev();
        let target = self.target_for(&real, dev)?;
        if real.starts_with(&target.dir) {
            return Err(unavailable("it is in the trash already"));
        }
        if target.dir.starts_with(&real) {
            return Err(unavailable(format!(
                "the trash ({}) is inside it",
                target.dir.display()
            )));
        }
        let files = target.dir.join("files");
        let info = target.dir.join("info");
        for d in [&files, &info] {
            private_dir(d, self.uid).map_err(|e| {
                unavailable(format!(
                    "the trash folder {} cannot be used ({e})",
                    d.display()
                ))
            })?;
        }
        // Never a copy: the trash must be on the item's device.
        match fs::metadata(&files) {
            Ok(m) if m.dev() == dev => {}
            Ok(_) => return Err(unavailable("the trash is on another drive")),
            Err(e) => return Err(unavailable(e.to_string())),
        }
        let recorded: PathBuf = match &target.topdir {
            Some(top) => real.strip_prefix(top).unwrap_or(&real).to_path_buf(),
            None => real.clone(),
        };
        let body = info_body(&recorded, &deletion_date());
        for n in 1u32..=10_000 {
            let entry = trash_name(name, n);
            let mut info_name = entry.clone();
            info_name.push(INFO_EXT);
            let info_path = info.join(&info_name);
            let mut f = match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&info_path)
            {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(unavailable(format!("the trash cannot be written ({e})")));
                }
            };
            let dest = files.join(&entry);
            if fs::symlink_metadata(&dest).is_ok() {
                // An entry without its info file (another program's half-done trash).
                drop(f);
                let _ = fs::remove_file(&info_path);
                continue;
            }
            if let Err(e) = f.write_all(body.as_bytes()).and_then(|()| f.sync_all()) {
                drop(f);
                let _ = fs::remove_file(&info_path);
                return Err(unavailable(format!("the trash cannot be written ({e})")));
            }
            drop(f);
            match crate::ops::rename_noreplace(abs, &dest) {
                Ok(()) => return Ok((dest, Some(info_path))),
                Err(e) => {
                    let _ = fs::remove_file(&info_path);
                    match e.kind() {
                        io::ErrorKind::AlreadyExists => continue,
                        io::ErrorKind::NotFound => return Err(TrashError::Gone),
                        io::ErrorKind::CrossesDevices => {
                            return Err(unavailable("the trash is on another drive"));
                        }
                        io::ErrorKind::PermissionDenied => {
                            return Err(unavailable(format!(
                                "it cannot be moved: permission denied ({e})"
                            )));
                        }
                        _ => return Err(unavailable(format!("it cannot be moved ({e})"))),
                    }
                }
            }
        }
        Err(unavailable("the trash has too many items of this name"))
    }

    /// No other way to restore: the rename's error stands.
    pub(super) fn restore_fallback(
        &self,
        _item: &super::TrashedItem,
        _dest: &Path,
        e: io::Error,
    ) -> io::Result<()> {
        Err(e)
    }

    /// The trash for an item at `real` (its parent resolved) on device `dev`.
    fn target_for(&self, real: &Path, dev: u64) -> Result<Target, TrashError> {
        if let Some(top) = self.fake_mounts.iter().find(|m| real.starts_with(m)) {
            return self.topdir_trash(top);
        }
        if let Some(home) = &self.home
            && device_of_nearest(home) == Some(dev)
        {
            private_dir_all(home, self.uid).map_err(|e| {
                unavailable(format!(
                    "the trash folder {} cannot be used ({e})",
                    home.display()
                ))
            })?;
            return Ok(Target {
                dir: home.clone(),
                topdir: None,
            });
        }
        let parent = real.parent().unwrap_or(real);
        let top = mount_top(parent, dev);
        self.topdir_trash(&top)
    }

    /// `$topdir/.Trash/$uid` if the administrator made `$topdir/.Trash` (sticky, not a
    /// link), else `$topdir/.Trash-$uid`.
    fn topdir_trash(&self, top: &Path) -> Result<Target, TrashError> {
        let admin = top.join(".Trash");
        if let Ok(m) = fs::symlink_metadata(&admin)
            && m.is_dir()
            && m.mode() & 0o1000 != 0
        {
            let d = admin.join(self.uid.to_string());
            if private_dir(&d, self.uid).is_ok() {
                return Ok(Target {
                    dir: d,
                    topdir: Some(top.to_path_buf()),
                });
            }
        }
        let d = top.join(format!(".Trash-{}", self.uid));
        private_dir(&d, self.uid).map_err(|e| {
            unavailable(format!(
                "this drive has no trash, and {} cannot be made ({e})",
                d.display()
            ))
        })?;
        Ok(Target {
            dir: d,
            topdir: Some(top.to_path_buf()),
        })
    }
}

/// Makes `d` (mode 0700) unless it exists; it must be a real directory owned by `uid`.
fn private_dir(d: &Path, uid: u32) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(d) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let m = fs::symlink_metadata(d)?;
            if !m.is_dir() {
                Err(io::Error::other("it is not a folder"))
            } else if m.uid() != uid {
                Err(io::Error::other("it belongs to another user"))
            } else {
                Ok(())
            }
        }
        Err(e) => Err(e),
    }
}

/// [`private_dir`] with its missing parents (the home trash: `~/.local/share` may not
/// exist yet).
fn private_dir_all(d: &Path, uid: u32) -> io::Result<()> {
    if let Some(p) = d.parent()
        && fs::symlink_metadata(p).is_err()
    {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(p)?;
    }
    private_dir(d, uid)
}

/// The device of `p`, or of its nearest existing ancestor.
fn device_of_nearest(p: &Path) -> Option<u64> {
    p.ancestors()
        .find_map(|a| fs::metadata(a).ok())
        .map(|m| m.dev())
}

/// The highest ancestor of `dir` (resolved) on device `dev`: the mount's top directory.
fn mount_top(dir: &Path, dev: u64) -> PathBuf {
    let mut top = dir.to_path_buf();
    while let Some(up) = top.parent() {
        match fs::metadata(up) {
            Ok(m) if m.dev() == dev => top = up.to_path_buf(),
            _ => break,
        }
    }
    top
}

/// The `files/` name for try `n`: `name`, then `name.2`, … shortened to fit `NAME_MAX`
/// with the `.trashinfo` suffix.
fn trash_name(name: &OsStr, n: u32) -> OsString {
    let suffix = if n == 1 {
        Vec::new()
    } else {
        format!(".{n}").into_bytes()
    };
    let room = NAME_MAX - INFO_EXT.len() - suffix.len();
    let mut b = name.as_bytes().to_vec();
    if b.len() > room {
        b.truncate(room);
    }
    b.extend_from_slice(&suffix);
    OsString::from_vec(b)
}

/// The `.trashinfo` text.
fn info_body(path: &Path, date: &str) -> String {
    let mut s = String::from("[Trash Info]\nPath=");
    percent_encode(path.as_os_str().as_bytes(), &mut s);
    s.push_str("\nDeletionDate=");
    s.push_str(date);
    s.push('\n');
    s
}

/// RFC 2396 escaping of a path: unreserved characters and `/` stay, every other byte is
/// `%XX` (so spaces, `%`, newlines and non-ASCII names round-trip).
fn percent_encode(bytes: &[u8], out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in bytes {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
}

/// Decodes [`percent_encode`] (and any `%XX` another program wrote).
#[cfg(test)]
fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
fn hex(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

/// `YYYY-MM-DDThh:mm:ss` in local time, as the spec asks.
fn deletion_date() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: `localtime_r` writes only into `tm`, which outlives the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = !unsafe { libc::localtime_r(&now, &mut tm) }.is_null();
    if !ok {
        return String::from("1970-01-01T00:00:00");
    }
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

/// The `Path` and `DeletionDate` of a `.trashinfo` file (tests, and a check that what we
/// wrote reads back).
#[cfg(test)]
fn read_info(text: &str) -> Option<(PathBuf, String)> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "[Trash Info]" {
        return None;
    }
    let (mut path, mut date) = (None, None);
    for l in lines {
        if let Some(v) = l.strip_prefix("Path=") {
            path = Some(PathBuf::from(OsString::from_vec(percent_decode(v))));
        } else if let Some(v) = l.strip_prefix("DeletionDate=") {
            date = Some(v.to_owned());
        }
    }
    Some((path?, date?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding_round_trips() {
        let names: [&[u8]; 5] = [
            b"/home/u/my project/100% done.ex",
            "/p/naïve 日本.ex".as_bytes(),
            b"/p/a\nb\tc",
            b"/p/#?&=+;,@",
            b"/p/\xff\xfe raw bytes",
        ];
        for n in names {
            let mut s = String::new();
            percent_encode(n, &mut s);
            assert!(s.is_ascii() && !s.contains(' ') && !s.contains('\n'), "{s}");
            assert_eq!(percent_decode(&s), n);
        }
        let mut s = String::new();
        percent_encode(b"/a b/%", &mut s);
        assert_eq!(s, "/a%20b/%25");
    }

    #[test]
    fn info_file_format() {
        let body = info_body(Path::new("/home/u/x y.ex"), "2026-12-24T10:11:12");
        assert_eq!(
            body,
            "[Trash Info]\nPath=/home/u/x%20y.ex\nDeletionDate=2026-12-24T10:11:12\n"
        );
        let (p, d) = read_info(&body).unwrap();
        assert_eq!(p, Path::new("/home/u/x y.ex"));
        assert_eq!(d, "2026-12-24T10:11:12");
        let date = deletion_date();
        assert_eq!(date.len(), 19, "{date}");
        assert_eq!(&date[4..5], "-");
        assert_eq!(&date[10..11], "T");
    }

    #[test]
    fn names_fit_and_number() {
        assert_eq!(trash_name(OsStr::new("a.ex"), 1), "a.ex");
        assert_eq!(trash_name(OsStr::new("a.ex"), 3), "a.ex.3");
        let long = "x".repeat(255);
        let n = trash_name(OsStr::new(&long), 12);
        assert_eq!(n.len() + INFO_EXT.len(), NAME_MAX);
        assert!(n.to_string_lossy().ends_with(".12"));
    }
}
