//! C-13 fetch and rollback against real Mix and Hex (G14, G15 at the core level; W12 steps
//! 7–8), and C-15's removal (`mix deps.unlock --unused` in the same transaction). Hex resolves against a local repository built per test (`support/fake_hex.exs`:
//! generated packages, a registry signed with a fresh key) and served from 127.0.0.1
//! (`support/hex_server.rs`), with `hexpm` pointed at it in the test's own `HEX_HOME`.
//! Nothing talks to hex.pm.
//!
//! Ignored by default (needs Elixir 1.18+ with Hex on `PATH`):
//!
//! ```sh
//! . ~/.local/iridis-toolchains/env.sh
//! IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test fetch -- --ignored --nocapture --test-threads=2
//! ```

#[path = "support/hex_server.rs"]
mod hex_server;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hex_server::HexServer;
use ide_hex::fetch::{
    DepFile, DepTransaction, FetchError, FetchOutcome, RestoreError, RollbackState,
};
use ide_hex::lock::{MixLock, ProjectDeps};
use ide_hex::planner::{
    AddRequest, PlanOutcome, RemoveOutcome, TargetKind, clean_command, default_target,
    mix_command, plan_add, plan_remove, targets, unlock_command,
};
use ide_hex::usage::{Scope, dep_modules, find_usages, project_files};
use ide_hex::{Version, default_requirement};
use ide_mix::jobs::{JobKind, JobQueue, JobRequest, PriorityPolicy, SubmitError};
use ide_mix::project::probe::{self, ProbeOptions};
use ide_mix::toolchain::{LoginShell, MethodConfig, Request, resolve};
use ide_mix::{ProjectModel, ToolKind, Toolchain, TrustStore, TrustedProject};
use ide_proc::{ExitInfo, StdioMode, Supervisor};

const T: Duration = Duration::from_secs(120);

