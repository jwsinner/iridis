//! `perf/budgets.toml`: schema, typed loader and validation (`cargo xtask perf
//! check-budgets`).
//!
//! ```toml
//! [[budget]]
//! metric = "edit.open"          # dotted metric name (tickets.md §3.2)
//! fixture = "large-file-10k"    # fixture the metric is measured on
//! percentile = 95               # optional: percentile of the run's samples; absent = every
//!                               #   sample (the worst) must meet the threshold
//! os = "windows"                # optional: linux | macos | windows; absent = all OSes
//! unit = "ms"                   # ms | frames | MiB | count | x-floor | x-ripgrep
//! threshold = 16.0              # pass when value <= threshold (lower is better)
//! floor = 4.0                   # optional: speed-of-light floor, same unit (§3.3)
//! note = "..."                  # optional
//! ```
//!
//! An OS-specific entry overrides the all-OS entry with the same metric, fixture and
//! percentile on that OS.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::util::{Os, Res};

/// Units a budget can be expressed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    /// Milliseconds.
    #[serde(rename = "ms")]
    Ms,
    /// Display frames at the display's refresh rate.
    #[serde(rename = "frames")]
    Frames,
    /// Mebibytes.
    #[serde(rename = "MiB")]
    MiB,
    /// A plain count.
    #[serde(rename = "count")]
    Count,
    /// Multiple of the computed speed-of-light floor.
    #[serde(rename = "x-floor")]
    XFloor,
    /// Multiple of ripgrep's time on the same corpus.
    #[serde(rename = "x-ripgrep")]
    XRipgrep,
}

impl Unit {
    /// The spelling used in TOML and JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Ms => "ms",
            Unit::Frames => "frames",
            Unit::MiB => "MiB",
            Unit::Count => "count",
            Unit::XFloor => "x-floor",
            Unit::XRipgrep => "x-ripgrep",
        }
    }
}

/// One budget entry.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Budget {
    /// Dotted metric name, e.g. `ttw.s1`.
    pub metric: String,
    /// Fixture name.
    pub fixture: String,
    /// Percentile of the samples compared with the threshold; `None` = the worst sample.
    #[serde(default)]
    pub percentile: Option<u8>,
    /// OS the entry is for; `None` = all.
    #[serde(default)]
    pub os: Option<Os>,
    /// Unit of `threshold` and `floor`.
    pub unit: Unit,
    /// Pass when the value is at most this.
    pub threshold: f64,
    /// Speed-of-light floor, if computed.
    #[serde(default)]
    pub floor: Option<f64>,
    /// Free-form note.
    #[serde(default)]
    pub note: Option<String>,
}

impl Budget {
    /// The value a set of samples is judged by: the percentile, or the worst sample.
    pub fn value_of(&self, samples: &[f64]) -> Option<f64> {
        match self.percentile {
            Some(p) => crate::util::percentile(samples, p),
            None => samples.iter().copied().reduce(f64::max),
        }
    }

