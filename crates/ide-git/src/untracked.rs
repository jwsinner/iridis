//! Untracked files from ide-fs's [`ProjectTree`] instead of a second directory walk
//! (ticket P-02, ADR 0263).
//!
//! The project tree already lists every directory with git's ignore rules applied
//! (ide-fs uses the same gix-ignore crate, ADR 0140). Merging it with the index's sorted
//! paths gives what `git status` lists as untracked, without reading a directory again:
//!
//! - a file or symlink that is not ignored and not in the index is untracked;
//! - a directory with index entries below it is descended into (git never collapses it);
//! - a directory without index entries is listed once ([`Untracked::Collapsed`]) if it holds
//!   any untracked file, or file by file ([`Untracked::Files`]); empty directories and
//!   directories holding only ignored files are not listed;
//! - a directory that is a gitlink in the index (a submodule) is left to the tracked check.
//!
//! What the tree cannot answer is handed back as **scoped directories** for gix's own walk
//! (pathspec-limited, so only those directories are read): directories the tree did not
//! load (`deps/`, `_build/`, lazy and depth-limited directories that are not ignored), and
//! directories holding a name the tree skips (`.git`, `.hg`, …: a nested repository or
//! another VCS's data), found with one `lstat` per skipped name per directory.
//!
//! [`Plan::Fallback`] means the tree cannot be used at all: a different root, a truncated
//! tree, skipped non-UTF-8 names, ignore settings that differ from git's (`.ignore` files,
//! no global excludes, a different case sensitivity), or case-insensitive matching (whose
//! index lookups this module does not implement yet).

use gix::bstr::BString;
use ide_fs::ignore::GlobalExcludes;
use ide_fs::{EntryFlags, NO_PARENT, ProjectTree};

use crate::status::{EntryKind, Unstaged, Untracked};

/// The outcome of [`plan`].
pub(crate) enum Plan {
    /// Untracked entries (sorted) plus directories for gix's scoped walk.
    Tree {
        items: Vec<Unstaged>,
        scoped: Vec<BString>,
    },
    /// Use gix's full walk.
    Fallback,
}

/// The index's paths below one directory: direct files and subdirectories.
struct Children<'i> {
    /// `(name, is a gitlink)` of entries directly in the directory, sorted.
    files: Vec<(&'i [u8], bool)>,
    /// `(name, lo, hi)` of subdirectories with entries, sorted; `lo..hi` is their range in
    /// the path list.
    dirs: Vec<(&'i [u8], usize, usize)>,
}

struct Walker<'a, 'i> {
    tree: &'a ProjectTree,
    /// Index paths, sorted bytewise, one per path (conflict stages merged), with whether
    /// the entry is a gitlink.
    paths: &'a [(&'i [u8], bool)],
    mode: Untracked,
    skip_names: &'a [String],
    dot_ignore: bool,
    /// Repository-relative path of the directory being visited, with a trailing `/`
    /// (empty at the root).
    rel: Vec<u8>,
    items: Vec<Unstaged>,
    scoped: Vec<BString>,
    fallback: bool,
}

/// Index entry paths for [`plan`]: sorted, deduplicated, with their gitlink flag.
pub(crate) fn index_paths(index: &gix::index::File) -> Vec<(&[u8], bool)> {
    let backing = index.path_backing();
    let mut out: Vec<(&[u8], bool)> = Vec::with_capacity(index.entries().len());
    for e in index.entries() {
        let p: &[u8] = e.path_in(backing);
        let gitlink = e.mode.contains(gix::index::entry::Mode::COMMIT);
        match out.last_mut() {
            Some(last) if last.0 == p => last.1 |= gitlink,
            _ => out.push((p, gitlink)),
        }
    }
    out
}

