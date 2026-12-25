//! The Vim engine (ADR 0670): pure state, no GPUI. A key and the editor's current text and
//! cursor go in; edits, a cursor or selection, a mode and IDE requests come out as
//! [`Effect`]s, which the GPUI adapter (or the test harness) applies in order.
//!
//! **Input.** [`Vim::feed`] queues a key; [`Vim::step`] takes one queued key through the
//! mapping layer and the mode it is in, and returns the effects. The caller applies them
//! and calls `step` again with the new text until it returns `None`, so every key sees the
//! text the previous one left (mapped keys, `.` and macros included).
//!
//! **Undo.** Every edit is one [`Effect::Edit`], one undo step in the editor. A change that
//! took more than one (`cw` and typing, `3.`, a block insert) ends with
//! [`Effect::Collapse`]: the applier undoes back to the text before the change and redoes
//! it as one edit, so one Vim change is one undo step in the editor's own undo (ADR 0672).
//!
//! **Insert mode** is the editor's: with [`Ctx::native_insert`] the engine hands ordinary
//! keys back ([`Effect::Native`]) and the editor types them, with its completion, auto-pairs
//! and indentation. Replayed keys (`.`, `@a`) are typed by the engine itself.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use ide_doc::Rope;

pub use super::events::Scope;
use super::keys::{Code, Key};
use super::mapping::{Lookup, MapMode, Mappings, Rhs};
use super::motion::{self, MotionKind, Target};
use super::register::Registers;
use super::search::{self, CaseRules, Pattern};
use super::text::Text;
use super::textobj::{self, Syntax};

/// The editing mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    Replace,
    Visual(VisualKind),
    /// Typing a `:` command or a `/`/`?` search.
    Cmdline(CmdKind),
}

/// Which visual mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualKind {
    Char,
    Line,
    Block,
}

/// What the command line is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmdKind {
    Ex,
    SearchForward,
    SearchBackward,
}

impl Mode {
    /// The status bar's label.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Replace => "REPLACE",
            Mode::Visual(VisualKind::Char) => "VISUAL",
            Mode::Visual(VisualKind::Line) => "V-LINE",
            Mode::Visual(VisualKind::Block) => "V-BLOCK",
            Mode::Cmdline(CmdKind::Ex) => "COMMAND",
            Mode::Cmdline(_) => "SEARCH",
        }
    }
}

/// The lines on screen (for `H` `M` `L` and the scroll commands).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub top: usize,
    pub bottom: usize,
}

/// What the engine reads from the editor for one key.
pub struct Ctx<'a> {
    pub text: &'a Rope,
    /// The editor's caret.
    pub cursor: usize,
    pub view: View,
    pub syntax: Option<&'a dyn Syntax>,
    /// Ordinary insert-mode keys go to the editor.
    pub native_insert: bool,
    /// Reads the system clipboard (only when a put needs it).
    pub clipboard: &'a dyn Fn() -> Option<String>,
    /// Which buffer (marks are per buffer).
    pub buffer: u64,
    /// The buffer has unsaved changes (`:q` refuses).
    pub dirty: bool,
    /// An Elixir buffer: `?` and `!` are word characters.
    pub elixir: bool,
    /// A `.heex` template: `gc` comments with `<%!-- --%>` (as it does inside an Elixir
    /// buffer's `~H` sigils; ZED-06, ADR 1137).
    pub heex: bool,
    /// File names for `:e` completion, given what was typed.
    pub paths: &'a dyn Fn(&str) -> Vec<String>,
    /// The tab is read-only: the engine makes no edit (hardening AO, ADR 1421).
    pub read_only: bool,
}

/// What a read-only tab says when a command would change it (Vim's `E21`, for its
/// `nomodifiable`; hardening AO, ADR 1421).
pub(super) const READ_ONLY: &str = "E21: Cannot make changes, the file is read-only";

/// A request to the IDE from the command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExEffect {
    Save,
    SaveAll,
    /// Close the tab (`force`: drop unsaved changes).
    Close {
        force: bool,
    },
    /// Save and close (`if_changed`: `:x`, save only with changes).
    SaveClose {
        if_changed: bool,
    },
    Quit {
        force: bool,
    },
    SaveQuitAll,
    Open(String),
    /// `:sp`/`:vsp` (`vertical`) and `<C-w>s`/`<C-w>v`, with an optional file: a new
    /// editor group below or to the right (B-08).
    Split {
        vertical: bool,
        path: Option<String>,
    },
    /// A `<C-w>` window command, by its key (`h j k l w W p t b` move, `q c` close, `o`
    /// only, `=` equal sizes). A window is an editor group (B-08).
    Window(char),
    /// `:e!`: the file from disk again.
    Reload,
    NextTab,
    PrevTab,
}

/// Scrolling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    /// By lines (positive: down).
    Lines(isize),
    /// Put the cursor's line at the top, the middle or the bottom.
    CursorTop,
    CursorCenter,
    CursorBottom,
}

/// Search highlighting.
#[derive(Clone, Debug)]
pub struct Highlight {
    pub pattern: Pattern,
    /// Only within these bytes (a `:s` range); `None`: everywhere.
    pub within: Option<Range<usize>>,
}

/// What the editor should do, in order.
#[derive(Clone, Debug)]
pub enum Effect {
    /// Replace `range` with `text` (one undo step).
    Edit {
        range: Range<usize>,
        text: String,
    },
    /// Put the caret here (normal and insert mode).
    Cursor(usize),
    /// Show a visual selection from `anchor` to `head` (both characters included).
    Select {
        anchor: usize,
        head: usize,
        kind: VisualKind,
        /// Block mode with `$`: every line to its end.
        to_eol: bool,
    },
    /// The change in progress, or a macro run, begins here: the applier marks where the
    /// editor's undo history stands (hardening AO, ADR 1420).
    Begin(Scope),
    /// Make the edits since `scope` began one undo step: undo the steps the editor recorded
    /// since then, back to `before` (at most `cap`, the engine's own count from above), then
    /// redo the whole change as one edit. A change that came back to `before` on the way
    /// (`ia<BS>b`) is undone to its start, not to the first `before` met (ADRs 1391, 1420).
    Collapse {
        before: Rope,
        cap: usize,
        scope: Scope,
    },
    Undo(usize),
    Redo(usize),
    /// Run an Iridis action by name.
    Action(String),
    Ex(ExEffect),
    Scroll(Scroll),
    /// Write the system clipboard.
    Clipboard(String),
    Message(String),
    Error(String),
    /// Search matches to highlight (`None`: none).
    Highlight(Option<Highlight>),
    /// Give this key to the editor (an insert-mode key, or a key Vim does not use).
    Native(Key),
    /// Move in the completion menu (`1` next, `-1` previous), opening it if needed.
    Completion(i8),
    /// Close the completion menu and the hover.
    DismissOverlays,
}

/// Options (`:set`).
#[derive(Clone, Debug)]
pub struct Options {
    pub ignorecase: bool,
    pub smartcase: bool,
    pub hlsearch: bool,
    pub incsearch: bool,
    pub wrapscan: bool,
    pub shiftwidth: usize,
    /// `clipboard=unnamedplus`: the unnamed register is the system clipboard.
    pub unnamedplus: bool,
    /// How long a mapping waits for its next key, in milliseconds.
    pub timeoutlen: u64,
}

impl Default for Options {
    /// LazyVim's choices where they differ from Vim's (ADR 0673).
    fn default() -> Self {
        Self {
            ignorecase: true,
            smartcase: true,
            hlsearch: true,
            incsearch: true,
            wrapscan: true,
            shiftwidth: 2,
            unnamedplus: true,
            timeoutlen: 300,
        }
    }
}

impl Options {
    /// One `:set` item (`ic`, `noignorecase`, `sw=4`). `Ok(true)` when it turned the
    /// search highlight off. The keymap's `set` lines (V-02) and `:set` share it.
    pub fn set(&mut self, item: &str) -> Result<bool, String> {
        let (name, value) = match item.split_once('=') {
            Some((n, v)) => (n, Some(v)),
            None => (item, None),
        };
        let (name, on) = match name.strip_prefix("no") {
            Some(n) if value.is_none() && n != "ne" => (n, false),
            _ => (name.trim_end_matches('!'), true),
        };
        match (name, value) {
            ("ignorecase" | "ic", None) => self.ignorecase = on,
            ("smartcase" | "scs", None) => self.smartcase = on,
            ("hlsearch" | "hls", None) => {
                self.hlsearch = on;
                return Ok(!on);
            }
            ("incsearch" | "is", None) => self.incsearch = on,
            ("wrapscan" | "ws", None) => self.wrapscan = on,
            ("shiftwidth" | "sw", Some(v)) => match v.parse::<usize>() {
                Ok(n) if (1..=16).contains(&n) => self.shiftwidth = n,
                _ => return Err(format!("E487: Argument must be positive: {item}")),
            },
            ("clipboard" | "cb", Some(v)) => {
                self.unnamedplus = v.split(',').any(|x| x == "unnamedplus" || x == "unnamed")
            }
            ("timeoutlen" | "tm", Some(v)) => match v.parse::<u64>() {
                Ok(n) => self.timeoutlen = n.min(10_000),
                _ => return Err(format!("E521: Number required after =: {item}")),
            },
            _ => return Err(format!("E518: Unknown option: {item}")),
        }
        Ok(false)
    }
}

/// An operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
    Reindent,
    Upper,
    Lower,
    ToggleCase,
    Comment,
}

/// A motion, before it is resolved against the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mot {
    Left,
    Right,
    /// `<BS>` and `<Space>`: across lines.
    LeftWrap,
    RightWrap,
    Up,
    Down,
    WordF(bool),
    WordB(bool),
    WordE(bool),
    WordGe(bool),
    LineStart,
    FirstNonBlank,
    LineEnd,
    LastNonBlank,
    Column,
    FirstLine,
    LastLine,
    ParaF,
    ParaB,
    Match,
    Find {
        c: char,
        back: bool,
        till: bool,
    },
    RepeatFind {
        reverse: bool,
    },
    ScreenTop,
    ScreenMid,
    ScreenBottom,
    NextLineStart,
    PrevLineStart,
    LineDown,
    SearchNext {
        reverse: bool,
    },
    Star {
        back: bool,
        whole: bool,
    },
    Mark {
        c: char,
        exact: bool,
    },
    Search {
        pattern: String,
        back: bool,
    },
}

/// A key waiting for a character argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arg {
    Find { back: bool, till: bool },
    Replace,
    SetMark,
    Mark { exact: bool },
    Record,
    Play,
    Object { around: bool },
    Register,
}

/// The command being typed in normal or visual mode.
#[derive(Clone, Debug, Default)]
pub(super) struct Pending {
    pub reg: Option<char>,
    pub count1: Option<usize>,
    pub op: Option<Op>,
    /// The keys of the operator (`d`, `gU`), for the doubled form (`dd`, `gUU`).
    pub op_keys: Vec<Key>,
    pub count2: Option<usize>,
    pub prefix: Option<char>,
    pub arg: Option<Arg>,
    /// Everything typed for this command (the status bar's showcmd).
    pub typed: Vec<Key>,
    /// The keys for `.` (without counts).
    pub dot: Vec<Key>,
}

impl Pending {
    /// The count: both counts multiplied (`2d3w` is 6), `None` when neither was typed.
    pub fn count(&self) -> Option<usize> {
        match (self.count1, self.count2) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(1).saturating_mul(b.unwrap_or(1))),
        }
    }
    pub fn at_start(&self) -> bool {
        self.op.is_none() && self.prefix.is_none() && self.arg.is_none()
    }
}

/// A queued key.
#[derive(Clone, Copy, Debug)]
pub(super) struct Input {
    pub key: Key,
    /// Mappings apply to it.
    pub remap: bool,
    /// From `.` or a macro: typed by the engine, not the editor.
    pub replay: bool,
    /// From a mapping's right-hand side (not recorded in a macro again).
    pub mapped: bool,
    /// Already recorded in the macro being recorded (a held key run again after its
    /// mapping did not complete).
    pub recorded: bool,
}

/// The visual selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Visual {
    pub anchor: usize,
    pub head: usize,
    pub kind: VisualKind,
    /// Block mode after `$`.
    pub to_eol: bool,
}

/// What was inserted in an insert session, for `.` (ADR 0672): delete `back` characters
/// before the cursor and `fwd` after it, then insert `text`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InsertRecord {
    pub back: usize,
    pub fwd: usize,
    pub text: String,
}

/// The size of a visual selection, so `.` repeats a visual change on as much text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VisualExtent {
    pub kind: VisualKind,
    pub lines: usize,
    /// Characters (char mode on one line), the last line's column, or the block width.
    pub cols: usize,
    pub to_eol: bool,
}

/// The last change, for `.`.
#[derive(Clone, Debug)]
pub(super) struct Dot {
    pub keys: Vec<Key>,
    pub count: Option<usize>,
    pub insert: Option<InsertRecord>,
    pub visual: Option<VisualExtent>,
}

/// A change in progress: the text before it, and the number of editor steps it took.
pub(super) struct ChangeTrack {
    pub before: Rope,
    pub steps: usize,
    /// Edits the editor reported while the change ran (an upper bound for the undo).
    pub observed: usize,
    /// Of `steps`, edits that changed nothing (`r-` on a `-`): the editor keeps no undo step
    /// for them, so the collapse does not count them (hardening AH, ADR 1356).
    pub noops: usize,
}

impl ChangeTrack {
    pub(super) fn new(before: &Rope) -> Self {
        Self {
            before: before.clone(),
            steps: 0,
            observed: 0,
            noops: 0,
        }
    }

    /// The editor undo steps the change may have made, counted high.
    fn undo_steps(&self) -> usize {
        self.steps - self.noops.min(self.steps) + self.observed
    }
}

/// Where a block insert's text goes on the other lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BlockInsert {
    pub first: usize,
    pub last: usize,
    /// The character column.
    pub col: usize,
    /// `$A`: at every line's end.
    pub to_eol: bool,
    /// `A`: short lines are padded to the column (`I` skips them).
    pub append: bool,
}

/// The span an insert session has changed, from where its starting text was taken: an edit
/// the engine did not make that touches it is the session's own typing (the editor's keys,
/// Backspace past the start, a completion), and one clear of it is an IDE edit to the text
/// around (a format, a reload), which the starting text takes too (hardening U, ADR 1221).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Typed {
    /// Where the span starts, in the current text and in the starting text: the two agree
    /// before it.
    pub lo: usize,
    /// Where it ends in the current text.
    pub hi: usize,
    /// Where it ends in the starting text.
    pub base_hi: usize,
}

/// Where an edit lies against an insert session's [`Typed`] span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Before,
    Touches,
    After,
}

impl Typed {
    /// Nothing typed yet, at `at`.
    pub fn at(at: usize) -> Self {
        Self {
            lo: at,
            hi: at,
            base_hi: at,
        }
    }

    pub fn side(&self, start: usize, old_end: usize) -> Side {
        if old_end < self.lo {
            Side::Before
        } else if start > self.hi {
            Side::After
        } else {
            Side::Touches
        }
    }

    /// Offset `o` of the current text (at or after the span's end) in the starting text.
    pub fn base(&self, o: usize) -> usize {
        o - self.hi + self.base_hi
    }

    /// The session changed `start..old_end` into `start..new_end`: the span covers it.
    pub fn take(&mut self, start: usize, old_end: usize, new_end: usize) {
        if old_end > self.hi {
            // Starting text past the span's end is the session's now.
            self.base_hi = self.base(old_end);
            self.hi = new_end;
        } else {
            self.hi = self.hi + new_end - old_end;
        }
        self.lo = self.lo.min(start);
        self.hi = self.hi.max(self.lo);
    }

    /// An edit before the span changed its length by `delta`.
    pub fn shift(&mut self, delta: isize) {
        let mv = |o: usize| (o as isize + delta).max(0) as usize;
        self.lo = mv(self.lo);
        self.hi = mv(self.hi);
        self.base_hi = mv(self.base_hi);
    }
}

