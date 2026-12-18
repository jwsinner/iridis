//! `cargo xtask perf-e2e` (Tier 3): runs the scenarios in `perf/e2e.toml`, reads the traces
//! the app writes (`ide-perf` phase markers), checks budgets and writes
//! `perf/results/<os>/<date>-<commit>.json`.
//!
//! ```toml
//! [[scenario]]
//! name = "trace-demo"
//! package = "ide-perf"
//! example = "trace_demo"          # or: bin = "iridis"
//! features = ["trace"]            # cargo features of `package`
//! args = []                       # passed to the app
//! fixture = "none"                # fixture name used for budget lookups
//! runs = 10                       # measured runs
//! warmup = 1                      # unmeasured runs first (page cache, dyld, Defender)
//! timeout_s = 60
//! exit_after = "run.first_runnable"   # IRIDIS_TRACE_EXIT_AFTER: the app quits there
//!
//! [[scenario.metric]]
//! name = "harness.trace_demo.ttw_s1"
//! from = "launch"                 # "launch" (spawn time) or a phase name
//! to = "editor.file_visible"
//! ```

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
    /// Arguments for the app.
    #[serde(default)]
    pub args: Vec<String>,
    /// Fixture for budget lookups.
    pub fixture: String,
    /// Measured runs.
    pub runs: u32,
    /// Unmeasured warm-up runs.
    #[serde(default)]
    pub warmup: u32,
    /// Per-run timeout.
    pub timeout_s: u64,
    /// Phase after which the app writes its trace and exits.
    pub exit_after: String,
    /// Metrics computed from each trace.
    pub metric: Vec<MetricSpec>,
}

/// A duration between two trace events.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MetricSpec {
    /// Metric name (budget key).
    pub name: String,
    /// Start event: `launch` or a phase name.
    pub from: String,
    /// End event: a phase name.
    pub to: String,
}

/// Loads `perf/e2e.toml`.
pub fn load(root: &Path) -> Res<Vec<Scenario>> {
    let p = root.join("perf/e2e.toml");
    let text =
        std::fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
    let f: E2eFile = toml::from_str(&text).map_err(|e| format!("perf/e2e.toml: {e}"))?;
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

fn unix_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn run_once(exe: &Path, s: &Scenario, trace: &Path) -> Res<BTreeMap<String, u64>> {
    let _ = std::fs::remove_file(trace);
    let mut c = Command::new(exe);
    c.args(&s.args)
        .env("IRIDIS_TRACE", trace)
        .env("IRIDIS_TRACE_EXIT_AFTER", &s.exit_after)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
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
                s.name, s.timeout_s, s.exit_after
            ));
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    if !status.success() {
        return Err(format!("scenario {}: app exited with {status}", s.name));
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
    }
}

/// Options for `perf-e2e`.
pub struct E2eOpts {
    /// Only this scenario.
    pub scenario: Option<String>,
    /// Override measured runs.
    pub runs: Option<u32>,
    /// Where results go (default `perf/results`); `None` with `no_write`.
    pub out_dir: PathBuf,
    /// Don't write a result file.
    pub no_write: bool,
    /// Today, for waivers.
    pub today: Date,
}

