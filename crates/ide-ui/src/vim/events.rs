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
//! The Vim test simulator uses the same queue.

use std::collections::VecDeque;

/// What the adapter expects of the next editor event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expected {
    /// An edit the engine asked for: its own.
    Own,
    /// A collapse's or the line-ending check's undo, redo or edit: passed over.
    Skip,
}

/// The events expected, oldest first, as runs of one kind (a collapse can pass over
/// thousands of undos).
#[derive(Clone, Debug, Default)]
pub struct Expect(VecDeque<(Expected, usize)>);

impl Expect {
    fn push(&mut self, kind: Expected, n: usize) {
        if n == 0 {
            return;
        }
        match self.0.back_mut() {
            Some((k, m)) if *k == kind => *m += n,
            _ => self.0.push_back((kind, n)),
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

    /// What the event that just came is; `None` for one the adapter did not make (the
    /// editor's typing, an IDE edit).
    pub fn next(&mut self) -> Option<Expected> {
        let (kind, n) = self.0.front_mut()?;
        let kind = *kind;
        *n -= 1;
        if *n == 0 {
            self.0.pop_front();
        }
        Some(kind)
    }

    /// Forgets what is still expected, returning how many events that was. The events of a
    /// run all come when its update ends, so anything left when new input starts is stale
    /// (an undo with nothing to undo made no event): left, it would swallow the next
    /// typing.
    pub fn clear(&mut self) -> usize {
        let n = self.0.iter().map(|(_, n)| n).sum();
        self.0.clear();
        n
    }
}

/// Where offset `pos` is after `start..old_end` became `start..new_end`, as marks move:
/// after the edit it shifts, inside it goes to its start.
pub fn follow(pos: usize, start: usize, old_end: usize, new_end: usize) -> usize {
    if pos >= old_end {
        (pos + new_end).saturating_sub(old_end).max(start)
    } else if pos > start {
        start
    } else {
        pos
    }
}

#[cfg(test)]
mod tests {
    use super::{Expect, Expected, follow};

    #[test]
    fn a_caret_follows_an_edit_as_a_mark_does() {
        assert_eq!(follow(10, 0, 2, 5), 13);
        assert_eq!(follow(10, 4, 12, 4), 4);
        assert_eq!(follow(3, 4, 6, 9), 3);
        assert_eq!(follow(6, 4, 6, 4), 4);
    }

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
}
