//! `FunctionClauseError` (ADR 0857): which argument failed which clause.
//!
//! Two sources of evidence, both **certain** when complete:
//!
//! - **Elixir's own blame.** ExUnit and IEx print "Attempted function clauses" with the
//!   parts that did not match between `-` signs (`def add(-nil-, _item)`);
//!   [`parse_blame`] reads them.
//! - **The helper's matcher** (`iridis_helper_clause`, method CLAUSE_MATCH): for a crash
//!   in the running app, whose log has only the first frame's arguments, the helper
//!   re-runs each clause head's pattern and guard against them — a pure evaluation of the
//!   compiled patterns with guard-safe BIFs only, bounded in size and time. An argument it
//!   cannot rebuild from its printed form (`#PID<…>`, a struct with its own `Inspect`, a cut
//!   `...`) makes that comparison *unknown*, and the report likely.
//!
//! The report maps each clause to its head in the source ([`heads`]), so the UI highlights
//! the failing argument or guard in the code itself. The fix offers a stub clause for this
//! shape ([`stub`]), after the last clause, and the caller ([`crate::runtime`]).

use std::ops::Range;

use crate::scan::{scan, split_args};
use crate::{Edit, Label, edit, line_range};

/// The part of a clause head that did not match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// The 0-based argument.
    Arg(usize),
    /// The `when` guard.
    Guard,
}

/// One clause's result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clause {
    /// The head as written (`def add(nil, _item)`), from the source when found.
    pub head: String,
    /// 1-based line in the source, when found.
    pub line: Option<u32>,
    /// What failed (empty: matched, or not known).
    pub failed: Vec<Part>,
    /// Byte ranges of `head` to highlight (the failed arguments or guard).
    pub marks: Vec<Range<usize>>,
    /// The comparison was incomplete (an argument could not be rebuilt).
    pub unknown: bool,
}

/// Where the comparison came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// Elixir's blame in the message.
    Blame,
    /// Elixir's blame with no part marked: coloured output (a terminal, ExUnit in a TTY)
    /// shows the failing parts in red, and the text lost them. The heads are shown; which
    /// part failed is not known (the helper can still be asked).
    BlameUnmarked,
    /// The helper's pure matcher.
    Helper,
}

/// Every clause against the arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseReport {
    /// `Shop.Cart.add/2`.
    pub function: String,
    /// The arguments, as printed.
    pub args: Vec<String>,
    /// The clauses in definition order.
    pub clauses: Vec<Clause>,
    /// Where it came from.
    pub evidence: Evidence,
    /// Clauses shown of how many (blame shows at most 10).
    pub shown: Option<(u32, u32)>,
}

impl ClauseReport {
    /// The report as it may be shown (ADR 1000): every argument masked by the rule the
    /// debugger and O-01 use ([`ide_output::mask`]): the values of secret-named fields
    /// (`password: "…"`, `"api_key" => …`) and URL passwords; and an argument whose
    /// parameter any clause names with a secret word (`def login(user, password)`, `secret
    /// = %{}`) masked whole, like the debugger masks a variable by its name. The heads are
    /// the source's text and stay as they are (their marks are ranges into them).
    pub fn masked(&self) -> ClauseReport {
        let mut r = self.clone();
        for (i, a) in r.args.iter_mut().enumerate() {
            if self.clauses.iter().any(|c| param_is_secret(&c.head, i)) {
                *a = ide_output::mask::MASK.to_owned();
            } else if let std::borrow::Cow::Owned(m) = ide_output::mask::mask_text(a) {
                *a = m;
            }
        }
        r
    }

    /// Certain when every clause's comparison was complete.
    pub fn label(&self) -> Label {
        let who = match self.evidence {
            Evidence::Blame => "Elixir compared the arguments with each clause",
            Evidence::BlameUnmarked => {
                return Label::likely(
                    "Elixir's marks of the failing parts were colours, lost in this text",
                );
            }
            Evidence::Helper => "the helper re-ran each clause's pattern and guard",
        };
        if self.clauses.iter().any(|c| c.unknown) {
            Label::likely(format!(
                "{who}, but some arguments could not be rebuilt from their printed form"
            ))
        } else {
            Label::certain(who)
        }
    }
}

