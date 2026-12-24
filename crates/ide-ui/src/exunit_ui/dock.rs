//! The run dock (MX-03/MX-04, C-05 step 5, TE-02; ADR 0272) and the TEST RESULTS panel
//! (W2; ADR 0273).
//!
//! **RUN** lists the session's test runs and Mix jobs, newest first, and shows the selected
//! one: the exact command (monospace, Copy), the directory it runs in and its build root,
//! its state ("Queued (2 ahead)", "Running", "Waiting for Mix (the build directory held by
//! process N)" until Resumed or Finished), elapsed time, live counts, Cancel or Stop, the
//! finished record (exit, duration, queue wait, Mix lock wait, toolchain, the names of the
//! environment variables set) and the retained output with its truncation line. While a
//! user job runs, "Expert yields to your build" says why completions may be slower.
//!
//! Output is bounded at the source (the queue's ring, [`super::shared::OUTPUT_CAP`] for
//! test runs) and shown as readable output (O-01, ADR 0804): the bytes that arrived since
//! the last frame go to a feed thread that recognises entries, and a
//! [`ReadableView`](crate::readable::ReadableView) draws the visible rows (Raw shows the
//! lines). The dock follows the end unless the user scrolled up.
//!
//! **TEST RESULTS** shows one test's [`FailureView`](ide_exunit::FailureView), built off
//! the UI thread by [`super::TestsService::failure_view`] ([`super::failure`] draws it).

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_exunit::{NodeId, RunReason};
use ide_mix::jobs::{JobHandle, JobId, JobKind, JobState, Outcome as JobOutcome, Record};

use super::failure::{self, PanelAction};
use super::shared::{OutputTail, RunPhase, SharedRef, View, lock};
use super::{TestsService, fmt_duration};
use crate::services::job_queue;

/// What the dock asks the workspace for.
pub enum DockEvent {
    /// A transient message for the status bar.
    Notice(SharedString),
    /// Cancel was pressed on a warm-up row: the whole warm-up stops (C-08, ADR 0401).
    CancelWarmUp,
    /// A `path:line` link in the output was clicked (C-06, ADR 0413): the line's text and
    /// the link, resolved by the workspace against the project.
    Link(String, ide_term::links::Link),
    /// Go to Suspect for an entry of the output (O-02).
    Suspect(crate::readable::model::Shared, ide_output::EntryId),
}

/// A Mix job the user started from the palette (C-05 step 3).
struct MixEntry {
    handle: JobHandle,
    title: SharedString,
    command: SharedString,
    cwd: PathBuf,
    requested: Instant,
    started: Option<Instant>,
    ended: Option<Instant>,
    state: JobState,
    output: OutputTail,
    /// The queue's next offset to read.
    next: u64,
    /// Bytes the queue's ring dropped before what we read (its Truncation).
    ring_dropped: u64,
    record: Option<Record>,
    /// A warm-on-open job (C-08): muted row, Cancel stops the whole warm-up.
    warm: bool,
    /// The last time it made way for a user job: `Some(true)` stopped and queued again,
    /// `Some(false)` raised to normal priority (ADR 0310).
    yielded: Option<bool>,
}

/// Which entry is selected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sel {
    Test(JobId),
    Mix(JobId),
}

/// The selected entry's readable output (O-01).
struct DockReadable {
    sel: Sel,
    view: Entity<crate::readable::ReadableView>,
    feed: crate::readable::feed::BytesFeed,
    /// Output bytes fed so far (dropped ones included).
    fed: u64,
    /// The output's version when last fed.
    version: u64,
    finished: bool,
    _sub: Subscription,
}

/// The RUN tab. See the module docs.
pub struct RunDock {
    tests: Entity<TestsService>,
    shared: SharedRef,
    mix: Vec<MixEntry>,
    selected: Option<Sel>,
    readable: Option<DockReadable>,
    follow: bool,
    ticker: Option<Task<()>>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<DockEvent> for RunDock {}

impl Focusable for RunDock {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl RunDock {
    /// The readable output's model, when the dock shows one (Go to Suspect, O-02).
    pub fn readable_model(&self, cx: &App) -> Option<crate::readable::model::Shared> {
        self.readable
            .as_ref()
            .map(|r| r.view.read(cx).model().clone())
    }

    /// The dock over `tests`' runs.
    pub fn new(tests: Entity<TestsService>, cx: &mut Context<Self>) -> Self {
        let shared = tests.read(cx).shared();
        let sub = cx.subscribe(&tests, |this, _, ev: &super::TestsEvent, cx| match ev {
            super::TestsEvent::Changed { .. } => {
                this.ensure_ticker(cx);
                cx.notify();
            }
            super::TestsEvent::RunRequested => {
                // Show the newest run.
                this.selected = None;
                this.follow = true;
                this.ensure_ticker(cx);
                cx.notify();
            }
        });
        Self {
            tests,
            shared,
            mix: Vec::new(),
            selected: None,
            readable: None,
            follow: true,
            ticker: None,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    /// The folder changed: drop the Mix jobs' rows (their jobs were cancelled with the
    /// project's runs).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        for m in &self.mix {
            if !matches!(m.state, JobState::Finished(_)) {
                m.handle.cancel();
            }
        }
        self.mix.clear();
        self.selected = None;
        self.readable = None;
        cx.notify();
    }

