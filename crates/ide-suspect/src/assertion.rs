//! Test failures (ADR 0859): "Use actual value as expected" for `assert actual ==
//! literal`, and the suspect below the test.
//!
//! The fix replaces the literal on the right of `==` in the test's source with the value
//! the code returned (`left`), as ExUnit printed it. It is offered only when the right side
//! is a literal in the source and the left value is one too (no `#PID<…>`, no cut `...`),
//! so the edited test compiles; the preview shows the diff first. Labelled likely: the code
//! may be what is wrong, not the expectation.

use crate::{
    Analysis, Assertion, Frame, Label, Origin, Place, QuickFix, Sources, Suspect, Topic, edit,
    line_range,
};

/// Why "Use Actual Value as Expected" is not offered for a value with a secret.
pub const SECRET_NOTE: &str = "Use Actual Value as Expected is not offered: the value has a \
     secret-named field, which Iridis neither shows nor writes into the test.";

/// Whether an inspected value has a secret-named field (already masked or not).
pub fn holds_secret(value: &str) -> bool {
    value.contains(ide_output::mask::MASK)
        || matches!(
            ide_output::mask::mask_text(value),
            std::borrow::Cow::Owned(_)
        )
}

/// Splits `assert a == b` into the code of `a` and `b`.
pub fn sides(expr: &str) -> Option<(&str, &str)> {
    let e = expr.trim();
    let body = e.strip_prefix("assert ").unwrap_or(e).trim();
    let b = body.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i + 1 < b.len() {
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
            b'=' if depth == 0 && b[i + 1] == b'=' && b.get(i + 2) != Some(&b'=') => {
                let left = body[..i].trim();
                let right = body[i + 2..].trim();
                return (!left.is_empty() && !right.is_empty()).then_some((left, right));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Whether `code` is a literal a test can hold: numbers, strings, atoms, booleans, `nil`,
/// and lists, tuples and maps of them (no variables, calls, `#Name<…>` or `...`).
pub fn is_literal(code: &str) -> bool {
    let c = code.trim();
    if c.is_empty() || c.contains("...") || c.contains("#{") || !in_string_only(c, '#') {
        return false;
    }
    let mut chars = c.chars().peekable();
    let mut in_str = false;
    let mut prev = ' ';
    let mut word = String::new();
    while let Some(ch) = chars.next() {
        if in_str {
            if ch == '\\' {
                chars.next();
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            c if c.is_alphanumeric() || c == '_' || c == '?' || c == '!' => word.push(c),
            _ => {
                if !(word_ok(&word, prev) || ch == ':') {
                    return false;
                }
                word.clear();
                if !ch.is_whitespace() {
                    prev = ch;
                }
                if !matches!(
                    ch,
                    '[' | ']' | '{' | '}' | ',' | ':' | ' ' | '%' | '=' | '>' | '-' | '.' | '\n'
                ) {
                    return false;
                }
            }
        }
    }
    !in_str && word_ok(&word, prev)
}

fn in_string_only(c: &str, ch: char) -> bool {
    let mut in_str = false;
    let mut esc = false;
    for x in c.chars() {
        if esc {
            esc = false;
            continue;
        }
        match x {
            '\\' if in_str => esc = true,
            '"' => in_str = !in_str,
            _ if x == ch && !in_str => return false,
            _ => {}
        }
    }
    true
}

fn word_ok(w: &str, prev: char) -> bool {
    if w.is_empty() {
        return true;
    }
    if w.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return true;
    }
    if prev == ':' {
        return true;
    }
    if matches!(w, "nil" | "true" | "false") {
        return true;
    }
    // A keyword key (`name:`) or a struct/alias name is checked by what follows; accept
    // capitalised aliases (`%Shop.Cart{`) and lowercase keys followed by `:`.
    w.starts_with(|c: char| c.is_uppercase())
}

/// Analyses a failed `==` assertion: the assertion line is the suspect (certain), or the
/// first project frame below the test when the stack has one; and the fix.
pub fn analyze(a: &Assertion<'_>, frames: &[Frame], src: &dyn Sources) -> Analysis {
    let (file, line) = a.at;
    let mut an = Analysis {
        topic: Some(Topic::Assertion),
        suspect: Some(Suspect {
            place: Place::new(file, line),
            label: Label::certain("the assertion that failed"),
            what: "the assertion".into(),
        }),
        ..Analysis::default()
    };
    if let Some(f) = below_test(frames, file) {
        an.suspect = Some(Suspect {
            place: Place::new(f.file.clone(), f.line),
            label: Label::certain("the first frame in your code below the test"),
            what: format!(
                "`{}`, called by the test",
                f.function.split('(').next().unwrap_or("")
            ),
        });
    }
    let Some((_, right)) = sides(a.expr) else {
        return an;
    };
    an.mismatch = Some((a.right.to_owned(), a.left.to_owned()));
    // A value with a secret-named field is shown masked, so the fix would write either the
    // secret into the test or a placeholder that breaks it: it is not offered (ADR 1000).
    if holds_secret(a.left) {
        an.notes.push(SECRET_NOTE.to_owned());
        return an;
    }
    if !is_literal(right) || !is_literal(a.left) {
        return an;
    }
    let Some(text) = src.read(file) else {
        return an;
    };
    // The right side's text, on the assertion's line or the few after it (a long
    // assertion wraps).
    for l in line..line + 6 {
        let Some(r) = line_range(&text, l) else { break };
        let t = &text[r.clone()];
        if let Some(i) = t.find(right).filter(|_| t.matches(right).count() == 1) {
            let new = one_line(a.left);
            an.fixes.push(QuickFix::edit(
                "Use Actual Value as Expected",
                edit(file, &text, r.start + i..r.start + i + right.len(), new),
                Label::likely(
                    "the expectation becomes what the code returned; check the diff first",
                ),
                Origin::Runtime,
            ));
            break;
        }
    }
    an
}

/// The innermost project frame that is not in the test file (the code under test).
pub fn below_test<'a>(frames: &'a [Frame], test_file: &str) -> Option<&'a Frame> {
    let test_at = frames.iter().position(|f| f.file == test_file)?;
    frames[..test_at]
        .iter()
        .find(|f| f.project && f.line > 0 && f.file != test_file && !f.file.starts_with("test/"))
}

fn one_line(v: &str) -> String {
    if !v.contains('\n') {
        return v.trim().to_owned();
    }
    v.lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ")
        .replace("[ ", "[")
        .replace("{ ", "{")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sides_and_literals() {
        assert_eq!(
            sides("assert Demo.add(nil, 1) == :some"),
            Some(("Demo.add(nil, 1)", ":some"))
        );
        assert!(is_literal(":some"));
        assert!(is_literal("%{name: \"Ada\", n: [1, 2.5, -3]}"));
        assert!(is_literal("{:ok, \"a#b\"}"));
        assert!(!is_literal("x"));
        assert!(!is_literal("#PID<0.1.0>"));
        assert!(!is_literal("[1, 2, ...]"));
        assert!(!is_literal("Foo.bar()"));
    }

    #[test]
    fn replaces_the_expected_literal() {
        struct S;
        impl Sources for S {
            fn read(&self, _: &str) -> Option<std::sync::Arc<str>> {
                Some("  test \"eq\" do\n    assert Demo.add(nil, 1) == :some\n  end\n".into())
            }
        }
        let a = Assertion {
            expr: "assert Demo.add(nil, 1) == :some",
            left: ":none",
            right: ":some",
            at: ("test/demo_test.exs", 2),
        };
        let an = analyze(&a, &[], &S);
        let t = S.read("").unwrap();
        let e: Vec<_> = an.fixes[0].edits().iter().collect();
        assert!(crate::apply_edits(&t, &e).unwrap().contains("== :none"));
    }

    #[test]
    fn a_value_with_a_secret_is_not_written_into_the_test() {
        struct S;
        impl Sources for S {
            fn read(&self, _: &str) -> Option<std::sync::Arc<str>> {
                Some("  test \"eq\" do\n    assert Demo.user() == %{name: \"A\"}\n  end\n".into())
            }
        }
        for left in [
            "%{name: \"A\", password: \"hunter2\"}",
            "%{name: \"A\", password: **masked**}",
        ] {
            let a = Assertion {
                expr: "assert Demo.user() == %{name: \"A\"}",
                left,
                right: "%{name: \"A\"}",
                at: ("test/demo_test.exs", 2),
            };
            let an = analyze(&a, &[], &S);
            assert!(an.fixes.is_empty(), "{left}: {:?}", an.fixes);
            assert_eq!(an.notes, vec![SECRET_NOTE.to_owned()]);
        }
        assert!(!holds_secret("%{name: \"A\"}"));
    }
}
