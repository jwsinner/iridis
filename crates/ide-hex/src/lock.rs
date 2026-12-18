//! `mix.lock` read as text (never evaluated, so safe in untrusted projects) and the
//! installed status of a package across a project's `mix.exs` files (PK-01, PK-03).
//!
//! The lock is the Elixir map Mix writes with `inspect/2`
//! (`"jason": {:hex, :jason, "1.4.4", "…", [:mix], [deps…], "hexpm", "…"}`); a small
//! reader for literal terms parses it. An entry that does not parse is counted in
//! [`MixLock::skipped`], not guessed.

use std::io;
use std::path::{Path, PathBuf};

use ide_mix::ProjectModel;

use crate::planner::{DepEntry, DepsAnalysis, Target, analyze, targets};

/// A literal Elixir term.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Term {
    Str(String),
    Atom(String),
    Int(i64),
    List(Vec<Term>),
    Tuple(Vec<Term>),
    Map(Vec<(Term, Term)>),
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() {
            match self.s[self.i] {
                b' ' | b'\t' | b'\r' | b'\n' => self.i += 1,
                b'#' => {
                    while self.i < self.s.len() && self.s[self.i] != b'\n' {
                        self.i += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = Vec::new();
        while let Some(&c) = self.s.get(self.i) {
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    out.push(match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'#' => b'#',
                        other => other,
                    });
                }
                // Interpolation would mean code, not a literal.
                b'#' if self.s.get(self.i) == Some(&b'{') => return None,
                _ => out.push(c),
            }
        }
        None
    }

    fn word(&mut self) -> &str {
        let st = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_alphanumeric()
                || matches!(self.s[self.i], b'_' | b'?' | b'!' | b'@'))
        {
            self.i += 1;
        }
        std::str::from_utf8(&self.s[st..self.i]).unwrap_or("")
    }

    /// `key:` (a keyword) right here, after whitespace: returns the key.
    fn keyword(&mut self) -> Option<String> {
        let save = self.i;
        self.ws();
        let key = if self.s.get(self.i) == Some(&b'"') {
            self.string()
        } else {
            let w = self.word().to_owned();
            (!w.is_empty() && !w.as_bytes()[0].is_ascii_digit()).then_some(w)
        };
        if let Some(k) = key
            && self.s.get(self.i) == Some(&b':')
            && self
                .s
                .get(self.i + 1)
                .is_some_and(|c| c.is_ascii_whitespace())
        {
            self.i += 1;
            return Some(k);
        }
        self.i = save;
        None
    }

    fn seq(&mut self, close: u8, kw: bool) -> Option<Vec<Term>> {
        let mut out = Vec::new();
        loop {
            if self.eat(close) {
                return Some(out);
            }
            if kw && let Some(k) = self.keyword() {
                let v = self.term()?;
                out.push(Term::Tuple(vec![Term::Atom(k), v]));
            } else {
                out.push(self.term()?);
            }
            if !self.eat(b',') {
                return self.eat(close).then_some(out);
            }
        }
    }

    fn term(&mut self) -> Option<Term> {
        match self.peek()? {
            b'"' => self.string().map(Term::Str),
            b':' => {
                self.i += 1;
                if self.s.get(self.i) == Some(&b'"') {
                    self.string().map(Term::Atom)
                } else {
                    let w = self.word();
                    (!w.is_empty()).then(|| Term::Atom(w.to_owned()))
                }
            }
            b'[' => {
                self.i += 1;
                self.seq(b']', true).map(Term::List)
            }
            b'{' => {
                self.i += 1;
                self.seq(b'}', false).map(Term::Tuple)
            }
            b'%' => {
                self.i += 1;
                if !self.eat(b'{') {
                    return None;
                }
                let mut pairs = Vec::new();
                loop {
                    if self.eat(b'}') {
                        return Some(Term::Map(pairs));
                    }
                    let pair = if let Some(k) = self.keyword() {
                        (Term::Str(k), self.term()?)
                    } else {
                        let k = self.term()?;
                        self.ws();
                        if !self.s[self.i..].starts_with(b"=>") {
                            return None;
                        }
                        self.i += 2;
                        (k, self.term()?)
                    };
                    pairs.push(pair);
                    if !self.eat(b',') {
                        return self.eat(b'}').then_some(Term::Map(pairs));
                    }
                }
            }
            c if c.is_ascii_digit() || c == b'-' => {
                let st = self.i;
                self.i += 1;
                while self
                    .s
                    .get(self.i)
                    .is_some_and(|c| c.is_ascii_digit() || *c == b'_')
                {
                    self.i += 1;
                }
                let t: String = std::str::from_utf8(&self.s[st..self.i])
                    .ok()?
                    .replace('_', "");
                t.parse().ok().map(Term::Int)
            }
            c if c.is_ascii_alphabetic() => {
                let w = self.word();
                matches!(w, "true" | "false" | "nil").then(|| Term::Atom(w.to_owned()))
            }
            _ => None,
        }
    }
}

