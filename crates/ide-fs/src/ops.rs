//! File operations for the tree: create, rename, delete (ED-04; ADR 0145).
//!
//! Invariants:
//! - Nothing is ever overwritten: create fails if the name exists, rename fails if the
//!   target exists (except a case-only rename of the same file on a case-insensitive file
//!   system). On Linux the rename is atomic about it (`renameat2(RENAME_NOREPLACE)`).
//! - Delete is two steps: [`request_delete`] describes what would be deleted (for the
//!   "are you sure" dialog) and only [`DeleteRequest::confirm`] deletes. There is no other
//!   delete function in this crate.
//! - Names are validated: not empty, no path separators, not `.` or `..`, and on Windows
//!   none of the reserved characters and device names.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Why a name is not acceptable.
fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

/// Checks a new file or directory name.
pub fn validate_name(name: &str) -> io::Result<()> {
    if name.is_empty() || name.trim().is_empty() {
        return Err(invalid("the name is empty"));
    }
    if name == "." || name == ".." {
        return Err(invalid("the name cannot be . or .."));
    }
    if name.contains('/') || name.contains('\0') || (cfg!(windows) && name.contains('\\')) {
        return Err(invalid("the name cannot contain a path separator"));
    }
    if cfg!(windows) {
        if name.contains(['<', '>', ':', '"', '|', '?', '*'])
            || name.chars().any(|c| (c as u32) < 32)
        {
            return Err(invalid(
                "the name contains a character Windows does not allow",
            ));
        }
        if name.ends_with(['.', ' ']) {
            return Err(invalid("Windows names cannot end with a dot or a space"));
        }
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        let reserved = ["CON", "PRN", "AUX", "NUL"];
        let numbered = ["COM", "LPT"];
        if reserved.contains(&stem.as_str())
            || (stem.len() == 4
                && numbered.contains(&&stem[..3])
                && stem.as_bytes()[3].is_ascii_digit())
        {
            return Err(invalid("the name is reserved on Windows"));
        }
    }
    Ok(())
}

/// Creates an empty file `dir/name`; fails if it exists. Returns its path.
pub fn create_file(dir: &Path, name: &str) -> io::Result<PathBuf> {
    validate_name(name)?;
    let p = dir.join(name);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&p)?;
    Ok(p)
}

/// Creates a directory `dir/name`; fails if it exists. Returns its path.
pub fn create_dir(dir: &Path, name: &str) -> io::Result<PathBuf> {
    validate_name(name)?;
    let p = dir.join(name);
    fs::create_dir(&p)?;
    Ok(p)
}

/// Renames `from` to `new_name` in the same directory; fails if the target exists.
pub fn rename(from: &Path, new_name: &str) -> io::Result<PathBuf> {
    validate_name(new_name)?;
    let to = from
        .parent()
        .ok_or_else(|| invalid("cannot rename the root"))?
        .join(new_name);
    move_to(from, &to)?;
    Ok(to)
}

/// Moves `from` to the full path `to` (e.g. drag and drop into another folder); fails if
/// `to` exists, or if `to` is inside `from`.
pub fn move_to(from: &Path, to: &Path) -> io::Result<()> {
    if to.starts_with(from) && to != from {
        return Err(invalid("cannot move a folder into itself"));
    }
    if to == from {
        return Ok(());
    }
    let case_only = from.parent() == to.parent()
        && from.file_name().zip(to.file_name()).is_some_and(|(a, b)| {
            a != b && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
        });
    if case_only && same_file(from, to) {
        // Case-insensitive file system: the target "exists" because it is the source.
        return fs::rename(from, to);
    }
    rename_noreplace(from, to)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => {
            x == y
                || x.to_string_lossy()
                    .eq_ignore_ascii_case(&y.to_string_lossy())
        }
        _ => false,
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // File systems without RENAME_NOREPLACE: check, then rename.
        Err(rustix::io::Errno::INVAL) | Err(rustix::io::Errno::NOSYS) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "the target exists",
                ));
            }
            fs::rename(from, to)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    // Windows' MoveFileExW without MOVEFILE_REPLACE_EXISTING would refuse too, but std's
    // rename passes it; check first (a narrow race with another process remains).
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the target exists",
        ));
    }
    fs::rename(from, to)
}

/// What a delete would remove, for the confirmation dialog. Counting stops at
/// [`DeleteRequest::COUNT_LIMIT`] entries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use = "nothing is deleted until confirm() is called"]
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

    /// Deletes. The only way this crate deletes anything.
    pub fn confirm(self) -> io::Result<()> {
        if self.is_dir {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn create_rename_delete() {
        let d = TempDir::new();
        let f = create_file(d.path(), "naïve file.ex").unwrap();
        assert!(
            create_file(d.path(), "naïve file.ex").is_err(),
            "no overwrite"
        );
        assert!(create_file(d.path(), "a/b").is_err());
        assert!(create_file(d.path(), "..").is_err());
        assert!(create_file(d.path(), "").is_err());
        let sub = create_dir(d.path(), "lib").unwrap();
        fs::write(sub.join("x.ex"), "x").unwrap();
        create_dir(&sub, "deep").unwrap();
        // Rename never clobbers.
        let other = create_file(d.path(), "other.ex").unwrap();
        assert_eq!(
            rename(&f, "other.ex").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let renamed = rename(&f, "renamed.ex").unwrap();
        assert!(renamed.exists() && !f.exists());
        // Case-only rename works on both kinds of file system.
        let cased = rename(&renamed, "Renamed.ex").unwrap();
        assert!(cased.exists());
        assert!(move_to(&sub, &sub.join("deep/lib")).is_err());
        // Delete: describe, then confirm.
        let req = request_delete(&sub).unwrap();
        assert_eq!(
            (req.is_dir, req.files, req.dirs, req.more),
            (true, 1, 1, false)
        );
        assert!(sub.exists(), "a request deletes nothing");
        req.confirm().unwrap();
        assert!(!sub.exists());
        request_delete(&other).unwrap().confirm().unwrap();
        assert!(!other.exists());
        assert!(request_delete(&other).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_names() {
        assert!(validate_name("con").is_err());
        assert!(validate_name("COM1.txt").is_err());
        assert!(validate_name("a:b").is_err());
        assert!(validate_name("trailing.").is_err());
        assert!(validate_name("ok name.ex").is_ok());
    }
}
