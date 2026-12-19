//! The macro viewer in the window (C-18; ADRs 0500-0504): the panel beside the editors, its
//! scratch VM, and the debounced expansion of the call under the cursor or of an example
//! call to the macro being edited.
//!
//! **Nothing on the keystroke path.** An edit or a cursor move only stamps the time
//! ([`Workspace::macro_edited`]); one timer per pause reads the buffer
//! ([`Editors::macro_cursor`](crate::editor::Editors::macro_cursor)) and queues a request.
//! The scratch VM's worker thread runs it, decodes the answer and parses its highlighting;
//! the UI thread only swaps the result in. A request whose buffer, cursor, example and depth
//! are those of the last one is not sent.
//!
//! **Trust (G9).** The service starts only with the token and toolchain from
//! [`ProjectServices::mix_context`](crate::services::ProjectServices::mix_context), and only
//! while the panel is open; an untrusted folder shows why and runs nothing. Changing folders,
//! revoking trust, closing the panel and quitting stop the VM.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use ide_index::{DefKind, ParsedFile};
use ide_mix::ToolKind;
use ide_runtime::helper::{HelperDist, default_cache_dir};
use ide_runtime::macros::service::{
    MacroService, ServiceConfig, ServiceError, ServiceEvent, VmState,
};
use ide_runtime::macros::{Caller, DEFAULT_TIMEOUT, ExpandMode, ExpandRequest, Outcome, Source};

use super::Workspace;
use crate::editor::{Authoring, MacroCursor, MacroMarks, line_range};
use crate::macro_ui::{Blocked, Example, Examples, MacroPanel, MacroPanelEvent, VmLine, driver};

/// Typing pause before the expansion is redone. The editor's own pause (symbols, outline)
/// is 150 ms; this is a little longer so a burst of keys costs one expansion.
pub const MACRO_PAUSE: Duration = Duration::from_millis(200);
/// How long the scratch VM may take to boot (a cold `mix run` of a large project).
const BOOT_TIMEOUT: Duration = Duration::from_secs(90);
/// Call sites listed for a macro.
const EXAMPLES_MAX: usize = 40;
/// Files read when looking for call sites (bigger projects list the first ones found).
const SCAN_FILES_MAX: usize = 5000;
/// Larger files are not searched for call sites.
const SCAN_FILE_BYTES_MAX: u64 = 1 << 20;

/// What the service thread sends to the UI thread.
enum Msg {
    Vm(VmState),
    Done {
        serial: u64,
        result: Result<Box<Outcome>, ServiceError>,
        /// The expansion's highlighting parse, made on the service thread.
        parse: Option<Box<ParsedFile>>,
    },
}

/// What a request was for: an unchanged key is not sent again.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    path: PathBuf,
    version: ide_doc::Version,
    mode: ExpandMode,
    what: What,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    /// Call-site mode: the cursor offset.
    At(usize),
    /// Authoring mode: the macro and the example call.
    Authoring {
        function: String,
        example: ExampleKey,
    },
}

#[derive(Clone, Debug, PartialEq)]
enum ExampleKey {
    Found(PathBuf, u32, u32),
    Typed(String),
}

/// The request in flight.
struct Inflight {
    serial: u64,
    /// When the pause ended (the panel latency is measured from here).
    fired: Instant,
    /// The buffer the request was made from, and its version.
    path: PathBuf,
    version: ide_doc::Version,
    text: Arc<str>,
    authoring: bool,
}

/// The example-call search for one macro.
struct ExampleSearch {
    module: String,
    function: String,
    found: Vec<Example>,
    searching: bool,
    selected: Option<usize>,
    _task: Option<Task<()>>,
}

/// The workspace's macro viewer state.
#[derive(Default)]
pub(super) struct MacroUi {
    panel: Option<(Entity<MacroPanel>, Subscription)>,
    service: Option<MacroService>,
    /// The service is being prepared (helper install, command) off the UI thread.
    starting: Option<Task<()>>,
    /// Bumped whenever the service is replaced: messages of an older one are ignored.
    generation: u64,
    drain: Option<Task<()>>,
    timer: Option<Task<()>>,
    changed_at: Option<Instant>,
    serial: u64,
    inflight: Option<Inflight>,
    last_key: Option<Key>,
    examples: Option<ExampleSearch>,
    /// The marks drawn in the source (authoring sites, an error).
    marks: Option<MacroMarks>,
    /// The `macro.expand` driver's record of the last applied answer, and the VM's boot.
    applied: Option<driver::Applied>,
    boot: Option<Duration>,
}

impl MacroUi {
    /// The panel, while open.
    pub fn panel(&self) -> Option<&Entity<MacroPanel>> {
        self.panel.as_ref().map(|(p, _)| p)
    }
}

