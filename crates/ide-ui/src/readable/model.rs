//! The readable view's state, shared with the threads that feed it (O-01; ADRs 0800,
//! 0801): the recognised [`Output`], its [`Rows`], what the user opened and filtered, and
//! the open term trees. GPUI-free, so the feeders run on their own threads and tests drive
//! it without a window.
//!
//! The UI thread locks it to draw the rows on screen and to apply a click; a feeder locks
//! it for at most [`BATCH`] lines at a time, so a flood never holds the lock for long.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use ide_output::display;
use ide_output::frames::Classifier;
use ide_output::rows::{Expansion, Field, Filter, Row, RowKind, Rows};
use ide_output::{Entry, EntryId, Output};
use ide_runtime::helper::TermPart;
use ide_runtime::helper::inspect::TermView;

/// Lines a feeder pushes per hold of the lock.
pub const BATCH: usize = 256;
/// The journey probe's last rows and the entries it counts by kind (ADR 0950).
const JOURNEY_ROWS: usize = 120;
const JOURNEY_ENTRIES: usize = 4000;

/// See the module docs.
pub struct Readable {
    pub out: Output,
    pub rows: Rows,
    pub exp: Expansion,
    pub filter: Filter,
    /// Open term fields' trees.
    pub terms: HashMap<(EntryId, Field), TermView<TermPart>>,
    /// Paused: the rows stay as they are while the model keeps recognising.
    pub paused: bool,
    /// Entries recognised while paused (shown as "N new").
    pub paused_at: Option<EntryId>,
    /// Bumped whenever the rows change (the view redraws and follows).
    pub rows_version: u64,
}

/// Shared between the view and its feeders.
pub type Shared = Arc<Mutex<Readable>>;

/// Locks `s`, recovering from a poisoned lock (a panicking feeder must not take the view
/// down with it).
pub fn lock(s: &Shared) -> MutexGuard<'_, Readable> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

impl Readable {
    /// An empty view whose frames `classifier` classifies.
    pub fn new(classifier: Classifier) -> Readable {
        Readable {
            out: Output::new(classifier),
            rows: Rows::default(),
            exp: Expansion::default(),
            filter: Filter::default(),
            terms: HashMap::new(),
            paused: false,
            paused_at: None,
            rows_version: 0,
        }
    }

    /// The same, shared.
    pub fn shared(classifier: Classifier) -> Shared {
        Arc::new(Mutex::new(Readable::new(classifier)))
    }

    /// A finished text (pasted, a test's log, the terminal's scrollback).
    pub fn from_text(text: &str, classifier: Classifier) -> Readable {
        let mut r = Readable::new(Classifier::with_apps(&[]));
        r.out = Output::from_text(text, classifier);
        r.relayout();
        r
    }

    /// Brings the rows up to date (nothing while paused).
    pub fn relayout(&mut self) {
        if self.paused {
            return;
        }
        let before = (self.rows.len(), self.out.version, self.exp.version);
        self.rows
            .update(&self.out, &self.exp, &self.filter, &|e: &Entry| {
                e.error.is_some() && display::explanation(e).is_some()
            });
        // Term trees of entries the cap dropped.
        if !self.terms.is_empty() {
            let out = &self.out;
            self.terms.retain(|(id, _), _| out.get(*id).is_some());
        }
        let after = (self.rows.len(), self.out.version, self.exp.version);
        if before != after {
            self.rows_version += 1;
        }
    }

    /// What the view shows, for the journey probe (ADR 0950): the counts of entries, rows
    /// and folded-frame rows, how many entries of each kind there are, and the last
    /// [`JOURNEY_ROWS`] rows as their kind and text (the masked text a user reads). Called
    /// with the lock held, a few times a second, only with the probe on; the entry scan
    /// stops after [`JOURNEY_ENTRIES`] entries from the end.
    pub fn journey_json(&self) -> serde_json::Value {
        let rows = self.rows.rows();
        let folded = rows
            .iter()
            .filter(|r| matches!(r.kind, RowKind::Folded { .. }))
            .count();
        let mut kinds: std::collections::BTreeMap<String, u64> = Default::default();
        for e in self.out.entries().rev().take(JOURNEY_ENTRIES) {
            *kinds.entry(format!("{:?}", e.kind)).or_insert(0) += 1;
        }
        let shown: Vec<serde_json::Value> = rows
            .iter()
            .skip(rows.len().saturating_sub(JOURNEY_ROWS))
            .map(|r| {
                let kind = match r.kind {
                    RowKind::Head => "head",
                    RowKind::Marker(_) => "marker",
                    RowKind::Line(_) => "line",
                    RowKind::Reason(_) => "reason",
                    RowKind::Frame(_) => "frame",
                    RowKind::Folded { .. } => "folded",
                    RowKind::Term(_) => "term",
                    RowKind::TermRow(..) => "term_row",
                    RowKind::Queries => "queries",
                    RowKind::NPlusOne => "n_plus_one",
                    RowKind::Explain => "explain",
                    RowKind::Changeset(_) => "changeset",
                };
                let text = match r.kind {
                    RowKind::TermRow(..) => String::new(),
                    _ => display::row_text(&self.out, r),
                };
                let entry = self.out.get(r.entry).map(|e| format!("{:?}", e.kind));
                serde_json::json!({ "kind": kind, "entry": entry, "text": text })
            })
            .collect();
        serde_json::json!({
            "entries": self.out.len(),
            "rows": rows.len(),
            "folded": folded,
            "kinds": kinds,
            "paused": self.paused,
            "shown": shown,
        })
    }

