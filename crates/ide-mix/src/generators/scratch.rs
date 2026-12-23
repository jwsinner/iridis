//! The scratch copy a generator runs in (ADR 0510).
//!
//! ```text
//! <cache>/<folder>-<key>/            one per project (key: hash of the project path)
//!          ├── lock                  held while a preview uses it (one at a time)
//!          ├── mirror                what each copied file mirrors (below)
//!          └── w/<folder>/           the copy: the generator's working directory
//!              ├── lib/ … mix.exs    the project's sources, copied
//!              ├── deps/<dep>        → <project>/deps/<dep>             (link)
//!              └── _build/<env>/lib/
//!                  ├── <dep>         → <project>/_build/<env>/lib/<dep> (link)
//!                  └── <app>/        the scratch's own build of the project's apps
//! ```
//!
//! - **Sources are copied**, with `std::fs::copy`: a clone on APFS (`clonefile`) and on
//!   Btrfs/XFS (`copy_file_range` reflinks), an in-kernel copy elsewhere. The copy is kept
//!   between previews and brought up to date file by file: a file whose project stat
//!   (length, mtime) and scratch stat are what the `mirror` file recorded is not copied
//!   again; files the last preview created are removed.
//! - **Dependencies are linked, not copied**: each `deps/<dep>` and each compiled
//!   `_build/<env>/lib/<dep>` is a symbolic link (Windows: a directory symlink, else a
//!   copy) to the project's. Generators read them; Mix finds them compiled, so nothing is
//!   rebuilt. A dependency the generator fetches or compiles itself (Igniter's
//!   `deps.get`) lands in the scratch's own folders, never in the project's.
//! - **The project's own build stays in the scratch**: Mix stores the project's absolute
//!   path in its manifest and rebuilds a moved project in full (Elixir 1.19.2 adds
//!   `--no-check-cwd`, which generators do not pass), so the first preview that compiles
//!   pays one build, and later ones compile only what changed (Mix compares content).
//! - **Left out:** `.git` and `node_modules` anywhere; `_build`, `deps`, `doc`, `cover`,
//!   `.elixir_ls`, `.expert` and `.lexical` in the project root and in umbrella apps.
//!   Generators write sources; none of these.
//! - **Secrets are copied for the run only** (ADR 1005): `.env`, `.env.*`, `.envrc` and
//!   `*.secret.exs` are copied afresh by every prepare, are never recorded in `mirror`, and
//!   are deleted when the [`Scratch`] is dropped (the preview's change set already holds
//!   any bytes a generator wrote to them). Their paths are listed in `secrets` first, so
//!   copies left by a crash mid-preview are deleted by the next prepare of any project.
//! - The working directory is two levels below the cache entry, so a `mix.exs` Mix might
//!   look for above the project (`../../mix.exs`, the umbrella check) is ours, and absent.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::hash::{Hash as _, Hasher as _};
use std::io::{self, BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Folders never copied, anywhere in the tree.
const SKIP_ANYWHERE: &[&str] = &[".git", "node_modules"];

/// Folders not copied in a Mix project root (the project's, or an umbrella app's).
const SKIP_IN_MIX_ROOT: &[&str] = &[
    "_build",
    "deps",
    "doc",
    "cover",
    ".elixir_ls",
    ".expert",
    ".lexical",
];

/// Whether a project file holds secrets by its name (a dotenv file, direnv's `.envrc`, or
/// Phoenix's `config/*.secret.exs`): the scratch keeps a copy only while a preview runs.
pub fn holds_secrets(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name == ".env" || name.starts_with(".env.") || name == ".envrc" || name.ends_with(".secret.exs")
}

/// A scratch entry unused for this long is removed by the next [`Scratch::prepare`].
pub const STALE_AFTER: Duration = Duration::from_secs(14 * 24 * 3600);

/// How long [`Scratch::prepare`] retries a held lock before it reports [`ScratchError::Busy`].
const LOCK_WAIT: Duration = Duration::from_millis(250);

/// Why the scratch copy could not be prepared.
#[derive(Debug)]
pub enum ScratchError {
    /// Another preview of this project holds it.
    Busy,
    /// Reading the project or writing the copy.
    Io(io::Error),
}

impl std::fmt::Display for ScratchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => f.write_str("another preview of this project is running"),
            Self::Io(e) => write!(f, "preparing the scratch copy failed: {e}"),
        }
    }
}

