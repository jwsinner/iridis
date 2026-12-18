# 0312 — Dependency fetch: one transaction from snapshot to outcome, through the job queue; tested against a local Hex repository

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08/C-13, under spec §13.0 · **Tickets:** C-13 (G14, G15)

## Context
W12 step 7: confirm and fetch through the project's Mix (trusted only); show resolver output,
exit status and the actual `mix.lock` diff; on success refresh the project model and Expert
and make the installed source navigable; compiling is separate. Step 8: snapshot `mix.exs`
and `mix.lock` (bytes and hash) before step 7, offer to restore on failure or cancel (ADR
0313 decides when), list `deps/`/`_build/` artifacts without removing them. C-12 gives the
plan (`EditPlan`, byte-identical preview, `apply_to_disk` returning `(len, hash)`) and the
command (`mix_command`: `deps.get` in the Mix root). C-05 gives the queue. The tests must run
real Mix without reaching hex.pm.

## Research
- **What the user's edit looks like on disk.** A closed `mix.exs`: `apply_to_disk` writes it
  and returns the stamp of the bytes written (BOM kept). An open one: the editor applies the
  edits as one undo group and saves; the bytes written can differ from `plan.new_text`
  (BOM, line endings chosen by ide-doc's save), so only the saver knows the stamp.
- **When Mix touches the lock.** Against a local repository (below): a resolution failure
  leaves `mix.lock` byte-identical; a fetch cancelled while a tarball is still downloading
  left it unchanged in 3/3 runs (Mix writes it after the downloads), and left Hex's
  staging directory `deps/.<app>.hex-staging`.
- **Queue position.** A fetch can queue behind a user job on the same build root. Whatever
  changes the lock in that window (a `git checkout`, the user's terminal) is not Mix's, so
  the transaction needs the file stamps at the moment Mix starts, not at submit time. The
  queue starts jobs under its own lock, synchronously, so a callback there is exact.
- **A local Hex repository.** Hex 2.8 ships `mix hex.registry build` (signs `names`,
  `versions`, `packages/*` with a private key) and `:mix_hex_tarball.create/2`; `mix
  hex.repo set hexpm --url … --public-key …` in a private `HEX_HOME` points the default repo
  at it. A std-only HTTP server on 127.0.0.1 serves the files; a stall switch holds chosen
  requests so a test can cancel or edit mid-download. Building the repository: ≈0.5 s;
  `deps.get` of two packages: ≈0.5 s. `HEX_BUILDS_URL`/`HEX_API_URL` point at the same
  server so update checks never leave the machine.

## Alternatives

### D1. API shape

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `DepTransaction::begin` (snapshot) → `apply(plan)` or `edited(stamp)` → `fetch(queue, token, toolchain, cmd, env)` → `FetchJob::{wait, finish(record), cancel}` → `FetchOutcome::{Resolved, Failed, Cancelled}` with a `Rollback`** | Snapshot is two reads and two directory listings (perf report); nothing polls | The order W12 prescribes is the only order the types allow (`fetch` before an edit is `NotApplied`) | Every state the panel shows is data: output, exit, lock diff, installed, offer | — |
| B. A single blocking `add_dependency(plan, …)` | Same | Can't use the open editor's undo group; hides the queue | No progress | — |
| C. Snapshot inside `fetch` | Same | Snapshot after the edit: W12 says before | — | Rollback could not restore the pre-edit text |

### D2. How Mix is run

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `JobQueue::submit` as a user job (`JobKind::DepsGet`), with a `StartHook` stamping both files under the queue's lock right before the spawn** | No extra process; queue ordering per build root; Mix-lock waits visible | ide-mix's API grows one optional callback (`JobRequest::before_start`) | Shows in the run dock like any job ("Queued", "Waiting for Mix") | Hook runs with the queue lock held: documented as "a stat or a small read, never call the queue" |
| B. `reserve` + spawn here | Same | Re-implements output capture, lock-wait parsing, cancel | — | Two code paths for one job kind |
| C. Stamp on `JobEvent::Started` | Same | — | — | Racy: the event arrives after the spawn |

### D3. Test repository

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Generated packages + `mix hex.registry build` + local HTTP server, per test** | ≈1 s setup per test | Real Mix and Hex, offline, deterministic; stalls for cancel tests | — | Needs Hex installed for the toolchain (the gated tests say so when it is not) |
| B. `HEX_OFFLINE=1` with a seeded cache | Fast | Needs signed registry cache files from hex.pm | — | Couples tests to Hex's cache format |
| C. Recorded hex.pm traffic | — | Signatures and URLs from hex.pm | — | Network-shaped, brittle |

## Decision
D1 A, D2 A, D3 A. Untrusted: `fetch` needs the `TrustedProject`; a revoked one is refused by
the queue before anything is queued (tested: spawn count unchanged). Success: `Resolved {
record, output, lock: LockChange { before, after, added, removed, changed }, installed }`;
the GUI then re-probes, refreshes Expert and opens docs for the locked version.

## Reasoning
1. **Performance.** Reuses the one queue; no polling; the snapshot is a few hundred
   microseconds of I/O.
2. **Developer experience.** The W12 order is enforced by types; the tests use real Mix
   against a real (local) Hex repository and need no network.
3. **UI polish.** Output, exit status, lock diff, installed source and the rollback offer
   are all ready-made data for the panel.

## Consequences
- `ide_mix::jobs::JobRequest::before_start` / `StartHook` is new public API (additive).
- `crates/ide-hex/tests/fetch.rs` (gated) covers G14 and G15 at the core level;
  `tests/support/{fake_hex.exs,hex_server.rs}` is reusable by C-11's GUI tests.
- GUI checklist in `crates/ide-hex/README.md`.

## How to overrule
Snapshot elsewhere: move `begin`'s reads; the attribution rules (ADR 0313) still need the
start stamp. Run through `reserve`: replace `fetch`'s submit, keep the hook's work at grant.
