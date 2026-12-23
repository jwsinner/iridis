//! The command line: `:` commands (ADR 0679) and `/` `?` searches, with incremental
//! search, a `:s` preview (its matches highlighted and counted as it is typed), `<Tab>`
//! completion, history and `<C-r>`.

use super::engine::{CmdKind, Ctx, Effect, ExEffect, Highlight, Mode, Mot, Op, Scroll, Vim};
use super::ex::{self, Addr, Cmd, LineRange, Spec};
use super::keys::{Code, Key};
use super::ops::Region;
use super::search;
use super::text::Text;

/// The most history lines kept.
const HISTORY: usize = 100;
/// The most matches a `:s` preview highlights.
const PREVIEW_CAP: usize = 10_000;

impl Vim {
    /// Opens the command line (from normal, visual or operator-pending mode).
    pub(super) fn open_cmdline(&mut self, kind: CmdKind, ctx: &Ctx) {
        let visual = match self.mode {
            Mode::Visual(_) if kind != CmdKind::Ex => {
                self.save_visual_marks(ctx);
                Some(self.visual)
            }
            _ => None,
        };
        let mut saved = std::mem::take(&mut self.pend);
        saved.typed.clear();
        self.cmdline = super::engine::Cmdline {
            origin: self.cursor,
            saved,
            visual,
            ..Default::default()
        };
        self.mode = Mode::Cmdline(kind);
    }

    fn close_cmdline(&mut self) -> super::engine::Cmdline {
        let c = std::mem::take(&mut self.cmdline);
        self.mode = Mode::Normal;
        c
    }

    /// A key on the command line.
    pub(super) fn cmdline_key(&mut self, k: Key, ctx: &Ctx) {
        let Mode::Cmdline(kind) = self.mode else {
            return;
        };
        if self.cmdline.ctrl_r {
            self.cmdline.ctrl_r = false;
            let t = Text::new(ctx.text);
            let text = match k.code {
                Code::Char('w') if k.ctrl => {
                    let extra = Self::extra(ctx);
                    let c = self.cmdline.origin.min(t.len());
                    let (mut s, mut e) = (c, c);
                    let l = t.line_of(c);
                    while s > t.line_start(l)
                        && t.char_at(t.prev(s))
                            .is_some_and(|x| super::motion::is_word_char(x, extra))
                    {
                        s = t.prev(s);
                    }
                    while e < t.line_end(l)
                        && t.char_at(e)
                            .is_some_and(|x| super::motion::is_word_char(x, extra))
                    {
                        e = t.next(e);
                    }
                    Some(t.slice(s..e))
                }
                Code::Char(c) if !k.ctrl => {
                    let name = if c == '"' { None } else { Some(c) };
                    match c {
                        '/' => Some(self.registers.last_search.clone()),
                        ':' => Some(self.registers.last_cmd.clone()),
                        _ => self
                            .registers
                            .get(name, self.options.unnamedplus, ctx.clipboard)
                            .map(|r| r.text),
                    }
                }
                _ => None,
            };
            if let Some(x) = text {
                self.cmdline.text.push_str(x.lines().next().unwrap_or(""));
                self.preview(kind, ctx);
            }
            return;
        }
        if k.is_escape() || k == Key::ctrl('c') {
            self.cancel_cmdline(ctx);
            return;
        }
        if k.ctrl && !k.alt && !k.cmd {
            match k.code {
                Code::Char('r') => self.cmdline.ctrl_r = true,
                Code::Char('u') => {
                    self.cmdline.text.clear();
                    self.preview(kind, ctx);
                }
                Code::Char('w') => {
                    let s = &mut self.cmdline.text;
                    let trimmed = s.trim_end().len();
                    s.truncate(trimmed);
                    let cut = s
                        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(0, |i| i + 1);
                    let cut = if cut == s.len() {
                        s.len().saturating_sub(1)
                    } else {
                        cut
                    };
                    while !s.is_char_boundary(cut.min(s.len())) {
                        s.pop();
                    }
                    s.truncate(cut);
                    self.preview(kind, ctx);
                }
                Code::Char('h') => self.cmdline_backspace(kind, ctx),
                Code::Char('n') => self.history_move(kind, false),
                Code::Char('p') => self.history_move(kind, true),
                _ => {}
            }
            return;
        }
        match k.code {
            Code::Enter => self.run_cmdline(kind, ctx),
            Code::Backspace => self.cmdline_backspace(kind, ctx),
            Code::Tab if kind == CmdKind::Ex => self.complete(ctx, !k.shift),
            Code::Up => self.history_move(kind, true),
            Code::Down => self.history_move(kind, false),
            Code::Char(c) if !k.alt && !k.cmd => {
                self.cmdline.text.push(c);
                self.cmdline.completions.clear();
                self.cmdline.completion_ix = None;
                self.cmdline.history_ix = None;
                self.preview(kind, ctx);
            }
            _ => {}
        }
    }