impl From<io::Error> for ScratchError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// What [`Scratch::prepare`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupStats {
    /// Project files mirrored.
    pub files: usize,
    /// Of those, copied this time (the rest were up to date).
    pub copied: usize,
    /// Of the copied, files that hold secrets ([`holds_secrets`]): copied for every run.
    pub secrets: usize,
    /// Bytes copied.
    pub bytes: u64,
    /// Scratch files removed (made by the last preview, or gone from the project).
    pub removed: usize,
    /// Links to the project's `deps/` and `_build/<env>/lib/` entries.
    pub links: usize,
    /// Dependency folders copied because a link could not be made (Windows without the
    /// symlink privilege).
    pub copied_dirs: usize,
    /// The copy did not exist yet.
    pub fresh: bool,
    /// Wall time.
    pub elapsed: Duration,
}

/// What a copied file mirrors: the project file's stat when it was copied and the
/// scratch file's stat right after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mirror {
    pub(crate) len: u64,
    pub(crate) mtime: Option<SystemTime>,
    pub(crate) scratch_len: u64,
    pub(crate) scratch_mtime: Option<SystemTime>,
}

/// A prepared scratch copy, locked for one preview. The lock is released on drop; the copy
/// stays for the next preview.
#[derive(Debug)]
pub struct Scratch {
    project: PathBuf,
    entry: PathBuf,
    dir: PathBuf,
    mix_env: String,
    /// Every mirrored file (relative path with `/`) as it was after the sync.
    pub(crate) base: BTreeMap<String, Mirror>,
    stats: SetupStats,
    _lock: File,
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Before the lock is released (fields drop after this).
        remove_secrets(&self.entry, &self.dir);
    }
}

/// Deletes the secret copies an entry lists in `secrets`, then the list.
fn remove_secrets(entry: &Path, dir: &Path) {
    let list = entry.join("secrets");
    let Ok(text) = fs::read_to_string(&list) else {
        return;
    };
    for rel in text.lines().filter(|l| !l.is_empty()) {
        let _ = fs::remove_file(dir.join(rel));
    }
    let _ = fs::remove_file(&list);
}

/// What the walk found.
#[derive(Default)]
pub(crate) struct Walk {
    /// Files and symlinks: relative path → (metadata of the entry itself).
    pub(crate) files: BTreeMap<String, fs::Metadata>,
    /// Directories (relative), parents before children.
    pub(crate) dirs: BTreeSet<String>,
}

/// Walks `root` with the exclusions above. Symlinks are entries, never followed.
pub(crate) fn walk(root: &Path) -> io::Result<Walk> {
    let mut w = Walk::default();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        let mix_root = dir.join("mix.exs").is_file();
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if rel.is_empty() => return Err(e),
            // A folder that vanished or cannot be read mid-walk: skip it.
            Err(_) => continue,
        };
        for e in rd {
            let e = e?;
            let name = e.file_name();
            let name_s = name.to_string_lossy();
            let ft = e.file_type()?;
            let r = if rel.is_empty() {
                name_s.to_string()
            } else {
                format!("{rel}/{name_s}")
            };
            if ft.is_dir() {
                if SKIP_ANYWHERE.contains(&name_s.as_ref())
                    || (mix_root && SKIP_IN_MIX_ROOT.contains(&name_s.as_ref()))
                {
                    continue;
                }
                w.dirs.insert(r.clone());
                stack.push((e.path(), r));
            } else {
                // Files and symlinks (to files or folders).
                let meta = fs::symlink_metadata(e.path())?;
                w.files.insert(r, meta);
            }
        }
    }
    Ok(w)
}

