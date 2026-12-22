//! Phase recording and trace export.
//!
//! # Ring buffer
//!
//! Markers go into one process-wide, fixed-capacity ring of [`CAPACITY`] slots, allocated
//! statically (zero-initialised, so it costs no startup work and only touches the pages it
//! uses). Writers are wait-free: each claims a sequence number with one `fetch_add`, writes
//! its slot and publishes it with a per-slot sequence word (a seqlock). When the ring is full
//! the **oldest** events are overwritten; the number lost is reported in the trace
//! (`otherData.dropped`). Overwriting keeps the most recent `s2f.*` cycles in a long session;
//! startup (`ttw.*`) needs about ten slots, so it is never lost in a perf run. A reader
//! ([`snapshot`]) skips a slot that is being written or was overwritten while it read, and
//! counts it as dropped. A writer that finds its slot held by another writer, or already
//! holding a newer event (it was lapped while stalled), drops its own event instead of
//! waiting; slots are therefore never torn and writers never block.
//!
//! # Clock
//!
//! Timestamps are nanoseconds from the trace's zero, read with [`Instant`] (monotonic). The
//! zero is the launch time if the launcher passed one (`IRIDIS_TRACE_LAUNCH_UNIX_NS`, the
//! Unix time in nanoseconds just before it spawned the process), otherwise the moment
//! tracing started. Mixing the launcher's wall clock with the process's monotonic clock costs
//! at most the wall clock's step during one run, which is negligible next to process start.
//!
//! # File format
//!
//! The trace is [Chrome trace event JSON] (object form), so it opens directly in
//! <https://ui.perfetto.dev> and `chrome://tracing`:
//!
//! ```json
//! {"displayTimeUnit":"ns",
//!  "otherData":{"format":"iridis-trace","version":"1","zero":"launch",
//!               "zero_unix_ns":"1766040000000000000","dropped":"0","capacity":"4096",
//!               "renderer":"Intel(R) UHD Graphics (TGL GT1); Intel open-source Mesa driver"},
//!  "traceEvents":[
//!   {"name":"process_name","ph":"M","pid":4242,"tid":0,"args":{"name":"trace_demo"}},
//!   {"name":"launch","cat":"phase","ph":"i","s":"p","ts":0.000,"pid":4242,"tid":0,
//!    "args":{"ts_ns":0}},
//!   {"name":"editor.file_visible","cat":"phase","ph":"i","s":"p","ts":1234.567,
//!    "pid":4242,"tid":1,"args":{"ts_ns":1234567,"seq":3,"metric":"ttw.s1"}}]}
//! ```
//!
//! `otherData.renderer` is present when the app called [`set_renderer`] (a GUI's GPU).
//! `ts` is microseconds from the zero (Chrome's unit); `args.ts_ns` is the same instant in
//! integer nanoseconds, which is what tools should read. Events are in recording order
//! (`args.seq`). Phase names are [`Phase::name`]. `tid` 1 is the thread that started
//! tracing; other threads are numbered in the order they first mark.
//!
//! After the instant events come **toolchain spans** (since format version 2): for each
//! phase that starts one ([`Phase::toolchain_span`]), the first occurrence paired with the
//! first later occurrence of its end phase, as a complete event:
//!
//! ```json
//! {"name":"toolchain.resolve","cat":"toolchain","ph":"X","ts":21000.000,"dur":152000.000,
//!  "pid":4242,"tid":3,"args":{"ts_ns":21000000,"dur_ns":152000000}}
//! ```
//!
//! They are derived from the instant events (which stay authoritative) and exist so the
//! toolchain's share of a stage is visible in Perfetto.
//!
//! [Chrome trace event JSON]: https://docs.google.com/document/d/1CvAClvFfyA5R-PhYUmn5OOQtYMH4h6I0nSsKchNAySU

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::{Phase, PhaseSet};

/// Number of events the ring holds before it overwrites the oldest. A power of two.
pub const CAPACITY: usize = 4096;

/// Version of the trace file format described in the module docs.
pub const FORMAT_VERSION: u32 = 2;

