//! Evaluate Selection and Trace Calls in the editor (C-20; ADR 0646): the inline result
//! card under the evaluated expression, the error squiggle in it, the trace mark in the
//! gutter's icon column and its popover.
//!
//! The card reads the workspace's [`LiveService`] when it is drawn: it only lays out the
//! rows of the value that are visible (`uniform_list`), and a row is expanded or a cut part
//! fetched by the service. An edit in the evaluated buffer closes the card (one entity-id
//! compare per edit, nothing else on the keystroke path), as do a click outside it and
//! its close button. Its position comes from the editor's last layout
//! (`range_to_bounds`): scrolled out of view, it is not drawn.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::TextDecoration;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_runtime::helper::inspect::RowKind;
use ide_runtime::helper::live::CallResult;

use super::{Editors, Tab};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};
use crate::live_ui::{
    self, EvalInput, EvalState, LiveService, TargetKind, TraceRequest, TraceUiState,
};

/// Width of the result card.
const CARD_W: Pixels = px(460.);
/// Rows of a value shown before the card scrolls.
const CARD_ROWS: usize = 12;
/// Indent per value level.
const INDENT: Pixels = px(14.);
/// The chevron's column.
const CHEVRON_W: Pixels = px(14.);
/// Width of the trace popover.
const POP_W: Pixels = px(400.);
/// Widest the target chip's text is drawn.
const CHIP_TEXT_W: Pixels = px(260.);
/// The call number's column in the trace popover.
const SEQ_W: Pixels = px(34.);
/// Calls the trace popover lists (the newest).
const POP_CALLS: usize = 5;
/// The squiggle's thickness.
const SQUIGGLE: Pixels = px(1.);
/// Longest buffer text sent along with an expression (the helper's limit).
const MAX_TEXT: usize = 4 << 20;

/// The trace glyph in the gutter.
pub const TRACE_ICON: &str = "icons/activity.svg";

/// A trace's mark: (row, running, the service's trace key).
pub type TraceMark = (usize, bool, u64);

/// The editor's evaluate-and-trace state.
#[derive(Default)]
pub struct EditorLive {
    pub(super) service: Option<Entity<LiveService>>,
    /// The editor whose buffer the shown result is for: an edit there closes the card.
    pub(super) result_tab: Option<EntityId>,
    /// The result serial and error range the squiggle was drawn for (a result first shows
    /// as running, then as its error: both are drawn).
    squiggled: Option<(u64, Option<Range<usize>>)>,
    /// The open trace popover: its trace and where it points.
    popover: Option<(u64, Point<Pixels>)>,
    rows: UniformListScrollHandle,
    _sub: Option<Subscription>,
}

impl Editors {
    /// The workspace's live service: the card and the trace popover read it.
    pub fn set_live_service(&mut self, service: Entity<LiveService>, cx: &mut Context<Self>) {
        let sub = cx.observe(&service, |this, _, cx| this.live_changed(cx));
        self.live.service = Some(service);
        self.live._sub = Some(sub);
    }

    /// The service changed: follow the result's tab and its squiggle.
    fn live_changed(&mut self, cx: &mut Context<Self>) {
        let Some(svc) = self.live.service.clone() else {
            return;
        };
        let s = svc.read(cx);
        let (path, serial, squiggle) = match &s.result {
            Some(r) => {
                let sq = match &r.state {
                    EvalState::Error(e) if live_ui::error_in_source(e) => {
                        Some(error_range(&r.input, e.line, e.column))
                    }
                    _ => None,
                };
                (Some(r.input.path.clone()), Some(r.serial), sq)
            }
            None => (None, None, None),
        };
        self.live.result_tab = path
            .as_ref()
            .and_then(|p| self.tabs.iter().find(|t| &t.path == p))
            .map(|t| t.state.entity_id());
        let key = serial.map(|n| (n, squiggle.clone()));
        if self.live.squiggled != key {
            self.live.squiggled = key;
            let danger = design::colors(cx).danger;
            for tab in &mut self.tabs {
                let mine = path.as_ref() == Some(&tab.path);
                let decos: Vec<TextDecoration> = match (&squiggle, mine) {
                    (Some(r), true) => vec![TextDecoration::new(
                        r.clone(),
                        HighlightStyle {
                            underline: Some(UnderlineStyle {
                                thickness: SQUIGGLE,
                                color: Some(danger),
                                wavy: true,
                            }),
                            ..Default::default()
                        },
                    )],
                    _ => Vec::new(),
                };
                match &tab.live_error {
                    Some(c) => c.set(decos, cx),
                    None if !decos.is_empty() => {
                        let c = tab
                            .state
                            .update(cx, |st, cx| st.create_decorations_collection(decos, cx));
                        tab.live_error = Some(c);
                    }
                    None => {}
                }
            }
        }
        cx.notify();
    }

