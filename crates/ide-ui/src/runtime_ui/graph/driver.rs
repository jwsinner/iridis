//! `IRIDIS_PERF_GRAPH`: the supervision graph's demo and measurement driver (E-06; ADR
//! 0730). Once the folder is trusted and its toolchain usable the app opens the RUNTIME
//! view, Runs the project, waits for the first look at its tree and switches SUPERVISION to
//! the graph. Then, by mode:
//!
//! - `overview`: selects `IRIDIS_PERF_GRAPH_SELECT` (default `OtpLab.Config`).
//! - `search`: types `IRIDIS_PERF_GRAPH_QUERY` (default `worker`) into the graph's search.
//! - `metric`: colours by memory (loads the process table).
//! - `flash`: kills the selected node's process through the real Kill path (minus the
//!   dialog) and logs the restart the graph flashes.
//! - `measure`: opens every page of every group, then drives the camera for a fixed
//!   number of frames per phase (dots, cards, text, a zoom sweep), refreshes the tree a few
//!   times, and writes the frame and layout timings to `IRIDIS_PERF_GRAPH_OUT` as JSON.
//!
//! Each mode logs `perf: graph: shot <mode>` when the window shows what it is for (the
//! screenshot scripts wait for that line). The driver never quits (its container does),
//! except `measure` in a perf-e2e run (`IRIDIS_TRACE`): its JSON's `metrics` are the
//! `graph-otp-lab-10k` scenario's samples, then the app writes its trace and quits (ADR
//! 0931).
//! `IRIDIS_PERF_GRAPH_CHILDREN=<n>` raises the tree's per-supervisor listing limit (500)
//! for the run, so a 10,000-worker lab VM gives the graph 10,000 nodes.

use std::sync::OnceLock;
use std::time::Duration;

/// The driver's mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Overview,
    Search,
    Metric,
    Flash,
    Measure,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Overview => "overview",
            Mode::Search => "search",
            Mode::Metric => "metric",
            Mode::Flash => "flash",
            Mode::Measure => "measure",
        }
    }
}

/// The mode from `IRIDIS_PERF_GRAPH` (read once).
pub fn mode() -> Option<Mode> {
    static M: OnceLock<Option<Mode>> = OnceLock::new();
    *M.get_or_init(|| match std::env::var("IRIDIS_PERF_GRAPH").ok()?.as_str() {
        "overview" => Some(Mode::Overview),
        "search" => Some(Mode::Search),
        "metric" => Some(Mode::Metric),
        "flash" => Some(Mode::Flash),
        "measure" => Some(Mode::Measure),
        _ => None,
    })
}

fn var(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

pub fn select() -> String {
    var("IRIDIS_PERF_GRAPH_SELECT", "OtpLab.Config")
}

pub fn query() -> String {
    var("IRIDIS_PERF_GRAPH_QUERY", "worker")
}

pub fn out() -> Option<std::path::PathBuf> {
    std::env::var_os("IRIDIS_PERF_GRAPH_OUT")
        .filter(|v| !v.is_empty())
        .map(Into::into)
}

/// The tree's per-supervisor listing limit for this run (driver only).
pub fn children_limit() -> Option<u32> {
    static N: OnceLock<Option<u32>> = OnceLock::new();
    *N.get_or_init(|| {
        mode()?;
        std::env::var("IRIDIS_PERF_GRAPH_CHILDREN")
            .ok()?
            .parse()
            .ok()
    })
}

/// Frames per camera phase of `measure`.
/// This thread's CPU time while a driver runs (Linux), so the measured work does not
/// include the time a shared host's scheduler took the thread away; `None` otherwise.
pub fn cpu_now() -> Option<Duration> {
    mode()?;
    #[cfg(target_os = "linux")]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: clock_gettime writes the one timespec it is given, which we own.
        if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0 {
            return Some(Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32));
        }
    }
    None
}

/// CPU time since `start` ([`cpu_now`]); zero without a driver.
pub fn cpu_since(start: Option<Duration>) -> Duration {
    match (start, cpu_now()) {
        (Some(a), Some(b)) => b.saturating_sub(a),
        _ => Duration::ZERO,
    }
}

/// "Fifty" refresh rounds of the `measure` driver.
pub const ROUNDS: usize = 30;

/// Round `round` of the "fifty" refreshes: even rounds start 50 workers under the lab's
/// WorkerSup, odd rounds stop 50 of them (`terminate_child` is not a crash: no restart).
pub fn fifty_source(round: usize) -> &'static str {
    if round.is_multiple_of(2) {
        "for i <- 1..50, do: DynamicSupervisor.start_child(OtpLab.WorkerSup, {OtpLab.Worker, -i})\n:ok"
    } else {
        "OtpLab.WorkerSup\n|> DynamicSupervisor.which_children()\n|> Enum.take(50)\n\
         |> Enum.each(fn {_, pid, _, _} -> DynamicSupervisor.terminate_child(OtpLab.WorkerSup, pid) end)\n:ok"
    }
}

/// The `measure` driver's links phase (ADR 0936): a process outside the tree links to
/// every worker under WorkerSup (trapping exits, so the refresh rounds' stops do not reach
/// it), so the overlay of WorkerSup's subtree has an edge per worker. It exits normally on
/// `:stop`, which takes the workers with it to no one: a normal exit is not propagated.
pub const LINKER_START: &str = "spawn(fn ->\n  Process.register(self(), :iridis_perf_linker)\n  Process.flag(:trap_exit, true)\n  \
     for {_, pid, _, _} <- DynamicSupervisor.which_children(OtpLab.WorkerSup), do: Process.link(pid)\n  \
     receive do\n    :stop -> :ok\n  end\nend)\n:ok";

/// Ends [`LINKER_START`]'s process.
pub const LINKER_STOP: &str = "send(:iridis_perf_linker, :stop)\n:ok";

pub const FRAMES: u32 = 240;

/// The camera phases of `measure`: a name, a zoom, and a pan per frame (screen pixels).
pub const PHASES: &[(&str, f32, f32)] = &[
    ("dots", 0.05, 9.),
    ("cards", 0.3, 7.),
    ("text", 1.0, 7.),
    ("sweep", 0.0, 0.),
];

/// `v` (µs) as a JSON list of milliseconds.
pub fn ms_list(v: &[u32]) -> String {
    let mut s = String::with_capacity(v.len() * 7);
    for (i, us) in v.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push_str(&format!("{:.3}", f64::from(*us) / 1000.));
    }
    s
}

/// p50, p95 and max of `v` (µs).
pub fn summary(v: &[u32]) -> (u32, u32, u32) {
    if v.is_empty() {
        return (0, 0, 0);
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    let at = |q: f64| s[((s.len() as f64 - 1.) * q).round() as usize];
    (at(0.5), at(0.95), *s.last().unwrap_or(&0))
}

#[cfg(test)]
mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn summary_takes_percentiles() {
        assert_eq!(summary(&[]), (0, 0, 0));
        let v: Vec<u32> = (1..=100).collect();
        assert_eq!(summary(&v), (51, 95, 100));
    }

    #[test]
    fn samples_are_listed_in_milliseconds() {
        assert_eq!(ms_list(&[]), "");
        assert_eq!(ms_list(&[740, 1500]), "0.740,1.500");
    }
}
