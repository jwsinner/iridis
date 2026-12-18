//! Hex versions and requirements: SemVer 2.0 versions as Elixir's `Version` reads them, the
//! requirement grammar Mix accepts, and the default requirement (W12 step 5, ADR 0233).
//!
//! Behaviour follows Elixir's `Version` module (Apache-2.0), checked against Elixir 1.20 by
//! `tests/elixir_crosscheck.rs`; nothing is evaluated here.

use std::cmp::Ordering;
use std::fmt;

/// One pre-release identifier (`rc`, `1`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PreId {
    /// Numeric identifier (no leading zero).
    Num(u64),
    /// Alphanumeric identifier.
    Alpha(String),
}

impl fmt::Display for PreId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Num(n) => write!(f, "{n}"),
            Self::Alpha(s) => f.write_str(s),
        }
    }
}

impl PartialOrd for PreId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PreId {
    /// SemVer §11: numeric identifiers sort before alphanumeric ones.
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Num(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

/// A full SemVer 2.0 version (`1.4.5`, `1.5.0-alpha.2`, `1.0.0+build.1`).
///
/// Invariant: produced only by [`Version::parse`] (or literal construction with valid
/// parts); ordering ignores `build`, as SemVer and Elixir do.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    /// Major.
    pub major: u64,
    /// Minor.
    pub minor: u64,
    /// Patch.
    pub patch: u64,
    /// Pre-release identifiers; empty for a release.
    pub pre: Vec<PreId>,
    /// Build metadata after `+`, if any.
    pub build: Option<String>,
}

/// Why a version or requirement did not parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// The input.
    pub input: String,
    /// What is wrong, for the UI ("expected a version after `~>`").
    pub message: &'static str,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "`{}`: {}", self.input, self.message)
    }
}

impl std::error::Error for ParseError {}

fn err(input: &str, message: &'static str) -> ParseError {
    ParseError {
        input: input.to_owned(),
        message,
    }
}

/// A numeric part: digits, no leading zero unless the part is `0`.
fn num(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) || (s.len() > 1 && s.starts_with('0'))
    {
        return None;
    }
    s.parse().ok()
}

fn ident_ok(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse_pre(s: &str) -> Option<Vec<PreId>> {
    s.split('.')
        .map(|id| {
            if !ident_ok(id) {
                None
            } else if id.bytes().all(|b| b.is_ascii_digit()) {
                num(id).map(PreId::Num)
            } else {
                Some(PreId::Alpha(id.to_owned()))
            }
        })
        .collect()
}

impl Version {
    /// A release version `major.minor.patch`.
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self {
            major,
            minor,
            patch,
            pre: Vec::new(),
            build: None,
        }
    }

    /// Parses a full version (`1.0.0`, `1.0.0-rc.1`, `1.0.0+b`). Partial versions (`1.0`)
    /// and leading zeros are rejected, as `Version.parse/1` rejects them.
    pub fn parse(s: &str) -> Result<Self, ParseError> {
        Self::parse_inner(s, false).map(|(v, _)| v)
    }

    /// With `allow_partial`, `major.minor` is accepted (the `~>` operand); the bool says
    /// whether the patch was present.
    fn parse_inner(s: &str, allow_partial: bool) -> Result<(Self, bool), ParseError> {
        let (rest, build) = match s.split_once('+') {
            Some((r, b)) if b.split('.').all(ident_ok) => (r, Some(b.to_owned())),
            Some(_) => return Err(err(s, "invalid build metadata")),
            None => (s, None),
        };
        let (core, pre) = match rest.split_once('-') {
            Some((c, p)) => (
                c,
                parse_pre(p).ok_or_else(|| err(s, "invalid pre-release"))?,
            ),
            None => (rest, Vec::new()),
        };
        let mut parts = core.split('.');
        let major = parts.next().and_then(num);
        let minor = parts.next().and_then(num);
        let patch = parts.next();
        if parts.next().is_some() {
            return Err(err(s, "too many version parts"));
        }
        let (Some(major), Some(minor)) = (major, minor) else {
            return Err(err(s, "expected MAJOR.MINOR.PATCH"));
        };
        let (patch, full) = match patch {
            Some(p) => (num(p).ok_or_else(|| err(s, "invalid patch"))?, true),
            None if allow_partial => (0, false),
            None => return Err(err(s, "expected MAJOR.MINOR.PATCH")),
        };
        Ok((
            Self {
                major,
                minor,
                patch,
                pre,
                build,
            },
            full,
        ))
    }

    /// True for pre-releases (`1.0.0-rc.1`).
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }

    fn pre_suffix(&self) -> String {
        if self.pre.is_empty() {
            return String::new();
        }
        let ids: Vec<String> = self.pre.iter().map(ToString::to_string).collect();
        format!("-{}", ids.join("."))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        f.write_str(&self.pre_suffix())?;
        if let Some(b) = &self.build {
            write!(f, "+{b}")?;
        }
        Ok(())
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

/// The requirement Hex's `mix.exs` configuration snippet proposes for `release`
/// (W12 step 5): `~> MAJOR.MINOR` for releases ≥ 1.0, `~> 0.MINOR.PATCH` for 0.x, and
/// `~> MAJOR.MINOR.PATCH-PRE` for a pre-release (only offered when the user asks for
/// pre-releases).
///
/// Mirrors `HexpmWeb.PackageView.snippet_version(:mix, version)` in hexpm (Apache-2.0);
/// verified against hex.pm's `configs["mix.exs"]` in `tests/default_requirement.rs`.
pub fn default_requirement(release: &Version) -> String {
    if release.is_prerelease() {
        format!(
            "~> {}.{}.{}{}",
            release.major,
            release.minor,
            release.patch,
            release.pre_suffix()
        )
    } else if release.major == 0 {
        format!("~> 0.{}.{}", release.minor, release.patch)
    } else {
        format!("~> {}.{}", release.major, release.minor)
    }
}

/// The exact requirement for `release` (`== 1.4.5`).
pub fn exact_requirement(release: &Version) -> String {
    format!("== {release}")
}

/// A comparison operator in a requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `~>`.
    Compatible,
    /// `==` or a bare version.
    Eq,
    /// `!=` (deprecated by Elixir, still accepted).
    Ne,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
    /// `<`.
    Lt,
    /// `<=`.
    Le,
}

