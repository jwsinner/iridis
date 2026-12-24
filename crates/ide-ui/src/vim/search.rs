//! `/` and `?` patterns: Vim's "magic" regular expressions translated to the `regex`
//! crate's syntax (ADR 0677), and searching the rope with them.
//!
//! Supported: `.` `*` `[]` `^` `$`, `\<` `\>` (word boundaries), `\(` `\)` `\|` `\+` `\=`
//! `\?` `\{n,m}`, the classes `\s \S \d \D \w \W \a \l \u \x`, `\c`/`\C` (case), and `\v`
//! (very magic: the rest is taken as `regex` syntax). Anything else after a backslash is
//! the character itself. `ignorecase` with `smartcase` (on by default, as in LazyVim):
//! a pattern with an upper case letter is case sensitive.
//!
//! In Elixir `?` and `!` are word characters (`valid?`, `save!`), which `regex`'s `\b`
//! does not know. With such extra word characters `\<` and `\>` become empty named groups,
//! and a match counts only when each group sits on a real word edge (ADR 1139, VIM-20).

use std::ops::Range;

use ide_doc::Rope;
use regex::Regex;

/// A compiled search pattern.
#[derive(Clone, Debug)]
pub struct Pattern {
    pub regex: Regex,
    /// The groups standing for `\<` (true) and `\>` (false), checked against `extra`.
    edges: Vec<(usize, bool)>,
    extra: &'static str,
}

/// The name prefix of the groups that mark `\<` and `\>`.
const EDGE_GROUP: &str = "vimedge";

impl Pattern {
    /// The first match starting at or after `at`.
    pub fn find_at(&self, hay: &str, mut at: usize) -> Option<Range<usize>> {
        if at > hay.len() {
            return None;
        }
        if self.edges.is_empty() {
            return self.regex.find_at(hay, at).map(|m| m.range());
        }
        loop {
            let caps = self.regex.captures_at(hay, at)?;
            let m = caps.get(0)?;
            if self.on_edges(hay, &caps) {
                return Some(m.range());
            }
            at = next_boundary(hay, m.start());
            if at > hay.len() {
                return None;
            }
        }
    }

    /// The matches from the start, one after another (none overlapping).
    pub fn iter<'a>(&'a self, hay: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
        let mut at = 0;
        std::iter::from_fn(move || {
            let r = self.find_at(hay, at)?;
            at = if r.is_empty() {
                next_boundary(hay, r.end)
            } else {
                r.end
            };
            Some(r)
        })
    }

    fn on_edges(&self, hay: &str, caps: &regex::Captures<'_>) -> bool {
        let word = |c: char| c.is_alphanumeric() || c == '_' || self.extra.contains(c);
        self.edges.iter().all(|&(i, start)| {
            // A group in an alternative that did not match says nothing.
            let Some(g) = caps.get(i) else {
                return true;
            };
            let before = hay[..g.start()].chars().next_back().is_some_and(word);
            let after = hay[g.start()..].chars().next().is_some_and(word);
            if start {
                !before && after
            } else {
                before && !after
            }
        })
    }
}

/// Case rules for searching.
#[derive(Clone, Copy, Debug)]
pub struct CaseRules {
    pub ignorecase: bool,
    pub smartcase: bool,
}

/// Translates a Vim pattern to `regex` syntax; also says whether `\c` or `\C` was given.
#[cfg(test)]
pub fn translate(p: &str) -> (String, Option<bool>) {
    translate_with(p, false)
}