    /// Lists a Mix job the queue accepted (`command` exactly as run, in `cwd`).
    pub fn add_mix(
        &mut self,
        handle: JobHandle,
        title: SharedString,
        command: SharedString,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let id = handle.id();
        let state = handle.state().unwrap_or(JobState::Running {
            run_id: None,
            pid: None,
        });
        self.mix.push(MixEntry {
            handle,
            title,
            command,
            cwd,
            requested: Instant::now(),
            started: None,
            ended: None,
            state,
            output: OutputTail::default(),
            next: 0,
            ring_dropped: 0,
            record: None,
            warm: false,
            yielded: None,
        });
        if self.mix.len() > super::shared::KEEP_RUNS
            && let Some(i) = self
                .mix
                .iter()
                .position(|m| matches!(m.state, JobState::Finished(_)))
        {
            self.mix.remove(i);
        }
        self.selected = Some(Sel::Mix(id));
        self.follow = true;
        self.ensure_ticker(cx);
        cx.notify();
    }

    /// Lists a warm-on-open job (C-08; ADR 0401): a muted row that does not take the
    /// selection; its Cancel stops the whole warm-up ([`DockEvent::CancelWarmUp`]).
    pub fn add_warm(
        &mut self,
        handle: JobHandle,
        title: SharedString,
        command: SharedString,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.mix.iter().any(|m| m.handle.id() == handle.id()) {
            return;
        }
        let selected = self.selected;
        let follow = self.follow;
        self.add_mix(handle, title, command, cwd, cx);
        if let Some(m) = self.mix.last_mut() {
            m.warm = true;
        }
        self.selected = selected;
        self.follow = follow;
    }

    /// Shows the Mix job `id` (the status bar's warm-up item).
    pub fn select(&mut self, id: JobId, cx: &mut Context<Self>) {
        if self.mix.iter().any(|m| m.handle.id() == id) {
            self.selected = Some(Sel::Mix(id));
            self.follow = true;
            cx.notify();
        }
    }

    /// A warm-on-open job made way for a user job (`JobEvent::Yielded`).
    pub fn note_yield(&mut self, id: JobId, requeued: bool, cx: &mut Context<Self>) {
        if let Some(m) = self.mix.iter_mut().find(|m| m.handle.id() == id) {
            m.yielded = Some(requeued);
            cx.notify();
        }
    }

    /// Cancels the selected entry (or the newest active one).
    pub fn stop_selected(&mut self, cx: &mut Context<Self>) {
        match self.current() {
            Some(Sel::Test(id)) => self.tests.update(cx, |t, _| t.cancel(id)),
            Some(Sel::Mix(id)) => {
                if let Some(m) = self.mix.iter().find(|m| m.handle.id() == id) {
                    if m.warm {
                        cx.emit(DockEvent::CancelWarmUp);
                    } else {
                        m.handle.cancel();
                    }
                }
            }
            None => {}
        }
    }

    /// Whether a Mix job the user started is queued or running.
    pub fn mix_active(&self) -> bool {
        self.mix
            .iter()
            .any(|m| !matches!(m.state, JobState::Finished(_)))
    }

    /// Polls the Mix jobs (output, state) and redraws elapsed times while anything is
    /// active; stops when everything is over.
    fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.ticker.is_some() {
            return;
        }
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let go = this
                    .update(cx, |this, cx| {
                        let active = this.poll_mix();
                        let tests_active =
                            lock(&this.shared).runs.iter().any(|r| !r.phase.is_over());
                        cx.notify();
                        active || tests_active
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
            this.update(cx, |this, _| this.ticker = None).ok();
        }));
    }

    /// Reads new output and states of the Mix jobs. Returns whether one is still active.
    fn poll_mix(&mut self) -> bool {
        let mut active = false;
        let now = Instant::now();
        for m in &mut self.mix {
            if m.record.is_some() {
                continue;
            }
            if let Some(out) = m.handle.output(m.next) {
                if let Some(t) = out.truncated {
                    m.ring_dropped += t.dropped_bytes;
                }
                if !out.bytes.is_empty() {
                    m.output.push(&out.bytes);
                }
                m.next = out.next;
            }
            if let Some(st) = m.handle.state() {
                if matches!(
                    st,
                    JobState::Running { .. } | JobState::WaitingForMix { .. }
                ) && m.started.is_none()
                {
                    m.started = Some(now);
                }
                if matches!(st, JobState::Finished(_)) {
                    m.ended.get_or_insert(now);
                    m.record = m.handle.wait(Duration::ZERO);
                }
                m.state = st;
            }
            active |= m.record.is_none();
        }
        active
    }

