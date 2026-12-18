//! A read-only diff in the editor area (ADR 0321): git changes of a file (C-09 step 10:
//! index → buffer or working tree, `HEAD` → index) and the "changed on disk" compare of an
//! edited buffer with its file (B-06, ED-04 / G8).
//!
//! The patch is computed off the UI thread with ide-git's line diff (`diff_file` or
//! `FileDiff::compute`, histogram, 3 lines of context) and shown by gpui-component's
//! virtualized `Diff` (split or unified), which parses the unified text and highlights
//! syntax on its own background thread. "Copy as Patch" copies the same unified text.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffChangeIndicator, DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

/// What the diff compares (for its title and actions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Git: index → working tree (or the open buffer).
    Unstaged,
    /// Git: `HEAD` → index.
    Staged,
    /// The file on disk → the unsaved buffer (an external change while edited).
    DiskConflict,
}

/// A finished diff computation.
pub struct Computed {
    /// Unified text (empty: no differences).
    pub patch: String,
    /// Lines added and removed.
    pub stats: (u32, u32),
    /// Binary on either side.
    pub binary: bool,
    /// The patch as `Diff` files (parsed off the UI thread).
    pub files: Vec<DiffFile>,
    /// The first changed line of the new side (one-based), to scroll to.
    pub first_new_line: Option<usize>,
}

impl Computed {
    /// Wraps a `FileDiff` (`old_name`/`new_name` as in `git diff`: `a/<rel>`, `b/<rel>`).
    pub fn from_diff(d: &ide_git::FileDiff, old_name: &str, new_name: &str) -> Computed {
        let patch = String::from_utf8_lossy(&d.to_unified(old_name, new_name)).into_owned();
        let files = if d.is_binary() || patch.is_empty() {
            Vec::new()
        } else {
            DiffFile::parse(&patch).unwrap_or_default()
        };
        Computed {
            stats: d.stats(),
            binary: d.is_binary(),
            first_new_line: d.hunks().first().map(|h| h.new_start.max(1) as usize),
            patch,
            files,
        }
    }
}

/// Events for the workspace.
pub enum DiffViewEvent {
    /// Close the view (back to the editor).
    Close,
    /// Open the file at a one-based line.
    Open(PathBuf, Option<u32>),
    /// Compare view: take the file on disk.
    Reload(PathBuf),
    /// Compare view: keep the buffer (the next save overwrites the file).
    KeepMine(PathBuf),
}

/// The diff view.
pub struct DiffView {
    path: PathBuf,
    kind: Kind,
    title: SharedString,
    subtitle: SharedString,
    state: Option<Entity<DiffState>>,
    computed: Option<Computed>,
    error: Option<SharedString>,
    mode: DiffMode,
    rel: SharedString,
    pending_line: Option<usize>,
    focus: FocusHandle,
}

impl EventEmitter<DiffViewEvent> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

actions!(diff_view, [CloseDiff]);

/// Escape closes the view.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseDiff, Some("DiffView"))]);
}

impl DiffView {
    /// A view that waits for its computation ([`DiffView::set_computed`]).
    pub fn new(path: PathBuf, rel: SharedString, kind: Kind, cx: &mut Context<Self>) -> Self {
        let (title, subtitle) = match kind {
            Kind::Unstaged => (
                format!("{rel} — changes"),
                "Index → working copy (unsaved edits included)",
            ),
            Kind::Staged => (format!("{rel} — staged"), "HEAD → index"),
            Kind::DiskConflict => (
                format!("{rel} — changed on disk"),
                "File on disk → your unsaved edits",
            ),
        };
        Self {
            path,
            kind,
            title: title.into(),
            subtitle: subtitle.into(),
            state: None,
            computed: None,
            error: None,
            mode: DiffMode::Split,
            rel,
            pending_line: None,
            focus: cx.focus_handle(),
        }
    }

