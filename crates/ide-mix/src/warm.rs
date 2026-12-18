//! Warm on open (ticket C-08; spec T5): an opt-in background `deps.get` (when needed) and
//! dev compile as soon as a trusted project opens, so the user's first run does not wait
//! for them.
//!
//! - **Opt-in, trusted only.** [`WarmSettings::default`] is disabled. [`start`] takes the
//!   project's [`TrustedProject`]; only `TrustStore` issues one, so an untrusted project
//!   cannot reach this code (G9), and a revoked token starts nothing.
//! - **Through the job queue, lowered.** Every step is a [`JobQueue`] job with
//!   [`Origin::WarmOnOpen`]: it runs at [`ide_proc::Priority::Low`], is never counted in
//!   `compile.redundant`, waits behind the user's jobs on its build root and makes way for a
//!   user job that arrives while it runs ([`WarmYield`](crate::jobs::WarmYield), ADR 0310).
//!   One step at a time, so the warm-up never competes with itself.
//! - **Only what is missing.** `deps.get` runs only when [`deps_check`] finds a declared or
//!   locked dependency that is not fetched at its locked version (files only, no Mix). A
//!   compile step is skipped when the user already compiled that environment, or has a
//!   compiling job queued or running there.
//!
//! Decisions: ADR 0310 (yielding), ADR 0311 (what warms, deps check, chaining).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ide_mixlock::{MixLock, Source};

use crate::jobs::{JobHandle, JobId, JobKind, JobQueue, JobRequest, Origin, Record};
use crate::project::ProjectModel;
use crate::toolchain::Toolchain;
use crate::trust::TrustedProject;

/// The warm-on-open setting (per user, optionally per project).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WarmSettings {
    /// Off by default (C-08).
    pub enabled: bool,
    /// `MIX_ENV`s to compile, in order. Default `["dev"]`; add `"test"` to warm the first
    /// test run too (each environment is a full compile of its own; ADR 0311).
    pub envs: Vec<String>,
    /// Run `mix deps.get` first when dependencies are missing (default true).
    pub fetch_deps: bool,
}

impl Default for WarmSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            envs: vec!["dev".to_owned()],
            fetch_deps: true,
        }
    }
}

/// One warm-up step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// `mix deps.get` (dependencies are missing: the reason).
    DepsGet(DepsMissing),
    /// `MIX_ENV=<env> mix compile`.
    Compile {
        /// The environment.
        env: String,
    },
}

/// What happened to a step.
#[derive(Clone, Debug)]
pub enum StepResult {
    /// Not reached yet (or the warm-up stopped before it).
    Pending,
    /// Running as this job.
    Running(JobId),
    /// Not needed when its turn came.
    Skipped(SkipReason),
    /// The job ended; [`Record::outcome`] says how (a failure stops the warm-up).
    Ran(Box<Record>),
    /// The queue refused it (the token was revoked, or no Mix).
    Refused(String),
}

/// Why a step was skipped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// Dependencies were all fetched by then.
    DepsUpToDate,
    /// The user compiled this environment after the project opened.
    UserCompiled(JobId),
    /// A user job that compiles this environment is queued or running.
    UserCompiling(JobId),
}

/// Why `deps.get` is needed ([`deps_check`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DepsMissing {
    /// Dependencies are declared but there is no `mix.lock`.
    NoLock,
    /// A declared dependency has no lock entry.
    NotLocked(String),
    /// A locked dependency has no directory under `deps/`.
    NotFetched(String),
    /// The fetched version differs from the locked one (after `git pull`, say).
    Outdated {
        /// The app.
        app: String,
        /// Version in `mix.lock`.
        locked: String,
        /// Version in `deps/<app>/hex_metadata.config` (`None`: unreadable).
        fetched: Option<String>,
    },
}

