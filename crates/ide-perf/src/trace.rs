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
//!               "zero_unix_ns":"1766040000000000000","dropped":"0","capacity":"4096"},
//!  "traceEvents":[
//!   {"name":"process_name","ph":"M","pid":4242,"tid":0,"args":{"name":"trace_demo"}},
//!   {"name":"launch","cat":"phase","ph":"i","s":"p","ts":0.000,"pid":4242,"tid":0,
//!    "args":{"ts_ns":0}},
//!   {"name":"editor.file_visible","cat":"phase","ph":"i","s":"p","ts":1234.567,
//!    "pid":4242,"tid":1,"args":{"ts_ns":1234567,"seq":3,"metric":"ttw.s1"}}]}
//! ```
//!
//! `ts` is microseconds from the zero (Chrome's unit); `args.ts_ns` is the same instant in
//! integer nanoseconds, which is what tools should read. Events are in recording order
//! (`args.seq`). Phase names are [`Phase::name`]. `tid` 1 is the thread that started
//! tracing; other threads are numbered in the order they first mark.
//!
//! [Chrome trace event JSON]: https://docs.google.com/document/d/1CvAClvFfyA5R-PhYUmn5OOQtYMH4h6I0nSsKchNAySU

use std::cell::Cell;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::Phase;

/// Number of events the ring holds before it overwrites the oldest. A power of two.
pub const CAPACITY: usize = 4096;

/// Version of the trace file format described in the module docs.
pub const FORMAT_VERSION: u32 = 1;

/// Environment variable naming the trace output file; tracing is on when it is set.
pub const ENV_OUTPUT: &str = "IRIDIS_TRACE";
/// Environment variable with the launcher's spawn time, Unix nanoseconds (optional).
pub const ENV_LAUNCH_UNIX_NS: &str = "IRIDIS_TRACE_LAUNCH_UNIX_NS";
/// Environment variable naming the [`Phase`] after which the app should write the trace and
/// exit (optional; see [`crate::finish_if`]).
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
    /// File the trace is written to by [`finish`].
    pub output: PathBuf,
    /// The launcher's spawn time in Unix nanoseconds; becomes the trace zero.
    pub launch_unix_ns: Option<u64>,
    /// Phase after which [`crate::finish_if`] returns `true`.
    pub exit_after: Option<Phase>,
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
        let exit_after = std::env::var(ENV_EXIT_AFTER).ok().and_then(|v| {
            let parsed = Phase::from_name(v.trim());
            if parsed.is_none() {
                eprintln!("ide-perf: ignoring {ENV_EXIT_AFTER}={v:?} (unknown phase)");
            }
            parsed
        });
        let process_name = std::env::current_exe()
            .ok()
            .and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "iridis".to_owned());
        Some(TraceConfig {
            output: PathBuf::from(output),
            launch_unix_ns,
            exit_after,
            process_name,
        })
    }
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

/// Whether tracing has been started.
pub fn is_enabled() -> bool {
    STATE.get().is_some()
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

/// The recorded events so far.
pub fn snapshot() -> Snapshot {
    RING.snapshot()
}

/// Writes the trace to the configured output file (atomically: a temporary file in the same
/// directory, then a rename). Returns the path written, or `None` if tracing is off.
pub fn finish() -> io::Result<Option<PathBuf>> {
    let Some(state) = STATE.get() else {
        return Ok(None);
    };
    let out = &state.config.output;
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

/// See [`crate::finish_if`].
pub fn finish_if(phase: Phase) -> bool {
    let Some(state) = STATE.get() else {
        return false;
    };
    if state.config.exit_after != Some(phase) {
        return false;
    }
    if let Err(e) = finish() {
        eprintln!(
            "ide-perf: could not write trace to {}: {e}",
            state.config.output.display()
        );
    }
    true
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
    writeln!(
        w,
        "{{\"displayTimeUnit\":\"ns\",\"otherData\":{{\"format\":\"iridis-trace\",\
         \"version\":\"{FORMAT_VERSION}\",\"zero\":\"{}\",\"zero_unix_ns\":\"{}\",\
         \"dropped\":\"{}\",\"capacity\":\"{CAPACITY}\"}},\"traceEvents\":[",
        if state.launch_zero { "launch" } else { "start" },
        state.zero_unix_ns,
        snap.dropped,
    )?;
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
