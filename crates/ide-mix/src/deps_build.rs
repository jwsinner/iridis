//! A dependency build that was interrupted (ADR 1001): what Mix says, what the files show,
//! and the job that repairs it.
//!
//! Mix decides whether a generated file is up to date by modification times only
//! (`Mix.Compilers.Erlang`: an output newer than its source is not compiled again). yecc
//! and leex write their parser or lexer (`deps/<dep>/src/<name>.erl`) next to its
//! `.yrl`/`.xrl` source, in place. When the VM is stopped while one is being written (the
//! IDE closed or killed during the first compile of the dependencies, a terminal's Ctrl+C,
//! a laptop that shut down), the file is left half written and *newer* than its source, so
//! every later build skips generating it and fails compiling it: "could not compile
//! dependency :erlex". A SIGTERM does not help: the VM stops its processes, and the write
//! with them (reproduced with Credo's `erlex`, ADR 1001). Mix's own repair is
//! `mix deps.compile <dep> --force`, which generates and compiles everything of that
//! dependency again, but it is not enough here: `--force` removes the dependency's
//! `_build/<env>/lib/<dep>` and leaves the half-written source, still newer than its
//! `.yrl`, so the rebuild fails the same way (checked on Elixir 1.20.5, ADR 1001).
//!
//! - [`failed_dependency`] reads Mix's words from a job's output, for any dependency.
//! - [`inspect`] tells whether the files show an interrupted build: a generated source
//!   with no record, in any environment's build of the dependency, that its generation ever
//!   finished (Mix writes `.mix/compile.yecc`/`compile.leex` only after a whole batch).
//! - [`rebuild_request`] is the repair, a Mix job through the queue like any other (trust,
//!   one writer per build root): right before it starts, the dependency's generated parser
//!   and lexer sources are removed ([`generated_sources`]; Mix makes them again from their
//!   `.yrl`/`.xrl`), then `mix deps.compile <dep> --force` builds the rest from scratch.
//!
//! Nothing else here changes a file, and nothing runs unasked: the user is offered the
//! rebuild.

use std::path::{Path, PathBuf};

use crate::jobs::{JobKind, JobRequest};

/// The dependency Mix could not compile, from its words in a job's output
/// (`could not compile dependency :erlex, "mix compile" failed. …`).
pub fn failed_dependency(text: &str) -> Option<String> {
    const SAYS: &str = "could not compile dependency :";
    let at = text.find(SAYS)? + SAYS.len();
    let name: String = text[at..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    (!name.is_empty()).then_some(name)
}

/// What the files say about a dependency's failed build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildState {
    /// A build was interrupted: these generated sources (relative to the dependency's
    /// folder, `src/erlex_parser.erl`) were never recorded as finished.
    Interrupted(Vec<String>),
    /// Nothing shows an interruption (the build may have failed for another reason; a
    /// rebuild from scratch still repairs one that was interrupted in a way the files do
    /// not show, a half-written `.beam`).
    Unknown,
}

/// The generator manifests Mix writes after a batch (`Mix.Tasks.Compile.Yecc`/`Leex`).
const GENERATORS: &[(&str, &str)] = &[("yrl", "compile.yecc"), ("xrl", "compile.leex")];

/// What the files of dependency `dep` of the project at `root` show (`deps/<dep>`, every
/// environment's `_build/<env>/lib/<dep>`). Reads a few directories; no file is changed.
pub fn inspect(root: &Path, dep: &str) -> BuildState {
    let src = root.join("deps").join(dep).join("src");
    let Ok(rd) = std::fs::read_dir(&src) else {
        return BuildState::Unknown;
    };
    let builds = builds_of(root, dep);
    let mut half = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        for (ext, manifest) in GENERATORS {
            let out = src.join(format!("{stem}.erl"));
            if p.extension().is_some_and(|x| x == *ext)
                && out.is_file()
                && !builds
                    .iter()
                    .any(|b| b.join(".mix").join(manifest).is_file())
                && !finished(&out)
            {
                half.push(format!("src/{stem}.erl"));
            }
        }
    }
    half.sort();
    if half.is_empty() {
        BuildState::Unknown
    } else {
        BuildState::Interrupted(half)
    }
}

/// Whether Mix marked `out` as finished: `Mix.Compilers.Erlang` sets each output it
/// finished to the compile's timestamp, a whole second, so a modification time with a
/// sub-second part was written and never finished. On a file system that keeps whole
/// seconds only, every output looks finished (the wording is then the general one).
fn finished(out: &Path) -> bool {
    std::fs::metadata(out)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .is_none_or(|d| d.subsec_nanos() == 0)
}

/// `_build/<env>/lib/<dep>` of every environment built so far.
fn builds_of(root: &Path, dep: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join("_build")) else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.path().join("lib").join(dep))
        .filter(|p| p.is_dir())
        .collect()
}

/// The sources yecc and leex generated in dependency `dep` (`deps/<dep>/src/<name>.erl`
/// beside a `<name>.yrl` or `<name>.xrl`): Mix's outputs, which it makes again.
pub fn generated_sources(root: &Path, dep: &str) -> Vec<PathBuf> {
    let src = root.join("deps").join(dep).join("src");
    let Ok(rd) = std::fs::read_dir(&src) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| GENERATORS.iter().any(|(ext, _)| x == *ext))
        })
        .filter_map(|p| {
            let erl = p.with_extension("erl");
            erl.is_file().then_some(erl)
        })
        .collect();
    out.sort();
    out
}

