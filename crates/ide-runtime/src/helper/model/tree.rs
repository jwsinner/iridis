//! The supervision tree model (RT-02, ticket E-02; ADR 0293): applications → top
//! supervisors → children, with stable node IDs across refreshes, restart detection and
//! visible bounds.
//!
//! **Identity.** A child is identified by its supervisor's node and its child ID (the term
//! from the child spec), so a restarted child keeps its node and shows `Restarted` with the
//! previous PID. Children with ID `undefined` (DynamicSupervisor, `simple_one_for_one`)
//! have no stable ID: they are identified by PID, so a restarted dynamic child is an exited
//! node plus a new one (spec W1: "a restarted process is a different PID").
//!
//! **Incremental.** Each expanded supervisor keeps the stamp of its last full expansion;
//! [`SupervisionTree::plan`] asks only with that stamp, and an unchanged supervisor's
//! answer ([`ChildrenUpdate::Unchanged`]) keeps its children without any work (ADR 0292).
//!
//! **Storage.** Nodes live in one arena addressed by [`TreeNodeId`] (index + generation, so
//! an ID of a removed node never aliases a new one); children lists are spans of one
//! `kids` vector; names are interned.

use super::procs::PidKey;
use super::symbols::{Sym, Symbols};
use crate::helper::protocol::{
    Applications, ChildProcess, ChildType, Children, ChildrenUpdate, OwnedPid, RuntimeError, Target,
};
use crate::helper::render::write_term;
use crate::helper::term::{NodeId, Term, TermTree, fnv1a};

/// A node of the tree; stays valid until the node is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TreeNodeId {
    index: u32,
    generation: u32,
}

/// What a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// A running application (its only child is its top supervisor, if it has one).
    Application,
    /// An application's top supervisor.
    TopSupervisor,
    /// A child of a supervisor.
    Child(ChildType),
}

/// A child's state as of its supervisor's last expansion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildState {
    /// Running.
    Running,
    /// Being restarted by its supervisor.
    Restarting,
    /// Not running (a temporary child that exited, or not started).
    NotRunning,
    /// No longer listed by its supervisor (or the supervisor is gone): shown until the
    /// next expansion of that supervisor, then removed.
    Exited,
}

/// The outcome of the last expansion request for a supervisor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expansion {
    /// Not requested yet.
    Pending,
    /// Children are as listed.
    Listed,
    /// More children than the scale guard allows; expand with `confirm` (spec §8.8.2).
    Refused {
        /// Children.
        count: u64,
        /// Limit.
        limit: u64,
    },
    /// The request failed; the message says why (timeout, not a supervisor, ...).
    Failed(String),
}

/// One node.
#[derive(Clone, Debug)]
pub struct TreeNode {
    /// What it is.
    pub kind: NodeKind,
    /// Parent node (`None` for applications).
    pub parent: Option<TreeNodeId>,
    /// Application name, or the child ID rendered (`OtpLab.Config`, `:undefined`).
    pub label: Sym,
    /// Registered name of the process.
    pub name: Option<Sym>,
    /// First module of the child spec (`OtpLab.Worker`), when it names one.
    pub module: Option<Sym>,
    /// Current process.
    pub pid: Option<PidKey>,
    /// State.
    pub state: ChildState,
    /// Times this node's process changed PID while listed (restarts seen by refreshes).
    pub restarts: u32,
    /// The PID before the last restart.
    pub previous_pid: Option<PidKey>,
    /// Can be expanded (a supervisor, as its child spec says).
    pub is_supervisor: bool,
    /// The user wants its children (only expanded supervisors are refreshed).
    pub expanded: bool,
    /// Last expansion outcome.
    pub expansion: Expansion,
    /// Total children at the last expansion.
    pub total: u64,
    /// Children beyond the per-expansion limit ("N more").
    pub omitted: u64,
    /// Refresh number in which the node appeared.
    pub first_seen: u32,
    /// Refresh number in which its PID or state last changed.
    pub changed: u32,
    kids: (u32, u32),
    key: u64,
    last_pid: Option<PidKey>,
    stamp: Option<u64>,
    fetched: u32,
    node_name: Option<Sym>,
    alive: bool,
}

