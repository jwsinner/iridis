//! The toolchain doctor and installer view in the editor area (ticket C-14; ADR 0387).
//!
//! Shows [`ide_toolchain::doctor::Report`]: what was found, where from, what the project
//! asks for, Expert support, installs under `~/.elixir-install`, and the actions. Install is
//! two clicks (the action, then Install on the plan that lists every URL and destination);
//! progress and Cancel while it runs; the result says how each archive was verified. "Add to
//! my shell profile" shows the exact lines per shell before anything is written.
//!
//! Everything that touches the disk or the network runs off the UI thread: the report on the
//! background executor, the install on its own thread reporting through a channel.

use crate::design::ui::Tone;
use crate::design::{TypeScale as _, radius};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::HostEnv;
use ide_mix::doctor::Severity;
use ide_mix::toolchain::{Method, Toolchain};
use ide_toolchain::compat::ExpertSupport;
use ide_toolchain::doctor::{self, Action, Health, Report};
use ide_toolchain::install::{self, Cancel, Installer, Outcome, Plan, Progress, Step};
use ide_toolchain::net::HttpFetcher;
use ide_toolchain::platform::{self, Platform, PlatformError};
use ide_toolchain::profile::{self, Edit};
use ide_toolchain::{Catalog, Layout, Requested, Selection, Tool};

/// Screenshots and demos only: `doctor` opens the doctor when the toolchain is resolved;
/// `confirm` also opens the plan of the first install action; `install` also starts it
/// (as if Install were clicked); `profile` also opens the shell-profile step afterwards.
/// Never set in normal use (it stands for the user's clicks).
pub const ENV_DEMO: &str = "IRIDIS_TOOLCHAIN_DEMO";

/// The demo step, if any.
pub fn demo() -> Option<String> {
    std::env::var(ENV_DEMO).ok().filter(|v| !v.is_empty())
}

/// Events for the workspace.
pub enum DoctorEvent {
    /// Back to the editors.
    Close,
    /// A toolchain was installed: resolve the project's toolchain again.
    Installed,
    /// Copy text.
    Copy(String),
}

/// One shell-profile row.
struct ProfileRow {
    edit: Edit,
    applied: bool,
    result: Option<SharedString>,
}

enum Phase {
    Loading,
    Report,
    LookingUp,
    /// The plan, and whether Hex and Rebar still need installing into `~/.mix`.
    Confirm(Box<Plan>, bool),
    Installing {
        cancel: Cancel,
        last: Progress,
        plan: Box<Plan>,
        started: Instant,
    },
    Done(Box<Outcome>),
    Failed(SharedString),
}

/// What the install thread reports.
enum Msg {
    Progress(Progress),
    Done(Result<Outcome, String>),
}

/// The doctor view.
pub struct ToolchainView {
    focus: FocusHandle,
    root: Option<PathBuf>,
    tc: Option<Arc<Toolchain>>,
    report: Option<Report>,
    requested: Arc<Requested>,
    layout: Option<Layout>,
    platform: Arc<Result<Platform, PlatformError>>,
    phase: Phase,
    profile: Option<Vec<ProfileRow>>,
    demo: Option<String>,
    /// Rebuilding the report.
    report_task: Option<Task<()>>,
    /// Planning, looking up, or editing a shell profile.
    action_task: Option<Task<()>>,
    /// The install's progress loop (never replaced while an install runs).
    install_task: Option<Task<()>>,
}

impl EventEmitter<DoctorEvent> for ToolchainView {}

impl Focusable for ToolchainView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

actions!(toolchain_view, [CloseToolchain]);

/// Escape closes the view.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        CloseToolchain,
        Some("ToolchainView"),
    )]);
}

impl ToolchainView {
    /// The doctor for `root` with its resolved toolchain (`None` while resolving).
    pub fn new(root: Option<PathBuf>, tc: Option<Arc<Toolchain>>, cx: &mut Context<Self>) -> Self {
        let mut v = Self {
            focus: cx.focus_handle(),
            root,
            tc: None,
            report: None,
            requested: Arc::new(Requested::default()),
            layout: Layout::from_env(&HostEnv::current()),
            platform: Arc::new(Err(PlatformError::UnknownLibc)),
            phase: Phase::Loading,
            profile: None,
            demo: demo(),
            report_task: None,
            action_task: None,
            install_task: None,
        };
        v.set_toolchain(tc, cx);
        v
    }

