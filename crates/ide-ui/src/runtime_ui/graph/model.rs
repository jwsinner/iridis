//! The supervision graph's model (E-06; ADRs 0720, 0722): a second view of the same
//! [`SupervisionTree`] the tree list draws, flattened into arrays the layout, the painter
//! and the hit test read. Built off nothing but the tree (no helper request of its own).
//!
//! - **Stable keys.** Every node has a key that survives refreshes and restarts: the
//!   application's name, then each child's ID as the tree renders it (`OtpLab.Config`),
//!   hashed down the path. Pinned positions and collapsed and paged state are keyed by it,
//!   never by PID. Children with ID `undefined` (DynamicSupervisor) have no stable ID: their
//!   key includes the PID and they cannot be pinned (spec W1: a restarted dynamic child is
//!   a new process).
//! - **Groups.** A supervisor listing more than [`GROUP_MIN`] children is drawn as one group
//!   node with a count and an activity strip; its children show on demand in pages of
//!   [`PAGE`], with a "more" node after the shown ones (and the tree's own limit, E-02's
//!   500 per expansion, as the last "not listed" count).
//! - **Structure hash.** [`GraphModel::structure`] covers what the layout reads (keys and
//!   parents in order), so a refresh that only changes PIDs, states or metrics reuses the
//!   previous layout (ADR 0723).

use std::collections::{HashMap, HashSet};

use gpui_kit::SharedString;
use ide_runtime::helper::model::{
    ChildState, Expansion, NodeKind, PidKey, ProcessTable, SupervisionTree, TreeNodeId,
};

use super::layout::{Forest, NONE};
use crate::runtime_ui::rows;

/// A supervisor with more children than this is a group node.
pub const GROUP_MIN: usize = 32;
/// Children shown per page of a group.
pub const PAGE: u32 = 50;
/// Cells of a group node's activity strip.
pub const STRIP: usize = 32;

/// What a node is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The virtual root (node 0; never drawn).
    Root,
    /// A running application.
    App,
    /// A supervisor (an application's top supervisor or a child).
    Supervisor,
    /// A worker.
    Worker,
    /// "N more": the next page of a group, or children beyond the tree's limit.
    More,
    /// A placeholder under a supervisor: loading, refused by the scale guard, or failed.
    Notice,
}

/// One node.
#[derive(Clone, Debug)]
pub struct GNode {
    /// Stable key (see the module docs).
    pub key: u64,
    /// The key survives restarts (a static child ID): the node can be pinned.
    pub pinnable: bool,
    /// The tree's node (`None` for the root, "more" and notice nodes).
    pub tree: Option<TreeNodeId>,
    pub kind: Kind,
    pub state: ChildState,
    pub pid: Option<PidKey>,
    pub restarts: u32,
    pub previous_pid: Option<PidKey>,
    /// Index into [`GraphModel::apps`].
    pub app: u16,
    /// Level below the virtual root (applications are 1).
    pub depth: u16,
    /// The first line: registered name, else child ID, else the application.
    pub label: SharedString,
    /// The second line: PID and kind, or a group's count.
    pub detail: SharedString,
    /// The child spec's module (`Elixir.OtpLab.Worker`), for source links.
    pub module: Option<SharedString>,
    /// Children in the tree (listed, including exited), for supervisors.
    pub listed: u32,
    /// Children shown in the graph.
    pub shown: u32,
    /// Children the tree did not list (E-02's limit) or the supervisor's total.
    pub omitted: u64,
    pub total: u64,
    /// Drawn as a group node (count and strip).
    pub group: bool,
    /// The user collapsed it (or a group with no page open).
    pub collapsed: bool,
    /// A supervisor whose children the tree has not fetched (expanding asks the tree).
    pub unfetched: bool,
    /// The supervisor of a "more" or notice node, or of a child.
    pub parent: u32,
    /// Activity strip of a group: per cell, the worst state among its children
    /// (0 running, 1 restarted, 2 restarting or not running, 3 exited) — or `STRIP_NONE`.
    pub strip: u32,
    /// Lowercased text the search matches against.
    pub hay: Box<str>,
}

/// An unused strip index.
pub const STRIP_NONE: u32 = u32::MAX;

