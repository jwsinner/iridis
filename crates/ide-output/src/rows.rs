//! The readable view's rows (O-01; ADR 0800): every visible line of the view is one
//! [`Row`] of the same height, so the UI draws only the rows on screen (a virtualized list)
//! and a card is a run of rows sharing an accent.
//!
//! [`Rows::update`] appends the rows of new entries and rebuilds the tail entry's rows as
//! it grows; it rebuilds everything only when the filter or the expansion changed, or the
//! model moved rows (a repeat folded, a warning superseded, entries dropped by the cap, a
//! child joining a group that is open).

use std::collections::{HashMap, HashSet};

use crate::entry::{Entry, EntryId, Kind, Level};
use crate::frames::Side;
use crate::model::{N_PLUS_ONE, Output};

/// A crash card's or request's term field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    /// The crash's last message.
    LastMessage,
    /// The crash's state.
    State,
    /// A request's parameters.
    Params,
}

/// What a row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// An entry's head: its headline, level, time, counts.
    Head,
    /// A "since last save" separator (index into [`Output::markers`]).
    Marker(usize),
    /// A line of the entry's body (offset into its lines).
    Line(u32),
    /// The entry's reason (a crash card's exception), from line `offset`.
    Reason(u32),
    /// Frame `i` of the entry.
    Frame(u32),
    /// Frames `from..to` folded ("+9 frames in deps and Elixir").
    Folded {
        /// First frame index.
        from: u32,
        /// End frame index.
        to: u32,
    },
    /// A term field's line (`State: %Shop.Cart.State{…}`), folded or open.
    Term(Field),
    /// Row `i` of an open term field's tree (the UI's `TermView` row `i + 1`).
    TermRow(Field, u32),
    /// A request's queries: count and DB time.
    Queries,
    /// The N+1 hint of a request.
    NPlusOne,
    /// The N-01 explanation of the entry's error.
    Explain,
    /// Changeset errors summarised as `field: message` (line `i`).
    Changeset(u32),
}

/// One row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// The entry the row belongs to.
    pub entry: EntryId,
    /// Nesting (0: a top-level entry).
    pub depth: u8,
    /// What it shows.
    pub kind: RowKind,
}

/// What the user filtered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// Hide entries below this level (entries without a level always pass).
    pub min_level: Option<Level>,
    /// Errors only ([`Entry::is_error`]).
    pub errors_only: bool,
    /// Only entries of this application (frames' or handler metadata).
    pub application: Option<String>,
    /// Text search (case-insensitive) over the raw text.
    pub query: String,
    /// Only entries after the last marker.
    pub only_new: bool,
}

impl Filter {
    /// Nothing filtered.
    pub fn is_empty(&self) -> bool {
        *self == Filter::default()
    }
}

/// What is open, against each kind's default ([`default_open`]).
#[derive(Clone, Debug, Default)]
pub struct Expansion {
    toggled: HashSet<EntryId>,
    folds: HashSet<(EntryId, u32)>,
    terms: HashMap<(EntryId, Field), u32>,
    /// Bumped on every change.
    pub version: u64,
}

impl Expansion {
    /// Whether `e`'s body is shown.
    pub fn is_open(&self, e: &Entry) -> bool {
        default_open(e) != self.toggled.contains(&e.id)
    }

    /// Opens or closes `e`.
    pub fn toggle(&mut self, e: &Entry) {
        if !self.toggled.remove(&e.id) {
            self.toggled.insert(e.id);
        }
        self.version += 1;
    }

    /// Opens `e` (no change when open).
    pub fn open(&mut self, e: &Entry) {
        if !self.is_open(e) {
            self.toggle(e);
        }
    }

    /// Whether folded frames starting at `from` are shown.
    pub fn fold_open(&self, id: EntryId, from: u32) -> bool {
        self.folds.contains(&(id, from))
    }

    /// Opens or closes folded frames.
    pub fn toggle_fold(&mut self, id: EntryId, from: u32) {
        if !self.folds.remove(&(id, from)) {
            self.folds.insert((id, from));
        }
        self.version += 1;
    }

    /// The rows an open term field shows below its own line (`None`: folded).
    pub fn term_rows(&self, id: EntryId, f: Field) -> Option<u32> {
        self.terms.get(&(id, f)).copied()
    }

    /// Sets the rows of an open term field (`None`: fold it).
    pub fn set_term_rows(&mut self, id: EntryId, f: Field, rows: Option<u32>) {
        let changed = match rows {
            Some(n) => self.terms.insert((id, f), n) != Some(n),
            None => self.terms.remove(&(id, f)).is_some(),
        };
        if changed {
            self.version += 1;
        }
    }

