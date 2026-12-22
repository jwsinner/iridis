//! The state inspector (RT-03, ticket E-03; ADR 0294): an explicit-request state machine
//! and a lazy, bounded term view.
//!
//! [`TermView`] shows a [`StateSnapshot`] as rows: only expanded collections contribute
//! rows, so a 1 MiB state costs as many rows as the user opened. Parts the helper cut are
//! fetched on demand as fresh, bounded partial snapshots ([`RuntimeClient::state_at`]): a
//! subterm below the depth or size limit ([`RowKind::Cut`]) by its path, and the rest of a
//! long collection ([`RowKind::More`]) one page at a time. Each fetch is a new
//! `sys:get_state`, so the GUI labels fetched parts with their own time; a path that no
//! longer exists answers [`RuntimeError::StateChanged`].
//!
//! The view is generic over [`ViewPart`]: a debugger value ([`TermPart`], DBG-05, ADR
//! 0577) pages through the same rows, with VALUE requests for its paths instead of STATE.
//!
//! Secrets: masking happens in the helper (best-effort, by field name, ADR 0103) and also
//! applies to values reached by a path. Nothing here logs or persists term contents; the
//! types' `Debug` output carries no contents.

use std::time::{Duration, Instant};

use super::protocol::{PathStep, RuntimeError, StateOptions, StateSnapshot, Target, TermPart};
use super::render::{SUMMARY_CHARS, is_keyword, struct_name, write_atom, write_term};
use super::session::{PendingReply, RuntimeClient};
use super::term::{NodeId, Term, TermTree};

/// What a [`TermView`] shows: a bounded term (cut and masked by the helper's markers,
/// ADR 0102) with its counts. The base part and every fetched part are one of these.
pub trait ViewPart {
    /// The term tree.
    fn tree(&self) -> &TermTree;
    /// The root of the shown term in [`tree`](Self::tree).
    fn root(&self) -> NodeId;
    /// Values masked as secrets in this part.
    fn masked(&self) -> u32;
    /// For a page: elements of the collection after it.
    fn remaining(&self) -> u64;
}

impl ViewPart for StateSnapshot {
    fn tree(&self) -> &TermTree {
        StateSnapshot::tree(self)
    }
    fn root(&self) -> NodeId {
        self.state
    }
    fn masked(&self) -> u32 {
        self.masked
    }
    fn remaining(&self) -> u64 {
        self.remaining
    }
}

impl ViewPart for TermPart {
    fn tree(&self) -> &TermTree {
        TermPart::tree(self)
    }
    fn root(&self) -> NodeId {
        TermPart::root(self)
    }
    fn masked(&self) -> u32 {
        self.masked
    }
    fn remaining(&self) -> u64 {
        self.remaining
    }
}

/// A node in one of the view's snapshots (0 = the base snapshot, then fetched parts).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TermRef {
    /// Snapshot index.
    pub part: u16,
    /// Node in that snapshot's tree.
    pub node: NodeId,
}

/// How a row is labelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowLabel {
    /// The root.
    Root,
    /// Element `i` of a tuple or list.
    Index(u64),
    /// A keyword-list or atom-keyed map entry (`name:`), the key node.
    Field(TermRef),
    /// A map entry with another key type (`key =>`), the key node.
    Key(TermRef),
}

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// A value; `expandable` when it is a non-empty collection.
    Value,
    /// A subterm the helper left out (depth or size limit): [`TermView::fetch_request`]
    /// gets it.
    Cut,
    /// "N more" after the elements shown: [`TermView::fetch_request`] gets the next page.
    More {
        /// Elements not shown.
        omitted: u64,
    },
}

/// One visible row.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// Nesting depth (root 0).
    pub depth: u16,
    /// The value (for `More`: the collection).
    pub at: TermRef,
    /// Label.
    pub label: RowLabel,
    /// Kind.
    pub kind: RowKind,
    /// Has children that can be shown without a fetch.
    pub expandable: bool,
    /// Currently expanded.
    pub expanded: bool,
    /// Can be fetched (Cut and More rows whose path the helper can follow).
    pub fetchable: bool,
    parent: u32,
    step: Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    None,
    Elem(u64),
    /// Element `i` of a keyword list, then the value of the `{key, value}` pair.
    Pair(u64),
    Key(TermRef),
}

/// A request for a part of the state; pass to [`Inspector::fetch`] or
/// [`RuntimeClient::state_at`], then [`TermView::attach`] the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchRequest {
    /// Path from the state root.
    pub path: Vec<PathStep>,
    /// First element of the page (0 for a subterm).
    pub offset: u64,
    /// Where the answer goes.
    pub at: TermRef,
    /// A page (`true`) or a subterm (`false`).
    pub page: bool,
}

