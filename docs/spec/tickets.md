# Iridis — Build Tickets

**Revision:** 0.2 · 18 December 2026 (0.2: CI restructured into local, self-hosted and hosted tiers; Linux development machine)  
**Companion to:** Iridis — Elixir IDE — Product & Alpha Specification, revision 0.4 (the "spec")  
**Audience:** Founder and the coding agents implementing the IDE  
**Pacing:** Personal project, no dates. Tickets define order, scope and exit criteria.

---

## 0. How to use this document

**For agents.** Work one ticket per branch and pull request. Before writing code:

1. Read the ticket, every spec section it cites, and §3 (Engineering standard).
2. If the ticket touches a hot path (§3.4), write the speed-of-light analysis (§3.3) in the PR description **first** and stop for review if the floor or target looks wrong.
3. If anything in the ticket is ambiguous or contradicts the spec, stop and record a question under the ticket's **Questions** heading instead of guessing. A spec contradiction is a spec bug; do not resolve it silently.

**Definition of done (every ticket):**

- `just check` passes locally (Tier 0) and the merge gate passes on the Linux runner (Tier 1). Tickets whose acceptance criteria name more than one OS (or "all OSes") are **cross-OS**: they also need Tier 2 green and, for performance or GUI criteria, a Tier 3 reference run on macOS and Windows before they count as done (§3.5).
- All budgets the ticket names pass (§3.5); no unwaived regression on any other budget.
- No changes to protected paths (§3.6) unless the ticket explicitly says so.
- `cargo deny check` passes (§2).
- New public types and modules have doc comments stating their invariants.
- The PR description contains: ticket ID, budgets touched, benchmark table (before/after, achieved ÷ floor where applicable), and any capability-matrix rows changed.

**Decision authority (founder instruction, 18 December 2026; spec §13.0).** The lead agent (Claude) makes decisions without waiting for the founder, including those this document marks "Owner: founder", "founder decision", "founder-reviewed" or lists in §9. Every decision is researched first and recorded in `docs/adr/`: the alternatives, how each scores against the priorities (**1. performance, 2. developer experience, 3. UI polish**, in that order), the choice and the reasoning. The founder can overrule any decision and ask for a specific ticket to be changed; the record is then marked *superseded*. Protected paths (§3.6) are changed only by the lead agent as a recorded decision, never by an implementing agent as a side effect of another ticket. When an implementing agent hits a question (step 3 above), the lead agent answers it with a recorded decision instead of leaving the ticket blocked.

**Ticket status:** `ready` (fully specified), `blocked` (dependency or founder decision open), `epic` (to be split into `ready` tickets after its prerequisites land). Only `ready` tickets are worked.

**Detail level.** Phase A is fully specified. Phases B–C are specified with the frontend decision (A-06) as their main open dependency. Phases D and E are refined into tickets (ADRs 0250, 0290); Phase F is epics, refined after A-14.

---

## 1. Decisions folded into this document

These change or extend spec 0.4. They are folded into spec 0.5 after A-14 (§8 lists the exact spec edits).

| # | Decision | Status | Effect |
|---|---|---|---|
| T1 | **Frontend decided by spike.** GPUI + gpui-component (native Rust) is spiked first (A-04). Tauri + CodeMirror is spiked only if GPUI fails a P0 criterion (A-05). The founder decides in A-06. | Spike | Replaces the confirmed Tauri frontend until A-06. Phase B tickets are written frontend-specific only after A-06. |
| T2 | **Headline performance metrics are the two loops the founder feels:** time to work (open project → working) and save → feedback. Keystroke latency and footprint are secondary budgets. | Adopted | §3.2 |
| T3 | **Performance is designed against the hardware floor**, not profiled afterwards: speed-of-light analysis before code, achieved ÷ floor reported, deterministic instruction and allocation counts in CI, hot-crate lint rules. | Adopted | §3.3–3.5 |
| T4 | **As fast or faster than named comparators** on matched workloads: VS Code + Expert, Zed + Expert, IntelliJ IDEA + its current Elixir plugin. Baselines measured in A-03. | Adopted; comparator list to confirm (§9) | §3.2 |
| T5 | **IDE never adds compile work.** No IDE-initiated compiles except opt-in warm-on-open; user-triggered compiles and tests take priority over Expert's background compile; VMs are kept warm (IEx `recompile`, Phoenix code reloader) rather than restarted. | Adopted | C-05, C-08, C-10 |
| T6 | **Stale-test runs on save** (`mix test --stale`) promoted from P1 to alpha, opt-in. | Adopted (ADR 0004): new P0 TE-05 | D-04 |
| T7 | **Cold workspace index may use a purpose-built scanner** instead of tree-sitter, if A-10 shows tree-sitter is far above the floor. Tree-sitter stays for open buffers. | Conditional | A-10, A-10b |
| T8 | **Licensing kept open for charging later:** permissive-only dependencies, no GPL/AGPL code, sole copyright until a contributor policy exists. | Adopted | §2 |
| T9 | **UI-independent core.** All domain logic lives in crates with no UI dependency, so the frontend can change without touching the core, and a future paid module can be a separate crate. | Adopted | §4 |

---

## 2. Licensing guardrails (keeping every licensing option open)

The project may ship as open source (permissive or copyleft), source-available (for example the Functional Source License) or a paid product. Nothing decided now may close any of those options.

- **Dependency allowlist, enforced from A-01** by `cargo deny` (Rust) and an equivalent check for any JavaScript or Elixir code shipped: MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, MPL-2.0 (unmodified, file-level), OFL-1.1 (fonts only). Anything else fails CI and needs a founder decision.
- **No GPL, LGPL, AGPL or SSPL code in the shipped application.** In particular, Zed's editor, terminal, workspace and other GPL crates are not used or copied; GPUI itself is Apache-2.0. Agents must not paste code from GPL projects, even small excerpts. This includes ports and translations: rewriting GPL source in another language (for example git's `wildmatch.c` or `dir.c` in Rust) is a derivative work and is banned too. Match GPL tools' behaviour from their documentation and black-box tests, or use a permissively licensed crate.
- **Expert is downloaded at runtime, not bundled** (spec §8.3). It's Apache-2.0 either way, but this keeps the distributable free of a separately-versioned component.
- **Copyright stays with the founder** until a contributor policy exists. Before accepting outside contributions, choose between a CLA (allows relicensing) and DCO (does not). Until then, no outside code is merged.
- **No license-check, account or payment infrastructure now.** Charging later needs only: clean licensing, the crate boundaries in §4, and a name the founder can register as a trademark. Building payment plumbing before a product exists is the opposite of subtraction.
- **Third-party notices** are generated from the dependency graph at build time (F-02).
- **Open legal question:** the copyright status of code written mostly by AI agents is unsettled in several jurisdictions, which affects how enforceable any license (including a paid one) would be. Keep the founder's design, review and edit history in the repo (ADRs, PR reviews). Get legal advice before relying on licensing revenue.

---

## 3. Engineering standard: performance

### 3.1 Principle

Every hot path is designed from the minimal work the hardware must do, and then built to stay close to that floor. Profiling confirms a design; it doesn't replace one. Rigor is scoped: it is mandatory for code on a path listed in `perf/budgets.toml` and optional elsewhere.

### 3.2 Headline metrics

**Time to work (TTW).** Measured from the user's intent ("open project") to each stage, cold (first-ever open, empty caches) and warm (reopen):

| Metric | Stage reached when |
|---|---|
| `ttw.s1` | Window up, workspace restored, last file visible and editable |
| `ttw.s2` | Syntactic navigation ready across workspace and deps: outline, symbol search, test tree, jump to module |
| `ttw.s3` | Semantic navigation ready (Expert answers definition) |
| `ttw.s4` | First test or app run possible |

**Save → feedback (S2F):**

| Metric | Measured until |
|---|---|
| `s2f.diag` | Diagnostics for the saved change are shown |
| `s2f.test` | Result of the selected test (or stale set) is shown |
| `s2f.app` | Running Phoenix app or IEx session reflects the change |

**Every TTW and S2F metric is split** into *IDE overhead* (time the IDE adds) and *toolchain time* (Mix, compiler, Expert). IDE overhead is gated by budgets. Toolchain time is tracked, not gated, with one exception: a compile the IDE caused that the user didn't ask for (`compile.redundant`) is a regression.

**Comparators.** A-03 measures the same TTW and S2F metrics for the comparators in T4 on the same fixtures and hardware. Budgets for `ttw.*` and `s2f.*` are then set to **no worse than the best comparator** on each metric, and tighter where the floor allows.

**Secondary budgets** (initial values; provisional until A-04 measures the platform floor):

| Metric | Initial budget |
|---|---|
| `edit.input` keystroke to pixels | p95 ≤ 1 frame at the display refresh rate |
| `edit.open` cached 10k-line file to first highlighted paint | p95 ≤ 16 ms |
| `index.reparse` incremental reparse, 3k-line file | p95 ≤ 2 ms |
| `index.cold` cold structural index, Phoenix fixture incl. deps | ≤ 3× floor (floor from A-10) |
| `search.quickopen` warm first results | p95 ≤ 16 ms |
| `search.project` full-text project search | ≤ 2× ripgrep on the same corpus |
| `launch.cold` process start to interactive window | ≤ 500 ms native; measured floor + 100 ms if webview |
| `mem.idle` idle footprint, excluding BEAM and Expert | ≤ 150 MiB native; ≤ 300 MiB webview |
| `compile.redundant` IDE-caused compiles not requested by the user | 0 |

### 3.3 Speed-of-light analysis (template)

Required in the PR description, before code, for any ticket touching a path in `perf/budgets.toml`:

```text
Operation:          <what, at what scale; name the fixture>
Data volume:        <bytes, items, files>
Minimal work:       <passes over data, bytes touched, syscalls, allocations, IPC hops>
Hardware bounds:    <memory bandwidth, SSD sequential/random read, syscall cost,
                     page-fault cost, cache sizes; cite the reference machine>
Floor:              <computed lower bound, with arithmetic shown>
Target:             <≤ k × floor, and the budget name it satisfies>
Data layout:        <arrays/SoA/arena/interned IDs chosen, and why the hot loop
                     touches only the bytes it needs>
Known overheads:    <what the design adds above the floor, and why it is accepted>
```

The benchmark for the ticket reports **achieved ÷ floor**. A result that meets the absolute budget but sits far above the floor (≥ 10×) is a design review trigger.

### 3.4 Hot crates and code rules

Crates marked hot in `perf/hot-crates.toml` (initially `ide-doc`, `ide-index`, `ide-search`, `ide-proc`, `ide-ui` render paths) get stricter rules, enforced by clippy `disallowed-types`/`disallowed-methods` and review:

- **Disallowed without a justification comment approved in review:** `HashMap`/`HashSet` with `String` keys; `Arc<Mutex<_>>` and `RwLock` on hot paths; `Box<dyn Trait>` in inner loops; `.clone()` of collections; `format!`/`to_string` in loops; per-item heap allocation; per-file task or thread spawning.
- **Defaults:**
  - Interned `u32` IDs for module, function, path and atom names; strings stored once in an arena.
  - Read-mostly tables as sorted arrays with binary search; dense integer-keyed tables as plain `Vec`s.
  - Struct-of-arrays where a loop reads one field across many items.
  - Indices into arenas instead of pointer graphs.
  - Files read with one syscall into a reused buffer (or memory-mapped for large cold scans); one pass where possible.
  - Bounded work queues; batching across files rather than tasks per file.
- **Allocation discipline:** steady-state hot operations (keystroke, reparse, delta apply, quick-open query) allocate nothing; asserted by tests using a counting allocator.
- **Concurrency:** parallelism only where the speed-of-light analysis shows a CPU-bound floor; I/O-bound work is batched, not fanned out.

### 3.5 Measurement and CI

Development happens on the founder's Linux machine; the founder's macOS and Windows machines are used for testing. Hosted CI minutes are limited, so performance work never runs on hosted runners. Checks run in three tiers:

| Tier | Where | What | When |
|---|---|---|---|
| **0 — Local** | Wherever the agent or founder works (Linux) | `just check`: format, clippy, unit tests, allocation tests, instruction counts for touched benchmarks | Before opening or updating a PR |
| **1 — Merge gate** | Self-hosted runner on the founder's Linux machine | Authoritative instruction counts and allocation counts (base vs head), wall-clock micro-benchmarks, Linux build and tests, `cargo deny` | Every PR; required to merge |
| **2 — Cross-OS** | Hosted runners (macOS, Windows), path-filtered, superseded runs cancelled | Build and tests only, no performance jobs | On merge to `main`, plus a weekly scheduled run |
| **3 — Reference runs** | Founder's Linux, macOS and Windows machines via `just perf-e2e` | End-to-end traces (`ttw.*`, `s2f.*`, `launch.cold`, `edit.open`, `edit.input`), hardware counters, GUI smoke tests | Linux nightly on the runner; macOS and Windows weekly and at every milestone exit |

| Measurement | Tool | Gate |
|---|---|---|
| Instruction counts | Callgrind-based Rust benchmarks (native on Linux) | Fail on > 1% regression vs base |
| Allocation counts | Counting-allocator tests | Fail on any increase in steady-state allocations |
| Wall-clock micro | Statistical benchmarks, base vs head, same machine, multiple iterations | Fail on statistically significant regression > 5% |
| End-to-end traces | App phase markers, scripted runs on fixtures | Absolute budgets per OS |
| Hardware counters | `perf` on Linux; Instruments on macOS; WPA/ETW on Windows | Report; investigate changes > 10% |
| External latency | High-speed capture or a hardware latency tester | `edit.input`, at milestone exits |
| Comparators | Same TTW/S2F scripts against T4 editors | Budgets track best comparator, at milestone exits |

**Why the merge gate runs on the founder's machine:** results that block a merge must come from an environment agents don't control. Agents run Tier 0 themselves, but their reported numbers are informational only.

**Runner setup on the shared Linux machine** (documented in `perf/machines.md`, protected):

- The runner runs as its own OS user; agent sessions cannot write to its configuration, work directory or the benchmark harness.
- Wall-clock jobs run on CPU cores reserved for the runner (cpuset), with the performance frequency governor and turbo disabled for the job's duration, and are queued so they never overlap each other or a heavy local build. Instruction and allocation counts are unaffected by machine load.
- Cross-OS reference runs on macOS and Windows use the same `just perf-e2e` script and commit results to `perf/results/<os>/` through a founder-reviewed PR.

**Platform parity (D1) is unchanged.** Developing on Linux does not make Linux the primary platform: Tier 2 must be green on all three OSes before a milestone exits, and A-04 must be run on all three.

**Ratchet.** When a reference result beats its budget by more than 10% across seven consecutive runs, a PR is opened tightening the budget (founder approves). A regression requires a waiver entry in `perf/waivers.toml` naming the ticket that will remove it; waivers expire after 30 days.

**If the repository becomes public,** Tier 2 can move to every PR, because standard hosted runners are free for public repositories. Performance stays on the founder's machines either way: hosted runners are too noisy for wall-clock results.

### 3.6 Protected paths

Changes to these paths require the founder's review (CODEOWNERS) and are never made by an agent as a side effect of another ticket:

- `perf/` (budgets, hot-crate list, waivers, machine docs, benchmark harness configuration)
- `benches/` thresholds and fixture sizes
- `fixtures/`
- `deny.toml`, `LICENSE*`, `NOTICE*`
- `.github/workflows/` (or the CI configuration directory), `CODEOWNERS`
- `docs/spec/` and this ticket document

An agent that believes a budget is wrong records it under the ticket's **Questions** heading with measurements; it does not edit the budget.

---

## 4. Workspace layout

UI-independent core crates, one UI crate (T9). Names are working names.

| Crate | Responsibility | Depends on UI? |
|---|---|---|
| `ide-doc` | Document store: rope, versions, undo groups, recovery snapshots, encoding/line endings | No |
| `ide-index` | Structural index (ST-01): tree-sitter for open buffers, cold scanner or tree-sitter for workspace, symbol tables | No |
| `ide-search` | Quick-open fuzzy matching, project text search | No |
| `ide-fs` | Workspace walk, ignore rules, watchers, conflict detection | No |
| `ide-proc` | Owned-process supervision, PTY, process groups/Job Objects, priority control | No |
| `ide-mix` | Toolchain resolution, trust store, project probe, job queue, build coordination | No |
| `ide-lsp` | LSP client, Expert provisioning | No |
| `ide-exunit` | Formatter injection, test model, rerun logic | No |
| `ide-runtime` | Framed channel, runtime helper protocol, node list | No |
| `ide-hex` | Hex search, metadata cache, `deps` edit planner, fetch/rollback | No |
| `ide-git` | Git CLI integration | No |
| `ide-perf` | Phase markers, trace export, counting allocator (test builds) | No |
| `ide-ui` | Frontend chosen in A-06 | Yes |
| `helper/` | Erlang runtime helper (spec §8.8.1) | n/a |
| `formatter/` | ExUnit formatter, per Elixir minor (spec §8.7) | n/a |

Rule: no crate except `ide-ui` may depend on a UI framework, and `ide-ui` contains no domain logic. Cross-crate APIs pass interned IDs and plain data, not UI types.

---

## 5. Ticket template

```text
### <ID> — <title>
Status:      ready | blocked (<by>) | epic
Depends on:  <ticket IDs>
Spec:        <spec sections / P0 IDs>
Crates:      <crates this ticket may change>   Must not touch: <paths>
Budgets:     <budget names from perf/budgets.toml, or "none">
Goal:        <one paragraph: what exists when this is done>
Scope:       <bulleted list of what to build>
Out of scope:<what not to build, even if tempting>
Acceptance:  <commands and observable results; each must be checkable by CI or a script>
Deliverable: <code, report, ADR, capability-matrix rows>
Questions:   <filled in by the implementer when blocked>
```

---

## 6. Phase A — Architecture spikes (fully specified)

Phase A produces measurements and decisions, plus the core crates' first working slices. Spike code that fails its gate is deleted, not kept "for later".

### A-01 — Repository, CI and guardrails
**Status:** ready · **Depends on:** — · **Crates:** workspace root · **Budgets:** none

**Goal:** A private repository where every later ticket's definition of done can be checked automatically on all three OSes.

**Scope:**
- Cargo workspace with the empty crates from §4; `rust-toolchain.toml` pinning stable Rust.
- `justfile` with `check` (Tier 0) and `perf-e2e` (Tier 3, stub for now).
- Self-hosted runner on the founder's Linux machine (Tier 1) set up per §3.5: own OS user, reserved cores for benchmark jobs, merge-required status. Runs build, `cargo fmt --check`, `cargo clippy -D warnings`, tests and `cargo deny` on every PR.
- Hosted macOS (arm64) and Windows (x86_64) build-and-test workflow (Tier 2) on merge to `main` and weekly, with path filters and cancellation of superseded runs.
- `deny.toml` with the §2 allowlist; `cargo deny check` in CI.
- `CODEOWNERS` covering §3.6 protected paths.
- `clippy.toml` with the §3.4 disallowed types/methods, applied to crates listed in `perf/hot-crates.toml`.
- `docs/adr/` with a template; `docs/spec/` containing spec 0.4 and this document.
- Capability matrix skeleton: `capabilities/matrix.toml` (rows from spec §4.1) and a CI job that renders it to Markdown.

**Out of scope:** benchmark harness (A-02), any product code.

**Acceptance:**
- A PR adding a GPL-licensed dependency fails `cargo deny`.
- A PR using `HashMap<String, _>` in a hot crate fails clippy.
- A PR touching `perf/` requests the founder's review.
- Tier 1 is green on every PR and Tier 2 is green on macOS and Windows for the empty workspace.
- An agent session on the same machine cannot modify the runner's configuration or work directory (verified by attempting it).

### A-02 — Performance harness
**Status:** ready · **Depends on:** A-01 · **Crates:** `ide-perf`, `perf/`, `benches/` · **Budgets:** none (creates them)

**Goal:** The §3.5 measurement layers exist before the first hot code does.

**Scope:**
- `perf/budgets.toml` schema: metric name, fixture, percentile, OS, threshold, floor (optional), unit; populated with §3.2 initial values.
- Callgrind-based instruction-count benchmark runner, usable locally (Tier 0) and authoritative on the Linux runner (Tier 1): base vs head, > 1% regression fails.
- Statistical wall-clock benchmark runner on the Linux runner, base vs head on reserved cores with the frequency governor fixed for the job.
- Counting global allocator for test builds plus a test macro asserting allocation counts for a closure.
- `ide-perf` phase markers: a zero-cost-when-disabled API (`mark(Phase::TtwS1)`) writing to a lock-free ring buffer; trace export to a file in a documented format.
- `just perf-e2e`: one script that runs end-to-end scenarios on any of the three OSes and writes results to `perf/results/<os>/`; nightly on the Linux runner, manual on macOS and Windows.
- `perf/waivers.toml` with expiry handling; ratchet job (§3.5) opening PRs.

**Acceptance:**
- A deliberately slowed sample function fails the instruction-count gate.
- A deliberately allocating sample fails the allocation test.
- The ratchet job produces a correct PR against synthetic nightly data.
- `mark()` compiles to nothing with tracing disabled (checked by instruction count).

### A-03 — Fixtures and comparator baselines
**Status:** ready · **Depends on:** A-01 · **Crates:** `fixtures/`, `perf/comparators/` · **Budgets:** none (sets targets)

**Goal:** Know exactly how fast the comparators are on our workloads before setting `ttw.*` and `s2f.*` budgets.

**Scope:**
- Fixtures per spec §11.1, plus two large real-world open-source Elixir projects (license-reviewed) for scale: one Phoenix application and one umbrella, each with dependencies fetched.
- A large-file fixture (≥ 50k lines of Elixir) and a 200k-line stress file.
- Measurement protocol for T4 comparators: scripted launch, open project, open file, first symbol search, first go-to-definition, save → diagnostics, save → single-test result. Timing via screen capture with frame timestamps or the editors' own logs where reliable. Cold (caches cleared, documented how per editor) and warm.
- Results table in `perf/comparators/results.md` per OS on reference machines.

**Acceptance:**
- Each comparator × fixture × metric has at least 5 runs with median and spread.
- `perf/budgets.toml` `ttw.*`/`s2f.*` entries updated (founder-reviewed) to no worse than the best comparator.

### A-04 — GUI spike: GPUI + gpui-component
**Status:** ready · **Depends on:** A-01, A-02, A-03 (fixtures); items 6–7 need A-07 and A-09 · **Crates:** `spikes/gpui/` (deleted or promoted after A-06) · **Budgets:** `launch.cold`, `edit.input`, `edit.open`, `mem.idle` (measured, not yet gated)

**Goal:** Decide whether a native GPUI frontend meets the spec's P0 UI needs on all three OSes, with measurements.

**Scope (each item reported pass/fail per OS):**
1. Window, menus, native file dialog; cold launch to interactive window measured.
2. Virtualized file tree of the large Phoenix fixture (≥ 10k entries) scrolling at display refresh rate.
3. gpui-component editor: open Elixir and `.heex` files; Elixir highlighting via tree-sitter-elixir; HEEx and `~H` via tree-sitter-heex injection; edit, undo/redo, selection, clipboard, basic multi-cursor; 50k-line and 200k-line fixtures.
4. IME: CJK composition and dead keys on each OS.
5. Keystroke latency (`edit.input`) via internal markers and one external measurement per OS.
6. Terminal: PTY via `ide-proc` (A-07) rendered with `alacritty_terminal`; run `iex`, Ctrl+C, colors, resize.
7. LSP: hover and go-to-definition from Expert (via A-09) rendered in the editor.
8. Screen reader probe: what VoiceOver, NVDA and Orca can read of the editor and file tree.
9. Linux: X11 and Wayland; HiDPI and fractional scaling on all OSes.
10. Binary size and idle memory.
11. License check: every crate pulled in passes `cargo deny` (no Zed GPL crates).

**Out of scope:** styling, theming beyond a default, any feature beyond the list.