/// `Some(reason)` if `mix deps.get` has something to do for `model`, from files alone
/// (`mix.lock`, `deps/<app>` directories and their `hex_metadata.config`). Checks the
/// declared dependencies (every environment: `deps.get` fetches them all) and the lock
/// entries they reach. Path and in-umbrella dependencies are never fetched. When the model's
/// `deps` were not read completely (provisional, built by code), the lock is the guide.
pub fn deps_check(model: &ProjectModel) -> Option<DepsMissing> {
    let (deps_path, lockfile) = match &model.probe {
        Some(p) => (p.deps_path.clone(), p.lockfile.clone()),
        None => (model.root.join("deps"), model.root.join("mix.lock")),
    };
    let declared: Vec<&str> = model
        .apps
        .iter()
        .flat_map(|a| a.deps.iter())
        .chain(model.probe.iter().flat_map(|p| p.root_deps.iter()))
        .filter(|d| !d.options.in_umbrella && d.options.path.is_none())
        .map(|d| d.name.as_str())
        .collect();
    let lock = match std::fs::read_to_string(&lockfile) {
        Ok(t) => MixLock::parse(&t),
        Err(_) if declared.is_empty() => return None,
        Err(_) => return Some(DepsMissing::NoLock),
    };
    for name in &declared {
        if lock.get(name).is_none() {
            return Some(DepsMissing::NotLocked((*name).to_owned()));
        }
    }
    // The lock entries the declarations reach (non-optional edges); all of them when the
    // declarations are not fully known.
    let exact = model.apps.iter().all(|a| a.deps_exact) && !model.apps.is_empty();
    let mut reach: Vec<&str> = if exact {
        declared.clone()
    } else {
        lock.entries.iter().map(|e| e.app.as_str()).collect()
    };
    let mut i = 0;
    while i < reach.len() {
        if let Some(e) = lock.get(reach[i]) {
            for d in e.deps.iter().filter(|d| !d.optional) {
                if !reach.contains(&d.app.as_str()) {
                    reach.push(&d.app);
                }
            }
        }
        i += 1;
    }
    for app in reach {
        let Some(e) = lock.get(app) else { continue };
        let dir = deps_path.join(app);
        if !dir.is_dir() {
            return Some(DepsMissing::NotFetched(app.to_owned()));
        }
        if let Source::Hex { version, .. } = &e.source {
            let fetched = hex_metadata_version(&dir.join("hex_metadata.config"));
            if fetched.as_deref() != Some(version.as_str()) {
                return Some(DepsMissing::Outdated {
                    app: app.to_owned(),
                    locked: version.clone(),
                    fetched,
                });
            }
        }
    }
    None
}

/// The `{<<"version">>,<<"1.2.3">>}.` term of a Hex package's metadata file.
fn hex_metadata_version(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let key = "{<<\"version\">>,<<\"";
    let at = text.find(key)? + key.len();
    let end = text[at..].find('"')?;
    Some(text[at..at + end].to_owned())
}

/// The steps warm-on-open would take for `model` now (empty when disabled).
pub fn plan(model: &ProjectModel, settings: &WarmSettings) -> Vec<Step> {
    if !settings.enabled {
        return Vec::new();
    }
    let mut steps = Vec::with_capacity(settings.envs.len() + 1);
    if settings.fetch_deps
        && let Some(why) = deps_check(model)
    {
        steps.push(Step::DepsGet(why));
    }
    for env in &settings.envs {
        if !env.is_empty()
            && !steps
                .iter()
                .any(|s| matches!(s, Step::Compile { env: e } if e == env))
        {
            steps.push(Step::Compile { env: env.clone() });
        }
    }
    steps
}

/// The warm-up's progress.
#[derive(Clone, Debug)]
pub struct WarmReport {
    /// When it started.
    pub started: SystemTime,
    /// Each step with its result, in order.
    pub steps: Vec<(Step, StepResult)>,
    /// True once nothing more will run (all steps done, a failure, or cancelled).
    pub finished: bool,
    /// [`WarmRun::cancel`] was called.
    pub cancelled: bool,
}

impl WarmReport {
    /// True if every step ran successfully or was skipped.
    pub fn success(&self) -> bool {
        self.finished
            && !self.cancelled
            && self.steps.iter().all(|(_, r)| match r {
                StepResult::Skipped(_) => true,
                StepResult::Ran(rec) => rec.outcome.success(),
                _ => false,
            })
    }
}

struct Shared {
    report: Mutex<WarmReport>,
    changed: Condvar,
    cancel: AtomicBool,
    current: Mutex<Option<JobHandle>>,
    jobs: Mutex<Vec<JobHandle>>,
}

