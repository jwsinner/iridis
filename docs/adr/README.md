# Decision records

Every Iridis decision is researched and recorded here before it is acted on (spec §13.0).
The founder can overrule any record; it is then marked *superseded* with the reason.

Priorities, in order: **1. performance, 2. developer experience, 3. UI polish.**

Numbers 0001–0004 are reserved by tickets.md for the frontend spikes, the frontend
decision and the Gate A record. Other decisions start at 0005.

| # | Decision | Status |
|---|---|---|
| [0003](0003-frontend-decision.md) | Frontend: GPUI + gpui-kit | accepted (confirmed by 0004) |
| [0004](0004-gate-a.md) | Gate A: Phase A results per OS, §9 answers, Phase B ready | accepted |
| [0005](0005-interim-ci-and-repository.md) | Interim CI tiers and private GitHub repository | accepted |
| [0006](0006-hot-crate-lint-mechanism.md) | Hot-crate code rules via per-crate clippy.toml | accepted |
| [0007](0007-overnight-work-order-and-windows-demo.md) | Demo-first work order for the first session; Windows demo via hosted CI | accepted |
| [0008](0008-structural-index-parser-stack.md) | Structural index on tree-sitter 0.27 with crates.io Elixir/HEEx grammars | accepted |
| [0009](0009-highlighting-query-cursor.md) | Highlighting via range-limited QueryCursor, not tree-sitter-highlight | accepted |
| [0010](0010-index-data-layout-and-cold-scan.md) | Index data layout (interner, sorted rows) and cold-scan threads | accepted; concurrency superseded by 0072 |
| [0011](0011-process-supervision.md) | Owned-process supervision: own PTY layer, process groups/Job Objects, stop escalation timings, priority | accepted |
| [0012](0012-interim-benchmark-harness.md) | Interim percentile benchmark harness for A-10 | accepted (interim) |
| [0020](0020-rust-toolchain-1-100.md) | Rust toolchain pin 1.100.1 (needed by gpui 0.3) | accepted |
| [0021](0021-license-allowlist-additions.md) | Allow 0BSD, CC0-1.0, BSL-1.0 | accepted |
| [0030](0030-ui-shell-layout-and-state-model.md) | UI shell: Workspace entity with child entities and typed events; flat virtualized lists | accepted |
| [0031](0031-editor-buffer-and-ide-doc.md) | Demo editor buffer owned by gpui-kit EditorState until ide-doc; conflict-checked saves | accepted (interim) |
| [0032](0032-ui-theme.md) | UI theme: gpui-component default dark/light, dark by default | accepted |
| [0033](0033-demo-highlighting-and-outline-source.md) | Highlighting stays on gpui-kit; Application view from ide-index | accepted |
| [0034](0034-demo-domain-slices-fs-search-toolchain.md) | Demo domain slices in ide-fs, ide-search, ide-mix | accepted |
| [0040](0040-benchmark-frameworks.md) | Benchmarks: gungraun (instruction counts) and criterion (wall clock); gate statistics | accepted |
| [0041](0041-phase-markers-and-counting-allocator.md) | ide-perf phase markers, ring buffer, Chrome trace format, counting allocator; ide-perf is hot | accepted |
| [0042](0042-perf-gates-in-ci.md) | Where perf gates run; base vs head via worktree; nightly history and ratchet PRs | accepted |
| [0050](0050-toolchain-window-and-expert-pin.md) | Toolchain window 1.20 × OTP 29/28, 1.19 × OTP 28/27; Expert 0.2.6 pin; Mix locks and JSON in every cell | accepted |
| [0051](0051-toolchain-resolution.md) | Toolchain resolution: files first, one trusted probe; auto order; mise/asdf invocation; shims; login-shell PATH | accepted |
| [0060](0060-channel-concurrency-model.md) | Framed channel threads: acceptor + reader + writer on std, no async runtime | accepted |
| [0061](0061-channel-frame-layout-handshake-tokens.md) | Framed channel wire format: `{packet,4}` length, 16-byte header, 2 MiB default payload, binary handshake, CSPRNG single-use tokens | accepted |
| [0062](0062-channel-backpressure-and-reconnect.md) | Framed channel backpressure (block by default, drop-newest with markers), batched delivery, generation-based stale handles | accepted |
| [0063](0063-ide-runtime-is-hot.md) | ide-runtime is a hot crate | accepted |
| [0070](0070-cold-scanner-tokenizer.md) | Cold scanner: hand-written byte tokenizer plus a token walk | accepted |
| [0071](0071-cold-scanner-scope-and-coexistence.md) | Cold scanner extracts the full FileSymbols; default for the cold index, tree-sitter for open buffers | accepted |
| [0072](0072-cold-index-pipeline-parallelism.md) | Cold index pipeline: walk overlapped with scanning, parallel shard merge | accepted |
| [0080](0080-lsp-client-core.md) | LSP client core: lsp-types, one session thread, envelope-first JSON, caller-supplied versions, UTF-8 byte positions in the API | accepted |
| [0081](0081-expert-provisioning.md) | Expert provisioning: ureq on each OS's TLS stack, consent, SHA-256-verified per-version cache | accepted |
| [0082](0082-expert-process-and-restart.md) | Running Expert: toolchain via PATH without login shell; restart with exponential backoff | accepted |
| [0090](0090-exunit-payload-encoding-etf.md) | ExUnit event payloads in Erlang external term format; Rust decoder (input to A-12) | accepted |
| [0091](0091-exunit-event-schema-and-outcomes.md) | ExUnit event schema (protocol 1 v1), additive versioning, bounds, run outcomes | accepted |
| [0092](0092-exunit-formatter-build-and-loading.md) | ExUnit formatter compiled per toolchain on first use; loaded via ERL_AFLAGS and a boot hook (spec §8.7 deviation) | accepted |
| [0093](0093-exunit-project-formatters.md) | Project ExUnit formatters read statically and passed with `--formatter` | accepted |
| [0094](0094-exunit-rerun-commands.md) | Exact rerun commands for TE-04 and rerun all failed (explicit locations) | accepted |
| [0100](0100-runtime-payload-encoding-etf.md) | Runtime helper payloads in ETF (benchmarked against tagged JSON; agrees with 0090) | accepted |
| [0101](0101-runtime-helper-process-architecture.md) | Runtime helper: connection process + worker per request; host `RuntimeSession`/`RuntimeClient` | accepted |
| [0102](0102-runtime-term-bounds-and-markers.md) | Bounded terms before encoding: `'$iridis'` markers, fair-share byte budget | accepted |
| [0103](0103-runtime-secret-masking.md) | Secret masking in state snapshots: by field name, in the helper, best-effort | accepted |
| [0104](0104-runtime-methods-and-schema-versioning.md) | Runtime helper methods, typed decoding, scale guards with confirm, additive versioning | accepted |
| [0105](0105-runtime-helper-loading-erl-aflags.md) | Runtime helper loaded via ERL_AFLAGS `-pa`/`-s` with boot preload (spec §8.8.1 deviation) | accepted |
| [0106](0106-runtime-helper-shipping-committed-beams.md) | Runtime helper beams: OTP 27, committed, embedded, content-addressed cache install | accepted |
| [0110](0110-ttw-stages-and-markers.md) | Time-to-work stages and marker placement; `ide-perf` markers always recorded in the GUI; startup prefetch; perf-only trust switch | accepted |
| [0111](0111-ide-overhead-vs-toolchain-time.md) | Each TTW stage split into IDE overhead and toolchain time from toolchain spans in the trace | accepted |
| [0112](0112-perf-e2e-gui-driver.md) | `perf-e2e` GUI driver: cold/warm via `IRIDIS_DATA_DIR`, one private Xvfb, floor scenario, CI steps | accepted |
| [0120](0120-ide-doc-rope.md) | ide-doc rope: ropey 2.0.0-beta.1, the same type and features as gpui-kit's editor | accepted |
| [0121](0121-ide-doc-and-the-editor-buffer.md) | ide-doc canonical; the editor is a synchronized view whose rope the store adopts; editor owns undo; what B-02 must do | accepted |
| [0122](0122-ide-doc-versions-history-and-change-log.md) | ide-doc versions, undo groups (arena), change log with pull cursors for consumers | accepted |
| [0123](0123-ide-doc-recovery-snapshots.md) | Recovery snapshots: background writer, tick schedule, plain files with xxh3, fsync + rename | accepted |
| [0124](0124-ide-doc-encoding-line-endings-and-saving.md) | Verbatim text, BOM flag, detected line endings, xxh3 disk stamps, conflict-checked atomic saves | accepted |
| [0130](0130-trust-store-format-and-canonical-roots.md) | Trust store: one JSON file in the app-data dir, atomic writes, canonical roots (symlinks resolved, lossless `\\?\` stripping, OS-reported case), downward inheritance | accepted |
| [0131](0131-trust-enforcement-trustedproject-token.md) | "Untrusted runs nothing" by construction: `TrustedProject` token, unified `Trust` (`Trusted(token)`, `NoProject`), revocation lists runs to stop | accepted |
| [0132](0132-provisional-application-model-rules.md) | Provisional application model from `mix.exs` via the ide-index grammar: Mix root, umbrella rules, literal values, flagged guesses | accepted |
| [0133](0133-project-probe-shipping-schema-and-errors.md) | Project probe: embedded module compiled once per toolchain into the cache, JSON schema 1 with additive versioning, errors as fallback file mode | accepted |
| [0134](0134-reprobe-triggers-and-debouncing.md) | Re-probe triggers (mix.exs, lock, config, children, toolchain files) and a 250 ms clock-injected debouncer | accepted |
| [0135](0135-trust-prompt-and-application-view-states.md) | Trust prompt as a non-modal banner; Application view states provisional → probed → file mode; revoke flow (GUI contract) | accepted |
| [0140](0140-ide-fs-walker-and-ignore-engine.md) | Workspace walker: getdents/openat on Linux, std elsewhere; ignore matching by gix-ignore (parity-tested against git; GPL port rejected) | accepted |
| [0141](0141-ide-fs-tree-model.md) | Project tree: flat pre-order arena, stable entry IDs, immutable snapshots, flagged stubs for deps/build/ignored folders | accepted |
| [0142](0142-ide-fs-watcher-backend.md) | File watching: notify 9; per-directory inotify on Linux, one recursive watch on macOS/Windows | accepted |
| [0143](0143-ide-fs-debounce-storms-and-document-decisions.md) | Debounce 50/300 ms, bounded storm coalescing into subtree rescans; stamp-based decisions for open documents | accepted |
| [0144](0144-ide-fs-session-file.md) | Session file: JSON per project root, atomic writes, opaque UI state | accepted |
| [0145](0145-ide-fs-hot-crate-and-fs-walk-budget.md) | ide-fs is a hot crate; `fs.walk` ≤ 3× floor | accepted |
| [0146](0146-ide-fs-file-operations.md) | File operations: no-clobber create/rename, delete only through a confirmed request, no trash yet | accepted |
| [0147](0147-ide-index-keeps-its-walker.md) | ide-index keeps its streaming walker for now; adopts ide-fs ignore rules in a follow-up | accepted |
| [0150](0150-editor-syntax-from-one-parse.md) | Elixir tabs highlighted, folded and outlined from one ide-index parse; queries compiled off the UI thread; first-screen parse for large files; no soft wrap; index fed from editor edits (0121 step 4 deviation) | accepted |
| [0151](0151-elixir-editing-rules.md) | Own editor language provider: Elixir brackets, auto-pairs, indentation regexes; context, bracket matching, comment toggle and folds from the parse | accepted |
| [0152](0152-startup-recovery-dialog.md) | Startup recovery: triage off the UI thread, undecided snapshots held in `recovery/held/`, Restore / Discard / Decide Later dialog; snapshots dropped on clean exit | accepted |
| [0153](0153-in-app-editor-benchmark.md) | `edit.input` / `edit.open` measured by an in-app driver (`IRIDIS_PERF_EDIT`) with internal paint markers; inactive-window frame cap off under the driver | accepted |
| [0160](0160-quick-open-matcher-and-candidate-layout.md) | Quick-open: own fzf-v2-style DP scorer (vs fzf-v1, nucleo, frizbee) over struct-of-arrays candidates; narrowing levels; packed-key top-k; palette aliases | accepted |
| [0161](0161-project-search-engine.md) | Project search: own worker loop on regex-automata (vs grep-searcher), caller's file list, line-oriented matching, ide-doc overlays, deps/_build/.git opt-in; no deny.toml change for `Unlicense OR MIT` | accepted |
| [0162](0162-replace-preview-and-conflicts.md) | Replace: plan from the searched text, full preview, per-file edits applied by the caller (editor undo group or atomic disk write), refusal on any change since the search | accepted |
| [0170](0170-job-queue-and-build-coordination.md) | Job queue: one writer per build root (visible queueing), reservations for runners that spawn, Mix-lock waits shown, §8.4 job records | accepted |
| [0171](0171-expert-priority-while-user-work-runs.md) | Expert yields to user compiles/tests: dynamic lower/restore where restorable, else lowered once (Linux unprivileged); every thread and `setsid` descendant; `Background` trait in ide-mix | accepted |
| [0172](0172-compile-redundant-counter.md) | `compile.redundant`: IDE-origin compiles plus unqueued compiles in the spawn audit; reported by perf-e2e as a suite counter (budget 0) | accepted |
| [0180](0180-real-world-fixture-projects.md) | Real-world fixtures: hexpm (Apache-2.0) as `phoenix-with-deps`, elixir-ls (Apache-2.0) as `umbrella-with-deps`, pinned with deps | accepted |
| [0181](0181-fixture-cache-and-pinning.md) | `cargo xtask fixtures`: cache in `<target>/fixtures` (`IRIDIS_FIXTURES_DIR`), pinned by commit + `mix.lock` SHA-256 + deps digest, isolated Mix/Hex homes | accepted |
| [0182](0182-large-file-generator.md) | Large-file fixtures from a seeded std-only generator shared by xtask, tests and benches; outputs pinned by SHA-256 | accepted |
| [0183](0183-small-spec-fixtures.md) | Missing §11.1 fixtures: DB-free Phoenix app, per-OS generated path/platform tree, distributed (random cookie), package shapes, fault inputs | accepted |
| [0184](0184-ci-fixtures-proposal.md) | CI fetches and verifies the pinned fixtures; nightly measures on them (applied by the lead) | accepted |
| [0190](0190-gui-trust-flow.md) | GUI trust flow: store opened before the UI, nothing resolved without a folder, perf trust through an in-memory store, banner + status item, revoke with confirm, reload on focus, explicit Expert download consent | accepted |
| [0191](0191-trust-tokens-in-exunit-and-runtime.md) | `ExUnitRunner::start`, the formatter compile and `RuntimeListener::launch` require a `TrustedProject` and spawn through it | accepted |
| [0192](0192-gui-application-model-provisional-to-probed.md) | Application view: provisional model at once, probe on the pipeline thread beside Expert, re-probe on save (debounced), modules grouped by app with expansion kept across model swaps | accepted |
| [0193](0193-gui-fs-workspace-tree-and-disk-changes.md) | GUI on `FsWorkspace`: startup walk handed over from prefetch, tree keyed by `EntryId` with dimmed/lazy entries, disk checks off the UI thread (reload / conflict banner / moved / deleted), file operations with counted delete confirmation | accepted |
| [0194](0194-gui-picker-on-quickopen-and-command-palette.md) | GUI pickers on `QuickOpen` (zero allocations per keystroke) and `CommandPalette` with alias hints; commands that can't run are listed disabled with the reason; workspace focused at start | accepted |
| [0195](0195-gui-project-search-and-replace.md) | GUI project search: SEARCH navigator tab created on first use, results streamed from a search thread with open documents as overlays, replace preview with per-edit toggles and conflicts, one undo step per open file, `apply_to_disk` for closed ones | accepted |
| [0200](0200-reserved-end-lexer-patch.md) | tree-sitter-elixir lexes `end` as a reserved word via a load-time `lex_fn` wrapper (vs grammar fork, scanner per keystroke, chunked parsing): the phantom stab-clause GLR version dies at `end`, so reparses reuse subtrees again | accepted |
| [0201](0201-edit-local-symbol-refresh.md) | Edit-local symbol refresh: edits inside one factless `do … end` body shift the old facts' spans instead of re-walking the tree (vs worker-thread extraction, scanner, splicing) | accepted |
| [0202](0202-ci-index-fixture-checks-proposal.md) | CI: fixture `scan_diff` gates again (no `continue-on-error`), plus reserved-`end` and edit-local corpus checks, triggered by ide-index scanner/grammar/refresh changes | accepted |
| [0210](0210-unix-owned-trees-include-setsid-descendants.md) | Unix owned trees include `setsid` descendants (BEAM port programs): parent-PID ancestry, tracked by PID + start time (pidfds on Linux), primary members asked first; faster `/proc` scan | accepted |
| [0211](0211-unix-crash-cleanup-reaper.md) | Owned trees do not outlive an IDE crash on Unix: a reaper (this executable, entered from a constructor before `main`) started at the first spawn; Windows keeps `KILL_ON_JOB_CLOSE` | accepted |
| [0212](0212-ci-proc-beam-tests-proposal.md) | CI runs ide-proc's real-BEAM tests: a step in the Linux `toolchain` job and a path-filtered macOS job | proposed |
| [0220](0220-git-backend.md) | Git backend: gix (lower-level status APIs, in-memory stat refresh) + own marker engine; git2 rejected on licence, git CLI only as the test oracle | accepted |
| [0221](0221-git-markers-and-diff.md) | Gutter markers: xxh3 line hashes, incremental bounded-Myers windows (zero alloc, ~4k instructions per keystroke); imara-diff Histogram for whole files and the diff view | accepted |
| [0222](0222-git-status-refresh.md) | Status refresh scoped by input: entry fingerprint, re-stat of rewritten entries, ≤ 256-path partial refreshes; gix collapsed-directory workaround | accepted |
| [0223](0223-git-no-writes.md) | No repository writes or processes: in-memory index, filter drivers off by default, submodules by commit; mtime/content/event test | accepted |
| [0224](0224-git-service-and-watching.md) | Git service: one thread per repository, ide-fs watcher on the git dir with classified events, worktree batches forwarded from the project watcher | accepted |
| [0225](0225-ide-git-hot-crate-proposal.md) | ide-git is a hot crate (`perf/hot-crates.toml` text) | accepted |
| [0230](0230-hex-api-client.md) | Hex API client: hex.pm's public JSON API over ureq (ide-lsp's TLS split), generic `iridis/<version>` User-Agent, rate-limit headers honoured, `Transport` seam with recorded responses | accepted |
| [0231](0231-hex-response-cache.md) | Hex response cache: raw bodies per URL on disk, fresh 10 min (search, package) / 24 h (release), ETag revalidation, stale answers offline or rate-limited, provenance on every result | accepted |
| [0232](0232-dependency-edit-planner.md) | Dependency edit planner: own tree-sitter walk in ide-hex (ide-index untouched), style-matching insertion rules, routing to declarations, copy-only with candidates for non-literal deps, edits as byte ranges | accepted |
| [0233](0233-default-requirement-and-release.md) | Default requirement from hexpm's snippet rule (Apache-2.0), newest non-retired stable release, requirement grammar and pre-release matching as Elixir; verified against hex.pm and Elixir 1.20 | accepted |
| [0234](0234-installed-docs-and-sanitized-markdown.md) | Installed-dependency docs via `Code.fetch_docs` on `.beam` paths through `TrustedProject`; Markdown reduced to sanitized data plus escaped Markdown; HexDocs URLs as hexpm builds them | accepted |
| [0235](0235-hex-search-budget-proposal.md) | `hex.search` budget: IDE overhead above the network, p95 ≤ 2 ms on a recorded 30-package page (exact `perf/budgets.toml` text) | accepted |
| [0240](0240-expert-utf8-locale.md) | Expert starts with UTF-8 file names in any locale: `ELIXIR_ERL_OPTIONS=+fnu`, and a UTF-8 `LC_CTYPE`/`LC_ALL` on Unix when the inherited one is not; real-Expert test with negative control | accepted |
| [0241](0241-gui-language-client.md) | GUI language client: shared client per window, waker-driven drain (no poll), incremental `didChange` from the ide-doc change log throttled to 40 ms with requests flushing first, providers called back after the keystroke | accepted |
| [0242](0242-gui-diagnostics.md) | Diagnostics: byte offsets at the version Expert saw mapped through later edits, re-applied after every edit, gutter markers, one Problems store with freshness, `s2f.diag` split | accepted |
| [0243](0243-hover-docs-sanitized.md) | Hover and completion docs rendered natively after ide-hex's sanitizer (ADR 0234), capped at 24 KiB | accepted |
| [0244](0244-completion-client-filtering-and-snippets.md) | Completion: one request per word, client-side filtering with `QuickOpen`, snippets expanded with the first placeholder selected | accepted |
| [0245](0245-navigation-symbols-and-expert-status.md) | Navigation: F12/Ctrl+click into `deps/`, Navigate Back, references panel; symbols stay on ide-index; Expert state in the status bar with crash countdown, details and Restart | accepted |
| [0250](0250-phase-d-ticket-refinement.md) | Phase D refined into tickets D-01–D-04 in the Phase C format, each with *core* and *GUI* acceptance; identity by name, failed-only as explicit locations, token diff, stale-run policy | accepted |
| [0251](0251-static-test-discovery.md) | Static test discovery: cold-scanner facts plus a read-only `Scanner::exunit_decls_into` pass (tags, doctests, `use … Case`), ExUnit's name and tag rules in ide-exunit; generated/doctest/inexact names flagged | accepted |
| [0252](0252-test-identity-and-catalog.md) | Test identity = app + module + ExUnit name; `Catalog` arena with stable node IDs, tombstones, placeholders for generated tests; results shared by `Arc`, prior failures kept on cancelled/excluded reruns; 0-allocation event path | accepted |
| [0253](0253-run-targets-and-queued-test-runs.md) | Run targets → exact `mix test` commands (locations when exact, `--only test/describe/module/doctest` when a file has several modules or a line is shared; failed-only as locations); `TestJob` reserves the test build root and starts on grant | accepted |
| [0254](0254-failure-cockpit-data.md) | Failure cockpit data: imara-diff token diff of inspected left/right (4k-token cap), frames classified project/dependency/toolchain with resolved paths, tail-kept logs and console with markers, `cd … && MIX_ENV=test mix test … --seed N` reproduction | accepted |
| [0255](0255-stale-runs-on-save.md) | Stale runs on save (opt-in, off by default): 150 ms debounce, one run at a time with one coalesced follow-up, deferred while a user test is queued/running, cancelled (and re-armed) when the user starts a run, never untrusted | accepted |
| [0256](0256-s2f-test-budget-proposal.md) | Proposed `s2f.test.ide` budget: p95 ≤ 200 ms on `library` (150 ms debounce + ~3 ms core + render), exact TOML for the lead (perf/budgets.toml is protected) | accepted |
| [0260](0260-dependency-index-cache.md) | Dependency index cache: one checked file per dependency in the user cache directory, keyed by the `mix.lock` entry (with the `.hex` marker) or an `lstat` fingerprint, plus the facts version; atomic writes, 256 MiB LRU | accepted |
| [0261](0261-ide-mixlock-leaf-crate.md) | `mix.lock` parser moves to the dependency-free leaf crate `ide-mixlock`, shared by ide-hex (re-exported) and ide-index; no ide-index → ide-hex cycle | accepted |
| [0262](0262-index-open-cached-budget-proposal.md) | `index.open_cached` budget: warm-cache cold index of phoenix-with-deps, p95 ≤ 10 ms (exact `perf/budgets.toml` text) | accepted |
| [0263](0263-git-untracked-from-project-tree.md) | Git status takes untracked files from ide-fs's project tree; gix walks only unloaded directories and nested repositories; exact fallbacks; git as the randomized oracle (a gix collapse difference found) | accepted |
| [0270](0270-test-results-in-the-gui.md) | Tests in the GUI: shared catalog behind a mutex, a driver thread per run folding ≤ 1,024 events per lock, one UI wake per burst and one redraw per frame; TESTS navigator from source before trust/run; test tree prefetched in `main()` and part of `ttw.s2` | accepted |
| [0271](0271-test-gutter-markers.md) | Test gutter markers: one icon per module/describe/test line (never ran / pending / running / result), recomputed once per change, click runs that line's target | accepted |
| [0272](0272-run-dock-and-mix-commands.md) | RUN dock for test runs and Mix jobs (exact command, cwd, build root, Queued/Waiting for Mix/Finished record, bounded output via `uniform_list`); palette Mix commands through `queue.submit` with save-all first; C-05 step 8 skipped (no C-08), step 9 audit before the trace | accepted |
| [0273](0273-w2-failure-panel.md) | W2 failure panel (TEST RESULTS): `FailureView` built off the UI thread on selection, left/right with diff highlights, side-labelled clickable frames, reruns with exact commands, Rerun All Failed | accepted |
| [0274](0274-settings-file-and-extra-icons.md) | `settings.txt` (line-based, atomic, unknown keys kept) for "stale tests on save" (off by default, survives restart); 9 extra Lucide (ISC) icons via `icon_assets!` instead of the 1 MiB catalog | accepted |
| [0275](0275-s2f-test-perf-scenario.md) | `s2f.test` perf scenario: in-app save driver `IRIDIS_PERF_S2F`, budgets on split parts judged by perf-e2e, exact perf/e2e.toml text for the lead (measured `s2f.test.ide` p95 179 ms ≤ 200) | accepted |
| [0280](0280-local-windows-demo-cross-build.md) | Windows demo built on Linux: fxc bytecode extracted from the known-good published exe (verified 16-name mapping), `cargo xwin` release build in Docker with `GPUI_SHADERS_DIR`, packaged as demo.yml did (`cargo xtask demo windows`); no hosted CI | accepted |
| [0281](0281-third-party-notices-xtask.md) | Third-party notices generated from ide-ui's target dependency graph by `cargo xtask notices` (shipped licence files, deduped; vendored MIT/Apache text for the 19 crates without one); added to the demo zip | accepted |
| [0290](0290-phase-e-ticket-refinement.md) | Phase E refined into tickets E-01–E-05 in the Phase C/D format, each with *core* and *GUI* acceptance; incremental refresh part of E-02 | accepted |
| [0291](0291-runtime-runs-identity-stop-detach.md) | `RuntimeRun`: instrumented or plain launch, session/run/OS-pid identity, states that say why the helper is absent (a missing helper is never injected), detach vs stop | accepted |
| [0292](0292-incremental-runtime-refresh-reduction-stamps.md) | Incremental runtime refresh: `{reductions, message_queue_len}` stamps as dirty bits (settled supervisor stamps for CHILDREN `if_unchanged`; per-stream ETS stamps for PROCESSES deltas) | accepted |
| [0293](0293-supervision-tree-and-process-table-models.md) | Persistent `SupervisionTree` (generational ids, child key = id term hash or PID, restart detection, exited-once) and `ProcessTable` (sorted, merge-applied, interned, searchable) | accepted |
| [0294](0294-state-inspector-lazy-paths-pages-masking.md) | State inspector: STATE `path`/`offset` re-snapshots, `TermView` stitches parts, masking along paths, `Inspector` states | accepted |
| [0295](0295-runtime-source-association-staleness.md) | Runtime → source: SOURCE request (module status, object, compiled source, docs-chunk lines) and `source::link` with origin, toolchain remap and stated differences | accepted |
| [0296](0296-node-list-follows-distribution.md) | Node list: the RT-01 header follows the node table once distribution starts after attach; reconnect generations tested | accepted |
| [0297](0297-runtime-refresh-budget-proposal.md) | Proposed budgets `runtime.refresh.incremental` ≤ 10 ms, `runtime.refresh.full` ≤ 25 ms (p95, 10,000-process lab VM), `runtime.state` ≤ 10 ms, exact TOML for the lead | accepted |
| [0300](0300-tree-snapshots-share-chunks.md) | Project-tree snapshots share storage: position-independent entries in `Arc` chunks (512/128/1024), paged copy-on-write ID table, page directory for O(1) flat access, refresh splices old chunks, `TreeDelta` drives watches; one-file refresh ~25 µs at 10k and 100k | accepted |
| [0301](0301-tree-snapshot-validated-on-open.md) | Saved project trees validated on open: directory stamps taken by `fstat` before listing (racy within 2 s), checked snapshot file keyed by root, options and repository rules, ignore files re-read by digest; `ChangeSource` trait with `Restat` (Linux and fallback, tested); FSEvents and USN deferred | accepted |
| [0302](0302-git-index-stat-cache.md) | Git status keeps what it checked: in-memory index timestamp set to a whole pass's start (racy-git), held copy kept for a byte-identical index, stat data saved per index checksum and restored on open | accepted |
| [0303](0303-index-project-cache.md) | Project files in the index cache: one entry per root (format kind 3 plus per-file `lstat` fields taken before the read), checked on the workers in runs of 32, opt-in `with_project_cache` | accepted |
| [0304](0304-open-warm-budget-proposal.md) | `open.warm` budget: saved-tree open of phoenix-with-deps, p95 ≤ 1.0 ms (exact `perf/budgets.toml` text) | accepted |
| [0310](0310-warm-jobs-yield-to-user-jobs.md) | Warm-on-open jobs make way for user jobs: user jobs overtake queued warm compiles; a running warm compile is promoted where priority can be restored, else requeued at once if younger than 3 s or after up to 3× its run time (`WarmYield::bounded`, measured against wait and requeue); a warm `deps.get` is never stopped | accepted |
| [0311](0311-warm-on-open-scope-and-chaining.md) | Warm on open: off by default, trusted only, `deps.get` only when files show a missing or outdated dependency, `envs` default `["dev"]`, one step at a time through the queue, skipped when the user compiled | accepted |
| [0312](0312-dependency-fetch-transaction.md) | Dependency fetch as one transaction: snapshot before the edit, `deps.get` through the job queue as a user job with a start hook stamping both files, outcome with output, exit, lock diff and installed deps; tested against a local signed Hex repository | accepted |
| [0313](0313-rollback-attribution.md) | Rollback: a file is restorable only while it is exactly what this operation left (mix.exs: the edit's stamp; mix.lock: Mix's, if Mix started from the snapshot and waited for no other Mix); re-checked when writing; downloads listed, not removed | accepted |
| [0314](0314-warm-on-open-budget-proposal.md) | Warm-on-open budgets on `phoenix`: `warm.first_run` p95 ≤ 1.5 s (first run after the warm-up, toolchain included) and `warm.yield.handover` p95 ≤ 500 ms (exact `perf/budgets.toml` text; GUI scenario `warm-phoenix` proposed) | accepted |
| [0320](0320-git-in-the-gui.md) | Git in the GUI: ide-git in the app, discovery (filter drivers only when trusted) and the status service off the UI thread, badges and CHANGES rows built by one coalesced background job, branch item in the status bar | accepted |
| [0321](0321-aux-view-in-the-editor-area.md) | Diffs (unstaged, staged, changed on disk) and package pages replace the editor area, rendered by gpui-component's `Diff` from ide-git's unified text parsed off the UI thread | accepted |
| [0322](0322-change-markers-in-the-gutter.md) | Change markers in the gutter decoration strip and overview ruler, `LineMarkers` updated per edit, full diffs off-thread with a version check; click opens the diff at the hunk; Alt+F5 / Shift+Alt+F5 | accepted |
| [0323](0323-session-through-the-session-store.md) | Session through `ide_fs::session::SessionStore`: per-tab view strings (line:col selection, scroll), layout lines, saves throttled to one per second and synchronous on quit | accepted |
| [0324](0324-icon-navigator-tabs.md) | Navigator tabs become icons with tooltips (six tabs fit 180 px), the active one's name beside them | accepted |
| [0325](0325-files-context-menu.md) | Files context menu: right-click selects, then New File/Folder, Rename, Delete, Reveal in File Manager, Copy (Relative) Path, Open Changes | accepted |
| [0326](0326-hex-client-and-packages-navigator.md) | Hex in the GUI: one lazily built `HexClient`, PACKAGES navigator with 250 ms debounced search and superseded answers dropped, provenance, installed list; recorded responses for debug builds | accepted |
| [0327](0327-add-dependency-preview-and-apply.md) | Add dependency: form defaults, whole-file diff preview, apply as one editor edit (re-checked) or atomic write, trusted only; `dependency_added` is the C-13 hook | accepted |
| [0328](0328-git-repository-perf-scenario.md) | perf-e2e in a git repository: harness fields `git`/`git_modify`, scenario `ttw-library-git` (`ttw.s1.git`, `ttw.s2.git`), exact perf/e2e.toml text for the lead; no budget until `ttw.s1` has one | accepted |
| [0330](0330-highlighting-without-query-compile.md) | Highlighting without a run-time query compile: `highlights.scm` (48 patterns, Elixir + HEEx) as Rust rules over the tree, the query engine a test-only oracle (identical spans on all fixtures and phoenix-with-deps); preparation 82–180 ms → ~25 µs, per-window cost −76% | accepted |
| [0331](0331-perf-e2e-gpu-mode.md) | perf-e2e `--gpu software\|intel\|system` and `--shader-cache warm\|cold`; the app records its adapter in the trace, the harness checks it; GPU runs are not budget evidence | accepted |
| [0332](0332-floor-without-ide-work.md) | The floor is exec + GPUI init + one window + one frame of one line of text, no IDE work; proposed `perf/e2e.toml` for `ttw-floor` and `launch.cold`'s floor | accepted |
| [0333](0333-gpui-startup-breakdown.md) | GPU floor (~43 ms) broken down: `vkCreateDevice` 13, naga WGSL ×2 7, pipelines 7, Vulkan instance 5, GPUI init ~6; harness Xvfb `-noreset` (7–8 ms per run removed); upstream recommendations for GPUI | accepted |
| [0340](0340-runtime-workspace-gui-threading.md) | Runtime workspace in the window: one run per window, a ticker on the UI thread (poll/status), every helper call on a worker with models swapped by pointer; the build root reserved through the job queue while the VM boots; the first look waits for the project's application | accepted |
| [0341](0341-iex-in-a-minimal-terminal.md) | Run in IEx in a minimal terminal (vt100 0.18, MIT) in the CONSOLE tab, instead of waiting for C-06: PTY reader/writer threads, DSR/DA replies, xterm key encoding, bracketed paste, scrollback, resize | accepted |
| [0342](0342-console-output-buffer.md) | CONSOLE bottom tab: the app's output in a 4 MiB line buffer (ANSI stripped across chunks), reader threads, a virtualized list; helper diagnostics fed to `note_output` only while starting | accepted |
| [0343](0343-runtime-view-in-the-editor-area.md) | RUNTIME view as an editor-area aux view: RT-01 header and banners, SUPERVISION / PROCESSES / NODES tabs, details and state inspector in a 400 px right column | accepted |
| [0344](0344-state-inspector-off-thread.md) | State inspector: snapshot polled and decoded on a worker with a cancel flag and generation, Loading after 100 ms, Snapshot anyway with confirm, masked by default and Reveal only on click; nothing logged or saved | accepted |
| [0345](0345-runtime-source-links.md) | Runtime → source: one `source` request per navigation, `source::link` with the editor's dirty buffers, module lines refined from the file, toolchain files opened read-only | accepted |
| [0346](0346-runtime-refresh-perf-scenario.md) | perf-e2e `runtime-otp-lab-10k` from the GUI's refresh span (`IRIDIS_PERF_RUNTIME` driver, phases 25–31, `--scenarios-file`); exact perf/e2e.toml, budgets comment and fixture manifest text for the lead | accepted |
| [0350](0350-saved-tree-on-the-open-path.md) | Folders open from the saved tree (`open_with(…, Persist)`, re-stat); tree and index caches under `IRIDIS_DATA_DIR` when set; the tree saved on quit | accepted |
| [0351](0351-workspace-index-service-in-the-gui.md) | Workspace index in the GUI: one worker per folder, started after `ttw.s1`, ≤ 4 threads, one app-wide `DepCache` (project entry on), rebuilt on `mix.lock`/`deps.*`/sources, published by one pointer swap; phase `index.workspace_ready` | accepted |
| [0352](0352-syntactic-navigation-from-the-workspace-index.md) | Ctrl+T over the workspace index; go to definition falls back to a syntactic match (aliases, nested modules, `__MODULE__`, `Module.fun`) when Expert is not ready or finds nothing, labelled syntactic | accepted |
| [0353](0353-warm-reopen-perf-scenario.md) | perf-e2e `fixture_project` (fetched fixture with `deps/`, hard links), 2.1 s racy wait for warm scenarios; proposed `ttw-phoenix-cold`/`ttw-phoenix-warm` scenarios for perf/e2e.toml; no budget change | accepted |
| [0354](0354-warm-open-watches-after-the-first-tree.md) | Linux warm open publishes the validated tree first, then adds the per-directory watches and re-stats once (watches cost 4.4 ms against 0.9 ms of validation on phoenix-with-deps) | accepted |
| [0360](0360-formatting-route-expert-then-runner.md) | Formatting route: Expert first, an IDE-owned `mix format` runner (`format.exs`, never compiles, JSON result) as fallback, hedged after 1 s; 20 s / 5 s (on save) limits; nothing cached | accepted |
| [0361](0361-format-as-one-minimal-edit.md) | A formatter's result as one minimal undoable edit (line-diff plan off the UI thread, version check, cursors follow the code, CRLF kept); Format Selection by hunks; the highlighter reparses only the changed regions (5 lines in 10k: ~100 → 5 ms) | accepted |
| [0362](0362-format-on-save.md) | Format on save: off by default; format then save once (one D-04 test run); failures save as typed with a notice; 5 s deadline; only Ctrl+S | accepted |
| [0363](0363-formatting-commands-and-feedback.md) | Formatting commands: Shift+Alt+F, Ctrl+K Ctrl+F, palette entries, status-bar notices naming the route, Show Formatter Output | accepted |
| [0364](0364-format-time-budget.md) | `format.time` budget: IDE overhead of Format Document on large-file-10k, p95 ≤ 16 ms (measured 5.3–5.4 ms); exact perf/budgets.toml and manifest text | accepted |
| [0370](0370-macos-gui-launch-environment.md) | A Finder launch gets what a login shell would add, from files at startup: missing `path_helper`/Homebrew/MacPorts/Nix/`~/.local/bin` dirs appended to `PATH`, `LC_CTYPE=en_US.UTF-8` when no locale is set; `ide_mix::launch_env` is the resolver C-14 extends; login shell stays the last resort | accepted |
| [0371](0371-metal-shaders-build-time.md) | macOS: GPUI's Metal shaders compiled at build time (Xcode's `metal`, probed before the build with the fix spelled out); `--runtime-shaders` (feature `macos-runtime-shaders`) only when asked | accepted |
| [0372](0372-macos-app-shell.md) | macOS app shell: application and Edit menus (Quit asks the Workspace about unsaved files), ⌘K ⌘I, ⌘⌫ deletes in Files, palette shortcuts as Mac glyphs, resident memory via `proc_pidinfo` | accepted |
| [0373](0373-check-macos-from-linux.md) | `cargo xtask check-macos`: clippy `-D warnings` for aarch64/x86_64-apple-darwin on Linux with stub `cc`/`ar` and empty Metal placeholders, no Apple SDK; workspace clean on both | accepted |
| [0374](0374-demo-macos-app-bundle.md) | `cargo xtask demo macos` on the Mac: prerequisite checks, release build for the host arch (or universal), `Iridis.app` (min macOS 12.0), notices, README, sample project beside the app, ad-hoc `codesign`, `ditto` zip, `--smoke` trace | accepted |
