//! Per-file syntactic extraction (ST-01) from a tree-sitter-elixir tree.
//!
//! Everything here is a *syntactic* fact (spec §3, Law 4): it describes what the source text
//! says, not what the compiler would produce. Macro-generated modules and functions are not
//! seen; `def unquote(name)(...)` heads are skipped.

use tree_sitter::{Node, Tree, TreeCursor};

use crate::grammar::{Grammar, K};
use crate::span::Span;

/// Where a fact comes from (spec §3 "Fact origin"). The structural index only produces
/// [`Origin::Syntactic`]; the other origins exist so merged results can carry one type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// From the structural index (ST-01): what the source text says.
    Syntactic,
    /// From Expert or the compiler.
    Semantic,
    /// From a running VM.
    Observed,
}

/// Sentinel for "no parent / no enclosing module" in `u32` index fields.
pub const NONE: u32 = u32::MAX;

/// The macro that introduced a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    /// `defmodule`.
    Module,
    /// `defprotocol`.
    Protocol,
    /// `defimpl`.
    Impl,
}

/// A module definition as written.
///
/// Invariants: `name` is the alias text exactly as written (`Inner`, not `Outer.Inner`);
/// `parent` is an index into [`FileSymbols::modules`] of the lexically enclosing module, or
/// [`NONE`]; parents always precede children in the vector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleDef {
    /// Which macro defined it.
    pub kind: ModuleKind,
    /// The name as written (for `defimpl`, the protocol).
    pub name: Span,
    /// For `defimpl P, for: T`: the `T` alias as written; empty span when absent.
    pub impl_for: Option<Span>,
    /// Enclosing module index, or [`NONE`].
    pub parent: u32,
    /// The whole `defmodule ... end` call.
    pub span: Span,
}

/// The macro that defined a function.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DefKind {
    /// `def`.
    Def,
    /// `defp`.
    Defp,
    /// `defmacro`.
    Defmacro,
    /// `defmacrop`.
    Defmacrop,
    /// `defguard`.
    Defguard,
    /// `defguardp`.
    Defguardp,
    /// `defdelegate`.
    Defdelegate,
}

impl DefKind {
    /// Public or private.
    pub fn visibility(self) -> Visibility {
        match self {
            DefKind::Defp | DefKind::Defmacrop | DefKind::Defguardp => Visibility::Private,
            _ => Visibility::Public,
        }
    }

    /// True for `defmacro`/`defmacrop`/`defguard`/`defguardp`.
    pub fn is_macro(self) -> bool {
        matches!(
            self,
            DefKind::Defmacro | DefKind::Defmacrop | DefKind::Defguard | DefKind::Defguardp
        )
    }

    /// The keyword as written in source.
    pub fn keyword(self) -> &'static str {
        match self {
            DefKind::Def => "def",
            DefKind::Defp => "defp",
            DefKind::Defmacro => "defmacro",
            DefKind::Defmacrop => "defmacrop",
            DefKind::Defguard => "defguard",
            DefKind::Defguardp => "defguardp",
            DefKind::Defdelegate => "defdelegate",
        }
    }
}

/// Function visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Visibility {
    /// Callable from other modules.
    Public,
    /// Callable only inside its module.
    Private,
}

/// A function (or macro, guard, delegate): consecutive clauses with the same name, kind and
/// maximum arity, grouped.
///
/// Invariants: `arity_min <= arity_max` (they differ only when a clause head has `\\`
/// defaults); `clauses` indexes a contiguous run of [`FileSymbols::clauses`]; `span` runs from
/// the first clause's start to the last clause's end; `module` indexes
/// [`FileSymbols::modules`] (functions outside any module are not extracted).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionDef {
    /// Enclosing module index.
    pub module: u32,
    /// Defining macro.
    pub kind: DefKind,
    /// Name of the first clause (operators such as `+` included).
    pub name: Span,
    /// Smallest arity callable (after default arguments).
    pub arity_min: u8,
    /// Number of parameters.
    pub arity_max: u8,
    /// First clause index.
    pub first_clause: u32,
    /// Number of clauses (≥ 1).
    pub clause_count: u32,
    /// First clause start to last clause end.
    pub span: Span,
}

impl FunctionDef {
    /// Clause indices into [`FileSymbols::clauses`].
    pub fn clause_range(&self) -> std::ops::Range<usize> {
        self.first_clause as usize..(self.first_clause + self.clause_count) as usize
    }
}

