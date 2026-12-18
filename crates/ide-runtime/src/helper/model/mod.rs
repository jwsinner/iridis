//! Host-side models of the runtime workspace (ticket E-02; ADRs 0292, 0293): the
//! supervision tree and the process table, kept across refreshes and updated
//! incrementally, plus the refresh drivers that issue the requests.
//!
//! The models are plain data for the GUI (no channel handles inside); the drivers take a
//! [`RuntimeClient`] and block, so the GUI runs them on a background thread and swaps the
//! result in, or issues the same requests itself with [`SupervisionTree::plan`] and
//! [`PendingReply::poll`](crate::helper::PendingReply::poll).

mod procs;
mod symbols;
mod tree;

use std::time::{Duration, Instant};

pub use procs::{ApplyError, ApplyStats, Parent, PidKey, ProcRow, ProcessTable, SymMfa};
pub use symbols::{Sym, Symbols};
pub use tree::{
    ChildState, Expansion, NodeKind, PlannedRequest, SupervisionTree, TreeNode, TreeNodeId,
    TreeStats,
};

use super::protocol::{
    CAP_INCREMENTAL, ChildrenOptions, ChildrenUpdate, ProcessOptions, ProcessSelection,
    RuntimeError,
};
use super::session::RuntimeClient;

/// Requests a driver keeps in flight at once (well under the channel's in-flight limit).
pub const MAX_PARALLEL: usize = 16;

/// Which supervisors a tree refresh expands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpandPolicy {
    /// Only those the user expanded ([`SupervisionTree::expand`]).
    AsMarked,
    /// Every supervisor down to this depth below the applications.
    All {
        /// Levels below an application (1 = top supervisors).
        max_depth: u32,
    },
}

/// What one tree refresh did.
#[derive(Clone, Copy, Debug, Default)]
pub struct TreeRefresh {
    /// Model counts (answers, unchanged, rows, restarts, ...).
    pub stats: TreeStats,
    /// Wall time, including the application list.
    pub elapsed: Duration,
}

/// One refresh of the supervision tree: the application list, then every expanded
/// supervisor, incrementally when the helper supports it (an unchanged supervisor sends
/// nothing and is not called), [`MAX_PARALLEL`] requests at a time. Errors of single
/// expansions are recorded on their nodes ([`Expansion::Failed`]); only a failure of the
/// application list or of the session is returned.
pub fn refresh_tree(
    client: &RuntimeClient,
    tree: &mut SupervisionTree,
    opts: &ChildrenOptions,
    policy: ExpandPolicy,
) -> Result<TreeRefresh, RuntimeError> {
    let t0 = Instant::now();
    tree.begin_refresh();
    let apps = client.applications()?.wait()?;
    tree.apply_applications(&apps);
    let incremental = client.capabilities() & CAP_INCREMENTAL != 0;
    loop {
        if let ExpandPolicy::All { max_depth } = policy {
            tree.expand_all(max_depth);
        }
        let plan = tree.plan();
        if plan.is_empty() {
            break;
        }
        for chunk in plan.chunks(MAX_PARALLEL) {
            let mut pending = Vec::with_capacity(chunk.len());
            for p in chunk {
                pending.push(if incremental {
                    client
                        .children_if_changed(&p.target, opts, p.stamp)
                        .map(Either::Update)
                } else {
                    client.children(&p.target, opts).map(Either::Full)
                });
            }
            for (p, r) in chunk.iter().zip(pending) {
                let answer = match r {
                    Ok(Either::Update(r)) => r.wait(),
                    Ok(Either::Full(r)) => r.wait().map(ChildrenUpdate::Changed),
                    Err(e) => Err(e),
                };
                if let Err(RuntimeError::TargetDown(r)) = answer {
                    return Err(RuntimeError::TargetDown(r));
                }
                tree.apply_children(p.node, answer);
            }
        }
    }
    Ok(TreeRefresh {
        stats: tree.stats(),
        elapsed: t0.elapsed(),
    })
}

enum Either<A, B> {
    Update(A),
    Full(B),
}

/// One refresh of a process table: an incremental PROCESSES request on the table's
/// stream (a full one if the helper lacks [`CAP_INCREMENTAL`]); if the helper answered
/// relative to a base the table no longer holds, the table resets and asks again in full.
pub fn refresh_processes(
    client: &RuntimeClient,
    table: &mut ProcessTable,
    sel: &ProcessSelection,
    opts: &ProcessOptions,
) -> Result<ApplyStats, RuntimeError> {
    if client.capabilities() & CAP_INCREMENTAL == 0 {
        let list = client.processes(sel, opts)?.wait()?;
        return Ok(table.apply(&list).unwrap_or_default());
    }
    for _ in 0..2 {
        let list = client
            .processes_delta(sel, opts, table.delta_base())?
            .wait()?;
        match table.apply(&list) {
            Ok(s) => return Ok(s),
            Err(ApplyError::BaseMismatch) => table.reset_base(),
        }
    }
    Err(RuntimeError::Busy)
}
