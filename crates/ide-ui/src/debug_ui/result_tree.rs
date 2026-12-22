//! Evaluation results and watch values as lazy trees (DBG-13; ADR 0652).
//!
//! An evaluation's answer carries a bounded, masked copy of the value
//! ([`EvalOutcome::Value`]'s `value`), and the engine keeps the value itself while the
//! process stays paused, so a part the copy left out can be asked for by path (VALUE on
//! [`ValueTarget::Result`], DBG-05). A console entry or a watch row opens as the same
//! [`TermView`] the state inspector draws: the copy's levels open without a request, and a
//! "… N more" or a cut subterm is fetched when clicked. Nothing is parsed from the preview
//! text and nothing is fetched ahead of the user.
//!
//! The trees are kept by what they show: an evaluation by its process and id (its answer
//! does not change), a watch by its process and watch id, rebuilt when a new stop gives the
//! watch a new value. After the process resumes, an open tree still shows what it fetched;
//! further parts cannot be fetched and say so.

use std::sync::Arc;

use ide_debug::decode::{EvalOutcome, EvalResult};
use ide_debug::model::{DebugSnapshot, EvalId, EvalState, ProcessHandle, ValueToken, WatchId};
use ide_debug::wire::ValueTarget;
use ide_runtime::helper::inspect::{FetchRequest, TermView};
use ide_runtime::helper::{PathStep, Term, TermPart};

/// What a tree shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueKey {
    /// A console evaluation.
    Eval(ProcessHandle, EvalId),
    /// A watch, in one process's stop.
    Watch(ProcessHandle, WatchId),
}

impl ValueKey {
    fn handle(&self) -> ProcessHandle {
        match self {
            ValueKey::Eval(h, _) | ValueKey::Watch(h, _) => *h,
        }
    }
}

/// A fetch to send: [`ide_debug::session::DebugSession::fetch_value`]'s arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetch {
    /// The paused process.
    pub handle: ProcessHandle,
    /// The kept result.
    pub target: ValueTarget,
    /// Path from the result's root.
    pub path: Vec<PathStep>,
    /// First element of a page.
    pub offset: u64,
}

struct Open {
    key: ValueKey,
    /// The answer the view was built from (a watch's changes at every stop).
    result: Arc<EvalResult>,
    view: TermView<TermPart>,
    /// The fetch in flight: its token, the request and the row it fills.
    pending: Option<(ValueToken, FetchRequest, usize)>,
    /// The last fetch's failure: (row, text).
    error: Option<(usize, String)>,
}

/// The open trees of the console and the Watches tab.
#[derive(Default)]
pub struct ValueTrees {
    open: Vec<Open>,
    /// Bumped on every change, for the panel.
    pub version: u64,
}

/// One row below an open value (its root is the entry's own row).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubRow {
    /// Depth below the value (1: its children).
    pub depth: u16,
    /// The label and the value, as one line.
    pub text: String,
    /// It opens without a request.
    pub expandable: bool,
    /// Open.
    pub expanded: bool,
    /// "… N more" or a cut part: a click fetches it.
    pub fetchable: bool,
    /// Its fetch is in flight.
    pub loading: bool,
    /// Why the last fetch of it failed.
    pub error: Option<String>,
}

/// Whether a result has parts to open: a non-empty collection, or a part the copy cut.
pub fn expandable(r: &EvalResult) -> bool {
    let EvalOutcome::Value { value, .. } = &r.outcome else {
        return false;
    };
    let t = value.tree();
    match t.get(value.root()) {
        Term::Tuple { elems, omitted } | Term::List { elems, omitted, .. } => {
            !elems.is_empty() || omitted > 0
        }
        Term::Map { pairs, omitted } => !pairs.is_empty() || omitted > 0,
        Term::Cut { .. } => true,
        _ => false,
    }
}

impl ValueTrees {
    fn find(&self, key: ValueKey) -> Option<usize> {
        self.open.iter().position(|o| o.key == key)
    }

    /// Whether `key` is open.
    pub fn is_open(&self, key: ValueKey) -> bool {
        self.find(key).is_some()
    }

    /// Opens `key` on `result` (its root's children shown), or closes it.
    pub fn toggle(&mut self, key: ValueKey, result: &Arc<EvalResult>) {
        self.version += 1;
        if let Some(i) = self.find(key) {
            self.open.remove(i);
            return;
        }
        let EvalOutcome::Value { value, .. } = &result.outcome else {
            return;
        };
        self.open.push(Open {
            key,
            result: result.clone(),
            view: TermView::new(value.clone()),
            pending: None,
            error: None,
        });
    }

    /// Closes `key`.
    pub fn close(&mut self, key: ValueKey) {
        if let Some(i) = self.find(key) {
            self.open.remove(i);
            self.version += 1;
        }
    }

