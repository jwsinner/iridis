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
//!
//! [`Steps`] counts the undo steps the editor records, so the collapse that makes a change one
//! undo step undoes the change's own steps and no more (hardening AO, ADR 1420).

use std::collections::VecDeque;
use std::ops::Range;

use ide_doc::Rope;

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

/// What a collapse makes one undo step: the change in progress, or a macro run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Change,
    Macro,
}

/// gpui-base's `MAX_CHANGES_PER_TRANSACTION`: a step of typing takes no more keystrokes.
const MAX_JOINED: usize = 1000;

/// The newest undo step, when it is the editor's typing still open for more (gpui-base joins
/// adjacent typing, and adjacent deletions, into one step: `UndoManager::push_batch`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Open {
    /// Typing whose text is `start..end` now, `n` keystrokes.
    Typing { start: usize, end: usize, n: usize },
    /// Deletions, the last of which began at `start`, `n` keystrokes.
    Delete { start: usize, n: usize },
}

/// The editor's undo history as the adapter makes it out from what it does and the edit
/// events it gets (hardening AO, ADR 1420). gpui-base has no public undo depth, so the
/// adapter counts: the engine's own edits, undos and redos, a collapse's, and the
/// line-ending check's when it makes them, and the other edits (the editor's typing, an IDE
/// edit) by their events, with gpui-base's rule for joining typing and deletions into one
/// step. A change's start and a macro run's are marks in that count, so a collapse knows how
/// many undos are the change's own.
///
/// Where the rule cannot tell (a click, the editor's Escape and a few other actions end a
/// step of typing without an edit), an edit is counted as joined, never as a step of its own:
/// the count is then low, never high, and [`Steps::span`] gives the edits so counted, which
/// may each have been a step. A collapse never undoes past the change's own steps.
#[derive(Clone, Debug, Default)]
pub struct Steps {
    /// Steps recorded less steps undone, from where the count began.
    depth: i64,
    /// Edits counted as joined to the step before them, in all.
    joined: u64,
    open: Option<Open>,
    change: Option<(i64, u64)>,
    group: Option<(i64, u64)>,
}

impl Steps {
    /// The engine's own edit (an atomic step, never joined), or one that changed nothing (no
    /// step, and the typing before it is closed: gpui-base's `break_transaction_coalescing`).
    pub fn own(&mut self, changed: bool) {
        if changed {
            self.depth += 1;
        }
        self.open = None;
    }

    /// An undo that took a step back.
    pub fn undo(&mut self) {
        self.depth -= 1;
        self.open = None;
    }

    /// A redo that put a step back.
    pub fn redo(&mut self) {
        self.depth += 1;
        self.open = None;
    }

    /// The step's count is unchanged but the typing before it is closed (the line-ending
    /// check undid the newest step and made it again).
    pub fn boundary(&mut self) {
        self.open = None;
    }

    /// Another editor's history (a tab switch): the count starts again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// A change or a macro run begins here.
    pub fn begin(&mut self, scope: Scope) {
        let at = Some((self.depth, self.joined));
        match scope {
            Scope::Change => self.change = at,
            Scope::Macro => self.group = at,
        }
    }

    /// The steps since `scope` began, and how many more of the edits since were counted as
    /// joined (each may have been a step). `None` when its start is unknown, or the count is
    /// below it (an undo took steps from before it).
    pub fn span(&self, scope: Scope) -> Option<(usize, usize)> {
        let (d, j) = match scope {
            Scope::Change => self.change,
            Scope::Macro => self.group,
        }?;
        let steps = usize::try_from(self.depth - d).ok()?;
        Some((steps, (self.joined - j) as usize))
    }

    /// The steps counted, and the edits counted as joined, in all (for the tests' check
    /// against the simulated editor's undo stack).
    #[cfg(test)]
    pub fn counts(&self) -> (i64, u64) {
        (self.depth, self.joined)
    }

    /// An event the adapter did not make, of several edits: one step at least (an input
    /// method's or an IDE command's batch), and perhaps one per edit.
    pub fn ide_batch(&mut self, edits: usize, changed: bool) {
        if changed {
            self.depth += 1;
            self.joined += edits.saturating_sub(1) as u64;
        }
        self.open = None;
    }

