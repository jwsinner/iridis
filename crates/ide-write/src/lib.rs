//! Safe replacement of user files (hardening batch H, ADR 1070 and 1071).
//!
//! Every writer of a file the user owns (editor saves, Replace in Files, generator and
//! refactoring output, `mix.exs` edits, git discard, settings, the keymap, shell profiles)
//! goes through [`write_with`] or [`write`]:
//!
//! 1. **Resolve symbolic links** on the last path component, so the link's target is
//!    written and the link stays a link ([`resolve`]). A dangling link creates its target.
//! 2. **Refuse** what must not be replaced: a write-protected file ([`is_read_only_file`]
//!    tells the caller to offer "Make writable and save?") or something that is not a
//!    regular file. Nothing is touched.
//! 3. **Write the whole new content to a temporary file** next to the target, with a name
//!    unique per write (`.<name>.<tag>-<pid>-<seq>`; a long `<name>` is shortened, ADR 1184), carry the target's owner, group, mode
//!    and extended attributes over, and `fsync` it. A full disk, a quota, a file-size limit
//!    or an I/O error fails here, and the target is untouched.
//! 4. **Rename it over the target** and `fsync` the directory (Unix).
//! 5. Only when the rename cannot keep the file what it was (more than one hard link, an
//!    owner or extended attribute the new file could not be given) or the rename itself is
//!    refused (Windows sharing violations, a bind-mounted file), **write in place** from the
//!    temporary copy, which proved the content fits: no truncation first, the length is set
//!    after the bytes are written. If even that fails part-way, the full copy is renamed
//!    over the target (when renaming is possible) or kept, and the error names it.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

#[cfg(feature = "fault-inject")]
pub mod fault;
#[cfg(not(feature = "fault-inject"))]
mod fault {
    #[inline]
    pub(crate) fn write_limit(_: &std::path::Path) -> Option<(u64, std::io::ErrorKind)> {
        None
    }
    #[inline]
    pub(crate) fn in_place_limit(_: &std::path::Path) -> Option<(u64, std::io::ErrorKind)> {
        None
    }
    #[inline]
    pub(crate) fn rename(_: &std::path::Path) -> Option<std::io::Error> {
        None
    }
    #[inline]
    pub(crate) fn before_rename(_: &std::path::Path) {}
}

/// How a write is tagged and what a new file looks like.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    tag: &'static str,
    executable: bool,
}

impl Options {
    /// `tag` names the writer in the temporary file's name (`.<name>.<tag>-<pid>-<seq>`), so
    /// a file left by a crash says who left it. It should start with `iridis-`.
    pub const fn new(tag: &'static str) -> Options {
        Options {
            tag,
            executable: false,
        }
    }

    /// A file that does not exist yet is created executable (Unix; mode 0755). An existing
    /// file keeps its own mode either way.
    pub const fn executable(mut self, yes: bool) -> Options {
        self.executable = yes;
        self
    }
}

/// Why a write went in place instead of renaming a new file over the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InPlace {
    /// The file has more than one hard link: a rename would split them.
    HardLinks,
    /// The new file could not be given the original's owner, group or mode.
    Owner,
    /// The new file could not be given the original's extended attributes (or ACLs).
    Attributes,
    /// The rename was refused (a sharing violation on Windows, a bind-mounted file).
    RenameRefused,
}

/// How the bytes reached the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// A new file was renamed over the target (or created).
    Renamed,
    /// The target was rewritten in place from a full temporary copy.
    InPlace(InPlace),
}

/// A finished write.
#[derive(Debug)]
pub struct Written<T> {
    /// What the fill function returned.
    pub value: T,
    /// The file actually written: the target after following symbolic links.
    pub path: PathBuf,
    /// Its length in bytes.
    pub len: u64,
    /// Its modification time, read from the written file's own handle (not a later `stat`
    /// of the path, which another writer could already have changed).
    pub modified: Option<SystemTime>,
    /// How it was written.
    pub how: How,
    /// The written file's identity (ADR 1400), from its own handle.
    pub id: Option<FileId>,
    /// The file this write was to replace had been moved here (another program's rename
    /// landing between the start of the write and its rename), so the rename made a new
    /// file at the target instead of replacing it (ADR 1402). Linux and macOS, from a handle
    /// held on the original since the write began; `None` elsewhere and for writes in place.
    pub moved_to: Option<PathBuf>,
}