/// One `op version` clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clause {
    /// The operator.
    pub op: Op,
    /// The operand; for `~> 1.2` the patch is 0 and `full` is false.
    pub version: Version,
    /// False when the operand was `MAJOR.MINOR` (only allowed after `~>`).
    pub full: bool,
}

/// A parsed requirement: clauses joined by `and` (inner) and `or` (outer).
///
/// Invariant: at least one alternative, each with at least one clause.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Requirement {
    /// `or`-separated alternatives of `and`-separated clauses.
    pub alternatives: Vec<Vec<Clause>>,
}

impl Requirement {
    /// Parses a requirement as `Version.parse_requirement/1` does (`~> 1.4`,
    /// `>= 1.0.0 and < 2.0.0`, `~> 1.0 or ~> 2.0`, `1.0.0`). Used to validate a manual
    /// requirement before it is written into `mix.exs`.
    pub fn parse(s: &str) -> Result<Self, ParseError> {
        let toks: Vec<&str> = tokens(s);
        if toks.is_empty() {
            return Err(err(s, "empty requirement"));
        }
        let mut alternatives = vec![Vec::new()];
        let mut i = 0;
        let mut want_clause = true;
        while i < toks.len() {
            let t = toks[i];
            if !want_clause {
                match t {
                    "and" => {}
                    "or" => alternatives.push(Vec::new()),
                    _ => return Err(err(s, "expected `and` or `or` between clauses")),
                }
                want_clause = true;
                i += 1;
                continue;
            }
            let op = match t {
                "~>" => Some(Op::Compatible),
                "==" => Some(Op::Eq),
                "!=" => Some(Op::Ne),
                ">" => Some(Op::Gt),
                ">=" => Some(Op::Ge),
                "<" => Some(Op::Lt),
                "<=" => Some(Op::Le),
                _ => None,
            };
            let (op, vtok) = match op {
                Some(op) => {
                    i += 1;
                    let v = toks
                        .get(i)
                        .copied()
                        .ok_or_else(|| err(s, "expected a version after the operator"))?;
                    (op, v)
                }
                None => (Op::Eq, t),
            };
            if matches!(vtok, "and" | "or") {
                return Err(err(s, "expected a version"));
            }
            let (version, full) = Version::parse_inner(vtok, op == Op::Compatible)
                .map_err(|_| err(s, "invalid version in requirement"))?;
            alternatives
                .last_mut()
                .expect("at least one alternative")
                .push(Clause { op, version, full });
            want_clause = false;
            i += 1;
        }
        if want_clause {
            return Err(err(s, "requirement ends with `and` or `or`"));
        }
        Ok(Self { alternatives })
    }

    /// Whether `v` satisfies the requirement as `Version.match?(v, req, allow_pre: false)`
    /// does (the resolver's rule): a pre-release satisfies a `>`, `>=` or `~>` clause only
    /// when that clause's operand is itself a pre-release.
    pub fn matches(&self, v: &Version) -> bool {
        self.alternatives
            .iter()
            .any(|alt| alt.iter().all(|c| clause_matches(c, v)))
    }
}

