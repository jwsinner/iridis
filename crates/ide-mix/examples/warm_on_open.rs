//! Time to first run with warm-on-open on and off (ticket C-08; docs/perf/c-08-c-13.md).
//!
//! A real Mix project is copied fresh for every run (cold: no `_build`; `--no-deps` also
//! removes `deps/`). At t = 0 the project "opens": optionally an Expert stand-in starts (a
//! `mix compile` into its own build path at the priority Expert gets on this machine, as
//! Expert's engine compiles the project), and with `on` warm-on-open starts. After the
//! orientation delay the user's first run is submitted through the job queue (`mix run -e`
//! for `run`, `mix test` for `test`) and the time until it finishes is measured.
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! # deps fetched once into a scratch HEX_HOME; every run is then offline:
//! HEX_HOME=/tmp/hex HEX_OFFLINE=1 cargo run -p ide-mix --example warm_on_open -- \
//!     <project with deps/> <scratch dir> [--reps N] [--delays 0,5,10,20] [--first run|test]
//!     [--envs dev[,test]] [--expert] [--no-deps] [--yield bounded|requeue|wait|promote]
//!     [--modes off,on]
//! ```
//!
//! Output: one line per run, then a summary per (mode, delay): median and range of
//! `first_run` (open → run finished) and `wait` (click → run finished).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ide_mix::jobs::{JobKind, JobQueue, JobRequest, WarmYield};
use ide_mix::project::files;
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::warm::{self, WarmSettings};
use ide_mix::{ToolKind, TrustStore};
use ide_proc::{Priority, StdioMode, StopOptions, Supervisor};

struct Args {
    base: PathBuf,
    scratch: PathBuf,
    reps: usize,
    delays: Vec<f64>,
    first: String,
    envs: Vec<String>,
    expert: bool,
    no_deps: bool,
    warm_yield: WarmYield,
    modes: Vec<bool>,
}

fn args() -> Args {
    let mut it = std::env::args().skip(1);
    let base = PathBuf::from(it.next().expect("project dir"));
    let scratch = PathBuf::from(it.next().expect("scratch dir"));
    let mut a = Args {
        base,
        scratch,
        reps: 3,
        delays: vec![0.0, 5.0, 10.0, 20.0],
        first: "run".into(),
        envs: vec!["dev".into()],
        expert: false,
        no_deps: false,
        warm_yield: WarmYield::auto(),
        modes: vec![false, true],
    };
    while let Some(k) = it.next() {
        let mut v = || it.next().expect("value");
        match k.as_str() {
            "--reps" => a.reps = v().parse().unwrap(),
            "--delays" => a.delays = v().split(',').map(|d| d.parse().unwrap()).collect(),
            "--first" => a.first = v(),
            "--envs" => a.envs = v().split(',').map(str::to_owned).collect(),
            "--expert" => a.expert = true,
            "--no-deps" => a.no_deps = true,
            "--yield" => {
                a.warm_yield = match v().as_str() {
                    "requeue" => WarmYield::Requeue,
                    "wait" => WarmYield::Wait,
                    "bounded" => WarmYield::bounded(),
                    "promote" => WarmYield::Promote,
                    o => panic!("--yield {o}"),
                }
            }
            "--modes" => {
                a.modes = v()
                    .split(',')
                    .map(|m| match m {
                        "on" => true,
                        "off" => false,
                        o => panic!("--modes {o}"),
                    })
                    .collect()
            }
            o => panic!("unknown argument {o}"),
        }
    }
    a
}

