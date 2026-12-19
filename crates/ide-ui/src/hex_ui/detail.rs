//! The package view in the editor area (W12 steps 3–7; checklist steps 4–8): detail with
//! provenance, the add form, and the preview of the `mix.exs` edit. The workspace reads
//! the target text (open document or disk), plans and applies (`workspace_hex.rs`); this
//! view only collects the request and shows the answers.
//!
//! Preview Change, Add Dependency and Cancel live in a footer that never scrolls away
//! (U-01's rule for confirm steps, ADR 0444): the founder did not find Add Dependency below
//! the diff. A declared package also gets Remove… in the header (C-15).

use crate::design::{TypeScale as _, radius, size};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffFile, DiffMode, DiffState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_hex::api::{ApiError, Package};
use ide_hex::planner::{AddRequest, Candidate, DepEntry, EditPlan, Target};
use ide_hex::version::{Requirement, Version, default_requirement, exact_requirement};
use ide_hex::{Fetched, docs};
use ide_mix::project::ProjectModel;

use super::{client, provenance_lines};

/// The form's label column and the indent of a note under a field.
const LABEL_COL: Pixels = px(96.);
const LABEL_INDENT: Pixels = px(104.);
/// The requirement field's width and the preview diff's height.
const REQUIREMENT_W: Pixels = px(180.);
const DIFF_H: Pixels = px(220.);

/// The planner's answer as the view shows it.
pub enum PreviewState {
    /// Computing.
    Planning,
    /// An edit: the diff of the whole file (so line numbers are right), the plan, the
    /// command that would follow.
    Edit {
        /// The plan (applied as is, after its own check).
        plan: Arc<EditPlan>,
        /// The diff (parsed off the UI thread).
        diff: Entity<DiffState>,
        /// `mix deps.get` and where.
        command: SharedString,
    },
    /// Already declared.
    Declared(Vec<DepEntry>),
    /// Only a tuple to copy.
    CopyOnly {
        /// The tuple.
        tuple: SharedString,
        /// Why.
        reason: SharedString,
        /// Places to look.
        candidates: Vec<Candidate>,
    },
    /// Planning failed (bad request, unreadable file, changed since).
    Failed(SharedString),
    /// Confirmed: the snapshot, the edit and the save before the fetch (C-13) are under
    /// way; the text says which.
    Applying(SharedString),
}

/// Events for the workspace.
pub enum PackageEvent {
    /// Back to the editors.
    Close,
    /// Plan `req` against this `mix.exs`.
    Preview(PathBuf, AddRequest),
    /// Apply the plan to this `mix.exs` (trusted only; the workspace checks).
    Apply(PathBuf, Arc<EditPlan>),
    /// Open a file at a zero-based line.
    Goto(PathBuf, u32),
    /// Open a URL in the system browser.
    Url(String),
    /// Ask to trust the folder (adding a dependency needs it).
    Trust,
    /// Copy text.
    Copy(String),
    /// Remove this declared package (C-15): the package and the `mix.exs` declaring it.
    Remove(String, Option<PathBuf>),
}

/// The package view.
pub struct PackageView {
    name: String,
    package: Option<Fetched<Package>>,
    error: Option<(SharedString, bool)>,
    model: Option<Arc<ProjectModel>>,
    targets: Vec<Target>,
    target: Option<usize>,
    current_file: Option<PathBuf>,
    trusted: bool,
    include_pre: bool,
    release: Option<String>,
    /// The chosen release's OTP app when it differs from the package (`hex:` option).
    app: Option<String>,
    requirement: Entity<InputState>,
    req_error: Option<SharedString>,
    envs: Vec<(String, bool)>,
    runtime: bool,
    preview: Option<PreviewState>,
    /// The `mix.exs` declaring this package, when one does (Remove…).
    declared: Option<PathBuf>,
    focus: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<PackageEvent> for PackageView {}

impl Focusable for PackageView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

actions!(package_view, [ClosePackage]);

/// Escape closes the view.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", ClosePackage, Some("PackageView"))]);
}

