//! The dependency fetch panel in the editor area (C-13 GUI: the checklist at the end of
//! `crates/ide-hex/README.md`; W12 steps 7–8, G14, G15; ADRs 0312–0313 for the core, 0402
//! for this view). It shows one "Add dependency" transaction after Confirm: the queue
//! state of its `mix deps.get` ("Queued", "Waiting for Mix (held by process N)", "Running
//! `mix deps.get` in <root>"), the resolver output, then the outcome: the exit status and
//! the output in every case; on success the `mix.lock` changes as rows and as a diff, the
//! installed packages (Open source, Docs) and a Compile button (compiling is a separate
//! step); on failure or cancel the rollback offer per file.
//!
//! The same panel follows a removal (C-15, ADR 0443): the command is `mix deps.unlock
//! --unused`, success shows the entries that left `mix.lock` and, when asked for, the
//! `mix deps.clean <app>` that follows; failure offers the same per-file Restore.
//!
//! The view only shows data the workspace computed off the UI thread
//! (`workspace_fetch.rs`) and emits [`FetchEvent`]s; it never writes a file. Restore
//! buttons appear only for files the core classified `Restorable`, and the workspace
//! re-checks at the click (G15: no silent rewrite).

use crate::design::{TypeScale as _, radius, size};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffFile, DiffMode, DiffState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_hex::fetch::DepFile;

/// Lines of output kept for display (Mix's resolver output is far shorter; the queue's
/// ring bounds what arrives).
const MAX_LINES: usize = 5_000;
const LINE_H: f32 = 18.;
/// Heights of a conflict's diff and of the lock file's diff.
const CONFLICT_DIFF_H: Pixels = px(180.);
const DIFF_H: Pixels = px(220.);

/// What the panel asks the workspace for.
pub enum FetchEvent {
    /// Back to the editors (the panel stays reachable: "Show Dependency Fetch").
    Close,
    /// Cancel the running `mix deps.get`.
    Cancel,
    /// Restore one file from the snapshot (re-checked by the core before it writes).
    Restore(DepFile),
    /// Select a path in the Files navigator.
    Reveal(PathBuf),
    /// HexDocs of a package at a version, in the browser.
    Docs(String, Option<String>),
    /// Run `mix compile` (a user job; never automatic).
    Compile,
    /// Open a file (mix.exs).
    Open(PathBuf),
}

/// Which transaction the panel follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchKind {
    /// Add Dependency: `mix deps.get`.
    Add,
    /// Remove Dependency: `mix deps.unlock --unused` (C-15).
    Remove,
}

/// The optional `mix deps.clean <app>` after a removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CleanState {
    /// Queued or running.
    Running(SharedString),
    /// Finished.
    Done(SharedString),
    /// Failed or could not start.
    Failed(SharedString),
}

/// How the fetch ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutcomeKind {
    /// `mix deps.get` exited 0.
    Resolved,
    /// It failed (resolution, network, a bad `mix.exs`), or could not start.
    Failed,
    /// The user cancelled it.
    Cancelled,
}

/// One package `deps.get` installed or changed.
#[derive(Clone, Debug)]
pub struct InstalledRow {
    /// The app.
    pub app: String,
    /// The Hex package (docs) and its locked version.
    pub package: Option<String>,
    /// Version.
    pub version: Option<String>,
    /// `deps/<app>`.
    pub dir: PathBuf,
    /// The directory exists.
    pub present: bool,
}

/// One file of the rollback offer, as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowState {
    /// Only this operation changed it: a Restore button.
    Restorable,
    /// As it was before: nothing to restore.
    Unchanged,
    /// Changed by something else since the snapshot: the diff, no button.
    Conflict,
    /// Restored by the user.
    Restored,
    /// The restore failed (I/O).
    Error(SharedString),
}

/// A rollback row with its diff (snapshot → current) for a conflict.
pub struct RollbackRow {
    /// Which file.
    pub file: DepFile,
    /// Its path.
    pub path: PathBuf,
    /// The offer.
    pub state: RowState,
    /// Conflict: the diff snapshot → current (parsed off the UI thread).
    pub diff: Vec<DiffFile>,
}

