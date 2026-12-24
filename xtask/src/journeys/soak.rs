//! The soak (F-03a scope, second bullet; spec §9.1 "Soak: 2-hour dogfood session or 100
//! run/cancel/reopen cycles: no lost edits, no unbounded process or memory growth"; ADRs
//! 0625, 1060, 1170): the whole IDE, cycle after cycle, for `--hours`/`--minutes`.
//!
//! A cycle runs every selected area once ([`soak_areas::Area`]; `--only` and `--skip`
//! choose them): in the main IDE, on `phoenix-with-deps`, the editor (edit, save, undo; a
//! test run, every third cancelled; search; a reload every fifth cycle), terminals, Vim,
//! editor groups, generators and refactorings with the diff and blame views, git, and bulk
//! external changes; in a second IDE, the "lab", on a scratch copy of the `library` fixture
//! (no database, no network), the debugger, the runtime views and IEx. Each IDE has its own
//! Xvfb on Linux.
//!
//! **Samples.** Every 30 seconds a sampler thread reads each IDE from outside: resident and
//! anonymous memory, the live heap the app reports (glibc), open handles by kind (ptys,
//! pipes, sockets, inotify, GPU devices), inotify watches, threads by name, descendants by
//! kind (shells, Expert, other BEAMs, git) and their memory, the anonymous memory by kind of
//! mapping (`smaps`, ADR 1060), and the IDE's X server's memory. Into `samples.csv` (main)
//! and `samples-lab.csv`, `smaps.csv` and `smaps-lab.csv`.
//!
//! **Per area.** Around each area the driving thread reads the same holdings (after a grace
//! for children to be reaped), into `areas.csv`; the report has each area's mean change per
//! pass and its slope over the run. At each cycle's end, after 20 s idle, the descendants by
//! kind, ptys and watches go to `cycles.csv`.
//!
//! **Judged** after the warm-up (the first 20% of the run, at least 5 minutes on a full run),
//! so growth that settles (caches filling) passes: the least-squares slopes of RSS, open
//! handles and threads (ADR 0625), anonymous RSS (Linux, ADR 1060), inotify watches and pty
//! handles (Linux, ADR 1170); descendants at a cycle's end (all of them, and shells, BEAMs
//! and Expert apiece) against the first cycle end after the warm-up. The run also fails on a
//! lost edit, an area that failed, a crash, a failed quit, owned processes left behind, a
//! dirty `git status` at the end or a canary hit.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::app::{App, AppSpec};
use super::resources::{self, Fds, Holdings, Kids};
use super::smaps::{self, Breakdown, Kind};
use super::soak_areas::{self, Area, Ctx, Plan};
use super::{Env, Opts, check_reaped, copy_tree, git, procs, run_case};
use crate::perf::e2e::{Xvfb, needs_xvfb};
use crate::util::Res;

const MIN: Duration = Duration::from_secs(60);
const SAMPLE_EVERY: Duration = Duration::from_secs(30);

/// Leak thresholds after the warm-up (ADRs 0625, 1060 and 1170), as in `perf/budgets.toml`.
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
    /// inotify watches growth per hour (Linux; ADR 1170).
    pub watches_per_h: f64,
    /// Pseudo-terminal handles growth per hour (Linux; ADR 1170).
    pub pty_per_h: f64,
    /// Shells, BEAMs or Expert processes at a cycle's end, each above its count at the
    /// first cycle end after the warm-up (ADR 1170).
    pub extra_of_a_kind: i64,
}

pub const THRESHOLDS: Thresholds = Thresholds {
    rss_mib_per_h: 64.0,
    anon_mib_per_h: 64.0,
    fds_per_h: 30.0,
    threads_per_h: 10.0,
    extra_procs: 2,
    watches_per_h: 30.0,
    pty_per_h: 4.0,
    extra_of_a_kind: 1,
};

/// One sample of one IDE.
#[derive(Clone)]
struct Sample {
    t_s: f64,
    cycle: u32,
    area: &'static str,
    rss_kib: u64,
    /// The live heap the app reports through the probe (glibc only; ADR 0625).
    heap_kib: Option<u64>,
    /// Its anonymous resident pages, from the probe (Linux).
    anon_kib: Option<u64>,
    fds: u64,
    threads: u64,
    procs: usize,
    procs_rss_kib: u64,
    /// Anonymous KiB per kind of mapping (Linux; [`Kind::ALL`] order).
    smaps: Option<[u64; Kind::ALL.len()]>,
    /// Handles by kind, watches, threads by name (Linux).
    hold: Option<Holdings>,
    kids: Kids,
    /// The IDE's X server's resident memory (our Xvfb).
    x_rss_kib: Option<u64>,
}

/// What one IDE holds at one moment (around an area, at a cycle's end).
#[derive(Clone, Copy, Debug, Default)]
struct Meas {
    t_s: f64,
    anon_kib: u64,
    fds: u64,
    pty: u64,
    watches: u64,
    threads: u64,
    kids: usize,
    by_kind: Kids,
}

fn measure(pid: u32, t0: Instant) -> Meas {
    let u = procs::usage(pid);
    let h = resources::read(pid).unwrap_or_default();
    let kids = procs::descendants(pid);
    Meas {
        t_s: t0.elapsed().as_secs_f64(),
        anon_kib: rss_anon(pid).unwrap_or(0),
        fds: u.fds.unwrap_or(0),
        pty: h.fds.pty,
        watches: h.watches,
        threads: u.threads.unwrap_or(0),
        kids: kids.len(),
        by_kind: Kids::of(&kids),
    }
}

