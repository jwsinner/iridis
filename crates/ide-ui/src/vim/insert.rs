//! Insert and replace mode (ADR 0672). The editor types ordinary keys itself (with its
//! completion and auto-pairs); the engine handles Esc, the `<C-…>` keys Vim gives a meaning,
//! and typing replayed keys. At Esc the session's text becomes an [`InsertRecord`] for `.`,
//! a count's copies and a block insert's other lines go in, and the change collapses into
//! one undo step.

use ide_doc::Rope;

use super::engine::{
    BlockInsert, CtrlOEnd, Ctx, Dot, Effect, Input, InsertRecord, InsertSession, Mode, Side, Typed,
    Vim,
};
use super::indent;
use super::keys::{Code, Key};
use super::mapping::{Lookup, MapMode};
use super::text::{Class, Text};

/// Internal: apply a `.` replay's insert record (queued when the replay enters insert mode).
pub(super) const APPLY_RECORD: Key = Key::special(Code::F(200));
/// Internal: a `.` replay is over.
pub(super) const DOT_END: Key = Key::special(Code::F(201));
/// Internal: a macro replay puts in the next planned insert's record, as typed when it was
/// recorded, and leaves insert mode (ADR 1131).
pub(super) const MACRO_RECORD: Key = Key::special(Code::F(202));
/// Internal: a running macro or `.` was interrupted; it ends what was in progress as Esc
/// does, then says so (hardening R, ADR 1195).
pub(super) const INTERRUPT: Key = Key::special(Code::F(203));

/// Internal: the keys `<C-o>`'s command queued (a `.`, a macro) have run; the insert starts
/// again after them (hardening AH, ADR 1357).
pub(super) const CTRL_O_END: Key = Key::special(Code::F(204));

/// The `<C-…>` keys insert mode takes from the editor.
const INSERT_CTRL: &str = "orwutdnph[";

/// What changed between the session's start and now, around where typing began.
pub(super) fn record(before: &Rope, after: &Rope, start: usize) -> InsertRecord {
    record_span(before, after, start).0
}

/// [`record`], with where its text now is in `after`.
fn record_span(
    before: &Rope,
    after: &Rope,
    start: usize,
) -> (InsertRecord, std::ops::Range<usize>) {
    // A change that could lie in several places is taken where typing began: `a` typed
    // before `a` is an insertion there, not a change of the `a` after it (hardening Z, ADR
    // 1272).
    let (s, ea, eb) = super::engine::slide_left(
        before,
        after,
        super::engine::diff(before, after),
        |s, _, _| s > start,
    );
    if s == ea && s == eb {
        return (InsertRecord::default(), start..start);
    }
    // `start` is where the session began, which an edit the engine did not make (a format,
    // a reload) can have moved in the current text while `before` is still the text the
    // session began with: keep every offset on a character boundary of the text it indexes,
    // so a slice never panics (the record may then be off, never the buffer).
    let start = before.floor_char_boundary(start.min(before.len()));
    let lo = s.min(start);
    let hi_a = ea.max(start);
    let hi_b = after.floor_char_boundary((eb + (hi_a - ea)).min(after.len()));
    let lo = lo.min(hi_b);
    let tb = Text::new(before);
    let ta = Text::new(after);
    // Counted in clusters, as `apply_record` steps (ADR 1191).
    let rec = InsertRecord {
        back: tb.clusters(lo..start),
        fwd: tb.clusters(start..hi_a),
        text: ta.slice(lo..hi_b),
    };
    (rec, lo..hi_b)
}

/// The text of lines `first..=last` with `text` put in at a block insert's column: the
/// span it replaces and the new text. `skip_first`: the first line has it already.
fn block_lines(
    t: &Text,
    b: BlockInsert,
    text: &str,
    skip_first: bool,
) -> Option<(std::ops::Range<usize>, String)> {
    let first = if skip_first { b.first + 1 } else { b.first };
    let last = b.last.min(t.last_line());
    if first > last {
        return None;
    }
    let span = t.line_start(first)..t.line_end(last);
    let mut out = String::new();
    for l in first..=last {
        if l > first {
            out.push('\n');
        }
        let line = t.line_text(l);
        let len = super::text::str_clusters(&line);
        if b.to_eol {
            out.push_str(&line);
            out.push_str(text);
        } else if len < b.col {
            out.push_str(&line);
            if b.append {
                out.push_str(&" ".repeat(b.col - len));
                out.push_str(text);
            }
        } else {
            let at = super::text::str_at_cluster(&line, b.col);
            out.push_str(&line[..at]);
            out.push_str(text);
            out.push_str(&line[at..]);
        }
    }
    Some((span, out))
}

