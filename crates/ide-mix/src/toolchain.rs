//! Toolchain resolution (spec MX-02, §8.4): find `elixir`, `mix`, `iex` and `erl` by the
//! configured method, record versions and provenance, and report problems as data.
//!
//! Entry point: [`resolve`]. Blocking; run it off the UI thread. Cost:
//!
//! - **Untrusted** projects ([`Trust::Untrusted`], or a token that does not cover the
//!   project or was revoked): files only (declarations, `PATH` search, version files). No
//!   process is spawned (spec §9.2, ticket C-01). Typically well under a millisecond.
//! - **Trusted** projects ([`Trust::Trusted`] with the store's token) and
//!   [`Trust::NoProject`]: additionally runs the version manager when one is in use
//!   (`mise env --json` + `mise ls --current --json`, ≈ 10 ms each; or `asdf which`) and one
//!   `elixir -e` probe (≈ 150 ms on Linux) to confirm the toolchain runs and to read what
//!   files cannot tell (the OTP release Elixir was compiled with, JSON availability).
//!
//! Every process goes through the caller's [`ide_proc::Supervisor`], so the IDE's audit log
//! sees it (ADR 0011). Decisions: ADR 0051.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_proc::{CommandSpec, Supervisor};

use crate::decl::{self, DeclFile, Declarations, ToolName};
use crate::doctor::{Problem, ProblemKind, Severity, ToolKind};
use crate::env::HostEnv;
use crate::manager::{self, Manager, Shim};
use crate::probe::{self, RuntimeInfo};
use crate::run::{self, RunError};
use crate::search;
use crate::trust::TrustedProject;
use crate::version::{ElixirVersion, OtpVersion};
use crate::window::{self, WindowStatus};

/// On whose authority resolution may run anything (spec §9.2; ADR 0131).
///
/// Invariant: [`Trust::Trusted`] can only be built from a [`TrustedProject`], which only the
/// [`TrustStore`](crate::trust::TrustStore) issues. [`resolve`] downgrades a request to
/// [`Trust::Untrusted`] when the token does not cover the project, was revoked, or when
/// [`Trust::NoProject`] is combined with a project root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trust {
    /// Read static declarations and files only; run nothing.
    Untrusted,
    /// The project is trusted: may run the version manager and the toolchain itself.
    Trusted(TrustedProject),
    /// No project is involved (`Request::project` is `None`): may run the user's own
    /// toolchain in a neutral directory, reading no project file. Used for the IDE's own
    /// work (the status-bar probe, compiling the IDE's formatter and helper) and tests.
    /// Never pair it with a project directory: project-scoped entry points require
    /// [`Toolchain::trusted_for`].
    NoProject,
}

impl Trust {
    /// True if resolution and the resulting toolchain may run processes.
    pub fn may_run(&self) -> bool {
        match self {
            Self::Untrusted => false,
            Self::Trusted(t) => t.is_valid(),
            Self::NoProject => true,
        }
    }

    /// The project token, if trusted.
    pub fn project(&self) -> Option<&TrustedProject> {
        match self {
            Self::Trusted(t) => Some(t),
            _ => None,
        }
    }

    /// What `req` may actually do: see the type's invariant.
    fn effective(project: Option<&Path>, trust: &Trust) -> Trust {
        match (project, trust) {
            (Some(p), Trust::Trusted(t)) if t.covers(p) => trust.clone(),
            (None, Trust::Trusted(t)) if t.is_valid() => trust.clone(),
            (None, Trust::NoProject) => Trust::NoProject,
            _ => Trust::Untrusted,
        }
    }
}

/// Explicitly configured executables (a user setting, never read from the project).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExplicitPaths {
    /// `elixir` (or `elixir.bat`). Required for the explicit method.
    pub elixir: Option<PathBuf>,
    /// `erl`; default: searched on `PATH`.
    pub erl: Option<PathBuf>,
    /// `mix`; default: next to `elixir`.
    pub mix: Option<PathBuf>,
}

/// How to resolve the toolchain (a user setting).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MethodConfig {
    /// A version manager if the project (or the user's global config) declares versions and
    /// the manager is available, else the inherited `PATH`. Shims on `PATH` are resolved
    /// through their manager.
    #[default]
    Auto,
    /// These paths.
    Explicit(ExplicitPaths),
    /// The IDE's inherited `PATH` only (shims still resolved).
    Inherited,
    /// mise.
    Mise,
    /// asdf.
    Asdf,
}

/// When to compare with the login shell's `PATH` (macOS and Linux; never on Windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoginShell {
    /// Never start the login shell.
    Never,
    /// Trusted projects only: if `elixir` or `erl` is missing from the inherited `PATH`,
    /// query the login shell and, if it finds them, use them (reported as a warning). A
    /// GUI-launched IDE on macOS usually lacks the terminal's `PATH`.
    #[default]
    IfNotFound,
    /// Explicit request (doctor's "compare with my shell"): always query and report any
    /// difference. Allowed for untrusted projects because the user asked for it.
    Compare,
}

/// Input to [`resolve`].
#[derive(Clone, Debug)]
pub struct Request {
    /// Project root, if any. Declarations are read from it and its ancestors.
    pub project: Option<PathBuf>,
    /// Trust state of the project (see [`Trust`]'s invariant).
    pub trust: Trust,
    /// Configured method.
    pub method: MethodConfig,
    /// Login-shell comparison policy.
    pub login_shell: LoginShell,
    /// Bound on each command run (version manager, probe, login shell).
    pub timeout: Duration,
    /// The environment to resolve in (normally [`HostEnv::current`]).
    pub env: HostEnv,
}

impl Request {
    /// Defaults: [`MethodConfig::Auto`], [`LoginShell::IfNotFound`], 20 s timeout, the
    /// process environment.
    pub fn new(project: Option<&Path>, trust: Trust) -> Self {
        Self {
            project: project.map(Path::to_owned),
            trust,
            method: MethodConfig::Auto,
            login_shell: LoginShell::IfNotFound,
            timeout: Duration::from_secs(20),
            env: HostEnv::current(),
        }
    }

    /// [`Request::new`] for a trusted project: the token's root, [`Trust::Trusted`].
    pub fn trusted(project: &TrustedProject) -> Self {
        Self::new(Some(project.root()), Trust::Trusted(project.clone()))
    }

    /// [`Request::new`] for an untrusted project: files only, nothing runs.
    pub fn untrusted(project: &Path) -> Self {
        Self::new(Some(project), Trust::Untrusted)
    }

    /// [`Request::new`] without a project ([`Trust::NoProject`]).
    pub fn no_project() -> Self {
        Self::new(None, Trust::NoProject)
    }
}

/// How a tool was found (provenance).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// A configured path.
    Explicit,
    /// The IDE's inherited `PATH`.
    Inherited,
    /// The login shell's `PATH` (the inherited one lacked it).
    LoginShell,
    /// A version manager (run, or its install directory located statically).
    Manager(Manager),
    /// A toolchain in the official installer's directory (`~/.elixir-install`), used
    /// because nothing else resolved to a usable toolchain (ticket C-14, ADR 0385; set by
    /// `ide_toolchain::resolve`, never by [`resolve`] itself).
    Installed,
}

