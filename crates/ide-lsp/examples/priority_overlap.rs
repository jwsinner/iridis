//! C-05 acceptance experiment: a user test run overlapping an Expert recompile.
//!
//! For each trial it runs `mix test` through `ide_mix::jobs::JobQueue`:
//!
//! - `solo`: nothing else of the IDE runs;
//! - `off`: Expert starts with an empty build directory (a full engine build of the project
//!   and its deps) and the test starts once Expert's build is under way; no priority control;
//! - `low` / `idle`: the same, with Expert registered as the queue's background work under
//!   `PriorityPolicy::Fixed { level }` (what Linux without `CAP_SYS_NICE` uses) or, with
//!   `--dynamic`, `PriorityPolicy::Dynamic { during: level }` (lowered when the test starts,
//!   restored after; macOS, Windows, privileged Linux).
//!
//! Modes are interleaved trial by trial so machine-load drift spreads over all of them.
//! Prints one line per run and a summary (median, min, max). Needs a supported toolchain on
//! `PATH`, the cached Expert (or network), and a Phoenix project with fetched deps.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! cargo run --release -p ide-lsp --example priority_overlap -- <phoenix project> [trials] [modes] [--dynamic]
//! ```
//!
//! `modes` is a comma list of `solo,off,low,idle` (default all). Results and method:
//! `docs/perf/c-05-priority.md`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ide_lsp::{DownloadConsent, Event, ProvisionOptions, Session, SessionConfig, Status};
use ide_mix::jobs::{JobKind, JobQueue, JobRequest, PriorityPolicy};
use ide_mix::toolchain::{MethodConfig, Request};
use ide_proc::{Priority, Supervisor};

fn expert_cache() -> PathBuf {
    std::env::var_os("IRIDIS_EXPERT_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .expect("HOME");
            PathBuf::from(home).join(".cache/iridis-test/expert")
        })
}

fn load() -> String {
    std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_owned))
        .unwrap_or_else(|| "?".into())
}

struct Run {
    mode: String,
    test: Duration,
    /// CPU seconds Expert's process tree used while the test ran.
    expert_cpu: f64,
    /// Expert reported the end of a progress token (its build) before the test ended.
    build_done: bool,
    load: String,
}

/// What every run needs.
struct Ctx {
    sup: Supervisor,
    root: PathBuf,
    token: ide_mix::TrustedProject,
    tc: ide_mix::Toolchain,
}

/// One user test run through the queue; its wall time (spawn to exit).
fn run_test(cx: &Ctx, q: &JobQueue) -> Duration {
    let h = q
        .submit(&cx.token, &cx.tc, JobRequest::new(JobKind::Test, &cx.root))
        .expect("submit");
    let r = h.wait(Duration::from_secs(600)).expect("test finished");
    assert!(
        r.outcome.success(),
        "mix test failed: {:?}\n{}",
        r.outcome,
        String::from_utf8_lossy(&h.output(0).map(|o| o.bytes).unwrap_or_default())
    );
    r.stopped
        .duration_since(r.started.expect("started"))
        .unwrap_or_default()
}

fn overlap(cx: &Ctx, level: Option<Priority>, dynamic: bool) -> (Duration, f64, bool) {
    let _ = std::fs::remove_dir_all(cx.root.join(".expert"));
    let policy = match (level, dynamic) {
        (None, _) => PriorityPolicy::Off,
        (Some(l), false) => PriorityPolicy::Fixed { level: l },
        (Some(l), true) => PriorityPolicy::Dynamic { during: l },
    };
    let q = JobQueue::with_policy(cx.sup.clone(), policy);
    let expert = ProvisionOptions {
        cache_root: Some(expert_cache()),
        consent: DownloadConsent::Given,
        ..ProvisionOptions::default()
    };
    let (mut session, rx) =
        Session::start(&cx.sup, SessionConfig::new(&cx.root, cx.tc.clone(), expert))
            .expect("Expert starts");
    let bg = q.add_background(Arc::new(session.priority_handle()));
    let verbose = std::env::var_os("VERBOSE").is_some();
    // Wait until Expert's engine is compiling the project ("Building <app>" progress), then
    // 2 s more so its compile is in full swing.
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Event::Progress(p)) => {
                if verbose {
                    eprintln!(
                        "  progress {:?} {:?} {:?}",
                        p.title, p.message, p.percentage
                    );
                }
                if p.title.starts_with("Building") && !p.done {
                    break;
                }
            }
            Ok(Event::Status(Status::Failed(f))) => panic!("Expert failed: {f}"),
            _ => {}
        }
        assert!(
            Instant::now() < deadline,
            "Expert reported no build progress"
        );
    }
    std::thread::sleep(Duration::from_secs(2));
    let pgid = session.server_pid().expect("Expert runs");
    let cpu0 = tree_cpu(pgid);
    let t = run_test(cx, &q);
    let expert_cpu = tree_cpu(pgid) - cpu0;
    let mut build_done = false;
    while let Ok(e) = rx.try_recv() {
        if let Event::Progress(p) = e {
            if verbose {
                eprintln!(
                    "  progress {:?} {:?} {:?} done={}",
                    p.title, p.message, p.percentage, p.done
                );
            }
            build_done |= p.done && p.title.starts_with("Building");
        }
    }
    q.remove_background(bg);
    session.stop_and_wait(Duration::from_secs(10));
    (t, expert_cpu, build_done)
}

