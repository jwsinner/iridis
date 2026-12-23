//! Reading an `init.lua` or `init.vim` without Neovim (ADR 0747): only what is written
//! out literally, never run.
//!
//! - **Lua:** `vim.keymap.set(…)`, `vim.api.nvim_set_keymap(…)`, helpers defined in the
//!   file that call them (`local map = vim.keymap.set`, kickstart's
//!   `local map = function(keys, func, desc, mode) … end`), lazy.nvim `keys = { … }` specs,
//!   `vim.g.mapleader`, `vim.o.x = …`/`vim.opt.x = …`, and Vim script in `vim.cmd`.
//! - **Vim script:** the map commands, `let mapleader`, `set`.
//! - **Files:** opened from disk, `require("config.keymaps")` and lazy.nvim's
//!   `{ import = "plugins" }` are followed inside the config's `lua/` folder.
//!
//! Anything else is left alone: a computed key or mode, a mapping made in a loop, a plugin's
//! own defaults. The reader never fails; what it could not read is counted in its notes.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::model::{Callback, Dump, KeySpec, RawMap};

/// At most this many files are read when following requires.
const MAX_FILES: usize = 200;
/// At most this many bytes in all.
const MAX_BYTES: usize = 4 << 20;
/// A callback's text is kept up to this length.
const BODY_CHARS: usize = 600;

/// The result: a dump (no Neovim version) and what could not be read.
#[derive(Debug, Default)]
pub struct Read {
    /// What was read, as a dump (no Neovim version).
    pub dump: Dump,
    /// What could not be read, for the report.
    pub notes: Vec<String>,
    /// Files read (relative to the config folder).
    pub files: Vec<String>,
}

// --- Lua tokens -------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum T {
    Name(String),
    Str(String),
    Num(f64),
    /// Punctuation and operators.
    P(&'static str),
}

#[derive(Clone, Debug)]
struct Tok {
    t: T,
    /// Byte range in the source.
    start: usize,
    end: usize,
    line: u32,
}

const PUNCT: &[&str] = &[
    "...", "..", "==", "~=", "<=", ">=", "::", "//", "<<", ">>", "(", ")", "{", "}", "[", "]", ",",
    "=", ".", ":", ";", "+", "-", "*", "/", "%", "^", "#", "<", ">", "&", "|", "~",
];

/// The level of a long bracket at `s` (`[[` → 0, `[==[` → 2).
fn long_open(s: &[u8]) -> Option<usize> {
    if s.first() != Some(&b'[') {
        return None;
    }
    let eq = s[1..].iter().take_while(|c| **c == b'=').count();
    (s.get(1 + eq) == Some(&b'[')).then_some(eq)
}