/// The outcome, computed off the UI thread.
pub struct OutcomeData {
    /// How it ended.
    pub kind: OutcomeKind,
    /// "exit 0 · 1.4 s".
    pub status: SharedString,
    /// The queue record's line (queue wait, Mix lock wait, toolchain).
    pub record: SharedString,
    /// `mix.lock` rows: "+ mint 1.7.1", "jason 1.4.4 → 1.4.5", "− old 0.1.0".
    pub lock_rows: Vec<SharedString>,
    /// The raw lock diff before → after.
    pub lock_diff: Vec<DiffFile>,
    /// What was installed.
    pub installed: Vec<InstalledRow>,
    /// The rollback offer (failure or cancel).
    pub rollback: Vec<RollbackRow>,
    /// New `deps/` and `_build/` entries (kept, never deleted).
    pub downloads: Vec<PathBuf>,
}

enum Stage {
    /// Submitted; the queue's state text, and whether it waits for another Mix.
    Running { state: SharedString, waiting: bool },
    /// Finished.
    Done,
}

/// The panel.
pub struct FetchPanel {
    kind: FetchKind,
    title: SharedString,
    target: PathBuf,
    command: SharedString,
    cwd: PathBuf,
    started: Instant,
    ended: Option<Instant>,
    stage: Stage,
    outcome: Option<OutcomeData>,
    lock_diff: Option<Entity<DiffState>>,
    show_lock_diff: bool,
    conflict_diffs: Vec<Option<Entity<DiffState>>>,
    lines: Vec<SharedString>,
    output_len: usize,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    clean: Option<CleanState>,
}

impl EventEmitter<FetchEvent> for FetchPanel {}

impl Focusable for FetchPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

actions!(fetch_panel, [CloseFetch]);

/// Escape closes the panel.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseFetch, Some("FetchPanel"))]);
}

