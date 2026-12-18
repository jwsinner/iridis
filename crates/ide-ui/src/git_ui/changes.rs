//! The CHANGES navigator (VC-01, C-09 step 6): the branch, the counts, and every changed
//! file of the project with its porcelain `XY` letters, sorted by path. Clicking a file
//! opens its diff; staging and committing stay in the terminal (spec §4 VC-01).
//!
//! Rows come prebuilt from the background job that also builds the tree badges
//! ([`super::change_rows`]); rendering goes through `uniform_list`, so a frame builds only
//! the visible rows and clones refcounts.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;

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

/// The CHANGES navigator.
pub struct ChangesPanel {
    state: State,
    branch: SharedString,
    counts: Counts,
    rows: Arc<[ChangeRow]>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<ChangesEvent> for ChangesPanel {}

const ROW_H: f32 = 24.;

impl ChangesPanel {
    /// Empty.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            state: State::Waiting,
            branch: SharedString::new_static(""),
            counts: Counts::default(),
            rows: Arc::from(Vec::new()),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// No repository, bare, or an error (clears the list).
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        if !matches!(self.state, State::Ready) {
            self.rows = Arc::from(Vec::new());
            self.branch = SharedString::new_static("");
            self.counts = Counts::default();
            self.selected = None;
        }
        cx.notify();
    }

    /// A new snapshot's rows (swaps the pointer; the selection follows the path).
    pub fn set_rows(
        &mut self,
        branch: SharedString,
        counts: Counts,
        rows: Arc<[ChangeRow]>,
        cx: &mut Context<Self>,
    ) {
        let sel = self
            .selected
            .and_then(|i| self.rows.get(i))
            .map(|r| r.abs.clone());
        self.state = State::Ready;
        self.branch = branch;
        self.counts = counts;
        self.rows = rows;
        self.selected = sel.and_then(|p| self.rows.iter().position(|r| r.abs == p));
        cx.notify();
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(r) = self.rows.get(ix) else { return };
        self.selected = Some(ix);
        let kind = if r.unstaged {
            DiffKind::Unstaged
        } else {
            DiffKind::Staged
        };
        cx.emit(ChangesEvent::Diff(r.abs.clone(), kind));
        cx.notify();
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
        );
        let mono = theme.mono_font_family.clone();
        let weak = cx.entity().downgrade();
        let mut out = Vec::with_capacity(range.len());
        for ix in range {
            let Some(r) = self.rows.get(ix) else { break };
            let (_, color) = super::badge(r.state, cx);
            let selected = self.selected == Some(ix);
            let abs = r.abs.clone();
            let (staged, unstaged) = (r.staged, r.unstaged);
            let w = weak.clone();
            let tip: SharedString = match &r.from {
                Some(from) => format!("{} (from {from})", super::describe(r.state)).into(),
                None => super::describe(r.state).into(),
            };
            out.push(
                div()
                    .id(("chg", ix))
                    .h(px(ROW_H))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .text_ui()
                    .cursor_pointer()
                    .when(selected, |d| d.bg(sel_bg))
                    .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                    .child(
                        div()
                            .w(px(22.))
                            .flex_none()
                            .font_family(mono.clone())
                            .text_small()
                            .text_color(color)
                            .child(r.xy.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(if r.state == ide_git::FileState::Deleted {
                                muted
                            } else {
                                fg
                            })
                            .when(r.state == ide_git::FileState::Deleted, |d| d.line_through())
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
                        menu.item(item("Open File", ChangesEvent::Open))
                            .item(item("Reveal in Files", ChangesEvent::Reveal))
                    })
                    .into_any_element(),
            );
        }
        out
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
                        Icon::new(gpui_kit::assets::IconName::GitBranch)
                            .small()
                            .text_color(muted),
                    )
                    .child(div().flex_1().truncate().child(self.branch.clone()))
                    .child(
                        div()
                            .id("changes-refresh")
                            .p_1()
                            .rounded(radius::SM)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.list_hover))
                            .child(Icon::new(IconName::RefreshCw).xsmall().text_color(muted))
                            .tooltip(|window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new("Re-read the repository")
                                    .build(window, cx)
                            })
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ChangesEvent::Refresh))),
                    ),
            )
            .child(summary)
            .child(
                div()
                    .text_small()
                    .text_color(muted)
                    .child("Stage and commit in the terminal."),
            )
    }
}

impl Render for ChangesPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
                let list = if self.rows.is_empty() {
                    message("The working tree matches HEAD.".into())
                } else {
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(
                            uniform_list(
                                "changes-rows",
                                self.rows.len(),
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
