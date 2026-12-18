//! Git ignore rules: `.gitignore`, `.ignore`, `.git/info/exclude` and `core.excludesFile`
//! (ADR 0140).
//!
//! Pattern parsing and matching come from gitoxide's `gix-ignore`/`gix-glob` (MIT OR
//! Apache-2.0). This module only finds the files and orders them as gitignore(5) documents;
//! `tests/ignore_parity.rs` checks the result against `git check-ignore` as a black box.
//!
//! Invariants:
//! - Paths passed to [`IgnoreFile::matched`] are `/`-separated and relative to the git
//!   top level (the directory holding `.git`), or to the project root outside a repository.
//! - Within one file the last matching pattern decides; across files the file in the
//!   deepest directory decides first, then `.git/info/exclude`, then the global excludes
//!   file (gitignore(5), "PATTERN FORMAT" and the precedence list before it).
//! - Matching allocates nothing.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gix_ignore::glob::pattern::Case;
use gix_ignore::glob::search::Pattern as _;
use gix_ignore::glob::search::pattern::List;
use gix_ignore::search::Ignore;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_64};

/// The patterns of one ignore file, with the directory they apply to.
#[derive(Debug, Default)]
pub struct IgnoreFile {
    list: List<Ignore>,
    digest: u64,
    /// Read from a directory's `.ignore` (not its `.gitignore`), for saved trees.
    pub(crate) dot_ignore: bool,
}

impl IgnoreFile {
    /// Parses ignore-file content (gitignore(5): `#` comments, blank lines, `!` negation,
    /// trailing `/` for directories, unescaped trailing spaces dropped; a UTF-8 BOM and
    /// `\r\n` line ends are accepted). `$` has no special meaning. `base` is the directory
    /// the patterns are relative to: `/`-separated, relative to the top level, with a
    /// trailing `/` (or empty).
    pub fn parse(base: &str, content: &[u8]) -> IgnoreFile {
        let parser = Ignore {
            support_precious: false,
        };
        IgnoreFile {
            list: List {
                patterns: parser.bytes_to_patterns(content, Path::new("")),
                source: None,
                base: (!base.is_empty()).then(|| base.as_bytes().to_vec().into()),
            },
            digest: xxh3_64(content),
            dot_ignore: false,
        }
    }

    /// xxh3-64 of the content it was parsed from: a saved tree re-reads its ignore files
    /// and compares digests, since editing a file in place leaves its directory's stamp
    /// unchanged (ADR 0301).
    pub fn digest(&self) -> u64 {
        self.digest
    }

    /// Reads and parses an ignore file; a missing or unreadable file gives `None`.
    pub fn read(base: &str, path: &Path) -> Option<IgnoreFile> {
        fs::read(path).ok().map(|b| IgnoreFile::parse(base, &b))
    }

    /// Number of patterns.
    pub fn len(&self) -> usize {
        self.list.patterns.len()
    }

    /// Whether the file has no patterns.
    pub fn is_empty(&self) -> bool {
        self.list.patterns.is_empty()
    }

    /// The last pattern matching `path` decides: `Some(true)` ignored, `Some(false)`
    /// re-included by a `!` pattern, `None` no pattern matched. `path` is relative to the
    /// top level; `name_start` is the byte offset of its last component.
    pub fn matched(
        &self,
        path: &[u8],
        name_start: usize,
        is_dir: bool,
        icase: bool,
    ) -> Option<bool> {
        let case = if icase { Case::Fold } else { Case::Sensitive };
        let m = gix_ignore::search::pattern_matching_relative_path(
            &self.list,
            path.into(),
            (name_start > 0).then_some(name_start),
            Some(is_dir),
            case,
        )?;
        Some(!m.pattern.is_negative())
    }
}

/// Where global excludes come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum GlobalExcludes {
    /// `core.excludesFile` from the user's git configuration, defaulting to
    /// `$XDG_CONFIG_HOME/git/ignore` (git's rule). Git is not run: the config files are read.
    #[default]
    FromGitConfig,
    /// No global excludes.
    None,
    /// This file.
    File(PathBuf),
}