/// One supervisor to expand in this refresh.
#[derive(Clone, Debug)]
pub struct PlannedRequest {
    /// The supervisor's node.
    pub node: TreeNodeId,
    /// Request target.
    pub target: Target,
    /// Stamp for an incremental request.
    pub stamp: Option<u64>,
}

/// Counts for one refresh.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TreeStats {
    /// Expansion answers applied.
    pub answers: u32,
    /// Of which unchanged (no list sent).
    pub unchanged: u32,
    /// Child rows received.
    pub rows: u32,
    /// Children seen restarted.
    pub restarted: u32,
    /// Children that appeared.
    pub added: u32,
    /// Children marked exited.
    pub exited: u32,
}

/// The tree of one session.
#[derive(Clone, Debug, Default)]
pub struct SupervisionTree {
    nodes: Vec<TreeNode>,
    generations: Vec<u32>,
    free: Vec<u32>,
    kids: Vec<TreeNodeId>,
    garbage: usize,
    roots: Vec<TreeNodeId>,
    syms: Symbols,
    refresh: u32,
    stats: TreeStats,
    scratch: Vec<(u64, TreeNodeId)>,
    label: String,
}

const UNDEFINED_KEY: u64 = 0;

impl SupervisionTree {
    /// An empty tree.
    pub fn new() -> SupervisionTree {
        SupervisionTree::default()
    }

    /// Text of a symbol.
    pub fn sym(&self, s: Sym) -> &str {
        self.syms.get(s)
    }

    /// Applications, in the order the VM reported them.
    pub fn roots(&self) -> &[TreeNodeId] {
        &self.roots
    }

    /// The node `id`, unless it was removed.
    pub fn get(&self, id: TreeNodeId) -> Option<&TreeNode> {
        let i = id.index as usize;
        (self.generations.get(i) == Some(&id.generation) && self.nodes[i].alive)
            .then(|| &self.nodes[i])
    }

    /// Children of `id` in supervisor order (exited ones last).
    pub fn children(&self, id: TreeNodeId) -> &[TreeNodeId] {
        match self.get(id) {
            Some(n) => &self.kids[n.kids.0 as usize..(n.kids.0 + n.kids.1) as usize],
            None => &[],
        }
    }

    /// Counts of the current refresh.
    pub fn stats(&self) -> TreeStats {
        self.stats
    }

    /// Number of live nodes.
    pub fn len(&self) -> usize {
        self.nodes.len() - self.free.len()
    }

    /// No nodes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Marks `id` expanded (its children are fetched by the next [`plan`](Self::plan)).
    pub fn expand(&mut self, id: TreeNodeId) {
        if let Some(n) = self.get_mut(id)
            && n.is_supervisor
        {
            n.expanded = true;
        }
    }

    /// Collapses `id` and forgets its children (they are fetched again on expand).
    pub fn collapse(&mut self, id: TreeNodeId) {
        if self.get(id).is_none() {
            return;
        }
        self.drop_kids(id);
        if let Some(n) = self.get_mut(id) {
            n.expanded = false;
            n.stamp = None;
            n.expansion = Expansion::Pending;
        }
    }

    /// Expands every supervisor at most `max_depth` levels below an application (the
    /// "expand all" action, and tests). Returns how many were newly expanded.
    pub fn expand_all(&mut self, max_depth: u32) -> usize {
        let mut n = 0;
        for i in 0..self.nodes.len() {
            if !self.nodes[i].alive || !self.nodes[i].is_supervisor || self.nodes[i].expanded {
                continue;
            }
            let mut depth = 0;
            let mut p = self.nodes[i].parent;
            while let Some(id) = p {
                depth += 1;
                p = self.get(id).and_then(|n| n.parent);
            }
            if depth <= max_depth && self.nodes[i].state != ChildState::Exited {
                self.nodes[i].expanded = true;
                n += 1;
            }
        }
        n
    }

