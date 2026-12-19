# 0533 — Breakpoints are stored by file and line, mapped to modules by the workspace index, and checked against the VM's source link

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-03, under spec §13.0 · **Tickets:** DBG-03 · **Related:** ADRs 0295 (E-04), 0492, 0522

## Context
The user sets breakpoints on editor lines. The engine wants a module and a line. DBG-03:
"breakpoint store keyed by file+line, mapped to modules through the workspace index and
E-04's source link".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Store keyed by (file, line); the module comes from `ide-index` module spans (`locate::module_at_line`, innermost module, nesting and `defimpl` resolved); after the first armed resolution of each module per link, one SOURCE request (E-04) checks that the VM compiled that module from this file** | No VM round trip to set; one SOURCE per module per link | Works before the VM runs; re-arms on any connection | Wrong-file and stale-code cases are visible on the breakpoint | Index and VM can disagree (handled by the check) |
| B. Ask the VM which module a file compiles to | Round trip per set | Needs a running VM | — | Not possible before attach |
| C. Store keyed by (module, line) | — | The editor would need the module for every gutter click | Breakpoints vanish when a module is renamed | — |

## Decision
**A.**
- `Command::SetBreakpoint { file, line, module, scope }`. The caller passes the module
  from `ide_debug::locate::module_at_line(src, symbols, line)`, which gives the VM name
  (`Elixir.Shop.Catalog`, `Elixir.Proto.Type` for `defimpl`). A second set at the same
  file and line re-scopes the breakpoint, and a set with a different module moves it.
- Scopes: any process, a process (`ProcId`), or a registered name.
- Resolution (`Status::Verified/Moved/Unverified/Pending/Unresolved`, line, reason) comes
  from the SET answer or BREAKPOINT_RESOLVED, whichever is newer by sequence number.
- `SourceCheck`: `Matches(differences)` (E-04's `Difference`s: file changed after the
  compile, the VM runs other code…), `OtherFile(path)` (the index's module is not the
  VM's), `Unknown`. The path is compared after canonicalising both sides, relative to the
  project root.
- **Engine fix (found by the phoenix test).** Instrumented code was compiled without the
  disk beam's compile-info `source`, so SOURCE said `Unknown` for every armed module.
  `iridis_dbg_compile` now passes `{source, Path}`, so the link survives instrumentation.
- SOURCE's `code:module_status/1` reports every instrumented module as `modified`, because
  the loaded code is not the disk beam. The check therefore drops `VmRunsOlderCode`. Real
  staleness is the engine's to report (`stale_beam`, MODULES_CHANGED; ADR 0523).

## Reasoning
1. **Performance.** Setting a breakpoint costs the IDE nothing on the UI thread; the
   module lookup is a scan of the file's few module spans.
2. **Developer experience.** Breakpoints survive restarts and reconnects (ADR 0534).
3. **UI polish.** DBG-11 can show "this line runs older code" from `SourceCheck`.

## How to overrule
Key the store by module; the model's `breakpoint_ids(module, line)` already exists for the
engine side.
