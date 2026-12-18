//! In-app editor benchmark (ADR 0153): `edit.open` and `edit.input` measured with internal
//! markers, for `perf/budgets.toml`'s editor budgets until `perf-e2e` grows editor scenarios.
//!
//! `IRIDIS_PERF_EDIT=<out.json>` makes the app, once `ttw.s1` is reached, generate Elixir
//! files of 10k and 50k lines (`ide_index::testgen::large_file`, override with
//! `IRIDIS_PERF_EDIT_LINES=10000,50000`) in a temp directory, then for each:
//!
//! - **open**: request the file and time to the end of the first paint of its editor
//!   (highlighted: the highlighter runs in the editor's layout), repeated with the file in
//!   the OS cache; the tab is closed in between.
//! - **input**: with the file open (whole parse installed) and the cursor mid-file, type
//!   characters through `Window::dispatch_keystroke` (the same path as a key press, minus the
//!   OS) about every 30 ms and time each keystroke to (a) handled, (b) the end of the paint
//!   of the frame showing it (a zero-size canvas painted after the editor), (c) the start of
//!   the next frame request, which includes presenting and the frame pacer's wait. `work` is
//!   (a) plus that frame's draw (workspace render start → editor paint end): the CPU time the
//!   keystroke costs, without the wait for the frame tick.
//!
//! An Xvfb window without a window manager is never "active", so gpui would cap it at
//! 30 fps; under this driver the window opts out of that cap (`main.rs`), as a focused
//! window being typed in is not capped either.
//!
//! `IRIDIS_PERF_EDIT_DIR=<dir>` generates the files in `dir` instead (C-04: a directory
//! inside a trusted project, so the files are Expert documents and every keystroke goes
//! through the language client). The language client's own cost is then reported too:
//! `lsp_keystroke_us`, its work inside each keystroke (scheduling the flush, moving
//! diagnostics), and `lsp_flush_us`, each throttled `didChange` flush (reading the change
//! log, building the change, posting it to the session thread).
//!
//! Results are written as JSON; then the app deletes the generated files, discards the
//! edits (no recovery snapshots) and quits. Software-rendered on CI (llvmpipe under Xvfb).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::editor::Editors;

const ENV_OUT: &str = "IRIDIS_PERF_EDIT";
const ENV_LINES: &str = "IRIDIS_PERF_EDIT_LINES";
const ENV_DIR: &str = "IRIDIS_PERF_EDIT_DIR";
const OPENS: usize = 15;
const KEYS: usize = 200;
const KEY_GAP: Duration = Duration::from_millis(30);
const TYPED: &str = "value = compute(arg, :atom) |> Enum.map(& &1) ";

/// Whether the benchmark was requested (the editor area then paints its marker canvas).
pub fn active() -> bool {
    thread_local!(static ON: bool = std::env::var_os(ENV_OUT).is_some());
    ON.with(|on| *on)
}

#[derive(Default)]
struct Probe {
    /// Start of the current frame's draw (the workspace's render).
    frame_at: Option<Instant>,
    /// An open in flight: the path and when it was requested.
    open: Option<(PathBuf, Instant)>,
    /// Request → the tab's insertion started (background read + parse, thread hops).
    open_loaded: Option<Duration>,
    /// Request → the tab was inserted (editor state built).
    open_inserted: Option<Duration>,
    /// Request → end of the first paint showing it, and that frame's draw time.
    open_done: Option<(Duration, Duration)>,
    /// A keystroke in flight: when it was dispatched.
    key: Option<Instant>,
    /// Dispatch → end of the paint showing it, and that frame's draw time.
    key_painted: Option<(Duration, Duration)>,
    key_frame: Option<Duration>,
    /// Language client work inside keystrokes, and per flush (µs).
    lsp_key: Vec<f64>,
    lsp_flush: Vec<f64>,
    /// Most diagnostics the typed-in file had while typing.
    lsp_diags: usize,
}

/// Records how many diagnostics the edited file has (the per-keystroke cost grows with it).
pub fn lsp_diagnostics(n: usize) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        p.lsp_diags = p.lsp_diags.max(n);
    });
}

/// What a language client sample measured.
pub enum LspSample {
    /// Its work inside one keystroke's edit handling.
    Keystroke,
    /// One throttled flush.
    Flush,
}

