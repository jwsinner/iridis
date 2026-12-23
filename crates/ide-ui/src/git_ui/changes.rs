//! The CHANGES navigator (VC-01, C-09 step 6; C-09b): the branch, the commit box, and every
//! changed file of the project with its porcelain `XY` letters in two sections, Staged
//! Changes and Changes, sorted by path. Clicking a file opens its diff; the row's buttons
//! stage, unstage or discard it (ADR 0820). Each of those is an event the workspace runs
//! through `ide-git` on the user's command; nothing here touches the repository.
//!
//! Rows and sections come prebuilt from the background job that also builds the tree
//! badges ([`super::change_rows`], [`items`]); rendering goes through `uniform_list`, so a
//! frame builds only the visible rows and clones refcounts.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::TextareaState;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_git::Counts;

use super::ChangeRow;

/// Which diff a row opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffKind {
    /// Index → working tree (the open buffer when the file is open).
    Unstaged,
    /// `HEAD` → index.
    Staged,
}

/// A section of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Changed in the index (`HEAD` → index).
    Staged,
    /// Changed in the working tree, untracked or conflicted.
    Changes,
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// A section's title and how many rows it has.
    Header(Section, u32),
    /// `rows[i]` in a section.
    Row(Section, u32),
}

/// The list for `rows`: Staged Changes (rows with a staged change), then Changes (rows with
/// a working-tree change). A file with both is in both. Linear; run off the UI thread.
pub fn items(rows: &[ChangeRow]) -> Vec<Item> {
    let staged = rows.iter().filter(|r| r.staged).count() as u32;
    let changed = rows.iter().filter(|r| r.unstaged).count() as u32;
    let mut out = Vec::with_capacity(rows.len() + 2);
    if staged > 0 {
        out.push(Item::Header(Section::Staged, staged));
        out.extend(
            rows.iter()
                .enumerate()
                .filter(|(_, r)| r.staged)
                .map(|(i, _)| Item::Row(Section::Staged, i as u32)),
        );
    }
    if changed > 0 {
        out.push(Item::Header(Section::Changes, changed));
        out.extend(
            rows.iter()
                .enumerate()
                .filter(|(_, r)| r.unstaged)
                .map(|(i, _)| Item::Row(Section::Changes, i as u32)),
        );
    }
    out
}

/// A file to stage, unstage or discard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathOp {
    /// The file (or untracked folder).
    pub abs: PathBuf,
    /// Renamed from (unstaging a rename takes both paths).
    pub from_abs: Option<PathBuf>,
    /// Not tracked: discarding deletes it.
    pub untracked: bool,
}

impl PathOp {
    fn of(r: &ChangeRow) -> PathOp {
        PathOp {
            abs: r.abs.clone(),
            from_abs: r.from_abs.clone(),
            untracked: r.untracked,
        }
    }
}

/// Events for the workspace.
pub enum ChangesEvent {
    /// Open the diff of a file.
    Diff(PathBuf, DiffKind),
    /// Open the file in the editor.
    Open(PathBuf),
    /// Select it in the Files navigator.
    Reveal(PathBuf),
    /// Re-read the repository now.
    Refresh,
    /// Stage these files.
    Stage(Vec<PathOp>),
    /// Unstage these files.
    Unstage(Vec<PathOp>),
    /// Discard these files' working-tree changes (the workspace asks first).
    Discard(Vec<PathOp>),
    /// Commit the staged changes (or amend the last commit).
    Commit {
        /// The message as typed.
        message: String,
        /// `--amend`.
        amend: bool,
    },
    /// Amend was ticked (fill in the last commit's message) or cleared.
    AmendToggled(bool),
    /// Stop the git command that is running.
    Cancel,
}

/// What the panel shows.
#[derive(Clone, Debug)]
pub enum State {
    /// No folder, or still discovering.
    Waiting,
    /// The folder is not in a git repository.
    NoRepository,
    /// A bare repository: no working tree.
    Bare,
    /// The repository could not be read.
    Failed(SharedString),
    /// A status snapshot.
    Ready,
}

/// The last git command's outcome under the commit box.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// Succeeded.
    pub ok: bool,
    /// One line.
    pub text: SharedString,
    /// What git or a hook printed (shown below, selectable through Copy).
    pub detail: Option<SharedString>,
}

