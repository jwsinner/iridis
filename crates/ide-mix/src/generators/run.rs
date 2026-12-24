//! Running a generator in the scratch copy (ADRs 0510, 0513, 0516).
//!
//! 1. **Trust first.** The toolchain must be resolved trusted for the project and the
//!    token must cover it, or [`preview`] returns [`PreviewError::Untrusted`] before
//!    anything is copied or spawned (G9).
//! 2. **Scratch.** [`Scratch::prepare`] brings the copy up to date and locks it.
//! 3. **Queue.** The run is a reservation in the job queue (C-05): the RUN dock shows it,
//!    and its lane is the scratch's build directory, so it neither waits for the user's
//!    `phx.server` nor blocks their compiles. Revoking trust stops it.
//! 4. **Run.** `mix <command>` through the project's token in the scratch copy, with
//!    `MIX_ENV`, and without the `MIX_BUILD_PATH`/`MIX_BUILD_ROOT`/`MIX_DEPS_PATH`/
//!    `MIX_EXS` a user may have exported (they would point Mix at the project's own
//!    folders). Output streams line by line, with the scratch path shown as the project's.
//!    A question the generator asks (a partial line, then silence) is passed on as
//!    [`PreviewEvent::Prompt`]; the answer goes to its stdin ([`Control::answer`]).
//! 5. **Capture.** [`ChangeSet::capture`], and the instructions it printed
//!    ([`parse_steps`]).

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use ide_proc::{ExitInfo, StdioMode, StopOptions, Supervisor};

use super::changes::ChangeSet;
use super::scratch::{Scratch, ScratchError, SetupStats};
use super::steps::{PostStep, parse_steps};
use crate::doctor::ToolKind;
use crate::jobs::{JobId, JobKind, JobQueue, JobRequest, Origin, SubmitError};
use crate::new_project::MixCommand;
use crate::new_project::run::strip_ansi;
use crate::toolchain::Toolchain;
use crate::trust::TrustedProject;

/// A partial output line followed by this much silence is a question.
pub const PROMPT_IDLE: Duration = Duration::from_millis(300);

/// Output lines kept.
pub const MAX_LINES: usize = 10_000;

/// Variables removed from the generator's environment: each would make Mix use the
/// project's own folders instead of the scratch copy's.
pub const MIX_PATH_VARS: &[&str] = &[
    "MIX_BUILD_PATH",
    "MIX_BUILD_ROOT",
    "MIX_DEPS_PATH",
    "MIX_EXS",
];

/// What to run.
#[derive(Clone, Debug)]
pub struct PreviewRequest {
    /// The Mix project root (canonical; an umbrella's root).
    pub project: PathBuf,
    /// The app folder to run in, relative to the root (an umbrella's `apps/shop_web`).
    pub cwd_rel: Option<String>,
    /// The command (arguments after `mix`).
    pub command: MixCommand,
    /// Extra environment.
    pub env: Vec<(OsString, OsString)>,
    /// Where scratch copies live (the IDE's data folder).
    pub cache: PathBuf,
    /// `MIX_ENV` (`dev`).
    pub mix_env: String,
}

/// Where a preview is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Bringing the scratch copy up to date.
    Copying,
    /// Waiting in the job queue.
    Queued,
    /// The generator runs.
    Running,
    /// Comparing the copy with the project.
    Capturing,
}

/// Progress.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEvent {
    /// A stage started.
    Stage(Stage),
    /// The scratch copy is ready.
    Copied(SetupStats),
    /// The job queue's id for the run.
    Job(JobId),
    /// An output line (ANSI stripped, scratch paths shown as the project's).
    Line(String),
    /// The generator asks something and waits for an answer.
    Prompt(String),
}

/// Cancel and answers, shared with the caller.
#[derive(Debug, Default)]
pub struct Control {
    cancel: AtomicBool,
    answers: Mutex<VecDeque<String>>,
}

impl Control {
    /// A fresh control.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Stops the run (the process tree at once).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// Requested?
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Answers the generator's question (a line on its stdin).
    pub fn answer(&self, text: impl Into<String>) {
        self.answers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push_back(text.into());
    }

    fn next_answer(&self) -> Option<String> {
        self.answers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pop_front()
    }
}

