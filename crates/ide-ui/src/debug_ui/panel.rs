//! The Debug panel in the bottom dock (DBG-10; ADR 0552), laid out like IntelliJ's
//! "Threads & Variables" debugger and Xcode's debug area:
//!
//! ```text
//! ┌ ▶ ⏸ ■ │ ↷ ↓ ↑ ⌶ │ ⏏  ·····························  Attached · OTP 29 · 2 paused ┐
//! │ Paused Processes │ Call Stack               │ Variables  Watches  Mailbox  …   │
//! │ ● Shop.Catalog   │ ShopWeb.ProductControll… │ ▸ conn = %Plug.Conn{…}   %Plug…  │
//! │   #PID<0.701.0>  │ ▸ 6 frames in phoenix, … │   _params = %{}          map, …  │
//! │                  │                          │ ⌶ Evaluate in this frame…        │
//! └──────────────────┴──────────────────────────┴──────────────────────────────────┘
//! ```
//!
//! Every list is a `uniform_list` (only visible rows are laid out). The toolbar's buttons
//! dispatch the workspace's debug actions, so each is also in the palette and on a key; a
//! button whose engine feature is missing is drawn disabled with a tooltip saying why.
//! Before a debug run the panel is an empty state that starts one, or says why it cannot
//! (OTP older than 29, an untrusted folder, a run without the debugger).

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_debug::features::Feature;
use ide_debug::model::LinkState;
use ide_debug::wire::StepKind;

use super::console::{Entry, Outcome};
use super::present::{self, FrameClass, StackRow};
use super::result_tree::{self, ValueKey};
use super::value::Kind;
use super::{
    DebugEvent, DebugService, NotDebuggable, NoticeKind, Start, Tab, gutter, process_label, stack,
};
use crate::actions::{self, *};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

/// Width of the paused-process column.
const PROCS_W: Pixels = px(260.);
/// Width of the call-stack column.
const STACK_W: Pixels = px(380.);
/// Indent per tree level.
const INDENT: Pixels = px(14.);
/// The chevron's column.
const CHEVRON_W: Pixels = px(14.);
/// Widest an expression is drawn before its value (watches, the console).
const EXPR_W: Pixels = px(260.);

/// The heights [`DebugPanel::fitted_empty`] decides by, from the last layout.
#[derive(Default)]
struct EmptyFit {
    /// The box the empty state fills.
    space: Cell<Pixels>,
    /// The full empty state's own height (0 until first laid out).
    need: Cell<Pixels>,
}

impl EmptyFit {
    fn full(&self) -> bool {
        let need = self.need.get();
        need <= Pixels::ZERO || self.space.get() >= need
    }
}

/// See the module docs.
pub struct DebugPanel {
    service: Entity<DebugService>,
    procs: UniformListScrollHandle,
    frames: UniformListScrollHandle,
    vars: UniformListScrollHandle,
    bps: UniformListScrollHandle,
    beam: super::beam::Lists,
    watches: UniformListScrollHandle,
    /// The console's transcript, and its version last scrolled to the bottom.
    transcript: UniformListScrollHandle,
    transcript_seen: u64,
    /// The console's expression field (DBG-05).
    eval_input: Entity<InputState>,
    /// The Watches tab's field.
    watch_input: Entity<InputState>,
    /// The tab body's empty-state box and its full content's height, as last laid out
    /// (DBG-14, ADR 0763): a box too short for the full one shows its one-row form.
    empty_fit: Rc<EmptyFit>,
    /// The side tab strip's scroll, whether it overflowed at the last layout, and the tab
    /// last scrolled into view (ADR 1042).
    tab_scroll: ScrollHandle,
    tabs_cut: Rc<Cell<bool>>,
    tab_shown: Cell<Option<Tab>>,
    focus: FocusHandle,
    _sub: Subscription,
    _inputs: Vec<Subscription>,
}

impl DebugPanel {
    /// A panel over `service`.
    pub fn new(
        service: Entity<DebugService>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> DebugPanel {
        let sub = cx.observe(&service, |_, _, cx| cx.notify());
        let eval_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Evaluate an expression in the selected frame")
        });
        let watch_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Add a watch: an expression for every stop")
        });
        let inputs = vec![
            cx.subscribe_in(
                &eval_input,
                window,
                |this, input, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        let expr = input.read(cx).value();
                        // The answer shows in the Console tab, as in a debug console.
                        let sent = this.service.update(cx, |s, cx| {
                            let sent = s.evaluate(&expr, cx);
                            if sent {
                                s.set_tab(Tab::Console, cx);
                            }
                            sent
                        });
                        if sent {
                            input.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                    }
                },
            ),
            cx.subscribe_in(
                &watch_input,
                window,
                |this, input, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        let expr = input.read(cx).value();
                        let added = this.service.update(cx, |s, cx| s.add_watch(&expr, cx));
                        if added {
                            input.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                    }
                },
            ),
        ];
        DebugPanel {
            service,
            procs: UniformListScrollHandle::new(),
            frames: UniformListScrollHandle::new(),
            vars: UniformListScrollHandle::new(),
            bps: UniformListScrollHandle::new(),
            beam: super::beam::Lists::default(),
            watches: UniformListScrollHandle::new(),
            transcript: UniformListScrollHandle::new(),
            transcript_seen: 0,
            eval_input,
            watch_input,
            empty_fit: Rc::default(),
            tab_scroll: ScrollHandle::new(),
            tabs_cut: Rc::default(),
            tab_shown: Cell::new(None),
            focus: cx.focus_handle(),
            _sub: sub,
            _inputs: inputs,
        }
    }

    /// The panel's focus.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub(super) fn service(&self) -> &Entity<DebugService> {
        &self.service
    }

    pub(super) fn beam_lists(&self) -> &super::beam::Lists {
        &self.beam
    }
}

fn dispatch(f: fn() -> Box<dyn Action>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    move |_, window, cx| window.dispatch_action(f(), cx)
}

/// A toolbar button: enabled (dispatches its action) or drawn disabled with `why`.
fn tool(
    id: &'static str,
    icon_name: impl Into<Icon>,
    tip: SharedString,
    enabled: Result<(), &'static str>,
    accent: Option<Hsla>,
    action: fn() -> Box<dyn Action>,
    cx: &App,
) -> AnyElement {
    let p = design::colors(cx);
    match enabled {
        Ok(()) => {
            let b = ui::icon_button(id, icon_name, tip, cx).on_click(dispatch(action));
            match accent {
                Some(c) => b.text_color(c).into_any_element(),
                None => b.into_any_element(),
            }
        }
        Err(why) => {
            let tip: SharedString = format!("{tip} — {why}").into();
            div()
                .id(id)
                .size(size::ICON_BUTTON)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .text_color(p.text_subtle)
                .child(Icon::new(icon_name).size(icon::MD))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element()
        }
    }
}

fn tip(name: &str, keys: &'static str) -> SharedString {
    if keys.is_empty() {
        SharedString::from(name.to_owned())
    } else {
        format!("{name} ({})", actions::shortcut_label(keys)).into()
    }
}

fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

fn divider(cx: &App) -> Div {
    div()
        .w(size::INDICATOR / 2.)
        .h(space::S4)
        .mx(space::S1)
        .bg(design::colors(cx).border)
}

