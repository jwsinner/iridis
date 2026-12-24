//! Repository status: branch, upstream, and the state of every changed file (ADR 0220,
//! 0222).
//!
//! [`StatusEngine`] computes a [`Status`] with gitoxide's status primitives, run the way
//! `git status --no-optional-locks` would but never writing: the `HEAD`-tree-to-index diff
//! and the index-to-worktree check (tracked files' stat data, content hash only when the
//! stat data is inconclusive; plus a directory walk for untracked files with git's ignore
//! rules) run in parallel. What `git status` would write back into the index (refreshed
//! stat data) is kept in the engine's in-memory copy of the index instead, so the next
//! refresh does not hash those files again.
//!
//! Refreshes are scoped by what changed ([`Refresh`]): a rewritten index whose entries are
//! unchanged (another tool ran `git status`) costs one index read and no file system work;
//! worktree edits re-check only the edited paths.
//!
//! [`Status`] invariants: entries are sorted by path bytes (git's order), one per path;
//! ignored files never appear; with [`Untracked::Collapsed`] a directory whose contents
//! are all untracked appears once, as an [`EntryKind::UntrackedDir`] entry without a
//! trailing `/`.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use gix::bstr::{BStr, BString, ByteSlice};
use gix::status::plumbing::index_as_worktree::{Change as WtChange, EntryStatus};
use gix::status::plumbing::index_as_worktree_with_renames::{Entry as WtEntry, VisitEntry};
use xxhash_rust::xxh3::Xxh3Default;

use crate::repo::{GitError, ObjectId, Repo};

/// How untracked files are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Untracked {
    /// A directory with only untracked contents is one entry (git's default, `-unormal`).
    #[default]
    Collapsed,
    /// Every untracked file (`-uall`).
    Files,
    /// No untracked files and no directory walk (`-uno`): cheapest.
    None,
}

/// How submodules are checked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Submodules {
    /// Only whether the submodule's checked-out commit differs from the recorded one
    /// (`diff.ignoreSubmodules=dirty`): no scan of the submodule's files, no filters.
    #[default]
    CommitOnly,
    /// Also report a submodule with modified or untracked files as modified (git's default;
    /// runs a status inside each submodule).
    Full,
    /// Never report submodules.
    Ignore,
}

/// Status options.
#[derive(Clone, Debug)]
pub struct StatusOptions {
    /// Untracked files.
    pub untracked: Untracked,
    /// Submodules.
    pub submodules: Submodules,
    /// Detect staged renames (`HEAD` → index) as git does by default (`status.renames`).
    pub staged_renames: bool,
    /// Count ahead/behind commits up to this many each way (0: don't count).
    pub ahead_behind_limit: u32,
    /// Threads for the tracked-file check (`None`: gitoxide's default, all cores).
    pub threads: Option<usize>,
}

impl Default for StatusOptions {
    fn default() -> Self {
        StatusOptions {
            untracked: Untracked::Collapsed,
            submodules: Submodules::CommitOnly,
            staged_renames: true,
            ahead_behind_limit: 10_000,
            threads: None,
        }
    }
}

/// What `HEAD` is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// On a branch.
    Branch {
        /// Short name (`main`, `feature/x`).
        name: String,
        /// Its commit.
        commit: ObjectId,
    },
    /// A commit, no branch.
    Detached {
        /// The commit.
        commit: ObjectId,
    },
    /// A branch without commits yet (fresh `git init`).
    Unborn {
        /// Short name.
        name: String,
    },
}

impl Head {
    /// The branch name, if on a branch (born or not).
    pub fn branch(&self) -> Option<&str> {
        match self {
            Head::Branch { name, .. } | Head::Unborn { name } => Some(name),
            Head::Detached { .. } => None,
        }
    }

    /// The commit, if there is one.
    pub fn commit(&self) -> Option<ObjectId> {
        match self {
            Head::Branch { commit, .. } | Head::Detached { commit } => Some(*commit),
            Head::Unborn { .. } => None,
        }
    }
}

/// The branch's upstream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    /// Short name of the remote-tracking branch (`origin/main`).
    pub name: String,
    /// Commits on the branch not on the upstream, and the reverse; `None` when the
    /// upstream ref does not exist (deleted on the remote and pruned: "gone").
    pub ahead_behind: Option<(u32, u32)>,
    /// A count reached [`StatusOptions::ahead_behind_limit`] (shown as "10000+").
    pub capped: bool,
}

/// An operation in progress (git's own state files).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    /// `git merge` stopped.
    Merge,
    /// `git rebase` (interactive or not) stopped.
    Rebase,
    /// `git cherry-pick` stopped.
    CherryPick,
    /// `git revert` stopped.
    Revert,
    /// `git bisect` running.
    Bisect,
    /// `git am` stopped.
    ApplyMailbox,
}

/// A change on one side (`HEAD` → index, or index → worktree).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// New on this side.
    Added,
    /// Content or mode changed.
    Modified,
    /// Gone on this side.
    Deleted,
    /// Moved (staged renames only); the entry's `orig_path` is the source.
    Renamed,
    /// Copied (staged); `orig_path` is the source.
    Copied,
    /// File ↔ symlink ↔ submodule.
    TypeChanged,
}

/// What kind of entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EntryKind {
    /// A file in the index.
    Tracked,
    /// A file not in the index (and not ignored).
    Untracked,
    /// A directory whose non-ignored contents are all untracked ([`Untracked::Collapsed`]).
    UntrackedDir,
    /// Unmerged paths after a conflicted merge, rebase or cherry-pick.
    Conflicted(Conflict),
    /// A submodule (its `unstaged` is `Modified` when its checkout differs).
    Submodule,
}

/// Who changed what in a conflict (git's porcelain `DD`, `AU`, `UD`, `UA`, `DU`, `AA`,
/// `UU`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Conflict {
    /// `DD`
    BothDeleted,
    /// `AU`
    AddedByUs,
    /// `UD`
    DeletedByThem,
    /// `UA`
    AddedByThem,
    /// `DU`
    DeletedByUs,
    /// `AA`
    BothAdded,
    /// `UU`
    BothModified,
}