/// Environment variable naming the trace output file; tracing is on when it is set.
pub const ENV_OUTPUT: &str = "IRIDIS_TRACE";
/// Environment variable with the launcher's spawn time, Unix nanoseconds (optional).
pub const ENV_LAUNCH_UNIX_NS: &str = "IRIDIS_TRACE_LAUNCH_UNIX_NS";
/// Environment variable naming the [`Phase`] (or a comma-separated list of phases) after which
/// the app should write the trace and exit (optional; see [`crate::finish_if`]).
pub const ENV_EXIT_AFTER: &str = "IRIDIS_TRACE_EXIT_AFTER";

/// One recorded marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// Recording order, process-wide, starting at 0.
    pub seq: u64,
    /// Nanoseconds since tracing started (not since the trace zero; see [`Snapshot`]).
    pub ts_ns: u64,
    /// The phase reached.
    pub phase: Phase,
    /// Small per-thread number: 1 for the thread that started tracing, then 2, 3, ….
    pub tid: u32,
}

/// The ring's contents at one moment.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Events in recording order.
    pub events: Vec<Event>,
    /// Events recorded but not in `events`: overwritten, or being written during the read.
    pub dropped: u64,
}

struct Slot {
    /// 0: never written; odd: being written; `2 * seq + 2`: holds event `seq`.
    seq: AtomicU64,
    ts: AtomicU64,
    /// Phase id in bits 0..16, thread number in bits 16..48.
    meta: AtomicU64,
}

impl Slot {
    const fn new() -> Self {
        Slot {
            seq: AtomicU64::new(0),
            ts: AtomicU64::new(0),
            meta: AtomicU64::new(0),
        }
    }
}

/// Fixed-capacity, multi-producer, overwrite-oldest event ring (see the module docs).
pub(crate) struct Ring<const N: usize> {
    head: AtomicU64,
    slots: [Slot; N],
}

impl<const N: usize> Ring<N> {
    pub(crate) const fn new() -> Self {
        assert!(N.is_power_of_two());
        Ring {
            head: AtomicU64::new(0),
            slots: [const { Slot::new() }; N],
        }
    }

    #[inline]
    pub(crate) fn push(&self, ts: u64, phase: Phase, tid: u32) {
        let seq = self.head.fetch_add(1, Ordering::Relaxed);
        let slot = &self.slots[(seq as usize) & (N - 1)];
        // Take the slot exclusively, unless another writer holds it or already published a
        // newer event there (this writer was lapped): then this event is dropped, which the
        // reader counts. Each slot is written by one writer at a time, so it is never torn.
        let cur = slot.seq.load(Ordering::Relaxed);
        if cur & 1 == 1
            || cur > seq * 2
            || slot
                .seq
                .compare_exchange(cur, seq * 2 + 1, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            return;
        }
        fence(Ordering::Release);
        slot.ts.store(ts, Ordering::Relaxed);
        slot.meta.store(
            u64::from(phase.id()) | (u64::from(tid) << 16),
            Ordering::Relaxed,
        );
        slot.seq.store(seq * 2 + 2, Ordering::Release);
    }

    pub(crate) fn reached(&self) -> PhaseSet {
        let head = self.head.load(Ordering::Acquire);
        let mut set = PhaseSet::EMPTY;
        for seq in head.saturating_sub(N as u64)..head {
            let slot = &self.slots[(seq as usize) & (N - 1)];
            if slot.seq.load(Ordering::Acquire) != seq * 2 + 2 {
                continue;
            }
            if let Some(p) = Phase::from_id((slot.meta.load(Ordering::Relaxed) & 0xffff) as u16) {
                set = set.with(p);
            }
        }
        set
    }

    pub(crate) fn snapshot(&self) -> Snapshot {
        let head = self.head.load(Ordering::Acquire);
        let start = head.saturating_sub(N as u64);
        let mut events = Vec::with_capacity((head - start) as usize);
        for seq in start..head {
            let slot = &self.slots[(seq as usize) & (N - 1)];
            let want = seq * 2 + 2;
            if slot.seq.load(Ordering::Acquire) != want {
                continue;
            }
            let ts = slot.ts.load(Ordering::Relaxed);
            let meta = slot.meta.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if slot.seq.load(Ordering::Relaxed) != want {
                continue;
            }
            let Some(phase) = Phase::from_id((meta & 0xffff) as u16) else {
                continue;
            };
            events.push(Event {
                seq,
                ts_ns: ts,
                phase,
                tid: (meta >> 16) as u32,
            });
        }
        let dropped = head - events.len() as u64;
        Snapshot { events, dropped }
    }
}

