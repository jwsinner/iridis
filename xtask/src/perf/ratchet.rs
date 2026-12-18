//! The budget ratchet (tickets.md §3.5): when a reference result beats its budget by more than
//! `beat_pct` across the last `runs` consecutive results on an OS, propose tightening the
//! budget to the worst of those results plus `headroom_pct`, rounded up to three significant
//! digits, never below the floor.
//!
//! The headroom equals the margin by default, so a tightened budget is a fixed point: the
//! same results beat it by less than the margin and don't trigger again until the code gets
//! faster. An all-OS budget is never loosened or tightened for other OSes: the ratchet adds an
//! OS-specific entry for the OS whose results earned it.
//!
//! `cargo xtask perf ratchet` prints the proposals and a diff; `--write` applies them to
//! `perf/budgets.toml` (comments and layout preserved); `--pr-body FILE` writes the pull
//! request description the nightly job uses.

use std::fmt::Write as _;
use std::path::Path;

use serde::Deserialize;

use super::budgets::Budgets;
use super::results;
use crate::util::{Os, Res, line_diff, round_up_3sig};

/// Ratchet parameters (`[ratchet]` in perf/bench.toml).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Params {
    /// Consecutive results required.
    pub runs: usize,
    /// How far below the threshold every one of them must be, percent.
    pub beat_pct: f64,
    /// Headroom above the worst of them for the new threshold, percent.
    pub headroom_pct: f64,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            runs: 7,
            beat_pct: 10.0,
            headroom_pct: 10.0,
        }
    }
}

/// One proposed tightening.
#[derive(Clone, Debug, PartialEq)]
pub struct Proposal {
    /// Index of the budget entry in the file.
    pub index: usize,
    /// OS whose results earned it.
    pub os: Os,
    /// Whether the entry is all-OS (a new OS-specific entry is added) or OS-specific
    /// (updated in place).
    pub add_os_entry: bool,
    /// Metric, fixture and current threshold, for messages.
    pub key: String,
    /// Current threshold.
    pub old: f64,
    /// Proposed threshold.
    pub new: f64,
    /// The judged values of the runs used, oldest first.
    pub values: Vec<f64>,
    /// Result files used.
    pub files: Vec<String>,
}

/// Computes proposals from budgets and the results directory.
pub fn propose(budgets: &Budgets, results_dir: &Path, p: &Params) -> Res<Vec<Proposal>> {
    let mut out = Vec::new();
    for os in Os::ALL {
        // Budgets are judged on the default renderer: Linux runs on a GPU (`perf-e2e --gpu`,
        // ADR 0331) are evidence of their own, not of the software-rendered budgets.
        let files: Vec<_> = results::load_os(results_dir, os)?
            .into_iter()
            .filter(|(_, r)| default_renderer(r))
            .collect();
        for (index, b) in budgets.entries.iter().enumerate() {
            if b.os.is_some_and(|o| o != os) {
                continue;
            }
            // An all-OS entry is shadowed on this OS by an OS-specific one.
            if b.os.is_none() && budgets.lookup(&b.metric, &b.fixture, os) != Some(b) {
                continue;
            }
            let recent: Vec<(String, f64)> = files
                .iter()
                .rev()
                .filter_map(|(path, r)| {
                    let v = b.value_of(r.samples(&b.metric, &b.fixture)?)?;
                    Some((path.file_name()?.to_string_lossy().into_owned(), v))
                })
                .take(p.runs)
                .collect();
            if recent.len() < p.runs || b.threshold <= 0.0 {
                continue;
            }
            let limit = b.threshold * (1.0 - p.beat_pct / 100.0);
            if !recent.iter().all(|(_, v)| *v < limit) {
                continue;
            }
            let worst = recent.iter().map(|(_, v)| *v).fold(f64::MIN, f64::max);
            let mut new = round_up_3sig(worst * (1.0 + p.headroom_pct / 100.0));
            if let Some(f) = b.floor {
                new = new.max(f);
            }
            if new >= b.threshold {
                continue;
            }
            let (files, values): (Vec<String>, Vec<f64>) = recent.into_iter().rev().unzip();
            out.push(Proposal {
                index,
                os,
                add_os_entry: b.os.is_none(),
                key: b.key(),
                old: b.threshold,
                new,
                values,
                files,
            });
        }
    }
    Ok(out)
}

