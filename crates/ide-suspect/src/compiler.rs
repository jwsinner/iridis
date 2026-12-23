//! Compile errors and warnings (ADR 0855): the compiler's own location is the suspect
//! (certain), and the fixes come from its own hints.
//!
//! - "did you mean" for a function, module or variable: one fix per candidate, the
//!   same-arity ones first (certain: the compiler named them);
//! - an unused variable: prefix it with `_` (certain: the compiler says to);
//! - an unused alias or import: remove it (certain);
//! - deprecated: the stated replacement (certain, when the message names one);
//! - an undefined module the workspace index has: add the `alias` or write it in full
//!   (likely when several modules share the name);
//! - a module that belongs to a known Hex package not in `mix.exs`: Add Dependency, or
//!   `mix deps.get` when it is declared but not fetched;
//! - a missing `end`, an extra `end` or an unclosed bracket: [`crate::terminator`].

use crate::scan::{OpenKind, scan};
use crate::{
    Action, Analysis, Command, Diagnostic, Edit, Label, Origin, Place, QuickFix, Sources, Suspect,
    Topic, edit, find_name, line_range, terminator,
};

pub(crate) fn after<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.find(prefix).map(|i| &s[i + prefix.len()..])
}

/// The text between `prefix` and the next `suffix` (one line, not empty).
pub(crate) fn between<'a>(s: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    let rest = if prefix.is_empty() {
        s
    } else {
        after(s, prefix)?
    };
    let v = &rest[..rest.find(suffix)?];
    (!v.is_empty() && !v.contains('\n')).then_some(v)
}

/// The `* name/arity` lines after "Did you mean:" (or "did you mean:").
pub(crate) fn suggestions(m: &str) -> Vec<&str> {
    let Some(rest) = after(m, "Did you mean:").or_else(|| after(m, "did you mean:")) else {
        return Vec::new();
    };
    rest.lines()
        .map(str::trim)
        .skip_while(|l| l.is_empty())
        .take_while(|l| l.starts_with("* "))
        .filter_map(|l| l.strip_prefix("* "))
        .map(str::trim)
        .collect()
}

fn certain_here() -> Label {
    Label::certain("the compiler reported this line")
}

