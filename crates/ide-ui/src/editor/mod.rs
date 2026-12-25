//! Editor area: tabs over gpui-kit `EditorState`s bound to `ide-doc` (ADR 0121, 0150).
//!
//! **Text ownership.** [`ide_doc::DocStore`] (one per window, owned here) holds the canonical
//! text of every open file; each tab's `EditorState` is a view whose edits reach the store
//! through `InputEditsEvent` → `Document::sync_from_view` (the store adopts the editor's rope,
//! no second copy). Versions, the dirty state (undo back to the saved text clears it, checked
//! when typing pauses), conflict-checked background saves, recovery snapshots (`tick()` once
//! a second) and read-only lossy files all come from ide-doc. The editor's undo is
//! authoritative.
//!
//! **Syntax.** Elixir tabs keep one `ide_index::ParsedFile` ([`syntax::DocParse`]) that the
//! editor's highlighter keeps current on every edit (tree only); when typing pauses
//! ([`PAUSE`]) the tab's symbols are re-extracted, the Application view is patched
//! ([`EditorsEvent::Outline`]) and the breadcrumbs follow. Large files open with a
//! first-screen parse and parse whole in the background.

mod adopt;
mod blame;
pub mod breadcrumbs;
mod completion_keys;
mod debug_marks;
mod debug_scope;
pub use debug_marks::DebugMark;
pub use live_marks::TraceMark;
mod deps;
pub mod elixir;
mod explain;
pub mod format;
mod framework;
mod git_marks;
pub mod groups;
mod journey;
mod line_endings;
mod lint_sync;
mod live_marks;
mod lsp_sync;
mod macro_marks;
mod parked;
pub use parked::ParkId;
mod refactored;
mod reload;
mod session_view;
mod split;
pub mod suspect;
mod syntactic;
pub mod syntax;
mod test_menu;
mod toggles;
mod vim_input;
mod vim_keys;

#[cfg(test)]
pub(crate) use line_endings::{
    conversion as line_ending_conversion, conversion_fixes, inserted_break_to_convert, map_offset,
};
pub use macro_marks::{Authoring, MacroCursor, MacroMarks, line_range};
pub use toggles::EditorToggle;
pub use vim_keys::{UserCtrlKeys, VimKeymap, VimSetting, register_keys_provider, user_ctrl_keys};
#[cfg(test)]
pub(crate) use vim_keys::{apply_keymap, vim_text_to_editor};

use crate::design::TypeScale as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use gpui_kit::component::input::{
    EditorState, InputEditsEvent, LineDecorationCollection, Position, RangeDecoration,
    RangeDecorationCollection, RangeDecorationStyle,
};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::*;
use ide_doc::{
    DiskStamp, DiskState, DocId, DocStore, Finished, LoadedFile, Recovered, SaveDone, SaveError,
    SaveJob, ViewEdit,
};
use ide_fs::watch::{FsBatch, FsChange};
use ide_index::ParsedFile;

use crate::languages::{self, Lang};
use crate::lsp::providers::{self, TabLsp};
use crate::outline::adapter::{self, FileOutline};
use breadcrumbs::Breadcrumbs;
use syntax::{DocParse, SharedParse};

/// Typing pause after which symbols, outline, breadcrumbs and the dirty state are refreshed.
pub const PAUSE: Duration = Duration::from_millis(150);
/// Recovery snapshot cadence (`DocStore::tick`).
const TICK: Duration = Duration::from_secs(1);

/// A file read for opening (built on a background thread).
pub struct Loaded {
    /// The decoded file.
    pub file: LoadedFile,
    /// A copy of its text for the editor (the store compares the editor's rope with `file`).
    pub text: SharedString,
    /// Elixir only: the parse, and whether it covers only the first screen.
    pub parse: Option<(ParsedFile, bool)>,
    /// Where the load's time went (the editor benchmark's `edit.open` breakdown).
    pub timing: LoadTiming,
    /// The file's real path (symbolic links and `..` resolved), so one file opened under two
    /// paths gets one tab (JB-13, ADR 1077).
    pub real: Option<PathBuf>,
}

/// The phases of one [`load`] (a few `Instant::now` calls; read by `perf_edit`).
#[derive(Clone, Copy, Debug)]
pub struct LoadTiming {
    /// The load started (on its thread).
    pub started: Instant,
    /// Reading and decoding the file.
    pub read: Duration,
    /// Copying the text for the editor.
    pub copy: Duration,
    /// The (first-screen) parse.
    pub parse: Duration,
    /// The load finished.
    pub done: Instant,
}

/// Reads `path` and, for Elixir, parses it (whole, or the first screen through `line` for
/// large files). Blocking: run it off the UI thread.
pub fn load(path: &Path, line: Option<u32>) -> std::io::Result<Loaded> {
    let started = Instant::now();
    let file = LoadedFile::read(path)?;
    Ok(loaded(file, path, line, started))
}

fn loaded(file: LoadedFile, path: &Path, line: Option<u32>, started: Instant) -> Loaded {
    let t_read = Instant::now();
    let text = SharedString::from(file.text().to_owned());
    let t_copy = Instant::now();
    let parse = languages::for_path(path)
        .is_elixir()
        .then(|| syntax::parse_for_open(file.text(), line));
    let done = Instant::now();
    Loaded {
        real: std::fs::canonicalize(path).ok(),
        file,
        text,
        parse,
        timing: LoadTiming {
            started,
            read: t_read - started,
            copy: t_copy - t_read,
            parse: done - t_copy,
            done,
        },
    }
}

/// One open file.
pub struct Tab {
    /// Absolute path.
    pub path: PathBuf,
    /// The real path it was opened as (see [`Loaded::real`]).
    real: Option<PathBuf>,
    /// File name.
    pub title: SharedString,
    /// Path shown in the status bar (project-relative when possible).
    pub display_path: SharedString,
    /// Editor language.
    pub lang: Lang,
    /// The editor.
    pub state: Entity<EditorState>,
    /// The document in the store.
    doc: DocId,
    /// Elixir: the parse shared with the editor's highlighter.
    parse: Option<SharedParse>,
    /// Unsaved changes (ide-doc's dirty state, cached for rendering).
    pub dirty: bool,
    /// Opened lossily (not UTF-8): saving is disabled.
    pub read_only: bool,
    /// The file changed on disk while the buffer had unsaved changes: the banner offers
    /// Reload / Keep mine (ADR 0143). The stamp is the file's new state.
    conflict: Option<DiskStamp>,
    /// The file was deleted on disk (the text stays; saving asks to recreate it).
    deleted: bool,
    pause: Option<Task<()>>,
    full_parse: Option<Task<()>>,
    /// A bulk edit's reparse running off the UI thread (ADR 0431).
    reparse: Option<Task<()>>,
    brackets: Option<RangeDecorationCollection>,
    /// Cursor and parse version the cursor facts were last computed for.
    facts_at: Option<(usize, u64, bool)>,
    bracket_pair: Option<(std::ops::Range<usize>, std::ops::Range<usize>)>,
    /// Open in the Expert session (C-04): its sync cursor.
    lsp: Option<lsp_sync::TabSync>,
    /// Hover / definition / completion providers (Elixir files in the project).
    providers: Option<TabLsp>,
    /// Expert's, Credo's and Dialyzer's diagnostics, in byte offsets of the current text.
    diags: Vec<lsp_sync::Diag>,
    /// The document version the file on disk has (set on open, save and reload): lint
    /// results, which are for the file on disk, are moved from it (C-22).
    disk_version: Option<ide_doc::Version>,
    /// `diags` moved with edits since Problems last saw them.
    diags_moved: bool,
    gutter: Option<(LineDecorationCollection, Rc<lsp_sync::DiagGutter>)>,
    /// Git change markers against the index (C-09), once the base was read.
    git: Option<git_marks::GitMarks>,
    /// The blame gutter's data while it is shown (C-09b).
    blame: Option<blame::TabBlame>,
    /// The macro viewer's `unquote` marks and error underline (C-18).
    macro_marks: Option<RangeDecorationCollection>,
    macro_error: Option<gpui_kit::component::input::TextDecorationCollection>,
    /// Evaluate Selection's syntax error under the expression (C-20).
    live_error: Option<gpui_kit::component::input::TextDecorationCollection>,
    /// The document's other views, in groups that show it too (B-08; ADR 0771): read-only
    /// editors that follow the owner's edits. `state` is the owner, the one view with the
    /// undo history, and the one in the focused group whenever that group shows this file.
    mirrors: Vec<split::Mirror>,
    /// The HEEx component-call check in flight (C-23).
    heex_task: Option<Task<()>>,
    /// A reload applied to the editor as an edit, waiting for that edit to reach the
    /// document (ADR 1110): then the document takes the file's metadata and is clean.
    reloading: Option<PendingReload>,
    /// This tab's disk check or reread in flight (ADR 1240).
    disk_read: DiskRead,
    /// Edits on their way that put a file's own text in the editor (a generator's or a
    /// refactoring's write, adopted): their line breaks are the file's, never converted
    /// (ADR 1112).
    file_text_edits: u8,
    _subs: [Subscription; 1],
}

/// A tab's disk checks and rereads (ADR 1240): at most one in flight, so a file another
/// program keeps rewriting (a log during `phx.server`) never piles reads up, each holding
/// the file's bytes, a copy of the buffer and a plan, on the background executor. A check
/// asked for while one is in flight runs once it lands, and reads the file as it is then.
#[derive(Default)]
struct DiskRead {
    /// The number of the newest started; the result of an older one is dropped (a newer
    /// read of the file is on its way).
    newest: u64,
    /// When the newest started, while it is in flight.
    since: Option<Instant>,
    /// A disk check was asked for while one was in flight.
    again: bool,
    /// A rename of the file reported while a read was in flight, or carried by a check
    /// whose result was dropped or put off by a save: the next check follows it (ADR 1252).
    moved: Option<PathBuf>,
}

/// Where `batch` renamed `from`. One step: the watcher pairs a rename only when the old
/// name is gone and the new one is there when the batch is cut, so `a → b → c` within one
/// batch never shows as two renames.
fn renamed_to(batch: &FsBatch, from: &Path) -> Option<PathBuf> {
    batch.changes.iter().find_map(|c| match c {
        FsChange::Renamed { from: f, to } if f == from => Some(to.clone()),
        _ => None,
    })
}

/// A read in flight longer than this no longer holds the next check back (a hung network
/// mount): a new one starts, and the old one's result is dropped if it ever lands.
const DISK_READ_STUCK: Duration = Duration::from_secs(60);

impl DiskRead {
    fn busy(&self, now: Instant) -> bool {
        self.since
            .is_some_and(|t| now.saturating_duration_since(t) < DISK_READ_STUCK)
    }

    /// A read starts: its number.
    fn start(&mut self, now: Instant) -> u64 {
        self.newest += 1;
        self.since = Some(now);
        self.newest
    }
}

/// A reload's edit on its way to the document (see [`Tab::reloading`]).
struct PendingReload {
    file: LoadedFile,
    /// Each other view's selections and scroll offset, moved through the edit: set after
    /// the views have followed it (following moves a cursor inside the edit to its end).
    mirrors: Vec<(EntityId, Selections, Option<f64>)>,
}

/// A view's selections: byte ranges, and whether each is reversed.
type Selections = Vec<(std::ops::Range<usize>, bool)>;

/// Files above this size ask before opening (VSC-04, ADR 1078): 64 MiB, about 2.5 million
/// lines of code; a BEAM crash dump of a busy node is often larger.
pub const LARGE_FILE: u64 = 64 << 20;

/// Whether opening a file of `len` bytes asks first.
pub fn too_large_to_open(len: u64) -> bool {
    len > LARGE_FILE
}

pub use reload::in_flight as disk_reads_in_flight;

/// The open was stopped to ask: the file is this many bytes.
struct LargeFile(u64);

/// A save in flight (VSC-01).
struct InFlight {
    doc: DocId,
    /// The job being run (an O(1) copy), run again to wait for it at close.
    job: SaveJob,
}

/// A save asked for while one of the same document was in flight.
struct SaveAgain {
    doc: DocId,
    force: bool,
    close: bool,
}

/// Why a save failed, for a list of files ("a.ex (the disk is full)").
fn save_reason(e: &SaveError) -> String {
    match e {
        SaveError::Io(io) => ide_write::describe(io),
        e => e.to_string(),
    }
}

/// Events for the workspace.
pub enum EditorsEvent {
    /// Active tab changed (or its file was replaced); status bar and window title follow.
    ActiveChanged,
    /// A tab's dirty state changed.
    DirtyChanged,
    /// A transient message for the status bar.
    Notice(SharedString),
    /// The active file of a [`Editors::restore`] is open, active and focused (asynchronous
    /// restores only). Carries its path and text.
    RestoredActive(PathBuf, SharedString),
    /// The frame showing the restored active file has been drawn: `ttw.s1`'s "last file
    /// visible and editable".
    RestoredDrawn,
    /// An open Elixir file's symbols were refreshed after an edit (typing paused or its full
    /// parse landed): the Application view patches that file.
    Outline(PathBuf, FileOutline),
    /// A file was written to disk by a save (re-probe triggers: ADR 0134), with the instant
    /// the write finished, read on the thread that wrote it (the reload badge orders the
    /// save against the VM's compile by it; ADR 0982).
    Saved(PathBuf, Instant),
    /// Lines were added or removed in front of breakpoints of this open file: the marks
    /// moved; the debug session moves its breakpoints too (ADR 0984).
    BreakpointLines(PathBuf, Vec<ide_debug::lines::LineEdit>),
    /// An open file's unsaved edits were thrown away (reloaded from disk, closed without
    /// saving): breakpoints they moved go back to the saved lines (ADR 0984).
    EditsDiscarded(PathBuf),
    /// The Problems store changed (C-04).
    Problems,
    /// Find-references results: the symbol and its locations.
    References(SharedString, Rc<Vec<ide_lsp::Location>>),
    /// Typing paused in an open test file (`*_test.exs`): re-discover its tests (D-01).
    TestFileEdited(PathBuf),
    /// A click on a test marker in the gutter: the file and the zero-based row (D-02).
    GutterRun(PathBuf, usize),
    /// Debug on a test marker (its menu, or Alt+click): the file and the zero-based row
    /// (DBG-08).
    GutterDebug(PathBuf, usize),
    /// Toggle the breakpoint at (file, 1-based line), in this module of the file (DBG-10).
    Breakpoint(PathBuf, u32, Option<String>),
    /// Set the options and scope of the breakpoint at (file, 1-based line), or a breakpoint
    /// with them in this module when the line has none (DBG-05, DBG-07).
    BreakpointOptions(
        PathBuf,
        u32,
        Option<String>,
        ide_debug::wire::BreakpointOptions,
        ide_debug::wire::Scope,
    ),
    /// A tab was opened (its git base is read next).
    TabOpened(PathBuf),
    /// A click on a git change bar: open the file's diff at this one-based line (C-09).
    GitHunk(PathBuf, u32),
    /// A click on the blame gutter: show this commit (full id), from this file (C-09b).
    BlameCommit(PathBuf, String),
    /// "Compare" on the changed-on-disk banner: show the file on disk against the buffer
    /// (B-06, G8).
    Compare(PathBuf),
    /// Tabs, the active tab or a cursor changed: the session is saved soon (B-06).
    SessionChanged,
    /// The mouse moved onto (`Some`) or off an `unquote` the macro viewer marked (C-18).
    MacroHover(Option<u32>),
    /// Trace Calls on the function at (file, 1-based line), from the gutter (C-20).
    TraceCalls(PathBuf, u32),
    /// Vim mode's state for the status bar changed (`None`: Vim mode is off; V-01).
    VimStatus(Option<crate::vim::Status>),
}