/// Records a language client sample (only while the benchmark runs).
pub fn lsp_sample(kind: LspSample, d: Duration) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let us = d.as_secs_f64() * 1e6;
        match kind {
            LspSample::Keystroke => p.lsp_key.push(us),
            LspSample::Flush => p.lsp_flush.push(us),
        }
    });
}

thread_local!(static PROBE: RefCell<Probe> = RefCell::new(Probe::default()));

/// Called first thing in the workspace's render: a frame's draw starts.
pub fn frame_started() {
    PROBE.with(|p| p.borrow_mut().frame_at = Some(Instant::now()));
}

/// Called when `Editors` starts (`done = false`) and finishes inserting a tab for `path`.
pub fn tab_inserting(path: &Path, done: bool) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        if let Some((want, t0)) = &p.open
            && want == path
        {
            let d = t0.elapsed();
            if done {
                p.open_inserted = Some(d);
            } else {
                p.open_loaded = Some(d);
            }
        }
    });
}

/// Called from the editor area's marker canvas at the end of each paint (after the editor).
pub fn painted(active: Option<&Path>) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        let now = Instant::now();
        let draw = p.frame_at.map_or(Duration::ZERO, |f| now - f);
        if let Some((path, t0)) = &p.open
            && p.open_done.is_none()
            && active == Some(path.as_path())
        {
            p.open_done = Some((now - *t0, draw));
        }
        if let Some(t0) = p.key
            && p.key_painted.is_none()
        {
            p.key_painted = Some((now - t0, draw));
        }
    });
}

/// Starts the benchmark if requested (call once, when `ttw.s1` is reached).
pub fn start(editors: Entity<Editors>, window: AnyWindowHandle, cx: &mut App) {
    let Some(out) = std::env::var_os(ENV_OUT).map(PathBuf::from) else {
        return;
    };
    let lines: Vec<usize> = std::env::var(ENV_LINES)
        .ok()
        .map(|s| s.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![10_000, 50_000]);
    log::info!("perf-edit: starting ({lines:?} lines) → {}", out.display());
    // Deferred: `start` runs inside the window's own update (a frame callback), where the
    // window cannot be updated again.
    cx.defer(move |cx| {
        let spawned = window.update(cx, |_, window, cx| {
            window
                .spawn(cx, async move |cx| {
                    let report = run(&editors, &lines, cx).await;
                    if let Err(e) = std::fs::write(&out, &report) {
                        log::error!("perf-edit: write {}: {e}", out.display());
                    }
                    log::info!("perf-edit: done\n{report}");
                    cx.update(|_, cx| {
                        editors.update(cx, |e, _| e.shutdown());
                        cx.quit();
                    })
                    .ok();
                })
                .detach();
        });
        if spawned.is_err() {
            log::error!("perf-edit: window gone");
        }
    });
}

async fn sleep(cx: &mut AsyncWindowContext, d: Duration) {
    cx.background_executor().timer(d).await;
}

/// Polls `done` every millisecond, up to `limit`.
async fn wait_for(
    cx: &mut AsyncWindowContext,
    limit: Duration,
    mut done: impl FnMut(&mut AsyncWindowContext) -> bool,
) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if done(cx) {
            return true;
        }
        sleep(cx, Duration::from_millis(1)).await;
    }
    false
}

