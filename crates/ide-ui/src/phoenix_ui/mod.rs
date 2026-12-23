//! Phoenix and Ecto (C-23; ADRs 0890–0909): the routes explorer, the schema browser and the
//! migrations panel, shown in the editor area, and the framework facts the editors read for
//! HEEx and `~p` navigation, completion and checks.
//!
//! - **Facts** ([`Facts`]): one immutable [`FrameworkFacts`] snapshot per build, shared by
//!   the workspace (which builds it off the UI thread) and the editors (which only read it).
//!   It comes from the project's files alone, so it is there in an untrusted folder too.
//! - **Rows** ([`model`]): built on the background executor from the facts, the workspace
//!   index (where an action is defined) and Mix's output when it ran.
//! - **View** ([`PhoenixView`]): three tabs. It asks the workspace for everything that
//!   runs Mix ([`PhoenixEvent`]); the workspace owns the jobs, the confirmation and trust.

pub mod model;
mod view;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ide_index::framework::FrameworkFacts;

pub use view::{MixState, PhoenixEvent, PhoenixView, Tab, bind_keys};

/// The shared facts handle: `None` until the first build of the folder.
pub type Facts = Rc<RefCell<Option<Arc<FrameworkFacts>>>>;

/// The facts now (a pointer copy).
pub fn current(h: &Facts) -> Option<Arc<FrameworkFacts>> {
    h.borrow().clone()
}