/// Whether `tree` lists the same files with the same ignore rules as git would see them
/// at the repository's top level `workdir` (`icase`: `core.ignoreCase`).
pub(crate) fn usable(tree: &ProjectTree, workdir: &std::path::Path, icase: bool) -> bool {
    let o = tree.options();
    let same_root = tree.root() == workdir
        || matches!(
            (tree.root().canonicalize(), workdir.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        );
    same_root
        && !tree.truncated()
        && tree.skipped_non_utf8() == 0
        && o.ignore_files
        && o.global_excludes == GlobalExcludes::FromGitConfig
        && tree.case_insensitive() == icase
        && !icase
}

/// Lists untracked entries of the whole worktree from `tree` (see the module docs).
pub(crate) fn plan(tree: &ProjectTree, paths: &[(&[u8], bool)], mode: Untracked) -> Plan {
    let o = tree.options();
    let mut w = Walker {
        tree,
        paths,
        mode,
        skip_names: &o.skip_dirs,
        dot_ignore: o.dot_ignore,
        rel: Vec::new(),
        items: Vec::new(),
        scoped: Vec::new(),
        fallback: false,
    };
    // The root is never collapsed, even with an empty index.
    w.tracked_dir(NO_PARENT, 0, paths.len());
    if w.fallback {
        return Plan::Fallback;
    }
    w.items.sort_by(|a, b| a.path.cmp(&b.path));
    w.scoped.sort();
    w.scoped.dedup();
    Plan::Tree {
        items: w.items,
        scoped: w.scoped,
    }
}

impl<'i> Walker<'_, 'i> {
    /// Direct children of the directory whose entries are `paths[lo..hi]` (all starting
    /// with `self.rel`).
    fn children(&self, lo: usize, hi: usize) -> Children<'i> {
        let base = self.rel.len();
        let mut c = Children {
            files: Vec::new(),
            dirs: Vec::new(),
        };
        let mut k = lo;
        while k < hi {
            let (p, gitlink) = self.paths[k];
            let rest = &p[base..];
            match rest.iter().position(|&b| b == b'/') {
                None => {
                    c.files.push((rest, gitlink));
                    k += 1;
                }
                Some(slash) => {
                    // Everything in `rel + name + '/'`, then skip past it.
                    let prefix = &p[..base + slash + 1];
                    let end = k + self.paths[k..hi].partition_point(|(q, _)| q.starts_with(prefix));
                    c.dirs.push((&rest[..slash], k, end));
                    k = end;
                }
            }
        }
        // Index order is by whole path: `lib-x/a` sorts before `lib/b` ('-' < '/'), so
        // directory names need their own order for the lookups.
        c.dirs.sort_unstable_by(|a, b| a.0.cmp(b.0));
        c
    }

    fn rel_of(&self, name: &str) -> BString {
        let mut p = BString::from(self.rel.as_slice());
        p.extend_from_slice(name.as_bytes());
        p
    }

    /// Pushes a directory name onto `rel`; returns the length to truncate back to.
    fn enter(&mut self, name: &str) -> usize {
        let len = self.rel.len();
        self.rel.extend_from_slice(name.as_bytes());
        self.rel.push(b'/');
        len
    }

    /// Whether the directory at `rel` (absolute: under the tree root) holds a name the
    /// tree skips (another repository's or VCS's data).
    fn has_skipped_name(&self) -> bool {
        if self.skip_names.is_empty() {
            return false;
        }
        let mut abs = self.tree.root().to_path_buf();
        if let Ok(s) = std::str::from_utf8(&self.rel) {
            abs.push(s.trim_end_matches('/'));
        }
        self.skip_names
            .iter()
            .any(|n| std::fs::symlink_metadata(abs.join(n)).is_ok())
    }

    /// A directory with index entries below it (`paths[lo..hi]`); `dir` is its tree index
    /// (`NO_PARENT` for the root).
    fn tracked_dir(&mut self, dir: u32, lo: usize, hi: usize) {
        let c = self.children(lo, hi);
        let at_root = dir == NO_PARENT;
        // Another VCS's directory in here is unknown to the tree: let gix look at it.
        for n in self.skip_names {
            if at_root && n == ".git" {
                continue;
            }
            let mut abs = self.tree.root().to_path_buf();
            if let Ok(s) = std::str::from_utf8(&self.rel) {
                abs.push(s.trim_end_matches('/'));
            }
            abs.push(n);
            if std::fs::symlink_metadata(&abs).is_ok_and(|m| m.is_dir()) {
                self.scoped.push(self.rel_of(n));
            }
        }
        let kids: Vec<u32> = if at_root {
            top_level(self.tree)
        } else {
            self.tree.children(dir).collect()
        };
        for ix in kids {
            if self.fallback {
                return;
            }
            let e = self.tree.entries()[ix as usize];
            if e.flags.contains(EntryFlags::IGNORED) {
                continue;
            }
            let name = self.tree.name(ix);
            let as_file = !e.is_dir || e.flags.contains(EntryFlags::SYMLINK);
            if as_file {
                if self.dot_ignore && name == ".ignore" {
                    self.fallback = true;
                    return;
                }
                if name == ".git" {
                    // A `gitdir:` file (linked worktree, submodule): never listed by git.
                    continue;
                }
                let tracked = c
                    .files
                    .binary_search_by(|(f, _)| (*f).cmp(name.as_bytes()))
                    .is_ok();
                if !tracked {
                    self.items.push(Unstaged {
                        path: self.rel_of(name),
                        change: None,
                        kind: EntryKind::Untracked,
                    });
                }
                continue;
            }
            if let Ok(i) = c.files.binary_search_by(|(f, _)| (*f).cmp(name.as_bytes()))
                && c.files[i].1
            {
                // A submodule: the tracked check reports it.
                continue;
            }
            let sub = c
                .dirs
                .binary_search_by(|(d, _, _)| (*d).cmp(name.as_bytes()))
                .ok()
                .map(|i| (c.dirs[i].1, c.dirs[i].2));
            if e.flags.contains(EntryFlags::UNLOADED) {
                self.scoped.push(self.rel_of(name));
                continue;
            }
            let len = self.enter(name);
            match sub {
                Some((a, b)) => self.tracked_dir(ix, a, b),
                None => self.untracked_dir(ix),
            }
            self.rel.truncate(len);
        }
    }

    /// A loaded, not ignored directory without index entries below it, at `rel`.
    fn untracked_dir(&mut self, dir: u32) {
        if self.has_skipped_name() {
            // A nested repository (listed as `dir/` in every mode) or another VCS's data.
            let mut p = BString::from(self.rel.as_slice());
            p.pop();
            self.scoped.push(p);
            return;
        }
        match self.mode {
            Untracked::Collapsed => {
                let entries = self.tree.entries();
                let mut i = dir as usize + 1;
                let end = entries[dir as usize].subtree_end as usize;
                let base = self.rel.len();
                let mut found = false;
                while i < end {
                    let e = entries[i];
                    if e.flags.contains(EntryFlags::IGNORED) {
                        i = e.subtree_end as usize;
                        continue;
                    }
                    if !e.is_dir || e.flags.contains(EntryFlags::SYMLINK) {
                        if self.dot_ignore && self.tree.name(i as u32) == ".ignore" {
                            self.fallback = true;
                            return;
                        }
                        found = true;
                        break;
                    }
                    if e.flags.contains(EntryFlags::UNLOADED) {
                        break;
                    }
                    // A subdirectory: anything the tree skipped in it counts as content
                    // only gix can classify.
                    self.rel.truncate(base);
                    self.push_rel_path(i as u32, dir);
                    let skipped = self.has_skipped_name();
                    self.rel.truncate(base);
                    if skipped {
                        break;
                    }
                    i += 1;
                }
                let mut p = BString::from(&self.rel[..base]);
                p.pop();
                if found {
                    self.items.push(Unstaged {
                        path: p,
                        change: None,
                        kind: EntryKind::UntrackedDir,
                    });
                } else if i < end {
                    // Stopped at something unknown: gix decides for the whole directory.
                    self.scoped.push(p);
                }
            }
            Untracked::Files => {
                for ix in self.tree.children(dir).collect::<Vec<_>>() {
                    if self.fallback {
                        return;
                    }
                    let e = self.tree.entries()[ix as usize];
                    if e.flags.contains(EntryFlags::IGNORED) {
                        continue;
                    }
                    let name = self.tree.name(ix);
                    if !e.is_dir || e.flags.contains(EntryFlags::SYMLINK) {
                        if self.dot_ignore && name == ".ignore" {
                            self.fallback = true;
                            return;
                        }
                        self.items.push(Unstaged {
                            path: self.rel_of(name),
                            change: None,
                            kind: EntryKind::Untracked,
                        });
                        continue;
                    }
                    if e.flags.contains(EntryFlags::UNLOADED) {
                        self.scoped.push(self.rel_of(name));
                        continue;
                    }
                    let len = self.enter(name);
                    self.untracked_dir(ix);
                    self.rel.truncate(len);
                }
            }
            Untracked::None => {}
        }
    }

    /// Appends the path of tree entry `ix` below `top` (a directory whose path is
    /// already in `rel`) to `rel`, with a trailing `/`.
    fn push_rel_path(&mut self, ix: u32, top: u32) {
        let mut chain = Vec::new();
        let mut at = ix;
        while at != top && at != NO_PARENT {
            chain.push(at);
            at = self.tree.entries()[at as usize].parent;
        }
        for &a in chain.iter().rev() {
            let name = self.tree.name(a);
            self.rel.extend_from_slice(name.as_bytes());
            self.rel.push(b'/');
        }
    }
}

/// Top-level entries of the tree, in tree order.
fn top_level(tree: &ProjectTree) -> Vec<u32> {
    let mut out = Vec::new();
    let entries = tree.entries();
    let mut i = 0usize;
    while i < entries.len() {
        out.push(i as u32);
        i = entries[i].subtree_end as usize;
    }
    out
}
