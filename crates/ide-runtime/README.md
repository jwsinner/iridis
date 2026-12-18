# ide-runtime

The framed channel (spec §8.5, ticket A-11a) and the host side of the Erlang runtime helper
(spec §8.8, ticket A-12): launch support, typed read-only requests (applications,
supervisor children, process metadata, `sys:get_state` snapshots, node list), bounded term
trees and the reconciled node table. UI-independent and synchronous (threads, no async
runtime); a hot crate (ADR 0063).

Decisions: channel ADRs 0060–0063; helper ADRs
[0100](../../docs/adr/0100-runtime-payload-encoding-etf.md) (ETF payloads, benchmark),
[0101](../../docs/adr/0101-runtime-helper-process-architecture.md) (processes, session API),
[0102](../../docs/adr/0102-runtime-term-bounds-and-markers.md) (bounds and markers),
[0103](../../docs/adr/0103-runtime-secret-masking.md) (masking),
[0104](../../docs/adr/0104-runtime-methods-and-schema-versioning.md) (methods, versioning),
[0105](../../docs/adr/0105-runtime-helper-loading-erl-aflags.md) (loading),
[0106](../../docs/adr/0106-runtime-helper-shipping-committed-beams.md) (shipping). Wire
schema: [docs/protocol/runtime-helper.md](../../docs/protocol/runtime-helper.md).
Measurements: [docs/perf/a-12-runtime.md](../../docs/perf/a-12-runtime.md).

Phase E (tickets E-01 to E-05, tickets.md §7.5) adds the models the runtime workspace
renders: runs, the supervision tree and process table with incremental refresh, the lazy
state view, source links. ADRs [0290](../../docs/adr/0290-phase-e-ticket-refinement.md)–
[0297](../../docs/adr/0297-runtime-refresh-budget-proposal.md); measurements:
[docs/perf/e-runtime.md](../../docs/perf/e-runtime.md).

## Pieces

| | |
|---|---|
| `helper/` (repo root) | The Erlang helper (`iridis_helper*.erl`) and its committed OTP 27 beams (`cargo xtask helper [--check]`). |
| `HelperDist` | Where the beams are: `install(cache_root)` writes the embedded beams once to `<cache>/runtime-helper-<vsn>-<hash>/ebin`. |
| `RuntimeListener` | One per launch: loopback listener + one-time token; `launch(&sup, &token, cwd, spec, &dist)` starts a trusted project's VM with the helper (the only spawning entry point; `LaunchError::Untrusted` otherwise), `instrument(spec, &dist)` only adds it to a `CommandSpec`; `accept(timeout)` → `RuntimeSession`. |
| `RuntimeSession` | One attached VM: `info()`, `client()`, `nodes()`, `poll_events()`, `ended()`, `detach()`. |
| `RuntimeClient` | `Clone + Send`; requests return `PendingReply<T>` (`wait`, `poll`, `cancel`; dropping cancels). |
| `TermTree` / `Term` | Decoded bounded terms (arena); markers are `Term` variants (`Cut`, `Masked`, `omitted` counts, ...). |
| `NodeTable` | The RT-04 table: peers with visible/hidden, connected, first seen, last change, generation. |
| `RuntimeRun` (E-01) | One run of the user's app: `start(&sup, &trusted, cwd, spec, &dist, RunOptions)` instrumented or plain, pipes or PTY; `poll()` attaches/times out/notices exit; `state()`, `status()` (RT-01 header), `identity()`, `helper_diagnostic()`, `note_output(chunk)`, `detach(timeout)`, `stop(opts)`. |
| `model::SupervisionTree` (E-02) | Applications → supervisors → children with stable `TreeNodeId`s, restart detection, exited/restarting states, expand/collapse; `model::refresh_tree(&client, &mut tree, &opts, policy)` refreshes it incrementally. |
| `model::ProcessTable` (E-02) | Rows sorted by PID, merge-applied deltas, `search`; `model::refresh_processes(&client, &mut table, &sel, &opts)`. |
| `inspect::Inspector` / `TermView` (E-03) | Explicit snapshot request, timeouts and failures as states; rows for expanded collections, `fetch(&client, row)` for cut subterms and further pages, `write_row` renders a row in Elixir syntax. |
| `source::link` (E-04) | From `RuntimeClient::source` answers to a file, line, origin and the "compiled source" differences; `refine_module_line`. |