impl DebugPanel {
    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let s = self.service.read(cx);
        let p = design::colors(cx);
        let paused = s.selected().is_some();
        let attached = s.attached();
        let running = matches!(s.start, Start::Running(_) | Start::Starting);
        const NOT_PAUSED: &str = "select a paused process";
        const NO_ENGINE: &str = "not supported by the attached debug engine yet";
        let raise_stop = s.step_refused();
        let need = |f: Feature| -> Result<(), &'static str> {
            if !attached || !paused {
                Err(NOT_PAUSED)
            } else if let Some(why) = raise_stop {
                Err(why)
            } else if s.has(f) {
                Ok(())
            } else {
                Err(NO_ENGINE)
            }
        };
        let cont: Result<(), &'static str> = if paused { Ok(()) } else { Err(NOT_PAUSED) };
        let pause = if !attached {
            Err("not debugging")
        } else if s.has(Feature::Pause) {
            Ok(())
        } else {
            Err(NO_ENGINE)
        };
        let stop = if running {
            Ok(())
        } else {
            Err("not debugging")
        };
        let detach = if attached {
            Ok(())
        } else {
            Err("not attached")
        };
        let n = s.snap.paused.len();
        let status: SharedString = match &s.snap.state {
            LinkState::Attached { otp, .. } => {
                let bps = s.snap.breakpoints.len();
                let mut t = format!("Attached · OTP {otp}");
                if n > 0 {
                    t.push_str(&format!(" · {n} paused"));
                }
                t.push_str(&match bps {
                    0 => String::new(),
                    1 => " · 1 breakpoint".to_owned(),
                    b => format!(" · {b} breakpoints"),
                });
                t.into()
            }
            LinkState::Attaching => "Attaching…".into(),
            LinkState::Unbound if s.start == Start::Starting => "Starting…".into(),
            LinkState::Detached => "Detached".into(),
            LinkState::Lost(_) => "Ended".into(),
            LinkState::Unavailable => "Not debuggable".into(),
            LinkState::Busy { .. } => "Another debugger is attached".into(),
            LinkState::Unbound => SharedString::default(),
        };
        div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S0_5)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .child(tool(
                "dbg-continue",
                IconName::Play,
                tip("Continue", debug_keys::CONTINUE),
                cont,
                paused.then_some(p.success),
                || Box::new(DebugContinue),
                cx,
            ))
            .child(tool(
                "dbg-pause",
                IconName::Pause,
                tip("Pause", debug_keys::PAUSE),
                pause,
                None,
                || Box::new(DebugPause),
                cx,
            ))
            .child(tool(
                "dbg-stop",
                IconName::Square,
                tip("Stop", debug_keys::STOP),
                stop,
                running.then_some(p.danger),
                || Box::new(DebugStop),
                cx,
            ))
            .child(divider(cx))
            .child(tool(
                "dbg-step-over",
                Lucide::RedoDot,
                tip("Step Over", debug_keys::STEP_OVER),
                need(Feature::Step),
                None,
                || Box::new(DebugStepOver),
                cx,
            ))
            .child(tool(
                "dbg-step-into",
                Lucide::ArrowDownToLine,
                tip("Step Into", debug_keys::STEP_INTO),
                need(Feature::Step),
                None,
                || Box::new(DebugStepInto),
                cx,
            ))
            .child(tool(
                "dbg-step-out",
                Lucide::ArrowUpFromLine,
                tip("Step Out", debug_keys::STEP_OUT),
                need(Feature::Step),
                None,
                || Box::new(DebugStepOut),
                cx,
            ))
            .child(tool(
                "dbg-run-to-cursor",
                Lucide::TextCursor,
                tip("Run to Cursor", debug_keys::RUN_TO_CURSOR),
                need(Feature::RunToCursor),
                None,
                || Box::new(DebugRunToCursor),
                cx,
            ))
            .child(divider(cx))
            .child(tool(
                "dbg-resume-all",
                Lucide::FastForward,
                tip("Resume All Processes", ""),
                if n > 0 {
                    Ok(())
                } else {
                    Err("nothing is paused")
                },
                None,
                || Box::new(DebugResumeAll),
                cx,
            ))
            .child(tool(
                "dbg-detach",
                Lucide::Unplug,
                tip("Detach (everyone resumes, the app keeps running)", ""),
                detach,
                None,
                || Box::new(DebugDetach),
                cx,
            ))
            .child(divider(cx))
            .child(self.raise_toggle(cx))
            .child(ui::spacer())
            .child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .truncate()
                    .child(status),
            )
    }

    /// The panel before or after a debug run: what to do next.
    fn idle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.service.read(cx);
        let p = design::colors(cx);
        let state = s.snap.state.clone();
        if matches!(state, LinkState::Attached { .. } | LinkState::Attaching) {
            return None;
        }
        let debug_button = |label: &'static str| {
            Button::new("dbg-start")
                .label(label)
                .primary()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.service.update(cx, |_, cx| cx.emit(DebugEvent::Start))
                }))
        };
        // Restricted Mode is known up front (ADR 1041): the idle panel offers the trust
        // action instead of a Debug button that a click would only refuse.
        let start = if s.trust.is_none()
            && s.root.is_some()
            && matches!(s.start, Start::Idle | Start::Untrusted)
        {
            &Start::Untrusted
        } else {
            &s.start
        };
        let (icon_name, title, body, action): (Icon, &str, String, Option<AnyElement>) =
            match (start, &state) {
                (Start::NeedsOtp(found), _) => (
                    Icon::new(IconName::TriangleAlert),
                    "The Debugger Needs OTP 29",
                    match found {
                        Some(v) => format!(
                            "This project uses OTP {v}. The debugger runs on OTP 29 or later; install it from the toolchain page, then Debug again."
                        ),
                        None => "The project's OTP version is not known yet. The debugger runs on OTP 29 or later.".to_owned(),
                    },
                    Some(
                        Button::new("dbg-toolchain")
                            .label("Open Toolchain…")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service.update(cx, |_, cx| cx.emit(DebugEvent::Toolchain))
                            }))
                            .into_any_element(),
                    ),
                ),
                (Start::NoToolchain(why), _) => (
                    Icon::new(IconName::TriangleAlert),
                    "The Toolchain Is Not Usable",
                    format!("{why}. The debugger runs on OTP 29 or later; set up a toolchain, then Debug again."),
                    Some(
                        Button::new("dbg-toolchain")
                            .label("Open Toolchain…")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service.update(cx, |_, cx| cx.emit(DebugEvent::Toolchain))
                            }))
                            .into_any_element(),
                    ),
                ),
                (Start::Untrusted, _) => (
                    Icon::new(IconName::TriangleAlert),
                    "Trust This Folder to Debug",
                    "Debugging runs the project's code. Trust the folder first."
                        .to_owned(),
                    Some(
                        Button::new("dbg-trust")
                            .label("Trust Folder…")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service.update(cx, |_, cx| cx.emit(DebugEvent::Trust))
                            }))
                            .into_any_element(),
                    ),
                ),
                (Start::RunningPlain(why), _) => {
                    let (title, body) = not_debuggable(why);
                    (Icon::new(Lucide::Bug), title, body, Some(restart_button(cx)))
                }
                (Start::Starting, _) if s.test_run.is_some() => (
                    Icon::new(IconName::LoaderCircle),
                    "Starting the Test with the Debugger",
                    format!(
                        "{}: mix test compiles and boots the VM with +D; the first test waits until your breakpoints are armed, in the test file and in the code it calls. ExUnit's timeouts are off (--trace).",
                        s.test_run.as_deref().unwrap_or("Debug test")
                    ),
                    None,
                ),
                (Start::Starting, _) => (
                    Icon::new(IconName::LoaderCircle),
                    "Starting the App with the Debugger",
                    "The VM compiles and boots, then the debugger attaches and arms your breakpoints."
                        .to_owned(),
                    None,
                ),
                (Start::Idle, LinkState::Lost(_) | LinkState::Detached) if s.test_run.is_some() => (
                    Icon::new(Lucide::BugPlay),
                    "The Test Run Ended",
                    format!(
                        "{}: its result is in the Tests view. Breakpoints are kept; debug it again, or debug another test from its gutter marker (right click, or {}) or the Tests view.",
                        s.test_run.as_deref().unwrap_or("Debug test"),
                        if cfg!(target_os = "macos") { "⌥ click" } else { "Alt+click" }
                    ),
                    Some(
                        Button::new("dbg-test-again")
                            .label("Debug Again")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service
                                    .update(cx, |_, cx| cx.emit(DebugEvent::DebugTestAgain))
                            }))
                            .into_any_element(),
                    ),
                ),
                (_, LinkState::Unavailable) => (
                    Icon::new(IconName::TriangleAlert),
                    "This VM Cannot Be Debugged",
                    "The debug engine needs OTP 29 or later and an emulator started with +D."
                        .to_owned(),
                    Some(restart_button(cx)),
                ),
                (_, LinkState::Busy { holder }) => (
                    Icon::new(IconName::TriangleAlert),
                    "Another Debugger Is Attached",
                    format!(
                        "The node's debugger slot is held{}. Detach it, then attach again.",
                        holder.as_deref().map(|h| format!(" by {h}")).unwrap_or_default()
                    ),
                    None,
                ),
                (_, LinkState::Detached) => (
                    Icon::new(Lucide::Unplug),
                    "Detached",
                    detached_body(&s.snap.left_instrumented),
                    Some(
                        Button::new("dbg-attach")
                            .label("Attach Again")
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.service.update(cx, |s, cx| s.attach(cx))
                            }))
                            .into_any_element(),
                    ),
                ),
                // An app started with Run (DBG-09; ADR 0919): Debug attaches to it as it
                // runs, or says why it cannot and offers the restart.
                (_, _) if s.running.is_some() => {
                    let r = s.running.as_ref().expect("checked");
                    match &r.attach {
                        Ok(()) => (
                            Icon::new(Lucide::BugPlay),
                            "The App Is Running",
                            format!(
                                "{} runs with the debugger engine on. Attach without a restart; only the process that hits a breakpoint pauses.",
                                r.command
                            ),
                            Some(debug_button("Attach Debugger").into_any_element()),
                        ),
                        Err(why) => {
                            let (title, body) = not_debuggable(why);
                            (Icon::new(Lucide::Bug), title, body, Some(restart_button(cx)))
                        }
                    }
                }
                _ => (
                    Icon::new(Lucide::BugPlay),
                    "Debug the App",
                    format!(
                        "Starts the app with the debugger attached (OTP 29+). Click the gutter to set breakpoints ({}); only the process that hits one pauses, and the rest of the app keeps serving.",
                        actions::shortcut_label(debug_keys::TOGGLE_BREAKPOINT)
                    ),
                    Some(debug_button("Debug").into_any_element()),
                ),
            };
        let bps = s.snap.breakpoints.len();
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(space::S2)
                .p(space::S6)
                .text_center()
                .child(icon_name.size(icon::LG).text_color(p.text_subtle))
                .child(
                    div()
                        .text_title()
                        .text_color(p.text)
                        .child(title.to_owned()),
                )
                .child(
                    div()
                        .max_w(rems(30.))
                        .text_ui()
                        .text_color(p.text_muted)
                        .child(body),
                )
                .when(bps > 0, |d| {
                    d.child(
                        div()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(match bps {
                                1 => "1 breakpoint set".to_owned(),
                                n => format!("{n} breakpoints set"),
                            }),
                    )
                })
                .children(action.map(|a| div().pt(space::S1).child(a)))
                .into_any_element(),
        )
    }

    fn column_header(title: &'static str, count: Option<usize>, cx: &App) -> Div {
        let p = design::colors(cx);
        div()
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S2)
            .text_label()
            .text_color(p.text_muted)
            .child(title)
            .children(
                count
                    .filter(|n| *n > 0)
                    .map(|n| ui::badge(n.to_string(), None, cx)),
            )
    }

    // ----------------------------------------------------------------------------------
    // Paused processes

    fn render_procs(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let snap = s.snap.clone();
        let now = now_ns();
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(pp) = snap.paused.get(ix) else { break };
            let h = pp.handle;
            let selected = s.sel == Some(h);
            let unseen = s.unseen.contains(&h.pid);
            let (label, pid) = process_label(pp);
            // The reason is the icon (and the tooltip); the line is the stack's first row.
            let detail = pp
                .timing
                .t_hit_ns
                .map(|t| present::elapsed_text(((now - t).max(0) / 1_000_000) as u64))
                .unwrap_or_default();
            let mq = pp.stop.paused.message_queue_len;
            let mfa = &pp.stop.paused.mfa;
            let at = present::function_label(
                pp.stop.text.get(mfa.module),
                pp.stop.text.get(mfa.function),
                mfa.arity,
            );
            let line = pp
                .stop
                .paused
                .line
                .map(|l| format!(", line {l}"))
                .unwrap_or_default();
            let since = if detail.is_empty() {
                String::new()
            } else {
                format!(" {detail} ago")
            };
            let mail = match mq {
                1 => "1 message waiting".to_owned(),
                n => format!("{n} messages waiting"),
            };
            let step = pp.stop.paused.step;
            let raise = super::beam::raise_text(pp);
            let why = match (step.map(|st| st.kind), &raise) {
                (Some(StepKind::Over), _) => "after Step Over".to_owned(),
                (Some(StepKind::Into), _) => "after Step Into".to_owned(),
                (Some(StepKind::Out), _) => "after Step Out".to_owned(),
                (Some(StepKind::RunTo), _) => "at the cursor (Run to Cursor)".to_owned(),
                (None, Some(_)) => "at a raise (Break on Raise)".to_owned(),
                (None, None) => "at a breakpoint".to_owned(),
            };
            let continued = step.is_some_and(|st| st.from.is_some());
            let via = if continued {
                "\nA Step Into continued here: this process handles the call"
            } else {
                ""
            };
            let raised = raise
                .as_deref()
                .map(|r| format!("\nIt is {r}; it can only continue"))
                .unwrap_or_default();
            let tip: SharedString =
                format!("{label} {pid}\nPaused {why} in {at}{line}{since}{raised}\n{mail}{via}")
                    .into();
            let weak = self.service.downgrade();
            out.push(
                div()
                    .id(("dbg-proc", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .when(selected, |d| d.bg(p.selected_inactive))
                    .when(!selected, |d| d.hover(|st| st.bg(p.hover)))
                    .child(
                        Icon::new(if step.is_some() {
                            Lucide::StepForward
                        } else if raise.is_some() {
                            Lucide::Zap
                        } else {
                            Lucide::CirclePause
                        })
                        .size(icon::SM)
                        .flex_none()
                        .text_color(if pp.resuming {
                            p.text_subtle
                        } else if step.is_some() {
                            p.info
                        } else if raise.is_some() {
                            p.danger
                        } else {
                            p.warning
                        }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text)
                            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(present::short_label(&label).to_owned()),
                    )
                    .when(continued, |d| d.child(ui::badge("from step", None, cx)))
                    .child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(detail),
                    )
                    .when(unseen, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .size(size::DOT)
                                .rounded(radius::FULL)
                                .bg(p.accent),
                        )
                    })
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |s, cx| s.select(h, cx)).ok();
                    })
                    .into_any_element(),
            );
        }
        out
    }

    // ----------------------------------------------------------------------------------
    // Call stack

    fn stack_rows(&self, cx: &App) -> (Vec<StackRow>, Vec<FrameClass>) {
        let s = self.service.read(cx);
        let Some(pp) = s.selected() else {
            return (Vec::new(), Vec::new());
        };
        let (set, text) = stack(pp);
        let root = s.root();
        let classes: Vec<FrameClass> = set
            .frames
            .iter()
            .map(|f| {
                present::frame_class(
                    f.file.map(|r| std::path::Path::new(text.get(r))),
                    text.get(f.mfa.module),
                    root,
                )
            })
            .collect();
        // The selected frame's group stays open.
        let mut open = s.open_groups.clone();
        let rows0 = present::stack_rows(&classes, &open);
        for r in &rows0 {
            if let StackRow::Group { first, len, .. } = r
                && (*first..first + len).contains(&s.frame)
            {
                open.push(*first);
            }
        }
        (present::stack_rows(&classes, &open), classes)
    }

    fn render_frames(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let (rows, classes) = self.stack_rows(cx);
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let Some(pp) = s.selected() else {
            return Vec::new();
        };
        let (set, text) = stack(pp);
        let root = s.root().map(std::path::Path::to_path_buf);
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = rows.get(ix) else { break };
            let weak = self.service.downgrade();
            match row {
                StackRow::Group { first, len, label } => {
                    let first = *first;
                    out.push(
                        div()
                            .id(("dbg-frame", ix))
                            .h(size::ROW)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(space::S1)
                            .px(space::S2)
                            .rounded(radius::SM)
                            .cursor_pointer()
                            .text_color(p.text_muted)
                            .hover(|st| st.bg(p.hover))
                            .child(
                                div().w(CHEVRON_W).flex_none().child(
                                    Icon::new(IconName::ChevronRight)
                                        .xsmall()
                                        .text_color(p.text_muted),
                                ),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .italic()
                                    .child(format!("{len} frames in {label}")),
                            )
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |s, cx| s.toggle_group(first, cx)).ok();
                            })
                            .into_any_element(),
                    );
                }
                StackRow::Frame(i) => {
                    let i = *i;
                    let Some(f) = set.frames.get(i) else { continue };
                    let class = &classes[i];
                    let library = class.is_library();
                    let selected = s.frame == i;
                    let fname = text.get(f.mfa.function);
                    let (func, module) =
                        present::function_parts(text.get(f.mfa.module), fname, f.mfa.arity);
                    // Compiler-generated, or defined by a macro (`use`, `plug`, DBG-05's
                    // `generated`, with the macro and its call line).
                    let by_macro = f.generated.map(|g| {
                        let at = g
                            .line
                            .map(|l| format!(", called at line {l}"))
                            .unwrap_or_default();
                        format!(
                            "\nDefined by the {} macro{at}",
                            present::module_name(text.get(g.macro_module))
                        )
                    });
                    let generated = present::is_generated(fname, f.line) || by_macro.is_some();
                    let loc = match (f.file, f.line) {
                        (Some(file), Some(l)) => format!(
                            "{}:{l}",
                            std::path::Path::new(text.get(file))
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ),
                        (_, Some(l)) => format!("line {l}"),
                        _ => String::new(),
                    };
                    let path_tip: SharedString = f
                        .file
                        .map(|r| {
                            present::short_path(std::path::Path::new(text.get(r)), root.as_deref())
                        })
                        .unwrap_or_else(|| "no source file".to_owned())
                        .into();
                    let path_tip: SharedString = match by_macro {
                        Some(m) => format!("{path_tip}{m}").into(),
                        None => path_tip,
                    };
                    let in_group = i > 0 && library;
                    out.push(
                        div()
                            .id(("dbg-frame", ix))
                            .h(size::ROW)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(space::S1)
                            .px(space::S2)
                            .rounded(radius::SM)
                            .cursor_pointer()
                            .when(selected, |d| d.bg(p.selected_inactive))
                            .when(!selected, |d| d.hover(|st| st.bg(p.hover)))
                            .child(div().w(CHEVRON_W).flex_none().when(i == 0, |d| {
                                d.child(Icon::new(Lucide::CircleDot).xsmall().text_color(p.accent))
                            }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .items_baseline()
                                    .gap(space::S1_5)
                                    .overflow_hidden()
                                    .when(in_group, |d| d.pl(space::S2))
                                    .child(
                                        div()
                                            .flex_none()
                                            .max_w_full()
                                            .truncate()
                                            .text_color(if library { p.text_muted } else { p.text })
                                            .when(!library, |d| d.font_weight(FontWeight::MEDIUM))
                                            .child(func),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_small()
                                            .text_color(p.text_muted)
                                            .child(module),
                                    ),
                            )
                            .when(generated, |d| d.child(ui::badge("generated", None, cx)))
                            .when(!library || selected, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_small()
                                        .text_color(p.text_muted)
                                        .child(loc),
                                )
                            })
                            .tooltip(move |window, cx| {
                                Tooltip::new(path_tip.clone()).build(window, cx)
                            })
                            .on_click(move |_, _, cx| {
                                weak.update(cx, |s, cx| s.select_frame(i, cx)).ok();
                            })
                            .into_any_element(),
                    );
                }
            }
        }
        out
    }

    // ----------------------------------------------------------------------------------
    // Variables

    fn render_vars(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let t = &s.tree;
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(&n) = t.rows.get(ix) else { break };
            let node = &t.nodes[n as usize];
            let expandable = t.expandable(n);
            let name: SharedString = match (&node.key, node.index) {
                (Some(k), _) => k.to_string().into(),
                (None, Some(i)) => format!("[{i}]").into(),
                _ => SharedString::default(),
            };
            let value = t.value(n);
            // One line: the row shows the start; the tooltip the whole preview.
            let shown: SharedString = value
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .into();
            let summary = t.summary(n);
            let more = node.more;
            let rebound = node.rebound;
            // DBG-05: earlier values of a rebound name, and a macro's own variable.
            let history: Vec<String> = node
                .about
                .as_ref()
                .map(|a| {
                    a.history
                        .iter()
                        .map(|h| h.split_whitespace().collect::<Vec<_>>().join(" "))
                        .collect()
                })
                .unwrap_or_default();
            let from_macro: Option<SharedString> = node
                .about
                .as_ref()
                .and_then(|a| a.from_macro.as_deref())
                .map(|m| m.to_owned().into());
            // DBG-06: a pipeline stage's value, named by its stage.
            let stage = node.about.as_ref().and_then(|a| a.stage.clone());
            let open = node.open;
            let depth = node.depth as f32;
            let full: SharedString = if super::value::is_cut(value) {
                format!("{value}\n\nThe engine cuts previews at 480 bytes; expand to see the parts it sent.").into()
            } else {
                value.to_owned().into()
            };
            let kind_color = match node.kind {
                Kind::String | Kind::Charlist => p.success,
                Kind::Number => p.info,
                Kind::Atom => p.link,
                _ => p.text,
            };
            let weak = self.service.downgrade();
            out.push(
                div()
                    .id(("dbg-var", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .pl(space::S1)
                    .pr(space::S2)
                    .rounded(radius::SM)
                    .hover(|st| st.bg(p.hover))
                    .when(expandable, |d| d.cursor_pointer())
                    .when(depth > 0., |d| d.child(div().flex_none().w(INDENT * depth)))
                    .child(div().w(CHEVRON_W).flex_none().when(expandable, |d| {
                        d.child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(p.text_muted),
                        )
                    }))
                    .when(stage.is_none(), |d| {
                        d.child(div().flex_none().text_color(p.text).child(name.clone()))
                    })
                    .when_some(stage, |d, st| {
                        let tip = stage_tip(&st);
                        d.when(st.first, |d| d.border_t_1().border_color(p.border))
                            .child(
                                div()
                                    .id(("dbg-var-stage", ix))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(space::S1)
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_color(p.accent)
                                            .child(if st.index == 0 { "  " } else { "|>" }),
                                    )
                                    .child(div().text_color(p.text).child(SharedString::from(
                                        super::value::stage_label(&st.label).to_owned(),
                                    )))
                                    .children(st.line.map(|l| {
                                        div()
                                            .text_small()
                                            .text_color(p.text_muted)
                                            .child(format!(":{l}"))
                                    }))
                                    .tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    }),
                            )
                    })
                    .when_some(from_macro, |d, m| {
                        let tip: SharedString = format!(
                            "Bound by the {m} macro. It is the macro's own variable (hygiene), \
                             not one of yours with the same name."
                        )
                        .into();
                        d.child(
                            div()
                                .id(("dbg-var-macro", ix))
                                .child(ui::badge(format!("from {m}"), None, cx))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                }),
                        )
                    })
                    .when(rebound > 0, |d| {
                        let mut tip = match rebound {
                            1 => {
                                "Rebound once before this line; this is the latest value".to_owned()
                            }
                            r => format!(
                                "Rebound {r} times before this line; this is the latest value"
                            ),
                        };
                        if !history.is_empty() {
                            tip.push_str("\n\nEarlier, newest first:");
                            for h in &history {
                                tip.push_str("\n  ");
                                tip.push_str(h);
                            }
                        }
                        let tip: SharedString = tip.into();
                        d.child(
                            div()
                                .id(("dbg-var-rebound", ix))
                                .child(ui::badge(format!("↻{rebound}"), None, cx))
                                .tooltip(move |window, cx| {
                                    Tooltip::new(tip.clone()).build(window, cx)
                                }),
                        )
                    })
                    .child(div().flex_none().text_color(p.text_muted).child("="))
                    .child(
                        div()
                            .id(("dbg-var-value", ix))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(kind_color)
                            .child(shown)
                            .tooltip(move |window, cx| {
                                Tooltip::new(full.clone()).build(window, cx)
                            }),
                    )
                    .when(open && more > 0, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(format!("+{more} not in preview")),
                        )
                    })
                    .children(summary.map(|sm| {
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(sm)
                    }))
                    .on_click(move |_, _, cx| {
                        if expandable {
                            weak.update(cx, |s, cx| s.toggle_var(n, cx)).ok();
                        }
                    })
                    .into_any_element(),
            );
        }
        out
    }

    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let s = self.service.read(cx);
        let p = design::colors(cx);
        let cur = s.tab;
        let attached = s.attached();
        // Seven tabs do not fit a narrow column: the strip scrolls sideways, keeps the
        // selected tab in view, and a menu at its end lists every tab (ADR 1042).
        if self.tab_shown.replace(Some(cur)) != Some(cur)
            && let Some(i) = Tab::ALL.iter().position(|t| *t == cur)
        {
            self.tab_scroll.scroll_to_item(i);
        }
        let mut strip = div()
            .id("dbg-tab-strip")
            .h_full()
            .flex_1()
            .min_w_0()
            .flex()
            .items_end()
            .overflow_x_scroll()
            .track_scroll(&self.tab_scroll)
            .gap(space::S3)
            .px(space::S2);
        for t in Tab::ALL {
            let supported = t.feature().is_none_or(|f| s.has(f));
            let active = t == cur;
            let weak = self.service.downgrade();
            let label: SharedString = match t {
                Tab::Breakpoints if !s.snap.breakpoints.is_empty() => {
                    format!("{} {}", t.title(), s.snap.breakpoints.len()).into()
                }
                Tab::Watches if !s.snap.watches.is_empty() => {
                    format!("{} {}", t.title(), s.snap.watches.len()).into()
                }
                _ => t.title().into(),
            };
            let tip: Option<SharedString> = (!supported).then(|| {
                if attached {
                    "Not reported by the attached debug engine yet".into()
                } else {
                    "Available while debugging, when the engine reports it".into()
                }
            });
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("dbg-tab-{}", t.title())))
                    .h_full()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .border_b(size::INDICATOR)
                    .border_color(if active {
                        p.accent
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .text_color(if active {
                        p.text
                    } else if supported {
                        p.text_muted
                    } else {
                        p.text_subtle
                    })
                    .hover(|st| st.text_color(p.text))
                    .child(label)
                    .when_some(tip, |d, tip| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |s, cx| s.set_tab(t, cx)).ok();
                    }),
            );
        }
        let cut = self.tabs_cut.get();
        // After the strip's layout: does it overflow? A change redraws once.
        let check = {
            let (handle, flag, panel) = (
                self.tab_scroll.clone(),
                self.tabs_cut.clone(),
                cx.entity().downgrade(),
            );
            canvas(
                move |_, window, _| {
                    let now = handle.max_offset().x > Pixels::ZERO;
                    if flag.replace(now) != now {
                        // Redraw once on the next frame (ADR 1040's note).
                        let panel = panel.clone();
                        window.on_next_frame(move |_, cx| {
                            panel.update(cx, |_, cx| cx.notify()).ok();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_0()
        };
        let weak = self.service.downgrade();
        div()
            .relative()
            .h(size::ROW + space::S1)
            .flex_none()
            .flex()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .child(strip)
            .child(check)
            .when(cut, |d| {
                d.child(
                    div()
                        .flex_none()
                        .h_full()
                        .flex()
                        .items_center()
                        .px(space::S1)
                        .border_l_1()
                        .border_color(p.border)
                        .child(
                            Button::new("dbg-tab-more")
                                .icon(IconName::ChevronDown)
                                .ghost()
                                .xsmall()
                                .tooltip("All Debugger Tabs")
                                .dropdown_menu(move |mut menu, _, _| {
                                    for t in Tab::ALL {
                                        let w = weak.clone();
                                        menu =
                                            menu.item(
                                                gpui_kit::component::menu::PopupMenuItem::new(
                                                    t.title(),
                                                )
                                                .checked(t == cur)
                                                .on_click(move |_, _, cx| {
                                                    w.update(cx, |s, cx| s.set_tab(t, cx)).ok();
                                                }),
                                            );
                                    }
                                    menu
                                }),
                        ),
                )
            })
    }

    /// A tab body's empty state, fitted to its box (DBG-14, ADR 0763): the full one when it
    /// fits, else one row (the title and `short`, the text in its tooltip), so a short panel
    /// never draws it over the fields below. Both
    /// heights come from the last layout; a change that flips the choice redraws once.
    fn fitted_empty(
        &self,
        icon_name: Icon,
        title: &str,
        body: &str,
        short: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let fit = self.empty_fit.clone();
        let full = fit.full();
        let panel = cx.entity().downgrade();
        // Notified after this frame when the choice the new heights give differs.
        let watch = move |fit: &EmptyFit, cx: &mut App| {
            if fit.full() != full {
                let panel = panel.clone();
                cx.defer(move |cx| {
                    panel.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        };
        let space = {
            let (fit, watch) = (fit.clone(), watch.clone());
            canvas(
                move |bounds, _, cx| {
                    fit.space.set(bounds.size.height);
                    watch(&fit, cx);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        let content = if full {
            let need = canvas(
                move |bounds, _, cx| {
                    fit.need.set(bounds.size.height);
                    watch(&fit, cx);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full();
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .child(
                    ui::empty_state_content(icon_name, title.to_owned(), body.to_owned(), cx)
                        .relative()
                        .flex_none()
                        .child(need),
                )
                .into_any_element()
        } else {
            let tip: SharedString = format!("{title}\n\n{body}").into();
            ui::empty_state_row(icon_name, title.to_owned(), short.to_owned(), cx)
                .id("dbg-empty-row")
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .into_any_element()
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(space)
            .child(content)
            .into_any_element()
    }

    fn tab_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let tab = self.service.read(cx).tab;
        if let Some(body) = self.beam_tab_body(tab, cx) {
            return body;
        }
        let s = self.service.read(cx);
        match tab {
            Tab::Variables => {
                if s.selected().is_none() {
                    return self.fitted_empty(
                        Icon::new(Lucide::Variable),
                        "No Process Selected",
                        "Variables of the selected frame show here, named as in your code.",
                        "Select a paused process",
                        cx,
                    );
                }
                if s.loading_vars() {
                    return self.fitted_empty(
                        Icon::new(IconName::LoaderCircle),
                        "Reading Variables…",
                        "Asked the paused process's frame for its variables.",
                        "Asked the frame",
                        cx,
                    );
                }
                if s.tree.rows.is_empty() {
                    return self.fitted_empty(
                        Icon::new(Lucide::Variable),
                        "No Variables",
                        "This frame has no bound variables at this line.",
                        "None bound at this line",
                        cx,
                    );
                }
                let n = s.tree.rows.len();
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("dbg-vars", n, cx.processor(Self::render_vars))
                            .size_full()
                            .p(space::S1)
                            .track_scroll(&self.vars),
                    )
                    .into_any_element()
            }
            Tab::Breakpoints => {
                let n = s.snap.breakpoints.len();
                if n == 0 {
                    return self.fitted_empty(
                        Icon::new(Lucide::CircleDot),
                        "No Breakpoints",
                        "Click the gutter beside a line number to set one.",
                        "Click the gutter to set one",
                        cx,
                    );
                }
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("dbg-bps", n, cx.processor(Self::render_bps))
                            .size_full()
                            .p(space::S1)
                            .track_scroll(&self.bps),
                    )
                    .into_any_element()
            }
            Tab::Watches => self.watches_body(cx),
            Tab::Console => self.console_body(cx),
            Tab::Mailbox => self.fitted_empty(
                Icon::new(IconName::Inbox),
                "Mailbox",
                "Messages waiting for the paused process, with their senders, plus its links and monitors. Available while debugging, when the engine reports it.",
                "Available while debugging",
                cx,
            ),
            Tab::Callers => self.fitted_empty(
                Icon::new(Lucide::PhoneIncoming),
                "Waiting Callers",
                "Processes blocked in a call to the paused process, and how long until their call times out. Available while debugging, when the engine reports it.",
                "Available while debugging",
                cx,
            ),
            Tab::History => self.fitted_empty(
                Icon::new(Lucide::Clock),
                "Call History",
                "The calls and returns that led to this stop. Available while debugging, when the engine records them.",
                "Available while debugging",
                cx,
            ),
        }
    }

    fn render_bps(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let snap = s.snap.clone();
        let root = s.root().map(std::path::Path::to_path_buf);
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(b) = snap.breakpoints.get(ix) else {
                break;
            };
            let mark = gutter::breakpoint_mark(b);
            let (path, color) = mark.icon(cx);
            let file = snap.file(b.file).to_path_buf();
            let line = b.line;
            let where_: String = format!("{}:{line}", present::short_path(&file, root.as_deref()));
            let tip: SharedString = gutter::tooltip(&snap, &file, line)
                .unwrap_or_default()
                .into();
            let func = b
                .function
                .as_ref()
                .map(|(f, a)| present::function_label(snap.module(b.module), f, *a))
                .unwrap_or_else(|| present::module_name(snap.module(b.module)).into_owned());
            let hits = b.hits;
            // Condition, hit count, log message (DBG-05), and the engine's latest error with
            // them: shown at the breakpoint, never swallowed (ADR 0574).
            let opts: Option<SharedString> = super::console::describe(&b.options).map(Into::into);
            let err: Option<SharedString> = b
                .report
                .last_error
                .as_deref()
                .map(|e| e.lines().next().unwrap_or_default().to_owned().into());
            let logged = b.report.logged;
            let weak = self.service.downgrade();
            let (f2, l2) = (file.clone(), line);
            out.push(
                div()
                    .id(("dbg-bp", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .hover(|st| st.bg(p.hover))
                    .child(
                        Icon::empty()
                            .path(path)
                            .size(icon::SM)
                            .flex_none()
                            .text_color(color),
                    )
                    // A long location gives way from the middle of its path, so the file
                    // and line stay; the function takes what is left (ADR 1165).
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis_middle()
                            .text_color(p.text)
                            .child(where_),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(func),
                    )
                    .children(opts.map(|o| {
                        div()
                            .flex_none()
                            .max_w(EXPR_W)
                            .truncate()
                            .text_small()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_color(p.text_muted)
                            .child(o)
                    }))
                    .children(err.map(|e| {
                        div()
                            .flex_none()
                            .max_w(EXPR_W)
                            .flex()
                            .items_center()
                            .gap(space::S1)
                            .text_small()
                            .text_color(p.danger)
                            .child(Icon::new(IconName::TriangleAlert).size(icon::XS))
                            .child(div().truncate().child(e))
                    }))
                    .when(logged > 0, |d| {
                        d.child(ui::badge(format!("{logged} logged"), None, cx))
                    })
                    .when(hits > 0, |d| {
                        d.child(ui::badge(format!("{hits} hits"), None, cx))
                    })
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, _, cx| {
                        weak.update(cx, |_, cx| {
                            cx.emit(DebugEvent::Open(super::FrameSource {
                                file: Some(f2.clone()),
                                line: Some(l2),
                                module: String::new(),
                                function: None,
                            }))
                        })
                        .ok();
                    })
                    .into_any_element(),
            );
        }
        out
    }

    /// The evaluate line under the tabs (DBG-05): the expression field, which evaluates in
    /// the selected frame on Enter and shows the Console tab with the answer.
    fn console(&mut self, cx: &mut Context<Self>) -> Div {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let blocked = s.eval_blocked();
        let paused = s.selected().is_some();
        let n = s.console.entries.len();
        let on_console = s.tab == Tab::Console;
        let text: Option<&'static str> = match (blocked, paused) {
            (Some(why), _) => Some(why),
            (None, false) => Some("Evaluate in frame: select a paused process"),
            (None, true) => None,
        };
        div()
            .flex_none()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .px(space::S2)
                    .py(space::S1)
                    .child(match text {
                        None => div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                Input::new(&self.eval_input)
                                    .small()
                                    .prefix(Icon::new(IconName::ChevronRight).xsmall()),
                            )
                            .into_any_element(),
                        Some(why) => div()
                            .flex_1()
                            .min_w_0()
                            .h(size::ROW)
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .px(space::S2)
                            .rounded(radius::MD)
                            .border_1()
                            .border_color(p.border)
                            .bg(p.inset)
                            .text_color(p.text_subtle)
                            .child(Icon::new(IconName::ChevronRight).xsmall())
                            .child(div().truncate().child(why))
                            .into_any_element(),
                    })
                    .when(on_console && n > 0, |d| {
                        let service = self.service.downgrade();
                        d.child(
                            ui::icon_button(
                                "dbg-console-clear",
                                Lucide::Trash,
                                "Clear the console",
                                cx,
                            )
                            .on_click(move |_, _, cx| {
                                service.update(cx, |s, cx| s.clear_console(cx)).ok();
                            }),
                        )
                    }),
            )
    }

    /// The Console tab (DBG-05): every evaluation and log point message, newest last.
    fn console_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.service.read(cx);
        let entries = s.console.entries.len();
        // An opened result adds its rows below its entry (DBG-13).
        let n = entries
            + s.console
                .entries
                .iter()
                .map(|e| console_key(e).map_or(0, |k| s.values.rows(k)))
                .sum::<usize>();
        let version = s.console.version;
        if entries == 0 {
            return self.fitted_empty(
                Icon::new(IconName::SquareTerminal),
                "Console",
                "Expressions you evaluate below, with their results, and the messages of log \
                 points (right-click a breakpoint to add one).",
                "Evaluate an expression below",
                cx,
            );
        }
        if version != self.transcript_seen {
            self.transcript_seen = version;
            self.transcript
                .scroll_to_item(n - 1, ScrollStrategy::Bottom);
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                uniform_list("dbg-console", n, cx.processor(Self::render_transcript))
                    .size_full()
                    .p(space::S1)
                    .track_scroll(&self.transcript),
            )
            .into_any_element()
    }

    fn render_transcript(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service.read(cx);
        let mut out = Vec::with_capacity(range.len());
        let subs: Vec<usize> = s
            .console
            .entries
            .iter()
            .map(|e| console_key(e).map_or(0, |k| s.values.rows(k)))
            .collect();
        for ix in range {
            let Some((item, sub)) = result_tree::locate(subs.iter().copied(), ix) else {
                break;
            };
            let Some(e) = s.console.entries.get(item) else {
                break;
            };
            match (sub, console_key(e)) {
                (Some(sub), Some(key)) => {
                    if let Some(row) = s.values.row(key, sub) {
                        out.push(self.value_sub_row("dbg-console-sub", ix, key, sub, row, cx));
                    }
                }
                _ => out.push(self.entry_row(ix, e, cx)),
            }
        }
        out
    }

    /// A row below an opened console result or watch value (DBG-13): its label and value,
    /// a chevron when it opens, and "… N more" or a cut part fetched on click.
    fn value_sub_row(
        &self,
        id: &'static str,
        ix: usize,
        key: ValueKey,
        sub: usize,
        row: result_tree::SubRow,
        cx: &App,
    ) -> AnyElement {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let depth = row.depth as f32;
        let clickable = row.expandable || row.fetchable;
        let color = match (&row.error, row.fetchable) {
            (Some(_), _) => p.warning,
            (None, true) => p.link,
            (None, false) => p.text,
        };
        let tip: SharedString = match (&row.error, row.fetchable, row.loading) {
            (Some(e), _, _) => format!("{}\n\n{e}", row.text).into(),
            (None, _, true) => "Loading from the paused process…".into(),
            (None, true, false) => format!(
                "{}\n\nThe answer carried a bounded copy; click to load this part from the \
                 paused process",
                row.text
            )
            .into(),
            (None, false, false) => row.text.clone().into(),
        };
        let weak = self.service.downgrade();
        div()
            .id((id, ix))
            .h(size::ROW)
            .w_full()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S1)
            .rounded(radius::SM)
            .hover(|st| st.bg(p.hover))
            .when(clickable, |d| d.cursor_pointer())
            .child(div().flex_none().w(INDENT * depth))
            .child(div().w(CHEVRON_W).flex_none().when(row.expandable, |d| {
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono)
                    .text_color(color)
                    .child(row.text),
            )
            .when(row.loading, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_small()
                        .text_color(p.text_subtle)
                        .child("loading…"),
                )
            })
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .when(clickable, |d| {
                d.on_click(move |_, _, cx| {
                    weak.update(cx, |s, cx| s.value_row_click(key, sub, cx))
                        .ok();
                })
            })
            .into_any_element()
    }

    /// One console entry: `expr = value  in Process`, or a log point's message.
    fn entry_row(&self, ix: usize, e: &Entry, cx: &App) -> AnyElement {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let row = div()
            .id(("dbg-console-row", ix))
            .h(size::ROW)
            .w_full()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S1)
            .rounded(radius::SM)
            .hover(|st| st.bg(p.hover));
        let el = match e {
            Entry::Eval {
                handle,
                id,
                expr,
                context,
                outcome,
                result,
            } => {
                let (shown, color, tip) = outcome_text(outcome, &p);
                let s = self.service.read(cx);
                // Where it ran, when that is not the selected process's top frame.
                let other = s.sel != Some(*handle) || context.contains(" · ");
                let key = ValueKey::Eval(*handle, *id);
                let opens = result.as_deref().is_some_and(result_tree::expandable);
                let open = opens && s.values.is_open(key);
                let tip: SharedString = format!("{expr}\n\n{tip}\n\nIn {context}").into();
                let weak = self.service.downgrade();
                row.when(opens, |d| {
                    d.cursor_pointer().on_click(move |_, _, cx| {
                        weak.update(cx, |s, cx| s.toggle_value(key, cx)).ok();
                    })
                })
                .child(
                    Icon::new(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                    .size(icon::XS)
                    .flex_none()
                    .text_color(if opens {
                        p.text_muted
                    } else {
                        p.text_subtle
                    }),
                )
                .child(
                    div()
                        .flex_none()
                        .max_w(EXPR_W)
                        .truncate()
                        .font_family(mono.clone())
                        .text_color(p.text_muted)
                        .child(expr.clone()),
                )
                .child(div().flex_none().text_color(p.text_subtle).child("="))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono)
                        .text_color(color)
                        .child(shown),
                )
                .when(other, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_subtle)
                            .child(context.clone()),
                    )
                })
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            }
            Entry::Log { at, who, message } => {
                let tip: SharedString = format!("Log point at {at}, in {who}\n\n{message}").into();
                row.child(
                    Icon::new(Lucide::Diamond)
                        .size(icon::XS)
                        .flex_none()
                        .text_color(p.info),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono)
                        .text_color(p.text)
                        .child(message.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .text_small()
                        .text_color(p.text_subtle)
                        .child(at.clone()),
                )
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            }
        };
        el.into_any_element()
    }

    /// The Watches tab (DBG-05): each watch's value in the selected process at this stop,
    /// and the field that adds one.
    fn watches_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let watches = s.snap.watches.len();
        let n = watches + watch_subs(s).iter().sum::<usize>();
        let why = s.eval_blocked();
        let list: AnyElement = if watches == 0 {
            self.fitted_empty(
                Icon::new(IconName::Eye),
                "No Watches",
                "Add an expression below: it is evaluated in the top frame of every process \
                 that pauses, without touching the process.",
                "Add an expression below",
                cx,
            )
        } else {
            // Clipped: in a short panel the rows scroll under their own edge, never over the
            // field below (DBG-14).
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .overflow_hidden()
                .child(
                    uniform_list("dbg-watches", n, cx.processor(Self::render_watches))
                        .size_full()
                        .p(space::S1)
                        .track_scroll(&self.watches),
                )
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().flex().flex_col().child(list))
            // The field under a divider: rows scroll under the line, not into the field.
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .border_t_1()
                    .border_color(p.border)
                    .pt(space::S1)
                    .children(why.map(|w| {
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .px(space::S2)
                            .pb(space::S1)
                            .text_small()
                            .text_color(p.text_muted)
                            .child(Icon::new(IconName::Info).size(icon::XS))
                            .child(div().flex_1().min_w_0().truncate().child(w))
                    }))
                    .child(
                        div().px(space::S2).pb(space::S1).child(
                            Input::new(&self.watch_input)
                                .small()
                                .prefix(Icon::new(IconName::Plus).xsmall()),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_watches(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service.read(cx);
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let paused = s.selected().is_some();
        let mut out = Vec::with_capacity(range.len());
        let subs = watch_subs(s);
        for ix in range {
            let Some((item, sub)) = result_tree::locate(subs.iter().copied(), ix) else {
                break;
            };
            let Some(w) = s.snap.watches.get(item) else {
                break;
            };
            let id = w.id;
            let key = s.sel.map(|h| ValueKey::Watch(h, id));
            if let (Some(sub), Some(key)) = (sub, key) {
                if let Some(row) = s.values.row(key, sub) {
                    out.push(self.value_sub_row("dbg-watch-sub", ix, key, sub, row, cx));
                }
                continue;
            }
            let opens = key
                .and_then(|k| s.value_result(k))
                .is_some_and(|r| result_tree::expandable(&r));
            let open = opens && key.is_some_and(|k| s.values.is_open(k));
            let (shown, color, tip): (SharedString, Hsla, SharedString) = match s.watch_value(id) {
                Some(o) => outcome_text(&o, &p),
                None if paused => (
                    "not evaluated at this stop".into(),
                    p.text_subtle,
                    "Watches are evaluated in the top frame when a process pauses; this one \
                         was added after the stop, or evaluation is off."
                        .into(),
                ),
                None => (
                    "—".into(),
                    p.text_subtle,
                    "Select a paused process to see its value.".into(),
                ),
            };
            let expr: SharedString = w.expr.to_string().into();
            let tip: SharedString = format!("{expr}\n\n{tip}").into();
            let weak = self.service.downgrade();
            let toggle = self.service.downgrade();
            out.push(
                div()
                    .id(("dbg-watch", ix))
                    .group("dbg-watch")
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1)
                    .px(space::S1)
                    .rounded(radius::SM)
                    .hover(|st| st.bg(p.hover))
                    .when_some(key.filter(|_| opens), |d, key| {
                        d.cursor_pointer().on_click(move |_, _, cx| {
                            toggle.update(cx, |s, cx| s.toggle_value(key, cx)).ok();
                        })
                    })
                    .child(div().w(CHEVRON_W).flex_none().when(opens, |d| {
                        d.child(
                            Icon::new(if open {
                                IconName::ChevronDown
                            } else {
                                IconName::ChevronRight
                            })
                            .xsmall()
                            .text_color(p.text_muted),
                        )
                    }))
                    .child(
                        div()
                            .flex_none()
                            .max_w(EXPR_W)
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.text)
                            .child(expr),
                    )
                    .child(div().flex_none().text_color(p.text_muted).child("="))
                    .child(
                        div()
                            .id(("dbg-watch-value", ix))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(color)
                            .child(shown)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .invisible()
                            .group_hover("dbg-watch", |st| st.visible())
                            .child(
                                ui::icon_button(
                                    ("dbg-watch-remove", ix),
                                    IconName::Close,
                                    "Remove the watch",
                                    cx,
                                )
                                .on_click(move |_, _, cx| {
                                    // Not a click on the row (which opens the value).
                                    cx.stop_propagation();
                                    weak.update(cx, |s, cx| s.remove_watch(id, cx)).ok();
                                }),
                            ),
                    )
                    .into_any_element(),
            );
        }
        out
    }
}

