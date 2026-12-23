//! Problems (spec LS-03): one list of what Expert, Credo and Dialyzer report (C-04, C-22).
//! [`Store`] keeps the current set per file and producer; [`ProblemsPanel`] lists them file
//! by file with severity, position and freshness, filters them by producer and by Credo's
//! category and priority, runs and cancels Credo and Dialyzer, and shows the selected
//! problem's details: the whole message, the check's own documentation and its fixes.
//!
//! Freshness: Expert's sets carry no document version, so a set is "current" until the
//! document is edited, then "edited since": diagnostics an edit touched are dropped at once
//! and the rest follow the text (ADR 0242). A new set from a producer replaces that
//! producer's set of the file; the others stay (ADR 0837).

use crate::design::TypeScale as _;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_lsp::{Severity, TextPos};
use ide_mix::lint::credo::{Category, Priority};
use ide_mix::lint::{Issue, IssueKind, Tool, dialyzer};

use crate::design::{self, icon, radius, size, space, ui};

/// The column of the severity word.
const SEVERITY_W: Pixels = px(52.);
/// The details pane's width.
const DETAIL_W: Pixels = px(400.);
/// The widest a tool's status text gets in the toolbar.
const STATUS_MAX_W: Rems = rems(26.);
/// A line of Dialyzer's message (empty lines keep their height).
const MESSAGE_LINE_H: Rems = rems(1.);

/// Who reported a problem.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Producer {
    /// Expert (the compiler, through the language server).
    Expert,
    /// Credo.
    Credo,
    /// Dialyzer (Dialyxir).
    Dialyzer,
    /// Phoenix's component-call checks on HEEx, from the index (C-23).
    Phoenix,
}

impl Producer {
    /// Every producer, in the toolbar's order.
    pub const ALL: [Producer; 4] = [
        Producer::Expert,
        Producer::Credo,
        Producer::Dialyzer,
        Producer::Phoenix,
    ];

    /// The name shown.
    pub fn label(self) -> &'static str {
        match self {
            Producer::Expert => "Expert",
            Producer::Credo => "Credo",
            Producer::Dialyzer => "Dialyzer",
            Producer::Phoenix => "Phoenix",
        }
    }

    /// The lint tool's producer.
    pub fn of(tool: Tool) -> Producer {
        match tool {
            Tool::Credo => Producer::Credo,
            Tool::Dialyzer => Producer::Dialyzer,
        }
    }
}

/// One problem as the list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// Severity.
    pub severity: Severity,
    /// The message (all lines).
    pub message: SharedString,
    /// Who reported it (`Elixir`, `Credo`, …).
    pub source: Option<SharedString>,
    /// Start (line, UTF-8 byte column).
    pub start: TextPos,
    /// Credo's and Dialyzer's issue: the check, its classification and fixes (`None` for
    /// Expert's diagnostics). O-02 can attach its fixes to [`Issue::fixes`].
    pub lint: Option<Arc<Issue>>,
}

/// The problems of one file from one producer.
#[derive(Clone, Debug)]
pub struct FileProblems {
    /// The file.
    pub path: PathBuf,
    /// Shown as.
    pub display: SharedString,
    /// Who reported them.
    pub producer: Producer,
    /// Sorted by position.
    pub items: Vec<Problem>,
    /// When the set arrived.
    pub received: Instant,
    /// The document was edited after the set arrived.
    pub edited: bool,
}

/// Every file's current sets, sorted by path, then producer.
#[derive(Default)]
pub struct Store {
    files: Vec<FileProblems>,
    revision: u64,
}

/// Error / warning / other counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Errors.
    pub errors: usize,
    /// Warnings.
    pub warnings: usize,
    /// Information and hints.
    pub other: usize,
}

impl Counts {
    fn add(&mut self, s: Severity) {
        match s {
            Severity::Error => self.errors += 1,
            Severity::Warning => self.warnings += 1,
            _ => self.other += 1,
        }
    }

    /// All of them.
    pub fn total(&self) -> usize {
        self.errors + self.warnings + self.other
    }
}

impl Store {
    fn find(&self, path: &Path, producer: Producer) -> Result<usize, usize> {
        self.files
            .binary_search_by(|x| (x.path.as_path(), x.producer).cmp(&(path, producer)))
    }

    /// Replaces the set of (`f.path`, `f.producer`); an empty one removes it.
    pub fn set(&mut self, mut f: FileProblems) {
        f.items.sort_by_key(|p| (p.start, p.severity));
        match (self.find(&f.path, f.producer), f.items.is_empty()) {
            (Ok(i), true) => {
                self.files.remove(i);
            }
            (Ok(i), false) => self.files[i] = f,
            (Err(_), true) => return,
            (Err(i), false) => self.files.insert(i, f),
        }
        self.revision += 1;
    }

    /// The set of `path` from `producer`, if any.
    pub fn get_mut(&mut self, path: &Path, producer: Producer) -> Option<&mut FileProblems> {
        let i = self.find(path, producer).ok()?;
        self.revision += 1;
        Some(&mut self.files[i])
    }

