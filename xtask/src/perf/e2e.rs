//! `cargo xtask perf-e2e` (Tier 3): runs the scenarios in `perf/e2e.toml`, reads the traces
//! the app writes (`ide-perf` phase markers), splits each stage into IDE overhead and
//! toolchain time, compares with the floor and budgets, and writes
//! `perf/results/<os>/<date>-<commit>.json`. Driver design: ADR 0112.
//!
//! ```toml
//! [[scenario]]
//! name = "ttw-library-cold"
//! package = "ide-ui"
//! bin = "iridis"                  # or: example = "trace_demo"
//! features = []                   # cargo features of `package`
//! args = ["{project}", "{project}/lib/x.ex"]   # {project}: the scenario's project copy
//! prime_args = ["{project}"]      # args of the unmeasured warm-up runs (default: args)
//! project = "fixtures/library"    # copied to <target>/perf/e2e/<name>/project
//! fixture_project = "phoenix-with-deps"  # or: a fetched fixture, `deps/` included (hard links);
//!                                 #   the scenario is skipped (note) when it is not fetched
//! empty_project = false           # true: an empty folder as the project
//! git = false                     # true: the copy becomes a git repository (one commit)
//! git_modify = ["lib/x.ex"]       # with `git`: files changed after the commit (a line added)
//! state = "cold"                  # none | cold | warm (see below)
//! env = { IRIDIS_TRUST_FOR_PERF = "1" }   # values: {project} and {root} (the repository) expand
//! gui = true                      # Linux without a display: run under a private Xvfb
//! fixture = "library"             # fixture name used for budget lookups
//! runs = 5                        # measured runs
//! warmup = 1                      # unmeasured runs first
//! timeout_s = 300
//! exit_after = ["editor.file_visible", "lsp.expert_ready"]  # the app quits once all are reached
//!                                 #   (optional when every metric is `samples`: the program
//!                                 #   exits by itself)
//! samples_env = "IRIDIS_PERF_SAMPLES"  # set to a per-run file the program writes samples to
//!
//! [[scenario.metric]]
//! name = "ttw.s3.cold"
//! from = "launch"                 # "launch" (spawn time) or a phase name
//! to = "lsp.expert_ready"         # a phase, or a list: the latest of them
//! split = true                    # also report <name>.ide and <name>.toolchain
//! toolchain = [["toolchain.resolve.start", "toolchain.resolve.end"],
//!              ["lsp.expert_spawned", "lsp.expert_ready"]]
//! requires_toolchain = true       # skipped (with a note) when no `elixir` is on PATH
//! floor = "floor.ttw_s1"          # a metric of an earlier scenario: report ×floor
//!
//! [[scenario.metric]]
//! name = "framework.build"
//! samples = true                  # values from the run's samples file, not from the trace
//! ```
//!
//! **Samples** (ADR 0930): a metric measured many times inside one run (a frame, a build,
//! a refresh) is not a span between two trace events. With `samples = true` the program
//! writes `{"metrics": {"<metric>": <ms> | [<ms>, …]}}` to the file named by the
//! scenario's `samples_env` variable; the measured runs' values are pooled and the budget's
//! percentile is taken over all of them. The trace is still read when the program writes
//! one (renderer, suite counters).
//!
//! **State.** `cold`: every run (warm-ups included) gets a fresh, empty app-data directory
//! (`IRIDIS_DATA_DIR`: session, logs, ExUnit formatter cache) and the project's build output
//! (`_build`, `.expert`) is deleted; fetched `deps/` stay (fixtures are measured "with
//! dependencies fetched", tickets.md A-03). `warm`: one data directory and project for all
//! runs; the warm-up runs (with `prime_args`) create the session the measured runs restore.
//! `none`: no data directory is set (the harness self-test). A warm scenario's first run
//! starts at least 2 s after its project copy was made, so the directory stamps the app
//! saves are not racy (ADR 0301) and the measured runs validate a saved tree, not re-list it
//! (ADR 0353).
//!
//! **IDE overhead vs toolchain time** (ADR 0111): a stage's toolchain time is the union of
//! its `toolchain` intervals clipped to the stage; IDE overhead is the rest.
//!
//! **Renderer** (ADR 0331, Linux): GUI scenarios render with Mesa's software Vulkan driver
//! (lavapipe) by default, so numbers compare across hosts and containers; `--gpu intel` uses
//! the Intel iGPU (Mesa ANV; in Docker pass `--device /dev/dri` and the `render`/`video`
//! groups), `--gpu system` leaves the choice to the Vulkan loader. Mesa's shader cache is a
//! directory per renderer under the scenario work dir: `--shader-cache warm` (default) keeps it
//! across runs (the warm-up runs fill it), `cold` empties it before every run. Under the
//! harness's private Xvfb, which has no DRI3, a hardware driver presents through
//! `MESA_VK_WSI_DEBUG=sw`. The app reports the adapter it drew with in its trace
//! (`otherData.renderer`); the harness checks it matches the request and records it per
//! scenario, and the request in `machine.renderer`.
//!
//! **Suite counters** (ADR 0172): events that must not happen anywhere in the suite are
//! counted over every run's trace, warm-ups included, and reported once as a metric of the
//! pseudo-scenario `suite` with fixture `e2e-suite` and unit `count`. Each counter allows a
//! number of events per run that are not counted. `compile.redundant`: the
//! `job.compile_redundant` events `ide-mix`'s job queue marks for each compile the user did
//! not request (T5), none allowed; its budget is 0. `vm.restart` (C-10, ADR 0473): the
//! `run.vm_started` events beyond the first of each run (no scenario starts the user's app
//! twice, so a second start in a run is a VM the IDE restarted).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::Value;

use super::budgets::Budgets;
use super::results::{BudgetCheck, Machine, MetricResult, ResultFile, SCHEMA, ScenarioResult};
use super::waivers::Waivers;
use crate::util::{self, Date, Os, Res, cargo, git, output, probe};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct E2eFile {
    scenario: Vec<Scenario>,
}

/// One phase name or several.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    /// One.
    One(String),
    /// Several.
    Many(Vec<String>),
}

impl OneOrMany {
    /// No names.
    fn none() -> OneOrMany {
        OneOrMany::Many(Vec::new())
    }

    /// The names.
    pub fn names(&self) -> Vec<String> {
        match self {
            OneOrMany::One(s) => vec![s.clone()],
            OneOrMany::Many(v) => v.clone(),
        }
    }
}

/// How app state is prepared between runs (module docs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// No app-data directory handling.
    #[default]
    None,
    /// Fresh app-data directory and no project build output for every run.
    Cold,
    /// One app-data directory and project for all runs, primed by the warm-up runs.
    Warm,
}

impl State {
    fn as_str(self) -> &'static str {
        match self {
            State::None => "none",
            State::Cold => "cold",
            State::Warm => "warm",
        }
    }
}

