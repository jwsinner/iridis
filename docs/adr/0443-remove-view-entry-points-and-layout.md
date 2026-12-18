# 0443 — Remove dependency in the window: a row button, a context menu and the package view's Remove…, one remove view in the editor area

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-15, under spec §13.0 · **Tickets:** C-15

## Context
The founder asked: "being able to remove dependencies from that panel would be helpful."
C-15 asks for:
- a Remove action on declared rows in PACKAGES (button and context menu);
- a Remove button in the package view for a declared package;
- a confirm step whose primary action is visible without scrolling (U-01).

The add flow (ADRs 0326, 0402) puts the package view in the editor area (`Aux` views)
and, after Add Dependency, the fetch panel in the same place.

## Research
- **IntelliJ** (Maven/Gradle tool window, Dependency Analyzer): "Remove" is in the row's
  context menu, and the edit shows as a diff in the build file. **VS Code** (npm scripts
  and dependencies view): an inline trash icon on hover. **Xcode** (Package Dependencies):
  a "−" button under the list, plus a confirmation sheet that names the targets using the
  package.
- **The confirmation content.** What a removal can break is code that uses the package and
  other packages that need it. Users judge those two things before removing.
- **One place.** Adding already has a view with a header, sections and the fetch panel
  after. Removing is the same shape: plan → confirm → Mix job → lock diff → Restore.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other |
|---|---|---|---|---|
| A. A modal dialog | Same planning | A new dialog type with its own focus handling | The diff and usage list don't fit a dialog; it blocks the editor | |
| B. Inline expansion under the PACKAGES row | Same | Cramped: the navigator is ~300 px wide | The diff is unreadable at that width | |
| **C. A remove view in the editor area (`Aux::Remove`), then the fetch panel in the same place** | Planning, lock prediction and usage check in one background task; the view shows "Planning…" meanwhile | Same event/`Aux` plumbing as the package view; `fetch_confirm` takes an `Asker` (Add or Remove) | Full-width diff, usage sites and lock text; sticky footer (ADR 0444) | |

## Decision
Option C.
- **Entry points.**
  - Each INSTALLED row in PACKAGES has a `package-minus` icon button, "Remove dependency…",
    next to Open source and Docs.
  - The row's context menu has Open Package, Open Source (deps/), Docs (HexDocs), a
    separator, and Remove Dependency….
  - The package view's header shows **Remove…** when the project declares the package. The
    workspace updates that flag on every deps reload (`set_declared`).
  - The row preselects the `mix.exs` it came from.
- **The view** (`hex_ui::remove::RemoveView`), top to bottom:
  - header: "Remove <name>", "locked <version>", Close (Escape);
  - **From**: a dropdown when more than one `mix.exs` declares it (umbrella), otherwise
    the file name;
  - **CHANGE TO MIX.EXS**: the diff of the whole file (ADR 0440), or for a non-literal
    `deps` the reason and "Go to the declaration (line N)" buttons;
  - **USE IN PROJECT CODE** (ADR 0441): a check or warning icon, the count, up to 5
    clickable sites with their line text, "and N more", and a note when the module list
    was guessed or the index was still building;
  - **MIX.LOCK** (ADR 0442): "declared elsewhere", "X still depends on it", or "mix
    deps.unlock --unused should remove: …";
  - the `deps.clean` checkbox (ADR 0442);
  - **footer** (ADR 0444): **Remove Dependency**, or **Remove Anyway** when the usage check
    found references (danger style); Cancel; and the command that follows. In restricted
    mode the button is "Trust this folder to remove dependencies". While applying, a
    spinner and Cancel.
- **Re-planning.** The view re-plans when the deps reload (the watcher saw `mix.exs` or
  `mix.lock` change) and when the target changes, but not while applying. A trust change
  only swaps the footer's button. The plan is computed from the open buffer's text when `mix.exs`
  is open, and from disk otherwise.
- **After applying.** The fetch panel replaces the view (`FetchKind::Remove`, ADR 0442).
  The status bar says "Removed <app> from mix.exs: unlocking with mix deps.unlock
  --unused", and PACKAGES reloads.

## Consequences
- `package-minus` is added to the app's embedded icons (`ide-ui/src/assets.rs`). It is not
  in gpui-kit's default set, so release builds would otherwise draw nothing.
- The add and remove flows share `fetch_confirm`, `fetch_submitted` and the fetch panel,
  so Restore, conflict handling and the RUN dock entry behave the same.
- Removing several dependencies at once is not offered. Each removal is one transaction.