#[derive(Clone, Copy, Debug)]
struct Page {
    collection: TermRef,
    part: u16,
    offset: u64,
    remaining: u64,
}

/// A lazy view of one snapshot plus the parts fetched for it.
#[derive(Debug)]
pub struct TermView<P: ViewPart = StateSnapshot> {
    parts: Vec<P>,
    /// Cut node → part whose state replaces it.
    replaced: Vec<(TermRef, u16)>,
    pages: Vec<Page>,
    expanded: Vec<TermRef>,
    rows: Vec<Row>,
}

impl<P: ViewPart> TermView<P> {
    /// A view of `snapshot` with the root expanded.
    pub fn new(snapshot: P) -> TermView<P> {
        let root = TermRef {
            part: 0,
            node: snapshot.root(),
        };
        let mut v = TermView {
            parts: vec![snapshot],
            replaced: Vec::new(),
            pages: Vec::new(),
            expanded: vec![root],
            rows: Vec::new(),
        };
        v.rebuild();
        v
    }

    /// The base snapshot (behaviour, module, masked count, memory, call time).
    pub fn snapshot(&self) -> &P {
        &self.parts[0]
    }

    /// Snapshots fetched so far, base first.
    pub fn parts(&self) -> &[P] {
        &self.parts
    }

    /// Values masked across all parts ("N values masked (best-effort)").
    pub fn masked(&self) -> u32 {
        self.parts.iter().map(|p| p.masked()).sum()
    }