/// The user's view of the structure: collapsed nodes, open pages of groups, the focused
/// subtree. Keyed by stable keys, so it survives refreshes.
#[derive(Clone, Debug, Default)]
pub struct ViewState {
    pub collapsed: HashSet<u64>,
    /// Pages open per group (absent: none).
    pub pages: HashMap<u64, u32>,
    /// Draw only this subtree.
    pub focus: Option<u64>,
}

/// See the module docs.
#[derive(Clone, Debug, Default)]
pub struct GraphModel {
    /// Node 0 is the virtual root.
    pub nodes: Vec<GNode>,
    /// The layout's input: the same indices as `nodes`.
    pub forest: Forest,
    /// Application names, by [`GNode::app`].
    pub apps: Vec<SharedString>,
    /// Activity strips of group nodes, [`STRIP`] cells each.
    pub strips: Vec<[u8; STRIP]>,
    /// Hash of the keys and parents in order (the layout's input).
    pub structure: u64,
    /// The tree's refresh number this was built from.
    pub refresh: u32,
    /// The focused subtree was found (else the whole tree is drawn).
    pub focused: bool,
    by_tree: HashMap<TreeNodeId, u32>,
    by_key: HashMap<u64, u32>,
    by_pid: HashMap<PidKey, u32>,
}

