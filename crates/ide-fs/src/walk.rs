//! Project walk into a flat pre-order arena with stable entry IDs and incremental refresh
//! (ADR 0140, 0141; speed of light in docs/perf/b-03-walk.md).
//!
//! Layout (tickets.md §3.4 defaults): one `Vec<Entry>` in pre-order, names stored once in a
//! string arena, parents as `u32` indices, `subtree_end` so a collapsed folder is skipped in
//! O(1), and an [`EntryId`] per path that survives refreshes (the UI keys expansion and
//! selection by it). A virtualized tree derives its visible rows without allocating per node.
//!
//! A [`ProjectTree`] is immutable: [`ProjectTree::refresh`] builds the next tree from this one
//! by copying unchanged subtrees and re-listing only the directories named dirty. That makes
//! snapshots cheap to publish (`Arc<ProjectTree>`) and keeps every update O(entries) memory
//! work plus the I/O of the dirty directories.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use crate::ignore::{GlobalExcludes, IgnoreFile, IgnoreStack, RepoRules};
use crate::sys::{self, Kind, Listing};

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
#[derive(Clone, Debug)]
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
        }
    }
}

/// One file or directory in a [`ProjectTree`] (24 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    name_start: u32,
    name_len: u32,
    /// Index of the parent directory, or [`NO_PARENT`] for top-level entries.
    pub parent: u32,
    /// One past the index of this entry's last descendant (`self + 1` for files).
    pub subtree_end: u32,
    /// Stable identity across refreshes.
    pub id: EntryId,
    /// Depth below the root (top-level entries are 0).
    pub depth: u16,
    /// Whether this is a directory (including a symlink to one).
    pub is_dir: bool,
    /// Classification.
    pub flags: EntryFlags,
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

/// A walked project: entries in pre-order (directories first, then files, each sorted
/// case-insensitively), the list of ordinary files (not ignored, dependency or build) with
/// their root-relative paths, stable IDs, and the ignore rules found.
#[derive(Debug, Default, Clone)]
pub struct ProjectTree {
    root: PathBuf,
    entries: Vec<Entry>,
    names: String,
    /// Indices into `entries` of every ordinary file, in pre-order.
    files: Vec<u32>,
    /// Root-relative paths of `files`, `/`-separated, concatenated.
    rel_paths: String,
    /// End offset in `rel_paths` of each file's path.
    rel_ends: Vec<u32>,
    /// `EntryId` → index (`NO_PARENT` for the root and for IDs no longer present).
    ids: Vec<u32>,
    next_id: u32,
    /// Ignore files by directory (sorted by ID; `.gitignore` before `.ignore`).
    rules: Vec<(EntryId, Arc<IgnoreFile>)>,
    repo: Option<Arc<RepoRules>>,
    opts: Arc<WalkOptions>,
    /// Lazy directories loaded on request (sorted).
    loaded: Vec<EntryId>,
    truncated: bool,
    skipped: u32,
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

    /// The entry's file or directory name.
    pub fn name(&self, ix: u32) -> &str {
        let e = &self.entries[ix as usize];
        &self.names[e.name_start as usize..(e.name_start + e.name_len) as usize]
    }

    /// Number of ordinary files (not ignored, not under `deps/` or `_build/`).
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Entry index of the `n`th ordinary file.
    pub fn file_entry(&self, n: usize) -> u32 {
        self.files[n]
    }

    /// Root-relative, `/`-separated path of the `n`th ordinary file.
    pub fn file_rel_path(&self, n: usize) -> &str {
        let start = if n == 0 {
            0
        } else {
            self.rel_ends[n - 1] as usize
        };
        &self.rel_paths[start..self.rel_ends[n] as usize]
    }

    /// Iterator over all ordinary files' root-relative paths, in pre-order.
    pub fn file_rel_paths(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        (0..self.files.len()).map(|n| self.file_rel_path(n))
    }