/// CPU seconds (user + system, including reaped children) of `root` and every live
/// descendant by parent PID (Linux; 0 elsewhere). Descendants, not the process group:
/// Expert's engine node runs in a session of its own (the BEAM's `erl_child_setup` calls
/// `setsid` for every port program).
fn tree_cpu(root: u32) -> f64 {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return 0.0;
    };
    let mut procs: Vec<(u32, u32, u64)> = Vec::new();
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(e.path().join("stat")) else {
            continue;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            continue;
        };
        let f: Vec<&str> = rest.split_whitespace().collect();
        // After ")": state(0) ppid(1) ... utime(11) stime(12) cutime(13) cstime(14)
        let ppid = f.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        let cpu = (11..=14)
            .filter_map(|i| f.get(i).and_then(|v| v.parse::<u64>().ok()))
            .sum();
        procs.push((pid, ppid, cpu));
    }
    let mut tree = vec![root];
    loop {
        let more: Vec<u32> = procs
            .iter()
            .filter(|(p, pp, _)| tree.contains(pp) && !tree.contains(p))
            .map(|(p, _, _)| *p)
            .collect();
        if more.is_empty() {
            break;
        }
        tree.extend(more);
    }
    let ticks: u64 = procs
        .iter()
        .filter(|(p, _, _)| tree.contains(p))
        .map(|(_, _, c)| c)
        .sum();
    ticks as f64 / 100.0 // USER_HZ
}

fn summary(runs: &[Run], mode: &str) -> Option<(f64, f64, f64)> {
    let mut v: Vec<f64> = runs
        .iter()
        .filter(|r| r.mode == mode)
        .map(|r| r.test.as_secs_f64())
        .collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some((v[v.len() / 2], v[0], v[v.len() - 1]))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = PathBuf::from(
        args.first()
            .expect("usage: <phoenix project> [trials] [modes]"),
    )
    .canonicalize()
    .expect("project");
    let trials: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5);
    let modes: Vec<String> = args
        .get(2)
        .filter(|s| !s.starts_with("--"))
        .map_or("solo,off,low,idle", String::as_str)
        .split(',')
        .map(str::to_owned)
        .collect();
    let dynamic = args.iter().any(|a| a == "--dynamic");
    let sup = Supervisor::new();
    let token = ide_mix::TrustStore::in_memory()
        .trust(&root, None)
        .expect("trust");
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    let tc = ide_mix::resolve(&sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    println!(
        "toolchain {}; restorable priority: {}; dynamic: {dynamic}; load {}",
        tc.summary(),
        ide_proc::priority_restorable(),
        load()
    );
    let cx = Ctx {
        sup,
        root,
        token,
        tc,
    };
    // Warm the test build once (not measured).
    let q0 = JobQueue::with_policy(cx.sup.clone(), PriorityPolicy::Off);
    run_test(&cx, &q0);
    let mut runs = Vec::new();
    for i in 0..trials {
        for m in &modes {
            let (test, expert_cpu, build_done) = match m.as_str() {
                "solo" => (run_test(&cx, &q0), 0.0, false),
                "off" => overlap(&cx, None, dynamic),
                "low" => overlap(&cx, Some(Priority::Low), dynamic),
                "idle" => overlap(&cx, Some(Priority::Idle), dynamic),
                other => panic!("unknown mode {other}"),
            };
            let r = Run {
                mode: m.clone(),
                test,
                expert_cpu,
                build_done,
                load: load(),
            };
            println!(
                "trial {} {:>5}: test {:.2} s; Expert CPU during it {:.1} s{}; load {}",
                i + 1,
                r.mode,
                r.test.as_secs_f64(),
                r.expert_cpu,
                if r.build_done {
                    " (a progress ended)"
                } else {
                    ""
                },
                r.load
            );
            runs.push(r);
        }
    }
    println!("\n| mode | median (s) | min | max | ÷ solo median |\n|---|---:|---:|---:|---:|");
    let solo = summary(&runs, "solo").map(|s| s.0);
    for m in &modes {
        if let Some((med, lo, hi)) = summary(&runs, m) {
            let ratio = solo.map_or("–".into(), |s| format!("{:.2}", med / s));
            println!("| {m} | {med:.2} | {lo:.2} | {hi:.2} | {ratio} |");
        }
    }
}
