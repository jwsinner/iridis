//! Operators and the other changing commands of normal and visual mode: `d c y > < = gU gu
//! g~ gc`, puts, `J`, `~`, `r` and block inserts. Each change is one [`Effect::Edit`] over
//! the span it touches.

use std::ops::Range;

use super::engine::{BlockInsert, Ctx, Effect, Mode, Op, Vim};
use super::indent;
use super::register::{Reg, RegKind, Why};
use super::text::Text;

/// What an operator works on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Region {
    Chars(Range<usize>),
    /// Lines `first..=last`.
    Lines(usize, usize),
    /// A block: lines and character columns (inclusive; `usize::MAX`: to each line's end).
    Block {
        lines: (usize, usize),
        cols: (usize, usize),
    },
}

/// The byte range of columns `c1..=c2` on line `l` (clamped to the line).
pub(super) fn block_cols(t: &Text, l: usize, c1: usize, c2: usize) -> Range<usize> {
    let e = t.line_end(l);
    let s = t.at_col(l, c1);
    let end = if c2 == usize::MAX {
        e
    } else {
        t.at_col(l, c2.saturating_add(1)).min(e)
    };
    s.min(e)..end.max(s.min(e))
}

/// The text of whole lines `l1..=l2`, ending with a line break.
fn lines_text(t: &Text, l1: usize, l2: usize) -> String {
    let mut s = t.slice(t.line_start(l1)..t.line_end_incl(l2));
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn change_case(s: &str, op: Op) -> String {
    s.chars()
        .map(|c| match op {
            Op::Upper => upper(c),
            Op::Lower => lower(c),
            _ if c.is_uppercase() => lower(c),
            _ => upper(c),
        })
        .collect()
}

/// A character's lower case as Vim makes it: one character, Unicode's simple case mapping.
/// `İ` is `i` (Rust's full mapping adds a combining dot, so `~` made two characters; VIM-11,
/// ADR 1135). `İ` is the only character whose full lower case is longer than one.
fn lower(c: char) -> String {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l.to_string(),
        (Some(l), Some(_)) => l.to_string(),
        _ => c.to_string(),
    }
}

/// A character's upper case as one character, or the character itself when only a longer
/// one exists (`ß` stays `ß` rather than becoming the two characters `SS`).
fn upper(c: char) -> String {
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u.to_string(),
        _ => c.to_string(),
    }
}

impl Vim {
    fn store_reg(&mut self, reg: Reg, why: Why) {
        let name = self.pend.reg;
        if let Some(clip) = self
            .registers
            .store(name, reg, why, self.options.unnamedplus)
        {
            self.emit(Effect::Clipboard(clip));
        }
    }

    /// Applies an operator to a region, then ends the command (or starts insert mode for
    /// `c`).
    pub(super) fn apply_op(&mut self, op: Op, region: Region, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let was_visual = matches!(self.mode, Mode::Visual(_));
        if was_visual {
            self.mode = Mode::Normal;
        }
        let count = self.pend.count().unwrap_or(1);
        match op {
            Op::Delete | Op::Change | Op::Yank => self.delete_change_yank(op, region, ctx, &t),
            Op::Indent | Op::Outdent | Op::Reindent | Op::Comment => {
                let (l1, l2) = match &region {
                    Region::Lines(a, b) => (*a, *b),
                    Region::Block { lines, .. } => *lines,
                    Region::Chars(r) => (t.line_of(r.start), t.line_of(t.prev(r.end).max(r.start))),
                };
                let times = if was_visual { count } else { 1 };
                self.line_op(op, l1, l2, times, ctx, &t);
                self.finish_command();
            }
            Op::Upper | Op::Lower | Op::ToggleCase => {
                match region {
                    Region::Chars(r) => {
                        if !r.is_empty() {
                            let new = change_case(&t.slice(r.clone()), op);
                            self.edit(ctx, r.clone(), new);
                        }
                        self.set_cursor(r.start, t.len());
                    }
                    Region::Lines(l1, l2) => {
                        let r = t.line_start(l1)..t.line_end(l2);
                        let new = change_case(&t.slice(r.clone()), op);
                        self.edit(ctx, r, new);
                        let c = t.line_start(l1);
                        self.set_cursor(c, t.len());
                    }
                    Region::Block { lines, cols } => {
                        let span = t.line_start(lines.0)..t.line_end(lines.1);
                        let mut out = String::new();
                        for l in lines.0..=lines.1 {
                            let r = block_cols(&t, l, cols.0, cols.1);
                            out.push_str(&t.slice(t.line_start(l)..r.start));
                            out.push_str(&change_case(&t.slice(r.clone()), op));
                            out.push_str(&t.slice(r.end..t.line_end(l)));
                            if l < lines.1 {
                                out.push('\n');
                            }
                        }
                        self.edit(ctx, span, out);
                        let c = t.at_col(lines.0, cols.0);
                        self.set_cursor(c, t.len());
                    }
                }
                self.finish_command();
            }
        }
    }