/// [`translate`], with `\<` and `\>` as named groups when `edges` (see the module notes).
fn translate_with(p: &str, edges: bool) -> (String, Option<bool>) {
    let mut out = String::with_capacity(p.len() + 8);
    let mut groups = 0;
    let mut edge = |out: &mut String, start: bool| {
        if edges {
            let side = if start { 's' } else { 'e' };
            out.push_str(&format!("(?P<{EDGE_GROUP}{side}{groups}>)"));
            groups += 1;
        } else {
            out.push_str("\\b");
        }
    };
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
                    Some(e @ ('<' | '>')) => edge(&mut out, e == '<'),
                    // The classes `regex` lacks (`\a` there is the bell character).
                    Some('a') => out.push_str("[A-Za-z]"),
                    Some('l') => out.push_str("[a-z]"),
                    Some('u') => out.push_str("[A-Z]"),
                    Some('x') => out.push_str("[0-9A-Fa-f]"),
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push_str("\\\\"),
                }
            } else if c == '<' || c == '>' {
                edge(&mut out, c == '<');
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
                Some(e @ ('<' | '>')) => edge(&mut out, e == '<'),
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
    compile_in(p, rules, "")
}

/// [`compile`] where `extra` are word characters beyond letters, digits and `_` (Elixir's
/// `?!`) for `\<` and `\>`. Not for `:s`: its groups would shift `\1`.
pub fn compile_in(p: &str, rules: CaseRules, extra: &'static str) -> Option<Pattern> {
    if p.is_empty() {
        return None;
    }
    let (re, case) = translate_with(p, !extra.is_empty());
    let insensitive = match case {
        Some(i) => i,
        None => rules.ignorecase && !(rules.smartcase && p.chars().any(char::is_uppercase)),
    };
    let src = if insensitive {
        format!("(?im){re}")
    } else {
        format!("(?m){re}")
    };
    let regex = Regex::new(&src).ok()?;
    let edges = regex
        .capture_names()
        .enumerate()
        .filter_map(|(i, n)| {
            let rest = n?.strip_prefix(EDGE_GROUP)?;
            Some((i, rest.starts_with('s')))
        })
        .collect();
    Some(Pattern {
        regex,
        edges,
        extra,
    })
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
        if let Some(m) = pat.find_at(hay, start) {
            return Some((m, false));
        }
        if wrap && let Some(m) = pat.find_at(hay, 0) {
            return Some((m, true));
        }
        return None;
    }
    let mut last: Option<Range<usize>> = None;
    for m in pat.iter(hay) {
        if m.start >= from {
            break;
        }
        last = Some(m);
    }
    if let Some(r) = last {
        return Some((r, false));
    }
    if wrap {
        return pat.iter(hay).last().map(|m| (m, true));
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
        let Some(m) = pat.find_at(hay, at) else {
            break;
        };
        if m.start >= end {
            break;
        }
        if m.is_empty() {
            at = next_boundary(hay, m.start);
            continue;
        }
        at = m.end;
        out.push(m);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{CaseRules, compile, compile_in, find, matches_in, translate};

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

    /// `:help /\<`: a word edge, with Elixir's `?` and `!` as word characters.
    #[test]
    fn word_edges_with_elixir_names() {
        let hay = "valid? valid x valid? save! save";
        let p = compile_in(r"\<valid?\>", RULES, "?!").unwrap();
        assert_eq!(matches_in(hay, &p, 0..hay.len(), 9), vec![0..6, 15..21]);
        let p = compile_in(r"\<valid\>", RULES, "?!").unwrap();
        assert_eq!(matches_in(hay, &p, 0..hay.len(), 9), vec![7..12]);
        let p = compile_in(r"\<save\>", RULES, "?!").unwrap();
        assert_eq!(find(hay, &p, 0, false, true), Some((28..32, false)));
        // Without extra word characters the edges stay `regex`'s `\b`.
        let p = compile(r"\<valid\>", RULES).unwrap();
        assert_eq!(
            matches_in(hay, &p, 0..hay.len(), 9),
            vec![0..5, 7..12, 15..20]
        );
        // Very magic classes `regex` lacks.
        assert_eq!(translate(r"\v(\a)(\x)").0, "([A-Za-z])([0-9A-Fa-f])");
    }
}
