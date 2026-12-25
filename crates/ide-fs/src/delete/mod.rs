//! Delete, trash and restore: the one module of this crate that removes anything (ADRs
//! 0146, 1090–1093).
//!
//! - [`request_delete`] describes what a delete would remove (counts for a dialog) and
//!   removes nothing.
//! - [`DeleteRequest::trash`] moves the item to the system trash and returns a
//!   [`TrashedItem`] that [`Trash::restore`] puts back. Linux and other freedesktop
//!   desktops: the freedesktop.org Trash specification 1.0 (`$XDG_DATA_HOME/Trash`, or
//!   `$topdir/.Trash/$uid` / `$topdir/.Trash-$uid` on other mounts), implemented here.
//!   macOS: `NSFileManager trashItemAtURL:resultingItemURL:error:` (the Finder Trash).
//!   Windows: `IFileOperation` with `FOFX_RECYCLEONDELETE` (the Recycle Bin), whose
//!   progress sink names the recycled item.
//! - Trashing is always a rename on the item's own file system. Nothing is ever copied
//!   across devices: when the trash would be on another device, or there is no trash, or
//!   it cannot be written, [`TrashError::Unavailable`] says why and nothing was changed.
//!   The caller then asks before [`DeleteRequest::delete_permanently`].
//! - Symbolic links (and Windows junctions) are trashed, restored and deleted as links,
//!   never followed.
//! - Restore never overwrites: an occupied original path is [`RestoreError::Occupied`];
//!   [`RestoreTo::Beside`] picks `name (restored).ext`.
//!
//! What else is removed here, and only here: the trash's own bookkeeping (a `.trashinfo`
//! file when a move fails or after a restore; the Recycle Bin's `$I` record after a
//! restore).
//!
//! Cold code: it runs once per user delete or restore, off the UI thread, so the hot
//! crate's no-formatting rule is lifted for this module (messages and names).
#![allow(clippy::disallowed_macros)] // HOT-OK: cold path, once per delete or restore

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub mod sweep;

#[cfg(any(target_os = "linux", target_os = "android"))]
mod freedesktop;
#[cfg(any(target_os = "linux", target_os = "android"))]
use freedesktop as imp;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as imp;
#[cfg(windows)]
pub(crate) use self::windows::is_remote_drive;

#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
mod unsupported;
#[cfg(not(any(
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    windows
)))]
use unsupported as imp;

/// What a delete would remove, for the confirmation dialog. Counting stops at
/// [`DeleteRequest::COUNT_LIMIT`] entries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "nothing is deleted until trash() or delete_permanently() is called"]
pub struct DeleteRequest {
    /// The path to delete.
    pub path: PathBuf,
    /// Whether it is a directory (symlinks are deleted as links, never followed).
    pub is_dir: bool,
    /// Whether it is a symbolic link (or junction): only the link is removed.
    pub is_symlink: bool,
    /// Files inside (for a directory), up to the limit.
    pub files: u64,
    /// Directories inside (for a directory), up to the limit.
    pub dirs: u64,
    /// Counting stopped at the limit; the dialog says "more than ...".
    pub more: bool,
}

impl DeleteRequest {
    /// Entries counted at most.
    pub const COUNT_LIMIT: u64 = 100_000;

    /// Moves the item to the system trash. On [`TrashError::Unavailable`] nothing was
    /// changed: ask the user before [`delete_permanently`](Self::delete_permanently).
    pub fn trash(&self, trash: &Trash) -> Result<TrashedItem, TrashError> {
        trash.put(&self.path)
    }

    /// Deletes for good. Only after the user said so: this cannot be undone.
    pub fn delete_permanently(self) -> io::Result<()> {
        if self.is_dir && !self.is_symlink {
            fs::remove_dir_all(&self.path)
        } else {
            match fs::remove_file(&self.path) {
                // A Windows directory symlink or junction is removed as a directory.
                Err(_) if self.is_symlink && cfg!(windows) => fs::remove_dir(&self.path),
                r => r,
            }
        }
    }
}