    fn delete_change_yank(&mut self, op: Op, region: Region, ctx: &Ctx, t: &Text) {
        match region {
            Region::Chars(r) => {
                let text = t.slice(r.clone());
                if op == Op::Yank {
                    self.store_reg(
                        Reg {
                            text,
                            kind: RegKind::Charwise,
                        },
                        Why::Yank,
                    );
                    let c = Self::clamp_normal(t, r.start);
                    self.set_cursor(c, t.len());
                    self.finish_command();
                    return;
                }
                if !text.is_empty() {
                    self.store_reg(
                        Reg {
                            text,
                            kind: RegKind::Charwise,
                        },
                        Why::Delete,
                    );
                    self.edit(ctx, r.clone(), String::new());
                }
                if op == Op::Change {
                    self.start_insert_with(ctx, r.start, 1);
                    return;
                }
                // The cursor stays at the start, off a line break left behind.
                let l = t.line_of(r.start);
                let after = t.char_at(r.end);
                let c = if (after.is_none() || t.at_line_break(r.end)) && r.start > t.line_start(l)
                {
                    // Vim's `<C-o>` lets the caret stay past the end (ADR 1350).
                    self.ctrl_o_end.past |= self.return_to_insert;
                    t.prev(r.start)
                } else {
                    r.start
                };
                self.marks.insert((ctx.buffer, '.'), c);
                self.set_cursor(c, t.len().saturating_sub(r.len()));
                self.finish_command();
            }
            Region::Lines(l1, l2) => {
                let text = lines_text(t, l1, l2);
                let n = l2 - l1 + 1;
                if op == Op::Yank {
                    self.store_reg(
                        Reg {
                            text,
                            kind: RegKind::Linewise,
                        },
                        Why::Yank,
                    );
                    if n > 2 {
                        self.message(format!("{n} lines yanked"));
                    }
                    let cl = t.line_of(self.cursor);
                    let c = if cl > l1 || matches!(self.mode, Mode::Visual(_)) {
                        let col = t.col(self.cursor);
                        Self::clamp_normal(t, t.at_col(l1, col))
                    } else {
                        self.cursor
                    };
                    self.set_cursor(c, t.len());
                    self.finish_command();
                    return;
                }
                self.store_reg(
                    Reg {
                        text,
                        kind: RegKind::Linewise,
                    },
                    Why::Delete,
                );
                if op == Op::Change {
                    let indent = t.indent(l1);
                    let r = t.line_start(l1)..t.line_end(l2);
                    let at = r.start + indent.len();
                    self.edit(ctx, r, indent);
                    self.start_insert_with(ctx, at, 1);
                    return;
                }
                let last = t.last_line();
                let (range, cursor) = if l2 == last && l1 > 0 {
                    // The last lines: the line break before them goes too.
                    let s = t.line_end(l1 - 1);
                    (s..t.len(), t.first_non_blank(l1 - 1))
                } else if l2 == last {
                    (0..t.len(), 0)
                } else {
                    let r = t.line_start(l1)..t.line_end_incl(l2);
                    let c = t.first_non_blank(l2 + 1) - r.len();
                    (r, c)
                };
                if n > 2 {
                    self.message(format!("{n} fewer lines"));
                }
                self.edit(ctx, range, String::new());
                self.marks.insert((ctx.buffer, '.'), cursor);
                self.cursor = cursor;
                self.expected = Some(cursor);
                self.emit(Effect::Cursor(cursor));
                self.finish_command();
            }
            Region::Block { lines, cols } => {
                let mut yanked = Vec::new();
                let mut out = String::new();
                for l in lines.0..=lines.1 {
                    let r = block_cols(t, l, cols.0, cols.1);
                    yanked.push(t.slice(r.clone()));
                    out.push_str(&t.slice(t.line_start(l)..r.start));
                    out.push_str(&t.slice(r.end..t.line_end(l)));
                    if l < lines.1 {
                        out.push('\n');
                    }
                }
                let reg = Reg {
                    text: yanked.join("\n"),
                    kind: RegKind::Blockwise,
                };
                let start = t.at_col(lines.0, cols.0);
                if op == Op::Yank {
                    self.store_reg(reg, Why::Yank);
                    self.set_cursor(start, t.len());
                    self.finish_command();
                    return;
                }
                self.store_reg(reg, Why::Delete);
                let span = t.line_start(lines.0)..t.line_end(lines.1);
                let first_rest = block_cols(t, lines.0, cols.0, cols.1).end;
                self.edit(ctx, span, out);
                if op == Op::Change {
                    self.block_insert_at(ctx, lines, cols.0, false, false);
                    return;
                }
                // Nothing left after the block on its first line: on the last character.
                let start = if first_rest >= t.line_end(lines.0) && start > t.line_start(lines.0) {
                    t.prev(start)
                } else {
                    start
                };
                self.set_cursor(start, t.len());
                self.finish_command();
            }
        }
    }