/// FNV-1a over `parts`, each followed by a separator.
pub fn key_of(parent: u64, parts: &[&[u8]]) -> u64 {
    let mut h = parent ^ 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for &b in *p {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl GraphModel {
    /// The node of tree node `id`.
    pub fn of_tree(&self, id: TreeNodeId) -> Option<u32> {
        self.by_tree.get(&id).copied()
    }

    /// The node with key `key`.
    pub fn of_key(&self, key: u64) -> Option<u32> {
        self.by_key.get(&key).copied()
    }

    /// The node running `pid`.
    pub fn of_pid(&self, pid: PidKey) -> Option<u32> {
        self.by_pid.get(&pid).copied()
    }

    /// Nodes, the root included.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Only the root.
    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1 && self.forest.is_empty()
    }

    /// Children of `v` as drawn.
    pub fn children(&self, v: u32) -> &[u32] {
        self.forest.children(v)
    }

    /// Parent of `v` (`NONE` for the root).
    pub fn parent(&self, v: u32) -> u32 {
        self.forest.parent[v as usize]
    }

    /// `v` and its ancestors' labels, root first (`otp_lab › OtpLab.Supervisor › …`).
    pub fn path_text(&self, mut v: u32) -> String {
        let mut parts = Vec::new();
        while v != 0 && v != NONE {
            parts.push(self.nodes[v as usize].label.clone());
            v = self.parent(v);
        }
        let mut s = String::new();
        for (i, p) in parts.iter().rev().enumerate() {
            if i > 0 {
                s.push_str(" › ");
            }
            s.push_str(p);
        }
        s
    }

    /// Whether `a` is `b` or one of its descendants.
    #[cfg(test)]
    pub fn is_within(&self, mut a: u32, b: u32) -> bool {
        while a != NONE {
            if a == b {
                return true;
            }
            a = self.parent(a);
        }
        false
    }

    fn push(&mut self, n: GNode, parent: u32) -> u32 {
        let i = self.nodes.len() as u32;
        self.by_key.insert(n.key, i);
        if let Some(t) = n.tree {
            self.by_tree.insert(t, i);
        }
        if let Some(p) = n.pid
            && n.state != ChildState::Exited
        {
            self.by_pid.insert(p, i);
        }
        self.nodes.push(n);
        self.forest.parent.push(parent);
        self.forest.span.push((0, 0));
        i
    }
}

fn blank(key: u64, kind: Kind, parent: u32, depth: u16) -> GNode {
    GNode {
        key,
        pinnable: true,
        tree: None,
        kind,
        state: ChildState::Running,
        pid: None,
        restarts: 0,
        previous_pid: None,
        app: 0,
        depth,
        label: SharedString::default(),
        detail: SharedString::default(),
        module: None,
        listed: 0,
        shown: 0,
        omitted: 0,
        total: 0,
        group: false,
        collapsed: false,
        unfetched: false,
        parent,
        strip: STRIP_NONE,
        hay: Box::from(""),
    }
}

/// Builds `out` from `tree` as `view` says (reuses `out`'s buffers where it can).
pub fn build(tree: &SupervisionTree, view: &ViewState, out: &mut GraphModel) {
    out.nodes.clear();
    out.forest.reset();
    out.apps.clear();
    out.strips.clear();
    out.by_tree.clear();
    out.by_key.clear();
    out.by_pid.clear();
    out.refresh = tree.refreshes();
    out.focused = false;
    out.nodes.push(blank(0, Kind::Root, NONE, 0));
    out.by_key.clear();

    // Breadth-first: each node's children get consecutive indices, so a span of the
    // children vector is also a range of nodes.
    let mut queue: std::collections::VecDeque<(u32, Item, u64)> = std::collections::VecDeque::new();
    let mut text = String::new();
    // The focused subtree replaces the applications as the root's children.
    let focus = view.focus.and_then(|k| find_key(tree, k));
    let roots: Vec<Item> = match focus {
        Some(id) => {
            out.focused = true;
            vec![Item::Tree(id.0, id.1)]
        }
        None => tree
            .roots()
            .iter()
            .map(|r| {
                let key = tree
                    .get(*r)
                    .map_or(0, |n| key_of(0, &[b"app", tree.sym(n.label).as_bytes()]));
                Item::Tree(*r, key)
            })
            .collect(),
    };
    let start = out.forest.kids.len() as u32;
    for item in roots {
        if let Some(i) = add(tree, view, out, item, 0, 1, &mut text) {
            out.forest.kids.push(i);
            queue.push_back((i, item, 0));
        }
    }
    out.forest.span[0] = (start, out.forest.kids.len() as u32 - start);

    while let Some((v, item, _)) = queue.pop_front() {
        let Item::Tree(id, key) = item else {
            continue;
        };
        let Some(n) = tree.get(id) else { continue };
        let vi = v as usize;
        if out.nodes[vi].collapsed {
            continue;
        }
        let depth = out.nodes[vi].depth + 1;
        let start = out.forest.kids.len() as u32;
        let mut kids: Vec<Item> = Vec::new();
        match n.kind {
            NodeKind::Application => {
                for c in tree.children(id) {
                    kids.push(Item::Tree(*c, key_of(key, &[b"top"])));
                }
            }
            _ if n.is_supervisor && n.expanded => match &n.expansion {
                Expansion::Pending => kids.push(Item::Notice(key)),
                Expansion::Refused { .. } | Expansion::Failed(_) => kids.push(Item::Notice(key)),
                Expansion::Listed => {
                    let all = tree.children(id);
                    let show = if out.nodes[vi].group {
                        let pages = view.pages.get(&key).copied().unwrap_or(0);
                        (pages.saturating_mul(PAGE) as usize).min(all.len())
                    } else {
                        all.len()
                    };
                    for c in &all[..show] {
                        kids.push(Item::Tree(*c, child_key(tree, *c, key)));
                    }
                    let remaining = all.len() - show;
                    if remaining > 0 || (n.omitted > 0 && show == all.len()) {
                        kids.push(Item::More(key, show as u32));
                    }
                }
            },
            _ => {}
        }
        for item in kids {
            if let Some(i) = add(tree, view, out, item, v, depth, &mut text) {
                out.forest.kids.push(i);
                queue.push_back((i, item, 0));
            }
        }
        let len = out.forest.kids.len() as u32 - start;
        out.forest.span[vi] = (start, len);
        out.nodes[vi].shown = len;
    }
    out.structure = structure_hash(out);
}

#[derive(Clone, Copy)]
enum Item {
    Tree(TreeNodeId, u64),
    /// The supervisor's key and how many of its children are shown.
    More(u64, u32),
    Notice(u64),
}

/// The tree node with graph key `key`, and the key (a walk of the tree; once per build).
fn find_key(tree: &SupervisionTree, key: u64) -> Option<(TreeNodeId, u64)> {
    let mut stack: Vec<(TreeNodeId, u64)> = Vec::new();
    for r in tree.roots() {
        if let Some(n) = tree.get(*r) {
            stack.push((*r, key_of(0, &[b"app", tree.sym(n.label).as_bytes()])));
        }
    }
    while let Some((id, k)) = stack.pop() {
        if k == key {
            return Some((id, k));
        }
        let Some(n) = tree.get(id) else { continue };
        for c in tree.children(id) {
            let ck = if n.kind == NodeKind::Application {
                key_of(k, &[b"top"])
            } else {
                child_key(tree, *c, k)
            };
            stack.push((*c, ck));
        }
    }
    None
}

/// A child's key: its ID under its parent's key, or its PID for an `undefined` ID.
fn child_key(tree: &SupervisionTree, id: TreeNodeId, parent: u64) -> u64 {
    let Some(n) = tree.get(id) else {
        return parent;
    };
    let label = tree.sym(n.label);
    if label == ":undefined" {
        let mut b = [0u8; 12];
        if let Some(p) = n.pid {
            b[..4].copy_from_slice(&p.id.to_le_bytes());
            b[4..8].copy_from_slice(&p.serial.to_le_bytes());
            b[8..].copy_from_slice(&p.creation.to_le_bytes());
        }
        key_of(parent, &[b"pid", &b])
    } else {
        key_of(parent, &[label.as_bytes()])
    }
}

fn app_index(out: &mut GraphModel, name: &str) -> u16 {
    match out.apps.iter().position(|a| a.as_ref() == name) {
        Some(i) => i as u16,
        None => {
            out.apps.push(SharedString::from(name.to_owned()));
            (out.apps.len() - 1) as u16
        }
    }
}

/// Adds the node for `item` under `parent` at `depth`.
fn add(
    tree: &SupervisionTree,
    view: &ViewState,
    out: &mut GraphModel,
    item: Item,
    parent: u32,
    depth: u16,
    text: &mut String,
) -> Option<u32> {
    let app = if parent == 0 {
        0
    } else {
        out.nodes[parent as usize].app
    };
    match item {
        Item::Tree(id, key) => {
            let n = tree.get(id)?;
            let mut g = blank(key, Kind::Worker, parent, depth);
            g.tree = Some(id);
            g.state = n.state;
            g.pid = n.pid;
            g.restarts = n.restarts;
            g.previous_pid = n.previous_pid;
            g.module = n.module.map(|m| SharedString::from(tree.sym(m).to_owned()));
            text.clear();
            match n.kind {
                NodeKind::Application => {
                    g.kind = Kind::App;
                    text.push_str(tree.sym(n.label));
                    g.app = app_index(out, tree.sym(n.label));
                }
                _ => {
                    g.kind = if n.is_supervisor {
                        Kind::Supervisor
                    } else {
                        Kind::Worker
                    };
                    g.app = if parent == 0 {
                        // A focused subtree: the application is its root's.
                        let mut p = n.parent;
                        let mut name = None;
                        while let Some(pid) = p {
                            let pn = tree.get(pid)?;
                            if pn.kind == NodeKind::Application {
                                name = Some(tree.sym(pn.label));
                                break;
                            }
                            p = pn.parent;
                        }
                        app_index(out, name.unwrap_or(""))
                    } else {
                        app
                    };
                    let anonymous = tree.sym(n.label) == ":undefined";
                    match (n.name, n.module) {
                        (Some(name), _) => rows::module_text(tree.sym(name), text),
                        // A DynamicSupervisor's child has no ID: its module says more.
                        (None, Some(m)) if anonymous => rows::module_text(tree.sym(m), text),
                        _ => text.push_str(tree.sym(n.label)),
                    }
                    g.pinnable = !anonymous;
                }
            }
            g.label = SharedString::from(text.clone());
            // Search text: label, registered name, module, PID, application.
            let mut hay = text.to_lowercase();
            if let Some(m) = n.module {
                hay.push('\u{1}');
                rows::module_text(tree.sym(m), &mut hay);
            }
            if let Some(p) = n.pid {
                hay.push('\u{1}');
                p.write(&mut hay);
            }
            hay.push('\u{1}');
            hay.push_str(&out.apps.get(g.app as usize).cloned().unwrap_or_default());
            g.hay = hay.to_lowercase().into_boxed_str();
            if g.kind == Kind::Supervisor {
                let listed = tree.children(id).len();
                g.listed = listed as u32;
                g.total = n.total;
                g.omitted = n.omitted;
                g.unfetched = !n.expanded;
                g.group = n.expanded && listed > GROUP_MIN;
                g.collapsed = view.collapsed.contains(&key)
                    || (g.group && view.pages.get(&key).copied().unwrap_or(0) == 0);
                if g.group {
                    g.strip = out.strips.len() as u32;
                    out.strips.push(strip(tree, id));
                }
            } else if g.kind == Kind::App {
                g.collapsed = view.collapsed.contains(&key);
            }
            // Second line.
            text.clear();
            match g.kind {
                Kind::App => text.push_str(if tree.children(id).is_empty() {
                    "library application"
                } else {
                    "application"
                }),
                Kind::Supervisor if g.group => {
                    text.push_str(&rows::grouped(g.total.max(u64::from(g.listed))));
                    text.push_str(" children");
                }
                _ => {
                    if let Some(p) = g.pid {
                        p.write(text);
                    } else {
                        text.push_str(rows::state_text(g.state));
                    }
                    if g.kind == Kind::Supervisor {
                        text.push_str(" · supervisor");
                    }
                }
            }
            g.detail = SharedString::from(text.clone());
            Some(out.push(g, parent))
        }
        Item::More(sup_key, shown_children) => {
            let sup = &out.nodes[parent as usize];
            let listed = sup.listed;
            let omitted = sup.omitted;
            let remaining = listed.saturating_sub(shown_children);
            let mut g = blank(key_of(sup_key, &[b"more"]), Kind::More, parent, depth);
            g.app = app;
            text.clear();
            if remaining > 0 {
                text.push_str("Show ");
                text.push_str(&rows::grouped(u64::from(remaining.min(PAGE))));
                text.push_str(" more");
                g.label = SharedString::from(text.clone());
                text.clear();
                text.push_str(&rows::grouped(u64::from(remaining)));
                text.push_str(" listed");
                if omitted > 0 {
                    text.push_str(" · ");
                    text.push_str(&rows::grouped(omitted));
                    text.push_str(" not listed");
                }
            } else {
                text.push_str(&rows::grouped(omitted));
                text.push_str(" more");
                g.label = SharedString::from(text.clone());
                text.clear();
                text.push_str("not listed (500 per supervisor)");
            }
            g.detail = SharedString::from(text.clone());
            g.total = u64::from(remaining);
            g.omitted = omitted;
            g.hay = Box::from("");
            Some(out.push(g, parent))
        }
        Item::Notice(sup_key) => {
            let id = out.nodes[parent as usize].tree?;
            let n = tree.get(id)?;
            let mut g = blank(key_of(sup_key, &[b"notice"]), Kind::Notice, parent, depth);
            g.app = app;
            let (label, detail): (SharedString, SharedString) = match &n.expansion {
                Expansion::Pending => ("Loading children…".into(), SharedString::default()),
                Expansion::Refused { count, limit } => (
                    format!("{} children", rows::grouped(*count)).into(),
                    format!("more than {}: confirm to list", rows::grouped(*limit)).into(),
                ),
                Expansion::Failed(m) => ("Could not list children".into(), m.clone().into()),
                Expansion::Listed => return None,
            };
            g.label = label;
            g.detail = detail;
            g.state = match n.expansion {
                Expansion::Failed(_) => ChildState::Exited,
                Expansion::Refused { .. } => ChildState::Restarting,
                _ => ChildState::Running,
            };
            Some(out.push(g, parent))
        }
    }
}

/// A group's activity strip: its listed children in [`STRIP`] buckets, each the worst
/// state in it.
fn strip(tree: &SupervisionTree, id: TreeNodeId) -> [u8; STRIP] {
    let kids = tree.children(id);
    let mut s = [0u8; STRIP];
    if kids.is_empty() {
        return s;
    }
    let refresh = tree.refreshes();
    for (i, c) in kids.iter().enumerate() {
        let Some(n) = tree.get(*c) else { continue };
        let v = match n.state {
            ChildState::Exited => 3,
            ChildState::Restarting | ChildState::NotRunning => 2,
            ChildState::Running if n.restarts > 0 && n.changed == refresh => 1,
            ChildState::Running => 0,
        };
        let b = i * STRIP / kids.len();
        s[b] = s[b].max(v);
    }
    s
}

fn structure_hash(m: &GraphModel) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        h ^= v;
        h = h.wrapping_mul(0x0000_0100_0000_01b3).rotate_left(5);
    };
    for (i, n) in m.nodes.iter().enumerate() {
        mix(n.key);
        mix(u64::from(m.forest.parent[i]));
    }
    h
}