    /// Whether an install is running.
    pub fn is_installing(&self) -> bool {
        matches!(self.phase, Phase::Installing { .. })
    }

    /// A new resolution of the project's toolchain: rebuild the report (off the UI thread).
    pub fn set_toolchain(&mut self, tc: Option<Arc<Toolchain>>, cx: &mut Context<Self>) {
        self.tc = tc.clone();
        let Some(tc) = tc else {
            if matches!(self.phase, Phase::Report) {
                self.phase = Phase::Loading;
            }
            cx.notify();
            return;
        };
        let (root, layout) = (self.root.clone(), self.layout.clone());
        self.report_task = Some(cx.spawn(async move |this, cx| {
            let (report, requested, platform) = cx
                .background_executor()
                .spawn(async move {
                    let env = HostEnv::current();
                    let installs = layout.as_ref().map(Layout::discover).unwrap_or_default();
                    let requested = Requested::discover(root.as_deref(), &env);
                    let platform = platform::current();
                    let report = doctor::report(&doctor::Input {
                        toolchain: &tc,
                        installs: &installs,
                        layout: layout.as_ref(),
                        requested: &requested,
                        platform: &platform,
                    });
                    (report, requested, platform)
                })
                .await;
            this.update(cx, |this, cx| {
                this.report = Some(report);
                this.requested = Arc::new(requested);
                this.platform = Arc::new(platform);
                if matches!(this.phase, Phase::Loading) {
                    this.phase = Phase::Report;
                }
                this.demo_step(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Advances the demo (see [`ENV_DEMO`]) by one click where the view is waiting for one.
    fn demo_step(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.demo.clone() else { return };
        match (&self.phase, d.as_str()) {
            (Phase::Report, "confirm" | "install" | "profile") => {
                if let Some(Action::Install { selection, .. }) = self
                    .report
                    .as_ref()
                    .and_then(|r| {
                        r.actions
                            .iter()
                            .find(|a| matches!(a, Action::Install { .. }))
                    })
                    .cloned()
                {
                    self.confirm(selection, cx);
                } else if d == "profile"
                    && self
                        .report
                        .as_ref()
                        .is_some_and(|r| r.actions.contains(&Action::AddToShellProfile))
                {
                    self.demo = None;
                    self.show_profile(cx);
                }
            }
            (Phase::Confirm(..), "install" | "profile") => self.start_install(cx),
            (Phase::Done(_), "profile") => {
                self.demo = None;
                self.show_profile(cx);
            }
            _ => {}
        }
    }

    /// The plan for `sel` (off the UI thread), then the confirmation.
    fn confirm(&mut self, sel: Selection, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.clone() else {
            self.phase = Phase::Failed("No home directory: nowhere to install.".into());
            cx.notify();
            return;
        };
        let platform = self.platform.clone();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let plan = cx
                .background_executor()
                .spawn(async move {
                    let p = (*platform).as_ref().map_err(ToString::to_string)?;
                    let plan = install::plan(&sel, p, &layout, &layout.discover());
                    Ok::<_, String>((plan, !install::hex_installed(&HostEnv::current())))
                })
                .await;
            this.update(cx, |this, cx| {
                this.phase = match plan {
                    Ok((p, hex)) => Phase::Confirm(Box::new(p), hex),
                    Err(e) => Phase::Failed(e.into()),
                };
                this.demo_step(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Looks the request up in the publishers' lists (network, after the click), then plans.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        let (platform, requested) = (self.platform.clone(), self.requested.clone());
        self.phase = Phase::LookingUp;
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let sel = cx
                .background_executor()
                .spawn(async move {
                    let p = (*platform).as_ref().map_err(ToString::to_string)?;
                    let mut c = Catalog::pinned();
                    let online = ide_toolchain::catalog::fetch_online(&HttpFetcher::new(), p)
                        .map_err(|e| format!("Could not read the version lists: {e}"))?;
                    c.merge(online);
                    ide_toolchain::select(&requested, &c).map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |this, cx| match sel {
                Ok(s) => this.confirm(s, cx),
                Err(e) => {
                    this.phase = Phase::Failed(e.into());
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    /// Runs the confirmed plan on its own thread.
    fn start_install(&mut self, cx: &mut Context<Self>) {
        let Phase::Confirm(plan, _) = std::mem::replace(&mut self.phase, Phase::Loading) else {
            return;
        };
        let platform = match &*self.platform {
            Ok(p) => p.clone(),
            Err(e) => {
                self.phase = Phase::Failed(e.to_string().into());
                cx.notify();
                return;
            }
        };
        let cancel = Cancel::new();
        let (tx, rx) = async_channel::unbounded::<Msg>();
        let (thread_plan, thread_cancel) = ((*plan).clone(), cancel.clone());
        let spawned = std::thread::Builder::new()
            .name("iridis-toolchain-install".into())
            .spawn(move || {
                let sup = crate::services::supervisor();
                let fetcher = HttpFetcher::new();
                let installer = Installer {
                    fetcher: &fetcher,
                    sup: &sup,
                    platform: &platform,
                    cancel: thread_cancel,
                    check: true,
                    timeout: Duration::from_secs(300),
                    hex: true,
                    env: HostEnv::current(),
                };
                // At most ~20 updates a second reach the UI.
                let mut last_sent = Instant::now() - Duration::from_secs(1);
                let mut last_step = None;
                let r = installer.run(&thread_plan, &mut |p| {
                    let now = Instant::now();
                    if last_step != Some((p.step, p.tool))
                        || now.duration_since(last_sent) >= Duration::from_millis(50)
                    {
                        last_step = Some((p.step, p.tool));
                        last_sent = now;
                        let _ = tx.try_send(Msg::Progress(p));
                    }
                });
                match &r {
                    Ok(o) => log::info!(
                        "toolchain installed: {} and {} ({} bytes, {:?})",
                        o.otp_dir.display(),
                        o.elixir_dir.display(),
                        o.downloaded,
                        o.timings
                    ),
                    Err(e) => log::warn!("toolchain install failed: {e}"),
                }
                let _ = tx.try_send(Msg::Done(r.map_err(|e| e.to_string())));
            });
        if let Err(e) = spawned {
            self.phase = Phase::Failed(format!("Could not start the install: {e}").into());
            cx.notify();
            return;
        }
        self.phase = Phase::Installing {
            cancel,
            last: Progress {
                tool: None,
                step: Step::Preparing,
                done: 0,
                total: None,
            },
            plan,
            started: Instant::now(),
        };
        self.install_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let done = matches!(msg, Msg::Done(_));
                let alive = this
                    .update(cx, |this, cx| {
                        match msg {
                            Msg::Progress(p) => {
                                if let Phase::Installing { last, .. } = &mut this.phase {
                                    *last = p;
                                }
                            }
                            Msg::Done(Ok(o)) => {
                                this.phase = Phase::Done(Box::new(o));
                                cx.emit(DoctorEvent::Installed);
                                this.demo_step(cx);
                            }
                            Msg::Done(Err(e)) => this.phase = Phase::Failed(e.into()),
                        }
                        cx.notify();
                    })
                    .is_ok();
                if done || !alive {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn cancel_install(&mut self, cx: &mut Context<Self>) {
        if let Phase::Installing { cancel, .. } = &self.phase {
            cancel.cancel();
        }
        cx.notify();
    }

    /// The bin directories to put on the shell `PATH`: the install just made, else the
    /// toolchain in use when it comes from the install directory.
    fn profile_dirs(&self) -> Option<(PathBuf, PathBuf)> {
        if let Phase::Done(o) = &self.phase {
            return Some((o.elixir_dir.join("bin"), o.otp_dir.join("bin")));
        }
        let tc = self.tc.as_ref()?;
        let ex = tc
            .elixir
            .as_ref()
            .filter(|t| t.method == Method::Installed)?;
        let erl = tc.erl.as_ref()?;
        Some((ex.path.parent()?.to_owned(), erl.path.parent()?.to_owned()))
    }

    fn show_profile(&mut self, cx: &mut Context<Self>) {
        let Some((ex, otp)) = self.profile_dirs() else {
            return;
        };
        let env = HostEnv::current();
        self.profile = Some(
            profile::shells(&env)
                .into_iter()
                .map(|s| ProfileRow {
                    edit: profile::plan(s, &env, &ex, &otp),
                    applied: profile::is_applied(s, &env),
                    result: None,
                })
                .collect(),
        );
        cx.notify();
    }

    fn apply_profile(&mut self, i: usize, remove: bool, cx: &mut Context<Self>) {
        let Some(row) = self.profile.as_ref().and_then(|p| p.get(i)) else {
            return;
        };
        let edit = row.edit.clone();
        self.action_task = Some(cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    if remove {
                        profile::remove(edit.shell, &HostEnv::current(), &edit.dirs)
                    } else {
                        profile::apply(&edit)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(row) = this.profile.as_mut().and_then(|p| p.get_mut(i)) {
                    match r {
                        Ok(a) => {
                            row.applied = !remove;
                            row.result = Some(
                                match (remove, a.file, a.backup) {
                                    (true, Some(f), _) => format!("Removed from {}.", f.display()),
                                    (true, None, _) => "Removed.".to_owned(),
                                    (false, Some(f), Some(b)) => format!(
                                        "Added to {} (previous version saved as {}). New \
                                         terminals use it.",
                                        f.display(),
                                        b.display()
                                    ),
                                    (false, Some(f), None) => {
                                        format!("Created {}. New terminals use it.", f.display())
                                    }
                                    (false, None, _) => {
                                        "Your user PATH was updated. New terminals use it."
                                            .to_owned()
                                    }
                                }
                                .into(),
                            );
                        }
                        Err(e) => row.result = Some(format!("Not changed: {e}").into()),
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn copy_diagnostics(&self, cx: &mut Context<Self>) {
        if let (Some(r), Some(tc)) = (&self.report, &self.tc) {
            cx.emit(DoctorEvent::Copy(doctor::text(r, tc)));
        }
    }
}

fn health_color(h: Health, cx: &App) -> Hsla {
    let t = cx.theme();
    match h {
        Health::Ready => t.success,
        Health::Attention => t.warning,
        Health::Missing => t.danger,
    }
}

/// A titled card of the doctor's page (ADR 0453): the section label above a raised card.
fn section(title: &'static str, body: impl IntoElement, cx: &App) -> Div {
    use crate::design::{space, ui};
    div()
        .flex()
        .flex_col()
        .gap(space::S1_5)
        .child(ui::section_label(title, cx))
        .child(card(cx).child(body))
}

/// The doctor's card surface.
fn card(cx: &App) -> Div {
    use crate::design::{radius, space};
    let p = crate::design::colors(cx);
    div()
        .flex()
        .flex_col()
        .gap(space::S2)
        .p(space::S3)
        .bg(p.panel)
        .border_1()
        .border_color(p.border)
        .rounded(radius::LG)
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_048_576.0)
}

impl ToolchainView {
    fn render_found(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (muted, mono, border) = (
            theme.muted_foreground,
            theme.mono_font_family.clone(),
            theme.border,
        );
        // Column widths of the table.
        const TOOL_COL: Pixels = px(96.);
        const VERSION_COL: Pixels = px(84.);
        const SOURCE_COL: Pixels = px(190.);
        let mut table = div().flex().flex_col().text_ui();
        for (i, row) in r.tools.iter().enumerate() {
            let found = row.path.is_some();
            table = table.child(
                div()
                    .h(crate::design::size::ROW)
                    .flex()
                    .items_center()
                    .gap_3()
                    .when(i > 0, |d| d.border_t_1().border_color(border))
                    .child(
                        Icon::new(if found {
                            IconName::CircleCheck
                        } else {
                            IconName::CircleX
                        })
                        .size(crate::design::icon::SM)
                        .text_color(if found {
                            theme.success
                        } else {
                            theme.danger
                        }),
                    )
                    .child(div().w(TOOL_COL).flex_none().child(row.label))
                    .child(
                        div()
                            .w(VERSION_COL)
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(row.version.clone().unwrap_or_else(|| "—".to_owned())),
                    )
                    .child(
                        div()
                            .w(SOURCE_COL)
                            .flex_none()
                            .text_color(muted)
                            .truncate()
                            .child(row.source.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_small()
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(
                                row.path
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_default(),
                            ),
                    ),
            );
        }
        table
    }

    fn render_actions(&self, r: &Report, cx: &mut Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let mut col = div().flex().flex_col().gap_2();
        for (i, a) in r.actions.iter().enumerate() {
            if *a == Action::AddToShellProfile && self.profile.is_some() {
                continue;
            }
            let row = match a {
                Action::Install {
                    selection,
                    suggested_by,
                    ..
                } => {
                    let sel = selection.clone();
                    let note: SharedString = match suggested_by {
                        Some(f) => format!(
                            "Suggested by {}. Prebuilt, verified by SHA-256, installed for \
                             you only (no administrator rights).",
                            f.file_name().map_or_else(
                                || f.display().to_string(),
                                |n| n.to_string_lossy().into_owned()
                            )
                        )
                        .into(),
                        None => "The newest pair Iridis and Expert support. Prebuilt, verified \
                                 by SHA-256, installed for you only (no administrator rights)."
                            .into(),
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Button::new(("tc-install", i))
                                .label(format!(
                                    "Install Elixir {} on Erlang/OTP {}…",
                                    selection.elixir, selection.otp
                                ))
                                .primary()
                                .small()
                                .disabled(r.platform_error.is_some())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.confirm(sel.clone(), cx)
                                })),
                        )
                        .child(div().flex_1().text_small().text_color(muted).child(note))
                }
                Action::LookUpAndInstall { requested, .. } => div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new(("tc-lookup", i))
                            .label(format!("Find {requested} and install…"))
                            .primary()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.look_up(cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_small()
                            .text_color(muted)
                            .child("Reads the publishers' version lists (network), then shows the plan."),
                    ),
                Action::RunManager { command } => {
                    let c = command.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            Button::new(("tc-manager", i))
                                .label(format!("Copy \"{command}\""))
                                .icon(IconName::Copy)
                                .outline()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(DoctorEvent::Copy(c.clone()))
                                })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_small()
                                .text_color(muted)
                                .child("Your version manager can install the declared versions; run this in the project."),
                        )
                }
                Action::AddToShellProfile => div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new(("tc-profile", i))
                            .label("Add to my shell profile…")
                            .outline()
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.show_profile(cx))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_small()
                            .text_color(muted)
                            .child("Iridis already uses this toolchain; this is for your terminals. Shows the lines first."),
                    ),
            };
            col = col.child(row);
        }
        col
    }

    fn render_phase(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (muted, mono, border, warning, danger, success, accent, bg2) = (
            theme.muted_foreground,
            theme.mono_font_family.clone(),
            theme.border,
            theme.warning,
            theme.danger,
            theme.success,
            theme.primary,
            theme.muted,
        );
        let _ = border;
        let panel = || card(cx);
        let el = match &self.phase {
            Phase::Loading | Phase::Report => return None,
            Phase::LookingUp => panel().child(
                div()
                    .text_ui()
                    .child("Reading the publishers' version lists…"),
            ),
            Phase::Confirm(plan, hex) => {
                let s = &plan.selection;
                panel()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Install {}?", s.label())),
                    )
                    .child(div().text_ui().text_color(muted).child(s.reason.clone()))
                    .children(plan.describe().into_iter().map(|l| {
                        div()
                            .text_small()
                            .font_family(mono.clone())
                            .px_2()
                            .py_1()
                            .bg(bg2)
                            .rounded(radius::SM)
                            .child(l)
                    }))
                    .when(*hex, |d| {
                        d.child(div().text_ui().child(
                            "Then Mix installs Hex and Rebar into ~/.mix (mix local.hex --force, \
                             mix local.rebar --force; Mix checks Hex's signature).",
                        ))
                    })
                    .child(div().text_ui().child(
                        "Nothing is added to your shell files and nothing in this folder runs. \
                         Iridis uses the new toolchain for the processes it starts; the same \
                         directories work from a terminal (see \"Add to my shell profile\").",
                    ))
                    .children(
                        s.warnings
                            .iter()
                            .map(|w| div().text_ui().text_color(warning).child(w.clone())),
                    )
            }
            Phase::Installing {
                last,
                plan,
                started,
                ..
            } => {
                let what = match last.tool {
                    Some(Tool::Otp) => format!(" Erlang/OTP {}", plan.selection.otp),
                    Some(Tool::Elixir) => format!(" Elixir {}", plan.selection.elixir),
                    None => String::new(),
                };
                let frac = match (last.step, last.total) {
                    (Step::Download, Some(t)) if t > 0 => Some(last.done as f32 / t as f32),
                    _ => None,
                };
                let detail = match (last.step, last.total) {
                    (Step::Download, Some(t)) => format!("{} of {}", mb(last.done), mb(t)),
                    (Step::Download, None) => mb(last.done),
                    (Step::Extract, _) => format!("{} files", last.done),
                    _ => String::new(),
                };
                panel()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(IconName::LoaderCircle).small())
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("{}{what}…", last.step.label())),
                            )
                            .child(div().text_ui().text_color(muted).child(detail))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_small()
                                    .text_color(muted)
                                    .child(format!("{:.0} s", started.elapsed().as_secs_f32())),
                            ),
                    )
                    .child(
                        div()
                            .h(crate::design::space::S1_5)
                            .w_full()
                            .bg(bg2)
                            .rounded(radius::FULL)
                            .child(
                                div()
                                    .h_full()
                                    .rounded(radius::FULL)
                                    .bg(accent)
                                    .w(relative(frac.unwrap_or(0.0).clamp(0.0, 1.0))),
                            ),
                    )
                    .child(div().text_small().text_color(muted).child(
                        "Cancel removes everything this install created; nothing is left half \
                         installed.",
                    ))
            }
            Phase::Done(o) => {
                let secs: f64 = o.timings.iter().map(|(_, d)| d.as_secs_f64()).sum();
                panel()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_color(success)
                            .child(Icon::new(IconName::CircleCheck).small())
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!(
                                "Installed in {secs:.0} s ({} downloaded). Iridis now uses it \
                                 for this project.",
                                mb(o.downloaded)
                            ))),
                    )
                    .children(o.installed.iter().map(|(t, dir, by)| {
                        div()
                            .text_small()
                            .font_family(mono.clone())
                            .child(format!("{t}: {} — {by}", dir.display()))
                    }))
                    .children(o.reused.iter().map(|dir| {
                        div()
                            .text_small()
                            .font_family(mono.clone())
                            .text_color(muted)
                            .child(format!("reused: {}", dir.display()))
                    }))
                    .children(
                        o.notes
                            .iter()
                            .map(|n| div().text_ui().text_color(warning).child(n.clone())),
                    )
                    .when(self.profile.is_none(), |d| {
                        d.child(
                            div().flex().child(
                                Button::new("tc-done-profile")
                                    .label("Add to my shell profile…")
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| this.show_profile(cx))),
                            ),
                        )
                    })
            }
            Phase::Failed(e) => panel().child(div().text_ui().text_color(danger).child(e.clone())),
        };
        Some(el.into_any_element())
    }

    fn render_profile(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let rows = self.profile.as_ref()?;
        let theme = cx.theme();
        let (muted, mono, border, bg2) = (
            theme.muted_foreground,
            theme.mono_font_family.clone(),
            theme.border,
            theme.muted,
        );
        let mut col = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(border)
            .rounded(radius::MD)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Add to my shell profile"),
            )
            .child(div().text_ui().text_color(muted).child(
                "Optional: Iridis already uses this toolchain. This puts it on your terminals' \
                 PATH. Exactly these lines are written; the previous file is kept as \
                 .iridis-backup, and Remove takes the block out again.",
            ));
        for (i, row) in rows.iter().enumerate() {
            let target = row.edit.file.as_ref().map_or_else(
                || row.edit.shell.name().to_owned(),
                |f| f.display().to_string(),
            );
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_ui()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row.edit.shell.name()),
                            )
                            .child(
                                div()
                                    .text_small()
                                    .font_family(mono.clone())
                                    .text_color(muted)
                                    .child(target),
                            )
                            .child(div().flex_1())
                            .child(if row.applied {
                                Button::new(("tc-prof-remove", i))
                                    .label("Remove")
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_profile(i, true, cx)
                                    }))
                            } else {
                                Button::new(("tc-prof-add", i))
                                    .label("Add These Lines")
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.apply_profile(i, false, cx)
                                    }))
                            }),
                    )
                    .child(
                        div()
                            .text_small()
                            .font_family(mono.clone())
                            .whitespace_normal()
                            .p_2()
                            .bg(bg2)
                            .rounded(radius::SM)
                            .children(row.edit.lines.lines().map(|l| div().child(l.to_owned()))),
                    )
                    .children(
                        row.result
                            .clone()
                            .map(|r| div().text_small().text_color(muted).child(r)),
                    ),
            );
        }
        Some(col.into_any_element())
    }
}

