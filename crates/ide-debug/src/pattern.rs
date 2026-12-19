//! Message patterns of message-scoped breakpoints (DBG-07, ADR 0601): the Elixir pattern a
//! GenServer's message must match for the breakpoint to stop it (`{:add, _}`,
//! `%{"id" => _}`, `{:put, key, _} when ...` is not supported: no guards).
//!
//! The subset: `_` and variables (match anything; a repeated name does not have to be
//! equal), atoms (`:ok`, `:"with space"`, `true`, `false`, `nil`, aliases `Shop.Cart`),
//! integers, strings without interpolation, tuples, lists (with `| tail` and keyword
//! items), maps with literal keys (`%{"id" => _, name: _}`) and structs (`%Shop.Cart{id: _}`,
//! the struct's other fields ignored, as in Elixir). Pins, binaries patterns (`<>`), floats,
//! charlists and guards are refused with a message the breakpoint editor shows.
//!
//! The engine matches atoms by their text (it never makes an atom from the IDE's strings).

use ide_runtime::helper::term::EtfWriter;

/// Longest pattern source, in bytes.
pub const MAX_SOURCE: usize = 1024;
/// Deepest nesting.
pub const MAX_DEPTH: usize = 16;
/// Most nodes.
pub const MAX_NODES: usize = 256;

/// A parsed pattern.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    /// `_`: anything.
    Any,
    /// A variable: anything.
    Var(Box<str>),
    /// An atom, by its text (`ok`, `Elixir.Shop.Cart`).
    Atom(Box<str>),
    /// An integer.
    Int(i64),
    /// A string (binary).
    Bin(Box<str>),
    /// A tuple.
    Tuple(Vec<Pattern>),
    /// A list: its elements and an optional `| tail`.
    List(Vec<Pattern>, Option<Box<Pattern>>),
    /// A map: these keys with values matching (other keys ignored).
    Map(Vec<(Key, Pattern)>),
}

/// A literal map key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// An atom key, by its text.
    Atom(Box<str>),
    /// An integer key.
    Int(i64),
    /// A string key.
    Bin(Box<str>),
}

/// Why a pattern did not parse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatternError {
    /// Byte offset in the source.
    pub at: usize,
    /// What is wrong.
    pub message: &'static str,
}

impl std::fmt::Display for PatternError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (at {})", self.message, self.at + 1)
    }
}

impl std::error::Error for PatternError {}

/// Parses an Elixir message pattern.
pub fn parse(src: &str) -> Result<Pattern, PatternError> {
    if src.len() > MAX_SOURCE {
        return Err(PatternError {
            at: MAX_SOURCE,
            message: "the pattern is longer than 1024 bytes",
        });
    }
    let mut p = Parser {
        s: src.as_bytes(),
        i: 0,
        nodes: 0,
    };
    p.ws();
    if p.i >= p.s.len() {
        return Err(p.err("a pattern is required"));
    }
    let v = p.pattern(0)?;
    p.ws();
    if p.i < p.s.len() {
        if p.s[p.i..].starts_with(b"when") {
            return Err(p.err("guards are not supported"));
        }
        return Err(p.err("unexpected text after the pattern"));
    }
    Ok(v)
}

impl Pattern {
    /// Writes the engine's spec of the pattern (`docs/debug-protocol.md`, "Message scope").
    pub fn encode(&self, w: &mut EtfWriter) {
        match self {
            Pattern::Any => {
                w.atom("any");
            }
            Pattern::Var(n) => {
                w.tuple(2).atom("var").binary(n.as_bytes());
            }
            Pattern::Atom(a) => {
                w.tuple(2).atom("atom").binary(a.as_bytes());
            }
            Pattern::Int(i) => {
                w.tuple(2).atom("int").int(*i);
            }
            Pattern::Bin(b) => {
                w.tuple(2).atom("bin").binary(b.as_bytes());
            }
            Pattern::Tuple(es) => {
                w.tuple(2).atom("tuple");
                list(w, es);
            }
            Pattern::List(es, tail) => {
                w.tuple(3).atom("list");
                list(w, es);
                match tail {
                    Some(t) => t.encode(w),
                    None => {
                        w.atom("nil");
                    }
                }
            }
            Pattern::Map(kvs) => {
                w.tuple(2).atom("map").list(kvs.len() as u32);
                for (k, v) in kvs {
                    w.tuple(2);
                    match k {
                        Key::Atom(a) => {
                            w.tuple(2).atom("atom").binary(a.as_bytes());
                        }
                        Key::Int(i) => {
                            w.tuple(2).atom("int").int(*i);
                        }
                        Key::Bin(b) => {
                            w.tuple(2).atom("bin").binary(b.as_bytes());
                        }
                    }
                    v.encode(w);
                }
                if !kvs.is_empty() {
                    w.nil();
                }
            }
        }
    }
}