/// The tree key of a console entry that can show one.
/// A pipeline stage row's tooltip (DBG-06): which value of which pipeline it is.
fn stage_tip(st: &super::value::StageAbout) -> SharedString {
    let at = |l: Option<u32>| l.map(|l| format!(" on line {l}")).unwrap_or_default();
    let what = if st.index == 0 {
        format!("The first value of the pipeline{}", at(st.head))
    } else {
        format!(
            "What stage {} of {} ({}{}) returned, in the pipeline{}",
            st.index,
            st.count,
            st.label,
            at(st.line),
            at(st.head)
        )
    };
    format!(
        "{what}.\n\nThe debugger keeps each stage's value for you; it is not a variable of \
         your code, so evaluations cannot name it."
    )
    .into()
}

fn console_key(e: &Entry) -> Option<ValueKey> {
    match e {
        Entry::Eval { handle, id, .. } => Some(ValueKey::Eval(*handle, *id)),
        Entry::Log { .. } => None,
    }
}

/// Rows below each watch: its open tree's, in the selected process.
fn watch_subs(s: &DebugService) -> Vec<usize> {
    s.snap
        .watches
        .iter()
        .map(|w| s.sel.map_or(0, |h| s.values.rows(ValueKey::Watch(h, w.id))))
        .collect()
}

