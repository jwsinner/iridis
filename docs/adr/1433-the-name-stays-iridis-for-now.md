# 1433 — The name stays "Iridis" for now

**Status:** accepted
**Date:** 2026-12-28 · **Decided by:** founder · **Tickets:** F-02 · **Related:** ADR 1430

## Context
"Iridis" began as a working name. Before the IDE is announced more widely, the question was
whether to settle a final name first, since a rename costs more once people know the
product.

## Decision
The founder keeps "Iridis" for now. A different name may still be chosen later. F-02's
trademark check waits for the final name.

## Consequences
- **What a later rename would touch:**
  - the window title and app id (`dev.iridis.Iridis`), the binary (`iridis`), the bundle
    (`Iridis.app`) and the package names;
  - the folder that holds settings, sessions, recovery data and logs (`paths::data_dir`:
    `~/.local/state/iridis`, `~/Library/Application Support/Iridis`,
    `%LOCALAPPDATA%\Iridis`), the cache folders, and the Linux install under
    `~/.local/opt/iridis`;
  - the repository's name and URLs;
  - the `iridis_` prefix of the Erlang helper's modules.
- **A rename after testers have used the app needs a one-time move of their settings and
  recovery data from the old folders,** so that nothing unsaved is left behind. The
  helper's module names are internal, so changing them affects no one.
- Until then, new code keeps using the current name. Nothing is made generic ahead of time.
