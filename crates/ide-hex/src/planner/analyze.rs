//! Static analysis of a `mix.exs`: where its `deps` come from, whether they are a single
//! list literal, which packages it declares, and where a dependency could go when the
//! IDE must not edit (ADR 0232). Text only: nothing is evaluated (safe untrusted).

use ide_index::{Pos, Span};
use tree_sitter::{Node, Parser, Tree};

/// One element of a `deps` list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepEntry {
    /// The whole element.
    pub span: Span,
    /// The dependency (app) name when the element is `{:name, …}` (or `f(:name, …)`, then
    /// `certain` is false).
    pub name: Option<String>,
    /// `hex: :package` when given (the Hex package differs from the app name).
    pub hex: Option<String>,
    /// The requirement string literal, when the second element is one.
    pub requirement: Option<String>,
    /// Source text of the options after the requirement (`only: [:dev, :test]`), if any.
    pub options: Option<String>,
    /// False when the name was read from a helper call (`dep(:jason)`), not a tuple.
    pub certain: bool,
}

impl DepEntry {
    /// The Hex package this element declares: `hex:` when given, else the app name.
    pub fn package(&self) -> Option<&str> {
        self.hex.as_deref().or(self.name.as_deref())
    }
}

/// Where the literal `deps` list lives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListHome {
    /// Inline in `project/0`: `deps: [ … ]`.
    Inline,
    /// The body of a zero-arity function (`defp deps do [ … ] end`).
    Function {
        /// The function name (`deps`).
        name: String,
        /// The whole `def`/`defp`.
        span: Span,
    },
}

/// A place the user may want to edit by hand when the IDE does not (W12 step 6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    /// What to highlight.
    pub span: Span,
    /// What it is, for the UI ("list in `base_deps/0`", "`else` branch").
    pub label: String,
    /// True for a list literal (a tuple could be added to it by hand).
    pub is_list: bool,
}

/// Why `deps` is not a single list literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotLiteral {
    /// `a ++ b`.
    Concatenation,
    /// `if`/`unless`/`case`/`cond`.
    Conditional,
    /// A module attribute.
    Attribute,
    /// A call to something other than one local zero-arity function returning a list
    /// (`Enum.map(…)`, a helper with arguments, several clauses).
    Call,
    /// `project/0` is not a literal keyword list, so `deps:` cannot be located for certain.
    ProjectNotLiteral,
    /// Something else (a variable, a pipe).
    Other,
    /// The `deps` source has syntax errors; editing it could make things worse.
    SyntaxError,
}

impl NotLiteral {
    /// One sentence for the UI.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Concatenation => "deps are concatenated from several lists",
            Self::Conditional => "deps depend on a condition",
            Self::Attribute => "deps come from a module attribute",
            Self::Call => "deps are built by a function call",
            Self::ProjectNotLiteral => "project/0 is not a literal keyword list",
            Self::Other => "deps are not a single list literal",
            Self::SyntaxError => "the deps definition has syntax errors",
        }
    }
}

/// The shape of a project's `deps`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DepsShape {
    /// One list literal the planner may edit.
    Literal {
        /// The `[ … ]` node.
        list: Span,
        /// Where it lives.
        home: ListHome,
    },
    /// Anything else: show the tuple to copy and the candidates (never edited).
    NotLiteral {
        /// Why.
        reason: NotLiteral,
        /// The expression `deps` evaluates (the `deps:` value or the function body).
        expr: Span,
        /// Places to highlight.
        candidates: Vec<Candidate>,
    },
    /// `project/0` has no `deps:` key: the project declares no dependencies.
    NoDepsKey {
        /// The `project/0` keyword list, when literal (a candidate for `deps: [...]`).
        project_list: Option<Span>,
    },
    /// No Mix project module (`use Mix.Project` / `def project`) was found.
    NoProject,
}

/// Everything the planner needs from one `mix.exs`.
///
/// Invariant: spans refer to the analysed text; `entries` are in source order and, for a
/// [`DepsShape::Literal`], are exactly that list's elements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DepsAnalysis {
    /// The shape.
    pub shape: DepsShape,
    /// Every dependency element found (the literal list's, or those inside candidates).
    pub entries: Vec<DepEntry>,
    /// The file has syntax errors somewhere (not necessarily in `deps`).
    pub has_errors: bool,
}

