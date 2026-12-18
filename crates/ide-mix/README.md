# ide-mix

Toolchain resolution, trust store, project probe, application model, job runner and
warm-on-open for Iridis (tickets A-08, C-01, C-02, C-05, C-08). UI-independent: no UI dependency; every process goes through
`ide_proc::Supervisor` (ADR 0011).

| Module | What | Decisions |
|---|---|---|
| `toolchain` | `resolve`: find `elixir`/`mix`/`iex`/`erl`, versions, doctor problems | ADR 0050, 0051 |
| `trust` | `TrustStore`, `TrustedProject` token, `Revocation` | ADR 0130, 0131 |
| `project` | `ProjectModel` (apps, source/test paths, deps), `files::detect` (provisional), `probe::run` (trusted), `reprobe` (triggers, debouncer) | ADR 0132, 0133, 0134 |
| `jobs` | `JobQueue`: one writer per build root, visible queue, "waiting for Mix", job records, Expert's priority while user jobs run, `compile.redundant`; warm-on-open jobs that make way for user jobs (`WarmYield`) | ADR 0170, 0171, 0172, 0310 |
| `run_config` | Run configurations (MX-04): `RunConfigs` TOML per project in app data (secret values never written), `SessionSecrets` (memory only), `command_spec` (needs trust), `job_for`, `BootWatch` | ADR 0414 |
| `warm` | Warm on open: `WarmSettings` (off by default), `deps_check`, `plan`, `start` → `WarmRun` | ADR 0310, 0311 |

**The rule (G9): an untrusted project runs nothing.** Only `TrustStore` issues a
`TrustedProject`; without one, `resolve` reads files only, the resulting `Toolchain` hands
out no commands (`Toolchain::command` is `None`), `probe::run` and `ide_lsp::Session::start`
refuse. `crates/ide-mix/tests/g9.rs` proves it with the audit log, the OS process table and
tripwire executables.

## Opening a project

```rust,no_run
use std::path::Path;
use ide_mix::project::{files, probe::{self, ProbeOptions}};
use ide_mix::{Request, TrustStore, resolve};
use ide_proc::Supervisor;

let sup = Supervisor::new(); // the IDE's one supervisor
let mut store = TrustStore::open_default()?; // on TrustError::Corrupt: TrustStore::recover
let root = Path::new("/home/me/sample_bank");

// Always, trusted or not: files only, ≈ 0.1 ms per mix.exs. Show it at once (provisional).
let provisional = files::detect(root);

match store.get(root) {
    None => {
        // Untrusted: static toolchain facts only (no process). Show the trust banner.
        let toolchain = resolve(&sup, &Request::untrusted(root));
        assert!(toolchain.command(ide_mix::ToolKind::Mix).is_none());
    }
    Some(project) => {
        // Trusted: on a background thread.
        let toolchain = resolve(&sup, &Request::trusted(&project));
        let model = match probe::run(&sup, &project, &toolchain, &ProbeOptions::default()) {
            Ok(probed) => probed,                                  // Origin::Probed
            Err(e) => provisional.clone().into_file_mode(e),       // fallback file mode
        };
        let _ = model;
    }
}
// The user clicked "Trust folder":
let project = store.trust(root, None)?;
// ... and later "Revoke trust":
if let Some(rev) = store.revoke(root)? {
    for run_id in rev.to_stop(&sup.audit()) {
        // Stop the OwnedProcess the IDE holds for `run_id` (OwnedProcess::stop).
        let _ = run_id;
    }
}
# let _ = project;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Running jobs (C-05)

```rust,no_run
use std::sync::Arc;
use std::time::Duration;
use ide_mix::jobs::{JobEvent, JobKind, JobQueue, JobRequest, Origin};
use ide_proc::Supervisor;
# fn demo(project: ide_mix::TrustedProject, toolchain: ide_mix::Toolchain,
#         expert: Arc<dyn ide_mix::jobs::Background>) -> Result<(), ide_mix::jobs::SubmitError> {
let sup = Supervisor::new();             // the IDE's one supervisor
let queue = JobQueue::new(sup.clone());  // one per IDE process; PriorityPolicy::auto()
let events = queue.subscribe();          // Queued / Started / WaitingForMix / Resumed / Finished
let expert_bg = queue.add_background(expert); // ide_lsp::Session::priority_handle()

let root = project.root().to_owned();
let job = queue.submit(&project, &toolchain, JobRequest::new(JobKind::Compile, &root))?;
// Later, on a background thread or from events:
let record = job.wait(Duration::from_secs(600)); // §8.4 record (env names only)
let out = job.output(0);                          // retained stdout+stderr