/// One summary state per file, for the file tree and the changes list, in display
/// priority (a directory shows its highest-priority descendant).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileState {
    /// Changed only in a way the other states do not describe.
    Modified,
    /// Renamed or copied (staged).
    Renamed,
    /// File ↔ symlink.
    TypeChanged,
    /// New file, staged.
    Added,
    /// Not tracked.
    Untracked,
    /// Deleted (staged or in the worktree).
    Deleted,
    /// Unmerged.
    Conflicted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    start: u32,
    len: u32,
}

#[derive(Clone, Copy, Debug)]
struct RawEntry {
    path: Span,
    orig: Option<Span>,
    staged: Option<Change>,
    unstaged: Option<Change>,
    kind: EntryKind,
}

/// One changed path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Repository-relative, `/`-separated.
    pub path: &'a BStr,
    /// The source of a staged rename or copy.
    pub orig_path: Option<&'a BStr>,
    /// `HEAD` → index (what `git commit` would record).
    pub staged: Option<Change>,
    /// Index → worktree (not staged yet).
    pub unstaged: Option<Change>,
    /// What kind of entry.
    pub kind: EntryKind,
}

impl Entry<'_> {
    /// One state for display.
    pub fn state(&self) -> FileState {
        match self.kind {
            EntryKind::Conflicted(_) => return FileState::Conflicted,
            EntryKind::Untracked | EntryKind::UntrackedDir => return FileState::Untracked,
            _ => {}
        }
        let sides = [self.unstaged, self.staged];
        if sides.contains(&Some(Change::Deleted)) {
            FileState::Deleted
        } else if sides.contains(&Some(Change::Added)) {
            FileState::Added
        } else if sides.contains(&Some(Change::TypeChanged)) {
            FileState::TypeChanged
        } else if sides.contains(&Some(Change::Renamed)) || sides.contains(&Some(Change::Copied)) {
            FileState::Renamed
        } else {
            FileState::Modified
        }
    }

    /// git's porcelain v1 `XY` code (`.` for no change: `M.`, `.M`, `??`, `UU`, …).
    pub fn xy(&self) -> [u8; 2] {
        let c = |c: Option<Change>| match c {
            None => b'.',
            Some(Change::Added) => b'A',
            Some(Change::Modified) => b'M',
            Some(Change::Deleted) => b'D',
            Some(Change::Renamed) => b'R',
            Some(Change::Copied) => b'C',
            Some(Change::TypeChanged) => b'T',
        };
        match self.kind {
            EntryKind::Untracked | EntryKind::UntrackedDir => *b"??",
            EntryKind::Conflicted(k) => match k {
                Conflict::BothDeleted => *b"DD",
                Conflict::AddedByUs => *b"AU",
                Conflict::DeletedByThem => *b"UD",
                Conflict::AddedByThem => *b"UA",
                Conflict::DeletedByUs => *b"DU",
                Conflict::BothAdded => *b"AA",
                Conflict::BothModified => *b"UU",
            },
            _ => [c(self.staged), c(self.unstaged)],
        }
    }
}

/// Counts for a status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Paths with staged changes.
    pub staged: u32,
    /// Paths with unstaged changes.
    pub unstaged: u32,
    /// Untracked entries (collapsed directories count once).
    pub untracked: u32,
    /// Conflicted paths.
    pub conflicted: u32,
}

/// A status snapshot. Immutable; published as `Arc<Status>`.
#[derive(Clone, Debug)]
pub struct Status {
    /// `HEAD`.
    pub head: Head,
    /// The branch's upstream, if configured.
    pub upstream: Option<Upstream>,
    /// An operation in progress.
    pub operation: Option<Operation>,
    /// Increases with every snapshot the engine produces.
    pub generation: u64,
    /// The index or `HEAD`'s tree changed since the previous snapshot: open documents
    /// should re-read their base ([`Repo::read_base`]; compare [`crate::Base::id`]).
    pub bases_changed: bool,
    entries: Vec<RawEntry>,
    arena: Vec<u8>,
}

impl Status {
    fn path(&self, s: Span) -> &BStr {
        self.arena[s.start as usize..(s.start + s.len) as usize].as_bstr()
    }

    fn entry(&self, e: &RawEntry) -> Entry<'_> {
        Entry {
            path: self.path(e.path),
            orig_path: e.orig.map(|s| self.path(s)),
            staged: e.staged,
            unstaged: e.unstaged,
            kind: e.kind,
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the working tree and index are clean (no entries).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// All entries, sorted by path.
    pub fn entries(&self) -> impl ExactSizeIterator<Item = Entry<'_>> + '_ {
        self.entries.iter().map(|e| self.entry(e))
    }

    /// The entry for exactly `path` (repository-relative).
    pub fn get(&self, path: &[u8]) -> Option<Entry<'_>> {
        self.find(path).ok().map(|i| self.entry(&self.entries[i]))
    }

    fn find(&self, path: &[u8]) -> Result<usize, usize> {
        self.entries
            .binary_search_by(|e| self.path(e.path).as_bytes().cmp(path))
    }

    /// The state of the file at `path`, including files inside a collapsed untracked
    /// directory. O(log n + depth).
    pub fn state_of(&self, path: &[u8]) -> Option<FileState> {
        if let Some(e) = self.get(path) {
            return Some(e.state());
        }
        // An untracked directory above it?
        let mut end = path.len();
        while let Some(slash) = path[..end].iter().rposition(|&b| b == b'/') {
            if let Ok(i) = self.find(&path[..slash])
                && self.entries[i].kind == EntryKind::UntrackedDir
            {
                return Some(FileState::Untracked);
            }
            end = slash;
        }
        None
    }

    /// The highest-priority state among entries under directory `dir` (repository-relative,
    /// no trailing `/`; empty for the whole tree), for folder decorations. O(log n + k).
    pub fn dir_state(&self, dir: &[u8]) -> Option<FileState> {
        if dir.is_empty() {
            return self.entries().map(|e| e.state()).max();
        }
        if let Some(e) = self.get(dir)
            && e.kind == EntryKind::UntrackedDir
        {
            return Some(FileState::Untracked);
        }
        if let Some(FileState::Untracked) = self.state_of(dir) {
            return Some(FileState::Untracked);
        }
        // Entries `dir/…` are contiguous in byte order.
        let from = self
            .entries
            .partition_point(|e| self.path(e.path).as_bytes() < dir);
        self.entries[from..]
            .iter()
            .map(|e| (self.path(e.path), e))
            .take_while(|(p, _)| p.starts_with(dir))
            .filter(|(p, _)| p.get(dir.len()) == Some(&b'/'))
            .map(|(_, e)| self.entry(e).state())
            .max()
    }

