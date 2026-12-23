//! `/` and `?` patterns: Vim's "magic" regular expressions translated to the `regex`
//! crate's syntax (ADR 0677), and searching the rope with them.
//!
//! Supported: `.` `*` `[]` `^` `$`, `\<` `\>` (word boundaries), `\(` `\)` `\|` `\+` `\=`
//! `\?` `\{n,m}`, the classes `\s \S \d \D \w \W \a \l \u \x`, `\c`/`\C` (case), and `\v`
//! (very magic: the rest is taken as `regex` syntax). Anything else after a backslash is
//! the character itself. `ignorecase` with `smartcase` (on by default, as in LazyVim):
//! a pattern with an upper case letter is case sensitive.

use std::ops::Range;

use ide_doc::Rope;
use regex::Regex;

/// A compiled search pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub regex: Regex,
}

/// Case rules for searching.
#[derive(Clone, Copy, Debug)]
pub struct CaseRules {
    pub ignorecase: bool,
    pub smartcase: bool,
}

/// Translates a Vim pattern to `regex` syntax; also says whether `\c` or `\C` was given.
pub fn translate(p: &str) -> (String, Option<bool>) {
    let mut out = String::with_capacity(p.len() + 8);
    let mut case: Option<bool> = None;
    let mut chars = p.chars().peekable();
    let mut very_magic = false;
    let mut in_class = false;
    while let Some(c) = chars.next() {
        if very_magic {
            if c == '\\' {
                match chars.next() {
                    Some('c') => case = Some(true),
                    Some('C') => case = Some(false),
                    Some('<') | Some('>') => out.push_str("\\b"),
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push_str("\\\\"),
                }
            } else if c == '<' || c == '>' {
                out.push_str("\\b");
            } else if c == '=' {
                out.push('?');
            } else {
                out.push(c);
            }
            continue;
        }
        if in_class {
            if c == ']' {
                in_class = false;
            }
            if c == '\\' {
                match chars.next() {
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push_str("\\\\"),
                }
                continue;
            }
            out.push(c);
            continue;
        }
        match c {
            '\\' => match chars.next() {
                Some('v') => very_magic = true,
                Some('c') => case = Some(true),
                Some('C') => case = Some(false),
                Some('<') | Some('>') => out.push_str("\\b"),
                Some('(') => out.push('('),
                Some(')') => out.push(')'),
                Some('|') => out.push('|'),
                Some('+') => out.push('+'),
                Some('=') | Some('?') => out.push('?'),
                Some('{') => {
                    out.push('{');
                    for n in chars.by_ref() {
                        if n == '}' {
                            break;
                        }
                        if n != '\\' {
                            out.push(n);
                        }
                    }
                    out.push('}');
                }
                Some(n @ ('s' | 'S' | 'd' | 'D' | 'w' | 'W' | 'n' | 't' | 'b')) => {
                    out.push('\\');
                    out.push(n);
                }
                Some('a') => out.push_str("[A-Za-z]"),
                Some('l') => out.push_str("[a-z]"),
                Some('u') => out.push_str("[A-Z]"),
                Some('x') => out.push_str("[0-9A-Fa-f]"),
                Some(n) => push_literal(&mut out, n),
                None => out.push_str("\\\\"),
            },
            '[' => {
                in_class = true;
                out.push('[');
                if chars.peek() == Some(&']') {
                    out.push_str("\\]");
                    chars.next();
                }
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '~' => out.push('~'),
            _ => out.push(c),
        }
    }
    if in_class {
        out.push(']');
    }
    (out, case)
}

fn push_literal(out: &mut String, c: char) {
    if regex_syntax_meta(c) {
        out.push('\\');
    }
    out.push(c);
}

fn regex_syntax_meta(c: char) -> bool {
    matches!(
        c,
        '\\' | '.'
            | '+'
            | '*'
            | '?'
            | '('
            | ')'
            | '|'
            | '['
            | ']'
            | '{'
            | '}'
            | '^'
            | '$'
            | '#'
            | '&'
            | '-'
            | '~'
    )
}

/// Compiles a Vim pattern with the case rules. `None` for an empty or invalid one.
pub fn compile(p: &str, rules: CaseRules) -> Option<Pattern> {
    if p.is_empty() {
        return None;
    }
    let (re, case) = translate(p);
    let insensitive = match case {
        Some(i) => i,
        None => rules.ignorecase && !(rules.smartcase && p.chars().any(char::is_uppercase)),
    };
    let src = if insensitive {
        format!("(?im){re}")
    } else {
        format!("(?m){re}")
    };
    Regex::new(&src).ok().map(|regex| Pattern { regex })
}

/// The rope as one string (no copy when it is a single chunk).
pub fn flat(rope: &Rope) -> std::borrow::Cow<'_, str> {
    match rope.as_str() {
        Some(s) => std::borrow::Cow::Borrowed(s),
        None => {
            let mut s = String::with_capacity(rope.len());
            for c in rope.chunks() {
                s.push_str(c);
            }
            std::borrow::Cow::Owned(s)
        }
    }
}

