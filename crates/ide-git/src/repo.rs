//! Repository discovery and read-only object access (ADR 0220, 0223).
//!
//! Invariants:
//! - Nothing here writes to the repository or the working tree: no index refresh, no lock
//!   files, no object writes (`tests/no_writes.rs`).
//! - No process is started: `git` is never run, and external filter drivers
//!   (`filter.<name>.clean/smudge/process`, e.g. git-lfs) are removed from the in-memory
//!   configuration unless [`OpenOptions::filter_drivers`] allows them. Built-in conversions
//!   (`eol`, `core.autocrlf`, `ident`, `working-tree-encoding`) still apply.
//! - Repository-relative paths are `/`-separated bytes, as git stores them.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gix::bstr::{BStr, BString, ByteSlice};

use crate::markers::BaseLines;

pub use gix::ObjectId;

/// An error from the repository layer, flattened to a message (the GUI only shows it),
/// with a [`ErrorKind`] for the cases the GUI words differently (C-09b).
#[derive(Debug, Clone)]
pub struct GitError {
    message: String,
    kind: ErrorKind,
}

/// What went wrong, where the GUI has something specific to say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ErrorKind {
    /// Anything else (the message says it).
    #[default]
    Other,
    /// No usable `git` program was found, or it is older than [`crate::cli::MIN_VERSION`].
    GitMissing,
    /// The command ran longer than its timeout and was stopped.
    TimedOut,
    /// The user cancelled the command.
    Cancelled,
    /// Signing the commit failed (gpg, gpgsm or ssh-keygen, or their prompt).
    Signing,
    /// `git commit` found nothing staged.
    NothingToCommit,
    /// The file, the index or `HEAD` changed since the diff the request was made from.
    Stale,
    /// An untrusted folder's own git config names a program Iridis cannot neutralise.
    Untrusted,
    /// `index.lock` exists: another git is running, or a killed one left it (JB-18).
    IndexLocked,
}

impl GitError {
    /// An error with `message` ([`ErrorKind::Other`]).
    pub fn new(message: impl Into<String>) -> GitError {
        GitError {
            message: message.into(),
            kind: ErrorKind::Other,
        }
    }

    pub(crate) fn with_kind(kind: ErrorKind, message: impl Into<String>) -> GitError {
        GitError {
            message: message.into(),
            kind,
        }
    }

    /// The message.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// What kind of failure.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for GitError {}

impl From<gix::Error> for GitError {
    fn from(e: gix::Error) -> GitError {
        GitError::new(e.to_string())
    }
}

/// How a repository is opened.
#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    /// Allow external filter drivers configured in git config (`filter.<name>.clean`,
    /// `smudge`, `process`; git-lfs installs one globally). Off by default: running them
    /// starts processes from configuration, which an untrusted project must not do
    /// (ADR 0131), and they are slow. Without them a file under such a filter compares as
    /// its raw bytes: an LFS file whose stat data changed shows as modified until git
    /// refreshes the index.
    pub filter_drivers: bool,
    /// Directories discovery does not search above (git's `GIT_CEILING_DIRECTORIES`).
    pub ceiling_dirs: Vec<PathBuf>,
}

/// What discovery found for a project root.
#[derive(Debug)]
pub enum Discovery {
    /// The root is not inside a git repository.
    NoRepository,
    /// The root is inside a bare repository (no working tree: no status).
    Bare {
        /// The repository directory.
        git_dir: PathBuf,
    },
    /// A repository with a working tree.
    Found(Repo),
}

/// How the working tree is attached to its repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoKind {
    /// An ordinary checkout (`.git` is a directory, or a `gitdir:` file pointing to a
    /// separate git directory, as `git init --separate-git-dir` makes).
    Main,
    /// A linked worktree (`git worktree add`): private `HEAD` and index, shared refs.
    LinkedWorktree,
    /// A submodule checkout whose repository lives in the superproject's `.git/modules`.
    Submodule,
}