    /// Counts for a status bar.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for e in &self.entries {
            match e.kind {
                EntryKind::Untracked | EntryKind::UntrackedDir => c.untracked += 1,
                EntryKind::Conflicted(_) => c.conflicted += 1,
                _ => {
                    c.staged += u32::from(e.staged.is_some());
                    c.unstaged += u32::from(e.unstaged.is_some());
                }
            }
        }
        c
    }
}

/// What a refresh needs to re-read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refresh {
    /// Everything (first status, watcher overflow, configuration change).
    pub all: bool,
    /// `.git/index` was rewritten.
    pub index: bool,
    /// `HEAD`, the branch ref, `packed-refs`, or an operation's state files changed.
    pub head: bool,
    /// Remote-tracking refs changed (ahead/behind only).
    pub refs: bool,
    /// The whole worktree may have changed (a watcher overflow, `.gitignore` edits).
    pub worktree: bool,
    /// Worktree paths (repository-relative) that changed; ignored when `index` or `all`
    /// is set. A directory covers everything below it.
    pub paths: Vec<BString>,
}

impl Refresh {
    /// A full refresh.
    pub fn all() -> Refresh {
        Refresh {
            all: true,
            ..Default::default()
        }
    }

    /// Whether nothing needs refreshing.
    pub fn is_empty(&self) -> bool {
        !self.all
            && !self.index
            && !self.head
            && !self.refs
            && !self.worktree
            && self.paths.is_empty()
    }

    /// Merges `other` into `self`.
    pub fn merge(&mut self, other: Refresh) {
        self.all |= other.all;
        self.index |= other.index;
        self.head |= other.head;
        self.refs |= other.refs;
        self.worktree |= other.worktree;
        self.paths.extend(other.paths);
    }
}

/// Above this many changed paths a worktree refresh checks everything.
pub const MAX_PARTIAL_PATHS: usize = 256;

#[derive(Clone, Debug)]
struct Staged {
    path: BString,
    orig: Option<BString>,
    change: Change,
}

#[derive(Clone, Debug)]
pub(crate) struct Unstaged {
    pub(crate) path: BString,
    pub(crate) change: Option<Change>,
    pub(crate) kind: EntryKind,
}

/// What a refresh did (for tests, benchmarks and logs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RefreshStats {
    /// The index was read.
    pub index_read: bool,
    /// The index was rewritten with the same entries (another tool's `git status`).
    pub index_unchanged: bool,
    /// The `HEAD` tree was diffed against the index.
    pub tree_index: bool,
    /// The worktree was checked: `Some(n)` for `n` paths, `Some(0)` for everything.
    pub worktree: Option<usize>,
    /// Files whose stat data git would have refreshed (kept in memory instead).
    pub stat_updates: usize,
    /// Time reading `HEAD`, refs and the index (microseconds).
    pub read_us: u32,
    /// Time in the `HEAD`-tree-to-index diff (microseconds; runs alongside the worktree).
    pub tree_index_us: u32,
    /// Time in the worktree check (microseconds).
    pub worktree_us: u32,
    /// The untracked listing of a whole-worktree pass came from the project tree passed to
    /// [`StatusEngine::refresh_with_tree`] (P-02), not from a second directory walk.
    pub untracked_from_tree: bool,
    /// Directories the tree could not classify, walked by gix instead (pathspec-limited).
    pub scoped_dirs: usize,
    /// The index's stat data and timestamp came from the last session's save (P-03,
    /// ADR 0302): files that session already checked are not hashed again.
    pub stats_restored: bool,
}

fn micros(t: std::time::Instant) -> u32 {
    t.elapsed().as_micros().min(u32::MAX as u128) as u32
}

/// Computes status snapshots for one repository and keeps what the next refresh can
/// reuse. Not `Sync`; owned by the service thread (or a test).
pub struct StatusEngine {
    repo: Repo,
    local: gix::Repository,
    options: StatusOptions,
    index: Option<gix::index::File>,
    index_fp: u64,
    head: Option<Head>,
    head_tree: Option<ObjectId>,
    upstream: Option<Upstream>,
    operation: Option<Operation>,
    staged: Vec<Staged>,
    unstaged: Vec<Unstaged>,
    generation: u64,
    last: RefreshStats,
    saved_stats: Option<crate::statcache::SavedStats>,
}

impl StatusEngine {
    /// An engine; nothing is read until [`refresh`](Self::refresh).
    pub fn new(repo: &Repo, options: StatusOptions) -> StatusEngine {
        StatusEngine {
            local: repo.local(),
            repo: repo.clone(),
            options,
            index: None,
            index_fp: 0,
            head: None,
            head_tree: None,
            upstream: None,
            operation: None,
            staged: Vec::new(),
            unstaged: Vec::new(),
            generation: 0,
            last: RefreshStats::default(),
            saved_stats: None,
        }
    }

    /// Reads the stat data a previous session saved in `dir` ([`save_stats`]
    /// (Self::save_stats)); the first refresh uses it if `.git/index` is unchanged since.
    /// Returns whether a file was found. Call before the first refresh.
    pub fn load_stats(&mut self, dir: &Path) -> bool {
        self.saved_stats = crate::statcache::load(dir, self.repo.info());
        self.saved_stats.is_some()
    }

    /// Saves the index stat data this engine holds (see [`crate::statcache`]) in `dir`.
    /// Returns false, writing nothing, before the first refresh or for an index without a
    /// checksum.
    pub fn save_stats(&self, dir: &Path) -> std::io::Result<bool> {
        let Some(index) = &self.index else {
            return Ok(false);
        };
        match crate::statcache::encode(self.repo.info(), index, self.index_fp) {
            Some(bytes) => crate::statcache::store(dir, self.repo.info(), &bytes).map(|()| true),
            None => Ok(false),
        }
    }

