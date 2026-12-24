//! Time-to-work markers (ticket A-13; ADRs 0041, 0110): a thin layer over `ide-perf`.
//!
//! The app always records its phase markers in `ide-perf`'s ring (feature `trace` is always
//! on; a marker costs a clock read and a few atomic operations, and startup marks about
//! twenty). With `IRIDIS_TRACE=<file>` the trace is also written to a file, and with
//! `IRIDIS_TRACE_EXIT_AFTER=<phase>[,<phase>…]` the app quits once all those phases were
//! reached: that is how `cargo xtask perf-e2e` drives it. The About/Performance dialog reads
//! the same markers ([`ide_perf::trace::first_marks`]).

use std::sync::OnceLock;
use std::time::Instant;

pub use ide_perf::Phase;
use ide_perf::trace;

static START: OnceLock<Instant> = OnceLock::new();

/// Starts recording (to a file if the environment asks for it, else in memory) and marks
/// [`Phase::ProcessStart`]. Call first thing in `main`.
pub fn start() {
    START.get_or_init(Instant::now);
    ide_perf::init();
    trace::ensure_recording();
}

/// Marks `phase` now. Returns `true` if a perf run asked the app to stop here (the trace is
/// then written); the caller quits (see [`reached`]).
pub fn mark(phase: Phase) -> bool {
    ide_perf::mark(phase);
    before_finish(phase);
    ide_perf::finish_if(phase)
}

/// The phases a perf run stops after (`IRIDIS_TRACE_EXIT_AFTER`, only with `IRIDIS_TRACE`).
fn exit_phases() -> ide_perf::PhaseSet {
    static SET: OnceLock<ide_perf::PhaseSet> = OnceLock::new();
    *SET.get_or_init(|| {
        if std::env::var_os("IRIDIS_TRACE").is_none_or(|v| v.is_empty()) {
            return ide_perf::PhaseSet::EMPTY;
        }
        std::env::var("IRIDIS_TRACE_EXIT_AFTER")
            .ok()
            .and_then(|v| ide_perf::PhaseSet::parse(&v).ok())
            .unwrap_or(ide_perf::PhaseSet::EMPTY)
    })
}

/// C-05 step 9: before a perf run's trace may be written (an exit phase), the job queue
/// classifies the finished processes, so compiles that bypassed it are in the trace
/// (`compile.redundant`, ADR 0172). A scan of the bounded audit log; exit phases only.
fn before_finish(phase: Phase) {
    if exit_phases().contains(phase) {
        let found = crate::services::job_queue().scan_audit();
        if !found.is_empty() {
            log::warn!(
                "perf: {} compile(s) outside the job queue: {found:?}",
                found.len()
            );
        }
    }
}

/// `IRIDIS_PERF_S2F=1`: the `s2f.test` driver (ADR 0275). Stale runs are on for this run
/// only (not saved); once the restored file is visible, tests can run and Expert has
/// settled (ready, failed or off; a minute at most), the app inserts a line break at the
/// top of the active file and saves it. The scenario exits after [`Phase::TestResultShown`].
pub fn s2f_driver() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_S2F").is_some_and(|v| !v.is_empty()))
}

/// `IRIDIS_PERF_S2F=run-all`: the same driver, but it runs the whole suite (as "Run All
/// Tests" does) instead of editing; the scenario measures streaming a large run's results
/// (ADR 0270) and exits once the result is drawn.
pub fn s2f_run_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_S2F").is_some_and(|v| v == "run-all"))
}

/// `IRIDIS_PERF_RUNTIME=1`: the `runtime.refresh.*` driver (ADR 0346). Once the folder's
/// toolchain is ready the app starts an instrumented Run; when the helper attaches it makes
/// a full refresh (new tree, every supervisor expanded, a new 2,000-row process table), then
/// an incremental one, marking each from the click to the frame that draws it; then it stops
/// the run and quits. Nothing loads automatically on attach in this mode.
pub fn runtime_driver() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_RUNTIME").is_some_and(|v| !v.is_empty()))
}

/// `IRIDIS_PERF_TERMINAL=<file>`: the `terminal.cat` driver (C-06;
/// `docs/perf/c-06-terminal.md`). Once the folder is open the app opens a terminal, runs
/// `exec cat <file>` in the user's shell, and when the PTY closes logs the bytes per
/// second through the screen and the view's frame totals (frames, rows shaped, prepaint
/// time, the longest gap between frames), then quits.
pub fn terminal_driver() -> Option<&'static std::path::Path> {
    static ON: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    ON.get_or_init(|| {
        std::env::var_os("IRIDIS_PERF_TERMINAL")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
    })
    .as_deref()
}

