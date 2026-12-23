//! File → New Project (ticket C-16; ADRs 0480–0487): an Initializr for Elixir, modelled
//! on start.spring.io and IntelliJ's Spring Boot wizard. One view in the editor area (or in
//! place of the welcome screen): template and options on the left; packages, the exact
//! commands and the expected file tree on the right; Create in a footer that never
//! scrolls.
//!
//! - **Opens instantly.** Nothing on the UI thread touches the network or starts a
//!   process. The toolchain (resolved without a project), the Mix archives and Rebar are
//!   read on a worker and cached for the process; the installed generator's `mix help`
//!   (which options it has) and hex.pm (search, a picked package's latest release and
//!   whether it has an Igniter installer, the newest `phx_new`) load lazily on workers.
//! - **Shown equals run.** The commands listed are `MixCommand::display` of the plan that
//!   Create runs ([`ide_mix::new_project`]).
//! - **Consent.** Every command here runs from a click: installing Hex, Rebar or a
//!   generator archive (its own button, with the exact command and version), and Create.
//!   Generators and installers run package code (G9).
//! - **Nothing partial.** Generation happens in a staging folder beside the target and is
//!   moved into place at the end; Cancel or a failure removes it.
//! - **After Create** the workspace trusts the new folder, opens it, and fetches its
//!   dependencies with `mix deps.get` through the job queue (RUN dock).
//!
//! Core logic lives in `ide_mix::new_project` (UI-free, tested); this module is the form.

mod catalog;
mod learn;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::HostEnv;
use ide_mix::new_project::{
    self, ArchiveName, Archives, Cancel, Database, Event as GenEvent, Kind, MixCommand, MixOptions,
    MixPaths, Package, PhoenixOptions, Plan, Spec, Step, Supported, TargetError, archives, tree,
};
use ide_mix::toolchain::{Request, Toolchain};

use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};
use crate::services;

/// Lines of generator output kept for the log.
const LOG_LINES: usize = 400;

/// Typing pause before a hex.pm search or a location check.
const DEBOUNCE: Duration = Duration::from_millis(250);

/// Events for the workspace.
pub enum NewProjectEvent {
    /// Close the wizard.
    Close,
    /// Elixir is missing: open the toolchain doctor (C-14) with this toolchain.
    SetUpToolchain(Option<Arc<Toolchain>>),
    /// The project was created at `root`: trust it, open it, and fetch its dependencies
    /// when `fetch`.
    Created {
        /// The new project.
        root: PathBuf,
        /// Run `mix deps.get` once its toolchain is resolved.
        fetch: bool,
        /// One line for the status bar.
        summary: SharedString,
        /// Files to open once the folder is open, the last one active (N-01).
        open: Vec<PathBuf>,
    },
}

/// What the wizard knows about the machine (read on a worker).
struct EnvInfo {
    tc: Arc<Toolchain>,
    archives: Archives,
    /// A Rebar3 for this Elixir/OTP is installed (or `MIX_REBAR3` is set).
    rebar: bool,
}

impl EnvInfo {
    fn read(tc: Arc<Toolchain>) -> Self {
        let host = HostEnv::current();
        let paths = MixPaths::for_toolchain(&tc, &host);
        let archives = paths
            .as_ref()
            .map(|p| Archives::scan(&p.archives))
            .unwrap_or_default();
        let rebar = host.non_empty("MIX_REBAR3").is_some()
            || match (&paths, &tc.versions.elixir, &tc.versions.otp) {
                (Some(p), Some(e), Some(o)) => p.local_rebar((e.major, e.minor), o.major).is_file(),
                _ => false,
            };
        Self {
            tc,
            archives,
            rebar,
        }
    }
}

/// The last machine reading, for the next open (the view shows it at once and reads
/// again).
fn env_cache() -> &'static Mutex<Option<Arc<EnvInfo>>> {
    static C: OnceLock<Mutex<Option<Arc<EnvInfo>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// `mix help <task>` flags per (archive, version).
type HelpFlags = BTreeMap<(ArchiveName, String), BTreeSet<String>>;

/// `mix help <task>` flags per archive version, for the process.
fn help_cache() -> &'static Mutex<HelpFlags> {
    static C: OnceLock<Mutex<HelpFlags>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A picked package and what hex.pm said about it.
struct Picked {
    name: String,
    about: SharedString,
    only: Vec<String>,
    runtime: bool,
    /// Latest stable version.
    version: Option<String>,
    requirement: Option<String>,
    installer: Option<bool>,
    /// Still asking hex.pm.
    loading: bool,
    error: Option<SharedString>,
}

impl Picked {
    fn package(&self) -> Package {
        Package {
            requirement: self.requirement.clone(),
            installer: self.installer,
            only: self.only.clone(),
            runtime: self.runtime,
            ..Package::new(&self.name)
        }
    }
}

/// A search result row.
struct Found {
    name: SharedString,
    version: SharedString,
    about: SharedString,
}

/// What is running.
enum Run {
    Idle,
    /// A prerequisite install or the generator.
    Busy {
        title: SharedString,
        command: SharedString,
        step: Option<Step>,
        started: Instant,
        cancel: Cancel,
        cancelling: bool,
    },
    /// The last run failed (its log stays shown).
    Failed {
        title: SharedString,
        error: SharedString,
    },
}

