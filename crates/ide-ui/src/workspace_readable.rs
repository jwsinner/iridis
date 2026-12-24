//! Readable output in the window (O-01; ADRs 0804, 0805): the Output commands, Paste as
//! Readable Output and Open Last Error in Readable View.
//!
//! The commands act on the readable view in the editor area if one is shown there, else on
//! the console's. Open Last Error reads the active terminal's text when the TERMINAL panel
//! is shown (the terminal itself keeps only its `file:line` links), else the console's
//! output. Pasted and terminal text is recognised on a worker, then shown as a finished view.

use gpui_kit::*;

use super::lsp_ui::Bottom;
use super::{Aux, Workspace};
use crate::design::{self, TypeScale as _, ui};
use crate::readable::model::{Readable, classifier_for};
use crate::readable::{ReadableEvent, ReadableView};

/// Which readable view a command goes to.
fn target(ws: &Workspace, cx: &App) -> Entity<ReadableView> {
    match &ws.aux {
        Some(Aux::Readable { view, .. }) => view.clone(),
        _ => ws.runtime.console.read(cx).readable().clone(),
    }
}

impl Workspace {
    /// An Output command: shows the console when that is its target.
    pub(super) fn output_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ReadableView, &mut Window, &mut Context<ReadableView>),
    ) {
        if !matches!(self.aux, Some(Aux::Readable { .. })) {
            self.lsp_ui.bottom = Some(Bottom::Console);
        }
        let v = target(self, cx);
        v.update(cx, |v, cx| f(v, window, cx));
        cx.notify();
    }

    /// Paste as Readable Output: the clipboard's text as entries.
    pub(super) fn paste_readable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            self.status
                .update(cx, |s, cx| s.notice("The clipboard has no text".into(), cx));
            return;
        };
        self.open_readable(text, "Pasted Output".into(), false, window, cx);
    }

    /// Open Last Error in Readable View: the terminal's text (TERMINAL shown) or the
    /// console's output.
    pub(super) fn open_last_error(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.lsp_ui.bottom == Some(Bottom::Terminal) {
            let text = self
                .terminal
                .panel
                .read(cx)
                .active_view()
                .map(|v| v.read(cx).session().emu().lock().all_text());
            match text {
                Some(t) if !t.trim().is_empty() => {
                    self.open_readable(t, "Terminal Output".into(), true, window, cx)
                }
                _ => self.status.update(cx, |s, cx| {
                    s.notice("The terminal has no output".into(), cx)
                }),
            }
            return;
        }
        self.lsp_ui.bottom = Some(Bottom::Console);
        let v = self.runtime.console.read(cx).readable().clone();
        let found = v.update(cx, |v, cx| v.reveal_last_error(cx));
        if !found {
            self.status
                .update(cx, |s, cx| s.notice("No error in the output".into(), cx));
        }
        cx.notify();
    }

    /// Shows `text` as readable output in the editor area (recognised on a worker).
    pub(super) fn open_readable(
        &mut self,
        text: String,
        title: SharedString,
        reveal_error: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let classifier = classifier_for(self.root.as_deref(), None);
        let task = cx.background_spawn(async move { Readable::from_text(&text, classifier) });
        cx.spawn_in(window, async move |this, cx| {
            let model = task.await;
            this.update_in(cx, |this, window, cx| {
                let shared = std::sync::Arc::new(std::sync::Mutex::new(model));
                let (_, idle) = async_channel::bounded::<()>(1);
                let view = cx.new(|cx| ReadableView::new(shared, idle, cx));
                let sub = cx.subscribe_in(
                    &view,
                    window,
                    |this, view, ev: &ReadableEvent, window, cx| match ev {
                        ReadableEvent::Link(text, l) => {
                            this.open_link(text.clone(), l.clone(), window, cx)
                        }
                        ReadableEvent::Notice(n) => {
                            this.status.update(cx, |s, cx| s.notice(n.clone(), cx))
                        }
                        ReadableEvent::ShowProcess(_) => {}
                        ReadableEvent::Suspect(id) => {
                            let model = view.read(cx).model().clone();
                            this.suspect_entry(model, *id, window, cx)
                        }
                    },
                );
                if reveal_error {
                    let found = view.update(cx, |v, cx| v.reveal_last_error(cx));
                    if !found {
                        this.status.update(cx, |s, cx| {
                            s.notice("No error found; showing all of it".into(), cx)
                        });
                    }
                }
                let f = view.read(cx).focus_handle(cx);
                this.aux = Some(Aux::Readable {
                    view,
                    title,
                    _sub: sub,
                });
                window.focus(&f, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The editor area's readable view: a header with its title and Close, then the view.
    pub(super) fn render_readable_aux(
        &self,
        view: &Entity<ReadableView>,
        title: &SharedString,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.editor)
            .child(
                ui::panel_header(cx)
                    .child(title.clone())
                    .child(
                        div()
                            .text_caption()
                            .text_color(p.text_subtle)
                            .child("readable output · secrets masked in entries and copies"),
                    )
                    .child(ui::spacer())
                    .child(
                        ui::icon_button(
                            "readable-close",
                            gpui_kit::component::IconName::Close,
                            "Close",
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.close_aux(window, cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(view.clone()))
            .into_any_element()
    }
}

impl Workspace {
    /// The `log.flood` driver (`IRIDIS_PERF_LOG_FLOOD`; [`crate::readable::perf`]).
    pub(super) fn log_flood_start(&mut self, cx: &mut Context<Self>) {
        use crate::readable::feed::LogFeed;
        use crate::readable::perf;
        use crate::runtime_ui::log::LogBuf;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};
        static STARTED: AtomicBool = AtomicBool::new(false);
        let Some(file) = perf::file() else { return };
        if STARTED.swap(true, Ordering::Relaxed) {
            return;
        }
        let bytes = match std::fs::read(file) {
            Ok(b) => perf::repeat_to(b, perf::lines()),
            Err(e) => {
                ::log::warn!("perf: log.flood: {}: {e}", file.display());
                crate::system_end::quit(cx);
                return;
            }
        };
        let raw = perf::raw();
        let buf = Arc::new(Mutex::new(LogBuf::new()));
        let model = Readable::shared(ide_output::frames::Classifier::with_apps(&["shop"]));
        let (done_tx, done_rx) = async_channel::bounded::<()>(1);
        let feed = (!raw).then(|| LogFeed::start(buf.clone(), model.clone(), done_tx));
        let view = cx.new(|cx| ReadableView::new(model.clone(), done_rx, cx));
        view.update(cx, |v, cx| {
            v.set_tail(Some(buf.clone()));
            if raw {
                v.toggle_raw(cx);
            }
        });
        let sub = cx.subscribe(&view, |_, _, _: &ReadableEvent, _| {});
        self.aux = Some(Aux::Readable {
            view: view.clone(),
            title: std::env::var("IRIDIS_PERF_LOG_FLOOD_TITLE")
                .unwrap_or_else(|_| "Log Flood (perf driver)".into())
                .into(),
            _sub: sub,
        });
        perf::arm();
        let prod: perf::Shared = Default::default();
        let (wake_tx, wake_rx) = async_channel::bounded::<()>(1);
        {
            let (buf, prod) = (buf.clone(), prod.clone());
            std::thread::Builder::new()
                .name("iridis-perf-flood".into())
                .spawn(move || {
                    // The view's first frames come before the flood.
                    std::thread::sleep(Duration::from_millis(800));
                    let mut pushes = Vec::with_capacity(bytes.len() / 4096 + 1);
                    let mut append = Vec::with_capacity(bytes.len() / 4096 + 1);
                    let start = Instant::now();
                    let mut lines = 0;
                    // IRIDIS_PERF_LOG_FLOOD_RATE=<lines/s>: paced (default: full speed).
                    let rate: Option<f64> = std::env::var("IRIDIS_PERF_LOG_FLOOD_RATE")
                        .ok()
                        .and_then(|r| r.parse().ok())
                        .filter(|r: &f64| *r > 0.0);
                    for chunk in bytes.chunks(4096) {
                        if let Some(r) = rate {
                            let due = start + Duration::from_secs_f64(lines as f64 / r);
                            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                                std::thread::sleep(wait);
                            }
                        }
                        let t = Instant::now();
                        lines = {
                            let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                            b.push(chunk);
                            b.dropped_lines() + b.complete() as u64
                        };
                        append.push(t.elapsed().as_nanos() as u64);
                        pushes.push((lines, Instant::now()));
                        let _ = wake_tx.try_send(());
                    }
                    let mut p = prod.lock().unwrap_or_else(|e| e.into_inner());
                    p.start = Some(start);
                    p.end = Some(Instant::now());
                    p.pushes = pushes;
                    p.append_ns = append;
                    p.lines = lines;
                })
                .ok();
        }
        // The console's path: the reader's wake-up kicks the feed (Raw: redraws).
        let v2 = view.clone();
        cx.spawn(async move |_, cx| {
            while wake_rx.recv().await.is_ok() {
                if let Some(f) = &feed {
                    f.kick();
                }
                v2.update(cx, |v, cx| v.raw_arrived(cx));
            }
            // Keep the feed until the flood ends.
            drop(feed);
        })
        .detach();
        cx.spawn(async move |_, cx| {
            let deadline = Instant::now() + Duration::from_secs(180);
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;
                let done = {
                    let p = prod.lock().unwrap_or_else(|e| e.into_inner());
                    p.end.is_some() && {
                        let shown = if raw {
                            p.lines
                        } else {
                            crate::readable::model::lock(&model).out.end_line()
                        };
                        shown >= p.lines
                    }
                };
                if done || Instant::now() > deadline {
                    break;
                }
            }
            // A few frames after the last line.
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let (line, json) = {
                let p = prod.lock().unwrap_or_else(|e| e.into_inner());
                perf::report(&p, raw)
            };
            ::log::info!("{line}");
            eprintln!("{line}");
            if let Some(out) = std::env::var_os("IRIDIS_PERF_LOG_FLOOD_OUT") {
                let _ = std::fs::write(out, json);
            }
            // Screenshots: show one kind of entry, then hold the window.
            if let Ok(kind) = std::env::var("IRIDIS_PERF_LOG_FLOOD_SHOW") {
                view.update(cx, |v, cx| v.show_first(&kind, cx));
                let hold = std::env::var("IRIDIS_PERF_LOG_FLOOD_HOLD")
                    .ok()
                    .and_then(|h| h.parse().ok())
                    .unwrap_or(10);
                cx.background_executor()
                    .timer(Duration::from_secs(hold))
                    .await;
            }
            cx.update(crate::system_end::quit);
        })
        .detach();
        cx.notify();
    }
}
