//! The remove view in the editor area (C-15; ADR 0443): what removing a declared
//! dependency changes, before anything is written.
//!
//! - **From:** the `mix.exs` that declares it (a picker when several umbrella apps do).
//! - **Change to mix.exs:** the planner's deletion as a whole-file diff, or, when the IDE
//!   must not edit (non-literal `deps`, a helper call, a duplicate), why, with Go to links to
//!   every declaration and to the places `deps` comes from.
//! - **Usage:** references from project code to the dependency's modules (the workspace
//!   index's files), the count and the first locations; the user may still go on.
//! - **mix.lock:** whether it stays (declared elsewhere, still required by another
//!   dependency) or what `mix deps.unlock --unused` should drop.
//! - **Also delete deps/<app>:** unticked by default.
//!
//! The primary action is in a footer that never scrolls away (U-01's rule for confirm
//! steps). The workspace plans off the UI thread (`workspace_remove.rs`) and runs the
//! transaction (`workspace_fetch.rs`); this view collects the choice and shows answers.

use crate::design::{TypeScale as _, radius, size};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffFile, DiffMode, DiffState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_hex::planner::EditPlan;

/// The summary's label column and the preview diff's height.
const LABEL_COL: Pixels = px(96.);
const DIFF_H: Pixels = px(200.);

/// A `mix.exs` that declares the dependency.
#[derive(Clone, Debug)]
pub struct RemoveTarget {
    /// Its path.
    pub mix_exs: PathBuf,
    /// "mix.exs", "web (apps/web/mix.exs)".
    pub label: SharedString,
}

/// A place to open: label, file, 0-based line.
#[derive(Clone, Debug)]
pub struct Place {
    /// What it is.
    pub label: SharedString,
    /// The file.
    pub path: PathBuf,
    /// 0-based line.
    pub line: u32,
}

/// The planner's answer, made off the UI thread.
pub enum PlannedData {
    /// The deletion and its whole-file diff.
    Edit {
        /// The plan (applied as is, after its own check).
        plan: Arc<EditPlan>,
        /// The diff files.
        files: Vec<DiffFile>,
    },
    /// No edit: why, the declarations and the candidate places.
    Manual {
        /// One sentence.
        reason: SharedString,
        /// Declarations found.
        entries: Vec<Place>,
        /// Where `deps` comes from.
        candidates: Vec<Place>,
    },
    /// This `mix.exs` does not declare it (it changed since PACKAGES was read).
    NotDeclared,
}

/// The usage check's answer, as shown.
#[derive(Clone, Debug, Default)]
pub struct UsageData {
    /// The headline.
    pub headline: SharedString,
    /// True when project code refers to the dependency.
    pub warn: bool,
    /// The first references: "lib/x.ex:12", the line's text, the place.
    pub sites: Vec<(SharedString, SharedString, Place)>,
    /// References not listed.
    pub more: usize,
    /// A note on how it was checked (guess, no index yet).
    pub note: Option<SharedString>,
}

/// Everything the view shows for one target, made off the UI thread.
pub struct RemoveData {
    /// Targets declaring the dependency.
    pub targets: Vec<RemoveTarget>,
    /// The chosen one.
    pub target: usize,
    /// The app name (`deps/<app>`).
    pub app: String,
    /// The locked version, if any.
    pub version: Option<String>,
    /// The planner's answer.
    pub planned: PlannedData,
    /// The usage check.
    pub usage: UsageData,
    /// `mix.lock` lines: text, and whether it is a warning.
    pub lock: Vec<(SharedString, bool)>,
    /// `deps/<app>` when it exists (offers "also delete").
    pub deps_dir: Option<PathBuf>,
}

enum Planned {
    Edit {
        plan: Arc<EditPlan>,
        diff: Entity<DiffState>,
    },
    Manual {
        reason: SharedString,
        entries: Vec<Place>,
        candidates: Vec<Place>,
    },
    NotDeclared,
}

struct Ready {
    planned: Planned,
    usage: UsageData,
    lock: Vec<(SharedString, bool)>,
    deps_dir: Option<PathBuf>,
}

/// A state set by the workspace (answers go through [`RemoveView::set_data`]).
pub enum RemoveState {
    /// Reading `mix.exs`, the lock and the index (the answers shown are dropped).
    Planning,
    /// Planning failed, or the transaction stopped before Mix ran (answers stay shown).
    Failed(SharedString),
}

enum Stage {
    Planning,
    Ready,
    Failed(SharedString),
    /// Confirmed: the snapshot, the edit and the save are under way.
    Applying(SharedString),
}