/// Whether `r` was measured with the default renderer (files before ADR 0331 record none).
fn default_renderer(r: &results::ResultFile) -> bool {
    match (r.os, r.machine.renderer.as_deref()) {
        (Os::Linux, Some(x)) => x.starts_with("software"),
        _ => true,
    }
}

/// Applies proposals to the budgets file text, preserving comments and layout.
pub fn apply(text: &str, proposals: &[Proposal], today: &str) -> Res<String> {
    let budgets = Budgets::parse(text)?;
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e| format!("budgets.toml: {e}"))?;
    let arr = doc
        .get_mut("budget")
        .and_then(|i| i.as_array_of_tables_mut())
        .ok_or("budgets.toml has no [[budget]] entries")?;
    let mut added = Vec::new();
    for pr in proposals {
        let b = budgets
            .entries
            .get(pr.index)
            .ok_or_else(|| format!("budget #{} vanished", pr.index))?;
        let worst = pr.values.iter().copied().fold(f64::MIN, f64::max);
        let note = format!(
            "ratchet {today}: {} -> {} ({} runs on {}, worst {})",
            trim(pr.old),
            trim(pr.new),
            pr.values.len(),
            pr.os,
            trim(worst)
        );
        if pr.add_os_entry {
            let mut t = toml_edit::Table::new();
            t.insert("metric", toml_edit::value(b.metric.as_str()));
            t.insert("fixture", toml_edit::value(b.fixture.as_str()));
            if let Some(p) = b.percentile {
                t.insert("percentile", toml_edit::value(i64::from(p)));
            }
            t.insert("os", toml_edit::value(pr.os.as_str()));
            t.insert("unit", toml_edit::value(b.unit.as_str()));
            t.insert("threshold", toml_edit::value(pr.new));
            if let Some(f) = b.floor {
                t.insert("floor", toml_edit::value(f));
            }
            t.insert("note", toml_edit::value(note));
            t.decor_mut().set_prefix("\n");
            added.push((pr.index, t));
        } else {
            let entry = arr
                .get_mut(pr.index)
                .ok_or_else(|| format!("budget #{} vanished", pr.index))?;
            entry.insert("threshold", toml_edit::value(pr.new));
            entry.insert("note", toml_edit::value(note));
        }
    }
    if !added.is_empty() {
        // New OS entries go right after their all-OS entry; insert back to front so the
        // earlier indices stay valid.
        added.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
        let mut tables: Vec<toml_edit::Table> = arr.iter().cloned().collect();
        for (i, t) in added {
            tables.insert(i + 1, t);
        }
        arr.clear();
        for t in tables {
            arr.push(t);
        }
    }
    Ok(doc.to_string())
}

fn trim(x: f64) -> String {
    let s = format!("{x:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Markdown pull request body for the proposals.
pub fn pr_body(proposals: &[Proposal], diff: &str, p: &Params) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "Budget ratchet (tickets.md §3.5): these budgets were beaten by more than {}% in each of \
         the last {} reference runs. Each new threshold is the worst of those runs plus {}% \
         headroom, rounded up to three significant digits, never below the floor.\n",
        p.beat_pct, p.runs, p.headroom_pct
    );
    let _ = writeln!(s, "| Budget | OS | Old | New | Runs (oldest first) |");
    let _ = writeln!(s, "|---|---|---|---|---|");
    for pr in proposals {
        let vals: Vec<String> = pr.values.iter().map(|v| trim(*v)).collect();
        let _ = writeln!(
            s,
            "| `{}` | {} | {} | {} | {} |",
            pr.key,
            pr.os,
            trim(pr.old),
            trim(pr.new),
            vals.join(", ")
        );
    }
    let _ = writeln!(s, "\nResult files: ");
    let mut files: Vec<&String> = proposals.iter().flat_map(|p| &p.files).collect();
    files.sort();
    files.dedup();
    for f in files {
        let _ = writeln!(s, "- `{f}`");
    }
    let _ = writeln!(
        s,
        "\n```diff\n{diff}```\n\nFounder approval required (protected path `perf/`)."
    );
    s
}