    /// Visible rows.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    fn tree(&self, part: u16) -> &TermTree {
        self.parts[part as usize].tree()
    }

    /// The term a reference points at, following replacements by fetched parts.
    fn resolve(&self, r: TermRef) -> TermRef {
        let mut r = r;
        for _ in 0..64 {
            match self.replaced.iter().find(|(c, _)| *c == r) {
                Some((_, part)) => {
                    r = TermRef {
                        part: *part,
                        node: self.parts[*part as usize].root(),
                    }
                }
                None => break,
            }
        }
        r
    }

    fn term(&self, r: TermRef) -> Term<'_> {
        self.tree(r.part).get(r.node)
    }

    /// Expands or collapses row `i` (no fetch; Cut and More rows need
    /// [`fetch_request`](Self::fetch_request)).
    pub fn toggle(&mut self, i: usize) {
        let Some(row) = self.rows.get(i).copied() else {
            return;
        };
        if !row.expandable {
            return;
        }
        match self.expanded.binary_search(&row.at) {
            Ok(p) => {
                self.expanded.remove(p);
            }
            Err(p) => self.expanded.insert(p, row.at),
        }
        self.rebuild();
    }

    /// Expands every collection in the view (level by level: one rebuild per level, not
    /// per row), stopping at [`MAX_ROWS`] rows. Returns the number of rows.
    pub fn expand_all(&mut self) -> usize {
        loop {
            let before = self.expanded.len();
            self.expanded.extend(
                self.rows
                    .iter()
                    .filter(|r| r.expandable && !r.expanded)
                    .map(|r| r.at),
            );
            if self.expanded.len() == before || self.rows.len() >= MAX_ROWS {
                self.expanded.truncate(before);
                return self.rows.len();
            }
            self.expanded.sort_unstable();
            self.expanded.dedup();
            self.rebuild();
        }
    }

    fn mark_expanded(&mut self, at: TermRef) {
        if let Err(p) = self.expanded.binary_search(&at) {
            self.expanded.insert(p, at);
        }
    }

    /// The request that fills row `i` (a Cut subterm or the next page after a More row),
    /// if it can be fetched.
    pub fn fetch_request(&self, i: usize) -> Option<FetchRequest> {
        let row = self.rows.get(i)?;
        if !row.fetchable {
            return None;
        }
        let (target_row, page) = match row.kind {
            RowKind::Cut => (i, false),
            RowKind::More { .. } => (row.parent as usize, true),
            RowKind::Value => return None,
        };
        let mut path = Vec::new();
        let mut r = target_row;
        while r != u32::MAX as usize {
            let row = &self.rows[r];
            match row.step {
                Step::None => {}
                Step::Elem(e) => path.push(PathStep::Elem(e.min(u32::MAX as u64) as u32)),
                // Reversed below: value of the pair, after the element.
                Step::Pair(e) => {
                    path.push(PathStep::Elem(1));
                    path.push(PathStep::Elem(e.min(u32::MAX as u64) as u32));
                }
                Step::Key(k) => path.push(self.key_step(k)?),
            }
            r = row.parent as usize;
        }
        path.reverse();
        let at = self.rows[target_row].at;
        let offset = if page { self.shown(at) } else { 0 };
        Some(FetchRequest {
            path,
            offset,
            at,
            page,
        })
    }

    /// Elements of collection `at` already shown (its own plus pages), excluding a struct's
    /// `__struct__` key: the offset of the next page.
    fn shown(&self, at: TermRef) -> u64 {
        let own = match self.term(at) {
            Term::Tuple { elems, .. } => elems.len() as u64,
            Term::List {
                elems, improper, ..
            } => elems.len() as u64 - u64::from(improper),
            Term::Map { pairs, .. } => {
                let n = pairs.len() as u64 / 2;
                n - u64::from(struct_name(self.tree(at.part), pairs).is_some())
            }
            _ => 0,
        };
        let paged: u64 = self
            .pages
            .iter()
            .filter(|p| p.collection == at)
            .map(|p| self.page_len(p))
            .sum();
        own + paged
    }

    fn page_len(&self, p: &Page) -> u64 {
        let snap = &self.parts[p.part as usize];
        match snap.tree().get(snap.root()) {
            Term::Tuple { elems, .. } | Term::List { elems, .. } => elems.len() as u64,
            Term::Map { pairs, .. } => pairs.len() as u64 / 2,
            _ => 0,
        }
    }

    fn key_step(&self, k: TermRef) -> Option<PathStep> {
        let t = self.tree(k.part);
        match t.get(k.node) {
            Term::Atom(a) => Some(PathStep::AtomKey(t.atom(a).into())),
            Term::Binary { bytes, total } if bytes.len() as u64 == total => {
                Some(PathStep::BinKey(bytes.into()))
            }
            Term::Int(i) => Some(PathStep::IntKey(i)),
            // Other keys cannot be addressed reliably across snapshots (ADR 0294).
            _ => None,
        }
    }

    /// Adds a fetched part for `req`. A subterm replaces the Cut node (and is expanded);
    /// a page's elements follow the ones shown, and its `remaining` becomes the new
    /// "N more". The snapshot must be the answer to `req`.
    pub fn attach(&mut self, req: &FetchRequest, part: P) {
        let idx = self.parts.len() as u16;
        let remaining = part.remaining();
        let root = TermRef {
            part: idx,
            node: part.root(),
        };
        self.parts.push(part);
        if req.page {
            self.pages.push(Page {
                collection: req.at,
                part: idx,
                offset: req.offset,
                remaining,
            });
        } else {
            self.replaced.push((req.at, idx));
            self.mark_expanded(root);
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let mut rows = std::mem::take(&mut self.rows);
        rows.clear();
        let root = TermRef {
            part: 0,
            node: self.parts[0].root(),
        };
        self.push(
            &mut rows,
            root,
            0,
            RowLabel::Root,
            Step::None,
            u32::MAX,
            true,
        );
        self.rows = rows;
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &self,
        rows: &mut Vec<Row>,
        at: TermRef,
        depth: u16,
        label: RowLabel,
        step: Step,
        parent: u32,
        path_ok: bool,
    ) {
        if rows.len() >= MAX_ROWS {
            return;
        }
        let at = self.resolve(at);
        let t = self.term(at);
        let (kind, expandable) = match t {
            Term::Cut { kind, .. } => {
                let _ = kind;
                (RowKind::Cut, false)
            }
            Term::Tuple { elems, omitted } => (RowKind::Value, !elems.is_empty() || omitted > 0),
            Term::List { elems, omitted, .. } => (RowKind::Value, !elems.is_empty() || omitted > 0),
            Term::Map { pairs, omitted } => (RowKind::Value, !pairs.is_empty() || omitted > 0),
            _ => (RowKind::Value, false),
        };
        let expanded = expandable && self.expanded.binary_search(&at).is_ok();
        let me = rows.len() as u32;
        rows.push(Row {
            depth,
            at,
            label,
            kind,
            expandable,
            expanded,
            fetchable: kind == RowKind::Cut && path_ok,
            parent,
            step,
        });
        if !expanded {
            return;
        }
        let tree = self.tree(at.part);
        let d = depth + 1;
        let omitted = match t {
            Term::Tuple { elems, omitted } => {
                for (i, e) in elems.iter().enumerate() {
                    let r = TermRef {
                        part: at.part,
                        node: *e,
                    };
                    self.push(
                        rows,
                        r,
                        d,
                        RowLabel::Index(i as u64),
                        Step::Elem(i as u64),
                        me,
                        path_ok,
                    );
                }
                omitted
            }
            Term::List {
                elems,
                improper,
                omitted,
            } => {
                let body = if improper {
                    &elems[..elems.len() - 1]
                } else {
                    elems
                };
                let kw = !improper && is_keyword(tree, body);
                for (i, e) in body.iter().enumerate() {
                    if kw {
                        // `name: value` rows; the path goes through the pair's element 1.
                        let kv = tree.tuple(*e);
                        let key = TermRef {
                            part: at.part,
                            node: kv[0],
                        };
                        let val = TermRef {
                            part: at.part,
                            node: kv[1],
                        };
                        self.push(
                            rows,
                            val,
                            d,
                            RowLabel::Field(key),
                            Step::Pair(i as u64),
                            me,
                            path_ok,
                        );
                    } else {
                        let r = TermRef {
                            part: at.part,
                            node: *e,
                        };
                        self.push(
                            rows,
                            r,
                            d,
                            RowLabel::Index(i as u64),
                            Step::Elem(i as u64),
                            me,
                            path_ok,
                        );
                    }
                }
                if improper {
                    let r = TermRef {
                        part: at.part,
                        node: elems[elems.len() - 1],
                    };
                    // The improper tail cannot be addressed by element index.
                    self.push(
                        rows,
                        r,
                        d,
                        RowLabel::Index(body.len() as u64),
                        Step::Elem(body.len() as u64),
                        me,
                        false,
                    );
                }
                omitted
            }
            Term::Map { pairs, omitted } => {
                let is_struct = struct_name(tree, pairs).is_some();
                for kv in pairs.as_chunks::<2>().0 {
                    if is_struct && tree.as_atom(kv[0]) == Some("__struct__") {
                        continue;
                    }
                    let key = TermRef {
                        part: at.part,
                        node: kv[0],
                    };
                    let val = TermRef {
                        part: at.part,
                        node: kv[1],
                    };
                    let label = if tree.as_atom(kv[0]).is_some() {
                        RowLabel::Field(key)
                    } else {
                        RowLabel::Key(key)
                    };
                    let addressable = self.key_step(key).is_some();
                    self.push(
                        rows,
                        val,
                        d,
                        label,
                        Step::Key(key),
                        me,
                        path_ok && addressable,
                    );
                }
                omitted
            }
            _ => 0,
        };
        // Pages fetched for this collection, in order.
        let mut left = omitted;
        let mut pages: Vec<&Page> = self.pages.iter().filter(|p| p.collection == at).collect();
        pages.sort_by_key(|p| p.offset);
        for p in pages {
            let snap = &self.parts[p.part as usize];
            let pt = snap.tree();
            let proot = snap.root();
            match pt.get(proot) {
                Term::Tuple { elems, .. } | Term::List { elems, .. } => {
                    for (i, e) in elems.iter().enumerate() {
                        let idx = p.offset + i as u64;
                        let r = TermRef {
                            part: p.part,
                            node: *e,
                        };
                        self.push(
                            rows,
                            r,
                            d,
                            RowLabel::Index(idx),
                            Step::Elem(idx),
                            me,
                            path_ok,
                        );
                    }
                }
                Term::Map { pairs, .. } => {
                    for kv in pairs.as_chunks::<2>().0 {
                        let key = TermRef {
                            part: p.part,
                            node: kv[0],
                        };
                        let val = TermRef {
                            part: p.part,
                            node: kv[1],
                        };
                        let label = if pt.as_atom(kv[0]).is_some() {
                            RowLabel::Field(key)
                        } else {
                            RowLabel::Key(key)
                        };
                        let addressable = self.key_step(key).is_some();
                        self.push(
                            rows,
                            val,
                            d,
                            label,
                            Step::Key(key),
                            me,
                            path_ok && addressable,
                        );
                    }
                }
                _ => {}
            }
            left = p.remaining;
        }
        if left > 0 && rows.len() < MAX_ROWS {
            rows.push(Row {
                depth: d,
                at,
                label: RowLabel::Root,
                kind: RowKind::More { omitted: left },
                expandable: false,
                expanded: false,
                fetchable: path_ok,
                parent: me,
                step: Step::None,
            });
        }
    }

    /// The module row `i` names, for source links (E-04): an atom value that is an
    /// Elixir module (`Elixir.MyApp.Cache`), or a struct's module. `None` otherwise.
    pub fn row_module(&self, i: usize) -> Option<&str> {
        let row = self.rows.get(i)?;
        if !matches!(row.kind, RowKind::Value) {
            return None;
        }
        let at = self.resolve(row.at);
        let t = self.tree(at.part);
        match t.get(at.node) {
            Term::Map { pairs, .. } => struct_name(t, pairs),
            _ => t.as_atom(at.node),
        }
        .filter(|a| a.starts_with("Elixir.") && a.len() > 7)
    }

    /// Appends row `i` as one line: its label, then a bounded summary (collapsed
    /// collections in full up to [`SUMMARY_CHARS`], expanded ones as a header).
    pub fn write_row(&self, i: usize, out: &mut String) {
        self.write_label(i, out);
        self.write_value(i, out);
    }

    /// Appends row `i`'s label with its separator (`[2] `, `name: `, `"key" => `); nothing
    /// for the root.
    pub fn write_label(&self, i: usize, out: &mut String) {
        let Some(row) = self.rows.get(i) else { return };
        match row.label {
            RowLabel::Root => {}
            RowLabel::Index(n) => {
                let _ = std::fmt::Write::write_fmt(out, format_args!("[{n}] "));
            }
            RowLabel::Field(k) => {
                let t = self.tree(k.part);
                match t.as_atom(k.node) {
                    Some(a)
                        if !a.starts_with("Elixir.")
                            && a.chars().all(|c| {
                                c.is_alphanumeric() || c == '_' || c == '?' || c == '!'
                            }) =>
                    {
                        out.push_str(a);
                        out.push_str(": ");
                    }
                    Some(a) => {
                        write_atom(a, out);
                        out.push_str(" => ");
                    }
                    None => {}
                }
            }
            RowLabel::Key(k) => {
                write_term(self.tree(k.part), k.node, out, 60);
                out.push_str(" => ");
            }
        }
    }

    /// Appends row `i`'s value: a bounded summary (collapsed collections in full up to
    /// [`SUMMARY_CHARS`], expanded ones as a header).
    pub fn write_value(&self, i: usize, out: &mut String) {
        let Some(row) = self.rows.get(i) else { return };
        match row.kind {
            RowKind::More { omitted } => {
                let _ = std::fmt::Write::write_fmt(out, format_args!("… {omitted} more"));
            }
            RowKind::Cut => {
                write_term(self.tree(row.at.part), row.at.node, out, SUMMARY_CHARS);
            }
            RowKind::Value if row.expanded => {
                let t = self.tree(row.at.part);
                match t.get(row.at.node) {
                    Term::Map { pairs, omitted } => {
                        match struct_name(t, pairs) {
                            Some(s) => {
                                out.push('%');
                                out.push_str(s.strip_prefix("Elixir.").unwrap_or(s));
                                out.push_str("{…}");
                            }
                            None => out.push_str("%{…}"),
                        }
                        let n = pairs.len() as u64 / 2 + omitted;
                        let _ = std::fmt::Write::write_fmt(out, format_args!("  {n} keys"));
                    }
                    Term::List { elems, omitted, .. } => {
                        let n = elems.len() as u64 + omitted;
                        let _ = std::fmt::Write::write_fmt(out, format_args!("[…]  {n} elements"));
                    }
                    Term::Tuple { elems, omitted } => {
                        let n = elems.len() as u64 + omitted;
                        let _ =
                            std::fmt::Write::write_fmt(out, format_args!("{{…}}  {n} elements"));
                    }
                    _ => write_term(t, row.at.node, out, SUMMARY_CHARS),
                }
            }
            RowKind::Value => write_term(self.tree(row.at.part), row.at.node, out, SUMMARY_CHARS),
        }
    }
}

