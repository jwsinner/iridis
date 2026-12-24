//! Files navigator: a virtualized tree over `ide_fs::ProjectTree` snapshots (B-03).
//!
//! State is keyed by `EntryId` (expansion, selection, pending loads, cached names), so it
//! survives every new snapshot the folder's workspace publishes. Rows are a `Vec<u32>` of
//! visible entry indices (plus "Loading…" placeholders), recomputed when a folder is
//! expanded or collapsed or a snapshot arrives (`ProjectTree::visit`: collapsed subtrees are
//! skipped in O(1)). Rendering goes through `uniform_list`, so only on-screen rows are
//! built; names are cached per `EntryId` the first time a row shows, so a frame clones
//! refcounts rather than allocating strings.
//!
//! Git states (C-09) color names and add a letter (folders: a dot); the right-click menu
//! has the file commands (B-06).
//!
//! Ignored entries and `deps/` / `_build/` are dimmed; those directories are listed without
//! their contents (`UNLOADED`) until expanded, which asks the workspace to load them.

use crate::design::{TypeScale as _, radius};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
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
    /// A folder was expanded or collapsed (the session keeps them).
    Expanded,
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
    /// Move to Trash
    Delete,
    /// Delete Permanently…
    DeletePermanently,
    /// Show it in the system file manager.
    RevealInFileManager,
    /// Copy the absolute path.
    CopyPath,
    /// Copy the project-relative path.
    CopyRelativePath,
    /// Open the git diff of the file.
    OpenChanges,
    /// New ▸ LiveView Resource… (`mix phx.gen.live`, previewed; C-17).
    GenerateLiveView,
    /// New ▸ Migration… (`mix ecto.gen.migration`).
    GenerateMigration,
    /// New ▸ Other Generator… (the Generate view).
    Generate,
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
    /// Folders to expand from the session (project-relative), for the next folder's
    /// snapshots: those not there yet (under a folder still loading) are retried on later
    /// snapshots of the same folder.
    restore_expand: Vec<String>,
}

const DIMMED: EntryFlags =
    EntryFlags(EntryFlags::IGNORED.0 | EntryFlags::DEPENDENCY.0 | EntryFlags::BUILD.0);

impl EventEmitter<FileTreeEvent> for FileTree {}

const ROW_H: f32 = 24.;
const INDENT: f32 = 14.;
/// Left inset of a depth-0 row inside its selection shape.
const INSET: f32 = 4.;
/// The disclosure chevron's column.
const CHEVRON_W: f32 = 14.;
/// The git status letter's column.
const GIT_W: f32 = 12.;

actions!(file_tree, [Up, Down, Left, Right, Open]);

/// Key bindings for the tree (context `FileTree`).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys(bindings());
}