/// Which value nodes are coloured by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Metric {
    #[default]
    None,
    Memory,
    /// Reductions per second between the last two process-table refreshes.
    Reductions,
    /// Message queue length.
    Mailbox,
}

impl Metric {
    pub fn label(self) -> &'static str {
        match self {
            Metric::None => "No colouring",
            Metric::Memory => "Memory",
            Metric::Reductions => "Reductions per second",
            Metric::Mailbox => "Message queue",
        }
    }
}

/// Per-node metric values and their range, for colouring and the legend.
#[derive(Clone, Debug, Default)]
pub struct Metrics {
    /// One per node; negative: no sample (not in the process table).
    pub value: Vec<f64>,
    /// Bucket per node (0..[`BUCKETS`]), `u8::MAX` without a sample.
    pub bucket: Vec<u8>,
    pub lo: f64,
    pub hi: f64,
    /// Nodes with a process but no sample.
    pub missing: u32,
    pub sampled: u32,
}

/// Colour steps of a metric.
pub const BUCKETS: usize = 5;

/// Computes `m` for `metric` over `model` from `table` (and `prev` with its age for the
/// reduction rate).
pub fn metrics(
    model: &GraphModel,
    metric: Metric,
    table: &ProcessTable,
    prev: Option<(&ProcessTable, f64)>,
    m: &mut Metrics,
) {
    m.value.clear();
    m.bucket.clear();
    m.missing = 0;
    m.sampled = 0;
    let (mut lo, mut hi) = (f64::INFINITY, 0f64);
    for n in &model.nodes {
        let v = match (n.pid, metric) {
            (_, Metric::None) | (None, _) => -1.,
            (Some(p), _) => match table.get(p) {
                None => {
                    m.missing += 1;
                    -1.
                }
                Some(r) => match metric {
                    Metric::Memory => r.memory as f64,
                    Metric::Mailbox => r.message_queue_len as f64,
                    Metric::Reductions => match prev.and_then(|(t, s)| Some((t.get(p)?, s))) {
                        Some((old, secs)) if secs > 0. && r.reductions >= old.reductions => {
                            (r.reductions - old.reductions) as f64 / secs
                        }
                        // First sample (or a reused PID): no rate yet.
                        _ => {
                            m.missing += 1;
                            -1.
                        }
                    },
                    Metric::None => -1.,
                },
            },
        };
        if v >= 0. {
            m.sampled += 1;
            lo = lo.min(v);
            hi = hi.max(v);
        }
        m.value.push(v);
    }
    if m.sampled == 0 {
        lo = 0.;
    }
    m.lo = lo;
    m.hi = hi;
    // Log scale: memory and rates span orders of magnitude.
    let (l0, l1) = ((lo + 1.).ln(), (hi + 1.).ln());
    let span = (l1 - l0).max(1e-9);
    for &v in &m.value {
        m.bucket.push(if v < 0. {
            u8::MAX
        } else {
            let t = (((v + 1.).ln() - l0) / span).clamp(0., 1.);
            ((t * (BUCKETS as f64 - 1.)).round() as u8).min(BUCKETS as u8 - 1)
        });
    }
}

