//! The session (B-06; `crates/ide-fs/README.md` step 5, ADR 0323): open files with their
//! cursor, selection and scroll, the active tab, and the layout (navigator tab and
//! visibility, bottom panel, expanded folders), saved per folder through
//! `ide_fs::session::SessionStore` and restored when the folder is opened again.
//!
//! Saving is throttled: a change (tab, cursor, layout) starts a one-second timer unless one
//! is running, and the save at its end takes the state as it is then, so a burst of
//! keystrokes costs one comparison each and one write per second at most. Quitting saves
//! synchronously.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::*;
use ide_fs::session::Session as FsSession;

use super::lsp_ui::Bottom;
use super::{NavTab, Workspace};
use crate::paths::Session;

/// How long after a change the session is written.
const SAVE_AFTER: Duration = Duration::from_secs(1);

/// Session bookkeeping.
#[derive(Default)]
pub(super) struct SessionUi {
    timer: Option<Task<()>>,
    /// What was last written (identical states are not written again).
    last: Option<FsSession>,
    /// The session read at startup, for the startup folder.
    pub startup: Option<Session>,
}

impl Workspace {
    /// Something the session keeps changed: write it within a second.
    pub(super) fn save_session(&mut self, cx: &mut Context<Self>) {
        if self.session.timer.is_some() || self.root.is_none() {
            return;
        }
        self.session.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            this.update(cx, |this, cx| {
                this.session.timer = None;
                this.write_session(false, cx);
            })
            .ok();
        }));
    }

    /// Writes the session now: off the UI thread, or (`blocking`, on quit) here.
    pub(super) fn write_session(&mut self, blocking: bool, cx: &mut Context<Self>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let (documents, active) = self.editors.read(cx).session_docs(cx);
        let mut s = FsSession::new(root);
        s.documents = documents;
        s.active = active;
        s.layout = self.layout_string(cx);
        if self.session.last.as_ref() == Some(&s) {
            return;
        }
        self.session.last = Some(s.clone());
        if blocking {
            crate::paths::save_session(&s);
        } else {
            cx.background_executor()
                .spawn(async move { crate::paths::save_session(&s) })
                .detach();
        }
    }

    /// The layout lines: `nav <tab>`, `nav-hidden`, `bottom <panel>`, `expand <folder>`.
    fn layout_string(&self, cx: &App) -> String {
        let mut out = String::new();
        let tab = match self.nav_tab {
            NavTab::Files => "files",
            NavTab::Outline => "application",
            NavTab::Search => "search",
            NavTab::Tests => "tests",
            NavTab::Changes => "changes",
            NavTab::Packages => "packages",
        };
        out.push_str("nav ");
        out.push_str(tab);
        out.push('\n');
        if !self.nav_visible {
            out.push_str("nav-hidden\n");
        }
        let bottom = match self.lsp_ui.bottom {
            Some(Bottom::Problems) => Some("problems"),
            Some(Bottom::Run) => Some("run"),
            Some(Bottom::Results) => Some("results"),
            Some(
                Bottom::References
                | Bottom::Console
                | Bottom::Terminal
                | Bottom::Debug
                | Bottom::Calls,
            )
            | None => None,
        };
        if let Some(b) = bottom {
            out.push_str("bottom ");
            out.push_str(b);
            out.push('\n');
        }
        for rel in self.file_tree.read(cx).expanded_rel() {
            out.push_str("expand ");
            out.push_str(&rel);
            out.push('\n');
        }
        // The editor groups (B-08; ADR 0775): only when split or a tab is pinned.
        if let Some(line) = self.editors.read(cx).groups_layout_line() {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }

    /// Restores a saved layout (before the folder's tree arrives, so the expanded folders
    /// apply to its first snapshot).
    pub(super) fn apply_layout(&mut self, layout: &str, cx: &mut Context<Self>) {
        if layout.is_empty() {
            return;
        }
        let mut expand = Vec::new();
        for line in layout.lines() {
            let (key, value) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "nav" => {
                    self.nav_tab = match value {
                        "application" => NavTab::Outline,
                        "search" => NavTab::Search,
                        "tests" => NavTab::Tests,
                        "changes" => NavTab::Changes,
                        "packages" => NavTab::Packages,
                        _ => NavTab::Files,
                    }
                }
                "nav-hidden" => self.nav_visible = false,
                "bottom" => {
                    self.lsp_ui.bottom = match value {
                        "problems" => Some(Bottom::Problems),
                        "run" => Some(Bottom::Run),
                        "results" => Some(Bottom::Results),
                        _ => None,
                    }
                }
                "expand" if !value.is_empty() => expand.push(value.to_owned()),
                _ => {}
            }
        }
        if self.nav_tab == NavTab::Search {
            // Its panel is created on first show; start on Files instead of creating it on
            // the startup path.
            self.nav_tab = NavTab::Files;
        }
        if let Some(root) = self.root.clone() {
            self.file_tree
                .update(cx, |t, cx| t.restore_expanded(&root, expand, cx));
        }
        cx.notify();
    }

    /// A folder opened after startup: restore its saved tabs and layout (read off the UI
    /// thread) if no tab is open.
    pub(super) fn restore_saved(
        &mut self,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let r = root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let saved = cx
                .background_executor()
                .spawn(async move { Session::load_for(&r) })
                .await;
            let Some(saved) = saved else { return };
            this.update_in(cx, |this, window, cx| {
                if this.root.as_ref() != Some(&root) || !this.editors.read(cx).is_empty() {
                    return;
                }
                this.apply_layout(&saved.layout, cx);
                let tabs: Vec<PathBuf> = saved
                    .tabs
                    .into_iter()
                    .filter(|t| t.starts_with(&root))
                    .collect();
                if tabs.is_empty() {
                    return;
                }
                log::info!("restoring {} tab(s) of {}", tabs.len(), root.display());
                let active = saved.active.filter(|a| tabs.contains(a));
                this.editors.update(cx, |e, cx| {
                    e.set_restore_views(saved.views);
                    // A file outside the folder drops the layout (one group).
                    e.set_restore_groups(&saved.layout, saved.entries);
                    e.restore(tabs, active, None, window, cx);
                });
            })
            .ok();
        })
        .detach();
    }
}

/// Whether a startup restore of `tabs` in `root` gets the session's editor groups: only when
/// `tabs` are the session's own (those in the folder, in order). Files named on the command
/// line replace the session's tabs (B-06), and the saved layout would show them half-placed:
/// a split of the wrong files, a pin on a file that was not pinned (ADR 0953).
pub(super) fn groups_apply(session_tabs: &[PathBuf], root: &Path, tabs: &[PathBuf]) -> bool {
    session_tabs
        .iter()
        .filter(|t| t.starts_with(root))
        .eq(tabs.iter())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::groups_apply;

    #[test]
    fn saved_groups_only_for_the_saved_tabs() {
        let root = Path::new("/p");
        let saved: Vec<PathBuf> = ["/p/a.ex", "/elsewhere/x.ex", "/p/b.ex"]
            .iter()
            .map(PathBuf::from)
            .collect();
        // The session's own tabs (outside the folder dropped, as `restore_plan` does).
        let own = vec![PathBuf::from("/p/a.ex"), PathBuf::from("/p/b.ex")];
        assert!(groups_apply(&saved, root, &own));
        // A file named on the command line instead: one group.
        assert!(!groups_apply(&saved, root, &[PathBuf::from("/p/a.ex")]));
        assert!(!groups_apply(&saved, root, &[PathBuf::from("/p/c.ex")]));
        // No session tabs and none restored: nothing to place either way.
        assert!(groups_apply(&[], root, &[]));
    }
}