    /// Whether `(id, f)` is open.
    pub fn term_open(&self, id: EntryId, f: Field) -> bool {
        self.terms.contains_key(&(id, f))
    }
}

/// Entries whose body shows without a click: short ones, crash cards, compile errors,
/// test failures and exceptions (whose stack is folded anyway). Requests and long Logger
/// messages are one row until opened ("collapsed by default when long").
pub fn default_open(e: &Entry) -> bool {
    match e.kind {
        Kind::Crash | Kind::Exception | Kind::TestFailure => true,
        Kind::Compile => e.compile.as_ref().is_some_and(|c| c.error),
        Kind::Request | Kind::Query | Kind::Supervisor | Kind::Processing => false,
        Kind::Log | Kind::Text | Kind::Response => e.line_count() <= 4,
        Kind::Blank | Kind::CompileStart => false,
    }
}

/// Whether the explanation row applies (the UI says which entries N-01 explains).
pub type Explains<'a> = &'a dyn Fn(&Entry) -> bool;

/// See the module docs.
#[derive(Debug, Default)]
pub struct Rows {
    rows: Vec<Row>,
    /// Where the last top-level entry's rows start, its id, and the next marker then.
    tail: Option<(usize, EntryId, usize)>,
    /// Entries before this id are laid out.
    scanned: u32,
    key: (u64, u64, u64),
    filter: Filter,
    /// The next marker to place.
    marker_next: usize,
}

impl Rows {
    /// The rows.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// No rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Brings the rows up to date with `out`.
    pub fn update(
        &mut self,
        out: &Output,
        exp: &Expansion,
        filter: &Filter,
        explains: Explains<'_>,
    ) {
        let key = (out.layout_version, exp.version, filter_hash(filter));
        let rebuild = key != self.key
            || *filter != self.filter
            || out.get(EntryId(self.scanned.saturating_sub(1))).is_none() && self.scanned > 0;
        if rebuild {
            self.rows.clear();
            self.tail = None;
            self.scanned = out.entries().next().map_or(out.next_id().0, |e| e.id.0);
            self.key = key;
            self.filter = filter.clone();
            self.marker_next = 0;
        } else if let Some((start, id, m)) = self.tail {
            // The tail entry may have grown: lay it out again.
            self.rows.truncate(start);
            self.scanned = id.0;
            self.marker_next = m;
            self.tail = None;
        }
        // A new child of an open group earlier than the tail: rebuild.
        if !rebuild {
            let tail_start = self.scanned;
            let needs = out
                .entries()
                .rev()
                .take_while(|e| e.id.0 >= tail_start)
                .any(|e| {
                    e.parent.is_some_and(|p| {
                        p.0 < tail_start
                            && !e.hidden
                            && out
                                .get(p)
                                .is_some_and(|pe| exp.is_open(pe) || pe.kind == Kind::Request)
                    })
                });
            if needs {
                self.key = (u64::MAX, 0, 0);
                return self.update(out, exp, filter, explains);
            }
        }
        let only_new_from = if filter.only_new {
            out.markers().last().map(|m| m.from)
        } else {
            None
        };
        let Some(start) = out
            .index_of(EntryId(self.scanned))
            .or_else(|| (self.scanned < out.next_id().0).then_some(0))
        else {
            self.scanned = out.next_id().0;
            return;
        };
        let markers = out.markers();
        for i in start..out.len() {
            let e = out.at(i).expect("in range");
            if e.parent.is_some() || e.hidden || e.kind == Kind::Blank {
                continue;
            }
            if only_new_from.is_some_and(|f| e.id < f) {
                continue;
            }
            if !passes(out, e, filter) {
                continue;
            }
            let at = self.rows.len();
            let m_at = self.marker_next;
            while self.marker_next < markers.len() && markers[self.marker_next].from <= e.id {
                // Only the newest of markers with nothing between them.
                let next_same = markers
                    .get(self.marker_next + 1)
                    .is_some_and(|n| n.from <= e.id);
                if !next_same {
                    self.rows.push(Row {
                        entry: e.id,
                        depth: 0,
                        kind: RowKind::Marker(self.marker_next),
                    });
                }
                self.marker_next += 1;
            }
            self.entry_rows(out, exp, e, 0, explains);
            self.tail = Some((at, e.id, m_at));
        }
        self.scanned = out.next_id().0;
    }