/// A running warm-up. Dropping it cancels the warm-up (close the project → drop it).
pub struct WarmRun {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for WarmRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WarmRun").finish_non_exhaustive()
    }
}

impl WarmRun {
    /// Progress so far.
    pub fn report(&self) -> WarmReport {
        lock(&self.shared.report).clone()
    }

    /// The job running now, if any (for the run dock's "Warming up" row).
    pub fn current_job(&self) -> Option<JobId> {
        lock(&self.shared.current).as_ref().map(JobHandle::id)
    }

    /// Every job this warm-up submitted so far, in order (a requeued job keeps its handle).
    /// The run dock lists them like other jobs (state, output, record); cancel through
    /// [`WarmRun::cancel`], which stops the whole warm-up.
    pub fn jobs(&self) -> Vec<JobHandle> {
        lock(&self.shared.jobs).clone()
    }

    /// Stops the warm-up: the running step is cancelled (2 s grace), later steps never
    /// start. Returns at once.
    pub fn cancel(&self) {
        self.shared.cancel.store(true, Ordering::SeqCst);
        if let Some(h) = lock(&self.shared.current).as_ref() {
            h.cancel();
        }
        self.shared.changed.notify_all();
    }

    /// Blocks until the warm-up has finished or `timeout` passes; the report either way.
    /// Not on the UI thread.
    pub fn wait(&self, timeout: Duration) -> WarmReport {
        let deadline = Instant::now() + timeout;
        let mut r = lock(&self.shared.report);
        while !r.finished {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            r = self
                .shared
                .changed
                .wait_timeout(r, left)
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
        r.clone()
    }
}

impl Drop for WarmRun {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Starts warming `model` if `settings` enable it and there is something to do, on a
/// background thread; `None` otherwise (disabled, nothing to do, or the token no longer
/// valid or not covering the project: nothing is spawned). Call it once per project open,
/// after the trusted toolchain is resolved.
pub fn start(
    queue: &JobQueue,
    project: &TrustedProject,
    toolchain: &Toolchain,
    model: &ProjectModel,
    settings: &WarmSettings,
) -> Option<WarmRun> {
    if !project.is_valid() || !project.covers(&model.root) {
        return None;
    }
    let steps = plan(model, settings);
    if steps.is_empty() {
        return None;
    }
    let shared = Arc::new(Shared {
        report: Mutex::new(WarmReport {
            started: SystemTime::now(),
            steps: steps
                .iter()
                .map(|s| (s.clone(), StepResult::Pending))
                .collect(),
            finished: false,
            cancelled: false,
        }),
        changed: Condvar::new(),
        cancel: AtomicBool::new(false),
        current: Mutex::new(None),
        jobs: Mutex::new(Vec::new()),
    });
    let ctx = Ctx {
        queue: queue.clone(),
        project: project.clone(),
        toolchain: toolchain.clone(),
        model: model.clone(),
        shared: shared.clone(),
    };
    let spawned = std::thread::Builder::new()
        .name("iridis-warm".into())
        .spawn(move || ctx.run(steps));
    if spawned.is_err() {
        let mut r = lock(&shared.report);
        r.finished = true;
        return None;
    }
    Some(WarmRun { shared })
}

struct Ctx {
    queue: JobQueue,
    project: TrustedProject,
    toolchain: Toolchain,
    model: ProjectModel,
    shared: Arc<Shared>,
}

impl Ctx {
    fn run(self, steps: Vec<Step>) {
        let since = lock(&self.shared.report).started;
        for (i, step) in steps.iter().enumerate() {
            if self.shared.cancel.load(Ordering::SeqCst) {
                break;
            }
            let result = match self.skip(step, since) {
                Some(why) => StepResult::Skipped(why),
                None => self.run_step(i, step),
            };
            let ok = match &result {
                StepResult::Skipped(_) => true,
                StepResult::Ran(rec) => rec.outcome.success(),
                _ => false,
            };
            self.set(i, result);
            if !ok {
                break;
            }
        }
        let mut r = lock(&self.shared.report);
        r.finished = true;
        r.cancelled = self.shared.cancel.load(Ordering::SeqCst);
        drop(r);
        self.shared.changed.notify_all();
    }