/// Whether argument `i` of the clause head `head` (`def login(user, password)`) binds a
/// variable with a secret name: the argument itself, or either side of a top-level `=`
/// (`%{} = secret`, `token = %Tok{}`), leading underscores ignored.
fn param_is_secret(head: &str, i: usize) -> bool {
    let Some(open) = head.find('(') else {
        return false;
    };
    let Some((args, _)) = split_args(head, open) else {
        return false;
    };
    let Some(arg) = args.get(i).map(|r| &head[r.clone()]) else {
        return false;
    };
    let names = match top_level_match(arg) {
        Some((l, r)) => vec![l, r],
        None => vec![arg],
    };
    names.into_iter().any(|n| {
        let n = n.trim().trim_start_matches('_');
        !n.is_empty()
            && n.starts_with(|c: char| c.is_ascii_lowercase())
            && n.chars().all(|c| c.is_alphanumeric() || c == '_')
            && ide_output::mask::is_secret_name(n)
    })
}

/// The two sides of a top-level ` = ` in a pattern (not `==`, `=>`, `<=`, `>=`, `!=`).
fn top_level_match(arg: &str) -> Option<(&str, &str)> {
    let b = arg.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if in_str {
            match c {
                b'\\' => i += 1,
                b'"' => in_str = false,
                _ => {}
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth -= 1,
                b'=' if depth == 0
                    && b.get(i + 1)
                        .is_none_or(|n| !matches!(n, b'=' | b'>' | b'~'))
                    && (i == 0 || !matches!(b[i - 1], b'=' | b'<' | b'>' | b'!')) =>
                {
                    return Some((&arg[..i], &arg[i + 1..]));
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// What Elixir's blame says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blame {
    /// `Demo.add/2`.
    pub function: String,
    /// The arguments.
    pub args: Vec<String>,
    /// The attempted heads, markers removed, with the marked ranges.
    pub clauses: Vec<(String, Vec<Range<usize>>)>,
    /// (shown, total).
    pub shown: Option<(u32, u32)>,
}

/// Reads "The following arguments were given to …" and "Attempted function clauses".
pub fn parse_blame(message: &str) -> Option<Blame> {
    let function = crate::compiler::after(message, "no function clause matching in ").map(|r| {
        r.split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches(':')
            .to_owned()
    })?;
    let lines: Vec<&str> = message.lines().map(str::trim).collect();
    let mut args = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        if l.starts_with("# ") && l[2..].chars().all(|c| c.is_ascii_digit()) {
            let mut v = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].is_empty() {
                v.push(lines[i]);
                i += 1;
            }
            args.push(v.join(" "));
            continue;
        }
        i += 1;
    }
    let mut clauses: Vec<(String, Vec<Range<usize>>)> = Vec::new();
    let mut shown = None;
    if let Some(at) = lines
        .iter()
        .position(|l| l.starts_with("Attempted function clauses"))
    {
        shown = crate::compiler::between(lines[at], "(showing ", ")").and_then(|s| {
            let (a, b) = s.split_once(" out of ")?;
            Some((a.parse().ok()?, b.parse().ok()?))
        });
        let mut j = at + 1;
        while j < lines.len() && lines[j].is_empty() {
            j += 1;
        }
        let mut raw: Vec<String> = Vec::new();
        while j < lines.len() && !lines[j].is_empty() {
            let l = lines[j];
            if l.starts_with("def") || raw.is_empty() {
                raw.push(l.to_owned());
            } else if let Some(last) = raw.last_mut() {
                last.push(' ');
                last.push_str(l);
            }
            j += 1;
        }
        clauses = raw.iter().map(|h| unmark(h)).collect();
    }
    (!args.is_empty() || !clauses.is_empty()).then_some(Blame {
        function,
        args,
        clauses,
        shown,
    })
}

/// Removes blame's `-…-` markers: the head and the ranges they marked.
fn unmark(h: &str) -> (String, Vec<Range<usize>>) {
    let b = h.as_bytes();
    let mut out = String::with_capacity(h.len());
    let mut marks = Vec::new();
    let mut open: Option<usize> = None;
    let mut i = 0;
    let opens =
        |p: Option<u8>| p.is_none_or(|c| matches!(c, b'(' | b' ' | b',' | b'[' | b'{' | b'|'));
    let closes =
        |n: Option<u8>| n.is_none_or(|c| matches!(c, b')' | b',' | b' ' | b']' | b'}' | b'|'));
    while i < b.len() {
        let c = b[i];
        if c == b'-' {
            let prev = out.as_bytes().last().copied();
            let next = b.get(i + 1).copied();
            if open.is_none() && opens(prev) && next.is_some_and(|n| n != b' ' && n != b'>') {
                open = Some(out.len());
                i += 1;
                continue;
            }
            if let Some(o) = open
                && closes(next)
                && out.len() > o
            {
                marks.push(o..out.len());
                open = None;
                i += 1;
                continue;
            }
        }
        // Copy one character.
        let len = h[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&h[i..i + len]);
        i += len;
    }
    (out, marks)
}

/// The function and arguments of a `FunctionClauseError`'s first frame as Logger prints
/// it: `Shop.Cart.add(%{items: []}, :apple)` → (`Shop.Cart.add`, the two arguments).
pub fn args_from_frame(function: &str) -> Option<(String, Vec<String>)> {
    let open = function.find('(')?;
    let name = &function[..open];
    if name.is_empty() || name.contains(' ') {
        return None;
    }
    let (args, close) = split_args(function, open)?;
    (close + 1 == function.trim_end().len()).then(|| {
        (
            name.to_owned(),
            args.into_iter().map(|r| function[r].to_owned()).collect(),
        )
    })
}

/// A clause head in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// 1-based line.
    pub line: u32,
    /// Byte range of the head (`def name(…) when …`, up to `do`/`, do:`).
    pub range: Range<usize>,
    /// Each argument's byte range.
    pub args: Vec<Range<usize>>,
    /// The guard's byte range (after `when `).
    pub guard: Option<Range<usize>>,
    /// 1-based line of the clause's last line.
    pub last_line: u32,
    /// Indentation of the `def`.
    pub indent: u32,
}

