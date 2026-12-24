//! Restructurings of one file (ADR 0546): rename a variable in its scope, pipe ↔ nested
//! call, extract function, inline variable, extract module attribute, introduce `alias`.
//! Each is a plan like a rename: the preview is the edit; nothing is written before Apply.
//!
//! Layout follows `mix format` (98 columns, two-space indent): a result that fits stays
//! on one line, a longer one is broken as the formatter breaks it (arguments one per
//! line; a pipeline one stage per line).

use std::ops::Range;
use std::time::Instant;

use tree_sitter::{Node, Tree};

use crate::facts::{self, Role, Want};
use crate::plan::{Edits, Focus, Plan, Severity, UsageKind, file_edit};
use crate::project::{Project, Source};
use crate::scope::{self, Vars};
use crate::syntax::{self, args, call_name, field, op, text};

/// `mix format`'s default line length.
pub const LINE_LENGTH: usize = 98;

fn start(title: String) -> (Plan, Instant) {
    (
        Plan {
            title,
            ..Plan::default()
        },
        Instant::now(),
    )
}

fn refuse(mut plan: Plan, msg: impl Into<String>) -> Plan {
    plan.conflict(Severity::Error, msg);
    plan
}

fn finish(mut plan: Plan, rel: &str, src: &Source, edits: Edits, t0: Instant) -> Plan {
    // The cursor target moves with the `\r`s a CRLF file's new lines get (ADR 1112).
    if let Some(f) = plan.focus.as_mut()
        && f.rel == rel
    {
        f.range = edits.map_converted(&src.text, f.range.start)
            ..edits.map_converted(&src.text, f.range.end);
    }
    if let Some(fe) = file_edit(rel, src, edits, None, &mut plan) {
        plan.files.push(fe);
    }
    plan.finish();
    plan.stats.elapsed = t0.elapsed();
    plan
}

fn load(project: &Project, rel: &str) -> Result<(Source, Tree), String> {
    let src = crate::plan::single(project, rel)?;
    let tree = syntax::parse(&src.text).ok_or("the file could not be parsed")?;
    Ok((src, tree))
}

fn def_call<'t>(mut n: Node<'t>, src: &str) -> Option<Node<'t>> {
    loop {
        if n.kind() == "call"
            && matches!(
                call_name(n, src),
                "def" | "defp" | "defmacro" | "defmacrop" | "defguard" | "defguardp"
            )
        {
            return Some(n);
        }
        n = n.parent()?;
    }
}

fn module_call<'t>(mut n: Node<'t>, src: &str) -> Option<Node<'t>> {
    loop {
        if n.kind() == "call" && call_name(n, src) == "defmodule" {
            return Some(n);
        }
        n = n.parent()?;
    }
}

/// The trimmed byte range of a selection.
fn trim(src: &str, r: Range<usize>) -> Range<usize> {
    let s = &src[r.clone()];
    let lead = s.len() - s.trim_start().len();
    let trail = s.len() - s.trim_end().len();
    (r.start + lead)..(r.end - trail).max(r.start + lead)
}

/// The named node whose range is exactly `r`, if any.
fn exact_node(tree: &Tree, r: Range<usize>) -> Option<Node<'_>> {
    let mut n = tree
        .root_node()
        .named_descendant_for_byte_range(r.start, r.end)?;
    loop {
        if n.byte_range() == r {
            return Some(n);
        }
        if n.start_byte() < r.start || n.end_byte() > r.end {
            // Climb while the parent has the same range (wrappers).
            let p = n.parent()?;
            if p.byte_range() == r {
                return Some(p);
            }
            return None;
        }
        n = n.parent()?;
    }
}

// ---- rename a variable ---------------------------------------------------------------

/// Rename the variable at `offset` within its scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableRename {
    /// The file.
    pub rel: String,
    /// An occurrence's byte offset.
    pub offset: usize,
    /// The new name.
    pub to: String,
}

pub(crate) fn rename_variable(req: &VariableRename, project: &Project) -> Plan {
    let (plan, t0) = start(format!("Rename variable to {}", req.to));
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    let vars = Vars::collect(&tree, s);
    let Some(i) = vars.at(req.offset) else {
        return refuse(plan, "There is no variable at the cursor");
    };
    let name = s[vars.occ[i].range.clone()].to_owned();
    let mut plan = plan;
    plan.title = format!("Rename variable {name} to {}", req.to);
    if !syntax::is_variable_name(&req.to) {
        return refuse(plan, format!("{} is not a valid variable name", req.to));
    }
    if req.to == name {
        return refuse(plan, "The new name is the current name");
    }
    let set = vars.same_variable(i, s);
    if set.is_empty() {
        return refuse(
            plan,
            format!("{name} is not bound here (a variable from outside the file, or a typo)"),
        );
    }
    let b = vars.resolve(i, s).unwrap_or(i);
    let scope = vars.occ[b].scope;
    let region = vars.scopes[scope as usize].range.clone();
    // The new name must not be in use where the variable is.
    for (j, o) in vars.occ.iter().enumerate() {
        if s[o.range.clone()] != *req.to {
            continue;
        }
        let inside = region.start <= o.range.start && o.range.end <= region.end;
        let visible = o.binding && vars.encloses(o.scope, scope) && o.effect <= region.end;
        if inside || visible {
            plan.conflict_at(
                Severity::Error,
                format!("{} is already a variable here", req.to),
                &req.rel,
                s,
                vars.occ[j].range.start,
            );
            break;
        }
    }
    let mut edits = Edits::default();
    for j in set {
        let o = &vars.occ[j];
        let kind = if o.binding {
            UsageKind::Definition
        } else {
            UsageKind::Reference
        };
        edits.push(o.range.clone(), req.to.clone(), kind);
    }
    finish(plan, &req.rel, &src, edits, t0)
}

// ---- pipe ↔ nested call -------------------------------------------------------------

/// Turn the pipeline at `offset` into nested calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipeToCall {
    /// The file.
    pub rel: String,
    /// A byte offset in the pipeline.
    pub offset: usize,
}

/// Turn the nested calls at `offset` into a pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallToPipe {
    /// The file.
    pub rel: String,
    /// A byte offset in the call.
    pub offset: usize,
}