/// Most rows a view flattens (a safety net; real views open far fewer).
pub const MAX_ROWS: usize = 20_000;

/// Why a snapshot is not shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InspectError {
    /// `sys:get_state` did not answer within the timeout (busy or stuck process).
    Timeout(Duration),
    /// The process exited.
    ProcessExited,
    /// Not a gen_server, gen_statem, gen_event or supervisor (the helper never sends OTP
    /// calls to other processes).
    NotSupported(String),
    /// The process uses more memory than the guard; confirm to snapshot it anyway.
    TooLarge {
        /// Process memory in bytes.
        memory: u64,
        /// Guard.
        limit: u64,
    },
    /// The part requested no longer exists (state changed since the snapshot).
    StateChanged,
    /// The VM or the helper connection is gone.
    Disconnected,
    /// Anything else, with the message to show.
    Failed(String),
}

impl InspectError {
    /// The state a failed snapshot or part request is shown as (`timeout`: the request's
    /// `sys:get_state` timeout, for "timed out after N s"). For GUIs that poll the
    /// [`PendingReply`] themselves (off the UI thread) instead of through an [`Inspector`].
    pub fn from_runtime(e: RuntimeError, timeout: Duration) -> InspectError {
        InspectError::from(e, timeout)
    }

    fn from(e: RuntimeError, timeout: Duration) -> InspectError {
        match e {
            RuntimeError::Timeout(_) | RuntimeError::HostTimeout => InspectError::Timeout(timeout),
            RuntimeError::NotFound(_) => InspectError::ProcessExited,
            RuntimeError::NotSupported(m) => InspectError::NotSupported(m),
            RuntimeError::TooLarge { actual, limit, .. } => InspectError::TooLarge {
                memory: actual,
                limit,
            },
            RuntimeError::StateChanged(_) => InspectError::StateChanged,
            RuntimeError::TargetDown(_) => InspectError::Disconnected,
            other => {
                let mut m = String::new();
                let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{other}"));
                InspectError::Failed(m)
            }
        }
    }
}

