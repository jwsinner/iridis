//! File operations for the tree: create, rename, delete (ED-04; ADR 0145).
//!
//! Invariants:
//! - Nothing is ever overwritten: create fails if the name exists, rename fails if the
//!   target exists (except a case-only rename of the same file on a case-insensitive file
//!   system). On Linux the rename is atomic about it (`renameat2(RENAME_NOREPLACE)`).
//! - Delete lives in [`crate::delete`], the one module that removes anything: a request
//!   describes what would go; it then moves to the system trash, or, only after the user
//!   said so, is deleted permanently. Re-exported here.
//! - Names are validated: not empty, no path separators, not `.` or `..`, and on Windows
//!   none of the reserved characters and device names.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use crate::delete::{DeleteRequest, request_delete};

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

/// `a` and `b` name the same file. On Unix by device and inode, so a case-only rename of a
/// non-ASCII name (`école.ex` to `École.ex` on APFS) is recognised too (VSC-23, ADR 1129);
/// elsewhere by the canonical paths, which Windows returns in the on-disk case.
#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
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

/// Renames `from` to `to`, failing with `AlreadyExists` if `to` exists (also for links).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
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

/// Renames `from` to `to`, failing with `AlreadyExists` if `to` exists (also for links).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// VSC-23: case-only renames there and back, ASCII and not, with the contents kept.
    /// On a case-insensitive file system (APFS's default, NTFS) the target "exists" as the
    /// source itself; on Linux this is a plain rename. Run on the founder's Mac too.
    #[test]
    fn case_only_renames_go_there_and_back() {
        let d = TempDir::new();
        for (a, b) in [
            ("foo.ex", "Foo.ex"),
            ("école.ex", "École.ex"),
            ("naïve.ex", "NAÏVE.ex"),
        ] {
            let f = create_file(d.path(), a).unwrap();
            fs::write(&f, a).unwrap();
            let there = rename(&f, b).unwrap();
            let names = |d: &Path| -> Vec<String> {
                fs::read_dir(d)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            };
            assert!(
                names(d.path()).contains(&b.to_owned()),
                "{:?}",
                names(d.path())
            );
            assert!(!names(d.path()).contains(&a.to_owned()));
            let back = rename(&there, a).unwrap();
            assert!(names(d.path()).contains(&a.to_owned()));
            assert_eq!(fs::read_to_string(&back).unwrap(), a);
            // A different file with a case-variant name is still never replaced.
            let other = d.path().join(b);
            if fs::symlink_metadata(&other).is_err() {
                fs::write(&other, "other").unwrap();
                assert_eq!(
                    rename(&back, b).unwrap_err().kind(),
                    io::ErrorKind::AlreadyExists
                );
                fs::remove_file(&other).unwrap();
            }
            fs::remove_file(&back).unwrap();
        }
    }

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
        // Delete: describe, then delete permanently (trash: `delete` tests).
        let req = request_delete(&sub).unwrap();
        assert_eq!(
            (req.is_dir, req.files, req.dirs, req.more),
            (true, 1, 1, false)
        );
        assert!(sub.exists(), "a request deletes nothing");
        req.delete_permanently().unwrap();
        assert!(!sub.exists());
        request_delete(&other)
            .unwrap()
            .delete_permanently()
            .unwrap();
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
