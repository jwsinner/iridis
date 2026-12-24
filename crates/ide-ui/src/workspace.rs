//! The main window: navigator (Files / Application), editor tabs, status bar, picker overlay.
//!
//! State model (ADR 0030): one `Workspace` entity owns the project and child entities
//! (`FileTree`, `OutlineView`, `Editors`, `StatusBar`, optional `Picker`). Children never reach
//! into each other; they emit events and the workspace routes them. Background work (walk,
//! outline, toolchain resolution, file I/O) runs on GPUI's background executor and is applied
//! back on the UI thread; the UI thread never blocks on disk or child processes.
//!
//! Trust (spec §9.2, G9; ADRs 0131, 0135, 0190): opening a folder spawns nothing unless the
//! trust store holds a token for it; executing services start only with that token.
//!
//! Time-to-work markers (ADR 0110): `workspace.restored` is the first frame showing the
//! project tree; `editor.file_visible` (`ttw.s1`) the first frame showing both the tree and
//! the restored active file, focused; `index.syntactic_ready` (`ttw.s2`) the moment the
//! outline and symbol search are built. `ttw.s3`/`ttw.s4` come from [`ProjectServices`].

use crate::design::{TypeScale as _, size};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui_kit::component::dialog::Dialog;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, WindowExt as _, h_resizable, resizable_panel, v_resizable,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use ide_fs::ProjectTree;
use ide_fs::service::{FsWorkspace, WorkspaceEvent};
use ide_fs::watch::FsBatch;

use crate::actions::{self, *};
use crate::editor::{Editors, EditorsEvent};
use crate::file_tree::{FileTree, FileTreeEvent};
use crate::outline::{OutlineEvent, OutlineView};
use crate::paths::Startup;
use crate::perf::{self, Phase};
use crate::picker::{Payload, Picker, PickerEvent, PickerItem, PickerMode, PickerSource};
use crate::prefetch::{Prefetch, Walked};
use crate::services::{ProjectServices, ServicesEvent};
use crate::status::{StatusBar, StatusEvent, Toolchain};

#[path = "workspace_app.rs"]
mod app_flow;
#[path = "workspace_chrome.rs"]
pub(crate) mod chrome;
#[path = "debug_ui/workspace_glue.rs"]
mod debug_flow;
#[path = "debug_ui/test_glue.rs"]
mod debug_test_flow;
#[path = "workspace_diag.rs"]
mod diag_flow;
#[path = "workspace_fetch.rs"]
mod fetch_flow;
#[path = "workspace_files.rs"]
mod file_ops;
#[path = "workspace_format.rs"]
mod format_flow;
pub use format_flow::set_vim_setting;
#[path = "generators/workspace_glue.rs"]
mod generators_flow;
#[path = "workspace_git.rs"]
mod git_flow;
#[path = "workspace_git_ops.rs"]
mod git_ops_flow;
/// Editor groups, tab commands and editor toggles (B-08).
#[path = "workspace_groups.rs"]
mod groups_flow;
#[path = "workspace_hex.rs"]
mod hex_flow;
#[path = "workspace_index.rs"]
mod index_flow;
#[path = "workspace_iterate.rs"]
mod iterate_flow;
#[path = "workspace_journey.rs"]
mod journey_flow;
/// Apply Suggested Fix and Keys for This View (N-01).
#[path = "learn_ui/workspace_glue.rs"]
mod learn_flow;
#[path = "workspace_leave.rs"]
mod leave_flow;
/// Evaluate and trace in the running app (C-20).
#[path = "workspace_lint.rs"]
mod lint_flow;
#[path = "workspace_live.rs"]
mod live_flow;
#[path = "workspace_lsp.rs"]
mod lsp_ui;
#[path = "workspace_macro.rs"]
mod macro_flow;
#[path = "new_project/workspace_glue.rs"]
mod new_project_flow;
#[path = "nvim_import/workspace_glue.rs"]
mod nvim_flow;
#[path = "phoenix_ui/workspace_glue.rs"]
mod phoenix_flow;
#[path = "workspace_readable.rs"]
mod readable_flow;
#[path = "refactor/workspace_glue.rs"]
mod refactor_flow;
#[path = "workspace_refresh.rs"]
mod refresh_flow;
#[path = "workspace_remove.rs"]
mod remove_flow;
#[path = "workspace_runtime.rs"]
mod runtime_flow;
#[path = "workspace_session.rs"]
mod session_flow;
#[path = "suspect/workspace_glue.rs"]
mod suspect_flow;
#[path = "workspace_terminal.rs"]
mod terminal_flow;
#[path = "workspace_tests.rs"]
mod tests_flow;
#[path = "workspace_trash.rs"]
mod trash_flow;
/// Command-line splitting, shared with the run configuration editor.
pub(crate) use leave_flow::quit_app;
pub(crate) use tests_flow::split_args;
#[path = "workspace_toolchain.rs"]
mod toolchain_flow;
#[path = "workspace_trust.rs"]
mod trust_flow;
#[path = "workspace_warm.rs"]
mod warm_flow;
use git_flow::GitUi;
use lsp_ui::LspUi;
use tests_flow::TestsUi;
use trust_flow::TrustUi;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavTab {
    Files,
    Outline,
    Search,
    Tests,
    Changes,
    Packages,
}

/// What the editor area shows instead of the editors (ADR 0321): a diff or compare view.
/// Closing it (its X or Escape) brings the editors back as they were.
pub(crate) enum Aux {
    Diff {
        view: Entity<crate::diff_view::DiffView>,
        _sub: Subscription,
    },
    Package {
        view: Entity<crate::hex_ui::detail::PackageView>,
        _sub: Subscription,
    },
    /// Remove Dependency's confirm view (C-15; ADR 0443).
    Remove {
        view: Entity<crate::hex_ui::remove::RemoveView>,
        _sub: Subscription,
    },
    /// The runtime workspace (Phase E; ADR 0343).
    Runtime {
        view: Entity<crate::runtime_ui::view::RuntimeView>,
        _sub: Subscription,
    },
    /// The toolchain doctor and installer (C-14; ADR 0387).
    /// Shown only: the workspace owns it (`toolchain_flow::ToolchainUi`), so an install
    /// keeps running when another view replaces it.
    Toolchain {
        view: Entity<crate::toolchain_ui::ToolchainView>,
    },
    /// The dependency fetch of the last add (C-13; ADR 0402). Its subscription lives in
    /// the workspace's fetch state: the panel outlives being shown.
    Fetch {
        view: Entity<crate::hex_ui::fetch::FetchPanel>,
    },
    /// New Project (C-16; ADR 0487). Shown only: the workspace owns it
    /// (`new_project_flow::NewProjectUi`), so a run continues when it is hidden.
    NewProject {
        view: Entity<crate::new_project::NewProjectView>,
    },
    /// Generate (C-17; ADR 0517). Shown only: the workspace owns it
    /// (`generators_flow::GeneratorsUi`), so a preview continues when it is hidden.
    Generate {
        view: Entity<crate::generators::GenerateView>,
    },
    /// Refactor (C-19; ADR 0547). Shown only: the workspace owns it
    /// (`refactor_flow::RefactorUi`), so Undo Last Refactoring works after it closes.
    Refactor {
        view: Entity<crate::refactor::RefactorView>,
    },
    /// Export Diagnostics' preview (F-05a; ADR 0631).
    Diagnostics {
        view: Entity<crate::diagnostics_ui::DiagnosticsView>,
        _sub: Subscription,
    },
    /// Routes, schemas and migrations (C-23; ADR 0902). Shown only: the workspace owns it
    /// (`phoenix_flow::PhoenixUi`), so its Mix results outlive being hidden.
    Phoenix {
        view: Entity<crate::phoenix_ui::PhoenixView>,
    },
    /// Readable output of pasted or terminal text (O-01; ADR 0805).
    Readable {
        view: Entity<crate::readable::ReadableView>,
        title: SharedString,
        _sub: Subscription,
    },
    /// A quick fix's preview (O-02; ADR 0863).
    FixPreview {
        view: Entity<crate::suspect::preview::FixPreview>,
        _sub: Subscription,
    },
}

impl Aux {
    /// Where the keyboard goes when the editor area is focused from a panel (ADR 1020).
    fn focus_handle(&self, cx: &App) -> Option<FocusHandle> {
        Some(match self {
            Aux::Diff { view, .. } => view.read(cx).focus_handle(cx),
            Aux::Package { view, .. } => view.read(cx).focus_handle(cx),
            Aux::Remove { view, .. } => view.read(cx).focus_handle(cx),
            Aux::Runtime { view, .. } => view.read(cx).focus_handle().clone(),
            Aux::Toolchain { view } => view.read(cx).focus_handle(cx),
            Aux::Fetch { view } => view.read(cx).focus_handle(cx),
            Aux::NewProject { view } => view.read(cx).focus_handle(cx),
            Aux::Generate { view } => view.read(cx).focus_handle(cx),
            Aux::Refactor { view } => view.read(cx).focus_handle(cx),
            Aux::Diagnostics { view, .. } => view.read(cx).focus_handle(cx),
            Aux::Readable { view, .. } => view.read(cx).focus_handle(cx),
            Aux::Phoenix { view } => view.read(cx).focus_handle(cx),
            Aux::FixPreview { view, .. } => view.read(cx).focus_handle(cx),
        })
    }

    /// The view's entity (to notice that the editor area changed view).
    fn entity_id(&self) -> EntityId {
        match self {
            Aux::Diff { view, .. } => view.entity_id(),
            Aux::Package { view, .. } => view.entity_id(),
            Aux::Remove { view, .. } => view.entity_id(),
            Aux::Runtime { view, .. } => view.entity_id(),
            Aux::Toolchain { view } => view.entity_id(),
            Aux::Fetch { view } => view.entity_id(),
            Aux::NewProject { view } => view.entity_id(),
            Aux::Generate { view } => view.entity_id(),
            Aux::Refactor { view } => view.entity_id(),
            Aux::Diagnostics { view, .. } => view.entity_id(),
            Aux::Readable { view, .. } => view.entity_id(),
            Aux::Phoenix { view } => view.entity_id(),
            Aux::FixPreview { view, .. } => view.entity_id(),
        }
    }
}

