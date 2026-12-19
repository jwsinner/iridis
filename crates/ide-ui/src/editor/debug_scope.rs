//! The breakpoint editor's "Stop In" section (DBG-07; ADR 0608): any process, the process
//! selected in the Debug view, a registered name, or a GenServer while it handles a
//! message matching a pattern. The fields become a scope in `debug_ui::scope`; a choice the
//! attached engine cannot do is drawn disabled with a tooltip (ADR 0550).

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_debug::features::{Feature, Features};
use ide_debug::wire::{ProcId, Scope};

use super::Editors;
use crate::debug_ui::scope::{self, SCOPE_KINDS, ScopeKind};
use crate::design::{self, TypeScale as _, radius, size, space};

/// The section's state in an open breakpoint editor.
pub(super) struct ScopeFields {
    pub(super) kind: ScopeKind,
    /// The breakpoint's own process, else the one selected in the Debug view: (pid, label).
    process: Option<(ProcId, SharedString)>,
    name: Entity<InputState>,
    pattern: Entity<InputState>,
    /// Why the fields are not a scope (shown after Done).
    pub(super) invalid: Option<SharedString>,
}

impl ScopeFields {
    /// The scope the fields describe.
    pub(super) fn scope(&self, cx: &App) -> Result<Scope, String> {
        scope::scope_from(
            self.kind,
            self.process.as_ref().map(|(p, _)| *p),
            &self.name.read(cx).value(),
            &self.pattern.read(cx).value(),
        )
    }
}

impl Editors {
    /// The section's fields for a breakpoint with scope `cur`; Enter applies the editor.
    pub(super) fn scope_fields(
        &self,
        cur: &Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (ScopeFields, Vec<Subscription>) {
        let process = match scope::process_of(cur) {
            Some(p) => Some((p, self.debug.process_label(p))),
            None => self.debug.process.clone(),
        };
        let name_ph: SharedString = match &self.debug.process {
            Some((_, l)) => format!("Shop.Cart, or empty for {l}").into(),
            None => "Shop.Cart or :cart".into(),
        };
        let name_text = scope::name_field(cur);
        let pattern_text = scope::pattern_field(cur).to_owned();
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(name_ph)
                .default_value(name_text)
        });
        let pattern = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("{:add, _item}")
                .default_value(pattern_text)
        });
        let subs = [&name, &pattern]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::PressEnter { .. } => this.apply_breakpoint_editor(cx),
                    InputEvent::Change => {
                        if let Some(p) = this.debug.popover.as_mut()
                            && p.scope.invalid.take().is_some()
                        {
                            cx.notify();
                        }
                    }
                    _ => {}
                })
            })
            .collect();
        let fields = ScopeFields {
            kind: ScopeKind::of(cur),
            process,
            name,
            pattern,
            invalid: None,
        };
        (fields, subs)
    }

    /// The "Stop In" section, or nothing when the engine scopes no breakpoint.
    pub(super) fn render_scope(
        &self,
        s: &ScopeFields,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let f: Features = self.debug.features;
        if !(f.has(Feature::ProcessScope) || f.has(Feature::MessageScope)) {
            return None;
        }
        let p = *design::colors(cx);
        let engine = "Not supported by the attached debug engine yet";
        let mut kinds = div()
            .flex()
            .items_center()
            .gap(space::S0_5)
            .p(space::S0_5)
            .rounded(radius::MD)
            .bg(p.hover);
        for (i, (kind, label)) in SCOPE_KINDS.into_iter().enumerate() {
            let on = s.kind == kind;
            let ok = kind.available(f);
            kinds = kinds.child(
                div()
                    .id(("bp-scope-kind", i))
                    .flex_1()
                    .h(size::ROW)
                    .px(space::S1)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::SM)
                    .text_small()
                    .when(on, |d| d.bg(p.raised).shadow_sm().text_color(p.text))
                    .when(!on && ok, |d| {
                        d.cursor_pointer()
                            .text_color(p.text_muted)
                            .hover(|st| st.text_color(p.text))
                    })
                    .when(!ok, |d| {
                        d.text_color(p.text_subtle)
                            .tooltip(move |window, cx| Tooltip::new(engine).build(window, cx))
                    })
                    .child(label)
                    .when(ok, |d| {
                        d.on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(pop) = this.debug.popover.as_mut() {
                                pop.scope.kind = kind;
                                pop.scope.invalid = None;
                                let focus = match kind {
                                    ScopeKind::Name => Some(pop.scope.name.clone()),
                                    ScopeKind::Message => Some(pop.scope.pattern.clone()),
                                    _ => None,
                                };
                                if let Some(input) = focus {
                                    input.update(cx, |i, cx| i.focus(window, cx));
                                }
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        let hint = |text: SharedString| div().text_small().text_color(p.text_muted).child(text);
        let labeled = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .child(div().text_small().text_color(p.text_muted).child(label))
                .child(Input::new(input).small())
        };
        let body = match s.kind {
            ScopeKind::Any => hint("Pauses every process that reaches the line.".into()),
            ScopeKind::Process => match &s.process {
                Some((_, label)) => div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .text_small()
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .size(design::icon::XS)
                            .text_color(p.accent),
                    )
                    .child(div().text_color(p.text).child(label.clone()))
                    .child(div().text_color(p.text_muted).child("only; others run on")),
                None => hint("Select a paused process in the Debug view first.".into()),
            },
            ScopeKind::Name => labeled("Registered name", &s.name),
            ScopeKind::Message => div()
                .flex()
                .flex_col()
                .gap(space::S1_5)
                .child(labeled("GenServer", &s.name))
                .child(labeled("While it handles a message matching", &s.pattern))
                .child(hint(
                    "A call, cast or plain message: {:add, _item}, %{\"id\" => _}; no guards"
                        .into(),
                )),
        };
        Some(
            div()
                .id("bp-scope")
                .flex()
                .flex_col()
                .gap(space::S1)
                .child(div().text_label().text_color(p.text_muted).child("Stop In"))
                .child(kinds)
                .child(body)
                .children(s.invalid.clone().map(|e| {
                    div()
                        .flex()
                        .items_start()
                        .gap(space::S1_5)
                        .text_small()
                        .text_color(p.danger)
                        .child(Icon::new(IconName::TriangleAlert).size(design::icon::XS))
                        .child(div().flex_1().min_w_0().child(e))
                })),
        )
    }
}