/// The repository-level rules for a project root: ignore files above the root (when the
/// root is inside a repository), `info/exclude`, global excludes and case sensitivity.
#[derive(Clone, Debug)]
pub struct RepoRules {
    /// The project root's path relative to the git top level, `/`-separated with a
    /// trailing `/` (empty when the root is the top level or not in a repository).
    pub prefix: String,
    /// `.gitignore`/`.ignore` files of directories between the top level and the root
    /// (outermost first); the root's own files are read by the walk.
    pub above: Vec<Arc<IgnoreFile>>,
    /// `.git/info/exclude`.
    pub info_exclude: Option<Arc<IgnoreFile>>,
    /// The global excludes file.
    pub global: Option<Arc<IgnoreFile>>,
    /// Match case-insensitively (git's `core.ignorecase`).
    pub icase: bool,
}

impl RepoRules {
    /// A fingerprint of everything that decides matching: the prefix, case folding and the
    /// digest and base of each file, by position. Equal fingerprints match identically.
    pub fn fingerprint(&self) -> u64 {
        let mut h = Xxh3Default::new();
        h.update(&(self.prefix.len() as u64).to_le_bytes());
        h.update(self.prefix.as_bytes());
        h.update(&[u8::from(self.icase)]);
        let mut file = |f: Option<&Arc<IgnoreFile>>| match f {
            Some(f) => {
                let base = f.list.base.as_ref().map_or(&[][..], |b| &b[..]);
                h.update(&[1]);
                h.update(&f.digest.to_le_bytes());
                h.update(&(base.len() as u64).to_le_bytes());
                h.update(base);
            }
            None => h.update(&[0]),
        };
        file(self.info_exclude.as_ref());
        file(self.global.as_ref());
        for f in &self.above {
            file(Some(f));
        }
        h.digest()
    }

    /// No repository rules (only the walk's own per-directory files apply).
    pub fn empty(icase: bool) -> RepoRules {
        RepoRules {
            prefix: String::new(),
            above: Vec::new(),
            info_exclude: None,
            global: None,
            icase,
        }
    }

    /// Discovers the rules for `root`: finds the enclosing `.git` (directory, or a file
    /// pointing at one, as in worktrees and submodules), reads `info/exclude`, the ignore
    /// files above the root, and `core.excludesFile` / `core.ignorecase` from the repository
    /// and user configuration. `icase` overrides `core.ignorecase` when set; otherwise the
    /// OS default applies (case-insensitive on Windows and macOS, as `git init` sets it).
    pub fn discover(
        root: &Path,
        global: &GlobalExcludes,
        icase: Option<bool>,
        use_dot_ignore: bool,
    ) -> RepoRules {
        let mut config = GitConfig::default();
        let user = user_config_files();
        for f in &user {
            config.read(f);
        }
        let mut rules = RepoRules::empty(false);
        let mut top = None;
        let mut cur = Some(root);
        while let Some(dir) = cur {
            let dotgit = dir.join(".git");
            if let Some(git_dir) = resolve_git_dir(&dotgit) {
                top = Some((dir.to_path_buf(), git_dir));
                break;
            }
            cur = dir.parent();
        }
        if let Some((top_dir, git_dir)) = &top {
            let common = common_dir(git_dir);
            config.read(&common.join("config"));
            rules.info_exclude =
                IgnoreFile::read("", &common.join("info").join("exclude")).map(Arc::new);
            // Ignore files between the top level and the root.
            if let Ok(rel) = root.strip_prefix(top_dir) {
                let mut base = String::new();
                let mut dir = top_dir.clone();
                let comps: Vec<_> = rel.components().collect();
                for c in comps.iter() {
                    push_ignore_files(&mut rules.above, &dir, &base, use_dot_ignore);
                    let name = c.as_os_str().to_string_lossy();
                    base.push_str(&name);
                    base.push('/');
                    dir.push(c.as_os_str());
                }
                rules.prefix = base;
            }
        }
        rules.icase = icase
            .or(config.ignorecase)
            .unwrap_or(cfg!(any(windows, target_os = "macos")));
        let global_path = match global {
            GlobalExcludes::None => None,
            GlobalExcludes::File(p) => Some(p.clone()),
            GlobalExcludes::FromGitConfig => config
                .excludes_file
                .clone()
                .or_else(|| xdg_config_home().map(|d| d.join("git").join("ignore"))),
        };
        rules.global = global_path
            .and_then(|p| IgnoreFile::read("", &p))
            .map(Arc::new);
        rules
    }
}

