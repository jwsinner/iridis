//! `inspect` output as a term tree (O-01; ADR 0795).
//!
//! A crash report's `State:` and `Last message:`, a request's `Parameters:` or a logged
//! struct are Elixir's `inspect/1` text. [`parse`] reads that text into a [`Value`];
//! [`Value::to_part`] encodes it as the helper's ETF (with its `{'$iridis', …}` markers) so
//! the readable view opens it in the same [`TermView`](ide_runtime::helper::inspect::TermView)
//! the state inspector, the debugger and Evaluate use: same rows, same labels, same
//! `**masked**`. Secret-named fields are masked while parsing ([`crate::mask`]); inspect's
//! own `...` cut becomes a "size limit" cut. What the grammar does not know (`#Name<…>`
//! forms, sigils, functions, PIDs) stays one leaf with its text exactly as printed.
//!
//! A parse that fails (text that is not a term, or cut mid-way by Logger's truncation)
//! answers `None`; the entry then folds to its line and shows the text, never a wrong tree.

use std::sync::Arc;

use ide_runtime::helper::TermPart;
use ide_runtime::helper::term::TermTree;

use crate::mask::{MASK, is_secret_name};

/// A parsed `inspect` term.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// An integer that fits in `i64`.
    Int(i64),
    /// A float.
    Float(f64),
    /// An atom (`:ok`, `nil`, `Shop.Cart` as `Elixir.Shop.Cart`).
    Atom(String),
    /// A string (`"…"`).
    Str(String),
    /// A list; keyword lists are lists of `{atom, value}` tuples. `cut`: inspect's `...`.
    List {
        /// Elements.
        items: Vec<Value>,
        /// The tail of an improper list (`[a | b]`).
        tail: Option<Box<Value>>,
        /// Inspect left the rest out (`...`).
        cut: bool,
    },
    /// A tuple.
    Tuple(Vec<Value>),
    /// A map or a struct (`%Name{…}`: `__struct__` is the first pair).
    Map {
        /// Keys and values.
        pairs: Vec<(Value, Value)>,
        /// Inspect left the rest out (`...`).
        cut: bool,
    },
    /// Text kept as printed: `#PID<0.1.0>`, `#Function<…>`, `~U[…]`, `#Ecto.Changeset<…>`
    /// parts the grammar does not read, big integers, charlists.
    Opaque(String),
    /// A secret-named field's value.
    Masked,
}

impl Value {
    /// The struct name (`Shop.Cart`) of a struct.
    pub fn struct_name(&self) -> Option<&str> {
        match self {
            Value::Map { pairs, .. } => pairs.iter().find_map(|(k, v)| match (k, v) {
                (Value::Atom(k), Value::Atom(m)) if k == "__struct__" => {
                    Some(m.strip_prefix("Elixir.").unwrap_or(m))
                }
                _ => None,
            }),
            _ => None,
        }
    }

    /// The value of atom key `key` in a map, struct or keyword list.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map { pairs, .. } => pairs.iter().find_map(|(k, v)| match k {
                Value::Atom(a) if a == key => Some(v),
                _ => None,
            }),
            Value::List { items, .. } => items.iter().find_map(|e| match e {
                Value::Tuple(kv) if kv.len() == 2 && kv[0] == Value::Atom(key.to_owned()) => {
                    Some(&kv[1])
                }
                _ => None,
            }),
            _ => None,
        }
    }

    /// Values masked in this term.
    pub fn masked(&self) -> u32 {
        match self {
            Value::Masked => 1,
            Value::List { items, tail, .. } => {
                items.iter().map(Value::masked).sum::<u32>()
                    + tail.as_ref().map_or(0, |t| t.masked())
            }
            Value::Tuple(v) => v.iter().map(Value::masked).sum(),
            Value::Map { pairs, .. } => pairs.iter().map(|(k, v)| k.masked() + v.masked()).sum(),
            Value::Str(s) if s.contains("*****") => 1,
            _ => 0,
        }
    }

    /// The term as the helper's ETF, wrapped as a part (`#{value, masked}`) for a
    /// [`TermView`](ide_runtime::helper::inspect::TermView).
    pub fn to_part(&self) -> Option<TermPart> {
        let mut e = Etf::default();
        e.buf.push(131);
        e.map_header(2);
        e.atom("value");
        e.value(self);
        e.atom("masked");
        e.int(i64::from(self.masked()));
        let tree = Arc::new(TermTree::decode(&e.buf).ok()?);
        let root = tree.root();
        TermPart::from_map(tree, root).ok()
    }
}