    fn set(&self, i: usize, result: StepResult) {
        lock(&self.shared.report).steps[i].1 = result;
        self.shared.changed.notify_all();
    }

    fn root(&self) -> PathBuf {
        crate::trust::canonical_or_lexical(&self.model.root)
    }

    /// Why `step` is not needed now, if it is not.
    fn skip(&self, step: &Step, since: SystemTime) -> Option<SkipReason> {
        let env = match step {
            Step::DepsGet(_) => {
                return deps_check(&self.model)
                    .is_none()
                    .then_some(SkipReason::DepsUpToDate);
            }
            Step::Compile { env } => env,
        };
        let root = self.root();
        let mine = |origin: Origin, kind: &JobKind, project: &Path, mix_env: &str| {
            origin == Origin::User
                && kind.compiles()
                && project == root.as_path()
                && mix_env == env.as_str()
        };
        if let Some(j) = self.queue.jobs().into_iter().find(|j| {
            mine(
                j.origin,
                &j.kind,
                &j.build_root.project,
                &j.build_root.mix_env,
            )
        }) {
            return Some(SkipReason::UserCompiling(j.id));
        }
        self.queue
            .records()
            .into_iter()
            .rev()
            .find(|r| {
                r.stopped >= since
                    && r.outcome.success()
                    && mine(r.origin, &r.kind, &r.project, &r.mix_env)
            })
            .map(|r| SkipReason::UserCompiled(r.id))
    }

