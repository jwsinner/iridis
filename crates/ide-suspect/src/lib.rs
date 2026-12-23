//! Actionable errors (ticket O-02; ADRs 0850–0869): where to look and what to change, from
//! evidence only.
//!
//! Given what Elixir said — a compiler diagnostic ([`Diagnostic`]), an exception with its
//! stack ([`Exception`]), a failed assertion ([`Assertion`]) or one of O-01's entries
//! ([`entry::analyze`]) — [`Analysis`] holds:
//!
//! - the **suspect**: the closest project line to look at, with a [`Label`] that says
//!   whether the compiler or the runtime said so ([`Confidence::Certain`]) or a heuristic
//!   found it ([`Confidence::Likely`], with the heuristic's reason);
//! - **quick fixes**: previewable edits ([`Action::Edit`]) or commands, each labelled the
//!   same way, best first, never applied here;
//! - for a `FunctionClauseError`, the clause comparison ([`clause::ClauseReport`]) from
//!   Elixir's own blame or from the helper's pure matcher.
//!
//! No AI and no guessing past the evidence: a fix exists only where the compiler named the
//! text, the runtime gave the value, or the source's own structure (indentation, the block
//! pairs, the clause heads) shows it. Everything here is pure and GPUI-free; it reads
//! source through [`Sources`] (open buffers or disk, the caller's choice) and runs when an
//! entry, a notice or a problem is shown, never on the edit path.

pub mod assertion;
pub mod clause;
pub mod compiler;
pub mod entry;
pub mod hex;
pub mod runtime;
pub mod scan;
pub mod terminator;

use std::ops::Range;
use std::sync::Arc;

pub use ide_mix::explain::Topic;

/// How sure a suspect or a fix is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Confidence {
    /// The compiler or the runtime said so (a diagnostic's position, a stack frame, the
    /// compiler's own suggestion).
    Certain,
    /// A heuristic found it; [`Label::why`] says which.
    Likely,
}

impl Confidence {
    /// `certain` or `likely`, as the UI shows it.
    pub fn word(self) -> &'static str {
        match self {
            Confidence::Certain => "certain",
            Confidence::Likely => "likely",
        }
    }
}

/// A confidence and its reason ("the compiler reported this line", "indentation goes back
/// to the `def`'s level here").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Label {
    /// Certain or likely.
    pub confidence: Confidence,
    /// Why, in one short clause.
    pub why: String,
}

impl Label {
    /// A certain label.
    pub fn certain(why: impl Into<String>) -> Label {
        Label {
            confidence: Confidence::Certain,
            why: why.into(),
        }
    }

    /// A likely label.
    pub fn likely(why: impl Into<String>) -> Label {
        Label {
            confidence: Confidence::Likely,
            why: why.into(),
        }
    }
}

/// A place in a project file.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    /// The file as Elixir printed it (project-relative for project files).
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// 1-based column, when known.
    pub col: Option<u32>,
}

impl Place {
    /// `file:line`.
    pub fn new(file: impl Into<String>, line: u32) -> Place {
        Place {
            file: file.into(),
            line,
            col: None,
        }
    }

    /// `file:line` (`:col`).
    pub fn text(&self) -> String {
        match self.col {
            Some(c) => format!("{}:{}:{c}", self.file, self.line),
            None => format!("{}:{}", self.file, self.line),
        }
    }
}

/// The line to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suspect {
    /// Where.
    pub place: Place,
    /// How sure, and why.
    pub label: Label,
    /// What is there, in a few words ("the call to `Shop.Cart.add/2`").
    pub what: String,
}

/// One text replacement in a file, against the text [`Sources::read`] gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// The file (as [`Place::file`]).
    pub file: String,
    /// Byte range replaced.
    pub range: Range<usize>,
    /// The new text.
    pub text: String,
    /// The text the range held when the fix was made: Apply refuses if it changed.
    pub expect: String,
}

/// Something the IDE runs instead of an edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `mix deps.get` (C-05's job queue; trusted folders only).
    DepsGet,
    /// C-12's Add Dependency, previewed, for this Hex package.
    AddDependency {
        /// The package (`jason`).
        package: String,
    },
    /// `mix ecto.migrate` (trusted folders only).
    RunMigrations,
    /// Open the Repo's configuration.
    ShowRepoConfig,
    /// Rebuild a dependency Mix could not compile (ADR 1001): its generated parser and
    /// lexer sources removed, then `mix deps.compile <dep> --force` (trusted folders only).
    RebuildDependency {
        /// The dependency (`erlex`).
        dep: String,
    },
}

/// What a fix does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Edits, previewed, applied as one undo step (C-19's preview).
    Edit(Vec<Edit>),
    /// A command.
    Command(Command),
    /// Go somewhere (the caller of a function, the clause heads).
    Open(Place),
}

