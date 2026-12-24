//! The TERMINAL panel and run configurations in the window (ticket C-06; ADRs 0410-0415),
//! and the stack-frame links of every output view (RUN dock, CONSOLE, terminals).
//!
//! - **Context.** Each folder change, trust change and toolchain resolution hands the panel
//!   the folder's token and trusted toolchain, and the link [`Roots`] (built off the UI
//!   thread: a `read_dir` of `apps/`, the toolchain's `lib` directories).
//! - **Lifetime.** Changing folders and quitting stop every terminal; revoking trust stops
//!   those started with it (an untrusted folder's shells were never the toolchain's).
//! - **Run configurations** are loaded from the app-data directory the first time they
//!   are needed, edited in a dialog, and saved off the UI thread without secret values; a
//!   run with secrets not yet entered this session asks for them first (ADR 0414).
//! - **Links** resolve off the UI thread; workspace files open for editing, dependency and
//!   toolchain sources read-only (ADR 0345's rule).

use crate::design::TypeScale as _;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, WindowExt as _};
use gpui_kit::*;
use ide_mix::run_config::{RunConfig, RunConfigs, file_for};
use ide_term::links::{self, Link, Origin, Roots, Target};

use super::Workspace;
use super::lsp_ui::Bottom;
use crate::terminal::TerminalEvent;
use crate::terminal::panel::{PanelContext, PanelEvent, TerminalPanel};
use crate::terminal::run_ui::{ConfigForm, SecretPrompt};

/// The workspace's terminal state.
pub(super) struct TerminalUi {
    pub panel: Entity<TerminalPanel>,
    /// Where links are looked up for the open folder.
    pub roots: Option<Arc<Roots>>,
    /// The open folder's run configurations and their file, once loaded.
    configs: Option<(PathBuf, RunConfigs)>,
    /// The configuration being edited.
    form: Option<Entity<ConfigForm>>,
    /// The secret values being asked for.
    prompt: Option<SecretPrompt>,
    /// Bumped per context change: late `Roots` of an older one are dropped.
    serial: u64,
    /// The `terminal.cat` perf driver ([`crate::perf::terminal_driver`]).
    driver: Driver,
    _subs: Vec<Subscription>,
}

#[derive(Default)]
enum Driver {
    #[default]
    Idle,
    /// The shell is starting.
    Waiting,
    /// `cat` runs (the subscription waits for the PTY to close).
    Running(std::time::Instant, #[allow(dead_code)] Subscription),
    Done,
}

impl TerminalUi {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Workspace>) -> TerminalUi {
        let panel = cx.new(TerminalPanel::new);
        let subs = vec![
            cx.subscribe_in(&panel, window, |this, _, ev: &PanelEvent, window, cx| {
                this.panel_event(ev, window, cx)
            }),
        ];
        TerminalUi {
            panel,
            roots: None,
            configs: None,
            form: None,
            prompt: None,
            serial: 0,
            driver: Driver::Idle,
            _subs: subs,
        }
    }
}

