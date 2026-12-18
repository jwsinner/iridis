//! The project probe (spec §8.4, ticket C-02): Mix's own view of a trusted project.
//!
//! The probe is one Elixir module embedded in the IDE ([`SCRIPT`]), installed into the IDE's
//! cache under a content-addressed name ([`install`]) and run with the project's `elixir`,
//! cwd = the project root and `MIX_ENV` per request. The first run for a toolchain (Elixir
//! minor × OTP major) compiles the module in memory, saves its `.beam` in the cache and runs
//! it; later runs load the beam (`-pa`), which saves the ≈ 45 ms the compile costs (ADR
//! 0133). The module evaluates `mix.exs` with `Mix.Project.in_project` (and each umbrella
//! child's) without compiling the project, loading config or starting anything, and writes
//! one JSON document to the output file, so whatever `mix.exs` prints cannot corrupt it.
//!
//! Entry point: [`run`]. It requires the [`TrustedProject`] token (G9) and a toolchain
//! resolved trusted for that project. Blocking (≈ 0.3 s on Linux: VM boot plus Mix start);
//! call it off the UI thread. Failures come back as [`ProbeError`]; the caller then opens
//! the project in fallback file mode ([`ProjectModel::into_file_mode`]) with the error.
//!
//! JSON schema version 1 (ADR 0133). Additive fields keep the number; the Rust side ignores
//! unknown fields. Any other change bumps [`SCHEMA`], and the script's file name with it.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ide_proc::{ExitInfo, Supervisor};
use serde::Deserialize;

use super::{App, Dep, DepOptions, Origin, ProbeFacts, ProjectModel};
use crate::doctor::ToolKind;
use crate::run::{self, RunError};
use crate::toolchain::Toolchain;
use crate::trust::TrustedProject;

/// The probe module's source, as shipped (`crates/ide-mix/elixir/project_probe.ex`).
pub const SCRIPT: &str = include_str!("../../elixir/project_probe.ex");

/// `-e` code of a run with the cached beam on the code path (`-pa`). Like every `-e` code
/// here it avoids `"`, `%`, `!`, `^`, `&`, `|`, `<`, `>` so `elixir.bat` passes it through
/// `cmd.exe` unchanged.
pub(crate) const RUN: &str = "IridisProjectProbe.main(System.argv())";

/// `-e` code of a first run: `<source> <beam dir> <out.json>`. Compiles the module, saves
/// the beam atomically (temp name, rename; a lost race with another IDE is harmless), runs.
pub(crate) const COMPILE_AND_RUN: &str = "[f, d, o] = System.argv(); \
[{m, b}] = Code.compile_file(f); _ = File.mkdir_p(d); n = Atom.to_string(m); \
t = Path.join(d, Enum.join([n, ~s(.beam.), System.pid()])); :ok = File.write(t, b); \
_ = File.rename(t, Path.join(d, Enum.join([n, ~s(.beam)]))); _ = File.rm(t); m.main([o])";

/// File name of the compiled module.
const BEAM: &str = "Elixir.IridisProjectProbe.beam";

/// JSON schema version this IDE reads and the embedded script writes.
pub const SCHEMA: u32 = 1;

/// Default bound on one probe run. A probe normally takes well under a second; the bound
/// covers a cold disk and slow `mix.exs` code, not a hang.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Options for [`run`].
#[derive(Clone, Debug)]
pub struct ProbeOptions {
    /// `MIX_ENV` to evaluate the project in (default `"dev"`).
    pub mix_env: String,
    /// Bound on the run; on expiry the probe's process tree is stopped.
    pub timeout: Duration,
    /// Directory for the installed script and the output files; default
    /// [`default_cache_dir`].
    pub cache_dir: Option<PathBuf>,
}

impl Default for ProbeOptions {
    fn default() -> Self {
        Self {
            mix_env: "dev".to_owned(),
            timeout: DEFAULT_TIMEOUT,
            cache_dir: None,
        }
    }
}

