//! Runtime → source navigation (spec §8.8.3, ticket E-04; ADR 0295).
//!
//! The VM says where a module came from ([`ModuleSource`]: the compiled source path, the
//! object file and whether the loaded code is still the one on disk); this module turns it
//! into a [`SourceLink`] the editor can open, with the differences that make the link a
//! *compiled source* link stated: the VM runs older code than the last compile, the file
//! changed after the compile, or the editor has unsaved edits. Fact origin: *observed*
//! (spec §1.3); the link never claims more than the VM reported.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::protocol::{LoadStatus, ModuleSource, ObjectCode};

/// Where a module's code belongs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Under the project root (an umbrella's `apps/*` included), outside `deps/`.
    Project,
    /// A dependency (`deps/<name>`, or its `_build` output).
    Dependency(String),
    /// Elixir, OTP or another installed library outside the project.
    Toolchain,
    /// Not known (no object file, no compile info).
    Unknown,
}

/// One reason a link is "compiled source" rather than the current text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    /// The module was recompiled but the VM still runs the older code
    /// (`code:module_status/1` = `modified`): restart or reload to run the new code.
    VmRunsOlderCode,
    /// The object file is gone (`removed`), e.g. after `mix clean`.
    ObjectRemoved,
    /// The source file changed after the module was compiled.
    SourceChangedAfterCompile {
        /// Source mtime minus object mtime.
        by: Duration,
    },
    /// The editor has unsaved changes in the file.
    UnsavedEdits,
    /// The source file does not exist on this machine (built elsewhere; no installed copy
    /// was found).
    SourceMissing,
}

/// An openable location for a runtime module or function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLink {
    /// Module name (`Elixir.MyApp.Worker`).
    pub module: String,
    /// File to open (the compiled source path, or the installed copy of a toolchain
    /// module's source).
    pub path: PathBuf,
    /// Line, when the VM knows it (function or module definition); else open at the top.
    pub line: Option<u32>,
    /// Origin.
    pub origin: Origin,
    /// Why the link may not match what is on screen (empty: it does).
    pub differences: Vec<Difference>,
    /// The path is an installed copy of the source, not the one the compiler saw.
    pub remapped: bool,
}

impl SourceLink {
    /// The label is "compiled source" (spec §8.8.3): something differs.
    pub fn is_compiled_source(&self) -> bool {
        !self.differences.is_empty()
    }

    /// Whether the file can be opened.
    pub fn exists(&self) -> bool {
        !self.differences.contains(&Difference::SourceMissing)
    }

    /// Appends the stated difference, one clause per reason ("" when none).
    pub fn describe(&self, out: &mut String) {
        for (i, d) in self.differences.iter().enumerate() {
            if i > 0 {
                out.push_str("; ");
            }
            match d {
                Difference::VmRunsOlderCode => out.push_str(
                    "the VM runs code older than the last compile (restart or recompile in \
                     the VM to update)",
                ),
                Difference::ObjectRemoved => {
                    out.push_str("the compiled module was removed from disk")
                }
                Difference::SourceChangedAfterCompile { by } => {
                    out.push_str("the file changed ");
                    write_age(*by, out);
                    out.push_str(" after this module was compiled");
                }
                Difference::UnsavedEdits => out.push_str("the editor has unsaved changes"),
                Difference::SourceMissing => out.push_str("the source file is not on this machine"),
            }
        }
    }
}

fn write_age(d: Duration, out: &mut String) {
    let s = d.as_secs();
    let (n, unit) = if s < 120 {
        (s, "s")
    } else if s < 7200 {
        (s / 60, " min")
    } else if s < 172_800 {
        (s / 3600, " h")
    } else {
        (s / 86_400, " days")
    };
    let _ = std::fmt::Write::write_fmt(out, format_args!("{n}{unit}"));
}

/// What the editor knows about a file (the editor owns buffers; this crate does not).
pub trait BufferState {
    /// Whether `path` is open with unsaved changes.
    fn is_dirty(&self, path: &Path) -> bool;
}

/// No buffers open.
impl BufferState for () {
    fn is_dirty(&self, _: &Path) -> bool {
        false
    }
}

