//! Git in the GUI (C-09, spec VC-01; ADRs 0220–0225, 0263, 0320, 0321): what one status
//! snapshot means for the Files navigator (badges) and the CHANGES list, built off the UI
//! thread once per (status, tree) pair; the views only look entries up.
//!
//! Nothing here writes to the repository or starts a process: `ide-git` reads it in-process
//! (gix), which the trust model allows in untrusted folders (spec §9.2 "Git status"). The
//! writes (C-09b) run from `workspace_git_ops` on the user's command.

pub mod blame;
pub mod changes;
mod commit_box;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{App, Hsla, SharedString};
use ide_fs::{EntryId, NO_PARENT, ProjectTree};
use ide_git::{EntryKind, FileState, Status};

/// The badge letter and colour of a state (files show the letter; folders a dot).
pub fn badge(state: FileState, cx: &App) -> (&'static str, Hsla) {
    let t = cx.theme();
    match state {
        FileState::Modified => ("M", t.warning),
        FileState::TypeChanged => ("T", t.warning),
        FileState::Renamed => ("R", t.info),
        FileState::Added => ("A", t.success),
        FileState::Untracked => ("U", t.success),
        FileState::Deleted => ("D", t.danger),
        FileState::Conflicted => ("C", t.danger),
    }
}

/// A readable name of a state (tooltips, the changes list).
pub fn describe(state: FileState) -> &'static str {
    match state {
        FileState::Modified => "modified",
        FileState::TypeChanged => "type changed",
        FileState::Renamed => "renamed",
        FileState::Added => "added",
        FileState::Untracked => "untracked",
        FileState::Deleted => "deleted",
        FileState::Conflicted => "conflicted",
    }
}

/// Git states of the Files navigator's entries for one status snapshot and tree.
#[derive(Default, Debug)]
pub struct Badges {
    /// Files with a status entry, and folders with the strongest state below them.
    states: HashMap<EntryId, FileState>,
    /// Untracked folders git collapsed into one entry: everything below is untracked.
    untracked_dirs: HashSet<EntryId>,
}

impl Badges {
    /// Builds the states of `status` (repository-relative paths) on `tree`, whose root is
    /// the repository's `prefix` (`project_prefix`: empty or ending in `/`). Linear in the
    /// status entries plus the children of the folders they are in; run it off the UI
    /// thread.
    pub fn build(status: &Status, tree: &ProjectTree, prefix: &str) -> Badges {
        let mut b = Badges::default();
        let mut kids: HashMap<u32, HashMap<&str, u32>> = HashMap::new();
        for e in status.entries() {
            let Ok(path) = std::str::from_utf8(e.path) else {
                continue;
            };
            let Some(rel) = path.strip_prefix(prefix) else {
                continue;
            };
            let rel = rel.trim_end_matches('/');
            if rel.is_empty() {
                continue;
            }
            let state = e.state();
            match lookup(tree, &mut kids, rel) {
                Some(ix) => {
                    let id = tree.entry(ix).id;
                    if e.kind == EntryKind::UntrackedDir {
                        b.untracked_dirs.insert(id);
                    }
                    b.merge_up(tree, ix, state);
                }
                None => {
                    // Not in the tree (deleted, or under an unloaded folder): its deepest
                    // listed folder carries the state.
                    let mut at = rel;
                    while let Some(slash) = at.rfind('/') {
                        at = &at[..slash];
                        if let Some(ix) = lookup(tree, &mut kids, at) {
                            b.merge_up(tree, ix, state);
                            break;
                        }
                    }
                }
            }
        }
        b
    }

    /// Records `state` on entry `ix` and every folder above it. Stops at the first folder
    /// that already has a state at least as strong (its ancestors have it too).
    fn merge_up(&mut self, tree: &ProjectTree, ix: u32, state: FileState) {
        let mut cur = ix;
        while cur != NO_PARENT {
            let e = tree.entry(cur);
            match self.states.get_mut(&e.id) {
                Some(s) if *s >= state => {
                    if cur != ix {
                        return;
                    }
                }
                Some(s) => *s = state,
                None => {
                    self.states.insert(e.id, state);
                }
            }
            cur = tree.parent(cur);
        }
    }

