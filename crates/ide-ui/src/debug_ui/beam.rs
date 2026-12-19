//! The BEAM-only debugger in the Debug view (DBG-07; ADR 0608): the Mailbox, Callers and
//! History tabs of the selected process, raise and crash notices, the crash report, and
//! the Break on Raise toggle.
//!
//! Everything here reads the snapshot's [`BeamState`](ide_debug::model::BeamState) and asks
//! the session for more with `try_send` commands: nothing waits for the VM. Data is asked
//! for only for what is on screen — the mailbox when the Mailbox tab shows a paused
//! process (once per stop, or on Refresh), callers once a second while the Callers tab
//! shows one, a history page once a second while the History tab shows a recorded
//! process. Lists are `uniform_list`s over rows built from the answer (≤ 500).

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_debug::decode::StopReason;
use ide_debug::decode::beam::{
    CallTimeout, CallerWire, CrashedMsg, HistoryEvent, HistoryKind, MessageKind, RaiseClass,
};
use ide_debug::decode::{Text, WirePid};
use ide_debug::features::Feature;
use ide_debug::model::{self, Paused, ProcessHandle};
use ide_debug::wire::BeamOptions;

use super::panel::DebugPanel;
use super::{DebugService, FrameSource, Notice, NoticeKind, Tab, present};
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

/// Messages asked per MAILBOX page.
const MAILBOX_PAGE: u32 = 200;
/// The Mailbox tab re-reads a queue of at most this many messages each second.
const MAILBOX_POLL_MAX: u64 = 1_000;
/// Events asked per HISTORY page.
const HISTORY_PAGE: u32 = 500;
/// How often the Mailbox, Callers and History tabs refresh while shown.
const POLL: Duration = Duration::from_secs(1);
/// Width of the index column of the mailbox and the kind column of the history.
const INDEX_W: Pixels = px(36.);
/// Width of a caller's time bar.
const BAR_W: Pixels = px(96.);
/// Indent per call depth in the history.
const DEPTH_INDENT: Pixels = px(10.);
/// Deepest indent drawn.
const MAX_DEPTH: u32 = 12;

/// The service's BEAM-only state.
#[derive(Default)]
pub struct BeamUi {
    /// The mailbox asked for: (process, its stop).
    mailbox_asked: Option<(ProcessHandle, usize)>,
    /// The poll of the Callers or History tab.
    poll: Option<Task<()>>,
    /// Beam notices already turned into notifications (the highest id).
    seen: u64,
    /// The process whose history the History tab shows when nothing paused is selected
    /// (the last one recorded).
    pub history_of: Option<ProcessHandle>,
    /// The crash report the History tab shows (a crash notice was opened).
    pub crash: Option<Arc<model::Notice>>,
}

/// The list scroll handles of the BEAM-only tabs.
pub struct Lists {
    mail: UniformListScrollHandle,
    callers: UniformListScrollHandle,
    history: UniformListScrollHandle,
}

impl Default for Lists {
    fn default() -> Self {
        Lists {
            mail: UniformListScrollHandle::new(),
            callers: UniformListScrollHandle::new(),
            history: UniformListScrollHandle::new(),
        }
    }
}

fn now_ns() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

fn pid_text(p: WirePid) -> String {
    present::pid_text(p.id, p.serial)
}

/// `KeyError` from `Elixir.KeyError`; an Erlang tag as `:badarg`.
fn kind_label(kind: &str) -> String {
    match kind.strip_prefix("Elixir.") {
        Some(k) => k.to_owned(),
        None => format!(":{kind}"),
    }
}

/// `KeyError: key :x not found`, `throw :neg`, `exit :shutdown`.
fn exception_line(
    class: RaiseClass,
    kind: Option<&str>,
    message: Option<&str>,
    preview: &str,
) -> String {
    match (class, kind, message) {
        (RaiseClass::Error, Some(k), Some(m)) => format!("{}: {m}", kind_label(k)),
        (RaiseClass::Error, Some(k), None) if k.starts_with("Elixir.") => {
            format!("{} {preview}", kind_label(k))
        }
        (RaiseClass::Error, _, _) => preview.to_owned(),
        (c, _, _) => format!("{} {preview}", c.name()),
    }
}

/// The first stack entry with a source line (the crash's own code), as a place to open.
fn crash_source(c: &CrashedMsg) -> Option<FrameSource> {
    let t = &c.text;
    let e = c
        .stack
        .iter()
        .find(|e| {
            e.line.is_some()
                && e.mfa
                    .is_some_and(|m| t.get(m.module).starts_with("Elixir."))
        })
        .or_else(|| c.stack.iter().find(|e| e.line.is_some()))?;
    let m = e.mfa?;
    Some(FrameSource {
        file: e.file.map(|f| std::path::PathBuf::from(t.get(f))),
        line: e.line,
        module: t.get(m.module).to_owned(),
        function: Some((t.get(m.function).to_owned(), m.arity)),
    })
}

fn process_name(
    t: &Text,
    name: Option<ide_debug::decode::TextRef>,
    initial: Option<ide_debug::decode::Mfa>,
    pid: WirePid,
) -> String {
    present::process_label(
        name.map(|r| t.get(r)),
        initial.map(|m| (t.get(m.module), t.get(m.function), m.arity)),
        pid.id,
        pid.serial,
    )
    .0
}

