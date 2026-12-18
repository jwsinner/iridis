//! The node list (RT-04, spec §8.8.4): snapshots and up/down events reconciled into one
//! table per session.
//!
//! Rules: the owned VM is the only data source; peers are never contacted ("not sampled"
//! for every metric). A nodeup for a peer already connected and a nodedown for one already
//! disconnected are duplicates and change nothing; every transition to connected after the
//! first increments that peer's generation (a reconnect). A snapshot that lists a peer the
//! table has as disconnected (an event was missed) counts as a reconnect; a connected peer
//! the snapshot does not list becomes disconnected. Rows are kept sorted by name (binary
//! search; hot-crate rule: no string-keyed hash map).

use std::time::SystemTime;

use super::protocol::{NodeEvent, NodeSnapshot, PeerKind};

/// One peer of the owned VM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    /// Node name.
    pub name: String,
    /// Visible or hidden (as last reported).
    pub kind: PeerKind,
    /// Currently connected.
    pub connected: bool,
    /// When this session first saw it.
    pub first_seen: SystemTime,
    /// When its state last changed.
    pub last_change: SystemTime,
    /// Connections seen in this session: 1 for the first, +1 per reconnect.
    pub generation: u32,
    /// Last nodedown reason (connectivity lost; not a crash report).
    pub last_down_reason: Option<String>,
}

/// The owned VM's distribution state, as last reported.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnNode {
    /// `node()`.
    pub name: String,
    /// Distribution running; when false the UI shows "distribution disabled".
    pub alive: bool,
}

/// Reconciled node list for one session.
#[derive(Clone, Debug, Default)]
pub struct NodeTable {
    own: OwnNode,
    peers: Vec<Peer>,
    omitted: u64,
}

impl NodeTable {
    /// An empty table.
    pub fn new() -> NodeTable {
        NodeTable::default()
    }

    /// The owned VM.
    pub fn own(&self) -> &OwnNode {
        &self.own
    }

    /// `true` when the VM is unnamed: "distribution disabled".
    pub fn distribution_disabled(&self) -> bool {
        !self.own.alive
    }

    /// Peers sorted by name, including disconnected ones seen earlier in the session.
    pub fn peers(&self) -> &[Peer] {
        &self.peers
    }

    /// Peers the last snapshot left out (limit).
    pub fn omitted(&self) -> u64 {
        self.omitted
    }

    /// The peer called `name`.
    pub fn peer(&self, name: &str) -> Option<&Peer> {
        self.find(name).ok().map(|i| &self.peers[i])
    }

    fn find(&self, name: &str) -> Result<usize, usize> {
        self.peers.binary_search_by(|p| p.name.as_str().cmp(name))
    }

    fn connect(&mut self, name: &str, kind: PeerKind, now: SystemTime) {
        match self.find(name) {
            Ok(i) => {
                let p = &mut self.peers[i];
                if !p.connected {
                    p.connected = true;
                    p.generation += 1;
                    p.last_change = now;
                }
                if p.kind != kind {
                    p.kind = kind;
                    p.last_change = now;
                }
            }
            Err(i) => self.peers.insert(
                i,
                Peer {
                    name: name.to_owned(),
                    kind,
                    connected: true,
                    first_seen: now,
                    last_change: now,
                    generation: 1,
                    last_down_reason: None,
                },
            ),
        }
    }

    /// Applies a node up/down event.
    pub fn apply_event(&mut self, e: &NodeEvent, now: SystemTime) {
        if e.up {
            self.connect(&e.peer, e.kind, now);
        } else if let Ok(i) = self.find(&e.peer) {
            let p = &mut self.peers[i];
            if p.connected {
                p.connected = false;
                p.last_change = now;
                p.last_down_reason = e.reason.clone();
            }
        }
        // A nodedown for a peer never seen carries no information for the table.
    }

    /// Applies a snapshot.
    pub fn apply_snapshot(&mut self, s: &NodeSnapshot, now: SystemTime) {
        self.own = OwnNode {
            name: s.node.clone(),
            alive: s.alive,
        };
        self.omitted = s.omitted;
        for (name, kind) in &s.peers {
            self.connect(name, *kind, now);
        }
        if s.omitted == 0 {
            for p in &mut self.peers {
                if p.connected && !s.peers.iter().any(|(n, _)| *n == p.name) {
                    p.connected = false;
                    p.last_change = now;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn t(s: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(s)
    }

    fn ev(peer: &str, up: bool) -> NodeEvent {
        NodeEvent {
            peer: peer.into(),
            kind: PeerKind::Visible,
            up,
            reason: (!up).then(|| "connection_closed".into()),
        }
    }

    fn snap(alive: bool, peers: &[(&str, PeerKind)]) -> NodeSnapshot {
        NodeSnapshot {
            node: if alive { "a@h" } else { "nonode@nohost" }.into(),
            alive,
            peers: peers.iter().map(|(n, k)| ((*n).into(), *k)).collect(),
            omitted: 0,
        }
    }

    #[test]
    fn unnamed_vm_is_distribution_disabled() {
        let mut nt = NodeTable::new();
        nt.apply_snapshot(&snap(false, &[]), t(1));
        assert!(nt.distribution_disabled());
        assert!(nt.peers().is_empty());
    }

    #[test]
    fn events_and_snapshots_reconcile_with_generations() {
        let mut nt = NodeTable::new();
        nt.apply_snapshot(&snap(true, &[("b@h", PeerKind::Visible)]), t(1));
        // Duplicate nodeup (event raced with the snapshot): no change.
        nt.apply_event(&ev("b@h", true), t(2));
        let b = nt.peer("b@h").unwrap();
        assert_eq!((b.generation, b.connected, b.last_change), (1, true, t(1)));
        // Down, duplicate down, up again: one reconnect.
        nt.apply_event(&ev("b@h", false), t(3));
        nt.apply_event(&ev("b@h", false), t(4));
        let b = nt.peer("b@h").unwrap();
        assert_eq!((b.connected, b.last_change), (false, t(3)));
        assert_eq!(b.last_down_reason.as_deref(), Some("connection_closed"));
        nt.apply_event(&ev("b@h", true), t(5));
        assert_eq!(nt.peer("b@h").unwrap().generation, 2);
        // A hidden peer appears in a snapshot; b is missing from it (missed nodedown).
        nt.apply_snapshot(&snap(true, &[("c@h", PeerKind::Hidden)]), t(6));
        let names: Vec<_> = nt.peers().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["b@h", "c@h"]);
        assert!(!nt.peer("b@h").unwrap().connected);
        assert_eq!(nt.peer("c@h").unwrap().kind, PeerKind::Hidden);
        // b back in a snapshot without an event: reconnect, generation 3.
        nt.apply_snapshot(&snap(true, &[("b@h", PeerKind::Visible)]), t(7));
        let b = nt.peer("b@h").unwrap();
        assert_eq!((b.generation, b.first_seen), (3, t(1)));
    }
}
