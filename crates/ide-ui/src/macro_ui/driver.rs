//! The `macro.expand` driver (C-18, C-18b; `docs/perf/c-18b-macro-realtime.md`): measures
//! the macro viewer end to end in the app, and leaves it on screen for screenshots.
//!
//! `IRIDIS_PERF_MACRO=<file>:<line>:<column>` (file relative to the opened folder, which
//! must be trusted: `IRIDIS_TRUST_FOR_PERF=1`). Once the toolchain is ready the app opens
//! the file, puts the cursor there and opens the panel (the first expansion includes the
//! scratch VM's boot). Then it types `IRIDIS_PERF_MACRO_TYPE` (default a space) at the
//! cursor through `Window::dispatch_keystroke`, the same path as a key press, waits for the
//! panel, removes it with Backspace, waits again, `IRIDIS_PERF_MACRO_EDITS` times (default
//! 20). For each edit it records:
//!
//! - `applied`: from the request's send to the answer swapped into the panel (VM, decode,
//!   highlighting parse, the panel's update);
//! - `send_to_panel`: from the send to the end of the paint of the frame that shows it (a
//!   zero-size canvas painted after the output editor, as `edit.input`'s marker is; GPUI's
//!   present follows);
//! - `key_to_panel`: from the last keystroke to the end of the frame that shows the
//!   expansion of the buffer as it is after that keystroke (a *confirmed* answer: one for an
//!   older buffer does not count), to the same paint. This is the `macro.expand` metric
//!   (ADR 0583).
//!
//! Each is also split as ADR 0430 splits `edit.open`: `tick_wait` (the answer in the panel
//! to the start of the next frame: GPUI draws only on its tick, U[0, one period]), `draw`
//! (that frame's start to the panel's paint) and `key_to_panel_work` (`key_to_panel`
//! without the tick wait). `pacer_ms` is the tick's period, from 31 chained frame requests.
//! Under this driver the window opts out of GPUI's cap for inactive windows (`main.rs`, as
//! `edit.input` does: Xvfb without a window manager never activates it, and someone typing
//! in a macro is looking at an active window), so the tick is the display's (16 ms here).
//!
//! **Bursts.** `IRIDIS_PERF_MACRO_RATE=<keys per second>` then types
//! `IRIDIS_PERF_MACRO_BURSTS` bursts (default 5) of `IRIDIS_PERF_MACRO_BURST` keys (default
//! 20) at that rate, alternating the typed text and Backspace, and records per burst the
//! lag from its last key to the frame showing the confirmed expansion, the requests sent,
//! the answers applied, and requests sent while another was in flight (`superseded`,
//! expected 0: latest wins, ADR 0580).
//!
//! `IRIDIS_PERF_MACRO_HOVER=1` then highlights the first `unquote` that produced output, as
//! a hover would. `IRIDIS_PERF_MACRO_OUT=<file>` writes the JSON there;
//! `IRIDIS_PERF_MACRO_HOLD=1` keeps the app open afterwards (screenshots), else it quits.

use std::cell::Cell;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

use gpui_kit::*;

const ENV: &str = "IRIDIS_PERF_MACRO";

/// What the driver was asked to do.
pub struct Spec {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub typed: String,
    pub edits: usize,
    pub hover: bool,
    pub out: Option<std::path::PathBuf>,
    pub hold: bool,
    /// Bursts: keys per second, keys per burst, bursts.
    pub rate: Option<f64>,
    pub burst: usize,
    pub bursts: usize,
}

/// The driver's spec, if `IRIDIS_PERF_MACRO` is set.
pub fn spec() -> Option<&'static Spec> {
    static SPEC: std::sync::OnceLock<Option<Spec>> = std::sync::OnceLock::new();
    SPEC.get_or_init(|| {
        let v = std::env::var(ENV).ok().filter(|v| !v.is_empty())?;
        let mut it = v.rsplitn(3, ':');
        let column = it.next()?.parse().ok()?;
        let line = it.next()?.parse().ok()?;
        let file = it.next()?.to_owned();
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        Some(Spec {
            file,
            line,
            column,
            typed: var("IRIDIS_PERF_MACRO_TYPE").unwrap_or_else(|| " ".into()),
            edits: var("IRIDIS_PERF_MACRO_EDITS")
                .and_then(|n| n.parse().ok())
                .unwrap_or(20),
            hover: var("IRIDIS_PERF_MACRO_HOVER").is_some(),
            out: var("IRIDIS_PERF_MACRO_OUT").map(Into::into),
            hold: var("IRIDIS_PERF_MACRO_HOLD").is_some(),
            rate: var("IRIDIS_PERF_MACRO_RATE")
                .and_then(|n| n.parse().ok())
                .filter(|r: &f64| *r > 0.0),
            burst: var("IRIDIS_PERF_MACRO_BURST")
                .and_then(|n| n.parse().ok())
                .unwrap_or(20),
            bursts: var("IRIDIS_PERF_MACRO_BURSTS")
                .and_then(|n| n.parse().ok())
                .unwrap_or(5),
        })
    })
    .as_ref()
}

