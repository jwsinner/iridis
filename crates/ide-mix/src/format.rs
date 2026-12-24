//! `mix format` on an unsaved buffer (ticket C-07, spec ED-05; ADR 0360): the fallback when
//! Expert is not ready or cannot format.
//!
//! The buffer goes on stdin to a small runner (`crates/ide-mix/elixir/format.exs`) started
//! with the project's `elixir` in the Mix project's root. It formats through
//! `Mix.Tasks.Format.formatter_for_file/2`, the function behind
//! `mix format --stdin-filename <file> -`, so the `.formatter.exs` that `mix format` in that
//! root would use applies: umbrella `subdirectories`, `import_deps` (fetched dependencies)
//! and `plugins` (already compiled). Unlike the task it never compiles (on Elixir 1.19 the
//! task compiles the project when a plugin is not loaded, and `--no-compile` exists from
//! 1.20 only; C-05: the IDE adds no compile work), never starts Mix listeners, and writes
//! its answer to a file, so whatever `mix.exs` prints cannot corrupt the formatted text.
//! Nothing is cached here: every call reads the configuration afresh, so an edit to
//! `.formatter.exs` or a newly fetched dependency applies at once.
//!
//! Trusted projects only (G9): the spawn goes through the [`TrustedProject`] token.
//! [`inputs`] says, without running anything, whether `mix format` would format a file at
//! all (its `.formatter.exs` `inputs`; format on save asks, ADR 1086).

pub mod inputs;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ide_proc::{ExitInfo, Supervisor};
use serde::Deserialize;

use crate::doctor::ToolKind;
use crate::run::{self, RunError};
use crate::toolchain::Toolchain;
use crate::trust::TrustedProject;

/// The runner's source, as shipped.
pub const SCRIPT: &str = include_str!("../elixir/format.exs");

/// `-e` code (no `"`, `%`, `!`, `^`, `&`, `|`, `<`, `>`: `elixir.bat` passes it through
/// `cmd.exe` unchanged, as the probe's).
const RUN: &str = "IridisFormat.main(System.argv())";

/// Deadline for an explicit Format Document (`mix format` boots a VM and loads the project:
/// 0.4 s on the dev machine; a cold file cache or an antivirus scan makes it seconds).
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// The formatted text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Formatted {
    /// The whole formatted file.
    pub text: String,
    /// What the process wrote to stderr (warnings), possibly empty.
    pub stderr: String,
    /// Wall time of the formatter process (toolchain time, ADR 0111).
    pub elapsed: Duration,
}

/// Why `mix format` gave no text. `Display` is one line for a status bar; [`output`] is the
/// full text for "show output".
///
/// [`output`]: FormatError::output
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatError {
    /// The toolchain was not resolved trusted for this file, or trust was revoked (G9).
    Untrusted,
    /// The file is not inside a Mix project (no `mix.exs` above it within the trusted root).
    NoProject,
    /// The toolchain has no usable `elixir`.
    NoElixir,
    /// No cache directory, or the runner could not be installed there.
    Install(String),
    /// The formatter could not be started.
    Spawn(String),
    /// No answer in time; the process was stopped.
    TimedOut(Duration),
    /// The buffer does not parse; the buffer is left unchanged.
    Syntax {
        /// 1-based line and column, when Mix reported them.
        line: Option<u32>,
        /// See `line`.
        column: Option<u32>,
        /// The parser's message (`missing terminator: )`).
        message: String,
        /// The parser's full report (with the source excerpt).
        output: String,
    },
    /// `import_deps` names a dependency that is not fetched for this environment.
    MissingDependency {
        /// The dependency (`ecto`).
        dep: String,
        /// Mix's message.
        output: String,
    },
    /// A formatter plugin is not compiled (formatting never compiles; run Mix: Compile).
    PluginNotCompiled {
        /// The plugin modules that are not loadable.
        plugins: Vec<String>,
    },
    /// Any other failure (`mix.exs` or `.formatter.exs` raised, a plugin raised, the VM
    /// crashed, ...).
    Failed {
        /// Exit status.
        exit: Option<ExitInfo>,
        /// One line (`(Mix) ...`, `exit code 1`).
        message: String,
        /// Stack trace, or what the process wrote to stderr and stdout.
        output: String,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Formatting runs Mix; trust the folder to format."),
            Self::NoProject => f.write_str("Not in a Mix project: no mix.exs above this file."),
            Self::NoElixir => f.write_str("No working Elixir in the project's toolchain."),
            Self::Install(e) => write!(f, "The formatter runner could not be installed: {e}"),
            Self::Spawn(e) => write!(f, "The formatter could not be started: {e}"),
            Self::TimedOut(d) => write!(
                f,
                "Formatting did not finish within {:.0} s and was stopped.",
                d.as_secs_f64()
            ),
            Self::Syntax {
                line: Some(l),
                message,
                ..
            } => write!(f, "Syntax error on line {l}: {message}"),
            Self::Syntax { message, .. } => write!(f, "Syntax error: {message}"),
            Self::MissingDependency { dep, .. } => write!(
                f,
                "The formatter imports :{dep}, which is not fetched: run Mix: Get Dependencies."
            ),
            Self::PluginNotCompiled { plugins } => write!(
                f,
                "Formatter plugin {} not compiled: run Mix: Compile (formatting never compiles).",
                match plugins.as_slice() {
                    [one] => format!("{one} is"),
                    many => format!("{} are", many.join(", ")),
                }
            ),
            Self::Failed { message, .. } => write!(f, "mix format failed: {message}"),
        }
    }
}