    /// Starts a refresh: the next [`plan`](Self::plan) lists every expanded supervisor.
    pub fn begin_refresh(&mut self) {
        self.refresh += 1;
        self.stats = TreeStats::default();
    }

    /// Refresh number (incremented by [`begin_refresh`](Self::begin_refresh)).
    pub fn refreshes(&self) -> u32 {
        self.refresh
    }

    fn get_mut(&mut self, id: TreeNodeId) -> Option<&mut TreeNode> {
        let i = id.index as usize;
        (self.generations.get(i) == Some(&id.generation) && self.nodes[i].alive)
            .then(|| &mut self.nodes[i])
    }

    fn alloc(&mut self, n: TreeNode) -> TreeNodeId {
        match self.free.pop() {
            Some(i) => {
                self.generations[i as usize] += 1;
                self.nodes[i as usize] = n;
                TreeNodeId {
                    index: i,
                    generation: self.generations[i as usize],
                }
            }
            None => {
                self.nodes.push(n);
                self.generations.push(0);
                TreeNodeId {
                    index: self.nodes.len() as u32 - 1,
                    generation: 0,
                }
            }
        }
    }

    fn node(&self, kind: NodeKind, parent: Option<TreeNodeId>, label: Sym) -> TreeNode {
        TreeNode {
            kind,
            parent,
            label,
            name: None,
            module: None,
            pid: None,
            state: ChildState::Running,
            restarts: 0,
            previous_pid: None,
            is_supervisor: false,
            expanded: false,
            expansion: Expansion::Pending,
            total: 0,
            omitted: 0,
            first_seen: self.refresh,
            changed: self.refresh,
            kids: (0, 0),
            key: UNDEFINED_KEY,
            last_pid: None,
            stamp: None,
            fetched: 0,
            node_name: None,
            alive: true,
        }
    }

    /// Removes `id`'s children (recursively) and empties its span.
    fn drop_kids(&mut self, id: TreeNodeId) {
        let Some(n) = self.get(id) else { return };
        let (start, len) = n.kids;
        for k in start..start + len {
            let kid = self.kids[k as usize];
            self.remove(kid);
        }
        self.garbage += len as usize;
        if let Some(n) = self.get_mut(id) {
            n.kids = (0, 0);
        }
    }

    fn remove(&mut self, id: TreeNodeId) {
        if self.get(id).is_none() {
            return;
        }
        self.drop_kids(id);
        self.nodes[id.index as usize].alive = false;
        self.free.push(id.index);
    }

    fn set_kids(&mut self, id: TreeNodeId, kids: &[TreeNodeId]) {
        let old = self.get(id).map_or(0, |n| n.kids.1) as usize;
        self.garbage += old;
        // Compact when more than half of the kids vector is stale spans.
        if self.garbage > 4096 && self.garbage * 2 > self.kids.len() {
            self.compact();
        }
        let start = self.kids.len() as u32;
        self.kids.extend_from_slice(kids);
        if let Some(n) = self.get_mut(id) {
            n.kids = (start, kids.len() as u32);
        }
    }

    fn compact(&mut self) {
        let mut fresh = Vec::with_capacity(self.kids.len() - self.garbage);
        for i in 0..self.nodes.len() {
            if !self.nodes[i].alive {
                continue;
            }
            let (s, l) = self.nodes[i].kids;
            let start = fresh.len() as u32;
            fresh.extend_from_slice(&self.kids[s as usize..(s + l) as usize]);
            self.nodes[i].kids = (start, l);
        }
        self.kids = fresh;
        self.garbage = 0;
    }

