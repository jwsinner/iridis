//! Static test discovery from source text (ticket D-01, spec TE-01/ST-01, ADR 0251).
//!
//! [`Discoverer::discover`] reads one test file with ide-index's cold scanner (the same
//! facts as the tree-sitter path, no syntax tree) and the scanner's ExUnit declarations
//! ([`ide_index::Scanner::exunit_decls_into`]), and produces the file's modules, `describe`
//! blocks and tests with their lines and effective tags. Text only: it runs nothing, so it
//! works in untrusted projects.
//!
//! Tag rules follow ExUnit's `ExUnit.Case.register_test/6` (Elixir 1.19/1.20, Apache-2.0;
//! behaviour only, no code copied): a test's tags are the `@tag`s since the previous test,
//! the enclosing `describe`'s `@describetag`s so far and the module's `@moduletag`s so far;
//! for the same key, `@tag` wins over `@describetag`, which wins over `@moduletag`, and a
//! later declaration of the same kind wins over an earlier one. The ExUnit name is
//! `"test <describe> <name>"` (or `"test <name>"`), which is what runtime events carry.
//!
//! What the text cannot name is flagged instead of guessed ([`StaticKind`]): tests with an
//! interpolated name (usually generated in a `for` comprehension), `doctest` declarations
//! (one test per example, generated at compile time) and names ExUnit would hash (> 255
//! bytes) or that use escapes this module does not decode. Tests defined by other macros
//! (`property`, `feature`, case-template helpers) are not seen at all; they appear when a
//! run reports them (runtime-discovered, [`crate::Catalog`]).
//!
//! Invariants: every vector is in source order; [`Str`] handles index this file's arena;
//! lines are 1-based (ExUnit's convention); [`FileTests`] buffers are reused between files,
//! so discovering a file allocates nothing once they have grown.

use std::ops::Range;

use ide_index::{ExUnitDecl, ExUnitDeclKind, FileSymbols, NONE, Scanner, Span, TestKind};

/// A string in a [`FileTests`] arena.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Str {
    start: u32,
    len: u32,
}

/// What kind of entry a [`StaticTest`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticKind {
    /// A test whose ExUnit name is known exactly ([`StaticTest::name`] is set).
    Test,
    /// `test "name"` without a body: ExUnit registers it, tagged `:not_implemented`, and it
    /// always fails.
    NotImplemented,
    /// A test whose name is interpolated (`test "#{x} works"`): generated, its real names
    /// are unknown until a run reports them.
    Generated,
    /// A `doctest Module` declaration: one test per documentation example, unknown until
    /// runtime. [`StaticTest::label`] is the declaration's arguments (`Module, only: …`).
    Doctest,
    /// A literal name this module cannot turn into ExUnit's name exactly (an escape it does
    /// not decode, or a name longer than ExUnit's 255-byte limit, which ExUnit hashes):
    /// matched to runtime tests by file and line instead.
    Inexact,
}

/// A module that declares tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticModule {
    /// Full name, nested modules joined (`Outer.InnerTest`), as `inspect/1` prints it.
    pub name: Str,
    /// Line of `defmodule`.
    pub line: u32,
    /// Last line of the module.
    pub end_line: u32,
    /// The case module it `use`s (`ExUnit.Case`, `MyApp.DataCase`), if any.
    pub case: Option<Str>,
    /// `async:` as written in the `use` (`Some(true)` for `async: true`), if given literally.
    pub async_: Option<bool>,
}

/// A `describe` block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticDescribe {
    /// Index into [`FileTests::modules`].
    pub module: u32,
    /// Its name (the string content, decoded).
    pub name: Str,
    /// False if the name could not be decoded exactly (its tests are [`StaticKind::Inexact`]
    /// or [`StaticKind::Generated`]).
    pub exact: bool,
    /// Line of `describe`.
    pub line: u32,
    /// Last line.
    pub end_line: u32,
}

