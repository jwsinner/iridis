//! The soak (F-03a scope, second bullet; spec §9.1 "Soak: 2-hour dogfood session or 100
//! run/cancel/reopen cycles: no lost edits, no unbounded process or memory growth"; ADR
//! 0625): `phoenix-with-deps` open and trusted for `--hours`/`--minutes`, a cycle about
//! once a minute of
//!
//! 1. an edit to a rotating source file, saved, then undone and saved again (the bytes on
//!    disk are checked against the buffer after each save: no lost edit);
//! 2. a test run of that area, cancelled on every third cycle (hex.pm's tests need
//!    PostgreSQL; without it they fail to start, which still exercises the job queue, the
//!    ExUnit pipeline and the results views);
//! 3. a project search and a Go to File;
//! 4. every fifth cycle a reload (Refresh Project: walk, index, Git, test discovery again).
//!
//! Every 30 seconds the IDE's resident memory, open handles and
//! threads, and the number and memory of its descendants (Expert, Mix, VMs) are sampled
//! from outside (`procs::usage`), with the live heap the app reports (glibc), into
//! `samples.csv`. On Linux each sample also sums the IDE's anonymous memory by kind of
//! mapping (`smaps`: glibc's arenas, its large blocks, stacks, everything else) into
//! `smaps.csv`, and the end lists the mappings that grew most (`smaps-growth.txt`; ADR
//! 1060). After the warm-up (the first 20% of
//! the run, at least 5 minutes on a full run) the least-squares slope of each series is
//! judged against the thresholds below; the run also fails on a lost edit, a crash, or
//! owned processes left behind.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::app::{App, active_text};
use super::smaps::{self, Breakdown, Kind};
use super::{Env, Opts, check_reaped, copy_tree, git, procs, run_case};
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);

/// Leak thresholds after the warm-up (ADR 0625, applied to `perf/budgets.toml`; the
/// anonymous series ADR 1060, proposed there).
pub struct Thresholds {
    /// IDE resident memory growth, MiB per hour.
    pub rss_mib_per_h: f64,
    /// IDE anonymous resident memory growth, MiB per hour: judged on Linux, where the
    /// probe reads it; informational elsewhere (ADR 1060).
    pub anon_mib_per_h: f64,
    /// Open handles growth per hour.
    pub fds_per_h: f64,
    /// Threads growth per hour.
    pub threads_per_h: f64,
    /// Descendant processes at the end of a cycle, above the count after the warm-up.
    pub extra_procs: i64,
}

pub const THRESHOLDS: Thresholds = Thresholds {
    rss_mib_per_h: 64.0,
    anon_mib_per_h: 64.0,
    fds_per_h: 30.0,
    threads_per_h: 10.0,
    extra_procs: 2,
};

/// Source files edited in turn, with the test file run after each.
const ROTATION: &[(&str, &str, &str)] = &[
    (
        "lib/hexpm/accounts/users.ex",
        "defmodule Hexpm.Accounts.Users",
        "test/hexpm/accounts/users_test.exs",
    ),
    (
        "lib/hexpm/accounts/organizations.ex",
        "defmodule Hexpm.Accounts.Organizations",
        "test/hexpm/accounts/organizations_test.exs",
    ),
    (
        "lib/hexpm/repository/packages.ex",
        "defmodule Hexpm.Repository.Packages",
        "test/hexpm/repository/packages_test.exs",
    ),
    (
        "lib/hexpm_web/controllers/package_controller.ex",
        "defmodule HexpmWeb.PackageController",
        "test/hexpm_web/controllers/package_controller_test.exs",
    ),
];

/// One sample.
struct Sample {
    t_s: f64,
    rss_kib: u64,
    /// The live heap the app reports through the probe (glibc only; ADR 0625).
    heap_kib: Option<u64>,
    /// Its anonymous resident pages, from the probe (Linux).
    anon_kib: Option<u64>,
    fds: u64,
    threads: u64,
    procs: usize,
    procs_rss_kib: u64,
    cycle: u32,
    /// Anonymous KiB per kind of mapping (Linux; [`Kind::ALL`] order).
    smaps: Option<[u64; Kind::ALL.len()]>,
}