impl DepsAnalysis {
    /// The elements declaring `package` (by `hex:` option or app name).
    pub fn declarations<'a>(&'a self, package: &'a str) -> impl Iterator<Item = &'a DepEntry> {
        self.entries
            .iter()
            .filter(move |e| e.package() == Some(package) || e.name.as_deref() == Some(package))
    }
}

pub(crate) fn parse(text: &str) -> Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&ide_index::elixir_language())
        .expect("the bundled grammar loads");
    parser
        .parse(text, None)
        .expect("no timeout or cancellation set")
}

pub(crate) fn span(n: Node<'_>) -> Span {
    let p = |p: tree_sitter::Point| Pos::new(p.row as u32, p.column as u32);
    Span {
        start_byte: n.start_byte() as u32,
        end_byte: n.end_byte() as u32,
        start: p(n.start_position()),
        end: p(n.end_position()),
    }
}

pub(crate) fn named(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn non_comment(n: Node<'_>) -> Vec<Node<'_>> {
    named(n)
        .into_iter()
        .filter(|c| c.kind() != "comment")
        .collect()
}

fn text<'a>(src: &'a str, n: Node<'_>) -> &'a str {
    &src[n.byte_range()]
}

/// `name` of a call's target identifier.
fn call_name<'a>(src: &'a str, n: Node<'_>) -> Option<&'a str> {
    if n.kind() != "call" {
        return None;
    }
    let t = n.child_by_field_name("target")?;
    (t.kind() == "identifier").then(|| text(src, t))
}

fn args(n: Node<'_>) -> Option<Node<'_>> {
    named(n).into_iter().find(|c| c.kind() == "arguments")
}

fn do_block(n: Node<'_>) -> Option<Node<'_>> {
    named(n).into_iter().find(|c| c.kind() == "do_block")
}

/// The atom name without `:` (`:jason` → `jason`); `None` for quoted atoms.
fn atom_name(src: &str, n: Node<'_>) -> Option<String> {
    let t = text(src, n);
    (n.kind() == "atom" && t.len() > 1 && !t.starts_with(":\""))
        .then(|| t.trim_start_matches(':').to_owned())
}

fn string_literal(src: &str, n: Node<'_>) -> Option<String> {
    if n.kind() != "string" {
        return None;
    }
    let parts = named(n);
    match parts.as_slice() {
        [] => Some(String::new()),
        [q] if q.kind() == "quoted_content" => Some(text(src, *q).to_owned()),
        _ => None, // interpolation or escapes: not a plain literal
    }
}

/// A function definition in the project module.
struct Def<'t> {
    name: String,
    arity: usize,
    node: Node<'t>,
    /// The body's expressions (do block or `do:` value).
    body: Vec<Node<'t>>,
}

fn def_of<'t>(src: &str, n: Node<'t>) -> Option<Def<'t>> {
    let kw = call_name(src, n)?;
    if kw != "def" && kw != "defp" {
        return None;
    }
    let a = args(n)?;
    let parts = non_comment(a);
    let head = *parts.first()?;
    let (name, arity) = match head.kind() {
        "identifier" => (text(src, head).to_owned(), 0),
        "call" => {
            let name = call_name(src, head)?.to_owned();
            let arity = args(head).map_or(0, |x| non_comment(x).len());
            (name, arity)
        }
        _ => return None,
    };
    let body = if let Some(b) = do_block(n) {
        non_comment(b)
    } else {
        // `def f, do: expr`
        parts
            .iter()
            .skip(1)
            .find(|k| k.kind() == "keywords")
            .and_then(|k| keyword_value(src, *k, "do"))
            .into_iter()
            .collect()
    };
    Some(Def {
        name,
        arity,
        node: n,
        body,
    })
}

/// The value of `key:` in a `keywords` node.
fn keyword_value<'t>(src: &str, kws: Node<'t>, key: &str) -> Option<Node<'t>> {
    named(kws).into_iter().find_map(|p| {
        let k = p.child_by_field_name("key")?;
        let kt = text(src, k).trim_end();
        (kt.strip_suffix(':') == Some(key)).then(|| p.child_by_field_name("value"))?
    })
}