    /// `>`, `<`, `=`, `gc` on lines `l1..=l2`.
    pub(super) fn line_op(
        &mut self,
        op: Op,
        l1: usize,
        l2: usize,
        times: usize,
        ctx: &Ctx,
        t: &Text,
    ) {
        let sw = self.options.shiftwidth;
        let span = t.line_start(l1)..t.line_end(l2);
        let old = t.slice(span.clone());
        let new = match op {
            Op::Indent | Op::Outdent => {
                let mut out = String::with_capacity(old.len() + 16);
                for (i, line) in old.split('\n').enumerate() {
                    if i > 0 {
                        out.push('\n');
                    }
                    if line.trim().is_empty() {
                        // Blank lines keep what they have.
                        out.push_str(line);
                        continue;
                    }
                    let lead: usize = line
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .map(|c| if c == '\t' { sw } else { 1 })
                        .sum();
                    let width = if op == Op::Indent {
                        lead + sw * times
                    } else {
                        lead.saturating_sub(sw * times)
                    };
                    out.push_str(&" ".repeat(width));
                    out.push_str(line.trim_start());
                }
                out
            }
            Op::Reindent => indent::reindent(t, l1, l2, sw).join("\n"),
            Op::Comment => {
                // Markup takes `<%!-- --%>`: a `.heex` file, or lines inside `~H` (ZED-06).
                let style = if ctx.elixir || ctx.heex {
                    let first = t.line_text(l1);
                    let lead = first.len() - first.trim_start_matches([' ', '\t']).len();
                    let src = super::search::flat(ctx.text);
                    ide_index::comment_style_at(&src, span.start + lead, ctx.heex)
                } else {
                    ide_index::CommentStyle::Hash
                };
                let mut out = String::new();
                let left = ide_index::toggle_comments(&old, style, &mut out);
                if left > 0 {
                    self.message(super::heex_stuck_notice(left));
                }
                out
            }
            _ => old.clone(),
        };
        if new != old {
            self.edit(ctx, span.clone(), new.clone());
        }
        let n = l2 - l1 + 1;
        if n > 2 && matches!(op, Op::Indent | Op::Outdent) {
            self.message(format!(
                "{n} lines {}ed {times} time{}",
                if op == Op::Indent { ">" } else { "<" },
                if times == 1 { "" } else { "s" }
            ));
        }
        // The first non-blank of the first line, in the new text.
        let first_line = new.split('\n').next().unwrap_or("");
        let lead = first_line.len() - first_line.trim_start().len();
        let c = span.start + lead.min(first_line.len().saturating_sub(1));
        self.cursor = c;
        self.expected = Some(c);
        self.emit(Effect::Cursor(c));
    }