/// What the inspector panel shows.
#[derive(Debug)]
pub enum InspectorState {
    /// Nothing requested.
    Idle,
    /// Waiting for the snapshot.
    Loading {
        /// Since.
        started: Instant,
    },
    /// A snapshot (possibly with a part fetch in flight: [`Inspector::fetching`]).
    Ready(TermView),
    /// The snapshot failed.
    Failed(InspectError),
}

/// One inspector panel: at most one snapshot request and one part fetch in flight; a new
/// request cancels the previous one (dropping a [`PendingReply`] cancels it in the helper).
#[derive(Debug)]
pub struct Inspector {
    state: InspectorState,
    target: Option<Target>,
    opts: StateOptions,
    pending: Option<PendingReply<StateSnapshot>>,
    part: Option<(FetchRequest, PendingReply<StateSnapshot>)>,
    last_error: Option<InspectError>,
    latency: Option<Duration>,
    started: Option<Instant>,
}

impl Default for Inspector {
    fn default() -> Self {
        Inspector::new()
    }
}

impl Inspector {
    /// An idle inspector.
    pub fn new() -> Inspector {
        Inspector {
            state: InspectorState::Idle,
            target: None,
            opts: StateOptions::default(),
            pending: None,
            part: None,
            last_error: None,
            latency: None,
            started: None,
        }
    }

