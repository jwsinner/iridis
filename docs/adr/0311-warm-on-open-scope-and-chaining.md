# 0311 — Warm on open: what it runs, when `deps.get` is needed, one step at a time

**Status:** accepted (implementing agent; lead reviews)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-08/C-13, under spec §13.0 · **Tickets:** C-08

## Context
T5 allows exactly one kind of compile the user did not ask for: the opt-in warm-on-open.
C-08: "for a trusted project, start `deps.get` (if needed) and a background dev compile as
soon as the project opens, at reduced priority, so the first run doesn't wait"; disabled by
default; never on untrusted projects. C-05 already gives `Origin::WarmOnOpen` (lowered,
not counted in `compile.redundant`). Left open: which environments, how "if needed" is
decided, how the steps are sequenced, when a step is skipped, and the API shape.

## Research
- **What a first run needs.** `mix run`, `mix phx.server` and `iex -S mix` compile into
  `_build/dev`; `mix test` into `_build/test` (`preferred_envs`). Each environment compiles
  its dependencies again into its own build directory: on the committed Phoenix fixture a
  cold `MIX_ENV=test mix compile` after a full dev compile took 8.4 s, the same as the dev
  compile (8.2 s) — nothing is shared. So warming dev does nothing for a first `mix test`
  (measured in `docs/perf/c-08-c-13.md`, "first run = test").
- **"If needed" without Mix.** `mix deps.get` "gets all out of date dependencies, i.e.
  dependencies that are not available or have an invalid lock", for every environment
  (Mix docs). Running it to find out costs a VM boot (≈0.4–0.6 s here) and may contact the
  Hex registry. Files answer it: `mix.lock` (ide-mixlock, text only), `deps/<app>/` and
  Hex's `deps/<app>/hex_metadata.config` (`{<<"version">>,<<"1.8.19">>}.`, checked on
  the fixture's 40 deps). Lock entries carry their own deps, so the entries the
  declarations reach can be walked without evaluating anything.
- **Expert** may run `deps.get` itself (`autoFetchDependencies`, ADR 0082). Two `deps.get`
  in one project are serialized by Mix's deps lock (ADR 0170 research); the second finds
  nothing to do.
- **Parallel envs.** The Elixir compiler already uses every core (user 43.7 s for 8.2 s
  real on 16 cores), so compiling dev and test at once gives the user's dev run nothing
  sooner and makes it later.

## Alternatives

### D1. Environments

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Setting `envs`, default `["dev"]`; `"test"` can be added; compiled in order** | dev (the ticket's "dev compile") first; test only when the user asks for it, since it doubles the background CPU | One list in settings | "Warming up (dev, then test)" | — |
| B. dev and test always | First test run also warm | — | — | Doubles background CPU for everyone who enabled it |
| C. The env of the last run (from the session) | Best guess | Needs session history that P-03 does not keep yet | — | Wrong on the first open |

### D2. "deps.get if needed"

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Static check: lock missing, a declared non-path dep unlocked, a reached lock entry without `deps/<app>`, or a Hex version different from `hex_metadata.config`** | < 1 ms of file reads (perf report); no VM, no network when nothing is missing | `deps_check` returns the reason, shown in the run dock | "Fetching dependencies (phoenix not fetched)" | A stale unused lock entry with a missing directory is reported as missing only if a declaration reaches it |
| B. Always `mix deps.get` | 0.4–0.6 s VM boot plus possible registry traffic on every open | — | A job row on every open | Network on every open |
| C. `mix deps` status (one VM) | 0.4 s | Authoritative | — | Still a VM per open |

### D3. Sequencing

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. One background thread submits one step, waits for it, then the next; a failure or cancel stops the chain** | The warm-up never competes with itself; dev is ready before test starts | `WarmRun` with `report`, `cancel`, `wait`; drop cancels | One "warming" row at a time | One thread per open project while it runs |
| B. Submit every step at once | dev and test compile in parallel (no faster, D1 research); `deps.get` and the compile queue on one root but the test-env compile would start before deps exist | — | Several rows | Test compile fails when deps are missing |

### D4. Skipping

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. At its turn a compile step is skipped if a user job compiling that env is queued/running, or one succeeded since the warm-up started; `deps.get` is re-checked** | No compile the user already has | Reasons are data (`SkipReason`) | — | — |
| B. Never skip | A no-op compile (≈0.4 s at low priority) | — | Extra row | — |

## Decision
D1 A, D2 A, D3 A, D4 A. API: `ide_mix::warm::{WarmSettings, deps_check, plan, start,
WarmRun, WarmReport, Step, StepResult, SkipReason}`. `start` takes the `TrustedProject`
(only `TrustStore` issues one, ADR 0131), returns `None` without spawning when disabled,
when there is nothing to do, or when the token is revoked or does not cover the root.
Every step is a queue job with `Origin::WarmOnOpen` and the probe's `build_path` when the
env matches.

## Reasoning
1. **Performance.** Files decide `deps.get` in under a millisecond; the user's own dev
   compile is never duplicated; the chain keeps one compile at a time, so the dev result
   arrives as early as possible.
2. **Developer experience.** One call at open, one handle to drop at close; every
   decision (skipped, why `deps.get` ran) is in the report.
3. **UI polish.** The run dock shows one "warming up" job with its reason, never a burst.

## Consequences
- The GUI calls `warm::start` after the trusted toolchain resolves and keeps the `WarmRun`
  with the project; checklist in `crates/ide-mix/README.md`.
- Follow-up (ide-lsp/ide-ui, not this lane): with warm-on-open's `fetch_deps` on, Expert's
  own `autoFetchDependencies` is redundant; Mix serializes the two, so it is a cleanup, not
  a correctness issue.
- `envs` is a plain list: a later ticket can feed it from the session's last run (D1 C).

## How to overrule
Default `["dev", "test"]`: change `WarmSettings::default`. Always run `deps.get`: make
`deps_check` return a constant reason. Parallel steps: submit all steps in `start`.
