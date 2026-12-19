//! Generate (ticket C-17; ADRs 0510–0517): Phoenix, Ecto and Igniter generators, previewed
//! before anything is written. One view in the editor area: the form on the left (which
//! generator; the context, schema, table and fields with their types; the options, each
//! with the flag it adds; the exact command), the preview on the right (what the generator
//! created and changed, as a diff, and what it says to do next), and the actions in a
//! footer that never scrolls.
//!
//! - **Nothing runs before Preview**, and Preview runs only in a trusted folder (G9): the
//!   generator runs in a scratch copy of the project (`ide_mix::generators`), through the
//!   job queue, off the UI thread.
//! - **Shown equals written.** Apply writes the bytes the diff shows (it never runs the
//!   generator again, so migration timestamps are the ones shown), and only after every
//!   included file is checked to be as the preview found it.
//! - **One undo.** Undo puts every file back and deletes the files Apply created.
//! - **Next steps** are the generator's own instructions, with what can be done from here:
//!   the routes can be added to the router as part of the change (shown in the diff), a
//!   file can be opened, `mix deps.get` run; commands that touch a database are shown to
//!   copy, not run.
//!
//! The workspace runs the preview, apply and undo (`workspace_glue.rs`); this module is the
//! view.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::diff::{Diff, DiffChangeIndicator, DiffFile, DiffMode, DiffState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_mix::generators::fields::ARRAY_INNER;
use ide_mix::generators::spec::{Checks, SpecField};
use ide_mix::generators::steps::{RouteScope, add_routes};
use ide_mix::generators::{
    Available, ChangeKind, ChangeSet, Conflict, ConflictReason, Control, Field, FieldType, GenSpec,
    Generator, HashingLib, PostStep, Preview, PreviewEvent, SIMPLE_TYPES, Scope, Stage, StepAction,
};
use ide_mix::new_project::MixCommand;

use crate::design::ui::Tone;
use crate::design::{self, TypeScale as _, icon, radius, size, space, ui};

type Lucide = gpui_kit::assets::IconName;

/// The form column's width (the preview takes the rest).
const FORM_WIDTH: Pixels = px(440.);
/// The width of a field label ("Context").
const FIELD_LABEL: Rems = rems(4.5);
/// A field row's type button.
const TYPE_WIDTH: Rems = rems(8.5);
/// The changed-files list's height before it scrolls.
const FILES_MAX_H: Rems = rems(12.);
/// Output lines kept, and shown while it runs.
const LOG_LINES: usize = 2_000;
const SHOWN_LINES: usize = 14;
/// How often the elapsed time repaints while it runs.
const TICK: Duration = Duration::from_millis(500);

/// Events for the workspace.
pub enum GenerateEvent {
    /// Close the view.
    Close,
    /// Ask to trust the folder.
    Trust,
    /// Run this command in the scratch copy.
    Preview(MixCommand),
    /// Write the change set's files not in `exclude`.
    Apply {
        /// What apply writes (the generator's changes, with the routes when ticked).
        changes: ChangeSet,
        /// Files left out.
        exclude: BTreeSet<String>,
    },
    /// Undo the last apply.
    Undo,
    /// Apply it again after an undo.
    Redo,
    /// Save every unsaved file, then check again.
    SaveAll,
    /// Open a project file (relative to the project), at a 0-based line.
    Open {
        /// The file.
        rel: String,
        /// The line.
        line: Option<u32>,
    },
    /// Run `mix <args>` through the job queue (offered only for safe tasks).
    Run(Vec<String>),
}

/// A changed file as the list shows it.
#[derive(Clone, Debug)]
pub struct FileRow {
    /// Project-relative path.
    pub rel: String,
    /// New, edited or removed.
    pub kind: ChangeKind,
    /// Lines added and removed.
    pub added: u32,
    pub removed: u32,
    /// Not text.
    pub binary: bool,
    /// The diff's name for it (to scroll to).
    pub diff_path: Option<SharedString>,
}

/// The diff of a change set, made off the UI thread.
pub struct Built {
    /// One `Diff` file per text change.
    pub files: Vec<DiffFile>,
    /// The list.
    pub rows: Vec<FileRow>,
}

/// Diffs every file of `changes` (blocking: run it on a worker).
pub fn build(changes: &ChangeSet) -> Built {
    let mut files = Vec::with_capacity(changes.files.len());
    let mut rows = Vec::with_capacity(changes.files.len());
    for f in &changes.files {
        let before = f.before.as_deref().unwrap_or_default();
        let after = f.after.as_deref().unwrap_or_default();
        let d = ide_git::FileDiff::compute(before, after, ide_git::DiffOptions::default());
        let old = match f.kind {
            ChangeKind::Created => "/dev/null".to_owned(),
            _ => format!("a/{}", f.rel),
        };
        let new = match f.kind {
            ChangeKind::Deleted => "/dev/null".to_owned(),
            _ => format!("b/{}", f.rel),
        };
        let c = crate::diff_view::Computed::from_diff(&d, &old, &new);
        let diff_path = c.files.first().map(|df| df.path().clone());
        files.extend(c.files);
        rows.push(FileRow {
            rel: f.rel.clone(),
            kind: f.kind,
            added: c.stats.0,
            removed: c.stats.1,
            binary: c.binary,
            diff_path,
        });
    }
    Built { files, rows }
}

/// The routes a post-step offers to add.
#[derive(Clone, Debug)]
struct Routes {
    rel: String,
    snippet: String,
    scope: RouteScope,
}

/// A field row of the form.
struct FieldRow {
    name: Entity<InputState>,
    /// `string`, `array`, `references`, `enum`, …
    ty: SharedString,
    /// The array's inner type, the referenced table, the enum's values.
    extra: Entity<InputState>,
    unique: bool,
    redact: bool,
    _subs: [Subscription; 2],
}

/// The generator's run.
struct Running {
    command: SharedString,
    stage: Stage,
    started: Instant,
    control: Arc<Control>,
    cancelling: bool,
    prompt: Option<SharedString>,
}

/// After Apply.
struct AppliedInfo {
    summary: SharedString,
    /// Undo ran (Redo applies again).
    undone: bool,
}

/// A finished preview.
struct Ready {
    preview: Arc<Preview>,
    /// The generator's changes.
    base: ChangeSet,
    /// What Apply writes: `base`, with the routes when ticked.
    changes: ChangeSet,
    rows: Vec<FileRow>,
    diff: Entity<DiffState>,
    exclude: BTreeSet<String>,
    routes: Option<Routes>,
    routes_on: bool,
    conflicts: BTreeMap<String, ConflictReason>,
    applied: Option<AppliedInfo>,
    /// Applying, undoing, or rebuilding the diff.
    working: Option<SharedString>,
}