    /// A Mix row's state text, with what the warm-up did for a user job (ADR 0310): a
    /// warm job that made way says so, and a user job queued behind a running warm job
    /// says it is waiting for the warm-up to finish or make way.
    fn mix_state_text(&self, m: &MixEntry, state: SharedString) -> SharedString {
        match (&m.state, m.warm, m.yielded) {
            (JobState::Queued { .. }, true, Some(true)) => {
                format!("Paused for your build · {state}").into()
            }
            (JobState::Running { .. }, true, Some(false)) => {
                "Running · continues at normal priority for your build".into()
            }
            (JobState::Running { .. }, true, _) => "Running at low priority".into(),
            (JobState::Queued { behind, .. }, false, _)
                if self.mix.iter().any(|w| w.warm && w.handle.id() == *behind) =>
            {
                format!("{state} · the warm-up finishes or makes way for it").into()
            }
            (JobState::Finished(_), true, _) => match m.record.as_ref() {
                Some(r) if r.yields > 0 || r.promoted => format!(
                    "{state} · made way for your build{}",
                    if r.yields > 0 {
                        format!(" ({}×)", r.yields)
                    } else {
                        " (raised to normal priority)".to_owned()
                    }
                )
                .into(),
                _ => state,
            },
            _ => state,
        }
    }

    /// The entry shown: the selection, else the newest.
    fn current(&self) -> Option<Sel> {
        if self.selected.is_some() {
            return self.selected;
        }
        let s = lock(&self.shared);
        let test = s.runs.last().map(|r| (r.requested, Sel::Test(r.id)));
        let mix = self
            .mix
            .last()
            .map(|m| (m.requested, Sel::Mix(m.handle.id())));
        match (test, mix) {
            (Some(a), Some(b)) => Some(if a.0 >= b.0 { a.1 } else { b.1 }),
            (a, b) => a.or(b).map(|x| x.1),
        }
    }

    /// The selected entry's readable view, fed with the output that arrived since the
    /// last frame (copied under the lock: what arrived, not the whole buffer).
    fn readable_of(
        &mut self,
        sel: Sel,
        cwd: &std::path::Path,
        over: bool,
        cx: &mut Context<Self>,
    ) -> Entity<crate::readable::ReadableView> {
        use crate::readable::model::{Readable, classifier_for};
        if self.readable.as_ref().is_none_or(|r| r.sel != sel) {
            let model = Readable::shared(classifier_for(Some(cwd), None));
            let (tx, rx) = async_channel::bounded::<()>(1);
            let feed = crate::readable::feed::BytesFeed::start(model.clone(), tx);
            let view = cx.new(|cx| crate::readable::ReadableView::new(model, rx, cx));
            let sub =
                cx.subscribe(
                    &view,
                    |_, view, ev: &crate::readable::ReadableEvent, cx| match ev {
                        crate::readable::ReadableEvent::Link(t, l) => {
                            cx.emit(DockEvent::Link(t.clone(), l.clone()))
                        }
                        crate::readable::ReadableEvent::Notice(n) => {
                            cx.emit(DockEvent::Notice(n.clone()))
                        }
                        crate::readable::ReadableEvent::ShowProcess(_) => {}
                        crate::readable::ReadableEvent::Suspect(id) => {
                            let model = view.read(cx).model().clone();
                            cx.emit(DockEvent::Suspect(model, *id))
                        }
                    },
                );
            self.readable = Some(DockReadable {
                sel,
                view,
                feed,
                fed: 0,
                version: u64::MAX,
                finished: false,
                _sub: sub,
            });
        }
        let r = self.readable.as_mut().expect("just set");
        let mut take = |bytes: &[u8], dropped: u64, version: u64| {
            if version == r.version {
                return;
            }
            r.version = version;
            let total = dropped + bytes.len() as u64;
            // Bytes the bound dropped before we read them are gone.
            let from = r.fed.max(dropped);
            if total > from {
                r.feed.push(bytes[(from - dropped) as usize..].to_vec());
            }
            r.fed = total;
        };
        match sel {
            Sel::Test(id) => {
                let s = lock(&self.shared);
                if let Some(run) = s.run(id) {
                    take(
                        run.output.bytes(),
                        run.output.dropped(),
                        run.output.version(),
                    );
                }
            }
            Sel::Mix(id) => {
                if let Some(m) = self.mix.iter().find(|m| m.handle.id() == id) {
                    take(m.output.bytes(), m.output.dropped(), m.output.version());
                }
            }
        }
        if over && !r.finished {
            r.feed.finish();
            r.finished = true;
        }
        let view = r.view.clone();
        if std::mem::take(&mut self.follow) {
            view.update(cx, |v, cx| v.follow_end(cx));
        }
        view
    }