/// `IRIDIS_PERF_GROUPS=<n>` (B-08, ADR 0784): once the first file is visible, the editor
/// is split until it has `n` groups (each new one to the right, showing the active file).
/// A warm `perf-e2e` scenario's warm-up run saves that layout, so the measured runs
/// restore a split (`ttw.s1` with a restored split layout); they already have `n` groups,
/// so nothing more is split.
pub fn groups() -> Option<usize> {
    static N: OnceLock<Option<usize>> = OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("IRIDIS_PERF_GROUPS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n| (2..=4).contains(n))
    })
}

/// `IRIDIS_PERF_APP=1`: the `s2f.app` driver (C-10, ADR 0472). Once the folder is trusted,
/// its toolchain usable and the file visible, the app fetches dependencies if `deps/` is
/// missing (through the job queue), starts an instrumented Run (`mix phx.server` on the
/// Phoenix fixture), waits for the server on `PORT` and for Expert to settle, types a
/// marker at the top of the active file and saves it. Once the edit is on disk, a thread
/// makes the request a browser's live reload would make (`GET /products`; Phoenix's code
/// reloader compiles on it). It marks [`Phase::AppResponseOk`] when the response shows the
/// marker, and [`Phase::AppReflected`] once the frame showing the session's "reloaded"
/// state is drawn.
pub fn app_driver() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_APP").is_some_and(|v| !v.is_empty()))
}

/// `IRIDIS_PERF_DIAG=1` (P-07): timestamped diagnostic lines on stderr (see [`diag_line`]).
pub fn diag() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("IRIDIS_PERF_DIAG").is_some_and(|v| !v.is_empty()))
}

/// With [`diag`]: one stderr line, stamped with Unix time in seconds (the clock a pipe
/// reader stamps GPUI's own `GPUI_MEASUREMENTS` lines with).
pub fn diag_line(what: std::fmt::Arguments<'_>) {
    if diag() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        eprintln!("diag {t:.4} {what}");
    }
}

/// Marks `phase` and quits the app if a perf run asked to stop once it was reached.
pub fn reached(phase: Phase, cx: &mut gpui_kit::App) {
    if mark(phase) {
        log::info!(
            "perf: {} reached; quitting (IRIDIS_TRACE_EXIT_AFTER)",
            phase.name()
        );
        crate::system_end::quit(cx);
    }
}

/// The first frame: records the GPU the window renders with in a perf run's trace
/// (`otherData.renderer`, reported by `cargo xtask perf-e2e`, ADR 0331), then marks
/// [`Phase::FirstFrame`].
pub fn first_frame(window: &mut gpui_kit::Window, cx: &mut gpui_kit::App) {
    if trace::writes_file()
        && let Some(g) = window.gpu_specs()
    {
        trace::set_renderer(format!(
            "{}; {}; {}{}",
            g.device_name,
            g.driver_name,
            g.driver_info,
            if g.is_software_emulated {
                " (software)"
            } else {
                ""
            }
        ));
    }
    reached(Phase::FirstFrame, cx);
}

/// A perf driver that measures inside one run (many frames, refreshes or lines) has
/// written its samples (ADR 0930): in a perf-e2e run, which has no exit phase for it,
/// write the trace now (renderer, suite counters) and quit. Elsewhere (a screenshot run)
/// nothing happens and the window stays.
pub fn driver_done(cx: &mut gpui_kit::App) {
    if write_trace() {
        log::info!("perf: driver done; trace written, quitting");
        crate::system_end::quit(cx);
    }
}

/// A perf-e2e run: the trace goes to a file (`IRIDIS_TRACE`).
pub fn e2e_run() -> bool {
    trace::writes_file()
}

/// Writes a perf-e2e run's trace file now (only with `IRIDIS_TRACE=<file>`). `true` if
/// this is such a run.
pub fn write_trace() -> bool {
    if !trace::writes_file() {
        return false;
    }
    if let Err(e) = trace::finish() {
        log::warn!("perf: could not write the trace: {e}");
    }
    true
}