    /// Drops every set from `producer` (Expert's session ended; a project run replaces all
    /// of a tool's sets).
    pub fn clear_producer(&mut self, producer: Producer) {
        let n = self.files.len();
        self.files.retain(|f| f.producer != producer);
        if self.files.len() != n {
            self.revision += 1;
        }
    }

    /// The files `producer` has problems in.
    pub fn paths_of(&self, producer: Producer) -> Vec<PathBuf> {
        self.files
            .iter()
            .filter(|f| f.producer == producer)
            .map(|f| f.path.clone())
            .collect()
    }

    /// Changes whenever the store does.
    #[cfg(test)]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// All sets.
    pub fn files(&self) -> &[FileProblems] {
        &self.files
    }

    /// Totals.
    pub fn counts(&self) -> Counts {
        let mut c = Counts::default();
        for p in self.files.iter().flat_map(|f| &f.items) {
            c.add(p.severity);
        }
        c
    }
}

/// Events for the workspace.
pub enum ProblemsEvent {
    /// Open this file at this position.
    Open(PathBuf, TextPos),
    /// Apply the first fix of the problem at this position (it is opened first).
    Fix(PathBuf, TextPos),
    /// Run the tool on the whole project.
    Run(Tool),
    /// Cancel the tool's run.
    Cancel(Tool),
    /// Rebuild the dependency the tool's last run could not compile, then run it again
    /// (ADR 1001).
    Rebuild(Tool),
    /// Go to Suspect for the problem at this position (O-02): its message.
    Suspect(PathBuf, TextPos, SharedString),
}

/// What the workspace tells the toolbar about one tool.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolState {
    /// The project depends on it.
    pub available: bool,
    /// Running: what it is doing ("Checking 1 file…", "Building PLT 2 of 3 · Elixir").
    pub running: Option<SharedString>,
    /// The last run's result or failure ("No issues · 3 s", "Credo failed: …").
    pub last: Option<SharedString>,
    /// The last run failed.
    pub failed: bool,
    /// Why it cannot run (untrusted, no toolchain).
    pub blocked: Option<SharedString>,
    /// The last run failed on this dependency: (name, what happened, in plain words), for
    /// the Rebuild button (ADR 1001).
    pub rebuild: Option<(SharedString, SharedString)>,
}

/// The checks' own documentation, by module (`Credo.Check.Warning.IoInspect`,
/// `Dialyxir.Warnings.InvalidContract`): sanitized Markdown and the HexDocs page.
#[derive(Default)]
pub struct LintDocs {
    /// Markdown of the explanation, by module.
    pub markdown: HashMap<String, SharedString>,
    /// The HexDocs page, by module.
    pub links: HashMap<String, String>,
    /// The docs were read (an absent module has none).
    pub loaded: bool,
}

/// Which problems the list shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Filter {
    hidden: BTreeSet<Producer>,
    /// Credo categories shown (empty: all).
    categories: BTreeSet<Category>,
    /// Credo priorities shown (empty: all).
    priorities: BTreeSet<Priority>,
}

impl Filter {
    fn shows(&self, producer: Producer, p: &Problem) -> bool {
        if self.hidden.contains(&producer) {
            return false;
        }
        match p.lint.as_deref().map(|i| &i.kind) {
            Some(IssueKind::Credo {
                category, priority, ..
            }) => {
                (self.categories.is_empty() || self.categories.contains(category))
                    && (self.priorities.is_empty()
                        || self.priorities.contains(&Priority::of(*priority)))
            }
            _ => true,
        }
    }

    fn credo_narrowed(&self) -> bool {
        !self.categories.is_empty() || !self.priorities.is_empty()
    }
}

/// One row of the list: a file header or a problem.
#[derive(Clone)]
enum Row {
    File {
        display: SharedString,
        count: usize,
        freshness: SharedString,
    },
    Item {
        path: PathBuf,
        producer: Producer,
        problem: Problem,
    },
}

/// Identifies the selected problem across rebuilds.
#[derive(Clone, Debug, PartialEq)]
struct Key {
    path: PathBuf,
    producer: Producer,
    start: TextPos,
    message: SharedString,
}