impl std::fmt::Display for Method {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Explicit => f.write_str("configured path"),
            Self::Inherited => f.write_str("inherited PATH"),
            Self::LoginShell => f.write_str("login shell PATH"),
            Self::Manager(m) => m.fmt(f),
            Self::Installed => f.write_str("~/.elixir-install"),
        }
    }
}

/// One resolved executable.
///
/// Invariant: `path` is the real executable to run (canonical, shims resolved where
/// possible); `found` is where resolution first met it (a `PATH` entry, a shim, a setting).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tool {
    /// Where it was found.
    pub found: PathBuf,
    /// What to run.
    pub path: PathBuf,
    /// How it was found.
    pub method: Method,
    /// The declaration (file, or variable name) that selected its version, if any.
    pub declared_by: Option<PathBuf>,
    /// The shim resolved on the way, if any.
    pub shim: Option<Shim>,
}

/// Where version facts came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionSource {
    /// Installation files only (untrusted, or the probe failed).
    Static,
    /// The running toolchain (trusted probe).
    Runtime,
}

/// Version facts of the resolved toolchain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versions {
    /// Elixir version.
    pub elixir: Option<ElixirVersion>,
    /// OTP release.
    pub otp: Option<OtpVersion>,
    /// ERTS version.
    pub erts: Option<String>,
    /// OTP major Elixir was compiled with (runtime only).
    pub elixir_otp: Option<u32>,
    /// Standard-library `JSON` available (runtime only).
    pub json: Option<bool>,
    /// Source of these facts.
    pub source: VersionSource,
}

/// The version manager involved in resolution, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManagerUse {
    /// Which manager.
    pub manager: Manager,
    /// Its executable, if found.
    pub executable: Option<PathBuf>,
    /// Whether it was run (trusted) or only its install directories were read.
    pub ran: bool,
}

/// Result of [`resolve`]: the toolchain doctor's data.
#[derive(Clone, Debug)]
pub struct Toolchain {
    /// Project root, if any.
    pub project: Option<PathBuf>,
    /// Trust actually used (after [`resolve`]'s downgrade rules). A toolchain resolved
    /// without trust hands out no commands.
    pub trust: Trust,
    /// `elixir`.
    pub elixir: Option<Tool>,
    /// `mix`.
    pub mix: Option<Tool>,
    /// `iex`.
    pub iex: Option<Tool>,
    /// `erl`.
    pub erl: Option<Tool>,
    /// Version facts.
    pub versions: Versions,
    /// Supported-window classification (spec §2.4).
    pub window: WindowStatus,
    /// Static declarations that applied.
    pub declarations: Declarations,
    /// Version manager involved, if any.
    pub manager: Option<ManagerUse>,
    /// Environment changes to apply when running any toolchain command (see
    /// [`Toolchain::command`]): `PATH` with the resolved bin directories first, plus variables
    /// the version manager sets (e.g. mise's `MIX_HOME`).
    pub env: Vec<(OsString, OsString)>,
    /// Problems found, most severe first.
    pub problems: Vec<Problem>,
    /// Number of processes resolution started (0 for untrusted projects).
    pub spawned: u32,
    /// Wall time of resolution.
    pub elapsed: Duration,
}

impl Toolchain {
    /// The resolved tool of `kind`.
    pub fn tool(&self, kind: ToolKind) -> Option<&Tool> {
        match kind {
            ToolKind::Elixir => self.elixir.as_ref(),
            ToolKind::Mix => self.mix.as_ref(),
            ToolKind::Iex => self.iex.as_ref(),
            ToolKind::Erl => self.erl.as_ref(),
        }
    }

    /// The most severe problem's severity, if any.
    pub fn worst(&self) -> Option<Severity> {
        self.problems.iter().map(|p| p.severity).max()
    }

    /// True if Elixir and OTP were found and no problem is an error. Outside-window
    /// toolchains are not usable for language intelligence, tests or runtime features.
    pub fn is_usable(&self) -> bool {
        self.elixir.is_some() && self.erl.is_some() && self.worst() != Some(Severity::Error)
    }

    /// Whether `other` runs the same Elixir and OTP the same way: the same executables, the
    /// same versions and the same environment. When it does not, whatever runs on the old
    /// toolchain (Expert, the IDE's ExUnit formatter) must start again (EXP-06, ADR 1084).
    /// Where and how the tools were found, problems and timings do not count.
    pub fn runs_same_as(&self, other: &Toolchain) -> bool {
        let paths = |t: &Toolchain| {
            [&t.elixir, &t.mix, &t.iex, &t.erl].map(|x| x.as_ref().map(|x| x.path.clone()))
        };
        let v = |t: &Toolchain| {
            (
                t.versions.elixir.clone(),
                t.versions.otp.clone(),
                t.versions.erts.clone(),
            )
        };
        paths(self) == paths(other)
            && v(self) == v(other)
            && self.env == other.env
            && self.is_usable() == other.is_usable()
    }

    /// Whether an executable this toolchain resolved is gone, as when an upgrade removed
    /// the version it ran (Homebrew's `Cellar/elixir/<old>`): resolve again (ADR 1084).
    /// Checks the file system only.
    pub fn executables_gone(&self) -> bool {
        [&self.elixir, &self.mix, &self.erl]
            .into_iter()
            .flatten()
            .any(|t| !t.path.exists())
    }

    /// Applies [`Toolchain::env`] to `spec`, after removing the inherited variables that
    /// would make it run another toolchain ([`crate::child_env::TOOLCHAIN_DENY`]; the
    /// toolchain's own variables still win, ADR 1081).
    pub fn apply_env(&self, mut spec: CommandSpec) -> CommandSpec {
        for name in crate::child_env::TOOLCHAIN_DENY {
            spec = spec.env_remove(name);
        }
        for (k, v) in &self.env {
            spec = spec.env(k, v);
        }
        spec
    }

    /// A command running `kind` with the toolchain's environment, or `None` if the tool was
    /// not found or the toolchain may not run anything (untrusted project, revoked trust:
    /// G9). Add arguments, cwd and `MIX_ENV` as needed. For a project, spawn it through
    /// [`TrustedProject::spawn`] (see [`trusted_for`](Self::trusted_for)) so revoking trust
    /// can stop it.
    pub fn command(&self, kind: ToolKind) -> Option<CommandSpec> {
        if !self.trust.may_run() {
            return None;
        }
        let t = self.tool(kind)?;
        Some(self.apply_env(CommandSpec::new(&t.path)))
    }

    /// [`command`](Self::command) for a VM that does Iridis's own work, not the user's
    /// program: it writes no `erl_crash.dump` into the project
    /// ([`crate::child_env::no_crash_dump`], ADR 1200).
    pub fn tool_command(&self, kind: ToolKind) -> Option<CommandSpec> {
        self.command(kind).map(crate::child_env::no_crash_dump)
    }

    /// The project token if this toolchain was resolved trusted, the trust is still valid
    /// and `path` is inside the trusted root. Project-scoped operations (Expert, Mix tasks,
    /// tests, runtime sessions, the project probe) check this before starting anything.
    pub fn trusted_for(&self, path: &Path) -> Option<&TrustedProject> {
        self.trust.project().filter(|t| t.covers(path))
    }