/// The keyword pairs of a list literal (`[app: :x, deps: deps()]`).
fn list_keywords(n: Node<'_>) -> Option<Node<'_>> {
    if n.kind() != "list" {
        return None;
    }
    let parts = non_comment(n);
    match parts.as_slice() {
        [k] if k.kind() == "keywords" => Some(*k),
        _ => None,
    }
}

struct Module<'t> {
    defs: Vec<Def<'t>>,
    /// `@name value` definitions.
    attrs: Vec<(String, Node<'t>, Node<'t>)>,
    uses_mix: bool,
}

fn modules<'t>(src: &str, root: Node<'t>) -> Vec<Module<'t>> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        for c in named(n) {
            if call_name(src, c) == Some("defmodule") {
                if let Some(b) = do_block(c) {
                    let mut m = Module {
                        defs: Vec::new(),
                        attrs: Vec::new(),
                        uses_mix: false,
                    };
                    for s in non_comment(b) {
                        if call_name(src, s) == Some("use")
                            && args(s).is_some_and(|a| {
                                non_comment(a)
                                    .first()
                                    .is_some_and(|x| text(src, *x) == "Mix.Project")
                            })
                        {
                            m.uses_mix = true;
                        } else if let Some(d) = def_of(src, s) {
                            m.defs.push(d);
                        } else if s.kind() == "unary_operator"
                            && s.child_by_field_name("operator")
                                .is_some_and(|o| text(src, o) == "@")
                            && let Some(op) = s.child_by_field_name("operand")
                            && op.kind() == "call"
                            && let Some(name) = call_name(src, op)
                            && let Some(v) = args(op).and_then(|a| non_comment(a).first().copied())
                        {
                            m.attrs.push((name.to_owned(), s, v));
                        }
                    }
                    out.push(m);
                    stack.push(b);
                }
            } else if c.kind() != "comment" && c.kind() != "call" {
                stack.push(c);
            }
        }
    }
    out
}

/// Analyses `mix.exs` source text.
pub fn analyze(text: &str) -> DepsAnalysis {
    let tree = parse(text);
    analyze_tree(text, &tree)
}

pub(crate) fn analyze_tree(src: &str, tree: &Tree) -> DepsAnalysis {
    let root = tree.root_node();
    let has_errors = root.has_error();
    let mods = modules(src, root);
    let module = mods.iter().find(|m| m.uses_mix).or_else(|| {
        mods.iter()
            .find(|m| m.defs.iter().any(|d| d.name == "project" && d.arity == 0))
    });
    let mut a = DepsAnalysis {
        shape: DepsShape::NoProject,
        entries: Vec::new(),
        has_errors,
    };
    let Some(m) = module else {
        return a;
    };
    let project = m.defs.iter().find(|d| d.name == "project" && d.arity == 0);
    let project_list = project.and_then(|p| match p.body.as_slice() {
        [l] => list_keywords(*l).map(|k| (*l, k)),
        _ => None,
    });
    let Some((plist, pkws)) = project_list else {
        // `project/0` is computed: if a `deps/0` exists it is likely the source; show it.
        let mut w = Walker::new(src, m);
        let expr = project.map(|p| span(p.node));
        if let Some(d) = m.defs.iter().find(|d| d.name == "deps" && d.arity == 0) {
            let _ = w.function(d);
        }
        a.shape = match expr {
            Some(expr) => DepsShape::NotLiteral {
                reason: NotLiteral::ProjectNotLiteral,
                expr,
                candidates: w.candidates,
            },
            None => DepsShape::NoProject,
        };
        a.entries = w.entries;
        return a;
    };
    let Some(value) = keyword_value(src, pkws, "deps") else {
        a.shape = DepsShape::NoDepsKey {
            project_list: Some(span(plist)),
        };
        return a;
    };
    // `deps: [ … ]` or `deps: name()` with one zero-arity clause returning a list.
    if value.kind() == "list" {
        return literal(src, a, value, ListHome::Inline);
    }
    if let Some(name) = local_zero_call(src, value) {
        let clauses: Vec<&Def<'_>> = m
            .defs
            .iter()
            .filter(|d| d.name == name && d.arity == 0)
            .collect();
        if let [d] = clauses.as_slice()
            && let [l] = d.body.as_slice()
            && l.kind() == "list"
        {
            let home = ListHome::Function {
                name: name.to_owned(),
                span: span(d.node),
            };
            return literal(src, a, *l, home);
        }
    }
    let mut w = Walker::new(src, m);
    let reason = w.expr(value, 0);
    a.shape = DepsShape::NotLiteral {
        reason,
        expr: span(value),
        candidates: w.candidates,
    };
    a.entries = w.entries;
    a
}