fn key_of(project: &Path) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    project.as_os_str().hash(&mut h);
    let folder = project.file_name().map_or_else(
        || "project".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    // Keep the folder readable and short; the hash makes it unique.
    let folder: String = folder
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(40)
        .collect();
    format!("{folder}-{:016x}", h.finish())
}

fn mtime_ns(t: Option<SystemTime>) -> i128 {
    match t {
        None => i128::MIN,
        Some(t) => match t.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        },
    }
}

fn from_ns(n: i128) -> Option<SystemTime> {
    if n == i128::MIN {
        return None;
    }
    let d = Duration::from_nanos(n.unsigned_abs() as u64);
    if n >= 0 {
        SystemTime::UNIX_EPOCH.checked_add(d)
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(d)
    }
}

/// The `mirror` file: one line per file, `len mtime scratch_len scratch_mtime path`.
fn read_mirror(p: &Path) -> BTreeMap<String, Mirror> {
    let mut m = BTreeMap::new();
    let Ok(f) = File::open(p) else { return m };
    for line in io::BufReader::new(f).lines().map_while(Result::ok) {
        let mut it = line.splitn(5, ' ');
        let (Some(a), Some(b), Some(c), Some(d), Some(path)) =
            (it.next(), it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        let (Ok(len), Ok(mt), Ok(slen), Ok(smt)) = (
            a.parse::<u64>(),
            b.parse::<i128>(),
            c.parse::<u64>(),
            d.parse::<i128>(),
        ) else {
            continue;
        };
        m.insert(
            path.to_owned(),
            Mirror {
                len,
                mtime: from_ns(mt),
                scratch_len: slen,
                scratch_mtime: from_ns(smt),
            },
        );
    }
    m
}

fn write_mirror(p: &Path, m: &BTreeMap<String, Mirror>) -> io::Result<()> {
    let tmp = p.with_extension("tmp");
    let mut f = io::BufWriter::new(File::create(&tmp)?);
    for (path, e) in m {
        writeln!(
            f,
            "{} {} {} {} {path}",
            e.len,
            mtime_ns(e.mtime),
            e.scratch_len,
            mtime_ns(e.scratch_mtime)
        )?;
    }
    f.into_inner().map_err(io::IntoInnerError::into_error)?;
    fs::rename(tmp, p)
}

/// Removes a file or a symlink (to a file or a folder), never following it.
fn remove_entry(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Ok(()) => Ok(()),
        // A directory symlink on Windows, or a real directory.
        Err(_) if fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) => {
            fs::remove_dir(p)
        }
        Err(_) if fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) => fs::remove_dir_all(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Links `dst` to the folder `src` (a symlink; on Windows a directory symlink, falling
/// back to a copy). Returns true if it copied.
fn link_dir(src: &Path, dst: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(src, dst).map(|()| false)
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(src, dst) {
            Ok(()) => Ok(false),
            Err(_) => copy_tree(src, dst).map(|()| true),
        }
    }
}

#[cfg(windows)]
fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// Whether `dst` is a symlink to `src`.
fn links_to(dst: &Path, src: &Path) -> bool {
    fs::read_link(dst).is_ok_and(|t| t == src)
}

/// Copies a symlink as a symlink.
fn copy_symlink(src: &Path, dst: &Path) -> io::Result<()> {
    let target = fs::read_link(src)?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, dst)
    }
    #[cfg(windows)]
    {
        if fs::metadata(src).is_ok_and(|m| m.is_dir()) {
            std::os::windows::fs::symlink_dir(target, dst)
        } else {
            std::os::windows::fs::symlink_file(target, dst)
        }
    }
}