    /// Applies the application list: applications appear, disappear and keep their nodes
    /// across refreshes; a top supervisor with a new PID counts as restarted, and its
    /// expansion is redone.
    pub fn apply_applications(&mut self, apps: &Applications) {
        let mut roots = Vec::with_capacity(apps.apps.len());
        for app in &apps.apps {
            let label = self.syms.intern(&app.name);
            let existing = self
                .roots
                .iter()
                .copied()
                .find(|r| self.get(*r).is_some_and(|n| n.label == label));
            let id = match existing {
                Some(id) => id,
                None => {
                    let n = self.node(NodeKind::Application, None, label);
                    self.alloc(n)
                }
            };
            roots.push(id);
            let top = app.top_supervisor.as_ref().map(owned_key);
            let top_name = app.top_name.as_deref().map(|n| self.syms.intern(n));
            let node_name = app
                .top_supervisor
                .as_ref()
                .map(|p| self.syms.intern(&p.node));
            let current = self.children(id).first().copied();
            match (top, current) {
                (None, Some(c)) => {
                    self.remove(c);
                    self.set_kids(id, &[]);
                }
                (None, None) => {}
                (Some(pid), Some(c)) => {
                    let now = self.refresh;
                    if let Some(n) = self.get_mut(c) {
                        if n.pid != Some(pid) {
                            n.previous_pid = n.pid;
                            n.pid = Some(pid);
                            n.last_pid = Some(pid);
                            n.restarts += 1;
                            n.changed = now;
                            n.stamp = None;
                            n.state = ChildState::Running;
                        }
                        n.name = top_name.or(n.name);
                        n.node_name = node_name;
                    }
                }
                (Some(pid), None) => {
                    let mut n = self.node(NodeKind::TopSupervisor, Some(id), label);
                    n.pid = Some(pid);
                    n.last_pid = Some(pid);
                    n.name = top_name;
                    n.is_supervisor = true;
                    n.node_name = node_name;
                    if let Some(name) = top_name {
                        n.label = name;
                    }
                    let c = self.alloc(n);
                    self.set_kids(id, &[c]);
                }
            }
        }
        for old in std::mem::take(&mut self.roots) {
            if !roots.contains(&old) {
                self.remove(old);
            }
        }
        self.roots = roots;
    }

    /// The top supervisor node of application `name`.
    pub fn top_supervisor(&self, name: &str) -> Option<TreeNodeId> {
        let s = self.syms.find(name)?;
        let app = self
            .roots
            .iter()
            .find(|r| self.get(**r).is_some_and(|n| n.label == s))?;
        self.children(*app).first().copied()
    }