    fn push(&mut self, e: &Entry, depth: u8, kind: RowKind) {
        self.rows.push(Row {
            entry: e.id,
            depth,
            kind,
        });
    }

    fn entry_rows(
        &mut self,
        out: &Output,
        exp: &Expansion,
        e: &Entry,
        depth: u8,
        explains: Explains<'_>,
    ) {
        self.push(e, depth, RowKind::Head);
        if !exp.is_open(e) {
            return;
        }
        let d = depth.saturating_add(1);
        match e.kind {
            Kind::Request => {
                let Some(r) = e.request.as_ref() else { return };
                if r.processing.is_some_and(|p| out.get(p).is_some()) {
                    self.push(e, d, RowKind::Term(Field::Params));
                    self.term_rows(exp, e, Field::Params, d);
                }
                if r.queries > 0 {
                    self.push(e, d, RowKind::Queries);
                }
                if r.repeated.is_some_and(|(n, _)| n >= N_PLUS_ONE) {
                    self.push(e, d, RowKind::NPlusOne);
                }
                let queries_open = exp.fold_open(e.id, u32::MAX);
                for c in &r.children {
                    let Some(ce) = out.get(*c) else { continue };
                    if ce.hidden || ce.kind == Kind::Processing {
                        continue;
                    }
                    if ce.kind == Kind::Query && !queries_open {
                        continue;
                    }
                    self.entry_rows(out, exp, ce, d, explains);
                }
            }
            Kind::Crash => {
                let mut frames_done = false;
                let crash = e.crash.as_deref();
                for k in 1..body_end(out, e) {
                    let l = out.entry_line(e, k);
                    if crate::line::exception(l).is_some() && !frames_done && e.error.is_some() {
                        self.push(e, d, RowKind::Reason(k));
                        continue;
                    }
                    if crash.is_some_and(|c| c.last_message.is_some_and(|(o, _)| o == k)) {
                        self.push(e, d, RowKind::Term(Field::LastMessage));
                        self.term_rows(exp, e, Field::LastMessage, d);
                        continue;
                    }
                    if crash.is_some_and(|c| c.state.is_some_and(|(o, _)| o == k)) {
                        self.push(e, d, RowKind::Term(Field::State));
                        self.term_rows(exp, e, Field::State, d);
                        continue;
                    }
                    if let Some(fi) = e.frames.iter().position(|f| f.offset == k) {
                        if !e.frames[..fi].iter().any(|f| f.stack == e.frames[fi].stack) {
                            self.frames(exp, e, fi as u32, d);
                        }
                        frames_done = true;
                        continue;
                    }
                    if crate::line::is_blank(l) {
                        continue;
                    }
                    self.push(e, d, RowKind::Line(k));
                }
                if explains(e) {
                    self.push(e, d, RowKind::Explain);
                }
                for a in &e.attached {
                    if let Some(ae) = out.get(*a) {
                        self.entry_rows(out, exp, ae, d, explains);
                    }
                }
            }
            Kind::Compile => {
                for k in 1..body_end(out, e) {
                    if e.frames.iter().any(|f| f.offset == k) {
                        continue;
                    }
                    // `== Compilation error in file … ==` takes its `** (CompileError) …`
                    // line as the headline: don't show it twice.
                    let l = out.entry_line(e, k);
                    if crate::line::exception(l).is_some()
                        && crate::mask::mask_text(l.trim_start()) == e.headline.as_str()
                    {
                        continue;
                    }
                    self.push(e, d, RowKind::Line(k));
                }
                if !e.frames.is_empty() {
                    self.frames(exp, e, 0, d);
                }
                if explains(e) {
                    self.push(e, d, RowKind::Explain);
                }
                if let Some(c) = e.compile.as_ref() {
                    for id in &c.cascade {
                        if let Some(ce) = out.get(*id) {
                            self.entry_rows(out, exp, ce, d, explains);
                        }
                    }
                }
            }
            _ => {
                let mut frames_done = false;
                for k in 1..body_end(out, e) {
                    let l = out.entry_line(e, k);
                    if let Some(fi) = e.frames.iter().position(|f| f.offset == k) {
                        if !frames_done {
                            self.frames(exp, e, fi as u32, d);
                            frames_done = true;
                        }
                        continue;
                    }
                    if crate::line::is_blank(l) && e.kind != Kind::TestFailure {
                        continue;
                    }
                    self.push(e, d, RowKind::Line(k));
                }
                if e.kind == Kind::Exception || e.kind == Kind::Log || e.kind == Kind::TestFailure {
                    let text_has_changeset = (0..e.line_count() as u32)
                        .any(|k| out.entry_line(e, k).contains("#Ecto.Changeset<"));
                    if text_has_changeset {
                        let n = changeset_lines(out, e);
                        for i in 0..n {
                            self.push(e, d, RowKind::Changeset(i as u32));
                        }
                    }
                }
                if explains(e) {
                    self.push(e, d, RowKind::Explain);
                }
            }
        }
    }