/// One clause of a function.
///
/// Invariants: `span` covers the whole `def ... end` (or `def ..., do: ...`) call; `name` lies
/// inside `span`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clause {
    /// The whole clause.
    pub span: Span,
    /// The function name in this clause's head (selection range for navigation).
    pub name: Span,
    /// Head has a `when` guard.
    pub has_guard: bool,
    /// False for a bodyless head (`def f(a, b \\ 1)` or a protocol function).
    pub has_body: bool,
    /// Arity of this clause's head.
    pub arity: u8,
    /// Number of `\\` defaults in this head.
    pub defaults: u8,
}

/// The module attribute that declared a typespec-like name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AttrKind {
    /// `@spec`.
    Spec,
    /// `@callback`.
    Callback,
    /// `@macrocallback`.
    Macrocallback,
    /// `@type`.
    Type,
    /// `@typep`.
    Typep,
    /// `@opaque`.
    Opaque,
}

impl AttrKind {
    /// The attribute name without `@`.
    pub fn keyword(self) -> &'static str {
        match self {
            AttrKind::Spec => "spec",
            AttrKind::Callback => "callback",
            AttrKind::Macrocallback => "macrocallback",
            AttrKind::Type => "type",
            AttrKind::Typep => "typep",
            AttrKind::Opaque => "opaque",
        }
    }
}

/// A `@spec`/`@callback`/`@type`-style declaration's name.
///
/// Invariants: `module` indexes [`FileSymbols::modules`]; `name` lies inside `span`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttributeDecl {
    /// Enclosing module index.
    pub module: u32,
    /// Which attribute.
    pub kind: AttrKind,
    /// Declared name.
    pub name: Span,
    /// Number of parameters in the declared head.
    pub arity: u8,
    /// The whole attribute expression including `@`.
    pub span: Span,
}

/// ExUnit block kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TestKind {
    /// `describe "..." do`.
    Describe,
    /// `test "..."` (with or without a body).
    Test,
}

/// An ExUnit `describe` or `test` block found syntactically.
///
/// Invariants: `parent` indexes an earlier [`TestKind::Describe`] entry of
/// [`FileSymbols::tests`] or is [`NONE`]; `name` is the string's content between its
/// delimiters. `interpolated` names (`"#{x} works"`) are as written and usually generated in a
/// loop, so they cannot be matched to runtime test names textually.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestBlock {
    /// Describe or test.
    pub kind: TestKind,
    /// Enclosing module index, or [`NONE`].
    pub module: u32,
    /// Enclosing `describe` index into [`FileSymbols::tests`], or [`NONE`].
    pub parent: u32,
    /// Name text (string content).
    pub name: Span,
    /// The name contains `#{...}` or escapes.
    pub interpolated: bool,
    /// False for a pending `test "name"` with no body.
    pub has_body: bool,
    /// The whole call.
    pub span: Span,
}

/// A `~H` sigil (HEEx template) region.
///
/// Invariant: `content` lies inside `span` and excludes the delimiters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeexRegion {
    /// The whole sigil, `~H` through the closing delimiter and modifiers.
    pub span: Span,
    /// The template text between the delimiters.
    pub content: Span,
}

/// The `deps` declaration in a `mix.exs` project module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DepsDecl {
    /// No `deps/0` function in a module that `use`s `Mix.Project`.
    #[default]
    Absent,
    /// `deps/0` returns a single list literal; elements are in [`FileSymbols::deps`].
    Literal {
        /// The `def(p) deps` clause.
        function: Span,
        /// The `[...]` literal.
        list: Span,
    },
    /// `deps/0` exists but its body is not a single list literal (conditional, concatenated
    /// or helper-built), so edits must not be planned against it textually.
    NotLiteral {
        /// The `def(p) deps` clause.
        function: Span,
    },
}

/// One element of a literal `deps` list.
///
/// Invariant: `name`, when present, is the package atom without the leading `:`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepElement {
    /// The whole element (usually a tuple), excluding the separating comma.
    pub span: Span,
    /// The package name if the element is a tuple starting with an atom.
    pub name: Option<Span>,
}