fn is_pipe(n: Node, src: &str) -> bool {
    n.kind() == "binary_operator" && op(n, src) == "|>"
}

/// The whole pipeline around `offset`.
pub(crate) fn pipeline_at<'t>(tree: &'t Tree, src: &str, offset: usize) -> Option<Node<'t>> {
    let mut n = tree.root_node().descendant_for_byte_range(offset, offset)?;
    while !is_pipe(n, src) {
        n = n.parent()?;
    }
    while let Some(p) = n.parent() {
        if is_pipe(p, src) && field(p, "left").is_some_and(|l| l.id() == n.id()) {
            n = p;
        } else {
            break;
        }
    }
    Some(n)
}

/// A rendered call: its target and arguments, laid out on demand.
struct Rendered {
    target: String,
    args: Vec<Piece>,
}

enum Piece {
    Text(String),
    Call(Box<Rendered>),
}

impl Piece {
    fn flat(&self) -> String {
        match self {
            Piece::Text(t) => t.clone(),
            Piece::Call(c) => c.flat(),
        }
    }

    fn layout(&self, indent: usize, col: usize) -> String {
        match self {
            Piece::Text(t) => t.clone(),
            Piece::Call(c) => c.layout(indent, col),
        }
    }
}

impl Rendered {
    fn flat(&self) -> String {
        let a: Vec<String> = self.args.iter().map(Piece::flat).collect();
        format!("{}({})", self.target, a.join(", "))
    }

    /// Fits from column `col`, else arguments one per line at `indent + 2`.
    fn layout(&self, indent: usize, col: usize) -> String {
        let flat = self.flat();
        if col + flat.len() <= LINE_LENGTH && !flat.contains('\n') {
            return flat;
        }
        let pad = " ".repeat(indent + 2);
        let mut out = format!("{}(\n", self.target);
        for (i, a) in self.args.iter().enumerate() {
            out.push_str(&pad);
            out.push_str(&a.layout(indent + 2, indent + 2));
            if i + 1 < self.args.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str(&" ".repeat(indent));
        out.push(')');
        out
    }
}

/// The rest of the line after `end` (what follows the replaced text).
fn tail_len(src: &str, end: usize) -> usize {
    src[end..].find('\n').unwrap_or(src.len() - end)
}

pub(crate) fn pipe_to_call(req: &PipeToCall, project: &Project) -> Plan {
    let (plan, t0) = start("Convert Pipe to Nested Calls".into());
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    let Some(top) = pipeline_at(&tree, s, req.offset) else {
        return refuse(plan, "There is no pipeline (|>) at the cursor");
    };
    let mut stages = Vec::new();
    let mut cur = top;
    while is_pipe(cur, s) {
        let Some(r) = field(cur, "right") else {
            return refuse(plan, "The pipeline is incomplete");
        };
        stages.push(r);
        cur = field(cur, "left").unwrap_or(cur);
    }
    stages.reverse();
    let mut acc = Piece::Text(text(cur, s).to_owned());
    for st in stages {
        let (target, rest): (String, Vec<String>) = match st.kind() {
            "identifier" => (text(st, s).to_owned(), Vec::new()),
            "call"
                if syntax::do_block(st).is_none()
                    && (syntax::has_parens(st) || syntax::call_args(st).is_none()) =>
            {
                let Some(t) = field(st, "target") else {
                    return refuse(plan, "A stage of the pipeline is not a call");
                };
                (
                    text(t, s).to_owned(),
                    args(st).iter().map(|a| text(*a, s).to_owned()).collect(),
                )
            }
            _ => {
                return refuse(
                    plan,
                    "Every stage must be a call with parentheses (no do-blocks)",
                );
            }
        };
        let mut a = vec![acc];
        a.extend(rest.into_iter().map(Piece::Text));
        acc = Piece::Call(Box::new(Rendered { target, args: a }));
    }
    let col = syntax::line_col(s, top.start_byte()).1 as usize;
    let indent = syntax::indent_of(s, top.start_byte()).len();
    let tail = tail_len(s, top.end_byte());
    let flat = acc.flat();
    let new = if col + flat.len() + tail <= LINE_LENGTH && !flat.contains('\n') {
        flat
    } else {
        acc.layout(indent, col)
    };
    let mut edits = Edits::default();
    edits.push(top.byte_range(), new, UsageKind::Code);
    finish(plan, &req.rel, &src, edits, t0)
}

/// Calls that cannot be pipe stages.
const SPECIAL: &[&str] = &[
    "if",
    "unless",
    "case",
    "cond",
    "with",
    "for",
    "fn",
    "quote",
    "unquote",
    "unquote_splicing",
    "receive",
    "try",
    "def",
    "defp",
    "defmacro",
    "defmacrop",
    "defmodule",
    "alias",
    "import",
    "require",
    "use",
    "super",
    "__block__",
    "&",
    "raise",
    "reraise",
    "throw",
];

fn pipeable(c: Node, src: &str) -> bool {
    if c.kind() != "call" || syntax::do_block(c).is_some() || !syntax::has_parens(c) {
        return false;
    }
    let Some(t) = field(c, "target") else {
        return false;
    };
    if t.kind() == "identifier" && SPECIAL.contains(&text(t, src)) {
        return false;
    }
    // `f.(x)` (anonymous call) pipes as `x |> f.()`; fine. Keyword-only args do not.
    args(c).first().is_some_and(|a| a.kind() != "keywords")
}

fn first_arg_of(parent_call: Node, n: Node) -> bool {
    args(parent_call).first().is_some_and(|a| a.id() == n.id())
}

/// The outermost nested call at `offset` that can become a pipeline.
pub(crate) fn nested_call_at<'t>(tree: &'t Tree, src: &str, offset: usize) -> Option<Node<'t>> {
    let mut n = tree.root_node().descendant_for_byte_range(offset, offset)?;
    while !pipeable(n, src) {
        n = n.parent()?;
    }
    while let Some(a) = n.parent()
        && let Some(p) = a.parent()
        && a.kind() == "arguments"
        && pipeable(p, src)
        && first_arg_of(p, n)
    {
        n = p;
    }
    Some(n)
}