/// The PROBLEMS panel.
pub struct ProblemsPanel {
    files: Vec<FileProblems>,
    rows: Rc<[Row]>,
    counts: Counts,
    /// Shown per producer, after the producer filter (for the toolbar's chips).
    by_producer: [usize; 4],
    credo_counts: (HashMap<Category, usize>, HashMap<Priority, usize>),
    filter: Filter,
    selected: Option<Key>,
    focus: FocusHandle,
    /// Expert is not running: why (shown when the list is empty).
    unavailable: Option<SharedString>,
    credo: ToolState,
    dialyzer: ToolState,
    docs: Rc<LintDocs>,
    /// The Apply Suggested Fix keys, as this OS writes them.
    fix_keys: SharedString,
    /// N-01's explanation of the selected Expert diagnostic, by its message (made when it
    /// is first shown, not on the diagnostics path; O-02 fills N-01's open item).
    explained:
        std::cell::RefCell<Option<(SharedString, Option<crate::learn_ui::explain::FailureNote>)>>,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

impl Focusable for ProblemsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ProblemsPanel {
    /// Empty.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            files: Vec::new(),
            rows: Rc::from(Vec::new()),
            counts: Counts::default(),
            by_producer: [0; 4],
            credo_counts: Default::default(),
            filter: Filter::default(),
            selected: None,
            focus: cx.focus_handle(),
            unavailable: None,
            credo: ToolState::default(),
            dialyzer: ToolState::default(),
            docs: Rc::new(LintDocs::default()),
            fix_keys: SharedString::default(),
            explained: Default::default(),
        }
    }

    /// Rebuilds the rows from `store` (the caller notifies).
    pub fn set(&mut self, store: &Store) {
        self.files = store.files().to_vec();
        self.counts = store.counts();
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let mut rows = Vec::new();
        let mut by_producer = [0usize; 4];
        let (mut cats, mut prios) = (HashMap::new(), HashMap::new());
        let mut i = 0;
        while i < self.files.len() {
            let path = self.files[i].path.clone();
            let mut j = i;
            while j < self.files.len() && self.files[j].path == path {
                j += 1;
            }
            let sets = &self.files[i..j];
            let mut items: Vec<(Producer, &Problem)> = Vec::new();
            for f in sets {
                for p in &f.items {
                    if !self.filter.hidden.contains(&f.producer) {
                        by_producer[f.producer as usize] += 1;
                    }
                    if let Some(IssueKind::Credo {
                        category, priority, ..
                    }) = p.lint.as_deref().map(|i| &i.kind)
                    {
                        *cats.entry(*category).or_insert(0) += 1;
                        *prios.entry(Priority::of(*priority)).or_insert(0) += 1;
                    }
                    if self.filter.shows(f.producer, p) {
                        items.push((f.producer, p));
                    }
                }
            }
            if !items.is_empty() {
                items.sort_by_key(|(_, p)| (p.start, p.severity));
                rows.push(Row::File {
                    display: sets[0].display.clone(),
                    count: items.len(),
                    freshness: freshness(sets),
                });
                rows.extend(items.into_iter().map(|(producer, p)| Row::Item {
                    path: path.clone(),
                    producer,
                    problem: p.clone(),
                }));
            }
            i = j;
        }
        self.rows = Rc::from(rows);
        self.by_producer = by_producer;
        self.credo_counts = (cats, prios);
        if let Some(k) = &self.selected
            && self.find_selected(k).is_none()
        {
            self.selected = None;
        }
    }

    fn find_selected(&self, k: &Key) -> Option<(PathBuf, Producer, Problem)> {
        self.rows.iter().find_map(|r| match r {
            Row::Item {
                path,
                producer,
                problem,
            } if *path == k.path
                && *producer == k.producer
                && problem.start == k.start
                && problem.message == k.message =>
            {
                Some((path.clone(), *producer, problem.clone()))
            }
            _ => None,
        })
    }

    /// Why nothing can be listed (Expert off), or `None`.
    pub fn set_unavailable(&mut self, why: Option<SharedString>, cx: &mut Context<Self>) {
        if self.unavailable != why {
            self.unavailable = why;
            cx.notify();
        }
    }

    /// The toolbar's state of Credo and Dialyzer.
    pub fn set_tools(&mut self, credo: ToolState, dialyzer: ToolState, cx: &mut Context<Self>) {
        if self.credo != credo || self.dialyzer != dialyzer {
            self.credo = credo;
            self.dialyzer = dialyzer;
            cx.notify();
        }
    }

    /// The checks' documentation, once read.
    pub fn set_docs(&mut self, docs: Rc<LintDocs>, cx: &mut Context<Self>) {
        self.docs = docs;
        cx.notify();
    }

    /// The rows as the list shows them, for the journey probe (ADR 0950): each problem's
    /// producer, file, 1-based line, severity, message and check (at most the first 64), the
    /// shown count per producer, and Credo's and Dialyzer's toolbar state.
    pub fn journey_json(&self) -> serde_json::Value {
        let items: Vec<serde_json::Value> = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Item {
                    path,
                    producer,
                    problem,
                } => Some(serde_json::json!({
                    "producer": producer.label(),
                    "path": path,
                    "line": problem.start.line + 1,
                    "severity": severity_word(problem.severity),
                    "message": problem.message.as_ref(),
                    "check": problem.lint.as_deref().map(|i| match &i.kind {
                        IssueKind::Credo { check, .. } => check.clone(),
                        IssueKind::Dialyzer { warning } => warning.clone(),
                    }),
                })),
                Row::File { .. } => None,
            })
            .take(64)
            .collect();
        let tool = |t: &ToolState| {
            serde_json::json!({
                "available": t.available,
                "running": t.running.as_ref().map(|s| s.as_ref()),
                "last": t.last.as_ref().map(|s| s.as_ref()),
                "failed": t.failed,
                "blocked": t.blocked.as_ref().map(|s| s.as_ref()),
                "rebuild": t.rebuild.as_ref().map(|(d, _)| d.as_ref()),
            })
        };
        let by: serde_json::Map<String, serde_json::Value> = Producer::ALL
            .iter()
            .map(|p| (p.label().to_owned(), self.by_producer[*p as usize].into()))
            .collect();
        serde_json::json!({
            "items": items,
            "by_producer": by,
            "credo": tool(&self.credo),
            "dialyzer": tool(&self.dialyzer),
        })
    }

    /// Totals for the status bar and the tab title.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    fn toggle_producer(&mut self, p: Producer, cx: &mut Context<Self>) {
        if !self.filter.hidden.remove(&p) {
            self.filter.hidden.insert(p);
        }
        self.rebuild();
        cx.notify();
    }

    fn toggle_category(&mut self, c: Category, cx: &mut Context<Self>) {
        if !self.filter.categories.remove(&c) {
            self.filter.categories.insert(c);
        }
        self.rebuild();
        cx.notify();
    }

    fn toggle_priority(&mut self, p: Priority, cx: &mut Context<Self>) {
        if !self.filter.priorities.remove(&p) {
            self.filter.priorities.insert(p);
        }
        self.rebuild();
        cx.notify();
    }

    fn clear_credo_filter(&mut self, cx: &mut Context<Self>) {
        self.filter.categories.clear();
        self.filter.priorities.clear();
        self.rebuild();
        cx.notify();
    }

    fn select(&mut self, path: PathBuf, producer: Producer, problem: &Problem) {
        self.selected = Some(Key {
            path,
            producer,
            start: problem.start,
            message: problem.message.clone(),
        });
    }
}