impl Workspace {
    /// Macro Viewer: Toggle (palette, Ctrl+Shift+X, the panel's close button).
    pub(super) fn toggle_macro_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.macro_ui.panel.is_some() {
            self.macro_close(cx);
        } else {
            self.macro_open(window, cx);
        }
    }

    pub(super) fn macro_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aux.is_some() {
            // The panel sits beside the editors.
            self.close_aux(window, cx);
        }
        let panel = cx.new(|cx| MacroPanel::new(window, cx));
        panel.update(cx, |p, _| p.set_root(self.root.clone()));
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &MacroPanelEvent, window, cx| this.macro_panel_event(ev, window, cx),
        );
        self.macro_ui.panel = Some((panel, sub));
        self.macro_ui.last_key = None;
        self.macro_check_ready(window, cx);
        self.macro_fire(window, cx);
        cx.notify();
    }

    fn macro_close(&mut self, cx: &mut Context<Self>) {
        self.macro_stop_service();
        self.macro_ui.panel = None;
        self.macro_ui.timer = None;
        self.macro_ui.inflight = None;
        self.macro_ui.last_key = None;
        self.macro_ui.examples = None;
        self.macro_set_marks(None, cx);
        cx.notify();
    }

    fn macro_stop_service(&mut self) {
        self.macro_ui.generation += 1;
        self.macro_ui.starting = None;
        self.macro_ui.drain = None;
        // Dropping the handle stops the VM on the service thread, without blocking here.
        self.macro_ui.service = None;
    }

    /// Quitting: stop the scratch VM and wait for it (a few hundred ms at most).
    pub(super) fn macro_quit(&mut self) {
        self.macro_ui.generation += 1;
        if let Some(s) = self.macro_ui.service.take() {
            s.shutdown();
        }
    }

    /// Another folder: its own VM, examples and marks.
    pub(super) fn macro_folder_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.macro_stop_service();
        self.macro_ui.examples = None;
        self.macro_ui.last_key = None;
        self.macro_ui.inflight = None;
        self.macro_set_marks(None, cx);
        if let Some(panel) = self.macro_ui.panel().cloned() {
            let root = self.root.clone();
            panel.update(cx, |p, cx| {
                p.set_root(root);
                p.clear(window, cx);
                p.set_vm(VmLine::Off, cx);
            });
            self.macro_check_ready(window, cx);
        }
    }

    /// Trust or the toolchain changed.
    pub(super) fn macro_runnable_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.macro_ui.panel.is_some() {
            let was_running = self.macro_ui.service.is_some();
            self.macro_check_ready(window, cx);
            if !was_running && self.macro_ui.service.is_some() {
                self.macro_ui.last_key = None;
                self.macro_fire(window, cx);
            }
        }
    }

    /// Decides whether expansions can run here; starts the service when they can, stops it
    /// when they cannot.
    fn macro_check_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            return;
        };
        let blocked = match (&self.root, self.trust_ui.trusted) {
            (None, _) => Some(Blocked::Unavailable("Open a Mix project first.".into())),
            (Some(_), false) => Some(Blocked::Untrusted),
            (Some(root), true) => match self.services.read(cx).mix_context() {
                Err(why) => Some(Blocked::Unavailable(why)),
                Ok(_) if !root.join("_build").is_dir() => Some(Blocked::NoBuild),
                Ok((token, toolchain)) => {
                    if self.macro_ui.service.is_none() && self.macro_ui.starting.is_none() {
                        self.macro_start_service(root.clone(), token, toolchain, window, cx);
                    }
                    None
                }
            },
        };
        if blocked.is_some() {
            self.macro_stop_service();
            panel.update(cx, |p, cx| p.set_vm(VmLine::Off, cx));
        }
        let keep = blocked.is_none() && panel.read(cx).expansion().is_some();
        if !keep {
            panel.update(cx, |p, cx| {
                p.set_blocked(blocked.or(Some(Blocked::Idle)), cx)
            });
        }
    }

    fn macro_start_service(
        &mut self,
        root: PathBuf,
        token: ide_mix::TrustedProject,
        toolchain: Arc<ide_mix::toolchain::Toolchain>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.macro_ui.generation += 1;
        let generation = self.macro_ui.generation;
        if let Some(p) = self.macro_ui.panel() {
            p.update(cx, |p, cx| p.set_vm(VmLine::Starting, cx));
        }
        let prepare = cx.background_spawn(async move {
            let dir = default_cache_dir().ok_or("no user cache directory")?;
            let dist = HelperDist::install(&dir)
                .map_err(|e| format!("installing the runtime helper: {e}"))?;
            let mix = toolchain
                .command(ToolKind::Mix)
                .ok_or("`mix` was not found in the toolchain")?;
            let scratch_dir = std::env::temp_dir()
                .join(format!("iridis-macro-{}-{generation}", std::process::id()));
            Ok::<_, String>(ServiceConfig {
                supervisor: crate::services::supervisor(),
                project: token,
                root,
                mix,
                dist,
                scratch_dir,
                boot_timeout: BOOT_TIMEOUT,
            })
        });
        self.macro_ui.starting = Some(cx.spawn_in(window, async move |this, cx| {
            let cfg = prepare.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.macro_ui.generation != generation {
                    return;
                }
                this.macro_ui.starting = None;
                match cfg {
                    Ok(cfg) => this.macro_install_service(cfg, generation, window, cx),
                    Err(why) => {
                        if let Some(p) = this.macro_ui.panel() {
                            p.update(cx, |p, cx| {
                                p.set_vm(VmLine::Off, cx);
                                p.set_blocked(Some(Blocked::VmFailed(why.into())), cx)
                            });
                        }
                    }
                }
            });
        }));
    }

    fn macro_install_service(
        &mut self,
        cfg: ServiceConfig,
        generation: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let service = MacroService::start(
            cfg,
            Box::new(move |ev| {
                let msg = match ev {
                    ServiceEvent::Vm(s) => Msg::Vm(s),
                    ServiceEvent::Done { serial, result, .. } => {
                        // The highlighting parse, here rather than on the UI thread.
                        let parse = match &result {
                            Ok(o) => match o.as_ref() {
                                Outcome::Expanded(e) => Some(Box::new(ParsedFile::new(&e.text))),
                                Outcome::Failed(_) => None,
                            },
                            Err(_) => None,
                        };
                        Msg::Done {
                            serial,
                            result,
                            parse,
                        }
                    }
                };
                let _ = tx.try_send(msg);
            }),
        );
        self.macro_ui.service = Some(service);
        self.macro_ui.drain = Some(cx.spawn_in(window, async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let alive = this.update_in(cx, |this, window, cx| {
                    if this.macro_ui.generation == generation {
                        this.macro_msg(msg, window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
        // A request made while the service was starting.
        self.macro_ui.last_key = None;
        self.macro_fire(window, cx);
    }

    /// An edit, a cursor move or another tab: expand again when typing pauses.
    pub(super) fn macro_edited(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.macro_ui.panel.is_none() {
            return;
        }
        self.macro_ui.changed_at = Some(Instant::now());
        if self.macro_ui.timer.is_some() {
            return;
        }
        self.macro_ui.timer = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, _| {
                        let since = this
                            .macro_ui
                            .changed_at
                            .map_or(MACRO_PAUSE, |t| t.elapsed());
                        MACRO_PAUSE.saturating_sub(since)
                    })
                    .unwrap_or_default();
                if wait.is_zero() {
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.macro_ui.timer = None;
                this.macro_fire(window, cx);
            });
        }));
    }

    /// The pause ended: build the request for the cursor, unless it is the last one.
    fn macro_fire(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            return;
        };
        let fired = Instant::now();
        let cursor = self.editors.read(cx).macro_cursor(cx);
        let Some(cur) = cursor else {
            panel.update(cx, |p, cx| {
                p.set_authoring(None, cx);
                if p.expansion().is_none() {
                    p.set_blocked(Some(Blocked::Idle), cx)
                }
            });
            return;
        };
        let mode = panel.read(cx).mode();
        let (key, req) = match &cur.authoring {
            None => {
                self.macro_ui.examples = None;
                panel.update(cx, |p, cx| p.set_authoring(None, cx));
                self.macro_set_marks(None, cx);
                let key = Key {
                    path: cur.path.clone(),
                    version: cur.version,
                    mode,
                    what: What::At(cur.offset),
                };
                let req = ExpandRequest {
                    caller: Caller::At {
                        source: Source {
                            path: cur.path.clone(),
                            text: Some(cur.text.clone()),
                        },
                        line: cur.line,
                        column: cur.column,
                    },
                    macro_module: None,
                    target: None,
                    mode,
                    kernel: false,
                    timeout: DEFAULT_TIMEOUT,
                };
                (key, req)
            }
            Some(a) => {
                self.macro_examples_for(a, &cur.path, window, cx);
                let examples = self.macro_examples_view(a);
                panel.update(cx, |p, cx| p.set_authoring(Some(examples), cx));
                let Some((example, caller)) = self.macro_example_caller(a, &panel, cx) else {
                    // Nothing to expand until a call is found or typed.
                    if self
                        .macro_ui
                        .examples
                        .as_ref()
                        .is_some_and(|e| !e.searching)
                    {
                        panel.update(cx, |p, cx| {
                            if p.expansion().is_none() {
                                p.set_blocked(None, cx)
                            }
                        });
                    }
                    return;
                };
                let key = Key {
                    path: cur.path.clone(),
                    version: cur.version,
                    mode,
                    what: What::Authoring {
                        function: a.function.clone(),
                        example,
                    },
                };
                let req = ExpandRequest {
                    caller,
                    macro_module: Some(Source {
                        path: cur.path.clone(),
                        text: Some(cur.text.clone()),
                    }),
                    target: Some(a.module.clone()),
                    mode,
                    kernel: false,
                    timeout: DEFAULT_TIMEOUT,
                };
                (key, req)
            }
        };
        if self.macro_ui.last_key.as_ref() == Some(&key) {
            return;
        }
        let Some(service) = &self.macro_ui.service else {
            // Not started (yet): the request is made again once it is.
            return;
        };
        self.macro_ui.serial += 1;
        let serial = self.macro_ui.serial;
        service.expand(serial, req);
        self.macro_ui.last_key = Some(key);
        let MacroCursor {
            path,
            version,
            text,
            authoring,
            ..
        } = cur;
        self.macro_ui.inflight = Some(Inflight {
            serial,
            fired,
            path,
            version,
            text,
            authoring: authoring.is_some(),
        });
        panel.update(cx, |p, cx| p.set_busy(true, cx));
    }

    fn macro_msg(&mut self, msg: Msg, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            return;
        };
        match msg {
            Msg::Vm(VmState::Starting) => panel.update(cx, |p, cx| p.set_vm(VmLine::Starting, cx)),
            Msg::Vm(VmState::Ready { elixir, boot }) => {
                log::info!("macro viewer: scratch VM ready in {boot:?} (Elixir {elixir})");
                self.macro_ui.boot = Some(boot);
                panel.update(cx, |p, cx| {
                    p.set_vm(VmLine::Ready(elixir.into()), cx);
                    if matches!(p.blocked_state(), Some(Blocked::VmFailed(_))) {
                        p.set_blocked(Some(Blocked::Idle), cx);
                    }
                });
                if self.macro_ui.inflight.is_none() {
                    self.macro_ui.last_key = None;
                    self.macro_fire(window, cx);
                }
            }
            Msg::Vm(VmState::Failed(why)) => {
                log::warn!("macro viewer: scratch VM failed: {why}");
                panel.update(cx, |p, cx| {
                    p.set_vm(VmLine::Off, cx);
                    p.set_blocked(Some(Blocked::VmFailed(why.into())), cx);
                });
            }
            Msg::Vm(VmState::Stopped) => panel.update(cx, |p, cx| p.set_vm(VmLine::Off, cx)),
            Msg::Done {
                serial,
                result,
                parse,
            } => self.macro_done(serial, result, parse, window, cx),
        }
    }

    fn macro_done(
        &mut self,
        serial: u64,
        result: Result<Box<Outcome>, ServiceError>,
        parse: Option<Box<ParsedFile>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            return;
        };
        let Some(inflight) = self.macro_ui.inflight.take_if(|i| i.serial == serial) else {
            return;
        };
        let current = self.editors.read(cx).doc_version(&inflight.path) == Some(inflight.version);
        let mut marks: Option<MacroMarks> = None;
        let expanded = matches!(&result, Ok(o) if matches!(o.as_ref(), Outcome::Expanded(_)));
        match result {
            Ok(outcome) => match *outcome {
                Outcome::Expanded(e) => {
                    if inflight.authoring && current {
                        marks = Some(MacroMarks {
                            path: inflight.path.clone(),
                            sites: e
                                .unquotes
                                .iter()
                                // Only the unquotes this expansion used (the module's
                                // other macros have theirs too).
                                .filter(|u| {
                                    !u.range.is_empty() && e.outputs_of(u.id).next().is_some()
                                })
                                .map(|u| (u.id, u.range.start as usize..u.range.end as usize))
                                .collect(),
                            hovered: None,
                            error: None,
                        });
                    }
                    let latency = inflight.fired.elapsed();
                    panel.update(cx, |p, cx| {
                        p.show(Arc::new(e), parse.map(|p| *p), latency, window, cx)
                    });
                    log::debug!("macro.expand: pause to panel {latency:?}");
                }
                Outcome::Failed(err) => {
                    if current && err.line > 0 && self.macro_error_file(&err.file, &inflight.path) {
                        marks = Some(MacroMarks {
                            path: inflight.path.clone(),
                            sites: Vec::new(),
                            hovered: None,
                            error: line_range(&inflight.text, err.line),
                        });
                    }
                    let latency = inflight.fired.elapsed();
                    panel.update(cx, |p, cx| p.show_error(err, latency, cx));
                }
            },
            Err(ServiceError::NoVm(why)) => {
                panel.update(cx, |p, cx| {
                    p.set_blocked(Some(Blocked::VmFailed(why.into())), cx)
                });
            }
            Err(e) => {
                let msg = SharedString::from(e.to_string());
                panel.update(cx, |p, cx| p.show_problem(msg, cx));
            }
        }
        panel.update(cx, |p, cx| p.set_busy(false, cx));
        self.macro_set_marks(marks, cx);
        if driver::spec().is_some() {
            self.macro_record_applied(inflight.fired, expanded, window, cx);
        }
    }

    /// The driver's record: the answer is in the panel now; the frame after the next one
    /// starts once the frame showing it was drawn and presented.
    fn macro_record_applied(
        &mut self,
        fired: Instant,
        expanded: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.macro_ui.applied.map_or(0, |a| a.count) + 1;
        self.macro_ui.applied = Some(driver::Applied {
            count,
            fired,
            applied: Instant::now(),
            painted: None,
            expanded,
        });
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |this, _| {
                    if let Some(a) = &mut this.macro_ui.applied
                        && a.count == count
                    {
                        a.painted = Some(Instant::now());
                    }
                });
            });
        });
        window.refresh();
    }

    /// The `macro.expand` driver ([`driver`]): after the first screen.
    pub(super) fn macro_driver_start(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = driver::spec() else {
            return;
        };
        let window = self.window;
        let weak = cx.entity().downgrade();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                window
                    .spawn(cx, async move |cx| {
                        let report = macro_drive(spec, weak.clone(), cx).await;
                        log::info!("macro driver: done\n{report}");
                        if let Some(out) = &spec.out
                            && let Err(e) = std::fs::write(out, &report)
                        {
                            log::error!("macro driver: write {}: {e}", out.display());
                        }
                        if !spec.hold {
                            let _ = cx.update(|_, cx| cx.quit());
                        }
                    })
                    .detach();
            });
        });
    }

    /// The error's file is the buffer the request was made from.
    fn macro_error_file(&self, file: &str, buffer: &Path) -> bool {
        let p = Path::new(file);
        if p.is_absolute() {
            return p == buffer;
        }
        self.root.as_ref().is_some_and(|r| r.join(p) == buffer)
    }

    fn macro_set_marks(&mut self, marks: Option<MacroMarks>, cx: &mut Context<Self>) {
        if self.macro_ui.marks == marks {
            return;
        }
        self.macro_ui.marks = marks.clone();
        self.editors
            .update(cx, |e, cx| e.set_macro_marks(marks, cx));
    }

    /// The source side hovered an `unquote` (or left it).
    pub(super) fn macro_source_hover(&mut self, id: Option<u32>, cx: &mut Context<Self>) {
        if let Some(p) = self.macro_ui.panel() {
            p.update(cx, |p, cx| p.set_hover(id, cx));
        }
        self.macro_hover_source(id, cx);
    }

    fn macro_hover_source(&mut self, id: Option<u32>, cx: &mut Context<Self>) {
        let Some(mut marks) = self.macro_ui.marks.clone() else {
            return;
        };
        if marks.hovered != id {
            marks.hovered = id;
            self.macro_set_marks(Some(marks), cx);
        }
    }

    fn macro_panel_event(
        &mut self,
        ev: &MacroPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            MacroPanelEvent::Close => self.macro_close(cx),
            MacroPanelEvent::Mode(m) => self.macro_set_mode(*m, window, cx),
            MacroPanelEvent::Restart => self.macro_restart(window, cx),
            MacroPanelEvent::Trust => self.open_trust_dialog(window, cx),
            MacroPanelEvent::Compile => {
                window.dispatch_action(Box::new(crate::actions::MixCompile), cx)
            }
            MacroPanelEvent::Jump(path, line, _col) => {
                self.open_file(path.clone(), Some(line.saturating_sub(1)), window, cx)
            }
            MacroPanelEvent::Example(ix) => {
                if let Some(s) = &mut self.macro_ui.examples {
                    s.selected = *ix;
                }
                self.macro_fire(window, cx);
            }
            MacroPanelEvent::Typed => self.macro_edited(window, cx),
            MacroPanelEvent::Hover(id) => self.macro_hover_source(*id, cx),
        }
    }

    /// One More Level, One Level Less, Expand Fully, the Macro's Own Layers.
    pub(super) fn macro_set_mode(
        &mut self,
        mode: ExpandMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            return;
        };
        panel.update(cx, |p, cx| p.set_mode(mode, cx));
        self.macro_fire(window, cx);
    }

    /// One more (`+1`) or one less (`-1`) level than shown.
    pub(super) fn macro_step(&mut self, delta: i8, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.macro_ui.panel().cloned() else {
            self.macro_open(window, cx);
            return;
        };
        let (mode, levels, more) = {
            let p = panel.read(cx);
            let e = p.expansion();
            (
                p.mode(),
                e.map_or(1, |e| e.levels),
                e.is_some_and(|e| e.more),
            )
        };
        let shown = match mode {
            ExpandMode::Steps(n) => n as u32,
            _ => levels,
        };
        if delta > 0 && !more {
            self.status.update(cx, |s, cx| {
                s.notice("Nothing more to expand at this depth".into(), cx)
            });
            return;
        }
        let n = if delta > 0 {
            shown.saturating_add(1)
        } else {
            shown.saturating_sub(1)
        };
        self.macro_set_mode(ExpandMode::Steps(n.clamp(1, 16) as u8), window, cx);
    }

    /// Restart the Scratch VM (panel button, palette).
    pub(super) fn macro_restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.macro_ui.panel.is_none() {
            self.macro_open(window, cx);
            return;
        }
        match &self.macro_ui.service {
            Some(s) => {
                s.restart();
                self.macro_ui.inflight = None;
                self.macro_ui.last_key = None;
            }
            None => self.macro_check_ready(window, cx),
        }
    }

    /// Next Example Call (palette): the next call site, then the typed call, then the first.
    pub(super) fn macro_next_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.macro_ui.examples else {
            return;
        };
        s.selected = match s.selected {
            Some(i) if i + 1 < s.found.len() => Some(i + 1),
            Some(_) => None,
            None if !s.found.is_empty() => Some(0),
            None => None,
        };
        self.macro_fire(window, cx);
    }

    /// Starts the call-site search for the macro at the cursor, once per macro.
    fn macro_examples_for(
        &mut self,
        a: &Authoring,
        file: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .macro_ui
            .examples
            .as_ref()
            .is_some_and(|s| s.module == a.module && s.function == a.function)
        {
            return;
        }
        let Some(root) = self.root.clone() else {
            return;
        };
        let (module, function, using, kind) =
            (a.module.clone(), a.function.clone(), a.using, a.kind);
        let own = file.to_path_buf();
        let task =
            cx.background_spawn(
                async move { find_calls(&root, &module, &function, using, kind, &own) },
            );
        let (m, f) = (a.module.clone(), a.function.clone());
        let wait = cx.spawn_in(window, async move |this, cx| {
            let found = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(s) = &mut this.macro_ui.examples else {
                    return;
                };
                if s.module != m || s.function != f {
                    return;
                }
                s.searching = false;
                if s.selected.is_none() && !found.is_empty() {
                    s.selected = Some(0);
                }
                s.found = found;
                // Expand for the first call found.
                this.macro_ui.last_key = None;
                this.macro_fire(window, cx);
            });
        });
        self.macro_ui.examples = Some(ExampleSearch {
            module: a.module.clone(),
            function: a.function.clone(),
            found: Vec::new(),
            searching: true,
            selected: None,
            _task: Some(wait),
        });
    }

    fn macro_examples_view(&self, a: &Authoring) -> Examples {
        let s = self.macro_ui.examples.as_ref();
        let mut of = a.module.clone();
        of.push('.');
        of.push_str(&a.function);
        Examples {
            of: of.into(),
            found: s.map(|s| s.found.clone()).unwrap_or_default(),
            searching: s.is_some_and(|s| s.searching),
            selected: s.and_then(|s| s.selected),
        }
    }

    /// The chosen example call: a call site, or the typed call.
    fn macro_example_caller(
        &self,
        a: &Authoring,
        panel: &Entity<MacroPanel>,
        cx: &App,
    ) -> Option<(ExampleKey, Caller)> {
        let s = self.macro_ui.examples.as_ref()?;
        match s.selected.and_then(|i| s.found.get(i)) {
            Some(e) => {
                let text = self.editors.read(cx).text_of(&e.path).map(Arc::from);
                Some((
                    ExampleKey::Found(e.path.clone(), e.line, e.column),
                    Caller::At {
                        source: Source {
                            path: e.path.clone(),
                            text,
                        },
                        line: e.line,
                        column: e.column,
                    },
                ))
            }
            None => {
                let call = panel.read(cx).typed_call(cx);
                if call.is_empty() {
                    return None;
                }
                Some((
                    ExampleKey::Typed(call.clone()),
                    Caller::Typed {
                        call,
                        module: a.module.clone(),
                    },
                ))
            }
        }
    }
}