    /// An edit the adapter did not make, `start..old_end` of `before` into `start..new_end`
    /// of `after`: a step of its own, or joined to the open typing as gpui-base joins it
    /// (`is_adjacent`): typing at the end of typed text without a line break (or over the one
    /// character just before the caret, `rewrites_typed_char`), a deletion ending where the
    /// last began (Backspace) or beginning where it began (Delete).
    pub fn ide(
        &mut self,
        start: usize,
        old_end: usize,
        new_end: usize,
        before: &Rope,
        after: &Rope,
    ) {
        let (Some(removed), Some(put)) =
            (slice(before, start..old_end), slice(after, start..new_end))
        else {
            // Offsets off the text (cannot happen for the editor's own events): a step.
            self.depth += 1;
            self.open = None;
            return;
        };
        if removed == put {
            // Nothing changed: gpui-base records no step, and closes the typing before.
            self.open = None;
            return;
        }
        let breaks = |t: &str| t.contains(['\n', '\r']);
        let typed = !put.is_empty() && !breaks(&put);
        let one = removed.chars().count() == 1 && !breaks(&removed);
        let deletion = put.is_empty();
        let joins = match self.open {
            Some(Open::Typing {
                start: s,
                end: e,
                n,
            }) => {
                typed && (removed.is_empty() || one) && s <= start && old_end == e && n < MAX_JOINED
            }
            Some(Open::Delete { start: s, n }) => {
                deletion && (old_end == s || start == s) && n < MAX_JOINED
            }
            None => false,
        };
        if joins {
            self.joined += 1;
            self.open = match self.open {
                Some(Open::Typing { start: s, n, .. }) => Some(Open::Typing {
                    start: s,
                    end: new_end,
                    n: n + 1,
                }),
                Some(Open::Delete { n, .. }) => Some(Open::Delete { start, n: n + 1 }),
                None => None,
            };
            return;
        }
        self.depth += 1;
        self.open = if typed && removed.is_empty() {
            Some(Open::Typing {
                start,
                end: new_end,
                n: 1,
            })
        } else if deletion {
            Some(Open::Delete { start, n: 1 })
        } else {
            // A line break, or text over a selection: never joined to, nor joins what follows.
            None
        };
    }
}

fn slice(t: &Rope, r: Range<usize>) -> Option<String> {
    (r.start <= r.end
        && r.end <= t.len()
        && t.is_char_boundary(r.start)
        && t.is_char_boundary(r.end))
    .then(|| t.slice(r).to_string())
}

/// Whether replacing `range` of `text` with `new` changes it (gpui-base records no step for an
/// edit that does not).
pub fn changes(text: &Rope, range: Range<usize>, new: &str) -> bool {
    range.len() != new.len() || slice(text, range).is_none_or(|old| old != new)
}

/// What a collapse's walk asks of the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walk {
    /// Undo one step: `true` if the text changed (`false`: nothing left to undo).
    Undo,
    /// Whether the text is the text before the change.
    AtBefore,
}

