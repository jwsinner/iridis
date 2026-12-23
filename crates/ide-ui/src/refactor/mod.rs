//! Refactor (ticket C-19; ADRs 0540–0547): rename a module, a function or a variable,
//! convert between a pipeline and nested calls, extract a function or a module attribute,
//! inline a variable, introduce an alias. One view in the editor area, opened from the
//! editor (Shift+F6, the context menu's Rename… and Refactor…, Ctrl/Cmd+. "Refactor
//! This") or the palette:
//!
//! - **The name, then the preview.** The new name is typed at the top (the current one,
//!   selected); every change re-plans off the UI thread (`ide_refactor`, on a worker) and
//!   the preview below follows: every file it changes (a move is one row, `old → new`), as
//!   one diff, the conflicts that refuse it or ask for review, and what **may also be
//!   affected** but is never edited (macro-generated and dynamic references).
//! - **Shown equals written.** Apply writes the diff's bytes, after checking each file is
//!   as the preview found it; an unsaved buffer is part of the preview (its text is what
//!   was planned on) and Apply saves it with the change.
//! - **One undo**, moves included: Undo (here, or Undo Last Refactoring in the palette)
//!   puts every file back and moves the moved ones back.
//!
//! The workspace opens it, applies and undoes (`workspace_glue.rs`); this module is the
//! view, and plans.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffMode, DiffState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::generators::ChangeKind;
use ide_refactor::{
    CallToPipe, ExtractAttribute, ExtractFunction, FunctionRename, InlineVariable, IntroduceAlias,
    Kind, ModuleRename, PipeToCall, Plan, Project, Request, Severity, VariableRename,
};

use crate::change_preview::{self, Built, FileRow, PreviewFile, RowState};
use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// The changed-files list's height before it scrolls.
const FILES_MAX_H: Rems = rems(11.);
/// The "may also be affected" list's height before it scrolls.
const NOTES_MAX_H: Rems = rems(7.);
/// The name field's width.
const NAME_WIDTH: Rems = rems(26.);
/// The width of a form label ("New name").
const LABEL_WIDTH: Rems = rems(7.);
/// Typing waits this long for the next key before planning again.
const DEBOUNCE: Duration = Duration::from_millis(90);

/// What is being refactored (from the cursor or selection when it was opened).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spec {
    /// A module, by its full name.
    Module {
        /// `Hexpm.Accounts.Organizations`.
        from: String,
    },
    /// A function of a module.
    Function {
        /// The defining module.
        module: String,
        /// Its name.
        name: String,
        /// The arity at the cursor.
        arity: usize,
    },
    /// A variable within its scope.
    Variable {
        /// The file (project-relative).
        rel: String,
        /// An occurrence.
        offset: usize,
        /// Its name.
        name: String,
    },
    /// The pipeline at the cursor → nested calls.
    PipeToCall {
        /// The file.
        rel: String,
        /// The cursor.
        offset: usize,
    },
    /// The nested calls at the cursor → a pipeline.
    CallToPipe {
        /// The file.
        rel: String,
        /// The cursor.
        offset: usize,
    },
    /// The variable at the cursor, replaced by its value.
    InlineVariable {
        /// The file.
        rel: String,
        /// The cursor.
        offset: usize,
    },
    /// The selection, into a new private function.
    ExtractFunction {
        /// The file.
        rel: String,
        /// The selection.
        range: Range<usize>,
    },
    /// The selected literal, into a module attribute.
    ExtractAttribute {
        /// The file.
        rel: String,
        /// The selection.
        range: Range<usize>,
    },
    /// An alias for the qualified module name at the cursor.
    IntroduceAlias {
        /// The file.
        rel: String,
        /// The cursor.
        offset: usize,
    },
}

