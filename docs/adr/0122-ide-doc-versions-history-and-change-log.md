# 0122 — ide-doc versions, undo groups and change notifications: arenas and pull cursors

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for B-01, under spec §13.0 (lead agent reviews) · **Tickets:** B-01 (consumers: B-02, C-04, ide-index, ide-lsp)

## Context
B-01 asks for monotonic per-document versions (what LSP and the index see), edits as byte
ranges with replacement text, batched transactions, undo groups with typing coalescing,
explicit boundaries and redo, and "an event or subscription API that gives (doc id, old
version, new version, edits) without per-subscriber allocation on the keystroke path"
(§3.4: steady-state keystrokes allocate nothing). Consumers differ in pace: the index
reparses every keystroke (`edit_deferred`), the LSP client debounces `didChange`, search
may look only on demand.

## Research
- ide-index `ParsedFile::edit(start, old_end, &str)` / `edit_many` and ide-lsp
  `Session::change(path, i32 version, Vec<TextChange>)` with byte ranges both take
  *sequential* edits (each applies to the result of the previous); so does gpui-kit's
  `InputEditsEvent`. LSP versions are `i32`.
- Callbacks (`Vec<Box<dyn FnMut>>`) run consumer code inside the edit, on the UI thread,
  per subscriber; channels allocate per message (std `mpsc` list blocks) or copy the text
  per subscriber.
- A shared log in the document costs one record per edit, whatever the number of
  consumers; consumers holding only "the last version I saw" can be polled at any time.

## Alternatives

### D1. Change notifications

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Per-document change log (records + one text arena), consumers hold a 16-byte `Cursor` and pull `Changes` (edits since their version, or `Resync` if they fell behind the log)** | One record and one text copy per edit for all consumers; zero allocations once grown; debounced consumers get all edits since their last poll in one go | Borrowed `Edit { start, old_end, text: &str }` items map 1:1 to `ParsedFile::edit` and `TextChange`; no lifetimes to manage beyond the poll | — | Log is bounded (4 MiB / 64k records by default); a consumer behind it re-reads the text |
| B. Callbacks registered on the store | One dyn call per subscriber per edit | Consumer code runs inside the edit (re-entrancy) | — | Slow consumer slows typing |
| C. Channel per subscriber with owned edits | Allocation + copy per subscriber per keystroke | Familiar | — | Violates §3.4 |

### D2. Undo history layout

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Groups over a flat edit list and one text arena with virtual offsets; cursor index separates undo from redo; oldest groups dropped by `drain` when over a limit (32 MiB / 10k groups)** | Typing extends the last edit's text in place; undo/redo replay without copying; zero allocations once grown; bounded memory | One structure; transaction rollback reuses it | — | — |
| B. `Vec<Vec<Edit>>` with owned `String`s | Allocation per edit | Simple | — | Violates §3.4 |
| C. Snapshot ropes per group (persistent) | O(1) per group, but every snapshot forces path copies (allocations) on the next keystroke | Simplest undo | — | Memory grows with edited leaves |

## Decision
D1-A and D2-A.

- `Version` is a `u64` starting at 1, +1 per committed change (transaction, view sync,
  undo, redo, reload); `Version::lsp()` saturates to `i32`.
- `Transaction`: edits apply immediately (sequential coordinates); `commit` = one version
  and one undo group; drop without commit reverts (using the recorded removed text).
- Coalescing: a single-insertion change without `\n` that continues the previous typing
  joins its group (merged into one edit); single deletions without `\n` adjacent to the
  previous deletion (backspace or forward delete) join theirs; anything else, a newline,
  `break_undo_group()`, undo or redo starts a new group. A new change drops the redo groups.
- `Cursor::poll(&doc)` returns `UpToDate`, `Edits(EditIter)` (old/new version, borrowed
  edits) or `Resync { current }` and marks the current version seen.

## Reasoning
1. **Performance.** Measured on the 50k-line fixture: headless keystroke 1,761
   instructions including history and log; view keystroke 1,417; a consumer catching up
   with 30 keystrokes allocates nothing (`tests/allocs.rs`).
2. **Developer experience.** Consumers decide when to look; the borrow of the document
   during a poll rules out reading edits that a later change invalidated.
3. **UI polish.** Typing undoes word-runs at a time as users expect (the GUI uses
   gpui-kit's undo, ADR 0121; this history serves documents without a view).

## Consequences
- No time-based coalescing in the store (no clock read per keystroke); callers that want
  pause-based boundaries call `break_undo_group()` from their idle timer.
- Undo of a change older than the history limit is impossible (documented limit, sized at
  32 MiB of text or 10k groups).

## How to overrule
Callbacks (D1-B) can be layered on top: a GUI helper that polls cursors after each change
and invokes closures. Changing the history layout is internal to `history.rs`.
