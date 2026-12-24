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
//! P-08 adds: `open_*_ms`, the open's breakdown (queue for the background thread, read,
//! the editor's text copy, the first-screen parse, the hop back to the UI thread, the wait
//! for the frame pacer) and `open_work_ms`, the open without that wait (ADR 0430);
//! `floor_open_*`, the same for a two-line file; `pacer_ms`, the frame pacer's period; and
//! for the 10k file `bulk`:
//! a whole-file reformat (the `format_overhead` disturbance: a third of the lines), its undo
//! and redo, and a project replace of `Generated.` in the file and its undo. Each records
//! the edit's handler, every UI-thread stall over 2 ms in the next 1.5 s (a 1 ms heartbeat
//! on the UI thread; a gap is a busy thread: the edit, a frame's draw and present), the
//! frames' draws, and when the parse is exact again. Each stall is split into the time in
//! our own handlers and frames' draws (`max_work_in_a_stall_ms`) and the rest (present, X
//! events, GPUI's own work). An `idle` control records the same with no edit (a redraw).
//! `IRIDIS_PERF_EDIT_BULK_ONLY=1` runs only the bulk edits.
//!
//! `IRIDIS_PERF_EDIT_DIR=<dir>` generates the files in `dir` instead (C-04: a directory
//! inside a trusted project, so the files are Expert documents and every keystroke goes
//! through the language client). The language client's own cost is then reported too:
//! `lsp_keystroke_us`, its work inside each keystroke (scheduling the flush, moving
//! diagnostics), and `lsp_flush_us`, each throttled `didChange` flush (reading the change
//! log, building the change, posting it to the session thread).
//!
//! `IRIDIS_PERF_EDIT_VIM=1` turns Vim mode on first (V-01, ADR 0684): typing then goes
//! through Vim's keystroke interceptor in insert mode (`a` after `End`), for paired
//! `edit.input` runs with Vim on and off. The JSON says `"vim": true`.
//!
//! `IRIDIS_PERF_EDIT_GROUPS=3` types with the editor split into three groups (B-08, ADR
//! 0784): the two other groups show other files (2k lines each), and must not redraw while
//! the focused one is typed in. `IRIDIS_PERF_EDIT_GROUPS=3same` shows the typed-in file in
//! all three (two read-only views following each edit: the case with work in the other
//! groups). The JSON says `"groups"` and `"same_file"`, and each file's
//! `inactive_group_renders` (renders of unfocused groups while typing), `views` (views of
//! the typed-in file), `views_in_sync` (every view's text is the editor's after the
//! keystrokes) and `view_resyncs` (views found out of step and resynced: must be 0).
//!
//! `IRIDIS_PERF_EDIT_BLAME=1` (ADR 0938) shows a made-up blame of the typed-in file (a
//! commit per 40 lines; no git run) before typing, so with `3same` every group's blame
//! column follows the keystrokes. The JSON says `"blame": true`, and each file's
//! `blame_paints` and `blame_views` count the columns painted while typing and the views
//! they were in (3 with `3same`).
//!
//! `IRIDIS_PERF_EDIT_LONG=<bytes>` (hardening batch K1, ADR 1114) puts a line of about that
//! many bytes (a list literal, as generated data or a minified asset has) where the typing
//! happens: the open, the first paint and every keystroke then lay out, highlight and
//! re-index that line. The JSON says `"long_line": <bytes>`, and each file's `compare` records
//! Compare with Disk of the typed-in file (a diff holding the long line) as a bulk record.
//!
//! Results are written as JSON; then the app deletes the generated files, discards the
//! edits (no recovery snapshots) and quits. Software-rendered on CI (llvmpipe under Xvfb).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui_kit::*;

use crate::editor::{Editors, EditorsEvent};

const ENV_OUT: &str = "IRIDIS_PERF_EDIT";
const ENV_LINES: &str = "IRIDIS_PERF_EDIT_LINES";
const ENV_DIR: &str = "IRIDIS_PERF_EDIT_DIR";
const ENV_VIM: &str = "IRIDIS_PERF_EDIT_VIM";
const ENV_GROUPS: &str = "IRIDIS_PERF_EDIT_GROUPS";
const ENV_BLAME: &str = "IRIDIS_PERF_EDIT_BLAME";
const ENV_LONG: &str = "IRIDIS_PERF_EDIT_LONG";
const OPENS: usize = 15;
const KEYS: usize = 200;
const KEY_GAP: Duration = Duration::from_millis(30);
const TYPED: &str = "value = compute(arg, :atom) |> Enum.map(& &1) ";

