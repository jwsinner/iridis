//! C-05 job queue against a real Mix (ADR 0170 D4): a compile started outside the queue
//! (the user's CLI) holds the build lock, and the queue's compile shows "waiting for Mix"
//! until it gets it.
//!
//! Ignored by default (needs Elixir 1.18+ on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test jobs -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ide_mix::jobs::{JobEvent, JobKind, JobQueue, JobRequest, MixLock, PriorityPolicy};
use ide_mix::toolchain::{Request, resolve};
use ide_mix::{ToolKind, TrustStore};
use ide_proc::Supervisor;

const T: Duration = Duration::from_secs(120);

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs Elixir on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn cli_compile_holding_the_build_lock_shows_as_waiting_for_mix() {
    if std::env::var("IRIDIS_ELIXIR_TESTS").ok().as_deref() != Some("1") {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with a toolchain on PATH");
        return;
    }
    let dir = Dir(std::env::temp_dir().join(format!("iridis-jobs-lock-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(dir.0.join("lib")).unwrap();
    std::fs::write(
        dir.0.join("mix.exs"),
        "defmodule LockProbe.MixProject do\n  use Mix.Project\n  \
         def project, do: [app: :lock_probe, version: \"0.1.0\"]\nend\n",
    )
    .unwrap();
    // Compiling this module takes 4 s and tells the test when it has started (so the CLI
    // compile holds the build lock).
    std::fs::write(
        dir.0.join("lib/slow.ex"),
        "defmodule Slow do\n  File.write!(System.fetch_env!(\"LOCK_PROBE_MARKER\"), \"\")\n  \
         Process.sleep(4000)\n  def hi, do: :ok\nend\n",
    )
    .unwrap();
    let marker = dir.0.join("compiling");

    let mut store = TrustStore::in_memory();
    let token = store.trust(&dir.0, None).unwrap();
    let sup = Supervisor::new();
    let tc = resolve(&sup, &Request::trusted(&token));
    let mix = tc
        .command(ToolKind::Mix)
        .unwrap_or_else(|| panic!("{}", tc.diagnostic_text()));

    // The user's CLI compile, outside the queue.
    let mut cli = token
        .spawn(
            &sup,
            &mix.args(["compile"])
                .cwd(token.root())
                .env("LOCK_PROBE_MARKER", &marker),
        )
        .unwrap();
    let t0 = Instant::now();
    while !marker.exists() {
        assert!(t0.elapsed() < T, "the CLI compile never started");
        std::thread::sleep(Duration::from_millis(20));
    }

    let q = JobQueue::with_policy(sup.clone(), PriorityPolicy::Off);
    let rx = q.subscribe();
    let job = q
        .submit(
            &token,
            &tc,
            JobRequest::new(JobKind::Compile, token.root()).env("LOCK_PROBE_MARKER", &marker),
        )
        .unwrap();
    let rec = job.wait(T).unwrap();
    let cli_exit = cli.wait().unwrap();
    let events: Vec<JobEvent> = rx.try_iter().collect();
    assert_eq!(cli_exit, ide_proc::ExitInfo::Code(0), "CLI compile");
    assert!(rec.outcome.success(), "{rec:?}");
    let waited = events.iter().find_map(|e| match e {
        JobEvent::WaitingForMix { lock, held_by, .. } => Some((*lock, *held_by)),
        _ => None,
    });
    let (lock, held_by) = waited.unwrap_or_else(|| panic!("no WaitingForMix in {events:?}"));
    assert_eq!(lock, MixLock::Build);
    assert_eq!(held_by, Some(cli.pid()), "holder PID");
    // Once it has the lock this compile finds nothing to do (the CLI compiled everything) and
    // exits without printing, so `Finished` ends the wait; `Resumed` comes only with output.
    assert!(
        matches!(events.last(), Some(JobEvent::Finished(_))),
        "{events:?}"
    );
    assert!(rec.mix_lock_wait > Duration::from_millis(500), "{rec:?}");
    assert_eq!(q.counters().mix_lock_waits, 1);
    eprintln!(
        "waited {:?} for the CLI's build lock (held by {})",
        rec.mix_lock_wait,
        cli.pid()
    );
}
