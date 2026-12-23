//! The debugger in the editor (DBG-10; ADRs 0552, 0554): breakpoint and execution marks in
//! the gutter's icon column, the execution line's background, the breakpoint tooltip on
//! hover, the right-click breakpoint editor (its condition, log message and hit count are
//! DBG-05's), and inline values at line ends.
//!
//! The workspace computes the marks from the debug snapshot (`debug_ui::gutter`) and hands
//! each open file its rows; this module only stores them in the tab's gutter provider
//! (`lsp_sync::DiagGutter`, the one icon column) and repaints when they changed. A click in
//! the line numbers or the icon column (not on a test marker) toggles a breakpoint: the
//! module comes from the tab's own parse (`ide_debug::locate`), so nothing waits.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{GutterColumn, Input, InputEvent, InputHitArea, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_debug::features::{Feature, Features};
use ide_debug::model::EvalGate;
use ide_debug::wire::{HitMode, ProcId};

use super::{Editors, EditorsEvent};
use crate::debug_ui::console::{BpEditing, HIT_MODES, options_from};
use crate::debug_ui::gutter::Mark;
use crate::debug_ui::inline::InlineValues;
use crate::design::{self, TypeScale as _, radius, size, space};

/// Width of the breakpoint editor popover.
const POPOVER_W: Pixels = px(340.);

/// One debugger mark of a tab: row, mark, tooltip.
pub type DebugMark = (usize, Mark, SharedString);

/// Where inline values go: the file, the 1-based line the frame is stopped at, its
/// variables (name, preview), and its pipeline stages' values (1-based line, preview).
pub type InlineAt<'a> = (&'a Path, u32, &'a [(String, String)], &'a [(u32, String)]);

/// The editor's debugger state.
#[derive(Default)]
pub struct EditorDebug {
    /// What the attached engine can do (the breakpoint editor's fields).
    pub features: Features,
    /// The gutter row under the mouse with a mark: (path, row, where to show the tooltip).
    hover: Option<(PathBuf, usize, Point<Pixels>)>,
    /// The open breakpoint editor.
    pub(super) popover: Option<Popover>,
    /// Inline-value providers by file.
    inline: Vec<(PathBuf, Rc<InlineValues>)>,
    /// Every breakpoint's options and latest error, for the editor's fields (DBG-05).
    editing: Vec<BpEditing>,
    /// Whether conditions and log messages can run (the folder's trust; ADR 0573).
    evaluation: Option<EvalGate>,
    /// The process selected in the Debug view, for "Stop In: This Process" (DBG-07).
    pub(super) process: Option<(ProcId, SharedString)>,
    /// Labels of the paused processes, for a scope's pid.
    labels: Vec<(ProcId, String)>,
}

impl EditorDebug {
    /// A paused process's label, else its pid.
    pub(super) fn process_label(&self, p: ProcId) -> SharedString {
        match self.labels.iter().find(|(q, _)| *q == p) {
            Some((_, l)) => l.clone().into(),
            None => crate::debug_ui::present::pid_text(p.id, p.serial).into(),
        }
    }
}

pub(super) struct Popover {
    path: PathBuf,
    /// 1-based line.
    line: u32,
    at: Point<Pixels>,
    mark: Option<Mark>,
    tip: Option<SharedString>,
    /// The fields (DBG-05).
    condition: Entity<InputState>,
    log: Entity<InputState>,
    hits: Entity<InputState>,
    mode: HitMode,
    /// The engine's latest error with these options.
    error: Option<SharedString>,
    /// Why the typed options cannot be applied (a hit count that is not a number).
    invalid: Option<&'static str>,
    /// "Stop In" (DBG-07).
    pub(super) scope: super::debug_scope::ScopeFields,
    _subs: Vec<Subscription>,
}

