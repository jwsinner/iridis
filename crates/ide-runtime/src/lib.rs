//! Framed channel, runtime helper protocol and node list.
//!
//! UI-independent core crate (tickets.md §4): no dependency on any UI framework. A hot crate
//! (`perf/hot-crates.toml`, ADR 0063): the hot-path code rules of tickets.md §3.4 apply.
//!
//! - [`channel`]: the host side of spec §8.5's framed channel (ticket A-11a), shared by the
//!   ExUnit formatter and the runtime helper.

pub mod channel;