    fn cmdline_backspace(&mut self, kind: CmdKind, ctx: &Ctx) {
        if self.cmdline.text.is_empty() {
            self.cancel_cmdline(ctx);
            return;
        }
        self.cmdline.text.pop();
        self.cmdline.completions.clear();
        self.cmdline.completion_ix = None;
        self.preview(kind, ctx);
    }

    /// Esc: back where the command line was opened.
    fn cancel_cmdline(&mut self, ctx: &Ctx) {
        let c = self.close_cmdline();
        let t = Text::new(ctx.text);
        self.reset_pending();
        if let Some(v) = c.visual {
            self.visual = v;
            self.mode = Mode::Visual(v.kind);
            self.show_visual(ctx);
        } else {
            let at = Self::clamp_normal(&t, c.origin.min(t.len()));
            self.set_cursor(at, t.len());
        }
        self.restore_highlight();
    }

    fn history_move(&mut self, kind: CmdKind, back: bool) {
        let hist = if kind == CmdKind::Ex {
            &self.history
        } else {
            &self.search_history
        };
        if hist.is_empty() {
            return;
        }
        let ix = match (self.cmdline.history_ix, back) {
            (None, true) => Some(hist.len() - 1),
            (None, false) => None,
            (Some(0), true) => Some(0),
            (Some(i), true) => Some(i - 1),
            (Some(i), false) if i + 1 < hist.len() => Some(i + 1),
            (Some(_), false) => None,
        };
        self.cmdline.text = ix.map(|i| hist[i].clone()).unwrap_or_default();
        self.cmdline.history_ix = ix;
    }

    /// The line range a command's addresses name, 0-based (`None`: an address is bad).
    fn resolve(
        &mut self,
        ctx: &Ctx,
        range: &LineRange,
        default_all: bool,
    ) -> Option<(usize, usize)> {
        let t = Text::new(ctx.text);
        let cur = t.line_of(self.cmdline_origin_or_cursor());
        let one = |me: &mut Self, s: &Spec| -> Option<usize> {
            let base = match s.addr {
                Addr::Line(n) => n.saturating_sub(1) as isize,
                Addr::Current => cur as isize,
                Addr::Last => t.last_line() as isize,
                Addr::Mark(c) => match me.marks.get(&(ctx.buffer, c)) {
                    Some(b) => t.line_of((*b).min(t.len())) as isize,
                    None => {
                        me.error("E20: Mark not set");
                        return None;
                    }
                },
            };
            Some((base + s.offset).clamp(0, t.last_line() as isize) as usize)
        };
        match range {
            LineRange::None if default_all => Some((0, t.last_line())),
            LineRange::None => Some((cur, cur)),
            LineRange::All => Some((0, t.last_line())),
            LineRange::One(s) => one(self, s).map(|l| (l, l)),
            LineRange::Two(a, b) => {
                let a = one(self, a)?;
                let b = one(self, b)?;
                Some((a.min(b), a.max(b)))
            }
        }
    }

    fn cmdline_origin_or_cursor(&self) -> usize {
        self.cursor
    }

