//! Job queue tests with a fake `mix` (Unix shell script; no Elixir needed). The real-Mix
//! lock test is in `tests/jobs.rs` (gated on a toolchain).

use super::*;
use crate::testutil::TempDir;

#[test]
fn build_roots_follow_mix_precedence() {
    let t = TempDir::new("jobs-root");
    let p = t.mkdir("proj");
    let none: Vec<(OsString, OsString)> = Vec::new();
    // Inherited MIX_BUILD_* variables would change the answers; the tests' environment
    // has none (checked rather than assumed).
    if std::env::var_os("MIX_BUILD_PATH").is_some() || std::env::var_os("MIX_BUILD_ROOT").is_some()
    {
        return;
    }
    let r = BuildRoot::resolve(&p, "dev", &none, None);
    assert_eq!(r.dir, p.join("_build/dev"));
    assert_eq!(r.mix_env, "dev");
    let env = vec![(OsString::from("MIX_BUILD_ROOT"), OsString::from("out"))];
    assert_eq!(
        BuildRoot::resolve(&p, "test", &env, None).dir,
        p.join("out/test")
    );
    let env = vec![(OsString::from("MIX_BUILD_PATH"), OsString::from("/abs/b"))];
    assert_eq!(
        BuildRoot::resolve(&p, "test", &env, None).dir,
        PathBuf::from("/abs/b")
    );
    assert_eq!(
        BuildRoot::resolve(&p, "dev", &none, Some(Path::new("custom/dev"))).dir,
        p.join("custom/dev")
    );
    // Two spellings of one project are one build root.
    let dotted = p.join("../proj");
    assert_eq!(BuildRoot::resolve(&dotted, "dev", &none, None), r);
}

#[cfg(unix)]
pub(crate) mod unix {
    use std::sync::Mutex as StdMutex;

    use super::*;
    use crate::env::HostEnv;
    use crate::toolchain::{LoginShell, Request, resolve};
    use crate::trust::TrustStore;

    /// `mix <task> [sleep=S] [exit=N] [secret=$VAR]`. `lockwait` prints Mix's lock message,
    /// then compiles after 0.4 s.
    const FAKE_MIX: &str = r#"#!/bin/sh
# The toolchain's PATH holds only the fake installation.
PATH="$PATH:/usr/bin:/bin"
task="$1"; [ $# -gt 0 ] && shift
if [ "$task" = lockwait ]; then
  # As Mix does: nothing on stdout before the message.
  echo "Waiting for lock on the build directory (held by process 4242)" >&2
  sleep 0.4
  echo "Compiling 1 file (.ex)"
fi
if [ "$task" = prompt ]; then
  # As Mix does when Hex is missing: a question, then the answer from stdin.
  printf 'Shall I install Hex? (if running non-interactively, use "mix local.hex --force") [Yn] '
  if read -r answer; then echo "answered=$answer"; exit 0; fi
  echo "** (Mix) Could not find an SCM for dependency :jason" >&2
  exit 1
fi
echo "task=$task env=$MIX_ENV dir=$(pwd)"
for a in "$@"; do
  case "$a" in
    sleep=*) sleep "${a#sleep=}" ;;
    exit=*) exit "${a#exit=}" ;;
  esac