pub(crate) fn call_to_pipe(req: &CallToPipe, project: &Project) -> Plan {
    let (plan, t0) = start("Convert Nested Calls to Pipe".into());
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    let Some(top) = nested_call_at(&tree, s, req.offset) else {
        return refuse(plan, "There is no call with arguments at the cursor");
    };
    // Outermost first.
    let mut stages: Vec<String> = Vec::new();
    let mut cur = top;
    let head = loop {
        let a = args(cur);
        let first = a[0];
        let target = field(cur, "target").map_or("", |t| text(t, s));
        // The other arguments, joined on one line: a call `mix format` broke one argument
        // per line becomes a stage that fits again. With comments between them, as written.
        let commented = syntax::call_args(cur).is_some_and(|al| {
            let mut c = al.walk();
            al.children(&mut c).any(|ch| ch.kind() == "comment")
        });
        let rest = if a.len() <= 1 {
            String::new()
        } else if commented {
            s[a[1].start_byte()..a[a.len() - 1].end_byte()]
                .trim()
                .to_owned()
        } else {
            a[1..]
                .iter()
                .map(|x| text(*x, s))
                .collect::<Vec<_>>()
                .join(", ")
        };
        stages.push(format!("{target}({rest})"));
        if pipeable(first, s) {
            cur = first;
        } else {
            break text(first, s).to_owned();
        }
    };
    stages.reverse();
    let flat = {
        let mut o = head.clone();
        for st in &stages {
            o.push_str(" |> ");
            o.push_str(st);
        }
        o
    };
    let col = syntax::line_col(s, top.start_byte()).1 as usize;
    let indent = syntax::indent_of(s, top.start_byte()).len();
    let tail = tail_len(s, top.end_byte());
    let parent = top.parent();
    let after_match = parent.filter(|p| {
        p.kind() == "binary_operator"
            && op(*p, s) == "="
            && field(*p, "right").is_some_and(|r| r.id() == top.id())
    });
    let statement = parent.is_some_and(|p| matches!(p.kind(), "do_block" | "body" | "source"));
    let fits = col + flat.len() + tail <= LINE_LENGTH && !head.contains('\n');
    let mut edits = Edits::default();
    if fits || (!statement && after_match.is_none()) {
        edits.push(top.byte_range(), flat, UsageKind::Code);
    } else if let Some(m) = after_match {
        // `x =\n  head\n  |> f()`
        let pad = " ".repeat(indent + 2);
        let opnode = m.child_by_field_name("operator").unwrap_or(top);
        let mut o = format!("\n{pad}{head}");
        for st in &stages {
            o.push_str(&format!("\n{pad}|> {st}"));
        }
        edits.push(opnode.end_byte()..top.end_byte(), o, UsageKind::Code);
    } else {
        let pad = " ".repeat(col);
        let mut o = head;
        for st in &stages {
            o.push_str(&format!("\n{pad}|> {st}"));
        }
        edits.push(top.byte_range(), o, UsageKind::Code);
    }
    finish(plan, &req.rel, &src, edits, t0)
}

// ---- extract function ---------------------------------------------------------------

/// Extract the selected statements (or one expression) into a private function.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractFunction {
    /// The file.
    pub rel: String,
    /// The selection.
    pub range: Range<usize>,
    /// The new function's name.
    pub name: String,
}

/// The statements a selection covers, or the one expression it is.
pub(crate) enum Selected<'t> {
    Statements(Vec<Node<'t>>),
    Expression(Node<'t>),
}

pub(crate) fn selected<'t>(tree: &'t Tree, src: &str, range: Range<usize>) -> Option<Selected<'t>> {
    let r = trim(src, range);
    if r.is_empty() {
        return None;
    }
    let mut n = tree
        .root_node()
        .named_descendant_for_byte_range(r.start, r.end)?;
    // The block holding the selection.
    loop {
        if matches!(n.kind(), "do_block" | "body") && n.start_byte() <= r.start {
            break;
        }
        n = n.parent()?;
    }
    let kids: Vec<Node> = syntax::named(n)
        .into_iter()
        .filter(|k| k.end_byte() > r.start && k.start_byte() < r.end)
        .collect();
    let (first, last) = (kids.first()?, kids.last()?);
    if first.start_byte() >= r.start && last.end_byte() <= r.end {
        return Some(Selected::Statements(kids));
    }
    exact_node(tree, r).map(Selected::Expression)
}