/// Builds the link for `m` (from [`RuntimeClient::source`](super::RuntimeClient::source)),
/// at `line` if the caller has a function line, else at the module's line. `root` is the
/// project root. Stats the source file once (and a candidate installed copy for toolchain
/// modules). `None` when the module is not loaded or has no compile info (preloaded
/// modules, code loaded from memory).
pub fn link(
    m: &ModuleSource,
    line: Option<u32>,
    root: &Path,
    buffers: &dyn BufferState,
) -> Option<SourceLink> {
    if m.status == LoadStatus::NotLoaded {
        return None;
    }
    let compiled = PathBuf::from(m.source.as_deref()?);
    let object = match &m.object {
        ObjectCode::File(f) => Some(PathBuf::from(f)),
        _ => None,
    };
    let origin = classify(&compiled, object.as_deref(), root, &m.object);
    let mut differences = Vec::new();
    match m.status {
        LoadStatus::Modified => differences.push(Difference::VmRunsOlderCode),
        LoadStatus::Removed => differences.push(Difference::ObjectRemoved),
        _ => {}
    }
    let (path, remapped, meta) = match std::fs::metadata(&compiled) {
        Ok(md) => (compiled, false, Some(md)),
        Err(_) => match object.as_deref().and_then(|o| installed_copy(&compiled, o)) {
            Some(p) => {
                let md = std::fs::metadata(&p).ok();
                (p, true, md)
            }
            None => (compiled, false, None),
        },
    };
    match &meta {
        None => differences.push(Difference::SourceMissing),
        // An installed copy is not what the user edits; its mtime says nothing.
        Some(md) if !remapped => {
            if let (Ok(src), Some(obj)) = (md.modified(), m.object_mtime) {
                let obj = UNIX_EPOCH + Duration::from_secs(obj.max(0) as u64);
                // Object mtimes have one-second resolution: allow it.
                if let Ok(by) = src.duration_since(obj + Duration::from_secs(1)) {
                    differences.push(Difference::SourceChangedAfterCompile {
                        by: by + Duration::from_secs(1),
                    });
                }
            }
        }
        Some(_) => {}
    }
    if meta.is_some() && buffers.is_dirty(&path) {
        differences.push(Difference::UnsavedEdits);
    }
    Some(SourceLink {
        module: m.module.clone(),
        path,
        line: line.or(m.line),
        origin,
        differences,
        remapped,
    })
}

fn classify(source: &Path, object: Option<&Path>, root: &Path, code: &ObjectCode) -> Origin {
    if let Ok(rel) = source.strip_prefix(root) {
        let mut parts = rel.components();
        return match parts.next() {
            Some(Component::Normal(d)) if d == "deps" => match parts.next() {
                Some(Component::Normal(name)) => Origin::Dependency(name.to_string_lossy().into()),
                _ => Origin::Project,
            },
            _ => Origin::Project,
        };
    }
    if let Some(o) = object
        && let Ok(rel) = o.strip_prefix(root)
    {
        // `_build/<env>/lib/<app>/ebin/...`: a dependency built in the project whose
        // source lives elsewhere (path or git dependency outside the root).
        let parts: Vec<_> = rel.components().collect();
        if let [
            Component::Normal(b),
            _,
            Component::Normal(l),
            Component::Normal(app),
            ..,
        ] = parts.as_slice()
            && *b == "_build"
            && *l == "lib"
        {
            return Origin::Dependency(app.to_string_lossy().into());
        }
        return Origin::Project;
    }
    match code {
        ObjectCode::File(_) | ObjectCode::Preloaded => Origin::Toolchain,
        _ => Origin::Unknown,
    }
}

/// For a module built elsewhere (Elixir and OTP releases record their build machine's
/// paths), the installed copy of its source next to its object file: the object is
/// `<app-dir>/ebin/<m>.beam`; the compiled path contains `/<app>/<rest>` with `<rest>`
/// starting at `lib/` or `src/`; the candidate is `<app-dir>/<rest>` if it exists.
fn installed_copy(compiled: &Path, object: &Path) -> Option<PathBuf> {
    let app_dir = object.parent()?.parent()?;
    let dir_name = app_dir.file_name()?.to_str()?;
    // `stdlib-6.2` → `stdlib`; Elixir's app dirs carry no version.
    let app = match dir_name.rsplit_once('-') {
        Some((a, v)) if v.starts_with(|c: char| c.is_ascii_digit()) => a,
        _ => dir_name,
    };
    let comps: Vec<_> = compiled.components().collect();
    for i in (0..comps.len().saturating_sub(1)).rev() {
        if comps[i].as_os_str() == app
            && matches!(comps[i + 1].as_os_str().to_str(), Some("lib" | "src"))
        {
            let mut p = app_dir.to_path_buf();
            for c in &comps[i + 1..] {
                p.push(c.as_os_str());
            }
            return p.is_file().then_some(p);
        }
    }
    None
}

/// Seconds since the Unix epoch of `t` (for comparisons with [`ModuleSource::object_mtime`]).
pub fn unix_secs(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().min(i64::MAX as u64) as i64)
}

