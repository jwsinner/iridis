//! Application model (spec MX-01, §8.4; ticket C-02): which Mix apps a project has, their
//! source and test paths and their dependency declarations.
//!
//! Two sources, one model type ([`ProjectModel`]):
//!
//! - [`files::detect`]: from files alone, safe for untrusted projects (nothing runs). Mix
//!   root, conventional umbrella layout and statically readable `mix.exs` keys (`app:`,
//!   `apps_path:`, `elixirc_paths:`, literal `deps`). [`Origin::Provisional`].
//! - [`probe::run`]: the project probe, trusted projects only. Mix itself evaluates
//!   `mix.exs` (and each umbrella child's); [`Origin::Probed`]. When the probe fails the
//!   project opens in fallback file mode ([`Origin::FileMode`]) with the reason.
//!
//! [`reprobe`] decides which file changes need a new probe and debounces them.
//! Decisions: ADR 0132 (provisional detection rules), ADR 0133 (probe shipping, schema,
//! errors), ADR 0134 (re-probe triggers and debouncing).

pub mod files;
pub mod probe;
pub mod reprobe;

use std::path::{Path, PathBuf};
use std::time::Duration;

pub use probe::ProbeError;

/// A project's application model.
///
/// Invariants: `root` is the canonical Mix root; every [`App::dir`] is absolute; apps are
/// sorted by directory; a provisional or file-mode model never claims more than files show
/// (each guess is flagged on the app).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectModel {
    /// The Mix root (the directory holding the top-level `mix.exs`).
    pub root: PathBuf,
    /// Where the facts came from.
    pub origin: Origin,
    /// An umbrella project (`apps_path:`); its apps are the children.
    pub umbrella: bool,
    /// Umbrella children directory relative to the root (`"apps"`), if an umbrella.
    pub apps_path: Option<String>,
    /// The applications: one for a single-app project, the children for an umbrella.
    pub apps: Vec<App>,
    /// Facts only the probe knows; `Some` exactly when `origin` is [`Origin::Probed`].
    pub probe: Option<ProbeFacts>,
}

/// Where a [`ProjectModel`]'s facts came from (the UI labels it; spec Law 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Read from files only (untrusted project, or the probe has not answered yet).
    Provisional,
    /// Reported by the project probe (Mix evaluated `mix.exs`).
    Probed,
    /// Fallback file mode: the workspace is browsed as files; apps (if any) are the
    /// provisional ones.
    FileMode(FileModeReason),
}

/// Why a project is in fallback file mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileModeReason {
    /// The folder has no `mix.exs`. `candidates` are the Mix projects below it
    /// ([`files::mix_roots_below`]; the UI offers to open one of them as the project).
    NoMixProject {
        /// Folders below with a `mix.exs`, sorted.
        candidates: Vec<PathBuf>,
    },
    /// The probe could not describe the project.
    ProbeFailed(ProbeError),
}

/// One Mix application.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// Application name (`app:`), without the leading `:`.
    pub name: String,
    /// False if `name` is the directory name because `app:` could not be read statically.
    pub name_declared: bool,
    /// The app's directory (absolute).
    pub dir: PathBuf,
    /// `version:` when known.
    pub version: Option<String>,
    /// Elixir source paths (`elixirc_paths`), relative to `dir`.
    pub source_paths: Vec<String>,
    /// Erlang source paths (`erlc_paths`), relative to `dir`.
    pub erlang_paths: Vec<String>,
    /// Test paths (`test_paths`), relative to `dir`.
    pub test_paths: Vec<String>,
    /// False if the paths are a static approximation: the Mix default, or the union of
    /// every clause of an `elixirc_paths(env)` helper (provisional models only).
    pub paths_exact: bool,
    /// Dependency declarations, in declaration order.
    pub deps: Vec<Dep>,
    /// False if `deps` could not be read completely from files (built by code).
    pub deps_exact: bool,
}

impl App {
    /// Absolute Elixir source directories of the app.
    pub fn source_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.source_paths
            .iter()
            .map(|p| join_mix_path(&self.dir, p))
    }

    /// Absolute test directories of the app.
    pub fn test_dirs(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.test_paths.iter().map(|p| join_mix_path(&self.dir, p))
    }
}

