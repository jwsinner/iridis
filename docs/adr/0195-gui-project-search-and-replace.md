# 0195 — GUI project search and replace: SEARCH navigator tab, streamed results, previewed per-edit replace

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** B-05 (GUI part)

## Context
B-05 built project search and replace in `ide-search` (ADR 0161). The GUI part asks for:

- a search panel with options;
- a replace preview with a toggle for each edit;
- a list of conflicts;
- replacements in open buffers applied as one undo group per file;
- replacements in closed files written with `apply_to_disk`.

`crates/ide-search/README.md` (§Project search, §Replace) gives the call sequence. The
choices left to the GUI are:

- where the panel lives;
- how results reach the UI thread;
- how a file's edits become one undo step in the editor (the editor's undo is
  authoritative, ADR 0150);
- what the startup path pays.

Priorities: performance, developer experience, UI polish.

## Research
- `ProjectSearch::run` runs its own worker threads. It calls the sink on the calling thread
  as batches arrive: a worker's first hit goes out at once, later hits every 15 ms or every
  256 lines. Results are capped at 20,000 matches.
- `CancelToken` stops the workers.
- `Overlay::from_snapshot` is O(1): it clones a rope. `ide_doc::Snapshot` is `Send`.
- `ReplacePlan::new` re-reads every target, from disk or from its overlay, and refuses the
  ones that changed since the search.
- `FilePlan::check_buffer(version, text)` needs the text only for disk-sourced targets.
- `FilePlan::preview_into` previews enabled edits only. A disabled edit would disappear from
  that preview, so the panel renders each edit from `original()` + `replacement()`.
- gpui-component's `EditorState::replace` over a selected range is one edit and one undo
  step. The toggle-comment command already uses it this way.
- gpui-component (Apache-2.0) supplies the checkbox, input and button. No other
  implementation was followed. Zed's search crate is GPL and was not read.

## Alternatives

| Where | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Third navigator tab, SEARCH; the panel entity is created on first use** | Nothing on the startup path | One more `NavTab` | Results beside the editor, like the other navigators | Narrow column: long lines are clipped |
| Panel in the editor area (a tab) | Same | Needs a non-file tab kind in `Editors` | Wider rows | Larger change to the editor model |
| Picker-style overlay | Same | Reuses the picker | Hides the editor; replace preview doesn't fit | — |

| One undo group per open file | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **One `EditorState::replace` of the span from the first to the last enabled edit, with the edits applied inside it** | One edit, one reparse | ~40 lines in `Editors::apply_file_plan` | One Ctrl+Z undoes the file's replace | Folds and decorations inside the span are re-laid like any edit |
| One `replace` per edit | N edits, N undo steps | Simple | N Ctrl+Z | Breaks the ticket's "one undo group" |
| `Document::transaction` in ide-doc | One version | Bypasses the editor's authoritative undo | Undo in the editor wouldn't see it | Breaks ADR 0150's text ownership |

## Decision
- **`search_panel.rs`**:
  - **Layout.** The fields are the query, the replacement and the files to include
    (`PathFilter` globs). The toggles are **Aa** (`Case::Sensitive`, otherwise `Smart`),
    **W** and **.\***, plus an **Include deps/** checkbox.
  - **Running a search.** A search starts 200 ms after typing stops, or on Enter. It runs
    on an `iridis-search` thread over the tree's files, with every open document as an
    overlay. Batches come back over an `async-channel`.
  - **Restarting and closing.** A new search cancels the previous one, and a generation
    counter drops its late batches. Dropping the panel cancels the search.
  - **Results.** Files are kept in path order, and rows are rendered through
    `uniform_list`. Clicking a line opens the file at that line.
- **Replace**:
  - **Preview Replace** builds the `ReplacePlan` on the background executor. The panel then
    shows conflicts first, then one row per file (with a checkbox for all of its edits) and
    one row per edit (its own checkbox, with the removed text in red and struck through and
    the inserted text in green).
  - **Replace N** applies the enabled edits. Open files go through
    `Editors::apply_file_plan`, which runs `check_buffer` and then the single-span replace
    (bold row). The file stays unsaved and dirty, like any edit. Closed files go through
    `apply_to_disk` on the background executor.
  - Refusals join the conflict list, a status notice gives the counts, and the search runs
    again.
- **Shortcut.** **Find in Project** is Ctrl+Shift+F and is in the palette (aliases
  "search grep replace find in files"). Search is allowed in restricted mode: it only reads
  files.

## Reasoning
Performance: the startup path gains nothing, because the panel is created on first use.
Searching and planning run off the UI thread. The UI thread converts each batch to display
rows, which is O(lines in the batch), and renders only the visible rows.

Developer experience: ide-search is used exactly as its README describes. There is one
editor entry point for applying a plan, and the panel is self-contained (it talks to
`Editors` and emits `Open`/`Notice`).

UI polish:

- results stream in;
- every replacement can be reviewed and unticked;
- an open file's replace is one undo step and is not saved behind the user's back;
- files changed since the search are never touched, and each one is listed with its reason.

## Consequences
- Checked with the driver on `fixtures/library`:
  - 17 matches in 6 files; replacing 15 with 2 unticked and one file changed on disk after
    the preview left 14 replaced;
  - the changed file was listed "changed on disk since the search" and kept its text;
  - the open file's replace was undone with one Ctrl+Z.
- Left for later:
  - replace for a single result from the results list;
  - an exclude-globs field (the `PathFilter` exclude argument is passed empty);
  - a wider results view;
  - keyboard navigation of the results list.
- Deviation: none from ADR 0161.

## How to overrule
Move the panel by changing `NavTab::Search` into an editor tab kind. Per-edit undo would be
one `replace` per edit in `Editors::apply_file_plan`.