    /// Scroll to this one-based new-side line once shown (a gutter marker's hunk).
    pub fn reveal_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.pending_line = Some(line);
        self.apply_pending(cx);
    }

    fn apply_pending(&mut self, cx: &mut Context<Self>) {
        let (Some(state), Some(line)) = (&self.state, self.pending_line) else {
            return;
        };
        let Some(file) = self.computed.as_ref().and_then(|c| c.files.first()) else {
            return;
        };
        let pos = DiffLinePosition::new(file.path().clone(), DiffSide::Modified, line);
        state.update(cx, |s, cx| s.scroll_to_line(pos, cx));
        self.pending_line = None;
    }

    /// The computation finished.
    pub fn set_computed(&mut self, r: Result<Computed, String>, cx: &mut Context<Self>) {
        match r {
            Ok(c) => {
                let files = c.files.clone();
                let mode = self.mode;
                self.state = (!files.is_empty())
                    .then(|| cx.new(|cx| DiffState::new(files, cx).with_mode(mode)));
                if self.pending_line.is_none() {
                    self.pending_line = c.first_new_line;
                }
                self.computed = Some(c);
                self.error = None;
                self.apply_pending(cx);
            }
            Err(e) => self.error = Some(e.into()),
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        self.mode = mode;
        if let Some(s) = &self.state {
            s.update(cx, |s, cx| s.set_mode(mode, cx));
        }
        cx.notify();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (muted, border, success, danger, bar) = (
            theme.muted_foreground,
            theme.border,
            theme.success,
            theme.danger,
            theme.tab_bar,
        );
        let stats = self.computed.as_ref().map(|c| c.stats);
        let split = self.mode == DiffMode::Split;
        let path = self.path.clone();
        let has_patch = self.computed.as_ref().is_some_and(|c| !c.patch.is_empty());
        div()
            .h(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .bg(bar)
            .border_b_1()
            .border_color(border)
            .child(Icon::new(gpui_kit::assets::IconName::FileDiff).small())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(div().text_ui().truncate().child(self.title.clone()))
                    .child(
                        div()
                            .text_small()
                            .text_color(muted)
                            .child(self.subtitle.clone()),
                    ),
            )
            .children(stats.map(|(a, d)| {
                div()
                    .flex()
                    .gap_1()
                    .text_small()
                    .child(div().text_color(success).child(format!("+{a}")))
                    .child(div().text_color(danger).child(format!("−{d}")))
            }))
            .child(div().flex_1())
            .when(self.kind == Kind::DiskConflict, |d| {
                let (p1, p2) = (path.clone(), path.clone());
                d.child(
                    Button::new("diff-reload")
                        .label("Reload from Disk")
                        .outline()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DiffViewEvent::Reload(p1.clone()))
                        })),
                )
                .child(
                    Button::new("diff-keep")
                        .label("Keep Mine")
                        .primary()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DiffViewEvent::KeepMine(p2.clone()))
                        })),
                )
            })
            .child(
                Button::new("diff-mode")
                    .label(if split { "Unified" } else { "Side by Side" })
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_mode(
                            if split {
                                DiffMode::Unified
                            } else {
                                DiffMode::Split
                            },
                            cx,
                        )
                    })),
            )
            .when(has_patch, |d| {
                d.child(
                    Button::new("diff-copy")
                        .label("Copy as Patch")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(c) = &this.computed {
                                cx.write_to_clipboard(ClipboardItem::new_string(c.patch.clone()));
                            }
                        })),
                )
            })
            .when(self.kind != Kind::DiskConflict, |d| {
                let p = path.clone();
                d.child(
                    Button::new("diff-open")
                        .label("Open File")
                        .ghost()
                        .small()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(DiffViewEvent::Open(p.clone(), None))
                        })),
                )
            })
            .child(
                div()
                    .id("diff-close")
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(radius::SM)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.list_hover))
                    .child(Icon::new(IconName::Close).small())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffViewEvent::Close))),
            )
    }
}

impl Render for DiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let bg = cx.theme().background;
        let msg = |t: SharedString| {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_ui()
                .text_color(muted)
                .child(t)
                .into_any_element()
        };
        let body = match (&self.error, &self.computed, &self.state) {
            (Some(e), _, _) => msg(e.clone()),
            (None, None, _) => msg("Computing the diff…".into()),
            (None, Some(c), _) if c.binary => msg("Binary files differ.".into()),
            (None, Some(_), None) => msg(match self.kind {
                Kind::DiskConflict => {
                    "The file on disk now matches your edits: nothing to compare.".into()
                }
                _ => format!("No differences in {}.", self.rel).into(),
            }),
            (None, Some(_), Some(state)) => {
                let path = self.path.clone();
                let open = self.kind != Kind::DiskConflict;
                let weak = cx.entity().downgrade();
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Diff::new(state)
                            .change_indicator(DiffChangeIndicator::Bars)
                            .when(open, |d| {
                                d.on_line_click(move |pos, _, _, cx| {
                                    if pos.side() != DiffSide::Modified {
                                        return;
                                    }
                                    let ev =
                                        DiffViewEvent::Open(path.clone(), Some(pos.line() as u32));
                                    weak.update(cx, |_, cx| cx.emit(ev)).ok();
                                })
                            })
                            .size_full(),
                    )
                    .into_any_element()
            }
        };
        div()
            .id("diff-view")
            .key_context("DiffView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseDiff, _, cx| cx.emit(DiffViewEvent::Close)))
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(self.toolbar(cx))
            .child(body)
    }
}