/// Who proposed a fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The compiler's own hint ("did you mean", "prefix it with an underscore").
    Compiler,
    /// The runtime's data (the exception's value, keys, arguments).
    Runtime,
    /// Iridis's reading of the source (structure, index, the clause match).
    Iridis,
    /// Expert's code actions (LSP `quickfix`).
    Expert,
    /// Another tool's fix on a Problems entry (Credo, Dialyzer; C-22), by name.
    Tool(&'static str),
}

impl Origin {
    /// The badge text.
    pub fn name(self) -> &'static str {
        match self {
            Origin::Compiler => "Elixir",
            Origin::Runtime => "runtime",
            Origin::Iridis => "Iridis",
            Origin::Expert => "Expert",
            Origin::Tool(t) => t,
        }
    }
}

/// A quick fix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuickFix {
    /// The menu text ("Use String.upcase").
    pub title: String,
    /// What it does.
    pub action: Action,
    /// How sure, and why.
    pub label: Label,
    /// Who proposed it.
    pub origin: Origin,
}

impl QuickFix {
    /// A one-edit fix.
    pub fn edit(title: impl Into<String>, edit: Edit, label: Label, origin: Origin) -> QuickFix {
        QuickFix {
            title: title.into(),
            action: Action::Edit(vec![edit]),
            label,
            origin,
        }
    }

    /// The edits, if it is an edit.
    pub fn edits(&self) -> &[Edit] {
        match &self.action {
            Action::Edit(e) => e,
            _ => &[],
        }
    }

    /// Whether it needs the runtime or runs project code (not offered in an untrusted
    /// folder, G9).
    pub fn needs_trust(&self) -> bool {
        matches!(
            self.action,
            Action::Command(
                Command::DepsGet | Command::RunMigrations | Command::RebuildDependency { .. }
            )
        )
    }
}

/// What O-02 found for one error.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    /// N-01's topic (its explanation is the fix's "why it works").
    pub topic: Option<Topic>,
    /// The line to look at.
    pub suspect: Option<Suspect>,
    /// Fixes, best first.
    pub fixes: Vec<QuickFix>,
    /// Facts worth a line each ("`Shop.Cart` has `add/1` and `add/3`").
    pub notes: Vec<String>,
    /// A `FunctionClauseError`'s clause comparison.
    pub clauses: Option<clause::ClauseReport>,
    /// A match failure's value against its pattern: (pattern, value).
    pub mismatch: Option<(String, String)>,
    /// A `FunctionClauseError` with no blame: what to ask the helper's matcher
    /// (CLAUSE_MATCH) when the app runs with it.
    pub clause_request: Option<ClauseRequest>,
    /// A refused database connection: the host and port to check.
    pub endpoint: Option<(String, u16)>,
}

/// What the helper's clause matcher needs (ADR 0858).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClauseRequest {
    /// `Shop.Cart` (as Elixir prints it).
    pub module: String,
    /// `add`.
    pub function: String,
    /// The arguments as printed (`inspect` output).
    pub args: Vec<String>,
    /// The file defining the function (for the heads), when known.
    pub file: Option<String>,
}

/// Where the analysis reads the project from.
pub trait Sources {
    /// The text of `file` (as Elixir printed it: project-relative, or absolute). An open
    /// buffer's text when the caller has one.
    fn read(&self, file: &str) -> Option<Arc<str>>;

    /// Project modules whose last segment is `last` (`Pipes` → `Learn.Pipes`), from the
    /// workspace index.
    fn modules_named(&self, _last: &str) -> Vec<String> {
        Vec::new()
    }

    /// The file defining `module`, from the index.
    fn module_file(&self, _module: &str) -> Option<String> {
        None
    }

    /// The dependencies `mix.exs` declares (names), and whether each is fetched.
    fn deps(&self) -> Vec<(String, bool)> {
        Vec::new()
    }
}

/// No project: nothing can be read.
pub struct NoSources;

impl Sources for NoSources {
    fn read(&self, _: &str) -> Option<Arc<str>> {
        None
    }
}

/// A compiler or language-server diagnostic.
#[derive(Clone, Copy, Debug)]
pub struct Diagnostic<'a> {
    /// The message, all lines.
    pub message: &'a str,
    /// The file.
    pub file: &'a str,
    /// 1-based line (0: unknown).
    pub line: u32,
    /// 1-based column.
    pub col: Option<u32>,
}

/// A stack frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The file as printed.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// The function as printed: `Shop.Cart.add/2`, `Shop.Cart.add(%{}, :x)` (a
    /// `FunctionClauseError`'s first frame has the arguments), `anonymous fn/1 in …`.
    pub function: String,
    /// In the project (D-03's classification).
    pub project: bool,
}

/// An exception with its stack.
#[derive(Clone, Copy, Debug)]
pub struct Exception<'a> {
    /// The module as printed (`FunctionClauseError`).
    pub module: &'a str,
    /// The message, all lines.
    pub message: &'a str,
    /// The frames, innermost first.
    pub frames: &'a [Frame],
}

