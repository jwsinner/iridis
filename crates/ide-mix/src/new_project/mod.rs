//! New Project (ticket C-16; ADRs 0480–0487): an Initializr for Elixir. The UI-free half
//! of the wizard: what the user chose ([`spec::Spec`]), the plan made from it with the
//! exact command lines ([`spec::plan`]), name checks ([`names`]), what is installed
//! ([`archives`]), the file tree the generator will write ([`tree`]), staging beside the
//! target ([`stage`]) and running it all with Cancel ([`run`]).
//!
//! - **Templates:** `mix new` (`--sup`, `--umbrella`, `--module`), `mix phx.new` (database,
//!   adapter, HTML/LiveView, Tailwind, esbuild, mailer, dashboard, Gettext, binary IDs,
//!   umbrella, `AGENTS.md`) and `mix igniter.new` when a chosen package has an Igniter
//!   installer (`--install`, `--with phx.new --with-args=…`).
//! - **Shown equals run:** the command the wizard shows is [`spec::MixCommand::display`] of
//!   the same arguments [`run::run_mix`] passes to the supervisor.
//! - **Nothing runs without a click:** generators and installers run package code, so
//!   every command here is started by the GUI only from an explicit action (G9). The
//!   generator never runs with a working directory whose ancestors' `mix.exs` Mix would
//!   evaluate ([`stage`]).
//! - **Nothing partial:** a cancelled or failed run leaves no folder behind ([`stage`]).

pub mod archives;
pub mod learn;
pub mod names;
pub mod run;
pub mod spec;
pub mod stage;
pub mod tree;

pub use archives::{Archive, Archives, MixPaths};
pub use names::NameError;
pub use run::{Cancel, Event, GenerateError, RunError, Step, generate, run_mix, run_neutral};
pub use spec::{
    Adapter, ArchiveName, Database, Kind, MixCommand, MixOptions, Package, PhoenixOptions,
    PlainDep, Plan, PlanError, Spec, Supported, plan,
};
pub use stage::{StageError, Staging, TargetError, check_target};