    /// The state of entry `ix` (O(1), or O(depth) below an untracked folder). No
    /// allocation: called per visible row.
    pub fn state(&self, tree: &ProjectTree, ix: u32) -> Option<FileState> {
        if ix as usize >= tree.len() {
            return None;
        }
        let e = tree.entry(ix);
        if let Some(s) = self.states.get(&e.id) {
            return Some(*s);
        }
        if self.untracked_dirs.is_empty() {
            return None;
        }
        let mut p = tree.parent(ix);
        while p != NO_PARENT {
            if self.untracked_dirs.contains(&tree.entry(p).id) {
                return Some(FileState::Untracked);
            }
            p = tree.parent(p);
        }
        None
    }

    /// Number of entries with a state.
    pub fn len(&self) -> usize {
        self.states.len()
    }

    /// No entry has a state.
    pub fn is_empty(&self) -> bool {
        self.states.is_empty() && self.untracked_dirs.is_empty()
    }
}

/// `rel`'s entry index, through a per-folder name map built on first use (status entries
/// are sorted, so neighbours share folders). Falls back to the tree's own lookup, which
/// also matches case-insensitively where the file system does.
fn lookup<'t>(
    tree: &'t ProjectTree,
    kids: &mut HashMap<u32, HashMap<&'t str, u32>>,
    rel: &str,
) -> Option<u32> {
    let mut cur = NO_PARENT;
    for name in rel.split('/') {
        let map = kids
            .entry(cur)
            .or_insert_with(|| tree.children(cur).map(|c| (tree.name(c), c)).collect());
        cur = match map.get(name) {
            Some(&c) => c,
            None => return tree.find_rel(rel),
        };
    }
    (cur != NO_PARENT).then_some(cur)
}

/// One row of the CHANGES list (built off the UI thread with the badges).
#[derive(Clone, Debug)]
pub struct ChangeRow {
    /// Porcelain v2 `XY` letters (`.M`, `A.`, `??`, `UU`).
    pub xy: SharedString,
    /// File name.
    pub name: SharedString,
    /// Folder, project-relative (empty at the root).
    pub dir: SharedString,
    /// Renamed from (project-relative), if any.
    pub from: Option<SharedString>,
    /// The file.
    pub abs: PathBuf,
    /// The path it was renamed from, absolute (unstaging a rename takes both).
    pub from_abs: Option<PathBuf>,
    /// Not tracked (discarding deletes it).
    pub untracked: bool,
    /// Summary state.
    pub state: FileState,
    /// Changed in the index (against `HEAD`).
    pub staged: bool,
    /// Changed in the working tree (against the index), untracked or conflicted.
    pub unstaged: bool,
}

/// The rows for the files of `status` inside the project (`prefix` as for
/// [`Badges::build`]), sorted by path.
pub fn change_rows(status: &Status, workdir: &std::path::Path, prefix: &str) -> Vec<ChangeRow> {
    let mut out = Vec::with_capacity(status.len());
    for e in status.entries() {
        let path = String::from_utf8_lossy(e.path);
        let Some(rel) = path.strip_prefix(prefix) else {
            continue;
        };
        let rel = rel.trim_end_matches('/');
        let (dir, name) = match rel.rfind('/') {
            Some(i) => (&rel[..i], &rel[i + 1..]),
            None => ("", rel),
        };
        let xy = e.xy();
        let from = e.orig_path.map(|o| {
            let o = String::from_utf8_lossy(o);
            SharedString::from(o.strip_prefix(prefix).unwrap_or(&o).to_owned())
        });
        let unstaged = e.unstaged.is_some() || !matches!(e.kind, EntryKind::Tracked);
        let from_abs = e
            .orig_path
            .map(|o| workdir.join(String::from_utf8_lossy(o).as_ref()));
        out.push(ChangeRow {
            from_abs,
            untracked: matches!(e.kind, EntryKind::Untracked | EntryKind::UntrackedDir),
            xy: SharedString::from(String::from_utf8_lossy(&xy).into_owned()),
            name: SharedString::from(name.to_owned()),
            dir: SharedString::from(dir.to_owned()),
            from,
            abs: workdir.join(path.as_ref()),
            state: e.state(),
            staged: e.staged.is_some(),
            unstaged,
        });
    }
    out
}

