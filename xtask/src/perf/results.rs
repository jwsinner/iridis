//! End-to-end result files: `perf/results/<os>/<YYYY-MM-DDTHHMMSSZ>-<commit>.json`.
//!
//! ```json
//! {
//!   "schema": 1,
//!   "os": "linux",
//!   "date": "2026-12-18T061500Z",
//!   "commit": "0123abcd…",
//!   "dirty": false,
//!   "machine": { "label": "founder-linux", "cpu": "…", "logical_cpus": 16,
//!                "renderer": "software (Mesa lavapipe), shader cache warm" },  // optional
//!   "scenarios": [
//!     { "name": "trace-demo", "runs": 10,           // "state": "cold" | "warm" for ttw-*
//!       "metrics": [
//!         { "metric": "harness.trace_demo.ttw_s1", "fixture": "none", "unit": "ms",
//!           "samples": [4.1, 4.0, …], "p50": 4.05, "p95": 4.3, "min": 4.0, "max": 4.3,
//!           "budget": { "threshold": 1000.0, "value": 4.3, "pass": true, "waived": false },
//!           "floor": 3.2, "x_floor": 1.27 } ] } ]           // floor/x_floor: optional
//! }
//! ```
//!
//! `samples` are authoritative; the other numbers are summaries for reading. Time-to-work
//! metrics come in threes: `ttw.s1.cold` (the stage), `ttw.s1.cold.ide` (IDE overhead) and
//! `ttw.s1.cold.toolchain` (toolchain time), sample by sample `total = ide + toolchain`. File names sort
//! chronologically, which is the order the ratchet reads them in.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::util::{Os, Res};

/// Current result file schema.
pub const SCHEMA: u32 = 1;

/// One result file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResultFile {
    /// Schema version, [`SCHEMA`].
    pub schema: u32,
    /// OS the run was on.
    pub os: Os,
    /// UTC timestamp, `YYYY-MM-DDTHHMMSSZ`.
    pub date: String,
    /// Commit measured.
    pub commit: String,
    /// Whether the working tree had uncommitted changes.
    pub dirty: bool,
    /// Machine description.
    pub machine: Machine,
    /// Per-scenario results.
    pub scenarios: Vec<ScenarioResult>,
}

/// The machine a result was measured on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    /// `IRIDIS_PERF_MACHINE`, e.g. `founder-linux` (perf/machines.md).
    pub label: String,
    /// CPU model, if known.
    pub cpu: String,
    /// Logical CPUs available to the process.
    pub logical_cpus: u32,
    /// What GUI scenarios rendered with, as requested (`perf-e2e --gpu`, ADR 0331), e.g.
    /// `software (Mesa lavapipe), shader cache warm`. Absent in files before P-05.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
}

/// Results of one scenario.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScenarioResult {
    /// Scenario name from perf/e2e.toml.
    pub name: String,
    /// Measured runs (warm-up runs excluded).
    pub runs: u32,
    /// `cold` or `warm` for time-to-work scenarios (absent otherwise).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The adapter the app reported drawing with (GUI scenarios, ADR 0331), e.g.
    /// `Intel(R) UHD Graphics (TGL GT1); Intel open-source Mesa driver; Mesa 25.2.8`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renderer: Option<String>,
    /// Metrics.
    pub metrics: Vec<MetricResult>,
}

/// One metric across a scenario's runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MetricResult {
    /// Metric name.
    pub metric: String,
    /// Fixture name.
    pub fixture: String,
    /// Unit of the samples (`ms` for traced durations).
    pub unit: String,
    /// One value per run.
    pub samples: Vec<f64>,
    /// Median.
    pub p50: f64,
    /// 95th percentile (nearest rank).
    pub p95: f64,
    /// Smallest sample.
    pub min: f64,
    /// Largest sample.
    pub max: f64,
    /// Budget comparison, if a budget applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetCheck>,
    /// Speed-of-light floor (p50 of the floor scenario's metric, same unit), if measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor: Option<f64>,
    /// `p50 / floor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x_floor: Option<f64>,
}

/// How a metric compared with its budget.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BudgetCheck {
    /// Threshold applied.
    pub threshold: f64,
    /// Value judged (budget percentile, or the worst sample).
    pub value: f64,
    /// `value <= threshold`.
    pub pass: bool,
    /// Failed, but covered by an active waiver.
    pub waived: bool,
}

impl MetricResult {
    /// Builds a metric with summaries from `samples` (must not be empty).
    pub fn new(metric: &str, fixture: &str, unit: &str, samples: Vec<f64>) -> MetricResult {
        use crate::util::percentile;
        MetricResult {
            metric: metric.to_owned(),
            fixture: fixture.to_owned(),
            unit: unit.to_owned(),
            p50: percentile(&samples, 50).unwrap_or(f64::NAN),
            p95: percentile(&samples, 95).unwrap_or(f64::NAN),
            min: samples.iter().copied().fold(f64::INFINITY, f64::min),
            max: samples.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            samples,
            budget: None,
            floor: None,
            x_floor: None,
        }
    }
}

/// Result files for `os` under `dir` (`perf/results`), oldest first.
pub fn load_os(dir: &Path, os: Os) -> Res<Vec<(PathBuf, ResultFile)>> {
    let d = dir.join(os.as_str());
    let Ok(rd) = std::fs::read_dir(&d) else {
        return Ok(Vec::new());
    };
    let mut paths: Vec<PathBuf> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for p in paths {
        let text =
            std::fs::read_to_string(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        let r: ResultFile =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
        if r.schema != SCHEMA {
            return Err(format!(
                "{}: schema {} (expected {SCHEMA})",
                p.display(),
                r.schema
            ));
        }
        if r.os != os {
            return Err(format!(
                "{}: os is {} but the file is under {os}/",
                p.display(),
                r.os
            ));
        }
        out.push((p, r));
    }
    Ok(out)
}

impl ResultFile {
    /// Samples for `metric` on `fixture`, from any scenario.
    pub fn samples(&self, metric: &str, fixture: &str) -> Option<&[f64]> {
        self.scenarios
            .iter()
            .flat_map(|s| &s.metrics)
            .find(|m| m.metric == metric && m.fixture == fixture)
            .map(|m| m.samples.as_slice())
    }

    /// File name: `<date>-<short commit>.json`.
    pub fn file_name(&self) -> String {
        let short: String = self.commit.chars().take(10).collect();
        format!("{}-{short}.json", self.date)
    }
}
