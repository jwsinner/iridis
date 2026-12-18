//! `iridis --perf-floor FILE`: the speed-of-light run for `ttw.s1` (ADR 0110,
//! `docs/perf/a-13-ttw.md`).
//!
//! It does only the work `ttw.s1` cannot avoid, each part as cheaply as this stack allows:
//! the process exec, UI framework init plus one window with one line of text and its first
//! frame (UI thread), and, in parallel on a second thread, reading the session file and the
//! file to show, parsing it and highlighting its first screen (60 lines). It marks
//! `workspace.session_read`, `floor.highlighted` and `ui.first_frame`; the floor is the launch
//! to the later of the last two. `cargo xtask perf-e2e` runs it as the `ttw-floor` scenario
//! with `IRIDIS_TRACE_EXIT_AFTER=ui.first_frame,floor.highlighted`.

use std::path::PathBuf;

use gpui_kit::*;

use crate::perf::{self, Phase};

/// Lines highlighted: one screen of the editor.
const SCREEN_LINES: u32 = 60;

struct FloorView {
    first: bool,
}

impl Render for FloorView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.first {
            self.first = false;
            window.on_next_frame(|_, cx| perf::reached(Phase::FirstFrame, cx));
        }
        div()
            .size_full()
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xd4d4d4))
            .child("defmodule Floor do")
    }
}

/// Reads the session and `file`, parses it and highlights its first screen. Returns the
/// number of highlight spans (so the work can't be optimised away).
fn read_and_highlight(file: &std::path::Path) -> usize {
    let session = crate::paths::Session::load();
    perf::mark(Phase::SessionRead);
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let parsed = ide_index::ParsedFile::new(text);
    let end = parsed
        .lines()
        .line_start(SCREEN_LINES)
        .map_or(parsed.text().len(), |o| o as usize);
    let mut spans = Vec::new();
    ide_index::Highlighter::new().highlight(&parsed, 0..end, &mut spans);
    std::hint::black_box(&session);
    spans.len()
}

/// Runs the floor app until it reaches its exit phases (or the window is closed).
pub fn run(file: PathBuf) {
    let (done, highlighted) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let n = read_and_highlight(&file);
        ide_perf::mark(Phase::FloorHighlighted);
        log::info!("floor: {n} highlight spans");
        done.send(()).ok();
    });
    gpui_kit::application().run(move |cx| {
        perf::mark(Phase::AppInit);
        // Quit from the UI thread: exiting the process from the worker while the main thread
        // renders races the GPU driver's teardown (seen as SIGSEGV under llvmpipe).
        cx.spawn(async move |cx| {
            let ok = cx
                .background_executor()
                .spawn(async move { highlighted.recv().is_ok() })
                .await;
            if ok {
                cx.update(|cx| perf::check_exit(Phase::FloorHighlighted, cx));
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1360.), px(860.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };
        cx.open_window(options, |_, cx| {
            perf::mark(Phase::WindowOpened);
            cx.new(|_| FloorView { first: true })
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