/// Call sites of `module.function` in the project's sources: `use Module` for `__using__`,
/// `use Module, :function` for a function `__using__` dispatches to, else calls of the macro
/// by name in files that mention the module. Never reads `deps/` or `_build/`.
fn find_calls(
    root: &Path,
    module: &str,
    function: &str,
    using: bool,
    kind: DefKind,
    own_file: &Path,
) -> Vec<Example> {
    let m = regex::escape(module);
    let f = regex::escape(function);
    let pattern = if function == "__using__" {
        format!(r"(?m)^[ \t]*(use)[ \t]+{m}(?:[^\w.]|$)")
    } else if using && matches!(kind, DefKind::Def | DefKind::Defp) {
        format!(r"(?m)^[ \t]*(use)[ \t]+{m},[ \t]*:{f}\b")
    } else {
        format!(r"(?m)(?:^|[^\w:&@?!])(?:[A-Z][\w.]*\.)?({f})(?:[ \t(]|$)")
    };
    let Ok(re) = regex::Regex::new(&pattern) else {
        return Vec::new();
    };
    let by_name = !pattern.contains("(use)");
    let mut files = Vec::new();
    collect_sources(root, &mut files);
    files.sort();
    let mut out = Vec::new();
    for path in files {
        if out.len() >= EXAMPLES_MAX {
            break;
        }
        if path == own_file {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if by_name && !text.contains(module) {
            continue;
        }
        for c in re.captures_iter(&text) {
            let Some(g) = c.get(1) else {
                continue;
            };
            let start = text[..g.start()].rfind('\n').map_or(0, |i| i + 1);
            let end = text[g.start()..]
                .find('\n')
                .map_or(text.len(), |i| g.start() + i);
            let line_text = text[start..end].trim();
            if by_name && !is_call_line(line_text) {
                continue;
            }
            let line = text[..start].bytes().filter(|&b| b == b'\n').count() as u32 + 1;
            let column = text[start..g.start()].chars().count() as u32 + 1;
            let rel = path.strip_prefix(root).unwrap_or(&path);
            let mut place = rel.to_string_lossy().replace('\\', "/");
            place.push(':');
            place.push_str(&line.to_string());
            let snippet: String = line_text.chars().take(120).collect();
            out.push(Example {
                path: path.clone(),
                place: place.into(),
                line,
                column,
                snippet: snippet.into(),
            });
            if out.len() >= EXAMPLES_MAX {
                break;
            }
        }
    }
    out
}

/// A line that may call the macro: not a comment, a definition, an attribute or a directive.
fn is_call_line(line: &str) -> bool {
    const SKIP: [&str; 12] = [
        "#",
        "@",
        "def ",
        "defp ",
        "defmacro ",
        "defmacrop ",
        "defguard ",
        "defguardp ",
        "import ",
        "require ",
        "alias ",
        "defdelegate ",
    ];
    !SKIP.iter().any(|p| line.starts_with(p))
}

/// `.ex`/`.exs` files under `dir`, skipping dependencies, build output and hidden folders.
fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if out.len() >= SCAN_FILES_MAX {
            return;
        }
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(ty) = e.file_type() else {
            continue;
        };
        if ty.is_dir() {
            if name.starts_with('.')
                || matches!(&*name, "deps" | "_build" | "node_modules" | "cover" | "doc")
            {
                continue;
            }
            collect_sources(&e.path(), out);
        } else if ty.is_file()
            && (name.ends_with(".ex") || name.ends_with(".exs"))
            && e.metadata().is_ok_and(|m| m.len() <= SCAN_FILE_BYTES_MAX)
        {
            out.push(e.path());
        }
    }
}