    /// An edit in `state`'s buffer: the result card for it closes.
    pub(super) fn live_edited(&mut self, state: EntityId, cx: &mut Context<Self>) {
        if self.live.result_tab == Some(state) {
            self.live.result_tab = None;
            if let Some(s) = self.live.service.clone() {
                s.update(cx, |s, cx| s.dismiss(cx));
            }
        }
    }

    /// What Evaluate Selection sends from the active editor: the selection, or the
    /// cursor's line without its indentation. `Err` says why there is nothing.
    pub fn eval_input(&self, cx: &App) -> Result<EvalInput, &'static str> {
        let tab = self
            .active()
            .ok_or("Open a file to evaluate code from it")?;
        if !tab.lang.is_elixir() {
            return Err("Evaluate Selection works in Elixir files");
        }
        let st = tab.state.read(cx);
        let text = st.value();
        let sel = st.selected_range();
        let range = if sel.is_empty() {
            let at = sel.start.min(text.len());
            let start = text[..at].rfind('\n').map_or(0, |i| i + 1);
            let end = text[at..].find('\n').map_or(text.len(), |i| at + i);
            trim_range(&text, start..end)
        } else {
            trim_range(&text, sel)
        };
        if range.is_empty() {
            return Err("Select an expression to evaluate");
        }
        let source = text[range.clone()].to_owned();
        let line = text[..range.start].matches('\n').count() as u32 + 1;
        let module = self.module_at_line(tab, line);
        Ok(EvalInput {
            source,
            path: tab.path.clone(),
            range,
            module,
            line,
            text: (text.len() <= MAX_TEXT).then(|| text.to_string()),
        })
    }

    fn module_at_line(&self, tab: &Tab, line: u32) -> Option<String> {
        let parse = tab.parse.as_ref()?;
        let parse = parse.borrow();
        let file = &parse.file;
        ide_debug::locate::module_at_line(file.text().as_bytes(), file.symbols(), line)
    }

    /// The function at the active editor's cursor, for Trace Calls.
    pub fn trace_at_cursor(&self, cx: &App) -> Result<TraceRequest, &'static str> {
        let tab = self
            .active()
            .ok_or("Open an Elixir file to trace one of its functions")?;
        let line = tab.state.read(cx).cursor_position().line + 1;
        self.trace_at(tab, line)
    }

    /// The function at `path`:`line` (1-based), for the gutter's Trace Calls.
    pub fn trace_at_line(&self, path: &Path, line: u32) -> Result<TraceRequest, &'static str> {
        let tab = self
            .tabs
            .iter()
            .find(|t| t.path == path)
            .ok_or("The file is not open")?;
        self.trace_at(tab, line)
    }

    fn trace_at(&self, tab: &Tab, line: u32) -> Result<TraceRequest, &'static str> {
        use ide_index::DefKind;
        if !tab.lang.is_elixir() {
            return Err("Trace Calls works in Elixir files");
        }
        let parse = tab.parse.as_ref().ok_or("The file is still being parsed")?;
        let parse = parse.borrow();
        let file = &parse.file;
        let syms = file.symbols();
        let src = file.text().as_bytes();
        let l0 = line.saturating_sub(1);
        // The innermost function whose span holds the line.
        let f = syms
            .functions
            .iter()
            .rfind(|f| f.span.start.line <= l0 && l0 <= f.span.end.line)
            .ok_or("Put the cursor in a function to trace its calls")?;
        if matches!(f.kind, DefKind::Defmacro | DefKind::Defmacrop) {
            return Err("Macros run at compile time: trace a function instead");
        }
        if matches!(f.kind, DefKind::Defguard | DefKind::Defguardp) {
            return Err("Guards are inlined where they are used: trace a function instead");
        }
        let name = std::str::from_utf8(src.get(f.name.bytes()).unwrap_or_default())
            .unwrap_or_default()
            .to_owned();
        if name.is_empty() {
            return Err("Put the cursor in a function to trace its calls");
        }
        let head = f.span.start.line + 1;
        let module = ide_debug::locate::module_at_line(src, syms, head)
            .ok_or("The function is not inside a module")?;
        Ok(TraceRequest {
            module,
            function: name,
            arity: (f.arity_min == f.arity_max).then_some(f.arity_max),
            path: tab.path.clone(),
            line: head,
            max_calls: live_ui::DEFAULT_CALLS,
            max_time: live_ui::DEFAULT_TIME,
        })
    }

    /// The trace marks of `path` (sorted by row). The tab repaints only when they changed.
    pub fn set_trace_marks(&mut self, path: &Path, marks: Vec<TraceMark>, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.path == path) else {
            return;
        };
        if tab.gutter.is_none() && marks.is_empty() {
            return;
        }
        let g = Self::ensure_gutter(tab, cx);
        let mut cur = g.traces.borrow_mut();
        if *cur == marks {
            return;
        }
        *cur = marks;
        drop(cur);
        tab.state.update(cx, |_, cx| cx.notify());
    }

    /// A left press in the icon column on a trace mark (with no breakpoint drawn there):
    /// opens the trace's popover. Returns whether the press was taken.
    pub(super) fn trace_gutter_press(
        &mut self,
        row: usize,
        ev: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.active() else {
            return false;
        };
        let Some((_, g)) = &tab.gutter else {
            return false;
        };
        if g.debug.borrow().binary_search_by_key(&row, |m| m.0).is_ok() {
            return false;
        }
        let key = {
            let marks = g.traces.borrow();
            match marks.binary_search_by_key(&row, |m| m.0) {
                Ok(i) => marks[i].2,
                Err(_) => return false,
            }
        };
        let at = tab
            .state
            .read(cx)
            .row_bounds(row)
            .map_or(ev.position, |b| point(ev.position.x, b.bottom()));
        self.live.popover = Some((key, at));
        cx.notify();
        true
    }

    /// The trace popover and the result card, drawn over the editor.
    pub(super) fn live_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let svc = self.live.service.clone()?;
        if let Some((key, at)) = self.live.popover {
            let s = svc.read(cx);
            match s.traces.iter().find(|t| t.key == key) {
                Some(_) => return Some(self.render_trace_popover(&svc, key, at, cx)),
                None => self.live.popover = None,
            }
        }
        let s = svc.read(cx);
        let r = s.result.as_ref()?;
        let tab = self.active()?;
        if tab.path != r.input.path {
            return None;
        }
        let st = tab.state.read(cx);
        // The card hangs under the expression's last line (rope lookups: no copy of the
        // buffer per frame).
        let rope = st.text();
        let end = r.input.range.end.min(rope.len());
        let lt = ide_doc::ropey::LineType::LF;
        let start = rope
            .line_to_byte_idx(rope.byte_to_line_idx(end, lt), lt)
            .max(r.input.range.start);
        let b = st.range_to_bounds(&(start..end))?;
        let at = point(b.left(), b.bottom());
        Some(self.render_card(&svc, at, cx))
    }

    fn render_card(
        &self,
        svc: &Entity<LiveService>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let s = svc.read(cx);
        let Some(r) = s.result.as_ref() else {
            return div().into_any_element();
        };
        let (tone, icon_name, title, timing): (Hsla, IconName, SharedString, Option<String>) =
            match &r.state {
                EvalState::WaitingForVm => (
                    p.info,
                    IconName::LoaderCircle,
                    "Starting the scratch VM…".into(),
                    None,
                ),
                EvalState::Running => (p.info, IconName::LoaderCircle, "Evaluating…".into(), None),
                EvalState::Value(v) => (
                    p.success,
                    IconName::CircleCheck,
                    SharedString::default(),
                    Some(live_ui::duration_text(v.total)),
                ),
                EvalState::Error(e) => (
                    p.danger,
                    IconName::CircleX,
                    live_ui::error_title(e).into(),
                    None,
                ),
                EvalState::Failed(_) => (
                    p.warning,
                    IconName::TriangleAlert,
                    "Not evaluated".into(),
                    None,
                ),
            };
        let target_tip: SharedString = format!(
            "Evaluated in {} ({}). Choose where Evaluate Selection runs: Evaluate: Choose Target…",
            r.target.label(),
            r.target.about()
        )
        .into();
        let target_label: SharedString = if r.target_detail.is_empty() {
            r.target.label().into()
        } else {
            format!("{} · {}", r.target.label(), r.target_detail).into()
        };
        let target_icon = match r.target {
            TargetKind::App => Lucide::CirclePlay,
            TargetKind::Iex => Lucide::SquareTerminal,
            TargetKind::Scratch => Lucide::FlaskConical,
        };
        let chip = div()
            .id("live-target")
            .flex()
            .items_center()
            .gap(space::S1)
            .h(size::ICON_BUTTON_SM)
            .px(space::S1_5)
            .rounded(radius::SM)
            .bg(p.chip)
            .text_caption()
            .text_color(p.text_muted)
            .cursor_pointer()
            .hover(|st| st.text_color(p.text))
            .child(Icon::new(target_icon).size(icon::XS))
            .child(div().max_w(CHIP_TEXT_W).truncate().child(target_label))
            .child(Icon::new(IconName::ChevronDown).size(icon::XS))
            .tooltip(move |window, cx| Tooltip::new(target_tip.clone()).build(window, cx))
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::actions::ChooseEvaluationTarget), cx)
            });
        let svc_close = svc.downgrade();
        let header = div()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S2)
            .py(space::S1)
            .border_b_1()
            .border_color(p.border)
            .child(Icon::new(icon_name).size(icon::SM).text_color(tone))
            .when(!title.is_empty(), |d| {
                d.child(
                    div()
                        .text_small()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tone)
                        .child(title.clone()),
                )
            })
            .child(chip)
            .child(ui::spacer())
            .when_some(timing, |d, t| {
                let tip: SharedString = match &r.state {
                    EvalState::Value(v) => format!(
                        "{} in the VM, {} request to result",
                        live_ui::duration_text(v.run),
                        live_ui::duration_text(v.total)
                    )
                    .into(),
                    _ => SharedString::default(),
                };
                d.child(
                    div()
                        .id("live-timing")
                        .text_caption()
                        .text_color(p.text_muted)
                        .child(t)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                )
            })
            .when(matches!(&r.state, EvalState::Value(v) if v.masked), |d| {
                d.child(ui::badge("masked", None, cx))
            })
            .child(
                ui::icon_button("live-close", IconName::Close, "Close (Esc)", cx)
                    .size(size::ICON_BUTTON_SM)
                    .on_click(move |_, _, cx| {
                        svc_close.update(cx, |s, cx| s.dismiss(cx)).ok();
                    }),
            );
        let body: AnyElement = match &r.state {
            EvalState::Value(v) => {
                let n = v.view.rows().len();
                let h = size::ROW * (n.clamp(1, CARD_ROWS) as f32);
                div()
                    .p(space::S1)
                    .child(
                        uniform_list("live-rows", n, cx.processor(Self::render_value_rows))
                            .h(h)
                            .w_full()
                            .track_scroll(&self.live.rows),
                    )
                    .into_any_element()
            }
            EvalState::Error(e) => {
                let mut msg = e.message.trim().to_owned();
                if let (Some(l), Some(c)) = (e.line, e.column) {
                    msg.push_str(&format!("\n(line {l}, column {c} of the expression)"));
                }
                div()
                    .px(space::S2)
                    .py(space::S1_5)
                    .max_h(size::ROW * 10.)
                    .overflow_hidden()
                    .font_family(mono.clone())
                    .text_small()
                    .text_color(p.text)
                    .whitespace_normal()
                    .child(msg)
                    .into_any_element()
            }
            EvalState::Failed(why) => div()
                .px(space::S2)
                .py(space::S1_5)
                .text_small()
                .text_color(p.text)
                .child(why.clone())
                .into_any_element(),
            EvalState::Running | EvalState::WaitingForVm => div()
                .px(space::S2)
                .py(space::S1_5)
                .font_family(mono.clone())
                .text_small()
                .text_color(p.text_muted)
                .truncate()
                .child(one_line(&r.input.source))
                .into_any_element(),
        };
        let svc_out = svc.downgrade();
        let card = div()
            .id("live-card")
            .mt(space::S0_5)
            .w(CARD_W)
            .flex()
            .flex_col()
            .rounded(radius::LG)
            .border_1()
            .border_color(match &r.state {
                EvalState::Error(_) => p.danger,
                _ => p.border,
            })
            .bg(p.raised)
            .shadow_lg()
            .text_ui()
            .text_color(p.text)
            .overflow_hidden()
            .on_mouse_down_out(move |_, _, cx| {
                svc_out.update(cx, |s, cx| s.dismiss(cx)).ok();
            })
            .child(header)
            .child(body);
        deferred(anchored().position(at).child(card)).into_any_element()
    }

    fn render_value_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(svc) = self.live.service.clone() else {
            return Vec::new();
        };
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let s = svc.read(cx);
        let Some(r) = s.result.as_ref() else {
            return Vec::new();
        };
        let EvalState::Value(v) = &r.state else {
            return Vec::new();
        };
        let view = &v.view;
        let mut out = Vec::with_capacity(range.len());
        let mut label = String::new();
        let mut value = String::new();
        for i in range {
            let Some(row) = view.rows().get(i).copied() else {
                break;
            };
            label.clear();
            value.clear();
            view.write_label(i, &mut label);
            view.write_value(i, &mut value);
            let loading = r.fetching == Some(i);
            let err = r
                .part_error
                .as_ref()
                .filter(|(j, _)| *j == i)
                .map(|(_, e)| e.clone());
            let value_color = match row.kind {
                RowKind::Value => {
                    let first = value.as_bytes().first().copied().unwrap_or(b' ');
                    match first {
                        b'"' => p.success,
                        b':' => p.link,
                        b'0'..=b'9' | b'-' => p.info,
                        _ => p.text,
                    }
                }
                _ => p.text_muted,
            };
            let (w1, w2) = (svc.downgrade(), svc.downgrade());
            let expandable = row.expandable;
            let full: SharedString = value.clone().into();
            out.push(
                div()
                    .id(("live-row", i))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .pl(space::S1)
                    .pr(space::S2)
                    .rounded(radius::SM)
                    .font_family(mono.clone())
                    .text_small()
                    .whitespace_nowrap()
                    .hover(|st| st.bg(p.hover))
                    .when(row.depth > 0, |d| {
                        d.child(div().flex_none().w(INDENT * row.depth as f32))
                    })
                    .child(div().w(CHEVRON_W).flex_none().when(expandable, |d| {
                        d.child(
                            Icon::new(if row.expanded {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(p.text_muted),
                        )
                    }))
                    .when(!label.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(p.text_muted)
                                .child(SharedString::from(label.clone())),
                        )
                    })
                    .child(
                        div()
                            .id(("live-row-value", i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(value_color)
                            .child(full.clone())
                            .tooltip(move |window, cx| {
                                Tooltip::new(full.clone()).build(window, cx)
                            }),
                    )
                    .when(row.fetchable, |d| {
                        d.child(
                            div()
                                .id(("live-row-load", i))
                                .flex_none()
                                .px(space::S1)
                                .font_family(cx.theme().font_family.clone())
                                .text_color(p.link)
                                .cursor_pointer()
                                .child(if loading { "loading…" } else { "load" })
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    w1.update(cx, |s, cx| s.fetch(i, cx)).ok();
                                }),
                        )
                    })
                    .when_some(err, |d, e| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(cx.theme().font_family.clone())
                                .text_color(p.danger)
                                .child(e),
                        )
                    })
                    .when(expandable, |d| {
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            w2.update(cx, |s, cx| s.toggle(i, cx)).ok();
                        })
                    })
                    .into_any_element(),
            );
        }
        out
    }

    fn render_trace_popover(
        &self,
        svc: &Entity<LiveService>,
        key: u64,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let s = svc.read(cx);
        let Some(t) = s.traces.iter().find(|t| t.key == key) else {
            return div().into_any_element();
        };
        let live = t.live();
        let title: SharedString = if live {
            format!("Tracing {}", t.req.short_label()).into()
        } else {
            format!("Traced {}", t.req.short_label()).into()
        };
        let timing: Option<SharedString> = t.timing().map(|(p50, max)| {
            let raised = t.raised();
            let mut s = format!(
                "median {} · slowest {}",
                live_ui::duration_text(p50),
                live_ui::duration_text(max)
            );
            if raised > 0 {
                s.push_str(&format!(" · {raised} raised"));
            }
            s.into()
        });
        let calls: Vec<AnyElement> = t
            .log
            .entries
            .iter()
            .rev()
            .take(POP_CALLS)
            .map(|e| {
                let (res, color): (SharedString, Hsla) = match &e.result {
                    CallResult::Returned(v) => (one_line(v).into(), p.text),
                    CallResult::Raised { kind, class, .. } => (
                        kind.as_deref()
                            .map(|k| k.strip_prefix("Elixir.").unwrap_or(k).to_owned())
                            .unwrap_or_else(|| class.clone())
                            .into(),
                        p.danger,
                    ),
                    CallResult::Pending => ("…".into(), p.text_muted),
                    CallResult::Untraced => ("(tail call)".into(), p.text_muted),
                };
                div()
                    .h(size::ROW)
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .text_small()
                    .child(
                        div()
                            .flex_none()
                            .w(SEQ_W)
                            .text_color(p.text_subtle)
                            .child(format!("#{}", e.seq)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.text_muted)
                            .child(one_line(&e.args)),
                    )
                    .child(div().flex_none().text_color(p.text_subtle).child("→"))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(color)
                            .child(res),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(e.duration.map(live_ui::duration_text).unwrap_or_default()),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = calls.is_empty();
        let (stop, close) = (svc.downgrade(), cx.entity().downgrade());
        let card = div()
            .id("trace-popover")
            .mt(space::S1)
            .w(POP_W)
            .flex()
            .flex_col()
            .gap(space::S1_5)
            .p(space::S3)
            .rounded(radius::LG)
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .shadow_lg()
            .text_ui()
            .text_color(p.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.live.popover = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        Icon::new(Lucide::Activity)
                            .size(icon::SM)
                            .text_color(if live { p.accent } else { p.text_muted }),
                    )
                    .child(div().text_title().truncate().child(title)),
            )
            .child(
                div()
                    .text_small()
                    .text_color(match t.state {
                        TraceUiState::Failed(_) => p.danger,
                        _ => p.text_muted,
                    })
                    .child(t.status()),
            )
            .children(timing.map(|t| div().text_small().text_color(p.text_muted).child(t)))
            .when(empty && live, |d| {
                d.child(
                    div()
                        .text_small()
                        .text_color(p.text_muted)
                        .child("Waiting for the first call…"),
                )
            })
            .when(!empty, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .pt(space::S1)
                        .border_t_1()
                        .border_color(p.border)
                        .children(calls),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(space::S2)
                    .pt(space::S1)
                    .when(live, |d| {
                        d.child(
                            Button::new("trace-pop-stop")
                                .label("Stop")
                                .ghost()
                                .small()
                                .on_click(move |_, _, cx| {
                                    stop.update(cx, |s, cx| s.stop(key, cx)).ok();
                                }),
                        )
                    })
                    .child(
                        Button::new("trace-pop-calls")
                            .label("Show Calls")
                            .primary()
                            .small()
                            .on_click(move |_, window, cx| {
                                close
                                    .update(cx, |this, cx| {
                                        this.live.popover = None;
                                        cx.notify();
                                    })
                                    .ok();
                                window.dispatch_action(Box::new(crate::actions::ShowCalls), cx);
                            }),
                    ),
            );
        deferred(anchored().position(at).child(card)).into_any_element()
    }

    /// Selects `range` in `path`'s editor (the demo driver).
    pub fn select_range(&mut self, path: &Path, range: Range<usize>, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.iter().find(|t| t.path == path) {
            tab.state
                .update(cx, |s, cx| s.set_selected_range(range, cx));
        }
    }

    /// Opens trace `key`'s popover at `row` of the active editor (the demo driver).
    pub fn open_trace_popover(&mut self, key: u64, row: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.active() else { return };
        let Some(b) = tab.state.read(cx).row_bounds(row) else {
            return;
        };
        let x = b.left() + tab.state.read(cx).line_number_width();
        self.live.popover = Some((key, point(x, b.bottom())));
        cx.notify();
    }

    /// The breakpoint editor's "Trace Calls" (the function at its line).
    pub(super) fn trace_from_gutter(&mut self, path: PathBuf, line: u32, cx: &mut Context<Self>) {
        cx.emit(super::EditorsEvent::TraceCalls(path, line));
    }
}