fn literal(src: &str, mut a: DepsAnalysis, list: Node<'_>, home: ListHome) -> DepsAnalysis {
    if list.has_error() {
        let expr = span(list);
        a.entries = entries_of(src, list);
        a.shape = DepsShape::NotLiteral {
            reason: NotLiteral::SyntaxError,
            expr,
            candidates: vec![Candidate {
                span: expr,
                label: "deps list (has syntax errors)".to_owned(),
                is_list: true,
            }],
        };
        return a;
    }
    a.entries = entries_of(src, list);
    a.shape = DepsShape::Literal {
        list: span(list),
        home,
    };
    a
}

/// `name()` or a bare `name` identifier.
fn local_zero_call<'a>(src: &'a str, n: Node<'_>) -> Option<&'a str> {
    match n.kind() {
        "call" => {
            let name = call_name(src, n)?;
            let a = args(n);
            (a.is_none_or(|a| non_comment(a).is_empty()) && do_block(n).is_none()).then_some(name)
        }
        "identifier" => Some(text(src, n)),
        _ => None,
    }
}

/// Elements of a list literal, comments skipped.
pub(crate) fn entries_of(src: &str, list: Node<'_>) -> Vec<DepEntry> {
    non_comment(list)
        .into_iter()
        .map(|el| entry(src, el))
        .collect()
}

fn entry(src: &str, el: Node<'_>) -> DepEntry {
    let mut e = DepEntry {
        span: span(el),
        name: None,
        hex: None,
        requirement: None,
        options: None,
        certain: true,
    };
    match el.kind() {
        "tuple" => {
            let parts = non_comment(el);
            e.name = parts.first().and_then(|a| atom_name(src, *a));
            let mut rest = parts.iter().skip(1);
            let mut next = rest.next();
            if let Some(s) = next.and_then(|n| string_literal(src, *n)) {
                e.requirement = Some(s);
                next = rest.next();
            }
            if let Some(k) = next.filter(|k| k.kind() == "keywords") {
                e.options = Some(text(src, *k).to_owned());
                e.hex = keyword_value(src, *k, "hex").and_then(|v| atom_name(src, v));
            }
        }
        "call" => {
            // `dep(:jason)`: a helper building the tuple.
            e.name = args(el)
                .and_then(|a| non_comment(a).first().copied())
                .and_then(|a| atom_name(src, a));
            e.certain = false;
        }
        _ => {}
    }
    e
}

/// Walks a non-literal `deps` expression collecting candidates and entries.
struct Walker<'s, 'm, 't> {
    src: &'s str,
    module: &'m Module<'t>,
    candidates: Vec<Candidate>,
    entries: Vec<DepEntry>,
    visited: Vec<usize>,
}

const MAX_DEPTH: u32 = 8;

impl<'s, 'm, 't> Walker<'s, 'm, 't> {
    fn new(src: &'s str, module: &'m Module<'t>) -> Self {
        Self {
            src,
            module,
            candidates: Vec::new(),
            entries: Vec::new(),
            visited: Vec::new(),
        }
    }

    fn list(&mut self, n: Node<'_>, label: String) {
        self.candidates.push(Candidate {
            span: span(n),
            label,
            is_list: true,
        });
        self.entries.extend(entries_of(self.src, n));
    }

    fn function(&mut self, d: &Def<'_>) -> NotLiteral {
        if self.visited.contains(&d.node.id()) {
            return NotLiteral::Other;
        }
        self.visited.push(d.node.id());
        let label = format!("`{}/{}`", d.name, d.arity);
        self.candidates.push(Candidate {
            span: span(d.node),
            label: label.clone(),
            is_list: false,
        });
        match d.body.last() {
            Some(last) => self.branch(*last, &format!("list in {label}"), 1),
            None => NotLiteral::Other,
        }
    }