fn enabled() -> bool {
    let on = std::env::var("IRIDIS_ELIXIR_TESTS").is_ok_and(|v| v == "1");
    if !on {
        eprintln!("skipped: set IRIDIS_ELIXIR_TESTS=1 with Elixir and Hex on PATH");
    }
    on
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// Stubs for every package the copied fixtures declare, plus the packages tests add.
const PACKAGES: &[&str] = &[
    "jason@1.4.5",
    "plug@1.16.0",
    "credo@1.7.0",
    "iridis_fake_a@0.1.0",
    "iridis_fake_a@1.0.0",
    "iridis_fake_a@1.2.0",
    "iridis_fake_b@0.3.1:iridis_fake_a~> 1.0",
];

struct Env {
    dir: PathBuf,
    project: PathBuf,
    server: HexServer,
    hex_env: Vec<(OsString, OsString)>,
    sup: Supervisor,
    store: TrustStore,
    token: TrustedProject,
    tc: Toolchain,
    queue: JobQueue,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Env {
    /// A copy of fixture `fixture` (under `fixtures/`), trusted, with the local Hex
    /// repository running; `deps.get` already run once so later lock diffs show only the
    /// test's change.
    fn new(tag: &str, fixture: &str) -> Self {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hex-fetch-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("repo/public")).unwrap();
        let dir = ide_mix::trust::canonical_root(&dir).unwrap();
        let project = dir.join("project");
        copy_dir(&fixtures().join(fixture), &project);
        let server = HexServer::start(&dir.join("repo/public"));
        let hex_home = dir.join("hex-home");
        let hex_env: Vec<(OsString, OsString)> = vec![
            ("HEX_HOME".into(), hex_home.into_os_string()),
            // Update checks and API calls go to the local server too (404: ignored).
            ("HEX_BUILDS_URL".into(), server.url.clone().into()),
            ("HEX_API_URL".into(), format!("{}/api", server.url).into()),
            ("HEX_HTTP_TIMEOUT".into(), "30".into()),
        ];
        let sup = Supervisor::new();
        let mut store = TrustStore::in_memory();
        let token = store.trust(&dir, None).unwrap();
        let mut req = Request::trusted(&token);
        req.method = MethodConfig::Inherited;
        req.login_shell = LoginShell::Never;
        let tc = resolve(&sup, &req);
        assert!(tc.is_usable(), "{}", tc.diagnostic_text());
        let env = Self {
            project: token.root().join("project"),
            dir,
            server,
            hex_env,
            sup: sup.clone(),
            store,
            token,
            tc,
            queue: JobQueue::with_policy(sup, PriorityPolicy::Off),
        };
        env.build_repo();
        let first = env.mix(&env.project, &["deps.get"]);
        assert!(
            first.0 == ExitInfo::Code(0),
            "initial deps.get: {}",
            first.1
        );
        env
    }

    fn build_repo(&self) {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_hex.exs");
        let mut args: Vec<String> = vec![
            "run".into(),
            "--no-mix-exs".into(),
            script.display().to_string(),
            self.dir.join("repo").display().to_string(),
            self.server.url.clone(),
        ];
        args.extend(PACKAGES.iter().map(|s| (*s).to_owned()));
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (exit, out) = self.mix(&self.dir, &args);
        assert!(
            exit == ExitInfo::Code(0) && out.contains("fake-hex-ready"),
            "building the local Hex repository failed (is Hex installed? `mix local.hex`):\n{out}"
        );
    }

    /// `mix args…` in `cwd` with the test's Hex environment; (exit, stdout+stderr).
    fn mix(&self, cwd: &Path, args: &[&str]) -> (ExitInfo, String) {
        let mut spec = self
            .tc
            .command(ToolKind::Mix)
            .unwrap()
            .args(args)
            .cwd(cwd)
            .stdin(StdioMode::Null)
            .stdout(StdioMode::Piped)
            .stderr(StdioMode::Piped);
        for (k, v) in &self.hex_env {
            spec = spec.env(k, v);
        }
        let mut p = self.token.spawn(&self.sup, &spec).unwrap();
        let mut err = p.take_stderr().unwrap();
        let t = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut err, &mut s);
            s
        });
        let mut out = String::new();
        std::io::Read::read_to_string(&mut p.take_stdout().unwrap(), &mut out).unwrap();
        let exit = p.wait_timeout(T).unwrap().expect("mix timed out");
        out.push_str(&t.join().unwrap());
        (exit, out)
    }

    fn model(&self) -> ProjectModel {
        let mut store = TrustStore::in_memory();
        let token = store.trust(&self.project, None).unwrap();
        let mut req = Request::trusted(&token);
        req.method = MethodConfig::Inherited;
        req.login_shell = LoginShell::Never;
        let tc = resolve(&self.sup, &req);
        let opts = ProbeOptions {
            cache_dir: Some(self.dir.join("probe-cache")),
            ..ProbeOptions::default()
        };
        probe::run(&self.sup, &token, &tc, &opts).expect("probe")
    }

    /// Plans `package requirement` into `mix_exs` and starts a transaction with the edit
    /// applied to disk.
    fn add(&self, model: &ProjectModel, mix_exs: &Path, req: &AddRequest) -> DepTransaction {
        let text = std::fs::read_to_string(mix_exs).unwrap();
        let PlanOutcome::Edit(plan) = plan_add(&text, req).unwrap() else {
            panic!("expected an insertion");
        };
        let t = Instant::now();
        let mut tx = DepTransaction::begin(model, mix_exs).unwrap();
        eprintln!("snapshot (begin) {:?}", t.elapsed());
        tx.apply(&plan).unwrap();
        // The preview is exactly what was applied (W12 step 6, G14).
        let after = std::fs::read_to_string(mix_exs).unwrap();
        assert_eq!(after, plan.new_text);
        assert_eq!(&after[plan.preview.after_range.clone()], plan.preview.after);
        tx
    }

    fn fetch(&self, model: &ProjectModel, tx: DepTransaction) -> ide_hex::fetch::FetchJob {
        tx.fetch(
            &self.queue,
            &self.token,
            &self.tc,
            &mix_command(model),
            self.hex_env.clone(),
        )
        .map_err(|(_, e)| e)
        .unwrap()
    }
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap()
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn g14_add_to_an_umbrella_child_resolves_with_real_mix() {
    if !enabled() {
        return;
    }
    let env = Env::new("g14", "packages/umbrella");
    let model = env.model();
    assert!(model.umbrella);
    // Target: the child containing the current file; requirement: the hex.pm default.
    let ts = targets(&model);
    let current = env.project.join("apps/web/lib/web.ex");
    let mut req = AddRequest::new(
        "iridis_fake_a",
        default_requirement(&Version::parse("1.2.0").unwrap()),
    );
    assert_eq!(req.requirement, "~> 1.2");
    let i = default_target(&model, &ts, Some(&current), &req).expect("a default target");
    assert_eq!(ts[i].kind, TargetKind::UmbrellaChild);
    assert_eq!(ts[i].app.as_deref(), Some("web"));
    req.runtime = true;
    let web = ts[i].mix_exs.clone();
    let lock_path = env.project.join("mix.lock");
    let lock_before = read(&lock_path);

    let tx = env.add(&model, &web, &req);
    let job = env.fetch(&model, tx);
    let out = job.wait(T).unwrap();
    let FetchOutcome::Resolved(ok) = out else {
        panic!("{out:?}");
    };
    // The real command, from the umbrella root (children share its deps and lock).
    assert_eq!(ok.record.cwd, model.root);
    assert_eq!(ok.record.argv[1], "deps.get");
    assert!(ok.record.outcome.success());
    let output = String::from_utf8_lossy(&ok.output);
    assert!(output.contains("iridis_fake_a"), "{output}");
    // The real lock diff: exactly the new package, at the release the requirement picks.
    assert_eq!(
        ok.lock.before.as_deref().map(str::as_bytes),
        Some(&lock_before[..])
    );
    assert!(
        ok.lock.removed.is_empty() && ok.lock.changed.is_empty(),
        "{:?}",
        ok.lock
    );
    let added: Vec<(&str, Option<&str>)> = ok
        .lock
        .added
        .iter()
        .map(|e| (e.app.as_str(), e.version()))
        .collect();
    assert_eq!(added, [("iridis_fake_a", Some("1.2.0"))]);
    // The installed release is navigable: its source is in deps/ at the locked version.
    assert_eq!(ok.installed.len(), 1);
    let inst = &ok.installed[0];
    assert!(inst.present, "{inst:?}");
    assert_eq!(inst.dir, model.root.join("deps/iridis_fake_a"));
    let src = std::fs::read_to_string(inst.dir.join("lib/iridis_fake_a.ex")).unwrap();
    assert!(src.contains("def version, do: \"1.2.0\""), "{src}");
    // Mix agrees the project is consistent now.
    let (exit, out) = env.mix(&env.project, &["deps.get", "--check-locked"]);
    assert_eq!(exit, ExitInfo::Code(0), "{out}");

    // Non-literal deps fall back without editing (G14's last line).
    let cond = fixtures().join("packages/conditional/mix.exs");
    let before = read(&cond);
    let text = String::from_utf8(before.clone()).unwrap();
    assert!(matches!(
        plan_add(&text, &AddRequest::new("iridis_fake_a", "~> 1.2")).unwrap(),
        PlanOutcome::CopyOnly { .. }
    ));
    assert_eq!(read(&cond), before);
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn g15_failed_fetch_offers_restore_and_writes_nothing_by_itself() {
    if !enabled() {
        return;
    }
    let env = Env::new("fail", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    let (exs0, lock0) = (read(&exs), read(&lock));
    // No release matches: Hex's resolver fails.
    let tx = env.add(&model, &exs, &AddRequest::new("iridis_fake_a", "~> 9.0"));
    let edited = read(&exs);
    let mut out = env.fetch(&model, tx).wait(T).unwrap();
    let FetchOutcome::Failed(f) = &out else {
        panic!("{out:?}");
    };
    assert_eq!(
        f.record.outcome,
        ide_mix::jobs::Outcome::Completed {
            exit: Some(ExitInfo::Code(1))
        }
    );
    let output = String::from_utf8_lossy(&f.output);
    assert!(output.contains("version solving failed"), "{output}");
    let rb = out.rollback().unwrap();
    assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
    assert_eq!(rb.state(DepFile::MixLock), &RollbackState::Unchanged);
    assert!(rb.new_deps.is_empty() && rb.new_build.is_empty(), "{rb:?}");
    // Offered, not done: the files are as the operation left them (no silent rewrite).
    assert_eq!(read(&exs), edited);
    assert_eq!(read(&lock), lock0);
    let t = Instant::now();
    rb.refresh();
    let refresh = t.elapsed();
    let t = Instant::now();
    rb.restore(DepFile::MixExs).unwrap();
    let restore = t.elapsed();
    eprintln!("rollback: refresh {refresh:?}, restore mix.exs {restore:?}");
    assert_eq!(read(&exs), exs0);
    assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restored);
    assert!(matches!(
        rb.restore(DepFile::MixLock),
        Err(RestoreError::NotRestorable(RollbackState::Unchanged))
    ));
    assert_eq!(read(&lock), lock0);
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn g15_cancelled_fetch_offers_restore_and_lists_downloads() {
    if !enabled() {
        return;
    }
    let env = Env::new("cancel", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    let (exs0, lock0) = (read(&exs), read(&lock));
    // iridis_fake_b's tarball never arrives; iridis_fake_a's does.
    env.server.stall("/tarballs/iridis_fake_b");
    let tx = env.add(&model, &exs, &AddRequest::new("iridis_fake_b", "~> 0.3.1"));
    let job = env.fetch(&model, tx);
    assert!(
        env.server
            .wait_stalled("/tarballs/iridis_fake_b", Duration::from_secs(60)),
        "Mix never asked for the tarball: {:?}",
        env.server.log()
    );
    // Give Hex a moment to unpack the package that did arrive.
    let a = env.project.join("deps/iridis_fake_a");
    let t0 = Instant::now();
    while !a.is_dir() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    job.cancel();
    let mut out = job.wait(T).unwrap();
    env.server.release();
    let FetchOutcome::Cancelled(_) = &out else {
        panic!("{out:?}");
    };
    let rb = out.rollback().unwrap();
    assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
    // Mix may or may not have written the lock before the downloads; either way only it did.
    assert!(
        matches!(
            rb.state(DepFile::MixLock),
            RollbackState::Unchanged | RollbackState::Restorable
        ),
        "{:?}",
        rb.state(DepFile::MixLock)
    );
    eprintln!(
        "cancelled: mix.lock {:?}, new deps {:?}, new build {:?}",
        rb.state(DepFile::MixLock),
        rb.new_deps,
        rb.new_build
    );
    // Downloads are listed, not removed.
    if a.is_dir() {
        assert!(rb.new_deps.contains(&a), "{:?}", rb.new_deps);
    }
    assert!(rb.restore_all().is_empty());
    assert_eq!(read(&exs), exs0);
    assert_eq!(read(&lock), lock0);
    for d in &rb.new_deps {
        assert!(d.exists(), "{} was removed", d.display());
    }
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn g15_external_edits_during_the_fetch_are_never_clobbered() {
    if !enabled() {
        return;
    }
    let env = Env::new("external", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    let lock0 = read(&lock);
    env.server.stall("/tarballs/iridis_fake_b");
    let tx = env.add(&model, &exs, &AddRequest::new("iridis_fake_b", "~> 0.3.1"));
    let job = env.fetch(&model, tx);
    assert!(
        env.server
            .wait_stalled("/tarballs/iridis_fake_b", Duration::from_secs(60))
    );
    // The user edits mix.exs in another editor while Mix downloads.
    let mut theirs = read(&exs);
    theirs.extend_from_slice(b"# the user's newer edit\n");
    std::fs::write(&exs, &theirs).unwrap();
    job.cancel();
    let mut out = job.wait(T).unwrap();
    env.server.release();
    let rb = out.rollback().unwrap();
    let RollbackState::Conflict { snapshot, current } = rb.state(DepFile::MixExs).clone() else {
        panic!("{:?}", rb.state(DepFile::MixExs));
    };
    assert_eq!(
        current.as_deref(),
        Some(&theirs[..]),
        "the diff shows their edit"
    );
    assert!(snapshot.is_some());
    assert!(matches!(
        rb.restore(DepFile::MixExs),
        Err(RestoreError::NotRestorable(RollbackState::Conflict { .. }))
    ));
    assert_eq!(read(&exs), theirs, "never clobbered");
    // The lock: restorable only while it is still what Mix left; edit it now and the
    // restore refuses too.
    if rb.state(DepFile::MixLock) == &RollbackState::Restorable {
        let mut l = read(&lock);
        l.extend_from_slice(b"\n");
        std::fs::write(&lock, &l).unwrap();
        assert!(rb.restore(DepFile::MixLock).is_err());
        assert_eq!(read(&lock), l);
    } else {
        assert_eq!(read(&lock), lock0);
    }
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn lock_changed_before_mix_starts_is_not_taken_for_mix() {
    if !enabled() {
        return;
    }
    let env = Env::new("prestart", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    // A user job holds the build root, so the fetch queues behind it.
    let marker = env.dir.join("blocker-started");
    let blocker = env
        .queue
        .submit(
            &env.token,
            &env.tc,
            JobRequest::new(JobKind::Task("run".into()), &env.project)
                .args([
                    "--no-compile",
                    "--no-deps-check",
                    "--no-start",
                    "-e",
                    "File.write!(System.fetch_env!(\"MARKER\"), \"\"); Process.sleep(1500)",
                ])
                .env("MARKER", &marker),
        )
        .unwrap();
    let tx = env.add(&model, &exs, &AddRequest::new("iridis_fake_a", "~> 9.0"));
    let job = env.fetch(&model, tx);
    // While it waits, something else rewrites the lock (a `git checkout`, say).
    let mut changed = read(&lock);
    changed.extend_from_slice(b"\n");
    std::fs::write(&lock, &changed).unwrap();
    assert!(blocker.wait(T).unwrap().outcome.success());
    assert!(marker.exists());
    let mut out = job.wait(T).unwrap();
    assert!(matches!(out, FetchOutcome::Failed(_)), "{out:?}");
    let rb = out.rollback().unwrap();
    assert!(
        matches!(rb.state(DepFile::MixLock), RollbackState::Conflict { .. }),
        "{:?}",
        rb.state(DepFile::MixLock)
    );
    assert!(rb.restore(DepFile::MixLock).is_err());
    assert_eq!(read(&lock), changed);
    assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn untrusted_fetch_runs_nothing() {
    if !enabled() {
        return;
    }
    let mut env = Env::new("g9", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    // Not applied yet: refused.
    let tx = DepTransaction::begin(&model, &exs).unwrap();
    let before = env.sup.spawn_attempts();
    let (tx, e) = tx
        .fetch(
            &env.queue,
            &env.token,
            &env.tc,
            &mix_command(&model),
            Vec::new(),
        )
        .unwrap_err();
    assert!(matches!(e, FetchError::NotApplied));
    // Revoked: refused before anything is queued or spawned.
    drop(tx);
    let tx = env.add(&model, &exs, &AddRequest::new("iridis_fake_a", "~> 1.2"));
    env.store.revoke(&env.dir).unwrap().unwrap();
    let (_, e) = tx
        .fetch(
            &env.queue,
            &env.token,
            &env.tc,
            &mix_command(&model),
            Vec::new(),
        )
        .unwrap_err();
    assert!(
        matches!(e, FetchError::Submit(SubmitError::Untrusted)),
        "{e}"
    );
    assert_eq!(env.sup.spawn_attempts(), before, "nothing may run");
    assert!(env.queue.jobs().is_empty() && env.queue.records().is_empty());
}

// ----- C-15: removing a dependency -----

impl Env {
    /// Plans removing `name` from `mix_exs` and starts a transaction with the edit applied.
    fn remove(&self, model: &ProjectModel, mix_exs: &Path, name: &str) -> DepTransaction {
        let text = std::fs::read_to_string(mix_exs).unwrap();
        let RemoveOutcome::Edit { plan, .. } = plan_remove(&text, name).unwrap() else {
            panic!("expected a removal edit for {name}");
        };
        let mut tx = DepTransaction::begin(model, mix_exs).unwrap();
        tx.apply(&plan).unwrap();
        let after = std::fs::read_to_string(mix_exs).unwrap();
        assert_eq!(after, plan.new_text, "preview == applied");
        tx
    }

    fn unlock(&self, model: &ProjectModel, tx: DepTransaction) -> FetchOutcome {
        tx.fetch(
            &self.queue,
            &self.token,
            &self.tc,
            &unlock_command(model),
            self.hex_env.clone(),
        )
        .map_err(|(_, e)| e)
        .unwrap()
        .wait(T)
        .unwrap()
    }
}

fn locked(lock: &Path) -> Vec<String> {
    MixLock::read(lock)
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.app)
        .collect()
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn c15_remove_unlocks_unused_and_keeps_what_others_need() {
    if !enabled() {
        return;
    }
    let env = Env::new("remove", "packages/simple");
    let model = env.model();
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    // iridis_fake_b needs iridis_fake_a; declare both, so removing a leaves it locked.
    for (pkg, r) in [("iridis_fake_a", "~> 1.0"), ("iridis_fake_b", "~> 0.3.1")] {
        let tx = env.add(&model, &exs, &AddRequest::new(pkg, r));
        let out = env.fetch(&model, tx).wait(T).unwrap();
        assert!(matches!(out, FetchOutcome::Resolved(_)), "{out:?}");
    }
    assert!(locked(&lock).contains(&"iridis_fake_a".to_owned()));

    // Usage: project code calling Jason is found through the index of the project.
    std::fs::create_dir_all(env.project.join("lib")).unwrap();
    std::fs::write(
        env.project.join("lib/simple.ex"),
        "defmodule Simple do\n  # Jason in a comment is not a use\n  def json(x), do: Jason.encode!(x)\nend\n",
    )
    .unwrap();
    let index =
        ide_index::index_workspace(&env.project, &ide_index::IndexOptions::default()).unwrap();
    let ts = targets(&model);
    let mods = dep_modules(Some(&index.table), &model.root.join("deps/jason"), "jason");
    assert!(mods.elixir.contains("Jason"), "{mods:?}");
    let files = project_files(Some(&index.table), &model.root, &Scope::of(&model, &ts[0]));
    let usage = find_usages(&files, &mods, 5);
    assert_eq!(usage.count, 1, "{usage:?}");
    assert_eq!(usage.sites[0].line, 2);
    assert!(usage.sites[0].path.ends_with("lib/simple.ex"));
    let mods = dep_modules(Some(&index.table), &model.root.join("deps/plug"), "plug");
    assert_eq!(find_usages(&files, &mods, 5).count, 0);

    // Still required: the prediction says iridis_fake_a stays, and Mix agrees.
    let pd = ProjectDeps::load(&model);
    let effect = pd.removal_effect(0, "iridis_fake_a");
    assert_eq!(effect.required_by, ["iridis_fake_b"]);
    assert!(effect.stays_locked() && effect.leaves_lock.is_empty());
    let lock0 = read(&lock);
    let tx = env.remove(&model, &exs, "iridis_fake_a");
    let FetchOutcome::Resolved(ok) = env.unlock(&model, tx) else {
        panic!("unlock failed");
    };
    assert_eq!(ok.record.argv[1..], ["deps.unlock", "--unused"]);
    assert_eq!(ok.record.cwd, model.root);
    assert!(ok.lock.is_empty(), "{:?}", ok.lock);
    assert_eq!(read(&lock), lock0);

    // Not required by anything: plug leaves mix.lock, and only plug.
    let pd = ProjectDeps::load(&model);
    let effect = pd.removal_effect(0, "plug");
    assert!(!effect.stays_locked());
    assert_eq!(effect.leaves_lock, ["plug"]);
    let tx = env.remove(&model, &exs, "plug");
    let t = Instant::now();
    let FetchOutcome::Resolved(ok) = env.unlock(&model, tx) else {
        panic!("unlock failed");
    };
    eprintln!("deps.unlock --unused: {:?}", t.elapsed());
    let removed: Vec<&str> = ok.lock.removed.iter().map(|e| e.app.as_str()).collect();
    assert_eq!(removed, ["plug"]);
    assert!(ok.lock.added.is_empty() && ok.lock.changed.is_empty());
    assert!(!locked(&lock).contains(&"plug".to_owned()));
    // deps/plug is left on disk unless asked; `mix deps.clean plug` removes it.
    let plug_dir = model.root.join("deps/plug");
    assert!(plug_dir.is_dir());
    let clean = clean_command(&model, "plug");
    let job = env
        .queue
        .submit(
            &env.token,
            &env.tc,
            JobRequest::new(JobKind::Task(clean.args[0].clone()), &clean.cwd)
                .args(&clean.args[1..])
                .env("HEX_HOME", env.dir.join("hex-home")),
        )
        .unwrap();
    let rec = job.wait(T).unwrap();
    assert!(rec.outcome.success(), "{rec:?}");
    assert!(!plug_dir.exists(), "deps.clean removed deps/plug");
    // Mix agrees the project is consistent.
    let (exit, out) = env.mix(&env.project, &["deps.get", "--check-locked"]);
    assert_eq!(exit, ExitInfo::Code(0), "{out}");
}

#[test]
#[ignore = "needs Elixir with Hex on PATH; run with IRIDIS_ELIXIR_TESTS=1"]
fn c15_failed_unlock_restores_mix_exs_and_mix_lock_byte_identical() {
    if !enabled() {
        return;
    }
    let env = Env::new("remove-fail", "packages/simple");
    let exs = env.project.join("mix.exs");
    let lock = env.project.join("mix.lock");
    // A project alias that runs the real `deps.unlock` (it rewrites the lock) and then
    // fails: the transaction sees a failure after Mix changed the lock.
    let text = std::fs::read_to_string(&exs).unwrap().replace(
        "deps: deps()]",
        "deps: deps(), aliases: [\"deps.unlock\": [\"deps.unlock\", &fail/1]]]\n  end\n\n  defp fail(_), do: Mix.raise(\"boom after unlock\")\n\n  def unused do\n    :ok",
    );
    std::fs::write(&exs, &text).unwrap();
    let model = env.model();
    let (exs0, lock0) = (read(&exs), read(&lock));
    let tx = env.remove(&model, &exs, "plug");
    let edited = read(&exs);
    let mut out = env.unlock(&model, tx);
    let FetchOutcome::Failed(f) = &out else {
        panic!("{out:?}");
    };
    let output = String::from_utf8_lossy(&f.output);
    assert!(output.contains("boom after unlock"), "{output}");
    assert_ne!(read(&lock), lock0, "Mix unlocked plug before failing");
    let rb = out.rollback().unwrap();
    assert_eq!(rb.state(DepFile::MixExs), &RollbackState::Restorable);
    assert_eq!(rb.state(DepFile::MixLock), &RollbackState::Restorable);
    // Offered, not done.
    assert_eq!(read(&exs), edited);
    assert!(rb.restore_all().is_empty());
    assert_eq!(read(&exs), exs0, "mix.exs byte-identical");
    assert_eq!(read(&lock), lock0, "mix.lock byte-identical");
}
