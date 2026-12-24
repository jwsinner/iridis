//! "Debug" on a test (DBG-08; ADRs 0610-0613): from the gutter's test markers (their menu,
//! or Alt+click), the Tests view (the bug button and the context menu) and the Debug view's
//! Debug Again.
//!
//! The run is the test's own `mix test` command through the C-05 queue, like Run, with the
//! debugger added (`ide_exunit::DebugRun`: `+D`, the runtime helper, the capture of test
//! modules, `--trace`). Trust is checked first (G9), then the project's OTP (29+; an older
//! one is explained in the Debug view, as DBG-10's Debug button does). The helper's
//! connection is accepted off the UI thread while the run is queued and boots; the debug
//! session binds it in test-run mode, so breakpoints go by name and the first test waits
//! until they are armed. Results reach the Tests view as for any run. Stop detaches first
//! (every paused process resumes, the modules are restored), then cancels the run.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_exunit::{DebugRun, Target};
use ide_mix::jobs::JobId;
use ide_runtime::helper::{
    AttachError, HelperDist, RuntimeListener, RuntimeSession, default_cache_dir,
};

use super::Workspace;
use crate::debug_ui::{Start, launch};
use crate::exunit_ui::{debuggable, gutter, shared};

/// Debug test runs' serials in the debug service, apart from the runtime's run serials.
const TEST_SERIAL: u64 = 1 << 48;

/// How long Stop waits for the detach to land before it cancels the run.
const DETACH_WAIT: Duration = Duration::from_millis(1000);

/// The workspace's debug test runs.
#[derive(Default)]
pub(super) struct TestDebugState {
    active: Option<TestDebug>,
    /// The last debugged target, for Debug Again.
    last: Option<(Target, SharedString)>,
    dist: Option<Arc<HelperDist>>,
}

struct TestDebug {
    job: JobId,
    serial: u64,
    /// The helper's connection (the session's transport), once the VM connected.
    session: Option<RuntimeSession>,
    /// Tells the accept thread to give up (the run ended before the VM connected).
    give_up: Arc<AtomicBool>,
    _accept: Task<()>,
}

impl Drop for TestDebug {
    fn drop(&mut self) {
        self.give_up.store(true, Ordering::Release);
    }
}

impl TestDebugState {
    /// A debug test run is queued or running.
    pub(super) fn active(&self) -> bool {
        self.active.is_some()
    }

    /// The active run's job.
    pub(super) fn job(&self) -> Option<JobId> {
        self.active.as_ref().map(|t| t.job)
    }

    /// The debug service's serial of the active run.
    pub(super) fn serial(&self) -> Option<u64> {
        self.active.as_ref().map(|t| t.serial)
    }
}

impl Workspace {
    /// Debug on a gutter test marker.
    pub(super) fn gutter_debug(
        &mut self,
        path: std::path::PathBuf,
        row: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared = self.tests_ui.service.read(cx).shared();
        let node = {
            let s = shared::lock(&shared);
            gutter::node_on_row(&s.catalog, &path, row).map(|id| {
                let n = s.catalog.node(id);
                (id, s.catalog.str(n.label).to_owned(), n.kind)
            })
        };
        if let Some((id, label, kind)) = node {
            let what = match kind {
                ide_exunit::NodeKind::Module => "Debug module",
                ide_exunit::NodeKind::Describe => "Debug describe",
                _ => "Debug test",
            };
            self.debug_tests(
                Target::Node(id),
                format!("{what} {label}").into(),
                window,
                cx,
            );
        }
    }