/// `cargo xtask perf ratchet [--write] [--pr-body FILE] [--results DIR] [--budgets FILE]`.
pub fn run(
    budgets_path: &Path,
    results_dir: &Path,
    p: &Params,
    write: bool,
    pr_body_path: Option<&Path>,
    today: &str,
) -> Res<()> {
    let text = std::fs::read_to_string(budgets_path)
        .map_err(|e| format!("cannot read {}: {e}", budgets_path.display()))?;
    let budgets = Budgets::parse(&text)?;
    let proposals = propose(&budgets, results_dir, p)?;
    if proposals.is_empty() {
        println!(
            "ratchet: no budget beaten by > {}% in the last {} runs on any OS",
            p.beat_pct, p.runs
        );
        return Ok(());
    }
    let new_text = apply(&text, &proposals, today)?;
    Budgets::parse(&new_text).map_err(|e| format!("ratchet produced an invalid file: {e}"))?;
    let diff = line_diff(&text, &new_text);
    for pr in &proposals {
        println!(
            "ratchet: {} on {}: {} -> {}",
            pr.key,
            pr.os,
            trim(pr.old),
            trim(pr.new)
        );
    }
    print!("{diff}");
    if let Some(path) = pr_body_path {
        std::fs::write(path, pr_body(&proposals, &diff, p))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if write {
        std::fs::write(budgets_path, new_text)
            .map_err(|e| format!("cannot write {}: {e}", budgets_path.display()))?;
        println!("ratchet: wrote {}", budgets_path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::results::{Machine, MetricResult, ResultFile, ScenarioResult};
    use super::*;

    const BUDGETS: &str = r#"# Budgets (synthetic)
[[budget]]
metric = "launch.cold"
fixture = "empty"
unit = "ms"
threshold = 500.0

[[budget]]
metric = "edit.open"
fixture = "large-file-10k"
percentile = 95
os = "linux"
unit = "ms"
threshold = 16.0
floor = 9.5

[[budget]]
metric = "search.quickopen"
fixture = "phoenix-with-deps"
percentile = 95
unit = "ms"
threshold = 16.0
"#;

    /// Writes synthetic nightly results: `n` Linux runs with the given per-run sample sets.
    type Night = (String, Vec<f64>, Vec<f64>, Vec<f64>);

    fn night(date: &str, launch: Vec<f64>, open: Vec<f64>, quick: Vec<f64>) -> Night {
        (date.to_owned(), launch, open, quick)
    }

    fn nightly(dir: &Path, os: Os, runs: &[Night]) {
        std::fs::create_dir_all(dir.join(os.as_str())).unwrap();
        for (date, launch, open, quick) in runs {
            let r = ResultFile {
                schema: results::SCHEMA,
                os,
                date: date.clone(),
                commit: "c0ffee".into(),
                dirty: false,
                machine: Machine::default(),
                scenarios: vec![ScenarioResult {
                    name: "synthetic".into(),
                    runs: launch.len() as u32,
                    state: None,
                    renderer: None,
                    metrics: vec![
                        MetricResult::new("launch.cold", "empty", "ms", launch.clone()),
                        MetricResult::new("edit.open", "large-file-10k", "ms", open.clone()),
                        MetricResult::new(
                            "search.quickopen",
                            "phoenix-with-deps",
                            "ms",
                            quick.clone(),
                        ),
                    ],
                }],
            };
            std::fs::write(
                dir.join(os.as_str()).join(r.file_name()),
                serde_json::to_string(&r).unwrap(),
            )
            .unwrap();
        }
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("xtask-ratchet-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn seven_good_nights_tighten_budgets_correctly() {
        let dir = tmp("seven");
        let mut runs = Vec::new();
        for day in 1..=7u8 {
            runs.push(night(
                // File names sort chronologically.
                &["2026-12-1", &day.to_string(), "T030000Z"].concat(),
                // launch.cold: no percentile = worst sample; worst over the week is 324.
                vec![300.0, 310.0 + f64::from(day) * 2.0, 305.0],
                // edit.open p95: ~5 ms, but the floor is 9.5.
                vec![5.0, 5.2, 5.1],
                // quickopen p95: 15 ms beats 16 by only 6%: no change.
                vec![15.0, 15.0, 15.0],
            ));
        }
        // An older, slow run must not count: only the last seven do.
        runs.insert(
            0,
            night("2026-12-01T030000Z", vec![490.0], vec![15.9], vec![15.0]),
        );
        nightly(&dir, Os::Linux, &runs);

        let b = Budgets::parse(BUDGETS).unwrap();
        let p = Params::default();
        let props = propose(&b, &dir, &p).unwrap();
        assert_eq!(props.len(), 2, "{props:#?}");
        let launch = &props[0];
        assert_eq!((launch.os, launch.add_os_entry), (Os::Linux, true));
        assert_eq!(launch.values.len(), 7);
        // worst 324 * 1.1 = 356.4 -> 357
        assert_eq!((launch.old, launch.new), (500.0, 357.0));
        let open = &props[1];
        assert_eq!((open.add_os_entry, open.old, open.new), (false, 16.0, 9.5));

        let new_text = apply(BUDGETS, &props, "2026-12-18").unwrap();
        let nb = Budgets::parse(&new_text).unwrap();
        assert_eq!(nb.entries.len(), 4);
        // The all-OS entry is untouched; a Linux entry follows it.
        assert_eq!(nb.entries[0].threshold, 500.0);
        assert_eq!(nb.entries[0].os, None);
        assert_eq!(nb.entries[1].os, Some(Os::Linux));
        assert_eq!(nb.entries[1].threshold, 357.0);
        assert_eq!(
            nb.lookup("launch.cold", "empty", Os::Linux)
                .unwrap()
                .threshold,
            357.0
        );
        assert_eq!(
            nb.lookup("launch.cold", "empty", Os::Windows)
                .unwrap()
                .threshold,
            500.0
        );
        assert_eq!(
            nb.lookup("edit.open", "large-file-10k", Os::Linux)
                .unwrap()
                .threshold,
            9.5
        );
        assert_eq!(
            nb.lookup("search.quickopen", "phoenix-with-deps", Os::Linux)
                .unwrap()
                .threshold,
            16.0
        );
        assert!(
            new_text.starts_with("# Budgets (synthetic)\n"),
            "comments kept"
        );
        let diff = line_diff(BUDGETS, &new_text);
        assert!(diff.contains("+threshold = 357.0"), "{diff}");
        assert!(
            diff.contains("-threshold = 16.0\n+threshold = 9.5"),
            "{diff}"
        );
        let body = pr_body(&props, &diff, &p);
        assert!(
            body.contains("| `launch.cold[empty]` | linux | 500 | 357 |"),
            "{body}"
        );

        // Fixed point: the same seven runs do not tighten the new budgets again.
        assert!(propose(&nb, &dir, &p).unwrap().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn gpu_runs_are_not_budget_evidence() {
        let mut r = ResultFile {
            schema: results::SCHEMA,
            os: Os::Linux,
            date: "2026-12-18T000000Z".into(),
            commit: "c0ffee".into(),
            dirty: false,
            machine: Machine::default(),
            scenarios: Vec::new(),
        };
        assert!(
            default_renderer(&r),
            "files before ADR 0331 record no renderer"
        );
        r.machine.renderer = Some("software (Mesa lavapipe), shader cache warm".into());
        assert!(default_renderer(&r));
        r.machine.renderer = Some("intel (Mesa ANV), shader cache cold".into());
        assert!(!default_renderer(&r));
        r.os = Os::Macos;
        r.machine.renderer = Some("system".into());
        assert!(default_renderer(&r));
    }

    #[test]
    fn six_runs_or_one_close_run_do_nothing() {
        let dir = tmp("six");
        let mut runs = Vec::new();
        for day in 1..=6u8 {
            runs.push(night(
                &["2026-12-1", &day.to_string(), "T030000Z"].concat(),
                vec![300.0],
                vec![5.0],
                vec![5.0],
            ));
        }
        nightly(&dir, Os::Windows, &runs);
        let b = Budgets::parse(BUDGETS).unwrap();
        assert!(propose(&b, &dir, &Params::default()).unwrap().is_empty());
        // Seventh run beats launch.cold by only 8%: still nothing for launch.cold.
        nightly(
            &dir,
            Os::Windows,
            &[night(
                "2026-12-17T030000Z",
                vec![460.0],
                vec![5.0],
                vec![5.0],
            )],
        );
        let props = propose(&b, &dir, &Params::default()).unwrap();
        // quickopen (all-OS) now qualifies on Windows; edit.open is Linux-only.
        assert_eq!(props.len(), 1, "{props:#?}");
        assert_eq!(props[0].key, "search.quickopen[phoenix-with-deps] p95");
        assert_eq!((props[0].os, props[0].new), (Os::Windows, 5.5));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