/// The heads of `name/arity` (`def` and `defp`) in `text`, in order.
pub fn heads(text: &str, name: &str, arity: usize) -> Vec<Head> {
    let s = scan(text);
    let mut out = Vec::new();
    for (i, l) in s.lines.iter().enumerate() {
        if l.no_code {
            continue;
        }
        let body = &text[l.start..l.end];
        let t = body.trim_start();
        let Some(rest) = t.strip_prefix("def ").or_else(|| t.strip_prefix("defp ")) else {
            continue;
        };
        let rest = rest.trim_start();
        let Some(after) = rest.strip_prefix(name) else {
            continue;
        };
        let name_end = l.start + (body.len() - after.len());
        let (args, close) = if after.starts_with('(') {
            match split_args(text, name_end) {
                Some(x) => x,
                None => continue,
            }
        } else if after.starts_with([' ', ',']) || after.is_empty() {
            (Vec::new(), name_end.saturating_sub(1))
        } else {
            continue;
        };
        if args.len() != arity || args.iter().any(|r| text[r.clone()].contains("\\\\")) {
            continue;
        }
        let mut close_line = s.line_of(close.max(l.start));
        let cl = s.lines[close_line as usize];
        // What follows the arguments: on their closing line, or (`mix format`'s long heads)
        // a `when` on the next code line.
        let (mut from, mut to) = (close + 1, cl.end);
        if text[from..to].trim().is_empty()
            && let Some((j, nl)) = s
                .lines
                .iter()
                .enumerate()
                .skip(close_line as usize + 1)
                .find(|(_, x)| !x.no_code)
            && text[nl.start..nl.end].trim_start().starts_with("when ")
        {
            let w = text[nl.start..nl.end].find("when ").unwrap_or(0);
            (from, to) = (nl.start + w - 1, nl.end);
            close_line = j as u32;
        }
        let tail = &text[from..to];
        let guard = tail
            .find(" when ")
            .or_else(|| tail.starts_with("when ").then_some(0))
            .map(|w| {
                let g = from + w + if tail[w..].starts_with(' ') { 6 } else { 5 };
                let end = tail
                    .rfind(", do:")
                    .or_else(|| tail.rfind(" do"))
                    .map_or(to, |d| from + d);
                g..end.max(g)
            });
        let head_end = tail
            .find(", do:")
            .or_else(|| tail.rfind(" do"))
            .map_or(to, |d| from + d);
        // The clause's extent: its do-block's `end`, or (`do:`) the lines indented deeper.
        let last_line = if tail.contains("do:") {
            let mut last = close_line;
            for (j, x) in s.lines.iter().enumerate().skip(close_line as usize + 1) {
                if x.no_code {
                    continue;
                }
                if x.indent > l.indent {
                    last = j as u32;
                } else {
                    break;
                }
            }
            last
        } else {
            s.blocks
                .iter()
                .filter(|b| b.open.line >= close_line && b.open.line <= close_line + 1)
                .filter(|b| b.open.at > close)
                .min_by_key(|b| b.open.at)
                .map_or(close_line, |b| b.end_line)
        };
        out.push(Head {
            line: i as u32 + 1,
            range: l.start + l.indent as usize..head_end,
            args,
            guard,
            last_line: last_line + 1,
            indent: l.indent,
        });
    }
    out
}