/// One applied answer, as the flow records it.
#[derive(Clone, Copy, Debug)]
pub struct Applied {
    /// Answers applied so far (this one included).
    pub count: u64,
    /// The request was sent.
    pub fired: Instant,
    /// Swapped into the panel.
    pub applied: Instant,
    /// The start of the next frame (the end of the wait for the frame tick).
    pub frame: Option<Instant>,
    /// The end of the panel's first paint after it (`None` until painted).
    pub painted: Option<Instant>,
    /// It was an expansion (not an error).
    pub expanded: bool,
    /// It was made from the buffer as it is now (a confirmed answer).
    pub current: bool,
}

/// One burst of keys at a fixed rate.
#[derive(Clone, Copy, Debug)]
pub struct Burst {
    /// Last key to the frame showing the confirmed expansion.
    pub lag: Option<Duration>,
    /// Requests sent from the first key to the confirmed answer.
    pub requests: u64,
    /// Answers applied in that time.
    pub answers: u64,
    /// Requests sent while another was in flight (superseded).
    pub superseded: u64,
    /// The keys were typed over this long.
    pub typing: Duration,
}

/// The answer whose paint is awaited (its count), when the next frame started after it,
/// and when the panel was painted in that frame.
#[derive(Clone, Copy)]
struct Paint {
    count: u64,
    frame: Option<Instant>,
    painted: Option<Instant>,
}

thread_local! {
    static PAINT: Cell<Paint> = const {
        Cell::new(Paint {
            count: 0,
            frame: None,
            painted: None,
        })
    };
}

/// The answer `count` is in the panel: its paint is the next one.
pub fn expect_paint(count: u64) {
    PAINT.with(|p| {
        p.set(Paint {
            count,
            frame: None,
            painted: None,
        })
    });
}

/// The frame after answer `count` started (an `on_next_frame` callback: before its layout
/// and paint). The time from the answer to here is the wait for GPUI's frame tick.
pub fn frame_started(count: u64) {
    PAINT.with(|p| {
        let mut v = p.get();
        if v.count == count && v.frame.is_none() {
            v.frame = Some(Instant::now());
            p.set(v);
        }
    });
}

/// The panel's marker canvas, painted after the output editor.
pub fn panel_painted() {
    PAINT.with(|p| {
        let mut v = p.get();
        if v.count > 0 && v.painted.is_none() {
            v.painted = Some(Instant::now());
            p.set(v);
        }
    });
}

/// When the frame after answer `count` started, and when the panel was painted in it.
pub fn painted_for(count: u64) -> (Option<Instant>, Option<Instant>) {
    PAINT.with(|p| {
        let v = p.get();
        if v.count == count {
            (v.frame, v.painted)
        } else {
            (None, None)
        }
    })
}

thread_local! {
    static TICKS: std::cell::RefCell<Vec<Instant>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn tick_chain(window: &mut Window, left: u32) {
    TICKS.with(|t| t.borrow_mut().push(Instant::now()));
    if left > 0 {
        window.on_next_frame(move |window, _| tick_chain(window, left - 1));
    }
}

/// Starts measuring the frame pacer's period (31 consecutive frame requests; GPUI's X11
/// client ticks at the RandR mode's rate, and Xvfb's mode depends on the screen size).
pub fn start_pacer(window: &mut Window) {
    TICKS.with(|t| t.borrow_mut().clear());
    window.on_next_frame(|window, _| tick_chain(window, 30));
}

/// The pacer's intervals, once all 31 ticks have come.
pub fn pacer() -> Option<Vec<f64>> {
    TICKS.with(|t| {
        let t = t.borrow();
        (t.len() > 30).then(|| t.windows(2).map(|w| ms(w[1] - w[0])).collect())
    })
}

/// The keystrokes that type `text` (`\n` is Enter).
pub fn keystrokes(text: &str) -> Vec<Keystroke> {
    text.chars()
        .map(|c| match c {
            '\n' => Keystroke {
                modifiers: Modifiers::default(),
                key: "enter".into(),
                key_char: None,
            },
            ' ' => Keystroke {
                modifiers: Modifiers::default(),
                key: "space".into(),
                key_char: Some(" ".into()),
            },
            c => Keystroke {
                modifiers: Modifiers::default(),
                key: c.to_string(),
                key_char: Some(c.to_string()),
            },
        })
        .collect()
}

/// Milliseconds with three decimals.
pub fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1_000_000.0).round() / 1000.0
}

