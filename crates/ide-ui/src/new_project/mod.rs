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
        subs.push(
            cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.name_changed(window, cx);
                }
            }),
        );
        subs.push(
            cx.subscribe_in(&module, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                    let _ = this;
                }
            }),
        );
        subs.push(
            cx.subscribe_in(&location, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.schedule_target_check(cx);
                }
            }),
        );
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
        if self.kind == Kind::Phoenix {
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
        Spec {
            kind: self.kind,
            mix: self.mix,
            phoenix: self.phoenix,
            app,
            module: (!module.is_empty()).then_some(module),
            location,
            packages: self.picked.iter().map(Picked::package).collect(),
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
        self.log.push_back(l.into());
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(env) = self.env.clone() else { return };
        if self.is_busy() || self.blocker(cx).is_some() {
            return;
        }
        let spec = self.spec(cx);
        let Ok(plan) = new_project::plan(&spec, &self.supported) else {
            return;
        };
        let cancel = Cancel::new();
        self.log.clear();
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
                        let summary = format!(
                            "Created {} in {:.1} s",
                            root.display(),
                            t0.elapsed().as_secs_f64()
                        );
                        cx.emit(NewProjectEvent::Created {
                            root,
                            fetch: plan.fetch_after_open,
                            summary: summary.into(),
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
        if self.picked.iter().any(|p| p.loading) {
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
        let needs_hex = archive.is_some() || !self.picked.is_empty();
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
            let needed =
                archive == Some(a) || (a == ArchiveName::PhxNew && self.kind == Kind::Phoenix);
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

fn section(title: &'static str, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    div().flex().flex_col().gap_2().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(muted)
            .child(title),
    )
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .font_family(theme.mono_font_family.clone())
        .text_sm()
        .child(text.into())
}

impl NewProjectView {
    fn render_template(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, primary, muted, hover) = (
            theme.border,
            theme.primary,
            theme.muted_foreground,
            theme.list_hover,
        );
        let card = |id: &'static str,
                    kind: Kind,
                    title: &'static str,
                    sub: &'static str,
                    cx: &mut Context<Self>| {
            let on = self.kind == kind;
            div()
                .id(id)
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(if on { primary } else { border })
                .when(on, |d| d.bg(primary.opacity(0.08)))
                .when(!on, |d| d.hover(move |s| s.bg(hover)))
                .cursor_pointer()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().text_xs().text_color(muted).child(sub))
                .on_click(cx.listener(move |this, _, _, cx| this.set_kind(kind, cx)))
        };
        section("TEMPLATE", cx)
            .child(
                div()
                    .flex()
                    .gap_2()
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
            .into_any_element()
    }

    fn render_project(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let danger = theme.danger;
        let spec = self.spec(cx);
        let (app_err, mod_err) = spec.validate_names();
        let label = |t: &'static str| div().w(px(72.)).flex_none().text_sm().child(t);
        let err =
            |e: Option<String>| e.map(|e| div().pl(px(80.)).text_xs().text_color(danger).child(e));
        let target_line: AnyElement = match &self.target {
            Some(Ok(p)) => hint(format!("Creates {}", p.display()), cx).into_any_element(),
            Some(Err(e)) => div()
                .text_xs()
                .text_color(danger)
                .child(e.to_string())
                .into_any_element(),
            None => hint("Checking the location…", cx).into_any_element(),
        };
        section("PROJECT", cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(label("Name"))
                    .child(div().flex_1().child(Input::new(&self.name).small())),
            )
            .children(err(app_err.err().map(|e| e.to_string())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(label("Module"))
                    .child(div().flex_1().child(Input::new(&self.module).small())),
            )
            .children(err(mod_err.err().map(|e| e.to_string())))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(label("Location"))
                    .child(div().flex_1().child(Input::new(&self.location).small()))
                    .child(
                        Button::new("np-browse")
                            .label("Browse…")
                            .outline()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
            )
            .child(div().pl(px(80.)).child(target_line))
            .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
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
                .gap_2()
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
                .child(div().flex_1())
                .child(div().text_xs().opacity(0.6).child(flag))
        };
        let sup = &self.supported;
        match self.kind {
            Kind::Mix => section("OPTIONS", cx)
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
                section("OPTIONS", cx)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_sm().child("Database"))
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
        let theme = cx.theme();
        let (muted, warn, success, border) = (
            theme.muted_foreground,
            theme.warning,
            theme.success,
            theme.border,
        );
        let mut s = section("TOOLCHAIN", cx);
        match &self.env {
            None => {
                s = s.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_sm()
                        .text_color(muted)
                        .child(Spinner::new().xsmall().color(muted))
                        .child("Looking for Elixir…"),
                );
            }
            Some(env) if !env.tc.is_usable() => {
                let tc = env.tc.clone();
                s = s.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::TriangleAlert).small().text_color(warn))
                        .child(div().flex_1().text_sm().child(if env.tc.elixir.is_none() {
                            "Elixir was not found".to_owned()
                        } else {
                            format!("Elixir is not usable: {}", env.tc.summary())
                        }))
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
                        .gap_2()
                        .text_sm()
                        .child(Icon::new(IconName::CircleCheck).small().text_color(success))
                        .child(env.tc.summary())
                        .when(self.env_loading, |d| {
                            d.child(Spinner::new().xsmall().color(muted))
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
        for (i, p) in self.prerequisites(cx).into_iter().enumerate() {
            let cmd = p.command.clone();
            let title: SharedString = format!("Installing {}", p.what).into();
            s = s.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(if p.required {
                        warn.opacity(0.6)
                    } else {
                        border
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().text_sm().child(if p.required {
                                format!("{} is needed: {}", p.what, p.why)
                            } else {
                                format!("Update available: {}", p.why)
                            }))
                            .child(
                                Button::new(("np-prereq", i))
                                    .label(if p.required {
                                        format!("Install {}", p.what)
                                    } else {
                                        format!("Update to {}", p.what)
                                    })
                                    .when(p.required, |b| b.primary())
                                    .when(!p.required, |b| b.outline())
                                    .small()
                                    .disabled(self.is_busy())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.install(title.clone(), cmd.clone(), cx)
                                    })),
                            ),
                    )
                    .child(mono(p.command.display(), cx).text_xs().text_color(muted)),
            );
        }
        s.into_any_element()
    }

    fn render_packages(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, hover, primary, success, danger) = (
            theme.muted_foreground,
            theme.border,
            theme.list_hover,
            theme.primary,
            theme.success,
            theme.danger,
        );
        let umbrella = self.spec(cx).umbrella();
        let mut s = section("PACKAGES", cx);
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
            let mut list = div().flex().flex_col().gap_1();
            for (i, p) in self.picked.iter().enumerate() {
                let name = p.name.clone();
                let status: AnyElement = if p.loading {
                    Spinner::new().xsmall().color(muted).into_any_element()
                } else if let Some(e) = &p.error {
                    div()
                        .text_xs()
                        .text_color(danger)
                        .truncate()
                        .child(e.clone())
                        .into_any_element()
                } else if p.installer == Some(true) && self.installers {
                    div()
                        .text_xs()
                        .px_1()
                        .rounded_sm()
                        .bg(success.opacity(0.15))
                        .text_color(success)
                        .child("Igniter installer")
                        .into_any_element()
                } else {
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(p.requirement.clone().unwrap_or_default())
                        .into_any_element()
                };
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .bg(primary.opacity(0.06))
                        .child(Icon::new(gpui_kit::assets::IconName::Package).small())
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(p.name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(p.version.clone().unwrap_or_default()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(muted)
                                .child(p.about.clone()),
                        )
                        .child(status)
                        .child(
                            Button::new(("np-unpick", i))
                                .icon(IconName::Close)
                                .ghost()
                                .xsmall()
                                .tooltip("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle(&name, "", &[], true, cx)
                                })),
                        ),
                );
            }
            s = s.child(list);
            if self.picked.iter().any(|p| p.installer == Some(true)) {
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
                .prefix(Icon::new(IconName::Search).small()),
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
            div()
                .id(id)
                .h(px(26.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(
                    Icon::new(if picked {
                        gpui_kit::assets::IconName::SquareCheck
                    } else {
                        gpui_kit::assets::IconName::Square
                    })
                    .small()
                    .text_color(if picked { primary } else { muted }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name),
                )
                .child(div().flex_none().text_xs().text_color(muted).child(version))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(about),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&n, &a, only, runtime, cx)))
        };
        let q_empty = self.query.read(cx).value().trim().is_empty();
        let mut list = div()
            .flex()
            .flex_col()
            .border_1()
            .border_color(border)
            .rounded_md()
            .p_1();
        if q_empty {
            for (gi, (group, items)) in catalog::GROUPS.iter().enumerate() {
                list = list.child(
                    div()
                        .px_2()
                        .pt(px(if gi == 0 { 2. } else { 6. }))
                        .text_xs()
                        .text_color(muted)
                        .child(*group),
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
                    .p_2()
                    .flex()
                    .gap_2()
                    .items_center()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new().xsmall().color(muted))
                    .child("Searching hex.pm…"),
            );
        } else if let Some(e) = &self.search_error {
            list = list.child(div().p_2().text_sm().text_color(danger).child(e.clone()));
        } else if self.found.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_sm()
                    .text_color(muted)
                    .child("No packages found"),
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
        let theme = cx.theme();
        let (muted, border, code_bg) = (theme.muted_foreground, theme.border, theme.secondary);
        let Ok(plan) = plan else {
            return section("PREVIEW", cx)
                .child(hint("Fix the name to see the commands and files.", cx))
                .into_any_element();
        };
        let step =
            |n: usize, text: SharedString, mono_text: bool, note: Option<String>, cx: &App| {
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_none()
                            .w(px(18.))
                            .text_xs()
                            .text_color(muted)
                            .pt(px(2.))
                            .child(format!("{n}")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(if mono_text {
                                mono(text, cx)
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(code_bg)
                                    .into_any_element()
                            } else {
                                div().text_sm().child(text).into_any_element()
                            })
                            .children(note.map(|n| hint(n, cx))),
                    )
            };
        let mut n = 0;
        let mut cmds = div().flex().flex_col().gap_2();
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
                Some("In the new project, through the job queue (RUN dock)".into()),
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
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(border);
        files = files.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(Icon::new(IconName::FolderOpen).xsmall().text_color(muted))
                .child(format!("{}/", plan.folder)),
        );
        for (depth, name, dir) in tree::display_lines(&paths) {
            files = files.child(
                div()
                    .pl(px(14. * (depth as f32 + 1.)))
                    .flex()
                    .gap_1()
                    .items_center()
                    .when(dir, |d| {
                        d.child(Icon::new(IconName::Folder).xsmall().text_color(muted))
                    })
                    .when(!dir, |d| {
                        d.child(Icon::new(IconName::File).xsmall().text_color(muted))
                    })
                    .child(name),
            );
        }
        let installers = !spec.installer_packages().is_empty();
        section("PREVIEW", cx)
            .child(cmds)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().child(format!("{count} files")))
                    .when(installers, |d| {
                        d.child(hint(
                            "plus what the Igniter installers add (listed in the log as they run)",
                            cx,
                        ))
                    }),
            )
            .child(files)
            .into_any_element()
    }

    fn render_log(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, border) = (theme.muted_foreground, theme.danger, theme.border);
        let mut s = section("OUTPUT", cx);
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
                            .gap_2()
                            .child(Spinner::new().small().color(muted))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.clone()),
                            )
                            .child(hint(
                                format!("{what} · {} s", started.elapsed().as_secs()),
                                cx,
                            )),
                    )
                    .child(mono(command.clone(), cx).text_xs().text_color(muted));
            }
            Run::Failed { title, error } => {
                s = s.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Icon::new(IconName::CircleX).small().text_color(danger))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title.clone()),
                                ),
                        )
                        .child(div().text_sm().text_color(danger).child(error.clone())),
                );
            }
            Run::Idle => {}
        }
        let mut log = div()
            .flex()
            .flex_col()
            .font_family(theme.mono_font_family.clone())
            .text_xs()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(border);
        // The last lines (the view scrolls; older ones are in the IDE log).
        let skip = self.log.len().saturating_sub(120);
        for l in self.log.iter().skip(skip) {
            log = log.child(div().child(l.clone()));
        }
        s.child(log).into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, border, bg) = (theme.muted_foreground, theme.border, theme.background);
        let bar = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_t_1()
            .border_color(border)
            .bg(bg);
        if let Run::Busy { cancelling, .. } = &self.run {
            return bar
                .child(div().flex_1())
                .child(
                    Button::new("np-cancel-run")
                        .label(if *cancelling {
                            "Cancelling…"
                        } else {
                            "Cancel"
                        })
                        .outline()
                        .small()
                        .disabled(*cancelling)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_run(cx))),
                )
                .into_any_element();
        }
        let blocker = self.blocker(cx);
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_sm()
                .text_color(muted)
                .children(blocker.clone()),
        )
        .child(
            Button::new("np-close")
                .label("Cancel")
                .ghost()
                .small()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(NewProjectEvent::Close))),
        )
        .child(
            Button::new("np-create")
                .label("Create")
                .primary()
                .small()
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
        let theme = cx.theme();
        let (bg, border, muted) = (theme.background, theme.border, theme.muted_foreground);
        let spec = self.spec(cx);
        let plan = new_project::plan(&spec, &self.supported).map_err(|e| e.to_string());
        let header = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_4()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(IconName::FolderOpen).small())
            .child(div().font_weight(FontWeight::SEMIBOLD).child("New Project"))
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Elixir and Phoenix, from a template"),
            )
            .child(div().flex_1())
            .child(
                Button::new("np-x")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .tooltip("Close (Escape)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(NewProjectEvent::Close))),
            );
        let left = div()
            .id("np-left")
            .w(px(460.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p_4()
            .flex()
            .flex_col()
            .gap_5()
            .border_r_1()
            .border_color(border)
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
            .p_4()
            .flex()
            .flex_col()
            .gap_5()
            .when(showing_log, |d| d.child(self.render_log(cx)))
            .child(self.render_packages(cx))
            .child(self.render_preview(&plan, &spec, cx));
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
            .bg(bg)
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
