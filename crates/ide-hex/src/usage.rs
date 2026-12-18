//! The usage check before removing a dependency (C-15; ADR 0442): does project code refer
//! to the dependency's modules?
//!
//! 1. [`dep_modules`]: the dependency's modules. Elixir modules come from the workspace
//!    index's rows for files under `deps/<app>/` (P-06 indexes dependency source); Erlang
//!    modules from `deps/<app>/src/**/*.erl` file names. With neither (not fetched), the
//!    app name camelized is a labelled guess.
//! 2. [`project_files`]: the files to check, from the index's project (non-`deps/`) files
//!    under the removal's scope ([`Scope`]), or a directory walk when no index is published.
//! 3. [`find_usages`]: one pass over each file finds alias chains (`Jason.Encoder`, not
//!    `MyApp.Jason`) and remote Erlang calls (`:cowboy_req.reply`) naming those modules;
//!    a small lexer skips comments, strings, charlists, sigils and character literals (but
//!    not interpolations), so text there is not counted.
//!
//! Text only: works untrusted. Allocates per file and per hit, not per byte.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_index::SymbolTable;
use ide_mix::ProjectModel;

use crate::planner::{Target, TargetKind};

/// Where the module list came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulesFrom {
    /// The workspace index's rows for `deps/<app>` (and Erlang sources there).
    Source,
    /// `deps/<app>` is not there: the app name camelized (`plug_cowboy` → `PlugCowboy`).
    Guess,
}

/// A dependency's module names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepModules {
    /// Elixir modules (`Jason`, `Jason.Encoder`), sorted.
    pub elixir: BTreeSet<String>,
    /// Erlang modules (`cowboy_req`, without the colon), sorted.
    pub erlang: BTreeSet<String>,
    /// Where they came from.
    pub from: ModulesFrom,
}

impl DepModules {
    /// Number of modules.
    pub fn len(&self) -> usize {
        self.elixir.len() + self.erlang.len()
    }

    /// True if there is none.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True if `chain` names a module, or (followed by `.{`) prefixes one.
    fn has_alias(&self, chain: &str, multi: bool) -> bool {
        if self.elixir.contains(chain) {
            return true;
        }
        if multi {
            let mut p = String::with_capacity(chain.len() + 1);
            p.push_str(chain);
            p.push('.');
            return self
                .elixir
                .range::<str, _>((
                    std::ops::Bound::Included(p.as_str()),
                    std::ops::Bound::Unbounded,
                ))
                .next()
                .is_some_and(|m| m.starts_with(&p));
        }
        false
    }
}

/// `plug_cowboy` → `PlugCowboy` (`Macro.camelize/1` for plain app names).
pub fn camelize(app: &str) -> String {
    app.split('_')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut c = s.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

/// The modules of the dependency in `dep_dir` (`deps/<app>`): Elixir modules from
/// `table`'s rows for files under it (without an index, from `defmodule` lines in its
/// `.ex` files), Erlang modules from `src/**/*.erl` there. A missing directory gives the
/// camelized `app` as a guess.
pub fn dep_modules(table: Option<&SymbolTable>, dep_dir: &Path, app: &str) -> DepModules {
    let mut elixir = BTreeSet::new();
    if table.is_none() {
        for (p, _) in ide_index::list_sources(dep_dir, true).unwrap_or_default() {
            if let Ok(text) = fs::read_to_string(&p) {
                defmodules(&text, &mut elixir);
            }
        }
    }
    if let Some(t) = table {
        let files = t.files();
        let under: Vec<bool> = files
            .iter()
            .map(|f| f.live && f.path.starts_with(dep_dir))
            .collect();
        for c in t.candidates() {
            if c.kind.is_module() && under[c.file.0 as usize] {
                elixir.insert(t.name(c.module).to_owned());
            }
        }
    }
    let mut erlang = BTreeSet::new();
    erl_modules(&dep_dir.join("src"), 0, &mut erlang);
    if !dep_dir.is_dir() && elixir.is_empty() && erlang.is_empty() {
        elixir.insert(camelize(app));
        return DepModules {
            elixir,
            erlang,
            from: ModulesFrom::Guess,
        };
    }
    DepModules {
        elixir,
        erlang,
        from: ModulesFrom::Source,
    }
}

/// Names after `defmodule` at the start of a line (top-level and nested as written).
fn defmodules(text: &str, out: &mut BTreeSet<String>) {
    for line in text.lines() {
        let Some(rest) = line.trim_start().strip_prefix("defmodule ") else {
            continue;
        };
        let name: String = rest
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
            .collect();
        if name.starts_with(|c: char| c.is_ascii_uppercase()) {
            out.insert(name);
        }
    }
}

fn erl_modules(dir: &Path, depth: u32, out: &mut BTreeSet<String>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if depth < 3 {
                erl_modules(&p, depth + 1, out);
            }
        } else if p.extension().is_some_and(|x| x == "erl")
            && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
        {
            out.insert(stem.to_owned());
        }
    }
}

