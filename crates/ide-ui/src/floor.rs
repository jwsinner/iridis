//! `iridis --perf-floor [FILE]`: the speed-of-light run for `ttw.s1` and `launch.cold`
//! (ADRs 0110, 0332; `docs/perf/a-13-ttw.md`).
//!
//! It does only what showing a window cannot avoid on this stack: the process exec, GPUI's
//! platform init, one window with one line of text, and its first frame. No IDE work (since
//! P-05: the session read, file read, parse and highlight that ran beside it before cost
//! under a millisecond once highlighting needed no query compile, ADR 0330, and belong to
//! the IDE's overhead, not to the floor). It marks `ui.app_init`, `ui.window_opened` and
//! `ui.first_frame`; the floor is launch → `ui.first_frame`. `FILE` is accepted and ignored.
//!
//! `floor.highlighted` is still marked, at once, so the `ttw-floor` scenario as written
//! before P-05 (exit after `ui.first_frame,floor.highlighted`) runs unchanged; ADR 0332
//! proposes dropping it from `perf/e2e.toml`.

use gpui_kit::*;

use crate::perf::{self, Phase};

struct FloorView {
    first: bool,
}

impl Render for FloorView {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if self.first {
            self.first = false;
            window.on_next_frame(perf::first_frame);
        }
        div()
            .size_full()
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xd4d4d4))
            .child("defmodule Floor do")
    }
}

/// Runs the floor app until it reaches its exit phases (or the window is closed).
pub fn run() {
    // The app quits on the UI thread once `ui.first_frame` is reached (exiting from another
    // thread while the main thread renders races the GPU driver's teardown).
    ide_perf::mark(Phase::FloorHighlighted);
    gpui_kit::application().run(move |cx| {
        perf::mark(Phase::AppInit);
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