impl Scratch {
    /// Brings the scratch copy of `project` (canonical) under `cache` up to date and locks
    /// it. `mix_env` is the environment the generator runs in (its `_build/<env>/lib`
    /// entries are linked). Blocking: run it on a worker.
    pub fn prepare(project: &Path, cache: &Path, mix_env: &str) -> Result<Scratch, ScratchError> {
        let t0 = Instant::now();
        fs::create_dir_all(cache)?;
        sweep(cache, STALE_AFTER);
        let entry = cache.join(key_of(project));
        fs::create_dir_all(&entry)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(entry.join("lock"))?;
        // `flock` is shared with a child between `fork` and `exec`, so a lock just released
        // can look held for a moment while another thread spawns a process: retry briefly.
        let until = Instant::now() + LOCK_WAIT;
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(fs::TryLockError::WouldBlock) => return Err(ScratchError::Busy),
                Err(fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        // The lock file's mtime is the entry's last use (for the sweep).
        let _ = lock.set_modified(SystemTime::now());
        let folder = project
            .file_name()
            .map_or_else(|| "project".into(), |n| n.to_owned());
        let dir = entry.join("w").join(folder);
        let mut stats = SetupStats {
            fresh: !dir.exists(),
            ..SetupStats::default()
        };
        fs::create_dir_all(&dir)?;
        let old = read_mirror(&entry.join("mirror"));
        let src = walk(project)?;
        let have = walk(&dir)?;
        // Scratch files that are not (or no longer) project files: the last preview's
        // output, or files deleted from the project.
        for rel in have.files.keys() {
            if !src.files.contains_key(rel) {
                remove_entry(&dir.join(rel))?;
                stats.removed += 1;
            }
        }
        for rel in have.dirs.iter().rev() {
            if !src.dirs.contains(rel) {
                let p = dir.join(rel);
                if src.files.contains_key(rel) {
                    // The project has a file where the scratch has a folder.
                    fs::remove_dir_all(&p)?;
                } else {
                    let _ = fs::remove_dir_all(&p);
                }
            }
        }
        for rel in &src.dirs {
            let p = dir.join(rel);
            match fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => {}
                Ok(_) => {
                    remove_entry(&p)?;
                    fs::create_dir(&p)?;
                }
                Err(_) => fs::create_dir_all(&p)?,
            }
        }
        // Listed before they are copied, so a crash cannot leave a copy nobody deletes.
        let secrets: Vec<&String> = src.files.keys().filter(|r| holds_secrets(r)).collect();
        stats.secrets = secrets.len();
        if !secrets.is_empty() {
            let mut list = String::new();
            for r in &secrets {
                list.push_str(r);
                list.push('\n');
            }
            fs::write(entry.join("secrets"), list)?;
        }
        let mut base = BTreeMap::new();
        for (rel, meta) in &src.files {
            let from = project.join(rel);
            let to = dir.join(rel);
            let (len, mtime) = (meta.len(), meta.modified().ok());
            let cur = fs::symlink_metadata(&to).ok();
            let up_to_date = match (old.get(rel).filter(|_| !holds_secrets(rel)), &cur) {
                (Some(m), Some(c)) => {
                    m.len == len
                        && m.mtime == mtime
                        && m.scratch_len == c.len()
                        && m.scratch_mtime == c.modified().ok()
                        && c.file_type().is_symlink() == meta.file_type().is_symlink()
                }
                _ => false,
            };
            if !up_to_date {
                if cur.is_some() {
                    remove_entry(&to)?;
                }
                if meta.file_type().is_symlink() {
                    copy_symlink(&from, &to)?;
                } else {
                    fs::copy(&from, &to)?;
                    stats.bytes += len;
                }
                stats.copied += 1;
            }
            let c = fs::symlink_metadata(&to)?;
            base.insert(
                rel.clone(),
                Mirror {
                    len,
                    mtime,
                    scratch_len: c.len(),
                    scratch_mtime: c.modified().ok(),
                },
            );
        }
        stats.files = base.len();
        let kept: BTreeMap<String, Mirror> = base
            .iter()
            .filter(|(r, _)| !holds_secrets(r))
            .map(|(r, m)| (r.clone(), *m))
            .collect();
        write_mirror(&entry.join("mirror"), &kept)?;
        link_deps(project, &dir, mix_env, &mut stats)?;
        stats.elapsed = t0.elapsed();
        Ok(Scratch {
            project: project.to_path_buf(),
            entry,
            dir,
            mix_env: mix_env.to_owned(),
            base,
            stats,
            _lock: lock,
        })
    }