/// An insert session (from `i` to Esc).
pub(super) struct InsertSession {
    /// Where typing began, in [`at_start`](Self::at_start).
    pub start: usize,
    /// The text when typing began (after an operator's deletion), taken at the first step
    /// after the command's effects were applied. IDE edits to the text around the session
    /// are made to it too, so it differs from the current text only by what was typed.
    pub at_start: Option<Rope>,
    /// What the session changed since `at_start` was taken (ADR 1221).
    pub typed: Typed,
    /// `3i`: the text is inserted this many times.
    pub count: usize,
    /// What a count's extra copies start with (`3o`: a line break and the indent).
    pub repeat_prefix: String,
    /// `R`: the characters (whole clusters) replaced, to put back on Backspace (`None`:
    /// appended).
    pub replaced: Vec<Option<String>>,
    /// `R`: the clusters from before where it began that a character typed joined (a mark
    /// after the `e` before it, 🇩 after a lone 🇩), with the length of `replaced` then:
    /// Backspace there gives the cluster back as it was, the caret after it (hardening AB,
    /// ADR 1293).
    pub joined: Vec<(usize, String)>,
    /// A block insert (`I`/`A`/`c` in visual block mode).
    pub block: Option<BlockInsert>,
    /// `<C-o>`: one normal mode command, then back.
    pub one_command: bool,
    /// `R`: the session replaces (`<C-o>` comes back to Replace mode).
    pub replace: bool,
    /// After `<C-o>`'s command: the insert starts again where the caret is once the
    /// command's effects have landed (an undo moves the caret only when the editor runs it),
    /// at the next key or caret sync (hardening AE, ADR 1322).
    pub restart: bool,
    /// Where the restart goes ([`CtrlOEnd`]): after the last character of the caret's line
    /// when `<C-o>`'s command left the caret there in Vim (hardening AH, ADR 1350).
    pub restart_eol: CtrlOEnd,
    /// The insert started again after an arrow key or `<C-o>`: when nothing is typed from
    /// there, `".` and the `'.` mark keep the text and place typed before (ADR 1355).
    pub split: bool,
    /// `<C-r>` waits for a register name.
    pub ctrl_r: bool,
}

/// What `<C-o>`'s command did with the caret at a line's end (`:help i_CTRL-O`). Vim moves a
/// caret past the end onto the last character for the command, and lets the command's own
/// caret stay past the last character; the insert starts again there (hardening AH, ADR
/// 1350).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CtrlOEnd {
    /// The command's caret went to or past the line's end: `D`, `dw` or `x` at the end, `$`,
    /// `~` on the last character, `j`/`k` past a shorter line's end.
    pub past: bool,
    /// The caret was past the end of this line when `<C-o>` was typed: on that line's last
    /// character after the command, the insert starts after it (`A<C-o>l`, `A<C-o>X`).
    pub from_line: Option<usize>,
}

/// A `<C-o>` command that queued keys (`.`, a macro) with an end marker after them: one per
/// marker in the queue, the newest last, as the markers of nested runs come off the queue
/// first (hardening AL, ADR 1393).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CtrlOFrame {
    /// The insert `<C-o>` left was Replace mode.
    pub replace: bool,
    /// The keys are a macro's: once they have run, the insert starts again also when they
    /// started and ended an insert of their own, as Vim's does. A `.`'s insert ends with its
    /// Esc (ADR 1357).
    pub macro_run: bool,
}

/// The command line being typed.
#[derive(Clone, Debug, Default)]
pub(super) struct Cmdline {
    pub text: String,
    /// Where the cursor was (a search previews from here and goes back on Esc).
    pub origin: usize,
    /// The command a search completes (`d/foo<CR>`, `3/foo<CR>`): its operator, count,
    /// register and keys.
    pub saved: Pending,
    /// The selection a search in visual mode extends.
    pub visual: Option<Visual>,
    pub completions: Vec<String>,
    pub completion_ix: Option<usize>,
    pub history_ix: Option<usize>,
    /// The visual mode it was opened from (`:'<,'>`).
    pub from_visual: bool,
    pub ctrl_r: bool,
    /// The text before the word `<Tab>` completes.
    pub completion_prefix: String,
}

/// What the status bar shows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Status {
    pub mode: &'static str,
    /// Keys typed for an unfinished command (`2d`, `"a`, `<leader>f`).
    pub showcmd: String,
    pub recording: Option<char>,
    /// The command line: its prompt (`:`, `/`, `?`) and text.
    pub cmdline: Option<(char, String)>,
    /// `:` completions and the selected one.
    pub completions: Vec<String>,
    pub completion_ix: Option<usize>,
}

/// The Vim engine.
pub struct Vim {
    pub options: Options,
    pub(super) mode: Mode,
    pub(super) mappings: Mappings,
    pub(super) leader: Key,
    pub(super) queue: VecDeque<Input>,
    /// Keys waiting for a mapping to complete.
    pub(super) held: Vec<Input>,
    pub(super) pend: Pending,
    pub(super) cursor: usize,
    /// The caret the editor should have after the last effects.
    pub(super) expected: Option<usize>,
    /// The column `j`/`k` keep (`usize::MAX`: the line end, after `$`).
    pub(super) curswant: Option<usize>,
    pub(super) visual: Visual,
    pub(super) last_visual: Option<(u64, Visual)>,
    pub registers: Registers,
    pub(super) marks: HashMap<(u64, char), usize>,
    pub(super) jumps: Vec<(u64, usize)>,
    pub(super) jump_ix: usize,
    pub(super) last_find: Option<(char, bool, bool)>,
    pub(super) last_search: Option<(String, bool)>,
    /// The last search is highlighted (`:noh` turns it off until the next search).
    pub(super) hl_on: bool,
    pub(super) last_sub: Option<(String, String, String)>,
    pub(super) change: Option<ChangeTrack>,
    pub(super) insert: Option<InsertSession>,
    pub(super) dot: Option<Dot>,
    /// A `.` replay's insert record, applied when the replay enters insert mode.
    pub(super) dot_insert: Option<InsertRecord>,
    pub(super) recording: Option<(char, Vec<Key>)>,
    pub(super) last_macro: Option<char>,
    pub(super) cmdline: Cmdline,
    pub(super) history: Vec<String>,
    pub(super) search_history: Vec<String>,
    pub(super) out: Vec<Effect>,
    /// The key being processed is a replay.
    pub(super) replaying: bool,
    /// A visual change's extent, recorded for `.` when the command ends.
    pub(super) dot_visual: Option<VisualExtent>,
    /// Insert mode was entered from a `<C-o>` command that is still running.
    pub(super) return_to_insert: bool,
    /// What the running `<C-o>` command did with the caret at a line's end (ADR 1350).
    pub(super) ctrl_o_end: CtrlOEnd,
    /// For each of the engine's edits whose event has not come, whether the marks followed
    /// it when it was made (hardening AL, ADR 1394).
    pub(super) own_followed: VecDeque<bool>,
    /// An undo or redo ran since the user's last key: edits after it follow at their events.
    pub(super) history_pending: bool,
    /// The `<C-o>` command just run handed the IDE a command or an action, which can open
    /// another tab: there the insert goes on, as Vim's does after `<C-o>:e` (hardening AL,
    /// ADR 1395). Until the update that ran it ends ([`Vim::run_over`]), or, when the command
    /// waits for something ([`Vim::ctrl_o_awaits`]), until the user's next key or click
    /// (hardening AO, ADR 1422).
    pub(super) ctrl_o_left: bool,
    /// What the command that set [`Vim::ctrl_o_left`] waits for: a file `:e` or `:sp` is
    /// still opening, or Go to Definition's answer.
    pub(super) ctrl_o_awaits: Option<CtrlOAwait>,
    /// The key being run was refused by a read-only tab (ADR 1421).
    pub(super) refused: bool,
    /// The insert to start in the tab switched to: Replace mode or not.
    pub(super) resume_after_switch: Option<bool>,
    /// The buffer of the text the engine saw last.
    pub(super) last_buffer: Option<u64>,
    /// The end markers in the queue, one each (hardening AL, ADR 1393): counted, so the
    /// check after every key does not look through a long macro's queued keys.
    pub(super) ctrl_o_frames: Vec<CtrlOFrame>,
    /// How many of [`Vim::ctrl_o_frames`] there were when the running `<C-o>` was typed: its
    /// command is done when none of its own is left. One inside a macro run from `<C-o>`
    /// does not wait for the outer run's marker.
    pub(super) ctrl_o_base: usize,
    pub(super) map_depth: usize,
    /// The keys and count of the command that started the insert session, for `.`.
    pub(super) pending_dot: Option<(Vec<Key>, Option<usize>)>,
    /// `.` is running: it does not replace itself.
    pub(super) replaying_dot: bool,
    /// The key just run failed (a motion that cannot move, a search with no match, an
    /// error): the rest of a macro, `.` or mapping is dropped (VIM-02, ADR 1130).
    pub(super) failed: bool,
    /// A macro run in progress: its changes become one undo step (VIM-01, ADR 1130).
    pub(super) macro_group: Option<MacroGroup>,
    /// What each planned insert of a macro run puts in, in the order the replay reaches
    /// them (VIM-07, ADR 1131).
    pub(super) macro_records: VecDeque<InsertRecord>,
    /// While recording: where the insert session being typed began in the recorded keys
    /// (`None`: not one a replay can take from its record).
    pub(super) rec_session: Option<usize>,
    /// While recording: the insert sessions typed so far (their keys and what they put in).
    pub(super) rec_plan: Vec<PlannedInsert>,
    /// Per register: the keys recorded and the inserts they made (ADR 1131).
    pub(super) macro_plans: HashMap<char, (Vec<Key>, Vec<PlannedInsert>)>,
    /// Ctrl keys the user's keymap binds to IDE actions: Vim leaves them alone (VIM-12,
    /// ADR 1134).
    pub(super) ide_ctrl: Vec<char>,
    /// The buffer's word characters beyond letters, digits and `_`, for `\<` and `\>` in
    /// searches (set each step; ADR 1139).
    pub(super) word_extra: &'static str,
    /// Why the run was interrupted, shown by the next step (ADR 1195).
    pub(super) interrupted: Option<String>,
}

/// What a `<C-o>` command that handed the IDE a command waits for (hardening AO, ADR 1422).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CtrlOAwait {
    /// A file `:e` or `:sp` opens, which can take a read from disk.
    Open,
    /// Go to Definition's answer from the language server.
    Definition,
}

/// The IDE action Go to Definition (`gd`, `gD`), whose answer comes later.
const DEFINITION: &str = "GoToDefinition";

/// A macro run's changes so far (ADR 1130).
pub(super) struct MacroGroup {
    /// The text before the run.
    pub before: Rope,
    /// Editor undo steps since `before` or the last collapse, counted high (every edit
    /// before its own change collapsed it).
    pub steps: usize,
}

/// An insert session typed while recording a macro: the recorded keys `keys` typed it,
/// and it put in `record` (ADR 1131).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PlannedInsert {
    pub keys: Range<usize>,
    pub record: InsertRecord,
}

impl Default for Vim {
    fn default() -> Self {
        Self::new()
    }
}

/// The Ctrl keys normal and visual mode take (ADR 0681): scrolling (`d u f b e y`), redo,
/// block visual, the jump list (`o i`), `<C-a>`/`<C-x>`, the `<C-w>` window prefix and
/// `<C-g>`. Every other Ctrl chord (Ctrl+S, Ctrl+P, Ctrl+Q, Ctrl+N, Ctrl+Shift+…) stays the
/// IDE's.
pub(super) const NORMAL_CTRL: &str = "dufbeyrvoiaxwg[";

/// The deepest recursion of mappings (Vim's `maxmapdepth`).
const MAX_MAP_DEPTH: usize = 1000;

/// A macro run collapses its changes so far into its one undo step at least this often, so
/// the editor's undo (1000 transactions, gpui-base's `MAX_UNDO_TRANSACTIONS`) still holds
/// the text before the run (VIM-01, ADR 1130).
const MACRO_CHUNK: usize = 400;

/// Keys the engine reads as the start of a command of its own (`gg`, `zz`, `[d`): a mapping
/// that starts with one waits for the next key instead of timing out, as the built-in
/// prefix would (ADR 1134).
const ENGINE_PREFIXES: &str = "gz[]Z";

impl Vim {
    pub fn new() -> Self {
        let leader = Key::ch(' ');
        Self {
            options: Options::default(),
            mode: Mode::Normal,
            mappings: super::mapping::defaults(leader),
            leader,
            queue: VecDeque::new(),
            held: Vec::new(),
            pend: Pending::default(),
            cursor: 0,
            expected: None,
            curswant: None,
            visual: Visual {
                anchor: 0,
                head: 0,
                kind: VisualKind::Char,
                to_eol: false,
            },
            last_visual: None,
            registers: Registers::default(),
            marks: HashMap::new(),
            jumps: Vec::new(),
            jump_ix: 0,
            last_find: None,
            last_search: None,
            hl_on: false,
            last_sub: None,
            change: None,
            insert: None,
            dot: None,
            dot_insert: None,
            recording: None,
            last_macro: None,
            cmdline: Cmdline::default(),
            history: Vec::new(),
            search_history: Vec::new(),
            out: Vec::new(),
            replaying: false,
            dot_visual: None,
            return_to_insert: false,
            ctrl_o_frames: Vec::new(),
            ctrl_o_base: 0,
            own_followed: VecDeque::new(),
            history_pending: false,
            ctrl_o_left: false,
            ctrl_o_awaits: None,
            refused: false,
            resume_after_switch: None,
            last_buffer: None,
            ctrl_o_end: CtrlOEnd::default(),
            map_depth: 0,
            pending_dot: None,
            replaying_dot: false,
            failed: false,
            macro_group: None,
            macro_records: VecDeque::new(),
            rec_session: None,
            rec_plan: Vec::new(),
            macro_plans: HashMap::new(),
            ide_ctrl: Vec::new(),
            word_extra: "",
            interrupted: None,
        }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// `<C-o>`'s command switched tabs: the insert goes on in the new one at the next
    /// [`Vim::sync`] (hardening AL, ADR 1395).
    pub fn resume_pending(&self) -> bool {
        self.resume_after_switch.is_some()
    }

    /// The update that ran keys is over, with the IDE actions it dispatched: a `<C-o>`
    /// command that opened no tab by now and waits for nothing is done, and a tab switch
    /// after this one is the user's (hardening AO, ADR 1422).
    pub fn run_over(&mut self) {
        if self.ctrl_o_awaits.is_none() {
            self.ctrl_o_left = false;
        }
    }

    /// `<C-o>`'s command waits for Go to Definition's answer, which can still open another
    /// tab.
    pub fn ctrl_o_awaits_definition(&self) -> bool {
        self.ctrl_o_left && self.ctrl_o_awaits == Some(CtrlOAwait::Definition)
    }

    /// The user typed or clicked, or what `<C-o>`'s command waited for came (a definition in
    /// this file): a tab switch from here on is not the command's.
    pub fn ctrl_o_wait_over(&mut self) {
        self.ctrl_o_left = false;
        self.ctrl_o_awaits = None;
    }

    /// The leader key.
    pub fn leader(&self) -> Key {
        self.leader
    }

    /// Replaces the mappings (defaults plus the user's lines) and the leader.
    pub fn set_mappings(&mut self, mappings: Mappings, leader: Key) {
        self.mappings = mappings;
        self.leader = leader;
    }

    /// The mappings.
    pub fn mappings(&self) -> &Mappings {
        &self.mappings
    }

    /// Ctrl keys the user's keymap binds to IDE actions (`ctrl-w CloseTab` in keymap.txt):
    /// Vim leaves them to the IDE in every mode, unless a Vim mapping takes them (VIM-12,
    /// ADR 1134).
    pub fn set_ide_ctrl(&mut self, keys: Vec<char>) {
        self.ide_ctrl = keys;
    }

    /// Queues a key typed by the user. Esc or Ctrl+C typed while a macro's or `.`'s keys
    /// are still queued interrupts it instead (`:help CTRL-C`; ADR 1195).
    pub fn feed(&mut self, key: Key) {
        // A key the user typed: the events of the run before it have come or are forgotten
        // (ADR 1271), so its edits are all followed (ADR 1394).
        self.own_followed.clear();
        self.history_pending = false;
        self.ctrl_o_wait_over();
        if (key.is_escape() || key == Key::ctrl('c')) && self.queue.iter().any(|i| i.replay) {
            self.interrupt("Macro interrupted");
            return;
        }
        self.queue.push_back(Input {
            key,
            remap: true,
            replay: false,
            mapped: false,
            recorded: false,
        });
    }

    /// Text the platform typed outside insert mode (a dead key's or an input method's
    /// commit) is keys, as Vim reads it (VIM-04, ADR 1133). Line breaks and tabs are Enter
    /// and Tab; other control characters are dropped. Returns whether any key was queued.
    pub fn feed_text(&mut self, text: &str) -> bool {
        let mut any = false;
        for c in text.chars() {
            let k = match c {
                '\n' | '\r' => Key::ENTER,
                '\t' => Key::special(Code::Tab),
                c if c.is_control() => continue,
                c => Key::ch(c),
            };
            self.feed(k);
            any = true;
        }
        any
    }

    /// Ends a running macro, `.` or mapping: its queued keys go (keys the user typed stay),
    /// and the next step ends what it was doing as Esc would, closes its undo group and
    /// shows `why` as an error. The adapter calls it when a keystroke reaches its step cap
    /// (a recursive macro that never fails), so the keys typed next are not queued behind
    /// a replay that never ends (hardening R, ADR 1195).
    pub fn interrupt(&mut self, why: &str) {
        self.queue.retain(|i| !i.replay && !i.mapped);
        // An interrupted macro does not start an insert when its end marker comes.
        for f in &mut self.ctrl_o_frames {
            f.macro_run = false;
        }
        self.held.retain(|i| !i.replay && !i.mapped);
        self.macro_records.clear();
        self.replaying_dot = false;
        self.dot_insert = None;
        self.map_depth = 0;
        self.interrupted = Some(why.to_owned());
        self.queue.push_front(Input {
            key: super::insert::INTERRUPT,
            remap: false,
            replay: false,
            mapped: false,
            recorded: true,
        });
    }

    /// Whether a macro's, `.`'s or a mapping's keys are still queued (a run a click stops;
    /// ADR 1273).
    pub fn replay_queued(&self) -> bool {
        self.queue.iter().any(|i| i.replay || i.mapped)
    }

    /// Whether the engine takes this key in the mode it is in. Keys it leaves alone go to
    /// the IDE untouched: Cmd and Alt chords, function keys, the Ctrl keys normal mode does
    /// not use (Ctrl+S, Ctrl+P, Ctrl+Shift+P …), and Esc with nothing to cancel (the
    /// editor's popups close on it). A mapping for the key always takes it. Insert mode asks
    /// [`Vim::passthrough`] first.
    pub fn wants(&self, k: Key) -> bool {
        if !self.held.is_empty() || !self.queue.is_empty() {
            return true;
        }
        match self.mode {
            Mode::Cmdline(_) => !k.cmd && !k.alt,
            Mode::Insert | Mode::Replace => true,
            Mode::Normal | Mode::Visual(_) => {
                let pending = !self.pend.typed.is_empty();
                if let Some(mode) = self.map_mode()
                    && !matches!(self.mappings.lookup(mode, &[k]), Lookup::None)
                {
                    return true;
                }
                if k.is_escape() {
                    return pending
                        || matches!(self.mode, Mode::Visual(_))
                        || self.return_to_insert;
                }
                if self.pend.arg.is_some()
                    && matches!(k.code, Code::Char(_))
                    && !k.ctrl
                    && !k.cmd
                    && !k.alt
                {
                    return true;
                }
                if k.cmd || k.alt {
                    return false;
                }
                match k.code {
                    Code::F(_) | Code::Insert | Code::Delete => false,
                    Code::Char(c) if k.ctrl => {
                        NORMAL_CTRL.contains(c) && !self.ide_ctrl.contains(&c)
                    }
                    _ => true,
                }
            }
        }
    }

    /// The status bar's view of the engine.
    pub fn status(&self) -> Status {
        let mut showcmd = String::new();
        for k in self
            .held
            .iter()
            .map(|i| i.key)
            .chain(self.pend.typed.iter().copied())
        {
            showcmd.push_str(&k.to_string());
        }
        let cmdline = match self.mode {
            Mode::Cmdline(k) => Some((
                match k {
                    CmdKind::Ex => ':',
                    CmdKind::SearchForward => '/',
                    CmdKind::SearchBackward => '?',
                },
                self.cmdline.text.clone(),
            )),
            _ => None,
        };
        let insert_label =
            self.insert.as_ref().is_some_and(|s| s.one_command) || self.return_to_insert;
        Status {
            mode: if insert_label && self.mode == Mode::Normal {
                "(INSERT)"
            } else {
                self.mode.label()
            },
            showcmd,
            recording: self.recording.as_ref().map(|r| r.0),
            cmdline,
            completions: self.cmdline.completions.clone(),
            completion_ix: self.cmdline.completion_ix,
        }
    }

    /// The cursor the engine believes in.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Whether the editor's caret at `cursor` is where the engine's last effects put it
    /// (anything else moved it: a click, a jump, an IDE action).
    pub fn expects(&self, cursor: usize) -> bool {
        self.expected == Some(cursor)
    }

    /// The word characters beyond letters, digits and `_`.
    pub(super) fn extra(ctx: &Ctx) -> &'static str {
        if ctx.elixir { "?!" } else { "" }
    }

