//! The Calls panel in the bottom dock (C-20; ADR 0646): one trace's calls as a table,
//! laid out like the Debug panel (IntelliJ's and Xcode's debug areas).
//!
//! ```text
//! ┌ ◉ ShopWeb.ProductController.index/2 · 23 of 50 calls · stops in 12 s   ■ Stop  Clear ┐
//! │  #  Time     Process          Arguments             Result          Duration │ Call 23 │
//! │ 23  +1.24 s  #PID<0.701.0>    (%Plug.Conn{…}, %{})  %Plug.Conn{…}    0.10 ms │ caller… │
//! └──────────────────────────────────────────────────────────────────────────────┴─────────┘
//! ```
//!
//! The table is a `uniform_list` (only visible rows are laid out); the detail pane shows
//! the selected call's whole previews and its caller, a link to the line it was called
//! from. The toolbar's chips switch between traces (up to eight are kept).

use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_runtime::helper::live::{CallEntry, CallResult};

use super::{LiveService, TraceUi, TraceUiState, duration_text};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

/// The call number's column.
const SEQ_W: Pixels = px(44.);
/// The time column.
const TIME_W: Pixels = px(76.);
/// The process column.
const PID_W: Pixels = px(124.);
/// The duration column.
const DUR_W: Pixels = px(76.);
/// The detail pane.
const DETAIL_W: Pixels = px(360.);
/// Widest a trace chip's name is drawn.
const CHIP_W: Pixels = px(300.);

/// Where a caller's link points.
pub enum CallsEvent {
    /// Open a project file at a 1-based line (relative paths are under the root).
    Open(PathBuf, u32),
    /// Trace the same function again, with the same limits.
    TraceAgain(super::TraceRequest),
}

