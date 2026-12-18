# ide-hex

Hex package discovery, docs, the `mix.exs` dependency edit planner (adding and removing),
fetch and rollback, and the removal usage check for Iridis (tickets C-11, C-12, C-13 and
C-15). UI-independent: plain data, byte offsets, no UI
types. Everything here works in **untrusted** projects except
`docs::fetch_installed_docs` and `fetch::DepTransaction::fetch`, which need a
`TrustedProject` (spec §9.2, G9).

| Module | What | Decisions |
|---|---|---|
| `api` | `HexClient`: search, package, release; provenance on every result; disk cache; rate limits | ADR 0230, 0231 |
| `version` | `Version`, `Requirement` (parse, match as Elixir), `default_requirement` | ADR 0233 |
| `lock` | `MixLock` (text, never evaluated), `ProjectDeps`, `InstalledStatus`, `RemovalEffect` | ADR 0442 |
| `docs` | HexDocs URLs, `fetch_installed_docs` (`Code.fetch_docs`, trusted), `sanitize` | ADR 0234 |
| `planner` | `analyze`, `plan_add`, `plan_remove`, `targets`, `default_target`, `mix_command`, `unlock_command`, `clean_command` | ADR 0232, 0440 |
| `usage` | Removal usage check: `dep_modules`, `project_files` (`Scope`), `find_usages` (one lexer pass) | ADR 0441 |
| `fetch` | `DepTransaction` (snapshot → edit → `deps.get` through the job queue), `FetchOutcome`, `LockChange`, `Rollback` | ADR 0312, 0313 |

Budget: `hex.search` (IDE overhead above the network) is proposed in ADR 0235: p95 ≤ 2 ms;
measured 0.57 ms on the recorded 30-package page
(`cargo run --release -p ide-hex --example search_overhead`).

## Search and package detail

```rust,no_run
use ide_hex::api::{HexClient, Origin, Sort};
use ide_hex::{default_requirement, Version};

let hex = HexClient::new(); // one per IDE; blocking: call from a worker thread
let page = hex.search("http client", 1, Sort::RecentDownloads)?;
for p in &page.value.packages {
    let _ = (&p.name, &p.meta.description, &p.latest_stable_version, p.downloads.recent);
}
// "hex.pm · fetched 12 s ago" / "offline · cached 3 h ago"
let _ = (&page.provenance.url, page.provenance.fetched_at, &page.provenance.origin);
let _offline = matches!(page.provenance.origin, Origin::Stale { .. });

let pkg = hex.package("jason")?.value;
let release = pkg.default_release(false).expect("a non-retired stable release");
let req = default_requirement(&Version::parse(&release.version)?); // "~> 1.4"
let detail = hex.release("jason", &release.version)?.value; // meta.app, docs_html_url
# let _ = (req, detail);
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Planning the `mix.exs` edit

```rust,no_run
use ide_hex::planner::{AddRequest, PlanOutcome, plan_add};