/// How a trace is recorded and where it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceConfig {
    /// File the trace is written to by [`finish`]; `None` records in memory only (for an
    /// in-app performance view, [`first_marks`]).
    pub output: Option<PathBuf>,
    /// The launcher's spawn time in Unix nanoseconds; becomes the trace zero.
    pub launch_unix_ns: Option<u64>,
    /// Phases after which [`crate::finish_if`] returns `true`: once **all** of them were
    /// recorded, at whichever of them is reached last. Empty: never.
    pub exit_after: PhaseSet,
    /// Shown as the process name in trace viewers.
    pub process_name: String,
}

impl TraceConfig {
    /// Reads [`ENV_OUTPUT`], [`ENV_LAUNCH_UNIX_NS`] and [`ENV_EXIT_AFTER`]. Returns `None`
    /// when `IRIDIS_TRACE` is unset or empty. Unparsable optional values are ignored with a
    /// message on stderr, so a typo never stops the app.
    pub fn from_env() -> Option<TraceConfig> {
        let output = std::env::var_os(ENV_OUTPUT).filter(|v| !v.is_empty())?;
        let launch_unix_ns = std::env::var(ENV_LAUNCH_UNIX_NS).ok().and_then(|v| {
            let parsed = v.trim().parse::<u64>().ok();
            if parsed.is_none() {
                eprintln!("ide-perf: ignoring {ENV_LAUNCH_UNIX_NS}={v:?} (not an integer)");
            }
            parsed
        });
        let exit_after = match std::env::var(ENV_EXIT_AFTER) {
            Ok(v) => PhaseSet::parse(&v).unwrap_or_else(|bad| {
                eprintln!("ide-perf: ignoring {ENV_EXIT_AFTER}={v:?} (unknown phase {bad:?})");
                PhaseSet::EMPTY
            }),
            Err(_) => PhaseSet::EMPTY,
        };
        Some(TraceConfig {
            output: Some(PathBuf::from(output)),
            launch_unix_ns,
            exit_after,
            process_name: exe_name(),
        })
    }

    /// Records in memory only: no file, no exit phase, the zero is the start. For apps that
    /// show their own markers (an About/Performance view) when no trace was requested.
    pub fn in_memory() -> TraceConfig {
        TraceConfig {
            output: None,
            launch_unix_ns: None,
            exit_after: PhaseSet::EMPTY,
            process_name: exe_name(),
        }
    }
}

fn exe_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "iridis".to_owned())
}

struct State {
    anchor: Instant,
    /// Nanoseconds from the trace zero to `anchor`.
    zero_offset_ns: u64,
    zero_unix_ns: u64,
    launch_zero: bool,
    config: TraceConfig,
}

static RING: Ring<CAPACITY> = Ring::new();
static STATE: OnceLock<State> = OnceLock::new();
static NEXT_TID: AtomicU32 = AtomicU32::new(1);
/// Set by the first [`finish_if`] that ends the run, so the trace is written once.
static FINISHED: AtomicBool = AtomicBool::new(false);
static RENDERER: OnceLock<String> = OnceLock::new();

thread_local! {
    static TID: Cell<u32> = const { Cell::new(0) };
}

#[inline]
fn thread_number() -> u32 {
    TID.try_with(|t| {
        let id = t.get();
        if id != 0 {
            return id;
        }
        let id = NEXT_TID.fetch_add(1, Ordering::Relaxed);
        t.set(id);
        id
    })
    .unwrap_or(0)
}

