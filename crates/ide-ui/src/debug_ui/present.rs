//! How the debugger names and groups what the engine reports (DBG-10; ADR 0553): Elixir
//! names for modules and functions, process labels, frame classes and the collapsed
//! dependency/OTP runs of a call stack, breakpoint states in words. Pure functions over
//! strings and paths, so the rules are unit-tested without a window.

use std::borrow::Cow;
use std::path::Path;

/// A module as an Elixir user writes it: `Elixir.Shop.Catalog` → `Shop.Catalog`,
/// `cowboy_stream_h` → `:cowboy_stream_h`.
pub fn module_name(m: &str) -> Cow<'_, str> {
    match m.strip_prefix("Elixir.") {
        Some(rest) => Cow::Borrowed(rest),
        None => Cow::Owned(format!(":{m}")),
    }
}

/// An atom as Elixir prints it, for registered names: `Elixir.Shop.Catalog` →
/// `Shop.Catalog`, `logger` → `:logger`.
pub fn atom_name(a: &str) -> Cow<'_, str> {
    module_name(a)
}

/// A function of `module` as Elixir's stack traces write it.
///
/// - `index/2` → `ShopWeb.ProductController.index/2`
/// - `-get_product!/1-fun-0-` (arity 0) → `anonymous fn/0 in Shop.Catalog.get_product!/1`
/// - `-inlined-…`, `__info__` and other compiler names are kept as they are.
pub fn function_label(module: &str, function: &str, arity: u8) -> String {
    let m = module_name(module);
    if let Some((outer, _n)) = anonymous_fn(function) {
        return format!("anonymous fn/{arity} in {m}.{outer}");
    }
    format!("{m}.{function}/{arity}")
}

/// A frame's function and its module apart, for a stack row (function first, as IntelliJ
/// and Xcode show frames): `index/2` and `ShopWeb.ProductController`;
/// `anonymous fn/0 in get_product!/1` and `Shop.Catalog`.
pub fn function_parts(module: &str, function: &str, arity: u8) -> (String, String) {
    let m = module_name(module).into_owned();
    if let Some((outer, _n)) = anonymous_fn(function) {
        return (format!("anonymous fn/{arity} in {outer}"), m);
    }
    (format!("{function}/{arity}"), m)
}

/// A process label without its module's namespace: `Bandit.DelegatingHandler.init/1` →
/// `DelegatingHandler.init/1` (the tooltip has the whole name).
pub fn short_label(label: &str) -> &str {
    // Only `Module.fun/arity` (an initial call), never a registered name or a pid.
    let Some(head) = label.find('/').map(|i| &label[..i]) else {
        return label;
    };
    if label.contains(' ') || label.starts_with('#') {
        return label;
    }
    // The module's last segment starts after the second-to-last dot of `A.B.fun`.
    let dots: Vec<usize> = head.match_indices('.').map(|(i, _)| i).collect();
    match dots.len() {
        0 | 1 => label,
        n => &label[dots[n - 2] + 1..],
    }
}

/// `-name/arity-fun-N-` → (`name/arity`, N).
pub fn anonymous_fn(f: &str) -> Option<(&str, u32)> {
    let body = f.strip_prefix('-')?.strip_suffix('-')?;
    let i = body.rfind("-fun-")?;
    let n = body[i + 5..].parse().ok()?;
    let outer = &body[..i];
    outer.contains('/').then_some((outer, n))
}

/// Where a frame's code comes from, for emphasis and collapsing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameClass {
    /// The project's own code: shown in full, emphasised.
    Project,
    /// A dependency (`deps/<name>/…`): collapsed with its neighbours.
    Dependency(Box<str>),
    /// Elixir, OTP or ERTS: collapsed.
    Toolchain,
}

impl FrameClass {
    /// Collapsed in a run of similar frames.
    pub fn is_library(&self) -> bool {
        !matches!(self, FrameClass::Project)
    }

    /// The group label of a run of this class (`plug`, `Elixir/OTP`).
    pub fn group_name(&self) -> &str {
        match self {
            FrameClass::Project => "project",
            FrameClass::Dependency(d) => d,
            FrameClass::Toolchain => "Elixir/OTP",
        }
    }
}

