//! The macro viewer panel (C-18; ADRs 0500-0504): the expansion of the macro call under the
//! cursor, or, inside a `defmacro`, of an example call to the macro being edited.
//!
//! The panel shows what the workspace flow (`workspace_macro.rs`) gives it and reports what
//! the user does ([`MacroPanelEvent`]); it starts nothing itself. The expansion is a
//! read-only Elixir editor whose highlighting parse was made off the UI thread with the
//! result. Fragments an `unquote` produced are framed; hovering one fills it and its
//! `unquote` in the source (and the other way round), and the info line says what is under
//! the mouse: an unquote, a hygienic variable of the macro (with its counter), a caller
//! variable, `var!` or a resolved alias. Errors are a card with their location above the
//! last good expansion, never an empty panel.

pub mod driver;

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName as X;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{
    Editor, EditorState, Input, InputEvent, InputHit, InputHitArea, InputState, RangeDecoration,
    RangeDecorationCollection, RangeDecorationStyle, TextDecoration, TextDecorationCollection,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_runtime::macros::{ExpandMode, Expansion, MacroError, MarkKind};

use crate::design::{self, TypeScale as _, icon, opacity, radius, size, space, ui};

/// The panel's default width beside the editors, and its range.
pub const WIDTH: Pixels = px(460.);
/// See [`WIDTH`].
pub const WIDTH_RANGE: Range<Pixels> = px(280.)..px(960.);
/// Example-call rows shown before the list scrolls.
const EXAMPLE_ROWS_MAX: Rems = rems(8.25);
/// The error card's height before it scrolls.
const ERROR_MAX: Rems = rems(16.);
/// Underlines of hygiene marks.
const HAIRLINE: Pixels = px(1.);
/// The largest change (bytes removed plus added) applied to the output as a difference;
/// larger ones replace the text with the worker's parse (the incremental reparse of a span
/// this size costs about a frame on this thread, ADR 0431's `DETACH_BYTES`).
pub const DIFF_APPLY_MAX: usize = 16 * 1024;

/// The span of `old` that differs from `new` and the span of `new` that replaces it: the
/// common prefix and suffix are left out, on character boundaries.
pub fn diff_span(old: &str, new: &str) -> (Range<usize>, Range<usize>) {
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(pre) || !new.is_char_boundary(pre) {
        pre -= 1;
    }
    let max_suf = a.len().min(b.len()) - pre;
    let mut suf = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suf)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(a.len() - suf) || !new.is_char_boundary(b.len() - suf) {
        suf -= 1;
    }
    (pre..a.len() - suf, pre..b.len() - suf)
}

/// What the user did in the panel.
pub enum MacroPanelEvent {
    /// Close the panel.
    Close,
    /// Expand to this depth.
    Mode(ExpandMode),
    /// Stop the scratch VM and start a fresh one.
    Restart,
    /// Open the trust dialog.
    Trust,
    /// Compile the project (no `_build` yet).
    Compile,
    /// Open `path` at a one-based line and column.
    Jump(PathBuf, u32, u32),
    /// Use this example call (authoring mode), or the typed one (`None`).
    Example(Option<usize>),
    /// The typed example call changed.
    Typed,
    /// The mouse moved onto (`Some`) or off an unquoted fragment.
    Hover(Option<u32>),
}

impl EventEmitter<MacroPanelEvent> for MacroPanel {}

/// Why the panel shows no expansion.
#[derive(Clone, Debug, PartialEq)]
pub enum Blocked {
    /// Nothing to expand at the cursor yet.
    Idle,
    /// The folder is not trusted (G9): nothing runs.
    Untrusted,
    /// The project has no `_build`: there is no compiled code to expand against.
    NoBuild,
    /// No toolchain, or another reason from the services.
    Unavailable(SharedString),
    /// The scratch VM could not start.
    VmFailed(SharedString),
}

/// The scratch VM, as the footer shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum VmLine {
    /// Not started.
    Off,
    /// Booting.
    Starting,
    /// Ready: Elixir version.
    Ready(SharedString),
}