/// The results as JSON.
pub fn report(
    first: Option<Duration>,
    boot: Option<Duration>,
    edits: &[(Applied, Instant)],
    bursts: &[Burst],
    rate: Option<f64>,
    pacer: &[f64],
) -> String {
    let pick = |f: &dyn Fn(&(Applied, Instant)) -> Option<f64>| -> Vec<f64> {
        let mut v: Vec<f64> = edits.iter().filter_map(f).collect();
        v.sort_by(f64::total_cmp);
        v
    };
    let applied = pick(&|(a, _)| Some(ms(a.applied - a.fired)));
    let painted = pick(&|(a, _)| a.painted.map(|p| ms(p - a.fired)));
    let key = pick(&|(a, k)| a.painted.map(|p| ms(p - *k)));
    // The wait for GPUI's frame tick, and the rest (ADR 0430's split): the key to the answer
    // in the panel, plus the frame's layout and paint.
    let wait = pick(&|(a, _)| a.frame.map(|f| ms(f.saturating_duration_since(a.applied))));
    let draw = pick(&|(a, _)| Some(ms(a.painted?.saturating_duration_since(a.frame?))));
    let work = pick(&|(a, k)| {
        let f = a.frame?;
        Some(ms(a.applied - *k) + ms(a.painted?.saturating_duration_since(f)))
    });
    let mut s = String::from("{\n");
    let _ = writeln!(s, "  \"first_expansion_ms\": {},", first.map_or(-1.0, ms));
    let _ = writeln!(s, "  \"vm_boot_ms\": {},", boot.map_or(-1.0, ms));
    let _ = writeln!(s, "  \"edits\": {},", edits.len());
    let _ = writeln!(
        s,
        "  \"errors\": {},",
        edits.iter().filter(|(a, _)| !a.expanded).count()
    );
    for (name, v) in [
        ("applied", &applied),
        ("send_to_panel", &painted),
        ("key_to_panel", &key),
        ("tick_wait", &wait),
        ("draw", &draw),
        ("key_to_panel_work", &work),
    ] {
        let _ = writeln!(s, "  \"{name}_ms\": {},", stats(v));
    }
    let mut lags: Vec<f64> = bursts.iter().filter_map(|b| b.lag.map(ms)).collect();
    lags.sort_by(f64::total_cmp);
    let mut pacer = pacer.to_vec();
    pacer.sort_by(f64::total_cmp);
    let _ = writeln!(s, "  \"pacer_ms\": {},", stats(&pacer));
    let _ = writeln!(s, "  \"burst_rate\": {},", rate.unwrap_or(0.0));
    let _ = writeln!(s, "  \"burst_lag_ms\": {},", stats(&lags));
    s.push_str("  \"bursts\": [");
    for (i, b) in bursts.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        let _ = write!(
            s,
            "{{\"lag_ms\": {}, \"typing_ms\": {}, \"requests\": {}, \"answers\": {}, \"superseded\": {}}}",
            b.lag.map_or(-1.0, ms),
            ms(b.typing),
            b.requests,
            b.answers,
            b.superseded
        );
    }
    s.push_str("]\n}");
    s
}

fn stats(v: &[f64]) -> String {
    let mut s = String::new();
    let _ = write!(
        s,
        "{{\"p50\": {}, \"p95\": {}, \"max\": {}, \"n\": {}}}",
        pct(v, 0.5),
        pct(v, 0.95),
        v.last().copied().unwrap_or(-1.0),
        v.len()
    );
    s
}

/// The report when the panel is blocked (an untrusted folder runs nothing).
pub fn blocked_report(why: &super::Blocked) -> String {
    let name = match why {
        super::Blocked::Idle => "idle",
        super::Blocked::Untrusted => "untrusted",
        super::Blocked::NoBuild => "no_build",
        super::Blocked::Unavailable(_) => "unavailable",
        super::Blocked::VmFailed(_) => "vm_failed",
    };
    let mut s = String::from("{\"blocked\": \"");
    s.push_str(name);
    s.push_str("\"}");
    s
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return -1.0;
    }
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i.min(v.len() - 1)]
}

#[cfg(test)]
mod tests {
    use super::{keystrokes, pct};

    #[test]
    fn typed_text_as_keys() {
        let k = keystrokes("-x y\n");
        assert_eq!(k.len(), 5);
        assert_eq!(k[0].key_char.as_deref(), Some("-"));
        assert_eq!(k[2].key.as_str(), "space");
        assert_eq!(k[4].key.as_str(), "enter");
    }

    #[test]
    fn percentiles() {
        assert_eq!(pct(&[1.0, 2.0, 3.0, 4.0], 0.5), 3.0);
        assert_eq!(pct(&[], 0.5), -1.0);
    }
}