    fn list(&self, current: Option<Sel>, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, hover, sel_bg, danger, success, warn) = (
            theme.muted_foreground,
            theme.foreground,
            theme.list_hover,
            theme.list_active,
            theme.danger,
            theme.success,
            theme.warning,
        );
        let now = Instant::now();
        struct Item {
            sel: Sel,
            when: Instant,
            title: SharedString,
            state: SharedString,
            icon: IconName,
            color: Hsla,
            elapsed: String,
            warm: bool,
        }
        let mut items: Vec<Item> = Vec::new();
        {
            let s = lock(&self.shared);
            for r in &s.runs {
                let (icon, color) = phase_icon(&r.phase, danger, success, warn, muted);
                let state = match &r.phase {
                    RunPhase::Running if r.counts.announced > 0 => format!(
                        "Running · {}/{} ({} failed)",
                        r.counts.done(),
                        r.counts.announced,
                        r.counts.failed
                    )
                    .into(),
                    p => p.label(),
                };
                items.push(Item {
                    sel: Sel::Test(r.id),
                    when: r.requested,
                    title: r.title.clone(),
                    state,
                    icon,
                    color,
                    elapsed: fmt_duration(r.elapsed(now)),
                    warm: false,
                });
            }
        }
        for m in &self.mix {
            let (icon, color, state) = job_state(&m.state, danger, success, warn, muted);
            let state = self.mix_state_text(m, state);
            let from = m.started.unwrap_or(m.requested);
            items.push(Item {
                sel: Sel::Mix(m.handle.id()),
                when: m.requested,
                title: m.title.clone(),
                state,
                icon,
                color,
                elapsed: fmt_duration(m.ended.unwrap_or(now).saturating_duration_since(from)),
                warm: m.warm,
            });
        }
        items.sort_by_key(|it| std::cmp::Reverse(it.when));
        let mut col = div().flex().flex_col();