    /// Pauses or resumes the rows.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.paused_at = paused.then(|| self.out.next_id());
        if !paused {
            self.relayout();
            self.rows_version += 1;
        }
    }

    /// Entries recognised since the pause.
    pub fn new_while_paused(&self) -> u32 {
        self.paused_at
            .map_or(0, |at| self.out.next_id().0.saturating_sub(at.0))
    }

    /// Sets the filter and lays out again.
    pub fn set_filter(&mut self, f: Filter) {
        if f != self.filter {
            self.filter = f;
            let was = self.paused;
            self.paused = false;
            self.relayout();
            self.paused = was;
            self.rows_version += 1;
        }
    }

    /// Row `i`.
    pub fn row(&self, i: usize) -> Option<Row> {
        self.rows.rows().get(i).copied()
    }

    /// A click on row `i`: opens or closes what it shows. Returns whether anything changed.
    pub fn activate(&mut self, i: usize) -> bool {
        let Some(row) = self.row(i) else {
            return false;
        };
        let Readable { out, exp, .. } = self;
        let Some(e) = out.get(row.entry) else {
            return false;
        };
        match row.kind {
            RowKind::Head => exp.toggle(e),
            RowKind::Folded { from, .. } => self.exp.toggle_fold(row.entry, from),
            RowKind::Queries => self.exp.toggle_fold(row.entry, u32::MAX),
            RowKind::Term(f) => self.toggle_term(row.entry, f),
            RowKind::TermRow(f, k) => {
                if let Some(v) = self.terms.get_mut(&(row.entry, f)) {
                    v.toggle(k as usize + 1);
                    let n = v.rows().len().saturating_sub(1) as u32;
                    self.exp.set_term_rows(row.entry, f, Some(n));
                }
            }
            _ => return false,
        }
        self.force_relayout();
        true
    }

    /// Lays the rows out again now, even while paused (the user changed what is open).
    pub fn force_relayout(&mut self) {
        let was = self.paused;
        self.paused = false;
        self.relayout();
        self.paused = was;
        self.rows_version += 1;
    }

    /// Opens or folds a term field: its tree from the helper (an instrumented run's crash
    /// report) or from its `inspect` text.
    pub fn toggle_term(&mut self, id: EntryId, f: Field) {
        if self.exp.term_open(id, f) {
            self.terms.remove(&(id, f));
            self.exp.set_term_rows(id, f, None);
            return;
        }
        let Some(e) = self.out.get(id) else { return };
        let from_handler = e.handler.as_deref().and_then(|h| match f {
            Field::State => h.state.clone(),
            Field::LastMessage => h.last_message.clone(),
            Field::Params => None,
        });
        let part = from_handler.or_else(|| {
            let (_, text) = display::term_text(&self.out, e, f)?;
            ide_output::term::parse(&text)?.to_part()
        });
        let Some(part) = part else { return };
        let mut v = TermView::new(part);
        // Search inside: with a query, the whole tree opens so every match shows.
        if !self.filter.query.is_empty() {
            v.expand_all();
        }
        let n = v.rows().len().saturating_sub(1) as u32;
        self.terms.insert((id, f), v);
        self.exp.set_term_rows(id, f, Some(n));
    }

    /// Opens every node of an open term field (Expand All).
    pub fn expand_term(&mut self, id: EntryId, f: Field) {
        if let Some(v) = self.terms.get_mut(&(id, f)) {
            v.expand_all();
            let n = v.rows().len().saturating_sub(1) as u32;
            self.exp.set_term_rows(id, f, Some(n));
            self.force_relayout();
        }
    }

    /// Opens entry `id` (a request's error, Open Last Error).
    pub fn open_entry(&mut self, id: EntryId) {
        let Readable { out, exp, .. } = self;
        if let Some(e) = out.get(id) {
            exp.open(e);
            self.force_relayout();
        }
    }

    /// The row of entry `id`'s head, if shown.
    pub fn row_of(&self, id: EntryId) -> Option<usize> {
        self.rows
            .rows()
            .iter()
            .position(|r| r.entry == id && r.kind == RowKind::Head)
    }

    /// The newest error entry (top level).
    pub fn last_error(&self) -> Option<EntryId> {
        self.out
            .entries()
            .rev()
            .find(|e| e.parent.is_none() && !e.hidden && e.is_error())
            .map(|e| e.id)
    }

    /// Text of term row `k` of `(id, f)`.
    pub fn term_row_text(&self, id: EntryId, f: Field, k: u32, out: &mut String) -> bool {
        match self.terms.get(&(id, f)) {
            Some(v) if (k as usize + 1) < v.rows().len() => {
                v.write_row(k as usize + 1, out);
                true
            }
            _ => false,
        }
    }

    /// Term row `k`'s depth, expandability and openness.
    pub fn term_row_shape(&self, id: EntryId, f: Field, k: u32) -> Option<(u16, bool, bool)> {
        let v = self.terms.get(&(id, f))?;
        let r = v.rows().get(k as usize + 1)?;
        Some((r.depth, r.expandable, r.expanded))
    }
}