## Launching a dev VM with the helper

```rust,no_run
use std::time::Duration;
use ide_mix::ToolKind;
use ide_mix::toolchain::{Request, resolve};
use ide_proc::Supervisor;
use ide_runtime::helper::{HelperDist, RuntimeListener, default_cache_dir};

let sup = Supervisor::new();
let project = std::path::Path::new("/path/to/project");
let store = ide_mix::TrustStore::open_default()?;            // the IDE keeps one
let trusted = store.get(project).expect("runtime sessions need trust");
let toolchain = resolve(&sup, &Request::trusted(&trusted));

// Once per IDE start (a few stat calls after the first time).
let dist = HelperDist::install(&default_cache_dir().expect("cache dir"))?;

// Per launch: `iex -S mix`, `mix phx.server`, `mix run --no-halt`, `elixir`, `erl` all work.
let listener = RuntimeListener::bind()?;
let spec = toolchain
    .command(ToolKind::Mix)
    .expect("mix")
    .args(["phx.server"]);
// Trusted projects only: checks the token covers the cwd, adds the helper
// (ERL_AFLAGS += -pa "<ebin>" -s iridis_helper start) and spawns through the token.
let mut vm = listener.launch(&sup, &trusted, project, spec, &dist)?;

// The helper connects during boot. On failure the app keeps running uninstrumented and
// prints one `iridis_helper: ...` line on stderr: show it in RT-01.
let mut session = match listener.accept(Duration::from_secs(30)) {
    Ok(s) => s,
    Err(e) => {
        eprintln!("runtime view unavailable: {e}");
        return Ok(());
    }
};
let info = session.info();
println!("{} OTP {} Elixir {:?}", info.node, info.otp_release, info.elixir_vsn);
# let _ = &mut vm;
# let _ = &mut session;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Requests from the GUI

Every request is non-blocking: keep the `PendingReply` in the view and `poll()` it each
frame, or `wait()` on a background thread. Dropping it (view closed) cancels the request in
the helper.

```rust,no_run
use std::time::Duration;
use ide_runtime::helper::{
    ChildProcess, ChildrenOptions, ProcessOptions, ProcessSelection, RuntimeError,
    RuntimeSession, StateOptions, Target, Term,
};