/// Why the probe produced no model. Every variant has a user-facing message (`Display`)
/// and, where there is one, raw output for "show details" (spec §9.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProbeError {
    /// The toolchain was not resolved trusted for this project, or trust was revoked.
    Untrusted,
    /// The toolchain has no usable `elixir`.
    NoElixir,
    /// No cache directory, or the script could not be installed there.
    Install(String),
    /// `elixir` could not be started.
    Spawn(String),
    /// The probe did not finish in time and was stopped.
    TimedOut(Duration),
    /// The probe exited without writing a result (for example `mix.exs` called
    /// `System.halt/1`, or the VM crashed).
    NoResult {
        /// Exit status, if collected.
        exit: Option<ExitInfo>,
        /// Last lines of stderr and stdout.
        output: String,
    },
    /// The result file is not valid probe JSON.
    Malformed(String),
    /// The result has a schema this IDE does not read.
    Schema(u32),
    /// Mix could not evaluate the project (`mix.exs` raised, no `mix.exs`, ...).
    Project {
        /// `exception`, `exit`, `throw`, `no_project`.
        kind: String,
        /// The error message.
        message: String,
        /// Stack trace or other detail (bounded by the script).
        detail: String,
    },
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Untrusted => f.write_str(
                "The project probe runs mix.exs; trust the project to let Iridis read it.",
            ),
            Self::NoElixir => f.write_str("No working Elixir toolchain to run the project probe."),
            Self::Install(e) => write!(f, "The project probe could not be installed: {e}"),
            Self::Spawn(e) => write!(f, "Elixir could not be started for the project probe: {e}"),
            Self::TimedOut(d) => write!(
                f,
                "The project probe did not finish within {:.0} s and was stopped.",
                d.as_secs_f64()
            ),
            Self::NoResult { exit, .. } => write!(
                f,
                "The project probe exited without a result ({}).",
                match exit {
                    Some(ExitInfo::Code(c)) => format!("exit code {c}"),
                    Some(other) => format!("{other:?}"),
                    None => "no exit status".to_owned(),
                }
            ),
            Self::Malformed(e) => write!(f, "The project probe's result is unreadable: {e}"),
            Self::Schema(n) => write!(
                f,
                "The project probe wrote schema {n}; this Iridis reads schema {SCHEMA}."
            ),
            Self::Project { kind, message, .. } if kind == "no_project" => {
                write!(f, "Mix found no project: {message}")
            }
            Self::Project { message, .. } => write!(f, "Mix could not load the project: {message}"),
        }
    }
}

impl std::error::Error for ProbeError {}

impl ProbeError {
    /// Raw detail for "show output" (stack trace, process output), possibly empty.
    pub fn detail(&self) -> &str {
        match self {
            Self::NoResult { output, .. } => output,
            Self::Project { detail, .. } => detail,
            _ => "",
        }
    }
}

/// The platform's per-user cache directory for the probe (`$XDG_CACHE_HOME/iridis/probe`,
/// `~/Library/Caches/Iridis/probe`, `%LOCALAPPDATA%\Iridis\cache\probe`), or `None`.
pub fn default_cache_dir() -> Option<PathBuf> {
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(windows) {
        var("LOCALAPPDATA").map(|p| p.join("Iridis").join("cache"))
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches/Iridis"))
    } else {
        var("XDG_CACHE_HOME")
            .map(|p| p.join("iridis"))
            .or_else(|| var("HOME").map(|h| h.join(".cache/iridis")))
    };
    base.map(|b| b.join("probe"))
}

/// FNV-1a 64 of the script: names the installed file, so a changed script never reuses a
/// stale copy and two IDE versions can share the cache.
const fn script_hash() -> u64 {
    let b = SCRIPT.as_bytes();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    h
}

/// File name of the installed module source for this IDE build.
pub fn script_file_name() -> String {
    format!("project_probe-s{SCHEMA}-{:016x}.ex", script_hash())
}