/// The next match strictly after `from` (backwards: strictly before), wrapping around the
/// end when `wrap`. Returns the match and whether the search wrapped.
pub fn find(
    hay: &str,
    pat: &Pattern,
    from: usize,
    back: bool,
    wrap: bool,
) -> Option<(Range<usize>, bool)> {
    if !back {
        let start = next_boundary(hay, from);
        if start <= hay.len()
            && let Some(m) = pat.regex.find_at(hay, start)
        {
            return Some((m.range(), false));
        }
        if wrap && let Some(m) = pat.regex.find(hay) {
            return Some((m.range(), true));
        }
        return None;
    }
    let mut last: Option<Range<usize>> = None;
    for m in pat.regex.find_iter(hay) {
        if m.start() >= from {
            break;
        }
        last = Some(m.range());
    }
    if let Some(r) = last {
        return Some((r, false));
    }
    if wrap {
        return pat.regex.find_iter(hay).last().map(|m| (m.range(), true));
    }
    None
}

fn next_boundary(s: &str, b: usize) -> usize {
    if b >= s.len() {
        return s.len() + 1;
    }
    let mut n = b + 1;
    while n < s.len() && !s.is_char_boundary(n) {
        n += 1;
    }
    n
}

/// Every match in `range` (for highlighting), at most `cap`.
pub fn matches_in(hay: &str, pat: &Pattern, range: Range<usize>, cap: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let end = range.end.min(hay.len());
    let mut at = range.start.min(end);
    while at <= end && out.len() < cap {
        let Some(m) = pat.regex.find_at(hay, at) else {
            break;
        };
        if m.start() >= end {
            break;
        }
        if m.is_empty() {
            at = next_boundary(hay, m.start());
            continue;
        }
        out.push(m.range());
        at = m.end();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{CaseRules, compile, find, translate};

    const RULES: CaseRules = CaseRules {
        ignorecase: true,
        smartcase: true,
    };

    #[test]
    fn translates_magic_patterns() {
        assert_eq!(translate(r"\<foo\>").0, r"\bfoo\b");
        assert_eq!(translate(r"a\(b\|c\)\+").0, "a(b|c)+");
        assert_eq!(translate("f(x)").0, r"f\(x\)");
        assert_eq!(translate(r"x\{2,3}").0, "x{2,3}");
        assert_eq!(translate(r"\v(a|b)+").0, "(a|b)+");
        assert_eq!(translate(r"|>").0, r"\|>");
        assert_eq!(translate(r"\cFoo").1, Some(true));
    }

    #[test]
    fn smartcase_and_wrap() {
        let p = compile("foo", RULES).unwrap();
        assert!(p.regex.is_match("FOO"));
        let p = compile("Foo", RULES).unwrap();
        assert!(!p.regex.is_match("foo"));
        let hay = "foo bar foo";
        let p = compile("foo", RULES).unwrap();
        assert_eq!(find(hay, &p, 0, false, true), Some((8..11, false)));
        assert_eq!(find(hay, &p, 8, false, true), Some((0..3, true)));
        assert_eq!(find(hay, &p, 8, true, true), Some((0..3, false)));
        assert_eq!(find(hay, &p, 0, true, true), Some((8..11, true)));
        assert!(compile("a\\(", RULES).is_none());
    }
}