/// `cargo xtask soak`.
pub fn run(opts: &Opts, minutes: f64) -> Res<()> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err("cargo xtask soak samples processes from outside: Linux and macOS only".into());
    }
    let mut env = Env::new(opts, "soak")?;
    let mut result = SoakResult::default();
    let o = run_case("soak", |steps, notes| {
        soak(&mut env, minutes, steps, notes, &mut result)
    });
    let red = run_case("redaction", |_, notes| {
        super::flows::redaction_check(&env, notes)
    });
    super::report(&env, "F-03a soak", &[o, red], &result.markdown)?;
    if !result.pass {
        return Err("the soak failed (see the report)".into());
    }
    if !opts.keep {
        let _ = super::remove_dir(&env.work.join("soak").join("project"));
    }
    Ok(())
}

#[derive(Default)]
struct SoakResult {
    pass: bool,
    markdown: String,
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn soak(
    env: &mut Env,
    minutes: f64,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
    result: &mut SoakResult,
) -> Res<()> {
    let src = crate::fixtures::fixture_paths::project("phoenix-with-deps").map_err(|e| {
        format!(
            "phoenix-with-deps is not fetched ({e}): `cargo xtask fixtures fetch phoenix-with-deps`"
        )
    })?;
    let dir = env.work.join("soak");
    let project = dir.join("project");
    copy_tree(&src, &project, false)?;
    let _ = std::fs::remove_dir_all(project.join(".git"));
    crate::perf::e2e::link_dir(&src.join("deps"), &project.join("deps"))?;
    env.canaries.seed_project(&project)?;
    git(&project, &["init", "-q", "-b", "main"])?;
    std::fs::write(
        project.join(".git/info/exclude"),
        "deps/\n_build/\n.expert/\n",
    )
    .map_err(|e| e.to_string())?;
    git(&project, &["add", "-A"])?;
    git(&project, &["commit", "-q", "-m", "fixture"])?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let mut spec = env.spec(
        "soak",
        vec![s(&project), s(&project.join(ROTATION[0].0))],
        &project,
    );
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    if cfg!(target_os = "linux") {
        // glibc names its arenas, large blocks and stacks, for the breakdown (ADR 1060).
        let current = std::env::var("GLIBC_TUNABLES").ok();
        spec.env.push((
            "GLIBC_TUNABLES".into(),
            smaps::with_decorate(current.as_deref()),
        ));
    }
    let total = Duration::from_secs_f64(minutes * 60.0);
    let sample_every = Duration::from_secs(30);
    let warm = Duration::from_secs_f64((minutes * 60.0 * 0.2).max(if minutes >= 60.0 {
        300.0
    } else {
        0.0
    }));
    let mut a = App::start(&spec, 0)?;
    let t0 = Instant::now();
    let mut samples: Vec<Sample> = Vec::new();
    let mut last_sample = Instant::now() - sample_every;
    let mut cycles = 0u32;
    let mut cancelled = 0u32;
    let mut errors: Vec<String> = Vec::new();
    // The mappings at the first sample after the warm-up and at the last (ADR 1060).
    let mut maps_from: Option<Breakdown> = None;
    let mut maps_to: Option<Breakdown> = None;
    let r = (|| -> Res<()> {
        let root = s(&project);
        a.wait_state(
            "open, trusted, toolchain and tests ready",
            3 * MIN,
            move |st| {
                st["root"].as_str() == Some(root.as_str())
                    && st["trusted"] == Value::Bool(true)
                    && st["status"]["toolchain"]
                        .as_str()
                        .is_some_and(|t| t.starts_with("Found"))
                    && st["tests_ready"] == Value::Bool(true)
            },
        )?;
        while t0.elapsed() < total {
            let (file, needle, test) = ROTATION[cycles as usize % ROTATION.len()];
            cycles += 1;
            a.step(&format!("cycle {cycles}: {file}"));
            // 1. Edit, save, undo, save; the disk follows the buffer each time.
            go_to_file(&mut a, file)?;
            go_to_text(&mut a, needle)?;
            a.key("end")?;
            a.key("enter")?;
            a.ok(&format!("type # soak cycle {cycles}"))?;
            a.key("escape")?;
            save_checked(
                &mut a,
                &project.join(file),
                Some(&format!("# soak cycle {cycles}")),
            )?;
            a.key("secondary-z")?;
            a.key("secondary-z")?;
            a.frames(2)?;
            save_checked(&mut a, &project.join(file), None)?;
            // 2. A test run (every third one cancelled).
            go_to_file(&mut a, test)?;
            a.palette("Run Tests in Current File")?;
            if cycles.is_multiple_of(3) {
                let _ = a.wait_state("the run started", MIN, |st| {
                    st["tests_running"] == Value::Bool(true)
                });
                a.palette("Stop Test Run")?;
                cancelled += 1;
            }
            a.wait_state("the test run ended", 5 * MIN, |st| {
                st["tests_running"] == Value::Bool(false)
            })?;
            // 3. Search and Go to File.
            a.palette("Find in Project")?;
            a.key("secondary-a")?;
            a.ok(&format!(
                "type Hexpm.Repo{}",
                if cycles.is_multiple_of(2) { "" } else { ".all" }
            ))?;
            a.key("enter")?;
            std::thread::sleep(Duration::from_secs(2));
            a.key("escape")?;
            // 4. A reload every fifth cycle.
            if cycles.is_multiple_of(5) {
                a.palette("Refresh Project")?;
                let root = s(&project);
                a.wait_state("the project reloaded", 3 * MIN, move |st| {
                    st["root"].as_str() == Some(root.as_str())
                        && st["tests_ready"] == Value::Bool(true)
                })?;
            }
            // Pace: about one cycle a minute, sampling while idle.
            let cycle_end = t0.elapsed() + Duration::from_secs(20);
            while t0.elapsed() < cycle_end.min(total) || last_sample.elapsed() >= sample_every {
                if last_sample.elapsed() >= sample_every {
                    last_sample = Instant::now();
                    super::track_descendants(a.pid, &mut a.seen);
                    let u = procs::usage(a.pid);
                    let kids = procs::descendants(a.pid);
                    let kids_rss: u64 = kids
                        .iter()
                        .filter_map(|k| procs::usage(k.pid).rss_kib)
                        .sum();
                    let st = a.state();
                    let probe = |k: &str| st.as_ref().and_then(|st| st["usage"][k].as_u64());
                    let (heap_kib, anon_kib) = (probe("heap_kib"), probe("anon_kib"));
                    let maps = Breakdown::read(a.pid);
                    let by_kind = maps.as_ref().map(|b| {
                        let t = b.totals();
                        Kind::ALL.map(|k| t[&k])
                    });
                    if let Some(b) = maps {
                        if maps_from.is_none() && t0.elapsed() >= warm {
                            maps_from = Some(b.clone());
                        }
                        maps_to = Some(b);
                    }
                    let smp = Sample {
                        t_s: t0.elapsed().as_secs_f64(),
                        rss_kib: u.rss_kib.unwrap_or(0),
                        heap_kib,
                        anon_kib,
                        fds: u.fds.unwrap_or(0),
                        threads: u.threads.unwrap_or(0),
                        procs: kids.len(),
                        procs_rss_kib: kids_rss,
                        cycle: cycles,
                        smaps: by_kind,
                    };
                    println!(
                        "    sample t={:>6.0}s rss={:>7.1} MiB heap={} fds={} threads={} children={} ({:.0} MiB)",
                        smp.t_s,
                        smp.rss_kib as f64 / 1024.0,
                        smp.heap_kib.map_or_else(
                            || "-".to_owned(),
                            |h| format!("{:.1} MiB", h as f64 / 1024.0)
                        ),
                        smp.fds,
                        smp.threads,
                        smp.procs,
                        smp.procs_rss_kib as f64 / 1024.0
                    );
                    samples.push(smp);
                }
                if !a.running() {
                    return Err("the app exited during the soak".into());
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
        Ok(())
    })();
    if let Err(e) = &r {
        errors.push(e.clone());
        a.screenshot(env.display.as_deref(), &spec.dir.join("failure.png"));
    }
    let quit = a.quit(MIN).map_err(|e| e.to_string()).and_then(|st| {
        if st.success() {
            Ok(())
        } else {
            Err(format!("exit {st}"))
        }
    });
    if let Err(e) = quit {
        errors.push(format!("quit: {e}"));
    }
    if let Err(e) = check_reaped(&a.seen, Duration::from_secs(10)) {
        errors.push(e);
    }
    let status = git(&project, &["status", "--porcelain"]).unwrap_or_default();
    if !status.trim().is_empty() {
        errors.push(format!(
            "edits left on disk after undo+save: {}",
            status.trim()
        ));
    }
    steps.extend(a.steps.iter().cloned());
    // Samples and judgement.
    let mut csv =
        String::from("t_s,cycle,rss_kib,anon_kib,heap_kib,fds,threads,children,children_rss_kib\n");
    for x in &samples {
        let _ = writeln!(
            csv,
            "{:.0},{},{},{},{},{},{},{},{}",
            x.t_s,
            x.cycle,
            x.rss_kib,
            x.anon_kib.map_or_else(String::new, |h| h.to_string()),
            x.heap_kib.map_or_else(String::new, |h| h.to_string()),
            x.fds,
            x.threads,
            x.procs,
            x.procs_rss_kib
        );
    }
    let _ = std::fs::write(dir.join("samples.csv"), &csv);
    if samples.iter().any(|x| x.smaps.is_some()) {
        let mut csv = String::from("t_s,cycle");
        for k in Kind::ALL {
            csv.push(',');
            csv.push_str(k.column());
        }
        csv.push('\n');
        for x in &samples {
            let _ = write!(csv, "{:.0},{}", x.t_s, x.cycle);
            for v in x.smaps.unwrap_or_default() {
                let _ = write!(csv, ",{v}");
            }
            csv.push('\n');
        }
        let _ = std::fs::write(dir.join("smaps.csv"), &csv);
    }
    if let (Some(a), Some(b)) = (&maps_from, &maps_to) {
        let _ = std::fs::write(dir.join("smaps-growth.txt"), smaps::growth(a, b, 40));
    }
    let after: Vec<&Sample> = samples
        .iter()
        .filter(|x| x.t_s >= warm.as_secs_f64())
        .collect();
    let slope = |f: &dyn Fn(&Sample) -> f64| -> f64 {
        let pts: Vec<(f64, f64)> = after.iter().map(|x| (x.t_s, f(x))).collect();
        slope_per_hour(&pts)
    };
    let rss_h = slope(&|x| x.rss_kib as f64 / 1024.0);
    let fds_h = slope(&|x| x.fds as f64);
    let thr_h = slope(&|x| x.threads as f64);
    let kids_h = slope(&|x| x.procs_rss_kib as f64 / 1024.0);
    // A series the probe reports: from the samples that have it (a probe file being
    // rewritten can miss one), when at least 6 do.
    let probed = |f: &dyn Fn(&Sample) -> Option<u64>| {
        let pts: Vec<(f64, f64)> = after
            .iter()
            .filter_map(|x| f(x).map(|v| (x.t_s, v as f64 / 1024.0)))
            .collect();
        (pts.len() >= 6).then(|| slope_per_hour(&pts))
    };
    let heap_h = probed(&|x| x.heap_kib);
    let anon_h = probed(&|x| x.anon_kib);
    let kinds_h: Vec<(Kind, Option<f64>)> = Kind::ALL
        .iter()
        .enumerate()
        .map(|(i, &k)| (k, probed(&|x: &Sample| x.smaps.map(|v| v[i]))))
        .collect();
    let base_procs = after.first().map_or(0, |x| x.procs) as i64;
    let max_procs = after.iter().map(|x| x.procs).max().unwrap_or(0) as i64;
    let first = samples.first();
    let last = samples.last();
    let mib = |k: u64| k as f64 / 1024.0;
    let t = &THRESHOLDS;
    let mut judged = vec![
        ("IDE RSS slope (MiB/h)", rss_h, t.rss_mib_per_h),
        ("IDE handles slope (/h)", fds_h, t.fds_per_h),
        ("IDE threads slope (/h)", thr_h, t.threads_per_h),
    ];
    // Anonymous RSS is judged where the probe reads it (Linux; ADR 1060).
    let anon_judged = cfg!(target_os = "linux");
    match anon_h {
        Some(h) if anon_judged => {
            judged.push(("IDE anonymous RSS slope (MiB/h)", h, t.anon_mib_per_h))
        }
        None if anon_judged && samples.len() >= 6 => {
            errors.push("no anonymous RSS from the probe: cannot judge it".into())
        }
        _ => {}
    }
    if samples.len() < 6 {
        errors.push(format!(
            "only {} samples: too short to judge",
            samples.len()
        ));
    }
    for (name, v, lim) in &judged {
        if v > lim {
            errors.push(format!("{name}: {v:.1} > {lim}"));
        }
    }
    if max_procs - base_procs > t.extra_procs {
        errors.push(format!(
            "owned processes grew from {base_procs} to {max_procs} (> +{})",
            t.extra_procs
        ));
    }
    let mut md = String::new();
    let _ = writeln!(
        md,
        "\n## Soak result\n\n- duration {:.1} min, {cycles} cycles ({cancelled} test runs cancelled), \
         {} samples every {} s, warm-up {:.0} s, load {:?}",
        t0.elapsed().as_secs_f64() / 60.0,
        samples.len(),
        sample_every.as_secs(),
        warm.as_secs_f64(),
        super::load_average()
    );
    if let (Some(f), Some(l)) = (first, last) {
        let _ = writeln!(
            md,
            "- IDE RSS {:.1} → {:.1} MiB (max {:.1}); handles {} → {}; threads {} → {}; \
             children {} → {} ({:.0} → {:.0} MiB)",
            mib(f.rss_kib),
            mib(l.rss_kib),
            mib(samples.iter().map(|x| x.rss_kib).max().unwrap_or(0)),
            f.fds,
            l.fds,
            f.threads,
            l.threads,
            f.procs,
            l.procs,
            mib(f.procs_rss_kib),
            mib(l.procs_rss_kib)
        );
    }
    if let Some(h) = anon_h.filter(|_| !anon_judged) {
        judged.push((
            "IDE anonymous RSS slope (MiB/h, informational)",
            h,
            f64::INFINITY,
        ));
    }
    if let Some(h) = heap_h {
        judged.push((
            "IDE live heap slope (MiB/h, informational)",
            h,
            f64::INFINITY,
        ));
    }
    judged.push((
        "children RSS slope (MiB/h, informational)",
        kids_h,
        f64::INFINITY,
    ));
    md.push_str("\n| Series after warm-up | Slope | Threshold |\n|---|---:|---:|\n");
    for (name, v, lim) in &judged {
        let _ = writeln!(md, "| {name} | {v:.2} | {lim} |");
    }
    let _ = writeln!(
        md,
        "| owned processes (max − after warm-up) | {} | {} |",
        max_procs - base_procs,
        t.extra_procs
    );
    // Each hour of a long run on its own (from the warm-up's end in the first), so a slope
    // that is slowing shows (ADR 1060).
    let hours = per_hour(&samples, warm.as_secs_f64());
    if hours.len() > 1 {
        md.push_str(
            "\n| Hour (after warm-up) | IDE RSS (MiB/h) | Anonymous (MiB/h) | Live heap (MiB/h) |\n\
             |---|---:|---:|---:|\n",
        );
        let f = |v: Option<f64>| v.map_or_else(|| "–".to_owned(), |v| format!("{v:.1}"));
        for h in &hours {
            let _ = writeln!(
                md,
                "| {:.0}–{:.0} s | {:.1} | {} | {} |",
                h.from_s,
                h.to_s,
                h.rss,
                f(h.anon),
                f(h.heap)
            );
        }
    }
    if kinds_h.iter().any(|(_, h)| h.is_some()) {
        let after_maps: Vec<&[u64; Kind::ALL.len()]> =
            after.iter().filter_map(|x| x.smaps.as_ref()).collect();
        md.push_str(
            "\n| Anonymous memory by kind (smaps, ADR 1060) | After warm-up | End | Slope (MiB/h) |\n             |---|---:|---:|---:|\n",
        );
        for (i, (k, h)) in kinds_h.iter().enumerate() {
            let (Some(f), Some(l), Some(h)) = (after_maps.first(), after_maps.last(), h) else {
                continue;
            };
            let _ = writeln!(
                md,
                "| {} | {:.1} MiB | {:.1} MiB | {h:.2} |",
                k.label(),
                mib(f[i]),
                mib(l[i])
            );
        }
        if let (Some(a), Some(b)) = (&maps_from, &maps_to) {
            let _ = writeln!(
                md,
                "\nThread arenas: {} → {}. The mappings that grew most: `{}`",
                a.arenas(),
                b.arenas(),
                dir.join("smaps-growth.txt").display()
            );
        }
    }
    let _ = writeln!(md, "\nSamples: `{}`", dir.join("samples.csv").display());
    if !errors.is_empty() {
        let _ = writeln!(md, "\n**Failures:**\n");
        for e in &errors {
            let _ = writeln!(md, "- {e}");
        }
    }
    notes.push(format!(
        "{cycles} cycles, RSS slope {rss_h:.1} MiB/h, anonymous {}, handles {fds_h:.1}/h",
        anon_h.map_or_else(|| "–".to_owned(), |h| format!("{h:.1} MiB/h"))
    ));
    result.pass = errors.is_empty();
    result.markdown = md;
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn go_to_file(a: &mut App, rel: &str) -> Res<()> {
    a.key("secondary-p")?;
    a.frames(2)?;
    a.ok(&format!("type {rel}"))?;
    std::thread::sleep(Duration::from_millis(500));
    a.frames(2)?;
    a.key("enter")?;
    let rel = rel.to_owned();
    a.wait_state(&format!("{rel} active and focused"), MIN, move |st| {
        st["active"]["path"]
            .as_str()
            .is_some_and(|p| p.ends_with(&rel))
            && st["focus"] == "editor"
    })
    .map(drop)
}

fn go_to_text(a: &mut App, needle: &str) -> Res<()> {
    let st = a.state().ok_or("no probe state")?;
    let line = active_text(&st)
        .lines()
        .position(|l| l.contains(needle))
        .ok_or_else(|| format!("{needle:?} not in the active file"))?;
    a.key("secondary-home")?;
    for _ in 0..line {
        a.key("down")?;
    }
    Ok(())
}

/// Saves and checks the bytes on disk equal the buffer (and hold `expect` when given).
fn save_checked(a: &mut App, path: &PathBuf, expect: Option<&str>) -> Res<()> {
    // The keys before it are handled (the driver answers before the window handles a
    // key; a slow frame leaves them queued).
    let want = expect.map(str::to_owned);
    a.wait_state("the buffer holds the edit", MIN, move |st| {
        let t = active_text(st);
        match &want {
            Some(e) => t.contains(e.as_str()),
            None => !t.contains("# soak cycle"),
        }
    })?;
    a.key("secondary-s")?;
    let st = a.wait_state("saved", MIN, |st| {
        st["active"]["dirty"] == Value::Bool(false)
    })?;
    let buf = active_text(&st).to_owned();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let disk = std::fs::read_to_string(path).unwrap_or_default();
        let ok = disk == buf
            && expect.is_none_or(|e| disk.contains(e))
            && (expect.is_some() || !disk.contains("# soak cycle"));
        if ok {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "lost edit: {} on disk differs from the saved buffer",
                path.display()
            ));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// One hour's slopes, MiB per hour.
struct HourSlopes {
    from_s: f64,
    to_s: f64,
    rss: f64,
    anon: Option<f64>,
    heap: Option<f64>,
}

/// The slopes of each clock hour of the run, the first from the warm-up's end (hours with
/// fewer than 6 samples left out).
fn per_hour(samples: &[Sample], warm_s: f64) -> Vec<HourSlopes> {
    let end = samples.last().map_or(0.0, |x| x.t_s);
    let mut out = Vec::new();
    let mut h = (warm_s / 3600.0).floor();
    while h * 3600.0 < end {
        let (from_s, to_s) = ((h * 3600.0).max(warm_s), (h + 1.0) * 3600.0);
        let pts: Vec<&Sample> = samples
            .iter()
            .filter(|x| x.t_s >= from_s && x.t_s < to_s)
            .collect();
        let series = |f: &dyn Fn(&Sample) -> Option<u64>| {
            let p: Vec<(f64, f64)> = pts
                .iter()
                .filter_map(|x| f(x).map(|v| (x.t_s, v as f64 / 1024.0)))
                .collect();
            (p.len() >= 6).then(|| slope_per_hour(&p))
        };
        if let Some(rss) = series(&|x| Some(x.rss_kib)) {
            out.push(HourSlopes {
                from_s,
                to_s: to_s.min(end),
                rss,
                anon: series(&|x| x.anon_kib),
                heap: series(&|x| x.heap_kib),
            });
        }
        h += 1.0;
    }
    out
}

/// The least-squares slope of `(seconds, value)` points, per hour (0 with fewer than 3
/// points or no time spread).
fn slope_per_hour(pts: &[(f64, f64)]) -> f64 {
    let n = pts.len() as f64;
    if n < 3.0 {
        return 0.0;
    }
    let mx = pts.iter().map(|p| p.0).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1).sum::<f64>() / n;
    let sxy: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    if sxx == 0.0 { 0.0 } else { sxy / sxx * 3600.0 }
}

#[cfg(test)]
mod tests {
    use super::{Sample, per_hour, slope_per_hour};

    #[test]
    fn hours_start_after_the_warm_up() {
        // Two hours of samples every 30 s: RSS +60 MiB/h in the first, flat in the second.
        let samples: Vec<Sample> = (0..240)
            .map(|i| {
                let t_s = f64::from(i) * 30.0;
                let mib = if t_s < 3600.0 { t_s / 60.0 } else { 60.0 };
                Sample {
                    t_s,
                    rss_kib: (mib * 1024.0) as u64,
                    heap_kib: Some(1024),
                    anon_kib: None,
                    fds: 0,
                    threads: 0,
                    procs: 0,
                    procs_rss_kib: 0,
                    cycle: 0,
                    smaps: None,
                }
            })
            .collect();
        let h = per_hour(&samples, 1440.0);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].from_s, h[0].to_s), (1440.0, 3600.0));
        assert!((h[0].rss - 60.0).abs() < 0.5, "{}", h[0].rss);
        assert!(h[1].rss.abs() < 0.5 && h[1].anon.is_none() && h[1].heap == Some(0.0));
    }

    #[test]
    fn slope_is_per_hour_and_ignores_noise_around_a_flat_line() {
        // 10 MiB over 30 minutes: 20 MiB/h.
        let pts: Vec<(f64, f64)> = (0..=30)
            .map(|m| (m as f64 * 60.0, 100.0 + m as f64 / 3.0))
            .collect();
        assert!((slope_per_hour(&pts) - 20.0).abs() < 1e-9);
        let flat: Vec<(f64, f64)> = (0..40)
            .map(|i| (i as f64 * 30.0, 50.0 + if i % 2 == 0 { 1.0 } else { -1.0 }))
            .collect();
        assert!(slope_per_hour(&flat).abs() < 1.0);
        assert_eq!(slope_per_hour(&[(0.0, 1.0), (1.0, 9.0)]), 0.0);
        assert_eq!(slope_per_hour(&[(5.0, 1.0), (5.0, 2.0), (5.0, 3.0)]), 0.0);
    }
}