impl ToolchainView {
    /// The confirm step's and the install's actions, in a footer that never scrolls away
    /// (U-01's primary-action rule; ADR 0453).
    fn render_footer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::design::ui;
        let p = *crate::design::colors(cx);
        let footer = match &self.phase {
            Phase::Confirm(plan, _) => ui::footer(cx)
                .child(
                    div()
                        .flex_1()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(format!("Install {}", plan.selection.label())),
                )
                .child(
                    Button::new("tc-confirm-cancel")
                        .label("Cancel")
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.phase = Phase::Report;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("tc-confirm")
                        .label(if plan.is_noop() {
                            "Use It"
                        } else {
                            "Download and Install"
                        })
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| this.start_install(cx))),
                ),
            Phase::Installing { cancel, .. } => ui::footer(cx)
                .child(
                    div()
                        .flex_1()
                        .text_small()
                        .text_color(p.text_muted)
                        .child("Cancel removes everything this install created."),
                )
                .child(
                    Button::new("tc-cancel")
                        .label(if cancel.is_cancelled() {
                            "Cancelling…"
                        } else {
                            "Cancel"
                        })
                        .outline()
                        .disabled(cancel.is_cancelled())
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_install(cx))),
                ),
            Phase::Failed(_) => {
                ui::footer(cx).child(Button::new("tc-back").label("Back").outline().on_click(
                    cx.listener(|this, _, _, cx| {
                        this.phase = Phase::Report;
                        cx.notify();
                    }),
                ))
            }
            _ => return None,
        };
        Some(footer.into_any_element())
    }
}

