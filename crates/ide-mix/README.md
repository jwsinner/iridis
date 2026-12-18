# ide-mix

Toolchain resolution, trust store, project probe and application model for Iridis
(tickets A-08, C-01, C-02). UI-independent: no UI dependency; every process goes through
`ide_proc::Supervisor` (ADR 0011).

| Module | What | Decisions |
|---|---|---|
| `toolchain` | `resolve`: find `elixir`/`mix`/`iex`/`erl`, versions, doctor problems | ADR 0050, 0051 |
| `trust` | `TrustStore`, `TrustedProject` token, `Revocation` | ADR 0130, 0131 |
| `project` | `ProjectModel` (apps, source/test paths, deps), `files::detect` (provisional), `probe::run` (trusted), `reprobe` (triggers, debouncer) | ADR 0132, 0133, 0134 |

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