// ---- ETF --------------------------------------------------------------------------------

#[derive(Default)]
struct Etf {
    buf: Vec<u8>,
}

impl Etf {
    fn atom(&mut self, a: &str) {
        let a = cut_str(a, 255);
        self.buf.push(119);
        self.buf.push(a.len() as u8);
        self.buf.extend_from_slice(a.as_bytes());
    }

    fn int(&mut self, v: i64) {
        if (0..=255).contains(&v) {
            self.buf.push(97);
            self.buf.push(v as u8);
        } else if let Ok(v) = i32::try_from(v) {
            self.buf.push(98);
            self.buf.extend_from_slice(&v.to_be_bytes());
        } else {
            self.buf.push(110);
            let mag = v.unsigned_abs().to_le_bytes();
            let n = 8 - mag.iter().rev().take_while(|&&b| b == 0).count();
            self.buf.push(n as u8);
            self.buf.push(u8::from(v < 0));
            self.buf.extend_from_slice(&mag[..n]);
        }
    }

    fn binary(&mut self, s: &[u8]) {
        self.buf.push(109);
        self.buf.extend_from_slice(&(s.len() as u32).to_be_bytes());
        self.buf.extend_from_slice(s);
    }

    fn tuple_header(&mut self, n: usize) {
        if n < 256 {
            self.buf.push(104);
            self.buf.push(n as u8);
        } else {
            self.buf.push(105);
            self.buf.extend_from_slice(&(n as u32).to_be_bytes());
        }
    }

    fn map_header(&mut self, n: usize) {
        self.buf.push(116);
        self.buf.extend_from_slice(&(n as u32).to_be_bytes());
    }

    /// `{'$iridis', budget, Kind, 1}`: inspect's `...`.
    fn cut(&mut self, kind: &str) {
        self.tuple_header(4);
        self.atom("$iridis");
        self.atom("budget");
        self.atom(kind);
        self.int(1);
    }

    fn value(&mut self, v: &Value) {
        match v {
            Value::Int(i) => self.int(*i),
            Value::Float(f) => {
                self.buf.push(70);
                self.buf.extend_from_slice(&f.to_bits().to_be_bytes());
            }
            Value::Atom(a) => self.atom(a),
            Value::Str(s) => {
                if s.contains("://") && s.contains("*****") {
                    self.tuple_header(3);
                    self.atom("$iridis");
                    self.atom("masked_url");
                    self.binary(s.as_bytes());
                } else {
                    self.binary(s.as_bytes());
                }
            }
            Value::List { items, tail, cut } => {
                let n = items.len() + usize::from(*cut);
                if n == 0 {
                    match tail {
                        Some(t) => self.value(t),
                        None => self.buf.push(106),
                    }
                    return;
                }
                self.buf.push(108);
                self.buf.extend_from_slice(&(n as u32).to_be_bytes());
                for i in items {
                    self.value(i);
                }
                if *cut {
                    self.cut("list");
                }
                match tail {
                    Some(t) => self.value(t),
                    None => self.buf.push(106),
                }
            }
            Value::Tuple(items) => {
                // A user tuple starting with '$iridis' is escaped (ADR 0102).
                if matches!(items.first(), Some(Value::Atom(a)) if a == "$iridis") {
                    self.tuple_header(3);
                    self.atom("$iridis");
                    self.atom("escaped");
                }
                self.tuple_header(items.len());
                for i in items {
                    self.value(i);
                }
            }
            Value::Map { pairs, cut } => {
                self.map_header(pairs.len() + usize::from(*cut));
                for (k, v) in pairs {
                    self.value(k);
                    self.value(v);
                }
                if *cut {
                    // A key no real map has, shown as the cut itself.
                    self.atom("Elixir.…");
                    self.cut("map");
                }
            }
            // `Elixir.` atoms print without the prefix: the text exactly as written.
            Value::Opaque(t) => self.atom(&format!("Elixir.{}", cut_str(t, 240))),
            Value::Masked => {
                self.tuple_header(3);
                self.atom("$iridis");
                self.atom("masked");
                self.atom("binary");
            }
        }
    }
}