impl Spec {
    /// The view's title.
    pub fn title(&self) -> &'static str {
        match self {
            Spec::Module { .. } => "Rename Module",
            Spec::Function { .. } => "Rename Function",
            Spec::Variable { .. } => "Rename Variable",
            Spec::PipeToCall { .. } => "Convert Pipe to Nested Calls",
            Spec::CallToPipe { .. } => "Convert to Pipe",
            Spec::InlineVariable { .. } => "Inline Variable",
            Spec::ExtractFunction { .. } => "Extract Function",
            Spec::ExtractAttribute { .. } => "Extract Module Attribute",
            Spec::IntroduceAlias { .. } => "Introduce Alias",
        }
    }

    /// What it applies to, beside the title.
    fn subject(&self) -> String {
        match self {
            Spec::Module { from } => from.clone(),
            Spec::Function {
                module,
                name,
                arity,
            } => format!("{module}.{name}/{arity}"),
            Spec::Variable { name, rel, .. } => format!("{name} in {rel}"),
            Spec::PipeToCall { rel, .. }
            | Spec::CallToPipe { rel, .. }
            | Spec::InlineVariable { rel, .. }
            | Spec::ExtractFunction { rel, .. }
            | Spec::ExtractAttribute { rel, .. }
            | Spec::IntroduceAlias { rel, .. } => rel.clone(),
        }
    }

    fn icon(&self) -> Lucide {
        match self {
            Spec::Module { .. } | Spec::Function { .. } | Spec::Variable { .. } => {
                Lucide::PencilLine
            }
            Spec::PipeToCall { .. } | Spec::CallToPipe { .. } => Lucide::ArrowRightLeft,
            Spec::InlineVariable { .. } => Lucide::Replace,
            Spec::ExtractFunction { .. } => Lucide::SquareFunction,
            Spec::ExtractAttribute { .. } => Lucide::AtSign,
            Spec::IntroduceAlias { .. } => Lucide::Link,
        }
    }

    /// A rename's current name (the name field starts with it).
    fn current_name(&self) -> Option<&str> {
        match self {
            Spec::Module { from } => Some(from),
            Spec::Function { name, .. } | Spec::Variable { name, .. } => Some(name),
            _ => None,
        }
    }

    fn is_rename(&self) -> bool {
        matches!(
            self,
            Spec::Module { .. } | Spec::Function { .. } | Spec::Variable { .. }
        )
    }

    /// The name field: its label, its first value, and the part to select.
    fn name_field(&self) -> Option<(&'static str, String, Range<usize>)> {
        let all = |s: String| {
            let n = s.len();
            (s, 0..n)
        };
        let (label, (value, sel)) = match self {
            // The whole name is editable; its last segment is selected.
            Spec::Module { from } => {
                let start = from.rfind('.').map_or(0, |i| i + 1);
                ("New name", (from.clone(), start..from.len()))
            }
            Spec::Function { name, .. } | Spec::Variable { name, .. } => {
                ("New name", all(name.clone()))
            }
            Spec::ExtractFunction { .. } => ("Function name", all("extracted".to_owned())),
            Spec::ExtractAttribute { .. } => ("Attribute", all("value".to_owned())),
            _ => return None,
        };
        Some((label, value, sel))
    }

    /// What it does, for the kinds without a name.
    fn description(&self) -> &'static str {
        match self {
            Spec::PipeToCall { .. } => {
                "Turns the pipeline at the cursor into nested calls, each stage's input its \
                 first argument."
            }
            Spec::CallToPipe { .. } => {
                "Turns the nested calls at the cursor into a pipeline, laid out as mix \
                 format would."
            }
            Spec::InlineVariable { .. } => {
                "Replaces every use of the variable with its value and removes the match."
            }
            Spec::IntroduceAlias { .. } => {
                "Adds an alias for the module and writes every qualified use of it in this \
                 module through it."
            }
            _ => "",
        }
    }

    /// The request for `name` with `o`.
    pub fn request(&self, name: &str, o: &Options) -> Request {
        let name = name.trim().to_owned();
        match self {
            Spec::Module { from } => Request::RenameModule(ModuleRename {
                from: from.clone(),
                to: name,
                nested: o.nested,
                tests: o.tests,
                text: o.text,
                move_files: o.move_files,
            }),
            Spec::Function {
                module,
                name: old,
                arity,
            } => Request::RenameFunction(FunctionRename {
                module: module.clone(),
                name: old.clone(),
                arity: *arity,
                to: name,
                text: o.text,
            }),
            Spec::Variable { rel, offset, .. } => Request::RenameVariable(VariableRename {
                rel: rel.clone(),
                offset: *offset,
                to: name,
            }),
            Spec::PipeToCall { rel, offset } => Request::PipeToCall(PipeToCall {
                rel: rel.clone(),
                offset: *offset,
            }),
            Spec::CallToPipe { rel, offset } => Request::CallToPipe(CallToPipe {
                rel: rel.clone(),
                offset: *offset,
            }),
            Spec::InlineVariable { rel, offset } => Request::InlineVariable(InlineVariable {
                rel: rel.clone(),
                offset: *offset,
            }),
            Spec::ExtractFunction { rel, range } => Request::ExtractFunction(ExtractFunction {
                rel: rel.clone(),
                range: range.clone(),
                name,
            }),
            Spec::ExtractAttribute { rel, range } => Request::ExtractAttribute(ExtractAttribute {
                rel: rel.clone(),
                range: range.clone(),
                name: name.trim_start_matches('@').to_owned(),
                all: o.all,
            }),
            Spec::IntroduceAlias { rel, offset } => Request::IntroduceAlias(IntroduceAlias {
                rel: rel.clone(),
                offset: *offset,
            }),
        }
    }
}

