//! Which Mix invocations compile the project (T5, `compile.redundant`), and Mix's lock
//! messages (MX-05).
//!
//! Classification is conservative: a task is assumed to compile unless it is known not to.
//! Almost every Mix task that touches project code runs `compile` first (`run`, `test`,
//! `app.start`, `phx.server`, `release`, `xref`, `dialyzer`, `credo` via `app.config`...),
//! while the tasks that do not are a short, stable list (dependency fetching, Hex, archives,
//! generators). A new or custom task therefore counts as a compile until listed here.
//!
//! Two tasks depend on their arguments (checked in Elixir 1.20.5's `mix/tasks/format.ex` and
//! `help.ex`): `mix format` compiles the project when a formatter plugin is not loaded yet
//! (Phoenix projects list `Phoenix.LiveView.HTMLFormatter`) unless given `--no-compile`, and
//! `mix help app:<name>` compiles to find the application. [`compile_task`] looks at the
//! arguments; [`task_compiles`] alone treats both as compiling.

use std::ffi::OsStr;

/// Mix tasks that neither compile the project nor write its build directory, matched
/// exactly. Sources: `mix help` of Elixir 1.19/1.20 and Hex 2.8 (black-box), each task's
/// documentation.
const NON_COMPILING: &[&str] = &[
    "archive",
    "clean",
    "deps",
    "deps.clean",
    "deps.get",
    "deps.tree",
    "deps.unlock",
    "deps.update",
    "new",
    "phx.new",
    "phx.new.ecto",
    "phx.new.web",
];

/// Task prefixes that never compile the project: Hex (`hex.info`, `hex.outdated`, ...),
/// local installers (`local.hex`, `local.rebar`), archive management.
const NON_COMPILING_PREFIXES: &[&str] = &["hex.", "local.", "archive."];

/// True if the Mix task `task` compiles the project (or may: unknown tasks do).
pub fn task_compiles(task: &str) -> bool {
    !(NON_COMPILING.contains(&task) || NON_COMPILING_PREFIXES.iter().any(|p| task.starts_with(p)))
}

/// The Mix task an argument vector runs, if it runs Mix at all: `mix <task> ...`,
/// `elixir [opts] -S mix <task> ...`, `iex [opts] -S mix [<task> ...]`. A bare `mix` or
/// `iex -S mix` runs `run` (Mix's default task). Options before the task (`mix --version`)
/// yield the option, which is not a compiling task. Program names are compared without
/// directory, case or Windows extension (`mix.bat`).
pub fn mix_task<S: AsRef<OsStr>>(argv: &[S]) -> Option<String> {
    let (program, rest) = argv.split_first()?;
    let stem = program_stem(program.as_ref());
    let after_mix: &[S] = match stem.as_str() {
        "mix" => rest,
        "elixir" | "iex" => {
            let i = rest
                .windows(2)
                .position(|w| w[0].as_ref() == "-S" && program_stem(w[1].as_ref()) == "mix")?;
            &rest[i + 2..]
        }
        _ => return None,
    };
    let task = after_mix
        .first()
        .map(|t| t.as_ref().to_string_lossy().into_owned())
        .unwrap_or_else(|| "run".to_owned());
    Some(task)
}

/// For an audit record's argument vector: the task if it is a project compile.
pub fn compile_task<S: AsRef<OsStr>>(argv: &[S]) -> Option<String> {
    let task = mix_task(argv)?;
    (!task.starts_with('-') && compiles_with(&task, &argv[1..])).then_some(task)
}

/// True if Mix task `task` run with arguments `args` compiles the project: [`task_compiles`]
/// unless the arguments rule it out (`format --no-compile`, `help` without `app:`).
pub fn compiles_with<S: AsRef<OsStr>>(task: &str, args: &[S]) -> bool {
    let has =
        |pred: &dyn Fn(&str) -> bool| args.iter().any(|a| pred(&a.as_ref().to_string_lossy()));
    let avoided = match task {
        "format" => has(&|a| a == "--no-compile"),
        "help" => !has(&|a| a.starts_with("app:")),
        _ => false,
    };
    task_compiles(task) && !avoided
}