async fn sleep(cx: &mut AsyncWindowContext, d: Duration) {
    cx.background_executor().timer(d).await;
}

/// Polls `done` every 5 ms up to `limit`.
async fn wait_until(
    cx: &mut AsyncWindowContext,
    limit: Duration,
    mut done: impl FnMut(&mut Window, &mut App) -> bool,
) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < limit {
        if cx.update(|w, cx| done(w, cx)).unwrap_or(true) {
            return true;
        }
        sleep(cx, Duration::from_millis(5)).await;
    }
    false
}

/// The driver's steps (see [`driver`]).
async fn macro_drive(
    spec: &driver::Spec,
    ws: WeakEntity<Workspace>,
    cx: &mut AsyncWindowContext,
) -> String {
    let get = |cx: &mut App| ws.upgrade().map(|w| w.read(cx).macro_ui.applied);
    // The toolchain and the trust token (an untrusted folder: the panel says why).
    let ready = wait_until(cx, Duration::from_secs(180), |_, cx| {
        ws.upgrade().is_none_or(|w| {
            let w = w.read(cx);
            w.root.is_some() && (!w.trust_ui.trusted || w.services.read(cx).mix_context().is_ok())
        })
    })
    .await;
    if !ready {
        return "{\"error\": \"the toolchain never got ready\"}".into();
    }
    let Some(root) = cx
        .update(|_, cx| ws.upgrade().and_then(|w| w.read(cx).root.clone()))
        .ok()
        .flatten()
    else {
        return "{}".into();
    };
    let path = root.join(&spec.file);
    let p2 = path.clone();
    let _ = cx.update(|window, cx| {
        let _ = ws.update(cx, |w, cx| {
            w.open_file(p2, Some(spec.line.saturating_sub(1)), window, cx)
        });
    });
    let opened = wait_until(cx, Duration::from_secs(30), |_, cx| {
        ws.upgrade().is_none_or(|w| {
            w.read(cx)
                .editors
                .read(cx)
                .active()
                .is_some_and(|t| t.path == path)
        })
    })
    .await;
    if !opened {
        return "{\"error\": \"the file did not open\"}".into();
    }
    let t_open = Instant::now();
    let _ = cx.update(|window, cx| {
        let _ = ws.update(cx, |w, cx| {
            w.editors.update(cx, |e, cx| {
                e.perf_set_cursor(spec.line, spec.column, window, cx);
                e.focus_active(window, cx);
            });
            w.macro_open(window, cx);
        });
    });
    // A blocked panel (an untrusted folder, no build) never expands: report what it says.
    let blocked = cx
        .update(|_, cx| {
            let w = ws.upgrade()?;
            let panel = w.read(cx).macro_ui.panel.as_ref()?.0.clone();
            let b = panel.read(cx).blocked_state().cloned();
            Some(b)
        })
        .ok()
        .flatten()
        .flatten();
    if let Some(b @ (Blocked::Untrusted | Blocked::NoBuild | Blocked::Unavailable(_))) = blocked {
        sleep(cx, Duration::from_millis(500)).await;
        return driver::blocked_report(&b);
    }
    let first = wait_until(cx, Duration::from_secs(240), |_, cx| {
        get(cx).flatten().is_some_and(|a| a.painted.is_some())
    })
    .await;
    let first = first
        .then(|| cx.update(|_, cx| get(cx).flatten()).ok().flatten())
        .flatten()
        .and_then(|a| a.painted)
        .map(|p| p - t_open);
    let boot = cx
        .update(|_, cx| ws.upgrade().and_then(|w| w.read(cx).macro_ui.boot))
        .ok()
        .flatten();
    let keys = driver::keystrokes(&spec.typed);
    let back = Keystroke::parse("backspace").ok();
    let mut edits = Vec::new();
    for i in 0..spec.edits {
        sleep(cx, Duration::from_millis(150)).await;
        let before = cx
            .update(|_, cx| get(cx).flatten().map_or(0, |a| a.count))
            .unwrap_or(0);
        let _ = cx.update(|window, cx| {
            if i % 2 == 0 {
                for k in &keys {
                    window.dispatch_keystroke(k.clone(), cx);
                }
            } else if let Some(b) = &back {
                for _ in 0..keys.len() {
                    window.dispatch_keystroke(b.clone(), cx);
                }
            }
        });
        let last_key = Instant::now();
        let ok = wait_until(cx, Duration::from_secs(30), |_, cx| {
            get(cx)
                .flatten()
                .is_some_and(|a| a.count > before && a.painted.is_some())
        })
        .await;
        if !ok {
            log::warn!("macro driver: edit {i} got no answer in 30 s");
            continue;
        }
        if let Some(a) = cx.update(|_, cx| get(cx).flatten()).ok().flatten() {
            edits.push((a, last_key));
        }
    }
    if spec.hover {
        let _ = cx.update(|_, cx| {
            let _ = ws.update(cx, |w, cx| {
                let id = w.macro_ui.panel().and_then(|p| {
                    let e = p.read(cx).expansion()?.clone();
                    e.unquotes
                        .iter()
                        .find(|u| e.outputs_of(u.id).next().is_some())
                        .map(|u| u.id)
                });
                w.macro_source_hover(id, cx);
            });
        });
    }
    driver::report(first, boot, &edits)
}