/// Joins a Mix path (`/`-separated, relative or absolute) to `base` component-wise, so
/// Windows paths get native separators throughout.
pub fn join_mix_path(base: &Path, p: &str) -> PathBuf {
    if Path::new(p).is_absolute() {
        // Rebuilt from components so a Windows `C:/x/y` reads `C:\x\y`.
        return Path::new(p).components().collect();
    }
    let mut out = base.to_owned();
    for c in p.split('/') {
        match c {
            "" | "." => {}
            c => out.push(c),
        }
    }
    out
}

/// A dependency declaration as Mix sees it (probe) or as written (provisional).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dep {
    /// Package or app name, without the leading `:`.
    pub name: String,
    /// Version requirement (`"~> 1.0"`), if given.
    pub requirement: Option<String>,
    /// Options.
    pub options: DepOptions,
}

/// The common dependency options, typed; everything else in `other`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DepOptions {
    /// `only:` environments (empty: all).
    pub only: Vec<String>,
    /// `runtime:` (`None`: not given, Mix's default `true`).
    pub runtime: Option<bool>,
    /// `optional: true`.
    pub optional: bool,
    /// `in_umbrella: true`.
    pub in_umbrella: bool,
    /// `override: true`.
    pub override_: bool,
    /// `path:`.
    pub path: Option<String>,
    /// `git:`.
    pub git: Option<String>,
    /// `github:` (`owner/repo`).
    pub github: Option<String>,
    /// Other options: name and value in Elixir source form (`"tag"`, `"\"v1\""`).
    pub other: Vec<(String, String)>,
}

/// Facts only the probe reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeFacts {
    /// Probe output schema version.
    pub schema: u32,
    /// `MIX_ENV` the project was evaluated in.
    pub mix_env: String,
    /// `System.version()` of the toolchain that ran the probe.
    pub elixir: String,
    /// `System.otp_release()`.
    pub otp: String,
    /// The project module (`SampleBank.MixProject`).
    pub project_module: String,
    /// `Mix.Project.build_path()` for `mix_env` (absolute).
    pub build_path: PathBuf,
    /// `Mix.Project.deps_path()` (absolute).
    pub deps_path: PathBuf,
    /// The lock file (absolute).
    pub lockfile: PathBuf,
    /// The main config file (absolute; it may not exist).
    pub config_path: PathBuf,
    /// Environments: the probed one plus those with a `config/<env>.exs`, sorted.
    pub environments: Vec<String>,
    /// Preferred environment per task (`cli/0` `preferred_envs` and `preferred_cli_env`).
    pub preferred_envs: Vec<(String, String)>,
    /// An umbrella root's own `deps` (children's are on each [`App`]).
    pub root_deps: Vec<Dep>,
    /// Entries the probe could not interpret (malformed `deps` elements).
    pub warnings: Vec<String>,
    /// Wall time from spawn to parsed result (`probe.time`).
    pub elapsed: Duration,
    /// Time spent inside the VM evaluating (excludes VM boot).
    pub eval: Duration,
    /// True if the probe module was loaded from the cache (false: compiled on this run).
    pub beam_cached: bool,
}

impl ProjectModel {
    /// Fallback file mode after a failed probe: keeps the provisional apps, records why.
    pub fn into_file_mode(mut self, reason: ProbeError) -> Self {
        self.origin = Origin::FileMode(FileModeReason::ProbeFailed(reason));
        self.probe = None;
        self
    }

    /// True for [`Origin::Provisional`] and [`Origin::FileMode`] (the UI says
    /// "provisional").
    pub fn is_provisional(&self) -> bool {
        !matches!(self.origin, Origin::Probed)
    }

    /// The app whose directory contains `path` (innermost), if any.
    pub fn app_for(&self, path: &Path) -> Option<&App> {
        self.apps
            .iter()
            .filter(|a| path.starts_with(&a.dir))
            .max_by_key(|a| a.dir.as_os_str().len())
    }
}
