//! Search queries: literal or regex, case options, whole word, line-oriented matching.

use std::fmt;

use regex::bytes::{Regex, RegexBuilder};

/// Case sensitivity of a query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Case {
    /// Exact case.
    Sensitive,
    /// Ignore case (Unicode simple case folding).
    Insensitive,
    /// Ignore case unless the pattern contains an uppercase letter (ripgrep's `-S`; escape
    /// sequences such as `\W` do not count).
    #[default]
    Smart,
}

/// What to search for. Build with [`SearchQuery::literal`] or [`SearchQuery::regex`] and the
/// option methods, then [`compile`](Self::compile) once per search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    /// The pattern as typed.
    pub pattern: String,
    /// Interpret `pattern` as a regular expression (Rust `regex` syntax, ripgrep's default
    /// dialect); otherwise it is a literal string.
    pub is_regex: bool,
    /// Case sensitivity.
    pub case: Case,
    /// Only matches that start and end at word boundaries.
    pub whole_word: bool,
    /// Let matches span lines. Off (the default), search is line-oriented like ripgrep: no
    /// match contains a line break.
    pub multiline: bool,
}

impl SearchQuery {
    /// A literal (fixed-string) query with smart case.
    pub fn literal(pattern: impl Into<String>) -> Self {
        SearchQuery {
            pattern: pattern.into(),
            is_regex: false,
            case: Case::Smart,
            whole_word: false,
            multiline: false,
        }
    }

    /// A regex query with smart case.
    pub fn regex(pattern: impl Into<String>) -> Self {
        SearchQuery {
            is_regex: true,
            ..Self::literal(pattern)
        }
    }

    /// Sets the case sensitivity.
    pub fn case(mut self, case: Case) -> Self {
        self.case = case;
        self
    }

    /// Sets whole-word matching.
    pub fn whole_word(mut self, on: bool) -> Self {
        self.whole_word = on;
        self
    }

    /// Sets multi-line matching.
    pub fn multiline(mut self, on: bool) -> Self {
        self.multiline = on;
        self
    }

    /// Compiles the query.
    pub fn compile(&self) -> Result<CompiledQuery, QueryError> {
        if self.pattern.is_empty() {
            return Err(QueryError::Empty);
        }
        let mut p = String::with_capacity(self.pattern.len() + 16);
        let body = if self.is_regex {
            self.pattern.clone()
        } else {
            regex::escape(&self.pattern)
        };
        if self.whole_word {
            // A literal starting or ending with punctuation gets no boundary on that side
            // (`\b` before `@` would demand a word character in front of it).
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let (lead, trail) = if self.is_regex {
                (true, true)
            } else {
                (
                    word(self.pattern.chars().next()),
                    word(self.pattern.chars().last()),
                )
            };
            if lead {
                p.push_str(r"\b");
            }
            p.push_str("(?:");
            p.push_str(&body);
            p.push(')');
            if trail {
                p.push_str(r"\b");
            }
        } else {
            p.push_str(&body);
        }
        let insensitive = match self.case {
            Case::Sensitive => false,
            Case::Insensitive => true,
            Case::Smart => !has_uppercase(&self.pattern, self.is_regex),
        };
        let re = RegexBuilder::new(&p)
            .case_insensitive(insensitive)
            .multi_line(true)
            .crlf(true)
            .size_limit(64 << 20)
            .build()
            .map_err(|e| QueryError::Regex(e.to_string()))?;
        Ok(CompiledQuery {
            re,
            multiline: self.multiline,
            literal: !self.is_regex,
        })
    }
}

fn has_uppercase(p: &str, is_regex: bool) -> bool {
    let mut escaped = false;
    for c in p.chars() {
        if is_regex && escaped {
            escaped = false;
            continue;
        }
        if is_regex && c == '\\' {
            escaped = true;
            continue;
        }
        if c.is_uppercase() {
            return true;
        }
    }
    false
}

