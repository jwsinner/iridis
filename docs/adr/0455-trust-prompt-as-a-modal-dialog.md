# 0455 — Founder decision: the folder-trust prompt is a modal dialog (supersedes ADR 0135's and 0190's banner)

**Status:** accepted (founder decision, 2026-12-18; relayed by the lead)
**Date:** 2026-12-18 · **Decided by:** the founder; implemented by the U-01 agent · **Tickets:** U-01 (C-01's trust UI)

## Context
ADR 0135 chose a non-modal banner for the trust prompt, and ADR 0190 built it (Trust
folder / Keep restricted / What is restricted mode?). After seeing the restyled shell, the
founder decided: "The trust panel should be a modal rather than a banner." A modal is what
VS Code's Workspace Trust and IntelliJ's "Trust and Open Project" use, and it makes the
choice explicit at the moment it matters. This supersedes the banner part of ADRs 0135 and
0190; their trust model (G9: an untrusted folder runs nothing; the `TrustedProject` token;
the status-bar item; revoke) is unchanged.

The constraints the lead set with the decision: startup must not wait for the dialog
(`launch.cold`, `ttw.s1`), the perf scenarios must still reach their phases without anyone
clicking, Enter must never trust by accident, and anything that needs trust should ask
instead of failing quietly.

## Decision
- **When:** an untrusted folder opens. The dialog is requested when the folder's trust
  state is set and opened by `window.on_next_frame` from the workspace's render, so the
  first frame (tree, editor, file) is drawn behind it and nothing on the open path waits for
  it. The workspace keeps loading (tree, file, index, Git) while the dialog is up.
- **Look:** gpui-kit's dialog with the design tokens: `size::DIALOG_SM` (560 px), the theme's
  LG radius and one shadow; title "Trust this folder?"; the folder's canonical path in a
  code chip; a short explanation naming what executes code (`mix.exs` and the config files,
  formatter plugins, version-manager configuration, macros) and when (compiling, Expert,
  formatting, tests, IEx); one line on restricted mode. "What is restricted mode?" (a link
  button in the footer) expands the spec §9.2 capability table inside the dialog. The body
  scrolls within a 28 rem cap; the footer never does.
- **Footer:** "What is restricted mode?" on the leading edge; **Open in Restricted Mode**
  (outline), then **Trust Folder** (primary) at the trailing edge.
- **Keyboard:** focus moves to Open in Restricted Mode once the dialog is drawn, so Enter
  picks restricted mode; Tab goes link → Open in Restricted Mode → Trust Folder → close.
  Escape, the close button and a click outside all mean restricted mode, never trust.
- **After restricted mode:** the status bar's "Restricted mode" item reopens the dialog.
  Anything that needs trust reopens it instead of only showing a notice: Run / Run Plain /
  Run in IEx, running tests (all, at cursor, file, failed, last), Mix tasks, Restart Expert,
  and choosing a command the palette shows as disabled for trust. Revoking trust does not
  reopen it (that was the user's choice). A terminal still starts as the user's own shell,
  without the toolchain (ADR 0415).
- **Perf drivers:** under `IRIDIS_TRUST_FOR_PERF` the folder is trusted, so no dialog. When
  a perf driver runs the app (`IRIDIS_PERF_EDIT`, `_S2F`, `_RUNTIME`, `_TERMINAL`, `_WARM`;
  `perf::any_driver`) the dialog is not opened on its own, as the banner never took focus
  there. Scenarios that open an untrusted folder without a driver (`launch-empty`,
  `ttw-phoenix-cold`) reach their phases as before: the dialog opens after the first frame
  and the editor and index keep running behind it.
- **G9:** opening, closing or dismissing the dialog changes nothing; only Trust Folder
  calls `Store::trust`, the same call as before.

## Consequences
- The banner code is gone (`render_trust_banner`, "Keep restricted"); its wording moved to
  `trust::prompt_body` and `trust::PROMPT_RESTRICTED`, still tested to name everything
  that executes code.
- One more frame after open for the dialog, after `ui.first_frame`; measured in
  docs/perf/u-01-design.md.
- The demo READMEs describe the dialog; screenshots `docs/demo/img/u01-trust-*.png`.