/// Quits the app if a perf run is waiting for `phase` and it was already marked (by another
/// crate, e.g. `ide-lsp` marks [`Phase::ExpertReady`] on its own thread).
pub fn check_exit(phase: Phase, cx: &mut gpui_kit::App) {
    before_finish(phase);
    if ide_perf::finish_if(phase) {
        log::info!(
            "perf: {} reached; quitting (IRIDIS_TRACE_EXIT_AFTER)",
            phase.name()
        );
        crate::system_end::quit(cx);
    }
}

/// The startup phases shown in the About/Performance dialog, with their labels.
pub const SHOWN: [(Phase, &str); 13] = [
    (Phase::AppInit, "UI framework ready"),
    (Phase::WindowOpened, "Window opened"),
    (Phase::FirstFrame, "First frame (launch.cold)"),
    (Phase::SessionRead, "Session read"),
    (Phase::ProjectWalked, "Project walked"),
    (Phase::WorkspaceRestored, "Workspace restored"),
    (Phase::FileVisible, "Last file visible (ttw.s1)"),
    (Phase::SyntacticIndexReady, "Outline and symbols (ttw.s2)"),
    (Phase::WorkspaceIndexReady, "Workspace index with deps"),
    (Phase::ToolchainResolveEnd, "Toolchain resolved"),
    (Phase::ExpertReady, "Expert answers (ttw.s3)"),
    (Phase::FormatterPrepareEnd, "ExUnit formatter ready"),
    (Phase::FirstRunnable, "First test runnable (ttw.s4)"),
];

/// Milliseconds after `main()` at which each phase of [`SHOWN`] was first reached.
pub fn shown_marks() -> impl Iterator<Item = (&'static str, Option<f64>)> {
    let marks = trace::first_marks();
    SHOWN
        .iter()
        .map(move |&(p, label)| (label, marks[p.id() as usize].map(|ns| ns as f64 / 1e6)))
}

/// Milliseconds from the harness's launch to `main()`, when a perf run passed its launch time.
pub fn launch_to_main_ms() -> Option<f64> {
    trace::launch_to_start_ns().map(|ns| ns as f64 / 1e6)
}

/// Milliseconds since [`start`] (0 before it), for log lines.
pub fn get_elapsed_ms() -> f64 {
    START
        .get()
        .map_or(0.0, |s| s.elapsed().as_secs_f64() * 1000.0)
}

/// Some perf driver runs the app (no one is there to answer a dialog; ADR 0455).
pub fn any_driver() -> bool {
    crate::perf_edit::active()
        || s2f_driver()
        || app_driver()
        || runtime_driver()
        || terminal_driver().is_some()
        || warm_driver().is_some()
        || crate::macro_ui::driver::spec().is_some()
        || debug_driver()
        || crate::live_ui::perf::mode().is_some()
        || crate::runtime_ui::graph::driver::mode().is_some()
        || crate::readable::perf::file().is_some()
        || std::env::var_os("IRIDIS_PERF_GIT").is_some_and(|v| !v.is_empty())
        || std::env::var_os("IRIDIS_PERF_PHOENIX").is_some_and(|v| !v.is_empty())
}

/// `IRIDIS_PERF_DEBUG`: the debugger's perf-e2e driver (DBG-10, ADR 0557;
/// [`crate::debug_ui::perf`]).
pub fn debug_driver() -> bool {
    crate::debug_ui::perf::mode().is_some()
}

/// `IRIDIS_PERF_WARM`: the `warm.first_run` driver (ADR 0403). `1` (or anything but `off`)
/// turns warm-on-open on for this run (not saved; `envs = ["dev"]`, missing dependencies
/// fetched), waits for the warm-up to finish, then starts the first user run (`mix run -e
/// …` through the job queue, as Mix: Run Task… does) and marks [`Phase::RunFirstRunStart`]
/// at the "click" and [`Phase::RunFirstRunDone`] when its record reaches the UI thread.
/// `off` keeps warm-on-open off and starts the same run as soon as it could have started
/// (the cold comparison). `None`: no driver.
pub fn warm_driver() -> Option<bool> {
    static ON: OnceLock<Option<bool>> = OnceLock::new();
    *ON.get_or_init(|| match std::env::var("IRIDIS_PERF_WARM") {
        Ok(v) if v == "off" => Some(false),
        Ok(v) if !v.is_empty() => Some(true),
        _ => None,
    })
}
