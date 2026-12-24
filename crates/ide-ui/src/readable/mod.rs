//! Readable output (O-01; ADRs 0790–0809): program output as entries — a crash card, a
//! request with its queries, a compile error with the errors it caused — instead of a flood
//! of lines, with the raw text one toggle away.
//!
//! The recogniser is `ide-output` (GPUI-free). [`model::Readable`] holds its output, rows,
//! expansion and filter behind a mutex the [`feed`] threads push into; this view draws the
//! rows on screen with a `uniform_list` (every row the same height, ADR 0800), so a 50,000
//! line flood costs what is visible. Used by the run console, the RUN dock's job output,
//! the generators' output and Paste as Readable Output / Open Last Error in Readable View.

pub mod feed;
pub mod model;
pub mod perf;

use std::sync::{Arc, Mutex};

use gpui_kit::base::Selectable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_output::display;
use ide_output::rows::RowKind;
use ide_output::{Entry, EntryId, Kind, Level};
use ide_term::links::Link;

use crate::design::{self, TypeScale as _, icon, radius, space};
use crate::runtime_ui::log::LogBuf;
use model::{Shared, lock};

type Lucide = gpui_kit::assets::IconName;

/// Row height (every row: the list is uniform).
const ROW_H: Pixels = px(20.);
/// Indentation per nesting level.
const INDENT: f32 = 14.;
/// The accent bar at a card's left edge.
const ACCENT_W: Pixels = px(2.);
/// The search field's width.
const SEARCH_W: Pixels = px(220.);
/// The explanation card's width.
const EXPLAIN_W: Pixels = px(460.);
/// The explanation card's height before it scrolls.
const EXPLAIN_H: Pixels = px(300.);
/// Width of the time column.
const TIME_W: Pixels = px(84.);
/// Width of the level column.
const LEVEL_W: Pixels = px(56.);
/// A separator's thickness.
const HAIRLINE: Pixels = px(1.);

/// What the view asks its host for.
pub enum ReadableEvent {
    /// A `path:line` link was clicked (the row's text and the link).
    Link(String, Link),
    /// Show a process in the runtime view (its registered name).
    ShowProcess(String),
    /// A message for the status bar.
    Notice(SharedString),
    /// Go to Suspect for an entry (O-02): its suspect line and fixes.
    Suspect(EntryId),
}