fn push_ignore_files(out: &mut Vec<Arc<IgnoreFile>>, dir: &Path, base: &str, use_dot_ignore: bool) {
    if let Some(f) = IgnoreFile::read(base, &dir.join(".gitignore")) {
        out.push(Arc::new(f));
    }
    if use_dot_ignore && let Some(f) = IgnoreFile::read(base, &dir.join(".ignore")) {
        out.push(Arc::new(f));
    }
}

/// `.git` as a directory, or a `gitdir: <path>` file (worktrees, submodules).
fn resolve_git_dir(dotgit: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(dotgit).ok()?;
    if meta.is_dir() {
        return Some(dotgit.to_path_buf());
    }
    let text = fs::read_to_string(dotgit).ok()?;
    let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
    let p = Path::new(target);
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        dotgit.parent()?.join(p)
    };
    p.is_dir().then_some(p)
}

/// A worktree's git dir names the shared repository in `commondir`.
fn common_dir(git_dir: &Path) -> PathBuf {
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(s) => {
            let p = Path::new(s.trim());
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                git_dir.join(p)
            }
        }
        Err(_) => git_dir.to_path_buf(),
    }
}

fn home_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("HOME").or_else(|| {
        if cfg!(windows) {
            var("USERPROFILE")
        } else {
            None
        }
    })
}

fn xdg_config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir().map(|h| h.join(".config")))
}

/// git reads `$XDG_CONFIG_HOME/git/config` then `~/.gitconfig` (later wins);
/// `GIT_CONFIG_GLOBAL` replaces both.
fn user_config_files() -> Vec<PathBuf> {
    if let Some(g) = std::env::var_os("GIT_CONFIG_GLOBAL") {
        return vec![PathBuf::from(g)];
    }
    let mut v = Vec::new();
    if let Some(x) = xdg_config_home() {
        v.push(x.join("git").join("config"));
    }
    if let Some(h) = home_dir() {
        v.push(h.join(".gitconfig"));
    }
    v
}

/// The two `[core]` keys the walk needs, read from git config files (no `include`s).
#[derive(Default, Debug)]
struct GitConfig {
    excludes_file: Option<PathBuf>,
    ignorecase: Option<bool>,
}

impl GitConfig {
    fn read(&mut self, path: &Path) {
        let Ok(text) = fs::read_to_string(path) else {
            return;
        };
        let mut in_core = false;
        for raw in text.lines() {
            let line = raw.trim();
            if line.starts_with('[') {
                let section = line
                    .trim_start_matches('[')
                    .split([']', ' ', '"'])
                    .next()
                    .unwrap_or("");
                in_core = section.eq_ignore_ascii_case("core");
                continue;
            }
            if !in_core || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let (key, value) = match line.split_once('=') {
                Some((k, v)) => (k.trim(), v.trim()),
                None => (line, "true"),
            };
            let value = strip_comment(value);
            if key.eq_ignore_ascii_case("excludesfile") {
                let v = value.trim_matches('"');
                self.excludes_file = Some(match v.strip_prefix("~/") {
                    Some(rest) => home_dir()
                        .map(|h| h.join(rest))
                        .unwrap_or_else(|| PathBuf::from(v)),
                    None => PathBuf::from(v),
                });
            } else if key.eq_ignore_ascii_case("ignorecase") {
                self.ignorecase = match value.to_ascii_lowercase().as_str() {
                    "true" | "yes" | "on" | "1" => Some(true),
                    "false" | "no" | "off" | "0" => Some(false),
                    _ => self.ignorecase,
                };
            }
        }
    }
}

