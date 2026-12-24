//! Trust store (spec §9.2, ticket C-01): which canonical project roots the user trusted, and
//! the [`TrustedProject`] capability every executing operation requires.
//!
//! **Invariant (G9): an untrusted project runs nothing.** It is enforced by construction:
//!
//! - A [`TrustedProject`] can only be obtained from a [`TrustStore`] (no public
//!   constructor), and only for a root the user trusted.
//! - [`crate::resolve`] runs a version manager or the toolchain only when its
//!   [`Request`](crate::Request) carries [`Trust::Trusted`] with a token covering the project
//!   (or [`Trust::NoProject`], which reads no project file). Otherwise it reads files only.
//! - A [`Toolchain`](crate::Toolchain) resolved without trust hands out no commands
//!   ([`Toolchain::command`](crate::Toolchain::command) returns `None`), so the Mix, test,
//!   formatter and runtime entry points built on it cannot start anything either; Expert's
//!   session start and the project probe ([`crate::project::probe`]) take the token itself.
//! - [`TrustStore::revoke`] marks every outstanding token revoked at once: spawns through it
//!   fail, toolchains holding it stop handing out commands, and the returned [`Revocation`]
//!   lists the runs to stop (the caller stops them through `ide-proc`).
//!
//! The store is one plain JSON file in the OS app-data directory ([`default_store_path`];
//! spec §8.6), written atomically. Roots are canonical ([`canonical_root`]): symlinks
//! resolved, Windows verbatim prefixes removed where that is lossless. A trusted root also
//! covers every directory below it (an umbrella child, a nested project); never above it.
//! Decisions: ADR 0130 (store, canonicalization, inheritance) and ADR 0131 (enforcement).

use std::fmt;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ide_proc::{
    AuditSnapshot, CommandSpec, JobState, OwnedProcess, PtyProcess, PtySize, RunId, Supervisor,
};
use serde::{Deserialize, Serialize};

use crate::toolchain::{ExplicitPaths, MethodConfig};

/// Store file schema written by this version.
const SCHEMA: u32 = 1;

/// The trust capability for one root. Cheap to clone; clones share revocation.
///
/// Invariants: only [`TrustStore`] creates it, for a canonical root the user trusted; once
/// revoked it never becomes valid again (trusting the root again issues a new token).
#[derive(Clone)]
pub struct TrustedProject {
    grant: Arc<Grant>,
}

struct Grant {
    root: PathBuf,
    revoked: AtomicBool,
    // Touched once per spawn and once per revoke; not a hot path (ide-mix is not hot).
    runs: Mutex<Vec<RunId>>,
}

impl TrustedProject {
    fn new(root: PathBuf) -> Self {
        Self {
            grant: Arc::new(Grant {
                root,
                revoked: AtomicBool::new(false),
                runs: Mutex::new(Vec::new()),
            }),
        }
    }

    /// The trusted canonical root.
    pub fn root(&self) -> &Path {
        &self.grant.root
    }

    /// False once the root's trust was revoked.
    pub fn is_valid(&self) -> bool {
        !self.grant.revoked.load(Ordering::Acquire)
    }

    /// `Ok` while valid; the error explains the revocation (for spawn errors and the UI).
    pub fn check(&self) -> Result<(), Revoked> {
        if self.is_valid() {
            Ok(())
        } else {
            Err(Revoked {
                root: self.grant.root.clone(),
            })
        }
    }

    /// True if the token is valid and `path` is the root or below it. `path` is
    /// canonicalized when it exists (so symlinked spellings match); otherwise compared as
    /// given after removing a Windows verbatim prefix.
    pub fn covers(&self, path: &Path) -> bool {
        self.is_valid() && is_within(&canonical_or_lexical(path), &self.grant.root)
    }

    /// Spawns `spec` through `sup` and records the run under this grant, so a later
    /// [`TrustStore::revoke`] lists it. Fails with [`io::ErrorKind::PermissionDenied`] after
    /// revocation (nothing is attempted, nothing reaches the audit log).
    pub fn spawn(&self, sup: &Supervisor, spec: &CommandSpec) -> io::Result<OwnedProcess> {
        self.check().map_err(io::Error::from)?;
        let p = sup.spawn(spec)?;
        self.note_run(p.run_id());
        Ok(p)
    }