/// The options of a refactoring (those that apply to it are shown).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Module: rename the modules nested in it.
    pub nested: bool,
    /// Module: rename its test module (and its file).
    pub tests: bool,
    /// Module: move the files to match the new names.
    pub move_files: bool,
    /// Renames: also in strings, docs and comments.
    pub text: bool,
    /// Attribute: replace the literal's other occurrences in the module.
    pub all: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            nested: true,
            tests: true,
            move_files: true,
            text: true,
            all: true,
        }
    }
}

/// What planning reads: the project, its unsaved buffers and the workspace index.
pub struct PlanInput {
    /// The project root.
    pub root: PathBuf,
    /// Unsaved buffers (absolute path, text): planned on instead of the disk.
    pub overlays: Vec<(PathBuf, Arc<str>)>,
    /// The workspace index (names taken in dependencies), when built.
    pub index: Option<Arc<crate::windex::Published>>,
    /// The project as first read, reused while typing re-plans: the files it read stay
    /// read. Apply checks every file is still as read (Preview Again reads afresh).
    project: Mutex<Option<Arc<Project>>>,
}

impl PlanInput {
    /// Planning input for `root` with these unsaved buffers.
    pub fn new(
        root: PathBuf,
        overlays: Vec<(PathBuf, Arc<str>)>,
        index: Option<Arc<crate::windex::Published>>,
    ) -> Self {
        PlanInput {
            root,
            overlays,
            index,
            project: Mutex::new(None),
        }
    }

    fn project(&self) -> std::io::Result<Arc<Project>> {
        let mut p = self.project.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = &*p {
            return Ok(p.clone());
        }
        let scanned =
            Arc::new(Project::scan(&self.root)?.with_overlays(self.overlays.iter().cloned()));
        *p = Some(scanned.clone());
        Ok(scanned)
    }
}

/// Plans `req` and diffs the result (blocking: run it on a worker).
pub fn plan_and_build(input: &PlanInput, req: &Request) -> (Plan, Built) {
    let project = match input.project() {
        Ok(p) => p,
        Err(e) => {
            let mut plan = Plan::default();
            plan.conflicts.push(ide_refactor::Conflict {
                severity: Severity::Error,
                message: format!("Could not read the project: {e}"),
                rel: None,
                line: None,
            });
            return (plan, change_preview::build(&[]));
        }
    };
    let plan = ide_refactor::plan(req, &project, input.index.as_ref().map(|p| &p.table));
    let built = change_preview::build(&preview_files(&plan));
    (plan, built)
}

/// The preview's files: each as planned on (the buffer, when unsaved) and after.
fn preview_files(plan: &Plan) -> Vec<PreviewFile> {
    plan.files
        .iter()
        .map(|f| PreviewFile {
            rel: f.final_rel().to_owned(),
            from: f.moved_to.as_ref().map(|_| f.rel.clone()),
            kind: ChangeKind::Modified,
            before: Some(Arc::from(f.before.as_bytes())),
            after: Some(Arc::from(f.after.as_bytes())),
        })
        .collect()
}

/// The palette command of a refactoring.
pub(crate) fn action_of(k: Kind) -> Box<dyn Action> {
    match k {
        Kind::Rename => Box::new(crate::actions::RenameSymbol),
        Kind::PipeToCall => Box::new(crate::actions::ConvertPipeToCalls),
        Kind::CallToPipe => Box::new(crate::actions::ConvertToPipe),
        Kind::ExtractFunction => Box::new(crate::actions::ExtractFunction),
        Kind::InlineVariable => Box::new(crate::actions::InlineVariable),
        Kind::ExtractAttribute => Box::new(crate::actions::ExtractModuleAttribute),
        Kind::IntroduceAlias => Box::new(crate::actions::IntroduceAlias),
    }
}

/// The editor's context menu: Rename… and Refactor ▸ before its own items (Elixir only).
pub(crate) fn context_menu(menu: NativeMenu) -> NativeMenu {
    let mut sub = NativeMenu::new();
    for k in Kind::ALL.into_iter().filter(|k| *k != Kind::Rename) {
        sub = sub.menu(k.label(), action_of(k));
    }
    sub = sub.separator().menu(
        "Undo Last Refactoring",
        Box::new(crate::actions::UndoLastRefactoring),
    );
    menu.menu("Rename…", Box::new(crate::actions::RenameSymbol))
        .menu("Refactor This…", Box::new(crate::actions::RefactorThis))
        .submenu("Refactor", sub)
        .separator()
}

/// Events for the workspace.
pub enum RefactorEvent {
    /// Close the view.
    Close,
    /// Write the plan's files not in `exclude` (paths before the refactoring).
    Apply {
        /// The plan shown.
        plan: Arc<Plan>,
        /// Files left out.
        exclude: BTreeSet<String>,
    },
    /// Undo the last apply.
    Undo,
    /// Plan again from the files as they are now (after Apply found some changed).
    Refresh,
    /// Open a project file at a 0-based line.
    Open {
        /// The file.
        rel: String,
        /// The line.
        line: u32,
    },
}

