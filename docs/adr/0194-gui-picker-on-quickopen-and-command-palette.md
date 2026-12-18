# 0194 — GUI pickers on `QuickOpen` and `CommandPalette`; commands that can't run are shown disabled

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** B-04 (GUI part), C-05 step 6

## Context
`crates/ide-search/README.md` §For the GUI asks `picker.rs` to move from the A-04
`FuzzyMatcher` over `Rc<[PickerItem]>` search strings to B-04's `Candidates` +
`QuickOpen`, so that quick-open gets B-04's ranking (file name before path, narrowing
reuse) and zero allocations per keystroke, and the command palette gets
`CommandPalette` with aliases (IEx found by "repl" or "console"). The budget is
quick-open p95 ≤ 16 ms on 50k candidates (ADR 0161, `docs/perf/b-04-quickopen.md`).
Separately, `crates/ide-mix/README.md` §GUI integration for C-05 step 6 says Mix
commands are shown disabled, not hidden, in untrusted folders. Priorities: performance,
developer experience, UI polish.

## Research
- `QuickOpen::update(&Candidates, &str) -> &[Match]` keeps its buffers and narrows from
  the previous query's survivors when the new query extends it. `positions` writes into
  a caller buffer. Both allocate nothing after the first pass (the crate's own
  `instr_quickopen` bench and `assert_allocs!` tests).
- `CommandPalette::update(q, limit) -> &[PaletteMatch{command, score, alias}]` matches
  titles and aliases and reports which alias matched; `matched_text` returns it.
- `QuickOpen` is 448 bytes and `CommandPalette` 672, both owned once per open picker.
- gpui-component's `List` delegate was considered again; it wants its own query
  handling and item rendering, which would mean re-doing highlights and the footer.
  (gpui-component is Apache-2.0; nothing else was followed. Zed's picker and fuzzy crates
  are GPL and were not read.)
- The command registry in `actions.rs` already carries per-command alias strings for
  the A-04 matcher.

## Alternatives

| Matching | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **One `ListMatcher` in the picker: `QuickOpen` over a `Candidates` built with the items (files, symbols), `CommandPalette` for commands** | Zero allocations per keystroke; narrowing; the 50k list built off-thread with the file items | Uses ide-search as documented; candidate index = item index | B-04 ranking; alias hint on the row | Two matcher kinds behind one enum |
| Keep `FuzzyMatcher` for commands, `QuickOpen` for the rest | Same for files | Two code paths for one picker | No alias hint | Diverging ranking |
| Keep `FuzzyMatcher` everywhere | Allocates per keystroke; no narrowing | No change | Old ranking | Misses B-04's acceptance |

| Commands that can't run | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Listed, greyed, with the reason on the row; Enter shows the reason as a notice** | None | One flag on `PickerItem`; reason text in one place | Users learn the command exists and what unlocks it | — |
| Hidden until usable | None | Fewer rows | "repl" finds nothing, which reads as "not supported" | Contradicts C-05 step 6 |
| Listed and enabled, failing on run | None | — | Surprise after the fact | — |

## Decision
- `picker.rs`: `PickerSource::{Quick(items, Rc<Candidates>), Palette(items, aliases)}`.
  `ListMatcher` wraps `QuickOpen` or `CommandPalette` and exposes `update`, `hits`,
  `total_matches`, `positions` and `hint`. Rows highlight from `positions` for visible
  rows only, and a palette row matched through an alias shows "— *alias*". The footer
  says "N of M" (top 200 kept, as before).
- `workspace.rs`: the file list and its `Candidates` are built together on the
  background executor for each tree snapshot (ADR 0193). Symbol items and their
  `Candidates` are built when go-to-symbol first opens and cached until the outlines
  change, as before. Commands are rebuilt when the palette opens, so trust changes show
  at once.
- `PickerItem.disabled: Option<SharedString>`. **Open IEx** (aliases "repl console iex
  shell interactive elixir") is disabled with "Trust this folder to run project code" in
  restricted mode and "Comes with the run dock (not in this build)" otherwise, until
  the run dock lands. Choosing a disabled row keeps the picker open and shows the reason
  in the status bar.
  Future Mix commands use the same flag (C-05 step 6).
- The matcher enum keeps both variants inline (`#[allow(clippy::large_enum_variant)]`):
  there is one per open picker, and boxing would only add a pointer hop per keystroke.
- The workspace takes focus when it is built, so Ctrl+P and Ctrl+Shift+P work before any
  file is open (before, they only worked after a click).

## Reasoning
Performance: keystrokes allocate nothing in the matcher or highlights after the first
pass, checked by `picker::tests::keystrokes_allocate_nothing_after_warmup` over 50k
candidates with `assert_allocs!`; the keystroke time is in `docs/perf/c-01-gui.md`.
Developer experience: one picker, one matcher interface, and ide-search used exactly as
its README describes. UI polish: B-04's ranking, an alias hint that explains why a row
matched, and disabled commands that say what unlocks them.

## Consequences
- The A-04 `FuzzyMatcher` is no longer used by the GUI. It stays in ide-search.
- Project search (B-05: the search panel, replace preview with per-edit toggles, the
  conflict list, one undo group per open file and `apply_to_disk` for closed ones) is not
  in this change; it is the next GUI step for ide-search.
- Deviation: none from ADR 0161. The README's step 4 is implemented with the registry's
  existing alias strings, split on whitespace.

## How to overrule
Go back to `FuzzyMatcher` by restoring the A-04 `PickerState::set_query`; or hide
disabled commands by filtering `disabled.is_some()` out in `command_items`.
