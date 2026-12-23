//! O-01's entries as O-02's reports (ADR 0807's extension points): a compile diagnostic, an
//! exception or crash (with its frames), or an ExUnit failure block, read from the entry's
//! structure and its raw lines. Nothing in `ide-output` changes.

use ide_output::frames::Side;
use ide_output::{Entry, Kind, Output};

use crate::{
    Analysis, Assertion, Diagnostic, Exception, Frame, Sources, assertion, compiler, runtime,
};

/// The frames of an entry's own stack (not a crash card's client stack).
pub fn frames(e: &Entry) -> Vec<Frame> {
    e.frames
        .iter()
        .filter(|f| f.stack == 0)
        .map(|f| Frame {
            file: f.frame.file.clone().unwrap_or_default(),
            line: f.frame.line.unwrap_or(0),
            function: f.frame.function.clone(),
            project: f.side == Side::Project,
        })
        .collect()
}

/// A diagnostic's message without the code snippet and its `error:`/`warning:` prefix.
pub fn diagnostic_message(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for l in text.lines() {
        let t = l.trim();
        if t.contains('│')
            || t.starts_with("└─")
            || t.starts_with("┌─")
            || t.starts_with('(') && t.contains(") lib/")
        {
            continue;
        }
        let t = if out.is_empty() {
            t.strip_prefix("warning: ")
                .or_else(|| t.strip_prefix("error: "))
                .unwrap_or(t)
        } else {
            t
        };
        out.push(t);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// The location a diagnostic block prints (`└─ lib/x.ex:4:4`, `token missing on
/// lib/x.ex:57:4:`, `(CompileError) lib/x.ex:12:`).
pub fn diagnostic_location(text: &str) -> Option<(String, u32, Option<u32>)> {
    let parse = |s: &str| -> Option<(String, u32, Option<u32>)> {
        let s = s.trim().trim_end_matches(':');
        let s = s.split(": ").next().unwrap_or(s);
        let mut parts = s.rsplitn(3, ':');
        let a = parts.next()?;
        let b = parts.next()?;
        match parts.next() {
            Some(file) if b.parse::<u32>().is_ok() && a.parse::<u32>().is_ok() => {
                Some((file.to_owned(), b.parse().ok()?, a.parse().ok()))
            }
            _ => {
                let file = s.rsplit_once(':')?.0;
                Some((file.to_owned(), a.parse().ok()?, None))
            }
        }
    };
    for l in text.lines() {
        if let Some(rest) = l.trim().strip_prefix("└─ ") {
            let loc = rest.split(": ").next().unwrap_or(rest);
            if let Some(x) = parse(loc) {
                return Some(x);
            }
        }
    }
    for marker in [" token missing on ", " invalid syntax found on ", "Error) "] {
        if let Some(i) = text.find(marker) {
            let rest = &text[i + marker.len()..];
            let first = rest.lines().next().unwrap_or("");
            let loc = first.split_whitespace().next().unwrap_or("");
            if loc.contains(".ex")
                && let Some(x) = parse(loc)
            {
                return Some(x);
            }
        }
    }
    None
}

/// The exception of an entry: the module, the message (all lines up to the stack), and,
/// for an exit that wraps one (`** (EXIT) an exception was raised:`), the inner one.
fn exception_of(text: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let mut start = None;
    for (i, l) in lines.iter().enumerate() {
        let t = l.trim_start();
        if let Some(rest) = t.strip_prefix("** (")
            && let Some((m, msg)) = rest.split_once(") ")
        {
            if m == "exit" || m == "EXIT" {
                // Keep looking for the wrapped exception.
                if start.is_none() {
                    start = Some((i, m.to_owned(), msg.to_owned()));
                }
                continue;
            }
            start = Some((i, m.to_owned(), msg.to_owned()));
            break;
        }
    }
    let (i, module, first) = start?;
    let base = lines[i].len() - lines[i].trim_start().len();
    let mut msg = vec![first];
    for l in &lines[i + 1..] {
        if ide_output::frames::parse(l).is_some() && !l.trim().is_empty() {
            break;
        }
        let t = l.trim_start();
        if t.starts_with("code:") || t.starts_with("stacktrace:") {
            break;
        }
        msg.push(l.get(base.min(l.len())..).unwrap_or(l).to_owned());
    }
    while msg.last().is_some_and(|l| l.trim().is_empty()) {
        msg.pop();
    }
    Some((module, msg.join("\n")))
}

/// Analyses an entry: a compile diagnostic, an exception or crash, or a test failure.
/// `None` for anything else.
pub fn analyze(out: &Output, e: &Entry, src: &dyn Sources) -> Option<Analysis> {
    analyze_text(&out.entry_text(e), e, src)
}

/// [`analyze`] with the entry's text already taken (the UI copies the entry and its text
/// under the readable model's lock, then analyses on a worker).
pub fn analyze_text(text: &str, e: &Entry, src: &dyn Sources) -> Option<Analysis> {
    let text = text.to_owned();
    // Mix could not compile a dependency (ADR 1001): its own diagnostics point into
    // `deps/`, which is not the project's to fix; rebuilding the dependency is.
    if let Some(dep) = ide_mix::deps_build::failed_dependency(&text) {
        return Some(dependency_failed(&dep));
    }
    let err = e.error();
    let diagnostic = err.is_some_and(|x| x.diagnostic) || e.kind == Kind::Compile;
    if diagnostic {
        let message = diagnostic_message(&text);
        let loc = err
            .and_then(|x| x.location.clone())
            .or_else(|| diagnostic_location(&text));
        let (file, line, col) = loc.unwrap_or_default();
        return Some(compiler::analyze(
            &Diagnostic {
                message: &message,
                file: &file,
                line,
                col,
            },
            src,
        ));
    }
    let frames = frames(e);
    if e.kind == Kind::TestFailure {
        return Some(test_failure(&text, &frames, src));
    }
    let (module, message) =
        exception_of(&text).or_else(|| err.map(|x| (x.module.clone(), x.message.clone())))?;
    Some(runtime::analyze(
        &Exception {
            module: &module,
            message: &message,
            frames: &frames,
        },
        src,
    ))
}

/// "could not compile dependency :x": the rebuild, in Mix's own words (certain: Mix named
/// the dependency).
pub fn dependency_failed(dep: &str) -> Analysis {
    use ide_mix::deps_build::{BuildState, explain};
    Analysis {
        notes: vec![explain(dep, &BuildState::Unknown)],
        fixes: vec![crate::QuickFix {
            title: format!("Rebuild `{dep}`"),
            action: crate::Action::Command(crate::Command::RebuildDependency {
                dep: dep.to_owned(),
            }),
            label: crate::Label::certain(format!("Mix could not compile `{dep}`")),
            origin: crate::Origin::Runtime,
        }],
        ..Analysis::default()
    }
}

/// An ExUnit failure block (`  1) test … (Mod)`, `test/x_test.exs:3`, the error or the
/// assertion's `code:`/`left:`/`right:`, `stacktrace:`).
pub fn test_failure(text: &str, frames: &[Frame], src: &dyn Sources) -> Analysis {
    let field = |k: &str| {
        text.lines()
            .map(str::trim)
            .find_map(|l| l.strip_prefix(k).map(str::trim))
    };
    let (code, left, right) = (field("code:"), field("left:"), field("right:"));
    if let (Some(code), Some(left), Some(right)) = (code, left, right)
        && text.contains("Assertion with == failed")
    {
        // The assertion's line: the test file's frame.
        let at = frames
            .iter()
            .find(|f| f.file.starts_with("test/") || f.file.ends_with("_test.exs"))
            .map(|f| (f.file.as_str(), f.line));
        if let Some(at) = at {
            return assertion::analyze(
                &Assertion {
                    expr: code,
                    left,
                    right,
                    at,
                },
                frames,
                src,
            );
        }
    }
    match exception_of(text) {
        Some((module, message)) => {
            let mut a = runtime::analyze(
                &Exception {
                    module: &module,
                    message: &message,
                    frames,
                },
                src,
            );
            // Go to Suspect from a test goes below the test when the stack has a frame
            // there (the runtime's first project frame already is).
            if module != "FunctionClauseError"
                && let Some(test) = frames.iter().find(|f| f.file.ends_with("_test.exs"))
                && let Some(f) = assertion::below_test(frames, &test.file)
                && let Some(s) = a.suspect.as_mut()
                && s.place.file.ends_with("_test.exs")
            {
                s.place = crate::Place::new(f.file.clone(), f.line);
            }
            a
        }
        None => Analysis::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_blocks() {
        let t = "    warning: variable \"started_at\" is unused (if the variable is not meant to be used, prefix it with an underscore)\n    │\n 12 │     started_at = 1\n    │     ~~~~~~~~~~\n    │\n    └─ lib/shop/reports.ex:12:5: Shop.Reports.run/0\n";
        assert!(diagnostic_message(t).starts_with("variable \"started_at\" is unused"));
        assert_eq!(
            diagnostic_location(t),
            Some(("lib/shop/reports.ex".into(), 12, Some(5)))
        );
        let t = "** (TokenMissingError) token missing on lib/shop/catalog.ex:57:4:\n    error: missing terminator: end\n";
        assert_eq!(
            diagnostic_location(t),
            Some(("lib/shop/catalog.ex".into(), 57, Some(4)))
        );
    }

    #[test]
    fn a_dependency_mix_could_not_compile_is_rebuilt() {
        let a = dependency_failed("erlex");
        assert_eq!(a.fixes[0].title, "Rebuild `erlex`");
        assert!(a.fixes[0].needs_trust());
        assert_eq!(
            a.fixes[0].action,
            crate::Action::Command(crate::Command::RebuildDependency {
                dep: "erlex".into()
            })
        );
    }

    #[test]
    fn wrapped_exceptions() {
        let t = "05:41:46.759 [error] ** (exit) exited in: GenServer.call(Shop.Cart, {:remove_item, \"SKU\"}, 5000)\n    ** (EXIT) an exception was raised:\n        ** (MatchError) no match of right hand side value:\n\n            nil\n\n            (shop 0.1.0) lib/shop/cart.ex:40: Shop.Cart.handle_call/3\n";
        let (m, msg) = exception_of(t).unwrap();
        assert_eq!(m, "MatchError");
        assert!(msg.contains("\n    nil"), "{msg:?}");
    }
}