/// One call site of the macro being edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    /// File.
    pub path: PathBuf,
    /// Project-relative path and line (`lib/shop_web/router.ex:3`).
    pub place: SharedString,
    /// One-based line and character column of the call.
    pub line: u32,
    /// See `line`.
    pub column: u32,
    /// The line's text, trimmed.
    pub snippet: SharedString,
}

/// Authoring mode's example calls.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Examples {
    /// The macro, as the header names it (`SampleBank.Macros.defconst`).
    pub of: SharedString,
    /// Call sites found in the project.
    pub found: Vec<Example>,
    /// Still searching.
    pub searching: bool,
    /// The chosen one; `None` is the typed call.
    pub selected: Option<usize>,
}

/// The macro viewer panel.
pub struct MacroPanel {
    focus: FocusHandle,
    output: Entity<EditorState>,
    typed: Entity<InputState>,
    blocked: Option<Blocked>,
    authoring: bool,
    examples: Examples,
    mode: ExpandMode,
    expansion: Option<Arc<Expansion>>,
    /// The newest request failed: shown above the last good expansion.
    error: Option<MacroError>,
    /// A service problem (time-out, VM down) for the newest request.
    problem: Option<SharedString>,
    /// The project root, to resolve an error's relative file.
    root: Option<PathBuf>,
    /// A request is in flight.
    busy: bool,
    vm: VmLine,
    latency: Option<Duration>,
    /// The fragment under the mouse in the output, and what the info line says about it.
    hover: Option<u32>,
    info: Option<SharedString>,
    frames: Option<RangeDecorationCollection>,
    hygiene: Option<TextDecorationCollection>,
    _subs: Vec<Subscription>,
}

