//! Move to Trash and its Undo (JB-06, VSC-19; ADRs 1090–1093).
//!
//! - **Move to Trash** (Del in Files, ⌘⌫ on macOS, the tree's menu, the palette) asks
//!   nothing, as Finder and the Linux file managers do: the item goes to the system trash
//!   and the status bar says "Moved user.ex to the Trash · Undo". Open tabs of the file (of
//!   the files under a folder) close first and are kept, with their unsaved text and undo
//!   history, until the Undo window passes (`Editors::park_under`).
//! - **Undo** (Ctrl/Cmd+Z while Files has focus, Edit → Undo there on macOS, the notice's
//!   Undo, the palette's Undo Move to Trash) puts the newest delete back at its path and
//!   reopens its tabs. Something at the path now: the user chooses Keep Both (restored as
//!   `name (restored)`) or Replace (what is there goes to the trash first, itself undoable).
//!   The trash was emptied: the tabs come back with their text, marked deleted.
//! - **No trash** (a network or removable drive, no trash dir, permissions): the
//!   "Delete Permanently?" dialog says why and that it cannot be undone; nothing was
//!   changed until the user says so.
//! - **Bound:** the last [`UNDO_DEPTH`] deletes, each for [`UNDO_WINDOW`] (ADR 1092). The
//!   items stay in the system trash after that; only the in-app Undo and the kept tabs go.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{Context, PromptLevel, Task, Window};
use ide_fs::delete::{RestoreError, RestoreTo, Trash, TrashError, TrashedItem};

use crate::editor::ParkId;

use super::Workspace;

/// Deletes the in-app Undo remembers.
pub(super) const UNDO_DEPTH: usize = 20;
/// How long a delete can be undone in the app (the system trash keeps it after).
pub(super) const UNDO_WINDOW: Duration = Duration::from_secs(10 * 60);

/// [`UNDO_WINDOW`]; journeys (driver builds) can shorten it with
/// `IRIDIS_JOURNEY_UNDO_WINDOW_SECS` to see a window end (`trash-undo`, ADR 1180).
fn undo_window() -> Duration {
    #[cfg(feature = "driver")]
    if let Some(s) = std::env::var("IRIDIS_JOURNEY_UNDO_WINDOW_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return Duration::from_secs(s);
    }
    UNDO_WINDOW
}

/// The newest-last stack of undoable deletes, bounded in depth.
pub(super) struct UndoStack<T> {
    next: u64,
    items: VecDeque<(u64, T)>,
}

impl<T> UndoStack<T> {
    pub(super) fn new() -> Self {
        Self {
            next: 0,
            items: VecDeque::new(),
        }
    }

    /// Pushes `item`; returns its id and the oldest entry if the stack was full.
    pub(super) fn push(&mut self, item: T) -> (u64, Option<T>) {
        let id = self.next;
        self.next += 1;
        self.items.push_back((id, item));
        let evicted = (self.items.len() > UNDO_DEPTH)
            .then(|| self.items.pop_front().map(|(_, t)| t))
            .flatten();
        (id, evicted)
    }

    /// Puts back an entry taken by [`pop`](Self::pop) (its undo was cancelled).
    pub(super) fn put_back(&mut self, id: u64, item: T) {
        self.items.push_back((id, item));
    }

    /// The newest entry.
    pub(super) fn pop(&mut self) -> Option<(u64, T)> {
        self.items.pop_back()
    }

    /// Takes entry `id` (its window passed).
    pub(super) fn remove(&mut self, id: u64) -> Option<T> {
        let ix = self.items.iter().position(|(i, _)| *i == id)?;
        self.items.remove(ix).map(|(_, t)| t)
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }
}

/// One undoable delete: its items in the trash and the tabs it closed.
pub(super) struct Deleted {
    items: Vec<TrashedItem>,
    parked: Vec<ParkId>,
    /// "user.ex", "lib/", "3 files".
    label: String,
    _expire: Option<Task<()>>,
}

/// The workspace's trash and its Undo stack.
pub(super) struct TrashUi {
    trash: Trash,
    stack: UndoStack<Deleted>,
    /// An undo is running (another waits for it).
    undoing: bool,
}

impl TrashUi {
    pub(super) fn new() -> Self {
        Self {
            trash: Trash::system(),
            stack: UndoStack::new(),
            undoing: false,
        }
    }

    /// The trash (git's Discard uses it too).
    pub(super) fn trash(&self) -> Trash {
        self.trash.clone()
    }

