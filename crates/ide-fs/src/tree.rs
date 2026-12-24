//! Storage of a [`ProjectTree`]: pre-order entries in shared chunks (ticket P-04, ADR 0300).
//!
//! The tree is still one pre-order sequence addressed by a flat index (what a virtualized
//! list renders), but the sequence is cut into chunks of at most [`MAX`] entries held by
//! `Arc`. A refreshed tree reuses every chunk outside the directories it re-read, so
//! publishing it costs the changed entries plus a few small per-chunk tables, not a copy
//! of the whole tree:
//!
//! - entries are position-independent: the parent is stored as its [`EntryId`] and the
//!   subtree as a length, so a chunk after an insertion stays valid unchanged;
//! - `EntryId` → index goes through a paged table of locations `(chunk uid, offset)`;
//!   pages are `Arc`-shared and copied only where an entry moved;
//! - each chunk holds its entries' names and its ordinary files' root-relative paths, so
//!   quick-open's flat file list is per chunk too.
//!
//! Every chunk but the last holds at least [`MIN`] entries, so a tree of `n` entries has at
//! most `n / MIN + 1` chunks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ignore::{IgnoreFile, RepoRules};
use crate::walk::{EntryFlags, EntryId, NO_PARENT, WalkOptions};

/// Entries a chunk is filled to before a new one starts.
pub(crate) const TARGET: usize = 512;
/// Fewest entries in any chunk but the last.
pub(crate) const MIN: usize = 128;
/// Most entries in a chunk (offsets fit [`OFF_BITS`]).
pub(crate) const MAX: usize = 1024;
const OFF_BITS: u32 = 10;
const NONE: u32 = u32::MAX;
const PAGE: usize = 1024;

/// Flags that keep a file out of the ordinary-file list.
pub(crate) const EXCLUDED: EntryFlags =
    EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0);

/// One file or directory as a [`ProjectTree`] reports it (16 bytes, by value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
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

/// An entry as stored (24 bytes): nothing in it depends on its position in the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    /// Offset of the name in the owning buffer's name text.
    pub name_start: u32,
    /// The parent directory ([`EntryId::ROOT`] for top-level entries).
    pub parent: EntryId,
    /// Entries in the subtree, this one included (1 for files).
    pub len: u32,
    pub id: EntryId,
    pub name_len: u16,
    pub depth: u16,
    pub is_dir: bool,
    pub flags: EntryFlags,
}

impl Node {
    pub(crate) fn ordinary(&self) -> bool {
        !self.is_dir && !self.flags.intersects(EXCLUDED)
    }
}

/// A run of consecutive pre-order entries with their names and file paths.
#[derive(Clone, Debug, Default)]
pub(crate) struct Chunk {
    /// Identity of this chunk's contents, unique among the chunks of one tree.
    uid: u32,
    nodes: Vec<Node>,
    names: String,
    /// Offsets (in `nodes`) of the ordinary files, ascending.
    files: Vec<u16>,
    /// Root-relative paths of `files`, concatenated, and their end offsets.
    rel: String,
    rel_ends: Vec<u32>,
    /// Stamps of listed directories (offset, stamp), ascending; only with
    /// [`WalkOptions::dir_stamps`].
    stamps: Vec<(u16, DirStamp)>,
}

/// A directory's stat data when its listing was read ([`WalkOptions::dir_stamps`]): if a
/// later `stat` gives the same stamp, the listing is still current (ADR 0301). On Linux
/// and macOS the change time and inode make it exact; `racy` marks a stamp taken within
/// [`RACY_NS`] of the directory's last change, which a change in the same clock tick could
/// leave unchanged: such a listing is never trusted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DirStamp {
    /// Modification time, ns since the epoch.
    pub mtime_ns: i64,
    /// Change time (Unix) or creation time (Windows), ns since the epoch.
    pub ctime_ns: i64,
    /// Inode (Unix), 0 elsewhere.
    pub ino: u64,
    /// Taken too soon after the last change to be trusted later.
    pub racy: bool,
}