impl std::error::Error for FormatError {}

impl FormatError {
    /// Mix's full output for "show output" (empty when there is none).
    pub fn output(&self) -> &str {
        match self {
            Self::Syntax { output, .. }
            | Self::MissingDependency { output, .. }
            | Self::Failed { output, .. } => output,
            _ => "",
        }
    }
}

/// The directory `mix format` runs in for `file`: the outermost directory between the
/// trusted `root` and `file` that has a `mix.exs` (an umbrella's root rather than its app,
/// as `mix format` in a terminal at the project root). `None` if there is none.
pub fn project_dir(root: &Path, file: &Path) -> Option<PathBuf> {
    let mut best = None;
    let mut dir = file.parent();
    while let Some(d) = dir {
        if !d.starts_with(root) {
            break;
        }
        if d.join("mix.exs").is_file() {
            best = Some(d.to_path_buf());
        }
        if d == root {
            break;
        }
        dir = d.parent();
    }
    best
}

/// The per-user cache directory for the runner (`<cache>/iridis/format`, next to the
/// project probe's), or `None`.
pub fn default_cache_dir() -> Option<PathBuf> {
    crate::project::probe::default_cache_dir().and_then(|p| p.parent().map(|d| d.join("format")))
}

/// Installs the runner into `dir` (content-addressed name, temp file and rename, as the
/// probe's) and returns its path.
pub fn install(dir: &Path) -> io::Result<PathBuf> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in SCRIPT.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let path = dir.join(format!("format-{h:016x}.exs"));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() == SCRIPT.len() as u64) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    let tmp = unique(dir, "tmp");
    std::fs::write(&tmp, SCRIPT)?;
    match std::fs::rename(&tmp, &path) {
        Ok(()) => Ok(path),
        Err(_) if std::fs::metadata(&path).is_ok_and(|m| m.len() == SCRIPT.len() as u64) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(path)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

static SEQ: AtomicU32 = AtomicU32::new(0);

fn unique(dir: &Path, ext: &str) -> PathBuf {
    dir.join(format!(
        "format-{}-{}.{ext}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// The runner's answer (`format.exs`).
#[derive(Deserialize)]
struct Answer {
    ok: bool,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    column: Option<u32>,
    #[serde(default)]
    dep: String,
    #[serde(default)]
    plugins: Vec<String>,
}

/// Formats `text`, the unsaved buffer of `file`, as `mix format` in the file's Mix project
/// would (see the module docs). Blocking (a BEAM boot, ~0.35 s on the dev machine): call
/// off the UI thread. The formatted text is returned as is (Elixir's formatter writes `\n`;
/// convert for CRLF files with `ide_doc::reformat::with_line_ending`).
pub fn mix_format(
    sup: &Supervisor,
    project: &TrustedProject,
    toolchain: &Toolchain,
    file: &Path,
    text: String,
    timeout: Duration,
) -> Result<Formatted, FormatError> {
    if toolchain.trusted_for(file) != Some(project) {
        return Err(FormatError::Untrusted);
    }
    let dir = project_dir(project.root(), file).ok_or(FormatError::NoProject)?;
    let elixir = toolchain
        .tool_command(ToolKind::Elixir)
        .ok_or(FormatError::NoElixir)?;
    let cache = default_cache_dir()
        .ok_or_else(|| FormatError::Install("no cache directory (HOME unset)".into()))?;
    let script =
        install(&cache).map_err(|e| FormatError::Install(format!("{}: {e}", cache.display())))?;
    let out = unique(&cache, "json");
    let mix_env = std::env::var("MIX_ENV")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "dev".to_owned());
    let spec = elixir
        .arg("-r")
        .arg(&script)
        .args(["-e", RUN])
        .arg(file)
        .arg(&out)
        .cwd(&dir)
        .env("MIX_ENV", mix_env);
    let t0 = Instant::now();
    let captured = run::capture_input(sup, Some(project), spec, Some(text), 1 << 20, timeout);
    let elapsed = t0.elapsed();
    let answer = std::fs::read(&out);
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(out.with_extension("json.tmp"));
    let c = captured.map_err(|e| match e {
        RunError::Spawn(e) => FormatError::Spawn(e.to_string()),
        RunError::TimedOut(d) => FormatError::TimedOut(d),
    })?;
    let raw_output = || {
        let mut o = c.stderr.clone();
        if !c.stdout.trim().is_empty() {
            o.push('\n');
            o.push_str(&c.stdout);
        }
        o
    };
    let Some(a) = answer
        .ok()
        .and_then(|b| serde_json::from_slice::<Answer>(&b).ok())
    else {
        return Err(FormatError::Failed {
            exit: c.exit,
            message: match &c.exit {
                Some(ExitInfo::Code(n)) => format!("exited with code {n} before answering"),
                other => format!("ended before answering ({other:?})"),
            },
            output: raw_output(),
        });
    };
    if a.ok {
        return Ok(Formatted {
            text: a.text.unwrap_or_default(),
            stderr: c.stderr,
            elapsed,
        });
    }
    Err(match a.kind.as_str() {
        "syntax" => FormatError::Syntax {
            line: a.line,
            column: a.column,
            message: a.message,
            output: a.detail,
        },
        "missing_dep" => FormatError::MissingDependency {
            dep: a.dep,
            output: a.message,
        },
        "plugin" => FormatError::PluginNotCompiled { plugins: a.plugins },
        "no_project" => FormatError::NoProject,
        _ => FormatError::Failed {
            exit: c.exit,
            message: a.message.lines().next().unwrap_or("error").to_owned(),
            output: if a.detail.is_empty() {
                raw_output()
            } else {
                a.detail
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages() {
        let e = FormatError::Syntax {
            line: Some(3),
            column: Some(4),
            message: "missing terminator: )".into(),
            output: String::new(),
        };
        assert_eq!(
            e.to_string(),
            "Syntax error on line 3: missing terminator: )"
        );
        let e = FormatError::PluginNotCompiled {
            plugins: vec!["A".into(), "B".into()],
        };
        assert_eq!(
            e.to_string(),
            "Formatter plugin A, B are not compiled: run Mix: Compile (formatting never compiles)."
        );
        // The `-e` code survives cmd.exe.
        assert!(!RUN.contains(['"', '%', '!', '^', '&', '|', '<', '>']));
    }

    #[test]
    fn project_dir_is_the_outermost_mix_project() {
        let t = std::env::temp_dir().join(format!("iridis-fmt-dir-{}", std::process::id()));
        let app = t.join("apps/a/lib");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(t.join("mix.exs"), "").unwrap();
        std::fs::write(t.join("apps/a/mix.exs"), "").unwrap();
        assert_eq!(project_dir(&t, &app.join("x.ex")), Some(t.clone()));
        // A trusted root below the umbrella: the app is the outermost project inside it.
        assert_eq!(
            project_dir(&t.join("apps/a"), &app.join("x.ex")),
            Some(t.join("apps/a"))
        );
        assert_eq!(project_dir(&t.join("apps"), &t.join("apps/x.ex")), None);
        let _ = std::fs::remove_dir_all(&t);
    }
}