/// A test, or a declaration that generates tests ([`StaticKind`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticTest {
    /// What it is.
    pub kind: StaticKind,
    /// Index into [`FileTests::modules`].
    pub module: u32,
    /// Index into [`FileTests::describes`].
    pub describe: Option<u32>,
    /// The name as the user wrote it (string content; for a doctest, its arguments).
    pub label: Str,
    /// ExUnit's name (`"test deposit/2 rejects zero"`), when known exactly.
    pub name: Option<Str>,
    /// Line of the `test` (or `doctest`) call.
    pub line: u32,
    /// Last line of the call.
    pub end_line: u32,
    /// Effective tags, into [`FileTests::tags`] (keys unique, in declaration order).
    pub tags: Range<u32>,
}

/// One tag. `value` is the value as written (`true` for an atom tag like `:slow`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticTag {
    /// The key without `:` (`slow`, `timeout`), or `None` if the tag expression is not a
    /// literal atom or keyword list (a variable, a module attribute): `value` is the text.
    pub key: Option<Str>,
    /// The value as written.
    pub value: Str,
    /// Where it was declared.
    pub source: TagSource,
}

/// Which attribute a tag came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagSource {
    /// `@tag`.
    Test,
    /// `@describetag`.
    Describe,
    /// `@moduletag`.
    Module,
}

/// The static tests of one file. Reused between files by [`Discoverer`].
#[derive(Clone, Debug, Default)]
pub struct FileTests {
    arena: String,
    /// Modules with tests or doctests, outer before inner.
    pub modules: Vec<StaticModule>,
    /// `describe` blocks.
    pub describes: Vec<StaticDescribe>,
    /// Tests and test-generating declarations, in source order.
    pub tests: Vec<StaticTest>,
    /// Tags of all tests ([`StaticTest::tags`]).
    pub tags: Vec<StaticTag>,
    /// Syntax problems the scanner saw (unclosed delimiters, unterminated strings): results
    /// may be incomplete while the file is mid-edit.
    pub syntax_errors: u32,
}

impl FileTests {
    /// The text of `s`.
    pub fn str(&self, s: Str) -> &str {
        &self.arena[s.start as usize..(s.start + s.len) as usize]
    }

    /// The tags of `t`.
    pub fn tags_of(&self, t: &StaticTest) -> &[StaticTag] {
        &self.tags[t.tags.start as usize..t.tags.end as usize]
    }

    fn clear(&mut self) {
        self.arena.clear();
        self.modules.clear();
        self.describes.clear();
        self.tests.clear();
        self.tags.clear();
        self.syntax_errors = 0;
    }

    fn push_str(&mut self, s: &str) -> Str {
        let start = self.arena.len() as u32;
        self.arena.push_str(s);
        Str {
            start,
            len: s.len() as u32,
        }
    }

    /// Appends `parts` as one string.
    fn push_join(&mut self, parts: &[&str]) -> Str {
        let start = self.arena.len() as u32;
        for p in parts {
            self.arena.push_str(p);
        }
        Str {
            start,
            len: self.arena.len() as u32 - start,
        }
    }
}

/// ExUnit's limit on a test name before it hashes the rest (`build_test_name/1`).
const MAX_NAME: usize = 255;

/// Reusable discovery state: the scanner and scratch buffers. One per thread.
#[derive(Debug, Default)]
pub struct Discoverer {
    scanner: Scanner,
    symbols: FileSymbols,
    decls: Vec<ExUnitDecl>,
    out: FileTests,
    /// Module index (in `symbols.modules`) → index in `out.modules`, or `NONE`.
    module_map: Vec<u32>,
    /// Full names of all `symbols.modules`, as arena handles.
    full_names: Vec<Str>,
    /// Describe index (in `symbols.tests`) → index in `out.describes`.
    describe_map: Vec<u32>,
    /// Pending `(module, tag)` declarations: `@tag`s waiting for their test.
    pending: Vec<(u32, StaticTag)>,
    /// `(module, tag)` `@moduletag`s seen so far.
    module_tags: Vec<(u32, StaticTag)>,
    /// `(describe, tag)` `@describetag`s seen so far.
    describe_tags: Vec<(u32, StaticTag)>,
    scratch: String,
}