enum Phase {
    Idle,
    Running(Running),
    Failed {
        title: SharedString,
        message: SharedString,
    },
    Ready(Box<Ready>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Changes,
    Steps,
    Output,
}

/// The view.
pub struct GenerateView {
    focus: FocusHandle,
    generator: Generator,
    available: Option<Arc<Available>>,
    app_module: Option<String>,
    trusted: bool,
    // The form.
    context: Entity<InputState>,
    schema: Entity<InputState>,
    table: Entity<InputState>,
    table_edited: bool,
    migration: Entity<InputState>,
    task: Entity<InputState>,
    task_args: Entity<InputState>,
    web: Entity<InputState>,
    scope_name: Entity<InputState>,
    fields: Vec<FieldRow>,
    options: ide_mix::generators::GenOptions,
    // The preview.
    phase: Phase,
    tab: Tab,
    log: VecDeque<SharedString>,
    answer: Entity<InputState>,
    ticker: Option<Task<()>>,
    opened_at: Option<Instant>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<GenerateEvent> for GenerateView {}

impl Focusable for GenerateView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl GenerateView {
    /// A form for `generator`, with `context` filled when given (the Files menu's folder).
    pub fn new(
        generator: Generator,
        context: Option<String>,
        trusted: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |ph: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(ph))
        };
        let context_in = input("Catalog", window, cx);
        let schema = input("Product", window, cx);
        let table = input("products", window, cx);
        let migration = input("add_sku_to_products", window, cx);
        let task = input("igniter.install ash", window, cx);
        let task_args = input("arguments", window, cx);
        let web = input("Admin", window, cx);
        let scope_name = input("user", window, cx);
        let answer = input("Answer", window, cx);
        let mut subs = Vec::new();
        for i in [
            &context_in,
            &migration,
            &task,
            &task_args,
            &web,
            &scope_name,
        ] {
            subs.push(
                cx.subscribe_in(i, window, |this, _, ev: &InputEvent, _, cx| {
                    this.on_input(ev, cx)
                }),
            );
        }
        subs.push(
            cx.subscribe_in(&schema, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::Change = ev {
                    this.schema_changed(window, cx);
                }
                this.on_input(ev, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&table, window, |this, _, ev: &InputEvent, _, cx| {
                if let InputEvent::Change = ev {
                    let t = this.table.read(cx).value().trim().to_owned();
                    let s = this.schema.read(cx).value().trim().to_owned();
                    this.table_edited = t != ide_mix::generators::spec::default_table(&s);
                }
                this.on_input(ev, cx);
            }),
        );
        subs.push(
            cx.subscribe_in(&answer, window, |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.send_answer(None, window, cx);
                }
            }),
        );
        let mut v = Self {
            focus: cx.focus_handle(),
            generator: Generator::Live,
            available: None,
            app_module: None,
            trusted,
            context: context_in,
            schema,
            table,
            table_edited: false,
            migration,
            task,
            task_args,
            web,
            scope_name,
            fields: Vec::new(),
            options: Default::default(),
            phase: Phase::Idle,
            tab: Tab::Changes,
            log: VecDeque::new(),
            answer,
            ticker: None,
            opened_at: None,
            _subs: subs,
        };
        v.add_field(window, cx);
        v.set_generator(generator, window, cx);
        if let Some(c) = context {
            v.context.update(cx, |s, cx| s.set_value(c, window, cx));
        }
        v
    }

    /// Shown (again): logs the time to the first frame once.
    pub fn opened(&mut self, at: Instant, window: &mut Window, cx: &mut Context<Self>) {
        self.opened_at = Some(at);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Switches the form to `g` (from an entry point), unless a run is in progress.
    pub fn preset(
        &mut self,
        g: Generator,
        context: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_busy() {
            return;
        }
        self.set_generator(g, window, cx);
        if let Some(c) = context {
            self.context.update(cx, |s, cx| s.set_value(c, window, cx));
        }
    }

    /// What the project has (read on a worker by the workspace).
    pub fn set_available(
        &mut self,
        a: Available,
        app_module: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.available = Some(Arc::new(a));
        self.app_module = app_module;
        cx.notify();
    }

    /// The folder's trust changed.
    pub fn set_trusted(&mut self, trusted: bool, cx: &mut Context<Self>) {
        self.trusted = trusted;
        cx.notify();
    }

    /// The previewed command (`mix phx.gen.live …`), for messages.
    pub fn last_command(&self) -> SharedString {
        match &self.phase {
            Phase::Ready(r) => r.preview.command.display().into(),
            _ => SharedString::default(),
        }
    }

    /// A preview, apply or undo is in progress.
    pub fn is_busy(&self) -> bool {
        match &self.phase {
            Phase::Running(_) => true,
            Phase::Ready(r) => r.working.is_some(),
            _ => false,
        }
    }

    // ---- the form --------------------------------------------------------------------

    fn on_input(&mut self, ev: &InputEvent, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => cx.notify(),
            // Enter in a field is Preview, as in a dialog (the footer says so).
            InputEvent::PressEnter { .. } => self.preview(cx),
            _ => {}
        }
    }

    fn schema_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edited {
            return;
        }
        let s = self.schema.read(cx).value().trim().to_owned();
        let t = ide_mix::generators::spec::default_table(&s);
        if *self.table.read(cx).value() != *t {
            self.table.update(cx, |i, cx| i.set_value(t, window, cx));
        }
    }

    fn set_generator(&mut self, g: Generator, window: &mut Window, cx: &mut Context<Self>) {
        let was_auth = matches!(self.generator, Generator::Auth);
        self.generator = g.clone();
        // Authentication's usual names, and back to blank after it.
        let names: Option<(&str, &str, &str)> = match (&g, was_auth) {
            (Generator::Auth, _) => Some(("Accounts", "User", "users")),
            (_, true) => Some(("", "", "")),
            _ => None,
        };
        if let Some((c, s, t)) = names {
            self.context.update(cx, |i, cx| i.set_value(c, window, cx));
            self.schema.update(cx, |i, cx| i.set_value(s, window, cx));
            self.table.update(cx, |i, cx| i.set_value(t, window, cx));
            self.table_edited = false;
        }
        cx.notify();
    }

    fn add_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("name"));
        let extra = cx.new(|cx| InputState::new(window, cx));
        let subs = [
            cx.subscribe_in(&name, window, |this, _, ev: &InputEvent, _, cx| {
                this.on_input(ev, cx)
            }),
            cx.subscribe_in(&extra, window, |this, _, ev: &InputEvent, _, cx| {
                this.on_input(ev, cx)
            }),
        ];
        self.fields.push(FieldRow {
            name,
            ty: "string".into(),
            extra,
            unique: false,
            redact: false,
            _subs: subs,
        });
        cx.notify();
    }

    fn set_field_type(
        &mut self,
        i: usize,
        ty: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(f) = self.fields.get_mut(i) else {
            return;
        };
        f.ty = ty.clone();
        let ph = match ty.as_ref() {
            "array" => "string",
            "references" => "table, e.g. users",
            "enum" => "draft published",
            _ => "",
        };
        f.extra
            .update(cx, |s, cx| s.set_placeholder(ph, window, cx));
        cx.notify();
    }

    fn field(&self, row: &FieldRow, cx: &App) -> Field {
        let extra = row.extra.read(cx).value().trim().to_owned();
        let ty = match row.ty.as_ref() {
            "array" => FieldType::Array(if extra.is_empty() {
                "string".to_owned()
            } else {
                extra
            }),
            "references" => FieldType::References(extra),
            "enum" => FieldType::Enum(
                extra
                    .split(|c: char| c.is_whitespace() || c == ',' || c == ':')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ),
            t => FieldType::Simple(t.to_owned()),
        };
        Field {
            name: row.name.read(cx).value().trim().to_owned(),
            ty,
            unique: row.unique,
            redact: row.redact,
        }
    }

    fn spec(&self, cx: &App) -> GenSpec {
        let v = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let generator = match &self.generator {
            Generator::Task(_) => Generator::Task(v(&self.task)),
            g => g.clone(),
        };
        let mut options = self.options.clone();
        options.web = v(&self.web);
        if let Scope::Named(_) = options.scope {
            options.scope = Scope::Named(v(&self.scope_name));
        }
        GenSpec {
            generator,
            context: v(&self.context),
            schema: v(&self.schema),
            table: v(&self.table),
            fields: self.fields.iter().map(|f| self.field(f, cx)).collect(),
            options,
            migration: v(&self.migration),
            task_args: v(&self.task_args),
        }
    }

    fn installers(&self) -> Vec<String> {
        self.available
            .as_ref()
            .map(|a| a.installer_tasks())
            .unwrap_or_default()
    }

    fn command(&self, cx: &App) -> Result<MixCommand, Vec<ide_mix::generators::SpecError>> {
        let installers = self.installers();
        let checks = Checks {
            app_module: self.app_module.as_deref(),
            supported: self.available.as_ref().map(|a| &a.supported),
            installers: &installers,
        };
        self.spec(cx).command(&checks)
    }

    /// Why the generator cannot run in this project (Phoenix or Ecto missing from deps/).
    fn missing(&self, g: &Generator) -> Option<&'static str> {
        let a = self.available.as_ref()?;
        match g {
            Generator::Task(_) => None,
            g if a.built_in.contains(g) => None,
            Generator::Migration => Some("ecto_sql is not in deps/: run mix deps.get"),
            _ => Some("Phoenix is not in deps/: run mix deps.get"),
        }
    }

    fn blocker(&self, cx: &App) -> Option<SharedString> {
        if self.available.is_none() {
            return Some("Reading the project's generators…".into());
        }
        if let Some(m) = self.missing(&self.generator) {
            return Some(m.into());
        }
        match self.command(cx) {
            Ok(_) => None,
            Err(e) => e.first().map(|e| SharedString::from(e.message.clone())),
        }
    }

    // ---- running ---------------------------------------------------------------------

    fn preview(&mut self, cx: &mut Context<Self>) {
        if self.is_busy() {
            return;
        }
        if !self.trusted {
            cx.emit(GenerateEvent::Trust);
            return;
        }
        if self.blocker(cx).is_some() {
            return;
        }
        if let Ok(c) = self.command(cx) {
            cx.emit(GenerateEvent::Preview(c));
        }
    }

    /// The workspace started the run.
    pub fn running(&mut self, command: &MixCommand, control: Arc<Control>, cx: &mut Context<Self>) {
        self.log.clear();
        self.tab = Tab::Changes;
        self.phase = Phase::Running(Running {
            command: command.display().into(),
            stage: Stage::Copying,
            started: Instant::now(),
            control,
            cancelling: false,
            prompt: None,
        });
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    /// Progress from the run.
    pub fn progress(&mut self, ev: PreviewEvent, cx: &mut Context<Self>) {
        let Phase::Running(r) = &mut self.phase else {
            return;
        };
        match ev {
            PreviewEvent::Stage(s) => r.stage = s,
            PreviewEvent::Line(l) => {
                r.prompt = None;
                if self.log.len() == LOG_LINES {
                    self.log.pop_front();
                }
                self.log.push_back(l.into());
            }
            PreviewEvent::Prompt(q) => r.prompt = Some(q.into()),
            PreviewEvent::Copied(_) | PreviewEvent::Job(_) => {}
        }
        cx.notify();
    }

    fn send_answer(&mut self, text: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let Phase::Running(r) = &mut self.phase else {
            return;
        };
        let t = match text {
            Some(t) => t.to_owned(),
            None => self.answer.read(cx).value().to_string(),
        };
        r.control.answer(t.clone());
        r.prompt = None;
        let shown = format!("> {t}");
        self.log.push_back(shown.into());
        self.answer.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    fn cancel_run(&mut self, cx: &mut Context<Self>) {
        if let Phase::Running(r) = &mut self.phase {
            r.control.cancel();
            r.cancelling = true;
            cx.notify();
        }
    }

    /// The run failed (or was cancelled: `None`).
    pub fn failed(
        &mut self,
        failure: Option<(SharedString, SharedString)>,
        output: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.ticker = None;
        if !output.is_empty() {
            self.log = output.into_iter().map(SharedString::from).collect();
        }
        self.phase = match failure {
            Some((title, message)) => {
                self.tab = Tab::Output;
                Phase::Failed { title, message }
            }
            None => Phase::Idle,
        };
        cx.notify();
    }

    /// The preview is ready; `built` is its diff.
    pub fn ready(&mut self, preview: Preview, built: Built, cx: &mut Context<Self>) {
        self.ticker = None;
        self.log = preview
            .output
            .iter()
            .cloned()
            .map(SharedString::from)
            .collect();
        let routes = preview.steps.iter().find_map(|s| {
            s.actions.iter().find_map(|a| match a {
                StepAction::Routes {
                    rel,
                    snippet,
                    scope,
                } => Some(Routes {
                    rel: rel.clone(),
                    snippet: snippet.clone(),
                    scope: *scope,
                }),
                _ => None,
            })
        });
        let conflicts = preview
            .changes
            .stale
            .iter()
            .map(|r| (r.clone(), ConflictReason::ChangedDuringPreview))
            .collect();
        let diff = cx.new(|cx| DiffState::new(built.files, cx).with_mode(DiffMode::Unified));
        let base = preview.changes.clone();
        self.tab = Tab::Changes;
        self.phase = Phase::Ready(Box::new(Ready {
            changes: base.clone(),
            base,
            preview: Arc::new(preview),
            rows: built.rows,
            diff,
            exclude: BTreeSet::new(),
            routes_on: false,
            routes,
            conflicts,
            applied: None,
            working: None,
        }));
        // Adding the routes is the usual next step: on by default, and in the diff.
        if matches!(&self.phase, Phase::Ready(r) if r.routes.is_some()) {
            self.set_routes(true, cx);
        }
        cx.notify();
    }

    fn set_routes(&mut self, on: bool, cx: &mut Context<Self>) {
        let Phase::Ready(r) = &mut self.phase else {
            return;
        };
        let Some(routes) = r.routes.clone() else {
            return;
        };
        r.routes_on = on;
        r.working = Some("Updating the diff…".into());
        let base = r.base.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let out = cx
                .background_executor()
                .spawn(async move {
                    // `None`: the scope was not found or the routes are there already.
                    let (changes, added) = if on {
                        match base
                            .with_edit(&routes.rel, |t| {
                                add_routes(t, &routes.snippet, routes.scope)
                            })
                            .ok()
                            .flatten()
                        {
                            Some(c) => (c, true),
                            None => (base, false),
                        }
                    } else {
                        (base, true)
                    };
                    let built = build(&changes);
                    (changes, built, added)
                })
                .await;
            this.update(cx, |this, cx| {
                if let Phase::Ready(r) = &mut this.phase {
                    let (changes, built, added) = out;
                    if !added {
                        r.routes = None;
                        r.routes_on = false;
                    }
                    r.changes = changes;
                    r.rows = built.rows;
                    r.diff.update(cx, |d, cx| d.set_files(built.files, cx));
                    r.working = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Apply refused: these files are not as the preview found them.
    pub fn set_conflicts(&mut self, conflicts: Vec<Conflict>, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &mut self.phase {
            r.working = None;
            r.conflicts = conflicts.into_iter().map(|c| (c.rel, c.reason)).collect();
            for rel in r.preview.changes.stale.iter() {
                r.conflicts
                    .entry(rel.clone())
                    .or_insert(ConflictReason::ChangedDuringPreview);
            }
            cx.notify();
        }
    }

    /// Applying or undoing: the footer shows `msg`.
    pub fn set_working(&mut self, msg: Option<SharedString>, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &mut self.phase {
            r.working = msg;
            cx.notify();
        }
    }

    /// Written.
    pub fn applied(&mut self, summary: SharedString, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &mut self.phase {
            r.working = None;
            r.conflicts.clear();
            r.applied = Some(AppliedInfo {
                summary,
                undone: false,
            });
            if r.preview.steps.iter().any(|s| !s.text.is_empty()) {
                self.tab = Tab::Steps;
            }
            cx.notify();
        }
    }

    /// Undone (or redone: `undone == false`).
    pub fn undone(&mut self, undone: bool, summary: SharedString, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &mut self.phase
            && let Some(a) = &mut r.applied
        {
            r.working = None;
            a.undone = undone;
            a.summary = summary;
            cx.notify();
        }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Phase::Ready(r) = &mut self.phase else {
            return;
        };
        if r.working.is_some() || r.applied.is_some() || !self.trusted {
            return;
        }
        r.working = Some("Checking the files…".into());
        cx.emit(GenerateEvent::Apply {
            changes: r.changes.clone(),
            exclude: r.exclude.clone(),
        });
        cx.notify();
    }

    fn toggle_file(&mut self, rel: &str, on: bool, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &mut self.phase {
            if on {
                r.exclude.remove(rel);
            } else {
                r.exclude.insert(rel.to_owned());
            }
            cx.notify();
        }
    }

    fn reveal(&mut self, rel: &str, cx: &mut Context<Self>) {
        if let Phase::Ready(r) = &self.phase
            && let Some(p) = r
                .rows
                .iter()
                .find(|row| row.rel == rel)
                .and_then(|row| row.diff_path.clone())
        {
            r.diff.update(cx, |d, cx| d.scroll_to_file(&p, cx));
            self.tab = Tab::Changes;
            cx.notify();
        }
    }
}

// ---- rendering ----------------------------------------------------------------------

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

fn kind_icon(k: ChangeKind) -> (Lucide, Tone) {
    match k {
        ChangeKind::Created => (Lucide::FilePlus, Tone::Success),
        ChangeKind::Modified => (Lucide::FilePen, Tone::Warning),
        ChangeKind::Deleted => (Lucide::FileMinus, Tone::Danger),
    }
}

fn stage_text(s: Stage) -> &'static str {
    match s {
        Stage::Copying => "Updating the scratch copy",
        Stage::Queued => "Waiting for the job queue",
        Stage::Running => "Running in the scratch copy",
        Stage::Capturing => "Reading what it changed",
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

impl GenerateView {
    fn render_generators(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let mono_font = cx.theme().mono_font_family.clone();
        let mut all: Vec<Generator> = Generator::BUILT_IN.to_vec();
        all.push(Generator::Task(String::new()));
        let current = std::mem::discriminant(&self.generator);
        let tile = |i: usize, g: Generator, cx: &mut Context<Self>| {
            let on = std::mem::discriminant(&g) == current;
            let missing = self.missing(&g).is_some();
            let (title, task): (SharedString, SharedString) = match &g {
                Generator::Task(_) => ("Igniter or Other".into(), "mix <task>".into()),
                g => (
                    g.label().to_owned().into(),
                    format!("mix {}", g.task()).into(),
                ),
            };
            let pick = g.clone();
            div()
                .id(("gen-kind", i))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(space::S0_5)
                .px(space::S2)
                .py(space::S1_5)
                .rounded(radius::MD)
                .border_1()
                .border_color(if on { p.accent } else { p.border_strong })
                .when(on, |d| d.bg(p.selected_inactive))
                .when(!on, |d| d.hover(move |s| s.bg(p.hover)))
                .cursor_pointer()
                .child(
                    div()
                        .text_ui()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .when(missing, |d| d.text_color(p.text_muted))
                        .child(title),
                )
                .child(
                    div()
                        .font_family(mono_font.clone())
                        .text_caption()
                        .text_color(p.text_subtle)
                        .truncate()
                        .child(task),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    if !this.is_busy() {
                        this.set_generator(pick.clone(), window, cx)
                    }
                }))
        };
        let mut grid = div().flex().flex_col().gap(space::S2);
        let mut it = all.into_iter().enumerate();
        while let Some((i, g)) = it.next() {
            let mut row = div().flex().gap(space::S2).child(tile(i, g, cx));
            if let Some((j, g)) = it.next() {
                row = row.child(tile(j, g, cx));
            }
            grid = grid.child(row);
        }
        section("Generator", cx)
            .child(grid)
            .child(hint(self.generator.about(), cx))
            .into_any_element()
    }

    fn render_names(&self, cx: &mut Context<Self>) -> AnyElement {
        let g = self.generator.clone();
        let installers = self.installers();
        let checks = Checks {
            app_module: self.app_module.as_deref(),
            supported: self.available.as_ref().map(|a| &a.supported),
            installers: &installers,
        };
        let errors = self.spec(cx).errors(&checks);
        // An empty input's error is only in the footer: no red text before typing.
        let filled: Vec<SpecField> = [
            (SpecField::Context, &self.context),
            (SpecField::Schema, &self.schema),
            (SpecField::Table, &self.table),
            (SpecField::Migration, &self.migration),
            (SpecField::Task, &self.task),
        ]
        .into_iter()
        .filter(|(_, i)| !i.read(cx).value().trim().is_empty())
        .map(|(f, _)| f)
        .collect();
        let err_for = |f: SpecField| -> Option<String> {
            if !filled.contains(&f) {
                return None;
            }
            errors
                .iter()
                .find(|e| e.field == f)
                .map(|e| e.message.clone())
        };
        let label = |t: &'static str| div().w(FIELD_LABEL).flex_none().text_ui().child(t);
        let indent = |d: Div| {
            div()
                .flex()
                .child(div().w(FIELD_LABEL).flex_none())
                .child(d)
        };
        let row = |l: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(label(l))
                .child(div().flex_1().child(Input::new(input).small()))
        };
        let mut s = section(
            match g {
                Generator::Migration => "Migration",
                Generator::Task(_) => "Task",
                _ => "Names",
            },
            cx,
        );
        if g.has_context() {
            s = s.child(row("Context", &self.context));
            if let Some(e) = err_for(SpecField::Context) {
                s = s.child(indent(error_text(e, cx)));
            }
        }
        if g.has_schema() {
            s = s.child(row("Schema", &self.schema));
            if let Some(e) = err_for(SpecField::Schema) {
                s = s.child(indent(error_text(e, cx)));
            }
            s = s.child(row("Table", &self.table));
            if let Some(e) = err_for(SpecField::Table) {
                s = s.child(indent(error_text(e, cx)));
            }
        }
        if matches!(g, Generator::Migration) {
            s = s.child(row("Name", &self.migration));
            if let Some(e) = err_for(SpecField::Migration) {
                s = s.child(indent(error_text(e, cx)));
            }
            s = s.child(indent(hint(
                "Creates priv/repo/migrations/<timestamp>_<name>.exs; the diff shows the exact name",
                cx,
            )));
        }
        if let Generator::Task(_) = g {
            let tasks: Vec<(String, SharedString)> = self
                .available
                .as_ref()
                .map(|a| {
                    let mut v: Vec<(String, SharedString)> = a
                        .installers
                        .iter()
                        .map(|i| (i.task.clone(), format!("{} ({})", i.task, i.package).into()))
                        .collect();
                    v.extend(a.igniter.iter().map(|t| (t.clone(), t.clone().into())));
                    v.extend(a.other_phx.iter().map(|t| (t.clone(), t.clone().into())));
                    v
                })
                .unwrap_or_default();
            let weak = cx.entity().downgrade();
            let picker = Button::new("gen-task-pick")
                .label("Found…")
                .outline()
                .small()
                .disabled(tasks.is_empty())
                .dropdown_menu(move |mut menu, _, _| {
                    for (task, label) in tasks.iter() {
                        let (w, task) = (weak.clone(), task.clone());
                        menu = menu.item(PopupMenuItem::new(label.clone()).on_click(
                            move |_, window, cx| {
                                let task = task.clone();
                                w.update(cx, |this, cx| {
                                    this.task.update(cx, |s, cx| s.set_value(task, window, cx));
                                    cx.notify();
                                })
                                .ok();
                            },
                        ));
                    }
                    menu
                });
            s = s
                .child(row("Task", &self.task).child(picker))
                .child(row("Arguments", &self.task_args));
            if let Some(e) = err_for(SpecField::Task) {
                s = s.child(indent(error_text(e, cx)));
            }
            s = s.child(indent(hint(
                "Igniter tasks get --yes: the preview is where you confirm",
                cx,
            )));
        }
        s.into_any_element()
    }

    fn render_fields(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let installers = self.installers();
        let checks = Checks {
            app_module: self.app_module.as_deref(),
            supported: self.available.as_ref().map(|a| &a.supported),
            installers: &installers,
        };
        let errors = self.spec(cx).errors(&checks);
        let weak = cx.entity().downgrade();
        let mut s = section("Fields", cx);
        let types: Rc<Vec<SharedString>> = Rc::new(
            SIMPLE_TYPES
                .iter()
                .map(|t| SharedString::new_static(t))
                .chain(["array", "references", "enum"].map(SharedString::new_static))
                .collect(),
        );
        for (i, f) in self.fields.iter().enumerate() {
            let (w, types, cur) = (weak.clone(), types.clone(), f.ty.clone());
            let ty = Button::new(("gen-ty", i))
                .label(f.ty.clone())
                .outline()
                .small()
                .w(TYPE_WIDTH)
                .dropdown_menu(move |mut menu, _, _| {
                    for t in types.iter() {
                        let (w, t2) = (w.clone(), t.clone());
                        menu =
                            menu.item(PopupMenuItem::new(t.clone()).checked(*t == cur).on_click(
                                move |_, window, cx| {
                                    let t = t2.clone();
                                    w.update(cx, |this, cx| this.set_field_type(i, t, window, cx))
                                        .ok();
                                },
                            ));
                    }
                    menu
                });
            let needs_extra = matches!(f.ty.as_ref(), "array" | "references" | "enum");
            let unique = f.unique;
            let redact = f.redact;
            s = s.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S1)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(div().flex_1().min_w_0().child(Input::new(&f.name).small()))
                            .child(ty)
                            .child(
                                ui::icon_button(
                                    ("gen-rm", i),
                                    Lucide::Trash,
                                    "Remove the field",
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if i < this.fields.len() {
                                            this.fields.remove(i);
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                    .when(needs_extra, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::S2)
                                .child(hint(
                                    match f.ty.as_ref() {
                                        "array" => "of",
                                        "references" => "to",
                                        _ => "values",
                                    },
                                    cx,
                                ))
                                .child(div().flex_1().child(Input::new(&f.extra).small())),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S3)
                            .child(
                                Checkbox::new(("gen-uq", i))
                                    .label("unique")
                                    .small()
                                    .checked(unique)
                                    .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                        if let Some(f) = this.fields.get_mut(i) {
                                            f.unique = *v;
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Checkbox::new(("gen-rd", i))
                                    .label("redact")
                                    .small()
                                    .checked(redact)
                                    .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                        if let Some(f) = this.fields.get_mut(i) {
                                            f.redact = *v;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .children(
                        errors
                            .iter()
                            .find(|e| e.field == SpecField::Field(i))
                            .map(|e| error_text(e.message.clone(), cx)),
                    ),
            );
        }
        let arrays: SharedString = format!("Array items: {}", ARRAY_INNER.join(", ")).into();
        s.child(
            div()
                .flex()
                .items_center()
                .gap(space::S2)
                .child(
                    Button::new("gen-add-field")
                        .icon(IconName::Plus)
                        .label("Add Field")
                        .ghost()
                        .small()
                        .on_click(cx.listener(|this, _, window, cx| this.add_field(window, cx))),
                )
                .child(ui::spacer())
                .child(
                    div()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .truncate()
                        .child(arrays),
                ),
        )
        .into_any_element()
    }

    fn render_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let g = self.generator.clone();
        let sup = self.available.as_ref().map(|a| a.supported.clone());
        let has = |key: &str| sup.as_ref().is_none_or(|s| s.has(&g, key));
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
                        .small()
                        .checked(on)
                        .disabled(!enabled)
                        .on_click(move |v: &bool, _, cx| {
                            let v = *v;
                            w.update(cx, |this, cx| {
                                set(this, v);
                                cx.notify();
                            })
                            .ok();
                        }),
                )
                .child(ui::spacer())
                .child(
                    div()
                        .font_family(mono_font.clone())
                        .text_caption()
                        .text_color(p.text_muted)
                        .child(flag),
                )
        };
        let o = &self.options;
        let ctx_based = matches!(
            g,
            Generator::Live | Generator::Html | Generator::Json | Generator::Context
        );
        let mut s = section("Options", cx);
        let mut any = false;
        if g.has_schema() || matches!(g, Generator::Auth) {
            any = true;
            s = s.child(flag(
                "gen-binary-id",
                "Binary (UUID) primary keys",
                "--binary-id",
                o.binary_id,
                has("binary_id"),
                |t, v| t.options.binary_id = v,
            ));
        }
        if ctx_based || matches!(g, Generator::Auth) {
            s = s.child(flag(
                "gen-merge",
                "Add to an existing context",
                "--merge-with-existing-context",
                o.merge_context,
                has("merge_with_existing_context"),
                |t, v| t.options.merge_context = v,
            ));
        }
        if matches!(g, Generator::Live | Generator::Html | Generator::Json) {
            s = s.child(flag(
                "gen-no-context",
                "Skip the context",
                "--no-context",
                !o.context,
                has("context"),
                |t, v| t.options.context = !v,
            ));
        }
        if ctx_based {
            s = s.child(flag(
                "gen-no-schema",
                "Skip the schema",
                "--no-schema",
                !o.schema,
                has("schema"),
                |t, v| t.options.schema = !v,
            ));
        }
        if ctx_based || matches!(g, Generator::Schema) {
            s = s.child(flag(
                "gen-no-migration",
                "Skip the migration",
                "--no-migration",
                !o.migration,
                has("migration"),
                |t, v| t.options.migration = !v,
            ));
            // Scope (Phoenix 1.8).
            if has("scope") || has("no_scope") {
                let named = matches!(o.scope, Scope::Named(_));
                s = s.child(flag(
                    "gen-no-scope",
                    "No scope",
                    "--no-scope",
                    o.scope == Scope::None,
                    has("no_scope"),
                    |t, v| t.options.scope = if v { Scope::None } else { Scope::Default },
                ));
                s = s.child(flag(
                    "gen-scope",
                    "Another scope",
                    "--scope",
                    named,
                    has("scope"),
                    |t, v| {
                        t.options.scope = if v {
                            Scope::Named(String::new())
                        } else {
                            Scope::Default
                        }
                    },
                ));
                if named {
                    s = s.child(
                        div()
                            .pl(space::S6)
                            .child(Input::new(&self.scope_name).small()),
                    );
                }
            }
        }
        if g.has_schema() && has("web") && !matches!(g, Generator::Schema | Generator::Context) {
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(div().text_ui().child("Web namespace"))
                    .child(div().flex_1().child(Input::new(&self.web).small()))
                    .child(
                        div()
                            .font_family(mono_font.clone())
                            .text_caption()
                            .text_color(p.text_muted)
                            .child("--web"),
                    ),
            );
        }
        if matches!(g, Generator::Auth) {
            any = true;
            s = s.child(flag(
                "gen-auth-live",
                "LiveView pages (else controllers)",
                if o.auth_live { "--live" } else { "--no-live" },
                o.auth_live,
                has("live"),
                |t, v| t.options.auth_live = v,
            ));
            let cur = o.hashing;
            let w = weak.clone();
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(div().text_ui().child("Password hashing"))
                    .child(ui::spacer())
                    .child(
                        Button::new("gen-hash")
                            .label(cur.name())
                            .outline()
                            .small()
                            .disabled(!has("hashing_lib"))
                            .dropdown_menu(move |mut menu, _, _| {
                                for h in HashingLib::ALL {
                                    let w = w.clone();
                                    menu = menu.item(
                                        PopupMenuItem::new(h.name()).checked(h == cur).on_click(
                                            move |_, _, cx| {
                                                w.update(cx, |this, cx| {
                                                    this.options.hashing = h;
                                                    cx.notify();
                                                })
                                                .ok();
                                            },
                                        ),
                                    );
                                }
                                menu
                            }),
                    ),
            );
        }
        if !any && !ctx_based {
            return div().into_any_element();
        }
        s.into_any_element()
    }

    fn render_command(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let body = match self.command(cx) {
            Ok(c) => mono(c.display(), cx).text_color(p.text),
            Err(e) => mono(
                format!(
                    "mix {} …",
                    match &self.generator {
                        Generator::Task(_) => {
                            let t = self.task.read(cx).value().trim().to_owned();
                            if t.is_empty() { "<task>".to_owned() } else { t }
                        }
                        g => g.task().to_owned(),
                    }
                ),
                cx,
            )
            .text_color(p.text_muted)
            .when(e.len() > 1, |d| {
                d.child(hint(format!("{} things to fix above", e.len()), cx))
            }),
        };
        section("Command", cx)
            .child(
                div()
                    .p(space::S2)
                    .rounded(radius::MD)
                    .bg(p.inset)
                    .border_1()
                    .border_color(p.border)
                    .child(body),
            )
            .child(hint(
                "Runs in a scratch copy of the project. Nothing here changes until you apply.",
                cx,
            ))
            .into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let steps = match &self.phase {
            Phase::Ready(r) => r.preview.steps.len(),
            _ => 0,
        };
        let files = match &self.phase {
            Phase::Ready(r) => r.rows.len(),
            _ => 0,
        };
        let tab = |id: &'static str,
                   t: Tab,
                   label: &'static str,
                   count: usize,
                   cx: &mut Context<Self>| {
            let on = self.tab == t;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(space::S1)
                .px(space::S2)
                .h(size::TAB_STRIP)
                .border_b_2()
                .border_color(if on {
                    p.accent
                } else {
                    gpui_kit::transparent_black()
                })
                .text_ui()
                .text_color(if on { p.text } else { p.text_muted })
                .cursor_pointer()
                .hover(move |s| s.text_color(p.text))
                .child(label)
                .when(count > 0, |d| {
                    d.child(ui::badge(count.to_string(), None, cx))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = t;
                    cx.notify();
                }))
        };
        div()
            .flex_none()
            .flex()
            .items_end()
            .gap(space::S2)
            .px(space::S3)
            .border_b_1()
            .border_color(p.border)
            .child(tab("gen-tab-changes", Tab::Changes, "Changes", files, cx))
            .child(tab("gen-tab-steps", Tab::Steps, "Next Steps", steps, cx))
            .child(tab("gen-tab-output", Tab::Output, "Output", 0, cx))
            .into_any_element()
    }

    fn render_running(&self, r: &Running, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(space::S3)
            .p(space::S4)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .child(Spinner::new().small().color(p.text_muted))
                    .child(div().text_ui().font_weight(FontWeight::SEMIBOLD).child(
                        if r.cancelling {
                            "Cancelling"
                        } else {
                            stage_text(r.stage)
                        },
                    ))
                    .child(ui::badge(
                        format!("{} s", r.started.elapsed().as_secs()),
                        None,
                        cx,
                    )),
            )
            .child(mono(r.command.clone(), cx).text_color(p.text_muted));
        if let Some(q) = &r.prompt {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S2)
                    .p(space::S3)
                    .rounded(radius::MD)
                    .bg(p.info_tint)
                    .border_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(
                                Icon::new(Lucide::MessageCircleQuestionMark)
                                    .size(icon::SM)
                                    .text_color(p.info),
                            )
                            .child(
                                div()
                                    .text_ui()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("The generator asks"),
                            ),
                    )
                    .child(mono(q.clone(), cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::S2)
                            .child(
                                Button::new("gen-yes")
                                    .label("Yes")
                                    .primary()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_answer(Some("y"), window, cx)
                                    })),
                            )
                            .child(
                                Button::new("gen-no")
                                    .label("No")
                                    .outline()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_answer(Some("n"), window, cx)
                                    })),
                            )
                            .child(div().flex_1().child(Input::new(&self.answer).small()))
                            .child(
                                Button::new("gen-send")
                                    .label("Send")
                                    .ghost()
                                    .small()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_answer(None, window, cx)
                                    })),
                            ),
                    ),
            );
        }
        let skip = self.log.len().saturating_sub(SHOWN_LINES);
        col.when(!self.log.is_empty(), |d| d.child(self.log_box(skip, cx)))
            .into_any_element()
    }

    fn log_box(&self, skip: usize, cx: &App) -> Div {
        let p = *design::colors(cx);
        let mut log = div()
            .flex()
            .flex_col()
            .font_family(cx.theme().mono_font_family.clone())
            .text_small()
            .p(space::S2)
            .rounded(radius::MD)
            .bg(p.inset)
            .border_1()
            .border_color(p.border);
        for l in self.log.iter().skip(skip) {
            log = log.child(div().child(l.clone()));
        }
        log
    }

    fn render_changes(&self, r: &Ready, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let (new, edited, removed) = r.changes.counts();
        let mut parts = Vec::new();
        if new > 0 {
            parts.push(format!("{new} new"));
        }
        if edited > 0 {
            parts.push(format!("{edited} edited"));
        }
        if removed > 0 {
            parts.push(format!("{removed} removed"));
        }
        let t = r.preview.timings;
        let timing: SharedString = format!(
            "copy {} ms · run {:.1} s · read {} ms",
            t.setup.as_millis(),
            t.run.as_secs_f64(),
            t.capture.as_millis()
        )
        .into();
        let locked = r.applied.is_some() || r.working.is_some();
        let mut list = div().flex().flex_col();
        for (i, row) in r.rows.iter().enumerate() {
            let (ic, tone) = kind_icon(row.kind);
            let included = !r.exclude.contains(&row.rel);
            let conflict = r.conflicts.get(&row.rel);
            let rel = row.rel.clone();
            let rel2 = row.rel.clone();
            let (dir, name) = match row.rel.rsplit_once('/') {
                Some((d, n)) => (format!("{d}/"), n.to_owned()),
                None => (String::new(), row.rel.clone()),
            };
            list = list.child(
                div()
                    .id(("gen-file", i))
                    .h(size::ROW)
                    .flex()
                    .items_center()
                    .gap(space::S2)
                    .px(space::S2)
                    .rounded(radius::SM)
                    .hover(move |s| s.bg(p.hover))
                    .cursor_pointer()
                    .child(
                        Checkbox::new(("gen-inc", i))
                            .small()
                            .checked(included)
                            .disabled(locked)
                            .on_click(cx.listener(move |this, v: &bool, _, cx| {
                                this.toggle_file(&rel, *v, cx)
                            })),
                    )
                    .child(Icon::new(ic).size(icon::SM).text_color(tone.fg(cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(space::S1)
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex_none()
                                    .text_ui()
                                    .when(!included, |d| d.text_color(p.text_muted).line_through())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_small()
                                    .text_color(p.text_subtle)
                                    .child(dir),
                            ),
                    )
                    .children(conflict.map(|c| {
                        ui::badge(
                            match c {
                                ConflictReason::Unsaved => "unsaved",
                                ConflictReason::ChangedOnDisk
                                | ConflictReason::ChangedDuringPreview => "changed",
                                ConflictReason::Missing => "missing",
                                ConflictReason::Exists => "exists",
                            },
                            Some(Tone::Danger),
                            cx,
                        )
                    }))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap(space::S1)
                            .text_caption()
                            .when(row.binary, |d| d.text_color(p.text_muted).child("binary"))
                            .when(!row.binary && row.added > 0, |d| {
                                d.child(
                                    div().text_color(p.success).child(format!("+{}", row.added)),
                                )
                            })
                            .when(!row.binary && row.removed > 0, |d| {
                                d.child(
                                    div()
                                        .text_color(p.danger)
                                        .child(format!("−{}", row.removed)),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.reveal(&rel2, cx))),
            );
        }
        let mut col = div().size_full().flex().flex_col();
        // The summary line.
        col = col.child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(space::S2)
                .px(space::S3)
                .py(space::S2)
                .child(div().text_ui().font_weight(FontWeight::SEMIBOLD).child(
                    if parts.is_empty() {
                        "No changes".to_owned()
                    } else {
                        parts.join(" · ")
                    },
                ))
                .child(
                    mono(r.preview.command.display(), cx)
                        .text_color(p.text_muted)
                        .truncate()
                        .min_w_0(),
                )
                .child(ui::spacer())
                .child(
                    div()
                        .flex_none()
                        .text_caption()
                        .text_color(p.text_subtle)
                        .child(timing),
                ),
        );
        // Conflicts.
        if !r.conflicts.is_empty() && r.applied.is_none() {
            let unsaved = r.conflicts.values().any(|c| *c == ConflictReason::Unsaved);
            let first = r
                .conflicts
                .iter()
                .next()
                .map(|(rel, c)| format!("{rel}: {}", c.describe()));
            col = col.child(
                ui::banner(Tone::Danger, IconName::TriangleAlert, cx)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(format!(
                                "{} not as the preview found {}. Untick {}, or preview again.",
                                plural(r.conflicts.len(), "file is", "files are"),
                                if r.conflicts.len() == 1 { "it" } else { "them" },
                                if r.conflicts.len() == 1 { "it" } else { "them" },
                            ))
                            .children(first.map(|f| hint(f, cx))),
                    )
                    .when(unsaved, |d| {
                        d.child(
                            Button::new("gen-save-all")
                                .label("Save All")
                                .outline()
                                .small()
                                .on_click(
                                    cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::SaveAll)),
                                ),
                        )
                    }),
            );
        }
        if r.rows.is_empty() {
            return col
                .child(ui::empty_state(
                    Lucide::CircleCheck,
                    "The generator changed nothing",
                    "Its output is under Output.",
                    cx,
                ))
                .into_any_element();
        }
        col.child(
            div()
                .id("gen-files")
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
            div().flex_1().min_h_0().child(
                Diff::new(&r.diff)
                    .change_indicator(DiffChangeIndicator::Bars)
                    .sticky_header(true),
            ),
        )
        .into_any_element()
    }

    fn render_steps(&self, r: &Ready, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let steps: &[PostStep] = &r.preview.steps;
        if steps.is_empty() {
            return ui::empty_state(
                Lucide::CircleCheck,
                "Nothing more to do",
                "The generator printed no instructions.",
                cx,
            )
            .into_any_element();
        }
        let locked = r.applied.is_some() || r.working.is_some();
        let mut col = div().flex().flex_col().gap(space::S4).p(space::S4);
        for (i, s) in steps.iter().enumerate() {
            let mut actions = div().flex().flex_wrap().items_center().gap(space::S2);
            for (j, a) in s.actions.iter().enumerate() {
                let id = i * 16 + j;
                actions = match a.clone() {
                    StepAction::Routes { .. } if r.routes.is_none() => {
                        actions.child(hint("Add them by hand:", cx))
                    }
                    StepAction::Routes { rel, .. } => actions.child(
                        Checkbox::new(("gen-routes", id))
                            .label(format!("Add them to {rel} (in the diff)"))
                            .checked(r.routes_on)
                            .disabled(locked)
                            .on_click(cx.listener(|this, v: &bool, _, cx| this.set_routes(*v, cx))),
                    ),
                    StepAction::Open { rel, line } => {
                        let name = rel.rsplit('/').next().unwrap_or(&rel).to_owned();
                        actions.child(
                            Button::new(("gen-open", id))
                                .icon(Icon::new(Lucide::ExternalLink))
                                .label(format!("Open {name}"))
                                .outline()
                                .small()
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(GenerateEvent::Open {
                                        rel: rel.clone(),
                                        line,
                                    })
                                })),
                        )
                    }
                    StepAction::Copy(text) => actions.child(
                        Button::new(("gen-copy", id))
                            .icon(Icon::new(Lucide::Copy))
                            .label("Copy")
                            .ghost()
                            .small()
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                            }),
                    ),
                    StepAction::Run { args, safe: true } => {
                        let label = format!("Run mix {}", args.join(" "));
                        actions.child(
                            Button::new(("gen-run", id))
                                .icon(Icon::new(Lucide::Play))
                                .label(label)
                                .outline()
                                .small()
                                .disabled(
                                    r.applied.is_none()
                                        || r.applied.as_ref().is_some_and(|a| a.undone),
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(GenerateEvent::Run(args.clone()))
                                })),
                        )
                    }
                    StepAction::Run { args, safe: false } => {
                        let cmd = format!("mix {}", args.join(" "));
                        actions.child(
                            Button::new(("gen-copy-cmd", id))
                                .icon(Icon::new(Lucide::SquareTerminal))
                                .label(format!("Copy {cmd}"))
                                .ghost()
                                .small()
                                .tooltip("It changes a database or a service: run it yourself")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()))
                                }),
                        )
                    }
                };
            }
            col = col.child(
                div()
                    .flex()
                    .gap(space::S3)
                    .child(
                        div()
                            .flex_none()
                            .size(icon::LG)
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(radius::FULL)
                            .bg(p.chip)
                            .text_caption()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_muted)
                            .child((i + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(space::S2)
                            .when(!s.text.is_empty(), |d| {
                                d.child(div().text_ui().child(s.text.clone()))
                            })
                            .children(s.snippet.clone().map(|sn| {
                                div()
                                    .p(space::S2)
                                    .rounded(radius::MD)
                                    .bg(p.inset)
                                    .border_1()
                                    .border_color(p.border)
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_small()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .children(
                                        sn.lines()
                                            .map(|l| div().child(l.to_owned()))
                                            .collect::<Vec<_>>(),
                                    )
                            }))
                            .child(actions),
                    ),
            );
        }
        col.into_any_element()
    }

    fn render_right(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.phase {
            Phase::Idle => ui::empty_state(
                Lucide::WandSparkles,
                "Preview before anything is written",
                "Preview runs the generator in a scratch copy of the project and shows every file it would create or change, with what it says to do next. Apply writes exactly that, as one undoable step.",
                cx,
            )
            .into_any_element(),
            Phase::Running(r) => div()
                .id("gen-running")
                .size_full()
                .overflow_y_scroll()
                .child(self.render_running(r, cx))
                .into_any_element(),
            Phase::Failed { title, message } => {
                let p = *design::colors(cx);
                div()
                    .id("gen-failed")
                    .size_full()
                    .overflow_y_scroll()
                    .p(space::S4)
                    .flex()
                    .flex_col()
                    .gap(space::S3)
                    .child(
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
                                    .child(Icon::new(IconName::CircleX).size(icon::SM).text_color(p.danger))
                                    .child(div().text_ui().font_weight(FontWeight::SEMIBOLD).child(title.clone())),
                            )
                            .child(error_text(message.clone(), cx))
                            .child(hint("Nothing in the project was changed.", cx)),
                    )
                    .when(!self.log.is_empty(), |d| d.child(self.log_box(0, cx)))
                    .into_any_element()
            }
            Phase::Ready(r) => {
                let body = match self.tab {
                    Tab::Changes => self.render_changes(r, cx),
                    Tab::Steps => div()
                        .id("gen-steps")
                        .size_full()
                        .overflow_y_scroll()
                        .child(self.render_steps(r, cx))
                        .into_any_element(),
                    Tab::Output => div()
                        .id("gen-output")
                        .size_full()
                        .overflow_y_scroll()
                        .p(space::S4)
                        .child(self.log_box(0, cx))
                        .into_any_element(),
                };
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.render_tabs(cx))
                    .children(r.applied.as_ref().map(|a| {
                        ui::banner(
                            if a.undone {
                                Tone::Warning
                            } else {
                                Tone::Success
                            },
                            if a.undone {
                                Lucide::Undo2
                            } else {
                                Lucide::CircleCheck
                            },
                            cx,
                        )
                        .child(div().flex_1().min_w_0().child(a.summary.clone()))
                    }))
                    .child(div().flex_1().min_h_0().child(body))
                    .into_any_element()
            }
        }
    }

    /// Cancel then the primary action, the primary last, in a footer that never scrolls
    /// (ADR 0453). Left of them: what stops it, or what it will do.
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
        let close = Button::new("gen-close")
            .label("Close")
            .outline()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Close)));
        match &self.phase {
            Phase::Running(r) => ui::footer(cx)
                .child(note(
                    "Cancel stops the generator. Nothing in the project changes while it runs."
                        .into(),
                ))
                .child(
                    Button::new("gen-cancel")
                        .label(if r.cancelling {
                            "Cancelling…"
                        } else {
                            "Cancel"
                        })
                        .outline()
                        .disabled(r.cancelling)
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_run(cx))),
                )
                .into_any_element(),
            Phase::Ready(r) if r.applied.is_some() => {
                let a = r.applied.as_ref().map(|a| a.undone).unwrap_or_default();
                let busy = r.working.clone();
                ui::footer(cx)
                    .when_some(busy.clone(), |d, b| {
                        d.child(Spinner::new().small().color(p.text_muted))
                            .child(note(b))
                    })
                    .when(busy.is_none(), |d| {
                        d.child(note(if a {
                            "Undone: the project is as it was. Redo writes the preview again."
                                .into()
                        } else {
                            "Undo puts every file back and deletes the new ones, in one step."
                                .into()
                        }))
                    })
                    .child(if a {
                        Button::new("gen-redo")
                            .icon(Icon::new(Lucide::Redo2))
                            .label("Redo")
                            .outline()
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Redo)))
                    } else {
                        Button::new("gen-undo")
                            .icon(Icon::new(Lucide::Undo2))
                            .label("Undo")
                            .outline()
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Undo)))
                    })
                    .child(
                        Button::new("gen-new")
                            .label("New Preview")
                            .outline()
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.phase = Phase::Idle;
                                this.log.clear();
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("gen-done")
                            .label("Done")
                            .primary()
                            .disabled(busy.is_some())
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Close))),
                    )
                    .into_any_element()
            }
            Phase::Ready(r) => {
                let n = r
                    .rows
                    .iter()
                    .filter(|f| !r.exclude.contains(&f.rel))
                    .count();
                let blocked = r.conflicts.keys().any(|rel| !r.exclude.contains(rel));
                let status: SharedString = if let Some(w) = &r.working {
                    w.clone()
                } else if !self.trusted {
                    "Trust this folder to apply".into()
                } else if blocked {
                    "Untick the files in conflict, or preview again".into()
                } else if n == 0 {
                    "No files ticked".into()
                } else if n < r.rows.len() {
                    format!("{n} of {} files; the rest stay as they are", r.rows.len()).into()
                } else {
                    "Writes exactly what the diff shows; one Undo puts it all back".into()
                };
                ui::footer(cx)
                    .when(r.working.is_some(), |d| {
                        d.child(Spinner::new().small().color(p.text_muted))
                    })
                    .child(note(status))
                    .child(close)
                    .child(
                        Button::new("gen-again")
                            .label("Preview Again")
                            .outline()
                            .disabled(r.working.is_some())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.phase = Phase::Idle;
                                this.preview(cx);
                            })),
                    )
                    .child(
                        Button::new("gen-apply")
                            .label(format!("Apply {}", plural(n, "File", "Files")))
                            .primary()
                            .disabled(r.working.is_some() || blocked || n == 0 || !self.trusted)
                            .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    )
                    .into_any_element()
            }
            Phase::Idle | Phase::Failed { .. } => {
                let blocker = self.blocker(cx);
                let status: AnyElement = match blocker.clone() {
                    Some(b) => note(b).into_any_element(),
                    None if !self.trusted => {
                        note("Generators run project code: trust this folder first".into())
                            .into_any_element()
                    }
                    None => div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(space::S1)
                        .text_small()
                        .text_color(p.text_muted)
                        .child(ui::kbd(enter_key(), cx))
                        .child("in a field previews")
                        .into_any_element(),
                };
                let primary = if self.trusted {
                    Button::new("gen-preview")
                        .label("Preview")
                        .primary()
                        .disabled(blocker.is_some())
                        .on_click(cx.listener(|this, _, _, cx| this.preview(cx)))
                } else {
                    Button::new("gen-preview")
                        .label("Trust Folder…")
                        .primary()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Trust)))
                };
                ui::footer(cx)
                    .child(status)
                    .child(close)
                    .child(primary)
                    .into_any_element()
            }
        }
    }
}