/// `r` without leading and trailing whitespace (an empty range when it is all blank).
fn trim_range(text: &str, r: Range<usize>) -> Range<usize> {
    let s = &text[r.clone()];
    let lead = s.len() - s.trim_start().len();
    let trail = s.len() - s.trim_end().len();
    if lead == s.len() {
        return r.start..r.start;
    }
    r.start + lead..r.end - trail
}

/// The buffer range a syntax error points at: from the parser's line and column (1-based,
/// in the expression) to the end of that line; the whole expression when it gave none.
fn error_range(input: &EvalInput, line: Option<u32>, column: Option<u32>) -> Range<usize> {
    let (Some(l), Some(c)) = (line, column) else {
        return input.range.clone();
    };
    let src = &input.source;
    let mut start = 0;
    for _ in 1..l {
        match src[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return input.range.clone(),
        }
    }
    let line_end = src[start..].find('\n').map_or(src.len(), |i| start + i);
    let col = (c.saturating_sub(1) as usize).min(line_end - start);
    let mut from = start + col;
    while !src.is_char_boundary(from) {
        from -= 1;
    }
    // At the end of the line (an unexpected end): the line's last character.
    if from == line_end && from > start {
        from = src[..from].char_indices().last().map_or(start, |(i, _)| i);
    }
    input.range.start + from..input.range.start + line_end.max(from + 1).min(src.len())
}