    /// `p`, `P`, `gp`, `gP`, and `p` over a visual selection.
    pub(super) fn put(&mut self, ctx: &Ctx, after: bool, gp: bool) {
        let t = Text::new(ctx.text);
        let count = self.pend.count().unwrap_or(1);
        let Some(reg) = self
            .registers
            .get(self.pend.reg, self.options.unnamedplus, ctx.clipboard)
        else {
            self.error("E353: Nothing in register");
            self.reset_pending();
            return;
        };
        if reg.text.is_empty() {
            self.error("E353: Nothing in register");
            self.reset_pending();
            return;
        }
        if let Mode::Visual(_) = self.mode {
            let region = self.visual_region(ctx);
            self.mode = Mode::Normal;
            let (range, replaced, linewise_sel) = match &region {
                Region::Chars(r) => (r.clone(), t.slice(r.clone()), false),
                Region::Lines(a, b) => (
                    t.line_start(*a)..t.line_end_incl(*b),
                    lines_text(&t, *a, *b),
                    true,
                ),
                Region::Block { lines, .. } => {
                    let r = t.line_start(lines.0)..t.line_end(lines.1);
                    (r.clone(), t.slice(r), false)
                }
            };
            let mut text = reg.text.repeat(count);
            match (reg.kind, linewise_sel) {
                (RegKind::Linewise, false) => {
                    text = format!("\n{text}");
                }
                (RegKind::Charwise | RegKind::Blockwise, true) => text.push('\n'),
                _ => {}
            }
            // `p` keeps what was replaced in the unnamed register; `P` does not.
            if after {
                let kind = if linewise_sel {
                    RegKind::Linewise
                } else {
                    RegKind::Charwise
                };
                self.pend.reg = None;
                self.store_reg(
                    Reg {
                        text: replaced,
                        kind,
                    },
                    Why::Delete,
                );
            }
            let start = range.start;
            let end = range.end;
            self.edit(ctx, range, text.clone());
            let c = if reg.kind == RegKind::Linewise {
                start + usize::from(!linewise_sel)
            } else {
                // On the last character put, a whole cluster (a `\r\n` too, ADR 1191).
                t.put_end(start, end, &text)
            };
            self.set_cursor(c, usize::MAX);
            self.finish_command();
            return;
        }
        let l = t.line_of(self.cursor);
        match reg.kind {
            RegKind::Charwise => {
                let at = if after && !t.line_empty(l) {
                    t.next(self.cursor)
                } else {
                    self.cursor
                };
                let text = reg.text.repeat(count);
                self.edit(ctx, at..at, text.clone());
                // After `<C-o>`, the insert goes on after the text, as `gp` leaves the caret
                // (`:help i_CTRL-O`; hardening AH, ADR 1350); before text with a line break,
                // where the put leaves the caret (hardening AL, ADR 1392).
                let c = if gp || (self.return_to_insert && !text.contains('\n')) {
                    at + text.len()
                } else if text.contains('\n') {
                    at
                } else {
                    // On the last character put, a whole cluster (ADR 1191).
                    t.put_end(at, at, &text)
                };
                self.set_cursor(c, usize::MAX);
            }
            RegKind::Linewise => {
                let mut text = reg.text.repeat(count);
                let (at, first) = if after {
                    let e = t.line_end_incl(l);
                    if e == t.len() && !t.ends_with_newline() {
                        // After the last line, which has no line break: the text's own
                        // break, all of a `\r\n` (ADR 1192), goes before it instead.
                        let nl = if text.ends_with("\r\n") { "\r\n" } else { "\n" };
                        text.truncate(text.len() - nl.len().min(text.len()));
                        text.insert_str(0, nl);
                        (e, e + nl.len())
                    } else {
                        (e, e)
                    }
                } else {
                    let s = t.line_start(l);
                    (s, s)
                };
                let lead = text
                    .trim_start_matches('\n')
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .count();
                self.edit(ctx, at..at, text.clone());
                let c = if gp { at + text.len() } else { first + lead };
                self.set_cursor(c, usize::MAX);
            }
            RegKind::Blockwise => {
                let col = if after && !t.line_empty(l) {
                    t.col(self.cursor) + 1
                } else {
                    t.col(self.cursor)
                };
                let rows: Vec<&str> = reg.text.split('\n').collect();
                let width = rows
                    .iter()
                    .map(|r| super::text::str_clusters(r))
                    .max()
                    .unwrap_or(0);
                let last_needed = l + rows.len() - 1;
                let last = t.last_line();
                let span_end_line = last_needed.min(last);
                let span = t.line_start(l)..t.line_end(span_end_line);
                let mut out = String::new();
                for (i, row) in rows.iter().enumerate() {
                    let li = l + i;
                    if i > 0 {
                        out.push('\n');
                    }
                    let line = if li <= last {
                        t.line_text(li)
                    } else {
                        String::new()
                    };
                    // Columns count clusters (ADR 1191).
                    let split = super::text::str_at_cluster(&line, col);
                    let mut s = line[..split].to_owned();
                    for _ in super::text::str_clusters(&s)..col {
                        s.push(' ');
                    }
                    s.push_str(&row.repeat(count));
                    let rest = &line[split..];
                    if !rest.is_empty() {
                        let pad = width.saturating_sub(super::text::str_clusters(row));
                        s.push_str(&" ".repeat(pad));
                        s.push_str(rest);
                    }
                    out.push_str(&s);
                }
                self.edit(ctx, span.clone(), out);
                let c = t.at_col(l, col);
                self.set_cursor(c, usize::MAX);
            }
        }
        self.finish_command();
    }