impl PackageView {
    /// Loads `name` (off the UI thread). `model`: the project (targets, environments);
    /// `current_file`: the active editor's file (the preselected umbrella app).
    pub fn new(
        name: String,
        model: Option<Arc<ProjectModel>>,
        current_file: Option<PathBuf>,
        trusted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let requirement = cx.new(|cx| InputState::new(window, cx).placeholder("~> 1.0"));
        let sub = cx.subscribe_in(&requirement, window, |this, _, ev: &InputEvent, _, cx| {
            if let InputEvent::Change = ev {
                this.validate(cx);
                this.preview = None;
                cx.notify();
            }
        });
        let targets = model
            .as_deref()
            .map(ide_hex::planner::targets)
            .unwrap_or_default();
        let mut envs: Vec<(String, bool)> = vec![("dev".into(), false), ("test".into(), false)];
        if let Some(p) = model.as_deref().and_then(|m| m.probe.as_ref()) {
            for e in &p.environments {
                if !envs.iter().any(|(n, _)| n == e) {
                    envs.push((e.clone(), false));
                }
            }
        }
        let mut this = Self {
            name: name.clone(),
            package: None,
            error: None,
            model,
            targets,
            target: None,
            current_file,
            trusted,
            include_pre: false,
            release: None,
            app: None,
            requirement,
            req_error: None,
            envs,
            runtime: true,
            preview: None,
            declared: None,
            focus: cx.focus_handle(),
            _sub: sub,
        };
        this.retarget();
        this.load(window, cx);
        this
    }