/// The class of a frame from its compiled source path and module (`root`: the project).
pub fn frame_class(file: Option<&Path>, module: &str, root: Option<&Path>) -> FrameClass {
    if let (Some(f), Some(root)) = (file, root)
        && let Ok(rel) = f.strip_prefix(root)
    {
        let mut parts = rel.components().map(|c| c.as_os_str().to_string_lossy());
        match parts.next().as_deref() {
            Some("deps") => {
                if let Some(d) = parts.next() {
                    return FrameClass::Dependency(d.into());
                }
            }
            // An umbrella's or the project's own build output is not source.
            Some("_build") => {}
            Some(_) => return FrameClass::Project,
            None => {}
        }
    }
    if let Some(f) = file {
        // `…/deps/plug/lib/plug/conn.ex` outside the root (a path dependency's deps).
        let s = f.to_string_lossy();
        if let Some(i) = s.rfind("/deps/").or_else(|| s.rfind("\\deps\\")) {
            let rest = &s[i + 6..];
            let name = rest.split(['/', '\\']).next().unwrap_or("");
            if !name.is_empty() {
                return FrameClass::Dependency(name.into());
            }
        }
    }
    let _ = module;
    FrameClass::Toolchain
}

/// Whether the function is compiler-generated rather than written by the user: Elixir's
/// `__info__`/`__struct__`/`__using__` family, `-inlined-` funs, and frames without a line.
pub fn is_generated(function: &str, line: Option<u32>) -> bool {
    line.is_none()
        || (function.starts_with("__") && function.ends_with("__"))
        || function.starts_with("-inlined-")
        || function.starts_with("-fun.")
}

/// A frame of a stack as the panel shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackRow {
    /// One frame (its index in the stack).
    Frame(usize),
    /// A collapsed run of library frames: first index, count, the group's name.
    Group {
        /// First frame of the run.
        first: usize,
        /// Frames in the run.
        len: usize,
        /// `plug`, `Elixir/OTP`, or `plug, cowboy` for a mixed run.
        label: String,
    },
}

/// The rows of a stack whose frames have `classes` (top first): project frames one per
/// row; each run of two or more library frames collapsed into a group unless `open`
/// contains its first index. The top frame is never collapsed (it is where the process is).
pub fn stack_rows(classes: &[FrameClass], open: &[usize]) -> Vec<StackRow> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < classes.len() {
        if i == 0 || !classes[i].is_library() {
            out.push(StackRow::Frame(i));
            i += 1;
            continue;
        }
        let first = i;
        while i < classes.len() && classes[i].is_library() {
            i += 1;
        }
        let len = i - first;
        if len < 2 || open.contains(&first) {
            out.extend((first..i).map(StackRow::Frame));
            continue;
        }
        let mut names: Vec<&str> = Vec::new();
        for c in &classes[first..i] {
            let n = c.group_name();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let label = if names.len() > 3 {
            format!("{}, {} and {} more", names[0], names[1], names.len() - 2)
        } else {
            names.join(", ")
        };
        out.push(StackRow::Group { first, len, label });
    }
    out
}

/// `840 µs`, `12.4 ms`, `3.2 s`: how long an evaluation took (DBG-05).
pub fn micros(us: u64) -> String {
    match us {
        0..1_000 => format!("{us} µs"),
        1_000..1_000_000 => format!("{:.1} ms", us as f64 / 1e3),
        _ => format!("{:.1} s", us as f64 / 1e6),
    }
}

/// `#PID<0.512.0>` for a local pid (the debugged node is the local one, ADR 0526).
pub fn pid_text(id: u32, serial: u32) -> String {
    format!("#PID<0.{id}.{serial}>")
}

/// A paused process's label (registered name, else initial call, else the pid) and its
/// detail line.
pub fn process_label(
    registered: Option<&str>,
    initial: Option<(&str, &str, u8)>,
    id: u32,
    serial: u32,
) -> (String, String) {
    let pid = pid_text(id, serial);
    if let Some(n) = registered {
        return (atom_name(n).into_owned(), pid);
    }
    if let Some((m, f, a)) = initial {
        return (function_label(m, f, a), pid);
    }
    (pid.clone(), String::new())
}