/// See the module docs.
pub struct CallsPanel {
    service: Entity<LiveService>,
    list: UniformListScrollHandle,
    /// The selected call (its number) in the shown trace.
    selected: Option<u64>,
    /// New calls scroll the table to the bottom until the user picks a row.
    follow: bool,
    shown_len: usize,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<CallsEvent> for CallsPanel {}

impl CallsPanel {
    pub fn new(service: Entity<LiveService>, cx: &mut Context<Self>) -> CallsPanel {
        let sub = cx.observe(&service, |this, _, cx| this.service_changed(cx));
        CallsPanel {
            service,
            list: UniformListScrollHandle::new(),
            selected: None,
            follow: true,
            shown_len: 0,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    fn service_changed(&mut self, cx: &mut Context<Self>) {
        let n = self
            .service
            .read(cx)
            .shown_trace()
            .map_or(0, |t| t.log.entries.len());
        if n != self.shown_len {
            if self.follow && n > 0 {
                self.list.scroll_to_item(n - 1, ScrollStrategy::Bottom);
            }
            self.shown_len = n;
        }
        cx.notify();
    }

    /// Selects call `seq` (the demo driver).
    pub fn select(&mut self, seq: u64, cx: &mut Context<Self>) {
        self.selected = Some(seq);
        self.follow = false;
        let ix = self
            .service
            .read(cx)
            .shown_trace()
            .and_then(|t| t.log.entries.binary_search_by_key(&seq, |e| e.seq).ok());
        if let Some(ix) = ix {
            self.list.scroll_to_item(ix, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn show(&mut self, key: u64, cx: &mut Context<Self>) {
        self.selected = None;
        self.follow = true;
        self.shown_len = 0;
        self.service.update(cx, |s, cx| {
            s.shown = Some(key);
            cx.notify();
        });
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let s = self.service.read(cx);
        let shown = s.shown;
        let mut chips = div().flex().items_center().gap(space::S1).min_w_0();
        for t in s.traces.iter().rev() {
            let on = Some(t.key) == shown;
            let key = t.key;
            let n = t.log.entries.len();
            let color = match t.state {
                TraceUiState::Running | TraceUiState::Starting => p.accent,
                TraceUiState::Failed(_) => p.danger,
                TraceUiState::Stopped => p.text_muted,
            };
            let tip: SharedString =
                format!("{} on the {}\n{}", t.label, t.target.label(), t.status()).into();
            chips = chips.child(
                div()
                    .id(("calls-chip", key))
                    .h(size::ICON_BUTTON)
                    .px(space::S2)
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .text_small()
                    .when(on, |d| d.bg(p.selected_inactive).text_color(p.text))
                    .when(!on, |d| {
                        d.text_color(p.text_muted).hover(|st| st.bg(p.hover))
                    })
                    .child(Icon::new(Lucide::Activity).size(icon::XS).text_color(color))
                    .child(div().max_w(CHIP_W).truncate().child(t.label.clone()))
                    .child(ui::badge(n.to_string(), None, cx))
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(key, cx))),
            );
        }
        let t = s.shown_trace();
        let status = t.map(TraceUi::status).unwrap_or_default();
        let timing = t.and_then(TraceUi::timing).map(|(p50, max)| {
            SharedString::from(format!(
                "median {} · slowest {}",
                duration_text(p50),
                duration_text(max)
            ))
        });
        let live = t.is_some_and(TraceUi::live);
        let key = t.map(|t| t.key);
        let finished = s.traces.iter().any(|t| !t.live());
        let again = t.filter(|t| !t.live()).map(|t| t.req.clone());
        div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .child(chips)
            .child(ui::spacer())
            .when(!status.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(status),
                )
            })
            .children(timing.map(|t| {
                div()
                    .flex_none()
                    .text_small()
                    .text_color(p.text_subtle)
                    .child(t)
            }))
            .when_some(key.filter(|_| live), |d, key| {
                d.child(
                    Button::new("calls-stop")
                        .label("Stop")
                        .icon(IconName::Square)
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.service.update(cx, |s, cx| s.stop(key, cx))
                        })),
                )
            })
            .when_some(again, |d, req| {
                d.child(
                    Button::new("calls-again")
                        .label("Trace Again")
                        .icon(Lucide::RotateCcw)
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(CallsEvent::TraceAgain(req.clone()))
                        })),
                )
            })
            .when(finished, |d| {
                d.child(
                    Button::new("calls-clear")
                        .label("Clear")
                        .ghost()
                        .small()
                        .tooltip("Remove the finished traces")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected = None;
                            this.service.update(cx, |s, cx| s.clear_finished(cx))
                        })),
                )
            })
    }

    fn header(cx: &App) -> Div {
        let p = design::colors(cx);
        let col = |w: Option<Pixels>, t: &'static str| {
            let d = div()
                .text_label()
                .text_color(p.text_muted)
                .truncate()
                .child(t);
            match w {
                Some(w) => d.w(w).flex_none(),
                None => d.flex_1().min_w_0(),
            }
        };
        div()
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .child(col(Some(SEQ_W), "#"))
            .child(col(Some(TIME_W), "Time"))
            .child(col(Some(PID_W), "Process"))
            .child(col(None, "Arguments"))
            .child(col(None, "Result"))
            .child(col(Some(DUR_W), "Duration"))
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let s = self.service.read(cx);
        let Some(t) = s.shown_trace() else {
            return Vec::new();
        };
        let first = t.log.entries.first().map_or(0, |e| e.at_ns);
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(e) = t.log.entries.get(ix) else {
                break;
            };
            let seq = e.seq;
            let selected = self.selected == Some(seq);
            let (result, color) = result_text(e, &p);
            let at = offset_text(e.at_ns - first);
            let pid = crate::debug_ui::present::pid_text(e.pid.id, e.pid.serial);
            out.push(
                div()
                    .id(("calls-row", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .text_small()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected_inactive))
                    .when(!selected, |d| d.hover(|st| st.bg(p.hover)))
                    .child(
                        div()
                            .w(SEQ_W)
                            .flex_none()
                            .text_color(p.text_subtle)
                            .child(seq.to_string()),
                    )
                    .child(
                        div()
                            .w(TIME_W)
                            .flex_none()
                            .text_color(p.text_muted)
                            .child(at),
                    )
                    .child(
                        div()
                            .w(PID_W)
                            .flex_none()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.text_muted)
                            .child(pid),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.text)
                            .child(one_line(&e.args)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(color)
                            .child(result),
                    )
                    .child(
                        div()
                            .w(DUR_W)
                            .flex_none()
                            .text_color(p.text_muted)
                            .child(e.duration.map(duration_text).unwrap_or_default()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(seq);
                        this.follow = false;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    fn detail(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let s = self.service.read(cx);
        let t = s.shown_trace()?;
        let seq = self.selected?;
        let e = t.log.entries.iter().find(|e| e.seq == seq)?;
        let (result, color) = result_text(e, &p);
        let result_label = match &e.result {
            CallResult::Returned(_) => "Returned",
            CallResult::Raised { class, .. } if class == "throw" => "Threw",
            CallResult::Raised { class, .. } if class == "exit" => "Exited",
            CallResult::Raised { .. } => "Raised",
            CallResult::Pending => "Result",
            CallResult::Untraced => "Result",
        };
        let message = match &e.result {
            CallResult::Raised {
                message: Some(m), ..
            } => Some(m.clone()),
            _ => None,
        };
        let full_result: SharedString = match &e.result {
            CallResult::Returned(v) => v.clone().into(),
            CallResult::Raised { preview, .. } => preview.clone().into(),
            _ => result.clone(),
        };
        let caller = e.caller.as_ref().map(|c| {
            let f = crate::debug_ui::present::function_label(&c.module, &c.function, c.arity);
            let at = match (&c.file, c.line) {
                (Some(file), Some(l)) => Some((PathBuf::from(file), l)),
                _ => None,
            };
            let place = at.as_ref().map(|(f, l)| {
                let name = f.file_name().map_or_else(
                    || f.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                format!("{name}:{l}")
            });
            (f, place, at)
        });
        let section = |label: &'static str| {
            div()
                .pt(space::S2)
                .text_label()
                .text_color(p.text_muted)
                .child(label)
        };
        let code = |text: SharedString, color: Hsla| {
            div()
                .px(space::S2)
                .py(space::S1)
                .rounded(radius::SM)
                .bg(p.inset)
                .font_family(mono.clone())
                .text_small()
                .text_color(color)
                .whitespace_normal()
                .child(text)
        };
        let pid = crate::debug_ui::present::pid_text(e.pid.id, e.pid.serial);
        Some(
            div()
                .id("calls-detail")
                .w(DETAIL_W)
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .p(space::S3)
                .border_l_1()
                .border_color(p.border)
                .overflow_y_scroll()
                .child(div().text_title().child(format!("Call {seq}")))
                .child(div().text_small().text_color(p.text_muted).child(format!(
                            "{pid} · {}",
                            e.duration
                                .map(duration_text)
                                .unwrap_or_else(|| "still running".into())
                        )))
                .when_some(caller, |d, (f, place, at)| {
                    d.child(section("Called From")).child(
                        div()
                            .id("calls-caller")
                            .flex()
                            .flex_col()
                            .text_small()
                            .child(div().text_color(p.text).child(f))
                            .when_some(place, |d, place| {
                                d.child(
                                    div()
                                        .text_color(p.link)
                                        .when(at.is_some(), |d| d.cursor_pointer())
                                        .child(place),
                                )
                            })
                            .when_some(at, |d, (path, line)| {
                                d.on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(CallsEvent::Open(path.clone(), line))
                                }))
                            }),
                    )
                })
                .child(section("Arguments"))
                .child(code(e.args.clone().into(), p.text))
                .child(section(result_label))
                .child(code(full_result, color))
                .children(message.map(|m| {
                    div()
                        .pt(space::S1)
                        .text_small()
                        .text_color(p.danger)
                        .child(m)
                }))
                .into_any_element(),
        )
    }
}