/// Where everything is.
#[derive(Clone, Debug)]
pub struct RepoInfo {
    /// The working tree's top level.
    pub workdir: PathBuf,
    /// The repository directory of this working tree (`.git`, or `.git/worktrees/<name>`).
    pub git_dir: PathBuf,
    /// The shared repository directory (refs, objects, config); equals `git_dir` except for
    /// linked worktrees.
    pub common_dir: PathBuf,
    /// How the working tree is attached.
    pub kind: RepoKind,
    /// `.git` in the working tree is a `gitdir:` file rather than a directory.
    pub gitdir_file: bool,
    /// The project root relative to the top level: `/`-separated, with a trailing `/`,
    /// empty when the root is the top level.
    pub project_prefix: String,
}

/// Which version a buffer is compared with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BaseSide {
    /// The staged version (what `git diff` compares with). The default.
    #[default]
    Index,
    /// The last commit (`git diff HEAD`).
    Head,
}

/// The base text of a file, ready for [`crate::LineMarkers`] and [`crate::diff`].
#[derive(Clone, Debug)]
pub struct Base {
    /// The blob's object id (compare to skip re-diffing when a refresh left it unchanged).
    pub id: ObjectId,
    /// Which side it came from.
    pub side: BaseSide,
    /// Lines in worktree form (after `eol`/`autocrlf` conversion, BOM removed).
    pub lines: Arc<BaseLines>,
    /// The worktree form started with a UTF-8 BOM, which `lines` leaves out (staging part
    /// of a file puts it back, C-09b).
    pub bom: bool,
}

/// The result of [`Repo::read_base`].
#[derive(Clone, Debug)]
pub enum BaseRead {
    /// A text base.
    Text(Base),
    /// The path has no version on that side (untracked, or added after `HEAD`).
    Missing,
    /// The path is conflicted in the index (no stage-0 entry).
    Conflicted,
    /// Not a regular file (symlink, submodule).
    NotAFile,
    /// Binary content (a NUL byte in the first 8,000 bytes, git's rule) or larger than
    /// [`MAX_BASE_BYTES`].
    Binary,
}

/// Largest base blob read for markers or a diff.
pub const MAX_BASE_BYTES: u64 = 32 << 20;

/// A discovered repository with a working tree. Cheap to clone; `Send + Sync`.
#[derive(Clone)]
pub struct Repo {
    // Shared: the handle is about 1 KiB, and clones of `Repo` must stay cheap.
    inner: Arc<gix::ThreadSafeRepository>,
    info: Arc<RepoInfo>,
}

impl fmt::Debug for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Repo").field("info", &self.info).finish()
    }
}

