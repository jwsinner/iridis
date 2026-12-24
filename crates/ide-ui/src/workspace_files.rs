//! File operations from the Files navigator and the palette (B-03, `crates/ide-fs/README.md`
//! step 3): new file, new folder, rename and permanent delete through `ide_fs::ops` (no
//! clobbering; a permanent delete needs the confirmation built from `DeleteRequest`'s
//! counts). Move to Trash and its Undo are `workspace_trash.rs` (ADR 1092). The I/O runs off
//! the UI thread; afterwards the folder is refreshed at once instead of waiting for the
//! watcher's debounce, and open tabs follow the `Changes` event (moved / deleted).

use crate::design::TypeScale as _;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;

use super::Workspace;

/// The open name dialog.
pub struct PendingName {
    op: NameOp,
    target: PathBuf,
    dir: PathBuf,
    input: Entity<InputState>,
    error: Entity<Option<SharedString>>,
}

/// What the name dialog is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NameOp {
    NewFile,
    NewFolder,
    Rename,
}

impl Workspace {
    /// The entry the operation applies to: the navigator's selection, else the active file,
    /// else the project root (`is_dir`).
    pub(super) fn op_target(&self, cx: &App) -> Option<(PathBuf, bool)> {
        if let Some(sel) = self.file_tree.read(cx).selected_path() {
            return Some(sel);
        }
        if let Some(t) = self.editors.read(cx).active() {
            return Some((t.path.clone(), false));
        }
        self.root.clone().map(|r| (r, true))
    }