/// The file header's freshness: Expert's (current / edited since), else the newest lint
/// set's age.
fn freshness(sets: &[FileProblems]) -> SharedString {
    if let Some(f) = sets.iter().find(|f| f.producer == Producer::Expert) {
        let age = f.received.elapsed().as_secs();
        return if f.edited {
            "edited since Expert checked it".into()
        } else if age < 60 {
            "current".into()
        } else {
            format!("current, from {} min ago", age / 60).into()
        };
    }
    let newest = sets.iter().max_by_key(|f| f.received);
    match newest {
        Some(f) if f.edited => format!("edited since {} checked it", f.producer.label()).into(),
        Some(f) => {
            let age = f.received.elapsed().as_secs();
            if age < 60 {
                format!("checked by {}", f.producer.label()).into()
            } else {
                format!("checked by {} {} min ago", f.producer.label(), age / 60).into()
            }
        }
        None => SharedString::default(),
    }
}

fn severity_icon(s: Severity, cx: &App) -> Icon {
    let t = cx.theme();
    match s {
        Severity::Error => Icon::new(IconName::CircleX).text_color(t.danger),
        Severity::Warning => Icon::new(IconName::TriangleAlert).text_color(t.warning),
        Severity::Information => Icon::new(IconName::Info).text_color(t.info),
        Severity::Hint => Icon::new(IconName::Info).text_color(t.muted_foreground),
    }
    .xsmall()
}

/// The severity's word (text label next to the icon: UX-03).
pub fn severity_word(s: Severity) -> &'static str {
    match s {
        Severity::Error => "error",
        Severity::Warning => "warning",
        Severity::Information => "info",
        Severity::Hint => "hint",
    }
}

/// The check's short name (`IoInspect`) or Dialyzer's warning name.
fn short_code(i: &Issue) -> &str {
    let c = i.kind.code();
    c.rsplit('.').next().unwrap_or(c)
}

impl Render for ProblemsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.fix_keys.is_empty() {
            self.fix_keys = crate::whats_new::keys_for(&crate::actions::ApplySuggestedFix, cx)
                .first()
                .cloned()
                .unwrap_or_default();
        }
        let p = *design::colors(cx);
        let toolbar = self.render_toolbar(cx);
        let dialyzer_shown = !self.filter.hidden.contains(&Producer::Dialyzer)
            && self.by_producer[Producer::Dialyzer as usize] > 0;
        let rows = self.rows.clone();
        let list = if rows.is_empty() {
            // Centred, saying what fills the list and how (ADR 1043).
            let credo = self.credo.available;
            use gpui_kit::assets::IconName as Lucide;
            let (icon, title, body): (Lucide, &str, SharedString) = if self.counts.total() > 0 {
                (
                    Lucide::Funnel,
                    "Every Problem Is Hidden",
                    "The toolbar's filters hide them all. Turn a filter off to see them.".into(),
                )
            } else if let Some(why) = self.unavailable.clone() {
                (Lucide::TriangleAlert, "Problems Are Not Available", why)
            } else if credo {
                (
                    Lucide::CircleCheck,
                    "No Problems",
                    "Expert checks each file as you edit. Run Credo for style and design \
                     issues."
                        .into(),
                )
            } else {
                (
                    Lucide::CircleCheck,
                    "No Problems",
                    "Expert checks each file as you edit; its errors and warnings show here."
                        .into(),
                )
            };
            let action =
                (credo && self.counts.total() == 0 && self.unavailable.is_none()).then(|| {
                    Button::new("problems-empty-credo")
                        .label("Run Credo")
                        .small()
                        .on_click(|_, window, cx| {
                            window.dispatch_action(Box::new(crate::actions::RunCredo), cx)
                        })
                        .into_any_element()
                });
            div()
                .flex_1()
                .min_w_0()
                .child(ui::dock_empty_state(icon, title, body, action, cx))
                .into_any_element()
        } else {
            let n = rows.len();
            let selected = self.selected.clone();
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    uniform_list(
                        "problems-list",
                        n,
                        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|ix| render_row(ix, &rows[ix], selected.as_ref(), cx))
                                .collect::<Vec<_>>()
                        }),
                    )
                    .size_full(),
                )
                .into_any_element()
        };
        let detail = self
            .selected
            .clone()
            .and_then(|k| self.find_selected(&k))
            .map(|(path, producer, problem)| self.render_detail(path, producer, problem, cx));
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(p.border)
            .child(toolbar)
            .when(dialyzer_shown, |d| {
                d.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(space::S1_5)
                        .px(space::S3)
                        .py(space::S1)
                        .bg(design::Palette::over(p.info_tint, p.panel))
                        .border_b_1()
                        .border_color(p.border)
                        .text_small()
                        .text_color(p.text_muted)
                        .child(
                            Icon::new(IconName::Info)
                                .size(icon::SM)
                                .flex_none()
                                .text_color(p.info),
                        )
                        .child(div().min_w_0().truncate().child(dialyzer::NOTE)),
                )
            })
            .child(div().flex_1().min_h_0().flex().child(list).children(detail))
    }
}

