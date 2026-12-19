# 0485 — New Project: run the shown command on Create, open the project trusted, fetch deps through the job queue

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-16, under spec §13.0 · **Tickets:** C-16

## Context
G9: an untrusted folder runs nothing, and running is always the user's explicit action.
The new project is code the user just chose to create, so asking "Trust this folder?"
(the ADR 0455 modal) right after Create would be noise. Fetching dependencies is a network
job like any other.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Open untrusted; the user trusts it in the modal | — | An extra decision about code they just made | A modal after Create |
| **B. Create is the consent: record trust for the new folder, then open it** | One trust-store write on a worker | Straight into a working project | No modal |
| C. Run deps.get inside the generator (`--install`) | Same work | Output only in the wizard; no job-queue cancel | — |

## Decision
- The command shown is the argv that runs (`MixCommand::display` quotes the same `args`);
  the gated tests assert the plan's display string and the arguments the (stand-in)
  generator received.
- The generator runs with no project (`Request::no_project()` toolchain), stdin closed,
  `MIX_EXS` removed, in the staging folder (ADR 0486), under ide-proc's supervisor; output
  streams to Output.
- After the move, the workspace records trust for the new folder's canonical path on a
  worker, waits for it, then opens the folder. `open_folder` reads the token from the store,
  so the trust modal is never requested (verified: log "folder is trusted", status bar
  "Trusted", no dialog). If the trust write fails, the folder opens restricted and the
  ADR 0455 modal asks, which is the safe fallback.
- When the plan has dependencies to fetch, `mix deps.get` runs in the new project as a
  `JobKind::DepsGet` job once its toolchain is resolved (the Run dock shows it, with Cancel).

## Consequences
Trust is granted only to the folder the wizard created, never to its parent.
