//! Read and save text files without ever silently overwriting a change made on disk.
//!
//! A [`FileStamp`] records what was read (length, modification time, content hash). A save
//! passes the stamp back; if the file on disk no longer matches it, the save is refused with
//! [`WriteError::Conflict`] and the caller asks the user. Writes go to a temporary file in the
//! same directory and are renamed over the target, so a crash never leaves a half-written file.

use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io;
use std::path::Path;
use std::time::SystemTime;

/// What a file looked like when it was last read or written by us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    /// Length in bytes.
    pub len: u64,
    /// Modification time, if the platform reports one.
    pub modified: Option<SystemTime>,
    /// Hash of the content (not cryptographic; detects changes when mtime is coarse).
    pub hash: u64,
}

/// Result of [`read_text`].
#[derive(Debug)]
pub struct ReadText {
    /// The text. Invalid UTF-8 is replaced with U+FFFD (see `lossy`).
    pub text: String,
    /// Whether the file was not valid UTF-8; saving such a text would corrupt the file.
    pub lossy: bool,
    /// Stamp of the bytes that were read.
    pub stamp: FileStamp,
}

/// Why a save failed.
#[derive(Debug)]
pub enum WriteError {
    /// The file changed on disk since `expected` was taken (or was deleted). Nothing was written.
    Conflict {
        /// What the file looks like now (`None` if it no longer exists).
        current: Option<FileStamp>,
    },
    /// An I/O error.
    Io(io::Error),
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Conflict { current: Some(_) } => f.write_str("the file changed on disk"),
            WriteError::Conflict { current: None } => f.write_str("the file was deleted on disk"),
            WriteError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for WriteError {}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

fn stamp_of(meta: &fs::Metadata, bytes: &[u8]) -> FileStamp {
    FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        hash: hash_bytes(bytes),
    }
}

/// Read a text file in one call and stamp it.
pub fn read_text(path: &Path) -> io::Result<ReadText> {
    let bytes = fs::read(path)?;
    let meta = fs::metadata(path)?;
    let stamp = stamp_of(&meta, &bytes);
    match String::from_utf8(bytes) {
        Ok(text) => Ok(ReadText {
            text,
            lossy: false,
            stamp,
        }),
        Err(e) => {
            let text = String::from_utf8_lossy(e.as_bytes()).into_owned();
            Ok(ReadText {
                text,
                lossy: true,
                stamp,
            })
        }
    }
}