impl EventEmitter<RefactorEvent> for RefactorView {}

/// A finished plan.
struct Ready {
    plan: Arc<Plan>,
    rows: Vec<FileRow>,
    diff: Entity<DiffState>,
    /// Left out (paths before the refactoring).
    exclude: BTreeSet<String>,
    /// Files no longer as the preview found them (apply refused).
    stale: BTreeSet<String>,
    /// Request to preview.
    ms: f64,
}

/// After Apply.
struct AppliedInfo {
    summary: SharedString,
    undone: bool,
}

/// The view.
pub struct RefactorView {
    focus: FocusHandle,
    spec: Spec,
    input: Arc<PlanInput>,
    name: Option<Entity<InputState>>,
    opts: Options,
    /// Bumped per request: a stale answer is dropped.
    generation: u64,
    /// A plan is being made (since).
    planning: Option<Instant>,
    ready: Option<Ready>,
    applied: Option<AppliedInfo>,
    /// Applying or undoing: the footer says what.
    working: Option<SharedString>,
    show_notes: bool,
    opened_at: Option<Instant>,
    _subs: Vec<Subscription>,
}

impl RefactorView {
    /// A view for `spec`, planning at once.
    pub fn new(spec: Spec, input: PlanInput, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subs = Vec::new();
        let name = spec.name_field().map(|(_, value, sel)| {
            let st = cx.new(|cx| InputState::new(window, cx).default_value(value));
            st.update(cx, |s, cx| {
                s.focus(window, cx);
                s.set_selected_range(sel, cx);
            });
            subs.push(cx.subscribe_in(
                &st,
                window,
                |this: &mut Self, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => this.replan(true, cx),
                    InputEvent::PressEnter { .. } => this.apply(cx),
                    _ => {}
                },
            ));
            st
        });
        let focus = cx.focus_handle();
        if name.is_none() {
            window.focus(&focus, cx);
        }
        let mut v = RefactorView {
            focus,
            spec,
            input: Arc::new(input),
            name,
            opts: Options::default(),
            generation: 0,
            planning: None,
            ready: None,
            applied: None,
            working: None,
            show_notes: true,
            opened_at: Some(Instant::now()),
            _subs: subs,
        };
        v.replan(false, cx);
        v
    }

    fn name_value(&self, cx: &App) -> String {
        self.name
            .as_ref()
            .map(|n| n.read(cx).value().to_string())
            .unwrap_or_default()
    }

    /// Plans again (after a keystroke, `debounce`: once typing pauses).
    fn replan(&mut self, debounce: bool, cx: &mut Context<Self>) {
        if self.applied.is_some() {
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let name = self.name_value(cx);
        // A rename to the current name: nothing to plan yet. The files it will read are
        // read meanwhile (a throwaway plan), so the first keystroke's preview is warm.
        if self.spec.current_name().is_some_and(|n| n == name.trim()) {
            let warm = self.ready.is_none() && self.planning.is_none();
            self.ready = None;
            self.planning = None;
            if warm {
                let req = self.spec.request(&format!("{}_", name.trim()), &self.opts);
                let input = self.input.clone();
                cx.background_executor()
                    .spawn(async move { drop(plan_and_build(&input, &req)) })
                    .detach();
            }
            cx.notify();
            return;
        }
        let req = self.spec.request(&name, &self.opts);
        let input = self.input.clone();
        let started = Instant::now();
        self.planning = Some(started);
        cx.notify();
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(DEBOUNCE).await;
                let current = this
                    .update(cx, |v, _| v.generation == generation)
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            let (plan, built) = cx
                .background_executor()
                .spawn(async move { plan_and_build(&input, &req) })
                .await;
            this.update(cx, |v, cx| v.planned(generation, plan, built, started, cx))
                .ok();
        })
        .detach();
    }

    fn planned(
        &mut self,
        generation: u64,
        plan: Plan,
        built: Built,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        let ms = started.elapsed().as_secs_f64() * 1e3;
        log::info!(
            "refactor.preview: {}: {ms:.1} ms to the preview ({} files, {} edits, {} notes, \
             {} conflicts; read {}, parsed {}; plan {:.1} ms)",
            plan.title,
            plan.files.len(),
            plan.edit_count(),
            plan.notes.len(),
            plan.conflicts.len(),
            plan.stats.scan.read,
            plan.stats.scan.matched,
            plan.stats.elapsed.as_secs_f64() * 1e3,
        );
        // Ticks survive a re-plan for files still in it.
        let exclude = self
            .ready
            .as_ref()
            .map(|r| {
                r.exclude
                    .iter()
                    .filter(|x| plan.files.iter().any(|f| &f.rel == *x))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let diff = cx.new(|cx| DiffState::new(built.files, cx).with_mode(DiffMode::Unified));
        self.planning = None;
        self.ready = Some(Ready {
            plan: Arc::new(plan),
            rows: built.rows,
            diff,
            exclude,
            stale: BTreeSet::new(),
            ms,
        });
        cx.notify();
    }

    fn set_opt(&mut self, f: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        f(&mut self.opts);
        self.replan(false, cx);
    }

    fn toggle_file(&mut self, rel: &str, on: bool, cx: &mut Context<Self>) {
        if let Some(r) = &mut self.ready {
            if on {
                r.exclude.remove(rel);
            } else {
                r.exclude.insert(rel.to_owned());
            }
            cx.notify();
        }
    }

    fn reveal(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(r) = &self.ready
            && let Some(p) = r.rows.get(ix).and_then(|row| row.diff_path.clone())
        {
            r.diff.update(cx, |d, cx| d.scroll_to_file(&p, cx));
        }
    }

    /// Whether Apply can run now.
    fn can_apply(&self) -> bool {
        self.planning.is_none()
            && self.working.is_none()
            && self.applied.is_none()
            && self.ready.as_ref().is_some_and(|r| {
                !r.plan.is_blocked()
                    && r.stale.is_empty()
                    && r.plan.files.iter().any(|f| !r.exclude.contains(&f.rel))
            })
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if !self.can_apply() {
            return;
        }
        let Some(r) = &self.ready else { return };
        let n = r.plan.files.len() - r.exclude.len();
        self.working = Some(format!("Writing {}…", plural(n, "file", "files")).into());
        cx.emit(RefactorEvent::Apply {
            plan: r.plan.clone(),
            exclude: r.exclude.clone(),
        });
        cx.notify();
    }

    /// Applying or undoing (`None`: done, or refused).
    pub fn set_working(&mut self, w: Option<SharedString>, cx: &mut Context<Self>) {
        self.working = w;
        cx.notify();
    }

    /// Apply refused: these files are not as the preview found them.
    pub fn set_stale(&mut self, rels: Vec<String>, cx: &mut Context<Self>) {
        self.working = None;
        if let Some(r) = &mut self.ready {
            r.stale = rels.into_iter().collect();
        }
        cx.notify();
    }

    /// Apply wrote the files.
    pub fn applied(&mut self, summary: SharedString, cx: &mut Context<Self>) {
        self.working = None;
        self.applied = Some(AppliedInfo {
            summary,
            undone: false,
        });
        cx.notify();
    }

    /// Undo ran (`done`), or failed with `msg`.
    pub fn undone(&mut self, done: bool, msg: SharedString, cx: &mut Context<Self>) {
        self.working = None;
        if let Some(a) = &mut self.applied {
            a.undone = done;
            a.summary = msg;
        }
        cx.notify();
    }

    /// Plans again from `input` (the files as they are now).
    pub fn set_input(&mut self, input: PlanInput, cx: &mut Context<Self>) {
        self.input = Arc::new(input);
        if let Some(r) = &mut self.ready {
            r.stale.clear();
        }
        self.replan(false, cx);
    }

    /// The view was shown (again): the first frame's time is logged once.
    pub fn opened(&mut self, at: Instant, cx: &mut Context<Self>) {
        self.opened_at = Some(at);
        cx.notify();
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_small()
        .text_color(design::colors(cx).text_muted)
        .child(text.into())
}

fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font_family(cx.theme().mono_font_family.clone())
        .text_small()
        .child(text.into())
}

// ---- rendering ----------------------------------------------------------------------

impl RefactorView {
    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let locked = self.applied.is_some() || self.working.is_some();
        let mut col = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(space::S3)
            .px(space::S4)
            .py(space::S3)
            .border_b_1()
            .border_color(p.border);
        match (&self.name, self.spec.name_field()) {
            (Some(state), Some((label, _, _))) => {
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(space::S3)
                        .child(
                            div()
                                .w(LABEL_WIDTH)
                                .flex_none()
                                .text_color(p.text_muted)
                                .child(label),
                        )
                        .child(
                            div()
                                .w(NAME_WIDTH)
                                .child(Input::new(state).small().disabled(locked)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(hint(
                            match &self.spec {
                                Spec::Module { .. } => "Its references, aliases and files follow",
                                Spec::Function { .. } => {
                                    "Every clause, call, capture, spec, import and delegate"
                                }
                                Spec::Variable { .. } => "Within its scope",
                                Spec::ExtractFunction { .. } => {
                                    "A private function after this one; the selection calls it"
                                }
                                Spec::ExtractAttribute { .. } => {
                                    "@name, defined before the function"
                                }
                                _ => "",
                            },
                            cx,
                        ))),
                );
            }
            _ => {
                col = col.child(hint(self.spec.description(), cx));
            }
        }
        let mut opts = div().flex().flex_wrap().items_center().gap(space::S4);
        let o = self.opts;
        let mut any = false;
        let mut check =
            |id: &'static str, label: &'static str, on: bool, f: fn(&mut Options, bool)| {
                any = true;
                opts = std::mem::replace(&mut opts, div()).child(
                    Checkbox::new(id)
                        .label(label)
                        .checked(on)
                        .disabled(locked)
                        .on_click(cx.listener(move |this, v: &bool, _, cx| {
                            let v = *v;
                            this.set_opt(|o| f(o, v), cx)
                        })),
                );
            };
        match &self.spec {
            Spec::Module { .. } => {
                check("rf-nested", "Nested modules", o.nested, |o, v| o.nested = v);
                check("rf-tests", "Test module", o.tests, |o, v| o.tests = v);
                check("rf-move", "Move files to match", o.move_files, |o, v| {
                    o.move_files = v
                });
                check("rf-text", "Strings, docs and comments", o.text, |o, v| {
                    o.text = v
                });
            }
            Spec::Function { .. } => {
                check("rf-text", "Strings, docs and comments", o.text, |o, v| {
                    o.text = v
                });
            }
            Spec::ExtractAttribute { .. } => {
                check(
                    "rf-all",
                    "Replace every occurrence in the module",
                    o.all,
                    |o, v| o.all = v,
                );
            }
            _ => {}
        }
        if any {
            col = col.child(opts);
        }
        col.into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let Some(r) = &self.ready else {
            if self.planning.is_none() {
                return ui::empty_state(
                    Lucide::PencilLine,
                    "Type the New Name",
                    "The preview follows as you type: every file it changes, before anything \
                     is written.",
                    cx,
                )
                .into_any_element();
            }
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(space::S2)
                .child(Spinner::new().small().color(p.text_muted))
                .child(hint("Finding every reference…", cx))
                .into_any_element();
        };
        let plan = &r.plan;
        let locked = self.applied.is_some() || self.working.is_some();
        let moved = plan.files.iter().filter(|f| f.moved_to.is_some()).count();
        let unsaved = plan.files.iter().filter(|f| f.unsaved).count();
        let mut parts = vec![plural(plan.files.len(), "file", "files")];
        parts.push(plural(plan.edit_count(), "change", "changes"));
        if moved > 0 {
            parts.push(format!("{moved} moved"));
        }
        if unsaved > 0 {
            parts.push(format!("{unsaved} unsaved"));
        }
        let mut col = div().size_full().flex().flex_col();
        col = col.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(space::S2)
                .px(space::S3)
                .py(space::S2)
                .child(div().text_ui().font_weight(FontWeight::SEMIBOLD).child(
                    if plan.files.is_empty() {
                        "No changes".to_owned()
                    } else {
                        parts.join(" · ")
                    },
                ))
                .when(self.planning.is_some(), |d| {
                    d.child(Spinner::new().small().color(p.text_muted))
                })
                .child(ui::spacer())
                .child(
                    div()
                        .flex_none()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(format!("previewed in {:.0} ms", r.ms)),
                ),
        );
        // Errors refuse it; warnings ask for a look.
        let errors: Vec<&ide_refactor::Conflict> = plan
            .conflicts
            .iter()
            .filter(|c| c.severity == Severity::Error)
            .collect();
        let warnings: Vec<&ide_refactor::Conflict> = plan
            .conflicts
            .iter()
            .filter(|c| c.severity == Severity::Warning)
            .collect();
        for (list, tone, ic) in [
            (&errors, Tone::Danger, IconName::CircleX),
            (&warnings, Tone::Warning, IconName::TriangleAlert),
        ] {
            if list.is_empty() || self.applied.is_some() {
                continue;
            }
            let mut lines = div().flex_1().min_w_0().flex().flex_col().gap(space::S0_5);
            for c in list.iter().take(4) {
                let at = match (&c.rel, c.line) {
                    (Some(rel), Some(l)) => format!("  ({rel}:{})", l + 1),
                    (Some(rel), None) => format!("  ({rel})"),
                    _ => String::new(),
                };
                lines = lines.child(format!("{}{at}", c.message));
            }
            if list.len() > 4 {
                lines = lines.child(hint(format!("and {} more", list.len() - 4), cx));
            }
            col = col.child(ui::banner(tone, ic, cx).child(lines));
        }
        if !r.stale.is_empty() && self.applied.is_none() {
            let first = r.stale.iter().next().cloned().unwrap_or_default();
            col = col.child(
                ui::banner(Tone::Danger, IconName::TriangleAlert, cx)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(format!(
                                "{} changed since the preview, so nothing was written.",
                                plural(r.stale.len(), "file", "files")
                            ))
                            .child(hint(first, cx)),
                    )
                    .child(
                        Button::new("rf-again")
                            .label("Preview Again")
                            .outline()
                            .small()
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RefactorEvent::Refresh))),
                    ),
            );
        }
        // What may also be affected (never edited).
        if !plan.notes.is_empty() {
            let n = plan.notes.len();
            let open = self.show_notes;
            let mut notes = div()
                .id("rf-notes")
                .flex_none()
                .max_h(NOTES_MAX_H)
                .overflow_y_scroll()
                .px(space::S2)
                .pb(space::S1);
            if open {
                for (i, note) in plan.notes.iter().enumerate() {
                    let (rel, line) = (note.rel.clone(), note.line);
                    notes = notes.child(
                        div()
                            .id(("rf-note", i))
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .px(space::S2)
                            .py(space::S0_5)
                            .rounded(radius::SM)
                            .hover(move |s| s.bg(p.hover))
                            .cursor_pointer()
                            .child(
                                Icon::new(Lucide::Info)
                                    .size(icon::SM)
                                    .text_color(p.text_muted),
                            )
                            .child(div().flex_none().text_small().child(format!(
                                "{}:{}",
                                note.rel,
                                note.line + 1
                            )))
                            .child(
                                mono(note.excerpt.trim().to_owned(), cx)
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.text_muted),
                            )
                            .child(ui::spacer())
                            .child(
                                div()
                                    .flex_none()
                                    .text_caption()
                                    .text_color(p.text_subtle)
                                    .child(note.reason.clone()),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(RefactorEvent::Open {
                                    rel: rel.clone(),
                                    line,
                                })
                            })),
                    );
                }
            }
            col = col.child(
                div()
                    .flex_none()
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .id("rf-notes-toggle")
                            .flex()
                            .items_center()
                            .gap(space::S1)
                            .px(space::S3)
                            .py(space::S1)
                            .cursor_pointer()
                            .child(
                                Icon::new(if open {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                })
                                .size(icon::XS)
                                .text_color(p.text_muted),
                            )
                            .child(ui::section_label(format!("May Also Be Affected ({n})"), cx))
                            .child(hint("not edited: check these by hand", cx))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_notes = !this.show_notes;
                                cx.notify();
                            })),
                    )
                    .child(notes),
            );
        }
        if r.rows.is_empty() {
            let (title, body) = if plan.is_blocked() {
                ("Nothing to preview", "See the conflict above.")
            } else {
                ("Nothing to change", "No file refers to it.")
            };
            return col
                .child(ui::empty_state(Lucide::CircleCheck, title, body, cx))
                .into_any_element();
        }
        let mut list = div().flex().flex_col();
        for (i, (row, f)) in r.rows.iter().zip(plan.files.iter()).enumerate() {
            let (rel, stale) = (f.rel.clone(), r.stale.contains(&f.rel));
            list = list.child(change_preview::file_row(
                ("rf-file", "rf-inc"),
                i,
                row,
                RowState {
                    included: !r.exclude.contains(&f.rel),
                    locked,
                    badge: stale.then_some("changed"),
                    note: f.unsaved.then_some("unsaved: Apply saves it"),
                },
                move |this: &mut Self, v, cx| this.toggle_file(&rel, v, cx),
                move |this: &mut Self, cx| this.reveal(i, cx),
                cx,
            ));
        }
        col.child(
            div()
                .id("rf-files")
                .flex_none()
                .max_h(FILES_MAX_H)
                .overflow_y_scroll()
                .px(space::S2)
                .pb(space::S2)
                .border_b_1()
                .border_color(p.border)
                .child(list),
        )
        .child(
            div().flex_1().min_h_0().bg(p.editor).child(
                Diff::new(&r.diff)
                    .change_indicator(DiffChangeIndicator::Bars)
                    .sticky_header(true),
            ),
        )
        .into_any_element()
    }

    /// Cancel then the primary action, the primary last, in a footer that never scrolls
    /// (ADR 0453); left of them what stops it, or what it will do.
    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let note = |t: SharedString| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_small()
                .text_color(p.text_muted)
                .child(t)
        };
        if let Some(a) = &self.applied {
            let busy = self.working.clone();
            return ui::footer(cx)
                .when_some(busy.clone(), |d, b| {
                    d.child(Spinner::new().small().color(p.text_muted))
                        .child(note(b))
                })
                .when(busy.is_none(), |d| d.child(note(a.summary.clone())))
                .when(!a.undone, |d| {
                    d.child(
                        Button::new("rf-undo")
                            .icon(Icon::new(Lucide::Undo2))
                            .label("Undo")
                            .outline()
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(RefactorEvent::Undo))),
                    )
                })
                .child(
                    Button::new("rf-done")
                        .label("Done")
                        .primary()
                        .disabled(busy.is_some())
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(RefactorEvent::Close))),
                )
                .into_any_element();
        }
        let status: SharedString = match (&self.working, &self.ready) {
            (Some(w), _) => w.clone(),
            (None, None) if self.planning.is_none() => "Type a new name to see what changes".into(),
            (None, None) => "Planning…".into(),
            (None, Some(r)) => {
                let plan = &r.plan;
                let total = plan.files.len();
                let n = plan
                    .files
                    .iter()
                    .filter(|f| !r.exclude.contains(&f.rel))
                    .count();
                let moves = plan
                    .files
                    .iter()
                    .any(|f| f.moved_to.is_some() && !r.exclude.contains(&f.rel));
                if self.planning.is_some() {
                    "Updating the preview…".into()
                } else if let Some(c) = plan
                    .conflicts
                    .iter()
                    .find(|c| c.severity == Severity::Error)
                {
                    c.message.clone().into()
                } else if !r.stale.is_empty() {
                    "Preview again: files changed since".into()
                } else if total == 0 {
                    "Nothing to change".into()
                } else if n == 0 {
                    "No files ticked".into()
                } else if n < total && self.spec.is_rename() {
                    format!(
                        "{n} of {total} files: the {} left out keep the old name",
                        if total - n == 1 { "one" } else { "ones" }
                    )
                    .into()
                } else if n < total {
                    format!("{n} of {total} files; the rest stay as they are").into()
                } else if moves {
                    "Writes what the diff shows; one Undo puts it back, moves included".into()
                } else {
                    "Writes what the diff shows; one Undo puts it all back".into()
                }
            }
        };
        let n = self
            .ready
            .as_ref()
            .map(|r| {
                r.plan
                    .files
                    .iter()
                    .filter(|f| !r.exclude.contains(&f.rel))
                    .count()
            })
            .unwrap_or(0);
        ui::footer(cx)
            .when(self.working.is_some(), |d| {
                d.child(Spinner::new().small().color(p.text_muted))
            })
            .child(note(status))
            .child(
                Button::new("rf-cancel")
                    .label("Cancel")
                    .outline()
                    .disabled(self.working.is_some())
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RefactorEvent::Close))),
            )
            .child(
                Button::new("rf-apply")
                    .label(if n == 0 {
                        "Apply".to_owned()
                    } else {
                        format!("Apply {}", plural(n, "File", "Files"))
                    })
                    .primary()
                    .disabled(!self.can_apply())
                    .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
            )
            .into_any_element()
    }
}