    /// The repository.
    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    /// What the last refresh did.
    pub fn last_stats(&self) -> RefreshStats {
        self.last
    }

    /// Re-reads what `what` says changed and returns the new snapshot.
    pub fn refresh(&mut self, what: &Refresh) -> Result<Status, GitError> {
        self.refresh_impl(what, None)
    }

    /// [`refresh`](Self::refresh), taking untracked files from ide-fs's walk of the
    /// working tree instead of walking it again (ticket P-02, ADR 0263). `tree` must be a
    /// walk of the repository's top level with git's ignore rules (ide-fs's defaults); if
    /// it is not usable (another root, truncated, different ignore settings,
    /// case-insensitive matching) this is exactly [`refresh`](Self::refresh). Scoped
    /// refreshes (watcher paths) do not need the tree and ignore it. The result equals
    /// [`refresh`](Self::refresh)'s when the tree is current.
    pub fn refresh_with_tree(
        &mut self,
        what: &Refresh,
        tree: &ide_fs::ProjectTree,
    ) -> Result<Status, GitError> {
        self.refresh_impl(what, Some(tree))
    }

    fn refresh_impl(
        &mut self,
        what: &Refresh,
        tree: Option<&ide_fs::ProjectTree>,
    ) -> Result<Status, GitError> {
        let mut stats = RefreshStats::default();
        let t_read = std::time::Instant::now();
        let first = self.index.is_none() || self.head.is_none();
        let all = what.all || first;
        let mut bases_changed = all;
        if all {
            // Configuration may have changed (status.renames, core.excludesFile, …).
            self.local = self.repo.local();
        }
        if all || what.head || what.refs {
            self.read_head()?;
        }
        let new_tree = self.head_tree_id()?;
        let tree_changed = all || new_tree != self.head_tree;
        self.head_tree = new_tree;
        let mut index_changed = false;
        let mut extra_paths: Vec<BString> = Vec::new();
        if all || what.index {
            stats.index_read = true;
            let mut index = self.local.open_index().or_else(|_| {
                Ok::<_, GitError>(gix::index::File::from_state(
                    gix::index::State::new(self.local.object_hash()),
                    self.local.index_path(),
                ))
            })?;
            let fp = fingerprint(&index);
            if let Some(saved) = self.saved_stats.take() {
                stats.stats_restored = saved.apply(&mut index, fp);
            }
            index_changed = all || fp != self.index_fp;
            stats.index_unchanged = !index_changed;
            self.index_fp = fp;
            if !index_changed && let Some(old) = &self.index {
                // Same entries, but a command that restores files (`git stash`,
                // `git checkout -- f`, `git reset --hard`) records new stat data for the
                // files it wrote: re-check exactly those. A `git status` refresh records
                // the stat data we already hold in memory, so it adds nothing.
                restat_paths(old, &index, &mut extra_paths);
            }
            // The same file as the one held (same checksum): keep the held copy, which
            // adds what this session checked. Otherwise git's own refreshed stat data is
            // at least as good as ours.
            let same_file = self.index.as_ref().is_some_and(|held| {
                held.checksum().is_some() && held.checksum() == index.checksum()
            });
            if !same_file {
                self.index = Some(index);
            }
        }
        bases_changed |= index_changed || tree_changed;
        stats.read_us = micros(t_read);
        let run_tree = tree_changed || index_changed;
        let merged;
        let what_paths: &[BString] = if extra_paths.is_empty() {
            &what.paths
        } else {
            extra_paths.extend(what.paths.iter().cloned());
            extra_paths.sort();
            extra_paths.dedup();
            merged = extra_paths;
            &merged
        };
        let whole =
            all || index_changed || what.worktree || what_paths.iter().any(|p| p.is_empty());
        let paths: Option<&[BString]> = if whole {
            None
        } else if !what_paths.is_empty() && what_paths.len() <= MAX_PARTIAL_PATHS {
            Some(what_paths)
        } else if !what_paths.is_empty() {
            None
        } else {
            Some(&[])
        };
        let run_worktree = !matches!(paths, Some(p) if p.is_empty());
        if run_tree || run_worktree {
            self.compute(
                run_tree,
                if run_worktree { paths } else { Some(&[]) },
                tree,
                &mut stats,
            )?;
        }
        if all || what.head || what.refs {
            self.upstream = self.read_upstream()?;
            self.operation = operation(&self.local);
        }
        self.generation += 1;
        self.last = stats;
        Ok(self.snapshot(bases_changed))
    }

    fn head_tree_id(&self) -> Result<Option<ObjectId>, GitError> {
        Ok(match self.head.as_ref().and_then(Head::commit) {
            Some(c) => Some(
                self.local
                    .find_commit(c)?
                    .tree_id()
                    .map_err(|e| GitError::new(e.to_string()))?
                    .detach(),
            ),
            None => None,
        })
    }

    fn read_head(&mut self) -> Result<(), GitError> {
        let head = self.local.head()?;
        let name = head
            .referent_name()
            .map(|n| n.shorten().to_str_lossy().into_owned());
        let detached = head.is_detached();
        drop(head);
        // `head_id` peels symbolic refs and tags to the commit.
        let commit = self.local.head_id().ok().map(|id| id.detach());
        let h = match (detached, name, commit) {
            (true, _, Some(commit)) => Head::Detached { commit },
            (_, Some(name), Some(commit)) => Head::Branch { name, commit },
            (_, Some(name), None) => Head::Unborn { name },
            (_, None, Some(commit)) => Head::Detached { commit },
            (_, None, None) => Head::Unborn {
                name: String::new(),
            },
        };
        self.head = Some(h);
        Ok(())
    }