    /// Asks for a name, then creates or renames.
    pub(super) fn ask_name(&mut self, op: NameOp, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some((target, is_dir)) = self.op_target(cx) else {
            return;
        };
        if op == NameOp::Rename && target == root {
            return;
        }
        // New entries go into the selected folder (or the selected file's folder).
        let dir = if is_dir {
            target.clone()
        } else {
            target.parent().map_or(root.clone(), Path::to_path_buf)
        };
        let rel = |p: &Path| {
            p.strip_prefix(&root)
                .ok()
                .filter(|r| !r.as_os_str().is_empty())
                .map_or_else(
                    || ".".to_owned(),
                    |r| r.to_string_lossy().replace('\\', "/"),
                )
        };
        let (title, initial, label) = match op {
            NameOp::NewFile => ("New File", String::new(), format!("In {}/", rel(&dir))),
            NameOp::NewFolder => ("New Folder", String::new(), format!("In {}/", rel(&dir))),
            NameOp::Rename => (
                "Rename",
                target
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                format!("Rename {}", rel(&target)),
            ),
        };
        let input = cx.new(|cx| {
            let s = InputState::new(window, cx).default_value(initial.clone());
            s.placeholder(if op == NameOp::NewFolder {
                "folder name"
            } else {
                "file name (folders with /)"
            })
        });
        let error: Entity<Option<SharedString>> = cx.new(|_| None);
        self.name_op = Some(PendingName {
            op,
            target,
            dir,
            input: input.clone(),
            error: error.clone(),
        });
        let weak = cx.entity().downgrade();
        let submit = move |window: &mut Window, cx: &mut App| {
            weak.update(cx, |this, cx| this.submit_name(window, cx))
                .ok();
        };
        // Enter in the field: this subscription runs inside the workspace's update.
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = ev {
                this.submit_name(window, cx);
            }
        });
        self.op_sub = Some(sub);
        let focus = input.clone();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let danger = cx.theme().danger;
            let submit = submit.clone();
            dialog
                .title(title)
                .w(px(480.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .child(div().text_color(muted).child(label.clone()))
                        .child(Input::new(&input))
                        .children(
                            error
                                .read(cx)
                                .clone()
                                .map(|e| div().text_color(danger).child(e)),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("name-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("name-ok")
                                .label(if op == NameOp::Rename {
                                    "Rename"
                                } else {
                                    "Create"
                                })
                                .primary()
                                .on_click(move |_, window, cx| submit(window, cx)),
                        ),
                )
        });
        focus.update(cx, |s, cx| s.focus(window, cx));
    }

    fn submit_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.name_op else { return };
        let name = p.input.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return;
        }
        let (op, target, dir, error) = (p.op, p.target.clone(), p.dir.clone(), p.error.clone());
        self.run_name_op(op, target, dir, name, error, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_name_op(
        &mut self,
        op: NameOp,
        target: PathBuf,
        dir: PathBuf,
        name: String,
        error: Entity<Option<SharedString>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let old_parent = target.parent().map(Path::to_path_buf);
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    match op {
                        NameOp::NewFile => create_file_with_dirs(&dir, &name),
                        NameOp::NewFolder => ide_fs::ops::create_dir(&dir, &name),
                        NameOp::Rename => ide_fs::ops::rename(&target, &name),
                    }
                })
                .await;
            this.update_in(cx, |this, window, cx| match r {
                Ok(path) => {
                    window.close_dialog(cx);
                    this.op_sub = None;
                    this.name_op = None;
                    this.refresh_dirs(&[path.parent().map(Path::to_path_buf), old_parent.clone()]);
                    if op == NameOp::NewFile {
                        this.open_file(path, None, window, cx);
                    }
                }
                Err(e) => {
                    // Validation errors are sentences (ide-fs).
                    error.update(cx, |v, cx| {
                        *v = Some(e.to_string().into());
                        cx.notify();
                    });
                    window.refresh();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Delete Permanently…: counts what would go, then asks.
    pub(super) fn ask_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let Some((target, _)) = self.op_target(cx) else {
            return;
        };
        if target == root {
            return;
        }
        let rel = target.strip_prefix(&root).map_or_else(
            |_| target.display().to_string(),
            |r| r.to_string_lossy().replace('\\', "/"),
        );
        cx.spawn_in(window, async move |this, cx| {
            let path = target.clone();
            let req = cx
                .background_executor()
                .spawn(async move { ide_fs::ops::request_delete(&path) })
                .await;
            this.update_in(cx, |this, window, cx| match req {
                Ok(req) => this.confirm_delete(req, rel, None, window, cx),
                Err(e) => this.status.update(cx, |s, cx| {
                    s.notice(format!("Cannot delete {rel}: {e}").into(), cx)
                }),
            })
            .ok();
        })
        .detach();
    }

    /// The "Delete Permanently?" dialog: from Delete Permanently…, or when the item cannot
    /// go to the trash (`why`, said in the dialog).
    pub(super) fn confirm_delete(
        &mut self,
        req: ide_fs::ops::DeleteRequest,
        rel: String,
        why: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let what = delete_question(&req, &rel);
        let why = why.map(|w| {
            format!(
                "It cannot go to the {}: {w}.",
                ide_fs::delete::Trash::display_name()
            )
        });
        let weak = cx.entity().downgrade();
        let req = std::rc::Rc::new(std::cell::RefCell::new(Some(req)));
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let (weak, req) = (weak.clone(), req.clone());
            dialog
                .title("Delete Permanently")
                .w(px(480.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .text_ui()
                        .children(why.clone())
                        .child(what.clone())
                        .child(div().text_color(muted).child("This cannot be undone.")),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("delete-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("delete-ok")
                                .label("Delete Permanently")
                                .danger()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    if let Some(req) = req.borrow_mut().take() {
                                        weak.update(cx, |this, cx| {
                                            this.run_delete(req, window, cx)
                                        })
                                        .ok();
                                    }
                                }),
                        ),
                )
        });
    }

    fn run_delete(
        &mut self,
        req: ide_fs::ops::DeleteRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let parent = req.path.parent().map(Path::to_path_buf);
        let name = req
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { req.delete_permanently() })
                .await;
            this.update(cx, |this, cx| {
                match r {
                    Ok(()) => this.status.update(cx, |s, cx| {
                        s.notice(format!("Deleted {name} permanently").into(), cx)
                    }),
                    Err(e) => this.status.update(cx, |s, cx| {
                        s.notice(format!("Could not delete {name}: {e}").into(), cx)
                    }),
                }
                this.refresh_dirs(&[parent]);
            })
            .ok();
        })
        .detach();
    }

    /// Re-read these folders now (the watcher would, after its debounce).
    pub(crate) fn refresh_dirs(&self, dirs: &[Option<PathBuf>]) {
        if let Some(fs) = &self.fs {
            for d in dirs.iter().flatten() {
                fs.refresh(d.clone());
            }
        }
    }
}

