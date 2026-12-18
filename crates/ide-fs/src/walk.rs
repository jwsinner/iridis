//! Project walk into a flat pre-order arena.
//!
//! Layout (tickets.md §3.4 defaults): one `Vec<Entry>` in pre-order, names stored once in a
//! string arena, parents as `u32` indices, and `subtree_end` so a collapsed folder is skipped
//! in O(1). A virtualized tree derives its visible rows from this without allocating per node.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Directory names skipped by default: build output, VCS metadata and fetched dependencies.
pub const DEFAULT_SKIP_DIRS: &[&str] = &["_build", ".git", "deps", "node_modules", ".elixir_ls"];

/// Parent index of top-level entries.
pub const NO_PARENT: u32 = u32::MAX;

/// Options for [`walk`].
#[derive(Clone, Debug)]
pub struct WalkOptions {
    /// Directory names (exact match) that are not descended into or listed.
    pub skip_dirs: Vec<String>,
    /// Stop after this many entries; [`ProjectTree::truncated`] reports it.
    pub max_entries: usize,
    /// Maximum directory depth below the root.
    pub max_depth: u16,
}

impl Default for WalkOptions {
    fn default() -> Self {
        Self {
            skip_dirs: DEFAULT_SKIP_DIRS.iter().map(|s| (*s).to_owned()).collect(),
            max_entries: 250_000,
            max_depth: 64,
        }
    }
}

/// One file or directory in a [`ProjectTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    name_start: u32,
    name_len: u32,
    /// Index of the parent directory, or [`NO_PARENT`] for top-level entries.
    pub parent: u32,
    /// One past the index of this entry's last descendant (`self + 1` for files).
    pub subtree_end: u32,
    /// Depth below the root (top-level entries are 0).
    pub depth: u16,
    /// Whether this is a directory.
    pub is_dir: bool,
}

/// A walked project: entries in pre-order (directories first, then files, each sorted
/// case-insensitively), plus the list of files with their root-relative paths.
#[derive(Debug, Default)]
pub struct ProjectTree {
    root: PathBuf,
    entries: Vec<Entry>,
    names: String,
    /// Indices into `entries` of every file, in pre-order.
    files: Vec<u32>,
    /// Root-relative paths of `files`, `/`-separated, concatenated.
    rel_paths: String,
    /// End offset in `rel_paths` of each file's path.
    rel_ends: Vec<u32>,
    truncated: bool,
}

impl ProjectTree {
    /// The project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// All entries in pre-order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the project has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether the walk stopped at [`WalkOptions::max_entries`].
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// The entry's file or directory name.
    pub fn name(&self, ix: u32) -> &str {
        let e = &self.entries[ix as usize];
        &self.names[e.name_start as usize..(e.name_start + e.name_len) as usize]
    }

    /// Number of files.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Entry index of the `n`th file.
    pub fn file_entry(&self, n: usize) -> u32 {
        self.files[n]
    }

    /// Root-relative, `/`-separated path of the `n`th file.
    pub fn file_rel_path(&self, n: usize) -> &str {
        let start = if n == 0 {
            0
        } else {
            self.rel_ends[n - 1] as usize
        };
        &self.rel_paths[start..self.rel_ends[n] as usize]
    }

    /// Iterator over all files' root-relative paths, in pre-order.
    pub fn file_rel_paths(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        (0..self.files.len()).map(|n| self.file_rel_path(n))
    }

    /// The `n` (file number) for an entry index, if it is a file.
    pub fn file_number(&self, entry: u32) -> Option<usize> {
        self.files.binary_search(&entry).ok()
    }

    /// Absolute path of an entry.
    pub fn path(&self, ix: u32) -> PathBuf {
        let mut chain = Vec::with_capacity(self.entries[ix as usize].depth as usize + 1);
        let mut cur = ix;
        while cur != NO_PARENT {
            chain.push(cur);
            cur = self.entries[cur as usize].parent;
        }
        let mut path = self.root.clone();
        for &c in chain.iter().rev() {
            path.push(self.name(c));
        }
        path
    }

    /// Entry index for an absolute path inside the project, if it was walked.
    pub fn find(&self, path: &Path) -> Option<u32> {
        let rel = path.strip_prefix(&self.root).ok()?;
        let mut range = 0..self.entries.len() as u32;
        let mut found = None;
        for comp in rel.components() {
            let name = comp.as_os_str().to_str()?;
            let mut ix = range.start;
            let mut hit = None;
            while ix < range.end {
                if self.name(ix) == name {
                    hit = Some(ix);
                    break;
                }
                ix = self.entries[ix as usize].subtree_end;
            }
            let h = hit?;
            found = Some(h);
            range = h + 1..self.entries[h as usize].subtree_end;
        }
        found
    }
}

