//! A read-only diff in the editor area (ADR 0321): git changes of a file (C-09 step 10:
//! index → buffer or working tree, `HEAD` → index), a commit (C-09b: `git show`, from the
//! blame gutter or the log) and the "changed on disk" compare of an edited buffer with its
//! file (B-06, ED-04 / G8).
//!
//! The patch is computed off the UI thread with ide-git's line diff (`diff_file` or
//! `FileDiff::compute`, histogram, 3 lines of context) and shown by gpui-component's
//! virtualized `Diff` (split or unified), which parses the unified text and highlights
//! syntax on its own background thread. "Copy as Patch" copies the same unified text.
//!
//! Git diffs stage and unstage (C-09b; ADR 0822): each hunk has a marker in the gutter
//! (+ stages it, − unstages it), and lines selected by their numbers are staged, unstaged
//! or discarded from the toolbar. The view only builds the selection from the `FileDiff`
//! it shows; the workspace runs it and recomputes the view.

use crate::design::{TypeScale as _, radius, space};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffChangeIndicator, DiffEvent, DiffFile, DiffGutterMarker, DiffLinePosition,
    DiffLineRange, DiffMode, DiffSide, DiffState,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_git::diff::LineKind;
use ide_git::{FileDiff, LineSelection};

/// What the diff compares (for its title and actions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Git: index → working tree (or the open buffer).
    Unstaged,
    /// Git: `HEAD` → index.
    Staged,
    /// The file on disk → the unsaved buffer (an external change while edited).
    DiskConflict,
    /// Git: a commit against its first parent (full id).
    Commit(String),
}

/// What a selection or a hunk marker asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkOp {
    /// Into the index.
    Stage,
    /// Out of the index.
    Unstage,
    /// Out of the working copy (asks first).
    Discard,
}

/// Diff lines over this many bytes are shown shortened (VSC-07, JB-07, ZED-07; ADR 1114).
/// The `Diff` component shapes its widest lines whole on the UI thread: a diff holding a
/// 2 MB line (minified JavaScript, a one-line JSON dump) stalled it for 1.7 s (0.9 s at
/// 1 MB, llvmpipe under Xvfb). The editor itself stops highlighting at the same length.
/// Copy as Patch and staging use the whole lines.
const LONG_LINE: usize = 10_000;

/// `patch` with each line longer than [`LONG_LINE`] bytes cut there (at a character
/// boundary) and ended with ` …`, and how many lines were cut. Borrows when none is.
fn shown_patch(patch: &str) -> (std::borrow::Cow<'_, str>, usize) {
    if patch.len() <= LONG_LINE || !patch.split('\n').any(|l| l.len() > LONG_LINE) {
        return (std::borrow::Cow::Borrowed(patch), 0);
    }
    let mut out = String::with_capacity(patch.len().min(1 << 20));
    let mut cut = 0;
    for line in patch.split_inclusive('\n') {
        let (body, end) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if body.len() > LONG_LINE {
            let mut at = LONG_LINE;
            while !body.is_char_boundary(at) {
                at -= 1;
            }
            out.push_str(&body[..at]);
            out.push_str(" …");
            out.push_str(end);
            cut += 1;
        } else {
            out.push_str(line);
        }
    }
    (std::borrow::Cow::Owned(out), cut)
}

/// A finished diff computation.
pub struct Computed {
    /// Lines shown shortened (over [`LONG_LINE`] bytes).
    pub shortened: usize,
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
    /// The line diff behind a single-file view (staging builds selections from it).
    pub diff: Option<Arc<FileDiff>>,
    /// A commit: its header (id, author, date line, message).
    pub commit: Option<CommitHeader>,
}

/// A commit view's header.
#[derive(Clone, Debug)]
pub struct CommitHeader {
    /// Full id.
    pub id: SharedString,
    /// `Ada Lovelace <ada@example.invalid> · 2024-05-01 (3 days ago)`.
    pub byline: SharedString,
    /// The whole message.
    pub message: SharedString,
}

impl Computed {
    /// Wraps a `FileDiff` (`old_name`/`new_name` as in `git diff`: `a/<rel>`, `b/<rel>`).
    pub fn from_diff(d: &ide_git::FileDiff, old_name: &str, new_name: &str) -> Computed {
        let patch = String::from_utf8_lossy(&d.to_unified(old_name, new_name)).into_owned();
        let (shown, shortened) = shown_patch(&patch);
        let files = if d.is_binary() || patch.is_empty() {
            Vec::new()
        } else {
            DiffFile::parse(&shown).unwrap_or_default()
        };
        drop(shown);
        Computed {
            shortened,
            stats: d.stats(),
            binary: d.is_binary(),
            first_new_line: d.hunks().first().map(|h| h.new_start.max(1) as usize),
            patch,
            files,
            diff: None,
            commit: None,
        }
    }

