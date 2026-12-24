//! Planning the `mix.exs` insertion for "Add dependency" (W12 steps 4 and 6, ADR 0232):
//! a style-matching insertion into a literal `deps` list, a route to an existing
//! declaration, or a tuple to copy with candidate locations. The plan is byte ranges plus
//! text; the caller applies it (editor undo group or [`EditPlan::apply_to_disk`]).

use std::fmt;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::Path;

use tree_sitter::Node;

use super::analyze::{
    Candidate, DepEntry, DepsAnalysis, DepsShape, NotLiteral, analyze_tree, named, parse,
};
use crate::version::Requirement;

/// What the user chose to add (W12 step 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddRequest {
    /// The Hex package name.
    pub package: String,
    /// The OTP application name when it differs from the package (the release's
    /// `meta.app`); then the tuple gets `hex: :package`, as hex.pm's snippet does.
    pub app: Option<String>,
    /// The requirement string (`~> 1.4`), validated by [`Requirement::parse`].
    pub requirement: String,
    /// `only:` environments; empty means all.
    pub only: Vec<String>,
    /// False adds `runtime: false`.
    pub runtime: bool,
}

impl AddRequest {
    /// A request for `package` with `requirement`, all environments, runtime.
    pub fn new(package: impl Into<String>, requirement: impl Into<String>) -> Self {
        Self {
            package: package.into(),
            app: None,
            requirement: requirement.into(),
            only: Vec::new(),
            runtime: true,
        }
    }

    /// The dependency's app name (the tuple's first element).
    pub fn app_name(&self) -> &str {
        self.app.as_deref().unwrap_or(&self.package)
    }

    /// Checks every part that will be written into `mix.exs`, so nothing but a well-formed
    /// tuple can ever be inserted (no quotes, interpolation or code from metadata).
    pub fn validate(&self) -> Result<(), RequestError> {
        let pkg_ok = |s: &str| {
            let b = s.as_bytes();
            !b.is_empty()
                && b[0].is_ascii_lowercase()
                && b.iter()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
        };
        if !pkg_ok(&self.package) {
            return Err(RequestError::PackageName(self.package.clone()));
        }
        if let Some(a) = &self.app
            && !pkg_ok(a)
        {
            return Err(RequestError::AppName(a.clone()));
        }
        Requirement::parse(&self.requirement)
            .map_err(|_| RequestError::Requirement(self.requirement.clone()))?;
        for (i, env) in self.only.iter().enumerate() {
            let b = env.as_bytes();
            let ok = !b.is_empty()
                && (b[0].is_ascii_lowercase() || b[0] == b'_')
                && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
            if !ok || self.only[..i].contains(env) {
                return Err(RequestError::Env(env.clone()));
            }
        }
        Ok(())
    }
}

/// An [`AddRequest`] that cannot be written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestError {
    /// Not a Hex package name (`^[a-z][a-z0-9_]*$`).
    PackageName(String),
    /// Not an application name.
    AppName(String),
    /// Not a valid Mix requirement.
    Requirement(String),
    /// Not an environment atom, or listed twice.
    Env(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PackageName(s) => write!(f, "`{s}` is not a Hex package name"),
            Self::AppName(s) => write!(f, "`{s}` is not an application name"),
            Self::Requirement(s) => write!(f, "`{s}` is not a valid version requirement"),
            Self::Env(s) => write!(f, "`{s}` is not a valid environment for `only:`"),
        }
    }
}

impl std::error::Error for RequestError {}

/// Tuple formatting copied from the existing entries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TupleStyle {
    /// `{ :jason, "~> 1.4" }` rather than `{:jason, "~> 1.4"}`.
    pub padded: bool,
}

/// The dependency tuple for `req` (`{:jason, "~> 1.4", only: :test, runtime: false}`).
///
/// Precondition: `req.validate()` passed (the planner checks it).
pub fn dep_tuple(req: &AddRequest, style: TupleStyle) -> String {
    let mut s = format!(":{}, \"{}\"", req.app_name(), req.requirement);
    if req.app.is_some() {
        s.push_str(&format!(", hex: :{}", req.package));
    }
    match req.only.as_slice() {
        [] => {}
        [one] => s.push_str(&format!(", only: :{one}")),
        many => {
            let list: Vec<String> = many.iter().map(|e| format!(":{e}")).collect();
            s.push_str(&format!(", only: [{}]", list.join(", ")));
        }
    }
    if !req.runtime {
        s.push_str(", runtime: false");
    }
    if style.padded {
        format!("{{ {s} }}")
    } else {
        format!("{{{s}}}")
    }
}