/// A file's identity on its file system (ADR 1400): device, inode and status-change time on
/// Unix (a file system may give a removed file's inode number to the next new file, ext4 and
/// tmpfs at once; the change time tells them apart, and changes too when anything is done to
/// the file's name or metadata), volume serial number and file id on Windows (NTFS's id
/// carries a sequence number, so it is never reused). Two paths with the same identity name
/// the same file (a hard link, another case of the name on a case-insensitive volume, a path
/// through a linked folder), unchanged since.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileId {
    dev: u64,
    ino: u128,
    changed: i128,
}

#[cfg(unix)]
fn unix_id(m: &fs::Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt as _;
    FileId {
        dev: m.dev(),
        ino: u128::from(m.ino()),
        changed: i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec()),
    }
}

/// What is at a path, the last component not followed (ADR 1400).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// A regular file (not a symbolic link, folder or device).
    pub is_file: bool,
    /// Its identity, when the platform gives one.
    pub id: Option<FileId>,
    /// How many names it has (hard links).
    pub links: u64,
}

/// What is at `path`, not following a symbolic link there; `None` when nothing is.
pub fn entry(path: &Path) -> io::Result<Option<Entry>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let is_file = m.file_type().is_file();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(Some(Entry {
            is_file,
            id: Some(unix_id(&m)),
            links: m.nlink(),
        }))
    }
    #[cfg(windows)]
    {
        if !is_file {
            return Ok(Some(Entry {
                is_file,
                id: None,
                links: 1,
            }));
        }
        // A regular file (not a reparse point): opened only to read its information.
        let f = {
            use std::os::windows::fs::OpenOptionsExt as _;
            OpenOptions::new().access_mode(0).share_mode(7).open(path)
        };
        let (id, links) = match f {
            Ok(f) => win_identity(&f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        Ok(Some(Entry { is_file, id, links }))
    }
    #[cfg(not(any(unix, windows)))]
    Ok(Some(Entry {
        is_file,
        id: None,
        links: 1,
    }))
}

/// The identity of an open file; `meta` is its metadata when already read (Unix: no call).
fn id_of(f: &File, meta: Option<&fs::Metadata>) -> Option<FileId> {
    #[cfg(unix)]
    {
        let own;
        let m = match meta {
            Some(m) => m,
            None => {
                own = f.metadata().ok()?;
                &own
            }
        };
        Some(unix_id(m))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        win_identity(f).0
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (f, meta);
        None
    }
}

/// Identity and hard link count of an open file (NTFS, ReFS: the 128-bit id when the volume
/// gives one, else the 64-bit index).
#[cfg(windows)]
fn win_identity(f: &File) -> (Option<FileId>, u64) {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx,
    };
    // SAFETY: zeroed plain-data structs, filled by the calls below.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` is open for the whole call, and `info` is the struct it expects.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return (None, 1);
    }
    let links = u64::from(info.nNumberOfLinks);
    // SAFETY: as above.
    let mut ex: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: `f` is open, `ex` is a FILE_ID_INFO and its size is passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            f.as_raw_handle(),
            FileIdInfo,
            (&raw mut ex).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    let id = if ok != 0 {
        FileId {
            dev: ex.VolumeSerialNumber,
            ino: u128::from_le_bytes(ex.FileId.Identifier),
            changed: 0,
        }
    } else {
        FileId {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow),
            changed: 0,
        }
    };
    (Some(id), links)
}