/// The tree's default bindings.
pub fn bindings() -> Vec<KeyBinding> {
    let ctx = Some("FileTree");
    let mut out = vec![
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("enter", Open, ctx),
        KeyBinding::new("f2", crate::actions::RenameEntry, ctx),
        KeyBinding::new("delete", crate::actions::DeleteEntry, ctx),
        KeyBinding::new("shift-delete", crate::actions::DeletePermanently, ctx),
        // Undo of a delete while the tree has focus, as in Finder and VS Code: the editor's
        // Ctrl/Cmd+Z is bound in its own context and never sees this one (ADR 1092).
        KeyBinding::new(
            if cfg!(target_os = "macos") {
                "cmd-z"
            } else {
                "ctrl-z"
            },
            crate::actions::UndoDelete,
            ctx,
        ),
    ];
    // Finder's Move to Trash and Delete Immediately; Mac keyboards have no forward-delete
    // key (ADR 0372).
    if cfg!(target_os = "macos") {
        out.push(KeyBinding::new(
            "cmd-backspace",
            crate::actions::DeleteEntry,
            ctx,
        ));
        out.push(KeyBinding::new(
            "cmd-alt-backspace",
            crate::actions::DeletePermanently,
            ctx,
        ));
    }
    out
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
            restore_expand: Vec::new(),
        }
    }

    /// Expand these folders (project-relative) of the folder `root` instead of `lib` and
    /// `test` (B-06 session restore): now if its tree is shown, else when it arrives.
    pub fn restore_expanded(&mut self, root: &Path, rels: Vec<String>, cx: &mut Context<Self>) {
        if rels.is_empty() {
            return;
        }
        self.restore_expand = rels;
        if let Some(tree) = self.tree.clone().filter(|t| t.root() == root) {
            self.expanded.clear();
            self.apply_restore(&tree, cx);
            self.rebuild_rows();
            cx.notify();
        }
    }

    /// The expanded folders, project-relative and sorted (for the session). O(expanded).
    pub fn expanded_rel(&self) -> Vec<String> {
        let Some(tree) = &self.tree else {
            return Vec::new();
        };
        let mut out: Vec<String> = self
            .expanded
            .iter()
            .filter_map(|id| tree.index_of(*id))
            .map(|ix| tree.rel_path(ix))
            .collect();
        out.sort_unstable();
        out
    }

    /// Expands what of `restore_expand` this snapshot has; loads unloaded folders.
    fn apply_restore(&mut self, tree: &ProjectTree, cx: &mut Context<Self>) {
        let mut rest = Vec::new();
        for rel in std::mem::take(&mut self.restore_expand) {
            match tree.find_rel(&rel).map(|ix| (ix, tree.entry(ix))) {
                Some((_, e)) if e.is_dir => {
                    self.expanded.insert(e.id);
                    if e.flags.contains(EntryFlags::UNLOADED) && self.loading.insert(e.id) {
                        cx.emit(FileTreeEvent::Load(e.id));
                    }
                }
                Some(_) => {}
                None => rest.push(rel),
            }
        }
        // Retry only those below a folder that is still loading.
        rest.retain(|rel| {
            let mut at = rel.as_str();
            while let Some(i) = at.rfind('/') {
                at = &at[..i];
                if let Some(ix) = tree.find_rel(at) {
                    return tree.entry(ix).flags.contains(EntryFlags::UNLOADED);
                }
            }
            false
        });
        self.restore_expand = rest;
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
            if self.restore_expand.is_empty() {
                for ix in tree.children(ide_fs::NO_PARENT) {
                    let e = tree.entry(ix);
                    if e.is_dir && matches!(tree.name(ix), "lib" | "test") {
                        self.expanded.insert(e.id);
                    }
                }
            } else {
                self.apply_restore(&tree, cx);
            }
        } else {
            if !self.restore_expand.is_empty() {
                self.apply_restore(&tree, cx);
            }
            // Loads that finished (or whose directory went away).
            self.loading.retain(|id| {
                tree.index_of(*id)
                    .is_some_and(|ix| tree.entry(ix).flags.contains(EntryFlags::UNLOADED))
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
        Some((tree.path(ix), tree.entry(ix).is_dir))
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let Some(tree) = &self.tree else { return };
        let (rows, expanded, loading) = (&mut self.rows, &self.expanded, &self.loading);
        tree.visit(|ix, e| {
            rows.push(ix);
            let open = e.is_dir && expanded.contains(&e.id);
            if open && loading.contains(&e.id) {
                rows.push(ix | LOADING);
            }
            open
        });
    }

    fn toggle(&mut self, entry: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        let e = tree.entry(entry);
        if !self.expanded.remove(&e.id) {
            self.expanded.insert(e.id);
            if e.flags.contains(EntryFlags::UNLOADED) && self.loading.insert(e.id) {
                cx.emit(FileTreeEvent::Load(e.id));
            }
        }
        cx.emit(FileTreeEvent::Expanded);
        self.rebuild_rows();
        cx.notify();
    }

    fn is_expanded(&self, entry: u32) -> bool {
        self.tree.as_ref().is_some_and(|t| {
            let e = t.entry(entry);
            e.is_dir && self.expanded.contains(&e.id)
        })
    }

    fn activate(&mut self, entry: u32, cx: &mut Context<Self>) {
        let Some(tree) = &self.tree else { return };
        let e = tree.entry(entry);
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
        let mut p = tree.parent(entry);
        while p != ide_fs::NO_PARENT {
            self.expanded.insert(tree.entry(p).id);
            p = tree.parent(p);
        }
        self.rebuild_rows();
        self.selected = Some(tree.entry(entry).id);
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
        self.selected = Some(tree.entry(ix).id);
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
        let parent = tree.parent(sel);
        if self.is_expanded(sel) {
            self.toggle(sel, cx);
        } else if parent != ide_fs::NO_PARENT {
            self.selected = Some(tree.entry(parent).id);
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
        let e = tree.entry(sel);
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
        let sel_inactive = crate::design::colors(cx).selected_inactive;
        // Visible focus (B-07): the selection is accent-tinted only while the tree has focus.
        let focused = self.focus.contains_focused(window, cx);
        let git = self.git.clone();
        let weak = cx.entity().downgrade();
        let mut out = Vec::with_capacity(range.len());
        for row in range {
            let Some(&raw) = self.rows.get(row) else {
                break;
            };
            if raw & LOADING != 0 {
                let e = tree.entry(raw & !LOADING);
                out.push(
                    div()
                        .id(("ft-loading", row))
                        .h(px(ROW_H))
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(px(INSET + 4. + (e.depth + 1) as f32 * INDENT + CHEVRON_W))
                        .text_ui()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child("Loading…")
                        .into_any_element(),
                );
                continue;
            }
            let ix = raw;
            let e = tree.entry(ix);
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
                    .px(crate::design::space::S1)
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .gap_1()
                            .pl(px(INSET + e.depth as f32 * INDENT))
                            .pr(crate::design::space::S1_5)
                            .text_ui()
                            .text_color(match git_badge {
                                Some((_, c)) if !dimmed => c,
                                _ if dimmed => muted,
                                _ => fg,
                            })
                            .rounded(radius::SM)
                            .when(selected, |d| {
                                d.bg(if focused { sel_bg } else { sel_inactive })
                            })
                            .when(!selected, |d| d.hover(|s| s.bg(hover_bg)))
                            .child(
                                div()
                                    .w(px(CHEVRON_W))
                                    .flex_none()
                                    .children(chevron.map(|c| {
                                        Icon::new(c).size(crate::design::icon::XS).text_color(muted)
                                    })),
                            )
                            .child(Icon::new(icon).size(crate::design::icon::SM).text_color(
                                if e.is_dir && !dimmed {
                                    folder_color
                                } else {
                                    muted
                                },
                            ))
                            .child(div().truncate().child(name))
                            .when(link, |d| {
                                d.child(
                                    Icon::new(IconName::ExternalLink).xsmall().text_color(muted),
                                )
                            })
                            .when(!badge.is_empty(), |d| {
                                d.child(crate::design::ui::badge(badge, None, cx).ml_auto())
                            })
                            .when_some(git_badge, |d, (letter, color)| {
                                d.child(
                                    div()
                                        .when(badge.is_empty(), |d| d.ml_auto())
                                        .flex_none()
                                        .w(px(GIT_W))
                                        .text_small()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color)
                                        .child(if e.is_dir { "•" } else { letter }),
                                )
                            }),
                    )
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
                        move |menu, window, cx| {
                            let item = |label: &'static str, cmd: MenuCommand| {
                                menu_item(weak.clone(), path.clone(), label, cmd)
                            };
                            // New ▸ files, folders, and generated code (C-17).
                            let sub = {
                                let (weak, path) = (weak.clone(), path.clone());
                                move |m: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
                                    let item = |label: &'static str, cmd: MenuCommand| {
                                        menu_item(weak.clone(), path.clone(), label, cmd)
                                    };
                                    m.item(item("File…", MenuCommand::NewFile))
                                        .item(item("Folder…", MenuCommand::NewFolder))
                                        .separator()
                                        .item(item(
                                            "LiveView Resource…",
                                            MenuCommand::GenerateLiveView,
                                        ))
                                        .item(item("Migration…", MenuCommand::GenerateMigration))
                                        .item(item("Other Generator…", MenuCommand::Generate))
                                }
                            };
                            let menu = menu
                                .submenu("New", window, cx, sub)
                                .separator()
                                .item(item("Rename…", MenuCommand::Rename))
                                .item(item("Move to Trash", MenuCommand::Delete))
                                .item(item("Delete Permanently…", MenuCommand::DeletePermanently))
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

/// A Files context menu item: emits `cmd` for `path`.
fn menu_item(
    weak: WeakEntity<FileTree>,
    path: PathBuf,
    label: &'static str,
    cmd: MenuCommand,
) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        weak.update(cx, |_, cx| cx.emit(FileTreeEvent::Menu(cmd, path.clone())))
            .ok();
    })
}

impl Render for FileTree {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let body = if self.tree.is_none() {
            div()
                .p_3()
                .text_ui()
                .text_color(muted)
                .child("Loading…")
                .into_any_element()
        } else if self.rows.is_empty() {
            div()
                .p_3()
                .text_ui()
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
            // Edit → Undo (macOS menu) with the tree focused undoes its last delete.
            .on_action(|_: &gpui_kit::component::input::Undo, window, cx| {
                window.dispatch_action(Box::new(crate::actions::UndoDelete), cx)
            })
            .size_full()
            .child(body)
    }
}
