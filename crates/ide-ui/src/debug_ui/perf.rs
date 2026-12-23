//! `IRIDIS_PERF_DEBUG`: the debugger's perf driver (DBG-10; ADR 0557).
//!
//! - `IRIDIS_PERF_DEBUG=break` (or `1`): once the folder is trusted and its toolchain
//!   usable, set a breakpoint at `IRIDIS_PERF_DEBUG_BP` (default
//!   `lib/shop_web/controllers/product_controller.ex:7`, the `phoenix` fixture), start Debug,
//!   wait until the breakpoint is armed, then make one HTTP request (`GET /products` on
//!   `PORT`, default 4000) from a thread. [`Phase::DebugHit`] is marked at the VM's own hit
//!   time and [`Phase::DebugBreakShown`] when the frame showing the stop was presented: the
//!   `debug.break` metric (perf-e2e `exit_after = "debug.break_shown"`).
//! - `IRIDIS_PERF_DEBUG=timeline:<out.json>`: the same start, then load: a storm of
//!   `IRIDIS_PERF_DEBUG_STORM` (default 200) concurrent requests that all pause, Resume All,
//!   then `IRIDIS_PERF_DEBUG_THREADS` (default 8) request loops for
//!   `IRIDIS_PERF_DEBUG_SECS` (default 10) seconds, each stop resumed by the driver as soon
//!   as it is shown. Throughout, a frame callback chain redraws the window every frame and
//!   records frame starts. The JSON has the frame gaps (the UI thread's longest stall), the
//!   hit-to-shown latency of every stop, and the UI thread's time per snapshot.
//! - `IRIDIS_PERF_DEBUG=hold`: the same start and request, and the process stays paused
//!   (screenshots and demos: the window shows a real stop to look at). At the stop the
//!   driver evaluates each `;;`-separated expression of `IRIDIS_PERF_DEBUG_EVAL`, adds each
//!   of `IRIDIS_PERF_DEBUG_WATCH` as a watch, and shows the tab `IRIDIS_PERF_DEBUG_TAB`
//!   (`watches`, `console`, `breakpoints`) (DBG-05).
//!   DBG-07's parts for screenshots of the Mailbox, Callers and History tabs and of a raise
//!   stop: `IRIDIS_PERF_DEBUG_TAB` also takes `mailbox`, `callers`, `history`;
//!   `IRIDIS_PERF_DEBUG_SCOPE=<Name>|<pattern>` scopes the breakpoint to that GenServer
//!   handling a matching message; `IRIDIS_PERF_DEBUG_PATH` is the request path (default
//!   `/products`), `IRIDIS_PERF_DEBUG_REQUESTS` how many requests are sent (300 ms apart),
//!   and `IRIDIS_PERF_DEBUG_RAISE=1` turns Break on Raise on.
//!   DBG-06: `IRIDIS_PERF_DEBUG_STEPS=<n>` steps n times from that stop
//!   (`IRIDIS_PERF_DEBUG_STEP=over|into|out`, over by default) and holds the last stop.
//! - `debug.step` needs DBG-04's engine: when it reports `step`, the driver will step once
//!   after the first stop ([`Phase::DebugStepSent`] → [`Phase::DebugStepShown`]).

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::perf::Phase;

/// The driver's mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One stop, `debug.break`.
    Break,
    /// One stop, left paused.
    Hold,
    /// One stop, then one Step Over: `debug.step` (DBG-04).
    Step,
    /// The frame timeline under load, written to this file.
    Timeline(PathBuf),
}

/// The mode from `IRIDIS_PERF_DEBUG` (read once).
pub fn mode() -> Option<&'static Mode> {
    static M: OnceLock<Option<Mode>> = OnceLock::new();
    M.get_or_init(|| {
        let v = std::env::var("IRIDIS_PERF_DEBUG").ok()?;
        match v.as_str() {
            "" => None,
            "1" | "break" => Some(Mode::Break),
            "hold" => Some(Mode::Hold),
            "step" => Some(Mode::Step),
            t => t
                .strip_prefix("timeline:")
                .map(|p| Mode::Timeline(PathBuf::from(p))),
        }
    })
    .as_ref()
}

/// The breakpoint the driver sets: (project-relative file, line).
pub fn breakpoint() -> (PathBuf, u32) {
    let v = std::env::var("IRIDIS_PERF_DEBUG_BP")
        .unwrap_or_else(|_| "lib/shop_web/controllers/product_controller.ex:7".to_owned());
    match v.rsplit_once(':') {
        Some((f, l)) => (PathBuf::from(f), l.parse().unwrap_or(7)),
        None => (PathBuf::from(v), 7),
    }
}

