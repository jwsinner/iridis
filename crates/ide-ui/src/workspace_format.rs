//! Formatting (C-07, spec ED-05; ADRs 0360–0363): Format Document, Format Selection and
//! opt-in format on save, trusted folders only (G9: an untrusted folder runs nothing, so
//! nothing formats).
//!
//! **Where.** Expert first when it can take the request (ready, advertises formatting, has
//! the buffer's version): its answer for a small file takes a couple of milliseconds. The
//! `mix format` runner (`ide_mix::format`, ~0.4 s, a BEAM boot) is the fallback: when
//! Expert is not running or not ready, answers `null` (engine not up yet, or the formatter
//! raised: then the runner reports the error precisely) or fails, and as a hedge when Expert
//! has not answered within [`HEDGE`] (Expert diffs by lines in Elixir: 6 s for a 10k-line
//! file whose every line changes, where the runner takes 0.55 s). The first text wins.
//!
//! **Applying.** The formatted text is diffed against the buffer off the UI thread
//! (`ide_doc::Reformat`) and applied as one minimal editor edit, only if the buffer is still
//! at the version that was formatted; cursors follow the code. A failure changes nothing.
//!
//! **On save** (Ctrl+S, setting off by default): format, apply, then save, so the file on
//! disk is the formatted text and the save's consumers (stale tests on save, re-probe, Git)
//! run once, on that text. If formatting fails or takes longer than [`ON_SAVE_DEADLINE`],
//! the buffer is saved as it is and the notice says why. A file the project's
//! `.formatter.exs` `inputs` leave out (vendored, generated, `inputs: []`) is saved as it is
//! (ADR 1086); Format Document still formats it, as `mix format <file>` does.

use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::Button;
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _};
use gpui_kit::*;
use ide_doc::Reformat;
use ide_lsp::{FormatOptions, LspError};
use ide_mix::format::{FormatError, Formatted};

use super::Workspace;
use crate::services::supervisor;

/// Expert's answer time after which the `mix format` runner starts too (the first text
/// wins). Expert answers in 1-3 ms for a small file and ~0.2 s for a 10k-line file with a
/// few lines to change; past a second it is in its slow line diff.
pub const HEDGE: Duration = Duration::from_secs(1);

/// Longest a save waits for its formatting before it saves the buffer as it is.
pub const ON_SAVE_DEADLINE: Duration = Duration::from_secs(5);

/// The workspace's formatting state.
#[derive(Default)]
pub(super) struct FormatUi {
    /// Format on save (persisted; read off the UI thread at startup).
    on_save: bool,
    /// The format in flight (a new one replaces it).
    task: Option<Task<()>>,
    /// The last failure's title and full output, for "Show Formatter Output".
    last_output: Option<(SharedString, SharedString)>,
    /// The language-client generation in which Expert has formatted: its engine is up, so a
    /// `null` answer means the formatter raised (the file does not parse).
    expert_ok: Option<u64>,
    /// Format on save's outcome for the save it started: it replaces that save's own
    /// "Saved …" notice, so the user still reads why a file was saved unformatted.
    save_note: Option<(PathBuf, SharedString)>,
    /// Set when that save lands: the next editor notice (its "Saved …") becomes this.
    next_notice: Option<SharedString>,
    /// The file the format in flight saves when it ends (format on save). A new format
    /// replaces the task, so it saves this file first: a Ctrl+S is never lost.
    pending_save: Option<PathBuf>,
}

/// Where a formatted text came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Expert,
    Mix,
}

impl Route {
    fn label(self) -> &'static str {
        match self {
            Route::Expert => "Expert",
            Route::Mix => "mix format",
        }
    }
}

enum Msg {
    /// On save: the project's `.formatter.exs` (this one) leaves the file out.
    Excluded(PathBuf),
    Expert(Result<Option<String>, LspError>),
    Hedge,
    Mix(Result<Formatted, FormatError>),
    Deadline,
}

/// Why nothing was applied.
enum Failure {
    /// The buffer changed while formatting (nothing to report but that).
    Changed,
    /// The formatter failed: one line, and the full output if there is one.
    Error(String, String),
    /// On save: the project's `.formatter.exs` (this one) leaves the file out of `inputs`.
    Excluded(PathBuf),
}