/// One scenario.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    /// Name, used in results and `--scenario`.
    pub name: String,
    /// What it measures.
    #[serde(default)]
    pub description: String,
    /// Package with the binary.
    pub package: String,
    /// Example target to run.
    #[serde(default)]
    pub example: Option<String>,
    /// Binary target to run.
    #[serde(default)]
    pub bin: Option<String>,
    /// Features of `package` to enable.
    #[serde(default)]
    pub features: Vec<String>,
    /// Arguments for the app (`{project}` is replaced).
    #[serde(default)]
    pub args: Vec<String>,
    /// Arguments for the warm-up runs (default: `args`).
    #[serde(default)]
    pub prime_args: Option<Vec<String>>,
    /// Repository-relative directory copied as the scenario's project.
    #[serde(default)]
    pub project: Option<String>,
    /// A fetched fixture (`cargo xtask fixtures fetch <name>`) as the scenario's project,
    /// `deps/` included: hard-linked from the fixture cache where the file system allows,
    /// else copied with the files' modification times (ADR 0353).
    #[serde(default)]
    pub fixture_project: Option<String>,
    /// Use an empty folder as the project.
    #[serde(default)]
    pub empty_project: bool,
    /// Make the project copy a git repository: `git init`, everything committed once.
    #[serde(default)]
    pub git: bool,
    /// With `git`: project-relative files that get a line appended after the commit, so the
    /// repository has working-tree changes.
    #[serde(default)]
    pub git_modify: Vec<String>,
    /// State handling between runs.
    #[serde(default)]
    pub state: State,
    /// Extra environment for the app.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Needs a display (Linux: a private Xvfb when there is none).
    #[serde(default)]
    pub gui: bool,
    /// Fixture for budget lookups.
    pub fixture: String,
    /// Measured runs.
    pub runs: u32,
    /// Unmeasured warm-up runs.
    #[serde(default)]
    pub warmup: u32,
    /// Per-run timeout.
    pub timeout_s: u64,
    /// Phases after which the app writes its trace and exits (all of them). Empty: the
    /// program exits by itself (only when every metric is a `samples` metric).
    #[serde(default = "OneOrMany::none")]
    pub exit_after: OneOrMany,
    /// The variable the harness sets to each run's samples file (`samples` metrics).
    #[serde(default)]
    pub samples_env: Option<String>,
    /// Metrics computed from each trace.
    pub metric: Vec<MetricSpec>,
}

/// A duration between two trace events, or values the program measured itself.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSpec {
    /// Metric name (budget key).
    pub name: String,
    /// Start event: `launch` or a phase name (not with `samples`).
    #[serde(default)]
    pub from: String,
    /// End event: a phase name, or several (the latest counts; not with `samples`).
    #[serde(default = "OneOrMany::none")]
    pub to: OneOrMany,
    /// The values come from the run's samples file (module docs), in ms.
    #[serde(default)]
    pub samples: bool,
    /// Report `<name>.ide` and `<name>.toolchain` too.
    #[serde(default)]
    pub split: bool,
    /// Toolchain intervals `[start, end]` (phase names) subtracted for the IDE overhead.
    #[serde(default)]
    pub toolchain: Vec<[String; 2]>,
    /// Skipped when no Elixir is on `PATH`.
    #[serde(default)]
    pub requires_toolchain: bool,
    /// Floor metric (from an earlier scenario of the same invocation).
    #[serde(default)]
    pub floor: Option<String>,
}

/// Loads `perf/e2e.toml`.
pub fn load(root: &Path) -> Res<Vec<Scenario>> {
    load_file(&root.join("perf/e2e.toml"))
}

/// Loads a scenario file (`perf/e2e.toml`, or `--scenarios-file` for trying a scenario before
/// it is added to the protected file).
pub fn load_file(p: &Path) -> Res<Vec<Scenario>> {
    let text =
        std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    let f: E2eFile = toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    for s in &f.scenario {
        if s.example.is_some() == s.bin.is_some() {
            return Err(format!(
                "scenario {}: set exactly one of `example` or `bin`",
                s.name
            ));
        }
        if s.runs == 0 {
            return Err(format!("scenario {}: runs must be > 0", s.name));
        }
        if s.state == State::Warm && s.warmup == 0 {
            return Err(format!(
                "scenario {}: a warm scenario needs warmup >= 1 to create its state",
                s.name
            ));
        }
        let sources = usize::from(s.project.is_some())
            + usize::from(s.fixture_project.is_some())
            + usize::from(s.empty_project);
        if sources > 1 {
            return Err(format!(
                "scenario {}: set one of `project`, `fixture_project` or `empty_project`",
                s.name
            ));
        }
        if s.fixture_project.is_some() && s.env.contains_key("IRIDIS_PERF_S2F") {
            // Its files are hard links into the fixture cache: a scenario that edits must
            // copy (`project`).
            return Err(format!(
                "scenario {}: `fixture_project` is read-only; an editing scenario needs `project`",
                s.name
            ));
        }
        if s.git && s.project.is_none() {
            return Err(format!("scenario {}: `git` needs a `project`", s.name));
        }
        if !s.git_modify.is_empty() && !s.git {
            return Err(format!("scenario {}: `git_modify` needs `git`", s.name));
        }
        for m in &s.metric {
            let spans = !m.from.is_empty() || !m.to.names().is_empty();
            if m.samples && (spans || m.split || !m.toolchain.is_empty() || s.samples_env.is_none())
            {
                return Err(format!(
                    "scenario {} / {}: a `samples` metric has no `from`, `to`, `split` or \
                     `toolchain`, and its scenario sets `samples_env`",
                    s.name, m.name
                ));
            }
            if !m.samples && (m.from.is_empty() || m.to.names().is_empty()) {
                return Err(format!(
                    "scenario {} / {}: set `from` and `to` (or `samples = true`)",
                    s.name, m.name
                ));
            }
        }
        if s.exit_after.names().is_empty() && s.metric.iter().any(|m| !m.samples) {
            return Err(format!(
                "scenario {}: `exit_after` is needed for trace metrics",
                s.name
            ));
        }
    }
    Ok(f.scenario)
}

/// Builds the scenario's binary (release) and returns its path.
fn build(root: &Path, s: &Scenario) -> Res<PathBuf> {
    let mut c = cargo();
    c.current_dir(root)
        .args([
            "build",
            "--release",
            "--message-format=json-render-diagnostics",
        ])
        .args(["-p", &s.package]);
    let target = match (&s.example, &s.bin) {
        (Some(e), _) => {
            c.args(["--example", e]);
            e
        }
        (None, Some(b)) => {
            c.args(["--bin", b]);
            b
        }
        (None, None) => unreachable!("validated in load"),
    };
    if !s.features.is_empty() {
        c.arg("--features").arg(s.features.join(","));
    }
    c.stderr(Stdio::inherit());
    let out = c.output().map_err(|e| format!("cargo build: {e}"))?;
    if !out.status.success() {
        return Err(format!("building scenario {} failed", s.name));
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["target"]["name"] == target.as_str())
        .find_map(|v| v["executable"].as_str().map(PathBuf::from))
        .ok_or_else(|| format!("scenario {}: cargo reported no executable", s.name))
}

/// Event name -> nanoseconds from the trace zero (first occurrence), from a trace file.
pub fn read_trace(path: &Path) -> Res<BTreeMap<String, u64>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("no trace at {}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if v["otherData"]["format"] != "iridis-trace" {
        return Err(format!("{}: not an iridis trace", path.display()));
    }
    let mut out = BTreeMap::new();
    for e in v["traceEvents"].as_array().into_iter().flatten() {
        if e["ph"] != "i" {
            continue;
        }
        if let (Some(name), Some(ts)) = (e["name"].as_str(), e["args"]["ts_ns"].as_u64()) {
            out.entry(name.to_owned()).or_insert(ts);
        }
    }
    if v["otherData"]["zero"] != "launch" {
        out.remove("launch");
    }
    Ok(out)
}

/// The renderer the app reported in a trace (`otherData.renderer`), if any.
pub fn read_renderer(path: &Path) -> Res<Option<String>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("no trace at {}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(v["otherData"]["renderer"].as_str().map(str::to_owned))
}

/// The Vulkan driver GUI scenarios render with (Linux; ADR 0331).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Gpu {
    /// Mesa lavapipe, CPU rendering (the default: comparable across hosts and containers).
    #[default]
    Software,
    /// Mesa's Intel driver (ANV), on the host's `/dev/dri` render node.
    Intel,
    /// No override: whatever the Vulkan loader picks.
    System,
}

/// Mesa's shader cache between runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShaderCache {
    /// Kept across runs (warm-up runs fill it).
    #[default]
    Warm,
    /// Emptied before every run.
    Cold,
}