fn strip_comment(v: &str) -> &str {
    if v.starts_with('"') {
        return v;
    }
    match v.find([';', '#']) {
        Some(i) => v[..i].trim_end(),
        None => v,
    }
}

/// A stack of ignore files for the directory being walked, in precedence order.
///
/// Invariant: `levels` holds the files of the directories from the top level down to the
/// current directory (outermost first); [`IgnoreStack::is_ignored`] checks the innermost
/// first, then `info/exclude`, then global excludes.
#[derive(Clone, Debug)]
pub(crate) struct IgnoreStack {
    pub(crate) levels: Vec<Arc<IgnoreFile>>,
    info: Option<Arc<IgnoreFile>>,
    global: Option<Arc<IgnoreFile>>,
    pub(crate) icase: bool,
}

impl IgnoreStack {
    pub(crate) fn new(repo: &RepoRules) -> IgnoreStack {
        IgnoreStack {
            levels: repo.above.clone(),
            info: repo.info_exclude.clone(),
            global: repo.global.clone(),
            icase: repo.icase,
        }
    }

    /// Whether `path` (relative to the top level; last component at `name_start`) is
    /// ignored, its parent directory not being ignored.
    pub(crate) fn is_ignored(&self, path: &[u8], name_start: usize, is_dir: bool) -> bool {
        let levels = self.levels.iter().rev();
        let repo = [&self.info, &self.global].into_iter().flatten();
        for f in levels.chain(repo) {
            if let Some(v) = f.matched(path, name_start, is_dir, self.icase) {
                return v;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_and_anchoring() {
        let f = IgnoreFile::parse("", b"*.beam\n/top\ndoc/**/gen\n[ab].tmp\n");
        let m = |p: &str, d| f.matched(p.as_bytes(), p.rfind('/').map_or(0, |i| i + 1), d, false);
        assert_eq!(m("lib/x.beam", false), Some(true));
        assert_eq!(m("top", true), Some(true));
        assert_eq!(m("lib/top", true), None);
        assert_eq!(m("doc/gen", true), Some(true));
        assert_eq!(m("doc/a/b/gen", true), Some(true));
        assert_eq!(m("a.tmp", false), Some(true));
        assert_eq!(m("c.tmp", false), None);
        let fold = IgnoreFile::parse("", b"README\n");
        assert_eq!(fold.matched(b"readme", 0, false, true), Some(true));
        assert_eq!(fold.matched(b"readme", 0, false, false), None);
    }

    #[test]
    fn parse_lines() {
        let f = IgnoreFile::parse(
            "",
            b"\xEF\xBB\xBF# c\n\n*.beam\r\n/deps/\n!keep.beam\ntrail   \nesc\\ \n",
        );
        assert_eq!(f.len(), 5);
        let m = |p: &str, d| f.matched(p.as_bytes(), p.rfind('/').map_or(0, |i| i + 1), d, false);
        assert_eq!(m("a/x.beam", false), Some(true));
        assert_eq!(m("keep.beam", false), Some(false));
        assert_eq!(m("deps", true), Some(true));
        assert_eq!(m("deps", false), None);
        assert_eq!(m("a/deps", true), None);
        assert_eq!(m("trail", false), Some(true));
        assert_eq!(m("esc ", false), Some(true));
    }

    #[test]
    fn nested_base() {
        let f = IgnoreFile::parse("sub/", b"/only\nany\na/b\n");
        let m = |p: &str| {
            f.matched(
                p.as_bytes(),
                p.rfind('/').map_or(0, |i| i + 1),
                false,
                false,
            )
        };
        assert_eq!(m("sub/only"), Some(true));
        assert_eq!(m("sub/x/only"), None);
        assert_eq!(m("sub/x/any"), Some(true));
        assert_eq!(m("sub/a/b"), Some(true));
        assert_eq!(m("sub/x/a/b"), None);
    }
}