    /// [`spawn`](Self::spawn) for a pseudo-terminal (IEx, terminal tabs).
    pub fn spawn_pty(
        &self,
        sup: &Supervisor,
        spec: &CommandSpec,
        size: PtySize,
    ) -> io::Result<PtyProcess> {
        self.check().map_err(io::Error::from)?;
        let p = sup.spawn_pty(spec, size)?;
        self.note_run(p.process().run_id());
        Ok(p)
    }

    /// Records a run started elsewhere for this project (for example by a crate that
    /// spawns through its own [`Supervisor`] after checking [`covers`](Self::covers)).
    pub fn note_run(&self, id: RunId) {
        let mut runs = self.grant.runs.lock().unwrap_or_else(|p| p.into_inner());
        runs.push(id);
    }

    /// Runs started through this grant so far, oldest first.
    pub fn runs(&self) -> Vec<RunId> {
        self.grant
            .runs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    fn revoke(&self) -> Vec<RunId> {
        self.grant.revoked.store(true, Ordering::Release);
        self.runs()
    }
}

impl PartialEq for TrustedProject {
    /// Same grant (not merely the same root: a re-trusted root issues a new grant).
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.grant, &other.grant)
    }
}

impl Eq for TrustedProject {}

impl fmt::Debug for TrustedProject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrustedProject")
            .field("root", &self.grant.root)
            .field("valid", &self.is_valid())
            .finish()
    }
}

/// A token was used after its root's trust was revoked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revoked {
    /// The root whose trust was revoked.
    pub root: PathBuf,
}

impl fmt::Display for Revoked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "trust for {} was revoked; trust the project again to run anything",
            self.root.display()
        )
    }
}

impl std::error::Error for Revoked {}

impl From<Revoked> for io::Error {
    fn from(r: Revoked) -> Self {
        io::Error::new(io::ErrorKind::PermissionDenied, r)
    }
}

/// What the store remembers about a trusted root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustRecord {
    /// Canonical root.
    pub root: PathBuf,
    /// When the user trusted it (second precision).
    pub trusted_at: SystemTime,
    /// The toolchain method chosen for this project, if the user picked one (spec §8.6
    /// "pinned-toolchain choices"); `None` means the global setting.
    pub toolchain: Option<MethodConfig>,
}

/// Result of [`TrustStore::revoke`]: the root is untrusted and every token for it is dead.
///
/// The caller stops the project's owned processes: the handles it holds for
/// [`Revocation::to_stop`]'s run IDs, through `ide-proc` (`OwnedProcess::stop`). The store
/// cannot stop them itself: it does not own the handles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revocation {
    /// The root whose trust was removed (may be an ancestor of the path passed to revoke).
    pub root: PathBuf,
    /// Runs started through the revoked grant, oldest first.
    pub runs: Vec<RunId>,
}

impl Revocation {
    /// Run IDs to stop: runs of the revoked grant still running, plus any other running job
    /// in `audit` whose working directory is inside the root (a process started for the
    /// project through a path that did not record itself under the grant). Sorted, unique.
    pub fn to_stop(&self, audit: &AuditSnapshot) -> Vec<RunId> {
        let mut out: Vec<RunId> = audit
            .iter()
            .filter(|r| r.state == JobState::Running)
            .filter(|r| {
                self.runs.contains(&r.run_id)
                    || r.cwd
                        .as_deref()
                        .is_some_and(|c| is_within(&canonical_or_lexical(c), &self.root))
            })
            .map(|r| r.run_id)
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Why a store operation failed.
#[derive(Debug)]
pub enum TrustError {
    /// Reading or writing the store file, or canonicalizing a root, failed.
    Io(io::Error),
    /// The store file is not valid JSON of a known schema. It is left untouched; see
    /// [`TrustStore::recover`].
    Corrupt {
        /// The store file.
        file: PathBuf,
        /// Parser message.
        message: String,
    },
    /// The store file was written by a newer Iridis (schema above this version's). It is
    /// left untouched and nothing can be trusted until the newer version is used again or
    /// the file is moved away.
    NewerSchema {
        /// The store file.
        file: PathBuf,
        /// Its schema number.
        schema: u32,
    },
    /// The root is not an existing directory.
    NotADirectory(PathBuf),
    /// The canonical root is not valid Unicode, so it cannot be stored (JSON strings).
    NonUnicode(PathBuf),
}

impl fmt::Display for TrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "trust store: {e}"),
            Self::Corrupt { file, message } => {
                write!(f, "trust store {} is unreadable: {message}", file.display())
            }
            Self::NewerSchema { file, schema } => write!(
                f,
                "trust store {} was written by a newer Iridis (schema {schema})",
                file.display()
            ),
            Self::NotADirectory(p) => write!(f, "{} is not a folder", p.display()),
            Self::NonUnicode(p) => write!(
                f,
                "{} cannot be trusted: its path is not valid Unicode",
                p.display()
            ),
        }
    }
}