impl DebugService {
    /// Asks for what the shown BEAM-only tab needs; starts or stops its poll. Called after
    /// each snapshot, selection and tab change.
    pub(super) fn beam_sync(&mut self, cx: &mut Context<Self>) {
        let attached = self.attached();
        let sel = self
            .selected()
            .map(|p| (p.handle, Arc::as_ptr(&p.stop) as usize));
        match self.tab {
            Tab::Mailbox if attached && self.has(Feature::Mailbox) => {
                if let Some(key) = sel
                    && self.beam.mailbox_asked != Some(key)
                    && let Some(s) = &self.session
                {
                    self.beam.mailbox_asked = Some(key);
                    let r = s.mailbox(key.0, 0, MAILBOX_PAGE);
                    self.command(r, cx);
                }
                // Calls keep arriving while it is paused: refreshed each second.
                if sel.is_some() {
                    self.ensure_poll(cx);
                }
            }
            Tab::Callers if attached && self.has(Feature::Callers) && sel.is_some() => {
                self.ensure_poll(cx);
            }
            Tab::History
                if attached
                    && self.has(Feature::CallHistory)
                    && self.history_target().is_some() =>
            {
                self.ensure_poll(cx);
            }
            _ => self.beam.poll = None,
        }
    }

    /// The process the History tab shows: the selected paused one, else the last recorded.
    pub fn history_target(&self) -> Option<ProcessHandle> {
        match self.selected() {
            Some(p) => Some(p.handle),
            None => self.beam.history_of.filter(|h| h.link == self.snap.link),
        }
    }

    fn ensure_poll(&mut self, cx: &mut Context<Self>) {
        if self.beam.poll.is_some() {
            return;
        }
        self.poll_once(cx);
        self.beam.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let go = this
                    .update(cx, |this, cx| {
                        let on = this.beam.poll.is_some();
                        if on {
                            this.poll_once(cx);
                        }
                        on
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        }));
    }

    fn poll_once(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &self.session else { return };
        let r = match self.tab {
            // Re-read while the queue is short: a long one costs a copy in the VM, so it
            // waits for Refresh.
            Tab::Mailbox => match self.selected() {
                Some(p)
                    if self
                        .snap
                        .beam
                        .mailbox(p.handle.pid)
                        .is_none_or(|m| m.total <= MAILBOX_POLL_MAX) =>
                {
                    s.mailbox(p.handle, 0, MAILBOX_PAGE)
                }
                _ => return,
            },
            Tab::Callers => match self.selected() {
                Some(p) => s.callers(vec![p.handle]),
                None => return,
            },
            Tab::History => match self.history_target() {
                // A page while it records; once after it stopped (the last events).
                Some(h) => {
                    let recording = self.snap.beam.records(h.pid);
                    let have = self.snap.beam.history(h.pid).is_some();
                    if !recording && have {
                        return;
                    }
                    s.history(h, None, HISTORY_PAGE)
                }
                None => return,
            },
            _ => return,
        };
        self.command(r, cx);
    }

    /// Asks for the selected process's mailbox again.
    pub fn refresh_mailbox(&mut self, cx: &mut Context<Self>) {
        self.beam.mailbox_asked = None;
        self.beam_sync(cx);
    }

    /// Break on Raise on or off (kept for later debug runs).
    pub fn toggle_break_on_raise(&mut self, cx: &mut Context<Self>) {
        let mut o: BeamOptions = self.snap.beam.options;
        o.break_on_raise = !o.break_on_raise;
        let r = match self.session(cx) {
            Some(s) => s.set_beam_options(o),
            None => return,
        };
        self.command(r, cx);
        cx.emit(super::DebugEvent::Notice(
            if o.break_on_raise {
                "Break on Raise on: processes pause where an exception is raised in modules with breakpoints"
            } else {
                "Break on Raise off"
            }
            .into(),
        ));
    }

    /// Holds (or releases) the selected paused process's callers.
    pub fn hold_callers(&mut self, hold: bool, cx: &mut Context<Self>) {
        let Some(h) = self.selected().map(|p| p.handle) else {
            return;
        };
        let r = match &self.session {
            Some(s) => s.hold_callers(h, hold),
            None => return,
        };
        self.command(r, cx);
        self.poll_once(cx);
    }

    /// Starts or stops recording `h`'s call history.
    pub fn toggle_recording(&mut self, h: ProcessHandle, cx: &mut Context<Self>) {
        let on = self.snap.beam.records(h.pid);
        let r = match &self.session {
            Some(s) if on => s.history_stop(Some(vec![h])),
            Some(s) => s.history_start(vec![h]),
            None => return,
        };
        if !on {
            self.beam.history_of = Some(h);
        }
        self.command(r, cx);
        cx.notify();
    }

    /// Shows a crash's report in the History tab (from its notice).
    pub fn show_crash(&mut self, id: u64, cx: &mut Context<Self>) {
        self.beam.crash = self.snap.beam.notices.iter().find(|n| n.id == id).cloned();
        self.tab = Tab::History;
        self.beam_sync(cx);
        cx.notify();
    }

    /// Closes the crash report.
    pub fn close_crash(&mut self, cx: &mut Context<Self>) {
        self.beam.crash = None;
        cx.notify();
    }

    /// New raise and crash events become notifications (status bar, the panel's strip).
    pub(super) fn beam_notices(&mut self) {
        let snap = self.snap.clone();
        let seen = self.beam.seen;
        for n in snap.beam.notices.iter().filter(|n| n.id > seen) {
            self.beam.seen = n.id;
            let (kind, text, open) = match &n.kind {
                model::NoticeKind::Raised(r) => {
                    let t = &r.text;
                    let at = r
                        .mfa
                        .map(|m| {
                            present::function_label(t.get(m.module), t.get(m.function), m.arity)
                        })
                        .unwrap_or_else(|| "project code".to_owned());
                    let what = exception_line(
                        r.class,
                        r.kind.map(|k| t.get(k)),
                        r.message.map(|m| t.get(m)),
                        t.get(r.preview),
                    );
                    (
                        NoticeKind::Raised,
                        format!("Raised in {at}: {what}"),
                        r.mfa.map(|m| FrameSource {
                            file: None,
                            line: None,
                            module: t.get(m.module).to_owned(),
                            function: Some((t.get(m.function).to_owned(), m.arity)),
                        }),
                    )
                }
                model::NoticeKind::Crashed(c) => {
                    let t = &c.text;
                    let who = process_name(t, c.registered_name, c.initial_call, c.pid);
                    let what = exception_line(
                        c.class,
                        c.kind.map(|k| t.get(k)),
                        c.message.map(|m| t.get(m)),
                        t.get(c.reason),
                    );
                    (
                        NoticeKind::Crashed,
                        format!("{} crashed: {what}", present::short_label(&who)),
                        crash_source(c),
                    )
                }
                model::NoticeKind::HistoryStopped(h) => (
                    NoticeKind::Raised,
                    format!(
                        "Call history stopped: {} events a second is more than it records",
                        h.rate
                    ),
                    None,
                ),
            };
            let crash = matches!(n.kind, model::NoticeKind::Crashed(_)).then_some(n.id);
            self.push_notice(Notice {
                kind,
                handle: None,
                text: text.into(),
                at: std::time::Instant::now(),
                open,
                crash,
            });
        }
    }

    /// Why stepping is refused for the selected process (a raise stop can only continue).
    pub fn step_refused(&self) -> Option<&'static str> {
        let p = self.selected()?;
        (p.stop.paused.reason == StopReason::Raise)
            .then_some("a process stopped at a raise can only continue")
    }
}

