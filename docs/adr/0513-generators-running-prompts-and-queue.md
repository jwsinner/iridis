# 0513 — Generators: run through the job queue in the scratch's own lane; answer prompts; untrusted runs nothing

**Status:** accepted  
**Date:** 2026-12-19 · **Decided by:** implementing agent for C-17, under spec §13.0 · **Tickets:** C-17

## Context
A generator is project code (G9). It may ask questions on stdin
(`phx.gen.live` into an existing context: "Would you like to proceed? [Yn]"; `phx.gen.auth`:
"Do you want to create a LiveView based authentication system? [Yn]"; Igniter: confirm
changes). The project may have `mix phx.server` or a compile running.

## Alternatives
| Option | 1. Performance | 2. Developer experience | 3. UI polish |
|---|---|---|---|
| A. Spawn Mix directly | — | Bypasses trust and the job queue's cancel/revoke | — |
| B. Through the queue in the project's lane | Waits behind `phx.server`/compiles of the project | — | — |
| **C. Through the queue (C-05), lane keyed on the scratch build directory; flags avoid known prompts; others are shown and answered** | Starts at once; never contends for the project's `_build` | Same trust, cancel and revoke as every job | A prompt card with Yes/No |

## Decision
- `generators::preview` refuses unless the token covers the project and the toolchain is
  trusted for it (`PreviewError::Untrusted`); the UI asks for trust first. A test checks
  that an untrusted project spawns nothing (the fake `mix` records any call).
- The job is reserved with `build_path(<scratch>/_build)`, so it has its own lane; the
  workspace never waits for it on the UI thread.
- Environment: `MIX_ENV=dev`; `MIX_BUILD_PATH`, `MIX_BUILD_ROOT`, `MIX_DEPS_PATH`, `MIX_EXS`
  removed so the scratch is used; stdin piped.
- Known prompts are avoided by flags (ADR 0511). For the rest, a partial line followed by
  300 ms of silence is a prompt: the view shows it with Yes, No and a text answer, sent as a
  line on stdin (`Control::answer`).
- Cancel (or trust revoked) stops the process tree at once; output is drained, the queue
  reservation finished, and the scratch is left for the next preview to bring up to date.
- Output lines show the project's path, not the scratch's (`Scratch::display_line`).

## Consequences
Previews of the same project are serialised by the scratch lock, not by the queue.
