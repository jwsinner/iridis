//! Stack-frame lines: parsed, classified with D-03's rules (project, dependency,
//! Elixir/OTP; ADR 0254) and folded (O-01; ADR 0794).
//!
//! A frame line is Elixir's `    (app 1.2.3) lib/x.ex:12: Mod.fun/2`, its no-file form
//! `    (app 1.2.3) Mod.fun/2`, or a test's `    test/x_test.exs:7: (test)`. The
//! application decides the class through [`ide_exunit::FrameContext`] (cached per
//! application: one directory check per dependency, not per line).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ide_exunit::FrameClass;
use ide_exunit::event::Frame as ExFrame;

/// One parsed frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The application, when written.
    pub app: Option<String>,
    /// The file as written (relative to the application), when written.
    pub file: Option<String>,
    /// Line (1-based).
    pub line: Option<u32>,
    /// `Mod.fun/2`, `anonymous fn/1 in Mod.fun/1`, `(test)`.
    pub function: String,
    /// The module, when the function text names one.
    pub module: Option<String>,
}

/// Which side a frame is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// The project's code (shown, clickable).
    Project,
    /// A dependency (folded).
    Dependency,
    /// Elixir or OTP (folded).
    Toolchain,
}

/// Parses a stack-frame line (indented), or `None`.
pub fn parse(line: &str) -> Option<Frame> {
    let indent = line.len() - line.trim_start().len();
    if indent < 2 {
        return None;
    }
    let mut rest = line.trim_start();
    let mut app = None;
    if let Some(r) = rest.strip_prefix('(') {
        let close = r.find(')')?;
        let inner = &r[..close];
        let (name, vsn) = inner.split_once(' ')?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            || !vsn.bytes().next().is_some_and(|c| c.is_ascii_digit())
        {
            return None;
        }
        app = Some(name.to_owned());
        rest = r[close + 1..].strip_prefix(' ')?;
    }
    // `path:line: function`
    if let Some(colon) = find_location(rest) {
        let (path, after) = rest.split_at(colon.0);
        let line_no: u32 = after[1..colon.1].parse().ok()?;
        let function = after[colon.1..].strip_prefix(": ")?.to_owned();
        let module = module_of(&function);
        return Some(Frame {
            app,
            file: Some(path.to_owned()),
            line: Some(line_no),
            function,
            module,
        });
    }
    // `(app vsn) Mod.fun/2` (no file: generated code).
    app.as_ref()?;
    let looks_like_mfa = rest.contains('/') || rest.contains('(');
    // `Mod.fun(%Mod{a: 1}, :b)`: the arguments (an UndefinedFunctionError's first frame)
    // may hold spaces; the name before them may not (O-02, ADR 0851).
    let name = rest.split('(').next().unwrap_or(rest);
    (looks_like_mfa && !name.contains(' ') || rest.starts_with("anonymous fn")).then(|| Frame {
        module: module_of(rest),
        app,
        file: None,
        line: None,
        function: rest.to_owned(),
    })
}