/// The New Project view.
pub struct NewProjectView {
    focus: FocusHandle,
    kind: Kind,
    /// The Learn Elixir template is picked (N-01): `kind` is then not used.
    learn: bool,
    /// The Learn template's Phoenix exercise, when the user chose (else by what is
    /// installed: [`NewProjectView::learn_options`]).
    learn_phoenix: Option<bool>,
    mix: MixOptions,
    phoenix: PhoenixOptions,
    installers: bool,
    name: Entity<InputState>,
    module: Entity<InputState>,
    location: Entity<InputState>,
    query: Entity<InputState>,
    picked: Vec<Picked>,
    found: Vec<Found>,
    search_req: u64,
    searching: bool,
    search_error: Option<SharedString>,
    search_debounce: Option<Task<()>>,
    env: Option<Arc<EnvInfo>>,
    env_loading: bool,
    supported: Supported,
    /// Help reads started (per archive and version).
    help_started: BTreeSet<(ArchiveName, String)>,
    /// Newest version on hex.pm per generator archive.
    latest: BTreeMap<ArchiveName, String>,
    latest_started: BTreeSet<ArchiveName>,
    /// The location check (off the UI thread).
    target: Option<Result<PathBuf, TargetError>>,
    target_req: u64,
    target_debounce: Option<Task<()>>,
    run: Run,
    /// Redraws twice a second while something runs (the elapsed time).
    ticker: Option<Task<()>>,
    log: VecDeque<SharedString>,
    /// The output as readable output (O-01): every line, scrollable.
    log_pane: crate::readable::LogPane,
    /// When the view was asked for (the first frame logs the open time).
    opened_at: Option<Instant>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<NewProjectEvent> for NewProjectView {}

impl Focusable for NewProjectView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NewProjectView {
    /// A fresh wizard; `location` is the folder suggested for the project. Reads nothing
    /// on this thread.
    pub fn new(location: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).default_value("my_app"));
        let module = cx.new(|cx| InputState::new(window, cx).placeholder("MyApp"));
        let location =
            cx.new(|cx| InputState::new(window, cx).default_value(location.display().to_string()));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search hex.pm"));
        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &name,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => this.name_changed(window, cx),
                // Enter in a project field is Create, as in a dialog (the footer says so).
                InputEvent::PressEnter { .. } => this.create(cx),
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &module,
            window,
            |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.create(cx),
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &location,
            window,
            |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => this.schedule_target_check(cx),
                InputEvent::PressEnter { .. } => this.create(cx),
                _ => {}
            },
        ));
        subs.push(
            cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => this.schedule_search(cx),
                InputEvent::PressEnter { .. } => {
                    this.search_debounce = None;
                    this.search(cx);
                }
                _ => {}
            }),
        );
        let mut v = Self {
            focus: cx.focus_handle(),
            kind: Kind::Phoenix,
            learn: false,
            learn_phoenix: None,
            mix: MixOptions {
                sup: true,
                umbrella: false,
            },
            phoenix: PhoenixOptions::default(),
            installers: true,
            name,
            module,
            location,
            query,
            picked: Vec::new(),
            found: Vec::new(),
            search_req: 0,
            searching: false,
            search_error: None,
            search_debounce: None,
            env: lock(env_cache()).clone(),
            env_loading: false,
            supported: Supported::default(),
            help_started: BTreeSet::new(),
            latest: BTreeMap::new(),
            latest_started: BTreeSet::new(),
            target: None,
            target_req: 0,
            target_debounce: None,
            run: Run::Idle,
            ticker: None,
            log: VecDeque::new(),
            log_pane: crate::readable::LogPane::new(cx),
            opened_at: None,
            _subs: subs,
        };
        v.read_env(cx);
        v.check_target(cx);
        v.after_env(cx);
        v
    }

    /// Shown again (or for the first time): read the machine again and log the open time
    /// once the next frame is drawn.
    pub fn opened(&mut self, at: Instant, window: &mut Window, cx: &mut Context<Self>) {
        self.opened_at = Some(at);
        if matches!(self.run, Run::Idle | Run::Failed { .. }) {
            self.read_env(cx);
            self.check_target(cx);
        }
        self.name.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    /// An install of the toolchain finished elsewhere (the doctor): read again.
    pub fn toolchain_changed(&mut self, cx: &mut Context<Self>) {
        self.read_env(cx);
    }

    /// Running something (Close keeps it running in the background).
    pub fn is_busy(&self) -> bool {
        matches!(self.run, Run::Busy { .. })
    }

    // ---- machine -------------------------------------------------------------------

    fn read_env(&mut self, cx: &mut Context<Self>) {
        if self.env_loading {
            return;
        }
        self.env_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let info = cx
                .background_executor()
                .spawn(async move {
                    let sup = services::supervisor();
                    let tc = Arc::new(services::resolve_toolchain(&sup, &Request::no_project()));
                    Arc::new(EnvInfo::read(tc))
                })
                .await;
            log::info!(
                "new_project: toolchain and archives read in {:.0} ms ({}; archives: {})",
                t0.elapsed().as_secs_f64() * 1000.0,
                info.tc.summary(),
                info.archives
                    .all
                    .iter()
                    .map(|a| format!("{}-{}", a.name, a.version))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            *lock(env_cache()) = Some(info.clone());
            this.update(cx, |this, cx| {
                this.env_loading = false;
                this.env = Some(info);
                this.after_env(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The generator archive the current choices need.
    fn needed_archive(&self, cx: &App) -> Option<ArchiveName> {
        let spec = self.spec(cx);
        if !spec.installer_packages().is_empty() {
            Some(ArchiveName::IgniterNew)
        } else if spec.kind == Kind::Phoenix {
            Some(ArchiveName::PhxNew)
        } else {
            None
        }
    }

    /// With the machine known: read the installed generators' options, and ask hex.pm for
    /// the newest version of a needed archive.
    fn after_env(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.env.clone() else { return };
        // Phoenix options are offered from phx_new's help, also under Igniter.
        let mut wanted = Vec::new();
        if self.kind == Kind::Phoenix && !self.learn {
            wanted.push(ArchiveName::PhxNew);
        }
        if let Some(a) = self.needed_archive(cx) {
            wanted.push(a);
        }
        for a in wanted {
            match env.archives.generator(a) {
                Some(inst) => self.read_help(a, inst.version.clone(), env.clone(), cx),
                None => self.fetch_latest(a, cx),
            }
        }
    }

    fn read_help(
        &mut self,
        archive: ArchiveName,
        version: String,
        env: Arc<EnvInfo>,
        cx: &mut Context<Self>,
    ) {
        let key = (archive, version.clone());
        if let Some(flags) = lock(help_cache()).get(&key).cloned() {
            self.set_supported(archive, Some(flags));
            return;
        }
        if !self.help_started.insert(key.clone()) || !env.tc.is_usable() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let flags = cx
                .background_executor()
                .spawn(async move {
                    let mut text = String::new();
                    let r = new_project::run_neutral(
                        &services::supervisor(),
                        &env.tc,
                        &archives::help_command(archive),
                        &[],
                        &Cancel::new(),
                        |l| {
                            text.push_str(l);
                            text.push('\n');
                        },
                    );
                    r.ok().map(|_| archives::help_flags(&text))
                })
                .await;
            log::info!(
                "new_project: `mix help {}` ({} {}) read in {:.0} ms: {} flags",
                archive.task(),
                archive.package(),
                key.1,
                t0.elapsed().as_secs_f64() * 1000.0,
                flags.as_ref().map_or(0, BTreeSet::len)
            );
            if let Some(f) = &flags {
                lock(help_cache()).insert(key, f.clone());
            }
            this.update(cx, |this, cx| {
                this.set_supported(archive, flags);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_supported(&mut self, archive: ArchiveName, flags: Option<BTreeSet<String>>) {
        match archive {
            ArchiveName::PhxNew => self.supported.phx_new = flags,
            ArchiveName::IgniterNew => self.supported.igniter_new = flags,
        }
    }

    fn fetch_latest(&mut self, archive: ArchiveName, cx: &mut Context<Self>) {
        if !self.latest_started.insert(archive) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let v = cx
                .background_executor()
                .spawn(async move {
                    crate::hex_ui::client()
                        .package(archive.package())
                        .ok()
                        .and_then(|p| p.value.latest_stable_version)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(v) = v {
                    this.latest.insert(archive, v);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- form ----------------------------------------------------------------------

    fn name_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.name.read(cx).value().trim().to_owned();
        let def = new_project::names::camelize(&app);
        self.module
            .update(cx, |m, cx| m.set_placeholder(def, window, cx));
        self.schedule_target_check(cx);
        cx.notify();
    }

    fn spec(&self, cx: &App) -> Spec {
        let app = self.name.read(cx).value().trim().to_owned();
        let module = self.module.read(cx).value().trim().to_owned();
        let location = PathBuf::from(self.location.read(cx).value().trim());
        // The Learn template names its project as `mix new` does, and adds no packages.
        Spec {
            kind: if self.learn { Kind::Mix } else { self.kind },
            mix: if self.learn {
                MixOptions::default()
            } else {
                self.mix
            },
            phoenix: self.phoenix,
            app,
            module: (!module.is_empty()).then_some(module),
            location,
            packages: if self.learn {
                Vec::new()
            } else {
                self.picked.iter().map(Picked::package).collect()
            },
            installers: self.installers,
        }
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.kind = kind;
        self.schedule_target_check(cx);
        self.after_env(cx);
        cx.notify();
    }

    fn schedule_target_check(&mut self, cx: &mut Context<Self>) {
        self.target_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.check_target(cx)).ok();
        }));
    }

    /// Checks the location and target folder on a worker.
    fn check_target(&mut self, cx: &mut Context<Self>) {
        let spec = self.spec(cx);
        self.target_req += 1;
        let id = self.target_req;
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { new_project::check_target(&spec.location, &spec.folder()) })
                .await;
            this.update(cx, |this, cx| {
                if this.target_req == id {
                    this.target = Some(r);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(p) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.location
                    .update(cx, |l, cx| l.set_value(p.display().to_string(), window, cx));
                this.check_target(cx);
            })
            .ok();
        })
        .detach();
    }

    // ---- packages ------------------------------------------------------------------

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |this, cx| this.search(cx)).ok();
        }));
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let q = self.query.read(cx).value().trim().to_owned();
        self.search_req += 1;
        let id = self.search_req;
        if q.is_empty() {
            self.found.clear();
            self.searching = false;
            self.search_error = None;
            cx.notify();
            return;
        }
        self.searching = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    crate::hex_ui::client().search(&q, 1, ide_hex::api::Sort::default())
                })
                .await;
            this.update(cx, |this, cx| {
                if this.search_req != id {
                    return;
                }
                this.searching = false;
                match r {
                    Ok(f) => {
                        this.search_error = None;
                        this.found = f
                            .value
                            .packages
                            .iter()
                            .take(12)
                            .map(|p| {
                                let mut about = p.meta.description.clone().unwrap_or_default();
                                if let Some(i) = about.find('\n') {
                                    about.truncate(i);
                                }
                                Found {
                                    name: p.name.clone().into(),
                                    version: p
                                        .latest_stable_version
                                        .clone()
                                        .or_else(|| p.latest_version.clone())
                                        .unwrap_or_default()
                                        .into(),
                                    about: about.into(),
                                }
                            })
                            .collect();
                    }
                    Err(e) => {
                        this.found.clear();
                        this.search_error = Some(e.to_string().into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn is_picked(&self, name: &str) -> bool {
        self.picked.iter().any(|p| p.name == name)
    }

    fn toggle(
        &mut self,
        name: &str,
        about: &str,
        only: &[&str],
        runtime: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.picked.iter().position(|p| p.name == name) {
            self.picked.remove(i);
            self.after_env(cx);
            cx.notify();
            return;
        }
        self.picked.push(Picked {
            name: name.to_owned(),
            about: SharedString::from(about.to_owned()),
            only: only.iter().map(|s| (*s).to_owned()).collect(),
            runtime,
            version: None,
            requirement: None,
            installer: None,
            loading: true,
            error: None,
        });
        cx.notify();
        let pkg = name.to_owned();
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { package_facts(&pkg) })
                .await;
            this.update(cx, |this, cx| {
                if let Some(p) = this.picked.iter_mut().find(|p| p.name == r.0) {
                    p.loading = false;
                    match r.1 {
                        Ok((version, requirement, installer)) => {
                            p.version = Some(version);
                            p.requirement = Some(requirement);
                            p.installer = Some(installer);
                        }
                        Err(e) => p.error = Some(e.into()),
                    }
                }
                this.after_env(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- running -------------------------------------------------------------------

    /// Runs a prerequisite install (`mix archive.install …`, `mix local.hex`,
    /// `mix local.rebar`) after its button was clicked.
    fn install(&mut self, title: SharedString, cmd: MixCommand, cx: &mut Context<Self>) {
        let Some(env) = self.env.clone() else { return };
        if self.is_busy() {
            return;
        }
        let cancel = Cancel::new();
        self.log.clear();
        self.log_pane.clear(cx);
        self.run = Run::Busy {
            title: title.clone(),
            command: cmd.display().into(),
            step: None,
            started: Instant::now(),
            cancel: cancel.clone(),
            cancelling: false,
        };
        self.start_ticker(cx);
        cx.notify();
        let (tx, rx) = async_channel::unbounded::<String>();
        let tc = env.tc.clone();
        let display = cmd.display();
        let worker = std::thread::spawn(move || {
            new_project::run_neutral(&services::supervisor(), &tc, &cmd, &[], &cancel, |l| {
                let _ = tx.send_blocking(l.to_owned());
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            while let Ok(l) = rx.recv().await {
                this.update(cx, |this, cx| {
                    this.push_log(l);
                    cx.notify();
                })
                .ok();
            }
            let r = cx
                .background_executor()
                .spawn(async move { worker.join().unwrap_or_else(|_| Err("crashed".into())) })
                .await;
            log::info!("new_project: {display}: {r:?}");
            this.update(cx, |this, cx| {
                this.ticker = None;
                this.run = match r {
                    Ok(()) => Run::Idle,
                    Err(e) => Run::Failed {
                        title,
                        error: e.into(),
                    },
                };
                // What is installed changed: read again, then the archive's help.
                this.help_started.clear();
                this.read_env(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
    }

    fn push_log(&mut self, l: String) {
        if self.log.len() == LOG_LINES {
            self.log.pop_front();
        }
        self.log_pane.push_line(&l);
        self.log.push_back(l.into());
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.env.clone() else { return };
        if self.is_busy() || self.blocker(cx).is_some() {
            return;
        }
        if self.learn {
            self.create_learn(cx);
            return;
        }
        let spec = self.spec(cx);
        let Ok(plan) = new_project::plan(&spec, &self.supported) else {
            return;
        };
        let cancel = Cancel::new();
        self.log.clear();
        self.log_pane.clear(cx);
        self.run = Run::Busy {
            title: format!("Creating {}", plan.folder).into(),
            command: plan.generate.display().into(),
            step: Some(Step::Generate),
            started: Instant::now(),
            cancel: cancel.clone(),
            cancelling: false,
        };
        self.start_ticker(cx);
        cx.notify();
        let (tx, rx) = async_channel::unbounded::<GenEvent>();
        let tc = env.tc.clone();
        let job = plan.clone();
        let worker = std::thread::spawn(move || {
            new_project::generate(
                &services::supervisor(),
                &tc,
                &job,
                &[],
                &cancel,
                |e| {
                    let _ = tx.send_blocking(e);
                },
                ide_hex::planner::add_plain_deps,
            )
            .map_err(|e| (e.is_cancelled(), e.to_string()))
        });
        let t0 = Instant::now();
        cx.spawn(async move |this, cx| {
            while let Ok(e) = rx.recv().await {
                this.update(cx, |this, cx| {
                    match e {
                        GenEvent::Line(l) => this.push_log(l),
                        GenEvent::Step(s) => {
                            if let Run::Busy { step, .. } = &mut this.run {
                                *step = Some(s);
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
            let r = cx
                .background_executor()
                .spawn(async move {
                    worker
                        .join()
                        .unwrap_or_else(|_| Err((false, "the generator thread crashed".into())))
                })
                .await;
            log::info!(
                "new_project: {} → {:?} in {:.1} s",
                plan.generate.display(),
                r.as_ref().map_err(|e| &e.1),
                t0.elapsed().as_secs_f64()
            );
            this.update(cx, |this, cx| {
                this.ticker = None;
                match r {
                    Ok(root) => {
                        this.run = Run::Idle;
                        this.log.clear();
                        this.log_pane.clear(cx);
                        let summary = format!(
                            "Created {} in {:.1} s",
                            root.display(),
                            t0.elapsed().as_secs_f64()
                        );
                        cx.emit(NewProjectEvent::Created {
                            root,
                            fetch: plan.fetch_after_open,
                            summary: summary.into(),
                            open: Vec::new(),
                        });
                    }
                    Err((true, _)) => {
                        this.run = Run::Idle;
                        this.push_log("Cancelled: nothing was left in the location.".into());
                    }
                    Err((false, e)) => {
                        this.run = Run::Failed {
                            title: "Could not create the project".into(),
                            error: format!("{e}. Nothing was left in the location.").into(),
                        };
                    }
                }
                this.check_target(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cancel_run(&mut self, cx: &mut Context<Self>) {
        if let Run::Busy {
            cancel, cancelling, ..
        } = &mut self.run
        {
            cancel.cancel();
            *cancelling = true;
            cx.notify();
        }
    }

    // ---- what blocks Create -----------------------------------------------------------

    /// A missing prerequisite, if any (the footer says it; the PREREQUISITES section has
    /// its button).
    fn blocker(&self, cx: &App) -> Option<SharedString> {
        let spec = self.spec(cx);
        if let Err(e) = new_project::plan(&spec, &self.supported) {
            return Some(e.to_string().into());
        }
        match &self.target {
            None => return Some("Checking the location…".into()),
            Some(Err(e)) => return Some(e.to_string().into()),
            Some(Ok(_)) => {}
        }
        let Some(env) = &self.env else {
            return Some("Looking for Elixir…".into());
        };
        if !env.tc.is_usable() {
            return Some("Set up Elixir first".into());
        }
        if !self.learn && self.picked.iter().any(|p| p.loading) {
            return Some("Asking hex.pm about the packages…".into());
        }
        for pr in self.prerequisites(cx) {
            if pr.required {
                return Some(format!("Install {} first", pr.what).into());
            }
        }
        None
    }

    /// Prerequisites for the current choices: (what, why, command, required).
    fn prerequisites(&self, cx: &App) -> Vec<Prereq> {
        let mut v = Vec::new();
        let Some(env) = &self.env else { return v };
        if !env.tc.is_usable() {
            return v;
        }
        let archive = self.needed_archive(cx);
        // The Learn template's Phoenix exercise fetches Phoenix (Erlang deps: Rebar3).
        let needs_hex = if self.learn {
            self.learn_options().phoenix
        } else {
            archive.is_some() || !self.picked.is_empty()
        };
        if needs_hex && !env.archives.has_hex() {
            v.push(Prereq {
                what: "Hex".into(),
                why: "Mix's package manager: fetching dependencies and installing generators"
                    .into(),
                command: archives::install_hex_command(),
                required: true,
            });
        }
        if needs_hex && !env.rebar {
            v.push(Prereq {
                what: "Rebar3".into(),
                why: "builds Erlang dependencies (Phoenix's telemetry, for one)".into(),
                command: archives::install_rebar_command(),
                required: true,
            });
        }
        for a in [ArchiveName::PhxNew, ArchiveName::IgniterNew] {
            let needed = !self.learn
                && (archive == Some(a) || (a == ArchiveName::PhxNew && self.kind == Kind::Phoenix));
            if !needed {
                continue;
            }
            let latest = self.latest.get(&a).cloned();
            match env.archives.generator(a) {
                None => {
                    let version = latest.unwrap_or_else(|| a.tested_version().to_owned());
                    v.push(Prereq {
                        what: format!("{} {version}", a.package()).into(),
                        why: format!(
                            "the generator behind `mix {}`, installed for your user",
                            a.task()
                        )
                        .into(),
                        command: archives::install_archive_command(a, &version),
                        required: true,
                    });
                }
                Some(inst) => {
                    if let Some(l) = latest
                        .filter(|l| archives::version_key(l) > archives::version_key(&inst.version))
                    {
                        v.push(Prereq {
                            what: format!("{} {l}", a.package()).into(),
                            why: format!(
                                "{} {} is installed; {l} is out",
                                a.package(),
                                inst.version
                            )
                            .into(),
                            command: archives::install_archive_command(a, &l),
                            required: false,
                        });
                    }
                }
            }
        }
        v
    }
}

/// A prerequisite row.
struct Prereq {
    what: SharedString,
    why: SharedString,
    command: MixCommand,
    /// Create waits for it (an update does not).
    required: bool,
}

/// hex.pm: (package, Ok((latest version, default requirement, has an Igniter installer))).
fn package_facts(name: &str) -> (String, Result<(String, String, bool), String>) {
    let client = crate::hex_ui::client();
    let r = (|| {
        let p = client.package(name).map_err(|e| e.to_string())?;
        let version = p
            .value
            .latest_stable_version
            .clone()
            .or_else(|| p.value.latest_version.clone())
            .ok_or_else(|| "no releases".to_string())?;
        let requirement = ide_hex::Version::parse(&version)
            .map(|v| ide_hex::default_requirement(&v))
            .unwrap_or_else(|_| format!(">= {version}"));
        // An Igniter installer ships with packages that depend on igniter (ADR 0482).
        let installer = client
            .release(name, &version)
            .map(|r| r.value.requirements.contains_key("igniter"))
            .unwrap_or(false);
        Ok((version, requirement, installer))
    })();
    (name.to_owned(), r)
}

// ---- rendering ---------------------------------------------------------------------

/// The settings column's width (the preview takes the rest).
const SETTINGS_WIDTH: Pixels = px(460.);
/// The width of a field label in the Project section ("Location").
const FIELD_LABEL: Rems = rems(4.5);
/// The output box's height (it scrolls: every line is kept, O-01 lifted the last-32-lines
/// limit, ADR 0804).
const LOG_BOX_H: Rems = rems(20.);
/// One level of indentation in the predicted file tree.
const TREE_INDENT: f32 = 0.875;

/// A titled group: the section label, then its rows.
fn section(title: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::S2)
        .child(ui::section_label(title, cx))
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_small()
        .text_color(design::colors(cx).text_muted)
        .child(text.into())
}

fn error_text(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_small()
        .text_color(design::colors(cx).danger)
        .child(text.into())
}

/// Command lines and mix.exs tuples: the code font (ADR 0452).
fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_small()
        .child(text.into())
}

/// The key that confirms a dialog, as the platform names it.
fn enter_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "↩"
    } else {
        "Enter"
    }
}

impl NewProjectView {
    fn render_template(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let card = |id: &'static str,
                    kind: Kind,
                    title: &'static str,
                    sub: &'static str,
                    cx: &mut Context<Self>| {
            let on = !self.learn && self.kind == kind;
            div()
                .id(id)
                // A radio choice to assistive technology (and gpui-kit's driver; ADR 0622).
                .role(Role::RadioButton)
                .aria_label(title)
                .flex_1()
                .flex()
                .flex_col()
                .gap(space::S1)
                .p(space::S3)
                .rounded(radius::LG)
                .border_1()
                .border_color(if on { p.accent } else { p.border_strong })
                .when(on, |d| d.bg(p.selected_inactive))
                .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
                .cursor_pointer()
                .child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(div().text_small().text_color(p.text_muted).child(sub))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_learn(false, window, cx);
                    this.set_kind(kind, cx);
                }))
                // Observed by gpui-kit's driver (with `--features driver`; else a no-op).
                .test_support()
        };
        section("Template", cx)
            .child(
                div()
                    .flex()
                    .gap(space::S2)
                    .child(card(
                        "np-kind-phoenix",
                        Kind::Phoenix,
                        "Phoenix",
                        "Web app or API · mix phx.new",
                        cx,
                    ))
                    .child(card(
                        "np-kind-mix",
                        Kind::Mix,
                        "Elixir",
                        "Library or OTP app · mix new",
                        cx,
                    )),
            )
            .child(self.render_learn_card(cx))
            .into_any_element()
    }

    fn render_project(&self, cx: &mut Context<Self>) -> AnyElement {
        let spec = self.spec(cx);
        let (app_err, mod_err) = spec.validate_names();
        let label = |t: &'static str| div().w(FIELD_LABEL).flex_none().text_ui().child(t);
        let indent = |d: Div| {
            div()
                .flex()
                .child(div().w(FIELD_LABEL).flex_none())
                .child(d)
        };
        let err = |e: Option<String>, cx: &App| e.map(|e| indent(error_text(e, cx)));
        let target_line = match &self.target {
            Some(Ok(p)) => hint(format!("Creates {}", p.display()), cx),
            Some(Err(e)) => error_text(e.to_string(), cx),
            None => hint("Checking the location…", cx),
        };
        let field = |l: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(label(l))
                .child(div().flex_1().child(Input::new(input).small()))
        };
        section("Project", cx)
            .child(field("Name", &self.name))
            .children(err(app_err.err().map(|e| e.to_string()), cx))
            .child(field("Module", &self.module))
            .children(err(mod_err.err().map(|e| e.to_string()), cx))
            .child(
                field("Location", &self.location).child(
                    Button::new("np-browse")
                        .label("Browse…")
                        .outline()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                ),
            )
            .child(indent(target_line))
            .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.learn {
            return self.render_learn_options(cx);
        }
        let muted = design::colors(cx).text_muted;
        let weak = cx.entity().downgrade();
        let mono_font = cx.theme().mono_font_family.clone();
        let flag = |id: &'static str,
                    label: &'static str,
                    flag: &'static str,
                    on: bool,
                    enabled: bool,
                    set: fn(&mut Self, bool)| {
            let w = weak.clone();
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(
                    Checkbox::new(id)
                        .label(label)
                        .checked(on)
                        .disabled(!enabled)
                        .on_click(move |v: &bool, _, cx| {
                            let v = *v;
                            w.update(cx, |this, cx| {
                                set(this, v);
                                this.schedule_target_check(cx);
                                cx.notify();
                            })
                            .ok();
                        }),
                )
                .child(ui::spacer())
                // The generator flag this sets, as the command shows it.
                .child(
                    div()
                        .font_family(mono_font.clone())
                        .text_caption()
                        .text_color(muted)
                        .child(flag),
                )
        };
        let sup = &self.supported;
        match self.kind {
            Kind::Mix => section("Options", cx)
                .child(flag(
                    "np-sup",
                    "Supervision tree and application callback",
                    "--sup",
                    self.mix.sup,
                    !self.mix.umbrella,
                    |t, v| t.mix.sup = v,
                ))
                .child(flag(
                    "np-mix-umbrella",
                    "Umbrella project",
                    "--umbrella",
                    self.mix.umbrella,
                    true,
                    |t, v| t.mix.umbrella = v,
                ))
                .into_any_element(),
            Kind::Phoenix => {
                let o = self.phoenix;
                let db = o.database;
                let w = weak.clone();
                let dbs = ButtonGroup::new("np-db")
                    .outline()
                    .small()
                    .children(Database::ALL.iter().enumerate().map(|(i, d)| {
                        Button::new(("np-db", i))
                            .label(d.label())
                            .selected(db == *d)
                            .disabled(d.flag_value().is_none() && !sup.phx("--no-ecto"))
                    }))
                    .on_click(move |ix: &Vec<usize>, _, cx| {
                        if let Some(d) = ix.first().and_then(|i| Database::ALL.get(*i)) {
                            let d = *d;
                            w.update(cx, |this, cx| {
                                this.phoenix.database = d;
                                cx.notify();
                            })
                            .ok();
                        }
                    });
                section("Options", cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S1)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .child(div().text_ui().child("Database"))
                                    .child(ui::spacer())
                                    .child(
                                        div()
                                            .font_family(mono_font.clone())
                                            .text_caption()
                                            .text_color(muted)
                                            .child(match db.flag_value() {
                                                Some(v) => format!("--database {v}"),
                                                None => "--no-ecto".to_owned(),
                                            }),
                                    ),
                            )
                            .child(dbs),
                    )
                    .child(flag(
                        "np-html",
                        "HTML views and components",
                        "--no-html",
                        o.html,
                        sup.phx("--no-html"),
                        |t, v| t.phoenix.html = v,
                    ))
                    .child(flag(
                        "np-live",
                        "LiveView",
                        "--no-live",
                        o.live && o.html,
                        o.html && sup.phx("--no-live"),
                        |t, v| t.phoenix.live = v,
                    ))
                    .child(flag(
                        "np-tailwind",
                        "Tailwind CSS",
                        "--no-tailwind",
                        o.tailwind,
                        sup.phx("--no-tailwind"),
                        |t, v| t.phoenix.tailwind = v,
                    ))
                    .child(flag(
                        "np-esbuild",
                        "esbuild for JavaScript",
                        "--no-esbuild",
                        o.esbuild,
                        sup.phx("--no-esbuild"),
                        |t, v| t.phoenix.esbuild = v,
                    ))
                    .child(flag(
                        "np-mailer",
                        "Mailer (Swoosh)",
                        "--no-mailer",
                        o.mailer,
                        sup.phx("--no-mailer"),
                        |t, v| t.phoenix.mailer = v,
                    ))
                    .child(flag(
                        "np-dashboard",
                        "LiveDashboard",
                        "--no-dashboard",
                        o.dashboard,
                        sup.phx("--no-dashboard"),
                        |t, v| t.phoenix.dashboard = v,
                    ))
                    .child(flag(
                        "np-gettext",
                        "Gettext (translations)",
                        "--no-gettext",
                        o.gettext,
                        sup.phx("--no-gettext"),
                        |t, v| t.phoenix.gettext = v,
                    ))
                    .child(flag(
                        "np-binary-id",
                        "Binary IDs (UUID primary keys)",
                        "--binary-id",
                        o.binary_id && db != Database::None,
                        db != Database::None && sup.phx("--binary-id"),
                        |t, v| t.phoenix.binary_id = v,
                    ))
                    .child(flag(
                        "np-agents",
                        "AGENTS.md for coding agents",
                        "--no-agents-md",
                        o.agents_md,
                        sup.phx("--no-agents-md"),
                        |t, v| t.phoenix.agents_md = v,
                    ))
                    .child(flag(
                        "np-cowboy",
                        "Cowboy instead of Bandit",
                        "--adapter cowboy",
                        o.adapter == ide_mix::new_project::Adapter::Cowboy,
                        sup.phx("--adapter"),
                        |t, v| {
                            t.phoenix.adapter = if v {
                                ide_mix::new_project::Adapter::Cowboy
                            } else {
                                ide_mix::new_project::Adapter::Bandit
                            }
                        },
                    ))
                    .child(flag(
                        "np-phx-umbrella",
                        "Umbrella (domain and web apps)",
                        "--umbrella",
                        o.umbrella,
                        sup.phx("--umbrella"),
                        |t, v| t.phoenix.umbrella = v,
                    ))
                    .into_any_element()
            }
        }
    }

    fn render_toolchain(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let mut s = section("Toolchain", cx);
        match &self.env {
            None => {
                s = s.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .text_ui()
                        .text_color(p.text_muted)
                        .child(Spinner::new().xsmall().color(p.text_muted))
                        .child("Looking for Elixir…"),
                );
            }
            Some(env) if !env.tc.is_usable() => {
                let tc = env.tc.clone();
                s = s.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .p(space::S2)
                        .rounded(radius::MD)
                        .bg(p.warning_tint)
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(icon::MD)
                                .text_color(p.warning),
                        )
                        .child(div().flex_1().min_w_0().text_ui().child(
                            if env.tc.elixir.is_none() {
                                "Elixir was not found".to_owned()
                            } else {
                                format!("Elixir is not usable: {}", env.tc.summary())
                            },
                        ))
                        .child(
                            Button::new("np-setup")
                                .label("Set Up Elixir…")
                                .primary()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(NewProjectEvent::SetUpToolchain(Some(tc.clone())))
                                })),
                        ),
                );
            }
            Some(env) => {
                s = s.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .text_ui()
                        .child(
                            Icon::new(IconName::CircleCheck)
                                .size(icon::SM)
                                .text_color(p.success),
                        )
                        .child(env.tc.summary())
                        .when(self.env_loading, |d| {
                            d.child(Spinner::new().xsmall().color(p.text_muted))
                        }),
                );
                let arch: Vec<String> = env
                    .archives
                    .all
                    .iter()
                    .filter(|a| ["hex", "phx_new", "igniter_new"].contains(&a.name.as_str()))
                    .map(|a| format!("{} {}", a.name, a.version))
                    .collect();
                if !arch.is_empty() {
                    s = s.child(hint(format!("Installed: {}", arch.join(" · ")), cx));
                }
            }
        }
        for (i, pr) in self.prerequisites(cx).into_iter().enumerate() {
            let cmd = pr.command.clone();
            let title: SharedString = format!("Installing {}", pr.what).into();
            s = s.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S1)
                    .p(space::S2)
                    .rounded(radius::MD)
                    .border_1()
                    .when(pr.required, |d| {
                        d.border_color(p.warning).bg(p.warning_tint)
                    })
                    .when(!pr.required, |d| d.border_color(p.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(if pr.required {
                                ui::badge("Required", Some(Tone::Warning), cx)
                            } else {
                                ui::badge("Optional", None, cx)
                            })
                            .child(div().flex_1().min_w_0().text_ui().child(if pr.required {
                                format!("{} is needed: {}", pr.what, pr.why)
                            } else {
                                format!("Update available: {}", pr.why)
                            }))
                            .child(
                                Button::new(("np-prereq", i))
                                    .label(if pr.required {
                                        format!("Install {}", pr.what)
                                    } else {
                                        format!("Update to {}", pr.what)
                                    })
                                    .when(pr.required, |b| b.primary())
                                    .when(!pr.required, |b| b.outline())
                                    .small()
                                    .disabled(self.is_busy())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.install(title.clone(), cmd.clone(), cx)
                                    })),
                            ),
                    )
                    // The exact command the button runs.
                    .child(
                        mono(pr.command.display(), cx)
                            .text_caption()
                            .text_color(p.text_muted),
                    ),
            );
        }
        s.into_any_element()
    }

    fn render_packages(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let umbrella = self.spec(cx).umbrella();
        let mut s = section("Packages", cx);
        if umbrella {
            return s
                .child(hint(
                    "An umbrella's root holds no app's dependencies: add packages to an app \
                     once the project is open.",
                    cx,
                ))
                .into_any_element();
        }
        // Picked.
        if !self.picked.is_empty() {
            let mut list = div().flex().flex_col().gap(space::S1);
            for (i, pk) in self.picked.iter().enumerate() {
                let name = pk.name.clone();
                let status: AnyElement = if pk.loading {
                    Spinner::new()
                        .xsmall()
                        .color(p.text_muted)
                        .into_any_element()
                } else if let Some(e) = &pk.error {
                    error_text(e.clone(), cx).truncate().into_any_element()
                } else if pk.installer == Some(true) && self.installers {
                    ui::badge("Igniter installer", Some(Tone::Success), cx).into_any_element()
                } else {
                    ui::badge(pk.requirement.clone().unwrap_or_default(), None, cx)
                        .into_any_element()
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S2)
                        .h(size::ROW)
                        .px(space::S2)
                        .rounded(radius::SM)
                        .bg(p.selected_inactive)
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Package)
                                .size(icon::SM)
                                .text_color(p.text_muted),
                        )
                        .child(
                            div()
                                .text_ui()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(pk.name.clone()),
                        )
                        .child(
                            div()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(pk.version.clone().unwrap_or_default()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_small()
                                .text_color(p.text_muted)
                                .child(pk.about.clone()),
                        )
                        .child(status)
                        .child(
                            ui::icon_button(("np-unpick", i), IconName::Close, "Remove", cx)
                                .size(size::ICON_BUTTON_SM)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle(&name, "", &[], true, cx)
                                })),
                        ),
                );
            }
            s = s.child(list);
            if self.picked.iter().any(|pk| pk.installer == Some(true)) {
                s = s.child(
                    Checkbox::new("np-installers")
                        .label("Run Igniter installers (configure the package: config, supervision tree, migrations)")
                        .checked(self.installers)
                        .on_click(cx.listener(|this, v: &bool, _, cx| {
                            this.installers = *v;
                            this.after_env(cx);
                            cx.notify();
                        })),
                );
            }
        }
        s = s.child(
            Input::new(&self.query)
                .small()
                .prefix(Icon::new(IconName::Search).size(icon::SM)),
        );
        let row = |id: (&'static str, usize),
                   name: SharedString,
                   version: SharedString,
                   about: SharedString,
                   picked: bool,
                   only: &'static [&'static str],
                   runtime: bool,
                   cx: &mut Context<Self>| {
            let n = name.to_string();
            let a = about.to_string();
            let scope: Option<SharedString> = (!only.is_empty()).then(|| only.join(", ").into());
            div()
                .id(id)
                .h(size::ROW)
                .px(space::S2)
                .flex()
                .items_center()
                .gap(space::S2)
                .rounded(radius::SM)
                .cursor_pointer()
                .hover(move |s| s.bg(p.hover))
                .child(
                    Icon::new(if picked {
                        gpui_kit::assets::IconName::SquareCheck
                    } else {
                        gpui_kit::assets::IconName::Square
                    })
                    .size(icon::SM)
                    .text_color(if picked { p.accent } else { p.text_subtle }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_ui()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .child(
                    div()
                        .flex_none()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(version),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(about),
                )
                // A suggestion only for some environments says which.
                .children(scope.map(|s| ui::badge(s, None, cx)))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&n, &a, only, runtime, cx)))
        };
        let q_empty = self.query.read(cx).value().trim().is_empty();
        let mut list = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(p.border)
            .rounded(radius::MD)
            .p(space::S1);
        if q_empty {
            for (gi, (group, items)) in catalog::GROUPS.iter().enumerate() {
                list = list.child(
                    div()
                        .px(space::S2)
                        .pt(if gi == 0 { space::S0_5 } else { space::S2 })
                        .pb(space::S0_5)
                        .child(ui::section_label(*group, cx)),
                );
                for (i, it) in items.iter().enumerate() {
                    list = list.child(row(
                        ("np-suggest", gi * 100 + i),
                        it.name.into(),
                        "".into(),
                        it.about.into(),
                        self.is_picked(it.name),
                        it.only,
                        it.runtime,
                        cx,
                    ));
                }
            }
        } else if self.searching && self.found.is_empty() {
            list = list.child(
                div()
                    .p(space::S2)
                    .flex()
                    .gap(space::S2)
                    .items_center()
                    .text_ui()
                    .text_color(p.text_muted)
                    .child(Spinner::new().xsmall().color(p.text_muted))
                    .child("Searching hex.pm…"),
            );
        } else if let Some(e) = &self.search_error {
            list = list.child(
                ui::empty_state(
                    IconName::TriangleAlert,
                    "Could Not Search hex.pm",
                    e.clone(),
                    cx,
                )
                .p(space::S4),
            );
        } else if self.found.is_empty() {
            list = list.child(
                ui::empty_state(
                    IconName::Search,
                    "No Packages Found",
                    "Try another name or a shorter search.",
                    cx,
                )
                .p(space::S4),
            );
        } else {
            for (i, f) in self.found.iter().enumerate() {
                let picked = self.is_picked(&f.name);
                list = list.child(row(
                    ("np-found", i),
                    f.name.clone(),
                    f.version.clone(),
                    f.about.clone(),
                    picked,
                    &[],
                    true,
                    cx,
                ));
            }
        }
        s.child(list).into_any_element()
    }

    fn render_preview(
        &self,
        plan: &Result<Plan, String>,
        spec: &Spec,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        let Ok(plan) = plan else {
            return section("Preview", cx)
                .child(ui::empty_state(
                    IconName::TriangleAlert,
                    "Nothing to Preview Yet",
                    "Fix the project's name to see the commands and files.",
                    cx,
                ))
                .into_any_element();
        };
        let step =
            |n: usize, text: SharedString, mono_text: bool, note: Option<String>, cx: &App| {
                div()
                    .flex()
                    .gap(space::S2)
                    .child(
                        div()
                            .flex_none()
                            .size(size::ICON_BUTTON_SM)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(radius::FULL)
                            .bg(p.chip)
                            .text_caption()
                            .text_color(p.text_muted)
                            .child(format!("{n}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(space::S0_5)
                            .child(if mono_text {
                                mono(text, cx)
                                    .px(space::S2)
                                    .py(space::S1)
                                    .rounded(radius::SM)
                                    .bg(p.inset)
                                    .border_1()
                                    .border_color(p.border)
                                    .into_any_element()
                            } else {
                                div().text_ui().child(text).into_any_element()
                            })
                            .children(note.map(|n| hint(n, cx))),
                    )
            };
        let mut n = 0;
        let mut cmds = div().flex().flex_col().gap(space::S2);
        n += 1;
        cmds = cmds.child(step(
            n,
            plan.generate.display().into(),
            true,
            Some(format!(
                "Runs in a staging folder beside {}, then moves into place; Cancel or a failure leaves nothing",
                plan.target.display()
            )),
            cx,
        ));
        if !plan.plain_deps.is_empty() {
            n += 1;
            let tuples: Vec<String> = plan
                .plain_deps
                .iter()
                .map(|d| {
                    ide_hex::planner::dep_tuple(
                        &ide_hex::AddRequest {
                            only: d.only.clone(),
                            runtime: d.runtime,
                            ..ide_hex::AddRequest::new(&d.name, &d.requirement)
                        },
                        ide_hex::planner::TupleStyle::default(),
                    )
                })
                .collect();
            cmds = cmds.child(step(
                n,
                tuples.join("\n").into(),
                true,
                Some("Added to mix.exs by the dependency planner".into()),
                cx,
            ));
        }
        n += 1;
        cmds = cmds.child(step(
            n,
            format!("Trust and open {}", plan.target.display()).into(),
            false,
            None,
            cx,
        ));
        if plan.fetch_after_open {
            n += 1;
            cmds = cmds.child(step(
                n,
                "mix deps.get".into(),
                true,
                Some("In the new project, through the job queue (Run dock)".into()),
                cx,
            ));
        }
        if !plan.dropped.is_empty() {
            cmds = cmds.child(hint(
                format!(
                    "Left out (the installed generator does not list them): {}",
                    plan.dropped.join(" ")
                ),
                cx,
            ));
        }
        let paths = tree::expected(spec);
        let count = paths.iter().filter(|p| !p.ends_with('/')).count();
        let mut files = div()
            .flex()
            .flex_col()
            .font_family(cx.theme().mono_font_family.clone())
            .text_small()
            .p(space::S2)
            .rounded(radius::MD)
            .bg(p.inset)
            .border_1()
            .border_color(p.border);
        files = files.child(
            div()
                .flex()
                .gap(space::S1)
                .items_center()
                .child(
                    Icon::new(IconName::FolderOpen)
                        .size(icon::XS)
                        .text_color(p.text_muted),
                )
                .child(format!("{}/", plan.folder)),
        );
        for (depth, name, dir) in tree::display_lines(&paths) {
            files = files.child(
                div()
                    .pl(rems(TREE_INDENT * (depth as f32 + 1.)))
                    .flex()
                    .gap(space::S1)
                    .items_center()
                    .child(
                        Icon::new(if dir {
                            IconName::Folder
                        } else {
                            IconName::File
                        })
                        .size(icon::XS)
                        .text_color(p.text_subtle),
                    )
                    .child(name),
            );
        }
        let installers = !spec.installer_packages().is_empty();
        section("Preview", cx)
            .child(cmds)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(ui::badge(format!("{count} files"), None, cx))
                    .when(installers, |d| {
                        d.child(hint(
                            "plus what the Igniter installers add (listed in the output as they run)",
                            cx,
                        ))
                    }),
            )
            .child(files)
            .into_any_element()
    }

    fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let mut s = section("Output", cx);
        match &self.run {
            Run::Busy {
                title,
                command,
                step,
                started,
                ..
            } => {
                let what = match step {
                    Some(Step::Generate) | None => "running",
                    Some(Step::AddDeps) => "adding dependencies",
                    Some(Step::Move) => "moving into place",
                };
                s = s
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(Spinner::new().small().color(p.text_muted))
                            .child(
                                div()
                                    .text_ui()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.clone()),
                            )
                            .child(hint(what, cx))
                            .child(ui::badge(
                                format!("{} s", started.elapsed().as_secs()),
                                None,
                                cx,
                            )),
                    )
                    .child(mono(command.clone(), cx).text_color(p.text_muted));
            }
            Run::Failed { title, error } => {
                s = s.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::S1)
                        .p(space::S2)
                        .rounded(radius::MD)
                        .bg(p.danger_tint)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::S2)
                                .child(
                                    Icon::new(IconName::CircleX)
                                        .size(icon::SM)
                                        .text_color(p.danger),
                                )
                                .child(
                                    div()
                                        .text_ui()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title.clone()),
                                ),
                        )
                        .child(error_text(error.clone(), cx)),
                );
            }
            Run::Idle => {}
        }
        let log = div()
            .h(LOG_BOX_H)
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(radius::MD)
            .border_1()
            .border_color(p.border)
            .child(self.log_pane.view.clone());
        s.child(log).into_any_element()
    }

    /// Cancel then Create, Create last, in a footer that never scrolls (ADR 0453). Left of
    /// them: what stops Create, or the key that creates.
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        if let Run::Busy { cancelling, .. } = &self.run {
            return ui::footer(cx)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_small()
                        .text_color(p.text_muted)
                        .child("Cancel stops the generator and removes everything it wrote."),
                )
                .child(
                    Button::new("np-cancel-run")
                        .label(if *cancelling {
                            "Cancelling…"
                        } else {
                            "Cancel"
                        })
                        .outline()
                        .disabled(*cancelling)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_run(cx))),
                )
                .into_any_element();
        }
        let blocker = self.blocker(cx);
        let status: AnyElement = match blocker.clone() {
            Some(b) => div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_small()
                .text_color(p.text_muted)
                .child(b)
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(space::S1)
                .text_small()
                .text_color(p.text_muted)
                .child(ui::kbd(enter_key(), cx))
                .child("in a field creates the project")
                .into_any_element(),
        };
        ui::footer(cx)
            .child(status)
            .child(
                Button::new("np-close")
                    .label("Cancel")
                    .outline()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewProjectEvent::Close))),
            )
            .child(
                Button::new("np-create")
                    .label("Create")
                    .primary()
                    .disabled(blocker.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
            )
            .into_any_element()
    }
}