/// Which project files a removal from a target is checked against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    /// Files under any of these.
    pub include: Vec<PathBuf>,
    /// Except under these.
    pub exclude: Vec<PathBuf>,
}

impl Scope {
    /// The scope of `target`: the project; an umbrella child's directory and the root's
    /// `config/`; the umbrella root without its apps. `deps/` and `_build/` never count.
    pub fn of(model: &ProjectModel, target: &Target) -> Self {
        let root = &model.root;
        let mut exclude = vec![root.join("deps"), root.join("_build")];
        if let Some(p) = &model.probe {
            exclude.push(p.deps_path.clone());
        }
        let include = match target.kind {
            TargetKind::Project => vec![root.clone()],
            TargetKind::UmbrellaChild => {
                let dir = target
                    .mix_exs
                    .parent()
                    .map_or_else(|| root.clone(), Path::to_owned);
                vec![dir, root.join("config")]
            }
            TargetKind::UmbrellaRoot => {
                exclude.extend(model.apps.iter().map(|a| a.dir.clone()));
                vec![root.clone()]
            }
        };
        Self { include, exclude }
    }

    fn contains(&self, p: &Path) -> bool {
        self.include.iter().any(|d| p.starts_with(d))
            && !self.exclude.iter().any(|d| p.starts_with(d))
    }
}

/// The project files in `scope`: the index's live project files when `table` is given,
/// else a walk of `root` (`.ex`/`.exs`, not `deps/`). Sorted by path.
pub fn project_files(table: Option<&SymbolTable>, root: &Path, scope: &Scope) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = match table {
        Some(t) => t
            .files()
            .iter()
            .filter(|f| f.live && !f.is_dependency)
            .map(|f| f.path.clone())
            .collect(),
        None => ide_index::list_sources(root, false)
            .map(|v| v.into_iter().filter(|(_, d)| !d).map(|(p, _)| p).collect())
            .unwrap_or_default(),
    };
    v.retain(|p| scope.contains(p));
    v.sort();
    v
}

/// One reference from project code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageSite {
    /// The file.
    pub path: PathBuf,
    /// 0-based line.
    pub line: u32,
    /// 0-based byte column.
    pub col: u32,
    /// The module named (`Jason.Encoder`, `:cowboy_req`).
    pub module: String,
    /// The line, trimmed (at most 160 bytes).
    pub text: String,
}

/// What [`find_usages`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageReport {
    /// References found.
    pub count: usize,
    /// Files with at least one.
    pub files: usize,
    /// The first references, in path then line order.
    pub sites: Vec<UsageSite>,
    /// Files read.
    pub scanned: usize,
    /// Time taken.
    pub elapsed: Duration,
}

/// Finds references to `modules` in `files`, keeping the first `keep` sites.
pub fn find_usages(files: &[PathBuf], modules: &DepModules, keep: usize) -> UsageReport {
    let t0 = Instant::now();
    let mut r = UsageReport::default();
    if modules.is_empty() {
        r.elapsed = t0.elapsed();
        return r;
    }
    let mut buf = Vec::new();
    for path in files {
        buf.clear();
        let Ok(mut f) = fs::File::open(path) else {
            continue;
        };
        if std::io::Read::read_to_end(&mut f, &mut buf).is_err() {
            continue;
        }
        r.scanned += 1;
        let mut lx = Lexer {
            s: &buf,
            m: modules,
            out: Vec::new(),
        };
        lx.code(0, false);
        if lx.out.is_empty() {
            continue;
        }
        r.files += 1;
        r.count += lx.out.len();
        for (at, module) in lx.out {
            if r.sites.len() < keep {
                r.sites.push(site(path, &buf, at, module));
            }
        }
    }
    r.elapsed = t0.elapsed();
    r
}

fn ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// One pass over Elixir source that skips comments, strings, charlists, sigils, quoted
/// atoms and character literals (but scans interpolations as code) and records alias
/// chains and remote Erlang calls naming the dependency's modules (ADR 0442). A small
/// lexer rather than a tree-sitter parse: 8–10× faster on hit-heavy projects, and the
/// result is a warning the user can dismiss.
struct Lexer<'a> {
    s: &'a [u8],
    m: &'a DepModules,
    /// `(byte offset, module)`.
    out: Vec<(usize, String)>,
}