/// How long ago, for "paused 3.2 s": below 10 s with a tenth, then whole units.
pub fn elapsed_text(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms} ms"),
        1_000..=9_999 => format!("{}.{} s", ms / 1000, (ms % 1000) / 100),
        10_000..=59_999 => format!("{} s", ms / 1000),
        60_000..=3_599_999 => format!("{} min {} s", ms / 60_000, (ms % 60_000) / 1000),
        _ => format!("{} h {} min", ms / 3_600_000, (ms % 3_600_000) / 60_000),
    }
}

/// The engine's reason a breakpoint is not armed, as a sentence for its tooltip.
pub fn unverified_reason(reason: &str) -> Cow<'static, str> {
    Cow::Borrowed(match reason {
        "not_in_function" => "This line is not inside a function",
        "no_code_at_or_after_line" => "No code at or after this line in its function",
        "not_loaded" => "The module is not loaded yet; the breakpoint arms when it loads",
        // DBG-13 (ADR 0650): refused while Mix was still starting the app.
        "not_on_code_path" => {
            "The app is still starting; the breakpoint arms once its module is on the code path"
        }
        "stale_beam" => "The running code is older than the file: recompile to arm it",
        "otp_module" => "OTP's own modules cannot have breakpoints (the debugger uses them)",
        // ADR 1143: Elixir's applications (Enum, Logger, Mix…) and modules that load code.
        "elixir_module" => {
            "Elixir's own modules cannot have breakpoints (the debugger and evaluation use them)"
        }
        "on_load" => {
            "The module runs code when it loads (@on_load or a NIF): it is not reloaded for a \
             breakpoint"
        }
        "debugger_module" => "The debugger's own modules cannot have breakpoints",
        "preloaded" => "Preloaded VM modules cannot have breakpoints",
        "cover_compiled" => "The module is cover-compiled (a test coverage run)",
        "no_beam_file" => "The module has no .beam file to instrument",
        "no_debug_info" => "The module was compiled without debug info",
        "unreadable_beam" => "The module's .beam file could not be read",
        "compile_failed" => "Instrumenting the module failed",
        "load_failed" => "Loading the instrumented module failed",
        "old_code_in_use" => "Waiting for processes still running the module's old code",
        _ => return Cow::Owned(format!("Not armed ({reason})")),
    })
}