impl FetchPanel {
    /// A panel for the transaction that adds (or removes) `title` (the tuple, or the
    /// dependency's name) in `target`, running `command` in `cwd`.
    pub fn new(
        kind: FetchKind,
        title: SharedString,
        target: PathBuf,
        command: SharedString,
        cwd: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            kind,
            title,
            target,
            command,
            cwd,
            started: Instant::now(),
            ended: None,
            stage: Stage::Running {
                state: "Queued".into(),
                waiting: false,
            },
            outcome: None,
            lock_diff: None,
            show_lock_diff: false,
            conflict_diffs: Vec::new(),
            lines: Vec::new(),
            output_len: 0,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            clean: None,
        }
    }

    /// The `mix deps.clean` step after a removal.
    pub fn set_clean(&mut self, state: CleanState, cx: &mut Context<Self>) {
        self.clean = Some(state);
        cx.notify();
    }

    /// The queue's state for the job changed.
    pub fn set_state(&mut self, state: SharedString, waiting: bool, cx: &mut Context<Self>) {
        if self.outcome.is_none() {
            self.stage = Stage::Running { state, waiting };
            cx.notify();
        }
    }

    /// The output so far (the whole retained text; only new bytes are split again).
    pub fn set_output(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.len() == self.output_len {
            return;
        }
        let clean = crate::exunit_ui::failure::strip_ansi(text).replace('\r', "");
        self.lines = clean
            .lines()
            .rev()
            .take(MAX_LINES)
            .map(|l| SharedString::from(l.to_owned()))
            .collect();
        self.lines.reverse();
        self.output_len = text.len();
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// The outcome (diffs are made into views here).
    pub fn set_outcome(&mut self, o: OutcomeData, output: &str, cx: &mut Context<Self>) {
        self.set_output(output, cx);
        self.lock_diff = (!o.lock_diff.is_empty()).then(|| {
            let files = o.lock_diff.clone();
            cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified))
        });
        self.conflict_diffs = o
            .rollback
            .iter()
            .map(|r| {
                (!r.diff.is_empty()).then(|| {
                    let files = r.diff.clone();
                    cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified))
                })
            })
            .collect();
        self.stage = Stage::Done;
        self.ended = Some(Instant::now());
        self.outcome = Some(o);
        cx.notify();
    }

    /// New rollback states (after a refresh or a restore), with their conflict diffs.
    pub fn set_rollback(&mut self, rows: Vec<RollbackRow>, cx: &mut Context<Self>) {
        let Some(o) = &mut self.outcome else { return };
        self.conflict_diffs = rows
            .iter()
            .map(|r| {
                (!r.diff.is_empty()).then(|| {
                    let files = r.diff.clone();
                    cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified))
                })
            })
            .collect();
        o.rollback = rows;
        cx.notify();
    }

    /// Whether a rollback section is shown (the workspace refreshes it on file changes).
    pub fn offers_rollback(&self) -> bool {
        self.outcome
            .as_ref()
            .is_some_and(|o| o.kind != OutcomeKind::Resolved && !o.rollback.is_empty())
    }

    fn render_lines(
        &mut self,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, mono) = (theme.foreground, theme.mono_font_family.clone());
        range
            .filter_map(|i| self.lines.get(i).cloned())
            .map(|l| {
                div()
                    .h(px(LINE_H))
                    .px_2()
                    .font_family(mono.clone())
                    .text_small()
                    .whitespace_nowrap()
                    .text_color(fg)
                    .child(l)
                    .into_any_element()
            })
            .collect()
    }

    fn render_outcome(&self, o: &OutcomeData, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, fg, border, danger, success, warn, mono) = (
            theme.muted_foreground,
            theme.foreground,
            theme.border,
            theme.danger,
            theme.success,
            theme.warning,
            theme.mono_font_family.clone(),
        );
        let mut col = div().flex().flex_col().gap_2();
        let remove = self.kind == FetchKind::Remove;
        let (icon, color, headline): (_, _, SharedString) = match o.kind {
            OutcomeKind::Resolved if remove => {
                (IconName::CircleCheck, success, "Dependency removed".into())
            }
            OutcomeKind::Resolved => (
                IconName::CircleCheck,
                success,
                "Dependencies fetched".into(),
            ),
            OutcomeKind::Failed => (
                IconName::CircleX,
                danger,
                format!("{} failed", self.command).into(),
            ),
            OutcomeKind::Cancelled if remove => (IconName::CircleX, muted, "Cancelled".into()),
            OutcomeKind::Cancelled => (IconName::CircleX, muted, "Fetch cancelled".into()),
        };
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).small().text_color(color))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(headline))
                .child(div().text_ui().text_color(muted).child(o.status.clone())),
        );
        col = col.child(div().text_small().text_color(muted).child(o.record.clone()));
        if o.kind == OutcomeKind::Resolved && remove {
            col = col.child(
                div()
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("mix.lock"),
            );
            if o.lock_rows.is_empty() {
                col =
                    col.child(div().text_ui().text_color(muted).child(
                        "mix.lock is unchanged: another declared dependency still needs it.",
                    ));
            }
            let mut rows = div().flex().flex_col().gap_0p5();
            for r in &o.lock_rows {
                rows = rows.child(
                    div()
                        .pl_2()
                        .font_family(mono.clone())
                        .text_ui()
                        .child(r.clone()),
                );
            }
            col = col.child(rows);
            col = self.lock_diff_toggle(col, border, cx);
            match &self.clean {
                Some(CleanState::Running(t)) => {
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_ui()
                            .child(Icon::new(IconName::LoaderCircle).small().text_color(muted))
                            .child(t.clone()),
                    )
                }
                Some(CleanState::Done(t)) => {
                    col = col.child(div().text_ui().text_color(success).child(t.clone()))
                }
                Some(CleanState::Failed(t)) => {
                    col = col.child(div().text_ui().text_color(danger).child(t.clone()))
                }
                None => {
                    col = col.child(
                        div()
                            .text_ui()
                            .text_color(muted)
                            .child("deps/ was left as it is."),
                    )
                }
            }
        } else if o.kind == OutcomeKind::Resolved {
            // Compile is in the footer (U-01's primary-action rule; ADR 0453).
            col = col.child(
                div()
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("mix.lock"),
            );
            if o.lock_rows.is_empty() {
                col = col.child(
                    div()
                        .text_ui()
                        .text_color(muted)
                        .child("mix.lock is unchanged (the dependency was already locked)."),
                );
            }
            let mut rows = div().flex().flex_col().gap_0p5();
            for r in &o.lock_rows {
                rows = rows.child(
                    div()
                        .pl_2()
                        .font_family(mono.clone())
                        .text_ui()
                        .child(r.clone()),
                );
            }
            col = col.child(rows);
            col = self.lock_diff_toggle(col, border, cx);
            let present: Vec<&InstalledRow> = o.installed.iter().filter(|i| i.present).collect();
            if !present.is_empty() {
                col = col.child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Installed"),
                );
            }
            let mut list = div().flex().flex_col().gap_0p5();
            for (i, row) in present.into_iter().enumerate() {
                let label = match &row.version {
                    Some(v) => format!("{} {v}", row.app),
                    None => row.app.clone(),
                };
                let dir = row.dir.clone();
                let docs = (row.package.clone(), row.version.clone());
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .pl_2()
                        .child(div().font_family(mono.clone()).text_ui().child(label))
                        .child(
                            Button::new(("fetch-src", i))
                                .label("Open source")
                                .ghost()
                                .xsmall()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(FetchEvent::Reveal(dir.clone()))
                                })),
                        )
                        .when_some(docs.0, |d, pkg| {
                            let v = docs.1.clone();
                            d.child(
                                Button::new(("fetch-docs", i))
                                    .label("Docs")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(FetchEvent::Docs(pkg.clone(), v.clone()))
                                    })),
                            )
                        }),
                );
            }
            col = col.child(list);
        } else if !o.rollback.is_empty() {
            col = col.child(
                div()
                    .text_ui()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Undo the change"),
            );
            col = col.child(div().text_small().text_color(muted).child(
                "Nothing is restored unless you ask. Each file is offered only if nothing but \
                 this operation changed it.",
            ));
            for (i, r) in o.rollback.iter().enumerate() {
                // The project-relative path (an umbrella child's `apps/x/mix.exs`).
                let name = r
                    .path
                    .strip_prefix(&self.cwd)
                    .map_or_else(|_| r.file.label().to_owned(), |p| p.display().to_string());
                let file = r.file;
                let row = div().flex().flex_col().gap_1().pl_2();
                let row = match &r.state {
                    RowState::Restorable => row.child(
                        div().flex().child(
                            Button::new(("fetch-restore", i))
                                .label(match (file, remove) {
                                    (DepFile::MixExs, false) => {
                                        "Restore mix.exs (undo the added dependency)"
                                    }
                                    (DepFile::MixExs, true) => {
                                        "Restore mix.exs (put the dependency back)"
                                    }
                                    (DepFile::MixLock, _) => "Restore mix.lock",
                                })
                                .outline()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(FetchEvent::Restore(file))
                                })),
                        ),
                    ),
                    RowState::Unchanged => row.child(
                        div()
                            .text_ui()
                            .text_color(muted)
                            .child(format!("{name} is unchanged")),
                    ),
                    RowState::Restored => row.child(
                        div()
                            .text_ui()
                            .text_color(success)
                            .child(format!("Restored {name}")),
                    ),
                    RowState::Error(e) => row.child(
                        div()
                            .text_ui()
                            .text_color(danger)
                            .child(format!("Could not restore {name}: {e}")),
                    ),
                    RowState::Conflict => {
                        let what = if remove { "removed" } else { "added" };
                        let mut row = row.child(div().text_ui().text_color(warn).child(format!(
                            "{name} was changed by something else since the dependency was \
                             {what}; it was left alone."
                        )));
                        if let Some(Some(d)) = self.conflict_diffs.get(i) {
                            row = row.child(
                                div()
                                    .h(CONFLICT_DIFF_H)
                                    .border_1()
                                    .border_color(border)
                                    .rounded(radius::MD)
                                    .overflow_hidden()
                                    .child(
                                        Diff::new(d).change_indicator(DiffChangeIndicator::Bars),
                                    ),
                            );
                        }
                        row
                    }
                };
                col = col.child(row);
            }
            if !o.downloads.is_empty() {
                col = col.child(
                    div()
                        .pt_1()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Downloaded files (kept)"),
                );
                for (i, p) in o.downloads.iter().enumerate() {
                    let path = p.clone();
                    let label = p.strip_prefix(&self.cwd).unwrap_or(p).display().to_string();
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .pl_2()
                            .child(
                                div()
                                    .font_family(mono.clone())
                                    .text_ui()
                                    .text_color(fg)
                                    .child(label),
                            )
                            .child(
                                Button::new(("fetch-reveal", i))
                                    .label("Reveal in file tree")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(FetchEvent::Reveal(path.clone()))
                                    })),
                            ),
                    );
                }
            }
        }
        col.into_any_element()
    }

    /// "Show mix.lock diff" and the diff when shown.
    fn lock_diff_toggle(&self, mut col: Div, border: Hsla, cx: &mut Context<Self>) -> Div {
        if let Some(d) = &self.lock_diff {
            col = col.child(
                div().flex().child(
                    Button::new("fetch-lockdiff")
                        .label(if self.show_lock_diff {
                            "Hide mix.lock diff"
                        } else {
                            "Show mix.lock diff"
                        })
                        .ghost()
                        .xsmall()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_lock_diff = !this.show_lock_diff;
                            cx.notify();
                        })),
                ),
            );
            if self.show_lock_diff {
                col = col.child(
                    div()
                        .h(DIFF_H)
                        .border_1()
                        .border_color(border)
                        .rounded(radius::MD)
                        .overflow_hidden()
                        .child(Diff::new(d).change_indicator(DiffChangeIndicator::Bars)),
                );
            }
        }
        col
    }
}