impl std::error::Error for TrustError {}

impl From<io::Error> for TrustError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The set of trusted roots, backed by a file (or in memory for tests and previews).
///
/// Not internally synchronized: the IDE keeps one per process behind its own lock. Two IDE
/// processes share the file: every mutation re-reads it first (see [`reload`](Self::reload)),
/// so a root trusted or revoked by the other process is not lost by a write here.
#[derive(Debug)]
pub struct TrustStore {
    file: Option<PathBuf>,
    entries: Vec<Entry>,
    /// Revocations found by re-reading the file, not yet handed to the caller.
    external: Vec<Revocation>,
}

#[derive(Debug)]
struct Entry {
    record: TrustRecord,
    token: TrustedProject,
}

/// Per-user location of the store: `trust.json` in the app-data directory
/// (`%LOCALAPPDATA%\Iridis`, `~/Library/Application Support/Iridis`,
/// `$XDG_STATE_HOME/iridis` or `~/.local/state/iridis`). `None` without `HOME` /
/// `LOCALAPPDATA`.
pub fn default_store_path() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        env("LOCALAPPDATA")
            .or_else(|| env("APPDATA"))
            .map(|p| p.join("Iridis"))
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support/Iridis"))
    } else {
        env("XDG_STATE_HOME")
            .map(|p| p.join("iridis"))
            .or_else(|| env("HOME").map(|h| h.join(".local/state/iridis")))
    };
    dir.map(|d| d.join("trust.json"))
}

impl TrustStore {
    /// A store that is never persisted (tests, previews).
    pub fn in_memory() -> Self {
        Self {
            file: None,
            entries: Vec::new(),
            external: Vec::new(),
        }
    }

    /// Opens the store at `file`. A missing file is an empty store (created on the first
    /// [`trust`](Self::trust)). One read and parse; well under a millisecond for typical
    /// sizes.
    pub fn open(file: impl Into<PathBuf>) -> Result<Self, TrustError> {
        let file = file.into();
        let records = read_file(&file)?;
        Ok(Self {
            entries: records
                .into_iter()
                .map(|record| Entry {
                    token: TrustedProject::new(record.root.clone()),
                    record,
                })
                .collect(),
            file: Some(file),
            external: Vec::new(),
        })
    }