    /// `J` (`spaces`) and `gJ`: join `count` lines (at least two).
    pub(super) fn join(&mut self, ctx: &Ctx, spaces: bool) {
        let t = Text::new(ctx.text);
        let n = self.pend.count().unwrap_or(2).max(2);
        let l = t.line_of(self.cursor);
        if l >= t.last_line() {
            self.reset_pending();
            return;
        }
        let last = (l + n - 1).min(t.last_line());
        let mut out = t.line_text(l);
        let mut join_at = out.len();
        for li in l + 1..=last {
            let next = t.line_text(li);
            if spaces {
                let trimmed = next.trim_start();
                join_at = out.len();
                let ends_blank = out.ends_with([' ', '\t']) || out.is_empty();
                if !trimmed.is_empty() && !ends_blank && !trimmed.starts_with(')') {
                    out.push(' ');
                }
                out.push_str(trimmed);
            } else {
                join_at = out.len();
                out.push_str(&next);
            }
        }
        let span = t.line_start(l)..t.line_end(last);
        let start = span.start;
        self.edit(ctx, span, out);
        self.set_cursor(start + join_at, usize::MAX);
        self.finish_command();
    }

    /// `~`: toggle the case of `count` characters and move past them.
    pub(super) fn tilde(&mut self, ctx: &Ctx) {
        let t = Text::new(ctx.text);
        let n = self.pend.count().unwrap_or(1);
        let l = t.line_of(self.cursor);
        let e = t.line_end(l);
        if self.cursor >= e {
            self.reset_pending();
            return;
        }
        let mut b = self.cursor;
        for _ in 0..n {
            if b >= e {
                break;
            }
            b = t.next(b);
        }
        let r = self.cursor..b;
        let new = change_case(&t.slice(r.clone()), Op::ToggleCase);
        let len = new.len();
        let last = t.put_end(r.start, r.end, &new);
        self.edit(ctx, r.clone(), new.clone());
        let end = r.start + len;
        // Past the line's last character: stay on it (a whole cluster, ADR 1191).
        let new_e = e + len - r.len();
        let c = if end >= new_e && new_e > t.line_start(l) {
            self.ctrl_o_end.past |= self.return_to_insert;
            last
        } else {
            end
        };
        self.set_cursor(c, usize::MAX);
        self.finish_command();
    }