/// The `.formatter.exs` that leaves `file` out of what `mix format` formats, if one does
/// (ADR 1086). Computed inputs (only running them would tell) format as before.
fn excluded_by(root: &std::path::Path, file: &std::path::Path) -> Option<PathBuf> {
    use ide_mix::format::inputs::{Verdict, check};
    let dir = ide_mix::format::project_dir(root, file)?;
    match check(&dir, file) {
        Verdict::Excluded(f) => Some(f),
        Verdict::Included => None,
        Verdict::Unknown(why) => {
            log::debug!(
                "format on save: inputs of {} not read: {why}",
                file.display()
            );
            None
        }
    }
}

impl Workspace {
    /// Reads the format-on-save and completion-key settings off the UI thread (startup).
    pub(super) fn format_init(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |this, cx| {
            let s = cx
                .background_executor()
                .spawn(async move { crate::settings::Settings::load() })
                .await;
            this.update(cx, |this, cx| {
                this.format.on_save = s.format_on_save;
                this.editors.update(cx, |e, cx| {
                    e.set_completion_accept(s.completion_accept);
                    e.set_toggles(s.toggles, cx);
                });
                // Only when on: a first-run answer given meanwhile is not undone.
                if s.vim {
                    cx.set_global(crate::editor::VimSetting(true));
                }
            })
            .ok();
        });
        // Detached, not in `self.tasks`: `open_folder` (called right after this at startup)
        // drops those, which cancelled the read before it ran (DBG-09 found it).
        task.detach();
    }

    /// Sets the keys that insert a completion (persisted; ADR 0590).
    pub(super) fn set_completion_accept(
        &mut self,
        accept: crate::settings::CompletionAccept,
        cx: &mut Context<Self>,
    ) {
        self.editors
            .update(cx, |e, _| e.set_completion_accept(accept));
        cx.background_executor()
            .spawn(
                async move { crate::settings::Settings::update(|s| s.completion_accept = accept) },
            )
            .detach();
        self.notice(format!("Completions insert with {}", accept.label()), cx);
    }

    /// Toggle Vim Mode (the palette): turns it on or off and saves `editor.vim`.
    pub(super) fn toggle_vim(&mut self, cx: &mut Context<Self>) {
        let on = !cx
            .try_global::<crate::editor::VimSetting>()
            .is_some_and(|v| v.0);
        set_vim_setting(on, cx);
        self.notice(
            if on {
                "Vim mode on (Esc for normal mode; Toggle Vim Mode turns it off)"
            } else {
                "Vim mode off"
            },
            cx,
        );
    }

    /// Format Document (`selection` false) or Format Selection.
    pub(super) fn format_command(
        &mut self,
        selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.start_format(selection, None, window, cx);
    }

    /// Save (Ctrl+S): with format on save on, in a trusted folder, for an Elixir or HEEx
    /// file, format first and save the formatted text; otherwise save at once.
    pub(super) fn save_command(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.editors.read(cx).active_formattable();
        match path {
            Some(p) if self.format.on_save && self.services.read(cx).trusted() => {
                self.start_format(false, Some(p), window, cx)
            }
            _ => self.editors.update(cx, |e, cx| e.save_active(window, cx)),
        }
    }

    /// Turns format on save on or off (persisted).
    pub(super) fn toggle_format_on_save(&mut self, cx: &mut Context<Self>) {
        let on = !self.format.on_save;
        self.format.on_save = on;
        cx.background_executor()
            .spawn(async move { crate::settings::Settings::update(|s| s.format_on_save = on) })
            .detach();
        let msg = match (on, self.services.read(cx).trusted()) {
            (true, true) => "Format on save: on (Elixir and HEEx files)",
            (true, false) => "Format on save: on (applies once the folder is trusted)",
            (false, _) => "Format on save: off",
        };
        self.notice(msg, cx);
    }

    /// A save landed: if format on save started it, its outcome replaces the "Saved …"
    /// notice that follows.
    pub(super) fn format_saved(&mut self, path: &std::path::Path) {
        if let Some((p, msg)) = self.format.save_note.take()
            && p == path
        {
            self.format.next_notice = Some(msg);
        }
    }

    /// The notice to show for an editor notice (see `format_saved`).
    pub(super) fn format_notice(&mut self, msg: &SharedString) -> SharedString {
        self.format
            .next_notice
            .take()
            .unwrap_or_else(|| msg.clone())
    }

    fn notice(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.status.update(cx, |s, cx| s.notice(msg, cx));
    }

    /// Formats the active document (or its selection); with `save`, then saves that file
    /// whatever the outcome.
    fn start_format(
        &mut self,
        selection: bool,
        save: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let t_start = Instant::now();
        // A note left by a save that never landed (a conflict) must not label a later one.
        self.format.save_note = None;
        self.format.next_notice = None;
        if let Some(p) = self.format.pending_save.take()
            && save.as_ref() != Some(&p)
        {
            self.format.task = None;
            self.editors.update(cx, |e, cx| e.save_path(&p, window, cx));
        }
        let ctx = self.services.read(cx).mix_context();
        let (token, toolchain) = match ctx {
            Ok(c) => c,
            Err(why) => {
                match save {
                    Some(p) => self.editors.update(cx, |e, cx| e.save_path(&p, window, cx)),
                    None => self.notice(format!("Not formatted: {why}"), cx),
                }
                return;
            }
        };
        let target = match self
            .editors
            .update(cx, |e, cx| e.format_target(selection, cx))
        {
            Ok(t) => t,
            Err(why) => {
                match save {
                    Some(p) => self.editors.update(cx, |e, cx| e.save_path(&p, window, cx)),
                    None => self.notice(why, cx),
                }
                return;
            }
        };
        let client = self.services.read(cx).client();
        let generation = client.borrow().generation();
        let expert_rx = target.expert.and_then(|v| {
            let mut c = client.borrow_mut();
            let p = c
                .session()?
                .format(&target.path, v, FormatOptions::default());
            Some(c.track(p))
        });
        let engine_up = self.format.expert_ok == Some(generation);
        let explicit = save.is_none();
        let path = target.path.clone();
        let version = target.version;
        let selection = target.selection.clone();
        let newline = target.newline;
        let rope = target.rope;
        let name: SharedString = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into();
        let prep = t_start.elapsed();
        self.format.pending_save = save.clone();

        self.format.task = Some(cx.spawn_in(window, async move |this, cx| {
            let bg = cx.background_executor().clone();
            // On save, a file the project's `.formatter.exs` `inputs` leave out is saved as
            // it is (ELS-02, ADR 1086): a parse of small files, beside the copy.
            let inputs_of = (!explicit).then(|| (token.root().to_owned(), path.clone()));
            let (old, excluded) = bg
                .spawn(async move {
                    let mut s = String::with_capacity(rope.len());
                    for c in rope.chunks() {
                        s.push_str(c);
                    }
                    (s, inputs_of.and_then(|(root, file)| excluded_by(&root, &file)))
                })
                .await;
            let old: Arc<String> = Arc::new(old);
            let (tx, rx) = async_channel::unbounded::<Msg>();
            let t_asked = Instant::now();
            let start_mix = |tx: async_channel::Sender<Msg>| {
                let (token, toolchain, path, text) =
                    (token.clone(), toolchain.clone(), path.clone(), (*old).clone());
                let limit = if explicit {
                    ide_mix::format::TIMEOUT
                } else {
                    ON_SAVE_DEADLINE
                };
                std::thread::spawn(move || {
                    let r = ide_mix::format::mix_format(
                        &supervisor(),
                        &token,
                        &toolchain,
                        &path,
                        text,
                        limit,
                    );
                    let _ = tx.send_blocking(Msg::Mix(r));
                });
            };
            let mut expert_pending = false;
            let mut mix_started = false;
            // Dropped when the outcome is known: that drops Expert's ticket, which cancels
            // its request if it is still running (`Client::track`), and the timers.
            let mut waiting: Vec<Task<()>> = Vec::new();
            if let Some(f) = excluded {
                let _ = tx.try_send(Msg::Excluded(f));
            } else if let Some(erx) = expert_rx {
                expert_pending = true;
                let t = tx.clone();
                waiting.push(bg.spawn(async move {
                    if let Ok(r) = erx.recv().await {
                        let _ = t.send(Msg::Expert(r)).await;
                    }
                }));
                let t = tx.clone();
                let timer = bg.timer(HEDGE);
                waiting.push(bg.spawn(async move {
                    timer.await;
                    let _ = t.send(Msg::Hedge).await;
                }));
            } else {
                mix_started = true;
                start_mix(tx.clone());
            }
            if !explicit {
                let t = tx.clone();
                let timer = bg.timer(ON_SAVE_DEADLINE);
                waiting.push(bg.spawn(async move {
                    timer.await;
                    let _ = t.send(Msg::Deadline).await;
                }));
            }
            // The first formatted text wins; errors wait for the other formatter if it may
            // still answer.
            let mut mix_error: Option<FormatError> = None;
            let mut expert_error: Option<String> = None;
            let outcome: Result<(Route, String), Failure> = loop {
                let Ok(msg) = rx.recv().await else {
                    break Err(Failure::Error("no formatter answered".into(), String::new()));
                };
                match msg {
                    Msg::Excluded(f) => break Err(Failure::Excluded(f)),
                    Msg::Expert(Ok(Some(text))) => break Ok((Route::Expert, text)),
                    Msg::Expert(Err(LspError::Stale)) => break Err(Failure::Changed),
                    Msg::Expert(r) => {
                        expert_pending = false;
                        if let Err(e) = &r {
                            expert_error = Some(e.to_string());
                        }
                        // `null` from an engine known to be up: the formatter raised. On
                        // save, say so at once (Problems shows Expert's parse error)
                        // rather than wait for the runner to boot.
                        if matches!(r, Ok(None)) && engine_up && !explicit && !mix_started {
                            break Err(Failure::Error(
                                "Expert could not format the file (does it parse? see Problems)"
                                    .into(),
                                String::new(),
                            ));
                        }
                        if let Some(e) = mix_error.take() {
                            break Err(Failure::Error(e.to_string(), e.output().to_owned()));
                        }
                        if !mix_started {
                            mix_started = true;
                            start_mix(tx.clone());
                        }
                    }
                    Msg::Hedge => {
                        if expert_pending && !mix_started {
                            mix_started = true;
                            start_mix(tx.clone());
                        }
                    }
                    Msg::Mix(Ok(f)) => break Ok((Route::Mix, f.text)),
                    Msg::Mix(Err(e)) => {
                        if expert_pending {
                            mix_error = Some(e);
                        } else {
                            break Err(Failure::Error(e.to_string(), e.output().to_owned()));
                        }
                    }
                    Msg::Deadline => {
                        break Err(Failure::Error(
                            format!(
                                "formatting took longer than {} s",
                                ON_SAVE_DEADLINE.as_secs()
                            ),
                            expert_error.clone().unwrap_or_default(),
                        ));
                    }
                }
            };
            let answered = t_asked.elapsed();
            drop(waiting);
            drop(rx); // a late runner answer has nowhere to go
            let t_answer = Instant::now();
            let mut planning = Duration::ZERO;

            let planned = match outcome {
                Ok((route, text)) => {
                    let old = old.clone();
                    let sel = selection.clone();
                    let (plan, took) = bg
                        .spawn(async move {
                            let t = Instant::now();
                            let text = ide_doc::reformat::with_line_ending(&text, newline)
                                .unwrap_or(text);
                            (Reformat::plan(&old, &text, sel), t.elapsed())
                        })
                        .await;
                    planning = took;
                    Ok((route, plan))
                }
                Err(f) => Err(f),
            };
            this.update_in(cx, |this, window, cx| {
                let msg: SharedString = match planned {
                    Ok((route, None)) => {
                        if route == Route::Expert {
                            this.format.expert_ok = Some(generation);
                        }
                        if explicit {
                            format!("{name} is already formatted ({})", route.label()).into()
                        } else {
                            SharedString::default()
                        }
                    }
                    Ok((route, Some(plan))) => {
                        if route == Route::Expert {
                            this.format.expert_ok = Some(generation);
                        }
                        let t_apply = Instant::now();
                        let applied = this.editors.update(cx, |e, cx| {
                            e.apply_reformat(&path, version, &plan, &old, window, cx)
                        });
                        let apply = t_apply.elapsed();
                        let ide = prep + t_answer.elapsed();
                        log::info!(
                            "format {}: {} in {:.1} ms (IDE {:.1} ms: plan {:.1} ms, editor {:.1} ms), {} hunk(s), {} line(s) compared",
                            path.display(),
                            route.label(),
                            answered.as_secs_f64() * 1e3,
                            ide.as_secs_f64() * 1e3,
                            planning.as_secs_f64() * 1e3,
                            apply.as_secs_f64() * 1e3,
                            plan.hunks(),
                            plan.compared_lines()
                        );
                        match applied {
                            Ok(a) => {
                                let what = if selection.is_some() {
                                    "the selection"
                                } else {
                                    "the file"
                                };
                                let s = if a.hunks == 1 { "" } else { "s" };
                                if explicit {
                                    format!(
                                        "Formatted {what} ({} change{s}, {})",
                                        a.hunks,
                                        route.label()
                                    )
                                } else {
                                    format!(
                                        "Saved {name}, formatted ({} change{s}, {})",
                                        a.hunks,
                                        route.label()
                                    )
                                }
                                .into()
                            }
                            Err(why) => why,
                        }
                    }
                    Err(Failure::Changed) => {
                        "Not formatted: the file changed while it was being formatted".into()
                    }
                    Err(Failure::Excluded(f)) => {
                        let f = f.file_name().map_or_else(
                            || f.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        format!("Saved {name}, not formatted: {f} leaves it out of its inputs")
                            .into()
                    }
                    Err(Failure::Error(line, output)) => {
                        let has_output = !output.trim().is_empty();
                        this.format.last_output = Some((
                            format!("Formatting {name} failed").into(),
                            if has_output { output } else { line.clone() }.into(),
                        ));
                        let hint = if has_output {
                            " (Show Formatter Output)"
                        } else {
                            ""
                        };
                        if explicit {
                            format!("Not formatted: {line}{hint}").into()
                        } else {
                            format!("Saved without formatting: {line}{hint}").into()
                        }
                    }
                };
                this.format.pending_save = None;
                match &save {
                    Some(p) => {
                        this.format.save_note =
                            (!msg.is_empty()).then(|| (p.clone(), msg.clone()));
                        // After this effect cycle: the document adopts the formatted text
                        // from the editor's edit event, which is delivered then; saving now
                        // would write the text from before the format.
                        let p = p.clone();
                        cx.defer_in(window, move |this, window, cx| {
                            this.editors.update(cx, |e, cx| e.save_path(&p, window, cx))
                        });
                    }
                    None if !msg.is_empty() => this.notice(msg, cx),
                    None => {}
                }
            })
            .ok();
        }));
    }

    /// The last formatting failure's full output in a dialog.
    pub(super) fn show_formatter_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((title, output)) = self.format.last_output.clone() else {
            self.notice("No formatter output: the last format did not fail", cx);
            return;
        };
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (border, mono) = (theme.border, theme.mono_font_family.clone());
            dialog
                .title(title.clone())
                .w(px(720.))
                .child(
                    div()
                        .id("formatter-output")
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .p_2()
                        .rounded(radius::MD)
                        .border_1()
                        .border_color(border)
                        .font_family(mono)
                        .text_small()
                        .whitespace_normal()
                        .child(output.clone()),
                )
                .footer(
                    DialogFooter::new().child(
                        Button::new("formatter-output-close")
                            .label("Close")
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }
}

/// Sets Vim mode on or off now and saves it as `editor.vim` (the palette toggle and the
/// first-run sheet).
pub fn set_vim_setting(on: bool, cx: &mut App) {
    cx.set_global(crate::editor::VimSetting(on));
    cx.background_executor()
        .spawn(async move { crate::settings::Settings::update(|s| s.vim = on) })
        .detach();
}