    /// The `n` (file number) for an entry index, if it is an ordinary file.
    pub fn file_number(&self, entry: u32) -> Option<usize> {
        self.files.binary_search(&entry).ok()
    }

    /// Current index of an entry ID (`None` if the path is gone, or for the root).
    pub fn index_of(&self, id: EntryId) -> Option<u32> {
        self.ids
            .get(id.0 as usize)
            .copied()
            .filter(|&i| i != NO_PARENT)
    }

    /// Direct children of a directory (`NO_PARENT` for the root's), in display order.
    pub fn children(&self, dir: u32) -> impl Iterator<Item = u32> + '_ {
        let (mut ix, end) = if dir == NO_PARENT {
            (0, self.entries.len() as u32)
        } else {
            (dir + 1, self.entries[dir as usize].subtree_end)
        };
        std::iter::from_fn(move || {
            if ix >= end {
                return None;
            }
            let cur = ix;
            ix = self.entries[cur as usize].subtree_end;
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
        let mut chain = Vec::with_capacity(self.entries[ix as usize].depth as usize + 1);
        let mut cur = ix;
        while cur != NO_PARENT {
            chain.push(cur);
            cur = self.entries[cur as usize].parent;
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
            (0..self.entries.len() as u32)
                .filter(|&i| {
                    let e = &self.entries[i as usize];
                    e.is_dir && !e.flags.contains(EntryFlags::UNLOADED)
                })
                .map(|i| self.path(i)),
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
            let e = &self.entries[cur as usize];
            if !e.is_dir || e.flags.contains(EntryFlags::UNLOADED) {
                return None;
            }
        }
        let dir = if cur == NO_PARENT {
            EntryId::ROOT
        } else {
            self.entries[cur as usize].id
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

    /// Whether both trees list the same entries with the same names, IDs and flags.
    pub fn same_content(&self, other: &ProjectTree) -> bool {
        self.entries == other.entries
            && self.names == other.names
            && self.truncated == other.truncated
    }

    /// The next tree: unchanged subtrees copied, `dirty` directories re-read from disk.
    /// IDs of paths that still exist are kept. Unknown IDs are ignored.
    pub fn refresh(&self, dirty: &[DirtyDir]) -> io::Result<ProjectTree> {
        let mut marks: Vec<(u32, Refresh)> = dirty
            .iter()
            .filter_map(|d| {
                if d.dir == EntryId::ROOT {
                    Some((NO_PARENT, d.mode))
                } else {
                    self.index_of(d.dir).map(|i| (i, d.mode))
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
        let mut b = Builder::new(
            self.root.clone(),
            self.opts.clone(),
            self.repo.clone(),
            Some(self),
            marks,
        );
        b.out.next_id = self.next_id;
        b.out.loaded = self.loaded.clone();
        b.run()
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
            .map(|i| self.entries[i as usize].parent)
            .map_or(EntryId::ROOT, |p| {
                if p == NO_PARENT {
                    EntryId::ROOT
                } else {
                    self.entries[p as usize].id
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
    b.out.next_id = 1;
    b.run()
}

/// Display order: directories first, then ASCII-case-insensitive names, ties by bytes.
fn cmp_entry(a_dir: bool, a: &str, b_dir: bool, b: &str) -> std::cmp::Ordering {
    b_dir.cmp(&a_dir).then_with(|| cmp_name(a, b))
}

/// Case-insensitive (ASCII) name order, ties broken by byte order.
fn cmp_name(a: &str, b: &str) -> std::cmp::Ordering {
    let ai = a.bytes().map(|c| c.to_ascii_lowercase());
    let bi = b.bytes().map(|c| c.to_ascii_lowercase());
    ai.cmp(bi).then_with(|| a.cmp(b))
}

struct Builder<'a> {
    out: ProjectTree,
    old: Option<&'a ProjectTree>,
    /// Sorted old indices (`NO_PARENT` = root) to re-read.
    dirty: Vec<(u32, Refresh)>,
    stack: Option<IgnoreStack>,
    /// Path of the current directory relative to the git top level (`repo.prefix` + ...).
    rel: Vec<u8>,
    /// Absolute path of the current directory.
    path: PathBuf,
    listings: Vec<Listing>,
    order: Vec<Vec<u32>>,
    buf: sys::Buf,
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
        let rel = repo
            .as_ref()
            .map(|r| r.prefix.trim_end_matches('/').as_bytes().to_vec())
            .unwrap_or_default();
        Builder {
            out: ProjectTree {
                root: root.clone(),
                repo,
                opts,
                ..ProjectTree::default()
            },
            old,
            dirty,
            stack,
            rel,
            path: root,
            listings: Vec::new(),
            order: Vec::new(),
            buf: sys::Buf::new(),
        }
    }

    fn run(mut self) -> io::Result<ProjectTree> {
        let root_dirty = self.dirty_mode(NO_PARENT);
        match (self.old, root_dirty) {
            (Some(old), None) => {
                let saved = self.push_old_rules(old, EntryId::ROOT);
                self.copy_children(old, NO_PARENT, NO_PARENT, 0);
                self.pop_rules(saved);
            }
            (old, mode) => {
                let h = sys::open(&self.path)?;
                let old_dir = old.map(|_| NO_PARENT);
                self.relist(
                    &h,
                    NO_PARENT,
                    EntryId::ROOT,
                    0,
                    old_dir,
                    mode.unwrap_or(Refresh::Deep),
                    EntryFlags::default(),
                )?;
            }
        }
        let mut t = self.out;
        t.rules.sort_by_key(|r| r.0);
        finish(&mut t);
        Ok(t)
    }

    fn dirty_mode(&self, old_ix: u32) -> Option<Refresh> {
        self.dirty
            .binary_search_by_key(&old_ix, |d| d.0)
            .ok()
            .map(|i| self.dirty[i].1)
    }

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
            self.out.rules.push((id, f.clone()));
        }
        saved
    }

    fn pop_rules(&mut self, saved: usize) {
        if let Some(s) = &mut self.stack {
            s.levels.truncate(saved);
        }
    }

    fn push_entry(
        &mut self,
        name: &str,
        parent: u32,
        id: EntryId,
        depth: u16,
        is_dir: bool,
        flags: EntryFlags,
    ) -> Option<u32> {
        if self.out.entries.len() >= self.out.opts.max_entries {
            self.out.truncated = true;
            return None;
        }
        let ix = self.out.entries.len() as u32;
        self.out.entries.push(Entry {
            name_start: self.out.names.len() as u32,
            name_len: name.len() as u32,
            parent,
            subtree_end: ix + 1,
            id,
            depth,
            is_dir,
            flags,
        });
        self.out.names.push_str(name);
        Some(ix)
    }

    fn enter(&mut self, name: &str) -> usize {
        let len = self.rel.len();
        if !self.rel.is_empty() {
            self.rel.push(b'/');
        }
        self.rel.extend_from_slice(name.as_bytes());
        self.path.push(name);
        len
    }

    fn leave(&mut self, rel_len: usize) {
        self.rel.truncate(rel_len);
        self.path.pop();
    }

    /// Copies `old_dir`'s children (old index; `NO_PARENT` = root) under `parent` (new
    /// index), re-reading dirty directories on the way.
    fn copy_children(&mut self, old: &'a ProjectTree, old_dir: u32, parent: u32, depth: u16) {
        let children: Vec<u32> = old.children(old_dir).collect();
        let parent_flags = if old_dir == NO_PARENT {
            EntryFlags::default()
        } else {
            old.entries[old_dir as usize].flags
        };
        for c in children {
            let e = old.entries[c as usize];
            let name = old.name(c);
            let Some(ix) = self.push_entry(name, parent, e.id, depth, e.is_dir, e.flags) else {
                return;
            };
            if e.is_dir {
                let rel_len = self.enter(name);
                match self.dirty_mode(c) {
                    Some(mode) => {
                        let mut flags = e.flags;
                        flags.0 &= !EntryFlags::UNLOADED.0;
                        self.out.entries[ix as usize].flags = flags;
                        if let Ok(h) = sys::open(&self.path) {
                            {
                                let inherit = EntryFlags(
                                    e.flags.0
                                        & (EntryFlags::IGNORED.0
                                            | EntryFlags::DEPENDENCY.0
                                            | EntryFlags::BUILD.0),
                                );
                                if self.descend(
                                    e.id,
                                    depth,
                                    name,
                                    EntryFlags(e.flags.0 & !parent_flags.0),
                                ) {
                                    let _ = self.relist(
                                        &h,
                                        ix,
                                        e.id,
                                        depth + 1,
                                        Some(c),
                                        mode,
                                        inherit,
                                    );
                                } else {
                                    self.out.entries[ix as usize].flags =
                                        e.flags.with(EntryFlags::UNLOADED);
                                }
                            }
                        }
                    }
                    None if !e.flags.contains(EntryFlags::UNLOADED) => {
                        let saved = self.push_old_rules(old, e.id);
                        self.copy_children(old, c, ix, depth + 1);
                        self.pop_rules(saved);
                    }
                    None => {}
                }
                self.leave(rel_len);
                self.out.entries[ix as usize].subtree_end = self.out.entries.len() as u32;
            }
            if self.out.truncated {
                return;
            }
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
        )) || self.out.opts.lazy_dirs.iter().any(|l| l == name)
            || depth + 1 > self.out.opts.max_depth;
        !lazy || self.out.loaded.binary_search(&id).is_ok()
    }

    /// Lists the directory open in `h` (at `self.path`) into children of `parent`.
    /// `old_dir` is the same directory in the old tree, for ID matching and (shallow) for
    /// keeping subtrees.
    #[allow(clippy::too_many_arguments)]
    fn relist(
        &mut self,
        h: &sys::DirHandle,
        parent: u32,
        dir_id: EntryId,
        depth: u16,
        old_dir: Option<u32>,
        mode: Refresh,
        inherit: EntryFlags,
    ) -> io::Result<()> {
        let mut listing = self.listings.pop().unwrap_or_default();
        let mut order = self.order.pop().unwrap_or_default();
        let r = sys::list(h, &self.path, &mut self.buf, &mut listing);
        if r.is_err() {
            self.listings.push(listing);
            self.order.push(order);
            return r;
        }
        self.out.skipped += listing.skipped;
        // Ignore files of this directory.
        let saved = self.stack.as_ref().map_or(0, |s| s.levels.len());
        if self.stack.is_some() {
            let names: &[&str] = if self.out.opts.dot_ignore {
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
                let mut base = String::from_utf8_lossy(&self.rel).into_owned();
                if !base.is_empty() {
                    base.push('/');
                }
                if let Some(f) = IgnoreFile::read(&base, &self.path.join(fname)) {
                    let f = Arc::new(f);
                    if let Some(s) = &mut self.stack {
                        s.levels.push(f.clone());
                    }
                    self.out.rules.push((dir_id, f));
                }
            }
        }
        order.clear();
        order.extend(0..listing.items.len() as u32);
        {
            let l = &listing;
            order.sort_unstable_by(|&a, &b| {
                let (ka, kb) = (l.items[a as usize].2, l.items[b as usize].2);
                cmp_entry(
                    matches!(ka, Kind::Dir | Kind::LinkDir),
                    l.name(a as usize),
                    matches!(kb, Kind::Dir | Kind::LinkDir),
                    l.name(b as usize),
                )
            });
        }
        let old = self.old;
        let old_children: Vec<u32> = match (old, old_dir) {
            (Some(o), Some(d)) => o.children(d).collect(),
            _ => Vec::new(),
        };
        let mut oi = 0usize;
        for &item in order.iter() {
            let (_, _, kind) = listing.items[item as usize];
            let name = listing.name(item as usize);
            let is_dir = matches!(kind, Kind::Dir | Kind::LinkDir);
            if is_dir && self.out.opts.skip_dirs.iter().any(|s| s == name) {
                continue;
            }
            let mut flags = inherit;
            if matches!(kind, Kind::LinkDir | Kind::LinkFile) {
                flags = flags.with(EntryFlags::SYMLINK);
            }
            if depth == 0 && is_dir {
                if self.out.opts.deps_dir.as_deref() == Some(name) {
                    flags = flags.with(EntryFlags::DEPENDENCY);
                } else if self.out.opts.build_dir.as_deref() == Some(name) {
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
                    self.rel.push(b'/');
                }
                let name_start = self.rel.len();
                self.rel.extend_from_slice(name.as_bytes());
                if stack.is_ignored(&self.rel, name_start, is_dir) {
                    flags = flags.with(EntryFlags::IGNORED);
                }
                self.rel.truncate(len);
            }
            if flags.contains(EntryFlags::IGNORED)
                && !self.out.opts.show_ignored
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
                    let oe = &o.entries[oc as usize];
                    match cmp_entry(oe.is_dir, o.name(oc), is_dir, name) {
                        std::cmp::Ordering::Less => oi += 1,
                        std::cmp::Ordering::Equal => {
                            matched = Some(oc);
                            oi += 1;
                            break;
                        }
                        std::cmp::Ordering::Greater => break,
                    }
                }
            }
            let id = match (old, matched) {
                (Some(o), Some(m)) => o.entries[m as usize].id,
                _ => {
                    let id = EntryId(self.out.next_id);
                    self.out.next_id += 1;
                    id
                }
            };
            let Some(ix) = self.push_entry(name, parent, id, depth, is_dir, flags) else {
                break;
            };
            if !is_dir {
                continue;
            }
            if !self.descend(id, depth, name, EntryFlags(flags.0 & !inherit.0)) {
                self.out.entries[ix as usize].flags = flags.with(EntryFlags::UNLOADED);
                continue;
            }
            let rel_len = self.enter(name);
            let inherit_child = EntryFlags(
                flags.0 & (EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0),
            );
            let keep = matches!((old, matched), (Some(o), Some(m)) if mode == Refresh::Shallow
                && !o.entries[m as usize].flags.contains(EntryFlags::UNLOADED)
                && o.entries[m as usize].flags == flags);
            if keep {
                let (o, m) = (
                    old.unwrap_or_else(|| unreachable!()),
                    matched.unwrap_or_default(),
                );
                match self.dirty_mode(m) {
                    Some(child_mode) => {
                        if let Ok(ch) = sys::open_child(h, &self.path_parent(), name) {
                            let _ = self.relist(
                                &ch,
                                ix,
                                id,
                                depth + 1,
                                Some(m),
                                child_mode,
                                inherit_child,
                            );
                        }
                    }
                    None => {
                        let saved = self.push_old_rules(o, id);
                        self.copy_children(o, m, ix, depth + 1);
                        self.pop_rules(saved);
                    }
                }
            } else if let Ok(ch) = sys::open_child(h, &self.path_parent(), name) {
                let _ = self.relist(
                    &ch,
                    ix,
                    id,
                    depth + 1,
                    matched,
                    Refresh::Deep,
                    inherit_child,
                );
            }
            self.leave(rel_len);
            self.out.entries[ix as usize].subtree_end = self.out.entries.len() as u32;
            if self.out.truncated {
                break;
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

/// Builds the ID table and the ordinary-file list with root-relative paths.
fn finish(t: &mut ProjectTree) {
    t.ids.clear();
    t.ids.resize(t.next_id as usize, NO_PARENT);
    t.files.clear();
    t.rel_paths.clear();
    t.rel_ends.clear();
    let mut cur = String::new();
    let mut ends: Vec<usize> = Vec::new();
    let excluded =
        EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0);
    for (i, e) in t.entries.iter().enumerate() {
        t.ids[e.id.0 as usize] = i as u32;
        let d = e.depth as usize;
        let base = if d == 0 { 0 } else { ends[d - 1] };
        cur.truncate(base);
        if d > 0 {
            cur.push('/');
        }
        cur.push_str(&t.names[e.name_start as usize..(e.name_start + e.name_len) as usize]);
        if e.is_dir {
            ends.truncate(d);
            ends.push(cur.len());
        } else if !e.flags.intersects(excluded) {
            t.files.push(i as u32);
            t.rel_paths.push_str(&cur);
            t.rel_ends.push(t.rel_paths.len() as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;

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
            .map(|i| (t.entries()[i as usize].depth, t.name(i).to_owned()))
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
        assert!(t.entries()[0].flags.contains(EntryFlags::BUILD));
        assert!(t.entries()[0].flags.contains(EntryFlags::UNLOADED));
        assert!(t.entries()[1].flags.contains(EntryFlags::DEPENDENCY));
        assert_eq!(t.entries()[2].subtree_end, 7);
        assert_eq!(t.path(4), d.path().join("lib").join("b").join("c.ex"));
        assert_eq!(t.find(&d.path().join("lib/b/c.ex")), Some(4));
        assert_eq!(t.find(&d.path().join("lib/zz.ex")), None);
        assert_eq!(t.file_number(4), Some(0));
        assert_eq!(t.rel_path(4), "lib/b/c.ex");
        assert!(!t.truncated());
        // Load deps on request.
        let deps = t.entries()[1].id;
        let t2 = t.load_subtree(deps).unwrap();
        let ix = t2.find(&d.path().join("deps/d/mix.exs")).unwrap();
        assert!(
            t2.entries()[ix as usize]
                .flags
                .contains(EntryFlags::DEPENDENCY)
        );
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
                .map(|i| t3.entries()[i as usize].id),
            Some(t2.entries()[ix as usize].id)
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
        assert!(
            t.entries()[readme as usize]
                .flags
                .contains(EntryFlags::IGNORED)
        );
        let b = t.find(&d.path().join("lib/b")).unwrap();
        assert!(
            t.entries()[b as usize]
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
        let a = t.entries()[t.find(&d.path().join("lib/a.ex")).unwrap() as usize].id;
        let c = t.entries()[t.find(&d.path().join("lib/b/c.ex")).unwrap() as usize].id;
        fs::write(d.path().join("lib/new.ex"), "x").unwrap();
        fs::remove_file(d.path().join("lib/B.ex")).unwrap();
        fs::create_dir_all(d.path().join("lib/z/y")).unwrap();
        fs::write(d.path().join("lib/z/y/w.ex"), "x").unwrap();
        let dirty = t.dirty_for(&d.path().join("lib/new.ex")).unwrap();
        assert_eq!(
            dirty,
            DirtyDir {
                dir: t.entries()[lib as usize].id,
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
        assert_eq!(t2.entries()[t2.index_of(a).unwrap() as usize].id, a);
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
        for (i, e) in t.entries().iter().enumerate() {
            assert!(e.subtree_end as usize > i);
            if !e.is_dir {
                assert_eq!(e.subtree_end as usize, i + 1);
            }
            if e.parent != NO_PARENT {
                let p = &t.entries()[e.parent as usize];
                assert!(p.is_dir && (e.parent as usize) < i && p.subtree_end >= e.subtree_end);
                assert_eq!(p.depth + 1, e.depth);
            } else {
                assert_eq!(e.depth, 0);
            }
            assert_eq!(t.index_of(e.id), Some(i as u32));
        }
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