fn program_stem(program: &OsStr) -> String {
    // Both separators on every OS: audit records from Windows name `C:\...\mix.bat`.
    let full = program.to_string_lossy();
    let name = full
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    for ext in [".bat", ".cmd", ".exe", ".ps1"] {
        if let Some(s) = name.strip_suffix(ext) {
            return s.to_owned();
        }
    }
    name
}

/// Which Mix lock a job is waiting for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixLock {
    /// The build directory (`compile.*`, `deps.compile`).
    Build,
    /// The dependencies directory (`deps.get`, `deps.compile`).
    Deps,
}

/// Parses Mix's lock message (Mix 1.18+, `Mix.Sync.Lock` via `with_build_lock` /
/// `with_deps_lock`; ADR 0050): `Waiting for lock on the build directory (held by process
/// 12345)`. Returns the lock and the holder's OS PID when present.
pub fn parse_lock_wait(line: &str) -> Option<(MixLock, Option<u32>)> {
    const PREFIX: &str = "Waiting for lock on the ";
    let at = line.find(PREFIX)?;
    let rest = &line[at + PREFIX.len()..];
    let lock = if rest.starts_with("build directory") {
        MixLock::Build
    } else if rest.starts_with("deps directory") {
        MixLock::Deps
    } else {
        return None;
    };
    let pid = rest.split_once("held by process ").and_then(|(_, p)| {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok()
    });
    Some((lock, pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_tasks() {
        for t in [
            "compile",
            "test",
            "run",
            "phx.server",
            "deps.compile",
            "xref",
            "my.task",
            "format",
            "help",
        ] {
            assert!(task_compiles(t), "{t}");
        }
        for t in ["deps.get", "hex.outdated", "local.hex", "clean"] {
            assert!(!task_compiles(t), "{t}");
        }
    }

    #[test]
    fn finds_the_mix_task_in_argv() {
        assert_eq!(
            mix_task(&["/usr/bin/mix", "test", "--stale"]).as_deref(),
            Some("test")
        );
        assert_eq!(
            mix_task(&[r"C:\e\bin\MIX.BAT", "compile"]).as_deref(),
            Some("compile")
        );
        assert_eq!(mix_task(&["mix"]).as_deref(), Some("run"));
        assert_eq!(
            mix_task(&["iex", "--sname", "a", "-S", "mix"]).as_deref(),
            Some("run")
        );
        assert_eq!(
            mix_task(&["elixir", "--erl", "+S 2", "-S", "mix", "phx.server"]).as_deref(),
            Some("phx.server")
        );
        assert_eq!(mix_task(&["elixir", "probe.exs", "out.json"]), None);
        assert_eq!(mix_task(&["expert", "--stdio"]), None);
        assert_eq!(compile_task(&["mix", "--version"]), None);
        assert_eq!(compile_task(&["mix", "deps.get"]), None);
        assert_eq!(compile_task(&["iex", "-S", "mix"]).as_deref(), Some("run"));
        // Argument-dependent tasks.
        assert_eq!(compile_task(&["mix", "format"]).as_deref(), Some("format"));
        assert_eq!(
            compile_task(&["mix", "format", "--no-compile", "a.ex"]),
            None
        );
        assert_eq!(compile_task(&["mix", "help", "compile"]), None);
        assert_eq!(
            compile_task(&["mix", "help", "app:phoenix"]).as_deref(),
            Some("help")
        );
    }

    #[test]
    fn parses_lock_messages() {
        assert_eq!(
            parse_lock_wait("Waiting for lock on the build directory (held by process 4242)"),
            Some((MixLock::Build, Some(4242)))
        );
        assert_eq!(
            parse_lock_wait(
                "\u{1b}[31mWaiting for lock on the deps directory (held by process 7)\u{1b}[0m"
            ),
            Some((MixLock::Deps, Some(7)))
        );
        assert_eq!(
            parse_lock_wait("Waiting for lock on the build directory"),
            Some((MixLock::Build, None))
        );
        assert_eq!(parse_lock_wait("Compiling 3 files (.ex)"), None);
    }
}
