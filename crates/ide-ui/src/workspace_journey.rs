//! The workspace's side of the journey probe (F-03a; ADR 0620; [`crate::journey`]): every
//! 250 ms, with `IRIDIS_JOURNEY_STATE` set, a snapshot of the window's state built from
//! cheap reads on the UI thread (no locks held across views, the active text only when it
//! is under 256 KiB), written by a background task when it differs from the last one.

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use super::{Aux, Workspace};

/// The active text is reported in full up to this size (journeys compare it), else only its
/// length.
const TEXT_LIMIT: usize = 256 << 10;

/// Driver commands run so far and the last failure (ADR 1170).
#[cfg(feature = "driver")]
static DRIVER_CMDS: std::sync::Mutex<(u64, Option<String>)> = std::sync::Mutex::new((0, None));

impl Workspace {
    /// Starts the probe loop when `IRIDIS_JOURNEY_STATE` is set (from `Workspace::new`).
    pub(super) fn start_journey_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !crate::journey::active() {
            return;
        }
        log::info!(
            "journey: probe writing {}",
            crate::journey::path().map_or_else(String::new, |p| p.display().to_string())
        );
        // Detached (opening a folder drops the workspace's tasks); it ends with the window.
        cx.spawn_in(window, async move |this, cx| {
            let mut last = String::new();
            let mut seq = 0u64;
            let mut written = std::time::Instant::now();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let Ok(snap) = this.update_in(cx, |this, window, cx| {
                    #[cfg(feature = "driver")]
                    this.journey_commands(window, cx);
                    this.journey_snapshot(window, cx)
                }) else {
                    return;
                };
                let body = snap.to_string();
                // Unchanged: rewritten every few seconds anyway, for `usage` (the soak reads
                // the live heap from it).
                if body == last && written.elapsed() < Duration::from_secs(5) {
                    continue;
                }
                written = std::time::Instant::now();
                seq += 1;
                let mut full = snap;
                full["seq"] = seq.into();
                full["usage"] = crate::journey::self_usage();
                let json = full.to_string();
                last = body;
                cx.background_executor()
                    .spawn(async move { crate::journey::write(&json) })
                    .await;
            }
        })
        .detach();
    }

    /// Runs the harness's driver commands ([`crate::journey::take_commands`]; ADR 1170).
    #[cfg(feature = "driver")]
    fn journey_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for line in crate::journey::take_commands() {
            let r = self.journey_command(&line, window, cx);
            log::info!("journey: driver command {line:?}: {r:?}");
            let mut d = DRIVER_CMDS.lock().unwrap_or_else(|e| e.into_inner());
            d.0 += 1;
            if let Err(e) = r {
                d.1 = Some(format!("{line}: {e}"));
            }
        }
    }

    #[cfg(feature = "driver")]
    fn journey_command(
        &mut self,
        line: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            // The gutter's Debug on the test marker of the cursor's line (DBG-08).
            (Some("debug-test-at-cursor"), None) => {
                let (path, line) = self
                    .editors
                    .read(cx)
                    .cursor_line(cx)
                    .ok_or("no active editor")?;
                self.gutter_debug(path, line.saturating_sub(1) as usize, window, cx);
                Ok(())
            }
            // A terminal tab's ×.
            (Some("close-terminal"), Some(id)) => {
                let id: u64 = id.parse().map_err(|_| format!("bad tab id {id:?}"))?;
                if self.terminal.panel.update(cx, |p, cx| p.close_id(id, cx)) {
                    Ok(())
                } else {
                    Err(format!("no terminal tab {id}"))
                }
            }
            // The view in the editor area's close (the runtime view, a diff).
            (Some("close-view"), None) => {
                self.close_aux(window, cx);
                Ok(())
            }
            // Open Folder's answer from the system's folder picker, which the driver cannot
            // reach: what the picker's choice does (ADR 1250).
            (Some("open-folder"), Some(path)) => {
                let path = crate::paths::canonical(std::path::Path::new(path));
                self.open_folder_asking(path, None, None, window, cx);
                Ok(())
            }
            _ => Err("unknown driver command".into()),
        }
    }

    fn journey_snapshot(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> serde_json::Value {
        let dialog = window.has_active_dialog(cx);
        // Where keyboard input goes (ADR 0623's bugs showed as keys going nowhere).
        let focus = match window.focused(cx) {
            None => "none",
            Some(f) if !f.is_rendered(window) => "unrendered",
            Some(f) => {
                let editor = self
                    .editors
                    .read(cx)
                    .active()
                    .map(|t| t.state.read(cx).focus_handle(cx));
                if editor.is_some_and(|e| e.contains_focused(window, cx)) {
                    "editor"
                } else if self.file_tree.read(cx).focus_handle().is_focused(window) {
                    "files"
                } else if f == self.focus {
                    "workspace"
                } else if self.focus.contains_focused(window, cx) {
                    "in-workspace"
                } else {
                    "outside-workspace"
                }
            }
        };
        let editors = self.editors.read(cx);
        let tabs: Vec<serde_json::Value> = editors
            .journey_tabs()
            .into_iter()
            .map(|(p, dirty)| serde_json::json!({ "path": p, "dirty": dirty }))
            .collect();
        let parked: Vec<serde_json::Value> = editors
            .parked_tabs()
            .into_iter()
            .map(|(p, dirty)| serde_json::json!({ "path": p, "dirty": dirty }))
            .collect();
        let active = editors.active().map(|t| {
            let text = editors.text_of(&t.path).unwrap_or_default();
            let cursor = editors.cursor_line(cx).map(|(_, l)| l);
            let col = t.state.read(cx).cursor_position().character;
            serde_json::json!({
                "path": t.path,
                "dirty": t.dirty,
                "len": text.len(),
                "text": (text.len() <= TEXT_LIMIT).then_some(text),
                "cursor_line": cursor,
                "cursor_col": col,
                "deleted_on_disk": editors.active_disk_flags().is_some_and(|f| f.0),
                "conflict": editors.active_disk_flags().is_some_and(|f| f.1),
            })
        });
        let (in_flight, peak, started) = crate::editor::disk_reads_in_flight();
        let disk_reads = serde_json::json!({
            "in_flight": in_flight,
            "peak": peak,
            "started": started,
        });
        let aux = self.aux.as_ref().map(|a| match a {
            Aux::Diff { .. } => "diff",
            Aux::Package { .. } => "package",
            Aux::Remove { .. } => "remove",
            Aux::Runtime { .. } => "runtime",
            Aux::Toolchain { .. } => "toolchain",
            Aux::Fetch { .. } => "fetch",
            Aux::NewProject { .. } => "new_project",
            Aux::Generate { .. } => "generate",
            Aux::Refactor { .. } => "refactor",
            Aux::Diagnostics { .. } => "diagnostics",
            Aux::Readable { .. } => "readable",
            Aux::Phoenix { .. } => "phoenix",
            Aux::FixPreview { .. } => "fix_preview",
        });
        let reload = self
            .runtime
            .service
            .read(cx)
            .slot
            .as_ref()
            .and_then(|s| self.iterate_badge(s.serial));
        let rt = self.runtime.service.read(cx);
        let run = rt.slot.as_ref().map(|s| {
            serde_json::json!({
                "serial": s.serial,
                "reload": reload,
                "command": s.command.as_ref(),
                "state": format!("{:?}", s.status.state),
                "alive": s.alive(),
                "attached": s.attached(),
                "waiting_for_app": s.waiting_for_app,
                "remaining": s.remaining,
                "stop_error": s.stop_error.as_ref().map(|e| e.to_string()),
            })
        });
        let runtime = serde_json::json!({
            "starting": rt.starting.map(|k| k.label()),
            "run": run,
            "tree_rows": rt.tree.rows.len(),
            "tree_error": rt.tree.error.as_ref().map(|e| e.to_string()),
        });
        let procs: Vec<serde_json::Value> = crate::services::supervisor()
            .audit()
            .iter()
            .filter(|r| matches!(r.state, ide_proc::JobState::Running))
            .map(|r| {
                let argv: Vec<String> = r
                    .argv
                    .iter()
                    .take(4)
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                serde_json::json!({ "pid": r.pid, "argv": argv })
            })
            .collect();
        let search = self.search.as_ref().map(|(p, _)| {
            let (files, lines) = p.read(cx).journey_counts();
            serde_json::json!({ "files": files, "lines": lines })
        });
        // Hardening batch B (ADR 0950): the alpha features' views, as a user reads them.
        let groups = editors.journey_groups(cx);
        let blame = editors.journey_blame();
        let problems = self.lsp_ui.problems.read(cx).journey_json();
        let suspect = self.suspect_ui.journey_json(cx);
        let console = self.runtime.console.read(cx);
        let recompile_banner = console.failed_text().map(str::to_owned);
        let console_raw = console.readable().read(cx).is_raw();
        let console_model = console.readable().read(cx).model().clone();
        let console_readable = crate::readable::model::lock(&console_model).journey_json();
        let run_dock = self
            .tests_ui
            .dock
            .read(cx)
            .readable_model(cx)
            .map(|m| crate::readable::model::lock(&m).journey_json());
        let view = match &self.aux {
            Some(Aux::Readable { view, title, .. }) => {
                let m = view.read(cx).model().clone();
                let r = crate::readable::model::lock(&m).journey_json();
                Some(serde_json::json!({ "readable": r, "title": title.as_ref() }))
            }
            Some(Aux::Phoenix { view }) => Some(view.read(cx).journey_json()),
            Some(Aux::FixPreview { view, .. }) => Some(view.read(cx).journey_json()),
            Some(Aux::Runtime { view, .. }) => Some(view.read(cx).journey_graph(cx)),
            _ => None,
        };
        let changes = self.git.changes.read(cx).journey_json(cx);
        // The soak's terminals and debugger (ADR 1170).
        let terminal_focused = self
            .terminal
            .panel
            .read(cx)
            .focus_target(cx)
            .contains_focused(window, cx);
        let terminal = self.terminal.panel.read(cx).journey_json(terminal_focused);
        let console_term_focused = self.runtime.console.read(cx).term_focused(window, cx);
        let debug = {
            let d = self.debug.service.read(cx);
            let snap = &d.snap;
            serde_json::json!({
                "state": match &snap.state {
                    ide_debug::model::LinkState::Attached { .. } => "attached".to_owned(),
                    other => format!("{other:?}").to_lowercase(),
                },
                "breakpoints": snap.breakpoints.len(),
                "paused": snap.paused.len(),
                "stepping": snap.stepping.len(),
                "execution": d.execution().map(|(f, l)| format!("{}:{l}", f.display())),
                "test_run": d.test_run.as_ref().map(|t| t.to_string()),
                "test_active": self.debug.test.active(),
            })
        };
        #[cfg(feature = "driver")]
        let driver_cmds = {
            let d = DRIVER_CMDS.lock().unwrap_or_else(|e| e.into_inner());
            serde_json::json!({ "done": d.0, "error": d.1 })
        };
        #[cfg(not(feature = "driver"))]
        let driver_cmds = serde_json::Value::Null;
        let test_results = self.tests_ui.results.read(cx).journey_json();
        let tests = self.tests_ui.service.read(cx);
        serde_json::json!({
            "groups": groups,
            "blame": blame,
            "problems": problems,
            "suspect": suspect,
            "test_results": test_results,
            "recompile_banner": recompile_banner,
            "console_readable": console_readable,
            "console_raw": console_raw,
            "run_dock": run_dock,
            "view": view,
            "changes": changes,
            "terminal": terminal,
            "console_term_focused": console_term_focused,
            "debug": debug,
            "driver_cmds": driver_cmds,
            "shown": crate::journey::shown_json(),
            "root": self.root,
            "trusted": self.trust_ui.trusted,
            "trust_dialog": self.trust_ui.dialog_open,
            "dialog": dialog,
            "status": self.status.read(cx).journey_json(),
            "tabs": tabs,
            // Tabs a Move to Trash closed, kept for its Undo (ADR 1092).
            "parked": parked,
            "trash_undoable": self.trash_undoable(),
            "tree_files": self.tree.as_ref().map(|t| t.file_count()),
            "active": active,
            "disk_reads": disk_reads,
            "aux": aux,
            "focus": focus,
            "tests_ready": tests.is_ready(),
            "tests_running": tests.active_run().is_some(),
            "tests_blocked": tests.blocked().map(|b| b.to_string()),
            "tests_queued": self.tests_queued(),
            "runtime": runtime,
            "search": search,
            "procs": procs,
            "notices": crate::journey::notices(),
            "ttw_s1": self.ttw.s1_marked,
        })
    }
}