/// `RssAnon` of `pid` from outside (Linux).
fn rss_anon(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    s.lines()
        .find(|l| l.starts_with("RssAnon:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// One area's pass.
struct Pass {
    ide: &'static str,
    area: Area,
    cycle: u32,
    secs: f64,
    before: Meas,
    after: Meas,
}

/// One IDE at a cycle's end.
struct CycleEnd {
    ide: &'static str,
    cycle: u32,
    m: Meas,
}

/// `cargo xtask soak`.
pub fn run(opts: &Opts, minutes: f64) -> Res<()> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) {
        return Err("cargo xtask soak samples processes from outside: Linux and macOS only".into());
    }
    let areas = soak_areas::select(&opts.only, &opts.skip)?;
    let mut env = Env::new(opts, "soak")?;
    let mut result = SoakResult::default();
    let o = run_case("soak", |steps, notes| {
        soak(&mut env, &areas, minutes, steps, notes, &mut result)
    });
    let red = run_case("redaction", |_, notes| {
        super::flows::redaction_check(&env, notes)
    });
    super::report(&env, "F-03a soak", &[o, red], &result.markdown)?;
    if !result.pass {
        return Err("the soak failed (see the report)".into());
    }
    if !opts.keep {
        for p in ["soak/project", "soak-lab/project"] {
            let _ = super::remove_dir(&env.work.join(p));
        }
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

/// One IDE under the soak.
struct Ide {
    name: &'static str,
    app: App,
    spec: AppSpec,
    project: PathBuf,
    plan: Plan,
    marks: PathBuf,
    long_shell: Option<u64>,
    cancelled: u32,
    /// Its own Xvfb (the lab's), kept alive with it.
    _xvfb: Option<Xvfb>,
    x_pid: Option<u32>,
}

/// A git identity for the soak's commits (never the user's).
fn gitconfig(dir: &Path) -> Res<PathBuf> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let p = dir.join("gitconfig");
    std::fs::write(
        &p,
        "[user]\n\tname = Iridis Soak\n\temail = soak@example.invalid\n[commit]\n\tgpgsign = false\n[core]\n\thooksPath = /dev/null\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(p)
}

fn tunables(spec: &mut AppSpec) {
    spec.env.push(("IRIDIS_TRUST_FOR_PERF".into(), "1".into()));
    if cfg!(target_os = "linux") {
        // glibc names its arenas, large blocks and stacks, for the breakdown (ADR 1060).
        let current = std::env::var("GLIBC_TUNABLES").ok();
        spec.env.push((
            "GLIBC_TUNABLES".into(),
            smaps::with_decorate(current.as_deref()),
        ));
    }
}

/// The main project: `phoenix-with-deps` copied, seeded, committed, with the other branch.
fn main_ide(env: &Env) -> Res<(AppSpec, PathBuf, Plan)> {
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
    let plan = soak_areas::seed_main(&project)?;
    git(&project, &["init", "-q", "-b", "main"])?;
    std::fs::write(
        project.join(".git/info/exclude"),
        "deps/\n_build/\n.expert/\n",
    )
    .map_err(|e| e.to_string())?;
    git(&project, &["add", "-A"])?;
    git(&project, &["commit", "-q", "-m", "fixture"])?;
    soak_areas::make_alt_branch(&project, &plan)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let mut spec = env.spec(
        "soak",
        vec![s(&project), s(&project.join(soak_areas::ROTATION[0].0))],
        &project,
    );
    tunables(&mut spec);
    let gc = gitconfig(&dir)?;
    spec.env.push(("GIT_CONFIG_GLOBAL".into(), s(&gc)));
    spec.env.push(("GIT_CONFIG_NOSYSTEM".into(), "1".into()));
    Ok((spec, project, plan))
}

/// The lab project: the `library` fixture copied with the debugged test, committed.
fn lab_ide(env: &Env) -> Res<(AppSpec, PathBuf)> {
    let dir = env.work.join("soak-lab");
    let project = dir.join("project");
    copy_tree(
        &crate::util::root().join("fixtures").join("library"),
        &project,
        false,
    )?;
    env.canaries.seed_project(&project)?;
    soak_areas::seed_lab(&project)?;
    super::git_init(&project)?;
    let project = std::fs::canonicalize(&project).map_err(|e| e.to_string())?;
    let mut spec = env.spec(
        "soak-lab",
        vec![s(&project), s(&project.join(soak_areas::DEBUG_TEST))],
        &project,
    );
    tunables(&mut spec);
    // Its own cache folder, so its Expert builds its engine there. Two Experts starting
    // together on one cache (`~/.cache/expert`) raced: one engine build failed with
    // "could not read file stats … consolidated/Elixir.Enumerable.beam", and that IDE ran
    // without Expert's engine until Refresh Project (ADR 1171; upstream).
    let cache = dir.join("cache");
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    spec.env.push(("XDG_CACHE_HOME".into(), s(&cache)));
    Ok((spec, project))
}

fn wait_ready(a: &mut App, project: &Path) -> Res<()> {
    let root = s(project);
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
    )
    .map(drop)
}

/// What the sampler thread reads, per IDE.
struct Probe {
    name: &'static str,
    pid: u32,
    state_path: PathBuf,
    x_pid: Option<u32>,
    samples: Vec<Sample>,
    seen: Vec<procs::Proc>,
    /// The mappings at the first sample after the warm-up and at the last (ADR 1060).
    maps_from: Option<Breakdown>,
    maps_to: Option<Breakdown>,
}

impl Probe {
    fn sample(&mut self, t0: Instant, warm: Duration, cycle: u32, area: &'static str) {
        super::track_descendants(self.pid, &mut self.seen);
        let u = procs::usage(self.pid);
        let kids = procs::descendants(self.pid);
        let kids_rss: u64 = kids
            .iter()
            .filter_map(|k| procs::usage(k.pid).rss_kib)
            .sum();
        let st: Option<Value> = std::fs::read_to_string(&self.state_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let probe = |k: &str| st.as_ref().and_then(|st| st["usage"][k].as_u64());
        let maps = Breakdown::read(self.pid);
        let by_kind = maps.as_ref().map(|b| {
            let t = b.totals();
            Kind::ALL.map(|k| t[&k])
        });
        if let Some(b) = maps {
            if self.maps_from.is_none() && t0.elapsed() >= warm {
                self.maps_from = Some(b.clone());
            }
            self.maps_to = Some(b);
        }
        let smp = Sample {
            t_s: t0.elapsed().as_secs_f64(),
            cycle,
            area,
            rss_kib: u.rss_kib.unwrap_or(0),
            heap_kib: probe("heap_kib"),
            anon_kib: probe("anon_kib"),
            fds: u.fds.unwrap_or(0),
            threads: u.threads.unwrap_or(0),
            procs: kids.len(),
            procs_rss_kib: kids_rss,
            smaps: by_kind,
            hold: resources::read(self.pid),
            kids: Kids::of(&kids),
            x_rss_kib: self.x_pid.and_then(|p| procs::usage(p).rss_kib),
        };
        println!(
            "    sample {} t={:>6.0}s rss={:>7.1} MiB anon={} fds={} watches={} threads={} children={} ({:.0} MiB)",
            self.name,
            smp.t_s,
            smp.rss_kib as f64 / 1024.0,
            smp.anon_kib.map_or_else(
                || "-".to_owned(),
                |h| format!("{:.1} MiB", h as f64 / 1024.0)
            ),
            smp.fds,
            smp.hold.as_ref().map_or(0, |h| h.watches),
            smp.threads,
            smp.procs,
            smp.procs_rss_kib as f64 / 1024.0
        );
        self.samples.push(smp);
    }
}

/// Where the driving thread is, for the samples.
#[derive(Default)]
struct Now {
    cycle: u32,
    area: &'static str,
}

fn soak(
    env: &mut Env,
    areas: &[Area],
    minutes: f64,
    steps: &mut Vec<String>,
    notes: &mut Vec<String>,
    result: &mut SoakResult,
) -> Res<()> {
    let main_areas: Vec<Area> = areas.iter().copied().filter(|a| !a.lab()).collect();
    let lab_areas: Vec<Area> = areas.iter().copied().filter(|a| a.lab()).collect();
    notes.push(format!(
        "areas: {}",
        areas
            .iter()
            .map(|a| a.name())
            .collect::<Vec<_>>()
            .join(", ")
    ));
    let total = Duration::from_secs_f64(minutes * 60.0);
    let warm = Duration::from_secs_f64((minutes * 60.0 * 0.2).max(if minutes >= 60.0 {
        300.0
    } else {
        0.0
    }));
    let mut ides: Vec<Ide> = Vec::new();
    if !main_areas.is_empty() {
        let (spec, project, plan) = main_ide(env)?;
        let app = App::start(&spec, 0)?;
        let marks = soak_areas::marks_dir(&spec.dir);
        std::fs::create_dir_all(&marks).map_err(|e| e.to_string())?;
        ides.push(Ide {
            name: "main",
            app,
            spec,
            project,
            plan,
            marks,
            long_shell: None,
            cancelled: 0,
            _xvfb: None,
            x_pid: env.xvfb_pid(),
        });
    }
    if !lab_areas.is_empty() {
        let (mut spec, project) = lab_ide(env)?;
        // Its own display: two windows on one X screen with no window manager would take
        // each other's keyboard focus.
        let xvfb = if env.display.is_some() && needs_xvfb() {
            let x = Xvfb::start()?;
            spec.display = Some(x.display.clone());
            Some(x)
        } else {
            None
        };
        let x_pid = xvfb.as_ref().map(Xvfb::pid);
        let app = App::start(&spec, 0)?;
        let marks = soak_areas::marks_dir(&spec.dir);
        std::fs::create_dir_all(&marks).map_err(|e| e.to_string())?;
        ides.push(Ide {
            name: "lab",
            app,
            spec,
            project,
            plan: Plan::default(),
            marks,
            long_shell: None,
            cancelled: 0,
            _xvfb: xvfb,
            x_pid,
        });
    }
    let t0 = Instant::now();
    let now = Arc::new(Mutex::new(Now::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let mut probes: Vec<Probe> = ides
        .iter()
        .map(|i| Probe {
            name: i.name,
            pid: i.app.pid,
            state_path: i.spec.state_path(),
            x_pid: i.x_pid,
            samples: Vec::new(),
            seen: Vec::new(),
            maps_from: None,
            maps_to: None,
        })
        .collect();
    let mut errors: Vec<String> = Vec::new();
    let mut passes: Vec<Pass> = Vec::new();
    let mut ends: Vec<CycleEnd> = Vec::new();
    let mut cycles = 0u32;
    let r = (|| -> Res<()> {
        for ide in &mut ides {
            wait_ready(&mut ide.app, &ide.project)?;
        }
        let sampler = {
            let (now, stop) = (now.clone(), stop.clone());
            let mut probes = std::mem::take(&mut probes);
            std::thread::spawn(move || {
                let mut last = Instant::now() - SAMPLE_EVERY;
                while !stop.load(Ordering::Acquire) {
                    if last.elapsed() >= SAMPLE_EVERY {
                        last = Instant::now();
                        let (cycle, area) = {
                            let n = now.lock().unwrap_or_else(|e| e.into_inner());
                            (n.cycle, n.area)
                        };
                        for p in &mut probes {
                            p.sample(t0, warm, cycle, area);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                probes
            })
        };
        let driven = (|| -> Res<()> {
            while t0.elapsed() < total {
                cycles += 1;
                for ide in &mut ides {
                    let list = if ide.name == "main" {
                        &main_areas
                    } else {
                        &lab_areas
                    };
                    for &area in list {
                        {
                            let mut n = now.lock().unwrap_or_else(|e| e.into_inner());
                            n.cycle = cycles;
                            n.area = area.name();
                        }
                        ide.app
                            .step(&format!("cycle {cycles}: {} ({})", area.name(), ide.name));
                        let pid = ide.app.pid;
                        let before = measure(pid, t0);
                        let started = Instant::now();
                        let mut ctx = Ctx {
                            project: &ide.project,
                            marks: &ide.marks,
                            cycle: cycles,
                            plan: &ide.plan,
                            cancelled: ide.cancelled,
                            long_shell: ide.long_shell,
                        };
                        let r = soak_areas::run(area, &mut ide.app, &mut ctx);
                        ide.cancelled = ctx.cancelled;
                        ide.long_shell = ctx.long_shell;
                        r.map_err(|e| format!("cycle {cycles}, {}: {e}", area.name()))?;
                        let secs = started.elapsed().as_secs_f64();
                        // A grace for the area's children to be reaped.
                        let deadline = Instant::now() + Duration::from_secs(15);
                        while procs::descendants(pid).len() > before.kids
                            && Instant::now() < deadline
                        {
                            std::thread::sleep(Duration::from_millis(250));
                        }
                        passes.push(Pass {
                            ide: ide.name,
                            area,
                            cycle: cycles,
                            secs,
                            before,
                            after: measure(pid, t0),
                        });
                        if !ide.app.running() {
                            return Err(format!("the {} IDE exited", ide.name));
                        }
                    }
                }
                {
                    let mut n = now.lock().unwrap_or_else(|e| e.into_inner());
                    n.area = "idle";
                }
                // Idle at the cycle's end, then each IDE's children and holdings.
                let idle_end = Instant::now() + Duration::from_secs(20);
                while Instant::now() < idle_end {
                    for ide in &mut ides {
                        if !ide.app.running() {
                            return Err(format!("the {} IDE exited during the soak", ide.name));
                        }
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                for ide in &ides {
                    ends.push(CycleEnd {
                        ide: ide.name,
                        cycle: cycles,
                        m: measure(ide.app.pid, t0),
                    });
                }
            }
            Ok(())
        })();
        stop.store(true, Ordering::Release);
        probes = sampler.join().map_err(|_| "the sampler thread panicked")?;
        driven
    })();
    stop.store(true, Ordering::Release);
    if let Err(e) = &r {
        errors.push(e.clone());
        for ide in &mut ides {
            let shot = ide.spec.dir.join("failure.png");
            let d = ide.spec.display.clone();
            ide.app.screenshot(d.as_deref(), &shot);
        }
    }
    for ide in &mut ides {
        // Work still running at the end is ended by the quit (ADR 1250 asks first).
        let quit = ide
            .app
            .quit_answering(MIN)
            .map_err(|e| e.to_string())
            .and_then(|(st, q)| {
                if let Some(q) = q {
                    println!("  {}: quit asked {q:?}; answered Quit", ide.name);
                }
                if st.success() {
                    Ok(())
                } else {
                    Err(format!("exit {st}"))
                }
            });
        if let Err(e) = quit {
            errors.push(format!("{} quit: {e}", ide.name));
        }
        let mut seen = ide.app.seen.clone();
        for p in probes.iter().filter(|p| p.name == ide.name) {
            for q in &p.seen {
                if !seen.iter().any(|x| x.pid == q.pid) {
                    seen.push(q.clone());
                }
            }
        }
        if let Err(e) = check_reaped(&seen, Duration::from_secs(10)) {
            errors.push(format!("{}: {e}", ide.name));
        }
        let status = git(&ide.project, &["status", "--porcelain"]).unwrap_or_default();
        if !status.trim().is_empty() {
            errors.push(format!(
                "{}: changes left on disk at the end: {}",
                ide.name,
                status.trim()
            ));
        }
        steps.extend(ide.app.steps.iter().map(|l| format!("[{}] {l}", ide.name)));
    }
    let dir = env.work.join("soak");
    let _ = std::fs::create_dir_all(&dir);
    let mut md = String::new();
    let cancelled: u32 = ides.iter().map(|i| i.cancelled).sum();
    let _ = writeln!(
        md,
        "\n## Soak result\n\n- duration {:.1} min, {cycles} cycles ({cancelled} test runs cancelled), \
         samples every {} s, warm-up {:.0} s, load {:?}\n- areas: {}",
        t0.elapsed().as_secs_f64() / 60.0,
        SAMPLE_EVERY.as_secs(),
        warm.as_secs_f64(),
        super::load_average(),
        areas
            .iter()
            .map(|a| a.name())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut summary = Vec::new();
    for p in &probes {
        let ide_ends: Vec<&CycleEnd> = ends.iter().filter(|e| e.ide == p.name).collect();
        let ide_passes: Vec<&Pass> = passes.iter().filter(|x| x.ide == p.name).collect();
        let suffix = if p.name == "main" { "" } else { "-lab" };
        let j = judge(p, &ide_ends, warm.as_secs_f64(), &mut errors);
        write_csvs(&dir, suffix, p);
        let _ = write!(md, "{}", j.md);
        md.push_str(&area_table(&ide_passes, warm.as_secs_f64()));
        summary.push(format!("{}: {}", p.name, j.note));
    }
    write_areas_csv(&dir, &passes);
    write_cycles_csv(&dir, &ends);
    let _ = writeln!(
        md,
        "\nSamples: `{}` (main), `samples-lab.csv`; per area `areas.csv`; cycle ends `cycles.csv`",
        dir.join("samples.csv").display()
    );
    if !errors.is_empty() {
        let _ = writeln!(md, "\n**Failures:**\n");
        for e in &errors {
            let _ = writeln!(md, "- {e}");
        }
    }
    notes.push(format!("{cycles} cycles; {}", summary.join("; ")));
    result.pass = errors.is_empty();
    result.markdown = md;
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// A count read from a [`Meas`].
type Count = fn(&Meas) -> i64;

struct Judged {
    md: String,
    note: String,
}

/// Judges one IDE's samples and cycle ends; failures go to `errors`.
fn judge(p: &Probe, ends: &[&CycleEnd], warm_s: f64, errors: &mut Vec<String>) -> Judged {
    let samples = &p.samples;
    let after: Vec<&Sample> = samples.iter().filter(|x| x.t_s >= warm_s).collect();
    let slope = |f: &dyn Fn(&Sample) -> f64| -> f64 {
        let pts: Vec<(f64, f64)> = after.iter().map(|x| (x.t_s, f(x))).collect();
        slope_per_hour(&pts)
    };
    // A series only some samples have (the probe's file being rewritten can miss one; the
    // holdings are Linux-only): from those that have it, when at least 6 do.
    let opt = |f: &dyn Fn(&Sample) -> Option<f64>| {
        let pts: Vec<(f64, f64)> = after
            .iter()
            .filter_map(|x| f(x).map(|v| (x.t_s, v)))
            .collect();
        (pts.len() >= 6).then(|| slope_per_hour(&pts))
    };
    let mib = |k: u64| k as f64 / 1024.0;
    let rss_h = slope(&|x| mib(x.rss_kib));
    let fds_h = slope(&|x| x.fds as f64);
    let thr_h = slope(&|x| x.threads as f64);
    let kids_h = slope(&|x| mib(x.procs_rss_kib));
    let heap_h = opt(&|x| x.heap_kib.map(mib));
    let anon_h = opt(&|x| x.anon_kib.map(mib));
    let watches_h = opt(&|x| x.hold.as_ref().map(|h| h.watches as f64));
    let pty_h = opt(&|x| x.hold.as_ref().map(|h| h.fds.pty as f64));
    let x_h = opt(&|x| x.x_rss_kib.map(mib));
    let t = &THRESHOLDS;
    let linux = cfg!(target_os = "linux");
    let name = p.name;
    let mut judged: Vec<(String, f64, f64)> = vec![
        ("IDE RSS slope (MiB/h)".into(), rss_h, t.rss_mib_per_h),
        ("IDE handles slope (/h)".into(), fds_h, t.fds_per_h),
        ("IDE threads slope (/h)".into(), thr_h, t.threads_per_h),
    ];
    match anon_h {
        Some(h) if linux => judged.push((
            "IDE anonymous RSS slope (MiB/h)".into(),
            h,
            t.anon_mib_per_h,
        )),
        None if linux && samples.len() >= 6 => errors.push(format!(
            "{name}: no anonymous RSS from the probe: cannot judge it"
        )),
        _ => {}
    }
    // Descendants, watches and ptys at each cycle's end (after 20 s idle, the same point of
    // every cycle), from the first after the warm-up. A terminal pass holds a pty per open
    // tab while it runs: the 30 s samples catch some of those, so ptys and watches are
    // judged where every cycle is alike, and the samples' slopes are informational.
    let ends_after: Vec<&&CycleEnd> = ends.iter().filter(|e| e.m.t_s >= warm_s).collect();
    let end_slope = |f: &dyn Fn(&Meas) -> f64| -> Option<f64> {
        let pts: Vec<(f64, f64)> = ends_after.iter().map(|e| (e.m.t_s, f(&e.m))).collect();
        (pts.len() >= 3).then(|| slope_per_hour(&pts))
    };
    // The watch and pty slopes the run is judged on, for the summary line.
    let mut shown = (watches_h, pty_h);
    if linux {
        let at_ends = (
            end_slope(&|m| m.watches as f64),
            end_slope(&|m| m.pty as f64),
        );
        match (at_ends, watches_h, pty_h) {
            ((Some(w), Some(y)), _, _) => {
                shown = (Some(w), Some(y));
                judged.push((
                    "inotify watches at cycle ends, slope (/h)".into(),
                    w,
                    t.watches_per_h,
                ));
                judged.push((
                    "pty handles at cycle ends, slope (/h)".into(),
                    y,
                    t.pty_per_h,
                ));
            }
            // Fewer than 3 cycle ends after the warm-up (a short run of long cycles): the
            // samples' slopes.
            (_, Some(w), Some(y)) => {
                shown = (Some(w), Some(y));
                judged.push(("inotify watches slope (/h)".into(), w, t.watches_per_h));
                judged.push(("pty handles slope (/h)".into(), y, t.pty_per_h));
            }
            _ if samples.len() >= 6 => errors.push(format!(
                "{name}: no handle breakdown: cannot judge watches and ptys"
            )),
            _ => {}
        }
    }
    if samples.len() < 6 {
        errors.push(format!(
            "{name}: only {} samples: too short to judge",
            samples.len()
        ));
    }
    for (what, v, lim) in &judged {
        if v > lim {
            errors.push(format!("{name}: {what}: {v:.1} > {lim}"));
        }
    }
    // Descendants at each cycle's end, against the first after the warm-up.
    let base = ends_after.first().map(|e| e.m);
    let max_by = |f: &dyn Fn(&Meas) -> i64| ends_after.iter().map(|e| f(&e.m)).max();
    let mut kid_rows = Vec::new();
    if let Some(b) = base {
        let rows: [(&str, Count, i64); 4] = [
            ("all descendants", |m| m.kids as i64, t.extra_procs),
            ("shells", |m| m.by_kind.shell as i64, t.extra_of_a_kind),
            (
                "BEAMs (not Expert)",
                |m| m.by_kind.beam as i64,
                t.extra_of_a_kind,
            ),
            ("Expert", |m| m.by_kind.expert as i64, t.extra_of_a_kind),
        ];
        for (what, f, lim) in rows {
            let grew = max_by(&f).unwrap_or(0) - f(&b);
            if grew > lim {
                errors.push(format!(
                    "{name}: {what} at a cycle's end grew from {} to {} (> +{lim})",
                    f(&b),
                    max_by(&f).unwrap_or(0)
                ));
            }
            kid_rows.push((what, f(&b), max_by(&f).unwrap_or(0), lim));
        }
    }
    let mut md = String::new();
    let _ = writeln!(md, "\n### The {name} IDE\n");
    if let (Some(f), Some(l)) = (samples.first(), samples.last()) {
        let _ = writeln!(
            md,
            "- {} samples; IDE RSS {:.1} → {:.1} MiB (max {:.1}); handles {} → {}; threads {} → {}; \
             children {} → {} ({:.0} → {:.0} MiB)",
            samples.len(),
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
    let mut table = judged.clone();
    if let Some(h) = anon_h.filter(|_| !linux) {
        table.push((
            "IDE anonymous RSS slope (MiB/h, informational)".into(),
            h,
            f64::INFINITY,
        ));
    }
    if let Some(h) = heap_h {
        table.push((
            "IDE live heap slope (MiB/h, informational)".into(),
            h,
            f64::INFINITY,
        ));
    }
    table.push((
        "children RSS slope (MiB/h, informational)".into(),
        kids_h,
        f64::INFINITY,
    ));
    if let Some(h) = x_h {
        table.push((
            "X server RSS slope (MiB/h, informational)".into(),
            h,
            f64::INFINITY,
        ));
    }
    for (i, col) in Fds::COLUMNS.iter().enumerate() {
        if let Some(h) = opt(&|x| x.hold.as_ref().map(|h| h.fds.values()[i] as f64)) {
            table.push((format!("{col} slope (/h, informational)"), h, f64::INFINITY));
        }
    }
    md.push_str("\n| Series after warm-up | Slope | Threshold |\n|---|---:|---:|\n");
    for (what, v, lim) in &table {
        let _ = writeln!(md, "| {what} | {v:.2} | {lim} |");
    }
    // The second half alone: a series that is settling shows a smaller slope there.
    let end = samples.last().map_or(0.0, |x| x.t_s);
    let mid = warm_s + (end - warm_s) / 2.0;
    let half = |f: &dyn Fn(&Sample) -> Option<f64>| {
        let pts: Vec<(f64, f64)> = samples
            .iter()
            .filter(|x| x.t_s >= mid)
            .filter_map(|x| f(x).map(|v| (x.t_s, v)))
            .collect();
        (pts.len() >= 6).then(|| slope_per_hour(&pts))
    };
    let fmt = |v: Option<f64>| v.map_or_else(|| "–".to_owned(), |v| format!("{v:.1}"));
    let _ = writeln!(
        md,
        "\nSecond half (from {mid:.0} s): RSS {} MiB/h, anonymous {} MiB/h, handles {} /h, \
         watches {} /h, threads {} /h.",
        fmt(half(&|x| Some(mib(x.rss_kib)))),
        fmt(half(&|x| x.anon_kib.map(mib))),
        fmt(half(&|x| Some(x.fds as f64))),
        fmt(half(&|x| x.hold.as_ref().map(|h| h.watches as f64))),
        fmt(half(&|x| Some(x.threads as f64))),
    );
    if !kid_rows.is_empty() {
        md.push_str(
            "\n| At a cycle's end (after warm-up) | First | Max | Allowed growth |\n|---|---:|---:|---:|\n",
        );
        for (what, f, m, lim) in &kid_rows {
            let _ = writeln!(md, "| {what} | {f} | {m} | +{lim} |");
        }
    }
    // Each hour of a long run on its own (ADR 1060).
    let hours = per_hour(samples, warm_s);
    if hours.len() > 1 {
        md.push_str(
            "\n| Hour (after warm-up) | IDE RSS (MiB/h) | Anonymous (MiB/h) | Live heap (MiB/h) |\n\
             |---|---:|---:|---:|\n",
        );
        for h in &hours {
            let _ = writeln!(
                md,
                "| {:.0}–{:.0} s | {:.1} | {} | {} |",
                h.from_s,
                h.to_s,
                h.rss,
                fmt(h.anon),
                fmt(h.heap)
            );
        }
    }
    // Anonymous memory by kind of mapping (ADR 1060).
    let after_maps: Vec<&[u64; Kind::ALL.len()]> =
        after.iter().filter_map(|x| x.smaps.as_ref()).collect();
    if after_maps.len() >= 6 {
        md.push_str(
            "\n| Anonymous memory by kind (smaps, ADR 1060) | After warm-up | End | Slope (MiB/h) |\n|---|---:|---:|---:|\n",
        );
        for (i, k) in Kind::ALL.iter().enumerate() {
            let h = opt(&|x| x.smaps.map(|v| mib(v[i]))).unwrap_or(0.0);
            let (Some(f), Some(l)) = (after_maps.first(), after_maps.last()) else {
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
        if let (Some(a), Some(b)) = (&p.maps_from, &p.maps_to) {
            let _ = writeln!(md, "\nThread arenas: {} → {}.", a.arenas(), b.arenas());
        }
    }
    // Threads by name that grew.
    let first_hold = after.iter().find_map(|x| x.hold.as_ref());
    let last_hold = after.iter().rev().find_map(|x| x.hold.as_ref());
    if let (Some(a), Some(b)) = (first_hold, last_hold) {
        let grew = thread_growth(&a.threads, &b.threads);
        if !grew.is_empty() {
            md.push_str("\nThreads whose count grew after the warm-up: ");
            md.push_str(
                &grew
                    .iter()
                    .map(|(n, f, l)| format!("`{n}` {f} → {l}"))
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            md.push('\n');
        }
    }
    let note = format!(
        "RSS {rss_h:.1} MiB/h, anonymous {}, handles {fds_h:.1}/h, watches {}, ptys {}",
        anon_h.map_or_else(|| "–".to_owned(), |h| format!("{h:.1} MiB/h")),
        shown
            .0
            .map_or_else(|| "–".to_owned(), |h| format!("{h:.1}/h")),
        shown
            .1
            .map_or_else(|| "–".to_owned(), |h| format!("{h:.1}/h")),
    );
    Judged { md, note }
}

/// Thread names whose count grew from `a` to `b`: (name, from, to), largest growth first.
fn thread_growth(a: &BTreeMap<String, u64>, b: &BTreeMap<String, u64>) -> Vec<(String, u64, u64)> {
    let mut out: Vec<(String, u64, u64)> = b
        .iter()
        .filter_map(|(n, &l)| {
            let f = a.get(n).copied().unwrap_or(0);
            (l > f).then(|| (n.clone(), f, l))
        })
        .collect();
    out.sort_by_key(|(n, f, l)| (std::cmp::Reverse(l - f), n.clone()));
    out.truncate(10);
    out
}

/// The per-area table: mean change per pass after the warm-up, and the slope of the values
/// after each pass over the run.
fn area_table(passes: &[&Pass], warm_s: f64) -> String {
    let mut md = String::new();
    let mut by: BTreeMap<Area, Vec<&Pass>> = BTreeMap::new();
    for p in passes.iter().filter(|p| p.before.t_s >= warm_s) {
        by.entry(p.area).or_default().push(p);
    }
    if by.is_empty() {
        return md;
    }
    md.push_str(
        "\n| Area (after warm-up) | Passes | Mean time (s) | Δ anonymous (MiB) | Δ handles | Δ ptys | Δ watches | Δ threads | Δ children | Anonymous after it (MiB/h) | Handles after it (/h) |\n\
         |---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    for (area, ps) in &by {
        let n = ps.len() as f64;
        let mean = |f: &dyn Fn(&Pass) -> f64| ps.iter().map(|p| f(p)).sum::<f64>() / n;
        let d = |f: fn(&Meas) -> f64| mean(&|p| f(&p.after) - f(&p.before));
        let slope_after = |f: fn(&Meas) -> f64| {
            let pts: Vec<(f64, f64)> = ps.iter().map(|p| (p.after.t_s, f(&p.after))).collect();
            if pts.len() >= 3 {
                format!("{:.1}", slope_per_hour(&pts))
            } else {
                "–".to_owned()
            }
        };
        let _ = writeln!(
            md,
            "| {} | {} | {:.0} | {:+.1} | {:+.1} | {:+.1} | {:+.1} | {:+.1} | {:+.1} | {} | {} |",
            area.name(),
            ps.len(),
            mean(&|p| p.secs),
            d(|m| m.anon_kib as f64 / 1024.0),
            d(|m| m.fds as f64),
            d(|m| m.pty as f64),
            d(|m| m.watches as f64),
            d(|m| m.threads as f64),
            d(|m| m.kids as f64),
            slope_after(|m| m.anon_kib as f64 / 1024.0),
            slope_after(|m| m.fds as f64),
        );
    }
    md
}

fn write_csvs(dir: &Path, suffix: &str, p: &Probe) {
    let mut csv = String::from(
        "t_s,cycle,rss_kib,anon_kib,heap_kib,fds,threads,children,children_rss_kib,area,watches",
    );
    for c in Fds::COLUMNS.iter().chain(Kids::COLUMNS.iter()) {
        csv.push(',');
        csv.push_str(c);
    }
    csv.push_str(",x_rss_kib\n");
    let o = |v: Option<u64>| v.map_or_else(String::new, |h| h.to_string());
    for x in &p.samples {
        let _ = write!(
            csv,
            "{:.0},{},{},{},{},{},{},{},{},{},{}",
            x.t_s,
            x.cycle,
            x.rss_kib,
            o(x.anon_kib),
            o(x.heap_kib),
            x.fds,
            x.threads,
            x.procs,
            x.procs_rss_kib,
            x.area,
            o(x.hold.as_ref().map(|h| h.watches)),
        );
        for v in x.hold.as_ref().map(|h| h.fds.values()).unwrap_or_default() {
            let _ = write!(csv, ",{v}");
        }
        for v in x.kids.values() {
            let _ = write!(csv, ",{v}");
        }
        let _ = writeln!(csv, ",{}", o(x.x_rss_kib));
    }
    let _ = std::fs::write(dir.join(format!("samples{suffix}.csv")), &csv);
    if p.samples.iter().any(|x| x.smaps.is_some()) {
        let mut csv = String::from("t_s,cycle");
        for k in Kind::ALL {
            csv.push(',');
            csv.push_str(k.column());
        }
        csv.push('\n');
        for x in &p.samples {
            let _ = write!(csv, "{:.0},{}", x.t_s, x.cycle);
            for v in x.smaps.unwrap_or_default() {
                let _ = write!(csv, ",{v}");
            }
            csv.push('\n');
        }
        let _ = std::fs::write(dir.join(format!("smaps{suffix}.csv")), &csv);
    }
    if let (Some(a), Some(b)) = (&p.maps_from, &p.maps_to) {
        let _ = std::fs::write(
            dir.join(format!("smaps-growth{suffix}.txt")),
            smaps::growth(a, b, 40),
        );
    }
}

fn meas_cols(m: &Meas) -> String {
    format!(
        "{:.0},{},{},{},{},{},{},{},{},{}",
        m.t_s,
        m.anon_kib,
        m.fds,
        m.pty,
        m.watches,
        m.threads,
        m.kids,
        m.by_kind.shell,
        m.by_kind.beam,
        m.by_kind.expert
    )
}

const MEAS_COLS: &str = "t_s,anon_kib,fds,pty_fds,watches,threads,children,shells,beams,expert";

fn write_areas_csv(dir: &Path, passes: &[Pass]) {
    let before = MEAS_COLS.replace(',', ",before_");
    let after = MEAS_COLS.replace(',', ",after_");
    let mut csv = format!("ide,area,cycle,secs,before_{before},after_{after}\n");
    for p in passes {
        let _ = writeln!(
            csv,
            "{},{},{},{:.1},{},{}",
            p.ide,
            p.area.name(),
            p.cycle,
            p.secs,
            meas_cols(&p.before),
            meas_cols(&p.after)
        );
    }
    let _ = std::fs::write(dir.join("areas.csv"), csv);
}

fn write_cycles_csv(dir: &Path, ends: &[CycleEnd]) {
    let mut csv = format!("ide,cycle,{MEAS_COLS}\n");
    for e in ends {
        let _ = writeln!(csv, "{},{},{}", e.ide, e.cycle, meas_cols(&e.m));
    }
    let _ = std::fs::write(dir.join("cycles.csv"), csv);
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
    use std::collections::BTreeMap;

    use super::resources::{Fds, Holdings, Kids};
    use super::{CycleEnd, Meas, Probe, Sample, judge, per_hour, slope_per_hour, thread_growth};

    fn sample(t_s: f64, mib: f64, watches: u64, pty: u64) -> Sample {
        Sample {
            t_s,
            cycle: 0,
            area: "idle",
            rss_kib: (mib * 1024.0) as u64,
            heap_kib: Some(1024),
            anon_kib: Some((mib * 1024.0) as u64),
            fds: 40,
            threads: 70,
            procs: 0,
            procs_rss_kib: 0,
            smaps: None,
            hold: Some(Holdings {
                fds: Fds {
                    pty,
                    ..Fds::default()
                },
                watches,
                threads: BTreeMap::new(),
            }),
            kids: Kids::default(),
            x_rss_kib: None,
        }
    }

    fn probe(samples: Vec<Sample>) -> Probe {
        Probe {
            name: "main",
            pid: 0,
            state_path: "state.json".into(),
            x_pid: None,
            samples,
            seen: Vec::new(),
            maps_from: None,
            maps_to: None,
        }
    }

    #[test]
    fn hours_start_after_the_warm_up() {
        // Two hours of samples every 30 s: RSS +60 MiB/h in the first, flat in the second.
        let samples: Vec<Sample> = (0..240)
            .map(|i| {
                let t_s = f64::from(i) * 30.0;
                let mib = if t_s < 3600.0 { t_s / 60.0 } else { 60.0 };
                let mut s = sample(t_s, mib, 0, 0);
                s.anon_kib = None;
                s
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

    #[test]
    fn watches_and_ptys_that_settle_pass_and_a_steady_leak_fails() {
        if !cfg!(target_os = "linux") {
            return;
        }
        // 30 minutes of samples; warm-up 6 minutes. Watches fill to 800 in the first 5
        // minutes (the watcher's first walk) and stay: passes. ptys flat: passes.
        let settles: Vec<Sample> = (0..60)
            .map(|i| {
                let t = f64::from(i) * 30.0;
                sample(t, 200.0, (t / 300.0 * 800.0).min(800.0) as u64, 2)
            })
            .collect();
        let mut errors = Vec::new();
        judge(&probe(settles), &[], 360.0, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        // One pty left per 5-minute cycle (12/h) and a watch per sample (120/h): both fail.
        let leaks: Vec<Sample> = (0..60)
            .map(|i| {
                let t = f64::from(i) * 30.0;
                sample(t, 200.0, 800 + i as u64, 1 + (t / 300.0) as u64)
            })
            .collect();
        let mut errors = Vec::new();
        judge(&probe(leaks), &[], 360.0, &mut errors);
        assert!(
            errors.iter().any(|e| e.contains("pty handles"))
                && errors.iter().any(|e| e.contains("inotify watches")),
            "{errors:?}"
        );
    }

    #[test]
    fn ptys_and_watches_are_judged_at_cycle_ends_where_they_are_given() {
        if !cfg!(target_os = "linux") {
            return;
        }
        let end = |cycle: u32, t_s: f64, pty: u64, watches: u64| CycleEnd {
            ide: "main",
            cycle,
            m: Meas {
                t_s,
                pty,
                watches,
                ..Meas::default()
            },
        };
        // Samples taken while a terminal pass had its tabs open (12 ptys) land late in a
        // short run, and their slope is high; at every cycle's end the long shell's 3 are
        // all that is left: passes.
        let spiky: Vec<Sample> = (0..30)
            .map(|i| {
                let pty = if i == 11 || i == 25 || i == 28 { 12 } else { 3 };
                sample(f64::from(i) * 30.0, 200.0, 205, pty)
            })
            .collect();
        let flat: Vec<CycleEnd> = (1..10)
            .map(|c| end(c, f64::from(c) * 90.0, 3, 205))
            .collect();
        let refs: Vec<&CycleEnd> = flat.iter().collect();
        let mut errors = Vec::new();
        judge(&probe(spiky.clone()), &refs, 180.0, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        // Without cycle ends the same samples fail on their slope (the fallback).
        let mut errors = Vec::new();
        judge(&probe(spiky.clone()), &[], 180.0, &mut errors);
        assert!(
            errors.iter().any(|e| e.contains("pty handles slope")),
            "{errors:?}"
        );
        // A pty left behind at every cycle's end fails, however flat the samples.
        let leaking: Vec<CycleEnd> = (1..10)
            .map(|c| end(c, f64::from(c) * 90.0, 3 + u64::from(c), 205))
            .collect();
        let refs: Vec<&CycleEnd> = leaking.iter().collect();
        let mut errors = Vec::new();
        judge(&probe(spiky), &refs, 180.0, &mut errors);
        assert!(
            errors
                .iter()
                .any(|e| e.contains("pty handles at cycle ends")),
            "{errors:?}"
        );
    }

    #[test]
    fn children_of_a_kind_must_come_back_at_each_cycle_end() {
        let end = |cycle: u32, t_s: f64, shell: u64, beam: u64| CycleEnd {
            ide: "lab",
            cycle,
            m: Meas {
                t_s,
                kids: (shell + beam + 3) as usize,
                by_kind: Kids {
                    shell,
                    beam,
                    expert: 3,
                    ..Kids::default()
                },
                ..Meas::default()
            },
        };
        let samples: Vec<Sample> = (0..60)
            .map(|i| sample(f64::from(i) * 30.0, 200.0, 0, 0))
            .collect();
        // The first end is in the warm-up; after it an IEx VM is left at every cycle.
        let ends = [
            end(1, 300.0, 1, 5),
            end(2, 600.0, 1, 0),
            end(3, 900.0, 1, 1),
            end(4, 1200.0, 1, 2),
        ];
        let refs: Vec<&CycleEnd> = ends.iter().collect();
        let mut errors = Vec::new();
        judge(&probe(samples.clone()), &refs, 360.0, &mut errors);
        assert!(
            errors
                .iter()
                .any(|e| e.contains("BEAMs (not Expert) at a cycle's end grew from 0 to 2")),
            "{errors:?}"
        );
        // Back to the baseline each time: passes.
        let ends = [
            end(2, 600.0, 1, 0),
            end(3, 900.0, 1, 1),
            end(4, 1200.0, 1, 0),
        ];
        let refs: Vec<&CycleEnd> = ends.iter().collect();
        let mut errors = Vec::new();
        judge(&probe(samples), &refs, 360.0, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn grown_thread_names_are_listed_largest_first() {
        let m = |v: &[(&str, u64)]| -> BTreeMap<String, u64> {
            v.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect()
        };
        let g = thread_growth(
            &m(&[("Worker", 8), ("ide-fs-watch", 1)]),
            &m(&[("Worker", 8), ("ide-fs-watch", 2), ("term-reader", 4)]),
        );
        assert_eq!(
            g,
            vec![
                ("term-reader".to_owned(), 0, 4),
                ("ide-fs-watch".to_owned(), 1, 2)
            ]
        );
    }
}