/// See the module docs.
pub struct ReadableView {
    model: Shared,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    follow: bool,
    /// The search field (made at the first draw, which has the window).
    search: Option<Entity<InputState>>,
    /// The explanation card that is open: entry and Markdown.
    explain: Option<(EntryId, SharedString)>,
    raw: bool,
    /// The console's open last line (no line break yet), shown after the entries.
    tail: Option<Arc<Mutex<LogBuf>>>,
    /// A live run is attached: crash cards link to their process.
    live: bool,
    seen: u64,
    wake: Option<Task<()>>,
    /// A second feed's wake-up (the Logger handler).
    wake_extra: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<ReadableEvent> for ReadableView {}

impl Focusable for ReadableView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ReadableView {
    /// A view of `model`, redrawn whenever `wake` fires.
    pub fn new(model: Shared, wake: async_channel::Receiver<()>, cx: &mut Context<Self>) -> Self {
        let mut v = Self {
            model,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            follow: true,
            search: None,
            explain: None,
            raw: false,
            tail: None,
            live: false,
            seen: 0,
            wake: None,
            wake_extra: None,
            _subs: Vec::new(),
        };
        v.listen(wake, cx);
        v
    }

    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some(s) = &self.search {
            return s.clone();
        }
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter output"));
        self._subs
            .push(cx.subscribe(&search, |this, s, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    let q = s.read(cx).value().to_string();
                    this.update_filter(cx, |f| f.query = q);
                }
            }));
        self.search = Some(search.clone());
        search
    }

    /// Replaces the model (a new run) and its wake-up.
    pub fn set_model(
        &mut self,
        model: Shared,
        wake: async_channel::Receiver<()>,
        cx: &mut Context<Self>,
    ) {
        // The new model keeps the user's filter.
        let filter = lock(&self.model).filter.clone();
        lock(&model).set_filter(filter);
        self.model = model;
        self.follow = true;
        self.explain = None;
        self.wake_extra = None;
        self.listen(wake, cx);
        cx.notify();
    }

    /// The model.
    pub fn model(&self) -> &Shared {
        &self.model
    }

    /// The console's buffer: Raw shows it, and Readable its open last line.
    pub fn set_tail(&mut self, tail: Option<Arc<Mutex<LogBuf>>>) {
        self.tail = tail;
    }

    /// Whether a live run is attached (process links).
    pub fn set_live(&mut self, live: bool, cx: &mut Context<Self>) {
        if self.live != live {
            self.live = live;
            cx.notify();
        }
    }

    /// Raw mode is on.
    pub fn is_raw(&self) -> bool {
        self.raw
    }

    fn listen(&mut self, rx: async_channel::Receiver<()>, cx: &mut Context<Self>) {
        self.wake = Some(cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.changed(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// Also redraw when `rx` fires (a second feed of the same model).
    pub fn listen_extra(&mut self, rx: async_channel::Receiver<()>, cx: &mut Context<Self>) {
        self.wake_extra = Some(cx.spawn(async move |this, cx| {
            while rx.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.changed(cx)).is_err() {
                    break;
                }
            }
        }));
    }

    /// The console's buffer grew (Raw shows it directly).
    pub fn raw_arrived(&mut self, cx: &mut Context<Self>) {
        if self.raw {
            if self.follow {
                self.scroll.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    /// New rows: redraw, and stay at the end while following.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let v = lock(&self.model).rows_version;
        if v != self.seen || self.raw {
            self.seen = v;
            if self.follow {
                self.scroll.scroll_to_bottom();
            }
            cx.notify();
        }
    }

    // ---- commands ----------------------------------------------------------------

    /// Readable ⇄ Raw.
    pub fn toggle_raw(&mut self, cx: &mut Context<Self>) {
        self.raw = !self.raw;
        self.follow = true;
        cx.notify();
    }

    /// Errors only on or off.
    pub fn toggle_errors_only(&mut self, cx: &mut Context<Self>) {
        self.update_filter(cx, |f| f.errors_only = !f.errors_only);
    }

    /// Show only what came after the last recompile or save.
    pub fn toggle_only_new(&mut self, cx: &mut Context<Self>) {
        self.update_filter(cx, |f| f.only_new = !f.only_new);
    }

    /// The next minimum level: all, info, warning, error.
    pub fn cycle_level(&mut self, cx: &mut Context<Self>) {
        self.update_filter(cx, |f| {
            f.min_level = match f.min_level {
                None => Some(Level::Info),
                Some(Level::Debug) | Some(Level::Info) | Some(Level::Notice) => {
                    Some(Level::Warning)
                }
                Some(Level::Warning) => Some(Level::Error),
                Some(_) => None,
            }
        });
    }

    /// Pause or resume the rows (the output keeps being read).
    pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        let mut m = lock(&self.model);
        let p = !m.paused;
        m.set_paused(p);
        drop(m);
        if !p {
            self.follow = true;
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Follow the end again.
    pub fn follow_end(&mut self, cx: &mut Context<Self>) {
        self.follow = true;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Focus the search field.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.raw = false;
        let s = self.search_field(window, cx);
        s.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// A "since last save" marker before the next entry.
    pub fn mark(&mut self, label: &'static str, cx: &mut Context<Self>) {
        let mut m = lock(&self.model);
        m.out.mark(label);
        m.relayout();
        drop(m);
        cx.notify();
    }

    /// Opens and scrolls to the newest error. Returns whether there was one.
    pub fn reveal_last_error(&mut self, cx: &mut Context<Self>) -> bool {
        let id = lock(&self.model).last_error();
        match id {
            Some(id) => {
                self.reveal(id, cx);
                true
            }
            None => false,
        }
    }

    /// Opens entry `id` and scrolls to it (no longer following).
    pub fn reveal(&mut self, id: EntryId, cx: &mut Context<Self>) {
        self.raw = false;
        let mut m = lock(&self.model);
        m.open_entry(id);
        let at = m.row_of(id);
        drop(m);
        if let Some(i) = at {
            self.follow = false;
            self.scroll.scroll_to_item(i, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// The screenshot driver: scrolls to the first entry of a kind (`crash`, `trace`,
    /// `request`, `cascade`) and opens what it shows. `trace` is the last exception with a
    /// trace, opened inside its request if it has one.
    pub fn show_first(&mut self, kind: &str, cx: &mut Context<Self>) {
        let mut m = lock(&self.model);
        if kind == "trace" {
            let found = m
                .out
                .entries()
                .rev()
                .find(|e| e.kind == Kind::Exception && e.frames.len() > 3)
                .map(|e| (e.id, e.parent));
            let Some((id, parent)) = found else { return };
            if let Some(p) = parent {
                m.open_entry(p);
            }
            m.open_entry(id);
            let at = m.row_of(parent.unwrap_or(id));
            drop(m);
            self.follow = false;
            if let Some(i) = at {
                self.scroll
                    .scroll_to_item(i.saturating_sub(2), ScrollStrategy::Top);
            }
            cx.notify();
            return;
        }
        let id = m
            .out
            .entries()
            .find(|e| {
                e.parent.is_none()
                    && match kind {
                        "crash" => e.kind == Kind::Crash,
                        "request" => e.request.as_ref().is_some_and(|r| r.error.is_some()),
                        "cascade" => e.compile.as_ref().is_some_and(|c| c.likely_cause),
                        _ => false,
                    }
            })
            .map(|e| e.id);
        let Some(id) = id else { return };
        if kind == "request" {
            let err = m.out.get(id).and_then(|e| e.request.as_ref()?.error);
            m.open_entry(id);
            if let Some(err) = err {
                m.open_entry(err);
            }
        } else {
            m.open_entry(id);
            if kind == "crash" {
                // The card with its state open, as a tree (masked).
                m.toggle_term(id, ide_output::rows::Field::State);
                m.force_relayout();
            }
        }
        let at = m.row_of(id);
        drop(m);
        self.follow = false;
        if let Some(i) = at {
            self.scroll
                .scroll_to_item(i.saturating_sub(2), ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn update_filter(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut ide_output::Filter)) {
        let mut m = lock(&self.model);
        let mut filter = m.filter.clone();
        f(&mut filter);
        m.set_filter(filter);
        drop(m);
        if self.follow {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    fn click(&mut self, i: usize, cx: &mut Context<Self>) {
        let mut m = lock(&self.model);
        let Some(row) = m.row(i) else { return };
        if row.kind == RowKind::Explain {
            let md = m.out.get(row.entry).and_then(|e| {
                let x = display::explanation(e)?;
                let msg = display::headline(&m.out, e);
                let keys = crate::whats_new::keys_for(&crate::actions::ApplySuggestedFix, cx);
                Some(SharedString::from(
                    crate::learn_ui::explain::popover_markdown(
                        &msg,
                        &x,
                        None,
                        keys.first().map_or("", |k| k.as_ref()),
                    ),
                ))
            });
            drop(m);
            self.explain = md.map(|md| (row.entry, md));
            cx.notify();
            return;
        }
        // A request that raised opens its error.
        if row.kind == RowKind::Head
            && let Some(err) = m
                .out
                .get(row.entry)
                .and_then(|e| e.request.as_deref())
                .and_then(|r| r.error)
            && !m.out.get(row.entry).is_some_and(|e| m.exp.is_open(e))
        {
            let req = row.entry;
            m.open_entry(req);
            m.open_entry(err);
            drop(m);
            cx.notify();
            return;
        }
        if m.activate(i) {
            drop(m);
            cx.notify();
        }
    }

    fn copy_entry(&mut self, id: EntryId, cx: &mut Context<Self>) {
        let m = lock(&self.model);
        let Some(e) = m.out.get(id) else { return };
        let text = display::copy_text(&m.out, e);
        drop(m);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        cx.emit(ReadableEvent::Notice(
            "Entry copied (secrets masked)".into(),
        ));
    }

    /// Copies the raw output, as Raw shows it (the program's own text, unmasked).
    pub fn copy_all(&mut self, cx: &mut Context<Self>) {
        let mut s = String::new();
        if let Some(t) = &self.tail {
            let b = t.lock().unwrap_or_else(|e| e.into_inner());
            for i in 0..b.len() {
                s.push_str(b.line(i));
                s.push('\n');
            }
        } else {
            let m = lock(&self.model);
            for abs in m.out.first_line()..m.out.end_line() {
                s.push_str(m.out.line(abs));
                s.push('\n');
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(s));
        cx.emit(ReadableEvent::Notice("Raw output copied".into()));
    }

    // ---- rendering -----------------------------------------------------------------

    fn toolbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let search = self.search_field(window, cx);
        let p = *design::colors(cx);
        let m = lock(&self.model);
        let filter = m.filter.clone();
        let paused = m.paused;
        let new_n = m.new_while_paused();
        let has_markers = !m.out.markers().is_empty();
        let apps: Vec<String> = m.out.classifier().apps().map(str::to_owned).collect();
        let stats = m.out.stats();
        drop(m);
        let w = cx.entity().downgrade();
        let n_filters = usize::from(filter.min_level.is_some())
            + usize::from(filter.errors_only)
            + usize::from(filter.application.is_some())
            + usize::from(filter.only_new);
        let level_label = match filter.min_level {
            None => "All levels",
            Some(Level::Warning) => "Warnings and above",
            Some(Level::Error) => "Errors and above",
            Some(_) => "Info and above",
        };
        let w1 = w.clone();
        let filter_btn = Button::new("ro-filter")
            .label(if n_filters > 0 {
                SharedString::from(format!("Filter · {n_filters}"))
            } else {
                "Filter".into()
            })
            .icon(Icon::new(Lucide::Funnel))
            .ghost()
            .small()
            .selected(n_filters > 0)
            .dropdown_menu(move |mut menu, _, _| {
                let set = |f: Box<dyn Fn(&mut ide_output::Filter)>| {
                    let w = w1.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        w.update(cx, |this, cx| this.update_filter(cx, |x| f(x)))
                            .ok();
                    }
                };
                menu = menu.label("Level");
                for (label, lv) in [
                    ("All levels", None),
                    ("Info and above", Some(Level::Info)),
                    ("Warnings and above", Some(Level::Warning)),
                    ("Errors and above", Some(Level::Error)),
                ] {
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(filter.min_level == lv)
                            .on_click(set(Box::new(move |f| f.min_level = lv))),
                    );
                }
                menu = menu.separator().item(
                    PopupMenuItem::new("Errors Only")
                        .checked(filter.errors_only)
                        .on_click(set(Box::new(|f| f.errors_only = !f.errors_only))),
                );
                if has_markers {
                    menu = menu.item(
                        PopupMenuItem::new("Show Only New (since the last recompile or save)")
                            .checked(filter.only_new)
                            .on_click(set(Box::new(|f| f.only_new = !f.only_new))),
                    );
                }
                if !apps.is_empty() {
                    menu = menu.separator().label("Application").item(
                        PopupMenuItem::new("All applications")
                            .checked(filter.application.is_none())
                            .on_click(set(Box::new(|f| f.application = None))),
                    );
                    for a in &apps {
                        let a2 = a.clone();
                        menu = menu.item(
                            PopupMenuItem::new(SharedString::from(a.clone()))
                                .checked(filter.application.as_deref() == Some(a.as_str()))
                                .on_click(set(Box::new(move |f| f.application = Some(a2.clone())))),
                        );
                    }
                }
                menu
            });
        let raw = self.raw;
        let seg = |id: &'static str, label: &'static str, on: bool, cx: &mut Context<Self>| {
            Button::new(id)
                .label(label)
                .ghost()
                .small()
                .selected(on)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.raw == on {
                        this.toggle_raw(cx);
                    }
                }))
        };
        let summary: SharedString = if raw {
            format!("{} lines", group(stats.lines)).into()
        } else {
            format!(
                "{} entries · {} lines",
                group(stats.entries),
                group(stats.lines)
            )
            .into()
        };
        div()
            .h(design::size::ICON_BUTTON)
            .flex_none()
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .bg(p.panel)
            .child(seg("ro-readable", "Readable", !raw, cx))
            .child(seg("ro-raw", "Raw", raw, cx))
            .child(div().w(HAIRLINE).h(space::S4).bg(p.border).mx(space::S1))
            .when(!raw, |d| {
                d.child(
                    div().w(SEARCH_W).flex_none().child(
                        Input::new(&search).xsmall().cleanable(true).prefix(
                            Icon::new(Lucide::Search)
                                .size(icon::XS)
                                .text_color(p.text_subtle),
                        ),
                    ),
                )
                .child(filter_btn)
                .when(level_label != "All levels", |d| {
                    d.child(
                        div()
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(level_label),
                    )
                })
            })
            .child(design::ui::spacer())
            .child(
                div()
                    .text_caption()
                    .text_color(p.text_subtle)
                    .whitespace_nowrap()
                    .child(summary),
            )
            .when(paused && new_n > 0, |d| {
                d.child(design::ui::badge(
                    format!("{} new", group(u64::from(new_n))),
                    Some(design::ui::Tone::Warning),
                    cx,
                ))
            })
            .child(
                Button::new("ro-pause")
                    .icon(Icon::new(if paused {
                        IconName::Play
                    } else {
                        IconName::Pause
                    }))
                    .ghost()
                    .xsmall()
                    .selected(paused)
                    .tooltip(if paused { "Resume" } else { "Pause" })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pause(cx))),
            )
            .child(
                Button::new("ro-follow")
                    .icon(Icon::new(IconName::ArrowDown))
                    .ghost()
                    .xsmall()
                    .selected(self.follow)
                    .tooltip("Follow the end")
                    .on_click(cx.listener(|this, _, _, cx| this.follow_end(cx))),
            )
            .child(
                Button::new("ro-copy-all")
                    .icon(Icon::new(IconName::Copy))
                    .ghost()
                    .xsmall()
                    .tooltip("Copy the raw output")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_all(cx))),
            )
            .into_any_element()
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t0 = perf::armed().then(std::time::Instant::now);
        let out = self.rows_elements(range, cx);
        if let Some(t) = t0 {
            perf::add_work(t.elapsed());
        }
        out
    }

    fn rows_elements(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let me = cx.entity().downgrade();
        let m = lock(&self.model);
        let n = m.rows.len();
        let live = self.live;
        let query = m.filter.query.to_lowercase();
        let mut out = Vec::with_capacity(range.len());
        let mut buf = String::new();
        for i in range {
            if i >= n {
                // The console's lines not taken yet: the open last line, and lines a
                // redraw can still reach (ADR 1161).
                let text = self
                    .tail
                    .as_ref()
                    .map(|t| {
                        let b = t.lock().unwrap_or_else(|e| e.into_inner());
                        b.line(b.settled() + (i - n)).to_owned()
                    })
                    .unwrap_or_default();
                out.push(
                    base_row(("ro-tail", i), &mono, p)
                        .pl(space::S2)
                        .text_color(p.text_muted)
                        .child(SharedString::from(text))
                        .into_any_element(),
                );
                continue;
            }
            let Some(row) = m.row(i) else { break };
            let Some(e) = m.out.get(row.entry) else {
                out.push(base_row(("ro", i), &mono, p).into_any_element());
                continue;
            };
            let accent = accent_of(e, p);
            let tint = tint_of(e, p);
            let indent = px(INDENT * f32::from(row.depth));
            let mut d = base_row(("ro", i), &mono, p)
                .when_some(tint, |d, t| d.bg(t))
                .child(
                    div()
                        .w(ACCENT_W)
                        .h_full()
                        .flex_none()
                        .when_some(accent, |d, a| d.bg(a)),
                )
                .child(div().w(indent).flex_none());
            let w = me.clone();
            let link_cb = move |text: String, l: Link, _: &mut Window, cx: &mut App| {
                w.update(cx, |_, cx| cx.emit(ReadableEvent::Link(text, l)))
                    .ok();
            };
            match row.kind {
                RowKind::Head => {
                    d = self.head(d, i, e, &m, live, p, cx);
                }
                RowKind::Marker(k) => {
                    buf = display::row_text(&m.out, &row);
                    let _ = k;
                    d = d
                        .gap(space::S2)
                        .text_caption()
                        .text_color(p.info)
                        .child(div().w(space::S4).h(HAIRLINE).bg(p.info))
                        .child(SharedString::from(std::mem::take(&mut buf)))
                        .child(div().flex_1().h(HAIRLINE).bg(p.border));
                }
                RowKind::Line(_) | RowKind::Reason(_) => {
                    let text = display::row_text(&m.out, &row);
                    let strong = matches!(row.kind, RowKind::Reason(_));
                    d = d.child(chevron_gap()).child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(if strong { p.danger } else { p.text })
                            .child(crate::terminal::linked_text(
                                ("ro-line", i),
                                text.into(),
                                p.link,
                                link_cb,
                            )),
                    );
                }
                RowKind::Frame(k) => {
                    let text = display::row_text(&m.out, &row);
                    let f = &e.frames[k as usize];
                    let project = f.side == ide_output::frames::Side::Project;
                    let first = e
                        .first_project_frame()
                        .is_some_and(|x| x.offset == f.offset);
                    d = d
                        .child(
                            div()
                                .w(space::S4)
                                .flex_none()
                                .text_color(p.text_subtle)
                                .when(first, |d| {
                                    d.child(
                                        Icon::new(IconName::ArrowRight)
                                            .size(icon::XS)
                                            .text_color(p.link),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(if project { p.text } else { p.text_muted })
                                .child(crate::terminal::linked_text(
                                    ("ro-frame", i),
                                    text.into(),
                                    if project { p.link } else { p.text_muted },
                                    link_cb,
                                )),
                        );
                }
                RowKind::Folded { from, .. } => {
                    let open = m.exp.fold_open(row.entry, from);
                    d = d
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .child(chevron(open, true, p))
                        .child(
                            div()
                                .text_caption()
                                .text_color(p.text_muted)
                                .child(SharedString::from(display::row_text(&m.out, &row))),
                        );
                }
                RowKind::Term(f) => {
                    let open = m.exp.term_open(row.entry, f);
                    let text = display::row_text(&m.out, &row);
                    let (label, rest) = split_label(&text);
                    d = d
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .child(chevron(open, true, p))
                        .child(
                            div()
                                .flex_none()
                                .text_color(p.text_muted)
                                .child(SharedString::from(label.to_owned())),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(if open { p.text_subtle } else { p.text })
                                .child(SharedString::from(rest.to_owned())),
                        );
                    if open {
                        let id = row.entry;
                        d = d.child(design::ui::spacer()).child(
                            Button::new(("ro-term-all", i))
                                .label("Expand All")
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    lock(&this.model).expand_term(id, f);
                                    cx.notify();
                                })),
                        );
                    }
                }
                RowKind::TermRow(f, k) => {
                    buf.clear();
                    m.term_row_text(row.entry, f, k, &mut buf);
                    let (depth, expandable, expanded) = m
                        .term_row_shape(row.entry, f, k)
                        .unwrap_or((1, false, false));
                    let hit = !query.is_empty() && buf.to_lowercase().contains(&query);
                    d = d
                        .when(expandable, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(p.hover))
                        })
                        .when(hit, |d| d.bg(p.warning_tint))
                        .child(div().w(px(INDENT * f32::from(depth))).flex_none())
                        .child(chevron(expanded, expandable, p))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(p.text)
                                .child(SharedString::from(std::mem::take(&mut buf))),
                        );
                }
                RowKind::Queries => {
                    let open = m.exp.fold_open(row.entry, u32::MAX);
                    d = d
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover))
                        .child(chevron(open, true, p))
                        .child(
                            Icon::new(Lucide::Database)
                                .size(icon::XS)
                                .text_color(p.text_muted),
                        )
                        .child(
                            div()
                                .pl(space::S1)
                                .text_color(p.text_muted)
                                .child(SharedString::from(display::row_text(&m.out, &row))),
                        );
                }
                RowKind::NPlusOne => {
                    d = d
                        .bg(p.warning_tint)
                        .child(chevron_gap())
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(icon::XS)
                                .text_color(p.warning),
                        )
                        .child(
                            div()
                                .pl(space::S1)
                                .min_w_0()
                                .truncate()
                                .font_family(cx.theme().font_family.clone())
                                .text_small()
                                .text_color(p.warning)
                                .child(SharedString::from(display::row_text(&m.out, &row))),
                        );
                }
                RowKind::Explain => {
                    let title = display::explanation(e)
                        .map(|x| x.title.clone())
                        .unwrap_or_default();
                    d = d
                        .cursor_pointer()
                        .child(chevron_gap())
                        .child(
                            Icon::new(Lucide::Lightbulb)
                                .size(icon::XS)
                                .text_color(p.info),
                        )
                        .child(
                            div()
                                .pl(space::S1)
                                .font_family(cx.theme().font_family.clone())
                                .text_small()
                                .text_color(p.link)
                                .hover(|s| s.underline())
                                .child(SharedString::from(format!("In plain words: {title}"))),
                        );
                }
                RowKind::Changeset(_) => {
                    d = d.child(chevron_gap()).child(
                        div()
                            .px(space::S1)
                            .rounded(radius::XS)
                            .bg(p.danger_tint)
                            .text_color(p.danger)
                            .child(SharedString::from(display::row_text(&m.out, &row))),
                    );
                }
            }
            let clickable = matches!(
                row.kind,
                RowKind::Head
                    | RowKind::Folded { .. }
                    | RowKind::Term(_)
                    | RowKind::TermRow(..)
                    | RowKind::Queries
                    | RowKind::Explain
            );
            if clickable {
                d = d.on_click(cx.listener(move |this, _, _, cx| this.click(i, cx)));
            }
            out.push(d.into_any_element());
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn head(
        &self,
        mut d: Stateful<Div>,
        i: usize,
        e: &Entry,
        m: &model::Readable,
        live: bool,
        p: design::Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = m.exp.is_open(e);
        let has_body = ide_output::rows::body_end(&m.out, e) > 1
            || e.request.as_ref().is_some_and(|r| !r.children.is_empty())
            || !e.attached.is_empty()
            || e.compile.as_ref().is_some_and(|c| !c.cascade.is_empty());
        let headline = display::headline(&m.out, e);
        let badges = display::badges(&m.out, e);
        let level_fg = match e.level {
            Some(Level::Error | Level::Critical | Level::Alert | Level::Emergency) => p.danger,
            Some(Level::Warning) => p.warning,
            Some(Level::Debug) => p.text_subtle,
            _ => p.text_muted,
        };
        let strong = matches!(e.kind, Kind::Crash | Kind::Exception | Kind::TestFailure)
            || e.compile.as_ref().is_some_and(|c| c.error)
            || e.is_error();
        d = d
            .cursor_pointer()
            .hover(move |s| s.bg(p.hover))
            .child(chevron(open, has_body, p))
            .child(
                div()
                    .w(TIME_W)
                    .flex_none()
                    .text_caption()
                    .text_color(p.text_subtle)
                    .child(SharedString::from(
                        e.time.map(Entry::time_text).unwrap_or_default(),
                    )),
            );
        if let Some(lv) = e.level.filter(|_| e.kind != Kind::Request) {
            d = d.child(
                div()
                    .w(LEVEL_W)
                    .flex_none()
                    .text_caption()
                    .text_color(level_fg)
                    .child(lv.name()),
            );
        }
        if let Some(r) = e.request.as_deref() {
            d = d.child(
                div()
                    .px(space::S1)
                    .mr(space::S1)
                    .rounded(radius::XS)
                    .bg(p.chip)
                    .text_caption()
                    .text_color(p.text_muted)
                    .child(SharedString::from(r.verb.clone())),
            );
        }
        let icon_name = match e.kind {
            Kind::Crash => Some((IconName::CircleX, p.danger)),
            Kind::Compile if strong => Some((IconName::CircleX, p.danger)),
            Kind::Compile => Some((IconName::TriangleAlert, p.warning)),
            Kind::TestFailure => Some((IconName::CircleX, p.danger)),
            _ => None,
        };
        if let Some((ic, c)) = icon_name {
            d = d.child(
                div()
                    .pr(space::S1)
                    .child(Icon::new(ic).size(icon::XS).text_color(c)),
            );
        }
        d = d.child(
            div()
                .min_w_0()
                .flex_shrink(1.)
                .truncate()
                .text_color(p.text)
                .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(SharedString::from(headline)),
        );
        let mut right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::S1)
            .pl(space::S2);
        for b in badges {
            let tone = badge_tone(&b, e);
            right = right.child(design::ui::badge(b, tone, cx));
        }
        // The entry's link: its first project frame.
        if let Some(f) = e.first_project_frame() {
            let text = m.out.entry_line(e, f.offset).to_owned();
            let mut links = Vec::new();
            ide_term::links::find(&text, &mut links);
            if let Some(l) = links.into_iter().next() {
                let label: SharedString = text[l.span.clone()].to_owned().into();
                right = right.child(
                    div()
                        .id(("ro-go", i))
                        .text_caption()
                        .text_color(p.link)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .child(label)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ReadableEvent::Link(text.clone(), l.clone()))
                        })),
                );
            }
        }
        if live
            && e.kind == Kind::Crash
            && let Some(name) = e
                .crash
                .as_deref()
                .map(|c| c.process.clone())
                .filter(|n| !n.is_empty() && !n.starts_with('#'))
        {
            right = right.child(
                div()
                    .id(("ro-proc", i))
                    .text_caption()
                    .text_color(p.link)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child("Show Process")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ReadableEvent::ShowProcess(name.clone()))
                    })),
            );
        }
        let id = e.id;
        // Go to Suspect (O-02): errors, crashes, failed tests and compiler diagnostics.
        if strong || e.kind == Kind::Compile {
            right = right.child(
                div()
                    .id(("ro-suspect", i))
                    .flex()
                    .items_center()
                    .gap(space::S0_5)
                    .text_caption()
                    .text_color(p.link)
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(Icon::new(Lucide::Crosshair).size(icon::XS))
                    .child("Go to Suspect")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(ReadableEvent::Suspect(id))
                    })),
            );
        }
        right = right.child(
            div()
                .id(("ro-copy", i))
                .size(design::size::ICON_BUTTON_SM)
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .text_color(p.text_subtle)
                .hover(move |s| s.bg(p.hover).text_color(p.text))
                .child(Icon::new(IconName::Copy).size(icon::XS))
                .tooltip(|window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new("Copy the entry").build(window, cx)
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.copy_entry(id, cx)
                })),
        );
        d.child(design::ui::spacer()).child(right)
    }

    /// Raw mode: the console's own buffer (exactly what the console always showed), or
    /// the model's text.
    fn render_raw(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t0 = perf::armed().then(std::time::Instant::now);
        let out = self.raw_elements(range, cx);
        if let Some(t) = t0 {
            perf::add_work(t.elapsed());
        }
        out
    }

    fn raw_elements(
        &mut self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let me = cx.entity().downgrade();
        let line = |i: usize, text: SharedString| {
            let w = me.clone();
            base_row(("ro-raw", i), &mono, p)
                .pl(space::S2)
                .text_color(p.text)
                .child(crate::terminal::linked_text(
                    ("ro-raw-line", i),
                    text,
                    p.link,
                    move |text, l, _, cx| {
                        w.update(cx, |_, cx| cx.emit(ReadableEvent::Link(text, l)))
                            .ok();
                    },
                ))
                .into_any_element()
        };
        if let Some(t) = &self.tail {
            let b = t.lock().unwrap_or_else(|e| e.into_inner());
            let extra = usize::from(b.dropped_lines() > 0);
            return range
                .map(|i| {
                    if extra == 1 && i == 0 {
                        let text: SharedString =
                            format!("[… {} earlier lines dropped …]", b.dropped_lines()).into();
                        return base_row(("ro-raw", i), &mono, p)
                            .pl(space::S2)
                            .text_color(p.warning)
                            .child(text)
                            .into_any_element();
                    }
                    line(i, b.line(i - extra).to_owned().into())
                })
                .collect();
        }
        let m = lock(&self.model);
        let first = m.out.first_line();
        range
            .map(|i| line(i, m.out.line(first + i as u64).to_owned().into()))
            .collect()
    }

    /// The last line (absolute) a frame now shows at the end: recognised and in the rows,
    /// or in Raw, in the buffer (the perf driver's line latency).
    fn shown_end(&self) -> u64 {
        match (&self.tail, self.raw) {
            (Some(t), true) => {
                let b = t.lock().unwrap_or_else(|e| e.into_inner());
                b.dropped_lines() + b.complete() as u64
            }
            _ => lock(&self.model).out.end_line(),
        }
    }

    /// Lines Raw mode shows.
    fn raw_count(&self) -> usize {
        match &self.tail {
            Some(t) => {
                let b = t.lock().unwrap_or_else(|e| e.into_inner());
                b.len() + usize::from(b.dropped_lines() > 0)
            }
            None => {
                let m = lock(&self.model);
                (m.out.end_line() - m.out.first_line()) as usize
            }
        }
    }

    fn explain_card(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, md) = self.explain.clone()?;
        let p = *design::colors(cx);
        Some(
            div()
                .absolute()
                .right(space::S3)
                .bottom(space::S3)
                .w(EXPLAIN_W)
                .max_h(EXPLAIN_H)
                .flex()
                .flex_col()
                .rounded(radius::LG)
                .border_1()
                .border_color(p.border)
                .bg(p.raised)
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(space::S3)
                        .py(space::S1)
                        .border_b_1()
                        .border_color(p.border)
                        .child(
                            Icon::new(Lucide::Lightbulb)
                                .size(icon::SM)
                                .text_color(p.info),
                        )
                        .child(
                            div()
                                .pl(space::S1)
                                .text_label()
                                .text_color(p.text_muted)
                                .child("Explanation"),
                        )
                        .child(design::ui::spacer())
                        .child(
                            design::ui::icon_button(
                                "ro-explain-close",
                                IconName::Close,
                                "Close",
                                cx,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.explain = None;
                                cx.notify();
                            })),
                        ),
                )
                .child(
                    div()
                        .id("ro-explain-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(space::S3)
                        .text_small()
                        .child(gpui_kit::component::text::TextView::markdown(
                            "ro-explain-md",
                            md,
                        )),
                )
                .into_any_element(),
        )
    }
}