/// The report from Elixir's blame, with heads from `text` when the clauses match them.
pub fn from_blame(b: &Blame, text: Option<&str>) -> ClauseReport {
    let (name, arity) = name_arity(&b.function);
    let src = text.map(|t| (t, heads(t, name, arity)));
    // Every clause failed somewhere: no mark at all means the marks were lost.
    let unmarked = b.clauses.iter().all(|(_, marks)| marks.is_empty());
    let clauses = b
        .clauses
        .iter()
        .enumerate()
        .map(|(i, (head, marks))| {
            let failed = parts_of(head, marks);
            match src.as_ref().and_then(|(t, hs)| hs.get(i).map(|h| (t, h))) {
                Some((t, h)) => {
                    let base = h.range.start;
                    let marks = source_marks(h, &failed)
                        .into_iter()
                        .map(|r| r.start - base..r.end - base)
                        .collect();
                    Clause {
                        head: t[h.range.clone()].to_owned(),
                        line: Some(h.line),
                        failed,
                        marks,
                        unknown: unmarked,
                    }
                }
                None => Clause {
                    head: head.clone(),
                    line: None,
                    failed,
                    marks: marks.clone(),
                    unknown: unmarked,
                },
            }
        })
        .collect();
    ClauseReport {
        function: b.function.clone(),
        args: b.args.clone(),
        clauses,
        evidence: if unmarked {
            Evidence::BlameUnmarked
        } else {
            Evidence::Blame
        },
        shown: b.shown,
    }
}

/// One clause as the helper's CLAUSE_MATCH answered: per argument `Some(true)` (matched),
/// `Some(false)` (did not), `None` (unknown); the guard likewise (`None` also when there is
/// no guard, with `has_guard` false).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matched {
    /// 1-based line of the clause in the compiled module.
    pub line: u32,
    /// Per argument.
    pub args: Vec<Option<bool>>,
    /// The guard.
    pub guard: Option<bool>,
    /// The clause has a guard.
    pub has_guard: bool,
}