impl Gpu {
    /// `software`, `intel` or `system`.
    pub fn parse(s: &str) -> Res<Gpu> {
        match s {
            "software" | "lavapipe" => Ok(Gpu::Software),
            "intel" | "anv" => Ok(Gpu::Intel),
            "system" => Ok(Gpu::System),
            _ => Err(format!("--gpu: {s:?} is not software, intel or system")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Gpu::Software => "software",
            Gpu::Intel => "intel",
            Gpu::System => "system",
        }
    }

    /// The Vulkan ICD manifest forced for this renderer (Linux).
    fn icd(self) -> Option<&'static str> {
        match self {
            Gpu::Software => Some("/usr/share/vulkan/icd.d/lvp_icd.json"),
            Gpu::Intel => Some("/usr/share/vulkan/icd.d/intel_icd.json"),
            Gpu::System => None,
        }
    }

    /// Whether `reported` (the app's `otherData.renderer`) is the renderer asked for.
    fn matches(self, reported: &str) -> bool {
        let software = reported.contains("(software)") || reported.contains("llvmpipe");
        match self {
            Gpu::Software => software,
            Gpu::Intel => !software && reported.contains("Intel"),
            Gpu::System => true,
        }
    }
}

impl ShaderCache {
    /// `warm` or `cold`.
    pub fn parse(s: &str) -> Res<ShaderCache> {
        match s {
            "warm" => Ok(ShaderCache::Warm),
            "cold" => Ok(ShaderCache::Cold),
            _ => Err(format!("--shader-cache: {s:?} is not warm or cold")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            ShaderCache::Warm => "warm",
            ShaderCache::Cold => "cold",
        }
    }
}

/// What `machine.renderer` records for a run with these options.
pub fn renderer_label(gpu: Gpu, cache: ShaderCache) -> String {
    if !cfg!(target_os = "linux") {
        return "system".to_owned();
    }
    match gpu {
        Gpu::Software => format!("software (Mesa lavapipe), shader cache {}", cache.as_str()),
        Gpu::Intel => format!("intel (Mesa ANV), shader cache {}", cache.as_str()),
        Gpu::System => format!(
            "system (Vulkan loader's choice), shader cache {}",
            cache.as_str()
        ),
    }
}

/// The environment GUI runs get for `gpu` (Linux), and the shader cache directory.
fn gpu_env(gpu: Gpu, work: &Path, private_xvfb: bool) -> Res<(Vec<(String, String)>, PathBuf)> {
    let cache = work.join("mesa-shader-cache").join(gpu.as_str());
    let mut env = vec![(
        "MESA_SHADER_CACHE_DIR".to_owned(),
        cache.to_string_lossy().into_owned(),
    )];
    if !cfg!(target_os = "linux") {
        return Ok((Vec::new(), cache));
    }
    if let Some(icd) = gpu.icd() {
        if !Path::new(icd).is_file() {
            return Err(format!(
                "--gpu {}: no Vulkan driver manifest at {icd} (install mesa-vulkan-drivers)",
                gpu.as_str()
            ));
        }
        env.push(("VK_ICD_FILENAMES".to_owned(), icd.to_owned()));
    }
    if gpu == Gpu::Intel {
        let has_node = std::fs::read_dir("/dev/dri").is_ok_and(|d| {
            d.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("renderD"))
        });
        if !has_node {
            return Err(
                "--gpu intel: no /dev/dri render node (in Docker: --device /dev/dri \
                 --group-add <render gid> --group-add <video gid>)"
                    .into(),
            );
        }
        if private_xvfb {
            // Xvfb has no DRI3: ANV refuses to present to it unless it copies through the CPU.
            env.push(("MESA_VK_WSI_DEBUG".to_owned(), "sw".to_owned()));
        }
    }
    Ok((env, cache))
}

/// Suite counters: (metric, fixture, trace event counted, events per run not counted). See
/// the module docs.
pub const SUITE_COUNTERS: &[(&str, &str, &str, u64)] = &[
    ("compile.redundant", "e2e-suite", "job.compile_redundant", 0),
    ("vm.restart", "e2e-suite", "run.vm_started", 1),
];

/// What one run adds to a suite counter: its events beyond the `allowed` ones.
pub fn counted(events: u64, allowed: u64) -> u64 {
    events.saturating_sub(allowed)
}

/// Event name -> number of instant events with that name, from a trace file.
pub fn count_events(path: &Path) -> Res<BTreeMap<String, u64>> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("no trace at {}: {e}", path.display()))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = BTreeMap::new();
    for e in v["traceEvents"].as_array().into_iter().flatten() {
        if e["ph"] == "i"
            && let Some(name) = e["name"].as_str()
        {
            *out.entry(name.to_owned()).or_insert(0) += 1;
        }
    }
    Ok(out)
}

/// Total length of the union of `intervals`, each clipped to `[lo, hi]`.
pub fn union_within(intervals: &mut [(u64, u64)], lo: u64, hi: u64) -> u64 {
    intervals.sort_unstable();
    let mut total = 0;
    let mut cur: Option<(u64, u64)> = None;
    for &(a, b) in intervals.iter() {
        let (a, b) = (a.max(lo), b.min(hi));
        if a >= b {
            continue;
        }
        cur = match cur {
            Some((ca, cb)) if a <= cb => Some((ca, cb.max(b))),
            Some((ca, cb)) => {
                total += cb - ca;
                Some((a, b))
            }
            None => Some((a, b)),
        };
    }
    if let Some((ca, cb)) = cur {
        total += cb - ca;
    }
    total
}

/// One run's values for a metric: total, IDE overhead, toolchain time (ns).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    /// From `from` to `to`.
    pub total: u64,
    /// `total - toolchain`.
    pub ide: u64,
    /// Union of the toolchain intervals within the stage.
    pub toolchain: u64,
}

/// Evaluates `m` on one trace's events.
pub fn evaluate(m: &MetricSpec, ev: &BTreeMap<String, u64>) -> Result<Split, String> {
    let t = |name: &str| {
        ev.get(name)
            .copied()
            .ok_or_else(|| format!("trace has no `{name}` event (needed by {})", m.name))
    };
    let from = t(&m.from)?;
    let mut to = None;
    for n in m.to.names() {
        let v = t(&n)?;
        to = Some(to.map_or(v, |x: u64| x.max(v)));
    }
    let to = to.ok_or_else(|| format!("metric {}: empty `to`", m.name))?;
    let mut iv: Vec<(u64, u64)> = m
        .toolchain
        .iter()
        .filter_map(|[a, b]| {
            let a = *ev.get(a)?;
            // An interval still open at the end of the stage ends with it.
            let b = ev.get(b).copied().unwrap_or(to);
            Some((a, b))
        })
        .collect();
    let total = to.saturating_sub(from);
    let toolchain = union_within(&mut iv, from, to);
    Ok(Split {
        total,
        ide: total - toolchain,
        toolchain,
    })
}

fn unix_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

/// What one run needs besides the scenario.
struct RunSetup<'a> {
    args: &'a [String],
    project: Option<&'a Path>,
    data_dir: Option<&'a Path>,
    exit_after: &'a str,
    display: Option<&'a str>,
    /// Renderer environment (ADR 0331).
    gpu_env: &'a [(String, String)],
    /// This run's samples file, set in the scenario's `samples_env` variable.
    samples: Option<&'a Path>,
}

fn expand(arg: &str, project: Option<&Path>) -> String {
    let arg = arg.replace("{root}", &util::root().to_string_lossy());
    match project {
        Some(p) => arg.replace("{project}", &p.to_string_lossy()),
        None => arg,
    }
}

/// The values of `metric` in a samples file's `metrics` object (ms): one number or a list.
pub fn read_samples(v: &Value, metric: &str) -> Result<Vec<f64>, String> {
    let x = &v["metrics"][metric];
    match x {
        Value::Number(n) => Ok(n.as_f64().into_iter().collect()),
        Value::Array(a) => a
            .iter()
            .map(|e| {
                e.as_f64()
                    .ok_or_else(|| format!("{metric}: {e} is not a number"))
            })
            .collect(),
        Value::Null => Err(format!("the samples file has no `metrics.{metric}`")),
        _ => Err(format!("{metric}: not a number or a list of numbers")),
    }
}