impl MacroPanel {
    /// An empty panel.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let lang = crate::languages::for_path(std::path::Path::new("expansion.ex"));
        let output = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang.id)
                .soft_wrap(false)
                .default_value("")
        });
        output.update(cx, |s, cx| s.set_readonly(true, cx));
        let typed = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Type a call, e.g. defconst :answer, 42")
        });
        let subs = vec![
            cx.subscribe(&typed, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    cx.emit(MacroPanelEvent::Typed);
                }
            }),
            cx.subscribe(&typed, |this, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Focus) && this.examples.selected.is_some() {
                    this.examples.selected = None;
                    cx.emit(MacroPanelEvent::Example(None));
                    cx.notify();
                }
            }),
        ];
        MacroPanel {
            focus: cx.focus_handle(),
            output,
            typed,
            blocked: Some(Blocked::Idle),
            authoring: false,
            examples: Examples::default(),
            mode: ExpandMode::Auto,
            expansion: None,
            error: None,
            problem: None,
            root: None,
            busy: false,
            vm: VmLine::Off,
            latency: None,
            hover: None,
            info: None,
            frames: None,
            hygiene: None,
            _subs: subs,
        }
    }

    /// The expansion depth the user chose.
    pub fn mode(&self) -> ExpandMode {
        self.mode
    }

    /// Sets the depth (a panel button or a palette command).
    pub fn set_mode(&mut self, mode: ExpandMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.notify();
        }
    }

    /// The last expansion shown.
    pub fn expansion(&self) -> Option<&Arc<Expansion>> {
        self.expansion.as_ref()
    }

    /// The typed example call (trimmed).
    pub fn typed_call(&self, cx: &App) -> String {
        self.typed.read(cx).value().trim().to_owned()
    }

    /// The project root (for error locations).
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root;
    }

    /// The state shown instead of an expansion, if any.
    pub fn blocked_state(&self) -> Option<&Blocked> {
        self.blocked.as_ref()
    }

    /// Shows a state instead of an expansion (`None`: back to the expansion).
    pub fn set_blocked(&mut self, blocked: Option<Blocked>, cx: &mut Context<Self>) {
        if self.blocked != blocked {
            self.blocked = blocked;
            cx.notify();
        }
    }

    /// Call-site or authoring mode, with authoring's example calls.
    pub fn set_authoring(&mut self, examples: Option<Examples>, cx: &mut Context<Self>) {
        let authoring = examples.is_some();
        let examples = examples.unwrap_or_default();
        if self.authoring != authoring || self.examples != examples {
            self.authoring = authoring;
            self.examples = examples;
            cx.notify();
        }
    }

    /// A request went out (`true`) or its answer was applied.
    pub fn set_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        if self.busy != busy {
            self.busy = busy;
            cx.notify();
        }
    }

    /// The scratch VM's state for the footer.
    pub fn set_vm(&mut self, vm: VmLine, cx: &mut Context<Self>) {
        if self.vm != vm {
            self.vm = vm;
            cx.notify();
        }
    }

    /// Shows an expansion. `parse` is its highlighting parse (made off the UI thread).
    ///
    /// Only the difference to the text shown is applied (ADR 0581): one `replace` of the
    /// span from the first changed byte to the last, which the output's highlighter reparses
    /// incrementally, so only that region is highlighted again and the scroll position and
    /// selection stay. A first expansion, or a change too large for an incremental reparse
    /// on this thread, replaces the whole text with the worker's parse instead.
    pub fn show(
        &mut self,
        expansion: Arc<Expansion>,
        parse: Option<ide_index::ParsedFile>,
        latency: Duration,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old = self.expansion.as_ref().map_or("", |e| e.text.as_str());
        let same_call = self.expansion.as_ref().is_some_and(|e| {
            (&e.call.module, &e.call.name, e.call.line)
                == (
                    &expansion.call.module,
                    &expansion.call.name,
                    expansion.call.line,
                )
        });
        if old != expansion.text {
            // Another call starts at the top, as a new document.
            let span = (same_call && !old.is_empty())
                .then(|| diff_span(old, &expansion.text))
                .filter(|(r, n)| r.len() + n.len() <= DIFF_APPLY_MAX);
            self.output.update(cx, |s, cx| {
                let y = s.scroll_y_f64();
                match span {
                    Some((range, new)) => {
                        let text = &expansion.text[new.clone()];
                        let (at, removed, added) = (range.start, range.len(), new.len());
                        let map = |o: usize| {
                            if o <= at {
                                o
                            } else if o >= at + removed {
                                o - removed + added
                            } else {
                                at + added
                            }
                        };
                        let selections: Vec<(Range<usize>, bool)> = s
                            .selections()
                            .into_iter()
                            .map(|(r, rev)| (map(r.start)..map(r.end), rev))
                            .collect();
                        s.set_selected_range(range, cx);
                        s.replace(text.to_owned(), window, cx);
                        s.set_selections(selections, cx);
                    }
                    None => {
                        // The worker skips the parse when it expects a small difference; a
                        // whole replacement without one parses here (rare: an answer the
                        // panel did not show in between).
                        let p =
                            parse.unwrap_or_else(|| ide_index::ParsedFile::new(&expansion.text));
                        let parse = crate::editor::syntax::DocParse::new(p, false);
                        s.set_highlighter_factory(crate::editor::syntax::factory(parse), cx);
                        s.set_value(SharedString::from(expansion.text.clone()), window, cx);
                    }
                }
                // The same call's code stays where it was on screen.
                if same_call {
                    s.set_scroll_y_f64(y, cx);
                }
            });
        }
        self.expansion = Some(expansion);
        self.error = None;
        self.problem = None;
        self.blocked = None;
        self.latency = Some(latency);
        self.hover = None;
        self.info = None;
        self.decorate(cx);
        cx.notify();
    }

    /// The newest request failed in the macro or the code: the card above the last good
    /// expansion.
    pub fn show_error(&mut self, error: MacroError, latency: Duration, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.problem = None;
        self.blocked = None;
        self.latency = Some(latency);
        cx.notify();
    }

    /// The newest request did not get an answer (time-out, VM down).
    pub fn show_problem(&mut self, problem: SharedString, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        self.error = None;
        cx.notify();
    }

    /// Forgets the expansion (another folder).
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expansion = None;
        self.error = None;
        self.problem = None;
        self.latency = None;
        self.hover = None;
        self.info = None;
        self.examples = Examples::default();
        self.authoring = false;
        self.output
            .update(cx, |s, cx| s.set_value(SharedString::default(), window, cx));
        self.decorate(cx);
        cx.notify();
    }

    /// The source side hovered an `unquote` (or left it).
    pub fn set_hover(&mut self, id: Option<u32>, cx: &mut Context<Self>) {
        if self.hover != id {
            self.hover = id;
            self.info = id.map(|id| self.unquote_info(id));
            self.decorate(cx);
            cx.notify();
        }
    }

    /// The output's unquote frames (the hovered one filled) and hygiene colours.
    fn decorate(&mut self, cx: &mut Context<Self>) {
        let p = design::colors(cx);
        let (frame, fill, edge) = (p.border_strong, p.info_tint, p.info);
        let (macro_var, caller_var, bang, alias) = (p.info, p.success, p.warning, p.text_muted);
        let mut frames = Vec::new();
        let mut hygiene = Vec::new();
        if let Some(e) = &self.expansion {
            for m in &e.marks {
                let r = m.range.start as usize..m.range.end as usize;
                match &m.kind {
                    MarkKind::Unquote(id) if self.hover == Some(*id) => {
                        frames.push(
                            RangeDecoration::new(r.clone())
                                .with_style(RangeDecorationStyle::Fill)
                                .with_color(fill),
                        );
                        frames.push(RangeDecoration::new(r).with_color(edge));
                    }
                    MarkKind::Unquote(_) => {
                        frames.push(RangeDecoration::new(r).with_color(frame));
                    }
                    MarkKind::Var { context, .. } => {
                        let c = if context.is_some() {
                            macro_var
                        } else {
                            caller_var
                        };
                        hygiene.push(TextDecoration::new(r, underlined(c, true)));
                    }
                    MarkKind::VarBang { .. } => {
                        hygiene.push(TextDecoration::new(r, underlined(bang, true)));
                    }
                    MarkKind::Alias { .. } => {
                        hygiene.push(TextDecoration::new(r, underlined(alias, false)));
                    }
                }
            }
        }
        match &self.frames {
            Some(c) => c.set(frames, cx),
            None => {
                let c = self.output.update(cx, |s, cx| {
                    s.create_range_decorations_collection(frames, cx)
                });
                self.frames = Some(c);
            }
        }
        match &self.hygiene {
            Some(c) => c.set(hygiene, cx),
            None => {
                let c = self
                    .output
                    .update(cx, |s, cx| s.create_decorations_collection(hygiene, cx));
                self.hygiene = Some(c);
            }
        }
    }

    /// The mouse moved over the output: the fragment under it, and the info line.
    fn output_mouse_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(e) = self.expansion.clone() else {
            return;
        };
        let offset = match self.output.read(cx).hit_test(position) {
            Some(InputHit {
                area: InputHitArea::Text { offset, .. },
                ..
            }) => Some(offset as u32),
            _ => None,
        };
        let unquote = offset
            .and_then(|o| e.unquote_at_output(o))
            .and_then(|m| match m.kind {
                MarkKind::Unquote(id) => Some(id),
                _ => None,
            });
        let info = offset
            .and_then(|o| e.mark_at_output(o))
            .map(|m| self.mark_info(&m.kind));
        if unquote != self.hover || info != self.info {
            let changed = unquote != self.hover;
            self.hover = unquote;
            self.info = info;
            if changed {
                self.decorate(cx);
                cx.emit(MacroPanelEvent::Hover(unquote));
            }
            cx.notify();
        }
    }

    fn unquote_info(&self, id: u32) -> SharedString {
        match self.expansion.as_ref().and_then(|e| e.site(id)) {
            Some(site) => format!("Produced by the unquote on line {} of the macro", site.line),
            None => "Produced by an unquote".to_owned(),
        }
        .into()
    }

    fn mark_info(&self, kind: &MarkKind) -> SharedString {
        match kind {
            MarkKind::Unquote(id) => return self.unquote_info(*id),
            MarkKind::Var {
                name,
                context: Some(m),
                counter,
            } => {
                let mut s = format!("{name}: a variable of the macro ({m}");
                if *counter != 0 {
                    s.push_str(", counter ");
                    s.push_str(&counter.to_string());
                }
                s.push_str("); hygiene hides it from the caller");
                s
            }
            MarkKind::Var { name, .. } => format!("{name}: the caller's variable"),
            MarkKind::VarBang { name } => {
                format!("var!({name}): the macro reaches into the caller's variables")
            }
            MarkKind::Alias { written, resolved } => format!("{written} is {resolved}"),
        }
        .into()
    }

    fn emit_jump(&self, file: &str, line: u32, column: u32, cx: &mut Context<Self>) {
        let p = std::path::Path::new(file);
        let path = if p.is_absolute() {
            p.to_path_buf()
        } else {
            match &self.root {
                Some(r) => r.join(p),
                None => return,
            }
        };
        cx.emit(MacroPanelEvent::Jump(path, line.max(1), column.max(1)));
    }
}

