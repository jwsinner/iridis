//! Test helpers.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A temporary directory removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "ide-doc-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Applies `changes` to `text` (consumer replay).
pub fn replay(text: &mut String, changes: ide_doc::Changes<'_>, doc: &ide_doc::Document) {
    match changes {
        ide_doc::Changes::UpToDate => {}
        ide_doc::Changes::Edits(it) => {
            for e in it {
                text.replace_range(e.start..e.old_end, e.text);
            }
        }
        ide_doc::Changes::Resync { .. } => *text = doc.text_string(),
    }
}
