//! Framed channel, runtime helper protocol and node list.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. A hot crate
//! (`perf/hot-crates.toml`, ADR 0063): the hot-path code rules of tickets.md §3.4 apply.
//!
//! - [`channel`]: the host side of spec §8.5's framed channel (ticket A-11a), shared by the
//!   ExUnit formatter and the runtime helper.
//! - [`helper`]: the host side of the Erlang runtime helper (spec §8.8, ticket A-12):
//!   launch support, typed read-only requests, bounded term trees, the node list.
//! - [`macros`]: the macro viewer's scratch VM, requests, and the mapping between an
//!   expansion and its macro's `unquote`s (ticket C-18).

pub mod channel;
pub mod helper;
pub mod macros;

/// Compiles the README examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