pub(crate) fn extract_function(req: &ExtractFunction, project: &Project) -> Plan {
    let (plan, t0) = start(format!("Extract Function {}", req.name));
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    if !syntax::is_identifier(&req.name) {
        return refuse(plan, format!("{} is not a valid function name", req.name));
    }
    let Some(sel) = selected(&tree, s, req.range.clone()) else {
        return refuse(
            plan,
            "Select whole statements, or one expression, inside a function",
        );
    };
    let (range, statements) = match &sel {
        Selected::Statements(k) => (k[0].start_byte()..k[k.len() - 1].end_byte(), k.clone()),
        Selected::Expression(e) => (e.byte_range(), Vec::new()),
    };
    let anchor = match &sel {
        Selected::Statements(k) => k[0],
        Selected::Expression(e) => *e,
    };
    let Some(def) = def_call(anchor, s) else {
        return refuse(plan, "Select code inside a function");
    };
    if call_name(def, s).starts_with("defmacro") || call_name(def, s).starts_with("defguard") {
        return refuse(plan, "Extracting from a macro or a guard is not supported");
    }
    if def.byte_range() == range {
        return refuse(
            plan,
            "Select code inside the function, not the function itself",
        );
    }
    let vars = Vars::collect(&tree, s);
    let inside = |r: &Range<usize>| range.start <= r.start && r.end <= range.end;
    // Free variables become parameters, in order of first use.
    let mut params: Vec<String> = Vec::new();
    for (i, o) in vars.occ.iter().enumerate() {
        if !inside(&o.range) || o.binding {
            continue;
        }
        if let Some(b) = vars.resolve(i, s)
            && !inside(&vars.occ[b].range)
        {
            let n = s[o.range.clone()].to_owned();
            if !params.contains(&n) {
                params.push(n);
            }
        }
    }
    // Variables bound in the selection and used after it.
    let mut outputs: Vec<String> = Vec::new();
    for (i, o) in vars.occ.iter().enumerate() {
        if !o.binding || !inside(&o.range) {
            continue;
        }
        let used_after = vars.occ.iter().enumerate().any(|(j, u)| {
            !u.binding
                && u.range.start >= range.end
                && u.range.end <= def.end_byte()
                && vars.resolve(j, s) == Some(i)
        });
        if used_after {
            let n = s[o.range.clone()].to_owned();
            if !outputs.contains(&n) {
                outputs.push(n);
            }
        }
    }
    let mut plan = plan;
    if !statements.is_empty() || outputs.is_empty() {
    } else {
        return refuse(
            plan,
            format!(
                "The expression binds {}, which is used after it: select whole statements",
                outputs.join(", ")
            ),
        );
    }
    // The module must not have the name already.
    let arity = params.len();
    if let Some(m) = module_call(def, s)
        && let Some(f) = facts_of(&tree, s, &req.name)
    {
        let mi = f.module_at(m.start_byte() + 1);
        if f.defs
            .iter()
            .any(|d| d.name == req.name && d.module == mi && d.defines(arity))
        {
            plan.conflict(
                Severity::Error,
                format!("The module already defines {}/{arity}", req.name),
            );
        }
    }
    // Where it goes: after the function's last clause.
    let insert_at = last_clause_end(def, s);
    let def_indent = syntax::indent_of(s, def.start_byte()).to_owned();
    let body_indent = format!("{def_indent}  ");
    // A last statement `out = expr` binding the one output on one line: the function ends
    // with `expr` (a trailing `out = …` would be an unused variable).
    let last_binds_output = statements.last().and_then(|l| {
        let right = field(*l, "right")?;
        (l.kind() == "binary_operator"
            && op(*l, s) == "="
            && outputs.len() == 1
            && field(*l, "left").is_some_and(|x| text(x, s) == outputs[0])
            && !s[l.start_byte()..right.start_byte()].contains('\n'))
        .then(|| l.start_byte()..right.start_byte())
    });
    let selected = match &last_binds_output {
        Some(drop) => format!("{}{}", &s[range.start..drop.start], &s[drop.end..range.end]),
        None => s[range.clone()].to_owned(),
    };
    let base = syntax::indent_of(s, range.start).to_owned();
    let mut body = String::new();
    for (i, line) in selected.split('\n').enumerate() {
        if i > 0 {
            body.push('\n');
        }
        if line.trim().is_empty() {
            continue;
        }
        let l = if i == 0 {
            line
        } else {
            line.strip_prefix(base.as_str())
                .unwrap_or(line.trim_start())
        };
        body.push_str(&body_indent);
        body.push_str(l);
    }
    let result = match outputs.len() {
        0 => None,
        1 => Some(outputs[0].clone()),
        _ => Some(format!("{{{}}}", outputs.join(", "))),
    };
    if let Some(r) = &result
        && last_binds_output.is_none()
    {
        body.push('\n');
        body.push_str(&body_indent);
        body.push_str(r);
    }
    let call = format!("{}({})", req.name, params.join(", "));
    let replacement = match &result {
        Some(r) => format!("{r} = {call}"),
        None => call,
    };
    let head = format!("defp {}({})", req.name, params.join(", "));
    let func = format!("\n\n{def_indent}{head} do\n{body}\n{def_indent}end");
    let mut edits = Edits::default();
    edits.push(range.clone(), replacement.clone(), UsageKind::Code);
    edits.push(insert_at..insert_at, func.clone(), UsageKind::Code);
    // The cursor goes to the new function's name.
    let shift = replacement.len() as isize - range.len() as isize;
    let name_at = (insert_at as isize + shift) as usize + 2 + def_indent.len() + "defp ".len();
    plan.focus = Some(Focus {
        rel: req.rel.clone(),
        range: name_at..name_at + req.name.len(),
    });
    finish(plan, &req.rel, &src, edits, t0)
}

fn facts_of(tree: &Tree, s: &str, name: &str) -> Option<facts::Facts> {
    Some(facts::collect(
        tree,
        s,
        &Want {
            function: Some(name.to_owned()),
            ..Default::default()
        },
    ))
}

/// The end of the last clause of the function `def` belongs to (clauses are grouped).
fn last_clause_end(def: Node, s: &str) -> usize {
    let key = |n: Node| -> Option<(String, usize)> {
        if n.kind() != "call" {
            return None;
        }
        let k = call_name(n, s);
        if !matches!(k, "def" | "defp" | "defmacro" | "defmacrop") {
            return None;
        }
        let first = *args(n).first()?;
        let head = if first.kind() == "binary_operator" && op(first, s) == "when" {
            field(first, "left")?
        } else {
            first
        };
        match head.kind() {
            "call" => Some((
                text(syntax::local_target(head)?, s).to_owned(),
                args(head).len(),
            )),
            "identifier" => Some((text(head, s).to_owned(), 0)),
            _ => None,
        }
    };
    let me = key(def);
    let mut end = def.end_byte();
    let mut n = def;
    while let Some(next) = n.next_named_sibling() {
        if next.kind() == "comment" {
            n = next;
            continue;
        }
        if key(next).is_some() && key(next) == me {
            end = next.end_byte();
            n = next;
            continue;
        }
        // `@doc`/`@spec` of a later clause would sit between: stop.
        break;
    }
    end
}

// ---- inline variable ----------------------------------------------------------------

/// Inline the variable at `offset` (assigned once by `x = expr`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineVariable {
    /// The file.
    pub rel: String,
    /// An occurrence's byte offset.
    pub offset: usize,
}

fn simple(n: Node) -> bool {
    matches!(
        n.kind(),
        "identifier"
            | "integer"
            | "float"
            | "atom"
            | "alias"
            | "boolean"
            | "nil"
            | "string"
            | "charlist"
    ) || (n.kind() == "unary_operator" && n.child(0).is_some_and(|c| c.kind() == "@"))
}

