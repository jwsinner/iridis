//! Stack-frame and compiler-location links in terminal and log output (RE-02; ADR 0413).
//!
//! [`find`] scans one line of text for `path:line` and `path:line:column` where the path
//! ends in an Elixir or Erlang source extension, with the frame's application when the
//! line has Elixir's `(app 1.2.3) lib/x.ex:3: Mod.fun/2` form. It allocates nothing and
//! touches no file: the UI calls it for the rows it draws or hovers.
//!
//! [`resolve`] turns a link into a file on disk (checked with `exists`, off the UI thread)
//! and says where it is: the workspace (editable), a dependency in `deps/` or the
//! toolchain's Elixir/OTP sources (both opened read-only, like runtime → source in ADR
//! 0345), or elsewhere (read-only). A link whose file does not exist stays plain text.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// Source extensions a link may end in.
const EXTENSIONS: &[&str] = &[
    ".ex", ".exs", ".erl", ".hrl", ".eex", ".heex", ".leex", ".sface", ".yrl", ".xrl",
];

/// A location found in a line of text. Ranges are byte ranges into that line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// What to underline: the path through the line (and column) number.
    pub span: Range<usize>,
    /// The path as written.
    pub path: Range<usize>,
    /// Line number (1-based).
    pub line: u32,
    /// Column (1-based), if written.
    pub column: Option<u32>,
    /// The frame's application (`app` in `(app 1.2.3) lib/x.ex:3`), if written.
    pub app: Option<Range<usize>>,
    /// The application's version, if written.
    pub vsn: Option<Range<usize>>,
}

impl Link {
    /// The path text.
    pub fn path_in<'a>(&self, text: &'a str) -> &'a str {
        &text[self.path.clone()]
    }

    /// The application name, if written.
    pub fn app_in<'a>(&self, text: &'a str) -> Option<&'a str> {
        self.app.clone().map(|r| &text[r])
    }

    /// The application version, if written.
    pub fn vsn_in<'a>(&self, text: &'a str) -> Option<&'a str> {
        self.vsn.clone().map(|r| &text[r])
    }
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'_' | b'-' | b'.' | b'/' | b'\\' | b'@' | b'+' | b'~' | b'%'
                // In file names (ZED-32: `test (1).ex`, `[id].ex`, `notes#2.ex`); an
                // opening bracket the path does not close is cut off (`trim_open`).
                | b'(' | b')' | b'[' | b']' | b'#'
        )
        || b >= 0x80
}

/// Moves `start` past opening brackets that `text[start..end]` does not close, so
/// `(lib/x.ex:3)` links `lib/x.ex` and `(1).ex` keeps its own. Linear in the path.
fn trim_open(b: &[u8], mut start: usize, end: usize) -> usize {
    let path = &b[start..end];
    let count = |c: u8| path.iter().filter(|&&x| x == c).count();
    let (mut paren, mut square) = (
        count(b'(') as isize - count(b')') as isize,
        count(b'[') as isize - count(b']') as isize,
    );
    while start < end {
        match b[start] {
            b'(' if paren > 0 => paren -= 1,
            b'[' if square > 0 => square -= 1,
            _ => break,
        }
        start += 1;
    }
    start
}

fn digits(b: &[u8], from: usize) -> (usize, u32) {
    let mut j = from;
    let mut n: u32 = 0;
    while j < b.len() && b[j].is_ascii_digit() {
        n = n.saturating_mul(10).saturating_add((b[j] - b'0') as u32);
        j += 1;
    }
    (j, n)
}