/// The original file, as a write begins: its metadata, and (Linux, macOS) a handle on it,
/// so a move of it before the rename is seen afterwards (ADR 1402). Linux opens it with
/// `O_PATH` (no read permission needed, no device opened); macOS read-only and
/// non-blocking. When it cannot be opened, its metadata alone, as before.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn original(target: &Path) -> io::Result<(Option<fs::Metadata>, Option<File>)> {
    use rustix::fs::{Mode, OFlags};
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let flags = OFlags::PATH | OFlags::CLOEXEC;
    #[cfg(target_os = "macos")]
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
    match rustix::fs::open(target, flags, Mode::empty()) {
        Ok(fd) => {
            let f = File::from(fd);
            let m = f.metadata()?;
            Ok((Some(m), Some(f)))
        }
        Err(rustix::io::Errno::NOENT) => Ok((None, None)),
        Err(_) => match fs::metadata(target) {
            Ok(m) => Ok((Some(m), None)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, None)),
            Err(e) => Err(e),
        },
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn original(target: &Path) -> io::Result<(Option<fs::Metadata>, Option<File>)> {
    match fs::metadata(target) {
        Ok(m) => Ok((Some(m), None)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((None, None)),
        Err(e) => Err(e),
    }
}

/// After the rename made `target`: where the original (`held`) is now, if it still has a
/// name, other than `target` (it was moved away before the rename, ADR 1402). A replaced
/// file has no name left, so this is one `fstat` on the ordinary save.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn moved_away(held: &File, target: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;
    let m = held.metadata().ok()?;
    if m.nlink() == 0 {
        return None;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let now = {
        use std::os::fd::AsRawFd as _;
        fs::read_link(format!("/proc/self/fd/{}", held.as_raw_fd())).ok()?
    };
    #[cfg(target_os = "macos")]
    let now = {
        use std::os::unix::ffi::OsStringExt as _;
        let c = rustix::fs::getpath(held).ok()?;
        PathBuf::from(std::ffi::OsString::from_vec(c.into_bytes()))
    };
    // A client's silly rename of a file it still holds (NFS `.nfsXXXX`, FUSE
    // `.fuse_hiddenXXXX`) is not a move.
    let name = now.file_name()?.to_string_lossy();
    if name.starts_with(".nfs") || name.starts_with(".fuse_hidden") {
        return None;
    }
    // The name the system gave is the file's now (not a stale one).
    let there = entry(&now).ok()??;
    if now == target || there.id != id_of(held, Some(&m)) {
        return None;
    }
    Some(now)
}

#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
fn moved_away(_: &File, _: &Path) -> Option<PathBuf> {
    None
}

/// The error payload of a refused write-protected file.
#[derive(Debug)]
struct ReadOnlyFile(PathBuf);

impl std::fmt::Display for ReadOnlyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is read-only", self.0.display())
    }
}

impl std::error::Error for ReadOnlyFile {}

/// The write was refused because the file is write-protected (mode without write
/// permission for us, or the read-only attribute on Windows). Nothing was written; offer
/// "Make writable and save?" ([`make_writable`]).
pub fn is_read_only_file(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|r| r.is::<ReadOnlyFile>())
}

/// Gives the owner write permission (Unix) or clears the read-only attribute (Windows), for
/// the "Make writable and save?" answer. Follows symbolic links.
pub fn make_writable(path: &Path) -> io::Result<()> {
    let target = resolve(path)?;
    let mut p = fs::metadata(&target)?.permissions();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        p.set_mode(p.mode() | 0o200);
    }
    #[cfg(not(unix))]
    {
        #[allow(clippy::permissions_set_readonly_false)]
        p.set_readonly(false);
    }
    fs::set_permissions(&target, p)
}

/// A short reason for the UI: "Couldn't save: <describe>".
pub fn describe(e: &io::Error) -> String {
    use io::ErrorKind as K;
    let s = match e.kind() {
        K::StorageFull => "the disk is full",
        K::QuotaExceeded => "the disk quota is used up",
        K::FileTooLarge => "the file is too large for this disk or a size limit",
        K::ReadOnlyFilesystem => "the disk is mounted read-only",
        K::PermissionDenied if is_read_only_file(e) => "the file is read-only",
        K::ResourceBusy => "the file is in use by another program",
        _ => return e.to_string(),
    };
    s.to_owned()
}

/// `path` with symbolic links on its last component followed (up to 40), relative links
/// resolved against the link's folder. The result may not exist (a dangling link, a new
/// file). Folders along the way are left as they are: renaming inside them is renaming in
/// the folder they point to.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        match fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let t = fs::read_link(&p)?;
                p = if t.is_absolute() {
                    t
                } else {
                    p.parent().unwrap_or(Path::new("")).join(t)
                };
            }
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(p),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(format!(
        "{}: too many levels of symbolic links",
        path.display()
    )))
}

