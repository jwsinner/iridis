# 0387 — The toolchain doctor is a view in the editor area; install is two clicks with the full plan shown; Hex and Rebar come with it; the project's services restart afterwards

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** C-14 lane (Claude) under spec §13.0 · **Tickets:** C-14

## Context
The doctor has to show what was found and where from, what the project asks for, the
mismatches, Expert support, and the actions: install, look up and install, the version
manager's command, add to the shell profile. Install needs a confirmation, progress and
Cancel. It must be reachable when Elixir is missing (the most likely first-run state)
without getting in the way when everything works.

The first real clean-account run showed one more need: the library fixture's `mix.exs`
has dev-only dependencies, so `mix test` stops with "Mix requires the Hex package
manager" on an account that never ran `mix local.hex`.

## Research
- Iridis's other full views (diff, package, runtime; ADRs 0321, 0343) replace the editors
  in the editor area and close with Escape. Dialogs (`window.open_dialog`) suit short
  questions, not a scrolling report with progress.
- VS Code's Python and Java extensions show a notification "No interpreter/JDK found"
  with an action that opens a picker or a guided install; JetBrains shows an editor
  banner "Project SDK is not defined — Set up SDK".
- `mix local.hex --force` and `mix local.rebar --force` download from builds.hex.pm and
  check the signed CSV of versions against the public key built into Mix before
  installing (`Mix.Local.find_matching_versions_from_signed_csv!`). They write to
  `MIX_HOME` (`~/.mix`), not to the project. setup-beam and the official Docker images
  run both after installing Elixir.

## Alternatives
- **A. Editor-area view + a banner when missing + status-bar item + palette command**
  (chosen).
- **B. A modal dialog.** Too small for the report, and progress in a modal blocks the IDE
  for ~6 s.
- **C. A settings page.** Harder to find on first run.

## Decision
- **Entry points**: the palette ("Elixir Toolchain…"), the status-bar toolchain item
  (now clickable), and a banner above the editors when Elixir or Erlang/OTP is missing
  ("Set Up Elixir…", "Not Now"; hidden while the doctor is open and after an install).
- **The view** (`toolchain_ui.rs`, `workspace_toolchain.rs`): headline by health (Ready,
  Attention, Missing); in restricted mode a line that versions were read from files and
  installing runs nothing from the folder; the actions; FOUND (tool, version, source,
  path); THE PROJECT ASKS FOR (with mismatches); SUPPORT (window cell, Expert); DETAILS
  (resolution problems with fixes); installs under the root. Copy Diagnostics copies
  `doctor::text` (the report, then ide-mix's toolchain diagnostics). Escape or × closes it.
- **Install**: click the action → the plan is computed off the UI thread and shown: each
  archive's URL, destination and verification, the Hex/Rebar line when `~/.mix` lacks
  Hex, "nothing is added to your shell files", warnings → "Download and Install". The
  install runs on its own thread; progress (step, MB of MB, files, elapsed) reaches the UI
  through a channel, at most ~20 updates a second. Cancel sets the flag; the result says
  how each archive was verified, then offers "Add to my shell profile…" (ADR 0386).
- **Hex and Rebar**: after the check, when `MIX_HOME` has no Hex archive, the installer
  runs `mix local.hex --force` and `mix local.rebar --force` (cwd: the temp directory,
  never the project), shown on the confirmation. A failure there is a note, not a
  rollback (the toolchain itself works).
- **Ownership**: the workspace owns the doctor's entity for the open project; the editor
  area only shows it. Closing it, or opening a diff or package view over it, never stops
  a running install; reopening the doctor shows its progress. The report, the plan or
  lookup, and the install's progress loop are separate tasks, so a re-resolution during an
  install cannot drop the progress loop.
- **After the install**: the workspace calls `ProjectServices::reopen`, which resolves
  again (ADR 0385) and restarts the trusted pipeline (formatter, Expert, probe) or the
  untrusted static facts; the doctor follows the new resolution.
- `ProjectServices` now stores the toolchain before emitting `ServicesEvent::Toolchain`, so
  listeners read the new one.
- **Demo / screenshots**: `IRIDIS_TOOLCHAIN_DEMO=doctor|confirm|install|profile` opens the
  doctor when the toolchain is resolved and stands for the clicks up to that step. Not
  for normal use; documented in `toolchain_ui.rs`.

## Reasoning
The banner makes the missing-Elixir state obvious exactly when it matters, and the
status item and palette reach the doctor at any time. Two clicks with the full plan
visible is the minimum for consent to download ~80 MB into the home directory. Installing
Hex completes the "working `mix test`" acceptance on a clean account.

## Consequences
- Screenshots: docs/demo/img/toolchain-*.png (banner, doctor missing, confirm, installing,
  installed, existing install with a project request, shell profile).
- Not built: an uninstall button, a version picker beyond the suggested pair (a request
  in `.tool-versions` serves that), and download speed in the progress line.

## How to overrule
Remove `render_toolchain_banner` from `Workspace::render` to drop the banner; set
`hex: false` in `toolchain_ui::start_install` to skip Hex.
