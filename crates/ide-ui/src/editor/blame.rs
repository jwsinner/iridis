//! The blame gutter (C-09b; ADR 0823): a column left of the editor with each run of lines'
//! date and author, a bar tinted by age, the commit on hover, and its diff on click.
//!
//! The blame itself comes from the workspace (`git blame --porcelain` off the UI thread,
//! `ide_git::blame`); a tab keeps it with one entry per buffer row. Edits splice the rows
//! (an edited line shows as not committed) on the UI thread in O(changed rows), so the
//! column never waits for git; saving and committing blame again. The column is painted
//! after the editor from the editor's own row positions of the same frame, so it never lags
//! a scroll; only the rows on screen are shaped.
//!
//! **Groups** (ADR 0937): every group showing a blamed file shows the column, the
//! owner's and each mirror's, from that view's own rows and scroll. The blame is the
//! document's (one `git blame` per file, shared by its views); only the hover is per view.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, InputEdit, Rope};
use gpui_kit::*;
use ide_git::Blame;

use super::{Editors, EditorsEvent, Tab};
use crate::design::{self, TypeScale as _, radius, space};
use crate::git_ui::blame::CommitLabel;

/// The column's width.
pub const BLAME_W: f32 = 232.;
/// The age bar's width.
const BAR_W: f32 = 3.;
/// Text inset from the bar.
const TEXT_X: f32 = 8.;
/// The hover card's width.
const CARD_W: f32 = 380.;

/// The run separator's height.
const HAIRLINE: f32 = 1.;
/// A scroll step before the editor's first layout.
const LINE_FALLBACK: f32 = 16.;

/// A row edited since the blame (not committed).
const EDITED: u32 = u32::MAX;

/// One tab's blame.
pub(super) struct TabBlame {
    blame: Arc<Blame>,
    labels: Arc<[CommitLabel]>,
    /// Per buffer row: an index into `blame.lines`, or [`EDITED`].
    rows: Vec<u32>,
    /// The view under the pointer (its editor state), its row and where the card goes.
    hover: Option<(EntityId, usize, Point<Pixels>)>,
}

impl TabBlame {
    fn commit_at(&self, row: usize) -> Option<(u32, &ide_git::BlameCommit)> {
        let &i = self.rows.get(row)?;
        if i == EDITED {
            return None;
        }
        let l = self.blame.lines.get(i as usize)?;
        Some((l.commit, self.blame.commits.get(l.commit as usize)?))
    }

    /// The label index of `row`: a commit, or `None` for an edited row or past the end.
    fn label_at(&self, row: usize) -> Option<u32> {
        match self.rows.get(row) {
            Some(&EDITED) => Some(u32::MAX),
            Some(&i) => self.blame.lines.get(i as usize).map(|l| l.commit),
            None => None,
        }
    }
}

impl Editors {
    /// The open file at `path` has blame shown.
    pub fn blame_shown(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .any(|t| t.path == path && t.blame.is_some())
    }