fn refresh(session: &mut RuntimeSession) -> Result<(), RuntimeError> {
    let client = session.client().clone(); // Send + Clone: give it to a worker thread

    // RT-02 application/supervision tree: applications, then expand on demand.
    let apps = client.applications()?.wait()?;
    for app in &apps.apps {
        let Some(top) = &app.top_supervisor else { continue }; // library application
        let children = client
            .children(&Target::Pid(top.clone()), &ChildrenOptions::default())?
            .wait()?;
        for row in &children.rows {
            let name = row.name.map(|a| children.atom(a));
            let expandable = row.is_supervisor; // only supervisors get a disclosure arrow
            let _ = (name, expandable, matches!(row.process, ChildProcess::Restarting));
        }
        if children.omitted > 0 { /* show "N more" (default limit 500) */ }
    }

    // Process table: up to 2,000 rows per refresh (~4 ms for 580 processes, release).
    let procs = client
        .processes(&ProcessSelection::All, &ProcessOptions::default())?
        .wait()?;
    for row in &procs.rows {
        let _ = (row.pid, row.name.map(|a| procs.atom(a)), row.memory, row.message_queue_len);
    }

    // RT-03 state snapshot: only on an explicit user action; never log or persist it.
    let mut pending = client.state(&Target::name("Elixir.MyApp.Cache"), &StateOptions::default())?;
    let snap = loop {
        if let Some(r) = pending.poll() { break r; }
        std::thread::sleep(Duration::from_millis(16)); // the UI would return to its loop
    };
    match snap {
        Ok(s) => {
            let t = s.tree();
            match t.get(s.state) {
                Term::Map { pairs, omitted } => { let _ = (pairs, omitted); /* render */ }
                other => { let _ = other; }
            }
            if s.masked > 0 { /* "N values masked (best-effort)" */ }
        }
        Err(RuntimeError::TooLarge { actual, limit, .. }) => {
            // Offer "Snapshot anyway" -> StateOptions { confirm: true, .. }.
            let _ = (actual, limit);
        }
        Err(RuntimeError::NotSupported(_)) => { /* not a gen_server/gen_statem/supervisor */ }
        Err(RuntimeError::Timeout(_)) => { /* busy process: 2 s sys:get_state timeout */ }
        Err(RuntimeError::NotFound(_)) => { /* process exited */ }
        Err(e) => return Err(e),
    }

    // RT-04 node list: events are applied as they arrive; `nodes()` reconciles a snapshot.
    session.poll_events();
    let table = session.nodes()?;
    if table.distribution_disabled() { /* "distribution disabled" */ }
    for p in table.peers() {
        let _ = (&p.name, p.kind, p.connected, p.first_seen, p.last_change, p.generation);
    }
    Ok(())
}
```

## Detach and crashes

- `session.detach(timeout)`: the helper kills its in-flight workers, removes its node
  monitor and closes; the VM keeps running uninstrumented. Pending replies fail with
  `RuntimeError::TargetDown`.
- If the VM crashes or is killed, `session.ended()` becomes
  `Some(CloseReason::PeerClosed)` (after `poll_events`), every pending reply fails with
  `RuntimeError::TargetDown(PeerClosed)`, and `detach` returns the close reason.
- Do not reuse a listener: each launch gets a new `RuntimeListener` (new token).

## Safety properties

- Read-only. The helper never starts distribution, connects to nodes, scans, issues RPC or
  reads cookies (spec §8.8.4); a remote PID is refused with `NotLocal`.
- Host strings are never converted to atoms (`binary_to_term(_, [safe])`; names matched by
  text).
- `children` and `state` only contact processes whose behaviour is known from their
  process dictionary / current function, so a plain process is never sent an OTP call.
  Supervisors above 10,000 children and processes above 64 MiB are refused (`TooLarge`)
  unless the request sets `confirm`.
- Masking is **best-effort**: values under map keys or keyword/proplist keys containing
  `password`, `secret`, `token`, `api_key`, `private_key`, `credential`, `cookie`,
  `authorization`, `salt`, etc. (case, `_`, `-`, `.` ignored), and URL passwords, are
  masked in the helper. Secrets under other names, charlist keys, record fields by
  position or embedded in other text are not. `StateOptions::unmask` turns masking off and
  must sit behind an explicit user action.

## Firewalls

The helper connects **out** from the user's VM to `127.0.0.1:<ephemeral>`, where the IDE
listens on loopback only. Nothing listens on a non-loopback interface, so:

- **Windows**: Windows Defender Firewall prompts only when a program listens on a
  non-loopback interface; loopback traffic is not filtered. No prompt for the IDE or for
  `erl.exe`. Verified on the `windows-2025` CI runner (`runtime (windows, …)` job). If the
  user's run configuration starts distribution (`--sname`/`--name`), `epmd.exe` and
  `erl.exe` listen on all interfaces and Windows may prompt for them: that is the user's
  configuration, unrelated to the helper (the helper never starts distribution).
- **macOS**: the application firewall asks about incoming connections to non-loopback
  listeners; a loopback-only listener and an outbound loopback connection do not prompt.
  Not yet verified on a Mac with the firewall enabled (no macOS runner in this ticket);
  the same `epmd` note applies to distributed VMs.
- **Linux**: no prompt mechanism; host firewalls (ufw, firewalld) do not filter `lo` by
  default.
- Endpoint security software that blocks loopback connections would make `accept` time out
  (`AttachError::NotConnected`) while the app keeps running; RT-01 should show the
  helper's stderr line (`connect to 127.0.0.1:<port> failed (...)`).

## Phase E: runs, models and incremental refresh

```rust,no_run
use std::time::Duration;
use ide_proc::StopOptions;
use ide_runtime::helper::inspect::{Inspector, InspectorState};
use ide_runtime::helper::model::{
    ExpandPolicy, ProcessTable, SupervisionTree, refresh_processes, refresh_tree,
};
use ide_runtime::helper::{
    ChildrenOptions, ProcessOptions, ProcessSelection, RunOptions, RunState, RuntimeRun,
    StateOptions, Target,
};
# fn demo(
#     sup: &ide_proc::Supervisor,
#     trusted: &ide_mix::TrustedProject,
#     project: &std::path::Path,
#     spec: ide_proc::CommandSpec,
#     dist: &ide_runtime::helper::HelperDist,
# ) -> Result<(), Box<dyn std::error::Error>> {
let mut run = RuntimeRun::start(sup, trusted, project, spec, dist, RunOptions::default())?;
// Each frame: run.poll(); feed stderr chunks to run.note_output(..) (helper diagnostics).
run.wait_attached(Duration::from_secs(30));
if let RunState::Uninstrumented(why) = run.state() {
    eprintln!("runtime view unavailable: {why:?}"); // the app still runs
}
let header = run.status(); // node or "distribution disabled", versions, uptime
let _ = header;
if let Some(client) = run.client() {
    // Manual refresh: the second and later refreshes cost what changed (ADR 0292).
    let mut tree = SupervisionTree::new();
    let mut table = ProcessTable::new(0); // stream 0..15, one per table
    let r = refresh_tree(&client, &mut tree, &ChildrenOptions::default(), ExpandPolicy::AsMarked)?;
    let _ = r.stats; // answers, unchanged, rows, restarted, added, exited
    let s = refresh_processes(&client, &mut table, &ProcessSelection::All, &ProcessOptions::default())?;
    let _ = (s.received, s.same, table.omitted());

    // Explicit state request (RT-03); poll() each frame instead of wait() in the UI.
    let mut ins = Inspector::new();
    ins.request(&client, Target::name("Elixir.MyApp.Cache"), StateOptions::default())?;
    ins.wait();
    if let InspectorState::Ready(view) = ins.state() {
        let mut line = String::new();
        for i in 0..view.rows().len() {
            line.clear();
            view.write_row(i, &mut line);
        }
    }
}
let report = run.stop(StopOptions::default())?; // detaches first; nothing left behind
assert!(report.remaining.is_empty());
# Ok(())
# }
```

## GUI checklist (ide-ui, in order)

**Status (Phase E GUI, ADRs 0340–0346):** steps 1–7 are done in `crates/ide-ui/src/runtime_ui/`
and `workspace_runtime.rs`. Two differences from the plan below:
- the helper is installed on the first Run, not at startup;
- IEx runs in a minimal terminal in the CONSOLE tab (ADR 0341).

Step 8: the scenario and the phases are in place. The scenario's perf/e2e.toml text is
proposed in ADR 0346, for the lead to apply.

1. **Run actions (E-01).** "Run" / "Run plain" / "Run in IEx" start a `RuntimeRun`
   (`LaunchMode`, `Stdio::Pty` for IEx in a terminal tab) for the trusted project only
   (untrusted: the action is disabled with the trust prompt). Install `HelperDist` once at
   startup off the UI thread. Call `poll()` each frame while the run view is open (cheap,
   non-blocking); feed stderr/PTY chunks to `note_output`.
2. **RT-01 header.** Render `status()`: node or "distribution disabled", OTP/ERTS/Elixir,
   uptime (ticks locally from `vm_started`), `Connection` as a status dot. For
   `RunState::Uninstrumented(..)` show a banner with the reason (`helper_diagnostic()` text
   when present: "not connected", "helper files missing", "helper gone"). Stop and Detach
   buttons; after Stop show `remaining` if non-zero (should never happen).
3. **Runtime workspace (E-02).** Node list (step 7) → applications → supervision tree from
   `SupervisionTree::roots()/children()` (virtualized; expand arrow on `is_supervisor`;
   `expand`/`collapse` mark nodes; Refresh runs `refresh_tree(.., ExpandPolicy::AsMarked)`
   on a worker thread and redraws). Markers: `Expansion::Refused{count, limit}` → "N children,
   confirm to list" (re-request with `confirm`), `omitted` → "… N more", `ChildState::
   Restarting/NotRunning/Exited`, restart badge with `restarts` and `previous_pid` tooltip,
   rows with `changed == refreshes()` highlighted briefly.
4. **Process table (E-02).** `ProcessTable::rows()` virtualized, columns name, PID, current
   function, memory, mailbox, reductions; the search box calls `search(query, &mut idx)`
   (reuse the Vec); "2,000 of N shown" from `omitted()`; Refresh = `refresh_processes` on a
   worker. Never poll automatically (spec §8.8.2).
5. **State inspector (E-03).** "Inspect state" on a tree/table row → `Inspector::request`
   (cancels the previous); right-hand pane renders `TermView::rows()` with `write_row`,
   indent by `depth`, disclosure by `expandable/expanded` (`toggle`), "load" affordance on
   `fetchable` rows (`Cut`, `More{omitted}`) → `fetch`; "Expand all" → `expand_all`.
   States: Loading spinner after 100 ms, `InspectError` text (timed out after N s, process
   exited, not supported, too large → "Snapshot anyway" with `confirm`), `last_part_error`
   inline under the row; "N values masked (best-effort)" from `masked()`; "Reveal" re-requests
   with `unmask` only on an explicit click. Never log or persist snapshots.
6. **Source links (E-04).** Module/function cells and inspector rows of a known module link
   to source: one `client.source(..)` per navigation, `source::link(.., &buffers)` with the
   editor's dirty-buffer state; open `path` at `line` (for module lines, `refine_module_line`
   on the file text); when `differences` is non-empty show the "compiled source" label with
   `describe()`; toolchain files open read-only.
7. **Node list (E-05).** Table from `RuntimeSession::nodes()` on Refresh and
   `poll_events()` each frame: peer, visible/hidden, connected, first seen, last change,
   generation; "distribution disabled" for an unnamed VM; every remote metric "not sampled".
8. **Perf-e2e scenario.** Record `runtime.refresh.incremental` and `runtime.refresh.full`
   (ADR 0297) from the GUI's refresh span on the 10,000-worker lab VM, replacing the gated
   test as the budget's source.

## Tests

- `cargo test -p ide-runtime`: unit tests, channel tests, term decoder robustness
  (`tests/term.rs`, including the golden payload `tests/data/golden.etf` written by the
  helper).
- Elixir-gated (`fixtures/otp`, a dev VM with supervisors, a gen_statem, a slow server, a
  vault of secrets, 500 workers):
  `IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test helper_elixir -- --ignored --nocapture`
  with one cell's `elixir`/`erl` first on `PATH` (CI sets `IRIDIS_CELL`).
- Phase E acceptance (E-01..E-05, a copy of `fixtures/otp` driven by
  `tests/support/lab.exs`, including the 10,000-worker refresh measurements):
  `IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test phase_e -- --ignored --nocapture`.
- Instruction counts of the models (decode/apply 2,000 rows, 500 children, state view):
  `cargo xtask bench instr --package ide-runtime` (`benches/instr_runtime_models.rs`).
- Payload benchmark (ADR 0100): `cargo run --release -p ide-runtime --example payload_bench`.
