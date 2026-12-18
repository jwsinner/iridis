//! Problems (spec LS-03): Expert's diagnostics, the only source (Mix run output stays in
//! its run pane). [`Store`] keeps the current set per file; [`ProblemsPanel`] lists them,
//! file by file, with severity, position and freshness, and opens a clicked one.
//!
//! Freshness: Expert's sets carry no document version, so a set is "current" until the
//! document is edited, then "edited since": diagnostics an edit touched are dropped at once
//! and the rest follow the text (ADR 0242). A new set from Expert replaces the file's.

use crate::design::TypeScale as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_lsp::{Severity, TextPos};

/// One diagnostic as the Problems list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Severity.
    pub severity: Severity,
    /// The message (all lines).
    pub message: SharedString,
    /// Who reported it (`Elixir`, `Credo`, …).
    pub source: Option<SharedString>,
    /// Start (line, UTF-8 byte column).
    pub start: TextPos,
}

/// The problems of one file.
#[derive(Clone, Debug)]
pub struct FileProblems {
    /// The file.
    pub path: PathBuf,
    /// Shown as.
    pub display: SharedString,
    /// Sorted by position.
    pub items: Vec<Problem>,
    /// When Expert sent the set.
    pub received: Instant,
    /// The document was edited after the set arrived.
    pub edited: bool,
}

/// Every file's current set, sorted by path.
#[derive(Default)]
pub struct Store {
    files: Vec<FileProblems>,
    revision: u64,
}

/// Error / warning / other counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Errors.
    pub errors: usize,
    /// Warnings.
    pub warnings: usize,
    /// Information and hints.
    pub other: usize,
}

impl Store {
    /// Replaces `path`'s set (an empty one removes the file).
    pub fn set(&mut self, mut f: FileProblems) {
        f.items.sort_by_key(|p| (p.start, p.severity));
        let at = self.files.binary_search_by(|x| x.path.cmp(&f.path));
        match (at, f.items.is_empty()) {
            (Ok(i), true) => {
                self.files.remove(i);
            }
            (Ok(i), false) => self.files[i] = f,
            (Err(_), true) => return,
            (Err(i), false) => self.files.insert(i, f),
        }
        self.revision += 1;
    }

    /// The set of `path`, if any.
    pub fn get_mut(&mut self, path: &Path) -> Option<&mut FileProblems> {
        let i = self
            .files
            .binary_search_by(|x| x.path.as_path().cmp(path))
            .ok()?;
        self.revision += 1;
        Some(&mut self.files[i])
    }

    /// Drops everything (session ended).
    pub fn clear(&mut self) {
        if !self.files.is_empty() {
            self.files.clear();
            self.revision += 1;
        }
    }

    /// Changes whenever the store does.
    #[cfg(test)]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// All files.
    pub fn files(&self) -> &[FileProblems] {
        &self.files
    }

    /// Totals.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for p in self.files.iter().flat_map(|f| &f.items) {
            match p.severity {
                Severity::Error => c.errors += 1,
                Severity::Warning => c.warnings += 1,
                _ => c.other += 1,
            }
        }
        c
    }
}

/// Events for the workspace.
pub enum ProblemsEvent {
    /// Open this file at this position.
    Open(PathBuf, TextPos),
}

/// One row of the list: a file header or a problem.
#[derive(Clone)]
enum Row {
    File {
        display: SharedString,
        count: usize,
        freshness: SharedString,
    },
    Item {
        path: PathBuf,
        problem: Problem,
    },
}

/// The PROBLEMS panel.
pub struct ProblemsPanel {
    rows: Rc<[Row]>,
    counts: Counts,
    focus: FocusHandle,
    /// Expert is not running: why (shown when the list is empty).
    unavailable: Option<SharedString>,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

impl ProblemsPanel {
    /// Empty.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            rows: Rc::from(Vec::new()),
            counts: Counts::default(),
            focus: cx.focus_handle(),
            unavailable: None,
        }
    }

    /// Rebuilds the rows from `store` (the caller notifies).
    pub fn set(&mut self, store: &Store) {
        let mut rows = Vec::new();
        for f in store.files() {
            let age = f.received.elapsed().as_secs();
            let freshness: SharedString = if f.edited {
                "edited since Expert checked it".into()
            } else if age < 60 {
                "current".into()
            } else {
                format!("current, from {} min ago", age / 60).into()
            };
            rows.push(Row::File {
                display: f.display.clone(),
                count: f.items.len(),
                freshness,
            });
            rows.extend(f.items.iter().map(|p| Row::Item {
                path: f.path.clone(),
                problem: p.clone(),
            }));
        }
        self.rows = Rc::from(rows);
        self.counts = store.counts();
    }

    /// Why nothing can be listed (Expert off), or `None`.
    pub fn set_unavailable(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        if self.unavailable != why {
            self.unavailable = why;
            cx.notify();
        }
    }

    /// Totals for the status bar and the tab title.
    pub fn counts(&self) -> Counts {
        self.counts
    }
}