/// A preview on one line (newlines and runs of spaces collapsed).
fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(200));
    let mut space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(ch);
        if out.len() > 400 {
            out.push('…');
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn input(src: &str, start: usize) -> EvalInput {
        EvalInput {
            source: src.to_owned(),
            path: PathBuf::from("/p/lib/a.ex"),
            range: start..start + src.len(),
            module: None,
            line: 3,
            text: None,
        }
    }

    #[test]
    fn trims_the_expression() {
        let t = "  foo(1)  \n";
        assert_eq!(&t[trim_range(t, 0..10)], "foo(1)");
        assert!(trim_range(t, 0..2).is_empty());
    }

    #[test]
    fn a_syntax_error_points_into_the_expression() {
        let i = input("foo(1,\n  bar(", 100);
        // Line 2, column 3: `bar(` to the end of the line.
        assert_eq!(error_range(&i, Some(2), Some(3)), 109..113);
        // At the end: the last character.
        assert_eq!(error_range(&i, Some(2), Some(7)), 112..113);
        // No position: the whole expression.
        assert_eq!(error_range(&i, None, None), 100..113);
        assert_eq!(error_range(&i, Some(9), Some(1)), 100..113);
    }

    #[test]
    fn previews_fit_one_line() {
        assert_eq!(one_line("%{\n  a: 1,\n  b: 2\n}"), "%{ a: 1, b: 2 }");
    }

    #[test]
    fn a_trace_label_names_the_function() {
        let r = TraceRequest {
            module: "Elixir.ShopWeb.ProductController".into(),
            function: "index".into(),
            arity: Some(2),
            path: PathBuf::new(),
            line: 1,
            max_calls: 50,
            max_time: std::time::Duration::from_secs(30),
        };
        assert_eq!(r.label(), "ShopWeb.ProductController.index/2");
    }
}