    /// Incremental search, and the `:s` preview.
    fn preview(&mut self, kind: CmdKind, ctx: &Ctx) {
        let text = self.cmdline.text.clone();
        match kind {
            CmdKind::SearchForward | CmdKind::SearchBackward => {
                if !self.options.incsearch {
                    return;
                }
                let t = Text::new(ctx.text);
                let origin = self.cmdline.origin.min(t.len());
                let pat = search_pattern(&text);
                let found = (!pat.is_empty())
                    .then(|| search::compile(pat, self.case_rules()))
                    .flatten()
                    .and_then(|p| {
                        let hay = search::flat(ctx.text);
                        search::find(
                            &hay,
                            &p,
                            origin,
                            kind == CmdKind::SearchBackward,
                            self.options.wrapscan,
                        )
                        .map(|(r, _)| (p, r))
                    });
                match found {
                    Some((p, r)) => {
                        self.emit(Effect::Highlight(Some(Highlight {
                            pattern: p,
                            within: None,
                        })));
                        if self.cmdline.visual.is_none() {
                            self.cursor = r.start;
                            self.expected = Some(r.start);
                            self.emit(Effect::Cursor(r.start));
                            self.emit(Effect::Scroll(Scroll::Lines(0)));
                        }
                    }
                    None => {
                        self.emit(Effect::Highlight(None));
                        if self.cmdline.visual.is_none() && self.cursor != origin {
                            self.cursor = origin;
                            self.expected = Some(origin);
                            self.emit(Effect::Cursor(origin));
                        }
                    }
                }
            }
            CmdKind::Ex => {
                let Ok(parsed) = ex::parse(&text) else {
                    self.restore_highlight();
                    return;
                };
                let Cmd::Substitute {
                    pattern: Some(p), ..
                } = &parsed.cmd
                else {
                    self.restore_highlight();
                    return;
                };
                if p.is_empty() {
                    return;
                }
                let saved = self.cursor;
                self.cursor = self.cmdline.origin;
                let lines = self.resolve(ctx, &parsed.range, false);
                self.cursor = saved;
                let (Some((l1, l2)), Some(pat)) = (lines, search::compile(p, self.case_rules()))
                else {
                    return;
                };
                let t = Text::new(ctx.text);
                let within = t.line_start(l1)..t.line_end(l2);
                let hay = search::flat(ctx.text);
                let n = search::matches_in(&hay, &pat, within.clone(), PREVIEW_CAP).len();
                self.emit(Effect::Highlight(Some(Highlight {
                    pattern: pat,
                    within: Some(within),
                })));
                self.message(match n {
                    0 => "no match".to_owned(),
                    1 => "1 match".to_owned(),
                    n => format!("{n} matches"),
                });
            }
        }
    }

    /// `<Tab>`: command names, then file names after `:e`, then `:set` options.
    fn complete(&mut self, ctx: &Ctx, forward: bool) {
        if self.cmdline.completions.is_empty() {
            let text = self.cmdline.text.clone();
            let (head, word) = match text.rfind(' ') {
                Some(i) => (&text[..=i], &text[i + 1..]),
                None => ("", text.as_str()),
            };
            let cands: Vec<String> = if head.is_empty() {
                let w = word.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
                ex::NAMES
                    .iter()
                    .filter(|n| n.starts_with(w))
                    .map(|n| n.to_string())
                    .collect()
            } else {
                let cmd = head.trim();
                if matches!(
                    cmd,
                    "e" | "e!" | "edit" | "edit!" | "sp" | "vsp" | "split" | "vsplit"
                ) {
                    (ctx.paths)(word)
                } else if matches!(cmd, "set" | "se") {
                    const OPTS: &[&str] = &[
                        "ignorecase",
                        "noignorecase",
                        "smartcase",
                        "nosmartcase",
                        "hlsearch",
                        "nohlsearch",
                        "incsearch",
                        "noincsearch",
                        "wrapscan",
                        "nowrapscan",
                        "shiftwidth=",
                        "clipboard=",
                        "timeoutlen=",
                    ];
                    OPTS.iter()
                        .filter(|o| o.starts_with(word))
                        .map(|o| o.to_string())
                        .collect()
                } else {
                    Vec::new()
                }
            };
            if cands.is_empty() {
                return;
            }
            self.cmdline.completions = cands;
            self.cmdline.completion_ix = None;
            self.cmdline.history_ix = Some(usize::MAX);
            // The text before the word being completed.
            let prefix = if head.is_empty() {
                let w = word.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
                text[..text.len() - w.len()].to_owned()
            } else {
                head.to_owned()
            };
            self.cmdline.text = prefix.clone();
            self.cmdline.completion_prefix = prefix;
        }
        let n = self.cmdline.completions.len();
        let ix = match (self.cmdline.completion_ix, forward) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.cmdline.completion_ix = Some(ix);
        self.cmdline.text = format!(
            "{}{}",
            self.cmdline.completion_prefix, self.cmdline.completions[ix]
        );
    }