impl ProblemsPanel {
    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let mut bar = div()
            .flex_none()
            .h(size::TAB_STRIP)
            .flex()
            .items_center()
            .gap(space::S1)
            .px(space::S2)
            .border_b_1()
            .border_color(p.border)
            .text_small();
        for producer in Producer::ALL {
            let tool_available = match producer {
                Producer::Expert => true,
                Producer::Credo => self.credo.available,
                Producer::Dialyzer => self.dialyzer.available,
                Producer::Phoenix => false,
            };
            let n = self.by_producer[producer as usize];
            if !tool_available && n == 0 {
                continue;
            }
            let on = !self.filter.hidden.contains(&producer);
            bar = bar.child(
                Button::new(("problems-src", producer as usize))
                    .label(format!("{} {}", producer.label(), n))
                    .ghost()
                    .xsmall()
                    .selected(on)
                    .toggled(on)
                    .tooltip(if on {
                        format!("Hide {}'s problems", producer.label())
                    } else {
                        format!("Show {}'s problems", producer.label())
                    })
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.toggle_producer(producer, cx)),
                    ),
            );
        }
        let (cats, prios) = &self.credo_counts;
        if !cats.is_empty() || self.filter.credo_narrowed() {
            let narrowed = self.filter.credo_narrowed();
            let label: SharedString = if narrowed {
                let n = self.filter.categories.len() + self.filter.priorities.len();
                format!("Credo Filter ({n})").into()
            } else {
                "Credo Filter".into()
            };
            let (cats, prios) = (cats.clone(), prios.clone());
            let filter = self.filter.clone();
            let weak = cx.entity().downgrade();
            bar = bar
                .child(
                    div()
                        .w(size::INDICATOR)
                        .h(size::ICON_BUTTON_SM)
                        .bg(p.border),
                )
                .child(
                    Button::new("problems-credo-filter")
                        .label(label)
                        .icon(Icon::new(gpui_kit::assets::IconName::Funnel))
                        .ghost()
                        .xsmall()
                        .selected(narrowed)
                        .dropdown_menu(move |mut menu, _, _| {
                            menu = menu.label("Category");
                            for c in Category::ALL {
                                let n = cats.get(&c).copied().unwrap_or(0);
                                if n == 0 && !filter.categories.contains(&c) {
                                    continue;
                                }
                                let w = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{} ({n})", c.label()))
                                        .checked(filter.categories.contains(&c))
                                        .on_click(move |_, _, cx| {
                                            w.update(cx, |this, cx| this.toggle_category(c, cx))
                                                .ok();
                                        }),
                                );
                            }
                            menu = menu.separator().label("Priority");
                            for pr in Priority::ALL {
                                let n = prios.get(&pr).copied().unwrap_or(0);
                                if n == 0 && !filter.priorities.contains(&pr) {
                                    continue;
                                }
                                let w = weak.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{} ({n})", pr.label()))
                                        .checked(filter.priorities.contains(&pr))
                                        .on_click(move |_, _, cx| {
                                            w.update(cx, |this, cx| this.toggle_priority(pr, cx))
                                                .ok();
                                        }),
                                );
                            }
                            let w = weak.clone();
                            menu.separator().item(
                                PopupMenuItem::new("Show Every Category and Priority")
                                    .disabled(!filter.credo_narrowed())
                                    .on_click(move |_, _, cx| {
                                        w.update(cx, |this, cx| this.clear_credo_filter(cx)).ok();
                                    }),
                            )
                        }),
                );
        }
        bar = bar.child(ui::spacer());
        for (tool, st) in [(Tool::Credo, &self.credo), (Tool::Dialyzer, &self.dialyzer)] {
            if !st.available {
                continue;
            }
            bar = bar.child(self.render_tool(tool, st, cx));
        }
        bar.into_any_element()
    }

    /// One tool's status and its Run or Cancel button.
    fn render_tool(&self, tool: Tool, st: &ToolState, cx: &mut Context<Self>) -> AnyElement {
        let p = *design::colors(cx);
        let name = tool.label();
        let status: Option<(SharedString, Hsla)> = match (&st.running, &st.last) {
            (Some(r), _) => Some((format!("{name}: {r}").into(), p.text_muted)),
            (None, Some(l)) => Some((
                format!("{name}: {l}").into(),
                if st.failed { p.danger } else { p.text_subtle },
            )),
            _ => None,
        };
        let id = tool as usize;
        let button = if st.running.is_some() {
            Button::new(("problems-cancel", id))
                .label("Cancel")
                .ghost()
                .xsmall()
                .tooltip(format!("Stop the {name} run"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProblemsEvent::Cancel(tool))))
        } else {
            let (label, tip) = match tool {
                Tool::Credo => ("Run Credo", "mix credo on the whole project"),
                Tool::Dialyzer => (
                    "Run Dialyzer",
                    "mix dialyzer (the first run builds the PLT, which takes minutes)",
                ),
            };
            let b = Button::new(("problems-run", id))
                .label(label)
                .icon(Icon::new(gpui_kit::assets::IconName::Play))
                .ghost()
                .xsmall();
            match &st.blocked {
                Some(why) => b.tooltip(why.clone()).disabled(true),
                None => b
                    .tooltip(tip)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProblemsEvent::Run(tool)))),
            }
        };
        // A dependency Mix could not compile: Rebuild it (ADR 1001), next to Run.
        let rebuild = st
            .rebuild
            .as_ref()
            .filter(|_| st.running.is_none() && st.blocked.is_none())
            .map(|(dep, words)| {
                Button::new(("problems-rebuild", id))
                    .label(format!("Rebuild {dep}"))
                    .icon(Icon::new(gpui_kit::assets::IconName::RotateCcw))
                    .ghost()
                    .xsmall()
                    .tooltip(words.clone())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ProblemsEvent::Rebuild(tool))))
            });
        div()
            .flex()
            .items_center()
            .gap(space::S1)
            .ml(space::S3)
            .min_w_0()
            .when(st.running.is_some(), |d| {
                d.child(Spinner::new().xsmall().color(p.text_muted))
            })
            .children(status.map(|(t, c)| {
                div()
                    .min_w_0()
                    .max_w(STATUS_MAX_W)
                    .truncate()
                    .text_color(c)
                    .child(t)
            }))
            .children(rebuild)
            .child(button)
            .into_any_element()
    }

    fn render_detail(
        &self,
        path: PathBuf,
        producer: Producer,
        problem: Problem,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = *design::colors(cx);
        let mono = cx.theme().mono_font_family.clone();
        let issue = problem.lint.clone();
        let mut head = div()
            .flex()
            .items_center()
            .gap(space::S1_5)
            .child(severity_icon(problem.severity, cx))
            .child(
                div()
                    .text_title()
                    .text_color(p.text)
                    .min_w_0()
                    .truncate()
                    .child(match &issue {
                        Some(i) => SharedString::from(short_code(i).to_owned()),
                        None => SharedString::new_static(producer.label()),
                    }),
            );
        if let Some(i) = &issue {
            match &i.kind {
                IssueKind::Credo {
                    category, priority, ..
                } => {
                    head = head
                        .child(ui::badge(category.label(), None, cx))
                        .child(ui::badge(Priority::of(*priority).label(), None, cx));
                }
                IssueKind::Dialyzer { .. } => {
                    head = head.child(ui::badge("Dialyzer", None, cx));
                }
            }
        }
        head = head.child(ui::spacer()).child(
            ui::icon_button(
                "problems-detail-close",
                IconName::Close,
                "Close details",
                cx,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.selected = None;
                cx.notify();
            })),
        );
        let code = issue.as_ref().map(|i| i.kind.code().to_owned());
        let message: AnyElement = if producer == Producer::Dialyzer {
            div()
                .p(space::S2)
                .rounded(radius::SM)
                .bg(p.inset)
                .font_family(mono)
                .text_small()
                .text_color(p.text)
                .children(
                    problem
                        .message
                        .lines()
                        .map(|l| {
                            div()
                                .min_h(MESSAGE_LINE_H)
                                .child(SharedString::from(l.to_owned()))
                        })
                        .collect::<Vec<_>>(),
                )
                .into_any_element()
        } else {
            div()
                .text_ui()
                .text_color(p.text)
                .child(problem.message.clone())
                .into_any_element()
        };
        let module = issue.as_ref().and_then(|i| i.kind.doc_module());
        let docs = module
            .as_ref()
            .and_then(|m| self.docs.markdown.get(m))
            .cloned();
        let link = module
            .as_ref()
            .and_then(|m| self.docs.links.get(m))
            .cloned();
        let explanation: Option<AnyElement> = issue.as_ref().map(|_| match docs {
            Some(md) => TextView::markdown(("problems-doc", module_id(module.as_deref())), md)
                .selectable(true)
                .text_ui()
                .into_any_element(),
            None => div()
                .text_small()
                .text_color(p.text_muted)
                .child(if self.docs.loaded {
                    "The installed package has no documentation for this check."
                } else {
                    "Reading the check's documentation from the installed package…"
                })
                .into_any_element(),
        });
        // Expert's diagnostics: N-01's plain words for the compiler's message.
        let plain: Option<AnyElement> = if issue.is_none() {
            let mut cache = self.explained.borrow_mut();
            if cache.as_ref().is_none_or(|(m, _)| *m != problem.message) {
                let note = ide_mix::explain::explain(&ide_mix::explain::Report::Diagnostic {
                    message: &problem.message,
                })
                .map(|e| crate::learn_ui::explain::FailureNote { e, preview: None });
                *cache = Some((problem.message.clone(), note));
            }
            cache
                .as_ref()
                .and_then(|(_, n)| n.as_ref())
                .map(|n| crate::learn_ui::explain::note_card(0, n, cx).into_any_element())
        } else {
            None
        };
        let suspect = {
            let (path, at, message) = (path.clone(), problem.start, problem.message.clone());
            div().flex().child(
                Button::new("problems-suspect")
                    .label("Go to Suspect")
                    .icon(Icon::new(gpui_kit::assets::IconName::Crosshair))
                    .ghost()
                    .xsmall()
                    .tooltip("The line to look at and the fixes, labelled certain or likely (F4)")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProblemsEvent::Suspect(path.clone(), at, message.clone()))
                    })),
            )
        };
        let fixes: Vec<AnyElement> = issue
            .iter()
            .flat_map(|i| i.fixes.iter().take(1))
            .map(|f| {
                let (path, at) = (path.clone(), problem.start);
                div()
                    .flex()
                    .items_center()
                    .gap(space::S1_5)
                    .child(
                        Button::new("problems-fix")
                            .label(SharedString::from(f.label.clone()))
                            .icon(Icon::new(gpui_kit::assets::IconName::Lightbulb))
                            .outline()
                            .xsmall()
                            .tooltip(
                                f.replace
                                    .lines()
                                    .next()
                                    .unwrap_or_default()
                                    .trim()
                                    .to_owned(),
                            )
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(ProblemsEvent::Fix(path.clone(), at))
                            })),
                    )
                    .when(!self.fix_keys.is_empty(), |d| {
                        d.child(ui::kbd(self.fix_keys.clone(), cx))
                    })
                    .into_any_element()
            })
            .collect();
        let file_line: SharedString = format!(
            "{} · line {}{}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            problem.start.line + 1,
            code.map(|c| format!(" · {c}")).unwrap_or_default()
        )
        .into();
        div()
            .id("problems-detail")
            .w(DETAIL_W)
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(p.border)
            .bg(p.panel)
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::S2)
                    .p(space::S3)
                    .child(head)
                    .child(
                        div()
                            .text_caption()
                            .text_color(p.text_subtle)
                            .truncate()
                            .child(file_line),
                    )
                    .child(message)
                    .children(fixes)
                    .child(suspect)
                    .children(plain)
                    .when_some(explanation, |d, e| {
                        d.child(ui::section_label("From the Check's Documentation", cx))
                            .child(e)
                    })
                    .when(producer == Producer::Dialyzer, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap(space::S1_5)
                                .text_small()
                                .text_color(p.text_muted)
                                .child(
                                    Icon::new(IconName::Info)
                                        .size(icon::SM)
                                        .flex_none()
                                        .text_color(p.info),
                                )
                                .child(div().min_w_0().child(dialyzer::NOTE)),
                        )
                    })
                    .when_some(link, |d, url| {
                        d.child(
                            div()
                                .id("problems-doc-link")
                                .text_small()
                                .text_color(p.link)
                                .cursor_pointer()
                                .child("Open on HexDocs")
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// A stable element id for a module's doc view.
fn module_id(m: Option<&str>) -> usize {
    use std::hash::{Hash as _, Hasher as _};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    m.hash(&mut h);
    h.finish() as usize
}

fn render_row(
    ix: usize,
    row: &Row,
    selected: Option<&Key>,
    cx: &mut Context<ProblemsPanel>,
) -> AnyElement {
    let p = *design::colors(cx);
    match row {
        Row::File {
            display,
            count,
            freshness,
        } => div()
            .id(("problem-file", ix))
            .h(size::ROW)
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .text_ui()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(display.clone()),
            )
            .child(div().text_color(p.text_muted).child(format!("{count}")))
            .child(
                div()
                    .text_small()
                    .text_color(p.text_muted)
                    .child(freshness.clone()),
            )
            .into_any_element(),
        Row::Item {
            path,
            producer,
            problem,
        } => {
            let first_line = problem
                .message
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            let is_selected = selected.is_some_and(|k| {
                k.path == *path
                    && k.producer == *producer
                    && k.start == problem.start
                    && k.message == problem.message
            });
            let (path, at, producer) = (path.clone(), problem.start, *producer);
            let picked = problem.clone();
            let code = problem.lint.as_deref().map(|i| short_code(i).to_owned());
            let row = div()
                .id(("problem", ix))
                .w_full()
                .h(size::ROW)
                .pl_5()
                .pr_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(radius::SM)
                .text_ui()
                .cursor_pointer()
                .when(is_selected, |d| d.bg(p.selected_inactive))
                .hover(|s| s.bg(p.hover))
                .child(severity_icon(problem.severity, cx))
                .child(
                    div()
                        .text_small()
                        .text_color(p.text_muted)
                        .w(SEVERITY_W)
                        .flex_none()
                        .child(severity_word(problem.severity)),
                )
                .child(div().flex_1().min_w_0().truncate().child(first_line))
                .when_some(code, |d, c| {
                    d.child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_subtle)
                            .child(SharedString::from(c)),
                    )
                })
                .when_some(problem.source.clone(), |d, s| {
                    d.child(
                        div()
                            .flex_none()
                            .text_small()
                            .text_color(p.text_muted)
                            .child(s),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .text_small()
                        .text_color(p.text_muted)
                        .child(format!("[{}:{}]", at.line + 1, at.col + 1)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(path.clone(), producer, &picked);
                    cx.emit(ProblemsEvent::Open(path.clone(), at));
                    cx.notify();
                }));
            // Full width, so the hover and selection fills span the list.
            div().w_full().px(space::S1).child(row).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;

    use ide_lsp::{Severity, TextPos};
    use ide_mix::lint::credo::{Category, Priority};
    use ide_mix::lint::{Issue, IssueKind, Level};

    use super::{Counts, FileProblems, Filter, Problem, Producer, Store};

    fn fp(path: &str, n: usize, sev: Severity) -> FileProblems {
        fp_from(path, n, sev, Producer::Expert)
    }

    fn fp_from(path: &str, n: usize, sev: Severity, producer: Producer) -> FileProblems {
        FileProblems {
            path: PathBuf::from(path),
            display: path.into(),
            producer,
            items: (0..n)
                .map(|i| Problem {
                    severity: sev,
                    message: "m".into(),
                    source: None,
                    start: TextPos::new(n as u32 - i as u32, 0),
                    lint: None,
                })
                .collect(),
            received: Instant::now(),
            edited: false,
        }
    }

    #[test]
    fn sets_replace_per_file_and_empty_removes() {
        let mut s = Store::default();
        s.set(fp("/p/b.ex", 2, Severity::Error));
        s.set(fp("/p/a.ex", 1, Severity::Warning));
        assert_eq!(s.files()[0].path, PathBuf::from("/p/a.ex"));
        assert_eq!(s.files()[1].items[0].start.line, 1, "sorted by position");
        assert_eq!(
            s.counts(),
            Counts {
                errors: 2,
                warnings: 1,
                other: 0
            }
        );
        s.set(fp("/p/b.ex", 0, Severity::Error));
        assert_eq!(s.files().len(), 1);
        let r = s.revision();
        s.set(fp("/p/c.ex", 0, Severity::Error));
        assert_eq!(
            s.revision(),
            r,
            "an empty set for a clean file changes nothing"
        );
    }

    #[test]
    fn producers_keep_their_own_sets_of_a_file() {
        let mut s = Store::default();
        s.set(fp("/p/a.ex", 1, Severity::Error));
        s.set(fp_from(
            "/p/a.ex",
            2,
            Severity::Information,
            Producer::Credo,
        ));
        s.set(fp_from("/p/a.ex", 1, Severity::Warning, Producer::Dialyzer));
        assert_eq!(s.files().len(), 3);
        assert_eq!(s.counts().total(), 4);
        // A new Credo set replaces only Credo's.
        s.set(fp_from(
            "/p/a.ex",
            0,
            Severity::Information,
            Producer::Credo,
        ));
        assert_eq!(s.files().len(), 2);
        assert!(s.get_mut("/p/a.ex".as_ref(), Producer::Credo).is_none());
        assert_eq!(s.paths_of(Producer::Dialyzer), [PathBuf::from("/p/a.ex")]);
        // Expert's session ending clears only Expert's.
        s.clear_producer(Producer::Expert);
        assert_eq!(s.files().len(), 1);
        assert_eq!(s.files()[0].producer, Producer::Dialyzer);
    }

    fn credo(category: Category, priority: i32) -> Problem {
        Problem {
            severity: Severity::Information,
            message: "m".into(),
            source: Some("Credo".into()),
            start: TextPos::new(0, 0),
            lint: Some(Arc::new(Issue {
                path: PathBuf::from("/p/a.ex"),
                line: 1,
                column: None,
                column_end: None,
                span: None,
                offsets: None,
                message: "m".into(),
                level: Level::Info,
                kind: IssueKind::Credo {
                    check: "Credo.Check.Readability.ModuleDoc".into(),
                    category,
                    priority,
                },
                fixes: Vec::new(),
            })),
        }
    }

    #[test]
    fn filters_by_producer_category_and_priority() {
        let mut f = Filter::default();
        let read = credo(Category::Readability, 1);
        let warn = credo(Category::Warning, 12);
        let expert = fp("/p/a.ex", 1, Severity::Error).items.remove(0);
        assert!(f.shows(Producer::Credo, &read) && f.shows(Producer::Expert, &expert));
        f.categories.insert(Category::Warning);
        assert!(!f.shows(Producer::Credo, &read) && f.shows(Producer::Credo, &warn));
        assert!(
            f.shows(Producer::Expert, &expert),
            "Expert is not filtered by category"
        );
        f.priorities.insert(Priority::Normal);
        assert!(!f.shows(Producer::Credo, &warn), "high is not normal");
        f.categories.clear();
        assert!(f.shows(Producer::Credo, &read));
        f.hidden.insert(Producer::Credo);
        assert!(!f.shows(Producer::Credo, &read));
    }
}