impl Discoverer {
    /// A discoverer with empty buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Discovers the tests in `src` (the bytes of one `*_test.exs` file). The result is
    /// valid until the next call.
    pub fn discover(&mut self, src: &[u8]) -> &FileTests {
        self.out.clear();
        self.scanner.scan_into(src, &mut self.symbols);
        self.decls.clear();
        self.scanner.exunit_decls_into(src, &mut self.decls);
        self.out.syntax_errors = self.symbols.error_nodes;
        self.pending.clear();
        self.module_tags.clear();
        self.describe_tags.clear();
        self.module_names(src);
        self.walk(src);
        &self.out
    }

    /// Full names for every module of the file (outer modules precede inner ones).
    fn module_names(&mut self, src: &[u8]) {
        self.full_names.clear();
        self.module_map.clear();
        for m in &self.symbols.modules {
            let name = text(src, m.name);
            let full = if m.parent == NONE {
                self.out.push_str(name)
            } else {
                let parent = self.full_names[m.parent as usize];
                let start = self.out.arena.len();
                self.scratch.clear();
                self.scratch.push_str(self.out.str(parent));
                self.out.arena.push_str(&self.scratch);
                self.out.arena.push('.');
                self.out.arena.push_str(name);
                Str {
                    start: start as u32,
                    len: (self.out.arena.len() - start) as u32,
                }
            };
            self.full_names.push(full);
            self.module_map.push(NONE);
        }
    }

    /// The `out.modules` index of symbol module `m`, adding it on first use.
    fn out_module(&mut self, m: u32) -> u32 {
        if m == NONE {
            return NONE;
        }
        let slot = self.module_map[m as usize];
        if slot != NONE {
            return slot;
        }
        let def = self.symbols.modules[m as usize];
        let idx = self.out.modules.len() as u32;
        self.out.modules.push(StaticModule {
            name: self.full_names[m as usize],
            line: def.span.start.line + 1,
            end_line: def.span.end.line + 1,
            case: None,
            async_: None,
        });
        self.module_map[m as usize] = idx;
        idx
    }

    /// Merges tests and declarations in source order, applying ExUnit's tag rules.
    fn walk(&mut self, src: &[u8]) {
        self.describe_map.clear();
        self.describe_map.resize(self.symbols.tests.len(), NONE);
        let (mut ti, mut di) = (0usize, 0usize);
        let nt = self.symbols.tests.len();
        let nd = self.decls.len();
        while ti < nt || di < nd {
            let take_decl = di < nd
                && (ti >= nt
                    || self.decls[di].span.start_byte < self.symbols.tests[ti].span.start_byte);
            if take_decl {
                let d = self.decls[di];
                di += 1;
                self.declaration(src, d);
            } else {
                let t = ti;
                ti += 1;
                self.test_block(src, t);
            }
        }
    }

    /// Innermost symbol module containing `byte`.
    fn module_at(&self, byte: u32) -> u32 {
        self.symbols.module_at(byte).map_or(NONE, |m| m as u32)
    }

    /// Innermost `describe` (symbol test index) containing `byte`, if any; and whether
    /// `byte` is inside a test body or a function (where declarations are not ExUnit's).
    fn context_at(&self, byte: u32) -> (Option<u32>, bool) {
        if self.symbols.function_at(byte).is_some() {
            return (None, true);
        }
        let mut describe = None;
        for (i, t) in self.symbols.tests.iter().enumerate() {
            if t.span.start_byte <= byte && byte < t.span.end_byte {
                match t.kind {
                    TestKind::Describe => describe = Some(i as u32),
                    TestKind::Test => return (None, true),
                }
            }
            if t.span.start_byte > byte {
                break;
            }
        }
        (describe, false)
    }