    /// Enter.
    fn run_cmdline(&mut self, kind: CmdKind, ctx: &Ctx) {
        let line = self.cmdline.text.clone();
        if kind != CmdKind::Ex {
            self.run_search(kind, ctx, &line);
            return;
        }
        let c = self.close_cmdline();
        self.cursor = c.origin;
        if line.trim().is_empty() {
            self.reset_pending();
            return;
        }
        push_history(&mut self.history, &line);
        self.registers.last_cmd = line.clone();
        self.restore_highlight();
        match ex::parse(&line) {
            Ok(p) => self.run_ex(ctx, p, c.from_visual),
            Err(e) => self.error(e),
        }
        if self.mode == Mode::Normal {
            self.finish_command();
        }
    }

    fn run_search(&mut self, kind: CmdKind, ctx: &Ctx, line: &str) {
        let c = self.close_cmdline();
        let back = kind == CmdKind::SearchBackward;
        let mut pat = search_pattern(line).to_owned();
        if pat.is_empty() {
            match &self.last_search {
                Some((p, _)) => pat = p.clone(),
                None => {
                    self.error("E35: No previous regular expression");
                    self.restore_cursor_after_search(ctx, &c);
                    return;
                }
            }
        } else {
            push_history(&mut self.search_history, &pat);
        }
        self.last_search = Some((pat.clone(), back));
        self.registers.last_search = pat.clone();
        self.hl_on = true;
        self.emit_highlight(&pat);
        // What was typed before the `/` (an operator, a count) completes now.
        self.pend = c.saved;
        let prompt = if back { '?' } else { '/' };
        let _ = prompt;
        self.pend.dot.extend(line.chars().map(Key::ch));
        self.pend.dot.push(Key::ENTER);
        self.cursor = c.origin;
        if let Some(v) = c.visual {
            self.visual = v;
            self.mode = Mode::Visual(v.kind);
        }
        let t = Text::new(ctx.text);
        if c.visual.is_none() && self.pend.op.is_none() {
            // Back at the origin before the jump (the preview moved the caret).
            let o = c.origin.min(t.len());
            self.cursor = o;
            self.expected = Some(o);
        }
        let had_op = self.pend.op.is_some();
        self.motion(Mot::Search { pattern: pat, back }, ctx);
        if !had_op && self.cursor == c.origin && c.visual.is_none() {
            // Not found: the caret back where it was.
            let o = Self::clamp_normal(&t, c.origin.min(t.len()));
            self.set_cursor(o, t.len());
        }
    }

    fn restore_cursor_after_search(&mut self, ctx: &Ctx, c: &super::engine::Cmdline) {
        let t = Text::new(ctx.text);
        self.reset_pending();
        if let Some(v) = c.visual {
            self.visual = v;
            self.mode = Mode::Visual(v.kind);
            self.show_visual(ctx);
        } else {
            let o = Self::clamp_normal(&t, c.origin.min(t.len()));
            self.set_cursor(o, t.len());
        }
    }