    /// Opens the store at [`default_store_path`].
    pub fn open_default() -> Result<Self, TrustError> {
        let file = default_store_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no app-data directory (HOME or LOCALAPPDATA is not set)",
            )
        })?;
        Self::open(file)
    }

    /// For a [`TrustError::Corrupt`] file: moves it aside to `trust.json.corrupt` (keeping
    /// the user's data for inspection) and opens an empty store. Every project is then
    /// untrusted until trusted again.
    pub fn recover(file: impl Into<PathBuf>) -> Result<Self, TrustError> {
        let file = file.into();
        if file.exists() {
            let aside = sibling(&file, "corrupt");
            std::fs::rename(&file, aside)?;
        }
        Self::open(file)
    }

    /// The backing file, if any.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// The token for `path` if it is a trusted root or inside one (the innermost trusted
    /// root wins). Canonicalizes `path` (a few syscalls); nothing else touches the disk.
    pub fn get(&self, path: &Path) -> Option<TrustedProject> {
        let p = canonical_or_lexical(path);
        self.entries
            .iter()
            .filter(|e| is_within(&p, &e.record.root))
            .max_by_key(|e| e.record.root.as_os_str().len())
            .map(|e| e.token.clone())
    }

    /// True if [`get`](Self::get) would return a token.
    pub fn is_trusted(&self, path: &Path) -> bool {
        self.get(path).is_some()
    }

    /// The record that makes `path` trusted, if any (for the UI: "trusted since ..., via
    /// <root>").
    pub fn record_for(&self, path: &Path) -> Option<&TrustRecord> {
        let p = canonical_or_lexical(path);
        self.entries
            .iter()
            .filter(|e| is_within(&p, &e.record.root))
            .max_by_key(|e| e.record.root.as_os_str().len())
            .map(|e| &e.record)
    }

    /// All trusted roots, in the order they were trusted.
    pub fn records(&self) -> impl Iterator<Item = &TrustRecord> {
        self.entries.iter().map(|e| &e.record)
    }

    /// Trusts the canonical form of `root` (an existing directory) and persists it.
    /// Returns its token; if the exact root was already trusted, the existing token
    /// (`toolchain`, when given, replaces the stored choice).
    pub fn trust(
        &mut self,
        root: &Path,
        toolchain: Option<MethodConfig>,
    ) -> Result<TrustedProject, TrustError> {
        let canon = canonical_root(root)?;
        if canon.to_str().is_none() {
            return Err(TrustError::NonUnicode(canon));
        }
        self.mutate(|entries| {
            if let Some(e) = entries.iter_mut().find(|e| e.record.root == canon) {
                if toolchain.is_some() {
                    e.record.toolchain = toolchain;
                }
                return e.token.clone();
            }
            let record = TrustRecord {
                root: canon.clone(),
                trusted_at: now_secs(),
                toolchain,
            };
            let token = TrustedProject::new(canon);
            entries.push(Entry {
                record,
                token: token.clone(),
            });
            token
        })
    }

    /// Records the toolchain choice for a trusted project (`None`: back to the global
    /// setting).
    pub fn set_toolchain(
        &mut self,
        project: &TrustedProject,
        toolchain: Option<MethodConfig>,
    ) -> Result<(), TrustError> {
        project.check().map_err(io::Error::from)?;
        let root = project.root().to_owned();
        self.mutate(|entries| {
            if let Some(e) = entries.iter_mut().find(|e| e.record.root == root) {
                e.record.toolchain = toolchain;
            }
        })
    }

    /// What [`revoke`](Self::revoke) would return for `path`, without revoking: for the
    /// confirmation ("this stops N processes"). `None` if `path` is not trusted.
    pub fn preview_revoke(&self, path: &Path) -> Option<Revocation> {
        let p = canonical_or_lexical(path);
        self.entries
            .iter()
            .filter(|e| is_within(&p, &e.record.root))
            .max_by_key(|e| e.record.root.as_os_str().len())
            .map(|e| Revocation {
                root: e.record.root.clone(),
                runs: e.token.runs(),
            })
    }

    /// Removes the trust that covers `path` (its own root, or the innermost trusted
    /// ancestor) and persists the change. Every token for that root is revoked before this
    /// returns. `Ok(None)` if `path` was not trusted.
    ///
    /// The caller must then stop the project's owned processes:
    /// [`Revocation::to_stop`] with the supervisor's audit log names them.
    pub fn revoke(&mut self, path: &Path) -> Result<Option<Revocation>, TrustError> {
        let Some(root) = self.record_for(path).map(|r| r.root.clone()) else {
            return Ok(None);
        };
        let removed = self.mutate(|entries| {
            entries
                .iter()
                .position(|e| e.record.root == root)
                .map(|i| entries.remove(i))
        })?;
        Ok(removed.map(|e| Revocation {
            root: e.record.root,
            runs: e.token.revoke(),
        }))
    }

    /// Re-reads the file (another IDE process may have changed it). Roots added there
    /// become trusted here; roots removed there are revoked here and returned, so the
    /// caller stops their processes as for [`revoke`](Self::revoke). Also returns such
    /// revocations noticed during earlier mutations (which re-read the file too). Tokens of
    /// unchanged roots stay valid. The IDE calls it when its window gains focus.
    pub fn reload(&mut self) -> Result<Vec<Revocation>, TrustError> {
        if let Some(file) = self.file.clone() {
            let disk = read_file(&file)?;
            self.merge(disk);
        }
        Ok(std::mem::take(&mut self.external))
    }

    fn merge(&mut self, disk: Vec<TrustRecord>) {
        let mut kept = Vec::with_capacity(disk.len());
        let mut old = std::mem::take(&mut self.entries);
        for record in disk {
            match old.iter().position(|e| e.record.root == record.root) {
                Some(i) => {
                    let mut e = old.swap_remove(i);
                    e.record = record;
                    kept.push(e);
                }
                None => kept.push(Entry {
                    token: TrustedProject::new(record.root.clone()),
                    record,
                }),
            }
        }
        for e in old {
            self.external.push(Revocation {
                root: e.record.root,
                runs: e.token.revoke(),
            });
        }
        self.entries = kept;
    }

    /// Re-read, apply `f`, write. Revocations the re-read finds are applied to their tokens
    /// at once and handed out by the next [`reload`](Self::reload).
    fn mutate<R>(&mut self, f: impl FnOnce(&mut Vec<Entry>) -> R) -> Result<R, TrustError> {
        if let Some(file) = self.file.clone() {
            let disk = read_file(&file)?;
            self.merge(disk);
        }
        let r = f(&mut self.entries);
        if let Some(file) = &self.file {
            write_file(file, self.entries.iter().map(|e| &e.record))?;
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------------------------------
// Canonical roots

/// The canonical form of an existing directory: absolute, `.`/`..` and symlinks resolved
/// (trust follows the target, so re-pointing a link at another folder does not carry trust
/// with it), Windows `\\?\` prefixes removed when the plain form names the same path, and
/// the Windows drive letter upper-cased. Case is otherwise kept as the OS reports it:
/// Windows and macOS return the on-disk case from canonicalization, so differently cased
/// spellings of one folder meet here without case-folding (which would be wrong on
/// case-sensitive volumes). See ADR 0130.
pub fn canonical_root(path: &Path) -> Result<PathBuf, TrustError> {
    let c = std::fs::canonicalize(path)?;
    if !c.is_dir() {
        return Err(TrustError::NotADirectory(path.to_owned()));
    }
    Ok(normalize(c))
}

/// Canonical form when the path exists. Otherwise the deepest existing ancestor's canonical
/// form with the rest appended, `.` and `..` applied (verbatim prefix removed): a link or a
/// `..` can't keep a path that does not exist yet inside a trusted folder it leaves
/// (`trusted/vendor/new` with `vendor` a link out of it; VSC-24, ADR 1152).
pub(crate) fn canonical_or_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    if let Ok(c) = std::fs::canonicalize(path) {
        return normalize(c);
    }
    let comps: Vec<Component<'_>> = path.components().collect();
    for i in (1..comps.len()).rev() {
        let prefix: PathBuf = comps[..i].iter().collect();
        let Ok(mut base) = std::fs::canonicalize(&prefix) else {
            continue;
        };
        for c in &comps[i..] {
            match c {
                Component::ParentDir => {
                    base.pop();
                }
                Component::Normal(n) => base.push(n),
                _ => {}
            }
        }
        return normalize(base);
    }
    normalize(path.to_owned())
}

/// `path` is `root` or below it (component-wise, so `/a/bc` is not inside `/a/b`).
pub(crate) fn is_within(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

fn normalize(p: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return p;
    }
    match p.to_str() {
        Some(s) => PathBuf::from(simplify_windows(s)),
        None => p,
    }
}

/// Windows path simplification as text, so it is testable on every OS:
/// `\\?\C:\x` → `C:\x`, `\\?\UNC\srv\share\x` → `\\srv\share\x`, drive letters upper-cased.
/// A verbatim path is kept verbatim when the plain form would mean something else (a
/// component ending in `.` or space, a reserved device name, or over 259 characters).
pub fn simplify_windows(s: &str) -> String {
    let (plain, verbatim) = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        (format!(r"\\{rest}"), true)
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            (rest.to_owned(), true)
        } else {
            return s.to_owned(); // \\?\Volume{...} and other device paths
        }
    } else {
        (s.to_owned(), false)
    };
    if verbatim && !plain_is_equivalent(&plain) {
        return s.to_owned();
    }
    upper_drive(plain)
}

