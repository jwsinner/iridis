//! The process list model (RT-02, ticket E-02): rows keyed by PID across refreshes,
//! applied from full or incremental PROCESSES answers (ADR 0292, ADR 0293).
//!
//! Rows are kept sorted by [`PidKey`] (binary search, merge-apply). Names are interned in
//! the table's [`Symbols`], so a row is plain integers and applying an answer allocates
//! nothing per row once the buffers have grown. Every row remembers the refresh in which
//! it first appeared and last changed, so the GUI can mark new and changed rows; rows that
//! leave the selection are removed (the supervision tree, not this table, shows exits).

use std::fmt::Write as _;

use super::symbols::{Sym, Symbols, contains_ci};
use crate::helper::protocol::{
    Behaviour, DeltaBase, Mfa, ProcRef, ProcessList, ProcessRow, ProcessStatus, STREAMS,
};
use crate::helper::term::{Pid, TermTree};

/// A local process identity within one VM incarnation (node creation included, so a
/// restarted VM's PIDs never match an earlier one's).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PidKey {
    /// Process number.
    pub id: u32,
    /// Serial.
    pub serial: u32,
    /// Node incarnation.
    pub creation: u32,
}

impl PidKey {
    /// The key of a decoded PID.
    pub fn of(p: Pid) -> PidKey {
        PidKey {
            id: p.id,
            serial: p.serial,
            creation: p.creation,
        }
    }

    /// Appends `<0.ID.SERIAL>` (how the VM prints its own PIDs).
    pub fn write(&self, out: &mut String) {
        let _ = write!(out, "<0.{}.{}>", self.id, self.serial);
    }
}

/// `{M, F, A}` with interned names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SymMfa {
    /// Module.
    pub module: Sym,
    /// Function.
    pub function: Sym,
    /// Arity.
    pub arity: u8,
}

/// The first ancestor of a process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    /// A parent PID.
    Pid(PidKey),
    /// A registered name (ancestors are recorded by name when the parent had one).
    Name(Sym),
}

/// One row of the process table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcRow {
    /// Identity.
    pub pid: PidKey,
    /// Status (`Dead` for a selected PID that no longer exists).
    pub status: ProcessStatus,
    /// Registered name.
    pub name: Option<Sym>,
    /// Current function.
    pub current: Option<SymMfa>,
    /// Initial call (the user's module for OTP processes).
    pub initial: Option<SymMfa>,
    /// Message queue length.
    pub message_queue_len: u64,
    /// Memory in bytes.
    pub memory: u64,
    /// Reductions.
    pub reductions: u64,
    /// Links.
    pub links: u32,
    /// Monitors.
    pub monitors: u32,
    /// First ancestor.
    pub parent: Option<Parent>,
    /// OTP behaviour, when detected.
    pub behaviour: Option<Behaviour>,
    /// Refresh number in which this row first appeared.
    pub first_seen: u32,
    /// Refresh number in which this row last changed (equal to `first_seen` for new rows).
    pub changed: u32,
}

impl ProcRow {
    fn same_values(&self, o: &ProcRow) -> bool {
        (
            self.status,
            self.name,
            self.current,
            self.initial,
            self.message_queue_len,
            self.memory,
            self.reductions,
            self.links,
            self.monitors,
            self.parent,
            self.behaviour,
        ) == (
            o.status,
            o.name,
            o.current,
            o.initial,
            o.message_queue_len,
            o.memory,
            o.reductions,
            o.links,
            o.monitors,
            o.parent,
            o.behaviour,
        )
    }
}

/// What one [`ProcessTable::apply`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApplyStats {
    /// The answer was incremental.
    pub delta: bool,
    /// Rows received.
    pub received: u32,
    /// Rows unchanged (incremental: not sent; full: identical to the previous row).
    pub same: u64,
    /// Rows removed.
    pub removed: u32,
    /// Rows added.
    pub added: u32,
}

/// Why an answer was not applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// An incremental answer for a base this table does not hold (it applied another
    /// answer in between, or was reset): discard it and refresh again (the helper then
    /// answers in full).
    BaseMismatch,
}