/// "Paused at a raise of KeyError" for a stop's tooltip; `None` for other stops.
pub fn raise_text(p: &Paused) -> Option<String> {
    let r = p.stop.paused.raise?;
    let t = &p.stop.text;
    let what = exception_line(
        r.class,
        r.kind.map(|k| t.get(k)),
        r.message.map(|m| t.get(m)),
        t.get(r.preview),
    );
    let caught = match r.caught_by {
        Some((m, line)) => format!(
            " (caught by {}{})",
            present::function_label(t.get(m.module), t.get(m.function), m.arity),
            line.map(|l| format!(", line {l}")).unwrap_or_default()
        ),
        None => " (not caught: the process will exit)".to_owned(),
    };
    Some(format!("about to raise {what}{caught}"))
}

// ---------------------------------------------------------------------------------------
// Rows

/// A row of the History tab: the crash report's parts, or history events.
#[derive(Clone, Copy)]
enum HRow {
    Section(&'static str),
    Stack(usize),
    Event(usize),
}

impl DebugPanel {
    /// The Break on Raise toggle of the toolbar.
    pub(super) fn raise_toggle(&self, cx: &App) -> AnyElement {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let on = s.snap.beam.options.break_on_raise;
        let usable = !s.attached() || s.has(Feature::BreakOnRaise);
        let tip: SharedString = if !usable {
            "Break on Raise — not supported by the attached debug engine".into()
        } else if on {
            "Break on Raise is on: a process pauses where an exception is raised in a module with breakpoints (its variables at the raise); a raise in other project code is a notice".into()
        } else {
            "Break on Raise: pause where an exception is raised".into()
        };
        let service = self.service().downgrade();
        div()
            .id("dbg-break-on-raise")
            .h(size::ICON_BUTTON)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S1_5)
            .rounded(radius::SM)
            .text_small()
            .when(on, |d| d.bg(p.warning_tint).text_color(p.warning))
            .when(!on && usable, |d| {
                d.text_color(p.text_muted)
                    .hover(|st| st.bg(p.hover).text_color(p.text))
            })
            .when(!usable, |d| d.text_color(p.text_subtle))
            .when(usable, |d| d.cursor_pointer())
            .child(Icon::new(Lucide::Zap).size(icon::SM))
            .child("Break on Raise")
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                if usable {
                    service.update(cx, |s, cx| s.toggle_break_on_raise(cx)).ok();
                }
            })
            .into_any_element()
    }

    /// The body of a BEAM-only tab when the engine has it; `None` for the panel's empty
    /// state.
    pub(super) fn beam_tab_body(&mut self, tab: Tab, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.service().read(cx);
        if !s.attached() || !tab.feature().is_some_and(|f| s.has(f)) {
            return None;
        }
        Some(match tab {
            Tab::Mailbox => self.mailbox_body(cx),
            Tab::Callers => self.callers_body(cx),
            Tab::History => self.history_body(cx),
            _ => return None,
        })
    }

    // ------------------------------------------------------------------------------------
    // Mailbox

    fn mailbox_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let Some(sel) = s.selected().map(|x| x.handle) else {
            return ui::empty_state(
                Icon::new(IconName::Inbox),
                "No Process Selected",
                "The messages waiting for the selected paused process show here, with their senders, plus its links and monitors.",
                cx,
            )
            .into_any_element();
        };
        let Some(mb) = s.snap.beam.mailbox(sel.pid).cloned() else {
            return ui::empty_state(
                Icon::new(IconName::LoaderCircle),
                "Reading the Mailbox…",
                "Asked the paused process for its queue.",
                cx,
            )
            .into_any_element();
        };
        let t = &mb.text;
        let mut facts: Vec<String> = Vec::with_capacity(5);
        facts.push(match mb.total {
            0 => "No messages waiting".to_owned(),
            1 => "1 message waiting".to_owned(),
            n => format!("{n} messages waiting"),
        });
        if !mb.read {
            facts.push("too many to list".to_owned());
        }
        let links = mb.links.len() as u64 + mb.ports;
        if links > 0 {
            facts.push(format!("{links} link{}", if links == 1 { "" } else { "s" }));
        }
        let mons = mb.monitors.len() + mb.monitor_names.len();
        if mons > 0 {
            facts.push(format!("monitors {mons}"));
        }
        if !mb.monitored_by.is_empty() {
            facts.push(format!("monitored by {}", mb.monitored_by.len()));
        }
        if mb.trap_exit {
            facts.push("traps exits".to_owned());
        }
        let detail: SharedString = {
            let list = |label: &str, v: &[WirePid]| -> String {
                if v.is_empty() {
                    String::new()
                } else {
                    let pids: Vec<String> = v.iter().take(12).map(|p| pid_text(*p)).collect();
                    let more = if v.len() > 12 {
                        format!(" and {} more", v.len() - 12)
                    } else {
                        String::new()
                    };
                    format!("{label}: {}{more}\n", pids.join(", "))
                }
            };
            let mut d = String::new();
            d.push_str(&list("Links", &mb.links));
            d.push_str(&list("Monitors", &mb.monitors));
            for n in &mb.monitor_names {
                d.push_str("Monitors ");
                d.push_str(&present::atom_name(t.get(*n)));
                d.push('\n');
            }
            d.push_str(&list("Monitored by", &mb.monitored_by));
            d.push_str("Status: ");
            d.push_str(t.get(mb.status));
            d.into()
        };
        let n = mb.messages.len();
        let service = self.service().downgrade();
        let header = div()
            .id("dbg-mail-header")
            .h(size::ROW)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .text_small()
            .text_color(p.text_muted)
            .child(Icon::new(IconName::Inbox).size(icon::XS))
            .child(div().flex_1().min_w_0().truncate().child(facts.join(" · ")))
            .when(mb.total > n as u64 && mb.read, |d| {
                d.child(ui::badge(format!("first {n}"), None, cx))
            })
            .child(
                ui::icon_button(
                    "dbg-mail-refresh",
                    IconName::Redo,
                    "Read the mailbox again",
                    cx,
                )
                .on_click(move |_, _, cx| {
                    service.update(cx, |s, cx| s.refresh_mailbox(cx)).ok();
                }),
            )
            .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx));
        let body = if n == 0 {
            div()
                .flex_1()
                .p(space::S3)
                .text_small()
                .text_color(p.text_muted)
                .child(if mb.read {
                    "Nothing is waiting: the process will block in its next receive."
                } else {
                    "The queue is too long to copy; only its length is known."
                })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("dbg-mail", n, cx.processor(Self::render_mail))
                        .size_full()
                        .p(space::S1)
                        .track_scroll(&self.beam_lists().mail),
                )
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_mail(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let Some(mb) = s
            .selected()
            .and_then(|x| s.snap.beam.mailbox(x.handle.pid))
            .cloned()
        else {
            return Vec::new();
        };
        let t = &mb.text;
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(m) = mb.messages.get(ix) else { break };
            let preview = t.get(m.preview);
            let shown: SharedString = preview
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .into();
            let (tone_bg, tone_fg) = match m.kind {
                MessageKind::Call => (p.info_tint, p.info),
                MessageKind::Cast => (p.chip, p.text_muted),
                MessageKind::Exit | MessageKind::Down => (p.warning_tint, p.warning),
                MessageKind::System => (p.chip, p.text_subtle),
                _ => (p.chip, p.text_muted),
            };
            let from = m.from.map(pid_text);
            let tip: SharedString = format!(
                "#{} · {}{}\n{preview}",
                m.index,
                match m.kind {
                    MessageKind::Call => "GenServer.call (handle_call/3)",
                    MessageKind::Cast => "GenServer.cast (handle_cast/2)",
                    MessageKind::System => ":sys message",
                    MessageKind::Exit => "exit signal (trap_exit)",
                    MessageKind::Down => "monitor :DOWN",
                    MessageKind::Io => "I/O request",
                    MessageKind::Timer => "timer message",
                    MessageKind::Info => "message (handle_info/2)",
                },
                from.as_ref()
                    .map(|f| format!(" from {f}"))
                    .unwrap_or_default()
            )
            .into();
            out.push(
                div()
                    .id(("dbg-mail-row", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .hover(|st| st.bg(p.hover))
                    .child(
                        div()
                            .w(INDEX_W)
                            .flex_none()
                            .text_small()
                            .text_color(p.text_subtle)
                            .font_family(mono.clone())
                            .child(format!("#{}", m.index)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(space::S1_5)
                            .rounded(radius::FULL)
                            .bg(tone_bg)
                            .text_caption()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(tone_fg)
                            .child(m.kind.label()),
                    )
                    .when_some(from, |d, f| {
                        d.child(
                            div()
                                .flex_none()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(f),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_color(p.text)
                            .child(shown),
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .into_any_element(),
            );
        }
        out
    }

    // ------------------------------------------------------------------------------------
    // Callers

    fn callers_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let Some(sel) = s.selected().map(|x| x.handle) else {
            return ui::empty_state(
                Icon::new(Lucide::PhoneIncoming),
                "No Process Selected",
                "Processes blocked in a call to the selected paused process show here, with the time left before their call times out.",
                cx,
            )
            .into_any_element();
        };
        let Some((msg, _)) = s.snap.beam.callers.clone() else {
            return ui::empty_state(
                Icon::new(IconName::LoaderCircle),
                "Looking for Callers…",
                "Asked which processes wait on the paused one.",
                cx,
            )
            .into_any_element();
        };
        let server = msg
            .servers
            .iter()
            .find(|sv| (sv.pid.id, sv.pid.serial) == (sel.pid.id, sel.pid.serial))
            .copied();
        let n = server.map_or(0, |sv| msg.callers_of(&sv).len());
        let held = s.snap.beam.holds(sel.pid);
        let can_hold = s.has(Feature::HoldCallers);
        let paused_ms = server.and_then(|sv| sv.paused_ms);
        let mut facts = vec![match n {
            0 => "No callers waiting".to_owned(),
            1 => "1 caller waiting".to_owned(),
            n => format!("{n} callers waiting"),
        }];
        if let Some(ms) = paused_ms {
            facts.push(format!("paused {}", present::elapsed_text(ms)));
        }
        let service = self.service().downgrade();
        let hold_tip: SharedString = if !can_hold {
            "Hold callers — not supported by the attached debug engine".into()
        } else if held {
            "Callers are held: suspended, so their calls do not time out while you debug. They resume (and get their replies) when this process continues.".into()
        } else {
            "Hold callers: suspend the processes waiting on this one, so their calls do not time out while it is paused".into()
        };
        let header = div()
            .h(size::ROW + space::S1)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .text_small()
            .text_color(p.text_muted)
            .child(Icon::new(Lucide::PhoneIncoming).size(icon::XS))
            .child(div().flex_1().min_w_0().truncate().child(facts.join(" · ")))
            .child(
                div()
                    .id("dbg-hold-callers")
                    .child(
                        Button::new("dbg-hold-callers-btn")
                            .label(if held {
                                "Release Callers"
                            } else {
                                "Hold Callers"
                            })
                            .icon(Icon::new(if held {
                                IconName::Play
                            } else {
                                IconName::Pause
                            }))
                            .small()
                            .when(held, |b| b.primary())
                            .when(!held, |b| b.ghost())
                            .disabled(!can_hold || (n == 0 && !held))
                            .on_click(move |_, _, cx| {
                                service.update(cx, |s, cx| s.hold_callers(!held, cx)).ok();
                            }),
                    )
                    .tooltip(move |window, cx| Tooltip::new(hold_tip.clone()).build(window, cx)),
            );
        let body = if n == 0 {
            div()
                .flex_1()
                .p(space::S3)
                .text_small()
                .text_color(p.text_muted)
                .child("No process is blocked in a GenServer.call to this one.")
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list("dbg-callers", n, cx.processor(Self::render_callers))
                        .size_full()
                        .p(space::S1)
                        .track_scroll(&self.beam_lists().callers),
                )
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_callers(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let Some(sel) = s.selected().map(|x| x.handle) else {
            return Vec::new();
        };
        let Some((msg, at_ns)) = s.snap.beam.callers.clone() else {
            return Vec::new();
        };
        let Some(server) = msg
            .servers
            .iter()
            .find(|sv| (sv.pid.id, sv.pid.serial) == (sel.pid.id, sel.pid.serial))
            .copied()
        else {
            return Vec::new();
        };
        let cs: &[CallerWire] = msg.callers_of(&server);
        let t = &msg.text;
        // Times move on between answers (one a second): what they are now.
        let since = (now_ns() - at_ns).max(0) / 1_000_000;
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(c) = cs.get(ix) else { break };
            let name = process_name(t, c.registered_name, c.initial_call, c.pid);
            let waited = c
                .waited_ms
                .map(|w| w as i64 + if c.held { 0 } else { since });
            let (frac, left, tone): (f32, String, Hsla) = match (c.timeout, waited) {
                (CallTimeout::Ms(total), Some(w)) => {
                    let rem = total as i64 - w;
                    let frac = (w as f32 / total.max(1) as f32).clamp(0., 1.);
                    let tone = if c.held {
                        p.info
                    } else if rem <= 0 {
                        p.danger
                    } else if rem < 1000 {
                        p.warning
                    } else {
                        p.success
                    };
                    let left = if rem > 0 {
                        format!("{} left", present::elapsed_text(rem as u64))
                    } else if c.held {
                        "held past its timeout".to_owned()
                    } else {
                        "timed out".to_owned()
                    };
                    (frac, left, tone)
                }
                (CallTimeout::Infinity, _) => (0., "no timeout".to_owned(), p.text_muted),
                _ => (0., "timeout unknown".to_owned(), p.text_muted),
            };
            let request = c.request.map(|r| t.get(r)).unwrap_or("");
            let shown: SharedString = if c.queued {
                request
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into()
            } else {
                "being handled (the call that stopped)".into()
            };
            let tip: SharedString = format!(
                "{name} {}\n{}{}{}",
                pid_text(c.pid),
                match (c.timeout, waited) {
                    (CallTimeout::Ms(total), Some(w)) => format!(
                        "Waited {} of its {} timeout{}",
                        present::elapsed_text(w.max(0) as u64),
                        present::elapsed_text(total),
                        if c.exact {
                            ""
                        } else {
                            " (at least: it called before the pause)"
                        }
                    ),
                    (CallTimeout::Infinity, _) =>
                        "Calls with :infinity: it never times out".to_owned(),
                    _ => "Its timeout could not be read".to_owned(),
                },
                if c.held {
                    "\nHeld by the debugger: it gets its reply when this process continues"
                } else {
                    ""
                },
                if request.is_empty() {
                    String::new()
                } else {
                    format!("\nRequest: {request}")
                }
            )
            .into();
            out.push(
                div()
                    .id(("dbg-caller", ix))
                    .h(size::ROW)
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .hover(|st| st.bg(p.hover))
                    .child(
                        (if c.held {
                            Icon::new(IconName::Pause)
                        } else {
                            Icon::new(Lucide::Hourglass)
                        })
                        .size(icon::SM)
                        .flex_none()
                        .text_color(tone),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(rems(14.))
                            .truncate()
                            .text_color(p.text)
                            .child(present::short_label(&name).to_owned()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .text_small()
                            .text_color(if c.queued {
                                p.text_muted
                            } else {
                                p.text_subtle
                            })
                            .child(shown),
                    )
                    .child(
                        div()
                            .w(BAR_W)
                            .h(space::S1)
                            .flex_none()
                            .rounded(radius::FULL)
                            .bg(p.chip)
                            .child(
                                div()
                                    .h_full()
                                    .w(BAR_W * frac)
                                    .rounded(radius::FULL)
                                    .bg(tone),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .min_w(rems(6.))
                            .text_small()
                            .text_color(tone)
                            .child(left),
                    )
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .into_any_element(),
            );
        }
        out
    }

    // ------------------------------------------------------------------------------------
    // History and crash reports

    fn history_rows(&self, cx: &App) -> Vec<HRow> {
        let s = self.service().read(cx);
        let mut rows = Vec::new();
        if let Some(n) = &s.beam.crash
            && let model::NoticeKind::Crashed(c) = &n.kind
        {
            if !c.stack.is_empty() {
                rows.push(HRow::Section("Stack"));
                rows.extend((0..c.stack.len()).map(HRow::Stack));
            }
            if !c.history.is_empty() {
                rows.push(HRow::Section("Last Calls"));
                rows.extend((0..c.history.len()).map(HRow::Event));
            }
            return rows;
        }
        if let Some(h) = s.history_target()
            && let Some(page) = s.snap.beam.history(h.pid)
        {
            rows.extend((0..page.events.len()).rev().map(HRow::Event));
        }
        rows
    }

    fn history_body(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let service = self.service().downgrade();
        // A crash report.
        if let Some(n) = s.beam.crash.clone()
            && let model::NoticeKind::Crashed(c) = &n.kind
        {
            let t = &c.text;
            let who = process_name(t, c.registered_name, c.initial_call, c.pid);
            let what = exception_line(
                c.class,
                c.kind.map(|k| t.get(k)),
                c.message.map(|m| t.get(m)),
                t.get(c.reason),
            );
            let last = c.last_message.map(|m| t.get(m).to_owned());
            let recorded = if c.history_total > 0 {
                format!(
                    "{} calls recorded; the last {} below",
                    c.history_total,
                    c.history.len()
                )
            } else {
                "Its calls were not recorded (Record History on a paused process to keep them)"
                    .to_owned()
            };
            let rows = self.history_rows(cx);
            let n_rows = rows.len();
            let banner = div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .px(space::S3)
                .py(space::S2)
                .bg(p.danger_tint)
                .border_b_1()
                .border_color(p.border)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S1_5)
                        .child(
                            Icon::new(IconName::CircleX)
                                .size(icon::SM)
                                .text_color(p.danger),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text)
                                .child(format!("{} crashed", present::short_label(&who))),
                        )
                        .child(
                            ui::icon_button(
                                "dbg-crash-close",
                                IconName::Close,
                                "Close the crash report",
                                cx,
                            )
                            .on_click(move |_, _, cx| {
                                service.update(cx, |s, cx| s.close_crash(cx)).ok();
                            }),
                        ),
                )
                .child(div().text_small().text_color(p.text).child(what))
                .children(last.map(|m| {
                    div()
                        .text_small()
                        .text_color(p.text_muted)
                        .truncate()
                        .child(format!("While handling {m}"))
                }))
                .child(
                    div()
                        .text_caption()
                        .text_color(p.text_muted)
                        .child(recorded),
                );
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(banner)
                .child(
                    div().relative().flex_1().min_h_0().child(
                        uniform_list("dbg-history", n_rows, cx.processor(Self::render_history))
                            .size_full()
                            .p(space::S1)
                            .track_scroll(&self.beam_lists().history),
                    ),
                )
                .into_any_element();
        }
        let Some(h) = s.history_target() else {
            return ui::empty_state(
                Icon::new(Lucide::Clock),
                "Call History",
                "Select a paused process and record its calls: every call into project code, its arguments and what it returned, the last 1,000 kept. A crash report shows the end of it.",
                cx,
            )
            .into_any_element();
        };
        let recording = s.snap.beam.records(h.pid);
        let page = s.snap.beam.history(h.pid).cloned();
        let label = match s.snap.paused(h) {
            Some(pp) => super::process_label(pp).0,
            None => present::pid_text(h.pid.id, h.pid.serial),
        };
        let facts = match &page {
            Some(pg) if pg.total > 0 => {
                let kept = pg.events.len() as u64;
                if pg.total > kept {
                    format!("{} calls and returns · the latest {kept}", pg.total)
                } else {
                    format!("{} calls and returns", pg.total)
                }
            }
            _ if recording => "Recording: run the code to see its calls".to_owned(),
            _ => "Not recording".to_owned(),
        };
        let header = div()
            .h(size::ROW + space::S1)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .text_small()
            .text_color(p.text_muted)
            .child(
                div()
                    .flex_none()
                    .size(size::DOT)
                    .rounded(radius::FULL)
                    .bg(if recording { p.danger } else { p.text_subtle }),
            )
            .child(
                div()
                    .flex_none()
                    .max_w(rems(14.))
                    .truncate()
                    .text_color(p.text)
                    .child(present::short_label(&label).to_owned()),
            )
            .child(div().flex_1().min_w_0().truncate().child(facts))
            .child(
                Button::new("dbg-record")
                    .label(if recording {
                        "Stop Recording"
                    } else {
                        "Record History"
                    })
                    .icon(Icon::new(if recording {
                        Lucide::CircleStop
                    } else {
                        Lucide::Disc
                    }))
                    .small()
                    .when(recording, |b| b.ghost())
                    .when(!recording, |b| b.primary())
                    .on_click(move |_, _, cx| {
                        service.update(cx, |s, cx| s.toggle_recording(h, cx)).ok();
                    }),
            );
        let rows = self.history_rows(cx);
        let body = if rows.is_empty() {
            div()
                .flex_1()
                .p(space::S3)
                .text_small()
                .text_color(p.text_muted)
                .child(if recording {
                    "No calls yet. Continue the process (or let it handle a message) and its calls into project code show here, newest first."
                } else {
                    "Record History keeps the calls this process makes into project code — arguments, return values and exceptions — in a ring of 1,000, separate from any :dbg session of yours. It costs a few microseconds a call while on."
                })
                .into_any_element()
        } else {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    uniform_list(
                        "dbg-history",
                        rows.len(),
                        cx.processor(Self::render_history),
                    )
                    .size_full()
                    .p(space::S1)
                    .track_scroll(&self.beam_lists().history),
                )
                .into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn render_history(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let rows = self.history_rows(cx);
        let s = self.service().read(cx);
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        // The events and their text: the crash's or the shown process's page.
        let crash = s.beam.crash.clone();
        let page = s
            .history_target()
            .and_then(|h| s.snap.beam.history(h.pid).cloned());
        let (events, stack, text): (
            &[HistoryEvent],
            &[ide_debug::decode::beam::StackEntry],
            &Text,
        ) = match (&crash, &page) {
            (Some(n), _) if matches!(n.kind, model::NoticeKind::Crashed(_)) => {
                let model::NoticeKind::Crashed(c) = &n.kind else {
                    unreachable!()
                };
                (&c.history, &c.stack, &c.text)
            }
            (_, Some(pg)) => (&pg.events, &[], &pg.text),
            _ => return Vec::new(),
        };
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(row) = rows.get(ix).copied() else {
                break;
            };
            let weak = self.service().downgrade();
            match row {
                HRow::Section(title) => out.push(
                    div()
                        .id(("dbg-hist", ix))
                        .h(size::ROW)
                        .flex()
                        .items_end()
                        .px(space::S2)
                        .text_label()
                        .text_color(p.text_muted)
                        .child(title)
                        .into_any_element(),
                ),
                HRow::Stack(i) => {
                    let Some(e) = stack.get(i).copied() else {
                        continue;
                    };
                    let func = e
                        .mfa
                        .map(|m| {
                            present::function_label(
                                text.get(m.module),
                                text.get(m.function),
                                m.arity,
                            )
                        })
                        .unwrap_or_else(|| "?".to_owned());
                    let loc = match (e.file, e.line) {
                        (Some(f), Some(l)) => format!(
                            "{}:{l}",
                            std::path::Path::new(text.get(f))
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        ),
                        (None, Some(l)) => format!("line {l}"),
                        _ => String::new(),
                    };
                    let src = e.mfa.map(|m| FrameSource {
                        file: e.file.map(|f| std::path::PathBuf::from(text.get(f))),
                        line: e.line,
                        module: text.get(m.module).to_owned(),
                        function: Some((text.get(m.function).to_owned(), m.arity)),
                    });
                    out.push(
                        div()
                            .id(("dbg-hist", ix))
                            .h(size::ROW)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .px(space::S2)
                            .rounded(radius::SM)
                            .when(src.is_some(), |d| {
                                d.cursor_pointer().hover(|st| st.bg(p.hover))
                            })
                            .child(
                                div()
                                    .w(INDEX_W)
                                    .flex_none()
                                    .text_small()
                                    .text_color(p.text_subtle)
                                    .child(if i == 0 {
                                        "top".to_owned()
                                    } else {
                                        format!("{i}")
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.text)
                                    .child(func),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_small()
                                    .text_color(p.text_muted)
                                    .child(loc),
                            )
                            .on_click(move |_, _, cx| {
                                if let Some(src) = src.clone() {
                                    weak.update(cx, |_, cx| cx.emit(super::DebugEvent::Open(src)))
                                        .ok();
                                }
                            })
                            .into_any_element(),
                    );
                }
                HRow::Event(i) => {
                    let Some(e) = events.get(i).copied() else {
                        continue;
                    };
                    let (glyph, color, verb): (Icon, Hsla, &str) = match e.kind {
                        HistoryKind::Call => (Icon::new(Lucide::ArrowRight), p.text_muted, "call"),
                        HistoryKind::Return => {
                            (Icon::new(Lucide::CornerDownLeft), p.success, "returned")
                        }
                        HistoryKind::Exception => {
                            (Icon::new(IconName::TriangleAlert), p.danger, "raised")
                        }
                    };
                    let func = present::function_label(
                        text.get(e.mfa.module),
                        text.get(e.mfa.function),
                        e.mfa.arity,
                    );
                    let preview = text.get(e.preview);
                    let shown: SharedString = preview
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .into();
                    let tip: SharedString = format!("#{} {verb} {func}\n{preview}", e.seq).into();
                    let depth = e.depth.min(MAX_DEPTH) as f32;
                    out.push(
                        div()
                            .id(("dbg-hist", ix))
                            .h(size::ROW)
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(space::S1_5)
                            .px(space::S2)
                            .rounded(radius::SM)
                            .hover(|st| st.bg(p.hover))
                            .child(
                                div()
                                    .w(INDEX_W)
                                    .flex_none()
                                    .text_small()
                                    .text_color(p.text_subtle)
                                    .font_family(mono.clone())
                                    .child(format!("{}", e.seq)),
                            )
                            .when(depth > 0., |d| {
                                d.child(div().flex_none().w(DEPTH_INDENT * depth))
                            })
                            .child(glyph.size(icon::XS).flex_none().text_color(color))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(rems(18.))
                                    .truncate()
                                    .text_color(if e.kind == HistoryKind::Call {
                                        p.text
                                    } else {
                                        p.text_muted
                                    })
                                    .child(func),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(mono.clone())
                                    .text_small()
                                    .text_color(if e.kind == HistoryKind::Exception {
                                        p.danger
                                    } else {
                                        p.text_muted
                                    })
                                    .child(shown),
                            )
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                            .into_any_element(),
                    );
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{RaiseClass, exception_line, kind_label};

    #[test]
    fn exception_lines_read_like_elixir() {
        assert_eq!(
            exception_line(
                RaiseClass::Error,
                Some("Elixir.KeyError"),
                Some("key :x not found"),
                "%KeyError{}"
            ),
            "KeyError: key :x not found"
        );
        assert_eq!(
            exception_line(
                RaiseClass::Error,
                Some("Elixir.KeyError"),
                None,
                "%KeyError{key: :x}"
            ),
            "KeyError %KeyError{key: :x}"
        );
        assert_eq!(
            exception_line(RaiseClass::Throw, Some("neg"), None, ":neg"),
            "throw :neg"
        );
        assert_eq!(
            exception_line(RaiseClass::Error, Some("badarg"), None, ":badarg"),
            ":badarg"
        );
        assert_eq!(kind_label("badarg"), ":badarg");
        assert_eq!(kind_label("Elixir.ArgumentError"), "ArgumentError");
    }
}