/// What one status snapshot gives the views.
pub struct GitView {
    /// The snapshot.
    pub status: Arc<Status>,
    /// Files navigator states.
    pub badges: Arc<Badges>,
    /// CHANGES rows.
    pub rows: Arc<[ChangeRow]>,
    /// The CHANGES list: its sections and their rows.
    pub items: Arc<[changes::Item]>,
}

/// The status bar's branch text: `main`, `a1b2c3d` (detached), `main (no commits)`, plus
/// an operation in progress and ↑ahead ↓behind.
pub fn branch_label(status: &Status) -> SharedString {
    use ide_git::{Head, Operation};
    let mut s = match &status.head {
        Head::Branch { name, .. } => name.clone(),
        Head::Detached { commit } => {
            let hex = commit.to_string();
            hex[..hex.len().min(7)].to_owned()
        }
        Head::Unborn { name } => format!("{name} (no commits)"),
    };
    if let Some(op) = &status.operation {
        s.push(' ');
        s.push_str(match op {
            Operation::Merge => "MERGING",
            Operation::Rebase => "REBASING",
            Operation::CherryPick => "CHERRY-PICKING",
            Operation::Revert => "REVERTING",
            Operation::Bisect => "BISECTING",
            Operation::ApplyMailbox => "APPLYING",
        });
    }
    if let Some((ahead, behind)) = status.upstream.as_ref().and_then(|u| u.ahead_behind) {
        let plus = if status.upstream.as_ref().is_some_and(|u| u.capped) {
            "+"
        } else {
            ""
        };
        if ahead > 0 {
            s.push_str(&format!(" ↑{ahead}{plus}"));
        }
        if behind > 0 {
            s.push_str(&format!(" ↓{behind}{plus}"));
        }
    }
    SharedString::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &std::path::Path, args: &[&str]) -> bool {
        std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Badges and rows of a real repository: a modified file, an untracked folder, a
    /// deleted file and a staged one, with folder states aggregated upward.
    #[test]
    fn badges_follow_status() {
        let spawning = crate::g9::PROCESS_TABLE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("iridis-gitui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib/a")).unwrap();
        std::fs::write(dir.join("lib/a/one.ex"), "one\n").unwrap();
        std::fs::write(dir.join("lib/two.ex"), "two\n").unwrap();
        std::fs::write(dir.join("gone.ex"), "gone\n").unwrap();
        if !git(&dir, &["init", "-q", "-b", "main"])
            || !git(&dir, &["add", "."])
            || !git(&dir, &["commit", "-q", "-m", "x"])
        {
            eprintln!("git not available: skipped");
            return;
        }
        let dir = crate::paths::canonical(&dir);
        std::fs::write(dir.join("lib/a/one.ex"), "ONE\n").unwrap();
        std::fs::remove_file(dir.join("gone.ex")).unwrap();
        std::fs::create_dir_all(dir.join("new/deep")).unwrap();
        std::fs::write(dir.join("new/deep/x.ex"), "x\n").unwrap();
        std::fs::write(dir.join("lib/staged.ex"), "s\n").unwrap();
        assert!(git(&dir, &["add", "lib/staged.ex"]));
        drop(spawning);

        let tree = ide_fs::walk(&dir, &ide_fs::WalkOptions::default()).unwrap();
        let repo = match ide_git::Repo::discover(&dir, &ide_git::OpenOptions::default()).unwrap() {
            ide_git::Discovery::Found(r) => r,
            _ => panic!("no repository"),
        };
        let mut engine = ide_git::StatusEngine::new(&repo, ide_git::StatusOptions::default());
        let status = engine.refresh(&ide_git::Refresh::all()).unwrap();
        let b = Badges::build(&status, &tree, "");
        let st = |rel: &str| b.state(&tree, tree.find_rel(rel).unwrap());
        assert_eq!(st("lib/a/one.ex"), Some(FileState::Modified));
        assert_eq!(st("lib/a"), Some(FileState::Modified));
        assert_eq!(st("lib/two.ex"), None);
        assert_eq!(st("lib/staged.ex"), Some(FileState::Added));
        assert_eq!(st("lib"), Some(FileState::Added), "Added outranks Modified");
        assert_eq!(st("new"), Some(FileState::Untracked));
        assert_eq!(st("new/deep/x.ex"), Some(FileState::Untracked));
        let rows = change_rows(&status, &dir, "");
        let names: Vec<_> = rows
            .iter()
            .map(|r| (r.xy.to_string(), r.name.to_string()))
            .collect();
        assert!(
            names.contains(&(".D".into(), "gone.ex".into())),
            "{names:?}"
        );
        assert!(
            names.contains(&("A.".into(), "staged.ex".into())),
            "{names:?}"
        );
        assert!(names.contains(&(".M".into(), "one.ex".into())), "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A picker row's git payload (C-09b).
#[derive(Clone, Debug)]
pub enum GitPick {
    /// Switch to the branch picker's `branches[i]`.
    Branch(u32),
    /// Ask for a new branch's name.
    CreateBranch,
    /// Show the log picker's `log[i]`.
    Commit(u32),
}

/// A small icon button for list rows and section titles (muted until hovered).
pub fn row_button(
    id: impl Into<gpui_kit::ElementId>,
    icon: impl Into<gpui_kit::component::Icon>,
    tooltip: &'static str,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    use crate::design::{radius, size};
    use gpui_kit::prelude::*;
    let p = crate::design::colors(cx);
    let (hover, pressed, fg, muted) = (p.hover, p.pressed, p.text, p.text_muted);
    gpui_kit::div()
        .id(id)
        .size(size::ICON_BUTTON_SM)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(radius::SM)
        .cursor_pointer()
        .text_color(muted)
        .hover(move |s| s.bg(hover).text_color(fg))
        .active(move |s| s.bg(pressed))
        .child(gpui_kit::component::Icon::new(icon).size(crate::design::icon::SM))
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip).build(window, cx)
        })
}