/// A file's path for display: relative to `root` when inside it, else the file name and
/// its parent directory.
pub fn short_path(p: &Path, root: Option<&Path>) -> String {
    if let Some(r) = root
        && let Ok(rel) = p.strip_prefix(r)
    {
        return rel.to_string_lossy().into_owned();
    }
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    match p.parent().and_then(|d| d.file_name()) {
        Some(d) => format!("{}/{name}", d.to_string_lossy()),
        None => name.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn elixir_names() {
        assert_eq!(
            function_label("Elixir.ShopWeb.ProductController", "index", 2),
            "ShopWeb.ProductController.index/2"
        );
        assert_eq!(
            function_label("Elixir.Shop.Catalog", "-get_product!/1-fun-0-", 0),
            "anonymous fn/0 in Shop.Catalog.get_product!/1"
        );
        assert_eq!(
            function_label("cowboy_stream_h", "execute", 3),
            ":cowboy_stream_h.execute/3"
        );
        assert_eq!(anonymous_fn("-fun-0-"), None);
        assert_eq!(atom_name("Elixir.Shop.Catalog"), "Shop.Catalog");
        assert_eq!(atom_name("logger"), ":logger");
    }

    #[test]
    fn processes_are_named_like_observer_does() {
        assert_eq!(
            process_label(Some("Elixir.Shop.Catalog"), None, 512, 0),
            ("Shop.Catalog".into(), "#PID<0.512.0>".into())
        );
        assert_eq!(
            process_label(
                None,
                Some(("cowboy_stream_h", "request_process", 3)),
                700,
                1
            )
            .0,
            ":cowboy_stream_h.request_process/3"
        );
        assert_eq!(process_label(None, None, 9, 0).0, "#PID<0.9.0>");
    }

    #[test]
    fn frame_classes_and_collapsed_runs() {
        let root = PathBuf::from("/w/phoenix");
        let c = |f: &str, m: &str| frame_class(Some(Path::new(f)), m, Some(&root));
        assert_eq!(
            c(
                "/w/phoenix/lib/shop_web/controllers/product_controller.ex",
                "Elixir.ShopWeb.ProductController"
            ),
            FrameClass::Project
        );
        assert_eq!(
            c(
                "/w/phoenix/deps/phoenix/lib/phoenix/router.ex",
                "Elixir.Phoenix.Router"
            ),
            FrameClass::Dependency("phoenix".into())
        );
        assert_eq!(
            c("/otp/lib/stdlib-6/src/proc_lib.erl", "proc_lib"),
            FrameClass::Toolchain
        );
        assert_eq!(
            frame_class(None, "erlang", Some(&root)),
            FrameClass::Toolchain
        );
        let p = FrameClass::Project;
        let plug = FrameClass::Dependency("plug".into());
        let phx = FrameClass::Dependency("phoenix".into());
        let otp = FrameClass::Toolchain;
        let classes = [
            p.clone(),
            phx.clone(),
            phx,
            plug.clone(),
            p,
            plug,
            otp.clone(),
            otp,
        ];
        assert_eq!(
            stack_rows(&classes, &[]),
            [
                StackRow::Frame(0),
                StackRow::Group {
                    first: 1,
                    len: 3,
                    label: "phoenix, plug".into()
                },
                StackRow::Frame(4),
                StackRow::Group {
                    first: 5,
                    len: 3,
                    label: "plug, Elixir/OTP".into()
                },
            ]
        );
        // An opened group shows its frames; a lone library frame is never grouped; the top
        // frame is always shown.
        assert_eq!(stack_rows(&classes, &[1]).len(), 6);
        let lone = [
            FrameClass::Toolchain,
            FrameClass::Project,
            FrameClass::Toolchain,
        ];
        assert_eq!(
            stack_rows(&lone, &[]),
            [StackRow::Frame(0), StackRow::Frame(1), StackRow::Frame(2)]
        );
    }

    #[test]
    fn generated_frames() {
        assert!(is_generated("__info__", Some(1)));
        assert!(is_generated("call", None));
        assert!(!is_generated("index", Some(7)));
        assert!(!is_generated("-get_product!/1-fun-0-", Some(33)));
    }

    #[test]
    fn texts() {
        assert_eq!(elapsed_text(250), "250 ms");
        assert_eq!(elapsed_text(3_240), "3.2 s");
        assert_eq!(elapsed_text(42_000), "42 s");
        assert_eq!(elapsed_text(125_000), "2 min 5 s");
        assert_eq!(
            unverified_reason("not_loaded"),
            "The module is not loaded yet; the breakpoint arms when it loads"
        );
        assert!(unverified_reason("not_on_code_path").starts_with("The app is still starting"));
        assert_eq!(unverified_reason("weird"), "Not armed (weird)");
        let root = PathBuf::from("/w/p");
        assert_eq!(
            short_path(Path::new("/w/p/lib/a.ex"), Some(&root)),
            "lib/a.ex"
        );
        assert_eq!(
            short_path(Path::new("/otp/src/proc_lib.erl"), Some(&root)),
            "src/proc_lib.erl"
        );
    }

    #[test]
    fn frames_and_processes_read_short() {
        assert_eq!(
            function_parts("Elixir.ShopWeb.ProductController", "index", 2),
            ("index/2".to_owned(), "ShopWeb.ProductController".to_owned())
        );
        assert_eq!(
            function_parts("Elixir.Shop.Catalog", "-get_product!/1-fun-0-", 0).0,
            "anonymous fn/0 in get_product!/1"
        );
        assert_eq!(
            short_label("Bandit.DelegatingHandler.init/1"),
            "DelegatingHandler.init/1"
        );
        assert_eq!(short_label("Shop.Repo"), "Shop.Repo");
        assert_eq!(short_label(":proc_lib.init_p/5"), ":proc_lib.init_p/5");
        assert_eq!(short_label("cowboy_clock.init/1"), "cowboy_clock.init/1");
        assert_eq!(short_label("#PID<0.512.0>"), "#PID<0.512.0>");
        assert_eq!(
            short_label("Phoenix.PubSub.Supervisor"),
            "Phoenix.PubSub.Supervisor"
        );
    }
}