/// `cargo xtask perf-e2e`.
pub fn run(opts: &E2eOpts) -> Res<()> {
    let root = util::root();
    let os = Os::current()?;
    let budgets = Budgets::load(&root.join("perf/budgets.toml"))?;
    let waivers = Waivers::load(&root)?;
    let scenarios: Vec<Scenario> = load(&root)?
        .into_iter()
        .filter(|s| opts.scenario.as_ref().is_none_or(|n| n == &s.name))
        .collect();
    if scenarios.is_empty() {
        return Err("perf-e2e: no matching scenario in perf/e2e.toml".into());
    }
    let work = util::target_dir().join("perf/e2e");
    let mut results = Vec::new();
    let mut table = String::from(
        "| Scenario | Metric | Fixture | p50 (ms) | p95 (ms) | Budget | |\n|---|---|---|---:|---:|---:|---|\n",
    );
    let mut failures = Vec::new();
    for s in &scenarios {
        println!("perf-e2e: {} ({}) — building", s.name, s.description);
        let exe = build(&root, s)?;
        let runs = opts.runs.unwrap_or(s.runs);
        let mut samples: Vec<Vec<f64>> = vec![Vec::new(); s.metric.len()];
        for i in 0..(s.warmup + runs) {
            let trace = work.join(&s.name).join(format!("run-{i}.json"));
            let ev = run_once(&exe, s, &trace)?;
            if i < s.warmup {
                continue;
            }
            for (m, out) in s.metric.iter().zip(samples.iter_mut()) {
                let t = |name: &str| {
                    ev.get(name).copied().ok_or_else(|| {
                        format!(
                            "scenario {}: run {i}: trace has no `{name}` event (needed by {})",
                            s.name, m.name
                        )
                    })
                };
                let (from, to) = (t(&m.from)?, t(&m.to)?);
                out.push(to.saturating_sub(from) as f64 / 1e6);
            }
        }
        println!("perf-e2e: {} — {runs} runs", s.name);
        let mut metrics = Vec::new();
        for (m, xs) in s.metric.iter().zip(samples) {
            let mut r = MetricResult::new(&m.name, &s.fixture, "ms", xs);
            let mut verdict = "no budget".to_owned();
            let mut budget_cell = "–".to_owned();
            if let Some(b) = budgets.lookup(&m.name, &s.fixture, os) {
                let value = b.value_of(&r.samples).unwrap_or(f64::NAN);
                let pass = value <= b.threshold;
                let overrun = (value / b.threshold - 1.0) * 100.0;
                let waived = !pass
                    && waivers
                        .for_budget(&m.name, &s.fixture, os, overrun, opts.today)
                        .is_some();
                verdict = match (pass, waived) {
                    (true, _) => "ok".into(),
                    (false, true) => "over (waived)".into(),
                    (false, false) => {
                        failures.push(format!(
                            "{} [{}] on {os}: {value:.3} > {} {}",
                            m.name,
                            s.fixture,
                            b.threshold,
                            b.unit.as_str()
                        ));
                        "**OVER BUDGET**".into()
                    }
                };
                budget_cell = format!("{} {}", b.threshold, b.unit.as_str());
                r.budget = Some(BudgetCheck {
                    threshold: b.threshold,
                    value,
                    pass,
                    waived,
                });
            }
            let _ = writeln!(
                table,
                "| {} | `{}` | {} | {:.3} | {:.3} | {budget_cell} | {verdict} |",
                s.name, r.metric, r.fixture, r.p50, r.p95
            );
            metrics.push(r);
        }
        results.push(ScenarioResult {
            name: s.name.clone(),
            runs,
            metrics,
        });
    }
    let commit = output(git(&root).args(["rev-parse", "HEAD"]))?
        .trim()
        .to_owned();
    let file = ResultFile {
        schema: SCHEMA,
        os,
        date: util::utc_stamp(util::unix_now_secs()),
        commit,
        dirty: util::is_dirty(&root),
        machine: machine(),
        scenarios: results,
    };
    print!("\n{table}\n");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(summary) {
            let _ = writeln!(f, "### End-to-end ({os})\n\n{table}");
        }
    }
    if !opts.no_write {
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
        Err(format!("over budget:\n  {}", failures.join("\n  ")))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_repository_scenarios_load() {
        let s = super::load(&crate::util::root()).unwrap();
        assert!(!s.is_empty());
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
              {"name":"process.start","ph":"i","args":{"ts_ns":9}}]}"#,
        )
        .unwrap();
        let ev = super::read_trace(&p).unwrap();
        assert_eq!(ev.get("launch"), Some(&0));
        assert_eq!(ev.get("process.start"), Some(&1_500_000));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
