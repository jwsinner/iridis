# 0652 — Console results and watch values open as the inspector's lazy term tree, fetched by path from the kept result

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for DBG-13, under spec §13.0 · **Tickets:** DBG-13 · **Related:** ADRs 0102, 0294, 0553, 0577, 0578

## Context
DBG-05 shows an evaluation's answer and a watch's value as one line of preview text.
The ticket asks for them to open as a lazy tree. DBG-10's variable tree (ADR 0553) reserved
`Children::Remote` for children fetched from the engine. The engine already serves the
parts: an EVALUATE answer carries a bounded, masked copy of the value as a term
(`EvalOutcome::Value { value: TermPart }`). It also keeps the value while the process stays
paused, under the result's id, so `VALUE` on `ValueTarget::Result(id)` returns any part by
path, in pages (ADR 0577).

## Research
- **VS Code:** a REPL result with `variablesReference > 0` is a tree in the Debug
  Console. Children are fetched with `variables` when a node opens, in pages
  (`start`, `count`). Watches are the same tree in the Watch view.
- **IntelliJ:** Evaluate and Watches show the same object tree as Variables, with
  "… N more" nodes loaded on click.
- **Iridis already has that tree for terms:** the state inspector's `TermView`
  (`ide-runtime::helper::inspect`, ADRs 0102 and 0294). It is generic over the part type
  (`ViewPart`, implemented by `TermPart` for DBG-05). It opens the copy's levels without a
  request, gives a `FetchRequest { path, offset, page }` for a "… N more" row or a cut
  subterm, and attaches the answer.
- **The variable tree reads Elixir preview text.** Making it page from the engine would
  mean mapping text nodes to term paths, which ADR 0553 leaves to a later engine.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A `TermView<TermPart>` per opened result or watch (`debug_ui::result_tree::ValueTrees`), drawn as rows below the entry in the console's and Watches' `uniform_list`; More and Cut rows fetch through `DebugSession::fetch_value`** | Nothing parsed or fetched until a node is opened; one request per click | Same tree and labels as the inspector; parts beyond the copy load on click | Chevron on the entry's own row; children indented below it | A result fetched after its process resumed cannot load more (said on the row) |
| B. Parse the preview text with `VarTree` (`Children::Parsed`), `Children::Remote` for cut parts | Parses text the engine already sent as a term | Two trees for one value; maps with cut keys cannot be addressed | — | Text-to-path mapping is brittle (ADR 0553) |
| C. Open results in the state inspector panel | — | Leaves the console; the inspector is for processes | One more panel | The inspector's fetches go to `state_at`, not the debugger's kept result |

## Decision
- **A.** `ValueKey::Eval(handle, id)` or `ValueKey::Watch(handle, watch)` names an open
  tree. A console entry keeps its `Arc<EvalResult>` once answered; a watch takes its
  value from the selected process's stop.
- **Rows.** The entry's own row gets a chevron when its value has parts to open
  (`result_tree::expandable`: a non-empty collection or a cut part). Rows below it are
  the `TermView`'s, without its root, indented by depth. `result_tree::locate` maps a
  list row to (entry, sub-row).
- **Fetches.** A click on a More or Cut row sends `fetch_value(handle,
  ValueTarget::Result(id), path, offset)`, unless one is in flight. Until the answer
  comes the row says "loading…". The answer is taken from the stop's `values` on the
  next snapshot and attached. A refused send, an engine error, or a stop that ended
  shows on the row in the warning colour, with the reason in its tooltip.
- **Lifetimes.** A watch's tree is rebuilt when a new stop gives it a new value, and
  closed when the stop is gone. A console tree lives with its entry. Clear closes the
  console's trees.
- `Children::Remote` stays reserved for a frame's variables, which the engine does not
  page yet.

## Consequences
- Tests: `result_tree` unit tests (open and close, levels without a request, More and Cut
  fetch requests by path and offset, loading and failure states, watch trees closing
  with their stop, `locate`).
- The tree's parts are the engine's masked copies: secrets stay masked (ADR 0572).

## How to overrule
Pick B: `ValueTrees` would hold `VarTree`s built from `EvalOutcome::Value`'s preview,
and the panel's sub-rows would call the variable rows' renderer.
