//! Which of the editor's edit events the adapter expects, in the order they come (hardening
//! Z, ADR 1271).
//!
//! The adapter makes edits of three kinds while keys run: the engine's own (`Effect::Edit`),
//! a collapse's undos and its edit (`Effect::Collapse`), and the line-ending check's undo and
//! edit. GPUI hands their events over when the update ends, in the order they were made. The
//! engine follows its own edits as its own, and passes over the other two. Two counters lost
//! that order: in a run with own edits and then a collapse (`.` of `cw`), the events to pass
//! over were matched first, so marks followed the collapse's undos and the engine's edits
//! went unseen (mark `a` inside 漢). One queue, in the order the edits are made, keeps it.
//! The engine's own `u` and `<C-r>` are in it too, followed as edits it did not make (hardening
//! AB, ADR 1291), and what is still expected once a run's events have all come is dropped
//! then, not at the next key (ADR 1292). The Vim test simulator uses the same queue.

use std::collections::VecDeque;

/// What the adapter expects of the next editor event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expected {
    /// An edit the engine asked for: its own.
    Own,
    /// A collapse's or the line-ending check's undo, redo or edit: passed over.
    Skip,
    /// An undo or redo the engine asked for (`u`, `<C-r>`): followed as an edit the engine
    /// did not make, as when the user picks Edit → Undo (hardening AB, ADR 1291).
    History,
}

/// The events expected, oldest first, as runs of one kind (a collapse can pass over
/// thousands of undos), with how many were ever expected and how many have gone (came or
/// were forgotten): an expected event's number tells whether it was expected before a mark.
#[derive(Clone, Debug, Default)]
pub struct Expect {
    queue: VecDeque<(Expected, usize)>,
    pushed: u64,
    gone: u64,
}

impl Expect {
    fn push(&mut self, kind: Expected, n: usize) {
        if n == 0 {
            return;
        }
        self.pushed += n as u64;
        match self.queue.back_mut() {
            Some((k, m)) if *k == kind => *m += n,
            _ => self.queue.push_back((kind, n)),
        }
    }

    /// The engine made an edit: its event is the engine's own.
    pub fn own(&mut self) {
        self.push(Expected::Own, 1);
    }

    /// `n` events to pass over come next after those already expected.
    pub fn skip(&mut self, n: usize) {
        self.push(Expected::Skip, n);
    }

    /// The engine's undo or redo changed the text: its event comes next.
    pub fn history(&mut self) {
        self.push(Expected::History, 1);
    }

    /// What the event that just came is; `None` for one the adapter did not make (the
    /// editor's typing, an IDE edit).
    pub fn next(&mut self) -> Option<Expected> {
        let (kind, n) = self.queue.front_mut()?;
        let kind = *kind;
        *n -= 1;
        if *n == 0 {
            self.queue.pop_front();
        }
        self.gone += 1;
        Some(kind)
    }

    /// Where the queue stands: [`Expect::forget_before`] with it later drops what was
    /// expected until now and has not come.
    pub fn mark(&self) -> u64 {
        self.pushed
    }

    /// Forgets the events expected before `mark` that have not come, returning how many.
    /// The app's effects run in order, so once those a run queued have all run, an event
    /// still expected from before never comes (hardening AB, ADR 1292): left, it would take
    /// the place of an IDE edit landing next (a format on save, a reload), which marks and an
    /// insert session would then not follow.
    pub fn forget_before(&mut self, mark: u64) -> usize {
        let mut stale = mark.saturating_sub(self.gone);
        let mut n = 0;
        while stale > 0 {
            let Some((_, m)) = self.queue.front_mut() else {
                break;
            };
            let take = (*m as u64).min(stale);
            *m -= take as usize;
            stale -= take;
            n += take as usize;
            if *m == 0 {
                self.queue.pop_front();
            }
        }
        self.gone += n as u64;
        n
    }

    /// Forgets what is still expected, returning how many events that was. The events of a
    /// run all come when its update ends, so anything left when new input starts is stale
    /// (an undo with nothing to undo made no event): left, it would swallow the next
    /// typing.
    pub fn clear(&mut self) -> usize {
        self.forget_before(self.pushed)
    }
}

#[cfg(test)]
mod tests {
    use super::{Expect, Expected};

    #[test]
    fn events_are_matched_in_the_order_the_edits_were_made() {
        let mut e = Expect::default();
        e.own();
        e.own();
        e.skip(3);
        e.own();
        let got: Vec<_> = std::iter::from_fn(|| e.next()).collect();
        use Expected::{Own, Skip};
        assert_eq!(got, [Own, Own, Skip, Skip, Skip, Own]);
        e.skip(2);
        assert_eq!(e.clear(), 2);
        assert_eq!(e.next(), None);
    }

    #[test]
    fn only_what_was_expected_before_a_mark_is_forgotten() {
        use Expected::{History, Own, Skip};
        let mut e = Expect::default();
        e.own();
        e.skip(3);
        let m = e.mark();
        e.history();
        e.own();
        assert_eq!(e.next(), Some(Own));
        assert_eq!(e.next(), Some(Skip));
        // Two skips never came; what was expected after the mark stays.
        assert_eq!(e.forget_before(m), 2);
        assert_eq!(e.forget_before(m), 0);
        assert_eq!(e.next(), Some(History));
        let m = e.mark();
        e.skip(1);
        assert_eq!(e.forget_before(m), 1);
        assert_eq!(e.next(), Some(Skip));
        assert_eq!(e.next(), None);
    }
}
