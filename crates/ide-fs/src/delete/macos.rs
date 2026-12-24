//! The Finder Trash through `NSFileManager trashItemAtURL:resultingItemURL:error:` (ADR
//! 1090). The call returns the item's URL in the Trash (the volume's own `.Trashes` on
//! other volumes), so a restore is a rename back on the same volume. It fails, changing
//! nothing, where the volume has no Trash (network shares, some removable media): that is
//! `Unavailable`. objc2-foundation is already in the build through gpui; it is plain Rust
//! and needs no SDK to type-check (`cargo xtask check-macos`).

use std::io;
use std::path::{Path, PathBuf};

use objc2_foundation::{NSFileManager, NSString, NSURL};

use super::TrashError;

#[derive(Clone, Debug)]
pub(super) struct Imp;

impl Imp {
    pub(super) fn system() -> Imp {
        Imp
    }

    pub(super) fn put(
        &self,
        abs: &Path,
        _is_dir: bool,
    ) -> Result<(PathBuf, Option<PathBuf>), TrashError> {
        let Some(s) = abs.to_str() else {
            return Err(TrashError::Unavailable(
                "its path is not valid Unicode".into(),
            ));
        };
        objc2::rc::autoreleasepool(|_| {
            // `fileURLWithPath` does not resolve links: a link is trashed as the link.
            let url = NSURL::fileURLWithPath(&NSString::from_str(s));
            let fm = NSFileManager::defaultManager();
            let mut out: Option<objc2::rc::Retained<NSURL>> = None;
            match fm.trashItemAtURL_resultingItemURL_error(&url, Some(&mut out)) {
                Ok(()) => {
                    let trashed = out
                        .and_then(|u| u.path())
                        .map(|p| PathBuf::from(p.to_string()))
                        .unwrap_or_default();
                    Ok((trashed, None))
                }
                Err(e) => {
                    if std::fs::symlink_metadata(abs).is_err() {
                        return Err(TrashError::Gone);
                    }
                    Err(TrashError::Unavailable(format!(
                        "macOS could not move it to the Trash ({})",
                        e.localizedDescription()
                    )))
                }
            }
        })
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
}