/// One replacement: `range` (bytes of the planned-against text) becomes `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    /// Byte range in the original text (empty for an insertion).
    pub range: Range<usize>,
    /// Replacement text.
    pub text: String,
}

/// Where the new element went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Placement {
    /// After the last element.
    Appended,
    /// Before `before`, keeping the list's alphabetical order.
    Sorted {
        /// The element it precedes.
        before: String,
    },
    /// Into an empty list.
    Empty,
    /// The element of dependency `name` was deleted (a removal plan, C-15).
    Removed {
        /// The dependency's app name.
        name: String,
    },
}

/// The changed lines, before and after: exactly what applying the edits produces.
///
/// Invariant: `after` is the slice `new_text[after_range]` of [`EditPlan::new_text`], and
/// `inserted` ranges index into `after` (none for a removal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// 0-based line of the first changed line (same in old and new text).
    pub first_line: u32,
    /// The changed lines of the original text (without the final line terminator).
    pub before: String,
    /// The same lines after the edit.
    pub after: String,
    /// Byte range of `after` within the new text.
    pub after_range: Range<usize>,
    /// Inserted text ranges within `after`, for highlighting.
    pub inserted: Vec<Range<usize>>,
}

/// A planned insertion (or, with [`Placement::Removed`], a removal).
///
/// Invariants: `edits` are sorted by start and do not overlap; `new_text` is the original
/// with the edits applied; `base_len`/`base_hash` identify the original text (BOM
/// excluded), so applying to anything else is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditPlan {
    /// The tuple inserted (also what "copy" copies).
    pub tuple: String,
    /// The edits, in ascending order. Apply in reverse (or adjust offsets) as one undo
    /// group.
    pub edits: Vec<TextEdit>,
    /// Where the element went.
    pub placement: Placement,
    /// Length of the planned-against text.
    pub base_len: usize,
    /// `ide_doc::content_hash` of the planned-against text.
    pub base_hash: u64,
    /// The whole new text.
    pub new_text: String,
    /// The preview shown before confirming.
    pub preview: Preview,
}

/// Why a plan was not applied.
#[derive(Debug)]
pub enum Conflict {
    /// The text changed since the plan was made; plan again.
    Changed,
    /// Reading or writing the file failed.
    Io(io::Error),
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Changed => f.write_str("mix.exs changed since the preview; review it again"),
            Self::Io(e) => write!(f, "could not update mix.exs: {e}"),
        }
    }
}

impl std::error::Error for Conflict {}

impl EditPlan {
    /// Refuses unless `text` is exactly what was planned against.
    pub fn check(&self, text: &str) -> Result<(), Conflict> {
        if text.len() == self.base_len && ide_doc::content_hash(text.as_bytes()) == self.base_hash {
            Ok(())
        } else {
            Err(Conflict::Changed)
        }
    }

    /// `text` with the edits applied, after [`check`](Self::check).
    pub fn apply_to(&self, text: &str) -> Result<String, Conflict> {
        self.check(text)?;
        Ok(apply(text, &self.edits))
    }

    /// For a `mix.exs` not open in an editor: re-reads it, checks it (BOM excluded) and
    /// writes the result atomically (temporary file + rename; in place if the rename is
    /// refused), keeping a BOM. Returns the new file's `(len, content_hash)`.
    pub fn apply_to_disk(&self, path: &Path) -> Result<(u64, u64), Conflict> {
        let raw = fs::read(path).map_err(Conflict::Io)?;
        let (bom, body) = match raw.strip_prefix(b"\xEF\xBB\xBF") {
            Some(b) => (true, b),
            None => (false, &raw[..]),
        };
        let text = std::str::from_utf8(body).map_err(|_| Conflict::Changed)?;
        self.check(text)?;
        let mut bytes = Vec::with_capacity(self.new_text.len() + 3);
        if bom {
            bytes.extend_from_slice(b"\xEF\xBB\xBF");
        }
        bytes.extend_from_slice(self.new_text.as_bytes());
        write_atomic(path, &bytes).map_err(Conflict::Io)?;
        Ok((bytes.len() as u64, ide_doc::content_hash(&bytes)))
    }
}

