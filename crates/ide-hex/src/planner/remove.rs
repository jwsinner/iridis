//! Planning the `mix.exs` edit for "Remove dependency" (C-15; ADR 0440): delete the
//! dependency's element from a literal `deps` list with the smallest edit that keeps the
//! list's layout, or say where the declaration is when the IDE must not edit.
//!
//! The plan is an [`EditPlan`] like an insertion's, so the preview is byte-identical to the
//! applied edit by construction and the same apply paths (editor undo group,
//! [`EditPlan::apply_to_disk`], `DepTransaction::apply`) serve both.
//!
//! Rules (ADR 0440):
//! - **Own lines** (the element starts its line and nothing but its comma and a same-line
//!   comment follows it on its last line): those lines go, whole. Whole-line comments above
//!   or below it stay (a commented-out dependency above an element is not its comment).
//! - **Shared line**: the element and the separator to the next element on the same line go
//!   (`[a, b, c]` → `[a, c]`); for the last element, the separator from the previous one
//!   (`[a, b]` → `[a]`), so a trailing comma stays.
//! - **Last element without a trailing comma**: the comma after the previous element goes
//!   too, so the list keeps its no-trailing-comma style.
//! - **Only element**: `[]` when no comment is left inside, else only its lines go.
//! - The result is parsed again; if it is not a literal list with exactly one element fewer
//!   and no new syntax errors, nothing is edited ([`ManualReason::Unsafe`]).

use std::ops::Range;

use tree_sitter::Node;

use super::analyze::{Candidate, DepEntry, DepsShape, NotLiteral, analyze_tree, named, parse};
use super::plan::{EditPlan, Placement, RequestError, TextEdit, apply, find_list, preview};

/// Why only the declaration's location is shown (W12 step 6, for removal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManualReason {
    /// `deps` is not a single list literal.
    NotLiteral(NotLiteral),
    /// The element names the dependency through a helper call (`dep(:jason)`): it is
    /// probably the declaration, but the IDE cannot be sure.
    Uncertain,
    /// The list declares it more than once.
    Duplicate,
    /// The edit would not leave a well-formed list (an unusual layout); edit by hand.
    Unsafe,
}

impl ManualReason {
    /// One sentence for the UI.
    pub fn describe(&self) -> &'static str {
        match self {
            Self::NotLiteral(r) => r.describe(),
            Self::Uncertain => "the dependency is built by a helper call",
            Self::Duplicate => "the dependency is declared more than once",
            Self::Unsafe => "the deps list has a layout Iridis does not edit",
        }
    }
}

/// The planner's answer for a removal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoveOutcome {
    /// Delete the element: preview and apply `plan` (its `tuple` is the removed element's
    /// text, `placement` is [`Placement::Removed`]).
    Edit {
        /// The edit.
        plan: Box<EditPlan>,
        /// The element removed.
        entry: DepEntry,
    },
    /// This `mix.exs` does not declare the dependency.
    NotDeclared,
    /// Nothing is edited: show the reason, the declarations found (Go to) and the places
    /// `deps` comes from.
    ManualOnly {
        /// Why.
        reason: ManualReason,
        /// The declaring elements found (may be empty when `deps` is built in a way the
        /// IDE cannot read).
        entries: Vec<DepEntry>,
        /// Places to highlight.
        candidates: Vec<Candidate>,
    },
}

fn name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// Plans removing the dependency `name` (its app name, or its Hex package when the tuple
/// has `hex:`) from the `mix.exs` source `text` (BOM excluded). Text only: safe untrusted.
pub fn plan_remove(text: &str, name: &str) -> Result<RemoveOutcome, RequestError> {
    if !name_ok(name) {
        return Err(RequestError::PackageName(name.to_owned()));
    }
    let tree = parse(text);
    let analysis = analyze_tree(text, &tree);
    let declared: Vec<DepEntry> = analysis.declarations(name).cloned().collect();
    let list_span = match &analysis.shape {
        DepsShape::Literal { list, .. } => *list,
        DepsShape::NotLiteral {
            reason, candidates, ..
        } => {
            // Declared somewhere in what `deps` reaches, or built in a way the IDE cannot
            // read: either way the user edits, with the places shown.
            return Ok(RemoveOutcome::ManualOnly {
                reason: ManualReason::NotLiteral(*reason),
                entries: declared,
                candidates: candidates.clone(),
            });
        }
        DepsShape::NoDepsKey { .. } | DepsShape::NoProject => {
            return Ok(RemoveOutcome::NotDeclared);
        }
    };
    let manual = |reason, entries| {
        Ok(RemoveOutcome::ManualOnly {
            reason,
            entries,
            candidates: vec![Candidate {
                span: list_span,
                label: "deps list".to_owned(),
                is_list: true,
            }],
        })
    };
    let entry = match declared.as_slice() {
        [] => return Ok(RemoveOutcome::NotDeclared),
        [one] if one.certain => one.clone(),
        [_] => return manual(ManualReason::Uncertain, declared),
        _ => return manual(ManualReason::Duplicate, declared),
    };
    let Some(i) = analysis.entries.iter().position(|e| e.span == entry.span) else {
        return manual(ManualReason::Unsafe, declared);
    };
    let list = find_list(&tree, list_span);
    let edits = removal(text, list, &analysis.entries, i);
    let new_text = apply(text, &edits);
    // Never hand out an edit that breaks the list (ADR 0440: checked, not assumed).
    let after = analyze_tree(&new_text, &parse(&new_text));
    let well_formed = matches!(after.shape, DepsShape::Literal { .. })
        && after.entries.len() + 1 == analysis.entries.len()
        && (!after.has_errors || analysis.has_errors)
        && after.declarations(name).next().is_none();
    if !well_formed {
        return manual(ManualReason::Unsafe, declared);
    }
    let preview = preview(text, &new_text, &edits);
    let plan = EditPlan {
        tuple: text[entry.span.bytes()].to_owned(),
        edits,
        placement: Placement::Removed {
            name: entry.name.clone().unwrap_or_default(),
        },
        base_len: text.len(),
        base_hash: ide_doc::content_hash(text.as_bytes()),
        new_text,
        preview,
    };
    Ok(RemoveOutcome::Edit {
        plan: Box::new(plan),
        entry,
    })
}