    fn run_ex(&mut self, ctx: &Ctx, p: ex::Parsed, from_visual: bool) {
        let t = Text::new(ctx.text);
        let _ = from_visual;
        match p.cmd {
            Cmd::Write { all } => self.emit(Effect::Ex(if all {
                ExEffect::SaveAll
            } else {
                ExEffect::Save
            })),
            Cmd::Quit { force, all } => {
                if all {
                    self.emit(Effect::Ex(ExEffect::Quit { force }));
                } else if ctx.dirty && !force {
                    self.error("E37: No write since last change (add ! to override)");
                } else {
                    self.emit(Effect::Ex(ExEffect::Close { force }));
                }
            }
            Cmd::WriteQuit { all, if_changed } => self.emit(Effect::Ex(if all {
                ExEffect::SaveQuitAll
            } else {
                ExEffect::SaveClose { if_changed }
            })),
            Cmd::Edit { path, force } => match path {
                Some(p) if !p.is_empty() => self.emit(Effect::Ex(ExEffect::Open(p))),
                _ if force => self.emit(Effect::Ex(ExEffect::Reload)),
                _ => {}
            },
            Cmd::Goto => {
                let Some((_, l)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                self.push_jump(ctx.buffer, self.cursor);
                let b = t.first_non_blank(l);
                self.set_cursor(b, t.len());
            }
            Cmd::NoHighlight => {
                self.hl_on = false;
                self.emit(Effect::Highlight(None));
            }
            Cmd::Split { vertical, path } => {
                self.emit(Effect::Ex(ExEffect::Split { vertical, path }))
            }
            Cmd::Substitute {
                pattern,
                replacement,
                flags,
            } => {
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                self.run_substitute(ctx, l1, l2, pattern, replacement, flags);
            }
            Cmd::RepeatSubstitute => {
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                self.run_substitute(ctx, l1, l2, None, None, String::new());
            }
            Cmd::Delete { reg } | Cmd::Yank { reg } => {
                let op = if matches!(p.cmd, Cmd::Delete { .. }) {
                    Op::Delete
                } else {
                    Op::Yank
                };
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                self.pend.reg = reg;
                self.cursor = t.line_start(l1);
                self.apply_op(op, Region::Lines(l1, l2), ctx);
            }
            Cmd::Move { ref dest } | Cmd::Copy { ref dest } => {
                let copy = matches!(p.cmd, Cmd::Copy { .. });
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                // `:m 0` puts the lines first; otherwise after line `dest`.
                let after = if matches!(dest.addr, Addr::Line(0)) && dest.offset == 0 {
                    None
                } else {
                    match self.resolve(ctx, &LineRange::One(dest.clone()), false) {
                        Some((d, _)) => Some(d),
                        None => return,
                    }
                };
                if !copy && after.is_some_and(|d| d >= l1 && d < l2) {
                    self.error("E134: Cannot move a range of lines into itself");
                    return;
                }
                self.move_lines(ctx, l1, l2, after, copy);
            }
            Cmd::Shift { right, times } => {
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                let op = if right { Op::Indent } else { Op::Outdent };
                self.line_op(op, l1, l2, times.max(1), ctx, &t);
            }
            Cmd::Join => {
                let Some((l1, l2)) = self.resolve(ctx, &p.range, false) else {
                    return;
                };
                self.cursor = t.line_start(l1);
                self.pend.count1 = Some((l2 - l1 + 1).max(2));
                self.join(ctx, true);
            }
            Cmd::Set(s) => self.set_option(&s),
            Cmd::Registers => {
                let list: Vec<String> = self
                    .registers
                    .list()
                    .into_iter()
                    .map(|(c, text)| {
                        format!(
                            "\"{c} {}",
                            text.replace('\n', "^J")
                                .chars()
                                .take(40)
                                .collect::<String>()
                        )
                    })
                    .collect();
                if list.is_empty() {
                    self.message("No registers set");
                } else {
                    self.message(list.join("  "));
                }
            }
            Cmd::Marks => {
                let mut marks: Vec<(char, usize)> = self
                    .marks
                    .iter()
                    .filter(|((b, _), _)| *b == ctx.buffer)
                    .map(|((_, c), p)| (*c, *p))
                    .collect();
                marks.sort();
                let list: Vec<String> = marks
                    .into_iter()
                    .map(|(c, p)| {
                        format!(
                            "{c} {}:{}",
                            t.line_of(p.min(t.len())) + 1,
                            t.col(p.min(t.len()))
                        )
                    })
                    .collect();
                if list.is_empty() {
                    self.message("No marks set");
                } else {
                    self.message(list.join("  "));
                }
            }
            Cmd::NextTab => self.emit(Effect::Ex(ExEffect::NextTab)),
            Cmd::PrevTab => self.emit(Effect::Ex(ExEffect::PrevTab)),
            Cmd::CloseTab { force } => {
                if ctx.dirty && !force {
                    self.error("E89: No write since last change (add ! to override)");
                } else {
                    self.emit(Effect::Ex(ExEffect::Close { force }));
                }
            }
            Cmd::Help => self
                .message("Vim mode: see the Vim mode page in the docs (Help → Keys for this view)"),
        }
    }

    /// `:m` and `:t`: lines `l1..=l2` after line `after` (`None`: before the first line).
    fn move_lines(&mut self, ctx: &Ctx, l1: usize, l2: usize, after: Option<usize>, copy: bool) {
        let t = Text::new(ctx.text);
        let mut block = t.slice(t.line_start(l1)..t.line_end(l2));
        block.push('\n');
        let insert_line_start = |d: Option<usize>| -> usize {
            match d {
                None => 0,
                Some(d) => t.line_end_incl(d),
            }
        };
        let at = insert_line_start(after);
        let ends_without_newline =
            at == t.len() && !t.is_empty() && t.char_at(t.len() - 1) != Some('\n');
        let ins = if ends_without_newline {
            format!("\n{}", block.trim_end_matches('\n'))
        } else {
            block.clone()
        };
        if copy {
            self.edit(ctx, at..at, ins.clone());
            let first = if ends_without_newline { at + 1 } else { at };
            let last_line_start = first
                + ins.trim_end_matches('\n').rfind('\n').map_or(0, |i| i + 1)
                - usize::from(ends_without_newline);
            self.set_cursor(last_line_start.max(first), usize::MAX);
            return;
        }
        // A move: rebuild the span from the first line touched to the last.
        let lines: Vec<String> = (0..=t.last_line()).map(|l| t.line_text(l)).collect();
        let moved: Vec<String> = lines[l1..=l2].to_vec();
        let mut rest: Vec<String> = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < l1 || *i > l2)
            .map(|(_, s)| s.clone())
            .collect();
        let pos = match after {
            None => 0,
            Some(d) if d < l1 => d + 1,
            Some(d) => d + 1 - moved.len(),
        };
        for (i, m) in moved.iter().enumerate() {
            rest.insert(pos + i, m.clone());
        }
        let lo = l1.min(pos);
        let hi = l2.max(pos + moved.len() - 1);
        let span = t.line_start(lo)..t.line_end(hi);
        let new = rest[lo..=hi].join("\n");
        let start = span.start;
        self.edit(ctx, span, new.clone());
        // The cursor on the last moved line.
        let mut b = start;
        for (i, l) in rest[lo..=hi].iter().enumerate() {
            if lo + i == pos + moved.len() - 1 {
                break;
            }
            b += l.len() + 1;
        }
        let lead =
            rest[pos + moved.len() - 1].len() - rest[pos + moved.len() - 1].trim_start().len();
        self.set_cursor(b + lead, usize::MAX);
    }