pub(crate) fn apply(text: &str, edits: &[TextEdit]) -> String {
    let mut out =
        String::with_capacity(text.len() + edits.iter().map(|e| e.text.len()).sum::<usize>());
    let mut at = 0;
    for e in edits {
        out.push_str(&text[at..e.range.start]);
        out.push_str(&e.text);
        at = e.range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// Writes `mix.exs` edits through the one safe writer (ADR 1070): symbolic links followed,
/// mode and owner kept, a read-only file refused, and a write that cannot finish leaves
/// the file as it was.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    const OPTS: ide_write::Options = ide_write::Options::new("iridis-hex");
    ide_write::write(path, bytes, &OPTS).map(|_| ())
}

/// Why only a tuple to copy is offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyReason {
    /// `deps` is not a single list literal (W12 step 6).
    NotLiteral(NotLiteral),
    /// `project/0` has no `deps:` key.
    NoDepsKey,
    /// No Mix project module was found.
    NoProject,
}

impl CopyReason {
    /// One sentence for the UI.
    pub fn describe(&self) -> &'static str {
        match self {
            Self::NotLiteral(r) => r.describe(),
            Self::NoDepsKey => "project/0 has no deps: entry",
            Self::NoProject => "no Mix project module was found in this file",
        }
    }
}

/// The planner's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanOutcome {
    /// Insert the tuple; preview and apply [`EditPlan`].
    Edit(EditPlan),
    /// The package is already declared: open these declarations instead (W12 step 4).
    Declared {
        /// The declaring elements (several when `deps` has branches).
        entries: Vec<DepEntry>,
    },
    /// Show the tuple to copy and highlight the candidates; nothing is edited.
    CopyOnly {
        /// The tuple.
        tuple: String,
        /// Why.
        reason: CopyReason,
        /// Places to highlight.
        candidates: Vec<Candidate>,
    },
}

/// Adds every request to the closed `mix.exs` at `path`, one planned edit at a time, each
/// written atomically ([`EditPlan::apply_to_disk`]). For a project nobody has opened yet:
/// the New Project wizard's plain dependencies (C-16; ADR 0485). A package already declared
/// is skipped; a `deps` the planner cannot edit is an error. Returns the packages added.
pub fn add_all(path: &Path, reqs: &[AddRequest]) -> Result<Vec<String>, String> {
    let mut added = Vec::new();
    for req in reqs {
        let raw = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let body = raw.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&raw[..]);
        let text = std::str::from_utf8(body).map_err(|e| format!("{}: {e}", path.display()))?;
        match plan_add(text, req).map_err(|e| format!("{}: {e}", req.package))? {
            PlanOutcome::Edit(plan) => {
                plan.apply_to_disk(path)
                    .map_err(|e| format!("{}: {e:?}", req.package))?;
                added.push(req.package.clone());
            }
            PlanOutcome::Declared { .. } => {}
            PlanOutcome::CopyOnly { reason, .. } => {
                return Err(format!("{}: {}", req.package, reason.describe()));
            }
        }
    }
    Ok(added)
}

/// The New Project wizard's `add_deps` step ([`ide_mix::new_project::generate`]): the plain
/// dependencies into `<project>/mix.exs`.
pub fn add_plain_deps(
    project: &Path,
    deps: &[ide_mix::new_project::PlainDep],
) -> Result<(), String> {
    let reqs: Vec<AddRequest> = deps
        .iter()
        .map(|d| AddRequest {
            only: d.only.clone(),
            runtime: d.runtime,
            ..AddRequest::new(&d.name, &d.requirement)
        })
        .collect();
    add_all(&project.join("mix.exs"), &reqs).map(|_| ())
}