/// All syntactic facts extracted from one file.
///
/// Invariants: every vector is in source order of its items' start; all spans refer to the
/// text the tree was parsed from. Indices between vectors are `u32` (see each type). The
/// vectors are reused across re-extractions (cleared, not reallocated).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileSymbols {
    /// Modules, protocols and impls, parents before children.
    pub modules: Vec<ModuleDef>,
    /// Functions, macros, guards and delegates.
    pub functions: Vec<FunctionDef>,
    /// All clauses; each function owns a contiguous run.
    pub clauses: Vec<Clause>,
    /// `@spec`/`@callback`/`@macrocallback`/`@type`/`@typep`/`@opaque` declarations.
    pub attributes: Vec<AttributeDecl>,
    /// ExUnit `describe`/`test` blocks, describes before their tests.
    pub tests: Vec<TestBlock>,
    /// `~H` regions.
    pub heex: Vec<HeexRegion>,
    /// The `deps` declaration (mix.exs only).
    pub deps_decl: DepsDecl,
    /// Elements of a literal `deps` list.
    pub deps: Vec<DepElement>,
    /// Number of `ERROR` nodes seen (error-tolerant parse).
    pub error_nodes: u32,
    /// Number of `MISSING` nodes seen.
    pub missing_nodes: u32,
}

impl FileSymbols {
    /// Always [`Origin::Syntactic`]: every fact here comes from the source text alone.
    pub fn origin(&self) -> Origin {
        Origin::Syntactic
    }

    /// Clears all vectors, keeping their capacity.
    pub fn clear(&mut self) {
        self.modules.clear();
        self.functions.clear();
        self.clauses.clear();
        self.attributes.clear();
        self.tests.clear();
        self.heex.clear();
        self.deps_decl = DepsDecl::Absent;
        self.deps.clear();
        self.error_nodes = 0;
        self.missing_nodes = 0;
    }

    /// The clauses of `f`.
    pub fn clauses_of(&self, f: &FunctionDef) -> &[Clause] {
        &self.clauses[f.clause_range()]
    }

    /// Index of the innermost function whose span contains `byte`, if any.
    pub fn function_at(&self, byte: u32) -> Option<usize> {
        // Functions are few per file; a linear scan over a compact array is cheapest.
        let mut best: Option<usize> = None;
        for (i, f) in self.functions.iter().enumerate() {
            if f.span.start_byte <= byte && byte < f.span.end_byte {
                best = Some(i);
            }
        }
        best
    }

    /// Index of the innermost module whose span contains `byte`, if any.
    pub fn module_at(&self, byte: u32) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (i, m) in self.modules.iter().enumerate() {
            if m.span.start_byte <= byte && byte < m.span.end_byte {
                best = Some(i);
            }
        }
        best
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    Module(u32),
    Describe(u32),
    Test,
    DefBody,
    Quote,
}

/// Reusable scratch state for extraction. Holding one per parser avoids allocating per run.
#[derive(Debug, Default)]
pub struct Extractor {
    stack: Vec<(usize, Frame)>,
    uses_mix: Vec<bool>,
    errs: Vec<ErrorCtx>,
    exhaustive: bool,
}

/// An `ERROR` node being walked: its cursor depth, id and span.
#[derive(Clone, Copy, Debug)]
struct ErrorCtx {
    depth: u32,
    id: usize,
    span: Span,
}

impl Extractor {
    /// Creates an extractor with empty scratch buffers.
    pub fn new() -> Self {
        Self::default()
    }

    /// Test hook: walk every node instead of skipping function and test bodies that cannot
    /// contain extractable facts. Output must be identical either way (checked on the corpus).
    #[doc(hidden)]
    pub fn set_exhaustive(&mut self, on: bool) {
        self.exhaustive = on;
    }

    /// Extracts all facts from `tree` (parsed from `src`) into `out`, replacing its contents.
    pub fn extract(&mut self, tree: &Tree, src: &[u8], out: &mut FileSymbols) {
        out.clear();
        self.stack.clear();
        self.uses_mix.clear();
        self.errs.clear();
        let g = Grammar::get();
        let mut w = Walk {
            g,
            src,
            out,
            stack: &mut self.stack,
            uses_mix: &mut self.uses_mix,
            errs: &mut self.errs,
            exhaustive: self.exhaustive,
        };
        let mut cursor = tree.walk();
        w.run(&mut cursor);
    }
}

struct Walk<'a> {
    g: &'static Grammar,
    src: &'a [u8],
    out: &'a mut FileSymbols,
    stack: &'a mut Vec<(usize, Frame)>,
    uses_mix: &'a mut Vec<bool>,
    errs: &'a mut Vec<ErrorCtx>,
    exhaustive: bool,
}

