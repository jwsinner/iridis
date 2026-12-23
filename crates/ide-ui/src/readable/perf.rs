//! The `log.flood` driver (O-01; ADR 0808): `IRIDIS_PERF_LOG_FLOOD=<file>`.
//!
//! Once the first file is visible, the app opens a readable view in the editor area fed
//! exactly as the run console is (a `LogBuf` that a reader thread appends to and wakes the
//! UI; the UI kicks the feed thread, which recognises the new complete lines), and a
//! thread appends `<file>` to it at full speed in 4 KiB chunks, the way a pipe reader does.
//! When every line is shown it logs one `perf: log.flood …` line (and writes JSON to
//! `IRIDIS_PERF_LOG_FLOOD_OUT` if set, whose `metrics` are the `log-flood-50k` perf-e2e
//! scenario's samples, ADR 0931; in such a run the trace is written then), then quits:
//!
//! - **frame work**: the view's own work per frame: `render`, and the rows it lays out
//!   (the list's processor), wall time;
//! - **line latency**: from a chunk's append to the start of the first frame that shows
//!   its last line (Readable: recognised and in the rows; Raw: in the buffer);
//! - **append**: the reader thread's cost per chunk (lock wait and `LogBuf::push`), which
//!   O-01 must leave unchanged (the feed copies lines under the same lock).
//!
//! `IRIDIS_PERF_LOG_FLOOD_RATE=<lines/s>` paces the appends (default: full speed).
//! `IRIDIS_PERF_LOG_FLOOD_LINES=<n>` repeats the file to `n` lines (the proposed
//! `log-flood-50k` fixture is the committed flood sample at 50,000).
//! `IRIDIS_PERF_LOG_FLOOD_RAW=1` runs the console's Raw path only: no feed thread, the
//! buffer's lines drawn as before O-01. Paired with a default run it is the A/B of the
//! console's append cost.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The driver's file, if on.
pub fn file() -> Option<&'static Path> {
    static ON: OnceLock<Option<PathBuf>> = OnceLock::new();
    ON.get_or_init(|| {
        std::env::var_os("IRIDIS_PERF_LOG_FLOOD")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
    .as_deref()
}

/// Raw mode (the console's path before O-01).
pub fn raw() -> bool {
    std::env::var_os("IRIDIS_PERF_LOG_FLOOD_RAW").is_some_and(|v| v == "1")
}

/// `IRIDIS_PERF_LOG_FLOOD_LINES=<n>`: the file is repeated and cut at `n` lines.
pub fn lines() -> Option<usize> {
    std::env::var("IRIDIS_PERF_LOG_FLOOD_LINES")
        .ok()?
        .parse()
        .ok()
        .filter(|n| *n > 0)
}

/// `text` repeated and cut at `n` lines (`n` unset: as it is). The same bytes as
/// `for i in $(seq k); do cat file; done | head -n n` (ADR 0808's fixture).
pub fn repeat_to(text: Vec<u8>, n: Option<usize>) -> Vec<u8> {
    let Some(n) = n else { return text };
    if text.is_empty() {
        return text;
    }
    let mut text = text;
    if !text.ends_with(b"\n") {
        text.push(b'\n');
    }
    let mut out = Vec::new();
    let mut left = n;
    while left > 0 {
        for line in text.split_inclusive(|b| *b == b'\n') {
            if left == 0 {
                break;
            }
            out.extend_from_slice(line);
            left -= 1;
        }
    }
    out
}

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static FRAMES: RefCell<Vec<(Instant, u64, u64)>> = const { RefCell::new(Vec::new()) };
}

/// The driver measures on this (the UI) thread.
pub fn arm() {
    ON.with(|o| o.set(true));
}

/// Whether frames are measured.
pub fn armed() -> bool {
    ON.with(|o| o.get())
}

/// Adds view work to the current frame (the one [`frame`] opened last).
pub fn add_work(d: Duration) {
    if armed() {
        FRAMES.with(|f| {
            if let Some(last) = f.borrow_mut().last_mut() {
                last.2 += d.as_nanos() as u64;
            }
        });
    }
}

/// A frame starts showing lines up to `shown` (absolute).
pub fn frame(shown: u64) {
    if armed() {
        FRAMES.with(|f| f.borrow_mut().push((Instant::now(), shown, 0)));
    }
}

/// What the appending thread recorded.
#[derive(Default)]
pub struct Producer {
    /// `(lines in the buffer after the chunk, when)`.
    pub pushes: Vec<(u64, Instant)>,
    /// Per-chunk append cost (ns).
    pub append_ns: Vec<u64>,
    pub start: Option<Instant>,
    pub end: Option<Instant>,
    pub lines: u64,
}

/// Shared with the producer thread.
pub type Shared = Arc<Mutex<Producer>>;

