# 0613 — Debug test in the UI: the gutter marker's menu and Alt+click, a hover bug button and menu item in the Tests view, one debug session at a time

**Status:** accepted
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-08, under spec §13.0 · **Tickets:** DBG-08 · **Related:** ADRs 0271, 0272, 0551, 0552, 0611, 0612

## Context
"Debug" must sit next to every test: in the gutter, in the test tree and in the test
context menus.

The gutter's test marker already runs its test on a left click (D-02, ADR 0271). A right
click in the gutter opens DBG-10's breakpoint editor (ADR 0552). Each row of the Tests
view has a play button and a context menu.

## Research
- **VS Code:** a left click on the test glyph runs the test; a right click offers
  Run Test, Debug Test and others. The Test Explorer shows Run and Debug icons on hover.
- **IntelliJ:** a click on the gutter icon opens a popup with Run 'name' and
  Debug 'name'; the tool window has a context menu with both.
- **Xcode:** clicking the diamond runs the test; Debug is in the context menu.
- **The gutter's icon column holds one glyph per row.** A breakpoint drawn there wins the
  row (DBG-10), so a row with both shows the breakpoint.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Left click runs (unchanged); Alt+click debugs; right click on a marker opens a two-item menu (Run 'name', Debug 'name', with their gestures); Tests view: a bug button after Run on the hovered or selected row, and Debug … under Run … in the context menu** | Labels come from the line's text, so nothing waits for the catalog | One gesture to debug; Run stays one click | Matches VS Code and Xcode; the tree does not double its icons | Alt+click in the gutter is taken (it would add a cursor on a text line) |
| B. IntelliJ's popup on every left click | — | Run becomes two clicks (D-02 regression) | — | — |
| C. A second gutter glyph | — | — | The icon column has one glyph per row | Clashes with breakpoints |

## Decision
- **A.**
- **Gutter.** The editor's `test_menu` opens on a right click in the icon column of a row
  that has a test marker and no debugger mark; otherwise the right click still opens the
  breakpoint editor.
  - Items: "Run Test 'GET /products lists products'" with its hint "Click", and
    "Debug Test '…'" with "Alt+Click" (⌥ Click on macOS).
  - Choosing an item emits `GutterRun` or `GutterDebug`. Alt+click emits `GutterDebug`
    directly.
- **Tests view.**
  - A bug button follows the play button on the hovered or selected row, for debuggable
    targets (ADR 0611). Its tooltip shows the exact command and "with +D and the debugger
    (OTP 29+)".
  - The row's context menu has "Debug …" (bug icon) under "Run …".
- **Checks, in order:**
  1. Trust (G9): the trust prompt opens, and the Debug view says "Trust This Folder to
     Debug".
  2. A usable toolchain.
  3. A debuggable target.
  4. OTP ≥ 29: the Debug view shows DBG-10's "The Debugger Needs OTP 29" with
     Open Toolchain…, and the status bar says why.
  5. No other debug session: one session at a time, so the app's Debug and a test's
     Debug refuse each other with a notice.
  6. Unsaved files are offered to be saved, as for Run.
- **Debug view.**
  - While the run starts: "Starting the Test with the Debugger" (it names the test and
    says timeouts are off).
  - Afterwards: "The Test Run Ended" with Debug Again, which repeats the last debugged
    target.
  - The run itself shows in the run dock like any run. A stop focuses the Debug view
    (DBG-10).

## Consequences
- The editor knows nothing about the catalog. The workspace maps the row to its node
  (`gutter::node_on_row`), as for Run.
- Rerun Last runs without the debugger. Debug is never remembered as the last run target.

## How to overrule
Pick B: `Editors::gutter_press` would open `test_menu` instead of emitting `GutterRun`.
