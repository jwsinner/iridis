//! Project walk into a flat pre-order sequence with stable entry IDs and incremental refresh
//! (ADR 0140, 0141, 0300; speed of light in docs/perf/b-03-walk.md).
//!
//! Layout (tickets.md §3.4 defaults): entries in pre-order addressed by a flat `u32` index,
//! names stored once per storage chunk, `subtree_end` so a collapsed folder is skipped in
//! O(1), and an [`EntryId`] per path that survives refreshes (the UI keys expansion and
//! selection by it). A virtualized tree derives its visible rows without allocating per node
//! ([`ProjectTree::visit`]).
//!
//! A [`ProjectTree`] is immutable: [`ProjectTree::refresh`] builds the next tree from this one
//! by re-listing only the directories named dirty and sharing everything else: the entries
//! are stored in `Arc` chunks (`tree.rs`, ADR 0300), so unchanged runs of the tree are
//! reused as whole chunks rather than copied. Publishing a snapshot (`Arc<ProjectTree>`)
//! after a one-file change costs the re-read directory and the chunks around it, not the
//! tree's size.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::ignore::{GlobalExcludes, IgnoreFile, IgnoreStack, RepoRules};
use crate::sys::{self, Kind, Listing};
pub use crate::tree::{DirStamp, Entry, ProjectTree, TreeDelta};
use crate::tree::{Fresh, Node, Piece};

/// Directory names never listed: version-control metadata (git itself never lists `.git`).
pub const DEFAULT_SKIP_DIRS: &[&str] = &[".git", ".hg", ".svn", ".jj"];

/// Directory names listed but not descended into until requested (any depth): tool caches
/// that are huge and rarely browsed, whether or not a `.gitignore` names them.
pub const DEFAULT_LAZY_DIRS: &[&str] = &["node_modules", ".elixir_ls", ".expert"];

/// Parent index of top-level entries (and the index the root stands for in
/// [`DirtyDir`]-style APIs).
pub const NO_PARENT: u32 = u32::MAX;

/// Stable identity of a path within a tree and every tree refreshed from it (an interned
/// path ID). IDs are never reused; [`EntryId::ROOT`] is the project root itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryId(pub u32);

impl EntryId {
    /// The project root (not an entry of its own).
    pub const ROOT: EntryId = EntryId(0);
}

/// Classification bits of an [`Entry`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct EntryFlags(pub u8);

impl EntryFlags {
    /// Matched by ignore rules (`.gitignore`, `.ignore`, `info/exclude`, global excludes),
    /// or inside an ignored directory that was loaded on request. Not in
    /// [`ProjectTree::file_count`]'s list; shown dimmed.
    pub const IGNORED: EntryFlags = EntryFlags(1);
    /// The root's `deps/` directory or inside it (spec ED-04: excluded from ordinary search,
    /// available on request).
    pub const DEPENDENCY: EntryFlags = EntryFlags(2);
    /// The root's `_build/` directory or inside it.
    pub const BUILD: EntryFlags = EntryFlags(4);
    /// A directory whose children were not walked (ignored, dependency, build, symlinked,
    /// lazy or beyond the depth limit). [`ProjectTree::load_subtree`] walks it.
    pub const UNLOADED: EntryFlags = EntryFlags(8);
    /// A symbolic link (or Windows junction); directory links are not followed by default.
    pub const SYMLINK: EntryFlags = EntryFlags(16);

    /// Whether all bits of `other` are set.
    pub fn contains(self, other: EntryFlags) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether any bit of `other` is set.
    pub fn intersects(self, other: EntryFlags) -> bool {
        self.0 & other.0 != 0
    }

    fn with(self, other: EntryFlags) -> EntryFlags {
        EntryFlags(self.0 | other.0)
    }
}

/// Options for [`walk`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalkOptions {
    /// Directory names (exact match) that are not listed at all.
    pub skip_dirs: Vec<String>,
    /// Directory names (exact match) listed with [`EntryFlags::UNLOADED`], at any depth.
    pub lazy_dirs: Vec<String>,
    /// Name of the root's dependency directory (`deps`), flagged and not walked by default.
    pub deps_dir: Option<String>,
    /// Name of the root's build directory (`_build`), flagged and not walked by default.
    pub build_dir: Option<String>,
    /// Honor `.gitignore`, `.git/info/exclude` and global excludes.
    pub ignore_files: bool,
    /// Also honor `.ignore` files (ripgrep's convention), above `.gitignore` in the same
    /// directory.
    pub dot_ignore: bool,
    /// Where global excludes come from.
    pub global_excludes: GlobalExcludes,
    /// Case-insensitive ignore matching; `None` reads `core.ignorecase`, else the OS default.
    pub case_insensitive: Option<bool>,
    /// List ignored entries (flagged, ignored directories not walked) rather than dropping
    /// them.
    pub show_ignored: bool,
    /// Stop after this many entries; [`ProjectTree::truncated`] reports it.
    pub max_entries: usize,
    /// Maximum directory depth below the root.
    pub max_depth: u16,
    /// Record each listed directory's [`DirStamp`] (one `fstat` per directory), so a saved
    /// tree can be validated by `stat` instead of being walked again (ADR 0301).
    pub dir_stamps: bool,
}

impl Default for WalkOptions {
    fn default() -> Self {
        let owned = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect();
        Self {
            skip_dirs: owned(DEFAULT_SKIP_DIRS),
            lazy_dirs: owned(DEFAULT_LAZY_DIRS),
            deps_dir: Some("deps".into()),
            build_dir: Some("_build".into()),
            ignore_files: true,
            dot_ignore: true,
            global_excludes: GlobalExcludes::FromGitConfig,
            case_insensitive: None,
            show_ignored: true,
            max_entries: 250_000,
            max_depth: 64,
            dir_stamps: false,
        }
    }
}

/// How much of a directory [`ProjectTree::refresh`] re-reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refresh {
    /// List the directory again; subdirectories that still exist keep their subtrees.
    Shallow,
    /// Walk the directory's whole subtree again (ignore rules changed, watcher overflow).
    Deep,
}

/// A directory to refresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DirtyDir {
    /// The directory ([`EntryId::ROOT`] for the root).
    pub dir: EntryId,
    /// How much to re-read.
    pub mode: Refresh,
}

impl ProjectTree {
    /// Whether the walk stopped at [`WalkOptions::max_entries`].
    pub fn truncated(&self) -> bool {
        self.truncated
    }

    /// Entries skipped because their names are not valid UTF-8.
    pub fn skipped_non_utf8(&self) -> u32 {
        self.skipped
    }

    /// The options this tree was walked with.
    pub fn options(&self) -> &WalkOptions {
        &self.opts
    }

    /// Whether ignore rules match case-insensitively for this tree.
    pub fn case_insensitive(&self) -> bool {
        self.repo.as_ref().is_some_and(|r| r.icase)
    }

