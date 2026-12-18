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

## Tests

- `cargo test -p ide-runtime`: unit tests, channel tests, term decoder robustness
  (`tests/term.rs`, including the golden payload `tests/data/golden.etf` written by the
  helper).
- Elixir-gated (`fixtures/otp`, a dev VM with supervisors, a gen_statem, a slow server, a
  vault of secrets, 500 workers):
  `IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test helper_elixir -- --ignored --nocapture`
  with one cell's `elixir`/`erl` first on `PATH` (CI sets `IRIDIS_CELL`).
- Payload benchmark (ADR 0100): `cargo run --release -p ide-runtime --example payload_bench`.