    /// An expression whose value is (part of) the deps; returns why it is not literal.
    fn expr(&mut self, n: Node<'_>, depth: u32) -> NotLiteral {
        let src = self.src;
        if depth > MAX_DEPTH {
            return NotLiteral::Other;
        }
        match n.kind() {
            "binary_operator"
                if n.child_by_field_name("operator")
                    .is_some_and(|o| text(src, o) == "++") =>
            {
                for side in ["left", "right"] {
                    if let Some(s) = n.child_by_field_name(side) {
                        self.branch(s, "list in the concatenation", depth + 1);
                    }
                }
                NotLiteral::Concatenation
            }
            "unary_operator"
                if n.child_by_field_name("operator")
                    .is_some_and(|o| text(src, o) == "@") =>
            {
                let name = n
                    .child_by_field_name("operand")
                    .map(|o| text(src, o).to_owned())
                    .unwrap_or_default();
                if let Some((_, def, v)) = self.module.attrs.iter().find(|(a, _, _)| *a == name) {
                    self.candidates.push(Candidate {
                        span: span(*def),
                        label: format!("`@{name}`"),
                        is_list: false,
                    });
                    self.branch(*v, &format!("list in `@{name}`"), depth + 1);
                }
                NotLiteral::Attribute
            }
            "call" => {
                let name = call_name(src, n);
                if let Some(kw @ ("if" | "unless" | "case" | "cond" | "with")) = name {
                    if let Some(b) = do_block(n) {
                        self.blocks(b, kw, depth + 1);
                    }
                    return NotLiteral::Conditional;
                }
                if let Some(f) = local_zero_call(src, n) {
                    let defs: Vec<&Def<'t>> = self
                        .module
                        .defs
                        .iter()
                        .filter(|d| d.name == f && d.arity == 0)
                        .collect();
                    return match defs.as_slice() {
                        [d] => match self.function(d) {
                            // A function returning one list was handled by the caller; a
                            // list here means it is reached through something else.
                            NotLiteral::Other => NotLiteral::Call,
                            r => r,
                        },
                        _ => {
                            for d in defs {
                                let _ = self.function(d);
                            }
                            NotLiteral::Call
                        }
                    };
                }
                // A remote or helper call (`Enum.map(@libs, …)`): highlight it; look at its
                // arguments for attributes and lists (`dep(:jason)` entries).
                self.candidates.push(Candidate {
                    span: span(n),
                    label: format!(
                        "built by `{}`",
                        n.child_by_field_name("target")
                            .map_or("a call", |t| text(src, t))
                    ),
                    is_list: false,
                });
                if let Some(a) = args(n) {
                    for x in non_comment(a) {
                        if x.kind() == "list" || x.kind() == "unary_operator" {
                            let _ = self.expr(x, depth + 1);
                        }
                    }
                }
                NotLiteral::Call
            }
            "list" => {
                self.list(n, "deps list".to_owned());
                NotLiteral::Other
            }
            _ => NotLiteral::Other,
        }
    }

    /// A sub-expression: a list becomes a candidate, anything else is walked.
    fn branch(&mut self, n: Node<'_>, list_label: &str, depth: u32) -> NotLiteral {
        if n.kind() == "list" {
            self.list(n, list_label.to_owned());
            NotLiteral::Other
        } else {
            self.expr(n, depth)
        }
    }

