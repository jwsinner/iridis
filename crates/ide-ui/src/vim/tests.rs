//! The scripted Vim suite (V-01 acceptance): keys go into the pure engine, a simulated
//! editor applies its effects (with an undo stack that behaves as the editor's: typing
//! coalesces, every other edit is one step), and each case checks the text, the cursor and
//! that one Vim change is one undo step.
//!
//! A case is `(name, before, keys, after)`. `¦` marks the cursor (before the character it
//! is on). `after` ends with ` <MODE>` when the keys leave Vim outside normal mode.

use std::cell::RefCell;
use std::collections::VecDeque;

use ide_doc::Rope;

use super::engine::{Ctx, Effect, ExEffect, Mode, View, Vim, diff};
use super::keys::{self, Key};
use super::mapping::{self, Line};
use super::syntax;
use super::textobj::Syntax;

const CUR: char = '¦';

/// The editor's undo keeps this many steps (gpui-base's `MAX_UNDO_TRANSACTIONS`).
const UNDO_CAP: usize = 1000;
/// The steps one keystroke may take in the app (`vim_keys::MAX_STEPS`).
const MAX_STEPS: usize = 200_000;

fn split(s: &str) -> (String, usize) {
    let i = s.find(CUR).unwrap_or_else(|| panic!("no cursor in {s:?}"));
    (s.replacen(CUR, "", 1), i)
}

/// An edit the editor reports (gpui-base's `InputEditsEvent`): its range, and the text before
/// and after it.
#[derive(Clone)]
struct Event {
    start: usize,
    old_end: usize,
    new_end: usize,
    before: Rope,
    after: Rope,
}

/// What the app's effect queue holds when an update ends (hardening U, ADR 1220): the
/// editor's events, delivered to the adapter only then, so the engine hears of its own edits
/// after the keys have run; and the keystrokes the adapter dispatches to the editor later
/// (`Effect::Native`, `window.defer`).
enum Queued {
    Edit(Event),
    Key(Key),
    /// `vim_keys::vim_forget_unsent_events`: a deferred call, after the events of the edits
    /// made before it, that drops what is still expected from them (hardening AB, ADR 1292).
    Sweep(u64),
    /// An IDE action the adapter dispatched (`window.dispatch_action`, deferred to the end of
    /// the update) that moves the caret, as Next Problem does: to the next line's start.
    Jump,
}

/// An edit's `start`, `old_end` and `new_end`.
type Span = (usize, usize, usize);

/// The simulated editor.
struct Sim {
    vim: Vim,
    text: Rope,
    cursor: usize,
    /// Undo steps: the text before the step, the caret, and the step's edit when it was
    /// one (gpui-base replays a step's exact ranges; ADR 1220).
    undo: Vec<(Rope, usize, Option<Span>)>,
    redo: Vec<(Rope, usize, Option<Span>)>,
    /// The last undo step is typing still open for more (as the editor coalesces typing).
    typing: bool,
    /// The open typing step is Backspace's: gpui-base keeps typing and Backspace in steps of
    /// their own (`EditIntent::Typing`, `EditIntent::Backspace`), each coalescing only with
    /// its own kind (hardening AE).
    backspacing: bool,
    /// The open typing step's span (its start and the end of its text), or the start of
    /// Backspace's last deletion: where the next edit must be to coalesce.
    typed_span: Option<(usize, usize)>,
    clip: RefCell<Option<String>>,
    /// Insert-mode keys go to the "editor" (as in the app) instead of the engine.
    native: bool,
    elixir: bool,
    /// A `.heex` template.
    heex: bool,
    /// Give the engine the tree-sitter parse (otherwise the keyword scanner is used).
    parse: bool,
    dirty: bool,
    actions: Vec<String>,
    ex: Vec<ExEffect>,
    messages: Vec<String>,
    errors: Vec<String>,
    natives: Vec<Key>,
    completion: Vec<i8>,
    failed_collapses: usize,
    /// The undos each collapse made, in order.
    collapse_undos: Vec<usize>,
    /// The tab's buffer id (`Ctx::buffer`).
    buffer: u64,
    /// The file is CRLF: after each step, line breaks the step inserted take `\r\n`, as
    /// the editor's line-ending check does after an edit (ADR 1112).
    crlf: bool,
    /// The editor's auto-pairs: typing `(` types `()`, typing `)` before a `)` steps over it.
    autopair: bool,
    /// The editor's completion: Tab after the first text accepts the second.
    complete: Option<(&'static str, &'static str)>,
    /// Steps the last key took (a runaway macro stops at [`MAX_STEPS`]).
    steps: usize,
    /// Carets the engine's effects left inside a grapheme cluster or a `\r\n` (checked
    /// after every step; hardening R, ADR 1190).
    bad_cursors: Vec<String>,
    /// Events and deferred keystrokes not yet delivered (ADR 1220).
    queued: VecDeque<Queued>,
    /// The adapter's queue (`vim_keys::VimKeys`): the events still to come from the engine's
    /// own edits and from a collapse's or the line-ending check's, in order (ADR 1271).
    expect: super::events::Expect,
    /// Keys run in slices of this many steps, as the app slices a long run by time (ADR
    /// 1228): at each pause the editor settles and the update's events and deferred actions
    /// arrive, then the run goes on (hardening AB, ADR 1290).
    slice: Option<usize>,
    /// The action [`Queued::Jump`] stands for (`NextDiagnostic`): its caret move is deferred
    /// as in the app, instead of being only recorded.
    jump_action: Option<&'static str>,
    /// Sync the engine at every run's end, in every mode (the simulator before hardening AH),
    /// instead of only where the app does ([`Sim::settle_and_deliver`]).
    sync_always: bool,
    /// The tab is read-only: the adapter refuses the engine's edits with a notice
    /// (`vim_keys::vim_apply`), and the editor types nothing (hardening AO).
    read_only: bool,
    /// The adapter's count of the editor's undo steps (`vim_keys::VimKeys::steps`; ADR
    /// 1420), fed as the adapter feeds it. The simulated editor's own undo stack is the
    /// truth it is checked against.
    counted: super::events::Steps,
    /// The adapter's `definition_at` (ADR 1422): the caret and text Go to Definition's
    /// answer would land on.
    definition_at: Option<(usize, Rope)>,
}

/// Whether `c` is a grapheme cluster boundary of `s` (UAX #29, extended clusters: `\r\n`
/// is one cluster).
pub(super) fn on_boundary(s: &str, c: usize) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    c == s.len() || (s.is_char_boundary(c) && s.grapheme_indices(true).any(|(i, _)| i == c))
}

impl Sim {
    fn new(before: &str) -> Self {
        let (text, cursor) = split(before);
        Self {
            vim: Vim::new(),
            text: Rope::from(text.as_str()),
            cursor,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            backspacing: false,
            typed_span: None,
            clip: RefCell::new(None),
            native: false,
            elixir: false,
            heex: false,
            parse: false,
            dirty: false,
            actions: Vec::new(),
            ex: Vec::new(),
            messages: Vec::new(),
            errors: Vec::new(),
            natives: Vec::new(),
            completion: Vec::new(),
            failed_collapses: 0,
            collapse_undos: Vec::new(),
            buffer: 1,
            crlf: false,
            autopair: false,
            complete: None,
            steps: 0,
            bad_cursors: Vec::new(),
            queued: VecDeque::new(),
            expect: Default::default(),
            slice: None,
            jump_action: None,
            sync_always: false,
            read_only: false,
            counted: Default::default(),
            definition_at: None,
        }
    }

    /// Records the caret when it is not on a grapheme boundary (outside the command line).
    /// After a step, only a character boundary: an edit can join clusters around the caret
    /// (deleting what stood between two regional indicators, or between `\r` and `\n`),
    /// and the editor settles the caret when the keys have run.
    fn check_cursor(&mut self, after: &str, whole: bool) {
        if matches!(self.vim.mode(), Mode::Cmdline(_)) {
            return;
        }
        let s = self.text.to_string();
        // Replace mode's own caret after a character that paired with the text after it (a
        // lone regional indicator) stays where the engine typed (hardening AB, ADR 1293).
        let replace_own = self.vim.mode() == Mode::Replace
            && self.vim.expects(self.cursor)
            && s.is_char_boundary(self.cursor)
            && !(s[..self.cursor].ends_with('\r') && s[self.cursor..].starts_with('\n'));
        let ok = if whole {
            on_boundary(&s, self.cursor) || replace_own
        } else {
            self.cursor <= s.len() && s.is_char_boundary(self.cursor)
        };
        if !ok {
            let mut shown = s.clone();
            if s.is_char_boundary(self.cursor) {
                shown.insert(self.cursor, CUR);
            }
            self.bad_cursors
                .push(format!("caret {} after {after}: {shown:?}", self.cursor));
        }
    }

    fn autopair(mut self) -> Self {
        self.autopair = true;
        self
    }

    fn completing(mut self, typed: &'static str, full: &'static str) -> Self {
        self.complete = Some((typed, full));
        self
    }