impl Focusable for RefactorView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RefactorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(at) = self.opened_at.take() {
            window.on_next_frame(move |_, _| {
                log::info!(
                    "refactor.open: {:.2} ms to the first frame",
                    at.elapsed().as_secs_f64() * 1000.0
                );
            });
        }
        let p = *design::colors(cx);
        let header = ui::panel_header(cx)
            .text_ui()
            .font_weight(FontWeight::NORMAL)
            .text_color(p.text)
            .child(Icon::new(self.spec.icon()).size(icon::SM))
            .child(div().text_title().child(self.spec.title()))
            .child(
                mono(self.spec.subject(), cx)
                    .text_color(p.text_muted)
                    .min_w_0()
                    .truncate(),
            )
            .child(ui::spacer())
            .child(
                ui::icon_button("rf-x", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(RefactorEvent::Close))),
            );
        div()
            .id("refactor")
            .key_context("Refactor")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                match ev.keystroke.key.as_str() {
                    "escape" if this.working.is_none() => cx.emit(RefactorEvent::Close),
                    "enter" if this.name.is_none() => this.apply(cx),
                    _ => {}
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .text_ui()
            .text_color(p.text)
            .child(header)
            .child(self.render_form(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(self.working.is_some(), |d| {
                        d.opacity(design::opacity::DISABLED)
                    })
                    .child(self.render_body(cx)),
            )
            .child(self.render_footer(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, Spec};
    use ide_refactor::Request;

    #[test]
    fn a_spec_becomes_its_request() {
        let spec = Spec::Module {
            from: "Shop.Catalog".into(),
        };
        let (label, value, sel) = spec.name_field().unwrap();
        assert_eq!(
            (label, value.as_str(), sel),
            ("New name", "Shop.Catalog", 5..12)
        );
        let o = Options {
            tests: false,
            ..Options::default()
        };
        match spec.request(" Shop.Inventory ", &o) {
            Request::RenameModule(r) => {
                assert_eq!(r.to, "Shop.Inventory");
                assert!(r.nested && !r.tests && r.move_files && r.text);
            }
            r => panic!("{r:?}"),
        }
        let spec = Spec::ExtractAttribute {
            rel: "lib/a.ex".into(),
            range: 3..7,
        };
        match spec.request("@timeout", &Options::default()) {
            Request::ExtractAttribute(r) => assert_eq!(r.name, "timeout"),
            r => panic!("{r:?}"),
        }
        assert!(
            Spec::PipeToCall {
                rel: "lib/a.ex".into(),
                offset: 0
            }
            .name_field()
            .is_none()
        );
    }
}