/// The permanent delete's question, with the counts of a folder.
pub(super) fn delete_question(req: &ide_fs::ops::DeleteRequest, rel: &str) -> String {
    if req.is_dir && !req.is_symlink {
        let more = if req.more { "more than " } else { "" };
        format!(
            "Delete {rel}/ ({more}{} file{}, {} folder{}) permanently?",
            req.files,
            if req.files == 1 { "" } else { "s" },
            req.dirs,
            if req.dirs == 1 { "" } else { "s" }
        )
    } else if req.is_symlink {
        format!("Delete the link {rel} permanently? (Its target is kept.)")
    } else {
        format!("Delete {rel} permanently?")
    }
}

/// `ops::create_file`, creating missing folders for a name like `accounts/ledger.ex`.
fn create_file_with_dirs(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let mut parts: Vec<&str> = name.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let Some(file) = parts.pop() else {
        return ide_fs::ops::create_file(dir, name);
    };
    let mut d = dir.to_path_buf();
    for p in parts {
        let next = d.join(p);
        if !next.is_dir() {
            ide_fs::ops::create_dir(&d, p)?;
        }
        d = next;
    }
    ide_fs::ops::create_file(&d, file)
}

impl Workspace {
    /// Temporary files a crashed Iridis left in the project and in its own state folder
    /// (JB-17, ADR 1151), swept once per opened folder, off the UI thread: identical
    /// copies are removed, others moved to the Trash; a notice says so.
    pub(super) fn sweep_temp_files(&mut self, tree: &ide_fs::ProjectTree, cx: &mut Context<Self>) {
        use ide_fs::delete::{Trash, sweep};
        let mut candidates = sweep::in_tree(tree);
        if let Some(d) = crate::paths::data_dir() {
            candidates.extend(sweep::in_folder(&d));
            candidates.extend(sweep::in_folder(&d.join("sessions")));
        }
        if candidates.is_empty() {
            return;
        }
        let status = self.status.clone();
        cx.spawn(async move |_, cx| {
            let swept = cx
                .background_executor()
                .spawn(async move {
                    sweep::sweep(&candidates, &Trash::system(), std::time::SystemTime::now())
                })
                .await;
            if swept.is_empty() {
                return;
            }
            for p in &swept.removed {
                log::info!(
                    "removed a copy left by an interrupted save: {}",
                    p.display()
                );
            }
            for p in &swept.trashed {
                log::warn!(
                    "moved a file left by an interrupted save to the trash: {}",
                    p.display()
                );
            }
            for p in &swept.kept {
                log::warn!(
                    "a file left by an interrupted save stays (the trash refused it): {}",
                    p.display()
                );
            }
            let n = swept.removed.len() + swept.trashed.len();
            let msg = match (n, swept.trashed.len()) {
                (0, _) => return,
                (1, 0) => "Removed a temporary file left by an interrupted save".to_owned(),
                (n, 0) => format!("Removed {n} temporary files left by interrupted saves"),
                (1, _) => format!(
                    "Moved a file left by an interrupted save to the {}",
                    Trash::display_name()
                ),
                (n, t) => format!(
                    "Cleaned up {n} files left by interrupted saves ({t} moved to the {})",
                    Trash::display_name()
                ),
            };
            status.update(cx, |s, cx| s.notice(msg.into(), cx));
        })
        .detach();
    }
}