/// Why a query does not compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryError {
    /// The pattern is empty.
    Empty,
    /// The regex is invalid; the message is the regex crate's (multi-line, with a caret).
    Regex(String),
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryError::Empty => f.write_str("empty search pattern"),
            QueryError::Regex(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for QueryError {}

/// A compiled query; cheap to share between threads (`&CompiledQuery` is `Sync`).
#[derive(Clone, Debug)]
pub struct CompiledQuery {
    pub(crate) re: Regex,
    pub(crate) multiline: bool,
    pub(crate) literal: bool,
}

impl CompiledQuery {
    /// Calls `f(start, end, hay_end)` for every match in `hay`, in order. Unless the query is
    /// multi-line, a match never contains `\n`: a candidate match that would cross a line is
    /// re-run inside its first line (`hay[..hay_end]`), so callers can reproduce it with
    /// `re.captures_at(&hay[..hay_end], start)`. At most one empty match per line.
    /// `f` returns `false` to stop.
    pub(crate) fn for_each_match(
        &self,
        hay: &[u8],
        mut f: impl FnMut(usize, usize, usize) -> bool,
    ) {
        let mut pos = 0;
        let mut last_emit: Option<usize> = None;
        while pos <= hay.len() {
            let Some(m) = self.re.find_at(hay, pos) else {
                break;
            };
            let (mut s, mut e, mut end) = (m.start(), m.end(), hay.len());
            if !self.multiline && memchr::memchr(b'\n', &hay[s..e]).is_some() {
                let le = memchr::memchr(b'\n', &hay[s..]).map_or(hay.len(), |p| s + p);
                match self.re.find_at(&hay[..le], s) {
                    Some(m2) => {
                        (s, e, end) = (m2.start(), m2.end(), le);
                    }
                    None => {
                        pos = le + 1;
                        continue;
                    }
                }
            }
            if s == e {
                pos = e + 1;
                // An empty match on a line that already has a match adds nothing.
                if last_emit.is_some_and(|p| memchr::memchr(b'\n', &hay[p..s]).is_none()) {
                    continue;
                }
            } else {
                pos = e;
            }
            last_emit = Some(s);
            if !f(s, e, end) {
                break;
            }
        }
    }

    /// Writes the replacement for the match at `start..end` of `hay[..hay_end]` into `out`:
    /// `$1`, `${name}` expanded for regex queries, `template` verbatim for literal ones.
    pub(crate) fn expand(
        &self,
        hay: &[u8],
        hay_end: usize,
        start: usize,
        template: &[u8],
        out: &mut Vec<u8>,
    ) {
        if self.literal {
            out.extend_from_slice(template);
        } else if let Some(c) = self.re.captures_at(&hay[..hay_end], start) {
            c.expand(template, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(q: &SearchQuery, hay: &str) -> Vec<(usize, usize)> {
        let c = q.compile().unwrap();
        let mut v = Vec::new();
        c.for_each_match(hay.as_bytes(), |s, e, _| {
            v.push((s, e));
            true
        });
        v
    }

    #[test]
    fn literal_case_and_word() {
        let h = "Foo foo FOO food";
        assert_eq!(all(&SearchQuery::literal("foo"), h).len(), 4);
        assert_eq!(all(&SearchQuery::literal("Foo"), h), [(0, 3)]);
        assert_eq!(
            all(&SearchQuery::literal("foo").case(Case::Sensitive), h),
            [(4, 7), (12, 15)]
        );
        assert_eq!(
            all(&SearchQuery::literal("foo").whole_word(true), h).len(),
            3
        );
        assert_eq!(all(&SearchQuery::literal("a.b"), "a.b axb"), [(0, 3)]);
        assert_eq!(
            all(&SearchQuery::literal("@doc").whole_word(true), "@doc x"),
            [(0, 4)]
        );
    }

    #[test]
    fn regex_lines_and_smart_case() {
        assert_eq!(all(&SearchQuery::regex(r"\w+"), "ab\ncd"), [(0, 2), (3, 5)]);
        // `\s+` would cross the line break; line-oriented search keeps it on one line.
        assert_eq!(all(&SearchQuery::regex(r"b\s+c"), "ab\ncd"), []);
        assert_eq!(
            all(&SearchQuery::regex(r"b\s+c").multiline(true), "ab\ncd"),
            [(1, 4)]
        );
        assert_eq!(all(&SearchQuery::regex(r"\s+x"), "a \n x"), [(3, 5)]);
        assert_eq!(all(&SearchQuery::regex("^d"), "ab\r\ndc"), [(4, 5)]);
        assert_eq!(all(&SearchQuery::regex("b$"), "ab\r\ndc"), [(1, 2)]);
        // Smart case: `\W` is not an uppercase letter.
        assert_eq!(all(&SearchQuery::regex(r"a\Wb"), "A-B"), [(0, 3)]);
        assert_eq!(all(&SearchQuery::regex("^"), "a\nb"), [(0, 0), (2, 2)]);
        assert_eq!(all(&SearchQuery::regex("x*"), "xab\nc"), [(0, 1), (4, 4)]);
        assert!(matches!(
            SearchQuery::regex("(").compile(),
            Err(QueryError::Regex(_))
        ));
        assert_eq!(
            SearchQuery::literal("").compile().unwrap_err(),
            QueryError::Empty
        );
    }
}
