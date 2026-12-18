//! Which files a project search looks at: include/exclude globs and the default exclusion of
//! `deps/`, `_build/` and `.git` (spec ED-04, C0), opt-in per query.

use std::fmt;

use regex::{Regex, RegexBuilder};

/// A file filter over root-relative paths with `/` separators.
///
/// Globs (comma-separated, VS Code style): `*` any run within a path component, `**` any
/// run of components, `?` one character, `{a,b}` alternatives, `[a-z]`/`[!a-z]` classes. A
/// glob without `/` matches at any depth (`*.ex`, `account_test.exs`); one with `/` is
/// anchored at the root (`lib/**/*.ex`, `/mix.exs`). A glob matching a directory matches
/// everything below it (`lib`, `test/support`). Case-insensitive on Windows and macOS.
///
/// Default exclusions, independent of the globs: a first path component `deps` or `_build`
/// and any component `.git`; each has an opt-in flag.
#[derive(Clone, Debug, Default)]
pub struct PathFilter {
    include: Option<Regex>,
    exclude: Option<Regex>,
    /// Search `deps/` (dependency sources).
    pub include_deps: bool,
    /// Search `_build/`.
    pub include_build: bool,
    /// Search `.git` directories.
    pub include_git: bool,
}

/// An invalid glob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobError(pub String);

impl fmt::Display for GlobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid glob: {}", self.0)
    }
}

impl std::error::Error for GlobError {}

impl PathFilter {
    /// A filter from comma-separated include and exclude globs (empty strings: no
    /// constraint).
    pub fn new(include: &str, exclude: &str) -> Result<Self, GlobError> {
        Ok(PathFilter {
            include: compile(include)?,
            exclude: compile(exclude)?,
            ..PathFilter::default()
        })
    }

    /// Opts in to `deps/`.
    pub fn with_deps(mut self, on: bool) -> Self {
        self.include_deps = on;
        self
    }

    /// Opts in to `_build/`.
    pub fn with_build(mut self, on: bool) -> Self {
        self.include_build = on;
        self
    }

    /// Opts in to `.git`.
    pub fn with_git(mut self, on: bool) -> Self {
        self.include_git = on;
        self
    }

    /// Whether the file at root-relative `rel` (separators `/`) is searched.
    pub fn allows(&self, rel: &str) -> bool {
        let rel = rel.trim_start_matches("./");
        let first = rel.split('/').next().unwrap_or("");
        if (!self.include_deps && first == "deps") || (!self.include_build && first == "_build") {
            return false;
        }
        if !self.include_git && rel.split('/').any(|c| c == ".git") {
            return false;
        }
        if let Some(inc) = &self.include
            && !inc.is_match(rel)
        {
            return false;
        }
        if let Some(exc) = &self.exclude
            && exc.is_match(rel)
        {
            return false;
        }
        true
    }
}

fn compile(globs: &str) -> Result<Option<Regex>, GlobError> {
    let mut re = String::from("^(?:");
    let mut any = false;
    for g in split_top_level(globs)
        .map(str::trim)
        .filter(|g| !g.is_empty())
    {
        if any {
            re.push('|');
        }
        any = true;
        glob_to_regex(g, &mut re)?;
    }
    if !any {
        return Ok(None);
    }
    re.push_str(")(?:/.*)?$");
    RegexBuilder::new(&re)
        .case_insensitive(cfg!(any(windows, target_os = "macos")))
        .build()
        .map(Some)
        .map_err(|e| GlobError(e.to_string()))
}

/// Splits at commas outside `{}`.
fn split_top_level(s: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, c) in s.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts.into_iter()
}

fn glob_to_regex(glob: &str, out: &mut String) -> Result<(), GlobError> {
    let mut g = glob.trim_start_matches("./").trim_end_matches('/');
    if let Some(rest) = g.strip_prefix('/') {
        g = rest;
    } else if !g.contains('/') && !g.starts_with("**") {
        out.push_str("(?:.*/)?");
    }
    let b: Vec<char> = g.chars().collect();
    let mut i = 0;
    let mut braces = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            '*' if b.get(i + 1) == Some(&'*') => {
                if b.get(i + 2) == Some(&'/') {
                    out.push_str("(?:.*/)?");
                    i += 3;
                } else {
                    out.push_str(".*");
                    i += 2;
                }
                continue;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '{' => {
                braces += 1;
                out.push_str("(?:");
            }
            '}' if braces > 0 => {
                braces -= 1;
                out.push(')');
            }
            ',' if braces > 0 => out.push('|'),
            '[' => {
                let close = b[i + 1..]
                    .iter()
                    .position(|&c| c == ']')
                    .ok_or_else(|| GlobError(glob.to_owned()))?;
                out.push('[');
                let mut body = &b[i + 1..i + 1 + close];
                if body.first() == Some(&'!') {
                    out.push('^');
                    body = &body[1..];
                }
                for &c in body {
                    if c == '\\' || c == '[' || c == '&' || c == '~' {
                        out.push('\\');
                    }
                    out.push(c);
                }
                out.push(']');
                i += close + 2;
                continue;
            }
            c => {
                let mut buf = [0u8; 4];
                out.push_str(&regex::escape(c.encode_utf8(&mut buf)));
            }
        }
        i += 1;
    }
    if braces != 0 {
        return Err(GlobError(glob.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_exclude_deps_build_git() {
        let f = PathFilter::default();
        assert!(f.allows("lib/a.ex"));
        assert!(!f.allows("deps/phoenix/lib/phoenix.ex"));
        assert!(!f.allows("_build/dev/lib/x.beam"));
        assert!(!f.allows(".git/HEAD"));
        assert!(!f.allows("apps/x/.git/config"));
        assert!(f.allows("lib/deps/x.ex"));
        let f = f.with_deps(true).with_build(true).with_git(true);
        assert!(f.allows("deps/phoenix/lib/phoenix.ex"));
        assert!(f.allows("_build/dev/x"));
        assert!(f.allows(".git/HEAD"));
    }

    #[test]
    fn globs() {
        let f = PathFilter::new("*.ex, test/support", "").unwrap();
        assert!(f.allows("lib/a/b.ex"));
        assert!(!f.allows("lib/a/b.exs"));
        assert!(f.allows("test/support/conn_case.exs"));
        let f = PathFilter::new("lib/**/*.{ex,exs}", "**/*_test.exs, lib/legacy").unwrap();
        assert!(f.allows("lib/x.ex"));
        assert!(f.allows("lib/a/b/x.exs"));
        assert!(!f.allows("lib/a/x_test.exs"));
        assert!(!f.allows("lib/legacy/old.ex"));
        assert!(!f.allows("test/x.ex"));
        let f = PathFilter::new("/mix.exs, [!a]?.ex", "").unwrap();
        assert!(f.allows("mix.exs"));
        assert!(!f.allows("apps/x/mix.exs"));
        assert!(f.allows("lib/bc.ex"));
        assert!(!f.allows("lib/ac.ex"));
        assert!(PathFilter::new("{a,b", "").is_err());
        assert!(PathFilter::new("[ab", "").is_err());
    }
}