impl Editors {
    /// The debugger marks of `path` (sorted by row). The tab repaints only when they
    /// changed.
    pub fn set_debug_marks(&mut self, path: &Path, marks: Vec<DebugMark>, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.path == path) else {
            return;
        };
        if tab.gutter.is_none() && marks.is_empty() {
            return;
        }
        let g = Self::ensure_gutter(tab, cx);
        let mut cur = g.debug.borrow_mut();
        if *cur == marks {
            return;
        }
        *cur = marks;
        drop(cur);
        tab.state.update(cx, |_, cx| cx.notify());
    }

    /// Every edit of tab `ix` (the typing path; ADR 0984): breakpoints follow their code
    /// when lines are added or removed above them. An edit that stays on one row (typing)
    /// returns after one comparison; a tab without breakpoints after one more. The marks
    /// move here at once, and the session hears of it (`EditorsEvent::BreakpointLines`).
    pub(super) fn debug_follow_edits(
        &mut self,
        ix: usize,
        edits: &[(
            gpui_kit::component::input::InputEdit,
            gpui_kit::component::input::Rope,
        )],
        cx: &mut Context<Self>,
    ) {
        if edits.iter().all(|(e, _)| {
            e.start_position.row == e.old_end_position.row
                && e.start_position.row == e.new_end_position.row
        }) {
            return;
        }
        let Some((_, g)) = self.tabs.get(ix).and_then(|t| t.gutter.as_ref()) else {
            return;
        };
        if !g.debug.borrow().iter().any(|(_, m, _)| m.is_breakpoint()) {
            return;
        }
        let lines: Vec<ide_debug::lines::LineEdit> = edits
            .iter()
            .map(|(e, after)| line_edit(e, after))
            .filter(|l| l.moves_lines())
            .collect();
        if lines.is_empty() {
            return;
        }
        {
            let mut marks = g.debug.borrow_mut();
            // Breakpoints and where moved ones stop follow the code; a paused process's
            // line is the VM's and stays until the session says otherwise.
            for (row, m, _) in marks.iter_mut() {
                if m.is_breakpoint() || *m == Mark::MovedHere {
                    let mut r = *row as u32;
                    for l in &lines {
                        r = ide_debug::lines::shift(r, l);
                    }
                    *row = r as usize;
                }
            }
            marks.sort_by_key(|(row, ..)| *row);
            marks.dedup_by_key(|(row, ..)| *row);
        }
        let path = self.tabs[ix].path.clone();
        self.tabs[ix].state.update(cx, |_, cx| cx.notify());
        cx.emit(EditorsEvent::BreakpointLines(path, lines));
    }

    /// Paths of the open tabs.
    pub fn open_paths(&self) -> Vec<PathBuf> {
        self.tabs.iter().map(|t| t.path.clone()).collect()
    }

    /// The engine's features, for the breakpoint editor.
    pub fn set_debug_features(&mut self, f: Features) {
        self.debug.features = f;
    }

    /// Every breakpoint's options and the evaluation gate, for the breakpoint editor
    /// (DBG-05).
    pub fn set_debug_editing(&mut self, editing: Vec<BpEditing>, gate: EvalGate) {
        self.debug.editing = editing;
        self.debug.evaluation = Some(gate);
    }

    /// The process selected in the Debug view and the paused processes' labels, for the
    /// breakpoint editor's scope (DBG-07).
    pub fn set_debug_process(
        &mut self,
        selected: Option<(ProcId, SharedString)>,
        labels: &[(ProcId, String)],
    ) {
        self.debug.process = selected;
        if self.debug.labels != labels {
            self.debug.labels = labels.to_vec();
        }
    }

    /// Inline values for `path`: the variables (name, preview) of a frame stopped at
    /// `line` (1-based); `None` clears every file's.
    pub fn set_inline_values(&mut self, at: Option<InlineAt<'_>>, cx: &mut Context<Self>) {
        // Clear the others.
        let keep = at.map(|(p, _, _, _)| p.to_path_buf());
        let stale: Vec<PathBuf> = self
            .debug
            .inline
            .iter()
            .filter(|(p, iv)| Some(p) != keep.as_ref() && !iv.hints.borrow().is_empty())
            .map(|(p, _)| p.clone())
            .collect();
        for p in stale {
            self.apply_inline(&p, Vec::new(), cx);
        }
        let Some((path, line, vars, stages)) = at else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return;
        };
        let text = tab.state.read(cx).value().to_string();
        let hints = crate::debug_ui::inline::hints(&text, line, vars, stages);
        self.apply_inline(path, hints, cx);
    }

    fn apply_inline(&mut self, path: &Path, hints: Vec<(u32, String)>, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            self.debug.inline.retain(|(p, _)| p != path);
            return;
        };
        let iv = match self.debug.inline.iter().find(|(p, _)| p == path) {
            Some((_, iv)) => iv.clone(),
            None => {
                if hints.is_empty() {
                    return;
                }
                let iv = Rc::new(InlineValues::default());
                let provider = iv.clone();
                tab.state.update(cx, |s, _| {
                    s.lsp_mut().inlay_hint_provider = Some(provider);
                });
                self.debug.inline.push((path.to_path_buf(), iv.clone()));
                iv
            }
        };
        if *iv.hints.borrow() == hints {
            return;
        }
        *iv.hints.borrow_mut() = hints;
        // The editor fetches hints after an edit; ask now.
        tab.state.update(cx, |s, cx| s.refresh(cx));
    }

    /// The active tab's cursor line as a breakpoint target: (file, 1-based line, module).
    pub fn breakpoint_at_cursor(&self, cx: &App) -> Option<(PathBuf, u32, Option<String>)> {
        let tab = self.active()?;
        let line = tab.state.read(cx).cursor_position().line + 1;
        Some((tab.path.clone(), line, self.module_at(tab, line)))
    }

    fn module_at(&self, tab: &super::Tab, line: u32) -> Option<String> {
        if !tab.lang.is_elixir() {
            return None;
        }
        let parse = tab.parse.as_ref()?;
        let parse = parse.borrow();
        let file = &parse.file;
        ide_debug::locate::module_at_line(file.text().as_bytes(), file.symbols(), line)
    }

    /// A left press on the gutter's line numbers or icon column: toggles the row's
    /// breakpoint. Returns whether the press was taken.
    pub(super) fn debug_gutter_press(
        &mut self,
        row: usize,
        column: Option<GutterColumn>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !matches!(
            column,
            Some(GutterColumn::Icons | GutterColumn::LineNumbers)
        ) {
            return false;
        }
        let Some(tab) = self.active() else {
            return false;
        };
        if !tab.lang.is_elixir() {
            return false;
        }
        let line = row as u32 + 1;
        let module = self.module_at(tab, line);
        let path = tab.path.clone();
        self.debug.popover = None;
        cx.emit(EditorsEvent::Breakpoint(path, line, module));
        true
    }

    /// A right press in the gutter opens the breakpoint editor for the row.
    pub(super) fn debug_gutter_menu(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.active() else {
            return false;
        };
        if !tab.lang.is_elixir() {
            return false;
        }
        let Some(hit) = tab.state.read(cx).hit_test(ev.position) else {
            return false;
        };
        let (InputHitArea::Gutter { .. }, Some(row)) = (hit.area, hit.row) else {
            return false;
        };
        let (mark, tip) = self.mark_at(tab, row);
        let path = tab.path.clone();
        let line = row as u32 + 1;
        let cur = self
            .debug
            .editing
            .iter()
            .find(|b| b.path == path && b.line == line)
            .cloned()
            .unwrap_or_default();
        let field = |text: Option<&str>, ph: &str, window: &mut Window, cx: &mut Context<Self>| {
            let text = text.unwrap_or_default().to_owned();
            let ph = ph.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(ph)
                    .default_value(text)
            })
        };
        let condition = field(
            cur.options.condition.as_deref(),
            "user.id == 42",
            window,
            cx,
        );
        let log = field(
            cur.options.log_message.as_deref(),
            "id=#{id} params=#{inspect(params)}",
            window,
            cx,
        );
        let n = cur.options.hit_count.map(|h| h.n.to_string());
        let hits = field(n.as_deref(), "3", window, cx);
        // Enter in a field applies the options and closes the editor; typing clears the
        // "not a number" note.
        let (scope, scope_subs) = self.scope_fields(&cur.scope, window, cx);
        let subs = [&condition, &log, &hits]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::PressEnter { .. } => this.apply_breakpoint_editor(cx),
                    InputEvent::Change => {
                        if let Some(p) = this.debug.popover.as_mut()
                            && p.invalid.take().is_some()
                        {
                            cx.notify();
                        }
                    }
                    _ => {}
                })
            })
            .chain(scope_subs)
            .collect();
        condition.update(cx, |i, cx| i.focus(window, cx));
        self.debug.popover = Some(Popover {
            path,
            line,
            at: ev.position,
            mark,
            tip,
            condition,
            log,
            hits,
            mode: cur.options.hit_count.map_or(HitMode::AtLeast, |h| h.mode),
            error: cur.error,
            invalid: None,
            scope,
            _subs: subs,
        });
        self.debug.hover = None;
        cx.notify();
        true
    }

    /// The breakpoint editor's Done (or Enter in a field): its options and scope go to the
    /// breakpoint, which is set when the line has none (DBG-05, DBG-07).
    pub(super) fn apply_breakpoint_editor(&mut self, cx: &mut Context<Self>) {
        let Some(pop) = self.debug.popover.as_mut() else {
            return;
        };
        let f = self.debug.features;
        let code = self.debug.evaluation != Some(EvalGate::Untrusted);
        let get = |e: &Entity<InputState>, ok: bool| {
            if ok {
                e.read(cx).value().to_string()
            } else {
                String::new()
            }
        };
        let condition = get(&pop.condition, f.has(Feature::Conditions) && code);
        let log = get(&pop.log, f.has(Feature::LogPoints) && code);
        let hits = get(&pop.hits, f.has(Feature::HitCounts));
        let options = match options_from(&condition, &log, &hits, pop.mode) {
            Ok(o) => o,
            Err(why) => {
                pop.invalid = Some(why);
                cx.notify();
                return;
            }
        };
        let scope = match pop.scope.scope(cx) {
            Ok(s) => s,
            Err(why) => {
                pop.scope.invalid = Some(why.into());
                cx.notify();
                return;
            }
        };
        let (path, line) = (pop.path.clone(), pop.line);
        let has_bp = pop.mark.is_some_and(Mark::is_breakpoint);
        let (before, before_scope) = self
            .debug
            .editing
            .iter()
            .find(|b| b.path == path && b.line == line)
            .map(|b| (b.options.clone(), b.scope.clone()))
            .unwrap_or_default();
        self.debug.popover = None;
        cx.notify();
        let unscoped = scope == ide_debug::wire::Scope::Any;
        if (has_bp && options == before && scope == before_scope)
            || (!has_bp && options.is_empty() && unscoped)
        {
            return;
        }
        let module = self
            .tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| self.module_at(t, line));
        cx.emit(EditorsEvent::BreakpointOptions(
            path, line, module, options, scope,
        ));
    }

    fn mark_at(&self, tab: &super::Tab, row: usize) -> (Option<Mark>, Option<SharedString>) {
        let Some((_, g)) = &tab.gutter else {
            return (None, None);
        };
        let marks = g.debug.borrow();
        match marks.binary_search_by_key(&row, |m| m.0) {
            Ok(i) => (Some(marks[i].1), Some(marks[i].2.clone())),
            Err(_) => (None, None),
        }
    }

    /// The mouse moved over the editor: the tooltip of a gutter mark under it.
    pub(super) fn debug_hover(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let next = self.active().and_then(|tab| {
            let (_, g) = tab.gutter.as_ref()?;
            if g.debug.borrow().is_empty() {
                return None;
            }
            let hit = tab.state.read(cx).hit_test(ev.position)?;
            let InputHitArea::Gutter {
                column: Some(GutterColumn::Icons | GutterColumn::LineNumbers),
                ..
            } = hit.area
            else {
                return None;
            };
            let row = hit.row?;
            let (m, _) = self.mark_at(tab, row);
            m?;
            let at = tab
                .state
                .read(cx)
                .row_bounds(row)
                .map_or(ev.position, |b| point(ev.position.x, b.bottom()));
            Some((tab.path.clone(), row, at))
        });
        let same = match (&self.debug.hover, &next) {
            (Some(a), Some(b)) => a.0 == b.0 && a.1 == b.1,
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.debug.hover = next;
            cx.notify();
        }
    }

    /// The hover tooltip and the breakpoint editor, drawn over the editor.
    pub(super) fn debug_overlay(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(pop) = &self.debug.popover {
            return Some(self.render_popover(pop, cx));
        }
        let (path, row, at) = self.debug.hover.clone()?;
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        let (_, tip) = self.mark_at(tab, row);
        let tip = tip?;
        let p = design::colors(cx);
        Some(
            deferred(
                anchored().position(at).child(
                    div()
                        .mt(space::S1)
                        .max_w(POPOVER_W)
                        .px(space::S2)
                        .py(space::S1)
                        .rounded(radius::MD)
                        .border_1()
                        .border_color(p.border)
                        .bg(p.raised)
                        .shadow_lg()
                        .text_small()
                        .text_color(p.text)
                        .child(tip),
                ),
            )
            .into_any_element(),
        )
    }

    fn render_popover(&self, pop: &Popover, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let p = *design::colors(cx);
        let f = self.debug.features;
        let has_bp = pop.mark.is_some_and(Mark::is_breakpoint);
        let code = self.debug.evaluation != Some(EvalGate::Untrusted);
        // A field the engine (or the folder's trust) does not allow is drawn disabled, with
        // a tooltip saying why (ADR 0550).
        let field = |id: &'static str,
                     label: &'static str,
                     input: &Entity<InputState>,
                     why: Option<&'static str>,
                     extra: Option<AnyElement>| {
            let row = div()
                .flex()
                .items_center()
                .gap(space::S1)
                .children(extra)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).small().disabled(why.is_some())),
                );
            div()
                .id(id)
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .child(div().text_label().text_color(p.text_muted).child(label))
                .child(row)
                .when_some(why, |d, why| {
                    d.tooltip(move |window, cx| Tooltip::new(why).build(window, cx))
                })
        };
        let engine = "Not supported by the attached debug engine yet";
        let untrusted = "Runs code from this folder: trust the folder to use it";
        let why_code = |feat: Feature| -> Option<&'static str> {
            if !f.has(feat) {
                Some(engine)
            } else if !code {
                Some(untrusted)
            } else {
                None
            }
        };
        let mut modes = div().flex().flex_none().items_center().gap(space::S0_5);
        for (i, (mode, label)) in HIT_MODES.into_iter().enumerate() {
            let on = pop.mode == mode;
            modes = modes.child(
                div()
                    .id(("bp-hit-mode", i))
                    .h(size::ROW)
                    .px(space::S1_5)
                    .flex()
                    .items_center()
                    .rounded(radius::SM)
                    .text_small()
                    .cursor_pointer()
                    .when(on, |d| d.bg(p.selected).text_color(p.text))
                    .when(!on, |d| {
                        d.text_color(p.text_muted).hover(|st| st.bg(p.hover))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(pop) = this.debug.popover.as_mut() {
                            pop.mode = mode;
                            cx.notify();
                        }
                    })),
            );
        }
        let (path, line) = (pop.path.clone(), pop.line);
        // Trace Calls on the function this line is in (C-20).
        let traceable = self.trace_at_line(&path, line).is_ok();
        let trace_path = path.clone();
        let title: SharedString = if has_bp {
            format!("Breakpoint at Line {line}").into()
        } else {
            format!("Line {line}").into()
        };
        let card = div()
            .id("bp-editor")
            .w(POPOVER_W)
            .flex()
            .flex_col()
            .gap(space::S2)
            .p(space::S3)
            .rounded(radius::LG)
            .border_1()
            .border_color(p.border)
            .bg(p.raised)
            .shadow_lg()
            .text_ui()
            .text_color(p.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.debug.popover = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        Icon::empty()
                            .path(crate::debug_ui::gutter::icons::BREAKPOINT)
                            .size(crate::design::icon::SM)
                            .text_color(if has_bp { p.danger } else { p.text_subtle }),
                    )
                    .child(div().text_title().child(title)),
            )
            .children(
                pop.tip
                    .clone()
                    .map(|t| div().text_small().text_color(p.text_muted).child(t)),
            )
            .child(field(
                "bp-condition",
                "Condition: pause only when this is true",
                &pop.condition,
                why_code(Feature::Conditions),
                None,
            ))
            .child(field(
                "bp-log",
                "Log Message: log it and keep running (#{expr} interpolates)",
                &pop.log,
                why_code(Feature::LogPoints),
                None,
            ))
            .child(field(
                "bp-hits",
                "Hit Count: counted after the condition",
                &pop.hits,
                (!f.has(Feature::HitCounts)).then_some(engine),
                Some(modes.into_any_element()),
            ))
            .children(self.render_scope(&pop.scope, cx))
            .children(pop.error.clone().map(|e| {
                div()
                    .flex()
                    .items_start()
                    .gap(space::S1_5)
                    .text_small()
                    .text_color(p.danger)
                    .child(Icon::new(IconName::TriangleAlert).size(crate::design::icon::XS))
                    .child(div().flex_1().min_w_0().child(e))
            }))
            .children(
                pop.invalid
                    .map(|e| div().text_small().text_color(p.danger).child(e)),
            )
            .when(
                !(f.has(Feature::Conditions)
                    || f.has(Feature::LogPoints)
                    || f.has(Feature::HitCounts)),
                |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .text_small()
                            .text_color(p.text_muted)
                            .child(Icon::new(IconName::Info).size(crate::design::icon::XS))
                            .child(
                                "The attached debug engine stops on every hit. Conditions, \
                                 log messages and hit counts need a newer one.",
                            ),
                    )
                },
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(space::S2)
                    .pt(space::S1)
                    .when(traceable, |d| {
                        d.child(
                            Button::new("bp-editor-trace")
                                .label("Trace Calls")
                                .icon(Lucide::Activity)
                                .ghost()
                                .small()
                                .tooltip("Record this function's next calls (arguments, results, timing)")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.debug.popover = None;
                                    this.trace_from_gutter(trace_path.clone(), line, cx);
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1())
                    })
                    .child(
                        Button::new("bp-editor-toggle")
                            .label(if has_bp { "Remove" } else { "Add Breakpoint" })
                            .when(has_bp, |b| b.ghost())
                            .when(!has_bp, |b| b.primary())
                            .small()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.debug.popover = None;
                                let module = this
                                    .tabs
                                    .iter()
                                    .find(|t| t.path == path)
                                    .and_then(|t| this.module_at(t, line));
                                cx.emit(EditorsEvent::Breakpoint(path.clone(), line, module));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("bp-editor-done")
                            .label("Done")
                            .when(has_bp, |b| b.primary())
                            .when(!has_bp, |b| b.ghost())
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.apply_breakpoint_editor(cx);
                            })),
                    ),
            );
        deferred(anchored().position(pop.at).child(card)).into_any_element()
    }
}