/// Writes `bytes` to `path` (see the crate docs).
pub fn write(path: &Path, bytes: &[u8], opts: &Options) -> io::Result<Written<()>> {
    write_with(path, opts, |w| w.write_all(bytes))
}

/// Writes what `fill` produces to `path` (see the crate docs). `fill` may be called once;
/// it should buffer its own writes.
pub fn write_with<T>(
    path: &Path,
    opts: &Options,
    fill: impl FnOnce(&mut dyn Write) -> io::Result<T>,
) -> io::Result<Written<T>> {
    let target = resolve(path)?;
    let (orig, held) = original(&target)?;
    if let Some(m) = &orig {
        if !m.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} is not a regular file", target.display()),
            ));
        }
        check_writable(&target, m)?;
    }
    let dir = parent_dir(&target);
    let (tmp_path, mut tmp) = create_temp(&target, dir, opts.tag)?;
    let mut guard = TempGuard(Some(tmp_path.clone()));

    let value = {
        let mut w = Limit::new(&mut tmp, fault::write_limit(&target));
        fill(&mut w)?
    };
    let mut in_place = match &orig {
        Some(m) => carry_metadata(m, &target, &tmp),
        None => {
            new_file_mode(&tmp, opts);
            None
        }
    };
    tmp.sync_all()?;
    let len = tmp.metadata()?.len();

    if in_place.is_none() {
        fault::before_rename(&target);
        match rename(&tmp_path, &target) {
            Ok(()) => {
                guard.0 = None;
                sync_dir(dir);
                let meta = tmp.metadata().ok();
                let moved_to = held.as_ref().and_then(|h| moved_away(h, &target));
                return Ok(Written {
                    value,
                    modified: meta.as_ref().and_then(|m| m.modified().ok()),
                    id: id_of(&tmp, meta.as_ref()),
                    moved_to,
                    path: target,
                    len,
                    how: How::Renamed,
                });
            }
            Err(e) if orig.is_some() && rename_refused(&e) => {
                in_place = Some(InPlace::RenameRefused)
            }
            Err(e) => return Err(e),
        }
    }
    let reason = in_place.unwrap_or(InPlace::RenameRefused);

    // In place. Opening fails before anything is written (a file held without write
    // sharing, a permission): the target is untouched and the temporary file goes.
    drop(held);
    let mut out = OpenOptions::new().write(true).open(&target)?;
    match copy_in_place(&mut tmp, &mut out, len, &target) {
        Ok(modified) => {
            drop(guard); // the full copy is no longer needed
            sync_dir(dir);
            Ok(Written {
                value,
                path: target,
                len,
                modified,
                how: How::InPlace(reason),
                id: id_of(&out, None),
                moved_to: None,
            })
        }
        Err(e) => {
            drop(out);
            // The target may now be partial. Put the full copy there instead, unless renaming
            // is what was refused; then keep it and say where it is.
            if reason != InPlace::RenameRefused && fs::rename(&tmp_path, &target).is_ok() {
                guard.0 = None;
                sync_dir(dir);
                let meta = tmp.metadata().ok();
                return Ok(Written {
                    value,
                    path: target,
                    len,
                    modified: meta.as_ref().and_then(|m| m.modified().ok()),
                    how: How::Renamed,
                    id: id_of(&tmp, meta.as_ref()),
                    moved_to: None,
                });
            }
            guard.0 = None;
            Err(io::Error::new(
                e.kind(),
                format!("{e}; the new text is kept in {}", tmp_path.display()),
            ))
        }
    }
}

/// `fsync` of a folder after a rename in it (Unix; best effort: some file systems refuse
/// it, and the rename has happened either way). Nothing on Windows, where NTFS journals
/// the rename itself.
pub fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// The longest file name, in bytes, that every file system Iridis writes to accepts: 255
/// bytes on ext4, btrfs, XFS and APFS, 255 UTF-16 units on NTFS (never more units than bytes).
pub const NAME_MAX: usize = 255;