    fn term_rows(&mut self, exp: &Expansion, e: &Entry, f: Field, d: u8) {
        if let Some(n) = exp.term_rows(e.id, f) {
            for i in 0..n {
                self.push(e, d.saturating_add(1), RowKind::TermRow(f, i));
            }
        }
    }

    /// The frames of the stack containing frame `first`: project frames shown, runs of
    /// others folded (or shown when their fold is open).
    fn frames(&mut self, exp: &Expansion, e: &Entry, first: u32, d: u8) {
        let stack = e.frames[first as usize].stack;
        let idx: Vec<u32> = (first..e.frames.len() as u32)
            .filter(|&i| e.frames[i as usize].stack == stack)
            .collect();
        let mut k = 0;
        while k < idx.len() {
            let i = idx[k];
            if e.frames[i as usize].side == Side::Project {
                self.push(e, d, RowKind::Frame(i));
                k += 1;
                continue;
            }
            let mut j = k;
            while j < idx.len() && e.frames[idx[j] as usize].side != Side::Project {
                j += 1;
            }
            let (from, to) = (idx[k], idx[j - 1] + 1);
            self.push(e, d, RowKind::Folded { from, to });
            if exp.fold_open(e.id, from) {
                for &x in &idx[k..j] {
                    self.push(e, d.saturating_add(1), RowKind::Frame(x));
                }
            }
            k = j;
        }
    }
}

/// The end of `e`'s body without trailing blank lines (offset).
/// One past `e`'s last non-blank line (at least 1, the head line): `e` has a body when
/// this is above 1.
pub fn body_end(out: &Output, e: &Entry) -> u32 {
    let mut n = e.line_count() as u32;
    while n > 1 && crate::line::is_blank(out.entry_line(e, n - 1)) {
        n -= 1;
    }
    n
}

fn changeset_lines(out: &Output, e: &Entry) -> usize {
    let text = out.entry_text(e);
    crate::term::changeset_errors(&text).len()
}

fn filter_hash(f: &Filter) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    f.hash(&mut h);
    h.finish()
}

impl std::hash::Hash for Filter {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.min_level.hash(h);
        self.errors_only.hash(h);
        self.application.hash(h);
        self.query.hash(h);
        self.only_new.hash(h);
    }
}

/// Whether a top-level entry (with its group) passes the filter.
pub fn passes(out: &Output, e: &Entry, f: &Filter) -> bool {
    if f.is_empty() {
        return true;
    }
    let group: Vec<&Entry> = std::iter::once(e)
        .chain(
            e.request
                .iter()
                .flat_map(|r| r.children.iter())
                .chain(e.compile.iter().flat_map(|c| c.cascade.iter()))
                .chain(e.attached.iter())
                .filter_map(|id| out.get(*id)),
        )
        .collect();
    if f.errors_only && !group.iter().any(|x| x.is_error()) {
        return false;
    }
    if let Some(min) = f.min_level
        && !group.iter().any(|x| x.level.is_none_or(|l| l >= min))
    {
        return false;
    }
    if let Some(app) = &f.application
        && !group
            .iter()
            .any(|x| application_of(x).is_some_and(|a| a == app))
    {
        return false;
    }
    if !f.query.is_empty() {
        let q = f.query.to_lowercase();
        let hit = group
            .iter()
            .any(|x| x.lines.clone().any(|l| contains_ci(out.line(l), &q)));
        if !hit {
            return false;
        }
    }
    true
}

/// The application an entry belongs to: the handler's metadata, else its first project
/// frame's, else its first frame's.
pub fn application_of(e: &Entry) -> Option<&str> {
    if let Some(a) = e.handler.as_ref().and_then(|h| h.application.as_deref()) {
        return Some(a);
    }
    e.frames
        .iter()
        .find(|f| f.side == Side::Project)
        .or(e.frames.first())
        .and_then(|f| f.frame.app.as_deref())
}

fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if hay.is_ascii() && needle_lower.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle_lower.as_bytes());
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    hay.to_lowercase().contains(needle_lower)
}