/// A stamp taken this soon after the directory's last change is racy (2 s, as FAT's
/// timestamp granularity and ADR 0260's racy files).
pub const RACY_NS: i64 = 2_000_000_000;

impl DirStamp {
    /// Whether `now` (a later stat) proves the stamped listing still current.
    pub fn still_current(&self, now: &DirStamp) -> bool {
        !self.racy
            && self.mtime_ns == now.mtime_ns
            && self.ctime_ns == now.ctime_ns
            && self.ino == now.ino
    }
}

impl Chunk {
    fn name(&self, off: usize) -> &str {
        let n = &self.nodes[off];
        &self.names[n.name_start as usize..n.name_start as usize + n.name_len as usize]
    }

    fn file_rel(&self, k: usize) -> &str {
        let start = if k == 0 {
            0
        } else {
            self.rel_ends[k - 1] as usize
        };
        &self.rel[start..self.rel_ends[k] as usize]
    }

    fn push(&mut self, mut n: Node, name: &str, rel: Option<&str>) {
        n.name_start = self.names.len() as u32;
        self.names.push_str(name);
        if let Some(r) = rel {
            self.files.push(self.nodes.len() as u16);
            self.rel.push_str(r);
            self.rel_ends.push(self.rel.len() as u32);
        }
        self.nodes.push(n);
    }

    /// Appends `src`'s entries `a..b`. Within a chunk, each entry's name directly follows
    /// the previous entry's (and each file's path the previous file's), so this is three
    /// slice copies plus an offset shift per entry.
    fn copy_from(&mut self, src: &Chunk, a: usize, b: usize) {
        if a >= b {
            return;
        }
        let names_from = src.nodes[a].name_start as usize;
        let last = &src.nodes[b - 1];
        let names_to = last.name_start as usize + last.name_len as usize;
        let shift = self.names.len() as i64 - names_from as i64;
        self.names.push_str(&src.names[names_from..names_to]);
        let base = self.nodes.len();
        self.nodes.extend(src.nodes[a..b].iter().map(|n| Node {
            name_start: (n.name_start as i64 + shift) as u32,
            ..*n
        }));
        let k0 = src.files.partition_point(|&f| (f as usize) < a);
        let k1 = src.files.partition_point(|&f| (f as usize) < b);
        if k0 < k1 {
            let rel_from = if k0 == 0 {
                0
            } else {
                src.rel_ends[k0 - 1] as usize
            };
            let rel_shift = self.rel.len() as i64 - rel_from as i64;
            self.rel
                .push_str(&src.rel[rel_from..src.rel_ends[k1 - 1] as usize]);
            self.files.extend(
                src.files[k0..k1]
                    .iter()
                    .map(|&f| (f as usize - a + base) as u16),
            );
            self.rel_ends.extend(
                src.rel_ends[k0..k1]
                    .iter()
                    .map(|&e| (e as i64 + rel_shift) as u32),
            );
        }
        if !src.stamps.is_empty() {
            let s0 = src.stamps.partition_point(|s| (s.0 as usize) < a);
            let s1 = src.stamps.partition_point(|s| (s.0 as usize) < b);
            self.stamps.extend(
                src.stamps[s0..s1]
                    .iter()
                    .map(|&(o, st)| ((o as usize - a + base) as u16, st)),
            );
        }
    }

    fn stamp(&self, off: usize) -> Option<DirStamp> {
        self.stamps
            .binary_search_by_key(&(off as u16), |s| s.0)
            .ok()
            .map(|i| self.stamps[i].1)
    }

    /// Splits off entries `at..` into a new chunk.
    fn split_off(&mut self, at: usize) -> Chunk {
        let mut tail = Chunk::default();
        tail.copy_from(self, at, self.nodes.len());
        let k = self.files.partition_point(|&f| (f as usize) < at);
        self.names.truncate(self.nodes[at].name_start as usize);
        self.rel.truncate(if k == 0 {
            0
        } else {
            self.rel_ends[k - 1] as usize
        });
        self.files.truncate(k);
        self.rel_ends.truncate(k);
        let ks = self.stamps.partition_point(|s| (s.0 as usize) < at);
        self.stamps.truncate(ks);
        self.nodes.truncate(at);
        tail
    }
}