/// The report from the helper's answer, with heads from `text`.
pub fn from_helper(
    function: &str,
    args: &[String],
    m: &[Matched],
    text: Option<&str>,
) -> ClauseReport {
    let (name, arity) = name_arity(function);
    let hs = text.map(|t| heads(t, name, arity)).unwrap_or_default();
    let clauses = m
        .iter()
        .enumerate()
        .map(|(i, c)| {
            // The first argument that failed (later ones were not reached), else the guard.
            let mut failed = Vec::new();
            let mut unknown = false;
            for (k, a) in c.args.iter().enumerate() {
                match a {
                    Some(false) => {
                        failed.push(Part::Arg(k));
                        break;
                    }
                    None => {
                        unknown = true;
                        break;
                    }
                    Some(true) => {}
                }
            }
            if failed.is_empty() && !unknown && c.has_guard {
                match c.guard {
                    Some(false) => failed.push(Part::Guard),
                    None => unknown = true,
                    Some(true) => {}
                }
            }
            let h = hs.iter().find(|h| h.line == c.line).or_else(|| hs.get(i));
            match (h, text) {
                (Some(h), Some(t)) => {
                    let base = h.range.start;
                    Clause {
                        head: t[h.range.clone()].to_owned(),
                        line: Some(h.line),
                        marks: source_marks(h, &failed)
                            .into_iter()
                            .map(|r| r.start - base..r.end - base)
                            .collect(),
                        failed,
                        unknown,
                    }
                }
                _ => Clause {
                    head: format!("{name}/{arity} at line {}", c.line),
                    line: Some(c.line),
                    failed,
                    marks: Vec::new(),
                    unknown,
                },
            }
        })
        .collect();
    ClauseReport {
        function: function.to_owned(),
        args: args.to_vec(),
        clauses,
        evidence: Evidence::Helper,
        shown: None,
    }
}

fn source_marks(h: &Head, failed: &[Part]) -> Vec<Range<usize>> {
    failed
        .iter()
        .filter_map(|p| match p {
            Part::Arg(i) => h.args.get(*i).cloned(),
            Part::Guard => h.guard.clone(),
        })
        .collect()
}

/// Which arguments or guard the marks in `head` fall in.
fn parts_of(head: &str, marks: &[Range<usize>]) -> Vec<Part> {
    let Some(open) = head.find('(') else {
        return Vec::new();
    };
    let (args, close) = split_args(head, open).unwrap_or((Vec::new(), head.len()));
    let mut out = Vec::new();
    for m in marks {
        let p = if m.start > close {
            Part::Guard
        } else {
            match args
                .iter()
                .position(|a| a.start <= m.start && m.start < a.end.max(a.start + 1))
            {
                Some(i) => Part::Arg(i),
                None => continue,
            }
        };
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// `Shop.Cart.add/2` → (`add`, 2).
pub fn name_arity(function: &str) -> (&str, usize) {
    let (call, arity) = function.rsplit_once('/').unwrap_or((function, "0"));
    let name = call.rsplit_once('.').map_or(call, |(_, f)| f);
    (name, arity.parse().unwrap_or(0))
}

/// `Shop.Cart.add/2` → `Shop.Cart`.
pub fn module_of(function: &str) -> Option<&str> {
    let (call, _) = function.rsplit_once('/').unwrap_or((function, ""));
    call.rsplit_once('.').map(|(m, _)| m)
}

/// A pattern of this argument's shape: literal atoms, `nil` and booleans, a tuple's tag,
/// a struct's name, an empty list; anything else a variable.
fn shape(arg: &str, var: &str) -> String {
    let a = arg.trim();
    let is_atom = a.starts_with(':')
        && a[1..]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '?' || c == '!');
    if is_atom || matches!(a, "nil" | "true" | "false" | "[]" | "%{}") {
        return a.to_owned();
    }
    if let Some(inner) = a.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let open_pos = 0;
        let wrapped = format!("({inner})");
        if let Some((parts, _)) = split_args(&wrapped, open_pos) {
            let items: Vec<&str> = parts.iter().map(|r| &wrapped[r.clone()]).collect();
            if let Some(first) = items.first()
                && first.starts_with(':')
                && !first.contains(' ')
            {
                let mut v = vec![first.to_string()];
                v.extend(std::iter::repeat_n("_".to_owned(), items.len() - 1));
                return format!("{{{}}}", v.join(", "));
            }
        }
    }
    if let Some(rest) = a.strip_prefix('%')
        && let Some(brace) = rest.find('{')
        && brace > 0
        && rest[..brace]
            .chars()
            .all(|c| c.is_alphanumeric() || c == '.' || c == '_')
    {
        return format!("%{}{{}} = {var}", &rest[..brace]);
    }
    if a.starts_with("%{") {
        return format!("%{{}} = {var}");
    }
    if a.starts_with('[') {
        return format!("[_ | _] = {var}");
    }
    var.to_owned()
}