    /// Current state.
    pub fn state(&self) -> &InspectorState {
        &self.state
    }

    /// The view, when ready.
    pub fn view(&self) -> Option<&TermView> {
        match &self.state {
            InspectorState::Ready(v) => Some(v),
            _ => None,
        }
    }

    /// The view, mutably (toggle rows).
    pub fn view_mut(&mut self) -> Option<&mut TermView> {
        match &mut self.state {
            InspectorState::Ready(v) => Some(v),
            _ => None,
        }
    }

    /// A part fetch is in flight.
    pub fn fetching(&self) -> bool {
        self.part.is_some()
    }

    /// Why the last part fetch failed (the view stays as it was).
    pub fn last_part_error(&self) -> Option<&InspectError> {
        self.last_error.as_ref()
    }

    /// Request to answer time of the last snapshot.
    pub fn latency(&self) -> Option<Duration> {
        self.latency
    }

    /// Explicit user action: snapshot `target`'s state (cancels any request in flight).
    pub fn request(
        &mut self,
        client: &RuntimeClient,
        target: Target,
        opts: StateOptions,
    ) -> Result<(), RuntimeError> {
        self.pending = None;
        self.part = None;
        self.last_error = None;
        let p = client.state(&target, &opts)?;
        let now = Instant::now();
        self.pending = Some(p);
        self.target = Some(target);
        self.opts = opts;
        self.started = Some(now);
        self.state = InspectorState::Loading { started: now };
        Ok(())
    }

    /// Fetches the part for view row `row` (a Cut row or a More row).
    pub fn fetch(&mut self, client: &RuntimeClient, row: usize) -> Result<bool, RuntimeError> {
        let (Some(target), Some(view)) = (&self.target, self.view()) else {
            return Ok(false);
        };
        let Some(req) = view.fetch_request(row) else {
            return Ok(false);
        };
        let p = client.state_at(target, &self.opts, &req.path, req.offset)?;
        self.last_error = None;
        self.part = Some((req, p));
        Ok(true)
    }