    /// The trust state changed.
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// The package.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether (and where) the project declares this package.
    pub fn set_declared(&mut self, declared: Option<PathBuf>, cx: &mut Context<Self>) {
        self.declared = declared;
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        let name = self.name.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { client().package(&name) })
                .await;
            this.update_in(cx, |this, window, cx| {
                match r {
                    Ok(p) => {
                        this.package = Some(p);
                        let v = this.default_release();
                        this.choose_release(v, window, cx);
                    }
                    Err(e) => {
                        let not_found = matches!(e, ApiError::NotFound { .. });
                        let msg = if not_found {
                            format!("{} is not on hex.pm", this.name)
                        } else {
                            e.to_string()
                        };
                        this.error = Some((msg.into(), !not_found));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn default_release(&self) -> Option<String> {
        let p = &self.package.as_ref()?.value;
        p.default_release(self.include_pre)
            .map(|r| r.version.clone())
    }

    fn choose_release(&mut self, v: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.release = v.clone();
        self.app = None;
        self.preview = None;
        let Some(v) = v else {
            cx.notify();
            return;
        };
        if let Ok(parsed) = Version::parse(&v) {
            let req = default_requirement(&parsed);
            self.requirement
                .update(cx, |s, cx| s.set_value(req, window, cx));
        }
        // The release's OTP app (`hex:` when it differs from the package name).
        let (name, ver) = (self.name.clone(), v.clone());
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { client().release(&name, &ver) })
                .await;
            this.update(cx, |this, cx| {
                if this.release.as_deref() != Some(v.as_str()) {
                    return;
                }
                if let Ok(rel) = r {
                    this.app = rel.value.meta.app.filter(|a| *a != this.name);
                    this.retarget();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        self.validate(cx);
        cx.notify();
    }

    fn request(&self, cx: &App) -> AddRequest {
        let mut req = AddRequest::new(
            self.name.clone(),
            self.requirement.read(cx).value().trim().to_owned(),
        );
        req.app = self.app.clone();
        req.only = self
            .envs
            .iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| n.clone())
            .collect();
        req.runtime = self.runtime;
        req
    }

    /// Preselects the target (the project, the current file's app, the only child).
    fn retarget(&mut self) {
        let Some(model) = self.model.as_deref() else {
            return;
        };
        let mut req = AddRequest::new(self.name.clone(), "");
        req.runtime = self.runtime;
        self.target = ide_hex::planner::default_target(
            model,
            &self.targets,
            self.current_file.as_deref(),
            &req,
        )
        .or(self.target);
    }

    fn validate(&mut self, cx: &App) {
        let text = self.requirement.read(cx).value();
        self.req_error = match Requirement::parse(text.trim()) {
            Ok(_) => None,
            Err(e) => Some(e.to_string().into()),
        };
    }

    /// Whether a confirmed add is still being applied (C-13: the workspace waits for a save).
    pub fn is_applying(&self) -> bool {
        matches!(self.preview, Some(PreviewState::Applying(_)))
    }

    /// The planner's answer.
    pub fn set_preview(&mut self, p: PreviewState, cx: &mut Context<Self>) {
        self.preview = Some(p);
        cx.notify();
    }

    /// Makes the diff state for an edit preview from files parsed off the UI thread.
    pub fn edit_preview(
        plan: Arc<EditPlan>,
        files: Vec<DiffFile>,
        command: SharedString,
        cx: &mut Context<Self>,
    ) -> PreviewState {
        let diff = cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified));
        PreviewState::Edit {
            plan,
            diff,
            command,
        }
    }

    /// Why Preview Change is unavailable, other than a requirement error (shown on its row).
    fn preview_blocked(&self) -> Option<&'static str> {
        if self.model.is_none() {
            Some("Reading the project's mix.exs…")
        } else if self.targets.is_empty() {
            Some("No mix.exs found in this project to add it to")
        } else if self.target.is_none() {
            Some("Choose where to add it")
        } else if self.release.is_none() {
            Some(if self.package.is_none() {
                "Loading releases…"
            } else {
                "Choose a release"
            })
        } else {
            None
        }
    }

    /// A new project model (provisional, probed, or re-probed after `mix.exs` changed):
    /// recompute the targets, keeping the chosen `mix.exs` when it is still one of them.
    pub fn set_model(&mut self, model: Arc<ProjectModel>, cx: &mut Context<Self>) {
        let chosen = self.target_path();
        self.targets = ide_hex::planner::targets(&model);
        for e in model.probe.iter().flat_map(|p| p.environments.iter()) {
            if !self.envs.iter().any(|(n, _)| n == e) {
                self.envs.push((e.clone(), false));
            }
        }
        self.model = Some(model);
        self.target = chosen
            .as_ref()
            .and_then(|c| self.targets.iter().position(|t| &t.mix_exs == c));
        self.retarget();
        if self.target_path() != chosen {
            self.preview = None;
        }
        cx.notify();
    }

    fn target_path(&self) -> Option<PathBuf> {
        self.targets.get(self.target?).map(|t| t.mix_exs.clone())
    }

    fn render_detail(&self, p: &Package, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let none = || SharedString::new_static("not provided");
        let licences: SharedString = if p.meta.licenses.is_empty() {
            none()
        } else {
            p.meta.licenses.join(", ").into()
        };
        let downloads = match (p.downloads.all, p.downloads.recent) {
            (None, None) => none(),
            (all, recent) => format!(
                "{} total · {} in the last 90 days (information, not a quality signal)",
                all.map_or("?".to_owned(), group),
                recent.map_or("?".to_owned(), group)
            )
            .into(),
        };
        let links = p.meta.links.iter().enumerate().map(|(i, (label, url))| {
            let url = url.clone();
            Button::new(("hex-link", i))
                .label(label.clone())
                .icon(IconName::ExternalLink)
                .ghost()
                .xsmall()
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PackageEvent::Url(url.clone()))))
        });
        let field = |k: &'static str, v: SharedString| {
            div()
                .flex()
                .gap_2()
                .text_ui()
                .child(div().w(LABEL_COL).flex_none().text_color(muted).child(k))
                .child(div().flex_1().child(v))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_ui()
                    .child(p.meta.description.clone().map_or_else(none, Into::into)),
            )
            .child(field("Licences", licences))
            .child(field("Downloads", downloads))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .text_ui()
                    .child(
                        div()
                            .w(LABEL_COL)
                            .flex_none()
                            .text_color(muted)
                            .child("Links"),
                    )
                    .when(p.meta.links.is_empty(), |d| d.child(none()))
                    .children(links),
            )
    }

    fn render_form(&self, p: &Package, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, warning) = (theme.muted_foreground, theme.danger, theme.warning);
        let weak = cx.entity().downgrade();
        let releases: Rc<Vec<(String, String)>> = Rc::new(
            p.releases
                .iter()
                .filter(|r| self.include_pre || r.parsed().is_some_and(|v| !v.is_prerelease()))
                .take(60)
                .map(|r| {
                    let mut label = r.version.clone();
                    if r.parsed().is_some_and(|v| v.is_prerelease()) {
                        label.push_str(" (pre-release)");
                    }
                    if let Some(ret) = p.retirement(&r.version) {
                        label.push_str(&format!(" — retired: {}", ret.reason));
                        if let Some(m) = &ret.message {
                            label.push_str(&format!(" — {m}"));
                        }
                    }
                    (r.version.clone(), label)
                })
                .collect(),
        );
        let chosen = self.release.clone();
        let retired = chosen.as_deref().and_then(|v| p.retirement(v)).map(|r| {
            let mut s = format!("Retired: {}", r.reason);
            if let Some(m) = &r.message {
                s.push_str(&format!(" — {m}"));
            }
            SharedString::from(s)
        });
        let release_btn = Button::new("hex-release")
            .label(
                chosen
                    .clone()
                    .unwrap_or_else(|| "Choose a release".to_owned()),
            )
            .outline()
            .small()
            .dropdown_menu({
                let (weak, releases, chosen) = (weak.clone(), releases.clone(), chosen.clone());
                move |mut menu, _, _| {
                    for (v, label) in releases.iter() {
                        let (w, v) = (weak.clone(), v.clone());
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(chosen.as_deref() == Some(v.as_str()))
                                .on_click(move |_, window, cx| {
                                    let v = v.clone();
                                    w.update(cx, |this, cx| {
                                        this.choose_release(Some(v), window, cx)
                                    })
                                    .ok();
                                }),
                        );
                    }
                    menu
                }
            });
        let docs_url = chosen.as_deref().and_then(|v| docs::release_docs_url(p, v));
        let docs_btn = Button::new("hex-docs-release")
            .label("Docs")
            .icon(IconName::BookOpen)
            .ghost()
            .small()
            .on_click(cx.listener(move |this, _, _, cx| match &docs_url {
                Some(u) => cx.emit(PackageEvent::Url(u.clone())),
                None => {
                    let v = this.release.clone().unwrap_or_default();
                    this.preview = Some(PreviewState::Failed(
                        format!("No docs published for {v}").into(),
                    ));
                    cx.notify();
                }
            }));
        let env_boxes = self.envs.iter().enumerate().map(|(i, (name, on))| {
            Checkbox::new(("hex-env", i))
                .label(format!("only: {name}"))
                .checked(*on)
                .on_click(cx.listener(move |this, v: &bool, _, cx| {
                    this.envs[i].1 = *v;
                    this.preview = None;
                    cx.notify();
                }))
        });
        let targets: Rc<Vec<(usize, String)>> = Rc::new(
            self.targets
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let rel = self
                        .model
                        .as_deref()
                        .and_then(|m| t.mix_exs.strip_prefix(&m.root).ok())
                        .map_or_else(
                            || t.mix_exs.display().to_string(),
                            |r| r.to_string_lossy().replace('\\', "/"),
                        );
                    let mut label = match &t.app {
                        Some(a) if self.targets.len() > 1 => format!("{a} ({rel})"),
                        _ => rel,
                    };
                    if let Some(n) = t.note {
                        label.push_str(&format!(" — {n}"));
                    }
                    (i, label)
                })
                .collect(),
        );
        let target_label = self
            .target
            .and_then(|i| targets.get(i))
            .map_or_else(|| "Choose where to add it".to_owned(), |(_, l)| l.clone());
        let current_target = self.target;
        let single_target = self.targets.len() == 1;
        let target_text = target_label.clone();
        let target_btn = Button::new("hex-target")
            .label(target_label)
            .outline()
            .small()
            .dropdown_menu({
                let (weak, targets) = (weak.clone(), targets.clone());
                move |mut menu, _, _| {
                    for (i, label) in targets.iter() {
                        let (w, i) = (weak.clone(), *i);
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(current_target == Some(i))
                                .on_click(move |_, _, cx| {
                                    w.update(cx, |this, cx| {
                                        this.target = Some(i);
                                        this.preview = None;
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        );
                    }
                    menu
                }
            });
        let row = |label: &'static str| {
            div().flex().items_center().gap_2().text_ui().child(
                div()
                    .w(LABEL_COL)
                    .flex_none()
                    .text_color(muted)
                    .child(label),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .text_small()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(muted)
                    .child("Add to the Project"),
            )
            .child(
                row("Release")
                    .child(release_btn)
                    .child(
                        Checkbox::new("hex-pre")
                            .label("Include pre-releases")
                            .checked(self.include_pre)
                            .on_click(cx.listener(|this, v: &bool, window, cx| {
                                this.include_pre = *v;
                                let d = this.default_release();
                                this.choose_release(d, window, cx);
                            })),
                    )
                    .child(docs_btn),
            )
            .when_some(retired, |d, r| {
                d.child(
                    div()
                        .pl(LABEL_INDENT)
                        .text_ui()
                        .text_color(warning)
                        .child(r),
                )
            })
            .when(self.release.is_none() && self.package.is_some(), |d| {
                d.child(
                    div()
                        .pl(LABEL_INDENT)
                        .text_ui()
                        .text_color(warning)
                        .child("Every release is retired: choose one explicitly."),
                )
            })
            .child(
                row("Requirement")
                    .child(
                        div()
                            .w(REQUIREMENT_W)
                            .child(Input::new(&self.requirement).small()),
                    )
                    .child(
                        Button::new("hex-exact")
                            .label("Exact")
                            .ghost()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(v) =
                                    this.release.as_deref().and_then(|v| Version::parse(v).ok())
                                {
                                    let req = exact_requirement(&v);
                                    this.requirement
                                        .update(cx, |s, cx| s.set_value(req, window, cx));
                                    this.validate(cx);
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when_some(self.req_error.clone(), |d, e| {
                d.child(div().pl(LABEL_INDENT).text_ui().text_color(danger).child(e))
            })
            .child(
                row("Scope").flex_wrap().children(env_boxes).child(
                    Checkbox::new("hex-runtime")
                        .label("Runtime")
                        .checked(self.runtime)
                        .on_click(cx.listener(|this, v: &bool, _, cx| {
                            this.runtime = *v;
                            this.preview = None;
                            cx.notify();
                        })),
                ),
            )
            .child(row("Add to").map(|r| {
                // One mix.exs: nothing to choose, so no (disabled-looking) button.
                if single_target {
                    r.child(div().text_ui().child(target_text))
                } else {
                    r.child(target_btn)
                }
            }))
            .into_any_element()
    }

    /// The footer: the step's primary action and Cancel, always visible (ADR 0444).
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let bar = crate::design::ui::footer(cx);
        let cancel = |id: &'static str, cx: &mut Context<Self>| {
            Button::new(id)
                .label("Cancel")
                .ghost()
                .small()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.preview = None;
                    cx.notify();
                }))
        };
        let note = |t: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_ui()
                .text_color(muted)
                .child(t)
        };
        match &self.preview {
            Some(PreviewState::Applying(msg)) => bar
                .text_ui()
                .text_color(muted)
                .child(Icon::new(IconName::LoaderCircle).small())
                .child(msg.clone())
                .child(div().flex_1())
                .child(cancel("hex-apply-cancel", cx))
                .into_any_element(),
            Some(PreviewState::Edit { plan, command, .. }) => {
                let plan = plan.clone();
                let confirm = if self.trusted {
                    Button::new("hex-apply")
                        .label("Add Dependency")
                        .primary()
                        .small()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(p) = this.target_path() {
                                cx.emit(PackageEvent::Apply(p, plan.clone()))
                            }
                        }))
                } else {
                    Button::new("hex-apply")
                        .label("Trust this folder to add dependencies")
                        .outline()
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(PackageEvent::Trust)))
                };
                let text = format!(
                    "{command} runs next, through the job queue; compiling stays a separate step"
                );
                // The note leads; Cancel, then the primary action at the trailing edge.
                bar.child(note(text.into()))
                    .child(cancel("hex-cancel", cx))
                    .child(confirm)
                    .into_any_element()
            }
            _ => {
                let blocked = self.preview_blocked();
                let can_preview = blocked.is_none() && self.req_error.is_none();
                // Say why the button is unavailable (a bad requirement shows its own error).
                bar.when_some(blocked, |d, why| d.child(note(why.into())))
                    .child(
                        Button::new("hex-preview")
                            .label("Preview Change")
                            .primary()
                            .small()
                            .disabled(!can_preview)
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(path) = this.target_path() {
                                    let req = this.request(cx);
                                    this.preview = Some(PreviewState::Planning);
                                    cx.emit(PackageEvent::Preview(path, req));
                                    cx.notify();
                                }
                            })),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme();
        let (muted, danger, border, mono) = (
            theme.muted_foreground,
            theme.danger,
            theme.border,
            theme.mono_font_family.clone(),
        );
        let target = self.target_path();
        let el =
            match self.preview.as_ref()? {
                PreviewState::Planning => div()
                    .text_ui()
                    .text_color(muted)
                    .child("Planning…")
                    .into_any_element(),
                PreviewState::Failed(msg) => div()
                    .text_ui()
                    .text_color(danger)
                    .child(msg.clone())
                    .into_any_element(),
                // The step's text and buttons are in the footer (ADR 0444).
                PreviewState::Applying(_) => return None,
                PreviewState::Edit { diff, .. } => div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_small()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .child("Change to mix.exs"),
                    )
                    .child(
                        div()
                            .h(DIFF_H)
                            .border_1()
                            .border_color(border)
                            .rounded(radius::MD)
                            .overflow_hidden()
                            .child(Diff::new(diff).change_indicator(DiffChangeIndicator::Bars)),
                    )
                    .into_any_element(),
                PreviewState::Declared(entries) => {
                    let rows = entries.iter().enumerate().map(|(i, e)| {
                        let mut text = e.name.clone().unwrap_or_default();
                        if let Some(r) = &e.requirement {
                            text.push_str(&format!(" {r}"));
                        }
                        if let Some(o) = &e.options {
                            text.push_str(&format!(", {o}"));
                        }
                        if !e.certain {
                            text.push_str(" — probably declared (built by a helper)");
                        }
                        let (path, line) = (target.clone(), e.span.start.line);
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_family(mono.clone()).text_ui().child(text))
                            .child(
                                Button::new(("hex-goto", i))
                                    .label("Go to declaration")
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        if let Some(p) = &path {
                                            cx.emit(PackageEvent::Goto(p.clone(), line))
                                        }
                                    })),
                            )
                    });
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_ui().child("Already declared in this mix.exs:"))
                        .children(rows)
                        .into_any_element()
                }
                PreviewState::CopyOnly {
                    tuple,
                    reason,
                    candidates,
                } => {
                    let t = tuple.to_string();
                    let cands = candidates.iter().enumerate().map(|(i, c)| {
                        let (path, line) = (target.clone(), c.span.start.line);
                        let label = if c.is_list {
                            format!("{} (you could add it here)", c.label)
                        } else {
                            c.label.clone()
                        };
                        Button::new(("hex-cand", i))
                            .label(label)
                            .ghost()
                            .xsmall()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                if let Some(p) = &path {
                                    cx.emit(PackageEvent::Goto(p.clone(), line))
                                }
                            }))
                    });
                    div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_ui().child(format!(
                        "Iridis will not edit this mix.exs: {reason}. Add the dependency by hand:"
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_family(mono.clone()).text_ui().child(tuple.clone()))
                            .child(
                                Button::new("hex-copy")
                                    .label("Copy")
                                    .icon(IconName::Copy)
                                    .ghost()
                                    .xsmall()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(PackageEvent::Copy(t.clone()))
                                    })),
                            ),
                    )
                    .children(cands)
                    .into_any_element()
                }
            };
        Some(el)
    }
}