/// Plans adding `req` to the `mix.exs` source `text` (BOM excluded).
pub fn plan_add(text: &str, req: &AddRequest) -> Result<PlanOutcome, RequestError> {
    req.validate()?;
    let tree = parse(text);
    let analysis = analyze_tree(text, &tree);
    let declared: Vec<DepEntry> = declarations(&analysis, req);
    if !declared.is_empty() {
        return Ok(PlanOutcome::Declared { entries: declared });
    }
    let style = TupleStyle {
        padded: analysis
            .entries
            .iter()
            .find(|e| e.name.is_some() && e.certain)
            .is_some_and(|e| text[e.span.bytes()].starts_with("{ ")),
    };
    let tuple = dep_tuple(req, style);
    let list_span = match &analysis.shape {
        DepsShape::Literal { list, .. } => *list,
        DepsShape::NotLiteral {
            reason, candidates, ..
        } => {
            return Ok(PlanOutcome::CopyOnly {
                tuple,
                reason: CopyReason::NotLiteral(*reason),
                candidates: candidates.clone(),
            });
        }
        DepsShape::NoDepsKey { project_list } => {
            return Ok(PlanOutcome::CopyOnly {
                tuple,
                reason: CopyReason::NoDepsKey,
                candidates: project_list
                    .iter()
                    .map(|s| Candidate {
                        span: *s,
                        label: "`project/0` (add a `deps:` entry)".to_owned(),
                        is_list: false,
                    })
                    .collect(),
            });
        }
        DepsShape::NoProject => {
            return Ok(PlanOutcome::CopyOnly {
                tuple,
                reason: CopyReason::NoProject,
                candidates: Vec::new(),
            });
        }
    };
    let list = find_list(&tree, list_span);
    let (edits, placement) = insertion(text, list, &analysis.entries, req.app_name(), &tuple);
    let new_text = apply(text, &edits);
    let preview = preview(text, &new_text, &edits);
    Ok(PlanOutcome::Edit(EditPlan {
        tuple,
        edits,
        placement,
        base_len: text.len(),
        base_hash: ide_doc::content_hash(text.as_bytes()),
        new_text,
        preview,
    }))
}

/// The `list` node the analysis found at `list_span`.
pub(crate) fn find_list(tree: &tree_sitter::Tree, list_span: ide_index::Span) -> Node<'_> {
    tree.root_node()
        .descendant_for_byte_range(list_span.start_byte as usize, list_span.end_byte as usize)
        .and_then(|mut n| {
            while n.kind() != "list" || n.byte_range() != list_span.bytes() {
                n = n.parent()?;
            }
            Some(n)
        })
        .expect("the analysed list is in the tree")
}

fn declarations(a: &DepsAnalysis, req: &AddRequest) -> Vec<DepEntry> {
    a.entries
        .iter()
        .filter(|e| {
            e.package() == Some(req.package.as_str()) || e.name.as_deref() == Some(req.app_name())
        })
        .cloned()
        .collect()
}

// ----- text helpers -----

fn line_start(t: &str, at: usize) -> usize {
    t[..at].rfind('\n').map_or(0, |p| p + 1)
}

/// End of the line containing `at`, before its `\n` (and `\r`).
fn line_end(t: &str, at: usize) -> usize {
    let e = t[at..].find('\n').map_or(t.len(), |p| at + p);
    if e > at && t.as_bytes()[e - 1] == b'\r' {
        e - 1
    } else {
        e
    }
}