    /// The copy (the generator's working directory, or its umbrella root).
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The project it mirrors.
    pub fn project(&self) -> &Path {
        &self.project
    }

    /// The cache entry (`<cache>/<folder>-<key>`).
    pub fn entry(&self) -> &Path {
        &self.entry
    }

    /// `MIX_ENV` it was linked for.
    pub fn mix_env(&self) -> &str {
        &self.mix_env
    }

    /// The scratch's build directory for its environment (the job queue's lane key).
    pub fn build_dir(&self) -> PathBuf {
        self.dir.join("_build").join(&self.mix_env)
    }

    /// What preparing did.
    pub fn stats(&self) -> &SetupStats {
        &self.stats
    }

    /// Rewrites the scratch path in a line of output to the project's (generators print
    /// paths relative to their working directory, Igniter and stack traces absolute ones).
    pub fn display_line(&self, line: &str) -> String {
        let d = self.dir.to_string_lossy();
        if line.contains(d.as_ref()) {
            line.replace(d.as_ref(), &self.project.to_string_lossy())
        } else {
            line.to_owned()
        }
    }
}

/// Links `deps/<dep>` and `_build/<env>/lib/<dep>` (the project's compiled dependencies)
/// into the copy, removing links that no longer match.
fn link_deps(project: &Path, dir: &Path, env: &str, stats: &mut SetupStats) -> io::Result<()> {
    let names = |p: &Path| -> BTreeSet<String> {
        fs::read_dir(p)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .filter(|n| !n.starts_with('.'))
                    .collect()
            })
            .unwrap_or_default()
    };
    let deps = names(&project.join("deps"));
    let pairs = [
        (project.join("deps"), dir.join("deps"), deps.clone()),
        (
            project.join("_build").join(env).join("lib"),
            dir.join("_build").join(env).join("lib"),
            // Only dependencies: the project's own apps are built in the scratch.
            names(&project.join("_build").join(env).join("lib"))
                .intersection(&deps)
                .cloned()
                .collect(),
        ),
    ];
    for (from, to, want) in pairs {
        fs::create_dir_all(&to)?;
        for have in names(&to) {
            let p = to.join(&have);
            let is_link = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
            // Keep a link that is right, and the scratch's own folders (its build of the
            // project, or a dependency a generator fetched) unless the project now has it.
            if want.contains(&have) {
                if is_link && links_to(&p, &from.join(&have)) {
                    continue;
                }
                remove_entry(&p)?;
            } else if is_link {
                remove_entry(&p)?;
            }
        }
        for name in &want {
            let p = to.join(name);
            if fs::symlink_metadata(&p).is_ok() {
                continue;
            }
            if link_dir(&from.join(name), &p)? {
                stats.copied_dirs += 1;
            } else {
                stats.links += 1;
            }
        }
    }
    Ok(())
}