/// Where a locked dependency comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A Hex package.
    Hex {
        /// The Hex package name (can differ from the app name).
        package: String,
        /// The locked version.
        version: String,
        /// The repository (`hexpm`, or an organization's).
        repo: String,
    },
    /// A Git dependency.
    Git {
        /// Repository URL.
        url: String,
        /// Locked revision.
        rev: String,
    },
    /// Another SCM (`:path` deps are not locked).
    Other(String),
}

/// A dependency requirement recorded in the lock (a package's own deps).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockDep {
    /// App name.
    pub app: String,
    /// Requirement, if any.
    pub requirement: Option<String>,
    /// `optional: true`.
    pub optional: bool,
}

/// One locked dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LockEntry {
    /// The app name (the lock's key).
    pub app: String,
    /// Where it comes from.
    pub source: Source,
    /// Its own dependencies (Hex entries).
    pub deps: Vec<LockDep>,
}

impl LockEntry {
    /// The Hex package name, for Hex entries.
    pub fn package(&self) -> Option<&str> {
        match &self.source {
            Source::Hex { package, .. } => Some(package),
            _ => None,
        }
    }

    /// The locked version, for Hex entries.
    pub fn version(&self) -> Option<&str> {
        match &self.source {
            Source::Hex { version, .. } => Some(version),
            _ => None,
        }
    }
}

/// A parsed `mix.lock`.
///
/// Invariant: `entries` sorted by `app`, no duplicates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MixLock {
    /// The entries.
    pub entries: Vec<LockEntry>,
    /// Entries (or the whole file, as 1) that could not be read.
    pub skipped: usize,
}

impl MixLock {
    /// Parses lock text. Never fails: unreadable parts are counted in `skipped`.
    pub fn parse(text: &str) -> Self {
        let mut r = Reader {
            s: text.as_bytes(),
            i: 0,
        };
        let Some(Term::Map(pairs)) = r.term() else {
            return Self {
                entries: Vec::new(),
                skipped: usize::from(!text.trim().is_empty()),
            };
        };
        let mut out = Self::default();
        for (k, v) in pairs {
            match (k, v) {
                (Term::Str(app), Term::Tuple(t)) => match entry(app, t) {
                    Some(e) => out.entries.push(e),
                    None => out.skipped += 1,
                },
                _ => out.skipped += 1,
            }
        }
        out.entries.sort_by(|a, b| a.app.cmp(&b.app));
        out.entries.dedup_by(|a, b| a.app == b.app);
        out
    }