done
exit 0
"#;

    pub(crate) struct Fx {
        pub(crate) _t: TempDir,
        pub(crate) project: PathBuf,
        pub(crate) store: TrustStore,
        pub(crate) token: TrustedProject,
        pub(crate) tc: Toolchain,
        pub(crate) sup: Supervisor,
    }

    pub(crate) fn fixture(tag: &str) -> Fx {
        let t = TempDir::new(tag);
        let otp = t.fake_otp("otp", "28.5.0.10", "16.4.0.9");
        let root = otp.parent().unwrap().to_owned();
        let probe = format!(
            "IRIDIS-PROBE-1\t1.20.5\t28\t28\t16.4.0.9\t28.5.0.10\t{}\ttrue",
            root.display()
        );
        let ex = t.fake_elixir("elixir", "1.20.5", Some(&probe));
        t.write_exec("elixir/bin/mix", FAKE_MIX);
        let project = t.mkdir("proj");
        let mut store = TrustStore::in_memory();
        let token = store.trust(&project, None).unwrap();
        let sup = Supervisor::new();
        let mut req = Request::trusted(&token);
        req.env = HostEnv::from_vars([
            ("PATH", std::env::join_paths([&ex, &otp]).unwrap()),
            ("HOME", t.path().join("home").into_os_string()),
        ]);
        req.login_shell = LoginShell::Never;
        let tc = resolve(&sup, &req);
        assert!(
            tc.command(ToolKind::Mix).is_some(),
            "{}",
            tc.diagnostic_text()
        );
        Fx {
            project: token.root().to_owned(),
            _t: t,
            store,
            token,
            tc,
            sup,
        }
    }

    const T: Duration = Duration::from_secs(20);

    fn events(rx: &Receiver<JobEvent>) -> Vec<JobEvent> {
        rx.try_iter().collect()
    }

    #[test]
    fn untrusted_or_revoked_runs_nothing() {
        let mut fx = fixture("jobs-g9");
        let before = fx.sup.spawn_attempts();
        let q = JobQueue::new(fx.sup.clone());
        // A toolchain resolved without trust hands out no commands.
        let untrusted = resolve(&fx.sup, &Request::untrusted(&fx.project));
        let e = q
            .submit(
                &fx.token,
                &untrusted,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap_err();
        assert!(matches!(e, SubmitError::Untrusted), "{e}");
        // A directory the token does not cover.
        let outside = std::env::temp_dir();
        let e = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &outside),
            )
            .unwrap_err();
        assert!(matches!(e, SubmitError::Untrusted));
        // Revoked.
        fx.store.revoke(&fx.project).unwrap().unwrap();
        assert!(matches!(
            q.submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Test, &fx.project)
            ),
            Err(SubmitError::Untrusted)
        ));
        assert!(matches!(
            q.reserve(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Test, &fx.project)
            ),
            Err(SubmitError::Untrusted)
        ));
        assert_eq!(fx.sup.spawn_attempts(), before, "nothing may run");
        assert!(q.jobs().is_empty() && q.records().is_empty());
    }

    #[test]
    fn one_job_per_build_root_in_order_with_records() {
        let fx = fixture("jobs-order");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let rx = q.subscribe();
        let req = |k: JobKind| JobRequest::new(k, &fx.project).source_version(7);
        let a = q
            .submit(&fx.token, &fx.tc, req(JobKind::Compile).args(["sleep=0.4"]))
            .unwrap();
        // Another build root (test env): runs alongside.
        let b = q
            .submit(
                &fx.token,
                &fx.tc,
                req(JobKind::Test).env("SECRET_TOKEN", "hunter2"),
            )
            .unwrap();
        let c = q
            .submit(&fx.token, &fx.tc, req(JobKind::Compile).args(["exit=3"]))
            .unwrap();
        let d = q.submit(&fx.token, &fx.tc, req(JobKind::DepsGet)).unwrap();
        assert!(matches!(a.state(), Some(JobState::Running { .. })));
        assert!(matches!(
            b.state(),
            Some(JobState::Running { .. } | JobState::Finished(_))
        ));
        assert_eq!(
            c.state(),
            Some(JobState::Queued {
                position: 1,
                behind: a.id()
            })
        );
        assert_eq!(
            d.state(),
            Some(JobState::Queued {
                position: 2,
                behind: a.id()
            })
        );
        let rc = c.wait(T).unwrap();
        let ra = a.wait(T).unwrap();
        let rd = d.wait(T).unwrap();
        let rb = b.wait(T).unwrap();
        assert!(ra.outcome.success() && rb.outcome.success() && rd.outcome.success());
        assert_eq!(
            rc.outcome,
            Outcome::Completed {
                exit: Some(ExitInfo::Code(3))
            }
        );
        // Order on the shared root: a ended before c started, c before d.
        assert!(ra.stopped <= rc.started.unwrap());
        assert!(rc.stopped <= rd.started.unwrap());
        assert!(
            rc.queue_wait >= Duration::from_millis(300),
            "{:?}",
            rc.queue_wait
        );
        assert_eq!(ra.queue_wait.as_millis() / 100, 0);
        // The record (§8.4).
        assert_eq!(rb.mix_env, "test");
        assert_eq!(ra.mix_env, "dev");
        assert_eq!(ra.build_root.dir, fx.project.join("_build/dev"));
        assert_eq!(rb.build_root.dir, fx.project.join("_build/test"));
        assert_eq!(ra.argv[1], "compile");
        assert_eq!(ra.argv[2], "sleep=0.4");
        assert!(ra.argv[0].to_string_lossy().ends_with("mix"));
        assert_eq!(ra.cwd, fx.project);
        assert_eq!(ra.source_version, Some(7));
        assert_eq!(ra.toolchain.elixir_version.as_deref(), Some("1.20.5"));
        assert!(ra.run_id.is_some() && ra.started.is_some());
        assert!(rb.env_names.iter().any(|n| n == "SECRET_TOKEN"));
        assert!(rb.env_names.iter().any(|n| n == "MIX_ENV"));
        let dbg = format!("{rb:?}");
        assert!(
            !dbg.contains("hunter2"),
            "a record must not hold values: {dbg}"
        );
        // Output is retained, and reaches the right job.
        let out = String::from_utf8(b.output(0).unwrap().bytes).unwrap();
        assert!(out.contains("task=test env=test"), "{out}");
        // Events: c and d were announced as queued, d moved up after a.
        let ev = events(&rx);
        let queued: Vec<(JobId, usize)> = ev
            .iter()
            .filter_map(|e| match e {
                JobEvent::Queued { id, position, .. } => Some((*id, *position)),
                _ => None,
            })
            .collect();
        assert!(
            queued.contains(&(c.id(), 1)) && queued.contains(&(d.id(), 2)),
            "{queued:?}"
        );
        assert!(queued.contains(&(d.id(), 1)), "{queued:?}");
        let finished = ev
            .iter()
            .filter(|e| matches!(e, JobEvent::Finished(_)))
            .count();
        assert_eq!(finished, 4);
        let n = q.counters();
        assert_eq!((n.submitted, n.queued, n.compile_redundant), (4, 2, 0));
        assert!(q.jobs().is_empty());
    }

    /// IEX-18: a Mix task that asks a question ("Shall I install Hex?") gets end-of-file
    /// at once, so the job ends instead of waiting on an answer nobody can give, and its
    /// output keeps Mix's question and its non-interactive advice for the user to read.
    #[test]
    fn a_prompting_task_ends_at_once_with_the_question_shown() {
        let fx = fixture("jobs-prompt");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let started = std::time::Instant::now();
        let h = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Task("prompt".into()), &fx.project),
            )
            .unwrap();
        let done = h.wait(T).expect("the job ends");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(!done.outcome.success());
        let all = String::from_utf8(h.output(0).unwrap().bytes).unwrap();
        assert!(
            all.contains("Shall I install Hex?") && all.contains("mix local.hex --force"),
            "{all}"
        );
        assert!(!all.contains("answered="), "{all}");
    }

    #[test]
    fn separate_streams_keep_stdout_and_stderr_apart() {
        let fx = fixture("jobs-streams");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let req =
            JobRequest::new(JobKind::Task("lockwait".into()), &fx.project).separate_streams(4096);
        let h = q.submit(&fx.token, &fx.tc, req).unwrap();
        assert!(h.wait(T).unwrap().outcome.success());
        let text = |o: Option<Output>| String::from_utf8(o.unwrap().bytes).unwrap();
        let out = text(h.stream_output(Stream::Stdout, 0));
        let err = text(h.stream_output(Stream::Stderr, 0));
        let all = text(h.output(0));
        assert!(
            out.contains("task=lockwait") && !out.contains("Waiting"),
            "{out}"
        );
        assert!(
            err.contains("Waiting for lock") && !err.contains("task="),
            "{err}"
        );
        assert!(all.contains("Waiting for lock") && all.contains("task=lockwait"));
        // Offsets are per stream.
        let next = h.stream_output(Stream::Stdout, 0).unwrap().next;
        assert!(
            h.stream_output(Stream::Stdout, next)
                .unwrap()
                .bytes
                .is_empty()
        );
        // Without the request, there are no separate streams.
        let plain = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap();
        plain.wait(T).unwrap();
        assert!(plain.stream_output(Stream::Stdout, 0).is_none());
        assert!(plain.output(0).is_some());
    }

    #[test]
    fn identical_queued_user_job_is_coalesced() {
        let fx = fixture("jobs-dedup");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let req = || JobRequest::new(JobKind::Compile, &fx.project);
        let a = q
            .submit(&fx.token, &fx.tc, req().args(["sleep=0.3"]))
            .unwrap();
        let b = q.submit(&fx.token, &fx.tc, req()).unwrap();
        let c = q.submit(&fx.token, &fx.tc, req()).unwrap();
        assert_eq!(b.id(), c.id());
        // A different command is a different job.
        let d = q
            .submit(&fx.token, &fx.tc, req().args(["--force"]))
            .unwrap();
        assert_ne!(d.id(), b.id());
        for h in [&a, &b, &d] {
            assert!(h.wait(T).unwrap().outcome.success());
        }
        assert_eq!(q.counters().coalesced, 1);
        assert_eq!(q.records().len(), 3);
    }

    #[test]
    fn waiting_for_mix_is_visible() {
        let fx = fixture("jobs-lock");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let rx = q.subscribe();
        let h = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Task("lockwait".into()), &fx.project),
            )
            .unwrap();
        let deadline = Instant::now() + T;
        let mut seen = None;
        while Instant::now() < deadline && seen.is_none() {
            if let Some(JobState::WaitingForMix { lock, held_by, .. }) = h.state() {
                seen = Some((lock, held_by));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(seen, Some((MixLock::Build, Some(4242))));
        let r = h.wait(T).unwrap();
        assert!(r.outcome.success());
        assert!(
            r.mix_lock_wait >= Duration::from_millis(300),
            "{:?}",
            r.mix_lock_wait
        );
        let ev = events(&rx);
        let i = ev
            .iter()
            .position(|e| {
                matches!(
                    e,
                    JobEvent::WaitingForMix {
                        held_by: Some(4242),
                        ..
                    }
                )
            })
            .expect("WaitingForMix event");
        assert!(
            ev[i..]
                .iter()
                .any(|e| matches!(e, JobEvent::Resumed { .. })),
            "{ev:?}"
        );
        assert_eq!(q.counters().mix_lock_waits, 1);
    }

    #[test]
    fn cancel_queued_and_running_jobs() {
        let fx = fixture("jobs-cancel");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let req = || JobRequest::new(JobKind::Compile, &fx.project);
        let a = q
            .submit(&fx.token, &fx.tc, req().args(["sleep=30"]))
            .unwrap();
        let b = q.submit(&fx.token, &fx.tc, req().args(["x"])).unwrap();
        b.cancel();
        let rb = b.wait(T).unwrap();
        assert_eq!(
            rb.outcome,
            Outcome::Cancelled {
                started: false,
                exit: None
            }
        );
        assert!(rb.run_id.is_none());
        let t0 = Instant::now();
        a.cancel();
        let ra = a.wait(T).unwrap();
        assert!(
            matches!(ra.outcome, Outcome::Cancelled { started: true, .. }),
            "{ra:?}"
        );
        assert!(t0.elapsed() < Duration::from_secs(5));
        // Nothing of the cancelled tree is left.
        let rec = fx
            .sup
            .audit()
            .iter()
            .find(|r| Some(r.run_id) == ra.run_id)
            .cloned()
            .unwrap();
        assert!(matches!(rec.state, ide_proc::JobState::Finished { .. }));
    }

    type Seen = Arc<StdMutex<Vec<Priority>>>;

    fn recorder(q: &JobQueue) -> (BackgroundId, Seen) {
        let seen: Seen = Arc::new(StdMutex::new(Vec::new()));
        let s = seen.clone();
        let id = q.add_background(Arc::new(move |p: Priority| s.lock().unwrap().push(p)));
        (id, seen)
    }

    #[test]
    fn expert_priority_follows_user_cpu_jobs() {
        let fx = fixture("jobs-prio");
        let q = JobQueue::with_policy(
            fx.sup.clone(),
            PriorityPolicy::Dynamic {
                during: Priority::Low,
            },
        );
        let (_, seen) = recorder(&q);
        // Not CPU work: no change.
        q.submit(
            &fx.token,
            &fx.tc,
            JobRequest::new(JobKind::DepsGet, &fx.project),
        )
        .unwrap()
        .wait(T)
        .unwrap();
        assert!(seen.lock().unwrap().is_empty());
        // Two user compiles back to back on one root, a test alongside: lowered once,
        // restored once after the last.
        let req = |k| JobRequest::new(k, &fx.project).args(["sleep=0.2"]);
        let a = q.submit(&fx.token, &fx.tc, req(JobKind::Compile)).unwrap();
        assert_eq!(*seen.lock().unwrap(), [Priority::Low]);
        assert_eq!(q.user_work_running(), 1);
        let b = q
            .submit(&fx.token, &fx.tc, req(JobKind::Compile).args(["2"]))
            .unwrap();
        let c = q.submit(&fx.token, &fx.tc, req(JobKind::Test)).unwrap();
        for h in [&a, &b, &c] {
            h.wait(T).unwrap();
        }
        assert_eq!(*seen.lock().unwrap(), [Priority::Low, Priority::Normal]);
        assert_eq!(q.user_work_running(), 0);
        // Warm-on-open and IDE jobs are not user work.
        q.submit(
            &fx.token,
            &fx.tc,
            JobRequest::new(JobKind::Compile, &fx.project).origin(Origin::WarmOnOpen),
        )
        .unwrap()
        .wait(T)
        .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[test]
    fn fixed_policy_lowers_at_registration_only() {
        let fx = fixture("jobs-fixed");
        let q = JobQueue::with_policy(
            fx.sup.clone(),
            PriorityPolicy::Fixed {
                level: Priority::Low,
            },
        );
        let (id, seen) = recorder(&q);
        assert_eq!(*seen.lock().unwrap(), [Priority::Low]);
        q.submit(
            &fx.token,
            &fx.tc,
            JobRequest::new(JobKind::Compile, &fx.project),
        )
        .unwrap()
        .wait(T)
        .unwrap();
        assert_eq!(*seen.lock().unwrap(), [Priority::Low]);
        q.remove_background(id);
        assert_eq!(
            JobQueue::new(fx.sup.clone()).priority_policy(),
            PriorityPolicy::auto()
        );
    }

    /// Nice value of `pid` (Linux), from `/proc/<pid>/stat` field 19.
    #[cfg(target_os = "linux")]
    fn nice(pid: u32) -> Option<i32> {
        let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        s.rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(16)?
            .parse()
            .ok()
    }

    #[test]
    fn warm_on_open_runs_lowered() {
        let fx = fixture("jobs-warm");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let h = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project)
                    .args(["sleep=0.5"])
                    .origin(Origin::WarmOnOpen),
            )
            .unwrap();
        let Some(JobState::Running { pid: Some(pid), .. }) = h.state() else {
            panic!("{:?}", h.state());
        };
        #[cfg(target_os = "linux")]
        assert_eq!(nice(pid), Some(10));
        let _ = pid;
        assert!(h.wait(T).unwrap().outcome.success());
        assert_eq!(
            q.counters().compile_redundant,
            0,
            "warm-on-open is excepted"
        );
    }

    #[test]
    fn compile_redundant_counts_unrequested_compiles() {
        let fx = fixture("jobs-redundant");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let ide = Origin::Ide {
            reason: "test: a compile nobody asked for",
        };
        // A user compile and an IDE deps.get are fine.
        for r in [
            JobRequest::new(JobKind::Compile, &fx.project),
            JobRequest::new(JobKind::DepsGet, &fx.project).origin(ide),
            JobRequest::new(JobKind::Format, &fx.project)
                .args(["--no-compile"])
                .origin(ide),
        ] {
            q.submit(&fx.token, &fx.tc, r).unwrap().wait(T).unwrap();
        }
        assert_eq!(q.counters().compile_redundant, 0);
        // An IDE-started compile is not.
        let r = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Task("phx.server".into()), &fx.project).origin(ide),
            )
            .unwrap()
            .wait(T)
            .unwrap();
        assert_eq!(r.origin, ide);
        assert_eq!(q.counters().compile_redundant, 1);
        // `mix format` may compile (formatter plugins), so an IDE-started one counts.
        q.submit(
            &fx.token,
            &fx.tc,
            JobRequest::new(JobKind::Format, &fx.project).origin(ide),
        )
        .unwrap()
        .wait(T)
        .unwrap();
        assert_eq!(q.counters().compile_redundant, 2);
        // The queue's own runs are known to the audit scan.
        assert!(q.scan_audit().is_empty());
        // A reservation's run is requested work.
        let mix = fx.tc.command(ToolKind::Mix).unwrap();
        let res = q
            .reserve(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Test, &fx.project),
            )
            .unwrap();
        assert!(res.wait_granted(T));
        let mut p = fx
            .token
            .spawn(&fx.sup, &mix.clone().args(["test"]).cwd(&fx.project))
            .unwrap();
        res.attach_run(p.run_id());
        let exit = p.wait().unwrap();
        res.finish(Some(exit));
        assert!(q.scan_audit().is_empty());
        let rec = q.records().into_iter().last().unwrap();
        assert_eq!(rec.argv[1], "test");
        assert!(rec.outcome.success());
        // A compile that bypassed the queue is found by the audit scan, once.
        let mut p = fx
            .token
            .spawn(&fx.sup, &mix.args(["compile"]).cwd(&fx.project))
            .unwrap();
        p.wait().unwrap();
        assert_eq!(q.scan_audit(), [p.run_id()]);
        assert!(q.scan_audit().is_empty());
        assert_eq!(q.counters().compile_redundant, 3);
        // Toolchain probes and other non-Mix runs never count.
        assert!(
            fx.sup
                .audit()
                .iter()
                .any(|r| r.argv.iter().any(|a| a == "-e")),
            "the resolution probe is in the audit log"
        );
    }

    #[test]
    fn reservation_queues_and_is_granted() {
        let fx = fixture("jobs-reserve");
        let q = JobQueue::with_policy(
            fx.sup.clone(),
            PriorityPolicy::Dynamic {
                during: Priority::Low,
            },
        );
        let (_, seen) = recorder(&q);
        let a = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.3"]),
            )
            .unwrap();
        let r = q
            .reserve(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Test, &fx.project).mix_env("dev"),
            )
            .unwrap();
        assert!(!r.is_granted());
        assert!(matches!(
            r.state(),
            Some(JobState::Queued { position: 1, .. })
        ));
        assert!(r.wait_granted(T));
        assert!(a.wait(T).unwrap().outcome.success());
        r.note_stderr_line("Waiting for lock on the build directory (held by process 9)");
        assert!(matches!(
            r.state(),
            Some(JobState::WaitingForMix {
                held_by: Some(9),
                ..
            })
        ));
        r.note_stderr_line("Compiling 2 files (.ex)");
        assert!(matches!(r.state(), Some(JobState::Running { .. })));
        let id = r.id();
        r.finish(Some(ExitInfo::Code(1)));
        let rec = q.records().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(
            rec.outcome,
            Outcome::Completed {
                exit: Some(ExitInfo::Code(1))
            }
        );
        // Lowered during the compile and the reservation, restored once after.
        assert_eq!(*seen.lock().unwrap(), [Priority::Low, Priority::Normal]);
        // Dropping an ungranted reservation withdraws it.
        let a = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.2"]),
            )
            .unwrap();
        let r = q
            .reserve(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap();
        let id = r.id();
        drop(r);
        a.wait(T).unwrap();
        let rec = q.records().into_iter().find(|x| x.id == id).unwrap();
        assert_eq!(
            rec.outcome,
            Outcome::Cancelled {
                started: false,
                exit: None
            }
        );
    }

    #[test]
    fn revocation_ends_the_projects_jobs() {
        let mut fx = fixture("jobs-revoke");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let req = |a: &str| JobRequest::new(JobKind::Compile, &fx.project).args([a]);
        let a = q.submit(&fx.token, &fx.tc, req("sleep=30")).unwrap();
        let b = q.submit(&fx.token, &fx.tc, req("x")).unwrap();
        let rev = fx.store.revoke(&fx.project).unwrap().unwrap();
        let stopping = q.revoke(&rev);
        let ra = a.wait(T).unwrap();
        let rb = b.wait(T).unwrap();
        assert_eq!(stopping, [ra.run_id.unwrap()]);
        assert_eq!(ra.outcome, Outcome::Revoked { started: true });
        assert_eq!(rb.outcome, Outcome::Revoked { started: false });
        // The revoked token's runs need no further stopping.
        assert!(rev.to_stop(&fx.sup.audit()).is_empty());
    }

    fn warm(fx: &Fx, args: &[&str]) -> JobRequest {
        JobRequest::new(JobKind::Compile, &fx.project)
            .args(args)
            .origin(Origin::WarmOnOpen)
    }

    #[test]
    fn user_jobs_overtake_queued_warm_jobs() {
        let fx = fixture("jobs-overtake");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let rx = q.subscribe();
        let a = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.4"]),
            )
            .unwrap();
        let w = q.submit(&fx.token, &fx.tc, warm(&fx, &["w"])).unwrap();
        let b = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["b"]),
            )
            .unwrap();
        // b went first in the queue, the warm job moved to 2nd.
        assert_eq!(
            b.state(),
            Some(JobState::Queued {
                position: 1,
                behind: a.id()
            })
        );
        assert_eq!(
            w.state(),
            Some(JobState::Queued {
                position: 2,
                behind: a.id()
            })
        );
        let (ra, rb, rw) = (a.wait(T).unwrap(), b.wait(T).unwrap(), w.wait(T).unwrap());
        assert!(ra.stopped <= rb.started.unwrap());
        assert!(rb.stopped <= rw.started.unwrap(), "{rb:?}\n{rw:?}");
        assert_eq!(rw.yields, 0);
        assert!(
            events(&rx).iter().any(|e| matches!(
                e,
                JobEvent::Queued { id, position: 2, .. } if *id == w.id()
            )),
            "the warm job's new position is announced"
        );
    }

    #[test]
    fn running_warm_job_is_requeued_for_a_user_compile() {
        let fx = fixture("jobs-requeue");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(WarmYield::Requeue);
        let rx = q.subscribe();
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=1"]))
            .unwrap();
        assert!(matches!(w.state(), Some(JobState::Running { .. })));
        let t0 = Instant::now();
        let u = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["u"]),
            )
            .unwrap();
        let ru = u.wait(T).unwrap();
        // The user's compile did not wait for the warm job's second.
        assert!(
            t0.elapsed() < Duration::from_millis(900),
            "{:?}",
            t0.elapsed()
        );
        assert!(ru.outcome.success());
        let rw = w.wait(T).unwrap();
        assert!(rw.outcome.success(), "the warm job ran again: {rw:?}");
        assert_eq!(rw.yields, 1);
        assert!(!rw.promoted);
        assert!(ru.stopped <= SystemTime::now());
        assert_eq!(q.counters().warm_yields, 1);
        let ev = events(&rx);
        let yielded = ev.iter().position(|e| {
            matches!(e, JobEvent::Yielded { id, to, requeued: true } if *id == w.id() && *to == u.id())
        });
        assert!(yielded.is_some(), "{ev:?}");
        // Two runs, both known to the queue (not counted as redundant compiles).
        let runs = fx
            .sup
            .audit()
            .iter()
            .filter(|r| r.argv.iter().any(|a| a == "sleep=1"))
            .count();
        assert_eq!(runs, 2);
        assert!(q.scan_audit().is_empty());
        assert_eq!(q.counters().compile_redundant, 0);
    }

    #[test]
    fn a_user_job_that_does_not_compile_always_requeues_the_warm_job() {
        let fx = fixture("jobs-requeue-deps");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(WarmYield::Wait);
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=1"]))
            .unwrap();
        let t0 = Instant::now();
        let d = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::DepsGet, &fx.project),
            )
            .unwrap();
        assert!(d.wait(T).unwrap().outcome.success());
        assert!(t0.elapsed() < Duration::from_millis(900));
        assert_eq!(w.wait(T).unwrap().yields, 1);
    }

    #[test]
    fn wait_and_unrestorable_promote_keep_the_warm_job_running() {
        for policy in [WarmYield::Wait, WarmYield::Promote] {
            let fx = fixture("jobs-wait");
            let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
            q.set_warm_yield(policy);
            let w = q
                .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=0.5"]))
                .unwrap();
            let u = q
                .submit(
                    &fx.token,
                    &fx.tc,
                    JobRequest::new(JobKind::Compile, &fx.project),
                )
                .unwrap();
            assert!(matches!(u.state(), Some(JobState::Queued { behind, .. }) if behind == w.id()));
            let (rw, ru) = (w.wait(T).unwrap(), u.wait(T).unwrap());
            assert!(rw.outcome.success() && ru.outcome.success());
            assert_eq!(rw.yields, 0);
            assert!(rw.stopped <= ru.started.unwrap());
            let promoted = policy == WarmYield::Promote && ide_proc::priority_restorable();
            assert_eq!(rw.promoted, promoted, "{policy:?}");
            assert_eq!(q.counters().warm_yields, u64::from(promoted));
        }
    }

    fn bounded(requeue_below_ms: u64, factor: u32) -> WarmYield {
        WarmYield::Bounded {
            requeue_below: Duration::from_millis(requeue_below_ms),
            factor,
        }
    }

    /// Submits a user compile `after` a pause; returns it and when it was submitted.
    fn user_compile_after(fx: &Fx, q: &JobQueue, after: Duration) -> (JobHandle, Instant) {
        std::thread::sleep(after);
        let t0 = Instant::now();
        let u = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap();
        (u, t0)
    }

    #[test]
    fn bounded_requeues_a_young_warm_job_at_once() {
        let fx = fixture("jobs-bounded-young");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(WarmYield::bounded());
        let rx = q.subscribe();
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=3"]))
            .unwrap();
        let (u, t0) = user_compile_after(&fx, &q, Duration::ZERO);
        let ru = u.wait(T).unwrap();
        let waited = t0.elapsed();
        assert!(ru.outcome.success());
        assert!(waited < Duration::from_millis(900), "{waited:?}");
        let rw = w.wait(T).unwrap();
        assert!(rw.outcome.success(), "{rw:?}");
        assert_eq!(rw.yields, 1);
        assert_eq!(q.counters().warm_yields, 1);
        assert!(events(&rx).iter().any(|e| matches!(
            e,
            JobEvent::Yielded { id, to, requeued: true } if *id == w.id() && *to == u.id()
        )));
    }

    #[test]
    fn bounded_waits_for_a_warm_job_that_ends_in_time() {
        let fx = fixture("jobs-bounded-ends");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        // Arrives after 0.5 s: the bound is 1.5 s more, and the warm job needs 1 s.
        q.set_warm_yield(bounded(100, 3));
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=1.5"]))
            .unwrap();
        let (u, _) = user_compile_after(&fx, &q, Duration::from_millis(500));
        let (rw, ru) = (w.wait(T).unwrap(), u.wait(T).unwrap());
        assert!(rw.outcome.success() && ru.outcome.success());
        assert_eq!(rw.yields, 0, "{rw:?}");
        assert!(rw.stopped <= ru.started.unwrap());
        assert_eq!(q.counters().warm_yields, 0);
    }

    #[test]
    fn bounded_requeues_a_warm_job_still_running_at_the_bound() {
        let fx = fixture("jobs-bounded-requeue");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        // Arrives after 0.5 s: the bound is 0.5 s more; the warm job needs 2.5 s.
        q.set_warm_yield(bounded(100, 1));
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=3"]))
            .unwrap();
        let (u, t0) = user_compile_after(&fx, &q, Duration::from_millis(500));
        let ru = u.wait(T).unwrap();
        let waited = t0.elapsed();
        assert!(ru.outcome.success());
        assert!(
            waited >= Duration::from_millis(450) && waited < Duration::from_millis(1400),
            "{waited:?}"
        );
        let rw = w.wait(T).unwrap();
        assert!(rw.outcome.success(), "{rw:?}");
        assert_eq!(rw.yields, 1);
        assert_eq!(q.counters().warm_yields, 1);
    }

    #[test]
    fn bounded_keeps_running_when_the_user_job_is_gone() {
        let fx = fixture("jobs-bounded-gone");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(bounded(100, 2));
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=2"]))
            .unwrap();
        let (u, _) = user_compile_after(&fx, &q, Duration::from_millis(300));
        u.cancel();
        assert!(matches!(
            u.wait(T).unwrap().outcome,
            Outcome::Cancelled { started: false, .. }
        ));
        let rw = w.wait(T).unwrap();
        assert!(rw.outcome.success(), "{rw:?}");
        assert_eq!(rw.yields, 0, "nothing to yield to at the bound");
        assert_eq!(q.counters().warm_yields, 0);
    }

    #[test]
    fn cancel_while_yielding_ends_the_warm_job() {
        let fx = fixture("jobs-yield-cancel");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(WarmYield::Requeue);
        let w = q
            .submit(&fx.token, &fx.tc, warm(&fx, &["sleep=5"]))
            .unwrap();
        let u = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.5"]),
            )
            .unwrap();
        // Requeued behind u; cancel it there.
        let t0 = Instant::now();
        while !matches!(w.state(), Some(JobState::Queued { .. })) {
            assert!(t0.elapsed() < T, "{:?}", w.state());
            std::thread::sleep(Duration::from_millis(5));
        }
        w.cancel();
        let rw = w.wait(T).unwrap();
        assert!(matches!(rw.outcome, Outcome::Cancelled { .. }), "{rw:?}");
        assert_eq!(rw.yields, 1);
        assert!(u.wait(T).unwrap().outcome.success());
    }

    #[test]
    fn start_hook_runs_right_before_each_start() {
        let fx = fixture("jobs-hook");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let hits = Arc::new(StdMutex::new(Vec::<usize>::new()));
        let base = fx.sup.audit().iter().count();
        let a = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.3"]),
            )
            .unwrap();
        let (h, sup) = (hits.clone(), fx.sup.clone());
        let b = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::DepsGet, &fx.project).before_start(StartHook::new(
                    move || h.lock().unwrap().push(sup.audit().iter().count()),
                )),
            )
            .unwrap();
        assert!(hits.lock().unwrap().is_empty(), "not before it starts");
        a.wait(T).unwrap();
        b.wait(T).unwrap();
        // Once, after a's spawn and before b's.
        assert_eq!(*hits.lock().unwrap(), [base + 1]);
    }

    #[test]
    fn a_running_warm_deps_get_is_never_stopped() {
        let fx = fixture("jobs-warm-deps");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        q.set_warm_yield(WarmYield::Requeue);
        let w = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::DepsGet, &fx.project)
                    .args(["sleep=0.4"])
                    .origin(Origin::WarmOnOpen),
            )
            .unwrap();
        let u = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap();
        let (rw, ru) = (w.wait(T).unwrap(), u.wait(T).unwrap());
        assert!(rw.outcome.success());
        assert_eq!(rw.yields, 0);
        assert!(rw.stopped <= ru.started.unwrap());
    }

    #[test]
    fn a_queued_warm_deps_get_keeps_its_place() {
        let fx = fixture("jobs-warm-deps-queued");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let a = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::DepsGet, &fx.project).args(["sleep=0.3"]),
            )
            .unwrap();
        let w = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::DepsGet, &fx.project)
                    .args(["w"])
                    .origin(Origin::WarmOnOpen),
            )
            .unwrap();
        let u = q
            .submit(
                &fx.token,
                &fx.tc,
                JobRequest::new(JobKind::Compile, &fx.project),
            )
            .unwrap();
        assert!(matches!(
            u.state(),
            Some(JobState::Queued { position: 2, .. })
        ));
        let (ra, rw, ru) = (a.wait(T).unwrap(), w.wait(T).unwrap(), u.wait(T).unwrap());
        assert!(ra.stopped <= rw.started.unwrap());
        assert!(rw.stopped <= ru.started.unwrap());
    }

    /// Hardening S (ADR 1200): Iridis's own Mix jobs (Credo, Dialyzer, compiles, deps,
    /// format) run with `ERL_CRASH_DUMP_SECONDS=0`, so a VM whose output pipes close when
    /// Iridis dies writes no `erl_crash.dump` into the project; a test run (the user's code)
    /// keeps OTP's default, and a value the user set wins. On main the Credo job had none.
    #[test]
    fn tool_jobs_write_no_crash_dump_and_test_runs_keep_the_default() {
        let fx = fixture("jobs-crash-dump");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let seconds = |req: JobRequest| {
            let job = q.prepare(&fx.token, &fx.tc, &req, true).unwrap();
            job.spec
                .unwrap()
                .get_env("ERL_CRASH_DUMP_SECONDS")
                .map(|v| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let zero = Some(Some("0".to_owned()));
        for kind in [
            JobKind::Task("credo".into()),
            JobKind::Task("dialyzer".into()),
            JobKind::Compile,
            JobKind::DepsGet,
            JobKind::DepsCompile,
            JobKind::Format,
        ] {
            let what = format!("{kind:?}");
            assert_eq!(seconds(JobRequest::new(kind, &fx.project)), zero, "{what}");
        }
        if std::env::var_os("ERL_CRASH_DUMP").is_none()
            && std::env::var_os("ERL_CRASH_DUMP_SECONDS").is_none()
        {
            assert_eq!(seconds(JobRequest::new(JobKind::Test, &fx.project)), None);
        }
        // The user's own choice, on the job, is kept.
        let mine = JobRequest::new(JobKind::Task("credo".into()), &fx.project)
            .env("ERL_CRASH_DUMP", "/elsewhere/dump");
        assert_eq!(seconds(mine), None);
        let mine =
            JobRequest::new(JobKind::Compile, &fx.project).env("ERL_CRASH_DUMP_SECONDS", "30");
        assert_eq!(seconds(mine), Some(Some("30".to_owned())));
    }

    /// Hardening W (ADR 1241): the line between Iridis's tooling and the user's code, over
    /// every job kind and the tasks Iridis runs. Iridis's own views and Mix's and Hex's
    /// maintenance tasks write no crash dump; a task the user picks or types (a migration, a
    /// generator, `run`, the server, their own task) is their program and keeps OTP's
    /// default, as `mix` in a terminal does. On main every task but `test` had none.
    #[test]
    fn user_chosen_mix_tasks_keep_the_crash_dump_and_tooling_writes_none() {
        if std::env::var_os("ERL_CRASH_DUMP").is_some()
            || std::env::var_os("ERL_CRASH_DUMP_SECONDS").is_some()
        {
            return; // the user's own setting wins everywhere
        }
        let fx = fixture("jobs-crash-dump-line");
        let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
        let seconds = |kind: JobKind| {
            let job = q
                .prepare(&fx.token, &fx.tc, &JobRequest::new(kind, &fx.project), true)
                .unwrap();
            job.spec
                .unwrap()
                .get_env("ERL_CRASH_DUMP_SECONDS")
                .map(|v| v.map(|v| v.to_string_lossy().into_owned()))
        };
        let zero = Some(Some("0".to_owned()));
        for kind in [
            JobKind::Compile,
            JobKind::DepsGet,
            JobKind::DepsCompile,
            JobKind::Format,
        ] {
            assert!(kind.is_tooling(), "{kind:?}");
        }
        for t in [
            "credo",
            "dialyzer",
            "phx.routes",
            "ecto.migrations",
            "compile",
            "deps.update",
            "deps.unlock",
            "deps.clean",
            "deps.tree",
            "hex.outdated",
            "local.hex",
            "format",
        ] {
            assert_eq!(seconds(JobKind::Task(t.into())), zero, "{t}");
        }
        assert_eq!(seconds(JobKind::Test), None);
        for t in [
            "test",
            "run",
            "ecto.migrate",
            "ecto.rollback",
            "ecto.reset",
            "ecto.setup",
            "phx.server",
            "phx.gen.live",
            "phx.gen.auth",
            "my_app.import_accounts",
            "credo.gen.config",
            "deps.compile.custom",
        ] {
            assert_eq!(seconds(JobKind::Task(t.into())), None, "{t}");
        }
    }
}