    /// `r{c}`: replace `count` characters (or the selection's) with `c`.
    pub(super) fn replace_chars(&mut self, ctx: &Ctx, c: char) {
        let t = Text::new(ctx.text);
        if let Mode::Visual(_) = self.mode {
            let region = self.visual_region(ctx);
            self.mode = Mode::Normal;
            // Each cluster is one character; line breaks stay (`:help v_r`; ADR 1191).
            let map = |s: &str| {
                unicode_segmentation::UnicodeSegmentation::graphemes(s, true)
                    .map(|g| {
                        if g.contains(['\n', '\r']) {
                            g.to_owned()
                        } else {
                            c.to_string()
                        }
                    })
                    .collect::<String>()
            };
            let (span, new, start) = match region {
                Region::Chars(r) => (r.clone(), map(&t.slice(r.clone())), r.start),
                Region::Lines(a, b) => {
                    let r = t.line_start(a)..t.line_end(b);
                    (r.clone(), map(&t.slice(r.clone())), r.start)
                }
                Region::Block { lines, cols } => {
                    let span = t.line_start(lines.0)..t.line_end(lines.1);
                    let mut out = String::new();
                    for l in lines.0..=lines.1 {
                        let r = block_cols(&t, l, cols.0, cols.1);
                        out.push_str(&t.slice(t.line_start(l)..r.start));
                        out.push_str(&map(&t.slice(r.clone())));
                        out.push_str(&t.slice(r.end..t.line_end(l)));
                        if l < lines.1 {
                            out.push('\n');
                        }
                    }
                    (span, out, t.at_col(lines.0, cols.0))
                }
            };
            self.edit(ctx, span, new);
            self.set_cursor(start, usize::MAX);
            self.finish_command();
            return;
        }
        let n = self.pend.count().unwrap_or(1);
        let l = t.line_of(self.cursor);
        let e = t.line_end(l);
        let mut b = self.cursor;
        for _ in 0..n {
            if b >= e {
                self.reset_pending();
                return;
            }
            b = t.next(b);
        }
        let r = self.cursor..b;
        if c == '\n' {
            let start = r.start;
            self.edit(ctx, r, "\n".to_owned());
            self.set_cursor(start + 1, usize::MAX);
        } else {
            let new: String = std::iter::repeat_n(c, n).collect();
            let c = t.put_end(r.start, r.end, &new);
            self.edit(ctx, r, new);
            self.set_cursor(c, usize::MAX);
        }
        self.finish_command();
    }

    /// Visual block `I` / `A`.
    pub(super) fn block_insert(
        &mut self,
        ctx: &Ctx,
        lines: (usize, usize),
        cols: (usize, usize),
        append: bool,
    ) {
        let to_eol = append && cols.1 == usize::MAX;
        let col = if append {
            cols.1.saturating_add(1)
        } else {
            cols.0
        };
        self.block_insert_at(ctx, lines, col, append, to_eol);
    }

    /// Starts an insert on the first line of a block; Esc copies it to the other lines.
    pub(super) fn block_insert_at(
        &mut self,
        ctx: &Ctx,
        lines: (usize, usize),
        col: usize,
        append: bool,
        to_eol: bool,
    ) {
        let t = Text::new(ctx.text);
        let l = lines.0;
        let line_len = super::text::str_clusters(&t.line_text(l));
        let at = if to_eol {
            t.line_end(l)
        } else if append && col > line_len {
            // `A` past a short line: pad it.
            let pad = " ".repeat(col - line_len);
            let e = t.line_end(l);
            self.edit(ctx, e..e, pad.clone());
            e + pad.len()
        } else {
            t.at_col(l, col).min(t.line_end(l))
        };
        self.start_insert_with(ctx, at, 1);
        if let Some(s) = &mut self.insert {
            s.block = Some(BlockInsert {
                first: lines.0,
                last: lines.1,
                col,
                to_eol,
                append,
            });
        }
    }

    /// Opens a line below (`o`) or above (`O`) with Elixir's indentation and inserts there.
    pub(super) fn open_line(&mut self, ctx: &Ctx, below: bool) {
        let t = Text::new(ctx.text);
        let l = t.line_of(self.cursor);
        let sw = self.options.shiftwidth;
        let indent = if below && ctx.elixir {
            indent::after_line(&t, l, sw)
        } else {
            t.indent(l)
        };
        let (at, text, cursor) = if below {
            let e = t.line_end(l);
            (e, format!("\n{indent}"), e + 1 + indent.len())
        } else {
            let s = t.line_start(l);
            (s, format!("{indent}\n"), s + indent.len())
        };
        self.edit(ctx, at..at, text);
        self.start_insert(ctx, cursor);
        if let Some(s) = &mut self.insert {
            s.repeat_prefix = format!("\n{indent}");
        }
    }
}