    fn blocks(&mut self, do_block: Node<'_>, kw: &str, depth: u32) {
        let label = format!("`{kw}` branch");
        // The `do` part's own last expression (`if`/`unless`), then `else`, then clauses.
        if let Some(l) = non_comment(do_block)
            .into_iter()
            .rfind(|c| !c.kind().ends_with("_block") && c.kind() != "stab_clause")
        {
            let _ = self.branch(l, &label, depth);
        }
        for part in named(do_block) {
            match part.kind() {
                "else_block" => {
                    if let Some(l) = non_comment(part).last() {
                        let _ = self.branch(*l, "`else` branch", depth);
                    }
                }
                "stab_clause" => {
                    if let Some(body) = part.child_by_field_name("right")
                        && let Some(l) = non_comment(body).last()
                    {
                        let _ = self.branch(*l, &label, depth);
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> String {
        let p = format!(
            "{}/../../fixtures/packages/{name}/mix.exs",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::read_to_string(p).unwrap().replace("\r\n", "\n")
    }

    fn names(a: &DepsAnalysis) -> Vec<&str> {
        a.entries.iter().filter_map(|e| e.name.as_deref()).collect()
    }

    #[test]
    fn literal_in_function() {
        let a = analyze(&fixture("simple"));
        assert!(matches!(
            a.shape,
            DepsShape::Literal { home: ListHome::Function { ref name, .. }, .. } if name == "deps"
        ));
        assert_eq!(names(&a), ["jason", "plug"]);
        assert_eq!(a.entries[0].requirement.as_deref(), Some("~> 1.4"));
    }

    #[test]
    fn literal_inline() {
        let a = analyze(&fixture("one_line"));
        assert!(matches!(
            a.shape,
            DepsShape::Literal {
                home: ListHome::Inline,
                ..
            }
        ));
        assert_eq!(names(&a), ["jason", "plug"]);
    }

    #[test]
    fn commented_dep_is_not_declared() {
        let a = analyze(&fixture("comments"));
        assert_eq!(names(&a), ["jason", "plug"]);
        assert_eq!(a.declarations("poison").count(), 0);
    }

    #[test]
    fn declared_options() {
        let a = analyze(&fixture("declared"));
        let j = a.declarations("jason").next().unwrap();
        assert_eq!(j.requirement.as_deref(), Some("~> 1.2"));
        assert_eq!(j.options.as_deref(), Some("only: [:dev, :test]"));
        assert_eq!(names(&a), ["jason", "plug", "local_lib", "forked"]);
        assert_eq!(a.entries[2].requirement, None);
    }

    #[test]
    fn non_literal_shapes() {
        let a = analyze(&fixture("conditional"));
        let DepsShape::NotLiteral {
            reason, candidates, ..
        } = &a.shape
        else {
            panic!("{:?}", a.shape)
        };
        assert_eq!(*reason, NotLiteral::Conditional);
        let lists: Vec<&str> = candidates
            .iter()
            .filter(|c| c.is_list)
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(lists, ["`if` branch", "`else` branch"]);
        assert_eq!(a.declarations("jason").count(), 2);

        let a = analyze(&fixture("concatenated"));
        let DepsShape::NotLiteral {
            reason, candidates, ..
        } = &a.shape
        else {
            panic!()
        };
        assert_eq!(*reason, NotLiteral::Concatenation);
        let labels: Vec<&str> = candidates.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "`base_deps/0`",
                "list in `base_deps/0`",
                "`dev_deps/0`",
                "list in `dev_deps/0`"
            ]
        );
        assert_eq!(names(&a), ["jason", "credo"]);

        let a = analyze(&fixture("helper_built"));
        let DepsShape::NotLiteral { candidates, .. } = &a.shape else {
            panic!()
        };
        assert!(candidates.iter().any(|c| c.label == "built by `Enum.map`"));
        assert!(candidates.iter().any(|c| c.label == "`@plug_libs`"));
        let j = a.declarations("jason").next().unwrap();
        assert!(!j.certain);
    }

    #[test]
    fn umbrella_root_and_children() {
        let root = analyze(&fixture("umbrella"));
        assert_eq!(names(&root), ["credo"]);
        let web = analyze(&fixture("umbrella/apps/web"));
        assert_eq!(names(&web), ["core", "plug"]);
    }

    #[test]
    fn no_deps_key_and_no_project() {
        let a = analyze(
            "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [app: :x]\nend\n",
        );
        assert!(matches!(
            a.shape,
            DepsShape::NoDepsKey {
                project_list: Some(_)
            }
        ));
        assert_eq!(analyze("defmodule X do\nend\n").shape, DepsShape::NoProject);
    }

    #[test]
    fn syntax_error_in_list_refuses() {
        let a = analyze(
            "defmodule X.MixProject do\n  use Mix.Project\n  def project, do: [deps: deps()]\n  defp deps do\n    [{:a, \"~> 1.0\"}, {:b, ]\n  end\nend\n",
        );
        assert!(matches!(
            a.shape,
            DepsShape::NotLiteral {
                reason: NotLiteral::SyntaxError,
                ..
            } | DepsShape::NotLiteral { .. }
        ));
    }

    #[test]
    fn attribute_deps() {
        let a = analyze(
            "defmodule X.MixProject do\n  use Mix.Project\n  @deps [{:a, \"~> 1.0\"}]\n  def project, do: [deps: @deps]\nend\n",
        );
        let DepsShape::NotLiteral {
            reason, candidates, ..
        } = &a.shape
        else {
            panic!()
        };
        assert_eq!(*reason, NotLiteral::Attribute);
        assert_eq!(candidates.len(), 2);
        assert_eq!(names(&a), ["a"]);
    }
}