fn long_close(s: &[u8], from: usize, level: usize) -> Option<usize> {
    let mut i = from;
    while i < s.len() {
        if s[i] == b']' {
            let eq = s[i + 1..].iter().take_while(|c| **c == b'=').count();
            if eq == level && s.get(i + 1 + eq) == Some(&b']') {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn unescape(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some(d) if d.is_ascii_digit() => {
                let mut n = d.to_digit(10).unwrap_or(0);
                for _ in 0..2 {
                    match it.peek().and_then(|c| c.to_digit(10)) {
                        Some(x) => {
                            n = n * 10 + x;
                            it.next();
                        }
                        None => break,
                    }
                }
                if let Some(ch) = char::from_u32(n) {
                    out.push(ch);
                }
            }
            Some(o) => {
                out.push('\\');
                out.push(o);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn lex(src: &str) -> Vec<Tok> {
    let s = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1u32;
    while i < s.len() {
        let c = s[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Comments.
        if s[i..].starts_with(b"--") {
            if let Some(level) = long_open(&s[i + 2..]) {
                let from = i + 2 + level + 2;
                let end = long_close(s, from, level).map_or(s.len(), |e| e + level + 2);
                line += s[i..end.min(s.len())]
                    .iter()
                    .filter(|b| **b == b'\n')
                    .count() as u32;
                i = end;
            } else {
                while i < s.len() && s[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        let start = i;
        let l0 = line;
        if c == b'"' || c == b'\'' {
            let mut j = i + 1;
            while j < s.len() && s[j] != c && s[j] != b'\n' {
                if s[j] == b'\\' {
                    j += 1;
                }
                j += 1;
            }
            let raw = src.get(i + 1..j.min(s.len())).unwrap_or("");
            out.push(Tok {
                t: T::Str(unescape(raw)),
                start,
                end: (j + 1).min(s.len()),
                line: l0,
            });
            i = j + 1;
            continue;
        }
        if let Some(level) = long_open(&s[i..]) {
            let from = i + level + 2;
            let end = long_close(s, from, level).unwrap_or(s.len());
            let mut body = src.get(from..end).unwrap_or("");
            if let Some(b) = body.strip_prefix('\n') {
                body = b;
            }
            line += s[i..end].iter().filter(|b| **b == b'\n').count() as u32;
            out.push(Tok {
                t: T::Str(body.to_owned()),
                start,
                end: (end + level + 2).min(s.len()),
                line: l0,
            });
            i = end + level + 2;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let mut j = i;
            while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'_') {
                j += 1;
            }
            out.push(Tok {
                t: T::Name(src[i..j].to_owned()),
                start,
                end: j,
                line: l0,
            });
            i = j;
            continue;
        }
        if c.is_ascii_digit() {
            let mut j = i;
            while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'.') {
                j += 1;
            }
            out.push(Tok {
                t: T::Num(src[i..j].parse().unwrap_or(0.0)),
                start,
                end: j,
                line: l0,
            });
            i = j;
            continue;
        }
        if let Some(p) = PUNCT.iter().find(|p| s[i..].starts_with(p.as_bytes())) {
            out.push(Tok {
                t: T::P(p),
                start,
                end: i + p.len(),
                line: l0,
            });
            i += p.len();
            continue;
        }
        // Anything else (non-ASCII outside strings): skip it.
        i += src[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

// --- Lua reading ------------------------------------------------------------------------

/// How a mapping helper's parameters feed `vim.keymap.set`.
#[derive(Clone, Debug, Default)]
struct Helper {
    mode: Option<usize>,
    lhs: usize,
    rhs: usize,
    desc: Option<usize>,
    /// Text put before the description (`'LSP: ' .. desc`).
    desc_prefix: String,
    /// The mode when the parameter is nil (`mode = mode or 'n'`).
    default_mode: Option<Vec<String>>,
    /// `vim.api.nvim_set_keymap`'s order is the same; the opts are a table either way.
    opts: Option<usize>,
    /// The helper's own call makes buffer-local mappings.
    buffer: bool,
}

impl Helper {
    fn standard() -> Helper {
        Helper {
            mode: Some(0),
            lhs: 1,
            rhs: 2,
            desc: None,
            desc_prefix: String::new(),
            default_mode: None,
            opts: Some(3),
            buffer: false,
        }
    }
}

struct Lua<'a> {
    src: &'a str,
    toks: Vec<Tok>,
    file: String,
    helpers: HashMap<String, Helper>,
    /// `local builtin = require 'telescope.builtin'`.
    modules: HashMap<String, String>,
    leader: Option<String>,
    unread: usize,
}

/// A table field or argument: its tokens.
type Span = std::ops::Range<usize>;

impl<'a> Lua<'a> {
    fn is(&self, i: usize, p: &str) -> bool {
        matches!(self.toks.get(i), Some(Tok { t: T::P(q), .. }) if *q == p)
    }

    fn name(&self, i: usize) -> Option<&str> {
        match self.toks.get(i) {
            Some(Tok { t: T::Name(n), .. }) => Some(n),
            _ => None,
        }
    }

    fn str_at(&self, span: &Span) -> Option<String> {
        if span.len() == 1
            && let Some(Tok { t: T::Str(s), .. }) = self.toks.get(span.start)
        {
            return Some(s.clone());
        }
        // `'a' .. 'b'`: literal concatenation.
        let mut out = String::new();
        let mut want_str = true;
        for i in span.clone() {
            match (&self.toks[i].t, want_str) {
                (T::Str(s), true) => out.push_str(s),
                (T::P(".."), false) => {}
                _ => return None,
            }
            want_str = !want_str;
        }
        (!span.is_empty() && !want_str).then_some(out)
    }

    fn text(&self, span: &Span) -> String {
        match (
            self.toks.get(span.start),
            self.toks.get(span.end.wrapping_sub(1)),
        ) {
            (Some(a), Some(b)) if span.end > span.start => {
                self.src.get(a.start..b.end).unwrap_or("").to_owned()
            }
            _ => String::new(),
        }
    }

    /// The dotted name starting at `i` (`vim.keymap.set`), and the index after it.
    fn dotted(&self, mut i: usize) -> Option<(String, usize)> {
        let mut s = self.name(i)?.to_owned();
        i += 1;
        while (self.is(i, ".") || self.is(i, ":"))
            && let Some(n) = self.name(i + 1)
        {
            s.push('.');
            s.push_str(n);
            i += 2;
        }
        Some((s, i))
    }

    /// The index of the bracket closing the one at `i`.
    fn close(&self, i: usize) -> usize {
        let (open, shut) = match &self.toks[i].t {
            T::P("(") => ("(", ")"),
            T::P("{") => ("{", "}"),
            T::P("[") => ("[", "]"),
            _ => return i,
        };
        let mut depth = 0i32;
        let mut j = i;
        while j < self.toks.len() {
            if self.is(j, open) {
                depth += 1;
            } else if self.is(j, shut) {
                depth -= 1;
                if depth == 0 {
                    return j;
                }
            } else if self.name(j) == Some("function") {
                // A function body inside: skip to its `end`.
                j = self.function_end(j);
                continue;
            }
            j += 1;
        }
        self.toks.len().saturating_sub(1)
    }

    /// The index after the `end` closing the block that `function` at `i` opens.
    fn function_end(&self, i: usize) -> usize {
        let mut depth = 0i32;
        let mut j = i;
        while j < self.toks.len() {
            match self.name(j) {
                Some("function" | "do" | "then") => {
                    // `elseif … then` does not open a block; `while … do`/`for … do` open one.
                    depth += 1;
                }
                Some("repeat") => depth += 1,
                Some("until") => depth -= 1,
                Some("end") => {
                    depth -= 1;
                    if depth == 0 {
                        return j + 1;
                    }
                }
                Some("elseif") => depth -= 1,
                _ => {}
            }
            j += 1;
        }
        self.toks.len()
    }

    /// The comma-separated parts between brackets `open` and its closing index.
    fn parts(&self, open: usize, close: usize) -> Vec<Span> {
        let mut out = Vec::new();
        let mut start = open + 1;
        let mut j = open + 1;
        while j < close {
            if self.is(j, "(") || self.is(j, "{") || self.is(j, "[") {
                j = self.close(j) + 1;
                continue;
            }
            if self.name(j) == Some("function") {
                j = self.function_end(j);
                continue;
            }
            if self.is(j, ",") || self.is(j, ";") {
                out.push(start..j);
                start = j + 1;
            }
            j += 1;
        }
        if start < close {
            out.push(start..close);
        }
        out
    }

    /// A table constructor's fields: positional ones, and `name = value` ones.
    fn fields(&self, span: &Span) -> Option<(Vec<Span>, BTreeMap<String, Span>)> {
        if !self.is(span.start, "{") {
            return None;
        }
        let close = self.close(span.start);
        let mut pos = Vec::new();
        let mut named = BTreeMap::new();
        for p in self.parts(span.start, close) {
            if p.len() >= 2
                && let Some(n) = self.name(p.start)
                && self.is(p.start + 1, "=")
            {
                named.insert(n.to_owned(), p.start + 2..p.end);
            } else {
                pos.push(p);
            }
        }
        Some((pos, named))
    }

    fn modes(&self, span: &Span) -> Option<Vec<String>> {
        if let Some(s) = self.str_at(span) {
            return Some(vec![s]);
        }
        let (pos, _) = self.fields(span)?;
        pos.iter().map(|p| self.str_at(p)).collect()
    }

    fn bool_at(&self, span: &Span) -> Option<bool> {
        match self.name(span.start) {
            Some("true") if span.len() == 1 => Some(true),
            Some("false") if span.len() == 1 => Some(false),
            _ => None,
        }
    }

    /// `builtin.find_files` with `builtin = require 'telescope.builtin'` → also
    /// `telescope.builtin.find_files`.
    fn code(&self, span: &Span) -> String {
        let mut t = self.text(span);
        if let Some((head, _)) = self.dotted(span.start)
            && let Some(first) = head.split('.').next()
            && let Some(m) = self.modules.get(first)
        {
            t = format!("{t} {}", head.replacen(first, m, 1));
        }
        t.chars().take(BODY_CHARS).collect()
    }

    fn expand_leader(&self, lhs: &str) -> String {
        let l = self.leader.as_deref().unwrap_or("\\");
        let mut s = lhs.to_owned();
        for w in ["<leader>", "<Leader>", "<LEADER>"] {
            s = s.replace(w, l);
        }
        s
    }

    /// One mapping from a call's arguments as a helper reads them.
    fn mapping(&self, h: &Helper, args: &[Span], line: u32, out: &mut Vec<RawMap>) {
        let get = |i: usize| args.get(i);
        let modes = match h.mode.and_then(get) {
            Some(s) => self.modes(s),
            None => h.default_mode.clone(),
        }
        .or_else(|| h.default_mode.clone());
        let (Some(modes), Some(lhs)) = (modes, get(h.lhs).and_then(|s| self.str_at(s))) else {
            return;
        };
        let Some(rhs_span) = get(h.rhs) else {
            return;
        };
        let mut desc = h
            .desc
            .and_then(get)
            .and_then(|s| self.str_at(s))
            .map(|d| format!("{}{d}", h.desc_prefix));
        let mut expr = false;
        let mut noremap = true;
        let mut scope = if h.buffer { "buffer" } else { "global" };
        if let Some(o) = h.opts.and_then(get)
            && let Some((_, named)) = self.fields(o)
        {
            if let Some(d) = named.get("desc").and_then(|s| self.str_at(s)) {
                desc = Some(d);
            }
            expr = named.get("expr").and_then(|s| self.bool_at(s)) == Some(true);
            if named.get("remap").and_then(|s| self.bool_at(s)) == Some(true)
                || named.get("noremap").and_then(|s| self.bool_at(s)) == Some(false)
            {
                noremap = false;
            }
            if named.contains_key("buffer") || named.contains_key("buf") {
                scope = "buffer";
            }
        }
        let (rhs, callback) = match self.str_at(rhs_span) {
            Some(r) => (Some(r), None),
            None => (
                None,
                Some(Callback {
                    source: Some(format!("@$CONFIG/{}", self.file)),
                    line: Some(i64::from(line)),
                    what: Some("Lua".into()),
                    body: Some(self.code(rhs_span)),
                    upvalues: Vec::new(),
                }),
            ),
        };
        for m in modes {
            out.push(RawMap {
                mode: if m.is_empty() { " ".to_owned() } else { m },
                lhs: self.expand_leader(&lhs),
                rhs: rhs.clone(),
                desc: desc.clone(),
                noremap,
                expr,
                scope: scope.to_owned(),
                callback: callback.clone(),
                script: Some(format!("$CONFIG/{}", self.file)),
                lnum: Some(line),
                default: false,
            });
        }
    }

    /// `function(keys, func, desc, mode) … vim.keymap.set(mode, keys, func, { desc = 'LSP: ' .. desc }) … end`
    /// → how its parameters feed the call.
    fn helper_from(&self, fn_at: usize) -> Option<Helper> {
        // `function` `(` params `)`.
        let open = (fn_at + 1..fn_at + 4).find(|i| self.is(*i, "("))?;
        let close = self.close(open);
        let params: Vec<String> = self
            .parts(open, close)
            .iter()
            .filter_map(|p| self.name(p.start).map(str::to_owned))
            .collect();
        let end = self.function_end(fn_at);
        let param = |span: &Span| -> Option<usize> {
            (span.len() == 1)
                .then(|| self.name(span.start))
                .flatten()
                .and_then(|n| params.iter().position(|p| p == n))
        };
        let mut h = Helper::default();
        let mut found = false;
        let mut j = close + 1;
        while j < end {
            // `mode = mode or 'n'`.
            if let Some(n) = self.name(j)
                && self.is(j + 1, "=")
                && self.name(j + 2) == Some(n)
                && self.name(j + 3) == Some("or")
                && let Some(pi) = params.iter().position(|p| p == n)
            {
                let span = j + 4..j + 5;
                let span = if self.is(j + 4, "{") {
                    j + 4..self.close(j + 4) + 1
                } else {
                    span
                };
                if let Some(m) = self.modes(&span) {
                    h.default_mode = Some(m);
                    h.mode = h.mode.or(Some(pi));
                }
            }
            if let Some((d, after)) = self.dotted(j)
                && (d == "vim.keymap.set" || d == "vim.api.nvim_set_keymap")
                && self.is(after, "(")
            {
                let c = self.close(after);
                let args = self.parts(after, c);
                if let (Some(lhs), Some(rhs)) =
                    (args.get(1).and_then(&param), args.get(2).and_then(&param))
                {
                    h.lhs = lhs;
                    h.rhs = rhs;
                    let s = args.first()?;
                    match param(s) {
                        Some(m) => h.mode = Some(m),
                        None => h.default_mode = self.modes(s).or(h.default_mode.take()),
                    }
                    if let Some(o) = args.get(3)
                        && let Some((_, named)) = self.fields(o)
                    {
                        h.buffer = named.contains_key("buffer") || named.contains_key("buf");
                    }
                    if let Some(o) = args.get(3)
                        && let Some((_, named)) = self.fields(o)
                        && let Some(d) = named.get("desc")
                    {
                        // `desc`, or `'LSP: ' .. desc`.
                        let last = d.end - 1;
                        if let Some(pi) = param(&(last..last + 1)) {
                            h.desc = Some(pi);
                            if d.len() == 3 && self.is(d.start + 1, "..") {
                                h.desc_prefix =
                                    self.str_at(&(d.start..d.start + 1)).unwrap_or_default();
                            }
                        }
                    }
                    if let Some(o) = args.get(3)
                        && let Some(pi) = param(o)
                    {
                        h.opts = Some(pi);
                    }
                    found = true;
                }
                j = c + 1;
                continue;
            }
            j += 1;
        }
        found.then_some(h)
    }

    /// The plugin a `keys = {…}` spec belongs to: the last `"owner/repo"` string before it.
    fn plugin_before(&self, i: usize) -> Option<String> {
        self.toks[..i].iter().rev().find_map(|t| match &t.t {
            T::Str(s)
                if s.split('/').count() == 2
                    && !s.contains(' ')
                    && !s.starts_with('<')
                    && s.chars().all(|c| c.is_alphanumeric() || "/-_.".contains(c)) =>
            {
                Some(s.rsplit('/').next().unwrap_or(s).to_owned())
            }
            _ => None,
        })
    }

    fn run(&mut self, out: &mut Read, requires: &mut Vec<String>) {
        self.helpers
            .insert("vim.keymap.set".into(), Helper::standard());
        self.helpers
            .insert("vim.api.nvim_set_keymap".into(), Helper::standard());
        self.helpers
            .insert("LazyVim.safe_keymap_set".into(), Helper::standard());
        let mut i = 0;
        while i < self.toks.len() {
            // `local NAME = …` / `NAME = …` / `local function NAME(` / `function NAME(`.
            let (is_local, at) = if self.name(i) == Some("local") {
                (true, i + 1)
            } else {
                (false, i)
            };
            if self.name(at) == Some("function")
                && let Some((n, after)) = self.dotted(at + 1)
                && self.is(after, "(")
            {
                if let Some(h) = self.helper_from(at) {
                    self.helpers.insert(n, h);
                    // Its own `vim.keymap.set(mode, keys, …)` is not a mapping.
                    i = self.function_end(at);
                } else {
                    i = after;
                }
                continue;
            }
            if let Some((target, after)) = self.dotted(at)
                && self.is(after, "=")
                && !self.is(after + 1, "=")
            {
                let v = after + 1;
                if target == "keys" && self.is(v, "{") {
                    let close = self.close(v);
                    self.lazy_keys(v..close + 1, self.plugin_before(i), out);
                    i = close + 1;
                    continue;
                }
                if target == "import"
                    && let Some(Tok { t: T::Str(m), .. }) = self.toks.get(v)
                {
                    requires.push(format!("{m}/*"));
                }
                // Aliases of the mapping functions and of modules.
                if let Some((value, vend)) = self.dotted(v) {
                    if let Some(h) = self.helpers.get(&value).cloned()
                        && !self.is(vend, "(")
                    {
                        self.helpers.insert(target.clone(), h);
                    }
                    if value == "require" {
                        let s = if self.is(vend, "(") { vend + 1 } else { vend };
                        if let Some(Tok { t: T::Str(m), .. }) = self.toks.get(s) {
                            self.modules.insert(target.clone(), m.clone());
                        }
                    }
                    if value == "vim.opt" || value == "vim.o" || value == "vim.g" {
                        self.modules.insert(target.clone(), value.clone());
                    }
                }
                if self.name(v) == Some("function")
                    && let Some(h) = self.helper_from(v)
                {
                    self.helpers.insert(target.clone(), h);
                    i = self.function_end(v);
                    continue;
                }
                self.assignment(&target, v, out);
                let _ = is_local;
                i = v;
                continue;
            }
            if let Some((callee, after)) = self.dotted(i) {
                // `require("config.keymaps")`, `require 'x'`.
                if callee == "require" {
                    let s = if self.is(after, "(") {
                        after + 1
                    } else {
                        after
                    };
                    if let Some(Tok { t: T::Str(m), .. }) = self.toks.get(s) {
                        requires.push(m.clone());
                    }
                }
                if (callee == "vim.cmd" || callee == "vim.api.nvim_command")
                    && let Some(span) = self.call_arg(after)
                    && let Some(s) = self.str_at(&span)
                {
                    let line = self.toks[i].line;
                    vimscript(&s, &self.file, line, &mut self.leader, out);
                }
                // `vim.opt.clipboard:append('unnamedplus')` after `.` / `:`.
                if let Some(opt) = callee
                    .strip_prefix("vim.opt.")
                    .or_else(|| callee.strip_prefix("vim.opt_global."))
                    && let Some(name) = opt.strip_suffix(".append")
                    && let Some(span) = self.call_arg(after)
                    && let Some(s) = self.str_at(&span)
                {
                    let cur = out.dump.str_option(name).unwrap_or_default();
                    let v = if cur.is_empty() {
                        s
                    } else {
                        format!("{cur},{s}")
                    };
                    out.dump
                        .options
                        .insert(name.to_owned(), serde_json::Value::String(v));
                }
                if let Some(h) = self.helpers.get(&callee).cloned()
                    && self.is(after, "(")
                {
                    let close = self.close(after);
                    let args = self.parts(after, close);
                    let line = self.toks[i].line;
                    let before = out.dump.maps.len();
                    let mut maps = std::mem::take(&mut out.dump.maps);
                    self.mapping(&h, &args, line, &mut maps);
                    if maps.len() == before {
                        self.unread += 1;
                    }
                    out.dump.maps = maps;
                    i = close + 1;
                    continue;
                }
                i = after.max(i + 1);
                continue;
            }
            i += 1;
        }
    }

    /// The single argument of a call: `f("x")`, `f "x"`, `f [[x]]`.
    fn call_arg(&self, after: usize) -> Option<Span> {
        if self.is(after, "(") {
            let c = self.close(after);
            return self.parts(after, c).into_iter().next();
        }
        matches!(self.toks.get(after), Some(Tok { t: T::Str(_), .. })).then(|| after..after + 1)
    }

    /// `vim.g.mapleader = ' '`, `vim.opt.number = true`, `opt.shiftwidth = 2`.
    fn assignment(&mut self, target: &str, v: usize, out: &mut Read) {
        let mut parts: Vec<&str> = target.split('.').collect();
        if let Some(m) = parts.first().and_then(|f| self.modules.get(*f)) {
            let m: Vec<&str> = m.split('.').collect();
            let rest = parts[1..].to_vec();
            parts = m.into_iter().chain(rest).collect();
        }
        let value_end = (v + 1..self.toks.len())
            .find(|j| {
                self.toks[*j].line != self.toks[v].line
                    || self.is(*j, ",")
                    || self.is(*j, ";")
                    || self.is(*j, ")")
                    || self.is(*j, "}")
                    || matches!(
                        self.name(*j),
                        Some(
                            "end"
                                | "else"
                                | "elseif"
                                | "local"
                                | "if"
                                | "return"
                                | "then"
                                | "do"
                                | "for"
                                | "while"
                        )
                    )
            })
            .unwrap_or(self.toks.len());
        let span = v..value_end;
        let value = if let Some(s) = self.str_at(&span) {
            Some(serde_json::Value::String(s))
        } else if let Some(b) = self.bool_at(&span) {
            Some(serde_json::Value::Bool(b))
        } else if let (1, Some(Tok { t: T::Num(n), .. })) = (span.len(), self.toks.get(v)) {
            Some(serde_json::json!(*n as i64))
        } else if self.is(v, "{") {
            // `vim.opt.clipboard = { 'unnamedplus' }`.
            self.modes(&(v..self.close(v) + 1))
                .map(|l| serde_json::Value::String(l.join(",")))
        } else {
            None
        };
        match parts.as_slice() {
            ["vim", "g", "mapleader"] => match value {
                Some(serde_json::Value::String(s)) => self.leader = Some(s),
                _ => self.unread += 1,
            },
            ["vim", "g", "maplocalleader"] => {
                if let Some(serde_json::Value::String(s)) = value {
                    out.dump.localleader = Some(s);
                }
            }
            ["vim", "o" | "opt" | "go" | "opt_global" | "wo" | "bo", name] => match value {
                Some(v) => {
                    out.dump.options.insert((*name).to_owned(), v);
                }
                None => out.notes.push(format!(
                    "{}: `{target}` is computed, so it was not read",
                    self.file
                )),
            },
            _ => {}
        }
    }

    /// lazy.nvim `keys = { { "<leader>ff", "<cmd>Telescope find_files<cr>", desc = … }, … }`.
    fn lazy_keys(&mut self, span: Span, plugin: Option<String>, out: &mut Read) {
        let Some((items, _)) = self.fields(&span) else {
            return;
        };
        for it in items {
            let Some((pos, named)) = self.fields(&it) else {
                continue;
            };
            let Some(lhs) = pos.first().and_then(|p| self.str_at(p)) else {
                self.unread += 1;
                continue;
            };
            let line = self.toks[it.start].line;
            let (rhs, callback) = match pos.get(1) {
                None => continue,
                Some(p) => match self.str_at(p) {
                    Some(r) => (Some(r), None),
                    None => (
                        None,
                        Some(Callback {
                            source: Some(format!("@$CONFIG/{}", self.file)),
                            line: Some(i64::from(line)),
                            what: Some("Lua".into()),
                            body: Some(self.code(p)),
                            upvalues: Vec::new(),
                        }),
                    ),
                },
            };
            let modes = named
                .get("mode")
                .and_then(|m| self.modes(m))
                .unwrap_or_else(|| vec!["n".to_owned()]);
            let desc = named.get("desc").and_then(|d| self.str_at(d));
            let ft: Vec<String> = named
                .get("ft")
                .and_then(|f| self.modes(f))
                .unwrap_or_default();
            for m in modes {
                out.dump.keys.push(KeySpec {
                    plugin: plugin.clone(),
                    server: None,
                    lhs: lhs.clone(),
                    mode: Some(m.clone()),
                    desc: desc.clone(),
                    rhs: rhs.clone(),
                    callback: callback.clone(),
                    ft: ft.clone(),
                });
            }
        }
    }
}

// --- Vim script -------------------------------------------------------------------------

/// The Neovim mode letter of a map command, its noremap flag, and whether it unmaps.
fn map_cmd(cmd: &str) -> Option<(&'static str, bool)> {
    let (base, nore) = if let Some(b) = cmd.strip_suffix("noremap!") {
        return b.is_empty().then_some(("!", true));
    } else if let Some(b) = cmd.strip_suffix("map!") {
        return b.is_empty().then_some(("!", false));
    } else if let Some(b) = cmd.strip_suffix("noremap") {
        (b, true)
    } else if let Some(b) = cmd.strip_suffix("nore") {
        (b, true)
    } else if let Some(b) = cmd.strip_suffix("map") {
        (b, false)
    } else {
        match cmd {
            "nn" => ("n", true),
            "vn" => ("v", true),
            "xn" => ("x", true),
            "ono" => ("o", true),
            "ino" => ("i", true),
            "cno" => ("c", true),
            "tno" => ("t", true),
            "nm" => ("n", false),
            "vm" => ("v", false),
            "xm" => ("x", false),
            "om" => ("o", false),
            "im" => ("i", false),
            "cm" => ("c", false),
            "tma" => ("t", false),
            _ => return None,
        }
    };
    let mode = match base {
        "" => " ",
        "n" => "n",
        "v" => "v",
        "x" => "x",
        "s" => "s",
        "o" => "o",
        "i" => "i",
        "c" => "c",
        "t" => "t",
        "l" => "l",
        _ => return None,
    };
    Some((mode, nore))
}

/// Vim script lines: map commands, `let mapleader`, `set`.
fn vimscript(text: &str, file: &str, first_line: u32, leader: &mut Option<String>, out: &mut Read) {
    for (n, raw) in text.lines().enumerate() {
        let line = first_line + n as u32;
        let l = raw.trim();
        if l.is_empty() || l.starts_with('"') || l.starts_with('\\') {
            continue;
        }
        let mut words = l.splitn(2, char::is_whitespace);
        let cmd = words.next().unwrap_or("");
        let rest = words.next().unwrap_or("").trim();
        if cmd == "let" {
            if let Some((name, value)) = rest.split_once('=') {
                let name = name.trim().trim_start_matches("g:");
                let v = value.trim();
                let unq = v
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .map(|s| s.replace("\\\\", "\\").replace("\\\"", "\""))
                    .or_else(|| {
                        v.strip_prefix('\'')
                            .and_then(|v| v.strip_suffix('\''))
                            .map(str::to_owned)
                    });
                match (name, unq) {
                    ("mapleader", Some(s)) => *leader = Some(s),
                    ("maplocalleader", Some(s)) => out.dump.localleader = Some(s),
                    _ => {}
                }
            }
            continue;
        }
        if cmd == "set" || cmd == "se" || cmd == "setglobal" || cmd == "setg" {
            for item in rest.split_whitespace() {
                if item.starts_with('"') {
                    break;
                }
                set_item(item, &mut out.dump.options);
            }
            continue;
        }
        let Some((mode, mut noremap)) = map_cmd(cmd) else {
            continue;
        };
        let mut rest = rest;
        let mut expr = false;
        let mut scope = "global";
        loop {
            let low = rest.to_ascii_lowercase();
            let Some(sp) = [
                "<silent>",
                "<buffer>",
                "<nowait>",
                "<unique>",
                "<expr>",
                "<script>",
                "<special>",
            ]
            .into_iter()
            .find(|s| low.starts_with(s)) else {
                break;
            };
            match sp {
                "<expr>" => expr = true,
                "<buffer>" => scope = "buffer",
                "<script>" => noremap = true,
                _ => {}
            }
            rest = rest[sp.len()..].trim_start();
        }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let lhs = parts.next().unwrap_or("");
        let rhs = parts.next().unwrap_or("").trim();
        if lhs.is_empty() || rhs.is_empty() {
            continue;
        }
        let l = leader.as_deref().unwrap_or("\\");
        let mut lhs_x = lhs.to_owned();
        for w in ["<leader>", "<Leader>", "<LEADER>"] {
            lhs_x = lhs_x.replace(w, l);
        }
        let ll = out.dump.localleader.as_deref().unwrap_or("\\").to_owned();
        for w in ["<localleader>", "<LocalLeader>", "<Localleader>"] {
            lhs_x = lhs_x.replace(w, &ll);
        }
        out.dump.maps.push(RawMap {
            mode: mode.to_owned(),
            lhs: lhs_x,
            rhs: Some(rhs.to_owned()),
            desc: None,
            noremap,
            expr,
            scope: scope.to_owned(),
            callback: None,
            script: Some(format!("$CONFIG/{file}")),
            lnum: Some(line),
            default: false,
        });
    }
}

/// One `set` item into the options.
fn set_item(item: &str, opts: &mut BTreeMap<String, serde_json::Value>) {
    let full = |n: &str| -> String {
        match n {
            "nu" => "number",
            "rnu" => "relativenumber",
            "ts" => "tabstop",
            "sw" => "shiftwidth",
            "sts" => "softtabstop",
            "et" => "expandtab",
            "so" => "scrolloff",
            "cb" => "clipboard",
            "ic" => "ignorecase",
            "scs" => "smartcase",
            "hls" => "hlsearch",
            "is" => "incsearch",
            "ws" => "wrapscan",
            "cul" => "cursorline",
            "tm" => "timeoutlen",
            n => n,
        }
        .to_owned()
    };
    if let Some((n, v)) = item.split_once("+=") {
        let cur = match opts.get(&full(n)) {
            Some(serde_json::Value::String(s)) if !s.is_empty() => format!("{s},"),
            _ => String::new(),
        };
        opts.insert(full(n), serde_json::Value::String(format!("{cur}{v}")));
    } else if let Some((n, v)) = item.split_once('=') {
        let value = match v.parse::<i64>() {
            Ok(i) => serde_json::json!(i),
            Err(_) => serde_json::Value::String(v.to_owned()),
        };
        opts.insert(full(n), value);
    } else if let Some(n) = item.strip_prefix("no") {
        opts.insert(full(n), serde_json::Value::Bool(false));
    } else if !item.ends_with('!') && !item.ends_with('?') && !item.ends_with('&') {
        opts.insert(full(item), serde_json::Value::Bool(true));
    }
}

// --- Entry points ---------------------------------------------------------------------------

fn is_lua(name: &str, text: &str) -> bool {
    if name.ends_with(".lua") {
        return true;
    }
    if name.ends_with(".vim") || name.ends_with("vimrc") {
        return false;
    }
    // Pasted text: Lua has `vim.` calls or `local`.
    text.contains("vim.") || text.contains("local ") || text.contains("require")
}

fn read_one(name: &str, text: &str, leader: &mut Option<String>, out: &mut Read) -> Vec<String> {
    let mut requires = Vec::new();
    if is_lua(name, text) {
        let mut l = Lua {
            src: text,
            toks: lex(text),
            file: name.to_owned(),
            helpers: HashMap::new(),
            modules: HashMap::new(),
            leader: leader.clone(),
            unread: 0,
        };
        l.run(out, &mut requires);
        *leader = l.leader.clone();
        if l.unread > 0 {
            out.notes.push(format!(
                "{name}: {} mapping call{} could not be read without running Neovim (their keys or modes are computed)",
                l.unread,
                if l.unread == 1 { "" } else { "s" }
            ));
        }
    } else {
        vimscript(text, name, 1, leader, out);
    }
    requires
}

fn finish(mut r: Read, leader: Option<String>, label: &str) -> Read {
    // lazy.nvim key specs are mappings once the plugin loads.
    let l = leader.clone().unwrap_or_else(|| "\\".to_owned());
    for k in std::mem::take(&mut r.dump.keys) {
        let mut lhs = k.lhs.clone();
        for w in ["<leader>", "<Leader>", "<LEADER>"] {
            lhs = lhs.replace(w, &l);
        }
        r.dump.maps.push(RawMap {
            mode: k.mode.clone().unwrap_or_else(|| "n".to_owned()),
            lhs,
            rhs: k.rhs.clone(),
            desc: k.desc.clone(),
            noremap: true,
            expr: false,
            scope: "global".to_owned(),
            callback: k.callback.clone(),
            script: k.callback.as_ref().and_then(|c| c.source.clone()),
            lnum: None,
            default: false,
        });
    }
    r.dump.format = 1;
    r.dump.leader = leader;
    r.dump.nvim = String::new();
    r.notes.push(
        "Read without running Neovim: only mappings, the leader and options written out in these files came over. Mappings that plugins make themselves (LazyVim's defaults, a plugin's on_attach) need Neovim: install it and import again for those."
            .to_owned(),
    );
    r.dump.manager = None;
    let _ = label;
    r
}

/// Reads pasted text (`name`: what the report calls it, `init.lua` or `init.vim`).
pub fn read_text(name: &str, text: &str) -> Read {
    let mut r = Read::default();
    let mut leader = None;
    let requires = read_one(name, text, &mut leader, &mut r);
    r.files.push(name.to_owned());
    if !requires.is_empty() {
        let shown: Vec<&str> = requires
            .iter()
            .filter(|m| !m.contains('/') || m.ends_with("/*"))
            .map(String::as_str)
            .take(6)
            .collect();
        if !shown.is_empty() {
            r.notes.push(format!(
                "The text loads other files ({}); open init.lua from disk instead of pasting it, and Iridis reads them too",
                shown.join(", ")
            ));
        }
    }
    finish(r, leader, name)
}

/// Reads a config file from disk, following `require`s and lazy.nvim `import`s inside its
/// folder's `lua/`.
pub fn read_file(path: &Path) -> std::io::Result<Read> {
    let root = path.parent().unwrap_or(Path::new(".")).to_owned();
    let text = std::fs::read_to_string(path)?;
    let mut r = Read::default();
    let mut leader = None;
    let first = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| "init.lua".to_owned());
    let mut queue: Vec<String> = read_one(&first, &text, &mut leader, &mut r);
    r.files.push(first);
    let mut done: Vec<PathBuf> = vec![path.to_owned()];
    let mut bytes = text.len();
    while let Some(m) = queue.pop() {
        if r.files.len() >= MAX_FILES || bytes >= MAX_BYTES {
            r.notes
                .push("Stopped following files: the config is larger than Iridis reads".to_owned());
            break;
        }
        let rel = m.replace('.', "/");
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(dir) = rel.strip_suffix("/*") {
            if let Ok(rd) = std::fs::read_dir(root.join("lua").join(dir)) {
                let mut v: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "lua"))
                    .collect();
                v.sort();
                candidates.extend(v);
            }
        } else {
            candidates.push(root.join("lua").join(format!("{rel}.lua")));
            candidates.push(root.join("lua").join(&rel).join("init.lua"));
        }
        for c in candidates {
            if done.contains(&c) || !c.is_file() {
                continue;
            }
            done.push(c.clone());
            let Ok(t) = std::fs::read_to_string(&c) else {
                continue;
            };
            bytes += t.len();
            let name = c
                .strip_prefix(&root)
                .unwrap_or(&c)
                .to_string_lossy()
                .replace('\\', "/");
            let more = read_one(&name, &t, &mut leader, &mut r);
            r.files.push(name);
            queue.extend(more);
            break;
        }
    }
    Ok(finish(r, leader, &path.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lua_keymaps_helpers_options_and_leader() {
        let src = r#"
vim.g.mapleader = ' '
vim.o.number = true
vim.opt.shiftwidth = 4
vim.schedule(function() vim.o.clipboard = 'unnamedplus' end)
local builtin = require 'telescope.builtin'
vim.keymap.set('n', '<leader>sf', builtin.find_files, { desc = '[S]earch [F]iles' })
vim.keymap.set({ 'n', 'v' }, '<leader>f', function() require('conform').format { async = true } end, { desc = 'Format' })
local map = function(keys, func, desc, mode)
  mode = mode or 'n'
  vim.keymap.set(mode, keys, func, { buffer = event.buf, desc = 'LSP: ' .. desc })
end
map('grn', vim.lsp.buf.rename, '[R]e[n]ame')
map('gra', vim.lsp.buf.code_action, 'Code Action', { 'n', 'x' })
local m = vim.keymap.set
m("i", "jk", "<Esc>")
for _, k in ipairs(keys) do vim.keymap.set('n', k, '<Nop>') end
--[[ vim.keymap.set('n', 'x', 'y') ]]
vim.cmd [[
  nnoremap <leader>w :w<CR>
  set ignorecase
]]
"#;
        let r = read_text("init.lua", src);
        let d = &r.dump;
        assert_eq!(d.leader.as_deref(), Some(" "));
        assert_eq!(d.bool_option("number"), Some(true));
        assert_eq!(d.int_option("shiftwidth"), Some(4));
        assert_eq!(d.str_option("clipboard").as_deref(), Some("unnamedplus"));
        assert_eq!(d.bool_option("ignorecase"), Some(true));
        let lhs: Vec<(&str, &str)> = d
            .maps
            .iter()
            .map(|m| (m.mode.as_str(), m.lhs.as_str()))
            .collect();
        assert_eq!(
            lhs,
            [
                ("n", " sf"),
                ("n", " f"),
                ("v", " f"),
                ("n", "grn"),
                ("n", "gra"),
                ("x", "gra"),
                ("i", "jk"),
                ("n", " w"),
            ]
        );
        let sf = &d.maps[0];
        assert_eq!(sf.desc.as_deref(), Some("[S]earch [F]iles"));
        let body = sf.callback.as_ref().unwrap().body.as_deref().unwrap();
        assert!(body.contains("telescope.builtin.find_files"), "{body}");
        assert_eq!(d.maps[3].desc.as_deref(), Some("LSP: [R]e[n]ame"));
        assert_eq!(d.maps[3].scope, "buffer");
        assert_eq!(d.maps[6].rhs.as_deref(), Some("<Esc>"));
        assert!(
            r.notes.iter().any(|n| n.contains("1 mapping call")),
            "{:?}",
            r.notes
        );
    }

    #[test]
    fn lazy_specs_and_vim_script() {
        let src = r#"
return {
  { "nvim-telescope/telescope.nvim",
    keys = {
      { "<leader>ff", "<cmd>Telescope find_files<cr>", desc = "Find Files" },
      { "<leader>fg", function() require("telescope.builtin").live_grep() end, desc = "Grep", mode = { "n", "x" } },
      "<leader>fx",
    },
  },
}
"#;
        let r = read_text("plugins/telescope.lua", src);
        let m = &r.dump.maps;
        assert_eq!(m.len(), 3, "{m:?}");
        assert_eq!(m[0].lhs, "\\ff", "no leader set: Vim's backslash");
        assert_eq!(m[0].rhs.as_deref(), Some("<cmd>Telescope find_files<cr>"));
        assert_eq!(m[2].mode, "x");
        assert!(
            m[2].callback
                .as_ref()
                .unwrap()
                .body
                .as_deref()
                .unwrap()
                .contains("live_grep")
        );
        let vim = "let mapleader = \",\"\nset nu rnu ts=4 sw=4 et\nnnoremap <silent> <leader>w :w<CR>\ninoremap jk <Esc>\n\" a comment\nnmap <expr> j v:count ? 'j' : 'gj'\nset clipboard+=unnamedplus\n";
        let r = read_text("init.vim", vim);
        let d = &r.dump;
        assert_eq!(d.leader.as_deref(), Some(","));
        assert_eq!(d.int_option("tabstop"), Some(4));
        assert_eq!(d.bool_option("relativenumber"), Some(true));
        assert_eq!(d.str_option("clipboard").as_deref(), Some("unnamedplus"));
        assert_eq!(d.maps.len(), 3);
        assert_eq!(d.maps[0].lhs, ",w");
        assert!(d.maps[0].noremap);
        assert!(d.maps[2].expr && !d.maps[2].noremap);
    }

    #[test]
    fn garbage_never_panics() {
        for s in [
            "vim.keymap.set(",
            "vim.keymap.set('n'",
            "local map = function(",
            "keys = { {",
            "\"unterminated",
            "[[ long",
            "--[[ comment",
            "vim.cmd [[ nnoremap",
            "nnoremap",
            "let mapleader",
            "set =",
            "\u{1F600} vim.o.x = ",
            "vim.keymap.set('n', 'x', function() if a then end",
        ] {
            let _ = read_text("init.lua", s);
            let _ = read_text("init.vim", s);
        }
    }
}
