# 0504 — The macro panel: a side panel driven by the typing pause, with example calls for authoring

**Status:** accepted; the typing pause is superseded by ADR 0580 (C-18b: latest wins, no pause).
**Date:** 2026-12-19 · **Decided by:** the C-18 agent · **Tickets:** C-18

## Context
The viewer has to follow the cursor and the unsaved buffer "in real time" without costing
the editor anything (`edit.input` is budgeted at 1 frame p95). A request goes to another
OS process (ADR 0500), costs 10–50 ms, and can fail or hang. Authoring mode also needs a
call to expand: a `defmacro` on its own produces nothing.

## Decision
- **Where it lives.** A `MacroPanel` entity sits to the right of the editors in a resizable
  split (`macro-split`, 460 px default, 320–900 px). It is shown only when no auxiliary
  editor view (package or remove view) holds that place. Ctrl+Shift+X (⇧⌘X on macOS)
  toggles it. The palette has Macro Viewer: Toggle, One More Level, One Level Less, Expand
  Fully, The Macro's Own Layers, Next Example Call and Restart the Scratch VM. Each has a
  default binding in the user keymap (ADR 0454) or is reachable from the palette.
- **Nothing on the keystroke path.** While the panel is open, the editor's existing
  `SessionChanged` and `ActiveChanged` events only store an `Instant`. One timer task
  re-arms itself until 200 ms (`MACRO_PAUSE`) have passed since the last stamp. Then it
  reads the cursor (`Editors::macro_cursor`: path, text `Arc`, document version, offset,
  authoring context from the buffer's symbols, already extracted by the
  editor's incremental parse; the text is copied once here, not per keystroke) and sends one request. With
  the panel closed, nothing runs at all. 200 ms matches the pause in IntelliJ's and VS
  Code's "on idle" features: shorter fires mid-word, longer feels laggy.
- **Same key, no request.** A `(path, version, mode, cursor or example)` key equal to the
  last one sends nothing, so cursor moves inside one call are free.
- **Off the UI thread.** The service worker thread takes the newest request and drops older
  queued ones. It talks to the VM, decodes the reply and builds the highlighted
  `ParsedFile` for the output (tree-sitter) on its own thread. The UI receives
  `Msg::Done` over an `async_channel` with a generation counter, so answers from a
  previous folder or VM are dropped. Applying the result means setting the text,
  decorations and source marks, measured as `applied` (p95 29–48 ms under Xvfb, dominated
  by `EditorState::set_value` layout).
- **Modes.**
  - Call site: the cursor on a macro call (`use`, a remote or imported macro, a Kernel
    macro only with the cursor on its name).
  - Authoring: the cursor in a `defmacro`/`defmacrop`, or in a function containing `quote`
    in a module that defines macros (the `__using__` helpers of `use ShopWeb, :controller`).
  - Levels: One More/One Less step `expand_once` levels; Expand Fully; The Macro's Own
    Layers (the default) expands the macro and the macros its quote introduces, but not
    the Kernel's (`def`, `if`).
- **Example calls.** In authoring mode the panel lists the project's call sites of the
  macro, found off the UI thread by a regex scan of the project's `.ex`/`.exs` files (up to
  5,000 files of at most 1 MiB, skipping `deps`, `_build`, `node_modules`, `cover`, `doc`
  and hidden folders):
  - calls by name for a `defmacro`;
  - `use M` for `__using__`;
  - `use M, :fun` for a function a `__using__` dispatches to.

  The first one is selected. Next Example Call cycles through them, and a typed call (an
  input under the list) takes precedence when present. The example's real file gives the
  env (ADR 0501), and the edited buffer gives the macro (ADR 0500).
- **States instead of an empty panel** (`Blocked`):
  - Idle ("No Macro Here", with what to do);
  - Untrusted (shield, "Folder Not Trusted", Trust Folder… opens the trust dialog of
    ADR 0455);
  - NoBuild (Compile dispatches the Mix: Compile action);
  - Unavailable (no toolchain, not a Mix project);
  - VmFailed (with the VM's last output line, and Restart).

  An error shows as a card: title, message, a link to the file and line, and up to 3
  frames. The error location is underlined in the source when it is the edited buffer.
  The previous output stays, dimmed, so the eye keeps its place.
- **Hover both ways.**
  - Source to output: while the panel shows an authoring expansion, the editor reports
    mouse moves through `hit_test`. Over a framed `unquote` it highlights that unquote's
    output ranges.
  - Output to source: over an output range, the panel highlights the source unquote and
    names it in the footer ("Produced by the unquote on line 14 of the macro").

  Hygiene fragments explain themselves on hover the same way.
- **Look.** The panel uses U-01's tokens only (`design::{space,size,radius,icon,opacity}`,
  the palette's `info`, `info_tint`, `danger`, `border_strong`). The token lint passes
  with no allowlist entries.

## Consequences
- The editor pays one `Instant::now()` per edit while the panel is open and nothing
  otherwise. The cost moves to the pause, where the user is not typing.
- Key to panel is the 200 ms pause plus about 100–110 ms (ADR 0505). A smaller pause
  would trade VM work during typing for a few tens of ms.
- The example scan is a regex heuristic, not the index. It can miss a call built by
  another macro, and can list a same-named function call. The typed call covers both.