/// A collapse's walk back (hardening AO, ADR 1420): the change took `steps` undo steps, or up
/// to `joined` more. The walk undoes the change's own steps, then on through those that may
/// have been steps of their own until the text is `before`; it never stops at a `before` met
/// earlier (a change that came back to its starting text on the way), nor goes past
/// `steps + joined` (or `cap`, the engine's count from above). Returns the undos made and
/// whether `before` was reached.
pub fn collapse_walk(
    steps: usize,
    joined: usize,
    cap: usize,
    mut editor: impl FnMut(Walk) -> bool,
) -> (usize, bool) {
    let limit = steps.saturating_add(joined).min(cap);
    let mut n = 0;
    loop {
        if n >= steps && editor(Walk::AtBefore) {
            return (n, true);
        }
        if n >= limit || !editor(Walk::Undo) {
            return (n, false);
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::{Expect, Expected, Scope, Steps, Walk, collapse_walk};
    use ide_doc::Rope;

    /// Types `edits` (each `start..old_end` replaced by text) into `text`, counted as the
    /// editor's own edits.
    /// An edit the editor reports: start, old end, the text put in.
    type Ed = (usize, usize, &'static str);

    fn type_into(steps: &mut Steps, text: &mut String, edits: &[Ed]) {
        for &(start, old_end, put) in edits {
            let before = Rope::from(text.as_str());
            text.replace_range(start..old_end, put);
            let after = Rope::from(text.as_str());
            steps.ide(start, old_end, start + put.len(), &before, &after);
        }
    }

    /// gpui-base's joining (`UndoManager::push_batch`, `is_adjacent`), case by case.
    #[test]
    fn the_editors_typing_and_deletions_join_as_gpui_base_joins_them() {
        // (name, start text, edits, steps, joined)
        let cases: &[(&str, &str, &[Ed], i64, u64)] = &[
            ("typing", "", &[(0, 0, "a"), (1, 1, "b"), (2, 2, "c")], 1, 2),
            ("typing elsewhere", "xy", &[(0, 0, "a"), (3, 3, "b")], 2, 0),
            (
                "a line break",
                "",
                &[(0, 0, "a"), (1, 1, "\n"), (2, 2, "b")],
                3,
                0,
            ),
            (
                "Backspaces",
                "abc",
                &[(2, 3, ""), (1, 2, ""), (0, 1, "")],
                1,
                2,
            ),
            (
                "Deletes",
                "abc",
                &[(0, 1, ""), (0, 1, ""), (0, 1, "")],
                1,
                2,
            ),
            (
                "typing, then Backspace",
                "",
                &[(0, 0, "a"), (0, 1, "")],
                2,
                0,
            ),
            (
                "Backspace, then typing",
                "a",
                &[(0, 1, ""), (0, 0, "b")],
                2,
                0,
            ),
            (
                "a character over the last typed",
                "",
                &[(0, 0, "e"), (0, 1, "é")],
                1,
                1,
            ),
            (
                "text over a selection",
                "abc",
                &[(0, 2, "x"), (1, 1, "y")],
                2,
                0,
            ),
            (
                "nothing changed",
                "ab",
                &[(0, 0, "x"), (0, 1, "x"), (1, 1, "y")],
                2,
                0,
            ),
        ];
        for (name, start, edits, steps, joined) in cases {
            let mut s = Steps::default();
            let mut t = start.to_string();
            type_into(&mut s, &mut t, edits);
            assert_eq!(s.counts(), (*steps, *joined), "{name}");
        }
        // The engine's own edit, an undo and the line-ending check close the typing.
        let mut s = Steps::default();
        let mut t = String::new();
        type_into(&mut s, &mut t, &[(0, 0, "a")]);
        s.own(true);
        type_into(&mut s, &mut t, &[(1, 1, "b")]);
        s.boundary();
        type_into(&mut s, &mut t, &[(2, 2, "c")]);
        assert_eq!(s.counts(), (4, 0));
        // A step of typing holds 1,000 keystrokes (`MAX_CHANGES_PER_TRANSACTION`).
        let mut s = Steps::default();
        let mut t = String::new();
        for i in 0..1001 {
            type_into(&mut s, &mut t, &[(i, i, "a")]);
        }
        assert_eq!(s.counts(), (2, 999));
    }

    #[test]
    fn a_span_counts_the_steps_since_its_start() {
        let mut s = Steps::default();
        let mut t = String::new();
        s.own(true);
        assert_eq!(s.span(Scope::Change), None);
        s.begin(Scope::Macro);
        s.begin(Scope::Change);
        type_into(&mut s, &mut t, &[(0, 0, "a"), (1, 1, "b"), (1, 2, "")]);
        assert_eq!(s.span(Scope::Change), Some((2, 1)));
        // The collapse: two undos and its edit.
        s.undo();
        s.undo();
        s.own(true);
        s.own(true);
        assert_eq!(s.span(Scope::Macro), Some((2, 1)));
        // An undo past its start: no span.
        for _ in 0..3 {
            s.undo();
        }
        assert_eq!(s.span(Scope::Macro), None);
        // Another tab.
        s.reset();
        assert_eq!(s.span(Scope::Change), None);
    }

    /// The walk undoes the change's own steps before it looks for the text before it, and
    /// goes on through the joined edits only as far as that text.
    #[test]
    fn the_collapse_walk_never_stops_at_an_earlier_return_nor_passes_the_start() {
        // The texts the undos reach, newest first; `B` is the text before the change.
        let walk = |texts: &[&str], steps: usize, joined: usize, cap: usize| {
            let mut at = 0;
            collapse_walk(steps, joined, cap, |w| match w {
                Walk::Undo if at < texts.len() => {
                    at += 1;
                    true
                }
                Walk::Undo => false,
                Walk::AtBefore => at > 0 && texts[at - 1] == "B",
            })
        };
        // `ia<BS>b<BS>`: back at `B` after two undos and after four.
        assert_eq!(walk(&["Bb", "B", "Ba", "B", "x"], 4, 0, 10), (4, true));
        // Counted one short (a step the editor kept that was counted as joined).
        assert_eq!(walk(&["y", "B", "x"], 1, 1, 10), (2, true));
        assert_eq!(walk(&["y", "z", "B"], 1, 1, 10), (2, false));
        // The engine's cap.
        assert_eq!(walk(&["y", "B"], 2, 0, 1), (1, false));
        // Nothing to undo: an empty history.
        assert_eq!(walk(&[], 2, 0, 10), (0, false));
        // A change of no steps that is back at `B` already.
        let mut undos = 0;
        let r = collapse_walk(0, 3, 10, |w| match w {
            Walk::Undo => {
                undos += 1;
                true
            }
            Walk::AtBefore => true,
        });
        assert_eq!((r, undos), ((0, true), 0));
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