fn indent_at(t: &str, at: usize) -> &str {
    let ls = line_start(t, at);
    let line = &t[ls..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn first_on_line(t: &str, at: usize) -> bool {
    t[line_start(t, at)..at].trim().is_empty()
}

fn same_line(t: &str, a: usize, b: usize) -> bool {
    let (a, b) = (a.min(b), a.max(b));
    !t[a..b].contains('\n')
}

/// `mix format`'s default line length.
const LINE_LENGTH: usize = 98;

/// The insertion edits and where the element goes.
fn insertion(
    t: &str,
    list: Node<'_>,
    entries: &[DepEntry],
    name: &str,
    tuple: &str,
) -> (Vec<TextEdit>, Placement) {
    let nl = if t.contains("\r\n") { "\r\n" } else { "\n" };
    let open = list.start_byte();
    let close = list.end_byte() - 1; // the `]`
    let parts = named(list);
    let comments: Vec<Node<'_>> = parts
        .iter()
        .copied()
        .filter(|c| c.kind() == "comment")
        .collect();
    let ins = |at: usize, text: String| TextEdit {
        range: at..at,
        text,
    };

    let Some(last) = entries.last() else {
        // Empty list (possibly with comments, like `mix new`'s template).
        if let Some(c) = comments.last()
            && !same_line(t, open, c.start_byte())
        {
            let indent = indent_at(t, c.start_byte()).to_owned();
            let at = line_end(t, c.end_byte());
            return (
                vec![ins(at, format!("{nl}{indent}{tuple}"))],
                Placement::Empty,
            );
        }
        if first_on_line(t, open) {
            let li = indent_at(t, open);
            let unit = if li.contains('\t') { "\t" } else { "  " };
            let text = format!("{nl}{li}{unit}{tuple}{nl}{li}");
            let edit = TextEdit {
                range: open + 1..close,
                text,
            };
            return (vec![edit], Placement::Empty);
        }
        let edit = TextEdit {
            range: open + 1..close,
            text: tuple.to_owned(),
        };
        return (vec![edit], Placement::Empty);
    };

    let starts: Vec<usize> = entries.iter().map(|e| e.span.start_byte as usize).collect();
    let multi_line = !same_line(t, open, starts[0]) && starts.iter().all(|s| first_on_line(t, *s));
    let single_line = same_line(t, open, close);
    // Alphabetical order is kept only when the list is visibly sorted (two or more names).
    let names: Option<Vec<&str>> = entries
        .iter()
        .map(|e| e.name.as_deref().filter(|_| e.certain))
        .collect();
    let sorted_pos = names
        .filter(|n| n.len() >= 2 && n.windows(2).all(|w| w[0] <= w[1]))
        .and_then(|n| n.iter().position(|x| *x > name));
    let comma_after_last = {
        let mut c = list.walk();
        list.children(&mut c)
            .find(|n| n.kind() == "," && n.start_byte() >= last.span.end_byte as usize)
            .map(|n| n.end_byte())
    };
    // Separator between the last two elements, when it is only a comma and whitespace.
    let sep = (entries.len() >= 2)
        .then(|| {
            let a = &entries[entries.len() - 2];
            &t[a.span.end_byte as usize..last.span.start_byte as usize]
        })
        .filter(|s| s.trim() == ",")
        .unwrap_or(", ");

    // A one-line list alone on its line (`defp deps do [ … ] end`) that would grow past
    // the formatter's line length is laid out one element per line, as `mix format` would
    // lay it out; only whitespace inside the brackets changes (ADR 0232).
    let line_end_close = line_end(t, close);
    if single_line
        && comments.is_empty()
        && first_on_line(t, open)
        && t[close + 1..line_end_close].trim().is_empty()
    {
        let width = t[line_start(t, open)..line_end_close].chars().count()
            + sep.chars().count()
            + tuple.chars().count();
        if width > LINE_LENGTH {
            let li = indent_at(t, open);
            let unit = if li.contains('\t') { "\t" } else { "  " };
            let pos = sorted_pos.unwrap_or(entries.len());
            let mut items: Vec<&str> = entries.iter().map(|e| &t[e.span.bytes()]).collect();
            items.insert(pos, tuple);
            let mut text = String::new();
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    text.push(',');
                }
                text.push_str(&format!("{nl}{li}{unit}{it}"));
            }
            text.push_str(nl);
            text.push_str(li);
            let placement = match entries.get(pos) {
                Some(e) if sorted_pos.is_some() => Placement::Sorted {
                    before: e.name.clone().unwrap_or_default(),
                },
                _ => Placement::Appended,
            };
            let edit = TextEdit {
                range: open + 1..close,
                text,
            };
            return (vec![edit], placement);
        }
    }

    if let Some(pos) = sorted_pos
        && (multi_line || single_line)
    {
        let before = entries[pos].name.clone().unwrap_or_default();
        let at = starts[pos];
        if multi_line {
            // Above the element and the comment lines directly attached to it.
            let prev_end = if pos == 0 {
                open + 1
            } else {
                entries[pos - 1].span.end_byte as usize
            };
            let mut ls = line_start(t, at);
            while ls > 0 {
                let pls = line_start(t, ls - 1);
                let line = t[pls..ls].trim();
                if pls > prev_end && line.starts_with('#') {
                    ls = pls;
                } else {
                    break;
                }
            }
            let indent = indent_at(t, at);
            return (
                vec![ins(ls, format!("{indent}{tuple},{nl}"))],
                Placement::Sorted { before },
            );
        }
        return (
            vec![ins(at, format!("{tuple}{sep}"))],
            Placement::Sorted { before },
        );
    }

    let last_end = last.span.end_byte as usize;
    if multi_line || (!single_line && first_on_line(t, last.span.start_byte as usize)) {
        let indent = indent_at(t, last.span.start_byte as usize).to_owned();
        // End of the line (after any comment on it), or the `]` if it shares the line.
        let eol = |from: usize| {
            let e = line_end(t, from);
            if close >= from && close < e { close } else { e }
        };
        if let Some(c) = comma_after_last {
            return (
                vec![ins(eol(c), format!("{nl}{indent}{tuple},"))],
                Placement::Appended,
            );
        }
        let at = eol(last_end);
        let line = format!("{nl}{indent}{tuple}");
        let edits = if at == last_end {
            vec![ins(last_end, format!(",{line}"))]
        } else {
            vec![ins(last_end, ",".to_owned()), ins(at, line)]
        };
        return (edits, Placement::Appended);
    }
    // One line (or a mixed layout): continue the line.
    match comma_after_last {
        Some(c) => {
            let space = if sep.ends_with(' ') { " " } else { "" };
            (
                vec![ins(c, format!("{space}{tuple},"))],
                Placement::Appended,
            )
        }
        None => (
            vec![ins(last_end, format!("{sep}{tuple}"))],
            Placement::Appended,
        ),
    }
}