/// The text, colour and tooltip of an evaluation's outcome.
fn outcome_text(o: &Outcome, p: &design::Palette) -> (SharedString, Hsla, SharedString) {
    match o {
        Outcome::Pending => ("…".into(), p.text_subtle, "Evaluating…".into()),
        Outcome::Value(v, us) => {
            let one: SharedString = v.split_whitespace().collect::<Vec<_>>().join(" ").into();
            (
                one,
                p.text,
                format!("{v}\n\nEvaluated in {}", present::micros(*us)).into(),
            )
        }
        Outcome::Error(e) => {
            let first: SharedString = e.lines().next().unwrap_or_default().to_owned().into();
            (first, p.danger, e.clone())
        }
        Outcome::Failed(e) => (e.clone(), p.warning, e.clone()),
    }
}

impl DebugPanel {
    /// The latest notification (a process that paused while another is selected; DBG-07's
    /// raise and crash events), for a few seconds; a click selects its process.
    fn notice_strip(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let p = *design::colors(cx);
        let n = self.service.read(cx).latest_notice()?.clone();
        let (glyph, color) = match n.kind {
            NoticeKind::Paused => (Icon::new(Lucide::CirclePause), p.info),
            NoticeKind::Raised => (Icon::new(Lucide::Zap), p.warning),
            NoticeKind::Crashed => (Icon::new(IconName::CircleX), p.danger),
        };
        let clickable = n.handle.is_some() || n.open.is_some() || n.crash.is_some();
        let service = self.service.downgrade();
        Some(
            div()
                .id("dbg-notice")
                .flex_none()
                .h(size::ROW)
                .px(space::S2)
                .flex()
                .items_center()
                .gap(space::S1_5)
                .border_t_1()
                .border_color(p.border)
                .text_small()
                .text_color(p.text_muted)
                .when(clickable, |d| d.cursor_pointer().hover(|st| st.bg(p.hover)))
                .child(glyph.size(icon::XS).text_color(color))
                .child(div().flex_1().min_w_0().truncate().child(n.text.clone()))
                .on_click(move |_, _, cx| {
                    if let Some(h) = n.handle {
                        service.update(cx, |s, cx| s.select(h, cx)).ok();
                        return;
                    }
                    service
                        .update(cx, |s, cx| {
                            if let Some(id) = n.crash {
                                s.show_crash(id, cx);
                            }
                            if let Some(src) = n.open.clone() {
                                cx.emit(DebugEvent::Open(src));
                            }
                        })
                        .ok();
                }),
        )
    }
}

