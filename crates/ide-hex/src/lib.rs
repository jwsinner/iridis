//! Hex search, metadata cache, deps edit planner, fetch and rollback.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework.
//!
//! Tickets C-11 (Hex discovery and docs), C-12 (dependency edit planner) and C-13 (fetch
//! and rollback).
//!
//! - [`api`]: the hex.pm HTTP API client: package search, package metadata, releases, with
//!   source and fetch time on every result and an on-disk cache (ADR 0230, 0231).
//! - [`version`]: versions, requirements and the default requirement (ADR 0233).
//! - [`lock`]: `mix.lock` read as text, never evaluated; installed status.
//! - [`docs`]: version-specific HexDocs URLs, installed-dependency docs through
//!   `Code.fetch_docs` (trusted projects only) and sanitized Markdown (ADR 0234).
//! - [`planner`]: the `mix.exs` edit planner (ADR 0232).
//! - [`fetch`]: fetch and rollback (C-13): snapshot, `mix deps.get` through the job queue,
//!   the real lock diff, and W12 step 8's restore offer (ADRs 0312, 0313).
//!
//! Untrusted projects: everything except [`docs::fetch_installed_docs`] and
//! [`fetch::DepTransaction::fetch`] works, because nothing else executes project code (spec
//! §9.2: Hex search and docs browsing are allowed untrusted). The GUI contract is in
//! `crates/ide-hex/README.md`.

pub mod api;
pub mod docs;
pub mod fetch;
pub mod lock;
pub mod planner;
pub mod usage;
pub mod version;

pub use api::{Fetched, HexClient, Provenance};
pub use lock::{InstalledStatus, LockEntry, MixLock, installed_status};
pub use planner::{AddRequest, EditPlan, PlanOutcome, RemoveOutcome, plan_add, plan_remove};
pub use version::{Requirement, Version, default_requirement};

/// Compiles the README examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