pub(crate) fn preview(old: &str, new: &str, edits: &[TextEdit]) -> Preview {
    let first = edits.first().map_or(0, |e| e.range.start);
    let last = edits.last().map_or(0, |e| e.range.end);
    let ls = line_start(old, first);
    let le = line_end(old, last);
    let delta: isize = edits
        .iter()
        .map(|e| e.text.len() as isize - e.range.len() as isize)
        .sum();
    let after_range = ls..(le as isize + delta) as usize;
    let mut inserted = Vec::new();
    let mut shift: isize = 0;
    for e in edits {
        let s = (e.range.start as isize + shift) as usize - ls;
        if !e.text.is_empty() {
            inserted.push(s..s + e.text.len());
        }
        shift += e.text.len() as isize - e.range.len() as isize;
    }
    Preview {
        first_line: old[..ls].matches('\n').count() as u32,
        before: old[ls..le].to_owned(),
        after: new[after_range.clone()].to_owned(),
        after_range,
        inserted,
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::disallowed_macros)] // HOT-OK: tests only
mod safety_tests {
    use super::*;

    /// VSC-02/03, JB-15 (ADR 1070): this writer goes through ide-write. A write that cannot
    /// finish (RLIMIT_FSIZE in a child, standing in for a full disk) leaves the file; a
    /// symbolic link is written through and kept; a read-only file is refused.
    #[cfg(unix)]
    #[test]
    fn safe_write_full_disk_keeps_the_file() {
        ide_write::fault::in_child(
            "planner::plan::safety_tests::safe_write_full_disk_keeps_the_file",
            || {
                let d =
                    std::env::temp_dir().join(format!("hh-safe-hex-full-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&d);
                std::fs::create_dir_all(&d).unwrap();
                let p = d.join("big.ex");
                let original = vec![b'o'; 88_000];
                std::fs::write(&p, &original).unwrap();
                ide_write::fault::limit_file_size(32_768);
                let text = "n".repeat(90_000);
                let r = write_atomic(&p, text.as_bytes());
                let now = std::fs::read(&p).unwrap();
                let _ = std::fs::remove_dir_all(&d);
                assert!(r.is_err(), "the write cannot fit");
                assert!(now == original, "the file is now {} bytes", now.len());
            },
        );
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_symlink_and_read_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let d = std::env::temp_dir().join(format!("hh-safe-hex-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("real")).unwrap();
        let real = d.join("real/a.ex");
        std::fs::write(&real, "old\n").unwrap();
        let link = d.join("a.ex");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let text = "new\n".to_owned();
        let r = write_atomic(&link, text.as_bytes());
        assert!(r.is_ok());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new\n");
        let ro = d.join("ro.ex");
        std::fs::write(&ro, "ro\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o444)).unwrap();
        let text = "changed\n".to_owned();
        let r = write_atomic(&ro, text.as_bytes());
        let now = std::fs::read_to_string(&ro).unwrap();
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_err(), "a read-only file is refused");
        assert_eq!(now, "ro\n");
    }
}
