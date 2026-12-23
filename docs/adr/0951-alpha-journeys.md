# 0951 — One GUI journey per alpha feature since F-03a: what each checks, and what is left out

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for hardening batch B, under spec §13.0 · **Tickets:** F-03a, V-01, V-02, N-01, B-08, E-06, O-01, C-09b, C-22, C-23, O-02 · **Related:** ADRs 0620–0628, 0711, 0950, 0954, 0955

## Context
Since F-03a (ADRs 0620–0628), ten alpha features have landed with unit tests and
screenshots, but no end-to-end GUI journey. In the alpha window (ADR 0711) the suite must
show that each one works as a user drives it, through the same driver and probe, with the
same rules:
- wait for state, never for time;
- no hex.pm, no network;
- only owned processes;
- a fresh data directory per run.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One journey per feature in `xtask/src/journeys/alpha.rs`, run by `cargo xtask journeys` with F-03a's, sharing its helpers** | ~3–4 min more for the suite under load | `--only <name>` runs one; each fails at the step a user would notice, with a screenshot | — | the suite is longer; each journey still runs alone |
| B. One long journey through every feature | shorter | one failure hides the rest | — | — |
| C. gpui `TestAppContext` tests per view | fast | no real Mix, git, Credo or BEAM | — | misses what ADR 0957 found |

## Decision
A. The journeys:

| Journey | Feature | Checks |
|---|---|---|
| `vim-mode` | V-01, V-02 | Toggle Vim Mode; `:5`, `dd`, `u` (normal mode after it, ADR 0952), `A` + `.`, `uu`, `:w` (disk = buffer), `/`; Import from Neovim… reading a scratch `init.lua` (`XDG_CONFIG_HOME`), Save writes the block into keymap.txt, focus back in the editor (ADR 0956), the imported `jk` leaves insert mode at once |
| `learn-elixir` | N-01 | New Project → Learn Elixir in an untrusted empty folder; the project opens trusted with README.md and exercise 1; the TESTS strip starts at 0 solved; `?` in TESTS opens Keys for This View, the workspace's keys (TESTS has no keys of its own), not the editor's; Run All Tests fails every exercise; exercise 1 solved in the editor; the strip says 1 solved |
| `editor-groups` | B-08 | Split Right (one buffer, two views, one undo for both), Split Down, Pin Tab, Close Other Tabs keeping the pin, Move Tab to Group Right, a group closing with its last tab, the layout restored after a restart (ADR 0953) |
| `supervision-graph` | E-06 | Graph mode with the app's processes; search lights the match and dims the rest; Enter selects; Escape clears the search and keeps the selection; Up moves it; the Workers only filter. Behaviour only: batch A changes the details pane and the links overlay |
| `readable-output` | O-01 | a 3,000-line Logger flood, a GenServer crash and a deep raise; the console counts the flood; a crash card whose state shows `**masked**` for a secret-named field, never the value; folded frames; Errors Only hides the flood; Raw and back; Pause and Resume; Stop leaves nothing |
| `git-workflow` | C-09b | stage one hunk of two; commit with the journey's generic identity (only that hunk); Amend fills the last message and replaces it; blame shows commits and marks an edited line as not committed (behaviour only, batch A owns the gutter's drawing); Create Branch, Switch Branch; Push to and Pull from a local bare remote; Git Log opens a commit |
| `credo` | C-22 | a save runs Credo on the file, IoInspect in Problems at its line, the status names the result; Apply Suggested Fix and one undo; deleting the line clears the entry; Run Credo over the project ends with no issues |
| `phoenix-view` | C-23 | untrusted: the routes read from the source, the filter, a click on a route opens its action; HEEx F12 on `<.header>` opens `def header`; an undefined component attribute in Problems under Phoenix, gone after undo; the schemas; trusted: Roll Back One… shows the exact command, Cancel runs nothing |
| `go-to-suspect` | O-02 | F4 after a failed test: the card for the FunctionClauseError, certain, both clauses, an Add a clause fix; a missing `end` saved in an IEx run: the "Recompile failed" banner, F4, the Insert `end` fix previewed (file unchanged), Apply, one undo, redo, saved |

Left out, with reasons:
- **DBG-***: other agents own them in this window.
- **Dialyzer**: a PLT for even the small project takes minutes, and no cached PLT exists
  for a fresh data directory. A journey that waits minutes for it would mostly measure the
  host. C-22's gated tests cover it.
- **The Phoenix route exercise of Learn Elixir**: it needs Phoenix compiled in the new
  project. The journey keeps to the eight plain exercises, which need nothing but Elixir.
- **A real migration rollback**: the Hex cache has no `ecto_sql` or `postgrex`, so the
  project cannot run one offline. The journey checks the confirmation and Cancel, which
  need only trust and the Mix context. No Postgres container was needed.
- **Push and pull over the network**: they use a bare repository in the work directory.

Every journey is run at least three times. A flake is fixed at its cause (a wait on the
wrong state), never by a retry or a longer timeout.

## Consequences
- `cargo xtask journeys` runs 13 journeys plus redaction. The results are in
  `docs/testing/journeys-and-soak.md`.
- Bugs found: ADRs 0952, 0953, 0956 and 0957. Harness flakes fixed: ADRs 0958 and 0959.
  The open findings are in the progress entry.
- Run Tests in the first 1–2 s after a trusted open only shows "Preparing the IDE's ExUnit
  formatter" and drops the request (open). The journeys wait for the probe's
  `tests_blocked` to clear before they run tests.

## How to overrule
Drop names from `alpha::NAMES`.