let text = std::fs::read_to_string("mix.exs")?; // or the open buffer's text (BOM excluded)
let mut req = AddRequest::new("mint", "~> 1.7");
req.only = vec!["test".into()];               // `only: :test`
req.runtime = true;                           // false adds `runtime: false`
match plan_add(&text, &req)? {
    PlanOutcome::Edit(plan) => {
        // Show plan.preview (before/after lines, inserted ranges) and the Mix command.
        // Apply: open buffer → plan.check(buffer_text)?, then plan.edits in reverse as one
        // undo group; closed file → plan.apply_to_disk(path)?.
        let _ = plan.apply_to_disk(std::path::Path::new("mix.exs"))?;
    }
    PlanOutcome::Declared { entries } => { let _ = entries; } // open the declaration
    PlanOutcome::CopyOnly { tuple, reason, candidates } => {
        let _ = (tuple, reason.describe(), candidates); // copy button + highlights
    }
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Fetching and rolling back (C-13)

```rust,no_run
use std::time::Duration;
use ide_hex::fetch::{DepFile, DepTransaction, FetchOutcome, RollbackState};
use ide_hex::planner::mix_command;
# fn demo(queue: ide_mix::jobs::JobQueue, token: ide_mix::TrustedProject,
#         toolchain: ide_mix::Toolchain, model: ide_mix::ProjectModel,
#         plan: ide_hex::EditPlan, mix_exs: std::path::PathBuf) -> Result<(), Box<dyn std::error::Error>> {
let mut tx = DepTransaction::begin(&model, &mix_exs)?; // W12 step 8: snapshot first
tx.apply(&plan)?;            // closed file; an open one: editor undo group + save, then tx.edited(stamp)
let job = tx
    .fetch(&queue, &token, &toolchain, &mix_command(&model), Vec::new())
    .map_err(|(_, e)| e)?;   // untrusted/revoked: nothing queued or spawned
// job.cancel() from the panel's Cancel button.
let mut outcome = job.wait(Duration::from_secs(600)).map_err(|_| "still running")?;
match &mut outcome {
    FetchOutcome::Resolved(ok) => {
        let _ = (&ok.output, &ok.record.outcome, &ok.lock.added, &ok.installed);
    }
    FetchOutcome::Failed(f) | FetchOutcome::Cancelled(f) => {
        for file in f.rollback.files() {
            match &file.state {
                RollbackState::Restorable => {}               // offer "Restore <file>"
                RollbackState::Conflict { snapshot, current } => { let _ = (snapshot, current); } // diff
                RollbackState::Unchanged | RollbackState::Restored => {}
            }
        }
        let _ = f.rollback.restore(DepFile::MixExs); // re-checks; never overwrites a newer edit
    }
}
# Ok(()) }
```

## Removing a dependency (C-15)

```rust,no_run
use ide_hex::lock::ProjectDeps;
use ide_hex::planner::{RemoveOutcome, plan_remove, unlock_command};
use ide_hex::usage::{Scope, dep_modules, find_usages, project_files};
# fn demo(model: ide_mix::ProjectModel) -> Result<(), Box<dyn std::error::Error>> {
let deps = ProjectDeps::load(&model);                 // every mix.exs + mix.lock, as text
let ti = deps.declarations("jason").first().ok_or("not declared")?.target;
let target = &deps.targets[ti].0;
let text = std::fs::read_to_string(&target.mix_exs)?; // or the open buffer's text
match plan_remove(&text, "jason")? {
    // Same EditPlan as adding: preview == applied text, stamped base, one undo group.
    RemoveOutcome::Edit { plan, entry } => { let _ = (plan.preview, entry.span); }
    RemoveOutcome::ManualOnly { reason, entries, candidates } => {
        let _ = (reason.describe(), entries, candidates); // "Go to the declaration"
    }
    RemoveOutcome::NotDeclared => {}
}
// Lock prediction (ADR 0442): still required by / declared elsewhere / leaves the lock.
let effect = deps.removal_effect(ti, "jason");
let _ = (&effect.required_by, &effect.leaves_lock, effect.stays_locked());
// Usage check (ADR 0441); pass the workspace index's table when there is one.
let modules = dep_modules(None, &model.root.join("deps/jason"), "jason");
let files = project_files(None, &model.root, &Scope::of(&model, target));
let report = find_usages(&files, &modules, 5);
let _ = (report.count, report.files, &report.sites);
// Then: DepTransaction::begin → apply → fetch(.., &unlock_command(&model), ..), as above.
let _ = unlock_command(&model);
# Ok(()) }
```

Removal never edits a non-literal `deps` (`if`, `++`, helpers), a duplicate or an
uncertain declaration, or a result that does not re-parse as the same list minus one
element. `mix deps.clean <app>` (`clean_command`) is a separate, optional job.

## Tests

`cargo test -p ide-hex` runs everything offline: recorded hex.pm responses in
`tests/data/hex` (provenance in `tests/data/README.md`), the §11.1 package fixtures in
`fixtures/packages`, property tests for insertions and removals (`tests/remove.rs`). Network checks are `#[ignore]`:

```sh
cargo test -p ide-hex --test client --test default_requirement -- --ignored
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test elixir -- --nocapture
```

The Elixir tests read docs from a compiled module through `Code.fetch_docs`, compare the
requirement grammar and pre-release matching with `Version`, and check that insertions
into and removals from `mix format`ted fixtures stay formatted.

Fetch and rollback (G14, G15) run real Mix and Hex against a local Hex repository built
per test (`tests/support/fake_hex.exs`: generated packages, a registry signed with a fresh
key, `hexpm` pointed at it in a private `HEX_HOME`) and served from 127.0.0.1
(`tests/support/hex_server.rs`, which can stall downloads). Nothing reaches hex.pm. Needs
Hex for the toolchain (`mix local.hex`):

```sh
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test fetch -- --ignored --nocapture
```

The C-15 tests in `fetch.rs` (`c15_*`) remove dependencies with `mix deps.unlock
--unused`. They check that a dependency another one needs stays locked, that `deps.clean`
runs through the queue, and that a failed unlock restores `mix.exs` and `mix.lock` byte
for byte. Removal cost on a large project:
`cargo run --release -p ide-hex --example remove_cost -- <project> [iterations] [dep…]`.

## GUI integration checklist (C-11/C-12 GUI half; ide-ui is not touched here)

Done in `crates/ide-ui/src/hex_ui/` and `workspace_hex.rs` (ADRs 0326–0327), steps 1–8 and
10 as written, with these differences: the client is created on the first background call,
not at startup (step 1); the `hex.search` measurement is logged per search, not yet a perf
span (step 3); step 9's Docs opens HexDocs at the locked version in the browser for every
project (the native rendering of `fetch_installed_docs` for trusted, built projects is not
wired). Applying stops at the edit: `Workspace::dependency_added` is the C-13 hook
(`DepTransaction::begin` before the write in `hex_apply`).

In order. Decisions: ADRs 0230–0235.

1. **One client.** At startup create `HexClient::new()` and keep it (it is `Send + Sync`)
   in the workspace model. All calls are blocking: run them on a background executor and
   send results to the UI thread.
2. **Entry points.** A "Packages" navigator item and palette commands "Add Dependency…"
   and "Search Hex Packages" open the same panel (W12 step 1). Documentation search (†)
   is not part of this lane.
3. **Search box.** Debounce typing by 250 ms and drop answers for superseded queries
   (keep the latest request id); never send more than one request per debounce window
   (hex.pm allows 100/minute per IP). Show rows as `name · latest_stable_version ·
   description` (one line, ellipsized) plus the installed status from
   `ProjectDeps::status(name)` ("Installed 1.4.5", "Locked (dependency) 2.2.5", "Add").
   Label the order "by recent downloads" with a sort menu (`Sort`). `may_have_more` → a
   "More results" row requesting `page + 1`. Record a `hex.search` perf span with
   `provenance.timing.ide` (ADR 0235).
4. **Provenance everywhere.** Under every list and detail: "hex.pm · fetched <age>" from
   `provenance.fetched_at`; `Origin::Stale { reason }` → a warning line "Offline — showing
   data from <age> ago (<reason>)". Errors (`ApiError` `Display`) replace the list with
   the message and a Retry button; `NotFound` for detail says "not on hex.pm".
5. **Package detail** (`hex.package(name)`): name, description, licences (as published),
   links (`meta.links`, open in the system browser), total/recent downloads (labelled as
   information), releases newest first with "retired: <reason> — <message>" badges
   (`pkg.retirement(v)`) and pre-releases marked. Missing fields show "not provided".
   "Docs" opens `docs::release_docs_url(&pkg, version)` (or `release.docs_html_url`) in the
   system browser; `None` → "No docs published for <version>".
6. **Add form** (W12 step 4): release picker defaulting to `pkg.default_release(false)`
   (a "Include pre-releases" toggle passes `true`); requirement field defaulting to
   `default_requirement(version)`, with "Exact" (`exact_requirement`) and free text
   validated live with `Requirement::parse` (error text from `ParseError`); scope:
   `only:` checkboxes (dev, test, plus the probe's `environments`) and "Runtime" (unticked
   → `runtime: false`); after the release is chosen fetch `hex.release(name, version)` and
   set `AddRequest.app = release.meta.app` when it differs from the package name. Target:
   `planner::targets(&model)` as a dropdown (show each `note`), preselected with
   `default_target(&model, &targets, current_file, &req)`; `None` → require a choice.
7. **Preview** (W12 step 6): read the target `mix.exs` from the open document (ide-doc text,
   BOM excluded) or disk and call `plan_add`. `Edit(plan)`: show `plan.preview.before` and
   `.after` as a two-pane or unified diff starting at line `first_line + 1`, highlight
   `preview.inserted`, and show `mix_command(&model).display()` and its `cwd` ("Then runs
   `mix deps.get` in <root>"; the run itself is C-13 and trusted only — untrusted, the
   Confirm button says "Trust this folder to add dependencies"). `Declared { entries }`:
   "Already declared in <target>" with each `entry.requirement`/`options` and the locked
   version, and "Go to declaration" (span → editor selection); `certain == false` entries
   say "probably declared (built by a helper)". `CopyOnly { tuple, reason, candidates }`:
   `reason.describe()`, the tuple with a Copy button, and each candidate as a link that
   opens `mix.exs` and highlights its span (lists: "you could add it here").
8. **Apply.** Open document: `plan.check(text)`; on `Conflict::Changed` re-plan and show the
   new preview; otherwise apply `plan.edits` in reverse order as **one** editor transaction
   (one undo group, as replace does: ADR 0162). Closed file: `plan.apply_to_disk(path)` and
   update the watcher's stamp with the returned `(len, hash)`. Never apply a plan to a text
   other than the one it was made from.
9. **Installed dependencies** (PK-03): `ProjectDeps::load(&model)` (re-run on the
   `mix.exs`/`mix.lock` re-probe triggers, ADR 0134) gives declarations per target and the
   lock (`MixLock::entries`, transitive deps included). Per package: "Open source"
   (`deps/<app>`), "Docs" → trusted and built: `docs::fetch_installed_docs(&sup, &token,
   &toolchain, &InstalledDocsRequest { ebin_dirs: vec![ebin_dir(&model, app, env)],
   package: Some((pkg, locked_version)), .. })` on a worker, cached per
   (app, version); render `DocText::Markdown(doc)` from `doc.blocks` natively (or feed
   `doc.to_markdown()`, which is escaped and HTML-free, to the Markdown view). Untrusted,
   not built, `Unsupported` or `DocsError` → open `hexdocs_url(pkg, Some(locked_version))`
   in the browser. Links inside docs (`Inline::Link`) open in the system browser only.
10. **Never** pass hex.pm text or doc text into a webview or HTML renderer unsanitized, and
    never load images from docs automatically.

## GUI integration checklist for C-13 fetch and rollback (ide-ui is not touched here)

In order, continuing from item 8 above. Decisions: ADRs 0312, 0313. The Phase C GUI's
apply path (`hex_apply`, ADR 0327) already stops at `Workspace::dependency_added`: take the
snapshot (`DepTransaction::begin`) before its write, and continue there with item 1's
`apply`/`edited` and `fetch`.

**Status: all seven items are done** (C-13 GUI, `crates/ide-ui/src/workspace_fetch.rs` and
`crates/ide-ui/src/hex_ui/fetch.rs`; ADR 0402). The preview's "Add Dependency" button is the
confirmation (no second dialog). Closing the fetch panel hides it, and "Show Dependency
Fetch" brings it back until the next fetch. Closing still writes nothing (item 6). An open
`mix.exs` is restored through the disk and reloads, and the editor's undo also works.

1. **Confirm.** The preview's Confirm button (trusted projects only; untrusted it reads
   "Trust this folder to add dependencies" and opens the trust banner) runs, on a worker:
   `DepTransaction::begin(&model, &target.mix_exs)`, then the edit (closed file:
   `tx.apply(&plan)`; open document: apply `plan.edits` as one undo group, save, and call
   `tx.edited(Stamp::of(&bytes_written))`), then `tx.fetch(&queue, &token, &toolchain,
   &mix_command(&model), Vec::new())`. A `Conflict::Changed` from `apply` re-plans and shows
   the new preview; nothing has run.