    fn declaration(&mut self, src: &[u8], d: ExUnitDecl) {
        let (describe, inside_body) = self.context_at(d.span.start_byte);
        if inside_body {
            return;
        }
        let m = self.module_at(d.span.start_byte);
        if m == NONE {
            return;
        }
        let args = text(src, d.args);
        match d.kind {
            ExUnitDeclKind::Tag => {
                let source = TagSource::Test;
                parse_tags(&mut self.out, args, source, |t| self.pending.push((m, t)));
            }
            ExUnitDeclKind::DescribeTag => {
                if let Some(dsc) = describe {
                    let source = TagSource::Describe;
                    parse_tags(&mut self.out, args, source, |t| {
                        self.describe_tags.push((dsc, t))
                    });
                }
            }
            ExUnitDeclKind::ModuleTag => {
                let source = TagSource::Module;
                parse_tags(&mut self.out, args, source, |t| {
                    self.module_tags.push((m, t))
                });
            }
            ExUnitDeclKind::Use => {
                let (alias, rest) = split_first_arg(args);
                if alias.ends_with("Case") {
                    let om = self.out_module(m);
                    let case = self.out.push_str(alias);
                    let async_ = keyword_value(rest, "async").and_then(|v| match v {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => None,
                    });
                    let module = &mut self.out.modules[om as usize];
                    module.case = Some(case);
                    module.async_ = async_;
                }
            }
            ExUnitDeclKind::Doctest => {
                let om = self.out_module(m);
                let label = self.out.push_str(args.trim());
                let tags = self.effective_tags(m, None);
                self.out.tests.push(StaticTest {
                    kind: StaticKind::Doctest,
                    module: om,
                    describe: None,
                    label,
                    name: None,
                    line: d.span.start.line + 1,
                    end_line: d.span.end.line + 1,
                    tags,
                });
            }
        }
    }

    fn test_block(&mut self, src: &[u8], i: usize) {
        let b = self.symbols.tests[i];
        let om = self.out_module(b.module);
        if om == NONE {
            return;
        }
        let raw = text(src, b.name);
        let interpolated = b.interpolated && raw.contains("#{");
        match b.kind {
            TestKind::Describe => {
                let (name, exact) = self.decode(raw, interpolated);
                let idx = self.out.describes.len() as u32;
                self.out.describes.push(StaticDescribe {
                    module: om,
                    name,
                    exact,
                    line: b.span.start.line + 1,
                    end_line: b.span.end.line + 1,
                });
                self.describe_map[i] = idx;
                // ExUnit refuses @tag before describe; drop such strays.
                self.pending.retain(|(m, _)| *m != b.module);
            }
            TestKind::Test => {
                let parent = (b.parent != NONE).then_some(b.parent);
                let describe = parent.map(|p| self.describe_map[p as usize]);
                let (label, label_exact) = self.decode(raw, interpolated);
                let describe_exact = describe.is_none_or(|d| self.out.describes[d as usize].exact);
                let kind = if !b.has_body {
                    StaticKind::NotImplemented
                } else if interpolated
                    || describe.is_some_and(|d| {
                        let dn = self.out.str(self.out.describes[d as usize].name);
                        dn.contains("#{")
                    })
                {
                    StaticKind::Generated
                } else if !label_exact || !describe_exact {
                    StaticKind::Inexact
                } else {
                    StaticKind::Test
                };
                let name = if matches!(kind, StaticKind::Test | StaticKind::NotImplemented)
                    && label_exact
                    && describe_exact
                {
                    let n = match describe {
                        Some(d) => {
                            let dn = self.out.describes[d as usize].name;
                            self.scratch.clear();
                            self.scratch.push_str(self.out.str(dn));
                            let start = self.out.arena.len();
                            self.out.arena.push_str("test ");
                            self.out.arena.push_str(&self.scratch);
                            self.out.arena.push(' ');
                            self.scratch.clear();
                            self.scratch.push_str(self.out.str(label));
                            self.out.arena.push_str(&self.scratch);
                            Str {
                                start: start as u32,
                                len: (self.out.arena.len() - start) as u32,
                            }
                        }
                        None => {
                            self.scratch.clear();
                            self.scratch.push_str(self.out.str(label));
                            let s = std::mem::take(&mut self.scratch);
                            let n = self.out.push_join(&["test ", &s]);
                            self.scratch = s;
                            n
                        }
                    };
                    (n.len as usize <= MAX_NAME).then_some(n)
                } else {
                    None
                };
                let kind = if name.is_none() && matches!(kind, StaticKind::Test) {
                    StaticKind::Inexact
                } else {
                    kind
                };
                let start = self.out.tags.len() as u32;
                if matches!(kind, StaticKind::NotImplemented) {
                    let key = self.out.push_str("not_implemented");
                    let value = self.out.push_str("true");
                    self.out.tags.push(StaticTag {
                        key: Some(key),
                        value,
                        source: TagSource::Test,
                    });
                }
                let tags = self.effective_tags_from(start, b.module, parent);
                self.out.tests.push(StaticTest {
                    kind,
                    module: om,
                    describe,
                    label,
                    name,
                    line: b.span.start.line + 1,
                    end_line: b.span.end.line + 1,
                    tags,
                });
            }
        }
    }