impl Repo {
    /// Finds the repository that contains `project_root` (searching upwards, as git does),
    /// following a `.git` file (`gitdir: …`) to worktrees, submodules and separate git
    /// directories. Reads configuration, never writes, never runs a process.
    pub fn discover(project_root: &Path, options: &OpenOptions) -> Result<Discovery, GitError> {
        let up = || gix::discover::upwards::Options {
            ceiling_dirs: options.ceiling_dirs.clone(),
            ..Default::default()
        };
        let path = match gix::discover::upwards_opts(project_root, up()) {
            Ok((path, _trust)) => path,
            Err(e) => {
                use gix::discover::upwards::Error as E;
                return match e.downcast_any_ref::<E>() {
                    Some(
                        E::NoGitRepository { .. }
                        | E::NoGitRepositoryWithinCeiling { .. }
                        | E::NoGitRepositoryWithinFs { .. },
                    ) => Ok(Discovery::NoRepository),
                    _ => Err(e.into()),
                };
            }
        };
        if let gix::discover::repository::Path::Repository(git_dir) = &path {
            return Ok(Discovery::Bare {
                git_dir: git_dir.clone(),
            });
        }
        let mut repo = gix::ThreadSafeRepository::discover_opts(project_root, up(), |o, _| o)?
            .to_thread_local();
        if !options.filter_drivers {
            drop_filter_drivers(&mut repo)?;
        }
        let Some(workdir) = repo.workdir().map(Path::to_path_buf) else {
            return Ok(Discovery::Bare {
                git_dir: repo.git_dir().to_path_buf(),
            });
        };
        let kind = match repo.kind() {
            gix::repository::Kind::LinkedWorkTree => RepoKind::LinkedWorktree,
            gix::repository::Kind::Submodule => RepoKind::Submodule,
            gix::repository::Kind::Common => RepoKind::Main,
        };
        let gitdir_file = workdir.join(".git").is_file();
        let project_prefix = match project_root.strip_prefix(&workdir) {
            Ok(rel) => {
                let mut s = String::new();
                for c in rel.components() {
                    s.push_str(&c.as_os_str().to_string_lossy());
                    s.push('/');
                }
                s
            }
            Err(_) => String::new(),
        };
        let info = RepoInfo {
            git_dir: repo.git_dir().to_path_buf(),
            common_dir: repo.common_dir().to_path_buf(),
            workdir,
            kind,
            gitdir_file,
            project_prefix,
        };
        Ok(Discovery::Found(Repo {
            inner: Arc::new(repo.into_sync()),
            info: Arc::new(info),
        }))
    }

    /// Where everything is.
    pub fn info(&self) -> &RepoInfo {
        &self.info
    }

    /// A repository handle for the current thread.
    pub(crate) fn local(&self) -> gix::Repository {
        self.inner.to_thread_local()
    }

    /// `abs` relative to the top level, `/`-separated; `None` outside the working tree.
    pub fn rel_path(&self, abs: &Path) -> Option<BString> {
        let rel = abs.strip_prefix(&self.info.workdir).ok()?;
        let b = gix::path::into_bstr(rel).ok()?;
        Some(gix::path::to_unix_separators_on_windows(b).into_owned())
    }

    /// The absolute path of a repository-relative path.
    pub fn abs_path(&self, rel: &BStr) -> PathBuf {
        match gix::path::from_bstr(rel) {
            Ok(p) => self.info.workdir.join(p),
            Err(_) => self.info.workdir.join(rel.to_str_lossy().as_ref()),
        }
    }