    /// One line for a status bar: `Elixir 1.20.5 · OTP 29.2`, with a qualifier when outside
    /// the window or broken.
    pub fn summary(&self) -> String {
        let Some(_) = &self.elixir else {
            return "Elixir not found".to_owned();
        };
        let mut s = match &self.versions.elixir {
            Some(v) => format!("Elixir {v}"),
            None => "Elixir (unknown version)".to_owned(),
        };
        match &self.versions.otp {
            Some(o) => s.push_str(&format!(" · OTP {o}")),
            None if self.erl.is_none() => s.push_str(" · OTP not found"),
            None => {}
        }
        if matches!(self.window, WindowStatus::Outside { .. }) {
            s.push_str(" (unsupported)");
        } else if self
            .problems
            .iter()
            .any(|p| matches!(p.kind, ProblemKind::Broken(_)))
        {
            s.push_str(" (not working)");
        }
        s
    }

    /// The whole doctor report as copyable text. Environment variable values other than
    /// `PATH` are not included (they may be secrets; spec §9.2).
    pub fn diagnostic_text(&self) -> String {
        let mut s = String::from("Iridis toolchain doctor\n");
        s.push_str(&format!(
            "iridis-mix {} on {}-{}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        if let Some(p) = &self.project {
            s.push_str(&format!("project: {}\n", p.display()));
        }
        s.push_str(&format!(
            "trust: {}\n",
            match &self.trust {
                Trust::Trusted(t) if t.is_valid() => "trusted",
                Trust::Trusted(_) => "trust revoked (nothing more will run)",
                Trust::NoProject => "no project",
                Trust::Untrusted => "untrusted (nothing was run)",
            }
        ));
        if let Some(m) = &self.manager {
            s.push_str(&format!(
                "version manager: {} ({}, {})\n",
                m.manager,
                m.executable
                    .as_ref()
                    .map_or("executable not found".to_owned(), |p| p
                        .display()
                        .to_string()),
                if m.ran {
                    "ran"
                } else {
                    "install directories read, not run"
                }
            ));
        }
        for kind in ToolKind::ALL {
            match self.tool(kind) {
                Some(t) => {
                    s.push_str(&format!("{kind}: {} [{}]", t.path.display(), t.method));
                    if t.found != t.path {
                        s.push_str(&format!(" found at {}", t.found.display()));
                    }
                    if let Some(sh) = &t.shim {
                        s.push_str(&match sh {
                            Shim::Manager(m) => format!(" via {m} shim"),
                            Shim::Scoop(_) => " via Scoop shim".to_owned(),
                        });
                    }
                    if let Some(d) = &t.declared_by {
                        s.push_str(&format!(" declared by {}", d.display()));
                    }
                    s.push('\n');
                }
                None => s.push_str(&format!("{kind}: not found\n")),
            }
        }
        let v = &self.versions;
        s.push_str(&format!(
            "versions ({}): Elixir {}{}, OTP {}, ERTS {}\n",
            match v.source {
                VersionSource::Static => "from files",
                VersionSource::Runtime => "reported by the runtime",
            },
            v.elixir
                .as_ref()
                .map_or("?".to_owned(), ToString::to_string),
            v.elixir_otp
                .map_or(String::new(), |o| format!(" (compiled with OTP {o})")),
            v.otp.as_ref().map_or("?".to_owned(), ToString::to_string),
            v.erts.as_deref().unwrap_or("?"),
        ));
        if let Some(j) = v.json {
            s.push_str(&format!(
                "JSON module: {}\n",
                if j { "available" } else { "missing" }
            ));
        }
        s.push_str(&match &self.window {
            WindowStatus::Inside(c) => format!("window: {c} (supported)\n"),
            WindowStatus::Outside { reason } => format!("window: outside. {reason}\n"),
            WindowStatus::Unknown => "window: unknown\n".to_owned(),
        });
        let d = &self.declarations;
        for tool in [ToolName::Elixir, ToolName::Erlang] {
            if let Some(x) = d.get(tool) {
                s.push_str(&format!(
                    "declared {tool}: {} in {}\n",
                    x.spec,
                    x.source.display()
                ));
            }
        }
        for f in &d.files {
            s.push_str(&format!("declaration file: {}\n", f.display()));
        }
        for (k, val) in &self.env {
            if k == "PATH" {
                s.push_str(&format!("env PATH={}\n", val.to_string_lossy()));
            } else {
                s.push_str(&format!(
                    "env {} (set; value hidden)\n",
                    k.to_string_lossy()
                ));
            }
        }
        s.push_str(&format!(
            "resolved in {:.1} ms, {} process(es) started\n",
            self.elapsed.as_secs_f64() * 1000.0,
            self.spawned
        ));
        if self.problems.is_empty() {
            s.push_str("problems: none\n");
        } else {
            s.push_str("problems:\n");
            for p in &self.problems {
                s.push_str(&p.diagnostic());
                s.push('\n');
            }
        }
        s
    }
}

/// What a version manager said about the tools (or what its install directories show).
#[derive(Clone, Debug, Default)]
struct ManagerView {
    /// Bin directories for Elixir and Erlang.
    elixir_bin: Option<PathBuf>,
    erlang_bin: Option<PathBuf>,
    elixir_decl: Option<PathBuf>,
    erlang_decl: Option<PathBuf>,
    /// `PATH` the manager would set (mise env), and other variables.
    path: Option<OsString>,
    vars: Vec<(OsString, OsString)>,
}

impl ManagerView {
    fn bin(&self, t: ToolName) -> Option<&Path> {
        match t {
            ToolName::Elixir => self.elixir_bin.as_deref(),
            ToolName::Erlang => self.erlang_bin.as_deref(),
        }
    }
    fn decl(&self, t: ToolName) -> Option<&Path> {
        match t {
            ToolName::Elixir => self.elixir_decl.as_deref(),
            ToolName::Erlang => self.erlang_decl.as_deref(),
        }
    }
}

struct Ctx<'a> {
    sup: &'a Supervisor,
    req: &'a Request,
    /// Effective trust ([`Trust::effective`]).
    trust: Trust,
    decls: Declarations,
    problems: Vec<Problem>,
    exts: Vec<String>,
    views: Vec<(Manager, ManagerView)>,
    manager: Option<ManagerUse>,
    base_path: Option<OsString>,
    spawned: u32,
}