    /// Debug `target` (after offering to save unsaved files). Says why when it cannot:
    /// untrusted, no toolchain, OTP older than 29, a debug session already running.
    pub(super) fn debug_tests(
        &mut self,
        target: Target,
        title: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.needs_trust(cx) {
            self.debug
                .service
                .update(cx, |s, cx| s.refused(Start::Untrusted, cx));
            return;
        }
        if let Some(why) = self.tests_ui.service.read(cx).blocked() {
            self.status.update(cx, |s, cx| s.notice(why, cx));
            return;
        }
        if !debuggable(target) {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "Debug runs the tests of named files: pick a file, module, describe or test"
                        .into(),
                    cx,
                )
            });
            return;
        }
        if let Err(why) = self.tests_ui.service.read(cx).command(target, &[]) {
            self.status.update(cx, |s, cx| s.notice(why, cx));
            return;
        }
        let otp = self.tests_ui.service.read(cx).otp();
        if let Err(found) = launch::otp_check(
            otp.as_ref().map(|o| o.0),
            otp.as_ref().map(|o| o.1.as_str()),
        ) {
            self.debug
                .service
                .update(cx, |s, cx| s.refused(Start::NeedsOtp(found), cx));
            self.show_debug(window, cx);
            self.status.update(cx, |s, cx| {
                s.notice("Debug test: the debugger needs OTP 29 or later".into(), cx)
            });
            return;
        }
        let busy = self.debug.test.active()
            || matches!(
                self.debug.service.read(cx).start,
                Start::Running(_) | Start::Starting
            );
        if busy {
            self.show_debug(window, cx);
            self.status.update(cx, |s, cx| {
                s.notice(
                    "A debug session is running: stop it first (Debug view, Stop)".into(),
                    cx,
                )
            });
            return;
        }
        self.with_saved(window, cx, move |this, _, cx| {
            this.debug_tests_start(target, title, cx)
        });
    }

    fn debug_tests_start(&mut self, target: Target, title: SharedString, cx: &mut Context<Self>) {
        let dist = match self.debug.test.dist.clone() {
            Some(d) => d,
            None => {
                let installed = default_cache_dir()
                    .ok_or_else(|| "no user cache directory".to_owned())
                    .and_then(|dir| {
                        HelperDist::install(&dir)
                            .map_err(|e| format!("installing the runtime helper: {e}"))
                    });
                match installed {
                    Ok(d) => {
                        let d = Arc::new(d);
                        self.debug.test.dist = Some(d.clone());
                        d
                    }
                    Err(e) => {
                        self.status
                            .update(cx, |s, cx| s.notice(format!("Debug test: {e}").into(), cx));
                        return;
                    }
                }
            }
        };
        let listener = match RuntimeListener::bind() {
            Ok(l) => l,
            Err(e) => {
                self.status
                    .update(cx, |s, cx| s.notice(format!("Debug test: {e}").into(), cx));
                return;
            }
        };
        let debug = DebugRun {
            helper: (*dist).clone(),
            channel_env: listener.env_vars().to_vec(),
        };
        let unsaved = self.tests_unsaved(cx);
        let started = self.tests_ui.service.update(cx, |t, cx| {
            t.debug(target, title.clone(), debug, &unsaved, cx)
        });
        let job = match started {
            Ok(id) => id,
            Err(why) => {
                self.status.update(cx, |s, cx| s.notice(why, cx));
                return;
            }
        };
        log::info!("debug: test run {job} started: {title}");
        let serial = TEST_SERIAL | job.0;
        let give_up = Arc::new(AtomicBool::new(false));
        let (tx, rx) = async_channel::bounded::<RuntimeSession>(1);
        {
            let give_up = give_up.clone();
            let t0 = Instant::now();
            let spawned = std::thread::Builder::new()
                .name("iridis-debug-test-accept".into())
                .spawn(move || {
                    while !give_up.load(Ordering::Acquire) {
                        match listener.accept(Duration::from_millis(250)) {
                            Ok(s) => {
                                log::info!(
                                    "debug: test run's VM connected after {} ms",
                                    t0.elapsed().as_millis()
                                );
                                let _ = tx.send_blocking(s);
                                return;
                            }
                            Err(AttachError::NotConnected) => {}
                            Err(e) => {
                                log::warn!("debug: the test run's helper did not attach: {e}");
                                return;
                            }
                        }
                    }
                });
            if let Err(e) = spawned {
                log::warn!("debug: no accept thread: {e}");
            }
        }
        let accept = cx.spawn(async move |this, cx| {
            if let Ok(rs) = rx.recv().await {
                this.update(cx, |this, cx| this.debug_test_attached(serial, rs, cx))
                    .ok();
            }
        });
        self.debug.test.active = Some(TestDebug {
            job,
            serial,
            session: None,
            give_up,
            _accept: accept,
        });
        self.debug.test.last = Some((target, title.clone()));
        self.debug
            .service
            .update(cx, |s, cx| s.starting_test(title, cx));
        cx.notify();
    }

    /// The run's VM connected: bind its DEBUG lane in test-run mode.
    fn debug_test_attached(&mut self, serial: u64, mut rs: RuntimeSession, cx: &mut Context<Self>) {
        let Some(t) = self
            .debug
            .test
            .active
            .as_mut()
            .filter(|t| t.serial == serial)
        else {
            return;
        };
        let client = rs.client().clone();
        if let Some(lane) = rs.take_debug_lane() {
            self.debug
                .service
                .update(cx, |s, cx| s.bind_test_run(serial, client, lane, cx));
        } else {
            self.status.update(cx, |s, cx| {
                s.notice(
                    "Debug test: the VM offers no debugger (it needs OTP 29+ and +D)".into(),
                    cx,
                )
            });
        }
        t.session = Some(rs);
    }

    /// The tests changed (a run may have ended): a finished debug test run ends the debug
    /// session's run.
    pub(super) fn debug_tests_changed(&mut self, cx: &mut Context<Self>) {
        let Some(job) = self.debug.test.active.as_ref().map(|t| t.job) else {
            return;
        };
        if !self.tests_ui.service.read(cx).is_over(job) {
            return;
        }
        if let Some(t) = self.debug.test.active.take() {
            log::info!("debug: test run {} ended", t.job);
            let serial = t.serial;
            self.debug
                .service
                .update(cx, |s, cx| s.run_ended(serial, cx));
        }
        cx.notify();
    }

    /// Stop on a debug test run: detach (every paused process resumes and the modules are
    /// restored), then cancel the run. Returns whether a debug test run was active.
    pub(super) fn debug_tests_stop(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(job) = self.debug.test.active.as_ref().map(|t| t.job) else {
            return false;
        };
        let attached = self.debug.service.read(cx).attached();
        if !attached {
            self.tests_ui.service.update(cx, |t, _| t.cancel(job));
            return true;
        }
        self.debug.service.update(cx, |s, cx| s.detach(cx));
        let deadline = Instant::now() + DETACH_WAIT;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                let done = this
                    .update(cx, |this, cx| {
                        !this.debug.service.read(cx).attached() || Instant::now() >= deadline
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
            this.update(cx, |this, cx| {
                this.tests_ui.service.update(cx, |t, _| t.cancel(job))
            })
            .ok();
        })
        .detach();
        true
    }

    /// The Debug view's Debug Again: the last debugged target.
    pub(super) fn debug_tests_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.debug.test.last.clone() {
            Some((target, title)) => self.debug_tests(target, title, window, cx),
            None => self.debug_app(window, cx),
        }
    }
}