impl Render for ToolchainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::design::{TypeScale as _, icon, space, ui};
        let p = *crate::design::colors(cx);
        let (bg, muted, warning) = (p.editor, p.text_muted, p.warning);
        let header = ui::panel_header(cx)
            .text_ui()
            .font_weight(FontWeight::NORMAL)
            .text_color(p.text)
            .child(Icon::new(IconName::SquareTerminal).size(icon::SM))
            .child(div().text_title().child("Elixir Toolchain"))
            .child(ui::spacer())
            .child(
                Button::new("tc-copy")
                    .label("Copy Diagnostics")
                    .icon(IconName::Copy)
                    .ghost()
                    .small()
                    .disabled(self.report.is_none())
                    .on_click(cx.listener(|this, _, _, cx| this.copy_diagnostics(cx))),
            )
            .child(
                ui::icon_button("tc-close", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DoctorEvent::Close))),
            );
        let body: AnyElement = match &self.report {
            None => div()
                .text_ui()
                .text_color(muted)
                .child(if self.tc.is_none() {
                    "Resolving the project's toolchain…"
                } else {
                    "Checking…"
                })
                .into_any_element(),
            Some(r) => {
                let hc = health_color(r.health, cx);
                let expert: SharedString = match &r.expert {
                    ExpertSupport::Yes => format!(
                        "Expert {} (language server) supports this toolchain.",
                        ide_mix::EXPERT.version
                    )
                    .into(),
                    ExpertSupport::Caveat(c) => format!(
                        "Expert {} supports this toolchain. {c}",
                        ide_mix::EXPERT.version
                    )
                    .into(),
                    ExpertSupport::No(why) => why.clone().into(),
                    ExpertSupport::Unknown => {
                        "Expert support: unknown until Elixir and Erlang/OTP are found.".into()
                    }
                };
                let installing = !matches!(self.phase, Phase::Report | Phase::Loading);
                let has_actions = r
                    .actions
                    .iter()
                    .any(|a| *a != Action::AddToShellProfile || self.profile.is_none());
                let tint = match r.health {
                    Health::Ready => Tone::Success,
                    Health::Attention => Tone::Warning,
                    Health::Missing => Tone::Danger,
                }
                .tint(cx);
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S5)
                    .w_full()
                    .max_w(rems(52.))
                    .child(
                        card(cx)
                            .flex_row()
                            .items_center()
                            .gap(space::S3)
                            .p(space::S4)
                            .child(
                                div()
                                    .size(rems(2.5))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(radius::FULL)
                                    .bg(tint)
                                    .text_color(hc)
                                    .child(
                                        Icon::new(match r.health {
                                            Health::Ready => IconName::CircleCheck,
                                            Health::Attention => IconName::TriangleAlert,
                                            Health::Missing => IconName::CircleX,
                                        })
                                        .size(icon::LG),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(space::S0_5)
                                    .child(div().text_title().child(r.headline.clone()))
                                    .child(div().text_small().text_color(muted).child(
                                        if r.untrusted {
                                            "Restricted folder: versions were read from files \
                                             and nothing was run. Installing is your own action; \
                                             it runs nothing from this folder."
                                        } else {
                                            "The toolchain Iridis uses for this project's builds, \
                                             tests, IEx and the language server."
                                        },
                                    )),
                            ),
                    )
                    .children(self.render_phase(cx))
                    .children(self.render_profile(cx))
                    .when(!installing && has_actions, |d| {
                        d.child(section("What you can do", self.render_actions(r, cx), cx))
                    })
                    .when_some(r.platform_error.clone(), |d, e| {
                        d.child(div().text_ui().text_color(warning).child(e))
                    })
                    .child(section("Found", self.render_found(r, cx), cx))
                    .child(section(
                        "The project asks for",
                        div()
                            .text_ui()
                            .children(if r.requested.is_empty() {
                                vec![div().text_color(muted).child(
                            "No version files (.tool-versions, mise.toml, .elixir-version): any \
                             supported pair works.",
                        )]
                            } else {
                                r.requested.iter().map(|l| div().child(l.clone())).collect()
                            })
                            .children(
                                r.mismatches
                                    .iter()
                                    .map(|m| div().text_ui().text_color(warning).child(m.clone())),
                            ),
                        cx,
                    ))
                    .child(section(
                        "Support",
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S1)
                            .child(div().child(r.window.clone()))
                            .child(div().text_color(muted).child(expert)),
                        cx,
                    ))
                    .when(!r.problems.is_empty(), |d| {
                        d.child(section(
                            "Details",
                            div()
                                .flex()
                                .flex_col()
                                .gap(space::S2)
                                .children(r.problems.iter().map(|(sev, msg, fix)| {
                                    let c = match sev {
                                        Severity::Error => cx.theme().danger,
                                        Severity::Warning => cx.theme().warning,
                                        Severity::Info => cx.theme().muted_foreground,
                                    };
                                    div()
                                        .flex()
                                        .flex_col()
                                        .text_ui()
                                        .child(div().text_color(c).child(msg.clone()))
                                        .children(fix.clone().map(|f| {
                                            div()
                                                .text_small()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(f)
                                        }))
                                })),
                            cx,
                        ))
                    })
                    .child(section(
                        "Installed by Iridis or the official installer",
                        div()
                            .flex()
                            .flex_col()
                            .gap(space::S1)
                            .child(
                                div().text_small().text_color(muted).child(
                                    r.install_root
                                        .as_ref()
                                        .map(|p| p.display().to_string())
                                        .unwrap_or_default(),
                                ),
                            )
                            .children(if r.installs.is_empty() {
                                vec![
                                    div()
                                        .text_color(muted)
                                        .child("Nothing installed there yet."),
                                ]
                            } else {
                                r.installs.iter().map(|l| div().child(l.clone())).collect()
                            }),
                        cx,
                    ))
                    .into_any_element()
            }
        };
        div()
            .id("toolchain-view")
            .key_context("ToolchainView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseToolchain, _, cx| cx.emit(DoctorEvent::Close)))
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(header)
            .child(
                div()
                    .id("toolchain-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(space::S6)
                    .py(space::S5)
                    .child(body),
            )
            .children(self.render_footer(cx))
    }
}