fn copy_dir(from: &Path, to: &Path, skip_deps: bool) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let name = e.file_name();
        if name == "_build" || (skip_deps && name == "deps") || name == ".expert" {
            continue;
        }
        let ty = e.file_type().unwrap();
        let dst = to.join(&name);
        if ty.is_dir() {
            copy_dir(&e.path(), &dst, false);
        } else if ty.is_file() {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

fn main() {
    let a = args();
    let sup = Supervisor::new();
    let mut results: Vec<(bool, f64, f64, f64, f64)> = Vec::new();
    println!(
        "first={} envs={:?} expert={} no_deps={} yield={:?} restorable={}",
        a.first,
        a.envs,
        a.expert,
        a.no_deps,
        a.warm_yield,
        ide_proc::priority_restorable()
    );
    for rep in 0..a.reps {
        for &delay in &a.delays {
            for &on in &a.modes {
                let dir = a.scratch.join(format!("warm-{rep}-{delay}-{on}"));
                let _ = std::fs::remove_dir_all(&dir);
                copy_dir(&a.base, &dir, a.no_deps);
                let r = one(&sup, &a, &dir, on, delay);
                println!(
                    "rep={rep} delay={delay:>4}s warm={:<3} first_run={:>6.2}s wait={:>6.2}s warm_done={}",
                    if on { "on" } else { "off" },
                    r.0,
                    r.1,
                    r.2.map_or("-".into(), |t| format!("{t:.2}s")),
                );
                results.push((on, delay, r.0, r.1, r.2.unwrap_or(f64::NAN)));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }
    println!("\nsummary (median [min–max] over {} reps)", a.reps);
    for &delay in &a.delays {
        for &on in &a.modes {
            let mut f: Vec<f64> = results
                .iter()
                .filter(|r| r.0 == on && r.1 == delay)
                .map(|r| r.2)
                .collect();
            let mut w: Vec<f64> = results
                .iter()
                .filter(|r| r.0 == on && r.1 == delay)
                .map(|r| r.3)
                .collect();
            f.sort_by(f64::total_cmp);
            w.sort_by(f64::total_cmp);
            println!(
                "delay={delay:>4}s warm={:<3} first_run={:.2}s [{:.2}–{:.2}] wait={:.2}s [{:.2}–{:.2}]",
                if on { "on" } else { "off" },
                f[f.len() / 2],
                f[0],
                f[f.len() - 1],
                w[w.len() / 2],
                w[0],
                w[w.len() - 1]
            );
        }
    }
}

/// One open → first run. Returns (open → run done, click → run done, open → warm done).
fn one(sup: &Supervisor, a: &Args, dir: &Path, on: bool, delay: f64) -> (f64, f64, Option<f64>) {
    let mut store = TrustStore::in_memory();
    let token = store.trust(dir, None).unwrap();
    let mut req = Request::trusted(&token);
    req.method = MethodConfig::Inherited;
    req.login_shell = LoginShell::Never;
    let tc = resolve(sup, &req);
    assert!(tc.is_usable(), "{}", tc.diagnostic_text());
    let model = files::detect(token.root());
    let queue = JobQueue::new(sup.clone());
    queue.set_warm_yield(a.warm_yield);

    let t0 = Instant::now();
    // Expert stand-in: its engine compiles the project into its own build directory, at the
    // priority the C-05 queue gives Expert here (Fixed Low on unprivileged Linux).
    let mut expert = a.expert.then(|| {
        let spec = tc
            .command(ToolKind::Mix)
            .unwrap()
            .args(["compile"])
            .cwd(token.root())
            .env("MIX_BUILD_PATH", token.root().join(".expert/_build/dev"))
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Null)
            .stderr(StdioMode::Null);
        let mut p = token.spawn(sup, &spec).unwrap();
        let _ = p.lower_priority(Priority::Low);
        p
    });
    let settings = WarmSettings {
        enabled: on,
        envs: a.envs.clone(),
        fetch_deps: true,
    };
    let run = warm::start(&queue, &token, &tc, &model, &settings);
    assert_eq!(
        run.is_some(),
        on,
        "warm-on-open starts exactly when enabled"
    );

    let click = t0 + Duration::from_secs_f64(delay);
    let mut warm_done = None;
    while Instant::now() < click {
        if warm_done.is_none() && run.as_ref().is_some_and(|r| r.report().finished) {
            warm_done = Some(t0.elapsed().as_secs_f64());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let t_click = Instant::now();
    let first = match a.first.as_str() {
        "test" => JobRequest::new(JobKind::Test, token.root()),
        _ => JobRequest::new(JobKind::Task("run".into()), token.root())
            .args(["-e", "IO.puts(\"iridis-first-run\")"]),
    };
    // Without warm-on-open the user's own run fetches deps first (as `mix` asks them to).
    if !on && a.no_deps {
        let h = queue
            .submit(&token, &tc, JobRequest::new(JobKind::DepsGet, token.root()))
            .unwrap();
        assert!(h.wait(Duration::from_secs(600)).unwrap().outcome.success());
    }
    let h = queue.submit(&token, &tc, first).unwrap();
    let rec = h.wait(Duration::from_secs(900)).unwrap();
    let done = Instant::now();
    eprintln!(
        "  first run: queue_wait {:.2}s mix_lock_wait {:.2}s ran {:.2}s",
        rec.queue_wait.as_secs_f64(),
        rec.mix_lock_wait.as_secs_f64(),
        rec.stopped
            .duration_since(rec.started.unwrap())
            .unwrap_or_default()
            .as_secs_f64()
    );
    if !rec.outcome.success() {
        let out = h.output(0).map(|o| o.bytes).unwrap_or_default();
        eprintln!("{}", String::from_utf8_lossy(&out));
        panic!("first run failed: {rec:?}");
    }
    if let Some(r) = &run {
        let rep = r.wait(Duration::from_secs(900));
        assert!(rep.finished);
        if warm_done.is_none() {
            warm_done = Some(t0.elapsed().as_secs_f64());
        }
        // Warm jobs that yielded.
        for (_, s) in &rep.steps {
            if let warm::StepResult::Ran(rec) = s
                && rec.yields > 0
            {
                eprintln!("  warm job {} yielded {} time(s)", rec.id, rec.yields);
            }
        }
    }
    if let Some(p) = expert.as_mut() {
        let _ = p.stop(StopOptions::with_grace(Duration::from_secs(1)));
    }
    assert_eq!(queue.counters().compile_redundant, 0);
    (
        done.duration_since(t0).as_secs_f64(),
        done.duration_since(t_click).as_secs_f64(),
        warm_done,
    )
}