impl InsertSession {
    /// An edit the engine did not make, while the session runs (ADR 1221). Before the
    /// starting text is taken, the session's start moves with an edit before it. After, an
    /// edit touching what the session changed is its own typing, and changes nothing here:
    /// the starting text and the start stay, so `.` repeats the keys, Backspace past the
    /// start included. An edit clear of it, before or after, is made to the starting text
    /// too, and one before moves the start: the record then holds only what was typed.
    pub(super) fn observed(&mut self, start: usize, old_end: usize, new_end: usize, after: &Rope) {
        let delta = new_end as isize - old_end as isize;
        let Some(base) = &mut self.at_start else {
            if self.start > start && self.start >= old_end {
                self.start = (self.start as isize + delta).max(start as isize) as usize;
            }
            return;
        };
        let new = || {
            let e = new_end.min(after.len());
            after.slice(start.min(e)..e).to_string()
        };
        let edit = |base: &mut Rope, s: usize, e: usize, text: &str| {
            let e = e.min(base.len());
            let s = s.min(e);
            if base.is_char_boundary(s) && base.is_char_boundary(e) {
                base.remove(s..e);
                base.insert(s, text);
                true
            } else {
                false
            }
        };
        let kept = match self.typed.side(start, old_end) {
            Side::Touches => {
                self.typed.take(start, old_end, new_end);
                true
            }
            Side::Before => {
                let ok = edit(base, start, old_end, &new());
                if ok {
                    self.start = (self.start as isize + delta) as usize;
                    self.typed.shift(delta);
                }
                ok
            }
            Side::After => {
                let (s, e) = (self.typed.base(start), self.typed.base(old_end));
                edit(base, s, e, &new())
            }
        };
        if !kept {
            self.restart(after);
        }
    }

    /// The bookkeeping is out of step with the text (never expected): the record starts
    /// again from the text as it is, so `.` repeats only what is typed from here, and no
    /// offset points inside a character.
    pub(super) fn restart(&mut self, now: &Rope) {
        self.start = now.floor_char_boundary(self.start.min(now.len()));
        self.at_start = Some(now.clone());
        self.typed = Typed::at(self.start);
    }
}

/// How many grapheme clusters `text` adds when put in at `at`: its own, less one when its
/// first character joins the cluster before `at` on the line (`e` then U+0301, 👍 then 🏽,
/// 🇩 then 🇪). Replace mode keeps one entry per cluster to put back on Backspace, which
/// takes a whole cluster (hardening Z, ADR 1270). A few bytes read; ASCII after ASCII
/// never joins.
pub(super) fn new_clusters(t: &Text, at: usize, text: &str) -> usize {
    let own = super::text::str_clusters(text);
    let l = t.line_of(at);
    if at <= t.line_start(l) || text.is_empty() {
        return own;
    }
    let p = t.prev(at);
    if text.as_bytes()[0].is_ascii() && at - p == 1 {
        return own;
    }
    let mut joined = t.slice(p..at);
    joined.push_str(text);
    super::text::str_clusters(&joined).saturating_sub(1)
}

/// Where Replace mode's typing of `text` at `at` stops replacing (`:help R`): each cluster
/// but a line break replaces one, from `at` to the line's end; a line break goes in, and the
/// characters typed after it replace those after `at` still, which follow it then (`3Rab`,
/// hardening AH, ADR 1354).
fn replaced_end(t: &Text, at: usize, text: &str) -> usize {
    let mut n = 0;
    let mut pieces = text.split('\n').peekable();
    while let Some(p) = pieces.next() {
        let p = if pieces.peek().is_some() {
            p.strip_suffix('\r').unwrap_or(p)
        } else {
            p
        };
        n += super::text::str_clusters(p);
    }
    let e = t.line_end(t.line_of(at));
    // Past that line's end (on the empty line after the text's last line break) nothing is
    // replaced: never an edit that ends before it starts (hardening AL).
    if at >= e {
        return at;
    }
    let mut hi = at;
    for _ in 0..n {
        if hi >= e {
            break;
        }
        hi = t.next(hi);
    }
    hi
}

/// `'.` after a count's copies, the last of which is `piece` and ends at `end`: where the
/// last copy's last line begins, or its line break when it ends in one (`3ia<CR>`). Vim
/// 9.1's place, as a program (hardening AL, ADR 1394).
fn last_copy_mark(end: usize, piece: &str) -> usize {
    let start = end - piece.len();
    match piece.rfind('\n') {
        Some(i) if i + 1 == piece.len() => {
            let i = if piece[..i].ends_with('\r') { i - 1 } else { i };
            start + i
        }
        Some(i) => start + i + 1,
        None => start,
    }
}

/// An unmodified cursor key in insert mode: it starts a new undo step
/// (`:help ins-special-special`; VIM-13, ADR 1136).
pub(super) fn is_insert_arrow(k: Key) -> bool {
    !k.ctrl
        && !k.alt
        && !k.cmd
        && !k.shift
        && matches!(
            k.code,
            Code::Left | Code::Right | Code::Up | Code::Down | Code::Home | Code::End
        )
}

impl Vim {
    /// Takes the text insert mode began with, once the command's effects are applied.
    pub(super) fn snapshot(&mut self, text: &Rope) {
        if matches!(self.mode, Mode::Insert | Mode::Replace)
            && let Some(s) = &mut self.insert
            && s.at_start.is_none()
        {
            s.at_start = Some(text.clone());
            s.typed = Typed::at(s.start);
        }
    }

