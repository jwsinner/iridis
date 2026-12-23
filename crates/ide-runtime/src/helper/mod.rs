//! Host side of the Erlang runtime helper (spec §8.8, ticket A-12).
//!
//! The helper (`helper/` in the repository) is an Erlang application loaded into the user's
//! development VM; it connects back over the framed channel ([`crate::channel`]) and answers
//! read-only requests: VM identity, running applications, supervisor children, process
//! metadata, `sys:get_state` snapshots and the node list. Everything it sends is bounded
//! before encoding (depth 8, 100 elements per collection, 4 KiB per binary, 1 MiB per
//! response), type-tagged ETF, with secret-named fields masked.
//!
//! # Lifecycle
//!
//! 1. [`HelperDist::install`] puts the embedded beams in a cache directory (once).
//! 2. [`RuntimeListener::bind`], then [`RuntimeListener::launch`] a
//!    [`CommandSpec`](ide_proc::CommandSpec) (`mix run`, `iex -S mix`, `mix phx.server`) for
//!    a trusted project: it requires the project's [`ide_mix::TrustedProject`] token (spec
//!    §9.2, G9), injects the helper and spawns through the token.
//! 3. [`RuntimeListener::accept`] → [`RuntimeSession`] (with the VM's [`NodeInfo`]).
//!    If it fails, the app keeps running uninstrumented; show [`AttachError`].
//! 4. Requests through [`RuntimeSession::client`]: `applications`, `children`, `processes`,
//!    `state` return a [`PendingReply`] to `wait` on or `poll` from the UI thread.
//!    [`RuntimeSession::nodes`] reconciles the node list.
//! 5. [`RuntimeSession::detach`]; or the VM exits and requests fail with
//!    [`RuntimeError::TargetDown`].
//!
//! Decisions: ADRs 0100 (payload encoding), 0101 (process architecture), 0102 (bounds),
//! 0103 (masking), 0104 (methods and schema), 0105 (loading), 0106 (shipping).

pub mod clause;
pub mod debug_launch;
pub mod inspect;
mod launch;
pub mod live;
pub mod log;
pub mod model;
mod nodes;
mod protocol;
pub mod render;
mod run;
mod session;
pub mod source;
pub mod term;

pub use launch::{
    BEAMS, HELPER_VSN, HelperDist, InjectError, RESTORE_VAR, beams_hash, default_cache_dir,
    effective_erl_aflags, injection_env, instrument,
};
pub use nodes::{NodeTable, OwnNode, Peer};
pub use protocol::{
    Application, Applications, Behaviour, CAP_CLAUSE, CAP_DEBUG, CAP_INCREMENTAL, CAP_LIVE,
    CAP_LOG, CAP_NODE_EVENTS, CAP_PROCESSES, CAP_SCRATCH, CAP_SOURCE, CAP_STATE, CAP_STATE_PATH,
    ChildProcess, ChildRow, ChildType, Children, ChildrenOptions, ChildrenUpdate, DeltaBase,
    Distribution, ENV_PREFIX, FunctionSource, LoadStatus, Mfa, ModuleSource, NodeEvent, NodeInfo,
    NodeSnapshot, ObjectCode, OwnedPid, PROCESSES_DEFAULT_TIMEOUT, PROTOCOL, PROTOCOL_VERSION,
    PathStep, PeerKind, ProcRef, ProcessList, ProcessOptions, ProcessRow, ProcessSelection,
    ProcessStatus, RuntimeError, SOURCE_LIMIT, STREAMS, SourceInfo, StateOptions, StateSnapshot,
    Target, TermPart, code, method,
};
pub use run::{
    Connection, LaunchMode, RunIdentity, RunOptions, RunState, RunStatus, RuntimeRun, Stdio,
    Uninstrumented, plain_spec,
};
pub use session::{
    AttachError, DEBUG_LANE_BYTES, DEBUG_LANE_ITEMS, DebugEvent, DebugLane, DebugReply,
    LaunchError, PendingReply, ReplyTimes, RuntimeClient, RuntimeListener, RuntimeSession,
    channel_config, take_reply_times,
};
pub use term::{AtomId, CutReason, DecodeError, NodeId, Pid, Port, Term, TermKind, TermTree};