    fn read_upstream(&self) -> Result<Option<Upstream>, GitError> {
        let Some(Head::Branch { commit, .. }) = &self.head else {
            return Ok(None);
        };
        let head = self.local.head()?;
        let Some(name) = head.referent_name() else {
            return Ok(None);
        };
        let Some(tracking) = self
            .local
            .branch_remote_tracking_ref_name(name, gix::remote::Direction::Fetch)
        else {
            return Ok(None);
        };
        let Ok(tracking) = tracking else {
            return Ok(None);
        };
        let short = tracking.as_ref().shorten().to_str_lossy().into_owned();
        let Some(mut r) = self.local.try_find_reference(tracking.as_ref())? else {
            return Ok(Some(Upstream {
                name: short,
                ahead_behind: None,
                capped: false,
            }));
        };
        let up = r.peel_to_id()?.detach();
        let limit = self.options.ahead_behind_limit;
        if limit == 0 {
            return Ok(Some(Upstream {
                name: short,
                ahead_behind: None,
                capped: false,
            }));
        }
        let (ahead, c1) = count_only_in(&self.local, *commit, up, limit)?;
        let (behind, c2) = count_only_in(&self.local, up, *commit, limit)?;
        Ok(Some(Upstream {
            name: short,
            ahead_behind: Some((ahead, behind)),
            capped: c1 || c2,
        }))
    }

    /// Runs the tree-index diff (if `tree`) and the index-worktree check limited to
    /// `paths` (`None`: everything; `Some([])`: skip) in parallel, and updates the cached
    /// halves.
    fn compute(
        &mut self,
        tree: bool,
        paths: Option<&[BString]>,
        project: Option<&ide_fs::ProjectTree>,
        stats: &mut RefreshStats,
    ) -> Result<(), GitError> {
        let index = self.index.as_ref().expect("index read before compute");
        let worktree = !matches!(paths, Some(p) if p.is_empty());
        let head_tree = self.head_tree;
        let renames = self.options.staged_renames;
        let sync = self.repo.clone();
        // Racy-git: what a whole pass finds clean was clean at its start (below).
        let pass_start = std::time::SystemTime::now();
        // A whole-worktree pass with a usable project tree: tracked files by gix (stat
        // check only), untracked files from the tree (P-02).
        let icase = || {
            self.local
                .config_snapshot()
                .boolean("core.ignoreCase")
                .unwrap_or(false)
        };
        let project = project.filter(|t| {
            paths.is_none()
                && worktree
                && self.options.untracked != Untracked::None
                && crate::untracked::usable(t, &self.repo.info().workdir, icase())
        });
        let (staged, wt) = std::thread::scope(|s| {
            let staged = tree.then(|| {
                s.spawn(|| -> Result<(Vec<Staged>, u32), GitError> {
                    let t = std::time::Instant::now();
                    let r = tree_index(&sync.local(), head_tree, index, renames)?;
                    Ok((r, micros(t)))
                })
            });
            let plan = project.map(|t| {
                let mode = self.options.untracked;
                s.spawn(move || {
                    crate::untracked::plan(t, &crate::untracked::index_paths(index), mode)
                })
            });
            let t = std::time::Instant::now();
            let wt = if worktree {
                Some(match plan {
                    Some(plan) => self.tree_worktree(index, plan, stats),
                    None => index_worktree(&self.local, index, paths.unwrap_or(&[]), &self.options),
                })
            } else {
                None
            };
            let wt_us = micros(t);
            let staged = staged.map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(GitError::new("tree-index status panicked")))
            });
            (staged, wt.map(|w| (w, wt_us)))
        });
        if let Some(staged) = staged {
            let (staged, us) = staged?;
            self.staged = staged;
            stats.tree_index = true;
            stats.tree_index_us = us;
        }
        if let Some((wt, us)) = wt {
            let mut wt = wt?;
            if let Some(index) = self.index.as_ref() {
                fix_collapsed(&self.local, index, &mut wt.items, &self.options)?;
                collapse_upward(index, &mut wt.items, &self.options);
            }
            stats.worktree_us = us;
            stats.worktree = Some(paths.map_or(0, <[BString]>::len));
            stats.stat_updates = wt.stat_updates.len();
            if let Some(index) = self.index.as_mut() {
                let entries = index.entries_mut();
                for (i, upd) in wt.stat_updates {
                    if let Some(e) = entries.get_mut(i) {
                        match upd {
                            Some(stat) => e.stat = stat,
                            None => e.stat.size = 0,
                        }
                    }
                }
                // Every entry was checked against the worktree after `pass_start`, with
                // its stat data updated where the content was unchanged: entries whose
                // files were last modified before then are clean while their stat data
                // matches (git sets the timestamp the same way when it writes the index).
                if paths.is_none() && std::time::SystemTime::from(index.timestamp()) < pass_start {
                    index.set_timestamp(pass_start.into());
                }
            }
            match paths {
                None => self.unstaged = wt.items,
                Some(paths) => merge_partial(&mut self.unstaged, wt.items, paths),
            }
        }
        Ok(())
    }

    /// The whole-worktree check with untracked files from the project tree: gix checks the
    /// tracked files while `plan` merges the tree with the index on another thread, then
    /// gix walks only the directories the tree could not classify.
    fn tree_worktree(
        &self,
        index: &gix::index::File,
        plan: std::thread::ScopedJoinHandle<'_, crate::untracked::Plan>,
        stats: &mut RefreshStats,
    ) -> Result<WorktreeOut, GitError> {
        let tracked_only = StatusOptions {
            untracked: Untracked::None,
            ..self.options.clone()
        };
        let tracked = index_worktree(&self.local, index, &[], &tracked_only);
        let plan = plan.join().unwrap_or(crate::untracked::Plan::Fallback);
        let crate::untracked::Plan::Tree { items, scoped } = plan else {
            return index_worktree(&self.local, index, &[], &self.options);
        };
        if scoped.len() > MAX_PARTIAL_PATHS {
            return index_worktree(&self.local, index, &[], &self.options);
        }
        let mut out = tracked?;
        stats.untracked_from_tree = true;
        stats.scoped_dirs = scoped.len();
        // Tracked results first, so on a path reported both ways (a tracked file replaced
        // by a directory) the tracked change is kept, as in the full walk's order.
        out.items.extend(items);
        if !scoped.is_empty() {
            let extra = index_worktree(&self.local, index, &scoped, &self.options)?;
            out.items.extend(
                extra
                    .items
                    .into_iter()
                    .filter(|e| matches!(e.kind, EntryKind::Untracked | EntryKind::UntrackedDir)),
            );
        }
        out.items.sort_by(|a, b| a.path.cmp(&b.path));
        out.items.dedup_by(|a, b| a.path == b.path);
        Ok(out)
    }

    fn snapshot(&self, bases_changed: bool) -> Status {
        let mut arena = Vec::new();
        let mut entries = Vec::with_capacity(self.staged.len() + self.unstaged.len());
        let push = |arena: &mut Vec<u8>, p: &BStr| {
            let start = arena.len() as u32;
            arena.extend_from_slice(p);
            Span {
                start,
                len: p.len() as u32,
            }
        };
        let (mut i, mut j) = (0, 0);
        while i < self.staged.len() || j < self.unstaged.len() {
            let a = self.staged.get(i);
            let b = self.unstaged.get(j);
            let ord = match (a, b) {
                (Some(a), Some(b)) => a.path.cmp(&b.path),
                (Some(_), None) => std::cmp::Ordering::Less,
                _ => std::cmp::Ordering::Greater,
            };
            let (path, orig, staged, unstaged, kind) = match ord {
                std::cmp::Ordering::Less => {
                    let a = a.expect("checked");
                    i += 1;
                    (
                        &a.path,
                        a.orig.as_ref(),
                        Some(a.change),
                        None,
                        EntryKind::Tracked,
                    )
                }
                std::cmp::Ordering::Greater => {
                    let b = b.expect("checked");
                    j += 1;
                    (&b.path, None, None, b.change, b.kind)
                }
                std::cmp::Ordering::Equal => {
                    let (a, b) = (a.expect("checked"), b.expect("checked"));
                    i += 1;
                    j += 1;
                    let staged = match b.kind {
                        EntryKind::Conflicted(_) => None,
                        _ => Some(a.change),
                    };
                    (&a.path, a.orig.as_ref(), staged, b.change, b.kind)
                }
            };
            let path = push(&mut arena, path.as_bstr());
            let orig = orig.map(|o| push(&mut arena, o.as_bstr()));
            entries.push(RawEntry {
                path,
                orig,
                staged,
                unstaged,
                kind,
            });
        }
        Status {
            head: self.head.clone().unwrap_or(Head::Unborn {
                name: String::new(),
            }),
            upstream: self.upstream.clone(),
            operation: self.operation,
            generation: self.generation,
            bases_changed,
            entries,
            arena,
        }
    }
}