    /// Reads and parses `path`; a missing file is an empty lock.
    pub fn read(path: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(t) => Ok(Self::parse(&t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    /// The entry for app `app`.
    pub fn get(&self, app: &str) -> Option<&LockEntry> {
        self.entries
            .binary_search_by(|e| e.app.as_str().cmp(app))
            .ok()
            .map(|i| &self.entries[i])
    }

    /// The Hex entry for package `package` (by package name, then by app name).
    pub fn by_package(&self, package: &str) -> Option<&LockEntry> {
        self.entries
            .iter()
            .find(|e| e.package() == Some(package))
            .or_else(|| self.get(package).filter(|e| e.package().is_none()))
    }
}

fn entry(app: String, t: Vec<Term>) -> Option<LockEntry> {
    let mut it = t.into_iter();
    let Term::Atom(scm) = it.next()? else {
        return None;
    };
    let rest: Vec<Term> = it.collect();
    let (source, deps) = match (scm.as_str(), rest.as_slice()) {
        (
            "hex",
            [
                Term::Atom(pkg),
                Term::Str(ver),
                _,
                _,
                Term::List(deps),
                more @ ..,
            ],
        ) => {
            let repo = match more.first() {
                Some(Term::Str(r)) => r.clone(),
                _ => "hexpm".to_owned(),
            };
            let deps = deps.iter().filter_map(lock_dep).collect();
            (
                Source::Hex {
                    package: pkg.clone(),
                    version: ver.clone(),
                    repo,
                },
                deps,
            )
        }
        ("git", [Term::Str(url), Term::Str(rev), ..]) => (
            Source::Git {
                url: url.clone(),
                rev: rev.clone(),
            },
            Vec::new(),
        ),
        ("hex" | "git", _) => return None,
        (other, _) => (Source::Other(other.to_owned()), Vec::new()),
    };
    Some(LockEntry { app, source, deps })
}

fn lock_dep(t: &Term) -> Option<LockDep> {
    let Term::Tuple(parts) = t else { return None };
    let Some(Term::Atom(app)) = parts.first() else {
        return None;
    };
    let requirement = match parts.get(1) {
        Some(Term::Str(r)) => Some(r.clone()),
        _ => None,
    };
    let optional = match parts.last() {
        Some(Term::List(opts)) => opts.iter().any(|o| {
            matches!(o, Term::Tuple(kv) if kv.as_slice() == [Term::Atom("optional".into()), Term::Atom("true".into())])
        }),
        _ => false,
    };
    Some(LockDep {
        app: app.clone(),
        requirement,
        optional,
    })
}

/// A package's status in a project (the search list's "Installed / Add").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstalledStatus {
    /// Neither declared nor locked.
    NotInstalled,
    /// Declared directly by at least one `mix.exs`; `locked` when the lock has it.
    Direct {
        /// The locked version, if fetched.
        locked: Option<String>,
    },
    /// Only in the lock: a dependency of a dependency.
    Transitive {
        /// The locked version.
        version: String,
    },
}

/// A declaration of a package in one of the project's `mix.exs` files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    /// Index into [`ProjectDeps::targets`].
    pub target: usize,
    /// The element.
    pub entry: DepEntry,
}

/// Every target `mix.exs` analysed plus the lock: the source of installed status.
#[derive(Clone, Debug)]
pub struct ProjectDeps {
    /// Targets and their analyses (failed reads have `None`).
    pub targets: Vec<(Target, Option<DepsAnalysis>)>,
    /// The lock.
    pub lock: MixLock,
    /// The lock file read.
    pub lock_path: PathBuf,
}

impl ProjectDeps {
    /// Reads the project's `mix.exs` files and `mix.lock` (the probe's `lockfile` when the
    /// model is probed, else `<root>/mix.lock`). Text only; ~0.1 ms per `mix.exs`.
    pub fn load(model: &ProjectModel) -> Self {
        let lock_path = model
            .probe
            .as_ref()
            .map_or_else(|| model.root.join("mix.lock"), |p| p.lockfile.clone());
        let lock = MixLock::read(&lock_path).unwrap_or_default();
        let targets = targets(model)
            .into_iter()
            .map(|t| {
                let a = std::fs::read_to_string(&t.mix_exs)
                    .ok()
                    .map(|s| analyze(s.strip_prefix('\u{feff}').unwrap_or(&s)));
                (t, a)
            })
            .collect();
        Self {
            targets,
            lock,
            lock_path,
        }
    }

