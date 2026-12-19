# 0471 — Saving restarts nothing; "Recompile in IEx" types `recompile` only at an empty prompt; Phoenix relies on its code reloader

**Status:** accepted; the lead applied the keybinding at the C-10 merge (2026-12-19).
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-10, under spec §13.0 · **Tickets:** C-10

## Context
C-10 asks for four things:
- saving never restarts a running VM;
- a Recompile action in an IEx session sends `recompile`;
- Phoenix dev servers rely on their code reloader;
- the IDE shows the outcome (ADR 0470).

The questions are what a save triggers by itself, and how to type into a terminal the user
also types into.

## Alternatives

**What a save triggers.**

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Nothing runs, the state records the save (chosen)** | Zero work on save beyond a vector scan | The user decides when IEx reloads; Phoenix reloads on the browser's next request as it always does | The badge says what is pending: "saved · Recompile" (IEx), "saved · next request" (Phoenix) | None |
| B. Auto-`recompile` in IEx on save | Compile on every save, even mid-refactor across files | Surprising: types into the user's REPL and can interrupt evaluation; loads half-finished code | — | Breaks a long-running evaluation |
| C. Restart the run on save | Seconds per save | Loses VM state: the opposite of the ticket | — | Fails acceptance |

**How Recompile reaches IEx.**

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Write `recompile\r` to the PTY only when the cursor's row is an empty `iex(N)>` prompt (chosen)** | One terminal-grid lock to read one row | Never mixes into what the user typed; the notice says why it typed nothing (unsent input, `...(N)>` continuation, busy) | The command shows in the session as if typed, with its `:ok`/`:noop`/`:error` | A custom `IEx` prompt reads as "busy": the action declines, it does not guess |
| B. Always write, prefixed with Ctrl+U/Ctrl+C | — | Destroys the user's line or interrupts evaluation | — | Data loss in the REPL |
| C. Evaluate through the runtime helper (`IEx.Helpers.recompile/0` over distribution) | One RPC | Only for instrumented runs; output goes to the helper, not to the session the user watches | — | Distribution needed for terminal IEx |

## Decision
Save A, Recompile A. In detail:

- **Recompile (command palette "Recompile in IEx", console header button, terminal tab
  button).**
  - **Target:** the session whose button was clicked. From the palette it is the active
    IEx terminal tab when the terminal dock is shown, else the console's IEx session, else
    the first IEx session.
  - **What it checks and sends:** it reads the live row at the cursor
    (`Emu::cursor_line`, new in `ide-term`) and classifies it with
    `ide_mix::reload::prompt_state`. Only `Idle` sends `recompile\r`.
  - **G9:** it is disabled in untrusted folders. The palette entry is greyed and the
    action posts a notice.
- **Which sessions can recompile** (`Reloader::for_command` / `for_config`):
  - `Iex` for `iex -S mix …` (Run in IEx, IEx run configurations, terminal profiles that
    start IEx); `server` when the args contain `phx.server`;
  - `CodeReloader` for `mix phx.server` without IEx;
  - otherwise `None`.

  An `iex -S mix phx.server` session gets both: Recompile works, and the reloader badge
  notes the next request.
- **No restart path anywhere in C-10.** The only VM start is the user's Run, Run in IEx or
  run configuration. The suite counter in ADR 0473 checks it.
- **Keybinding:** none added, because U-01/B-07 own the keymap. Proposed for their table:
  `ctrl-alt-r` / `cmd-alt-r` → `Recompile`, context `Workspace`.

## Consequences
- A config change (`config/*.exs`, `mix.exs`) is classed `SaveKind::Config`. The badge
  stays as for code, and the tooltip adds that configuration changes need a restart:
  neither `recompile` nor the code reloader re-reads boot-time config. Restarting is the
  user's call, and the IDE never does it.
- A run without a reloader (`mix run`, `mix test`) shows "saved · not loaded" on save.
- In-VM compile failures leave IEx without the module (IEx purges it). The detail text
  says the change is not loaded and points at the session's output. It does not claim the
  old code keeps running.