    /// Like [`Computed::from_diff`], keeping the diff for staging.
    pub fn from_git_diff(d: ide_git::FileDiff, old_name: &str, new_name: &str) -> Computed {
        let mut c = Computed::from_diff(&d, old_name, new_name);
        c.diff = Some(Arc::new(d));
        c
    }

    /// A commit's `git show` patch (several files).
    pub fn from_commit(d: &ide_git::CommitDetail, now: i64) -> Computed {
        let (shown, shortened) = shown_patch(&d.patch);
        let files = DiffFile::parse(&shown).unwrap_or_default();
        drop(shown);
        let (a, r) = files.iter().fold((0u32, 0u32), |(a, r), f| {
            (a + f.additions() as u32, r + f.deletions() as u32)
        });
        let date = crate::git_ui::blame::date(d.time, "+0000");
        Computed {
            shortened,
            patch: d.patch.clone(),
            stats: (a, r),
            binary: false,
            files,
            first_new_line: None,
            diff: None,
            commit: Some(CommitHeader {
                id: d.id.clone().into(),
                byline: format!(
                    "{} <{}> · {date} ({})",
                    d.author,
                    d.author_mail,
                    crate::git_ui::blame::ago(d.time, now)
                )
                .into(),
                message: d.message.clone().into(),
            }),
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
    /// Stage, unstage or discard these lines of the diff shown.
    Apply {
        /// What to do.
        op: HunkOp,
        /// The file.
        path: PathBuf,
        /// The diff the lines are from (a stale one is refused).
        diff: Arc<FileDiff>,
        /// The lines.
        sel: LineSelection,
    },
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
    /// A commit view: the file to scroll to once shown.
    pending_file: Option<SharedString>,
    /// Lines selected by their numbers (staging acts on them).
    selected: Option<DiffLineRange>,
    focus: FocusHandle,
    _state_sub: Option<Subscription>,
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

/// The header's message area before it scrolls.
const MESSAGE_H: f32 = 160.;

impl DiffView {
    /// A view that waits for its computation ([`DiffView::set_computed`]).
    pub fn new(path: PathBuf, rel: SharedString, kind: Kind, cx: &mut Context<Self>) -> Self {
        let (title, subtitle): (SharedString, SharedString) = match &kind {
            Kind::Unstaged => (
                format!("{rel} — changes").into(),
                "Index → working copy (unsaved edits included)".into(),
            ),
            Kind::Staged => (format!("{rel} — staged").into(), "HEAD → index".into()),
            Kind::DiskConflict => (
                format!("{rel} — changed on disk").into(),
                "File on disk → your unsaved edits".into(),
            ),
            Kind::Commit(id) => (
                format!("Commit {}", &id[..id.len().min(7)]).into(),
                "Reading the commit…".into(),
            ),
        };
        Self {
            path,
            kind,
            title,
            subtitle,
            state: None,
            computed: None,
            error: None,
            mode: DiffMode::Split,
            rel,
            pending_line: None,
            pending_file: None,
            selected: None,
            focus: cx.focus_handle(),
            _state_sub: None,
        }
    }

    /// What the view compares.
    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    /// The file (a commit view: the file it was opened from, or empty).
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Scroll to this one-based new-side line once shown (a gutter marker's hunk).
    pub fn reveal_line(&mut self, line: usize, cx: &mut Context<Self>) {
        self.pending_line = Some(line);
        self.apply_pending(cx);
    }

    /// A commit view: scroll to this file (`b/…` path of the patch) once shown.
    pub fn reveal_file(&mut self, rel: SharedString, cx: &mut Context<Self>) {
        self.pending_file = Some(rel);
        self.apply_pending(cx);
    }

    /// The new-side line at the top, to keep the place across a recompute.
    pub fn top_line(&self, cx: &App) -> Option<usize> {
        let s = self.state.as_ref()?.read(cx);
        s.top_visible_line(DiffSide::Modified).map(|p| p.line())
    }

    fn apply_pending(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.state.clone() else {
            return;
        };
        if let Some(f) = self.pending_file.take() {
            let path = self
                .computed
                .as_ref()
                .and_then(|c| c.files.iter().find(|d| d.path().as_ref() == f.as_ref()))
                .map(|d| d.path().clone());
            if let Some(p) = path {
                state.update(cx, |s, cx| s.scroll_to_file(&p, cx));
            }
            return;
        }
        let Some(line) = self.pending_line else {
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
                self.selected = None;
                self.state = (!files.is_empty())
                    .then(|| cx.new(|cx| DiffState::new(files, cx).with_mode(mode)));
                self._state_sub = self.state.as_ref().map(|s| {
                    cx.subscribe(s, |this, _, ev: &DiffEvent, cx| match ev {
                        DiffEvent::SelectionChanged(r) => {
                            this.selected = r.clone();
                            cx.notify();
                        }
                        DiffEvent::SelectionEnded(r) => {
                            this.selected = Some(r.clone());
                            cx.notify();
                        }
                        _ => {}
                    })
                });
                if let Some(h) = &c.commit {
                    let summary = h.message.lines().next().unwrap_or_default();
                    self.title = format!("{} {summary}", &h.id[..h.id.len().min(7)]).into();
                    self.subtitle = h.byline.clone();
                }
                if self.pending_line.is_none() && self.pending_file.is_none() {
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

    /// The ops this view offers.
    fn ops(&self) -> &'static [HunkOp] {
        match self.kind {
            Kind::Unstaged => &[HunkOp::Stage, HunkOp::Discard],
            Kind::Staged => &[HunkOp::Unstage],
            Kind::DiskConflict | Kind::Commit(_) => &[],
        }
    }

    /// Stage, unstage or discard the selected lines (`false`: this view has no selection
    /// for `op`).
    pub fn apply_selection(&mut self, op: HunkOp, cx: &mut Context<Self>) -> bool {
        if !self.ops().contains(&op) {
            return false;
        }
        let (Some(range), Some(diff)) = (
            self.selected.clone(),
            self.computed.as_ref().and_then(|c| c.diff.clone()),
        ) else {
            return false;
        };
        let sel = selection_of(&diff, &range, self.mode);
        if sel.is_empty() {
            return false;
        }
        cx.emit(DiffViewEvent::Apply {
            op,
            path: self.path.clone(),
            diff,
            sel,
        });
        true
    }

    fn apply_hunk(&mut self, hunk: usize, cx: &mut Context<Self>) {
        let Some(diff) = self.computed.as_ref().and_then(|c| c.diff.clone()) else {
            return;
        };
        let op = match self.kind {
            Kind::Unstaged => HunkOp::Stage,
            Kind::Staged => HunkOp::Unstage,
            _ => return,
        };
        let sel = LineSelection::hunks(&diff, &[hunk]);
        cx.emit(DiffViewEvent::Apply {
            op,
            path: self.path.clone(),
            diff,
            sel,
        });
    }

    /// One marker per hunk, on its first changed line.
    fn markers(&self) -> Vec<DiffGutterMarker> {
        let (Some(c), true) = (self.computed.as_ref(), !self.ops().is_empty()) else {
            return Vec::new();
        };
        let (Some(diff), Some(file)) = (c.diff.as_ref(), c.files.first()) else {
            return Vec::new();
        };
        let label = match self.kind {
            Kind::Staged => "Unstage Hunk",
            _ => "Stage Hunk",
        };
        diff.hunks()
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let l = diff
                    .lines()
                    .get(h.lines.clone())?
                    .iter()
                    .find(|l| l.kind != LineKind::Context)?;
                let pos = match (l.kind, l.old_line, l.new_line) {
                    (LineKind::Added, _, Some(n)) => (DiffSide::Modified, n),
                    (LineKind::Removed, Some(o), _) => (DiffSide::Original, o),
                    _ => return None,
                };
                Some(
                    DiffGutterMarker::new(
                        ElementId::NamedInteger("hunk".into(), i as u64),
                        DiffLinePosition::new(file.path().clone(), pos.0, pos.1 as usize),
                    )
                    .with_label(label),
                )
            })
            .collect()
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
        let shortened = self.computed.as_ref().map_or(0, |c| c.shortened);
        let split = self.mode == DiffMode::Split;
        let path = self.path.clone();
        let has_patch = self.computed.as_ref().is_some_and(|c| !c.patch.is_empty());
        let selection =
            self.selected.is_some() && self.computed.as_ref().is_some_and(|c| c.diff.is_some());
        let commit_id = match &self.kind {
            Kind::Commit(id) => Some(id.clone()),
            _ => None,
        };
        let is_commit = commit_id.is_some();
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
                            .truncate()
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
            .when(shortened > 0, |d| {
                d.child(
                    div()
                        .id("diff-shortened")
                        .text_small()
                        .text_color(muted)
                        .child(if shortened == 1 {
                            "1 line over 10,000 characters is shortened here".to_owned()
                        } else {
                            format!("{shortened} lines over 10,000 characters are shortened here")
                        }),
                )
            })
            .child(div().flex_1())
            .when(selection, |d| {
                let mut d = d;
                for &op in self.ops() {
                    let (id, label) = match op {
                        HunkOp::Stage => ("diff-stage-sel", "Stage Selected Lines"),
                        HunkOp::Unstage => ("diff-unstage-sel", "Unstage Selected Lines"),
                        HunkOp::Discard => ("diff-discard-sel", "Discard Selected Lines…"),
                    };
                    let b = Button::new(id).label(label).small();
                    let b = if op == HunkOp::Discard {
                        b.outline()
                    } else {
                        b.primary()
                    };
                    d = d.child(b.on_click(cx.listener(move |this, _, _, cx| {
                        this.apply_selection(op, cx);
                    })));
                }
                d
            })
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
            .children(commit_id.map(|id| {
                Button::new("diff-copy-sha")
                    .label("Copy SHA")
                    .ghost()
                    .small()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(id.clone()))
                    })
            }))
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
            .when(self.kind != Kind::DiskConflict && !is_commit, |d| {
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
                    .tooltip(|window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new("Close (Escape)")
                            .build(window, cx)
                    })
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DiffViewEvent::Close))),
            )
    }

    /// A commit's message body under the toolbar (the toolbar has the subject); none for a
    /// one-line message.
    fn commit_message(&self, cx: &App) -> Option<AnyElement> {
        let h = self.computed.as_ref()?.commit.as_ref()?;
        let body = message_body(&h.message);
        if body.is_empty() {
            return None;
        }
        let body = SharedString::from(body.to_owned());
        let p = crate::design::colors(cx);
        Some(
            div()
                .id("commit-message")
                .flex_none()
                .max_h(px(MESSAGE_H))
                .overflow_y_scroll()
                .px(space::S3)
                .py(space::S2)
                .border_b_1()
                .border_color(p.border)
                .bg(p.panel)
                .text_ui()
                .text_color(p.text)
                .whitespace_normal()
                .child(body)
                .into_any_element(),
        )
    }
}

