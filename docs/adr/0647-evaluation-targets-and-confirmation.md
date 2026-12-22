# 0647 — Evaluation targets: the running app, the IEx session or the scratch VM, picked automatically; a confirmation once per VM that is not the dev VM

**Status:** accepted
**Date:** 2026-12-22 · **Decided by:** implementing agent for C-20, under spec §13.0 · **Tickets:** C-20 · **Related:** ADRs 0500 (the macro viewer's scratch VM), 0641, 0646

## Context
The ticket asks for a target picker (running app, IEx session, or scratch VM), and for a
confirmation before the first evaluation on a node that isn't the user's dev VM.

## Research
- **What runs.** The runtime service runs at most one VM with the helper attached:
  a Run (`mix phx.server` or `mix run`) or Run in IEx (`iex -S mix`). C-18's macro
  viewer already boots a scratch VM with the project's code and no application,
  through the same helper.
- **What "not the dev VM" means here.**
  - The IDE starts every VM itself; it never attaches to an arbitrary remote node.
  - What can differ from a dev VM is the environment: `MIX_ENV=prod` or `test` in the run
    spec or the inherited environment, or a custom run configuration (another command,
    maybe a release, maybe pointing at real data).
- **How others ask.**
  - IntelliJ's database console marks production data sources and asks before running
    a query on one.
  - The Phoenix LiveDashboard warns about prod with a banner.
  - Asking on every evaluation trains users to click through.

## Decision
1. **Targets**: App (a Run), IEx (a Run in IEx), and Scratch (the macro viewer's
   scratch VM).
   - **Automatic** (the default) picks the attached app or IEx VM, else the scratch VM.
   - "Evaluate: Choose Target…" (the palette, or the card's target chip) lists
     Automatic and the three targets. Each shows its node name or why it is unavailable
     ("Not running: start it with Run", "Starting: the helper has not attached yet").
   - A chosen target sticks for the window's session; Automatic is the way back.
2. **The scratch VM is shared** with the macro viewer. Evaluate Selection "holds" it, so
   it boots and stays without the viewer's panel open. Evaluations wait for it to be
   ready, with "Starting…" on the card. It has the project's code but no application
   (no Repo, no endpoint), which the target's description says.
3. **Trace Calls targets only App or IEx.** Tracing the scratch VM would trace nothing.
4. **Confirmation.**
   - A VM needs confirming when its `MIX_ENV` is set and is not `dev` (from the run
     spec, else the IDE's environment), or when a custom run configuration started it.
   - The dialog, "Evaluate in this VM?", names the reason, the target and its node. It
     has Evaluate and Cancel.
   - Confirming covers that VM: (kind, VM serial). A restarted VM asks again.

## Alternatives considered
- **Ask before the first evaluation on every VM.** Rejected: the dev VM is the common
  case, and a prompt there teaches dismissal before the prompt that matters.
- **Detect "prod" from the node name or the host.** Rejected: the IDE starts the VMs
  itself, and its `MIX_ENV` and run configuration are the facts it has.
- **A scratch VM of its own for evaluation.** Rejected: one more BEAM VM, with its memory
  and boot time, when the macro viewer's is already there for the same project.
- **Always the scratch VM unless chosen.** Rejected: the acceptance case evaluates against
  the running app's state (`Shop.Catalog`'s Agent), which only the app has.

## Consequences
- With nothing running, Evaluate Selection starts the scratch VM (trusted folders only,
  ADR 0641).