impl Render for NewProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(at) = self.opened_at.take() {
            window.on_next_frame(move |_, _| {
                log::info!(
                    "new_project.open: {:.2} ms to the first frame",
                    at.elapsed().as_secs_f64() * 1000.0
                );
            });
        }
        let p = *design::colors(cx);
        let spec = self.spec(cx);
        let plan = new_project::plan(&spec, &self.supported).map_err(|e| e.to_string());
        let header = ui::panel_header(cx)
            .text_ui()
            .font_weight(FontWeight::NORMAL)
            .text_color(p.text)
            .child(Icon::new(gpui_kit::assets::IconName::FolderPlus).size(icon::SM))
            .child(div().text_title().child("New Project"))
            .child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .child("Elixir and Phoenix, from a template"),
            )
            .child(ui::spacer())
            .child(
                ui::icon_button("np-x", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewProjectEvent::Close))),
            );
        let left = div()
            .id("np-left")
            .w(SETTINGS_WIDTH)
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(space::S4)
            .flex()
            .flex_col()
            .gap(space::S6)
            .border_r_1()
            .border_color(p.border)
            .child(self.render_template(cx))
            .child(self.render_project(cx))
            .child(self.render_options(cx))
            .child(self.render_toolchain(cx));
        let showing_log = !matches!(self.run, Run::Idle) || !self.log.is_empty();
        let right = div()
            .id("np-right")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(space::S4)
            .flex()
            .flex_col()
            .gap(space::S6)
            .when(showing_log, |d| d.child(self.render_log(cx)))
            .when(!self.learn, |d| {
                d.child(self.render_packages(cx))
                    .child(self.render_preview(&plan, &spec, cx))
            })
            .when(self.learn, |d| d.child(self.render_learn_preview(cx)));
        div()
            .id("new-project")
            .key_context("NewProject")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && !this.is_busy() {
                    cx.emit(NewProjectEvent::Close);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.editor)
            .text_ui()
            .text_color(p.text)
            .child(header)
            .child(div().flex_1().min_h_0().flex().child(left).child(right))
            .child(self.render_footer(cx))
    }
}

/// The folder a new project goes in by default: next to the open project, else the
/// user's home (checked on a worker when the wizard opens).
pub fn default_location(open_root: Option<&Path>) -> PathBuf {
    open_root
        .and_then(Path::parent)
        .map(Path::to_owned)
        .or_else(|| HostEnv::current().home())
        .unwrap_or_default()
}