/// Stamp of the file as it is on disk now, or `None` if it does not exist.
pub fn current_stamp(path: &Path) -> io::Result<Option<FileStamp>> {
    match fs::read(path) {
        Ok(bytes) => {
            let meta = fs::metadata(path)?;
            Ok(Some(stamp_of(&meta, &bytes)))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Save `text` to `path` if the file on disk still matches `expected` (pass `None` to create a
/// new file, which must not exist yet). Returns the new stamp.
pub fn write_text_checked(
    path: &Path,
    text: &str,
    expected: Option<FileStamp>,
) -> Result<FileStamp, WriteError> {
    // Cheap check first: same length and mtime means unchanged; otherwise compare content.
    let unchanged = match (expected, fs::metadata(path)) {
        (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => true,
        (None, _) => false,
        (Some(_), Err(e)) if e.kind() == io::ErrorKind::NotFound => false,
        (Some(_), Err(e)) => return Err(WriteError::Io(e)),
        (Some(exp), Ok(meta)) => {
            // A whole-second time (FAT, HFS+, SMB) proves nothing: compare (JB-04).
            if meta.len() == exp.len
                && meta.modified().ok() == exp.modified
                && ide_doc::time_is_fine(exp.modified)
            {
                true
            } else {
                let cur = current_stamp(path).map_err(WriteError::Io)?;
                cur.map(|c| c.hash) == Some(exp.hash)
            }
        }
    };
    if !unchanged {
        let current = current_stamp(path).map_err(WriteError::Io)?;
        return Err(WriteError::Conflict { current });
    }
    write_atomic(path, text.as_bytes()).map_err(WriteError::Io)?;
    let meta = fs::metadata(path).map_err(WriteError::Io)?;
    Ok(stamp_of(&meta, text.as_bytes()))
}

/// Through the one safe writer (ADR 1070).
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-save");
    ide_write::write(path, bytes, &OPTS).map(|_| ())
}

#[cfg(test)]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod tests {
    /// VSC-02/03, JB-15 (ADR 1070): this writer goes through ide-write. A write that cannot
    /// finish (RLIMIT_FSIZE in a child, standing in for a full disk) leaves the file; a
    /// symbolic link is written through and kept; a read-only file is refused.
    #[cfg(unix)]
    #[test]
    fn safe_write_full_disk_keeps_the_file() {
        ide_write::fault::in_child("stamp::tests::safe_write_full_disk_keeps_the_file", || {
            let d = std::env::temp_dir().join(format!("hh-safe-fs-full-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            let p = d.join("big.ex");
            let original = vec![b'o'; 88_000];
            std::fs::write(&p, &original).unwrap();
            ide_write::fault::limit_file_size(32_768);
            let text = "n".repeat(90_000);
            let r = current_stamp(&p)
                .unwrap()
                .ok_or(())
                .map_err(|_| ())
                .and_then(|st| write_text_checked(&p, &text, Some(st)).map_err(|_| ()));
            let now = std::fs::read(&p).unwrap();
            let _ = std::fs::remove_dir_all(&d);
            assert!(r.is_err(), "the write cannot fit");
            assert!(now == original, "the file is now {} bytes", now.len());
        });
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_symlink_and_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("hh-safe-fs-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/a.ex");
        std::fs::write(&real, "old\n").unwrap();
        let link = d.join("a.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = "new\n".to_owned();
        let r = current_stamp(&link)
            .unwrap()
            .ok_or(())
            .map_err(|_| ())
            .and_then(|st| write_text_checked(&link, &text, Some(st)).map_err(|_| ()));
        assert!(r.is_ok());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new\n");
        let ro = d.join("ro.ex");
        std::fs::write(&ro, "ro\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let text = "changed\n".to_owned();
        let r = current_stamp(&ro)
            .unwrap()
            .ok_or(())
            .map_err(|_| ())
            .and_then(|st| write_text_checked(&ro, &text, Some(st)).map_err(|_| ()));
        let now = std::fs::read_to_string(&ro).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_err(), "a read-only file is refused");
        assert_eq!(now, "ro\n");
    }

    use super::*;
    use crate::testutil::TempDir;

    /// JB-04 (ADR 1072): a same-length external change that keeps a whole-second time
    /// (FAT, HFS+, SMB) is a conflict, not a silent overwrite.
    #[test]
    fn a_same_length_change_with_a_coarse_time_conflicts() {
        let d = TempDir::new();
        let p = d.path().join("coarse.ex");
        let second = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
        let set = |p: &Path| {
            fs::File::options()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(second)
                .unwrap()
        };
        fs::write(&p, "one\n").unwrap();
        set(&p);
        let st = read_text(&p).unwrap().stamp;
        fs::write(&p, "two\n").unwrap();
        set(&p);
        assert!(matches!(
            write_text_checked(&p, "mine\n", Some(st)),
            Err(WriteError::Conflict { .. })
        ));
        assert_eq!(fs::read_to_string(&p).unwrap(), "two\n");
    }

    #[test]
    fn save_round_trip_and_conflict() {
        let d = TempDir::new();
        let p = d.path().join("a.ex");
        fs::write(&p, "one").unwrap();
        let r = read_text(&p).unwrap();
        assert_eq!(r.text, "one");
        assert!(!r.lossy);
        let s2 = write_text_checked(&p, "two", Some(r.stamp)).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        // Saving again with the fresh stamp works.
        let s3 = write_text_checked(&p, "three", Some(s2)).unwrap();
        // Someone else edits the file: our next save must refuse.
        fs::write(&p, "external change").unwrap();
        match write_text_checked(&p, "mine", Some(s3)) {
            Err(WriteError::Conflict { current: Some(_) }) => {}
            other => panic!("expected conflict, got {other:?}"),
        }
        assert_eq!(fs::read_to_string(&p).unwrap(), "external change");
        // Deleted on disk is a conflict too.
        fs::remove_file(&p).unwrap();
        assert!(matches!(
            write_text_checked(&p, "mine", Some(s3)),
            Err(WriteError::Conflict { current: None })
        ));
        // Creating a new file with `None` works once, then conflicts.
        write_text_checked(&p, "new", None).unwrap();
        assert!(matches!(
            write_text_checked(&p, "new", None),
            Err(WriteError::Conflict { .. })
        ));
    }

    #[test]
    fn touch_without_change_is_not_a_conflict() {
        let d = TempDir::new();
        let p = d.path().join("a.ex");
        fs::write(&p, "same").unwrap();
        let mut r = read_text(&p).unwrap();
        r.stamp.modified = None; // simulate an mtime change with identical bytes
        write_text_checked(&p, "next", Some(r.stamp)).unwrap();
    }

    #[test]
    fn invalid_utf8_is_lossy() {
        let d = TempDir::new();
        let p = d.path().join("bin");
        fs::write(&p, [0x66, 0xff, 0x6f]).unwrap();
        assert!(read_text(&p).unwrap().lossy);
    }
}