    /// Files with blame shown (blamed again after a commit).
    pub fn blamed_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter(|t| t.blame.is_some())
            .map(|t| t.path.clone())
            .collect()
    }

    /// What to blame for the open file at `path`: the buffer when it has unsaved edits
    /// (`None`: the file on disk), and the document version it was taken at.
    pub fn blame_input(&self, path: &Path) -> Option<(Option<Rope>, u64)> {
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        let d = self.store.get(tab.doc)?;
        let rope = tab.dirty.then(|| d.rope().clone());
        Some((rope, d.version().get()))
    }

    /// Installs a blame of `path` taken at document `version`. `false`: the buffer changed
    /// since (blame again).
    pub fn set_blame(
        &mut self,
        path: &Path,
        version: u64,
        blame: Arc<Blame>,
        labels: Arc<[CommitLabel]>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.path == path) else {
            return true;
        };
        if self.store.get(tab.doc).map(|d| d.version().get()) != Some(version) {
            return false;
        }
        let rows = (0..blame.lines.len() as u32).collect();
        tab.blame = Some(TabBlame {
            blame,
            labels,
            rows,
            hover: None,
        });
        cx.notify();
        true
    }

    /// The editor benchmark's blame (`IRIDIS_PERF_EDIT_BLAME`, ADR 0938): a made-up blame
    /// of the open file at `path`, a commit per 40 lines with authors and ages spread
    /// out, installed as a real one is (no git run), so typing is measured with every
    /// view's column shown. `false`: the file is not open.
    pub(crate) fn perf_blame(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some((_, version)) = self.blame_input(path) else {
            return false;
        };
        let Some(lines) = self
            .tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| self.store.get(t.doc))
            .map(|d| d.rope().len_lines(ide_doc::ropey::LineType::LF))
        else {
            return false;
        };
        const NOW: i64 = 1_766_000_000;
        let commits = lines.div_ceil(40).max(1);
        let blame = Blame {
            commits: (0..commits)
                .map(|i| ide_git::BlameCommit {
                    id: format!("{:040x}", i + 1),
                    author: format!("Author {}", i % 7),
                    author_mail: format!("author{}@example.invalid", i % 7),
                    author_time: NOW - (i as i64 % 50) * 86_400 * 7,
                    author_tz: "+0000".into(),
                    committer_time: NOW - (i as i64 % 50) * 86_400 * 7,
                    summary: format!("Change {i}"),
                    boundary: false,
                    previous: None,
                })
                .collect(),
            lines: (0..lines)
                .map(|l| ide_git::BlameLine {
                    commit: (l / 40) as u32,
                    orig_line: l as u32 + 1,
                    path: 0,
                })
                .collect(),
            paths: vec![path.to_string_lossy().into_owned()],
        };
        let labels: Arc<[CommitLabel]> = crate::git_ui::blame::labels(&blame, NOW).into();
        self.set_blame(path, version, Arc::new(blame), labels, cx)
    }

    /// Hides the blame of `path`.
    pub fn clear_blame(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.path == path) {
            t.blame = None;
            cx.notify();
        }
    }

    /// The commit of zero-based `row` in the blame of `path`, if shown.
    pub fn blame_commit_at(&self, path: &Path, row: usize) -> Option<ide_git::BlameCommit> {
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        tab.blame.as_ref()?.commit_at(row).map(|(_, c)| c.clone())
    }

    /// Every edit of tab `ix`: replace the edited rows with not-committed ones.
    pub(super) fn blame_follow_edits(&mut self, ix: usize, edits: &[(InputEdit, Rope)]) {
        let Some(b) = self.tabs.get_mut(ix).and_then(|t| t.blame.as_mut()) else {
            return;
        };
        b.hover = None;
        for (e, _) in edits {
            let start = e.start_position.row;
            let old_end = e.old_end_position.row.max(start);
            let new_end = e.new_end_position.row.max(start);
            if start > b.rows.len() {
                continue;
            }
            let end = (old_end + 1).min(b.rows.len());
            let n = new_end - start + 1;
            b.rows.splice(start..end, std::iter::repeat_n(EDITED, n));
        }
        if let Some((_, after)) = edits.last() {
            // git counts lines as their newlines: a final newline adds no line.
            let lt = ide_doc::ropey::LineType::LF;
            let mut lines = after.len_lines(lt);
            if lines > 0 && after.line_to_byte_idx(lines - 1, lt) == after.len() {
                lines -= 1;
            }
            b.rows.resize(lines, EDITED);
        }
    }

    /// A view's editor of document `ix`, inset by the column while it shows blame.
    pub(super) fn blame_inset(&self, ix: usize, editor: AnyElement) -> AnyElement {
        if self.tabs.get(ix).is_some_and(|t| t.blame.is_some()) {
            div()
                .size_full()
                .pl(px(BLAME_W))
                .child(editor)
                .into_any_element()
        } else {
            editor
        }
    }

    /// The column of document `ix` in its view `view` (the owner's editor or a mirror;
    /// painted after the editor) and the card of the row hovered there.
    pub(super) fn blame_column(
        &self,
        ix: usize,
        view: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let tab = self.tabs.get(ix)?;
        tab.blame.as_ref()?;
        let state = view.downgrade();
        let path = tab.path.clone();
        let weak = cx.entity().downgrade();
        let p = *design::colors(cx);
        let heat = design::palette::heat(p.dark);
        let font = font(cx.theme().font_family.clone());
        let editors = cx.entity().downgrade();
        let paint_path = path.clone();
        let (w1, w2, w3) = (weak.clone(), weak.clone(), weak.clone());
        let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
        let (v1, v2, v3) = (view.clone(), view.clone(), view.clone());
        let column = div()
            .id("blame-column")
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(px(BLAME_W))
            .bg(p.panel)
            .border_r_1()
            .border_color(p.border)
            .cursor_pointer()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let Some(this) = editors.upgrade() else {
                            return;
                        };
                        let Some(state) = state.upgrade() else {
                            return;
                        };
                        paint_column(&this, &state, &paint_path, bounds, &font, heat, window, cx);
                    },
                )
                .size_full(),
            )
            .on_mouse_move(move |ev, _, cx| {
                w1.update(cx, |this, cx| {
                    this.blame_hover(&p1, &v1, Some(ev.position), cx)
                })
                .ok();
            })
            .on_hover(move |on, _, cx| {
                if !on {
                    w2.update(cx, |this, cx| this.blame_hover(&p2, &v2, None, cx))
                        .ok();
                }
            })
            .on_mouse_down(MouseButton::Left, move |ev, _, cx| {
                cx.stop_propagation();
                w3.update(cx, |this, cx| this.blame_click(&p3, &v3, ev.position, cx))
                    .ok();
            })
            .on_scroll({
                let state = view.downgrade();
                move |ev: &ScrollEvent, window, cx| {
                    let Some(state) = state.upgrade() else { return };
                    let lh = state.read(cx).line_height().unwrap_or(px(LINE_FALLBACK));
                    let dy = ev.delta.pixel_delta(lh).y;
                    state.update(cx, |s, cx| s.scroll_by_y_f64(f64::from(f32::from(dy)), cx));
                    window.refresh();
                }
            });
        let card = self.blame_card(tab, view.entity_id(), cx);
        Some(
            // Insets: without them an absolute box sits where the flow would put it (under
            // the editor).
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .child(column)
                .children(card)
                .into_any_element(),
        )
    }

    fn blame_row_at(view: &Entity<EditorState>, y: Pixels, cx: &App) -> Option<usize> {
        let s = view.read(cx);
        s.visible_row_range()?.find(|&r| {
            s.row_bounds(r)
                .is_some_and(|b| y >= b.top() && y < b.bottom())
        })
    }

    fn blame_hover(
        &mut self,
        path: &Path,
        view: &Entity<EditorState>,
        at: Option<Point<Pixels>>,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.path == path) else {
            return;
        };
        let id = view.entity_id();
        let next = at.and_then(|pos| {
            let row = Self::blame_row_at(view, pos.y, cx)?;
            let b = view.read(cx).row_bounds(row)?;
            Some((id, row, point(b.left(), b.bottom())))
        });
        let Some(blame) = self.tabs[ix].blame.as_mut() else {
            return;
        };
        // Leaving one view's column must not clear a hover in another view's.
        if next.is_none() && blame.hover.is_some_and(|h| h.0 != id) {
            return;
        }
        if blame.hover.map(|h| (h.0, h.1)) != next.map(|h| (h.0, h.1)) {
            blame.hover = next;
            cx.notify();
        }
    }

    fn blame_click(
        &mut self,
        path: &Path,
        view: &Entity<EditorState>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return;
        };
        let Some(row) = Self::blame_row_at(view, at.y, cx) else {
            return;
        };
        let Some(b) = tab.blame.as_ref() else { return };
        match b.commit_at(row) {
            Some((_, c)) if !c.is_uncommitted() => {
                cx.emit(EditorsEvent::BlameCommit(path.to_path_buf(), c.id.clone()))
            }
            _ => cx.emit(EditorsEvent::Notice(
                "This line is not committed yet".into(),
            )),
        }
    }

    fn blame_card(&self, tab: &Tab, view: EntityId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let b = tab.blame.as_ref()?;
        let (_, row, at) = b.hover.filter(|h| h.0 == view)?;
        let label = match b.label_at(row)? {
            u32::MAX => SharedString::new_static(
                "Not committed yet: edited since the blame (it updates on save).",
            ),
            c => b.labels.get(c as usize)?.tip.clone(),
        };
        let p = *design::colors(cx);
        // Under the row, from the column's text.
        let at = point(at.x - px(BLAME_W) + px(TEXT_X), at.y);
        let card = div()
            .w(px(CARD_W))
            .p(space::S2)
            .rounded(radius::MD)
            .bg(p.raised)
            .border_1()
            .border_color(p.border)
            .shadow_md()
            .text_small()
            .text_color(p.text)
            .whitespace_normal()
            .child(label);
        Some(deferred(anchored().position(at).snap_to_window().child(card)).into_any_element())
    }
}