        for (i, it) in items.into_iter().enumerate() {
            let on = current == Some(it.sel);
            let sel = it.sel;
            col = col.child(
                div()
                    .id(("run-row", i))
                    .flex()
                    .flex_col()
                    .px_2()
                    .py_1()
                    .cursor_pointer()
                    .when(on, |d| d.bg(sel_bg))
                    .hover(move |s| s.bg(hover))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_small()
                            .text_color(if it.warm { muted } else { fg })
                            .child(Icon::new(it.icon).xsmall().text_color(it.color))
                            .child(div().flex_1().min_w_0().truncate().child(it.title))
                            .child(div().text_color(muted).child(it.elapsed)),
                    )
                    .child(
                        div()
                            .pl_4()
                            .text_small()
                            .text_color(muted)
                            .truncate()
                            .child(it.state),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(sel);
                        this.follow = true;
                        cx.notify();
                    })),
            );
        }
        div()
            .id("run-list")
            .w(px(300.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.border)
            .child(col)
            .into_any_element()
    }

    fn detail(&mut self, sel: Sel, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, hover, mono, danger, warn) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.list_hover,
            theme.mono_font_family.clone(),
            theme.danger,
            theme.warning,
        );
        let now = Instant::now();
        // What to show, read under the lock (test runs) or from the entry (Mix).
        struct D {
            command: SharedString,
            cwd: PathBuf,
            state: SharedString,
            over: bool,
            queued: bool,
            elapsed: String,
            note: Option<SharedString>,
            extra: Vec<String>,
            waiting: bool,
        }
        let id = match sel {
            Sel::Test(id) | Sel::Mix(id) => id,
        };
        let d = match sel {
            Sel::Test(id) => {
                let s = lock(&self.shared);
                let Some(r) = s.run(id) else {
                    return div().into_any_element();
                };
                let mut extra = Vec::new();
                if r.counts.announced > 0 || r.counts.done() > 0 {
                    extra.push(format!(
                        "{} passed · {} failed · {} skipped{}{}",
                        r.counts.passed,
                        r.counts.failed,
                        r.counts.skipped,
                        if r.counts.excluded > 0 {
                            format!(" · {} excluded", r.counts.excluded)
                        } else {
                            String::new()
                        },
                        if r.counts.announced > 0 {
                            format!(" · {} announced", r.counts.announced)
                        } else {
                            String::new()
                        }
                    ));
                }
                if let Some(seed) = r.seed {
                    extra.push(format!("Seed {seed} (MIX_ENV=test)"));
                }
                if r.reason == RunReason::Stale {
                    extra.push("Started by a save (stale tests on save)".to_owned());
                }
                if r.lost > 0 {
                    extra.push(format!(
                        "{} event(s) were lost: some results may be missing",
                        r.lost
                    ));
                }
                D {
                    command: r.command.clone(),
                    cwd: r.cwd.clone(),
                    state: r.phase.label(),
                    over: r.phase.is_over(),
                    queued: matches!(r.phase, RunPhase::Queued { .. }),
                    elapsed: fmt_duration(r.elapsed(now)),
                    note: r.note.clone(),
                    extra,
                    waiting: matches!(r.phase, RunPhase::WaitingForMix { .. }),
                }
            }
            Sel::Mix(id) => {
                let Some(m) = self.mix.iter().find(|m| m.handle.id() == id) else {
                    return div().into_any_element();
                };
                let (_, _, state) = job_state(&m.state, danger, fg, warn, muted);
                let state = self.mix_state_text(m, state);
                let from = m.started.unwrap_or(m.requested);
                D {
                    command: m.command.clone(),
                    cwd: m.cwd.clone(),
                    state,
                    over: matches!(m.state, JobState::Finished(_)),
                    queued: matches!(m.state, JobState::Queued { .. }),
                    elapsed: fmt_duration(m.ended.unwrap_or(now).saturating_duration_since(from)),
                    note: m.warm.then(|| {
                        SharedString::new_static(
                            "Warm-up (opt-in): low priority; your own builds and tests go \
                             first. Cancel stops the whole warm-up.",
                        )
                    }),
                    extra: Vec::new(),
                    waiting: matches!(m.state, JobState::WaitingForMix { .. }),
                }
            }
        };
        // The queue's view (build root) and record (finished).
        let build_root = job_queue()
            .jobs()
            .into_iter()
            .find(|j| j.id == id)
            .map(|j| j.build_root.dir);
        let record = match sel {
            Sel::Mix(_) => self
                .mix
                .iter()
                .find(|m| m.handle.id() == id)
                .and_then(|m| m.record.clone()),
            Sel::Test(_) if d.over => job_queue().records().into_iter().find(|r| r.id == id),
            Sel::Test(_) => None,
        };
        let build_root = build_root.or_else(|| record.as_ref().map(|r| r.build_root.dir.clone()));
        let command = d.command.clone();
        let warm_row =
            matches!(sel, Sel::Mix(_)) && self.mix.iter().any(|m| m.warm && m.handle.id() == id);
        let mut head = div().flex().flex_col().px_2().py_1().text_small();
        head = head.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(mono.clone())
                        .text_color(fg)
                        .child(format!("$ {}", d.command)),
                )
                .child(small_button(
                    "run-copy",
                    IconName::Copy,
                    "Copy",
                    hover,
                    border,
                    cx.listener(move |_, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()));
                        cx.emit(DockEvent::Notice("Command copied".into()));
                    }),
                ))
                .when(!d.over, |row| {
                    row.child(small_button(
                        "run-stop",
                        if d.queued || warm_row {
                            IconName::CircleX
                        } else {
                            IconName::Square
                        },
                        if warm_row {
                            "Cancel warm-up"
                        } else if d.queued {
                            "Cancel"
                        } else {
                            "Stop"
                        },
                        hover,
                        border,
                        cx.listener(move |this, _, _, cx| {
                            this.selected = Some(sel);
                            this.stop_selected(cx);
                        }),
                    ))
                }),
        );
        let mut place = format!("in {}", d.cwd.display());
        if let Some(b) = build_root {
            place.push_str(&format!(" · build root {}", b.display()));
        }
        head = head.child(div().text_color(muted).truncate().child(place));
        let mut facts = vec![d.elapsed];
        facts.extend(d.extra);
        head = head.child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .text_color(if d.waiting { warn } else { fg })
                        .child(d.state.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(muted)
                        .child(facts.join(" · ")),
                ),
        );
        if let Some(n) = &d.note {
            head = head.child(div().text_color(warn).child(n.clone()));
        }
        if let Some(r) = record {
            let names: Vec<String> = r
                .env_names
                .iter()
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            let mut line = record_line(&r);
            if !names.is_empty() {
                line.push_str(&format!(" · env set: {}", names.join(", ")));
            }
            head = head.child(div().text_color(muted).truncate().child(line));
        }
        // Output.
        let view = self.readable_of(sel, &d.cwd, d.over, cx);
        let body = div().flex_1().min_h_0().child(view).into_any_element();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(head.border_b_1().border_color(border))
            .child(body)
            .into_any_element()
    }
}

impl Render for RunDock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        if current.is_none() {
            // Nothing has run (ADR 1043): a centred empty state with the next action.
            let (trusted, blocked) = {
                let t = self.tests.read(cx);
                (t.trusted(), t.blocked())
            };
            let body = format!(
                "Test runs and Mix tasks show here. Run tests from the gutter or the Tests \
                 view, and Mix tasks from the Command Palette ({}).",
                crate::actions::shortcut_label("Ctrl+Shift+P")
            );
            return div()
                .track_focus(&self.focus)
                .size_full()
                .child(crate::design::ui::dock_empty_state(
                    IconName::Play,
                    "Nothing Has Run Yet",
                    body,
                    Some(run_all_button("run-dock-run-all", trusted, blocked, cx)),
                    cx,
                ))
                .into_any_element();
        }
        let list = self.list(current, cx);
        let detail = match current {
            Some(sel) => self.detail(sel, cx),
            None => div().flex_1().into_any_element(),
        };
        let muted = cx.theme().muted_foreground;
        let yields = job_queue().user_work_running() > 0;
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .when(yields, |d| {
                d.child(
                    div()
                        .px_2()
                        .py(px(2.))
                        .text_small()
                        .text_color(muted)
                        .child("Expert yields to your build: completions and diagnostics may be slower until it ends."),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(list)
                    .child(detail),
            )
            .into_any_element()
    }
}