/// The fix "Add a clause for this shape": a stub clause of `name/arity` after its last
/// clause in `text`, with patterns of the arguments' shapes and a body that raises, so it
/// compiles and says what is left to do.
pub fn stub(file: &str, text: &str, function: &str, args: &[String]) -> Option<(Edit, u32)> {
    let (name, arity) = name_arity(function);
    if args.len() != arity {
        return None;
    }
    let hs = heads(text, name, arity);
    let last = hs.last()?;
    let kw = if text[last.range.clone()].starts_with("defp") {
        "defp"
    } else {
        "def"
    };
    let pats: Vec<String> = args
        .iter()
        .enumerate()
        .map(|(i, a)| {
            // Reuse a plain variable name from an existing clause at this position.
            let var = hs
                .iter()
                .filter_map(|h| h.args.get(i).map(|r| text[r.clone()].trim()))
                .map(|v| v.rsplit_once(" = ").map_or(v, |(_, var)| var.trim()))
                .find(|v| {
                    v.chars().all(|c| c.is_alphanumeric() || c == '_')
                        && v.starts_with(|c: char| c.is_lowercase() || c == '_')
                        && !matches!(*v, "nil" | "true" | "false" | "_")
                })
                .map(|v| format!("_{}", v.trim_start_matches('_')))
                .unwrap_or_else(|| format!("_arg{}", i + 1));
            shape(a, &var)
        })
        .collect();
    let indent = " ".repeat(last.indent as usize);
    let at = line_range(text, last.last_line)?.end;
    let new = format!(
        "\n\n{indent}{kw} {name}({}) do\n{indent}  raise ArgumentError, \"{name}/{arity} has no clause for these arguments yet\"\n{indent}end",
        pats.join(", ")
    );
    Some((edit(file, text, at..at, new), last.last_line + 2))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MSG: &str = "no function clause matching in Demo.add/2\n\nThe following arguments were given to Demo.add/2:\n\n    # 1\n    %{items: []}\n\n    # 2\n    :apple\n\nAttempted function clauses (showing 2 out of 2):\n\n    def add(%{items: items} = cart, item) when -is_map(item)-\n    def add(-nil-, _item)\n";
    const SRC: &str = "defmodule Demo do\n  def add(%{items: items} = cart, item) when is_map(item) do\n    %{cart | items: [item | items]}\n  end\n  def add(nil, _item), do: :none\nend\n";

    #[test]
    fn blame_is_read_and_mapped_onto_the_source() {
        let b = parse_blame(MSG).unwrap();
        assert_eq!(b.function, "Demo.add/2");
        assert_eq!(b.args, vec!["%{items: []}", ":apple"]);
        assert_eq!(b.clauses[1].0, "def add(nil, _item)");
        assert_eq!(b.shown, Some((2, 2)));
        let r = from_blame(&b, Some(SRC));
        assert_eq!(r.clauses[0].failed, vec![Part::Guard]);
        assert_eq!(r.clauses[1].failed, vec![Part::Arg(0)]);
        assert_eq!(r.clauses[0].line, Some(2));
        let c = &r.clauses[1];
        assert_eq!(&c.head[c.marks[0].clone()], "nil");
        let c = &r.clauses[0];
        assert_eq!(&c.head[c.marks[0].clone()], "is_map(item)");
        assert_eq!(r.label().confidence, crate::Confidence::Certain);
    }

    #[test]
    fn a_guard_on_the_next_line_belongs_to_the_head() {
        let src = "defmodule M do\n  def subtract(%M{cents: cents} = money, amount)\n      when is_integer(amount) and amount <= cents do\n    money\n  end\n\n  def subtract(%M{}, amount) when is_integer(amount), do: :error\nend\n";
        let hs = heads(src, "subtract", 2);
        assert_eq!(hs.len(), 2);
        let g = hs[0].guard.clone().unwrap();
        assert_eq!(&src[g], "is_integer(amount) and amount <= cents");
        assert!(src[hs[0].range.clone()].ends_with("amount <= cents"));
        assert_eq!(hs[0].last_line, 5);
        let g = hs[1].guard.clone().unwrap();
        assert_eq!(&src[g], "is_integer(amount)");
    }

    #[test]
    fn blame_without_marks_says_nothing_matched() {
        // A terminal's text of coloured blame: the red parts lost their colour.
        let msg = MSG
            .replace("-is_map(item)-", "is_map(item)")
            .replace("-nil-", "nil");
        let r = from_blame(&parse_blame(&msg).unwrap(), Some(SRC));
        assert_eq!(r.evidence, Evidence::BlameUnmarked);
        assert!(r.clauses.iter().all(|c| c.unknown && c.failed.is_empty()));
        assert_eq!(r.label().confidence, crate::Confidence::Likely);
    }

    #[test]
    fn frame_arguments() {
        let (f, a) = args_from_frame("Shop.Cart.add(%{items: [1, 2]}, :apple)").unwrap();
        assert_eq!(f, "Shop.Cart.add");
        assert_eq!(a, vec!["%{items: [1, 2]}", ":apple"]);
        assert!(args_from_frame("Shop.Cart.add/2").is_none());
    }

    #[test]
    fn helper_answers_map_to_heads_and_the_stub_compiles_shape() {
        let m = [
            Matched {
                line: 2,
                args: vec![Some(true), Some(true)],
                guard: Some(false),
                has_guard: true,
            },
            Matched {
                line: 5,
                args: vec![Some(false), None],
                guard: None,
                has_guard: false,
            },
        ];
        let r = from_helper(
            "Demo.add/2",
            &["%{items: []}".into(), ":apple".into()],
            &m,
            Some(SRC),
        );
        assert_eq!(r.clauses[0].failed, vec![Part::Guard]);
        assert_eq!(r.clauses[1].failed, vec![Part::Arg(0)]);
        let (e, line) = stub(
            "lib/demo.ex",
            SRC,
            "Demo.add/2",
            &["%{items: []}".into(), ":apple".into()],
        )
        .unwrap();
        let after = crate::apply_edits(SRC, &[&e]).unwrap();
        assert!(
            after.contains("  def add(%{} = _cart, :apple) do\n"),
            "{after}"
        );
        assert_eq!(line, 7);
    }

    #[test]
    fn shown_arguments_are_masked_like_the_debugger_masks_them() {
        const LOGIN: &str = "no function clause matching in Shop.login/2\n\nThe following arguments were given to Shop.login/2:\n\n    # 1\n    %{email: \"a@b\", password: \"hunter2\"}\n\n    # 2\n    \"s3cr3t\"\n\nAttempted function clauses (showing 1 out of 1):\n\n    def login(%{email: email} = params, -nil-)\n";
        let b = parse_blame(LOGIN).unwrap();
        let r = from_blame(&b, None);
        assert_eq!(r.args[0], "%{email: \"a@b\", password: \"hunter2\"}");
        let m = r.masked();
        assert_eq!(m.args[0], "%{email: \"a@b\", password: **masked**}");
        assert_eq!(m.args[1], "\"s3cr3t\"", "the head names no secret here");
        assert_eq!(m.clauses, r.clauses, "the heads are the source's");
        // A parameter named like a secret masks its argument whole.
        let mut named = r.clone();
        named.clauses[0].head = "def login(params, _password)".into();
        assert_eq!(named.masked().args[1], "**masked**");
        named.clauses[0].head = "def login(params, %{} = api_token)".into();
        assert_eq!(named.masked().args[1], "**masked**");
        named.clauses[0].head = "def login(params, nil) when params == %{}".into();
        assert_eq!(named.masked().args[1], "\"s3cr3t\"");
        assert!(param_is_secret("def f(a, secret = %S{})", 1));
        assert!(!param_is_secret("def f(a, x == 1)", 1));
        assert!(!param_is_secret("Demo.add/2 at line 3", 0));
    }
}