    /// Non-blocking: applies answers that arrived. Returns whether anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(p) = &mut self.pending
            && let Some(r) = p.poll()
        {
            self.pending = None;
            self.snapshot_done(r);
            changed = true;
        }
        if let Some((_, p)) = &mut self.part
            && let Some(r) = p.poll()
        {
            let (req, _) = self.part.take().expect("part in flight");
            self.part_done(&req, r);
            changed = true;
        }
        changed
    }

    /// Blocks until the snapshot (and any part fetch) is answered; for background threads
    /// and tests.
    pub fn wait(&mut self) {
        if let Some(p) = self.pending.take() {
            let r = p.wait();
            self.snapshot_done(r);
        }
        if let Some((req, p)) = self.part.take() {
            let r = p.wait();
            self.part_done(&req, r);
        }
    }

    fn snapshot_done(&mut self, r: Result<StateSnapshot, RuntimeError>) {
        self.latency = self.started.map(|s| s.elapsed());
        self.state = match r {
            Ok(s) => InspectorState::Ready(TermView::new(s)),
            Err(e) => InspectorState::Failed(InspectError::from(e, self.opts.timeout)),
        };
    }

    fn part_done(&mut self, req: &FetchRequest, r: Result<StateSnapshot, RuntimeError>) {
        match r {
            Ok(s) => {
                if let InspectorState::Ready(v) = &mut self.state {
                    v.attach(req, s);
                }
            }
            Err(e) => self.last_error = Some(InspectError::from(e, self.opts.timeout)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::term::EtfWriter;

    fn snapshot(state: impl FnOnce(&mut EtfWriter), remaining: u64) -> StateSnapshot {
        let mut w = EtfWriter::new();
        w.map(9);
        w.atom("pid").pid("nonode@nohost", 5, 0, 1);
        w.atom("behaviour").atom("gen_server");
        w.atom("module").atom("Elixir.OtpLab.Big");
        w.atom("state");
        state(&mut w);
        w.atom("truncated").atom("true");
        w.atom("masked").int(1);
        w.atom("memory").int(1000);
        w.atom("elapsed_us").int(10);
        w.atom("remaining").int(remaining as i64);
        StateSnapshot::decode(&w.finish()).unwrap()
    }

    fn lines(v: &TermView) -> Vec<String> {
        (0..v.rows().len())
            .map(|i| {
                let mut s = "  ".repeat(v.rows()[i].depth as usize);
                v.write_row(i, &mut s);
                s
            })
            .collect()
    }

    #[test]
    fn row_module_names_modules_and_structs() {
        let snap = snapshot(
            |w| {
                w.map(3);
                w.atom("cache").atom("Elixir.OtpLab.Cache");
                w.atom("plain").atom("ok");
                w.atom("user")
                    .map(1)
                    .atom("__struct__")
                    .atom("Elixir.MyApp.User");
            },
            0,
        );
        let v = TermView::new(snap);
        let found: Vec<Option<&str>> = (0..v.rows().len()).map(|i| v.row_module(i)).collect();
        assert!(found.contains(&Some("Elixir.OtpLab.Cache")), "{found:?}");
        assert!(found.contains(&Some("Elixir.MyApp.User")), "{found:?}");
        assert_eq!(found.iter().filter(|m| m.is_some()).count(), 2, "{found:?}");
        assert_eq!(
            InspectError::from_runtime(RuntimeError::Busy, Duration::from_secs(2)),
            InspectError::from(RuntimeError::Busy, Duration::from_secs(2))
        );
    }

    #[test]
    fn rows_paths_and_pages() {
        // %{items: [1, 2, 3 | 7 more], kw: [token: **masked**, level: 2],
        //   deep: {:a, <cut tuple>}}
        let snap = snapshot(
            |w| {
                w.map(3);
                w.atom("items")
                    .tuple(5)
                    .atom("$iridis")
                    .atom("more")
                    .atom("list")
                    .list(3)
                    .int(1)
                    .int(2)
                    .int(3)
                    .nil()
                    .int(7);
                w.atom("kw").list(2);
                w.tuple(2)
                    .atom("token")
                    .tuple(3)
                    .atom("$iridis")
                    .atom("masked")
                    .atom("binary");
                w.tuple(2).atom("level").int(2);
                w.nil();
                w.atom("deep").tuple(2).atom("a");
                w.tuple(4)
                    .atom("$iridis")
                    .atom("depth")
                    .atom("tuple")
                    .int(2);
            },
            0,
        );
        let mut v = TermView::new(snap);
        assert_eq!(v.masked(), 1);
        let l = lines(&v);
        assert_eq!(l[0], "%{…}  3 keys");
        // Expand everything that is expandable without a fetch.
        let mut i = 0;
        while i < v.rows().len() {
            if v.rows()[i].expandable && !v.rows()[i].expanded {
                v.toggle(i);
            }
            i += 1;
        }
        let l = lines(&v);
        let text = l.join("\n");
        assert!(text.contains("  items: […]  10 elements"), "{text}");
        assert!(text.contains("    [0] 1"), "{text}");
        assert!(text.contains("    … 7 more"), "{text}");
        assert!(text.contains("    token: **masked**"), "{text}");
        assert!(text.contains("    level: 2"), "{text}");
        assert!(
            text.contains("    [1] ⋯ (tuple of 2, depth limit)"),
            "{text}"
        );
        // The More row asks for elements 3.. of `items`.
        let more = v
            .rows()
            .iter()
            .position(|r| matches!(r.kind, RowKind::More { omitted: 7 }))
            .unwrap();
        let req = v.fetch_request(more).unwrap();
        assert_eq!(req.path, [PathStep::AtomKey("items".into())]);
        assert_eq!((req.offset, req.page), (3, true));
        // The Cut row asks for deep[1].
        let cut = v
            .rows()
            .iter()
            .position(|r| r.kind == RowKind::Cut)
            .unwrap();
        let creq = v.fetch_request(cut).unwrap();
        assert_eq!(
            creq.path,
            [PathStep::AtomKey("deep".into()), PathStep::Elem(1)]
        );
        // A page of 5 with 2 remaining.
        let page = snapshot(
            |w| {
                w.list(5);
                for x in 4..9 {
                    w.int(x);
                }
                w.nil();
            },
            2,
        );
        v.attach(&req, page);
        let text = lines(&v).join("\n");
        assert!(text.contains("    [7] 8"), "{text}");
        assert!(text.contains("    … 2 more"), "{text}");
        let more = v
            .rows()
            .iter()
            .position(|r| matches!(r.kind, RowKind::More { omitted: 2 }))
            .unwrap();
        assert_eq!(v.fetch_request(more).unwrap().offset, 8);
        // The cut subterm replaces its node, expanded.
        let sub = snapshot(
            |w| {
                w.tuple(2).atom("b").int(9);
            },
            0,
        );
        let cut = v
            .rows()
            .iter()
            .position(|r| r.kind == RowKind::Cut)
            .unwrap();
        let creq = v.fetch_request(cut).unwrap();
        v.attach(&creq, sub);
        let text = lines(&v).join("\n");
        assert!(text.contains("      [1] 9"), "{text}");
        assert!(!v.rows().iter().any(|r| r.kind == RowKind::Cut));
    }

    #[test]
    fn keyword_value_paths_go_through_the_pair() {
        let snap = snapshot(
            |w| {
                w.list(1);
                w.tuple(2)
                    .atom("opts")
                    .tuple(4)
                    .atom("$iridis")
                    .atom("depth")
                    .atom("map")
                    .int(3);
                w.nil();
            },
            0,
        );
        let v = TermView::new(snap);
        let cut = v
            .rows()
            .iter()
            .position(|r| r.kind == RowKind::Cut)
            .unwrap();
        let req = v.fetch_request(cut).unwrap();
        assert_eq!(req.path, [PathStep::Elem(0), PathStep::Elem(1)]);
        let mut s = String::new();
        v.write_row(cut, &mut s);
        assert_eq!(s, "opts: ⋯ (map of 3, depth limit)");
    }

    fn part(value: impl FnOnce(&mut EtfWriter), masked: i64, remaining: i64) -> TermPart {
        let mut w = EtfWriter::new();
        w.map(4);
        w.atom("value");
        value(&mut w);
        w.atom("truncated").atom("true");
        w.atom("masked").int(masked);
        w.atom("remaining").int(remaining);
        TermPart::decode(&w.finish()).unwrap()
    }

    #[test]
    fn term_parts_page_like_snapshots() {
        // A debugger value (DBG-05): [1, 2 | 3 more] with a masked field, then its page.
        let base = part(
            |w| {
                w.map(2);
                w.atom("items")
                    .tuple(5)
                    .atom("$iridis")
                    .atom("more")
                    .atom("list")
                    .list(2)
                    .int(1)
                    .int(2)
                    .nil()
                    .int(3);
                w.atom("password")
                    .tuple(3)
                    .atom("$iridis")
                    .atom("masked")
                    .atom("binary");
            },
            1,
            0,
        );
        let mut v: TermView<TermPart> = TermView::new(base);
        assert_eq!(v.masked(), 1);
        v.toggle(1);
        let text = lines_of(&v).join("\n");
        assert!(text.contains("password: **masked**"), "{text}");
        let more = v
            .rows()
            .iter()
            .position(|r| matches!(r.kind, RowKind::More { omitted: 3 }))
            .unwrap();
        let req = v.fetch_request(more).unwrap();
        assert_eq!(req.path, [PathStep::AtomKey("items".into())]);
        assert_eq!((req.offset, req.page), (2, true));
        let page = part(
            |w| {
                w.list(3).int(3).int(4).int(5).nil();
            },
            0,
            0,
        );
        v.attach(&req, page);
        let text = lines_of(&v).join("\n");
        assert!(text.contains("[4] 5"), "{text}");
        assert!(!text.contains("more"), "{text}");
    }

    fn lines_of<P: ViewPart>(v: &TermView<P>) -> Vec<String> {
        (0..v.rows().len())
            .map(|i| {
                let mut s = "  ".repeat(v.rows()[i].depth as usize);
                v.write_row(i, &mut s);
                s
            })
            .collect()
    }
}