    /// Closes the console's trees (its transcript was cleared).
    pub fn close_evals(&mut self) {
        let n = self.open.len();
        self.open.retain(|o| matches!(o.key, ValueKey::Watch(..)));
        if self.open.len() != n {
            self.version += 1;
        }
    }

    /// Rows below `key`'s own row (0 when it is closed).
    pub fn rows(&self, key: ValueKey) -> usize {
        self.find(key)
            .map_or(0, |i| self.open[i].view.rows().len().saturating_sub(1))
    }

    /// Row `sub` (0-based) below `key`'s own row.
    pub fn row(&self, key: ValueKey, sub: usize) -> Option<SubRow> {
        let o = &self.open[self.find(key)?];
        let i = sub + 1;
        let r = o.view.rows().get(i)?;
        let mut text = String::new();
        o.view.write_row(i, &mut text);
        Some(SubRow {
            depth: r.depth,
            text,
            expandable: r.expandable,
            expanded: r.expanded,
            fetchable: r.fetchable,
            loading: o.pending.as_ref().is_some_and(|(_, _, row)| *row == i),
            error: o
                .error
                .as_ref()
                .filter(|(row, _)| *row == i)
                .map(|(_, e)| e.clone()),
        })
    }

    /// Opens or closes row `sub` below `key` (no request).
    pub fn toggle_row(&mut self, key: ValueKey, sub: usize) {
        if let Some(i) = self.find(key) {
            let o = &mut self.open[i];
            // Rows move: a failure shown on one would land on another.
            o.error = None;
            o.view.toggle(sub + 1);
            self.version += 1;
        }
    }

    /// The fetch that fills row `sub` below `key` (a "… N more" or a cut part), unless one
    /// is in flight. Pass its token to [`ValueTrees::sent`].
    pub fn fetch(&self, key: ValueKey, sub: usize) -> Option<Fetch> {
        let o = &self.open[self.find(key)?];
        if o.pending.is_some() || o.result.id == 0 {
            return None;
        }
        let req = o.view.fetch_request(sub + 1)?;
        Some(Fetch {
            handle: key.handle(),
            target: ValueTarget::Result(o.result.id),
            path: req.path,
            offset: req.offset,
        })
    }

    /// The fetch of row `sub` below `key` went out as `token`; `Err` is why it could not.
    pub fn sent(&mut self, key: ValueKey, sub: usize, token: Result<ValueToken, String>) {
        let Some(i) = self.find(key) else { return };
        let o = &mut self.open[i];
        let row = sub + 1;
        match (token, o.view.fetch_request(row)) {
            (Ok(t), Some(req)) => {
                o.pending = Some((t, req, row));
                o.error = None;
            }
            (Err(e), _) => o.error = Some((row, e)),
            (Ok(_), None) => {}
        }
        self.version += 1;
    }

    /// Takes the answers of fetches in flight from `snap`, rebuilds a watch's tree when its
    /// stop gave it a new value, and drops the trees of watches that are gone. Returns
    /// whether anything changed.
    pub fn sync(&mut self, snap: &DebugSnapshot) -> bool {
        if self.open.is_empty() {
            return false;
        }
        let mut changed = false;
        self.open.retain_mut(|o| {
            let paused = snap.paused(o.key.handle());
            if let ValueKey::Watch(_, w) = o.key {
                let now = paused.and_then(|p| p.watch(w));
                match now {
                    Some(EvalState::Done(r)) if !Arc::ptr_eq(r, &o.result) => {
                        changed = true;
                        let EvalOutcome::Value { value, .. } = &r.outcome else {
                            return false;
                        };
                        o.result = r.clone();
                        o.view = TermView::new(value.clone());
                        o.pending = None;
                        o.error = None;
                    }
                    Some(EvalState::Done(_)) => {}
                    // Removed, not evaluated at this stop, or the process resumed: the
                    // Watches tab no longer shows this value.
                    _ => {
                        changed = true;
                        return false;
                    }
                }
            }
            let Some((token, req, row)) = o.pending.clone() else {
                return true;
            };
            let answer = paused.and_then(|p| p.value(token));
            match answer.map(|a| a.result.as_ref()) {
                Some(Some(Ok(part))) => {
                    o.view.attach(&req, part.clone());
                    o.pending = None;
                    changed = true;
                }
                Some(Some(Err(e))) => {
                    o.error = Some((row, e.to_string()));
                    o.pending = None;
                    changed = true;
                }
                Some(None) => {}
                None => {
                    // The process resumed (its results went with it), or the answer was
                    // dropped from the stop's bounded list.
                    o.error = Some((
                        row,
                        "Not available: the process is no longer paused at this stop".into(),
                    ));
                    o.pending = None;
                    changed = true;
                }
            }
            true
        });
        if changed {
            self.version += 1;
        }
        changed
    }

