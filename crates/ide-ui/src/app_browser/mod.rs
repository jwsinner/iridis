//! Application browser (C-03, spec §3.2 NV-01): app → module → function/arity → clause,
//! built from the workspace index (P-06) instead of a tree-sitter outline of every file.
//!
//! - [`model`]: the immutable [`model::BrowserModel`], built off the UI thread from the
//!   index's table, the application model (provisional, then probed: C-02), per-file
//!   detail (clauses) and Expert's macro-generated definitions; published to the view by
//!   one pointer swap (ADR 0420).
//! - [`macros`]: what Expert reports that the source does not show (ADR 0423).
//!
//! Clauses are not in the index's table. A file's clauses (and exact heads) come from
//! parsing that one file when one of its modules is first expanded, or from the editor's
//! parse for an open buffer (ADR 0421). The view (`crate::outline::OutlineView`) flattens
//! the model into rows with the user's expansion state and filter (ADR 0422).

pub mod macros;
pub mod model;