/// Where the time went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timings {
    /// Preparing the scratch copy.
    pub setup: Duration,
    /// Waiting in the queue.
    pub queued: Duration,
    /// The generator's run.
    pub run: Duration,
    /// Capturing the changes.
    pub capture: Duration,
}

/// A finished preview.
#[derive(Clone, Debug)]
pub struct Preview {
    /// The command that ran.
    pub command: MixCommand,
    /// What it changed.
    pub changes: ChangeSet,
    /// Its output.
    pub output: Vec<String>,
    /// The instructions it printed.
    pub steps: Vec<PostStep>,
    /// The scratch copy's setup.
    pub setup: SetupStats,
    /// Timings.
    pub timings: Timings,
}

/// Why there is no preview.
#[derive(Debug)]
pub enum PreviewError {
    /// The project is not trusted, or the toolchain was not resolved trusted for it.
    /// Nothing was copied or run.
    Untrusted,
    /// No usable `mix`.
    NoMix,
    /// The scratch copy.
    Scratch(ScratchError),
    /// The job queue refused it.
    Queue(SubmitError),
    /// It could not be started.
    Spawn(std::io::Error),
    /// Cancelled; the process tree was stopped.
    Cancelled,
    /// Trust was revoked while it ran; it was stopped.
    Revoked,
    /// The generator failed (its output says why).
    Failed {
        /// How it ended.
        exit: ExitInfo,
        /// Its output.
        output: Vec<String>,
    },
    /// Reading the scratch copy afterwards.
    Capture(std::io::Error),
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Untrusted => f.write_str("Trust this folder to run generators"),
            Self::NoMix => f.write_str("Mix was not found: set up Elixir first"),
            Self::Scratch(e) => e.fmt(f),
            Self::Queue(e) => write!(f, "the job queue refused it: {e}"),
            Self::Spawn(e) => write!(f, "could not start mix: {e}"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Revoked => f.write_str("Stopped: trust was revoked"),
            Self::Failed {
                exit: ExitInfo::Code(c),
                ..
            } => write!(f, "The generator exited with status {c}"),
            Self::Failed {
                exit: ExitInfo::Signal(s),
                ..
            } => write!(f, "The generator was killed by signal {s}"),
            Self::Capture(e) => write!(f, "reading the scratch copy failed: {e}"),
        }
    }
}

/// Output from a reader thread.
enum Chunk {
    Out(Vec<u8>),
    Err(Vec<u8>),
}

fn reader<R: Read + Send + 'static>(
    mut r: R,
    tx: mpsc::Sender<Chunk>,
    out: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 8192];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => return,
                Ok(n) => {
                    let c = buf[..n].to_vec();
                    let c = if out { Chunk::Out(c) } else { Chunk::Err(c) };
                    if tx.send(c).is_err() {
                        return;
                    }
                }
            }
        }
    })
}

/// Splits a stream into lines, keeping the partial tail.
#[derive(Default)]
struct Lines {
    tail: Vec<u8>,
}

impl Lines {
    fn push(&mut self, bytes: &[u8], mut line: impl FnMut(String)) {
        self.tail.extend_from_slice(bytes);
        while let Some(i) = self.tail.iter().position(|&b| b == b'\n') {
            let rest = self.tail.split_off(i + 1);
            let l = std::mem::replace(&mut self.tail, rest);
            line(clean(&l));
        }
    }

    fn take(&mut self) -> Option<String> {
        if self.tail.is_empty() {
            None
        } else {
            Some(clean(&std::mem::take(&mut self.tail)))
        }
    }
}

/// One line: lossy UTF-8, trailing newline and spinner redraws (`\r`) removed, ANSI
/// stripped.
fn clean(b: &[u8]) -> String {
    let s = String::from_utf8_lossy(b);
    let s = s.trim_end_matches(['\n', '\r']);
    strip_ansi(s.rsplit('\r').next().unwrap_or(""))
}

