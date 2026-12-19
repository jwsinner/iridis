//! Generator preview (ticket C-17; ADRs 0510–0517): run `mix phx.gen.*`,
//! `mix ecto.gen.migration` and Igniter tasks against a scratch copy of the project, show
//! what they changed as a reviewable set of new, edited and deleted files, and apply it in
//! one undoable step. The UI-free half; the view is `crates/ide-ui/src/generators/`.
//!
//! - **Form to argv** ([`spec`]): the generator, context, schema, table, fields with
//!   validated types and options become the exact arguments; [`spec::GenSpec::command`]
//!   is what is shown and what runs.
//! - **Scratch copy** ([`scratch`]): a persistent mirror of the project's sources per
//!   project (copied, so the OS clones where it can), with `deps/<dep>` and
//!   `_build/<env>/lib/<dep>` linked read-only to the project's, so a generator that loads
//!   or compiles the project needs no dependency build. The project's own build output
//!   stays in the scratch, so a second preview compiles only what changed.
//! - **Capture** ([`changes`]): after the run, the files that differ from what was copied,
//!   with the project's bytes before and the generator's bytes after. Apply writes exactly
//!   those bytes (migration timestamps included): nothing runs again.
//! - **Apply and undo** ([`changes::ChangeSet::apply`], [`changes::Applied::undo`]): every
//!   file is checked against the preview's `before` first; then all are written, or none.
//!   Undo restores each file that is still exactly what apply wrote and deletes the files
//!   apply created.
//! - **Post-steps** ([`steps`]): the instructions generators print ("add the routes to
//!   router.ex", "run mix ecto.migrate", "re-fetch your dependencies") as data, with the
//!   file, the snippet and the command.
//! - **Running** ([`run`]): through the job queue's reservation (the RUN dock shows it,
//!   trust revocation stops it), with the project's trust token; questions the generator
//!   asks on stdin are passed to the caller. An untrusted project runs nothing.

pub mod catalog;
pub mod changes;
pub mod fields;
pub mod run;
pub mod scratch;
pub mod spec;
pub mod steps;

pub use catalog::{Available, Installer, discover};
pub use changes::{
    Applied, ApplyError, ChangeKind, ChangeSet, Conflict, ConflictReason, FileChange, UndoReport,
};
pub use fields::{Field, FieldError, FieldType, SIMPLE_TYPES};
pub use run::{Control, Preview, PreviewError, PreviewEvent, PreviewRequest, Stage, preview};
pub use scratch::{Scratch, ScratchError, SetupStats};
pub use spec::{GenOptions, GenSpec, Generator, HashingLib, Scope, SpecError, Supported};
pub use steps::{PostStep, StepAction, parse_steps};
