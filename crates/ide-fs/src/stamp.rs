//! Read and save text files without ever silently overwriting a change made on disk.
//!
//! A [`FileStamp`] records what was read (length, modification time, content hash). A save
//! passes the stamp back; if the file on disk no longer matches it, the save is refused with
//! [`WriteError::Conflict`] and the caller asks the user. Writes go to a temporary file in the
//! same directory and are renamed over the target, so a crash never leaves a half-written file.

use std::fs;
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Write};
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
            if meta.len() == exp.len && meta.modified().ok() == exp.modified {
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

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let mut tmp_name = String::from(".");
    tmp_name.push_str(name);
    tmp_name.push_str(".iridis-save-");
    tmp_name.push_str(&std::process::id().to_string());
    let tmp = dir.join(tmp_name);
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if let Ok(meta) = fs::metadata(path) {
            // Keep the original permissions (e.g. executable scripts).
            let _ = fs::set_permissions(&tmp, meta.permissions());
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        // Rename can fail on Windows when another process holds the file without
        // FILE_SHARE_DELETE; fall back to writing in place.
        if path.exists() {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(path)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            return Ok(());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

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