    /// Declarations of `package` across the targets.
    pub fn declarations(&self, package: &str) -> Vec<Declaration> {
        let mut out = Vec::new();
        for (i, (_, a)) in self.targets.iter().enumerate() {
            if let Some(a) = a {
                out.extend(a.declarations(package).map(|e| Declaration {
                    target: i,
                    entry: e.clone(),
                }));
            }
        }
        out
    }

    /// The status of `package`.
    pub fn status(&self, package: &str) -> InstalledStatus {
        installed_status(package, !self.declarations(package).is_empty(), &self.lock)
    }
}

/// Status of `package` given whether a `mix.exs` declares it and the lock.
pub fn installed_status(package: &str, declared: bool, lock: &MixLock) -> InstalledStatus {
    let locked = lock
        .by_package(package)
        .and_then(|e| e.version().map(str::to_owned));
    match (declared, locked) {
        (true, locked) => InstalledStatus::Direct { locked },
        (false, Some(version)) => InstalledStatus::Transitive { version },
        (false, None) => InstalledStatus::NotInstalled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCK: &str = r#"%{
  "bandit": {:hex, :bandit, "1.16.0", "09cd", [:mix], [{:hpax, "~> 1.1", [hex: :hpax, repo: "hexpm", optional: false]}, {:plug, "~> 1.18", [hex: :plug, repo: "hexpm", optional: false]}], "hexpm", "e825"},
  "eini": {:hex, :eini_beam, "2.2.5", "aa", [:rebar3], [], "hexpm", "bb"},
  "finch": {:git, "https://github.com/sneako/finch.git", "79885b6", [ref: "79885b6", depth: 1]},
  "old": {:hex, :old, "0.1.0", "cc", [:mix], [{:decimal, "~> 1.0", [hex: :decimal, optional: true]}], "hexpm"},
  "broken": {:hex, :broken},
}
"#;

    #[test]
    fn reads_hex_git_and_old_entries() {
        let l = MixLock::parse(LOCK);
        assert_eq!(l.skipped, 1);
        let apps: Vec<&str> = l.entries.iter().map(|e| e.app.as_str()).collect();
        assert_eq!(apps, ["bandit", "eini", "finch", "old"]);
        let b = l.get("bandit").unwrap();
        assert_eq!(b.version(), Some("1.16.0"));
        assert_eq!(b.deps.len(), 2);
        assert_eq!(b.deps[1].requirement.as_deref(), Some("~> 1.18"));
        assert_eq!(l.by_package("eini_beam").unwrap().app, "eini");
        assert!(matches!(l.get("finch").unwrap().source, Source::Git { .. }));
        let old = l.get("old").unwrap();
        assert!(old.deps[0].optional);
        assert!(matches!(&old.source, Source::Hex { repo, .. } if repo == "hexpm"));
    }

    #[test]
    fn real_lock_shape() {
        // The first entries of hexpm's own mix.lock (Apache-2.0), as Mix writes them.
        let t = include_str!("../tests/data/hexpm.mix.lock");
        let l = MixLock::parse(t);
        assert_eq!(l.skipped, 0);
        assert!(l.entries.len() > 100, "{}", l.entries.len());
        assert!(l.get("plug").is_some());
    }

    #[test]
    fn garbage_is_counted_not_guessed() {
        assert_eq!(MixLock::parse("").skipped, 0);
        assert_eq!(MixLock::parse("%{oops").skipped, 1);
        assert_eq!(
            MixLock::parse(r##"%{"a": {:hex, :a, "#{x}", "", [], [], "hexpm"}}"##).skipped,
            1
        );
    }

    #[test]
    fn status() {
        let l = MixLock::parse(LOCK);
        assert_eq!(
            installed_status("bandit", true, &l),
            InstalledStatus::Direct {
                locked: Some("1.16.0".into())
            }
        );
        assert_eq!(
            installed_status("eini_beam", false, &l),
            InstalledStatus::Transitive {
                version: "2.2.5".into()
            }
        );
        assert_eq!(
            installed_status("jason", false, &l),
            InstalledStatus::NotInstalled
        );
        assert_eq!(
            installed_status("jason", true, &l),
            InstalledStatus::Direct { locked: None }
        );
    }
}