    /// Closes everything (a new debug session).
    pub fn clear(&mut self) {
        if !self.open.is_empty() {
            self.open.clear();
            self.version += 1;
        }
    }
}

/// The row of a list of `items`, each `1 + sub_rows(item)` rows: `(item, None)` for an
/// item's own row, `(item, Some(sub))` for a row below it.
pub fn locate(sub_rows: impl Iterator<Item = usize>, ix: usize) -> Option<(usize, Option<usize>)> {
    let mut at = 0;
    for (item, n) in sub_rows.enumerate() {
        if ix == at {
            return Some((item, None));
        }
        if ix <= at + n {
            return Some((item, Some(ix - at - 1)));
        }
        at += 1 + n;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ETF for the tests' values.
    enum E {
        Atom(&'static str),
        Int(i64),
        Bin(&'static str),
        List(Vec<E>),
        Tuple(Vec<E>),
        Map(Vec<(E, E)>),
    }

    fn enc(e: &E, out: &mut Vec<u8>) {
        match e {
            E::Atom(a) => {
                out.push(119);
                out.push(a.len() as u8);
                out.extend_from_slice(a.as_bytes());
            }
            E::Int(i) => {
                out.push(98);
                out.extend_from_slice(&(*i as i32).to_be_bytes());
            }
            E::Bin(b) => {
                out.push(109);
                out.extend_from_slice(&(b.len() as u32).to_be_bytes());
                out.extend_from_slice(b.as_bytes());
            }
            E::List(v) if v.is_empty() => out.push(106),
            E::List(v) => {
                out.push(108);
                out.extend_from_slice(&(v.len() as u32).to_be_bytes());
                for x in v {
                    enc(x, out);
                }
                out.push(106);
            }
            E::Tuple(v) => {
                out.push(104);
                out.push(v.len() as u8);
                for x in v {
                    enc(x, out);
                }
            }
            E::Map(kv) => {
                out.push(116);
                out.extend_from_slice(&(kv.len() as u32).to_be_bytes());
                for (k, v) in kv {
                    enc(k, out);
                    enc(v, out);
                }
            }
        }
    }

    /// The helper's marker for a list cut after its elements (ADR 0102).
    fn more(elems: Vec<E>, omitted: i64) -> E {
        E::Tuple(vec![
            E::Atom("$iridis"),
            E::Atom("more"),
            E::Atom("list"),
            E::List(elems),
            E::Int(omitted),
        ])
    }

    /// The helper's marker for a subterm cut at the depth bound.
    fn cut(kind: &'static str, size: i64) -> E {
        E::Tuple(vec![
            E::Atom("$iridis"),
            E::Atom("depth"),
            E::Atom(kind),
            E::Int(size),
        ])
    }

    fn result(id: u64, v: E) -> Arc<EvalResult> {
        let mut b = vec![131];
        enc(
            &E::Map(vec![
                (E::Atom("value"), v),
                (E::Atom("truncated"), E::Atom("true")),
            ]),
            &mut b,
        );
        Arc::new(EvalResult {
            id,
            expr: "x".into(),
            us: 1,
            outcome: EvalOutcome::Value {
                preview: "…".into(),
                value: TermPart::decode(&b).unwrap(),
            },
        })
    }

    fn h() -> ProcessHandle {
        ProcessHandle {
            link: 1,
            pid: ide_debug::wire::ProcId {
                node: 0,
                id: 100,
                serial: 0,
                creation: 0,
            },
        }
    }

    fn texts(t: &ValueTrees, key: ValueKey) -> Vec<String> {
        (0..t.rows(key))
            .map(|i| t.row(key, i).unwrap().text)
            .collect()
    }

    /// `%{name: "ann", items: [1, 2 | 98 more], deep: <cut map>}`.
    fn sample(id: u64) -> Arc<EvalResult> {
        result(
            id,
            E::Map(vec![
                (E::Atom("name"), E::Bin("ann")),
                (E::Atom("items"), more(vec![E::Int(1), E::Int(2)], 98)),
                (E::Atom("deep"), cut("map", 40)),
            ]),
        )
    }

    #[test]
    fn a_result_opens_one_level_and_its_levels_open_without_a_request() {
        let r = sample(7);
        assert!(expandable(&r));
        assert!(!expandable(&result(7, E::Int(3))));
        assert!(!expandable(&result(7, E::List(vec![]))));
        let key = ValueKey::Eval(h(), EvalId(1));
        let mut t = ValueTrees::default();
        assert_eq!(t.rows(key), 0);
        t.toggle(key, &r);
        assert!(t.is_open(key));
        // The root's three entries, collapsed.
        let rows = texts(&t, key);
        assert_eq!(rows.len(), 3, "{rows:?}");
        let items = rows.iter().position(|x| x.starts_with("items")).unwrap();
        let row = t.row(key, items).unwrap();
        assert!(row.expandable && !row.expanded && row.depth == 1, "{row:?}");
        t.toggle_row(key, items);
        // Two elements and the "… 98 more" row.
        assert_eq!(t.rows(key), 6, "{:?}", texts(&t, key));
        assert!(t.row(key, items).unwrap().expanded);
        let elem = t.row(key, items + 1).unwrap();
        assert_eq!(elem.depth, 2);
        // A leaf asks nothing.
        assert_eq!(t.fetch(key, items + 1), None);
        t.toggle_row(key, items);
        assert_eq!(t.rows(key), 3);
        t.toggle(key, &r);
        assert!(!t.is_open(key) && t.rows(key) == 0);
    }

    #[test]
    fn more_and_cut_rows_fetch_parts_of_the_kept_result_by_path() {
        let r = sample(9);
        let key = ValueKey::Eval(h(), EvalId(2));
        let mut t = ValueTrees::default();
        t.toggle(key, &r);
        let rows = texts(&t, key);
        let items = rows.iter().position(|x| x.starts_with("items")).unwrap();
        let deep = rows.iter().position(|x| x.starts_with("deep")).unwrap();
        // The cut part: the whole subterm, by its key.
        assert!(t.row(key, deep).unwrap().fetchable);
        let f = t.fetch(key, deep).unwrap();
        assert_eq!(f.handle, h());
        assert_eq!(f.target, ValueTarget::Result(9));
        assert_eq!(f.path, vec![PathStep::AtomKey("deep".into())]);
        assert_eq!(f.offset, 0);
        // The "… 98 more" row: the next page of the list, after the two shown.
        t.toggle_row(key, items);
        let more_row = items + 3;
        let m = t.row(key, more_row).unwrap();
        assert!(m.fetchable && !m.loading, "{m:?}");
        let f = t.fetch(key, more_row).unwrap();
        assert_eq!(f.path, vec![PathStep::AtomKey("items".into())]);
        assert_eq!(f.offset, 2);
        // In flight: shown as loading, and no second request.
        t.sent(key, more_row, Ok(ValueToken(5)));
        assert!(t.row(key, more_row).unwrap().loading);
        assert_eq!(t.fetch(key, deep), None);
        // The process resumed before the answer: the row says why it stays as it is.
        let v = t.version;
        assert!(t.sync(&super::super::empty_snapshot()));
        assert!(t.version > v);
        let m = t.row(key, more_row).unwrap();
        assert!(!m.loading);
        assert!(m.error.unwrap().contains("no longer paused"));
        // A refused send shows its reason on the row.
        t.sent(key, deep, Err("Not paused".into()));
        assert_eq!(
            t.row(key, deep).unwrap().error.as_deref(),
            Some("Not paused")
        );
    }

    #[test]
    fn a_result_the_engine_did_not_keep_fetches_nothing() {
        let r = sample(0);
        let key = ValueKey::Eval(h(), EvalId(3));
        let mut t = ValueTrees::default();
        t.toggle(key, &r);
        let deep = texts(&t, key)
            .iter()
            .position(|x| x.starts_with("deep"))
            .unwrap();
        assert_eq!(t.fetch(key, deep), None);
    }

    #[test]
    fn a_watch_tree_closes_when_its_stop_is_gone() {
        let key = ValueKey::Watch(h(), WatchId(4));
        let mut t = ValueTrees::default();
        t.toggle(key, &sample(3));
        assert!(t.is_open(key));
        assert!(t.sync(&super::super::empty_snapshot()));
        assert!(!t.is_open(key));
        // Nothing open: nothing to do.
        assert!(!t.sync(&super::super::empty_snapshot()));
        t.toggle(ValueKey::Eval(h(), EvalId(1)), &sample(3));
        t.toggle(key, &sample(3));
        t.close_evals();
        assert!(!t.is_open(ValueKey::Eval(h(), EvalId(1))) && t.is_open(key));
        t.close(key);
        assert!(!t.is_open(key));
        t.toggle(ValueKey::Eval(h(), EvalId(1)), &sample(3));
        t.clear();
        assert!(!t.is_open(ValueKey::Eval(h(), EvalId(1))));
    }

    #[test]
    fn locate_maps_list_rows_to_items_and_sub_rows() {
        let subs = [0usize, 2, 0, 1];
        let all: Vec<_> = (0..8).map(|i| locate(subs.iter().copied(), i)).collect();
        assert_eq!(
            all,
            [
                Some((0, None)),
                Some((1, None)),
                Some((1, Some(0))),
                Some((1, Some(1))),
                Some((2, None)),
                Some((3, None)),
                Some((3, Some(0))),
                None,
            ]
        );
    }
}
