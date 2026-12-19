//! A multi-file change as a preview: the list of changed files (include checkbox, kind,
//! name and folder, a conflict badge, lines added and removed) above one diff of them all.
//! Generate (C-17; ADR 0517) and Refactor (C-19; ADR 0543) both show their changes with
//! it; a refactoring's file move is one row, `old → new`, and one diff from the old path to
//! the new.
//!
//! [`build`] runs on a worker (it diffs every file); [`file_row`] draws a row.

use std::sync::Arc;

use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::DiffFile;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::generators::{ChangeKind, ChangeSet};

use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// One file of a change, before and after.
#[derive(Clone, Debug)]
pub struct PreviewFile {
    /// Project-relative path (after the change).
    pub rel: String,
    /// Moved here from this path.
    pub from: Option<String>,
    /// New, edited or removed (a move is `Modified`).
    pub kind: ChangeKind,
    /// The bytes before (none: new).
    pub before: Option<Arc<[u8]>>,
    /// The bytes after (none: removed).
    pub after: Option<Arc<[u8]>>,
}

impl PreviewFile {
    /// The files of a generator's change set.
    pub fn of_change_set(changes: &ChangeSet) -> Vec<PreviewFile> {
        changes
            .files
            .iter()
            .map(|f| PreviewFile {
                rel: f.rel.clone(),
                from: None,
                kind: f.kind,
                before: f.before.clone(),
                after: f.after.clone(),
            })
            .collect()
    }
}

/// A changed file as the list shows it.
#[derive(Clone, Debug)]
pub struct FileRow {
    /// Project-relative path.
    pub rel: String,
    /// Moved here from this path.
    pub from: Option<String>,
    /// New, edited or removed.
    pub kind: ChangeKind,
    /// Lines added and removed.
    pub added: u32,
    pub removed: u32,
    /// Not text.
    pub binary: bool,
    /// The diff's name for it (to scroll to).
    pub diff_path: Option<SharedString>,
}

/// The diff of a change, made off the UI thread.
pub struct Built {
    /// One `Diff` file per text change.
    pub files: Vec<DiffFile>,
    /// The list.
    pub rows: Vec<FileRow>,
}

/// Diffs every file (blocking: run it on a worker).
pub fn build(files: &[PreviewFile]) -> Built {
    let mut out = Vec::with_capacity(files.len());
    let mut rows = Vec::with_capacity(files.len());
    for f in files {
        let before = f.before.as_deref().unwrap_or_default();
        let after = f.after.as_deref().unwrap_or_default();
        let d = ide_git::FileDiff::compute(before, after, ide_git::DiffOptions::default());
        let old = match f.kind {
            ChangeKind::Created => "/dev/null".to_owned(),
            _ => format!("a/{}", f.from.as_deref().unwrap_or(&f.rel)),
        };
        let new = match f.kind {
            ChangeKind::Deleted => "/dev/null".to_owned(),
            _ => format!("b/{}", f.rel),
        };
        let c = crate::diff_view::Computed::from_diff(&d, &old, &new);
        let diff_path = c.files.first().map(|df| df.path().clone());
        out.extend(c.files);
        rows.push(FileRow {
            rel: f.rel.clone(),
            from: f.from.clone(),
            kind: f.kind,
            added: c.stats.0,
            removed: c.stats.1,
            binary: c.binary,
            diff_path,
        });
    }
    Built { files: out, rows }
}

/// The icon and tone of a change.
pub fn kind_icon(k: ChangeKind, moved: bool) -> (Lucide, Tone) {
    match k {
        _ if moved => (Lucide::FileSymlink, Tone::Warning),
        ChangeKind::Created => (Lucide::FilePlus, Tone::Success),
        ChangeKind::Modified => (Lucide::FilePen, Tone::Warning),
        ChangeKind::Deleted => (Lucide::FileMinus, Tone::Danger),
    }
}

/// How a row is drawn.
pub struct RowState {
    /// Ticked (written by Apply).
    pub included: bool,
    /// The checkbox can't change (applying, or applied).
    pub locked: bool,
    /// A conflict's one-word badge ("unsaved", "changed").
    pub badge: Option<&'static str>,
    /// A note beside the name ("unsaved: saved by Apply").
    pub note: Option<&'static str>,
}