/// Resolves the toolchain for `req`. Never panics on bad input; everything that goes wrong
/// is a [`Problem`]. Blocking (see the module docs for costs).
pub fn resolve(sup: &Supervisor, req: &Request) -> Toolchain {
    let t0 = Instant::now();
    let decls = decl::discover(req.project.as_deref(), &req.env);
    let trust = Trust::effective(req.project.as_deref(), &req.trust);
    let mut cx = Ctx {
        sup,
        req,
        trust,
        decls,
        problems: Vec::new(),
        exts: search::executable_extensions(req.env.var("PATHEXT")),
        views: Vec::new(),
        manager: None,
        base_path: req.env.path().map(OsStr::to_owned),
        spawned: 0,
    };
    for e in cx.decls.errors.clone() {
        cx.problems.push(
            Problem::new(
                ProblemKind::DeclarationUnreadable,
                Severity::Warning,
                format!("{} could not be read: {}", e.file.display(), e.message),
            )
            .detail(format!("file: {}", e.file.display())),
        );
    }

    let mut tools = cx.find_tools();

    // Login shell (macOS/Linux): fallback for a GUI launch, or an explicit comparison.
    let missing = tools[0].is_none() || tools[3].is_none();
    let want_login = cfg!(unix)
        && match req.login_shell {
            LoginShell::Never => false,
            LoginShell::IfNotFound => missing && cx.trusted(),
            LoginShell::Compare => true,
        };
    if want_login {
        cx.login_shell(&mut tools);
    }

    let [elixir, mut mix, mut iex, erl] = tools;
    // mix and iex belong to the elixir installation.
    if let Some(ex) = &elixir {
        for (slot, kind) in [(&mut mix, ToolKind::Mix), (&mut iex, ToolKind::Iex)] {
            let sibling = ex
                .path
                .parent()
                .and_then(|d| search::tool_in_dir(d, kind.name()));
            match (sibling, slot.as_ref()) {
                (Some(p), _) => {
                    *slot = Some(Tool {
                        found: p.clone(),
                        path: p,
                        method: ex.method,
                        declared_by: ex.declared_by.clone(),
                        shim: None,
                    });
                }
                (None, Some(other)) => cx.problems.push(
                    Problem::new(
                        ProblemKind::SplitInstall(kind),
                        Severity::Warning,
                        format!(
                            "{kind} comes from a different installation than elixir; Mix tasks \
                             may run on another Elixir version."
                        ),
                    )
                    .detail(format!(
                        "elixir: {}\n{kind}: {}",
                        ex.path.display(),
                        other.path.display()
                    )),
                ),
                (None, None) => {}
            }
        }
    }
    for (kind, t) in [
        (ToolKind::Elixir, &elixir),
        (ToolKind::Mix, &mix),
        (ToolKind::Erl, &erl),
    ] {
        if t.is_none() {
            cx.not_found(kind);
        }
    }

    // Environment for toolchain commands: resolved bin dirs first.
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for t in [&elixir, &erl].into_iter().flatten() {
        if let Some(d) = t.path.parent()
            && !dirs.iter().any(|x| x == d)
        {
            dirs.push(d.to_owned());
        }
    }
    let base: Vec<PathBuf> = cx
        .base_path
        .as_deref()
        .map(|p| std::env::split_paths(p).collect())
        .unwrap_or_default();
    for b in base {
        if !dirs.contains(&b) {
            dirs.push(b);
        }
    }
    if let Ok(p) = std::env::join_paths(&dirs) {
        env.push((OsString::from("PATH"), p));
    }
    for (_, view) in &cx.views {
        env.extend(view.vars.iter().cloned());
    }
    // asdf's per-version Mix home (IEX-01, ADR 1121): what the plugin's `exec-env` gives
    // the shims, so Mix finds the Hex and archives a terminal's `mix` installed.
    if cfg!(unix)
        && cx.trusted()
        && let Some(ex) = &elixir
        && let Some(install) = exec_env::asdf_install(&req.env, &ex.path)
    {
        cx.spawned += 1;
        match exec_env::capture(
            sup,
            cx.trust.project(),
            &req.env,
            &env,
            &install,
            req.timeout,
        ) {
            Ok(vars) => {
                for (k, v) in vars {
                    env.retain(|(x, _)| *x != k);
                    env.push((k, v));
                }
            }
            Err(e) => cx.problems.push(
                Problem::new(
                    ProblemKind::ManagerFailed(Manager::Asdf),
                    Severity::Warning,
                    "asdf's Elixir plugin environment could not be read, so Mix may not find \
                     the Hex and archives installed for this Elixir version.",
                )
                .fix("Run `asdf exec mix hex.info` in a terminal in the project to see the error.")
                .detail(format!("{}\n{e}", install.2.display())),
            ),
        }
    }

    // Static versions.
    let mut versions = Versions {
        elixir: elixir
            .as_ref()
            .and_then(|t| crate::inspect::elixir_root(&t.path))
            .and_then(|r| crate::inspect::read_elixir_version(&r)),
        otp: None,
        erts: None,
        elixir_otp: None,
        json: None,
        source: VersionSource::Static,
    };
    let otp_root = erl.as_ref().and_then(|t| crate::inspect::otp_root(&t.path));
    if let Some((otp, erts)) = otp_root.as_deref().and_then(crate::inspect::read_otp) {
        versions.otp = Some(otp);
        versions.erts = erts;
    }

    // Runtime probe (trusted only).
    if cx.trusted()
        && let (Some(ex), Some(_)) = (&elixir, &erl)
    {
        let mut spec = req
            .env
            .command(&ex.path)
            .args(["-e", probe::CODE])
            .cwd(std::env::temp_dir());
        // As every toolchain child (ADR 1081): the resolved `erl`, not `$ERL_ROOTDIR`'s.
        for name in crate::child_env::TOOLCHAIN_DENY {
            spec = spec.env_remove(name);
        }
        for (k, v) in &env {
            spec = spec.env(k, v);
        }
        let spec = crate::child_env::no_crash_dump(spec);
        cx.spawned += 1;
        match run::capture(sup, cx.trust.project(), spec, req.timeout) {
            Ok(out) => match probe::parse(&out.stdout) {
                Some(info) => cx.apply_runtime(info, &mut versions, otp_root.as_deref()),
                None => cx.problems.push(
                    Problem::new(
                        ProblemKind::Broken(ToolKind::Elixir),
                        Severity::Error,
                        "Elixir was found but did not run correctly.",
                    )
                    .detail(format!(
                        "command: {} -e <probe>\nexit: {:?}\nstdout:\n{}\nstderr:\n{}",
                        ex.path.display(),
                        out.exit,
                        run::tail(&out.stdout, 20),
                        run::tail(&out.stderr, 20)
                    )),
                ),
            },
            Err(e) => cx.problems.push(
                Problem::new(
                    ProblemKind::Broken(ToolKind::Elixir),
                    Severity::Error,
                    format!("Elixir was found but could not be run ({e})."),
                )
                .detail(format!("command: {} -e <probe>", ex.path.display())),
            ),
        }
    }

    let window = window::classify(
        versions.elixir.as_ref(),
        versions.otp.as_ref().map(|o| o.major),
    );
    if let WindowStatus::Outside { reason } = &window {
        let cells = window::WINDOW
            .iter()
            .map(|c| format!("Elixir {}.{} on OTP {}", c.elixir.0, c.elixir.1, c.otp))
            .collect::<Vec<_>>()
            .join(", ");
        cx.problems.push(
            Problem::new(
                ProblemKind::OutsideWindow,
                Severity::Error,
                format!("{reason} {}", window::FALLBACK_NOTE),
            )
            .fix(format!("Install a supported toolchain: {cells}."))
            .detail(format!(
                "elixir {} / otp {}",
                versions
                    .elixir
                    .as_ref()
                    .map_or("?".to_owned(), ToString::to_string),
                versions
                    .otp
                    .as_ref()
                    .map_or("?".to_owned(), ToString::to_string)
            )),
        );
    }
    cx.check_declared(&elixir, &erl, &versions);
    if !cx.trusted() {
        cx.problems.push(Problem::new(
            ProblemKind::StaticOnly,
            Severity::Info,
            "Untrusted project: versions were read from files and nothing was run. Trust the \
             project to verify the toolchain.",
        ));
    }

    let mut problems = cx.problems;
    problems.sort_by_key(|p| std::cmp::Reverse(p.severity));
    Toolchain {
        project: req.project.clone(),
        trust: cx.trust,
        elixir,
        mix,
        iex,
        erl,
        versions,
        window,
        declarations: cx.decls,
        manager: cx.manager,
        env,
        problems,
        spawned: cx.spawned,
        elapsed: t0.elapsed(),
    }
}

