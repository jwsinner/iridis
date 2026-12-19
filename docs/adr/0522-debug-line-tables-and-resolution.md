# 0522 — Line tables built at set time; entries chosen by frame size; breakpoints resolved within the innermost holding function

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for DBG-02, under spec §13.0 (lead agent reviews) · **Tickets:** DBG-02, DBG-05, DBG-06

## Context
ADR 0492 fixed the exact `{F, A, Line}` table (debug info zipped with the disassembly) and
next-breakable-line resolution. Building DBG-02 on the `phoenix` fixture showed three more
facts:
- One function can have two entries for the same line (a comprehension's fun body and our
  inserted fun-entry line), with different frame sizes and registers.
- Phoenix components with `attr`s compile `def header(assigns)` to a one-line wrapper
  `header/1` plus `header (overridable 1)/1` at the same lines. The innermost function
  holding the `def` line is the wrapper, which has nothing after it.
- Code a macro brings with `location: :keep` carries another file's lines.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Build the table when the module is instrumented; pick among same-line entries by Y-slot count and saved X registers; resolve through holding functions innermost first, skipping wrappers with no later line; ignore annotations with a `file`** | 0.5–1.6 ms per module at set time; no cold first stop | Breakpoints on `def` lines of components work | Variables exact where the VM's frame tells | A same-line entry pair with equal sizes is still ambiguous (marked approximate) |
| B. Build lazily at the first stop (spike) | 6.5–8.1 ms cold first stop | — | First stop visibly slower | — |
| C. Only the first entry per line | — | Wrong registers in comprehension funs | Wrong values | — |

## Decision
**A.** `iridis_dbg_table`:
- `build/2` after loading; the OTP 29 shape is the only adapter so far (`entries/2`).
- `lookup/4` chooses the entry whose `frame_size` equals the frame's Y slots and whose X
  registers exist; several matches are marked `approximate`.
- `resolve/3`: a breakable line is `verified`; otherwise `moved` to the next breakable line
  of the innermost holding function or its lifted funs, trying the next holding function
  when that one has none; otherwise `unverified` (`not_in_function`,
  `no_code_at_or_after_line`).
- Capture funs (`fun(_1, …, _K)` in the Elixir forms) are found by line, so `_N` shows as
  `&N` only there.
- Parent functions of lifted funs (`-f/1-fun-0-`) are matched by text: the helper never
  makes or looks up atoms from strings.

## Consequences
- In the gated test all 55 first-`def` lines of the fixture's 11 project modules resolve.
- DBG-06 adds pipeline stages and clause heads to the same table.
