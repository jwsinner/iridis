//! Runtime errors (ADR 0856): the suspect is the first project frame of the stack
//! (certain: the runtime said that line ran), with help per exception.
//!
//! - `FunctionClauseError`: the suspect is the *call site* — the next project frame
//!   after the function's own — certain when that line calls the function by name, likely
//!   otherwise (a tail call can hide the real caller). The clause comparison comes from
//!   Elixir's blame or the helper ([`crate::clause`]); the fixes are a stub clause for
//!   this shape and Go to the Clauses.
//! - `MatchError` / `CaseClauseError` / `WithClauseError`: the `=`, `case` or `with` with
//!   the value against the pattern; for `{:ok, x} = call` that got `{:error, _}`, the
//!   `case` rewrite; for `case`, a clause for this value.
//! - `KeyError`: the keys present and the nearest by edit distance.
//! - `UndefinedFunctionError`: alias or dependency for a module that is not loaded, the
//!   arities that exist, Make Public for a `defp`.
//! - `Protocol.UndefinedError` for `nil`: the call, and a `|| default` for its argument.
//! - Ecto: `get!` → `get`, pending migrations, a refused connection.

use crate::clause::{self, name_arity};
use crate::compiler::{after, between, nearest, suggestions};
use crate::{
    Action, Analysis, ClauseRequest, Command, Exception, Frame, Label, Origin, Place, QuickFix,
    Sources, Suspect, edit, find_name, line_range,
};

/// The inspected value after `marker` (`no match of right hand side value:`): on the same
/// line, or the indented lines after a blank one (Elixir 1.20 prints it that way).
pub fn value_after<'a>(m: &'a str, marker: &str) -> Option<String> {
    let rest = after(m, marker)?;
    let (first, more) = rest.split_once('\n').unwrap_or((rest, ""));
    if !first.trim().is_empty() {
        return Some(first.trim().to_owned());
    }
    let mut lines = more.lines().skip_while(|l| l.trim().is_empty());
    let mut v: Vec<&'a str> = Vec::new();
    for l in lines.by_ref() {
        if l.trim().is_empty() {
            break;
        }
        v.push(l);
    }
    let indent = v
        .iter()
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let s: Vec<&str> = v.iter().map(|l| &l[indent.min(l.len())..]).collect();
    (!s.is_empty()).then(|| s.join("\n"))
}

fn first_project(frames: &[Frame]) -> Option<(usize, &Frame)> {
    frames
        .iter()
        .enumerate()
        .find(|(_, f)| f.project && f.line > 0)
}

fn frame_place(f: &Frame) -> Place {
    Place::new(f.file.clone(), f.line)
}

/// Analyses one exception.
pub fn analyze(e: &Exception<'_>, src: &dyn Sources) -> Analysis {
    let top = first_project(e.frames);
    let top_line = top.and_then(|(_, f)| {
        let t = src.read(&f.file)?;
        let r = line_range(&t, f.line)?;
        Some(t[r].to_owned())
    });
    let topic = ide_mix::explain::explain(&ide_mix::explain::Report::Exception {
        module: e.module,
        message: e.message,
        code: top_line.as_deref(),
    })
    .map(|x| x.topic);
    let mut a = Analysis {
        topic,
        ..Analysis::default()
    };
    if let Some((_, f)) = top {
        a.suspect = Some(Suspect {
            place: frame_place(f),
            label: Label::certain("the first frame of the stack in your code"),
            what: format!("`{}`", short_fn(&f.function)),
        });
    }
    if e.module != "FunctionClauseError"
        && let Some((i, f)) = top
        && let Some(found) = tail_recover(e.frames, i, f, src)
    {
        a.suspect = Some(found);
    }
    match e.module {
        "FunctionClauseError" => function_clause(&mut a, e, src),
        "MatchError" => {
            if let Some(v) = value_after(e.message, "no match of right hand side value:") {
                match_error(&mut a, e, &v, src);
            }
        }
        "CaseClauseError" => {
            if let Some(v) = value_after(e.message, "no case clause matching:") {
                case_clause(&mut a, e, &v, src);
            }
        }
        "WithClauseError" => {
            if let Some(v) = value_after(e.message, "no with clause matching:") {
                a.mismatch = Some(("the `with`'s `else` clauses".into(), v));
                if let Some(s) = a.suspect.as_mut() {
                    s.what = "the `with` whose `else` has no clause for this value".into();
                }
            }
        }
        "KeyError" => key_error(&mut a, e, src),
        "UndefinedFunctionError" => undefined_function(&mut a, e, src),
        "Protocol.UndefinedError" => protocol(&mut a, e, src),
        "Ecto.NoResultsError" => no_results(&mut a, e, src),
        "Postgrex.Error" | "Ecto.QueryError" => {
            if e.message.contains("undefined_table")
                || e.message.contains("undefined_column")
                || (e.message.contains("relation ") && e.message.contains("does not exist"))
            {
                a.fixes.push(QuickFix {
                    title: "Run Pending Migrations".into(),
                    action: Action::Command(Command::RunMigrations),
                    label: Label::likely(
                        "the database has no such table or column; a migration may not have run",
                    ),
                    origin: Origin::Iridis,
                });
            }
        }
        "DBConnection.ConnectionError" => connection(&mut a, e),
        _ => {}
    }
    crate::rank(&mut a.fixes);
    a
}