    /// The base text of the file at `abs` on `side`, converted to worktree form (what a
    /// checkout would write), for change markers and diffs. Reads the index file (or the
    /// `HEAD` tree) and one blob.
    pub fn read_base(&self, abs: &Path, side: BaseSide) -> Result<BaseRead, GitError> {
        let Some(rel) = self.rel_path(abs) else {
            return Ok(BaseRead::Missing);
        };
        let repo = self.local();
        let found = match side {
            BaseSide::Index => {
                let index = repo.index_or_empty()?;
                let mut conflicted = false;
                let mut hit = None;
                if let Some(range) = index.entry_range(rel.as_bstr()) {
                    for e in &index.entries()[range] {
                        if e.stage_raw() == 0 {
                            hit = Some((e.id, e.mode));
                        } else {
                            conflicted = true;
                        }
                    }
                }
                match hit {
                    Some((id, mode)) => Some((
                        id,
                        mode == gix::index::entry::Mode::FILE
                            || mode == gix::index::entry::Mode::FILE_EXECUTABLE,
                    )),
                    None if conflicted => return Ok(BaseRead::Conflicted),
                    None => None,
                }
            }
            BaseSide::Head => {
                let Ok(tree) = repo.head_tree() else {
                    return Ok(BaseRead::Missing);
                };
                let rel_path = gix::path::from_bstr(rel.as_bstr())?;
                tree.lookup_entry_by_path(rel_path)?
                    .map(|e| (e.object_id(), e.mode().is_blob()))
            }
        };
        let Some((id, is_file)) = found else {
            return Ok(BaseRead::Missing);
        };
        if !is_file {
            return Ok(BaseRead::NotAFile);
        }
        let header = repo.find_header(id)?;
        if header.size() > MAX_BASE_BYTES {
            return Ok(BaseRead::Binary);
        }
        let blob = repo.find_blob(id)?;
        let data = &blob.data;
        if is_binary(data) {
            return Ok(BaseRead::Binary);
        }
        let (mut pipeline, index) = repo.filter_pipeline(None)?;
        let bytes: Vec<u8> =
            match pipeline.convert_to_worktree(data, rel.as_bstr(), Default::default())? {
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(b) => {
                    b.to_vec()
                }
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(b) => {
                    b.to_vec()
                }
                gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(mut p) => {
                    // Only reachable when filter drivers are allowed.
                    let mut out = Vec::new();
                    if let gix::filter::plumbing::driver::apply::MaybeDelayed::Immediate(r) = &mut p
                    {
                        std::io::Read::read_to_end(r, &mut out)
                            .map_err(|e| GitError::new(e.to_string()))?;
                    } else {
                        return Ok(BaseRead::Binary);
                    }
                    out
                }
            };
        let (bytes, bom) = match bytes.strip_prefix(b"\xEF\xBB\xBF") {
            Some(rest) => (rest.to_vec(), true),
            None => (bytes, false),
        };
        // Whether git puts a LF and a CRLF text in the same form for this path: then the
        // markers compare lines whatever their endings, as `git diff` does (ADR 1138).
        let to_git = |p: &mut gix::filter::Pipeline<'_>, text: &[u8]| -> Option<Vec<u8>> {
            use gix::filter::plumbing::pipeline::convert::ToGitOutcome;
            let path = gix::path::from_bstr(rel.as_bstr()).ok()?.into_owned();
            match p.convert_to_git(text, &path, &index).ok()? {
                ToGitOutcome::Unchanged(_) => Some(text.to_vec()),
                ToGitOutcome::Buffer(b) => Some(b.to_vec()),
                ToGitOutcome::Process(_) => None,
            }
        };
        let probe = |p: &mut gix::filter::Pipeline<'_>, text: &[u8]| -> Option<Vec<u8>> {
            use gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome;
            let clean = to_git(p, text)?;
            match p
                .convert_to_worktree(&clean, rel.as_bstr(), Default::default())
                .ok()?
            {
                ToWorktreeOutcome::Unchanged(b) | ToWorktreeOutcome::Buffer(b) => Some(b.to_vec()),
                ToWorktreeOutcome::Process(_) => None,
            }
        };
        let lf = probe(&mut pipeline, b"a\nb\n");
        let mut eol_blind = lf.is_some() && lf == probe(&mut pipeline, b"a\r\nb\r\n");
        if eol_blind {
            // git's "safer autocrlf": with automatic conversion (`text=auto`, or
            // `core.autocrlf` and no `text` attribute) a file whose index blob has a CR is
            // not converted (ADR 1120). Automatic conversion also leaves a text with a
            // lone CR alone, which tells it from an explicit `text` or `eol`.
            let lone = b"a\rb\r\n";
            let auto = to_git(&mut pipeline, lone).is_some_and(|f| f == lone);
            if auto && self.index_blob_has_cr(rel.as_bstr()) {
                eol_blind = false;
            }
        }
        Ok(BaseRead::Text(Base {
            id,
            side,
            lines: Arc::new(BaseLines::with_eol(Arc::from(bytes), eol_blind)),
            bom,
        }))
    }
}

impl Repo {
    /// The stage-0 index entry of `rel`: its blob and mode (`0o100644`, `0o100755`, …).
    /// `Ok(None)` when the path is not in the index (or only as a conflict).
    pub fn index_entry(&self, rel: &BStr) -> Result<Option<(ObjectId, u32)>, GitError> {
        let repo = self.local();
        let index = repo.index_or_empty()?;
        let Some(range) = index.entry_range(rel) else {
            return Ok(None);
        };
        Ok(index.entries()[range]
            .iter()
            .find(|e| e.stage_raw() == 0)
            .map(|e| (e.id, e.mode.bits())))
    }