    /// The fast path: an insert-mode key the editor types with nothing for Vim to do (no
    /// mapping, not a key insert mode takes). The adapter lets it through untouched, so
    /// typing costs what it costs with Vim off.
    pub fn passthrough(&mut self, key: Key, text: &Rope) -> bool {
        // A key the user typed: a tab switch from here is not `<C-o>`'s (ADRs 1395, 1422).
        self.ctrl_o_wait_over();
        if self.mode != Mode::Insert || !self.queue.is_empty() || !self.held.is_empty() {
            return false;
        }
        let Some(s) = &self.insert else {
            return false;
        };
        // After `<C-o>`'s command the engine starts the insert again at the caret first
        // (ADR 1322).
        if s.ctrl_r || s.restart || key.is_escape() || is_insert_arrow(key) {
            return false;
        }
        if key.ctrl
            && !key.alt
            && !key.cmd
            && matches!(key.code, Code::Char(c) if INSERT_CTRL.contains(c) && !self.ide_ctrl.contains(&c))
        {
            return false;
        }
        if self.mappings.any(MapMode::Insert)
            && !matches!(self.mappings.lookup(MapMode::Insert, &[key]), Lookup::None)
        {
            return false;
        }
        self.snapshot(text);
        if let Some((_, keys)) = &mut self.recording {
            keys.push(key);
        }
        true
    }

    /// `<C-o>`'s command queued keys at the front of the queue (`.`, `@a`), the next `n` of
    /// it: the insert starts again once they have run, not before them, where they would be
    /// typed as text (hardening AH, ADR 1357). Call before queueing them at the front, with
    /// `at` 0, or after, with `at` the index past them.
    pub(super) fn queue_ctrl_o_end(&mut self, at: usize, macro_run: bool) {
        if !self.return_to_insert {
            return;
        }
        // Counted with what it ends (hardening AL, ADR 1393).
        let replace = self.insert.as_ref().is_some_and(|s| s.replace);
        self.ctrl_o_frames
            .push(super::engine::CtrlOFrame { replace, macro_run });
        self.queue.insert(
            at.min(self.queue.len()),
            Input {
                key: CTRL_O_END,
                remap: false,
                replay: false,
                mapped: false,
                recorded: true,
            },
        );
    }

    /// Enters insert mode at `at`; a count repeats what is typed (`3ifoo<Esc>`).
    pub(super) fn start_insert(&mut self, ctx: &Ctx, at: usize) {
        let count = self.pend.count().unwrap_or(1);
        self.start_insert_with(ctx, at, count);
    }

    /// Enters insert mode at `at`, the text typed going in `count` times.
    pub(super) fn start_insert_with(&mut self, ctx: &Ctx, at: usize, count: usize) {
        // A read-only tab: Vim's `i` there says E21 and stays in normal mode; the key's end
        // puts the mode back (hardening AO, ADR 1421).
        if ctx.read_only {
            self.refuse();
        }
        self.begin_change(ctx);
        self.mode = Mode::Insert;
        self.cursor = at;
        self.expected = Some(at);
        self.curswant = None;
        self.emit(Effect::Cursor(at));
        self.insert = Some(InsertSession {
            start: at,
            at_start: None,
            typed: Typed::at(at),
            count: count.clamp(1, 10_000),
            repeat_prefix: String::new(),
            replaced: Vec::new(),
            joined: Vec::new(),
            block: None,
            one_command: false,
            replace: false,
            restart: false,
            restart_eol: CtrlOEnd::default(),
            split: false,
            ctrl_r: false,
        });
        // Recording: the keys typed from here on are this session's (ADR 1131).
        self.rec_session = match &self.recording {
            Some((_, keys)) if !self.replaying => Some(keys.len()),
            _ => None,
        };
        self.finish_command();
        if self.dot_insert.is_some() {
            // `.`: the recorded text goes in on the next step, against the text as it is
            // then (after this command's own edits).
            self.queue.push_front(Input {
                key: APPLY_RECORD,
                remap: false,
                replay: true,
                mapped: true,
                recorded: false,
            });
        }
    }

    /// `R`.
    pub(super) fn start_replace(&mut self, ctx: &Ctx) {
        self.start_insert(ctx, self.cursor);
        self.mode = Mode::Replace;
        if let Some(s) = &mut self.insert {
            s.replace = true;
        }
    }

