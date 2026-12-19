# 0553 — Variables: a lazy tree parsed from the engine's previews, kept open across stops

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-10, under spec §13.0 · **Tickets:** DBG-10 (DBG-05 adds value pages) · **Related:** ADRs 0524, 0531

## Context
- Variables must show in Elixir syntax, as a lazy, virtualised tree. A 10,000-element
  list must not stall the UI.
- The DBG-02 engine sends each variable as an `inspect` preview (limit 20, at most
  480 bytes, cut with `...`). It does not send a structured term: paging values by path is
  DBG-05's `value_pages`.

## Research
- IntelliJ and VS Code load one level per expansion ("lazy") and draw only visible rows.
- An `inspect` preview is a complete grammar for what it shows: structs `%Name{…}`, maps,
  keyword lists, lists, tuples, bitstrings, opaque values `#Name<…>`, strings,
  charlists, sigils, numbers and atoms, with `...` where it was cut.
- A 10k list arrives as at most 20 elements plus `...`. A local value in a test can be
  long, and the test builds one with 10,000 elements.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Arena tree from the preview text, children parsed on first expand, `uniform_list` rows** | O(visible) per frame; parse once per open node | Works now; DBG-05 slots in as `Children::Remote` | Expanded paths survive the next stop | Previews are bounded by the engine |
| B. Show the preview text only | Cheapest | — | No structure | — |
| C. Wait for DBG-05 | — | — | Nothing to show now | — |

## Decision
- **A.**
  - `debug_ui::value::VarTree` is an arena of nodes: name or key or index, a range into
    the text, kind, depth, open, children, and rebound count.
  - It is built per frame from the stop's variables. `toggle` parses one level
    (`entries`) the first time a node opens.
  - Rows are the visible node ids, recomputed on toggle. The panel draws them in a
    `uniform_list`.
  - Each row has a summary: `list, 3 items`, `map, 2 keys`, `%Plug.Conn{}`, `string`.
  - Opaque values such as `#PID<…>` are leaves. `#MapSet<[…]>` opens its inner list.
  - Map keys show as written (`"id"`). Keyword and struct keys show bare (`id`).
  - A preview the engine cut says so in its tooltip.
- `open_paths` and `reopen` keep the expanded paths across stops and frame switches, as
  IntelliJ does.
- Variables rebound before the line show a "rebound n times" badge (the engine's
  `rebound`).
- **Names and the stack:**
  - Modules are shown without `Elixir.`.
  - Anonymous functions read as "anonymous fn in get_product!/1".
  - Frames are grouped by `present::frame_class`: project, dependency (`deps/`), or
    toolchain (OTP and Elixir). Runs of library frames fold into one row, which a click
    opens.
  - Generated frames (`__info__`, `-inlined-`, macro-made) carry a "generated" badge.
- **Measured:** opening a 10,000-element list (a synthetic, unbounded preview) takes
  under 250 ms in a debug build (unit test). It is one parse, done once. Drawing stays
  O(visible rows).

## How to overrule
Pick B. The panel's Variables tab would draw the preview text, and `value.rs` would go.