/// What the filters keep (everything else is dimmed, never hidden: the map stays put).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// Applications dimmed, by name.
    pub hidden_apps: Vec<SharedString>,
    pub kind: KindFilter,
    /// Only processes with a message queue above this (needs the process table).
    pub mailbox_above: Option<u64>,
    /// Only nodes restarted in the last [`RECENT`](super::RECENT).
    pub restarted_recently: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KindFilter {
    #[default]
    All,
    Supervisors,
    Workers,
}

impl Filter {
    /// No filter set.
    pub fn is_empty(&self) -> bool {
        self.hidden_apps.is_empty()
            && self.kind == KindFilter::All
            && self.mailbox_above.is_none()
            && !self.restarted_recently
    }

    /// Filters set.
    pub fn count(&self) -> usize {
        usize::from(!self.hidden_apps.is_empty())
            + usize::from(self.kind != KindFilter::All)
            + usize::from(self.mailbox_above.is_some())
            + usize::from(self.restarted_recently)
    }
}

/// Marks each node lit (shown at full strength) or dimmed by `query` and `filter`.
/// `restarted` says whether a node's key restarted recently. Returns the lit count (the
/// root is never counted). `query` is lowercase.
pub fn light(
    model: &GraphModel,
    query: &str,
    filter: &Filter,
    table: Option<&ProcessTable>,
    restarted: impl Fn(u64) -> bool,
    lit: &mut Vec<bool>,
) -> usize {
    lit.clear();
    let mut count = 0;
    let none = query.is_empty() && filter.is_empty();
    for (i, n) in model.nodes.iter().enumerate() {
        let on = i != 0
            && (none
                || ((query.is_empty() || n.hay.contains(query))
                    && keep(model, n, filter, table, &restarted)));
        count += usize::from(on);
        lit.push(on || (none && i != 0));
    }
    if none {
        count = model.nodes.len().saturating_sub(1);
    }
    count
}