/// Appends the links in `text` to `out`, left to right.
pub fn find(text: &str, out: &mut Vec<Link>) {
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(rel) = b[i..].iter().position(|&c| c == b':') {
        let colon = i + rel;
        i = colon + 1;
        let (j, line) = digits(b, colon + 1);
        if j == colon + 1 || line == 0 {
            continue;
        }
        // The path: back from the colon over path characters.
        let mut start = colon;
        while start > 0 && is_path_byte(b[start - 1]) {
            start -= 1;
        }
        start = trim_open(b, start, colon);
        // A Windows drive letter (`C:\` or `C:/`).
        if start >= 2
            && b[start - 1] == b':'
            && b[start - 2].is_ascii_alphabetic()
            && (start == 2 || !is_path_byte(b[start - 3]))
            && matches!(b.get(start), Some(b'/' | b'\\'))
        {
            start -= 2;
        }
        let path = &text[start..colon];
        if !EXTENSIONS
            .iter()
            .any(|e| path.len() > e.len() && path.ends_with(e))
        {
            continue;
        }
        let (mut end, mut column) = (j, None);
        if b.get(j) == Some(&b':') {
            let (k, c) = digits(b, j + 1);
            if k > j + 1 && c > 0 {
                end = k;
                column = Some(c);
            }
        }
        let (app, vsn) = app_before(b, start);
        out.push(Link {
            span: start..end,
            path: start..colon,
            line,
            column,
            app,
            vsn,
        });
        i = end;
    }
}

/// `(app vsn) ` right before byte `start`.
type AppVsn = (Option<Range<usize>>, Option<Range<usize>>);

fn app_before(b: &[u8], start: usize) -> AppVsn {
    if start < 4 || b[start - 1] != b' ' || b[start - 2] != b')' {
        return (None, None);
    }
    let close = start - 2;
    let lo = close.saturating_sub(120);
    let Some(open) = b[lo..close]
        .iter()
        .rposition(|&c| c == b'(')
        .map(|p| lo + p)
    else {
        return (None, None);
    };
    let inner = open + 1..close;
    let name_end = b[inner.clone()]
        .iter()
        .position(|&c| c == b' ')
        .map_or(close, |p| open + 1 + p);
    let name = open + 1..name_end;
    let valid = !name.is_empty()
        && b[name.clone()]
            .iter()
            .all(|&c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_');
    if !valid {
        return (None, None);
    }
    let vsn = (name_end < close).then(|| name_end + 1..close);
    (Some(name), vsn.filter(|r| !r.is_empty()))
}

/// Where a resolved link's file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// In the project, outside `deps/` and `_build/`: opened for editing.
    Workspace,
    /// A dependency's source in `deps/<name>/` (read-only).
    Dependency(String),
    /// Elixir's or OTP's sources (read-only), with the application's name.
    Toolchain(String),
    /// Anywhere else, `_build/` included (read-only).
    Other,
}

/// A link resolved to a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The file.
    pub path: PathBuf,
    /// Line (1-based).
    pub line: u32,
    /// Column (1-based), if known.
    pub column: Option<u32>,
    /// Where it is.
    pub origin: Origin,
}

impl Target {
    /// Opened read-only (anything but the workspace's own sources).
    pub fn read_only(&self) -> bool {
        self.origin != Origin::Workspace
    }
}

/// Where links are looked up.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    /// The project root.
    pub root: PathBuf,
    /// The directory the process runs in (relative paths are tried here first).
    pub cwd: PathBuf,
    /// The project's dependencies (`<root>/deps` unless `MIX_DEPS_PATH` says otherwise).
    pub deps: PathBuf,
    /// The project's applications: `(name, directory)` (the root app, umbrella children).
    pub apps: Vec<(String, PathBuf)>,
    /// Elixir's library directory (`<elixir>/lib`, holding `elixir/`, `ex_unit/`, …).
    pub elixir_lib: Option<PathBuf>,
    /// OTP's library directory (`<otp>/lib`, holding `stdlib-6.2/`, …).
    pub otp_lib: Option<PathBuf>,
}

