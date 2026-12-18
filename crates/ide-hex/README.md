# ide-hex

Hex package discovery, docs and the `mix.exs` dependency edit planner for Iridis (tickets
C-11 and C-12; C-13 adds fetch and rollback). UI-independent: plain data, byte offsets,
no UI types. Everything here works in **untrusted** projects except
`docs::fetch_installed_docs`, which needs a `TrustedProject` (spec §9.2, G9).

| Module | What | Decisions |
|---|---|---|
| `api` | `HexClient`: search, package, release; provenance on every result; disk cache; rate limits | ADR 0230, 0231 |
| `version` | `Version`, `Requirement` (parse, match as Elixir), `default_requirement` | ADR 0233 |
| `lock` | `MixLock` (text, never evaluated), `ProjectDeps`, `InstalledStatus` | — |
| `docs` | HexDocs URLs, `fetch_installed_docs` (`Code.fetch_docs`, trusted), `sanitize` | ADR 0234 |
| `planner` | `analyze`, `plan_add`, `targets`, `default_target`, `mix_command` | ADR 0232 |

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

## Tests

`cargo test -p ide-hex` runs everything offline: recorded hex.pm responses in
`tests/data/hex` (provenance in `tests/data/README.md`), the §11.1 package fixtures in
`fixtures/packages`, a property test for insertions. Network checks are `#[ignore]`:

```sh
cargo test -p ide-hex --test client --test default_requirement -- --ignored
. ~/.local/iridis-toolchains/env.sh
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-hex --test elixir -- --nocapture
```

The Elixir tests read docs from a compiled module through `Code.fetch_docs`, compare the
requirement grammar and pre-release matching with `Version`, and check that insertions
into `mix format`ted fixtures stay formatted.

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