    pub(super) fn case_rules(&self) -> CaseRules {
        CaseRules {
            ignorecase: self.options.ignorecase,
            smartcase: self.options.smartcase,
        }
    }

    // ----- effects -----

    pub(super) fn emit(&mut self, e: Effect) {
        if matches!(e, Effect::Undo(_) | Effect::Redo(_)) {
            // Its edits are known when the editor reports them, after the run: the run's
            // later edits wait for their events too, so marks follow edits in the order
            // the editor made them (hardening AL, ADR 1394).
            self.history_pending = true;
            // The caret the undo leaves is the editor's, not the engine's, also where it is
            // the offset the engine's caret had: normal mode then clamps it off the line
            // break (`u` of text typed at a line's end; hardening AO, ADR 1424).
            self.expected = None;
        }
        self.out.push(e);
    }

    /// Moves the caret (normal mode clamps it to the last character of its line).
    pub(super) fn set_cursor(&mut self, b: usize, ctx_len: usize) {
        self.cursor = b.min(ctx_len);
        self.expected = Some(self.cursor);
        self.emit(Effect::Cursor(self.cursor));
    }

    /// A normal-mode position: never on a line break unless the line is empty.
    pub(super) fn clamp_normal(t: &Text, b: usize) -> usize {
        let l = t.line_of(b);
        b.min(t.last_char(l)).max(t.line_start(l))
    }

    /// One edit (one editor undo step), counted in the change in progress. In an insert
    /// session it is the session's own (ADR 1221).
    pub(super) fn edit(&mut self, ctx: &Ctx, range: Range<usize>, text: String) {
        // A read-only tab refuses it: nothing is made, so nothing follows it (marks, jumps,
        // `gv`, the change), and the command fails as Vim's does with `nomodifiable`
        // (hardening AO, ADR 1421).
        if ctx.read_only {
            self.refuse();
            return;
        }
        if let Some(s) = &mut self.insert
            && s.at_start.is_some()
        {
            s.typed
                .take(range.start, range.end, range.start + text.len());
        }
        // An edit that changes nothing makes no step in the editor's undo (gpui-base drops
        // it): counted as one, a collapse of a change that came to nothing would undo steps
        // from before it (ADR 1356). Known for the step's first edit, against the text the
        // step began with; a later one is counted, high.
        // The step's first edit: `ctx.text` is the text it applies to.
        let first = !self.out.iter().any(|e| {
            matches!(
                e,
                Effect::Edit { .. } | Effect::Undo(_) | Effect::Redo(_) | Effect::Collapse { .. }
            )
        });
        let noop = range.len() == text.len()
            && range.start <= range.end
            && range.end <= ctx.text.len()
            && first
            && ctx.text.is_char_boundary(range.start)
            && ctx.text.is_char_boundary(range.end)
            && ctx.text.slice(range.clone()) == text.as_str();
        if self.change.is_none() {
            self.start_change(ctx.text);
        }
        let Some(ch) = &mut self.change else {
            return;
        };
        ch.steps += 1;
        ch.noops += usize::from(noop);
        if let Some(g) = &mut self.macro_group
            && !noop
        {
            g.steps += 1;
        }
        // Marks, jumps and `gv` follow the edit now, not when the editor reports it: a mark
        // set after it in the run (`'^` and `'.` after a count's copies, `ma` in a macro) is
        // already in the text after it, and moving it again at the event put it past the
        // copies (hardening AL, ADR 1394). After an undo or redo in the run, whose edits are
        // known only from their events, at the event, in order.
        let now = !self.history_pending;
        if now {
            let (s, oe, ne) = if first && range.start == 0 && range.end == ctx.text.len() {
                // The adapter narrows an edit over the whole text to what changed
                // (`narrow_edit`); so do the marks.
                diff(ctx.text, &Rope::from(text.as_str()))
            } else {
                (range.start, range.end, range.start + text.len())
            };
            self.positions_follow(ctx.buffer, s, oe, ne);
        }
        // The adapter makes no edit, and the editor no event, for an empty one.
        if !(range.is_empty() && text.is_empty()) {
            self.own_followed.push_back(now);
        }
        self.emit(Effect::Edit { range, text });
    }

    /// A read-only tab refuses the command (hardening AO, ADR 1421): it says so once, the
    /// rest of a macro, `.` or mapping is dropped, and when the key is over the caret and the
    /// mode are put back ([`Vim::after_refusal`]).
    pub(super) fn refuse(&mut self) {
        if !self
            .out
            .iter()
            .any(|e| matches!(e, Effect::Error(m) if m == READ_ONLY))
        {
            self.error(READ_ONLY);
        }
        self.fail();
        self.refused = true;
    }

    /// After a key or a sync a read-only tab refused: as Vim's `E21` (`nomodifiable`) leaves
    /// them, the caret is where the editor has it, not where the edit would have put it, and
    /// an insert or Replace mode the command would have started is not entered (hardening
    /// AO, ADR 1421). An operator on a visual selection (`vjd`) leaves it at the selection's
    /// start, `visual_start`, as Vim's does.
    fn after_refusal(&mut self, ctx: &Ctx, mode_before: Mode, visual_start: Option<usize>) {
        if !std::mem::take(&mut self.refused) {
            return;
        }
        self.out
            .retain(|e| !matches!(e, Effect::Cursor(_) | Effect::Select { .. }));
        let typing = |m: Mode| matches!(m, Mode::Insert | Mode::Replace);
        if typing(self.mode) && !typing(mode_before) {
            self.insert = None;
            self.change = None;
            self.return_to_insert = false;
            self.mode = Mode::Normal;
        }
        if matches!(self.mode, Mode::Visual(_)) {
            self.mode = Mode::Normal;
        }
        let t = Text::new(ctx.text);
        let at = t.snap(visual_start.unwrap_or(ctx.cursor).min(ctx.text.len()));
        let c = if self.mode == Mode::Normal {
            Self::clamp_normal(&t, at)
        } else {
            at
        };
        self.cursor = c;
        self.expected = Some(c);
        self.curswant = None;
        self.emit(Effect::Cursor(c));
    }

    /// A change begins at `text`: the applier marks where the editor's undo history stands,
    /// so the collapse at its end undoes its own steps (hardening AO, ADR 1420).
    fn start_change(&mut self, text: &Rope) {
        self.change = Some(ChangeTrack::new(text));
        self.emit(Effect::Begin(Scope::Change));
    }

    /// Starts tracking a change at the current text (before an insert session that may
    /// not edit until the user types).
    pub(super) fn begin_change(&mut self, ctx: &Ctx) {
        if self.change.is_none() {
            self.start_change(ctx.text);
        }
    }

    /// Ends the change in progress: one undo step for all of it.
    pub(super) fn end_change(&mut self) {
        if let Some(ch) = self.change.take()
            && ch.undo_steps() > 1
        {
            let cap = ch.undo_steps() + 1;
            self.emit(Effect::Collapse {
                before: ch.before,
                cap,
                scope: Scope::Change,
            });
            let c = self.cursor;
            self.expected = Some(c);
            self.emit(Effect::Cursor(c));
        }
    }

    /// Ends the change in progress as its own undo step, also when it is one step of the
    /// editor's typing, which the editor would otherwise join to the typing that follows
    /// (an arrow key in insert mode; VIM-13, ADR 1136).
    pub(super) fn seal_change(&mut self) {
        if let Some(ch) = self.change.take()
            && (ch.steps - ch.noops.min(ch.steps) > 1 || ch.observed > 0)
        {
            let cap = ch.undo_steps() + 1;
            self.emit(Effect::Collapse {
                before: ch.before,
                cap,
                scope: Scope::Change,
            });
            let c = self.cursor;
            self.expected = Some(c);
            self.emit(Effect::Cursor(c));
        }
    }

    /// The editor reports an edit, with what the adapter expected of it (`by`: the engine's
    /// own edit, the engine's undo or redo, or `None`, an edit the engine did not ask for:
    /// typing, an IDE action) and the text after it: marks move with it, a change in progress
    /// counts the edits it did not make itself (the editor's typing), to bound the collapse's
    /// undo, and an insert session tells its own typing from an IDE edit around it (ADR 1221).
    ///
    /// The engine's undo and redo run when the engine asks (ADR 1291), so the text the next
    /// key sees has them, and their events come later. An insert session or a change begun
    /// after one already holds it: neither takes its event (hardening AE, ADR 1322).
    pub fn observed_edit(
        &mut self,
        buffer: u64,
        start: usize,
        old_end: usize,
        new_end: usize,
        by: Option<super::events::Expected>,
        after: &Rope,
    ) {
        use super::events::Expected;
        let ours = by == Some(Expected::Own);
        let ide = by.is_none();
        if ide && let Some(ch) = &mut self.change {
            ch.observed += 1;
        }
        if !ours && let Some(g) = &mut self.macro_group {
            g.steps += 1;
        }
        // The engine's own edits moved them when made, unless an undo of the run came
        // before ([`Vim::edit`]; ADR 1394).
        let followed = ours && self.own_followed.pop_front().unwrap_or(false);
        if !followed {
            self.positions_follow(buffer, start, old_end, new_end);
        }
        if ide && let Some(s) = &mut self.insert {
            s.observed(start, old_end, new_end, after);
            // Replace mode's stacks hold the clusters just before the caret: an edit before
            // it changes what they cover, so Backspace only moves from here (ADR 1320).
            if self.mode == Mode::Replace && start < self.cursor {
                s.replaced.clear();
                s.joined.clear();
            }
        }
    }

    /// The editor's line-ending check fixed one line break (ADR 1112): `added`, a `\r` put
    /// in at `at` before the `\n` there (a CRLF file), or else the `\r` at `at` taken out
    /// (an LF file). Reported one break at a time, each at its offset once the ones before it
    /// are fixed, in place of the check's undo and redo: whether the break is one the session
    /// typed is known exactly, where an edit's offsets alone can't tell a `\r` put before the
    /// break `O` opened from a key typed there (hardening U, ADR 1222).
    pub fn observed_line_ending(&mut self, buffer: u64, at: usize, added: bool) {
        let (old_end, new_end) = if added { (at, at + 1) } else { (at + 1, at) };
        self.positions_follow(buffer, at, old_end, new_end);
        // The editor's caret moves with the fix: the engine's own caret is still its own, so
        // Replace mode keeps what Backspace puts back (`R<CR><BS>` in a CRLF file; ADR 1320).
        if at < self.cursor && self.expected == Some(self.cursor) {
            let c = if added {
                self.cursor + 1
            } else {
                self.cursor - 1
            };
            self.cursor = c;
            self.expected = Some(c);
        }
        let Some(s) = &mut self.insert else {
            return;
        };
        let Some(base) = &mut s.at_start else {
            if s.start > at {
                s.start = (s.start as isize + new_end as isize - old_end as isize) as usize;
            }
            return;
        };
        let t = &mut s.typed;
        let fix = |base: &mut Rope, b: usize| {
            if added && b <= base.len() && base.is_char_boundary(b) {
                base.insert(b, "\r");
                true
            } else if !added && b < base.len() && base.byte(b) == b'\r' {
                base.remove(b..b + 1);
                true
            } else {
                false
            }
        };
        let kept = if at >= t.lo && at < t.hi {
            // A break the session typed: what `.` repeats ends in the file's ending.
            t.take(at, old_end, new_end);
            true
        } else if at < t.lo {
            let ok = fix(base, at);
            if ok {
                let d = if added { 1 } else { -1 };
                s.start = (s.start as isize + d) as usize;
                t.shift(d);
            }
            ok
        } else {
            fix(base, t.base(at))
        };
        if !kept {
            // Out of step (never expected): the starting text is taken again at the next
            // key, and `.` repeats what is typed from there.
            s.at_start = None;
        }
    }

    /// Marks, jumps and `gv`'s selection move with an edit to `buffer`.
    fn positions_follow(&mut self, buffer: u64, start: usize, old_end: usize, new_end: usize) {
        let delta = new_end as isize - old_end as isize;
        for ((b, _), pos) in self.marks.iter_mut() {
            if *b != buffer {
                continue;
            }
            if *pos >= old_end {
                *pos = (*pos as isize + delta).max(start as isize) as usize;
            } else if *pos > start {
                *pos = start;
            }
        }
        // A jump inside the edited span goes to its start, as a mark does: left there, it
        // could point inside a character the edit put in (hardening AH, ADR 1358).
        for (b, pos) in self.jumps.iter_mut() {
            if *b != buffer {
                continue;
            }
            if *pos >= old_end {
                *pos = (*pos as isize + delta).max(start as isize) as usize;
            } else if *pos > start {
                *pos = start;
            }
        }
        // `gv`'s selection moves as the marks do, so it never points into the middle of a
        // character after an edit (hardening R, ADR 1193).
        if let Some((b, v)) = &mut self.last_visual
            && *b == buffer
        {
            for pos in [&mut v.anchor, &mut v.head] {
                if *pos >= old_end {
                    *pos = (*pos as isize + delta).max(start as isize) as usize;
                } else if *pos > start {
                    *pos = start;
                }
            }
        }
    }

