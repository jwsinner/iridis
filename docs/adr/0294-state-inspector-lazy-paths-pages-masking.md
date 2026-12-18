# 0294 — State inspector: lazy view, fetch by path and page, masking along paths

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for Phase E core, under spec §13.0 · **Tickets:** E-03

## Context
RT-03: an explicit, read-only snapshot with a bounded term view (§8.8.2: depth 8,
100 elements per collection, 4 KiB per binary, 1 MiB per response), timeout and unavailable
states; G12 masking. A-12's STATE answers one bounded snapshot; anything beyond the bounds
is a marker. A "lazy bounded term viewer" (§10.1 E-03) needs the cut parts on demand, and
the view itself must not build rows for collapsed collections.

## Research
- What a user does: opens the top level, drills into one branch, pages through one long
  list. Fetching the cut part again from the process is a new `sys:get_state` call (the
  helper keeps no state copies — §8.8.2 says snapshots are not persisted, and keeping a
  copy of a user's large state in the VM would cost the memory the bounds protect).
- Addressing a subterm: by position for tuples and lists, by key for maps. Map keys are
  arbitrary terms; atoms must not be created from host strings (§8.8.2), so atom keys are
  matched by text; binary and integer keys by value; any other key by its position in
  `maps:iterator/1` order (stable for an unchanged map).
- Pages: lists by skip-and-take (O(offset), proper and improper lists counted), tuples by
  index, maps in iterator order (skipping `__struct__` for structs).
- Masking: a path that passes through a secret-named key, or into element 1 of a
  `{secret_key, value}` pair (keyword lists), must answer the mask, not the value; paging
  into a secret pair likewise.
- Host side: the A-12 `TermTree` per answer; a view that flattens only expanded
  collections; a part's rows are attached under the node it replaces.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Re-snapshot with `path` + `offset`; host `TermView` stitches parts; masking re-applied along the path in the helper** | Each fetch costs one bounded snapshot of the selected part only; nothing kept in the VM | One `Inspector` object; rows are plain data | "Load more" and cut rows render in place | Parts come from different moments: a vanished path is reported (`STATE_CHANGED`) |
| B. Keep the full state in the helper between fetches | Fetches cheap | Simple paths | Same | Holds user memory; the snapshot persists (spec says not) |
| C. Raise the bounds instead | Large answers, slow renders | No paths | Truncation still possible | Defeats §8.8.2 |

## Decision
Option A, under capability bit 5:

- STATE takes `path` (≤ 64 steps: `{elem, I}`, `{key, {atom, Text} | {bin, B} | {int, I} |
  {pos, I}}`) and `offset`; the bounds apply to the selected subterm; `remaining` counts
  what follows a page; a path or offset that no longer exists is `STATE_CHANGED` (0x8006).
- `TermView` (host): rows only for expanded collections, labels (index, map key, struct
  field, keyword key), `Cut` and `More { omitted }` rows marked `fetchable`;
  `fetch_request(row)` builds the path (keyword values through the pair's element 1) and
  offset; `attach` stitches a part in (a cut node is replaced and expanded; a page extends
  the collection); `expand_all` (one rebuild per level); at most 20,000 rows;
  `write_row` renders Elixir syntax with the A-12 markers.
- `Inspector`: one request at a time (a new one cancels the old), `InspectError` (`Timeout`,
  `ProcessExited`, `NotSupported`, `TooLarge { memory, limit }`, `StateChanged`,
  `Disconnected`, `Failed`), request-to-view latency, `poll` for the UI and `wait` for
  workers.
- Masking (helper): a path through a secret key or into a secret pair's value returns the
  masked marker; paging into a secret pair is masked as a whole.

## Reasoning
1. **Performance.** Release host, lab VM: snapshot to ready view p50 62–188 µs (small
   state), 1.35 ms p50 / ≤ 2.0 ms p95 for `OtpLab.Big` under the default bounds. Building
   and rendering every row of a Big-shaped answer (≈ 5,300 rows) costs 5.5 M instructions
   after replacing per-toggle rebuilds and a linear expanded-set with `expand_all` and a
   sorted set (112 M before: 20×). Nothing is held in the VM between fetches.
2. **Developer experience.** One `Inspector` per pane; failures are enum values; fetches
   are one call per row.
3. **UI polish.** Cut and page rows load in place; the view says when the state moved on.

## Consequences
- Known limitation: `{pos, I}` keys (maps with non-atom/binary/integer keys) address by
  iterator position; if that map changed between snapshots the fetched part may belong to
  another key. Paths through atom, binary and integer keys, tuples and lists are exact.
- Acceptance: `phase_e::e03_inspector_fetches_lazily_masks_and_reports_errors`.