// A test run through ide-exunit: reserve the build root, spawn when granted.
let slot = queue.reserve(&project, &toolchain, JobRequest::new(JobKind::Test, &root))?;
if slot.wait_granted(Duration::from_secs(600)) {
    // let run = ide_exunit::ExUnitRunner::start(...); slot.attach_run(run.run_id());
    // ... when the run ends: slot.finish(Some(exit));
}
queue.remove_background(expert_bg);
# let _ = (events, record, out, Origin::User);
# Ok(()) }
```

States for the run dock (`JobState`): **Queued** `{ position, behind }` ("Queued · 2nd after
compile (dev)"), **Running**, **WaitingForMix** `{ lock, held_by }` ("Waiting for Mix · build
directory locked by process 4242", when the user's own `mix` or another window compiles the
same build root), **Finished**(`Outcome`). `Untrusted` from `submit`/`reserve` means nothing
was queued or spawned (G9).

## Warm on open (C-08)

```rust,no_run
use ide_mix::warm::{self, WarmSettings};
# fn demo(queue: ide_mix::jobs::JobQueue, token: ide_mix::TrustedProject,
#         toolchain: ide_mix::Toolchain, model: ide_mix::ProjectModel) {
let settings = WarmSettings { enabled: true, ..WarmSettings::default() }; // envs ["dev"]
// After the trusted toolchain resolved (and the probe, if it ran). None: disabled, nothing
// to do, or the token is no longer valid — nothing was spawned.
if let Some(run) = warm::start(&queue, &token, &toolchain, &model, &settings) {
    let report = run.report(); // steps: DepsGet(reason) / Compile { env } with results
    let _ = (report, run.current_job());
    // Keep `run` with the open project; dropping it (project close) cancels the warm-up.
}
# }
```

Each step is a queue job with `Origin::WarmOnOpen`: lowered (`Priority::Low`), never
counted in `compile.redundant`, one at a time. User jobs overtake queued warm jobs. For a user job on
its build root, a running warm compile is raised to normal priority where the OS allows it;
on Linux without `CAP_SYS_NICE` it is stopped and queued again behind the user job, at once
if it started less than 3 s ago, else only if it has not finished within 3× its run time
(`WarmYield::auto`, `WarmYield::bounded`, ADR 0310). A running warm `deps.get` is never stopped. `deps_check(&model)` tells from files
alone whether `deps.get` has anything to do (ADR 0311).

## Formatting fallback (C-07, ADR 0360)

`format::mix_format(&sup, &token, &toolchain, &file, buffer, format::TIMEOUT)` formats a
buffer with the project's own formatter, in the outermost Mix project between the folder
root and the file (`format::project_dir`), through the trust token. It runs an
IDE-owned script (`elixir/format.exs`, installed content-addressed under the cache dir)
that calls `Mix.Tasks.Format.formatter_for_file/2`, so umbrella `subdirectories`,
`import_deps` and plugins resolve as `mix format` does. Unlike `mix format -` it **never
compiles** (on Elixir 1.18/1.19 the task compiles the project when a plugin is not loaded)
and starts no Mix listeners. Errors are typed (`FormatError`: `Syntax { line, column, .. }`,
`MissingDependency`, `PluginNotCompiled`, `NoProject`, `TimedOut`, `Failed`, …) with the
full output in `output()`; the result travels as JSON in a file, so `.formatter.exs` output
on stdout cannot corrupt it. ~0.33–0.46 s per call (a BEAM boot); nothing is cached.

Caveat (Expert, not this crate): Expert formats **without** a plugin that is not loaded;
the runner refuses with "Formatter plugin X is not compiled: run Mix: Compile".

## Formatting fallback (C-07, ADR 0360)

`format::mix_format(&sup, &token, &toolchain, &file, buffer, format::TIMEOUT)` formats a
buffer with the project's own formatter, in the outermost Mix project between the folder
root and the file (`format::project_dir`), through the trust token. It runs an IDE-owned
script (`elixir/format.exs`, installed content-addressed under the cache dir) that calls
`Mix.Tasks.Format.formatter_for_file/2`, so umbrella `subdirectories`, `import_deps` and
plugins resolve as `mix format` does. Unlike `mix format -` it **never compiles** (on
Elixir 1.18/1.19 the task compiles the project when a plugin is not loaded) and starts no
Mix listeners. Errors are typed (`FormatError`: `Syntax { line, column, .. }`,
`MissingDependency`, `PluginNotCompiled`, `NoProject`, `TimedOut`, `Failed`, ...) with the
full output in `output()`; the result travels as JSON in a file, so `.formatter.exs`
output on stdout cannot corrupt it. About 0.33-0.46 s per call (a BEAM boot); nothing is
cached. Gated tests: `IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test format -- --ignored`
(umbrella subdirectories, `import_deps` and a plugin from a path dependency, syntax and
configuration errors, timeout), passing on 1.19.7 and 1.20.5 with OTP 27-29.

Caveat (Expert, not this crate): Expert formats **without** a plugin that is not loaded;
the runner refuses with "Formatter plugin X is not compiled: run Mix: Compile".

## Re-probing

Feed every watcher event to `reprobe::trigger(&model, path)`; on `Some(_)` call
`debouncer.note(now)`; wake at `debouncer.deadline()`; when `debouncer.poll(now)` is true,
run the probe on a background thread and call `debouncer.finished()` when it returns.
`Trigger::Toolchain` means resolve the toolchain again first. For untrusted projects,
re-run `files::detect` instead (no debouncer needed: ≈ 0.3 ms).

## Measurements

`probe.time` (spawn to parsed model) on Linux: ≈ 290–300 ms warm and 340–370 ms on the
first run per toolchain, in every cell; provisional detection ≈ 0.3 ms for the umbrella
fixture (debug build). Details: `docs/perf/c-02-probe.md`.

## Tests

`cargo test -p ide-mix` runs everything that needs no Elixir (trust store, G9, provisional
model, golden probe JSON, triggers). With a toolchain on `PATH`:

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-mix --test probe -- --nocapture --test-threads=1
```