/// A call's result on one line and its colour.
fn result_text(e: &CallEntry, p: &design::Palette) -> (SharedString, Hsla) {
    match &e.result {
        CallResult::Returned(v) => (one_line(v).into(), p.text),
        CallResult::Raised {
            class,
            kind,
            preview,
            ..
        } => {
            let what = match kind {
                Some(k) => k.strip_prefix("Elixir.").unwrap_or(k).to_owned(),
                None => one_line(preview),
            };
            (format!("{class}: {what}").into(), p.danger)
        }
        CallResult::Pending => ("…".into(), p.text_muted),
        CallResult::Untraced => ("(a tail call: no return)".into(), p.text_muted),
    }
}

/// `+12.4 ms`, `+1.24 s` after the trace's first call.
fn offset_text(ns: i64) -> String {
    let ms = ns.max(0) as f64 / 1e6;
    if ms < 1000. {
        format!("+{ms:.1} ms")
    } else {
        format!("+{:.2} s", ms / 1000.)
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Focusable for CallsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CallsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let s = self.service.read(cx);
        let Some(t) = s.shown_trace() else {
            return div()
                .size_full()
                .bg(p.panel)
                .child(ui::empty_state(
                    Lucide::Activity,
                    "No Traces Yet",
                    "Right-click a function and choose Trace Calls (or use the gutter's breakpoint \
                     editor). Its next calls show here with their arguments, results and timing; \
                     the trace stops by itself.",
                    cx,
                ))
                .into_any_element();
        };
        let n = t.log.entries.len();
        let waiting = n == 0 && t.live();
        let failed = match &t.state {
            TraceUiState::Failed(why) => Some(why.clone()),
            _ => None,
        };
        let body: AnyElement = if let Some(why) = failed.filter(|_| n == 0) {
            ui::empty_state(IconName::TriangleAlert, "The Trace Did Not Run", why, cx)
                .into_any_element()
        } else if waiting {
            let label = t.label.clone();
            ui::empty_state(
                Lucide::Activity,
                format!("Waiting for Calls to {label}"),
                "Use the app: each call shows here as it returns.",
                cx,
            )
            .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(Self::header(cx))
                .child(
                    uniform_list("calls-rows", n, cx.processor(Self::render_rows))
                        .flex_1()
                        .p(space::S1)
                        .track_scroll(&self.list),
                )
                .into_any_element()
        };
        let detail = self.detail(cx);
        div()
            .id("calls-panel")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .text_ui()
            .text_color(p.text)
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(body),
                    )
                    .children(detail),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn offsets_read_at_a_glance() {
        assert_eq!(offset_text(0), "+0.0 ms");
        assert_eq!(offset_text(12_400_000), "+12.4 ms");
        assert_eq!(offset_text(1_240_000_000), "+1.24 s");
    }
}