/// `EntryId` → packed location `(uid << OFF_BITS) | offset`, in `Arc`-shared pages.
#[derive(Clone, Debug, Default)]
pub(crate) struct IdTable {
    pages: Vec<Arc<[u32; PAGE]>>,
}

impl IdTable {
    fn get(&self, id: u32) -> u32 {
        self.pages
            .get(id as usize / PAGE)
            .map_or(NONE, |p| p[id as usize % PAGE])
    }

    /// Sets `(id, location)` pairs; a page is made unique once per run of IDs in it.
    fn set_all(&mut self, pairs: impl Iterator<Item = (u32, u32)>) {
        let mut cur: Option<(usize, &mut [u32; PAGE])> = None;
        let pages = &mut self.pages;
        for (id, loc) in pairs {
            let page = id as usize / PAGE;
            let slot = match &mut cur {
                Some((p, slots)) if *p == page => slots,
                _ => {
                    while pages.len() <= page {
                        pages.push(Arc::new([NONE; PAGE]));
                    }
                    let slots = Arc::make_mut(&mut pages[page]);
                    cur = Some((page, slots));
                    match &mut cur {
                        Some((_, s)) => s,
                        None => unreachable!(),
                    }
                }
            };
            slot[id as usize % PAGE] = loc;
        }
    }
}

/// Entries built during a walk or refresh, in output order: new ones in [`Fresh`], runs
/// of the previous tree by index range.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Piece {
    Fresh(u32, u32),
    Old(u32, u32),
}

/// New entries of a walk or refresh, in output order, already cut into chunks of
/// [`TARGET`] entries: a walk's chunks are moved into the tree as they are.
#[derive(Debug, Default)]
pub(crate) struct Fresh {
    chunks: Vec<Chunk>,
    len: usize,
}

impl Fresh {
    /// Number of entries.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Appends an entry; an ordinary file's root-relative path is `dir/name` (`name` at
    /// the root).
    pub(crate) fn push(&mut self, n: Node, name: &str, dir: &str) {
        if self.chunks.last().is_none_or(|c| c.nodes.len() == TARGET) {
            // Sized like the previous chunk (names and paths of neighbouring entries are
            // alike), so a walk does not regrow five vectors per chunk.
            let (names, files, rel) =
                self.chunks
                    .last()
                    .map_or((TARGET * 12, TARGET, TARGET * 32), |c| {
                        (
                            c.names.len() + c.names.len() / 8,
                            c.files.len() + 8,
                            c.rel.len() + c.rel.len() / 8,
                        )
                    });
            self.chunks.push(Chunk {
                uid: 0,
                nodes: Vec::with_capacity(TARGET),
                names: String::with_capacity(names),
                files: Vec::with_capacity(files.min(TARGET)),
                rel: String::with_capacity(rel),
                rel_ends: Vec::with_capacity(files.min(TARGET)),
                stamps: Vec::new(),
            });
        }
        let c = self.chunks.last_mut().unwrap_or_else(|| unreachable!());
        if n.ordinary() {
            c.files.push(c.nodes.len() as u16);
            if !dir.is_empty() {
                c.rel.push_str(dir);
                c.rel.push('/');
            }
            c.rel.push_str(name);
            c.rel_ends.push(c.rel.len() as u32);
        }
        c.push(n, name, None);
        self.len += 1;
    }

    /// Entry `i`, to fix up a directory's length or flags after its contents.
    pub(crate) fn node_mut(&mut self, i: usize) -> &mut Node {
        &mut self.chunks[i / TARGET].nodes[i % TARGET]
    }

    /// Records directory `i`'s stamp (before anything after it is pushed).
    pub(crate) fn set_stamp(&mut self, i: usize, stamp: DirStamp) {
        let c = &mut self.chunks[i / TARGET];
        let off = (i % TARGET) as u16;
        match c.stamps.last_mut() {
            Some(last) if last.0 == off => last.1 = stamp,
            _ => c.stamps.push((off, stamp)),
        }
    }
}