/// An empty state's next action: Run All Tests, or Trust Folder… in Restricted Mode (ADR
/// 1041), or Run All Tests disabled with the reason in its tooltip.
fn run_all_button(
    id: &'static str,
    trusted: bool,
    blocked: Option<SharedString>,
    _cx: &App,
) -> AnyElement {
    use gpui_kit::component::Disableable as _;
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    if !trusted {
        return Button::new(id)
            .label("Trust Folder…")
            .primary()
            .small()
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::actions::TrustFolder), cx)
            })
            .into_any_element();
    }
    let b = Button::new(id).label("Run All Tests").primary().small();
    match blocked {
        Some(why) => b
            .disabled(true)
            .tooltip(format!("Disabled: {why}"))
            .into_any_element(),
        None => b
            .on_click(|_, window, cx| {
                window.dispatch_action(Box::new(crate::actions::RunAllTests), cx)
            })
            .into_any_element(),
    }
}

fn small_button(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    hover: Hsla,
    border: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .rounded(radius::SM)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(Icon::new(icon).xsmall())
        .child(label)
        .on_click(on_click)
}

fn phase_icon(
    p: &RunPhase,
    danger: Hsla,
    success: Hsla,
    warn: Hsla,
    muted: Hsla,
) -> (IconName, Hsla) {
    use ide_exunit::Outcome;
    match p {
        RunPhase::Queued { .. } => (IconName::CircleDashed, muted),
        RunPhase::Running => (IconName::LoaderCircle, muted),
        RunPhase::WaitingForMix { .. } => (IconName::Hourglass, warn),
        RunPhase::StartFailed(_) => (IconName::CircleX, danger),
        RunPhase::Finished(Outcome::Passed) => (IconName::CircleCheck, success),
        RunPhase::Finished(Outcome::Cancelled) => (IconName::CircleMinus, muted),
        RunPhase::Finished(Outcome::NothingRan) => (IconName::CircleMinus, warn),
        RunPhase::Finished(_) => (IconName::CircleX, danger),
    }
}

fn job_state(
    s: &JobState,
    danger: Hsla,
    success: Hsla,
    warn: Hsla,
    muted: Hsla,
) -> (IconName, Hsla, SharedString) {
    match s {
        JobState::Queued { position: 1, .. } => {
            (IconName::CircleDashed, muted, "Queued (next)".into())
        }
        JobState::Queued { position, .. } => (
            IconName::CircleDashed,
            muted,
            format!("Queued ({position} ahead)").into(),
        ),
        JobState::Running { .. } => (IconName::LoaderCircle, muted, "Running".into()),
        JobState::WaitingForMix { lock, held_by, .. } => (
            IconName::Hourglass,
            warn,
            RunPhase::WaitingForMix {
                lock: *lock,
                held_by: *held_by,
            }
            .label(),
        ),
        JobState::Finished(o) => match o {
            JobOutcome::Completed { exit } if o.success() => {
                let _ = exit;
                (IconName::CircleCheck, success, "Finished (exit 0)".into())
            }
            JobOutcome::Completed { exit } => (
                IconName::CircleX,
                danger,
                format!("Finished ({})", exit_text(exit.as_ref())).into(),
            ),
            JobOutcome::Cancelled { .. } => (IconName::CircleMinus, muted, "Cancelled".into()),
            JobOutcome::Revoked { .. } => (
                IconName::CircleMinus,
                muted,
                "Stopped: trust revoked".into(),
            ),
            JobOutcome::FailedToSpawn { message, .. } => (
                IconName::CircleX,
                danger,
                format!("Could not start: {message}").into(),
            ),
        },
    }
}

fn exit_text(e: Option<&ide_proc::ExitInfo>) -> String {
    match e {
        Some(ide_proc::ExitInfo::Code(c)) => format!("exit {c}"),
        Some(ide_proc::ExitInfo::Signal(s)) => format!("signal {s}"),
        None => "exit unknown".to_owned(),
    }
}

/// One line of a finished job's record.
fn record_line(r: &Record) -> String {
    let ran = r
        .started
        .and_then(|s| r.stopped.duration_since(s).ok())
        .unwrap_or_default();
    let exit = match &r.outcome {
        JobOutcome::Completed { exit } => exit_text(exit.as_ref()),
        JobOutcome::Cancelled { exit, .. } => format!("cancelled, {}", exit_text(exit.as_ref())),
        JobOutcome::Revoked { .. } => "trust revoked".to_owned(),
        JobOutcome::FailedToSpawn { message, .. } => format!("not started: {message}"),
    };
    let tc = match (&r.toolchain.elixir_version, &r.toolchain.otp_version) {
        (Some(e), Some(o)) => format!("Elixir {e} / OTP {o}"),
        (Some(e), None) => format!("Elixir {e}"),
        _ => "toolchain unknown".to_owned(),
    };
    let mut line = format!(
        "{exit} · ran {} · queued {} · waited for Mix {} · {tc} · MIX_ENV={}",
        fmt_duration(ran),
        fmt_duration(r.queue_wait),
        fmt_duration(r.mix_lock_wait),
        r.mix_env
    );
    if r.yields > 0 {
        line.push_str(&format!(" · made way for a user job {}×", r.yields));
    }
    if r.promoted {
        line.push_str(" · raised to normal priority for a user job");
    }
    line
}

