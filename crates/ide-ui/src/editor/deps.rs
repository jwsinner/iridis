//! What the dependency fetch (C-13 GUI, ADR 0402) needs from an open `mix.exs`: whether it
//! has unsaved edits, and the stamp of the bytes its last save wrote (the "edited" stamp of
//! the rollback rules, ADR 0313).

use std::path::Path;

use super::Editors;

impl Editors {
    /// Whether the open document for `path` has unsaved edits (`false` when not open).
    pub fn is_dirty_path(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| self.store.get(t.doc))
            .is_some_and(|d| d.is_dirty())
    }

    /// Length and hash of what the open document for `path` was last loaded from or saved
    /// as, exactly as on disk (BOM included).
    pub fn disk_stamp_of(&self, path: &Path) -> Option<ide_doc::DiskStamp> {
        self.tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| self.store.get(t.doc))
            .and_then(|d| d.disk_stamp())
    }
}