/// A walked project: entries in pre-order (directories first, then files, each sorted
/// case-insensitively), the list of ordinary files (not ignored, dependency or build) with
/// their root-relative paths, stable IDs, and the ignore rules found. Immutable; a refresh
/// builds the next tree sharing every unchanged chunk with this one.
#[derive(Debug, Default, Clone)]
pub struct ProjectTree {
    pub(crate) root: PathBuf,
    chunks: Vec<Arc<Chunk>>,
    /// First entry index of each chunk, plus the total.
    starts: Vec<u32>,
    /// First ordinary-file number of each chunk, plus the total.
    file_starts: Vec<u32>,
    /// For each block of [`MIN`] entry indices, the chunk holding its first index: with
    /// every chunk but the last at least `MIN` long, the chunk of any index is that one
    /// or the next, so [`ProjectTree::entry`] needs no search.
    pages: Vec<u32>,
    /// Chunk uid → position in `chunks` (`NONE` when not in this tree).
    by_uid: Vec<u32>,
    /// Uids not used by this tree's chunks, below `by_uid.len()`.
    free_uids: Vec<u32>,
    ids: IdTable,
    pub(crate) next_id: u32,
    /// Ignore files by directory (sorted by ID; `.gitignore` before `.ignore`).
    pub(crate) rules: Vec<(EntryId, Arc<IgnoreFile>)>,
    pub(crate) repo: Option<Arc<RepoRules>>,
    pub(crate) opts: Arc<WalkOptions>,
    /// Lazy directories loaded on request (sorted).
    pub(crate) loaded: Vec<EntryId>,
    pub(crate) truncated: bool,
    pub(crate) skipped: u32,
    pub(crate) delta: TreeDelta,
    /// The root's stamp, with [`WalkOptions::dir_stamps`].
    pub(crate) root_stamp: Option<DirStamp>,
}

/// How a tree differs from the one it was refreshed from (what a per-directory watcher and
/// an event filter must follow), without comparing the trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeDelta {
    /// Whether this tree was refreshed from another one; `false` for a walk (everything in
    /// it is new, and the lists below are empty).
    pub incremental: bool,
    /// Walked directories that are new in this tree (absolute paths).
    pub added_dirs: Vec<PathBuf>,
    /// Walked directories of the previous tree that are gone or no longer walked.
    pub removed_dirs: Vec<PathBuf>,
    /// Whether the set of [`EntryFlags::UNLOADED`] directories may have changed.
    pub unloaded_changed: bool,
}