    pub(super) fn message(&mut self, m: impl Into<String>) {
        self.emit(Effect::Message(m.into()));
    }

    pub(super) fn error(&mut self, m: impl Into<String>) {
        self.failed = true;
        self.emit(Effect::Error(m.into()));
    }

    /// The command failed (Vim beeps): a macro, `.` or mapping stops here.
    pub(super) fn fail(&mut self) {
        self.failed = true;
    }

    /// After a failed command: the keys a macro, `.` or a mapping queued are dropped, as
    /// Vim drops the rest of an executed register or mapping at an error or beep
    /// (`:help map-error`). Keys the user typed ahead stay.
    fn flush_replay(&mut self) {
        self.failed = false;
        self.queue.retain(|i| !i.replay && !i.mapped);
        self.held.retain(|i| !i.replay && !i.mapped);
        self.macro_records.clear();
        if self.replaying_dot {
            self.replaying_dot = false;
            self.dot_insert = None;
        }
    }

    /// A macro run's changes become one undo step: when the run is over, and every
    /// [`MACRO_CHUNK`] steps on the way so the editor's undo still reaches the text before
    /// it (VIM-01, ADR 1130). Only between changes.
    fn macro_group_check(&mut self) {
        let Some(g) = &self.macro_group else {
            return;
        };
        if self.change.is_some() {
            return;
        }
        let running = self.queue.iter().any(|i| i.replay);
        if running && g.steps < MACRO_CHUNK {
            return;
        }
        let Some(g) = self.macro_group.take() else {
            return;
        };
        if g.steps > 1 {
            // The run's own steps, counted from where it began (hardening AO, ADR 1420): a
            // run that came back to its starting text on the way (`xPx`) is undone to its
            // start, not to the first time it met that text.
            self.emit(Effect::Collapse {
                before: g.before.clone(),
                cap: g.steps + 1,
                scope: Scope::Macro,
            });
            let c = self.cursor;
            self.expected = Some(c);
            self.emit(Effect::Cursor(c));
        }
        if running {
            self.macro_group = Some(MacroGroup {
                before: g.before,
                steps: 1,
            });
        }
    }

    /// Resets the command being typed.
    pub(super) fn reset_pending(&mut self) {
        self.pend = Pending::default();
    }

    // ----- input -----

    /// The editor's caret moved by itself (a click, a jump, an undo): adopt it. Returns
    /// effects for the editor (a normal-mode cursor clamped off the line break).
    pub fn sync(&mut self, ctx: &Ctx) -> Vec<Effect> {
        let mode = self.mode;
        self.adopt(ctx, false);
        self.after_refusal(ctx, mode, None);
        std::mem::take(&mut self.out)
    }

    /// `mid_run`: between two keys of one run. There an insert's or Replace mode's own caret
    /// may lie inside a cluster for a moment: the first half of a flag an input method commits
    /// pairs with the regional indicator after it until the second half comes (hardening Z,
    /// ADR 1270). When the keys have run, [`Vim::sync`] snaps it in insert mode, where the
    /// editor types next. Replace mode's own caret stays: the engine types there, and the
    /// character it just put in (a lone regional indicator, 🇩 before 🇺🇸) can pair with the
    /// text after it; at the cluster's start Backspace would put the replaced character back
    /// over the one before, and the next character would replace the one just typed
    /// (hardening AB, ADR 1293).
    fn adopt(&mut self, ctx: &Ctx, mid_run: bool) {
        self.last_buffer = Some(ctx.buffer);
        let own = self.expected == Some(ctx.cursor);
        self.adopt_caret(ctx, mid_run);
        // The tab `<C-o>`'s command switched to: the insert goes on here (ADR 1395).
        if let Some(replace) = self.resume_after_switch.take()
            && self.mode == Mode::Normal
            && self.insert.is_none()
        {
            let at = self.cursor.min(ctx.text.len());
            self.start_insert_with(ctx, at, 1);
            if let Some(s) = &mut self.insert {
                s.replace = replace;
            }
            self.ctrl_o_end = CtrlOEnd::default();
            self.resume_insert();
        }
        // `<C-o>`'s command has run and its effects have landed: the insert starts again at
        // the caret, a change of its own (`:help ins-special-special`; ADR 1322).
        if matches!(self.mode, Mode::Insert | Mode::Replace)
            && let Some(s) = &mut self.insert
            && s.restart
        {
            let mut at = self.cursor.min(ctx.text.len());
            // After the line's last character where Vim's command left its caret past it, or
            // on the last character of the line the caret was past the end of when `<C-o>`
            // was typed (`:help i_CTRL-O`; hardening AH, ADR 1350). Only for the engine's own
            // caret: an undo's is where the editor put it.
            let end = std::mem::take(&mut s.restart_eol);
            if own {
                let t = Text::new(ctx.text);
                let l = t.line_of(at);
                let (ls, le) = (t.line_start(l), t.line_end(l));
                let on_last = le > ls && at == t.last_char(l);
                if at < le && (end.past || end.from_line == Some(l) && on_last) {
                    at = le;
                    self.cursor = le;
                    self.expected = Some(le);
                    self.emit(Effect::Cursor(le));
                }
            }
            let Some(s) = &mut self.insert else {
                return;
            };
            s.restart = false;
            s.start = at;
            s.at_start = None;
            s.typed = Typed::at(at);
            self.begin_change(ctx);
            // The command's effects have landed: the text now is what the insert starts
            // from, whatever comes next (an input method's commit goes straight to the
            // editor; hardening AH, ADR 1352).
            self.snapshot(ctx.text);
        }
    }

    /// [`Vim::adopt`]'s caret: the editor's, snapped as the mode wants it. In Replace mode a
    /// caret the engine did not put there (a click, a jump, an IDE edit before it) is a new
    /// insert point: Backspace only moves before it (`:help ins-special-special`; ADR 1320).
    fn adopt_caret(&mut self, ctx: &Ctx, mid_run: bool) {
        let len = ctx.text.len();
        self.cursor = self.cursor.min(len);
        let t = Text::new(ctx.text);
        // The caret never rests inside a cluster or between `\r` and `\n`, whatever put it
        // there (an edit, a mouse click, an engine slip): it goes to the cluster's start
        // (hardening R, ADR 1190). Two byte reads for ASCII text.
        let at = ctx.cursor.min(len);
        let own = self.expected == Some(ctx.cursor) && ctx.text.is_char_boundary(at);
        let in_crlf =
            at > 0 && at < len && ctx.text.byte(at - 1) == b'\r' && ctx.text.byte(at) == b'\n';
        let own_typing = own
            && (mid_run && matches!(self.mode, Mode::Insert | Mode::Replace)
                || self.mode == Mode::Replace && !in_crlf);
        let snapped = if matches!(self.mode, Mode::Cmdline(_)) || own_typing {
            at
        } else {
            t.snap(at)
        };
        if self.expected == Some(ctx.cursor) && snapped == at {
            if let Mode::Visual(_) = self.mode {
                let (a, h) = (self.visual.anchor.min(len), self.visual.head.min(len));
                if !t.is_boundary(a) || !t.is_boundary(h) {
                    self.visual.anchor = t.snap(a);
                    self.visual.head = t.snap(h);
                    self.show_visual(ctx);
                }
            }
            return;
        }
        match self.mode {
            Mode::Normal => {
                let c = Self::clamp_normal(&t, snapped);
                self.cursor = c;
                self.curswant = None;
                self.expected = Some(c);
                if c != ctx.cursor {
                    self.emit(Effect::Cursor(c));
                }
            }
            Mode::Visual(_) if self.expected == Some(ctx.cursor) => {
                // Our own selection's caret, inside a cluster: the selection's ends move to
                // the clusters' starts.
                self.visual.anchor = t.snap(self.visual.anchor.min(len));
                self.visual.head = t.snap(self.visual.head.min(len));
                self.show_visual(ctx);
            }
            Mode::Visual(_) => {
                // Something else moved the caret: back to normal mode there.
                let c = Self::clamp_normal(&t, snapped);
                self.mode = Mode::Normal;
                self.cursor = c;
                self.expected = Some(c);
                self.emit(Effect::Cursor(c));
            }
            Mode::Insert | Mode::Replace | Mode::Cmdline(_) => {
                if self.mode == Mode::Replace
                    && self.expected != Some(ctx.cursor)
                    && let Some(s) = &mut self.insert
                {
                    s.replaced.clear();
                    s.joined.clear();
                }
                self.cursor = snapped;
                self.expected = Some(snapped);
                if snapped != at {
                    self.emit(Effect::Cursor(snapped));
                }
            }
        }
    }

    /// The user selected text with the mouse in normal mode: visual mode over it.
    pub fn mouse_select(&mut self, ctx: &Ctx, range: Range<usize>, reversed: bool) {
        if !matches!(self.mode, Mode::Normal | Mode::Visual(_)) || range.is_empty() {
            return;
        }
        let t = Text::new(ctx.text);
        let last = t.prev(range.end).max(range.start);
        let (anchor, head) = if reversed {
            (last, range.start)
        } else {
            (range.start, last)
        };
        self.visual = Visual {
            anchor,
            head,
            kind: VisualKind::Char,
            to_eol: false,
        };
        self.mode = Mode::Visual(VisualKind::Char);
        self.cursor = head;
        self.expected = Some(ctx.cursor);
    }

    /// The tab changed or lost focus mid-command: back to normal mode, nothing pending. When
    /// the `<C-o>` command just run switched the tab (`<C-o>:e`, `<C-o>gd`), the insert goes
    /// on there, at its caret, and `'^` stays where it stopped here (`:help i_CTRL-O`;
    /// hardening AL, ADR 1395).
    pub fn reset(&mut self) {
        let left = std::mem::take(&mut self.ctrl_o_left)
            && matches!(self.mode, Mode::Insert | Mode::Replace);
        self.ctrl_o_awaits = None;
        self.resume_after_switch = match &self.insert {
            Some(s) if left => {
                if let Some(b) = self.last_buffer {
                    self.marks.insert((b, '^'), self.cursor);
                }
                Some(s.replace)
            }
            _ => None,
        };
        self.queue.clear();
        self.ctrl_o_frames.clear();
        self.ctrl_o_base = 0;
        self.held.clear();
        self.reset_pending();
        self.insert = None;
        self.change = None;
        self.mode = Mode::Normal;
        self.expected = None;
        self.return_to_insert = false;
        self.cmdline = Cmdline::default();
        self.failed = false;
        self.macro_group = None;
        self.macro_records.clear();
        self.replaying_dot = false;
        self.dot_insert = None;
    }