    fn effective_tags(&mut self, m: u32, describe: Option<u32>) -> Range<u32> {
        let start = self.out.tags.len() as u32;
        self.effective_tags_from(start, m, describe)
    }

    /// Appends the effective tags of a test in symbol module `m` and symbol describe
    /// `describe` after `out.tags[start..]` (already pushed tags take precedence), and
    /// consumes the pending `@tag`s.
    fn effective_tags_from(&mut self, start: u32, m: u32, describe: Option<u32>) -> Range<u32> {
        // Precedence: @tag (latest first) > @describetag (latest first) > @moduletag.
        let push = |out: &mut FileTests, t: StaticTag| {
            let dup = t.key.is_some()
                && out.tags[start as usize..].iter().any(|o| {
                    o.key
                        .is_some_and(|k| out.str(k) == out.str(t.key.unwrap_or_default()))
                });
            if !dup {
                out.tags.push(t);
            }
        };
        for &(pm, t) in self.pending.iter().rev() {
            if pm == m {
                push(&mut self.out, t);
            }
        }
        self.pending.retain(|(pm, _)| *pm != m);
        if let Some(d) = describe {
            for &(dd, t) in self.describe_tags.iter().rev() {
                if dd == d {
                    push(&mut self.out, t);
                }
            }
        }
        for &(mm, t) in self.module_tags.iter().rev() {
            if mm == m {
                push(&mut self.out, t);
            }
        }
        // Declaration order for display (the precedence was applied above).
        self.out.tags[start as usize..].sort_by_key(|t| (t.source as u8, t.value.start));
        start..self.out.tags.len() as u32
    }

    /// Decodes a string's content: `(handle, exact)`. Interpolated content is stored as
    /// written (not exact).
    fn decode(&mut self, raw: &str, interpolated: bool) -> (Str, bool) {
        if interpolated {
            return (self.out.push_str(raw), false);
        }
        if !raw.contains('\\') {
            return (self.out.push_str(raw), true);
        }
        let start = self.out.arena.len();
        let exact = unescape(raw, &mut self.out.arena);
        (
            Str {
                start: start as u32,
                len: (self.out.arena.len() - start) as u32,
            },
            exact,
        )
    }
}

fn text(src: &[u8], s: Span) -> &str {
    std::str::from_utf8(src.get(s.bytes()).unwrap_or(&[])).unwrap_or("")
}

/// Decodes Elixir string escapes into `out`; false if one could not be decoded exactly.
fn unescape(raw: &str, out: &mut String) -> bool {
    let mut exact = true;
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = it.next() else {
            out.push('\\');
            break;
        };
        match e {
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'r' => out.push('\r'),
            's' => out.push(' '),
            'e' => out.push('\u{1b}'),
            '0' => out.push('\0'),
            'a' => out.push('\u{7}'),
            'b' => out.push('\u{8}'),
            'd' => out.push('\u{7f}'),
            'f' => out.push('\u{c}'),
            'v' => out.push('\u{b}'),
            '\n' => {}
            'x' | 'u' => {
                // \xHH, \uHHHH, \u{H…}: rare in test names; not decoded.
                exact = false;
                out.push('\\');
                out.push(e);
            }
            other => out.push(other),
        }
    }
    exact
}