async fn run(editors: &Entity<Editors>, sizes: &[usize], cx: &mut AsyncWindowContext) -> String {
    let dir = std::env::var_os(ENV_DIR)
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(format!("iridis-perf-edit-{}", std::process::id()));
    let mut json = String::from("{\n  \"rendering\": \"");
    json.push_str(if cfg!(target_os = "linux") {
        "linux (software under Xvfb when run by the perf container)"
    } else {
        std::env::consts::OS
    });
    json.push_str("\",\n  \"files\": [");
    for (n, &lines) in sizes.iter().enumerate() {
        let path = dir.join(format!("large_{lines}.ex"));
        let gen_path = path.clone();
        let bytes = cx
            .background_executor()
            .spawn(async move {
                let text = ide_index::testgen::large_file(lines);
                let _ = std::fs::create_dir_all(gen_path.parent().unwrap_or(Path::new(".")));
                std::fs::write(&gen_path, &text).map(|()| text.len())
            })
            .await;
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                log::error!("perf-edit: write {}: {e}", path.display());
                continue;
            }
        };
        let r = measure(editors, &path, lines, cx).await;
        if n > 0 {
            json.push(',');
        }
        let frames = |v: &[f64]| {
            if v.is_empty() {
                "null".to_owned()
            } else {
                format!("{:.2}", pct(v, 95.0) / (1000.0 / 60.0))
            }
        };
        let _ = write!(
            json,
            "\n    {{\"lines\": {lines}, \"bytes\": {bytes}, \"open_first_ms\": {:.2},\
             \n     \"open_ms\": {},\
             \n     \"open_load_ms\": {},\
             \n     \"open_insert_ms\": {},\
             \n     \"open_draw_ms\": {},\
             \n     \"full_parse_ms\": {:.1},\
             \n     \"input_handled_ms\": {},\
             \n     \"input_draw_ms\": {},\
             \n     \"input_work_ms\": {},\
             \n     \"input_painted_ms\": {},\
             \n     \"input_next_frame_ms\": {},\
             \n     \"lsp_keystroke_us\": {},\
             \n     \"lsp_flush_us\": {}, \"lsp_diagnostics\": {},\
             \n     \"input_work_frames_p95\": {}, \"input_painted_frames_p95\": {}, \"lost\": {}}}",
            r.open_first,
            stats(&r.opens),
            stats(&r.open_load),
            stats(&r.open_insert),
            stats(&r.open_draw),
            r.full_parse,
            stats(&r.handled),
            stats(&r.draw),
            stats(&r.work),
            stats(&r.painted),
            stats(&r.frame),
            stats(&r.lsp_key),
            stats(&r.lsp_flush),
            r.lsp_diags,
            frames(&r.work),
            frames(&r.painted),
            r.lost,
        );
    }
    json.push_str("\n  ]\n}\n");
    let _ = std::fs::remove_dir_all(&dir);
    json
}

#[derive(Default)]
struct Run {
    open_first: f64,
    opens: Vec<f64>,
    open_load: Vec<f64>,
    open_insert: Vec<f64>,
    open_draw: Vec<f64>,
    draw: Vec<f64>,
    work: Vec<f64>,
    full_parse: f64,
    handled: Vec<f64>,
    painted: Vec<f64>,
    frame: Vec<f64>,
    lsp_key: Vec<f64>,
    lsp_flush: Vec<f64>,
    lsp_diags: usize,
    lost: usize,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// One timed open: request → first paint of its editor, and its phases (load, insert, the
/// frame's draw), in ms. `None` on timeout.
async fn open_once(
    editors: &Entity<Editors>,
    path: &Path,
    cx: &mut AsyncWindowContext,
) -> Option<[f64; 4]> {
    let p = path.to_path_buf();
    cx.update(|window, cx| {
        PROBE.with(|probe| {
            let mut probe = probe.borrow_mut();
            probe.open = Some((p.clone(), Instant::now()));
            probe.open_done = None;
            probe.open_loaded = None;
            probe.open_inserted = None;
        });
        editors.update(cx, |e, cx| e.open(p, None, window, cx));
    })
    .ok()?;
    let ok = wait_for(cx, Duration::from_secs(10), |_| {
        PROBE.with(|p| p.borrow().open_done.is_some())
    })
    .await;
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        p.open = None;
        let (total, draw) = p.open_done.take().filter(|_| ok)?;
        let loaded = p.open_loaded.take().map_or(f64::NAN, ms);
        let inserted = p.open_inserted.take().map_or(f64::NAN, ms);
        Some([ms(total), loaded, inserted - loaded, ms(draw)])
    })
}