/// Describes deleting `path`; deletes nothing.
pub fn request_delete(path: &Path) -> io::Result<DeleteRequest> {
    let meta = fs::symlink_metadata(path)?;
    let mut req = DeleteRequest {
        path: path.to_path_buf(),
        is_dir: meta.is_dir(),
        is_symlink: meta.file_type().is_symlink(),
        files: 0,
        dirs: 0,
        more: false,
    };
    if req.is_dir {
        let mut stack = vec![path.to_path_buf()];
        'outer: while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                if req.files + req.dirs >= DeleteRequest::COUNT_LIMIT {
                    req.more = true;
                    break 'outer;
                }
                match e.file_type() {
                    Ok(t) if t.is_dir() => {
                        req.dirs += 1;
                        stack.push(e.path());
                    }
                    _ => req.files += 1,
                }
            }
        }
    }
    Ok(req)
}

/// The system trash. Cheap to clone; [`Trash::system`] reads the environment once.
#[derive(Clone, Debug)]
pub struct Trash {
    imp: imp::Imp,
}

/// An item in the trash, with what [`Trash::restore`] needs to put it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashedItem {
    /// Where it was (absolute; for a symlink, the link's path).
    pub original: PathBuf,
    /// It was a directory (not a link to one).
    pub is_dir: bool,
    /// Where it is now: the trash's `files/` entry (freedesktop), the Trash's item (macOS),
    /// the Recycle Bin's `$R` file (Windows).
    trashed: PathBuf,
    /// The trash's record of it: `info/<name>.trashinfo` (freedesktop) or the Recycle
    /// Bin's `$I` file (Windows). Removed after a restore.
    info: Option<PathBuf>,
}

impl TrashedItem {
    /// Where the item is in the trash.
    pub fn trashed_path(&self) -> &Path {
        &self.trashed
    }

    /// The trash's record of it (freedesktop `.trashinfo`, Windows `$I`), if any.
    pub fn info_path(&self) -> Option<&Path> {
        self.info.as_deref()
    }

    /// Still in the trash (it was not emptied or restored elsewhere).
    pub fn in_trash(&self) -> bool {
        !self.trashed.as_os_str().is_empty() && fs::symlink_metadata(&self.trashed).is_ok()
    }
}

/// Why an item was not trashed. Nothing was changed in every case but
/// [`TrashError::DeletedPermanently`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrashError {
    /// Nothing is at the path (deleted meanwhile).
    Gone,
    /// It cannot go to the trash: no trash on its drive, a network or removable drive, a
    /// trash on another device (it would be a copy), or a permission problem. The text is
    /// a sentence fragment for "… because {reason}".
    Unavailable(String),
    /// Windows deleted it instead of recycling it, after its own "delete permanently?"
    /// warning (an item too big for the Recycle Bin).
    DeletedPermanently,
}

impl fmt::Display for TrashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TrashError::Gone => f.write_str("it no longer exists"),
            TrashError::Unavailable(why) => f.write_str(why),
            TrashError::DeletedPermanently => f.write_str(
                "Windows deleted it permanently because it could not go to the Recycle Bin",
            ),
        }
    }
}

impl std::error::Error for TrashError {}

/// Where [`Trash::restore`] puts an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreTo {
    /// Its original path (fails with [`RestoreError::Occupied`] if something is there).
    Original,
    /// Beside it: `name (restored).ext`, then `name (restored 2).ext`, …
    Beside,
}

/// Why a restore did not happen. Nothing was changed.
#[derive(Debug)]
pub enum RestoreError {
    /// Something is at the target path now.
    Occupied(PathBuf),
    /// The item is no longer in the trash (it was emptied, or restored by another app).
    Gone,
    /// Another I/O error.
    Io(io::Error),
}

impl fmt::Display for RestoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestoreError::Occupied(p) => write!(f, "{} exists", p.display()),
            RestoreError::Gone => f.write_str("it is no longer in the trash"),
            RestoreError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for RestoreError {}

impl Trash {
    /// The user's trash, as the OS defines it. Linux: `$XDG_DATA_HOME/Trash` (else
    /// `~/.local/share/Trash`); `IRIDIS_TRASH_DIR` replaces it (tests and journeys, so they
    /// never touch the user's trash).
    pub fn system() -> Trash {
        Trash {
            imp: imp::Imp::system(),
        }
    }

