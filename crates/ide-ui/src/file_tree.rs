//! Files navigator: a virtualized tree over `ide_fs::ProjectTree` snapshots (B-03).
//!
//! State is keyed by `EntryId` (expansion, selection, pending loads, cached names), so it
//! survives every new snapshot the folder's workspace publishes. Rows are a `Vec<u32>` of
//! visible entry indices (plus "Loading…" placeholders), recomputed when a folder is
//! expanded or collapsed or a snapshot arrives (collapsed subtrees are skipped in O(1) via
//! `Entry::subtree_end`). Rendering goes through `uniform_list`, so only on-screen rows are
//! built; names are cached per `EntryId` the first time a row shows, so a frame clones
//! refcounts rather than allocating strings.
//!
//! Git states (C-09) color names and add a letter (folders: a dot); the right-click menu
//! has the file commands (B-06).
//!
//! Ignored entries and `deps/` / `_build/` are dimmed; those directories are listed without
//! their contents (`UNLOADED`) until expanded, which asks the workspace to load them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_fs::{EntryFlags, EntryId, ProjectTree};

/// Emitted when the user opens a file from the tree.
pub enum FileTreeEvent {
    /// Open this file.
    Open(PathBuf),
    /// An unloaded directory was expanded: load it (`FsWorkspace::load_subtree`).
    Load(EntryId),
    /// A context-menu command on the (now selected) entry at this path.
    Menu(MenuCommand, PathBuf),
}

/// The Files context menu's commands (B-06; ADR 0325).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    /// New File… (in the entry's folder).
    NewFile,
    /// New Folder…
    NewFolder,
    /// Rename…
    Rename,
    /// Delete…
    Delete,
    /// Show it in the system file manager.
    RevealInFileManager,
    /// Copy the absolute path.
    CopyPath,
    /// Copy the project-relative path.
    CopyRelativePath,
    /// Open the git diff of the file.
    OpenChanges,
}

/// A row that stands for "the contents of entry `ix` are loading".
const LOADING: u32 = 1 << 31;

/// The Files navigator.
pub struct FileTree {
    tree: Option<Arc<ProjectTree>>,
    names: HashMap<EntryId, SharedString>,
    expanded: HashSet<EntryId>,
    loading: HashSet<EntryId>,
    rows: Vec<u32>,
    selected: Option<EntryId>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// Git states of the current snapshot (C-09), built off the UI thread; a row looks its
    /// entry up (O(1), or O(depth) under an untracked folder).
    git: Option<Arc<crate::git_ui::Badges>>,
}

const DIMMED: EntryFlags =
    EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0);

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
        KeyBinding::new("f2", crate::actions::RenameEntry, ctx),
        KeyBinding::new("delete", crate::actions::DeleteEntry, ctx),
    ]);
}