/// The process list of one session.
#[derive(Clone, Debug)]
pub struct ProcessTable {
    syms: Symbols,
    rows: Vec<ProcRow>,
    next: Vec<ProcRow>,
    fresh: Vec<ProcRow>,
    atoms: Vec<Sym>,
    gone: Vec<PidKey>,
    stream: u8,
    base: u64,
    refresh: u32,
    total: u64,
    omitted: u64,
}

impl ProcessTable {
    /// An empty table refreshing on incremental stream `stream` (one stream per view that
    /// refreshes its own selection; clamped to `0..STREAMS`).
    pub fn new(stream: u8) -> ProcessTable {
        ProcessTable {
            syms: Symbols::new(),
            rows: Vec::new(),
            next: Vec::new(),
            fresh: Vec::new(),
            atoms: Vec::new(),
            gone: Vec::new(),
            stream: stream.min(STREAMS - 1),
            base: 0,
            refresh: 0,
            total: 0,
            omitted: 0,
        }
    }

    /// Where the next incremental request starts ([`RuntimeClient::processes_delta`](crate::helper::RuntimeClient::processes_delta)).
    pub fn delta_base(&self) -> DeltaBase {
        DeltaBase {
            stream: self.stream,
            base: self.base,
        }
    }

    /// Forgets the incremental base (the next answer will be full); rows stay.
    pub fn reset_base(&mut self) {
        self.base = 0;
    }

    /// Rows sorted by PID.
    pub fn rows(&self) -> &[ProcRow] {
        &self.rows
    }

    /// The row for `pid`.
    pub fn get(&self, pid: PidKey) -> Option<&ProcRow> {
        self.rows
            .binary_search_by_key(&pid, |r| r.pid)
            .ok()
            .map(|i| &self.rows[i])
    }

    /// Interned names.
    pub fn symbols(&self) -> &Symbols {
        &self.syms
    }

    /// Text of a symbol.
    pub fn sym(&self, s: Sym) -> &str {
        self.syms.get(s)
    }

    /// Processes the last answer selected.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Processes the last answer left out (row limit, byte budget): shown as "N more".
    pub fn omitted(&self) -> u64 {
        self.omitted
    }

    /// Number of answers applied.
    pub fn refreshes(&self) -> u32 {
        self.refresh
    }

    fn mfa(&self, m: Option<Mfa>) -> Option<SymMfa> {
        m.map(|m| SymMfa {
            module: self.atoms[m.module.0 as usize],
            function: self.atoms[m.function.0 as usize],
            arity: m.arity,
        })
    }

    fn convert(&self, tree: &TermTree, r: &ProcessRow) -> ProcRow {
        let parent = r.parent.and_then(|p| match p {
            ProcRef::Pid(p) => Some(Parent::Pid(PidKey::of(p))),
            ProcRef::Term(n) => tree
                .as_atom_id(n)
                .map(|a| Parent::Name(self.atoms[a.0 as usize])),
        });
        ProcRow {
            pid: PidKey::of(r.pid),
            status: r.status,
            name: r.name.map(|a| self.atoms[a.0 as usize]),
            current: self.mfa(r.current),
            initial: self.mfa(r.initial),
            message_queue_len: r.message_queue_len,
            memory: r.memory,
            reductions: r.reductions,
            links: r.links,
            monitors: r.monitors,
            parent,
            behaviour: r.behaviour,
            first_seen: self.refresh,
            changed: self.refresh,
        }
    }