/// One row of the list: `on_toggle` gets the checkbox's new value, `on_click` reveals the
/// file in the diff. `id` keys the row and its checkbox.
pub fn file_row<V: 'static>(
    id: (&'static str, &'static str),
    ix: usize,
    row: &FileRow,
    st: RowState,
    on_toggle: impl Fn(&mut V, bool, &mut Context<V>) + 'static,
    on_click: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let p = *design::colors(cx);
    let (ic, tone) = kind_icon(row.kind, row.from.is_some());
    let split = |rel: &str| match rel.rsplit_once('/') {
        Some((d, n)) => (format!("{d}/"), n.to_owned()),
        None => (String::new(), rel.to_owned()),
    };
    let (dir, name) = split(&row.rel);
    // A move: "old.ex → new.ex" (the folder is the new one's; the old one's when only the
    // name stays).
    let (name, dir) = match &row.from {
        Some(from) => {
            let (fdir, fname) = split(from);
            if fname == name {
                (name, format!("{fdir} → {dir}"))
            } else if fdir == dir {
                (format!("{fname} → {name}"), dir)
            } else {
                (format!("{fname} → {name}"), format!("{fdir} → {dir}"))
            }
        }
        None => (name, dir),
    };
    let included = st.included;
    div()
        .id((id.0, ix))
        .h(size::ROW)
        .flex()
        .items_center()
        .gap(space::S2)
        .px(space::S2)
        .rounded(radius::SM)
        .hover(move |s| s.bg(p.hover))
        .cursor_pointer()
        .child(
            Checkbox::new((id.1, ix))
                .small()
                .checked(included)
                .disabled(st.locked)
                .on_click(cx.listener(move |this, v: &bool, _, cx| on_toggle(this, *v, cx))),
        )
        .child(Icon::new(ic).size(icon::SM).text_color(tone.fg(cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_baseline()
                .gap(space::S1)
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .text_ui()
                        .when(!included, |d| d.text_color(p.text_muted).line_through())
                        .child(name),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_small()
                        .text_color(p.text_subtle)
                        .child(dir),
                ),
        )
        .children(st.note.map(|n| {
            div()
                .flex_none()
                .text_caption()
                .text_color(p.text_muted)
                .child(n)
        }))
        .children(st.badge.map(|b| ui::badge(b, Some(Tone::Danger), cx)))
        .child(
            div()
                .flex_none()
                .flex()
                .gap(space::S1)
                .text_caption()
                .when(row.binary, |d| d.text_color(p.text_muted).child("binary"))
                .when(!row.binary && row.added > 0, |d| {
                    d.child(div().text_color(p.success).child(format!("+{}", row.added)))
                })
                .when(!row.binary && row.removed > 0, |d| {
                    d.child(
                        div()
                            .text_color(p.danger)
                            .child(format!("−{}", row.removed)),
                    )
                }),
        )
        .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, PreviewFile, build};

    #[test]
    fn a_move_is_one_row_and_one_diff() {
        let files = [
            PreviewFile {
                rel: "lib/shop/teams.ex".into(),
                from: Some("lib/shop/organizations.ex".into()),
                kind: ChangeKind::Modified,
                before: Some(b"defmodule Shop.Organizations do\nend\n".to_vec().into()),
                after: Some(b"defmodule Shop.Teams do\nend\n".to_vec().into()),
            },
            PreviewFile {
                rel: "lib/a.ex".into(),
                from: None,
                kind: ChangeKind::Created,
                before: None,
                after: Some(b"one\ntwo\n".to_vec().into()),
            },
        ];
        let b = build(&files);
        assert_eq!(b.files.len(), 2);
        assert_eq!(b.rows[0].from.as_deref(), Some("lib/shop/organizations.ex"));
        assert_eq!((b.rows[0].added, b.rows[0].removed), (1, 1));
        assert_eq!((b.rows[1].added, b.rows[1].removed), (2, 0));
        assert!(b.rows.iter().all(|r| r.diff_path.is_some()));
    }
}