async fn measure(
    editors: &Entity<Editors>,
    path: &Path,
    lines: usize,
    cx: &mut AsyncWindowContext,
) -> Run {
    let mut r = Run::default();
    let opens = if lines > 20_000 { 5 } else { OPENS };
    for i in 0..=opens {
        let Some([t, load, insert, draw]) = open_once(editors, path, cx).await else {
            log::error!("perf-edit: open of {} never painted", path.display());
            return r;
        };
        if i == 0 {
            r.open_first = t;
        } else {
            r.opens.push(t);
            r.open_load.push(load);
            r.open_insert.push(insert);
            r.open_draw.push(draw);
        }
        // Let the background whole-file parse land (and measure it), then close.
        let t0 = Instant::now();
        wait_for(cx, Duration::from_secs(10), |cx| {
            cx.update(|_, cx| editors.read(cx).perf_fully_parsed(path))
                .unwrap_or(true)
        })
        .await;
        r.full_parse = ms(t0.elapsed()) + t;
        if i < opens {
            cx.update(|window, cx| editors.update(cx, |e, cx| e.perf_close(path, window, cx)))
                .ok();
            sleep(cx, Duration::from_millis(50)).await;
        }
    }
    // Typing mid-file, inside a function body.
    cx.update(|window, cx| {
        editors.update(cx, |e, cx| {
            e.goto_line((lines / 2) as u32, window, cx);
            e.focus_active(window, cx);
        });
        window.dispatch_keystroke(Keystroke::parse("end").expect("key"), cx);
    })
    .ok();
    sleep(cx, Duration::from_millis(200)).await;
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        p.lsp_key.clear();
        p.lsp_flush.clear();
        p.lsp_diags = 0;
    });
    let keys: Vec<Keystroke> = TYPED
        .chars()
        .filter_map(|c| {
            let name = match c {
                ' ' => "space".to_owned(),
                c if c.is_ascii_uppercase() => format!("shift-{}", c.to_ascii_lowercase()),
                c => c.to_string(),
            };
            // `parse` wants a static string; a few dozen bytes, once per run.
            Keystroke::parse(Box::leak(name.into_boxed_str())).ok()
        })
        .collect();
    for i in 0..KEYS {
        sleep(cx, KEY_GAP).await;
        let key = keys[i % keys.len()].clone();
        let handled = cx
            .update(|window, cx| {
                let t0 = Instant::now();
                PROBE.with(|p| {
                    let mut p = p.borrow_mut();
                    p.key = Some(t0);
                    p.key_painted = None;
                    p.key_frame = None;
                });
                window.dispatch_keystroke(key, cx);
                let handled = t0.elapsed();
                // Runs as the next frame request starts (before it draws); the one it
                // registers runs when the request after that starts, so after the frame
                // that showed the keystroke was drawn and presented.
                window.on_next_frame(move |window, _| {
                    window.on_next_frame(move |_, _| {
                        PROBE.with(|p| p.borrow_mut().key_frame = Some(t0.elapsed()));
                    });
                });
                handled
            })
            .ok();
        let ok = wait_for(cx, Duration::from_secs(2), |_| {
            PROBE.with(|p| {
                let p = p.borrow();
                p.key_painted.is_some() && p.key_frame.is_some()
            })
        })
        .await;
        let (painted, frame) = PROBE.with(|p| {
            let mut p = p.borrow_mut();
            p.key = None;
            (p.key_painted.take(), p.key_frame.take())
        });
        match (ok, handled, painted, frame) {
            (true, Some(h), Some((p, d)), Some(f)) => {
                r.handled.push(ms(h));
                r.draw.push(ms(d));
                r.work.push(ms(h) + ms(d));
                r.painted.push(ms(p));
                r.frame.push(ms(f));
            }
            _ => r.lost += 1,
        }
    }
    // The last throttled flush.
    sleep(cx, Duration::from_millis(100)).await;
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        r.lsp_key = std::mem::take(&mut p.lsp_key);
        r.lsp_flush = std::mem::take(&mut p.lsp_flush);
        r.lsp_diags = std::mem::take(&mut p.lsp_diags);
    });
    cx.update(|window, cx| editors.update(cx, |e, cx| e.perf_close(path, window, cx)))
        .ok();
    sleep(cx, Duration::from_millis(100)).await;
    r
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * (s.len() as f64 - 1.0)).round() as usize;
    s[rank.min(s.len() - 1)]
}

fn stats(v: &[f64]) -> String {
    if v.is_empty() {
        return "null".into();
    }
    let max = v.iter().copied().fold(f64::MIN, f64::max);
    format!(
        "{{\"n\": {}, \"p50\": {:.2}, \"p95\": {:.2}, \"max\": {:.2}}}",
        v.len(),
        pct(v, 50.0),
        pct(v, 95.0),
        max
    )
}