    /// Applies one PROCESSES answer (full or incremental). An incremental answer must be
    /// for this table's current base; otherwise [`ApplyError::BaseMismatch`] and nothing
    /// changes. A full answer replaces the selection (rows keep their `first_seen`, and
    /// `changed` only moves for rows whose values differ).
    pub fn apply(&mut self, list: &ProcessList) -> Result<ApplyStats, ApplyError> {
        if list.delta && (self.base == 0 || list.from_base != self.base) {
            return Err(ApplyError::BaseMismatch);
        }
        self.refresh += 1;
        let tree = list.tree();
        let mut atoms = std::mem::take(&mut self.atoms);
        self.syms.map_atoms(tree, &mut atoms);
        self.atoms = atoms;
        let mut fresh = std::mem::take(&mut self.fresh);
        fresh.clear();
        fresh.extend(list.rows.iter().map(|r| self.convert(tree, r)));
        // erlang:processes() order is nearly PID order: this sort is close to linear.
        fresh.sort_unstable_by_key(|r| r.pid);
        fresh.dedup_by_key(|r| r.pid);
        let mut gone = std::mem::take(&mut self.gone);
        gone.clear();
        if list.delta {
            gone.extend(list.gone.iter().map(|p| PidKey::of(*p)));
            gone.sort_unstable();
        }
        let stats = self.merge(&fresh, &gone, list.delta, list.same);
        self.fresh = fresh;
        self.gone = gone;
        self.base = list.base;
        self.total = list.total;
        self.omitted = list.omitted;
        Ok(stats)
    }

    /// Merges sorted `fresh` rows (and, for incremental answers, removes sorted `gone`)
    /// into `rows` in one pass.
    fn merge(&mut self, fresh: &[ProcRow], gone: &[PidKey], delta: bool, same: u64) -> ApplyStats {
        let now = self.refresh;
        let mut st = ApplyStats {
            delta,
            received: fresh.len() as u32,
            same: if delta { same } else { 0 },
            ..ApplyStats::default()
        };
        let mut next = std::mem::take(&mut self.next);
        next.clear();
        next.reserve(self.rows.len().max(fresh.len()));
        let (mut i, mut j, mut g) = (0, 0, 0);
        let old = &self.rows;
        while i < old.len() || j < fresh.len() {
            let take_old = j == fresh.len() || (i < old.len() && old[i].pid < fresh[j].pid);
            if take_old {
                let o = old[i];
                i += 1;
                if delta {
                    while g < gone.len() && gone[g] < o.pid {
                        g += 1;
                    }
                    if g < gone.len() && gone[g] == o.pid {
                        st.removed += 1;
                    } else {
                        next.push(o);
                    }
                } else {
                    // A full answer is the whole selection: rows it lacks are gone.
                    st.removed += 1;
                }
                continue;
            }
            let mut f = fresh[j];
            j += 1;
            if i < old.len() && old[i].pid == f.pid {
                let o = old[i];
                i += 1;
                f.first_seen = o.first_seen;
                if o.same_values(&f) {
                    f.changed = o.changed;
                    if !delta {
                        st.same += 1;
                    }
                } else {
                    f.changed = now;
                }
            } else {
                st.added += 1;
            }
            next.push(f);
        }
        self.next = std::mem::replace(&mut self.rows, next);
        st
    }