fn upper_drive(mut s: String) -> String {
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_lowercase() && b[1] == b':' {
        s[..1].make_ascii_uppercase();
    }
    s
}

fn plain_is_equivalent(plain: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if plain.chars().count() >= 260 {
        return false;
    }
    plain.split('\\').skip(1).all(|c| {
        if c.is_empty() {
            return true;
        }
        let stem = c.split('.').next().unwrap_or(c);
        !(c.ends_with('.')
            || c.ends_with(' ')
            || c.contains('/')
            || RESERVED
                .iter()
                .any(|r| r.eq_ignore_ascii_case(stem.trim_end())))
    })
}

// ---------------------------------------------------------------------------------------
// File format (schema 1; ADR 0130)

#[derive(Serialize, Deserialize)]
struct FileV1 {
    schema: u32,
    #[serde(default)]
    roots: Vec<RootV1>,
}

#[derive(Serialize, Deserialize)]
struct RootV1 {
    root: String,
    /// Seconds since the Unix epoch.
    trusted_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    toolchain: Option<ToolchainV1>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "lowercase")]
enum ToolchainV1 {
    Auto,
    Inherited,
    Mise,
    Asdf,
    Explicit {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elixir: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        erl: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mix: Option<String>,
    },
}

impl ToolchainV1 {
    fn from_method(m: &MethodConfig) -> Self {
        let s = |p: &Option<PathBuf>| p.as_ref().map(|p| p.to_string_lossy().into_owned());
        match m {
            MethodConfig::Auto => Self::Auto,
            MethodConfig::Inherited => Self::Inherited,
            MethodConfig::Mise => Self::Mise,
            MethodConfig::Asdf => Self::Asdf,
            MethodConfig::Explicit(p) => Self::Explicit {
                elixir: s(&p.elixir),
                erl: s(&p.erl),
                mix: s(&p.mix),
            },
        }
    }