/// A commit message without its subject line and the blank lines after it.
fn message_body(message: &str) -> &str {
    match message.split_once('\n') {
        Some((_, rest)) => rest.trim(),
        None => "",
    }
}

/// The changed lines of `diff` that `range` (a selection of line numbers) covers. In the
/// split view a selection inside one column takes that side's lines only.
fn selection_of(diff: &FileDiff, range: &DiffLineRange, mode: DiffMode) -> LineSelection {
    let mut sel = LineSelection::new();
    let on = |side: DiffSide, n: usize| {
        let n = n as u32;
        move |l: &&ide_git::diff::DiffLine| match side {
            DiffSide::Original => l.old_line == Some(n) && l.kind != LineKind::Added,
            DiffSide::Modified => l.new_line == Some(n) && l.kind != LineKind::Removed,
        }
    };
    if range.side() == range.end_side() && mode == DiffMode::Split {
        let (a, b) = (
            range.start().min(range.end()) as u32,
            range.start().max(range.end()) as u32,
        );
        for l in diff.lines() {
            match (range.side(), l.kind, l.old_line, l.new_line) {
                (DiffSide::Original, LineKind::Removed, Some(o), _) if (a..=b).contains(&o) => {
                    sel.add_old(o)
                }
                (DiffSide::Modified, LineKind::Added, _, Some(n)) if (a..=b).contains(&n) => {
                    sel.add_new(n)
                }
                _ => {}
            }
        }
        return sel;
    }
    let ix = |side, n| diff.lines().iter().position(|l| on(side, n)(&l));
    if let (Some(a), Some(b)) = (
        ix(range.side(), range.start()),
        ix(range.end_side(), range.end()),
    ) {
        sel.add_span(diff, a, b);
    }
    sel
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
            (None, None, _) => msg(match self.kind {
                Kind::Commit(_) => "Reading the commit…".into(),
                _ => "Computing the diff…".into(),
            }),
            (None, Some(c), _) if c.binary => msg("Binary files differ.".into()),
            (None, Some(_), None) => msg(match &self.kind {
                Kind::DiskConflict => {
                    "The file on disk now matches your edits: nothing to compare.".into()
                }
                Kind::Commit(_) => "This commit changes no file against its parent.".into(),
                _ => format!("No differences in {}.", self.rel).into(),
            }),
            (None, Some(_), Some(state)) => {
                let path = self.path.clone();
                let open = matches!(self.kind, Kind::Unstaged | Kind::Staged);
                let weak = cx.entity().downgrade();
                let markers = self.markers();
                let has_markers = !markers.is_empty();
                let staged = self.kind == Kind::Staged;
                let hunk_ix: Vec<(ElementId, usize)> = markers
                    .iter()
                    .enumerate()
                    .map(|(i, m)| (m.id().clone(), i))
                    .collect();
                let w2 = weak.clone();
                div()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Diff::new(state)
                            .change_indicator(DiffChangeIndicator::Bars)
                            .when(has_markers, |d| {
                                d.gutter_markers(markers)
                                    .render_gutter_marker(move |m, _, _| {
                                        let id = m.id().clone();
                                        let hunk = hunk_ix
                                            .iter()
                                            .find(|(i, _)| *i == id)
                                            .map_or(0, |(_, h)| *h);
                                        let w = w2.clone();
                                        Button::new(id)
                                            .icon(if staged {
                                                IconName::Minus
                                            } else {
                                                IconName::Plus
                                            })
                                            .ghost()
                                            .xsmall()
                                            .tooltip(m.label().clone())
                                            .on_click(move |_, _, cx| {
                                                w.update(cx, |this, cx| this.apply_hunk(hunk, cx))
                                                    .ok();
                                            })
                                    })
                            })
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
            .children(self.commit_message(cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Computed, DiffLineRange, DiffMode, DiffSide, FileDiff, LONG_LINE, message_body,
        selection_of, shown_patch,
    };

    /// VSC-07, JB-07, ZED-07 (ADR 1114): a diff of a long line shows it cut, the patch
    /// copied and the line diff staged from keep it whole.
    #[test]
    fn long_lines_are_shortened_in_the_view_only() {
        let long = format!("x = [{}]", "1, ".repeat(400_000));
        let old = format!("a\n{long}\nb\n");
        let new = format!("a\n{long}9\nb\n");
        let c = Computed::from_diff(&d(&old, &new), "a/f.ex", "b/f.ex");
        assert_eq!(c.shortened, 2, "the removed and the added line");
        assert!(
            c.patch.contains(&format!("+{long}9\n")),
            "the patch is whole"
        );
        assert_eq!(c.files.len(), 1, "the shortened patch parses");
        let (view, _) = shown_patch(&c.patch);
        let shown = view.lines().map(str::len).max().unwrap();
        assert!(shown <= LONG_LINE + 8, "shown {shown} bytes");
        // Short patches are borrowed; a cut never splits a character.
        assert!(matches!(
            shown_patch("+a\n").0,
            std::borrow::Cow::Borrowed(_)
        ));
        let wide = format!("+{}\n", "é".repeat(LONG_LINE));
        let (s, n) = shown_patch(&wide);
        assert_eq!(n, 1);
        assert!(s.ends_with(" …\n") && s.len() < wide.len());
    }

    fn d(old: &str, new: &str) -> FileDiff {
        FileDiff::compute(
            old.as_bytes(),
            new.as_bytes(),
            ide_git::DiffOptions::default(),
        )
    }

    #[test]
    fn the_body_leaves_out_the_subject() {
        assert_eq!(message_body("Readme"), "");
        assert_eq!(message_body("Readme\n"), "");
        assert_eq!(
            message_body("Fix tax\n\nRound per line.\nThen sum.\n"),
            "Round per line.\nThen sum."
        );
    }

    #[test]
    fn a_selection_takes_the_lines_it_covers() {
        let diff = d("a\nb\nc\nd\n", "a\nB\nc\nD\nE\n");
        // Unified: from new line 2 to new line 2 (B), the removed b sits before it.
        let r = DiffLineRange::new("f", DiffSide::Original, 2, 2).with_end_side(DiffSide::Modified);
        let sel = selection_of(&diff, &r, DiffMode::Unified);
        assert!(sel.has_old(2) && sel.has_new(2));
        assert!(!sel.has_new(4));
        // Split, the new column only: D and E, not the removed d.
        let r = DiffLineRange::new("f", DiffSide::Modified, 4, 5);
        let sel = selection_of(&diff, &r, DiffMode::Split);
        assert!(sel.has_new(4) && sel.has_new(5) && !sel.has_old(4));
    }
}