/// `mix <task> <args>` for a Mix job, as typed.
pub fn mix_command(kind: &JobKind, args: &[String]) -> String {
    let mut s = format!("mix {}", kind.task());
    for a in args {
        s.push(' ');
        if a.is_empty() || a.contains([' ', '"', '\'', '$', '`', '\\']) {
            s.push('"');
            s.push_str(a);
            s.push('"');
        } else {
            s.push_str(a);
        }
    }
    s
}

/// What the TEST RESULTS panel asks the workspace for.
pub enum ResultsEvent {
    /// Open a file at a one-based line.
    Open(PathBuf, u32),
    /// Run a rerun command (same seed).
    Rerun(ide_exunit::RerunCommand, SharedString),
    /// Rerun every failing test.
    RerunFailed,
    /// A transient message.
    Notice(SharedString),
    /// Show a test's log as readable output (O-01).
    Readable(SharedString, &'static str),
    /// Go to Suspect for this failure (O-02).
    Suspect(View),
}

/// The TEST RESULTS tab: one test's failure cockpit.
pub struct ResultsPanel {
    tests: Entity<TestsService>,
    node: Option<NodeId>,
    view: Option<View>,
    /// The plain-language notes of `view`'s failures (N-01), made off the UI thread.
    notes: Vec<Option<crate::learn_ui::explain::FailureNote>>,
    error: Option<SharedString>,
    loading: bool,
    /// The results version the view was built at (rebuild when the node's result changes).
    built_at: u64,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<ResultsEvent> for ResultsPanel {}

impl Focusable for ResultsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ResultsPanel {
    /// What TEST RESULTS shows, for the journey probe (ADR 1000): the test, each failure's
    /// message and sides, ExUnit's report, the captured log and console, and the notes.
    pub fn journey_json(&self) -> serde_json::Value {
        let Some(v) = &self.view else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "module": v.module,
            "name": v.name,
            "failures": v.failures.iter().map(|f| serde_json::json!({
                "exception": f.exception,
                "message": f.message,
                "left": f.assertion.as_ref().and_then(|a| a.assertion.left.clone()),
                "right": f.assertion.as_ref().and_then(|a| a.assertion.right.clone()),
                "expr": f.assertion.as_ref().and_then(|a| a.assertion.expr.clone()),
            })).collect::<Vec<_>>(),
            "formatted": v.formatted,
            "logs": v.logs.text,
            "console": v.console.as_ref().map(|c| c.text.clone()),
            "notes": self.notes.iter().flatten().map(|n| serde_json::json!({
                "title": n.e.title,
                "body": n.e.body,
            })).collect::<Vec<_>>(),
        })
    }

    /// The failure shown, if the test failed (Go to Suspect, O-02).
    pub fn failure(&self) -> Option<View> {
        self.view.clone().filter(|v| !v.failures.is_empty())
    }