    fn run_step(&self, i: usize, step: &Step) -> StepResult {
        let (kind, env) = match step {
            Step::DepsGet(_) => (JobKind::DepsGet, "dev"),
            Step::Compile { env } => (JobKind::Compile, env.as_str()),
        };
        let mut req = JobRequest::new(kind, &self.model.root)
            .mix_env(env)
            .origin(Origin::WarmOnOpen);
        if let Some(p) = &self.model.probe
            && p.mix_env == env
        {
            req = req.build_path(&p.build_path);
        }
        let handle = match self.queue.submit(&self.project, &self.toolchain, req) {
            Ok(h) => h,
            Err(e) => return StepResult::Refused(e.to_string()),
        };
        *lock(&self.shared.current) = Some(handle.clone());
        lock(&self.shared.jobs).push(handle.clone());
        self.set(i, StepResult::Running(handle.id()));
        // A cancel between the check above and storing the handle must still reach it.
        if self.shared.cancel.load(Ordering::SeqCst) {
            handle.cancel();
        }
        let record = loop {
            if let Some(r) = handle.wait(Duration::from_millis(500)) {
                break Some(r);
            }
            if handle.state().is_none() {
                break None; // evicted (should not happen: we wait for it)
            }
        };
        *lock(&self.shared.current) = None;
        match record {
            Some(r) => StepResult::Ran(Box::new(r)),
            None => StepResult::Refused("the job's record was evicted".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::files;
    use crate::testutil::TempDir;

    const MIX_EXS: &str = "defmodule P.MixProject do\n  use Mix.Project\n  def project, do: [app: :p, version: \"0.1.0\", deps: deps()]\n  defp deps do\n    [{:plug, \"~> 1.16\"}, {:local, path: \"../local\"}]\n  end\nend\n";

    const LOCK: &str = "%{\n  \"plug\": {:hex, :plug, \"1.16.0\", \"aa\", [:mix], [{:mime, \"~> 2.0\", [hex: :mime, repo: \"hexpm\", optional: false]}, {:jason, \"~> 1.0\", [hex: :jason, repo: \"hexpm\", optional: true]}], \"hexpm\", \"bb\"},\n  \"mime\": {:hex, :mime, \"2.0.7\", \"cc\", [:mix], [], \"hexpm\", \"dd\"},\n  \"stale\": {:hex, :stale, \"0.1.0\", \"ee\", [:mix], [], \"hexpm\", \"ff\"},\n}\n";

    fn meta(t: &TempDir, app: &str, v: &str) {
        t.write(
            &format!("p/deps/{app}/hex_metadata.config"),
            &format!("{{<<\"app\">>,<<\"{app}\">>}}.\n{{<<\"version\">>,<<\"{v}\">>}}.\n"),
        );
    }

    #[test]
    fn deps_check_reads_lock_and_deps_dir() {
        let t = TempDir::new("warm-deps");
        t.write("p/mix.exs", MIX_EXS);
        let root = t.path().join("p");
        let m = || files::detect(&root);
        assert_eq!(deps_check(&m()), Some(DepsMissing::NoLock));
        t.write("p/mix.lock", "%{}\n");
        assert_eq!(
            deps_check(&m()),
            Some(DepsMissing::NotLocked("plug".into()))
        );
        t.write("p/mix.lock", LOCK);
        assert_eq!(
            deps_check(&m()),
            Some(DepsMissing::NotFetched("plug".into()))
        );
        meta(&t, "plug", "1.15.0");
        assert_eq!(
            deps_check(&m()),
            Some(DepsMissing::Outdated {
                app: "plug".into(),
                locked: "1.16.0".into(),
                fetched: Some("1.15.0".into())
            })
        );
        meta(&t, "plug", "1.16.0");
        // Reached through plug's lock entry; jason (optional) and stale are not needed.
        assert_eq!(
            deps_check(&m()),
            Some(DepsMissing::NotFetched("mime".into()))
        );
        meta(&t, "mime", "2.0.7");
        assert_eq!(deps_check(&m()), None);
        // No deps at all: nothing to fetch, lock or not.
        t.write(
            "q/mix.exs",
            "defmodule Q.MixProject do\n  use Mix.Project\n  def project, do: [app: :q, version: \"0.1.0\"]\nend\n",
        );
        assert_eq!(deps_check(&files::detect(&t.path().join("q"))), None);
    }

    #[test]
    fn plan_is_empty_unless_enabled() {
        let t = TempDir::new("warm-plan");
        t.write("p/mix.exs", MIX_EXS);
        let m = files::detect(&t.path().join("p"));
        assert!(plan(&m, &WarmSettings::default()).is_empty());
        let on = WarmSettings {
            enabled: true,
            envs: vec!["dev".into(), "test".into(), "dev".into()],
            fetch_deps: true,
        };
        assert_eq!(
            plan(&m, &on),
            [
                Step::DepsGet(DepsMissing::NoLock),
                Step::Compile { env: "dev".into() },
                Step::Compile { env: "test".into() }
            ]
        );
        let no_fetch = WarmSettings {
            fetch_deps: false,
            ..on
        };
        assert_eq!(plan(&m, &no_fetch).len(), 2);
    }

    #[cfg(unix)]
    mod unix {
        use super::*;
        use crate::jobs::tests::unix::{Fx, fixture};
        use crate::jobs::{Outcome, PriorityPolicy};

        const T: Duration = Duration::from_secs(20);

        fn on() -> WarmSettings {
            WarmSettings {
                enabled: true,
                ..WarmSettings::default()
            }
        }

        fn model(fx: &Fx) -> ProjectModel {
            std::fs::write(
                fx.project.join("mix.exs"),
                "defmodule P.MixProject do\n  use Mix.Project\n  def project, do: [app: :p, version: \"0.1.0\"]\nend\n",
            )
            .unwrap();
            files::detect(&fx.project)
        }

        #[test]
        fn disabled_or_revoked_spawns_nothing() {
            let mut fx = fixture("warm-off");
            let m = model(&fx);
            let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
            let before = fx.sup.spawn_attempts();
            assert!(start(&q, &fx.token, &fx.tc, &m, &WarmSettings::default()).is_none());
            fx.store.revoke(&fx.project).unwrap().unwrap();
            assert!(start(&q, &fx.token, &fx.tc, &m, &on()).is_none());
            assert_eq!(fx.sup.spawn_attempts(), before, "nothing may run");
            assert!(q.records().is_empty());
        }

        #[test]
        fn compiles_each_env_in_order_as_warm_on_open() {
            let fx = fixture("warm-run");
            let m = model(&fx);
            let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
            let settings = WarmSettings {
                envs: vec!["dev".into(), "test".into()],
                ..on()
            };
            let run = start(&q, &fx.token, &fx.tc, &m, &settings).unwrap();
            let rep = run.wait(T);
            assert!(rep.success(), "{rep:?}");
            let recs = q.records();
            assert_eq!(recs.len(), 2);
            for (r, env) in recs.iter().zip(["dev", "test"]) {
                assert_eq!(r.origin, Origin::WarmOnOpen);
                assert_eq!(r.kind, JobKind::Compile);
                assert_eq!(r.mix_env, env);
            }
            // One at a time: test started after dev ended.
            assert!(recs[0].stopped <= recs[1].started.unwrap());
            assert_eq!(q.counters().compile_redundant, 0);
        }

        #[test]
        fn skips_what_the_user_already_compiled() {
            let fx = fixture("warm-skip");
            let m = model(&fx);
            let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
            // The user's compile is running when warm-on-open's turn comes.
            let u = q
                .submit(
                    &fx.token,
                    &fx.tc,
                    JobRequest::new(JobKind::Compile, &fx.project).args(["sleep=0.3"]),
                )
                .unwrap();
            let run = start(&q, &fx.token, &fx.tc, &m, &on()).unwrap();
            let rep = run.wait(T);
            assert!(rep.success(), "{rep:?}");
            assert!(
                matches!(&rep.steps[0].1, StepResult::Skipped(SkipReason::UserCompiling(id)) if *id == u.id()),
                "{rep:?}"
            );
            u.wait(T).unwrap();
            assert_eq!(q.records().len(), 1, "no warm job ran");

            // Compiled by the user after the warm-up started, before the step's turn.
            let blocker = q
                .submit(
                    &fx.token,
                    &fx.tc,
                    JobRequest::new(JobKind::DepsGet, &fx.project)
                        .mix_env("test")
                        .args(["sleep=0.5"]),
                )
                .unwrap();
            let settings = WarmSettings {
                envs: vec!["test".into(), "dev".into()],
                ..on()
            };
            let run = start(&q, &fx.token, &fx.tc, &m, &settings).unwrap();
            let u2 = q
                .submit(
                    &fx.token,
                    &fx.tc,
                    JobRequest::new(JobKind::Compile, &fx.project),
                )
                .unwrap();
            assert!(u2.wait(T).unwrap().outcome.success());
            let rep = run.wait(T);
            blocker.wait(T).unwrap();
            assert!(rep.success(), "{rep:?}");
            assert!(matches!(&rep.steps[0].1, StepResult::Ran(_)), "{rep:?}");
            assert!(
                matches!(&rep.steps[1].1, StepResult::Skipped(SkipReason::UserCompiled(id)) if *id == u2.id()),
                "{rep:?}"
            );
        }

        #[test]
        fn cancel_and_drop_stop_the_chain() {
            let fx = fixture("warm-cancel");
            let m = model(&fx);
            let q = JobQueue::with_policy(fx.sup.clone(), PriorityPolicy::Off);
            // A queued user job keeps the first step waiting.
            let u = q
                .submit(
                    &fx.token,
                    &fx.tc,
                    JobRequest::new(JobKind::DepsGet, &fx.project).args(["sleep=0.5"]),
                )
                .unwrap();
            let settings = WarmSettings {
                envs: vec!["dev".into(), "test".into()],
                ..on()
            };
            let run = start(&q, &fx.token, &fx.tc, &m, &settings).unwrap();
            let t0 = Instant::now();
            while run.current_job().is_none() {
                assert!(t0.elapsed() < T);
                std::thread::sleep(Duration::from_millis(5));
            }
            run.cancel();
            let rep = run.wait(T);
            assert!(rep.finished && rep.cancelled && !rep.success());
            let StepResult::Ran(r) = &rep.steps[0].1 else {
                panic!("{rep:?}");
            };
            assert!(
                matches!(r.outcome, Outcome::Cancelled { started: false, .. }),
                "{r:?}"
            );
            assert!(matches!(rep.steps[1].1, StepResult::Pending));
            u.wait(T).unwrap();
            // Dropping a running warm-up cancels it too.
            let run = start(&q, &fx.token, &fx.tc, &m, &on()).unwrap();
            drop(run);
            let t0 = Instant::now();
            while !q.jobs().is_empty() {
                assert!(t0.elapsed() < T);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
