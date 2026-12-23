//! The REFERENCES panel (C-04): Find References' results (Shift+F12), grouped by file, with
//! each reference's line read from disk off the UI thread.

use crate::design::TypeScale as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::*;
use ide_lsp::{Location, TextPos};

/// Events for the workspace.
pub enum ReferencesEvent {
    /// Open this file at this position.
    Open(PathBuf, TextPos),
}

#[derive(Clone)]
enum Row {
    File(SharedString, usize),
    Item {
        path: PathBuf,
        at: TextPos,
        line: SharedString,
    },
}

/// See the module docs.
pub struct ReferencesPanel {
    title: SharedString,
    rows: Rc<[Row]>,
    count: usize,
    task: Option<Task<()>>,
}

impl EventEmitter<ReferencesEvent> for ReferencesPanel {}

impl ReferencesPanel {
    /// Empty.
    pub fn new() -> Self {
        Self {
            title: SharedString::new_static(""),
            rows: Rc::from(Vec::new()),
            count: 0,
            task: None,
        }
    }

    /// Number of references shown.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Shows the references to `symbol`; `display` turns a path into the shown text.
    pub fn set(
        &mut self,
        symbol: SharedString,
        locs: &[Location],
        display: impl Fn(&Path) -> SharedString,
        cx: &mut Context<Self>,
    ) {
        self.title = symbol;
        self.count = locs.len();
        let mut locs: Vec<Location> = locs.to_vec();
        locs.sort_by(|a, b| (&a.path, a.range.start).cmp(&(&b.path, b.range.start)));
        let names: Vec<SharedString> = locs.iter().map(|l| display(&l.path)).collect();
        self.task = Some(cx.spawn(async move |this, cx| {
            let rows = cx
                .background_executor()
                .spawn(async move { build_rows(&locs, &names) })
                .await;
            this.update(cx, |this, cx| {
                this.rows = Rc::from(rows);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

fn build_rows(locs: &[Location], names: &[SharedString]) -> Vec<Row> {
    let mut rows = Vec::with_capacity(locs.len() + 8);
    let mut i = 0;
    while i < locs.len() {
        let path = &locs[i].path;
        let n = locs[i..].iter().take_while(|l| l.path == *path).count();
        rows.push(Row::File(names[i].clone(), n));
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        for l in &locs[i..i + n] {
            let line = lines
                .get(l.range.start.line as usize)
                .map(|s| s.trim())
                .unwrap_or_default();
            rows.push(Row::Item {
                path: path.clone(),
                at: l.range.start,
                line: line.chars().take(200).collect::<String>().into(),
            });
        }
        i += n;
    }
    rows
}

impl Render for ReferencesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        if self.count == 0 {
            // Centred, with the key that fills it (ADR 1043).
            let keys = crate::actions::shortcut_label("Shift+F12");
            let (title, body) = if self.title.is_empty() {
                (
                    "No References Yet".to_owned(),
                    format!("Find References ({keys}) on a symbol lists its uses here."),
                )
            } else {
                (
                    "No References Found".to_owned(),
                    format!(
                        "Nothing in the project uses {}. Find References ({keys}) on another \
                         symbol to look again.",
                        self.title
                    ),
                )
            };
            return crate::design::ui::dock_empty_state(
                gpui_kit::assets::IconName::Search,
                title,
                body,
                None,
                cx,
            )
            .into_any_element();
        }
        let rows = self.rows.clone();
        let n = rows.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(24.))
                    .px_2()
                    .flex()
                    .items_center()
                    .text_ui()
                    .text_color(muted)
                    .child(format!("{} references to {}", self.count, self.title)),
            )
            .child(
                uniform_list(
                    "references-list",
                    n,
                    cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|ix| render_row(ix, &rows[ix], cx))
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1(),
            )
            .into_any_element()
    }
}

fn render_row(ix: usize, row: &Row, cx: &mut Context<ReferencesPanel>) -> AnyElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    match row {
        Row::File(name, n) => div()
            .id(("ref-file", ix))
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_ui()
            .child(Icon::new(IconName::File).xsmall().text_color(muted))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(name.clone()))
            .child(div().text_color(muted).child(format!("{n}")))
            .into_any_element(),
        Row::Item { path, at, line } => {
            let (path, at) = (path.clone(), *at);
            div()
                .id(("ref", ix))
                .h(px(24.))
                .pl_6()
                .pr_2()
                .flex()
                .items_center()
                .gap_2()
                .text_ui()
                .cursor_pointer()
                .hover(|s| s.bg(hover))
                .child(
                    div()
                        .text_small()
                        .text_color(muted)
                        .w(px(64.))
                        .child(format!("{}:{}", at.line + 1, at.col + 1)),
                )
                .child(div().flex_1().min_w_0().truncate().child(line.clone()))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ReferencesEvent::Open(path.clone(), at));
                }))
                .into_any_element()
        }
    }
}