impl Roots {
    /// Roots for a project at `root` whose processes run in `cwd`, with the toolchain's
    /// `elixir` and `erl` executables (symlinks followed) and the umbrella children found
    /// under `<root>/apps/` (reads one directory).
    pub fn for_project(
        root: &Path,
        cwd: &Path,
        root_app: Option<&str>,
        elixir: Option<&Path>,
        erl: Option<&Path>,
    ) -> Roots {
        let mut apps = Vec::new();
        if let Some(a) = root_app {
            apps.push((a.to_owned(), root.to_owned()));
        }
        if let Ok(rd) = std::fs::read_dir(root.join("apps")) {
            for e in rd.flatten() {
                let p = e.path();
                if p.join("mix.exs").is_file()
                    && let Some(n) = p.file_name().and_then(|n| n.to_str())
                {
                    apps.push((n.to_owned(), p));
                }
            }
        }
        let tool_root = |exe: &Path| -> Option<PathBuf> {
            let real = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_owned());
            Some(real.parent()?.parent()?.to_owned())
        };
        let otp_lib = erl.and_then(tool_root).and_then(|r| {
            [r.join("lib"), r.join("lib").join("erlang").join("lib")]
                .into_iter()
                .find(|l| has_otp_apps(l))
        });
        Roots {
            root: root.to_owned(),
            cwd: cwd.to_owned(),
            deps: std::env::var_os("MIX_DEPS_PATH")
                .map(PathBuf::from)
                .map(|d| if d.is_absolute() { d } else { root.join(d) })
                .unwrap_or_else(|| root.join("deps")),
            apps,
            elixir_lib: elixir.and_then(tool_root).map(|r| r.join("lib")),
            otp_lib,
        }
    }
}

fn has_otp_apps(lib: &Path) -> bool {
    std::fs::read_dir(lib).is_ok_and(|rd| {
        rd.flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with("stdlib-"))
    })
}