/// One row of the column to paint.
struct PaintRow {
    top: Pixels,
    height: Pixels,
    bar: Hsla,
    text: Option<SharedString>,
    hovered: bool,
    /// The first row of a run (not the top one): a hairline above it.
    run_start: bool,
}

#[allow(clippy::too_many_arguments)]
fn paint_column(
    this: &Entity<Editors>,
    state: &Entity<EditorState>,
    path: &Path,
    bounds: Bounds<Pixels>,
    font: &Font,
    heat: [Hsla; 5],
    window: &mut Window,
    cx: &mut App,
) {
    if crate::perf_edit::active() {
        crate::perf_edit::blame_painted(state.entity_id());
    }
    let p = *design::colors(cx);
    // What to paint, read while nothing is borrowed mutably.
    let (rows, lh) = {
        let s = state.read(cx);
        let (Some(range), Some(lh)) = (s.visible_row_range(), s.line_height()) else {
            return;
        };
        let ed = this.read(cx);
        let Some(b) = ed
            .tabs
            .iter()
            .find(|t| t.path == path)
            .and_then(|t| t.blame.as_ref())
        else {
            return;
        };
        let hover = b.hover.filter(|h| h.0 == state.entity_id()).map(|h| h.1);
        let mut out: Vec<PaintRow> = Vec::with_capacity(range.len());
        let mut prev: Option<u32> = None;
        for row in range {
            let (Some(rb), Some(c)) = (s.row_bounds(row), b.label_at(row)) else {
                prev = None;
                continue;
            };
            let first = prev != Some(c);
            let run_start = first && !out.is_empty();
            prev = Some(c);
            let (bar, text) = if c == u32::MAX {
                (
                    p.warning,
                    first.then(|| SharedString::new_static("Not Committed Yet")),
                )
            } else {
                let Some(l) = b.labels.get(c as usize) else {
                    continue;
                };
                (
                    if l.uncommitted {
                        p.warning
                    } else {
                        // Recent is warm (the ramp's top), old is cool, as in GitLens's heatmap.
                        heat[heat.len() - 1 - (l.age as usize).min(heat.len() - 1)]
                    },
                    first.then(|| l.left.clone()),
                )
            };
            out.push(PaintRow {
                top: rb.top(),
                height: rb.size.height,
                bar,
                text,
                hovered: hover == Some(row),
                run_start,
            });
        }
        (out, lh)
    };
    let font_size = window.rem_size() * 0.75;
    let text_w = bounds.size.width - px(BAR_W + TEXT_X * 2.);
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        for r in &rows {
            if r.hovered {
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left(), r.top),
                        size(bounds.size.width, r.height),
                    ),
                    p.hover,
                ));
            }
            window.paint_quad(fill(
                Bounds::new(point(bounds.left(), r.top), size(px(BAR_W), r.height)),
                r.bar,
            ));
            if r.run_start {
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + px(BAR_W), r.top),
                        size(bounds.size.width, px(HAIRLINE)),
                    ),
                    p.border,
                ));
            }
            if let Some(text) = &r.text {
                let line = shape(window, text.clone(), font, p.text_muted, font_size, text_w);
                let _ = line.paint(
                    point(bounds.left() + px(BAR_W + TEXT_X), r.top),
                    lh,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
        }
    });
}

/// `text` shaped to fit `max` (cut with an ellipsis).
fn shape(
    window: &mut Window,
    text: SharedString,
    font: &Font,
    color: Hsla,
    size: Pixels,
    max: Pixels,
) -> ShapedLine {
    let run = |len| TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let ts = window.text_system();
    let line = ts.shape_line(text.clone(), size, &[run(text.len())], None);
    if line.width() <= max {
        return line;
    }
    let ell = ts.shape_line("…".into(), size, &[run("…".len())], None);
    let room = (max - ell.width()).max(Pixels::ZERO);
    let mut cut = line.closest_index_for_x(room).min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut s = String::with_capacity(cut + 3);
    s.push_str(&text[..cut]);
    s.push('…');
    let len = s.len();
    ts.shape_line(s.into(), size, &[run(len)], None)
}