fn cut_str(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

// ---- parser -----------------------------------------------------------------------------

/// Deepest nesting read (deeper text is not a tree here).
const MAX_DEPTH: usize = 64;

/// Parses one `inspect` term that spans all of `text` (surrounding spaces allowed).
pub fn parse(text: &str) -> Option<Value> {
    let mut p = Parser {
        s: text.as_bytes(),
        t: text,
        i: 0,
    };
    p.ws();
    let v = p.value(0)?;
    p.ws();
    (p.i == p.s.len()).then_some(v)
}

/// Parses a term at the start of `text`; returns it and the rest.
pub fn parse_prefix(text: &str) -> Option<(Value, &str)> {
    let mut p = Parser {
        s: text.as_bytes(),
        t: text,
        i: 0,
    };
    p.ws();
    let v = p.value(0)?;
    Some((v, &text[p.i..]))
}

struct Parser<'a> {
    s: &'a [u8],
    t: &'a str,
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\t')) {
            self.i += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        let c = self.peek()?;
        match c {
            b'%' => self.map(depth),
            b'[' => {
                self.i += 1;
                self.list(depth)
            }
            b'{' => {
                self.i += 1;
                let (items, _) = self.seq(b'}', depth, false)?;
                Some(Value::Tuple(items.into_iter().map(|(_, v)| v).collect()))
            }
            b'"' => Some(Value::Str(self.string()?)),
            b'\'' => {
                let start = self.i;
                self.string_q(b'\'')?;
                Some(Value::Opaque(self.t[start..self.i].to_owned()))
            }
            b':' => self.atom_lit(),
            b'#' => self.hash_form(depth),
            b'~' => self.sigil(),
            b'<' if self.s[self.i..].starts_with(b"<<") => self.bits(),
            b'&' => self.fun_capture(),
            b'-' | b'0'..=b'9' => self.number(),
            b'A'..=b'Z' => {
                let a = self.alias();
                Some(Value::Atom(format!("Elixir.{a}")))
            }
            b'a'..=b'z' | b'_' => {
                let w = self.ident();
                match w {
                    "nil" | "true" | "false" => Some(Value::Atom(w.to_owned())),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn ident(&mut self) -> &str {
        let s = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'@')
        {
            self.i += 1;
        }
        if matches!(self.peek(), Some(b'?' | b'!')) {
            self.i += 1;
        }
        &self.t[s..self.i]
    }

    fn alias(&mut self) -> &str {
        let s = self.i;
        loop {
            while matches!(self.peek(), Some(c) if c.is_ascii_alphanumeric() || c == b'_') {
                self.i += 1;
            }
            if self.peek() == Some(b'.') && matches!(self.s.get(self.i + 1), Some(b'A'..=b'Z')) {
                self.i += 1;
                continue;
            }
            break;
        }
        &self.t[s..self.i]
    }

    fn atom_lit(&mut self) -> Option<Value> {
        self.i += 1;
        match self.peek()? {
            b'"' => Some(Value::Atom(self.string()?)),
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let w = self.ident().to_owned();
                // Erlang module atoms with dots (`:"Elixir.Foo"` is quoted).
                Some(Value::Atom(w))
            }
            _ => {
                // Operator atoms (`:+`, `:==`, `:"$gen_cast"` handled above).
                let s = self.i;
                while matches!(self.peek(), Some(c) if b"+-*/=<>!&|^~@\\.".contains(&c)) {
                    self.i += 1;
                }
                (self.i > s).then(|| Value::Atom(self.t[s..self.i].to_owned()))
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        let start = self.i;
        self.string_q(b'"')?;
        let raw = &self.t[start + 1..self.i - 1];
        if !raw.contains('\\') {
            return Some(raw.to_owned());
        }
        let mut out = String::with_capacity(raw.len());
        let mut cs = raw.chars();
        while let Some(c) = cs.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match cs.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('e') => out.push('\u{1b}'),
                Some('0') => out.push('\0'),
                Some(o) => out.push(o),
                None => out.push('\\'),
            }
        }
        Some(out)
    }

    /// Skips a quoted literal (escapes and `#{}` are only skipped over).
    fn string_q(&mut self, q: u8) -> Option<()> {
        self.i += 1;
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == b'\\' {
                self.i += 1;
            } else if c == q {
                return Some(());
            }
        }
        None
    }

    fn number(&mut self) -> Option<Value> {
        let s = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        let digits = |p: &mut Self| {
            let st = p.i;
            while matches!(p.peek(), Some(c) if c.is_ascii_digit() || c == b'_') {
                p.i += 1;
            }
            p.i > st
        };
        if !digits(self) {
            return None;
        }
        let mut float = false;
        if self.peek() == Some(b'.')
            && matches!(self.s.get(self.i + 1), Some(c) if c.is_ascii_digit())
        {
            self.i += 1;
            digits(self);
            float = true;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.i += 1;
            }
            if digits(self) {
                float = true;
            } else {
                self.i = save;
            }
        }
        let text: String = self.t[s..self.i].chars().filter(|c| *c != '_').collect();
        if float {
            text.parse().ok().map(Value::Float)
        } else {
            Some(match text.parse::<i64>() {
                Ok(v) => Value::Int(v),
                Err(_) => Value::Opaque(self.t[s..self.i].to_owned()),
            })
        }
    }

    /// `%{…}` or `%Name{…}`.
    fn map(&mut self, depth: usize) -> Option<Value> {
        self.i += 1;
        let name = if self.peek() == Some(b'{') {
            None
        } else {
            Some(self.alias().to_owned())
                .filter(|n| !n.is_empty())?
                .into()
        };
        if !self.eat("{") {
            return None;
        }
        let (pairs, cut) = self.seq(b'}', depth, true)?;
        let mut out = Vec::with_capacity(pairs.len() + 1);
        if let Some(n) = name {
            out.push((
                Value::Atom("__struct__".into()),
                Value::Atom(format!("Elixir.{n}")),
            ));
        }
        for (k, v) in pairs {
            out.push((k.unwrap_or(Value::Atom(String::new())), v));
        }
        Some(Value::Map { pairs: out, cut })
    }

    fn list(&mut self, depth: usize) -> Option<Value> {
        let (items, cut, tail) = self.seq_list(depth)?;
        Some(Value::List {
            items,
            tail: tail.map(Box::new),
            cut,
        })
    }

    fn seq_list(&mut self, depth: usize) -> Option<(Vec<Value>, bool, Option<Value>)> {
        let mut items = Vec::new();
        let mut cut = false;
        self.ws();
        if self.eat("]") {
            return Some((items, false, None));
        }
        loop {
            self.ws();
            if self.eat("...") {
                cut = true;
                self.ws();
                self.eat("]").then_some(())?;
                return Some((items, cut, None));
            }
            let (k, v) = self.entry(depth, true)?;
            items.push(match k {
                Some(k) => Value::Tuple(vec![k, v]),
                None => v,
            });
            self.ws();
            if self.eat(",") {
                continue;
            }
            if self.eat("|") {
                let t = self.value(depth + 1)?;
                self.ws();
                self.eat("]").then_some(())?;
                return Some((items, cut, Some(t)));
            }
            self.eat("]").then_some(())?;
            return Some((items, cut, None));
        }
    }

    /// Comma-separated entries up to `close`; `kv`: `key => v` and `key: v` allowed.
    #[allow(clippy::type_complexity)]
    fn seq(
        &mut self,
        close: u8,
        depth: usize,
        kv: bool,
    ) -> Option<(Vec<(Option<Value>, Value)>, bool)> {
        let mut out = Vec::new();
        self.ws();
        if self.peek() == Some(close) {
            self.i += 1;
            return Some((out, false));
        }
        loop {
            self.ws();
            if self.eat("...") {
                self.ws();
                (self.peek() == Some(close)).then_some(())?;
                self.i += 1;
                return Some((out, true));
            }
            let e = self.entry(depth, kv)?;
            if !kv && e.0.is_some() {
                return None;
            }
            out.push(e);
            self.ws();
            if self.eat(",") {
                continue;
            }
            (self.peek() == Some(close)).then_some(())?;
            self.i += 1;
            return Some((out, false));
        }
    }

    /// One element: `key: v` (keyword), `k => v` (map), or a plain value. Secret-named
    /// keys get [`Value::Masked`].
    fn entry(&mut self, depth: usize, kv: bool) -> Option<(Option<Value>, Value)> {
        self.ws();
        if kv {
            // `name: v`, `"quoted name": v`.
            let save = self.i;
            let key = match self.peek() {
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => {
                    let w = self.ident().to_owned();
                    Some(w)
                }
                Some(b'"') => self.string(),
                _ => None,
            };
            if let Some(k) = key
                && self.peek() == Some(b':')
                && self.s.get(self.i + 1) == Some(&b' ')
            {
                self.i += 2;
                let v = self.value(depth + 1)?;
                let v = if is_secret_name(&k) {
                    Value::Masked
                } else {
                    mask_url(v)
                };
                return Some((Some(Value::Atom(k)), v));
            }
            self.i = save;
        }
        let v = self.value(depth + 1)?;
        if kv {
            self.ws();
            if self.eat("=>") {
                let val = self.value(depth + 1)?;
                let secret = match &v {
                    Value::Str(s) | Value::Atom(s) => is_secret_name(s),
                    _ => false,
                };
                let val = if secret && val != Value::Str("[FILTERED]".into()) {
                    Value::Masked
                } else {
                    mask_url(val)
                };
                return Some((Some(v), val));
            }
        }
        Some((None, mask_url(v)))
    }

    /// `#PID<…>`, `#Reference<…>`, `#Function<…>`, `#Name<…>`: kept as printed. A
    /// `#Name<k: v, …>` (`Ecto.Changeset`, `Phoenix.LiveView.Socket`, `MapSet`) whose body
    /// reads as fields becomes a struct of that name, so its fields open like one.
    fn hash_form(&mut self, depth: usize) -> Option<Value> {
        let start = self.i;
        self.i += 1;
        let name = self.alias().to_owned();
        if name.is_empty() || self.peek() != Some(b'<') {
            return None;
        }
        let body_start = self.i + 1;
        let end = matching_angle(self.s, self.i)?;
        let body = &self.t[body_start..end];
        self.i = end + 1;
        let whole = self.t[start..self.i].to_owned();
        if !matches!(name.as_str(), "PID" | "Reference" | "Port" | "Function")
            && depth < MAX_DEPTH
            && !body.is_empty()
            && let Some(Value::List { items, cut, .. }) = parse(&format!("[{body}]"))
        {
            let mut pairs = vec![(
                Value::Atom("__struct__".into()),
                Value::Atom(format!("Elixir.{name}")),
            )];
            for it in items {
                match it {
                    Value::Tuple(mut kv) if kv.len() == 2 && matches!(kv[0], Value::Atom(_)) => {
                        let v = kv.pop().unwrap_or(Value::Masked);
                        let k = kv.pop().unwrap_or(Value::Masked);
                        pairs.push((k, v));
                    }
                    other => {
                        pairs.push((Value::Atom("items".into()), other));
                    }
                }
            }
            return Some(Value::Map { pairs, cut });
        }
        Some(Value::Opaque(crate::mask::mask_text(&whole).into_owned()))
    }

    fn sigil(&mut self) -> Option<Value> {
        let start = self.i;
        self.i += 1;
        while matches!(self.peek(), Some(c) if c.is_ascii_alphabetic()) {
            self.i += 1;
        }
        let open = self.peek()?;
        let close = match open {
            b'[' => b']',
            b'(' => b')',
            b'{' => b'}',
            b'<' => b'>',
            b'"' | b'\'' | b'/' | b'|' => open,
            _ => return None,
        };
        self.i += 1;
        while let Some(c) = self.peek() {
            self.i += 1;
            if c == b'\\' {
                self.i += 1;
            } else if c == close {
                while matches!(self.peek(), Some(c) if c.is_ascii_alphabetic()) {
                    self.i += 1;
                }
                return Some(Value::Opaque(self.t[start..self.i].to_owned()));
            }
        }
        None
    }

    fn bits(&mut self) -> Option<Value> {
        let start = self.i;
        let end = self.t[self.i..].find(">>")? + self.i + 2;
        self.i = end;
        Some(Value::Opaque(self.t[start..end].to_owned()))
    }

    fn fun_capture(&mut self) -> Option<Value> {
        let start = self.i;
        while matches!(self.peek(), Some(c) if !matches!(c, b',' | b'}' | b']' | b' ' | b'>')) {
            self.i += 1;
        }
        Some(Value::Opaque(self.t[start..self.i].to_owned()))
    }
}