    /// Direct children of a directory (`NO_PARENT` for the root's), in display order.
    pub fn children(&self, dir: u32) -> impl Iterator<Item = u32> + '_ {
        let (mut ix, end) = if dir == NO_PARENT {
            (0, self.len() as u32)
        } else {
            (dir + 1, self.entry(dir).subtree_end)
        };
        std::iter::from_fn(move || {
            if ix >= end {
                return None;
            }
            let cur = ix;
            ix = self.entry(cur).subtree_end;
            Some(cur)
        })
    }

    /// Absolute path of an entry.
    pub fn path(&self, ix: u32) -> PathBuf {
        let mut path = self.root.clone();
        for c in self.chain(ix).iter().rev() {
            path.push(self.name(*c));
        }
        path
    }

    /// Root-relative, `/`-separated path of any entry.
    pub fn rel_path(&self, ix: u32) -> String {
        let mut s = String::new();
        for (i, c) in self.chain(ix).iter().rev().enumerate() {
            if i > 0 {
                s.push('/');
            }
            s.push_str(self.name(*c));
        }
        s
    }

    fn chain(&self, ix: u32) -> Vec<u32> {
        let mut chain = Vec::with_capacity(self.entry(ix).depth as usize + 1);
        let mut cur = ix;
        while cur != NO_PARENT {
            chain.push(cur);
            cur = self.parent(cur);
        }
        chain
    }

    fn child_named(&self, dir: u32, name: &str, icase: bool) -> Option<u32> {
        let mut fallback = None;
        for c in self.children(dir) {
            let n = self.name(c);
            if n == name {
                return Some(c);
            }
            if icase && fallback.is_none() && eq_icase(n, name) {
                fallback = Some(c);
            }
        }
        fallback
    }

    /// Entry index for an absolute path inside the project, if it was walked. On Windows and
    /// macOS (case-insensitive file systems) a case-insensitive match is accepted when no
    /// exact one exists, and `\\?\` verbatim prefixes are ignored.
    pub fn find(&self, path: &Path) -> Option<u32> {
        let comps = rel_components(&self.root, path, FS_ICASE)?;
        let mut cur = NO_PARENT;
        for name in comps {
            cur = self.child_named(cur, &name, FS_ICASE)?;
        }
        (cur != NO_PARENT).then_some(cur)
    }

    /// Entry index for a root-relative `/`-separated path.
    pub fn find_rel(&self, rel: &str) -> Option<u32> {
        let mut cur = NO_PARENT;
        for name in rel.split('/').filter(|s| !s.is_empty()) {
            cur = self.child_named(cur, name, FS_ICASE)?;
        }
        (cur != NO_PARENT).then_some(cur)
    }

    /// Directories a per-directory watcher should watch: the root and every walked
    /// (not [`EntryFlags::UNLOADED`]) directory.
    pub fn loaded_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        std::iter::once(self.root.clone()).chain(
            self.iter()
                .filter(|(_, e)| e.is_dir && !e.flags.contains(EntryFlags::UNLOADED))
                .map(|(i, _)| self.path(i)),
        )
    }

    /// Which directory must be refreshed after a create, delete or rename of `path`
    /// (reported by a watcher), or `None` when the path is outside the walked tree (inside
    /// an unloaded or skipped directory, or outside the root). A change to an ignore file
    /// refreshes its directory deeply.
    pub fn dirty_for(&self, path: &Path) -> Option<DirtyDir> {
        let comps = rel_components(&self.root, path, FS_ICASE)?;
        let (last, parents) = comps.split_last()?;
        if comps
            .iter()
            .any(|c| self.opts.skip_dirs.iter().any(|s| s == c))
        {
            return None;
        }
        let mut cur = NO_PARENT;
        for name in parents {
            match self.child_named(cur, name, FS_ICASE) {
                Some(c) => cur = c,
                // Not walked yet: the nearest walked ancestor's shallow refresh finds it.
                None => break,
            }
            let e = self.entry(cur);
            if !e.is_dir || e.flags.contains(EntryFlags::UNLOADED) {
                return None;
            }
        }
        let dir = if cur == NO_PARENT {
            EntryId::ROOT
        } else {
            self.entry(cur).id
        };
        let deep = last == ".gitignore" || (self.opts.dot_ignore && last == ".ignore");
        Some(DirtyDir {
            dir,
            mode: if deep {
                Refresh::Deep
            } else {
                Refresh::Shallow
            },
        })
    }

    /// The next tree: `dirty` directories re-read from disk, everything else shared with
    /// this tree (whole storage chunks are reused, so the cost is the re-read directories
    /// plus the chunks around them, not the tree's size). IDs of paths that still exist are
    /// kept. Unknown IDs are ignored. [`ProjectTree::delta`] of the result says which
    /// walked directories appeared or went away.
    pub fn refresh(&self, dirty: &[DirtyDir]) -> io::Result<ProjectTree> {
        let mut marks: Vec<(u32, Refresh)> = dirty
            .iter()
            .filter_map(|d| {
                if d.dir == EntryId::ROOT {
                    Some((NO_PARENT, d.mode))
                } else {
                    self.index_of(d.dir)
                        .filter(|&i| self.entry(i).is_dir)
                        .map(|i| (i, d.mode))
                }
            })
            .collect();
        marks.sort_unstable();
        marks.dedup_by(|b, a| {
            if a.0 == b.0 {
                a.1 = a.1.max(b.1);
                true
            } else {
                false
            }
        });
        if self.truncated {
            // Entries past the cut were never listed: only a full walk can find them.
            marks = vec![(NO_PARENT, Refresh::Deep)];
        }
        let full = marks.first() == Some(&(NO_PARENT, Refresh::Deep));
        let mut b = Builder::new(
            self.root.clone(),
            self.opts.clone(),
            self.repo.clone(),
            Some(self),
            marks,
        );
        b.next_id = self.next_id;
        b.loaded = self.loaded.clone();
        let (t, truncated_with_old) = b.run()?;
        if truncated_with_old && !full {
            // Shared runs cannot be cut at `max_entries`: redo as a full re-walk.
            return self.refresh(&[DirtyDir {
                dir: EntryId::ROOT,
                mode: Refresh::Deep,
            }]);
        }
        Ok(t)
    }

    /// The next tree with the unloaded directory `id` walked (and remembered as loaded, so
    /// later refreshes keep it). Its entries keep the flags of the directory (e.g. files in
    /// `deps/` are [`EntryFlags::DEPENDENCY`]).
    pub fn load_subtree(&self, id: EntryId) -> io::Result<ProjectTree> {
        let mut t = self.clone();
        if let Err(pos) = t.loaded.binary_search(&id) {
            t.loaded.insert(pos, id);
        }
        t.refresh(&[DirtyDir {
            dir: id,
            mode: Refresh::Deep,
        }])
    }

    /// The next tree with `id`'s subtree unloaded again.
    pub fn unload_subtree(&self, id: EntryId) -> io::Result<ProjectTree> {
        let mut t = self.clone();
        t.loaded.retain(|&l| l != id);
        let parent = self
            .index_of(id)
            .map(|i| self.parent(i))
            .map_or(EntryId::ROOT, |p| {
                if p == NO_PARENT {
                    EntryId::ROOT
                } else {
                    self.entry(p).id
                }
            });
        t.refresh(&[DirtyDir {
            dir: parent,
            mode: Refresh::Shallow,
        }])
    }
}

/// Case-insensitive file systems by default (Windows, macOS).
const FS_ICASE: bool = cfg!(any(windows, target_os = "macos"));

fn eq_icase(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b)
        || a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
}