    /// Working-tree bytes of `rel` in checkout form: git's clean conversion, then its
    /// checkout conversion (`eol`, `core.autocrlf`, `ident`, `working-tree-encoding`).
    /// Under an end-of-line conversion git treats a LF and a CRLF file alike, so a file a
    /// tool rewrote with the other endings (`mix format` writes LF into a Windows CRLF
    /// checkout) differs from its base only where git says it does (JB-24). `None`: the
    /// bytes are already in that form, or a conversion failed (then they are used as read).
    pub fn checkout_form(&self, rel: &BStr, bytes: &[u8]) -> Option<Vec<u8>> {
        use gix::filter::plumbing::pipeline::convert::ToGitOutcome;
        let repo = self.local();
        let (mut pipeline, index) = repo.filter_pipeline(None).ok()?;
        let path = gix::path::from_bstr(rel).ok()?.into_owned();
        let clean: Vec<u8> = match pipeline.convert_to_git(bytes, &path, &index).ok()? {
            ToGitOutcome::Unchanged(_) => bytes.to_vec(),
            ToGitOutcome::Buffer(b) => b.to_vec(),
            // Only with filter drivers allowed: leave the bytes alone.
            ToGitOutcome::Process(_) => return None,
        };
        let out = pipeline
            .convert_to_worktree(&clean, rel, Default::default())
            .ok()?;
        let form: Vec<u8> = match out {
            gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Unchanged(b) => b.to_vec(),
            gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Buffer(b) => b.to_vec(),
            gix::filter::plumbing::pipeline::convert::ToWorktreeOutcome::Process(_) => return None,
        };
        (form != bytes).then_some(form)
    }

    /// Whether the stage-0 index blob of `rel` has a carriage return (git's
    /// `has_crlf_in_index`, which turns off `text=auto`/`core.autocrlf` normalisation for the
    /// file; JB-24). False when the path is not in the index or the blob cannot be read.
    pub fn index_blob_has_cr(&self, rel: &BStr) -> bool {
        let Ok(Some((id, _))) = self.index_entry(rel) else {
            return false;
        };
        let repo = self.local();
        repo.find_blob(id)
            .is_ok_and(|b| memchr::memchr(b'\r', &b.data).is_some())
    }

    /// Whether `HEAD` points at a commit (false on a branch with no commits yet).
    pub fn has_head(&self) -> bool {
        self.local().head_id().is_ok()
    }

    /// The full message of the `HEAD` commit (for Amend), `None` without one.
    pub fn head_message(&self) -> Option<String> {
        let repo = self.local();
        let commit = repo.head_commit().ok()?;
        let raw = commit.message_raw().ok()?;
        Some(raw.to_str_lossy().into_owned())
    }
}

/// git's binary heuristic: a NUL byte in the first 8,000 bytes.
pub(crate) fn is_binary(data: &[u8]) -> bool {
    memchr::memchr(0, &data[..data.len().min(8000)]).is_some()
}

/// Removes every `filter.<name>` section from the in-memory configuration (never written
/// back), so no clean/smudge/process driver can run.
fn drop_filter_drivers(repo: &mut gix::Repository) -> Result<(), GitError> {
    let names: Vec<Option<BString>> = repo
        .config_snapshot()
        .plumbing()
        .sections_by_name("filter")
        .into_iter()
        .flatten()
        .map(|s| s.header().subsection_name().map(ToOwned::to_owned))
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    let mut snap = repo.config_snapshot_mut();
    for name in &names {
        while snap
            .remove_section("filter", name.as_ref().map(|n| n.as_bstr()))
            .is_some()
        {}
    }
    snap.commit()?;
    Ok(())
}
