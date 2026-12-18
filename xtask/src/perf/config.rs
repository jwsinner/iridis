//! `perf/bench.toml`: gate thresholds and harness settings.

use std::path::Path;

use serde::Deserialize;

use super::ratchet;
use crate::util::Res;

/// The whole file.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchConfig {
    /// Instruction-count gate.
    pub instr: InstrConfig,
    /// Wall-clock gate.
    pub wall: WallConfig,
    /// Budget ratchet.
    #[serde(default)]
    pub ratchet: ratchet::Params,
}

/// `[instr]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstrConfig {
    /// Fail above this regression, percent.
    pub max_regression_pct: f64,
    /// Image used when Valgrind is not installed on the host.
    pub docker_image: String,
    /// Benchmarks that must equal another benchmark's count.
    #[serde(default)]
    pub zero_cost: Vec<ZeroCost>,
}

/// `[[instr.zero_cost]]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZeroCost {
    /// Benchmark id.
    pub bench: String,
    /// Benchmark id it must equal.
    pub same_as: String,
    /// Why.
    pub reason: String,
}

/// `[wall]`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallConfig {
    /// Fail above this (significant) regression, percent.
    pub max_regression_pct: f64,
    /// Confidence level of criterion's intervals.
    pub confidence_level: f64,
    /// Criterion samples per benchmark.
    pub sample_size: u32,
    /// Warm-up seconds.
    pub warm_up_time_s: u32,
    /// Measurement seconds.
    pub measurement_time_s: u32,
}

impl BenchConfig {
    /// Loads `perf/bench.toml` under `root`.
    pub fn load(root: &Path) -> Res<BenchConfig> {
        let path = root.join("perf/bench.toml");
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        toml::from_str(&text).map_err(|e| format!("perf/bench.toml: {e}"))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_repository_config_loads() {
        let c = super::BenchConfig::load(&crate::util::root()).unwrap();
        assert!(c.instr.max_regression_pct > 0.0);
        assert_eq!(c.ratchet, super::ratchet::Params::default());
    }
}