impl Render for DebugPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = *design::colors(cx);
        let toolbar = self.toolbar(cx);
        let root = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(toolbar);
        if let Some(idle) = self.idle(cx) {
            return root.child(div().flex_1().min_h_0().child(idle));
        }
        let s = self.service.read(cx);
        let n_procs = s.snap.paused.len();
        let (rows, _) = self.stack_rows(cx);
        let n_frames = rows.len();
        let has_sel = s.selected().is_some();
        // While the selected process runs a step it is not paused: say so (DBG-04).
        let stack_hint: SharedString = match s.stepping_selected().map(|st| st.kind) {
            Some(StepKind::Over) => "Running Step Over: it pauses at the next line.".into(),
            Some(StepKind::Into) => "Running Step Into: it pauses in the call.".into(),
            Some(StepKind::Out) => "Running Step Out: it pauses in the caller.".into(),
            Some(StepKind::RunTo) => "Running to the cursor's line.".into(),
            None => "Select a paused process to see where it is.".into(),
        };
        let procs = div()
            .w(PROCS_W)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(p.border)
            .child(Self::column_header("Paused Processes", Some(n_procs), cx))
            .child(if n_procs == 0 {
                div()
                    .flex_1()
                    .min_h_0()
                    .p(space::S3)
                    .text_small()
                    .text_color(p.text_muted)
                    .child("Nothing is paused. The app is running; a process pauses when it reaches a breakpoint.")
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("dbg-procs", n_procs, cx.processor(Self::render_procs))
                            .size_full()
                            .p(space::S1)
                            .track_scroll(&self.procs),
                    )
                    .into_any_element()
            })
            .children(self.notice_strip(cx));
        let frames = div()
            .w(STACK_W)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(p.border)
            .child(Self::column_header("Call Stack", None, cx))
            .child(if !has_sel {
                div()
                    .flex_1()
                    .min_h_0()
                    .p(space::S3)
                    .text_small()
                    .text_color(p.text_muted)
                    .child(stack_hint)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list("dbg-frames", n_frames, cx.processor(Self::render_frames))
                            .size_full()
                            .p(space::S1)
                            .track_scroll(&self.frames),
                    )
                    .into_any_element()
            });
        let tabs = self.tabs(cx);
        let body = self.tab_body(cx);
        let console = self.console(cx);
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(tabs)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(body),
            )
            .child(console);
        root.child(
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .child(procs)
                .child(frames)
                .child(right),
        )
    }
}