fn keep(
    model: &GraphModel,
    n: &GNode,
    f: &Filter,
    table: Option<&ProcessTable>,
    restarted: &impl Fn(u64) -> bool,
) -> bool {
    if matches!(n.kind, Kind::More | Kind::Notice) {
        return f.is_empty();
    }
    if !f.hidden_apps.is_empty()
        && let Some(a) = model.apps.get(n.app as usize)
        && f.hidden_apps.contains(a)
    {
        return false;
    }
    match f.kind {
        KindFilter::All => {}
        KindFilter::Supervisors if n.kind != Kind::Supervisor => return false,
        KindFilter::Workers if n.kind != Kind::Worker => return false,
        _ => {}
    }
    if let Some(min) = f.mailbox_above {
        let q = n
            .pid
            .and_then(|p| table?.get(p))
            .map_or(0, |r| r.message_queue_len);
        if q <= min {
            return false;
        }
    }
    !f.restarted_recently || restarted(n.key)
}

#[cfg(test)]
pub(crate) mod tests {
    // The built-in `#[test]`, not the glob-imported `gpui_kit::test`.
    use core::prelude::v1::test;

    use super::*;
    use crate::runtime_ui::rows::tests::{apps, children};

    /// The lab's shape: the top supervisor with `Config`, a registry and a worker
    /// supervisor with `workers` dynamic children.
    pub(crate) fn lab(workers: u32) -> SupervisionTree {
        let mut t = SupervisionTree::new();
        t.begin_refresh();
        t.apply_applications(&apps());
        let top = t.top_supervisor("otp_lab").unwrap();
        t.expand(top);
        t.apply_children(
            top,
            Ok(children(
                &[
                    ("Elixir.OtpLab.Config", 101, false),
                    ("Elixir.OtpLab.WorkerSup", 102, true),
                    ("Elixir.OtpLab.Mailbox", 103, false),
                ],
                0,
            )),
        );
        let sup = t.children(top)[1];
        t.expand(sup);
        let rows: Vec<(&str, u32, bool)> = (0..workers)
            .map(|i| ("undefined", 1000 + i, false))
            .collect();
        t.apply_children(sup, Ok(children(&rows, 0)));
        t
    }