/// Splits `Alias, rest` at the first top-level comma.
fn split_first_arg(args: &str) -> (&str, &str) {
    let a = args.trim();
    let a = a
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .unwrap_or(a);
    match top_level_split(a).next() {
        Some(first) => (first.trim(), a[first.len()..].trim_start_matches(',')),
        None => (a, ""),
    }
}

/// The literal value of `key:` in a keyword-list text, if present.
fn keyword_value<'a>(kw: &'a str, key: &str) -> Option<&'a str> {
    for piece in top_level_split(kw) {
        let p = piece.trim();
        if let Some(rest) = p.strip_prefix(key)
            && let Some(v) = rest.strip_prefix(':')
        {
            return Some(v.trim());
        }
    }
    None
}

/// Pieces of `s` separated by top-level commas (outside brackets and strings).
fn top_level_split(s: &str) -> impl Iterator<Item = &str> {
    let b = s.as_bytes();
    let mut start = 0usize;
    let mut done = s.is_empty();
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut depth = 0i32;
        let mut quote: Option<u8> = None;
        let mut i = start;
        while i < b.len() {
            let c = b[i];
            match quote {
                Some(q) => {
                    if c == b'\\' {
                        i += 1;
                    } else if c == q {
                        quote = None;
                    }
                }
                None => match c {
                    b'"' | b'\'' => quote = Some(c),
                    b'(' | b'[' | b'{' => depth += 1,
                    b')' | b']' | b'}' => depth -= 1,
                    b',' if depth == 0 => break,
                    _ => {}
                },
            }
            i += 1;
        }
        let end = i.min(b.len());
        let piece = &s[start..end];
        if end >= b.len() {
            done = true;
        } else {
            start = end + 1;
        }
        Some(piece)
    })
}

/// Parses a tag expression (`:slow`, `timeout: 1, skip: "x"`, `[a: 1]`, `(:x)`) into tags.
fn parse_tags(out: &mut FileTests, args: &str, source: TagSource, mut push: impl FnMut(StaticTag)) {
    let mut a = args.trim();
    while let Some(inner) = a
        .strip_prefix('(')
        .and_then(|x| x.strip_suffix(')'))
        .or_else(|| a.strip_prefix('[').and_then(|x| x.strip_suffix(']')))
    {
        a = inner.trim();
    }
    if a.is_empty() {
        return;
    }
    for piece in top_level_split(a) {
        let p = piece.trim();
        if p.is_empty() {
            continue;
        }
        if let Some(atom) = p.strip_prefix(':')
            && is_ident(atom)
        {
            let key = out.push_str(atom);
            let value = out.push_str("true");
            push(StaticTag {
                key: Some(key),
                value,
                source,
            });
        } else if let Some((k, v)) = p.split_once(':')
            && is_ident(k)
            && v.starts_with(|c: char| c.is_whitespace())
        {
            let key = out.push_str(k);
            let value = out.push_str(v.trim());
            push(StaticTag {
                key: Some(key),
                value,
                source,
            });
        } else {
            let value = out.push_str(p);
            push(StaticTag {
                key: None,
                value,
                source,
            });
        }
    }
}