/// The CHANGES navigator.
pub struct ChangesPanel {
    state: State,
    branch: SharedString,
    counts: Counts,
    rows: Arc<[ChangeRow]>,
    items: Arc<[Item]>,
    /// Index into `items` (a row, never a header).
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    pub(super) focus: FocusHandle,
    /// The commit message (made with the first render: it needs a window).
    pub(super) message: Option<Entity<TextareaState>>,
    pub(super) message_sub: Option<Subscription>,
    /// Amend the last commit.
    pub(super) amend: bool,
    /// What was typed before Amend filled in the last message (restored when cleared).
    pub(super) typed: Option<String>,
    /// The folder is trusted (hooks run); untrusted commits say they skip them.
    pub(super) trusted: bool,
    /// A git command is running: what it is.
    pub(super) busy: Option<SharedString>,
    pub(super) outcome: Option<Outcome>,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

impl Focusable for ChangesPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ChangesPanel {
    /// CHANGES as the journey probe reports it (ADR 0950): the branch, the staged and
    /// unstaged files (project-relative), the message box, Amend, the command running and
    /// the last outcome line with git's output under it.
    pub fn journey_json(&self, cx: &App) -> serde_json::Value {
        let rel = |r: &ChangeRow| {
            if r.dir.is_empty() {
                r.name.to_string()
            } else {
                format!("{}/{}", r.dir, r.name)
            }
        };
        let staged: Vec<String> = self.rows.iter().filter(|r| r.staged).map(rel).collect();
        let unstaged: Vec<String> = self.rows.iter().filter(|r| r.unstaged).map(rel).collect();
        serde_json::json!({
            "state": format!("{:?}", self.state),
            "branch": self.branch.as_ref(),
            "staged": staged,
            "unstaged": unstaged,
            "message": self.message_text(cx),
            "amend": self.amend,
            "busy": self.busy.as_ref().map(|b| b.as_ref()),
            "outcome": self.outcome.as_ref().map(|o| serde_json::json!({
                "ok": o.ok,
                "text": o.text.as_ref(),
                "detail": o.detail.as_ref().map(|d| d.as_ref()),
            })),
        })
    }
}

const ROW_H: f32 = 24.;
const XY_W: f32 = 22.;

actions!(
    changes,
    [
        /// Open the selected row's diff.
        OpenRow,
        /// Stage (in Changes) or unstage (in Staged Changes) the selected row.
        ToggleRow,
        /// Discard the selected row's changes.
        DiscardRow,
        SelectNext,
        SelectPrevious,
    ]
);

/// The list's keys: Enter opens, Space stages or unstages, Delete discards, arrows move.
pub fn bind_keys(cx: &mut App) {
    let c = Some("ChangesList");
    cx.bind_keys([
        KeyBinding::new("enter", OpenRow, c),
        KeyBinding::new("space", ToggleRow, c),
        KeyBinding::new("delete", DiscardRow, c),
        KeyBinding::new("backspace", DiscardRow, c),
        KeyBinding::new("down", SelectNext, c),
        KeyBinding::new("up", SelectPrevious, c),
    ]);
}

impl ChangesPanel {
    /// Empty.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            state: State::Waiting,
            branch: SharedString::new_static(""),
            counts: Counts::default(),
            rows: Arc::from(Vec::new()),
            items: Arc::from(Vec::new()),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            message: None,
            message_sub: None,
            amend: false,
            typed: None,
            trusted: false,
            busy: None,
            outcome: None,
        }
    }

    /// No repository, bare, or an error (clears the list).
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        if !matches!(self.state, State::Ready) {
            self.rows = Arc::from(Vec::new());
            self.items = Arc::from(Vec::new());
            self.branch = SharedString::new_static("");
            self.counts = Counts::default();
            self.selected = None;
        }
        cx.notify();
    }

    /// A new snapshot's rows (swaps the pointers; the selection follows the path and section).
    pub fn set_rows(
        &mut self,
        branch: SharedString,
        counts: Counts,
        rows: Arc<[ChangeRow]>,
        items: Arc<[Item]>,
        cx: &mut Context<Self>,
    ) {
        let sel = self.selected_row().map(|(s, r)| (s, r.abs.clone()));
        self.state = State::Ready;
        self.branch = branch;
        self.counts = counts;
        self.rows = rows;
        self.items = items;
        self.selected = sel.and_then(|(sec, p)| {
            self.items.iter().position(|it| match *it {
                Item::Row(s, i) => {
                    s == sec && self.rows.get(i as usize).is_some_and(|r| r.abs == p)
                }
                Item::Header(..) => false,
            })
        });
        cx.notify();
    }

    /// The folder's trust (the commit box says when hooks are skipped).
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// Staged files (the Commit button's count).
    pub fn staged(&self) -> u32 {
        self.counts.staged
    }

    /// The selected row and its section.
    pub fn selected_row(&self) -> Option<(Section, &ChangeRow)> {
        match self.items.get(self.selected?)? {
            Item::Row(s, i) => Some((*s, self.rows.get(*i as usize)?)),
            Item::Header(..) => None,
        }
    }

    /// The selected row as a file to act on, when the list has focus.
    pub fn focused_target(&self, window: &Window, cx: &App) -> Option<(Section, PathOp)> {
        if !self.focus.contains_focused(window, cx) {
            return None;
        }
        self.selected_row().map(|(s, r)| (s, PathOp::of(r)))
    }

    /// Every file of a section.
    pub fn section_targets(&self, section: Section) -> Vec<PathOp> {
        self.rows
            .iter()
            .filter(|r| match section {
                Section::Staged => r.staged,
                Section::Changes => r.unstaged,
            })
            .map(PathOp::of)
            .collect()
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(Item::Row(sec, i)) = self.items.get(ix).copied() else {
            return;
        };
        let Some(r) = self.rows.get(i as usize) else {
            return;
        };
        self.selected = Some(ix);
        let kind = match sec {
            Section::Staged => DiffKind::Staged,
            Section::Changes => DiffKind::Unstaged,
        };
        cx.emit(ChangesEvent::Diff(r.abs.clone(), kind));
        cx.notify();
    }

    fn row_op(&mut self, ix: usize, discard: bool, cx: &mut Context<Self>) {
        let Some(Item::Row(sec, i)) = self.items.get(ix).copied() else {
            return;
        };
        let Some(r) = self.rows.get(i as usize) else {
            return;
        };
        let op = vec![PathOp::of(r)];
        cx.emit(match (sec, discard) {
            (Section::Changes, true) => ChangesEvent::Discard(op),
            (Section::Changes, false) => ChangesEvent::Stage(op),
            (Section::Staged, _) => ChangesEvent::Unstage(op),
        });
    }

    fn select_step(&mut self, down: bool, cx: &mut Context<Self>) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        let mut ix = match (self.selected, down) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1).min(n - 1),
            (Some(i), false) => i.saturating_sub(1),
        };
        // Skip headers in the direction of travel (and back when at the end).
        while matches!(self.items.get(ix), Some(Item::Header(..))) {
            match down {
                true if ix + 1 < n => ix += 1,
                false if ix > 0 => ix -= 1,
                _ => {
                    ix = self.selected.unwrap_or(0);
                    break;
                }
            }
        }
        if matches!(self.items.get(ix), Some(Item::Row(..))) {
            self.selected = Some(ix);
            self.scroll.scroll_to_item(ix, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(item) = self.items.get(ix).copied() else {
                break;
            };
            out.push(match item {
                Item::Header(sec, n) => self.render_header_row(ix, sec, n, cx),
                Item::Row(sec, i) => self.render_row(ix, sec, i as usize, cx),
            });
        }
        out
    }

    fn render_header_row(
        &self,
        ix: usize,
        sec: Section,
        n: u32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *crate::design::colors(cx);
        let (title, tip, icon) = match sec {
            Section::Staged => ("Staged Changes", "Unstage All", IconName::Minus),
            Section::Changes => ("Changes", "Stage All Changes", IconName::Plus),
        };
        let weak = cx.entity().downgrade();
        let group: SharedString = format!("chg-h-{ix}").into();
        div()
            .id(("chg-h", ix))
            .group(group.clone())
            .h(px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .text_label()
            .text_color(p.text_muted)
            .child(title)
            .child(super::count_badge(n, cx))
            .child(div().flex_1())
            .child(div().invisible().group_hover(group, |s| s.visible()).child(
                super::row_button(("chg-h-op", ix), icon, tip, cx).on_click(move |_, _, cx| {
                    weak.update(cx, |this, cx| {
                        let targets = this.section_targets(sec);
                        cx.emit(match sec {
                            Section::Staged => ChangesEvent::Unstage(targets),
                            Section::Changes => ChangesEvent::Stage(targets),
                        })
                    })
                    .ok();
                }),
            ))
            .into_any_element()
    }

    fn render_row(&self, ix: usize, sec: Section, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = self.rows.get(i) else {
            return div().into_any_element();
        };
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
        );
        let mono = theme.mono_font_family.clone();
        let weak = cx.entity().downgrade();
        let (_, color) = super::badge(r.state, cx);
        // Each section shows its own side's letter (`M` staged, `M` unstaged for `MM`);
        // untracked and conflicted rows keep both (`??`, `UU`).
        let letter = match (sec, r.xy.as_bytes()) {
            _ if r.untracked || r.state == ide_git::FileState::Conflicted => r.xy.clone(),
            (Section::Staged, [x, _]) => SharedString::from(char::from(*x).to_string()),
            (Section::Changes, [_, y]) => SharedString::from(char::from(*y).to_string()),
            _ => r.xy.clone(),
        };
        let selected = self.selected == Some(ix);
        let abs = r.abs.clone();
        let deleted = r.state == ide_git::FileState::Deleted;
        let tip: SharedString = match &r.from {
            Some(from) => format!("{} (from {from})", super::describe(r.state)).into(),
            None => super::describe(r.state).into(),
        };
        let group: SharedString = format!("chg-r-{ix}").into();
        let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .when(!selected, |d| {
                d.invisible().group_hover(group.clone(), |s| s.visible())
            })
            .child(
                super::row_button(("chg-open", ix), IconName::File, "Open File (Enter)", cx)
                    .on_click({
                        let p = abs.clone();
                        move |_, _, cx| {
                            cx.stop_propagation();
                            w1.update(cx, |_, cx| cx.emit(ChangesEvent::Open(p.clone())))
                                .ok();
                        }
                    }),
            )
            .when(sec == Section::Changes, |d| {
                d.child(
                    super::row_button(
                        ("chg-discard", ix),
                        IconName::Undo2,
                        "Discard Changes… (Delete)",
                        cx,
                    )
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        w2.update(cx, |this, cx| this.row_op(ix, true, cx)).ok();
                    }),
                )
            })
            .child(
                match sec {
                    Section::Changes => {
                        super::row_button(("chg-stage", ix), IconName::Plus, "Stage (Space)", cx)
                    }
                    Section::Staged => super::row_button(
                        ("chg-unstage", ix),
                        IconName::Minus,
                        "Unstage (Space)",
                        cx,
                    ),
                }
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    w3.update(cx, |this, cx| this.row_op(ix, false, cx)).ok();
                }),
            );
        let w = weak.clone();
        let (staged, unstaged, untracked) = (r.staged, r.unstaged, r.untracked);
        div()
            .id(("chg", ix))
            .group(group)
            .h(px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .pl_4()
            .pr_1()
            .text_ui()
            .cursor_pointer()
            .when(selected, |d| d.bg(sel_bg))
            .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
            .child(
                div()
                    .w(px(XY_W))
                    .flex_none()
                    .font_family(mono)
                    .text_small()
                    .text_color(color)
                    .child(letter),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(if deleted { muted } else { fg })
                    .when(deleted, |d| d.line_through())
                    .child(r.name.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_small()
                    .text_color(muted)
                    .child(r.dir.clone()),
            )
            .child(buttons)
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus.clone(), cx);
                this.open(ix, cx);
            }))
            .context_menu(move |menu, _, _| {
                let mut menu = menu;
                let item = |label: &'static str, ev: fn(PathBuf) -> ChangesEvent| {
                    let (w, p) = (w.clone(), abs.clone());
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        w.update(cx, |_, cx| cx.emit(ev(p.clone()))).ok();
                    })
                };
                let op = |label: &'static str, discard: bool| {
                    let w = w.clone();
                    PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        w.update(cx, |this, cx| this.row_op(ix, discard, cx)).ok();
                    })
                };
                if unstaged {
                    menu = menu.item(item("Open Changes", |p| {
                        ChangesEvent::Diff(p, DiffKind::Unstaged)
                    }));
                }
                if staged {
                    menu = menu.item(item("Open Staged Changes", |p| {
                        ChangesEvent::Diff(p, DiffKind::Staged)
                    }));
                }
                menu = menu
                    .item(item("Open File", ChangesEvent::Open))
                    .item(item("Reveal in Files", ChangesEvent::Reveal))
                    .separator();
                match sec {
                    Section::Changes => menu.item(op("Stage", false)).item(op(
                        if untracked {
                            "Delete Untracked…"
                        } else {
                            "Discard Changes…"
                        },
                        true,
                    )),
                    Section::Staged => menu.item(op("Unstage", false)),
                }
            })
            .into_any_element()
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let c = self.counts;
        let mut parts = Vec::new();
        if c.unstaged > 0 {
            parts.push(format!("{} unstaged", c.unstaged));
        }
        if c.staged > 0 {
            parts.push(format!("{} staged", c.staged));
        }
        if c.untracked > 0 {
            parts.push(format!("{} untracked", c.untracked));
        }
        if c.conflicted > 0 {
            parts.push(format!("{} conflicted", c.conflicted));
        }
        // The total is the status bar's number: a path both staged and unstaged counts once.
        // Each part is its own element so a narrow navigator wraps between parts only.
        let total = match self.rows.len() {
            0 => "No changes".to_owned(),
            n if parts.is_empty() => format!("{n} changed"),
            n => format!("{n} changed:"),
        };
        for p in parts.iter_mut().rev().skip(1) {
            p.push_str(" ·");
        }
        let summary = div()
            .flex()
            .flex_wrap()
            .gap_x_1()
            .text_small()
            .text_color(muted)
            .child(total)
            .children(parts);
        let hover = theme.list_hover;
        let focus = self.focus.clone();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_2()
            .border_b_1()
            .border_color(border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_ui()
                    .child(
                        div()
                            .id("changes-branch")
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_1()
                            .rounded(radius::SM)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .child(
                                Icon::new(gpui_kit::assets::IconName::GitBranch)
                                    .small()
                                    .text_color(muted),
                            )
                            .child(div().min_w_0().truncate().child(self.branch.clone()))
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted))
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Switch Branch…")
                                    .build(window, cx)
                            })
                            .on_click(|_, window, cx| {
                                window.dispatch_action(Box::new(crate::actions::SwitchBranch), cx)
                            }),
                    )
                    .child(
                        super::row_button(
                            "changes-refresh",
                            IconName::RefreshCw,
                            "Re-read the repository",
                            cx,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Refresh))),
                    )
                    .child(super::more_menu(focus, cx)),
            )
            // The empty state below says "No Changes" once (ADR 1043).
            .when(!self.rows.is_empty(), |d| d.child(summary))
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let message = |text: SharedString| {
            div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child(text)
                .into_any_element()
        };
        let body = match &self.state {
            State::Waiting => message("Reading the repository…".into()),
            State::NoRepository => message("This folder is not in a git repository.".into()),
            State::Bare => message("Bare repository: no working tree.".into()),
            State::Failed(e) => message(format!("Git: {e}").into()),
            State::Ready => {
                let list = if self.items.is_empty() {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(crate::design::ui::empty_state(
                            gpui_kit::assets::IconName::CircleCheck,
                            "No Changes",
                            "The working tree matches HEAD. Edits show here, ready to stage \
                             and commit.",
                            cx,
                        ))
                        .into_any_element()
                } else {
                    div()
                        .id("changes-list")
                        .key_context("ChangesList")
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .on_action(cx.listener(|this, _: &OpenRow, _, cx| {
                            if let Some(ix) = this.selected {
                                this.open(ix, cx);
                            }
                        }))
                        .on_action(cx.listener(|this, _: &ToggleRow, _, cx| {
                            if let Some(ix) = this.selected {
                                this.row_op(ix, false, cx);
                            }
                        }))
                        .on_action(cx.listener(|this, _: &DiscardRow, _, cx| {
                            if let Some(ix) = this.selected
                                && matches!(
                                    this.items.get(ix),
                                    Some(Item::Row(Section::Changes, _))
                                )
                            {
                                this.row_op(ix, true, cx);
                            }
                        }))
                        .on_action(
                            cx.listener(|this, _: &SelectNext, _, cx| this.select_step(true, cx)),
                        )
                        .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| {
                            this.select_step(false, cx)
                        }))
                        .child(
                            uniform_list(
                                "changes-rows",
                                self.items.len(),
                                cx.processor(Self::render_rows),
                            )
                            .size_full()
                            .py_1()
                            .track_scroll(&self.scroll),
                        )
                        .vertical_scrollbar(&self.scroll)
                        .into_any_element()
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.header(cx))
                    .child(self.commit_box(window, cx))
                    .child(list)
                    .into_any_element()
            }
        };
        div()
            .id("changes")
            .track_focus(&self.focus)
            .size_full()
            .child(body)
    }
}