/// Directory of the compiled module for `toolchain` under `dir`, or `None` when the
/// toolchain's Elixir or OTP version is unknown (then every run compiles in memory).
/// A beam is only reused by the Elixir minor and OTP major that compiled it.
pub fn beam_dir(dir: &Path, toolchain: &Toolchain) -> Option<PathBuf> {
    let ex = toolchain.versions.elixir.as_ref()?;
    let otp = toolchain.versions.otp.as_ref()?;
    Some(dir.join(format!(
        "ebin-s{SCHEMA}-{:016x}-elixir-{}.{}-otp-{}",
        script_hash(),
        ex.major,
        ex.minor,
        otp.major
    )))
}

static SEQ: AtomicU32 = AtomicU32::new(0);

fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    dir.join(format!(
        "{stem}-{}-{}.{ext}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Installs the script into `dir` (once per script version: the name is content-addressed;
/// written to a temp file and renamed, so concurrent IDEs never see a partial file).
/// Returns its path.
pub fn install(dir: &Path) -> io::Result<PathBuf> {
    let path = dir.join(script_file_name());
    if std::fs::metadata(&path).is_ok_and(|m| m.len() == SCRIPT.len() as u64) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir)?;
    let tmp = unique(dir, "project_probe", "tmp");
    std::fs::write(&tmp, SCRIPT)?;
    match std::fs::rename(&tmp, &path) {
        Ok(()) => Ok(path),
        // Windows: another IDE renamed its copy first and has it open; same bytes.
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

/// Runs the probe for `project` with `toolchain` and returns the probed model.
///
/// Requires `toolchain` to have been resolved with [`Trust::Trusted`] for this project
/// ([`Toolchain::trusted_for`]); the spawn goes through the token, so revoking trust stops
/// it. Nothing is written inside the project. Blocking.
///
/// [`Trust::Trusted`]: crate::Trust::Trusted
pub fn run(
    sup: &Supervisor,
    project: &TrustedProject,
    toolchain: &Toolchain,
    opts: &ProbeOptions,
) -> Result<ProjectModel, ProbeError> {
    let t0 = Instant::now();
    let root = project.root();
    if toolchain.trusted_for(root) != Some(project) {
        return Err(ProbeError::Untrusted);
    }
    let elixir = toolchain
        .command(ToolKind::Elixir)
        .ok_or(ProbeError::NoElixir)?;
    let dir = match &opts.cache_dir {
        Some(d) => d.clone(),
        None => default_cache_dir()
            .ok_or_else(|| ProbeError::Install("no cache directory (HOME unset)".into()))?,
    };
    let source =
        install(&dir).map_err(|e| ProbeError::Install(format!("{}: {e}", dir.display())))?;
    let ebin = beam_dir(&dir, toolchain);
    let cached = ebin.as_deref().is_some_and(|d| d.join(BEAM).is_file());
    let job = Attempt {
        sup,
        project,
        elixir: &elixir,
        source: &source,
        ebin: ebin.as_deref(),
        dir: &dir,
        opts,
    };
    let mut used_cache = cached;
    let mut result = job.run(cached);
    if cached && matches!(result, Err(ProbeError::NoResult { .. })) {
        // A damaged or foreign beam: drop it and compile afresh once.
        if let Some(d) = &ebin {
            let _ = std::fs::remove_dir_all(d);
        }
        used_cache = false;
        result = job.run(false);
    }
    let mut model = result?;
    if let Some(p) = &mut model.probe {
        p.elapsed = t0.elapsed();
        p.beam_cached = used_cache;
    }
    Ok(model)
}

/// One probe process.
struct Attempt<'a> {
    sup: &'a Supervisor,
    project: &'a TrustedProject,
    elixir: &'a ide_proc::CommandSpec,
    source: &'a Path,
    ebin: Option<&'a Path>,
    dir: &'a Path,
    opts: &'a ProbeOptions,
}

impl Attempt<'_> {
    /// With the cached beam (`cached`), else compiling it (and saving it when the beam
    /// directory is known).
    fn run(&self, cached: bool) -> Result<ProjectModel, ProbeError> {
        let out = unique(self.dir, "out", "json");
        let e = self.elixir.clone();
        let spec = match self.ebin {
            Some(d) if cached => e.arg("-pa").arg(d).args(["-e", RUN]).arg(&out),
            Some(d) => e
                .args(["-e", COMPILE_AND_RUN])
                .arg(self.source)
                .arg(d)
                .arg(&out),
            None => e.arg("-r").arg(self.source).args(["-e", RUN]).arg(&out),
        };
        let spec = spec
            .cwd(self.project.root())
            .env("MIX_ENV", &self.opts.mix_env);
        let captured = run::capture(self.sup, Some(self.project), spec, self.opts.timeout);
        let result = std::fs::read(&out);
        let _ = std::fs::remove_file(&out);
        let _ = std::fs::remove_file(out.with_extension("json.tmp"));
        let captured = match captured {
            Ok(c) => c,
            Err(RunError::Spawn(e)) => return Err(ProbeError::Spawn(e.to_string())),
            Err(RunError::TimedOut(d)) => return Err(ProbeError::TimedOut(d)),
        };
        let Ok(bytes) = result else {
            let mut output = run::tail(&captured.stderr, 20);
            let so = run::tail(&captured.stdout, 20);
            if !so.is_empty() {
                output.push_str("\n--- stdout ---\n");
                output.push_str(&so);
            }
            return Err(ProbeError::NoResult {
                exit: captured.exit,
                output,
            });
        };
        parse(&bytes, self.project.root())
    }
}

// ---------------------------------------------------------------------------------------
// Schema 1

#[derive(Deserialize)]
struct OutV1 {
    schema: u32,
    ok: bool,
    #[serde(default)]
    elixir: String,
    #[serde(default)]
    otp: String,
    #[serde(default)]
    eval_us: u64,
    #[serde(default)]
    error: Option<ErrV1>,
    #[serde(default)]
    mix_env: String,
    #[serde(default)]
    project_module: String,
    #[serde(default)]
    umbrella: bool,
    #[serde(default)]
    apps_path: Option<String>,
    #[serde(default)]
    apps: Vec<AppV1>,
    #[serde(default)]
    build_path: String,
    #[serde(default)]
    deps_path: String,
    #[serde(default)]
    lockfile: String,
    #[serde(default)]
    config_path: String,
    #[serde(default)]
    environments: Vec<String>,
    #[serde(default)]
    preferred_envs: BTreeMap<String, String>,
    #[serde(default)]
    root_deps: Vec<DepV1>,
}

#[derive(Deserialize)]
struct ErrV1 {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    detail: String,
}

#[derive(Deserialize)]
struct AppV1 {
    name: String,
    path: String,
    #[serde(default)]
    version: serde_json::Value,
    #[serde(default)]
    elixirc_paths: Vec<String>,
    #[serde(default)]
    erlc_paths: Vec<String>,
    #[serde(default)]
    test_paths: Vec<String>,
    #[serde(default)]
    deps: Vec<DepV1>,
}

#[derive(Deserialize)]
struct DepV1 {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    requirement: Option<String>,
    #[serde(default)]
    options: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    invalid: Option<String>,
}

/// Parses probe output for the project at `root` (the canonical root the probe ran in;
/// relative paths in the output are joined to it). `elapsed` is left zero for the caller.
pub fn parse(bytes: &[u8], root: &Path) -> Result<ProjectModel, ProbeError> {
    #[derive(Deserialize)]
    struct Head {
        schema: u32,
    }
    let head: Head =
        serde_json::from_slice(bytes).map_err(|e| ProbeError::Malformed(e.to_string()))?;
    if head.schema != SCHEMA {
        return Err(ProbeError::Schema(head.schema));
    }
    let o: OutV1 =
        serde_json::from_slice(bytes).map_err(|e| ProbeError::Malformed(e.to_string()))?;
    debug_assert_eq!(o.schema, SCHEMA);
    if !o.ok {
        let e = o.error.unwrap_or(ErrV1 {
            kind: "unknown".into(),
            message: "the probe reported a failure without details".into(),
            detail: String::new(),
        });
        return Err(ProbeError::Project {
            kind: e.kind,
            message: e.message,
            detail: e.detail,
        });
    }
    // Mix paths use `/`; join component-wise so Windows paths get native separators.
    let abs = |p: &str| -> PathBuf {
        let p = Path::new(p);
        if p.is_absolute() {
            return p.to_owned();
        }
        let mut out = root.to_owned();
        for c in p.to_str().unwrap_or_default().split('/') {
            if !c.is_empty() && c != "." {
                out.push(c);
            }
        }
        out
    };
    let mut warnings = Vec::new();
    let deps_of = |list: Vec<DepV1>, warnings: &mut Vec<String>| -> Vec<Dep> {
        list.into_iter()
            .filter_map(|d| match (d.name, d.invalid) {
                (Some(name), None) => Some(Dep {
                    name,
                    requirement: d.requirement,
                    options: options(d.options),
                }),
                (_, invalid) => {
                    warnings.push(format!(
                        "deps entry not understood: {}",
                        invalid.unwrap_or_default()
                    ));
                    None
                }
            })
            .collect()
    };
    let mut apps: Vec<App> = o
        .apps
        .into_iter()
        .map(|a| App {
            name_declared: !a.name.is_empty(),
            name: a.name,
            dir: abs(&a.path),
            version: a.version.as_str().map(str::to_owned),
            source_paths: a.elixirc_paths,
            erlang_paths: a.erlc_paths,
            test_paths: a.test_paths,
            paths_exact: true,
            deps: deps_of(a.deps, &mut warnings),
            deps_exact: true,
        })
        .collect();
    apps.sort_by(|a, b| a.dir.cmp(&b.dir));
    let root_deps = deps_of(o.root_deps, &mut warnings);
    Ok(ProjectModel {
        root: root.to_owned(),
        origin: Origin::Probed,
        umbrella: o.umbrella,
        apps_path: o.apps_path,
        apps,
        probe: Some(ProbeFacts {
            schema: o.schema,
            mix_env: o.mix_env,
            elixir: o.elixir,
            otp: o.otp,
            project_module: o.project_module,
            build_path: abs(&o.build_path),
            deps_path: abs(&o.deps_path),
            lockfile: abs(&o.lockfile),
            config_path: abs(&o.config_path),
            environments: o.environments,
            preferred_envs: o.preferred_envs.into_iter().collect(),
            root_deps,
            warnings,
            elapsed: Duration::ZERO,
            eval: Duration::from_micros(o.eval_us),
            beam_cached: false,
        }),
    })
}

fn options(map: BTreeMap<String, serde_json::Value>) -> DepOptions {
    use serde_json::Value;
    let mut o = DepOptions::default();
    for (k, v) in map {
        match (k.as_str(), &v) {
            ("only", Value::String(s)) => o.only = vec![s.clone()],
            ("only", Value::Array(xs)) if xs.iter().all(Value::is_string) => {
                o.only = xs
                    .iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect();
            }
            ("runtime", Value::Bool(b)) => o.runtime = Some(*b),
            ("optional", Value::Bool(b)) => o.optional = *b,
            ("in_umbrella", Value::Bool(b)) => o.in_umbrella = *b,
            ("override", Value::Bool(b)) => o.override_ = *b,
            ("path", Value::String(s)) => o.path = Some(s.clone()),
            ("git", Value::String(s)) => o.git = Some(s.clone()),
            ("github", Value::String(s)) => o.github = Some(s.clone()),
            _ => o.other.push((k, source_form(&v))),
        }
    }
    o
}

/// Elixir source form of a probe JSON value (strings quoted, `{"expr": e}` as `e`).
fn source_form(v: &serde_json::Value) -> String {
    use serde_json::Value;
    match v {
        Value::Null => "nil".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("{s:?}"),
        Value::Array(xs) => format!(
            "[{}]",
            xs.iter().map(source_form).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(m) => match m.get("expr").and_then(Value::as_str) {
            Some(e) => e.to_owned(),
            None => v.to_string(),
        },
    }
}

#[cfg(test)]
mod tests;