    /// Indices of rows matching `query` (case-insensitive substring of the registered
    /// name, the initial or current module, or the PID text `0.ID.SERIAL`), in PID order.
    /// `out` is cleared and reused; `query` is matched as given (ASCII case folding only).
    pub fn search(&self, query: &str, out: &mut Vec<u32>) {
        out.clear();
        let mut q = [0u8; 128];
        let n = query.len().min(q.len());
        for (d, s) in q.iter_mut().zip(query.as_bytes()) {
            *d = s.to_ascii_lowercase();
        }
        let Ok(q) = std::str::from_utf8(&q[..n]) else {
            return;
        };
        let q = q.trim();
        let mut pid_text = String::with_capacity(24);
        for (i, r) in self.rows.iter().enumerate() {
            let hit = |s: Option<Sym>| s.is_some_and(|s| contains_ci(self.syms.get(s), q));
            let mut m =
                hit(r.name) || hit(r.initial.map(|m| m.module)) || hit(r.current.map(|m| m.module));
            if !m {
                pid_text.clear();
                r.pid.write(&mut pid_text);
                m = contains_ci(&pid_text, q);
            }
            if m {
                out.push(i as u32);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::term::EtfWriter;

    /// A PROCESSES answer: rows of (id, reductions), delta fields optional.
    fn answer(rows: &[(u32, i64)], delta: Option<(u64, u64, &[u32])>) -> ProcessList {
        let mut w = EtfWriter::new();
        w.map(if delta.is_some() { 8 } else { 3 });
        w.atom("rows").list(rows.len() as u32);
        for (id, reds) in rows {
            w.tuple(14);
            w.pid("nonode@nohost", *id, 0, 1);
            w.atom("undefined");
            w.tuple(3).atom("gen_server").atom("loop").int(7);
            w.tuple(3).atom("Elixir.OtpLab.Worker").atom("init").int(1);
            w.atom("waiting").int(0).int(2000).int(*reds).int(1);
            w.list(0).int(0).list(0);
            w.atom("undefined").atom("gen_server");
        }
        if !rows.is_empty() {
            w.nil();
        }
        w.atom("total").int(rows.len() as i64);
        w.atom("omitted").int(0);
        if let Some((base, same, gone)) = delta {
            w.atom("delta").atom("true");
            w.atom("from").int(base as i64 - 1);
            w.atom("base").int(base as i64);
            w.atom("same").int(same as i64);
            w.atom("gone").list(gone.len() as u32);
            for g in gone {
                w.pid("nonode@nohost", *g, 0, 1);
            }
            if !gone.is_empty() {
                w.nil();
            }
        }
        ProcessList::decode(&w.finish()).unwrap()
    }

    fn with_base(mut l: ProcessList, base: u64) -> ProcessList {
        l.base = base;
        l
    }

    #[test]
    fn full_then_incremental_matches_full() {
        let mut t = ProcessTable::new(0);
        let s = t
            .apply(&with_base(answer(&[(30, 5), (10, 5), (20, 5)], None), 7))
            .unwrap();
        assert_eq!((s.added, s.removed), (3, 0));
        assert_eq!(
            t.rows().iter().map(|r| r.pid.id).collect::<Vec<_>>(),
            [10, 20, 30]
        );
        assert_eq!(t.delta_base().base, 7);
        // 20 changed, 30 exited, 40 is new; 10 unchanged (not sent).
        let d = answer(&[(40, 1), (20, 9)], Some((8, 1, &[30])));
        let s = t.apply(&d).unwrap();
        assert_eq!((s.added, s.removed, s.same, s.received), (1, 1, 1, 2));
        let ids: Vec<_> = t.rows().iter().map(|r| (r.pid.id, r.reductions)).collect();
        assert_eq!(ids, [(10, 5), (20, 9), (40, 1)]);
        let r20 = t
            .get(PidKey {
                id: 20,
                serial: 0,
                creation: 1,
            })
            .unwrap();
        assert_eq!((r20.first_seen, r20.changed), (1, 2));
        let r10 = t
            .get(PidKey {
                id: 10,
                serial: 0,
                creation: 1,
            })
            .unwrap();
        assert_eq!((r10.first_seen, r10.changed), (1, 1));
        // The same state reached by full answers only.
        let mut f = ProcessTable::new(1);
        f.apply(&answer(&[(10, 5), (20, 5), (30, 5)], None))
            .unwrap();
        f.apply(&answer(&[(10, 5), (20, 9), (40, 1)], None))
            .unwrap();
        assert_eq!(f.rows(), t.rows());
        assert_eq!(
            t.sym(t.rows()[0].initial.unwrap().module),
            "Elixir.OtpLab.Worker"
        );
    }

    #[test]
    fn incremental_without_base_is_refused() {
        let mut t = ProcessTable::new(0);
        let d = answer(&[(1, 1)], Some((5, 0, &[])));
        assert_eq!(t.apply(&d), Err(ApplyError::BaseMismatch));
        assert!(t.rows().is_empty());
    }

    #[test]
    fn search_by_name_module_and_pid() {
        let mut t = ProcessTable::new(0);
        t.apply(&answer(&[(123, 1), (77, 1)], None)).unwrap();
        let mut out = Vec::new();
        t.search("otplab.WORKER", &mut out);
        assert_eq!(out.len(), 2);
        t.search("0.123", &mut out);
        assert_eq!(out, [1]);
        t.search("nothing", &mut out);
        assert!(out.is_empty());
    }
}