/// A section title's count chip.
pub fn count_badge(n: u32, cx: &App) -> gpui_kit::Div {
    crate::design::ui::badge(SharedString::from(n.to_string()), None, cx)
}

/// The CHANGES header's "More Actions" menu: branches, remotes, history and the bulk
/// stage commands, each the palette's action (so its shortcut shows and Vim keys reach it).
pub fn more_menu(focus: gpui_kit::FocusHandle, _cx: &App) -> impl gpui_kit::IntoElement {
    use crate::actions::*;
    use gpui_kit::component::Sizable as _;
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    use gpui_kit::component::menu::DropdownMenu as _;
    Button::new("changes-more")
        .icon(gpui_kit::component::IconName::Ellipsis)
        .ghost()
        .xsmall()
        .tooltip("More Git Actions")
        .dropdown_menu(move |menu, _, _| {
            menu.action_context(focus.clone())
                .menu("Switch Branch…", Box::new(SwitchBranch))
                .menu("Create Branch…", Box::new(CreateBranch))
                .separator()
                .menu("Fetch", Box::new(GitFetch))
                .menu("Pull", Box::new(GitPull))
                .menu("Push", Box::new(GitPush))
                .separator()
                .menu("Git Log", Box::new(GitLog))
                .menu("Stage All Changes", Box::new(StageAll))
                .menu("Unstage All", Box::new(UnstageAll))
                .menu("Amend Last Commit", Box::new(GitAmend))
        })
}