/// Starts tracing with `config` and records [`Phase::ProcessStart`]. Returns `false` (and
/// changes nothing) if tracing was already started.
pub fn start(config: TraceConfig) -> bool {
    let mut fresh = false;
    STATE.get_or_init(|| {
        fresh = true;
        let anchor = Instant::now();
        let now_unix_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let (zero_unix_ns, launch_zero) = match config.launch_unix_ns {
            Some(l) if l <= now_unix_ns => (l, true),
            _ => (now_unix_ns, false),
        };
        // The starting thread is number 1.
        let _ = TID.try_with(|t| {
            if t.get() == 0 {
                t.set(NEXT_TID.fetch_add(1, Ordering::Relaxed));
            }
        });
        State {
            anchor,
            zero_offset_ns: now_unix_ns - zero_unix_ns,
            zero_unix_ns,
            launch_zero,
            config,
        }
    });
    if fresh {
        record(Phase::ProcessStart);
    }
    fresh
}

/// Starts tracing if [`TraceConfig::from_env`] finds a configuration.
pub fn init_from_env() {
    if STATE.get().is_none()
        && let Some(config) = TraceConfig::from_env()
    {
        start(config);
    }
}

/// Starts recording in memory ([`TraceConfig::in_memory`]) unless tracing already runs.
/// Call it after [`crate::init`] when the app shows its own markers.
pub fn ensure_recording() {
    if STATE.get().is_none() {
        start(TraceConfig::in_memory());
    }
}

/// Whether tracing has been started.
pub fn is_enabled() -> bool {
    STATE.get().is_some()
}

/// Whether a trace file will be written (tracing started with an output file).
pub fn writes_file() -> bool {
    STATE.get().is_some_and(|s| s.config.output.is_some())
}

/// Nanoseconds from the launch (the harness's spawn time) to the start of tracing, if the
/// launcher passed its spawn time ([`ENV_LAUNCH_UNIX_NS`]).
pub fn launch_to_start_ns() -> Option<u64> {
    STATE
        .get()
        .and_then(|s| s.launch_zero.then_some(s.zero_offset_ns))
}

/// The first recorded time of every phase, indexed by [`Phase::id`], in nanoseconds since
/// tracing started (normally `main`). `None`: not reached, overwritten, or tracing is off.
pub fn first_marks() -> [Option<u64>; Phase::ALL.len()] {
    let mut out = [None; Phase::ALL.len()];
    for e in snapshot().events {
        let slot = &mut out[e.phase.id() as usize];
        if slot.is_none() {
            *slot = Some(e.ts_ns);
        }
    }
    out
}

/// Records `phase` now. Prefer [`crate::mark`], which compiles to nothing without the
/// `trace` feature; this function is always compiled so tools and tests can drive the
/// recorder directly.
#[inline]
pub fn record(phase: Phase) {
    let Some(state) = STATE.get() else {
        return;
    };
    let ts = state.anchor.elapsed().as_nanos() as u64;
    RING.push(ts, phase, thread_number());
}

/// Records `phase` at `at`, an earlier time taken on another thread (clamped to the trace's
/// start), from the calling thread: a worker's end stamped on the UI thread when its result
/// is applied. The event then sits out of time order in the ring (a phase marked once per
/// run, as these are, reads the same).
#[inline]
pub fn record_at(phase: Phase, at: Instant) {
    let Some(state) = STATE.get() else {
        return;
    };
    let ts = at.saturating_duration_since(state.anchor).as_nanos() as u64;
    RING.push(ts, phase, thread_number());
}

/// Records what the app renders with (for a GUI: the GPU adapter and driver), once per
/// process; later calls are ignored. Written as `otherData.renderer`, so a perf run reports
/// which renderer its numbers come from (ticket P-05).
pub fn set_renderer(description: String) {
    let _ = RENDERER.set(description);
}

/// The recorded events so far.
pub fn snapshot() -> Snapshot {
    RING.snapshot()
}

/// Writes the trace recorded so far to `w`, in the file format above, whether it records to
/// a file or in memory only (Help → Export Diagnostics, F-05a). Returns `false`, writing
/// nothing, when tracing never started. Reads the ring without stopping its writers.
pub fn write_json(w: &mut impl Write) -> io::Result<bool> {
    let Some(state) = STATE.get() else {
        return Ok(false);
    };
    write_chrome_json(w, state, &snapshot())?;
    Ok(true)
}