/// The temporary file name for a write of `target`: `.<name>.<tag>-<pid>-<seq>` in its
/// folder, `seq` unique within the process. When that would be longer than [`NAME_MAX`]
/// (a file whose own name is near the limit), `<name>` is cut to a prefix followed by
/// [`name_hash`] of the whole name, so the save can still happen and the sweep can still tell
/// which file the copy was for.
pub fn temp_path(target: &Path, tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let file = target.file_name().unwrap_or(std::ffi::OsStr::new("file"));
    let suffix = format!(
        ".{tag}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let mut name = OsString::from(".");
    let room = NAME_MAX.saturating_sub(1 + suffix.len());
    if file.len() <= room {
        name.push(file);
    } else {
        let hash = name_hash(file);
        let lossy = file.to_string_lossy();
        let mut cut = room.saturating_sub(hash.len()).min(lossy.len());
        while !lossy.is_char_boundary(cut) {
            cut -= 1;
        }
        name.push(&lossy[..cut]);
        name.push(hash);
    }
    name.push(suffix);
    parent_dir(target).join(name)
}

/// `~` and 16 hex digits of a hash of `name` (FNV-1a, 64 bits): how a shortened temporary
/// name ([`temp_path`]) ends its name part.
pub fn name_hash(name: &std::ffi::OsStr) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("~{h:016x}")
}

/// Whether `part`, the name part of a temporary file's name, stands for the file named
/// `name`: it is the name itself, or the shortened form [`temp_path`] writes for a long one.
pub fn temp_part_is_for(part: &str, name: &std::ffi::OsStr) -> bool {
    if name.to_str() == Some(part) {
        return true;
    }
    let hash = name_hash(name);
    part.strip_suffix(hash.as_str())
        .is_some_and(|prefix| name.to_string_lossy().starts_with(prefix))
}

fn parent_dir(p: &Path) -> &Path {
    p.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn create_temp(target: &Path, dir: &Path, tag: &str) -> io::Result<(PathBuf, File)> {
    for _ in 0..64 {
        let p = temp_path(target, tag);
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&p)
        {
            Ok(f) => return Ok((p, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!(
                        "cannot create a temporary file in {} ({e}); the file was not touched",
                        dir.display()
                    ),
                ));
            }
        }
    }
    Err(io::Error::other("no free temporary file name"))
}

/// Removes the temporary file unless disarmed (`.0 = None`).
struct TempGuard(Option<PathBuf>);

impl Drop for TempGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = fs::remove_file(p);
        }
    }
}

/// A writer that fails with `kind` after `left` bytes (fault injection; passes through
/// when `limit` is `None`).
struct Limit<'a> {
    inner: &'a mut File,
    limit: Option<(u64, io::ErrorKind)>,
}

impl<'a> Limit<'a> {
    fn new(inner: &'a mut File, limit: Option<(u64, io::ErrorKind)>) -> Limit<'a> {
        Limit { inner, limit }
    }
}

impl Write for Limit<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.limit {
            None => self.inner.write(buf),
            Some((0, kind)) => Err(io::Error::from(*kind)),
            Some((left, _)) => {
                let n = (buf.len() as u64).min(*left) as usize;
                let n = self.inner.write(&buf[..n])?;
                *left -= n as u64;
                Ok(n)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Copies the full temporary file over the target from offset 0, then sets the length and
/// syncs. The target is never truncated before the new bytes are in.
fn copy_in_place(
    tmp: &mut File,
    out: &mut File,
    len: u64,
    target: &Path,
) -> io::Result<Option<SystemTime>> {
    tmp.seek(SeekFrom::Start(0))?;
    match fault::in_place_limit(target) {
        None => {
            io::copy(tmp, out)?;
        }
        Some(l) => {
            let mut w = Limit::new(out, Some(l));
            io::copy(tmp, &mut w)?;
        }
    }
    out.set_len(len)?;
    out.sync_all()?;
    Ok(out.metadata()?.modified().ok())
}

#[cfg(unix)]
fn check_writable(target: &Path, _: &fs::Metadata) -> io::Result<()> {
    use rustix::fs::Access;
    match rustix::fs::access(target, Access::WRITE_OK) {
        Err(rustix::io::Errno::ACCESS) | Err(rustix::io::Errno::PERM) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            ReadOnlyFile(target.to_path_buf()),
        )),
        Err(rustix::io::Errno::ROFS) => Err(io::Error::from(io::ErrorKind::ReadOnlyFilesystem)),
        _ => Ok(()),
    }
}

#[cfg(not(unix))]
fn check_writable(target: &Path, m: &fs::Metadata) -> io::Result<()> {
    if m.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            ReadOnlyFile(target.to_path_buf()),
        ));
    }
    Ok(())
}