    /// The mapping timeout passed: what is held runs as the keys it is (or as the mapping
    /// it completes).
    pub fn timeout(&mut self) {
        if self.held.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.held);
        let map_mode = self.map_mode();
        let keys: Vec<Key> = held.iter().map(|i| i.key).collect();
        if let Some(mode) = map_mode
            && let Lookup::Exact(m, _) = self.mappings.lookup(mode, &keys)
        {
            let rhs = m.rhs.clone();
            self.apply_rhs(rhs, held[0]);
            return;
        }
        for (i, mut inp) in held.into_iter().enumerate() {
            if i == 0 {
                inp.remap = false;
            }
            self.queue.insert(i, inp);
        }
    }

    /// Which mapping table applies now (`None`: none, mid-command).
    fn map_mode(&self) -> Option<MapMode> {
        match self.mode {
            Mode::Insert | Mode::Replace => {
                let s = self.insert.as_ref();
                (!s.is_some_and(|s| s.ctrl_r)).then_some(MapMode::Insert)
            }
            Mode::Cmdline(_) => (!self.cmdline.ctrl_r).then_some(MapMode::Cmdline),
            Mode::Normal | Mode::Visual(_) => {
                if self.pend.arg.is_some() || self.pend.prefix.is_some() {
                    None
                } else if self.pend.op.is_some() {
                    Some(MapMode::OpPending)
                } else if matches!(self.mode, Mode::Visual(_)) {
                    Some(MapMode::Visual)
                } else {
                    Some(MapMode::Normal)
                }
            }
        }
    }

    fn apply_rhs(&mut self, rhs: Rhs, first: Input) {
        self.map_depth += 1;
        if self.map_depth > MAX_MAP_DEPTH {
            self.map_depth = 0;
            self.queue.clear();
            self.ctrl_o_frames.clear();
            self.ctrl_o_base = 0;
            self.error("E223: recursive mapping");
            return;
        }
        match rhs {
            Rhs::Action(a) => {
                self.reset_pending();
                self.emit(Effect::Action(a));
                // An action is one command: after `<C-o>` the insert goes on (`<C-o>gd`;
                // hardening AL, ADR 1395).
                self.ctrl_o_done();
            }
            Rhs::Keys { keys, noremap } => {
                for (i, k) in keys.into_iter().enumerate() {
                    self.queue.insert(
                        i,
                        Input {
                            key: k,
                            remap: !noremap,
                            replay: first.replay,
                            mapped: true,
                            recorded: false,
                        },
                    );
                }
            }
        }
    }

    /// Processes the next queued key. `None` when nothing is queued.
    pub fn step(&mut self, ctx: &Ctx) -> Option<Vec<Effect>> {
        // After `<C-o>`'s command the starting text is taken once the insert has started
        // again at the caret ([`Vim::adopt`]; ADR 1322).
        let restarting = self.insert.as_ref().is_some_and(|s| s.restart);
        if !restarting {
            self.snapshot(ctx.text);
        }
        self.word_extra = Self::extra(ctx);
        let Some(inp) = self.queue.pop_front() else {
            if restarting {
                // The run is over and `<C-o>`'s command has landed: the insert starts again
                // now, so text an input method commits next (it goes straight to the editor
                // in insert mode) is typed into it, not taken as the text it began with. The
                // app syncs the engine at a run's end only when the caret is inside a
                // cluster (hardening AH, ADR 1352).
                self.adopt(ctx, false);
                return Some(std::mem::take(&mut self.out));
            }
            return None;
        };
        if self.queue.is_empty() && !inp.mapped {
            self.map_depth = 0;
        }
        self.adopt(ctx, true);
        // Macro recording takes the keys as typed, once.
        let mut inp = inp;
        if !inp.replay
            && !inp.mapped
            && !inp.recorded
            && let Some((_, keys)) = &mut self.recording
        {
            keys.push(inp.key);
            inp.recorded = true;
        }
        let digit_count = matches!(self.mode, Mode::Normal | Mode::Visual(_))
            && inp.key.char().is_some_and(|c| {
                c.is_ascii_digit()
                    && (c != '0' || self.pend.count1.is_some() || self.pend.count2.is_some())
            })
            && self.pend.at_start()
            && self.held.is_empty();
        if inp.remap
            && !digit_count
            && let Some(mode) = self.map_mode()
        {
            let quick =
                matches!(mode, MapMode::Insert | MapMode::Cmdline) && !self.mappings.any(mode);
            if !quick {
                let mut keys: Vec<Key> = self.held.iter().map(|i| i.key).collect();
                keys.push(inp.key);
                match self.mappings.lookup(mode, &keys) {
                    Lookup::None if self.held.is_empty() => {}
                    Lookup::None => {
                        // The held keys were not a mapping: the first runs as itself.
                        let mut held = std::mem::take(&mut self.held);
                        held.push(inp);
                        let mut first = held.remove(0);
                        first.remap = false;
                        for (i, h) in held.into_iter().enumerate() {
                            self.queue.insert(i, h);
                        }
                        self.queue.push_front(first);
                        return Some(std::mem::take(&mut self.out));
                    }
                    Lookup::Prefix | Lookup::Exact(_, true) => {
                        self.held.push(inp);
                        return Some(std::mem::take(&mut self.out));
                    }
                    Lookup::Exact(m, false) => {
                        let rhs = m.rhs.clone();
                        let first = self.held.first().copied().unwrap_or(inp);
                        self.held.clear();
                        self.apply_rhs(rhs, first);
                        return Some(std::mem::take(&mut self.out));
                    }
                }
            }
        }
        self.replaying = inp.replay;
        let mode = self.mode;
        let visual_start =
            matches!(mode, Mode::Visual(_)).then(|| self.visual.anchor.min(self.visual.head));
        self.key(inp.key, ctx);
        self.after_refusal(ctx, mode, visual_start);
        self.replaying = false;
        if self.failed {
            self.flush_replay();
        }
        self.macro_group_check();
        Some(std::mem::take(&mut self.out))
    }

    /// Whether the held keys need the timeout: after `timeoutlen` they run as the keys
    /// they are (`:help 'timeout'`), so with `vmap jk <Esc>` a lone `j` still moves and with
    /// `nmap xx dd` a lone `x` deletes (VIM-06, ADR 1134). Two kinds of prefix wait for the
    /// next key instead: the leader (LazyVim's which-key waits, ADR 0678), and the engine's
    /// own prefixes (`g`, `z`, `[`, `]`, `Z`), which Vim also reads without a timeout once
    /// the mapping's has passed, so a slow `gd` or `]d` still works.
    pub fn needs_timeout(&self) -> bool {
        let Some(first) = self.held.first() else {
            return false;
        };
        match self.map_mode() {
            Some(MapMode::Insert | MapMode::Cmdline) => true,
            Some(_) => {
                let k = first.key;
                k != self.leader && !k.char().is_some_and(|c| ENGINE_PREFIXES.contains(c))
            }
            None => false,
        }
    }

    /// One key in the current mode.
    pub(super) fn key(&mut self, k: Key, ctx: &Ctx) {
        if k == super::insert::INTERRUPT {
            // What the run left in progress ends as Esc ends it: an insert, a pending
            // command, the command line, visual mode.
            if !matches!(self.mode, Mode::Normal) || !self.pend.typed.is_empty() {
                self.key(Key::ESC, ctx);
            }
            self.reset_pending();
            self.return_to_insert = false;
            let why = self.interrupted.take().unwrap_or_default();
            self.error(why);
            return;
        }
        if k == super::insert::DOT_END {
            self.replaying_dot = false;
            self.dot_insert = None;
            return;
        }
        if k == super::insert::CTRL_O_END {
            // The keys `<C-o>.` or `<C-o>@a` queued have run (ADR 1357).
            let frame = self.ctrl_o_frames.pop();
            self.ctrl_o_base = self.ctrl_o_base.min(self.ctrl_o_frames.len());
            self.ctrl_o_ended(frame, ctx);
            return;
        }
        if k == super::insert::MACRO_RECORD && !matches!(self.mode, Mode::Insert | Mode::Replace) {
            // The command that should have started the insert did not: its record goes.
            self.macro_records.pop_front();
            return;
        }
        match self.mode {
            Mode::Insert | Mode::Replace => self.insert_key(k, ctx),
            Mode::Cmdline(_) => {
                self.cmdline_key(k, ctx);
                // `<C-o>:` and `<C-o>/`: the command line ran or was left (hardening AH,
                // ADR 1351).
                self.ctrl_o_done();
            }
            Mode::Normal | Mode::Visual(_) => {
                self.normal_key(k, ctx);
                self.ctrl_o_done();
            }
        }
    }

    /// `<C-o>`: the one command is done, back to insert or Replace mode. A command that
    /// started an insert of its own (`o`, `A`, `cw`, `R`) ends it with its Esc, as Vim's
    /// does not nest (`:help i_CTRL-O`; hardening AH, ADR 1353). The keys a `.` or a macro
    /// queued are the command's: the insert starts again after them (ADR 1357).
    fn ctrl_o_done(&mut self) {
        if !self.return_to_insert {
            return;
        }
        if matches!(self.mode, Mode::Insert | Mode::Replace) {
            self.return_to_insert = false;
            return;
        }
        // None of this `<C-o>`'s markers is still queued: a count, not a look through the
        // queue after every key (hardening AL, ADR 1393).
        if self.mode == Mode::Normal
            && self.pend.typed.is_empty()
            && self.insert.is_some()
            && self.ctrl_o_frames.len() <= self.ctrl_o_base
        {
            self.return_to_insert = false;
            // A command or action for the IDE may open another tab, where the insert goes
            // on (ADR 1395). One that opens it later (a file still loading, Go to
            // Definition's answer) is waited for (ADR 1422).
            self.ctrl_o_left = self
                .out
                .iter()
                .any(|e| matches!(e, Effect::Ex(_) | Effect::Action(_)));
            self.ctrl_o_awaits = self.out.iter().find_map(|e| match e {
                Effect::Action(a) if a == DEFINITION => Some(CtrlOAwait::Definition),
                Effect::Ex(ExEffect::Open(_) | ExEffect::Split { path: Some(_), .. }) => {
                    Some(CtrlOAwait::Open)
                }
                _ => None,
            });
            self.resume_insert();
        }
    }

    /// The keys a `<C-o>` command queued have run. A macro whose keys started and ended an
    /// insert of their own still comes back to the insert `<C-o>` left, at the caret, as
    /// Vim's does (`iQ<C-o>@a` with `@a` = `ix<Esc>`); a `.` does not (ADR 1357). A
    /// `<C-o>` inside the macro was its own (hardening AL, ADR 1393).
    fn ctrl_o_ended(&mut self, frame: Option<CtrlOFrame>, ctx: &Ctx) {
        if self.return_to_insert {
            self.ctrl_o_done();
            return;
        }
        let Some(frame) = frame else {
            return;
        };
        if frame.macro_run
            && self.mode == Mode::Normal
            && self.pend.typed.is_empty()
            && self.insert.is_none()
            && !self.replaying_dot
        {
            let at = self.cursor.min(ctx.text.len());
            self.start_insert_with(ctx, at, 1);
            if let Some(s) = &mut self.insert {
                s.replace = frame.replace;
            }
            self.ctrl_o_end = CtrlOEnd::default();
            self.resume_insert();
        }
    }

    // ----- normal and visual mode -----

    fn normal_key(&mut self, k: Key, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        if k.is_escape() && self.pend.arg != Some(Arg::Replace) {
            let was_pending = !self.pend.typed.is_empty();
            self.reset_pending();
            if let Mode::Visual(_) = self.mode {
                self.leave_visual(ctx);
            } else if !was_pending {
                // Esc in normal mode: close the IDE's popups, and let the IDE have it too.
                self.emit(Effect::DismissOverlays);
                self.emit(Effect::Native(k));
            }
            self.finish_command();
            return;
        }
        self.pend.typed.push(k);
        if let Some(arg) = self.pend.arg.take() {
            self.arg_key(arg, k, ctx);
            return;
        }
        if let Some(c) = k.char()
            && c.is_ascii_digit()
            && self.pend.prefix.is_none()
            && (c != '0' || self.pend.count1.is_some() || self.pend.count2.is_some())
        {
            let d = (c as u8 - b'0') as usize;
            let slot = if self.pend.op.is_some() {
                &mut self.pend.count2
            } else {
                &mut self.pend.count1
            };
            *slot = Some(
                slot.unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(d)
                    .min(99_999),
            );
            return;
        }
        self.pend.dot.push(k);
        if let Some(pre) = self.pend.prefix.take() {
            self.prefixed(pre, k, ctx);
            return;
        }
        self.command(k, ctx, &t);
    }

    /// The command is complete: reset what was typed, record `.`, end the change.
    pub(super) fn finish_command(&mut self) {
        let dot_keys = std::mem::take(&mut self.pend.dot);
        let count = self.pend.count();
        self.reset_pending();
        if self.mode == Mode::Insert || self.mode == Mode::Replace {
            // The change ends with Esc; `.` is recorded then.
            self.pending_dot = Some((dot_keys, count));
            return;
        }
        if let Some(ch) = &self.change
            && ch.steps > 0
            && !dot_keys.is_empty()
            && !self.replaying_dot
        {
            self.dot = Some(Dot {
                keys: dot_keys,
                count,
                insert: None,
                visual: self.dot_visual.take(),
            });
        }
        self.dot_visual = None;
        self.end_change();
    }

    /// A key after a prefix (`g`, `z`, `[`, `]`, `Z`, `<C-w>`).
    fn prefixed(&mut self, pre: char, k: Key, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let c = k.char();
        let mot = match (pre, c) {
            ('g', Some('g')) => Some(Mot::FirstLine),
            ('g', Some('e')) => Some(Mot::WordGe(false)),
            ('g', Some('E')) => Some(Mot::WordGe(true)),
            ('g', Some('_')) => Some(Mot::LastNonBlank),
            ('g', Some('j')) => Some(Mot::Down),
            ('g', Some('k')) => Some(Mot::Up),
            ('g', Some('0')) => Some(Mot::LineStart),
            ('g', Some('^')) => Some(Mot::FirstNonBlank),
            ('g', Some('$')) => Some(Mot::LineEnd),
            ('g', Some('*')) => Some(Mot::Star {
                back: false,
                whole: false,
            }),
            ('g', Some('#')) => Some(Mot::Star {
                back: true,
                whole: false,
            }),
            ('g', Some('m')) => Some(Mot::ScreenMid),
            _ => None,
        };
        if let Some(m) = mot {
            self.motion(m, ctx);
            return;
        }
        match (pre, c) {
            ('g', Some('u')) => self.operator(Op::Lower, &[Key::ch('g'), k], ctx),
            ('g', Some('U')) => self.operator(Op::Upper, &[Key::ch('g'), k], ctx),
            ('g', Some('~')) => self.operator(Op::ToggleCase, &[Key::ch('g'), k], ctx),
            ('g', Some('c')) => self.operator(Op::Comment, &[Key::ch('g'), k], ctx),
            ('g', Some('v')) => self.reselect(ctx),
            ('g', Some('J')) => self.join(ctx, false),
            ('g', Some('i')) => {
                let at = self
                    .marks
                    .get(&(ctx.buffer, '^'))
                    .copied()
                    .unwrap_or(self.cursor);
                self.cursor = at.min(t.len());
                self.start_insert(ctx, self.cursor);
            }
            ('g', Some('I')) => {
                let l = t.line_of(self.cursor);
                self.start_insert(ctx, t.line_start(l));
            }
            ('g', Some('p')) => self.put(ctx, true, true),
            ('g', Some('P')) => self.put(ctx, false, true),
            ('z', Some('z')) => self.scroll_and_finish(Scroll::CursorCenter),
            ('z', Some('t')) => self.scroll_and_finish(Scroll::CursorTop),
            ('z', Some('b')) => self.scroll_and_finish(Scroll::CursorBottom),
            ('z', Some('\n')) | ('z', None) if k == Key::ENTER => {
                self.scroll_and_finish(Scroll::CursorTop)
            }
            ('Z', Some('Z')) => {
                self.emit(Effect::Ex(ExEffect::SaveClose { if_changed: true }));
                self.finish_command();
            }
            ('Z', Some('Q')) => {
                self.emit(Effect::Ex(ExEffect::Close { force: true }));
                self.finish_command();
            }
            ('w', _) => {
                // <C-w> window commands go to the IDE, which owns the editor groups.
                match c {
                    Some('s' | 'S' | 'n') => self.emit(Effect::Ex(ExEffect::Split {
                        vertical: false,
                        path: None,
                    })),
                    Some('v') => self.emit(Effect::Ex(ExEffect::Split {
                        vertical: true,
                        path: None,
                    })),
                    Some(
                        c @ ('h' | 'j' | 'k' | 'l' | 'w' | 'W' | 'p' | 't' | 'b' | 'q' | 'c' | 'o'
                        | '='),
                    ) => self.emit(Effect::Ex(ExEffect::Window(c))),
                    _ => {}
                }
                self.finish_command();
            }
            _ => {
                // An unknown pair (`[x`): nothing; a mapping did not take it either.
                self.reset_pending();
            }
        }
    }

    fn scroll_and_finish(&mut self, s: Scroll) {
        self.emit(Effect::Scroll(s));
        self.finish_command();
    }

    /// A key that completes an argument (`fx`, `ra`, `ma`, `'a`, `qa`, `@a`, `iw`).
    fn arg_key(&mut self, arg: Arg, k: Key, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let c = match k.code {
            Code::Char(c) if !k.ctrl && !k.alt && !k.cmd => Some(c),
            Code::Enter => Some('\n'),
            Code::Tab => Some('\t'),
            _ => None,
        };
        let Some(c) = c else {
            self.reset_pending();
            return;
        };
        self.pend.dot.push(k);
        match arg {
            Arg::Find { back, till } => {
                self.last_find = Some((c, back, till));
                self.motion(Mot::Find { c, back, till }, ctx);
            }
            Arg::Replace => self.replace_chars(ctx, c),
            Arg::SetMark => {
                if c.is_ascii_alphabetic() || matches!(c, '\'' | '`' | '[' | ']' | '<' | '>') {
                    let key = if c == '`' { '\'' } else { c };
                    self.marks.insert((ctx.buffer, key), self.cursor);
                }
                self.reset_pending();
            }
            Arg::Mark { exact } => self.motion(Mot::Mark { c, exact }, ctx),
            Arg::Record => {
                if c.is_ascii_alphanumeric() || c == '"' {
                    self.recording = Some((c, Vec::new()));
                    self.rec_plan.clear();
                    self.rec_session = None;
                }
                self.reset_pending();
            }
            Arg::Play => {
                let reg = if c == '@' { self.last_macro } else { Some(c) };
                let count = self.pend.count().unwrap_or(1);
                self.reset_pending();
                self.play_macro(reg, count, ctx);
            }
            Arg::Object { around } => {
                let Some(kind) = textobj::Kind::from_key(c) else {
                    self.reset_pending();
                    return;
                };
                self.text_object(kind, around, ctx, &t);
            }
            Arg::Register => {
                if Registers::valid(c) {
                    self.pend.reg = Some(c);
                }
            }
        }
    }

    fn play_macro(&mut self, reg: Option<char>, count: usize, ctx: &Ctx) {
        let Some(r) = reg else {
            self.error("E748: No previously used register");
            return;
        };
        // The run's changes are one undo step (`:help undo-blocks`; VIM-01, ADR 1130). A
        // run inside a run (`@a` in a macro, a recursive macro) joins the outer one; a run
        // from insert mode's `<C-o>` stays part of the insert's change.
        if self.macro_group.is_none() && self.change.is_none() {
            self.macro_group = Some(MacroGroup {
                before: ctx.text.clone(),
                steps: 0,
            });
            self.emit(Effect::Begin(Scope::Macro));
        }
        let text = match r {
            ':' => {
                let cmd = self.registers.last_cmd.clone();
                let mut keys = vec![Key::ch(':')];
                keys.extend(cmd.chars().map(Key::ch));
                keys.push(Key::ENTER);
                self.last_macro = Some(r);
                // At the front, as a register's keys: in a macro the command runs where `@:`
                // stands, not after the keys behind it (hardening AO, ADR 1423).
                self.queue_ctrl_o_end(0, true);
                for (i, k) in std::iter::repeat_n(keys, count).flatten().enumerate() {
                    self.queue.insert(
                        i,
                        Input {
                            key: k,
                            remap: false,
                            replay: true,
                            mapped: true,
                            recorded: false,
                        },
                    );
                }
                return;
            }
            _ => self
                .registers
                .get(Some(r), false, ctx.clipboard)
                .map(|g| g.text)
                .unwrap_or_default(),
        };
        self.last_macro = Some(r);
        let keys = super::keys::parse(&text, self.leader).unwrap_or_default();
        // Inserts typed while recording put in what the editor made of them (auto-pairs,
        // indentation, an accepted completion); the replay puts in the same (ADR 1131).
        // Only while the register still holds exactly what was recorded.
        let (once, records) = match self.macro_plans.get(&r) {
            Some((recorded, plan)) if *recorded == keys => planned_keys(&keys, plan),
            _ => (keys, Vec::new()),
        };
        let mut all = Vec::with_capacity(once.len() * count);
        for _ in 0..count {
            all.extend(once.iter().copied());
        }
        self.queue_ctrl_o_end(0, true);
        for (i, k) in all.into_iter().enumerate() {
            self.queue.insert(
                i,
                Input {
                    key: k,
                    remap: true,
                    replay: true,
                    mapped: true,
                    recorded: false,
                },
            );
        }
        // This run's records come before those of the run that called it.
        for rec in std::iter::repeat_n(records, count).flatten().rev() {
            self.macro_records.push_front(rec);
        }
    }

    /// A key at the start of a command (or after an operator).
    fn command(&mut self, k: Key, ctx: &Ctx, t: &Text) {
        let visual = matches!(self.mode, Mode::Visual(_));
        // Control keys first.
        if k.ctrl
            && !k.alt
            && !k.cmd
            && let Code::Char(c) = k.code
        {
            self.ctrl_command(c, ctx, t);
            return;
        }
        let mot = match k.code {
            Code::Left => Some(Mot::Left),
            Code::Right => Some(Mot::Right),
            Code::Up => Some(Mot::Up),
            Code::Down => Some(Mot::Down),
            Code::Home => Some(Mot::LineStart),
            Code::End => Some(Mot::LineEnd),
            Code::Backspace => Some(Mot::LeftWrap),
            Code::Tab if !k.ctrl && !k.shift => {
                // `<Tab>` is `<C-i>`: forward in the jump list.
                self.reset_pending();
                self.jump_forward(ctx);
                return;
            }
            Code::Enter => Some(Mot::NextLineStart),
            Code::PageDown | Code::PageUp => {
                let half = (ctx.view.bottom.saturating_sub(ctx.view.top)).max(1) as isize;
                let n = if k.code == Code::PageDown {
                    half
                } else {
                    -half
                };
                self.scroll_cursor(ctx, n, true);
                return;
            }
            Code::Char(c) if !k.ctrl && !k.alt && !k.cmd => match c {
                'h' => Some(Mot::Left),
                'l' => Some(Mot::Right),
                ' ' => Some(Mot::RightWrap),
                'j' => Some(Mot::Down),
                'k' => Some(Mot::Up),
                'w' => Some(Mot::WordF(false)),
                'W' => Some(Mot::WordF(true)),
                'b' => Some(Mot::WordB(false)),
                'B' => Some(Mot::WordB(true)),
                'e' => Some(Mot::WordE(false)),
                'E' => Some(Mot::WordE(true)),
                '0' => Some(Mot::LineStart),
                '^' => Some(Mot::FirstNonBlank),
                '$' => Some(Mot::LineEnd),
                '|' => Some(Mot::Column),
                'G' => Some(Mot::LastLine),
                '}' => Some(Mot::ParaF),
                '{' => Some(Mot::ParaB),
                '%' => Some(Mot::Match),
                ';' => Some(Mot::RepeatFind { reverse: false }),
                ',' => Some(Mot::RepeatFind { reverse: true }),
                'H' => Some(Mot::ScreenTop),
                'M' => Some(Mot::ScreenMid),
                'L' => Some(Mot::ScreenBottom),
                '+' => Some(Mot::NextLineStart),
                '-' => Some(Mot::PrevLineStart),
                '_' => Some(Mot::LineDown),
                'n' => Some(Mot::SearchNext { reverse: false }),
                'N' => Some(Mot::SearchNext { reverse: true }),
                '*' => Some(Mot::Star {
                    back: false,
                    whole: true,
                }),
                '#' => Some(Mot::Star {
                    back: true,
                    whole: true,
                }),
                _ => None,
            },
            _ => None,
        };
        if let Some(m) = mot {
            self.motion(m, ctx);
            return;
        }
        let Some(c) = k.char() else {
            // A key Vim does not use (F5, Cmd-S): the IDE's.
            self.reset_pending();
            self.emit(Effect::Native(k));
            return;
        };
        // Operator pending: the doubled operator, text objects, or a search.
        if let Some(op) = self.pend.op {
            let doubled = self.pend.op_keys.last() == Some(&k)
                || (self.pend.op_keys.len() == 2
                    && c == self.pend.op_keys[1].char().unwrap_or('\0'));
            if doubled {
                let n = self.pend.count().unwrap_or(1);
                let l = t.line_of(self.cursor);
                let last = (l + n - 1).min(t.last_line());
                self.apply_op(op, super::ops::Region::Lines(l, last), ctx);
                return;
            }
            match c {
                'i' | 'a' => {
                    self.pend.arg = Some(Arg::Object { around: c == 'a' });
                    return;
                }
                '/' | '?' => {
                    self.open_cmdline(
                        if c == '/' {
                            CmdKind::SearchForward
                        } else {
                            CmdKind::SearchBackward
                        },
                        ctx,
                    );
                    return;
                }
                _ => {}
            }
        }
        if visual && self.visual_command(c, ctx, t) {
            return;
        }
        match c {
            'd' => self.operator(Op::Delete, &[k], ctx),
            'c' => self.operator(Op::Change, &[k], ctx),
            'y' => self.operator(Op::Yank, &[k], ctx),
            '>' => self.operator(Op::Indent, &[k], ctx),
            '<' => self.operator(Op::Outdent, &[k], ctx),
            '=' => self.operator(Op::Reindent, &[k], ctx),
            'g' | 'z' | '[' | ']' | 'Z' => self.pend.prefix = Some(c),
            '"' => self.pend.arg = Some(Arg::Register),
            'f' => {
                self.pend.arg = Some(Arg::Find {
                    back: false,
                    till: false,
                })
            }
            'F' => {
                self.pend.arg = Some(Arg::Find {
                    back: true,
                    till: false,
                })
            }
            't' => {
                self.pend.arg = Some(Arg::Find {
                    back: false,
                    till: true,
                })
            }
            'T' => {
                self.pend.arg = Some(Arg::Find {
                    back: true,
                    till: true,
                })
            }
            'r' => self.pend.arg = Some(Arg::Replace),
            'm' => self.pend.arg = Some(Arg::SetMark),
            '\'' => self.pend.arg = Some(Arg::Mark { exact: false }),
            '`' => self.pend.arg = Some(Arg::Mark { exact: true }),
            '@' => self.pend.arg = Some(Arg::Play),
            'q' => {
                if let Some((r, mut keys)) = self.recording.take() {
                    keys.pop(); // this `q`
                    let text = super::keys::to_notation(&keys);
                    self.registers.set_named(r, text);
                    // What the recorded inserts put in, for the replay (ADR 1131). `qA`
                    // appends to `a`: the plan no longer matches, so `a` has none.
                    let plan = std::mem::take(&mut self.rec_plan);
                    self.rec_session = None;
                    let lower = r.to_ascii_lowercase();
                    if r.is_ascii_uppercase() {
                        self.macro_plans.remove(&lower);
                    } else if plan.is_empty() {
                        self.macro_plans.remove(&r);
                    } else {
                        self.macro_plans.insert(r, (keys, plan));
                    }
                    self.reset_pending();
                } else {
                    self.pend.arg = Some(Arg::Record);
                }
            }
            'Q' => {
                let reg = self.last_macro;
                let count = self.pend.count().unwrap_or(1);
                self.reset_pending();
                self.play_macro(reg, count, ctx);
            }
            'i' => self.start_insert(ctx, self.cursor),
            'a' => {
                let l = t.line_of(self.cursor);
                let at = if t.line_empty(l) {
                    self.cursor
                } else {
                    t.next(self.cursor).min(t.line_end(l))
                };
                self.start_insert(ctx, at);
            }
            'I' => {
                let l = t.line_of(self.cursor);
                self.start_insert(ctx, t.first_non_blank(l));
            }
            'A' => {
                let l = t.line_of(self.cursor);
                self.start_insert(ctx, t.line_end(l));
            }
            'o' | 'O' => self.open_line(ctx, c == 'o'),
            'R' => self.start_replace(ctx),
            'v' => self.enter_visual(VisualKind::Char, ctx),
            'V' => self.enter_visual(VisualKind::Line, ctx),
            'x' => self.alias(ctx, Op::Delete, Mot::Right),
            'X' => self.alias(ctx, Op::Delete, Mot::Left),
            'D' => self.alias(ctx, Op::Delete, Mot::LineEnd),
            'C' => self.alias(ctx, Op::Change, Mot::LineEnd),
            's' => self.alias(ctx, Op::Change, Mot::Right),
            'Y' => self.alias(ctx, Op::Yank, Mot::LineEnd),
            'S' => {
                let n = self.pend.count().unwrap_or(1);
                let l = t.line_of(self.cursor);
                let last = (l + n - 1).min(t.last_line());
                self.apply_op(Op::Change, super::ops::Region::Lines(l, last), ctx);
            }
            'p' => self.put(ctx, true, false),
            'P' => self.put(ctx, false, false),
            'J' => self.join(ctx, true),
            '~' => self.tilde(ctx),
            'u' => {
                let n = self.pend.count().unwrap_or(1);
                self.reset_pending();
                self.emit(Effect::Undo(n));
            }
            '.' => self.repeat(ctx),
            ':' => self.open_cmdline(CmdKind::Ex, ctx),
            '/' => self.open_cmdline(CmdKind::SearchForward, ctx),
            '?' => self.open_cmdline(CmdKind::SearchBackward, ctx),
            '&' => {
                self.reset_pending();
                let l = t.line_of(self.cursor);
                self.run_substitute(ctx, l, l, None, None, String::new());
                self.finish_command();
            }
            _ => {
                self.reset_pending();
            }
        }
    }

    /// `x`, `D`, `s`, `C`, `Y`: an operator and a motion in one key.
    fn alias(&mut self, ctx: &Ctx, op: Op, m: Mot) {
        if matches!(self.mode, Mode::Visual(_)) {
            return;
        }
        let t = Text::new(ctx.text);
        let l = t.line_of(self.cursor);
        if t.line_empty(l) && matches!(m, Mot::Right | Mot::Left) && op == Op::Delete {
            self.reset_pending();
            return;
        }
        self.pend.op = Some(op);
        self.motion(m, ctx);
    }

    fn ctrl_command(&mut self, c: char, ctx: &Ctx, t: &Text) {
        let count = self.pend.count();
        let half = (ctx.view.bottom.saturating_sub(ctx.view.top).div_ceil(2)).max(1) as isize;
        let page = (ctx.view.bottom.saturating_sub(ctx.view.top)).max(1) as isize;
        match c {
            'd' => self.scroll_cursor(ctx, count.map_or(half, |n| n as isize), true),
            'u' => self.scroll_cursor(ctx, -count.map_or(half, |n| n as isize), true),
            'f' => self.scroll_cursor(ctx, page * count.unwrap_or(1) as isize, true),
            'b' => self.scroll_cursor(ctx, -page * count.unwrap_or(1) as isize, true),
            'e' => {
                self.emit(Effect::Scroll(Scroll::Lines(count.unwrap_or(1) as isize)));
                self.finish_command();
            }
            'y' => {
                self.emit(Effect::Scroll(Scroll::Lines(
                    -(count.unwrap_or(1) as isize),
                )));
                self.finish_command();
            }
            'r' => {
                let n = count.unwrap_or(1);
                self.reset_pending();
                self.emit(Effect::Redo(n));
            }
            'v' | 'q' => self.enter_visual(VisualKind::Block, ctx),
            'o' => {
                self.reset_pending();
                self.jump_back(ctx);
            }
            'i' => {
                self.reset_pending();
                self.jump_forward(ctx);
            }
            'a' | 'x' => self.increment(ctx, if c == 'a' { 1 } else { -1 }),
            'n' | 'j' => self.motion(Mot::Down, ctx),
            'p' => self.motion(Mot::Up, ctx),
            'h' => self.motion(Mot::LeftWrap, ctx),
            'w' => self.pend.prefix = Some('w'),
            'g' => {
                let l = t.line_of(self.cursor) + 1;
                let n = t.line_count();
                self.message(format!("line {l} of {n}"));
                self.reset_pending();
            }
            _ => {
                self.reset_pending();
                self.emit(Effect::Native(Key::ctrl(c)));
            }
        }
    }

    /// `<C-d>`-style: move the cursor `n` lines and scroll the view as far.
    fn scroll_cursor(&mut self, ctx: &Ctx, n: isize, scroll: bool) {
        let t = Text::new(ctx.text);
        let l = t.line_of(self.cursor) as isize;
        let target = (l + n).clamp(0, t.last_line() as isize) as usize;
        if scroll {
            self.emit(Effect::Scroll(Scroll::Lines(n)));
        }
        let b = t.first_non_blank(target);
        if let Mode::Visual(_) = self.mode {
            self.visual.head = Self::clamp_normal(&t, b);
            self.show_visual(ctx);
        } else {
            let b = Self::clamp_normal(&t, b);
            self.set_cursor(b, t.len());
        }
        self.finish_command();
    }

    /// `<C-a>` / `<C-x>`: add to the number at or after the cursor on its line.
    fn increment(&mut self, ctx: &Ctx, sign: i64) {
        let t = Text::new(ctx.text);
        let n = self.pend.count().unwrap_or(1) as i64 * sign;
        let l = t.line_of(self.cursor);
        let (ls, le) = (t.line_start(l), t.line_end(l));
        let line = t.slice(ls..le);
        let col = self.cursor - ls;
        let bytes = line.as_bytes();
        // The number under or after the cursor.
        let mut s = col.min(bytes.len());
        while s > 0 && bytes[s - 1].is_ascii_digit() {
            s -= 1;
        }
        while s < bytes.len() && !bytes[s].is_ascii_digit() {
            s += 1;
        }
        if s >= bytes.len() {
            self.reset_pending();
            return;
        }
        let mut e = s;
        while e < bytes.len() && bytes[e].is_ascii_digit() {
            e += 1;
        }
        let neg = s > 0 && bytes[s - 1] == b'-';
        let start = if neg { s - 1 } else { s };
        let Ok(v) = line[start..e].parse::<i64>() else {
            self.reset_pending();
            return;
        };
        let new = (v.saturating_add(n)).to_string();
        let r = ls + start..ls + e;
        let end = ls + start + new.len();
        self.edit(ctx, r, new);
        self.cursor = end - 1;
        self.expected = Some(self.cursor);
        self.emit(Effect::Cursor(self.cursor));
        self.finish_command();
    }

    /// Sets an operator, or applies it at once in visual mode.
    pub(super) fn operator(&mut self, op: Op, keys: &[Key], ctx: &Ctx) {
        if let Mode::Visual(_) = self.mode {
            let region = self.visual_region(ctx);
            self.record_visual_extent(ctx);
            self.apply_op(op, region, ctx);
            return;
        }
        if let Some(cur) = self.pend.op {
            // `dc`: not a doubled operator; cancel.
            if cur != op || self.pend.op_keys.as_slice() != keys {
                self.reset_pending();
                return;
            }
        }
        self.pend.op = Some(op);
        self.pend.op_keys = keys.to_vec();
    }

    // ----- motions -----

    /// Resolves a motion and moves, extends the selection, or applies the pending operator.
    pub(super) fn motion(&mut self, m: Mot, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let count = self.pend.count();
        let op = self.pend.op;
        let from = if let Mode::Visual(_) = self.mode {
            self.visual.head
        } else {
            self.cursor
        };
        let Some(mut target) = self.target(&m, count, ctx, from, op.is_some()) else {
            // Vim beeps: a macro stops here (VIM-02).
            self.fail();
            self.reset_pending();
            return;
        };
        // A move that cannot move fails too (`j` on the last line, `l` on the last
        // character, `w` at the end), as Vim beeps for it.
        if op.is_none()
            && target.pos == from
            && matches!(
                m,
                Mot::Left
                    | Mot::Right
                    | Mot::Up
                    | Mot::Down
                    | Mot::LeftWrap
                    | Mot::RightWrap
                    | Mot::WordF(_)
                    | Mot::WordB(_)
                    | Mot::WordE(_)
                    | Mot::WordGe(_)
            )
        {
            self.fail();
        }
        if target.jump {
            self.push_jump(ctx.buffer, from);
        }
        if let Some(op) = op {
            // `cw` is `ce` on a word (`:help cw`).
            if op == Op::Change
                && let Mot::WordF(big) = m
                && !matches!(
                    t.class(from, Self::extra(ctx)),
                    super::text::Class::Blank | super::text::Class::Eol
                )
            {
                let mut e = from;
                for i in 0..count.unwrap_or(1) {
                    let at_end = {
                        let n = t.next(e);
                        n >= t.len()
                            || super::text::class_of(t.char_at(n).unwrap_or(' '), Self::extra(ctx))
                                != super::text::class_of(
                                    t.char_at(e).unwrap_or(' '),
                                    Self::extra(ctx),
                                )
                    };
                    if i == 0 && at_end {
                        continue;
                    }
                    e = motion::word_end(&t, e, big, Self::extra(ctx));
                }
                target = Target::incl(e);
            }
            let region = self.op_region(&t, from, target, &m);
            self.apply_op(op, region, ctx);
            return;
        }
        match self.mode {
            Mode::Visual(_) => {
                self.visual.head = if self.visual.kind == VisualKind::Block {
                    target.pos.min(t.len())
                } else {
                    Self::visual_clamp(&t, target.pos)
                };
                if matches!(m, Mot::LineEnd) {
                    self.visual.to_eol = true;
                } else if !matches!(m, Mot::Up | Mot::Down) {
                    self.visual.to_eol = false;
                }
                self.show_visual(ctx);
                self.reset_pending();
            }
            _ => {
                let b = Self::clamp_normal(&t, target.pos);
                if self.return_to_insert {
                    // `$`, and `j`/`k` past a shorter line's end: Vim's `<C-o>` lets the caret
                    // stay past the last character (ADR 1350).
                    let l = t.line_of(b);
                    let past = match (&m, self.curswant) {
                        (Mot::LineEnd, _) => true,
                        (Mot::Up | Mot::Down, Some(usize::MAX)) => true,
                        (Mot::Up | Mot::Down, Some(w)) => t.at_vcol(l, w) >= t.line_end(l),
                        _ => false,
                    };
                    self.ctrl_o_end.past = past && t.line_end(l) > t.line_start(l);
                }
                self.set_cursor(b, t.len());
                self.reset_pending();
            }
        }
    }

    /// A visual head may sit on the line break of an empty line only.
    fn visual_clamp(t: &Text, b: usize) -> usize {
        Self::clamp_normal(t, b)
    }

    fn line_col_target(&mut self, t: &Text, l: usize, from: usize) -> usize {
        // The screen column, so a line of wide characters or tabs lines up as drawn
        // (`:help 'curswant'`; VIM-11, ADR 1135).
        let want = match self.curswant {
            Some(w) => w,
            None => {
                let c = t.vcol(from);
                self.curswant = Some(c);
                c
            }
        };
        if want == usize::MAX {
            return t.last_char(l);
        }
        t.at_vcol(l, want).min(t.last_char(l).max(t.line_start(l)))
    }

    /// Where motion `m` lands from `from`.
    pub(super) fn target(
        &mut self,
        m: &Mot,
        count: Option<usize>,
        ctx: &Ctx,
        from: usize,
        for_op: bool,
    ) -> Option<Target> {
        let t = Text::new(ctx.text);
        let n = count.unwrap_or(1).max(1);
        let extra = Self::extra(ctx);
        let l = t.line_of(from);
        let vertical = matches!(m, Mot::Up | Mot::Down);
        if !vertical {
            self.curswant = None;
        }
        let tg = match m {
            Mot::Left => {
                let s = t.line_start(l);
                let mut b = from;
                for _ in 0..n {
                    if b <= s {
                        break;
                    }
                    b = t.prev(b);
                }
                if b == from && !for_op {
                    return Some(Target::excl(from));
                }
                Target::excl(b)
            }
            Mot::Right => {
                let end = if for_op || matches!(self.mode, Mode::Visual(_)) {
                    t.line_end(l)
                } else {
                    t.last_char(l)
                };
                let mut b = from;
                for _ in 0..n {
                    if b >= end {
                        break;
                    }
                    b = t.next(b);
                }
                if for_op {
                    b = b.min(t.line_end(l));
                }
                Target::excl(b)
            }
            Mot::LeftWrap => {
                let mut b = from;
                for _ in 0..n {
                    b = t.prev(b);
                    // Onto the line break of the line above: its last character instead.
                    if t.at_line_break(b) {
                        b = t.last_char(t.line_of(b));
                    }
                }
                Target::excl(b)
            }
            Mot::RightWrap => {
                let mut b = from;
                for _ in 0..n {
                    let nb = t.next(b);
                    b = if t.at_line_break(nb) && !t.line_empty(t.line_of(nb)) {
                        t.line_end_incl(t.line_of(nb))
                    } else {
                        nb
                    };
                    b = b.min(t.len());
                }
                Target::excl(b)
            }
            Mot::Up | Mot::Down => {
                let target_line = if matches!(m, Mot::Up) {
                    if l == 0 && !for_op {
                        return Some(Target::line(from));
                    }
                    l.checked_sub(n)?
                } else {
                    if l + n > t.last_line() {
                        if for_op && l < t.last_line() {
                            t.last_line()
                        } else if l == t.last_line() {
                            return if for_op {
                                None
                            } else {
                                Some(Target::line(from))
                            };
                        } else {
                            t.last_line()
                        }
                    } else {
                        l + n
                    }
                };
                let b = self.line_col_target(&t, target_line, from);
                Target::line(b)
            }
            Mot::WordF(big) => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::word_forward(&t, b, *big, extra);
                }
                if for_op {
                    // The last word at a line end ends the operated text there.
                    let tl = t.line_of(b);
                    if tl > l || b >= t.len() {
                        let mut e = b;
                        while e > from {
                            let p = t.prev(e);
                            match t.char_at(p) {
                                Some(' ' | '\t' | '\n') if p > from => e = p,
                                _ => break,
                            }
                        }
                        if t.line_of(e) > l || b >= t.len() {
                            // Stop at the end of the last line moved over.
                            let el = t.line_of(t.prev(b.max(from + 1)));
                            let le = t.line_end(el.max(l));
                            if b > le && le > from {
                                b = le;
                            }
                        }
                    }
                }
                Target::excl(b)
            }
            Mot::WordB(big) => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::word_back(&t, b, *big, extra);
                }
                Target::excl(b)
            }
            Mot::WordE(big) => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::word_end(&t, b, *big, extra);
                }
                Target::incl(b)
            }
            Mot::WordGe(big) => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::word_end_back(&t, b, *big, extra);
                }
                Target::incl(b)
            }
            Mot::LineStart => Target::excl(t.line_start(l)),
            Mot::FirstNonBlank => Target::excl(t.first_non_blank(l)),
            Mot::LineEnd => {
                let tl = (l + n - 1).min(t.last_line());
                self.curswant = Some(usize::MAX);
                if for_op {
                    // Inclusive of the last character: the range ends at the line end.
                    let e = t.line_end(tl);
                    if e == t.line_start(tl) {
                        return Some(Target::excl(e));
                    }
                    Target::incl(t.prev(e))
                } else {
                    Target::incl(t.last_char(tl))
                }
            }
            Mot::LastNonBlank => {
                let tl = (l + n - 1).min(t.last_line());
                let (s, e) = (t.line_start(tl), t.line_end(tl));
                let mut b = e;
                while b > s && matches!(t.char_at(t.prev(b)), Some(' ' | '\t')) {
                    b = t.prev(b);
                }
                Target::incl(if b > s { t.prev(b) } else { s })
            }
            Mot::Column => {
                Target::excl(t.at_col(l, n - 1).min(t.last_char(l).max(t.line_start(l))))
            }
            Mot::FirstLine => {
                let tl = count.map_or(0, |c| c.saturating_sub(1)).min(t.last_line());
                Target::line(t.first_non_blank(tl)).jump()
            }
            Mot::LastLine => {
                let tl = count
                    .map_or(t.last_line(), |c| c.saturating_sub(1))
                    .min(t.last_line());
                Target::line(t.first_non_blank(tl)).jump()
            }
            Mot::ParaF => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::paragraph_forward(&t, b);
                }
                Target::excl(b).jump()
            }
            Mot::ParaB => {
                let mut b = from;
                for _ in 0..n {
                    b = motion::paragraph_back(&t, b);
                }
                Target::excl(b).jump()
            }
            Mot::Match => {
                if let Some(c) = count {
                    // `50%`: that far into the file.
                    let tl = ((c.min(100) * t.line_count()).div_ceil(100)).saturating_sub(1);
                    return Some(Target::line(t.first_non_blank(tl.min(t.last_line()))).jump());
                }
                let (b, last) = self.match_pair(ctx, from)?;
                // An operator takes all of a closing `end`.
                Target::incl(if for_op && b > from { last } else { b }).jump()
            }
            Mot::Find { c, back, till } => {
                let b = motion::find_char(&t, from, *c, *back, *till, n, false)?;
                if *back {
                    Target::excl(b)
                } else {
                    Target::incl(b)
                }
            }
            Mot::RepeatFind { reverse } => {
                let (c, back, till) = self.last_find?;
                let back = back != *reverse;
                let b = motion::find_char(&t, from, c, back, till, n, true)?;
                if back {
                    Target::excl(b)
                } else {
                    Target::incl(b)
                }
            }
            Mot::ScreenTop => {
                let tl = (ctx.view.top + n - 1)
                    .min(ctx.view.bottom)
                    .min(t.last_line());
                Target::line(t.first_non_blank(tl)).jump()
            }
            Mot::ScreenMid => {
                let bottom = ctx.view.bottom.min(t.last_line());
                let tl = ctx.view.top + (bottom.saturating_sub(ctx.view.top)) / 2;
                Target::line(t.first_non_blank(tl)).jump()
            }
            Mot::ScreenBottom => {
                let bottom = ctx.view.bottom.min(t.last_line());
                let tl = bottom.saturating_sub(n - 1).max(ctx.view.top);
                Target::line(t.first_non_blank(tl)).jump()
            }
            Mot::NextLineStart => {
                let tl = l + n;
                if tl > t.last_line() {
                    return None;
                }
                Target::line(t.first_non_blank(tl))
            }
            Mot::PrevLineStart => Target::line(t.first_non_blank(l.checked_sub(n)?)),
            Mot::LineDown => Target::line(t.first_non_blank((l + n - 1).min(t.last_line()))),
            Mot::SearchNext { reverse } => {
                let (pat, back) = self.last_search.clone()?;
                let back = back != *reverse;
                let b = self.search_from(ctx, &pat, from, back, n)?;
                self.hl_on = true;
                self.emit_highlight(&pat);
                Target::excl(b).jump()
            }
            Mot::Star { back, whole } => {
                let (s, e) = self.word_under(&t, from, extra)?;
                let word = t.slice(s..e);
                let escaped = escape_vim(&word);
                let pat = if *whole && word.chars().all(|c| motion::is_word_char(c, extra)) {
                    format!("\\<{escaped}\\>")
                } else {
                    escaped
                };
                self.last_search = Some((pat.clone(), *back));
                self.registers.last_search = pat.clone();
                // From the keyword's start, so a keyword after the cursor is not found
                // again (`:help star`: the next occurrence).
                let b = self.search_from(ctx, &pat, s, *back, n)?;
                self.hl_on = true;
                self.emit_highlight(&pat);
                Target::excl(b).jump()
            }
            Mot::Mark { c, exact } => {
                let key = if *c == '`' { '\'' } else { *c };
                let b = match self.marks.get(&(ctx.buffer, key)) {
                    Some(b) => (*b).min(t.len()),
                    None if key == '\'' => 0,
                    None => {
                        self.error("E20: Mark not set");
                        return None;
                    }
                };
                if *exact {
                    Target::excl(b).jump()
                } else {
                    Target::line(t.first_non_blank(t.line_of(b))).jump()
                }
            }
            Mot::Search { pattern, back } => {
                let b = self.search_from(ctx, pattern, from, *back, n)?;
                Target::excl(b).jump()
            }
        };
        Some(tg)
    }

    /// `%`: the syntax tree's pair (`do`/`end` too), else a bracket on the line.
    fn match_pair(&self, ctx: &Ctx, from: usize) -> Option<(usize, usize)> {
        let t = Text::new(ctx.text);
        if let Some(s) = ctx.syntax {
            // The delimiter at or after the cursor on its line.
            let l = t.line_of(from);
            let e = t.line_end(l);
            let mut b = from;
            while b < e {
                if let Some((o, c)) = s.matching_pair(b) {
                    if o.contains(&b) {
                        return Some((c.start, t.prev(c.end)));
                    }
                    if c.contains(&b) {
                        return Some((o.start, o.start));
                    }
                }
                let ch = t.char_at(b)?;
                if "()[]{}".contains(ch) {
                    break;
                }
                b = t.next(b);
            }
        }
        motion::match_bracket(&t, from).map(|b| (b, b))
    }

    /// The keyword under or after the cursor on its line (for `*`).
    fn word_under(&self, t: &Text, from: usize, extra: &str) -> Option<(usize, usize)> {
        let l = t.line_of(from);
        let e = t.line_end(l);
        let mut b = from;
        while b < e && !t.char_at(b).is_some_and(|c| motion::is_word_char(c, extra)) {
            b = t.next(b);
        }
        if b >= e {
            // No keyword: the non-blank run under the cursor.
            let mut s = from;
            while s < e && matches!(t.char_at(s), Some(' ' | '\t')) {
                s = t.next(s);
            }
            if s >= e {
                return None;
            }
            let mut x = s;
            while x < e && !matches!(t.char_at(x), Some(' ' | '\t')) {
                x = t.next(x);
            }
            return Some((s, x));
        }
        let ls = t.line_start(l);
        let mut s = b;
        while s > ls
            && t.char_at(t.prev(s))
                .is_some_and(|c| motion::is_word_char(c, extra))
        {
            s = t.prev(s);
        }
        let mut x = b;
        while x < e && t.char_at(x).is_some_and(|c| motion::is_word_char(c, extra)) {
            x = t.next(x);
        }
        Some((s, x))
    }

    /// The `n`th match of `pat` from `from`; says when the search wrapped.
    pub(super) fn search_from(
        &mut self,
        ctx: &Ctx,
        pat: &str,
        from: usize,
        back: bool,
        n: usize,
    ) -> Option<usize> {
        let Some(p) = search::compile_in(pat, self.case_rules(), self.word_extra) else {
            self.error(format!("E486: Pattern not found: {pat}"));
            return None;
        };
        let hay = search::flat(ctx.text);
        let mut at = from;
        let mut wrapped = false;
        for _ in 0..n {
            match search::find(&hay, &p, at, back, self.options.wrapscan) {
                Some((r, w)) => {
                    wrapped |= w;
                    at = r.start;
                }
                None => {
                    self.error(format!("E486: Pattern not found: {pat}"));
                    return None;
                }
            }
        }
        if wrapped {
            self.message(if back {
                "search hit TOP, continuing at BOTTOM"
            } else {
                "search hit BOTTOM, continuing at TOP"
            });
        }
        Some(at)
    }

    pub(super) fn emit_highlight(&mut self, pat: &str) {
        if !self.options.hlsearch {
            return;
        }
        if let Some(p) = search::compile_in(pat, self.case_rules(), self.word_extra) {
            self.emit(Effect::Highlight(Some(Highlight {
                pattern: p,
                within: None,
            })));
        }
    }

    /// The highlight that should show when no search is being typed.
    pub(super) fn restore_highlight(&mut self) {
        match self.last_search.clone() {
            Some((p, _)) if self.hl_on => self.emit_highlight(&p),
            _ => self.emit(Effect::Highlight(None)),
        }
    }

    pub(super) fn push_jump(&mut self, buffer: u64, at: usize) {
        self.marks.insert((buffer, '\''), at);
        self.jumps.truncate(self.jump_ix);
        if self.jumps.last() != Some(&(buffer, at)) {
            self.jumps.push((buffer, at));
        }
        if self.jumps.len() > 100 {
            self.jumps.remove(0);
        }
        self.jump_ix = self.jumps.len();
    }

    /// `<C-o>`: back in this buffer's jumps, or the IDE's Navigate Back (across files).
    fn jump_back(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let mut i = self.jump_ix;
        while i > 0 {
            i -= 1;
            let (b, at) = self.jumps[i];
            if b == ctx.buffer && at != self.cursor {
                if self.jump_ix == self.jumps.len() {
                    self.jumps.push((ctx.buffer, self.cursor));
                }
                self.jump_ix = i;
                // On a character, whatever an edit not reported left there (ADR 1358).
                let c = Self::clamp_normal(&t, t.snap(at));
                self.set_cursor(c, t.len());
                return;
            }
        }
        self.emit(Effect::Action("NavigateBack".into()));
    }

    /// `<C-i>` (Tab): forward again.
    fn jump_forward(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        if self.jump_ix + 1 < self.jumps.len() {
            self.jump_ix += 1;
            let (b, at) = self.jumps[self.jump_ix];
            if b == ctx.buffer {
                let c = Self::clamp_normal(&t, t.snap(at));
                self.set_cursor(c, t.len());
            }
        }
    }

    /// A text object after an operator (`diw`) or in visual mode (`viw`).
    fn text_object(&mut self, kind: textobj::Kind, around: bool, ctx: &Ctx, t: &Text) {
        let count = self.pend.count().unwrap_or(1);
        let visual = matches!(self.mode, Mode::Visual(_));
        let at = if visual {
            self.visual.head
        } else {
            self.cursor
        };
        // `viwiw`: a word or paragraph object again extends the selection forward.
        let linear = matches!(kind, textobj::Kind::Word { .. } | textobj::Kind::Paragraph);
        let extend = visual && linear && self.visual.anchor < self.visual.head;
        let at = if extend { t.next(at).min(t.len()) } else { at };
        // In visual mode with a selection already, a block or pair grows outward.
        let mut n = count;
        let obj = loop {
            let Some(o) = textobj::select(t, at, kind, around, n, Self::extra(ctx), ctx.syntax)
            else {
                self.fail();
                self.reset_pending();
                return;
            };
            if visual && self.visual.anchor != self.visual.head {
                let (s, e) = self.visual_bounds(t);
                if o.range.start >= s && o.range.end <= e && n < 50 && !linear {
                    n += 1;
                    continue;
                }
            }
            break o;
        };
        if visual {
            if obj.range.is_empty() {
                self.reset_pending();
                return;
            }
            let last = t.prev(obj.range.end).max(obj.range.start);
            if obj.linewise {
                self.visual.kind = VisualKind::Line;
                self.mode = Mode::Visual(VisualKind::Line);
            } else if self.visual.kind == VisualKind::Line {
                self.visual.kind = VisualKind::Char;
                self.mode = Mode::Visual(VisualKind::Char);
            }
            if !extend {
                self.visual.anchor = obj.range.start;
            }
            self.visual.head = last;
            self.show_visual(ctx);
            self.reset_pending();
            return;
        }
        let Some(op) = self.pend.op else {
            self.reset_pending();
            return;
        };
        let region = if obj.linewise {
            let (l1, l2) = (
                t.line_of(obj.range.start),
                t.line_of(t.prev(obj.range.end).max(obj.range.start)),
            );
            super::ops::Region::Lines(l1, l2)
        } else {
            super::ops::Region::Chars(obj.range)
        };
        self.apply_op(op, region, ctx);
    }

    /// The region an operator covers from `from` to a motion's target (`:help exclusive`).
    fn op_region(&self, t: &Text, from: usize, target: Target, m: &Mot) -> super::ops::Region {
        use super::ops::Region;
        let (s, e) = if target.pos < from {
            (target.pos, from)
        } else {
            (from, target.pos)
        };
        match target.kind {
            MotionKind::Linewise => Region::Lines(t.line_of(s), t.line_of(e)),
            MotionKind::Inclusive => Region::Chars(s..t.next(e).min(t.len())),
            MotionKind::Exclusive => {
                let (sl, el) = (t.line_of(s), t.line_of(e));
                if el > sl
                    && e == t.line_start(el)
                    && !matches!(m, Mot::Mark { .. } | Mot::Search { .. })
                {
                    // Ends at the start of a line: up to the end of the line before, and
                    // whole lines when it started at or before the first non-blank.
                    if s <= t.first_non_blank(sl) {
                        return Region::Lines(sl, el - 1);
                    }
                    return Region::Chars(s..t.line_end(el - 1));
                }
                Region::Chars(s..e)
            }
        }
    }

    // ----- visual mode -----

    fn enter_visual(&mut self, kind: VisualKind, ctx: &Ctx) {
        if let Mode::Visual(k) = self.mode {
            if k == kind {
                self.leave_visual(ctx);
            } else {
                self.visual.kind = kind;
                self.mode = Mode::Visual(kind);
                self.show_visual(ctx);
            }
            self.reset_pending();
            return;
        }
        self.visual = Visual {
            anchor: self.cursor,
            head: self.cursor,
            kind,
            to_eol: false,
        };
        self.mode = Mode::Visual(kind);
        self.show_visual(ctx);
        self.reset_pending();
    }

    /// Esc in visual mode: back to normal mode at the head.
    pub(super) fn leave_visual(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        self.save_visual_marks(ctx);
        self.mode = Mode::Normal;
        let c = Self::clamp_normal(&t, self.visual.head.min(t.len()));
        self.set_cursor(c, t.len());
    }

    pub(super) fn save_visual_marks(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let (s, e) = self.visual_bounds(&t);
        self.marks.insert((ctx.buffer, '<'), s);
        self.marks.insert((ctx.buffer, '>'), t.prev(e).max(s));
        self.last_visual = Some((ctx.buffer, self.visual));
    }

    /// `gv`.
    fn reselect(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        match self.last_visual {
            Some((b, v)) if b == ctx.buffer => {
                self.visual = Visual {
                    anchor: v.anchor.min(t.len()),
                    head: v.head.min(t.len()),
                    ..v
                };
                self.mode = Mode::Visual(v.kind);
                self.show_visual(ctx);
            }
            _ => {}
        }
        self.reset_pending();
    }

    /// The selection as bytes (start, end exclusive), lines whole in line mode.
    pub(super) fn visual_bounds(&self, t: &Text) -> (usize, usize) {
        let (a, h) = (
            self.visual.anchor.min(t.len()),
            self.visual.head.min(t.len()),
        );
        let (s, e) = if a <= h { (a, h) } else { (h, a) };
        match self.visual.kind {
            VisualKind::Line => (t.line_start(t.line_of(s)), t.line_end_incl(t.line_of(e))),
            // `v$`: the line break too.
            VisualKind::Char if self.visual.to_eol && h >= a => (s, t.line_end_incl(t.line_of(e))),
            _ => (s, t.next(e).min(t.len()).max(s)),
        }
    }

    pub(super) fn show_visual(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        self.cursor = self.visual.head.min(t.len());
        let v = self.visual;
        // The caret the editor will report for this selection: the active (first)
        // selection's end, or its start when reversed.
        let sels = visual_selections(ctx.text, v.anchor, v.head, v.kind, v.to_eol);
        let caret = sels
            .first()
            .map_or(self.cursor, |(r, rev)| if *rev { r.start } else { r.end });
        self.expected = Some(caret);
        self.emit(Effect::Select {
            anchor: v.anchor,
            head: v.head,
            kind: v.kind,
            to_eol: v.to_eol,
        });
    }

    /// The operator region of the selection.
    pub(super) fn visual_region(&mut self, ctx: &Ctx) -> super::ops::Region {
        use super::ops::Region;
        let t = Text::new(ctx.text);
        self.save_visual_marks(ctx);
        let v = self.visual;
        let (a, h) = (v.anchor.min(t.len()), v.head.min(t.len()));
        match v.kind {
            VisualKind::Line => Region::Lines(t.line_of(a.min(h)), t.line_of(a.max(h))),
            VisualKind::Char => {
                let (s, e) = self.visual_bounds(&t);
                Region::Chars(s..e)
            }
            VisualKind::Block => {
                let (l1, l2) = (
                    t.line_of(a).min(t.line_of(h)),
                    t.line_of(a).max(t.line_of(h)),
                );
                let (c1, c2) = (t.col(a).min(t.col(h)), t.col(a).max(t.col(h)));
                Region::Block {
                    lines: (l1, l2),
                    cols: (c1, if v.to_eol { usize::MAX } else { c2 }),
                }
            }
        }
    }

    /// Remembers the selection's size for `.`.
    fn record_visual_extent(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let v = self.visual;
        let (a, h) = (v.anchor.min(t.len()), v.head.min(t.len()));
        let (s, e) = (a.min(h), a.max(h));
        let lines = t.line_of(e) - t.line_of(s) + 1;
        let cols = match v.kind {
            VisualKind::Char if lines == 1 => t.clusters(s..t.next(e)),
            VisualKind::Char => t.col(e) + 1,
            VisualKind::Line => 0,
            VisualKind::Block => t.col(a).max(t.col(h)) - t.col(a).min(t.col(h)) + 1,
        };
        self.dot_visual = Some(VisualExtent {
            kind: v.kind,
            lines,
            cols,
            to_eol: v.to_eol,
        });
    }

    /// Visual-mode-only keys; `true` when `c` was one.
    fn visual_command(&mut self, c: char, ctx: &Ctx, t: &Text) -> bool {
        use super::ops::Region;
        match c {
            'o' => {
                std::mem::swap(&mut self.visual.anchor, &mut self.visual.head);
                self.show_visual(ctx);
                self.reset_pending();
            }
            'O' if self.visual.kind == VisualKind::Block => {
                // The other corner on the same line.
                let (a, h) = (self.visual.anchor, self.visual.head);
                let (la, lh) = (t.line_of(a), t.line_of(h));
                let (ca, ch) = (t.col(a), t.col(h));
                self.visual.anchor = t.at_col(la, ch);
                self.visual.head = t.at_col(lh, ca);
                self.show_visual(ctx);
                self.reset_pending();
            }
            'O' => {
                std::mem::swap(&mut self.visual.anchor, &mut self.visual.head);
                self.show_visual(ctx);
                self.reset_pending();
            }
            'x' => self.operator(Op::Delete, &[Key::ch('d')], ctx),
            'X' | 'D' if self.visual.kind != VisualKind::Block || c == 'X' => {
                let r = self.visual_region(ctx);
                let lines = match r {
                    Region::Lines(a, b) | Region::Block { lines: (a, b), .. } => (a, b),
                    Region::Chars(r) => (t.line_of(r.start), t.line_of(t.prev(r.end).max(r.start))),
                };
                self.record_visual_extent(ctx);
                self.apply_op(Op::Delete, Region::Lines(lines.0, lines.1), ctx);
            }
            'D' => {
                self.visual.to_eol = true;
                self.operator(Op::Delete, &[Key::ch('d')], ctx);
            }
            'Y' => {
                let r = self.visual_region(ctx);
                let lines = match r {
                    Region::Lines(a, b) | Region::Block { lines: (a, b), .. } => (a, b),
                    Region::Chars(r) => (t.line_of(r.start), t.line_of(t.prev(r.end).max(r.start))),
                };
                self.apply_op(Op::Yank, Region::Lines(lines.0, lines.1), ctx);
            }
            'C' | 'S' | 'R' => {
                if self.visual.kind == VisualKind::Block && c == 'C' {
                    self.visual.to_eol = true;
                    self.operator(Op::Change, &[Key::ch('c')], ctx);
                } else {
                    let r = self.visual_region(ctx);
                    let lines = match r {
                        Region::Lines(a, b) | Region::Block { lines: (a, b), .. } => (a, b),
                        Region::Chars(r) => {
                            (t.line_of(r.start), t.line_of(t.prev(r.end).max(r.start)))
                        }
                    };
                    self.record_visual_extent(ctx);
                    self.apply_op(Op::Change, Region::Lines(lines.0, lines.1), ctx);
                }
            }
            's' => self.operator(Op::Change, &[Key::ch('c')], ctx),
            'u' => self.operator(Op::Lower, &[Key::ch('g'), Key::ch('u')], ctx),
            'U' => self.operator(Op::Upper, &[Key::ch('g'), Key::ch('U')], ctx),
            '~' => self.operator(Op::ToggleCase, &[Key::ch('g'), Key::ch('~')], ctx),
            'J' => {
                let r = self.visual_region(ctx);
                let (a, b) = match r {
                    Region::Lines(a, b) | Region::Block { lines: (a, b), .. } => (a, b),
                    Region::Chars(r) => (t.line_of(r.start), t.line_of(t.prev(r.end).max(r.start))),
                };
                self.mode = Mode::Normal;
                self.cursor = t.line_start(a);
                self.pend.count1 = Some((b - a + 1).max(2));
                self.pend.count2 = None;
                self.join(ctx, true);
            }
            'r' => self.pend.arg = Some(Arg::Replace),
            'p' | 'P' => self.put(ctx, c == 'p', false),
            'I' | 'A' if self.visual.kind == VisualKind::Block => {
                self.record_visual_extent(ctx);
                let r = self.visual_region(ctx);
                if let Region::Block { lines, cols } = r {
                    self.mode = Mode::Normal;
                    self.block_insert(ctx, lines, cols, c == 'A');
                }
            }
            'I' => {
                let (s, _) = self.visual_bounds(t);
                self.save_visual_marks(ctx);
                self.mode = Mode::Normal;
                self.start_insert(ctx, s);
            }
            'A' => {
                let (_, e) = self.visual_bounds(t);
                self.save_visual_marks(ctx);
                self.mode = Mode::Normal;
                self.start_insert(ctx, e);
            }
            ':' => {
                self.save_visual_marks(ctx);
                self.mode = Mode::Normal;
                self.open_cmdline(CmdKind::Ex, ctx);
                self.cmdline.text = "'<,'>".to_owned();
                self.cmdline.from_visual = true;
            }
            'y' | 'd' | 'c' | '>' | '<' | '=' | 'g' | 'v' | 'V' | 'i' | 'a' | '"' | 'f' | 'F'
            | 't' | 'T' | 'm' | '`' | '\'' => {
                return match c {
                    'i' | 'a' => {
                        self.pend.arg = Some(Arg::Object { around: c == 'a' });
                        true
                    }
                    _ => false,
                };
            }
            _ => return false,
        }
        true
    }
}