/// The panel's Restart with Debugging button (DBG-09; ADR 0913): stops the app and starts
/// it again with `+D`, as the same kind of run.
fn restart_button(cx: &Context<DebugPanel>) -> AnyElement {
    Button::new("dbg-restart")
        .label("Restart with Debugging")
        .primary()
        .small()
        .on_click(cx.listener(|this, _, _, cx| {
            this.service
                .update(cx, |_, cx| cx.emit(DebugEvent::Restart))
        }))
        .into_any_element()
}

/// Why the running app cannot take the debugger, for the empty state (DBG-09; ADR 0913).
pub(crate) fn not_debuggable(why: &NotDebuggable) -> (&'static str, String) {
    let body = match why {
        NotDebuggable::Setting => {
            "Started without the debugger engine (Debugger on Launch is off). Restart with Debugging starts it again with +D; breakpoints are kept.".to_owned()
        }
        NotDebuggable::Plain => {
            "Started with Run Plain, which runs no IDE helper. Restart with Debugging starts it again with the helper and +D; breakpoints are kept.".to_owned()
        }
        NotDebuggable::Otp(v) => match v {
            Some(v) => format!(
                "It runs on OTP {v}; the debugger engine needs OTP 29 or later. Install OTP 29 from the toolchain page, then Restart with Debugging."
            ),
            None => "The debugger engine needs OTP 29 or later, and this app's OTP is not known.".to_owned(),
        },
        NotDebuggable::NoHelper => {
            "The IDE's helper is not connected to this VM. Restart with Debugging starts it again with the helper and +D; breakpoints are kept.".to_owned()
        }
        NotDebuggable::NoEngine => {
            "The VM has no debugger engine (the emulator did not take +D). Restart with Debugging starts it again with +D; breakpoints are kept.".to_owned()
        }
    };
    ("The App Runs Without the Debugger", body)
}