#[cfg(test)]
mod tests {
    use super::{DefKind, Path, PathBuf, find_calls};

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures")
            .join(name)
    }

    #[test]
    fn finds_calls_of_a_macro_by_name() {
        let root = fixture("library");
        let own = root.join("lib/sample_bank/macros.ex");
        let found = find_calls(
            &root,
            "SampleBank.Macros",
            "defconst",
            false,
            DefKind::Defmacro,
            &own,
        );
        let hit = found
            .iter()
            .find(|e| e.snippet.starts_with("defconst :max_rate_bps"))
            .expect("the scheduler's defconst");
        assert_eq!((hit.line, hit.column), (11, 3));
        assert!(
            hit.place.ends_with("interest_scheduler.ex:11"),
            "{}",
            hit.place
        );
    }

    #[test]
    fn finds_use_sites_for_using_and_its_functions() {
        let root = fixture("phoenix");
        let own = root.join("lib/shop_web.ex");
        let ctl = find_calls(&root, "ShopWeb", "controller", true, DefKind::Def, &own);
        assert!(!ctl.is_empty());
        assert!(
            ctl.iter()
                .all(|e| e.snippet.starts_with("use ShopWeb, :controller"))
        );
        assert!(ctl.iter().all(|e| e.column == 3));
        let all = find_calls(&root, "ShopWeb", "__using__", true, DefKind::Defmacro, &own);
        assert!(all.len() > ctl.len());
        // `use ShopWeb.Something` is another module.
        assert!(all.iter().all(|e| !e.snippet.starts_with("use ShopWeb.")));
    }
}