    /// Deletes Undo can take back (journey probe).
    pub(super) fn undoable(&self) -> usize {
        self.stack.len()
    }
}

/// How a delete ended, off the UI thread.
enum Outcome {
    Trashed(TrashedItem),
    /// It cannot go to the trash: ask before deleting permanently.
    NoTrash(ide_fs::ops::DeleteRequest, String),
    Failed(TrashError),
    Unreadable(String),
}

/// The name for messages: `user.ex`, `lib/` for a folder.
pub(super) fn label_of(path: &Path, is_dir: bool) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if is_dir { format!("{name}/") } else { name }
}

/// "Moved user.ex to the Trash".
pub(super) fn moved_message(label: &str) -> String {
    format!("Moved {label} to the {}", Trash::display_name())
}

impl Workspace {
    /// Move to Trash: the selected entry (else the active file) goes to the system trash;
    /// its tabs close and wait for an Undo.
    pub(super) fn trash_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some((target, _)) = self.op_target(cx) else {
            return;
        };
        if target == root {
            return;
        }
        let rel = self.rel_display(&target).to_string();
        let parked = self.park_keeping_focus(&target, window, cx);
        let trash = self.trash.trash.clone();
        let path = target.clone();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    match ide_fs::ops::request_delete(&path) {
                        Err(e) => Outcome::Unreadable(e.to_string()),
                        Ok(req) => match req.trash(&trash) {
                            Ok(item) => Outcome::Trashed(item),
                            Err(TrashError::Unavailable(why)) => Outcome::NoTrash(req, why),
                            Err(e) => Outcome::Failed(e),
                        },
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.trash_done(target, rel, parked, outcome, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Closes the tabs under `path` (kept for Undo); the keyboard stays in Files if it was
    /// there (closing a tab focuses the next editor, where Ctrl/Cmd+Z means text undo).
    fn park_keeping_focus(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<ParkId> {
        let tree = self.file_tree.read(cx).focus_handle().clone();
        let in_tree = tree.is_focused(window);
        let parked = self
            .editors
            .update(cx, |e, cx| e.park_under(path, window, cx));
        if in_tree {
            window.focus(&tree, cx);
        }
        parked
    }

    /// Reopens parked tabs; the keyboard stays in Files if it was there.
    fn unpark_keeping_focus(
        &mut self,
        parked: &[ParkId],
        from: &Path,
        to: &Path,
        gone: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        if parked.is_empty() {
            return 0;
        }
        let tree = self.file_tree.read(cx).focus_handle().clone();
        let in_tree = tree.is_focused(window);
        let n = self
            .editors
            .update(cx, |e, cx| e.unpark(parked, from, to, gone, window, cx));
        if in_tree {
            window.focus(&tree, cx);
        }
        n
    }

    #[allow(clippy::too_many_arguments)]
    fn trash_done(
        &mut self,
        target: PathBuf,
        rel: String,
        parked: Vec<ParkId>,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_dirs(&[target.parent().map(Path::to_path_buf)]);
        match outcome {
            Outcome::Trashed(item) => {
                let label = label_of(&target, item.is_dir);
                log::info!("moved {} to the trash", target.display());
                self.push_deleted(vec![item], parked, label.clone(), cx);
                self.status.update(cx, |s, cx| {
                    s.notice_with_action(moved_message(&label).into(), "Undo".into(), cx)
                });
            }
            Outcome::NoTrash(req, why) => {
                log::info!("{} cannot go to the trash: {why}", target.display());
                self.unpark_keeping_focus(&parked, &target, &target, false, window, cx);
                self.confirm_delete(req, rel, Some(why), window, cx);
            }
            Outcome::Failed(e) => {
                // Gone meanwhile, or (Windows) destroyed after its own warning: the tabs
                // come back with their text, marked deleted.
                self.unpark_keeping_focus(&parked, &target, &target, true, window, cx);
                let msg = match e {
                    TrashError::DeletedPermanently => {
                        format!("Deleted {rel} permanently: {e}")
                    }
                    e => format!("Cannot delete {rel}: {e}"),
                };
                self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            }
            Outcome::Unreadable(e) => {
                self.unpark_keeping_focus(&parked, &target, &target, false, window, cx);
                self.status.update(cx, |s, cx| {
                    s.notice(format!("Cannot delete {rel}: {e}").into(), cx)
                });
            }
        }
    }

    /// Remembers a delete for Undo, for [`UNDO_WINDOW`].
    pub(super) fn push_deleted(
        &mut self,
        items: Vec<TrashedItem>,
        parked: Vec<ParkId>,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let (id, evicted) = self.trash.stack.push(Deleted {
            items,
            parked,
            label,
            _expire: None,
        });
        if let Some(old) = evicted {
            self.forget_deleted(old, cx);
        }
        let window = undo_window();
        let expire = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(window).await;
            this.update(cx, |this, cx| {
                if let Some(d) = this.trash.stack.remove(id) {
                    this.forget_deleted(d, cx);
                }
            })
            .ok();
        });
        if let Some((_, d)) = self.trash.stack.items.back_mut() {
            d._expire = Some(expire);
        }
    }

    /// The Undo window passed: the kept tabs close for good (the items stay in the trash).
    fn forget_deleted(&mut self, d: Deleted, cx: &mut Context<Self>) {
        if !d.parked.is_empty() {
            self.editors
                .update(cx, |e, cx| e.discard_parked(&d.parked, cx));
        }
    }

    /// Undo Move to Trash: the newest delete comes back.
    pub(super) fn undo_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trash.undoing {
            return;
        }
        let Some((id, d)) = self.trash.stack.pop() else {
            self.status
                .update(cx, |s, cx| s.notice("Nothing to undo in Files".into(), cx));
            return;
        };
        self.trash.undoing = true;
        self.restore_deleted(id, d, RestoreTo::Original, window, cx);
    }