impl Lexer<'_> {
    fn at(&self, i: usize) -> u8 {
        self.s.get(i).copied().unwrap_or(0)
    }

    /// Code from `i`; with `nested`, until the `}` closing an interpolation (returns the
    /// position after it).
    fn code(&mut self, mut i: usize, nested: bool) -> usize {
        let s = self.s;
        let mut depth = 0u32;
        while i < s.len() {
            let b = s[i];
            let prev = if i > 0 { s[i - 1] } else { b' ' };
            match b {
                b'#' => {
                    i = s[i..]
                        .iter()
                        .position(|c| *c == b'\n')
                        .map_or(s.len(), |p| i + p);
                }
                b'"' | b'\'' => i = self.string(i, b, true),
                b'~' if self.at(i + 1).is_ascii_alphabetic() => i = self.sigil(i),
                // `?a`, `?#`, `?"`, `?\n`: a character, not the start of anything.
                b'?' if !ident(prev) => i += if self.at(i + 1) == b'\\' { 3 } else { 2 },
                b':' if matches!(self.at(i + 1), b'"' | b'\'') => {
                    i = self.string(i + 1, self.at(i + 1), true);
                }
                b'{' => {
                    depth += 1;
                    i += 1;
                }
                b'}' => {
                    if nested && depth == 0 {
                        return i + 1;
                    }
                    depth = depth.saturating_sub(1);
                    i += 1;
                }
                b'A'..=b'Z' if !ident(prev) && prev != b'.' => i = self.alias(i),
                b':' if !ident(prev) && prev != b':' && self.at(i + 1).is_ascii_lowercase() => {
                    i = self.erlang(i);
                }
                _ => i += 1,
            }
        }
        i
    }

    /// A string or charlist (heredoc too) opening at `i` with quote `q`.
    fn string(&mut self, i: usize, q: u8, interp: bool) -> usize {
        let triple = self.at(i + 1) == q && self.at(i + 2) == q;
        let (close, j) = if triple { (3, i + 3) } else { (1, i + 1) };
        self.body(j, q, q, close, interp)
    }

    /// The body of a string-like literal from `j` up to `close` copies of `end`
    /// (`open` for paired sigil delimiters is not counted: Elixir does not nest them).
    fn body(&mut self, mut j: usize, _open: u8, end: u8, close: usize, interp: bool) -> usize {
        let s = self.s;
        while j < s.len() {
            let b = s[j];
            if b == b'\\' {
                j += 2;
            } else if interp && b == b'#' && self.at(j + 1) == b'{' {
                j = self.code(j + 2, true);
            } else if b == end && (close == 1 || (self.at(j + 1) == end && self.at(j + 2) == end)) {
                return j + close;
            } else {
                j += 1;
            }
        }
        j
    }

    /// `~r/…/i`, `~s(…)`, `~S"""…"""`, `~HTML[…]`: lowercase sigils interpolate.
    fn sigil(&mut self, i: usize) -> usize {
        let mut j = i + 1;
        let interp = self.at(j).is_ascii_lowercase();
        while self.at(j).is_ascii_alphanumeric() {
            j += 1;
        }
        let d = self.at(j);
        let triple = matches!(d, b'"' | b'\'') && self.at(j + 1) == d && self.at(j + 2) == d;
        let end = match d {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            b'<' => b'>',
            b'/' | b'|' | b'"' | b'\'' => d,
            _ => return j,
        };
        let (close, start) = if triple { (3, j + 3) } else { (1, j + 1) };
        let mut k = self.body(start, d, end, close, interp);
        while self.at(k).is_ascii_alphabetic() {
            k += 1;
        }
        k
    }

    /// An alias chain `Seg(.Seg)*` at `i`.
    fn alias(&mut self, i: usize) -> usize {
        let s = self.s;
        let mut end = i;
        loop {
            let mut j = end;
            while j < s.len() && ident(s[j]) {
                j += 1;
            }
            end = j;
            if self.at(j) == b'.' && self.at(j + 1).is_ascii_uppercase() {
                end = j + 1;
                continue;
            }
            break;
        }
        if !self.m.elixir.is_empty() {
            let multi = self.at(end) == b'.' && self.at(end + 1) == b'{';
            let chain = std::str::from_utf8(&s[i..end]).unwrap_or("");
            if self.m.has_alias(chain, multi) {
                self.out.push((i, chain.to_owned()));
            }
        }
        end
    }

    /// `:atom` at `i`: a remote call `:mod.fun` to one of the Erlang modules counts.
    fn erlang(&mut self, i: usize) -> usize {
        let s = self.s;
        let mut j = i + 1;
        while j < s.len() && ident(s[j]) {
            j += 1;
        }
        if self.at(j) == b'.' && self.at(j + 1).is_ascii_lowercase() {
            let atom = std::str::from_utf8(&s[i + 1..j]).unwrap_or("");
            if self.m.erlang.contains(atom) {
                self.out.push((i, format!(":{atom}")));
            }
        }
        j
    }
}