pub(crate) fn inline_variable(req: &InlineVariable, project: &Project) -> Plan {
    let (plan, t0) = start("Inline Variable".into());
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    let vars = Vars::collect(&tree, s);
    let Some(i) = vars.at(req.offset) else {
        return refuse(plan, "There is no variable at the cursor");
    };
    let Some(b) = vars.resolve(i, s) else {
        return refuse(plan, "The variable is not bound in this file");
    };
    let name = s[vars.occ[b].range.clone()].to_owned();
    let mut plan = plan;
    plan.title = format!("Inline Variable {name}");
    let ident = tree
        .root_node()
        .named_descendant_for_byte_range(vars.occ[b].range.start, vars.occ[b].range.end);
    let assign = ident.and_then(|id| id.parent()).filter(|p| {
        p.kind() == "binary_operator"
            && op(*p, s) == "="
            && field(*p, "left").is_some_and(|l| l.byte_range() == vars.occ[b].range)
            && p.parent()
                .is_some_and(|q| matches!(q.kind(), "do_block" | "body"))
    });
    let Some(assign) = assign else {
        return refuse(
            plan,
            format!("Only a variable assigned on its own line (`{name} = expr`) can be inlined"),
        );
    };
    let Some(expr) = field(assign, "right") else {
        return refuse(plan, "The assignment is incomplete");
    };
    let uses: Vec<usize> = (0..vars.occ.len())
        .filter(|&j| !vars.occ[j].binding && vars.resolve(j, s) == Some(b))
        .collect();
    if uses.is_empty() {
        return refuse(plan, format!("{name} is never used"));
    }
    let etext = text(expr, s);
    // The expression's variables must mean the same at every use.
    for (k, y) in vars.occ.iter().enumerate() {
        if y.binding || !(expr.start_byte() <= y.range.start && y.range.end <= expr.end_byte()) {
            continue;
        }
        let yb = vars.resolve(k, s);
        let yname = &s[y.range.clone()];
        for &u in &uses {
            let at = &vars.occ[u];
            if vars.binding_of(yname, at.scope, at.range.start, s) != yb {
                return refuse(
                    plan,
                    format!(
                        "{yname} is bound again before a use of {name}: inlining would change it"
                    ),
                );
            }
        }
    }
    let mut edits = Edits::default();
    let needs_parens = matches!(expr.kind(), "binary_operator")
        || (expr.kind() == "unary_operator" && !matches!(op(expr, s), "@" | "&" | "^"))
        || (expr.kind() == "call"
            && !syntax::has_parens(expr)
            && syntax::call_args(expr).is_some());
    for &u in &uses {
        let o = &vars.occ[u];
        let node = tree
            .root_node()
            .named_descendant_for_byte_range(o.range.start, o.range.end);
        let parent = node.and_then(|n| n.parent());
        if parent.is_some_and(|p| p.kind() == "unary_operator" && op(p, s) == "^")
            && expr.kind() != "identifier"
        {
            return refuse(
                plan,
                format!("{name} is pinned (^{name}): it cannot be inlined"),
            );
        }
        let operand = parent.is_some_and(|p| {
            matches!(
                p.kind(),
                "binary_operator" | "unary_operator" | "dot" | "access_call"
            )
        });
        let t = if needs_parens && operand {
            format!("({etext})")
        } else {
            etext.to_owned()
        };
        edits.push(o.range.clone(), t, UsageKind::Reference);
    }
    if uses.len() > 1 && !simple(expr) {
        plan.conflict(
            Severity::Warning,
            format!(
                "{name} is used {} times: the expression will be evaluated each time",
                uses.len()
            ),
        );
    }
    // Remove the assignment (its whole line when it is alone on it).
    let (ls, le) = (
        syntax::line_start(s, assign.start_byte()),
        syntax::line_end_incl(s, assign.end_byte()),
    );
    let alone =
        s[ls..assign.start_byte()].trim().is_empty() && s[assign.end_byte()..le].trim().is_empty();
    let range = if alone { ls..le } else { assign.byte_range() };
    edits.push(range, "", UsageKind::Definition);
    finish(plan, &req.rel, &src, edits, t0)
}

// ---- extract module attribute -------------------------------------------------------

/// Extract the selected constant into a module attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractAttribute {
    /// The file.
    pub rel: String,
    /// The selection.
    pub range: Range<usize>,
    /// The attribute's name (without `@`).
    pub name: String,
    /// Also replace the other occurrences in the module.
    pub all: bool,
}

/// Attribute names Elixir or its tools reserve.
const RESERVED_ATTRS: &[&str] = &[
    "after_compile",
    "after_verify",
    "before_compile",
    "behaviour",
    "callback",
    "compile",
    "deprecated",
    "derive",
    "dialyzer",
    "doc",
    "enforce_keys",
    "external_resource",
    "file",
    "impl",
    "macrocallback",
    "moduledoc",
    "on_definition",
    "on_load",
    "opaque",
    "optional_callbacks",
    "spec",
    "since",
    "type",
    "typedoc",
    "typep",
    "vsn",
    "nifs",
];

/// Whether `n` is a compile-time constant (literals, aliases, attributes, operators of them).
pub(crate) fn is_constant(n: Node, src: &str) -> bool {
    match n.kind() {
        "integer" | "float" | "atom" | "boolean" | "nil" | "alias" | "char" | "quoted_content"
        | "escape_sequence" | "keyword" | "quoted_keyword" => true,
        "string" | "charlist" | "quoted_atom" | "sigil" => {
            syntax::child_of_kind(n, "interpolation").is_none()
        }
        "list" | "tuple" | "map" | "map_content" | "keywords" | "pair" | "block" | "struct" => {
            syntax::named(n).iter().all(|c| is_constant(*c, src))
        }
        "unary_operator" => match op(n, src) {
            "-" | "+" => field(n, "operand").is_some_and(|o| is_constant(o, src)),
            "@" => field(n, "operand").is_some_and(|o| o.kind() == "identifier"),
            _ => false,
        },
        "binary_operator" => {
            matches!(
                op(n, src),
                "+" | "-" | "*" | "/" | "<>" | "++" | ".." | "=>" | "|" | "//"
            ) && field(n, "left").is_some_and(|l| is_constant(l, src))
                && field(n, "right").is_some_and(|r| is_constant(r, src))
        }
        "sigil_name" | "sigil_modifiers" => true,
        _ => false,
    }
}