/// In `lib/x.ex:12: …`: the byte index of the `:` after the path and the end of the line
/// number.
fn find_location(s: &str) -> Option<(usize, usize)> {
    const EXT: &[&str] = &[
        ".ex:", ".exs:", ".erl:", ".hrl:", ".eex:", ".heex:", ".yrl:", ".xrl:",
    ];
    for e in EXT {
        if let Some(p) = s.find(e) {
            let colon = p + e.len() - 1;
            let digits = s[colon + 1..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if digits > 0 && s[..p].bytes().all(|c| c != b' ') {
                return Some((colon, 1 + digits));
            }
        }
    }
    None
}

fn module_of(function: &str) -> Option<String> {
    let f = function
        .strip_prefix("anonymous fn")
        .and_then(|r| r.split(" in ").nth(1))
        .unwrap_or(function);
    let f = f.trim_start_matches(':');
    // Up to the last `.` before the function name.
    let name_end = f.find(['/', '(']).unwrap_or(f.len());
    let head = &f[..name_end];
    let dot = if let Some(q) = head.find(".\"") {
        q
    } else {
        head.rfind('.')?
    };
    let m = &head[..dot];
    (!m.is_empty()).then(|| m.to_owned())
}

/// Classifies frames with D-03's [`ide_exunit::FrameContext`], caching by application.
#[derive(Debug, Default)]
pub struct Classifier {
    ctx: ide_exunit::FrameContext,
    /// The directory test and script frames are relative to (the project root).
    root: PathBuf,
    by_app: HashMap<String, Side>,
}

impl Classifier {
    /// A classifier for a project at `root` with `ctx`'s applications and directories.
    pub fn new(ctx: ide_exunit::FrameContext, root: PathBuf) -> Classifier {
        Classifier {
            ctx,
            root,
            by_app: HashMap::new(),
        }
    }

    /// A classifier that knows only the project's application names (tests, pasted text
    /// without a project): other applications are dependencies unless Elixir's or OTP's.
    pub fn with_apps(apps: &[&str]) -> Classifier {
        let root = PathBuf::from("/nonexistent-project");
        Classifier::new(
            ide_exunit::FrameContext {
                apps: apps
                    .iter()
                    .map(|a| ((*a).to_owned(), root.join(a)))
                    .collect(),
                deps_dir: None,
                elixir_root: None,
            },
            root,
        )
    }

    /// The project's applications.
    pub fn apps(&self) -> impl Iterator<Item = &str> {
        self.ctx.apps.iter().map(|(n, _)| n.as_str())
    }

    /// Which side `f` is on.
    pub fn side(&mut self, f: &Frame) -> Side {
        match &f.app {
            Some(app) => {
                if let Some(s) = self.by_app.get(app) {
                    return *s;
                }
                let ex = ExFrame {
                    module: f.module.clone(),
                    function: Some(f.function.clone()),
                    arity: None,
                    file: f.file.clone(),
                    line: f.line,
                    app: Some(app.clone()),
                };
                let side = match self.ctx.frame(&ex, &self.root).class {
                    FrameClass::Project(_) => Side::Project,
                    FrameClass::Toolchain(_) => Side::Toolchain,
                    // An application that is neither the project's nor Elixir's or OTP's
                    // known ones is a dependency here (both fold the same way).
                    FrameClass::Dependency(_) | FrameClass::Unknown => Side::Dependency,
                };
                self.by_app.insert(app.clone(), side);
                side
            }
            None => match f.file.as_deref() {
                // Test and script frames have no application: relative paths are the
                // project's; Erlang files without an application are OTP's.
                Some(p) if p.ends_with(".erl") => Side::Toolchain,
                Some(p) if !Path::new(p).is_absolute() => Side::Project,
                Some(p) if Path::new(p).starts_with(&self.root) => Side::Project,
                _ => Side::Dependency,
            },
        }
    }
}

/// How folded frames are labelled: "+9 frames in deps and Elixir".
pub fn fold_label(n: usize, deps: bool, toolchain: bool) -> String {
    let where_ = match (deps, toolchain) {
        (true, true) => "deps and Elixir",
        (true, false) => "deps",
        _ => "Elixir and OTP",
    };
    format!("+{n} frame{} in {where_}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frame_forms() {
        let f =
            parse("    (shop 0.1.0) lib/shop/orders.ex:4: Shop.Pricing.line_total(%{qty: nil})")
                .unwrap();
        assert_eq!(f.app.as_deref(), Some("shop"));
        assert_eq!(f.file.as_deref(), Some("lib/shop/orders.ex"));
        assert_eq!(f.line, Some(4));
        assert_eq!(f.module.as_deref(), Some("Shop.Pricing"));
        let g =
            parse("    (stdlib 8.1.3) gen_server.erl:2460: :gen_server.try_handle_cast/3").unwrap();
        assert_eq!(g.module.as_deref(), Some("gen_server"));
        let h = parse("    (shop 0.1.0) ShopWeb.Router.browser/2").unwrap();
        assert_eq!(h.file, None);
        let t = parse("       test/shop/o01_failure_test.exs:7: (test)").unwrap();
        assert_eq!(t.app, None);
        let e = parse(r#"    (elixir 1.20.5) lib/enum.ex:1725: Enum."-map/2-lists^map/1-1-"/2"#)
            .unwrap();
        assert_eq!(e.module.as_deref(), Some("Enum"));
        let a = parse(
            "    (shop 0.1.0) lib/shop/orders.ex:31: anonymous fn/1 in Shop.Orders.build_lines/1",
        )
        .unwrap();
        assert_eq!(a.module.as_deref(), Some("Shop.Orders"));
        assert!(parse("  Parameters: %{}").is_none());
        assert!(parse("Pid: #PID<0.1.0>").is_none());
    }

    #[test]
    fn sides() {
        let mut c = Classifier::with_apps(&["shop"]);
        let side = |c: &mut Classifier, l: &str| c.side(&parse(l).unwrap());
        assert_eq!(
            side(&mut c, "    (shop 0.1.0) lib/a.ex:1: A.b/0"),
            Side::Project
        );
        assert_eq!(
            side(&mut c, "    (phoenix 1.8.19) lib/p.ex:1: P.c/5"),
            Side::Dependency
        );
        assert_eq!(
            side(&mut c, "    (elixir 1.20.5) lib/enum.ex:1: Enum.map/2"),
            Side::Toolchain
        );
        assert_eq!(
            side(
                &mut c,
                "    (stdlib 8.1.3) gen_server.erl:1: :gen_server.x/3"
            ),
            Side::Toolchain
        );
        assert_eq!(
            side(&mut c, "       test/a_test.exs:7: (test)"),
            Side::Project
        );
        assert_eq!(fold_label(9, true, true), "+9 frames in deps and Elixir");
    }
}