/// Gives the new file the original's owner, group, mode and extended attributes. Returns
/// why the write must go in place instead, if something could not be carried over.
#[cfg(unix)]
fn carry_metadata(orig: &fs::Metadata, target: &Path, tmp: &File) -> Option<InPlace> {
    use std::os::unix::fs::MetadataExt as _;
    if orig.nlink() > 1 {
        return Some(InPlace::HardLinks);
    }
    let want = (orig.uid(), orig.gid());
    if tmp.metadata().is_ok_and(|m| (m.uid(), m.gid()) != want)
        && std::os::unix::fs::fchown(tmp, Some(want.0), Some(want.1)).is_err()
    {
        let _ = std::os::unix::fs::fchown(tmp, None, Some(want.1));
    }
    // After chown, which may clear set-id bits.
    let moded = tmp.set_permissions(orig.permissions()).is_ok();
    let owned = tmp.metadata().is_ok_and(|m| (m.uid(), m.gid()) == want);
    if !owned || !moded {
        return Some(InPlace::Owner);
    }
    if !copy_xattrs(target, tmp) {
        return Some(InPlace::Attributes);
    }
    None
}

#[cfg(windows)]
fn carry_metadata(orig: &fs::Metadata, target: &Path, tmp: &File) -> Option<InPlace> {
    // A rename would split hard links, as on Unix (ADR 1071; the count from the handle,
    // ADR 1186).
    if link_count(target) > 1 {
        return Some(InPlace::HardLinks);
    }
    // The read-only attribute was refused above; other attributes, ACLs and alternate data
    // streams are not carried (ADR 1071).
    let _ = tmp.set_permissions(orig.permissions());
    None
}

/// The number of hard links to `path` (NTFS), from its handle; 1 when it cannot be read
/// (FAT has no links, and a file that cannot be opened is written as before).
#[cfg(windows)]
fn link_count(path: &Path) -> u32 {
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    // No access rights are needed to read a file's information; share everything so an
    // editor or scanner holding the file is not disturbed.
    let f = {
        use std::os::windows::fs::OpenOptionsExt as _;
        OpenOptions::new().access_mode(0).share_mode(7).open(path)
    };
    let Ok(f) = f else { return 1 };
    // SAFETY: a zeroed plain-data struct, filled by the call below.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `f` is an open file for the whole call, and `info` is the struct it expects.
    let ok = unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) };
    if ok == 0 { 1 } else { info.nNumberOfLinks }
}

#[cfg(not(any(unix, windows)))]
fn carry_metadata(orig: &fs::Metadata, _: &Path, tmp: &File) -> Option<InPlace> {
    let _ = tmp.set_permissions(orig.permissions());
    None
}

/// Copies every extended attribute (on Linux this includes POSIX ACLs) of `src` to `dst`.
/// `false` if one could not be copied; labels the system sets itself are allowed to fail.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn copy_xattrs(src: &Path, dst: &File) -> bool {
    use rustix::io::Errno;
    let Ok(f) = File::open(src) else { return true };
    let mut names = vec![0u8; 1024];
    let n = loop {
        match rustix::fs::flistxattr(&f, &mut names[..]) {
            Ok(n) => break n,
            Err(Errno::RANGE) if names.len() < (1 << 20) => names.resize(names.len() * 8, 0),
            Err(_) => return true, // not supported here: there are none
        }
    };
    if n == 0 {
        return true;
    }
    let mut ok = true;
    let mut val = vec![0u8; 4096];
    for name in names[..n].split(|b| *b == 0).filter(|s| !s.is_empty()) {
        let len = loop {
            match rustix::fs::fgetxattr(&f, name, &mut val[..]) {
                Ok(l) => break Some(l),
                Err(Errno::RANGE) if val.len() < (64 << 20) => val.resize(val.len() * 8, 0),
                Err(_) => break None,
            }
        };
        let copied = len.is_some_and(|l| {
            rustix::fs::fsetxattr(dst, name, &val[..l], rustix::fs::XattrFlags::empty()).is_ok()
        });
        if !copied && !system_label(name) {
            ok = false;
        }
    }
    ok
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "macos"))
))]
fn copy_xattrs(_: &Path, _: &File) -> bool {
    true
}