fn mask_url(v: Value) -> Value {
    match v {
        Value::Str(s) if s.contains("://") => match crate::mask::mask_text(&s) {
            std::borrow::Cow::Owned(m) => Value::Str(m),
            std::borrow::Cow::Borrowed(_) => Value::Str(s),
        },
        v => v,
    }
}

/// The `>` matching the `<` at `open` (strings and nested `<…>` skipped).
fn matching_angle(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    let mut in_str = false;
    while i < s.len() {
        let c = s[i];
        if in_str {
            match c {
                b'\\' => i += 1,
                b'"' => in_str = false,
                _ => {}
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'<' => depth += 1,
                b'>' if i > 0 && s[i - 1] == b'=' => {}
                b'>' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// An `Ecto.Changeset`'s errors as `field: message` lines (`%{count}` and other
/// `%{key}` placeholders filled from the error's options), from inspect text holding
/// `#Ecto.Changeset<…>` anywhere.
pub fn changeset_errors(text: &str) -> Vec<String> {
    let Some(at) = text.find("#Ecto.Changeset<") else {
        return Vec::new();
    };
    let Some((v, _)) = parse_prefix(&text[at..]) else {
        return Vec::new();
    };
    let Some(Value::List { items, .. }) = v.get("errors") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in items {
        let Value::Tuple(kv) = e else { continue };
        let (Some(Value::Atom(field)), Some(Value::Tuple(err))) = (kv.first(), kv.get(1)) else {
            continue;
        };
        let Some(Value::Str(msg)) = err.first() else {
            continue;
        };
        let mut m = msg.clone();
        if let Some(opts) = err.get(1) {
            while let Some(s) = m.find("%{") {
                let Some(e) = m[s..].find('}') else { break };
                let key = m[s + 2..s + e].to_owned();
                let val = match opts.get(&key) {
                    Some(Value::Int(i)) => i.to_string(),
                    Some(Value::Str(x)) => x.clone(),
                    Some(Value::Atom(a)) => a.clone(),
                    Some(Value::Float(f)) => f.to_string(),
                    _ => break,
                };
                m.replace_range(s..s + e + 1, &val);
            }
        }
        out.push(format!("{field}: {m}"));
    }
    out
}

/// A one-line summary of a term's text: at most `max` characters of the masked text,
/// cut with `…`.
pub fn one_line(text: &str, max: usize) -> String {
    let m = crate::mask::mask_text(text);
    if m.chars().count() <= max {
        return m.into_owned();
    }
    let mut s: String = m.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// The masked value's display text ([`MASK`]).
pub fn masked_text() -> &'static str {
    MASK
}

#[cfg(test)]
mod tests {
    use super::*;
    use ide_runtime::helper::inspect::TermView;

    #[test]
    fn parses_structs_maps_lists_and_masks() {
        let t = r#"%Shop.Cart.State{id: "cart-7c1f", owner: %Shop.Cart.Owner{id: 42, password: "pw", roles: [:customer, :beta]}, api_token: "x", settings: %{storage: %{pool: 5, database_url: "ecto://shop:pw2@localhost/db"}}, items: [%{qty: 2, sku: "S"}, %{...}, ...], at: ~U[2026-12-23 05:00:00Z], pid: #PID<0.12.0>, t: {:ok, 1.5, -3}, kw: [a: 1, b: nil]}"#;
        let v = parse(t).expect("parses");
        assert_eq!(v.struct_name(), Some("Shop.Cart.State"));
        assert_eq!(v.get("api_token"), Some(&Value::Masked));
        assert_eq!(v.masked(), 3);
        let part = v.to_part().expect("encodes");
        let mut view = TermView::new(part);
        assert!(view.rows().len() > 5);
        view.expand_all();
        let mut all = String::new();
        for i in 0..view.rows().len() {
            view.write_row(i, &mut all);
            all.push('\n');
        }
        assert!(!all.contains("pw\""), "{all}");
        assert!(all.contains("**masked**"), "{all}");
        assert!(all.contains("~U[2026-12-23 05:00:00Z]"), "{all}");
        assert!(all.contains("#PID<0.12.0>"), "{all}");
        assert!(all.contains("ecto://shop:*****@localhost/db"), "{all}");
    }

    #[test]
    fn messages_and_odd_forms() {
        assert!(parse(r#"{:"$gen_cast", {:apply_coupon, "WINTER25"}}"#).is_some());
        assert!(parse(r#"%{"id" => "1001", "password" => "[FILTERED]"}"#).is_some());
        assert!(parse("[1 | 2]").is_some());
        assert!(parse("#Function<12.1234/2 in Shop.Cart.init/1>").is_some());
        assert!(parse("<<1, 2>>").is_some());
        assert!(parse("%{a: 1").is_none());
        assert!(parse("hello world").is_none());
    }

    #[test]
    fn changeset() {
        let t = r#"#Ecto.Changeset<action: :insert, changes: %{name: ""}, errors: [name: {"can't be blank", [validation: :required]}, price_cents: {"must be greater than %{number}", [validation: :number, kind: :greater_than, number: 0]}], data: #Shop.Product<>, valid?: false, ...>"#;
        assert_eq!(
            changeset_errors(t),
            [
                "name: can't be blank",
                "price_cents: must be greater than 0"
            ]
        );
        let v = parse(t).unwrap();
        assert_eq!(v.struct_name(), Some("Ecto.Changeset"));
    }
}