fn clause_matches(c: &Clause, v: &Version) -> bool {
    if v.is_prerelease()
        && !c.version.is_prerelease()
        && matches!(c.op, Op::Gt | Op::Ge | Op::Compatible)
    {
        return false;
    }
    let o = v.cmp(&c.version);
    match c.op {
        Op::Eq => o == Ordering::Equal,
        Op::Ne => o != Ordering::Equal,
        Op::Gt => o == Ordering::Greater,
        Op::Ge => o != Ordering::Less,
        Op::Lt => o == Ordering::Less,
        Op::Le => o != Ordering::Greater,
        Op::Compatible => {
            if o == Ordering::Less {
                return false;
            }
            // `~> 1.2` means `< 2.0.0`; `~> 1.2.3` means `< 1.3.0` (upper bounds exclude
            // their own pre-releases, as Elixir's `~>` does).
            let upper = if c.full {
                (c.version.major, c.version.minor + 1)
            } else {
                (c.version.major + 1, 0)
            };
            (v.major, v.minor) < upper
        }
    }
}

/// Splits on whitespace, separating operators glued to their operand (`~>1.0`).
fn tokens(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    for w in s.split_whitespace() {
        let ops = ["~>", ">=", "<=", "==", "!=", ">", "<"];
        let glued = if ops.contains(&w) {
            None
        } else {
            ops.iter().find(|o| w.starts_with(**o))
        };
        match glued {
            Some(o) => {
                out.push(&w[..o.len()]);
                out.push(&w[o.len()..]);
            }
            None => out.push(w),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn parses_like_elixir() {
        assert_eq!(v("1.0.0"), Version::new(1, 0, 0));
        assert_eq!(
            v("1.0.0-rc.1").pre,
            vec![PreId::Alpha("rc".into()), PreId::Num(1)]
        );
        assert_eq!(v("1.0.0+b.1").build.as_deref(), Some("b.1"));
        for bad in [
            "1.0",
            "01.0.0",
            "1.0.0-01",
            "1.0.0-rc.01",
            "1.0.0-",
            "",
            "1.0.0.0",
        ] {
            assert!(Version::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(v("1.5.0-alpha.2").to_string(), "1.5.0-alpha.2");
    }

    #[test]
    fn orders_by_semver() {
        let mut vs: Vec<Version> = [
            "1.0.0",
            "1.0.0-rc.1",
            "1.0.0-alpha",
            "0.9.9",
            "1.0.0-rc.10",
            "1.0.0-rc.2",
        ]
        .iter()
        .map(|s| v(s))
        .collect();
        vs.sort();
        let s: Vec<String> = vs.iter().map(ToString::to_string).collect();
        assert_eq!(
            s,
            [
                "0.9.9",
                "1.0.0-alpha",
                "1.0.0-rc.1",
                "1.0.0-rc.2",
                "1.0.0-rc.10",
                "1.0.0"
            ]
        );
    }

    #[test]
    fn default_requirement_follows_the_snippet() {
        assert_eq!(default_requirement(&v("1.4.5")), "~> 1.4");
        assert_eq!(default_requirement(&v("2.0.0")), "~> 2.0");
        assert_eq!(default_requirement(&v("0.40.5")), "~> 0.40.5");
        assert_eq!(default_requirement(&v("0.1.0")), "~> 0.1.0");
        assert_eq!(default_requirement(&v("1.5.0-alpha.2")), "~> 1.5.0-alpha.2");
        assert_eq!(default_requirement(&v("1.0.0+build")), "~> 1.0");
        assert_eq!(exact_requirement(&v("1.4.5")), "== 1.4.5");
    }

    #[test]
    fn requirement_grammar() {
        for ok in [
            "~> 1.0",
            "1.0.0",
            "== 1.0.0",
            ">= 1.0.0 and < 2.0.0",
            "~> 1.0 or ~> 2.0",
            "~>1.0",
            "~> 1.0.0-rc.1",
            "> 1.0.0+build",
            "!= 1.0.0",
            " ~> 1.0 ",
            "~> 1.0-rc",
        ] {
            assert!(Requirement::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "~> 1",
            ">= 1.0",
            "=~ 1.0",
            "~> 1.0 and",
            "",
            ">= 01.0.0",
            "and ~> 1.0",
        ] {
            assert!(Requirement::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn requirement_matching() {
        let r = |s: &str| Requirement::parse(s).unwrap();
        assert!(r("~> 1.4").matches(&v("1.9.0")));
        assert!(!r("~> 1.4").matches(&v("2.0.0")));
        assert!(!r("~> 1.4").matches(&v("1.3.9")));
        assert!(r("~> 0.40.5").matches(&v("0.40.9")));
        assert!(!r("~> 0.40.5").matches(&v("0.41.0")));
        assert!(!r("~> 1.4").matches(&v("1.5.0-alpha.2")));
        assert!(r("~> 1.5.0-alpha.1").matches(&v("1.5.0-alpha.2")));
        assert!(r(">= 1.14.0 and < 2.0.0").matches(&v("1.20.6")));
        assert!(r("~> 1.0 or ~> 2.0").matches(&v("2.3.0")));
        assert!(r("1.4.5").matches(&v("1.4.5")));
    }
}