/// A duration as the panel shows it.
fn secs(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

impl Render for FetchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, muted, fg, warn, mono) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.warning,
            theme.mono_font_family.clone(),
        );
        let target = self.target.clone();
        let header = div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(gpui_kit::assets::IconName::Package).small())
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(match self.kind {
                        FetchKind::Add => format!("Add {}", self.title),
                        FetchKind::Remove => format!("Remove {}", self.title),
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("fetch-open")
                    .label("Open mix.exs")
                    .ghost()
                    .small()
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(FetchEvent::Open(target.clone()))),
                    ),
            )
            .child(
                Button::new("fetch-close")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .tooltip("Close (Escape)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(FetchEvent::Close))),
            );
        let elapsed = self
            .ended
            .unwrap_or_else(Instant::now)
            .saturating_duration_since(self.started);
        let mut top = div().flex().flex_col().gap_2().p_3();
        top = top.child(
            div()
                .text_ui()
                .text_color(muted)
                .child(format!("$ {}  (in {})", self.command, self.cwd.display()))
                .font_family(mono.clone()),
        );
        match &self.stage {
            Stage::Running { state, waiting } => {
                top = top.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::LoaderCircle).small().text_color(muted))
                        .child(
                            div()
                                .text_ui()
                                .text_color(if *waiting { warn } else { fg })
                                .child(state.clone()),
                        )
                        .child(div().text_ui().text_color(muted).child(secs(elapsed))),
                );
            }
            Stage::Done => {
                if let Some(o) = &self.outcome {
                    top = top.child(self.render_outcome(o, cx));
                }
            }
        }
        let count = self.lines.len();
        let output = if count == 0 {
            div()
                .p_2()
                .text_small()
                .text_color(muted)
                .child(if self.outcome.is_some() {
                    "No output."
                } else {
                    "No output yet."
                })
                .into_any_element()
        } else {
            uniform_list("fetch-output", count, cx.processor(Self::render_lines))
                .size_full()
                .track_scroll(&self.scroll)
                .into_any_element()
        };
        div()
            .id("fetch-panel")
            .key_context("FetchPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseFetch, _, cx| cx.emit(FetchEvent::Close)))
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(header)
            .child(
                div()
                    .id("fetch-top")
                    .flex_none()
                    .max_h(relative(0.6))
                    .overflow_y_scroll()
                    .child(top),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_small()
                    .text_color(muted)
                    .border_t_1()
                    .border_color(border)
                    .child("Output"),
            )
            .child(div().flex_1().min_h_0().child(output))
            .children(self.render_footer(cx))
    }
}

impl FetchPanel {
    /// The step's action in a footer that never scrolls: Cancel while it runs, Compile
    /// once the dependencies resolved.
    fn render_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let note = |t: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(muted)
                .child(t)
        };
        let bar = crate::design::ui::footer(cx);
        match (&self.stage, &self.outcome) {
            (Stage::Running { .. }, _) => Some(
                bar.child(note("Cancel stops the command."))
                    .child(
                        Button::new("fetch-cancel")
                            .label("Cancel")
                            .outline()
                            .small()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FetchEvent::Cancel))),
                    )
                    .into_any_element(),
            ),
            (Stage::Done, Some(o))
                if o.kind == OutcomeKind::Resolved && self.kind != FetchKind::Remove =>
            {
                Some(
                    bar.child(note("Compile is a separate step."))
                        .child(
                            Button::new("fetch-compile")
                                .label("Compile")
                                .primary()
                                .small()
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(FetchEvent::Compile))),
                        )
                        .into_any_element(),
                )
            }
            _ => None,
        }
    }
}
