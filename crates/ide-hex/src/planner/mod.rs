//! The dependency edit planner (C-12; PK-02, W12 steps 4–6; ADR 0232).
//!
//! - [`analyze`]: where a `mix.exs`'s deps come from and what it declares.
//! - [`plan_add`]: the insertion, the route to an existing declaration, or the tuple to
//!   copy with candidate locations.
//! - [`plan_remove`]: the deletion of a dependency's element (C-15), or where its
//!   declaration is when the IDE must not edit.
//! - [`targets`]: which `mix.exs` files can receive a dependency (umbrella root, children).
//!
//! Everything here reads text; nothing executes, so it works in untrusted projects.

mod analyze;
mod plan;
mod remove;
mod targets;

pub use analyze::{Candidate, DepEntry, DepsAnalysis, DepsShape, ListHome, NotLiteral, analyze};
pub(crate) use plan::write_atomic;
pub use plan::{
    AddRequest, Conflict, CopyReason, EditPlan, Placement, PlanOutcome, Preview, RequestError,
    TextEdit, TupleStyle, add_all, add_plain_deps, dep_tuple, plan_add,
};
pub use remove::{ManualReason, RemoveOutcome, plan_remove};
pub use targets::{
    MixCommand, Target, TargetKind, clean_command, default_target, mix_command, targets,
    unlock_command,
};