impl ProjectTree {
    /// The project root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.starts.last().copied().unwrap_or(0) as usize
    }

    /// Whether the project has no entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Chunk and offset of entry `ix`.
    #[inline]
    fn locate(&self, ix: u32) -> (usize, usize) {
        let mut c = self.pages[ix as usize / MIN] as usize;
        while self.starts[c + 1] <= ix {
            c += 1;
        }
        (c, (ix - self.starts[c]) as usize)
    }

    #[inline]
    fn node(&self, ix: u32) -> &Node {
        let (c, off) = self.locate(ix);
        &self.chunks[c].nodes[off]
    }

    fn public(ix: u32, n: &Node) -> Entry {
        Entry {
            subtree_end: ix + n.len,
            id: n.id,
            depth: n.depth,
            is_dir: n.is_dir,
            flags: n.flags,
        }
    }

    /// Entry `ix` (pre-order index, `0..len()`).
    #[inline]
    pub fn entry(&self, ix: u32) -> Entry {
        Self::public(ix, self.node(ix))
    }

    /// The entry's file or directory name.
    pub fn name(&self, ix: u32) -> &str {
        let (c, off) = self.locate(ix);
        self.chunks[c].name(off)
    }

    /// Index of the entry's parent directory, or [`NO_PARENT`] for top-level entries.
    pub fn parent(&self, ix: u32) -> u32 {
        self.index_of(self.node(ix).parent).unwrap_or(NO_PARENT)
    }

    /// All entries in pre-order with their indices (sequential, no per-entry lookup).
    pub fn iter(&self) -> impl Iterator<Item = (u32, Entry)> + '_ {
        self.chunks.iter().enumerate().flat_map(move |(c, ch)| {
            let base = self.starts[c];
            ch.nodes.iter().enumerate().map(move |(off, n)| {
                let ix = base + off as u32;
                (ix, Self::public(ix, n))
            })
        })
    }

    /// Visits entries in pre-order; `f(ix, entry)` returns whether to visit a directory's
    /// contents (ignored for files). A skipped subtree costs O(1): this is how a
    /// virtualized tree derives its visible rows from the expanded directories.
    pub fn visit(&self, mut f: impl FnMut(u32, &Entry) -> bool) {
        let total = self.len() as u32;
        let mut ix = 0u32;
        let mut c = 0usize;
        'chunks: while ix < total {
            while self.starts[c + 1] <= ix {
                c += 1;
            }
            let base = self.starts[c];
            let nodes = &self.chunks[c].nodes;
            for (off, n) in nodes.iter().enumerate().skip((ix - base) as usize) {
                let i = base + off as u32;
                let e = Self::public(i, n);
                if !f(i, &e) && e.is_dir && n.len > 1 {
                    ix = e.subtree_end;
                    continue 'chunks;
                }
            }
            ix = base + nodes.len() as u32;
        }
    }

    /// Number of ordinary files (not ignored, not under `deps/` or `_build/`).
    pub fn file_count(&self) -> usize {
        self.file_starts.last().copied().unwrap_or(0) as usize
    }

    fn locate_file(&self, n: usize) -> (usize, usize) {
        let n = n as u32;
        let c = self.file_starts.partition_point(|&s| s <= n) - 1;
        (c, (n - self.file_starts[c]) as usize)
    }

    /// Entry index of the `n`th ordinary file.
    pub fn file_entry(&self, n: usize) -> u32 {
        let (c, k) = self.locate_file(n);
        self.starts[c] + u32::from(self.chunks[c].files[k])
    }

    /// Root-relative, `/`-separated path of the `n`th ordinary file.
    pub fn file_rel_path(&self, n: usize) -> &str {
        let (c, k) = self.locate_file(n);
        self.chunks[c].file_rel(k)
    }

    /// Iterator over all ordinary files' root-relative paths, in pre-order.
    pub fn file_rel_paths(&self) -> impl ExactSizeIterator<Item = &str> + '_ {
        FileRelPaths {
            tree: self,
            c: 0,
            k: 0,
            left: self.file_count(),
        }
    }

    /// The `n` (file number) for an entry index, if it is an ordinary file.
    pub fn file_number(&self, entry: u32) -> Option<usize> {
        if entry as usize >= self.len() {
            return None;
        }
        let (c, off) = self.locate(entry);
        self.chunks[c]
            .files
            .binary_search(&(off as u16))
            .ok()
            .map(|k| self.file_starts[c] as usize + k)
    }

    /// Current index of an entry ID (`None` if the path is gone, or for the root).
    pub fn index_of(&self, id: EntryId) -> Option<u32> {
        let loc = self.ids.get(id.0);
        if loc == NONE {
            return None;
        }
        let uid = (loc >> OFF_BITS) as usize;
        let off = (loc & ((1 << OFF_BITS) - 1)) as usize;
        let c = *self.by_uid.get(uid)?;
        if c == NONE {
            return None;
        }
        let ch = &self.chunks[c as usize];
        (ch.nodes.get(off)?.id == id).then(|| self.starts[c as usize] + off as u32)
    }

    /// Whether both trees list the same entries with the same names, IDs and flags. Chunks
    /// the trees share are skipped without being compared.
    pub fn same_content(&self, other: &ProjectTree) -> bool {
        if self.len() != other.len() || self.truncated != other.truncated {
            return false;
        }
        let (mut a, mut b) = ((0usize, 0usize), (0usize, 0usize));
        let total = self.len();
        let mut ix = 0usize;
        while ix < total {
            let (ca, cb) = (&self.chunks[a.0], &other.chunks[b.0]);
            if a.1 == 0 && b.1 == 0 && Arc::ptr_eq(ca, cb) {
                ix += ca.nodes.len();
                a.0 += 1;
                b.0 += 1;
                continue;
            }
            let (na, nb) = (&ca.nodes[a.1], &cb.nodes[b.1]);
            let same = na.id == nb.id
                && na.len == nb.len
                && na.depth == nb.depth
                && na.is_dir == nb.is_dir
                && na.flags == nb.flags
                && na.parent == nb.parent
                && ca.name(a.1) == cb.name(b.1);
            if !same {
                return false;
            }
            ix += 1;
            a.1 += 1;
            if a.1 == ca.nodes.len() {
                a = (a.0 + 1, 0);
            }
            b.1 += 1;
            if b.1 == cb.nodes.len() {
                b = (b.0 + 1, 0);
            }
        }
        true
    }

    /// The stamp of directory `ix` when it was listed ([`NO_PARENT`]: the root), if
    /// [`WalkOptions::dir_stamps`] was set.
    pub fn dir_stamp(&self, ix: u32) -> Option<DirStamp> {
        if ix == NO_PARENT {
            return self.root_stamp;
        }
        let (c, off) = self.locate(ix);
        self.chunks[c].stamp(off)
    }

    /// How this tree differs from the tree it was refreshed from.
    pub fn delta(&self) -> &TreeDelta {
        &self.delta
    }

    /// Forgets the delta, as for a fresh walk: whoever follows it (a new watcher) takes
    /// every directory.
    pub(crate) fn forget_delta(&mut self) {
        self.delta = TreeDelta::default();
    }

    /// Number of storage chunks (for tests and measurements).
    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    /// How many of this tree's chunks `other` shares (for tests and measurements).
    pub fn shared_chunks(&self, other: &ProjectTree) -> usize {
        let mut theirs: Vec<*const Chunk> = other.chunks.iter().map(Arc::as_ptr).collect();
        theirs.sort_unstable();
        self.chunks
            .iter()
            .filter(|c| theirs.binary_search(&Arc::as_ptr(c)).is_ok())
            .count()
    }

    /// Installs storage packed from `pieces` (`old` supplies the `Old` ranges and the
    /// tables to share).
    pub(crate) fn install(
        &mut self,
        old: Option<&ProjectTree>,
        pieces: &[Piece],
        fresh: &mut Fresh,
    ) {
        let mut p = Packer {
            old,
            chunks: Vec::new(),
            open: Chunk::default(),
            ids: old.map(|o| o.ids.clone()).unwrap_or_default(),
            free: old.map(|o| o.free_uids.clone()).unwrap_or_default(),
            next_uid: old.map_or(0, |o| o.by_uid.len() as u32),
            reused: old.map(|o| vec![false; o.chunks.len()]).unwrap_or_default(),
        };
        for &piece in pieces {
            match piece {
                Piece::Fresh(a, b) => p.fresh(fresh, a as usize, b as usize),
                Piece::Old(a, b) => p.old_range(a, b),
            }
        }
        p.flush();
        let Packer {
            chunks,
            ids,
            mut free,
            next_uid,
            reused,
            ..
        } = p;
        if let Some(o) = old {
            for (c, r) in reused.iter().enumerate() {
                if !r {
                    free.push(o.chunks[c].uid);
                }
            }
        }
        let mut by_uid = vec![NONE; next_uid as usize];
        let mut starts = Vec::with_capacity(chunks.len() + 1);
        let mut file_starts = Vec::with_capacity(chunks.len() + 1);
        let (mut s, mut f) = (0u32, 0u32);
        for (c, ch) in chunks.iter().enumerate() {
            by_uid[ch.uid as usize] = c as u32;
            starts.push(s);
            file_starts.push(f);
            s += ch.nodes.len() as u32;
            f += ch.files.len() as u32;
        }
        starts.push(s);
        file_starts.push(f);
        let mut pages = Vec::with_capacity(s as usize / MIN + 1);
        let mut c = 0usize;
        for p in 0..(s as usize).div_ceil(MIN) {
            let ix = (p * MIN) as u32;
            while starts[c + 1] <= ix {
                c += 1;
            }
            pages.push(c as u32);
        }
        free.retain(|&u| by_uid[u as usize] == NONE);
        self.chunks = chunks;
        self.starts = starts;
        self.file_starts = file_starts;
        self.pages = pages;
        self.by_uid = by_uid;
        self.free_uids = free;
        self.ids = ids;
    }
}