fn severity_icon(s: Severity, cx: &App) -> Icon {
    let t = cx.theme();
    match s {
        Severity::Error => Icon::new(IconName::CircleX).text_color(t.danger),
        Severity::Warning => Icon::new(IconName::TriangleAlert).text_color(t.warning),
        Severity::Information => Icon::new(IconName::Info).text_color(t.info),
        Severity::Hint => Icon::new(IconName::Info).text_color(t.muted_foreground),
    }
    .xsmall()
}

/// The severity's word (text label next to the icon: UX-03).
pub fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information => "info",
        Severity::Hint => "hint",
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let rows = self.rows.clone();
        if rows.is_empty() {
            let msg = self
                .unavailable
                .clone()
                .unwrap_or_else(|| "No problems reported by Expert.".into());
            return div()
                .track_focus(&self.focus)
                .size_full()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child(msg)
                .into_any_element();
        }
        let n = rows.len();
        div()
            .track_focus(&self.focus)
            .size_full()
            .child(
                uniform_list(
                    "problems-list",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|ix| render_row(ix, &rows[ix], cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .size_full(),
            )
            .border_t_1()
            .border_color(border)
            .into_any_element()
    }
}

fn render_row(ix: usize, row: &Row, cx: &mut Context<ProblemsPanel>) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    match row {
        Row::File {
            display,
            count,
            freshness,
        } => div()
            .id(("problem-file", ix))
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_ui()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(display.clone()),
            )
            .child(div().text_color(muted).child(format!("{count}")))
            .child(
                div()
                    .text_small()
                    .text_color(muted)
                    .child(freshness.clone()),
            )
            .into_any_element(),
        Row::Item { path, problem } => {
            let first_line = problem
                .message
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            let (path, at) = (path.clone(), problem.start);
            div()
                .id(("problem", ix))
                .h(px(24.))
                .pl_6()
                .pr_2()
                .flex()
                .items_center()
                .gap_2()
                .text_ui()
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .child(severity_icon(problem.severity, cx))
                .child(
                    div()
                        .text_small()
                        .text_color(muted)
                        .w(px(52.))
                        .child(severity_word(problem.severity)),
                )
                .child(div().flex_1().min_w_0().truncate().child(first_line))
                .when_some(problem.source.clone(), |d, s| {
                    d.child(div().text_small().text_color(muted).child(s))
                })
                .child(div().text_small().text_color(muted).child(format!(
                    "[{}:{}]",
                    at.line + 1,
                    at.col + 1
                )))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ProblemsEvent::Open(path.clone(), at));
                }))
                .into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Instant;

    use ide_lsp::{Severity, TextPos};

    use super::{Counts, FileProblems, Problem, Store};

    fn fp(path: &str, n: usize, sev: Severity) -> FileProblems {
        FileProblems {
            path: PathBuf::from(path),
            display: path.into(),
            items: (0..n)
                .map(|i| Problem {
                    severity: sev,
                    message: "m".into(),
                    source: None,
                    start: TextPos::new(n as u32 - i as u32, 0),
                })
                .collect(),
            received: Instant::now(),
            edited: false,
        }
    }

    #[test]
    fn sets_replace_per_file_and_empty_removes() {
        let mut s = Store::default();
        s.set(fp("/p/b.ex", 2, Severity::Error));
        s.set(fp("/p/a.ex", 1, Severity::Warning));
        assert_eq!(s.files()[0].path, PathBuf::from("/p/a.ex"));
        assert_eq!(s.files()[1].items[0].start.line, 1, "sorted by position");
        assert_eq!(
            s.counts(),
            Counts {
                errors: 2,
                warnings: 1,
                other: 0
            }
        );
        s.set(fp("/p/b.ex", 0, Severity::Error));
        assert_eq!(s.files().len(), 1);
        let r = s.revision();
        s.set(fp("/p/c.ex", 0, Severity::Error));
        assert_eq!(
            s.revision(),
            r,
            "an empty set for a clean file changes nothing"
        );
    }
}