    /// Expanded supervisors not yet fetched in this refresh, with their stamps.
    pub fn plan(&self) -> Vec<PlannedRequest> {
        let mut out = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !n.alive || !n.expanded || !n.is_supervisor || n.fetched >= self.refresh {
                continue;
            }
            if n.state == ChildState::Exited {
                continue;
            }
            let (Some(pid), Some(node)) = (n.pid, n.node_name) else {
                continue;
            };
            out.push(PlannedRequest {
                node: TreeNodeId {
                    index: i as u32,
                    generation: self.generations[i],
                },
                target: Target::Pid(OwnedPid {
                    node: self.syms.get(node).into(),
                    id: pid.id,
                    serial: pid.serial,
                    creation: pid.creation,
                }),
                stamp: n.stamp,
            });
        }
        out
    }

    /// Applies the answer to a planned expansion of `id`.
    pub fn apply_children(&mut self, id: TreeNodeId, answer: Result<ChildrenUpdate, RuntimeError>) {
        let now = self.refresh;
        let Some(n) = self.get_mut(id) else { return };
        n.fetched = now;
        self.stats.answers += 1;
        match answer {
            Ok(ChildrenUpdate::Unchanged { .. }) => {
                self.stats.unchanged += 1;
                // Exited children were shown for one refresh; the supervisor still lists
                // the same children, so none are exited now.
                self.prune_exited(id);
            }
            Ok(ChildrenUpdate::Changed(c)) => self.reconcile(id, &c),
            Err(RuntimeError::NotFound(_)) => {
                // The supervisor itself is gone; its parent's next expansion shows it.
                self.mark_exited_below(id);
                if let Some(n) = self.get_mut(id) {
                    n.expansion = Expansion::Failed(String::from("process exited"));
                    n.stamp = None;
                }
            }
            Err(RuntimeError::TooLarge { actual, limit, .. }) => {
                if let Some(n) = self.get_mut(id) {
                    n.expansion = Expansion::Refused {
                        count: actual,
                        limit,
                    };
                    n.stamp = None;
                }
            }
            Err(e) => {
                let mut m = String::new();
                let _ = std::fmt::Write::write_fmt(&mut m, format_args!("{e}"));
                if let Some(n) = self.get_mut(id) {
                    n.expansion = Expansion::Failed(m);
                    n.stamp = None;
                }
            }
        }
    }

    fn prune_exited(&mut self, id: TreeNodeId) {
        let kids = self.children(id);
        if !kids
            .iter()
            .any(|k| self.get(*k).is_some_and(|n| n.state == ChildState::Exited))
        {
            return;
        }
        let keep: Vec<TreeNodeId> = kids
            .iter()
            .copied()
            .filter(|k| self.get(*k).is_some_and(|n| n.state != ChildState::Exited))
            .collect();
        let gone: Vec<TreeNodeId> = kids
            .iter()
            .copied()
            .filter(|k| self.get(*k).is_some_and(|n| n.state == ChildState::Exited))
            .collect();
        for g in gone {
            self.remove(g);
        }
        self.set_kids(id, &keep);
    }

    fn mark_exited_below(&mut self, id: TreeNodeId) {
        let now = self.refresh;
        let kids: Vec<TreeNodeId> = self.children(id).to_vec();
        for k in kids {
            if let Some(n) = self.get_mut(k)
                && n.state != ChildState::Exited
            {
                n.state = ChildState::Exited;
                n.changed = now;
                self.stats.exited += 1;
            }
        }
    }

    /// Identity key of a child row: hash of the child ID term (atoms by text), or
    /// [`UNDEFINED_KEY`] for `undefined` IDs.
    fn child_key(tree: &TermTree, id: NodeId) -> u64 {
        if tree.as_atom(id) == Some("undefined") {
            return UNDEFINED_KEY;
        }
        let mut h = Hasher(0xcbf2_9ce4_8422_2325);
        hash_term(tree, id, &mut h, 0);
        h.0.max(1)
    }

    fn reconcile(&mut self, id: TreeNodeId, c: &Children) {
        let now = self.refresh;
        let tree = c.tree();
        // Old children: exited ones from the previous refresh are dropped now; the rest are
        // matched by key (static IDs) or PID (dynamic).
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        let old: Vec<TreeNodeId> = self.children(id).to_vec();
        for k in &old {
            if let Some(n) = self.get(*k) {
                if n.state == ChildState::Exited {
                    continue;
                }
                let key = if n.key == UNDEFINED_KEY {
                    n.pid.map_or(u64::MAX, pid_key)
                } else {
                    n.key
                };
                scratch.push((key, *k));
            }
        }
        scratch.sort_unstable();
        let mut matched = vec![false; scratch.len()];
        let mut next = Vec::with_capacity(c.rows.len() + 4);
        for row in &c.rows {
            let key = Self::child_key(tree, row.id);
            let pid = match row.process {
                ChildProcess::Pid(p) => Some(PidKey::of(p)),
                _ => None,
            };
            let state = match row.process {
                ChildProcess::Pid(_) => ChildState::Running,
                ChildProcess::Restarting => ChildState::Restarting,
                ChildProcess::Undefined => ChildState::NotRunning,
            };
            let lookup = if key == UNDEFINED_KEY {
                pid.map(pid_key)
            } else {
                Some(key)
            };
            let found = lookup.and_then(|k| {
                let i = scratch.partition_point(|(x, _)| *x < k);
                (i < scratch.len() && scratch[i].0 == k && !matched[i]).then_some(i)
            });
            let name = row.name.map(|a| self.syms.intern(c.atom(a)));
            let module = first_module(tree, row.modules).map(|m| self.syms.intern(m));
            let node_name = pid.and_then(|_| match row.process {
                ChildProcess::Pid(p) => Some(self.syms.intern(tree.atom(p.node))),
                _ => None,
            });
            match found {
                Some(i) => {
                    matched[i] = true;
                    let kid = scratch[i].1;
                    let mut restarted = false;
                    if let Some(n) = self.get_mut(kid) {
                        // Compared with the last PID seen, so a child seen `restarting` in
                        // between still counts as restarted when it runs again.
                        if let (Some(new), Some(old)) = (pid, n.last_pid)
                            && new != old
                        {
                            n.previous_pid = Some(old);
                            n.restarts += 1;
                            n.stamp = None;
                            restarted = true;
                        }
                        if pid != n.pid || state != n.state {
                            n.changed = now;
                        }
                        n.pid = pid;
                        n.last_pid = pid.or(n.last_pid);
                        n.state = state;
                        n.name = name;
                        n.module = module.or(n.module);
                        n.is_supervisor = row.is_supervisor;
                        n.node_name = node_name.or(n.node_name);
                    }
                    if restarted {
                        self.stats.restarted += 1;
                        // Its old children belonged to the old process.
                        self.mark_exited_below(kid);
                    }
                    next.push(kid);
                }
                None => {
                    self.label.clear();
                    write_term(tree, row.id, &mut self.label, 80);
                    let label = self.syms.intern(&self.label);
                    let mut n = self.node(NodeKind::Child(row.child_type), Some(id), label);
                    n.key = key;
                    n.pid = pid;
                    n.last_pid = pid;
                    n.state = state;
                    n.name = name;
                    n.module = module;
                    n.is_supervisor = row.is_supervisor;
                    n.node_name = node_name;
                    let kid = self.alloc(n);
                    self.stats.added += 1;
                    next.push(kid);
                }
            }
        }
        self.stats.rows += c.rows.len() as u32;
        // Old children the supervisor no longer lists: exited (shown until the next
        // expansion of this supervisor).
        let mut exited = Vec::new();
        for (i, (_, kid)) in scratch.iter().enumerate() {
            if !matched[i] {
                exited.push(*kid);
            }
        }
        for k in &old {
            if self.get(*k).is_some_and(|n| n.state == ChildState::Exited) {
                self.remove(*k);
            }
        }
        for kid in exited {
            if let Some(n) = self.get_mut(kid) {
                n.state = ChildState::Exited;
                n.changed = now;
            }
            self.stats.exited += 1;
            self.mark_exited_below(kid);
            next.push(kid);
        }
        self.scratch = scratch;
        self.set_kids(id, &next);
        if let Some(n) = self.get_mut(id) {
            n.expansion = Expansion::Listed;
            n.total = c.total;
            n.omitted = c.omitted;
            n.stamp = c.stamp;
        }
    }

    /// Writes the tree as indented text (tests, diagnostics); `pids` adds PIDs.
    pub fn dump(&self, out: &mut String, pids: bool) {
        for r in &self.roots {
            self.dump_node(*r, 0, out, pids);
        }
    }

    fn dump_node(&self, id: TreeNodeId, depth: usize, out: &mut String, pids: bool) {
        let Some(n) = self.get(id) else { return };
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(self.sym(n.label));
        if pids && let Some(p) = n.pid {
            out.push(' ');
            p.write(out);
        }
        match n.state {
            ChildState::Running => {}
            ChildState::Restarting => out.push_str(" restarting"),
            ChildState::NotRunning => out.push_str(" not running"),
            ChildState::Exited => out.push_str(" exited"),
        }
        if n.restarts > 0 {
            let _ = std::fmt::Write::write_fmt(out, format_args!(" restarted×{}", n.restarts));
        }
        if n.omitted > 0 {
            let _ = std::fmt::Write::write_fmt(out, format_args!(" (+{} more)", n.omitted));
        }
        out.push('\n');
        for k in self.children(id) {
            self.dump_node(*k, depth + 1, out, pids);
        }
    }
}