    #[test]
    fn the_graph_shows_the_tree_with_groups_paged() {
        let t = lab(120);
        let mut m = GraphModel::default();
        let mut v = ViewState::default();
        build(&t, &v, &mut m);
        // root, otp_lab, stdlib, the top supervisor, its 3 children (the worker
        // supervisor is a group with no page open).
        assert_eq!(
            m.len(),
            7,
            "{:?}",
            m.nodes.iter().map(|n| &n.label).collect::<Vec<_>>()
        );
        let ws = m
            .nodes
            .iter()
            .position(|n| n.label.as_ref() == "OtpLab.WorkerSup")
            .unwrap() as u32;
        let g = &m.nodes[ws as usize];
        assert!(g.group && g.collapsed && g.listed == 120);
        assert_eq!(g.detail.as_ref(), "120 children");
        assert!(m.children(ws).is_empty());
        // One page: 50 workers and "Show 50 more".
        v.pages.insert(g.key, 1);
        build(&t, &v, &mut m);
        let ws = m.of_key(m.nodes[ws as usize].key).unwrap();
        let kids = m.children(ws);
        assert_eq!(kids.len(), PAGE as usize + 1);
        let more = &m.nodes[*kids.last().unwrap() as usize];
        assert_eq!(
            (more.kind, more.label.as_ref()),
            (Kind::More, "Show 50 more")
        );
        assert_eq!(more.detail.as_ref(), "70 listed");
        // Dynamic children are not pinnable; static ones are.
        let w = &m.nodes[kids[0] as usize];
        assert!(!w.pinnable && w.kind == Kind::Worker && w.detail.as_ref() == "<0.1000.0>");
        let config = m
            .nodes
            .iter()
            .find(|n| n.label.as_ref() == "OtpLab.Config")
            .unwrap();
        assert!(config.pinnable);
        // Every child span is a range of later nodes, and parents agree.
        for v in 0..m.len() as u32 {
            for &c in m.children(v) {
                assert_eq!(m.parent(c), v);
                assert!(c > v);
            }
        }
    }