fn run_once(
    exe: &Path,
    s: &Scenario,
    setup: &RunSetup<'_>,
    trace: &Path,
) -> Res<BTreeMap<String, u64>> {
    let _ = std::fs::remove_file(trace);
    let mut c = Command::new(exe);
    c.args(setup.args.iter().map(|a| expand(a, setup.project)))
        .envs(s.env.iter().map(|(k, v)| (k, expand(v, setup.project))))
        .envs(setup.gpu_env.iter().map(|(k, v)| (k, v)))
        .env("IRIDIS_TRACE", trace)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    if !setup.exit_after.is_empty() {
        c.env("IRIDIS_TRACE_EXIT_AFTER", setup.exit_after);
    }
    if let (Some(var), Some(p)) = (&s.samples_env, setup.samples) {
        let _ = std::fs::remove_file(p);
        c.env(var, p);
    }
    if let Some(d) = setup.data_dir {
        c.env("IRIDIS_DATA_DIR", d);
    }
    if let Some(d) = setup.display {
        c.env("DISPLAY", d);
    }
    if let Some(p) = setup.project {
        c.current_dir(p);
    }
    // As close to the spawn as possible: this is the trace's zero ("launch").
    c.env("IRIDIS_TRACE_LAUNCH_UNIX_NS", unix_ns().to_string());
    let mut child = c
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    let deadline = Instant::now() + Duration::from_secs(s.timeout_s);
    let status = loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "scenario {}: timed out after {} s (did the app reach {}?)",
                s.name,
                s.timeout_s,
                if setup.exit_after.is_empty() {
                    "its end"
                } else {
                    setup.exit_after
                }
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !status.success() {
        return Err(format!("scenario {}: app exited with {status}", s.name));
    }
    if setup.exit_after.is_empty() && !trace.exists() {
        // A samples-only program without phase markers (an example of another crate).
        return Ok(BTreeMap::new());
    }
    read_trace(trace)
}

fn machine() -> Machine {
    let cpu = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|s| s.trim().to_owned())
            })
            .unwrap_or_default()
    } else if cfg!(target_os = "macos") {
        probe("sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_default()
    } else {
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default()
    };
    Machine {
        label: std::env::var("IRIDIS_PERF_MACHINE").unwrap_or_else(|_| "unlabeled".into()),
        cpu,
        logical_cpus: std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(0),
        renderer: None,
    }
}

/// Whether an `elixir` executable is on `PATH` (Windows: `.bat`/`.cmd`/`.exe` too).
fn elixir_on_path() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let names: &[&str] = if cfg!(windows) {
        &["elixir.bat", "elixir.cmd", "elixir.exe"]
    } else {
        &["elixir"]
    };
    std::env::split_paths(&path).any(|d| names.iter().any(|n| d.join(n).is_file()))
}

/// A private X server for GUI scenarios on a Linux host without a display (also used by
/// `cargo xtask journeys`, `soak` and `crash`).
pub(crate) struct Xvfb {
    child: Child,
    pub(crate) display: String,
}

impl Xvfb {
    /// The server's pid (the soak samples its memory: the windows, pixmaps and glyphs the
    /// IDE keeps in the X server; ADR 1170).
    pub(crate) fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(crate) fn start() -> Res<Xvfb> {
        for n in 90..120u32 {
            let sock = PathBuf::from(format!("/tmp/.X11-unix/X{n}"));
            let lock = PathBuf::from(format!("/tmp/.X{n}-lock"));
            if sock.exists() || lock.exists() {
                continue;
            }
            // `-noreset`: by default an X server regenerates itself when its last client
            // disconnects, and a client that connects in the next ~10 ms waits for it. Runs
            // start back to back, so every run but the first paid 7-8 ms in `ui.app_init`
            // that a desktop session, whose server always has clients, never sees (ADR 0333).
            let child = Command::new("Xvfb")
                .arg(format!(":{n}"))
                .args(["-noreset", "-nolisten", "tcp"])
                .args(["-screen", "0", "1440x900x24"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| {
                    format!(
                        "no display and Xvfb could not start ({e}); install xvfb, set \
                         DISPLAY, or pass --no-xvfb"
                    )
                })?;
            let mut x = Xvfb {
                child,
                display: format!(":{n}"),
            };
            let deadline = Instant::now() + Duration::from_secs(10);
            while !sock.exists() {
                if Instant::now() > deadline || x.child.try_wait().ok().flatten().is_some() {
                    return Err(format!("Xvfb on :{n} did not come up"));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            println!("perf-e2e: no display; started Xvfb on {}", x.display);
            return Ok(x);
        }
        Err("no free X display number for Xvfb".into())
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn needs_xvfb() -> bool {
    cfg!(target_os = "linux")
        && std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty())
        && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|d| d.is_empty())
}

/// Copies `from` into `to` (overwriting files; keeping what only `to` has, such as fetched
/// `deps/`), skipping build output.
fn sync_dir(from: &Path, to: &Path) -> Res<()> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name();
        if matches!(
            name.to_str(),
            Some("_build" | "deps" | ".expert" | ".elixir_ls")
        ) {
            continue;
        }
        let dst = to.join(&name);
        let ft = e.file_type().map_err(|e| e.to_string())?;
        if ft.is_dir() {
            sync_dir(&e.path(), &dst)?;
        } else {
            std::fs::copy(e.path(), &dst).map_err(|err| format!("{}: {err}", dst.display()))?;
        }
    }
    Ok(())
}

/// How long a warm scenario waits after making its project copy (above ide-fs's and
/// ide-index's 2 s racy window).
const RACY_WAIT: Duration = Duration::from_millis(2100);

/// Mirrors `from` into the new directory `to`, `deps/` included and the build output
/// (`_build`, `.expert`, `.elixir_ls`) left out: files are hard links where the file system
/// allows (fast, no space, modification times kept), else copies whose modification time
/// is set to the source's; symlinks are recreated.
pub(crate) fn link_dir(from: &Path, to: &Path) -> Res<()> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name();
        if matches!(name.to_str(), Some("_build" | ".expert" | ".elixir_ls")) {
            continue;
        }
        let (src, dst) = (e.path(), to.join(&name));
        let ft = e.file_type().map_err(|e| e.to_string())?;
        let err = |err: std::io::Error| format!("{}: {err}", dst.display());
        if ft.is_dir() {
            link_dir(&src, &dst)?;
        } else if ft.is_symlink() {
            let target = std::fs::read_link(&src).map_err(err)?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &dst).map_err(err)?;
            #[cfg(not(unix))]
            {
                let _ = target;
                std::fs::copy(&src, &dst).map_err(err)?;
            }
        } else if std::fs::hard_link(&src, &dst).is_err() {
            std::fs::copy(&src, &dst).map_err(err)?;
            let mtime = e.metadata().and_then(|m| m.modified()).map_err(err)?;
            // The owner may set the times through a read-only handle on Unix (read-only
            // files such as git objects); Windows needs write-attributes access.
            #[cfg(unix)]
            let f = std::fs::File::open(&dst);
            #[cfg(not(unix))]
            let f = std::fs::File::options().write(true).open(&dst);
            f.and_then(|f| f.set_modified(mtime)).map_err(err)?;
        }
    }
    Ok(())
}