/// Events for the workspace.
pub enum RemoveEvent {
    /// Back to the editors.
    Close,
    /// Plan against this target (index into the targets shown).
    Plan(Option<PathBuf>),
    /// Remove (trusted only; the workspace checks): the target, the plan, the app,
    /// and whether to delete `deps/<app>` afterwards.
    Apply {
        /// The `mix.exs`.
        path: PathBuf,
        /// The plan.
        plan: Arc<EditPlan>,
        /// The app.
        app: String,
        /// Also `mix deps.clean <app>`.
        clean: bool,
    },
    /// Open a file at a zero-based line.
    Goto(PathBuf, u32),
    /// Ask to trust the folder.
    Trust,
}

/// The remove view.
pub struct RemoveView {
    name: String,
    app: String,
    version: Option<String>,
    targets: Vec<RemoveTarget>,
    target: usize,
    trusted: bool,
    command: SharedString,
    stage: Stage,
    /// The answers for the chosen target (kept while applying or after a failure).
    ready: Option<Ready>,
    clean: bool,
    focus: FocusHandle,
}

impl EventEmitter<RemoveEvent> for RemoveView {}

impl Focusable for RemoveView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

actions!(remove_view, [CloseRemove]);

/// Escape closes the view.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", CloseRemove, Some("RemoveView"))]);
}

impl RemoveView {
    /// A view for removing `name` (planning starts in the workspace). `command`: "Then
    /// `mix deps.unlock --unused` in <root>".
    pub fn new(name: String, trusted: bool, command: SharedString, cx: &mut Context<Self>) -> Self {
        Self {
            app: name.clone(),
            name,
            version: None,
            targets: Vec::new(),
            target: 0,
            trusted,
            command,
            stage: Stage::Planning,
            ready: None,
            clean: false,
            focus: cx.focus_handle(),
        }
    }

    /// The package.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The chosen target's `mix.exs`.
    pub fn target_path(&self) -> Option<PathBuf> {
        self.targets.get(self.target).map(|t| t.mix_exs.clone())
    }

    /// The trust state changed.
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// Whether a confirmed removal is being applied.
    pub fn is_applying(&self) -> bool {
        matches!(self.stage, Stage::Applying(_))
    }