fn is_absolute(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/')
        || p.starts_with("\\\\")
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

/// A relative path with spaces in its name (ZED-32: `lib/my file.ex:3`): the link starts
/// after the last space, so when that is no file, the words before it are tried, nearest
/// first, up to [`WIDEN_WORDS`], in the process's folder and the project.
fn widened(
    text: &str,
    link: &Link,
    roots: &Roots,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let b = text.as_bytes();
    let end = link.path.end;
    let mut start = link.path.start;
    for _ in 0..WIDEN_WORDS {
        if start < 2 || b[start - 1] != b' ' || !is_path_byte(b[start - 2]) {
            return None;
        }
        start -= 1;
        while start > 0 && is_path_byte(b[start - 1]) {
            start -= 1;
        }
        let from = trim_open(b, start, end);
        let rel = &text[from..end];
        let rel = rel.strip_prefix("./").unwrap_or(rel);
        let found = if is_absolute(rel) {
            Some(PathBuf::from(rel)).filter(|p| exists(p))
        } else {
            [roots.cwd.join(rel), roots.root.join(rel)]
                .into_iter()
                .find(|p| exists(p))
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Words before a link tried for a file name with spaces.
const WIDEN_WORDS: usize = 4;

/// Resolves `link` (found in `text`) against `roots`; `exists` says whether a file exists.
/// `None` if no candidate exists.
pub fn resolve(
    text: &str,
    link: &Link,
    roots: &Roots,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<Target> {
    let raw = link.path_in(text);
    let rel = raw.strip_prefix("./").unwrap_or(raw);
    let mut candidates: Vec<PathBuf> = Vec::new();
    if is_absolute(rel) {
        candidates.push(PathBuf::from(rel));
    } else if let Some(app) = link.app_in(text) {
        for (name, dir) in &roots.apps {
            if name == app {
                candidates.push(dir.join(rel));
            }
        }
        candidates.push(roots.deps.join(app).join(rel));
        if let Some(lib) = &roots.elixir_lib {
            candidates.push(lib.join(app).join(rel));
        }
        if let Some(lib) = &roots.otp_lib {
            let dir = match link.vsn_in(text) {
                Some(v) => {
                    let mut d = String::with_capacity(app.len() + v.len() + 1);
                    d.push_str(app);
                    d.push('-');
                    d.push_str(v);
                    Some(lib.join(d))
                }
                None => find_versioned(lib, app),
            };
            if let Some(d) = dir {
                // OTP frames name the file alone (`gen_server.erl`).
                candidates.push(d.join("src").join(rel));
                candidates.push(d.join(rel));
            }
        }
    } else {
        candidates.push(roots.cwd.join(rel));
        candidates.push(roots.root.join(rel));
        for (_, dir) in &roots.apps {
            candidates.push(dir.join(rel));
        }
    }
    let path = match candidates.into_iter().find(|p| exists(p)) {
        Some(p) => p,
        None => widened(text, link, roots, exists)?,
    };
    let path = normalize(&path);
    let origin = classify(&path, roots);
    Some(Target {
        path,
        line: link.line,
        column: link.column,
        origin,
    })
}

fn find_versioned(lib: &Path, app: &str) -> Option<PathBuf> {
    let rd = std::fs::read_dir(lib).ok()?;
    let mut best: Option<PathBuf> = None;
    for e in rd.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n.len() > app.len() && n.starts_with(app) && n.as_bytes()[app.len()] == b'-' {
            let p = e.path();
            if best.as_ref().is_none_or(|b| p > *b) {
                best = Some(p);
            }
        }
    }
    best
}

/// Removes `.` and resolves `..` lexically.
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn classify(path: &Path, roots: &Roots) -> Origin {
    if let Ok(rest) = path.strip_prefix(&roots.deps)
        && let Some(Component::Normal(name)) = rest.components().next()
    {
        return Origin::Dependency(name.to_string_lossy().into_owned());
    }
    for lib in [&roots.elixir_lib, &roots.otp_lib].into_iter().flatten() {
        if let Ok(rest) = path.strip_prefix(lib)
            && let Some(Component::Normal(name)) = rest.components().next()
        {
            let n = name.to_string_lossy();
            let app = n.split_once('-').map_or(&*n, |(a, _)| a);
            return Origin::Toolchain(app.to_owned());
        }
    }
    if let Ok(rest) = path.strip_prefix(&roots.root) {
        let in_build = rest
            .components()
            .any(|c| c.as_os_str() == "_build" || c.as_os_str() == "deps");
        return if in_build {
            Origin::Other
        } else {
            Origin::Workspace
        };
    }
    Origin::Other
}

#[cfg(test)]
mod tests {
    use super::*;

    type Found = (String, u32, Option<u32>, Option<String>, Option<String>);

    fn links(s: &str) -> Vec<Found> {
        let mut v = Vec::new();
        find(s, &mut v);
        v.iter()
            .map(|l| {
                (
                    s[l.span.clone()].to_owned(),
                    l.line,
                    l.column,
                    l.app_in(s).map(str::to_owned),
                    l.vsn_in(s).map(str::to_owned),
                )
            })
            .collect()
    }

    #[test]
    fn finds_elixir_stack_frames_and_compiler_locations() {
        assert_eq!(
            links("    (my_app 0.1.0) lib/my_app/foo.ex:12: MyApp.Foo.bar/2"),
            [(
                "lib/my_app/foo.ex:12".into(),
                12,
                None,
                Some("my_app".into()),
                Some("0.1.0".into())
            )]
        );
        assert_eq!(
            links("** (CompileError) lib/foo.ex:3:7: undefined function x/0"),
            [("lib/foo.ex:3:7".into(), 3, Some(7), None, None)]
        );
        assert_eq!(
            links("    └─ test/foo_test.exs:12:5: FooTest.\"test x\"/1"),
            [("test/foo_test.exs:12:5".into(), 12, Some(5), None, None)]
        );
        assert_eq!(
            links("    (stdlib 6.2) gen_server.erl:2345: :gen_server.try_handle_call/4"),
            [(
                "gen_server.erl:2345".into(),
                2345,
                None,
                Some("stdlib".into()),
                Some("6.2".into())
            )]
        );
        assert_eq!(
            links("    deps/phoenix/lib/phoenix/router.ex:402: x"),
            [(
                "deps/phoenix/lib/phoenix/router.ex:402".into(),
                402,
                None,
                None,
                None
            )]
        );
        assert_eq!(
            links(r"error C:\work\app\lib\a.ex:9: boom"),
            [(r"C:\work\app\lib\a.ex:9".into(), 9, None, None, None)]
        );
        assert_eq!(
            links("/home/u/p/lib/a.ex:1 and lib/b.exs:2"),
            [
                ("/home/u/p/lib/a.ex:1".into(), 1, None, None, None),
                ("lib/b.exs:2".into(), 2, None, None, None)
            ]
        );
        // Not source locations.
        assert!(links("iex:12: (file)").is_empty());
        assert!(links("nofile:3: x").is_empty());
        assert!(links("http://localhost:4000/").is_empty());
        assert!(links("12:30:01.123 [info] Running").is_empty());
        assert!(links("lib/a.ex:0").is_empty());
        assert!(links(".ex:5").is_empty());
        assert!(links("").is_empty());
        // `(Elixir 1.20)` is not an application name (upper case).
        assert_eq!(links("(Bad X) lib/a.ex:1")[0].3, None);
    }

    fn roots() -> Roots {
        Roots {
            root: PathBuf::from("/p"),
            cwd: PathBuf::from("/p/apps/web"),
            deps: PathBuf::from("/p/deps"),
            apps: vec![
                ("web".into(), PathBuf::from("/p/apps/web")),
                ("core".into(), PathBuf::from("/p/apps/core")),
            ],
            elixir_lib: Some(PathBuf::from("/ex/lib")),
            otp_lib: Some(PathBuf::from("/otp/lib")),
        }
    }

    fn target(line: &str, files: &[&str]) -> Option<Target> {
        let mut v = Vec::new();
        find(line, &mut v);
        let exists = |p: &Path| files.iter().any(|f| Path::new(f) == p);
        resolve(line, &v[0], &roots(), &exists)
    }

    /// ZED-32: file names with spaces, brackets and `#`. On main `test (1).ex:3` and
    /// `[id].ex:2` were no link at all (the bracket ended the path, leaving `.ex`), and
    /// `my file.ex:3` linked `file.ex`, which is no file. Brackets around a location are
    /// still not part of it.
    #[test]
    fn odd_file_names_link_and_resolve() {
        let one = |line: &str, file: &str| {
            let t = target(line, &[file]).unwrap_or_else(|| panic!("{line}: no target"));
            assert_eq!(t.path, PathBuf::from(file), "{line}");
            t
        };
        one(
            "    lib/web/test (1).ex:3: Web.f/0",
            "/p/apps/web/lib/web/test (1).ex",
        );
        one("lib/live/[id].ex:2", "/p/apps/web/lib/live/[id].ex");
        one("notes#2.ex:4", "/p/apps/web/notes#2.ex");
        let t = one(
            "** (CompileError) lib/my file.ex:3:7: undefined",
            "/p/lib/my file.ex",
        );
        assert_eq!((t.line, t.column), (3, Some(7)));
        one("lib/a b c.ex:1", "/p/apps/web/lib/a b c.ex");
        one(
            "/home/u/My Project/lib/x.ex:9",
            "/home/u/My Project/lib/x.ex",
        );
        // Brackets around the location are not in the path.
        assert_eq!(links("warning (lib/a.ex:3)")[0].0, "lib/a.ex:3");
        assert_eq!(links("[lib/a.ex:3]")[0].0, "lib/a.ex:3");
        one("see (lib/web/a.ex:3)", "/p/apps/web/lib/web/a.ex");
        // Nothing found: still no target, and the frame's app prefix is not a file name.
        assert!(target("lib/nope here.ex:1", &[]).is_none());
        let t = target(
            "(core 0.1.0) lib/core/x.ex:3: Core.X.f/0",
            &["/p/apps/core/lib/core/x.ex"],
        )
        .unwrap();
        assert_eq!(t.path, PathBuf::from("/p/apps/core/lib/core/x.ex"));
    }

    /// ZED-29: lines built to make a link scanner backtrack stay linear: a megabyte of
    /// URL-like text with brackets, of brackets before a location, and of colons.
    #[test]
    #[allow(clippy::disallowed_macros)] // HOT-OK: tests only
    fn pathological_lines_scan_in_linear_time() {
        let budget = if cfg!(debug_assertions) {
            std::time::Duration::from_millis(1500)
        } else {
            std::time::Duration::from_millis(50)
        };
        let lines = [
            format!("http://a{}", "(".repeat(1 << 20)),
            format!("{}x.ex:1", "(".repeat(1 << 20)),
            "x.ex:1:".repeat(1 << 17),
            format!("{}.ex:1", "a b ".repeat(1 << 18)),
            ":1".repeat(1 << 19),
        ];
        for l in &lines {
            let t = std::time::Instant::now();
            let mut v = Vec::new();
            find(l, &mut v);
            for link in v.iter().take(1000) {
                let _ = resolve(l, link, &roots(), &|_| false);
            }
            assert!(t.elapsed() < budget, "{} bytes: {:?}", l.len(), t.elapsed());
        }
    }

    #[test]
    fn resolves_workspace_dependency_and_toolchain_files() {
        let t = target(
            "(core 0.1.0) lib/core/x.ex:3: Core.X.f/0",
            &["/p/apps/core/lib/core/x.ex"],
        )
        .unwrap();
        assert_eq!(t.path, PathBuf::from("/p/apps/core/lib/core/x.ex"));
        assert_eq!(t.origin, Origin::Workspace);
        assert!(!t.read_only());
        let t = target(
            "(phoenix 1.7.14) lib/phoenix/router.ex:402: Phoenix.Router.call/2",
            &["/p/deps/phoenix/lib/phoenix/router.ex"],
        )
        .unwrap();
        assert_eq!(t.origin, Origin::Dependency("phoenix".into()));
        assert!(t.read_only());
        let t = target(
            "(elixir 1.20.5) lib/enum.ex:4567: Enum.map/2",
            &["/ex/lib/elixir/lib/enum.ex"],
        )
        .unwrap();
        assert_eq!(t.origin, Origin::Toolchain("elixir".into()));
        let t = target(
            "(stdlib 6.2) gen_server.erl:2345: :gen_server.x/4",
            &["/otp/lib/stdlib-6.2/src/gen_server.erl"],
        )
        .unwrap();
        assert_eq!(t.origin, Origin::Toolchain("stdlib".into()));
        assert_eq!(t.line, 2345);
        // Relative: the process's directory first, then the root.
        let t = target("lib/web/a.ex:1", &["/p/apps/web/lib/web/a.ex"]).unwrap();
        assert_eq!(t.origin, Origin::Workspace);
        let t = target("deps/plug/lib/plug.ex:9", &["/p/deps/plug/lib/plug.ex"]).unwrap();
        assert_eq!(t.origin, Origin::Dependency("plug".into()));
        let t = target("./config/../mix.exs:2", &["/p/apps/web/config/../mix.exs"]).unwrap();
        assert_eq!(t.path, PathBuf::from("/p/apps/web/mix.exs"));
        let t = target("/p/_build/dev/lib/x.ex:1", &["/p/_build/dev/lib/x.ex"]).unwrap();
        assert_eq!(t.origin, Origin::Other);
        let t = target("/elsewhere/x.ex:1", &["/elsewhere/x.ex"]).unwrap();
        assert!(t.read_only());
        // Missing files stay plain text.
        assert_eq!(target("lib/missing.ex:1", &[]), None);
    }

    #[test]
    fn roots_from_this_toolchain() {
        // Tolerates a machine without Elixir: only the shape is checked.
        let dir = std::env::temp_dir();
        let r = Roots::for_project(&dir, &dir, Some("x"), None, None);
        assert_eq!(r.apps[0].0, "x");
        assert_eq!(r.deps, dir.join("deps"));
    }
}