/// The `defmodule` line for a module line the VM reported. Elixir's documentation chunk
/// annotates a module with its `@moduledoc` line when it has one (one or a few lines below
/// `defmodule`), and OTP 27+ Erlang modules with their `-moduledoc` line (below
/// `-module(...)`); the editor, which has the file's text anyway, calls this when it opens
/// the file. Looks at most 8 lines up; returns `line` unchanged when neither is found.
pub fn refine_module_line(text: &str, line: u32) -> u32 {
    if line == 0 {
        return line;
    }
    let lines: Vec<&str> = text.lines().take(line as usize).collect();
    let start = lines.len().saturating_sub(9);
    for (i, l) in lines.iter().enumerate().skip(start).rev() {
        if l.trim_start().starts_with("defmodule ") || l.starts_with("-module(") {
            return i as u32 + 1;
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_line_moves_to_defmodule() {
        let text = "defmodule A do\n  @moduledoc \"x\"\n  def f, do: 1\nend\n";
        assert_eq!(refine_module_line(text, 2), 1);
        assert_eq!(refine_module_line(text, 1), 1);
        assert_eq!(refine_module_line("-module(a).\n", 1), 1);
        let erl = "%% c\n-module(gen_server).\n-moduledoc \"\"\"\nx\n\"\"\".\n";
        assert_eq!(refine_module_line(erl, 3), 2);
        let far = "defmodule A do\n\n\n\n\n\n\n\n\n\n\n  @moduledoc false\n";
        assert_eq!(refine_module_line(far, 12), 12);
    }

    struct Dirty(PathBuf);
    impl BufferState for Dirty {
        fn is_dirty(&self, p: &Path) -> bool {
            p == self.0
        }
    }

    fn module(source: &Path, object: &Path, status: LoadStatus, mtime: i64) -> ModuleSource {
        ModuleSource {
            module: "Elixir.App.Worker".into(),
            status,
            object: ObjectCode::File(object.to_string_lossy().into_owned()),
            source: Some(source.to_string_lossy().into_owned()),
            object_mtime: Some(mtime),
            line: Some(1),
        }
    }

    #[test]
    fn staleness_and_origin() {
        let root = std::env::temp_dir().join({
            let mut s = String::from("iridis-source-link-");
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{}", std::process::id()));
            s
        });
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("lib/app/worker.ex");
        let dep = root.join("deps/jason/lib/jason.ex");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::create_dir_all(dep.parent().unwrap()).unwrap();
        std::fs::write(&src, "defmodule App.Worker do end\n").unwrap();
        std::fs::write(&dep, "").unwrap();
        let obj = root.join("_build/dev/lib/app/ebin/Elixir.App.Worker.beam");
        let now = unix_secs(SystemTime::now());

        // Compiled after the last write: fresh.
        let l = link(
            &module(&src, &obj, LoadStatus::Loaded, now + 5),
            Some(7),
            &root,
            &(),
        )
        .unwrap();
        assert_eq!(
            (l.origin.clone(), l.line, l.is_compiled_source()),
            (Origin::Project, Some(7), false)
        );

        // Source written 10 min after the compile, VM on older code, buffer dirty.
        let m = module(&src, &obj, LoadStatus::Modified, now - 600);
        let l = link(&m, None, &root, &Dirty(src.clone())).unwrap();
        assert_eq!(l.line, Some(1));
        assert!(matches!(
            l.differences.as_slice(),
            [
                Difference::VmRunsOlderCode,
                Difference::SourceChangedAfterCompile { .. },
                Difference::UnsavedEdits
            ]
        ));
        let mut s = String::new();
        l.describe(&mut s);
        assert!(s.contains("changed 10 min after"), "{s}");

        let d = link(
            &module(&dep, &obj, LoadStatus::Loaded, now + 5),
            None,
            &root,
            &(),
        )
        .unwrap();
        assert_eq!(d.origin, Origin::Dependency("jason".into()));

        // Built elsewhere, no installed copy: missing, toolchain.
        let far = Path::new("/nonexistent/build/lib/elixir/lib/enum.ex");
        let fobj = Path::new("/nonexistent/install/lib/elixir/ebin/Elixir.Enum.beam");
        let t = link(
            &module(far, fobj, LoadStatus::Loaded, now),
            None,
            &root,
            &(),
        )
        .unwrap();
        assert_eq!(t.origin, Origin::Toolchain);
        assert!(!t.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn installed_copy_of_toolchain_sources() {
        let base = std::env::temp_dir().join({
            let mut s = String::from("iridis-source-remap-");
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{}", std::process::id()));
            s
        });
        let app = base.join("lib/stdlib-6.2");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::create_dir_all(app.join("ebin")).unwrap();
        std::fs::write(app.join("src/lists.erl"), "").unwrap();
        let got = installed_copy(
            Path::new("/home/build/otp-abc/lib/stdlib/src/lists.erl"),
            &app.join("ebin/lists.beam"),
        );
        assert_eq!(got, Some(app.join("src/lists.erl")));
        let _ = std::fs::remove_dir_all(&base);
    }
}
