# 0601 — Message-scoped breakpoints: patterns, the watcher, and DBG-05's options

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-07, under spec §13.0 · **Tickets:** DBG-07 · **Related:** ADRs 0574, 0600, 0603

## Context
"Stop in this GenServer while it handles this message" is the BEAM's most useful scope.
A line in `Cart.add/2` runs for every caller, and the user wants the one handling
`{:add, "b"}`. The message is not a frame variable at the line: it is the first argument
of the callback that is running, which can be several frames up or gone after a tail
call. Patterns come from the host as Elixir text, and the helper must not make atoms
from them.

## Decision
- **Patterns** (`ide-debug::pattern`) cover a subset of Elixir patterns:
  - `_` and variables;
  - atoms, aliases, integers, and strings without interpolation;
  - tuples, lists with `| tail` and keyword items;
  - maps with literal keys, and structs (other fields ignored).

  Pins, binary patterns, floats, charlists and guards are refused with a message the
  breakpoint editor shows. There are at most 1,024 bytes, 16 levels and 256 nodes. The
  host parses the pattern and sends a small spec (`{tuple, [...]}`, `{atom, Text}`, …)
  plus its source. The helper matches atoms by text.
- **The watcher knows which message is being handled.** It traces `call` with `arity` on
  the target's callback module's `handle_call/3`, `handle_cast/2` and `handle_info/2`. A
  match spec sends only the first argument (the message, never the state).
  - At a hit in scope, the agent asks it for the message: `trace:delivered/2` first, so
    the last trace message has arrived, then at most 250 ms.
  - Its own trace session (ADR 0603) keeps the user's `:dbg` untouched.
- **Agents too.** An Elixir Agent replaces `'$initial_call'` with its start function's,
  so its callback module (`Elixir.Agent.Server`) is recognised by a `gen_server` frame on
  its stack. A breakpoint on `Agent.get(Store, &Map.get(&1, k))` scoped to the Agent
  handling `{:get, _}` stops the Agent running the closure, not the caller that passes
  the same line first (the gated test checks this).
- **Targets** are a local pid, or `{name, Text}` resolved at each hit by text. A name
  re-registered by a restarted GenServer keeps working.
- **Built on DBG-05's options.** `set_breakpoint_with(file, line, module, scope,
  options)` carries the scope with the condition, log message and hit count. One encoder
  writes the `scope` parameter for BREAKPOINT_SET with or without options. The model
  refuses a pattern that does not parse before anything is sent. The engine filters by
  scope before conditions and hit counts, so a hit outside the scope is not counted: with
  `Exactly 1`, only the first matching message stops (the gated test checks this).
- **In the editor**, the breakpoint editor has a "Stop In" section: Any Process, This
  Process (the one selected in the Debug view), Named, and Handling (a GenServer by name
  or the selected process, plus the pattern). Choices the engine lacks are disabled with a
  tooltip (ADR 0550). The gutter tooltip says the scope in words ("while Shop.Cart
  handles {:add, _}").

## Alternatives
- **Read the message from the stack at the hit** (`peek_stack_frame_slot` of the
  callback's frame). Rejected: the frame is often gone (tail calls into the user's
  module) or holds the message in a register already reused. It would be right only some
  of the time.
- **A condition (`msg == {:add, "b"}`).** Rejected: the variable is not in scope at the
  line, conditions need trust (they run code), and they cost a process per hit.
- **Erlang match specs written by the user.** Rejected: users write Elixir.
- **A separate "message breakpoint" path beside DBG-05's options.** Rejected at the
  merge: two encoders and two editors for one breakpoint.

## Consequences
- A message-scoped breakpoint costs one trace message per callback call of its target
  while it is set, and nothing for other processes.
- `ScopeKind::{Any, Process, Name, Message}` in `debug_ui::scope` turns the editor's
  fields into a `Scope`, with unit tests.