    /// Restores every item of `d` (`to` for a single item; a git Discard's several items go
    /// beside an occupied path without asking), then reopens its tabs.
    fn restore_deleted(
        &mut self,
        id: u64,
        d: Deleted,
        to: RestoreTo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trash = self.trash.trash.clone();
        let items = d.items.clone();
        let single = items.len() == 1;
        cx.spawn_in(window, async move |this, cx| {
            let results = cx
                .background_executor()
                .spawn(async move {
                    items
                        .iter()
                        .map(|item| match trash.restore(item, to) {
                            Err(RestoreError::Occupied(_)) if !single => {
                                trash.restore(item, RestoreTo::Beside)
                            }
                            r => r,
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.restored(id, d, results, window, cx)
            })
            .ok();
        })
        .detach();
    }

    fn restored(
        &mut self,
        id: u64,
        d: Deleted,
        results: Vec<Result<PathBuf, RestoreError>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One item whose path is taken: ask (the entry stays until answered).
        if let [Err(RestoreError::Occupied(at))] = results.as_slice() {
            let at = at.clone();
            self.ask_restore_occupied(id, d, at, window, cx);
            return;
        }
        self.trash.undoing = false;
        let mut dirs = Vec::new();
        let (mut back, mut gone, mut failed) = (0usize, 0usize, Vec::new());
        // Items that could not come back stay undoable, with their kept tabs (ADR 1182).
        let mut again = Vec::new();
        for (item, r) in d.items.iter().zip(&results) {
            dirs.push(item.original.parent().map(Path::to_path_buf));
            match r {
                Ok(to) => {
                    back += 1;
                    log::info!("restored {} from the trash", to.display());
                    self.unpark_keeping_focus(&d.parked, &item.original, to, false, window, cx);
                }
                Err(RestoreError::Gone) => {
                    gone += 1;
                    // Emptied from the trash: the unsaved text is all there is; keep it.
                    self.unpark_keeping_focus(
                        &d.parked,
                        &item.original,
                        &item.original,
                        true,
                        window,
                        cx,
                    );
                }
                Err(e) => {
                    failed.push(e.to_string());
                    again.push(item.clone());
                }
            }
        }
        self.refresh_dirs(&dirs);
        // Tabs still kept: those of items that failed (Undo again), and any whose path is
        // open in another tab now (they cannot come back; their text is kept, ADR 1180).
        let left = self.editors.read(cx).still_parked(&d.parked);
        let (retry, stuck): (Vec<ParkId>, Vec<ParkId>) = if again.is_empty() {
            (Vec::new(), left)
        } else {
            let keep: Vec<ParkId> = {
                let e = self.editors.read(cx);
                left.iter()
                    .copied()
                    .filter(|id| again.iter().any(|item| e.parked_under(*id, &item.original)))
                    .collect()
            };
            let stuck = left.into_iter().filter(|id| !keep.contains(id)).collect();
            (keep, stuck)
        };
        let trash = Trash::display_name();
        let msg = if !failed.is_empty() {
            format!(
                "Could not restore {}: {}. Undo tries again",
                d.label,
                failed.join("; ")
            )
        } else if gone > 0 && back == 0 {
            format!("{} is no longer in the {trash}", d.label)
        } else if gone > 0 {
            format!(
                "Restored {back} of {}; {gone} no longer in the {trash}",
                d.items.len()
            )
        } else {
            format!("Restored {}", d.label)
        };
        if !again.is_empty() {
            log::info!(
                "undo: {} item(s) stay undoable after a failed restore",
                again.len()
            );
            let label = d.label.clone();
            self.push_deleted(again, retry, label, cx);
            self.status.update(cx, |s, cx| {
                s.notice_with_action(msg.into(), "Undo".into(), cx)
            });
        } else {
            self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        }
        if !stuck.is_empty() {
            self.editors
                .update(cx, |e, cx| e.discard_parked(&stuck, cx));
        }
    }

    /// The original path is taken: Keep Both (restore beside) or Replace (what is there goes
    /// to the trash first) or Cancel (the delete stays undoable).
    fn ask_restore_occupied(
        &mut self,
        id: u64,
        d: Deleted,
        at: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = label_of(&at, at.is_dir());
        let beside = ide_fs::delete::free_beside(&at);
        let beside_name = beside
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let detail = format!(
            "Keep Both restores it as “{beside_name}”. Replace moves the {name} there now to \
             the {} first.",
            Trash::display_name()
        );
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("{name} exists again"),
            Some(&detail),
            &["Keep Both", "Replace", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.unwrap_or(2);
            this.update_in(cx, |this, window, cx| match choice {
                0 => this.restore_deleted(id, d, RestoreTo::Beside, window, cx),
                1 => this.replace_then_restore(id, d, at, window, cx),
                _ => {
                    this.trash.undoing = false;
                    this.trash.stack.put_back(id, d);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Replace: what is at `at` now goes to the trash (its own undoable delete, its tabs
    /// kept), then the item is restored there.
    fn replace_then_restore(
        &mut self,
        id: u64,
        d: Deleted,
        at: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parked = self.park_keeping_focus(&at, window, cx);
        let trash = self.trash.trash.clone();
        let path = at.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { trash.put(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(item) => {
                    let label = label_of(&at, item.is_dir);
                    this.push_deleted(vec![item], parked, label, cx);
                    // The next Undo brings back what was there (and asks: its path is
                    // taken again).
                    this.restore_deleted(id, d, RestoreTo::Original, window, cx);
                }
                Err(e) => {
                    this.unpark_keeping_focus(&parked, &at, &at, false, window, cx);
                    this.trash.undoing = false;
                    this.trash.stack.put_back(id, d);
                    this.status.update(cx, |s, cx| {
                        s.notice(format!("Cannot replace {}: {e}", at.display()).into(), cx)
                    });
                }
            })
            .ok();
        })
        .detach();
    }

    /// Deletes Undo can take back (journey probe).
    pub(super) fn trash_undoable(&self) -> usize {
        self.trash.undoable()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    #[test]
    fn the_stack_keeps_the_newest_twenty() {
        let mut s = UndoStack::new();
        let mut evicted = Vec::new();
        for i in 0..25 {
            if let (_, Some(old)) = s.push(i) {
                evicted.push(old);
            }
        }
        assert_eq!(s.len(), UNDO_DEPTH);
        assert_eq!(evicted, [0, 1, 2, 3, 4], "the oldest go first");
        assert_eq!(s.pop().map(|(_, v)| v), Some(24), "newest first");
        let (id, v) = s.pop().unwrap();
        assert_eq!(v, 23);
        s.put_back(id, v);
        assert_eq!(
            s.pop().map(|(_, v)| v),
            Some(23),
            "a cancelled undo stays newest"
        );
        let (id, _) = s.push(99);
        assert_eq!(s.remove(id), Some(99));
        assert_eq!(s.remove(id), None);
    }

    #[test]
    fn the_window_is_ten_minutes() {
        assert_eq!(UNDO_WINDOW, Duration::from_secs(600));
    }

    #[test]
    fn messages_name_the_item() {
        assert_eq!(label_of(Path::new("/p/lib"), true), "lib/");
        assert_eq!(label_of(Path::new("/p/user.ex"), false), "user.ex");
        let m = moved_message("user.ex");
        if cfg!(windows) {
            assert_eq!(m, "Moved user.ex to the Recycle Bin");
        } else {
            assert_eq!(m, "Moved user.ex to the Trash");
        }
    }
}