fn pct(v: &mut [f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let i = ((v.len() as f64 - 1.0) * p / 100.0).round() as usize;
    v[i]
}

/// The report line and JSON, from the frames since [`arm`].
pub fn report(p: &Producer, raw: bool) -> (String, String) {
    let frames = FRAMES.with(|f| f.borrow().clone());
    let (t0, t1) = (
        p.start.unwrap_or_else(Instant::now),
        p.end.unwrap_or_else(Instant::now),
    );
    // Frames from the first append on (the view's first frames are before the flood).
    let flood: Vec<&(Instant, u64, u64)> = frames.iter().filter(|f| f.0 >= t0).collect();
    let mut work: Vec<f64> = flood.iter().map(|f| f.2 as f64 / 1e6).collect();
    let each = work
        .iter()
        .map(|w| format!("{w:.3}"))
        .collect::<Vec<_>>()
        .join(",");
    let n_frames = work.len();
    let (w50, w95, wmax) = (
        pct(&mut work, 50.0),
        pct(&mut work, 95.0),
        work.last().copied().unwrap_or(0.0),
    );
    let frames_each = each;
    let mut lat: Vec<f64> = Vec::with_capacity(p.pushes.len());
    let mut j = 0;
    for &(lines, at) in &p.pushes {
        while j < flood.len() && (flood[j].1 < lines || flood[j].0 < at) {
            j += 1;
        }
        if let Some(f) = flood.get(j) {
            lat.push(f.0.duration_since(at).as_secs_f64() * 1e3);
        }
    }
    let shown_all = lat.len() == p.pushes.len();
    let lat_each = lat
        .iter()
        .map(|l| format!("{l:.3}"))
        .collect::<Vec<_>>()
        .join(",");
    let (l50, l95, lmax) = (
        pct(&mut lat, 50.0),
        pct(&mut lat, 95.0),
        lat.last().copied().unwrap_or(0.0),
    );
    let mut app: Vec<f64> = p.append_ns.iter().map(|n| *n as f64 / 1e3).collect();
    let app_total = app.iter().sum::<f64>() / 1e3;
    let (a50, a95) = (pct(&mut app, 50.0), pct(&mut app, 95.0));
    let secs = t1.duration_since(t0).as_secs_f64();
    let mode = if raw { "raw" } else { "readable" };
    let line = format!(
        "perf: log.flood mode={mode} rate={} lines={} append_s={secs:.3} frames={n_frames} \
         frame_work_ms p50={w50:.2} p95={w95:.2} max={wmax:.2} \
         latency_ms p50={l50:.1} p95={l95:.1} max={lmax:.1} all_shown={shown_all} \
         append_us_per_chunk p50={a50:.1} p95={a95:.1} append_total_ms={app_total:.1} chunks={}",
        std::env::var("IRIDIS_PERF_LOG_FLOOD_RATE").unwrap_or_else(|_| "full".into()),
        p.lines,
        p.append_ns.len()
    );
    let json = format!(
        "{{\"mode\":\"{mode}\",\"rate\":\"{}\",\"lines\":{},\"append_s\":{secs:.4},\"frames\":{n_frames},\
         \"frame_work_ms\":{{\"p50\":{w50:.3},\"p95\":{w95:.3},\"max\":{wmax:.3},\"each\":[{frames_each}]}},\
         \"latency_ms\":{{\"p50\":{l50:.2},\"p95\":{l95:.2},\"max\":{lmax:.2}}},\
         \"all_shown\":{shown_all},\
         \"append_us_per_chunk\":{{\"p50\":{a50:.2},\"p95\":{a95:.2}}},\
         \"append_total_ms\":{app_total:.2},\"chunks\":{},\
         \"metrics\":{{\"log.flood.frame\":[{frames_each}],\"log.flood.latency\":[{lat_each}]}}}}\n",
        std::env::var("IRIDIS_PERF_LOG_FLOOD_RATE").unwrap_or_else(|_| "full".into()),
        p.lines,
        p.append_ns.len()
    );
    // A perf-e2e run's trace (renderer, suite counters): the driver quits right after.
    crate::perf::write_trace();
    (line, json)
}

#[cfg(test)]
mod tests {
    use super::repeat_to;

    #[test]
    fn the_file_repeats_to_n_lines() {
        assert_eq!(repeat_to(b"a\nb\n".to_vec(), None), b"a\nb\n");
        assert_eq!(repeat_to(b"a\nb\n".to_vec(), Some(5)), b"a\nb\na\nb\na\n");
        assert_eq!(repeat_to(b"a\nb".to_vec(), Some(3)), b"a\nb\na\n");
        assert!(repeat_to(Vec::new(), Some(3)).is_empty());
    }
}