    fn into_method(self) -> MethodConfig {
        match self {
            Self::Auto => MethodConfig::Auto,
            Self::Inherited => MethodConfig::Inherited,
            Self::Mise => MethodConfig::Mise,
            Self::Asdf => MethodConfig::Asdf,
            Self::Explicit { elixir, erl, mix } => MethodConfig::Explicit(ExplicitPaths {
                elixir: elixir.map(PathBuf::from),
                erl: erl.map(PathBuf::from),
                mix: mix.map(PathBuf::from),
            }),
        }
    }
}

fn now_secs() -> SystemTime {
    let s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    UNIX_EPOCH + Duration::from_secs(s)
}

fn read_file(file: &Path) -> Result<Vec<TrustRecord>, TrustError> {
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let corrupt = |message: String| TrustError::Corrupt {
        file: file.to_owned(),
        message,
    };
    #[derive(Deserialize)]
    struct Head {
        schema: u32,
    }
    let head: Head = serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    if head.schema > SCHEMA {
        return Err(TrustError::NewerSchema {
            file: file.to_owned(),
            schema: head.schema,
        });
    }
    let f: FileV1 = serde_json::from_slice(&bytes).map_err(|e| corrupt(e.to_string()))?;
    Ok(f.roots
        .into_iter()
        .map(|r| TrustRecord {
            root: PathBuf::from(r.root),
            trusted_at: UNIX_EPOCH + Duration::from_secs(r.trusted_at),
            toolchain: r.toolchain.map(ToolchainV1::into_method),
        })
        .collect())
}

static TMP_SEQ: AtomicU32 = AtomicU32::new(0);

fn sibling(file: &Path, suffix: &str) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_owned();
    name.push(".");
    name.push(suffix);
    file.with_file_name(name)
}

/// Writes the store atomically: a temp file in the same directory, flushed to disk, then
/// renamed over the old file (`MoveFileExW` with replace on Windows). A crash leaves
/// either the old or the new file, never a torn one.
fn write_file<'a>(
    file: &Path,
    records: impl Iterator<Item = &'a TrustRecord>,
) -> Result<(), TrustError> {
    let doc = FileV1 {
        schema: SCHEMA,
        roots: records
            .map(|r| RootV1 {
                root: r.root.to_string_lossy().into_owned(),
                trusted_at: r
                    .trusted_at
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                toolchain: r.toolchain.as_ref().map(ToolchainV1::from_method),
            })
            .collect(),
    };
    let mut json = serde_json::to_vec_pretty(&doc).map_err(io::Error::other)?;
    json.push(b'\n');
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = sibling(
        file,
        &format!(
            "tmp.{}.{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ),
    );
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, file)?;
        #[cfg(unix)]
        if let Some(dir) = file.parent()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok::<(), io::Error>(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(result?)
}

#[cfg(test)]
mod tests;