fn site(path: &Path, s: &[u8], at: usize, module: String) -> UsageSite {
    let ls = s[..at]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |p| p + 1);
    let le = s[at..]
        .iter()
        .position(|b| *b == b'\n')
        .map_or(s.len(), |p| at + p);
    let line = s[..at].iter().filter(|b| **b == b'\n').count() as u32;
    let mut text = String::from_utf8_lossy(&s[ls..le]).trim().to_owned();
    if text.len() > 160 {
        let mut cut = 160;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push('…');
    }
    UsageSite {
        path: path.to_owned(),
        line,
        col: (at - ls) as u32,
        module,
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(elixir: &[&str], erlang: &[&str]) -> DepModules {
        DepModules {
            elixir: elixir.iter().map(|s| (*s).to_owned()).collect(),
            erlang: erlang.iter().map(|s| (*s).to_owned()).collect(),
            from: ModulesFrom::Source,
        }
    }

    fn count(src: &str, m: &DepModules) -> Vec<String> {
        let d = std::env::temp_dir().join(format!("iridis-usage-{}", std::process::id()));
        let _ = fs::create_dir_all(&d);
        let f = d.join(format!("f{}.ex", src.len()));
        fs::write(&f, src).unwrap();
        let r = find_usages(std::slice::from_ref(&f), m, 100);
        let _ = fs::remove_file(&f);
        r.sites.into_iter().map(|s| s.module).collect()
    }

    #[test]
    fn aliases_calls_and_erlang_modules() {
        let m = mods(
            &["Jason", "Jason.Encoder", "Jason.Fragment"],
            &["cowboy_req"],
        );
        let src = r##"defmodule MyApp.Api do
  alias Jason.{Encoder}
  @derive Jason.Encoder
  # Jason.encode!(x) in a comment does not count
  @moduledoc "Jason in a string does not count"
  def a(x), do: Jason.encode!(x)
  def b(x), do: "#{Jason.encode!(x)}"
  def c(r), do: :cowboy_req.reply(200, r)
  def d, do: MyApp.Jason.thing()
  def e, do: %Jason.Fragment{}
  def f, do: Jasonish.go()
  def g, do: :cowboy_req
  def h, do: {~r/Jason/, ~s(Jason #{Jason.Fragment}), ~S"""
  Jason
  """, 'Jason', ?#, Jason.decode!(""), :"Jason"}
  @doc """
  Jason.encode!/1 in a heredoc
  """
end
"##;
        assert_eq!(
            count(src, &m),
            [
                "Jason",
                "Jason.Encoder",
                "Jason",
                "Jason",
                ":cowboy_req",
                "Jason.Fragment",
                "Jason.Fragment",
                "Jason"
            ]
        );
    }

    #[test]
    fn modules_without_an_index() {
        let d = std::env::temp_dir().join(format!("iridis-usage-mods-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("lib")).unwrap();
        fs::create_dir_all(d.join("src")).unwrap();
        fs::write(
            d.join("lib/a.ex"),
            "defmodule Jason do\n  defmodule Helper do\n  end\nend\ndefmodule Jason.Encoder do\nend\n",
        )
        .unwrap();
        fs::write(d.join("src/cowboy_req.erl"), "-module(cowboy_req).\n").unwrap();
        let m = dep_modules(None, &d, "jason");
        assert_eq!(m.from, ModulesFrom::Source);
        assert_eq!(
            m.elixir.iter().map(String::as_str).collect::<Vec<_>>(),
            ["Helper", "Jason", "Jason.Encoder"]
        );
        assert!(m.erlang.contains("cowboy_req"));
        let _ = fs::remove_dir_all(&d);
        let g = dep_modules(None, &d, "plug_cowboy");
        assert_eq!(g.from, ModulesFrom::Guess);
        assert!(g.elixir.contains("PlugCowboy"));
    }

    #[test]
    fn camelize_app_names() {
        assert_eq!(camelize("plug_cowboy"), "PlugCowboy");
        assert_eq!(camelize("jason"), "Jason");
    }
}