/// Whether the benchmark was requested (the editor area then paints its marker canvas).
pub fn active() -> bool {
    thread_local!(static ON: bool = std::env::var_os(ENV_OUT).is_some());
    ON.with(|on| *on)
}

thread_local!(static INACTIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// Called when an unfocused editor group renders (B-08: counted while typing).
pub fn group_rendered() {
    INACTIVE.with(|c| c.set(c.get() + 1));
}

thread_local!(static BLAME_PAINTS: std::cell::RefCell<(usize, Vec<gpui_kit::EntityId>)> =
    const { std::cell::RefCell::new((0, Vec::new())) });

/// Called when a view's blame column paints (ADR 0938: counted while typing, per view).
pub fn blame_painted(view: gpui_kit::EntityId) {
    BLAME_PAINTS.with(|b| {
        let mut b = b.borrow_mut();
        b.0 += 1;
        if !b.1.contains(&view) {
            b.1.push(view);
        }
    });
}

thread_local!(static RESYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// Called when a view of a file had to be resynced from its editor (ADR 0772: a bug).
pub fn view_resynced() {
    RESYNCS.with(|c| c.set(c.get() + 1));
}

/// `IRIDIS_PERF_EDIT_GROUPS`: how many groups, and whether they all show the typed-in file.
fn groups_mode() -> (usize, bool) {
    let v = std::env::var(ENV_GROUPS).unwrap_or_default();
    let same = v.ends_with("same");
    let n = v
        .trim_end_matches("same")
        .parse()
        .unwrap_or(1usize)
        .clamp(1, 4);
    (n, same)
}

#[derive(Default)]
struct Probe {
    /// Start of the current frame's draw (the workspace's render).
    frame_at: Option<Instant>,
    /// An open in flight: the path and when it was requested.
    open: Option<(PathBuf, Instant)>,
    /// Request → the tab's insertion started (background read + parse, thread hops), and
    /// the load's own phases.
    open_loaded: Option<(Instant, crate::editor::LoadTiming)>,
    /// When the tab was inserted (editor state built).
    open_inserted: Option<Instant>,
    /// Request → end of the first paint showing it, that frame's draw time, and the wait
    /// from the tab's insertion to the start of that frame.
    open_done: Option<(Duration, Duration, Duration)>,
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

/// Called when `Editors` starts inserting a tab for `path` (with its load's timing) and when
/// it has finished (`None`).
pub fn tab_inserting(path: &Path, load: Option<&crate::editor::LoadTiming>) {
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        if let Some((want, _)) = &p.open
            && want == path
        {
            let now = Instant::now();
            match load {
                Some(l) => p.open_loaded = Some((now, *l)),
                None => p.open_inserted = Some(now),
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
        if let Some(f) = p.frame_at {
            record_frame(f, draw);
        }
        if let Some((path, t0)) = &p.open
            && p.open_done.is_none()
            && active == Some(path.as_path())
        {
            let wait = match (p.open_inserted, p.frame_at) {
                (Some(i), Some(f)) if f > i => f - i,
                _ => Duration::ZERO,
            };
            p.open_done = Some((now - *t0, draw, wait));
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
                        crate::system_end::quit(cx);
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
    let vim = std::env::var_os(ENV_VIM).is_some_and(|v| v == "1");
    if vim {
        cx.update(|_, cx| editors.update(cx, |e, cx| e.set_vim(true, cx)))
            .ok();
    }
    let pacer = pacer(cx).await;
    let _ = write!(json, "\",\n  \"vim\": {vim},");
    let (groups, same) = groups_mode();
    let _ = write!(json, "\n  \"groups\": {groups}, \"same_file\": {same},");
    let blame = std::env::var_os(ENV_BLAME).is_some_and(|v| v == "1");
    let _ = write!(json, "\n  \"blame\": {blame},");
    let _ = write!(json, "\n  \"long_line\": {},", long_line_bytes());
    let _ = write!(json, "\n  \"pacer_ms\": {},", stats(&pacer));
    // The floor of `edit.open` as measured: a two-line file through the same path (read,
    // tab, pacer wait, first draw), 15 opens.
    let floor = dir.join("floor.ex");
    let _ = std::fs::create_dir_all(&dir);
    if std::fs::write(&floor, "defmodule Floor do\nend\n").is_ok() {
        let mut total = Vec::new();
        let mut wait = Vec::new();
        let mut draw = Vec::new();
        let mut work = Vec::new();
        for i in 0..=OPENS {
            let Some(o) = open_once(editors, &floor, cx).await else {
                break;
            };
            if i > 0 {
                total.push(o.total);
                wait.push(o.wait);
                draw.push(o.draw);
                work.push(o.total - o.wait);
            }
            cx.update(|window, cx| editors.update(cx, |e, cx| e.perf_close(&floor, window, cx)))
                .ok();
            sleep(cx, Duration::from_millis(50)).await;
        }
        let _ = write!(
            json,
            "\n  \"floor_open_ms\": {}, \"floor_open_wait_ms\": {}, \"floor_open_draw_ms\": {}, \
             \"floor_open_work_ms\": {},",
            stats(&total),
            stats(&wait),
            stats(&draw),
            stats(&work)
        );
    }
    json.push_str("\n  \"files\": [");
    for (n, &lines) in sizes.iter().enumerate() {
        let path = dir.join(format!("large_{lines}.ex"));
        let gen_path = path.clone();
        let bytes = cx
            .background_executor()
            .spawn(async move {
                let text = with_long_line(
                    ide_index::testgen::large_file(lines),
                    lines / 2,
                    long_line_bytes(),
                );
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
        // `IRIDIS_PERF_EDIT_BULK_ONLY=1`: only the bulk edits (for profiling them).
        let r = if std::env::var_os("IRIDIS_PERF_EDIT_BULK_ONLY").is_some() {
            Run::default()
        } else {
            measure(editors, &path, &dir, lines, cx).await
        };
        let bulk = if lines <= 20_000 {
            bulk_edits(editors, &dir, lines, cx).await
        } else {
            "null".to_owned()
        };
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
             \n     \"open_ms\": {}, \"open_work_ms\": {},\
             \n     \"open_load_ms\": {},\
             \n     \"open_insert_ms\": {},\
             \n     \"open_draw_ms\": {},\
             \n     \"open_queue_ms\": {}, \"open_read_ms\": {}, \"open_copy_ms\": {},\
             \n     \"open_parse_ms\": {}, \"open_hop_ms\": {}, \"open_wait_ms\": {},\
             \n     \"full_parse_ms\": {:.1},\
             \n     \"input_handled_ms\": {},\
             \n     \"input_draw_ms\": {},\
             \n     \"input_work_ms\": {},\
             \n     \"input_painted_ms\": {},\
             \n     \"input_next_frame_ms\": {},\
             \n     \"lsp_keystroke_us\": {},\
             \n     \"lsp_flush_us\": {}, \"lsp_diagnostics\": {},\
             \n     \"input_work_frames_p95\": {}, \"input_painted_frames_p95\": {}, \"lost\": {}, \"text_hash\": \"{:016x}\",\
             \n     \"inactive_group_renders\": {}, \"views\": {}, \"views_in_sync\": {}, \"view_resyncs\": {},\
             \n     \"blame_paints\": {}, \"blame_views\": {},\
             \n     \"compare\": {},\
             \n     \"bulk\": {}}}",
            r.open_first,
            stats(&r.opens),
            stats(&r.open_work),
            stats(&r.open_load),
            stats(&r.open_insert),
            stats(&r.open_draw),
            stats(&r.open_parts[0]),
            stats(&r.open_parts[1]),
            stats(&r.open_parts[2]),
            stats(&r.open_parts[3]),
            stats(&r.open_parts[4]),
            stats(&r.open_parts[5]),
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
            r.text_hash,
            r.inactive_renders,
            r.views,
            r.views_in_sync,
            r.view_resyncs,
            r.blame_paints,
            r.blame_views,
            r.compare.as_deref().unwrap_or("null"),
            bulk,
        );
    }
    json.push_str("\n  ]\n}\n");
    let _ = std::fs::remove_dir_all(&dir);
    json
}

/// `IRIDIS_PERF_EDIT_LONG`: the long line's length (0: none).
fn long_line_bytes() -> usize {
    std::env::var(ENV_LONG)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0)
}

/// `text` with a line of at least `bytes` bytes (`    _ = [0, 1, 2, …]`) inserted as line
/// `at` (0-based), where the typing goes; `text` itself for 0.
fn with_long_line(text: String, at: usize, bytes: usize) -> String {
    if bytes == 0 {
        return text;
    }
    let start = text
        .match_indices('\n')
        .nth(at.saturating_sub(1))
        .map_or(0, |(i, _)| if at == 0 { 0 } else { i + 1 });
    let mut line = String::with_capacity(bytes + 16);
    line.push_str("    _ = [");
    let mut i = 0usize;
    while line.len() < bytes {
        let _ = write!(line, "{i}, ");
        i += 1;
    }
    line.push_str("0]\n");
    let mut out = String::with_capacity(text.len() + line.len());
    out.push_str(&text[..start]);
    out.push_str(&line);
    out.push_str(&text[start..]);
    out
}

thread_local!(static TICKS: RefCell<Vec<Instant>> = const { RefCell::new(Vec::new()) });

fn tick_chain(window: &mut Window, left: usize) {
    TICKS.with(|t| t.borrow_mut().push(Instant::now()));
    if left > 0 {
        window.on_next_frame(move |window, _| tick_chain(window, left - 1));
    }
}

/// The frame pacer's period: the intervals between 31 consecutive frame requests (GPUI's
/// X11 client ticks at the RandR mode's rate; Xvfb's mode depends on the screen size).
async fn pacer(cx: &mut AsyncWindowContext) -> Vec<f64> {
    TICKS.with(|t| t.borrow_mut().clear());
    cx.update(|window, _| window.on_next_frame(|window, _| tick_chain(window, 30)))
        .ok();
    wait_for(cx, Duration::from_secs(5), |_| {
        TICKS.with(|t| t.borrow().len() > 30)
    })
    .await;
    TICKS.with(|t| t.borrow().windows(2).map(|w| ms(w[1] - w[0])).collect())
}

#[derive(Default)]
struct Run {
    /// `IRIDIS_PERF_EDIT_LONG`: Compare with Disk of the typed-in file (its diff holds the
    /// long line), as a bulk record.
    compare: Option<String>,
    open_first: f64,
    opens: Vec<f64>,
    open_load: Vec<f64>,
    open_insert: Vec<f64>,
    open_draw: Vec<f64>,
    /// The open without the wait for the frame tick (ADR 0430).
    open_work: Vec<f64>,
    /// Breakdown of `open_load` and the pacer wait: queue, read, copy, parse, hop, wait.
    open_parts: [Vec<f64>; 6],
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
    /// A hash of the file's text after the keystrokes (Vim on and off must agree).
    text_hash: u64,
    /// Renders of unfocused editor groups while typing (B-08).
    inactive_renders: usize,
    /// Views of the typed-in file, whether they all have its text, and resyncs (ADR 0772).
    views: usize,
    views_in_sync: bool,
    view_resyncs: usize,
    /// Blame column paints while typing, and the views they were in (ADR 0938).
    blame_paints: usize,
    blame_views: usize,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// One timed open: request → first paint of its editor, and its phases, in ms. `None` on
/// timeout.
async fn open_once(
    editors: &Entity<Editors>,
    path: &Path,
    cx: &mut AsyncWindowContext,
) -> Option<OpenPhases> {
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
        let (_, t0) = p.open.take()?;
        let (total, draw, wait) = p.open_done.take().filter(|_| ok)?;
        let (at_loaded, l) = p.open_loaded.take()?;
        let at_inserted = p.open_inserted.take()?;
        Some(OpenPhases {
            total: ms(total),
            load: ms(at_loaded - t0),
            queue: ms(l.started.saturating_duration_since(t0)),
            read: ms(l.read),
            copy: ms(l.copy),
            parse: ms(l.parse),
            hop: ms(at_loaded.saturating_duration_since(l.done)),
            insert: ms(at_inserted - at_loaded),
            wait: ms(wait),
            draw: ms(draw),
        })
    })
}

/// The phases of one open (ms).
struct OpenPhases {
    /// Request → end of the first paint showing the file.
    total: f64,
    /// Request → the tab's insertion started.
    load: f64,
    /// Request → the background load started.
    queue: f64,
    read: f64,
    copy: f64,
    parse: f64,
    /// The load finished → its result ran on the UI thread.
    hop: f64,
    /// Building the editor state and the tab.
    insert: f64,
    /// Inserted → the start of the frame that showed it (the frame pacer).
    wait: f64,
    /// That frame's draw (workspace render start → editor paint end).
    draw: f64,
}

async fn measure(
    editors: &Entity<Editors>,
    path: &Path,
    dir: &Path,
    lines: usize,
    cx: &mut AsyncWindowContext,
) -> Run {
    let mut r = Run::default();
    let opens = if lines > 20_000 { 5 } else { OPENS };
    for i in 0..=opens {
        let Some(o) = open_once(editors, path, cx).await else {
            log::error!("perf-edit: open of {} never painted", path.display());
            return r;
        };
        let t = o.total;
        if i == 0 {
            r.open_first = t;
        } else {
            r.opens.push(t);
            r.open_load.push(o.load);
            r.open_insert.push(o.insert);
            r.open_draw.push(o.draw);
            r.open_work.push(t - o.wait);
            for (v, x) in r
                .open_parts
                .iter_mut()
                .zip([o.queue, o.read, o.copy, o.parse, o.hop, o.wait])
            {
                v.push(x);
            }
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
    // B-08: split the editor (the file stays open, so the opens above are one group).
    let (groups, same) = groups_mode();
    let mut others = Vec::new();
    if groups > 1 {
        if !same {
            for k in 1..groups {
                let p = dir.join(format!("other_{k}.ex"));
                let gen_path = p.clone();
                let ok = cx
                    .background_executor()
                    .spawn(async move {
                        std::fs::write(&gen_path, ide_index::testgen::large_file(2_000)).is_ok()
                    })
                    .await;
                if ok && open_once(editors, &p, cx).await.is_some() {
                    others.push(p);
                }
            }
            open_once(editors, path, cx).await;
        }
        let o = others.clone();
        let p = path.to_path_buf();
        cx.update(|window, cx| {
            editors.update(cx, |e, cx| e.perf_groups(groups, &p, &o, window, cx))
        })
        .ok();
        sleep(cx, Duration::from_millis(500)).await;
    }
    if std::env::var_os(ENV_BLAME).is_some_and(|v| v == "1") {
        let p = path.to_path_buf();
        let shown = cx
            .update(|_, cx| editors.update(cx, |e, cx| e.perf_blame(&p, cx)))
            .unwrap_or(false);
        if !shown {
            log::warn!("perf-edit: no blame for {}", path.display());
        }
        sleep(cx, Duration::from_millis(300)).await;
    }
    // Typing mid-file, inside a function body.
    cx.update(|window, cx| {
        editors.update(cx, |e, cx| {
            e.goto_line((lines / 2) as u32, window, cx);
            e.focus_active(window, cx);
        });
        window.dispatch_keystroke(Keystroke::parse("end").expect("key"), cx);
        // Vim mode: append after the line's last character (insert mode).
        if editors.read(cx).vim_on() {
            window.dispatch_keystroke(Keystroke::parse("a").expect("key"), cx);
        }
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
    INACTIVE.with(|c| c.set(0));
    BLAME_PAINTS.with(|b| *b.borrow_mut() = (0, Vec::new()));
    RESYNCS.with(|c| c.set(0));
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
    r.inactive_renders = INACTIVE.with(|c| c.get());
    (r.blame_paints, r.blame_views) = BLAME_PAINTS.with(|b| {
        let b = b.borrow();
        (b.0, b.1.len())
    });
    // Past the typing pause, so the pause's whole-text check ran too.
    sleep(cx, Duration::from_millis(600)).await;
    r.view_resyncs = RESYNCS.with(|c| c.get());
    (r.views_in_sync, r.views) = cx
        .update(|_, cx| editors.read(cx).perf_views_in_sync(path, cx))
        .unwrap_or((false, 0));
    r.text_hash = cx
        .update(|_, cx| editors.read(cx).perf_text_hash(path, cx))
        .unwrap_or(0);
    // The last throttled flush.
    sleep(cx, Duration::from_millis(100)).await;
    PROBE.with(|p| {
        let mut p = p.borrow_mut();
        r.lsp_key = std::mem::take(&mut p.lsp_key);
        r.lsp_flush = std::mem::take(&mut p.lsp_flush);
        r.lsp_diags = std::mem::take(&mut p.lsp_diags);
    });
    // The long line in the diff view: Compare with Disk (the buffer differs from the file
    // by the typed text, on the long line). The view shapes its widest lines.
    if long_line_bytes() > 0 {
        let p = path.to_path_buf();
        let b = record_bulk(editors, path, cx, |_, cx| {
            editors.update(cx, |_, cx| cx.emit(EditorsEvent::Compare(p.clone())));
            0
        })
        .await;
        r.compare = Some(b.json());
        cx.update(|window, cx| {
            window.dispatch_keystroke(Keystroke::parse("escape").expect("key"), cx);
        })
        .ok();
        sleep(cx, Duration::from_millis(200)).await;
    }
    cx.update(|window, cx| {
        editors.update(cx, |e, cx| {
            e.perf_close(path, window, cx);
            for o in &others {
                e.perf_close(o, window, cx);
            }
        })
    })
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

// ---- Large multi-hunk edits (P-08) ------------------------------------------------------

/// Main-thread heartbeat and frame log while a bulk edit is measured.
#[derive(Default)]
struct Recording {
    on: bool,
    /// Heartbeat wake-ups (a 1 ms timer on the UI thread): a gap is the thread being busy.
    beats: Vec<Instant>,
    /// Frames drawn: start of the draw, and the draw (render start → editor paint end).
    frames: Vec<(Instant, Duration)>,
    /// Time in our own handlers, by [`Part`]: total ms and the longest call.
    parts: [(f64, f64); Part::COUNT],
    /// When our own handlers ran (the edit's handler and every [`Part`]): start, end.
    work: Vec<(Instant, Instant)>,
}

/// Our handlers on the UI thread that a bulk edit runs through.
#[derive(Clone, Copy)]
pub enum Part {
    /// The Elixir highlighter's edit handling (reparse).
    Highlight,
    /// `Editors::on_edits` (ide-doc sync, language client, diagnostics, git marks).
    OnEdits,
    /// `Editors::on_pause` (symbols, outline, dirty check).
    Pause,
    /// Installing a background parse.
    Install,
}

impl Part {
    const COUNT: usize = 4;
    const NAMES: [&'static str; Part::COUNT] = ["highlight", "on_edits", "pause", "install"];
}

/// Records time spent in `part` while a bulk edit is measured.
pub fn part(part: Part, d: Duration) {
    REC.with(|r| {
        let mut r = r.borrow_mut();
        if r.on {
            let e = &mut r.parts[part as usize];
            e.0 += ms(d);
            e.1 = e.1.max(ms(d));
            let end = Instant::now();
            r.work.push((end - d, end));
        }
    });
}

thread_local!(static REC: RefCell<Recording> = RefCell::new(Recording::default()));

fn record_frame(at: Instant, draw: Duration) {
    REC.with(|r| {
        let mut r = r.borrow_mut();
        if r.on {
            r.frames.push((at, draw));
        }
    });
}

/// One bulk edit's cost on the UI thread.
#[derive(Default)]
struct Bulk {
    /// The edit's own handler (apply or the undo keystroke), ms.
    apply: f64,
    /// Hunks (reformat) or replacements.
    hunks: usize,
    /// UI-thread stalls over 2 ms during the 1.5 s after the edit (heartbeat gaps), ms.
    stalls: Vec<f64>,
    /// The longest stall with no frame drawn in it (our handlers, other tasks), and the
    /// longest with one (that frame's draw, then its present: raster and the WSI's copy),
    /// with that frame's draw.
    max_plain: f64,
    max_frame: (f64, f64),
    /// Over the stalls: the most time in one stall spent in our own handlers or in a
    /// frame's draw (layout and paint, ours and GPUI's), and the most spent in anything
    /// else (the present: raster and the WSI's copy; X events; GPUI's own work), ms.
    max_work: f64,
    max_rest: f64,
    /// Draws of the frames in that window, ms.
    draws: Vec<f64>,
    /// Edit → the tab's parse is exact again (background reparse landed), ms.
    settled: f64,
    parts: [(f64, f64); Part::COUNT],
}

impl Bulk {
    fn json(&self) -> String {
        let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        let list = |v: &[f64]| {
            let mut s = String::from("[");
            for (i, x) in v.iter().enumerate() {
                if i > 0 {
                    s.push_str(", ");
                }
                let _ = write!(s, "{x:.2}");
            }
            s.push(']');
            s
        };
        let mut parts = String::from("{");
        for (i, (name, (total, max))) in Part::NAMES.iter().zip(self.parts).enumerate() {
            if i > 0 {
                parts.push_str(", ");
            }
            let _ = write!(parts, "\"{name}\": [{total:.2}, {max:.2}]");
        }
        parts.push('}');
        format!(
            "{{\"hunks\": {}, \"apply_ms\": {:.2}, \"parts_total_max_ms\": {parts}, \
             \"max_stall_without_frame_ms\": {:.2}, \"max_stall_with_frame_ms\": {:.2}, \
             \"its_draw_ms\": {:.2}, \"max_work_in_a_stall_ms\": {:.2}, \
             \"max_rest_of_a_stall_ms\": {:.2}, \"max_stall_ms\": {:.2}, \"stalls_over_2ms\": {}, \
             \"max_draw_ms\": {:.2}, \"frames\": {}, \"draws_ms\": {}, \"settled_ms\": {:.1}}}",
            self.hunks,
            self.apply,
            self.max_plain,
            self.max_frame.0,
            self.max_frame.1,
            self.max_work,
            self.max_rest,
            max(&self.stalls),
            list(&self.stalls),
            max(&self.draws),
            self.draws.len(),
            list(&self.draws),
            self.settled,
        )
    }
}

/// Runs `edit` on the UI thread and records the thread's stalls and frames for 1.5 s.
async fn record_bulk(
    editors: &Entity<Editors>,
    path: &Path,
    cx: &mut AsyncWindowContext,
    edit: impl FnOnce(&mut Window, &mut App) -> usize,
) -> Bulk {
    REC.with(|r| {
        *r.borrow_mut() = Recording {
            on: true,
            ..Recording::default()
        }
    });
    cx.update(|window, cx| {
        window
            .spawn(cx, async move |cx| {
                while REC.with(|r| r.borrow().on) {
                    REC.with(|r| r.borrow_mut().beats.push(Instant::now()));
                    cx.background_executor()
                        .timer(Duration::from_millis(1))
                        .await;
                }
            })
            .detach();
    })
    .ok();
    sleep(cx, Duration::from_millis(100)).await;
    let mut b = Bulk::default();
    let t0 = Instant::now();
    if let Ok(n) = cx.update(|window, cx| {
        let t = Instant::now();
        let n = edit(window, cx);
        b.apply = ms(t.elapsed());
        REC.with(|r| r.borrow_mut().work.push((t, Instant::now())));
        n
    }) {
        b.hunks = n;
    }
    let settled = wait_for(cx, Duration::from_secs(5), |cx| {
        cx.update(|_, cx| editors.read(cx).perf_parse_settled(path))
            .unwrap_or(true)
    })
    .await;
    b.settled = if settled { ms(t0.elapsed()) } else { f64::NAN };
    let rest = Duration::from_millis(1500).saturating_sub(t0.elapsed());
    sleep(cx, rest).await;
    let rec = REC.with(|r| std::mem::take(&mut *r.borrow_mut()));
    // Our handlers and the frames' draws, as intervals (the handler of the edit contains
    // parts: overlaps are counted once).
    let mut busy: Vec<(Instant, Instant)> = rec.work.clone();
    busy.extend(rec.frames.iter().map(|&(at, d)| (at, at + d)));
    busy.sort_by_key(|&(a, _)| a);
    for w in rec.beats.windows(2).filter(|w| w[1] >= t0) {
        let gap = ms(w[1] - w[0]);
        if gap <= 2.0 {
            continue;
        }
        b.stalls.push(gap);
        let work = ms(covered(&busy, w[0], w[1]));
        b.max_work = b.max_work.max(work);
        b.max_rest = b.max_rest.max(gap - work);
        let frame = rec
            .frames
            .iter()
            .find(|(at, _)| *at >= w[0] && *at < w[1])
            .map(|(_, d)| ms(*d));
        match frame {
            Some(d) if gap > b.max_frame.0 => b.max_frame = (gap, d),
            Some(_) => {}
            None => b.max_plain = b.max_plain.max(gap),
        }
    }
    b.parts = rec.parts;
    b.draws = rec
        .frames
        .iter()
        .filter(|(at, _)| *at >= t0)
        .map(|(_, d)| ms(*d))
        .collect();
    b
}

/// How much of `from..to` the sorted intervals `busy` cover.
fn covered(busy: &[(Instant, Instant)], from: Instant, to: Instant) -> Duration {
    let mut total = Duration::ZERO;
    let mut at = from;
    for &(a, e) in busy {
        let (a, e) = (a.max(at), e.min(to));
        if e > a {
            total += e - a;
            at = e;
        }
    }
    total
}

/// The disturbed text (what a formatter would fix): leading indentation removed on five
/// lines in fifteen and `", "` doubled on two, as in `ide-lsp`'s `format_overhead` example.
fn disturbed(formatted: &str) -> String {
    let mut out = String::with_capacity(formatted.len());
    for (i, line) in formatted.split_inclusive('\n').enumerate() {
        match i % 15 {
            0 | 3 | 6 | 9 | 12 if line.starts_with(' ') => out.push_str(line.trim_start()),
            5 | 10 if line.contains(", ") => out.push_str(&line.replace(", ", ",  ")),
            _ => out.push_str(line),
        }
    }
    out
}

/// Whole-file reformat, its undo and redo, and a project replace in the file and its undo,
/// on a file of `lines` lines (P-08). Returns the JSON object.
async fn bulk_edits(
    editors: &Entity<Editors>,
    dir: &Path,
    lines: usize,
    cx: &mut AsyncWindowContext,
) -> String {
    let formatted = ide_index::testgen::large_file(lines);
    let text = disturbed(&formatted);
    let path = dir.join(format!("large_{lines}_fmt.ex"));
    if let Err(e) = std::fs::write(&path, &text) {
        log::error!("perf-edit: write {}: {e}", path.display());
        return "null".into();
    }
    if open_once(editors, &path, cx).await.is_none() {
        return "null".into();
    }
    wait_for(cx, Duration::from_secs(10), |cx| {
        cx.update(|_, cx| editors.read(cx).perf_fully_parsed(&path))
            .unwrap_or(true)
    })
    .await;
    cx.update(|window, cx| {
        editors.update(cx, |e, cx| {
            e.goto_line((lines / 2) as u32, window, cx);
            e.focus_active(window, cx);
        })
    })
    .ok();
    sleep(cx, Duration::from_millis(300)).await;
    // Plan off the UI thread, as `workspace_format` does.
    let Ok(Ok(target)) = cx.update(|_, cx| editors.update(cx, |e, cx| e.format_target(false, cx)))
    else {
        return "null".into();
    };
    let version = target.version;
    let rope = target.rope;
    let plan = cx
        .background_executor()
        .spawn(async move {
            let old = rope.to_string();
            let plan = ide_doc::Reformat::plan(&old, &formatted, None);
            (old, plan)
        })
        .await;
    let (old, Some(plan)) = plan else {
        return "null".into();
    };
    let p = path.clone();
    let reformat = record_bulk(editors, &path, cx, |window, cx| {
        editors
            .update(cx, |e, cx| {
                e.apply_reformat(&p, version, &plan, &old, window, cx)
            })
            .map_or(0, |a| a.hunks)
    })
    .await;
    let key = |k: &'static str| {
        move |window: &mut Window, cx: &mut App| {
            window.dispatch_keystroke(Keystroke::parse(k).expect("key"), cx);
            0
        }
    };
    // Control: the same window with no edit, one redraw requested (frames as they come).
    let idle = record_bulk(editors, &path, cx, |window, _| {
        window.refresh();
        0
    })
    .await;
    let undo = record_bulk(editors, &path, cx, key("ctrl-z")).await;
    let redo = record_bulk(editors, &path, cx, key("ctrl-y")).await;
    // Project replace in this one file (B-05): every `Generated.` → `Gen.`, planned off the
    // UI thread against the buffer, applied as one edit.
    let snap = cx
        .update(|_, cx| {
            editors
                .read(cx)
                .open_snapshots()
                .into_iter()
                .find(|(q, _)| *q == path)
                .map(|(_, s)| s)
        })
        .ok()
        .flatten();
    let mut replace = Bulk::default();
    let mut replace_undo = Bulk::default();
    if let Some(snap) = snap {
        let files = vec![path.clone()];
        let fp = cx
            .background_executor()
            .spawn(async move {
                use ide_search::{Overlay, ReplacePlan, ReplaceTarget, SearchQuery, Source};
                let q = SearchQuery::literal("Generated.").compile().ok()?;
                let overlays = [Overlay::from_snapshot(0, &snap)];
                let targets = [ReplaceTarget {
                    file: 0,
                    source: Source::Buffer {
                        version: snap.version.get(),
                    },
                }];
                ReplacePlan::new(&q, "Gen.", &files, &targets, &overlays)
                    .files
                    .pop()
            })
            .await;
        if let Some(fp) = fp {
            let n = fp.edits().len();
            let p = path.clone();
            replace = record_bulk(editors, &path, cx, |window, cx| {
                match editors.update(cx, |e, cx| e.apply_file_plan(&p, &fp, window, cx)) {
                    Ok(()) => n,
                    Err(e) => {
                        log::error!("perf-edit: replace refused: {e}");
                        0
                    }
                }
            })
            .await;
            replace_undo = record_bulk(editors, &path, cx, key("ctrl-z")).await;
        }
    }
    cx.update(|window, cx| editors.update(cx, |e, cx| e.perf_close(&path, window, cx)))
        .ok();
    sleep(cx, Duration::from_millis(100)).await;
    format!(
        "{{\"lines\": {lines}, \"reformat\": {},\n     \"idle\": {},\n     \"undo\": {},\n     \"redo\": {},\
         \n     \"replace\": {},\n     \"replace_undo\": {}}}",
        reformat.json(),
        idle.json(),
        undo.json(),
        redo.json(),
        replace.json(),
        replace_undo.json(),
    )
}

#[cfg(test)]
mod tests {
    use super::with_long_line;

    #[test]
    fn the_long_line_goes_where_the_typing_goes() {
        let text = "a\nb\nc\nd\n".to_owned();
        let out = with_long_line(text.clone(), 2, 100);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!((lines[1], lines[3]), ("b", "c"));
        assert!(lines[2].starts_with("    _ = [0, 1, 2") && lines[2].len() >= 100);
        assert!(with_long_line(text.clone(), 0, 10).ends_with("\na\nb\nc\nd\n"));
        assert_eq!(with_long_line(text.clone(), 1, 0), text);
    }
}