    #[test]
    fn keys_survive_a_restart_and_the_structure_hash_ignores_pids() {
        let mut t = lab(3);
        let mut m = GraphModel::default();
        build(&t, &ViewState::default(), &mut m);
        let config = m
            .nodes
            .iter()
            .position(|n| n.label.as_ref() == "OtpLab.Config")
            .unwrap();
        let (key, structure) = (m.nodes[config].key, m.structure);
        // Config restarts with a new PID.
        t.begin_refresh();
        t.apply_applications(&apps());
        let top = t.top_supervisor("otp_lab").unwrap();
        t.apply_children(
            top,
            Ok(children(
                &[
                    ("Elixir.OtpLab.Config", 201, false),
                    ("Elixir.OtpLab.WorkerSup", 102, true),
                    ("Elixir.OtpLab.Mailbox", 103, false),
                ],
                0,
            )),
        );
        let mut m2 = GraphModel::default();
        build(&t, &ViewState::default(), &mut m2);
        let c2 = m2.of_key(key).unwrap() as usize;
        let n = &m2.nodes[c2];
        assert_eq!(
            (n.restarts, n.previous_pid.unwrap().id, n.pid.unwrap().id),
            (1, 101, 201)
        );
        assert_eq!(m2.of_pid(n.pid.unwrap()), Some(c2 as u32));
        // The worker supervisor kept its children (not refreshed here), so only PIDs moved.
        assert_eq!(m2.structure, structure);
    }

    #[test]
    fn focus_draws_one_subtree() {
        let t = lab(3);
        let mut m = GraphModel::default();
        let mut v = ViewState::default();
        build(&t, &v, &mut m);
        let ws = m
            .nodes
            .iter()
            .find(|n| n.label.as_ref() == "OtpLab.WorkerSup")
            .unwrap();
        v.focus = Some(ws.key);
        build(&t, &v, &mut m);
        assert!(m.focused);
        assert_eq!(m.len(), 5, "root, the supervisor, 3 workers");
        assert_eq!(m.apps[m.nodes[1].app as usize].as_ref(), "otp_lab");
        assert_eq!(m.path_text(2), "OtpLab.WorkerSup › :undefined");
    }

    #[test]
    fn search_and_filters_dim_the_rest() {
        let t = lab(3);
        let mut m = GraphModel::default();
        build(&t, &ViewState::default(), &mut m);
        let mut lit = Vec::new();
        let n = light(&m, "", &Filter::default(), None, |_| false, &mut lit);
        assert_eq!(n, m.len() - 1);
        assert!(!lit[0] && lit[1..].iter().all(|l| *l));
        let n = light(&m, "config", &Filter::default(), None, |_| false, &mut lit);
        assert_eq!(n, 1);
        // By PID and by application.
        assert_eq!(
            light(
                &m,
                "<0.103.0>",
                &Filter::default(),
                None,
                |_| false,
                &mut lit
            ),
            1
        );
        let f = Filter {
            kind: KindFilter::Supervisors,
            ..Filter::default()
        };
        assert_eq!(light(&m, "", &f, None, |_| false, &mut lit), 2);
        let f = Filter {
            hidden_apps: vec!["otp_lab".into()],
            ..Filter::default()
        };
        assert_eq!(
            light(&m, "", &f, None, |_| false, &mut lit),
            1,
            "stdlib only"
        );
        let f = Filter {
            restarted_recently: true,
            ..Filter::default()
        };
        let key = m.nodes[3].key;
        assert_eq!(light(&m, "", &f, None, |k| k == key, &mut lit), 1);
    }
}