/// Makes `dir` a fresh git repository with everything committed once, then appends a line
/// to each of `modify`. The user's and system git configuration are ignored, the identity
/// and dates are fixed, so every machine builds the same repository.
fn git_init(dir: &Path, modify: &[String]) -> Res<()> {
    remove_dir(&dir.join(".git"))?;
    let git = |args: &[&str]| -> Res<()> {
        let out = Command::new("git")
            .current_dir(dir)
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "perf-e2e")
            .env("GIT_AUTHOR_EMAIL", "perf-e2e@example.invalid")
            .env("GIT_COMMITTER_NAME", "perf-e2e")
            .env("GIT_COMMITTER_EMAIL", "perf-e2e@example.invalid")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!(
                "git {} in {}: {}",
                args.join(" "),
                dir.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    };
    git(&["init", "-q", "-b", "main"])?;
    git(&["add", "-A"])?;
    git(&["commit", "-q", "-m", "fixture"])?;
    for rel in modify {
        let p = dir.join(rel);
        let mut text = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        text.extend_from_slice(b"# perf-e2e: uncommitted change\n");
        std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Removes `dir` if it exists.
fn remove_dir(dir: &Path) -> Res<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot remove {}: {e}", dir.display())),
    }
}

/// Options for `perf-e2e`.
pub struct E2eOpts {
    /// Only these scenarios (all when empty).
    pub scenarios: Vec<String>,
    /// Override measured runs.
    pub runs: Option<u32>,
    /// Where results go (default `perf/results`); `None` with `no_write`.
    pub out_dir: PathBuf,
    /// Don't write a result file.
    pub no_write: bool,
    /// Use this prebuilt binary for `ide-ui` scenarios instead of building.
    pub exe: Option<PathBuf>,
    /// Never start Xvfb.
    pub no_xvfb: bool,
    /// Renderer for GUI scenarios (Linux).
    pub gpu: Gpu,
    /// Mesa shader cache between runs.
    pub shader_cache: ShaderCache,
    /// Today, for waivers.
    pub today: Date,
    /// Scenarios from this file instead of `perf/e2e.toml`.
    pub scenarios_file: Option<PathBuf>,
}