fn owned_key(p: &OwnedPid) -> PidKey {
    PidKey {
        id: p.id,
        serial: p.serial,
        creation: p.creation,
    }
}

fn pid_key(p: PidKey) -> u64 {
    // Dynamic children are matched by PID; keep them apart from static-ID hashes.
    (u64::from(p.id) << 32 | u64::from(p.serial)) ^ 0x8000_0000_0000_0000
}

fn first_module(tree: &TermTree, modules: NodeId) -> Option<&str> {
    tree.list(modules)
        .first()
        .and_then(|m| tree.as_atom(*m))
        .filter(|m| *m != "dynamic")
}

struct Hasher(u64);

impl Hasher {
    fn bytes(&mut self, b: &[u8]) {
        self.0 ^= fnv1a(b);
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(17);
    }
}

fn hash_term(t: &TermTree, n: NodeId, h: &mut Hasher, depth: u32) {
    if depth > 16 {
        return;
    }
    match t.get(n) {
        Term::Atom(a) => {
            h.bytes(b"a");
            h.bytes(t.atom(a).as_bytes());
        }
        Term::Int(i) => {
            h.bytes(b"i");
            h.bytes(&i.to_le_bytes());
        }
        Term::Binary { bytes, .. } | Term::MaskedUrl { bytes } => {
            h.bytes(b"b");
            h.bytes(bytes);
        }
        Term::Tuple { elems, .. } | Term::List { elems, .. } => {
            h.bytes(b"t");
            for e in elems {
                hash_term(t, *e, h, depth + 1);
            }
        }
        Term::Map { pairs, .. } => {
            h.bytes(b"m");
            for e in pairs {
                hash_term(t, *e, h, depth + 1);
            }
        }
        Term::Pid(p) => {
            h.bytes(b"p");
            h.bytes(&p.id.to_le_bytes());
            h.bytes(&p.serial.to_le_bytes());
        }
        other => {
            let mut s = String::with_capacity(32);
            let _ = std::fmt::Write::write_fmt(&mut s, format_args!("{other:?}"));
            h.bytes(s.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::helper::protocol::Application;
    use crate::helper::term::EtfWriter;

    /// A CHILDREN answer: (id atom or None for dynamic, pid id or 0 for restarting).
    fn children(rows: &[(Option<&str>, u32, bool)], stamp: u64) -> ChildrenUpdate {
        let mut w = EtfWriter::new();
        w.map(5).atom("children").list(rows.len() as u32);
        for (id, pid, sup) in rows {
            w.tuple(6);
            match id {
                Some(a) => w.atom(a),
                None => w.atom("undefined"),
            };
            if *pid == 0 {
                w.atom("restarting");
            } else {
                w.pid("nonode@nohost", *pid, 0, 1);
            }
            w.atom(if *sup { "supervisor" } else { "worker" });
            w.list(1).atom("Elixir.OtpLab.Worker").nil();
            w.atom("undefined")
                .atom(if *sup { "true" } else { "false" });
        }
        if !rows.is_empty() {
            w.nil();
        }
        w.atom("total").int(rows.len() as i64);
        w.atom("omitted").int(0);
        w.atom("stamp").int(stamp as i64);
        w.atom("pid").pid("nonode@nohost", 1, 0, 1);
        ChildrenUpdate::Changed(Children::decode(&w.finish()).unwrap())
    }

    fn apps() -> Applications {
        Applications {
            apps: vec![Application {
                name: "otp_lab".into(),
                description: String::new(),
                vsn: "0.1.0".into(),
                top_supervisor: Some(OwnedPid {
                    node: "nonode@nohost".into(),
                    id: 1,
                    serial: 0,
                    creation: 1,
                }),
                top_name: Some("Elixir.OtpLab.Supervisor".into()),
            }],
            omitted: 0,
        }
    }

    fn refresh(t: &mut SupervisionTree, answer: ChildrenUpdate) {
        t.begin_refresh();
        t.apply_applications(&apps());
        let plan = t.plan();
        assert_eq!(plan.len(), 1, "{plan:?}");
        t.apply_children(plan[0].node, Ok(answer));
    }

    #[test]
    fn restart_exit_and_new_children_are_detected() {
        let mut t = SupervisionTree::new();
        t.begin_refresh();
        t.apply_applications(&apps());
        let top = t.top_supervisor("otp_lab").unwrap();
        assert_eq!(t.sym(t.get(top).unwrap().label), "Elixir.OtpLab.Supervisor");
        t.expand(top);
        let plan = t.plan();
        assert_eq!(plan[0].stamp, None);
        t.apply_children(
            plan[0].node,
            Ok(children(
                &[
                    (Some("Elixir.OtpLab.Config"), 10, false),
                    (None, 20, false),
                    (None, 21, false),
                ],
                100,
            )),
        );
        let mut s = String::new();
        t.dump(&mut s, true);
        assert_eq!(
            s,
            "otp_lab\n  Elixir.OtpLab.Supervisor <0.1.0>\n    OtpLab.Config <0.10.0>\n    \
             :undefined <0.20.0>\n    :undefined <0.21.0>\n"
        );
        // Unchanged: stamp sent, children kept.
        t.begin_refresh();
        t.apply_applications(&apps());
        let plan = t.plan();
        assert_eq!(plan[0].stamp, Some(100));
        t.apply_children(plan[0].node, Ok(ChildrenUpdate::Unchanged { stamp: 100 }));
        assert_eq!(t.stats().unchanged, 1);
        assert_eq!(t.children(top).len(), 3);
        // Config restarted (new PID), dynamic 20 exited, 22 new, 21 unchanged.
        let config = t.children(top)[0];
        refresh(
            &mut t,
            children(
                &[
                    (Some("Elixir.OtpLab.Config"), 11, false),
                    (None, 21, false),
                    (None, 22, false),
                ],
                200,
            ),
        );
        let st = t.stats();
        assert_eq!((st.restarted, st.exited, st.added), (1, 1, 1));
        let c = t.get(config).unwrap();
        assert_eq!(
            (c.restarts, c.previous_pid.unwrap().id, c.pid.unwrap().id),
            (1, 10, 11)
        );
        let mut s = String::new();
        t.dump(&mut s, true);
        assert!(s.contains("OtpLab.Config <0.11.0> restarted×1"), "{s}");
        assert!(s.contains(":undefined <0.20.0> exited"), "{s}");
        // The exited child is shown for one refresh, then removed.
        refresh(&mut t, ChildrenUpdate::Unchanged { stamp: 200 });
        assert_eq!(t.children(top).len(), 3);
        assert!(
            t.children(top)
                .iter()
                .all(|k| t.get(*k).unwrap().state == ChildState::Running)
        );
        // Restarting static child, then running again under a new PID: one more restart.
        refresh(
            &mut t,
            children(&[(Some("Elixir.OtpLab.Config"), 0, false)], 300),
        );
        assert_eq!(t.get(config).unwrap().state, ChildState::Restarting);
        refresh(
            &mut t,
            children(&[(Some("Elixir.OtpLab.Config"), 12, false)], 400),
        );
        let c = t.get(config).unwrap();
        assert_eq!(
            (c.state, c.restarts, c.previous_pid.unwrap().id),
            (ChildState::Running, 2, 11)
        );
    }

    #[test]
    fn refused_and_failed_expansions_are_visible() {
        let mut t = SupervisionTree::new();
        t.begin_refresh();
        t.apply_applications(&apps());
        let top = t.top_supervisor("otp_lab").unwrap();
        t.expand(top);
        let p = t.plan();
        t.apply_children(
            p[0].node,
            Err(RuntimeError::TooLarge {
                message: String::new(),
                actual: 20_000,
                limit: 10_000,
            }),
        );
        assert_eq!(
            t.get(top).unwrap().expansion,
            Expansion::Refused {
                count: 20_000,
                limit: 10_000
            }
        );
        assert!(t.plan().is_empty(), "fetched once per refresh");
    }
}