    /// One undo step, kept to the editor's cap.
    fn push_undo(&mut self) {
        self.undo.push((self.text.clone(), self.cursor, None));
        if self.undo.len() > UNDO_CAP {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// The editor shows another tab (`vim_keys::vim_switch`, at the next key or refresh):
    /// the engine resets, and the text, caret, buffer and undo history are that tab's.
    fn switch_to(&mut self, before: &str, buffer: u64) {
        self.deliver();
        self.vim.reset();
        let (text, cursor) = split(before);
        self.text = Rope::from(text.as_str());
        self.cursor = cursor;
        self.buffer = buffer;
        self.undo.clear();
        self.redo.clear();
        self.typing = false;
        self.expect.clear();
        self.counted.reset();
        self.definition_at = None;
        // The adapter's `vim_resume_after_switch`: after `<C-o>`'s command the insert goes on
        // in the new tab at once (ADR 1395).
        if self.vim.resume_pending() {
            self.sync_now();
        }
    }

    fn crlf(mut self) -> Self {
        self.crlf = true;
        self
    }

    /// Changes the text and queues the editor's event for the change.
    fn edit_text(&mut self, range: std::ops::Range<usize>, text: &str) {
        let before = self.text.clone();
        let (start, old_end, new_end) = (range.start, range.end, range.start + text.len());
        // The undo step's own edit, when this is its first.
        if let Some(top) = self.undo.last_mut() {
            top.2 = (top.0 == before).then_some((start, old_end, new_end));
        }
        self.replace(range, text);
        self.queued.push_back(Queued::Edit(Event {
            start,
            old_end,
            new_end,
            before,
            after: self.text.clone(),
        }));
    }

    /// The app's effect flush when an update ends: each editor event reaches the adapter
    /// (`vim_keys::vim_observed`, with its queue of expected events) and then the line-ending check
    /// (`Editors::on_edits`); a keystroke the adapter deferred reaches the editor in its turn.
    fn deliver(&mut self) {
        let mut n = 0;
        while let Some(q) = self.queued.pop_front() {
            n += 1;
            assert!(n < 100_000, "the editor's events never settle");
            match q {
                Queued::Key(k) => self.type_native(k),
                Queued::Sweep(mark) => {
                    self.expect.forget_before(mark);
                }
                Queued::Jump => self.deferred_jump(),
                Queued::Edit(ev) => {
                    let next = self.expect.next();
                    if next.is_none() {
                        // As the adapter counts an edit it did not make (ADR 1420).
                        self.counted
                            .ide(ev.start, ev.old_end, ev.new_end, &ev.before, &ev.after);
                    }
                    if next != Some(super::events::Expected::Skip) {
                        // As the adapter narrows an input method's whole-text edit.
                        let (s, oe, ne) = crate::vim::narrow_edit(
                            &ev.before,
                            &ev.after,
                            ev.start,
                            ev.old_end,
                            ev.new_end,
                            self.cursor,
                        );
                        self.vim
                            .observed_edit(self.buffer, s, oe, ne, next, &ev.after);
                    }
                    self.match_line_endings(&ev);
                }
            }
        }
    }

    /// The editor's line-ending check (`Editors::match_line_endings`) for one event, as the
    /// app runs it: only for the newest edit with something to convert, by undoing it and,
    /// when that gives the text before it back, making it again converted; when the undo
    /// took something else back, redoing that. The adapter passes over the two events and
    /// gives the engine the breaks fixed (hardening U, ADRs 1222 and 1223).
    fn match_line_endings(&mut self, ev: &Event) {
        let nl = ide_doc::LineEnding::CrLf;
        if !self.crlf
            || !crate::editor::inserted_break_to_convert(nl, ev.start, ev.new_end, &ev.after)
            || self.text != ev.after
        {
            return;
        }
        let Some(c) = crate::editor::line_ending_conversion(&ev.before, &ev.after, nl) else {
            return;
        };
        let caret = self.cursor;
        self.undo_one();
        if self.text != ev.before {
            if self.text != ev.after {
                self.redo_one();
                if self.text == ev.after {
                    self.expect.skip(2);
                    self.counted.boundary();
                    self.queued.push_back(Queued::Sweep(self.expect.mark()));
                }
            }
            self.cursor = caret;
            return;
        }
        let fin = ev.after.to_string();
        self.push_undo();
        self.typing = false;
        let (range, text) = c.replacement(&ev.before, nl);
        self.edit_text(range, &text);
        self.cursor = crate::editor::map_offset(caret, c.s, c.eb, &fin, nl);
        self.expect.skip(2);
        self.counted.boundary();
        self.queued.push_back(Queued::Sweep(self.expect.mark()));
        for at in crate::editor::conversion_fixes(&fin[c.s..c.eb], c.s, nl) {
            self.vim.observed_line_ending(self.buffer, at, true);
        }
    }

    /// An edit the IDE makes between keystrokes (a format on save, a reload, a code action):
    /// an undo step of its own, reported as the editor reports any edit Vim did not make. The
    /// caret moves with the text around it.
    fn outside_edit(&mut self, range: std::ops::Range<usize>, text: &str) {
        let c = self.cursor;
        let (s, oe) = (range.start, range.end);
        // gpui-base keeps no undo step for an edit that changes nothing.
        if super::events::changes(&self.text, range.clone(), text) {
            self.push_undo();
        }
        self.typing = false;
        self.edit_text(range, text);
        self.cursor = if c >= oe {
            c + text.len() - (oe - s)
        } else {
            c.min(s)
        };
        self.deliver();
    }

    /// Text an input method commits, routed as the adapter routes it for the mode (ADR 1133):
    /// to the editor, which reports an input method's change as one edit over the whole text
    /// (gpui-base's `emit_change`), or to the engine as keys.
    fn commit_text(&mut self, text: &str) {
        if crate::editor::vim_text_to_editor(self.vim.mode()) {
            // A read-only editor takes no text.
            if self.read_only {
                return;
            }
            let before = self.text.clone();
            let at = self.cursor;
            self.push_undo();
            self.typing = false;
            self.replace(at..at, text);
            self.queued.push_back(Queued::Edit(Event {
                start: 0,
                old_end: before.len(),
                new_end: self.text.len(),
                before,
                after: self.text.clone(),
            }));
            self.deliver();
        } else if self.vim.feed_text(text) {
            self.run();
        }
    }

    fn native(mut self) -> Self {
        self.native = true;
        self
    }

    fn heex(mut self) -> Self {
        self.heex = true;
        self
    }

    fn elixir(mut self, parse: bool) -> Self {
        self.elixir = true;
        self.parse = parse;
        self
    }

    /// Adds keymap lines (`imap jk <Esc>`).
    fn map(mut self, lines: &[&str]) -> Self {
        let mut m = self.vim.mappings().clone();
        let mut leader = self.vim.leader();
        for l in lines {
            match mapping::parse_line(l, leader, &|a| {
                a.chars().next().is_some_and(char::is_uppercase)
            }) {
                Ok(Some(Line::Leader(k))) => leader = k,
                Ok(Some(Line::Map(modes, mp))) => {
                    for md in modes {
                        m.add(md, mp.clone());
                    }
                }
                Ok(Some(Line::Unmap(modes, lhs))) => {
                    for md in modes {
                        m.remove(md, &lhs);
                    }
                }
                other => panic!("bad map line {l:?}: {other:?}"),
            }
        }
        self.vim.set_mappings(m, leader);
        self
    }

    fn keys(&mut self, s: &str) {
        let ks = keys::parse(s, self.vim.leader()).unwrap_or_else(|e| panic!("keys {s:?}: {e}"));
        for k in ks {
            self.press(k);
        }
    }

    fn press(&mut self, k: Key) {
        // As the adapter: any key the user types ends what `<C-o>`'s command waited for (ADR
        // 1422).
        self.definition_at = None;
        self.vim.ctrl_o_wait_over();
        // As the adapter forgets events that never came when a key arrives (ADR 1271).
        self.expect.clear();
        if self.native && self.vim.passthrough(k, &self.text) {
            // The editor types it, and its event arrives when the keystroke is over.
            self.type_native(k);
            self.deliver();
            return;
        }
        self.vim.feed(k);
        self.run();
    }

    /// One engine step and its effects; `false` when nothing was queued.
    fn step_once(&mut self) -> bool {
        let effects = {
            let parsed = self
                .parse
                .then(|| ide_index::ParsedFile::new(self.text.to_string()));
            let syn = parsed.as_ref().map(syntax::Parsed::new);
            let clip = &self.clip;
            let read_clip = || clip.borrow().clone();
            let paths = |typed: &str| -> Vec<String> {
                ["lib/app.ex", "lib/app_web.ex", "mix.exs"]
                    .iter()
                    .filter(|p| p.starts_with(typed))
                    .map(|p| p.to_string())
                    .collect()
            };
            let ctx = Ctx {
                text: &self.text,
                cursor: self.cursor,
                view: View { top: 0, bottom: 20 },
                syntax: syn.as_ref().map(|s| s as &dyn Syntax),
                native_insert: self.native,
                clipboard: &read_clip,
                buffer: self.buffer,
                dirty: self.dirty,
                elixir: self.elixir,
                heex: self.heex,
                paths: &paths,
                read_only: self.read_only,
            };
            self.vim.step(&ctx)
        };
        let Some(effects) = effects else {
            return false;
        };
        for e in effects {
            self.apply(e);
        }
        self.check_cursor("a step", false);
        true
    }

    fn run(&mut self) {
        self.steps = 0;
        loop {
            self.steps += 1;
            if self.steps == MAX_STEPS + 1 {
                // As the adapter does at its cap (`vim_keys::vim_run`, ADR 1195).
                self.vim.interrupt(super::RUNAWAY_MACRO);
            }
            if self.steps > MAX_STEPS + 64 {
                break;
            }
            if let Some(n) = self.slice
                && self.steps > 1
                && (self.steps - 1).is_multiple_of(n)
            {
                // A pause between slices: the editor settles, the update ends, and the next
                // slice starts as a run does, forgetting what never came (ADR 1271).
                self.settle_and_deliver();
                self.expect.clear();
            }
            if !self.step_once() {
                break;
            }
        }
        self.settle_and_deliver();
        self.check_cursor("the keys ran", true);
    }

    /// The end of a run's update (`vim_keys::vim_run`): the caret settles, and the editor's
    /// events and the deferred keystrokes and actions arrive, then what is still expected of
    /// the run's edits goes (ADR 1292).
    fn settle_and_deliver(&mut self) {
        // As the app syncs the engine when a run ends: `vim_keys::vim_settle` only when the
        // caret is inside a cluster, and the caret observer (`vim_keys::vim_caret_moved`, for
        // a caret the editor moved itself, as an undo does) outside insert, Replace and
        // command-line modes. Syncing in every mode hid what the engine left for a sync the
        // app never makes (hardening AH).
        let at = self.cursor.min(self.text.len());
        let observed = !matches!(
            self.vim.mode(),
            Mode::Insert | Mode::Replace | Mode::Cmdline(_)
        );
        if self.sync_always || observed || !super::text::Text::new(&self.text).is_boundary(at) {
            self.sync_now();
        }
        // The keystroke's update is over: the editor's events arrive.
        self.queued.push_back(Queued::Sweep(self.expect.mark()));
        self.deliver();
        // Then the adapter's deferred `vim_update_over` (ADR 1422).
        self.vim.run_over();
        self.definition_at = self
            .vim
            .ctrl_o_awaits_definition()
            .then(|| (self.cursor, self.text.clone()));
    }

    /// `Vim::sync` with the editor's text and caret.
    fn sync_now(&mut self) {
        let clip = &self.clip;
        let read_clip = || clip.borrow().clone();
        let paths = |_: &str| Vec::new();
        let ctx = Ctx {
            text: &self.text,
            cursor: self.cursor,
            view: View { top: 0, bottom: 20 },
            syntax: None,
            native_insert: self.native,
            clipboard: &read_clip,
            buffer: self.buffer,
            dirty: self.dirty,
            elixir: self.elixir,
            heex: self.heex,
            paths: &paths,
            read_only: self.read_only,
        };
        let effects = self.vim.sync(&ctx);
        for e in effects {
            self.apply(e);
        }
    }

    /// [`Queued::Jump`] lands: the caret goes to the next line's start, and the adapter's
    /// caret observer (`vim_keys::vim_caret_moved`) has the engine adopt it outside insert,
    /// Replace and command-line modes.
    fn deferred_jump(&mut self) {
        let t = super::text::Text::new(&self.text);
        let l = t.line_of(self.cursor.min(self.text.len()));
        if l + 1 < t.line_count() {
            self.cursor = t.line_start(l + 1);
        }
        self.caret_moved();
    }

    /// A click at `at` (a grapheme boundary, as the editor puts a click's caret): the caret
    /// goes there, and the adapter's caret observer has the engine adopt it outside insert,
    /// Replace and command-line modes; in those the engine adopts it at the next key
    /// (`Vim::step`).
    fn click(&mut self, at: usize) {
        assert!(
            on_boundary(&self.text.to_string(), at),
            "click inside a cluster"
        );
        // A caret move ends the editor's typing group.
        self.typing = false;
        self.cursor = at;
        self.caret_moved();
    }

    /// A mouse button goes down outside the editor's text (a tab, a panel), as
    /// `vim_keys::vim_pointer_down` hears it before the click lands.
    fn pointer_down(&mut self) {
        self.definition_at = None;
        self.vim.ctrl_o_wait_over();
    }

    /// The user clicks another tab: the mouse goes down, then the editor shows the tab.
    fn click_tab(&mut self, before: &str, buffer: u64) {
        self.pointer_down();
        self.switch_to(before, buffer);
    }

    /// Go to Definition's answer lands in this tab, after the keys that asked for it: the
    /// editor moves its caret there (gpui-base's `go_to_definition`), and the adapter's caret
    /// observer hears of it.
    fn definition_lands(&mut self, at: usize) {
        self.cursor = at;
        self.caret_moved();
    }

    /// `vim_keys::vim_caret_moved`: the editor's caret moved by itself.
    fn caret_moved(&mut self) {
        // Go to Definition's answer landed here, or never will (ADR 1422).
        if self
            .definition_at
            .as_ref()
            .is_some_and(|(at, t)| *at != self.cursor || *t != self.text)
        {
            self.definition_at = None;
            self.vim.ctrl_o_wait_over();
        }
        if matches!(
            self.vim.mode(),
            Mode::Insert | Mode::Replace | Mode::Cmdline(_)
        ) {
            return;
        }
        let read_clip = || None;
        let paths = |_: &str| Vec::new();
        let ctx = Ctx {
            text: &self.text,
            cursor: self.cursor,
            view: View { top: 0, bottom: 20 },
            syntax: None,
            native_insert: self.native,
            clipboard: &read_clip,
            buffer: self.buffer,
            dirty: self.dirty,
            elixir: self.elixir,
            heex: self.heex,
            paths: &paths,
            read_only: self.read_only,
        };
        let effects = self.vim.sync(&ctx);
        for e in effects {
            match e {
                Effect::Cursor(c) => self.cursor = c,
                Effect::Begin(scope) => self.counted.begin(scope),
                _ => {}
            }
        }
    }

    fn replace(&mut self, range: std::ops::Range<usize>, text: &str) {
        assert!(
            range.start <= range.end && range.end <= self.text.len(),
            "bad edit {range:?} on {:?}",
            self.text.to_string()
        );
        let mut s = self.text.to_string();
        assert!(s.is_char_boundary(range.start) && s.is_char_boundary(range.end));
        s.replace_range(range.clone(), text);
        self.text = Rope::from(s.as_str());
        self.cursor = range.start + text.len();
    }

    fn apply(&mut self, e: Effect) {
        match e {
            Effect::Edit { range, text } => {
                // As `vim_keys::vim_apply`: a read-only tab refuses it.
                if self.read_only {
                    self.messages.push("This file is read-only".into());
                    return;
                }
                // As `vim_keys::vim_apply`: its event is counted as the engine's own.
                if range.is_empty() && text.is_empty() {
                    return;
                }
                // gpui-base keeps no undo step for a change that changes nothing (`r` of the
                // same character).
                let changed = self.text.slice(range.clone()) != text.as_str();
                if changed {
                    self.push_undo();
                }
                // As the adapter counts it (ADR 1420).
                assert_eq!(
                    changed,
                    super::events::changes(&self.text, range.clone(), &text)
                );
                self.counted.own(changed);
                self.typing = false;
                self.expect.own();
                self.edit_text(range, &text);
            }
            Effect::Cursor(c) => {
                assert!(c <= self.text.len(), "cursor {c} past {}", self.text.len());
                self.cursor = c;
            }
            Effect::Select {
                anchor,
                head,
                kind,
                to_eol,
            } => {
                // The editor's caret for the selection the adapter makes.
                let sels = super::engine::visual_selections(&self.text, anchor, head, kind, to_eol);
                let (r, rev) = &sels[0];
                self.cursor = if *rev { r.start } else { r.end };
                assert!(
                    self.vim.expects(self.cursor),
                    "visual caret {} is not the expected one",
                    self.cursor
                );
            }
            Effect::Begin(scope) => self.counted.begin(scope),
            Effect::Collapse { before, cap, scope } => {
                // As the adapter: none on a read-only tab.
                if self.read_only {
                    return;
                }
                // As `vim_keys::vim_collapse`: its undos and edit are events to pass over. A
                // change that ended where it began is undone, and no edit made (ADR 1356). The
                // undos are the change's own, as the adapter counts them (ADR 1420).
                let Some((steps, joined)) = self.counted.span(scope) else {
                    self.failed_collapses += 1;
                    return;
                };
                let fin = self.text.clone();
                let empty = fin == before;
                let fin_cursor = self.cursor;
                let (n, reached) = super::events::collapse_walk(steps, joined, cap, |w| match w {
                    super::events::Walk::Undo => {
                        let prev = self.text.clone();
                        self.undo_one();
                        self.text != prev
                    }
                    super::events::Walk::AtBefore => self.text == before,
                });
                self.collapse_undos.push(n);
                for _ in 0..n {
                    self.counted.undo();
                }
                if reached && empty {
                    self.expect.skip(n);
                    self.cursor = fin_cursor;
                } else if reached {
                    let (s, ea, eb) = diff(&before, &fin);
                    let new = fin.to_string()[s..eb].to_owned();
                    self.push_undo();
                    self.typing = false;
                    self.expect.skip(n + 1);
                    self.counted.own(true);
                    self.edit_text(s..ea, &new);
                    self.cursor = fin_cursor;
                } else {
                    self.failed_collapses += 1;
                    let mut redone = 0;
                    for _ in 0..n {
                        let prev = self.text.clone();
                        self.redo_one();
                        if self.text == prev {
                            break;
                        }
                        redone += 1;
                        self.counted.redo();
                    }
                    self.expect.skip(n + redone);
                }
            }
            Effect::Undo(n) | Effect::Redo(n) => {
                // As `vim_keys::vim_apply`: each that changed the text is expected, in order
                // (ADR 1291); one that changed nothing had no step left.
                let undo = matches!(e, Effect::Undo(_));
                for _ in 0..n {
                    let prev = self.text.clone();
                    if undo {
                        self.undo_one();
                    } else {
                        self.redo_one();
                    }
                    if self.text == prev {
                        break;
                    }
                    self.expect.history();
                    if undo {
                        self.counted.undo();
                    } else {
                        self.counted.redo();
                    }
                }
            }
            Effect::Clipboard(s) => *self.clip.borrow_mut() = Some(s),
            Effect::Action(a) => {
                if self.jump_action == Some(a.as_str()) {
                    self.queued.push_back(Queued::Jump);
                }
                self.actions.push(a);
            }
            Effect::Ex(x) => self.ex.push(x),
            Effect::Message(m) => self.messages.push(m),
            Effect::Error(m) => self.errors.push(m),
            Effect::Native(k) => {
                // The adapter dispatches it to the editor after the frame (`window.defer`).
                if self.native && matches!(self.vim.mode(), Mode::Insert | Mode::Replace) {
                    self.queued.push_back(Queued::Key(k));
                } else {
                    self.natives.push(k);
                }
            }
            Effect::Completion(d) => self.completion.push(d),
            Effect::Scroll(_) | Effect::Highlight(_) | Effect::DismissOverlays => {}
        }
    }

    fn undo_one(&mut self) {
        // A read-only editor neither undoes nor redoes (gpui-base's `replay_history`).
        if self.read_only {
            return;
        }
        self.typing = false;
        if let Some((t, _, span)) = self.undo.pop() {
            self.redo.push((self.text.clone(), self.cursor, span));
            self.history_to(t, span.map(|(s, oe, ne)| (s, ne, oe)));
        }
    }

    fn redo_one(&mut self) {
        if self.read_only {
            return;
        }
        self.typing = false;
        if let Some((t, _, span)) = self.redo.pop() {
            self.undo.push((self.text.clone(), self.cursor, span));
            self.history_to(t, span);
        }
    }

    /// An undo or redo bringing `t` back: one event, over the step's own edit when it was
    /// one, else over the changed span.
    fn history_to(&mut self, t: Rope, span: Option<Span>) {
        let (s, ea, eb) = span.unwrap_or_else(|| diff(&self.text, &t));
        let before = std::mem::replace(&mut self.text, t);
        self.cursor = s.min(self.text.len());
        self.queued.push_back(Queued::Edit(Event {
            start: s,
            old_end: ea,
            new_end: eb,
            before,
            after: self.text.clone(),
        }));
    }

    /// The editor typing a key (coalescing into one undo step, as the editor does).
    fn type_native(&mut self, k: Key) {
        // A read-only editor types nothing.
        if self.read_only {
            return;
        }
        let next = self.text.to_string()[self.cursor..].chars().next();
        let (range, text) = match k.code {
            keys::Code::Char(')') if self.autopair && next == Some(')') => {
                // Over the closing bracket auto-pairs typed.
                self.cursor += 1;
                return;
            }
            keys::Code::Char('(') if self.autopair => {
                let at = self.cursor;
                self.type_text_native(at..at, "()");
                self.cursor = at + 1;
                return;
            }
            keys::Code::Tab if self.complete.is_some() => {
                let (typed, full) = self.complete.unwrap_or_default();
                let s = self.text.to_string();
                if !s[..self.cursor].ends_with(typed) {
                    self.natives.push(k);
                    return;
                }
                (self.cursor - typed.len()..self.cursor, full.to_owned())
            }
            keys::Code::Char(c) if !k.ctrl && !k.alt && !k.cmd => {
                (self.cursor..self.cursor, c.to_string())
            }
            keys::Code::Enter => (self.cursor..self.cursor, "\n".to_owned()),
            keys::Code::Backspace if self.cursor > 0 => {
                // gpui-base deletes the grapheme cluster before the caret, a `\r\n` whole.
                let p = super::text::Text::new(&self.text).prev(self.cursor);
                (p..self.cursor, String::new())
            }
            _ => {
                self.natives.push(k);
                return;
            }
        };
        self.type_text_native(range, &text);
    }

    /// The editor's typing edit: typing coalesces into one undo step, Backspace into one of
    /// its own, and a line break is a step of its own (gpui-base's `EditIntent::Atomic`).
    /// Only an edit next to the step's last one coalesces (gpui-base's `is_adjacent`): typing
    /// that ends where the step's text ends, Backspace that ends where the last one began
    /// (hardening AH).
    fn type_text_native(&mut self, range: std::ops::Range<usize>, text: &str) {
        let atomic = text.contains(['\n', '\r']);
        let backspace = text.is_empty() && !range.is_empty();
        let adjacent = match self.typed_span {
            Some((s, _)) if backspace => range.end == s,
            Some((s, e)) => s <= range.start && range.end == e,
            None => false,
        };
        let new_step = !self.typing || atomic || backspace != self.backspacing || !adjacent;
        if new_step {
            self.push_undo();
        }
        self.typing = !atomic;
        self.backspacing = backspace;
        self.typed_span = if atomic || (!backspace && !range.is_empty()) {
            // A line break, or a completion over typed text: the next typing starts a step.
            None
        } else if backspace {
            Some((range.start, range.start))
        } else {
            let s = match self.typed_span {
                Some((s, _)) if !new_step => s,
                _ => range.start,
            };
            Some((s, range.start + text.len()))
        };
        self.edit_text(range, text);
    }

    fn state(&self) -> String {
        let mut s = self.text.to_string();
        let c = match self.vim.mode() {
            Mode::Visual(_) => self.vim.cursor(),
            _ => self.cursor,
        };
        s.insert(c.min(s.len()), CUR);
        match self.vim.mode() {
            Mode::Normal => s,
            m => format!("{s} <{}>", m.label()),
        }
    }
}

type Case = (&'static str, &'static str, &'static str, &'static str);

/// Runs cases; one report of every failure. `setup` adjusts each simulator.
fn run_cases(cases: &[Case], setup: &dyn Fn(Sim) -> Sim) -> usize {
    let mut failures = Vec::new();
    for (name, before, keys, after) in cases {
        let mut sim = setup(Sim::new(before));
        let (orig, _) = split(before);
        sim.keys(keys);
        let got = sim.state();
        if got != *after {
            failures.push(format!(
                "{name}: {keys:?}\n    before {before:?}\n    want   {after:?}\n    got    {got:?}"
            ));
            continue;
        }
        if !sim.bad_cursors.is_empty() {
            failures.push(format!("{name}: {keys:?}: {}", sim.bad_cursors.join("; ")));
            continue;
        }
        if sim.failed_collapses > 0 {
            failures.push(format!(
                "{name}: a collapse could not reach the text before the change"
            ));
        }
        // One Vim change, one undo step; and `u` gives the text back.
        let several = ["u", ".", "<C-r>", "@", "q", ":"]
            .iter()
            .any(|k| keys.contains(k))
            || keys.matches("<Esc>").count() > 1
            || keys.contains("Vj>.")
            || name.starts_with("multi:");
        let changed = sim.text != orig;
        if changed && !several && sim.vim.mode() == Mode::Normal {
            if sim.undo.len() != 1 {
                failures.push(format!(
                    "{name}: {} undo steps for one change",
                    sim.undo.len()
                ));
                continue;
            }
            sim.keys("u");
            if sim.text != orig {
                failures.push(format!(
                    "{name}: undo gave {:?}, not {orig:?}",
                    sim.text.to_string()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
    cases.len()
}

fn plain(s: Sim) -> Sim {
    s
}

const MOTIONS: &[Case] = &[
    ("h", "ab¦c", "h", "a¦bc"),
    ("5h stops at the line start", "ab¦c", "5h", "¦abc"),
    ("l", "¦abc", "l", "a¦bc"),
    ("l stops on the last character", "ab¦c", "l", "ab¦c"),
    ("j keeps the column", "ab¦cd\nefgh", "j", "abcd\nef¦gh"),
    (
        "j remembers the column over a short line",
        "abc¦d\nef\nghij",
        "jj",
        "abcd\nef\nghi¦j",
    ),
    ("k", "abc\nd¦ef", "k", "a¦bc\ndef"),
    ("3j", "¦a\nb\nc\nd", "3j", "a\nb\nc\n¦d"),
    ("j on the last line", "a\n¦b", "j", "a\n¦b"),
    (
        "$ then j sticks to the end",
        "a¦b\nlonger",
        "$j",
        "ab\nlonge¦r",
    ),
    ("w", "¦foo bar", "w", "foo ¦bar"),
    ("w stops at punctuation", "¦foo.bar", "w", "foo¦.bar"),
    ("W skips punctuation", "¦foo.bar baz", "W", "foo.bar ¦baz"),
    ("3w", "¦a b c d", "3w", "a b c ¦d"),
    ("w crosses lines", "fo¦o\n  bar", "w", "foo\n  ¦bar"),
    (
        "w stops on an empty line",
        "fo¦o\n\nbar",
        "w",
        "foo\n¦\nbar",
    ),
    ("b", "foo ba¦r", "b", "foo ¦bar"),
    ("2b", "foo bar ¦baz", "2b", "¦foo bar baz"),
    ("B", "a foo.ba¦r", "B", "a ¦foo.bar"),
    ("e", "¦foo bar", "e", "fo¦o bar"),
    ("e from a word's end", "fo¦o bar", "e", "foo ba¦r"),
    ("E", "¦foo.bar baz", "E", "foo.ba¦r baz"),
    ("ge", "foo ba¦r", "ge", "fo¦o bar"),
    ("0", "  fo¦o", "0", "¦  foo"),
    ("^", "  fo¦o", "^", "  ¦foo"),
    ("$", "¦foo bar", "$", "foo ba¦r"),
    ("2$", "¦foo\nbar", "2$", "foo\nba¦r"),
    ("gg", "a\nb\n¦c", "gg", "¦a\nb\nc"),
    ("G to the first non-blank", "¦a\nb\n  c", "G", "a\nb\n  ¦c"),
    ("3G", "¦a\nb\nc\nd", "3G", "a\nb\n¦c\nd"),
    ("2gg", "¦a\nb\nc\nd", "2gg", "a\n¦b\nc\nd"),
    ("}", "¦a\nb\n\nc", "}", "a\nb\n¦\nc"),
    ("{", "a\n\nb\n¦c", "{", "a\n¦\nb\nc"),
    ("%", "¦(a [b] c)", "%", "(a [b] c¦)"),
    (
        "% finds the bracket after the cursor",
        "f¦oo(bar)",
        "%",
        "foo(bar¦)",
    ),
    ("% back", "(a [b] c¦)", "%", "¦(a [b] c)"),
    ("fc", "¦abcabc", "fc", "ab¦cabc"),
    ("2fc", "¦abcabc", "2fc", "abcab¦c"),
    ("tc", "¦abcabc", "tc", "a¦bcabc"),
    ("Fa", "abcab¦c", "Fa", "abc¦abc"),
    ("Ta", "abcab¦c", "Ta", "abca¦bc"),
    ("f fails: stays", "¦abc", "fz", "¦abc"),
    ("; repeats f", "¦a,b,c,d", "f,;", "a,b¦,c,d"),
    (", reverses", "¦a,b,c,d", "f,;;,", "a,b¦,c,d"),
    (
        "; after t skips the adjacent match",
        "¦a,b,c",
        "t,;",
        "a,¦b,c",
    ),
    ("H", "a\nb\n¦c", "H", "¦a\nb\nc"),
    ("L", "¦a\nb\nc", "L", "a\nb\n¦c"),
    ("M", "¦a\nb\nc", "M", "a\n¦b\nc"),
    ("+", "a\n  ¦b\n  c", "+", "a\n  b\n  ¦c"),
    ("-", "  a\n  ¦b", "-", "  ¦a\n  b"),
    ("Enter", "¦a\n  b", "<CR>", "a\n  ¦b"),
    ("_", "  a¦b", "_", "  ¦ab"),
    ("|", "¦abcd", "3|", "ab¦cd"),
    ("*", "¦foo bar foo", "*", "foo bar ¦foo"),
    ("#", "foo bar ¦foo", "#", "¦foo bar foo"),
    (
        "* matches whole words",
        "¦foo foobar foo",
        "*",
        "foo foobar ¦foo",
    ),
    (
        "g* matches inside words",
        "¦foo foobar foo",
        "g*",
        "foo ¦foobar foo",
    ),
    ("/", "¦abc xyz abc", "/xyz<CR>", "abc ¦xyz abc"),
    ("n", "¦a x a x a", "/a<CR>n", "a x a x ¦a"),
    ("N", "¦a x a x a", "/a<CR>N", "¦a x a x a"),
    ("?", "a x a x ¦a", "?x<CR>", "a x a ¦x a"),
    ("? then n goes back", "a x a x ¦a", "?x<CR>n", "a ¦x a x a"),
    ("/ wraps", "a x ¦b", "/a<CR>", "¦a x b"),
    ("/ smartcase", "¦foo foo Foo", "/Foo<CR>", "foo foo ¦Foo"),
    ("/ ignorecase", "¦Foo foo", "/foo<CR>", "Foo ¦foo"),
    ("/ with a count", "¦a x x x", "2/x<CR>", "a x ¦x x"),
    ("/ empty repeats", "¦a x x", "/x<CR>/<CR>", "a x ¦x"),
    ("/ very magic", "¦ab aab", "/\\va+b<CR>", "ab ¦aab"),
    ("/ Esc goes back", "¦a x", "/x<Esc>", "¦a x"),
    ("/ not found stays", "¦a x", "/zz<CR>", "¦a x"),
    ("marks", "a¦bc\ndef", "majj`a", "a¦bc\ndef"),
    ("' to a mark's line", "a¦bc\ndef", "maj'a", "¦abc\ndef"),
    ("`` back from a jump", "¦a\nb\nc", "G``", "¦a\nb\nc"),
    ("<C-o> back from a jump", "¦a\nb\nc", "G<C-o>", "¦a\nb\nc"),
    ("<C-o> then <C-i>", "¦a\nb\nc", "G<C-o><Tab>", "a\nb\n¦c"),
];

const OPERATORS: &[Case] = &[
    ("dw", "foo ¦bar baz", "dw", "foo ¦baz"),
    (
        "dw on the line's last word",
        "foo ¦bar\nbaz",
        "dw",
        "foo¦ \nbaz",
    ),
    ("d2w", "¦a b c", "d2w", "¦c"),
    ("2dw", "¦a b c", "2dw", "¦c"),
    ("2d2w", "¦a b c d e", "2d2w", "¦e"),
    ("de", "¦foo bar", "de", "¦ bar"),
    ("db", "foo ¦bar", "db", "¦bar"),
    ("dge", "foo b¦ar", "dge", "fo¦r"),
    ("d$", "fo¦o bar", "d$", "f¦o"),
    ("D", "fo¦o bar", "D", "f¦o"),
    ("2D", "a¦b\ncd\nef", "2D", "¦a\nef"),
    ("d0", "foo ¦bar", "d0", "¦bar"),
    ("d^", "  foo ¦bar", "d^", "  ¦bar"),
    ("dd", "a\n¦b\nc", "dd", "a\n¦c"),
    ("dd on the last line", "a\nb\n¦c", "dd", "a\n¦b"),
    ("dd on the only line", "¦abc", "dd", "¦"),
    (
        "dd to the next line's first non-blank",
        "¦a\n  b",
        "dd",
        "  ¦b",
    ),
    ("3dd", "¦a\nb\nc\nd", "3dd", "¦d"),
    ("dj", "¦a\nb\nc", "dj", "¦c"),
    ("dk", "a\nb\n¦c", "dk", "¦a"),
    ("dG", "a\n¦b\nc", "dG", "¦a"),
    ("dgg", "a\n¦b\nc", "dgg", "¦c"),
    ("dfx", "¦abcxd", "dfx", "¦d"),
    ("dtx", "¦abcxd", "dtx", "¦xd"),
    ("dFx", "axbc¦d", "dFx", "a¦d"),
    ("d;", "¦a,b,c", "f,0d;", "¦b,c"),
    ("d%", "a¦(b)c", "d%", "a¦c"),
    ("d} linewise", "¦a\nb\n\nc", "d}", "¦\nc"),
    ("d} mid-line", "a¦b\nc\n\nd", "d}", "¦a\n\nd"),
    ("d/", "¦a foo b", "d/foo<CR>", "¦foo b"),
    ("dn", "¦a x b x", "/x<CR>0dn", "¦x b x"),
    ("x", "a¦bc", "x", "a¦c"),
    ("3x", "¦abcd", "3x", "¦d"),
    ("x on the last character", "ab¦c", "x", "a¦b"),
    ("x on an empty line", "a\n¦\nb", "x", "a\n¦\nb"),
    ("X", "ab¦c", "X", "a¦c"),
    ("cw", "¦foo bar", "cwxy<Esc>", "x¦y bar"),
    ("cw keeps the space", "¦foo bar", "cw<Esc>", "¦ bar"),
    ("c2w", "¦a b c", "c2wx<Esc>", "¦x c"),
    ("ce", "¦foo bar", "ceX<Esc>", "¦X bar"),
    (
        "cc keeps the indent",
        "  fo¦o\nb",
        "ccbar<Esc>",
        "  ba¦r\nb",
    ),
    ("C", "fo¦o bar", "CX<Esc>", "fo¦X"),
    ("s", "¦abc", "sX<Esc>", "¦Xbc"),
    ("3s", "¦abcd", "3sX<Esc>", "¦Xd"),
    ("S", "  a¦b\nc", "SX<Esc>", "  ¦X\nc"),
    ("c$", "a¦bc", "c$X<Esc>", "a¦X"),
    ("ct)", "f(¦a, b)", "ct)x<Esc>", "f(¦x)"),
    ("cj", "¦a\nb\nc", "cjx<Esc>", "¦x\nc"),
    ("yw P", "¦foo bar", "ywP", "foo¦ foo bar"),
    ("yy p", "¦a\nb", "yyp", "a\n¦a\nb"),
    ("yy P", "a\n¦b", "yyP", "a\n¦b\nb"),
    ("yy p on the last line", "a\n¦b", "yyp", "a\nb\n¦b"),
    ("yy keeps the cursor", "a¦b\nc", "yy", "a¦b\nc"),
    ("yj then p", "¦a\nb\nc", "yjGp", "a\nb\nc\n¦a\nb"),
    ("Y yanks to the line end", "a¦bc", "Y$p", "abcb¦c"),
    ("y$ P", "a¦bc", "y$P", "ab¦cbc"),
    ("multi: dd p swaps lines", "¦a\nb", "ddp", "b\n¦a"),
    ("multi: xp swaps characters", "¦ab", "xp", "b¦a"),
    ("3p", "¦a", "yl3p", "aaa¦a"),
    (
        "p a multi-line charwise yank",
        "¦ab\ncd",
        "vjy$p",
        "ab¦ab\nc\ncd",
    ),
    (
        "multi: gp leaves the cursor after",
        "¦a\nb",
        "yygpix<Esc>",
        "a\na\n¦xb",
    ),
    ("named register", "¦foo bar", "\"ayiww\"aP", "foo fo¦obar"),
    ("uppercase appends", "¦a b", "\"ayiww\"Ayiw\"ap", "a ba¦b"),
    ("multi: black hole", "¦a b", "yiww\"_dwP", "a¦a "),
    ("multi: 0 keeps the yank", "¦a b", "yiwwdiw\"0P", "a¦a "),
    (
        "multi: 1 gets line deletes",
        "¦a\nb\nc",
        "dddd\"2p",
        "c\n¦a",
    ),
    (">>", "¦a\nb", ">>", "  ¦a\nb"),
    ("3>>", "¦a\nb\nc", "3>>", "  ¦a\n  b\n  c"),
    ("<<", "    ¦a", "<<", "  ¦a"),
    (">j", "¦a\nb\nc", ">j", "  ¦a\n  b\nc"),
    (">ip", "¦a\nb\n\nc", ">ip", "  ¦a\n  b\n\nc"),
    (">> leaves blank lines", "¦a\n\nb", "3>>", "  ¦a\n\n  b"),
    (
        "== indents the line",
        "def f do\n¦x\nend",
        "==",
        "def f do\n  ¦x\nend",
    ),
    (
        "=G indents the rest",
        "¦def f do\nx\ncase x do\n1 -> :a\nend\nend",
        "=G",
        "¦def f do\n  x\n  case x do\n    1 -> :a\n  end\nend",
    ),
    ("gUiw", "¦foo bar", "gUiw", "¦FOO bar"),
    ("guu", "¦FOO Bar", "guu", "¦foo bar"),
    ("gUU to the line start", "f¦oo", "gUU", "¦FOO"),
    ("g~w", "¦Foo bar", "g~w", "¦fOO bar"),
    ("gUe", "a ¦bc d", "gUe", "a ¦BC d"),
    ("~", "¦abc", "~", "A¦bc"),
    ("3~", "¦abc", "3~", "AB¦C"),
    ("r", "¦abc", "rx", "¦xbc"),
    ("3r", "¦abcd", "3rx", "xx¦xd"),
    ("r with too big a count does nothing", "¦ab", "3rx", "¦ab"),
    ("r Enter splits the line", "a¦ b", "r<CR>", "a\n¦b"),
    ("J", "¦a\n  b", "J", "a¦ b"),
    ("3J", "¦a\nb\nc", "3J", "a b¦ c"),
    ("gJ", "¦a\n  b", "gJ", "a¦  b"),
    ("J before )", "¦foo(\n)", "J", "foo(¦)"),
    ("<C-a>", "x ¦9 y", "<C-a>", "x 1¦0 y"),
    ("<C-x> to a negative", "¦x 1", "3<C-x>", "x -¦2"),
    (
        "<C-a> finds the number after the cursor",
        "¦abc 41",
        "<C-a>",
        "abc 4¦2",
    ),
    ("gcc comments the line", "  ¦x = 1", "gcc", "  ¦# x = 1"),
    ("gcc uncomments", "  ¦# x = 1", "gcc", "  ¦x = 1"),
    ("gcj", "¦a\nb\nc", "gcj", "¦# a\n# b\nc"),
];

const INSERT: &[Case] = &[
    ("i", "a¦c", "ib<Esc>", "a¦bc"),
    ("a", "¦ac", "ab<Esc>", "a¦bc"),
    ("a on an empty line", "¦", "ax<Esc>", "¦x"),
    ("A", "¦ab", "Acd<Esc>", "abc¦d"),
    ("I", "  a¦b", "Ix<Esc>", "  ¦xab"),
    ("gI", "  a¦b", "gIx<Esc>", "¦x  ab"),
    ("o", "¦a\nb", "ox<Esc>", "a\n¦x\nb"),
    ("O", "a\n¦b", "Ox<Esc>", "a\n¦x\nb"),
    ("o keeps the indent", "  ¦a", "ob<Esc>", "  a\n  ¦b"),
    ("3ia", "¦", "3ia<Esc>", "aa¦a"),
    ("2ifoo", "¦x", "2iab<Esc>", "aba¦bx"),
    ("3o", "¦a", "3ob<Esc>", "a\nb\nb\n¦b"),
    ("Backspace", "¦", "iab<BS>c<Esc>", "a¦c"),
    ("<C-h>", "¦", "iab<C-h>c<Esc>", "a¦c"),
    ("<C-w>", "¦", "ifoo bar<C-w>x<Esc>", "foo ¦x"),
    (
        "<C-u> deletes what was typed",
        "¦x",
        "Afoo<C-u>y<Esc>",
        "x¦y",
    ),
    ("<C-r> puts a register", "¦ab", "yiwA<C-r>\"<Esc>", "aba¦b"),
    ("<C-r>a", "¦ab", "\"ayiwA-<C-r>a<Esc>", "ab-a¦b"),
    ("<C-o> runs one command", "¦ab", "A<C-o>0X<Esc>", "¦Xab"),
    ("<C-t> indents", "¦a", "i<C-t><Esc>", " ¦ a"),
    ("<C-d> outdents", "    ¦a", "A<C-d><Esc>", "  ¦a"),
    ("R", "¦abc", "Rxy<Esc>", "x¦yc"),
    ("R past the end", "¦a", "Rxyz<Esc>", "xy¦z"),
    ("R Backspace puts back", "¦abc", "Rxy<BS><BS><Esc>", "¦abc"),
    ("Esc at the line start stays", "¦a", "i<Esc>", "¦a"),
    ("Esc steps back", "a¦b", "i<Esc>", "¦ab"),
    ("<C-[> leaves insert", "¦a", "ix<C-[>", "¦xa"),
    ("Enter keeps the indent", "  ¦a", "A<CR>b<Esc>", "  a\n  ¦b"),
    ("Tab inserts spaces", "¦", "i<Tab>x<Esc>", "  ¦x"),
    ("left arrow in insert", "¦ab", "A<Left>x<Esc>", "a¦xb"),
    ("insert stays insert", "¦a", "ix", "x¦a <INSERT>"),
    (
        "gi inserts where insert stopped",
        "¦a\nb",
        "Ax<Esc>jgiy<Esc>",
        "ax¦y\nb",
    ),
];

const DOT: &[Case] = &[
    ("dw.", "¦a b c d", "dw.", "¦c d"),
    ("dd.", "¦a\nb\nc", "dd.", "¦c"),
    ("x.", "¦abc", "x.", "¦c"),
    ("2x. keeps the count", "¦abcdefg", "2x.", "¦efg"),
    ("2x3. takes the new count", "¦abcdefg", "2x3.", "¦fg"),
    ("cw.", "¦a b", "cwx<Esc>w.", "x ¦x"),
    ("ciw.", "¦foo bar", "ciwx<Esc>w.", "x ¦x"),
    ("A.", "¦a\nb", "A;<Esc>j.", "a;\nb¦;"),
    ("o.", "¦a", "ob<Esc>.", "a\nb\n¦b"),
    ("i.", "¦a", "ix<Esc>.", "¦xxa"),
    ("a.", "¦a", "ab<Esc>.", "ab¦b"),
    ("2ix.", "¦", "2ix<Esc>.", "xx¦xx"),
    ("cc.", "¦a\nb", "ccx<Esc>j.", "x\n¦x"),
    ("C.", "a¦b\ncd", "Cx<Esc>j.", "ax\nc¦x"),
    ("s.", "¦abc", "sx<Esc>l.", "x¦xc"),
    (">>.", "¦a", ">>.", "    ¦a"),
    ("<<.", "      ¦a", "<<.", "  ¦a"),
    ("gUiw.", "¦ab cd", "gUiww.", "AB ¦CD"),
    ("guu.", "¦AB\nCD", "guuj.", "ab\n¦cd"),
    ("~.", "¦abc", "~.", "AB¦c"),
    ("r.", "¦abc", "rxl.", "x¦xc"),
    ("df,.", "¦a,b,c", "df,.", "¦c"),
    ("dt,.", "¦ab,cd,e", "dt,l.", ",¦,e"),
    ("J.", "¦a\nb\nc", "J.", "a b¦ c"),
    ("p.", "¦a", "ylp.", "aa¦a"),
    ("dap.", "¦a\n\nb\n\nc", "dap.", "¦c"),
    ("di(.", "f(¦a) g(b)", "di(f(l.", "f() g(¦)"),
    ("ci\".", "\"¦a\" \"b\"", "ci\"x<Esc>3l.", "\"x\" \"¦x\""),
    ("<C-a>.", "¦1", "<C-a>.", "¦3"),
    ("vd.", "¦abcdef", "vld.", "¦ef"),
    ("Vj>.", "¦a\nb", "Vj>.", "    ¦a\n    b"),
    ("R.", "¦abcd", "Rxy<Esc>l.", "xyx¦y"),
    ("gcc.", "¦a\nb", "gccj.", "# a\n¦# b"),
    ("d/x<CR>.", "¦a x b x c", "d/x<CR>l.", "x¦x c"),
    ("<C-v>I.", "¦ab\ncd", "<C-v>jIX<Esc>l.", "X¦Xab\nXXcd"),
    (
        "cw with a count, then .",
        "¦a b c d e",
        "c2wx<Esc>w.",
        "x ¦x e",
    ),
];

const OBJECTS: &[Case] = &[
    ("diw", "foo b¦ar baz", "diw", "foo ¦ baz"),
    ("daw", "foo b¦ar baz", "daw", "foo ¦baz"),
    (
        "daw at the end takes the space before",
        "foo b¦ar",
        "daw",
        "fo¦o",
    ),
    ("diw on spaces", "a ¦  b", "diw", "a¦b"),
    ("d2aw", "¦a b c", "d2aw", "¦c"),
    ("diW", "a foo.b¦ar b", "diW", "a ¦ b"),
    ("daW", "a foo.b¦ar b", "daW", "a ¦b"),
    ("diw with ? in Elixir", "x = vali¦d?(y)", "diw", "x = ¦(y)"),
    ("di(", "f(a, ¦b)", "di(", "f(¦)"),
    ("da(", "f(a, ¦b)", "da(", "¦f"),
    ("dib", "f(a, ¦b)", "dib", "f(¦)"),
    ("di( on the paren", "f¦(a)", "di(", "f(¦)"),
    ("ci{", "%{a: ¦1}", "ci{x<Esc>", "%{¦x}"),
    ("di[", "[1, ¦2]", "di[", "[¦]"),
    ("di<", "<a ¦b>", "di<", "<¦>"),
    (
        "di( over lines is linewise",
        "f(\n  ¦a,\n  b\n)",
        "di(",
        "f(\n¦)",
    ),
    (
        "ci( takes the innermost",
        "f(g(¦x))",
        "ci(y<Esc>",
        "f(g(¦y))",
    ),
    ("2di(", "f(g(¦x))", "2di(", "f(¦)"),
    ("di\"", "s = \"he¦llo\"", "di\"", "s = \"¦\""),
    (
        "da\" takes the space after",
        "s = \"he¦llo\" x",
        "da\"",
        "s = ¦x",
    ),
    ("di'", "'a¦b'", "di'", "'¦'"),
    (
        "ci\" finds the string after the cursor",
        "¦x = \"ab\"",
        "ci\"z<Esc>",
        "x = \"¦z\"",
    ),
    ("di` ", "`a¦b`", "di`", "`¦`"),
    ("di\" skips escaped quotes", "\"a\\\"¦b\"", "di\"", "\"¦\""),
    ("dit", "<a>he¦llo</a>", "dit", "<a>¦</a>"),
    ("dat", "x <a>h¦i</a> y", "dat", "x ¦ y"),
    ("dit nested", "<a><b>¦x</b></a>", "2dit", "<a>¦</a>"),
    ("dip", "¦a\nb\n\nc", "dip", "¦\nc"),
    ("dap", "¦a\nb\n\nc", "dap", "¦c"),
    ("vi( selects", "f(a¦b)", "vi(", "f(a¦b) <VISUAL>"),
    ("vi(d", "f(a¦b)", "vi(d", "f(¦)"),
    ("viwd", "¦foo bar", "viwd", "¦ bar"),
    ("yi( P", "f(¦ab)", "yi(P", "f(a¦bab)"),
];

const ELIXIR_SRC: &str = "defmodule A do\n  def f do\n    ¦:ok\n  end\n\n  def g, do: 1\nend";

const ELIXIR: &[Case] = &[
    (
        "dae deletes the def",
        ELIXIR_SRC,
        "dae",
        "defmodule A do\n¦\n  def g, do: 1\nend",
    ),
    (
        "die deletes the body",
        ELIXIR_SRC,
        "die",
        "defmodule A do\n  def f do\n  ¦end\n\n  def g, do: 1\nend",
    ),
    ("2dae deletes the module", ELIXIR_SRC, "2dae", "¦"),
    (
        "cie changes the body",
        "def f do\n  ¦:ok\nend",
        "cie:error<Esc>",
        "def f do\n  :erro¦r\nend",
    ),
    (
        "vae selects the def",
        ELIXIR_SRC,
        "vaed",
        "defmodule A do\n¦\n  def g, do: 1\nend",
    ),
    ("vaeae grows to the module", ELIXIR_SRC, "vaeaed", "¦"),
    (
        "yae p",
        "¦def f do\n  1\nend",
        "yaeGp",
        "def f do\n  1\nend\n¦def f do\n  1\nend",
    ),
    ("dae on an fn", "x = fn a -> ¦a end", "dae", "x =¦ "),
    (
        "die on a one-line fn",
        "x = fn a -> ¦a end",
        "die",
        "x = fn ¦ end",
    ),
    (
        "dae on case",
        "def f do\n  case x do\n    ¦1 -> :a\n  end\nend",
        "dae",
        "def f do\n¦end",
    ),
    (
        "dae from the def line",
        "¦def f do\n  1\nend\nx",
        "dae",
        "¦x",
    ),
    (
        "dae skips do: one-liners",
        "def m do\n  def g, do: ¦1\nend",
        "dae",
        "¦",
    ),
    (
        "dae ignores end in strings",
        "def f do\n  ¦\"end\"\nend\nx",
        "dae",
        "¦x",
    ),
    (
        "o after do indents",
        "def f d¦o\nend",
        "ox<Esc>",
        "def f do\n  ¦x\nend",
    ),
    (
        "Enter after do indents",
        "  def f d¦o",
        "A<CR>x<Esc>",
        "  def f do\n    ¦x",
    ),
    (
        "o after -> indents",
        "case x do\n  1 -¦>",
        "o:a<Esc>",
        "case x do\n  1 ->\n    :¦a",
    ),
];

const ELIXIR_TREE_ONLY: &[Case] = &[
    (
        "% on do jumps to end",
        "def f ¦do\n  1\nend",
        "%",
        "def f do\n  1\n¦end",
    ),
    (
        "% on end jumps to do",
        "def f do\n  1\n¦end",
        "%",
        "def f ¦do\n  1\nend",
    ),
    (
        "d% over do…end",
        "x = 1\ndef f ¦do\n  1\nend",
        "d%",
        "x = 1\ndef f¦ ",
    ),
];

const VISUAL: &[Case] = &[
    ("v then d", "¦abcd", "vlld", "¦d"),
    ("v o swaps ends", "a¦bcd", "vllohd", "¦"),
    ("V d", "a\n¦b\nc", "Vd", "a\n¦c"),
    ("Vj d", "¦a\nb\nc", "Vjd", "¦c"),
    ("v y p", "¦ab", "vly$p", "aba¦b"),
    ("v p replaces", "¦foo bar", "yiwwviwp", "foo fo¦o"),
    (
        "multi: v p then p puts the replaced text",
        "¦foo bar",
        "yiwwviwp0viwp",
        "ba¦r foo",
    ),
    ("v ~", "¦ab", "vl~", "¦AB"),
    ("v U", "¦ab", "vlU", "¦AB"),
    ("v u", "¦AB", "vlu", "¦ab"),
    ("V J", "¦a\nb\nc", "VjjJ", "a b¦ c"),
    ("v r", "¦abc", "vlrx", "¦xxc"),
    ("V >", "¦a\nb", "Vj>", "  ¦a\n  b"),
    ("V 2>", "¦a", "V2>", "    ¦a"),
    ("v c", "¦abc", "vlcX<Esc>", "¦Xc"),
    ("V c", "  a\n¦b", "VcX<Esc>", "  a\n¦X"),
    ("gv", "¦abc", "vl<Esc>gvd", "¦c"),
    ("v with a count", "¦abcd", "v2ld", "¦d"),
    ("v $ takes the line break", "a¦bc\nd", "v$d", "a¦d"),
    ("v iw extends", "¦foo bar baz", "viwiwiwd", "¦ baz"),
    ("V y keeps lines", "¦a\nb", "Vyjp", "a\nb\n¦a"),
    ("v x", "¦abc", "vlx", "¦c"),
    ("V x", "¦a\nb", "Vx", "¦b"),
    ("v D deletes lines", "a¦b\nc", "vD", "¦c"),
    ("v I", "a¦bc", "vlIX<Esc>", "a¦Xbc"),
    ("v A", "a¦bc", "vlAX<Esc>", "abc¦X"),
    ("v gc", "¦a\nb", "Vjgc", "¦# a\n# b"),
    ("v :s", "a\n¦a\na", "Vj:s/a/b/<CR>", "a\nb\n¦b"),
    ("v / extends", "¦ab xy", "v/x<CR>d", "¦y"),
    ("v then Esc", "¦abc", "vl<Esc>", "a¦bc"),
    ("v vs V switch", "¦ab\ncd", "vVd", "¦cd"),
    ("block d", "¦abc\ndef\nghi", "<C-v>jld", "¦c\nf\nghi"),
    ("block I", "¦abc\ndef", "<C-v>jIX<Esc>", "¦Xabc\nXdef"),
    ("block A", "¦abc\ndef", "<C-v>jAX<Esc>", "a¦Xbc\ndXef"),
    ("block $A", "¦ab\nc", "<C-v>j$AX<Esc>", "ab¦X\ncX"),
    (
        "block A pads short lines",
        "¦abc\nd\nabc",
        "<C-v>jjlAX<Esc>",
        "ab¦Xc\nd X\nabXc",
    ),
    ("block c", "¦abc\ndef", "<C-v>jlcX<Esc>", "¦Xc\nXf"),
    ("block r", "¦ab\ncd", "<C-v>jlrx", "¦xx\nxx"),
    ("block y p", "¦ab\ncd", "<C-v>jy$p", "ab¦a\ncdc"),
    ("block o and d", "¦abc\ndef", "<C-v>jlOd", "¦c\nf"),
    ("block U", "¦ab\ncd", "<C-v>jU", "¦Ab\nCd"),
    ("block $ d", "a¦bc\nde\nf", "<C-v>j$d", "¦a\nd\nf"),
];

const UNDO: &[Case] = &[
    ("u undoes a delete", "¦a b", "dwu", "¦a b"),
    ("u undoes an insert", "¦", "ifoo<Esc>u", "¦"),
    ("u undoes cw in one step", "¦a b", "cwxyz<Esc>u", "¦a b"),
    ("<C-r> redoes", "¦a b", "dwu<C-r>", "¦b"),
    ("u undoes 3ia in one step", "¦", "3ia<Esc>u", "¦"),
    (
        "u undoes a block insert in one step",
        "¦a\nb",
        "<C-v>jIX<Esc>u",
        "¦a\nb",
    ),
    ("u undoes o in one step", "¦a", "oxyz<Esc>u", "¦a"),
    ("u undoes . in one step", "¦a b c", "cwx<Esc>w.u", "x ¦b c"),
    ("2u", "¦abc", "xxx2u", "¦bc"),
    (
        "u undoes a macro's changes one by one",
        "¦abc",
        "qaxq@au",
        "¦bc",
    ),
];

const EX: &[Case] = &[
    (":3", "¦a\nb\nc", ":3<CR>", "a\nb\n¦c"),
    (":$", "¦a\nb\n  c", ":$<CR>", "a\nb\n  ¦c"),
    (":.+1", "¦a\nb\nc", ":.+1<CR>", "a\n¦b\nc"),
    (":s", "¦foo foo", ":s/foo/bar/<CR>", "¦bar foo"),
    (":s g", "¦foo foo", ":s/foo/bar/g<CR>", "¦bar bar"),
    (":%s", "¦a\na", ":%s/a/b/<CR>", "b\n¦b"),
    (":s &", "¦ab", ":s/a/[&]/<CR>", "¦[a]b"),
    (
        ":s groups",
        "¦foo bar",
        ":s/\\(\\w\\+\\) \\(\\w\\+\\)/\\2 \\1/<CR>",
        "¦bar foo",
    ),
    (":s \\u", "¦foo", ":s/f/\\u&/<CR>", "¦Foo"),
    (":s other delimiter", "¦a/b", ":s#/#-#<CR>", "¦a-b"),
    (":s i flag", "¦A a", ":s/a/x/gI<CR>", "¦A x"),
    ("& repeats :s", "¦a a\na", ":s/a/b/<CR>j&", "b a\n¦b"),
    (
        ":%s with an empty pattern uses the search",
        "¦x y x",
        "/x<CR>:%s//z/g<CR>",
        "¦z y z",
    ),
    (":d", "¦a\nb", ":d<CR>", "¦b"),
    (":2,3d", "¦a\nb\nc\nd", ":2,3d<CR>", "a\n¦d"),
    (":m$", "¦a\nb\nc", ":m$<CR>", "b\nc\n¦a"),
    (":m0", "a\nb\n¦c", ":m0<CR>", "¦c\na\nb"),
    (":m+1", "¦a\nb\nc", ":m+1<CR>", "b\n¦a\nc"),
    (":t.", "¦a\nb", ":t.<CR>", "a\n¦a\nb"),
    (":>", "¦a", ":><CR>", "  ¦a"),
    (":j", "¦a\nb", ":j<CR>", "a¦ b"),
    (":y then p", "¦a\nb", ":y<CR>jp", "a\nb\n¦a"),
    (":set sw=4", "¦a", ":set sw=4<CR>>>", "    ¦a"),
    (":'a,'bd", "¦a\nb\nc\nd", "maj:'a,.d<CR>", "¦c\nd"),
    (
        ": history with Up",
        "¦a\nb\nc",
        ":2<CR>:<Up><CR>",
        "a\n¦b\nc",
    ),
    (": Esc does nothing", "¦a\nb", ":2<Esc>", "¦a\nb"),
    (": Backspace", "¦a\nb\nc", ":23<BS><CR>", "a\n¦b\nc"),
    ("@: repeats", "¦a\nb\nc", ":d<CR>@:", "¦c"),
];

const MACROS: &[Case] = &[
    ("q and @", "¦a\nb\nc", "qaA;<Esc>jq@a@@", "a;\nb;\nc¦;"),
    ("3@a", "¦1\n2\n3\n4", "qaA.<Esc>jq3@a", "1.\n2.\n3.\n4¦."),
    ("a macro with a count inside", "¦a b c d", "qadwq2@a", "¦d"),
    (
        "a macro with a search",
        "¦x a x a",
        "qa/a<CR>rbq@a",
        "x b x ¦b",
    ),
    ("a macro that inserts", "¦a\nb", "qaIx<Esc>jq@a", "xa\n¦xb"),
    (
        "marks move with edits",
        "a\n¦b",
        "mbggOx<Esc>'b",
        "x\na\n¦b",
    ),
    (
        "mark in a deleted line goes away",
        "¦a\nb\nc",
        "jmakdd'a",
        "¦b\nc",
    ),
];

#[test]
fn motions() {
    run_cases(MOTIONS, &plain);
}

#[test]
fn operators() {
    run_cases(OPERATORS, &plain);
}

#[test]
fn insert_mode() {
    run_cases(INSERT, &plain);
}

#[test]
fn dot_repeat() {
    run_cases(DOT, &plain);
}

#[test]
fn text_objects() {
    run_cases(OBJECTS, &|s| s.elixir(false));
}

#[test]
fn elixir_blocks_by_keywords() {
    run_cases(ELIXIR, &|s| s.elixir(false));
}

#[test]
fn elixir_blocks_by_tree_sitter() {
    run_cases(ELIXIR, &|s| s.elixir(true));
    run_cases(ELIXIR_TREE_ONLY, &|s| s.elixir(true));
}

#[test]
fn visual_mode() {
    run_cases(VISUAL, &plain);
}

#[test]
fn undo_steps() {
    run_cases(UNDO, &plain);
}

#[test]
fn ex_commands() {
    run_cases(EX, &plain);
}

#[test]
fn macros_and_marks() {
    run_cases(MACROS, &plain);
}

/// The insert-mode cases again with the editor typing (as in the app), where the engine
/// sees only Esc and its own keys.
#[test]
fn native_typing() {
    // Enter, Tab and the arrows are the editor's own there (its indent and completion).
    let editor_keys = [
        "Enter keeps the indent",
        "Tab inserts spaces",
        "left arrow in insert",
    ];
    let insert: Vec<Case> = INSERT
        .iter()
        .filter(|c| !editor_keys.contains(&c.0))
        .copied()
        .collect();
    run_cases(&insert, &Sim::native);
    run_cases(DOT, &Sim::native);
    run_cases(UNDO, &Sim::native);
    run_cases(MACROS, &Sim::native);
}

/// Counts: the suite has the 150+ cases the ticket asks for.
#[test]
fn case_count() {
    let n = [
        MOTIONS,
        OPERATORS,
        INSERT,
        DOT,
        OBJECTS,
        ELIXIR,
        ELIXIR_TREE_ONLY,
        VISUAL,
        UNDO,
        EX,
        MACROS,
    ]
    .iter()
    .map(|c| c.len())
    .sum::<usize>();
    assert!(n >= 150, "{n} cases");
}

/// Dot-repeat of each operator with each motion family: `{op}{motion}` then `.` on a fresh
/// copy gives the same as typing the command twice.
#[test]
fn dot_repeat_matrix() {
    let ops = ["d", "c", "y", ">", "<", "gU", "gu", "g~", "gc"];
    let motions = [
        "w", "e", "b", "$", "0", "j", "k", "fx", "tx", "iw", "aw", "i(", "a\"", "ip", "}", "G",
        "l", "h",
    ];
    let text = "a(b) \"q\" x\n  foo bar x\n\nbaz qux x\nlast line";
    let mut failures = Vec::new();
    let mut n = 0;
    for op in ops {
        for m in motions {
            n += 1;
            let ins = if op == "c" { "Z<Esc>" } else { "" };
            let start = format!("¦{text}");
            let start = start.replacen("¦", "", 1);
            let at = text.find("foo").unwrap();
            let mut before = start.clone();
            before.insert(at, CUR);
            let keys_once = format!("{op}{m}{ins}");
            // Twice by hand, the second from where the first left the cursor.
            let mut twice = Sim::new(&before);
            twice.keys(&keys_once);
            twice.keys(&keys_once);
            let mut dot = Sim::new(&before);
            dot.keys(&keys_once);
            let steps_after_one = dot.undo.len();
            let after_one = dot.state();
            dot.keys(".");
            // A yank is not a change: `.` does nothing.
            let want = if op == "y" { after_one } else { twice.state() };
            if dot.state() != want {
                failures.push(format!(
                    "{keys_once} then .: {:?}, want {want:?}",
                    dot.state()
                ));
            }
            if op != "y" && dot.text != text && steps_after_one > 1 {
                failures.push(format!("{keys_once}: {steps_after_one} undo steps"));
            }
            if dot.failed_collapses > 0 {
                failures.push(format!("{keys_once}: a collapse failed"));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {n} failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn ide_actions_and_leader() {
    let mut s = Sim::new("¦x");
    s.keys("gdgrK]d[d<Space>ff<Space>ca<Space>cr");
    assert_eq!(
        s.actions,
        [
            "GoToDefinition",
            "FindReferences",
            "ShowHover",
            "NextDiagnostic",
            "PreviousDiagnostic",
            "QuickOpen",
            "RefactorThis",
            "RenameSymbol"
        ]
    );
    assert_eq!(s.state(), "¦x");
}

#[test]
fn ex_effects() {
    let mut s = Sim::new("¦x");
    s.keys(":w<CR>:wq<CR>:x<CR>:q<CR>:q!<CR>:qa<CR>:e lib/app.ex<CR>:wa<CR>ZZ");
    assert_eq!(
        s.ex,
        [
            ExEffect::Save,
            ExEffect::SaveClose { if_changed: false },
            ExEffect::SaveClose { if_changed: true },
            ExEffect::Close { force: false },
            ExEffect::Close { force: true },
            ExEffect::Quit { force: false },
            ExEffect::Open("lib/app.ex".into()),
            ExEffect::SaveAll,
            ExEffect::SaveClose { if_changed: true },
        ]
    );
    let mut d = Sim::new("¦x");
    d.dirty = true;
    d.keys(":q<CR>");
    assert!(d.ex.is_empty());
    assert!(d.errors[0].starts_with("E37"), "{:?}", d.errors);
    let mut e = Sim::new("¦x");
    e.keys(":frob<CR>");
    assert_eq!(e.errors.len(), 1);
    assert_eq!(e.vim.mode(), Mode::Normal);
}

#[test]
fn cmdline_completion() {
    let mut s = Sim::new("¦x");
    s.keys(":e lib/app<Tab>");
    assert_eq!(s.vim.status().cmdline, Some((':', "e lib/app.ex".into())));
    s.keys("<Tab>");
    assert_eq!(
        s.vim.status().cmdline,
        Some((':', "e lib/app_web.ex".into()))
    );
    s.keys("<Esc>:noh<Tab>");
    assert_eq!(s.vim.status().cmdline, Some((':', "nohlsearch".into())));
    s.keys("<CR>");
    assert_eq!(s.vim.mode(), Mode::Normal);
}

#[test]
fn substitute_preview_counts_matches() {
    let mut s = Sim::new("¦a a\na");
    s.keys(":%s/a");
    assert_eq!(s.messages.last().map(String::as_str), Some("3 matches"));
    s.keys("<Esc>");
    assert_eq!(s.text.to_string(), "a a\na");
}

#[test]
fn status_shows_mode_pending_keys_and_recording() {
    let mut s = Sim::new("¦abc");
    assert_eq!(s.vim.status().mode, "NORMAL");
    s.keys("2d");
    assert_eq!(s.vim.status().showcmd, "2d");
    s.keys("<Esc>qa");
    assert_eq!(s.vim.status().recording, Some('a'));
    s.keys("vl");
    assert_eq!(s.vim.status().mode, "VISUAL");
    s.keys("<Esc>i");
    assert_eq!(s.vim.status().mode, "INSERT");
    s.keys("<C-o>");
    assert_eq!(s.vim.status().mode, "(INSERT)");
}

#[test]
fn user_mappings() {
    // `imap jk <Esc>`: jk leaves insert mode; j alone types j after the timeout.
    let mut s = Sim::new("¦").map(&["imap jk <Esc>"]);
    s.keys("ixjk");
    assert_eq!(s.state(), "¦x");
    s.keys("aj");
    assert!(s.vim.needs_timeout());
    s.vim.timeout();
    s.run();
    s.keys("<Esc>");
    assert_eq!(s.state(), "x¦j");
    // `jx` is not the mapping: both type.
    let mut s = Sim::new("¦").map(&["imap jk <Esc>"]);
    s.keys("ijx<Esc>");
    assert_eq!(s.state(), "j¦x");
    // Normal-mode keys, recursive and not, and an action.
    let mut s = Sim::new("¦a b c").map(&["let mapleader = \",\"", "nnoremap <leader>w dw"]);
    s.keys(",w");
    assert_eq!(s.state(), "¦b c");
    let mut s = Sim::new("¦a b c").map(&["nnoremap <leader>w dw", "nmap Q <leader>w"]);
    s.keys("Q<C-p>");
    assert_eq!(s.state(), "¦b c");
    let mut s = Sim::new("¦a").map(&["nmap <C-p> GoToFile"]);
    s.keys("<C-p>");
    assert_eq!(s.actions, ["GoToFile"]);
    // Recursion stops.
    let mut s = Sim::new("¦a").map(&["nmap x y", "nmap y x"]);
    s.keys("x");
    assert!(
        s.errors.iter().any(|e| e.starts_with("E223")),
        "{:?}",
        s.errors
    );
    // The leader waits (no timeout) when nothing shorter is mapped.
    let mut s = Sim::new("¦a");
    s.keys("<Space>f");
    assert!(!s.vim.needs_timeout());
    assert_eq!(s.vim.status().showcmd, "<Space>f");
    s.keys("f");
    assert_eq!(s.actions, ["QuickOpen"]);
}

#[test]
fn completion_menu_keys() {
    let mut s = Sim::new("¦").native();
    s.keys("i<C-n><C-p>");
    assert_eq!(s.completion, [1, -1]);
}

#[test]
fn native_passthrough_types_without_the_engine() {
    let mut s = Sim::new("¦").native();
    s.keys("i");
    assert!(s.vim.passthrough(Key::ch('x'), &s.text));
    assert!(!s.vim.passthrough(Key::ESC, &s.text));
    assert!(!s.vim.passthrough(Key::ctrl('w'), &s.text));
    // Normal mode never passes keys through.
    s.keys("<Esc>");
    assert!(!s.vim.passthrough(Key::ch('x'), &s.text));
}

#[test]
fn clipboard_is_the_unnamed_register() {
    let mut s = Sim::new("¦foo bar");
    s.keys("yiw");
    assert_eq!(s.clip.borrow().as_deref(), Some("foo"));
    // Something else put on the clipboard is what p puts.
    *s.clip.borrow_mut() = Some("XY".into());
    s.keys("P");
    assert_eq!(s.state(), "X¦Yfoo bar");
    // A yanked line keeps its kind through the clipboard.
    let mut s = Sim::new("¦a\nb");
    s.keys("yyjp");
    assert_eq!(s.state(), "a\nb\n¦a");
}

#[test]
fn scroll_commands_move_the_cursor() {
    let text: String = (0..60).map(|i| format!("l{i}\n")).collect();
    let mut s = Sim::new(&format!("¦{text}"));
    s.keys("<C-d>");
    assert_eq!(s.vim.cursor(), text.find("l10").unwrap());
    s.keys("<C-f>");
    assert_eq!(s.vim.cursor(), text.find("l30").unwrap());
    s.keys("<C-u>");
    assert_eq!(s.vim.cursor(), text.find("l20").unwrap());
    s.keys("<C-b>");
    assert_eq!(s.vim.cursor(), text.find("l0").unwrap());
}

#[test]
fn ide_chords_are_not_taken() {
    // Alt+Enter (Apply Suggested Fix), Ctrl+S, Ctrl+Shift+P, Cmd chords and F-keys stay the
    // IDE's in normal and visual mode, and pass through in insert mode.
    let alt_enter = Key {
        alt: true,
        ..Key::special(keys::Code::Enter)
    };
    let ctrl_s = Key::ctrl('s');
    let palette = Key::ctrl('P');
    let cmd_p = Key {
        cmd: true,
        ..Key::ch('p')
    };
    let f8 = Key::special(keys::Code::F(8));
    let mut s = Sim::new("¦ab").native();
    for k in [alt_enter, ctrl_s, palette, cmd_p, f8] {
        assert!(!s.vim.wants(k), "normal mode took {k}");
    }
    s.keys("v");
    for k in [alt_enter, ctrl_s, cmd_p] {
        assert!(!s.vim.wants(k), "visual mode took {k}");
    }
    s.keys("<Esc>i");
    for k in [alt_enter, ctrl_s, palette, cmd_p, f8] {
        assert!(s.vim.passthrough(k, &s.text), "insert mode took {k}");
    }
    // The keys Vim does use.
    s.keys("<Esc>");
    for k in [Key::ctrl('d'), Key::ctrl('r'), Key::ctrl('v'), Key::ch('?')] {
        assert!(s.vim.wants(k), "normal mode left {k}");
    }
}

#[test]
fn splits_and_window_commands_go_to_the_ide() {
    let mut s = Sim::new("¦x");
    s.keys(":vsp<CR>:sp lib/a.ex<CR><C-w>v<C-w>l<C-w>q");
    assert_eq!(
        s.ex,
        [
            ExEffect::Split {
                vertical: true,
                path: None
            },
            ExEffect::Split {
                vertical: false,
                path: Some("lib/a.ex".into())
            },
            ExEffect::Split {
                vertical: true,
                path: None
            },
            ExEffect::Window('l'),
            ExEffect::Window('q'),
        ]
    );
}

#[test]
fn unknown_keys_go_to_the_ide() {
    let mut s = Sim::new("¦a");
    let f5 = Key::special(keys::Code::F(5));
    s.press(f5);
    s.keys("<Esc>");
    assert_eq!(s.natives, [f5, Key::ESC]);
}

/// VIM-05 and ZED-10 (ADR 1112): in a CRLF file each command does what it does in an LF
/// file, with every `\n` a `\r\n`: no line ends in a bare `\n`, no `\r` is left inside a
/// line, and the caret is on the same character. Each case runs on the LF text and on the
/// CRLF one, and the two results must match.
#[test]
fn crlf_files_keep_their_line_endings() {
    let cases: &[(&str, &str, &str)] = &[
        ("o", "a¦bc\ndef\n", "oX<Esc>"),
        ("o in insert", "a¦bc\ndef\n", "oX"),
        ("O", "abc\nd¦ef\n", "OX<Esc>"),
        ("o on a last line without a break", "abc\nd¦ef", "oX<Esc>"),
        ("J", "a¦bc\n  def\nghi\n", "J"),
        ("3J", "a¦bc\ndef\nghi\njkl\n", "3J"),
        ("gJ", "a¦bc\n  def\n", "gJ"),
        ("$", "a¦bc\ndef\n", "$"),
        ("$x", "a¦bc\ndef\n", "$x"),
        ("A", "a¦bc\ndef\n", "A!<Esc>"),
        ("x at a line's end", "ab¦c\ndef\n", "x"),
        ("x on the last character twice", "ab¦c\ndef\n", "xx"),
        ("dd", "abc\nd¦ef\nghi\n", "dd"),
        ("ddp", "a¦bc\ndef\nghi\n", "ddp"),
        ("yyp", "a¦bc\ndef\n", "yyp"),
        ("yyP", "abc\nd¦ef\n", "yyP"),
        ("dj then P", "a¦bc\ndef\nghi\n", "djP"),
        ("cc", "abc\n  d¦ef\nghi\n", "ccX<Esc>"),
        ("C", "a¦bc\ndef\n", "CX<Esc>"),
        ("D", "a¦bc\ndef\n", "D"),
        (">>", "a¦bc\ndef\n", ">>"),
        ("Vj>", "a¦bc\ndef\nghi\n", "Vj>"),
        (":s/$/;/", "a¦bc\ndef\n", ":s/$/;/<CR>"),
        (":%s/$/;/", "a¦bc\ndef\n", ":%s/$/;/<CR>"),
        ("Enter in insert", "ab¦c\ndef\n", "i<CR>X<Esc>"),
        ("w crosses the line break", "ab¦c\ndef\n", "w"),
        ("e", "a¦bc\ndef\n", "ee"),
        ("j keeps the column", "ab¦cd\nefgh\n", "j"),
        ("$ then j", "a¦bc\ndefgh\n", "$j"),
        ("diw on the last word", "abc d¦ef\nx\n", "diw"),
        ("o then u", "a¦bc\ndef\n", "oX<Esc>u"),
        ("o, ., u", "a¦bc\ndef\n", "oX<Esc>.u"),
        ("l stops at the line's end", "a¦bc\ndef\n", "lll"),
        ("h after j", "abc\n¦def\n", "kh"),
        ("space wraps", "ab¦c\ndef\n", "<Space>"),
        ("backspace wraps", "abc\n¦def\n", "<BS>"),
        ("} over a blank line", "a¦bc\n\ndef\n", "}"),
        ("di( over lines", "f(\n  a¦,\n  b\n)\n", "di("),
        ("p of a linewise register at the end", "abc\nd¦ef", "yyjp"),
        ("ci\"", "x = \"a¦b\"\ny\n", "ci\"Z<Esc>"),
        ("r<CR>", "ab¦c\ndef\n", "r<CR>"),
        ("~ to the end", "a¦bc\ndef\n", "v$~"),
    ];
    let mut failures = Vec::new();
    for native in [false, true] {
        for (name, before, keys) in cases {
            let setup = |s: Sim| if native { s.native() } else { s };
            let mut lf = setup(Sim::new(before));
            lf.keys(keys);
            let want = lf.state().replace('\n', "\r\n");
            let mut crlf = setup(Sim::new(&before.replace('\n', "\r\n"))).crlf();
            crlf.keys(keys);
            let got = crlf.state();
            let text = crlf.text.to_string();
            let bare = text
                .match_indices('\n')
                .any(|(i, _)| i == 0 || text.as_bytes()[i - 1] != b'\r');
            let mid = text
                .match_indices('\r')
                .any(|(i, _)| text.as_bytes().get(i + 1) != Some(&b'\n'));
            if got != want || bare || mid {
                failures.push(format!(
                    "{name} (native {native}): {keys:?}\n    want {want:?}\n    got  {got:?}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} CRLF cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Hardening batch K2 (ADRs 1130-1139).
mod k2;

/// Hardening batch R (ADRs 1190-1199).
mod hr;

/// Hardening batch U (ADRs 1220-1229).
mod hu;

/// Hardening batch Z (ADRs 1270-1279).
mod hz;

/// Hardening batch AB (ADRs 1290-1299).
mod hab;

/// Hardening batch AE (ADRs 1320-1329).
mod hae;

/// Hardening batch AH (ADRs 1350-1359).
mod hah;

/// Hardening batch AL (ADRs 1390-1399).
mod hal;

/// Hardening batch AO (ADRs 1420-1429).
mod hao;