/// The tabbed editor area.
pub struct Editors {
    store: DocStore,
    tabs: Vec<Tab>,
    active: Option<usize>,
    root: Option<PathBuf>,
    /// The restored active tab was inserted and its frame not yet drawn (see `render`).
    restore_draw_pending: bool,
    breadcrumbs: Entity<Breadcrumbs>,
    /// Recovered texts waiting for their tab to open.
    pending_recovery: Vec<Recovered>,
    /// Session views for tabs being restored (B-06), applied as each tab opens.
    pending_views: std::collections::HashMap<PathBuf, String>,
    observe_active: Option<Subscription>,
    /// The diagnostic popover last looked at for an explanation (its `Rc` address; N-01).
    popover_seen: usize,
    scratch: String,
    /// Saves in flight (at most one per document from `save`; Save All may add one that
    /// waits for it in ide-doc), and documents a disk change touched meanwhile (checked
    /// again when the save ends: ide-fs's `Deferred`). VSC-01, ADR 1073.
    saving: Vec<InFlight>,
    /// A save asked for while one was in flight: saved again, with the latest text, when it
    /// ends (coalesced: one entry per document).
    save_again: Vec<SaveAgain>,
    /// The large file the user chose "Open Anyway" for (the next open of it skips the ask).
    large_ok: Option<PathBuf>,
    recheck: Vec<DocId>,
    _tick: Task<()>,
    /// The language client (C-04), shared with the services.
    lsp: Option<crate::lsp::Shared>,
    /// The pending `didChange` flush.
    lsp_flush: Option<Task<()>>,
    /// Diagnostics of every file Expert reported (one source for Problems: LS-03).
    problems: crate::problems::Store,
    /// Where jumps started (path, byte offset), for Navigate Back.
    nav_back: Vec<(PathBuf, usize)>,
    /// A jump waiting for its file to open: the exact position.
    pending_jump: Option<(PathBuf, ide_lsp::TextPos)>,
    references_task: Option<Task<()>>,
    /// Files saved and waiting for their first diagnostics since (`s2f.diag`).
    awaiting_diag: Vec<(PathBuf, Instant)>,
    /// The last diagnostics of files that were not open when they arrived (shown when the
    /// file opens; Expert's positions are for the file on disk).
    closed_diags: std::collections::HashMap<PathBuf, Vec<ide_lsp::Diagnostic>>,
    /// Credo's and Dialyzer's latest issues per file (offsets in the file on disk): shown
    /// when the file opens (C-22).
    closed_lint: std::collections::HashMap<
        (PathBuf, crate::problems::Producer),
        Vec<std::sync::Arc<ide_mix::lint::Issue>>,
    >,
    /// The checks' own documentation, for the popover (C-22).
    lint_docs: Rc<crate::problems::LintDocs>,
    /// Problems' fix waiting for its file to open (C-22).
    pending_fix: Option<PathBuf>,
    /// The active editor and cursor the session last heard of.
    session_cursor: Option<(EntityId, usize)>,
    /// The workspace index (P-06): syntactic go to definition.
    index: crate::windex::Handle,
    /// Phoenix and Ecto facts (C-23): HEEx and `~p` navigation, completion and checks.
    framework: crate::phoenix_ui::Facts,
    /// Files to open read-only (toolchain sources reached from the runtime view, E-04).
    read_only_next: Vec<PathBuf>,
    /// The debugger's marks, tooltip, breakpoint editor and inline values (DBG-10).
    debug: debug_marks::EditorDebug,
    /// Evaluate Selection's result card and Trace Calls' marks (C-20).
    live: live_marks::EditorLive,
    /// The gutter's open Run/Debug menu of a test marker (DBG-08).
    test_menu: Option<test_menu::TestMenu>,
    /// The macro viewer's marks and hover, while it watches a file (C-18).
    macro_watch: Option<macro_marks::MacroWatch>,
    /// The keys that insert a completion (ADR 0590; `completion_keys`).
    completion_accept: crate::settings::CompletionAccept,
    /// Vim mode (V-01), when it is on.
    vim: vim_keys::VimKeys,
    /// Editor groups (B-08; ADRs 0770-0772): the split tree, each group's tabs, the focused
    /// group and the rest of the bookkeeping.
    groups: split::Groups,
    /// The editor toggles (line numbers, whitespace, indent guides, inline diagnostics, soft
    /// wrap; B-08, ADR 0778), applied to every view.
    toggles: toggles::Toggles,
    /// `toggles` changed before the views were in a window: applied after the next frame.
    toggles_pending: bool,
    /// Tabs a delete to the trash closed, kept for its Undo (ADR 1092).
    parked: parked::Parked,
}

/// A bulk edit's reparse with what the worker derived from it (ADR 0431).
struct Reparsed {
    done: ide_index::Reparsed,
    folds: Vec<gpui_kit::component::input::FoldRange>,
    outline: FileOutline,
}

/// One open document to compare with its file (off the UI thread).
struct DiskCheck {
    doc: DocId,
    path: PathBuf,
    stamp: DiskStamp,
    /// The watcher paired a rename of this path.
    moved: Option<PathBuf>,
    /// The file `moved` names exists (looked at on the check's thread, when the old name
    /// is gone): a tab follows a rename only onto a file that is there (ADR 1282).
    moved_there: bool,
    /// The buffer's version and text (an O(1) copy), and whether it was clean: a clean
    /// buffer's reload is planned on the check's thread (ADR 1110).
    base: ide_doc::Version,
    rope: ide_doc::Rope,
    clean: bool,
    /// Its number among the tab's reads ([`DiskRead`]), set when it starts.
    nth: u64,
}

/// What a system end's [`Editors::keep_for_system_end`] started with, for
/// [`Editors::finish_system_end`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct KeepUnderWay {
    /// The store's kept texts before this end kept the tabs kept after a Move to Trash.
    held: ide_doc::Held,
}

/// What [`Editors::finish_system_end`] kept.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct KeptForSystemEnd {
    /// Files whose unsaved text is on disk for the next start (kept tabs' included).
    pub kept: usize,
    /// Dirty files whose snapshot was not written by the deadline, or failed.
    pub unwritten: usize,
    /// The snapshot writer finished and was joined (its deletes done).
    pub joined: bool,
}

impl EventEmitter<EditorsEvent> for Editors {}