/// A failed `assert left == right`.
#[derive(Clone, Copy, Debug)]
pub struct Assertion<'a> {
    /// The asserted code (`assert Cart.total(cart) == 30`).
    pub expr: &'a str,
    /// The left value, inspected.
    pub left: &'a str,
    /// The right value, inspected.
    pub right: &'a str,
    /// The test file and the assertion's 1-based line.
    pub at: (&'a str, u32),
}

/// The byte range of 1-based `line` in `text` (without its line break).
pub fn line_range(text: &str, line: u32) -> Option<Range<usize>> {
    if line == 0 {
        return None;
    }
    let mut start = 0;
    for (i, l) in text.split('\n').enumerate() {
        if i as u32 + 1 == line {
            let body = l.strip_suffix('\r').unwrap_or(l);
            return Some(start..start + body.len());
        }
        start += l.len() + 1;
    }
    None
}

/// Applies `edits` (one file's, any order, not overlapping) to `text`.
pub fn apply_edits(text: &str, edits: &[&Edit]) -> Option<String> {
    let mut v: Vec<&&Edit> = edits.iter().collect();
    v.sort_by_key(|e| e.range.start);
    let mut out = String::with_capacity(text.len() + 64);
    let mut at = 0;
    for e in v {
        if e.range.start < at || e.range.end > text.len() {
            return None;
        }
        if text.get(e.range.clone())? != e.expect {
            return None;
        }
        out.push_str(&text[at..e.range.start]);
        out.push_str(&e.text);
        at = e.range.end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// An edit of `text` (of `file`) replacing `range`.
pub fn edit(file: &str, text: &str, range: Range<usize>, new: impl Into<String>) -> Edit {
    Edit {
        file: file.to_owned(),
        expect: text[range.clone()].to_owned(),
        range,
        text: new.into(),
    }
}

/// Finds `name` on `line_text` as a whole name (not inside a longer one); with `col`
/// (1-based) the occurrence at or after that column first. Byte range within the line.
pub fn find_name(line_text: &str, name: &str, col: Option<u32>) -> Option<Range<usize>> {
    let mut hits = Vec::new();
    let mut from = 0;
    while let Some(i) = line_text[from..].find(name) {
        let at = from + i;
        let end = at + name.len();
        let before = line_text[..at].chars().next_back();
        let after = line_text[end..].chars().next();
        let name_start = name.starts_with(|c: char| c.is_alphanumeric() || c == '_');
        let name_end =
            name.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '?' || c == '!');
        let ok_before = !name_start || !before.is_some_and(|c| c.is_alphanumeric() || c == '_');
        let ok_after = !name_end
            || !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '?' || c == '!');
        if ok_before && ok_after {
            hits.push(at..end);
        }
        from = at + name.len().max(1);
    }
    if let Some(c) = col {
        let c = c.saturating_sub(1) as usize;
        if let Some(h) = hits.iter().find(|h| h.end > c) {
            return Some(h.clone());
        }
    }
    match hits.as_slice() {
        [one] => Some(one.clone()),
        _ if col.is_some() => hits.first().cloned(),
        _ => None,
    }
}

/// Optimal string alignment distance (a swap is one edit).
pub fn distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut v = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                v = v.min(d[i - 2][j - 2] + 1);
            }
            d[i][j] = v;
        }
    }
    d[a.len()][b.len()]
}

/// Reorders fixes: edits before commands before navigation; certain before likely; stable
/// otherwise. Duplicate edits (same file, range and text) keep the first.
pub fn rank(fixes: &mut Vec<QuickFix>) {
    let key = |f: &QuickFix| {
        (
            match f.action {
                Action::Edit(_) => 0,
                Action::Command(_) => 1,
                Action::Open(_) => 2,
            },
            matches!(f.label.confidence, Confidence::Likely),
        )
    };
    fixes.sort_by_key(key);
    let mut seen: Vec<Vec<(String, Range<usize>, String)>> = Vec::new();
    fixes.retain(|f| {
        let k: Vec<_> = f
            .edits()
            .iter()
            .map(|e| (e.file.clone(), e.range.clone(), e.text.clone()))
            .collect();
        if k.is_empty() {
            return true;
        }
        if seen.contains(&k) {
            return false;
        }
        seen.push(k);
        true
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_found_whole() {
        assert_eq!(
            find_name("x = String.upcse(name)", "upcse", None),
            Some(11..16)
        );
        assert_eq!(find_name("upcsed(upcse)", "upcse", None), Some(7..12));
        assert_eq!(
            find_name("f(a, a)", "a", None),
            None,
            "ambiguous without a column"
        );
        assert_eq!(find_name("f(a, a)", "a", Some(5)), Some(5..6));
    }

    #[test]
    fn edits_apply_in_order_and_refuse_stale_text() {
        let t = "abc def ghi";
        let a = edit("f", t, 0..3, "x");
        let b = edit("f", t, 8..11, "y");
        assert_eq!(apply_edits(t, &[&b, &a]).as_deref(), Some("x def y"));
        let mut stale = a.clone();
        stale.expect = "zzz".into();
        assert_eq!(apply_edits(t, &[&stale]), None);
    }
}