**Acceptance:** `docs/adr/0001-frontend-gpui-spike.md` with the pass/fail table, measurements vs §3.2 budgets and A-03 comparators, gaps found in gpui-component's editor (with an estimate of whether each gap is a fix, a contribution upstream, or a rebuild), and GPUI version pinned.

### A-05 — GUI fallback spike: Tauri + CodeMirror
**Status:** blocked (runs only if A-04 fails a P0 item that cannot be fixed) · **Depends on:** A-04 · **Budgets:** same as A-04

**Goal:** The same measured comparison for the confirmed spec 0.4 stack.

**Scope:** spec §8.2 Gate A items, measured against the same list as A-04, with WebKitGTK measured explicitly. Includes the document delta protocol prototype (spec §8.2) and binary IPC for bulk data.

**Acceptance:** `docs/adr/0002-frontend-tauri-spike.md` in the same format as A-04.

### A-06 — Frontend decision
**Status:** blocked (A-04, and A-05 if run) · **Owner:** founder

**Goal:** One frontend, chosen on measurements. Record in `docs/adr/0003-frontend-decision.md`: choice, why, accepted gaps and their mitigation tickets, GPUI or Tauri version pin. If GPUI is chosen, the spec's document-delta protocol (§8.2), its UI↔host contract generation (spec ticket A-10) and the Lezer/HEEx items are dropped, because editor and core share one process. If Tauri is chosen, they are added here as tickets B-02a (delta protocol and contracts) and B-02b (Lezer HEEx).

### A-07 — Owned-process supervision and PTY
**Status:** ready · **Depends on:** A-01 · **Crates:** `ide-proc` · **Budgets:** none

**Goal:** Start, signal, prioritize and clean up child processes identically on three OSes. UI-independent.

**Scope:**
- Spawn with argument arrays; process group/session (macOS, Linux) and Job Object (Windows) per owned tree.
- PTY spawn (`portable-pty` or equivalent, license-checked) with resize and Ctrl+C delivery.
- Graceful terminate → bounded escalation → kill for the whole owned tree.
- Process priority control (lower/restore) for an owned process (`setpriority` on Unix, priority class on Windows) for C-05.
- `epmd` handling per spec §1.3: never killed, excluded from leak checks.

**Acceptance (all OSes):**
- Test: start `iex -S mix phx.server` on the Phoenix fixture (with esbuild/tailwind watchers), stop it, assert no owned processes remain; `epmd` still running.
- Test: Ctrl+C in a PTY-hosted `iex` reaches the BEAM break handler.
- Test: priority lowered and restored on a running child, verified via OS APIs.

### A-08 — Toolchain resolution and window
**Status:** ready · **Depends on:** A-07 · **Crates:** `ide-mix` · **Budgets:** none

**Goal:** Resolve the project's toolchain and fix the supported-cell matrix (spec §2.4).

**Scope:**
- Resolution: explicit paths, inherited environment, mise, asdf; static parse of `.tool-versions`/`mise.toml` for untrusted projects; execution of version managers only behind a trust flag.
- Toolchain doctor output (paths, versions, provenance, problems) as data.
- Fix the matrix cells (Elixir N and N−1, two newest OTP majors each) and pin Expert in `capabilities/matrix.toml`.
- Detect whether supported Mix versions lock concurrent compilation; record the row.
- Confirm standard-library JSON encoding is available in every cell (for the project probe).

**Acceptance:** CI matrix jobs install each cell and the doctor reports it correctly; an out-of-window toolchain is reported with a reason.

### A-09 — Expert provisioning and LSP client core
**Status:** ready · **Depends on:** A-07, A-08 · **Crates:** `ide-lsp` · **Budgets:** none (measured)

**Goal:** A UI-independent LSP client talking to a pinned Expert.

**Scope:** download with consent flag, checksum verification, per-version cache, user override path; spawn via `ide-proc`; initialize handshake; position-encoding negotiation; didOpen/didChange/didSave driven from `ide-doc` versions; definition, hover, completion, diagnostics; request cancellation and stale-response discard; crash detection and restart.

**Acceptance:** integration tests against the library and Phoenix fixtures on every supported cell: definition and hover answer correctly on a dirty document; killing Expert mid-request yields a clean error and successful restart; `ttw.s3` toolchain time recorded.

### A-10 — Structural index and cold-scan floor
**Status:** ready · **Depends on:** A-01, A-02, A-03 · **Crates:** `ide-index`, `ide-doc` (minimal rope for tests) · **Budgets:** `index.reparse`, `index.cold`

**Goal:** ST-01 (spec §4) working, and a measured answer to T7.

**Scope:**
- Speed-of-light analysis (§3.3) for cold indexing of the large Phoenix fixture including `deps/`: total bytes, storage read throughput, memory bandwidth, floor.
- tree-sitter-elixir/heex incremental parsing for open documents; extraction of modules, functions/macros with arity and visibility, clauses with ranges, `defdelegate`, `@callback`/`@spec`/`@type` names, `describe`/`test` blocks, `~H` regions, `deps` list literal.
- Symbol table with interned IDs and sorted arrays (§3.4).
- Cold index of the whole workspace with tree-sitter, measured as achieved ÷ floor.
- Parse-conformance corpus run (stdlib, Phoenix, Ecto and other license-permitted sources): no crashes, extraction matches expectations on a golden subset.

**Acceptance:** `index.reparse` budget met; cold-index achieved ÷ floor reported; golden tests pass on all OSes; zero steady-state allocations on reparse of an unchanged region (allocation test).

### A-10b — Purpose-built cold scanner
**Status:** blocked (runs only if A-10 reports tree-sitter cold indexing above 5× floor) · **Depends on:** A-10 · **Crates:** `ide-index` · **Budgets:** `index.cold`

**Goal:** A single-pass tokenizer over raw bytes that extracts the same module/function/clause/test boundaries as A-10 without building a syntax tree.

**Scope:** correct handling of strings, charlists, all sigil delimiters and modifiers, heredocs, interpolation nesting, comments, `do`/`end` and `fn`/`end` nesting, keyword `do:` forms, and unicode identifiers. Batched over files with reused buffers.

**Acceptance:** output identical to A-10 extraction on the full conformance corpus (differential test); `index.cold` ≤ 3× floor; instruction-count benchmark in CI.

### A-11a — Framed channel library
**Status:** ready · **Depends on:** A-01 · **Crates:** `ide-runtime` (channel module) · **Budgets:** none

**Goal:** The host side of spec §8.5's framed channel, shared by the ExUnit formatter and the runtime helper.

**Scope:** loopback listener on an ephemeral port; one-time token via environment variables; token-authenticated first frame; length-prefixed frames with a maximum size; version/capability handshake; request and cancellation IDs; timeouts; backpressure; explicit dropped/truncated markers; reconnect invalidating stale handles.

**Acceptance:** property tests for framing (split/merged reads, oversized frames, garbage input); an unauthenticated client is dropped; a slow consumer applies backpressure without unbounded memory growth (allocation and memory tests).

### A-11 — ExUnit formatter proof
**Status:** ready · **Depends on:** A-07, A-08, A-11a · **Crates:** `ide-exunit`, `formatter/` · **Budgets:** none (measured)

**Goal:** Structured test events from an unmodified project (spec §8.7).

**Scope:** formatter compiled per supported Elixir minor; injection via `ELIXIR_ERL_OPTIONS -pa` and `--formatter`, alongside the project's formatters; events and seed streamed over the framed channel; run/cancel; exact rerun command reconstruction for both TE-04 rerun actions.

**Acceptance:** on every supported cell, library and umbrella fixtures produce correct pass/fail/skip/invalid events with seed; the project's files are byte-identical before and after.

### A-12 — Runtime helper proof
**Status:** ready · **Depends on:** A-07, A-08, A-11a · **Crates:** `ide-runtime`, `helper/` · **Budgets:** none (measured)

**Goal:** A launched dev VM reporting bounded supervision data to the host (spec §8.8).

**Scope:** Erlang helper compiled with the oldest supported OTP; loaded via `-pa`, started via `-s`; loopback connection with one-time token; payload encoding decision (ETF decoded in Rust vs JSON) with a benchmark; children of one supervisor and one bounded `sys:get_state` snapshot; detach cleanup; firewall-prompt check on all OSes.

**Acceptance:** OTP fixture: children list and state snapshot match `:observer`-visible truth; helper absent from the user's deps and build output; no firewall prompt on any OS; unauthenticated connection rejected.

