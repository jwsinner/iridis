//! Files navigator: a virtualized tree over `ide_fs::ProjectTree`.
//!
//! Rows are a `Vec<u32>` of visible entry indices, recomputed only when a folder is expanded or
//! collapsed (collapsed subtrees are skipped in O(1) via `Entry::subtree_end`). Rendering goes
//! through `uniform_list`, so only on-screen rows are built; names are `SharedString`s made once
//! at load, so a frame clones refcounts rather than allocating strings.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_fs::ProjectTree;

/// Emitted when the user opens a file from the tree.
pub enum FileTreeEvent {
    /// Open this file.
    Open(PathBuf),
}

/// The Files navigator.
pub struct FileTree {
    tree: Option<Arc<ProjectTree>>,
    names: Vec<SharedString>,
    expanded: Vec<bool>,
    rows: Vec<u32>,
    selected: Option<u32>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

const ROW_H: f32 = 24.;
const INDENT: f32 = 14.;

actions!(file_tree, [Up, Down, Left, Right, Open]);

/// Key bindings for the tree (context `FileTree`).
pub fn bind_keys(cx: &mut App) {
    let ctx = Some("FileTree");
    cx.bind_keys([
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("enter", Open, ctx),
    ]);
}

impl FileTree {
    /// An empty tree.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tree: None,
            names: Vec::new(),
            expanded: Vec::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    /// Focus handle (for keyboard navigation).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Whether a project is loaded.
    pub fn is_loaded(&self) -> bool {
        self.tree.is_some()
    }

    /// Show `tree`. Top-level folders named `lib` and `test` start expanded.
    pub fn set_tree(&mut self, tree: Arc<ProjectTree>, cx: &mut Context<Self>) {
        self.names = (0..tree.len() as u32)
            .map(|i| SharedString::from(tree.name(i).to_owned()))
            .collect();
        self.expanded = vec![false; tree.len()];
        for (i, e) in tree.entries().iter().enumerate() {
            if e.depth == 0 && e.is_dir && matches!(tree.name(i as u32), "lib" | "test") {
                self.expanded[i] = true;
            }
        }
        self.tree = Some(tree);
        self.selected = None;
        self.rebuild_rows();
        cx.notify();
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(tree) = &self.tree else { return };
        let entries = tree.entries();
        let mut ix = 0u32;
        while (ix as usize) < entries.len() {
            self.rows.push(ix);
            let e = &entries[ix as usize];
            ix = if e.is_dir && !self.expanded[ix as usize] {
                e.subtree_end
            } else {
                ix + 1
            };
        }
    }

    fn toggle(&mut self, entry: u32, cx: &mut Context<Self>) {
        let i = entry as usize;
        self.expanded[i] = !self.expanded[i];
        self.rebuild_rows();
        cx.notify();
    }

    fn activate(&mut self, entry: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        self.selected = Some(entry);
        if tree.entries()[entry as usize].is_dir {
            self.toggle(entry, cx);
        } else {
            let path = tree.path(entry);
            cx.emit(FileTreeEvent::Open(path));
            cx.notify();
        }
    }

    /// Select and scroll to the entry for `path`, expanding its ancestors.
    pub fn reveal(&mut self, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let Some(entry) = tree.find(path) else { return };
        let mut p = tree.entries()[entry as usize].parent;
        while p != ide_fs::NO_PARENT {
            self.expanded[p as usize] = true;
            p = tree.entries()[p as usize].parent;
        }
        self.rebuild_rows();
        self.selected = Some(entry);
        if let Ok(row) = self.rows.binary_search(&entry) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn selected_row(&self) -> Option<usize> {
        self.selected.and_then(|s| self.rows.binary_search(&s).ok())
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        let row = match self.selected_row() {
            Some(r) => (r as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
            None => 0,
        };
        self.selected = Some(self.rows[row]);
        self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn on_up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(-1, cx);
    }

    fn on_down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_selection(1, cx);
    }

    fn on_left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(sel)) = (self.tree.clone(), self.selected) else {
            return;
        };
        let e = tree.entries()[sel as usize];
        if e.is_dir && self.expanded[sel as usize] {
            self.toggle(sel, cx);
        } else if e.parent != ide_fs::NO_PARENT {
            self.selected = Some(e.parent);
            if let Some(r) = self.selected_row() {
                self.scroll.scroll_to_item(r, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(sel)) = (self.tree.clone(), self.selected) else {
            return;
        };
        let e = tree.entries()[sel as usize];
        if e.is_dir && !self.expanded[sel as usize] {
            self.toggle(sel, cx);
        } else if e.is_dir {
            self.move_selection(1, cx);
        }
    }

    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected {
            self.activate(sel, cx);
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let theme = cx.theme();
        let (fg, muted, sel_bg, hover_bg, folder_color) = (
            theme.foreground,
            theme.muted_foreground,
            theme.list_active,
            theme.list_hover,
            theme.blue,
        );
        let focused = self.focus.contains_focused(window, cx);
        let entries = tree.entries();
        range
            .filter_map(|row| {
                let ix = *self.rows.get(row)?;
                let e = entries[ix as usize];
                let selected = self.selected == Some(ix);
                let icon = if e.is_dir {
                    if self.expanded[ix as usize] {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    }
                } else {
                    IconName::File
                };
                let chevron = if e.is_dir {
                    Some(if self.expanded[ix as usize] {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                } else {
                    None
                };
                let name = self.names[ix as usize].clone();
                Some(
                    div()
                        .id(("ft", ix as usize))
                        .h(px(ROW_H))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(6. + e.depth as f32 * INDENT))
                        .pr_2()
                        .text_sm()
                        .text_color(fg)
                        .when(selected, |d| d.bg(sel_bg))
                        .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                        .when(selected && focused, |d| {
                            d.border_l_2().border_color(theme.ring)
                        })
                        .child(
                            div()
                                .w(px(14.))
                                .flex_none()
                                .children(chevron.map(|c| Icon::new(c).xsmall().text_color(muted))),
                        )
                        .child(Icon::new(icon).small().text_color(if e.is_dir {
                            folder_color
                        } else {
                            muted
                        }))
                        .child(div().truncate().child(name))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus.clone(), cx);
                            this.activate(ix, cx);
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }
}

impl Render for FileTree {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let body = if self.tree.is_none() {
            div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child("Loading…")
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .p_3()
                .text_sm()
                .text_color(muted)
                .child("Empty folder")
                .into_any_element()
        } else {
            div()
                .relative()
                .size_full()
                .child(
                    uniform_list(
                        "file-tree-rows",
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
            .id("file-tree")
            .key_context("FileTree")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_left))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_open))
            .size_full()
            .child(body)
    }
}