/// Analyses one diagnostic.
pub fn analyze(d: &Diagnostic<'_>, src: &dyn Sources) -> Analysis {
    let topic =
        ide_mix::explain::explain(&ide_mix::explain::Report::Diagnostic { message: d.message })
            .map(|e| e.topic);
    let mut a = Analysis {
        topic,
        ..Analysis::default()
    };
    if d.line > 0 {
        a.suspect = Some(Suspect {
            place: Place {
                file: d.file.to_owned(),
                line: d.line,
                col: d.col,
            },
            label: certain_here(),
            what: "the line the compiler reported".into(),
        });
    }
    let text = src.read(d.file);
    let m = d.message;
    if let Some(t) = after(m, "missing terminator: ") {
        let t = t.split_whitespace().next().unwrap_or("end");
        let text = text.as_deref().unwrap_or("");
        if t == "end" {
            if let Some(me) = terminator::missing_end(d.file, text) {
                a.suspect = Some(Suspect {
                    place: Place::new(d.file, me.after),
                    label: me.label.clone(),
                    what: format!(
                        "the block opened on line {} needs its `end` here",
                        me.opener
                    ),
                });
                a.fixes.push(QuickFix::edit(
                    format!("Insert `end` after line {}", me.after),
                    me.edit,
                    me.label,
                    Origin::Iridis,
                ));
            }
        } else if let Some(c) = t.trim_matches('"').chars().next()
            && let Some((line, e, label)) = terminator::missing_bracket(d.file, text, Some(c))
        {
            a.suspect = Some(Suspect {
                place: Place::new(d.file, line),
                label: label.clone(),
                what: format!("the unclosed `{}`", opening(c)),
            });
            a.fixes.push(QuickFix::edit(
                format!("Close it with `{c}` at the end of line {line}"),
                e,
                label,
                Origin::Iridis,
            ));
        }
        return a;
    }
    // `MismatchedDelimiterError`: the snippet marks the `(`/`[`/`{` left open
    // ("└ unclosed delimiter") and the closer the compiler expected.
    if m.contains("MismatchedDelimiterError") || m.contains("mismatched closing delimiter") {
        let body = text.as_deref().unwrap_or("");
        let expected = between(m, "(expected \"", "\")").and_then(|c| c.chars().next());
        if let Some((line, e, label)) = terminator::missing_bracket(d.file, body, expected) {
            let c = body[e.range.start..].chars().next().map_or(')', |_| ')');
            let c = match e.text.as_str() {
                "]" => ']',
                "}" => '}',
                _ => c,
            };
            a.suspect = Some(Suspect {
                place: Place::new(d.file, line),
                label: label.clone(),
                what: format!("the unclosed `{}`", opening(c)),
            });
            a.fixes.push(QuickFix::edit(
                format!("Close it with `{c}` at the end of line {line}"),
                e,
                label,
                Origin::Iridis,
            ));
        }
        return a;
    }
    if m.contains("unexpected reserved word: end") {
        let body = text.as_deref().unwrap_or("");
        if let Some((line, label)) = terminator::extra_end(body, m) {
            a.suspect = Some(Suspect {
                place: Place::new(d.file, line),
                label: label.clone(),
                what: "an `end` with no `do`".into(),
            });
            if let Some(e) = terminator::delete_line(d.file, body, line)
                && body[e.range.clone()].trim() == "end"
            {
                a.fixes.push(QuickFix::edit(
                    format!("Remove the `end` on line {line}"),
                    e,
                    label,
                    Origin::Iridis,
                ));
            }
        }
        return a;
    }
    let Some(text) = text else { return a };
    let Some(lr) = line_range(&text, d.line) else {
        return a;
    };
    let line = &text[lr.clone()];
    let on_line =
        |name: &str| find_name(line, name, d.col).map(|r| lr.start + r.start..lr.start + r.end);

    // An unused variable: `_name` (the compiler's own advice).
    if let Some(name) = between(m, "variable \"", "\" is unused") {
        if let Some(r) = on_line(name) {
            a.fixes.push(QuickFix::edit(
                format!("Rename to `_{name}`"),
                edit(d.file, &text, r, format!("_{name}")),
                Label::certain("the compiler says to prefix it with an underscore"),
                Origin::Compiler,
            ));
        }
        return a;
    }
    // An unused alias or import: remove it.
    if let Some(name) = after(m, "unused alias ").map(first_word) {
        if let Some(e) = remove_directive(d.file, &text, d.line, "alias", name) {
            a.fixes.push(QuickFix::edit(
                format!("Remove `alias …{name}`"),
                e,
                Label::certain("the compiler says the alias is unused"),
                Origin::Compiler,
            ));
        }
        return a;
    }
    if let Some(name) = after(m, "unused import ").map(first_word) {
        if let Some(e) = remove_directive(d.file, &text, d.line, "import", name) {
            a.fixes.push(QuickFix::edit(
                format!("Remove `import {name}`"),
                e,
                Label::certain("the compiler says the import is unused"),
                Origin::Compiler,
            ));
        }
        return a;
    }
    // Deprecated, with the replacement named: "Logger.warn/1 is deprecated. Use
    // Logger.warning/2 instead".
    if let Some(old) = between(m, "", " is deprecated") {
        let new = between(m, "Use ", " instead").map(|n| n.trim_end_matches('.'));
        if let Some(new) = new
            && let (Some((om, of)), Some((nm, nf))) = (split_call(old), split_call(new))
        {
            let find = format!("{om}.{of}");
            let repl = format!("{nm}.{nf}");
            if let Some(r) = on_line(&find) {
                a.fixes.push(QuickFix::edit(
                    format!("Use {}", strip_arity(new)),
                    edit(d.file, &text, r, repl),
                    Label::certain("the deprecation names the replacement"),
                    Origin::Compiler,
                ));
            }
        }
        return a;
    }
    // A remote function that does not exist: each candidate the compiler names.
    if let Some(mfa) = between(m, "", " is undefined or private") {
        let mfa = mfa.trim_start_matches("function ");
        did_you_mean(&mut a, d, &text, &lr, mfa, &suggestions(m));
        return a;
    }
    if let Some(mfa) = between(m, "undefined function ", " (") {
        let s = suggestions(m);
        did_you_mean(&mut a, d, &text, &lr, mfa, &s);
        if a.fixes.is_empty() {
            local_nearest(&mut a, d, &text, &lr, mfa);
        }
        return a;
    }
    // A module that is not available: an alias for a module the index has, or a missing
    // dependency.
    if let Some(module) = between(m, "(module ", " is not available") {
        let call = m.split_whitespace().next().unwrap_or_default();
        missing_module(&mut a, d, &text, &lr, module, call, &suggestions(m), src);
        return a;
    }
    if let Some(module) = after(m, "cannot expand struct ").map(first_word) {
        missing_module(&mut a, d, &text, &lr, module, "", &[], src);
        return a;
    }
    // An undefined variable: a bound name one or two edits away (the compiler gives no
    // candidates for variables).
    if let Some(name) = between(m, "undefined variable \"", "\"") {
        if let Some(r) = on_line(name)
            && let Some(best) = nearest_bound(&text, d.line, name)
        {
            a.fixes.push(QuickFix::edit(
                format!("Use `{best}`"),
                edit(d.file, &text, r, best.clone()),
                Label::likely(format!(
                    "`{best}` is bound above, {} edit(s) away",
                    crate::distance(name, &best)
                )),
                Origin::Iridis,
            ));
        }
        return a;
    }
    // The type checker: an unknown key of a map whose keys it lists.
    if let Some(key) = between(m, "unknown key .", " in expression") {
        let keys = after(m, "does not have the given key:")
            .and_then(|r| r.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(map_type_keys)
            .unwrap_or_default();
        if let Some(best) = nearest(key, keys.iter().map(String::as_str))
            && let Some(r) = on_line(&format!(".{key}"))
        {
            a.fixes.push(QuickFix::edit(
                format!("Use `.{best}`"),
                edit(d.file, &text, r, format!(".{best}")),
                Label::likely(format!(
                    "the type checker lists `{best}`, {} edit(s) from `{key}`",
                    crate::distance(key, &best)
                )),
                Origin::Iridis,
            ));
        }
        return a;
    }
    let _ = topic;
    a
}

fn opening(c: char) -> char {
    match c {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        c => c,
    }
}

fn first_word(s: &str) -> &str {
    s.split(|c: char| c.is_whitespace() || c == ',' || c == '(')
        .next()
        .unwrap_or(s)
        .trim_end_matches(['.', ')'])
}

/// `Logger.warn/1` → (`Logger`, `warn`).
fn split_call(mfa: &str) -> Option<(&str, &str)> {
    let call = strip_arity(mfa);
    call.rsplit_once('.')
}

fn strip_arity(mfa: &str) -> &str {
    mfa.rsplit_once('/').map_or(mfa, |(c, _)| c)
}

fn did_you_mean(
    a: &mut Analysis,
    d: &Diagnostic<'_>,
    text: &str,
    lr: &std::ops::Range<usize>,
    mfa: &str,
    suggested: &[&str],
) {
    let line = &text[lr.clone()];
    let call = strip_arity(mfa);
    let arity = mfa.rsplit_once('/').map(|(_, a)| a);
    let (module, name) = match call.rsplit_once('.') {
        Some((m, f)) => (Some(m), f),
        None => (None, call),
    };
    let mut same: Vec<QuickFix> = Vec::new();
    let mut other: Vec<QuickFix> = Vec::new();
    for s in suggested {
        let (cand, cand_arity) = match s.rsplit_once('/') {
            Some((c, ar)) => (c, Some(ar)),
            None => (*s, None),
        };
        // "* upcase/1" for a remote call names only the function; a full name (a module
        // suggestion) is the module case's.
        let cand_fun = cand.rsplit_once('.').map_or(cand, |(_, f)| f);
        if cand_fun == name {
            continue;
        }
        let find = match module {
            Some(m) if line.contains(&format!("{m}.{name}")) => format!(".{name}"),
            _ => name.to_owned(),
        };
        let Some(r) = find_name(line, &find, d.col) else {
            continue;
        };
        let r = lr.start + r.start..lr.start + r.end;
        let repl = if find.starts_with('.') {
            format!(".{cand_fun}")
        } else {
            cand_fun.to_owned()
        };
        let shown = match module {
            Some(m) => format!("{m}.{cand_fun}/{}", cand_arity.unwrap_or("?")),
            None => format!("{cand_fun}/{}", cand_arity.unwrap_or("?")),
        };
        let same_arity = cand_arity == arity;
        let f = QuickFix::edit(
            format!("Use {shown}"),
            edit(d.file, text, r, repl),
            if same_arity {
                Label::certain("the compiler suggested it")
            } else {
                Label::likely(format!(
                    "the compiler suggested it, but it takes {} argument(s), not {}",
                    cand_arity.unwrap_or("?"),
                    arity.unwrap_or("?")
                ))
            },
            Origin::Compiler,
        );
        if same_arity {
            same.push(f);
        } else {
            other.push(f);
        }
    }
    a.fixes.extend(same);
    a.fixes.extend(other);
}

/// An undefined local function with no suggestion: a `def`/`defp` of the same arity in
/// this file one or two edits away (`fomat/1` → `format/1`).
fn local_nearest(
    a: &mut Analysis,
    d: &Diagnostic<'_>,
    text: &str,
    lr: &std::ops::Range<usize>,
    mfa: &str,
) {
    let (name, arity) = crate::clause::name_arity(mfa);
    let mut names: Vec<String> = Vec::new();
    for l in text.lines() {
        let t = l.trim_start();
        let Some(rest) = t.strip_prefix("def ").or_else(|| t.strip_prefix("defp ")) else {
            continue;
        };
        let n: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '?' || *c == '!')
            .collect();
        if n != name && !names.contains(&n) && !crate::clause::heads(text, &n, arity).is_empty() {
            names.push(n);
        }
    }
    let Some(best) = nearest(name, names.iter().map(String::as_str)) else {
        return;
    };
    let line = &text[lr.clone()];
    if let Some(r) = find_name(line, name, d.col) {
        a.fixes.push(QuickFix::edit(
            format!("Use `{best}`"),
            edit(
                d.file,
                text,
                lr.start + r.start..lr.start + r.end,
                best.clone(),
            ),
            Label::likely(format!(
                "this module defines `{best}/{arity}`, {} edit(s) from `{name}`",
                crate::distance(name, &best)
            )),
            Origin::Iridis,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn missing_module(
    a: &mut Analysis,
    d: &Diagnostic<'_>,
    text: &str,
    lr: &std::ops::Range<usize>,
    module: &str,
    call: &str,
    suggested: &[&str],
    src: &dyn Sources,
) {
    a.fixes.extend(module_fixes(
        d.file, text, lr, d.col, module, call, suggested, src,
    ));
}

/// Fixes for a module that is not available at a call on `lr` (shared with
/// `UndefinedFunctionError`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn module_fixes(
    file: &str,
    text: &str,
    lr: &std::ops::Range<usize>,
    col: Option<u32>,
    module: &str,
    call: &str,
    suggested: &[&str],
    src: &dyn Sources,
) -> Vec<QuickFix> {
    let mut out = Vec::new();
    let line = &text[lr.clone()];
    // Full names: the compiler's "did you mean" (`Learn.Pipes.shout/1` for `Pipes.shout/1`)
    // first, then the index's modules with that last segment.
    let call_fun = call.strip_prefix(module).unwrap_or("");
    let mut full: Vec<(String, Label)> = suggested
        .iter()
        .filter_map(|s| s.strip_suffix(call_fun).filter(|_| !call_fun.is_empty()))
        .filter(|f| f.ends_with(&format!(".{module}")))
        .map(|f| (f.to_owned(), Label::certain("the compiler suggested it")))
        .collect();
    let last = module.rsplit('.').next().unwrap_or(module);
    let indexed = src.modules_named(last);
    let n = indexed.len();
    for m in indexed {
        if m != module && m.ends_with(&format!(".{module}")) && !full.iter().any(|(f, _)| *f == m) {
            let label = if n == 1 {
                Label::certain(format!("`{m}` is the project's only module named `{last}`"))
            } else {
                Label::likely(format!("one of {n} project modules named `{last}`"))
            };
            full.push((m, label));
        }
    }
    for (m, label) in &full {
        if let Some(e) = add_alias(file, text, lr.start, m) {
            out.push(QuickFix::edit(
                format!("Add `alias {m}`"),
                e,
                label.clone(),
                Origin::Iridis,
            ));
        }
        if let Some(r) = find_name(line, module, col) {
            out.push(QuickFix::edit(
                format!("Write `{m}` in full"),
                edit(file, text, lr.start + r.start..lr.start + r.end, m.clone()),
                label.clone(),
                Origin::Iridis,
            ));
        }
    }
    if full.is_empty()
        && let Some(pkg) = crate::hex::package_of(module)
    {
        let deps = src.deps();
        match deps.iter().find(|(d, _)| d == pkg) {
            Some((_, false)) => out.push(QuickFix {
                title: "Mix: Get Dependencies".into(),
                action: Action::Command(Command::DepsGet),
                label: Label::certain(format!("`{pkg}` is in mix.exs but not fetched")),
                origin: Origin::Iridis,
            }),
            Some((_, true)) => {}
            None => out.push(QuickFix {
                title: format!("Add Dependency `{pkg}`…"),
                action: Action::Command(Command::AddDependency {
                    package: pkg.to_owned(),
                }),
                label: Label::likely(format!(
                    "`{module}` is the main module of the Hex package `{pkg}`, which mix.exs does not list"
                )),
                origin: Origin::Iridis,
            }),
        }
    }
    out
}

/// Inserts `alias full` in the module enclosing byte `at` of `text`: after the
/// `defmodule` line's directives (`alias`, `import`, `require`, `use`), at their
/// indentation.
pub(crate) fn add_alias(file: &str, text: &str, at: usize, full: &str) -> Option<Edit> {
    let s = scan(text);
    let here = s.line_of(at);
    // The innermost `defmodule … do` opened above `here` and not closed before it.
    let module_line = s
        .blocks
        .iter()
        .map(|b| (b.open, Some(b.end_line)))
        .chain(s.unclosed.iter().map(|o| (*o, None)))
        .filter(|(o, end)| {
            o.kind == OpenKind::Do && o.line <= here && end.is_none_or(|e| e >= here)
        })
        .filter(|(o, _)| {
            let l = &s.lines[o.line as usize];
            text[l.start..l.end].trim_start().starts_with("defmodule ")
        })
        .map(|(o, _)| o.line)
        .max()?;
    let indent = " ".repeat(s.indent(module_line) as usize + 2);
    let mut after = module_line as usize;
    let mut saw_directive = false;
    for (i, l) in s.lines.iter().enumerate().skip(module_line as usize + 1) {
        let t = text[l.start..l.end].trim_start();
        if ["alias ", "import ", "require ", "use "]
            .iter()
            .any(|d| t.starts_with(d))
        {
            after = i;
            saw_directive = true;
        } else if t.starts_with("@moduledoc") && !saw_directive {
            // After a one-line @moduledoc (a heredoc's lines are no_code).
            let mut j = i;
            while s
                .lines
                .get(j + 1)
                .is_some_and(|x| x.no_code && !text[x.start..x.end].trim().is_empty())
            {
                j += 1;
            }
            after = j;
        } else if !t.is_empty() {
            break;
        }
    }
    let at = s.lines.get(after + 1).map_or(text.len(), |l| l.start);
    let next_blank = s
        .lines
        .get(after + 1)
        .is_none_or(|l| text[l.start..l.end].trim().is_empty());
    let new = if saw_directive || next_blank {
        format!("{indent}alias {full}\n")
    } else {
        format!("{indent}alias {full}\n\n")
    };
    Some(edit(file, text, at..at, new))
}

/// Removes `alias …name` (`import name`) near 1-based `line`: the whole line when it is
/// the only one, or the name from a `{A, B}` group.
fn remove_directive(file: &str, text: &str, line: u32, kw: &str, name: &str) -> Option<Edit> {
    for l in [line, line.saturating_sub(1), line + 1] {
        let Some(r) = line_range(text, l) else {
            continue;
        };
        let t = &text[r.clone()];
        let trimmed = t.trim();
        let Some(rest) = trimmed.strip_prefix(kw).and_then(|x| x.strip_prefix(' ')) else {
            continue;
        };
        let target = rest.split([',', ' ']).next().unwrap_or("");
        let whole = target == name || target.ends_with(&format!(".{name}"));
        let named_as = rest.contains(&format!("as: {name}"));
        if whole || named_as {
            return terminator::delete_line(file, text, l);
        }
        // `alias Shop.{Catalog, Orders}`.
        if let (Some(o), Some(c)) = (t.find('{'), t.rfind('}')) {
            let inner = &t[o + 1..c];
            let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
            if parts.contains(&name) {
                let kept: Vec<&str> = parts.into_iter().filter(|p| *p != name).collect();
                let new = if kept.len() == 1 {
                    format!("{}{}", &t[..o], kept[0])
                } else {
                    format!("{}{{{}}}", &t[..o], kept.join(", "))
                };
                return Some(edit(file, text, r.start..r.start + c + 1, new));
            }
        }
    }
    None
}

/// Keys of an inspected map type (`%{name: binary(), age: integer()}`).
fn map_type_keys(ty: &str) -> Vec<String> {
    let inner = ty
        .trim()
        .trim_start_matches("dynamic(")
        .trim_start_matches("%{")
        .trim_end_matches(')')
        .trim_end_matches('}');
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    let b = inner.as_bytes();
    for i in 0..=b.len() {
        let c = b.get(i).copied().unwrap_or(b',');
        match c {
            b'(' | b'{' | b'[' => depth += 1,
            b')' | b'}' | b']' => depth -= 1,
            b',' if depth == 0 => {
                let part = inner[start..i].trim();
                if let Some((k, _)) = part.split_once(": ")
                    && !k.contains(' ')
                {
                    out.push(k.trim_start_matches("...").trim().to_owned());
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    out.retain(|k| !k.is_empty());
    out
}

/// The candidate one or two edits from `name` (the closest; none if tied).
pub(crate) fn nearest<'a>(name: &str, cands: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut best: Option<(usize, &str, bool)> = None;
    for c in cands {
        let d = crate::distance(name, c);
        if d == 0 || d > 2 {
            continue;
        }
        match best {
            Some((b, _, _)) if d > b => {}
            Some((b, prev, _)) if d == b && prev != c => best = Some((d, prev, true)),
            Some((b, _, _)) if d == b => {}
            _ => best = Some((d, c, false)),
        }
    }
    best.filter(|(_, _, tied)| !tied)
        .map(|(_, c, _)| c.to_owned())
}

/// A variable bound in the function enclosing 1-based `line` (its head's arguments and
/// `name =` lines above `line`) one or two edits from `name`.
fn nearest_bound(text: &str, line: u32, name: &str) -> Option<String> {
    let s = scan(text);
    let here = line.saturating_sub(1);
    let def = s
        .blocks
        .iter()
        .map(|b| (b.open.line, b.end_line))
        .filter(|(o, e)| *o <= here && *e >= here)
        .filter(|(o, _)| {
            let l = &s.lines[*o as usize];
            let t = text[l.start..l.end].trim_start();
            t.starts_with("def ") || t.starts_with("defp ")
        })
        .map(|(o, _)| o)
        .max()
        .or_else(|| {
            // A one-line `def f(x), do: …` on this very line.
            let l = s.lines.get(here as usize)?;
            let t = text[l.start..l.end].trim_start();
            (t.starts_with("def ") || t.starts_with("defp ")).then_some(here)
        })?;
    let mut names: Vec<String> = Vec::new();
    for l in def..=here {
        let Some(x) = s.lines.get(l as usize) else {
            break;
        };
        let t = &text[x.start..x.end];
        let mut word = String::new();
        let mut prev = ' ';
        for c in t.chars().chain(std::iter::once(' ')) {
            if c.is_alphanumeric() || c == '_' {
                word.push(c);
            } else {
                if !word.is_empty()
                    && word.starts_with(|c: char| c.is_lowercase() || c == '_')
                    && prev != '.'
                    && prev != ':'
                    && !names.contains(&word)
                {
                    names.push(word.clone());
                }
                word.clear();
                if !c.is_whitespace() {
                    prev = c;
                }
            }
        }
    }
    const KEYWORDS: [&str; 12] = [
        "def", "defp", "do", "end", "fn", "when", "and", "or", "not", "in", "nil", "true",
    ];
    names.retain(|n| !KEYWORDS.contains(&n.as_str()) && n != name);
    nearest(name, names.iter().map(String::as_str))
}

/// The topic for a diagnostic message.
pub fn topic_of(message: &str) -> Option<Topic> {
    ide_mix::explain::explain(&ide_mix::explain::Report::Diagnostic { message }).map(|e| e.topic)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoSources, apply_edits};
    use std::sync::Arc;

    struct One(&'static str, &'static str);
    impl Sources for One {
        fn read(&self, f: &str) -> Option<Arc<str>> {
            (f == self.0).then(|| Arc::from(self.1))
        }
        fn modules_named(&self, last: &str) -> Vec<String> {
            if last == "Pipes" {
                vec!["Learn.Pipes".into()]
            } else {
                vec![]
            }
        }
    }

    fn fixed(src: &One, d: Diagnostic<'_>, i: usize) -> String {
        let a = analyze(&d, src);
        let e: Vec<&Edit> = a.fixes[i].edits().iter().collect();
        apply_edits(src.1, &e).unwrap()
    }

    #[test]
    fn did_you_mean_offers_each_candidate_same_arity_first() {
        let src = One(
            "a.ex",
            "defmodule A do\n  def s(n), do: String.upcse(n)\nend\n",
        );
        let d = Diagnostic {
            message: "String.upcse/1 is undefined or private. Did you mean:\n\n    * upcase/1\n    * upcase/2\n",
            file: "a.ex",
            line: 2,
            col: Some(24),
        };
        let a = analyze(&d, &src);
        assert_eq!(a.fixes.len(), 2);
        assert_eq!(a.fixes[0].title, "Use String.upcase/1");
        assert_eq!(a.fixes[0].label.confidence, crate::Confidence::Certain);
        assert!(fixed(&src, d, 0).contains("String.upcase(n)"));
    }

    #[test]
    fn unused_alias_and_variable() {
        let src = One(
            "a.ex",
            "defmodule A do\n  alias Shop.{Catalog, Orders}\n  def f(x, y), do: x\nend\n",
        );
        let d = Diagnostic {
            message: "unused alias Catalog",
            file: "a.ex",
            line: 2,
            col: Some(3),
        };
        assert!(fixed(&src, d, 0).contains("  alias Shop.Orders\n"));
        let d = Diagnostic {
            message: "variable \"y\" is unused (if the variable is not meant to be used, prefix it with an underscore)",
            file: "a.ex",
            line: 3,
            col: Some(12),
        };
        assert!(fixed(&src, d, 0).contains("def f(x, _y)"));
    }

    #[test]
    fn alias_from_the_index() {
        let src = One(
            "a.ex",
            "defmodule Learn.Greeter do\n  @moduledoc false\n\n  def hello(n), do: Pipes.shout(n)\nend\n",
        );
        let d = Diagnostic {
            message: "Pipes.shout/1 is undefined (module Pipes is not available or is yet to be defined)",
            file: "a.ex",
            line: 4,
            col: Some(21),
        };
        let a = analyze(&d, &src);
        assert_eq!(a.fixes[0].title, "Add `alias Learn.Pipes`");
        assert_eq!(
            fixed(&src, d, 0),
            "defmodule Learn.Greeter do\n  @moduledoc false\n  alias Learn.Pipes\n\n  def hello(n), do: Pipes.shout(n)\nend\n"
        );
        let _ = NoSources;
    }

    #[test]
    fn deprecated_names_its_replacement() {
        let src = One(
            "a.ex",
            "defmodule A do\n  def f, do: Logger.warn(\"x\")\nend\n",
        );
        let d = Diagnostic {
            message: "Logger.warn/1 is deprecated. Use Logger.warning/2 instead",
            file: "a.ex",
            line: 2,
            col: Some(21),
        };
        assert!(fixed(&src, d, 0).contains("Logger.warning(\"x\")"));
    }

    #[test]
    fn map_type_keys_are_read() {
        assert_eq!(
            map_type_keys("%{name: binary(), age: integer()}"),
            vec!["name", "age"]
        );
        assert_eq!(
            nearest("nmae", ["name", "age"].into_iter()).as_deref(),
            Some("name")
        );
    }
}