fn list(w: &mut EtfWriter, es: &[Pattern]) {
    w.list(es.len() as u32);
    for e in es {
        e.encode(w);
    }
    if !es.is_empty() {
        w.nil();
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn err(&self, message: &'static str) -> PatternError {
        PatternError {
            at: self.i,
            message,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: u8, message: &'static str) -> Result<(), PatternError> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(self.err(message))
        }
    }

    fn node(&mut self) -> Result<(), PatternError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.err("the pattern has more than 256 parts"));
        }
        Ok(())
    }

    fn pattern(&mut self, depth: usize) -> Result<Pattern, PatternError> {
        if depth > MAX_DEPTH {
            return Err(self.err("the pattern nests deeper than 16 levels"));
        }
        self.node()?;
        self.ws();
        let Some(c) = self.peek() else {
            return Err(self.err("the pattern ends early"));
        };
        let v = match c {
            b'{' => {
                self.i += 1;
                let es = self.items(b'}', depth)?;
                Pattern::Tuple(es)
            }
            b'[' => {
                self.i += 1;
                self.list(depth)?
            }
            b'%' => {
                self.i += 1;
                self.map(depth)?
            }
            b':' => {
                self.i += 1;
                Pattern::Atom(self.atom_name()?)
            }
            b'"' => Pattern::Bin(self.string()?),
            b'\'' => return Err(self.err("charlists are not supported; use a string")),
            b'^' => return Err(self.err("pins are not supported")),
            b'-' | b'0'..=b'9' => Pattern::Int(self.int()?),
            b'A'..=b'Z' => Pattern::Atom(self.alias()?),
            b'_' | b'a'..=b'z' => {
                let id = self.ident();
                match id {
                    "_" => Pattern::Any,
                    "true" | "false" | "nil" => Pattern::Atom(id.into()),
                    _ => Pattern::Var(id.into()),
                }
            }
            _ => return Err(self.err("unexpected character")),
        };
        self.ws();
        if self.s[self.i..].starts_with(b"<>") {
            return Err(self.err("binary patterns (<>) are not supported"));
        }
        if self.peek() == Some(b'=') && self.s.get(self.i + 1) != Some(&b'>') {
            return Err(self.err("`=` in patterns is not supported"));
        }
        Ok(v)
    }

    fn items(&mut self, close: u8, depth: usize) -> Result<Vec<Pattern>, PatternError> {
        let mut es = Vec::new();
        if self.eat(close) {
            return Ok(es);
        }
        loop {
            es.push(self.pattern(depth + 1)?);
            if self.eat(b',') {
                continue;
            }
            self.expect(close, "expected `,` or a closing bracket")?;
            return Ok(es);
        }
    }

    /// After `[`: elements, keyword items (`a: p`, a `{:a, p}` tuple) and `| tail`.
    fn list(&mut self, depth: usize) -> Result<Pattern, PatternError> {
        let mut es = Vec::new();
        if self.eat(b']') {
            return Ok(Pattern::List(es, None));
        }
        loop {
            if let Some(k) = self.keyword_key()? {
                self.node()?;
                let v = self.pattern(depth + 1)?;
                es.push(Pattern::Tuple(vec![Pattern::Atom(k), v]));
            } else {
                es.push(self.pattern(depth + 1)?);
            }
            if self.eat(b',') {
                continue;
            }
            if self.eat(b'|') {
                let t = self.pattern(depth + 1)?;
                self.expect(b']', "expected `]` after the tail")?;
                return Ok(Pattern::List(es, Some(Box::new(t))));
            }
            self.expect(b']', "expected `,`, `|` or `]`")?;
            return Ok(Pattern::List(es, None));
        }
    }

    /// After `%`: `{...}` (a map) or `Alias{...}` (a struct).
    fn map(&mut self, depth: usize) -> Result<Pattern, PatternError> {
        let mut kvs = Vec::new();
        if matches!(self.peek(), Some(b'A'..=b'Z')) {
            let name = self.alias()?;
            kvs.push((Key::Atom("__struct__".into()), Pattern::Atom(name)));
        }
        self.expect(b'{', "expected `{` after `%`")?;
        if self.eat(b'}') {
            return Ok(Pattern::Map(kvs));
        }
        loop {
            self.node()?;
            let key = match self.keyword_key()? {
                Some(k) => Key::Atom(k),
                None => {
                    let k = self.key()?;
                    self.ws();
                    if !self.s[self.i..].starts_with(b"=>") {
                        return Err(self.err("expected `=>` after the key"));
                    }
                    self.i += 2;
                    k
                }
            };
            let v = self.pattern(depth + 1)?;
            kvs.push((key, v));
            if self.eat(b',') {
                continue;
            }
            self.expect(b'}', "expected `,` or `}`")?;
            return Ok(Pattern::Map(kvs));
        }
    }

    /// A literal key before `=>`.
    fn key(&mut self) -> Result<Key, PatternError> {
        self.ws();
        match self.peek() {
            Some(b':') => {
                self.i += 1;
                Ok(Key::Atom(self.atom_name()?))
            }
            Some(b'"') => Ok(Key::Bin(self.string()?)),
            Some(b'-' | b'0'..=b'9') => Ok(Key::Int(self.int()?)),
            Some(b'A'..=b'Z') => Ok(Key::Atom(self.alias()?)),
            Some(b'a'..=b'z' | b'_') => {
                let id = self.ident();
                match id {
                    "true" | "false" | "nil" => Ok(Key::Atom(id.into())),
                    _ => Err(self.err("map keys must be literals")),
                }
            }
            _ => Err(self.err("map keys must be literals")),
        }
    }

    /// `name: ` (no space before the colon), consumed; else nothing is consumed.
    fn keyword_key(&mut self) -> Result<Option<Box<str>>, PatternError> {
        self.ws();
        let start = self.i;
        if !matches!(self.peek(), Some(b'a'..=b'z' | b'_' | b'A'..=b'Z')) {
            return Ok(None);
        }
        let id = self.ident();
        if self.peek() == Some(b':') && self.s.get(self.i + 1) != Some(&b':') {
            self.i += 1;
            return Ok(Some(id.into()));
        }
        self.i = start;
        Ok(None)
    }

    fn ident(&mut self) -> &'a str {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' {
                self.i += 1;
            } else {
                break;
            }
        }
        if matches!(self.peek(), Some(b'?' | b'!')) {
            self.i += 1;
        }
        let s: &'a [u8] = self.s;
        std::str::from_utf8(&s[start..self.i]).unwrap_or("")
    }

    /// After `:`: a name (`ok`, `ok?`, `Elixir.Foo`) or a quoted name.
    fn atom_name(&mut self) -> Result<Box<str>, PatternError> {
        if self.peek() == Some(b'"') {
            return self.string();
        }
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'@' || c == b'.' {
                self.i += 1;
            } else {
                break;
            }
        }
        if matches!(self.peek(), Some(b'?' | b'!')) {
            self.i += 1;
        }
        if self.i == start {
            return Err(self.err("expected an atom name after `:`"));
        }
        Ok(std::str::from_utf8(&self.s[start..self.i])
            .unwrap_or("")
            .into())
    }

    /// `Shop.Cart` -> `Elixir.Shop.Cart`.
    fn alias(&mut self) -> Result<Box<str>, PatternError> {
        let mut out = String::from("Elixir");
        loop {
            if !matches!(self.peek(), Some(b'A'..=b'Z')) {
                return Err(self.err("expected an alias"));
            }
            let start = self.i;
            while let Some(c) = self.peek() {
                if c.is_ascii_alphanumeric() || c == b'_' {
                    self.i += 1;
                } else {
                    break;
                }
            }
            out.push('.');
            out.push_str(std::str::from_utf8(&self.s[start..self.i]).unwrap_or(""));
            if self.peek() == Some(b'.') && matches!(self.s.get(self.i + 1), Some(b'A'..=b'Z')) {
                self.i += 1;
                continue;
            }
            return Ok(out.into());
        }
    }

    fn int(&mut self) -> Result<i64, PatternError> {
        let neg = self.peek() == Some(b'-');
        if neg {
            self.i += 1;
        }
        let start = self.i;
        let mut v: i64 = 0;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' => {
                    v = v
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(i64::from(c - b'0')))
                        .ok_or_else(|| self.err("the integer is too large"))?;
                    self.i += 1;
                }
                b'_' if self.i > start => self.i += 1,
                _ => break,
            }
        }
        if self.i == start {
            return Err(self.err("expected digits"));
        }
        if self.peek() == Some(b'.') && matches!(self.s.get(self.i + 1), Some(b'0'..=b'9')) {
            return Err(self.err("floats are not supported"));
        }
        Ok(if neg { -v } else { v })
    }

    /// A double-quoted string with `\"`, `\\`, `\n`, `\t`, `\r`, `\e` escapes.
    fn string(&mut self) -> Result<Box<str>, PatternError> {
        self.i += 1; // the opening quote
        let mut out = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err("the string is not closed"));
            };
            self.i += 1;
            match c {
                b'"' => break,
                b'#' if self.peek() == Some(b'{') => {
                    return Err(self.err("interpolation is not supported"));
                }
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return Err(self.err("the string is not closed"));
                    };
                    self.i += 1;
                    out.push(match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        b'e' => 27,
                        b'0' => 0,
                        other => other,
                    });
                }
                _ => out.push(c),
            }
        }
        String::from_utf8(out)
            .map(String::into_boxed_str)
            .map_err(|_| self.err("the string is not valid UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(s: &str) -> Pattern {
        Pattern::Atom(s.into())
    }

    #[test]
    fn parses_the_common_shapes() {
        assert_eq!(
            parse("{:add, _}").unwrap(),
            Pattern::Tuple(vec![atom("add"), Pattern::Any])
        );
        assert_eq!(
            parse("{:put, key, \"v\\n\"}").unwrap(),
            Pattern::Tuple(vec![
                atom("put"),
                Pattern::Var("key".into()),
                Pattern::Bin("v\n".into())
            ])
        );
        assert_eq!(
            parse("[1, -2 | rest]").unwrap(),
            Pattern::List(
                vec![Pattern::Int(1), Pattern::Int(-2)],
                Some(Box::new(Pattern::Var("rest".into())))
            )
        );
        assert_eq!(
            parse("[id: 1_000]").unwrap(),
            Pattern::List(
                vec![Pattern::Tuple(vec![atom("id"), Pattern::Int(1000)])],
                None
            )
        );
        assert_eq!(
            parse("%{\"id\" => _, name: n, :k => nil}").unwrap(),
            Pattern::Map(vec![
                (Key::Bin("id".into()), Pattern::Any),
                (Key::Atom("name".into()), Pattern::Var("n".into())),
                (Key::Atom("k".into()), atom("nil")),
            ])
        );
        assert_eq!(
            parse("%Shop.Cart{id: 7}").unwrap(),
            Pattern::Map(vec![
                (Key::Atom("__struct__".into()), atom("Elixir.Shop.Cart")),
                (Key::Atom("id".into()), Pattern::Int(7)),
            ])
        );
        assert_eq!(parse(":\"a b\"").unwrap(), atom("a b"));
        assert_eq!(parse("  :ok?  ").unwrap(), atom("ok?"));
        assert_eq!(parse("{}").unwrap(), Pattern::Tuple(vec![]));
    }

    #[test]
    fn refuses_what_it_cannot_match() {
        for (src, msg) in [
            ("", "a pattern is required"),
            ("{:a, ^x}", "pins are not supported"),
            ("1.5", "floats are not supported"),
            ("\"a\" <> rest", "binary patterns (<>) are not supported"),
            ("x when x > 1", "guards are not supported"),
            ("'abc'", "charlists are not supported; use a string"),
            ("\"#{x}\"", "interpolation is not supported"),
            ("{:a", "expected `,` or a closing bracket"),
            ("%{x => 1}", "map keys must be literals"),
            ("{a} = m", "`=` in patterns is not supported"),
        ] {
            assert_eq!(parse(src).unwrap_err().message, msg, "{src}");
        }
        let deep = "{".repeat(20) + &"}".repeat(20);
        assert!(parse(&deep).is_err());
        assert!(parse(&"x".repeat(2000)).is_err());
    }

    #[test]
    fn encodes_the_engine_spec() {
        let mut w = EtfWriter::new();
        parse("{:add, [k | _], %{1 => \"x\"}}")
            .unwrap()
            .encode(&mut w);
        let bytes = w.finish();
        let t = ide_runtime::helper::TermTree::decode(&bytes).unwrap();
        let r = t.root();
        let e = t.tuple(r);
        assert_eq!(t.as_atom(e[0]), Some("tuple"));
        let items = t.list(e[1]);
        assert_eq!(items.len(), 3);
        let a = t.tuple(items[0]);
        assert_eq!(t.as_atom(a[0]), Some("atom"));
        assert_eq!(t.as_binary(a[1]), Some(&b"add"[..]));
        let l = t.tuple(items[1]);
        assert_eq!(t.as_atom(l[0]), Some("list"));
        assert_eq!(t.as_atom(l[2]), Some("any"));
        let m = t.tuple(items[2]);
        assert_eq!(t.as_atom(m[0]), Some("map"));
    }
}