/// The rows an editor edit spans, and whether it starts in front of its row's code (at
/// column 0 or inside the indentation), which decides if new lines push that row down.
fn line_edit(
    e: &gpui_kit::component::input::InputEdit,
    after: &gpui_kit::component::input::Rope,
) -> ide_debug::lines::LineEdit {
    let start = e.start_position.row;
    let col = e.start_position.column;
    // Only an insertion of rows needs the text (Enter, a paste): the indent before it.
    let before_code = col == 0
        || (e.new_end_position.row > start && {
            let lt = ide_doc::ropey::LineType::LF;
            let from = e.start_byte.saturating_sub(col);
            from <= e.start_byte
                && e.start_byte <= after.len()
                && after.line_to_byte_idx(start, lt) == from
                && after
                    .slice(from..e.start_byte)
                    .chars()
                    .all(|c| c == ' ' || c == '\t')
        });
    ide_debug::lines::LineEdit {
        start: start as u32,
        before_code,
        old_end: e.old_end_position.row as u32,
        new_end: e.new_end_position.row as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::line_edit;
    use gpui_kit::component::input::{InputEdit, Point, Rope};

    /// Inserts `with` at (row, col) of `text` and returns the edit as the editor reports it.
    fn insert(text: &str, row: usize, col: usize, with: &str) -> ide_debug::lines::LineEdit {
        let mut rope = Rope::from(text);
        let lt = ide_doc::ropey::LineType::LF;
        let at = rope.line_to_byte_idx(row, lt) + col;
        rope.insert(at, with);
        let rows = with.matches('\n').count();
        let last = with.rsplit('\n').next().unwrap_or("").len();
        let end = if rows == 0 {
            Point::new(row, col + with.len())
        } else {
            Point::new(row + rows, last)
        };
        let e = InputEdit {
            start_byte: at,
            old_end_byte: at,
            new_end_byte: at + with.len(),
            start_position: Point::new(row, col),
            old_end_position: Point::new(row, col),
            new_end_position: end,
        };
        line_edit(&e, &rope)
    }

    #[test]
    fn enter_in_front_of_the_code_moves_the_line_and_after_it_does_not() {
        let text = "defmodule A do\n  def f do\n    x = 1\n  end\nend\n";
        // Enter in the indentation of row 2 (`    x = 1`): the code moves to row 3.
        let e = insert(text, 2, 4, "\n    ");
        assert!(e.before_code && e.moves_lines());
        assert_eq!(ide_debug::lines::shift_line(3, &[e]), 4);
        // Enter at column 0 of row 2.
        let e = insert(text, 2, 0, "\n");
        assert_eq!(ide_debug::lines::shift_line(3, &[e]), 4);
        // Enter at the end of row 2: the line stays, rows below move.
        let e = insert(text, 2, 9, "\n    ");
        assert!(!e.before_code);
        assert_eq!(ide_debug::lines::shift_line(3, &[e]), 3);
        assert_eq!(ide_debug::lines::shift_line(4, &[e]), 5);
        // Typing in the line moves nothing.
        let e = insert(text, 2, 5, "y");
        assert!(!e.moves_lines());
    }
}