/// Runs the preview (see the module docs). Blocking: run it on a worker.
pub fn preview(
    sup: &Supervisor,
    queue: &JobQueue,
    token: &TrustedProject,
    tc: &Toolchain,
    req: &PreviewRequest,
    control: &Control,
    mut on_event: impl FnMut(PreviewEvent),
) -> Result<Preview, PreviewError> {
    if !token.covers(&req.project) || tc.trusted_for(&req.project).is_none() {
        return Err(PreviewError::Untrusted);
    }
    let Some(mix) = tc.tool_command(ToolKind::Mix) else {
        return Err(PreviewError::NoMix);
    };
    let Some((task, rest)) = req.command.args.split_first() else {
        return Err(PreviewError::Queue(SubmitError::Invalid(
            "empty Mix task name",
        )));
    };
    let mut timings = Timings::default();
    on_event(PreviewEvent::Stage(Stage::Copying));
    let scratch =
        Scratch::prepare(&req.project, &req.cache, &req.mix_env).map_err(PreviewError::Scratch)?;
    timings.setup = scratch.stats().elapsed;
    on_event(PreviewEvent::Copied(scratch.stats().clone()));
    if control.is_cancelled() {
        return Err(PreviewError::Cancelled);
    }

    // The queue: a reservation whose lane is the scratch's own build directory.
    let mut jr = JobRequest::new(JobKind::Task(task.clone()), &req.project)
        .args(rest)
        .mix_env(&req.mix_env)
        .build_path(scratch.build_dir())
        .origin(Origin::User);
    for (k, v) in &req.env {
        jr = jr.env(k, v);
    }
    let t_queue = Instant::now();
    on_event(PreviewEvent::Stage(Stage::Queued));
    let reservation = queue.reserve(token, tc, jr).map_err(PreviewError::Queue)?;
    on_event(PreviewEvent::Job(reservation.id()));
    while !reservation.wait_granted(Duration::from_millis(100)) {
        if control.is_cancelled() {
            reservation.cancel();
            return Err(PreviewError::Cancelled);
        }
        if !token.is_valid() || reservation.state().is_none() {
            reservation.cancel();
            return Err(PreviewError::Revoked);
        }
    }
    timings.queued = t_queue.elapsed();

    // The run.
    let cwd = match &req.cwd_rel {
        Some(r) => scratch.dir().join(r),
        None => scratch.dir().to_path_buf(),
    };
    let mut spec = mix
        .args(&req.command.args)
        .cwd(&cwd)
        .env("MIX_ENV", &req.mix_env)
        .stdin(StdioMode::Piped)
        .stdout(StdioMode::Piped)
        .stderr(StdioMode::Piped);
    for v in MIX_PATH_VARS {
        spec = spec.env_remove(v);
    }
    for (k, v) in &req.env {
        spec = spec.env(k, v);
    }
    on_event(PreviewEvent::Stage(Stage::Running));
    let t_run = Instant::now();
    let mut proc = match token.spawn(sup, &spec) {
        Ok(p) => p,
        Err(e) => {
            reservation.cancel();
            return Err(PreviewError::Spawn(e));
        }
    };
    reservation.attach_run(proc.run_id());
    let mut stdin = proc.take_stdin();
    let (tx, rx) = mpsc::channel();
    let readers = [
        proc.take_stdout().map(|o| reader(o, tx.clone(), true)),
        proc.take_stderr().map(|e| reader(e, tx.clone(), false)),
    ];
    drop(tx);
    let mut output: Vec<String> = Vec::new();
    let (mut out, mut err) = (Lines::default(), Lines::default());
    let mut last_data = Instant::now();
    let mut prompted = false;
    let stop_now = |proc: &mut ide_proc::OwnedProcess| {
        let _ = proc.stop(StopOptions {
            grace: Duration::ZERO,
            ..StopOptions::default()
        });
    };
    let emit = |line: String, output: &mut Vec<String>, on_event: &mut dyn FnMut(PreviewEvent)| {
        let line = scratch.display_line(&line);
        if output.len() < MAX_LINES {
            output.push(line.clone());
        }
        on_event(PreviewEvent::Line(line));
    };
    let exit = loop {
        // Output first.
        loop {
            match rx.try_recv() {
                Ok(Chunk::Out(b)) => {
                    last_data = Instant::now();
                    prompted = false;
                    let mut ls = Vec::new();
                    out.push(&b, |l| ls.push(l));
                    for l in ls {
                        emit(l, &mut output, &mut on_event);
                    }
                }
                Ok(Chunk::Err(b)) => {
                    last_data = Instant::now();
                    let mut ls = Vec::new();
                    err.push(&b, |l| ls.push(l));
                    for l in ls {
                        reservation.note_stderr_line(&l);
                        emit(l, &mut output, &mut on_event);
                    }
                }
                Err(_) => break,
            }
        }
        if control.is_cancelled() {
            stop_now(&mut proc);
            reservation.finish(None);
            return Err(PreviewError::Cancelled);
        }
        if !token.is_valid() {
            stop_now(&mut proc);
            reservation.finish(None);
            return Err(PreviewError::Revoked);
        }
        // A question: a partial stdout line, then silence.
        if !prompted && !out.tail.is_empty() && last_data.elapsed() >= PROMPT_IDLE {
            prompted = true;
            on_event(PreviewEvent::Prompt(
                scratch.display_line(&clean(&out.tail)),
            ));
        }
        if let Some(a) = control.next_answer() {
            if let Some(q) = out.take() {
                emit(format!("{q}{a}"), &mut output, &mut on_event);
            }
            prompted = false;
            if let Some(s) = stdin.as_mut() {
                let _ = s.write_all(a.as_bytes()).and_then(|()| s.write_all(b"\n"));
                let _ = s.flush();
            }
        }
        match proc.wait_timeout(Duration::from_millis(30)) {
            Ok(Some(e)) => break e,
            Ok(None) => {}
            Err(e) => {
                stop_now(&mut proc);
                reservation.finish(None);
                return Err(PreviewError::Spawn(e));
            }
        }
    };
    drop(stdin);
    // Descendants end with it; stop any left over, then read the rest (bounded).
    stop_now(&mut proc);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Chunk::Out(b)) => {
                let mut ls = Vec::new();
                out.push(&b, |l| ls.push(l));
                for l in ls {
                    emit(l, &mut output, &mut on_event);
                }
            }
            Ok(Chunk::Err(b)) => {
                let mut ls = Vec::new();
                err.push(&b, |l| ls.push(l));
                for l in ls {
                    emit(l, &mut output, &mut on_event);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() >= deadline => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    for r in readers.into_iter().flatten() {
        if r.is_finished() {
            let _ = r.join();
        }
    }
    for l in [out.take(), err.take()].into_iter().flatten() {
        emit(l, &mut output, &mut on_event);
    }
    timings.run = t_run.elapsed();
    reservation.finish(Some(exit));
    if exit != ExitInfo::Code(0) {
        return Err(PreviewError::Failed { exit, output });
    }

    on_event(PreviewEvent::Stage(Stage::Capturing));
    let t_cap = Instant::now();
    let changes = ChangeSet::capture(&scratch).map_err(PreviewError::Capture)?;
    timings.capture = t_cap.elapsed();
    let prefix = req.cwd_rel.as_deref().map(|r| format!("{r}/"));
    let steps = parse_steps(&output, |rel| {
        exists(&req.project, &changes, rel)
            || prefix
                .as_ref()
                .is_some_and(|p| exists(&req.project, &changes, &format!("{p}{rel}")))
    });
    let steps = match &prefix {
        Some(p) => qualify(steps, p, &req.project, &changes),
        None => steps,
    };
    Ok(Preview {
        command: req.command.clone(),
        changes,
        output,
        steps,
        setup: scratch.stats().clone(),
        timings,
    })
}

fn exists(root: &Path, changes: &ChangeSet, rel: &str) -> bool {
    changes.get(rel).is_some() || root.join(rel).is_file()
}

/// Umbrella apps print paths relative to the app: make them relative to the root.
fn qualify(steps: Vec<PostStep>, prefix: &str, root: &Path, changes: &ChangeSet) -> Vec<PostStep> {
    use super::steps::StepAction;
    let fix = |rel: String| {
        if exists(root, changes, &rel) {
            rel
        } else {
            format!("{prefix}{rel}")
        }
    };
    steps
        .into_iter()
        .map(|mut s| {
            s.actions = s
                .actions
                .into_iter()
                .map(|a| match a {
                    StepAction::Open { rel, line } => StepAction::Open {
                        rel: fix(rel),
                        line,
                    },
                    StepAction::Routes {
                        rel,
                        snippet,
                        scope,
                    } => StepAction::Routes {
                        rel: fix(rel),
                        snippet,
                        scope,
                    },
                    a => a,
                })
                .collect();
            s
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_the_partial_tail() {
        let mut l = Lines::default();
        let mut got = Vec::new();
        l.push(b"* creating a\n* crea", |s| got.push(s));
        l.push(b"ting b\nWould you like to proceed? [Yn] ", |s| got.push(s));
        assert_eq!(got, ["* creating a", "* creating b"]);
        assert_eq!(
            l.take().as_deref(),
            Some("Would you like to proceed? [Yn] ")
        );
        assert!(l.take().is_none());
        assert_eq!(clean(b"\x1b[32m* ok\x1b[0m\r\n"), "* ok");
    }

    /// A stand-in for Mix: `gen.fake` edits and creates files in its working directory,
    /// asks a question and prints an instruction; `gen.fail` exits 3.
    #[cfg(unix)]
    const FAKE_GEN: &str = r##"#!/bin/sh
PATH="$PATH:/usr/bin:/bin"
case "$1" in
  gen.fake)
    echo "* creating lib/new.ex"
    mkdir -p lib priv/repo/migrations
    echo "defmodule New do end" > lib/new.ex
    echo "# appended" >> lib/a.ex
    printf 'Would you like to proceed? [Yn] '
    read answer
    echo "answer=$answer env=$MIX_ENV build=${MIX_BUILD_PATH:-unset}"
    echo "migration" > priv/repo/migrations/20261219000000_x.exs
    echo ""
    echo "Add the live routes to your browser scope in lib/a.ex:"
    echo ""
    echo "    live \"/x\", XLive.Index, :index"
    echo ""
    echo "Generated in $(pwd)"
    ;;
  gen.fail) echo "** (Mix) nope" >&2; exit 3 ;;
esac
"##;

    #[cfg(unix)]
    fn request(fx: &crate::jobs::tests::unix::Fx, task: &str) -> PreviewRequest {
        std::fs::write(
            fx.project.join("mix.exs"),
            "defmodule P.MixProject do end\n",
        )
        .unwrap();
        std::fs::create_dir_all(fx.project.join("lib")).unwrap();
        std::fs::write(fx.project.join("lib/a.ex"), "defmodule A do end\n").unwrap();
        PreviewRequest {
            project: fx.project.clone(),
            cwd_rel: None,
            command: MixCommand {
                args: vec![task.into()],
            },
            env: vec![("MIX_BUILD_PATH".into(), "/nonexistent".into())],
            cache: fx.project.parent().unwrap().join("cache"),
            mix_env: "dev".into(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn previews_in_the_scratch_copy_with_a_prompt() {
        let fx = crate::jobs::tests::unix::fixture("gen-run");
        let mix = fx.tc.command(ToolKind::Mix).unwrap().program().to_owned();
        fx._t.write_exec(
            Path::new(&mix)
                .strip_prefix(fx._t.path())
                .unwrap()
                .to_str()
                .unwrap(),
            FAKE_GEN,
        );
        let queue = JobQueue::new(fx.sup.clone());
        let mut req = request(&fx, "gen.fake");
        // The caller's environment may not point Mix at the project's folders.
        req.env.clear();
        let control = Control::new();
        let mut events = Vec::new();
        let c = control.clone();
        let p = preview(&fx.sup, &queue, &fx.token, &fx.tc, &req, &control, |e| {
            if let PreviewEvent::Prompt(q) = &e {
                assert_eq!(q, "Would you like to proceed? [Yn] ");
                c.answer("y");
            }
            events.push(e);
        })
        .unwrap();
        let kinds: Vec<_> = p
            .changes
            .files
            .iter()
            .map(|f| (f.rel.as_str(), f.kind))
            .collect();
        use super::super::changes::ChangeKind::*;
        assert_eq!(
            kinds,
            [
                ("lib/a.ex", Modified),
                ("lib/new.ex", Created),
                ("priv/repo/migrations/20261219000000_x.exs", Created)
            ]
        );
        assert!(
            p.output
                .iter()
                .any(|l| l == "Would you like to proceed? [Yn] y")
        );
        assert!(
            p.output.iter().any(|l| l == "answer=y env=dev build=unset"),
            "{:?}",
            p.output
        );
        // Scratch paths are shown as the project's.
        let shown = format!("Generated in {}", fx.project.display());
        assert!(p.output.contains(&shown), "{:?}", p.output);
        assert!(
            p.steps
                .iter()
                .any(|s| s.text.starts_with("Add the live routes")
                    && s.snippet.as_deref() == Some("live \"/x\", XLive.Index, :index"))
        );
        assert!(events.contains(&PreviewEvent::Stage(Stage::Capturing)));
        // The project itself is untouched until apply.
        assert_eq!(
            std::fs::read_to_string(fx.project.join("lib/a.ex")).unwrap(),
            "defmodule A do end\n"
        );
        assert!(!fx.project.join("lib/new.ex").exists());
        // The queue recorded it as a finished user job.
        let r = queue.records();
        assert_eq!(r.len(), 1);
        assert!(r[0].outcome.success(), "{:?}", r[0].outcome);
        // Apply writes exactly the preview's bytes.
        p.changes.apply(&Default::default()).unwrap();
        for f in &p.changes.files {
            assert_eq!(
                std::fs::read(fx.project.join(&f.rel)).unwrap().as_slice(),
                f.after.as_deref().unwrap()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn failures_and_cancel() {
        let fx = crate::jobs::tests::unix::fixture("gen-fail");
        let mix = fx.tc.command(ToolKind::Mix).unwrap().program().to_owned();
        fx._t.write_exec(
            Path::new(&mix)
                .strip_prefix(fx._t.path())
                .unwrap()
                .to_str()
                .unwrap(),
            FAKE_GEN,
        );
        let queue = JobQueue::new(fx.sup.clone());
        let req = request(&fx, "gen.fail");
        match preview(
            &fx.sup,
            &queue,
            &fx.token,
            &fx.tc,
            &req,
            &Control::default(),
            |_| {},
        ) {
            Err(PreviewError::Failed { exit, output }) => {
                assert_eq!(exit, ExitInfo::Code(3));
                assert_eq!(output, ["** (Mix) nope"]);
            }
            other => panic!("{other:?}"),
        }
        // Cancelled at the question.
        let req = request(&fx, "gen.fake");
        let control = Control::new();
        let c = control.clone();
        let r = preview(&fx.sup, &queue, &fx.token, &fx.tc, &req, &control, |e| {
            if matches!(e, PreviewEvent::Prompt(_)) {
                c.cancel();
            }
        });
        assert!(matches!(r, Err(PreviewError::Cancelled)), "{r:?}");
        assert!(!fx.project.join("lib/new.ex").exists());
    }

    #[cfg(unix)]
    #[test]
    fn untrusted_runs_nothing() {
        let fx = crate::jobs::tests::unix::fixture("gen-g9");
        let queue = JobQueue::new(fx.sup.clone());
        let req = request(&fx, "gen.fake");
        let before = fx.sup.spawn_attempts();
        // A toolchain resolved without trust.
        let untrusted = crate::toolchain::resolve(&fx.sup, &crate::Request::untrusted(&fx.project));
        let after_resolve = fx.sup.spawn_attempts();
        let r = preview(
            &fx.sup,
            &queue,
            &fx.token,
            &untrusted,
            &req,
            &Control::default(),
            |_| {},
        );
        assert!(matches!(r, Err(PreviewError::Untrusted)));
        // A token for another folder.
        let mut other = crate::TrustStore::in_memory();
        let elsewhere = fx._t.mkdir("elsewhere");
        let t2 = other.trust(&elsewhere, None).unwrap();
        let r = preview(
            &fx.sup,
            &queue,
            &t2,
            &fx.tc,
            &req,
            &Control::default(),
            |_| {},
        );
        assert!(matches!(r, Err(PreviewError::Untrusted)));
        assert_eq!(fx.sup.spawn_attempts(), after_resolve);
        assert!(after_resolve >= before);
        assert!(!req.cache.exists(), "nothing was copied");
        assert!(queue.records().is_empty());
    }
}