/// Escapes text for a Vim pattern.
/// A recorded macro's keys with each planned insert's typed keys replaced by one
/// [`super::insert::MACRO_RECORD`] key, and the records those keys stand for, in order.
fn planned_keys(keys: &[Key], plan: &[PlannedInsert]) -> (Vec<Key>, Vec<InsertRecord>) {
    let mut out = Vec::with_capacity(keys.len());
    let mut records = Vec::with_capacity(plan.len());
    let mut at = 0;
    for p in plan {
        if p.keys.start < at || p.keys.end > keys.len() || p.keys.start > p.keys.end {
            // Not as recorded: replay the keys as they are.
            return (keys.to_vec(), Vec::new());
        }
        out.extend_from_slice(&keys[at..p.keys.start]);
        out.push(super::insert::MACRO_RECORD);
        records.push(p.record.clone());
        at = p.keys.end;
    }
    out.extend_from_slice(&keys[at..]);
    (out, records)
}

pub(super) fn escape_vim(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '/' | '.' | '*' | '$' | '^' | '~' | '[' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The editor selections that show a visual selection from `anchor` to `head` (both
/// characters included), each with whether it is reversed (its caret at the start). Block
/// mode gives one per line, the head's line first (the editor's active selection).
pub fn visual_selections(
    text: &Rope,
    anchor: usize,
    head: usize,
    kind: VisualKind,
    to_eol: bool,
) -> Vec<(Range<usize>, bool)> {
    let t = Text::new(text);
    let (a, h) = (anchor.min(t.len()), head.min(t.len()));
    let (s, e) = (a.min(h), a.max(h));
    match kind {
        VisualKind::Char => {
            let end = if to_eol && h >= a {
                t.line_end_incl(t.line_of(e))
            } else {
                t.next(e).min(t.len()).max(s)
            };
            vec![(s..end, h < a)]
        }
        VisualKind::Line => vec![(
            t.line_start(t.line_of(s))..t.line_end_incl(t.line_of(e)),
            h < a,
        )],
        VisualKind::Block => {
            let (la, lh) = (t.line_of(a), t.line_of(h));
            let (ca, ch) = (t.col(a), t.col(h));
            let (c1, c2) = (ca.min(ch), if to_eol { usize::MAX } else { ca.max(ch) });
            let reversed = ch < ca && !to_eol;
            let mut out = vec![(super::ops::block_cols(&t, lh, c1, c2), reversed)];
            for l in la.min(lh)..=la.max(lh) {
                if l != lh {
                    out.push((super::ops::block_cols(&t, l, c1, c2), reversed));
                }
            }
            out
        }
    }
}

/// An edit the editor reported over the whole of `before` (gpui-base reports an input
/// method's change so), narrowed to the span that changed; any other edit as it is. Marks,
/// jumps and an insert session then follow the commit as they follow typing (hardening U,
/// ADR 1229). One pass over the text, for whole-text edits only.
///
/// Where the change could lie in several places (`é` committed before `é`), it is put where
/// it ends at `caret`, the editor's caret after the edit, or as near as it can be: that is
/// where the input method typed. The longest common prefix alone put it right of the caret,
/// so an insert session took it for an IDE edit after its typing and `.` lost it (hardening
/// Z, ADR 1272).
pub fn narrow_edit(
    before: &Rope,
    after: &Rope,
    start: usize,
    old_end: usize,
    new_end: usize,
    caret: usize,
) -> (usize, usize, usize) {
    if start == 0 && old_end == before.len() && new_end == after.len() && old_end > 0 {
        slide_left(before, after, diff(before, after), |_, _, eb| eb > caret)
    } else {
        (start, old_end, new_end)
    }
}

/// `(s, ea, eb)`, a change of `a[s..ea]` into `b[s..eb]` after a common prefix, moved left
/// one character at a time while `go` holds and the moved change gives the same text: the
/// character before it ends both spans (or a span is empty). [`diff`] puts a change as far
/// right as it can; inserting `t` into `the tea` before `tea` is also inserting it after
/// that `t`. O(1) per character moved (hardening Z, ADR 1272).
pub(super) fn slide_left(
    a: &Rope,
    b: &Rope,
    (mut s, mut ea, mut eb): (usize, usize, usize),
    go: impl Fn(usize, usize, usize) -> bool,
) -> (usize, usize, usize) {
    while s > 0 && (ea > s || eb > s) && go(s, ea, eb) {
        let Some(c) = a.chars_at(s).prev() else {
            break;
        };
        let ends_with_c = |r: &Rope, e: usize| e == s || r.chars_at(e).prev() == Some(c);
        if !ends_with_c(a, ea) || !ends_with_c(b, eb) {
            break;
        }
        let n = c.len_utf8();
        s -= n;
        ea -= n;
        eb -= n;
    }
    (s, ea, eb)
}

/// The common prefix and suffix of two ropes: `(start, end in a, end in b)` of the part
/// that differs.
pub fn diff(a: &Rope, b: &Rope) -> (usize, usize, usize) {
    let mut ia = a.bytes();
    let mut ib = b.bytes();
    let mut pre = 0;
    loop {
        match (ia.next(), ib.next()) {
            (Some(x), Some(y)) if x == y => pre += 1,
            _ => break,
        }
    }
    let max_suf = a.len().min(b.len()) - pre;
    let mut ra = a.bytes_at(a.len());
    let mut rb = b.bytes_at(b.len());
    let mut suf = 0;
    while suf < max_suf {
        match (ra.prev(), rb.prev()) {
            (Some(x), Some(y)) if x == y => suf += 1,
            _ => break,
        }
    }
    // Keep both ends on character boundaries.
    while pre > 0 && (!a.is_char_boundary(pre) || !b.is_char_boundary(pre)) {
        pre -= 1;
    }
    while suf > 0 && (!a.is_char_boundary(a.len() - suf) || !b.is_char_boundary(b.len() - suf)) {
        suf -= 1;
    }
    (pre, a.len() - suf, b.len() - suf)
}