/// A classifier for the project at `root` running application `app`: an umbrella's apps
/// are the directories under `apps/`; frames of other applications are dependencies, or
/// Elixir's and OTP's (D-03's classification, ADR 0803).
pub fn classifier_for(root: Option<&Path>, app: Option<&str>) -> Classifier {
    let Some(root) = root else {
        return Classifier::with_apps(&app.into_iter().collect::<Vec<_>>());
    };
    let mut apps: Vec<(String, PathBuf)> = Vec::new();
    if let Some(a) = app {
        apps.push((a.to_owned(), root.to_owned()));
    }
    if let Ok(rd) = std::fs::read_dir(root.join("apps")) {
        for d in rd.flatten() {
            let p = d.path();
            if p.join("mix.exs").is_file()
                && let Some(n) = p.file_name().and_then(|n| n.to_str())
            {
                apps.push((n.to_owned(), p.clone()));
            }
        }
    }
    if apps.is_empty()
        && let Some(n) = root.file_name().and_then(|n| n.to_str())
    {
        apps.push((n.to_owned(), root.to_owned()));
    }
    Classifier::new(
        ide_exunit::FrameContext {
            apps,
            deps_dir: Some(root.join("deps")),
            elixir_root: None,
        },
        root.to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRASH: &str = "\
12:00:00.000 [error] GenServer Shop.Cart terminating
** (RuntimeError) boom
    (shop 0.1.0) lib/shop/cart.ex:12: Shop.Cart.handle_call/3
    (stdlib 6.0) gen_server.erl:2381: :gen_server.try_handle_call/4
    (stdlib 6.0) gen_server.erl:2410: :gen_server.handle_msg/6
Last message (from #PID<0.200.0>): :checkout
State: %{items: [1, 2, 3], api_token: \"O01CANARY-x\", owner: %{name: \"a\"}}
";

    #[test]
    fn a_crash_opens_its_state_and_masks_it() {
        let mut r = Readable::from_text(CRASH, Classifier::with_apps(&["shop"]));
        let i = (0..r.rows.len())
            .find(|&i| matches!(r.row(i).unwrap().kind, RowKind::Term(Field::State)))
            .expect("state row");
        assert!(r.activate(i));
        let id = r.row(i).unwrap().entry;
        assert!(r.terms.contains_key(&(id, Field::State)));
        let mut all = String::new();
        for k in 0..r.rows.len() {
            if let Some(Row {
                kind: RowKind::TermRow(f, n),
                entry,
                ..
            }) = r.row(k)
            {
                r.term_row_text(entry, f, n, &mut all);
                all.push('\n');
            }
        }
        assert!(all.contains("items"), "{all}");
        assert!(!all.contains("O01CANARY"), "{all}");
        // Folding again drops the tree.
        assert!(r.activate(i));
        assert!(!r.terms.contains_key(&(id, Field::State)));
        assert_eq!(r.last_error(), Some(id));
    }

    #[test]
    fn pause_holds_the_rows() {
        let mut r = Readable::new(Classifier::with_apps(&["shop"]));
        r.out.push_line("12:00:00.000 [info] one");
        r.relayout();
        let n = r.rows.len();
        r.set_paused(true);
        r.out.push_line("12:00:00.001 [info] two");
        r.out.push_line("12:00:00.002 [info] three");
        r.relayout();
        assert_eq!(r.rows.len(), n);
        assert!(r.new_while_paused() >= 1);
        r.set_paused(false);
        assert!(r.rows.len() > n);
    }
}