impl Render for GenerateView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(at) = self.opened_at.take() {
            window.on_next_frame(move |_, _| {
                log::info!(
                    "generators.open: {:.2} ms to the first frame",
                    at.elapsed().as_secs_f64() * 1000.0
                );
            });
        }
        let p = *design::colors(cx);
        let sub: SharedString = match &self.available {
            None => "Reading the project…".into(),
            Some(a) => {
                let mut parts = Vec::new();
                if let Some(v) = &a.phoenix {
                    parts.push(format!("Phoenix {v}"));
                }
                if !a.igniter.is_empty() {
                    parts.push("Igniter".to_owned());
                }
                if !a.installers.is_empty() {
                    parts.push(plural(a.installers.len(), "installer", "installers"));
                }
                if parts.is_empty() {
                    "No generators in deps/ yet".into()
                } else {
                    parts.join(" · ").into()
                }
            }
        };
        let header = ui::panel_header(cx)
            .text_ui()
            .text_color(p.text)
            .child(Icon::new(Lucide::WandSparkles).size(icon::SM))
            .child(div().text_title().child("Generate"))
            .child(div().text_small().text_color(p.text_muted).child(sub))
            .child(ui::spacer())
            .child(
                ui::icon_button("gen-x", IconName::Close, "Close (Escape)", cx)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(GenerateEvent::Close))),
            );
        let g = self.generator.clone();
        let busy = self.is_busy();
        let left = div()
            .id("gen-left")
            .w(FORM_WIDTH)
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(space::S4)
            .flex()
            .flex_col()
            .gap(space::S6)
            .border_r_1()
            .border_color(p.border)
            .when(busy, |d| d.opacity(design::opacity::DISABLED))
            .child(self.render_generators(cx))
            .children(self.missing(&g).map(|m| error_text(m, cx)))
            .when(
                g.has_schema() || matches!(g, Generator::Migration | Generator::Task(_)),
                |d| d.child(self.render_names(cx)),
            )
            .when(g.has_fields(), |d| d.child(self.render_fields(cx)))
            .child(self.render_options(cx))
            .child(self.render_command(cx));
        let right = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.editor)
            .child(self.render_right(cx));
        div()
            .id("generate")
            .key_context("Generate")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && !this.is_busy() {
                    cx.emit(GenerateEvent::Close);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .text_ui()
            .text_color(p.text)
            .child(header)
            .child(div().flex_1().min_h_0().flex().child(left).child(right))
            .child(self.render_footer(cx))
    }
}