2. **Progress.** The panel shows the job's state from the queue's events
   (`job.id()`): "Queued", "Waiting for Mix (held by process N)", "Running `mix deps.get` in
   <root>"; stream `job.job().output(since)` as monospace text (the resolver output). A
   Cancel button calls `job.cancel()`.
3. **Outcome.** On `JobEvent::Finished(record)` for that id call `job.finish(record)` (or
   `wait` on the worker). Show the exit status and the output in every case.
4. **Success** (`Resolved`): show `lock.added` / `lock.changed` / `lock.removed` as rows
   ("+ mint 1.7.1", "jason 1.4.4 → 1.4.5") and the raw `lock.before`/`lock.after` in the
   diff view (same component as git's, ADR 0221); then trigger the re-probe
   (`reprobe::trigger` fires on `mix.lock`, ADR 0134), send Expert the watched-files change
   for `mix.exs` and `mix.lock`, and for each `installed` entry with `present` offer "Open
   source" (`dir`) and "Docs" (C-11 item 9, locked `version`). Say "Compile is a separate
   step" with a "Compile" button (a user job); never compile automatically.
5. **Failure or cancel** (`Failed`/`Cancelled`): a rollback section per file from
   `rollback.files()`:
   - `Restorable`: "Restore mix.exs (undo the added dependency)" / "Restore mix.lock" buttons
     → `rollback.restore(file)`; an open `mix.exs` document then reloads from disk (or, if
     the edit was applied in the editor, offer the editor's undo instead and call
     `rollback.refresh()` after the save).
   - `Conflict { snapshot, current }`: "mix.exs was changed by something else since the
     dependency was added; it was left alone" plus the diff snapshot → current; no restore
     button.
   - `Unchanged`: "mix.lock is unchanged".
   - A `RestoreError::NotRestorable(state)` from a click: replace the row with `state`'s
     rendering (the file changed meanwhile).
   Call `rollback.refresh()` when the watcher reports a change to either file while the
   section is visible. List `rollback.new_deps` and `rollback.new_build` under "Downloaded
   files (kept)" with "Reveal in file tree"; never delete them.
6. **No silent rewrite (G15).** Nothing writes `mix.exs`/`mix.lock` except the explicit
   Restore buttons; closing the panel discards the offer and leaves the files as they are.
7. **Docs isolation (G15, first half).** Untrusted package docs stay sanitized Markdown
   rendered natively (C-11 items 9–10); this lane adds nothing that loads docs.