/// A tail call hid the project frame that called a library function: the stack goes from
/// `Enum.sum/1` straight to a line that does not call it. If that line calls project
/// functions and exactly one of their bodies calls `Enum.sum(`, that line is the likely
/// suspect.
fn tail_recover(frames: &[Frame], top: usize, f: &Frame, src: &dyn Sources) -> Option<Suspect> {
    let callee = frames[..top].iter().rev().find(|x| !x.project)?;
    let call = callee.function.split(['/', '(']).next()?;
    let (cmod, cname) = call.rsplit_once('.')?;
    let cname = cname.trim_matches('"');
    if cname.starts_with('-') || cname.contains(' ') || cmod.contains(' ') {
        return None;
    }
    let text = src.read(&f.file)?;
    let line = &text[line_range(&text, f.line)?];
    if calls(line, cname) || line.contains(&format!("&{cmod}.{cname}/")) {
        return None;
    }
    // Project calls on the line: `Mod.fun(` with a module the index knows.
    let mut hits: Vec<(String, u32, String)> = Vec::new();
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase()
            && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.'))
        {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'.') {
                i += 1;
            }
            let dotted = &line[start..i];
            if i < b.len()
                && b[i] == b'('
                && let Some((m, fun)) = dotted.rsplit_once('.')
                && fun.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
            {
                let module = match src.module_file(m) {
                    Some(_) => m.to_owned(),
                    None => match src
                        .modules_named(m.rsplit('.').next().unwrap_or(m))
                        .as_slice()
                    {
                        [one] => one.clone(),
                        _ => continue,
                    },
                };
                let Some(file) = src.module_file(&module) else {
                    continue;
                };
                let Some(body) = src.read(&file) else {
                    continue;
                };
                for ar in 0..=8 {
                    for h in clause::heads(&body, fun, ar) {
                        for l in h.line..=h.last_line {
                            let Some(r) = line_range(&body, l) else {
                                continue;
                            };
                            let t = &body[r];
                            if calls(t, cname) {
                                let k = (file.clone(), l, format!("{module}.{fun}/{ar}"));
                                if !hits.contains(&k) {
                                    hits.push(k);
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    match hits.as_slice() {
        [(file, l, caller)] => Some(Suspect {
            place: Place::new(file.clone(), *l),
            label: Label::likely(format!(
                "`{call}` was called from `{caller}`, which this line calls; a tail call hid its frame"
            )),
            what: format!("the call to `{call}`"),
        }),
        _ => None,
    }
}

fn short_fn(f: &str) -> &str {
    f.split('(').next().unwrap_or(f)
}

fn read_line(
    src: &dyn Sources,
    place: &Place,
) -> Option<(std::sync::Arc<str>, std::ops::Range<usize>)> {
    let t = src.read(&place.file)?;
    let r = line_range(&t, place.line)?;
    Some((t, r))
}

fn function_clause(a: &mut Analysis, e: &Exception<'_>, src: &dyn Sources) {
    let Some(function) = between(e.message, "no function clause matching in ", "\n")
        .or_else(|| after(e.message, "no function clause matching in "))
        .map(|f| {
            f.split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches(':')
                .to_owned()
        })
    else {
        return;
    };
    let (name, arity) = name_arity(&function);
    let module = clause::module_of(&function).unwrap_or("").to_owned();
    let call = function
        .rsplit_once('/')
        .map_or(function.as_str(), |(c, _)| c)
        .to_owned();
    // The function's own frame: the first whose function is it (with arguments or arity).
    let own = e
        .frames
        .iter()
        .position(|f| f.function.starts_with(&format!("{call}(")) || f.function == function);
    let def_file = own
        .map(|i| e.frames[i].file.clone())
        .filter(|f| !f.is_empty())
        .or_else(|| src.module_file(&module));
    let def_line = own.map(|i| e.frames[i].line);
    let args = clause::parse_blame(e.message)
        .filter(|b| !b.args.is_empty())
        .map(|b| b.args)
        .or_else(|| {
            own.and_then(|i| clause::args_from_frame(&e.frames[i].function))
                .map(|(_, a)| a)
        });
    // The call site: the next project frame after the function's own.
    let after_own = own.map_or(0, |i| i + 1);
    let caller = e.frames[after_own.min(e.frames.len())..]
        .iter()
        .find(|f| f.project && f.line > 0);
    match caller {
        Some(c) => {
            let place = frame_place(c);
            let calls = read_line(src, &place).is_some_and(|(t, r)| {
                let l = &t[r];
                find_name(l, name, None).is_some() || l.contains(&format!("{name}("))
            });
            let (place, label) = if calls {
                (
                    place,
                    Label::certain(format!(
                        "the stack's caller of `{function}`, and this line calls `{name}`"
                    )),
                )
            } else if let Some(only) = only_call(src, &place.file, name) {
                (
                    Place::new(place.file.clone(), only),
                    Label::likely(format!(
                        "the only call to `{name}` in this file; the stack's frame here (line {}) does not name it, so a tail call hid the caller",
                        place.line
                    )),
                )
            } else {
                (
                    place,
                    Label::likely(format!(
                        "the next frame of the stack; this line does not name `{name}`, so a tail call may hide the real caller"
                    )),
                )
            };
            a.suspect = Some(Suspect {
                place,
                label,
                what: format!("the call to `{function}`"),
            });
        }
        None => {
            if let (Some(f), Some(l)) = (&def_file, def_line) {
                a.suspect = Some(Suspect {
                    place: Place::new(f.clone(), l),
                    label: Label::likely(
                        "no caller in your code on the stack (called from a dependency, a Task or a tail call)",
                    ),
                    what: format!("`{function}`'s clauses"),
                });
            }
        }
    }
    let def_text = def_file.as_deref().and_then(|f| src.read(f));
    if let Some(b) = clause::parse_blame(e.message).filter(|b| !b.clauses.is_empty()) {
        a.clauses = Some(clause::from_blame(&b, def_text.as_deref()));
    }
    // No blame, or blame whose marks were colours: the helper can compare (ADR 0858).
    let compared = a
        .clauses
        .as_ref()
        .is_some_and(|r| r.evidence != clause::Evidence::BlameUnmarked);
    if !compared
        && let Some(args) = &args
        && args.len() == arity
    {
        a.clause_request = Some(ClauseRequest {
            module: module.clone(),
            function: name.to_owned(),
            args: args.clone(),
            file: def_file.clone(),
        });
    }
    if let (Some(f), Some(t), Some(args)) = (&def_file, &def_text, &args)
        && let Some((edit, line)) = clause::stub(f, t, &function, args)
    {
        a.fixes.push(QuickFix {
            title: format!("Add a clause of `{name}/{arity}` for these arguments"),
            action: Action::Edit(vec![edit]),
            label: Label::likely("a stub with patterns of the arguments' shapes; fill in its body"),
            origin: Origin::Iridis,
        });
        let _ = line;
    }
    // Navigation: the clauses when the suspect is the caller, the caller otherwise.
    if let (Some(f), Some(l)) = (&def_file, def_line)
        && caller.is_some()
    {
        a.fixes.push(QuickFix {
            title: format!("Go to the clauses of `{name}/{arity}`"),
            action: Action::Open(Place::new(f.clone(), l)),
            label: Label::certain("the stack's frame for the function"),
            origin: Origin::Runtime,
        });
    }
}

/// Whether `line` calls `name(` (not as part of a longer name).
fn calls(line: &str, name: &str) -> bool {
    let pat = format!("{name}(");
    line.match_indices(&pat).any(|(i, _)| {
        !line[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// The 1-based line of the only call to `name(` in `file` (outside its own heads).
fn only_call(src: &dyn Sources, file: &str, name: &str) -> Option<u32> {
    let t = src.read(file)?;
    let mut found = None;
    for (i, l) in t.lines().enumerate() {
        let code = l.split('#').next().unwrap_or(l);
        let trimmed = code.trim_start();
        if trimmed.starts_with("def ") || trimmed.starts_with("defp ") {
            // A head of `name` itself is not a call; a call in a one-line body is.
            let body = code.split_once(" do:").map_or("", |(_, b)| b);
            if calls(body, name) {
                if found.is_some() {
                    return None;
                }
                found = Some(i as u32 + 1);
            }
            continue;
        }
        if calls(code, name) {
            if found.is_some() {
                return None;
            }
            found = Some(i as u32 + 1);
        }
    }
    found
}

fn match_error(a: &mut Analysis, e: &Exception<'_>, value: &str, src: &dyn Sources) {
    let Some(s) = a.suspect.clone() else { return };
    let Some((t, r)) = read_line(src, &s.place) else {
        return;
    };
    let line = &t[r.clone()];
    let Some(eq) = top_level_eq(line) else { return };
    let pattern = line[..eq].trim().to_owned();
    if let Some(sp) = a.suspect.as_mut() {
        sp.place.col = Some(eq as u32 + 1);
        sp.what = "the `=` whose pattern did not match".into();
    }
    a.mismatch = Some((pattern.clone(), value.to_owned()));
    // `{:ok, x} = call` that got `{:error, reason}`: the `case` rewrite.
    let rhs = line[eq + 1..].trim();
    if value.trim_start().starts_with("{:error")
        && let Some(var) = pattern
            .strip_prefix("{:ok, ")
            .and_then(|p| p.strip_suffix('}'))
            .map(str::trim)
            .filter(|v| v.chars().all(|c| c.is_alphanumeric() || c == '_'))
        && !rhs.is_empty()
        && !rhs.ends_with(" do")
    {
        let indent = &line[..line.len() - line.trim_start().len()];
        let new = format!(
            "{indent}{var} =\n{indent}  case {rhs} do\n{indent}    {{:ok, {var}}} -> {var}\n{indent}    {{:error, reason}} -> raise \"{} failed: #{{inspect(reason)}}\"\n{indent}  end",
            short_call(rhs)
        );
        a.fixes.push(QuickFix::edit(
            "Handle `{:error, reason}` with `case`",
            edit(&s.place.file, &t, r, new),
            Label::likely(
                "the value was an error tuple; this names the failure instead of a MatchError",
            ),
            Origin::Runtime,
        ));
    }
    let _ = e;
}

fn short_call(rhs: &str) -> String {
    let c = rhs.split('(').next().unwrap_or(rhs).trim();
    c.replace('"', "'")
}

/// The byte offset of a top-level `=` (not `==`, `=~`, `<=`, `>=`, `!=`, `=>`, `->`).
fn top_level_eq(line: &str) -> Option<usize> {
    let b = line.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'=' if depth == 0 => {
                let prev = if i > 0 { b[i - 1] } else { b' ' };
                let next = b.get(i + 1).copied().unwrap_or(b' ');
                if !matches!(prev, b'=' | b'<' | b'>' | b'!' | b'~')
                    && !matches!(next, b'=' | b'~' | b'>')
                {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn case_clause(a: &mut Analysis, e: &Exception<'_>, value: &str, src: &dyn Sources) {
    let Some(s) = a.suspect.clone() else { return };
    let Some(t) = src.read(&s.place.file) else {
        return;
    };
    a.mismatch = Some(("the `case`'s clauses".into(), value.to_owned()));
    // The `case … do` on (or just above) the frame's line, and its `end`.
    let sc = crate::scan::scan(&t);
    let here = s.place.line.saturating_sub(1);
    let block = sc
        .blocks
        .iter()
        .filter(|b| b.open.line <= here && b.end_line >= here && b.open.line + 3 >= here)
        .filter(|b| {
            let l = &sc.lines[b.open.line as usize];
            t[l.start..l.end].contains("case ")
        })
        .max_by_key(|b| b.open.line);
    let Some(b) = block else { return };
    if let Some(sp) = a.suspect.as_mut() {
        sp.place.line = b.open.line + 1;
        sp.what = "the `case` with no clause for this value".into();
    }
    // The first clause's indentation.
    let clause_indent = sc
        .lines
        .iter()
        .skip(b.open.line as usize + 1)
        .find(|l| !l.no_code)
        .map_or(sc.indent(b.open.line) + 2, |l| l.indent);
    let pattern = literal_pattern(value).unwrap_or_else(|| "other".to_owned());
    let ind = " ".repeat(clause_indent as usize);
    let end_line = sc.lines[b.end_line as usize];
    let at = end_line.start;
    let shown = if pattern == "other" { "other" } else { "value" };
    let new = if pattern == "other" {
        format!("{ind}_other ->\n{ind}  raise ArgumentError, \"unhandled #{{inspect(_other)}}\"\n")
    } else {
        format!(
            "{ind}{pattern} ->\n{ind}  raise ArgumentError, \"unhandled {}\"\n",
            pattern.replace('"', "'")
        )
    };
    let _ = shown;
    a.fixes.push(QuickFix::edit(
        format!(
            "Add a clause for `{}`",
            if pattern == "other" {
                "_other"
            } else {
                &pattern
            }
        ),
        edit(&s.place.file, &t, at..at, new),
        Label::likely("a stub clause for the value that raised; fill in its body"),
        Origin::Runtime,
    ));
    let _ = e;
}

/// A pattern matching exactly this printed value, when it is a plain literal (atoms,
/// numbers, strings, tuples and lists of them).
fn literal_pattern(v: &str) -> Option<String> {
    let v = v.trim();
    let ok = !v.is_empty()
        && v.len() <= 80
        && !v.contains('\n')
        && !v.contains("#")
        && !v.contains('%')
        && !v.contains("...");
    ok.then(|| v.to_owned())
}

fn key_error(a: &mut Analysis, e: &Exception<'_>, src: &dyn Sources) {
    let Some(key) = between(e.message, "key ", " not found") else {
        return;
    };
    let Some(map) = value_after(e.message, " not found in:")
        .or_else(|| value_after(e.message, "not found in:"))
    else {
        return;
    };
    let keys = map_keys(&map);
    if !keys.is_empty() {
        let shown: Vec<&str> = keys.iter().take(12).map(String::as_str).collect();
        a.notes.push(format!(
            "The map has {}{}",
            shown.join(", "),
            if keys.len() > 12 { ", …" } else { "" }
        ));
    }
    a.mismatch = Some((key.to_owned(), map.clone()));
    let bare = key.trim_start_matches(':');
    // Elixir 1.20 names the nearest key itself ("Did you mean: * :holder").
    let named = suggestions(e.message)
        .first()
        .map(|k| k.trim_start_matches(':').to_owned());
    let certain = named.is_some();
    let best = named.or_else(|| nearest(bare, keys.iter().map(|k| k.trim_start_matches(':'))));
    let Some(s) = a.suspect.clone() else { return };
    let Some((t, r)) = read_line(src, &s.place) else {
        return;
    };
    let line = &t[r.clone()];
    if let Some(best) = best {
        for (find, repl) in [
            (format!(".{bare}"), format!(".{best}")),
            (format!(":{bare}"), format!(":{best}")),
            (format!("{bare}:"), format!("{best}:")),
        ] {
            if let Some(x) = line
                .find(&find)
                .filter(|_| line.matches(&find).count() == 1)
            {
                let range = r.start + x..r.start + x + find.len();
                a.fixes.push(QuickFix::edit(
                    format!("Use `{}`", repl.trim_matches(|c| c == '.' || c == ':')),
                    edit(&s.place.file, &t, range, repl.clone()),
                    if certain {
                        Label::certain("the runtime suggested it")
                    } else {
                        Label::likely(format!(
                            "the map has `{best}`, {} edit(s) from `{bare}`",
                            crate::distance(bare, &best)
                        ))
                    },
                    Origin::Runtime,
                ));
                break;
            }
        }
    }
}

/// The keys of an inspected map (`%{name: "Ada", "x" => 1}` → `:name`, `"x"`).
pub fn map_keys(map: &str) -> Vec<String> {
    let flat: String = map.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let inner = match flat.find("%{").or_else(|| flat.find('{')) {
        Some(o) if flat.ends_with('}') => {
            &flat[o + if flat[o..].starts_with("%{") { 2 } else { 1 }..flat.len() - 1]
        }
        _ => return Vec::new(),
    };
    let wrapped = format!("({inner})");
    let Some((parts, _)) = crate::scan::split_args(&wrapped, 0) else {
        return Vec::new();
    };
    parts
        .iter()
        .filter_map(|r| {
            let p = &wrapped[r.clone()];
            if let Some((k, _)) = p.split_once(" => ") {
                return Some(k.trim().to_owned());
            }
            let (k, _) = p.split_once(": ")?;
            (!k.contains(' ') && !k.contains('"')).then(|| format!(":{}", k.trim()))
        })
        .collect()
}

fn undefined_function(a: &mut Analysis, e: &Exception<'_>, src: &dyn Sources) {
    let m = e.message;
    let Some(mfa) = between(m, "function ", " is undefined") else {
        return;
    };
    let (module, rest) = mfa.rsplit_once('.').map_or(("", mfa), |(m, r)| (m, r));
    let (name, arity) = rest
        .rsplit_once('/')
        .map_or((rest, 0), |(n, a)| (n, a.parse().unwrap_or(0)));
    let suspect = a.suspect.clone();
    if m.contains("is not available") {
        if let Some(s) = &suspect
            && let Some((t, r)) = read_line(src, &s.place)
        {
            let call = format!("{module}.{name}/{arity}");
            a.fixes.extend(crate::compiler::module_fixes(
                &s.place.file,
                &t,
                &r,
                None,
                module,
                &call,
                &suggestions(m),
                src,
            ));
        }
        return;
    }
    // The module exists: what it defines under this name.
    let Some(file) = src.module_file(module) else {
        return;
    };
    let Some(text) = src.read(&file) else { return };
    let mut arities: Vec<(usize, bool, u32)> = Vec::new();
    for ar in 0..=12usize {
        for h in clause::heads(&text, name, ar) {
            let private = text[h.range.clone()].starts_with("defp");
            if !arities.iter().any(|(x, p, _)| *x == ar && *p == private) {
                arities.push((ar, private, h.line));
            }
        }
    }
    let public_other: Vec<String> = arities
        .iter()
        .filter(|(ar, p, _)| !*p && *ar != arity)
        .map(|(ar, _, _)| format!("`{name}/{ar}`"))
        .collect();
    if !public_other.is_empty() {
        a.notes
            .push(format!("`{module}` has {}", public_other.join(" and ")));
    }
    if arities.iter().any(|(ar, p, _)| *ar == arity && *p) {
        let edits: Vec<crate::Edit> = clause::heads(&text, name, arity)
            .iter()
            .filter(|h| text[h.range.clone()].starts_with("defp "))
            .map(|h| edit(&file, &text, h.range.start..h.range.start + 5, "def "))
            .collect();
        if !edits.is_empty() {
            a.fixes.push(QuickFix {
                title: format!("Make `{name}/{arity}` public"),
                action: Action::Edit(edits),
                label: Label::certain(format!("`{module}` defines `{name}/{arity}` with `defp`")),
                origin: Origin::Iridis,
            });
        }
    }
    for (ar, p, line) in arities.iter().filter(|(ar, _, _)| *ar != arity) {
        if !*p {
            a.fixes.push(QuickFix {
                title: format!("Go to `{name}/{ar}`"),
                action: Action::Open(Place::new(file.clone(), *line)),
                label: Label::certain("the module defines it"),
                origin: Origin::Iridis,
            });
        }
    }
}

fn protocol(a: &mut Analysis, e: &Exception<'_>, src: &dyn Sources) {
    let m = e.message;
    let value = value_after(m, "Got value:").or_else(|| {
        after(m, " not implemented for ")
            .map(|t| t.split([' ', '.', '\n']).next().unwrap_or("").to_owned())
    });
    let protocol = between(m, "protocol ", " not implemented").unwrap_or("");
    if value.as_deref() != Some("nil") {
        return;
    }
    let Some(s) = a.suspect.clone() else { return };
    let Some((t, r)) = read_line(src, &s.place) else {
        return;
    };
    let line = &t[r.clone()];
    let default = match protocol {
        "Enumerable" => "[]",
        "String.Chars" => "\"\"",
        _ => return,
    };
    // The first argument of an `Enum.`/`for` call, or the interpolated variable.
    let target = match protocol {
        "Enumerable" => line.find("Enum.").and_then(|i| {
            let open = i + line[i..].find('(')?;
            let (args, _) = crate::scan::split_args(line, open)?;
            args.first().cloned()
        }),
        _ => line.find("#{").and_then(|i| {
            let end = i + line[i..].find('}')?;
            Some(i + 2..end)
        }),
    };
    if let Some(sp) = a.suspect.as_mut() {
        sp.what = format!("the call that got `nil` where `{protocol}` needs a value");
    }
    let Some(tr) = target else { return };
    let var = &line[tr.clone()];
    if !var
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        || var.is_empty()
    {
        return;
    }
    let repl = format!("{var} || {default}");
    a.fixes.push(QuickFix::edit(
        format!("Use `{repl}` for nil"),
        edit(
            &s.place.file,
            &t,
            r.start + tr.start..r.start + tr.end,
            repl.clone(),
        ),
        Label::likely(format!(
            "the value was nil; `{var}` is the value this line passes"
        )),
        Origin::Runtime,
    ));
}

fn no_results(a: &mut Analysis, _e: &Exception<'_>, src: &dyn Sources) {
    let Some(s) = a.suspect.clone() else { return };
    let Some((t, r)) = read_line(src, &s.place) else {
        return;
    };
    let line = &t[r.clone()];
    for bang in ["get!(", "get_by!(", "one!("] {
        if let Some(i) = line.find(bang).filter(|_| line.matches(bang).count() == 1) {
            let plain = bang.replace('!', "");
            if let Some(sp) = a.suspect.as_mut() {
                sp.what = format!("the `{}` that found no row", bang.trim_end_matches('('));
                sp.place.col = Some(i as u32 + 1);
            }
            a.fixes.push(QuickFix::edit(
                format!("Use `{}` and handle `nil`", plain.trim_end_matches('(')),
                edit(
                    &s.place.file,
                    &t,
                    r.start + i..r.start + i + bang.len(),
                    plain,
                ),
                Label::likely("the query found no row; `get` returns nil instead of raising"),
                Origin::Runtime,
            ));
            break;
        }
    }
}

fn connection(a: &mut Analysis, e: &Exception<'_>) {
    // "tcp connect (localhost:5432): connection refused - :econnrefused"
    if let Some(hp) = between(e.message, "tcp connect (", ")")
        && let Some((h, p)) = hp.rsplit_once(':')
        && let Ok(p) = p.parse::<u16>()
    {
        a.endpoint = Some((h.to_owned(), p));
        a.notes
            .push(format!("The app could not reach the database at {h}:{p}."));
    }
    a.fixes.push(QuickFix {
        title: "Show the Repo Configuration".into(),
        action: Action::Command(Command::ShowRepoConfig),
        label: Label::certain("the connection was refused"),
        origin: Origin::Iridis,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_on_one_line_or_after_a_blank() {
        assert_eq!(
            value_after(
                "no match of right hand side value: {:error, :enoent}",
                "value:"
            )
            .as_deref(),
            Some("{:error, :enoent}")
        );
        assert_eq!(
            value_after(
                "no match of right hand side value:\n\n    {:error,\n     :enoent}\n",
                "value:"
            )
            .as_deref(),
            Some("{:error,\n :enoent}")
        );
    }

    struct One(&'static str, &'static str);
    impl Sources for One {
        fn read(&self, file: &str) -> Option<std::sync::Arc<str>> {
            (file == self.0).then(|| std::sync::Arc::from(self.1))
        }
    }

    fn frame(file: &str, line: u32, function: &str) -> Frame {
        Frame {
            file: file.into(),
            line,
            function: function.into(),
            project: true,
        }
    }

    const ORDERS: &str =
        "defmodule Shop.Orders do\n  def show(id) do\n    Repo.get!(Order, id)\n  end\nend\n";

    #[test]
    fn ecto_no_results_offers_get_with_nil() {
        let frames = [frame("lib/shop/orders.ex", 3, "Shop.Orders.show/1")];
        let a = analyze(
            &Exception {
                module: "Ecto.NoResultsError",
                message: "expected at least one result but got none in query:\n\nfrom o0 in Shop.Order,\n  where: o0.id == ^7\n",
                frames: &frames,
            },
            &One("lib/shop/orders.ex", ORDERS),
        );
        let s = a.suspect.unwrap();
        assert_eq!(
            (s.place.file.as_str(), s.place.line),
            ("lib/shop/orders.ex", 3)
        );
        assert_eq!(a.fixes[0].title, "Use `get` and handle `nil`");
        let edits = a.fixes[0].edits();
        let out = crate::apply_edits(ORDERS, &edits.iter().collect::<Vec<_>>()).unwrap();
        assert!(out.contains("Repo.get(Order, id)"));
    }

    #[test]
    fn ecto_missing_table_and_refused_connection() {
        let frames = [frame("lib/shop/orders.ex", 3, "Shop.Orders.show/1")];
        let src = One("lib/shop/orders.ex", ORDERS);
        let a = analyze(
            &Exception {
                module: "Postgrex.Error",
                message: "ERROR 42P01 (undefined_table) relation \"orders\" does not exist\n\n    query: SELECT o0.\"id\" FROM \"orders\" AS o0",
                frames: &frames,
            },
            &src,
        );
        assert!(matches!(
            a.fixes[0].action,
            Action::Command(Command::RunMigrations)
        ));
        assert!(a.fixes[0].needs_trust());
        let a = analyze(
            &Exception {
                module: "DBConnection.ConnectionError",
                message: "tcp connect (localhost:5432): connection refused - :econnrefused",
                frames: &frames,
            },
            &src,
        );
        assert_eq!(a.endpoint, Some(("localhost".into(), 5432)));
        assert!(matches!(
            a.fixes[0].action,
            Action::Command(Command::ShowRepoConfig)
        ));
    }

    #[test]
    fn with_clause_shows_the_value() {
        let frames = [frame("lib/shop/orders.ex", 3, "Shop.Orders.show/1")];
        let a = analyze(
            &Exception {
                module: "WithClauseError",
                message: "no with clause matching:\n\n    {:error, :timeout}\n",
                frames: &frames,
            },
            &One("lib/shop/orders.ex", ORDERS),
        );
        assert_eq!(a.mismatch.unwrap().1, "{:error, :timeout}");
    }

    #[test]
    fn keys_and_eq() {
        assert_eq!(map_keys("%{name: \"Ada\", age: 3}"), vec![":name", ":age"]);
        assert_eq!(map_keys("%{\"a\" => 1}"), vec!["\"a\""]);
        assert_eq!(top_level_eq("  {:ok, v} = File.read(p)"), Some(11));
        assert_eq!(top_level_eq("  x == y"), None);
    }
}