fn underlined(color: Hsla, text: bool) -> HighlightStyle {
    HighlightStyle {
        color: text.then_some(color),
        underline: Some(UnderlineStyle {
            thickness: HAIRLINE,
            color: Some(color),
            wavy: false,
        }),
        ..Default::default()
    }
}

impl Focusable for MacroPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for MacroPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let body: AnyElement = match &self.blocked {
            Some(b) => self.render_blocked(b, cx),
            None if self.expansion.is_none() && self.error.is_none() && self.problem.is_none() => {
                if self.authoring {
                    div()
                        .flex()
                        .flex_col()
                        .size_full()
                        .child(self.render_examples(cx))
                        .child(self.render_blocked(&Blocked::Idle, cx))
                        .into_any_element()
                } else {
                    self.render_blocked(&Blocked::Idle, cx)
                }
            }
            None => self.render_expansion(cx),
        };
        div()
            .id("macro-panel")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .border_l_1()
            .border_color(p.border)
            .child(self.render_header(cx))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
            .child(self.render_footer(cx))
    }
}

impl MacroPanel {
    fn render_header(&self, cx: &mut Context<Self>) -> Div {
        let levels = self.expansion.as_ref().map_or(0, |e| e.levels);
        let more = self.expansion.as_ref().is_some_and(|e| e.more);
        let mode = self.mode;
        let tip = |name: &'static str, keys: &'static str| -> SharedString {
            if keys.is_empty() {
                SharedString::new_static(name)
            } else {
                format!("{name} ({})", crate::actions::shortcut_label(keys)).into()
            }
        };
        ui::panel_header(cx)
            .child(
                Icon::new(X::Braces)
                    .size(icon::SM)
                    .text_color(design::colors(cx).text_muted),
            )
            .child("Macro Expansion")
            .when(self.busy, |d| {
                d.child(
                    Icon::new(IconName::LoaderCircle)
                        .size(icon::XS)
                        .text_color(design::colors(cx).text_subtle),
                )
            })
            .child(ui::spacer())
            .child(
                ui::icon_button("macro-less", X::StepBack, tip("One Level Less", ""), cx)
                    .when(levels <= 1 && mode != ExpandMode::Full, |d| {
                        d.opacity(opacity::DISABLED)
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let n = match mode {
                            ExpandMode::Steps(n) => n.saturating_sub(1),
                            _ => (levels as u8).saturating_sub(1),
                        };
                        cx.emit(MacroPanelEvent::Mode(ExpandMode::Steps(n.max(1))))
                    })),
            )
            .child(
                ui::icon_button("macro-more", X::StepForward, tip("One More Level", ""), cx)
                    .when(!more, |d| d.opacity(opacity::DISABLED))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        if more {
                            let n = (levels as u8).saturating_add(1);
                            cx.emit(MacroPanelEvent::Mode(ExpandMode::Steps(n)))
                        }
                    })),
            )
            .child(
                ui::icon_button("macro-full", X::ChevronsRight, tip("Expand Fully", ""), cx)
                    .when(mode == ExpandMode::Full, |d| {
                        d.bg(design::colors(cx).selected_inactive)
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let next = if mode == ExpandMode::Full {
                            ExpandMode::Auto
                        } else {
                            ExpandMode::Full
                        };
                        cx.emit(MacroPanelEvent::Mode(next))
                    })),
            )
            .child(
                ui::icon_button(
                    "macro-restart",
                    IconName::RefreshCw,
                    tip("Restart the Scratch VM", ""),
                    cx,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(MacroPanelEvent::Restart))),
            )
            .child(
                ui::icon_button(
                    "macro-close",
                    IconName::Close,
                    tip("Close", "Ctrl+Shift+X"),
                    cx,
                )
                .on_click(cx.listener(|_, _, _, cx| cx.emit(MacroPanelEvent::Close))),
            )
    }

    fn render_blocked(&self, b: &Blocked, cx: &mut Context<Self>) -> AnyElement {
        let (icon_name, title, body): (Icon, &str, SharedString) = match b {
            Blocked::Idle if self.authoring => (
                Icon::new(X::Braces),
                "Pick an Example Call",
                "Choose a call of this macro above, or type one, to see what it expands to.".into(),
            ),
            Blocked::Idle => (
                Icon::new(X::Braces),
                "No Macro Here",
                "Put the cursor on a macro call (use, a schema field, a test…) to see its \
                 expansion, or inside a defmacro to see it expand for an example call."
                    .into(),
            ),
            Blocked::Untrusted => (
                Icon::new(X::ShieldAlert),
                "Folder Not Trusted",
                "Expanding a macro runs this project's code. Trust the folder to see \
                 expansions; until then nothing runs."
                    .into(),
            ),
            Blocked::NoBuild => (
                Icon::new(X::Hammer),
                "Not Compiled Yet",
                "Macros are expanded against the compiled project. Compile it once, then \
                 expansions follow your edits."
                    .into(),
            ),
            Blocked::Unavailable(why) => (
                Icon::new(IconName::TriangleAlert),
                "Macro Expansion Unavailable",
                why.clone(),
            ),
            Blocked::VmFailed(why) => (
                Icon::new(IconName::CircleX),
                "The Scratch VM Did Not Start",
                why.clone(),
            ),
        };
        let action: Option<Button> = match b {
            Blocked::Untrusted => Some(
                Button::new("macro-trust")
                    .label("Trust Folder…")
                    .primary()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(MacroPanelEvent::Trust))),
            ),
            Blocked::NoBuild => Some(
                Button::new("macro-compile")
                    .label("Compile")
                    .primary()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(MacroPanelEvent::Compile))),
            ),
            Blocked::VmFailed(_) => Some(
                Button::new("macro-restart-vm")
                    .label("Restart")
                    .outline()
                    .small()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(MacroPanelEvent::Restart))),
            ),
            _ => None,
        };
        ui::empty_state(icon_name, title, body, cx)
            .flex_1()
            .min_h_0()
            .children(action.map(|b| div().pt(space::S2).child(b)))
            .into_any_element()
    }

    fn render_expansion(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let stale = self.error.is_some() || self.problem.is_some();
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(self.render_call(cx))
            .when(self.authoring, |d| d.child(self.render_examples(cx)))
            .children(self.error.as_ref().map(|e| self.render_error(e, cx)))
            .children(self.problem.clone().map(|m| {
                ui::banner(ui::Tone::Warning, IconName::TriangleAlert, cx)
                    .child(div().flex_1().min_w_0().child(m))
            }))
            .child(
                div()
                    .id("macro-output")
                    .flex_1()
                    .min_h_0()
                    .bg(p.editor)
                    .when(stale, |d| d.opacity(opacity::DISABLED))
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                        this.output_mouse_move(ev.position, cx)
                    }))
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !*hovered && this.hover.is_some() {
                            this.hover = None;
                            this.info = None;
                            this.decorate(cx);
                            cx.emit(MacroPanelEvent::Hover(None));
                            cx.notify();
                        }
                    }))
                    .child(Editor::new(&self.output).bordered(false).h_full())
                    .when(driver::spec().is_some(), |d| {
                        // Painted after the output: the `macro.expand` driver's frame mark.
                        d.child(
                            canvas(|_, _, _| {}, |_, _, _, _| driver::panel_painted())
                                .absolute()
                                .size_0(),
                        )
                    }),
            )
            .into_any_element()
    }

    /// The call that was expanded: its source, the macro's module, the depth.
    fn render_call(&self, cx: &mut Context<Self>) -> Option<Div> {
        let e = self.expansion.as_ref()?;
        let p = design::colors(cx);
        let first = e.call.source.lines().next().unwrap_or("").trim();
        let mut detail = String::with_capacity(64);
        // `use Foo` is Kernel's: the header names Foo through the call itself.
        if !e.call.module.is_empty() && e.call.module != "Kernel" {
            detail.push_str(&e.call.module);
            detail.push_str(" · ");
        }
        detail.push_str(match self.mode {
            ExpandMode::Auto => "the macro's own layers",
            ExpandMode::Steps(_) => "step by step",
            ExpandMode::Full => "fully expanded",
        });
        detail.push_str(" · ");
        detail.push_str(&e.levels.to_string());
        detail.push_str(if e.levels == 1 { " level" } else { " levels" });
        if e.more {
            detail.push_str(", more inside");
        }
        let mono = cx.theme().mono_font_family.clone();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .px(space::S3)
                .py(space::S2)
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .min_w_0()
                        .child(ui::badge(
                            if self.authoring {
                                "Authoring"
                            } else {
                                "Call Site"
                            },
                            None,
                            cx,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_family(mono)
                                .text_small()
                                .text_color(p.text)
                                .child(SharedString::from(first.to_owned())),
                        ),
                )
                .child(
                    div()
                        .text_caption()
                        .text_color(p.text_muted)
                        .truncate()
                        .child(detail),
                ),
        )
    }

    fn render_examples(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let ex = &self.examples;
        let rows: Vec<AnyElement> = ex
            .found
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let selected = ex.selected == Some(i);
                div()
                    .id(("macro-example", i))
                    .flex()
                    .flex_col()
                    .px(space::S2)
                    .py(space::S0_5)
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected_inactive))
                    .hover(|s| s.bg(p.hover))
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(MacroPanelEvent::Example(Some(i)))),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(mono.clone())
                            .text_small()
                            .text_color(p.text)
                            .child(e.snippet.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(e.place.clone()),
                    )
                    .into_any_element()
            })
            .collect();
        let status: Option<SharedString> = if ex.searching {
            Some("Looking for calls in the project…".into())
        } else if ex.found.is_empty() {
            Some("No calls found in the project: type one below.".into())
        } else {
            None
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(space::S1)
            .px(space::S2)
            .py(space::S2)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .px(space::S1)
                    .child(ui::section_label("Example Call", cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_caption()
                            .text_color(p.text_subtle)
                            .child(ex.of.clone()),
                    ),
            )
            .when(!rows.is_empty(), |d| {
                d.child(
                    div()
                        .id("macro-examples")
                        .max_h(EXAMPLE_ROWS_MAX)
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .children(rows),
                )
            })
            .children(status.map(|s| {
                div()
                    .px(space::S1)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(s)
            }))
            .child(
                div()
                    .px(space::S1)
                    .rounded(radius::MD)
                    .when(ex.selected.is_none(), |d| {
                        d.border_1().border_color(p.focus)
                    })
                    .child(Input::new(&self.typed).small()),
            )
    }

    fn render_error(&self, e: &MacroError, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let location: Option<(SharedString, String, u32, u32)> = (!e.file.is_empty() && e.line > 0)
            .then(|| {
                let short = std::path::Path::new(&e.file)
                    .strip_prefix(self.root.as_deref().unwrap_or(std::path::Path::new("")))
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|_| e.file.clone());
                (
                    format!("{short}:{}", e.line).into(),
                    e.file.clone(),
                    e.line,
                    e.column,
                )
            });
        let frames: Vec<AnyElement> = e
            .stack
            .iter()
            .take(6)
            .enumerate()
            .map(|(i, f)| {
                let (file, line) = (f.file.clone(), f.line);
                let label: SharedString = if f.line > 0 {
                    format!("{}  {}:{}", f.function, f.file, f.line).into()
                } else {
                    f.function.clone().into()
                };
                div()
                    .id(("macro-frame", i))
                    .truncate()
                    .font_family(mono.clone())
                    .text_caption()
                    .text_color(p.text_muted)
                    .when(line > 0 && !file.is_empty(), |d| {
                        d.cursor_pointer().hover(|s| s.text_color(p.link)).on_click(
                            cx.listener(move |this, _, _, cx| this.emit_jump(&file, line, 1, cx)),
                        )
                    })
                    .child(label)
                    .into_any_element()
            })
            .collect();
        div()
            .id("macro-error")
            .flex_none()
            .max_h(ERROR_MAX)
            .overflow_y_scroll()
            .m(space::S2)
            .p(space::S3)
            .flex()
            .flex_col()
            .gap(space::S1)
            .rounded(radius::LG)
            .border_1()
            .border_color(p.danger)
            .bg(design::Palette::over(p.danger_tint, p.panel))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(
                        Icon::new(IconName::CircleX)
                            .size(icon::SM)
                            .text_color(p.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_label()
                            .text_color(p.text)
                            .child(e.phase.title()),
                    )
                    .children(location.map(|(label, file, line, col)| {
                        div()
                            .id("macro-error-at")
                            .flex_none()
                            .text_small()
                            .text_color(p.link)
                            .cursor_pointer()
                            .hover(|s| s.underline())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.emit_jump(&file, line, col, cx)
                            }))
                            .child(label)
                    })),
            )
            .child(
                div()
                    .font_family(mono)
                    .text_small()
                    .text_color(p.text)
                    .child(SharedString::from(e.message.clone())),
            )
            .children(frames)
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> Div {
        let p = *design::colors(cx);
        let swatch = |label: &'static str, color: Hsla| {
            div()
                .flex()
                .items_center()
                .gap(space::S1)
                .child(div().size(size::DOT).rounded(radius::FULL).bg(color))
                .child(label)
        };
        let left: AnyElement = match &self.info {
            Some(info) => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(p.text)
                .child(info.clone())
                .into_any_element(),
            None if self.expansion.is_some() && self.blocked.is_none() => div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(space::S3)
                .overflow_hidden()
                .when(self.authoring, |d| {
                    d.child(swatch("Unquoted", p.border_strong))
                })
                .child(swatch("Macro var", p.info))
                .child(swatch("Caller var", p.success))
                .child(swatch("var!", p.warning))
                .into_any_element(),
            None => div().flex_1().into_any_element(),
        };
        let mut right = String::with_capacity(32);
        match &self.vm {
            VmLine::Off => {}
            VmLine::Starting => right.push_str("Starting the scratch VM…"),
            VmLine::Ready(v) => {
                right.push_str("Elixir ");
                right.push_str(v);
            }
        }
        if let (Some(l), VmLine::Ready(_)) = (self.latency, &self.vm) {
            right.push_str(" · ");
            right.push_str(&l.as_millis().to_string());
            right.push_str(" ms");
        }
        div()
            .flex_none()
            .h(size::STATUS_BAR)
            .flex()
            .items_center()
            .gap(space::S2)
            .px(space::S3)
            .border_t_1()
            .border_color(p.border)
            .text_caption()
            .text_color(p.text_muted)
            .child(left)
            .child(div().flex_none().child(right))
    }
}

#[cfg(test)]
mod tests {
    use super::{WIDTH, WIDTH_RANGE, diff_span};

    #[test]
    fn the_difference_is_one_span() {
        let d = |a: &str, b: &str| {
            let (r, n) = diff_span(a, b);
            let mut out = a[..r.start].to_owned();
            out.push_str(&b[n.clone()]);
            out.push_str(&a[r.end..]);
            assert_eq!(out, b);
            (r, n)
        };
        assert_eq!(
            d("def a do\n  500\nend", "def a do\n  -500\nend"),
            (11..11, 11..12)
        );
        assert_eq!(d("abc", "abc"), (3..3, 3..3));
        assert_eq!(d("aaa", "aa"), (2..3, 2..2));
        assert_eq!(d("", "x"), (0..0, 0..1));
        // Never inside a character.
        let (r, n) = d("x\u{e9}y", "x\u{e8}y");
        assert_eq!((r, n), (1..3, 1..3));
        d("\u{1F600}\u{1F600}", "\u{1F600}\u{1F601}\u{1F600}");
    }

    #[test]
    fn widths_are_ordered() {
        assert!(WIDTH_RANGE.start < WIDTH && WIDTH < WIDTH_RANGE.end);
    }
}
