# 0728 — Kill Process: dev runs of trusted projects, confirmed, through the run's own evaluate path

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for E-06, under spec §13.0 · **Tickets:** E-06 · **Related:** C-20 (ADRs 0640, 0647), G9

## Context
"Context menu: copy PID, Kill process (dev + trusted only, confirmation)." Kill is the
graph's only write. "Use an existing helper/runtime capability if one exists, else add
one method in my range; never kill a process outside the app's own VM."

## Decision
- **No new helper method.** C-20's evaluate (`RuntimeClient::evaluate`, trusted
  projects only through the trust token) already runs code in the run's VM. Kill
  evaluates
  `pid = :c.pid(0, ID, SERIAL); if Process.alive?(pid), do: Process.exit(pid, :kill), else: false`
  and releases the kept result. `:c.pid(0, …)` names a process of the local node only,
  so the expression can only reach the run's own VM, the one the helper is in.
  The helper method range 0x03A0–0x03AF and events 0x04A0–0x04AF stay unused.
- **When it is offered** (otherwise the menu item is disabled and says why):
  - the folder is trusted (the workspace passes the trust token; G9);
  - the run is a dev run: started with Run or Run in IEx (not Run Plain), the project's
    own command in `MIX_ENV=dev` (the `not_dev` check of ADR 0647);
  - the node is a running worker or supervisor with a PID;
  - it is not part of OTP or Elixir (kernel, stdlib, elixir, logger, iex, mix, …), whose
    processes can stop the VM.
- **Confirmation.** A dialog names the process, its PID and its supervisor, and says
  what happens ("its supervisor restarts it if its restart setting says so") and that
  its state is lost. Kill Process is the danger button; Cancel is the default.
- **After.** A notice says whether it was killed or had already exited; the tree
  refreshes 150 ms later, so the restart flashes (ADR 0729). The graph remembers the
  kill so the node's exit reason says "killed from Iridis (:kill)".

## Alternatives considered
- **A dedicated KILL helper method.** One more method to secure and test, for what the
  evaluate path already does under the same trust rule.
- **`Process.exit(pid, :shutdown)`.** A process that traps exits ignores it, and a
  supervised `GenServer` would run `terminate/2`: not the crash people want to watch.
  `:kill` is what Observer's "Kill process" sends.
- **Allowing it in any run.** A production-like run (`MIX_ENV=prod`, a release) is
  exactly where an accidental kill hurts.