impl Walk<'_> {
    fn run(&mut self, cursor: &mut TreeCursor<'_>) {
        loop {
            let node = cursor.node();
            let depth = cursor.depth();
            let in_error = self.errs.last().is_some_and(|e| e.depth + 1 == depth);
            let descend = if in_error && self.g.kind(node) == K::Identifier {
                self.recover(node);
                false
            } else {
                self.enter(node)
            };
            if descend && self.g.kind(node) == K::Error {
                self.errs.push(ErrorCtx {
                    depth,
                    id: node.id(),
                    span: Span::of(node),
                });
            }
            if descend && cursor.goto_first_child() {
                continue;
            }
            loop {
                let done = cursor.node();
                let id = done.id();
                while let Some(&(fid, _)) = self.stack.last()
                    && fid == id
                {
                    self.stack.pop();
                }
                if self.errs.last().is_some_and(|e| e.id == id) {
                    self.errs.pop();
                }
                if cursor.goto_next_sibling() {
                    break;
                }
                if !cursor.goto_parent() {
                    return;
                }
            }
        }
    }

    fn text(&self, node: Node<'_>) -> &[u8] {
        &self.src[node.start_byte()..node.end_byte()]
    }

    fn top(&self) -> Option<Frame> {
        self.stack.last().map(|&(_, f)| f)
    }

    fn current_module(&self) -> u32 {
        for &(_, f) in self.stack.iter().rev() {
            if let Frame::Module(m) = f {
                return m;
            }
        }
        NONE
    }

    /// Handles a node on entry; returns whether to descend into its children.
    fn enter(&mut self, node: Node<'_>) -> bool {
        match self.g.kind(node) {
            K::Error => {
                self.out.error_nodes += 1;
                true
            }
            K::Call => self.enter_call(node),
            K::UnaryOperator => self.enter_unary(node),
            K::Sigil => {
                self.sigil(node);
                false
            }
            K::Comment | K::Identifier | K::Alias | K::Atom => false,
            _ => {
                if node.is_missing() {
                    self.out.missing_nodes += 1;
                }
                true
            }
        }
    }

    fn enter_call(&mut self, node: Node<'_>) -> bool {
        let Some(target) = node.child_by_field_id(self.g.f_target) else {
            return true;
        };
        if self.g.kind(target) != K::Identifier {
            return true;
        }
        let top = self.top();
        let in_module = matches!(top, Some(Frame::Module(_)));
        match self.text(target) {
            b"defmodule" | b"defprotocol" | b"defimpl" => {
                if !matches!(top, Some(Frame::DefBody | Frame::Quote)) {
                    let kind = match self.text(target) {
                        b"defmodule" => ModuleKind::Module,
                        b"defprotocol" => ModuleKind::Protocol,
                        _ => ModuleKind::Impl,
                    };
                    if let Some(m) = self.module(node, kind) {
                        self.stack.push((node.id(), Frame::Module(m)));
                    }
                }
            }
            b"def" | b"defp" | b"defmacro" | b"defmacrop" | b"defguard" | b"defguardp"
            | b"defdelegate" => {
                let kind = match self.text(target) {
                    b"def" => DefKind::Def,
                    b"defp" => DefKind::Defp,
                    b"defmacro" => DefKind::Defmacro,
                    b"defmacrop" => DefKind::Defmacrop,
                    b"defguard" => DefKind::Defguard,
                    b"defguardp" => DefKind::Defguardp,
                    _ => DefKind::Defdelegate,
                };
                self.def(node, kind, top);
                // Bodies define nothing; only `~H` regions and errors are looked for inside.
                return self.body_may_matter(node, false);
            }
            b"describe" if matches!(top, Some(Frame::Module(_))) => {
                self.test(node, TestKind::Describe, NONE);
            }
            b"test" => {
                match top {
                    Some(Frame::Module(_)) => self.test(node, TestKind::Test, NONE),
                    Some(Frame::Describe(d)) => self.test(node, TestKind::Test, d),
                    _ => {}
                }
                return self.body_may_matter(node, true);
            }
            b"quote" => {
                if has_child(node, self.g, K::DoBlock) {
                    self.stack.push((node.id(), Frame::Quote));
                }
                return self.body_may_matter(node, false);
            }
            b"use" if in_module => {
                if let Some(Frame::Module(m)) = top
                    && let Some(arg) = first_arg(node, self.g)
                    && self.text(arg) == b"Mix.Project"
                {
                    self.uses_mix[m as usize] = true;
                }
                return false;
            }
            b"alias" | b"import" | b"require" => return node.has_error(),
            _ => {}
        }
        true
    }

    /// Whether to walk inside a function, test or quote body. Most of a file is function
    /// bodies, and they can hold only `~H` regions (and, in tests, modules, protocols and
    /// impls), so a byte scan
    /// for those markers lets the walk skip them: extraction then visits module-level nodes
    /// only. Subtrees with syntax errors are always walked (error counts and recovery).
    fn body_may_matter(&self, node: Node<'_>, modules_too: bool) -> bool {
        if self.exhaustive || node.has_error() {
            return true;
        }
        let bytes = self.text(node);
        memchr::memmem::find(bytes, b"~H").is_some()
            || (modules_too
                && [&b"defmodule"[..], b"defprotocol", b"defimpl"]
                    .iter()
                    .any(|k| memchr::memmem::find(bytes, k).is_some()))
    }

    fn enter_unary(&mut self, node: Node<'_>) -> bool {
        let g = self.g;
        let is_attr = node
            .child_by_field_id(g.f_operator)
            .is_some_and(|op| g.kind(op) == K::OpAt);
        if !is_attr {
            return true;
        }
        if let Some(Frame::Module(m)) = self.top()
            && let Some(operand) = node.child_by_field_id(g.f_operand)
            && g.kind(operand) == K::Call
            && let Some(target) = operand.child_by_field_id(g.f_target)
        {
            let kind = match self.text(target) {
                b"spec" => Some(AttrKind::Spec),
                b"callback" => Some(AttrKind::Callback),
                b"macrocallback" => Some(AttrKind::Macrocallback),
                b"type" => Some(AttrKind::Type),
                b"typep" => Some(AttrKind::Typep),
                b"opaque" => Some(AttrKind::Opaque),
                _ => None,
            };
            if let Some(kind) = kind
                && let Some(mut head) = first_arg(operand, g)
            {
                // `name(args) :: t when ...` → strip `when`, then `::`.
                for op in [K::OpWhen, K::OpType] {
                    if g.kind(head) == K::BinaryOperator
                        && head
                            .child_by_field_id(g.f_operator)
                            .is_some_and(|o| g.kind(o) == op)
                        && let Some(l) = head.child_by_field_id(g.f_left)
                    {
                        head = l;
                    }
                }
                let named = match g.kind(head) {
                    K::Identifier => Some((head, 0u8)),
                    K::Call => head
                        .child_by_field_id(g.f_target)
                        .filter(|t| g.kind(*t) == K::Identifier)
                        .map(|t| (t, call_arity(head, g).0)),
                    _ => None,
                };
                if let Some((name, arity)) = named {
                    self.out.attributes.push(AttributeDecl {
                        module: m,
                        kind,
                        name: Span::of(name),
                        arity,
                        span: Span::of(node),
                    });
                }
            }
        }
        // Attribute values hold no definitions; only descend to count errors.
        node.has_error()
    }

    /// Error recovery for a keyword identifier that is a direct child of an `ERROR` node.
    ///
    /// An unfinished `defmodule X do` (missing `end`) makes tree-sitter wrap the module in an
    /// `ERROR` whose children include the bare `defmodule` keyword followed by its
    /// `arguments`. Such a pair becomes a module spanning to the end of the `ERROR`, so the
    /// definitions after it stay attributed to it; a bare `def` keyword followed by
    /// `arguments` becomes a bodyless clause. Runs only on error paths.
    fn recover(&mut self, ident: Node<'_>) {
        let Some(err) = self.errs.last().copied() else {
            return;
        };
        if matches!(self.top(), Some(Frame::DefBody | Frame::Quote)) {
            return;
        }
        let g = self.g;
        let module_kind = match self.text(ident) {
            b"defmodule" => Some(ModuleKind::Module),
            b"defprotocol" => Some(ModuleKind::Protocol),
            b"defimpl" => Some(ModuleKind::Impl),
            _ => None,
        };
        let def_kind = match self.text(ident) {
            b"def" => Some(DefKind::Def),
            b"defp" => Some(DefKind::Defp),
            b"defmacro" => Some(DefKind::Defmacro),
            b"defmacrop" => Some(DefKind::Defmacrop),
            b"defguard" => Some(DefKind::Defguard),
            b"defguardp" => Some(DefKind::Defguardp),
            b"defdelegate" => Some(DefKind::Defdelegate),
            _ => None,
        };
        if module_kind.is_none() && def_kind.is_none() {
            return;
        }
        let Some(args) = ident.next_sibling().filter(|a| g.kind(*a) == K::Arguments) else {
            return;
        };
        if let Some(kind) = module_kind {
            if let Some(name) =
                first_named(args, g).filter(|n| matches!(g.kind(*n), K::Alias | K::Atom))
            {
                let idx = self.out.modules.len() as u32;
                self.out.modules.push(ModuleDef {
                    kind,
                    name: Span::of(name),
                    impl_for: None,
                    parent: self.current_module(),
                    span: Span::join(Span::of(ident), err.span),
                });
                self.uses_mix.push(false);
                self.stack.push((err.id, Frame::Module(idx)));
            }
        } else if let (Some(kind), Some(Frame::Module(m))) = (def_kind, self.top()) {
            let span = Span::join(Span::of(ident), Span::of(args));
            self.def_head(span, args, kind, m, false);
        }
    }

    fn module(&mut self, node: Node<'_>, kind: ModuleKind) -> Option<u32> {
        let g = self.g;
        let args = child_of_kind(node, g, K::Arguments)?;
        let mut name = None;
        let mut impl_for = None;
        for child in named(args) {
            match g.kind(child) {
                K::Alias | K::Atom if name.is_none() => name = Some(Span::of(child)),
                K::Keywords => {
                    for pair in named(child) {
                        if let (Some(k), Some(v)) = (
                            pair.child_by_field_id(g.f_key),
                            pair.child_by_field_id(g.f_value),
                        ) && self.text(k).starts_with(b"for:")
                        {
                            impl_for = Some(Span::of(v));
                        }
                    }
                }
                _ => {}
            }
        }
        // `defimpl P do` nested in the target module has no name issue; a missing name
        // (mid-edit `defmodule do`) still yields a module so its contents stay grouped.
        let name = name.unwrap_or_else(|| {
            let s = Span::of(args);
            Span {
                end_byte: s.start_byte,
                end: s.start,
                ..s
            }
        });
        let idx = self.out.modules.len() as u32;
        self.out.modules.push(ModuleDef {
            kind,
            name,
            impl_for,
            parent: self.current_module(),
            span: Span::of(node),
        });
        self.uses_mix.push(false);
        Some(idx)
    }

    fn def(&mut self, node: Node<'_>, kind: DefKind, top: Option<Frame>) {
        // The body is walked for `~H` regions, but nothing inside defines functions.
        self.stack.push((node.id(), Frame::DefBody));
        let Some(Frame::Module(m)) = top else {
            return;
        };
        let g = self.g;
        let Some(args) = child_of_kind(node, g, K::Arguments) else {
            return;
        };
        let has_block = has_child(node, g, K::DoBlock);
        if self.def_head(Span::of(node), args, kind, m, has_block)
            && self.uses_mix[m as usize]
            && matches!(self.out.deps_decl, DepsDecl::Absent)
        {
            self.deps(node, args);
        }
    }

    /// Records one clause from a def's `arguments`; returns true if it is a `deps/0`
    /// (def or defp) clause.
    fn def_head(
        &mut self,
        span: Span,
        args: Node<'_>,
        kind: DefKind,
        m: u32,
        has_block: bool,
    ) -> bool {
        let g = self.g;
        let Some(mut head) = first_named(args, g) else {
            return false;
        };
        let mut has_guard = false;
        if g.kind(head) == K::BinaryOperator
            && head
                .child_by_field_id(g.f_operator)
                .is_some_and(|o| g.kind(o) == K::OpWhen)
        {
            has_guard = true;
            match head.child_by_field_id(g.f_left) {
                Some(l) => head = l,
                None => return false,
            }
        }
        let (name, arity, defaults) = match g.kind(head) {
            K::Identifier => (head, 0, 0),
            K::Call => {
                let Some(t) = head.child_by_field_id(g.f_target) else {
                    return false;
                };
                if g.kind(t) != K::Identifier || self.text(t) == b"unquote" {
                    return false;
                }
                let (a, d) = call_arity(head, g);
                (t, a, d)
            }
            K::BinaryOperator => match head.child_by_field_id(g.f_operator) {
                Some(op) => (op, 2, 0),
                None => return false,
            },
            K::UnaryOperator => match head.child_by_field_id(g.f_operator) {
                Some(op) => (op, 1, 0),
                None => return false,
            },
            _ => return false,
        };
        let has_body = match kind {
            // A guard's body is its `when` expression; a delegate is a complete definition.
            DefKind::Defguard | DefKind::Defguardp => has_guard,
            DefKind::Defdelegate => true,
            _ => has_block || has_do_keyword(args, g, self.src),
        };
        let name_span = Span::of(name);
        let clause = Clause {
            span,
            name: name_span,
            has_guard,
            has_body,
            arity,
            defaults,
        };
        let arity_min = arity - defaults;
        let src = self.src;
        let name_text = &src[name.start_byte()..name.end_byte()];
        let grouped = match self.out.functions.last_mut() {
            Some(f)
                if f.module == m
                    && f.kind == kind
                    && f.arity_max == arity
                    && &src[f.name.bytes()] == name_text =>
            {
                f.clause_count += 1;
                f.span = Span::join(f.span, span);
                f.arity_min = f.arity_min.min(arity_min);
                true
            }
            _ => false,
        };
        if !grouped {
            self.out.functions.push(FunctionDef {
                module: m,
                kind,
                name: name_span,
                arity_min,
                arity_max: arity,
                first_clause: self.out.clauses.len() as u32,
                clause_count: 1,
                span,
            });
        }
        self.out.clauses.push(clause);
        arity == 0 && name_text == b"deps" && matches!(kind, DefKind::Def | DefKind::Defp)
    }

    fn deps(&mut self, node: Node<'_>, args: Node<'_>) {
        let g = self.g;
        let function = Span::of(node);
        // Body: `do ... end` block, or `, do: expr`.
        let mut body_expr = None;
        let mut count = 0;
        if let Some(block) = child_of_kind(node, g, K::DoBlock) {
            for ch in named(block) {
                if g.kind(ch) != K::Comment {
                    count += 1;
                    body_expr = Some(ch);
                }
            }
        } else if let Some(v) = do_keyword_value(args, g, self.src) {
            count = 1;
            body_expr = Some(v);
        }
        match body_expr {
            Some(list) if count == 1 && g.kind(list) == K::List => {
                self.out.deps_decl = DepsDecl::Literal {
                    function,
                    list: Span::of(list),
                };
                for el in named(list) {
                    if g.kind(el) == K::Comment {
                        continue;
                    }
                    let name = (g.kind(el) == K::Tuple)
                        .then(|| first_named(el, g))
                        .flatten()
                        .filter(|a| g.kind(*a) == K::Atom)
                        .map(|a| {
                            let mut s = Span::of(a);
                            if self.src.get(s.start_byte as usize) == Some(&b':') {
                                s.start_byte += 1;
                                s.start.col += 1;
                            }
                            s
                        });
                    self.out.deps.push(DepElement {
                        span: Span::of(el),
                        name,
                    });
                }
            }
            _ => self.out.deps_decl = DepsDecl::NotLiteral { function },
        }
    }

    fn test(&mut self, node: Node<'_>, kind: TestKind, parent: u32) {
        let g = self.g;
        let Some(name_node) = first_arg(node, g) else {
            return;
        };
        if g.kind(name_node) != K::String {
            return;
        }
        let (name, interpolated) = string_content(name_node, g);
        let has_body = has_child(node, g, K::DoBlock)
            || child_of_kind(node, g, K::Arguments).is_some_and(|a| has_do_keyword(a, g, self.src));
        let idx = self.out.tests.len() as u32;
        self.out.tests.push(TestBlock {
            kind,
            module: self.current_module(),
            parent,
            name,
            interpolated,
            has_body,
            span: Span::of(node),
        });
        let frame = match kind {
            TestKind::Describe => Frame::Describe(idx),
            TestKind::Test => Frame::Test,
        };
        self.stack.push((node.id(), frame));
    }

    fn sigil(&mut self, node: Node<'_>) {
        if let Some(h) = heex_region(node, self.src) {
            self.out.heex.push(h);
        }
    }
}