fn is_ident(s: &str) -> bool {
    let s = s.strip_suffix(['?', '!']).unwrap_or(s);
    !s.is_empty()
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase() || b == b'_')
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    type Row = (StaticKind, String, Option<String>, u32, Vec<String>);

    fn names(ft: &FileTests) -> Vec<Row> {
        ft.tests
            .iter()
            .map(|t| {
                (
                    t.kind,
                    ft.str(t.label).to_owned(),
                    t.name.map(|n| ft.str(n).to_owned()),
                    t.line,
                    ft.tags_of(t)
                        .iter()
                        .map(|g| match g.key {
                            Some(k) => format!("{}={}", ft.str(k), ft.str(g.value)),
                            None => ft.str(g.value).to_owned(),
                        })
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn tags_follow_exunit_rules() {
        let src = r#"defmodule A.BTest do
  use ExUnit.Case, async: true
  @moduletag :db
  @tag :first
  test "one" do
  end

  test "two", do: :ok
  describe "group" do
    @describetag timeout: 10
    @tag timeout: 5
    test "three", %{x: x} do
      @tag :ignored_in_body
    end
    test "four"
  end
  @moduletag :late
  @tag db: false
  test "five \"q\"" do
  end
  for n <- 1..2 do
    test "gen #{n}" do
    end
  end
  doctest A.B
end
"#;
        let mut d = Discoverer::new();
        let ft = d.discover(src.as_bytes());
        assert_eq!(ft.modules.len(), 1);
        assert_eq!(ft.str(ft.modules[0].name), "A.BTest");
        assert_eq!(ft.modules[0].async_, Some(true));
        assert_eq!(ft.str(ft.modules[0].case.unwrap()), "ExUnit.Case");
        let got = names(ft);
        use StaticKind::*;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            got,
            vec![
                (
                    Test,
                    "one".into(),
                    Some("test one".into()),
                    5,
                    s(&["first=true", "db=true"])
                ),
                (
                    Test,
                    "two".into(),
                    Some("test two".into()),
                    8,
                    s(&["db=true"])
                ),
                (
                    Test,
                    "three".into(),
                    Some("test group three".into()),
                    12,
                    s(&["timeout=5", "db=true"])
                ),
                (
                    NotImplemented,
                    "four".into(),
                    Some("test group four".into()),
                    15,
                    s(&["not_implemented=true", "timeout=10", "db=true"])
                ),
                (
                    Test,
                    "five \"q\"".into(),
                    Some("test five \"q\"".into()),
                    19,
                    s(&["db=false", "late=true"])
                ),
                (
                    Generated,
                    "gen #{n}".into(),
                    None,
                    22,
                    s(&["db=true", "late=true"])
                ),
                (
                    Doctest,
                    "A.B".into(),
                    None,
                    25,
                    s(&["db=true", "late=true"])
                ),
            ]
        );
        assert_eq!(ft.describes.len(), 1);
        assert_eq!(ft.describes[0].line, 9);
    }

    #[test]
    fn nested_modules_long_names_and_reuse() {
        let long = "x".repeat(260);
        let src = format!(
            "defmodule Outer do\n  defmodule InnerTest do\n    use MyApp.DataCase\n    test \"{long}\", do: :ok\n    test \"esc \\u00e9\", do: :ok\n  end\nend\n"
        );
        let mut d = Discoverer::new();
        let ft = d.discover(src.as_bytes());
        assert_eq!(ft.str(ft.modules[0].name), "Outer.InnerTest");
        assert_eq!(ft.modules[0].async_, None);
        assert_eq!(ft.tests[0].kind, StaticKind::Inexact);
        assert_eq!(ft.tests[1].kind, StaticKind::Inexact);
        // Buffers are reused: a second, smaller file starts from scratch.
        let ft = d.discover(b"defmodule CTest do\n  test \"a\", do: :ok\nend\n");
        assert_eq!(ft.tests.len(), 1);
        assert_eq!(ft.str(ft.tests[0].name.unwrap()), "test a");
    }

    #[test]
    fn helpers() {
        assert_eq!(keyword_value("async: true, x: 1", "async"), Some("true"));
        assert_eq!(split_first_arg("ExUnit.Case, async: true").0, "ExUnit.Case");
        assert_eq!(split_first_arg("(ExUnit.Case)").0, "ExUnit.Case");
        let v: Vec<&str> = top_level_split("a: [1, 2], b: \"x,y\"").collect();
        assert_eq!(v, vec!["a: [1, 2]", " b: \"x,y\""]);
        assert_eq!(top_level_split("").count(), 0);
    }
}