impl Ctx<'_> {
    fn env(&self) -> &HostEnv {
        &self.req.env
    }

    fn trusted(&self) -> bool {
        self.trust.may_run()
    }

    /// Resolves `[elixir, mix, iex, erl]` by the configured method.
    fn find_tools(&mut self) -> [Option<Tool>; 4] {
        let req = self.req;
        match &req.method {
            MethodConfig::Explicit(p) => self.explicit(p),
            MethodConfig::Inherited => self.search_path_all(req.env.path(), Method::Inherited),
            MethodConfig::Mise => self.via_manager_all(Manager::Mise),
            MethodConfig::Asdf => self.via_manager_all(Manager::Asdf),
            MethodConfig::Auto => match self.auto_manager() {
                Some(m) => self.via_manager_all(m),
                None => self.search_path_all(req.env.path(), Method::Inherited),
            },
        }
    }

    /// The manager implied by the declarations, if any.
    fn auto_manager(&self) -> Option<Manager> {
        let d = [self.decls.elixir.as_ref(), self.decls.erlang.as_ref()];
        let d: Vec<_> = d.into_iter().flatten().collect();
        if d.is_empty() {
            return None;
        }
        if d.iter().any(|x| x.kind == DeclFile::MiseToml) {
            return Some(Manager::Mise);
        }
        for x in &d {
            if x.kind == DeclFile::EnvVar {
                let name = x.source.to_string_lossy();
                if name.starts_with("MISE_") {
                    return Some(Manager::Mise);
                }
                if name.starts_with("ASDF_") {
                    return Some(Manager::Asdf);
                }
            }
        }
        // `.tool-versions`: whichever manager is installed; if both, whichever's shims come
        // first on PATH; else mise.
        let env = self.env();
        let mise = Manager::Mise.find_executable(env).is_some();
        let asdf = Manager::Asdf.find_executable(env).is_some();
        Some(match (mise, asdf) {
            (true, false) => Manager::Mise,
            (false, true) => Manager::Asdf,
            (false, false) => {
                if Manager::Asdf
                    .data_dir(env)
                    .is_some_and(|d| d.join("installs").is_dir())
                {
                    Manager::Asdf
                } else {
                    Manager::Mise
                }
            }
            (true, true) => {
                let shims = [Manager::Mise, Manager::Asdf].map(|m| m.shims_dir(env));
                env.path()
                    .into_iter()
                    .flat_map(std::env::split_paths)
                    .find_map(|p| {
                        if Some(&p) == shims[1].as_ref() {
                            Some(Manager::Asdf)
                        } else if Some(&p) == shims[0].as_ref() {
                            Some(Manager::Mise)
                        } else {
                            None
                        }
                    })
                    .unwrap_or(Manager::Mise)
            }
        })
    }

    fn explicit(&mut self, p: &ExplicitPaths) -> [Option<Tool>; 4] {
        let mk = |path: &Path| Tool {
            found: path.to_owned(),
            path: search::real_path(path),
            method: Method::Explicit,
            declared_by: None,
            shim: None,
        };
        let check = |cx: &mut Self, kind: ToolKind, path: &Option<PathBuf>| -> Option<Tool> {
            let path = path.as_ref()?;
            if search::is_executable(path) {
                Some(mk(path))
            } else {
                cx.problems.push(
                    Problem::new(
                        ProblemKind::NotFound(kind),
                        Severity::Error,
                        format!("The configured {kind} path does not exist or is not executable."),
                    )
                    .fix("Correct the path in the toolchain settings.")
                    .detail(format!("configured: {}", path.display())),
                );
                None
            }
        };
        let elixir = check(self, ToolKind::Elixir, &p.elixir);
        let mix = check(self, ToolKind::Mix, &p.mix);
        let erl = match &p.erl {
            Some(_) => check(self, ToolKind::Erl, &p.erl),
            None => {
                let req = self.req;
                self.search_path(ToolKind::Erl, req.env.path(), Method::Inherited)
            }
        };
        [elixir, mix, None, erl]
    }

    fn search_path_all(&mut self, path: Option<&OsStr>, method: Method) -> [Option<Tool>; 4] {
        ToolKind::ALL.map(|k| self.search_path(k, path, method))
    }

    /// Finds `kind` on `path`; resolves shims through their manager.
    fn search_path(
        &mut self,
        kind: ToolKind,
        path: Option<&OsStr>,
        method: Method,
    ) -> Option<Tool> {
        let found = search::find_in_path(kind.name(), path?, &self.exts)?;
        let real = search::real_path(&found);
        let shim = manager::detect_shim(&found, &real, self.env());
        match shim {
            None => Some(Tool {
                found,
                path: real,
                method,
                declared_by: None,
                shim: None,
            }),
            Some(Shim::Scoop(target)) => Some(Tool {
                path: search::real_path(&target),
                found,
                method,
                declared_by: None,
                shim: Some(Shim::Scoop(real)),
            }),
            Some(Shim::Manager(m)) => match self.via_manager(m, kind) {
                Some(mut t) => {
                    t.found = found;
                    t.shim = Some(Shim::Manager(m));
                    Some(t)
                }
                None => {
                    self.problems.push(
                        Problem::new(
                            ProblemKind::ShimUnresolved(kind),
                            Severity::Warning,
                            format!(
                                "{kind} on PATH is a {m} shim that could not be resolved to a \
                                 real installation."
                            ),
                        )
                        .fix(if self.trusted() {
                            format!("Check that `{m} current` lists a version for the project.")
                        } else {
                            "Trust the project so the version manager can be run.".to_owned()
                        })
                        .detail(format!("shim: {}", found.display())),
                    );
                    Some(Tool {
                        found: found.clone(),
                        path: found,
                        method,
                        declared_by: None,
                        shim: Some(Shim::Manager(m)),
                    })
                }
            },
        }
    }

    fn via_manager_all(&mut self, m: Manager) -> [Option<Tool>; 4] {
        ToolKind::ALL.map(|k| {
            self.via_manager(m, k).or_else(|| {
                // Not managed (e.g. only elixir declared): the inherited PATH, minus this
                // manager's shims.
                let shims = m.shims_dir(self.env());
                let path = self.req.env.path().and_then(|p| {
                    std::env::join_paths(
                        std::env::split_paths(p).filter(|d| Some(d) != shims.as_ref()),
                    )
                    .ok()
                });
                if self.decls.get(k.provider()).is_some() {
                    None
                } else {
                    self.search_path(k, path.as_deref(), Method::Inherited)
                }
            })
        })
    }

    /// The tool from manager `m` (running it when trusted, else from install directories).
    fn via_manager(&mut self, m: Manager, kind: ToolKind) -> Option<Tool> {
        let view = self.view(m);
        let bin = view.bin(kind.provider())?.to_owned();
        let decl = view.decl(kind.provider()).map(Path::to_owned);
        let p = search::tool_in_dir(&bin, kind.name())?;
        Some(Tool {
            found: p.clone(),
            path: search::real_path(&p),
            method: Method::Manager(m),
            declared_by: decl,
            shim: None,
        })
    }

    fn view(&mut self, m: Manager) -> &ManagerView {
        if let Some(i) = self.views.iter().position(|(x, _)| *x == m) {
            return &self.views[i].1;
        }
        let exe = m.find_executable(self.env());
        let mut ran = false;
        let mut view = None;
        if self.trusted()
            && let Some(exe) = &exe
        {
            ran = true;
            view = match m {
                Manager::Mise => self.run_mise(exe),
                Manager::Asdf => self.run_asdf(exe),
            };
        }
        let view = view.unwrap_or_else(|| self.static_view(m, exe.is_some()));
        if let Some(p) = &view.path {
            self.base_path = Some(p.clone());
        }
        if self.manager.is_none() {
            self.manager = Some(ManagerUse {
                manager: m,
                executable: exe,
                ran,
            });
        }
        self.views.push((m, view));
        &self.views.last().expect("just pushed").1
    }

    /// Install directories located from the declarations, without running the manager.
    fn static_view(&mut self, m: Manager, have_exe: bool) -> ManagerView {
        let mut v = ManagerView::default();
        let mut missing = Vec::new();
        for tool in [ToolName::Elixir, ToolName::Erlang] {
            let Some(d) = self.decls.get(tool).cloned() else {
                continue;
            };
            if d.spec == "system" {
                continue;
            }
            match manager::find_install(m, self.env(), tool, &d.spec) {
                Some(dir) => {
                    let bin = dir.join("bin");
                    match tool {
                        ToolName::Elixir => {
                            v.elixir_bin = Some(bin);
                            v.elixir_decl = Some(d.source.clone());
                        }
                        ToolName::Erlang => {
                            v.erlang_bin = Some(bin);
                            v.erlang_decl = Some(d.source.clone());
                        }
                    }
                }
                None => missing.push(d),
            }
        }
        let has_installs = m
            .data_dir(self.env())
            .is_some_and(|d| d.join("installs").is_dir());
        if !have_exe && !has_installs && self.decls.any() {
            self.problems.push(
                Problem::new(
                    ProblemKind::ManagerMissing(m),
                    Severity::Error,
                    format!(
                        "The project declares tool versions for {m}, but {m} was not found."
                    ),
                )
                .fix(format!(
                    "Install {m}, or set the toolchain method to \"inherited PATH\" or explicit paths."
                ))
                .detail(declared_detail(&self.decls)),
            );
            return v;
        }
        for d in missing {
            self.problems.push(
                Problem::new(
                    ProblemKind::DeclaredNotInstalled(d.tool),
                    Severity::Error,
                    format!(
                        "{} {} is declared in {} but not installed.",
                        d.tool,
                        d.spec,
                        file_name(&d.source)
                    ),
                )
                .fix(format!("Run `{m} install` in the project."))
                .detail(format!(
                    "declared: {} {} in {}",
                    d.tool,
                    d.spec,
                    d.source.display()
                )),
            );
        }
        v
    }

    fn manager_failed(&mut self, m: Manager, args: &str, err: String) {
        let untrusted = err.contains("not trusted");
        let (kind, msg, fix) = if untrusted {
            (
                ProblemKind::ManagerUntrusted(m),
                format!("{m} has not been told to trust this project's configuration."),
                format!(
                    "Run `{m} trust` in the project (Iridis does not override {m}'s own trust)."
                ),
            )
        } else {
            (
                ProblemKind::ManagerFailed(m),
                format!("Running {m} failed; versions were read from its install directories."),
                format!("Run `{m} {args}` in a terminal in the project to see the error."),
            )
        };
        self.problems.push(
            Problem::new(kind, Severity::Warning, msg)
                .fix(fix)
                .detail(format!("{m} {args}\n{err}")),
        );
    }

    fn manager_cmd(&mut self, exe: &Path, args: &[&str]) -> Result<run::Captured, RunError> {
        let dir = self
            .req
            .project
            .clone()
            .or_else(|| self.env().home())
            .unwrap_or_else(std::env::temp_dir);
        self.spawned += 1;
        run::capture(
            self.sup,
            self.trust.project(),
            self.req.env.command(exe).args(args).cwd(dir),
            self.req.timeout,
        )
    }

    /// `mise env --json` (PATH and variables) and `mise ls --current --json` (versions and
    /// which file declared them).
    fn run_mise(&mut self, exe: &Path) -> Option<ManagerView> {
        let out = match self.manager_cmd(exe, &["env", "--json"]) {
            Ok(o) if o.success() => o,
            Ok(o) => {
                self.manager_failed(Manager::Mise, "env --json", run::tail(&o.stderr, 10));
                return None;
            }
            Err(e) => {
                self.manager_failed(Manager::Mise, "env --json", e.to_string());
                return None;
            }
        };
        let Ok(serde_json::Value::Object(env)) = serde_json::from_str(&out.stdout) else {
            self.manager_failed(Manager::Mise, "env --json", "unexpected output".to_owned());
            return None;
        };
        let mut view = ManagerView::default();
        for (k, v) in env {
            let Some(v) = v.as_str() else { continue };
            if k.eq_ignore_ascii_case("PATH") {
                view.path = Some(OsString::from(v));
            } else {
                view.vars.push((OsString::from(k), OsString::from(v)));
            }
        }
        // Bin directories: the first PATH entry holding each tool that is not a mise shim.
        let shims = Manager::Mise.shims_dir(self.env());
        if let Some(path) = &view.path {
            for dir in std::env::split_paths(path) {
                if Some(&dir) == shims.as_ref() {
                    continue;
                }
                if view.elixir_bin.is_none() && search::tool_in_dir(&dir, "elixir").is_some() {
                    view.elixir_bin = Some(dir.clone());
                }
                if view.erlang_bin.is_none() && search::tool_in_dir(&dir, "erl").is_some() {
                    view.erlang_bin = Some(dir.clone());
                }
            }
        }
        match self.manager_cmd(exe, &["ls", "--current", "--json"]) {
            Ok(o) if o.success() => {
                if let Ok(serde_json::Value::Object(ls)) =
                    serde_json::from_str::<serde_json::Value>(&o.stdout)
                {
                    for tool in [ToolName::Elixir, ToolName::Erlang] {
                        let Some(e) = ls
                            .get(tool.as_str())
                            .and_then(|a| a.as_array())
                            .and_then(|a| a.first())
                        else {
                            continue;
                        };
                        let src = e
                            .pointer("/source/path")
                            .and_then(|p| p.as_str())
                            .map(PathBuf::from);
                        let installed = e.get("installed").and_then(|b| b.as_bool());
                        let version = e.get("version").and_then(|b| b.as_str()).unwrap_or("?");
                        if installed == Some(false) {
                            self.problems.push(
                                Problem::new(
                                    ProblemKind::DeclaredNotInstalled(tool),
                                    Severity::Error,
                                    format!(
                                        "mise selects {tool} {version}, which is not installed."
                                    ),
                                )
                                .fix("Run `mise install` in the project.")
                                .detail(format!(
                                    "declared in: {}",
                                    src.as_ref()
                                        .map_or("?".to_owned(), |p| p.display().to_string())
                                )),
                            );
                        }
                        match tool {
                            ToolName::Elixir => view.elixir_decl = src,
                            ToolName::Erlang => view.erlang_decl = src,
                        }
                    }
                }
            }
            Ok(o) => self.manager_failed(
                Manager::Mise,
                "ls --current --json",
                run::tail(&o.stderr, 10),
            ),
            Err(e) => self.manager_failed(Manager::Mise, "ls --current --json", e.to_string()),
        }
        Some(view)
    }

    /// `asdf which elixir` and `asdf which erl`; declarations from the static parse (asdf's
    /// own resolution is static too).
    fn run_asdf(&mut self, exe: &Path) -> Option<ManagerView> {
        let mut view = ManagerView::default();
        for (tool, cmd) in [(ToolName::Elixir, "elixir"), (ToolName::Erlang, "erl")] {
            if self.decls.get(tool).is_none() {
                continue;
            }
            match self.manager_cmd(exe, &["which", cmd]) {
                Ok(o) if o.success() => {
                    let p = PathBuf::from(o.stdout.trim());
                    if let Some(bin) = p.parent().filter(|_| p.is_absolute()) {
                        let bin = bin.to_owned();
                        let decl = self.decls.get(tool).map(|d| d.source.clone());
                        match tool {
                            ToolName::Elixir => {
                                view.elixir_bin = Some(bin);
                                view.elixir_decl = decl;
                            }
                            ToolName::Erlang => {
                                view.erlang_bin = Some(bin);
                                view.erlang_decl = decl;
                            }
                        }
                    }
                }
                Ok(o) => {
                    let msg = [run::tail(&o.stdout, 5), run::tail(&o.stderr, 5)].join("\n");
                    self.manager_failed(Manager::Asdf, &format!("which {cmd}"), msg);
                    return None;
                }
                Err(e) => {
                    self.manager_failed(Manager::Asdf, &format!("which {cmd}"), e.to_string());
                    return None;
                }
            }
        }
        Some(view)
    }

    fn not_found(&mut self, kind: ToolKind) {
        if self.problems.iter().any(|p| match &p.kind {
            ProblemKind::NotFound(k) => *k == kind,
            ProblemKind::DeclaredNotInstalled(t) => *t == kind.provider(),
            ProblemKind::ManagerMissing(_) => true,
            _ => false,
        }) {
            return;
        }
        let what = match kind {
            ToolKind::Erl => "Erlang/OTP (erl)",
            ToolKind::Mix => "mix",
            _ => "Elixir",
        };
        let mut msg = format!("{what} was not found.");
        if cfg!(unix) && self.req.login_shell == LoginShell::Never {
            msg.push_str(" If it works in your terminal, the IDE may have been started with a different PATH.");
        }
        self.problems.push(
            Problem::new(ProblemKind::NotFound(kind), Severity::Error, msg)
                .fix("Install Elixir and Erlang/OTP, or configure their paths in the toolchain settings.")
                .detail(format!(
                    "PATH={}",
                    self.req
                        .env
                        .path()
                        .map_or(String::new(), |p| p.to_string_lossy().into_owned())
                )),
        );
    }

    fn apply_runtime(&mut self, info: RuntimeInfo, v: &mut Versions, otp_root: Option<&Path>) {
        if let Some(root) = otp_root {
            let same = search::real_path(root) == search::real_path(&info.otp_root);
            if !same {
                self.problems.push(
                    Problem::new(
                        ProblemKind::RuntimeMismatch,
                        Severity::Warning,
                        "Elixir ran on a different Erlang/OTP installation than the resolved erl.",
                    )
                    .detail(format!(
                        "resolved erl root: {}\nruntime code:root_dir(): {}",
                        root.display(),
                        info.otp_root.display()
                    )),
                );
            }
        }
        if let Some(c) = info.compiled_with
            && c != info.otp.major
        {
            let (sev, msg) = if c > info.otp.major {
                (
                    Severity::Error,
                    format!(
                        "Elixir {} was compiled with OTP {c} but runs on OTP {}; it may fail to \
                         load or behave incorrectly.",
                        info.elixir, info.otp.major
                    ),
                )
            } else {
                (
                    Severity::Warning,
                    format!(
                        "Elixir {} was compiled with OTP {c} but runs on OTP {}. This works, but a \
                         build for OTP {} is recommended.",
                        info.elixir, info.otp.major, info.otp.major
                    ),
                )
            };
            self.problems.push(
                Problem::new(
                    ProblemKind::OtpMismatch {
                        compiled_with: c,
                        running: info.otp.major,
                    },
                    sev,
                    msg,
                )
                .fix(format!(
                    "Install the Elixir {} build for OTP {} (for example `elixir {}-otp-{}` in .tool-versions).",
                    info.elixir, info.otp.major, info.elixir, info.otp.major
                )),
            );
        }
        if !info.json {
            self.problems.push(Problem::new(
                ProblemKind::NoJson,
                Severity::Warning,
                format!(
                    "Elixir {} has no standard-library JSON module (added in 1.18), so the project \
                     probe cannot run.",
                    info.elixir
                ),
            ));
        }
        v.elixir = Some(info.elixir);
        v.otp = Some(info.otp);
        v.erts = Some(info.erts);
        v.elixir_otp = info.compiled_with;
        v.json = Some(info.json);
        v.source = VersionSource::Runtime;
    }

    /// Declared versions that the resolved toolchain does not match (only when the version
    /// manager was not used to resolve the tool).
    fn check_declared(&mut self, elixir: &Option<Tool>, erl: &Option<Tool>, v: &Versions) {
        let cases = [
            (
                ToolName::Elixir,
                elixir,
                v.elixir.as_ref().map(ToString::to_string),
            ),
            (
                ToolName::Erlang,
                erl,
                v.otp.as_ref().map(ToString::to_string),
            ),
        ];
        for (tool, t, actual) in cases {
            let (Some(d), Some(t), Some(actual)) = (self.decls.get(tool), t, actual) else {
                continue;
            };
            if matches!(t.method, Method::Manager(_)) || version_matches(&d.spec, &actual) {
                continue;
            }
            let p = Problem::new(
                ProblemKind::DeclaredMismatch(tool),
                Severity::Warning,
                format!(
                    "{} declares {tool} {}, but {} {actual} was found via {}.",
                    file_name(&d.source),
                    d.spec,
                    tool,
                    t.method
                ),
            )
            .fix("Use the version manager (toolchain method \"auto\"), or install the declared version.")
            .detail(format!("declared in {}\nresolved {}", d.source.display(), t.path.display()));
            self.problems.push(p);
        }
    }

    /// Queries the login shell's PATH; uses it for missing tools and reports differences.
    fn login_shell(&mut self, tools: &mut [Option<Tool>; 4]) {
        let Some(shell) = self.req.env.abs_path("SHELL") else {
            return;
        };
        let name = shell.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !matches!(
            name,
            "bash" | "zsh" | "fish" | "sh" | "dash" | "ksh" | "mksh" | "yash"
        ) {
            self.problems.push(Problem::new(
                ProblemKind::LoginShellFailed,
                Severity::Info,
                format!("The login shell ({name}) is not one Iridis can query for its PATH."),
            ));
            return;
        }
        // A marker no rc file can print (JB-28, ADR 1122): unique to this call. Text before
        // and after it (motds, iTerm's OSC sequences, prompts) is ignored.
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mark = format!("__IRIDIS_PATH_{}_{nonce:x}__", std::process::id());
        let script = format!("printf '%s' {mark}\"$PATH\"{mark}");
        let home = self.env().home().unwrap_or_else(std::env::temp_dir);
        self.spawned += 1;
        let out = run::capture(
            self.sup,
            self.trust.project(),
            self.req
                .env
                .command(&shell)
                .args(["-l", "-i", "-c", &script])
                .cwd(home),
            self.req.timeout.min(Duration::from_secs(10)),
        );
        let login_path = match &out {
            Ok(o) => o
                .stdout
                .split(mark.as_str())
                .nth(1)
                .filter(|_| o.stdout.matches(mark.as_str()).count() >= 2)
                .map(str::to_owned),
            Err(_) => None,
        };
        let Some(login_path) = login_path else {
            let detail = match out {
                Ok(o) => format!(
                    "stdout:\n{}\nstderr:\n{}",
                    run::tail(&o.stdout, 10),
                    run::tail(&o.stderr, 10)
                ),
                Err(e) => e.to_string(),
            };
            self.problems.push(
                Problem::new(
                    ProblemKind::LoginShellFailed,
                    Severity::Info,
                    "The login shell's PATH could not be read.",
                )
                .detail(format!("{} -l -i -c ...\n{detail}", shell.display())),
            );
            return;
        };
        let gui: Vec<PathBuf> = self
            .req
            .env
            .path()
            .map(|p| std::env::split_paths(p).collect())
            .unwrap_or_default();
        let login: Vec<PathBuf> = std::env::split_paths(&login_path).collect();
        let only_login: Vec<&PathBuf> = login.iter().filter(|d| !gui.contains(d)).collect();
        let lp = OsString::from(&login_path);
        let mut used = false;
        for (i, kind) in ToolKind::ALL.into_iter().enumerate() {
            let other = self.search_path(kind, Some(&lp), Method::LoginShell);
            match (&tools[i], other) {
                (None, Some(t)) => {
                    tools[i] = Some(t);
                    used = true;
                }
                (Some(a), Some(b)) if a.path != b.path && kind == ToolKind::Elixir => {
                    self.problems.push(
                        Problem::new(
                            ProblemKind::PathDiffers,
                            Severity::Warning,
                            "Your login shell finds a different Elixir than the IDE does.",
                        )
                        .detail(format!(
                            "IDE: {}\nlogin shell: {}",
                            a.path.display(),
                            b.path.display()
                        )),
                    );
                }
                _ => {}
            }
        }
        let diff = only_login
            .iter()
            .map(|p| format!("  {}", p.display()))
            .collect::<Vec<_>>()
            .join("\n");
        if used {
            self.base_path = Some(lp);
            self.problems.push(
                Problem::new(
                    ProblemKind::FoundViaLoginShell,
                    Severity::Warning,
                    "The toolchain was found only through your login shell's PATH; the IDE was \
                     started with a different PATH.",
                )
                .fix("Configure the toolchain paths explicitly, or start Iridis from a terminal.")
                .detail(format!("entries only in the login shell PATH:\n{diff}")),
            );
        } else if self.req.login_shell == LoginShell::Compare && !only_login.is_empty() {
            self.problems.push(
                Problem::new(
                    ProblemKind::PathDiffers,
                    Severity::Info,
                    "The IDE's PATH lacks entries your login shell has.",
                )
                .detail(format!("entries only in the login shell PATH:\n{diff}")),
            );
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

fn declared_detail(d: &Declarations) -> String {
    [d.elixir.as_ref(), d.erlang.as_ref()]
        .into_iter()
        .flatten()
        .map(|x| format!("{} {} in {}", x.tool, x.spec, x.source.display()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `actual` satisfies a declared `spec` (prefix match on version parts; `system`,
/// `latest`, `path:` and `ref:` always match; an `-otp-NN` suffix is ignored).
pub fn version_matches(spec: &str, actual: &str) -> bool {
    let spec = spec.trim();
    if spec.is_empty()
        || spec == "system"
        || spec.starts_with("latest")
        || spec.starts_with("path:")
        || spec.starts_with("ref:")
    {
        return true;
    }
    let spec = spec.strip_prefix("prefix:").unwrap_or(spec);
    let spec = spec.split("-otp-").next().unwrap_or(spec);
    actual == spec
        || actual
            .strip_prefix(spec)
            .is_some_and(|r| r.starts_with('.') || r.starts_with('-'))
}

// ---- Compatibility with the A-04 status-bar probe -------------------------------------

/// Outcome of [`probe_elixir`] (the A-04 GUI status bar's type; kept source-compatible).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElixirProbe {
    /// `elixir` was found and reported a version.
    Found {
        /// Path of the `elixir` executable or script.
        path: PathBuf,
        /// Elixir version, e.g. `1.20.5`.
        version: String,
        /// Erlang/OTP release, e.g. `29.2` (full version when known).
        otp: Option<String>,
    },
    /// `elixir` was found but did not run, or timed out.
    Broken {
        /// Path of the `elixir` executable or script.
        path: PathBuf,
        /// What went wrong.
        reason: String,
    },
    /// No `elixir` found.
    NotFound,
}

impl ElixirProbe {
    /// Maps a [`Toolchain`] to the status-bar outcome.
    pub fn from_toolchain(t: &Toolchain) -> Self {
        let Some(ex) = &t.elixir else {
            return Self::NotFound;
        };
        let broken = t
            .problems
            .iter()
            .find(|p| matches!(p.kind, ProblemKind::Broken(ToolKind::Elixir)));
        match (broken, &t.versions.elixir) {
            (None, Some(v)) => Self::Found {
                path: ex.path.clone(),
                version: v.to_string(),
                otp: t.versions.otp.as_ref().map(|o| o.full.clone()),
            },
            (Some(p), _) => Self::Broken {
                path: ex.path.clone(),
                reason: p.message.clone(),
            },
            (None, None) => Self::Broken {
                path: ex.path.clone(),
                reason: "unknown Elixir version".to_owned(),
            },
        }
    }
}

/// Finds `elixir` for no particular project (method auto, trusted: the user's own
/// environment) and confirms it runs. Blocking: run off the UI thread.
///
/// Uses a private [`Supervisor`]; inside the IDE prefer [`probe_elixir_with`] with the
/// IDE-wide supervisor so the spawn appears in its audit log, or call [`resolve`] directly
/// for the full doctor data.
pub fn probe_elixir(timeout: Duration) -> ElixirProbe {
    probe_elixir_with(&Supervisor::new(), timeout)
}

/// [`probe_elixir`] with the caller's supervisor.
pub fn probe_elixir_with(sup: &Supervisor, timeout: Duration) -> ElixirProbe {
    let mut req = Request::new(None, Trust::NoProject);
    req.timeout = timeout;
    ElixirProbe::from_toolchain(&resolve(sup, &req))
}

/// Searches `path_var` (a `PATH`-style list) for `name`, with `PATHEXT` on Windows.
pub fn find_on_path(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    let exts = search::executable_extensions(std::env::var_os("PATHEXT").as_deref());
    search::find_in_path(name, path_var, &exts)
}

/// Parses `elixir --version` output into `(elixir_version, otp_release)`.
pub fn parse_version(output: &str) -> Option<(String, Option<String>)> {
    let elixir = output.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("Elixir ")?;
        Some(rest.split_whitespace().next()?.to_owned())
    })?;
    let otp = output.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("Erlang/OTP ")?;
        Some(rest.split_whitespace().next()?.to_owned())
    });
    Some((elixir, otp))
}

mod exec_env;

#[cfg(test)]
mod tests;
