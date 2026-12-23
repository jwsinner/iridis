# 0648 — Evaluation runs in the buffer's env (file, module, line, directives from the unsaved text) in a keeper process; results are kept, paged lazily and released

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** DBG-05 (`iridis_dbg_eval`), DBG-04 (variable paging), ADRs 0640, 0645, 0646

## Context
An expression selected inside `ShopWeb.ProductController` means `Catalog.list_products()`
through that module's `alias Shop.Catalog`. The result must be lazy and expandable
without copying a large term to the IDE. And a bad expression must not hang or crash the
app.

## Research
- **DBG-05's `iridis_dbg_eval:eval/3`:**
  - builds an env with `Code.env_for_eval` and replays the module's `alias`, `import`
    and `require` directives up to the line;
  - evaluates in a process of its own with a deadline;
  - masks values whose keys look secret;
  - but reads the directives from the file on disk.
- **An unsaved buffer** (where people try things) has directives the disk doesn't. The
  buffer's text is at hand in the IDE.
- **DBG-04's variable paging** (`iridis_dbg_vars:select/3`, `TermView`) bounds a page of
  any term and paths into it, with masking.
- **Copying a whole value** to the host is unbounded: a `list_products()` of a real
  catalog could be megabytes.

## Decision
1. **EVAL carries the source and the env's facts:**
   - the file, the module at the line (from the IDE's index), and the line;
   - the buffer's text when it is unsaved (≤ 4 MiB, ADR 0640's limits);
   - `iridis_dbg_eval:env/4` reads the directives from that text, not the disk.
2. **It evaluates in a keeper process**, not in the request worker:
   - The deadline is 5 s by default (60 s at most). On the host the request times out at
     10 s.
   - A raise, throw or exit comes back as a typed error (Syntax, Compile, Error, Throw,
     Exit, Timeout, Crashed, NoElixir) with its message, and the line and column for
     syntax errors.
   - The keeper monitors the connection and ends with it.
3. **The keeper keeps the value.**
   - The answer is the value's first bounded, masked page plus a handle.
   - EVAL_VALUE pages paths into it, and the card's rows expand through it.
   - At most 32 keepers per connection; the oldest stops beyond that.
4. **Release.** EVAL_RELEASE frees a value when its card closes or a new evaluation
   replaces it. In-flight evaluations are cancelled the same way.
5. **Secrets.** Values whose keys look secret are masked as `*****` through the same
   predicate as the debugger, and the card shows a "masked" badge.

## Alternatives considered
- **Evaluate in the request worker.** Rejected: CANCEL and the connection kill workers,
  and with them the value; and a long evaluation would hold a worker slot.
- **Send the whole value** and page on the host. Rejected: unbounded traffic and memory
  for a value the user may never expand.
- **Directives from disk** (as DBG-05). Rejected for C-20: an alias added in the
  unsaved buffer would not resolve, which reads as a bug.
- **Bind the selection's free variables** from the debugger's frame. Out of scope: that is
  the debugger's evaluate (DBG-05), with a frame.

## Consequences
- `self()` in an evaluated expression is the keeper, not a request process; the process
  dictionary is the keeper's.
- Measured cost: ADR 0645.