pub(crate) fn extract_attribute(req: &ExtractAttribute, project: &Project) -> Plan {
    let (plan, t0) = start(format!("Extract Module Attribute @{}", req.name));
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    if !syntax::is_variable_name(&req.name) {
        return refuse(plan, format!("@{} is not a valid attribute name", req.name));
    }
    if RESERVED_ATTRS.contains(&req.name.as_str()) {
        return refuse(plan, format!("@{} is reserved by Elixir", req.name));
    }
    let r = trim(s, req.range.clone());
    let Some(expr) = exact_node(&tree, r.clone()) else {
        return refuse(plan, "Select one expression (a literal, a list, a map…)");
    };
    if !is_constant(expr, s) {
        return refuse(
            plan,
            "A module attribute is set at compile time: select a literal, without variables or calls",
        );
    }
    let Some(module) = module_call(expr, s) else {
        return refuse(plan, "Select code inside a module");
    };
    let Some(body) = syntax::do_block(module) else {
        return refuse(plan, "The module has no body");
    };
    let mut plan = plan;
    // The statement of the module body holding the selection.
    let mut stmt = expr;
    while let Some(p) = stmt.parent() {
        if p.id() == body.id() {
            break;
        }
        stmt = p;
    }
    // Existing attributes of that name.
    for k in syntax::named(body) {
        if k.kind() == "unary_operator"
            && op(k, s) == "@"
            && field(k, "operand")
                .is_some_and(|o| o.kind() == "call" && call_name(o, s) == req.name)
        {
            plan.conflict_at(
                Severity::Error,
                format!("@{} is already defined in this module", req.name),
                &req.rel,
                s,
                k.start_byte(),
            );
        }
    }
    // Before the statement's docs and specs.
    let mut first = stmt;
    while let Some(prev) = first.prev_named_sibling() {
        let doc = prev.kind() == "comment"
            || (prev.kind() == "unary_operator"
                && op(prev, s) == "@"
                && field(prev, "operand").is_some_and(|o| {
                    matches!(
                        call_name(o, s),
                        "doc" | "spec" | "impl" | "deprecated" | "since" | "dialyzer"
                    )
                }));
        if doc {
            first = prev;
        } else {
            break;
        }
    }
    let at = syntax::line_start(s, first.start_byte());
    let indent = syntax::indent_of(s, first.start_byte()).to_owned();
    let etext = text(expr, s);
    let mut edits = Edits::default();
    edits.push(
        at..at,
        format!(
            "{indent}@{} {}\n\n",
            req.name,
            reindent(etext, s, expr.start_byte(), &indent)
        ),
        UsageKind::Definition,
    );
    let attr = format!("@{}", req.name);
    edits.push(expr.byte_range(), attr.clone(), UsageKind::Reference);
    if req.all {
        let mut stack = vec![body];
        while let Some(n) = stack.pop() {
            if n.start_byte() >= at
                && n.id() != expr.id()
                && n.kind() == expr.kind()
                && text(n, s) == etext
                && module_call(n, s).is_some_and(|m| m.id() == module.id())
                && !in_attribute_definition(n, s)
            {
                edits.push(n.byte_range(), attr.clone(), UsageKind::Reference);
                continue;
            }
            let mut c = n.walk();
            stack.extend(n.named_children(&mut c));
        }
    }
    finish(plan, &req.rel, &src, edits, t0)
}

fn in_attribute_definition(mut n: Node, s: &str) -> bool {
    while let Some(p) = n.parent() {
        if p.kind() == "unary_operator" && op(p, s) == "@" {
            return true;
        }
        if p.kind() == "call" && call_name(p, s) == "quote" {
            return true;
        }
        n = p;
    }
    false
}

/// `text` moved from its column to `indent`: continuation lines keep their relative indent.
fn reindent(t: &str, s: &str, at: usize, indent: &str) -> String {
    if !t.contains('\n') {
        return t.to_owned();
    }
    let base = syntax::indent_of(s, at);
    let mut out = String::new();
    for (i, line) in t.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
            let rest = line.strip_prefix(base).unwrap_or(line.trim_start());
            if !rest.is_empty() {
                out.push_str(indent);
            }
            out.push_str(rest);
        } else {
            out.push_str(line);
        }
    }
    out
}

// ---- introduce alias ----------------------------------------------------------------

/// Add `alias A.B.C` to the module and write `C` for `A.B.C` in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntroduceAlias {
    /// The file.
    pub rel: String,
    /// A byte offset in the module name.
    pub offset: usize,
}