    /// The planner's answers.
    pub fn set_data(&mut self, d: RemoveData, cx: &mut Context<Self>) {
        let planned = match d.planned {
            PlannedData::Edit { plan, files } => Planned::Edit {
                plan,
                diff: cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified)),
            },
            PlannedData::Manual {
                reason,
                entries,
                candidates,
            } => Planned::Manual {
                reason,
                entries,
                candidates,
            },
            PlannedData::NotDeclared => Planned::NotDeclared,
        };
        self.targets = d.targets;
        self.target = d.target;
        self.app = d.app;
        self.version = d.version;
        if d.deps_dir.is_none() {
            self.clean = false;
        }
        self.ready = Some(Ready {
            planned,
            usage: d.usage,
            lock: d.lock,
            deps_dir: d.deps_dir,
        });
        self.stage = Stage::Ready;
        cx.notify();
    }

    /// Planning again, or a failure.
    pub fn set_state(&mut self, s: RemoveState, cx: &mut Context<Self>) {
        match s {
            RemoveState::Planning => {
                self.ready = None;
                self.stage = Stage::Planning;
            }
            RemoveState::Failed(m) => self.stage = Stage::Failed(m),
        }
        cx.notify();
    }

    /// Confirmed: shows `msg` with a spinner in the footer.
    pub fn set_applying(&mut self, msg: SharedString, cx: &mut Context<Self>) {
        self.stage = Stage::Applying(msg);
        cx.notify();
    }

    fn ready(&self) -> Option<&Ready> {
        self.ready.as_ref()
    }

    fn section(title: &'static str, muted: Hsla) -> Div {
        div()
            .text_small()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(muted)
            .child(title)
    }

    fn goto_button(id: (&'static str, usize), p: &Place, cx: &mut Context<Self>) -> Button {
        let (path, line) = (p.path.clone(), p.line);
        Button::new(id)
            .label(p.label.clone())
            .ghost()
            .xsmall()
            .on_click(
                cx.listener(move |_, _, _, cx| cx.emit(RemoveEvent::Goto(path.clone(), line))),
            )
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger, warning, success, border, mono) = (
            theme.muted_foreground,
            theme.danger,
            theme.warning,
            theme.success,
            theme.border,
            theme.mono_font_family.clone(),
        );
        let row = |label: &'static str| {
            div().flex().items_center().gap_2().text_ui().child(
                div()
                    .w(LABEL_COL)
                    .flex_none()
                    .text_color(muted)
                    .child(label),
            )
        };
        let mut col = div().flex().flex_col().gap_3();
        // From: the declaring mix.exs.
        let from: AnyElement = if self.targets.len() > 1 {
            let weak = cx.entity().downgrade();
            let items: Rc<Vec<(usize, SharedString, PathBuf)>> = Rc::new(
                self.targets
                    .iter()
                    .enumerate()
                    .map(|(i, t)| (i, t.label.clone(), t.mix_exs.clone()))
                    .collect(),
            );
            let current = self.target;
            Button::new("remove-target")
                .label(self.targets[self.target].label.clone())
                .outline()
                .small()
                .disabled(self.is_applying())
                .dropdown_menu(move |mut menu, _, _| {
                    for (i, label, path) in items.iter() {
                        let (w, i, path) = (weak.clone(), *i, path.clone());
                        menu = menu.item(
                            PopupMenuItem::new(label.clone())
                                .checked(current == i)
                                .on_click(move |_, _, cx| {
                                    let path = path.clone();
                                    w.update(cx, |this, cx| {
                                        this.target = i;
                                        this.ready = None;
                                        this.stage = Stage::Planning;
                                        cx.emit(RemoveEvent::Plan(Some(path)));
                                        cx.notify();
                                    })
                                    .ok();
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            div()
                .text_ui()
                .child(
                    self.targets
                        .first()
                        .map_or_else(|| SharedString::new_static("…"), |t| t.label.clone()),
                )
                .into_any_element()
        };
        col = col.child(row("From").child(from));
        if let Stage::Failed(m) = &self.stage {
            col = col.child(div().text_ui().text_color(danger).child(m.clone()));
        }
        let Some(r) = self.ready() else {
            if matches!(self.stage, Stage::Failed(_)) {
                return col.into_any_element();
            }
            return col
                .child(
                    div()
                        .text_ui()
                        .text_color(muted)
                        .child("Reading mix.exs, mix.lock and the workspace index…"),
                )
                .into_any_element();
        };
        // The change.
        col = col.child(Self::section("Change to mix.exs", muted));
        col =
            match &r.planned {
                Planned::Edit { diff, .. } => col.child(
                    div()
                        .h(DIFF_H)
                        .border_1()
                        .border_color(border)
                        .rounded(radius::MD)
                        .overflow_hidden()
                        .child(Diff::new(diff).change_indicator(DiffChangeIndicator::Bars)),
                ),
                Planned::Manual {
                    reason,
                    entries,
                    candidates,
                } => {
                    let mut c = div().flex().flex_col().gap_1().child(
                        div().text_ui().text_color(warning).child(format!(
                            "Iridis will not edit this mix.exs: {reason}. Remove it by hand:"
                        )),
                    );
                    for (i, e) in entries.iter().enumerate() {
                        c = c.child(div().flex().child(Self::goto_button(
                            ("remove-decl", i),
                            e,
                            cx,
                        )));
                    }
                    for (i, e) in candidates.iter().enumerate() {
                        c = c.child(div().flex().child(Self::goto_button(
                            ("remove-cand", i),
                            e,
                            cx,
                        )));
                    }
                    col.child(c)
                }
                Planned::NotDeclared => col.child(div().text_ui().text_color(muted).child(
                    "This mix.exs no longer declares it (it changed since Packages read it).",
                )),
            };
        // Usage.
        let u = &r.usage;
        col = col.child(Self::section("Use in Project Code", muted));
        let mut usage = div().flex().flex_col().gap_1().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_ui()
                .child(
                    Icon::new(if u.warn {
                        IconName::TriangleAlert
                    } else {
                        IconName::CircleCheck
                    })
                    .small()
                    .text_color(if u.warn { warning } else { success }),
                )
                .child(u.headline.clone()),
        );
        for (i, (loc, text, place)) in u.sites.iter().enumerate() {
            let (path, line) = (place.path.clone(), place.line);
            usage = usage.child(
                div()
                    .id(("remove-use", i))
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_6()
                    .text_ui()
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(div().flex_none().text_color(muted).child(loc.clone()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_family(mono.clone())
                            .child(text.clone()),
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(RemoveEvent::Goto(path.clone(), line))
                    })),
            );
        }
        if u.more > 0 {
            usage = usage.child(
                div()
                    .pl_6()
                    .text_ui()
                    .text_color(muted)
                    .child(format!("and {} more", u.more)),
            );
        }
        if let Some(n) = &u.note {
            usage = usage.child(div().pl_6().text_small().text_color(muted).child(n.clone()));
        }
        col = col.child(usage);
        // The lock.
        col = col.child(Self::section("mix.lock", muted));
        let mut lock = div().flex().flex_col().gap_1();
        for (t, warn) in &r.lock {
            lock = lock.child(
                div()
                    .text_ui()
                    .when(*warn, |d| d.text_color(warning))
                    .child(t.clone()),
            );
        }
        col = col.child(lock);
        if r.deps_dir.is_some() {
            let app = self.app.clone();
            col = col.child(
                Checkbox::new("remove-clean")
                    .label(format!("Also delete deps/{app} (mix deps.clean {app})"))
                    .checked(self.clean)
                    .disabled(self.is_applying())
                    .on_click(cx.listener(|this, v: &bool, _, cx| {
                        this.clean = *v;
                        cx.notify();
                    })),
            );
        }
        col.into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let bar = crate::design::ui::footer(cx);
        if let Stage::Applying(msg) = &self.stage {
            return bar
                .text_ui()
                .text_color(muted)
                .child(Icon::new(IconName::LoaderCircle).small())
                .child(msg.clone())
                .child(div().flex_1())
                .child(
                    Button::new("remove-apply-cancel")
                        .label("Cancel")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| {
                            // Nothing was written yet (the workspace checks `is_applying`
                            // before each step): back to the answers.
                            this.stage = Stage::Ready;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }
        let ready = self.ready();
        let plan = match ready.map(|r| &r.planned) {
            Some(Planned::Edit { plan, .. }) => Some(plan.clone()),
            _ => None,
        };
        let warn = ready.is_some_and(|r| r.usage.warn);
        let why: Option<&'static str> = match ready.map(|r| &r.planned) {
            None => Some("Planning…"),
            Some(Planned::Manual { .. }) => Some("Edit mix.exs by hand (above)"),
            Some(Planned::NotDeclared) => Some("Nothing to remove here"),
            Some(Planned::Edit { .. }) => None,
        };
        let primary = if !self.trusted {
            Button::new("remove-apply")
                .label("Trust this folder to remove dependencies")
                .outline()
                .small()
                .on_click(cx.listener(|_, _, _, cx| cx.emit(RemoveEvent::Trust)))
        } else {
            Button::new("remove-apply")
                .label(if warn {
                    "Remove Anyway"
                } else {
                    "Remove Dependency"
                })
                .danger()
                .small()
                .disabled(plan.is_none())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let (Some(plan), Some(path)) = (plan.clone(), this.target_path()) {
                        cx.emit(RemoveEvent::Apply {
                            path,
                            plan,
                            app: this.app.clone(),
                            clean: this.clean,
                        })
                    }
                }))
        };
        let cancel = Button::new("remove-cancel")
            .label("Cancel")
            .ghost()
            .small()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(RemoveEvent::Close)));
        let note: SharedString = match why {
            Some(w) => w.into(),
            None if self.clean => {
                format!("{}, then mix deps.clean {}", self.command, self.app).into()
            }
            None => self.command.clone(),
        };
        // The note leads; Cancel, then the primary action at the trailing edge.
        bar.child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_ui()
                .text_color(muted)
                .child(note),
        )
        .child(cancel)
        .child(primary)
        .into_any_element()
    }
}

impl Render for RemoveView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (bg, border, muted) = (theme.background, theme.border, theme.muted_foreground);
        let header = div()
            .h(size::TAB_STRIP)
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .border_b_1()
            .border_color(border)
            .child(Icon::new(gpui_kit::assets::IconName::PackageMinus).small())
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("Remove {}", self.name)),
            )
            .when_some(self.version.clone(), |d, v| {
                d.child(
                    div()
                        .text_ui()
                        .text_color(muted)
                        .child(format!("locked {v}")),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("remove-close")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .tooltip("Close (Escape)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RemoveEvent::Close))),
            );
        let body = self.render_body(cx);
        let footer = self.render_footer(cx);
        div()
            .id("remove-view")
            .key_context("RemoveView")
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseRemove, _, cx| cx.emit(RemoveEvent::Close)))
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .child(header)
            .child(
                div()
                    .id("remove-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_3()
                    .child(body),
            )
            .child(footer)
    }
}