/// The `~H` region of a `sigil` node, if it is one.
pub(crate) fn heex_region(node: Node<'_>, src: &[u8]) -> Option<HeexRegion> {
    let g = Grammar::get();
    let name = child_of_kind(node, g, K::SigilName)?;
    if &src[name.start_byte()..name.end_byte()] != b"H" {
        return None;
    }
    let span = Span::of(node);
    let content = match (
        node.child_by_field_id(g.f_quoted_start),
        node.child_by_field_id(g.f_quoted_end),
    ) {
        (Some(s), Some(e)) => {
            let s = Span::of(s);
            let e = Span::of(e);
            Span {
                start_byte: s.end_byte,
                start: s.end,
                end_byte: e.start_byte.max(s.end_byte),
                end: if e.start_byte >= s.end_byte {
                    e.start
                } else {
                    s.end
                },
            }
        }
        _ => span,
    };
    Some(HeexRegion { span, content })
}

/// Named children by index (no cursor allocation; children lists here are short).
fn named(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let n = node.named_child_count() as u32;
    (0..n).filter_map(move |i| node.named_child(i))
}

pub(crate) fn child_of_kind<'t>(node: Node<'t>, g: &Grammar, kind: K) -> Option<Node<'t>> {
    let n = node.child_count();
    (0..n)
        .filter_map(|i| node.child(i))
        .find(|c| g.kind(*c) == kind)
}