    /// Human-readable key, e.g. `edit.open[large-file-10k] p95 (windows)`.
    pub fn key(&self) -> String {
        let mut s = format!("{}[{}]", self.metric, self.fixture);
        if let Some(p) = self.percentile {
            s.push_str(&format!(" p{p}"));
        }
        if let Some(os) = self.os {
            s.push_str(&format!(" ({os})"));
        }
        s
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BudgetFile {
    #[serde(default)]
    budget: Vec<Budget>,
}

/// All budgets, validated.
#[derive(Clone, Debug, Default)]
pub struct Budgets {
    /// Entries in file order.
    pub entries: Vec<Budget>,
}

impl Budgets {
    /// Parses and validates `perf/budgets.toml` text.
    pub fn parse(text: &str) -> Res<Budgets> {
        let file: BudgetFile = toml::from_str(text).map_err(|e| format!("budgets.toml: {e}"))?;
        let b = Budgets {
            entries: file.budget,
        };
        let errors = b.validate();
        if errors.is_empty() {
            Ok(b)
        } else {
            Err(format!(
                "budgets.toml is invalid:\n  {}",
                errors.join("\n  ")
            ))
        }
    }

    /// Loads and validates a budgets file.
    pub fn load(path: &Path) -> Res<Budgets> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Budgets::parse(&text)
    }

    /// Every rule violation, as messages.
    pub fn validate(&self) -> Vec<String> {
        let mut errs = Vec::new();
        let mut seen = BTreeSet::new();
        for b in &self.entries {
            let k = b.key();
            if !valid_metric(&b.metric) {
                errs.push(format!(
                    "{k}: metric must be dotted lowercase words, e.g. `ttw.s1`"
                ));
            }
            if b.fixture.is_empty()
                || !b
                    .fixture
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            {
                errs.push(format!("{k}: fixture must be lowercase-kebab-case"));
            }
            if let Some(p) = b.percentile
                && !(1..=100).contains(&p)
            {
                errs.push(format!("{k}: percentile must be 1-100"));
            }
            if !b.threshold.is_finite() || b.threshold < 0.0 {
                errs.push(format!("{k}: threshold must be a finite number >= 0"));
            }
            if let Some(f) = b.floor {
                if b.unit == Unit::XFloor {
                    errs.push(format!(
                        "{k}: a budget in x-floor already is relative to the floor"
                    ));
                }
                if !f.is_finite() || f <= 0.0 {
                    errs.push(format!("{k}: floor must be a finite number > 0"));
                } else if f > b.threshold {
                    errs.push(format!(
                        "{k}: floor {f} is above the threshold {}",
                        b.threshold
                    ));
                }
            }
            if !seen.insert((b.metric.clone(), b.fixture.clone(), b.os, b.percentile)) {
                errs.push(format!("{k}: duplicate entry"));
            }
        }
        errs
    }

    /// The budget that applies to `metric` on `fixture` on `os`: an OS-specific entry wins
    /// over an all-OS one.
    pub fn lookup(&self, metric: &str, fixture: &str, os: Os) -> Option<&Budget> {
        let matching = |b: &&Budget| b.metric == metric && b.fixture == fixture;
        self.entries
            .iter()
            .filter(matching)
            .find(|b| b.os == Some(os))
            .or_else(|| {
                self.entries
                    .iter()
                    .filter(matching)
                    .find(|b| b.os.is_none())
            })
    }
}

fn valid_metric(m: &str) -> bool {
    let parts: Vec<&str> = m.split('.').collect();
    parts.len() >= 2
        && parts[0].starts_with(|c: char| c.is_ascii_lowercase())
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        })
}

/// `cargo xtask perf check-budgets`.
pub fn check(root: &Path) -> Res<()> {
    let b = Budgets::load(&root.join("perf/budgets.toml"))?;
    println!("perf/budgets.toml: {} budgets, valid", b.entries.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &str = r#"
[[budget]]
metric = "launch.cold"
fixture = "empty"
unit = "ms"
threshold = 500.0

[[budget]]
metric = "launch.cold"
fixture = "empty"
os = "windows"
unit = "ms"
threshold = 600.0
floor = 100.0
"#;

    #[test]
    fn parses_and_looks_up_most_specific() {
        let b = Budgets::parse(OK).unwrap();
        assert_eq!(b.entries.len(), 2);
        assert_eq!(
            b.lookup("launch.cold", "empty", Os::Windows)
                .unwrap()
                .threshold,
            600.0
        );
        assert_eq!(
            b.lookup("launch.cold", "empty", Os::Linux)
                .unwrap()
                .threshold,
            500.0
        );
        assert!(b.lookup("launch.cold", "other", Os::Linux).is_none());
    }

    #[test]
    fn the_repository_budgets_are_valid() {
        Budgets::load(&crate::util::root().join("perf/budgets.toml")).unwrap();
    }

    #[test]
    fn rejects_bad_entries() {
        let bad = r#"
[[budget]]
metric = "Launch"
fixture = "Empty"
percentile = 0
unit = "ms"
threshold = -1.0
floor = 5.0

[[budget]]
metric = "a.b"
fixture = "x"
unit = "x-floor"
threshold = 3.0
floor = 1.0

[[budget]]
metric = "a.b"
fixture = "x"
unit = "ms"
threshold = 3.0
"#;
        let err = Budgets::parse(bad).unwrap_err();
        for needle in [
            "metric must be",
            "fixture must be",
            "percentile must be",
            "threshold must be",
            "above the threshold",
            "already is relative",
            "duplicate",
        ] {
            assert!(err.contains(needle), "missing {needle:?} in {err}");
        }
        assert!(Budgets::parse("[[budget]]\nmetric = \"a.b\"\nfixture = \"x\"\nunit = \"parsecs\"\nthreshold = 1.0\n").is_err());
        assert!(Budgets::parse("[[budget]]\nmetric = \"a.b\"\nfixture = \"x\"\nunit = \"ms\"\nthreshold = 1.0\ntypo = 1\n").is_err());
    }

    #[test]
    fn value_of_uses_percentile_or_worst() {
        let mut b = Budgets::parse(OK).unwrap().entries[0].clone();
        let xs = [1.0, 2.0, 3.0, 4.0];
        assert_eq!(b.value_of(&xs), Some(4.0));
        b.percentile = Some(50);
        assert_eq!(b.value_of(&xs), Some(2.0));
    }
}