    /// The panel over `tests`.
    pub fn new(tests: Entity<TestsService>, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&tests, |this, _, ev: &super::TestsEvent, cx| {
            if let super::TestsEvent::Changed { .. } = ev {
                this.maybe_rebuild(cx);
            }
        });
        Self {
            tests,
            node: None,
            view: None,
            notes: Vec::new(),
            error: None,
            loading: false,
            built_at: 0,
            focus: cx.focus_handle(),
            _sub: sub,
        }
    }

    /// Shows `node`'s latest result.
    pub fn show(&mut self, node: NodeId, cx: &mut Context<Self>) {
        self.node = Some(node);
        self.build(cx);
    }

    /// Opened without a selection (Show Test Results, a run ending with
    /// failures): show the first failing test instead of an empty panel, so
    /// the cockpit lands on the failure (ADR 0622). A node the user picked
    /// stays shown.
    pub fn show_first_failure(&mut self, cx: &mut Context<Self>) {
        if self.node.is_some() {
            return;
        }
        let first = {
            let shared = self.tests.read(cx).shared();
            let s = lock(&shared);
            s.catalog.failures().next()
        };
        if let Some(node) = first {
            self.show(node, cx);
        }
    }

    /// Nothing shown (folder changed).
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.node = None;
        self.view = None;
        self.error = None;
        cx.notify();
    }

    fn result_key(&self, cx: &App) -> u64 {
        let Some(node) = self.node else { return 0 };
        let shared = self.tests.read(cx).shared();
        let s = lock(&shared);
        if node.0 as usize >= s.catalog.nodes().len() {
            return 0;
        }
        s.catalog
            .node(node)
            .result
            .as_ref()
            .map_or(0, |r| (r.run.0 as u64) << 32 | u64::from(r.record))
    }

    fn maybe_rebuild(&mut self, cx: &mut Context<Self>) {
        if self.node.is_some() && !self.loading && self.result_key(cx) != self.built_at {
            self.build(cx);
        }
    }

    fn build(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.node else { return };
        self.loading = true;
        self.built_at = self.result_key(cx);
        let weak = cx.entity().downgrade();
        self.tests.update(cx, |t, cx| {
            t.failure_view(node, cx, move |_, r, cx| {
                weak.update(cx, |this, cx| {
                    this.loading = false;
                    match r {
                        Ok(v) => {
                            this.explain_view(&v, cx);
                            this.view = Some(v);
                            this.error = None;
                        }
                        Err(e) => {
                            this.view = None;
                            this.error = Some(e);
                        }
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        cx.notify();
    }

    /// Makes the notes of `v` off the UI thread (they read the raising line's source).
    fn explain_view(&mut self, v: &View, cx: &mut Context<Self>) {
        self.notes.clear();
        let v = v.clone();
        cx.spawn(async move |this, cx| {
            let shown = v.clone();
            let notes = cx
                .background_executor()
                .spawn(async move { crate::learn_ui::explain::failure_notes(&v) })
                .await;
            this.update(cx, |this, cx| {
                if this
                    .view
                    .as_ref()
                    .is_some_and(|w| std::sync::Arc::ptr_eq(w, &shown))
                {
                    this.notes = notes;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ResultsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (failing, blocked, trusted, ran) = {
            let t = self.tests.read(cx);
            // `active_run` locks `shared` itself: read it before taking the lock (a second
            // lock on this thread hangs the window, ADR 0957).
            let active = t.active_run().is_some();
            let s = lock(&t.shared);
            (
                s.catalog.failures().count(),
                t.blocked(),
                t.trusted(),
                active || !s.catalog.runs().is_empty(),
            )
        };
        // Before any run (ADR 1043): an empty state with the next action, not "0 failing
        // tests" over an empty panel.
        if !ran && self.view.is_none() && self.error.is_none() && !self.loading {
            return div()
                .track_focus(&self.focus)
                .size_full()
                .child(crate::design::ui::dock_empty_state(
                    IconName::FlaskConical,
                    "No Test Results Yet",
                    "Each failure shows here with its assertion, both sides and the log.",
                    Some(run_all_button("results-run-all", trusted, blocked, cx)),
                    cx,
                ))
                .into_any_element();
        }
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(26.))
            .text_small()
            .text_color(muted)
            .child(match failing {
                0 => "No failing tests".to_owned(),
                1 => "1 failing test".to_owned(),
                n => format!("{n} failing tests"),
            })
            .child(div().flex_1())
            .when(failing > 0, |d| {
                let tip: SharedString = match &blocked {
                    Some(why) => format!("Disabled: {why}").into(),
                    None => "mix test --failed (in each application with failures)".into(),
                };
                let enabled = blocked.is_none();
                d.child(
                    div()
                        .id("results-rerun-failed")
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .rounded(radius::SM)
                        .when(enabled, |d| d.cursor_pointer())
                        .child(Icon::new(IconName::RotateCcw).xsmall())
                        .child("Rerun All Failed")
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .when(enabled, |d| {
                            d.on_click(
                                cx.listener(|_, _, _, cx| cx.emit(ResultsEvent::RerunFailed)),
                            )
                        }),
                )
            });
        let body: AnyElement = match (&self.view, &self.error) {
            (Some(v), _) => {
                let weak = cx.entity().downgrade();
                let act = move |a: PanelAction| -> failure::Handler {
                    let weak = weak.clone();
                    Box::new(move |_, _, cx: &mut App| {
                        let a = a.clone();
                        weak.update(cx, |this, cx| match a {
                            PanelAction::Open(p, l) => cx.emit(ResultsEvent::Open(p, l)),
                            PanelAction::Rerun(c, t) => cx.emit(ResultsEvent::Rerun(c, t)),
                            PanelAction::Copy(text, what) => {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                                cx.emit(ResultsEvent::Notice(what.into()));
                            }
                            PanelAction::Readable(text, title) => {
                                cx.emit(ResultsEvent::Readable(text, title))
                            }
                            PanelAction::Suspect => {
                                if let Some(v) = this.view.clone() {
                                    cx.emit(ResultsEvent::Suspect(v))
                                }
                            }
                        })
                        .ok();
                    })
                };
                div()
                    .id("results-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(failure::render(v, &act, blocked.as_ref(), &self.notes, cx))
                    .into_any_element()
            }
            (None, Some(e)) => div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child(e.clone())
                .into_any_element(),
            (None, None) if self.loading => div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child("Loading…")
                .into_any_element(),
            (None, None) => div()
                .flex_1()
                .min_h_0()
                .child(crate::design::ui::dock_empty_state(
                    IconName::MousePointerClick,
                    "No Test Selected",
                    "Select a test in the Tests view to see its latest result.",
                    None,
                    cx,
                ))
                .into_any_element(),
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .into_any_element()
    }
}