## GUI integration (for the lead agent to schedule: C-01 UI part, C-03)

What `ide-ui` must do. Decisions behind it: ADR 0135.

### 1. Opening a folder (untrusted until proven otherwise)

1. `TrustStore` is opened once at startup (`open_default`; on `Corrupt` show a warning
   toast "Iridis's list of trusted folders is damaged; every folder is untrusted until you
   trust it again" with **Reset** → `TrustStore::recover`). Keep it behind a mutex; call
   `reload()` when the window gains focus and treat returned revocations like a revoke
   (§4).
2. `files::detect(root)` → Application view in **provisional** state, immediately.
3. `store.get(root)`: `None` → untrusted flow; `Some(token)` → trusted flow (§3).
4. **Untrusted flow must not spawn anything.** Today the status bar calls
   `ide_mix::toolchain::probe_elixir` when the window opens, which runs `elixir -e`
   before any trust decision: replace it with `resolve(&sup, &Request::untrusted(root))`
   (static: declared and found versions, "not verified") and only run the trusted
   resolution after trust. No Expert, formatter, probe, Mix task, test or runtime action
   starts; their commands show as disabled with the tooltip "Trust this folder to run
   project code".

### 2. The trust prompt

- **Where:** a non-modal banner across the top of the workspace (above the editor area,
  below the title bar), shown whenever the open root is untrusted; plus a status-bar item
  (shield icon + "Untrusted" / "Trusted") that opens the same choice. Never a blocking
  modal: files are editable at once (G1).
- **Text** (spec §9.2 requires naming what can execute code):

  > **Trust this folder?** Iridis has opened `<canonical root>` in restricted mode: you can
  > browse, edit, search and see the provisional application view, but nothing in this
  > folder runs. Trusting lets Iridis run the project's code: `mix.exs` and the config
  > files, formatter plugins (`.formatter.exs`), version-manager configuration
  > (`.tool-versions`, `mise.toml`) and macros all execute code when Iridis reads the
  > project, compiles it, starts the language server, formats, or runs tests and IEx.
  > Trust it only if you trust its authors. Folders inside it are trusted too.
  >
  > [**Trust folder**] [Keep restricted] [What is restricted mode?]

  "What is restricted mode?" expands the §9.2 table (untrusted / trusted capabilities).
  Show the canonical path (`canonical_root(root)`), so a symlinked spelling shows its
  target. If the root is inside an already trusted root this banner never appears; the
  status-bar item says "Trusted (via `<ancestor>`)" (`store.record_for(root)`).
- **On "Trust folder":** `store.trust(root, toolchain_choice)` (on error show it in the
  banner); then run the trusted flow (§3). "Keep restricted" hides the banner for this
  session (the status-bar item stays).

### 3. Trusted flow and the Application view states

On a background thread: `resolve(&sup, &Request::trusted(&token))`, then
`probe::run(...)`; start Expert with the same toolchain (ide-lsp). The Application view:

| State | Origin | What the view shows |
|---|---|---|
| Provisional | `Origin::Provisional` | apps from files; header label "Provisional · read from files" (muted); apps with `name_declared == false`, `paths_exact == false` or `deps_exact == false` get a "guessed" tooltip on the item |
| Probing | (provisional model, probe running) | same tree plus a small spinner in the header: "Reading project with Mix…" (appears only after 150 ms, so a fast probe never flashes) |
| Probed | `Origin::Probed` | header label "Mix · `<mix_env>`"; no guess markers |
| File mode, no project | `FileMode(NoMixProject { candidates })` | "No `mix.exs` in this folder." plus one "Open `<candidate>`" link per candidate; the file tree and structural index work as usual |
| File mode, probe failed | `FileMode(ProbeFailed(err))` | keep the provisional apps; a warning row at the top: `err.to_string()`, with **Show details** (`err.detail()`, monospace, copyable) and **Retry** |

Transitions replace the model in place: keep expansion and selection keyed by app
directory and module, so going provisional → probed does not collapse the tree. Re-probes
(§Re-probing) go Probed → Probing → Probed without clearing the tree. A trusted project
whose probe fails stays fully usable (editing, Expert if it starts, tests).

### 4. Revoking trust

- **Where:** the status-bar trust item's menu ("Revoke trust for `<root>`"), the command
  palette ("Revoke Trust for This Folder"), and the trusted-folders list in settings
  (each root with "trusted since `trusted_at`", "Revoke").
- **Confirm** (only if processes run): "Revoke trust for `<root>`? This stops the
  language server and `<n>` running processes for this project (tests, IEx, apps)." with
  [Revoke and stop] [Cancel]; `n = store.preview_revoke(root)?.to_stop(&sup.audit()).len()`.
- **Then:** `store.revoke(root)` (every token is dead at once: nothing new can start);
  stop each run in `to_stop` through the `OwnedProcess`/`Session` the IDE holds (Expert:
  drop the `ide_lsp::Session`; others: `OwnedProcess::stop(StopOptions::default())`),
  off the UI thread, showing "Stopping…" in the run dock; resolve the toolchain again with
  `Request::untrusted`; replace the model with `files::detect(root)` (provisional); show
  the trust banner again. `epmd` and user-launched processes are never stopped (spec §1.3;
  ide-proc enforces it).
- Revocations returned by `reload()` (another window revoked) are handled the same way,
  with a toast "Trust for `<root>` was revoked in another window".

## GUI integration for C-05 (for the lead agent to schedule; ide-ui is not touched here)

In order; decisions in ADRs 0170–0172. Status: steps 1–7 and 9 are done (C-04, Phase D GUI;
ADR 0272); step 8 waits for C-08.

1. **One queue.** At startup create `JobQueue::new(sup.clone())` with the IDE's single
   `Supervisor` (the same one Expert, ide-exunit and the runtime use, so
   `JobQueue::scan_audit` sees every spawn). Keep it in the workspace model; it is `Clone`.
2. **Expert yields.** After `ide_lsp::Session::start`, call
   `queue.add_background(Arc::new(session.priority_handle()))`; call `remove_background`
   when the session is dropped (revoke, project close). Nothing else touches Expert's
   priority; never call `Session::set_priority` directly.
3. **Every Mix command goes through the queue.** Command palette "Mix: Compile", "Mix: Get
   Dependencies", "Mix: Run Task…" → `queue.submit(&token, &toolchain,
   JobRequest::new(kind, model.root).origin(Origin::User).source_version(<save
   generation>))`; pass `.build_path(model.build_path)` when the probe reports a custom
   one, `.cwd(child)` + `.app(name)` for an umbrella child. Offer save-all first (§8.4).
4. **Test runs reserve.** Before `ide_exunit::ExUnitRunner::start`, `queue.reserve(...)`
   with `JobKind::Test` (and the run's `MIX_ENV`); start the runner only after
   `JobEvent::Started { id }` for that reservation (or `wait_granted` on a worker thread);
   then `attach_run(run_id)`; forward the run's stderr lines to `note_stderr_line` (shows
   "waiting for Mix"); `finish(exit)` when the run ends; cancel = `slot.cancel()` before it
   is granted, the runner's own cancel after.
5. **Run dock.** Subscribe once (`queue.subscribe()`) on a background thread and forward
   events to the UI thread. Rows from `queue.jobs()`: argv (monospace, copyable), build root
   (`<project> · <env>`), state text as above, elapsed; queued rows show their position and a
   Cancel button (`JobHandle::cancel`); a running row shows Stop. Finished rows keep the
   record: exit code, duration, `queue_wait`, `mix_lock_wait` when non-zero, toolchain, env
   var *names*, and the retained output (`JobHandle::output(since)`; show the `Truncation`
   line when present). "Waiting for Mix (held by process N)" ends with `Resumed` or with
   `Finished`: real Mix often prints nothing after it gets the lock. While
   `queue.user_work_running() > 0` the Expert status item can say "Expert yields to your
   build".
6. **Disabled, not hidden, when untrusted.** `SubmitError::Untrusted` → the command shows
   disabled with "Trust this folder to run project code" (ADR 0135).
7. **Revoke.** In the revoke flow (§4 above) call `queue.revoke(&revocation)` first; it
   stops the queue's running jobs and drops queued ones; then stop the remaining
   `to_stop` runs the IDE holds itself (exclude the IDs `revoke` returned).
8. **Warm-on-open (C-08)** submits with `Origin::WarmOnOpen` (lowered, not counted as
   redundant). Any other automation that compiles must use `Origin::Ide { reason }` and will
   count in `compile.redundant`, which fails the perf suite.
9. **Perf runs.** Before writing the trace in a perf-e2e run, call `queue.scan_audit()`
   (marks `job.compile_redundant` for compiles that bypassed the queue); `cargo xtask
   perf-e2e` sums those events over the suite (`compile.redundant`, budget 0).

## GUI integration for C-08 warm on open (for the lead agent to schedule; ide-ui is not touched here)

In order; decisions in ADRs 0310 and 0311. **Status: all six items are done** (C-08 GUI,
`crates/ide-ui/src/workspace_warm.rs`; ADRs 0400, 0401, 0403). Two deviations: the setting
lives in the palette's "Warm-Up on Open…" dialog (there is no Settings window yet), and the
per-project override is stored in `settings.txt` by folder path (`warm.folder on|off
<path>`), not in the trust record (ADR 0400). The perf driver for item 6 is
`IRIDIS_PERF_WARM=1`; the `warm-phoenix` scenario is proposed in ADR 0403.

1. **Setting.** Settings → Mix: "Warm up on open (fetch dependencies and compile in the
   background)", unticked by default (`WarmSettings::default()`), with a sub-option "Also
   compile the test environment" (`envs = ["dev", "test"]`) and "Fetch missing
   dependencies" (`fetch_deps`). Per-user, with an optional per-project override stored with
   the trust record's project. Tooltip: "Runs `mix deps.get` (only when dependencies are
   missing) and `mix compile` at low priority when a trusted project opens. Your own builds
   always go first."
2. **When.** In the trusted flow (§3 above) after `resolve(…Request::trusted…)`, and after
   the probe if it is about to answer (do not wait more than its own timeout): call
   `warm::start(&queue, &token, &toolchain, &model, &settings)` on a background thread. Never
   in the untrusted flow; there is no token to pass. When the user trusts a folder later,
   call it then.
3. **Keep the handle** (`WarmRun`) in the project's workspace state. Project close, window
   close and revoke drop it (that cancels it); revoke also calls `queue.revoke` first (C-05
   item 7), which ends the running warm job as `Revoked`.
4. **Run dock.** Warm jobs are ordinary rows from `queue.jobs()` with `origin ==
   Origin::WarmOnOpen`: label them "Warm-up: compile (dev)" / "Warm-up: fetch dependencies
   (<reason from `Step::DepsGet`>)", muted, with Cancel (cancels the whole warm-up:
   `WarmRun::cancel`). `JobEvent::Yielded { requeued: true }` → the row shows "Paused for
   your build", then "Queued"; `requeued: false` → "Continues at normal priority for your
   build". Finished warm jobs keep their records (`yields`, `promoted`).
5. **Status bar.** While `run.report()` is not finished: "Warming up…" with the current step;
   on failure (a step `Ran` with a failed outcome) a non-modal warning "Warm-up failed:
   `mix compile` exited 1 — Show output" (the job's output); never a dialog.
6. **First run.** Nothing special: user jobs are submitted as usual (`Origin::User`) and get
   the build root first. ADR 0314 proposes a perf-e2e scenario `warm-phoenix` for the
   `warm.first_run` budget; it needs two new markers that do not exist yet,
   `run.first_run_start` and `run.first_run_done`, around the first user run's job.
