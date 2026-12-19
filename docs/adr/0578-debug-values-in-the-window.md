# 0578 — Evaluation, watches and breakpoint options in DBG-10's window

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-05, under spec §13.0 · **Tickets:** DBG-05, DBG-10 · **Related:** ADRs 0550, 0552, 0573, 0574, 0576

## Context
DBG-10 merged the Debug panel, the gutter and the breakpoint editor first. It left empty
states where DBG-05's data goes: the console line under the tabs, the Watches tab, and the
editor's Condition, Log Message and Hit Count fields. The lead asked DBG-05 to fill them,
not to add a parallel UI. Two gaps had to be closed on the way:
- the IDE starts its debug session with the first breakpoint, often before the folder is
  trusted, but `SessionConfig::trust` was fixed at start;
- log point messages had nowhere to show.

## Decision
- **Trust follows the folder.** `DebugSession::set_trust` (a `Command::SetTrust`) hands a
  running session a grant or `None`. A grant reaching an attached engine sends DEBUG_OPTIONS
  `evaluate => true` at once. A revoke sends `false`, before anything else, as before. The
  workspace calls `DebugService::set_trust` when a folder opens, when it is trusted and
  when its trust is revoked, using the trust store's grant for the root.
- **The console is a transcript, in a Console tab.** It holds the user's evaluations,
  each with the process and frame it ran in when that is not the selected process's top
  frame, and every log point message, newest last. 500 entries are kept.
  - It is a seventh tab after Watches. The strip scrolls sideways in a narrow column.
  - It was first a fixed-height list above the evaluate line. Under Xvfb, at 1440×900, the
    dock was too short for it: the Watches rows and the field fought for the same few
    rows.
  - Rows are one line in a `uniform_list`. The tooltip shows the whole value or error and
    the time spent in the VM. An evaluation keeps its answer after its process resumes.
  - The evaluate line stays under every tab, as DBG-10 drew it. On Enter it evaluates in
    the selected frame and shows the Console tab, as VS Code's debug console does. When it
    cannot evaluate, the line says why: not debugging, an older engine, an untrusted
    folder, or evaluation still turning on.
- **Watches tab.** Each watch is shown as `expr = value` for the selected process at
  its stop, or why there is none. A remove button appears on hover. A field at the
  bottom adds a watch on Enter.
- **Breakpoint editor.** The three fields are real inputs, prefilled from the
  breakpoint, with three hit modes: From hit, Only hit and Every. Enter or Done applies
  them. A line without a breakpoint gets one set with the options. The engine's latest
  condition or log error is shown in red. A field the engine or the folder's trust does
  not allow is disabled, with a tooltip saying why (ADR 0550). Hit counts are not code,
  so they work in untrusted folders.
- **Variables.** A macro's own (hygienic) variable gets a "from Macro" badge and a
  tooltip saying it is not the user's variable of that name. A rebound name's "↻N" badge
  lists its earlier values in the tooltip, newest first (ADR 0575's history). The call
  stack labels a frame that a macro defined as `generated`, and its tooltip names the
  macro and the line of its call.
- **Gutter.** Three new marks, armed or not yet sent:
  - conditional: a dot with `=` cut out;
  - log point: a diamond;
  - failed options: a dot with `!` cut out, in the warning colour.

  The tooltip adds the options, the hit counter and the latest error. The Breakpoints tab
  rows show the options, the error and a "N logged" badge. A stop caused by a failed
  condition posts a notice with the error.

## Consequences
- The UI does no work on the hot path. It runs one pass over the transcript's pending
  entries per snapshot, plus the new log lines, counted by `stats.logs`.
- Values in the console and in watches are single-line previews with a tooltip. Paging
  into them through `fetch_value` (`Children::Remote` in the variable tree) is left for a
  follow-up. The host API and the engine already serve it.
- Moved breakpoints keep the moved glyph even when they have options. The tooltip still
  lists the options.