/// Removes cache entries not used for `older` (their lock's mtime), skipping locked ones.
fn sweep(cache: &Path, older: Duration) {
    let Ok(rd) = fs::read_dir(cache) else { return };
    let now = SystemTime::now();
    for e in rd.flatten() {
        let lock = e.path().join("lock");
        let Ok(m) = fs::metadata(&lock) else { continue };
        // Secret copies a crash left behind (an entry in use deletes its own on drop).
        if e.path().join("secrets").is_file()
            && let Ok(f) = File::open(&lock)
            && f.try_lock().is_ok()
        {
            let w = e.path().join("w");
            if let Some(dir) = fs::read_dir(&w).ok().and_then(|mut d| d.next()?.ok()) {
                remove_secrets(&e.path(), &dir.path());
            }
            drop(f);
        }
        let old = m
            .modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > older);
        if !old {
            continue;
        }
        let Ok(f) = File::open(&lock) else { continue };
        if f.try_lock().is_ok() {
            drop(f);
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn project(d: &TempDir) -> PathBuf {
        d.write("p/mix.exs", "defmodule P.MixProject do end\n");
        d.write("p/lib/p.ex", "defmodule P do end\n");
        d.write("p/config/config.exs", "import Config\n");
        d.write("p/deps/phoenix/mix.exs", "phoenix\n");
        d.write("p/deps/jason/mix.exs", "jason\n");
        d.write("p/_build/dev/lib/phoenix/ebin/phoenix.app", "{}\n");
        d.write("p/_build/dev/lib/p/ebin/p.app", "{}\n");
        d.write("p/.git/HEAD", "ref\n");
        d.write("p/assets/node_modules/x/index.js", "x\n");
        d.write("p/doc/index.html", "docs\n");
        d.path().join("p")
    }

    #[test]
    fn copies_sources_and_links_dependencies() {
        let d = TempDir::new("scratch");
        let p = project(&d);
        let cache = d.path().join("cache");
        let s = Scratch::prepare(&p, &cache, "dev").unwrap();
        let w = s.dir().to_path_buf();
        assert!(s.stats().fresh);
        assert_eq!(s.stats().files, 3);
        assert_eq!(s.stats().copied, 3);
        assert_eq!(
            fs::read_to_string(w.join("lib/p.ex")).unwrap(),
            "defmodule P do end\n"
        );
        for gone in [".git", "assets/node_modules", "doc", "_build/dev/lib/p"] {
            assert!(!w.join(gone).exists(), "{gone}");
        }
        #[cfg(unix)]
        {
            assert!(links_to(&w.join("deps/phoenix"), &p.join("deps/phoenix")));
            assert!(links_to(&w.join("deps/jason"), &p.join("deps/jason")));
            assert!(links_to(
                &w.join("_build/dev/lib/phoenix"),
                &p.join("_build/dev/lib/phoenix")
            ));
            assert_eq!(s.stats().links, 3);
        }
        // Busy while held.
        assert!(matches!(
            Scratch::prepare(&p, &cache, "dev"),
            Err(ScratchError::Busy)
        ));
        drop(s);

        // A generator's output and edits are undone by the next prepare; only what changed
        // is copied.
        fs::write(w.join("lib/new.ex"), "new").unwrap();
        fs::create_dir_all(w.join("priv/repo/migrations")).unwrap();
        fs::write(w.join("priv/repo/migrations/1_x.exs"), "m").unwrap();
        fs::write(w.join("config/config.exs"), "import Config\n# edited\n").unwrap();
        fs::create_dir_all(w.join("_build/dev/lib/p/ebin")).unwrap();
        fs::write(w.join("_build/dev/lib/p/ebin/P.beam"), "beam").unwrap();
        d.write("p/lib/q.ex", "defmodule Q do end\n");
        fs::remove_dir_all(p.join("deps/jason")).unwrap();
        let s = Scratch::prepare(&p, &cache, "dev").unwrap();
        assert!(!s.stats().fresh);
        assert_eq!(s.stats().copied, 2, "{:?}", s.stats());
        assert_eq!(s.stats().removed, 2);
        assert!(!w.join("lib/new.ex").exists());
        assert!(!w.join("priv").exists());
        assert_eq!(
            fs::read_to_string(w.join("config/config.exs")).unwrap(),
            "import Config\n"
        );
        assert!(w.join("lib/q.ex").is_file());
        // The scratch's own build stays; the removed dependency's link is gone.
        assert!(w.join("_build/dev/lib/p/ebin/P.beam").is_file());
        assert!(fs::symlink_metadata(w.join("deps/jason")).is_err());
        // The project was never written.
        assert!(p.join("_build/dev/lib/p/ebin/p.app").is_file());
        assert!(!p.join("lib/new.ex").exists());
    }

    #[test]
    fn secrets_are_copied_for_the_run_only() {
        let d = TempDir::new("scratch-secrets");
        let p = project(&d);
        d.write("p/.env", "DB_PASSWORD=x\n");
        d.write("p/config/prod.secret.exs", "import Config\n");
        d.write("p/.env.example", "DB_PASSWORD=\n");
        let cache = d.path().join("cache");
        for (rel, yes) in [
            (".env", true),
            ("apps/a/.env.local", true),
            (".envrc", true),
            ("config/prod.secret.exs", true),
            ("config/prod.exs", false),
            ("lib/env.ex", false),
        ] {
            assert_eq!(holds_secrets(rel), yes, "{rel}");
        }
        let s = Scratch::prepare(&p, &cache, "dev").unwrap();
        let (w, entry) = (s.dir().to_path_buf(), s.entry().to_path_buf());
        // There while the generator runs, and part of what a change is compared with.
        assert_eq!(
            fs::read_to_string(w.join(".env")).unwrap(),
            "DB_PASSWORD=x\n"
        );
        assert!(w.join("config/prod.secret.exs").is_file());
        assert!(s.base.contains_key(".env"));
        let mirror = fs::read_to_string(entry.join("mirror")).unwrap();
        assert!(mirror.lines().any(|l| l.ends_with(" lib/p.ex")), "{mirror}");
        assert!(
            !mirror.contains(".env") && !mirror.contains("secret"),
            "{mirror}"
        );
        drop(s);
        for gone in [".env", ".env.example", "config/prod.secret.exs"] {
            assert!(!w.join(gone).exists(), "{gone} kept after the preview");
        }
        assert!(!entry.join("secrets").exists());
        assert!(w.join("lib/p.ex").is_file());
        // Copied again for the next run.
        let s = Scratch::prepare(&p, &cache, "dev").unwrap();
        assert!(w.join(".env").is_file());
        drop(s);
        // What a crash mid-preview leaves (no drop): the next prepare of any project
        // deletes it.
        fs::write(w.join(".env"), "DB_PASSWORD=x\n").unwrap();
        fs::write(entry.join("secrets"), ".env\n").unwrap();
        // A process another test forks before its exec briefly holds a copy of the
        // dropped scratch's lock (flock follows the descriptor), and sweep rightly leaves
        // a locked entry alone. Wait until the lock is free, as it is after a crash.
        let lock = entry.join("lock");
        let t = std::time::Instant::now();
        while File::open(&lock).unwrap().try_lock().is_err() {
            assert!(t.elapsed() < Duration::from_secs(10), "lock still held");
            std::thread::sleep(Duration::from_millis(5));
        }
        sweep(&cache, STALE_AFTER);
        assert!(!w.join(".env").exists());
        assert!(w.join("lib/p.ex").is_file());
    }

    #[test]
    fn mirror_file_round_trips() {
        let d = TempDir::new("mirror");
        let mut m = BTreeMap::new();
        let t = SystemTime::UNIX_EPOCH + Duration::from_nanos(1_734_567_890_123_456_789);
        m.insert(
            "lib/a b.ex".to_owned(),
            Mirror {
                len: 3,
                mtime: Some(t),
                scratch_len: 3,
                scratch_mtime: None,
            },
        );
        let p = d.path().join("mirror");
        write_mirror(&p, &m).unwrap();
        assert_eq!(read_mirror(&p), m);
    }
}