/// Paths whose stat data differs between two indexes with the same entries (capped just
/// above [`MAX_PARTIAL_PATHS`]; more means "check everything").
fn restat_paths(old: &gix::index::File, new: &gix::index::File, out: &mut Vec<BString>) {
    let (ob, nb) = (old.path_backing(), new.path_backing());
    for (o, n) in old.entries().iter().zip(new.entries()) {
        if o.stat != n.stat {
            debug_assert_eq!(o.path_in(ob), n.path_in(nb));
            out.push(n.path_in(nb).to_owned());
            if out.len() > MAX_PARTIAL_PATHS {
                return;
            }
        }
    }
}

/// A fingerprint of everything in the index that status depends on, except stat data:
/// paths, object ids, modes, stages and flags.
fn fingerprint(index: &gix::index::File) -> u64 {
    let mut h = Xxh3Default::new();
    let paths = index.path_backing();
    for e in index.entries() {
        h.update(e.path_in(paths));
        h.update(&[0]);
        h.update(e.id.as_bytes());
        h.update(&e.mode.bits().to_le_bytes());
        h.update(&e.flags.bits().to_le_bytes());
    }
    h.update(&(index.entries().len() as u64).to_le_bytes());
    h.digest()
}

fn operation(repo: &gix::Repository) -> Option<Operation> {
    use gix::state::InProgress as P;
    Some(match repo.state()? {
        P::Merge => Operation::Merge,
        P::Rebase | P::RebaseInteractive => Operation::Rebase,
        P::CherryPick | P::CherryPickSequence => Operation::CherryPick,
        P::Revert | P::RevertSequence => Operation::Revert,
        P::Bisect => Operation::Bisect,
        P::ApplyMailbox | P::ApplyMailboxRebase => Operation::ApplyMailbox,
    })
}

/// Commits reachable from `from` but not from `hidden`, up to `limit`.
fn count_only_in(
    repo: &gix::Repository,
    from: ObjectId,
    hidden: ObjectId,
    limit: u32,
) -> Result<(u32, bool), GitError> {
    if from == hidden {
        return Ok((0, false));
    }
    let walk = repo
        .rev_walk([from])
        .with_hidden([hidden])
        .all()
        .map_err(|e| GitError::new(e.to_string()))?;
    let mut n = 0u32;
    for c in walk {
        c.map_err(|e| GitError::new(e.to_string()))?;
        n += 1;
        if n >= limit {
            return Ok((n, true));
        }
    }
    Ok((n, false))
}