pub(crate) fn introduce_alias(req: &IntroduceAlias, project: &Project) -> Plan {
    let (plan, t0) = start("Introduce Alias".into());
    let (src, tree) = match load(project, &req.rel) {
        Ok(x) => x,
        Err(e) => return refuse(plan, e),
    };
    let s = &*src.text;
    let f = facts::collect(&tree, s, &Want::default());
    let Some(r) = f
        .refs
        .iter()
        .find(|r| r.range.start <= req.offset && req.offset <= r.range.end && !r.heex)
    else {
        return refuse(plan, "There is no module name at the cursor");
    };
    let full = r.full.clone();
    let mut plan = plan;
    plan.title = format!("Introduce Alias {full}");
    if !full.contains('.') {
        return refuse(plan, format!("{full} is already a single name"));
    }
    if !matches!(r.role, Role::Plain) {
        return refuse(
            plan,
            "The module name at the cursor is a definition or a directive",
        );
    }
    let Some(m) = r.module else {
        return refuse(plan, "Place the cursor inside a module");
    };
    let short = syntax::last_segment(&full).to_owned();
    // The module's own body.
    let mstart = f.modules[m as usize].span.start;
    let Some(module) = tree
        .root_node()
        .named_descendant_for_byte_range(mstart, mstart + 1)
        .and_then(|n| module_call(n, s))
    else {
        return refuse(plan, "The module could not be found");
    };
    let Some(body) = syntax::do_block(module) else {
        return refuse(plan, "The module has no body");
    };
    let in_scope = |x: Option<u32>| {
        let mut x = x;
        while let Some(i) = x {
            if i == m {
                return true;
            }
            x = f.modules[i as usize].parent;
        }
        false
    };
    let mut exists = false;
    for a in f
        .aliases
        .iter()
        .filter(|a| a.module == Some(m) && !a.implicit || (a.implicit && a.module == Some(m)))
    {
        if a.short == short {
            if a.full == full {
                exists = true;
            } else {
                return refuse(
                    plan,
                    format!("{short} already names {} in this module", a.full),
                );
            }
        }
    }
    // Where the alias goes.
    let stmts = syntax::named(body);
    let is_dir = |n: &Node, names: &[&str]| -> bool {
        (n.kind() == "call" && names.contains(&call_name(*n, s)))
            || (n.kind() == "unary_operator"
                && op(*n, s) == "@"
                && field(*n, "operand")
                    .is_some_and(|o| o.kind() == "call" && names.contains(&call_name(o, s))))
    };
    let aliases: Vec<&Node> = stmts.iter().filter(|n| is_dir(n, &["alias"])).collect();
    let indent = stmts
        .first()
        .map(|n| syntax::indent_of(s, n.start_byte()).to_owned())
        .unwrap_or_else(|| format!("{}  ", syntax::indent_of(s, module.start_byte())));
    let line = format!("alias {full}");
    let (at, insert) = if exists {
        (0, String::new())
    } else if !aliases.is_empty() {
        // Alphabetical among the first block of aliases, when it is sorted.
        let texts: Vec<&str> = aliases.iter().map(|n| text(**n, s)).collect();
        let sorted = texts.windows(2).all(|w| w[0] <= w[1]);
        let before = sorted
            .then(|| aliases.iter().find(|n| text(***n, s) > line.as_str()))
            .flatten();
        match before {
            Some(n) => {
                let ls = syntax::line_start(s, n.start_byte());
                (ls, format!("{indent}{line}\n"))
            }
            None => {
                let last = aliases[aliases.len() - 1];
                (last.end_byte(), format!("\n{indent}{line}"))
            }
        }
    } else if let Some(after) = stmts
        .iter()
        .take_while(|n| {
            n.kind() == "comment"
                || is_dir(n, &["use", "import", "require", "moduledoc", "behaviour"])
        })
        .last()
    {
        (after.end_byte(), format!("\n\n{indent}{line}"))
    } else {
        let do_end = body.child(0).map_or(body.start_byte(), |d| d.end_byte());
        (do_end, format!("\n{indent}{line}\n"))
    };
    let mut edits = Edits::default();
    if !insert.is_empty() {
        edits.push(at..at, insert, UsageKind::Directive);
    }
    let mut n = 0;
    for x in &f.refs {
        if !matches!(x.role, Role::Plain) || !in_scope(x.module) || x.range.start < at {
            continue;
        }
        let rest = if x.full == full {
            Some("")
        } else {
            x.full
                .strip_prefix(full.as_str())
                .filter(|r| r.starts_with('.'))
        };
        if let Some(rest) = rest {
            edits.push(
                x.range.clone(),
                format!("{short}{rest}"),
                UsageKind::Reference,
            );
            n += 1;
        }
    }
    if n == 0 {
        return refuse(plan, "Nothing to shorten after the alias's place");
    }
    finish(plan, &req.rel, &src, edits, t0)
}