impl Editors {
    /// No tabs. Starts the store (with recovery snapshots in the data directory) and its
    /// snapshot timer.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = match crate::recovery::instance_dir() {
            Some(dir) => DocStore::with_recovery(dir.clone()).unwrap_or_else(|e| {
                log::warn!("recovery snapshots disabled ({}): {e}", dir.display());
                DocStore::new()
            }),
            None => DocStore::new(),
        };
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, _| this.store.tick()).is_err() {
                    break;
                }
            }
        });
        Self {
            store,
            tabs: Vec::new(),
            active: None,
            root: None,
            restore_draw_pending: false,
            breadcrumbs: cx.new(|_| Breadcrumbs::new()),
            pending_recovery: Vec::new(),
            pending_views: std::collections::HashMap::new(),
            observe_active: None,
            popover_seen: 0,
            scratch: String::new(),
            saving: Vec::new(),
            save_again: Vec::new(),
            large_ok: None,
            recheck: Vec::new(),
            _tick: tick,
            lsp: None,
            lsp_flush: None,
            problems: crate::problems::Store::default(),
            nav_back: Vec::new(),
            pending_jump: None,
            references_task: None,
            awaiting_diag: Vec::new(),
            closed_diags: std::collections::HashMap::new(),
            closed_lint: std::collections::HashMap::new(),
            lint_docs: Rc::default(),
            pending_fix: None,
            session_cursor: None,
            index: crate::windex::Handle::default(),
            framework: crate::phoenix_ui::Facts::default(),
            read_only_next: Vec::new(),
            debug: Default::default(),
            live: Default::default(),
            test_menu: None,
            macro_watch: None,
            completion_accept: Default::default(),
            vim: Default::default(),
            groups: split::Groups::new(),
            toggles: Default::default(),
            toggles_pending: false,
            parked: Default::default(),
        }
    }

    /// Set the project root (for display paths).
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        self.root = root;
    }

    /// The active tab.
    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    /// Snapshots of every open document (O(1) each: rope clones), for project search
    /// overlays: what is searched is the text in the editor, saved or not.
    pub fn open_snapshots(&self) -> Vec<(PathBuf, ide_doc::Snapshot)> {
        self.tabs
            .iter()
            .filter_map(|t| Some((t.path.clone(), self.store.get(t.doc)?.snapshot())))
            .collect()
    }

    /// Whether `path` is open in a tab.
    pub fn is_open(&self, path: &Path) -> bool {
        self.tabs.iter().any(|t| t.path == path)
    }

    /// Applies a project-replace plan's enabled edits to the open tab for `path` as one
    /// editor edit (one undo step), after checking the buffer is still what was planned.
    pub fn apply_file_plan(
        &mut self,
        path: &Path,
        plan: &ide_search::FilePlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return Err("closed since the preview".to_owned());
        };
        if tab.read_only {
            return Err("opened read-only (not UTF-8)".to_owned());
        }
        let Some(doc) = self.store.get(tab.doc) else {
            return Err("closed since the preview".to_owned());
        };
        let version = doc.version().get();
        let checked = match plan.source {
            // The version identifies the text: no copy needed.
            ide_search::Source::Buffer { .. } => plan.check_buffer(version, &[]),
            ide_search::Source::Disk { .. } => {
                let rope = doc.snapshot().rope;
                let mut text = String::with_capacity(rope.len());
                for c in rope.chunks() {
                    text.push_str(c);
                }
                plan.check_buffer(version, text.as_bytes())
            }
        };
        if checked.is_err() {
            return Err("edited since the preview".to_owned());
        }
        let Ok(original) = std::str::from_utf8(plan.original()) else {
            return Err("not UTF-8".to_owned());
        };
        let enabled: Vec<_> = plan.edits().iter().filter(|e| e.enabled).collect();
        let (Some(first), Some(last)) = (enabled.first(), enabled.last()) else {
            return Ok(());
        };
        let span = first.range.start as usize..last.range.end as usize;
        let mut text = String::with_capacity(span.len());
        let mut at = span.start;
        for e in &enabled {
            let Some(r) = plan.replacement_str(e) else {
                return Err("the replacement is not UTF-8".to_owned());
            };
            text.push_str(&original[at..e.range.start as usize]);
            text.push_str(r);
            at = e.range.end as usize;
        }
        text.push_str(&original[at..span.end]);
        let state = tab.state.clone();
        // The highlighter reparses the replaced regions, not the span between the first
        // and the last, and off the UI thread when there are many (ADRs 0431, 0432).
        let parse = tab.parse.clone().filter(|_| enabled.len() >= 2);
        if let Some(parse) = &parse {
            let mut pieces = Vec::with_capacity(enabled.len());
            for e in &enabled {
                let r = e.range.start as usize..e.range.end as usize;
                pieces.push((r, plan.replacement_str(e).unwrap_or_default().to_owned()));
            }
            parse.borrow_mut().split = Some(syntax::Split {
                start: span.start,
                old_end: span.end,
                new_end: span.start + text.len(),
                pieces,
            });
        }
        state.update(cx, |s, cx| {
            let keep = s.selected_range();
            s.set_selected_range(span.clone(), cx);
            s.replace(text, window, cx);
            // Leave the cursor where it was when it was before the edited span.
            if keep.end <= span.start {
                s.set_selected_range(keep, cx);
            }
        });
        if let Some(parse) = &parse {
            parse.borrow_mut().split = None;
        }
        Ok(())
    }

    /// Applies a dependency plan (C-12) to the open tab for `path` as one editor edit (one
    /// undo step), after the plan's own check that the buffer is the text it was made
    /// from. `Err(None)`: the buffer changed (plan again); `Err(Some(why))`: refused.
    pub fn apply_dep_plan(
        &mut self,
        path: &Path,
        plan: &ide_hex::EditPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), Option<String>> {
        let Some(tab) = self.tabs.iter().find(|t| t.path == path) else {
            return Err(None);
        };
        if tab.read_only {
            return Err(Some("mix.exs is open read-only (not UTF-8)".to_owned()));
        }
        let state = tab.state.clone();
        let Some(text) = self.text_of(path) else {
            return Err(None);
        };
        if plan.check(&text).is_err() {
            return Err(None);
        }
        let (Some(first), Some(last)) = (plan.edits.first(), plan.edits.last()) else {
            return Ok(());
        };
        let span = first.range.start..last.range.end;
        let mut repl = String::new();
        let mut at = span.start;
        for e in &plan.edits {
            repl.push_str(&text[at..e.range.start]);
            repl.push_str(&e.text);
            at = e.range.end;
        }
        repl.push_str(&text[at..span.end]);
        let caret = span.start + repl.len();
        state.update(cx, |s, cx| {
            s.set_selected_range(span.clone(), cx);
            s.replace(repl, window, cx);
            s.set_selected_range(caret..caret, cx);
        });
        Ok(())
    }

    /// Number of tabs with unsaved changes (re-checking each against its saved text, so an
    /// edit undone a moment ago does not count).
    /// `(dirty tabs not being saved at their current version, documents with a save in
    /// flight)`: a run after Ctrl+S waits for the save instead of asking (VSC-01).
    pub fn unsaved_counts(&mut self) -> (usize, usize) {
        self.dirty_count();
        let dirty = self
            .tabs
            .iter()
            .filter(|t| t.dirty)
            .filter(|t| {
                let v = self.store.get(t.doc).map(|d| d.version());
                !self
                    .saving
                    .iter()
                    .any(|s| s.doc == t.doc && Some(s.job.version()) == v)
            })
            .count();
        let mut docs: Vec<DocId> = self.saving.iter().map(|s| s.doc).collect();
        docs.sort();
        docs.dedup();
        (dirty, docs.len())
    }

    pub fn dirty_count(&mut self) -> usize {
        for t in &mut self.tabs {
            if let Some(d) = self.store.get_mut(t.doc) {
                t.dirty = d.refresh_dirty();
            }
        }
        self.tabs.iter().filter(|t| t.dirty).count()
    }

    /// Files with unsaved changes (cached dirty flags; for runtime source links, E-04).
    pub fn dirty_paths(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter(|t| t.dirty)
            .map(|t| t.path.clone())
            .collect()
    }

    /// Opens `path` read-only (saving disabled) unless it is already open: toolchain
    /// sources reached from the runtime view (E-04).
    pub fn open_read_only(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_open(&path) {
            self.read_only_next.push(path.clone());
        }
        self.open(path, line, window, cx);
    }

    /// Whether there are no tabs.
    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn display_path(&self, path: &Path) -> SharedString {
        let rel = self
            .root
            .as_deref()
            .and_then(|r| path.strip_prefix(r).ok())
            .unwrap_or(path);
        SharedString::from(rel.to_string_lossy().replace('\\', "/"))
    }

    /// Open `path` (or switch to it) and optionally put the cursor on `line` (0-based).
    pub fn open(
        &mut self,
        path: PathBuf,
        line: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.activate(ix, window, cx);
            if let Some(line) = line {
                self.goto_line(line, window, cx);
            }
            return;
        }
        let read_path = path.clone();
        let missing_ok = self
            .pending_recovery
            .iter()
            .any(|r| r.path.as_deref() == Some(path.as_path()));
        let large_ok = std::mem::take(&mut self.large_ok).is_some_and(|p| p == path);
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::journey::slow_open();
                    // A huge file (an `erl_crash.dump`, a log) is read whole and copied once
                    // more for the editor: ask first (VSC-04, ADR 1078).
                    if !large_ok
                        && let Ok(m) = std::fs::metadata(&read_path)
                        && too_large_to_open(m.len())
                    {
                        return Err(LargeFile(m.len()));
                    }
                    Ok(match load(&read_path, line) {
                        // A recovered file deleted since: open it empty (saving recreates it).
                        Err(e) if missing_ok && e.kind() == std::io::ErrorKind::NotFound => {
                            let f = LoadedFile::decode(Some(read_path.clone()), Vec::new(), None);
                            Ok(loaded(f, &read_path, line, Instant::now()))
                        }
                        r => r,
                    })
                })
                .await;
            let result = match result {
                Ok(r) => r,
                Err(LargeFile(len)) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let msg = format!("{name} is {} MB.", len >> 20);
                    let Ok(answer) = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            &msg,
                            Some(
                                "Iridis reads a file whole into memory to edit it; a file this \
                                 large takes a while and a lot of memory.",
                            ),
                            &["Open Anyway", "Cancel"],
                            cx,
                        )
                    }) else {
                        return;
                    };
                    if answer.await == Ok(0) {
                        this.update_in(cx, |this, window, cx| {
                            this.large_ok = Some(path.clone());
                            this.open(path, line, window, cx);
                        })
                        .ok();
                    }
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| match result {
                Ok(loaded) => {
                    this.insert_tab(path, loaded, line, true, window, cx);
                }
                Err(e) => {
                    log::warn!("open {path:?}: {e}");
                    cx.emit(EditorsEvent::Notice(
                        format!("Could not open {}: {e}", path.display()).into(),
                    ));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Restore tabs from the session (or the command line): `active` (one of `paths`) is
    /// opened and focused first, so `ttw.s1` doesn't wait for the others; then the rest are
    /// read in one background task and inserted around it in `paths` order, without changing
    /// the active tab. Unreadable files are skipped (logged).
    ///
    /// `prefetched` is the active file's read (and parse) started in `main()`. If it has
    /// already finished the tab is inserted now and its path and text are returned (the
    /// caller is the workspace, mid-construction, so no event is sent); otherwise
    /// [`EditorsEvent::RestoredActive`] follows once it is open.
    pub fn restore(
        &mut self,
        paths: Vec<PathBuf>,
        active: Option<PathBuf>,
        prefetched: Option<Receiver<std::io::Result<Loaded>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(PathBuf, SharedString)> {
        let active = active.or_else(|| paths.last().cloned())?;
        let mut pending = prefetched;
        let mut done = None;
        if let Some(rx) = &pending {
            match rx.try_recv() {
                Ok(Ok(loaded)) => {
                    let text = loaded.text.clone();
                    self.insert_tab(active.clone(), loaded, None, true, window, cx);
                    self.restore_draw_pending = true;
                    done = Some((active.clone(), text));
                    pending = None;
                }
                Ok(Err(e)) => {
                    log::warn!("restore {active:?}: {e}");
                    self.restore_draw_pending = true;
                    done = Some((active.clone(), SharedString::new_static("")));
                    pending = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => pending = None,
            }
        }
        let first_done = done.is_some();
        let order = paths.clone();
        cx.spawn_in(window, async move |this, cx| {
            if !first_done {
                let first = active.clone();
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        match pending.and_then(|rx| rx.recv().ok()) {
                            Some(r) => r,
                            None => load(&first, None),
                        }
                    })
                    .await;
                this.update_in(cx, |this, window, cx| match read {
                    Ok(loaded) => {
                        let text = loaded.text.clone();
                        this.insert_tab(active.clone(), loaded, None, true, window, cx);
                        this.restore_draw_pending = true;
                        cx.emit(EditorsEvent::RestoredActive(active.clone(), text));
                    }
                    Err(e) => {
                        log::warn!("restore {active:?}: {e}");
                        this.restore_draw_pending = true;
                        cx.notify();
                        cx.emit(EditorsEvent::RestoredActive(
                            active.clone(),
                            SharedString::new_static(""),
                        ));
                    }
                })
                .ok();
            }
            let rest: Vec<PathBuf> = paths.into_iter().filter(|p| *p != active).collect();
            if rest.is_empty() {
                this.update_in(cx, |this, window, cx| this.apply_restore_plan(window, cx))
                    .ok();
                return;
            }
            let reads = cx
                .background_executor()
                .spawn(async move {
                    rest.into_iter()
                        .map(|p| {
                            let r = load(&p, None);
                            (p, r)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (p, r) in reads {
                    match r {
                        Ok(loaded) => this.insert_tab(p, loaded, None, false, window, cx),
                        Err(e) => log::warn!("restore {p:?}: {e}"),
                    }
                }
                this.reorder(&order);
                this.apply_restore_plan(window, cx);
                cx.emit(EditorsEvent::ActiveChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
        done
    }

    /// Sort tabs into `order` (tabs not in it go last), keeping the active tab active; the
    /// focused group's tabs follow the same order.
    fn reorder(&mut self, order: &[PathBuf]) {
        let active = self.active.map(|a| self.tabs[a].path.clone());
        let rank = |p: &Path| order.iter().position(|o| o == p).unwrap_or(usize::MAX);
        self.tabs.sort_by_key(|t| rank(&t.path));
        self.active = active.and_then(|a| self.tabs.iter().position(|t| t.path == a));
        self.reorder_focused_group(order);
    }

    /// Paths of the open files (each once) and the active one.
    pub fn session_tabs(&self) -> (Vec<PathBuf>, Option<PathBuf>) {
        (
            self.tabs.iter().map(|t| t.path.clone()).collect(),
            self.active().map(|t| t.path.clone()),
        )
    }

    fn insert_tab(
        &mut self,
        path: PathBuf,
        loaded: Loaded,
        line: Option<u32>,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A second open may have raced the first, or the file is open under another path (a
        // symbolic link and its target, `a/../b`): one buffer per file (JB-13).
        if let Some(ix) = self
            .tabs
            .iter()
            .position(|t| t.path == path || (loaded.real.is_some() && t.real == loaded.real))
        {
            if activate {
                self.activate(ix, window, cx);
                if let Some(line) = line
                    && self.tabs[ix].path != path
                {
                    self.goto_line(line, window, cx);
                }
            }
            return;
        }
        if crate::perf_edit::active() {
            crate::perf_edit::tab_inserting(&path, Some(&loaded.timing));
        }
        let lang = languages::for_path(&path);
        let Loaded {
            file,
            text,
            parse,
            real,
            ..
        } = loaded;
        let lossy = file.is_lossy();
        // UTF-16, 8-bit or binary: named in the notice (VSC-25, JB-35; ADR 1113).
        let not_text = file.not_text();
        let toolchain = self.read_only_next.contains(&path);
        let mut read_only = lossy || toolchain;
        self.read_only_next.retain(|p| p != &path);
        let partial = parse.as_ref().is_some_and(|p| p.1);
        let parse = parse.map(|(file, partial)| DocParse::new(file, partial));
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang.id)
                .folding(parse.is_some())
                // No soft wrap (code-editor convention; VS Code's default): wrapping measures
                // every line of the file on the first layout, ~30 ms per 10k lines (ADR 0150).
                .soft_wrap(false)
                .default_value(text)
        });
        if let Some(p) = &parse {
            let factory = syntax::factory(p.clone());
            state.update(cx, |s, cx| s.set_highlighter_factory(factory, cx));
        }
        self.toggles.apply(&state, window, cx);
        let doc = {
            let view = state.read(cx).text().clone();
            match self.store.open_viewed(file, &view) {
                Ok(opened) => opened.id,
                Err(e) => {
                    // The editor changed the text on load: never let it be saved.
                    log::error!(
                        "open {path:?}: the editor's text differs from the file ({e}); read-only"
                    );
                    read_only = true;
                    self.store.create(&view.to_string())
                }
            }
        };
        let providers = (!read_only && self.lsp_wanted(&path)).then(|| {
            let p = TabLsp::new(cx.entity().downgrade(), doc);
            let show = providers::show_document(cx.entity().downgrade());
            state.update(cx, |s, _| p.install(s.lsp_mut(), show));
            p
        });
        if read_only {
            state.update(cx, |s, cx| s.set_readonly(true, cx));
            // A toolchain file says so through the runtime's own notice (ADR 0345).
            if lossy || !toolchain {
                let notice =
                    not_text.map_or("File is not valid UTF-8: opened read-only", |k| k.notice());
                cx.emit(EditorsEvent::Notice(notice.into()));
            }
        } else if let Some(k) = not_text {
            cx.emit(EditorsEvent::Notice(k.notice().into()));
        }
        let sub = cx.subscribe_in(
            &state,
            window,
            |this, state, ev: &InputEditsEvent, window, cx| {
                let t0 = crate::perf_edit::active().then(Instant::now);
                this.on_edits(state, ev, window, cx);
                if let Some(t0) = t0 {
                    crate::perf_edit::part(crate::perf_edit::Part::OnEdits, t0.elapsed());
                }
            },
        );
        let title = SharedString::from(
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let tab = Tab {
            display_path: self.display_path(&path),
            real,
            path: path.clone(),
            title,
            lang,
            state,
            doc,
            parse,
            dirty: false,
            read_only,
            conflict: None,
            deleted: false,
            pause: None,
            full_parse: None,
            reparse: None,
            brackets: None,
            facts_at: None,
            bracket_pair: None,
            lsp: None,
            providers,
            diags: Vec::new(),
            disk_version: self.store.get(doc).map(|d| d.version()),
            diags_moved: false,
            gutter: None,
            git: None,
            blame: None,
            macro_marks: None,
            macro_error: None,
            live_error: None,
            mirrors: Vec::new(),
            heex_task: None,
            reloading: None,
            disk_read: DiskRead::default(),
            file_text_edits: 0,
            _subs: [sub],
        };
        // Tab order lives in the groups (B-08): the document list is in opening order.
        let ix = self.tabs.len();
        self.tabs.push(tab);
        self.place_new_tab(ix, activate, cx);
        // Elixir tabs keep the icon column, where breakpoints go (DBG-10, ADR 0552), so it
        // does not appear (and shift the text) with the first breakpoint.
        if self.tabs[ix].lang.is_elixir() {
            Self::ensure_gutter(&mut self.tabs[ix], cx);
        }
        self.lsp_open_tab(ix);
        self.diags_from_closed(ix, cx);
        if partial {
            self.start_full_parse(ix, cx);
        }
        if let Some(r) = self
            .pending_recovery
            .iter()
            .position(|r| r.path.as_deref() == Some(path.as_path()))
        {
            let rec = self.pending_recovery.swap_remove(r);
            self.apply_recovered(ix, rec, window, cx);
        }
        if crate::perf_edit::active() {
            crate::perf_edit::tab_inserting(&path, None);
        }
        if let Some(view) = self.pending_views.remove(&path)
            && line.is_none()
        {
            session_view::apply_view(&self.tabs[ix].state.clone(), &view, cx);
        }
        cx.emit(EditorsEvent::TabOpened(path.clone()));
        if !activate {
            // Appended: the active index is unchanged.
            return;
        }
        self.activate(ix, window, cx);
        if let Some(line) = line {
            self.goto_line(line, window, cx);
        }
        self.finish_pending_jump(ix, window, cx);
    }

    /// Every editor change: the store adopts the editor's rope; dirty state; pause timer.
    fn on_edits(
        &mut self,
        state: &Entity<EditorState>,
        ev: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An edit under Evaluate Selection's result closes it (C-20; one compare).
        if self.live.result_tab == Some(state.entity_id()) {
            self.live_edited(state.entity_id(), cx);
        }
        let Some(ix) = self.tabs.iter().position(|t| t.state == *state) else {
            return;
        };
        // The file's other views take the edit first (B-08; one emptiness check otherwise).
        if !self.tabs[ix].mirrors.is_empty() {
            self.mirror_edits(ix, ev, window, cx);
        }
        let Some(before) = self.store.get(self.tabs[ix].doc).map(|d| d.rope().clone()) else {
            return;
        };
        // Vim's marks and insert session follow the edit; it reads the text before it.
        self.vim_observed(state, &before, ev, cx);
        let tab = &mut self.tabs[ix];
        let Some(doc) = self.store.get_mut(tab.doc) else {
            return;
        };
        // The text before the edit (O(1)), for the line-ending check (ADR 1112) and Vim.
        let synced = doc.sync_from_view(ev.edits().iter().map(|(e, after)| ViewEdit {
            start: e.start_byte,
            old_end: e.old_end_byte,
            new_end: e.new_end_byte,
            after,
        }));
        let resynced = synced.is_err();
        if let Err(e) = synced {
            log::error!(
                "{}: view sync failed ({e}); resyncing from the editor",
                tab.title
            );
            let _ = doc.resync_from_view(state.read(cx).text());
        }
        let dirty = doc.is_dirty();
        let reloaded = tab.reloading.is_some();
        let file_text = tab.file_text_edits > 0;
        tab.file_text_edits = tab.file_text_edits.saturating_sub(1);
        if dirty != tab.dirty && !reloaded {
            tab.dirty = dirty;
            cx.emit(EditorsEvent::DirtyChanged);
            cx.notify();
        }
        // A bulk edit left its reparse for a worker (ADR 0431).
        let job = tab.parse.as_ref().and_then(|p| p.borrow_mut().job.take());
        if let Some(job) = job {
            self.start_reparse(ix, job, cx);
        }
        let tab = &mut self.tabs[ix];
        let snippet = tab
            .providers
            .as_ref()
            .is_some_and(|p| !p.snippets.borrow().is_empty());
        let state = state.clone();
        // The language client's share of the keystroke (C-04; ADR 0241): a timer at most
        // once per FLUSH, and moving diagnostics when the file has any.
        let t0 = crate::perf_edit::active().then(Instant::now);
        self.lsp_note_edit(ix, cx);
        self.diags_follow_edits(ix, ev.edits(), cx);
        if resynced {
            self.git_rediff(ix, cx);
        } else if !reloaded {
            // A reload diffs against git again when it lands (`reload_landed`).
            self.git_follow_edits(ix, ev.edits(), cx);
        }
        self.blame_follow_edits(ix, ev.edits());
        self.debug_follow_edits(ix, ev.edits(), cx);
        if reloaded && let Some((_, after)) = ev.edits().last() {
            let after = after.clone();
            self.reload_edit_synced(ix, &after, window, cx);
        } else if !resynced
            && !file_text
            // New line breaks take the file's ending (VSC-13, JB-14, ZED-10; ADR 1112).
            // Converted: the converted edit's own event comes next and carries on.
            && self.match_line_endings(ix, &before, ev, window, cx)
        {
            // A multi-line snippet was converted: its placeholder moves with the `\r`s.
            if snippet && let [(e, after)] = ev.edits() {
                let inserted = after.slice(e.start_byte..e.new_end_byte).to_string();
                let nl = self.store.get(self.tabs[ix].doc).map(|d| d.newline());
                self.select_snippet_placeholder(ix, e.start_byte, &inserted, nl, cx);
            }
            return;
        }
        if snippet && let [(e, after)] = ev.edits() {
            let inserted = after.slice(e.start_byte..e.new_end_byte).to_string();
            self.select_snippet_placeholder(ix, e.start_byte, &inserted, None, cx);
        }
        if let Some(t0) = t0
            && self.tabs[ix].lsp.is_some()
        {
            crate::perf_edit::lsp_sample(crate::perf_edit::LspSample::Keystroke, t0.elapsed());
        }
        let tab = &mut self.tabs[ix];
        tab.pause = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            this.update_in(cx, |this, window, cx| {
                let t0 = crate::perf_edit::active().then(Instant::now);
                this.on_pause(&state, window, cx);
                if let Some(t0) = t0 {
                    crate::perf_edit::part(crate::perf_edit::Part::Pause, t0.elapsed());
                }
            })
            .ok();
        }));
    }

    /// Typing paused: dirty re-check (undo to the saved text), symbols, outline, crumbs.
    fn on_pause(
        &mut self,
        state: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.state == *state) else {
            return;
        };
        let tab = &mut self.tabs[ix];
        tab.pause = None;
        let Some(doc) = self.store.get_mut(tab.doc) else {
            return;
        };
        let dirty = doc.refresh_dirty();
        if dirty != tab.dirty {
            tab.dirty = dirty;
            cx.emit(EditorsEvent::DirtyChanged);
            cx.notify();
        }
        if let Some(parse) = &tab.parse {
            let mut p = parse.borrow_mut();
            // While a bulk edit's reparse runs, its install refreshes symbols and outline.
            if !p.partial && !p.file.is_interpolated() {
                // Guard: the parse must be the document's text (~40 µs per MB).
                if *doc.rope() != p.file.text() {
                    log::error!(
                        "{}: parse out of step with the document; reparsing",
                        tab.title
                    );
                    p.file.set_text(&doc.text_string());
                }
                p.file.refresh_symbols();
                let outline = adapter::outline_of(&p.file);
                drop(p);
                cx.emit(EditorsEvent::Outline(tab.path.clone(), outline));
            }
        }
        if crate::exunit_ui::is_test_file(&self.tabs[ix].path) {
            cx.emit(EditorsEvent::TestFileEdited(self.tabs[ix].path.clone()));
        }
        if !self.tabs[ix].mirrors.is_empty() {
            self.check_mirrors(ix, window, cx);
        }
        self.diags_pause(ix, cx);
        self.heex_check(ix, cx);
        if self.active == Some(ix) {
            self.update_cursor_facts(cx);
        }
    }

    /// Every tab's path and unsaved state, in tab order (the journey probe; ADR 0620).
    pub fn journey_tabs(&self) -> Vec<(PathBuf, bool)> {
        self.tabs
            .iter()
            .map(|t| (t.path.clone(), t.dirty))
            .collect()
    }

    /// The current text of the open file at `path` (unsaved edits included).
    pub fn text_of(&self, path: &Path) -> Option<String> {
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        self.store.get(tab.doc).map(|d| d.text_string())
    }

    /// The open test files (`*_test.exs`), for their gutter markers.
    pub fn test_tabs(&self) -> Vec<PathBuf> {
        self.tabs
            .iter()
            .filter(|t| crate::exunit_ui::is_test_file(&t.path))
            .map(|t| t.path.clone())
            .collect()
    }

    /// Sets the test markers of the open file at `path` (zero-based rows, sorted). The
    /// editor repaints only when they changed.
    pub fn set_test_marks(
        &mut self,
        path: &Path,
        marks: &[(usize, crate::exunit_ui::gutter::Mark)],
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.path == path) else {
            return;
        };
        if tab.gutter.is_none() && marks.is_empty() {
            return;
        }
        let g = Self::ensure_gutter(tab, cx);
        let mut cur = g.tests.borrow_mut();
        if cur.as_slice() == marks {
            return;
        }
        cur.clear();
        cur.extend_from_slice(marks);
        drop(cur);
        tab.state.update(cx, |_, cx| cx.notify());
    }

    /// The active tab's path and cursor line (one-based), for "run test at cursor".
    pub fn cursor_line(&self, cx: &App) -> Option<(PathBuf, u32)> {
        let tab = self.active()?;
        let line = tab.state.read(cx).cursor_position().line;
        Some((tab.path.clone(), line + 1))
    }

    /// A press in the active editor: on a test marker of the gutter, run it (and keep the
    /// editor from handling the press).
    fn gutter_press(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) -> bool {
        use gpui_kit::component::input::{GutterColumn, InputHitArea};
        let Some(tab) = self.active() else {
            return false;
        };
        let Some(hit) = tab.state.read(cx).hit_test(ev.position) else {
            return false;
        };
        let (column, Some(row)) = (hit.area, hit.row) else {
            return false;
        };
        match column {
            InputHitArea::Gutter {
                column: Some(GutterColumn::Icons),
                ..
            } => {}
            InputHitArea::Gutter {
                column: Some(GutterColumn::Decorations),
                ..
            } => return self.git_strip_press(row, cx),
            InputHitArea::Gutter {
                column: Some(GutterColumn::LineNumbers),
                ..
            } => return self.debug_gutter_press(row, Some(GutterColumn::LineNumbers), cx),
            _ => return false,
        }
        // A traced function's mark opens its popover (C-20); breakpoints stay on the line
        // numbers and on rows without a trace.
        if self.trace_gutter_press(row, ev, cx) {
            return true;
        }
        let Some(tab) = self.active() else {
            return false;
        };
        let marked = tab
            .gutter
            .as_ref()
            .is_some_and(|(_, g)| g.tests.borrow().binary_search_by_key(&row, |m| m.0).is_ok());
        // A breakpoint on a test's line wins the column (it is drawn there): clear it first.
        let debug = tab
            .gutter
            .as_ref()
            .is_some_and(|(_, g)| g.debug.borrow().binary_search_by_key(&row, |m| m.0).is_ok());
        if marked && !debug {
            let path = tab.path.clone();
            self.test_menu = None;
            cx.emit(if ev.modifiers.alt {
                EditorsEvent::GutterDebug(path, row)
            } else {
                EditorsEvent::GutterRun(path, row)
            });
            return true;
        }
        self.debug_gutter_press(row, Some(GutterColumn::Icons), cx)
    }

    /// Runs a bulk edit's reparse on a worker and installs it (ADR 0431). The worker also
    /// derives the folds and the outline, so the install on the UI thread is a swap. A newer
    /// reparse replaces this task (dropping it cancels the old install, which would be
    /// stale).
    fn start_reparse(&mut self, ix: usize, job: ide_index::Reparse, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        let state = tab.state.clone();
        tab.reparse = Some(cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let bytes = job.len();
            let done = cx
                .background_executor()
                .spawn(async move {
                    let done = job.run();
                    let mut folds = Vec::new();
                    done.folds_into(0..=u32::MAX, &mut folds);
                    let folds = syntax::fold_ranges(&folds);
                    let outline = adapter::from_symbols(done.symbols(), done.text());
                    Reparsed {
                        done,
                        folds,
                        outline,
                    }
                })
                .await;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            this.update(cx, |this, cx| {
                let t = crate::perf_edit::active().then(Instant::now);
                this.install_reparse(&state, done, bytes, ms, cx);
                if let Some(t) = t {
                    crate::perf_edit::part(crate::perf_edit::Part::Install, t.elapsed());
                }
            })
            .ok();
        }));
    }

    fn install_reparse(
        &mut self,
        state: &Entity<EditorState>,
        r: Reparsed,
        bytes: usize,
        ms: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.state == *state) else {
            return;
        };
        let tab = &mut self.tabs[ix];
        tab.reparse = None;
        let Some(parse) = tab.parse.clone() else {
            return;
        };
        let Reparsed {
            done,
            folds,
            outline,
        } = r;
        let (installed, retired) = parse.borrow_mut().file.install(done);
        // Freeing the replaced tree takes milliseconds: not on this thread.
        cx.background_executor()
            .spawn(async move { drop(retired) })
            .detach();
        log::debug!(
            "{}: reparse of {bytes} bytes in {ms:.1} ms (background): {installed:?}",
            tab.title
        );
        let (folds, outline) = match installed {
            ide_index::Installed::Stale => return,
            ide_index::Installed::Current => (folds, outline),
            // Typed into meanwhile: the folds and the outline of the text now.
            ide_index::Installed::Replayed => {
                let mut p = parse.borrow_mut();
                p.file.refresh_symbols();
                (syntax::fold_candidates(&p), adapter::outline_of(&p.file))
            }
        };
        for m in &tab.mirrors {
            let folds = folds.clone();
            m.state
                .update(cx, |s, cx| s.apply_highlighter_fold_candidates(folds, cx));
        }
        state.update(cx, |s, cx| {
            s.apply_highlighter_fold_candidates(folds, cx);
            cx.notify();
        });
        cx.emit(EditorsEvent::Outline(tab.path.clone(), outline));
        if self.active == Some(ix) {
            self.update_cursor_facts(cx);
        }
    }

    /// Parses a partially parsed tab's whole text in the background, then installs it.
    fn start_full_parse(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        let (Some(parse), Some(doc)) = (tab.parse.clone(), self.store.get(tab.doc)) else {
            return;
        };
        let rope = doc.rope().clone();
        let edits = parse.borrow().edits;
        let state = tab.state.clone();
        tab.full_parse = Some(cx.spawn(async move |this, cx| {
            let t0 = Instant::now();
            let file = cx
                .background_executor()
                .spawn(async move {
                    let mut s = String::with_capacity(rope.len());
                    for c in rope.chunks() {
                        s.push_str(c);
                    }
                    ParsedFile::new(s)
                })
                .await;
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            this.update(cx, |this, cx| {
                this.install_full_parse(&state, file, edits, ms, cx)
            })
            .ok();
        }));
    }

    fn install_full_parse(
        &mut self,
        state: &Entity<EditorState>,
        file: ParsedFile,
        edits: u64,
        ms: f64,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.tabs.iter().position(|t| t.state == *state) else {
            return;
        };
        let tab = &mut self.tabs[ix];
        tab.full_parse = None;
        let Some(parse) = tab.parse.clone() else {
            return;
        };
        if parse.borrow().edits != edits {
            // Edited while parsing: parse the current text again.
            self.start_full_parse(ix, cx);
            return;
        }
        log::info!("{}: full parse in {ms:.1} ms (background)", tab.title);
        {
            let mut p = parse.borrow_mut();
            p.file = file;
            p.partial = false;
        }
        let folds = syntax::fold_candidates(&parse.borrow());
        for m in &tab.mirrors {
            let folds = folds.clone();
            m.state
                .update(cx, |s, cx| s.apply_highlighter_fold_candidates(folds, cx));
        }
        state.update(cx, |s, cx| s.apply_highlighter_fold_candidates(folds, cx));
        let outline = adapter::outline_of(&parse.borrow().file);
        cx.emit(EditorsEvent::Outline(tab.path.clone(), outline));
        if self.active == Some(ix) {
            self.update_cursor_facts(cx);
        }
    }

    /// Bracket pair at the cursor and breadcrumbs, recomputed only when the cursor or the
    /// parse changed.
    fn update_cursor_facts(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.active else {
            self.breadcrumbs
                .update(cx, |b, cx| b.set(SharedString::new_static(""), None, cx));
            return;
        };
        let tab = &mut self.tabs[ix];
        let path = tab.display_path.clone();
        let Some(parse) = tab.parse.clone() else {
            self.breadcrumbs.update(cx, |b, cx| b.set(path, None, cx));
            return;
        };
        let cursor = tab.state.read(cx).cursor();
        let p = parse.borrow();
        let fresh = !p.partial && !p.file.symbols_stale();
        let key = (cursor, p.file.version(), fresh);
        if tab.facts_at == Some(key) {
            return;
        }
        tab.facts_at = Some(key);
        // An interpolated tree (a bulk edit's reparse in flight) has no reliable pairs.
        let pair = if cursor <= p.file.text().len() && !p.file.is_interpolated() {
            p.file.matching_pair(cursor)
        } else {
            None
        };
        if pair != tab.bracket_pair {
            tab.bracket_pair = pair.clone();
            let color = cx.theme().muted_foreground;
            let decos: Vec<RangeDecoration> = pair
                .into_iter()
                .flat_map(|(a, b)| [a, b])
                .map(|r| {
                    RangeDecoration::new(r)
                        .with_style(RangeDecorationStyle::Frame)
                        .with_color(color)
                })
                .collect();
            match &tab.brackets {
                Some(c) => c.set(decos, cx),
                None => {
                    let c = tab
                        .state
                        .update(cx, |s, cx| s.create_range_decorations_collection(decos, cx));
                    tab.brackets = Some(c);
                }
            }
        }
        // Stale symbols (typing): keep the last crumbs until the pause refreshes them.
        if fresh {
            let crumbs = adapter::crumbs(&p.file, cursor);
            drop(p);
            self.breadcrumbs
                .update(cx, |b, cx| b.set(path, Some(crumbs), cx));
        }
    }

    /// Makes document `ix` the active one (its view in the focused group is the owner,
    /// `split::show_entry`) and focuses its editor.
    fn make_active(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.active = Some(ix);
        if let Some(tab) = self.tabs.get_mut(ix) {
            // The crumbs show the previous file: recompute them for this one.
            tab.facts_at = None;
            let state = tab.state.clone();
            focus_editor(&state, window, cx);
            syntax::set_focused(tab.parse.clone());
            self.observe_active = Some(cx.observe(&state, |this, state, cx| {
                this.update_cursor_facts(cx);
                this.vim_caret_moved(&state, cx);
                this.explain_popover(cx);
                // The session keeps the cursor (B-06): say so only when it moved.
                let at = (state.entity_id(), state.read(cx).cursor());
                if this.session_cursor != Some(at) {
                    this.session_cursor = Some(at);
                    cx.emit(EditorsEvent::SessionChanged);
                }
            }));
        }
        self.update_cursor_facts(cx);
        self.vim_refresh(cx);
        cx.emit(EditorsEvent::ActiveChanged);
        cx.notify();
    }

    /// Focus the active editor.
    pub fn focus_active(&self, window: &mut Window, cx: &mut App) {
        if let Some(tab) = self.active() {
            focus_editor(&tab.state.clone(), window, cx);
        }
    }

    /// Move the active editor's cursor to `line` (0-based), centered when it was not already
    /// comfortably in view (a debugger stop, a definition, a search hit: IntelliJ and Xcode
    /// centre a jump; the editor alone reveals it at the edge, with nothing after it).
    pub fn goto_line(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tab) = self.active() {
            let state = tab.state.clone();
            let laid_out = state.update(cx, |s, cx| {
                s.set_cursor_position(Position { line, character: 0 }, window, cx);
                center_line(s, line as usize, cx)
            });
            if !laid_out {
                center_after_layout(state, line as usize, CENTER_TRIES, window);
            }
        }
    }

    /// Toggle comments on the lines of the active Elixir or HEEx editor's selection (one
    /// undoable edit): `#` in Elixir, `<%!-- --%>` in a `.heex` file and inside `~H`
    /// (ZED-06, ADR 1137).
    pub fn toggle_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active() else { return };
        let template = tab.lang.is_heex();
        if !tab.lang.is_elixir() && !template {
            cx.emit(EditorsEvent::Notice(
                "Toggle Comment works in Elixir and HEEx files".into(),
            ));
            return;
        }
        if tab.read_only {
            return;
        }
        let state = tab.state.clone();
        let left;
        let planned = {
            let s = state.read(cx);
            let rope = s.text();
            let sel = s.selected_range();
            let lt = ide_doc::ropey::LineType::LF;
            let first = rope.byte_to_line_idx(sel.start, lt);
            let mut last = rope.byte_to_line_idx(sel.end, lt);
            if sel.end > sel.start && last > first && rope.line_to_byte_idx(last, lt) == sel.end {
                last -= 1;
            }
            let start = rope.line_to_byte_idx(first, lt);
            let end = if last + 1 < rope.len_lines(lt) {
                rope.line_to_byte_idx(last + 1, lt) - 1
            } else {
                rope.len()
            };
            let mut old = String::with_capacity(end - start);
            for c in rope.slice(start..end).chunks() {
                old.push_str(c);
            }
            let lead = old.len() - old.trim_start_matches([' ', '\t']).len();
            let style = if template {
                ide_index::CommentStyle::Heex
            } else if rope.len() > 0 {
                let src = crate::vim::search::flat(rope);
                ide_index::comment_style_at(&src, start + lead, false)
            } else {
                ide_index::CommentStyle::Hash
            };
            left = ide_index::toggle_comments(&old, style, &mut self.scratch);
            (self.scratch != old).then(|| {
                // Keep a bare cursor on its line: shift it by its line's change.
                let first_line_old = old.split('\n').next().map_or(0, str::len);
                let first_line_new = self.scratch.split('\n').next().map_or(0, str::len);
                let shift = first_line_new as isize - first_line_old as isize;
                ((start..end, self.scratch.clone()), shift, sel)
            })
        };
        if left > 0 {
            cx.emit(EditorsEvent::Notice(
                crate::vim::heex_stuck_notice(left).into(),
            ));
        }
        let Some((lines, cursor_shift, sel)) = planned else {
            return;
        };
        let ((range, new_text), shift) = (lines, cursor_shift);
        let new_len = new_text.len();
        state.update(cx, |s, cx| {
            s.set_selected_range(range.clone(), cx);
            s.replace(new_text, window, cx);
            if sel.is_empty() {
                let at = (sel.start as isize + shift)
                    .clamp(range.start as isize, (range.start + new_len) as isize);
                s.set_selected_range(at as usize..at as usize, cx);
            } else {
                s.set_selected_range(range.start..range.start + new_len, cx);
            }
        });
    }

    /// Fold or unfold every region of the active editor.
    pub fn fold_all(&mut self, fold: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.active() {
            tab.state.update(cx, |s, cx| {
                if fold {
                    s.fold_all(cx)
                } else {
                    s.unfold_all(cx)
                }
            });
        }
    }

    /// Save the active tab.
    pub fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.active {
            self.save(ix, false, None, window, cx);
        }
    }

    /// Save tab `ix` on a background thread. With `force`, overwrite even if the file changed
    /// on disk. `then_close` closes the tab after a successful save.
    fn save(
        &mut self,
        ix: usize,
        force: bool,
        then_close: Option<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        // One save in flight per document (VSC-01): a save asked for meanwhile runs when it
        // ends, with the text as it is then.
        if self.is_saving(tab.doc) {
            let doc = tab.doc;
            match self.save_again.iter_mut().find(|a| a.doc == doc) {
                Some(a) => {
                    a.force |= force;
                    a.close |= then_close.is_some();
                }
                None => self.save_again.push(SaveAgain {
                    doc,
                    force,
                    close: then_close.is_some(),
                }),
            }
            return;
        }
        let Some(doc) = self.store.get(tab.doc) else {
            return;
        };
        let job = match doc.save_job() {
            Ok(j) if force => j.force(),
            Ok(j) => j,
            Err(SaveError::ReadOnly) => {
                cx.emit(EditorsEvent::Notice(
                    "This file was opened read-only (not UTF-8)".into(),
                ));
                return;
            }
            Err(e) => {
                cx.emit(EditorsEvent::Notice(format!("Cannot save: {e}").into()));
                return;
            }
        };
        self.run_save(ix, job, then_close, window, cx);
    }

    /// Runs `job`, a save of tab `ix`'s document, on a background thread and records its
    /// result. A save whose file moved before it ended is made again where the file is now
    /// (ADR 1380), still in flight for the quit and the system end.
    fn run_save(
        &mut self,
        ix: usize,
        job: SaveJob,
        then_close: Option<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let path = tab.path.clone();
        let state = tab.state.clone();
        let doc_id = tab.doc;
        let version = job.version();
        self.saving.push(InFlight {
            doc: doc_id,
            job: job.clone(),
        });
        // Expert has the text being saved before it hears of the save.
        self.lsp_flush_tab(ix);
        crate::perf::mark(crate::perf::Phase::SaveIssued);
        let issued = Instant::now();
        let captured = job.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (result, written) = cx
                .background_executor()
                .spawn(async move {
                    crate::journey::slow_save(job.path());
                    (job.run(), Instant::now())
                })
                .await;
            // A save that failed because its file moved first (the old path was gone) is
            // made where the file is now, without a question about the old name.
            if result.is_err() {
                let again = this.update_in(cx, |this, window, cx| {
                    let ix = this.tabs.iter().position(|t| t.state == state)?;
                    this.follow_rename_reported_during_save(ix, cx);
                    let doc = this.store.get(this.tabs[ix].doc)?;
                    let again = doc.save_job_after_move(&captured)?;
                    this.run_save(ix, again, then_close, window, cx);
                    this.save_ended(doc_id, version, false, window, cx);
                    Some(())
                });
                if matches!(again, Ok(Some(()))) {
                    return;
                }
            }
            match result {
                Ok(done) => {
                    this.update_in(cx, |this, window, cx| {
                        let Some(ix) = this.tabs.iter().position(|t| t.state == state) else {
                            this.save_ended(doc_id, version, true, window, cx);
                            return;
                        };
                        let left = this.heed_save_result(ix, &done);
                        this.follow_rename_reported_during_save(ix, cx);
                        let v = done.version();
                        let finished = this
                            .store
                            .get_mut(this.tabs[ix].doc)
                            .map(|doc| (doc.finish_save(done), doc.is_dirty()));
                        match finished {
                            Some((Finished::Moved(again), _)) => {
                                // The file moved while the save ran (ADR 1380).
                                if let Some(left) = left {
                                    cx.emit(EditorsEvent::Notice(left.into()));
                                }
                                this.run_save(ix, again, then_close, window, cx);
                                this.save_ended(doc_id, version, true, window, cx);
                                return;
                            }
                            Some((Finished::Saved, dirty)) => {
                                this.tabs[ix].disk_version = Some(v);
                                this.tabs[ix].dirty = dirty;
                            }
                            None => {}
                        }
                        let tab = &mut this.tabs[ix];
                        tab.conflict = None;
                        tab.deleted = false;
                        let saved = tab.path.clone();
                        this.lsp_saved(ix, issued);
                        let tab = &this.tabs[ix];
                        cx.emit(EditorsEvent::DirtyChanged);
                        cx.emit(EditorsEvent::Saved(saved, written));
                        let saved_note = match left {
                            Some(left) => format!("Saved {}; {left}", tab.title),
                            None => format!("Saved {}", tab.title),
                        };
                        cx.emit(EditorsEvent::Notice(saved_note.into()));
                        cx.notify();
                        let close = then_close.is_some() && !this.tabs[ix].dirty;
                        // After the stamp is the new file's: the recheck and the coalesced
                        // save compare against our own write, never the file before it.
                        this.save_ended(doc_id, version, true, window, cx);
                        if close && let Some(ix) = this.tabs.iter().position(|t| t.state == state) {
                            this.remove_tab(ix, window, cx);
                        }
                    })
                    .ok();
                }
                Err(SaveError::Conflict { current }) => {
                    this.update_in(cx, |this, window, cx| {
                        this.save_ended(doc_id, version, false, window, cx)
                    })
                    .ok();
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let (msg, answers): (String, &[&str]) = if current.is_some() {
                        (
                            format!("{name} changed on disk since it was opened."),
                            &["Overwrite", "Reload from Disk", "Cancel"],
                        )
                    } else {
                        (
                            format!("{name} was deleted on disk."),
                            &["Save Anyway", "Cancel"],
                        )
                    };
                    let Ok(answer) = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            &msg,
                            Some("Your unsaved edits are still in the editor."),
                            answers,
                            cx,
                        )
                    }) else {
                        return;
                    };
                    let Ok(choice) = answer.await else { return };
                    this.update_in(cx, |this, window, cx| {
                        let Some(ix) = this.tabs.iter().position(|t| t.state == state) else {
                            return;
                        };
                        match (current.is_some(), choice) {
                            (_, 0) => this.save(ix, true, then_close, window, cx),
                            (true, 1) => this.reload(ix, window, cx),
                            _ => {}
                        }
                    })
                    .ok();
                }
                Err(e) => {
                    this.update_in(cx, |this, window, cx| {
                        this.save_ended(doc_id, version, false, window, cx)
                    })
                    .ok();
                    log::warn!("save {path:?}: {e}");
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    // The file on disk was not changed (ADR 1070); the edits stay in the
                    // dirty buffer. A write-protected file offers to make it writable.
                    let read_only =
                        matches!(&e, SaveError::Io(io) if ide_write::is_read_only_file(io));
                    let (msg, answers): (String, &[&str]) = match &e {
                        SaveError::Io(_) if read_only => (
                            format!("{name} is read-only."),
                            &["Make Writable and Save", "Cancel"],
                        ),
                        SaveError::Io(io) => (
                            format!("Couldn't save {name}: {}", ide_write::describe(io)),
                            &["OK"],
                        ),
                        e => (format!("Couldn't save {name}: {e}"), &["OK"]),
                    };
                    let Ok(answer) = this.update_in(cx, |_, window, cx| {
                        window.prompt(
                            PromptLevel::Critical,
                            &msg,
                            Some("Your edits are still in the editor."),
                            answers,
                            cx,
                        )
                    }) else {
                        return;
                    };
                    let Ok(choice) = answer.await else { return };
                    if read_only && choice == 0 {
                        this.update_in(cx, |this, window, cx| {
                            if let Err(e) = ide_write::make_writable(&path) {
                                cx.emit(EditorsEvent::Notice(
                                    format!("Could not make {name} writable: {e}").into(),
                                ));
                                return;
                            }
                            if let Some(ix) = this.tabs.iter().position(|t| t.state == state) {
                                this.save(ix, false, then_close, window, cx);
                            }
                        })
                        .ok();
                    }
                }
            }
        })
        .detach();
    }

    /// What a save's result of tab `ix` says beyond the save. A move of its file that the
    /// save saw inside its write (ADR 1402; another program's rename that the watcher
    /// cannot pair once the save made the old name again) becomes the tab's pending rename,
    /// followed next by [`follow_rename_reported_during_save`](Self::follow_rename_reported_during_save),
    /// when the file stayed in the project (a file moved out of it, to a trash or another
    /// folder, is not followed: the save stays at the old name, as before). A copy an
    /// earlier save left at the file's old name that could not go to the trash (ADR 1400) is
    /// logged, and returned as a note for the user.
    fn heed_save_result(&mut self, ix: usize, done: &SaveDone) -> Option<String> {
        let left = done.stray_left().map(|stray| {
            log::warn!("save: {stray:?} was left at its old name: it could not go to the trash");
            let name = stray
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            format!(
                "a copy was left at {name} (it could not go to the {})",
                ide_fs::delete::Trash::display_name()
            )
        });
        let (Some(to), Some(tab)) = (done.moved_to(), self.tabs.get(ix)) else {
            return left;
        };
        if tab.path != done.path() || tab.disk_read.moved.is_some() {
            return left;
        }
        let inside = match self.root.as_deref() {
            Some(root) => to.starts_with(root),
            None => to.parent() == done.path().parent(),
        };
        if inside {
            log::info!(
                "{} was moved to {} inside its save's write: followed",
                tab.path.display(),
                to.display()
            );
            self.tabs[ix].disk_read.moved = Some(to.to_path_buf());
        } else {
            log::info!(
                "{} was moved out of the project inside its save's write: not followed",
                tab.path.display()
            );
        }
        left
    }

    /// A save of tab `ix` ended: a rename of its file the watcher reported meanwhile (put
    /// off while the save ran, ADR 1252) is followed now, before the save is finished, so a
    /// save that wrote the old name after the move is made again at the new one and the file
    /// it left at the old name goes (ADR 1380). Its stale check is no reason to wait: the
    /// save that follows checks the new file itself.
    fn follow_rename_reported_during_save(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let Some(to) = tab.disk_read.moved.clone() else {
            return;
        };
        if to == tab.path {
            self.tabs[ix].disk_read.moved = None;
            return;
        }
        log::info!(
            "{} was renamed to {} while its save ran: followed",
            tab.path.display(),
            to.display()
        );
        self.move_tab(ix, to, cx);
    }

    fn is_saving(&self, doc: DocId) -> bool {
        self.saving.iter().any(|s| s.doc == doc)
    }

    /// Replace tab `ix`'s text with the file on disk (discarding edits), read off the UI
    /// thread.
    fn reload(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let (doc, path) = (tab.doc, tab.path.clone());
        let Some((base, rope)) = self.store.get(doc).map(|d| (d.version(), d.rope().clone()))
        else {
            return;
        };
        // A reload always reads (the user asked, or a read found the buffer moved on): a
        // check in flight is superseded, its result dropped.
        let nth = self.tabs[ix].disk_read.start(Instant::now());
        let token = reload::InFlight::start();
        cx.spawn_in(window, async move |this, cx| {
            let _token = token;
            let read = cx
                .background_executor()
                .spawn(async move { reload::reread(&path, base, rope) })
                .await;
            this.update_in(cx, |this, window, cx| {
                if !this.disk_read_landed(doc, nth) {
                    return;
                }
                if let Some(ix) = this.tabs.iter().position(|t| t.doc == doc) {
                    this.apply_reload(ix, read, window, cx);
                }
                this.disk_read_again(doc, window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Puts a reread file's text in tab `ix` (ADR 1110): as one undoable edit when the
    /// buffer is still the text the edit was planned from, every view keeping its cursor
    /// and scroll; whole otherwise (a file over the diff limit, or a buffer changed since the
    /// read but back to its saved text, which is the file read), still keeping each view's
    /// cursor and scroll. The
    /// document is clean afterwards. A buffer typed in since the read is never replaced: it
    /// gets the changed-on-disk banner instead (ADR 1187); one saved since is read again
    /// (ADR 1204).
    fn apply_reload(
        &mut self,
        ix: usize,
        read: std::io::Result<reload::Reread>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(ix) else { return };
        let read = match read {
            Ok(r) => r,
            Err(e) => {
                cx.emit(EditorsEvent::Notice(
                    format!("Could not reload: {e}").into(),
                ));
                return;
            }
        };
        let reload::Reread { file, base, plan } = read;
        let lossy = file.is_lossy();
        if lossy
            && !tab.read_only
            && let Some(kind) = file.not_text()
        {
            cx.emit(EditorsEvent::Notice(kind.notice().into()));
        }
        let state = tab.state.clone();
        let doc = tab.doc;
        let current = self.store.get(doc).is_some_and(|d| d.version() == base);
        // A reload in flight is replaced by this one (its edit, if any, is in the editor).
        self.tabs[ix].reloading = None;
        // Typed while the file was read (ADR 1187): the read was planned for a buffer that is
        // gone, and replacing the text would throw the keystrokes away. Ask instead, with the
        // changed-on-disk banner (Reload, Keep mine, Compare).
        if !current && self.store.get_mut(doc).is_some_and(|d| d.refresh_dirty()) {
            log::info!(
                "{} was edited while it was reloaded: asking",
                self.tabs[ix].path.display()
            );
            let now = file
                .stamp()
                .or_else(|| self.store.get(doc).and_then(|d| d.disk_stamp()));
            self.tabs[ix].dirty = true;
            self.tabs[ix].conflict = now;
            self.tabs[ix].deleted = false;
            cx.emit(EditorsEvent::DirtyChanged);
            cx.notify();
            return;
        }
        // Clean, but not the buffer the read was planned for (ADR 1204): the user typed and
        // saved while the file was read (or typed and undid). The read may then be older than
        // the save, and putting it in would show text that is not on disk, marked clean.
        // Unless the read is the file the document last saw (its content is the buffer's),
        // read again, for the buffer as it is now.
        if !current {
            let seen = self.store.get(doc).and_then(|d| d.disk_stamp());
            let same = matches!(
                (file.stamp(), seen),
                (Some(a), Some(b)) if a.len == b.len && a.hash == b.hash
            );
            if !same {
                log::info!(
                    "{} changed while it was reloaded: reading it again",
                    self.tabs[ix].path.display()
                );
                self.reload(ix, window, cx);
                return;
            }
        }
        match plan {
            reload::Plan::Edit { old, plan } if current => {
                let parse = self.tabs[ix].parse.clone();
                let mirrors = self.tabs[ix]
                    .mirrors
                    .iter()
                    .map(|m| {
                        let s = m.state.read(cx);
                        let sels = format::map_selections(s.selections(), &plan, &old);
                        let y = format::scroll_shift(s, &plan, &old)
                            .map(|dy| (s.scroll_y_f64() - dy).min(0.0));
                        (m.state.entity_id(), sels, y)
                    })
                    .collect();
                // The edit reaches the document through `on_edits`, which then finishes
                // the reload (`reload_landed`).
                self.tabs[ix].reloading = Some(PendingReload { file, mirrors });
                state.update(cx, |s, cx| {
                    format::apply_plan(s, &plan, &old, parse.as_ref(), window, cx);
                    s.set_readonly(lossy, cx);
                });
                // `on_edits` runs once this update's effects flush; nothing more here.
                self.tabs[ix].read_only = lossy;
                return;
            }
            reload::Plan::Same if current => {}
            _ => {
                // Whole: each view keeps its selections (clamped) and scroll offset.
                let text = SharedString::from(file.text().to_owned());
                state.update(cx, |s, cx| {
                    let v = split::ViewState::of(s);
                    s.set_value(text.clone(), window, cx);
                    v.apply(s, cx);
                });
            }
        }
        state.update(cx, |s, cx| s.set_readonly(lossy, cx));
        let view = state.read(cx).text().clone();
        if let Some(doc) = self.store.get_mut(self.tabs[ix].doc)
            && let Err(e) = doc.reload_from_view(file, &view)
        {
            log::error!("reload {:?}: {e}", self.tabs[ix].path);
        }
        self.tabs[ix].read_only = lossy;
        // `set_value` reports no edit: the other views take the text whole.
        self.resync_mirrors(ix, window, cx);
        self.reload_landed(ix, cx);
    }

    /// A reload's text is in the document (ADR 1110): clean, and everything derived from
    /// the old text follows.
    fn reload_landed(&mut self, ix: usize, cx: &mut Context<Self>) {
        let tab = &mut self.tabs[ix];
        tab.dirty = self.store.get(tab.doc).is_some_and(|d| d.is_dirty());
        tab.conflict = None;
        tab.deleted = false;
        // Expert gets the new text now; the old diagnostics no longer apply. Credo's and
        // Dialyzer's are for the file on disk: back where they were reported.
        tab.diags.clear();
        self.lsp_flush_tab(ix);
        self.lint_reloaded(ix, cx);
        self.apply_diags(ix, cx);
        self.git_rediff(ix, cx);
        cx.emit(EditorsEvent::EditsDiscarded(self.tabs[ix].path.clone()));
        cx.emit(EditorsEvent::DirtyChanged);
        cx.notify();
    }

    /// The reload's edit reached the document in `on_edits`: adopt the file's metadata
    /// (clean, stamp, encoding), put the other views' cursors where the code went, finish.
    /// `after`: the editor's text after the edit.
    fn reload_edit_synced(
        &mut self,
        ix: usize,
        after: &ide_doc::Rope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.tabs[ix].reloading.take() else {
            return;
        };
        let doc = self.tabs[ix].doc;
        let Some(d) = self.store.get_mut(doc) else {
            return;
        };
        if let Err(e) = d.reload_from_view(p.file, after) {
            // Something else edited in between: the buffer stays dirty (the safe side).
            log::warn!("reload of {:?} not adopted: {e}", self.tabs[ix].path);
        }
        for (id, sels, y) in p.mirrors {
            if let Some(m) = self.tabs[ix]
                .mirrors
                .iter()
                .find(|m| m.state.entity_id() == id)
            {
                m.state.update(cx, |s, cx| {
                    s.set_selections(sels, cx);
                    if let Some(y) = y {
                        s.set_scroll_y_f64(y, cx);
                    }
                });
            }
        }
        let _ = window;
        self.reload_landed(ix, cx);
    }

    /// A save of `doc` at `version` ended (`ok`: and was finished into the document). The
    /// last one in flight rechecks the disk if a change came meanwhile, then runs a save
    /// asked for while it ran (dropped if this one failed: the user has just been told why).
    fn save_ended(
        &mut self,
        doc: DocId,
        version: ide_doc::Version,
        ok: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self
            .saving
            .iter()
            .position(|s| s.doc == doc && s.job.version() == version)
        {
            self.saving.remove(i);
        }
        if self.is_saving(doc) {
            return;
        }
        if let Some(i) = self.recheck.iter().position(|d| *d == doc) {
            self.recheck.swap_remove(i);
            let checks = self.checks_for(|t| t.doc == doc, None);
            self.check_disk(checks, window, cx);
        }
        if let Some(i) = self.save_again.iter().position(|a| a.doc == doc) {
            let again = self.save_again.swap_remove(i);
            let ix = self.tabs.iter().position(|t| t.doc == doc);
            if ok && let Some(ix) = ix {
                let dirty = self.store.get(doc).is_some_and(|d| d.is_dirty());
                if dirty || again.force {
                    self.save(ix, again.force, again.close.then_some(()), window, cx);
                } else if again.close {
                    self.remove_tab(ix, window, cx);
                }
            }
        }
    }

    /// Waits for every save in flight and records it (window close, quit: VSC-01 "Ctrl+S
    /// then quit"). Blocking: each in-flight job is run again on this thread, which waits
    /// for the background one in ide-doc and then writes nothing (the same version is
    /// already on disk). Edits typed after the save stay unsaved, so the close still asks.
    ///
    /// Returns how many saves were in flight.
    pub fn settle_saves_blocking(&mut self, cx: &mut Context<Self>) -> usize {
        let pending = std::mem::take(&mut self.saving);
        let n = pending.len();
        self.save_again.clear();
        let t0 = Instant::now();
        for f in pending {
            let mut job = f.job;
            // A save whose file moved before it ended is made again where the file is now
            // (ADR 1380), as often as it keeps moving, up to a bound (ADR 1403).
            let mut chased = 0;
            loop {
                if chased == ide_doc::MOVES_CHASED {
                    log::warn!(
                        "save: the file kept moving while it was saved; left unsaved after {chased} moves"
                    );
                    break;
                }
                chased += 1;
                let r = job.clone().run();
                let Some(ix) = self.tabs.iter().position(|t| t.doc == f.doc) else {
                    break;
                };
                if let Ok(done) = &r {
                    let _ = self.heed_save_result(ix, done);
                }
                self.follow_rename_reported_during_save(ix, cx);
                let tab = &mut self.tabs[ix];
                let Some(doc) = self.store.get_mut(f.doc) else {
                    break;
                };
                match r {
                    Ok(done) => {
                        let v = done.version();
                        match doc.finish_save(done) {
                            Finished::Saved => {
                                tab.disk_version = Some(v);
                                tab.dirty = doc.is_dirty();
                                tab.conflict = None;
                                break;
                            }
                            Finished::Moved(again) => job = again,
                        }
                    }
                    Err(e) => match doc.save_job_after_move(&job) {
                        Some(again) => job = again,
                        None => {
                            log::warn!("save {:?}: {e}", tab.path);
                            break;
                        }
                    },
                }
            }
        }
        if n > 0 {
            log::info!(
                "saves in flight: {n} settled in {} ms",
                t0.elapsed().as_millis()
            );
        }
        cx.notify();
        n
    }

    /// The window regained focus (VSC-08): re-stat every open file off the UI thread, for
    /// changes no watcher event reported (network and container mounts, a watch lost to an
    /// atomic replace, the watch limit). Clean buffers reload, edited ones get the conflict
    /// banner, deleted files are marked; files with a save in flight are checked when it
    /// ends.
    pub fn recheck_on_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let busy: Vec<DocId> = self.saving.iter().map(|s| s.doc).collect();
        self.recheck.extend(busy.iter().copied());
        let checks = self.checks_for(|t| !busy.contains(&t.doc), None);
        self.check_disk(checks, window, cx);
    }

    /// Files changed on disk (B-06, ADR 0143's table): for each open document the batch
    /// touches, compare its file with what the buffer was loaded from, off the UI thread;
    /// then a clean buffer reloads silently, an edited one gets the conflict banner, a
    /// renamed file is followed and a deleted one is marked. Our own saves are checked
    /// again when they end.
    pub fn on_disk_changes(
        &mut self,
        batch: &FsBatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.lsp_files_changed(batch);
        // A pending rename renamed again (`a → b` held, then `b → c` in a batch that does
        // not touch `a`): the tab follows the last name, and is checked (ADR 1282).
        let mut chained = Vec::new();
        for t in &mut self.tabs {
            if let Some(to) = t
                .disk_read
                .moved
                .as_deref()
                .and_then(|p| renamed_to(batch, p))
            {
                log::info!(
                    "{}: its pending rename was renamed again, to {}",
                    t.path.display(),
                    to.display()
                );
                t.disk_read.moved = Some(to);
                chained.push(t.doc);
            }
        }
        let wanted = |t: &Tab| batch.touches(&t.path) || chained.contains(&t.doc);
        let mut busy = Vec::new();
        for t in &self.tabs {
            if wanted(t) && self.is_saving(t.doc) {
                busy.push(t.doc);
            }
        }
        // Their recheck when the save ends follows a rename in this batch (ADR 1252).
        for t in self.tabs.iter_mut().filter(|t| busy.contains(&t.doc)) {
            if let Some(to) = renamed_to(batch, &t.path) {
                t.disk_read.moved = Some(to);
            }
        }
        self.recheck.extend(busy.iter().copied());
        let checks = self.checks_for(|t| wanted(t) && !busy.contains(&t.doc), Some(batch));
        self.check_disk(checks, window, cx);
    }

    fn checks_for(&self, want: impl Fn(&Tab) -> bool, batch: Option<&FsBatch>) -> Vec<DiskCheck> {
        self.tabs
            .iter()
            .filter(|t| want(t))
            .filter_map(|t| {
                let stamp = self.store.get(t.doc)?.disk_stamp()?;
                let moved = batch
                    .and_then(|b| renamed_to(b, &t.path))
                    .or_else(|| t.disk_read.moved.clone());
                let d = self.store.get(t.doc)?;
                Some(DiskCheck {
                    doc: t.doc,
                    path: t.path.clone(),
                    stamp,
                    moved,
                    moved_there: false,
                    base: d.version(),
                    rope: d.rope().clone(),
                    clean: !d.is_dirty(),
                    nth: 0,
                })
            })
            .collect()
    }

    fn check_disk(&mut self, checks: Vec<DiskCheck>, window: &mut Window, cx: &mut Context<Self>) {
        // One read per tab in flight (ADR 1240): a tab being read gets this check once its
        // read lands.
        let now = Instant::now();
        let checks: Vec<DiskCheck> = checks
            .into_iter()
            .filter_map(|mut c| {
                let tab = self.tabs.iter_mut().find(|t| t.doc == c.doc)?;
                if tab.disk_read.busy(now) {
                    tab.disk_read.again = true;
                    if let Some(to) = c.moved {
                        log::info!(
                            "{} was renamed to {} during a read: followed once it lands",
                            tab.path.display(),
                            to.display()
                        );
                        tab.disk_read.moved = Some(to);
                    }
                    return None;
                }
                c.nth = tab.disk_read.start(now);
                Some(c)
            })
            .collect();
        if checks.is_empty() {
            return;
        }
        let tokens: Vec<_> = checks.iter().map(|_| reload::InFlight::start()).collect();
        cx.spawn_in(window, async move |this, cx| {
            let _tokens = tokens;
            let results = cx
                .background_executor()
                .spawn(async move {
                    checks
                        .into_iter()
                        .map(|mut c| {
                            let state = ide_doc::disk_state(&c.path, &c.stamp);
                            if matches!(state, Ok(DiskState::Deleted)) {
                                c.moved_there = c.moved.as_deref().is_some_and(Path::is_file);
                            }
                            // Read the new content and plan the edit here, so a clean
                            // reload does no I/O and no diff on the UI thread.
                            let file = match &state {
                                Ok(DiskState::Modified(_)) if c.clean => {
                                    Some(reload::reread(&c.path, c.base, c.rope.clone()))
                                }
                                _ => None,
                            };
                            (c, state, file)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                for (c, state, file) in results {
                    this.apply_disk_state(c, state, file, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn apply_disk_state(
        &mut self,
        c: DiskCheck,
        state: std::io::Result<DiskState>,
        file: Option<std::io::Result<reload::Reread>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let doc = c.doc;
        if !self.disk_read_landed(doc, c.nth) {
            // Dropped for a newer read; a rename it carried is not (ADR 1252), unless a
            // newer one is pending (ADR 1282).
            if let Some(to) = c.moved
                && let Some(tab) = self.tabs.iter_mut().find(|t| t.doc == doc)
            {
                tab.disk_read.moved.get_or_insert(to);
                tab.disk_read.again = true;
            }
            return;
        }
        self.apply_disk_state_now(c, state, file, window, cx);
        self.disk_read_again(doc, window, cx);
    }

    /// A disk check or reread of `doc` numbered `nth` landed (ADR 1240): it is no longer in
    /// flight. False if a newer one started since (its result is dropped: the newer one
    /// reads the file as it is now) or the tab is gone.
    fn disk_read_landed(&mut self, doc: DocId, nth: u64) -> bool {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.doc == doc) else {
            return false;
        };
        if tab.disk_read.newest != nth {
            log::debug!("{}: an older disk read landed: dropped", tab.path.display());
            return false;
        }
        tab.disk_read.since = None;
        true
    }

    /// After a read of `doc` was dealt with: a check asked for meanwhile runs now, unless
    /// another read of the tab started (that one reads the file as it is). Deferred, so a
    /// reload's edit has reached the document first.
    fn disk_read_again(&mut self, doc: DocId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.doc == doc) else {
            return;
        };
        if tab.disk_read.since.is_some() || !tab.disk_read.again {
            return;
        }
        tab.disk_read.again = false;
        cx.defer_in(window, move |this, window, cx| {
            if this.is_saving(doc) {
                // Checked when the save ends.
                if !this.recheck.contains(&doc) {
                    this.recheck.push(doc);
                }
                return;
            }
            let checks = this.checks_for(|t| t.doc == doc, None);
            this.check_disk(checks, window, cx);
        });
    }

    fn apply_disk_state_now(
        &mut self,
        c: DiskCheck,
        state: std::io::Result<DiskState>,
        file: Option<std::io::Result<reload::Reread>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self
            .tabs
            .iter()
            .position(|t| t.doc == c.doc && t.path == c.path)
        else {
            return;
        };
        if self.is_saving(c.doc) {
            // Checked again when the save ends, following a rename this check carried (or
            // a newer one pending).
            if let Some(to) = c.moved {
                self.tabs[ix].disk_read.moved.get_or_insert(to);
            }
            self.recheck.push(c.doc);
            return;
        }
        let Ok(state) = state else { return }; // unreadable now: the next batch retries
        // The rename this check carried (`checks_for`) is dealt with now; one reported
        // since it started is kept for the next check.
        if c.moved.is_some() && self.tabs[ix].disk_read.moved == c.moved {
            self.tabs[ix].disk_read.moved = None;
        }
        let title = self.tabs[ix].title.clone();
        match state {
            // Back as it was after being gone (a volume mounted again, a checkout undone;
            // VSC-16): no longer deleted, and a save writes it without asking.
            DiskState::Unchanged => {
                if self.tabs[ix].deleted != still_deleted(&state, true) {
                    self.tabs[ix].deleted = false;
                    cx.notify();
                }
            }
            DiskState::Touched(s) => {
                if let Some(doc) = self.store.get_mut(c.doc) {
                    doc.set_disk_stamp(Some(s));
                }
                self.tabs[ix].deleted = false;
            }
            // The check was taken against an older stamp and the "change" is our own save,
            // finished since: not an external change.
            DiskState::Modified(s)
                if self
                    .store
                    .get(c.doc)
                    .and_then(|d| d.disk_stamp())
                    .is_some_and(|now| now.len == s.len && now.hash == s.hash) =>
            {
                if let Some(doc) = self.store.get_mut(c.doc) {
                    doc.set_disk_stamp(Some(s));
                }
            }
            DiskState::Modified(s) => {
                let dirty = self.store.get(c.doc).is_some_and(|d| d.is_dirty());
                if dirty {
                    log::info!(
                        "{} changed on disk with unsaved edits: asking",
                        c.path.display()
                    );
                    self.tabs[ix].conflict = Some(s);
                    self.tabs[ix].deleted = false;
                    cx.notify();
                } else {
                    log::info!("{} changed on disk: reloaded", c.path.display());
                    match file {
                        Some(read) => self.apply_reload(ix, read, window, cx),
                        // Edited when checked, undone since: read it now.
                        None => self.reload(ix, window, cx),
                    }
                    // The old text and tree are freed: a branch switch reloads many (ADR 1172).
                    crate::memory::release_soon(cx);
                    cx.emit(EditorsEvent::Notice(
                        format!("Reloaded {title}: it changed on disk").into(),
                    ));
                }
            }
            DiskState::Deleted => match c.moved {
                Some(to) if c.moved_there => self.move_tab(ix, to, cx),
                // Renamed again since this check started: the next check follows the newer
                // name (it is asked for here, if it was not already); nothing to say yet
                // (ADR 1282).
                _ if self.tabs[ix].disk_read.moved.is_some() => {
                    self.tabs[ix].disk_read.again = true;
                }
                moved => {
                    if let Some(to) = moved {
                        log::info!(
                            "{} was renamed to {}, which is gone too: marked deleted",
                            c.path.display(),
                            to.display()
                        );
                    }
                    if !self.tabs[ix].deleted {
                        self.tabs[ix].deleted = true;
                        cx.emit(EditorsEvent::Notice(
                            format!("{title} was deleted on disk; saving recreates it").into(),
                        ));
                        cx.notify();
                    }
                }
            },
        }
    }

    /// The conflict banner's answers for the active tab.
    fn resolve_conflict(&mut self, reload: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active else { return };
        self.resolve_conflict_at(ix, reload, window, cx);
    }

    /// The compare view's answers (Reload from Disk / Keep Mine) for the tab of `path`.
    pub fn resolve_conflict_for(
        &mut self,
        path: &Path,
        reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.resolve_conflict_at(ix, reload, window, cx);
        }
    }

    /// The buffer of the open file at `path` (an O(1) rope clone), for diffs.
    pub fn rope_of(&self, path: &Path) -> Option<ide_doc::Rope> {
        let tab = self.tabs.iter().find(|t| t.path == path)?;
        self.store.get(tab.doc).map(|d| d.rope().clone())
    }

    fn resolve_conflict_at(
        &mut self,
        ix: usize,
        reload: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(stamp) = self.tabs[ix].conflict.take() else {
            return;
        };
        if reload {
            self.reload(ix, window, cx);
        } else if let Some(doc) = self.store.get_mut(self.tabs[ix].doc) {
            // Keep mine: the next save overwrites the file with the buffer.
            doc.set_disk_stamp(Some(stamp));
        }
        cx.notify();
    }

    fn close(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(ix) else {
            return;
        };
        if let Some(d) = self.store.get_mut(tab.doc) {
            tab.dirty = d.refresh_dirty();
        }
        if !tab.dirty {
            self.remove_tab(ix, window, cx);
            return;
        }
        let msg = format!("Save changes to {}?", tab.title);
        let state = tab.state.clone();
        let answer = window.prompt(
            PromptLevel::Warning,
            &msg,
            Some("Your changes will be lost if you don't save them."),
            &["Save", "Don't Save", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(choice) = answer.await else { return };
            this.update_in(cx, |this, window, cx| {
                let Some(ix) = this.tabs.iter().position(|t| t.state == state) else {
                    return;
                };
                match choice {
                    0 => this.save(ix, false, Some(()), window, cx),
                    1 => this.remove_tab(ix, window, cx),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Closes document `ix` in every group (its views go with it) without asking.
    fn remove_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.lsp_close_tab(ix);
        let doc = self.tabs[ix].doc;
        self.drop_entries_of(doc);
        let tab = self.tabs.remove(ix);
        if tab.dirty {
            cx.emit(EditorsEvent::EditsDiscarded(tab.path.clone()));
        }
        // Closing deletes the document's recovery snapshot.
        self.store.close(tab.doc);
        drop(tab);
        // Its text, syntax tree and highlights are freed: give the pages back once closing
        // stops (ADR 1172).
        crate::memory::release_soon(cx);
        self.active = self.focused_doc_ix();
        if self.active.is_some() {
            self.show_focused(window, cx);
        } else {
            syntax::set_focused(None);
            self.observe_active = None;
            self.update_cursor_facts(cx);
            cx.emit(EditorsEvent::ActiveChanged);
            cx.emit(EditorsEvent::SessionChanged);
            cx.notify();
        }
    }

    /// Save every dirty tab synchronously (used when the window closes). Returns the names of
    /// files that could not be saved (conflicts included: nothing is overwritten). A save in
    /// flight is waited for (ide-doc serialises a document's saves).
    pub fn save_all_blocking(&mut self, cx: &mut Context<Self>) -> Vec<String> {
        self.settle_saves_blocking(cx);
        let mut failed = Vec::new();
        for ix in 0..self.tabs.len() {
            let tab = &mut self.tabs[ix];
            if !tab.dirty {
                continue;
            }
            let Some(doc) = self.store.get_mut(tab.doc) else {
                continue;
            };
            let r = doc.save();
            // The document follows its file when it moved during the save (ADR 1402): so
            // does the tab.
            let moved = doc.path().filter(|p| *p != tab.path).map(Path::to_path_buf);
            match r {
                Ok(_) => tab.dirty = doc.is_dirty(),
                Err(e) => {
                    log::warn!("save {:?}: {e}", tab.path);
                    failed.push(format!("{} ({})", tab.title, save_reason(&e)));
                }
            }
            if let Some(to) = moved {
                self.move_tab(ix, to, cx);
            }
        }
        cx.notify();
        failed
    }

    /// "Save All" before a Mix job or test run (C-05 step 3) and from the generators: saves
    /// every dirty tab **off the UI thread** (JB-12, ADR 1074) and resolves, once every file
    /// is durable on disk, to the files that failed; the run starts only then. Tells Expert
    /// and emits `Saved` for each, so stale tests and re-discovery follow. A save already in
    /// flight for a document is waited for in ide-doc, then this newer one is written.
    pub fn save_all(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Task<Vec<String>> {
        let issued = Instant::now();
        let mut jobs: Vec<(DocId, Entity<EditorState>, SharedString, SaveJob)> = Vec::new();
        for ix in 0..self.tabs.len() {
            if !self.tabs[ix].dirty {
                continue;
            }
            self.lsp_flush_tab(ix);
            let tab = &self.tabs[ix];
            let Some(doc) = self.store.get(tab.doc) else {
                continue;
            };
            match doc.save_job() {
                Ok(job) => {
                    self.saving.push(InFlight {
                        doc: tab.doc,
                        job: job.clone(),
                    });
                    jobs.push((tab.doc, tab.state.clone(), tab.title.clone(), job));
                }
                Err(SaveError::ReadOnly) => {}
                Err(e) => log::warn!("save {:?}: {e}", tab.path),
            }
        }
        crate::perf::mark(crate::perf::Phase::SaveIssued);
        cx.spawn_in(window, async move |this, cx| {
            let done = cx
                .background_executor()
                .spawn(async move {
                    jobs.into_iter()
                        .map(|(doc, state, title, job)| {
                            let version = job.version();
                            let r = job.clone().run();
                            (doc, state, title, version, job, r, Instant::now())
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                let mut failed = Vec::new();
                for (doc_id, state, title, version, job, result, written) in done {
                    let ok = result.is_ok();
                    let ix = this.tabs.iter().position(|t| t.state == state);
                    if let Some(ix) = ix {
                        if let Ok(done) = &result
                            && let Some(left) = this.heed_save_result(ix, done)
                        {
                            cx.emit(EditorsEvent::Notice(left.into()));
                        }
                        this.follow_rename_reported_during_save(ix, cx);
                    }
                    // A save whose file moved before it ended is made again where the file
                    // is now (ADR 1380), as an ordinary save of the tab.
                    let again = match (&result, ix) {
                        (Err(_), Some(ix)) => this
                            .store
                            .get(this.tabs[ix].doc)
                            .and_then(|d| d.save_job_after_move(&job)),
                        _ => None,
                    };
                    if let (Some(again), Some(ix)) = (again, ix) {
                        this.run_save(ix, again, None, window, cx);
                        this.save_ended(doc_id, version, false, window, cx);
                        continue;
                    }
                    match result {
                        Ok(done) => {
                            if let Some(ix) = ix {
                                let v = done.version();
                                let finished = this
                                    .store
                                    .get_mut(this.tabs[ix].doc)
                                    .map(|doc| (doc.finish_save(done), doc.is_dirty()));
                                match finished {
                                    Some((Finished::Moved(again), _)) => {
                                        this.run_save(ix, again, None, window, cx);
                                        this.save_ended(doc_id, version, true, window, cx);
                                        continue;
                                    }
                                    Some((Finished::Saved, dirty)) => {
                                        this.tabs[ix].disk_version = Some(v);
                                        this.tabs[ix].dirty = dirty;
                                    }
                                    None => {}
                                }
                                let tab = &mut this.tabs[ix];
                                tab.conflict = None;
                                tab.deleted = false;
                                let path = tab.path.clone();
                                this.lsp_saved(ix, issued);
                                cx.emit(EditorsEvent::Saved(path, written));
                            }
                        }
                        Err(e) => {
                            log::warn!("save {title}: {e}");
                            failed.push(format!("{title} ({})", save_reason(&e)));
                        }
                    }
                    this.save_ended(doc_id, version, ok, window, cx);
                }
                cx.emit(EditorsEvent::DirtyChanged);
                cx.notify();
                failed
            })
            .unwrap_or_default()
        })
    }

    /// Before the app exits with nothing left to keep in the tabs (everything saved, or the
    /// user chose Don't Save): closes every document, which deletes its recovery snapshot,
    /// and waits for the snapshot writer to finish. Tabs kept after a Move to Trash end
    /// their Undo with the session (ADR 1092), but their unsaved text is kept, in `held/`,
    /// for the next start (ADR 1180).
    pub fn shutdown(&mut self) {
        let mut store = std::mem::take(&mut self.store);
        for t in &self.tabs {
            store.close(t.doc);
        }
        for doc in self.parked.docs() {
            if parked::close_keeping(&mut store, doc) {
                log::info!("quit: the unsaved text of a kept tab is held for the next start");
            }
        }
        drop(store);
        crate::recovery::release_instance_dir();
    }

    /// The system ends Iridis (ADR 1300), first part: nobody can be asked, so nothing is
    /// dropped. Every dirty document's text is written to its recovery snapshot now (not at
    /// the next tick), for the next start to offer; tabs kept after a Move to Trash keep their
    /// text in `held/` (ADR 1180). The writes wait until `deadline`, which every window
    /// shares (ADR 1333). The store stays open: the saves in flight are settled next, and
    /// [`finish_system_end`](Self::finish_system_end) writes again the snapshots a finished
    /// save made stale (ADR 1361), closes the clean documents and the store.
    pub fn keep_for_system_end(&mut self, deadline: Instant) -> KeepUnderWay {
        let under_way = KeepUnderWay {
            held: self.store.held(),
        };
        for t in &self.tabs {
            if let Some(d) = self.store.get_mut(t.doc) {
                d.refresh_dirty();
            }
        }
        for doc in self.parked.docs() {
            parked::close_keeping(&mut self.store, doc);
        }
        if self.store.recovery_dir().is_some() {
            self.store.snapshot_all_by(deadline);
        }
        under_way
    }

    /// The system ends Iridis, last part, after the saves in flight were settled: the
    /// snapshots of documents whose save just finished are written again with the saved
    /// file's stamp, so the next start does not say Iridis's own save changed the file (ADR
    /// 1361), by `deadline`; documents clean now close without waiting on the writer (ADR
    /// 1363), and their snapshots go. Counts only what the writer acknowledged, kept tabs'
    /// texts included (ADR 1364). If the writes are not all done by then the writer is left
    /// to go on until the process exits (the older snapshot of a file stays whole: the
    /// writes go through a temporary name). The instance folder is not released here: other
    /// windows' stores write to it too (ADR 1332); `system_end` releases it once, after every
    /// window.
    pub fn finish_system_end(
        &mut self,
        under_way: KeepUnderWay,
        deadline: Instant,
    ) -> KeptForSystemEnd {
        let mut store = std::mem::take(&mut self.store);
        let mut dirty: Vec<DocId> = Vec::new();
        for t in &self.tabs {
            if dirty.contains(&t.doc) {
                continue;
            }
            if store.get_mut(t.doc).is_some_and(|d| d.refresh_dirty()) {
                dirty.push(t.doc);
            } else {
                store.close_without_waiting(t.doc);
            }
        }
        let mut out = KeptForSystemEnd::default();
        if store.recovery_dir().is_none() {
            if !dirty.is_empty() {
                log::warn!(
                    "system end: {} unsaved file(s) lost: recovery snapshots are off",
                    dirty.len()
                );
            }
            out.joined = true;
            return out;
        }
        let w = store.snapshot_all_by(deadline);
        let (before, held) = (under_way.held, store.held());
        let held_written = held.written.saturating_sub(before.written);
        let held_failed = held.failed.saturating_sub(before.failed);
        out.kept = w.written + held_written;
        out.unwritten = (w.dirty - w.written) + held_failed + held.pending();
        if w.all() && held.pending() == 0 {
            // Joins the writer: the deletes queued behind are done too.
            drop(store);
            out.joined = true;
        } else {
            // Joining could wait past the budget (a hung disk): the process exits soon.
            std::mem::forget(store);
        }
        out
    }

    /// Perf driver: whether `path`'s tab has its whole-file parse (or is not Elixir).
    pub(crate) fn perf_fully_parsed(&self, path: &Path) -> bool {
        self.tabs
            .iter()
            .find(|t| t.path == path)
            .is_none_or(|t| t.parse.as_ref().is_none_or(|p| !p.borrow().partial))
    }

    /// Perf driver: a hash of `path`'s text (paired runs check that they typed the same).
    pub(crate) fn perf_text_hash(&self, path: &Path, cx: &App) -> u64 {
        use std::hash::{Hash as _, Hasher as _};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        if let Some(t) = self.tabs.iter().find(|t| t.path == path) {
            t.state.read(cx).text().to_string().hash(&mut h);
        }
        h.finish()
    }

    /// Perf driver: whether `path`'s parse is the editor's text (no reparse in flight).
    pub(crate) fn perf_parse_settled(&self, path: &Path) -> bool {
        self.tabs.iter().find(|t| t.path == path).is_none_or(|t| {
            t.parse
                .as_ref()
                .is_none_or(|p| !p.borrow().file.is_interpolated())
        })
    }

    /// Perf driver: close `path`'s tab, discarding its edits.
    pub(crate) fn perf_close(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.remove_tab(ix, window, cx);
        }
    }

    /// Applies recovered unsaved text: to the open tab for its path now (an undoable edit
    /// through the editor, so the store and parse follow), or after opening the file.
    pub fn restore_recovered(
        &mut self,
        rec: Recovered,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = rec.path.clone() else {
            log::warn!(
                "recovered untitled buffer {:?} skipped (no untitled tabs yet)",
                rec.file
            );
            return;
        };
        if let Some(ix) = self.tabs.iter().position(|t| t.path == path) {
            self.apply_recovered(ix, rec, window, cx);
            self.activate(ix, window, cx);
        } else {
            self.pending_recovery.push(rec);
            self.open(path, None, window, cx);
        }
    }

    fn apply_recovered(
        &mut self,
        ix: usize,
        rec: Recovered,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[ix];
        if tab.read_only {
            log::warn!("recovery for read-only {:?} kept on disk", tab.path);
            return;
        }
        let state = tab.state.clone();
        let parse = tab.parse.clone();
        // One undoable edit from the file's text to the recovered one, the cursor kept (the
        // reload's plan, ADR 1110). Small: a snapshot is the user's edits on top of a file.
        let old = state.read(cx).text().to_string();
        if let Some(plan) = ide_doc::Reformat::plan(&old, &rec.text, None) {
            state.update(cx, |s, cx| {
                format::apply_plan(s, &plan, &old, parse.as_ref(), window, cx)
            });
        }
        // The file changed on disk after the snapshot's session read it (VSC-17, ADR 1115):
        // the restored text must not silently overwrite that change. The tab shows the
        // changed-on-disk banner (Reload, Keep Mine, Compare: both texts), and a save asks
        // first, as it does for any file changed under unsaved edits.
        let doc = tab.doc;
        let title = tab.title.clone();
        let changed = match (rec.disk, self.store.get(doc).and_then(|d| d.disk_stamp())) {
            (Some(then), Some(now)) => then.len != now.len || then.hash != now.hash,
            _ => false,
        };
        if changed && let Some(d) = self.store.get_mut(doc) {
            let now = d.disk_stamp();
            d.set_disk_stamp(rec.disk);
            self.tabs[ix].conflict = now;
            log::info!(
                "recovery: {:?} changed on disk since the snapshot; asking",
                self.tabs[ix].path
            );
        }
        if let Err(e) = rec.discard() {
            log::warn!("discard {:?}: {e}", rec.file);
        }
        cx.emit(EditorsEvent::Notice(
            if changed {
                format!("Restored unsaved changes to {title}; the file changed on disk since")
            } else {
                format!("Restored unsaved changes to {title}")
            }
            .into(),
        ));
        cx.notify();
    }
}

/// Rows a jump target may sit from the viewport's top or bottom and still count as in view.
const CENTER_MARGIN_ROWS: usize = 3;
/// Frames [`goto_line`](Editors::goto_line) waits for a new tab's first layout.
const CENTER_TRIES: u8 = 3;

/// Scrolls `line` (0-based) to the middle of the viewport unless it is already at least
/// [`CENTER_MARGIN_ROWS`] inside it. False before the editor's first layout (nothing to measure).
fn center_line(s: &mut EditorState, line: usize, cx: &mut Context<EditorState>) -> bool {
    let (Some(rows), Some(lh), Some(bounds)) =
        (s.visible_row_range(), s.line_height(), s.text_bounds())
    else {
        return false;
    };
    let fits = rows.len() > 2 * CENTER_MARGIN_ROWS;
    if !fits || (line >= rows.start + CENTER_MARGIN_ROWS && line + CENTER_MARGIN_ROWS < rows.end) {
        return true;
    }
    // Display rows, so folds above the line count once; the offset is clamped at layout.
    let row = s.display_map().buffer_line_to_display_row(line) as f64;
    let lh = f64::from(f32::from(lh));
    let height = f64::from(f32::from(bounds.size.height));
    let top = (row * lh - (height - lh) / 2.0).max(0.0);
    s.set_scroll_y_f64(-top, cx);
    true
}

/// [`center_line`] once `state` has been laid out: a tab opened at a line has no layout yet.
fn center_after_layout(state: Entity<EditorState>, line: usize, tries: u8, window: &mut Window) {
    let weak = state.downgrade();
    window.on_next_frame(move |window, cx| {
        let Some(state) = weak.upgrade() else { return };
        let done = state.update(cx, |s, cx| center_line(s, line, cx));
        if !done && tries > 1 {
            center_after_layout(state, line, tries - 1, window);
        }
    });
}

/// Focuses `state`'s editor, and starts its caret only if the window is active and the editor
/// is still the focused one once this update ends (ADR 0773). `EditorState::focus` starts the
/// caret's blink timer at once, and only GPUI's blur stops it. An editor focused and then
/// left within one update (restoring groups, moving a tab), or while the window is inactive
/// (GPUI sends no blur then), never gets that blur: its caret would blink, and repaint its
/// group, every 500 ms for good. An inactive window draws no caret anyway, and GPUI's focus
/// event starts the focused editor's caret when the window becomes active.
pub(super) fn focus_editor(state: &Entity<EditorState>, window: &mut Window, cx: &mut App) {
    let handle = state.read(cx).focus_handle(cx);
    handle.focus(window, cx);
    let state = state.downgrade();
    window.defer(cx, move |window, cx| {
        if window.is_window_active()
            && handle.is_focused(window)
            && let Some(state) = state.upgrade()
        {
            state.update(cx, |s, cx| s.focus(window, cx));
        }
    });
}

impl Render for Editors {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A next-frame callback registered while rendering runs once this frame was drawn
        // (one registered from an update would run before the change is drawn).
        if self.restore_draw_pending {
            self.restore_draw_pending = false;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                weak.update(cx, |_, cx| cx.emit(EditorsEvent::RestoredDrawn))
                    .ok();
            });
        }
        if self.toggles_pending {
            self.toggles_pending = false;
            cx.defer_in(window, |this, window, cx| this.apply_toggles(window, cx));
        }
        if self.tabs.is_empty() && self.groups.len() <= 1 {
            return welcome(cx).into_any_element();
        }
        self.render_groups(window, cx)
    }
}

/// The empty editor area: the name and the keys to start with.
fn welcome(cx: &App) -> impl IntoElement {
    use crate::design::{TypeScale as _, space};
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(space::S2)
        .bg(cx.theme().background)
        .child(
            div()
                .pb(space::S2)
                .text_heading()
                .text_color(crate::design::colors(cx).text_subtle)
                .child("Iridis"),
        )
        .child(hint("Go to File", "Ctrl+P", cx))
        .child(hint("Go to Symbol", "Ctrl+Shift+O", cx))
        .child(hint("Command Palette", "Ctrl+Shift+P", cx))
        .child(hint("Open Folder", "Ctrl+O", cx))
}

impl Editors {
    /// "<name> changed on disk." with Reload / Keep mine (the buffer has unsaved edits).
    fn render_conflict(&self, title: SharedString, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::component::button::{Button, ButtonVariants as _};
        let theme = cx.theme();
        let (warn, border) = (theme.warning, theme.border);
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .text_ui()
            .border_b_1()
            .border_color(border)
            .bg(warn.opacity(0.12))
            .child(Icon::new(IconName::TriangleAlert).small().text_color(warn))
            .child(div().flex_1().min_w_0().child(format!(
                "{title} changed on disk. Your unsaved edits are still here."
            )))
            .child({
                let path = self.active().map(|t| t.path.clone()).unwrap_or_default();
                Button::new("conflict-compare")
                    .label("Compare")
                    .ghost()
                    .small()
                    .on_click(
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(EditorsEvent::Compare(path.clone()))
                        }),
                    )
            })
            .child(
                Button::new("conflict-reload")
                    .label("Reload")
                    .outline()
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.resolve_conflict(true, window, cx)),
                    ),
            )
            .child(
                Button::new("conflict-keep")
                    .label("Keep mine")
                    .primary()
                    .small()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.resolve_conflict(false, window, cx)),
                    ),
            )
            .into_any_element()
    }
}

fn hint(label: &'static str, keys: &'static str, cx: &App) -> impl IntoElement {
    use crate::design::{TypeScale as _, space, ui};
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(space::S6)
        .w(rems(16.))
        .text_ui()
        .text_color(crate::design::colors(cx).text_muted)
        .child(label)
        .child(ui::kbd(crate::actions::shortcut_label(keys), cx))
}

#[cfg(test)]
mod file_safety_tests {
    use super::{LARGE_FILE, too_large_to_open};

    /// VSC-04: only files above the threshold ask before opening.
    #[test]
    fn large_files_ask_before_opening() {
        assert!(!too_large_to_open(0));
        assert!(!too_large_to_open(LARGE_FILE));
        assert!(too_large_to_open(LARGE_FILE + 1));
    }

    /// JB-13: a symbolic link and its target load with one real path, so the second open
    /// finds the first tab.
    #[cfg(unix)]
    #[test]
    fn a_file_and_its_link_have_one_real_path() {
        let d = std::env::temp_dir().join(format!("hh-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lib")).unwrap();
        let real = d.join("lib/real.ex");
        std::fs::write(&real, "defmodule R do\nend\n").unwrap();
        let link = d.join("link.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let a = super::load(&real, None).unwrap();
        let b = super::load(&link, None).unwrap();
        let c = super::load(&d.join("lib/../lib/real.ex"), None).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(a.real.is_some());
        assert_eq!(a.real, b.real);
        assert_eq!(a.real, c.real);
    }
}

/// Whether a tab marked deleted on disk stays marked after a check found `state`: only a
/// file still gone does. A file found again as it was (a volume mounted again; VSC-16) or
/// changed clears the mark.
fn still_deleted(state: &DiskState, was: bool) -> bool {
    was && matches!(state, DiskState::Deleted)
}

#[cfg(test)]
mod disk_mark_tests {
    use super::{DiskState, still_deleted};

    /// Main kept the mark when the file came back unchanged, so the next save asked to
    /// recreate a file that was there.
    #[test]
    fn a_file_back_as_it_was_is_no_longer_deleted() {
        assert!(!still_deleted(&DiskState::Unchanged, true));
        assert!(still_deleted(&DiskState::Deleted, true));
        assert!(!still_deleted(&DiskState::Unchanged, false));
    }
}