impl FileTree {
    /// An empty tree.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tree: None,
            names: HashMap::new(),
            expanded: HashSet::new(),
            loading: HashSet::new(),
            rows: Vec::new(),
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            git: None,
        }
    }

    /// Git badges (`None`: no repository). Swapped, never copied.
    pub fn set_git(&mut self, badges: Option<Arc<crate::git_ui::Badges>>, cx: &mut Context<Self>) {
        // A clean tree: rows skip the lookup.
        let badges = badges.filter(|b| !b.is_empty());
        let same = match (&self.git, &badges) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.git = badges;
            cx.notify();
        }
    }

    /// Focus handle (for keyboard navigation).
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Show `tree`: a new snapshot of the same folder keeps expansion and selection (by
    /// `EntryId`); a new folder starts with its top-level `lib` and `test` expanded.
    pub fn set_tree(&mut self, tree: Arc<ProjectTree>, cx: &mut Context<Self>) {
        let same_root = self.tree.as_ref().is_some_and(|t| t.root() == tree.root());
        if !same_root {
            self.names.clear();
            self.expanded.clear();
            self.loading.clear();
            self.selected = None;
            for (i, e) in tree.entries().iter().enumerate() {
                if e.depth == 0 && e.is_dir && matches!(tree.name(i as u32), "lib" | "test") {
                    self.expanded.insert(e.id);
                }
            }
        } else {
            // Loads that finished (or whose directory went away).
            self.loading.retain(|id| {
                tree.index_of(*id).is_some_and(|ix| {
                    tree.entries()[ix as usize]
                        .flags
                        .contains(EntryFlags::UNLOADED)
                })
            });
            if self.selected.is_some_and(|id| tree.index_of(id).is_none()) {
                self.selected = None;
            }
        }
        self.tree = Some(tree);
        self.rebuild_rows();
        cx.notify();
    }

    /// The selected entry's path, and whether it is a directory.
    pub fn selected_path(&self) -> Option<(PathBuf, bool)> {
        let tree = self.tree.as_ref()?;
        let ix = tree.index_of(self.selected?)?;
        Some((tree.path(ix), tree.entries()[ix as usize].is_dir))
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(tree) = &self.tree else { return };
        let entries = tree.entries();
        let mut ix = 0u32;
        while (ix as usize) < entries.len() {
            self.rows.push(ix);
            let e = &entries[ix as usize];
            let open = e.is_dir && self.expanded.contains(&e.id);
            if open && self.loading.contains(&e.id) {
                self.rows.push(ix | LOADING);
            }
            ix = if e.is_dir && !open {
                e.subtree_end
            } else {
                ix + 1
            };
        }
    }

    fn toggle(&mut self, entry: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        let e = tree.entries()[entry as usize];
        if !self.expanded.remove(&e.id) {
            self.expanded.insert(e.id);
            if e.flags.contains(EntryFlags::UNLOADED) && self.loading.insert(e.id) {
                cx.emit(FileTreeEvent::Load(e.id));
            }
        }
        self.rebuild_rows();
        cx.notify();
    }

    fn is_expanded(&self, entry: u32) -> bool {
        self.tree.as_ref().is_some_and(|t| {
            let e = &t.entries()[entry as usize];
            e.is_dir && self.expanded.contains(&e.id)
        })
    }

    fn activate(&mut self, entry: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        let e = tree.entries()[entry as usize];
        self.selected = Some(e.id);
        if e.is_dir {
            self.toggle(entry, cx);
        } else {
            let path = tree.path(entry);
            cx.emit(FileTreeEvent::Open(path));
            cx.notify();
        }
    }

    /// Select and scroll to the entry for `path`, expanding its ancestors.
    pub fn reveal(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(tree) = self.tree.clone() else {
            return;
        };
        let Some(entry) = tree.find(path) else { return };
        let mut p = tree.entries()[entry as usize].parent;
        while p != ide_fs::NO_PARENT {
            self.expanded.insert(tree.entries()[p as usize].id);
            p = tree.entries()[p as usize].parent;
        }
        self.rebuild_rows();
        self.selected = Some(tree.entries()[entry as usize].id);
        if let Some(row) = self.selected_row() {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// The selected entry's index in the current tree.
    fn selected_ix(&self) -> Option<u32> {
        self.tree.as_ref()?.index_of(self.selected?)
    }

    fn selected_row(&self) -> Option<usize> {
        let ix = self.selected_ix()?;
        self.rows
            .binary_search_by(|r| (r & !LOADING).cmp(&ix).then((r & LOADING).cmp(&0)))
            .ok()
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        if self.rows.is_empty() {
            return;
        }
        let mut row = match self.selected_row() {
            Some(r) => (r as isize + delta).clamp(0, self.rows.len() as isize - 1) as usize,
            None => 0,
        };
        if self.rows[row] & LOADING != 0 {
            // Skip the placeholder in the direction of travel.
            row = if delta > 0 && row + 1 < self.rows.len() {
                row + 1
            } else {
                row.saturating_sub(1)
            };
        }
        let ix = self.rows[row] & !LOADING;
        self.selected = Some(tree.entries()[ix as usize].id);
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
        let (Some(tree), Some(sel)) = (self.tree.clone(), self.selected_ix()) else {
            return;
        };
        let e = tree.entries()[sel as usize];
        if self.is_expanded(sel) {
            self.toggle(sel, cx);
        } else if e.parent != ide_fs::NO_PARENT {
            self.selected = Some(tree.entries()[e.parent as usize].id);
            if let Some(r) = self.selected_row() {
                self.scroll.scroll_to_item(r, ScrollStrategy::Nearest);
            }
            cx.notify();
        }
    }

    fn on_right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(tree), Some(sel)) = (self.tree.clone(), self.selected_ix()) else {
            return;
        };
        let e = tree.entries()[sel as usize];
        if e.is_dir && !self.is_expanded(sel) {
            self.toggle(sel, cx);
        } else if e.is_dir {
            self.move_selection(1, cx);
        }
    }

    fn on_open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected_ix() {
            self.activate(sel, cx);
        }
    }

    fn render_rows(
        &mut self,
        range: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(tree) = self.tree.clone() else {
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
        let ring = theme.ring;
        let git = self.git.clone();
        let weak = cx.entity().downgrade();
        let entries = tree.entries();
        let mut out = Vec::with_capacity(range.len());
        for row in range {
            let Some(&raw) = self.rows.get(row) else {
                break;
            };
            if raw & LOADING != 0 {
                let e = entries[(raw & !LOADING) as usize];
                out.push(
                    div()
                        .id(("ft-loading", row))
                        .h(px(ROW_H))
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(6. + (e.depth + 1) as f32 * INDENT + 14.))
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child("Loading…")
                        .into_any_element(),
                );
                continue;
            }
            let ix = raw;
            let e = entries[ix as usize];
            let open = e.is_dir && self.expanded.contains(&e.id);
            let dimmed = e.flags.intersects(DIMMED);
            let badge = if e.flags.contains(EntryFlags::DEPENDENCY) && e.depth == 0 {
                "deps"
            } else if e.flags.contains(EntryFlags::BUILD) && e.depth == 0 {
                "build"
            } else {
                ""
            };
            let link = e.flags.contains(EntryFlags::SYMLINK);
            let state = git.as_ref().and_then(|g| g.state(&tree, ix));
            let git_badge = state.map(|st| crate::git_ui::badge(st, cx));
            let name = self
                .names
                .entry(e.id)
                .or_insert_with(|| SharedString::from(tree.name(ix).to_owned()))
                .clone();
            out.push({
                let selected = self.selected == Some(e.id);
                let icon = if e.is_dir {
                    if open {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    }
                } else {
                    IconName::File
                };
                let chevron = if e.is_dir {
                    Some(if open {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    })
                } else {
                    None
                };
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
                    .text_color(match git_badge {
                        Some((_, c)) if !dimmed => c,
                        _ if dimmed => muted,
                        _ => fg,
                    })
                    .when(selected, |d| d.bg(sel_bg))
                    .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                    .when(selected && focused, |d| d.border_l_2().border_color(ring))
                    .child(
                        div()
                            .w(px(14.))
                            .flex_none()
                            .children(chevron.map(|c| Icon::new(c).xsmall().text_color(muted))),
                    )
                    .child(Icon::new(icon).small().text_color(if e.is_dir && !dimmed {
                        folder_color
                    } else {
                        muted
                    }))
                    .child(div().truncate().child(name))
                    .when(link, |d| {
                        d.child(Icon::new(IconName::ExternalLink).xsmall().text_color(muted))
                    })
                    .when(!badge.is_empty(), |d| {
                        d.child(
                            div()
                                .ml_auto()
                                .px_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(muted)
                                .text_xs()
                                .text_color(muted)
                                .child(badge),
                        )
                    })
                    .when_some(git_badge, |d, (letter, color)| {
                        d.child(
                            div()
                                .when(badge.is_empty(), |d| d.ml_auto())
                                .flex_none()
                                .w(px(12.))
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color)
                                .child(if e.is_dir { "•" } else { letter }),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.focus(&this.focus.clone(), cx);
                        this.activate(ix, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            this.selected = Some(e.id);
                            cx.notify();
                        }),
                    )
                    .context_menu({
                        let (weak, path) = (weak.clone(), tree.path(ix));
                        let changed = state.is_some() && !e.is_dir;
                        move |menu, _, _| {
                            let item = |label: &'static str, cmd: MenuCommand| {
                                let (w, p) = (weak.clone(), path.clone());
                                PopupMenuItem::new(label).on_click(move |_, _, cx| {
                                    w.update(cx, |_, cx| {
                                        cx.emit(FileTreeEvent::Menu(cmd, p.clone()))
                                    })
                                    .ok();
                                })
                            };
                            let menu = menu
                                .item(item("New File…", MenuCommand::NewFile))
                                .item(item("New Folder…", MenuCommand::NewFolder))
                                .separator()
                                .item(item("Rename…", MenuCommand::Rename))
                                .item(item("Delete…", MenuCommand::Delete))
                                .separator()
                                .item(item(
                                    "Reveal in File Manager",
                                    MenuCommand::RevealInFileManager,
                                ))
                                .item(item("Copy Path", MenuCommand::CopyPath))
                                .item(item("Copy Relative Path", MenuCommand::CopyRelativePath));
                            if changed {
                                menu.separator()
                                    .item(item("Open Changes", MenuCommand::OpenChanges))
                            } else {
                                menu
                            }
                        }
                    })
                    .into_any_element()
            });
        }
        out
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
