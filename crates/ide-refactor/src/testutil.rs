//! Temporary project trees for tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::project::Project;

static N: AtomicU32 = AtomicU32::new(0);

/// A temporary folder with files, removed on drop.
pub struct Tree {
    root: PathBuf,
}

impl Tree {
    /// Writes `files` (relative path, content).
    pub fn new(files: &[(&str, &str)]) -> Tree {
        let root = std::env::temp_dir().join(format!(
            "iridis-refactor-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        Tree { root }
    }

    /// The folder.
    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.root
    }

    /// The project.
    pub fn project(&self) -> Project {
        Project::scan(&self.root).unwrap()
    }

    /// A file's content.
    #[allow(dead_code)]
    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.root.join(rel)).unwrap()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