/// Attributes the system assigns to a new file itself (an SELinux label from the folder's
/// policy, macOS provenance): failing to copy them is not a reason to write in place.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
fn system_label(name: &[u8]) -> bool {
    name == b"security.selinux" || name == b"com.apple.provenance"
}

#[cfg(unix)]
fn new_file_mode(tmp: &File, opts: &Options) {
    if opts.executable {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = tmp.set_permissions(fs::Permissions::from_mode(0o755));
    }
}

#[cfg(not(unix))]
fn new_file_mode(_: &File, _: &Options) {}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(e) = fault::rename(to) {
        return Err(e);
    }
    // Windows: a virus scanner or indexer holding the file is usually gone within
    // milliseconds; retry a few times before writing in place.
    #[cfg(windows)]
    {
        let mut wait = 10;
        loop {
            match fs::rename(from, to) {
                Err(e) if rename_refused(&e) && wait <= 80 => {
                    std::thread::sleep(std::time::Duration::from_millis(wait));
                    wait *= 2;
                }
                r => return r,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(from, to)
}

/// The rename was refused in a way an in-place write can get around.
fn rename_refused(e: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
        matches!(e.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        use io::ErrorKind as K;
        // EBUSY (a bind-mounted file), EXDEV (a file mounted from another file system),
        // ENOTSUP (some FUSE and network file systems), EPERM/EACCES (sticky folders).
        matches!(
            e.kind(),
            K::ResourceBusy | K::CrossesDevices | K::Unsupported | K::PermissionDenied
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temp_names_are_unique_and_hidden() {
        let a = temp_path(Path::new("/x/lib/a.ex"), "iridis-save");
        let b = temp_path(Path::new("/x/lib/a.ex"), "iridis-save");
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(Path::new("/x/lib")));
        let n = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(n.starts_with(".a.ex.iridis-save-"), "{n}");
        assert_eq!(
            temp_path(Path::new("a.ex"), "t").parent(),
            Some(Path::new("."))
        );
    }

    #[test]
    fn long_names_are_shortened_with_a_hash() {
        let short = "a.ex";
        let n = temp_path(Path::new(short), "iridis-save");
        // Short names are as before (the sweep reads older copies too).
        assert!(n.to_string_lossy().contains("/.a.ex.iridis-save-"), "{n:?}");
        let long = format!("{}.ex", "x".repeat(250));
        let t = temp_path(Path::new(&long), "iridis-settings");
        let tn = t.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(tn.len() <= NAME_MAX, "{}", tn.len());
        let hash = name_hash(std::ffi::OsStr::new(&long));
        assert!(tn.contains(&format!("{hash}.iridis-settings-")), "{tn}");
        let part = &tn[1..tn.find(".iridis-settings-").unwrap()];
        assert!(temp_part_is_for(part, std::ffi::OsStr::new(&long)));
        assert!(!temp_part_is_for(part, std::ffi::OsStr::new("other.ex")));
        assert!(!temp_part_is_for(
            part,
            std::ffi::OsStr::new(&format!("{long}x"))
        ));
        assert!(temp_part_is_for(short, std::ffi::OsStr::new(short)));
    }

    #[test]
    fn describe_names_the_common_failures() {
        let e = io::Error::from(io::ErrorKind::StorageFull);
        assert_eq!(describe(&e), "the disk is full");
        let e = io::Error::new(
            io::ErrorKind::PermissionDenied,
            ReadOnlyFile(PathBuf::from("a")),
        );
        assert!(is_read_only_file(&e));
        assert_eq!(describe(&e), "the file is read-only");
        assert!(!is_read_only_file(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
    }
}