/// Writes the trace to the configured output file (atomically: a temporary file in the same
/// directory, then a rename). Returns the path written, or `None` if tracing is off or
/// records in memory only.
pub fn finish() -> io::Result<Option<PathBuf>> {
    let Some(state) = STATE.get() else {
        return Ok(None);
    };
    let Some(out) = &state.config.output else {
        return Ok(None);
    };
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = out.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut w = BufWriter::new(File::create(&tmp)?);
        write_chrome_json(&mut w, state, &snapshot())?;
        w.flush()?;
    }
    std::fs::rename(&tmp, out)?;
    Ok(Some(out.clone()))
}

/// See [`crate::finish_if`]. With several exit phases, returns `true` (and writes the trace,
/// once per process) when `phase` is one of them and all of them have been recorded.
pub fn finish_if(phase: Phase) -> bool {
    let Some(state) = STATE.get() else {
        return false;
    };
    let want = state.config.exit_after;
    if !want.contains(phase) || !reached().contains_all(want) {
        return false;
    }
    if !FINISHED.swap(true, Ordering::AcqRel)
        && let Err(e) = finish()
    {
        let out = state
            .config
            .output
            .as_deref()
            .unwrap_or(std::path::Path::new(""));
        eprintln!("ide-perf: could not write trace to {}: {e}", out.display());
    }
    true
}

/// The phases recorded so far (and still in the ring). A scan of the ring, without
/// allocating: [`finish_if`] calls it only for exit phases, so `record` stays as cheap as
/// before.
fn reached() -> PhaseSet {
    RING.reached()
}

/// Writes `ts_ns` (nanoseconds) as Chrome's microseconds with three decimals, exactly.
fn write_us(w: &mut impl Write, ts_ns: u64) -> io::Result<()> {
    write!(w, "{}.{:03}", ts_ns / 1000, ts_ns % 1000)
}

fn write_json_str(w: &mut impl Write, s: &str) -> io::Result<()> {
    w.write_all(b"\"")?;
    for c in s.chars() {
        match c {
            '"' => w.write_all(b"\\\"")?,
            '\\' => w.write_all(b"\\\\")?,
            c if (c as u32) < 0x20 => write!(w, "\\u{:04x}", c as u32)?,
            c => write!(w, "{c}")?,
        }
    }
    w.write_all(b"\"")
}