fn has_child(node: Node<'_>, g: &Grammar, kind: K) -> bool {
    child_of_kind(node, g, kind).is_some()
}

fn first_named<'t>(node: Node<'t>, g: &Grammar) -> Option<Node<'t>> {
    let n = node.named_child_count() as u32;
    (0..n)
        .filter_map(|i| node.named_child(i))
        .find(|c| g.kind(*c) != K::Comment)
}

/// First argument of a call (`test "x"` → the string).
fn first_arg<'t>(call: Node<'t>, g: &Grammar) -> Option<Node<'t>> {
    first_named(child_of_kind(call, g, K::Arguments)?, g)
}

/// (arity, number of `\\` defaults) of a call head `name(a, b \\ 1, opts: 1)`.
fn call_arity(call: Node<'_>, g: &Grammar) -> (u8, u8) {
    let Some(args) = child_of_kind(call, g, K::Arguments) else {
        return (0, 0);
    };
    let mut arity = 0u8;
    let mut defaults = 0u8;
    let n = args.named_child_count() as u32;
    for i in 0..n {
        let Some(a) = args.named_child(i) else {
            continue;
        };
        match g.kind(a) {
            K::Comment => {}
            K::BinaryOperator
                if a.child_by_field_id(g.f_operator)
                    .is_some_and(|o| g.kind(o) == K::OpDefault) =>
            {
                arity = arity.saturating_add(1);
                defaults = defaults.saturating_add(1);
            }
            _ => arity = arity.saturating_add(1),
        }
    }
    (arity, defaults)
}