/// The repair: right before it starts (the queue's hook: trust checked, the build root's
/// writer), the dependency's [`generated_sources`] are removed; then `mix deps.compile <dep>
/// --force` in `mix_env`, at the project's root, generates and compiles it all again.
pub fn rebuild_request(root: &Path, dep: &str, mix_env: &str) -> JobRequest {
    JobRequest::new(JobKind::DepsCompile, root)
        .args(rebuild_args(dep))
        .mix_env(mix_env)
        .before_start(rebuild_hook(root, dep))
}

/// The rebuild's arguments to `mix deps.compile`.
pub fn rebuild_args(dep: &str) -> [String; 2] {
    [dep.to_owned(), "--force".to_owned()]
}

/// The rebuild's start hook: [`remove_generated`].
pub fn rebuild_hook(root: &Path, dep: &str) -> crate::jobs::StartHook {
    let (root, dep) = (root.to_path_buf(), dep.to_owned());
    crate::jobs::StartHook::new(move || {
        remove_generated(&root, &dep);
    })
}

/// Removes the dependency's [`generated_sources`] (what a failed removal leaves, Mix's
/// build then reports). Returns how many were removed.
pub fn remove_generated(root: &Path, dep: &str) -> usize {
    generated_sources(root, dep)
        .iter()
        .filter(|f| std::fs::remove_file(f).is_ok())
        .count()
}

/// The offer in plain words (N-01's tone): what happened and what Rebuild does.
pub fn explain(dep: &str, state: &BuildState) -> String {
    match state {
        BuildState::Interrupted(files) => format!(
            "A build of the dependency {dep} was interrupted and left {} half written, so \
             Mix cannot compile {dep}. Rebuild {dep} to generate and compile it again.",
            files
                .iter()
                .map(|f| f.rsplit('/').next().unwrap_or(f))
                .collect::<Vec<_>>()
                .join(" and ")
        ),
        BuildState::Unknown => format!(
            "Mix could not compile the dependency {dep}. If a build of it was interrupted, \
             rebuilding it from scratch repairs it."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIX: &str = "==> erlex\nCompiling 2 files (.erl)\nsrc/erlex_parser.erl:812:1: syntax error before: \n\
        could not compile dependency :erlex, \"mix compile\" failed. Errors may have been logged \
        above. You can recompile this dependency with \"mix deps.compile erlex --force\", update \
        it with \"mix deps.update erlex\" or clean it with \"mix deps.clean erlex\"\n";

    #[test]
    fn mix_names_the_dependency() {
        assert_eq!(failed_dependency(MIX).as_deref(), Some("erlex"));
        assert_eq!(
            failed_dependency("** (Mix) could not compile dependency :phoenix_live_view, x")
                .as_deref(),
            Some("phoenix_live_view")
        );
        assert_eq!(failed_dependency("could not compile dependency :"), None);
        assert_eq!(failed_dependency("Compiling 3 files (.ex)"), None);
    }

    #[test]
    fn a_generated_source_never_recorded_is_an_interrupted_build() {
        let t = std::env::temp_dir().join(format!("iridis-depsbuild-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let src = t.join("deps/erlex/src");
        std::fs::create_dir_all(&src).unwrap();
        for f in ["erlex_parser.yrl", "erlex_lexer.xrl", "other.erl"] {
            std::fs::write(src.join(f), "x").unwrap();
        }
        // Not generated yet: nothing to say.
        assert_eq!(inspect(&t, "erlex"), BuildState::Unknown);
        let at = |secs: u64, nanos: u32| {
            std::time::UNIX_EPOCH + std::time::Duration::new(1_800_000_000 + secs, nanos)
        };
        let write = |f: &str, t| {
            std::fs::write(src.join(f), "-module(x).").unwrap();
            std::fs::File::options()
                .write(true)
                .open(src.join(f))
                .unwrap()
                .set_modified(t)
                .unwrap();
        };
        // Both unrecorded (a failed build since dropped the manifests): the lexer was
        // finished (a whole second), the parser was not.
        write("erlex_lexer.erl", at(1, 0));
        write("erlex_parser.erl", at(1, 335_108_962));
        std::fs::create_dir_all(t.join("_build/dev/lib/erlex")).unwrap();
        let s = inspect(&t, "erlex");
        assert_eq!(
            s,
            BuildState::Interrupted(vec!["src/erlex_parser.erl".into()])
        );
        assert!(explain("erlex", &s).contains("left erlex_parser.erl half written"));
        // A manifest in any environment's build records it as finished.
        let mix = t.join("_build/test/lib/erlex/.mix");
        std::fs::create_dir_all(&mix).unwrap();
        std::fs::write(mix.join("compile.yecc"), "x").unwrap();
        assert_eq!(inspect(&t, "erlex"), BuildState::Unknown);
        assert_eq!(inspect(&t, "missing"), BuildState::Unknown);
        assert_eq!(
            generated_sources(&t, "erlex"),
            [src.join("erlex_lexer.erl"), src.join("erlex_parser.erl")]
        );
        let r = rebuild_request(&t, "erlex", "dev");
        assert!(r.before_start.is_some());
        assert_eq!(remove_generated(&t, "erlex"), 2);
        assert!(generated_sources(&t, "erlex").is_empty());
        assert!(src.join("other.erl").is_file() && src.join("erlex_parser.yrl").is_file());
        assert_eq!(r.kind, JobKind::DepsCompile);
        assert_eq!(r.args, ["erlex", "--force"]);
        assert_eq!(r.mix_env.as_deref(), Some("dev"));
        let _ = std::fs::remove_dir_all(&t);
    }
}