    /// The OS's name for it, for messages: "Trash" or "Recycle Bin".
    pub fn display_name() -> &'static str {
        if cfg!(windows) {
            "Recycle Bin"
        } else {
            "Trash"
        }
    }

    /// Moves `path` (a file, a folder or a link) to the trash.
    pub fn put(&self, path: &Path) -> Result<TrashedItem, TrashError> {
        let abs = std::path::absolute(path).map_err(|e| TrashError::Unavailable(e.to_string()))?;
        let meta = match fs::symlink_metadata(&abs) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(TrashError::Gone),
            Err(e) => return Err(TrashError::Unavailable(e.to_string())),
        };
        if abs.parent().is_none() || abs.file_name().is_none() {
            return Err(TrashError::Unavailable(
                "a drive's root cannot go to the trash".into(),
            ));
        }
        let is_dir = meta.is_dir();
        let (trashed, info) = self.imp.put(&abs, is_dir)?;
        Ok(TrashedItem {
            original: abs,
            is_dir,
            trashed,
            info,
        })
    }

    /// Puts `item` back: at its original path, or beside it. Returns where it went.
    /// Missing parent folders are made again (as Finder's Put Back does).
    pub fn restore(&self, item: &TrashedItem, to: RestoreTo) -> Result<PathBuf, RestoreError> {
        if !item.in_trash() {
            return Err(RestoreError::Gone);
        }
        let dest = match to {
            RestoreTo::Original => item.original.clone(),
            RestoreTo::Beside => free_beside(&item.original),
        };
        if fs::symlink_metadata(&dest).is_ok() {
            return Err(RestoreError::Occupied(dest));
        }
        if let Some(parent) = dest.parent()
            && fs::symlink_metadata(parent).is_err()
        {
            fs::create_dir_all(parent).map_err(RestoreError::Io)?;
        }
        match crate::ops::rename_noreplace(&item.trashed, &dest) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                return Err(RestoreError::Occupied(dest));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && !item.in_trash() => {
                return Err(RestoreError::Gone);
            }
            Err(e) => match self.imp.restore_fallback(item, &dest, e) {
                Ok(()) => {}
                Err(e) => return Err(RestoreError::Io(e)),
            },
        }
        // The trash's record goes with it (best effort: a stale record is harmless).
        if let Some(info) = &item.info {
            let _ = fs::remove_file(info);
        }
        Ok(dest)
    }
}

/// `name (restored).ext` beside `original` (then ` (restored 2)`, …): the first free one.
pub fn free_beside(original: &Path) -> PathBuf {
    let name = original
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    // A leading dot is a hidden name, not an extension (".env" → ".env (restored)").
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name.as_str(), ""),
    };
    let mut n = 1u32;
    loop {
        let tag = if n == 1 {
            " (restored)".to_owned()
        } else {
            format!(" (restored {n})")
        };
        let p = original.with_file_name(format!("{stem}{tag}{ext}"));
        if fs::symlink_metadata(&p).is_err() {
            return p;
        }
        n += 1;
    }
}

/// Puts the file a save left at its document's old name in the system trash (ADR 1400):
/// the bin the app gives `ide_doc::set_stray_bin`. ide-doc has checked it is that save's own
/// file (identity, one name, its bytes and time) and that the same bytes are where the file
/// is now; it goes to the trash rather than away, so a mistake can be undone. Only a regular
/// file; nothing is changed when the trash cannot take it (the stray is then left and
/// reported).
pub fn stray_to_trash(path: &Path) -> io::Result<()> {
    Trash::system().put_stray(path)
}

impl Trash {
    /// [`stray_to_trash`] into this trash: a regular file only (a link, a folder or
    /// anything else is refused and left), `NotFound` when it is gone already.
    pub fn put_stray(&self, path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_file() => {}
            Ok(_) => return Err(io::Error::other("not a regular file")),
            Err(e) => return Err(e),
        }
        match self.put(path) {
            Ok(_) => Ok(()),
            Err(TrashError::Gone) => Err(io::ErrorKind::NotFound.into()),
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
impl Trash {
    /// A trash whose home trash is `home_trash` (created on first use), for tests: never
    /// the user's.
    pub fn at(home_trash: PathBuf) -> Trash {
        Trash {
            imp: imp::Imp::at(home_trash),
        }
    }

    /// Treats `topdir` as the top of a separate mount (tests: the `$topdir/.Trash` rules
    /// without mounting anything).
    pub fn with_mount(mut self, topdir: PathBuf) -> Trash {
        self.imp.fake_mounts.push(topdir);
        self
    }

    /// The home trash folder, if there is one.
    pub fn home_trash(&self) -> Option<&Path> {
        self.imp.home.as_deref()
    }
}