/// Per-metric samples of a scenario (ms).
struct Samples {
    total: Vec<f64>,
    ide: Vec<f64>,
    toolchain: Vec<f64>,
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

/// Judges `r` against its budget, if it has one: records the check in `r`, adds a failure
/// unless it passes or a waiver covers it, and returns the table's budget cell and verdict.
fn judge(
    r: &mut MetricResult,
    budgets: &Budgets,
    waivers: &Waivers,
    os: Os,
    today: Date,
    failures: &mut Vec<String>,
) -> (String, String) {
    let Some(b) = budgets.lookup(&r.metric, &r.fixture, os) else {
        return ("–".to_owned(), "no budget".to_owned());
    };
    let value = b.value_of(&r.samples).unwrap_or(f64::NAN);
    let pass = value <= b.threshold;
    let overrun = (value / b.threshold - 1.0) * 100.0;
    let waived = !pass
        && waivers
            .for_budget(&r.metric, &r.fixture, os, overrun, today)
            .is_some();
    let verdict = match (pass, waived) {
        (true, _) => "ok".into(),
        (false, true) => "over (waived)".into(),
        (false, false) => {
            failures.push(format!(
                "{} [{}] on {os}: {value:.3} > {} {}",
                r.metric,
                r.fixture,
                b.threshold,
                b.unit.as_str()
            ));
            "**OVER BUDGET**".into()
        }
    };
    let cell = format!("{} {}", b.threshold, b.unit.as_str());
    r.budget = Some(BudgetCheck {
        threshold: b.threshold,
        value,
        pass,
        waived,
    });
    (cell, verdict)
}

/// `cargo xtask perf-e2e`.
pub fn run(opts: &E2eOpts) -> Res<()> {
    let root = util::root();
    let os = Os::current()?;
    let budgets = Budgets::load(&root.join("perf/budgets.toml"))?;
    let waivers = Waivers::load(&root)?;
    let all = match &opts.scenarios_file {
        Some(f) => load_file(f)?,
        None => load(&root)?,
    };
    let scenarios: Vec<Scenario> = all
        .into_iter()
        .filter(|s| opts.scenarios.is_empty() || opts.scenarios.contains(&s.name))
        .collect();
    if scenarios.is_empty() {
        return Err("perf-e2e: no matching scenario in perf/e2e.toml".into());
    }
    let have_elixir = elixir_on_path();
    let work = util::target_dir().join("perf/e2e");
    let mut xvfb: Option<Xvfb> = None;
    let mut floors: BTreeMap<String, f64> = BTreeMap::new();
    let mut results = Vec::new();
    let mut table = String::from(
        "| Scenario | Metric | p50 (ms) | p95 (ms) | IDE p50 | toolchain p50 | floor | ×floor | \
         Budget | |\n|---|---|---:|---:|---:|---:|---:|---:|---:|---|\n",
    );
    let mut notes: Vec<String> = Vec::new();
    let mut failures = Vec::new();
    // Suite counters, summed over every run (warm-ups too), and the runs they cover.
    let mut suite_counts = vec![0u64; SUITE_COUNTERS.len()];
    let mut suite_runs = 0u32;
    'scenarios: for s in &scenarios {
        println!("perf-e2e: {} ({})", s.name, s.description);
        // A fetched fixture that is not here skips its scenario (with a note), like a
        // metric that needs a toolchain: `cargo xtask fixtures fetch` is opt-in.
        let fixture_src = match &s.fixture_project {
            Some(name) => match crate::fixtures::fixture_paths::project(name) {
                Ok(p) => Some(p),
                Err(e) => {
                    notes.push(format!("{}: skipped ({e})", s.name));
                    continue 'scenarios;
                }
            },
            None => None,
        };
        let exe = match (&opts.exe, s.package.as_str()) {
            (Some(e), "ide-ui") => e.clone(),
            _ => {
                println!("perf-e2e: {} — building", s.name);
                build(&root, s)?
            }
        };
        let display = if s.gui && !opts.no_xvfb && needs_xvfb() {
            if xvfb.is_none() {
                xvfb = Some(Xvfb::start()?);
            }
            xvfb.as_ref().map(|x| x.display.clone())
        } else {
            None
        };
        let (gpu_vars, shader_cache) = if s.gui {
            gpu_env(opts.gpu, &work, display.is_some())?
        } else {
            (Vec::new(), PathBuf::new())
        };
        let mut renderer: Option<String> = None;

        // Metrics this machine can measure.
        let metrics: Vec<&MetricSpec> = s
            .metric
            .iter()
            .filter(|m| {
                if m.requires_toolchain && !have_elixir {
                    notes.push(format!(
                        "{} [{}]: skipped (no `elixir` on PATH)",
                        m.name, s.name
                    ));
                    false
                } else {
                    true
                }
            })
            .collect();
        let needed: Vec<String> = metrics.iter().flat_map(|m| m.to.names()).collect();
        let exit: Vec<String> = s
            .exit_after
            .names()
            .into_iter()
            .filter(|p| needed.contains(p) || !s.metric.iter().any(|m| m.to.names().contains(p)))
            .collect();
        let self_exiting = s.exit_after.names().is_empty();
        if (exit.is_empty() && !self_exiting) || metrics.is_empty() {
            notes.push(format!("{}: nothing to measure here", s.name));
            continue;
        }
        let exit_after = exit.join(",");

        // Project and state.
        let dir = work.join(&s.name);
        let project = if let Some(src) = &s.project {
            let p = dir.join("project");
            sync_dir(&root.join(src), &p)?;
            if s.git {
                git_init(&p, &s.git_modify)?;
            }
            Some(p)
        } else if let Some(src) = &fixture_src {
            let p = dir.join("project");
            remove_dir(&p)?;
            link_dir(src, &p)?;
            Some(p)
        } else if s.empty_project {
            let p = dir.join("project");
            remove_dir(&p)?;
            std::fs::create_dir_all(&p).map_err(|e| e.to_string())?;
            Some(p)
        } else {
            None
        };
        if s.state == State::Warm && project.is_some() {
            // Directory stamps within 2 s of a change are racy and never trusted: let the
            // copy age so the warm-up runs save trusted ones (ADR 0353).
            std::thread::sleep(RACY_WAIT);
        }
        let warm_data = dir.join("data");
        if s.state == State::Warm {
            remove_dir(&warm_data)?;
        }

        let runs = opts.runs.unwrap_or(s.runs);
        let mut samples: Vec<Samples> = metrics
            .iter()
            .map(|_| Samples {
                total: Vec::new(),
                ide: Vec::new(),
                toolchain: Vec::new(),
            })
            .collect();
        for i in 0..(s.warmup + runs) {
            let warmup = i < s.warmup;
            let data = match s.state {
                State::None => None,
                State::Warm => Some(warm_data.clone()),
                State::Cold => {
                    let d = dir.join(format!("data-{i}"));
                    remove_dir(&d)?;
                    if let Some(p) = &project {
                        remove_dir(&p.join("_build"))?;
                        remove_dir(&p.join(".expert"))?;
                    }
                    Some(d)
                }
            };
            let samples_file = dir.join(format!("run-{i}.samples.json"));
            let args = match (&s.prime_args, warmup) {
                (Some(a), true) => a.as_slice(),
                _ => s.args.as_slice(),
            };
            if s.gui && (opts.shader_cache == ShaderCache::Cold || i == 0) {
                // Cold: every run; warm: a fresh cache filled by the first (warm-up) run.
                remove_dir(&shader_cache)?;
            }
            let setup = RunSetup {
                args,
                project: project.as_deref(),
                data_dir: data.as_deref(),
                exit_after: &exit_after,
                display: display.as_deref(),
                gpu_env: &gpu_vars,
                samples: Some(&samples_file),
            };
            let trace = dir.join(format!("run-{i}.json"));
            let t0 = Instant::now();
            let ev = match run_once(&exe, s, &setup, &trace) {
                Ok(ev) => ev,
                Err(e) => {
                    // One broken scenario (no display, toolchain trouble) must not hide the
                    // others' results; the command still fails at the end.
                    println!("perf-e2e: {e}");
                    failures.push(e);
                    continue 'scenarios;
                }
            };
            if s.gui
                && cfg!(target_os = "linux")
                && trace.exists()
                && let Some(r) = read_renderer(&trace)?
            {
                if !opts.gpu.matches(&r) {
                    let e = format!(
                        "scenario {}: asked for --gpu {} but the app rendered with {r}",
                        s.name,
                        opts.gpu.as_str()
                    );
                    println!("perf-e2e: {e}");
                    failures.push(e);
                    continue 'scenarios;
                }
                renderer.get_or_insert(r);
            }
            let counts = if trace.exists() {
                count_events(&trace)?
            } else {
                BTreeMap::new()
            };
            suite_runs += 1;
            for (n, (_, _, event, allowed)) in suite_counts.iter_mut().zip(SUITE_COUNTERS) {
                *n += counted(counts.get(*event).copied().unwrap_or(0), *allowed);
            }
            println!(
                "perf-e2e: {} {} {}/{} done in {:.1} s",
                s.name,
                if warmup { "warm-up" } else { "run" },
                if warmup { i + 1 } else { i - s.warmup + 1 },
                if warmup { s.warmup } else { runs },
                t0.elapsed().as_secs_f64()
            );
            if warmup {
                continue;
            }
            let file: Option<Value> = if metrics.iter().any(|m| m.samples) {
                let text = std::fs::read_to_string(&samples_file).map_err(|e| {
                    format!(
                        "scenario {}: run {i}: no samples at {}: {e}",
                        s.name,
                        samples_file.display()
                    )
                })?;
                Some(serde_json::from_str(&text).map_err(|e| {
                    format!(
                        "scenario {}: run {i}: {}: {e}",
                        s.name,
                        samples_file.display()
                    )
                })?)
            } else {
                None
            };
            for (m, out) in metrics.iter().zip(samples.iter_mut()) {
                if let (true, Some(f)) = (m.samples, &file) {
                    let v = read_samples(f, &m.name)
                        .map_err(|e| format!("scenario {}: run {i}: {e}", s.name))?;
                    out.total.extend(v);
                    continue;
                }
                let v =
                    evaluate(m, &ev).map_err(|e| format!("scenario {}: run {i}: {e}", s.name))?;
                out.total.push(ms(v.total));
                out.ide.push(ms(v.ide));
                out.toolchain.push(ms(v.toolchain));
            }
            if let Some(d) = &data
                && s.state == State::Cold
            {
                let _ = std::fs::remove_dir_all(d);
            }
        }
        println!("perf-e2e: {} — {runs} runs", s.name);
        let mut out_metrics = Vec::new();
        for (m, xs) in metrics.iter().zip(samples) {
            let mut r = MetricResult::new(&m.name, &s.fixture, "ms", xs.total);
            if let Some(f) = m.floor.as_ref().and_then(|f| floors.get(f)) {
                r.floor = Some(*f);
                r.x_floor = Some(r.p50 / f);
            }
            floors.insert(m.name.clone(), r.p50);
            let (budget_cell, verdict) =
                judge(&mut r, &budgets, &waivers, os, opts.today, &mut failures);
            let split = m.split || !m.toolchain.is_empty();
            let (mut ide, mut tc) = if split {
                let ide = MetricResult::new(&format!("{}.ide", m.name), &s.fixture, "ms", xs.ide);
                let tc = MetricResult::new(
                    &format!("{}.toolchain", m.name),
                    &s.fixture,
                    "ms",
                    xs.toolchain,
                );
                (Some(ide), Some(tc))
            } else {
                (None, None)
            };
            // A budget on a split part (`s2f.test.ide`, ADR 0256) is judged like any other
            // and gets its own row (ADR 0275).
            let mut part_rows = String::new();
            for x in ide.iter_mut().chain(tc.iter_mut()) {
                if budgets.lookup(&x.metric, &x.fixture, os).is_none() {
                    continue;
                }
                let (cell, verdict) = judge(x, &budgets, &waivers, os, opts.today, &mut failures);
                let _ = writeln!(
                    part_rows,
                    "| {} | `{}` | {:.1} | {:.1} | – | – | – | – | {cell} | {verdict} |",
                    s.name, x.metric, x.p50, x.p95,
                );
            }
            let cell =
                |x: Option<f64>, d: usize| x.map_or("–".to_owned(), |v| format!("{v:.d$}"));
            let _ = writeln!(
                table,
                "| {} | `{}` | {:.1} | {:.1} | {} | {} | {} | {} | {budget_cell} | {verdict} |",
                s.name,
                r.metric,
                r.p50,
                r.p95,
                cell(ide.as_ref().map(|x| x.p50), 1),
                cell(tc.as_ref().map(|x| x.p50), 1),
                cell(r.floor, 1),
                cell(r.x_floor, 2),
            );
            table.push_str(&part_rows);
            out_metrics.push(r);
            out_metrics.extend(ide);
            out_metrics.extend(tc);
        }
        if let Some(r) = &renderer {
            notes.push(format!("{}: rendered with {r}", s.name));
        }
        results.push(ScenarioResult {
            name: s.name.clone(),
            runs,
            state: (s.state != State::None).then(|| s.state.as_str().to_owned()),
            renderer,
            metrics: out_metrics,
        });
    }
    drop(xvfb);
    if suite_runs > 0 {
        let mut metrics = Vec::new();
        for ((metric, fixture, event, _), n) in SUITE_COUNTERS.iter().zip(&suite_counts) {
            let mut r = MetricResult::new(metric, fixture, "count", vec![*n as f64]);
            let mut verdict = "no budget".to_owned();
            let mut budget_cell = "–".to_owned();
            if let Some(b) = budgets.lookup(metric, fixture, os) {
                let value = *n as f64;
                let pass = value <= b.threshold;
                verdict = if pass {
                    "ok".into()
                } else {
                    failures.push(format!(
                        "{metric} [{fixture}] on {os}: {n} counted `{event}` events in {suite_runs} runs > {}",
                        b.threshold
                    ));
                    "**OVER BUDGET**".into()
                };
                budget_cell = format!("{} {}", b.threshold, b.unit.as_str());
                r.budget = Some(BudgetCheck {
                    threshold: b.threshold,
                    value,
                    pass,
                    waived: false,
                });
            }
            let _ = writeln!(
                table,
                "| suite ({suite_runs} runs) | `{metric}` | {n} | {n} | – | – | – | – | {budget_cell} | {verdict} |"
            );
            metrics.push(r);
        }
        results.push(ScenarioResult {
            name: "suite".into(),
            runs: suite_runs,
            state: None,
            renderer: None,
            metrics,
        });
    }
    // A source tarball (or a container without the repository's git directory) has no
    // commit; the result is still useful, labelled `unknown`.
    let commit = match output(git(&root).args(["rev-parse", "HEAD"])) {
        Ok(c) => c.trim().to_owned(),
        Err(e) => {
            println!("note: no git commit ({e}); recording commit = unknown");
            "unknown".to_owned()
        }
    };
    let file = ResultFile {
        schema: SCHEMA,
        os,
        date: util::utc_stamp(util::unix_now_secs()),
        commit,
        dirty: util::is_dirty(&root),
        machine: Machine {
            renderer: Some(renderer_label(opts.gpu, opts.shader_cache)),
            ..machine()
        },
        scenarios: results,
    };
    for n in &notes {
        let _ = writeln!(table, "\n- {n}");
    }
    print!("\n{table}\n");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(summary) {
            let _ = writeln!(f, "### End-to-end ({os})\n\n{table}");
        }
    }
    if !opts.no_write && !file.scenarios.is_empty() {
        let dir = opts.out_dir.join(os.as_str());
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(file.file_name());
        let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        std::fs::write(&path, json + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
        println!("perf-e2e: wrote {}", path.display());
        if file.dirty {
            println!("note: the tree has uncommitted changes; the result records dirty = true");
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "failed (over budget or run errors):\n  {}",
            failures.join("\n  ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_repository_scenarios_load() {
        let s = load(&crate::util::root()).unwrap();
        assert!(!s.is_empty());
        // Every phase a scenario names exists (names are ide-perf's Phase::name()).
        let phase_rs =
            std::fs::read_to_string(crate::util::root().join("crates/ide-perf/src/phase.rs"))
                .unwrap();
        let known = |p: &str| p == "launch" || phase_rs.contains(&format!("=> \"{p}\""));
        for sc in &s {
            for p in sc.exit_after.names() {
                assert!(known(&p), "{}: unknown phase {p}", sc.name);
            }
            for m in sc.metric.iter().filter(|m| !m.samples) {
                let mut names = vec![m.from.clone()];
                names.extend(m.to.names());
                names.extend(m.toolchain.iter().flatten().cloned());
                for p in names {
                    assert!(known(&p), "{} / {}: unknown phase {p}", sc.name, m.name);
                }
            }
        }
    }

    fn scenarios(text: &str) -> Res<Vec<Scenario>> {
        let dir = std::env::temp_dir().join(format!("xtask-e2e-load-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("{:x}.toml", text.len()));
        std::fs::write(&p, text).unwrap();
        let r = load_file(&p);
        let _ = std::fs::remove_file(&p);
        r
    }

    const SAMPLES_SCENARIO: &str = "[[scenario]]\nname = \"fw\"\npackage = \"ide-index\"\n\
        example = \"framework_report\"\nfixture = \"phoenix-with-deps\"\nruns = 2\n\
        timeout_s = 60\nsamples_env = \"IRIDIS_PERF_SAMPLES\"\n\
        [[scenario.metric]]\nname = \"framework.build\"\nsamples = true\n";

    #[test]
    fn samples_metrics_need_no_trace_and_a_samples_file() {
        let s = scenarios(SAMPLES_SCENARIO).unwrap();
        assert!(s[0].exit_after.names().is_empty());
        assert!(s[0].metric[0].samples);
        // A samples metric with a span, or without `samples_env`, is refused.
        let with_span = SAMPLES_SCENARIO.replace(
            "samples = true",
            "samples = true\nfrom = \"launch\"\nto = \"ui.first_frame\"",
        );
        assert!(scenarios(&with_span).unwrap_err().contains("samples"));
        let no_env = SAMPLES_SCENARIO.replace("samples_env = \"IRIDIS_PERF_SAMPLES\"\n", "");
        assert!(scenarios(&no_env).unwrap_err().contains("samples_env"));
        // A trace metric needs `from`, `to` and an exit phase.
        let trace = SAMPLES_SCENARIO.replace("samples = true", "from = \"launch\"");
        assert!(scenarios(&trace).unwrap_err().contains("`from` and `to`"));
        let no_exit = SAMPLES_SCENARIO.replace(
            "samples = true",
            "from = \"launch\"\nto = \"ui.first_frame\"",
        );
        assert!(scenarios(&no_exit).unwrap_err().contains("exit_after"));
    }

    #[test]
    fn reads_samples_as_a_number_or_a_list() {
        let v: Value = serde_json::from_str(
            r#"{"metrics":{"a":1.5,"b":[1,2.5,3],"c":"x","d":[1,"y"]},"other":7}"#,
        )
        .unwrap();
        assert_eq!(read_samples(&v, "a").unwrap(), vec![1.5]);
        assert_eq!(read_samples(&v, "b").unwrap(), vec![1.0, 2.5, 3.0]);
        assert!(read_samples(&v, "c").is_err());
        assert!(read_samples(&v, "d").is_err());
        assert!(
            read_samples(&v, "missing")
                .unwrap_err()
                .contains("metrics.missing")
        );
    }

    #[test]
    fn env_values_expand_the_project_and_the_root() {
        let root = crate::util::root();
        assert_eq!(
            expand("{root}/x:{project}/y", Some(Path::new("/p"))),
            format!("{}/x:/p/y", root.display())
        );
        assert_eq!(expand("plain", None), "plain");
    }

    #[test]
    fn fixture_projects_are_mirrored_with_deps_and_times() {
        let t = std::env::temp_dir().join(format!("xtask-link-dir-{}", std::process::id()));
        let (src, dst) = (t.join("src"), t.join("dst"));
        let _ = std::fs::remove_dir_all(&t);
        for d in ["deps/jason/lib", "lib", "_build/dev", ".expert"] {
            std::fs::create_dir_all(src.join(d)).unwrap();
        }
        for f in [
            "deps/jason/lib/jason.ex",
            "lib/a.ex",
            "_build/dev/x",
            "mix.lock",
        ] {
            std::fs::write(src.join(f), f).unwrap();
        }
        let old = SystemTime::now() - Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(src.join("lib/a.ex"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        link_dir(&src, &dst).unwrap();
        assert_eq!(
            std::fs::read_to_string(dst.join("deps/jason/lib/jason.ex")).unwrap(),
            "deps/jason/lib/jason.ex"
        );
        assert!(dst.join("mix.lock").is_file());
        assert!(!dst.join("_build").exists() && !dst.join(".expert").exists());
        let m = std::fs::metadata(dst.join("lib/a.ex")).unwrap();
        assert_eq!(m.modified().unwrap(), old);
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn split_parts_are_judged_against_their_budgets() {
        let b = Budgets::parse(
            "[[budget]]\nmetric = \"s2f.test.ide\"\nfixture = \"library\"\npercentile = 95\n\
             unit = \"ms\"\nthreshold = 200.0\n",
        )
        .unwrap();
        let w = Waivers::parse("").unwrap();
        let today = Date::parse("2026-12-18").unwrap();
        let os = Os::current().unwrap();
        let mut failures = Vec::new();
        let mut ok = MetricResult::new("s2f.test.ide", "library", "ms", vec![150.0, 180.0]);
        let (cell, verdict) = judge(&mut ok, &b, &w, os, today, &mut failures);
        assert_eq!((cell.as_str(), verdict.as_str()), ("200 ms", "ok"));
        assert!(ok.budget.as_ref().is_some_and(|c| c.pass));
        let mut over = MetricResult::new("s2f.test.ide", "library", "ms", vec![150.0, 250.0]);
        let (_, verdict) = judge(&mut over, &b, &w, os, today, &mut failures);
        assert_eq!(verdict, "**OVER BUDGET**");
        assert_eq!(failures.len(), 1);
        let mut none = MetricResult::new("s2f.test.toolchain", "library", "ms", vec![900.0]);
        assert_eq!(
            judge(&mut none, &b, &w, os, today, &mut failures).1,
            "no budget"
        );
        assert!(none.budget.is_none());
    }

    #[test]
    fn reads_a_trace() {
        let dir = std::env::temp_dir().join(format!("xtask-trace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.json");
        std::fs::write(
            &p,
            r#"{"otherData":{"format":"iridis-trace","zero":"launch"},"traceEvents":[
              {"name":"process_name","ph":"M","args":{"name":"x"}},
              {"name":"launch","ph":"i","args":{"ts_ns":0}},
              {"name":"process.start","ph":"i","args":{"ts_ns":1500000}},
              {"name":"process.start","ph":"i","args":{"ts_ns":9}},
              {"name":"toolchain.resolve","ph":"X","args":{"ts_ns":5,"dur_ns":9}}]}"#,
        )
        .unwrap();
        let ev = read_trace(&p).unwrap();
        assert_eq!(ev.get("launch"), Some(&0));
        assert_eq!(ev.get("process.start"), Some(&1_500_000));
        assert!(!ev.contains_key("toolchain.resolve"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_the_renderer_and_checks_it_against_the_request() {
        let dir = std::env::temp_dir().join(format!("xtask-renderer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.json");
        let gpu = "Intel(R) UHD Graphics (TGL GT1); Intel open-source Mesa driver; Mesa 25.2.8";
        std::fs::write(
            &p,
            format!(
                r#"{{"otherData":{{"format":"iridis-trace","renderer":"{gpu}"}},"traceEvents":[]}}"#
            ),
        )
        .unwrap();
        assert_eq!(read_renderer(&p).unwrap().as_deref(), Some(gpu));
        std::fs::write(
            &p,
            r#"{"otherData":{"format":"iridis-trace"},"traceEvents":[]}"#,
        )
        .unwrap();
        assert_eq!(read_renderer(&p).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();

        let soft = "llvmpipe (LLVM 20.1.2, 256 bits); llvmpipe; Mesa 25.2.8 (software)";
        assert!(Gpu::Intel.matches(gpu) && !Gpu::Intel.matches(soft));
        assert!(Gpu::Software.matches(soft) && !Gpu::Software.matches(gpu));
        assert!(Gpu::System.matches(gpu) && Gpu::System.matches(soft));
        assert_eq!(Gpu::parse("intel").unwrap(), Gpu::Intel);
        assert!(Gpu::parse("nvidia").is_err());
        assert_eq!(ShaderCache::parse("cold").unwrap(), ShaderCache::Cold);
        if cfg!(target_os = "linux") {
            assert!(renderer_label(Gpu::Software, ShaderCache::Warm).starts_with("software"));
        }
    }

    #[test]
    fn counts_events_for_suite_counters() {
        let dir = std::env::temp_dir().join(format!("xtask-count-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.json");
        std::fs::write(
            &p,
            r#"{"otherData":{"format":"iridis-trace","zero":"launch"},"traceEvents":[
              {"name":"job.compile_redundant","ph":"i","args":{"ts_ns":5}},
              {"name":"job.spawned","ph":"i","args":{"ts_ns":6}},
              {"name":"job.compile_redundant","ph":"i","args":{"ts_ns":9}},
              {"name":"toolchain.resolve","ph":"X","args":{"ts_ns":5,"dur_ns":9}}]}"#,
        )
        .unwrap();
        let c = count_events(&p).unwrap();
        assert_eq!(c.get("job.compile_redundant"), Some(&2));
        assert_eq!(c.get("job.spawned"), Some(&1));
        assert!(!c.contains_key("toolchain.resolve"));
        // Every counted event is a phase ide-perf can mark.
        let phase_rs =
            std::fs::read_to_string(crate::util::root().join("crates/ide-perf/src/phase.rs"))
                .unwrap();
        for (_, _, event, _) in SUITE_COUNTERS {
            assert!(phase_rs.contains(&format!("=> \"{event}\"")), "{event}");
        }
        // vm.restart: the first VM start of a run is the scenario's own.
        assert_eq!(counted(0, 1), 0);
        assert_eq!(counted(1, 1), 0);
        assert_eq!(counted(3, 1), 2);
        assert_eq!(counted(2, 0), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn git_init_commits_once_then_modifies() {
        if Command::new("git").arg("--version").output().is_err() {
            eprintln!("no git on PATH: skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("xtask-git-{}", std::process::id()));
        remove_dir(&dir).unwrap();
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        std::fs::write(dir.join("lib/a.ex"), "a\n").unwrap();
        std::fs::write(dir.join("lib/b.ex"), "b\n").unwrap();
        // Twice: the second run starts over from the files, not from the old repository.
        for _ in 0..2 {
            std::fs::write(dir.join("lib/a.ex"), "a\n").unwrap();
            git_init(&dir, &["lib/a.ex".to_owned()]).unwrap();
        }
        let out = Command::new("git")
            .current_dir(&dir)
            .args(["status", "--porcelain"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), " M lib/a.ex\n");
        let log = Command::new("git")
            .current_dir(&dir)
            .args(["rev-list", "--count", "HEAD"])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "1");
        remove_dir(&dir).unwrap();
    }

    #[test]
    fn union_merges_and_clips() {
        assert_eq!(union_within(&mut [], 0, 10), 0);
        assert_eq!(union_within(&mut [(2, 4), (3, 6), (8, 20)], 0, 10), 4 + 2);
        assert_eq!(union_within(&mut [(0, 5)], 2, 4), 2);
        assert_eq!(union_within(&mut [(5, 9), (1, 2)], 3, 100), 4);
    }

    #[test]
    fn splits_a_stage_into_ide_and_toolchain_time() {
        let ev: BTreeMap<String, u64> = [
            ("launch", 0),
            ("toolchain.resolve.start", 10),
            ("toolchain.resolve.end", 160),
            ("lsp.expert_spawned", 170),
            ("lsp.expert_ready", 2170),
            ("editor.file_visible", 100),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        let m = MetricSpec {
            name: "ttw.s3.cold".into(),
            from: "launch".into(),
            to: OneOrMany::One("lsp.expert_ready".into()),
            samples: false,
            split: true,
            toolchain: vec![
                [
                    "toolchain.resolve.start".into(),
                    "toolchain.resolve.end".into(),
                ],
                ["lsp.expert_spawned".into(), "lsp.expert_ready".into()],
            ],
            requires_toolchain: true,
            floor: None,
        };
        let v = evaluate(&m, &ev).unwrap();
        assert_eq!(
            v,
            Split {
                total: 2170,
                ide: 20,
                toolchain: 2150
            }
        );
        // `to` as a list: the latest; no spans: all IDE.
        let m = MetricSpec {
            name: "floor".into(),
            from: "launch".into(),
            to: OneOrMany::Many(vec![
                "editor.file_visible".into(),
                "toolchain.resolve.end".into(),
            ]),
            samples: false,
            split: true,
            toolchain: vec![],
            requires_toolchain: false,
            floor: None,
        };
        assert_eq!(
            evaluate(&m, &ev).unwrap(),
            Split {
                total: 160,
                ide: 160,
                toolchain: 0
            }
        );
        let mut bad = m.clone();
        bad.to = OneOrMany::One("nope".into());
        assert!(evaluate(&bad, &ev).unwrap_err().contains("nope"));
    }
}
