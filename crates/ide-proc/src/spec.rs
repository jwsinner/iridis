//! What to run: program, argument array, working directory, environment and stdio.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Where a child's standard stream goes (pipe-mode spawns only; PTY spawns always use the
/// terminal).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StdioMode {
    /// Connected to the null device.
    #[default]
    Null,
    /// A pipe readable or writable by the IDE.
    Piped,
    /// Inherited from the IDE process. Use sparingly: a GUI process usually has no
    /// meaningful standard streams.
    Inherit,
}

/// One environment change, applied in order on top of the inherited (or cleared)
/// environment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnvOp {
    /// Set `name` to `value`.
    Set(OsString, OsString),
    /// Remove `name`.
    Remove(OsString),
}

/// A command to run as an owned process.
///
/// Invariants:
/// - The command is an argument array: `program` plus `args`, never a shell string. Nothing
///   in this crate concatenates arguments for a shell, except the documented, validated
///   `cmd.exe /c` wrapper used for `.bat`/`.cmd` programs in Windows PTY spawns.
/// - Job records (and therefore logs) see environment variable *names* only, never values.
#[derive(Clone, Debug)]
pub struct CommandSpec {
    pub(crate) program: OsString,
    pub(crate) args: Vec<OsString>,
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) env_clear: bool,
    pub(crate) env: Vec<EnvOp>,
    pub(crate) stdin: StdioMode,
    pub(crate) stdout: StdioMode,
    pub(crate) stderr: StdioMode,
}

impl CommandSpec {
    /// A command running `program` (a path, or a bare name searched on `PATH`) with no
    /// arguments, the IDE's environment and working directory, stdin from null and
    /// stdout/stderr piped.
    pub fn new(program: impl AsRef<OsStr>) -> Self {
        Self {
            program: program.as_ref().to_owned(),
            args: Vec::new(),
            cwd: None,
            env_clear: false,
            env: Vec::new(),
            stdin: StdioMode::Null,
            stdout: StdioMode::Piped,
            stderr: StdioMode::Piped,
        }
    }

    /// Appends one argument.
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    /// Appends several arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_owned()));
        self
    }

    /// Sets the working directory.
    pub fn cwd(mut self, dir: impl AsRef<Path>) -> Self {
        self.cwd = Some(dir.as_ref().to_owned());
        self
    }

    /// Sets an environment variable.
    pub fn env(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env.push(EnvOp::Set(
            name.as_ref().to_owned(),
            value.as_ref().to_owned(),
        ));
        self
    }

    /// Removes an environment variable.
    pub fn env_remove(mut self, name: impl AsRef<OsStr>) -> Self {
        self.env.push(EnvOp::Remove(name.as_ref().to_owned()));
        self
    }

    /// Starts from an empty environment instead of inheriting the IDE's. Later
    /// [`CommandSpec::env`] calls still apply.
    pub fn env_clear(mut self) -> Self {
        self.env_clear = true;
        self.env.clear();
        self
    }

    /// Sets stdin handling (pipe mode).
    pub fn stdin(mut self, mode: StdioMode) -> Self {
        self.stdin = mode;
        self
    }

    /// Sets stdout handling (pipe mode).
    pub fn stdout(mut self, mode: StdioMode) -> Self {
        self.stdout = mode;
        self
    }

    /// Sets stderr handling (pipe mode).
    pub fn stderr(mut self, mode: StdioMode) -> Self {
        self.stderr = mode;
        self
    }

    /// The program.
    pub fn program(&self) -> &OsStr {
        &self.program
    }

    /// The arguments (excluding the program).
    pub fn get_args(&self) -> &[OsString] {
        &self.args
    }

    /// What this spec does to variable `name`: `Some(Some(v))` if it sets it (last write
    /// wins), `Some(None)` if it removes it or clears the environment, `None` if the child
    /// inherits the IDE's value. Names compare case-insensitively on Windows.
    pub fn get_env(&self, name: &str) -> Option<Option<&OsStr>> {
        let same = |n: &OsStr| {
            if cfg!(windows) {
                n.to_string_lossy().eq_ignore_ascii_case(name)
            } else {
                n == name
            }
        };
        for op in self.env.iter().rev() {
            match op {
                EnvOp::Set(n, v) if same(n) => return Some(Some(v)),
                EnvOp::Remove(n) if same(n) => return Some(None),
                _ => {}
            }
        }
        self.env_clear.then_some(None)
    }

    /// Names of variables this spec sets or removes, sorted and deduplicated.
    pub fn env_names(&self) -> Vec<OsString> {
        let mut names: Vec<OsString> = self
            .env
            .iter()
            .map(|op| match op {
                EnvOp::Set(n, _) | EnvOp::Remove(n) => n.clone(),
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }

    #[cfg(unix)]
    pub(crate) fn to_std(&self) -> std::process::Command {
        self.to_std_program(&self.program)
    }

    /// Like `to_std`, with `program` (e.g. a resolved path) in place of the spec's.
    pub(crate) fn to_std_program(&self, program: &OsStr) -> std::process::Command {
        let mut cmd = std::process::Command::new(program);
        cmd.args(&self.args);
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        if self.env_clear {
            cmd.env_clear();
        }
        for op in &self.env {
            match op {
                EnvOp::Set(n, v) => {
                    cmd.env(n, v);
                }
                EnvOp::Remove(n) => {
                    cmd.env_remove(n);
                }
            }
        }
        cmd
    }
}

pub(crate) fn std_stdio(mode: StdioMode) -> std::process::Stdio {
    match mode {
        StdioMode::Null => std::process::Stdio::null(),
        StdioMode::Piped => std::process::Stdio::piped(),
        StdioMode::Inherit => std::process::Stdio::inherit(),
    }
}