/// `1234567` → `1,234,567`.
fn group(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

impl Render for PackageView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, muted, danger, warning) = (
            theme.background,
            theme.border,
            theme.muted_foreground,
            theme.danger,
            theme.warning,
        );
        let version = self
            .package
            .as_ref()
            .and_then(|p| p.value.latest_stable_version.clone())
            .unwrap_or_default();
        let header = div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(gpui_kit::assets::IconName::Package).small())
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(self.name.clone())),
            )
            .child(div().text_ui().text_color(muted).child(version))
            .child(div().flex_1())
            .when(self.declared.is_some(), |d| {
                let (name, exs) = (self.name.clone(), self.declared.clone());
                d.child(
                    Button::new("hex-remove")
                        .label("Remove…")
                        .icon(gpui_kit::assets::IconName::PackageMinus)
                        .ghost()
                        .small()
                        .tooltip("Remove this dependency from mix.exs")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(PackageEvent::Remove(name.clone(), exs.clone()))
                        })),
                )
            })
            .when_some(
                self.package.as_ref().and_then(|p| p.value.html_url.clone()),
                |d, url| {
                    d.child(
                        Button::new("hex-page")
                            .label("hex.pm")
                            .icon(IconName::ExternalLink)
                            .ghost()
                            .small()
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(PackageEvent::Url(url.clone()))
                            })),
                    )
                },
            )
            .child(
                Button::new("hex-close")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .tooltip("Close (Escape)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PackageEvent::Close))),
            );
        let footer =
            (self.package.is_some() && self.error.is_none()).then(|| self.render_footer(cx));
        let body: AnyElement = match (&self.package, &self.error) {
            (_, Some((msg, retry))) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_ui().text_color(danger).child(msg.clone()))
                .when(*retry, |d| {
                    d.child(
                        Button::new("hex-retry-pkg")
                            .label("Retry")
                            .outline()
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| this.load(window, cx))),
                    )
                })
                .into_any_element(),
            (None, None) => div()
                .text_ui()
                .text_color(muted)
                .child("Loading from hex.pm…")
                .into_any_element(),
            (Some(f), None) => {
                let p = f.value.clone();
                let (line, warn) = provenance_lines(&f.provenance);
                let releases = p.releases.len();
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.render_detail(&p, cx))
                    .child(
                        div()
                            .text_small()
                            .text_color(muted)
                            .child(format!("{line} · {releases} releases"))
                            .children(warn.map(|w| div().text_color(warning).child(w))),
                    )
                    .child(div().border_t_1().border_color(border))
                    .child(self.render_form(&p, cx))
                    .children(self.render_preview(cx))
                    .into_any_element()
            }
        };
        div()
            .id("package-view")
            .key_context("PackageView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &ClosePackage, _, cx| cx.emit(PackageEvent::Close)))
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(header)
            .child(
                div()
                    .id("package-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(body),
            )
            .children(footer)
    }
}
