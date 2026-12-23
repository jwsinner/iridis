//! The config folder, kept as it was (ADR 0746): a snapshot before Neovim runs, and after it
//! every changed file put back and every new file removed. Plugin managers write lock files
//! (`lazy-lock.json`) and state (`lazyvim.json`) into the config folder at startup; the
//! import promises to change nothing there.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// At most this many files are watched.
const MAX_FILES: usize = 4000;
/// Files up to this size are kept whole, so they can be put back.
const MAX_FILE: u64 = 4 << 20;
/// At most this much is kept in all.
const MAX_TOTAL: u64 = 32 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    len: u64,
    modified: Option<SystemTime>,
    /// The bytes, when small enough to put back.
    bytes: Option<Vec<u8>>,
}

/// A snapshot of a folder.
#[derive(Debug, Default)]
pub struct Guard {
    root: PathBuf,
    files: BTreeMap<PathBuf, Seen>,
    dirs: Vec<PathBuf>,
    /// The folder had more than [`MAX_FILES`] files: only those are watched.
    pub partial: bool,
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, dirs: &mut Vec<PathBuf>, cap: usize) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return true;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        let p = e.path();
        if ft.is_dir() {
            // Git's own files change only through git; a plugin manager never writes them.
            if e.file_name() == ".git" {
                continue;
            }
            dirs.push(p.clone());
            if !walk(&p, out, dirs, cap) {
                return false;
            }
        } else if ft.is_file() {
            if out.len() >= cap {
                return false;
            }
            out.push(p);
        }
    }
    true
}

impl Guard {
    /// Takes the snapshot (a missing folder is an empty snapshot).
    pub fn take(root: &Path) -> Guard {
        let mut paths = Vec::new();
        let mut dirs = Vec::new();
        let complete = walk(root, &mut paths, &mut dirs, MAX_FILES);
        let mut total = 0u64;
        let mut files = BTreeMap::new();
        for p in paths {
            let Ok(md) = std::fs::metadata(&p) else {
                continue;
            };
            let len = md.len();
            let bytes = if len <= MAX_FILE && total + len <= MAX_TOTAL {
                total += len;
                std::fs::read(&p).ok()
            } else {
                None
            };
            files.insert(
                p,
                Seen {
                    len,
                    modified: md.modified().ok(),
                    bytes,
                },
            );
        }
        Guard {
            root: root.to_owned(),
            files,
            dirs,
            partial: !complete,
        }
    }

    /// Puts the folder back. Returns what it did, one line per file (paths relative to the
    /// folder), and what it could not do.
    pub fn restore(&self) -> Vec<String> {
        let mut out = Vec::new();
        let rel = |p: &Path| {
            p.strip_prefix(&self.root)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        };
        let mut now = Vec::new();
        let mut dirs = Vec::new();
        walk(&self.root, &mut now, &mut dirs, MAX_FILES * 2);
        for (p, seen) in &self.files {
            let changed = match std::fs::metadata(p) {
                Ok(md) => {
                    md.len() != seen.len
                        || md.modified().ok() != seen.modified
                        || seen
                            .bytes
                            .as_ref()
                            .is_some_and(|b| std::fs::read(p).ok().as_ref() != Some(b))
                }
                Err(_) => true,
            };
            if !changed {
                continue;
            }
            match &seen.bytes {
                Some(b) => match std::fs::write(p, b) {
                    Ok(()) => out.push(format!("{} was changed and has been put back", rel(p))),
                    Err(e) => out.push(format!(
                        "{} was changed and could not be put back: {e}",
                        rel(p)
                    )),
                },
                None => out.push(format!(
                    "{} was changed (too large to have been kept, so it could not be put back)",
                    rel(p)
                )),
            }
        }
        for p in now {
            // A partial snapshot cannot tell new files from unwatched ones: leave them.
            if self.files.contains_key(&p) || self.partial {
                continue;
            }
            match std::fs::remove_file(&p) {
                Ok(()) => out.push(format!("{} was created and has been removed", rel(&p))),
                Err(e) => out.push(format!(
                    "{} was created and could not be removed: {e}",
                    rel(&p)
                )),
            }
        }
        // New folders, deepest first, if empty now.
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in dirs {
            if !self.dirs.contains(&d) && std::fs::remove_dir(&d).is_ok() {
                out.push(format!("{}/ was created and has been removed", rel(&d)));
            }
        }
        out
    }

    /// How many files are watched.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether no file is watched.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_files_are_put_back_and_new_ones_removed() {
        let dir = std::env::temp_dir().join(format!("ide-nvim-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lua/config")).unwrap();
        std::fs::write(dir.join("init.lua"), b"require('config.lazy')\n").unwrap();
        std::fs::write(dir.join("lazy-lock.json"), b"{\"a\": 1}\n").unwrap();
        std::fs::write(dir.join("lua/config/lazy.lua"), b"-- x\n").unwrap();
        let g = Guard::take(&dir);
        assert_eq!(g.len(), 3);
        assert!(g.restore().is_empty(), "nothing changed");
        std::fs::write(dir.join("lazy-lock.json"), b"{}\n").unwrap();
        std::fs::create_dir_all(dir.join("new")).unwrap();
        std::fs::write(dir.join("new/lazyvim.json"), b"{}").unwrap();
        let done = g.restore();
        assert_eq!(
            done,
            vec![
                "lazy-lock.json was changed and has been put back",
                "new/lazyvim.json was created and has been removed",
                "new/ was created and has been removed",
            ]
        );
        assert_eq!(
            std::fs::read(dir.join("lazy-lock.json")).unwrap(),
            b"{\"a\": 1}\n"
        );
        assert!(!dir.join("new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