/// The context a Files entry suggests: `lib/shop/catalog/` or `lib/shop/catalog.ex` →
/// `Catalog` (nothing for the web folder or outside `lib/<app>/`).
pub fn context_hint(rel: &str, app: &str) -> Option<String> {
    let rest = rel
        .strip_prefix("lib/")?
        .strip_prefix(app)?
        .strip_prefix('/')?;
    let first = rest.split('/').next()?;
    let stem = first.strip_suffix(".ex").unwrap_or(first);
    if stem.is_empty() || stem == "application" || stem == "repo" || stem.ends_with("_web") {
        return None;
    }
    Some(ide_mix::new_project::names::camelize(stem))
}

#[cfg(test)]
mod tests {
    use super::{ChangeKind, ChangeSet, build, context_hint};

    #[test]
    fn the_files_menu_suggests_a_context() {
        assert_eq!(
            context_hint("lib/shop/catalog", "shop").as_deref(),
            Some("Catalog")
        );
        assert_eq!(
            context_hint("lib/shop/catalog/item.ex", "shop").as_deref(),
            Some("Catalog")
        );
        assert_eq!(
            context_hint("lib/shop/user_accounts.ex", "shop").as_deref(),
            Some("UserAccounts")
        );
        assert_eq!(context_hint("lib/shop_web/router.ex", "shop"), None);
        assert_eq!(context_hint("lib/shop/repo.ex", "shop"), None);
        assert_eq!(context_hint("test/shop/catalog_test.exs", "shop"), None);
        assert_eq!(context_hint("lib/shop", "shop"), None);
    }

    #[test]
    fn a_change_set_becomes_rows_and_diff_files() {
        use ide_mix::generators::FileChange;
        let set = ChangeSet {
            root: "/p".into(),
            files: vec![
                FileChange {
                    rel: "lib/a.ex".into(),
                    kind: ChangeKind::Created,
                    before: None,
                    after: Some(b"one\ntwo\n".to_vec().into()),
                    executable: false,
                },
                FileChange {
                    rel: "lib/b.ex".into(),
                    kind: ChangeKind::Modified,
                    before: Some(b"x\ny\n".to_vec().into()),
                    after: Some(b"x\nz\n".to_vec().into()),
                    executable: false,
                },
            ],
            stale: Vec::new(),
            skipped: Vec::new(),
        };
        let b = build(&set);
        assert_eq!(b.files.len(), 2);
        assert_eq!((b.rows[0].added, b.rows[0].removed), (2, 0));
        assert_eq!((b.rows[1].added, b.rows[1].removed), (1, 1));
        assert_eq!(b.rows[0].diff_path.as_deref(), Some("lib/a.ex"));
        assert_eq!(b.rows[1].diff_path.as_deref(), Some("lib/b.ex"));
    }
}