### A-13 — Time-to-work instrumentation
**Status:** ready · **Depends on:** A-02, A-04 (or the chosen frontend's spike shell) · **Crates:** `ide-perf`, spike shell · **Budgets:** `ttw.s1`, `ttw.s2`, `launch.cold` (measured)

**Goal:** TTW stages measured end to end in the spike shell, with each stage split into IDE overhead and toolchain time.

**Scope:** markers at process start, first frame, workspace restored, file visible, syntactic index ready, Expert ready, first runnable; floor analysis for `ttw.s1` (process exec + UI init + session read + one-screen highlight); scripted nightly run.

**Acceptance:** nightly report for all three OSes with stage timings, floor, IDE overhead and comparator best from A-03.

### A-14 — Gate A decision record
**Status:** blocked (A-01 to A-13) · **Owner:** founder

Record in `docs/adr/0004-gate-a.md`: results per OS, frontend decision (A-06), supported cells, Expert pin, payload encoding, cold-scanner decision, founder answers to §9, and the list of spec 0.5 edits (§8). Phase B tickets for the chosen frontend move from `blocked` to `ready`.

---

## 7. Phases B–F

### 7.1 Phase B — Dependable editing shell ◆

All B tickets: **Status** `ready` since Gate A passed on 2026-12-18 (ADR 0004; frontend GPUI). Core-crate parts of B-01, B-03, B-04 and B-05 can start after A-10 because they are UI-independent.

### B-01 — Document store
**Depends on:** A-10 · **Crates:** `ide-doc` · **Spec:** ED-01, UX-02 · **Budgets:** `edit.input` (core share), `edit.open`

**Goal:** The canonical text model for every open document.

**Scope:** speed-of-light analysis; rope (adopt an existing permissive crate or write one, justified by the analysis); versions; undo groups; line-ending and encoding preservation; recovery snapshots written off the input path; external-change detection hooks for B-06.

**Acceptance:** zero steady-state allocations per single-character insert (allocation test); recovery after a simulated crash restores unsaved text exactly; round-trip of CRLF/LF/mixed and BOM files byte-identical; `edit.open` core share within budget on the 50k-line fixture.

### B-02 — Editor integration
**Depends on:** A-14, B-01 · **Crates:** `ide-ui` · **Spec:** ED-01–ED-03, C0 · **Budgets:** `edit.input`, `edit.open`

**Goal:** The chosen editor component bound to `ide-doc` and `ide-index`: Elixir and HEEx highlighting, folding, indentation, bracket matching, comment toggle, multi-cursor, breadcrumbs with clause context, gutter markers.

**Acceptance:** `edit.input` and `edit.open` budgets met on all OSes on reference machines; IME tests from A-04 pass; HEEx partial-tag fixtures highlight correctly; the gaps recorded in A-04/A-06 are either fixed or have a ticket.

### B-03 — Workspace walk and file tree
**Depends on:** A-10 (core), A-14 (UI) · **Crates:** `ide-fs`, `ide-ui` · **Spec:** ED-04 · **Budgets:** `ttw.s1`, new `fs.walk` (set from speed-of-light analysis)

**Goal:** Enumerate the workspace honoring ignore rules at close to the filesystem's metadata throughput, and show it in a virtualized tree.

**Scope:** speed-of-light analysis (directory entries, syscalls per entry per OS); batched walk with ignore rules; `deps/` and `_build/` handled per spec; tree rendering only the visible rows; create/rename/delete/reveal.

**Acceptance:** `fs.walk` ≤ 3× floor on the large fixtures; tree scrolls at display refresh rate; delete asks for confirmation; ignore rules match `git check-ignore` on the fixtures.

### B-04 — Quick-open and command palette
**Depends on:** B-03, A-10 · **Crates:** `ide-search`, `ide-ui` · **Spec:** UX-01, C0 · **Budgets:** `search.quickopen`

**Goal:** File, module, function and test quick-open plus a command palette with aliases.

**Scope:** speed-of-light analysis; precomputed candidate arrays (paths, interned symbol names) with a cache-friendly fuzzy matcher; incremental narrowing as the user types; ranking stable across keystrokes.

**Acceptance:** `search.quickopen` met on the large fixtures; zero allocations per keystroke after warm-up; palette finds "iex" by aliases "repl" and "console".

### B-05 — Project search and replace
**Depends on:** B-03 · **Crates:** `ide-search`, `ide-ui` · **Spec:** ED-04 · **Budgets:** `search.project`

**Goal:** Full-text and regex search with preview-before-replace, at ripgrep-class speed (the ripgrep crates are permissively licensed and may be used).

**Acceptance:** `search.project` ≤ 2× ripgrep CLI on the same corpus; replace shows a full preview and applies as one undoable operation per file; dirty buffers are searched from `ide-doc`, not disk.

### B-06 — Session restore, watchers and conflicts
**Depends on:** B-01, B-03 · **Crates:** `ide-fs`, `ide-doc`, `ide-ui` · **Spec:** ED-04, UX-02, G8 · **Budgets:** `ttw.s1`

**Goal:** Reopen exactly where the user left off, as fast as the floor allows, and never lose a change to an external edit.

**Scope:** session file read before the first frame where possible; visible file loaded and highlighted first, everything else after; OS file watchers with debounce; compare/reload/keep for externally changed dirty buffers.

**Acceptance:** `ttw.s1` warm within budget and at most the A-13 floor plus the budget's allowance; G8 passes; a watcher storm (10k files changed by `git checkout`) doesn't stall the UI.

### B-07 — Themes, fonts, keybindings
**Status:** done (2026-12-18, with U-01; ADRs 0451, 0452, 0454): light/dark/system themes with a WCAG AA test, OS fonts with family/size settings applied live, zoom, `keymap.txt` rebinding, per-OS defaults, a keyboard-reachability test · **Depends on:** B-02 · **Crates:** `ide-ui` · **Spec:** C0, UX-03 · **Budgets:** none

**Goal:** Light/dark themes, configurable font family/size, rebindable keys, per-OS default shortcuts, visible focus, contrast checks.

**Acceptance:** contrast check on both themes passes WCAG AA for text; every command is reachable by keyboard.

**Checkpoint ◆ (end of B):** a syntax-aware editor good enough to edit simple Elixir libraries daily.

### 7.2 Phase C — Real Elixir workflow ◆

**Status (2026-12-18):** B-01 to B-06 are done, core and GUI (session restore through `SessionStore`, compare view and Files context menu landed with ADRs 0323–0325). C-01, C-02, C-04, C-05 and C-09 are done, core and GUI (C-09 GUI: ADRs 0320–0322). C-11 and C-12 are done, core and GUI (ADRs 0326–0327), except native rendering of installed-dependency docs (C-11 asks for it; HexDocs at the locked version opens in the browser instead). C-08 and C-13 are done, core and GUI (ADRs 0310–0314, 0400–0403; budgets `warm.first_run` and `warm.yield.handover` on `phoenix`; the `warm-phoenix` perf-e2e scenario is proposed in ADR 0403). C-07 is done, core and GUI (ADRs 0360–0364; `format.time` budget applied). C-14 is done, core and GUI (ADRs 0380–0387), Linux verified on a clean account; macOS and Windows await the founder's checks (`docs/demo/README-macos.md`, `README-windows.md`). C-03 is done (ADRs 0420–0424). C-06 is done, core and GUI (ADRs 0410–0416). C-15 is done, core and GUI (ADRs 0440–0445; the manifest description change is proposed in ADR 0445); it also moved the package view's Add Dependency into a footer that does not scroll (ADR 0444, part of U-01). C-10 is done, core and GUI (ADRs 0470–0474; the `s2f-app-phoenix` scenario, the `s2f.app.ide` and `vm.restart` budgets and their manifest entries are proposed in ADRs 0472–0473). Not started: B-07.

### C-01 — Trust store and flow
**Depends on:** A-08 · **Crates:** `ide-mix`, `ide-ui` · **Spec:** §9.2, G9 · **Budgets:** none

**Goal:** Spec §9.2 trust table, enforced in code: untrusted projects run nothing.

**Acceptance:** G9 test: opening an untrusted fixture spawns no process except the IDE's own (verified via `ide-proc` audit log and OS process listing); revoking trust stops owned processes.

### C-02 — Project probe and application model
**Depends on:** C-01, A-08 · **Crates:** `ide-mix` · **Spec:** MX-01, §8.4 · **Budgets:** `ttw.s2` (provisional view), new `probe.time` (measured)

**Goal:** Provisional app model from files alone, then the trusted probe's model, re-probed on `mix.exs`/`mix.lock`/config change.

**Acceptance:** umbrella and single-app fixtures produce correct app lists, source paths and deps; probe output unaffected by noisy Mix output; nonstandard project falls back to file mode.

### C-03 — Application browser
**Status:** done (2026-12-18; ADRs 0420–0424, `docs/perf/c-03-app-browser.md`; the perf-e2e metrics of ADR 0424 are proposed) · **Depends on:** C-02, A-10, B-02 · **Crates:** `ide-ui` · **Spec:** NV-01, §3.2 · **Budgets:** `ttw.s2`

**Acceptance:** app → module → function/arity → clause tree for all fixtures, populated within `ttw.s2` cold; selecting opens the source; macro-generated entries labeled once Expert reports them.

**Done (2026-12-18).** The Application view is built from the workspace index (P-06) and the application model (provisional, then probed): an immutable model built on the background executor and swapped in by pointer, rows virtualized, a substring filter and keyboard navigation (ADRs 0420, 0422). Clauses come from parsing a file when one of its modules is first opened, or from the editor's parse of an open buffer (ADR 0421). Expert 0.2.6 reports macro-made definitions only through `workspace/symbol` (an empty query with `minQueryLength: 0`); those the index lacks are shown in italics with a *macro* tag (ADR 0423). New phase `app.browser_ready`; `ttw.s2` now waits for it, so stage 2 includes `deps/`: library cold 82.7 → 118.4 ms, phoenix-with-deps cold 903 → 139 ms, umbrella-with-deps 471 → 107 ms (software, paired). No change in `launch.cold`, `ttw.s1` or `edit.input`. A unit test builds the full tree for every committed fixture. Deferred: clause counts before a module is opened (ADR 0421 option A); compiler-reported definitions when Expert is not running; Expert's answer size on phoenix-with-deps (not measured).

### C-04 — Language features
**Depends on:** A-09, B-02 · **Crates:** `ide-lsp`, `ide-ui` · **Spec:** LS-01–LS-04 · **Budgets:** `s2f.diag` (IDE overhead)

**Goal:** Definition, references †, completion, hover, signature help †, Problems panel (Expert only), code actions †, with workspace symbol search over ST-01 merged with Expert. Syntactic go-to-module from ST-01 works before Expert is ready (TTW stage 2), labeled as syntactic.

**Acceptance:** G2, G3 pass; `s2f.diag` IDE overhead within budget; capability-matrix rows filled for every cell.

### C-05 — Job runner and build coordination
**Depends on:** A-07, C-01 · **Crates:** `ide-mix`, `ide-proc` · **Spec:** MX-03–MX-05, T5 · **Budgets:** `compile.redundant`, `s2f.test` (IDE overhead)

**Goal:** Run Mix jobs correctly and never add or slow compile work.

**Scope:** per-build-root queue; visible queued/waiting states; Expert's process priority lowered while a user-triggered compile or test runs, restored afterwards; Mix-lock awareness per A-08; job records per spec §8.4; `compile.redundant` counter (any IDE-started compile not requested by the user or warm-on-open).

**Acceptance:** with a test run and an Expert recompile overlapping on the Phoenix fixture, the test's wall time is measurably closer to its solo time than without priority control (report both); `compile.redundant` = 0 across the end-to-end suite.

### C-06 — Run dock, IEx and terminal
**Depends on:** A-07, B-02 · **Crates:** `ide-ui`, `ide-proc` · **Spec:** RE-01, RE-02, MX-04 · **Budgets:** none new

**Acceptance:** G4 passes; stack-frame links open the right file and line in workspace and dependency sources; output buffers bounded with visible truncation (G10); run configs never persist secret values.

*Refined by ADRs 0410–0416.* **Done (2026-12-18), core and GUI.** New crate `ide-term` on `alacritty_terminal` =0.26.0 (Apache-2.0; the PTY stays ide-proc's): the TERMINAL tab (tabs, the user's shell in the project root, toolchain PATH in trusted folders, selection and copy/paste, mouse reporting, bounded 10,000-line history with an "older output dropped" badge), IEx in the CONSOLE on the same terminal (vt100 retired), stack-frame links in RUN, CONSOLE and terminals (workspace files editable; dependency, Elixir and OTP sources read-only), run configurations (Mix task / IEx / program, env, directory; secret values never written, asked once per session; trust and the job queue). Untrusted folders: no terminal starts by itself, a started one gets no toolchain PATH. G4 gated test passes (IEx run configuration in a PTY, env and secret reach the VM, saved file has no secret, frame link resolves, stop leaves nothing). 50 MB flood: UI timer p99 ≤ 24 ms late; `ttw.s1`, `edit.input` unchanged. Proposed: `ide-term` hot crate, `terminal.flood.ui_lateness` budget (ADR 0416). Details: `docs/perf/c-06-terminal.md`.

### C-07 — Formatting
**Depends on:** C-04, C-01 · **Crates:** `ide-lsp`, `ide-mix` · **Spec:** ED-05 · **Budgets:** new `format.time` (IDE overhead)

**Acceptance:** Expert formatting by default; `mix format -` fallback with stdin filename picks the right `.formatter.exs` in umbrella subdirectories and with `import_deps`/plugins; failure leaves the buffer unchanged.

*Refined by ADRs 0360–0364.* **Done (2026-12-18), core and GUI.** Expert first when it is ready and holds the buffer's version; otherwise, on `null`/error, or after a 1 s hedge, an IDE-owned runner (`ide-mix` `format::mix_format`, `elixir/format.exs`) that resolves the formatter as `mix format --stdin-filename` does (umbrella `subdirectories`, `import_deps`, plugins) but never compiles and starts no listeners (on 1.18/1.19 `mix format` compiles when a plugin is not loaded; `--no-compile` exists only from 1.20). The result is one minimal undoable edit (ide-doc `Reformat`, version-checked, cursors mapped, CRLF kept; the highlighter reparses only the changed regions). Format Selection keeps the hunks touching the selected lines (Expert 0.2.6 has no range formatting). Format on save is off by default, formats then saves once (one D-04 run), and saves as typed on failure. Commands: Shift+Alt+F, Ctrl+K Ctrl+F, palette, Show Formatter Output. `format.time` IDE overhead p95 5.3–5.4 ms on `large-file-10k` (proposed budget 16 ms). Gated tests on Elixir 1.19.7 and 1.20.5 with OTP 27–29. Details: `docs/perf/c-07-format.md`.

### C-08 — Warm on open
**Depends on:** C-01, C-02, C-05 · **Crates:** `ide-mix` · **Spec:** T5 · **Budgets:** `ttw.s4`

**Goal:** Opt-in setting: for a trusted project, start `deps.get` (if needed) and a background dev compile as soon as the project opens, at reduced priority, so the first run doesn't wait.

**Acceptance:** with warm-on-open enabled, `ttw.s4` on the cold Phoenix fixture is reduced by at least the compile time when the user starts their first run after normal orientation time (scripted delay documented); disabled by default; never runs on untrusted projects.

*Refined by ADRs 0310–0311, 0314.* **Core** (`ide-mix`, done): `warm::{WarmSettings, deps_check, plan, start}` takes the `TrustedProject` (no token, no spawn); `deps.get` only when files show a missing or outdated dependency; `envs` default `["dev"]` (opt-in `"test"`), one step at a time through the C-05 queue as `Origin::WarmOnOpen`; user jobs overtake queued warm jobs, and a running warm compile is promoted for a user job on its build root, or on Linux without `CAP_SYS_NICE` requeued at once if younger than 3 s, else after up to 3× its run time; a warm `deps.get` is never stopped. Measured "time to first run" (open → first `mix run` finished, scripted delay) on and off on `phoenix`: `docs/perf/c-08-c-13.md`. **GUI** (`ide-ui`, done, ADRs 0400–0403): opt-in setting with a per-folder override (Warm-Up on Open…), start in the trusted flow after the toolchain and probe, status-bar item and muted RUN dock rows that show the hand-over to a user run, perf driver `IRIDIS_PERF_WARM` and markers `run.first_run_start`/`run.first_run_done`; `warm.first_run` p50 455 / p95 905 ms in the GUI vs 12.7 s with the warm-up off (`docs/perf/c-08-c-13-gui.md`); the `warm-phoenix` scenario text for `perf/e2e.toml` is proposed in ADR 0403.

### C-09 — Git basics
**Depends on:** B-02, B-03 · **Crates:** `ide-git`, `ide-ui` · **Spec:** VC-01 · **Budgets:** none new

**Acceptance:** branch, dirty files, gutter change markers, diff view; status refresh after external `git` commands; no repository writes.

### C-10 — Fast iteration loop
**Depends on:** C-06 · **Crates:** `ide-mix`, `ide-ui` · **Spec:** T5 · **Budgets:** `s2f.app`

**Goal:** Saving never restarts a running VM. "Recompile" action in an IEx session sends `recompile` to that session; Phoenix dev servers rely on their code reloader; the IDE shows when the running app has picked up the change (via helper events where instrumented, or reloader log output).

**Acceptance:** on the Phoenix fixture, save → app reflects change measured for `s2f.app`; no VM restart in the end-to-end suite unless the user requested it.

*Refined by ADRs 0470–0474.* **Done (2026-12-18), core and GUI.** Saving runs nothing; the session's badge records it ("saved · Recompile" for IEx, "saved · next request" for Phoenix). The IDE learns that the running VM loaded a change from Mix's own compile pub/sub (`ide-runtime::mix_events`: loopback listener, Elixir 1.18 and 1.19+ formats, matched to the session by the VM's OS pid), with console output as the fallback for compile errors, `:noop` and older Elixir (`ide-mix::reload`). Nothing runs in the user's VM and the helper is unchanged. "Recompile in IEx" (palette, console header, terminal tab) types `recompile` only at an empty `iex(N)>` prompt and needs a trusted folder; Phoenix relies on its code reloader. Badges show *reloaded · 0.16 s*, *compile error* (with the file) or *compiled elsewhere*, plus a status-bar notice on the outcome. `s2f.app` on phoenix: IDE overhead p95 70 ms on software and 71 ms on Intel (load 7–25). The rest is the Phoenix compile in the VM: 120–135 ms at low load (total p50 164–187 ms), 147–245 ms under load. `vm.restart` (new suite counter) is 0. Gated IEx test on Elixir 1.19 and 1.20: `recompile` → compile event in 9–129 ms, no restart. Proposed: the perf-e2e scenario, `s2f.app.ide` p95 ≤ 100 ms on phoenix, `vm.restart` = 0 on e2e-suite, and a `ctrl-alt-r` keybinding for U-01. Details: `docs/perf/c-10-iteration.md`.

**Checkpoint ◆ (end of C):** daily driver for a real Phoenix project.

### 7.3 Phase C2 — Package explorer (W12)

### C-11 — Hex discovery and docs
**Depends on:** C-01, B-02 · **Crates:** `ide-hex`, `ide-ui` · **Spec:** PK-01, W12 steps 1–3, 5 · **Budgets:** new `hex.search` (IDE overhead above network)

**Acceptance:** package search, release list, metadata with fetch time; version-specific HexDocs open in the system browser (native frontend) or an isolated no-capability webview (Tauri); installed-dependency docs from `Code.fetch_docs` rendered as sanitized Markdown; default requirement verified against the hex.pm configuration snippet for ≥ 1.0 and 0.x packages.

### C-12 — Dependency edit planner
**Depends on:** A-10, C-02 · **Crates:** `ide-hex`, `ide-index` · **Spec:** PK-02, W12 steps 4–6

**Acceptance:** spec §11.1 package fixtures: literal `deps` lists get a style-matching insertion; already-declared packages route to the declaration; non-literal `deps` show the copyable tuple and candidate locations without editing; preview text is byte-identical to the applied edit.

### C-13 — Fetch and rollback
**Depends on:** C-12, C-05 · **Crates:** `ide-hex`, `ide-mix` · **Spec:** PK-02, W12 steps 7–8, G14, G15

**Acceptance:** G14 and G15 pass; snapshot/restore follows W12 step 8 exactly, including the external-edit-during-fetch fixture.

*Refined by ADRs 0312–0313.* **Core** (`ide-hex::fetch`, done): `DepTransaction` snapshots `mix.exs` and `mix.lock` before the edit, runs `mix deps.get` through the C-05 queue as a user job (stamps taken right before Mix starts), and returns the output, exit status, real lock diff and installed deps, or a `Rollback` that restores a file only while it is exactly what this operation left and lists downloads without removing them. G14/G15 core lines pass against real Mix and Hex with a local Hex repository (`crates/ide-hex/tests/fetch.rs`, gated), including an external `mix.exs` edit during a stalled download and a lock rewritten while the fetch is queued. **GUI** (`ide-ui`, done, ADR 0402): Add Dependency snapshots before the write and runs `mix deps.get`; a fetch panel in the editor area shows progress and output, then lock rows and diff, installed packages (source, docs) and Compile as a separate step, with re-probe and Expert notified; on failure or cancel a per-file Restore that a watcher-driven refresh turns into a conflict when the file changed elsewhere.

### C-14 — Toolchain doctor and installer
**Status:** done 2026-12-18, core and GUI (ADRs 0380–0387; Linux clean-account install → `mix test` verified; macOS and Windows to be checked by the founder) · **Depends on:** C-01, A-07 (toolchain resolution, ADR 0051) · **Crates:** `ide-mix` (or a new `ide-toolchain`), `ide-proc`, `ide-ui` · **Spec:** §8.4, F-01 "first-run toolchain doctor" (brought forward) · **Budgets:** none on the open path (detection must not delay `ttw.s1`); new `toolchain.detect` (IDE overhead, measured)

**Why (founder, 2026-12-18):** installing Elixir and Erlang/OTP correctly is a common first hurdle. The IDE should check that they are available and, if not, install them and do the PATH work so Elixir runs properly.

**Goal:** a project opens with a working Elixir/OTP, or with one click to get one, on Linux, macOS and Windows, without root and without touching the user's shell files unless they ask.

**Scope:**
- Detection off the UI thread: the project's `.tool-versions` / `mise.toml` / `.elixir-version`, asdf, mise, Homebrew, the official Elixir installer's directory, then the login-shell PATH. GUI apps launched from Finder or the Start menu do not inherit the shell PATH; coordinate with the macOS prep lane's decision on this.
- A doctor view: what was found, versions, where each came from, mismatches with the project's requested versions, and whether Expert supports that OTP.
- Install, only with the user's consent: prebuilt OTP and Elixir, never a source compile by default. Research and record in an ADR the sources and their trust and verification: the official `install.sh` / `install.bat` flow, builds.hex.pm, erlef/otp_builds, and the erlang.org Windows installer. Install per user under the IDE's data directory or the official installer's location. Show progress, verify checksums or signatures where available, allow cancel, and roll back a partial install.
- The IDE resolves PATH and environment for every process it starts (mix, IEx, Expert, tests, runs) from the chosen toolchain. "Add to my shell profile" is a separate opt-in that shows the exact lines first.
- Trust: installing a toolchain is the user's action, not the project's. An untrusted project's `.tool-versions` may pick a version to suggest, but nothing is downloaded or run without an explicit click (G9).

**Acceptance:** on a clean user account per OS (Linux checked here; macOS and Windows on the founder's machines), opening the library fixture with no Elixir installed leads to a working `mix test` through the install flow; an existing asdf/mise/Homebrew install is found and used as is; detection adds nothing to `ttw.s1`; a cancelled or failed install leaves nothing half-installed on PATH; no shell file changes without the opt-in.

*Refined by ADRs 0380–0387.* New crate `ide-toolchain`: prebuilt OTP and Elixir in the official installer's layout (`~/.elixir-install`), SHA-256 verified (27 digests pinned for the window's tested pairs, the publisher's list otherwise; ADR 0381), staged and committed by rename with rollback (ADR 0382); selection from the project's version files as a suggestion (ADR 0383); doctor model (ADR 0384); resolution falls back to an installed pair only when nothing else is usable, so every spawned process gets its `PATH` from it (ADR 0385); shell-profile opt-in with exact lines, backup and remove (ADR 0386); GUI doctor view, banner, status item, Hex/Rebar step (ADR 0387). Measurements: `docs/perf/c-14-toolchain.md`. Not built: uninstall, sigstore verification, musl/source builds.

### C-15 — Remove a dependency
**Status:** done, core and GUI (2026-12-18; ADRs 0440–0445, `docs/perf/c-15-remove-dep.md`) · **Depends on:** C-12, C-13 (core and GUI), P-06 (workspace index) · **Crates:** `ide-hex`, `ide-ui` · **Spec:** PK-02 (extended), W12 · **Budgets:** none new (planning is off the UI thread, like C-12)

**Why (founder, 2026-12-18):** "being able to remove dependencies from that panel would be helpful."

**Goal:** remove a declared dependency from the PACKAGES panel or the package view, with the same preview, transaction and rollback as adding one.

**Scope:**
- **Planner (ide-hex).** Removing the dependency's tuple from a literal `deps` list is a minimal, style-preserving edit. It handles:
  - commas and trailing comments;
  - the last entry;
  - multi-line tuples;
  - `only:`/`runtime:` options;
  - umbrella apps, where removal comes from the chosen app's `mix.exs`.
- A non-literal `deps` gets no edit: show the declaration's location.
- The preview text must be byte-identical to the applied edit, as in C-12.
- **Usage check.** Before removing, check the workspace index (P-06) for references to the dependency's modules in project code. Warn with the count and the first few locations, and let the user continue.
- **Still required.** If the dependency is required by another declared dependency, warn that it stays in `mix.lock` as a transitive dependency.
- **Lock cleanup.** Apply the edit, then run `mix deps.unlock --unused` through the C-05 queue as a user job, inside `DepTransaction` (C-13). Show the lock diff (removed and changed entries).
- **Restore.** Restore is offered on failure, with the same conflict rules as C-13. Leave `deps/<name>` on disk unless the user ticks "also delete deps/<name>" (`mix deps.clean <name>`).
- **Gating.** Trusted folders only, as for adding (G9).
- **GUI.**
  - A Remove action on declared rows in PACKAGES (context menu and button).
  - A Remove button in the package view for a declared package.
  - The confirm step's primary action is visible without scrolling, per U-01.

**Acceptance:**
- Fixtures cover first, middle and last entries, a commented entry, a multi-line tuple, an umbrella child, and a non-literal `deps`. Each has its preview and applied text compared byte for byte.
- A gated test with real Mix and a local Hex repository removes a dependency, then `mix.lock` no longer has it unless another dependency needs it.
- Restore brings back `mix.exs` and `mix.lock` byte-identical.
- The usage warning appears when project code calls the dependency.

### 7.4 Phase D — ExUnit cockpit (W2) ◆

Refined from the epics by [ADR 0250](../adr/0250-phase-d-ticket-refinement.md). Each ticket has
a **core** part (`ide-exunit`, plus small additive APIs elsewhere) and a **GUI** part
(`ide-ui`, scheduled by the lead). The core part is done when its acceptance lines marked
*core* pass; the ticket is done when the *GUI* lines pass too. The GUI order is in
`crates/ide-exunit/README.md`.

**Status (2026-12-18):** D-01 to D-04 are done, core and GUI (ADRs 0250–0256, 0270–0275). Small gaps: no gutter tooltip (the editor's gutter API has none), no keybindings for test commands, and a generated-placeholder row that stays visible after a run has named its tests.

### D-01 — Test model and discovery
**Depends on:** A-10, A-11, C-02 · **Crates:** `ide-exunit` (core), `ide-index` (additive read-only helper), `ide-ui` (GUI) · **Spec:** TE-01, ST-01, §8.6 TestCase, §8.7 · **Budgets:** `ttw.s2` (test tree part); measured: discovery time per test tree, reconciliation cost per event

**Goal:** A test tree (app → file → module → describe → test) from source before any run, which runtime events then confirm, extend and annotate, with one identity per test that survives edits and runs.

**Scope:**
- *Core.* Static discovery from file text through ide-index's cold scanner: modules, `describe`/`test` blocks, `@tag`/`@describetag`/`@moduletag` (ExUnit's accumulation rules), `use ExUnit.Case, async:`, `doctest` declarations. Tests ExUnit will generate that the text cannot name (interpolated names, `for` comprehensions, `doctest`, other macros) are flagged *unknown until runtime*. Works untrusted (text only).
- *Core.* A catalog keyed by a stable test identity: app + module + ExUnit test name (the name ExUnit builds: `"test <describe> <name>"`). Source lines are attributes, not identity, so edits above a test keep it. Interned strings; integer node IDs.
- *Core.* Reconciliation with A-11 events: statically known tests are confirmed; tests seen only at runtime are added as *runtime-discovered*; tests whose file or line cannot be mapped to a discovered location say so. Rediscovering a file after an edit keeps results and runtime-discovered children of unchanged identities.
- *GUI.* Tests navigator (spec §2.3 "Left navigator") rendered from the catalog; origin labels; gutter markers from per-file lines.

**Out of scope:** Expert-derived tests; flaky history (P1).

**Acceptance:**
- *core:* the library and umbrella fixtures' static trees list every literal test with its describe, line and tags; the generated (`for`) test and the `doctest` are flagged unknown; after a run they are runtime-discovered with their real names, and no test appears twice.
- *core:* editing a file (lines shift, a test renamed, a test added) keeps the identity and last result of every unchanged test.
- *core:* discovery time and per-event reconciliation cost measured on a generated tree of ≥ 5,000 tests and on `phoenix-with-deps`; the reconciliation path allocates nothing per event for known tests.
- *GUI:* tree populated within `ttw.s2` on the Phoenix fixture.

### D-02 — Runner and reruns
**Depends on:** D-01, C-05 · **Crates:** `ide-exunit` (core), `ide-mix`/`ide-proc` (additive only), `ide-ui` (GUI) · **Spec:** TE-02, TE-04, §8.7, W2, G5 · **Budgets:** spec §8.8.2 "ExUnit event → rendered result p95 ≤ 250 ms"; `s2f.test` (IDE overhead)

**Goal:** Run any part of the tree with the exact `mix test` command shown, through the C-05 queue, with both TE-04 rerun actions and "rerun all failed"; a cancel is never a pass.

**Scope:**
- *Core.* Run targets → exact commands: suite (project or umbrella root), umbrella app, file, line (test or describe line), describe block, failed only (the catalog's current failures, as explicit locations). Each from the right directory (the file's app in an umbrella), paths relative to it, `/` separators.
- *Core.* Rerun actions per TE-04 for a failure: **Rerun test (same seed)**, **Rerun original selection (same seed)**, **Rerun all failed**, each with its command and `RERUN_CAVEAT`.
- *Core.* Runs go through `JobQueue::reserve` (`JobKind::Test`): queued and "waiting for Mix" states surface; the run is attached to the reservation; stderr is forwarded for Mix-lock detection; cancelling a queued run withdraws it.
- *Core.* Results fold into the catalog: finished results replace the previous ones; a cancelled, interrupted or blocked run leaves earlier failures in place (TE-03). Requires `TrustedProject` (ADR 0191).
- *GUI.* Gutter run buttons, tree context menu and palette commands; "remember last target"; Stop; queued/waiting states in the test dock.

**Out of scope:** Partitioned runs, coverage, run configurations beyond env and args.

**Acceptance:**
- *core:* for every target kind on the umbrella fixture the command runs exactly the intended tests from the right directory (checked against real Mix); failed-only reruns only failures; a cancelled queued or running run ends `Cancelled` and never reports passed; previous failures survive a cancelled rerun.
- *core:* a run started while another test job holds the same build root is queued and starts after it.
- *GUI:* G5 passes; event → rendered result p95 ≤ 250 ms on a 1,000-test run.

### D-03 — Failure cockpit
**Depends on:** D-01, D-02 · **Crates:** `ide-exunit` (core), `ide-ui` (GUI) · **Spec:** TE-03, W2, §8.7 failure rendering, G5, G10 · **Budgets:** none new (bounded work per failure)

**Goal:** Everything W2's panel shows, as plain data, bounded.

**Scope:**
- *Core.* Per failure: header (module, test, file:line, status, duration, seed, tags, run identity), assertion message and expression, left/right values with a bounded diff (token-level, size and time capped; falls back to "no diff" with the reason), ExUnit's formatted failure when the shape is not an assertion.
- *Core.* Stack frames classified as project (which app), dependency, toolchain (Elixir/OTP) or unknown, with the resolved file path where it exists.
- *Core.* Captured logs and the run's console output around the test, bounded with visible truncation markers; "Copy reproduction" text (`cd <dir> && MIX_ENV=test mix test …`).
- *GUI.* The panel, jump to code, frame navigation, copy buttons.

**Out of scope:** Structural term diff (needs an additive schema field, ADR 0091), failure grouping, recipes.

**Acceptance:**
- *core:* the umbrella fixture's failures produce left/right/diff, frames with the right class and existing paths for project and dependency frames, logs for the captured-log test, and a reproduction string that reproduces the failure (same seed) when run in a shell.
- *core:* inputs at the formatter's bounds produce output within the documented caps, with truncation marked.
- *GUI:* G5 "frames navigate correctly".

### D-04 — Stale tests on save (T6, TE-05)
**Depends on:** D-02, C-05 · **Crates:** `ide-exunit` (core), `ide-ui` (GUI) · **Spec:** T6 (ADR 0004), TE-02, §9.2 · **Budgets:** `s2f.test` (IDE overhead; value proposed in ADR 0256, applied by the lead)

**Goal:** Opt-in `mix test --stale` after saves, never in the way of the user's own test runs.

**Scope:**
- *Core.* A scheduler with an injected clock: saves of `.ex`/`.exs` files under the project start a debounce window; when it ends, one `mix test --stale` run from the project (or umbrella) root, through the queue. Saves during a stale run cause one follow-up run. A user test run, queued or running, defers the stale run; a user run requested while a stale run is active cancels the stale run (the user's run is not delayed). Off by default; never in untrusted projects (no token, no run).
- *Core.* IDE overhead from save to result measured and split from toolchain time.
- *GUI.* Setting (off by default), status item while running, results in the test tree marked "stale run".

**Out of scope:** Running only the tests affected by unsaved buffers.

**Acceptance:**
- *core:* scheduler tests (debounce, coalescing, deferral, cancel on user run, disabled, untrusted) with a fake clock; a real `--stale` run on the library fixture after editing one module runs only that module's tests.
- *core:* `s2f.test` IDE overhead measured and the budget value proposed with the exact TOML.
- *GUI:* enabled setting survives restart; `s2f.test` IDE overhead within budget in perf-e2e.

### 7.5 Phase E — BEAM workspace (W1) ◆

Refined from the epics by [ADR 0290](../adr/0290-phase-e-ticket-refinement.md). As in §7.4,
each ticket has a **core** part (`ide-runtime` and the Erlang helper in `helper/`, plus small
additive APIs elsewhere) and a **GUI** part (`ide-ui`, scheduled by the lead). The core part is
done when its *core* acceptance lines pass (the gated suite
`crates/ide-runtime/tests/phase_e.rs`, run with `IRIDIS_ELIXIR_TESTS=1`); the ticket is done
when the *GUI* lines pass too. The GUI order is in `crates/ide-runtime/README.md`.

**Status (2026-12-18):** E-01 to E-05 are done, core and GUI (ADRs 0290–0299, 0340–0346). Run, Run Plain and Run in IEx are in place, IEx in a minimal terminal in the CONSOLE tab. The RUNTIME view has the RT-01 header, the supervision tree, the process table, nodes, the state inspector and source links. The perf-e2e scenario `runtime-otp-lab-10k` (ADR 0346) now measures the refresh budgets from the GUI; P-07 brought both refresh spans within budget at p95 on the software renderer and the Intel GPU (ADRs 0390–0395). Open: a general terminal (C-06).

### E-01 — Runtime runs: instrumented or plain, identity, stop and detach
**Depends on:** A-12, C-01 (trust tokens), C-05 · **Crates:** `ide-runtime` (core), `ide-ui` (GUI) · **Spec:** RT-01, §8.8.1, §8.5, §9.2 · **Budgets:** none new; helper overhead measured (idle reductions, memory)

**Goal:** One object per run of the user's app that owns the VM, attaches the helper when it connects, says why when it does not, and ends with nothing left behind.

**Scope:**
- *Core.* `RuntimeRun::start` (trusted projects only: nothing spawns without a valid `TrustedProject` covering the directory) in two modes: *instrumented* (helper injected per ADR 0120's `ELIXIR_ERL_OPTIONS` rules) or *plain* (instrumentation variables removed). Pipes or a PTY (IEx).
- *Core.* Identity: session id (the listener's), `ide-proc` run id, root OS pid; the RT-01 header (`RunStatus`): node name or "distribution disabled" (following the node list when distribution starts later), OTP/ERTS/Elixir versions, uptime, VM start time, connection state.
- *Core.* States: starting, attached, uninstrumented (plain; not connected within the attach timeout, with the helper's own `iridis_helper:` diagnostic line when it printed one; attach failed; helper's files missing, so never injected, because `-s` with a missing module aborts the boot; helper gone while the app runs), detached, exited, stopped.
- *Core.* Detach removes the helper (connection and workers stopped, node monitor and cache table removed) and leaves the app running and owned; stop detaches (≤ 1 s) and stops the whole owned tree; both report what is left.
- *GUI.* Run/Run plain/Stop/Detach actions; the header; uninstrumented reason banner; IEx in a terminal tab.

**Out of scope:** Attaching to a VM the IDE did not start; releases; remote nodes.

**Acceptance:**
- *core:* an instrumented lab VM reports node, distribution disabled, OTP and Elixir versions equal to the toolchain's, uptime and VM pid; two runs have distinct session and run ids; the token variables are gone from the VM's environment.
- *core:* after detach the VM has no helper process, no helper registration and no cache table, and keeps running; stop leaves no owned process (`remaining` empty).
- *core:* a plain run loads no helper module; a run whose helper files are missing starts plain and says why; a command that never connects times out into "not connected" with the helper's line, keeps running and stops cleanly.
- *GUI:* RT-01 header and states visible; Stop and Detach leave no owned processes (checked with the process list of the OS).

### E-02 — Supervision tree and process table with incremental refresh
**Depends on:** E-01 · **Crates:** `ide-runtime`, `helper/` (core), `ide-ui` (GUI) · **Spec:** RT-02, §8.8.2, G6 · **Budgets:** proposed in ADR 0297 (`runtime.refresh.*` on the 10,000-process lab VM); spec §9.1 "runtime refresh (500-process fixture) within ~1 s"

**Goal:** Running applications → supervision tree, and a searchable process list, refreshed by hand, where a refresh costs what changed rather than what exists, and every limit, death and restart is visible.

**Scope:**
- *Core.* Limits from the §8.8.2 table, each visible when hit: 500 children per expansion with the omitted count; supervisors above 10,000 children refused until confirmed; 2,000 process rows with the omitted count; 1 MiB responses.
- *Core.* Incremental refresh (ADR 0292): a supervisor whose reductions have not changed since the last answer has the same children, so the helper answers "unchanged" without enumerating; process rows travel only when `{reductions, message_queue_len}` changed, with the exited ones listed as gone, per stream (≤ 16 per connection) in an ETS cache owned by the helper. Full refresh when the helper lacks the capability.
- *Core.* `SupervisionTree` (ADR 0293): applications → top supervisor → children, stable node ids across refreshes (child id, or PID for dynamic children), restart detection (same id, new PID: restart count and previous PID), restarting/not-running states, exited children shown for one refresh then removed, expand/collapse/expand-all, refreshes ≤ 16 requests in flight.
- *Core.* `ProcessTable`: rows sorted by PID, merge-applied deltas, interned names and MFAs, first-seen and changed refresh numbers, case-insensitive search over name, PID and functions without allocating per row.
- *GUI.* Runtime workspace tree and table (virtualized), Refresh, search box, omitted/refused/restart/dead markers, row → state inspector (E-03) and → source (E-04).

**Out of scope:** Automatic polling; graphs; per-process tracing.

**Acceptance:**
- *core:* the lab VM's tree matches `Supervisor.which_children` (A-12 truth test) and, after killing `OtpLab.Config`, shows one restart with the previous PID; a terminated dynamic worker is shown exited once, then removed; new workers appear; an idle refresh transfers no child rows.
- *core:* incremental process refreshes produce the same PID set and stable fields as a full refresh after workers come and go.
- *core:* with 10,000 workers: 500 shown and 9,500 omitted under `WorkerSup`; 2,000 rows and the rest counted; full versus incremental refresh times recorded (`docs/perf/e-runtime.md`); the helper does nothing while idle.
- *GUI:* G6 (dead and restarted PIDs handled, limits visible, UI never blocks); the 500-process refresh within ~1 s end to end.

### E-03 — State inspector
**Depends on:** E-02 · **Crates:** `ide-runtime`, `helper/` (core), `ide-ui` (GUI) · **Spec:** RT-03, §8.8.2, G6, G12 · **Budgets:** none new; inspector latency measured

**Goal:** An explicit, bounded, read-only state snapshot, rendered lazily as rows, whose cut parts and further pages are fetched only when the user opens them.

**Scope:**
- *Core.* `Inspector`: one request at a time (a new request cancels the previous), timeouts (2 s default), clear failures: timed out, process exited, behaviour not supported, too large (with the memory and the limit; confirm to proceed), state changed since the first snapshot, disconnected.
- *Core.* `TermView`: rows for expanded collections only; cut subterms fetched by path, long lists, tuples and maps fetched by page (offset) — ADR 0294; keyword lists and structs rendered as such; Elixir syntax; `… N more`, depth-limit and binary-prefix markers; no row past 20,000.
- *Core.* Masking along paths: a path into a secret field returns the mask, never the value; masked count shown ("best-effort").
- *GUI.* Inspector pane (right column), explicit "Inspect state" action, loading/timeout/exited states, copy value (masked stays masked unless revealed explicitly).

**Out of scope:** Editing state; message queue contents; custom `Inspect` implementations.

**Acceptance:**
- *core:* on the lab VM, `Big` is cut at depth 3 and the cut subterm is fetched into the view; a 5,000-element list pages 20 at a time; `Vault` secrets stay masked when the path leads straight to them and nowhere in the rendered rows; `Slow` times out at the requested timeout; a dead PID is "process exited"; `erl_prim_loader` is "not supported".
- *core:* snapshot latency p50/p95 measured for a small and a bounded large state.
- *GUI:* G6 timeouts visible, UI never blocks.

### E-04 — Runtime to source
**Depends on:** E-02 · **Crates:** `ide-runtime`, `helper/` (core), `ide-ui` (GUI) · **Spec:** §8.8.3, RT-02, G6 · **Budgets:** none (one request per navigation)

**Goal:** From a process's module or function to the file and line the VM compiled, labelled "compiled source" with the difference whenever the VM, the disk and the editor disagree.

**Scope:**
- *Core.* A `SOURCE` request (≤ 64 modules and functions): load status (`code:module_status`), object file or preloaded/cover-compiled, compiled source path, object mtime, module line, function lines from the documentation chunk; names matched as text, never converted to atoms.
- *Core.* `source::link`: origin (project, dependency, toolchain), toolchain sources remapped to the installed copy when the build path does not exist, differences (VM runs older code, object removed, source saved after compile, unsaved edits in the editor, source missing) with text; `refine_module_line` for Elixir's `@moduledoc` anno.
- *GUI.* Jump from tree, table and inspector rows; the "compiled source" label with the differences.

**Out of scope:** Reloading code; navigation into code loaded from memory (says so).

**Acceptance:**
- *core:* on a copy of the lab project: `OtpLab.Big` links to its file with no difference; `Config.init/1` resolves to its `def` line; `Enum` resolves to an existing toolchain file; a missing module is not loaded; touching the source after compiling labels it, unsaved edits label it, and recompiling while the VM runs reports that the VM runs older code.
- *GUI:* G6 "source links per §8.8.3".

### E-05 — Node list
**Depends on:** E-01 · **Crates:** `ide-runtime`, `helper/` (core), `ide-ui` (GUI) · **Spec:** RT-04, §8.8.4, G13 · **Budgets:** none

**Goal:** The §8.8.4 table, exactly.

**Scope:**
- *Core.* `NodeTable` (A-12): snapshots and nodeup/nodedown events reconciled in the helper's order, deduplicated, generations counted per reconnect; own node and distribution state follow the VM when the app starts distribution after attach; the RT-01 header follows the table.
- *Core.* The helper never starts distribution, connects, issues RPC or reads cookies (static import check, A-12).
- *GUI.* The table (peer, visible/hidden, connected, first seen, last change, generation), "distribution disabled", "not sampled" for every remote metric.

**Acceptance:**
- *core:* unnamed VM: distribution disabled; the app starting distribution later updates own name and the header; a peer that connects, leaves and returns has generation 2; the VM's connections are exactly the peers the test started (A-12).
- *GUI:* G13.

### 7.6 Phase F — Alpha hardening — epics

| Epic | Notes for refinement |
|---|---|
| F-01 Packaging and signing | Signed builds per OS, notarization (macOS), installers, first-run toolchain doctor; G11 |
| F-02 Notices and licensing | Generated third-party notices; license decision for the release (open source, source-available or other) recorded by the founder; trademark check on the chosen name |
| F-03 Regression and soak | End-to-end journeys, soak per spec §9.1, redaction, crash recovery, G1–G16 |
| F-04 Comparator re-baseline | Repeat A-03 against current comparator versions; every `ttw.*` and `s2f.*` budget at or better than best comparator |
| F-05 Private alpha | Release notes, known limitations, diagnostics export, issue template, 5–10 testers |

**macOS test build (2026-12-18):** built and run on the founder's Apple Silicon Mac with `cargo xtask demo macos --smoke` (docs/demo/README-macos.md; ADRs 0370–0374), after one link fix (b2ca4dc, the reaper constructor reference). Founder-verified: the build, rendering, ⌘Q asking about unsaved files and the other ⌘ shortcuts, Elixir found when started from Finder, the C-14 install, and test runs with gutter icons. Smoke `ui.first_frame` = `editor.file_visible`: 500.9 ms on the first run after the build (cold), 177.1 ms on the second; the breakdown is pending a trace (the Linux Intel GPU is ~57 ms). Not yet reported: Retina/multi-display, FSEvents, Expert on macOS, process supervision, memory.

### 7.7 Incremental work — performance backlog (queued 2026-12-18)

Asked for by the founder: stop re-checking everything when only a little changed. While a project is open the walk, git status and index are already incremental (watcher events act as dirty bits). These tickets remove the full re-checks that remain. Start them only when a lane is free: the founder asked not to add agents for them. Each ticket measures before and after and records an ADR.

### P-01 — Dependency index cache keyed by `mix.lock`
**Status:** done (ADRs 0260–0262) · **Depends on:** A-10b, B-03 · **Crates:** `ide-index`, `ide-fs` · **Spec:** ST-01 · **Budgets:** `index.cold`; new `index.open_cached` (proposed by the ticket)

**Goal:** A dependency's source never changes while its `mix.lock` entry (package, version, checksum) stays the same, so store its index once and reuse it across opens and projects instead of scanning `deps/` on every open. Most of the 37,289 symbols in `phoenix-with-deps` come from `deps/`.

**Scope:** an on-disk cache in the user cache directory, keyed by lock entry and scanner/grammar version; path, git and override deps fall back to a stat-validated cache or a scan; eviction; corrupt or partial files are discarded, never trusted.

**Acceptance:** opening `phoenix-with-deps` with a warm cache scans only project files (report cold vs cached `index.cold`); results identical to a fresh scan on every fixture (comparison test); a changed lock entry or a scanner version bump invalidates the cache.

### P-02 — Git status from ide-fs's tree and watcher events
**Status:** done (ADR 0263) · **Depends on:** C-09, B-03 · **Crates:** `ide-git`, `ide-fs` · **Spec:** VC-01 · **Budgets:** none new (ADR 0220 follow-up)

**Goal:** Stop the second walk. Untracked files come from ide-fs's `ProjectTree`, and only paths the watcher reports, or whose stat changed, are compared against the index, the way git's fsmonitor integration works.

**Acceptance:** first status on the 100k-file synthetic repo at or below `git status` (today 63–67 ms against 51.5 ms; ide-fs walks the tree in about 30 ms); identical results to the gix full status on every fixture and in the randomized tests; still no repository writes (ADR 0223 test).

### P-03 — Session state persisted across opens
**Status:** done, Linux re-stat path; FSEvents/USN backends deferred (ADRs 0301–0304) · **Depends on:** P-01, P-02, B-06 · **Crates:** `ide-fs`, `ide-git`, `ide-index` · **Spec:** T5 · **Budgets:** `ttw.s1`, new `open.warm` (proposed by the ticket)

**Goal:** Save the tree snapshot, git stat cache and project index on close. On open, validate instead of rebuilding: replay macOS FSEvents (event IDs) and the Windows NTFS USN journal since the saved point; on Linux, which has no change journal, re-stat (never re-read) the saved entries.

**Acceptance:** results identical to a cold open on every fixture, after scripted changes made while the IDE was closed (comparison test per OS); journal gaps or a wrapped journal fall back to a full scan; warm-open time reported against cold.

### P-04 — Tree snapshots that share structure
**Status:** done (ADR 0300) · **Depends on:** B-03 · **Crates:** `ide-fs` · **Spec:** — · **Budgets:** `fs.walk` (unchanged)

**Goal:** Publishing a refreshed `ProjectTree` copies the whole entry list (about 3 ms per 10k entries) even when one file changed. Make a refresh cost only what changed (persistent/chunked structure), keeping stable `EntryId`s and the GUI's flat-row access.

**Acceptance:** one-file refresh on a 100k-entry tree is independent of tree size (report it); GUI tree scrolling and lookup not slower (`assert_allocs!` paths unchanged).


### P-05 — Startup critical path on a real GPU
**Status:** done (ADRs 0330–0333, `docs/perf/p-05-startup.md`; ADR 0332's `perf/e2e.toml` change applied at merge). Intel GPU, warm shader cache: `ttw.s1` p50 115.7 → 57.1 ms, 10.4 ms above the new floor. GPUI upstream recommendations in ADR 0333 not yet filed · **Depends on:** A-13, B-02 · **Crates:** `ide-index`, `ide-ui`, `xtask` · **Spec:** §3.1, T5 · **Budgets:** `ttw.s1`, `launch.cold`; floor redefined

**Why (founder, 2026-12-18):** about 100 ms to open the app and show a file is about 300 million cycles at 3 GHz, which is far more than the work requires. Lead measurement, same release binary and the `library` fixture, on this laptop (i7-11850H) under Xvfb:

| Renderer | window opened | file visible |
|---|---:|---:|
| software Vulkan (lavapipe), the harness so far | ~94 ms | ~102–106 ms |
| Intel UHD iGPU (ANV, software present, warm driver shader cache) | ~46–52 ms | ~103–113 ms |

On the GPU the long pole becomes our own work. `tree_sitter::Query::new` for tree-sitter-elixir's 4 KB, 38-pattern `highlights.scm` takes 82–99 ms (plus ~6 ms for the HEEx and sigil queries). It already runs on a startup thread (ADR 0110), but the window is ready ~50 ms before it finishes. With README.md as the active file, the file shows ~15 ms after the window. The old floor (`--perf-floor`) included the same compile, so `ttw.s1` ≈ 1.2× floor hid it.

**Goal:** the first screen of an Elixir file is highlighted with no query compile on the path, and the harness measures on the GPU.

**Scope:** highlighting without a run-time query compile, with output identical to today's; a GPU mode for perf-e2e (`--device /dev/dri`, ANV, `MESA_VK_WSI_DEBUG=sw`, cold and warm driver shader cache); the floor redefined as exec + GPUI init + window + one frame (no avoidable IDE work); a breakdown of GPUI init (~14 ms) and window creation (~35 ms) on the GPU, cutting what is ours.

**Acceptance:** highlight spans identical to the query engine on every fixture and the `phoenix-with-deps` sources (comparison test); startup highlight cost < 1 ms; per-edit highlight cost not worse (instruction bench); `ttw.s1` on the GPU within ~10 ms of the new floor, before/after reported for both renderers.


### P-06 — Caches on the app's open path
**Status:** done (ADRs 0350–0354, `docs/perf/p-06-caches.md`; ADR 0353's scenarios applied at merge). Deferred: the application view from the index, periodic tree saves, FSEvents/USN sources · **Depends on:** P-01, P-03, P-05, B-03 · **Crates:** `ide-ui`, `ide-index`, `ide-fs` · **Spec:** ST-01, T5 · **Budgets:** `ttw.s1`, `ttw.s2`, `open.warm`, `index.open_cached`

**Why:** P-01 and P-03 built caches the app never uses. The GUI still walks the whole tree on every open instead of starting from the saved snapshot (`FsWorkspace::open_with(.., Some(Persist::default()))`, ADR 0302). It also builds no workspace index at all, so the dependency cache (`index_workspace_cached`, `DepCache::with_project_cache`, ADRs 0260–0262 and 0303) has nothing to serve. Syntactic go-to-module (C-04 stage 2), workspace symbol search and the application browser (C-03) wait on that index.

**Goal:** a reopened project starts from saved state, and the workspace index is built in the background from the caches, never on the UI thread or the `ttw.s1` path.

**Scope:** open folders through `open_with` with `Persist`; build the workspace index after the first tree on a worker through `index_workspace_cached` with one app-wide `DepCache` (project cache on), rebuilt on `mix.lock` change and after `deps.get`; publish it to the UI as one pointer swap; mark a phase when it is ready (`index.workspace_ready`); syntactic workspace symbol search and go-to-module from it, labelled syntactic, merged with Expert where C-04 already does so.

**Acceptance:** warm reopen of `phoenix-with-deps` with a saved snapshot: `ttw.s1` and `ttw.s2` not worse than cold-walk opens, and the tree is shown before the walk would have finished (report both). The workspace index on a warm reopen comes from the cache (hits reported) within the `index.open_cached` budget plus IDE overhead. No `edit.input` regression while the index builds. A perf-e2e scenario for warm reopen, proposed for the lead.

### P-07 — Runtime refresh tail on the software renderer
**Status:** done (ADRs 0390–0395, `docs/perf/p-07-refresh-tail.md`; ADR 0391's `perf/e2e.toml` metrics proposed for the lead). Median-round p95 of 7 interleaved rounds on llvmpipe: full 12.6 ms, incremental 5.5 ms; Intel 18.1 / 6.3 ms (main: 22.6 / 9.0 and 30.7 / 8.0). Rounds at high load can still miss on the VM's time · **Depends on:** E-02 GUI · **Crates:** `ide-ui`, `ide-runtime` · **Spec:** §9.1, E-02 · **Budgets:** `runtime.refresh.incremental`, `runtime.refresh.full`

**Why:** the Phase E GUI's refresh span (ADR 0346, scenario `runtime-otp-lab-10k`) is within budget on the Intel GPU (incremental p95 8.5 ms, full 20.7 ms) but not on the software renderer (incremental p95 24.1 ms against 10, full 26.5 against 25), with p50s of 4.9 and 14.8 ms. The span ends when both models are applied on the UI thread, so the tail is time spent waiting for that thread while software rendering occupies it. Users in VMs and over remote desktop get the software renderer.

**Goal:** both refresh spans within budget at p95 on the software renderer, without regressing the GPU path.

**Scope:** break down the tail (worker decode vs the wait for the UI thread vs apply); keep the apply on the UI thread to a pointer swap; make the apply independent of frame rendering where GPUI allows; same treatment for any other off-thread result applied the same way (git status, the workspace index, test results) if the breakdown shows the same cause.

**Acceptance:** `runtime-otp-lab-10k` p95 within both budgets on the software renderer and on the Intel GPU (10 runs each, interleaved with main); `edit.input` not worse.

### P-08 — Large-file work on the UI thread: open and whole-file edits
**Status:** done (ADRs 0430–0435, `docs/perf/p-08-large-file.md`). The lead accepted both open acceptance items at the merge. `edit.open` is now budgeted as the open's work: p95 ~10 ms on both renderers, worst round 14.1. GPUI's frame-tick wait is reported beside it as `open_wait_ms` (ADR 0430). Request-to-paint is 20.5 / 20.6 ms (main 25.7 / 23.9) and cannot go below the 16 ms tick: a two-line file's p95 is 14.4–17.2. "No frame over 16.7 ms" now reads "the edit's own work in any frame ≤ 16.7 ms": on Intel it is ≤ 15.5 ms (main 48–122). The longer frames that remain are GPUI's software-WSI present, which an idle window shows too (ADR 0434). Bulk edits on 10k lines: UI-thread handler 3.3–11.6 ms (main 46–149). Follow-ups: an X server with DRI3 in the harness (ADR 0434); upstream requests for gpui-kit's batched edit (ADR 0433) and an immediate present in GPUI (ADR 0430), not filed because they are outward-facing · **Depends on:** B-02, C-07 · **Crates:** `ide-ui`, `ide-doc`, `ide-index` · **Spec:** §3.1, ED-01 · **Budgets:** `edit.open` (see ADR 0430), `edit.input`

**Why:** two measurements show the UI thread doing whole-file work.
- **`edit.open`:** p95 is over its 16 ms budget on `large-file-10k` on main. The D GUI lane measured 25–31 ms and the C GUI lane 20–28 ms, with both binaries missing it, so no single lane caused it.
- **Whole-file reformat:** formatting a whole file (C-07, 1,093 hunks in 10k lines) costs 65–73 ms on the UI thread. That is several dropped frames, even with the split reparse hint (ADR 0361).

Agents measured both on a loaded machine, so first establish how much of each is real.

**Goal:** opening a 10k-line file shows its first screen within the budget. A large multi-hunk edit (reformat, project-wide replace in one file, an undo of either) never blocks a frame.

**Scope:**
- Break down `edit.open` on both renderers: read, rope build, parse, highlight of the first screen, layout and shaping, and the first frame.
- Move everything not needed for the first screen off the UI thread, or after the first frame.
- For large multi-hunk edits:
  - apply the edit as one batched operation;
  - reparse incrementally off the UI thread, with highlights for the visible range first;
  - keep markers, cursors and undo in step.
- Check gpui-kit's editor for a batched edit API (the C-07 lane noted a public one would remove the `Split` hint). Use it, or record an upstream recommendation.
- The same path for project search and replace, which applies one undo per file (B-05).

**Acceptance:**
- `edit.open` p95 within budget on `large-file-10k` on both renderers, interleaved with main.
- A whole-file reformat of `large-file-10k`, and its undo, drop no frame: no frame over 16.7 ms on the UI thread on the Intel GPU, reported for both renderers.
- `edit.input` not worse.

### C-16 — New Project wizard (an Initializr for Elixir)
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-19; ADRs 0480–0487, `docs/perf/c-16-new-project.md`; founder request, 2026-12-18: "something similar to IntelliJ's Spring Boot builder that mirrors spring.io") · **Depends on:** C-14 (toolchain), C-11/C-12 (Hex search) · **Crates:** `ide-mix`, `ide-hex`, `ide-ui` · **Budgets:** none on the open path; the wizard opens instantly from cached data

**Goal:** File → New Project builds a working Elixir or Phoenix project from choices, as start.spring.io does for Spring.

**Scope:**
- Templates: `mix new` (`--sup`, `--umbrella`), `mix phx.new` (database, LiveView, Tailwind, mailer, binary IDs, `--no-ecto` and so on), and `mix igniter.new` with package installers. Research and record in an ADR how the templates and their options map to generator flags and versions, and how they stay current.
- Packages: Hex search; a package's Igniter installer when it has one, otherwise a plain dep.
- Preview: the generated file tree and the exact command before anything is written.
- Prerequisites with consent: a missing toolchain goes through C-14; the `phx_new`/`igniter_new` archive installs per user after a click.
- Trust: generators and installers run package code, so the run is the user's explicit action (G9). The new project opens trusted, with dependencies fetched through the C-13 path.

**Acceptance:** from a machine with the toolchain, a Phoenix + Postgres + Oban project and a plain `--sup` library generate, open and pass `mix test`. The command shown equals the one run. Cancelling leaves no partial directory.

### C-17 — Preview generators before they write
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-19; ADRs 0510–0517, `docs/perf/c-17-generator-preview.md`) · **Depends on:** C-12 (preview diff), C-05 (job queue) · **Crates:** `ide-mix`, `ide-ui` · **Budgets:** none on the open path; the Generate view is built on first use

**Goal:** `mix phx.gen.*`, `ecto.gen.migration` and Igniter tasks run against a scratch copy first, appear as a reviewable diff (new files and edits), and apply in one undoable step. A form builds the arguments, for example the fields of `phx.gen.live`.

**Acceptance:** `phx.gen.live` and `phx.gen.auth` on the Phoenix fixture show a diff byte-identical to what applying writes. Applying is one undo. An untrusted project runs nothing.

### C-18 — Live macro expansion viewer
**Status:** done on Linux, awaiting the lead's review and the founder's macOS check (2026-12-19; ADRs 0500–0505, `docs/perf/c-18-macro-viewer.md`; founder idea, 2026-12-18: "a macro viewer that shows the expanded elixir code in real time as you're going into and out of quote/unquote"). Pause to panel p95 110.3 ms (library) / 111.4 ms (phoenix) under Xvfb, service p95 ~15 ms on a quiet machine; `macro.expand` budget text proposed in ADR 0505. `edit.input` untouched (one `Instant` per edit while the panel is open) · **Depends on:** C-08 (warm runtime), C-07 (formatter), C-01 (trust) · **Crates:** `ide-runtime`, `helper/`, `ide-ui` · **Budgets:** proposes `macro.expand` (pause-to-panel latency); `edit.input` must not regress

**Goal:** see what Elixir code a macro generates, live, at the call site and while writing the macro.

**Scope:**
- **Call-site mode:** with the cursor on a macro call (`use`, `schema`, `plug`, user macros), a side panel shows the formatted expansion, one step at a time (`Macro.expand_once`) or fully. It uses the caller's real `__ENV__` (aliases, imports, requires).
- **Authoring mode:** inside a `defmacro`, the user picks an example call, either one of the project's real call sites (from the workspace index) or a typed one. The panel re-expands from the unsaved buffer when typing pauses.
  - Hovering an `unquote(...)` highlights its output fragment, and the other way round (track it through AST metadata).
  - Hygiene is shown: macro-context variables versus caller variables, and aliases resolved.
- **Errors:** a macro that raises or generates invalid code shows the error at its location instead of an empty panel.
- **Isolation:** expansion runs in a scratch VM, never the user's running app. It compiles the edited module there, with a timeout and a kill switch. Trusted folders only (G9); untrusted folders explain why.
- **Performance:** off the UI thread, debounced on pause. Nothing on the keystroke path.

**Acceptance:**
- On the Phoenix fixture, `use FixtureWeb, :controller` and an Ecto `schema` expand correctly at their call sites.
- Editing a fixture macro's `quote` body updates the panel within the proposed budget after a pause.
- An `unquote` hover maps to the right output range.
- An untrusted folder runs nothing.

### C-19 — Safe refactoring: rename and restructure with preview
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-19; ADRs 0540–0548, `docs/perf/c-19-refactor.md`). Our own engine in the new non-hot crate `ide-refactor` (Expert 0.2.6 has no rename); hexpm module rename (62 files, 2 moved) and function rename compile with `--warnings-as-errors` and pass `mix test` (5,773), undo byte-identical; request to preview 99.5 ms median (module) / 79.7 ms (function); `refactor.preview` budget text proposed in ADR 0548. `edit.input` untouched (nothing on the keystroke path) · **Depends on:** C-04 (Expert), C-03 (workspace index), C-12/C-17 (multi-file preview, one undo), P-08 (bulk edits) · **Crates:** `ide-refactor` (new), `ide-ui`, `ide-mix` (C-17's change set, unchanged) · **Budgets:** proposes `refactor.preview` (request to preview); `edit.input` must not regress

**Goal:** the refactorings an IntelliJ user expects, each shown as a multi-file preview and applied as one undo.

**Scope:**
- **Rename a module:** every alias, `alias … as:`, `import`, `require`, `use`, `@behaviour`, struct literal `%Mod{}`, and references in tests, config and docs. It moves the file to match (`lib/a/b.ex` ↔ `A.B`) and offers to rename its test file.
- **Rename a function:** all `def`/`defp` clauses, local and remote calls, captures `&f/2`, `@spec`/`@doc`/`@impl` lines, `defdelegate`, and `import … only:`.
- **Rename a variable** within its scope, including pinned `^x` and binding in patterns.
- **Restructure:**
  - pipe ↔ nested call;
  - extract function (free variables become parameters);
  - inline variable;
  - extract module attribute;
  - introduce `alias` for a fully qualified name.
- **Engine:**
  - Research Expert's rename and code actions against our own index-based engine, and record the choice in an ADR.
  - Macro-generated references are reported as "may also be affected", never silently edited.
  - Conflicts are detected: the name already exists, or a module name is taken.
- **Preview:** the C-12/C-17 diff view, with the file move shown. Unsaved buffers are included, and one undo covers all files and the move.

**Acceptance:**
- On `phoenix-with-deps` and `umbrella`, renaming a context module and a widely called function produces a preview equal to what is applied, and `mix compile --warnings-as-errors` plus `mix test` pass afterwards.
- One undo restores the tree byte for byte, including the file move.
- Pipe ↔ call and extract function round-trip on the B-02 fixtures and stay `mix format`-clean.

### C-20 — Evaluate and trace in the running app
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0640–0648, `docs/perf/c-20-eval-trace.md`). Evaluate Selection (Ctrl+Shift+Enter / ⇧⌘↩) in the running app, IEx or the scratch VM, with a lazy result card; Trace Calls with a gutter mark, popover and Calls panel, stopping by itself; helper methods 0x0360–0x0365 on OTP 27+ without `+D`, reusing DBG-05's evaluator and DBG-07's trace engine (meta patterns). `Shop.Catalog.list_products() |> length()` → 3; 50 traced requests → 50 entries, then stop. Proposed budgets: `eval.inline` p95 ≤ 20 ms (measured 0.5–0.8 ms), `trace.overhead` ≤ 1.15 (measured 0.96–1.15, 0.98–1.02 on OTP 27); an untrusted folder runs nothing (alpha feature) · **Depends on:** E-01 (runtime helper), C-08/C-10 (warm VM and running app) · **Coordinates with:** DBG-05 (evaluate in frame) and DBG-07 (call history), which should reuse its evaluation and trace engines · **Crates:** `ide-runtime`, `helper/`, `ide-ui` · **Budgets:** proposes `eval.inline` (request to result) and `trace.overhead`

**Goal:** select an expression and see its value inline, evaluated in the running app or the IEx session; turn on "Trace calls" for a function and watch live calls next to the code.

**Scope:**
- **Evaluate selection:**
  - The expression is evaluated in a chosen target: the running app's node, the IEx session, or a scratch VM.
  - It uses the file's aliases and imports, from the env at that position.
  - The result is shown inline, with a pretty-printed, lazily expandable value. Errors appear at the expression.
  - Trusted folders only.
  - A confirmation precedes the first evaluation on a node that isn't the user's dev VM.
- **Trace calls:**
  - Rate-limited, bounded tracing of one function (or a module) on the running node, using `:erlang.trace` / `trace_pattern` with match specs.
  - Arguments, return values or exceptions, the caller process and timing are shown in a gutter popover and a Calls panel.
  - It stops automatically after N calls or T seconds.
  - It never affects the VM beyond a measured overhead budget.
  - It coexists with the debugger's guard (DBG-02) and with E-phase tracing.
- **Secrets:** values pass through the DBG-02 masking predicate.

**Acceptance:**
- On the Phoenix fixture, evaluating `Shop.Catalog.list_products() |> length()` in the running app shows the count.
- Tracing `ProductController.index/2` during 50 requests shows bounded entries with args and returns, then stops by itself.
- The request p50 overhead while tracing is within the proposed budget.
- An untrusted folder runs nothing.

### C-21 — Completion: Tab to insert (configurable), multi-line completions indented

**Status:** done (lead, 2026-12-19; ADR 0590). From founder feedback.

The founder expects Tab to insert the selected completion, and found that an expanded
`do … end` completion puts `end` at column 0.

- Tab and Enter both insert by default. `editor.completion_accept both|tab|enter` in
  settings.txt chooses the keys, and three palette commands set it: "Completion: Accept
  with Tab or Enter", "… Tab Only" and "… Enter Only".
- With no menu open, Tab still indents. With only Tab accepting, Enter closes the menu and
  starts a new line.
- A multi-line completion takes the indent of the line it goes into: `end` sits under the
  line that holds the `do`, and the body is one level in. Snippet tabs become two spaces.
- **Acceptance:** unit tests for the re-indent (selection kept, empty lines left empty)
  and the setting's round trip. On a Mac and on Windows: Tab inserts a completion, Tab
  without a menu indents, and `def` expands with its `end` aligned.

### Q-02 — Deterministic `stale_run_after_editing_one_module`
**Status:** done (2026-12-19; ADR 0630). Product bug, not a test bug: Mix's `--stale` compares whole-second mtimes, so a quick follow-up edit was lost for good. Follow-up stale runs now wait 1.1 s after the previous one and re-stamp saves that land in an ambiguous second. 20 consecutive full gated ide-exunit runs passed · **Crates:** `ide-exunit` (tests)

The gated `phase_d::stale_run_after_editing_one_module` fails about half the time when run with the other gated tests, and passes alone. It fails on main as well as on branches, and DBG-08 found it. Likely cause: Mix's `--stale` compares mtimes at one-second resolution, so an edit in the same second as the first run looks unchanged.

**Fix:** make the test independent of the clock, for example by setting the edited file's mtime explicitly (`filetime`-style through std `File::set_modified`) rather than sleeping. If the cause turns out to be in the product's stale logic, fix it there instead.

**Acceptance:** 20 consecutive gated runs pass with the full ide-exunit gated suite.

### P-09 — Debugger BEAM-only budgets: drivers for `debug.history_overhead` and `debug.raise_stop`
**Status:** ready (lead, 2026-12-19) · **Crates:** `ide-debug` (gated tests), `ide-perf` · **Budgets:** applies ADR 0609's two proposed budgets

DBG-07 measured the history overhead per `GenServer.call` (p50 +3.9 to +9.1 µs) and the time to stop at a raise (7–33 ms) in its gated tests, but no harness emits them as metrics. Do these three things, in order:
1. Emit both as perf metrics on the phoenix fixture, the way `debug.break` and `debug.step` are emitted.
2. Propose ADR 0609's TOML with the measured numbers.
3. Have the lead apply it.

### DBG-13 — Debugger polish from DBG-05/07/10
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-23; ADRs 0650–0654; README "Debugger" check steps 12–14). An early refusal is pending, not an error; raise notices arm modules on load (`trace:function` `on_load`); results and watches open as lazy term trees; `values_elixir` made deterministic. Item 3 was not reproduced (9 driven GUI runs), so there is no shim, only a regression test · **Crates:** `ide-debug`, `helper/`, `ide-ui`

1. **Startup message:** at Debug start, the status bar briefly shows "Debugger: no such module on the code path", seen with a message-scoped breakpoint. The breakpoint request arrives before the project is on the code path. DBG-10 made such breakpoints retry once the app is up. The early refusal should be silent: show it as pending, not as an error.
2. **Missed raise:** a raise in a module loaded less than 1 s earlier can go unnoticed, because new modules are only picked up on DBG-07's 1 s re-arm tick. Arm a module when it is loaded, for example through the code-server or loader events available in OTP 29, or say why it can't be done.
3. **Inline values:** after a left click in the editor, the next stop can drop the first line's inline value (DBG-10).
   - Reproduce: stop at line 9, click line 11, press Ctrl+F10; line 6's `_params` value is missing.
   - The provider returns the right hints, so the suspect is gpui-base's inlay refresh. Shim it, don't fork it.
4. **Flaky test:** the gated `values_elixir` failed once at load 17 with "still paused" and passed on rerun. Make it deterministic.
5. **Expandable values:** results and watches open as a lazy tree (`Children::Remote`). The engine already serves this (DBG-05).

**Acceptance:**
- There is a test for each item, gated where needed.
- `values_elixir` passes 20 times in a row in the full gated suite.

### DBG-14 — Regression: held callers not released after resume on Phoenix; Watches layout
**Status:** done on Linux, awaiting the lead's review (2026-12-23; ADRs 0760–0764). `beam_only_on_phoenix` and the new `call_trace_beside_held_callers` passed 20 of 20 full gated suites at load 3–58 (main in the same window: `beam_only_on_phoenix` 4 of 8 failed); Watches checked at its minimum height in both themes (`docs/demo/img/dbg14-watches-*.png`) · **Crates:** `helper/` (`iridis_dbg_*`, `iridis_dbg_trace.erl`), `ide-debug`, `ide-ui` (`debug_ui/`)

**Scope:**
- **The regression:** `beam_elixir::beam_only_on_phoenix` fails with "held b got its reply". A caller held by DBG-07's "hold the waiting caller" is not released after resume.
  - It failed 4 of 20 runs after main gained C-20 and F-03a, and 0 of 20 before. Main without DBG-13 failed 2 of 4.
  - Find the cause. The suspects are C-20's trace sessions sharing `iridis_dbg_trace.erl` with DBG-07 and DBG-13's raise session (`calls` kind next to `raise` and holds), and F-03a's IEx and reload changes.
  - Fix it at the source, and record the cause in an ADR.
- **Review the merged trace module:** read the merged raise, calls and hold paths in `iridis_dbg_trace.erl` as one design. Sessions must not clear each other's patterns, and stopping one session must not release or keep another's holds.
- **Watches layout:** in a short Watches panel the empty state and the rows overlap the input. Fix it to the U-01 bar.

**Acceptance:**
- `beam_only_on_phoenix` passes 20 times in a row in the full gated ide-debug suite under load.
- A new test runs a C-20 call trace and a DBG-07 hold at the same time, and both work.
- The Watches panel is correct at its minimum height in both themes.

### V-01 — Vim mode: modal editing that a Neovim user accepts
**Status:** done on Linux, awaiting the lead's review, the founder's macOS and Windows check and the Neovim tester (2026-12-23; ADRs 0670–0685, `docs/alpha/vim-mode.md`). Scripted suite of 377 cases plus a 162-case dot-repeat matrix; `edit.input` unchanged in paired runs with Vim on and off (docs/progress.md). Not landed: split editors (`:sp`/`:vsp`/`<C-w>` are a hook for B-08), the `:s` inline replacement preview, `:normal`/`:g`/`:sort`, `za`/`zc`/`zo` · **Crates:** `ide-ui` (a new `vim/` module), `ide-index` (`do_blocks_at`) · **Budgets:** `edit.input` must not regress, with Vim mode on or off

**Why:** a Neovim user judges an editor in the first minute by its keys. Without modal editing, nothing else gets a fair look. The editor component has no Vim mode. Zed's `vim` crate is GPL, so it is off-limits, including ports and translations. We build our own, as IntelliJ did with IdeaVim.

**Scope:**
- **Turning it on:** a setting `editor.vim on|off`, a palette toggle, and a question on the first-run sheet ("Use Vim keys?"). Off by default.
- **Modes:** normal, insert, visual (char, line, block), and replace. The cursor shape and a status-bar badge show the mode. Esc and Ctrl-[ leave insert mode, and `jk`-style mappings come from the keymap.
- **Motions:** `hjkl`, `w b e W B E`, `0 ^ $`, `gg G`, `{ }`, `%`, `f t F T ; ,`, `H M L`, `Ctrl-d/u/f/b`, and counts.
- **Operators:** `d c y > < =`, `gU gu ~`, with `p P`, `x`, `r`, `J`, `.` repeat, `u` and `Ctrl-r`. Undo goes through the editor's undo, so one Vim change is one undo step.
- **Text objects:** `iw aw`, `i( a(` and the other brackets, quotes, `it at`, and Elixir-aware `do … end` blocks. `ie`/`ae` take the tree-sitter node, so `dae` deletes a `def … end`.
- **Search and replace:** `/ ? n N * #`. `:s` and `:%s` with a live preview.
- **Registers and macros:** unnamed, `"a`–`"z`, `"+` for the system clipboard, `q`/`@` macros, and marks `m` with `'` and `` ` ``.
- **Ex commands:** `:w :q :wq :x :e <file>`, `:<line>`, `:noh`, `:vsp/:sp` once splits exist, and `:` opening a small command line with completion.
- **IDE actions:** familiar keys map to them: `gd` (definition), `gr` (references), `K` (hover), `[d ]d` (next/previous diagnostic), `<leader>`-style bindings through the user keymap (ADR 0454). The defaults follow common LazyVim habits, including space as leader.
- **User mappings:**
  - The user keymap (ADR 0454) takes per-mode Vim mappings in Vim notation: `nmap <leader>ff GoToFile`, `imap jk <Esc>`, `nnoremap <C-h> <C-w>h`.
  - The right-hand side is either keys (recursive or not, as in Vim) or an Iridis action by name. This is the target V-02 imports into.
- **Interactions:** Vim keys never swallow the completion menu, snippet placeholders, the refactor preview or the debugger's keys. With a menu open, `Ctrl-n`/`Ctrl-p` move through it.

**Not in scope:** Lua or vimscript configs, plugins, and `:terminal` (Iridis has its own terminal).

**Acceptance:**
- A scripted test suite runs keystroke sequences against expected buffer and cursor states. Cover at least 150 cases, including counts, dot-repeat of each operator with each motion family, and text objects on Elixir code.
- One Vim change is one undo step.
- `edit.input` is unchanged in paired runs, with Vim on and with Vim off.
- An experienced Vim user can edit a Phoenix controller without reaching for the mouse. The founder's tester is the real check.

### V-02 — Bring your Neovim: import mappings, leader and options
**Status:** done on Linux, awaiting the lead's review, the founder's macOS and Windows check and the Neovim tester (2026-12-23; ADRs 0740–0750, `docs/alpha/neovim.md`). The three fixtures import as their goldens say; the import stops at 10 s with a report (checked on Neovim 0.9.5, 0.11.7 and 0.13.0); with no Neovim the static path imports every kickstart `vim.keymap.set` line. **Not met:** 71 of LazyVim's 162 leader mappings (43.8 %) land on an Iridis action, not 80 %: the 85 misses each name a missing Iridis feature (ADR 0750 lists them) · **Depends on:** V-01 · **Crates:** `ide-nvim` (new), `ide-ui` (`nvim_import/`, `vim/`) · **Budgets:** none (an explicit, one-off import)

**Why:** a Neovim user's muscle memory is his own config: leader mappings, plugin keys (Telescope, the file tree, LSP, git) and options. Without them, even a good Vim mode feels foreign.

**Scope:**
- **"Import from Neovim…":** in the first-run sheet when `nvim` is found, and in the palette.
  - With the user's consent, Iridis runs his Neovim headless (`nvim --headless`, his config loaded) and reads the effective state through the API:
    - `nvim_get_keymap` for each mode, with `lhs`, `rhs`, `desc` and whether a callback is set;
    - `mapleader` and `maplocalleader`;
    - the options Iridis supports: `number`, `relativenumber`, `tabstop`/`shiftwidth`/`expandtab`, `scrolloff`, `clipboard`, `ignorecase`/`smartcase`, `wrap`, `cursorline`.
  - Nothing is installed or changed in his config.
  - Plugin managers can try to download plugins at startup. The import runs with a timeout and reports this rather than hanging.
- **Translation:**
  - Key-to-key mappings become V-01 user mappings as they are.
  - Mappings to Lua callbacks or plugin commands map to Iridis actions through a table of common plugins:
    - pickers: Telescope, fzf-lua and snacks.picker. File, grep, buffers, symbols and diagnostics map to Go to File, Find in Files, open tabs, Go to Symbol and Problems.
    - file trees: neo-tree, nvim-tree, oil and mini.files.
    - the built-in LSP: `vim.lsp.buf.*` and `vim.diagnostic.*`.
    - gitsigns and fugitive.
    - trouble, conform (format), neotest (run test), toggleterm and Comment/mini.comment.
  - Matching uses the command string, the callback's `desc` and its source file.
- **Import report, before saving:**
  - It lists what was imported, mapped (to which action) and skipped (with the reason), plus conflicts with Iridis defaults. Each row can be untoggled.
  - The result is written as plain lines in the user keymap, so he can read and edit it. Re-importing replaces only the imported block.
- **Without Neovim installed:** paste an `init.lua`/`init.vim`, or open its file. Only the statically readable `vim.keymap.set`/`map` lines and `vim.opt`/`set` lines are taken from it, and the report says the rest needs Neovim.

**Not in scope:** running Lua plugins inside Iridis, and keeping the import in sync with later config changes (re-import instead).

**Acceptance:**
- Fixture configs import as expected, each with a golden report and keymap: a stock LazyVim, a kickstart.nvim, and a hand-written `init.vim`. At least 80 % of the LazyVim default leader mappings land on an Iridis action.
- The import never hangs: it gives up within 10 s, with a report.
- With no `nvim`, the static path imports the `vim.keymap.set` lines of the kickstart fixture.

### N-01 — New to Elixir: learn while you work
**Status:** done on Linux, awaiting the lead's review, the founder's review of `docs/alpha/neovim.md` and the macOS and Windows check (2026-12-23; ADRs 0690–0702). New Project's Learn Elixir template (8 exercises as failing tests, Phoenix optional and offline), "N of 8 solved" in TESTS, plain-language explanations of 16 error kinds in the diagnostic popover and TEST RESULTS with Apply Suggested Fix (Alt+Enter), Keys for This View (`?`) with a provider hook for V-01, a "New to Elixir?" first-run section · **Crates:** `ide-ui`, `ide-mix`, docs

**Scope:**
- **"Learn Elixir in Iridis":** a guided sample project from the New Project wizard. It has short exercises as failing tests (pattern matching, pipes, structs, GenServer, a Phoenix route). The test cockpit shows progress. Each exercise links to the matching HexDocs and Elixir guide page.
- **Plain-language errors:** the common compile and runtime errors (`FunctionClauseError`, `MatchError`, `UndefinedFunctionError`, a missing `end`, `KeyError`, a pinned-variable mismatch, an undefined module or alias) carry a one-paragraph explanation and a "show me" fix where one is safe. These are shown in the problem popover and the test cockpit.
- **Discoverability for keyboard users:**
  - Every feature is reachable from the palette (already tested).
  - A "Keys for this view" sheet (`?`), for both the Vim and the default keymaps.
  - A "Neovim user? Start here" page in the docs: where Telescope, LSP actions, the file tree and the terminal map to in Iridis.
- **Built-in learning tools:** the first-run sheet points at the tools that help most while learning: the macro viewer, IEx with Evaluate Selection (C-20), and the runtime view for seeing processes.

**Acceptance:**
- The learning project's exercises pass when solved and fail with a helpful message when not.
- Each listed error shows its explanation, with tests on real compiler output from Elixir 1.19 and 1.20.
- The Neovim page is reviewed by the founder.

### B-08 — Editor split groups
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0770–0784; alpha; ADR 0711; renamed from B-07, which is the themes ticket: ADRs 0679, 0685, 0711 and 0750 say B-07; spec ED-01 lists "split" as P0). Split right/down, one file in several groups (owner and mirrors, one undo), focus and move keys, dividers, tab drag to an edge, session restore of groups, tabs and sizes, Vim's `:sp`/`:vsp`/`<C-w>`, the tab commands, five editor toggles (soft wrap included). LazyVim coverage 86 of 162. `edit.input`, `edit.open` and `ttw.s1` unchanged in paired runs with 1 and 3 groups (ADR 0784). Not landed: relative line numbers and zen mode (ADR 0783) · **Crates:** `ide-ui`, `ide-nvim` · **Budgets:** `edit.input`, `edit.open` unchanged; `ttw.s1` unchanged with a restored split layout

**Scope:**
- **Groups:**
  - Split right and split down, from the palette, the tab context menu, a drag of a tab to an edge, and the keys (Ctrl+\ / ⌘\).
  - Each group has its own tabs.
  - The same document can be open in two groups. Each view has its own cursor and scroll position; the text is shared and undo is one history.
- **Moving between groups:** focus with Ctrl+K arrows or Ctrl+1/2/3, and move a tab with Ctrl+Alt+arrows. Closing a group's last tab closes the group.
- **Layout:** drag the dividers to resize. Session restore brings back groups, tabs and sizes.
- **Panels follow the group:** go to definition, test failures and debugger stops open in the focused group, unless the file is already visible in another one.
- **Vim:** V-01 has merged, so wire its `:vsp`, `:sp` and `<C-w>` keys to these groups. They are `ExEffect::Split`/`Window` requests (ADR 0685), handled in `editor/vim_keys.rs`. V-02's imported `<C-w>` mappings must then land on actions.
- **Tab commands** (from V-02, ADR 0750 lead note): Close Other Tabs, Close Tabs to the Left/Right, First/Last Tab, Pin Tab. Put each in the palette and the tab context menu, and give it an action id V-02's translation table can target.
- **Editor toggles** that map to settings already present (line numbers, whitespace, indent guides, inline diagnostics): one palette action each. Stretch goals: relative line numbers, soft wrap, zen mode.

**Acceptance:**
- Two views of one file stay in sync on every edit, with no lost edits (ADR 0001's checks).
- V-02's LazyVim coverage golden is re-blessed, and the new actions raise its count. Record the new number.
- Restore after a restart reproduces the layout.
- Paired `edit.input` runs show no change with 1 and with 3 groups.

### E-06 — Interactive supervision graph
**Status:** done on Linux (2026-12-23; alpha; founder, 2026-12-23; ADR 0711 overrules spec §2.3 "graphs out"; ADRs 0720–0733, `docs/perf/e-06-graph.md`; budgets proposed in ADR 0730 for the lead; macOS and Windows to be checked by the founder) · **Depends on:** E-02, E-03, E-04 · **Crates:** `ide-ui` (`runtime_ui/graph/`), `ide-runtime` (read-only use of `SupervisionTree` / `ProcessTable`) · **Budgets:** new, proposed in an ADR: `runtime.graph.frame` (pan and zoom frame time p95 at 10,000 processes ≤ 8 ms of work) and `runtime.graph.layout` (incremental relayout p95 ≤ 4 ms)

**Why:** the supervision tree is the BEAM's signature. A graph you can move, filter and watch restart is what people will share. It also teaches OTP to newcomers: kill a worker and watch its supervisor bring it back.

**Scope:**
- **Data:** the same data as the tree view (E-02's incremental refresh), with no extra helper load. The graph is another view of `SupervisionTree` and `ProcessTable`. A toggle switches between tree and graph, keeping the selection.
- **Layout:**
  - A tidy tree (top-down, or left-to-right), linear time.
  - Large dynamic supervisors are drawn as one group node with a count and a small activity strip, and expand on demand in pages, like E-02's limits.
  - Stable between refreshes: new and exited nodes animate in and out, and nothing else jumps.
- **Interaction:**
  - Pan, zoom (wheel, trackpad pinch, keys) and a minimap.
  - Collapse and expand subtrees.
  - "Focus this subtree".
  - **Drag nodes to rearrange.** Pinned positions are saved per project, keyed by application and child id, not by PID, so they survive restarts. "Reset layout" clears them.
- **Filter and search:**
  - Search by name, registered name, module, PID or application, with matches highlighted and the rest dimmed.
  - Filters: application, process kind (supervisor, worker), "only processes with a message queue above N", and "restarted recently".
  - **Colour by metric:** memory, reductions per second, or message queue length, with a legend.
- **Overlays:**
  - Links and monitors, toggled, as edges for the selected node or subtree.
  - An optional small force layout for just that neighbourhood.
- **Live events:**
  - Restarts flash on the node, with the count and the previous PID.
  - Crashed processes turn red, with the exit reason on hover.
  - Refresh can be manual or on an interval (off by default; at most 1 per second; it uses the incremental refresh).
- **Actions:**
  - Click a node to open the state inspector (E-03), and go to its source (E-04).
  - Context menu: copy PID; and, in dev and trusted projects only, with a confirmation, Kill process (to watch the restart).
- **Keyboard and accessibility:**
  - Arrow keys move along the tree, Enter opens the inspector, `/` searches.
  - Nodes have accessibility roles and labels, like F-03a's rows.
- **Drawing:** custom GPUI canvas painting, with culling to the viewport, text drawn only above a zoom level, and no per-frame allocation in the steady state.

**Acceptance:**
- **Correctness** on the 10,000-process lab VM (A-12): the graph shows the same tree as the tree view. Killing `OtpLab.Config` flashes one restart with the previous PID, and pinned positions survive the restart.
- **Speed:** pan and zoom stay within the proposed `runtime.graph.frame` budget with 10,000 processes; a refresh that changes 50 nodes relayouts within `runtime.graph.layout`.
- **Usability:** search and filter dim and highlight within one frame of typing; the screenshots in both themes meet the U-01 polish bar.
- N-01's learning project gets an exercise that uses the graph: kill a worker, watch the restart, read the strategy.

### O-01 — Readable output: errors, crash reports and logs without the flood
**Status:** done on Linux, macOS and Windows checks pending (2026-12-23; alpha; founder, 2026-12-23; ADR 0711; ADRs 0790–0809, `docs/perf/o-01-readable-output.md`; `log.flood` frame p95 4.0 ms and latency p95 60 ms, append cost unchanged in paired runs; budgets and the `log-flood-50k` fixture proposed in ADR 0808 for the lead; see the progress entry's "Not landed") · **Crates:** `ide-ui` (`runtime_ui/log.rs`, the job output pane), `helper/` (a Logger handler), `ide-runtime` (hot: additive only) · **Budgets:** console append cost unchanged; new, proposed in an ADR: `log.flood`: 50,000 lines at full speed keep frame work p95 ≤ 8 ms, and new lines show within 100 ms

**Why:** Elixir's output is honest but loud. A Phoenix request prints a dozen lines. A GenServer crash prints the whole state and the last message. One missing `end` cascades into many compile errors. Newcomers drown in it, and experienced developers scroll past the one line that matters.

**Principle:** the raw text is always kept, and is one toggle ("Raw") or one copy away. Structure is drawn over the text, never in place of it.

**Scope:**
- **Entries, not lines:**
  - Multi-line records become one entry with a headline, collapsed by default when long: an exception with its stack trace, a crash report, a compile error with its snippet, a Logger message with metadata.
  - Recognition is incremental, per line, off the UI thread. Instrumented runs (E-01) get exact structure from a Logger handler the helper installs. Plain runs and pasted text use a text recogniser.
- **Stack traces:**
  - Project frames are shown and clickable.
  - Dependency and Elixir/OTP frames fold to "+9 frames in deps and Elixir", using D-03's classification.
  - The first project frame is the entry's link.
- **Big terms:**
  - `inspect` output (structs, `%Plug.Conn{}`, sockets, changesets, long lists) folds to one line, and expands into the same tree used by the debugger and Evaluate (TermView), with search inside.
  - Changeset errors are summarised as `field: message`.
  - Secrets are masked as in DBG-07.
- **Crash reports:**
  - "GenServer X terminating" becomes one card: process and name, reason, last message, state (folded) and stack, with links to the module and to the process in the runtime view if it is still alive.
  - Supervisor restart reports attach to the same card ("restarted 3 times").
- **Less repetition:**
  - Identical entries collapse with a count and first and last time.
  - Compile warnings are de-duplicated across recompiles.
  - For a compile cascade, the first error is marked as the likely cause and the rest are grouped under it.
- **Phoenix and Ecto:**
  - Lines are grouped by request (Logger `request_id`) into one row per request: verb, path, status, time.
  - A row expands to params, logs and queries.
  - Requests that raised are red and open the error entry.
  - Ecto query lines fold into a count and total DB time per request. The same query repeated in one request gets an N+1 hint.
- **Finding the signal:**
  - Filter by level, application, or errors only, with text search.
  - A "since last save" marker after each recompile, and "Show only new".
  - Pause and follow.
- **Explanations:** recognised exceptions carry N-01's plain-language explanation, in the same format as the problem popover.
- **Where:**
  - the run console;
  - the job output pane (this also lifts C-17's 32-line limit);
  - logs captured in test failures (D-03).
- **The terminal (IEx and the shell):** `file:line` links are clickable, and "Open last error in readable view" works there. Full structure inside a terminal emulator is out of scope.

**Acceptance:**
- Recordings of real output from the phoenix fixture: a request error, a GenServer crash with a large state, a compile cascade from a missing `end`, an Ecto N+1 and a log flood. Each yields the expected entries, with raw text identical to the input. Captured on Elixir 1.19 and 1.20.
- The `log.flood` budget holds, and console append cost is unchanged in paired runs.
- In an instrumented run, structure comes from the Logger handler. In a plain run the text recogniser gives the same entries for the recorded cases.
- No secret from the redaction canaries appears in a card, a tree or the copy of an entry.

### O-02 — Actionable errors: jump to the suspect line, offer the fix
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0850–0867; alpha; founder, 2026-12-23: "help navigate to the closest suspected offending line of code with suggestions on the fix"; ADR 0711). New crate `ide-suspect` (pure): compiler hints, missing `end`/brackets, runtime errors, test failures, each suspect and fix labelled certain or likely with why. Go to Suspect (F4) from output entries, crash cards, TEST RESULTS, Problems, the terminal and the failed-recompile banner opens the line and a card with the clauses, value against pattern, fixes and N-01's words. Ctrl+. lists quick fixes first (Iridis's and Expert's), then refactorings. Every edit fix opens C-19's preview and applies as one undo step. The helper's pure CLAUSE_MATCH (0x0400, capability bit 10) compares a FunctionClauseError's clauses without running app code. Corpus: 33 cases × 2 Elixirs, certain 50/50, likely 16/16 (in-sample), 22/22 fixes compile or pass. Not landed: ADR 0867 · **Depends on:** O-01 (entries), N-01 (explanation records), C-19 (the edit preview) · **Crates:** `ide-ui`, `ide-mix`, `ide-lsp`, `helper/`, `ide-runtime` (hot: additive only) · **Budgets:** none on the edit path; finding the suspect is lazy, when an entry, notice or problem is shown

**Why:** Elixir already says what went wrong. The IDE can say where to look and what to change, and make the change one key away.

**Principle (spec anti-goal: no AI where compiler and runtime evidence suffice):**
- Every suspect location and every fix comes from evidence: the compiler's own hint, the exception's data, the stack, the parse tree or the index.
- Each one carries a label: **certain** (the compiler or runtime said so) or **likely** (a heuristic, which says why).
- Fixes are previewed edits, applied as one undo step and never applied automatically.

**Scope:**
- **One key from any error:**
  - "Go to Suspect" works from an O-01 entry, a crash card, a failed-recompile notice, a test failure or a Problems row. It opens the closest project line, with the fixes in a popover.
  - Ctrl+. (⌘.) offers quick fixes first, then refactors, as IntelliJ's Alt+Enter does. Expert's own quick-fix code actions are listed there too. Today they are detected but not shown.
- **Failed recompile in the running app (C-10):** a notice like "Recompile failed: lib/shop/cart.ex:42, missing `end` (likely after line 37)", with Jump and Fix. The app keeps running its old code, and the notice says so.
- **Compile errors and warnings:**
  - **Fixes from the compiler's own hints:**
    - "did you mean" for an undefined function, variable or module, offering each candidate;
    - unused variable → prefix with `_`;
    - unused alias or import → remove;
    - deprecated → the stated replacement;
    - an undefined module that exists in the index → add the `alias`.
  - **Missing `end` or mismatched delimiters:** the compiler reports the opening `do` line. The likely spot for the missing `end` is found from the parse tree and from where indentation first goes back to the opening line's level. The fix is to insert `end` there.
  - **A missing dependency** ("module X is not available" for a module that belongs to a known Hex package): offer Add Dependency (C-12's previewed edit) or Mix: Get Dependencies.
- **Runtime errors.** The suspect is the top project frame, with extra help per exception:
  - **`FunctionClauseError`:**
    - The suspect is the call site, not the function.
    - The helper re-runs each clause head's pattern and guard against the given arguments, which are taken from the exception or the error entry. That is a pure match, and it runs nothing from the app.
    - It shows which argument failed which pattern, highlighted in the clause heads.
    - Fix offers: add a clause for this shape (a stub), or go to the caller.
  - **`MatchError` and `CaseClauseError`, `WithClauseError`:** point at the `=`, `case` or `with`, and show the value against the pattern.
    - Fix: add a clause for that value. For `{:error, _}` matched against `{:ok, x}`, offer the `case` / `with` rewrite.
  - **`KeyError`:** list the keys present, and offer the nearest by edit distance.
    - For a missing assign, point at the LiveView or controller that renders the template, and offer the `assign`.
  - **`UndefinedFunctionError`:**
    - the module isn't loaded → alias or dependency;
    - a wrong arity → list the arities that exist;
    - the function is private → offer to make it public.
  - **`Protocol.UndefinedError` for `nil`:** point at the call, and offer a guard or a nil clause.
  - **Ecto:**
    - `Ecto.NoResultsError`: go to the `get!`, and offer `get` with a nil branch.
    - A missing table or column: offer "Run pending migrations" (C-23).
    - A connection refused: say whether Postgres is reachable, and offer to show the Repo config.
- **Test failures:**
  - For an `assert actual == literal`, offer "Use actual value as expected", showing the diff first.
  - "Go to Suspect" goes to the first project frame below the test, the code under test, when the stack has one.
- **Learning:** each fix shows N-01's one-paragraph explanation, so a newcomer learns why the fix works.

**Not in scope:** AI suggestions. An opt-in assistant could consume these labelled records later; that needs its own ADR.

**Acceptance:**
- A corpus of real errors from the phoenix and learning fixtures, captured on Elixir 1.19 and 1.20, at least 25 cases across the kinds above. Each case has the expected suspect location, label and fix.
- Every applied fix compiles, or makes the failing test pass, and undoes in one step.
- A "likely" suspect is at the right line in at least 80 % of the cases with a known answer, and the misses are listed in the ADR.
- The clause-match check runs no app code: it is a pure pattern and guard evaluation in the helper, with guards limited to the guard-safe built-ins.
- Ctrl+. shows Expert's quick fixes alongside Iridis's.

### C-09b — Git: stage, commit, blame, branches
**Status:** done on Linux, macOS and Windows checks pending (2026-12-23; ADRs 0810–0827; blame-10k p95 234 ms, `git.blame` budget and `blame-10k` fixture proposed in ADR 0815; status refresh unchanged in paired runs; LazyVim coverage 82/162; inline end-of-line blame not landed) · **Depends on:** C-09 · **Crates:** `ide-git`, `ide-ui` · **Budgets:** status refresh unchanged; blame for a 10,000-line file p95 ≤ 300 ms off the UI thread

**Scope:**
- **Changes view:**
  - Stage and unstage files and hunks (and lines from the diff view), discard with confirmation, commit with a message, amend.
  - Commit runs the installed `git` with controlled arguments, so hooks and signing work as configured.
- **Blame:** a toggleable gutter or inline annotation with author, date and summary; click to see the commit's diff.
- **Branches:**
  - Switch, create, and see ahead/behind counts.
  - Fetch, pull and push run `git` in the terminal style, with output shown and credentials left to git's own helpers. Iridis never stores credentials.
- **Safety:** every write is an explicit command; nothing runs on a timer; untrusted folders allow these, since git doesn't run project code. Hooks are the exception: they are project code, so a commit in an untrusted folder runs `git` with `core.hooksPath` pointing at an empty folder, and says so.

**Acceptance:**
- Stage a hunk, commit, and see the status clear.
- Amend works.
- Blame matches `git blame --porcelain`.
- A commit in an untrusted folder runs no hooks.
- An external `git` command refreshes the view (C-09 behaviour holds).

### C-22 — Credo and Dialyzer in Problems
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0830–0842; alpha; ADR 0711; spec Preview 1). Credo on save of the saved files (300 ms debounce, coalesced, deferred and cancelled for test runs) and on demand; Dialyzer on demand with PLT progress and Dialyxir's cache; both through the job queue in their own `MIX_ENV`, cancellable, nothing in an untrusted folder. Problems by producer with source chips, a Credo category/priority filter, a details pane with the check's docs read from the installed package, and "Disable for this line" in the project's comment style. Gated tests on `lint_demo` pass on 1.19.7 and 1.20.5. Not landed: ADR 0842 · **Crates:** `ide-mix`, `ide-ui` · **Budgets:** none on the edit path; runs are background jobs

**Scope:**
- **Credo:**
  - When the project depends on `credo`: run `mix credo --format json` (strict or not, as `.credo.exs` says) on save of changed files and on demand.
  - Results go to Problems and the editor squiggles with their check name, and an explanation from the check's own docs.
  - Quick filters by category and priority. "Disable for this line" inserts the project's style of comment.
- **Dialyzer:**
  - When the project depends on `dialyxir`: run on demand ("Run Dialyzer").
  - The PLT build shows progress and is cached.
  - Results go to Problems with a note that success typings are not proofs.
- Both respect trust (G9), run through the job runner (C-05) without competing with test runs, and are cancellable.

**Acceptance:**
- On a fixture with a Credo issue and a Dialyzer warning, both show in Problems with correct locations.
- Fixing the Credo issue and saving clears it.
- No run happens in an untrusted folder.

### C-23 — Phoenix routes, HEEx navigation, Ecto schemas and migrations
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0890–0909; alpha; ADR 0711; spec Preview 1 and the Phoenix and Ecto rows). Framework facts read from source beside the index (incremental, prefiltered, off the UI thread), so routes, HEEx navigation and schemas work untrusted. A Phoenix view in the editor area has Routes (verb, path, handler, pipelines, uses; go to the action; Find Uses of `~p`; confirmed against `mix phx.routes`), Schemas (fields, associations, embeds, changesets, migrations) and Migrations (status from `mix ecto.migrations`; Migrate, Roll Back One and New Migration, each confirmed with the exact command; dev only). In HEEx: go to component, attr and slot definitions, attr and slot completion, and Phoenix's own call checks in Problems. `~p` goes to its route. Gated tests on Elixir 1.19.7 and 1.20.5 match `mix phx.routes`, the compiler's component warnings and `mix ecto.migrations`, and roll back. Not landed: ADR 0909 · **Crates:** `ide-index`, `ide-mix`, `ide-ui` · **Budgets:** index budgets unchanged (paired runs); framework build proposed in ADR 0907

**Scope:**
- **Routes explorer:**
  - Every route from the router: verb, path, controller or LiveView, action, pipeline.
  - It comes from the index statically, and from `mix phx.routes` in trusted projects to confirm.
  - Click goes to the action.
  - `~p"/path"` goes to its route, and from a route you can find its verified-route uses.
- **HEEx:**
  - `<.component>` and `<Module.component>` go to their definitions.
  - Completion for `attr` and `slot` names from the component's declarations.
  - A diagnostic for an unknown required attr.
- **Ecto:**
  - A schema browser: fields, associations, embeds, with links to changesets and migrations.
  - A migrations panel: status from `mix ecto.migrations`, with migrate, rollback one step, and generate, each with a confirmation and the exact command shown, in dev only.

**Acceptance:**
- On the phoenix fixture, the routes list matches `mix phx.routes`.
- `~p` and component navigation work.
- Migration status matches `mix ecto.migrations`, and a rollback works with a confirmation.

### L-01 — Erlang: editing, language server, files inside Mix projects
**Status:** later (post-alpha; founder, 2026-12-22: "they can wait") · **Crates:** `ide-index`, `ide-lsp`, `ide-ui`, `ide-mix`

**Scope:**
- **Grammar:** a tree-sitter Erlang grammar for highlighting, outline, folding and the index. Candidate: WhatsApp's `tree-sitter-erlang`. Verify its licence before use.
- **Language server:** ELP (WhatsApp) or erlang_ls, downloaded at runtime with consent like Expert, never bundled. Research and compare speed, features and licences in an ADR.
- **Mix projects:** `src/*.erl` and `include/*.hrl` in Mix projects get full editing. Go to definition crosses from Elixir to `:module.fun` in project Erlang.
- **Debugger:** check that it works on Erlang modules (`erl_debugger` is native to Erlang), with Erlang-syntax variables and values.

**Acceptance:** on a Mix project with Erlang sources, Erlang files have highlighting, outline, diagnostics and definitions, and a breakpoint in an `.erl` file stops with its variables.

### L-02 — Erlang: rebar3 projects
**Status:** later (post-alpha) · **Depends on:** L-01 · **Crates:** a new `ide-rebar` or a generalised `ide-mix`, `ide-exunit`, `ide-ui`

**Scope:**
- **Project model:** open and trust a rebar3 project (`rebar.config`, apps, profiles, `_build`).
- **Builds:** compile with problems, deps (Hex through rebar3), and the shell (`rebar3 shell`) in the terminal.
- **Tests:** eunit and Common Test results in the test cockpit.
- **The rest:** run and debug apps and tests, and the runtime view.

**Acceptance:** on a fixture rebar3 project, open, compile, test, debug a test and inspect the runtime all work.

### L-03 — Gleam: editing, build and test
**Status:** later (post-alpha) · **Crates:** `ide-index`, `ide-lsp`, `ide-ui`, a new `ide-gleam`

**Scope:**
- **Editing:** a tree-sitter Gleam grammar (verify its licence), and the language server built into the `gleam` binary.
- **Projects:** detect projects from `gleam.toml`; `gleam build`, `gleam test` (gleeunit) and `gleam run`; deps through `manifest.toml`; a toolchain doctor entry for `gleam`.

**Acceptance:** a fixture Gleam project edits, builds and tests in Iridis, with results in the test cockpit.

### L-04 — Gleam: debugging research spike
**Status:** later (post-alpha) · **Depends on:** L-03

Gleam compiles to Erlang, so the debugger sees the generated code. Measure how much of a Gleam source the generated Erlang maps back to:
- line information;
- variable names;
- function names, for `pub fn` and private functions;
- pipes, `use` and closures.

Then decide in an ADR between three options: map breakpoints and frames back to Gleam (like the Elixir mapping, ADR 0491), debug the generated Erlang with a source link, or wait for upstream support.

**Acceptance:** an ADR with measurements on a real Gleam project, and a go/no-go for a Gleam debugger ticket.

### FW-01 — Framework adapter contract: DSL rules, runtime inspectors, checks
**Status:** later (post-alpha; ADR 0710) · **Crates:** `ide-index` (hot), `ide-runtime` (hot), `ide-ui`, `helper/` · **Budgets:** index budgets unchanged with no adapter active; `index.cold` within 5 % with both FW-02 and FW-03 active on their fixtures

**Why:** Elixir libraries define things with macros, so a generic index doesn't see them. One contract lets every library adapter plug into the index, the runtime view and Problems the same way. It is proved on Oban and Absinthe before anything is public (ADR 0710).

**Scope:**
- **Activation:** an adapter turns on when its package is in `mix.lock`, with a version range, and costs nothing otherwise.
- **DSL rules (declarative, data not code):** macro call patterns, plus their nesting, map to symbols (name, kind, parent, range). The index, outline, Go to Symbol, references and breadcrumbs consume them. The rules are evaluated during indexing, against the parsed tree.
- **Runtime inspectors:**
  - Helper methods per adapter in their own protocol range, behind a capability bit.
  - Typed results (table, tree, detail, actions) rendered by shared native components.
  - Pull-only, paged, time-limited and trust-gated, like C-20.
- **Checks:** adapter diagnostics carry N-01's plain-language explanation and an optional safe fix.
- **Actions:** adapter commands are registered in the palette and the context menu.

**Acceptance:**
- FW-02 and FW-03 use only the contract, with no adapter-specific code in the index or the runtime view.
- With no adapter active, the index budgets are unchanged in paired runs.

### FW-02 — Oban: workers, queues and jobs
**Status:** later (post-alpha) · **Depends on:** FW-01 · **Fixture:** a Phoenix + Postgres + Oban project (New Project can already generate one)

**Scope:**
- **Navigation:**
  - Workers (`use Oban.Worker`, with their `queue:`, `max_attempts:` and `unique:` options) are symbols.
  - From `MyWorker.new(args) |> Oban.insert()` you can go to `perform/1`, and back to where the worker is enqueued.
  - Queues and cron entries in `config/*.exs` link to their workers.
- **Checks:**
  - Atom-key matches on job args in `perform/1`, with an explanation: args are stored as JSON and come back with string keys.
  - A cron entry naming a worker that doesn't exist.
  - An invalid cron expression.
  - A queue used by a worker but not configured.
- **Runtime inspector, in the running app:**
  - Counts per queue and state: available, scheduled, executing, retryable, completed, discarded and cancelled.
  - A jobs table with args (secrets masked), attempts, errors and their stack traces linked to source.
  - Actions in dev only, with a confirmation: retry, cancel, or run now.
  - The data comes through the app's own Oban and Repo via the helper, with no separate database credentials.
- **Tests:** jump between `assert_enqueued` / `perform_job` and the worker. Trace Calls (C-20) on `perform/1` works from the worker.

**Not in scope:** Oban Pro features (workflows, batches, the smart engine), beyond not breaking when Oban Pro is present.

**Acceptance:**
- On the fixture: enqueue a job from IEx and see it in the inspector; a failing job shows its error with a source link; retry works.
- The arg-key check fires on real code and is silent on string-key code.
- Gated tests on the Oban versions the fixture pins.

### FW-03 — Absinthe: schema navigation, query runner and resolver trace
**Status:** later (post-alpha) · **Depends on:** FW-01 · **Fixture:** a Phoenix + Absinthe (+ Dataloader) project

**Scope:**
- **Navigation:**
  - `object`, `input_object`, `enum`, `interface`, `union`, `field`, `query`/`mutation`/`subscription` blocks and `import_types` are symbols with a schema outline.
  - From a field you can go to its resolver (`resolve &Resolvers.User.get/3`, `dataloader(...)`), and from a resolver to the fields that use it.
- **Checks:**
  - A field referencing an undefined type.
  - A resolver function that doesn't exist or has the wrong arity.
  - Types defined but never reachable from the schema root.
- **Query runner:**
  - A panel that runs a GraphQL document with variables against the running app's schema through the helper (`Absinthe.run/3`), with an optional context.
  - Results and errors show in a tree, and errors link to the resolver.
  - Completion and validation of the document come from the running schema's introspection.
- **Resolver trace:**
  - Per-field resolver timings for one query, built on C-20's trace infrastructure.
  - It flags repeated resolver calls for the same field, the usual N+1 sign when Dataloader isn't used.
- **GraphQL in strings:**
  - Highlighting and schema completion inside GraphQL documents in test files and module attributes.
  - Needs a GraphQL grammar under an allowed licence. Check before adopting one.

**Acceptance:**
- On the fixture: field to resolver and back; a query runs from the panel with variables; a query that causes N+1 is flagged and the Dataloader version is not.
- Gated tests on the Absinthe versions the fixture pins.

### FW-04 — User integrations: declarative packs, then project-side Elixir integrations
**Status:** later (after FW-02 and FW-03 ship; needs its own ADR first, per ADR 0710)

**Scope (for the ADR to settle):**
- **Declarative packs in TOML:** DSL rules (FW-01's format), snippets, tasks, keymaps and themes, from a project folder or the user's config. They are data only and run nothing.
- **Project-side Elixir integrations:**
  - A dev-only dependency implementing a small behaviour.
  - It runs in the project's own VM, so only in trusted projects (G9), and adds inspectors and checks through FW-01's contract.
- **Contract rules:** versioning, compatibility checks, error isolation (an integration that fails or times out is disabled, with a notice), and limits.
- **Not in scope:** a marketplace, arbitrary UI code, and in-process native or script plugins. A WASM host is reconsidered only if packs plus project-side Elixir can't meet real requests (ADR 0710).

**Acceptance:**
- An ADR covering the questions above.
- One external-style pack (for example, DSL rules for a library we don't ship an adapter for) works end to end from a fixture.

### AI-01 — Iridis as an MCP server: index, problems, suspects, tests and the running BEAM for any agent
**Status:** later (post-alpha; ADR 0970) · **Crates:** new `ide-mcp`, `ide-index` (read), `ide-suspect` (read), `ide-runtime` (read, trusted only), `ide-ui` (settings) · **Budgets:** none on the typing path; `edit.input` unchanged with a client querying

**Why:** Claude Code, Codex, Gemini CLI and other agents call tools from MCP servers. Through Iridis's tools they get what only Iridis knows, including the running app, and the tools are ours to maintain.

**Scope:**
- **Server:** a local-only MCP server (stdio plus a localhost transport with a token), off until enabled per project, with copy-paste setup for Claude Code and Codex.
- **Read tools:** definitions, references, symbols and docs from the index; Problems; Go to Suspect's suspect and fixes for an error; the last test run's failures.
- **Runtime tools, trusted projects only, through the helper:** the supervision tree, a process's state, mailbox length and links, the tracing the runtime view already does, with the same limits.
- **Not in scope:** edits through MCP (agents edit files with their own tools; Iridis shows the changes as usual), and running Mix through MCP.
- **Rules:** untrusted folders expose no runtime tools; index tools need an explicit per-project opt-in; nothing is logged with secrets; tool output is bounded.

**Acceptance:** a gated test drives the server with a scripted MCP client over both transports. With Claude Code and Codex configured against it, an agent answers "which process owns this ETS table" and "why does this test fail" from Iridis's tools, recorded in the progress log (this run uses the founder's own accounts, after asking).

### AI-02 — Agent panel over ACP: Claude, Codex and Gemini without vendor-specific code
**Status:** later (post-alpha; after AI-01; ADR 0970) · **Crates:** new `ide-acp` (on the Apache-2.0 `agent-client-protocol` crate), `ide-ui`, `ide-proc`, `ide-term` · **Budgets:** `edit.input` unchanged while an agent streams; a new panel streaming budget proposed by the ticket

**Why:** one open protocol serves every agent in the ACP registry, so we don't maintain one integration per vendor.

**Scope:**
- **Agents:** chosen from the ACP registry (Claude through `claude-agent-acp`, Codex through `codex-acp`, Gemini CLI natively), downloaded or run at runtime with consent and never bundled, with a doctor for missing runtimes such as Node.js.
- **Panel:** threads, streaming messages, tool calls, plans, and @-mentions of files, symbols, Problems and suspects.
- **Edits:** proposed edits as C-19 previews with accept and reject per hunk, applied as one undo step.
- **Permissions:** native permission prompts. Agent terminal commands run through ide-proc and ide-term under the trust rules.
- **Sign-in:** through each vendor's own flow. Iridis stores no API keys and takes no part in billing.
- **Rules:** disabled in untrusted folders; the settings name the vendor that receives code; no telemetry; Zed's GPL client is neither used nor ported.

**Acceptance:**
- **Gated suite:** runs against a scripted ACP agent and the registry's Claude and Codex agents (accounts after asking): an edit accepted, an edit rejected, and a denied command that never runs.
- **Budget:** `edit.input` holds while an agent streams edits.

### F-03a — End-to-end journeys, soak and crash recovery
**Status:** done on Linux, awaiting the founder's macOS run (2026-12-22; ADRs 0620–0628, `docs/testing/journeys-and-soak.md`; `cargo xtask journeys | crash | soak`; focus, test results, reload badge, Recompile, new repository, Stop and memory retention bugs fixed; 25-minute soak passes, the 2-hour run is still to do; open findings in the progress log feed `cargo xtask known-limitations`; leak thresholds proposed for `perf/budgets.toml` in ADR 0625) · **Crates:** `xtask`, `ide-ui` (driver), all · **Spec:** §9.1, G1–G16

**Scope:**
- **Scripted GUI journeys** through the existing driver, covering:
  - new project → add dep → test → debug-free run → reload → commit;
  - open a big project → search → rename → format;
  - a failure cockpit;
  - the runtime view.
- **A soak run** (hours) on `phoenix-with-deps` with periodic edits, test runs and reloads, tracking memory and handle growth, with a leak threshold.
- **Crash recovery:**
  - kill the IDE mid-edit, mid-fetch and mid-generate;
  - kill the helper and Expert;
  - check that owned processes are reaped and state and unsaved text are restored.
- **Redaction:** logs and diagnostics contain no secrets (seeded canaries).
- **Results** feed the F-05 known-limitations list.

### F-05a — Alpha readiness: diagnostics export, issue template, known limitations
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-19; ADRs 0631–0635; `docs/alpha/`, screenshots `docs/demo/img/f05a-*.png`). Help → Export Diagnostics previews a redacted zip (new crate `ide-diag`); the first-run sheet opens after the first screen, so `ttw.s1` and `launch.cold` are unchanged; `cargo xtask known-limitations` generates the limitations page; the GitHub issue form is proposed in ADR 0635 · **Crates:** `ide-ui`, `ide-perf`, `ide-diag` (new), `xtask`, docs

**Scope:**
- **Help → Export Diagnostics:** a zip of the version, OS, GPU, toolchain doctor output, recent trace, logs (redacted) and settings with secrets removed. It is shown to the user before saving and never uploaded.
- **Documents:** an issue template, a known-limitations page generated from open tickets and F-03a results, and alpha release notes.
- **First-run:** a short what's-new and shortcuts sheet.
- **Not in scope:** signing and installers (F-01) and licence and name (F-02), which wait on founder decisions.

### C-18b — Macro viewer in real time
**Status:** done on Linux (2026-12-19; ADRs 0580–0584, `docs/perf/c-18b-macro-realtime.md`; key → confirmed panel p95 ~21 ms on library and phoenix, was ~309 ms; the optimistic echo not built, ADR 0584; `macro.expand` budget proposed in ADR 0583) (founder feedback, 2026-12-19: "there is a delay between typing a character in a macro definition and seeing that character show up in the preview. Is there any way we can make that feel real-time?") · **Depends on:** C-18 · **Crates:** `ide-ui`, `ide-runtime`, `helper/` · **Budgets:** replaces `macro.expand` (pause → panel) with key → panel (proposed); `edit.input` must not regress

**Why:** C-18 measured key → panel p95 at ~310 ms:
- the 200 ms typing pause (most of it);
- the expansion (VM 11–19 ms on a quiet machine);
- the UI applying the result (10–30 ms: `set_value` and re-highlighting the whole output);
- the frame wait.

**Scope:**
- **No fixed pause:** send on every edit, latest wins. At most one request in flight and one queued, and stale results are dropped by generation.
- **Optimistic echo:** an edit to literal code inside the `quote` body, outside any `unquote`, maps to known output ranges (ADR 0503's marks). Patch the output text in the same frame and show it as provisional, then reconcile when the real expansion arrives.
  - Edits inside `unquote(...)` or other macro-time code wait for the real result.
  - A provisional patch that turns out wrong is replaced without flicker.
- **A cheaper UI apply:** apply a minimal diff to the output editor and re-highlight only the changed region, through the P-08 bulk-edit path, instead of `set_value` on the whole output.
- **A cheaper VM step:** recompile only what changed where possible (the macro's own function or module), and keep the compiled module warm. Measure each part.

**Acceptance:**
- An echoed keystroke appears in the panel in the next frame (≤ 16.7 ms after the key, on the UI thread).
- The confirmed expansion reaches the panel within the proposed key → panel budget (target p95 ≤ 50 ms on a quiet machine) on library and phoenix.
- A burst of 20 fast keystrokes leaves the panel matching the final text, with no extra VM requests beyond the latest-wins policy.
- `edit.input` is unchanged (paired runs).

### DBG-00 — Debugger: a state-of-the-art BEAM debugger (alpha must-have)
**Status:** epic, refined (ADR 0495). DBG-01 is done; DBG-02 is `ready` and next in the queue, ahead of C-17. · **Owner:** founder decision (2026-12-18): "A debugger is an absolute must and it needs to be state of the art to be a differentiator. If we have to build our own, I'm okay with that." · **Crates:** new `ide-debug` (hot), `helper/`, `ide-runtime`, `ide-ui` · **Spec:** W1, W2, E-01–E-05

**Distribution (founder decision, 2026-12-19):** "keeping it close for now". The engine and protocol are Iridis-only through the alpha: no DAP adapter and no separate package. The engine stays separable, depending only on OTP behind a thin channel adapter with a versioned, documented protocol, so that releasing it later (for example a Hex package with a DAP adapter) stays cheap. Revisit with the licence decision (F-02).

**Why it can be a differentiator now:**
- Today's Elixir debugging is ElixirLS's DAP over `:int`. `:int` interprets modules (many times slower, no NIFs, timeouts in interpreted code), so most people use `dbg`/`IO.inspect`/`IEx.pry` instead.
- OTP 28 added a native debugger API, `erl_debugger`. It is experimental and needs the emulator started with `+D` and code compiled with `beam_debug_info`. It provides line breakpoints, stack frames, registers and resume without interpreting code.
- WhatsApp's `edb` (Apache-2.0) is built on it and speaks DAP.

**Bar ("state of the art"):** everything a JetBrains or Xcode user expects, plus what only the BEAM can offer.
- **Expected:**
  - line, conditional, hit-count and log breakpoints;
  - step over, into and out;
  - call stack, variables under their **Elixir** names (not `_x@1`), structs and maps pretty-printed and lazily expanded;
  - watches and evaluate in frame;
  - "break on raise" and "break when a process crashes";
  - debug a single test from the gutter (Phase D), and debug the running Phoenix app without restarting it (C-08 warm VM, C-10).
- **BEAM-only:**
  - pausing one process while the rest of the system runs (non-stop), with the paused process's mailbox and links shown;
  - breakpoints scoped to a process, or to "this GenServer handling this message";
  - a warning before a paused process makes its callers time out;
  - stepping through a pipeline that shows each stage's value;
  - a call history recorded by tracing (a bounded "what happened before this breakpoint");
  - attach to nodes from the E-05 node list.
- **Performance:** zero cost for code without breakpoints; no interpreted modules on the default path; the UI thread never waits for the VM.

**Order (refined by DBG-01, ADR 0495):** DBG-02 → DBG-03 → {DBG-04, DBG-05, DBG-06} → DBG-07 → {DBG-08, DBG-09} → DBG-11.
- DBG-10 (the UI) starts after DBG-03 on recorded events and finishes after DBG-07.
- Alpha scope: DBG-02–DBG-11.
- DBG-12 (an `:int` fallback for OTP 27/28) is `later`.
- **Decisions:**
  - Our own non-stop agent on `erl_debugger`, OTP 29+ (ADR 0491; `edb` is all-stop and is a reference only).
  - Modules are instrumented on demand from their own debug chunk, with exact line tables and Elixir variable names (ADR 0492).
  - DEBUG methods on the framed channel, not DAP (ADR 0493).
  - Budgets `debug.break`, `debug.step`, `debug.instrument` and `debug.idle_overhead` (ADR 0494).

### DBG-01 — Debugger spike: engine choice and Elixir mapping
**Status:** done (2026-12-19; ADRs 0490–0495, `docs/perf/dbg-01-spike.md`, prototype in `spikes/dbg-01/`) · **Depends on:** E-01 (runtime runs, helper), C-14 (toolchain) · **Crates:** spike under `spikes/` plus ADRs · **Budgets:** proposes `debug.*` budgets (break-to-UI latency, step latency, overhead with no breakpoints)

**Scope:** research, prototype and measure, then decide in ADRs:
- **`erl_debugger` directly** from our own helper. Check:
  - how stable the API is across OTP 28/29;
  - whether Elixir can emit `beam_debug_info` (via `@compile`, `ERL_COMPILER_OPTIONS` or the Mix compiler), and what it costs in compile time and run speed;
  - mapping Elixir variables and lines (versioned variables, macros, pipelines, `with`/`case` clauses);
  - the effect of `+D` on the VM and the JIT.
- **Reusing `edb`** (Apache-2.0) as a library or engine, and whether it still needs a modified OTP.
- **`:int`** as a fallback for older OTP, and `IEx.break!` for function-entry breaks.
- **Protocol:** DAP or our own framed channel (ADR A-11a), judged by performance and features.

**Acceptance:**
- **Prototype:** on the Phoenix fixture, a line breakpoint in a controller action, hit from a real request, shows the stack and Elixir-named variables. Step over and continue work. The rest of the app keeps serving requests while that process is paused.
- **Measurements:** the overhead of `+D` and `beam_debug_info` against a normal build, and break-to-UI latency.
- **Decisions:** the engine choice, and a refined ticket list for the epic.

**Done (2026-12-19).**
- **Prototype** (`spikes/dbg-01/`): an Erlang agent on `erl_debugger` and a client in a separate OS process.
  - On the `phoenix` fixture, a breakpoint in `ProductController.index`, hit by a real request, stops only that process.
  - The client sees the stack and Elixir-named variables (`conn`, `_params`, `products`).
  - Step into, out and over work, and continue returns 200.
  - 20 concurrent requests are served while the process is paused.
  - A breakpoint inside a one-line capture stops the catalog `Agent`. Its blocked callers and queued `$gen_call`s are listed, and unrelated requests keep working.
- **Measurements** (OTP 29.2):
  - Hit to client: p50 0.20–0.23 ms, p95 ≤ 0.39 ms. Step over: p50 0.85–0.93 ms.
  - `+D` alone costs nothing measurable.
  - `beam_debug_info` costs 0–27% in the module that has it, and 5× in tight loops with `beam_debug_stack`.
  - Modules are therefore instrumented on demand: 5.8 ms median to arm a breakpoint in a project module.
- **Findings:**
  - Elixir's `@compile :beam_debug_info` yields no breakable lines unless a parse transform forces the full compile route.
  - OTP 28.5 aborts loading some debug-compiled Elixir modules under `+D`, so the debugger needs OTP 29+.
  - `edb` 1.0 runs on stock OTP but is all-stop (2–29 ms to suspend and resume every process per stop) and has no Elixir mapping, so it is a reference only.
- **Decisions:** ADRs 0490–0495. Exact budget TOML is in ADR 0494, for the lead.

### DBG-02 — Debug agent core: on-demand instrumentation, line breakpoints, stops, Elixir variables
**Status:** done on Linux, macOS and Windows runs pending (2026-12-19; ADRs 0520–0526, `docs/debug-protocol.md`, `docs/perf/dbg-02-agent.md`; founder steps in `docs/demo/README-macos.md` and `README-windows.md`) · **Depends on:** DBG-01, E-01, A-11a · **Crates:** `helper/` (new `iridis_dbg*` modules only; existing helper behaviour unchanged), `ide-runtime` (gated test) · **Spec:** DBG-00 · **Budgets:** `debug.instrument` (ADR 0494)

**Goal:** The spike's agent (`spikes/dbg-01/agent/iridis_dbg.erl`) made production-grade inside the helper. Breakpoints stop only the process that hits them. Only modules that hold breakpoints are recompiled, and they go back to their `.beam` when the last breakpoint is gone.

**Scope:**
- **Lifecycle (`iridis_dbg`):**
  - The registered `erl_debugger` process starts on the first DEBUG request, never at boot.
  - On detach or a lost connection it resumes every paused process, then unregisters. A process is never left paused without an IDE.
  - If the slot is taken (`already_exists`), the holder's pid is reported.
  - Gate: OTP ≥ 29 and `erl_debugger:supported()`; otherwise the capability bit is absent. No debug module calls `erl_debugger` on OTP 27/28.
  - Compiled like the rest of the helper (ADR 0106).
- **Instrumentation (`iridis_dbg_compile`, ADR 0492):**
  - Elixir modules: `sys_coverage` plus breakable fun bodies, then `v3_core` and `from_core`. Erlang-source modules: `compile:forms`.
  - Hot-load with `soft_purge` only. Old code still running → `INSTRUMENT_PENDING` with those pids, then retried. Never `code:purge`.
  - Restore from the `.beam` when the module's last breakpoint is cleared.
  - Re-instrument after the module is reloaded: on the IDE's "compiled" notice, plus a 1 s MD5 check of breakpoint modules.
- **Line tables (`iridis_dbg_table`):**
  - The exact `{F, A, Line}` → debug entry table from `get_debug_info` zipped with the disassembly, with an OTP 29 adapter.
  - Computed when the breakpoint is set (no cold first stop), with a line-only fallback marked approximate.
- **Breakpoints:**
  - Set, clear and list by module and line.
  - Resolution to the next breakable line in the same function, as verified, moved (with the line) or unverified (with the reason).
  - Process scope: a pid or a registered name.
- **Stops:**
  - Suspend, read frames bounded by `MaxTermSize`, resume reading.
  - Elixir variables for the top frame in the event: latest version, rebound count, `_`/`__` rules, `&N` in captures, `inspect` previews.
  - Other frames on request. Continue.
- **Tests:** the spike scenario as an `IRIDIS_ELIXIR_TESTS=1` gated test (driver in Erlang or Rust, no hex.pm, the `phoenix` fixture from the cache).

**Out of scope:** stepping (DBG-04), evaluation and conditions (DBG-05), the wire schema in Rust (DBG-03).

**Acceptance:**
- **The spike's scenario** (gated, OTP 29 cell, `phoenix` fixture):
  - A breakpoint at `ProductController.index` line 7, hit by a real HTTP request, stops that request's process.
  - Its frames and variables (`conn`, `_params`, then `products` at line 9) are exactly as listed in the test.
  - 20 concurrent unrelated requests return 200 while it is paused.
  - Continue returns the paused request with 200.
- **One-line funs:** a breakpoint on `Shop.Catalog` line 33, scoped to the catalog Agent, stops in `-get_product!/1-fun-0-` in the Agent's process, while the request process passes the same line unpaused.
- **Detach:** detach with two paused processes resumes both, and the node keeps serving. A second debugger registering gets the holder pid.
- **Restore:** clearing the last breakpoint restores the disk module (MD5 equal). A process held in old code yields `INSTRUMENT_PENDING`, then succeeds after it moves on, and no process is killed.
- **Old OTP:** on OTP 27/28 cells the capability is absent, and the helper's existing tests are unchanged.
- **Budget:** `debug.instrument` is measured over the fixture's project modules and meets ADR 0494.
- **Checks:** `cargo xtask helper --check` passes. The gated test passes on Linux, macOS and Windows (cross-OS).

### DBG-03 — Debug protocol and host session (`ide-debug`)
**Status:** done on Linux, macOS and Windows runs pending (2026-12-19; ADRs 0530–0536, `docs/perf/dbg-03-session.md`; `perf/hot-crates.toml` line proposed in ADR 0536) · **Depends on:** DBG-02 · **Crates:** new `ide-debug` (hot), `ide-runtime` (connection), `docs/protocol/` · **Spec:** DBG-00, G6 · **Budgets:** `debug.break`, `debug.step` (ADR 0494)

**Goal:** The IDE side of ADR 0493. Typed DEBUG requests and events over the helper's framed channel, and a session model that holds several paused processes at once. Nothing touches the UI thread.

**Scope:**
- **Protocol:**
  - `docs/protocol/` debug section: method range, capability bit, ETF schemas.
  - Events: `STOPPED`, `RESUMED`, `PROCESS_EXITED`, `BREAKPOINT_RESOLVED`, `INSTRUMENT_PENDING`.
  - Additive versioning (ADR 0104).
- **Delivery:**
  - Stop events use blocking delivery, and the writer sends queued debug events before bulk answers.
  - The trace carries `t_hit` → decoded, for `debug.break`.
- **`DebugSession` (per `RuntimeRun`):**
  - The paused-process set (non-stop).
  - A breakpoint store keyed by file and line, mapped to modules via the workspace index and the E-04 source link.
  - Re-arm on reconnect, with generation-checked handles (ADR 0062).
- **Decoding:**
  - Workers decode with bounds, and the model is swapped by pointer.
  - Fuzz the decoder against the bounds.
- **Hot crate:** propose the `perf/hot-crates.toml` line for `ide-debug`, as exact text, for the lead.

**Acceptance:**
- **Fuzzing:** malformed and oversized payloads fail cleanly.
- **Priority:** a `STOPPED` sent during a 2 MiB PROCESSES answer is decoded before the answer completes.
- **Latency:** the gated test measures `debug.break` and `debug.step` on `phoenix` within budget (host release build).
- **Reconnect:** after a helper reconnect the breakpoints are re-armed, with the same resolutions.
- **Hot-crate rules:** `ide-debug` passes `cargo xtask check-hot`.

### DBG-04 — Stepping: over, into, out, run to cursor, across processes
**Status:** done on Linux, macOS and Windows runs pending (2026-12-19; ADRs 0560–0566, `docs/perf/dbg-04-stepping.md`; `debug.step` p95 1.73 ms on phoenix) · **Depends on:** DBG-03 · **Crates:** `helper/`, `ide-debug` · **Spec:** DBG-00 · **Budgets:** `debug.step`

**Goal:** Steps that land where a JetBrains user expects, built from process-scoped temporary breakpoints plus a stack-depth check (ADR 0492), with every other process running.

**Lead note (2026-12-19):** `ide-debug`'s gated `debug_break_and_step_budgets_on_phoenix` failed once with "no redraw requested after the change" (`session_elixir.rs:450`), while a GUI build ran in parallel at load ~20. It passed 4/4 runs on its own. This ticket replaces that test's step stand-in, so fix the race too: the redraw notify vs. the change timestamp, and the poisoned-mutex follow-on panic at :407.

**Scope:**
- **Basic steps:**
  - Over, out, into and run to cursor.
  - Temporary lines are reference-counted and shared with user breakpoints.
  - Recursion is skipped by depth.
- **Exceptions:** unwinding to a caller frame (catch slots) stops at the handler's next line.
- **Step into:**
  - Instruments project code on the way. Dependencies only when opted in per package.
  - Dynamic calls are resolved from runtime values, as `edb` does (fun_info, variable targets).
- **Across processes:**
  - Into `GenServer.call` to a project GenServer: a one-shot `handle_call/3` breakpoint filtered on `From`'s pid.
  - Into funs run by `Agent` or `Task` in another process: the fun's lines scoped to that pid.
  - A "continued in process X" event.
- **Process exit:** a process that exits while stepping gives `PROCESS_EXITED`, with the reason.

**Acceptance:**
- **Line sequences:** a fixture debug module (recursion, `case`/`with`/`cond`, comprehension, `try`/`rescue`, GenServer call, Agent fun) produces the expected stop sequences for over, into and out, as a table in the test.
- **Independence:** two processes step independently at the same time.
- **Budget:** `debug.step` within budget.

### DBG-05 — Variables, evaluate in frame, watches, conditional and log breakpoints
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-19; ADRs 0570–0578, `docs/perf/dbg-05-values.md`). Evaluation never runs in the paused process (reductions unchanged, checked in the gated test); per hit: false condition ~37 µs, hit count ~3.6 µs, log point ~77 µs (medians of 6 runs, load 5–21); `debug.break` p95 0.52–0.57 ms at load 7 (DBG-04: 0.53 ms). Wired into DBG-10's window: Console and Watches tabs, the breakpoint editor's fields, option gutter marks · **Depends on:** DBG-03 · **Crates:** `helper/`, `ide-debug`, `ide-runtime` (`TermView`), `ide-ui` · **Spec:** DBG-00, G9, G12 · **Budgets:** `debug.break` must not regress

**Goal:** Variables read as Elixir, values open lazily, and expressions evaluate against a paused frame without touching the paused process.

**Scope:**
- **Names:**
  - Rebinding history.
  - Macro-hygiene marking from the `elixir_v1` chunk's AST context ("from macro …").
  - Generated frames labelled with their macro call site.
- **Values:**
  - Lazy, through `peek_stack_frame_slot/4` and the E-03 `TermView` paths and pages.
  - Masking (ADRs 0294, 0103).
  - Structs, maps and keyword lists rendered as Elixir.
- **Evaluate in frame:**
  - An Elixir expression with the frame's binding, in a separate short-lived process with a timeout. Never in the paused process.
  - Results go to a `TermView`.
- **Watches:** re-evaluated on each stop.
- **Breakpoint kinds:**
  - Conditional (an Elixir boolean evaluated by the agent with the binding).
  - Hit count.
  - Log points (`#{}` template, no pause).
  - Condition errors are shown at the breakpoint, never swallowed.
- **Trust:** evaluation, conditions and log points run only in trusted folders (G9).

**Acceptance:**
- **Names and values:** a fixture variables module (rebinding, pipelines, `with`/`case`/`cond`, comprehensions, macro variables) shows names and values exactly as tabled in the test.
- **Evaluation:** `Map.keys(conn.params)` evaluates in the controller frame, and the paused process's reductions do not change.
- **Masking:** masked fields stay masked.
- **Costs:** the cost per hit of a false condition and of a log point is measured and reported.

### DBG-06 — Elixir line fidelity: one-line funs, pipeline stages, clauses, generated code
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-23; ADRs 0870–0881). A line pass (`iridis_dbg_lines`) on the debug copy's forms: each pipeline stage bound to a temporary and shown with its value (`|>N` vars, inline `→ value`, Variables rows), breakable `case`/`cond`/`if`/`with` clause heads and `else` branches, literal one-line bodies, comprehension filters and bodies, and macro-generated lines marked `generated` with the calling macro. Phoenix fixture suite passes with all 28 project modules instrumented, no new warnings; `debug.instrument` paired median p95 +0.2 ms (50.5 ms) · **Depends on:** DBG-02 · **Crates:** `helper/`, `ide-debug`, `ide-ui` · **Spec:** DBG-00 · **Budgets:** `debug.instrument` holds

**Goal:** Every Elixir construct a user would put a breakpoint on is breakable. Stepping through a pipeline shows each stage's value.

**Scope:**
- **Breakable bodies:** one-line `fn` and capture bodies (done in the spike).
- **Pipelines:**
  - Each stage is breakable, with its input and output values.
  - Choose and record the transform: either rewrite the debug copy's Erlang forms to bind each stage to a temporary, or rewrite at Elixir AST level as `IEx.Pry` does and compile through `:elixir_erl`.
- **Clauses:** `case`/`with`/`cond`/`if` clause heads and `else` branches, comprehension filters and bodies.
- **Generated code:** macro-generated lines mapped to the call site, with a `generated` flag.
- **Semantics preserved:** evaluation order kept, no new warnings.

**Acceptance:**
- **Semantics:** the `phoenix` fixture's test suite passes with every project module instrumented.
- **Pipelines:** stepping through a 4-stage pipeline in the variables module shows 4 stage values.
- **Snapshot:** the breakable-line table of the variables module matches a snapshot.
- **Budget:** `debug.instrument` within budget.

### DBG-07 — BEAM-only: mailboxes, waiting callers, scoped breakpoints, raise and crash, call history
**Status:** done on Linux, awaiting the lead's review and the founder's macOS and Windows check (2026-12-19; ADRs 0600–0609). Callers listed with their time left (exact arrival), mailbox with the queued call, message-scoped breakpoints on DBG-05's options, a controller raise pausing at the raise line with its variables, crash events with reason, stack and history, a user `:dbg` alongside unaffected; history overhead +3.9 to +9.1 µs per call at p50 (load 3–25), budgets proposed in ADR 0609. Wired into the Debug view (Mailbox, Callers, History tabs, Break on Raise, notices, Stop In) · **Depends on:** DBG-04 · **Crates:** `helper/`, `ide-debug`, `ide-ui` · **Spec:** DBG-00, G6 · **Budgets:** none new; overheads measured

**Goal:** The debugger features only the BEAM can offer, on top of non-stop pausing.

**Scope:**
- **Mailbox of a paused process:**
  - `$gen_call`/`$gen_cast`/system messages decoded with their senders, bounded and lazy.
  - Links and monitors shown.
- **Callers about to time out:**
  - Processes in `gen:do_call` monitoring the paused pid, with the time since the pause against the 5 s default.
  - Optionally, pause the callers too.
- **Scoped breakpoints:**
  - By pid, by registered name, or "this GenServer handling this message" (pid + a condition on the message argument).
- **Break on raise:**
  - In instrumented modules, `raise`/`throw`/`exit`/`:erlang.error` calls pass through a hook with a permanent breakpoint, so the process pauses at the raise site with its variables.
  - Uninstrumented project modules give a notification through an OTP 27+ trace session (`exception_from`).
- **Break on crash:**
  - A non-normal exit of a project process gives a notification with the reason, the stack and the recent calls. A crashed process cannot be paused.
- **Bounded call history:**
  - Trace sessions, isolated from the user's own `:dbg`.
  - Calls and returns in project modules, for the selected pids, in a ring of 1,000 events: "what happened before this breakpoint".

**Acceptance:**
- **Callers:** with a fixture GenServer paused, a caller from another request is listed with its elapsed time before the 5 s timeout, and the mailbox lists the queued call.
- **Raise:** a raise in a controller pauses at the raise line with its variables.
- **Crash:** a crashing GenServer produces a crash event with the reason and its history.
- **Coexistence:** a user `:dbg` session running alongside still sees its own events.
- **Overhead:** the overhead of history recording is measured.

### DBG-08 — Debug one test
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-19; ADRs 0610–0613; README "Debug one test" steps). Test modules are captured by a compiler tracer (`on_module`), not the parse transform; breakpoints wait by name (methods 0x0340–0x0342) and the formatter's `init` holds the run until they are armed; `--trace` turns timeouts off; start to first stop p50 ~0.5–0.6 s on phoenix · **Depends on:** DBG-04, D-02 (runner), D-01 (formatter) · **Crates:** `ide-exunit`, `ide-debug`, `helper/` · **Spec:** DBG-00, W2 · **Budgets:** none new

**Goal:** "Debug" next to every test in the gutter and the test tree. It stops in the test and in the code it calls.

**Scope:**
- **The run:** `mix test path:line` with `+D` and the agent.
- **Test modules:** they exist only in memory, compiled from `.exs`. They get breakable lines through the `ERL_COMPILER_OPTIONS` + identity parse transform route (ADR 0490).
  - Elixir has deprecated Erlang parse transforms in `@compile`. If that route goes away, capture each test module's bytecode with an Elixir compiler tracer (`:on_module`) and instrument from it.
  - Record the choice in an ADR.
- **Breakpoints before the first test:** the IDE's ExUnit formatter installs pending breakpoints in its `init`, before the first test runs.
- **Timeouts:** ExUnit timeouts are off while debugging.
- **Results:** they still reach the test tree. Cancel resumes and stops cleanly.

**Acceptance:**
- **Stops:** for one debugged test, a breakpoint in the controller test body and one in the controller both stop.
- **Results:** the result appears in the tree.
- **Cancel:** cancelling while paused ends the run with no VM left behind.

### DBG-09 — Debug the running app: warm VM and Phoenix without a restart
**Status:** done on Linux, awaiting the founder's macOS and Windows check (2026-12-23; ADRs 0910–0920; README "Debug the running app (DBG-09)" steps). Run and Run in IEx start with `+D` on OTP 29 (setting `debug.enable_on_launch`); Debug attaches to the running app with no restart; in-VM recompiles re-instrument synchronously through a compiler tracer, so the reload request itself stops; `debug.idle_overhead` 0.94–1.02 x-floor (loaded host) · **Depends on:** DBG-03, C-08, C-10 · **Crates:** `ide-runtime`, `ide-mix`, `ide-debug` · **Spec:** DBG-00, T5 · **Budgets:** `debug.idle_overhead`

**Goal:** Every VM the IDE starts is debuggable at once. No "restart in debug mode".

**Scope:**
- **Launch flags:** IDE-started VMs (run configurations, warm VM, Phoenix server, IEx) get `+D` on OTP ≥ 29 by default, with the setting `debug.enable_on_launch` (default on).
- **Attach:** "Debug" on a running app attaches with no restart.
- **Without `+D`:** a VM started without it offers "Restart with debugging".
- **Code reload:** after the Phoenix code reloader or C-10's recompile, modules with breakpoints are re-instrumented.

**Acceptance:**
- **Stops:** start the `phoenix` fixture from the IDE, set a breakpoint, and a `curl` stops.
- **Reload:** edit the controller and reload it by a request; the breakpoint is still armed at its resolved line.
- **Budget:** `debug.idle_overhead` within budget.

### DBG-10 — Debugger UI
**Status:** done on Linux, macOS and Windows checks pending (2026-12-19; ADRs 0550–0558, `docs/perf/dbg-10-ui.md`; frame timeline 0 late frames under a 200-stop storm; `debug.break_shown` p95 68.7 ms and `debug.step_shown` p95 95.4 ms proposed for perf-e2e; DBG-05/07 parts greyed until their engines land) · **Depends on:** DBG-03 (works on recorded events first), U-01 (tokens) · **Crates:** `ide-ui` · **Spec:** DBG-00, UX-01–UX-03 · **Budgets:** `debug.break`, `debug.step` (perf-e2e); `edit.input` must not regress

**Goal:** A debugger UI at IntelliJ and Xcode polish, built for non-stop.

**Scope:**
- **Gutter breakpoints:**
  - Set and toggle.
  - A conditional, log and hit-count editor.
  - States: verified, moved, unverified (with the reason).
- **DEBUG view:**
  - Paused processes: a non-stop list labelled by registered name or initial call, with the reason.
  - Call stack: project frames emphasised, dependency and OTP frames collapsed, generated frames labelled.
  - Variables: a lazy tree in Elixir syntax, with rebinding history.
  - Watches and an evaluate console.
  - Mailbox and callers tabs.
- **In the editor:** inline values at line ends.
- **Steps:** a step toolbar and keys, with IntelliJ and VS Code keymaps.
- **Events:** notifications for raises and crashes, and the call history.
- **Performance and trust:**
  - Every helper call on a worker; models swapped by pointer.
  - A perf-e2e driver (`IRIDIS_PERF_DEBUG`) for `debug.break` and `debug.step` (exact `perf/e2e.toml` text for the lead).
  - Untrusted folders run nothing.

**Acceptance:**
- **Polish:** the founder judges it polished.
- **UI thread:** it never waits on the VM (frame timeline).
- **Budgets:** perf-e2e measures `debug.break` and `debug.step` within budget, and `edit.input` is unchanged.

### DBG-11 — Attach to remote and distributed nodes
**Status:** ready · **Depends on:** DBG-03, E-05 · **Crates:** `ide-runtime`, `helper/` · **Spec:** DBG-00, RT-04, §8.8.4 · **Budgets:** none new

**Goal:** Debug any node in the E-05 node list that runs with `+D` on OTP 29+.

**Scope:**
- **Loading the agent:** the debug modules are loaded on the node over distribution (`code:load_binary`) and register there.
- **Events:** they travel through that node's helper (E-05 attach), or are proxied by the local helper.
- **Rules:** cookie and trust rules follow E-05. A node without `+D` or with OTP < 29 is explained.
- **Calls to another node:** a call into another node's process is shown as "continues on node X".

**Acceptance:**
- **Stops:** on `fixtures/distributed`, a breakpoint on the second node stops and is shown with the node's name.
- **Detach:** detach resumes the paused processes on both nodes.
- **No `+D`:** a node without `+D` shows the reason.

### DBG-12 — `:int` fallback for OTP 27/28
**Status:** later (ADR 0491) · **Depends on:** DBG-03 · **Crates:** `helper/`

**Goal:** Interpreted-module debugging behind the same DEBUG protocol, clearly labelled slow. Only if users on OTP 27/28 need it before the toolchain window leaves them.

### U-01 — Visual design pass: a polished native feel
**Status:** done on Linux, awaiting the founder's macOS judgement (2026-12-18; ADRs 0450–0455, `docs/design/README.md`, `docs/perf/u-01-design.md`) · **Depends on:** B-07 (themes, fonts; do them together) · **Crates:** `ide-ui` · **Spec:** C0, UX-01–UX-03 · **Budgets:** `launch.cold`, `ttw.s1`, `edit.input` must not regress

**Why (founder, after the first macOS run):** "The UI could use some work (it's a bit utilitarian and Linux looking rather than something more polished like IntelliJ or Xcode). The Elixir install worked and felt snappy but could use UI updates." Speed and behaviour were judged good: "snappy, fast, and seems to be doing what I'd expect."

**Goal:** Iridis looks and feels like a polished native IDE on macOS and Windows, comparable to the IntelliJ New UI or Xcode, without giving up any speed.

**Scope:**
- Research what makes IntelliJ's New UI, Xcode and Nova feel polished, and record the findings in an ADR. The areas are spacing scale, typography, icon set, density, colour, borders and dividers, and selection, hover and focus states.
- Per-OS conventions:
  - macOS: SF Pro and SF Mono, a unified title bar and toolbar with traffic-light spacing, sidebar material if GPUI allows, and native-feeling scroll bars.
  - Windows: Segoe UI Variable and Cascadia, and Mica if available.
  - Linux: keep its look.
- Design tokens shared by every view (spacing, radii, type scale, colour roles) and a real icon set under a permissive licence (Codicons, Lucide or similar), with the licence recorded.
- Light and dark themes via B-07, with the WCAG AA contrast check.
- Then restyle every surface:
  - the title bar and toolbar;
  - the navigator sidebar (Files, Applications, CHANGES, PACKAGES, Tests, Runtime);
  - editor tabs, the gutter, the status bar and bottom panels;
  - the palette and quick open, dialogs and banners;
  - the toolchain doctor and install flow (named by the founder);
  - the package view: the founder did not see Add Dependency, which appears only after Preview Change, below the diff. Primary actions must be visible without scrolling, for example in a sticky footer. Apply the same rule to every view with a confirm step (fetch panel, toolchain install, search and replace);
  - the test tree, runtime view, Hex views and the fetch panel.
- Before and after screenshots of every surface on macOS (from the founder) and Linux.

**Acceptance:**
- The founder judges it polished on macOS.
- Every surface uses the tokens (no ad hoc colours or sizes; a lint or test checks this).
- Contrast passes on both themes.
- No regression in `launch.cold`, `ttw.s1` or `edit.input` (interleaved, both renderers).
- Binary size growth reported.

### Q-01 — Tests that fail under machine load
**Status:** done (2026-12-18; see below) · **Depends on:** — · **Crates:** `ide-git` (tests), any other found · **Spec:** — · **Budgets:** none

**Why:** `ide-git`'s `tests/no_writes.rs` (`git_status_itself_writes_the_index_and_the_snapshot_sees_it`, `nothing_ide_git_does_writes`) failed in a full workspace run at load average ~23 on 2026-12-18 and passed alone and in 5 repeat runs. Both build a "racy" repository whose state depends on how close in time files and the index are written. The P-05 lane saw an `ide-git` `stat_cache` failure the same way. Agents share this machine, so load is normal here.

**Goal:** tests set up timestamp-sensitive state explicitly (set mtimes; don't rely on sleeps) and pass at any load.

**Acceptance:** the two tests and `stat_cache` pass 50 times in a row while `cargo test --workspace` runs alongside; a grep of the workspace tests for timing-based setups (`sleep` before asserting on file state) is reviewed and fixed where it matters.

**Done (2026-12-18).** Cause: git and gix compare index timestamps in whole seconds (no nanosecond option set), and both tests' "racy" repositories depended on every file and index write landing in one clock second. Under load a second boundary fell between them (one failure showed the index written 2.6 ms into a new second): the rewritten files' stat data then matched the index, so `git status` did not rewrite it and ide-git hashed nothing. The `stat_cache` tests failed the same way ("racily clean files are hashed once"). Now every timestamp the outcome depends on is set explicitly (`set_mtime`, `repo_with_mtime`, `secs_ago` in `crates/ide-git/tests/common`), in whole seconds 10–1,000 s apart; the 1.1 s and 20 ms sleeps are gone, and a mutation (no pass timestamp) still fails both `stat_cache` tests. Result, alongside a looping `cargo test --workspace --exclude ide-ui`: the new tests passed 50 runs in a row at load 8–15, then three parallel loops of 50 at load 16–23 (0 failures in 200); the old tests, built from main and run in the same rounds, failed 0 of 50 and 3 of 150. The grep found one more: `ide-doc` `saves_refuse_to_overwrite_external_changes` slept 20 ms and accepted either outcome; it now sets the mtime and asserts `Touched`. The other sleeps are reviewed and kept: `ide-fs` `warm_open` waits out a directory's 2 s racy window, which only a real wait can do because directory ctimes cannot be set, and it holds at any load; the rest wait for processes or watchers to settle and do not assert on file timestamps. Found on the way, not a load problem: `ide-proc` `pty_interrupt_ends_sleep` and `pty_echo_resize_and_interrupt` fail whenever the test process inherits an ignored SIGINT (any `cmd &` from a non-interactive shell): PTY children keep the ignored disposition, so Ctrl+C in a PTY does nothing. Handed to C-06 (reset signal dispositions in the child).

### Q-02 — The untrusted-folder test counts other tests' processes
**Status:** open (2026-12-26) · **Depends on:** — · **Crates:** `ide-ui` (tests) · **Spec:** §11.2 (G9) · **Budgets:** none

**Why:** `g9::opening_an_untrusted_folder_spawns_nothing` failed once in four full ide-ui runs on batch AN's branch (2026-12-25) with "new descendant processes", and passed in the other three, 10 of 10 alone, and on main and the merged tree. AN did not touch ide-ui. The test's second proof lists every descendant of the test process before and after it opens the folder, and fails on any new one. It holds `g9::PROCESS_TABLE` so that tests that spawn don't run beside it, but its module comment says the only other spawning test is `git_ui`'s, and that is no longer true: `system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck` (added 2026-12-24, 251719d) starts a copy of the test binary and waits up to 10 s for it, without the lock. When the two overlap, that child is a new descendant. This is the likely cause, not yet shown; nothing in the failure output named the process.

**Goal:** the process-table proof sees only what opening the folder started, whatever other tests run at the same time, and keeps catching a real spawn.

**Approach (pick in an ADR):**
1. Run the check in a child process of its own: the test re-executes the test binary for itself alone (as the `system_end` test does), and the child's descendants are only its own. This holds for spawning tests added later.
2. Or take `PROCESS_TABLE` in every test that spawns, and add a guard so a new one can't forget. This is cheaper, but needs a list of spawning tests that someone has to keep up to date.

**Acceptance:**
- A failure prints each new process's pid, parent and command line, so the next failure names its cause.
- The test passes 50 full `cargo test -p ide-ui` runs in a row with the `system_end` test included, while the workspace tests run alongside.
- A mutation that spawns a process (a `Command::new("true")` during the open) still fails it.
- The module comment lists the crate's spawning tests correctly, or no longer needs to.

---

## 8. Spec 0.5 edits (applied after A-14)

| Spec section | Edit |
|---|---|
| §0, §1.1 | Record T1–T9 and the frontend decision from A-06. |
| §2.3, §8.1, §8.2, §8.5 | If GPUI: replace Tauri/Svelte/CodeMirror with GPUI + gpui-component; drop the document-delta protocol, UI↔host contract generation and Lezer; HexDocs open in the system browser. If Tauri: unchanged apart from binary IPC for bulk data. |
| §4 ED-02, ED-03 | Highlighting via tree-sitter in Rust (if GPUI). |
| §4 ST-01 | Cold index implementation per A-10/A-10b. |
| §4 MX-05 | Add Expert priority control while user jobs run (T5). |
| §5 | Move stale-test-on-save into alpha if T6 is confirmed (new P0 TE-05). |
| §8.4 | Add opt-in warm-on-open (C-08). |
| §9.1 | Replace the budget table with a pointer to `perf/budgets.toml`; add TTW and S2F as headline metrics; add comparator rule (T4). |
| §8.7 | Formatter loaded via `ERL_AFLAGS` plus a boot hook, not `ELIXIR_ERL_OPTIONS -pa`, which Mix's code-path pruning defeats (ADR 0092); payload encoding is ETF (ADR 0090). |
| §8.8.1 | Runtime helper loaded via `ERL_AFLAGS` with modules preloaded at boot (same reason as §8.7, ADR 0105); payload ETF (ADRs 0090, 0101). |
| §10.1 | Replace the ticket table with a pointer to this document. |
| §12 | Add risks: GPUI pre-1.0 churn and upstream priorities (if chosen); comparator drift; AI-authored code copyright uncertainty. |
| §13.1 D2 | Record the licensing direction once decided (open source timing, license family). |

---

## 9. Founder decisions needed

None blocks A-01, A-02, A-03, A-07, A-10 or A-11a.

1. **Comparators (T4):** VS Code + Expert, Zed + Expert, IntelliJ IDEA + its Elixir plugin. Add or remove any?
2. **Reference machines:** the Linux development machine is the Linux reference and hosts the merge-gate runner. Record the hardware of all three machines in `perf/machines.md`, and say whether the macOS or Windows machine could later run as an always-on runner (that would move their reference runs from weekly to nightly).
3. **Cold launch target:** is ≤ 500 ms to an interactive window (native) a hard target, or a goal to be set from A-04's measured floor?
4. **Stale tests on save (T6):** promote into the alpha?
5. **Frontend (A-06):** after the spikes.
6. **Licensing direction (§2, F-02):** permissive open source, copyleft, or source-available; and when the repository becomes public. The guardrails keep all options open until then.
7. **Contributor policy:** CLA or DCO, decided before the first outside contribution.

---

## 10. Order of work

```text
A-01 ─┬─ A-02 ─┬─ A-03 ─┬─ A-04 ──(fail?)── A-05 ─┐
      │        │        │                         ├─ A-06 ─┐
      │        │        └─ A-10 ─(>5× floor?)─ A-10b       │
      │        └────────── A-13 (after A-04 shell)         │
      ├─ A-07 ─┬─ A-08 ─┬─ A-09                            ├─ A-14 ─→ B ─→ C ─→ C2 ─→ D ─→ E ─→ F
      │        │        ├─ A-11 (needs A-11a)              │
      │        │        └─ A-12 (needs A-11a)              │
      └─ A-11a ┘                                           ┘
```

Core-crate work in B-01, B-03, B-04 and B-05 may start after A-10 without waiting for A-14. UI work waits for A-14.