impl Workspace {
    fn panel_event(&mut self, ev: &PanelEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            PanelEvent::Open(t) => self.open_target(t, window, cx),
            PanelEvent::Notice(n) => self.status.update(cx, |s, cx| s.notice(n.clone(), cx)),
            PanelEvent::ShowConfigs => self.show_run_configs(window, cx),
            PanelEvent::Restart(name) => self.run_named(name.clone(), window, cx),
            PanelEvent::RunStarted {
                tab,
                reloader,
                mix_env,
            } => self.iterate_terminal_started(*tab, *reloader, mix_env.clone(), cx),
            PanelEvent::RunEnded(tab) => {
                self.iterate_untrack(crate::iterate::SessionKey::Terminal(*tab), cx)
            }
            PanelEvent::Recompile(tab) => {
                self.recompile(Some(crate::iterate::SessionKey::Terminal(*tab)), cx)
            }
            PanelEvent::TabAdded => {
                if self.lsp_ui.bottom == Some(Bottom::Terminal) {
                    let f = self.terminal.panel.read(cx).focus_target(cx);
                    window.focus(&f, cx);
                }
                if matches!(self.terminal.driver, Driver::Waiting) {
                    self.terminal_driver_run(cx);
                }
            }
        }
    }

    /// Shows the TERMINAL tab (a trusted folder's first shell starts with it) and focuses it.
    pub(super) fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = Some(Bottom::Terminal);
        self.terminal.panel.update(cx, |p, cx| p.ensure_shell(cx));
        let f = self.terminal.panel.read(cx).focus_target(cx);
        window.focus(&f, cx);
        cx.notify();
    }

    /// Ctrl+`: shows the terminal, or hides the panel when the terminal has focus.
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.lsp_ui.bottom == Some(Bottom::Terminal);
        let focused = self
            .terminal
            .panel
            .read(cx)
            .focus_target(cx)
            .contains_focused(window, cx);
        if shown && focused {
            self.lsp_ui.bottom = None;
            window.focus(&self.focus.clone(), cx);
            cx.notify();
        } else {
            self.show_terminal(window, cx);
        }
    }

    /// A new shell tab (in an untrusted folder too: the user asked; ADR 0415).
    pub(super) fn new_terminal(&mut self, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = Some(Bottom::Terminal);
        self.terminal.panel.update(cx, |p, cx| p.new_shell(cx));
        cx.notify();
    }

    /// The folder, its trust or its toolchain changed: new context for the terminals and
    /// new link roots (off the UI thread).
    pub(super) fn terminal_context_changed(&mut self, cx: &mut Context<Self>) {
        self.terminal.serial += 1;
        let serial = self.terminal.serial;
        let Some(root) = self.root.clone() else {
            self.terminal.roots = None;
            self.terminal
                .panel
                .update(cx, |p, cx| p.set_context(None, cx));
            self.runtime
                .console
                .update(cx, |c, cx| c.set_roots(None, cx));
            return;
        };
        let s = self.services.read(cx);
        let token = s.trust_token();
        let toolchain = s.trusted_toolchain();
        // Link roots may come from the static resolution in an untrusted folder: only paths
        // are read, nothing runs.
        let for_links = s.current_toolchain();
        let task = cx.background_spawn({
            let root = root.clone();
            async move {
                let app = std::fs::read_to_string(root.join("mix.exs"))
                    .ok()
                    .and_then(|t| crate::runtime_ui::project_app(&t));
                let tc = for_links.as_deref();
                let elixir = tc.and_then(|t| t.elixir.as_ref()).map(|t| t.path.clone());
                let erl = tc.and_then(|t| t.erl.as_ref()).map(|t| t.path.clone());
                Roots::for_project(
                    &root,
                    &root,
                    app.as_deref(),
                    elixir.as_deref(),
                    erl.as_deref(),
                )
            }
        });
        cx.spawn(async move |this, cx| {
            let roots = Arc::new(task.await);
            this.update(cx, |this, cx| {
                if this.terminal.serial != serial || this.root.as_ref() != Some(&root) {
                    return;
                }
                this.terminal.roots = Some(roots.clone());
                let ctx = PanelContext {
                    root,
                    token,
                    toolchain,
                    roots: roots.clone(),
                };
                this.terminal
                    .panel
                    .update(cx, |p, cx| p.set_context(Some(ctx), cx));
                this.runtime
                    .console
                    .update(cx, |c, cx| c.set_roots(Some(roots), cx));
                if crate::perf::terminal_driver().is_some()
                    && matches!(this.terminal.driver, Driver::Idle)
                {
                    this.terminal.driver = Driver::Waiting;
                    this.new_terminal(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// The driver's shell is up: `exec cat <file>`, then wait for the PTY to close.
    fn terminal_driver_run(&mut self, cx: &mut Context<Self>) {
        let (Some(file), Some(view)) = (
            crate::perf::terminal_driver(),
            self.terminal.panel.read(cx).active_view(),
        ) else {
            return;
        };
        let session = view.read(cx).session().clone();
        let _ = view.read(cx).frame_stats(true);
        let quoted = file.display().to_string().replace('\'', "'\\''");
        let line = format!("exec cat '{quoted}'\r");
        // UI-thread responsiveness during the flood: how late a 10 ms timer wakes on the
        // UI thread (a keystroke waits as long).
        let late: std::rc::Rc<std::cell::RefCell<Vec<u32>>> = Default::default();
        let probe = late.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let t = std::time::Instant::now();
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(10))
                    .await;
                let us = t.elapsed().as_micros().saturating_sub(10_000) as u32;
                let running = this
                    .update(cx, |this, _| {
                        matches!(this.terminal.driver, Driver::Running(..))
                    })
                    .unwrap_or(false);
                if !running {
                    break;
                }
                probe.borrow_mut().push(us);
            }
        })
        .detach();
        let sub = cx.subscribe(&view, move |this, view, ev: &TerminalEvent, cx| {
            if !matches!(ev, TerminalEvent::Ended) {
                return;
            }
            let Driver::Running(t0, _) = std::mem::replace(&mut this.terminal.driver, Driver::Done)
            else {
                return;
            };
            let secs = t0.elapsed().as_secs_f64();
            let bytes = view.read(cx).session().emu().lock().bytes_fed();
            let s = view.read(cx).frame_stats(false);
            let mut gaps = s.gaps_us.clone();
            gaps.sort_unstable();
            let pct = |p: usize| {
                gaps.get((gaps.len() * p / 100).min(gaps.len().saturating_sub(1)))
                    .map_or(0., |&g| f64::from(g) / 1e3)
            };
            let mut l = late.borrow().clone();
            l.sort_unstable();
            let lp = |p: usize| {
                l.get((l.len() * p / 100).min(l.len().saturating_sub(1)))
                    .map_or(0., |&g| f64::from(g) / 1e3)
            };
            log::info!(
                "perf: terminal.cat UI timer lateness p50 {:.1} p95 {:.1} p99 {:.1} max {:.1} ms ({} samples)",
                lp(50),
                lp(95),
                lp(99),
                l.last().map_or(0., |&g| f64::from(g) / 1e3),
                l.len()
            );
            log::info!(
                "perf: terminal.cat {bytes} B in {:.0} ms = {:.1} MB/s; frames {}, rows shaped {}, \
                 prepaint mean {:.0} µs max {} µs; gaps between frames p50 {:.1} p95 {:.1} max {:.1} ms",
                secs * 1e3,
                bytes as f64 / secs / 1e6,
                s.frames,
                s.shaped,
                s.prepaint_total_us as f64 / s.frames.max(1) as f64,
                s.prepaint_max_us,
                pct(50),
                pct(95),
                s.max_gap_us as f64 / 1e3,
            );
            crate::system_end::quit(cx);
        });
        self.terminal.driver = Driver::Running(std::time::Instant::now(), sub);
        session.send(line.into_bytes());
    }

    /// The folder changes (or the app quits): every terminal stops; the run
    /// configurations are the next folder's.
    pub(super) fn terminal_folder_closed(&mut self, cx: &mut Context<Self>) {
        self.terminal.panel.update(cx, |p, cx| {
            p.shutdown(false, cx);
            p.secrets = Default::default();
        });
        self.terminal.configs = None;
        self.terminal.form = None;
        self.terminal.prompt = None;
        self.terminal.roots = None;
    }

    /// Trust was revoked: the terminals started with it stop (ADR 0415).
    pub(super) fn terminal_trust_revoked(&mut self, cx: &mut Context<Self>) {
        self.terminal.panel.update(cx, |p, cx| p.shutdown(true, cx));
        self.terminal_context_changed(cx);
    }

    /// Opens a resolved link: workspace files for editing, the rest read-only.
    pub(super) fn open_target(&mut self, t: &Target, window: &mut Window, cx: &mut Context<Self>) {
        let line = Some(t.line.saturating_sub(1));
        self.aux = None;
        if t.read_only() {
            self.editors.update(cx, |e, cx| {
                e.open_read_only(t.path.clone(), line, window, cx)
            });
        } else {
            self.editors
                .update(cx, |e, cx| e.open(t.path.clone(), line, window, cx));
        }
        let msg: Option<SharedString> = match &t.origin {
            Origin::Workspace => None,
            Origin::Dependency(d) => Some(format!("Dependency source `{d}` (read-only)").into()),
            Origin::Toolchain(a) => Some(format!("Toolchain source `{a}` (read-only)").into()),
            Origin::Other => Some("Outside the project's sources (read-only)".into()),
        };
        if let Some(m) = msg {
            self.status.update(cx, |s, cx| s.notice(m, cx));
        }
    }

    /// A link clicked in pipe output (RUN dock, CONSOLE): resolve it off the UI thread,
    /// then open it.
    pub(super) fn open_link(
        &mut self,
        text: String,
        link: Link,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(roots) = self.terminal.roots.clone() else {
            self.status
                .update(cx, |s, cx| s.notice("Links need an open folder".into(), cx));
            return;
        };
        let task =
            cx.background_spawn(
                async move { links::resolve(&text, &link, &roots, &|p| p.is_file()) },
            );
        cx.spawn_in(window, async move |this, cx| {
            let t = task.await;
            this.update_in(cx, |this, window, cx| match t {
                Some(t) => this.open_target(&t, window, cx),
                None => this.status.update(cx, |s, cx| {
                    s.notice(
                        "No such file in the project, its dependencies or the toolchain".into(),
                        cx,
                    )
                }),
            })
            .ok();
        })
        .detach();
    }

    /// Runs `f` with the open folder's run configurations, loading them first (off the UI
    /// thread) if needed.
    fn with_configs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.terminal.configs.is_some() {
            f(self, window, cx);
            return;
        }
        let (Some(root), Some(data)) = (self.root.clone(), crate::paths::data_dir()) else {
            self.status.update(cx, |s, cx| {
                s.notice("Run configurations need an open folder".into(), cx)
            });
            return;
        };
        let file = file_for(&data, &root);
        let task = cx.background_spawn({
            let file = file.clone();
            async move { RunConfigs::load(&file, &root).map_err(|e| e.to_string()) }
        });
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            this.update_in(cx, |this, window, cx| {
                if this.root != root {
                    return;
                }
                let configs = match r {
                    Ok(c) => c,
                    Err(e) => {
                        log::warn!("run configurations: {e}");
                        this.status.update(cx, |s, cx| {
                            s.notice(format!("Run configurations: {e}").into(), cx)
                        });
                        RunConfigs::default()
                    }
                };
                this.terminal.configs = Some((file, configs));
                f(this, window, cx);
            })
            .ok();
        })
        .detach();
    }

    fn save_configs(&mut self, cx: &mut Context<Self>) {
        let (Some((file, configs)), Some(root)) = (&self.terminal.configs, self.root.clone())
        else {
            return;
        };
        let (file, configs) = (file.clone(), configs.clone());
        let task = cx.background_spawn(async move { configs.save(&file, &root) });
        cx.spawn(async move |this, cx| {
            if let Err(e) = task.await {
                log::warn!("run configurations: saving failed: {e}");
                this.update(cx, |this, cx| {
                    this.status.update(cx, |s, cx| {
                        s.notice(format!("Saving run configurations failed: {e}").into(), cx)
                    })
                })
                .ok();
            }
        })
        .detach();
    }

    /// "Run Configurations…": the list (Run, Edit, Delete, New).
    pub(super) fn show_run_configs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_configs(window, cx, |this, window, cx| {
            this.open_configs_dialog(window, cx)
        });
    }

    fn open_configs_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let trusted = self.services.read(cx).mix_context().err();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, fg, border) = (theme.muted_foreground, theme.foreground, theme.border);
            let mono = theme.mono_font_family.clone();
            let configs: Vec<(String, String, usize)> = weak
                .upgrade()
                .and_then(|w| {
                    w.read(cx).terminal.configs.as_ref().map(|(_, c)| {
                        c.configs
                            .iter()
                            .map(|c| {
                                (
                                    c.name.clone(),
                                    c.command.display(),
                                    c.secret_names().count(),
                                )
                            })
                            .collect()
                    })
                })
                .unwrap_or_default();
            let mut list = div().flex().flex_col().gap_1().text_ui();
            if configs.is_empty() {
                list = list.child(div().text_color(muted).child(
                    "No run configurations yet. A configuration is a Mix task, an IEx session \
                     or a program, with its directory and environment.",
                ));
            }
            for (i, (name, cmd, secrets)) in configs.into_iter().enumerate() {
                let (w1, w2, w3, w4) = (weak.clone(), weak.clone(), weak.clone(), weak.clone());
                let (n1, n2, n3, n4) = (name.clone(), name.clone(), name.clone(), name.clone());
                let detail = if secrets == 0 {
                    cmd
                } else {
                    format!(
                        "{cmd}  ·  {secrets} secret{}",
                        if secrets == 1 { "" } else { "s" }
                    )
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .py_1()
                        .border_b_1()
                        .border_color(border)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().text_color(fg).truncate().child(name))
                                .child(
                                    div()
                                        .text_small()
                                        .font_family(mono.clone())
                                        .text_color(muted)
                                        .truncate()
                                        .child(detail),
                                ),
                        )
                        .child(
                            Button::new(("cfg-run", i))
                                .label("Run")
                                .primary()
                                .disabled(trusted.is_some())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    w1.update(cx, |this, cx| {
                                        this.run_named(n1.clone(), window, cx)
                                    })
                                    .ok();
                                }),
                        )
                        .child(
                            // DBG-10: the same command with the debugger attached.
                            Button::new(("cfg-debug", i))
                                .label("Debug")
                                .outline()
                                .disabled(trusted.is_some())
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    w4.update(cx, |this, cx| {
                                        this.debug_named(n4.clone(), window, cx)
                                    })
                                    .ok();
                                }),
                        )
                        .child(
                            Button::new(("cfg-edit", i))
                                .label("Edit")
                                .outline()
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    w2.update(cx, |this, cx| {
                                        this.edit_config(Some(n2.clone()), window, cx)
                                    })
                                    .ok();
                                }),
                        )
                        .child(
                            Button::new(("cfg-delete", i))
                                .label("Delete")
                                .outline()
                                .on_click(move |_, window, cx| {
                                    w3.update(cx, |this, cx| {
                                        if let Some((_, c)) = this.terminal.configs.as_mut() {
                                            c.remove(&n3);
                                        }
                                        this.terminal
                                            .panel
                                            .update(cx, |p, _| p.secrets.forget(&n3));
                                        this.save_configs(cx);
                                        window.refresh();
                                    })
                                    .ok();
                                }),
                        ),
                );
            }
            let new = weak.clone();
            let mut body = div().flex().flex_col().gap_2().child(list);
            if let Some(why) = &trusted {
                body = body.child(div().text_small().text_color(muted).child(why.clone()));
            }
            dialog
                .title("Run Configurations")
                .w(px(620.))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("cfg-close")
                                .label("Close")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("cfg-new").label("New…").primary().on_click(
                            move |_, window, cx| {
                                window.close_dialog(cx);
                                new.update(cx, |this, cx| this.edit_config(None, window, cx))
                                    .ok();
                            },
                        )),
                )
        });
    }

    /// The editor dialog for the configuration called `name` (or a new one).
    fn edit_config(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = name.as_deref().and_then(|n| {
            self.terminal
                .configs
                .as_ref()
                .and_then(|(_, c)| c.get(n))
                .cloned()
        });
        let secrets = self.terminal.panel.read(cx).secrets.clone();
        let form = cx.new(|cx| ConfigForm::new(cfg.as_ref(), &secrets, window, cx));
        self.terminal.form = Some(form.clone());
        let weak = cx.entity().downgrade();
        let first = form.read(cx).first_field();
        let title = if cfg.is_some() {
            "Edit Run Configuration"
        } else {
            "New Run Configuration"
        };
        window.open_dialog(cx, move |dialog: Dialog, _, _| {
            let (save, back) = (weak.clone(), weak.clone());
            dialog.title(title).w(px(680.)).child(form.clone()).footer(
                DialogFooter::new()
                    .child(
                        Button::new("cfg-cancel")
                            .label("Cancel")
                            .outline()
                            .on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                back.update(cx, |this, cx| {
                                    this.terminal.form = None;
                                    this.open_configs_dialog(window, cx);
                                })
                                .ok();
                            }),
                    )
                    .child(Button::new("cfg-save").label("Save").primary().on_click(
                        move |_, window, cx| {
                            save.update(cx, |this, cx| this.save_form(window, cx)).ok();
                        },
                    )),
            )
        });
        first.update(cx, |s, cx| s.focus(window, cx));
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.terminal.form.clone() else {
            return;
        };
        let built = form.read(cx).build(cx);
        let (cfg, secrets) = match built {
            Ok(b) => b,
            Err(e) => {
                form.update(cx, |f, cx| f.set_error(e, cx));
                return;
            }
        };
        let replacing = form.read(cx).replacing.clone();
        let Some((_, configs)) = self.terminal.configs.as_mut() else {
            return;
        };
        if replacing.as_deref() != Some(cfg.name.as_str()) && configs.get(&cfg.name).is_some() {
            form.update(cx, |f, cx| {
                f.set_error(
                    format!("A configuration is already called `{}`", cfg.name).into(),
                    cx,
                )
            });
            return;
        }
        let name = cfg.name.clone();
        configs.upsert(replacing.as_deref(), cfg);
        self.terminal.panel.update(cx, |p, _| {
            if let Some(old) = replacing.as_deref().filter(|o| *o != name) {
                p.secrets.forget(old);
            }
            for (var, value) in secrets {
                p.secrets.set(&name, &var, value);
            }
        });
        self.save_configs(cx);
        self.terminal.form = None;
        window.close_dialog(cx);
        self.open_configs_dialog(window, cx);
    }

    /// Runs the configuration called `name`, asking for its missing secrets first.
    fn run_named(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.with_configs(window, cx, move |this, window, cx| {
            let Some(cfg) = this
                .terminal
                .configs
                .as_ref()
                .and_then(|(_, c)| c.get(&name))
                .cloned()
            else {
                this.status.update(cx, |s, cx| {
                    s.notice(format!("No run configuration called `{name}`").into(), cx)
                });
                return;
            };
            let missing = this.terminal.panel.read(cx).secrets.missing(&cfg);
            if missing.is_empty() {
                this.start_config(cfg, cx);
            } else {
                this.ask_secrets(cfg, missing, window, cx);
            }
        });
    }

    /// Debugs the configuration called `name` (DBG-10): its command with `+D`, through the
    /// runtime run so the debugger can attach. Its secrets must have been entered (Run
    /// asks for them).
    fn debug_named(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.with_configs(window, cx, move |this, window, cx| {
            let Some(cfg) = this
                .terminal
                .configs
                .as_ref()
                .and_then(|(_, c)| c.get(&name))
                .cloned()
            else {
                return;
            };
            if !this
                .terminal
                .panel
                .read(cx)
                .secrets
                .missing(&cfg)
                .is_empty()
            {
                this.status.update(cx, |s, cx| {
                    s.notice(
                        format!("Run `{name}` once to enter its secrets, then Debug it").into(),
                        cx,
                    )
                });
                return;
            }
            this.debug_config(cfg, window, cx);
        });
    }

    fn start_config(&mut self, cfg: RunConfig, cx: &mut Context<Self>) {
        self.lsp_ui.bottom = Some(Bottom::Terminal);
        self.terminal
            .panel
            .update(cx, |p, cx| p.run_config(cfg, cx));
        cx.notify();
    }

    /// The secret prompt: one masked field per variable; the values stay in memory for
    /// this session (ADR 0414).
    fn ask_secrets(
        &mut self,
        cfg: RunConfig,
        missing: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = SecretPrompt::new(cfg.name.clone(), missing, window, cx);
        let inputs = prompt.inputs.clone();
        let first = inputs.first().map(|(_, i)| i.clone());
        self.terminal.prompt = Some(prompt);
        let weak = cx.entity().downgrade();
        let name = cfg.name.clone();
        let cfg = Arc::new(cfg);
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, mono) = (theme.muted_foreground, theme.mono_font_family.clone());
            let mut body =
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .text_ui()
                    .child(div().text_color(muted).child(format!(
                    "`{name}` needs these values. They are kept in memory until Iridis quits or \
                     the folder closes, and never written to disk."
                )));
            for (var, input) in &inputs {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .w(px(180.))
                                .flex_none()
                                .font_family(mono.clone())
                                .child(var.clone()),
                        )
                        .child(div().flex_1().child(Input::new(input))),
                );
            }
            let (ok, cfg) = (weak.clone(), cfg.clone());
            dialog
                .title("Secret Values")
                .w(px(560.))
                .child(body)
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("secret-cancel")
                                .label("Cancel")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(Button::new("secret-run").label("Run").primary().on_click(
                            move |_, window, cx| {
                                let cfg = (*cfg).clone();
                                ok.update(cx, |this, cx| {
                                    let Some(p) = this.terminal.prompt.take() else {
                                        return;
                                    };
                                    let values: Vec<(String, String)> = p
                                        .inputs
                                        .iter()
                                        .map(|(n, i)| (n.clone(), i.read(cx).value().to_string()))
                                        .collect();
                                    this.terminal.panel.update(cx, |panel, _| {
                                        for (n, v) in values {
                                            panel.secrets.set(&p.config, &n, v);
                                        }
                                    });
                                    window.close_dialog(cx);
                                    this.start_config(cfg, cx);
                                })
                                .ok();
                            },
                        )),
                )
        });
        if let Some(f) = first {
            f.update(cx, |s, cx| s.focus(window, cx));
        }
    }
}