fn do_keyword_value<'t>(args: Node<'t>, g: &Grammar, src: &[u8]) -> Option<Node<'t>> {
    let n = args.named_child_count() as u32;
    let kw = (0..n)
        .filter_map(|i| args.named_child(i))
        .rfind(|c| g.kind(*c) == K::Keywords)?;
    let m = kw.named_child_count() as u32;
    (0..m).filter_map(|i| kw.named_child(i)).find_map(|pair| {
        let k = pair.child_by_field_id(g.f_key)?;
        src[k.start_byte()..k.end_byte()]
            .starts_with(b"do:")
            .then(|| pair.child_by_field_id(g.f_value))
            .flatten()
    })
}

fn has_do_keyword(args: Node<'_>, g: &Grammar, src: &[u8]) -> bool {
    do_keyword_value(args, g, src).is_some()
}

/// Content span of a string literal and whether it is anything but plain text.
fn string_content(s: Node<'_>, g: &Grammar) -> (Span, bool) {
    let whole = Span::of(s);
    let inner = match (
        s.child_by_field_id(g.f_quoted_start),
        s.child_by_field_id(g.f_quoted_end),
    ) {
        (Some(a), Some(b)) if a.end_byte() <= b.start_byte() => {
            let a = Span::of(a);
            let b = Span::of(b);
            Span {
                start_byte: a.end_byte,
                start: a.end,
                end_byte: b.start_byte,
                end: b.start,
            }
        }
        _ => whole,
    };
    let n = s.named_child_count();
    let plain = n == 0
        || (n == 1
            && s.named_child(0)
                .is_some_and(|c| g.kind(c) == K::QuotedContent));
    (inner, !plain)
}