    /// `.`: the last change again, with a new count if one is typed.
    pub(super) fn repeat(&mut self, ctx: &Ctx) {
        let Some(dot) = self.dot.clone() else {
            self.reset_pending();
            return;
        };
        let count = self.pend.count().or(dot.count);
        self.reset_pending();
        let t = Text::new(ctx.text);
        let mut keys = Vec::new();
        if let Some(v) = dot.visual {
            // The same amount of text from the cursor.
            let l = t.line_of(self.cursor);
            let last = (l + v.lines - 1).min(t.last_line());
            let head = match v.kind {
                super::engine::VisualKind::Line => t.line_start(last),
                super::engine::VisualKind::Char if v.lines == 1 => {
                    let mut h = self.cursor;
                    for _ in 1..v.cols {
                        if h >= t.last_char(l) {
                            break;
                        }
                        h = t.next(h);
                    }
                    h
                }
                super::engine::VisualKind::Char => t
                    .at_col(last, v.cols.saturating_sub(1))
                    .min(t.last_char(last)),
                super::engine::VisualKind::Block => {
                    let c = t.col(self.cursor) + v.cols - 1;
                    t.at_col(last, c).min(t.line_end(last))
                }
            };
            self.visual = super::engine::Visual {
                anchor: self.cursor,
                head,
                kind: v.kind,
                to_eol: v.to_eol,
            };
            self.mode = Mode::Visual(v.kind);
            self.dot_visual = Some(v);
        } else if let Some(n) = count {
            keys.extend(n.to_string().chars().map(Key::ch));
        }
        keys.extend(dot.keys.iter().copied());
        keys.push(DOT_END);
        self.queue_ctrl_o_end(0, false);
        self.dot_insert = dot.insert.clone();
        self.replaying_dot = true;
        for (i, k) in keys.into_iter().enumerate() {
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
    }

    /// A key in insert or replace mode.
    pub(super) fn insert_key(&mut self, k: Key, ctx: &Ctx) {
        if k == APPLY_RECORD {
            let rec = self.dot_insert.take().unwrap_or_default();
            self.apply_record(ctx, rec, false);
            return;
        }
        if k == MACRO_RECORD {
            let rec = self.macro_records.pop_front().unwrap_or_default();
            self.apply_record(ctx, rec, true);
            return;
        }
        let t = Text::new(ctx.text);
        // `<C-r>` waits for a register name.
        if let Some(s) = &mut self.insert
            && s.ctrl_r
        {
            s.ctrl_r = false;
            if let Some(c) = k.char().filter(|_| !k.ctrl) {
                let name = if c == '"' { None } else { Some(c) };
                if let Some(r) = self
                    .registers
                    .get(name, self.options.unnamedplus, ctx.clipboard)
                {
                    let text = r.text;
                    self.type_text(ctx, &text);
                }
            }
            return;
        }
        if k.is_escape() {
            self.finish_insert(ctx);
            return;
        }
        // The engine types a key itself when more keys wait in this run (a held key of a
        // mapping, flushed before an arrow): the editor's typing of a key handed back comes
        // after the run, behind the arrow's move (hardening U, ADR 1226).
        let engine = self.replaying
            || !ctx.native_insert
            || self.mode == Mode::Replace
            || !self.queue.is_empty();
        if k.ctrl
            && !k.alt
            && !k.cmd
            && let Code::Char(c) = k.code
        {
            match c {
                'o' => {
                    // One normal-mode command, then back here. As an arrow key, it stops the
                    // insert: what was typed so far is its own change and undo step, and `.`
                    // repeats it until more is typed after the command (`:help
                    // ins-special-special`; hardening AE, ADR 1322).
                    self.split_insert(ctx);
                    self.mode = Mode::Normal;
                    self.return_to_insert = true;
                    // Its command is done when the markers queued from here have run, not
                    // an outer run's (hardening AL, ADR 1393).
                    self.ctrl_o_base = self.ctrl_o_frames.len();
                    if let Some(s) = &mut self.insert {
                        s.one_command = true;
                    }
                    // Past the line's end, the command starts on the last character, `j` and
                    // `k` keeping the column the insert had (`:help i_CTRL-O`; hardening AH,
                    // ADR 1350).
                    self.ctrl_o_end = CtrlOEnd::default();
                    let c = self.cursor.min(t.len());
                    let l = t.line_of(c);
                    if c >= t.line_end(l) && t.line_end(l) > t.line_start(l) {
                        let want = t.vcol(c);
                        self.set_cursor(t.last_char(l), t.len());
                        self.curswant = Some(want);
                        self.ctrl_o_end.from_line = Some(l);
                    }
                    // The session is split: a replay types its keys (ADR 1131).
                    self.rec_session = None;
                }
                'r' => {
                    if let Some(s) = &mut self.insert {
                        s.ctrl_r = true;
                    }
                }
                'w' | 'u' => self.delete_back(ctx, &t, c == 'w'),
                't' | 'd' => self.shift_line(ctx, &t, c == 't'),
                'n' => self.emit(Effect::Completion(1)),
                'p' => self.emit(Effect::Completion(-1)),
                'h' => {
                    if engine {
                        self.backspace(ctx, &t);
                    } else {
                        self.emit(Effect::Native(Key::special(Code::Backspace)));
                    }
                }
                _ => self.emit(Effect::Native(k)),
            }
            return;
        }
        if is_insert_arrow(k) {
            self.insert_arrow(k, ctx, &t);
            return;
        }
        if !engine {
            self.emit(Effect::Native(k));
            return;
        }
        let plain = !k.ctrl && !k.alt && !k.cmd;
        match k.code {
            Code::Char(c) if plain => {
                // A character that joins the cluster before the caret (a combining mark, a
                // ZWJ, a skin tone, a flag's second half: an input method commits a cluster
                // one character at a time) replaces nothing: that cluster's entry covers it
                // (hardening Z, ADR 1270).
                if self.mode == Mode::Replace
                    && new_clusters(&t, self.cursor, c.encode_utf8(&mut [0; 4])) > 0
                {
                    let l = t.line_of(self.cursor);
                    if self.cursor < t.line_end(l) {
                        let r = self.cursor..t.next(self.cursor);
                        // The whole cluster, to put back on Backspace (ADR 1191).
                        let old = Some(t.slice(r.clone()));
                        self.edit(ctx, r.clone(), c.to_string());
                        if let Some(s) = &mut self.insert {
                            s.replaced.push(old);
                        }
                        self.cursor = r.start + c.len_utf8();
                        self.expected = Some(self.cursor);
                        return;
                    }
                }
                self.type_text(ctx, &c.to_string());
            }
            Code::Enter => {
                let l = t.line_of(self.cursor);
                let indent = if ctx.elixir {
                    // As `o` would open it, from the line up to the cursor.
                    let ls = t.line_start(l);
                    let head = t.slice(ls..self.cursor);
                    let rope = Rope::from(head.as_str());
                    indent::after_line(&Text::new(&rope), 0, self.options.shiftwidth)
                } else {
                    t.indent(l)
                };
                self.type_text(ctx, &format!("\n{indent}"));
            }
            Code::Tab => {
                let sw = self.options.shiftwidth.max(1);
                let col = t.col(self.cursor);
                self.type_text(ctx, &" ".repeat(sw - col % sw));
            }
            Code::Backspace => self.backspace(ctx, &t),
            Code::Delete => {
                if self.cursor < t.len() {
                    let r = self.cursor..t.next(self.cursor);
                    self.edit(ctx, r, String::new());
                }
            }
            _ => self.emit(Effect::Native(k)),
        }
    }

    /// `<Left>`, `<Right>`, `<Up>`, `<Down>`, `<Home>`, `<End>` in insert mode: what was
    /// typed so far becomes its own undo step and the typing after it a new one, and `.`
    /// repeats only what is typed after the move, as Vim starts the insert again there
    /// (`:help ins-special-special`; VIM-13, ADR 1136). The engine moves the caret, so it
    /// knows where the new insert starts.
    fn insert_arrow(&mut self, k: Key, ctx: &Ctx, t: &Text) {
        let replace = self.mode == Mode::Replace;
        self.split_insert(ctx);
        match k.code {
            Code::Left => {
                let l = t.line_of(self.cursor);
                if self.cursor > t.line_start(l) {
                    let c = t.prev(self.cursor);
                    self.set_cursor(c, t.len());
                }
            }
            Code::Right => {
                let l = t.line_of(self.cursor);
                if self.cursor < t.line_end(l) {
                    let c = t.next(self.cursor);
                    self.set_cursor(c, t.len());
                }
            }
            Code::Home => {
                let l = t.line_of(self.cursor);
                self.set_cursor(t.line_start(l), t.len());
            }
            Code::End => {
                let l = t.line_of(self.cursor);
                self.set_cursor(t.line_end(l), t.len());
            }
            Code::Up | Code::Down => {
                let l = t.line_of(self.cursor);
                let target = if k.code == Code::Up {
                    l.checked_sub(1)
                } else {
                    (l < t.last_line()).then_some(l + 1)
                };
                if let Some(tl) = target {
                    let c = t.at_col(tl, t.col(self.cursor)).min(t.line_end(tl));
                    self.set_cursor(c, t.len());
                }
            }
            _ => {}
        }
        let at = self.cursor;
        self.new_insert_point(at, replace);
        self.begin_change(ctx);
    }

    /// An arrow key or `<C-o>` stops the insert: what was typed so far is the change `.`
    /// repeats, until more is typed, and its own undo step (`:help ins-special-special`;
    /// VIM-13, ADR 1136; ADR 1322).
    fn split_insert(&mut self, ctx: &Ctx) {
        if let Some(s) = &self.insert
            && !self.replaying_dot
        {
            let at_start = s.at_start.clone().unwrap_or_else(|| ctx.text.clone());
            let rec = record(&at_start, ctx.text, s.start);
            let typed = !rec.text.is_empty() || rec.back > 0 || rec.fwd > 0;
            if typed {
                if let Some((keys, count)) = self.pending_dot.clone()
                    && !keys.is_empty()
                {
                    self.dot = Some(Dot {
                        keys,
                        count,
                        insert: Some(rec.clone()),
                        visual: None,
                    });
                }
                // The change so far is the last one (`:help '.`; ADR 1355).
                let t = Text::new(ctx.text);
                let c = self.cursor.min(t.len());
                let at = if rec.text.is_empty() {
                    c
                } else {
                    t.back_from_insert(c, c, "")
                };
                self.marks.insert((ctx.buffer, '.'), at);
            }
            // An insert started again after a move keeps `".` when it typed nothing; any
            // other sets it, to nothing too, as Vim's does (ADR 1355).
            if typed || !s.split {
                self.registers.last_insert = rec.text;
            }
        }
        self.seal_change();
    }

    /// The insert starts again at `at`: a count, a block and a prefix are done with, `.`
    /// repeats what is typed from here as `i` (as `R` in Replace mode, ADR 1136), and in
    /// Replace mode Backspace only moves before `at` (`:help Replace-mode`; ADR 1320).
    fn new_insert_point(&mut self, at: usize, replace: bool) {
        if let Some(s) = &mut self.insert {
            s.start = at;
            s.at_start = None;
            s.typed = Typed::at(at);
            s.count = 1;
            s.repeat_prefix.clear();
            s.block = None;
            s.replaced.clear();
            s.joined.clear();
            s.split = true;
        }
        // Recording: a replay types this session's keys (ADR 1131).
        self.rec_session = None;
        self.pending_dot = Some((vec![Key::ch(if replace { 'R' } else { 'i' })], None));
    }

    /// `<C-o>`'s command is done: back to insert or Replace mode. The insert starts again
    /// where the caret is once the command's effects have landed ([`InsertSession::restart`]):
    /// at the next key or caret sync, not here, where an undo has not moved the caret yet
    /// (ADR 1322).
    pub(super) fn resume_insert(&mut self) {
        let replace = self.insert.as_ref().is_some_and(|s| s.replace);
        self.mode = if replace { Mode::Replace } else { Mode::Insert };
        let at = self.cursor;
        self.new_insert_point(at, replace);
        let end = std::mem::take(&mut self.ctrl_o_end);
        if let Some(s) = &mut self.insert {
            s.one_command = false;
            s.restart = true;
            s.restart_eol = end;
        }
    }

    /// Types `text` at the cursor (an engine edit). In Replace mode it replaces nothing (a
    /// line break, an indent, text past the line's end), so Backspace takes each of its
    /// characters back without putting anything in its place (`:help Replace-mode`; hardening
    /// U, ADR 1227).
    fn type_text(&mut self, ctx: &Ctx, text: &str) {
        if text.is_empty() {
            return;
        }
        let at = self.cursor.min(ctx.text.len());
        if self.mode == Mode::Replace {
            let t = Text::new(ctx.text);
            let n = new_clusters(&t, at, text);
            if let Some(s) = &mut self.insert {
                // The first character joins the cluster before the caret. When that cluster
                // was there before `R` began, no entry covers it: Backspace gives it back as
                // it was (ADR 1293).
                let p = t.prev(at);
                if n < super::text::str_clusters(text) && (p < s.start || s.replaced.is_empty()) {
                    s.joined.push((s.replaced.len(), t.slice(p..at)));
                }
                s.replaced.extend(std::iter::repeat_n(None, n));
            }
        }
        self.edit(ctx, at..at, text.to_owned());
        self.cursor = at + text.len();
        self.expected = Some(self.cursor);
        self.emit(Effect::Cursor(self.cursor));
    }

    fn backspace(&mut self, ctx: &Ctx, t: &Text) {
        if self.cursor == 0 {
            return;
        }
        let p = t.prev(self.cursor);
        if self.mode == Mode::Replace {
            let (edit, c) = self.replace_back(t);
            let mut len = t.len();
            if let Some((r, old)) = edit {
                len = len - r.len() + old.len();
                self.edit(ctx, r, old);
            }
            self.set_cursor(c, len);
            return;
        }
        self.edit(ctx, p..self.cursor, String::new());
        self.cursor = p;
        self.expected = Some(p);
        self.emit(Effect::Cursor(p));
    }

    /// Replace mode's Backspace at the cursor in `t` (`:help Replace-mode`): the edit that
    /// takes back the last character typed, putting back what it replaced, and the cursor
    /// after it. Before where the insert began (or the last arrow key, `<C-o>` or click,
    /// ADR 1320) it only moves.
    fn replace_back(&mut self, t: &Text) -> (Option<(std::ops::Range<usize>, String)>, usize) {
        let p = t.prev(self.cursor);
        // A character typed that joined a cluster from before `R` began goes; the cluster
        // stays as it was (ADR 1293).
        let joined = self.insert.as_mut().and_then(|s| {
            if s.joined
                .last()
                .is_some_and(|(at, _)| *at == s.replaced.len())
            {
                s.joined.pop().map(|(_, old)| old)
            } else {
                None
            }
        });
        if let Some(old) = joined {
            let c = p + old.len();
            return (Some((p..self.cursor, old)), c);
        }
        // Put back what was replaced; before where `R` began, only move.
        match self.insert.as_mut().and_then(|s| s.replaced.pop()) {
            Some(Some(old)) => (Some((p..self.cursor, old)), p),
            Some(None) => (Some((p..self.cursor, String::new())), p),
            None => (None, p),
        }
    }

    /// `<C-w>` (a word) and `<C-u>` (to the indent) before the cursor. In Replace mode they
    /// take back what was typed as Backspace does, putting the replaced characters back, and
    /// only move before where the insert began (`:help Replace-mode`; hardening AE, ADR
    /// 1321).
    fn delete_back(&mut self, ctx: &Ctx, t: &Text, word: bool) {
        let c = self.cursor.min(t.len());
        let l = t.line_of(c);
        let ls = t.line_start(l);
        let s = if c == ls {
            // At a line start: join the line above.
            if c == 0 {
                return;
            }
            t.prev(c)
        } else if word {
            let extra = Self::extra(ctx);
            let mut b = c;
            while b > ls && matches!(t.class(t.prev(b), extra), Class::Blank) {
                b = t.prev(b);
            }
            if b > ls {
                let class = t.class(t.prev(b), extra);
                while b > ls && t.class(t.prev(b), extra) == class {
                    b = t.prev(b);
                }
            }
            b
        } else {
            // What was typed on this line first, then the rest before the cursor.
            let start = self.insert.as_ref().map_or(c, |s| s.start);
            let fnb = t.first_non_blank(l);
            if start >= ls && start < c {
                start
            } else if c > fnb {
                fnb
            } else {
                ls
            }
        };
        if s < c && self.mode == Mode::Replace {
            // One Backspace at a time, each against the text the ones before it left: every
            // edit is at or after `s` and before `c`, so `s` stays where it is and the text
            // from `c` on is untouched. What they made goes in as one edit over `s..c`, one
            // undo step: 600 characters taken back are not 600 steps of the editor's 1,000
            // (hardening AH, ADR 1356).
            let mut now = ctx.text.clone();
            let mut at = self.cursor;
            while at > s {
                self.cursor = at;
                let t = Text::new(&now);
                let (edit, to) = self.replace_back(&t);
                if let Some((r, old)) = edit {
                    now.remove(r.clone());
                    now.insert(r.start, &old);
                }
                if to >= at {
                    break;
                }
                at = to;
            }
            let tail = ctx.text.len() - c;
            let mid = now.slice(s..now.len() - tail).to_string();
            if mid != t.slice(s..c) {
                self.edit(ctx, s..c, mid);
            }
            self.set_cursor(at, now.len());
        } else if s < c {
            self.edit(ctx, s..c, String::new());
            self.cursor = s;
            self.expected = Some(s);
            self.emit(Effect::Cursor(s));
        }
    }

    /// `<C-t>` / `<C-d>`: the line one shiftwidth in or out, the cursor kept on its text.
    fn shift_line(&mut self, ctx: &Ctx, t: &Text, right: bool) {
        let l = t.line_of(self.cursor);
        let ls = t.line_start(l);
        let old = t.indent(l);
        let sw = self.options.shiftwidth;
        let width = old
            .chars()
            .map(|c| if c == '\t' { sw } else { 1 })
            .sum::<usize>();
        let new_width = if right {
            (width / sw + 1) * sw
        } else {
            width.saturating_sub(1) / sw * sw
        };
        let new = " ".repeat(new_width);
        if new == old {
            return;
        }
        let rel = self.cursor.saturating_sub(ls + old.len());
        let in_text = self.cursor >= ls + old.len();
        self.edit(ctx, ls..ls + old.len(), new.clone());
        let c = if in_text {
            ls + new.len() + rel
        } else {
            ls + new.len()
        };
        self.cursor = c;
        self.expected = Some(c);
        self.emit(Effect::Cursor(c));
    }

    /// Esc: the session's text becomes the record for `.`, a count's copies and a block's
    /// other lines go in, and the cursor steps back one.
    pub(super) fn finish_insert(&mut self, ctx: &Ctx) {
        // The completion menu and hover close with insert mode.
        self.emit(Effect::DismissOverlays);
        let replace = self.mode == Mode::Replace;
        let Some(s) = self.insert.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let t = Text::new(ctx.text);
        let at_start = s.at_start.clone().unwrap_or_else(|| ctx.text.clone());
        let (rec, span) = record_span(&at_start, ctx.text, s.start);
        let mut cursor = self.cursor.min(t.len());
        // Esc's cursor: one cluster back from the end of what went in last.
        let mut back = None;
        // Where a count's last copy begins, for `'.`.
        let mut last_copy = None;
        if s.count > 1 && !rec.text.is_empty() {
            let piece = format!("{}{}", s.repeat_prefix, rec.text);
            let copies = piece.repeat(s.count - 1);
            let at = if s.repeat_prefix.is_empty() {
                // After all the session put in: an auto-paired `)` after the cursor is
                // part of the text that repeats (VIM-18, ADR 1131).
                if span.contains(&cursor) {
                    span.end
                } else {
                    cursor
                }
            } else {
                t.line_end(t.line_of(cursor))
            };
            // `3Rab`: the copies replace too, as typed (`:help R`; hardening AH, ADR 1354).
            let hi = if replace {
                replaced_end(&t, at, &copies)
            } else {
                at
            };
            self.edit(ctx, at..hi, copies.clone());
            cursor = at + copies.len();
            back = Some(t.back_from_insert(at, hi, &copies));
            if !replace {
                last_copy = Some(last_copy_mark(cursor, &piece));
            }
        }
        if let Some(b) = s.block
            && rec.back == 0
            && rec.fwd == 0
            && !rec.text.is_empty()
            && !rec.text.contains('\n')
            && let Some((span, new)) = block_lines(&t, b, &rec.text, true)
        {
            self.edit(ctx, span, new);
        }
        let back = back.unwrap_or_else(|| t.back_from_insert(cursor, cursor, ""));
        let changed = self
            .change
            .as_ref()
            .is_some_and(|c| c.steps + c.observed > 0)
            || !rec.text.is_empty();
        // The last change's place: the last character put in, or where the insert stopped
        // when it put in none; none when it changed nothing (`:help '.`; ADR 1355). After a
        // count's copies, the start of the last one (hardening AL, ADR 1394).
        let mark = changed.then_some(if rec.text.is_empty() {
            cursor
        } else {
            last_copy.unwrap_or(back)
        });
        self.end_insert(ctx, &t, cursor, back, s.block, mark);
        if !self.replaying_dot
            && let Some((keys, count)) = self.pending_dot.take()
            && !keys.is_empty()
            && changed
        {
            self.dot = Some(Dot {
                keys,
                count,
                insert: Some(rec.clone()),
                visual: self.dot_visual.take(),
            });
        }
        self.pending_dot = None;
        self.dot_visual = None;
        // Recording: what the session put in, for the replay (ADR 1131).
        if let Some(begin) = self.rec_session.take()
            && !self.replaying
            && let Some((_, keys)) = &self.recording
        {
            self.rec_plan.push(super::engine::PlannedInsert {
                keys: begin..keys.len(),
                record: rec.clone(),
            });
        }
        // An insert started again after a move that typed nothing keeps `".` (ADR 1355).
        if !rec.text.is_empty() || rec.back > 0 || rec.fwd > 0 || !s.split {
            self.registers.last_insert = rec.text;
        }
        self.end_change();
    }

    /// Normal mode again: the cursor one character back (`back`, the start of the cluster
    /// before `cursor`, a whole cluster: ADR 1191), or at a block insert's start.
    fn end_insert(
        &mut self,
        ctx: &Ctx,
        t: &Text,
        cursor: usize,
        back: usize,
        block: Option<BlockInsert>,
        mark: Option<usize>,
    ) {
        self.mode = Mode::Normal;
        // A `<C-o>` command that started this insert is over with it (ADR 1353).
        self.return_to_insert = false;
        self.marks.insert((ctx.buffer, '^'), cursor);
        if let Some(m) = mark {
            self.marks.insert((ctx.buffer, '.'), m);
        }
        let c = match block {
            Some(b) if !b.to_eol => t.at_col(
                b.first,
                b.col.min(super::text::str_clusters(&t.line_text(b.first))),
            ),
            _ => back,
        };
        self.cursor = c;
        self.expected = Some(c);
        self.curswant = None;
        self.emit(Effect::Cursor(c));
    }

    /// A `.` replay's insert, or a macro's planned one (`for_macro`): the recorded text in
    /// one edit, then Esc. A macro's insert is a change of its own, so `.` repeats it.
    fn apply_record(&mut self, ctx: &Ctx, rec: InsertRecord, for_macro: bool) {
        let Some(s) = self.insert.take() else {
            return;
        };
        let t = Text::new(ctx.text);
        let c = self.cursor.min(t.len());
        let mut lo = c;
        for _ in 0..rec.back {
            if lo == 0 {
                break;
            }
            lo = t.prev(lo);
        }
        let replace = self.mode == Mode::Replace;
        // Replace mode never replaces a line break: on a shorter line the text goes on past
        // its end (`:help R`), so the line break and the line after it stay (hardening AL,
        // ADR 1390).
        let stop = if replace {
            t.line_end(t.line_of(c))
        } else {
            t.len()
        };
        let mut hi = c;
        for _ in 0..rec.fwd {
            if hi >= stop {
                break;
            }
            hi = t.next(hi);
        }
        let piece = format!("{}{}", s.repeat_prefix, rec.text);
        let text = if s.count > 1 {
            let copies = piece.repeat(s.count - 1);
            // `3R`: the copies replace what follows too (`:help R`; ADR 1354).
            if replace {
                hi = replaced_end(&t, hi, &copies);
            }
            let mut x = rec.text.clone();
            x.push_str(&copies);
            x
        } else {
            rec.text.clone()
        };
        let simple_block = s.block.filter(|_| {
            rec.back == 0 && rec.fwd == 0 && !rec.text.is_empty() && !rec.text.contains('\n')
        });
        let changed = !(lo..hi).is_empty() || !text.is_empty();
        let end = if let Some(b) = simple_block {
            if let Some((span, new)) = block_lines(&t, b, &text, false) {
                self.edit(ctx, span, new);
            }
            c + text.len()
        } else {
            if changed {
                self.edit(ctx, lo..hi, text.clone());
            }
            lo + text.len()
        };
        // A block at the line ends leaves the caret on the last character put on its first
        // line, as Esc does (hardening U, ADR 1225); another block, at its column.
        let back = match simple_block {
            Some(b) if !b.to_eol => end,
            Some(_) => t.back_from_insert(c, c, &text),
            None => t.back_from_insert(lo, hi, &text),
        };
        let mark = changed.then_some(if text.is_empty() {
            end
        } else if s.count > 1 && !replace && simple_block.is_none() && !rec.text.is_empty() {
            // After a count's copies, the start of the last one (ADR 1394).
            last_copy_mark(end, &piece)
        } else {
            back
        });
        self.end_insert(ctx, &t, end, back, simple_block, mark);
        if for_macro {
            if !self.replaying_dot
                && let Some((keys, count)) = self.pending_dot.take()
                && !keys.is_empty()
            {
                self.dot = Some(Dot {
                    keys,
                    count,
                    insert: Some(rec.clone()),
                    visual: self.dot_visual.take(),
                });
            }
            self.dot_visual = None;
            self.registers.last_insert = rec.text;
        }
        self.pending_dot = None;
        self.end_change();
    }
}

#[cfg(test)]
mod tests {
    use super::record;
    use ide_doc::Rope;

    /// An insert session's start moved by an edit the engine did not make (a format that
    /// grew the line above by two bytes) while its starting text stayed as it was: the start
    /// then lies inside 漢 in that text. Recording the insert (Esc, an arrow) panicked in a
    /// byte slice; it must not.
    #[test]
    fn a_start_moved_by_an_outside_edit_never_splits_a_character() {
        let before = Rope::from_str("a=1\nx漢字\n");
        let after = Rope::from_str("a = 1\nx漢字\n");
        let _ = record(&before, &after, 7);
        let after = Rope::from_str("a = 1\nxy漢字\n");
        let _ = record(&before, &after, 7);
    }
}
