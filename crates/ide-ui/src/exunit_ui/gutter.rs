//! Gutter markers of test files (D-01/D-02 GUI, ADR 0271): one icon on each module,
//! `describe` and test line, showing the latest result (or that it can be run), and a run
//! button: a click on the icon runs what is declared on that line.
//!
//! Markers are computed from the catalog for open test files only, when the catalog's
//! results or structure change (at most once per frame), in one pass over the file's
//! nodes. The editor asks the provider for its visible rows each frame (a binary search).

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;
use ide_exunit::{Catalog, Live, NodeId, NodeKind, ResultStatus};

/// What a line's icon says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Never ran (or no result kept): a run button.
    Run,
    /// Waiting in a run that started.
    Pending,
    /// Running now.
    Running,
    /// Passed (every test below it, for modules and describes).
    Passed,
    /// Failed (any test below it).
    Failed,
    /// Skipped, excluded, not run or interrupted, without failures.
    Other,
}

impl Mark {
    /// The icon and its color.
    pub fn icon(self, cx: &App) -> (&'static str, Hsla) {
        let t = cx.theme();
        match self {
            Mark::Run => ("icons/circle-play.svg", t.muted_foreground),
            Mark::Pending => ("icons/circle-dashed.svg", t.muted_foreground),
            Mark::Running => ("icons/loader-circle.svg", t.info),
            Mark::Passed => ("icons/circle-check.svg", t.success),
            Mark::Failed => ("icons/circle-x.svg", t.danger),
            Mark::Other => ("icons/circle-minus.svg", t.warning),
        }
    }

    fn combine(self, other: Mark) -> Mark {
        use Mark::*;
        let rank = |m: Mark| match m {
            Running => 6,
            Failed => 5,
            Pending => 4,
            Other => 3,
            Passed => 2,
            Run => 1,
        };
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

/// The mark of one test node (its own result and live state).
pub fn test_mark(c: &Catalog, id: NodeId) -> Mark {
    let n = c.node(id);
    match n.live {
        Some(Live::Running(_)) => return Mark::Running,
        Some(Live::Pending(_)) => return Mark::Pending,
        None => {}
    }
    match n.result.as_ref().map(|r| r.status) {
        // Not selected by a run and no earlier result: still "never ran".
        None | Some(ResultStatus::Excluded | ResultStatus::NotRun) => Mark::Run,
        Some(ResultStatus::Passed) => Mark::Passed,
        Some(s) if s.is_failure() => Mark::Failed,
        Some(_) => Mark::Other,
    }
}

/// Aggregated marks of every node (modules and describes take the worst of their tests),
/// indexed by node ID: each test's mark is folded into its ancestors (at most three).
pub fn aggregate(c: &Catalog, out: &mut Vec<Option<Mark>>) {
    let nodes = c.nodes();
    out.clear();
    out.resize(nodes.len(), None);
    for (i, n) in nodes.iter().enumerate() {
        if !n.alive || !n.is_test() {
            continue;
        }
        let m = test_mark(c, NodeId(i as u32));
        out[i] = Some(m);
        let mut p = n.parent;
        while let Some(x) = p {
            let slot = &mut out[x.0 as usize];
            *slot = Some(slot.map_or(m, |y| y.combine(m)));
            p = nodes[x.0 as usize].parent;
        }
    }
}

/// The markers of the test file at `path`: `(zero-based row, mark)`, sorted by row; one
/// per line (the innermost node of a line wins).
pub fn marks_for(c: &Catalog, agg: &[Option<Mark>], path: &Path, out: &mut Vec<(usize, Mark)>) {
    out.clear();
    let Some(f) = c.file_id(path) else {
        return;
    };
    for (i, n) in c.nodes().iter().enumerate() {
        if !n.alive || n.file() != Some(f) {
            continue;
        }
        let Some(line) = n.line().filter(|l| *l > 0) else {
            continue;
        };
        let mark = agg.get(i).copied().flatten().unwrap_or(Mark::Run);
        out.push((line as usize - 1, mark));
    }
    out.sort_by_key(|(r, _)| *r);
    out.dedup_by_key(|(r, _)| *r);
}

/// The node a click on the marker of `row` (zero-based) runs: the innermost node declared
/// on that line.
pub fn node_on_row(c: &Catalog, path: &Path, row: usize) -> Option<NodeId> {
    let f = c.file_id(path)?;
    let line = row as u32 + 1;
    c.nodes()
        .iter()
        .enumerate()
        .filter(|(_, n)| n.alive && n.file() == Some(f) && n.line() == Some(line))
        .max_by_key(|(_, n)| match n.kind {
            NodeKind::Module => 0,
            NodeKind::Describe => 1,
            _ => 2,
        })
        .map(|(i, _)| NodeId(i as u32))
}