// ----- text helpers -----

fn line_start(t: &str, at: usize) -> usize {
    t[..at].rfind('\n').map_or(0, |p| p + 1)
}

/// Start of the line after the one containing `at` (or the end of the text).
fn next_line(t: &str, at: usize) -> usize {
    t[at..].find('\n').map_or(t.len(), |p| at + p + 1)
}

/// End of the line containing `at`, before its `\n`.
fn line_end(t: &str, at: usize) -> usize {
    t[at..].find('\n').map_or(t.len(), |p| at + p)
}

fn first_on_line(t: &str, at: usize) -> bool {
    t[line_start(t, at)..at].trim().is_empty()
}

fn one_line(t: &str, r: Range<usize>) -> bool {
    !t[r].contains('\n')
}

/// The deletion edits for element `i` of `list` (rules in the module docs).
fn removal(t: &str, list: Node<'_>, entries: &[DepEntry], i: usize) -> Vec<TextEdit> {
    let open = list.start_byte();
    let close = list.end_byte() - 1; // the `]`
    let n = entries.len();
    let span = |k: usize| entries[k].span.start_byte as usize..entries[k].span.end_byte as usize;
    let commas: Vec<Range<usize>> = {
        let mut c = list.walk();
        list.children(&mut c)
            .filter(|n| n.kind() == ",")
            .map(|n| n.byte_range())
            .collect()
    };
    let comments: Vec<Range<usize>> = named(list)
        .into_iter()
        .filter(|c| c.kind() == "comment")
        .map(|c| c.byte_range())
        .collect();
    // The comma right after element `k` (before the next element or the `]`).
    let comma_after = |k: usize| {
        let lo = span(k).end;
        let hi = if k + 1 < n { span(k + 1).start } else { close };
        commas
            .iter()
            .find(|c| c.start >= lo && c.end <= hi)
            .cloned()
    };
    let has_comment = |r: Range<usize>| {
        comments
            .iter()
            .any(|c| c.start >= r.start && c.end <= r.end)
    };
    let del = |r: Range<usize>| TextEdit {
        range: r,
        text: String::new(),
    };
    let (s, e) = (span(i).start, span(i).end);
    let own_comma = comma_after(i);
    let after = own_comma.as_ref().map_or(e, |c| c.end);
    // The previous element's comma, when this one is last and has none of its own.
    let prev_comma = (i + 1 == n && own_comma.is_none() && i > 0)
        .then(|| comma_after(i - 1))
        .flatten();

    if n == 1 && comments.is_empty() {
        // Nothing left inside: `[]`, as `mix format` writes an empty list.
        return vec![del(open + 1..close)];
    }
    // The element's own lines.
    let rest = &t[after..line_end(t, after)];
    let rest = rest.trim_end_matches('\r').trim();
    let close_on_line = close >= after && close < line_end(t, after);
    if first_on_line(t, s) && (rest.is_empty() || rest.starts_with('#')) && !close_on_line {
        let mut edits = Vec::new();
        if let Some(c) = prev_comma {
            edits.push(del(c));
        }
        edits.push(del(line_start(t, s)..next_line(t, after)));
        return edits;
    }
    // Shares a line with the next element: the element and the separator after it.
    if i + 1 < n && one_line(t, e..span(i + 1).start) {
        return vec![del(s..span(i + 1).start)];
    }
    // Shares a line with the previous one, or is last with `]` on its line: the separator
    // before it and the element (a trailing comma, or this element's comma, stays after
    // the previous element).
    if i > 0 && (one_line(t, span(i - 1).end..s) || i + 1 == n) && !has_comment(span(i - 1).end..s)
    {
        return vec![del(span(i - 1).end..e)];
    }
    // First after `[` with the next element on a later line: up to the next element when
    // only whitespace is between them.
    if i + 1 < n && !has_comment(e..span(i + 1).start) {
        return vec![del(s..span(i + 1).start)];
    }
    // Anything else: the element and its own comma; the previous comma if it was last.
    let mut edits = Vec::new();
    if let Some(c) = prev_comma {
        edits.push(del(c));
    }
    edits.push(del(s..after));
    edits
}