fn write_chrome_json(w: &mut impl Write, state: &State, snap: &Snapshot) -> io::Result<()> {
    let pid = std::process::id();
    write!(
        w,
        "{{\"displayTimeUnit\":\"ns\",\"otherData\":{{\"format\":\"iridis-trace\",\
         \"version\":\"{FORMAT_VERSION}\",\"zero\":\"{}\",\"zero_unix_ns\":\"{}\",\
         \"dropped\":\"{}\",\"capacity\":\"{CAPACITY}\"",
        if state.launch_zero { "launch" } else { "start" },
        state.zero_unix_ns,
        snap.dropped,
    )?;
    if let Some(r) = RENDERER.get() {
        w.write_all(b",\"renderer\":")?;
        write_json_str(w, r)?;
    }
    writeln!(w, "}},\"traceEvents\":[")?;
    write!(
        w,
        "{{\"name\":\"process_name\",\"ph\":\"M\",\"pid\":{pid},\"tid\":0,\"args\":{{\"name\":"
    )?;
    write_json_str(w, &state.config.process_name)?;
    write!(
        w,
        "}}}},\n{{\"name\":\"thread_name\",\"ph\":\"M\",\"pid\":{pid},\"tid\":1,\
         \"args\":{{\"name\":\"main\"}}}}"
    )?;
    if state.launch_zero {
        write!(
            w,
            ",\n{{\"name\":\"launch\",\"cat\":\"phase\",\"ph\":\"i\",\"s\":\"p\",\"ts\":0.000,\
             \"pid\":{pid},\"tid\":0,\"args\":{{\"ts_ns\":0}}}}"
        )?;
    }
    for e in &snap.events {
        let ts = state.zero_offset_ns + e.ts_ns;
        write!(
            w,
            ",\n{{\"name\":\"{}\",\"cat\":\"phase\",\"ph\":\"i\",\"s\":\"p\",\"ts\":",
            e.phase.name()
        )?;
        write_us(w, ts)?;
        write!(
            w,
            ",\"pid\":{pid},\"tid\":{},\"args\":{{\"ts_ns\":{ts},\"seq\":{}",
            e.tid, e.seq
        )?;
        if let Some(m) = e.phase.metric() {
            write!(w, ",\"metric\":\"{m}\"")?;
        }
        w.write_all(b"}}")?;
    }
    for e in &snap.events {
        let Some((end, name)) = e.phase.toolchain_span() else {
            continue;
        };
        let first = snap.events.iter().find(|x| x.phase == e.phase);
        if first.map(|f| f.seq) != Some(e.seq) {
            continue;
        }
        let Some(done) = snap
            .events
            .iter()
            .find(|x| x.phase == end && x.ts_ns >= e.ts_ns)
        else {
            continue;
        };
        let ts = state.zero_offset_ns + e.ts_ns;
        let dur = done.ts_ns - e.ts_ns;
        write!(
            w,
            ",\n{{\"name\":\"{name}\",\"cat\":\"toolchain\",\"ph\":\"X\",\"ts\":"
        )?;
        write_us(w, ts)?;
        w.write_all(b",\"dur\":")?;
        write_us(w, dur)?;
        write!(
            w,
            ",\"pid\":{pid},\"tid\":{},\"args\":{{\"ts_ns\":{ts},\"dur_ns\":{dur}}}}}",
            e.tid
        )?;
    }
    w.write_all(b"\n]}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_order_and_fields() {
        let ring: Ring<8> = Ring::new();
        ring.push(10, Phase::FirstFrame, 1);
        ring.push(20, Phase::FileVisible, 2);
        let s = ring.snapshot();
        assert_eq!(s.dropped, 0);
        assert_eq!(
            s.events,
            vec![
                Event {
                    seq: 0,
                    ts_ns: 10,
                    phase: Phase::FirstFrame,
                    tid: 1
                },
                Event {
                    seq: 1,
                    ts_ns: 20,
                    phase: Phase::FileVisible,
                    tid: 2
                },
            ]
        );
    }

    #[test]
    fn ring_overwrites_oldest_and_counts_dropped() {
        let ring: Ring<4> = Ring::new();
        for i in 0..10u64 {
            ring.push(i, Phase::SaveIssued, 1);
        }
        let s = ring.snapshot();
        assert_eq!(s.dropped, 6);
        let seqs: Vec<u64> = s.events.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, vec![6, 7, 8, 9]);
        assert!(s.events.iter().all(|e| e.ts_ns == e.seq));
    }

    #[test]
    fn ring_is_consistent_under_concurrent_writers() {
        static R: Ring<1024> = Ring::new();
        std::thread::scope(|s| {
            for t in 1..=4u32 {
                s.spawn(move || {
                    for i in 0..10_000u64 {
                        R.push(i, Phase::ALL[(i % 11) as usize], t);
                    }
                });
            }
        });
        let snap = R.snapshot();
        assert_eq!(snap.events.len() as u64 + snap.dropped, 40_000);
        assert!(snap.events.len() <= 1024 && snap.events.len() > 900);
        for e in &snap.events {
            assert!((1..=4).contains(&e.tid));
            assert_eq!(
                e.phase,
                Phase::ALL[(e.ts_ns % 11) as usize],
                "torn slot {e:?}"
            );
        }
        assert!(snap.events.windows(2).all(|w| w[0].seq < w[1].seq));
    }

    #[test]
    fn microseconds_are_exact() {
        let mut v = Vec::new();
        write_us(&mut v, 1_234_567).unwrap();
        assert_eq!(v, b"1234.567");
        v.clear();
        write_us(&mut v, 5).unwrap();
        assert_eq!(v, b"0.005");
    }

    #[test]
    fn json_strings_are_escaped() {
        let mut v = Vec::new();
        write_json_str(&mut v, "a\"b\\c\n").unwrap();
        assert_eq!(v, br#""a\"b\\c\u000a""#);
    }
}