/// The variable at `offset`, if it is one (for Rename's routing and the menus).
pub(crate) fn variable_at(tree: &Tree, s: &str, offset: usize) -> Option<Range<usize>> {
    let t = syntax::token_at(tree, offset)?;
    scope::is_variable(t, s).then(|| t.byte_range())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Tree as T;

    fn run(src: &str, f: impl Fn(&Project, usize) -> Plan, at: &str) -> (Plan, String) {
        let t = T::new(&[("lib/a.ex", src)]);
        let p = t.project();
        let off = src.find(at).unwrap_or_else(|| panic!("{at}"));
        let plan = f(&p, off);
        let after = plan
            .files
            .first()
            .map(|f| f.after.to_string())
            .unwrap_or_default();
        (plan, after)
    }

    #[test]
    fn pipe_and_call_round_trip() {
        let src = "defmodule A do\n  def f(x) do\n    x |> Enum.map(&(&1 * 2)) |> Enum.sum()\n  end\nend\n";
        let (p, call) = run(
            src,
            |p, o| {
                pipe_to_call(
                    &PipeToCall {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "|> Enum.sum",
        );
        assert!(!p.is_blocked(), "{:?}", p.conflicts);
        assert_eq!(
            call,
            "defmodule A do\n  def f(x) do\n    Enum.sum(Enum.map(x, &(&1 * 2)))\n  end\nend\n"
        );
        let (p, back) = run(
            &call,
            |p, o| {
                call_to_pipe(
                    &CallToPipe {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "Enum.map",
        );
        assert!(!p.is_blocked(), "{:?}", p.conflicts);
        assert_eq!(back, src);
    }

    #[test]
    fn long_pipes_break_like_the_formatter() {
        let src = "defmodule A do\n  def f(conn) do\n    result = Plug.Conn.put_resp_header(Plug.Conn.put_status(conn, :unprocessable_entity), \"x-request-id\", \"abc\")\n    result\n  end\nend\n";
        let (_, piped) = run(
            src,
            |p, o| {
                call_to_pipe(
                    &CallToPipe {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "put_status",
        );
        assert_eq!(
            piped,
            "defmodule A do\n  def f(conn) do\n    result =\n      conn\n      |> Plug.Conn.put_status(:unprocessable_entity)\n      |> Plug.Conn.put_resp_header(\"x-request-id\", \"abc\")\n    result\n  end\nend\n"
        );
        let (_, nested) = run(
            &piped,
            |p, o| {
                pipe_to_call(
                    &PipeToCall {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "|> Plug.Conn.put_status",
        );
        assert_eq!(
            nested,
            "defmodule A do\n  def f(conn) do\n    result =\n      Plug.Conn.put_resp_header(\n        Plug.Conn.put_status(conn, :unprocessable_entity),\n        \"x-request-id\",\n        \"abc\"\n      )\n    result\n  end\nend\n"
        );
    }

    #[test]
    fn extract_function_with_parameters_and_a_result() {
        let src = "defmodule A do\n  def f(a, b) do\n    c = a + b\n    d = c * 2\n    {c, d}\n  end\n\n  def g, do: 1\nend\n";
        let t = T::new(&[("lib/a.ex", src)]);
        let p = t.project();
        let s = src.find("c = a").unwrap();
        let e = src.find("d = c * 2").unwrap() + "d = c * 2".len();
        let plan = extract_function(
            &ExtractFunction {
                rel: "lib/a.ex".into(),
                range: s..e,
                name: "sum_and_double".into(),
            },
            &p,
        );
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        let after = &*plan.files[0].after;
        assert_eq!(
            after,
            "defmodule A do\n  def f(a, b) do\n    {c, d} = sum_and_double(a, b)\n    {c, d}\n  end\n\n  defp sum_and_double(a, b) do\n    c = a + b\n    d = c * 2\n    {c, d}\n  end\n\n  def g, do: 1\nend\n"
        );
        let focus = plan.focus.unwrap();
        assert_eq!(&after[focus.range], "sum_and_double");
    }

    /// JB-14 (ADR 1112): Extract Function in a CRLF file writes CRLF lines only, and the
    /// cursor still lands on the new function's name.
    #[test]
    fn extract_function_in_a_crlf_file_keeps_crlf() {
        let lf = "defmodule A do\n  def f(a, b) do\n    c = a + b\n    d = c * 2\n    {c, d}\n  end\n\n  def g, do: 1\nend\n";
        let src = lf.replace('\n', "\r\n");
        let t = T::new(&[("lib/a.ex", src.as_str())]);
        let p = t.project();
        let s = src.find("c = a").unwrap();
        let e = src.find("d = c * 2").unwrap() + "d = c * 2".len();
        let plan = extract_function(
            &ExtractFunction {
                rel: "lib/a.ex".into(),
                range: s..e,
                name: "sum_and_double".into(),
            },
            &p,
        );
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        let after = &*plan.files[0].after;
        assert_eq!(
            after,
            "defmodule A do\n  def f(a, b) do\n    {c, d} = sum_and_double(a, b)\n    {c, d}\n  end\n\n  defp sum_and_double(a, b) do\n    c = a + b\n    d = c * 2\n    {c, d}\n  end\n\n  def g, do: 1\nend\n"
                .replace('\n', "\r\n")
        );
        let focus = plan.focus.unwrap();
        assert_eq!(&after[focus.range], "sum_and_double");
    }

    #[test]
    fn inline_variable_and_its_guards() {
        let src =
            "defmodule A do\n  def f(a) do\n    total = a + 1\n    total * 2 + total\n  end\nend\n";
        let (p, after) = run(
            src,
            |p, o| {
                inline_variable(
                    &InlineVariable {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "total =",
        );
        assert_eq!(
            after,
            "defmodule A do\n  def f(a) do\n    (a + 1) * 2 + (a + 1)\n  end\nend\n"
        );
        assert!(p.conflicts.iter().any(|c| c.severity == Severity::Warning));
        let src2 = "defmodule A do\n  def f(a) do\n    t = a\n    a = 2\n    t + a\n  end\nend\n";
        let (p2, _) = run(
            src2,
            |p, o| {
                inline_variable(
                    &InlineVariable {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "t =",
        );
        assert!(p2.is_blocked());
    }

    #[test]
    fn extract_attribute_and_introduce_alias() {
        let src = "defmodule A do\n  @doc \"x\"\n  def f(x), do: x * 3600\n  def g(x), do: x + 3600\nend\n";
        let t = T::new(&[("lib/a.ex", src)]);
        let s = src.find("3600").unwrap();
        let plan = extract_attribute(
            &ExtractAttribute {
                rel: "lib/a.ex".into(),
                range: s..s + 4,
                name: "hour".into(),
                all: true,
            },
            &t.project(),
        );
        assert!(!plan.is_blocked(), "{:?}", plan.conflicts);
        assert_eq!(
            &*plan.files[0].after,
            "defmodule A do\n  @hour 3600\n\n  @doc \"x\"\n  def f(x), do: x * @hour\n  def g(x), do: x + @hour\nend\n"
        );
        let src = "defmodule A do\n  use B\n\n  def f, do: {Foo.Bar.Baz.go(), %Foo.Bar.Baz{}, Foo.Bar.Baz.Inner}\nend\n";
        let (p, after) = run(
            src,
            |p, o| {
                introduce_alias(
                    &IntroduceAlias {
                        rel: "lib/a.ex".into(),
                        offset: o,
                    },
                    p,
                )
            },
            "Foo.Bar.Baz.go",
        );
        assert!(!p.is_blocked(), "{:?}", p.conflicts);
        assert_eq!(
            after,
            "defmodule A do\n  use B\n\n  alias Foo.Bar.Baz\n\n  def f, do: {Baz.go(), %Baz{}, Baz.Inner}\nend\n"
        );
    }

    #[test]
    fn rename_a_variable() {
        let src = "defmodule A do\n  def f(x) do\n    y = x + 1\n    Enum.map([y], fn x -> x end) ++ [x]\n  end\nend\n";
        let (p, after) = run(
            src,
            |p, o| {
                rename_variable(
                    &VariableRename {
                        rel: "lib/a.ex".into(),
                        offset: o,
                        to: "n".into(),
                    },
                    p,
                )
            },
            "x) do",
        );
        assert!(!p.is_blocked(), "{:?}", p.conflicts);
        assert_eq!(
            after,
            "defmodule A do\n  def f(n) do\n    y = n + 1\n    Enum.map([y], fn x -> x end) ++ [n]\n  end\nend\n"
        );
        let (p2, _) = run(
            src,
            |p, o| {
                rename_variable(
                    &VariableRename {
                        rel: "lib/a.ex".into(),
                        offset: o,
                        to: "y".into(),
                    },
                    p,
                )
            },
            "x) do",
        );
        assert!(p2.is_blocked());
    }
}