/// The main window's root view.
pub struct Workspace {
    root: Option<PathBuf>,
    project_name: SharedString,
    tree: Option<Arc<ProjectTree>>,
    /// The folder's git repository (C-09). Declared before `fs` so the status service is
    /// dropped (and its thread joined) before the file workspace (README step 12).
    git: GitUi,
    /// A diff view shown in place of the editors.
    aux: Option<Aux>,
    /// Hex packages: PACKAGES navigator and package view (C-11/C-12).
    hex: hex_flow::HexUi,
    /// Dependency fetch and rollback after an add (C-13).
    fetch: fetch_flow::FetchUi,
    /// Warm on open (C-08).
    warm: warm_flow::WarmUi,
    /// Formatting: format on save, the format in flight, the last failure (C-07).
    format: format_flow::FormatUi,
    /// Session saving and the startup session (B-06).
    session: session_flow::SessionUi,
    /// The workspace index: project and `deps/` symbols from the caches (P-06).
    index: index_flow::IndexUi,
    /// The open folder's walk + watcher (B-03; ADR 0193).
    fs: Option<FsWorkspace>,
    fs_task: Option<Task<()>>,
    file_items_task: Option<Task<()>>,
    /// The open name dialog's input subscription.
    op_sub: Option<Subscription>,
    name_op: Option<file_ops::PendingName>,
    /// Deletes to the trash and their Undo (ADR 1092).
    trash: trash_flow::TrashUi,
    file_tree: Entity<FileTree>,
    outline: Entity<OutlineView>,
    /// The Application view's inputs and builds (C-03).
    app: app_flow::AppUi,
    /// The SEARCH tab, created when first shown (nothing of it on the startup path).
    search: Option<(Entity<crate::search_panel::SearchPanel>, Subscription)>,
    editors: Entity<Editors>,
    status: Entity<StatusBar>,
    picker: Option<(Entity<Picker>, Subscription)>,
    nav_visible: bool,
    nav_tab: NavTab,
    /// The bottom dock's height while the Debug tab shows, kept apart from the other tabs'
    /// (ADR 1021): IntelliJ remembers a size per tool window, and the debugger needs room
    /// for a frame's variables and a pipeline's stages.
    debug_split: Entity<gpui_kit::component::ResizableState>,
    file_items: Arc<[PickerItem]>,
    file_cands: Arc<ide_search::Candidates>,
    walk_ms: f64,
    services: Entity<ProjectServices>,
    /// The trust store (the only issuer of `TrustedProject` tokens).
    trust: crate::trust::Shared,
    /// The open folder's trust state (banner, status item).
    trust_ui: TrustUi,
    /// The toolchain doctor's banner and demo state (C-14).
    toolchain_ui: toolchain_flow::ToolchainUi,
    /// New Project (C-16).
    new_project_ui: new_project_flow::NewProjectUi,
    /// Generators previewed before they write (C-17).
    generators_ui: generators_flow::GeneratorsUi,
    refactor_ui: refactor_flow::RefactorUi,
    /// Go to Suspect's card, Ctrl+.'s quick fixes and their preview (O-02).
    suspect_ui: suspect_flow::SuspectUi,
    /// The way of leaving under way: one at a time (ADR 1283).
    leave: leave_flow::LeaveGuard,
    /// The bottom panel (PROBLEMS, REFERENCES; C-04).
    lsp_ui: LspUi,
    /// Tests and Mix jobs: TESTS navigator, RUN dock, TEST RESULTS (Phase D, C-05).
    tests_ui: TestsUi,
    /// Runs of the app, CONSOLE, the RUNTIME view (Phase E).
    runtime: runtime_flow::RuntimeUi,
    /// Shells and run configurations: the TERMINAL tab (C-06).
    terminal: terminal_flow::TerminalUi,
    /// The macro viewer beside the editors and its scratch VM (C-18).
    macro_ui: macro_flow::MacroUi,
    /// The fast iteration loop: running sessions' reload state, Recompile (C-10).
    iterate: iterate_flow::IterateUi,
    /// The debugger: breakpoints, the Debug panel, debug runs (DBG-10).
    debug: debug_flow::DebugUi,
    /// Evaluate Selection and Trace Calls (C-20).
    live: live_flow::LiveUi,
    /// Credo and Dialyzer in Problems (C-22).
    lint: lint_flow::LintUi,
    /// Phoenix and Ecto: framework facts, the Phoenix view, its Mix jobs (C-23).
    phoenix: phoenix_flow::PhoenixUi,
    /// Work `main()` started for the startup folder; consumed by its [`Workspace::open_folder`].
    prefetch: Option<Prefetch>,
    /// `ttw.s1` bookkeeping for the current folder (see the module docs).
    ttw: TtwState,
    /// The restored active file and its text, until the workspace index can name project
    /// modules for the `ttw.s3` probe.
    probe_doc: Option<(PathBuf, SharedString)>,
    tasks: Vec<Task<()>>,
    first_render: bool,
    /// The editor-area view drawn last (ADR 0623: focus check when it changes).
    drawn_aux: Option<EntityId>,
    /// Journeys only ([`crate::journey::late_focus_check`]): the focus check waiting for the
    /// next active file, with what had focus when the view changed.
    late_focus_check: Option<Option<FocusHandle>>,
    /// The focused handle not drawn that a next-frame check is waiting on (ADR 1264).
    undrawn_focus: Option<FocusHandle>,
    /// A palette command opened a dialog with a file open: when the dialog gives focus back
    /// to the workspace root, the editor takes it (ADR 0956).
    dialog_refocus: bool,
    window: AnyWindowHandle,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// Which parts of `ttw.s1` were drawn.
#[derive(Clone, Copy, Default)]
struct TtwState {
    tree_pending: bool,
    tree_drawn: bool,
    file_drawn: bool,
    s1_marked: bool,
    /// `ttw.s2` needs both the Application view (from the workspace index, ADR 0420) and
    /// the test tree.
    outline_ready: bool,
    tests_ready: bool,
    s2_marked: bool,
}

impl Workspace {
    /// Build the workspace and start opening `startup`'s folder (or ask for one).
    pub fn new(
        startup: Startup,
        trust: crate::trust::Shared,
        prefetch: Option<Prefetch>,
        recovery: Option<std::sync::mpsc::Receiver<Vec<crate::recovery::Offer>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::file_tree::bind_keys(cx);
        crate::diff_view::bind_keys(cx);
        crate::git_ui::changes::bind_keys(cx);
        crate::hex_ui::detail::bind_keys(cx);
        crate::hex_ui::fetch::bind_keys(cx);
        crate::hex_ui::remove::bind_keys(cx);
        crate::runtime_ui::view::bind_keys(cx);
        crate::runtime_ui::graph::bind_keys(cx);
        crate::toolchain_ui::bind_keys(cx);
        crate::diagnostics_ui::bind_keys(cx);
        crate::phoenix_ui::bind_keys(cx);
        crate::outline::bind_keys(cx);
        crate::suspect::card::bind_keys(cx);
        crate::suspect::preview::bind_keys(cx);
        // Last, so its lines win over every default above (ADR 0454).
        crate::keymap::apply(cx);
        crate::editor::register_keys_provider(cx);
        crate::nvim_import::detect(cx);
        let file_tree = cx.new(FileTree::new);
        let outline = cx.new(|cx| OutlineView::new(window, cx));
        let editors = cx.new(Editors::new);
        let status = cx.new(|_| StatusBar::new());
        let services = cx.new(ProjectServices::new);
        let consent = crate::trust::expert_consent(&crate::trust::lock(&trust));
        services.update(cx, |s, _| s.set_download_consent(consent));
        let client = services.read(cx).client();
        editors.update(cx, |e, _| e.set_lsp(client));
        let index = index_flow::IndexUi::default();
        let handle = index.handle.clone();
        editors.update(cx, |e, _| e.set_index(handle));
        let phoenix = phoenix_flow::PhoenixUi::default();
        let facts = phoenix.facts.clone();
        editors.update(cx, |e, _| e.set_framework(facts));
        let lsp_ui = LspUi::new(window, cx);
        let tests_ui = TestsUi::new(window, cx);
        let git = GitUi::new(window, cx);
        let hex = hex_flow::HexUi::new(window, cx);
        let runtime = runtime_flow::RuntimeUi::new(window, cx);
        let terminal = terminal_flow::TerminalUi::new(window, cx);
        let iterate = iterate_flow::IterateUi::new(window, cx);
        let debug = debug_flow::DebugUi::new(window, cx);
        let live = live_flow::LiveUi::new(window, cx);
        let live_service = live.service.clone();
        editors.update(cx, |e, cx| e.set_live_service(live_service, cx));
        runtime
            .service
            .update(cx, |s, _| s.reload_tx = Some(iterate.tx.clone()));
        terminal
            .panel
            .update(cx, |p, _| p.reload_tx = Some(iterate.tx.clone()));

        let subs = vec![
            // Vim mode follows its setting (settings.txt, the palette, the first-run sheet).
            cx.observe_global::<crate::editor::VimSetting>(|this, cx| {
                let on = cx.global::<crate::editor::VimSetting>().0;
                this.editors.update(cx, |e, cx| e.set_vim(on, cx));
            }),
            cx.subscribe_in(
                &file_tree,
                window,
                |this, _, ev: &FileTreeEvent, window, cx| match ev {
                    FileTreeEvent::Open(path) => this.open_file(path.clone(), None, window, cx),
                    FileTreeEvent::Load(id) => {
                        if let Some(fs) = &this.fs {
                            fs.load_subtree(*id);
                        }
                    }
                    FileTreeEvent::Expanded => this.save_session(cx),
                    FileTreeEvent::Menu(cmd, path) => {
                        this.file_menu(*cmd, path.clone(), window, cx)
                    }
                },
            ),
            cx.subscribe_in(
                &outline,
                window,
                |this, _, ev: &OutlineEvent, window, cx| match ev {
                    OutlineEvent::Jump(path, line) => {
                        this.open_file(path.clone(), Some(*line), window, cx)
                    }
                    OutlineEvent::OpenFolder(path) => {
                        this.open_folder_asking(path.clone(), None, None, window, cx)
                    }
                    OutlineEvent::RetryProbe => this.services.update(cx, |s, cx| s.reprobe_now(cx)),
                    OutlineEvent::ProbeDetails(message, detail) => {
                        this.show_probe_details(message.clone(), detail.clone(), window, cx)
                    }
                    OutlineEvent::NeedDetail(path) => this.app_need_detail(path.clone(), cx),
                    OutlineEvent::Generate => this.open_generate(None, None, window, cx),
                },
            ),
            cx.subscribe_in(
                &editors,
                window,
                |this, _, ev: &EditorsEvent, window, cx| match ev {
                    EditorsEvent::ActiveChanged => {
                        if let Some(before) = this.late_focus_check.take() {
                            this.refocus_if_lost(before, window, cx);
                        }
                        this.macro_edited(window, cx);
                        this.sync_active(window, cx);
                        this.save_session(cx);
                        this.sync_keep_watching(cx);
                        this.update_gutters(cx);
                    }
                    EditorsEvent::RestoredActive(path, text) => {
                        this.restored_active(path.clone(), text.clone(), cx)
                    }
                    EditorsEvent::RestoredDrawn => {
                        this.ttw.file_drawn = true;
                        this.maybe_ttw_s1(cx);
                    }
                    EditorsEvent::DirtyChanged => this.update_title(window, cx),
                    EditorsEvent::Notice(msg) => {
                        let msg = this.format_notice(msg);
                        this.status.update(cx, |s, cx| s.notice(msg, cx))
                    }
                    EditorsEvent::Outline(path, outline) => {
                        this.app_buffer_outline(path.clone(), outline.clone(), cx)
                    }
                    EditorsEvent::Saved(path, written) => {
                        this.user_file_saved(path, cx);
                        this.format_saved(path);
                        this.services.update(cx, |s, cx| s.file_changed(path, cx));
                        this.tests_saved(path, cx);
                        this.hex_file_changed(path, cx);
                        this.fetch_saved(path, window, cx);
                        this.iterate_saved(path, *written, cx);
                        this.debug.service.update(cx, |d, _| d.file_saved(path));
                        this.lint_saved(path, cx);
                        // "Since last save" in the console's readable output (O-01).
                        let ro = this.runtime.console.read(cx).readable().clone();
                        ro.update(cx, |r, cx| r.mark("Saved", cx));
                        this.git_blame_saved(path, window, cx);
                    }
                    EditorsEvent::BreakpointLines(path, edits) => {
                        let (path, edits) = (path.clone(), edits.clone());
                        this.debug
                            .service
                            .update(cx, |d, _| d.breakpoint_lines(path, edits));
                    }
                    EditorsEvent::EditsDiscarded(path) => {
                        this.debug.service.update(cx, |d, _| d.file_reverted(path));
                    }
                    EditorsEvent::TestFileEdited(path) => this.tests_edited(path.clone(), cx),
                    EditorsEvent::GutterRun(path, row) => {
                        this.gutter_run(path.clone(), *row, window, cx)
                    }
                    EditorsEvent::GutterDebug(path, row) => {
                        this.gutter_debug(path.clone(), *row, window, cx)
                    }
                    EditorsEvent::Problems => this.problems_changed(cx),
                    EditorsEvent::References(symbol, locs) => {
                        this.show_references(symbol.clone(), locs, cx)
                    }
                    EditorsEvent::TabOpened(path) => {
                        this.git_read_bases(vec![path.clone()], cx);
                        this.debug_push_marks(Some(path), cx);
                        this.live_tab_opened(cx);
                    }
                    EditorsEvent::TraceCalls(path, line) => {
                        this.trace_calls_at(path.clone(), *line, window, cx)
                    }
                    EditorsEvent::VimStatus(v) => {
                        let v = v.clone();
                        this.status.update(cx, |s, cx| s.set_vim(v, cx))
                    }
                    EditorsEvent::Breakpoint(path, line, module) => {
                        this.debug_breakpoint(path.clone(), *line, module.clone(), cx)
                    }
                    EditorsEvent::BreakpointOptions(path, line, module, options, scope) => this
                        .debug_breakpoint_options(
                            path.clone(),
                            *line,
                            module.clone(),
                            (options.clone(), scope.clone()),
                            cx,
                        ),
                    EditorsEvent::GitHunk(path, line) => this.git_open_diff(
                        path.clone(),
                        crate::git_ui::changes::DiffKind::Unstaged,
                        Some(*line),
                        window,
                        cx,
                    ),
                    EditorsEvent::BlameCommit(path, id) => {
                        this.git_show_commit(id.clone(), Some(path.clone()), window, cx)
                    }
                    EditorsEvent::Compare(path) => this.open_compare(path.clone(), window, cx),
                    EditorsEvent::SessionChanged => {
                        this.save_session(cx);
                        this.macro_edited(window, cx);
                    }
                    EditorsEvent::MacroHover(id) => this.macro_source_hover(*id, cx),
                },
            ),
            cx.subscribe_in(
                &services,
                window,
                |this, _, ev: &ServicesEvent, window, cx| match ev {
                    ServicesEvent::Toolchain(t) => {
                        this.status
                            .update(cx, |s, cx| s.set_toolchain(t.clone(), cx));
                        this.toolchain_services_changed(window, cx);
                        this.lint_runnable_changed(cx);
                        this.phoenix_runnable_changed(cx);
                        this.terminal_context_changed(cx);
                        this.new_project_toolchain_ready(window, cx);
                    }
                    ServicesEvent::Notice(msg) => {
                        this.status.update(cx, |s, cx| s.notice(msg.clone(), cx))
                    }
                    ServicesEvent::Model { model, probing } => {
                        this.outline
                            .update(cx, |o, cx| o.set_project(model.clone(), *probing, cx));
                        this.app_project(model, cx);
                        this.tests_model(model, cx);
                        this.hex_model(model, cx);
                        this.warm_model(model, *probing, cx);
                        this.lint_model(model, cx);
                    }
                    ServicesEvent::ExpertBuilt => this.app_expert_built(cx),
                    ServicesEvent::Runnable => {
                        this.tests_services_changed(cx);
                        this.runtime_runnable_changed(window, cx);
                        this.macro_runnable_changed(window, cx);
                        this.warm_runnable_changed(cx);
                        this.lint_runnable_changed(cx);
                        this.phoenix_runnable_changed(cx);
                        this.terminal_context_changed(cx);
                    }
                    ev @ ServicesEvent::ExpertConsent { .. } => {
                        this.trust_services_event(ev, window, cx)
                    }
                    ev @ (ServicesEvent::Expert(_)
                    | ServicesEvent::Session
                    | ServicesEvent::Diagnostics(_)) => this.lsp_services_event(ev, window, cx),
                },
            ),
            cx.subscribe_in(
                &status,
                window,
                |this, _, ev: &StatusEvent, window, cx| match ev {
                    StatusEvent::Trust => this.trust_clicked(window, cx),
                    StatusEvent::Expert => this.show_expert_details(window, cx),
                    StatusEvent::Problems => this.toggle_problems(window, cx),
                    StatusEvent::Tests => {
                        this.lsp_ui.bottom = Some(lsp_ui::Bottom::Run);
                        cx.notify();
                    }
                    StatusEvent::Toolchain => this.open_toolchain(window, cx),
                    StatusEvent::Warm => this.warm_status_clicked(cx),
                    StatusEvent::Lint => this.show_problems(window, cx),
                    StatusEvent::NoticeAction => this.undo_delete(window, cx),
                    StatusEvent::Watching => this.watching_clicked(cx),
                },
            ),
            // Quitting: save the project tree for the next open (P-06: the folder's
            // workspace saves when dropped, which a quit does not otherwise do) and let the
            // index finish writing its cache entries.
            cx.on_app_quit(|this: &mut Self, _| {
                this.index_quit();
                this.macro_quit();
                let fs = this.fs.take();
                drop(fs);
                async {}
            }),
            // Another window may have trusted or revoked this folder (ADR 0135).
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.reload_trust(cx);
                    this.git_window_activated();
                    // Open files changed while the window was away (VSC-08): stamps only,
                    // off the UI thread.
                    this.editors
                        .update(cx, |e, cx| e.recheck_on_focus(window, cx));
                    // The tree too, for what the watcher missed (a watch limit, a remounted
                    // folder; ADR 1150): one `stat` unless watching is limited.
                    if let Some(fs) = &this.fs {
                        fs.rescan();
                    }
                }
            }),
            // Light/dark follows the OS when the theme setting is System (B-07, ADR 0452).
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::design::system_appearance_changed(window, cx)
            }),
        ];

        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| this.confirm_close(false, window, cx))
                .unwrap_or(true)
        });

        let mut this = Self {
            root: None,
            project_name: SharedString::new_static(""),
            tree: None,
            git,
            aux: None,
            session: session_flow::SessionUi::default(),
            index,
            hex,
            fetch: fetch_flow::FetchUi::default(),
            warm: warm_flow::WarmUi::new(cx),
            lint: lint_flow::LintUi::new(),
            phoenix,
            format: format_flow::FormatUi::default(),
            file_tree,
            outline,
            app: app_flow::AppUi::default(),
            search: None,
            editors,
            status,
            picker: None,
            nav_visible: true,
            nav_tab: NavTab::Files,
            debug_split: cx.new(|_| gpui_kit::component::ResizableState::default()),
            file_items: Arc::from(Vec::new()),
            file_cands: Arc::new(ide_search::Candidates::new()),
            walk_ms: 0.0,
            services,
            trust,
            trust_ui: TrustUi::default(),
            toolchain_ui: Default::default(),
            new_project_ui: Default::default(),
            generators_ui: Default::default(),
            refactor_ui: Default::default(),
            suspect_ui: Default::default(),
            leave: Default::default(),
            lsp_ui,
            tests_ui,
            runtime,
            terminal,
            macro_ui: Default::default(),
            iterate,
            debug,
            live,
            prefetch,
            ttw: TtwState::default(),
            probe_doc: None,
            tasks: Vec::new(),
            fs: None,
            fs_task: None,
            file_items_task: None,
            op_sub: None,
            name_op: None,
            trash: trash_flow::TrashUi::new(),
            first_render: true,
            drawn_aux: None,
            late_focus_check: None,
            undrawn_focus: None,
            dialog_refocus: false,
            window: window.window_handle(),
            focus: cx.focus_handle(),
            _subs: subs,
        };
        // Focus the workspace so its key bindings (Ctrl+P, Ctrl+Shift+P, ...) work before any
        // file is open; a restored file takes focus when it is drawn.
        window.focus(&this.focus.clone(), cx);
        if let Some(rx) = recovery {
            this.await_recovery(rx, window, cx);
        }
        cx.defer_in(window, |this, window, cx| {
            this.offer_trust_store_reset(window, cx)
        });
        this.session.startup = Some(startup.session);
        this.format_init(cx);
        this.lint_init(cx);
        this.debug_launch_init(cx);
        this.start_journey_probe(window, cx);
        match startup.folder {
            Some(p) => this.open_folder(p, window, cx),
            None => {
                // No folder: nothing is resolved or run (status shows no toolchain).
                // Let the window appear first, then ask.
                cx.defer_in(window, |this, window, cx| {
                    this.prompt_open_folder(window, cx)
                });
            }
        }
        this
    }

    fn prompt_open_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.open_folder_asking(crate::paths::canonical(&path), None, None, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Open `root` as the project: walk it off-thread, then build the outline.
    pub fn open_folder(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        log::info!("opening folder {}", root.display());
        self.ttw = TtwState::default();
        self.probe_doc = None;
        let mut pf = self.prefetch.take().filter(|p| p.root == root);
        let tests = pf.as_mut().and_then(|p| p.tests.take());
        self.tests_open(root.clone(), tests, cx);
        // The previous folder's run ends with it, and so do its warm-up and fetch panel.
        self.runtime_shutdown(cx);
        self.terminal_folder_closed(cx);
        self.iterate_folder_closed(cx);
        self.warm_open(cx);
        self.lint_open(cx);
        self.fetch_reset();
        self.generators_folder_closed();
        self.refactor_ui = Default::default();
        self.suspect_ui = Default::default();
        // First: `open` resets the services, and restoring below hands them the probe file.
        let toolchain = pf.as_mut().and_then(|p| p.toolchain.take());
        let token = match pf.as_mut() {
            Some(p) => p.token.take(),
            None => crate::trust::lock(&self.trust).get(&root),
        };
        self.trust_ui = TrustUi::for_folder(&root, token.as_ref());
        self.toolchain_project_changed(cx);
        log::info!(
            "folder is {}",
            if token.is_some() {
                "trusted"
            } else {
                "not trusted: restricted mode, nothing in it runs"
            }
        );
        self.status
            .update(cx, |s, cx| s.set_toolchain(Toolchain::Checking, cx));
        let services_root = root.clone();
        let services_token = token.clone();
        self.services.update(cx, |s, cx| {
            s.open(services_root, services_token, toolchain, cx)
        });
        let (tabs, active) = pf
            .as_mut()
            .map(|p| (std::mem::take(&mut p.tabs), p.active.take()))
            .unwrap_or_default();
        // The startup session belongs to the startup folder only (B-06).
        let saved = self
            .session
            .startup
            .take()
            .filter(|s| s.folder.as_ref() == Some(&root));
        let restore_later = pf.is_none() && saved.is_none();
        let layout = saved.as_ref().map(|s| s.layout.clone()).unwrap_or_default();
        let mut entries = Vec::new();
        // The saved groups only for the saved tabs: files named on the command line replace
        // them (B-06), and the layout would show those half-placed (ADR 0953).
        let mut groups_layout = String::new();
        if let Some(s) = saved {
            if session_flow::groups_apply(&s.tabs, &root, &tabs) {
                entries = s.entries;
                groups_layout = layout.clone();
            }
            let goto = s.goto.clone();
            self.editors.update(cx, |e, _| {
                e.set_restore_views(s.views);
                // A command line's `file:line:col` (ZED-32): placed once the tab is open.
                if let Some((p, line, col)) = goto {
                    e.jump_when_opened(p, ide_lsp::TextPos { line, col });
                }
            });
        }
        self.editors
            .update(cx, |e, _| e.set_root(Some(root.clone())));
        if tabs.is_empty() {
            self.ttw.file_drawn = true;
        } else {
            log::info!("restoring {} tab(s)", tabs.len());
            let file = pf.as_mut().and_then(|p| p.file.take());
            let shown = self.editors.update(cx, |e, cx| {
                // Before the files load: the first frame has the groups (B-08).
                e.set_restore_groups(&groups_layout, entries);
                e.restore(tabs, active, file, window, cx)
            });
            if let Some((path, text)) = shown {
                self.restored_active(path, text, cx);
            }
        }
        self.project_name = SharedString::from(
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.display().to_string()),
        );
        self.root = Some(root.clone());
        self.debug_folder_changed(cx);
        self.tree = None;
        // Through close_aux so keyboard focus moves to the editor or the workspace when
        // the view that held it goes away (ADR 0623).
        self.close_aux(window, cx);
        self.macro_folder_changed(window, cx);
        self.terminal_context_changed(cx);
        self.apply_layout(&layout, cx);
        if restore_later {
            self.restore_saved(root.clone(), window, cx);
        }
        self.git_open(root.clone(), cx);
        self.index_reset(cx);
        self.phoenix_reset();
        self.app_reset();
        self.file_items = Arc::from(Vec::new());
        self.file_cands = Arc::new(ide_search::Candidates::new());
        let name = self.project_name.clone();
        self.status.update(cx, |s, cx| s.set_project(name, cx));
        self.refresh_trust_badge(cx);
        self.editors
            .update(cx, |e, _| e.set_root(Some(root.clone())));
        self.outline.update(cx, |o, cx| o.clear(window, cx));
        self.update_title(window, cx);
        cx.notify();

        let walk_rx = pf.as_mut().and_then(|p| p.walk.take());
        let fs_rx = pf.as_mut().and_then(|p| p.fs.take());
        self.tasks.retain(|_| false);
        self.close_fs(cx);
        match (walk_rx, fs_rx) {
            (Some(walk_rx), Some(fs_rx)) => {
                // Usually the prefetched walk is done by now: the tree goes into the first
                // frame.
                if let Ok(walked) = walk_rx.try_recv() {
                    self.walked(walked, window, cx);
                } else {
                    let task = cx.spawn_in(window, async move |this, cx| {
                        let walked = cx
                            .background_executor()
                            .spawn(async move { walk_rx.recv().ok() })
                            .await;
                        if let Some(walked) = walked {
                            this.update_in(cx, |this, window, cx| this.walked(walked, window, cx))
                                .ok();
                        }
                    });
                    self.tasks.push(task);
                }
                let task = cx.spawn_in(window, async move |this, cx| {
                    let h = cx
                        .background_executor()
                        .spawn(async move { fs_rx.recv().ok() })
                        .await;
                    if let Some((h, early)) = h {
                        this.update_in(cx, |this, window, cx| this.adopt_fs(h, early, window, cx))
                            .ok();
                    }
                });
                self.tasks.push(task);
            }
            _ => {
                // The workspace's first tree arrives through its events (`fs_event`).
                let h = crate::fsws::open(&root);
                self.adopt_fs(h, Vec::new(), window, cx);
            }
        }
        self.save_session(cx);
    }

    /// Drops the previous folder's workspace off the UI thread (its drop joins its thread).
    fn close_fs(&mut self, cx: &mut Context<Self>) {
        self.fs_task = None;
        if let Some(fs) = self.fs.take() {
            cx.background_executor()
                .spawn(async move { drop(fs) })
                .detach();
        }
    }

    /// Takes over the folder's workspace: handles `early` events, then drains its events
    /// each time its thread wakes us.
    fn adopt_fs(
        &mut self,
        h: crate::fsws::FsHandle,
        early: Vec<WorkspaceEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::fsws::FsHandle {
            ws,
            wake,
            opened,
            root,
        } = h;
        if self.root.as_ref() != Some(&root) {
            cx.background_executor()
                .spawn(async move { drop(ws) })
                .detach();
            return;
        }
        self.fs = Some(ws);
        self.sync_keep_watching(cx);
        for ev in early {
            self.fs_event(ev, opened, window, cx);
        }
        self.drain_fs(opened, window, cx);
        self.fs_task = Some(cx.spawn_in(window, async move |this, cx| {
            while wake.recv().await.is_ok() {
                if this
                    .update_in(cx, |this, window, cx| this.drain_fs(opened, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    fn drain_fs(&mut self, opened: Instant, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(ev) = self.fs.as_ref().and_then(FsWorkspace::try_recv) {
            self.fs_event(ev, opened, window, cx);
        }
    }

    fn fs_event(
        &mut self,
        ev: WorkspaceEvent,
        opened: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match ev {
            WorkspaceEvent::Tree(tree) if self.tree.is_none() => {
                let ms = opened.elapsed().as_secs_f64() * 1000.0;
                log::info!(
                    "first tree: {:?} in {ms:.2} ms",
                    self.fs.as_ref().and_then(FsWorkspace::outcome)
                );
                self.walked((Ok(tree), ms), window, cx);
            }
            WorkspaceEvent::Tree(tree) => self.tree_updated(tree, cx),
            WorkspaceEvent::Changes(batch) => self.disk_changed(batch, window, cx),
            WorkspaceEvent::Warning(w) => {
                log::warn!("files: {w}");
                self.status.update(cx, |s, cx| s.notice(w.into(), cx));
            }
            WorkspaceEvent::Watching(limit) => {
                match limit {
                    Some(l) => log::warn!("files: {l}; rechecking on focus instead"),
                    None => log::info!("files: every folder is watched again"),
                }
                self.status.update(cx, |s, cx| {
                    s.set_watching(limit, cx);
                    if limit.is_some() {
                        s.notice(
                            "File watching is limited: changes in some folders show when the \
                             window regains focus"
                                .into(),
                            cx,
                        );
                    }
                });
            }
        }
    }

    /// The "File watching limited" item: how to raise the limit, with the command copied
    /// (ADR 1150). Iridis never changes system settings itself.
    fn watching_clicked(&mut self, cx: &mut Context<Self>) {
        use ide_fs::watch::WatchLimit;
        let Some(limit) = self.status.read(cx).watching() else {
            return;
        };
        let (msg, command) = match limit {
            WatchLimit::Watches => (
                "Linux's file watch limit per user is reached. Copied a command that raises \
                 it; add the setting to /etc/sysctl.d to keep it",
                Some("sudo sysctl fs.inotify.max_user_watches=524288"),
            ),
            WatchLimit::Instances => (
                "Linux's file watcher limit per user is reached (other apps hold watchers). \
                 Copied a command that raises it; add the setting to /etc/sysctl.d to keep it",
                Some("sudo sysctl fs.inotify.max_user_instances=1024"),
            ),
            WatchLimit::OpenFiles => (
                "Iridis has too many files open to watch the folder. Raise the open-file \
                 limit (ulimit -n) and open the folder again",
                None,
            ),
        };
        if let Some(c) = command {
            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(c.to_owned()));
        }
        self.status
            .update(cx, |s, cx| s.notice_long(SharedString::new_static(msg), cx));
        if let Some(fs) = &self.fs {
            fs.rescan();
        }
    }

    /// A later snapshot of the open folder (files added, removed, renamed, a folder
    /// loaded): the navigator keeps its state; quick-open's list is rebuilt off-thread.
    fn tree_updated(&mut self, tree: Arc<ProjectTree>, cx: &mut Context<Self>) {
        self.file_tree
            .update(cx, |t, cx| t.set_tree(tree.clone(), cx));
        self.tree = Some(tree.clone());
        // Before the batch that follows this snapshot (C-09 step 4).
        self.git_tree(&tree, cx);
        self.rebuild_file_items(tree, cx);
    }

    /// The SEARCH tab's panel, created on first use with the current tree.
    fn ensure_search(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<crate::search_panel::SearchPanel> {
        use crate::search_panel::{SearchEvent, SearchPanel};
        if let Some((s, _)) = &self.search {
            return s.clone();
        }
        let editors = self.editors.clone();
        let panel = cx.new(|cx| SearchPanel::new(editors, window, cx));
        if let (Some(tree), Some(root)) = (self.tree.clone(), self.root.clone()) {
            panel.update(cx, |p, _| p.set_tree(tree, root));
        }
        let sub = cx.subscribe_in(
            &panel,
            window,
            |this, _, ev: &SearchEvent, window, cx| match ev {
                SearchEvent::Open(path, line) => {
                    this.open_file(path.clone(), Some(*line), window, cx)
                }
                SearchEvent::Notice(msg) => {
                    this.status.update(cx, |s, cx| s.notice(msg.clone(), cx))
                }
            },
        );
        self.search = Some((panel.clone(), sub));
        panel
    }

    fn rebuild_file_items(&mut self, tree: Arc<ProjectTree>, cx: &mut Context<Self>) {
        if let (Some(root), Some((search, _))) = (self.root.clone(), &self.search) {
            let t = tree.clone();
            search.update(cx, |p, _| p.set_tree(t, root));
        }
        let task = cx.spawn(async move |this, cx| {
            let items = cx
                .background_executor()
                .spawn(async move {
                    // Shared without a copy on the UI thread (the picker takes `Arc`s).
                    let (items, cands) = file_items(&tree);
                    (Arc::<[PickerItem]>::from(items), Arc::new(cands))
                })
                .await;
            this.update(cx, |this, _| {
                (this.file_items, this.file_cands) = items;
            })
            .ok();
        });
        self.file_items_task = Some(task);
    }

    /// Files changed on disk: re-probe triggers, open documents (reload / conflict /
    /// moved / deleted). The Application view follows the workspace index's rebuild.
    fn disk_changed(&mut self, batch: FsBatch, window: &mut Window, cx: &mut Context<Self>) {
        self.git_disk_changed(&batch);
        self.index_disk_changed(&batch);
        self.phoenix_disk_changed(&batch, cx);
        for c in &batch.changes {
            for p in c.paths() {
                self.hex_file_changed(p, cx);
            }
        }
        self.tests_disk_changed(&batch, cx);
        let services = self.services.clone();
        services.update(cx, |s, cx| {
            for c in &batch.changes {
                for p in c.paths() {
                    s.file_changed(p, cx);
                }
            }
            for r in &batch.rescan {
                s.file_changed(&r.join("mix.exs"), cx);
            }
        });
        self.editors
            .update(cx, |e, cx| e.on_disk_changes(&batch, window, cx));
    }

    /// Open documents are reported even under unloaded folders (`deps/`).
    fn sync_keep_watching(&mut self, cx: &mut Context<Self>) {
        if let Some(fs) = &self.fs {
            fs.keep_watching(self.editors.read(cx).session_tabs().0);
        }
    }

    fn walked(&mut self, (result, walk_ms): Walked, window: &mut Window, cx: &mut Context<Self>) {
        if self.tree.is_some() {
            return; // a later snapshot from the workspace got here first
        }
        match result {
            Ok(tree) => {
                log::info!(
                    "walked {} entries ({} files) in {walk_ms:.1} ms{}",
                    tree.len(),
                    tree.file_count(),
                    if tree.truncated() { " (truncated)" } else { "" }
                );
                self.walk_ms = walk_ms;
                perf::mark(Phase::ProjectWalked);
                self.sweep_temp_files(&tree, cx);
                self.set_tree(tree, window, cx);
                self.index_after_first_tree(cx);
            }
            Err(e) => {
                let root = self.root.as_deref().unwrap_or(std::path::Path::new(""));
                log::warn!("could not read {}: {e}", root.display());
                self.status.update(cx, |s, cx| {
                    s.notice(format!("Could not open folder: {e}").into(), cx)
                });
            }
        }
    }

    /// The restored active file is in its tab and focused (`EditorsEvent::RestoredDrawn`
    /// follows once it is drawn).
    fn restored_active(&mut self, path: PathBuf, text: SharedString, cx: &mut Context<Self>) {
        if !text.is_empty() {
            self.probe_doc = Some((path, text));
            self.offer_probe_doc(cx);
        }
    }

    /// `ttw.s1`: the first frame with both the tree and the restored file.
    fn maybe_ttw_s1(&mut self, cx: &mut Context<Self>) {
        if self.ttw.s1_marked || !self.ttw.tree_drawn || !self.ttw.file_drawn {
            return;
        }
        self.ttw.s1_marked = true;
        perf::reached(Phase::FileVisible, cx);
        // A settings file this build cannot read is never overwritten (JB-05): say so once.
        if let Some(msg) = crate::settings::Settings::unreadable_notice() {
            log::warn!("{msg}");
            self.status.update(cx, |s, cx| s.notice(msg.into(), cx));
        }
        if crate::whats_new::pending() {
            cx.notify();
        }
        // After the first screen, never before it (P-06).
        self.index_start(cx);
        if crate::perf_edit::active() {
            crate::perf_edit::start(self.editors.clone(), self.window, cx);
        }
        if let Some(n) = perf::groups() {
            // Deferred: this runs inside the window's frame callback.
            let (editors, window) = (self.editors.clone(), self.window);
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        editors.update(cx, |e, cx| e.perf_ensure_groups(n, window, cx))
                    })
                    .ok();
            });
        }
        self.macro_driver_start(cx);
        self.log_flood_start(cx);
    }

    /// Hands the restored active file to the services once the workspace index names the
    /// project's modules (the `ttw.s3` probe asks for a call to one of them).
    fn offer_probe_doc(&mut self, cx: &mut Context<Self>) {
        let Some(modules) = self.app_module_names() else {
            return;
        };
        let Some((path, text)) = self.probe_doc.take() else {
            return;
        };
        self.services
            .update(cx, |s, _| s.set_probe_document(&path, &text, &modules));
    }

    fn set_tree(&mut self, tree: Arc<ProjectTree>, _window: &mut Window, cx: &mut Context<Self>) {
        self.file_tree
            .update(cx, |t, cx| t.set_tree(tree.clone(), cx));
        self.rebuild_file_items(tree.clone(), cx);
        self.tree = Some(tree.clone());
        self.git_tree(&tree, cx);
        // `render` marks `workspace.restored` after the frame showing the tree.
        cx.notify();
    }

    /// `ttw.s2`: the Application view shows the workspace index (symbol search and go to
    /// module read the same index) and the test tree is discovered (ADR 0420).
    pub(super) fn maybe_ttw_s2(&mut self, cx: &mut Context<Self>) {
        if self.ttw.s2_marked || !self.ttw.outline_ready || !self.ttw.tests_ready {
            return;
        }
        self.ttw.s2_marked = true;
        perf::reached(Phase::SyntacticIndexReady, cx);
    }

    /// Waits (off the UI thread) for the startup recovery triage, then offers what it found.
    fn await_recovery(
        &mut self,
        rx: std::sync::mpsc::Receiver<Vec<crate::recovery::Offer>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let offers = cx
                .background_executor()
                .spawn(async move { rx.recv().unwrap_or_default() })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.offer_recovery(offers, false, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// "Restore Unsaved Changes…": re-reads the snapshots put off earlier.
    fn restore_unsaved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let offers = cx
                .background_executor()
                .spawn(async move { crate::recovery::held() })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.offer_recovery(offers, true, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// The recovery dialog (G7): unsaved text from a session that ended without saving.
    /// Restore / Discard act on every listed file; Decide Later (or Escape) keeps them.
    fn offer_recovery(
        &mut self,
        offers: Vec<crate::recovery::Offer>,
        asked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        use gpui_kit::component::dialog::DialogFooter;
        if offers.is_empty() {
            if asked {
                self.status.update(cx, |s, cx| {
                    s.notice("No unsaved changes to restore".into(), cx)
                });
            }
            return;
        }
        log::info!("recovery: offering {} file(s)", offers.len());
        let rows: Rc<Vec<(SharedString, SharedString, bool)>> = Rc::new(
            offers
                .iter()
                .map(|o| {
                    let path = o.rec.path.as_deref().unwrap_or(std::path::Path::new(""));
                    let shown = self
                        .root
                        .as_deref()
                        .and_then(|r| path.strip_prefix(r).ok())
                        .unwrap_or(path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let lines = o.rec.text.lines().count();
                    let mut detail = format!("{lines} lines");
                    let warn = o.missing || o.disk_changed;
                    if o.missing {
                        detail.push_str(" · the file was deleted since");
                    } else if o.disk_changed {
                        detail.push_str(" · the file changed on disk since");
                    }
                    // Several sessions left text for this file (ADR 1181): the newest is
                    // offered, the others wait for the next start or Restore Unsaved Changes….
                    match o.older {
                        0 => {}
                        1 => detail.push_str(" · 1 older version kept for later"),
                        n => detail.push_str(&format!(" · {n} older versions kept for later")),
                    }
                    (SharedString::from(shown), SharedString::from(detail), warn)
                })
                .collect(),
        );
        let recs: Rc<Vec<ide_doc::Recovered>> =
            Rc::new(offers.into_iter().map(|o| o.rec).collect());
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog: Dialog, _, cx| {
            let theme = cx.theme();
            let (muted, warn_color, mono) = (
                theme.muted_foreground,
                theme.warning,
                theme.mono_font_family.clone(),
            );
            let list = rows.iter().map(|(path, detail, warn)| {
                div()
                    .flex()
                    .flex_col()
                    .py_1()
                    .child(
                        div()
                            .text_ui()
                            .font_family(mono.clone())
                            .child(path.clone()),
                    )
                    .child(
                        div()
                            .text_small()
                            .text_color(if *warn { warn_color } else { muted })
                            .child(detail.clone()),
                    )
            });
            let restore = {
                let (weak, recs) = (weak.clone(), recs.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    let recs = recs.clone();
                    weak.update(cx, |this, cx| {
                        this.editors.update(cx, |e, cx| {
                            for rec in recs.iter() {
                                e.restore_recovered(rec.clone(), window, cx);
                            }
                        })
                    })
                    .ok();
                }
            };
            let discard = {
                let recs = recs.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    window.close_dialog(cx);
                    for rec in recs.iter() {
                        if let Err(e) = rec.discard() {
                            log::warn!("recovery: discard {}: {e}", rec.file.display());
                        }
                    }
                    log::info!("recovery: {} snapshot(s) discarded by the user", recs.len());
                }
            };
            let count = rows.len();
            dialog
                .title(if count == 1 {
                    "Restore unsaved changes?".to_owned()
                } else {
                    format!("Restore unsaved changes to {count} files?")
                })
                .w(size::DIALOG_SM)
                .close_button(false)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(div().text_ui().text_color(muted).child(
                            "Iridis closed without saving these files. Restore puts the \
                             unsaved text back in the editor (not saved yet; Undo returns to \
                             the file on disk).",
                        ))
                        .child(div().flex().flex_col().children(list)),
                )
                .footer(
                    DialogFooter::new()
                        .child(
                            Button::new("recovery-discard")
                                .label("Discard")
                                .ghost()
                                .on_click(discard),
                        )
                        .child(
                            Button::new("recovery-later")
                                .label("Decide Later")
                                .outline()
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("recovery-restore")
                                .label("Restore")
                                .primary()
                                .on_click(restore),
                        ),
                )
        });
    }

    pub(crate) fn open_file(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.aux = None;
        self.editors
            .update(cx, |e, cx| e.open(path, line, window, cx));
    }

    /// Back from a diff view to the editors.
    fn close_aux(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.aux.take().is_some() {
            self.editors.update(cx, |e, cx| e.focus_active(window, cx));
            if self.editors.read(cx).is_empty() {
                window.focus(&self.focus.clone(), cx);
            }
            cx.notify();
        }
    }

    /// After the editor area's view changed: if the keyboard focus was left on a view no
    /// longer drawn (or nowhere), it goes to what the editor area shows now: its view, the
    /// active editor, or the workspace (ADRs 0623, 1231). `before`: what had focus when the
    /// change was drawn. A handle focused since (a file just opened from Go to File, not
    /// drawn yet) keeps it.
    fn refocus_if_lost(
        &mut self,
        before: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = window.focused(cx);
        let lost = focus_lost(
            before.as_ref(),
            now.as_ref().map(|f| (f, f.is_rendered(window))),
        );
        if lost {
            log::debug!("focus: left on a view no longer drawn; back to the editor area");
            self.focus_editor_area(window, cx);
        } else if now.is_some_and(|f| !f.is_rendered(window)) {
            // A handle focused since: trusted to be drawn by the next frame, whose render
            // checks it once that frame is drawn (ADR 1264).
            cx.notify();
        }
    }

    /// The keyboard is on `seen`, which is not drawn: checked again once the next frame is
    /// drawn, and if it is still not drawn (an editor behind a view in the editor area, a
    /// view torn down between frames), focus goes to what the editor area shows (ADR 1264).
    /// A handle focused meanwhile is left alone (its own check follows).
    fn recheck_undrawn_focus(
        &mut self,
        seen: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.undrawn_focus.as_ref() == Some(&seen) {
            return;
        }
        self.undrawn_focus = Some(seen.clone());
        let weak = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            weak.update(cx, |this, cx| {
                this.undrawn_focus = None;
                let now = window.focused(cx);
                let lost =
                    undrawn_focus_lost(&seen, now.as_ref().map(|f| (f, f.is_rendered(window))));
                if !lost {
                    return;
                }
                log::debug!("focus: on a view that was not drawn; back to the editor area");
                this.focus_editor_area(window, cx);
                // The editor area's own handle is the one not drawn (an editor in a hidden
                // group): the workspace takes the keyboard, so shortcuts still work.
                if window.focused(cx).as_ref() == Some(&seen) {
                    window.focus(&this.focus.clone(), cx);
                }
            })
            .ok();
        });
    }

    /// Escape in a sidebar or dock panel (ADR 1020): the keyboard goes back to what the
    /// editor area shows, the active editor or the view over it (Phoenix, the runtime, a
    /// diff…), or to the window when nothing is open.
    fn focus_editor_area(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let aux = self.aux.as_ref().and_then(|a| a.focus_handle(cx));
        match aux {
            Some(f) => window.focus(&f, cx),
            None if !self.editors.read(cx).is_empty() => {
                self.editors.update(cx, |e, cx| e.focus_active(window, cx))
            }
            None => window.focus(&self.focus.clone(), cx),
        }
        cx.notify();
    }

    /// The keyboard into the navigator's `tab`, as a click on its icon or its Show command
    /// does (ADR 1044).
    fn focus_nav(&mut self, tab: NavTab, window: &mut Window, cx: &mut Context<Self>) {
        match tab {
            NavTab::Files => {
                let f = self.file_tree.read(cx).focus_handle().clone();
                window.focus(&f, cx);
            }
            NavTab::Outline => {
                let f = self.outline.read(cx).focus_handle().clone();
                window.focus(&f, cx);
            }
            NavTab::Search => {
                if let Some((s, _)) = &self.search {
                    crate::search_panel::SearchPanel::focus(&s.clone(), window, cx);
                }
            }
            NavTab::Tests => {
                let f = self.tests_ui.nav.focus_handle(cx);
                window.focus(&f, cx);
            }
            NavTab::Changes => {
                let f = self.git.changes.focus_handle(cx);
                window.focus(&f, cx);
            }
            NavTab::Packages => self.hex.panel.update(cx, |p, cx| p.focus(window, cx)),
        }
    }

    /// Shows a navigator tab.
    fn show_nav(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        self.nav_visible = true;
        self.nav_tab = tab;
        self.save_session(cx);
        cx.notify();
    }

    /// Selects `path` in the Files navigator.
    fn reveal_in_files(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.show_nav(NavTab::Files, cx);
        self.file_tree.update(cx, |t, cx| t.reveal(&path, cx));
        let f = self.file_tree.read(cx).focus_handle().clone();
        window.focus(&f, cx);
    }

    /// The Files context menu (B-06). The entry is already selected, so the file commands
    /// act on it as their keyboard shortcuts do.
    fn file_menu(
        &mut self,
        cmd: crate::file_tree::MenuCommand,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::file_tree::MenuCommand as M;
        match cmd {
            M::NewFile => self.ask_name(file_ops::NameOp::NewFile, window, cx),
            M::NewFolder => self.ask_name(file_ops::NameOp::NewFolder, window, cx),
            M::Rename => self.ask_name(file_ops::NameOp::Rename, window, cx),
            M::Delete => self.trash_entry(window, cx),
            M::DeletePermanently => self.ask_delete(window, cx),
            M::RevealInFileManager => cx.reveal_path(&path),
            M::CopyPath => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
                self.status
                    .update(cx, |s, cx| s.notice("Path copied".into(), cx));
            }
            M::CopyRelativePath => {
                let rel = self.rel_display(&path);
                cx.write_to_clipboard(ClipboardItem::new_string(rel.to_string()));
                self.status
                    .update(cx, |s, cx| s.notice("Relative path copied".into(), cx));
            }
            M::OpenChanges => self.git_open_diff(
                path,
                crate::git_ui::changes::DiffKind::Unstaged,
                None,
                window,
                cx,
            ),
            M::GenerateLiveView => self.open_generate(
                Some(ide_mix::generators::Generator::Live),
                Some(path),
                window,
                cx,
            ),
            M::GenerateMigration => self.open_generate(
                Some(ide_mix::generators::Generator::Migration),
                Some(path),
                window,
                cx,
            ),
            M::Generate => self.open_generate(None, Some(path), window, cx),
        }
    }

    fn sync_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (path, lang, state) = match self.editors.read(cx).active() {
            Some(t) => (
                t.display_path.clone(),
                SharedString::new_static(t.lang.label),
                Some(t.state.clone()),
            ),
            None => (
                SharedString::new_static(""),
                SharedString::new_static(""),
                None,
            ),
        };
        self.status
            .update(cx, |s, cx| s.set_active(path, lang, state, cx));
        self.update_title(window, cx);
        cx.notify();
    }

    fn update_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.editors.read(cx);
        let mut title = String::from("Iridis");
        if !self.project_name.is_empty() {
            title.push_str(" — ");
            title.push_str(&self.project_name);
        }
        if let Some(t) = editors.active() {
            title.push_str(" — ");
            title.push_str(&t.title);
            if t.dirty {
                title.push_str(" •");
            }
        }
        window.set_window_title(&title);
    }

    /// Ask about unsaved files, and about work that would end (ADR 1250), before closing.
    /// Returns whether the window may close now; otherwise it closes, or Iridis quits
    /// (`then_quit`), once the question is answered.
    pub(crate) fn confirm_close(
        &mut self,
        then_quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // One way of leaving at a time (ADR 1283): a repeat while one is counted or asked
        // about is dropped, the open question stays in front.
        let Some(token) = self.leave_begin(if then_quit { "quit" } else { "close" }, window, cx)
        else {
            return false;
        };
        // The session as it is at quit (B-06; synchronous, a few hundred bytes), and the
        // window's place (ZED-20, ADR 1157).
        self.write_session(true, cx);
        crate::window_fit::save(window.window_bounds());
        // Ctrl+S then quit: the save in flight finishes and is recorded first, so its file
        // is not left half-done and is not counted as unsaved (VSC-01).
        self.editors.update(cx, |e, cx| e.settle_saves_blocking(cx));
        let (work, sessions) = self.live_work(cx);
        if sessions.is_empty() {
            return self.close_question(token, then_quit, work, window, cx);
        }
        // Terminals are open: which of them run a command is looked at off the UI thread,
        // then the window closes or the question is asked.
        self.count_terminals_then(work, sessions, window, cx, move |this, work, window, cx| {
            if this.close_question(token, then_quit, work, window, cx) {
                this.close_now(then_quit, window, cx);
            }
        });
        false
    }

    /// Asks one question about unsaved files and the work that would end, if there is
    /// anything to ask; `true` when there is not (close now).
    fn close_question(
        &mut self,
        token: u64,
        then_quit: bool,
        work: refresh_flow::LiveWork,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let dirty = self.editors.update(cx, |e, _| e.dirty_count());
        // Tabs closed by a Move to Trash with unsaved text: never saved (that would bring
        // the file back), never dropped either: shutdown keeps their text for the next start
        // (ADR 1180). They are counted and named when the question is asked.
        let parked = self.editors.update(cx, |e, _| e.parked_dirty());
        // With recovery off their text cannot be kept: they are asked about like the rest.
        let can_keep = self.editors.read(cx).can_keep();
        let leaving = if then_quit {
            refresh_flow::Leaving::Quit
        } else {
            refresh_flow::Leaving::Close
        };
        let running = work.question(leaving);
        if dirty == 0 && (parked.is_empty() || can_keep) && running.is_none() {
            // Nothing unsaved in the tabs: drop the (clean) documents' snapshots, if any;
            // kept tabs' unsaved text is held, so there is nothing to ask.
            if !parked.is_empty() {
                log::info!(
                    "quit: {} kept tab(s) with unsaved text held for the next start",
                    parked.len()
                );
            }
            self.leave.end(token);
            self.shut_down(cx);
            return true;
        }
        let unsaved = (dirty > 0 || (!parked.is_empty() && !can_keep))
            .then(|| leave_flow::unsaved_text(dirty, &parked, can_keep));
        if let Some(running) = running {
            // One question for both (never two in a row).
            self.ask_close(
                token,
                then_quit,
                running,
                work.detail(),
                unsaved,
                window,
                cx,
            );
            return false;
        }
        let Some((msg, detail)) = unsaved else {
            self.leave.end(token);
            self.shut_down(cx);
            return true;
        };
        self.leave.stage(token, leave_flow::LeaveStage::Prompting);
        let answer = window.prompt(
            PromptLevel::Warning,
            &msg,
            Some(&detail),
            &["Save All", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let choice = answer.await.ok();
            this.update_in(cx, |this, window, cx| match choice {
                Some(0) => {
                    this.leave.end(token);
                    this.save_all_and_close(then_quit, window, cx);
                }
                Some(1) => {
                    this.leave.end(token);
                    this.shut_down(cx);
                    this.close_now(then_quit, window, cx);
                }
                _ => this.leave_stay(token),
            })
            .ok();
        })
        .detach();
        false
    }

    /// Save All, then close; a file that fails to save keeps the window open.
    fn save_all_and_close(&mut self, then_quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let failed = self.editors.update(cx, |e, cx| e.save_all_blocking(cx));
        if failed.is_empty() {
            self.shut_down(cx);
            self.close_now(then_quit, window, cx);
        } else {
            // Iridis stays: a quit from outside that waits is told no (ADR 1280).
            leave_flow::answer_os_quit(false);
            let detail = failed.join("\n");
            drop(window.prompt(
                PromptLevel::Critical,
                "Some files were not saved.",
                Some(&detail),
                &["OK"],
                cx,
            ));
        }
    }

    /// Saved, or the user chose to drop the tabs' edits: no recovery for them next start
    /// (kept tabs' text is held, ADR 1180); settings changes still queued are written.
    fn shut_down(&mut self, cx: &mut Context<Self>) {
        self.editors.update(cx, |e, _| e.shutdown());
        crate::settings::flush(SETTINGS_FLUSH);
    }

    /// Quits, or closes the window (the last one: Iridis quits too).
    fn close_now(&mut self, then_quit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if then_quit {
            leave_flow::quit_app(cx);
        } else {
            window.remove_window();
        }
    }

    fn open_picker(&mut self, mode: PickerMode, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((p, _)) = &self.picker
            && p.read(cx).mode() == mode
        {
            self.close_picker(window, cx);
            return;
        }
        let source = match mode {
            PickerMode::Files => {
                PickerSource::Quick(self.file_items.clone(), self.file_cands.clone())
            }
            PickerMode::Commands => {
                let trusted = self.trust_ui.trusted;
                let folder = self.root.is_some();
                PickerSource::Palette(
                    command_items(folder, trusted, cx),
                    actions::COMMANDS.iter().map(|c| c.aliases).collect(),
                )
            }
            PickerMode::Symbols => match self.index_symbol_items() {
                // Project and `deps/`, built with the index on its worker (P-06).
                Some((items, cands)) => PickerSource::Quick(items, cands),
                // Not built yet (it follows `ttw.s1` within tens of milliseconds).
                None => PickerSource::Quick(
                    Arc::from(Vec::new()),
                    Arc::new(ide_search::Candidates::new()),
                ),
            },
            // Built off the UI thread from the cursor (`refactor_flow`).
            PickerMode::Refactor => return,
            // Built from the targets (`live_flow`).
            PickerMode::EvalTarget => return,
            // Read from git off the UI thread (`git_ops_flow`).
            PickerMode::Branches | PickerMode::GitLog => return,
        };
        self.show_picker(mode, source, window, cx);
    }

    /// Shows the picker over `source`.
    fn show_picker(
        &mut self,
        mode: PickerMode,
        source: PickerSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picker = cx.new(|cx| Picker::new(mode, source, window, cx));
        let sub = cx.subscribe_in(
            &picker,
            window,
            move |this, _, ev: &PickerEvent, window, cx| match ev {
                PickerEvent::Dismiss => this.close_picker(window, cx),
                PickerEvent::Disabled(why) => {
                    // In a restricted folder the reason is trust: ask (ADR 0455).
                    if !matches!(
                        mode,
                        PickerMode::Refactor
                            | PickerMode::EvalTarget
                            | PickerMode::Branches
                            | PickerMode::GitLog
                    ) && !this.trust_ui.trusted
                        && this.root.is_some()
                    {
                        this.close_picker(window, cx);
                        this.needs_trust(cx);
                    } else {
                        let why = why.clone();
                        this.status.update(cx, |s, cx| s.notice(why, cx));
                    }
                }
                PickerEvent::Confirm(payload) => {
                    let payload = payload.clone();
                    this.close_picker(window, cx);
                    this.run_payload(payload, window, cx);
                }
            },
        );
        self.picker = Some((picker, sub));
        cx.notify();
    }

    fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.take().is_some() {
            let editors = self.editors.clone();
            editors.update(cx, |e, cx| e.focus_active(window, cx));
            if self.editors.read(cx).is_empty() {
                window.focus(&self.focus.clone(), cx);
            }
            cx.notify();
        }
    }

    fn run_payload(&mut self, payload: Payload, window: &mut Window, cx: &mut Context<Self>) {
        match payload {
            Payload::File(path) => self.open_file(path, None, window, cx),
            Payload::Symbol(path, line) => {
                self.open_file(path.to_path_buf(), Some(line), window, cx)
            }
            Payload::EvalTarget(i) => self.live_pick_target(i, window, cx),
            Payload::Git(pick) => self.git_pick(pick, window, cx),
            Payload::QuickFix(i) => self.suspect_pick(i, window, cx),
            Payload::Command(i) => {
                let action = (actions::COMMANDS[i].action)();
                // Dispatch from the workspace root so the handlers below see it regardless of
                // where focus went when the picker closed.
                window.focus(&self.focus.clone(), cx);
                window.dispatch_action(action, cx);
                // Then back to the editor, unless the command moved focus or opened a view
                // in the editor area: without this every palette command left the editor
                // deaf to the keyboard (F-03a, ADR 0623). Runs after the deferred dispatch.
                cx.defer_in(window, |this, window, cx| {
                    if this.aux.is_none() && this.focus.is_focused(window) {
                        this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                    }
                    // A dialog the command opened (Import from Neovim…, a confirmation)
                    // hands focus back to where the command was dispatched from, the
                    // workspace root, when it closes: the editor gets it then (ADR 0956).
                    this.dialog_refocus =
                        window.has_active_dialog(cx) && !this.editors.read(cx).is_empty();
                });
            }
        }
    }

    /// About's lines: version, startup marks, project and services (also the diagnostics
    /// archive's about.txt, F-05a).
    pub(crate) fn about_lines(&self, cx: &App) -> Vec<(SharedString, SharedString)> {
        let mut lines: Vec<(SharedString, SharedString)> = Vec::new();
        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        lines.push((
            "Version".into(),
            format!(
                "{} ({profile}, {})",
                env!("CARGO_PKG_VERSION"),
                std::env::consts::OS
            )
            .into(),
        ));
        for (label, ms) in perf::shown_marks() {
            let v = ms.map_or("—".to_owned(), |ms| format!("{ms:.0} ms"));
            lines.push((label.into(), v.into()));
        }
        if let Some(tree) = &self.tree {
            lines.push((
                "Project walk".into(),
                format!(
                    "{} entries, {} files in {:.1} ms",
                    tree.len(),
                    tree.file_count(),
                    self.walk_ms
                )
                .into(),
            ));
        }
        if let Some(r) = self.index_report() {
            lines.push(("Workspace index".into(), r.into()));
        }
        if let Some(r) = self.app_report(cx) {
            lines.push(("Application view".into(), r.into()));
        }
        if let Some(rss) = resident_memory_mib() {
            lines.push(("Memory (RSS)".into(), format!("{rss:.0} MiB").into()));
        }
        let tc = match self.status.read(cx).toolchain() {
            Toolchain::NoProject => "no folder open".to_owned(),
            Toolchain::Checking => "checking…".to_owned(),
            Toolchain::Unverified(s) => format!("{s} (read from files, not run)"),
            Toolchain::Done(ide_mix::toolchain::ElixirProbe::Found { path, version, otp }) => {
                format!(
                    "Elixir {version} (OTP {}) at {}",
                    otp.as_deref().unwrap_or("?"),
                    path.display()
                )
            }
            Toolchain::Done(ide_mix::toolchain::ElixirProbe::Broken { path, reason }) => {
                format!("{} — {reason}", path.display())
            }
            Toolchain::Done(ide_mix::toolchain::ElixirProbe::NotFound) => {
                "not found on PATH".to_owned()
            }
        };
        lines.push(("Elixir".into(), tc.into()));
        lines.extend(self.services.read(cx).about());
        let store = crate::trust::lock(&self.trust);
        if store.is_perf() {
            lines.push((
                "Trust store".into(),
                format!(
                    "throwaway ({}=1, perf runs only)",
                    crate::trust::ENV_TRUST_FOR_PERF
                )
                .into(),
            ));
        } else if let Some(p) = store.problem() {
            lines.push(("Trust store".into(), p.to_owned().into()));
        }
        drop(store);
        if let Some(p) = crate::logging::log_path() {
            lines.push(("Log file".into(), p.display().to_string().into()));
        }
        let since = match perf::launch_to_main_ms() {
            Some(ms) => format!(
                "measured from main() entry; the launcher started the process {ms:.0} ms before"
            ),
            None => "measured from main() entry; OS loader time not included".to_owned(),
        };
        lines.push(("Times".into(), since.into()));
        lines
    }

    fn show_about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lines = Rc::new(self.about_lines(cx));
        window.open_dialog(cx, move |dialog: Dialog, window, cx| {
            use gpui_kit::component::scroll::ScrollableElement as _;
            let muted = cx.theme().muted_foreground;
            let rows = lines.iter().map(|(k, v)| {
                div()
                    .flex()
                    .gap_3()
                    .text_ui()
                    .child(
                        div()
                            .w(ABOUT_LABEL_W)
                            .flex_none()
                            .text_color(muted)
                            .child(k.clone()),
                    )
                    // Long values (paths, the index report) wrap inside the dialog instead
                    // of running past its edge (ADR 1025).
                    .child(div().flex_1().min_w_0().child(v.clone()))
            });
            // Taller than a small window: the rows scroll, the title stays (ADR 1025).
            let max_h = (window.viewport_size().height - ABOUT_CHROME_H).max(ABOUT_MIN_H);
            dialog
                .title("About Iridis / Performance")
                .w(size::DIALOG)
                .child(
                    div()
                        .id("about-rows")
                        .max_h(max_h)
                        .overflow_y_scrollbar()
                        .child(div().flex().flex_col().gap_1().children(rows)),
                )
        });
    }

    fn render_nav(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        use crate::design::{self, icon, radius, size, space};
        let p = *design::colors(cx);
        // Icon tabs (ADR 0324, restyled in ADR 0453): six navigators do not fit as words in
        // the column. The active one is filled and its name follows; each has a tooltip.
        let tab = |id: &'static str,
                   icon_name: Icon,
                   label: &'static str,
                   which: NavTab,
                   active: NavTab,
                   cx: &mut Context<Self>| {
            let is_active = which == active;
            let (hover, fg, muted, sel) = (p.hover, p.text, p.text_muted, p.selected);
            div()
                .id(id)
                .size(size::ICON_BUTTON)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(radius::SM)
                .cursor_pointer()
                .text_color(if is_active { fg } else { muted })
                .when(is_active, move |d| d.bg(sel))
                .when(!is_active, move |d| {
                    d.hover(move |s| s.bg(hover).text_color(fg))
                })
                .child(icon_name.size(icon::MD))
                // Built on hover only, so the frame allocates nothing for it.
                .tooltip(move |window, cx| {
                    let text: SharedString = match label.split_once('|') {
                        Some((name, keys)) => {
                            format!("{name} ({})", crate::actions::shortcut_label(keys)).into()
                        }
                        None => label.into(),
                    };
                    gpui_kit::component::tooltip::Tooltip::new(text).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.nav_tab = which;
                    if which == NavTab::Search {
                        this.ensure_search(window, cx);
                    }
                    this.focus_nav(which, window, cx);
                    this.save_session(cx);
                    cx.notify();
                }))
        };
        let active = self.nav_tab;
        let content: AnyView = match active {
            NavTab::Files => self.file_tree.clone().into(),
            NavTab::Outline => self.outline.clone().into(),
            NavTab::Search => match &self.search {
                Some((s, _)) => s.clone().into(),
                None => self.file_tree.clone().into(),
            },
            NavTab::Tests => self.tests_ui.nav.clone().into(),
            NavTab::Changes => self.git.changes.clone().into(),
            NavTab::Packages => self.hex.panel.clone().into(),
        };
        let title = match active {
            NavTab::Files => "Files",
            NavTab::Outline => "Application",
            NavTab::Search => "Search",
            NavTab::Tests => "Tests",
            NavTab::Changes => "Changes",
            NavTab::Packages => "Packages",
        };
        use gpui_kit::assets::IconName as X;
        div()
            .key_context(actions::NAVIGATOR)
            .size_full()
            .flex()
            .flex_col()
            .bg(p.panel)
            .child(
                crate::design::ui::panel_header(cx)
                    .gap(space::S0_5)
                    .px(space::S1_5)
                    .child(tab(
                        "nav-files",
                        Icon::new(X::Files),
                        "Files|Ctrl+Shift+E",
                        NavTab::Files,
                        active,
                        cx,
                    ))
                    .child(tab(
                        "nav-outline",
                        Icon::new(IconName::Network),
                        "Application|Ctrl+Shift+A",
                        NavTab::Outline,
                        active,
                        cx,
                    ))
                    .child(tab(
                        "nav-search",
                        Icon::new(IconName::Search),
                        "Search|Ctrl+Shift+F",
                        NavTab::Search,
                        active,
                        cx,
                    ))
                    .child(tab(
                        "nav-tests",
                        Icon::new(X::FlaskConical),
                        "Tests",
                        NavTab::Tests,
                        active,
                        cx,
                    ))
                    .child(tab(
                        "nav-changes",
                        Icon::new(X::GitCompare),
                        "Changes|Ctrl+Shift+G",
                        NavTab::Changes,
                        active,
                        cx,
                    ))
                    .child(tab(
                        "nav-packages",
                        Icon::new(X::Package),
                        "Packages (hex.pm)",
                        NavTab::Packages,
                        active,
                        cx,
                    ))
                    .child(
                        div()
                            .pl(space::S2)
                            .flex_1()
                            .min_w_0()
                            .text_color(p.text)
                            .truncate()
                            .child(title),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::perf_edit::active() {
            crate::perf_edit::frame_started();
        }
        perf::diag_line(format_args!("render"));
        // The element holding keyboard focus went away without handing it on (one view in
        // the editor area replaced by another, a wizard closing): the window then had no
        // focus, so no shortcut reached the workspace (F-03a, ADR 0623).
        if window.focused(cx).is_none() {
            window.focus(&self.focus.clone(), cx);
        }
        // The keyboard on a handle the last frame did not draw: a handle just focused (drawn
        // by this frame), or one that will never be (an editor opened behind the fetch
        // panel): checked once this frame is drawn (ADR 1264).
        if let Some(f) = window.focused(cx).filter(|f| !f.is_rendered(window)) {
            self.recheck_undrawn_focus(f, window, cx);
        }
        // A palette command's dialog closed and gave focus back to the workspace root: the
        // editor takes it (ADR 0956). Checked here: the frame after a dialog closes renders
        // the workspace, and focus events do not reach an inactive window.
        if self.dialog_refocus {
            let dialog = window.has_active_dialog(cx);
            if back_to_editor(
                true,
                dialog,
                self.aux.is_some(),
                self.focus.is_focused(window),
            ) {
                self.editors.update(cx, |e, cx| e.focus_active(window, cx));
            }
            if !dialog {
                self.dialog_refocus = false;
            }
        }
        // A replaced view can keep its focus handle alive (the workspace owns many of
        // them) while it is no longer drawn: check after the frame that shows the new one.
        let aux_now = self.aux.as_ref().map(Aux::entity_id);
        if aux_now != self.drawn_aux {
            self.drawn_aux = aux_now;
            let before = window.focused(cx);
            if aux_now.is_none() && crate::journey::late_focus_check() {
                // Journeys only: the check also runs when the next file becomes active,
                // before it is drawn (the order a loaded host can give it).
                self.late_focus_check = Some(before.clone());
            }
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                weak.update(cx, |this, cx| this.refocus_if_lost(before, window, cx))
                    .ok();
            });
        }
        self.schedule_trust_dialog(window, cx);
        if self.first_render {
            self.first_render = false;
            window.on_next_frame(perf::first_frame);
            if crate::whats_new::pending() {
                // One more render after the first frame, to ask again (the welcome page has
                // nothing else that renders twice).
                let weak = cx.entity().downgrade();
                window.on_next_frame(move |_, cx| {
                    weak.update(cx, |_, cx| cx.notify()).ok();
                });
            }
        } else if crate::whats_new::pending() {
            // The first-run sheet waits for the first screen: the welcome page, or the
            // project with its restored file (`ttw.s1`), so it never delays either (ADR 0634).
            let first_screen = self.root.is_none() || self.ttw.s1_marked;
            self.maybe_whats_new(first_screen, window, cx);
        }
        // After the frame drawing the project tree (registered while rendering, so the
        // callback runs once this frame is drawn).
        if self.tree.is_some() && !self.ttw.tree_drawn && !self.ttw.tree_pending {
            self.ttw.tree_pending = true;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                perf::reached(Phase::WorkspaceRestored, cx);
                weak.update(cx, |this, cx| {
                    this.ttw.tree_drawn = true;
                    this.maybe_ttw_s1(cx);
                })
                .ok();
            });
        }
        let theme = cx.theme();
        let (bg, fg, font) = (
            theme.background,
            theme.foreground,
            theme.font_family.clone(),
        );
        let center: AnyElement = match &self.aux {
            Some(Aux::Diff { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Package { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Remove { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Runtime { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Toolchain { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Fetch { view }) => view.clone().into_any_element(),
            Some(Aux::NewProject { view }) => view.clone().into_any_element(),
            Some(Aux::Generate { view }) => view.clone().into_any_element(),
            Some(Aux::Refactor { view }) => view.clone().into_any_element(),
            Some(Aux::Diagnostics { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Phoenix { view }) => view.clone().into_any_element(),
            Some(Aux::FixPreview { view, .. }) => view.clone().into_any_element(),
            Some(Aux::Readable { view, title, .. }) => {
                let (view, title) = (view.clone(), title.clone());
                self.render_readable_aux(&view, &title, cx)
            }
            None => match self.macro_ui.panel() {
                // The macro viewer beside the editors (C-18).
                Some(panel) => h_resizable("macro-split")
                    .child(resizable_panel().child(self.editors.clone()))
                    .child(
                        resizable_panel()
                            .size(crate::macro_ui::WIDTH)
                            .size_range(crate::macro_ui::WIDTH_RANGE)
                            .child(panel.clone()),
                    )
                    .into_any_element(),
                None => self.editors.clone().into_any_element(),
            },
        };
        let debug_tab = self.lsp_ui.bottom == Some(lsp_ui::Bottom::Debug);
        let editors: AnyElement = match self.render_bottom(cx) {
            // The Debug tab has its own height (ADR 1021): about two fifths of the window
            // the first time, then whatever the user drags it to.
            Some(bottom) if debug_tab => v_resizable("editor-bottom-split-debug")
                .with_state(&self.debug_split)
                .child(resizable_panel().child(center))
                .child(
                    resizable_panel()
                        .size(debug_dock_height(window.viewport_size().height))
                        .size_range(size::DOCK_RANGE)
                        .child(bottom),
                )
                .into_any_element(),
            Some(bottom) => v_resizable("editor-bottom-split")
                .child(resizable_panel().child(center))
                .child(
                    resizable_panel()
                        .size(size::DOCK)
                        .size_range(size::DOCK_RANGE)
                        .child(bottom),
                )
                .into_any_element(),
            None => center,
        };
        let main: AnyElement = if self.nav_visible {
            let nav = self.render_nav(cx);
            h_resizable("workspace-split")
                .child(
                    resizable_panel()
                        .size(size::SIDEBAR)
                        .size_range(size::SIDEBAR_RANGE)
                        .child(nav),
                )
                .child(resizable_panel().child(editors))
                .into_any_element()
        } else {
            div().size_full().child(editors).into_any_element()
        };
        let no_project = self.root.is_none();
        div()
            .id("workspace")
            .key_context(actions::WORKSPACE)
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .text_color(fg)
            .font_family(font)
            // The type scale's default for everything below (ADR 0451).
            .text_ui()
            .on_action(
                cx.listener(|this, _: &OpenFolder, window, cx| this.prompt_open_folder(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &NewProject, window, cx| this.open_new_project(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Generate, window, cx| {
                this.open_generate(None, None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GenerateLiveView, window, cx| {
                this.open_generate(Some(ide_mix::generators::Generator::Live), None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GenerateAuth, window, cx| {
                this.open_generate(Some(ide_mix::generators::Generator::Auth), None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GenerateMigration, window, cx| {
                this.open_generate(
                    Some(ide_mix::generators::Generator::Migration),
                    None,
                    window,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &UndoLastGenerator, window, cx| {
                    this.generate_undo(window, cx)
                }),
            )
            .map(|el| refactor_flow::on_actions(el, cx))
            .map(|el| suspect_flow::on_actions(el, cx))
            .map(|el| git_ops_flow::on_actions(el, cx))
            .map(|el| learn_flow::on_actions(el, cx))
            .map(|el| groups_flow::on_actions(el, cx))
            .on_action(cx.listener(|this, _: &Save, window, cx| this.save_command(window, cx)))
            // Formatting commands, like the editor commands below, give the editor its
            // focus back when they come from the palette.
            .on_action(cx.listener(|this, _: &FormatDocument, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.format_command(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FormatSelection, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.format_command(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunCredo, _, cx| {
                this.lint_run(ide_mix::lint::Tool::Credo, cx)
            }))
            .on_action(cx.listener(|this, _: &RunDialyzer, _, cx| {
                this.lint_run(ide_mix::lint::Tool::Dialyzer, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelLintRuns, _, cx| this.lint_cancel(None, cx)))
            .on_action(cx.listener(|this, _: &ShowRoutes, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Routes, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowSchemas, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Schemas, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowMigrations, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Migrations, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CheckRoutesWithMix, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Routes, window, cx);
                this.phoenix_check_routes(cx)
            }))
            .on_action(cx.listener(|this, _: &RefreshMigrationStatus, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Migrations, window, cx);
                this.phoenix_migration(ide_mix::phoenix::MigrationCommand::Status, window, cx)
            }))
            .on_action(cx.listener(|this, _: &EctoMigrate, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Migrations, window, cx);
                this.phoenix_migration(ide_mix::phoenix::MigrationCommand::Migrate, window, cx)
            }))
            .on_action(cx.listener(|this, _: &EctoRollback, window, cx| {
                this.phoenix_open(crate::phoenix_ui::Tab::Migrations, window, cx);
                this.phoenix_migration(ide_mix::phoenix::MigrationCommand::RollbackOne, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToggleCredoOnSave, _, cx| this.lint_toggle_on_save(cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleFormatOnSave, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.toggle_format_on_save(cx)
            }))
            .on_action(cx.listener(|this, _: &CompletionAcceptBoth, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.set_completion_accept(crate::settings::CompletionAccept::Both, cx)
            }))
            .on_action(cx.listener(|this, _: &CompletionAcceptTab, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.set_completion_accept(crate::settings::CompletionAccept::Tab, cx)
            }))
            .on_action(cx.listener(|this, _: &CompletionAcceptEnter, window, cx| {
                this.editors.update(cx, |e, cx| e.focus_active(window, cx));
                this.set_completion_accept(crate::settings::CompletionAccept::Enter, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowFormatterOutput, window, cx| {
                this.show_formatter_output(window, cx)
            }))
            .on_action(cx.listener(|this, _: &WarmUpSettings, window, cx| {
                this.warm_settings_dialog(window, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelWarmUp, _, cx| this.warm_cancel(cx)))
            .on_action(
                cx.listener(|this, _: &ShowDependencyFetch, window, cx| {
                    this.fetch_show(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CloseTab, window, cx| {
                this.editors.update(cx, |e, cx| e.close_active(window, cx))
            }))
            .on_action(cx.listener(|this, _: &QuickOpen, window, cx| {
                this.open_picker(PickerMode::Files, window, cx)
            }))
            .on_action(cx.listener(|this, _: &CommandPalette, window, cx| {
                this.open_picker(PickerMode::Commands, window, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToSymbol, window, cx| {
                this.open_picker(PickerMode::Symbols, window, cx)
            }))
            .on_action(
                cx.listener(|_, _: &ToggleTheme, window, cx| crate::theme::toggle(window, cx)),
            )
            .on_action(cx.listener(|_, _: &ThemeLight, _, cx| {
                crate::design::set_pref(crate::settings::ThemePref::Light, cx)
            }))
            .on_action(cx.listener(|_, _: &ThemeDark, _, cx| {
                crate::design::set_pref(crate::settings::ThemePref::Dark, cx)
            }))
            .on_action(cx.listener(|_, _: &ThemeSystem, _, cx| {
                crate::design::set_pref(crate::settings::ThemePref::System, cx)
            }))
            .on_action(cx.listener(|_, _: &ZoomIn, _, cx| crate::design::zoom(1., cx)))
            .on_action(cx.listener(|_, _: &ZoomOut, _, cx| crate::design::zoom(-1., cx)))
            .on_action(cx.listener(|_, _: &ZoomReset, _, cx| crate::design::zoom(0., cx)))
            .on_action(cx.listener(|this, _: &OpenSettingsFile, window, cx| {
                this.open_user_file(crate::settings::FILE, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &FocusEditor, window, cx| this.focus_editor_area(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenKeymapFile, window, cx| {
                this.open_user_file(crate::keymap::FILE, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleNavigator, _, cx| {
                this.nav_visible = !this.nav_visible;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowFiles, window, cx| {
                this.nav_visible = true;
                this.nav_tab = NavTab::Files;
                let f = this.file_tree.read(cx).focus_handle().clone();
                window.focus(&f, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FindInProject, window, cx| {
                this.nav_visible = true;
                this.nav_tab = NavTab::Search;
                let search = this.ensure_search(window, cx);
                crate::search_panel::SearchPanel::focus(&search, window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowOutline, window, cx| {
                this.nav_visible = true;
                this.nav_tab = NavTab::Outline;
                // Keyboard navigation starts in the Application view (C-03).
                let focus = this.outline.read(cx).focus_handle().clone();
                window.focus(&focus, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.editors.update(cx, |e, cx| e.cycle(1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &PreviousTab, window, cx| {
                this.editors.update(cx, |e, cx| e.cycle(-1, window, cx))
            }))
            .on_action(cx.listener(|this, _: &RevealActiveFile, _, cx| {
                if let Some(path) = this.editors.read(cx).active().map(|t| t.path.clone()) {
                    this.nav_visible = true;
                    this.nav_tab = NavTab::Files;
                    this.file_tree.update(cx, |t, cx| t.reveal(&path, cx));
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ShowChanges, window, cx| {
                this.show_nav(NavTab::Changes, cx);
                this.focus_nav(NavTab::Changes, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &OpenChanges, window, cx| this.git_diff_active(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenStagedChanges, window, cx| {
                if let Some(path) = this.editors.read(cx).active().map(|t| t.path.clone()) {
                    this.git_open_diff(
                        path,
                        crate::git_ui::changes::DiffKind::Staged,
                        None,
                        window,
                        cx,
                    );
                }
            }))
            .on_action(cx.listener(|this, _: &NextChange, window, cx| {
                this.git_goto_change(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.git_goto_change(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NextDiagnostic, window, cx| {
                this.editors
                    .update(cx, |e, cx| e.goto_diagnostic(true, window, cx))
            }))
            .on_action(cx.listener(|this, _: &PreviousDiagnostic, window, cx| {
                this.editors
                    .update(cx, |e, cx| e.goto_diagnostic(false, window, cx))
            }))
            .on_action(cx.listener(|this, _: &ToggleVimMode, _, cx| this.toggle_vim(cx)))
            .on_action(cx.listener(|this, _: &ImportFromNeovim, window, cx| {
                this.import_from_neovim(window, cx)
            }))
            .on_action(cx.listener(|this, _: &RefreshGit, _, cx| this.git_refresh(cx)))
            .on_action(
                cx.listener(|this, _: &ShowPackages, window, cx| this.show_packages(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &SearchHexPackages, window, cx| {
                    this.show_packages(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &AddDependency, window, cx| this.show_packages(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &RefreshProject, window, cx| {
                    this.refresh_project(window, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &AboutPerformance, window, cx| this.show_about(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ExportDiagnostics, window, cx| {
                this.export_diagnostics(window, cx)
            }))
            .on_action(
                cx.listener(|_, _: &WhatsNew, window, cx| {
                    crate::whats_new::open(false, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &TrustFolder, window, cx| {
                if this.trust_ui.trusted {
                    this.status.update(cx, |s, cx| {
                        s.notice("This folder is already trusted".into(), cx)
                    });
                } else {
                    this.trust_folder(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &RevokeTrust, window, cx| {
                if let Some(root) = this.root.clone() {
                    this.revoke_trust(root, window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ManageTrustedFolders, window, cx| {
                this.manage_trusted_folders(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ToolchainDoctor, window, cx| {
                    this.open_toolchain(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &NewFile, window, cx| {
                this.ask_name(file_ops::NameOp::NewFile, window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| {
                this.ask_name(file_ops::NameOp::NewFolder, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RenameEntry, window, cx| {
                this.ask_name(file_ops::NameOp::Rename, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DeleteEntry, window, cx| this.trash_entry(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DeletePermanently, window, cx| this.ask_delete(window, cx)),
            )
            .on_action(cx.listener(|this, _: &UndoDelete, window, cx| this.undo_delete(window, cx)))
            .on_action(cx.listener(|this, _: &OpenIex, window, cx| {
                this.run_app(crate::runtime_ui::RunKind::Iex, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunApp, window, cx| {
                this.run_app(crate::runtime_ui::RunKind::Run, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunAppPlain, window, cx| {
                this.run_app(crate::runtime_ui::RunKind::Plain, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Recompile, _, cx| this.recompile(None, cx)))
            // The debugger (DBG-10).
            .on_action(cx.listener(|this, _: &DebugApp, window, cx| this.debug_app(window, cx)))
            .on_action(
                cx.listener(|this, _: &DebugContinue, window, cx| this.debug_continue(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &ToggleDebugOnLaunch, _, cx| this.debug_toggle_on_launch(cx)),
            )
            .on_action(cx.listener(|this, _: &DebugResumeAll, _, cx| {
                this.debug.service.update(cx, |s, cx| s.resume_all(cx))
            }))
            .on_action(cx.listener(|this, _: &DebugPause, _, cx| {
                this.debug_unsupported("Pause", ide_debug::features::Feature::Pause, cx)
            }))
            .on_action(cx.listener(|this, _: &DebugStepOver, _, cx| {
                this.debug_step(ide_debug::wire::StepKind::Over, cx)
            }))
            .on_action(cx.listener(|this, _: &DebugStepInto, _, cx| {
                this.debug_step(ide_debug::wire::StepKind::Into, cx)
            }))
            .on_action(cx.listener(|this, _: &DebugStepOut, _, cx| {
                this.debug_step(ide_debug::wire::StepKind::Out, cx)
            }))
            .on_action(
                cx.listener(|this, _: &DebugRunToCursor, _, cx| this.debug_run_to_cursor(cx)),
            )
            .on_action(cx.listener(|this, _: &DebugStop, _, cx| this.debug_stop(cx)))
            .on_action(cx.listener(|this, _: &DebugDetach, _, cx| {
                this.debug.service.update(cx, |s, cx| s.detach(cx))
            }))
            .on_action(
                cx.listener(|this, _: &ToggleBreakpoint, _, cx| this.debug_toggle_at_cursor(cx)),
            )
            .on_action(cx.listener(|this, _: &ClearAllBreakpoints, _, cx| {
                this.debug
                    .service
                    .update(cx, |s, cx| s.clear_all_breakpoints(cx))
            }))
            .on_action(cx.listener(|this, _: &ShowDebug, window, cx| this.show_debug(window, cx)))
            // Evaluate and trace (C-20).
            .on_action(cx.listener(|this, _: &EvaluateSelection, window, cx| {
                this.evaluate_selection(window, cx)
            }))
            .on_action(cx.listener(|this, _: &ChooseEvaluationTarget, window, cx| {
                this.choose_evaluation_target(window, cx)
            }))
            .on_action(cx.listener(|this, _: &TraceCalls, window, cx| this.trace_calls(window, cx)))
            .on_action(cx.listener(|this, _: &StopTracing, _, cx| this.stop_tracing(cx)))
            .on_action(cx.listener(|this, _: &ShowCalls, window, cx| {
                this.show_bottom(lsp_ui::Bottom::Calls, window, cx)
            }))
            .on_action(cx.listener(|this, _: &StopApp, _, cx| {
                this.runtime.service.update(cx, |s, cx| s.stop(cx))
            }))
            .on_action(cx.listener(|this, _: &DetachRuntime, _, cx| {
                this.runtime.service.update(cx, |s, cx| s.detach(cx))
            }))
            .on_action(cx.listener(|this, _: &RefreshRuntime, _, cx| {
                this.runtime.service.update(cx, |s, cx| s.refresh_all(cx))
            }))
            .on_action(
                cx.listener(|this, _: &ShowRuntime, window, cx| this.show_runtime(window, cx)),
            )
            // The macro viewer (C-18).
            .on_action(cx.listener(|this, _: &ToggleMacroViewer, window, cx| {
                this.toggle_macro_viewer(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MacroOneMoreLevel, window, cx| {
                    this.macro_step(1, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &MacroOneLevelLess, window, cx| {
                this.macro_step(-1, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MacroExpandFully, window, cx| {
                this.macro_set_mode(ide_runtime::macros::ExpandMode::Full, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MacroOwnLayers, window, cx| {
                this.macro_set_mode(ide_runtime::macros::ExpandMode::Auto, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MacroNextExample, window, cx| {
                this.macro_next_example(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &MacroRestartVm, window, cx| this.macro_restart(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ShowConsole, window, cx| {
                this.show_bottom(lsp_ui::Bottom::Console, window, cx)
            }))
            // Readable output (O-01): the editor area's readable view, else the console's.
            .on_action(cx.listener(|this, _: &ToggleReadableOutput, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.toggle_raw(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputErrorsOnly, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.toggle_errors_only(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputShowOnlyNew, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.toggle_only_new(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputCycleLevel, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.cycle_level(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputPause, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.toggle_pause(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputFollow, window, cx| {
                this.output_command(window, cx, |v, _, cx| v.follow_end(cx))
            }))
            .on_action(cx.listener(|this, _: &OutputSearch, window, cx| {
                this.output_command(window, cx, |v, window, cx| v.focus_search(window, cx))
            }))
            .on_action(cx.listener(|this, _: &OpenLastErrorReadable, window, cx| {
                this.open_last_error(window, cx)
            }))
            .on_action(cx.listener(|this, _: &PasteReadableOutput, window, cx| {
                this.paste_readable(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ShowTerminal, window, cx| this.toggle_terminal(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewTerminal, _, cx| this.new_terminal(cx)))
            .on_action(cx.listener(|this, _: &RunConfigurations, window, cx| {
                this.show_run_configs(window, cx)
            }))
            .on_action(cx.listener(|_, _: &OpenLogFolder, _, cx| {
                if let Some(dir) = crate::paths::data_dir().map(|d| d.join("logs")) {
                    let _ = std::fs::create_dir_all(&dir);
                    cx.open_with_system(&dir);
                }
            }))
            // Editor commands keep (or, from the palette, give back) the editor's focus.
            .on_action(cx.listener(|this, _: &ToggleComment, window, cx| {
                this.editors.update(cx, |e, cx| {
                    e.toggle_comment(window, cx);
                    e.focus_active(window, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &FoldAll, window, cx| {
                this.editors.update(cx, |e, cx| {
                    e.fold_all(true, cx);
                    e.focus_active(window, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &UnfoldAll, window, cx| {
                this.editors.update(cx, |e, cx| {
                    e.fold_all(false, cx);
                    e.focus_active(window, cx);
                })
            }))
            .on_action(
                cx.listener(|this, _: &RestoreUnsaved, window, cx| {
                    this.restore_unsaved(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &GoToDefinition, window, cx| {
                this.editor_action(
                    Box::new(gpui_kit::component::input::GoToDefinition),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &ShowHover, window, cx| {
                this.editor_action(Box::new(gpui_kit::component::input::ShowHover), window, cx)
            }))
            .on_action(cx.listener(|this, _: &TriggerSuggest, window, cx| {
                this.editor_action(
                    Box::new(gpui_kit::component::input::ShowCompletions),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &FindReferences, _, cx| {
                this.editors.update(cx, |e, cx| e.find_references(cx))
            }))
            .on_action(cx.listener(|this, _: &NavigateBack, window, cx| {
                this.editors.update(cx, |e, cx| e.navigate_back(window, cx))
            }))
            .on_action(
                cx.listener(|this, _: &ToggleProblems, window, cx| {
                    this.toggle_problems(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &RestartExpert, _, cx| {
                if this.needs_trust(cx) {
                    return;
                }
                let ok = this.services.update(cx, |s, cx| s.restart_expert(cx));
                let msg = if ok {
                    "Restarting Expert…"
                } else {
                    "Expert is not running in this folder"
                };
                this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            }))
            .on_action(cx.listener(|this, _: &ExpertDetails, window, cx| {
                this.show_expert_details(window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunAllTests, window, cx| {
                this.run_tests(
                    ide_exunit::Target::Suite,
                    "Run all tests".into(),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &RunTestAtCursor, window, cx| {
                this.run_tests_here(true, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RunTestFile, window, cx| {
                this.run_tests_here(false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &RerunFailedTests, window, cx| {
                this.run_tests(
                    ide_exunit::Target::FailedOnly,
                    "Rerun all failed".into(),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &RerunLastTests, window, cx| {
                if this.needs_trust(cx) {
                    return;
                }
                let unsaved = this.tests_unsaved(cx);
                let last = this
                    .tests_ui
                    .service
                    .update(cx, |t, cx| t.rerun_last(&unsaved, cx));
                if let Err(why) = last {
                    this.status.update(cx, |s, cx| s.notice(why, cx));
                }
                let _ = window;
            }))
            .on_action(cx.listener(|this, _: &StopTestRun, _, cx| this.stop_tests(cx)))
            .on_action(cx.listener(|this, _: &ToggleStaleTests, _, cx| {
                let on = !this.tests_ui.service.read(cx).stale_enabled();
                this.tests_ui
                    .service
                    .update(cx, |t, cx| t.set_stale_enabled(on, cx));
                let msg = if on {
                    "Stale tests on save: on (mix test --stale after each save)"
                } else {
                    "Stale tests on save: off"
                };
                this.status.update(cx, |s, cx| s.notice(msg.into(), cx));
            }))
            // Show commands move the keyboard into what they show (ADR 1044).
            .on_action(cx.listener(|this, _: &ShowTests, window, cx| {
                this.nav_visible = true;
                this.nav_tab = NavTab::Tests;
                this.focus_nav(NavTab::Tests, window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ShowRunDock, window, cx| {
                this.show_bottom(lsp_ui::Bottom::Run, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowTestResults, window, cx| {
                this.tests_ui
                    .results
                    .update(cx, |r, cx| r.show_first_failure(cx));
                this.show_bottom(lsp_ui::Bottom::Results, window, cx)
            }))
            .on_action(cx.listener(|this, _: &MixCompile, window, cx| {
                this.run_mix(
                    ide_mix::jobs::JobKind::Compile,
                    Vec::new(),
                    "mix compile".into(),
                    window,
                    cx,
                )
            }))
            .on_action(cx.listener(|this, _: &MixDepsGet, window, cx| {
                this.run_mix(
                    ide_mix::jobs::JobKind::DepsGet,
                    Vec::new(),
                    "mix deps.get".into(),
                    window,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|this, _: &MixRunTask, window, cx| this.ask_mix_task(window, cx)),
            )
            .on_action(cx.listener(|this, _: &Quit, window, cx| {
                if this.confirm_close(true, window, cx) {
                    leave_flow::quit_app(cx);
                }
            }))
            .child(self.render_toolbar(window, cx))
            .children(self.render_toolchain_banner(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(match (&self.aux, no_project) {
                        // New Project and the doctor it opens also work with no folder open.
                        (Some(Aux::NewProject { view }), true) => view.clone().into_any_element(),
                        (Some(Aux::Toolchain { view }), true) => view.clone().into_any_element(),
                        (Some(Aux::Diagnostics { view, .. }), true) => {
                            view.clone().into_any_element()
                        }
                        (_, true) => welcome(cx).into_any_element(),
                        (_, false) => main,
                    }),
            )
            .child(self.status.clone())
            .children(self.suspect_overlay())
            .children(self.picker.as_ref().map(|(p, _)| p.clone()))
            .when(perf::diag(), |d| {
                // Painted last: the end of this frame's layout and paint (P-07 diagnostics).
                d.child(
                    canvas(
                        |_, _, _| (),
                        |_, _, _, _| perf::diag_line(format_args!("painted")),
                    )
                    .absolute()
                    .size_0(),
                )
            })
    }
}

fn welcome(cx: &mut Context<Workspace>) -> impl IntoElement {
    use crate::design::{self, icon, space, ui};
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    let p = *design::colors(cx);
    let hint = |label: &'static str, keys: &'static str, cx: &App| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::S6)
            .w(rems(16.))
            .text_ui()
            .text_color(p.text_muted)
            .child(label)
            .child(ui::kbd(crate::actions::shortcut_label(keys), cx))
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::S3)
        .bg(p.editor)
        .child(
            Icon::new(IconName::FolderOpen)
                .size(icon::XL)
                .text_color(p.text_subtle),
        )
        .child(div().text_heading().child("Open an Elixir Project"))
        .child(
            div()
                .text_ui()
                .text_color(p.text_muted)
                .child("A folder with a mix.exs. Iridis asks before it runs anything in it."),
        )
        .child(
            div()
                .pt(space::S2)
                .flex()
                .gap(space::S2)
                .child(
                    // C-16: start from a template (ADR 0487).
                    Button::new("welcome-new")
                        .outline()
                        .label("New Project…")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_new_project(window, cx)),
                        ),
                )
                .child(
                    Button::new("welcome-open")
                        .primary()
                        .label("Open Folder…")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.prompt_open_folder(window, cx)),
                        ),
                ),
        )
        .child(
            div()
                .pt(space::S6)
                .flex()
                .flex_col()
                .gap(space::S2)
                .child(hint("Open Folder", "Ctrl+O", cx))
                .child(hint("Command Palette", "Ctrl+Shift+P", cx)),
        )
}

/// Quick-open's rows and candidate set for `tree`'s ordinary files (built off the UI thread).
fn file_items(tree: &ProjectTree) -> (Vec<PickerItem>, ide_search::Candidates) {
    let bytes: usize = tree.file_rel_paths().map(str::len).sum();
    let mut cands = ide_search::Candidates::with_capacity(tree.file_count(), bytes);
    let items = tree
        .file_rel_paths()
        .enumerate()
        .map(|(n, rel)| {
            cands.push(ide_search::CandidateKind::Path, rel);
            let base = rel.rfind('/').map_or(0, |i| i + 1);
            PickerItem {
                label_start: base as u32,
                label: SharedString::from(rel[base..].to_owned()),
                detail: SharedString::from(rel[..base.saturating_sub(1)].to_owned()),
                right: SharedString::new_static(""),
                badge: "",
                payload: Payload::File(tree.path(tree.file_entry(n))),
                disabled: None,
            }
        })
        .collect();
    (items, cands)
}

/// The About dialog's label column.
const ABOUT_LABEL_W: Pixels = px(176.);
/// The window height the About dialog's title, padding and margins take (ADR 1025).
const ABOUT_CHROME_H: Pixels = px(160.);
/// The least the About rows get before they scroll.
const ABOUT_MIN_H: Pixels = px(240.);

/// The Debug tab's first height (ADR 1021): two fifths of the window, never less than the
/// other tabs' dock nor more than the dock's range allows. At 1440×900 that is 360 px, room
/// for a toolbar, the column headers and ten variable rows.
fn debug_dock_height(window_height: Pixels) -> Pixels {
    let h = window_height * DEBUG_DOCK_SHARE;
    if h < size::DOCK {
        size::DOCK
    } else if h > size::DOCK_RANGE.end {
        size::DOCK_RANGE.end
    } else {
        h
    }
}

/// The share of the window's height [`debug_dock_height`] gives the Debug tab.
const DEBUG_DOCK_SHARE: f32 = 0.4;

/// How long quit waits for settings changes still queued (a zoom just before Ctrl+Q): long
/// enough for a write, short enough that another Iridis holding the lock can't hang quit.
const SETTINGS_FLUSH: std::time::Duration = std::time::Duration::from_secs(2);

/// Palette rows. Commands that run project code are shown disabled, with the reason, in
/// an untrusted folder (ADR 0135; C-05 step 6), and with no folder open (ADR 1022).
fn command_items(folder: bool, trusted: bool, cx: &App) -> Arc<[PickerItem]> {
    actions::COMMANDS
        .iter()
        .enumerate()
        .map(|(i, c)| PickerItem {
            label_start: 0,
            label: SharedString::new_static(c.name),
            detail: SharedString::new_static(""),
            right: crate::keymap::label((c.action)().as_ref(), c.shortcut, cx),
            badge: "",
            payload: Payload::Command(i),
            disabled: disabled_reason(c.name, folder, trusted).map(SharedString::new_static),
        })
        .collect()
}

/// Why the palette shows `name` disabled: a project command with no folder open, or in a
/// folder that is not trusted.
fn disabled_reason(name: &str, folder: bool, trusted: bool) -> Option<&'static str> {
    let runs_code = matches!(
        name,
        "Run All Tests"
            | "Run Test at Cursor"
            | "Run Tests in Current File"
            | "Rerun All Failed Tests"
            | "Rerun Last Test Run"
            | "Mix: Compile"
            | "Mix: Get Dependencies"
            | "Mix: Run Task…"
            | "Run"
            | "Run in IEx"
            | "Recompile in IEx"
            | "Run Plain (without the runtime helper)"
            | "Run Configurations…"
            | "Debug"
    );
    let needs_expert = matches!(
        name,
        "Go to Definition"
            | "Find References"
            | "Show Hover"
            | "Trigger Suggest"
            | "Restart Expert"
    );
    if !(runs_code || needs_expert) || (folder && trusted) {
        None
    } else if !folder {
        Some("Open a folder first")
    } else if runs_code {
        Some(crate::exunit_ui::UNTRUSTED)
    } else {
        Some("Needs Expert: trust this folder to start it")
    }
}

/// Resident memory of this process in MiB (Linux, macOS; `None` elsewhere for now).
pub(crate) fn resident_memory_mib() -> Option<f64> {
    #[cfg(target_os = "linux")]
    {
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: f64 = statm.split_whitespace().nth(1)?.parse().ok()?;
        Some(pages * 4096.0 / (1024.0 * 1024.0))
    }
    #[cfg(target_os = "macos")]
    {
        crate::macos::resident_memory_mib()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Whether the keyboard focus was lost when the editor area's view changed (ADRs 0623,
/// 1231): nothing has it, or it is still on the handle that had it then (`before`) and that
/// is no longer drawn. A handle focused since is not drawn yet only because the frame that
/// draws it comes next: it keeps the focus.
fn focus_lost<T: PartialEq>(before: Option<&T>, now: Option<(&T, bool)>) -> bool {
    match now {
        None => true,
        Some((_, true)) => false,
        Some((f, false)) => before == Some(f),
    }
}

/// Whether the keyboard was lost one frame after it was seen on `seen`, a handle not drawn
/// then (ADR 1264): it is still there and still not drawn. A handle focused meanwhile, or
/// `seen` now drawn, keeps it; nothing focused is the render's own fallback.
fn undrawn_focus_lost<T: PartialEq>(seen: &T, now: Option<(&T, bool)>) -> bool {
    matches!(now, Some((f, false)) if f == seen)
}

/// Whether the editor takes focus from the workspace root: a palette command opened a dialog
/// with a file open (`pending`), the dialog has closed, no view covers the editor area and
/// focus went back to the root, not somewhere the dialog sent it (ADR 0956).
fn back_to_editor(pending: bool, dialog_open: bool, aux_open: bool, root_focused: bool) -> bool {
    pending && !dialog_open && !aux_open && root_focused
}

#[cfg(test)]
mod focus_lost_tests {
    use super::focus_lost;

    #[test]
    fn a_closing_view_never_takes_the_focus_from_an_editor_just_focused() {
        // Go to File over the fetch panel (ADR 1231): the workspace had focus when the
        // panel's close was drawn (1); the opened file's editor (2) took it and is drawn
        // next frame. Main moved it back to the workspace.
        assert!(!focus_lost(Some(&1), Some((&2, false))));
        assert!(!focus_lost(None, Some((&2, false))));
        // The view that had focus went away and nothing took it (ADR 0623).
        assert!(focus_lost(Some(&3), Some((&3, false))));
        assert!(focus_lost(Some(&3), None));
        // Focus on something drawn is never lost.
        assert!(!focus_lost(Some(&3), Some((&4, true))));
        assert!(!focus_lost(Some(&3), Some((&3, true))));
    }

    /// Hardening Y (finding 4, ADR 1264): a handle focused after the view closed is trusted
    /// to be drawn next frame, and checked once that frame is drawn. The editor of a file
    /// opened behind the fetch panel (the `new-project` journey: mix.exs opened as the
    /// panel opened, its read done after the panel took the keyboard) is never drawn: the
    /// keyboard sat on it and Ctrl+P went nowhere. On main nothing checked again.
    #[test]
    fn a_focused_handle_still_not_drawn_a_frame_later_is_lost() {
        use super::undrawn_focus_lost;
        // Still on the editor (5), still not drawn: lost.
        assert!(undrawn_focus_lost(&5, Some((&5, false))));
        // Drawn by then (Go to File's editor, ADR 1231): kept.
        assert!(!undrawn_focus_lost(&2, Some((&2, true))));
        // Something else focused meanwhile: its own check decides.
        assert!(!undrawn_focus_lost(&5, Some((&6, false))));
        assert!(!undrawn_focus_lost(&5, Some((&6, true))));
        // Nothing focused: the render's fallback, not this one.
        assert!(!undrawn_focus_lost(&5, None));
        // ADR 1231 still holds: the editor just focused is not lost at the first check.
        assert!(!focus_lost(Some(&1), Some((&2, false))));
    }
}

#[cfg(test)]
mod debug_dock_tests {
    use super::debug_dock_height;
    use crate::design::size;
    use gpui_kit::px;

    #[test]
    fn the_debug_tab_gets_two_fifths_of_the_window_within_the_dock_range() {
        assert_eq!(debug_dock_height(px(900.)), px(360.));
        assert_eq!(debug_dock_height(px(720.)), px(288.));
        // Never smaller than the other tabs' dock, never past the drag range.
        assert_eq!(debug_dock_height(px(400.)), size::DOCK);
        assert_eq!(debug_dock_height(px(2160.)), size::DOCK_RANGE.end);
    }
}

#[cfg(test)]
mod dialog_focus_tests {
    use super::back_to_editor;

    #[test]
    fn focus_goes_back_to_the_editor_only_after_the_palette_dialog() {
        // Import from Neovim… closed: the editor types again.
        assert!(back_to_editor(true, false, false, true));
        // Still open, no dialog from the palette, a view over the editor area, or focus
        // already elsewhere (the dialog opened a panel): left alone.
        assert!(!back_to_editor(true, true, false, true));
        assert!(!back_to_editor(false, false, false, true));
        assert!(!back_to_editor(true, false, true, true));
        assert!(!back_to_editor(true, false, false, false));
    }
}

#[cfg(test)]
mod palette_reason_tests {
    use super::disabled_reason;

    #[test]
    fn with_no_folder_the_palette_says_to_open_one() {
        assert_eq!(
            disabled_reason("Run", false, false),
            Some("Open a folder first")
        );
        assert_eq!(
            disabled_reason("Go to Definition", false, false),
            Some("Open a folder first")
        );
        assert_eq!(
            disabled_reason("Run", true, false),
            Some(crate::exunit_ui::UNTRUSTED)
        );
        assert_eq!(
            disabled_reason("Find References", true, false),
            Some("Needs Expert: trust this folder to start it")
        );
        assert_eq!(disabled_reason("Run", true, true), None);
        assert_eq!(disabled_reason("Go to File…", false, false), None);
    }
}