/// `;;`-separated expressions of the environment variable `name` (DBG-05's hold mode).
pub fn exprs(name: &str) -> Vec<String> {
    std::env::var(name)
        .map(|v| {
            v.split(";;")
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The request path (`IRIDIS_PERF_DEBUG_PATH`, default `/products`).
pub fn path() -> String {
    std::env::var("IRIDIS_PERF_DEBUG_PATH")
        .ok()
        .filter(|p| p.starts_with('/'))
        .unwrap_or_else(|| "/products".to_owned())
}

/// How many requests the hold driver sends (`IRIDIS_PERF_DEBUG_REQUESTS`, default 1).
pub fn requests() -> usize {
    env_num("IRIDIS_PERF_DEBUG_REQUESTS", 1).clamp(1, 16) as usize
}

/// A message scope for the breakpoint: (GenServer name, pattern), from
/// `IRIDIS_PERF_DEBUG_SCOPE=<Name>|<pattern>` (DBG-07).
pub fn scope() -> Option<(String, String)> {
    let v = std::env::var("IRIDIS_PERF_DEBUG_SCOPE").ok()?;
    let (n, p) = v.split_once('|')?;
    Some((n.trim().to_owned(), p.trim().to_owned()))
}

/// Whether the driver turns Break on Raise on (`IRIDIS_PERF_DEBUG_RAISE=1`, DBG-07).
pub fn break_on_raise() -> bool {
    std::env::var("IRIDIS_PERF_DEBUG_RAISE").is_ok_and(|v| v == "1")
}

/// Steps the hold driver takes after the first stop, and their kind
/// (`IRIDIS_PERF_DEBUG_STEPS=<n>`, `IRIDIS_PERF_DEBUG_STEP=over|into|out`; DBG-06's
/// screenshots of a pipeline part-way through). The process stays paused after the last.
pub fn hold_steps() -> (u32, ide_debug::wire::StepKind) {
    let kind = match std::env::var("IRIDIS_PERF_DEBUG_STEP").as_deref() {
        Ok("into") => ide_debug::wire::StepKind::Into,
        Ok("out") => ide_debug::wire::StepKind::Out,
        _ => ide_debug::wire::StepKind::Over,
    };
    (env_num("IRIDIS_PERF_DEBUG_STEPS", 0).min(32) as u32, kind)
}

/// Steps the hold driver has taken.
pub static HOLD_STEPPED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// The server port (`PORT`, as the fixture's `config/dev.exs` reads it).
pub fn port() -> u16 {
    std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(4000)
}

fn env_num(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Concurrent requests of the storm.
pub fn storm() -> usize {
    env_num("IRIDIS_PERF_DEBUG_STORM", 200) as usize
}

/// Request loops after the storm.
pub fn threads() -> usize {
    env_num("IRIDIS_PERF_DEBUG_THREADS", 8) as usize
}

/// How long the loops run.
pub fn secs() -> Duration {
    Duration::from_secs(env_num("IRIDIS_PERF_DEBUG_SECS", 10))
}

/// Where the driver is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Waiting for trust and the toolchain.
    #[default]
    Idle,
    /// Breakpoint set, Debug started; waiting for the breakpoint to be armed.
    Starting,
    /// The first request is out.
    Requested,
    /// Timeline: the storm is out.
    Storm,
    /// Timeline: request loops are running.
    Loops,
    /// Step: the Step Over is out.
    Stepped,
    /// Finished.
    Done,
}

/// What the timeline records (UI thread only).
#[derive(Default)]
pub struct Timeline {
    /// Frame callback times.
    pub frames: Vec<Instant>,
    /// Hit (VM) → shown (frame presented), ms, per stop.
    pub hit_to_shown: Vec<f64>,
    /// Hit (VM) → the stop on the UI thread (the snapshot taken in), ms, per stop.
    pub hit_to_ui: Vec<f64>,
    /// UI-thread time to take in one snapshot, µs.
    pub handle_us: Vec<f64>,
    /// Frames are being recorded.
    pub recording: bool,
    /// Stops shown.
    pub stops: u64,
    /// When the loops started.
    pub loops_from: Option<Instant>,
    /// Processes paused at once at the storm's peak.
    pub storm_peak: usize,
    /// Storm: all paused → shown, ms.
    pub storm_shown_ms: Option<f64>,
}

thread_local! {
    /// The driver's stage and the timeline.
    pub static STATE: RefCell<(Stage, Timeline)> = RefCell::new((Stage::Idle, Timeline::default()));
}

/// The stage.
pub fn stage() -> Stage {
    STATE.with(|s| s.borrow().0)
}

/// Sets the stage.
pub fn set_stage(st: Stage) {
    STATE.with(|s| s.borrow_mut().0 = st);
}

/// The frame that shows a stop was presented (`t_hit`: the VM's hit, on our clock).
pub fn break_shown(t_hit: Option<Instant>, cx: &mut gpui_kit::App) {
    let Some(m) = mode() else { return };
    if let Some(t) = t_hit {
        let ms = t.elapsed().as_secs_f64() * 1e3;
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.1.hit_to_shown.push(ms);
            s.1.stops += 1;
        });
        log::info!("perf: debug: hit → shown {ms:.2} ms");
    }
    if *m == Mode::Break {
        crate::perf::reached(Phase::DebugBreakShown, cx);
    } else {
        ide_perf::mark(Phase::DebugBreakShown);
    }
}

/// A stop reached the UI thread (`t_hit`: the VM's hit, on our clock).
pub fn stop_seen(t_hit: Option<Instant>) {
    let (Some(_), Some(t)) = (mode(), t_hit) else {
        return;
    };
    let ms = t.elapsed().as_secs_f64() * 1e3;
    STATE.with(|s| s.borrow_mut().1.hit_to_ui.push(ms));
    log::info!("perf: debug: hit → UI thread {ms:.2} ms");
}

/// UI-thread time to take in a snapshot (timeline only).
pub fn handled(d: Duration) {
    if matches!(mode(), Some(Mode::Timeline(_))) {
        STATE.with(|s| s.borrow_mut().1.handle_us.push(d.as_secs_f64() * 1e6));
    }
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let i = ((s.len() - 1) as f64 * p).round() as usize;
    s[i]
}

fn stats(v: &[f64]) -> String {
    format!(
        "{{\"n\": {}, \"p50\": {:.3}, \"p95\": {:.3}, \"p99\": {:.3}, \"max\": {:.3}}}",
        v.len(),
        pct(v, 0.5),
        pct(v, 0.95),
        pct(v, 0.99),
        v.iter().copied().fold(0.0, f64::max)
    )
}

/// The timeline as JSON.
pub fn timeline_json(t: &Timeline) -> String {
    let gaps: Vec<f64> = t
        .frames
        .windows(2)
        .map(|w| (w[1] - w[0]).as_secs_f64() * 1e3)
        .collect();
    let over = |ms: f64| gaps.iter().filter(|g| **g > ms).count();
    format!(
        "{{\n  \"frames\": {},\n  \"frame_gap_ms\": {},\n  \"gaps_over_33ms\": {},\n  \"gaps_over_50ms\": {},\n  \"gaps_over_100ms\": {},\n  \"stops\": {},\n  \"hit_to_shown_ms\": {},\n  \"hit_to_ui_ms\": {},\n  \"snapshot_handle_us\": {},\n  \"storm_peak_paused\": {},\n  \"storm_all_paused_shown_ms\": {}\n}}\n",
        t.frames.len(),
        stats(&gaps),
        over(33.4),
        over(50.0),
        over(100.0),
        t.stops,
        stats(&t.hit_to_shown),
        stats(&t.hit_to_ui),
        stats(&t.handle_us),
        t.storm_peak,
        t.storm_shown_ms
            .map_or("null".to_owned(), |v| format!("{v:.3}")),
    )
}

/// A plain HTTP/1.0 GET on 127.0.0.1 (perf driver only): the status.
pub fn http_get(port: u16, path: &str, timeout: Duration) -> std::io::Result<u16> {
    use std::io::{Read as _, Write as _};
    let mut s = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_secs(2),
    )?;
    s.set_read_timeout(Some(timeout))?;
    write!(s, "GET {path} HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")?;
    let mut out = Vec::new();
    s.read_to_end(&mut out)?;
    let text = String::from_utf8_lossy(&out[..out.len().min(64)]).into_owned();
    Ok(text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_json_reports_gaps_and_latencies() {
        let t0 = Instant::now();
        let t = Timeline {
            frames: vec![
                t0,
                t0 + Duration::from_millis(16),
                t0 + Duration::from_millis(60),
            ],
            hit_to_shown: vec![1.0, 2.0, 3.0],
            stops: 3,
            ..Timeline::default()
        };
        let j = timeline_json(&t);
        assert!(j.contains("\"frames\": 3"), "{j}");
        assert!(j.contains("\"gaps_over_33ms\": 1"), "{j}");
        assert!(
            j.contains("\"hit_to_shown_ms\": {\"n\": 3, \"p50\": 2.000"),
            "{j}"
        );
    }
}