fn tree_index(
    repo: &gix::Repository,
    head_tree: Option<ObjectId>,
    index: &gix::index::File,
    renames: bool,
) -> Result<Vec<Staged>, GitError> {
    use gix::diff::index::ChangeRef as C;
    let tree = head_tree.unwrap_or_else(|| ObjectId::empty_tree(repo.object_hash()));
    let renames = if renames {
        gix::status::tree_index::TrackRenames::AsConfigured
    } else {
        gix::status::tree_index::TrackRenames::Disabled
    };
    let mut out = Vec::new();
    repo.tree_index_status(&tree, index, None, renames, |change, _, _| {
        let item = match change {
            C::Addition { location, .. } => Staged {
                path: location.into_owned(),
                orig: None,
                change: Change::Added,
            },
            C::Deletion { location, .. } => Staged {
                path: location.into_owned(),
                orig: None,
                change: Change::Deleted,
            },
            C::Modification {
                location,
                previous_entry_mode,
                entry_mode,
                ..
            } => Staged {
                path: location.into_owned(),
                orig: None,
                change: if type_of(previous_entry_mode) != type_of(entry_mode) {
                    Change::TypeChanged
                } else {
                    Change::Modified
                },
            },
            C::Rewrite {
                source_location,
                location,
                copy,
                ..
            } => Staged {
                path: location.into_owned(),
                orig: Some(source_location.into_owned()),
                change: if copy {
                    Change::Copied
                } else {
                    Change::Renamed
                },
            },
        };
        out.push(item);
        Ok(std::ops::ControlFlow::Continue(()))
    })?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn type_of(m: gix::index::entry::Mode) -> u8 {
    use gix::index::entry::Mode as M;
    if m.contains(M::SYMLINK) && !m.contains(M::DIR) {
        1
    } else if m.contains(M::COMMIT) {
        2
    } else {
        0
    }
}

struct WorktreeOut {
    items: Vec<Unstaged>,
    /// `(entry index, new stat or None for "set size to 0")`.
    stat_updates: Vec<(usize, Option<gix::index::entry::Stat>)>,
}

struct Collect {
    items: Vec<Unstaged>,
    stat_updates: Vec<(usize, Option<gix::index::entry::Stat>)>,
}

impl<'index> VisitEntry<'index> for Collect {
    type ContentChange = ();
    type SubmoduleStatus = gix::submodule::Status;

    fn visit_entry(&mut self, entry: WtEntry<'index, (), gix::submodule::Status>) {
        match entry {
            WtEntry::Modification {
                rela_path,
                status,
                entry_index,
                entry,
                ..
            } => {
                let submodule = entry.mode.contains(gix::index::entry::Mode::COMMIT);
                let (change, kind) = match status {
                    EntryStatus::Conflict { summary, .. } => {
                        (None, EntryKind::Conflicted(conflict(summary)))
                    }
                    EntryStatus::NeedsUpdate(stat) => {
                        self.stat_updates.push((entry_index, Some(stat)));
                        return;
                    }
                    EntryStatus::IntentToAdd => (Some(Change::Added), EntryKind::Tracked),
                    EntryStatus::Change(c) => match c {
                        WtChange::Removed => (Some(Change::Deleted), EntryKind::Tracked),
                        WtChange::Type { .. } => (Some(Change::TypeChanged), EntryKind::Tracked),
                        WtChange::Modification {
                            set_entry_stat_size_zero,
                            ..
                        } => {
                            if set_entry_stat_size_zero {
                                self.stat_updates.push((entry_index, None));
                            }
                            (Some(Change::Modified), EntryKind::Tracked)
                        }
                        WtChange::SubmoduleModification(s) => {
                            if s.is_dirty() == Some(false) {
                                return;
                            }
                            (Some(Change::Modified), EntryKind::Submodule)
                        }
                    },
                };
                let kind = if submodule && kind == EntryKind::Tracked {
                    EntryKind::Submodule
                } else {
                    kind
                };
                self.items.push(Unstaged {
                    path: rela_path.to_owned(),
                    change,
                    kind,
                });
            }
            WtEntry::DirectoryContents { entry, .. } => {
                if entry.status != gix::dir::entry::Status::Untracked {
                    return;
                }
                let kind = match entry.disk_kind {
                    Some(gix::dir::entry::Kind::Directory | gix::dir::entry::Kind::Repository) => {
                        EntryKind::UntrackedDir
                    }
                    _ => EntryKind::Untracked,
                };
                self.items.push(Unstaged {
                    path: entry.rela_path,
                    change: None,
                    kind,
                });
            }
            WtEntry::Rewrite { .. } => {}
        }
    }
}

fn conflict(c: gix::status::plumbing::index_as_worktree::Conflict) -> Conflict {
    use gix::status::plumbing::index_as_worktree::Conflict as C;
    match c {
        C::BothDeleted => Conflict::BothDeleted,
        C::AddedByUs => Conflict::AddedByUs,
        C::DeletedByThem => Conflict::DeletedByThem,
        C::AddedByThem => Conflict::AddedByThem,
        C::DeletedByUs => Conflict::DeletedByUs,
        C::BothAdded => Conflict::BothAdded,
        C::BothModified => Conflict::BothModified,
    }
}

fn index_worktree(
    repo: &gix::Repository,
    index: &gix::index::File,
    paths: &[BString],
    options: &StatusOptions,
) -> Result<WorktreeOut, GitError> {
    use gix::dir::walk::EmissionMode;
    let dirwalk = match options.untracked {
        Untracked::None => None,
        mode => Some(
            repo.dirwalk_options()?
                .emit_untracked(if mode == Untracked::Files {
                    EmissionMode::Matching
                } else {
                    EmissionMode::CollapseDirectory
                })
                .emit_ignored(None)
                .emit_tracked(false)
                .emit_pruned(false)
                .emit_empty_directories(false)
                .emit_collapsed(None)
                .empty_patterns_match_prefix(false),
        ),
    };
    let wt_options = gix::status::index_worktree::Options {
        sorting: None,
        dirwalk_options: dirwalk,
        rewrites: None,
        thread_limit: options
            .threads
            .or(gix::status::index_worktree::Options::default().thread_limit),
    };
    let ignore = match options.submodules {
        Submodules::CommitOnly => gix::submodule::config::Ignore::Dirty,
        Submodules::Full => gix::submodule::config::Ignore::None,
        Submodules::Ignore => gix::submodule::config::Ignore::All,
    };
    let submodule = gix::status::index_worktree::BuiltinSubmoduleStatus::new(
        repo.clone().into_sync(),
        gix::status::Submodule::Given {
            ignore,
            check_dirty: true,
        },
    )?;
    // `:(literal)` so `[`, `*` and `?` in file names are not globs.
    let patterns: Vec<BString> = paths
        .iter()
        .map(|p| {
            let mut s = BString::from(":(literal)");
            s.extend_from_slice(p);
            s
        })
        .collect();
    let mut collect = Collect {
        items: Vec::new(),
        stat_updates: Vec::new(),
    };
    let interrupt = AtomicBool::new(false);
    repo.index_worktree_status(
        index,
        patterns,
        &mut collect,
        gix::status::plumbing::index_as_worktree::traits::FastEq,
        submodule,
        &mut gix::progress::Discard,
        &interrupt,
        wt_options,
    )?;
    let mut items = collect.items;
    items.sort_by(|a, b| a.path.cmp(&b.path));
    items.dedup_by(|a, b| a.path == b.path);
    Ok(WorktreeOut {
        items,
        stat_updates: collect.stat_updates,
    })
}

fn has_index_entries_under(index: &gix::index::File, dir: &BStr) -> bool {
    let mut prefix = dir.to_owned();
    prefix.push(b'/');
    index
        .prefixed_entries_range(prefix.as_bstr())
        .is_some_and(|r| !r.is_empty())
}

/// git never collapses a directory that has index entries below it (e.g. all its tracked
/// files were deleted and new ones created); gix's walk can. Such entries are replaced by
/// their untracked files, collapsed again at the highest directory without index entries.
fn fix_collapsed(
    repo: &gix::Repository,
    index: &gix::index::File,
    items: &mut Vec<Unstaged>,
    options: &StatusOptions,
) -> Result<(), GitError> {
    let wrong: Vec<BString> = items
        .iter()
        .filter(|e| {
            e.kind == EntryKind::UntrackedDir && has_index_entries_under(index, e.path.as_bstr())
        })
        .map(|e| e.path.clone())
        .collect();
    if wrong.is_empty() {
        return Ok(());
    }
    items.retain(|e| !wrong.contains(&e.path));
    let files_opts = StatusOptions {
        untracked: Untracked::Files,
        ..options.clone()
    };
    let expanded = index_worktree(repo, index, &wrong, &files_opts)?;
    let collapse = options.untracked == Untracked::Collapsed;
    for e in expanded.items {
        if e.kind != EntryKind::Untracked {
            continue;
        }
        let mut path = e.path.clone();
        let mut kind = EntryKind::Untracked;
        if collapse {
            // Highest ancestor (below the wrongly collapsed one) without index entries.
            let base = wrong
                .iter()
                .find(|w| under(&e.path, w))
                .map_or(0, |w| w.len() + 1);
            let mut at = base;
            while let Some(slash) = e.path[at..].iter().position(|&b| b == b'/') {
                let dir = e.path[..at + slash].as_bstr();
                if !has_index_entries_under(index, dir) {
                    path = dir.to_owned();
                    kind = EntryKind::UntrackedDir;
                    break;
                }
                at += slash + 1;
            }
        }
        items.push(Unstaged {
            path,
            change: None,
            kind,
        });
    }
    items.sort_by(|a, b| a.path.cmp(&b.path));
    items.dedup_by(|a, b| a.path == b.path);
    Ok(())
}

/// git lists an untracked folder as `dir/` whatever it holds, nested repositories and
/// linked worktrees included; gix's walk stops at a nested repository and lists it (and the
/// files beside it) instead of the folder above (`.worktrees/b` for git's `.worktrees/`).
/// In [`Untracked::Collapsed`] mode each untracked entry is replaced by its highest
/// ancestor folder without index entries, if it has one (ADR 1162). A folder with index
/// entries below it is never collapsed (git's rule, as in [`fix_collapsed`]).
fn collapse_upward(index: &gix::index::File, items: &mut Vec<Unstaged>, options: &StatusOptions) {
    if options.untracked != Untracked::Collapsed {
        return;
    }
    let mut changed = false;
    for e in items.iter_mut() {
        if !matches!(e.kind, EntryKind::Untracked | EntryKind::UntrackedDir) {
            continue;
        }
        let mut at = 0;
        while let Some(slash) = e.path[at..].iter().position(|&b| b == b'/') {
            let dir = e.path[..at + slash].as_bstr();
            if !has_index_entries_under(index, dir) {
                let dir = dir.to_owned();
                e.path = dir;
                e.kind = EntryKind::UntrackedDir;
                changed = true;
                break;
            }
            at += slash + 1;
        }
    }
    if changed {
        items.sort_by(|a, b| a.path.cmp(&b.path));
        items.dedup_by(|a, b| a.path == b.path);
    }
}

/// Whether `path` is `scope` or below it.
fn under(path: &[u8], scope: &[u8]) -> bool {
    path.starts_with(scope) && (path.len() == scope.len() || path[scope.len()] == b'/')
}

/// Replaces the cached worktree items under `paths` with `fresh`.
fn merge_partial(cache: &mut Vec<Unstaged>, fresh: Vec<Unstaged>, paths: &[BString]) {
    cache.retain(|e| !paths.iter().any(|p| under(&e.path, p)));
    cache.extend(fresh);
    cache.sort_by(|a, b| a.path.cmp(&b.path));
    // A collapsed untracked directory and an item inside it: keep the directory.
    let mut out: Vec<Unstaged> = Vec::with_capacity(cache.len());
    for e in cache.drain(..) {
        if let Some(last) = out.last()
            && (last.path == e.path
                || (last.kind == EntryKind::UntrackedDir && under(&e.path, &last.path)))
        {
            continue;
        }
        out.push(e);
    }
    *cache = out;
}

/// Turns changed worktree paths (absolute) into [`Refresh::paths`]: repository-relative,
/// a path inside a collapsed untracked directory widened to that directory (so it can
/// collapse or disappear), paths covered by another one dropped. `status` is the latest
/// snapshot.
pub fn scope_paths(status: Option<&Status>, repo: &Repo, abs: &[impl AsRef<Path>]) -> Vec<BString> {
    let mut out: Vec<BString> = Vec::with_capacity(abs.len());
    for p in abs {
        let Some(rel) = repo.rel_path(p.as_ref()) else {
            continue;
        };
        if rel.is_empty() {
            // The top level itself: everything.
            out.clear();
            out.push(rel);
            return out;
        }
        let mut scope = rel;
        if let Some(st) = status {
            let mut end = scope.len();
            while let Some(slash) = scope[..end].iter().rposition(|&b| b == b'/') {
                if let Some(e) = st.get(&scope[..slash])
                    && e.kind == EntryKind::UntrackedDir
                {
                    scope.truncate(slash);
                    break;
                }
                end = slash;
            }
        }
        out.push(scope);
    }
    out.sort();
    out.dedup();
    // Drop paths covered by another one.
    let mut kept: Vec<BString> = Vec::with_capacity(out.len());
    for p in out {
        if kept.last().is_some_and(|k| under(&p, k)) {
            continue;
        }
        kept.push(p);
    }
    kept
}

/// Shared, immutable snapshot type the service publishes.
pub type SharedStatus = Arc<Status>;