/// `path`'s components below `root` as strings; handles `\\?\` verbatim prefixes and, when
/// `icase`, case differences in the root part.
pub(crate) fn rel_components(root: &Path, path: &Path, icase: bool) -> Option<Vec<String>> {
    fn norm(c: Component<'_>) -> String {
        let s = c.as_os_str().to_string_lossy();
        let s = match s.strip_prefix(r"\\?\UNC\") {
            Some(r) => {
                let mut u = String::from(r"\\");
                u.push_str(r);
                u
            }
            None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned(),
        };
        s.replace('/', "\\")
    }
    let mut r = root
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    let mut p = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .peekable();
    for rc in r.by_ref() {
        let pc = p.next()?;
        let same = match (rc, pc) {
            (Component::Prefix(_), Component::Prefix(_)) => {
                norm(rc).eq_ignore_ascii_case(&norm(pc))
            }
            (Component::Normal(a), Component::Normal(b)) => {
                a == b || (icase && eq_icase(&a.to_string_lossy(), &b.to_string_lossy()))
            }
            (a, b) => a == b,
        };
        if !same {
            return None;
        }
    }
    let mut out = Vec::new();
    for c in p {
        match c {
            Component::Normal(n) => out.push(n.to_str()?.to_owned()),
            Component::ParentDir => {
                out.pop()?;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Walk `root` into a [`ProjectTree`]. Unreadable subdirectories are left empty; an
/// unreadable root is an error. Symlinked directories are listed but not followed.
pub fn walk(root: &Path, opts: &WalkOptions) -> io::Result<ProjectTree> {
    let repo = opts.ignore_files.then(|| {
        Arc::new(RepoRules::discover(
            root,
            &opts.global_excludes,
            opts.case_insensitive,
            opts.dot_ignore,
        ))
    });
    walk_with_rules(root, opts, repo)
}

/// [`walk`] with explicit repository rules (`None`: no ignore rules at all, even if
/// `opts.ignore_files`).
pub fn walk_with_rules(
    root: &Path,
    opts: &WalkOptions,
    repo: Option<Arc<RepoRules>>,
) -> io::Result<ProjectTree> {
    let mut b = Builder::new(
        root.to_path_buf(),
        Arc::new(opts.clone()),
        repo,
        None,
        vec![(NO_PARENT, Refresh::Deep)],
    );
    b.next_id = 1;
    b.run().map(|(t, _)| t)
}

/// Display order: directories first, then ASCII-case-insensitive names, ties by bytes.
fn cmp_entry(a_dir: bool, a: &str, b_dir: bool, b: &str) -> std::cmp::Ordering {
    b_dir.cmp(&a_dir).then_with(|| cmp_name(a, b))
}

/// A sort key consistent with [`cmp_entry`]: directories first, then the first 7 bytes of
/// the ASCII-folded name, zero-padded (names hold no NUL, so a shorter prefix sorts first).
/// Equal keys need the full [`cmp_name`].
#[inline]
fn sort_key(kind: Kind, name: &str) -> u64 {
    let mut k = u64::from(!matches!(kind, Kind::Dir | Kind::LinkDir)) << 56;
    for (i, &c) in name.as_bytes().iter().take(7).enumerate() {
        k |= u64::from(c.to_ascii_lowercase()) << (48 - 8 * i);
    }
    k
}

/// Case-insensitive (ASCII) name order, ties broken by byte order.
fn cmp_name(a: &str, b: &str) -> std::cmp::Ordering {
    let ai = a.bytes().map(|c| c.to_ascii_lowercase());
    let bi = b.bytes().map(|c| c.to_ascii_lowercase());
    ai.cmp(bi).then_with(|| a.cmp(b))
}

const INHERITED: EntryFlags =
    EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0);

/// Builds a tree's entries in output order: new entries in `fresh`, unchanged runs of the
/// previous tree as index ranges (`pieces`), then hands both to the storage packer.
struct Builder<'a> {
    root: PathBuf,
    opts: Arc<WalkOptions>,
    repo: Option<Arc<RepoRules>>,
    old: Option<&'a ProjectTree>,
    /// Sorted old indices (`NO_PARENT` = root) to re-read.
    dirty: Vec<(u32, Refresh)>,
    next_id: u32,
    loaded: Vec<EntryId>,
    stack: Option<IgnoreStack>,
    /// Path of the current directory relative to the git top level (`repo.prefix` + ...).
    rel: String,
    /// Length of the `repo.prefix` part of `rel`.
    prefix_len: usize,
    /// Absolute path of the current directory.
    path: PathBuf,
    listings: Vec<Listing>,
    order: Vec<Vec<(u64, u32)>>,
    buf: sys::Buf,
    // Output.
    pieces: Vec<Piece>,
    fresh: Fresh,
    /// Entries emitted so far (the next entry's index).
    pos: u32,
    truncated: bool,
    /// Whether an old run was emitted (truncation then needs a full re-walk).
    used_old: bool,
    skipped: u32,
    /// Ignore files read in this build, and the directories whose files were re-read.
    new_rules: Vec<(EntryId, Arc<IgnoreFile>)>,
    relisted: Vec<EntryId>,
    root_stamp: Option<DirStamp>,
    /// Walked directories new in this tree (IDs) and gone from the old one (old indices).
    added: Vec<EntryId>,
    removed: Vec<u32>,
    unloaded_changed: bool,
}

impl<'a> Builder<'a> {
    fn new(
        root: PathBuf,
        opts: Arc<WalkOptions>,
        repo: Option<Arc<RepoRules>>,
        old: Option<&'a ProjectTree>,
        dirty: Vec<(u32, Refresh)>,
    ) -> Builder<'a> {
        let stack = repo.as_deref().map(IgnoreStack::new);
        let rel: String = repo
            .as_ref()
            .map(|r| r.prefix.trim_end_matches('/').to_owned())
            .unwrap_or_default();
        Builder {
            path: root.clone(),
            root,
            opts,
            repo,
            old,
            dirty,
            next_id: 1,
            loaded: Vec::new(),
            stack,
            prefix_len: rel.len(),
            rel,
            listings: Vec::new(),
            order: Vec::new(),
            buf: sys::Buf::new(),
            pieces: Vec::new(),
            fresh: Fresh::default(),
            pos: 0,
            truncated: false,
            used_old: false,
            skipped: 0,
            new_rules: Vec::new(),
            relisted: Vec::new(),
            root_stamp: None,
            added: Vec::new(),
            removed: Vec::new(),
            unloaded_changed: false,
        }
    }

    /// The tree, and whether it was truncated while sharing old runs.
    fn run(mut self) -> io::Result<(ProjectTree, bool)> {
        let root_dirty = self.dirty_mode(NO_PARENT);
        match (self.old, root_dirty) {
            (Some(old), None) => {
                self.root_stamp = old.root_stamp;
                let saved = self.push_old_rules(old, EntryId::ROOT);
                self.copy_children(old, NO_PARENT, EntryId::ROOT, 0);
                self.pop_rules(saved);
            }
            (old, mode) => {
                let h = sys::open(&self.path)?;
                let old_dir = old.map(|_| NO_PARENT);
                self.relist(
                    &h,
                    None,
                    EntryId::ROOT,
                    0,
                    old_dir,
                    mode.unwrap_or(Refresh::Deep),
                    EntryFlags::default(),
                )?;
            }
        }
        let truncated_with_old = self.truncated && self.used_old;
        let mut t = ProjectTree::default();
        t.root = self.root;
        t.next_id = self.next_id;
        t.repo = self.repo;
        t.opts = self.opts;
        t.loaded = self.loaded;
        t.truncated = self.truncated;
        t.skipped = self.skipped;
        t.root_stamp = self.root_stamp;
        t.install(self.old, &self.pieces, &mut self.fresh);
        // Rules: the old tree's, except for re-read directories and directories gone, plus
        // the files read now.
        let mut rules: Vec<(EntryId, Arc<IgnoreFile>)> = Vec::new();
        if let Some(old) = self.old {
            self.relisted.sort_unstable();
            rules.extend(
                old.rules
                    .iter()
                    .filter(|(id, _)| {
                        self.relisted.binary_search(id).is_err()
                            && (*id == EntryId::ROOT || t.index_of(*id).is_some())
                    })
                    .cloned(),
            );
        }
        rules.append(&mut self.new_rules);
        rules.sort_by_key(|r| r.0);
        t.rules = rules;
        if let Some(old) = self.old {
            let mut added: Vec<PathBuf> = self
                .added
                .iter()
                .filter_map(|id| t.index_of(*id))
                .map(|ix| t.path(ix))
                .collect();
            added.sort();
            added.dedup();
            let mut removed: Vec<PathBuf> = self.removed.iter().map(|&ix| old.path(ix)).collect();
            removed.sort();
            removed.dedup();
            // A directory re-listed deeply may be both (gone, then walked again).
            removed.retain(|p| added.binary_search(p).is_err());
            t.delta = TreeDelta {
                incremental: true,
                added_dirs: added,
                removed_dirs: removed,
                unloaded_changed: self.unloaded_changed,
            };
        }
        Ok((t, truncated_with_old))
    }

    fn dirty_mode(&self, old_ix: u32) -> Option<Refresh> {
        self.dirty
            .binary_search_by_key(&old_ix, |d| d.0)
            .ok()
            .map(|i| self.dirty[i].1)
    }

    /// Whether a dirty directory lies strictly inside old entry `ix`'s subtree (`..end`).
    fn dirty_inside(&self, ix: u32, end: u32) -> bool {
        let k = self.dirty.partition_point(|d| d.0 <= ix);
        k < self.dirty.len() && self.dirty[k].0 < end
    }

    /// Pushes the old tree's ignore files of directory `id` onto the matching stack.
    fn push_old_rules(&mut self, old: &ProjectTree, id: EntryId) -> usize {
        let Some(stack) = &mut self.stack else {
            return 0;
        };
        let saved = stack.levels.len();
        let start = old.rules.partition_point(|r| r.0 < id);
        for (rid, f) in &old.rules[start..] {
            if *rid != id {
                break;
            }
            stack.levels.push(f.clone());
        }
        saved
    }

    fn pop_rules(&mut self, saved: usize) {
        if let Some(s) = &mut self.stack {
            s.levels.truncate(saved);
        }
    }

    /// Where the root-relative path of the current directory starts in `rel` (past the
    /// prefix and its `/`).
    fn tree_rel_start(&self) -> usize {
        if self.prefix_len == 0 {
            0
        } else {
            (self.prefix_len + 1).min(self.rel.len())
        }
    }

    /// Emits a new entry; returns its index and its position in `fresh`.
    fn push_entry(
        &mut self,
        name: &str,
        parent: EntryId,
        id: EntryId,
        depth: u16,
        is_dir: bool,
        flags: EntryFlags,
    ) -> Option<(u32, usize)> {
        if self.pos as usize >= self.opts.max_entries {
            self.truncated = true;
            return None;
        }
        let ix = self.pos;
        self.pos += 1;
        let fi = self.fresh.len();
        let node = Node {
            name_start: 0,
            parent,
            len: 1,
            id,
            name_len: name.len() as u16,
            depth,
            is_dir,
            flags,
        };
        self.fresh
            .push(node, name, &self.rel[self.tree_rel_start()..]);
        match self.pieces.last_mut() {
            Some(Piece::Fresh(_, end)) if *end as usize == fi => *end += 1,
            _ => self.pieces.push(Piece::Fresh(fi as u32, fi as u32 + 1)),
        }
        Some((ix, fi))
    }

    /// Emits the old tree's entries `a..b` unchanged; false (and truncated) when they do
    /// not fit `max_entries`.
    fn push_old(&mut self, a: u32, b: u32) -> bool {
        if a >= b {
            return true;
        }
        self.used_old = true;
        if self.pos as usize + (b - a) as usize > self.opts.max_entries {
            self.truncated = true;
            return false;
        }
        self.pos += b - a;
        match self.pieces.last_mut() {
            Some(Piece::Old(_, end)) if *end == a => *end = b,
            _ => self.pieces.push(Piece::Old(a, b)),
        }
        true
    }

    /// Carries old directory `m`'s stamp to its new entry `fi` (not re-listed).
    fn keep_stamp(&mut self, old: &ProjectTree, m: u32, fi: usize) {
        if let Some(st) = old.dir_stamp(m) {
            self.fresh.set_stamp(fi, st);
        }
    }

    /// Sets a new directory entry's subtree length once its contents are emitted.
    fn close_dir(&mut self, ix: u32, fi: usize) {
        self.fresh.node_mut(fi).len = self.pos - ix;
    }

    /// Records that the old directory `ix` (with its walked subdirectories) is gone or no
    /// longer walked.
    fn gone(&mut self, old: &ProjectTree, ix: u32) {
        let e = old.entry(ix);
        if !e.is_dir {
            return;
        }
        for i in ix..e.subtree_end {
            let d = old.entry(i);
            if d.is_dir {
                if d.flags.contains(EntryFlags::UNLOADED) {
                    self.unloaded_changed = true;
                } else {
                    self.removed.push(i);
                }
            }
        }
    }

    fn enter(&mut self, name: &str) -> usize {
        let len = self.rel.len();
        if !self.rel.is_empty() {
            self.rel.push('/');
        }
        self.rel.push_str(name);
        self.path.push(name);
        len
    }

    fn leave(&mut self, rel_len: usize) {
        self.rel.truncate(rel_len);
        self.path.pop();
    }

    /// Emits `old_dir`'s children (old index; `NO_PARENT` = root) as children of `dir_id`:
    /// runs without dirty directories as shared old ranges, dirty directories re-read, and
    /// directories with dirty ones inside entered.
    fn copy_children(&mut self, old: &'a ProjectTree, old_dir: u32, dir_id: EntryId, depth: u16) {
        let (parent_flags, mut c, end) = if old_dir == NO_PARENT {
            (EntryFlags::default(), 0, old.len() as u32)
        } else {
            let e = old.entry(old_dir);
            (e.flags, old_dir + 1, e.subtree_end)
        };
        while c < end {
            // The next dirty directory in here, and the child holding it: everything
            // before that child is one shared run.
            let k = self.dirty.partition_point(|d| d.0 < c);
            let Some(d) = self.dirty.get(k).map(|d| d.0).filter(|&d| d < end) else {
                self.push_old(c, end);
                return;
            };
            let mut child = d;
            loop {
                let p = old.parent(child);
                if p == old_dir {
                    break;
                }
                child = p;
            }
            if !self.push_old(c, child) {
                return;
            }
            c = child;
            let e = old.entry(c);
            let next = e.subtree_end;
            let dirty = self.dirty_mode(c);
            let name = old.name(c);
            let Some((ix, fi)) = self.push_entry(name, dir_id, e.id, depth, true, e.flags) else {
                return;
            };
            let rel_len = self.enter(name);
            match dirty {
                Some(mode) => {
                    let was_unloaded = e.flags.contains(EntryFlags::UNLOADED);
                    self.fresh.node_mut(fi).flags = EntryFlags(e.flags.0 & !EntryFlags::UNLOADED.0);
                    let opened = if e.flags.contains(EntryFlags::SYMLINK) {
                        // Linked folders are walked only once loaded (`descend` below).
                        sys::open_follow(&self.path)
                    } else {
                        sys::open(&self.path)
                    };
                    match opened {
                        Ok(h) => {
                            let inherit = EntryFlags(e.flags.0 & INHERITED.0);
                            if self.descend(
                                e.id,
                                depth,
                                name,
                                EntryFlags(e.flags.0 & !parent_flags.0),
                            ) {
                                if was_unloaded {
                                    self.added.push(e.id);
                                    self.unloaded_changed = true;
                                }
                                let _ = self.relist(
                                    &h,
                                    Some(fi),
                                    e.id,
                                    depth + 1,
                                    Some(c),
                                    mode,
                                    inherit,
                                );
                            } else {
                                self.fresh.node_mut(fi).flags = e.flags.with(EntryFlags::UNLOADED);
                                if !was_unloaded {
                                    self.gone(old, c);
                                    self.unloaded_changed = true;
                                }
                            }
                        }
                        Err(_) => self.gone(old, c),
                    }
                }
                None => {
                    self.keep_stamp(old, c, fi);
                    let saved = self.push_old_rules(old, e.id);
                    self.copy_children(old, c, e.id, depth + 1);
                    self.pop_rules(saved);
                }
            }
            self.leave(rel_len);
            self.close_dir(ix, fi);
            if self.truncated {
                return;
            }
            c = next;
        }
    }

    /// Whether a directory entry is walked: lazy kinds only when loaded on request.
    /// `own` are the entry's flags not inherited from its parent: inside a loaded `deps/`,
    /// subdirectories are walked although they carry `DEPENDENCY`.
    fn descend(&self, id: EntryId, depth: u16, name: &str, own: EntryFlags) -> bool {
        let flags = own;
        let lazy = flags.intersects(EntryFlags(
            EntryFlags::IGNORED.0
                | EntryFlags::DEPENDENCY.0
                | EntryFlags::BUILD.0
                | EntryFlags::SYMLINK.0,
        )) || self.opts.lazy_dirs.iter().any(|l| l == name)
            || depth + 1 > self.opts.max_depth;
        !lazy || self.loaded.binary_search(&id).is_ok()
    }

    /// Lists the directory open in `h` (at `self.path`) into children of `dir_id`.
    /// `old_dir` is the same directory in the old tree, for ID matching and (shallow) for
    /// keeping subtrees.
    #[allow(clippy::too_many_arguments)]
    fn relist(
        &mut self,
        h: &sys::DirHandle,
        dir_fi: Option<usize>,
        dir_id: EntryId,
        depth: u16,
        old_dir: Option<u32>,
        mode: Refresh,
        inherit: EntryFlags,
    ) -> io::Result<()> {
        let old = self.old;
        let old_children: Vec<u32> = match (old, old_dir) {
            (Some(o), Some(d)) => o.children(d).collect(),
            _ => Vec::new(),
        };
        self.relisted.push(dir_id);
        if self.opts.dir_stamps {
            // Before the listing: a change after this stat changes the stamp.
            match (sys::stamp(h), dir_fi) {
                (Some(st), Some(fi)) => self.fresh.set_stamp(fi, st),
                (st, None) => self.root_stamp = st,
                (None, Some(_)) => {}
            }
        }
        let mut listing = self.listings.pop().unwrap_or_default();
        let mut order = self.order.pop().unwrap_or_default();
        let r = sys::list(h, &self.path, &mut self.buf, &mut listing);
        if r.is_err() {
            self.listings.push(listing);
            self.order.push(order);
            if let Some(o) = old {
                for &oc in &old_children {
                    self.gone(o, oc);
                }
            }
            return r;
        }
        self.skipped += listing.skipped;
        // Ignore files of this directory.
        let saved = self.stack.as_ref().map_or(0, |s| s.levels.len());
        if self.stack.is_some() {
            let names: &[&str] = if self.opts.dot_ignore {
                &[".gitignore", ".ignore"]
            } else {
                &[".gitignore"]
            };
            for fname in names {
                let present = (0..listing.items.len())
                    .any(|i| listing.name(i) == *fname && listing.items[i].2 == Kind::File);
                if !present {
                    continue;
                }
                let mut base = self.rel.clone();
                if !base.is_empty() {
                    base.push('/');
                }
                if let Some(mut f) = IgnoreFile::read(&base, &self.path.join(fname)) {
                    f.dot_ignore = *fname == ".ignore";
                    let f = Arc::new(f);
                    if let Some(s) = &mut self.stack {
                        s.levels.push(f.clone());
                    }
                    self.new_rules.push((dir_id, f));
                }
            }
        }
        order.clear();
        order.extend(
            (0..listing.items.len())
                .map(|i| (sort_key(listing.items[i].2, listing.name(i)), i as u32)),
        );
        {
            let l = &listing;
            // The key orders by kind and the first 7 folded bytes; only ties compare names.
            order.sort_unstable_by(|&(ka, a), &(kb, b)| {
                ka.cmp(&kb)
                    .then_with(|| cmp_name(l.name(a as usize), l.name(b as usize)))
            });
        }
        let mut oi = 0usize;
        for &(_, item) in order.iter() {
            let (_, _, kind) = listing.items[item as usize];
            let name = listing.name(item as usize);
            let is_dir = matches!(kind, Kind::Dir | Kind::LinkDir);
            if is_dir && self.opts.skip_dirs.iter().any(|s| s == name) {
                continue;
            }
            let mut flags = inherit;
            if matches!(kind, Kind::LinkDir | Kind::LinkFile) {
                flags = flags.with(EntryFlags::SYMLINK);
            }
            if depth == 0 && is_dir {
                if self.opts.deps_dir.as_deref() == Some(name) {
                    flags = flags.with(EntryFlags::DEPENDENCY);
                } else if self.opts.build_dir.as_deref() == Some(name) {
                    flags = flags.with(EntryFlags::BUILD);
                }
            }
            // Inside an ignored directory everything is ignored: gitignore(5), "It is not
            // possible to re-include a file if a parent directory of that file is excluded."
            if !flags.contains(EntryFlags::IGNORED)
                && let Some(stack) = &self.stack
            {
                let len = self.rel.len();
                if !self.rel.is_empty() {
                    self.rel.push('/');
                }
                let name_start = self.rel.len();
                self.rel.push_str(name);
                if stack.is_ignored(self.rel.as_bytes(), name_start, is_dir) {
                    flags = flags.with(EntryFlags::IGNORED);
                }
                self.rel.truncate(len);
            }
            if flags.contains(EntryFlags::IGNORED)
                && !self.opts.show_ignored
                && !flags.intersects(EntryFlags(EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0))
                && !inherit.contains(EntryFlags::IGNORED)
            {
                continue;
            }
            // Match with the old child of the same kind and name (same order on both sides).
            let mut matched = None;
            if let Some(o) = old {
                while oi < old_children.len() {
                    let oc = old_children[oi];
                    let oe = o.entry(oc);
                    match cmp_entry(oe.is_dir, o.name(oc), is_dir, name) {
                        std::cmp::Ordering::Less => {
                            self.gone(o, oc);
                            oi += 1;
                        }
                        std::cmp::Ordering::Equal => {
                            matched = Some((oc, oe));
                            oi += 1;
                            break;
                        }
                        std::cmp::Ordering::Greater => break,
                    }
                }
            }
            let id = match matched {
                Some((_, oe)) => oe.id,
                None => {
                    let id = EntryId(self.next_id);
                    self.next_id += 1;
                    id
                }
            };
            let Some((ix, fi)) = self.push_entry(name, dir_id, id, depth, is_dir, flags) else {
                break;
            };
            if !is_dir {
                continue;
            }
            let old_unloaded = matched.map(|(_, oe)| oe.flags.contains(EntryFlags::UNLOADED));
            if !self.descend(id, depth, name, EntryFlags(flags.0 & !inherit.0)) {
                self.fresh.node_mut(fi).flags = flags.with(EntryFlags::UNLOADED);
                match (old, matched) {
                    (Some(o), Some((m, _))) if old_unloaded == Some(false) => {
                        self.gone(o, m);
                        self.unloaded_changed = true;
                    }
                    (_, None) => self.unloaded_changed = true,
                    _ => {}
                }
                continue;
            }
            if old.is_some() && old_unloaded != Some(false) {
                // Walked now, not before (new, or loaded on request).
                self.added.push(id);
                if old_unloaded == Some(true) {
                    self.unloaded_changed = true;
                }
            }
            let rel_len = self.enter(name);
            // A linked folder is walked only once loaded on request (`descend`).
            let follow = flags.contains(EntryFlags::SYMLINK);
            let inherit_child = EntryFlags(flags.0 & INHERITED.0);
            let keep = matches!((old, matched), (Some(_), Some((_, oe))) if mode == Refresh::Shallow
                && !oe.flags.contains(EntryFlags::UNLOADED)
                && oe.flags == flags);
            if keep {
                let (o, (m, oe)) = (
                    old.unwrap_or_else(|| unreachable!()),
                    matched.unwrap_or_else(|| unreachable!()),
                );
                match self.dirty_mode(m) {
                    Some(child_mode) => {
                        if let Ok(ch) = sys::open_child(h, &self.path_parent(), name, follow) {
                            let _ = self.relist(
                                &ch,
                                Some(fi),
                                id,
                                depth + 1,
                                Some(m),
                                child_mode,
                                inherit_child,
                            );
                        } else {
                            self.gone(o, m);
                        }
                    }
                    None if self.dirty_inside(m, oe.subtree_end) => {
                        self.keep_stamp(o, m, fi);
                        let saved = self.push_old_rules(o, id);
                        self.copy_children(o, m, id, depth + 1);
                        self.pop_rules(saved);
                    }
                    None => {
                        self.keep_stamp(o, m, fi);
                        self.push_old(m + 1, oe.subtree_end);
                    }
                }
            } else if let Ok(ch) = sys::open_child(h, &self.path_parent(), name, follow) {
                let _ = self.relist(
                    &ch,
                    Some(fi),
                    id,
                    depth + 1,
                    matched.map(|(m, _)| m),
                    Refresh::Deep,
                    inherit_child,
                );
            } else if let (Some(o), Some((m, _))) = (old, matched) {
                self.gone(o, m);
            }
            self.leave(rel_len);
            self.close_dir(ix, fi);
            if self.truncated {
                break;
            }
        }
        if let Some(o) = old {
            for &oc in &old_children[oi.min(old_children.len())..] {
                self.gone(o, oc);
            }
        }
        if let Some(s) = &mut self.stack {
            s.levels.truncate(saved);
        }
        self.listings.push(listing);
        self.order.push(order);
        Ok(())
    }

    /// The directory being listed (`self.path` minus the child just entered).
    fn path_parent(&self) -> PathBuf {
        self.path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;

    #[test]
    fn sort_key_agrees_with_display_order() {
        let names = [
            "a",
            "A",
            "ab",
            "aB",
            "abcdefg",
            "abcdefgh",
            "abcdefgH",
            "ABCDEFGZ",
            "abcdefg_",
            "_a",
            "Z",
            "z",
            "zz",
            "\u{e9}t\u{e9}",
            "\u{c9}t\u{e9}",
            "mix.exs",
            "mix.lock",
            "Mix.exs",
            "1",
        ];
        for a in names {
            for b in names {
                for (ka, kb) in [
                    (Kind::Dir, Kind::File),
                    (Kind::File, Kind::File),
                    (Kind::LinkDir, Kind::Dir),
                ] {
                    let da = matches!(ka, Kind::Dir | Kind::LinkDir);
                    let db = matches!(kb, Kind::Dir | Kind::LinkDir);
                    let want = cmp_entry(da, a, db, b);
                    let got = sort_key(ka, a)
                        .cmp(&sort_key(kb, b))
                        .then_with(|| cmp_name(a, b));
                    assert_eq!(got, want, "{a:?}/{ka:?} vs {b:?}/{kb:?}");
                }
            }
        }
    }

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
            ".git/HEAD",
        ] {
            let path = d.path().join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        d
    }

    fn opts() -> WalkOptions {
        WalkOptions {
            global_excludes: GlobalExcludes::None,
            case_insensitive: Some(false),
            ..WalkOptions::default()
        }
    }

    fn names(t: &ProjectTree) -> Vec<(u16, String)> {
        (0..t.len() as u32)
            .map(|i| (t.entry(i).depth, t.name(i).to_owned()))
            .collect()
    }

    #[test]
    fn walks_preorder_dirs_first_and_stubs() {
        let d = fixture();
        let t = walk(d.path(), &opts()).unwrap();
        let n: Vec<_> = names(&t).into_iter().collect();
        let want: Vec<(u16, String)> = [
            (0, "_build"),
            (0, "deps"),
            (0, "lib"),
            (1, "b"),
            (2, "c.ex"),
            (1, "a.ex"),
            (1, "B.ex"),
            (0, "mix.exs"),
            (0, "README.md"),
        ]
        .iter()
        .map(|(d, s)| (*d, (*s).to_owned()))
        .collect();
        assert_eq!(n, want);
        let paths: Vec<_> = t.file_rel_paths().collect();
        assert_eq!(
            paths,
            ["lib/b/c.ex", "lib/a.ex", "lib/B.ex", "mix.exs", "README.md"]
        );
        assert!(t.entry(0).flags.contains(EntryFlags::BUILD));
        assert!(t.entry(0).flags.contains(EntryFlags::UNLOADED));
        assert!(t.entry(1).flags.contains(EntryFlags::DEPENDENCY));
        assert_eq!(t.entry(2).subtree_end, 7);
        assert_eq!(t.path(4), d.path().join("lib").join("b").join("c.ex"));
        assert_eq!(t.find(&d.path().join("lib/b/c.ex")), Some(4));
        assert_eq!(t.find(&d.path().join("lib/zz.ex")), None);
        assert_eq!(t.file_number(4), Some(0));
        assert_eq!(t.rel_path(4), "lib/b/c.ex");
        assert!(!t.truncated());
        // Load deps on request.
        let deps = t.entry(1).id;
        let t2 = t.load_subtree(deps).unwrap();
        let ix = t2.find(&d.path().join("deps/d/mix.exs")).unwrap();
        assert!(t2.entry(ix).flags.contains(EntryFlags::DEPENDENCY));
        assert_eq!(
            t2.file_count(),
            5,
            "dependency files are not ordinary files"
        );
        // Refresh keeps it loaded and keeps IDs.
        let t3 = t2
            .refresh(&[DirtyDir {
                dir: EntryId::ROOT,
                mode: Refresh::Deep,
            }])
            .unwrap();
        assert_eq!(
            t3.find(&d.path().join("deps/d/mix.exs"))
                .map(|i| t3.entry(i).id),
            Some(t2.entry(ix).id)
        );
        let t4 = t3.unload_subtree(deps).unwrap();
        assert_eq!(t4.len(), t.len());
    }

    #[test]
    fn truncates() {
        let d = fixture();
        let t = walk(
            d.path(),
            &WalkOptions {
                max_entries: 3,
                ..opts()
            },
        )
        .unwrap();
        assert_eq!(t.len(), 3);
        assert!(t.truncated());
    }

    #[test]
    fn gitignore_flags_and_drop() {
        let d = fixture();
        fs::write(
            d.path().join(".gitignore"),
            "/_build/\n/deps/\n*.md\nlib/b/\n",
        )
        .unwrap();
        let t = walk(d.path(), &opts()).unwrap();
        let readme = t.find(&d.path().join("README.md")).unwrap();
        assert!(t.entry(readme).flags.contains(EntryFlags::IGNORED));
        let b = t.find(&d.path().join("lib/b")).unwrap();
        assert!(
            t.entry(b)
                .flags
                .contains(EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::UNLOADED.0))
        );
        assert_eq!(
            t.file_rel_paths().collect::<Vec<_>>(),
            ["lib/a.ex", "lib/B.ex", ".gitignore", "mix.exs"]
        );
        let t = walk(
            d.path(),
            &WalkOptions {
                show_ignored: false,
                ..opts()
            },
        )
        .unwrap();
        assert!(t.find(&d.path().join("README.md")).is_none());
        assert!(
            t.find(&d.path().join("deps")).is_some(),
            "deps stays visible, flagged"
        );
    }

    #[test]
    fn incremental_refresh_keeps_ids() {
        let d = fixture();
        let t = walk(d.path(), &opts()).unwrap();
        let lib = t.find(&d.path().join("lib")).unwrap();
        let a = t.entry(t.find(&d.path().join("lib/a.ex")).unwrap()).id;
        let c = t.entry(t.find(&d.path().join("lib/b/c.ex")).unwrap()).id;
        fs::write(d.path().join("lib/new.ex"), "x").unwrap();
        fs::remove_file(d.path().join("lib/B.ex")).unwrap();
        fs::create_dir_all(d.path().join("lib/z/y")).unwrap();
        fs::write(d.path().join("lib/z/y/w.ex"), "x").unwrap();
        let dirty = t.dirty_for(&d.path().join("lib/new.ex")).unwrap();
        assert_eq!(
            dirty,
            DirtyDir {
                dir: t.entry(lib).id,
                mode: Refresh::Shallow
            }
        );
        let t2 = t.refresh(&[dirty]).unwrap();
        assert_eq!(
            t2.file_rel_paths().collect::<Vec<_>>(),
            [
                "lib/b/c.ex",
                "lib/z/y/w.ex",
                "lib/a.ex",
                "lib/new.ex",
                "mix.exs",
                "README.md"
            ]
        );
        assert_eq!(t2.entry(t2.index_of(a).unwrap()).id, a);
        assert_eq!(
            t2.path(t2.index_of(c).unwrap()),
            d.path().join("lib/b/c.ex")
        );
        // Every structural invariant holds.
        check_invariants(&t2);
        // Deep refresh of root equals a fresh walk (modulo IDs).
        let fresh = walk(d.path(), &opts()).unwrap();
        let deep = t2
            .refresh(&[DirtyDir {
                dir: EntryId::ROOT,
                mode: Refresh::Deep,
            }])
            .unwrap();
        assert_eq!(names(&fresh), names(&deep));
        assert_eq!(deep.index_of(a), t2.index_of(a));
        // A .gitignore change refreshes deeply.
        assert_eq!(
            t2.dirty_for(&d.path().join(".gitignore")).unwrap().mode,
            Refresh::Deep
        );
        // Paths inside unloaded or skipped dirs are not ours.
        assert_eq!(t2.dirty_for(&d.path().join("_build/dev/x")), None);
        assert_eq!(t2.dirty_for(&d.path().join(".git/index")), None);
        assert_eq!(
            t2.dirty_for(&d.path().join("x.ex")).unwrap().dir,
            EntryId::ROOT
        );
    }

    pub(crate) fn check_invariants(t: &ProjectTree) {
        let all: Vec<(u32, Entry)> = t.iter().collect();
        assert_eq!(all.len(), t.len());
        let mut files = 0;
        for (i, e) in &all {
            let i = *i as usize;
            assert_eq!(t.entry(i as u32), *e);
            assert!(e.subtree_end as usize > i && e.subtree_end as usize <= t.len());
            if !e.is_dir {
                assert_eq!(e.subtree_end as usize, i + 1);
            }
            let parent = t.parent(i as u32);
            if parent != NO_PARENT {
                let p = t.entry(parent);
                assert!(p.is_dir && (parent as usize) < i && p.subtree_end >= e.subtree_end);
                assert_eq!(p.depth + 1, e.depth);
            } else {
                assert_eq!(e.depth, 0);
            }
            assert_eq!(t.index_of(e.id), Some(i as u32));
            if !e.is_dir && !e.flags.intersects(crate::tree::EXCLUDED) {
                assert_eq!(t.file_entry(files), i as u32);
                assert_eq!(t.file_number(i as u32), Some(files));
                assert_eq!(t.file_rel_path(files), t.rel_path(i as u32));
                files += 1;
            } else {
                assert_eq!(t.file_number(i as u32), None);
            }
        }
        assert_eq!(files, t.file_count());
        assert_eq!(t.file_rel_paths().count(), files);
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn shape(t: &ProjectTree) -> Vec<(u16, String, bool, u8)> {
        t.iter()
            .map(|(i, e)| (e.depth, t.name(i).to_owned(), e.is_dir, e.flags.0))
            .collect()
    }

    fn walked_dirs(t: &ProjectTree) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = t.loaded_dirs().skip(1).collect();
        v.sort();
        v
    }

    /// Random creates, deletes and ignore-file edits across a tree of several chunks:
    /// every refresh equals a fresh walk, keeps the IDs of surviving paths, shares the
    /// chunks it did not touch, and reports the walked directories that changed.
    #[test]
    fn randomized_refreshes_match_fresh_walks() {
        for seed in 1..=5u64 {
            let d = TempDir::new();
            let root = d.path();
            let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
            let mut dirs: Vec<PathBuf> = vec![PathBuf::new()];
            for i in 0..250 {
                let p = dirs[rng.below(dirs.len())].join(["d", &i.to_string()].concat());
                fs::create_dir_all(root.join(&p)).unwrap();
                dirs.push(p);
            }
            let mut files: Vec<PathBuf> = Vec::new();
            for i in 0..2200 {
                let ext = if i % 17 == 0 { ".log" } else { ".ex" };
                let p = dirs[rng.below(dirs.len())].join(["f", &i.to_string(), ext].concat());
                fs::write(root.join(&p), "x").unwrap();
                files.push(p);
            }
            fs::write(root.join(".gitignore"), "*.log\n").unwrap();
            fs::create_dir_all(root.join("deps/a/lib")).unwrap();
            fs::write(root.join("deps/a/lib/x.ex"), "x").unwrap();
            let mut t = walk(root, &opts()).unwrap();
            check_invariants(&t);
            assert!(t.chunk_count() >= 4, "{} chunks", t.chunk_count());
            let mut n = 10_000;
            for step in 0..60 {
                let mut touched: Vec<PathBuf> = Vec::new();
                for _ in 0..1 + rng.below(3) {
                    n += 1;
                    match rng.below(10) {
                        0..=3 => {
                            let p = dirs[rng.below(dirs.len())]
                                .join(["n", &n.to_string(), ".ex"].concat());
                            fs::write(root.join(&p), "x").unwrap();
                            touched.push(root.join(&p));
                            files.push(p);
                        }
                        4..=6 if !files.is_empty() => {
                            let p = files.swap_remove(rng.below(files.len()));
                            if fs::remove_file(root.join(&p)).is_ok() {
                                touched.push(root.join(&p));
                            }
                        }
                        7 => {
                            let base =
                                dirs[rng.below(dirs.len())].join(["m", &n.to_string()].concat());
                            for k in 0..1 + rng.below(40) {
                                let p = base
                                    .join(["s", &(k % 3).to_string()].concat())
                                    .join(["g", &k.to_string(), ".ex"].concat());
                                fs::create_dir_all(root.join(p.parent().unwrap())).unwrap();
                                fs::write(root.join(&p), "x").unwrap();
                                files.push(p);
                            }
                            touched.push(root.join(&base));
                            dirs.push(base);
                        }
                        8 if dirs.len() > 2 => {
                            let k = 1 + rng.below(dirs.len() - 1);
                            let p = dirs[k].clone();
                            if fs::remove_dir_all(root.join(&p)).is_ok() {
                                touched.push(root.join(&p));
                            }
                            dirs.retain(|x| !x.starts_with(&p));
                            files.retain(|x| !x.starts_with(&p));
                        }
                        _ => {
                            let dir = dirs[rng.below(dirs.len())].clone();
                            let pat = ["f", &rng.below(10).to_string(), "*\n"].concat();
                            fs::write(root.join(&dir).join(".gitignore"), pat).unwrap();
                            touched.push(root.join(&dir).join(".gitignore"));
                        }
                    }
                }
                let mut dirty: Vec<DirtyDir> =
                    touched.iter().filter_map(|p| t.dirty_for(p)).collect();
                if step % 15 == 7 {
                    dirty.push(DirtyDir {
                        dir: t.entry(t.find(&root.join("deps")).unwrap()).id,
                        mode: Refresh::Deep,
                    });
                }
                let next = if step % 20 == 10 {
                    t.load_subtree(t.entry(t.find(&root.join("deps")).unwrap()).id)
                        .unwrap()
                        .refresh(&dirty)
                        .unwrap()
                } else if step % 20 == 19 {
                    t.unload_subtree(t.entry(t.find(&root.join("deps")).unwrap()).id)
                        .unwrap()
                        .refresh(&dirty)
                        .unwrap()
                } else {
                    t.refresh(&dirty).unwrap()
                };
                check_invariants(&next);
                // Same as a fresh walk (with the same lazy directories loaded).
                let mut fresh = walk(root, &opts()).unwrap();
                if next.loaded.iter().any(|_| true) {
                    let deps = fresh.entry(fresh.find(&root.join("deps")).unwrap()).id;
                    fresh = fresh.load_subtree(deps).unwrap();
                }
                assert_eq!(shape(&next), shape(&fresh), "seed {seed} step {step}");
                assert_eq!(
                    next.file_rel_paths().collect::<Vec<_>>(),
                    fresh.file_rel_paths().collect::<Vec<_>>()
                );
                // IDs of surviving paths are kept.
                for (i, e) in next.iter() {
                    let rel = next.rel_path(i);
                    if let Some(o) = t.find_rel(&rel) {
                        assert_eq!(t.entry(o).id, e.id, "{rel}");
                    }
                }
                // Gone IDs resolve to nothing.
                for (_, e) in t.iter() {
                    if let Some(ix) = next.index_of(e.id) {
                        assert_eq!(next.entry(ix).id, e.id);
                    }
                }
                // The delta matches the walked directories (single refreshes only).
                if step % 20 != 10 && step % 20 != 19 {
                    let delta = next.delta();
                    assert!(delta.incremental);
                    let mut expect = walked_dirs(&t);
                    expect.retain(|p| delta.removed_dirs.binary_search(p).is_err());
                    expect.extend(delta.added_dirs.iter().cloned());
                    expect.sort();
                    expect.dedup();
                    assert_eq!(
                        expect,
                        walked_dirs(&next),
                        "seed {seed} step {step} {delta:?}"
                    );
                    // Small changes share most chunks.
                    let root_dirty = dirty
                        .iter()
                        .any(|d| d.dir == EntryId::ROOT && d.mode == Refresh::Deep);
                    if !root_dirty && dirty.len() <= 3 {
                        assert!(
                            next.shared_chunks(&t) + 8 >= next.chunk_count(),
                            "{} of {} shared",
                            next.shared_chunks(&t),
                            next.chunk_count()
                        );
                    }
                }
                assert_eq!(
                    next.same_content(&t),
                    shape(&next) == shape(&t) && {
                        next.iter().zip(t.iter()).all(|(a, b)| a.1.id == b.1.id)
                    }
                );
                t = next;
            }
        }
    }

    #[test]
    fn truncated_refresh_rewalks() {
        let d = fixture();
        let o = WalkOptions {
            max_entries: 6,
            ..opts()
        };
        let t = walk(d.path(), &o).unwrap();
        assert!(t.truncated());
        fs::write(d.path().join("lib/zz.ex"), "x").unwrap();
        let lib = t.entry(t.find(&d.path().join("lib")).unwrap()).id;
        let n = t
            .refresh(&[DirtyDir {
                dir: lib,
                mode: Refresh::Shallow,
            }])
            .unwrap();
        assert!(n.truncated());
        assert_eq!(n.len(), 6);
        check_invariants(&n);
        assert_eq!(shape(&n), shape(&walk(d.path(), &o).unwrap()));
    }

    #[test]
    fn rel_components_cases() {
        let r = Path::new("/a/b");
        assert_eq!(
            rel_components(r, Path::new("/a/b/c/d"), false),
            Some(vec!["c".into(), "d".into()])
        );
        assert_eq!(rel_components(r, Path::new("/a/B/c"), false), None);
        assert_eq!(
            rel_components(r, Path::new("/a/B/c"), true),
            Some(vec!["c".into()])
        );
        assert_eq!(
            rel_components(r, Path::new("/a/b/x/../c"), false),
            Some(vec!["c".into()])
        );
        assert_eq!(rel_components(r, Path::new("/z"), false), None);
    }

    #[cfg(windows)]
    #[test]
    #[allow(clippy::disallowed_macros)] // HOT-OK: test only (builds long verbatim paths)
    fn windows_paths() {
        let r = Path::new(r"C:\Proj");
        assert_eq!(
            rel_components(r, Path::new(r"\\?\c:\proj\Lib\a.ex"), true),
            Some(vec!["Lib".into(), "a.ex".into()])
        );
        assert_eq!(
            rel_components(r, Path::new(r"c:/proj/lib"), true),
            Some(vec!["lib".into()])
        );
        // A walk below a verbatim root with a path longer than MAX_PATH.
        let d = TempDir::new();
        let mut deep = PathBuf::from(format!(r"\\?\{}", d.path().display()));
        for i in 0..30 {
            deep.push(format!("directory-name-{i:02}"));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("Datei mit Ümlaut.ex"), "x").unwrap();
        let root = PathBuf::from(format!(r"\\?\{}", d.path().display()));
        let t = walk(&root, &opts()).unwrap();
        assert_eq!(t.file_count(), 1);
        let f = t.file_entry(0);
        assert!(t.path(f).as_os_str().len() > 260);
        assert_eq!(t.find(&t.path(f)), Some(f));
        // Case-insensitive find.
        let upper = PathBuf::from(t.path(f).to_string_lossy().to_uppercase());
        assert!(t.find(&upper).is_some());
    }
}