struct FileRelPaths<'a> {
    tree: &'a ProjectTree,
    c: usize,
    k: usize,
    left: usize,
}

impl<'a> Iterator for FileRelPaths<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        if self.left == 0 {
            return None;
        }
        while self.k >= self.tree.chunks[self.c].files.len() {
            self.c += 1;
            self.k = 0;
        }
        self.k += 1;
        self.left -= 1;
        Some(self.tree.chunks[self.c].file_rel(self.k - 1))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl ExactSizeIterator for FileRelPaths<'_> {}

/// Cuts output pieces into chunks, reusing the previous tree's whole chunks.
struct Packer<'o> {
    old: Option<&'o ProjectTree>,
    chunks: Vec<Arc<Chunk>>,
    open: Chunk,
    ids: IdTable,
    free: Vec<u32>,
    next_uid: u32,
    /// Old chunk positions reused as they are.
    reused: Vec<bool>,
}

impl Packer<'_> {
    fn fresh(&mut self, fresh: &mut Fresh, a: usize, b: usize) {
        let mut i = a;
        while i < b {
            let (k, off) = (i / TARGET, i % TARGET);
            let len = fresh.chunks[k].nodes.len();
            let to = (b - k * TARGET).min(len);
            if off == 0 && to == len && self.whole(len) {
                let c = std::mem::take(&mut fresh.chunks[k]);
                self.finish(c);
            } else {
                self.open.copy_from(&fresh.chunks[k], off, to);
                if self.open.nodes.len() >= TARGET {
                    self.flush();
                }
            }
            i = k * TARGET + to;
        }
    }

    /// Before a whole chunk of `len` entries: whether it can stand as a chunk of its own
    /// (flushing what is open first), or must be copied into the open one (too few entries
    /// on either side to keep every chunk but the last at least [`MIN`] long).
    fn whole(&mut self, len: usize) -> bool {
        if self.open.nodes.len() >= MIN {
            self.flush();
        }
        self.open.nodes.is_empty() && len >= MIN
    }

    fn old_range(&mut self, mut a: u32, b: u32) {
        let Some(old) = self.old else { return };
        let (mut c, _) = old.locate(a);
        while a < b {
            let (cs, ce) = (old.starts[c], old.starts[c + 1]);
            let ch = &old.chunks[c];
            if a == cs && ce <= b && self.whole(ch.nodes.len()) {
                self.chunks.push(ch.clone());
                self.reused[c] = true;
            } else {
                // Part of a chunk (where the run starts or ends inside it), or a chunk too
                // small to stand alone.
                let (from, to) = ((a - cs) as usize, (b.min(ce) - cs) as usize);
                self.open.copy_from(ch, from, to);
                if self.open.nodes.len() >= TARGET {
                    self.flush();
                }
            }
            a = ce.min(b);
            c += 1;
        }
    }

    fn flush(&mut self) {
        if self.open.nodes.is_empty() {
            return;
        }
        let mut c = std::mem::take(&mut self.open);
        if c.nodes.len() > MAX {
            let tail = c.split_off(c.nodes.len() / 2);
            self.finish(c);
            self.finish(tail);
        } else {
            self.finish(c);
        }
    }

    fn finish(&mut self, mut c: Chunk) {
        let uid = self.free.pop().unwrap_or_else(|| {
            self.next_uid += 1;
            self.next_uid - 1
        });
        debug_assert!(uid < 1 << (32 - OFF_BITS));
        c.uid = uid;
        self.ids.set_all(
            c.nodes
                .iter()
                .enumerate()
                .map(|(off, n)| (n.id.0, (uid << OFF_BITS) | off as u32)),
        );
        self.chunks.push(Arc::new(c));
    }
}
