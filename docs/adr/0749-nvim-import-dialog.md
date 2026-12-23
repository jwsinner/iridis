# 0749 — Import from Neovim…: one dialog through consent, run, report and save; the save applies at once

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0683 (enabling Vim mode), 0701 (first-run sheet), 0742, 0745

## Context
The ticket asks for a report UI before saving, with the imported, translated and skipped
rows, each with a checkbox, plus conflicts with Iridis defaults. The alpha tester is a
Neovim user who is new to Elixir (N-01). They will meet the import on the first-run sheet
or in the palette.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Write keymap.txt and open it in an editor | none | trivial | a wall of text; no choice per row | imports what the user did not want |
| B. A dialog per step (consent, report) | same | dialog state spread over the workspace | flicker between dialogs | — |
| C. One dialog whose content is a view entity with phases (looking, consent, running, paste, report, saving, failed) | the report renders only when it changes; all IO and translation off the UI thread | one file (`nvim_import/view.rs`) | a steady frame that changes content | a long report: about 270 rows for LazyVim |

## Decision
C.
- **Entry points.** The palette's "Import from Neovim…" (`ImportFromNeovim`; aliases nvim,
  lazyvim, kickstart, init.lua …). The first-run sheet's Vim row also has an "Import from
  Neovim…" link, which closes the sheet and opens the dialog. There is no file IO in that
  render; the dialog does the detection.
- **Consent** (ADR 0742) has two cards:
  - "Run Neovim (recommended)": the exact command, the config folder, three bullets (downloads
    blocked, folder put back, 10 seconds) and a Run Neovim button. When Neovim was not found,
    the card says how to get it instead.
  - "Or read your config without running anything": Read init.lua (when found), Paste
    Config… (a text area) and Open File….
- **Running** shows a spinner: "Running Neovim with your config (it gets up to 10 seconds)…",
  or "Reading your config…" for a read without Neovim.
- **Report**:
  - the source line ("Neovim 0.13.0 · lazy.nvim · 32 plugins"), the counts, and what was
    left out (ADR 0743);
  - a scrolling list grouped as Leader and options, Mapped to an Iridis action, and Imported
    as keys;
  - skipped rows behind "Show the N skipped, and why";
  - then the notes: blocked hosts, restored files, and what the static reader could not
    read.
- **Each row** shows a checkbox (disabled for rows that write nothing), modes (`nxo`), the
  keys, and the action's palette name or the keys, with ≈ for an approximation. It also shows
  the desc and the origin. The notes go underneath, approximations in the warning colour:
  "replaces Iridis's default ShowFiles", "takes these keys from the IDE's Go to File", "your
  own keymap.txt line 12 maps these keys too, and wins".
- **The footer** has "Turn on Vim mode" (ticked, shown when Vim mode is off), a line saying
  whether the save adds a block or replaces the last import, Cancel, and "Save N to
  keymap.txt".
- **Save** writes the block (ADR 0745) off the UI thread, then sets the `VimKeymap` global
  and calls `Editors::reload_vim_keymap`, so the new mappings, leader and options apply at
  once without a restart. It turns Vim mode on if that box was ticked and shows a status
  notice: "Imported 96 mappings from Neovim into keymap.txt; Vim mode is on".
- **Failure** shows a banner with what Neovim printed (stderr, the last 20 lines) and a Back
  button. When the run gives no dump, init.lua is read without running first, so the user
  still gets a report.

## Reasoning
1. Performance: locating Neovim, running it, the static read, the translation and the save
   all run on the background executor. The view only re-renders on `notify`. No IO happens
   in a render.
2. Developer experience: the steps are one enum. The view can be driven by GPUI's test
   harness later.
3. UI polish: one steady dialog. Every row explains itself, and nothing is written until
   Save.

## Consequences
- The IDE-key table (which Ctrl keys are the IDE's outside macOS) is a copy of
  `default_bindings` for the keys Vim mode leaves alone (ADR 0681). On macOS no Ctrl key is
  the IDE's, so no note appears there.
- keymap.txt's GPUI bindings still apply at the next launch only (ADR 0454). The import
  writes only Vim lines, so it applies at once.

## How to overrule
Replace `ImportView`'s report step with an editor tab showing `report::text`, and keep the
save.