impl Render for ReadableView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t0 = perf::armed().then(std::time::Instant::now);
        if t0.is_some() {
            perf::frame(self.shown_end());
        }
        let p = *design::colors(cx);
        let toolbar = self.toolbar(window, cx);
        let (count, empty) = if self.raw {
            let n = self.raw_count();
            (n, n == 0)
        } else {
            let m = lock(&self.model);
            {
                let tail = self.tail.as_ref().map_or(0, |t| {
                    let b = t.lock().unwrap_or_else(|e| e.into_inner());
                    b.len().saturating_sub(b.settled())
                });
                let n = m.rows.len() + tail;
                let empty = n == 0;
                (n, empty && m.out.end_line() == 0)
            }
        };
        let body = if empty {
            div()
                .p_3()
                .text_small()
                .text_color(p.text_muted)
                .child("No output yet.")
                .into_any_element()
        } else if count == 0 {
            div()
                .p_3()
                .text_small()
                .text_color(p.text_muted)
                .child("Nothing matches the filter.")
                .into_any_element()
        } else {
            let list = if self.raw {
                uniform_list("ro-raw-list", count, cx.processor(Self::render_raw))
            } else {
                uniform_list("ro-list", count, cx.processor(Self::render_rows))
            };
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list.size_full().track_scroll(&self.scroll))
                .vertical_scrollbar(&self.scroll)
                .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                    this.follow = this.scroll.is_scrolled_to_end().unwrap_or(true);
                    cx.notify();
                }))
                .into_any_element()
        };
        let card = self.explain_card(cx);
        if let Some(t) = t0 {
            perf::add_work(t.elapsed());
        }
        div()
            .key_context("ReadableOutput")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.editor)
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputErrorsOnly, _, cx| {
                    this.toggle_errors_only(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputShowOnlyNew, _, cx| {
                    this.toggle_only_new(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputPause, _, cx| this.toggle_pause(cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputFollow, _, cx| this.follow_end(cx)),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputSearch, window, cx| {
                    this.focus_search(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::OutputCycleLevel, _, cx| {
                    this.cycle_level(cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &crate::actions::ToggleReadableOutput, _, cx| {
                    this.toggle_raw(cx)
                }),
            )
            .child(toolbar)
            .child(body)
            .children(card)
    }
}

// ---- pieces ----------------------------------------------------------------------------

fn base_row(id: impl Into<ElementId>, mono: &SharedString, _p: design::Palette) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(ROW_H)
        .flex()
        .items_center()
        .pr(space::S2)
        .font_family(mono.clone())
        .text_small()
        .whitespace_nowrap()
        .overflow_hidden()
}

fn chevron(open: bool, shown: bool, p: design::Palette) -> Div {
    div()
        .w(space::S4)
        .flex_none()
        .flex()
        .justify_center()
        .text_color(p.text_subtle)
        .when(shown, |d| {
            d.child(
                Icon::new(if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(icon::XS),
            )
        })
}

fn chevron_gap() -> Div {
    div().w(space::S4).flex_none()
}

/// The card accent: errors red, warnings amber, requests by status.
fn accent_of(e: &Entry, p: design::Palette) -> Option<Hsla> {
    if let Some(r) = e.request.as_deref() {
        return match r.status {
            Some(s) if s >= 500 => Some(p.danger),
            _ if r.error.is_some() => Some(p.danger),
            Some(s) if s >= 400 => Some(p.warning),
            _ => None,
        };
    }
    if e.is_error() {
        return Some(p.danger);
    }
    match e.level {
        Some(Level::Warning) => Some(p.warning),
        _ if e.kind == Kind::Compile => Some(p.warning),
        _ => None,
    }
}

/// A card's background: crash cards and requests that raised.
fn tint_of(e: &Entry, p: design::Palette) -> Option<Hsla> {
    let raised = e
        .request
        .as_deref()
        .is_some_and(|r| r.error.is_some() || r.status.is_some_and(|s| s >= 500));
    (e.kind == Kind::Crash || raised).then_some(p.danger_tint)
}

fn badge_tone(b: &str, e: &Entry) -> Option<design::ui::Tone> {
    use design::ui::Tone;
    if let Ok(s) = b.parse::<u16>() {
        return Some(match s {
            500.. => Tone::Danger,
            400..=499 => Tone::Warning,
            _ => Tone::Success,
        });
    }
    if b == "N+1" || b == "likely cause" || b.starts_with("restarted") {
        return Some(if b == "likely cause" && e.is_error() {
            Tone::Danger
        } else {
            Tone::Warning
        });
    }
    None
}

/// `State: ` and the rest.
fn split_label(text: &str) -> (&str, &str) {
    match text.find(": ") {
        Some(i) if i < 24 => (&text[..i + 2], &text[i + 2..]),
        _ => ("", text),
    }
}

/// `12345` → `12,345`.
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A job's output as readable output, fed line by line (the generators' and New
/// Project's output; this lifts their last-N-lines limit, ADR 0804).
pub struct LogPane {
    pub view: Entity<ReadableView>,
    feed: feed::BytesFeed,
}

impl LogPane {
    /// An empty pane.
    pub fn new<T>(cx: &mut Context<T>) -> LogPane {
        let model = model::Readable::shared(ide_output::frames::Classifier::with_apps(&[]));
        let (tx, rx) = async_channel::bounded::<()>(1);
        let feed = feed::BytesFeed::start(model.clone(), tx);
        let view = cx.new(|cx| ReadableView::new(model, rx, cx));
        LogPane { view, feed }
    }

    /// One line of output.
    pub fn push_line(&self, line: &str) {
        self.feed.push_line(line);
    }

    /// Empties it (a new run).
    pub fn clear<T>(&mut self, cx: &mut Context<T>) {
        let model = model::Readable::shared(ide_output::frames::Classifier::with_apps(&[]));
        let (tx, rx) = async_channel::bounded::<()>(1);
        self.feed = feed::BytesFeed::start(model.clone(), tx);
        self.view.update(cx, |v, cx| v.set_model(model, rx, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::{group, split_label};

    #[test]
    fn numbers_and_labels() {
        assert_eq!(group(0), "0");
        assert_eq!(group(1234), "1,234");
        assert_eq!(group(50_000), "50,000");
        assert_eq!(split_label("State: %{a: 1}"), ("State: ", "%{a: 1}"));
        assert_eq!(split_label("no label here"), ("", "no label here"));
    }
}