    /// `:set`.
    fn set_option(&mut self, s: &str) {
        for item in s.split_whitespace() {
            let (name, value) = match item.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (item, None),
            };
            let (name, on) = match name.strip_prefix("no") {
                Some(n) if value.is_none() && n != "ne" => (n, false),
                _ => (name.trim_end_matches('!'), true),
            };
            let o = &mut self.options;
            match (name, value) {
                ("ignorecase" | "ic", None) => o.ignorecase = on,
                ("smartcase" | "scs", None) => o.smartcase = on,
                ("hlsearch" | "hls", None) => {
                    o.hlsearch = on;
                    if !on {
                        self.emit(Effect::Highlight(None));
                    }
                }
                ("incsearch" | "is", None) => o.incsearch = on,
                ("wrapscan" | "ws", None) => o.wrapscan = on,
                ("shiftwidth" | "sw", Some(v)) => match v.parse::<usize>() {
                    Ok(n) if (1..=16).contains(&n) => o.shiftwidth = n,
                    _ => self.error(format!("E487: Argument must be positive: {item}")),
                },
                ("clipboard" | "cb", Some(v)) => {
                    o.unnamedplus = v.split(',').any(|x| x == "unnamedplus" || x == "unnamed")
                }
                ("timeoutlen" | "tm", Some(v)) => match v.parse::<u64>() {
                    Ok(n) => o.timeoutlen = n.min(10_000),
                    _ => self.error(format!("E521: Number required after =: {item}")),
                },
                _ => self.error(format!("E518: Unknown option: {item}")),
            }
        }
    }

    /// `:s` and `&`: lines `l1..=l2`. `None`s take the last substitution's pattern and
    /// replacement; an empty pattern is the last search.
    pub(super) fn run_substitute(
        &mut self,
        ctx: &Ctx,
        l1: usize,
        l2: usize,
        pat: Option<String>,
        rep: Option<String>,
        flags: String,
    ) {
        let t = Text::new(ctx.text);
        let last = self.last_sub.clone();
        let pattern = match pat {
            Some(p) if !p.is_empty() => p,
            Some(_) => match &self.last_search {
                Some((p, _)) => p.clone(),
                None => {
                    self.error("E35: No previous regular expression");
                    return;
                }
            },
            None => match &last {
                Some((p, _, _)) => p.clone(),
                None => {
                    self.error("E35: No previous regular expression");
                    return;
                }
            },
        };
        let replacement = match rep {
            Some(r) => r,
            None => last.as_ref().map(|l| l.1.clone()).unwrap_or_default(),
        };
        let mut flags = flags;
        if let Some(rest) = flags.strip_prefix('&') {
            flags = format!("{}{}", last.as_ref().map_or("", |l| l.2.as_str()), rest);
        }
        let mut global = false;
        let mut rules = self.case_rules();
        let mut count_only = false;
        for f in flags.chars() {
            match f {
                'g' => global = !global,
                'i' => {
                    rules.ignorecase = true;
                    rules.smartcase = false;
                }
                'I' => {
                    rules.ignorecase = false;
                    rules.smartcase = false;
                }
                'n' => count_only = true,
                // `c` (confirm each) is not offered: every match is replaced.
                'c' | 'e' => {}
                _ => {
                    self.error(format!("E488: Trailing characters: {f}"));
                    return;
                }
            }
        }
        self.last_sub = Some((pattern.clone(), replacement.clone(), flags.clone()));
        self.last_search = Some((pattern.clone(), false));
        self.registers.last_search = pattern.clone();
        let Some(p) = search::compile(&pattern, rules) else {
            self.error(format!("E486: Pattern not found: {pattern}"));
            return;
        };
        let span = t.line_start(l1)..t.line_end(l2);
        let old = t.slice(span.clone());
        let (new, n, lines) = ex::substitute(&old, &p.regex, &replacement, global);
        if n == 0 {
            if !flags.contains('e') {
                self.error(format!("E486: Pattern not found: {pattern}"));
            }
            return;
        }
        if count_only {
            self.message(format!(
                "{n} match{} on {lines} line{}",
                if n == 1 { "" } else { "es" },
                if lines == 1 { "" } else { "s" }
            ));
            return;
        }
        let start = span.start;
        self.edit(ctx, span, new.clone());
        self.hl_on = true;
        self.emit_highlight(&pattern);
        // The cursor at the start of the last line changed.
        let last_line_start = new.rfind('\n').map_or(0, |i| i + 1);
        let changed_last = {
            let old_lines: Vec<&str> = old.split('\n').collect();
            let new_lines: Vec<&str> = new.split('\n').collect();
            let mut at = 0;
            let mut found = last_line_start;
            for (i, nl) in new_lines.iter().enumerate() {
                if old_lines.get(i) != Some(nl) {
                    found = at;
                }
                at += nl.len() + 1;
            }
            found
        };
        let _ = last_line_start;
        let line = &new[changed_last..];
        let line = line.split('\n').next().unwrap_or("");
        let lead = line.len() - line.trim_start().len();
        self.set_cursor(start + changed_last + lead, usize::MAX);
        if n > 2 {
            self.message(format!(
                "{n} substitutions on {lines} line{}",
                if lines == 1 { "" } else { "s" }
            ));
        }
    }
}

/// A search's pattern without an offset (`/foo/e`: offsets are not offered).
fn search_pattern(line: &str) -> &str {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'/' => return &line[..i],
            _ => i += 1,
        }
    }
    line
}

fn push_history(h: &mut Vec<String>, line: &str) {
    h.retain(|x| x != line);
    h.push(line.to_owned());
    if h.len() > HISTORY {
        h.remove(0);
    }
}