/// Walk `root` into a [`ProjectTree`]. Unreadable subdirectories are skipped; an unreadable
/// root is an error. Symlinked directories are not followed (no cycles).
pub fn walk(root: &Path, opts: &WalkOptions) -> io::Result<ProjectTree> {
    let mut tree = ProjectTree {
        root: root.to_path_buf(),
        ..ProjectTree::default()
    };
    // Fail early if the root itself is unreadable.
    fs::read_dir(root)?;
    let mut rel = String::new();
    let mut scratch = Vec::new();
    walk_dir(&mut tree, opts, root, NO_PARENT, 0, &mut rel, &mut scratch);
    Ok(tree)
}

struct Child {
    name: String,
    is_dir: bool,
}

fn walk_dir(
    tree: &mut ProjectTree,
    opts: &WalkOptions,
    dir: &Path,
    parent: u32,
    depth: u16,
    rel: &mut String,
    scratch: &mut Vec<Vec<Child>>,
) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    // Reuse one child buffer per depth level.
    let mut children = scratch.pop().unwrap_or_default();
    children.clear();
    for ent in rd.flatten() {
        let Ok(ft) = ent.file_type() else { continue };
        let Ok(name) = ent.file_name().into_string() else {
            continue;
        };
        let is_dir = if ft.is_symlink() {
            // Follow symlinks to files only.
            match fs::metadata(ent.path()) {
                Ok(m) if m.is_file() => false,
                _ => continue,
            }
        } else {
            ft.is_dir()
        };
        if is_dir && opts.skip_dirs.contains(&name) {
            continue;
        }
        children.push(Child { name, is_dir });
    }
    children.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| cmp_name(&a.name, &b.name))
    });
    let rel_len = rel.len();
    for child in children.drain(..) {
        if tree.entries.len() >= opts.max_entries {
            tree.truncated = true;
            break;
        }
        let ix = tree.entries.len() as u32;
        tree.entries.push(Entry {
            name_start: tree.names.len() as u32,
            name_len: child.name.len() as u32,
            parent,
            subtree_end: ix + 1,
            depth,
            is_dir: child.is_dir,
        });
        tree.names.push_str(&child.name);
        if !rel.is_empty() {
            rel.push('/');
        }
        rel.push_str(&child.name);
        if child.is_dir {
            if depth < opts.max_depth {
                let sub = dir.join(&child.name);
                walk_dir(tree, opts, &sub, ix, depth + 1, rel, scratch);
            }
            tree.entries[ix as usize].subtree_end = tree.entries.len() as u32;
        } else {
            tree.files.push(ix);
            tree.rel_paths.push_str(rel);
            tree.rel_ends.push(tree.rel_paths.len() as u32);
        }
        rel.truncate(rel_len);
    }
    scratch.push(children);
}

/// Case-insensitive (ASCII) name order, ties broken by byte order.
fn cmp_name(a: &str, b: &str) -> std::cmp::Ordering {
    let ai = a.bytes().map(|c| c.to_ascii_lowercase());
    let bi = b.bytes().map(|c| c.to_ascii_lowercase());
    ai.cmp(bi).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn fixture() -> TempDir {
        let d = TempDir::new();
        for p in [
            "lib/a.ex",
            "lib/b/c.ex",
            "lib/B.ex",
            "mix.exs",
            "_build/x.beam",
            "deps/d/mix.exs",
            "README.md",
        ] {
            let path = d.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        d
    }

    #[test]
    fn walks_preorder_dirs_first_and_skips() {
        let d = fixture();
        let t = walk(d.path(), &WalkOptions::default()).unwrap();
        let names: Vec<_> = (0..t.len() as u32)
            .map(|i| (t.entries()[i as usize].depth, t.name(i)))
            .collect();
        assert_eq!(
            names,
            [
                (0, "lib"),
                (1, "b"),
                (2, "c.ex"),
                (1, "a.ex"),
                (1, "B.ex"),
                (0, "mix.exs"),
                (0, "README.md")
            ]
        );
        let paths: Vec<_> = t.file_rel_paths().collect();
        assert_eq!(
            paths,
            ["lib/b/c.ex", "lib/a.ex", "lib/B.ex", "mix.exs", "README.md"]
        );
        assert_eq!(t.entries()[0].subtree_end, 5);
        assert_eq!(t.path(2), d.path().join("lib").join("b").join("c.ex"));
        assert_eq!(t.find(&d.path().join("lib/b/c.ex")), Some(2));
        assert_eq!(t.find(&d.path().join("lib/zz.ex")), None);
        assert_eq!(t.file_number(2), Some(0));
        assert!(!t.truncated());
    }

    #[test]
    fn truncates() {
        let d = fixture();
        let t = walk(
            d.path(),
            &WalkOptions {
                max_entries: 3,
                ..WalkOptions::default()
            },
        )
        .unwrap();
        assert_eq!(t.len(), 3);
        assert!(t.truncated());
    }
}
