//! Toolchain doctor and installer (ticket C-14): find out whether a working Elixir and
//! Erlang/OTP is available for a project, and if not, install prebuilt ones for the user,
//! verified, without root and without touching shell files unless asked.
//!
//! UI-independent core crate. Blocking functions say so; run them off the UI thread.
//!
//! - [`request`]: what the project asks for (`.tool-versions`, `mise.toml`,
//!   `.elixir-version`), read as data.
//! - [`select`]: the Elixir/OTP pair to install ([`compat`] has the rules).
//! - [`catalog`] and [`platform`]: where each archive comes from and how it is verified.
//! - [`install`]: plan, download, verify, extract, configure, check, roll back.
//! - [`layout`]: the official installer's directory layout (`~/.elixir-install`) and
//!   discovery of what is installed there.
//! - [`resolve`]: plugs those installs into ADR 0051 resolution as the last layer.
//! - [`doctor`]: the doctor view's model.
//! - [`profile`]: the opt-in "add to my shell profile" edit.
//!
//! Decisions: ADRs 0380–0387. Consent rule (spec §9.2, G9): nothing is downloaded or
//! installed except from an explicit user action; a project's version files only choose
//! what to suggest.

pub mod catalog;
pub mod compat;
pub mod doctor;
pub mod extract;
pub mod install;
pub mod layout;
pub mod net;
pub mod platform;
pub mod profile;
pub mod request;
pub mod resolve;
pub mod select;

pub use catalog::{Catalog, Tool};
pub use install::{Cancel, InstallError, Installer, Outcome, Plan, Progress, Step};
pub use layout::{Installed, Installs, Layout};
pub use platform::Platform;
pub use request::Requested;
pub use select::{Selection, select};