/// The Detached empty state's text: what the detach did, naming the modules it left
/// instrumented because a process still runs their original code (ADR 1310).
pub(crate) fn detached_body(left: &[Box<str>]) -> String {
    const SHOWN: usize = 3;
    if left.is_empty() {
        return "Every paused process resumed and the original modules are back. The app keeps running; breakpoints are kept."
            .to_owned();
    }
    let names: Vec<&str> = left
        .iter()
        .take(SHOWN)
        .map(|m| m.strip_prefix("Elixir.").unwrap_or(m))
        .collect();
    let mut list = names.join(", ");
    if left.len() > SHOWN {
        list.push_str(&format!(" and {} more", left.len() - SHOWN));
    }
    let (subject, verb) = if left.len() == 1 {
        ("its", "keeps")
    } else {
        ("their", "keep")
    };
    format!(
        "Every paused process resumed. {list} {verb} the debugger's copy for now: a process still runs {subject} original code, and the original comes back as soon as it leaves it (no process is stopped). The app keeps running; breakpoints are kept."
    )
}

#[cfg(test)]
mod tests {
    use super::{EmptyFit, detached_body};
    use gpui_kit::px;

    /// ADR 1310: the Detached state says the original modules are back only when they
    /// are, and names those a process still runs the original code of.
    #[test]
    fn detached_names_the_modules_left_instrumented() {
        assert!(detached_body(&[]).contains("the original modules are back"));
        let one = detached_body(&["Elixir.Shop.Worker".into()]);
        assert!(
            one.contains("Shop.Worker keeps the debugger's copy"),
            "{one}"
        );
        assert!(!one.contains("modules are back"), "{one}");
        let many: Vec<Box<str>> = ["A", "B", "C", "D", "E"]
            .iter()
            .map(|m| format!("Elixir.{m}").into())
            .collect();
        let text = detached_body(&many);
        assert!(text.contains("A, B, C and 2 more keep"), "{text}");
    }

    /// Unmeasured, the full empty state is drawn (and measured); then it stays only while
    /// its box holds it (DBG-14).
    #[test]
    fn empty_state_fits_its_box() {
        let fit = EmptyFit::default();
        assert!(fit.full(), "unmeasured: full");
        fit.need.set(px(180.));
        fit.space.set(px(40.));
        assert!(!fit.full(), "a short box: one row");
        fit.space.set(px(180.));
        assert!(fit.full(), "room for it: full");
    }
}
