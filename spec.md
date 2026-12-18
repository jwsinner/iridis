# Iridis — Elixir IDE — Product & Alpha Specification

**Revision:** 0.4 · 17 December 2026  
**Status:** Working specification. Frontend stack and seven alpha product decisions (D1–D7) confirmed by the founder; engineering decisions recorded in §13.2 with their validation tickets; three items awaiting founder confirmation in §13.3. Not a record of implemented features.  
**Working name:** Iridis (not final branding)  
**Audience:** Founder, implementers (human and coding agents), design partners, early alpha testers  
**Pacing:** Personal project worked on as time allows. This spec defines order and exit criteria, not dates.  
**Decision authority:** the lead agent (Claude) makes engineering and product decisions without waiting for the founder, under the rule in §13.0. Wherever this spec says "founder decision" or "founder confirmation", read it as a decision the lead agent makes and documents, which the founder can overrule.  
**Tickets:** `tickets.md` is the authoritative ticket list. It renumbers the tickets, so the ticket IDs cited in this revision (§2.4, §4, §7 W12, §8.2–§8.7, §10.1, §12, §13) follow the superseded 0.4 numbering, and the same ID can name a different ticket there (0.4's A-04 toolchain doctor is A-08 in `tickets.md`, whose A-04 is the GPUI spike). Spec 0.5 updates these references.

---

## 0. Changes in revision 0.4

- **Requirement conventions (§1.3).** Each requirement is stated once under its ID; defined terms; no open-ended hedges in P0. Provider-dependent behavior is marked † and governed by a capability matrix (§4.1).
- **Structural index (ST-01).** tree-sitter-elixir and tree-sitter-heex in the Rust host; lezer-elixir in CodeMirror for highlighting. Closes the Application browser, clause context and pre-execution test discovery gaps. New P0 rows ST-01 and NV-01.
- **Architecture seams resolved:** host-canonical document store (§8.2); no long-lived Brain in alpha, replaced by trust-gated Mix probes (§8.1); runtime helper transport and injection (§8.8); Expert provisioning (§8.3); contract source of truth (§8.5); Gate A failure handling (§8.2).
- **Corrected requirements:** seed rerun semantics (TE-04), owned-process definition (§1.3), Hex default requirement and rollback (W12), node viewer as a list (RT-04, §8.8.4), HEEx scope (ED-03), single Problems source (LS-03), build coordination (MX-05), trust model as an explicit table (§9.2).
- **Less built up front:** alpha persistence is plain files; SQLite, a graph library and a long-lived Brain are deferred until a feature needs them.
- **Time estimates removed.** §10 is sequencing with dogfood checkpoints.
- **Toolchain window** given a concrete rule (§2.4), pending founder confirmation (§13.3).
- Node-viewer constraints, previously restated in eight places, now live only in §8.8.4.

---

## 1. The product thesis

Build the development environment an Elixir developer would choose if their entire toolchain were designed around Elixir from day one.

Most general-purpose editors center on files, languages, and extensions. This product centers on **the Elixir application, its code, its build, its tests, and its living BEAM runtime**. The editor is necessary, but it is not the entire product.

The goal is not to have the most editor features. It is to reduce the distance between an Elixir developer's question and a trustworthy answer:

- What implementation is this calling?
- Which clause of this function matched?
- Which tests exercise this behavior?
- Why did changing this module recompile half of my application?
- What processes are alive, why are they linked, and who supervises them?
- Why is this GenServer's mailbox growing?
- Which LiveView event updated these assigns?
- What actually happened when this process crashed and its supervisor restarted it?

Today, answers often require switching between the editor, terminal, IEx, Observer, browser, documentation, and application logs. The IDE should bring those things together while preserving the familiarity and power of those underlying tools.

**Positioning:** Elixir-first development workspace, not a universal editor with an Elixir extension.

**Product promise:** *Navigate the source. Understand the system. Observe it running.*

### 1.1 Provenance and assumptions

Recovered from the January 2026 discussions:

- The desired product is a native cross-platform GUI for Linux, Windows, and macOS.
- C was an explicit interest as an editor-core learning project, with willingness at the time to take a long-term approach.
- Earlier design suggestions included C + SDL3, FreeType, HarfBuzz and CMake; an independent Elixir "Brain" communicating via stdio NDJSON; Mix-aware project management; semantic navigation; Phoenix/HEEx; Dialyzer; OTP introspection.

Revision 0.2: Svelte + CodeMirror 6 + Tauri confirmed for the alpha (the founder has used this combination for a Git-diff/function-flow graph viewer); a distributed node viewer and an IDE-integrated Hex workflow requested.

Revision 0.3: founder approval of D1–D7 (§13.1): simultaneous macOS/Linux/Windows development, private alpha with licensing deferred, breakpoint debugging post-alpha, existing-node connection observations only, public Hex search/docs/add, 5–10 private testers, current stable plus compatible previous Elixir/OTP toolchains.

Revision 0.4: review-driven clarifications listed in §0. CodeMirror was chosen for speed of prototyping; revision 0.4 keeps it for editing and highlighting and moves structural parsing into the Rust host.

### 1.2 Design laws

1. **Elixir is not a plugin.** Mix applications, umbrellas, modules, functions/arity, clauses, tests, protocols, behaviours, and processes are domain entities.
2. **Useful from the first open.** Inspect a project without installing an extension pack or manually assembling common run/test tasks.
3. **The project is authoritative.** Respect its Elixir/OTP versions, tool manager, formatter, environment, compiler, dependency lockfile, configuration and existing commands.
4. **Static and runtime facts are different.** A possible call target, a compiled dependency, and an observed message are not interchangeable. Show evidence and confidence.
5. **Never make the editor hostage to a project.** Failed builds, crashed language servers, hung IEx sessions, large mailboxes, and malformed source must not freeze editing or lose changes.
6. **Local and private by default.** No account, cloud upload, required telemetry, or AI service to edit and run a project.
7. **Progressive disclosure.** Common tasks are obvious; sophisticated diagnostics are available but do not clutter the editing surface.
8. **Use the ecosystem.** Build on the language server, Mix, compiler APIs, ExUnit, OTP, Phoenix and existing debuggers rather than recreating them until a demonstrated need exists.
9. **Fast is a feature.** Keypresses, switching tabs, searching symbols and running tests must feel immediate even during indexing and compilation.
10. **Honest automation.** Never present inferred types, dynamic dispatch, macro effects, dependency impact or distributed traces as complete facts when the evidence is partial.

### 1.3 Requirement conventions and defined terms

**One statement per requirement.** Each requirement is stated once, under its ID or in the section its ID references. Other sections refer to the ID instead of restating it. If text elsewhere conflicts with the ID, the ID wins and the conflict is a spec bug.

**No open-ended hedges in P0.** "Where supported", "if available", "when known" and similar phrases are not acceptance criteria. Behavior that depends on an upstream provider or version is marked **†** and governed by the capability matrix (§4.1): it passes if it works in every cell the matrix marks `supported`, and elsewhere it is shown as unavailable with a user-facing reason. It is never approximated (for example, an unsupported rename is never replaced by text substitution).

**Defined terms:**

- **Owned process:** a process the IDE started, plus all its descendants, tracked by process group/session (macOS, Linux) or Job Object (Windows). Port programs started by an owned VM (Phoenix esbuild/tailwind watchers, for example) are owned. Processes that detach by design and are shared across sessions, specifically `epmd`, are **not** owned: the IDE never terminates them and leak checks exclude them.
- **Trusted project:** a canonical project root the user has explicitly trusted (§9.2).
- **Supported cell:** one (OS, architecture, Elixir minor, OTP major) combination in the tested matrix (§2.4).
- **Fact origin:** *syntactic* (structural index, ST-01), *semantic* (Expert or compiler), *observed* (a running VM). The UI labels a fact's origin wherever the distinction affects what a user should trust (Law 4).
- **Bounded:** subject to the explicit size, count and time limits stated for that operation; exceeding a limit produces a visible truncated/omitted/timeout state, never silent partial results.

---

## 2. Target users, scope and priorities

### 2.1 Initial audience

Daily Elixir practitioners working on Phoenix/LiveView applications, OTP-centric services, libraries, or Mix umbrella projects. The first testers should already use Mix, Git and IEx; they do not need to be taught programming by the product.

| Persona/job | Primary workflow |
|---|---|
| Phoenix developer | Navigate route → LiveView/controller → context → schema → test |
| OTP developer | Inspect supervision, process state, mailbox pressure, logs and failure/recovery |
| Library maintainer | Traverse behaviours/protocols, docs, callers, compiler dependencies and compatibility tests |
| Developer entering an unfamiliar codebase | Understand application boundaries, locate symbols, run tests, explore the live system |

### 2.2 Priority definitions

- **P0 — Necessary / alpha gate:** without this, the IDE is not a credible daily-use alpha.
- **P1 — Nice-to-have:** useful after the P0 slice works; never blocks alpha.
- **C0 — Creature comfort, alpha gate:** every C0 item in §6 ships in alpha.
- **C1 — Creature comfort, later:** evolves with user feedback.
- **W — "Oh shit, it does THAT?":** differentiated capability. Alpha includes bounded W1, W2 and basic W12 as defined by their P0 rows; all other W features are later.

### 2.3 Alpha boundaries

**In:** local desktop application; trusted local projects; Mix single applications and common umbrella layouts; Elixir and HEEx editing; structural index and application browser; run/test/format/compile/IEx; language intelligence via Expert; integrated ExUnit explorer; a read-only local supervision inspector; basic Git visibility; local source/documentation; public Hex search, version-matched docs and previewed addition of ordinary dependencies; a read-only list of nodes connected to the owned development VM (RT-04).

**Out:** universal extension marketplace, multi-language IDE parity, cloud accounts, multiplayer editing, full database client, deployment platform, arbitrary remote/production attach, distributed tracing, conventional breakpoint debugging/DAP integration, custom graphical debugger, custom compiler, custom language server, custom terminal emulator, complete Phoenix browser devtools, AI agent framework, graph visualizations (alpha uses lists and trees), long-lived Elixir analysis service ("Brain", see §8.1).

Ancillary JSON, YAML, TOML, Markdown, JS/TS, CSS, SQL, Erlang and shell files get normal editing, syntax highlighting where CodeMirror has a language package, and search. Their language intelligence is not an alpha commitment.

### 2.4 Platform and toolchain policy

**Confirmed (D1): macOS, Linux, and Windows are equal alpha targets from day one.** One shared Svelte/CodeMirror UI and Rust host, with OS-specific filesystem, process, PTY, toolchain discovery, permissions and packaging isolated behind adapters.

- Build, automated test and packaging CI for all three operating systems from the first commit (A-01). A P0 vertical slice is not complete until its checks pass on all three.
- Validate install/launch, file watching and conflicts, Unicode and paths, terminal input/interrupt, owned-process cleanup, toolchains, Expert, ExUnit, Hex resolution and node observation on all three. Run scripted smoke tests on real devices or VMs where CI cannot exercise GUI behavior.
- Native Windows is in scope; WSL host/guest bridging is out.
- Native Windows Elixir users are rare, so the tester pool will likely not cover Windows well. Windows P0 validation therefore relies on CI plus scripted smoke tests on a Windows VM; recruit at least one Windows tester if possible, but do not depend on one.
- Private release notes list the tested OS/architectures, exact supported cells and known limitations. Missing P0 support on any OS blocks the private alpha.

**Toolchain window (engineering definition of D7; confirm in §13.3):**

- Elixir minors **N** (latest stable) and **N−1**.
- For each, the **two newest OTP majors** that Elixir release officially supports.
- The Hex version Mix installs for those cells.
- **One pinned Expert release** (§8.3) that supports every cell. If no single Expert release covers the window, the window shrinks to what it covers and the reduction goes to the founder as a decision; it is not shipped silently.

The matrix (concrete version numbers per cell) is fixed in A-04 and changed only by explicit decision. Projects outside the window open in **fallback mode**: editing, structural index, search, terminal and Git work; the toolchain doctor explains the mismatch; language intelligence, tests and runtime features are shown as unavailable.

---

## 3. Information architecture and interaction design

### 3.1 Main workspace

A low-chrome, keyboard-first desktop experience. Familiar editor affordances are good; the product should not copy the exact visual design of an existing proprietary IDE.

- **Left navigator:** Files, Application (NV-01), Tests (TE-01), Packages (PK-01–03), Changes (VC-01). Switchable rather than five always-visible trees.
- **Editor:** tabs, split groups, inline diagnostics, gutter run/test actions, breadcrumbs with clause context (ST-01), quick documentation.
- **Context inspector (right, collapsible).** Alpha content: documentation and specs for the symbol under the cursor (LS-02), the clauses of the enclosing function (ST-01), or the selected runtime process (RT-02/RT-03). Callers, relevant tests and related Phoenix artifacts are P1.
- **Run dock (bottom, collapsible):** Build, Tests, IEx, Logs, Terminal, Problems. Persistent separate run sessions; click an error or frame to jump to source.
- **Runtime workspace:** node list (RT-04) → running applications → supervision tree and searchable process list. Lists and trees in alpha; graph views are later and always offer a table alternative.
- **Status strip:** active application, MIX_ENV, toolchain, trust state, current run configuration, compile/index status, Git branch and position.
- **Command palette:** discoverable actions, shortcuts, recent commands, quick-open by file, module, function, test.

Primary editing remains the default surface.

### 3.2 Application browser (NV-01)

The file tree is always available; the Application view presents:

```text
my_app (umbrella)
  apps/accounts
    Modules
      Accounts
        create_user/1   (2 clauses)
      Accounts.User
    Tests
    Dependencies
  apps/my_app_web
    Modules
    Tests
  Runtime (only when an owned VM is running)
```

Apps come from MX-01; modules, functions and clauses from ST-01 over each app's source paths. Do not assume one module per file or map namespaces to paths; nested and multiple modules per file are shown as parsed. Entries are labeled *syntactic*; modules generated by macros appear only once Expert or the compiler reports them, and are labeled as such. Routes, controllers, LiveViews and components categories are P1.

### 3.3 Core navigation model

Every entity that can be named should be linkable where the IDE has evidence: module, function/arity, clause, type, spec, callback, protocol, implementation, test, schema, process, supervisor, log entry, stack frame. A navigation stack supports back/forward across source, docs and inspector views. For runtime entities, show source only if a real association exists; retain node/run identity and mark dead or stale processes.

---

## 4. Necessary capabilities (P0)

The following are alpha acceptance requirements. † marks provider-dependent behavior governed by §4.1. Implementation delegates to upstream tools where suitable.

| ID | Capability | Acceptance criterion |
|---|---|---|
| ED-01 | Reliable editor | Open UTF-8 .ex, .exs, .heex and text files; editing, selections, clipboard, undo/redo, save, tabs, split, line/column, indentation and line-ending handling work without lost edits. The host holds the canonical text (§8.2); UI and host versions never diverge silently. |
| ED-02 | Elixir syntax | lezer-elixir highlighting of modules, aliases, atoms, strings, sigils, pipes, comments, keywords, captures, guards, numbers, interpolations and heredocs; folding and indentation; stays within the §9.1 input budget on incomplete code and on the large-file fixture. |
| ED-03 | HEEx syntax | .heex files and `~H` sigils in .ex files are highlighted and indented, including partial tags and partial `{…}`/`<%= %>` expressions. The implementation (a Lezer port of tree-sitter-heex, or asynchronous host-driven highlighting from tree-sitter-heex) is chosen in A-02; either must meet the §9.1 budgets. |
| ED-04 | File workflow | Create, rename, delete (confirm), reveal, project search/replace with preview, quick-open, external change and conflict handling, `deps/`, `_build/`, `.git` excluded from ordinary search. A dirty buffer is never silently overwritten. |
| ED-05 | Formatter | Trusted projects only. Format file and opt-in format-on-save via Expert; fallback is `mix format` reading the unsaved buffer from stdin with its file path, so the correct `.formatter.exs` (subdirectories, `import_deps`, plugins) applies. On failure the buffer is unchanged and the error shown. |
| ST-01 | Structural index | Host parses workspace and dependency source with tree-sitter-elixir and tree-sitter-heex, incrementally for open buffers. Exposes: modules (nested and multiple per file), functions and macros with arity and visibility, each clause with its range, `defdelegate`, `@callback`/`@spec`/`@type` names, ExUnit `describe`/`test` blocks, `~H` regions, and the `deps` list literal in `mix.exs`. Error-tolerant; every result labeled *syntactic*; works in untrusted mode; meets the §9.1 reparse budget. |
| NV-01 | Application browser | App → module → function/arity → clause tree per §3.2; selecting an entry opens its source; macro-generated or unresolved entries labeled. |
| LS-01 | Semantic navigation | Go to definition via Expert for local, imported and aliased calls and modules, including into dependency source. Find references †. Workspace symbol search by `Module.function/arity` over ST-01, merged with Expert results when Expert is ready; each result shows its origin. |
| LS-02 | Completion and docs | Completion and hover docs/specs via Expert; signature help †; keyboard accept/dismiss works. |
| LS-03 | Diagnostics | The Problems panel shows Expert diagnostics only: clickable file/range, severity, freshness. Results older than the current document version are discarded. Warnings and errors in Mix run output are clickable in that run's pane and are not merged into Problems in alpha. |
| LS-04 | Code actions | † Quick fixes and multi-file workspace edits with preview and undo. Rename is not offered in alpha (P1). |
| MX-01 | Project discovery | Untrusted: Mix root and conventional umbrella `apps/` layout detected from files alone, labeled provisional. Trusted: the project probe (§8.4) returns apps, paths, source paths and dependency declarations; changes to `mix.exs`, `mix.lock` or config trigger a re-probe. Projects the probe cannot describe open in fallback file mode. |
| MX-02 | Toolchain | Detect the project's `elixir`, `erl` and `mix` via configured executables, inherited environment or version manager; display paths, versions and provenance; diagnose missing or out-of-window tools; never substitute another runtime silently. Untrusted projects show only statically declared versions (`.tool-versions`, `mise.toml` parsed, not executed). |
| MX-03 | Mix operations | Trusted projects only. Run compile, deps.get, test, format and user-selected tasks in the correct directory and MIX_ENV; show exact command, status, duration, exit code and output. Argument arrays, never shell strings. |
| MX-04 | Run configs | Command, Mix task, Phoenix server, IEx session and test configs with args, cwd, env and app; start/stop/restart independently. Secret values are never written into shareable config. |
| MX-05 | Build coordination | The IDE never runs two of its own jobs that write the same build root (project, MIX_ENV, build path) at once; later jobs queue visibly. Whether the supported Mix versions lock compilation themselves is determined in A-04 and recorded in §4.1; it decides whether contention with the user's own CLI runs shows as "waiting for Mix" or as a warning. Expert's separate build directory is not coordinated. |
| PK-01 | Hex discovery and docs (W12) | Search public Hex packages by name/description; show releases, description, links, license, downloads, installed status, retirement status †; open version-specific HexDocs; documentation search †. Metadata shows source and fetch time. |
| PK-02 | Add package (W12) | Select package, release, requirement, target app and scope (`only:`, `runtime: false`); preview the exact `mix.exs` insertion and the Mix command; resolve with the project's Mix; show the real `mix.lock` diff; rollback per W12 step 8. Default requirement, insertion and fallback rules per W12. Never rewrites a non-literal `deps` definition. |
| PK-03 | Installed dependencies | Direct declarations (ST-01) and locked versions (`mix.lock` parsed); transitive packages from the lock; open source, version-matched docs (offline from compiled modules via `Code.fetch_docs` when built, otherwise HexDocs online) and the original declaration. External CLI changes refresh. |
| RE-01 | IEx and terminal | Interactive `iex -S mix` with proper terminal behavior, history, ANSI, interrupt and cancellation; shell usable for Git and Mix. Selected code is evaluated only by explicit action in the selected session. |
| RE-02 | Output and logs | Separate per-run panes; stack frame links when a frame's path resolves to a workspace or dependency file, otherwise plain text; filter by severity/text; bounded buffering with visible truncation; scroll lock; copy. |
| TE-01 | Test discovery | Test tree (app/file/module/describe/test) from ST-01 before any run. ExUnit events reconcile it; tests seen only at runtime are added and labeled *runtime-discovered*; tests that cannot be mapped to a source location say so. |
| TE-02 | Run tests | Run suite, app, file, describe block or test from tree or gutter using `mix test` locations and filters, from the correct app directory in umbrellas; results stream in; failures persist until rerun; cancel is explicit and never reported as a pass. |
| TE-03 | Test failures | Assertion text, left/right values and diff when the failure carries them (otherwise the formatted failure), stack frames, captured output, duration, seed, exact rerun command, status and run identity. A canceled or blocked rerun keeps the prior failure. |
| TE-04 | Rerun workflow | Two distinct actions. **Rerun test (same seed):** reproduces the test's seeded randomness, not suite ordering. **Rerun original selection (same seed):** reproduces the original run's ordering. Both state that async and scheduling-dependent behavior can still differ. Plus: rerun all failed. |
| RT-01 | Local runtime session | Trusted projects only. Launch the app instrumented (helper, §8.8.1) or plain; show node name or "distribution disabled", OTP/Elixir versions, uptime, connection state; stop and detach leave no owned processes. If the helper fails to load, the app still runs and the UI says why. |
| RT-02 | Supervision explorer (W1) | Running applications → supervisor tree; searchable process list with registered name, PID, current function, memory, mailbox length, reductions. Manual refresh. Limits per §8.8.2; omitted counts, dead and restarted states visible. Source navigation per §8.8.3. |
| RT-03 | State inspector (W1) | Explicit request only. State snapshot for behaviours the matrix marks supported (at least `gen_server`, `gen_statem`, `supervisor`); bounded term view per §8.8.2; timeout and unavailable states. Read-only. |
| RT-04 | Node list (W1) | Read-only list of nodes connected to the owned VM, exactly as specified in §8.8.4. |
| VC-01 | Git basics | Branch, dirty files, changed-line gutter markers, diff view and status refresh; terminal remains the path for stage/commit/merge. |
| UX-01 | Discoverability | Palette and shortcuts cover run, compile, format, test, definitions, search, IEx and Runtime; no setup wizard for a healthy project (the trust prompt is not a wizard). |
| UX-02 | Recovery | Window/editor layout, tabs and recovery snapshots stored locally; crashed Expert restarts or shows actionable logs; a cancel/stop action is always discoverable. |
| UX-03 | Accessibility | Gates: keyboard-accessible main workflows and dialogs, scalable editor/UI fonts, sufficient theme contrast, visible focus, text labels for statuses, IME composition (including CJK) in the editor on all three OSes. Screen-reader support is † (VoiceOver, NVDA, Orca results recorded per cell). |

**Confirmed alpha debugger policy (D3):** Conventional breakpoint/step debugging and DAP integration are post-alpha. Integrated IEx, clickable stack traces, ExUnit failure inspection, OTP supervision/process inspection and the node list are the alpha debugging workflow. Gather demand for DAP during the private alpha; promoting it requires an explicit scope revision.

### 4.1 Capability matrix

A checked-in table, regenerated from CI results, with one row per provider-dependent capability and one column per supported cell. Each cell is `supported`, `unavailable` (with the user-facing reason) or `untested`. No cell may be `untested` at release (G16). Rows are added as † requirements are implemented.

| Capability | Provider | Alpha status |
|---|---|---|
| Document sync, definition, completion, hover, diagnostics, formatting | Expert | **Required.** A cell lacking any of these is not a supported cell. |
| References, signature help, code actions, document symbols | Expert | † |
| HEEx completion and diagnostics | Expert | † |
| Rename | Expert | Not used in alpha |
| Package search | Hex HTTP API or `mix hex.package search` | **Required** |
| Documentation search (`mix hex.search`) | Hex CLI | †; fallback opens version-specific HexDocs |
| Retirement and advisory metadata | Hex | † |
| ExUnit formatter events, including seed | ExUnit | **Required** |
| Mix locks concurrent compilation | Mix | Informational (MX-05) |
| `Node.list(:hidden)`; `net_kernel` monitoring with node type info | OTP | † |
| `sys:get_state` for gen_server, gen_statem, supervisor | OTP | **Required** |
| Screen reader reads editor content and diagnostics | OS + webview | † |

---

## 5. Nice-to-haves (P1)

Candidates for the next iterations; prioritize by actual friction reports.

| Area | Feature | Intended outcome / key boundary |
|---|---|---|
| Semantic code | Safe symbol rename and move module/file | Preview resolved edits; don't rewrite arbitrary quoted/dynamic calls. |
| Semantic code | Extract function, inline binding, introduce variable, organize alias/import | Preserve guards, pattern bindings, scoping, evaluation order, formatting and comments; skip ambiguous cases. |
| Semantic code | Protocol/behaviour navigation and implementation markers | Visit callback implementations; mark runtime-selected protocol implementations separately. |
| Semantic code | Types, specs, Dialyzer, Credo | Inline diagnostics + quick filters; respect project config. Dialyzer success typings are not sound guarantees. |
| Semantic code | Structural search and replace | Search AST shapes such as calls to `GenServer.call/3`, with metavariables and preview; ST-01 is the starting point. |
| Workspace | Context inspector: callers and relevant tests | Evidence-labeled; tests linked by observed coverage or explicit reference, not by naming convention alone. |
| Project | Advanced Hex dependency management | Dependency graph, upgrade/remove with exact preview and resolver outcomes, outdated/advisory checks on request, version/source diffs, private orgs/repos later. |
| Project | Generators | `mix new`, `phx.new`, `phx.gen.*`, `ecto.gen.migration`, etc., when installed. Preview args and changed files. |
| Project | Dependency/build insight | `mix xref` by source/sink with compile/export/runtime edge labels; surface costly fan-out. |
| Phoenix | Route explorer | Verb/path/target, plugs and pipelines when resolvable; jump to handler. |
| Phoenix | HEEx semantic links | Navigate function components, slots, declared attrs and supported assigns; compiler diagnostics. |
| Phoenix | Navigation between layers | Context/schema/migration/test suggestions with origin (declared link, runtime query, convention). |
| Ecto | Schema browser | Fields, associations, changesets, navigation to migrations; no assumption that the DB matches source. |
| Testing | Continuous rerun mode | Debounce edits; run selected scope on save; prevent rebuild/test storms. |
| Testing | Coverage | Import coverage output, line highlighting; never imply branch coverage unless measured. |
| Testing | Flaky and slow test history | Local history by test/run/seed (first feature that justifies SQLite). |
| Debugging | Breakpoints, stepping and variables (post-alpha) | Use a compatible DAP adapter first; state supported combinations. |
| Runtime | Graph views | Runtime topology and dependency graphs with a table alternative; choose a graph library at this point. |
| Runtime | ETS overview | Names, ownership, sizes, protection; bounded opt-in row sample. |
| Runtime | Authorized multi-node sampling | See W1 post-alpha. |
| Runtime | Distributed work timeline | See W1 and W3. |
| Runtime | Logger/Telemetry integration | Filter by app/node/module/request metadata; opt-in selected events. |
| Git | Stage/unstage, commit, branches, merge conflict editor | Local Git CLI plus previews and conflict recovery. |
| Quality | File templates and snippets | OTP callbacks, ExUnit test, LiveView, protocol implementation; generated code is normal source. |
| Workflow | Task history and saved recipes | Repeatable Mix command sequences with explicit cwd/env, failure handling and confirmations. |

---

## 6. Creature comforts — the quality-of-life contract

No feature should feel unfinished just because its implementation is smaller than the corresponding general IDE.

### C0 — Alpha gate

- Reliable Cmd/Ctrl+P quick open; palette search by aliases (e.g. "repl", "iex", "console").
- Go to symbol with module/function/arity and clause context (ST-01); breadcrumb for the enclosing function and clause.
- Cmd/Ctrl-click definitions, navigation history, peek docs/definition without losing editor position.
- Automatic pairing/indentation for common Elixir structures, bracket matching, comment toggle, folding of modules/functions, and the multi-cursor/selection facilities CodeMirror provides.
- One-click run/test gutter actions; shortcuts for run current test, run last command, show failure, open IEx.
- Commands to toggle explorer, focus editor, maximize run pane and switch tabs.
- Error UX: copy raw error, open source, show related diagnostics, copy rerun command.
- Light/dark themes, configurable font size/family and keybindings, sensible defaults per OS.
- `deps/`, `_build/`, `.git` ignored in ordinary search; opt in per query.
- Session restoration, recent projects, accurate unsaved indicators, no focus stealing.
- Terminal links for absolute/relative `file:line` references; logs and test results independently navigable.
- Status always says what the IDE is doing (indexing, compiling, probing); no indefinite spinners.

### C1 — Subsequent polish

- Vim/Emacs keymaps where CodeMirror supports them without major maintenance.
- Column selection refinement, sticky scopes, minimap toggle, bookmarks, scratch files.
- Auto-match `do/end`, heredoc/sigil navigation, pipe-to-multiline, case/with/receive scaffolding.
- Function argument completion, callback snippets, `@doc/@spec` assistance, alias suggestions.
- Smart selection expansion via the syntax tree; select clause/body/pattern; swap clauses only with a warning about match precedence.
- Inline evaluation results for explicitly selected expressions; pinned docs and term inspector; result history.
- Split/compress output, per-run filters, structured term comparison.
- Project launch shortcuts, reusable layouts, task pinning, favorites, settings import/export.
- Reduced-motion settings and a mature accessibility test matrix.

---

## 7. Differentiation — the "Oh shit" portfolio

These features are the long-term reason to use the IDE, not a list to implement in parallel. Each should become a coherent workflow rather than a novelty panel.

### W1. Live BEAM workspace (alpha signature)

**Question:** What is my application actually doing while I edit it?

Runtime tree shows application/supervisor ownership and live workers. Selecting a process gives its registered name, PID, status, memory, current MFA, queue length, reductions, links/monitors, and source references where resolvable. Request an OTP state snapshot and browse maps, lists, tuples, structs and binaries with bounded expansion.

```text
Accounts.Application
└─ Accounts.Supervisor
   ├─ Accounts.Repo                    running
   ├─ Accounts.Registry                running
   └─ Accounts.WorkerSupervisor
      ├─ Accounts.Worker  <0.240.0>    mailbox  2
      └─ Accounts.Worker  <0.241.0>    mailbox 32  ↑

Selecting Worker
  Source: lib/accounts/worker.ex  (module association)
  Queue: 32  |  Memory: sampled  |  Status: waiting
  [Inspect State]  [Open source]
```

**Alpha deliverable:** RT-01 to RT-04. Log following is post-alpha and only for positively correlated metadata.

**Post-alpha distributed view:** explicitly authorized, preferably IDE-owned dev nodes expose bounded snapshots and node metrics (scheduler utilization over an interval, memory, process counts, queue pressure, application/supervision details). Topology is gathered from each sampled node, with timestamps, unknown edges, stale/unreachable states and node incarnation identities (names are reused across restarts). Discovery never connects the IDE to other nodes as a side effect; cross-node tools validate targets and versions and use bounded allowlisted operations.

**Distributed activity (later, with W3):** correlate explicitly instrumented work across nodes (distributed tasks, RPC, selected messages with operation IDs), with per-node timelines, clock-domain uncertainty, dropped-event markers and incomplete traces. Observed, connected-only and inferred relationships are shown distinctly; no claim of synchronized clocks, exact message pairing or causality from visibility alone.

Later: deltas, restart history, top consumers, per-process rate charts, ETS owner links, child restart strategy. Dynamic child IDs are distinct from PIDs; a restarted process is a different PID.

**Demo:** open sample OTP service; create workers, select one, see its state and backlog, observe an intentionally failing dev worker disappear and be replaced on refresh; jump to its callback source.

### W2. Test failure cockpit (alpha signature)

**Question:** How do I get from a red test to useful understanding without manually reconstructing context?

Click a failure in the test dock; see source, assertion, term diff, stack frames with user/dependency boundaries, tags, duration, seed, exact command and console output. Jump to code. Rerun per TE-04: the single test with its seed, or the original selection with its seed when ordering matters.

```text
FAIL AccountsTest — rejects archived accounts
test/accounts_test.exs:42
Expected: {:error, :archived}
Actual:   {:ok, %Account{status: :archived}}
Seed: 71294   MIX_ENV=test

[Open assertion] [Rerun test (seed 71294)] [Rerun original run (seed 71294)] [Copy reproduction]
```

**Alpha deliverable:** TE-01 to TE-04. Results come from ExUnit events, not scraped terminal output. Unrecognized assertion shapes show the original formatted failure.

Later: saved failure recipes, grouping equivalent failures, tracing test-spawned processes where correlation exists, telemetry/SQL association, comparing two runs.

### W3. OTP flight recorder

**Question:** Why did a process fail or become overloaded, and what happened immediately before it?

A live, bounded timeline of selected events: spawn/exit, links/monitors, supervisor restarts, selected sends/receives, function entries/exits and opted-in logger or telemetry events. Swimlanes by process, source navigation, focus on selected PIDs/modules and time ranges.

Start with a user-selected process on a local dev node, narrow filters, strict duration/byte/event budgets, no payload capture by default; display dropped events and instrumentation overhead. Expand later to test sessions and distributed traces.

Do not imply total order across nodes, unique send/receive pairing for identical messages, arbitrary message contents, or events that were not recorded. Distinguish observed events from inferred causal edges. Timestamps are monotonic per node with an explicit clock-domain label.

**Demo:** trace one dev worker as messages accumulate; observe an exit and restart, then jump to the implicated module; show which evidence was actually captured.

### W4. Pattern matching and clause microscope

**Question:** Why did this input match that clause, and not the clause I expected?

Select a function with several heads or a case/with expression. Supply an example term in an isolated scratch session. Show clause order, structural mismatches, guard outcomes for supported expressions, bindings and the selected clause; highlight where a `with` chain short-circuits.

Start with safe structural analysis only (ST-01 supplies clause structure); never execute guards behind the user's back. Explicit execution in an isolated trusted VM can evaluate guards; report unresolved macros and unsupported patterns. A sample never proves exhaustive behavior.

Follow-ons: suggest a minimal failing ExUnit case, visualize pinned variables and map patterns, compare two values, show observed head selection from explicit instrumentation.

### W5. Pipe debugger / value flow

**Question:** Where in this chain did my value turn into something unexpected?

Select a pipe, execute explicitly in a disposable scratch VM or selected trusted session with visible bindings. Show each stage's intermediate value, elapsed time, exception location and input/output difference.

Instrument so each stage evaluates exactly once, preserving side effects and short-circuit behavior; never re-evaluate earlier stages. Disable unsupported transformations (macros, captures, context-sensitive forms) rather than promise generic time travel. No production execution.

### W6. Phoenix application navigator and LiveView event inspector

**Question:** Which source created what I see in the browser, and which event changed it?

Routes → handler/LiveView → templates/components → assigns → events → context → schema/test, using AST metadata and Phoenix APIs. With opt-in browser integration, select a rendered element, open its HEEx location where annotated, inspect attrs/slots and event/assign changes; a timeline links `phx-click`/submit to the handling callback and changed fields when instrumented.

Phoenix HEEx debug annotations help source mapping; LiveView internals are version-sensitive. Don't claim every element maps cleanly or infer complete dataflow from a static template. No session data collected by default.

**Demo:** click a button on a development page, jump to its HEEx, find the handler, observe the assigns change, open the relevant test and rerun it.

### W7. Macro lens and compiler microscope

**Question:** What did this macro actually generate, and why did this file recompile?

- Compare source invocation, bounded expansion in the correct lexical environment, and generated definitions, with expansion stage and provenance labels.
- Follow `use` and behaviour/protocol declarations with generated-code provenance.
- Query compilation dependencies (compile, export, runtime edges), inspect actual traced recompilation and hot spots; present focused neighborhoods rather than a full graph.
- Compare before/after changed modules, measured rebuild time and affected files.

Macro expansion can execute compile-time code: trusted projects and explicit operations only, in an isolated process. This is the likely first feature that justifies a long-lived Elixir service (§8.1).

**Demo:** change an often-imported macro; view the files rebuilt and the compile-edge paths responsible.

### W8. Protocol/behaviour and dispatch explorer

**Question:** Which implementation am I actually invoking?

Navigate protocols to implementations, behaviours to implementing modules, callbacks to implementations, and calls to statically available candidates. In a local controlled session, a sample value or observed dispatch shows a concrete target. Report protocol consolidation and version caveats. A candidate set is not a call-graph guarantee; `apply/3`, dynamic modules and higher-order calls are not claimed to resolve statically.

### W9. Ecto query workbench

**Question:** What query did this Elixir code build, how efficient is it, and which fields/associations are involved?

From a selected concrete query or observed Repo telemetry, show parameterized SQL, timing, source location, parameters only on explicit reveal, results limited by rows/bytes. Read-only EXPLAIN with clear target environment and confirmation; any execution can have side effects or cost. Never auto-run migrations or queries.

### W10. Failure laboratory and supervision contract tester

**Question:** Does this OTP application really recover the way I think it does?

A disposable dev/test instance where a developer defines a case (terminate a named child, simulate a dependency failure), observes lifecycle and asserts expected restart behavior; exports ExUnit fixtures or scripts. Explicit opt-in, dev/test only, no production mutation. Not proof of resilience under all conditions.

### W11. Codebase orientation and architecture rules

**Question:** How is this project really composed, and are application boundaries respected?

App/module dependency explorer, focused neighborhoods, routes and schemas, runtime topology, and configurable constraints such as forbidden application-level compile edges. Every edge carries origin, phase and freshness. Evidence-backed violations; no magical exhaustive diagram.

### W12. Hex package explorer and documentation-to-dependency workflow

**Question:** What library solves my problem, is it suitable for this project, and how do I get it running without leaving the IDE?

Hex.pm supplies package/release metadata; HexDocs supplies documentation; the project's own Mix/Hex resolves and installs. Package search and documentation search are separate entry points.

#### Alpha experience (PK-01 to PK-03)

1. Open Packages from the navigator or palette ("Add dependency").
2. Search packages by name/description. Documentation search † via `mix hex.search` when the project's Hex supports it; otherwise the user opens version-specific HexDocs directly.
3. Package detail: name, description, links, releases, license, downloads, retirement status †, with source and fetch time; version-specific HexDocs. Downloads are information, not quality signals. Missing metadata is labeled, not invented.
4. Choose target app (umbrella child or root), release, requirement and scope. Show any existing declaration and locked version; an already-declared package routes to its declaration instead of being added twice.
5. **Default requirement** matches the hex.pm configuration snippet convention: `~> MAJOR.MINOR` for releases ≥ 1.0, `~> 0.MINOR.PATCH` for 0.x (verify against hex.pm in C-05). Exact and manual requirements are available. Prereleases excluded unless requested. The proposal is not a resolution guarantee.
6. **Preview:** the exact text insertion into `mix.exs` and the Mix command to be run. Insertion: the host finds the `deps` list literal via ST-01 and inserts the tuple as a new element, matching the surrounding indentation and trailing-comma style; the file is not reformatted. If `deps` is not a single list literal (conditionals, concatenation, helper calls, module attributes), the IDE shows the tuple to copy and highlights candidate locations instead of editing.
7. **Confirm and fetch** through the project's Mix (trusted projects only). Show resolver output, exit status and the actual `mix.lock` diff. On success, refresh the project model and Expert, and make the installed source and locked-version docs navigable. Compilation is a separate explicit action.
8. **Rollback on failure or cancel:** before step 7 the IDE snapshots `mix.exs` and `mix.lock` (bytes and hash). It offers to restore each file only if the file hasn't been changed by anything except this operation since the snapshot; otherwise it shows the diff and leaves the file alone. Downloaded `deps/` and `_build/` artifacts are listed, not removed.

```text
Search Hex: http client

  req                Installed / Add
  finch              Add
  mint               Add

Selected package: Req
  [Overview] [Version history] [Docs] [Source]
  Target application: apps/accounts
  Selected release: <registry-reported version>
  Requirement: [~> major.minor  ▼]
  Scope: [All environments ▼]
  [Preview change] → [Confirm and fetch]
```

**Docs rendering:** remote HexDocs pages render in a separate webview with no Tauri capabilities (no IPC, no filesystem), or in the system browser. Installed-dependency docs from `Code.fetch_docs` render as sanitized Markdown in the main UI. Package identifiers from the registry are never converted to atoms. Hex requests honor rate limits, cache with freshness, time out, and show raw errors; network use is visible. Offline, installed-package information and cached docs remain available.

#### After alpha

- Update individual dependencies with confirmation and transitive-impact preview.
- Remove dependencies with a preview; no automatic unlock/clean.
- Compare release notes, requirements and API changes between versions.
- Dependency graph, reverse dependencies, outdated versions, retirements and advisories; "no advisory found" is not proof of safety.
- Private organizations/registries via Hex credential mechanisms; Git/path dependencies; tokens never copied into source, docs or logs.
- "Find a library for this concept" → docs → dependency → source, without claiming package quality.

**Demo:** search for an HTTP client, inspect one release's docs, add it to a selected umbrella app with a previewed change, resolve via Mix, and navigate into its source.

### Differentiator ranking

| Feature | Day-to-day utility | Differentiation | Delivery risk | Target |
|---|---|---|---|---|
| W1 BEAM workspace | High for OTP | High | Medium | Alpha, bounded |
| W2 Test cockpit | Very high | Medium | Low–medium | Alpha |
| W3 Flight recorder | High | Very high | High | Post-alpha narrow preview |
| W4 Clause microscope | High | Very high | High | Post-alpha prototype |
| W5 Pipe value flow | High | Very high | High | Post-alpha prototype |
| W6 LiveView inspector | Very high for Phoenix | Very high | High | P1 navigation, later runtime |
| W7 Compiler microscope | Medium–high | High | Medium | P1 xref, later expansion |
| W8 Dispatch explorer | Medium | High | Medium–high | P1 navigation |
| W9 Ecto workbench | High for Phoenix | Medium–high | High | Later |
| W10 Failure lab | Medium–high | Very high | High | Later |
| W11 Architecture rules | Medium–high | High | Medium–high | Later |
| W12 Package explorer | Very high | Medium–high as an integrated workflow | Medium | Alpha search/docs/add; later lifecycle |

The ratings are product hypotheses. Validate them with developers on real projects.

**Sequencing:** complete the daily-driver workflows plus W1, W2 and basic W12 before starting W3–W11.

---

## 8. Technical architecture

### 8.1 Logical components

```text
Desktop shell (Tauri)
  ├── UI (Svelte + CodeMirror 6)
  │     presentation, editor view state, undo history, Lezer highlighting
  └── Host (Rust)
        ├── document store ─ canonical text + version per open document (§8.2)
        ├── structural index ─ tree-sitter-elixir / tree-sitter-heex (ST-01)
        ├── filesystem, watchers, owned-process/PTY supervision, Git
        ├── toolchain resolver, trust store, job queue, local state files
        ├── LSP client ── stdio ── Expert (pinned release, §8.3)
        ├── project probe ── short-lived `elixir` invocation → JSON file (§8.4)
        ├── ExUnit runner ── test VM + injected formatter ── framed channel
        └── runtime bridge ── loopback framed channel ── helper in launched dev VM
```

No project code runs in the UI or host processes, and nothing is compiled on the UI thread. Expert, probes, build/test processes and the target VM have independent lifecycles.

**No long-lived Brain in alpha.** Earlier revisions proposed a persistent Elixir analysis service. Its alpha responsibilities are covered more cheaply: syntactic structure by ST-01 in the host, semantics by Expert, and Mix facts that require evaluating the project by short-lived probes. This avoids running a second project-loading VM beside Expert, and the dependency-namespace conflicts that come with loading tooling code into a project's VM. A long-lived Elixir service is introduced when a feature needs persistent in-VM state (likely W3 or W7), using the framed channel from §8.5. Confirmation requested in §13.3.

### 8.2 Frontend, document ownership and Gate A

**Confirmed stack:** Svelte for workspace and presentation, CodeMirror 6 for editing, Tauri for the desktop shell, Rust for the host. Svelte holds presentation state only, with no OTP/Mix/Hex domain logic; CodeMirror is an editor adapter, not the domain model. No VS Code fork and no visual copy of another IDE. A native Rust GUI may be considered later only if measurements show a bottleneck; any replacement reuses the host contracts. A from-scratch C editor is outside this alpha, and two frontends are never built concurrently.

**Document ownership.** Edits originate in CodeMirror; the host holds the canonical text for everything outside the UI: saving, recovery snapshots, Expert synchronization, the structural index and external-change detection.

- Each CodeMirror transaction sends `{doc_id, base_version, changes[]}` to the host. The host applies it, assigns the next version and acknowledges.
- Every N transactions and on save, the UI and host exchange a content hash for the current version. On mismatch or an unknown base version, the UI sends its full text (it holds the user's latest keystrokes), the host replaces its copy, and the event is logged as a bug.
- Expert `didChange` notifications and ST-01 reparses are driven from host versions, never from the UI directly.
- External file changes are detected by the host and presented in the UI as compare/reload/keep decisions (ED-04).

**Gate A — architecture spike.** Record pass/fail per OS for:

- CodeMirror + lezer-elixir editing a representative Phoenix repo, including a large incomplete file, within §9.1 budgets; IME composition; screen-reader probe; multiple views; undo; search/replace. Measured specifically on Linux WebKitGTK, the weakest webview.
- HEEx highlighting approach chosen (ED-03).
- Document delta protocol and resync (A-10).
- ST-01 incremental reparse on host versions (A-09).
- PTY: launch `iex -S mix`, interrupt, stop, and verify no owned processes remain, on all three OSes (A-03).
- Expert download, handshake and definition on a dirty document (A-05).
- ExUnit formatter injection (A-06) and runtime helper connection (A-07).
- One Hex metadata request and one previewed `deps` insertion; node monitoring in an owned named dev fixture.
- Cold launch, input latency, memory and package size on recorded hardware; third-party licensing and bundling review.

**When a Gate A item fails:** (1) work around it within the stack; (2) if no P0 criterion is affected, document the degradation; (3) if a P0 criterion cannot be met on an OS, bring it to the founder as a scope or stack decision, with measurements. The stack is not reopened for preference; it can be reopened for a measured P0 failure.

### 8.3 Language intelligence

| Layer | Runs in | Responsibility | Authority |
|---|---|---|---|
| lezer-elixir (+ HEEx per ED-03) | UI | Highlighting, folding, indentation on every keystroke | Display only |
| tree-sitter-elixir, tree-sitter-heex | Host | ST-01: modules, functions, clauses, tests, `deps` literal, `~H` regions | Syntactic facts |
| Expert | Separate process | Definition, references, completion, hover, diagnostics, formatting, code actions | Semantic facts |
| Mix / compiler output | Run panes | Build warnings and errors for that run | That run only |

lezer-elixir is derived from tree-sitter-elixir and mirrors its tree, so both describe the same structure; the host's tree is authoritative for structure, the UI's for display. Maintain a parse-conformance corpus from permitted open-source Elixir code (stdlib, Phoenix, Ecto and others) and run both grammars against it in CI. A custom Rust parser can later replace tree-sitter behind the ST-01 interface if the corpus shows a need.

**Expert provisioning.** The IDE downloads the pinned Expert release on first trusted open, with explicit consent (network use is visible), verifies its checksum and caches it per version. Users can point to their own Expert binary; offline use requires a cached or user-provided binary. Expert was at release-candidate stage when this revision was checked; pin it, track releases, and update the pin only through the capability matrix. ElixirLS is not integrated in alpha; the LSP client stays provider-neutral so an adapter can be added later (ElixirLS is also the DAP candidate post-alpha).

**LSP mechanics.** Standard framing; position encoding negotiated and translated (UTF-8/UTF-16); document versions from the host; stale requests canceled; stale responses discarded; file renames sent as workspace edits. One language server per workspace.

### 8.4 Toolchain and Mix integration

Resolve the executable environment from a configured method: explicit paths, inherited environment, or a version manager such as mise or asdf. **Running a version manager is trust-gated**, because version-manager configuration can execute code; before trust, only static declarations are read. Record versions and provenance. GUI launches may have a different PATH from a terminal; the toolchain doctor shows copyable diagnostics and a manual override.

Every job records cwd/app, argument array, toolchain identity, MIX_ENV, relevant environment variable names, run ID, source version, start/stop and exit result. Arguments are arrays, never concatenated shell strings.

**Project probe.** A small script shipped with the IDE, run with the project's `elixir` in trusted projects. It starts Mix and evaluates the project's `mix.exs` (via `Mix.Project.in_project`) without compiling or starting the application, and writes JSON to a file path passed as an argument, so Mix and compiler output on stdout cannot corrupt it. It reports apps (umbrella children), source paths, `deps` declarations as Mix sees them, build path and environments. It uses only the standard library (JSON encoding available across the window: verify in A-04). Probes are re-run when `mix.exs`, `mix.lock` or config change.

**Saved versus unsaved source.** Runs, tests and the runtime execute saved files. Before running, offer save-all, or run the last saved state with a visible warning.

### 8.5 Communication contracts

| Channel | Transport | Contract source of truth |
|---|---|---|
| UI ↔ host | Tauri commands and events | Rust types; TypeScript bindings generated (tool chosen in A-10, e.g. tauri-specta or ts-rs) and checked in CI. No hand-written duplicate types. |
| Document deltas | Tauri commands (§8.2) | Rust types, as above |
| Host ↔ Expert | LSP over stdio | LSP specification |
| Host ↔ probe | Arguments in, JSON file out | Versioned JSON schema with fixture tests on both sides |
| Host ↔ runtime helper, ExUnit formatter | Framed channel over loopback TCP | Versioned message schema with fixture tests on both sides |

**Framed channel.** The host listens on `127.0.0.1` on an ephemeral port and passes the port and a one-time token to the child via environment variables. The child connects out and authenticates with the token in its first frame; unauthenticated connections are dropped. Frames are length-prefixed. Payload encoding (Erlang external term format decoded in Rust, or JSON) is chosen in A-07; either way the child bounds terms before encoding. Loopback TCP is used on all three OSes for uniformity; A-07 verifies that binding loopback triggers no firewall prompts.

**Requirements for every channel:** version/capability handshake; request and cancellation IDs; timeouts; structured errors; run/session IDs and sequence numbers; maximum frame size; backpressure; explicit truncated/dropped markers; clean detach; reconnect invalidates stale handles; message types and lengths validated.

Illustrative framed-channel messages (not a finalized schema):

```json
{"v":1,"id":"req-15","method":"runtime.children","params":{"sup":"Accounts.Supervisor","limit":500}}
{"v":1,"id":"req-15","result":{"children":[{"id":"Accounts.Repo","pid":"<0.231.0>","type":"worker"}],"omitted":0}}
{"v":1,"event":"node.down","seq":17,"payload":{"peer":"b@host","generation":2}}
```

### 8.6 Semantic model and persistence

**Alpha persistence is plain files** in the OS app-data directory: settings and keybindings, session/layout, recovery snapshots, run configurations (no secret values), trusted roots, pinned-toolchain choices, and a Hex metadata cache with fetch times. No SQLite in alpha; introduce it with the first feature that needs queryable history (flaky test history, trace history). Logs and test output have configurable retention and can be cleared.

**Alpha in-memory entities:**

| Entity | Identity / notable fields |
|---|---|
| Workspace, Application | Canonical root, app name/path, probe result version, toolchain |
| SourceDocument | Canonical path, host version, content hash, disk state |
| Symbol, Clause | App + module/name/arity/kind, clause ranges, origin (syntactic/semantic) |
| Package, Release | Hex repo + package name/version, metadata, docs URL, fetch time, retirement |
| Dependency | Declaring app, package/source, requirement, options, declaration range, locked release, direct/transitive |
| DependencyChange | Target app, snapshot hashes, proposed insertion, command, run ID, lock diff, exit status |
| Job | Run ID, argument array, cwd/env/toolchain, status, duration |
| TestCase, TestRun | App + module + test identity, source location if known; run ID, result, seed, tags, duration, output |
| RuntimeNode, NodeEvent | Session ID, node name, connection generation, visibility; nodeup/nodedown with timestamp |
| Process, SupervisorEdge | Session + PID, sampled fields, observed lifetime; parent/child observed at a snapshot time |

**Later entities:** Relation (cross-entity graph edges with provenance), multi-node NodeEdge, Observation (trace events), DistributedWorkObservation.

### 8.7 ExUnit integration

The IDE ships a formatter module, compiled for each supported Elixir minor and selected by the detected version. It is put on the code path via `ELIXIR_ERL_OPTIONS` (`-pa`) and added with `mix test --formatter`, alongside the project's configured formatters so normal console output is preserved. It connects back over the framed channel (§8.5) and streams suite/module/test events, including the seed. No permanent changes to the user's project. Validated in A-06.

Discovery and reconciliation per TE-01. Distinguish passed, failed, excluded/skipped, invalid, not run, interrupted, compile/startup failure, and unknown. Use Mix's location and tag filters and show exact selection limits. Preserve the seed and relevant flags. Test paths are relative to the correct umbrella app.

**Seed semantics (TE-04).** The ExUnit seed governs module and test ordering for the selected set and seeds per-test randomness. Rerunning a single test with the same seed reproduces its seeded randomness but not the ordering of the original run; only rerunning the original selection with the seed reproduces ordering. Concurrency in async tests can still differ.

Failure rendering: use structured assertion data when the failure carries it; keep the canonical formatted error; clickable frames; bounded term diff. Avoid serializing large exception terms or running application-specific `Inspect` implementations without bounds.

### 8.8 Runtime bridge and safety

#### 8.8.1 Helper

- Written in **Erlang**, compiled with the oldest OTP in the window, with no Elixir dependency, so one build serves every cell.
- Loaded via `-pa` and started via `-s` (passed through `ELIXIR_ERL_OPTIONS` or `iex --erl`); not added to the user's dependencies and never included in releases built by the user.
- Connects to the host over the framed channel (§8.5). If it fails to load or connect, the app keeps running uninstrumented and RT-01 shows why.
- Stop/detach handles crashed target nodes, removes monitors and fails pending requests.

#### 8.8.2 Operations and bounds

Read-only operation set: list applications; enumerate supervisors' children; process metadata via `Process.info`-equivalent calls; state snapshot via `sys:get_state` for supported behaviours; node list (§8.8.4). Version capabilities are feature-detected and recorded in §4.1.

Initial limits (tune during Phase E; exceeding any limit is visible, never silent):

| Operation | Default limit |
|---|---|
| Process rows per refresh | 2,000 |
| Children per supervisor expansion | 500 |
| State call timeout | 2 s |
| Term depth / elements per collection / bytes per binary | 8 / 100 / 4 KiB |
| Total response size | 1 MiB |

- Sampling is on demand; never poll full process metadata or message contents.
- Read-only is not zero-risk: enumerating huge supervisors is expensive and state calls run inside target processes. Where an API cannot paginate before enumerating, refuse targets beyond the fixture-tested scale unless the user explicitly confirms.
- Terms are structured, type-tagged and bounded; untrusted strings are never converted to atoms; custom inspection on large or effectful terms is avoided.
- Common secret field names are masked; masking is best-effort and documented as such. State snapshots are local, explicit, not logged and not persisted.

#### 8.8.3 Source association

Runtime-to-source navigation uses the module's compiled source path. When the compiled module is older than the editor's buffer or disk state, the link is labeled "compiled source" and the difference is stated.

#### 8.8.4 Node list (RT-04) — canonical specification

- **Data source:** the owned VM only: `node()` and its distribution state; `Node.list(:visible)` and `Node.list(:hidden)` †; `net_kernel` node monitoring for nodeup/nodedown events.
- **Display:** a table, not a graph. Columns: peer name, visible/hidden, connected/disconnected, first seen, last change, connection generation within this session. Remote peers show "not sampled" for every metric and application; connected does not imply work is happening.
- **Unnamed VM:** shows "distribution disabled".
- **nodedown** means connectivity was lost, not that the peer crashed.
- **Never:** start distribution, connect to peers, scan hosts, issue RPC, read or store cookies. Distribution exists only if the user's run configuration started it.
- Event and snapshot results are reconciled and deduplicated within a session; reconnection increments the generation.
- Graph views and remote sampling are post-alpha (W1).

#### 8.8.5 Later: tracing and remote inspection

Tracing uses the trace/session APIs available per OTP version, explicit short scope and stop control, bounded queues and overhead tests; read-only does not mean non-invasive. Remote dev inspection requires separate target authorization and a bounded collector or allowlisted dispatch; Erlang distribution is a high-trust mechanism, so no generic remote evaluation and no production attach. Sampling alone cannot prove distributed work; correlation requires trace or telemetry events with labeled completeness and clock domains.

### 8.9 Git and editor extensibility

Invoke the installed Git with controlled arguments and machine-readable output. Never modify a repository without an explicit command. An internal command registry and typed extension points (test providers, inspectors, navigation providers, framework adapters) exist internally; no public plugin API or marketplace until domain contracts and a sandbox policy are stable.

---

## 9. Reliability, privacy and performance

### 9.1 Alpha performance budgets

Provisional budgets, not existing benchmarks. Measure on documented reference hardware (initial suggestion: modern 4–8 core laptop, 16 GiB RAM, SSD, release build) for the library, Phoenix and umbrella fixtures. Report p50/p95, cold/warm, project size, versions and OS, with UI, host and child-process costs separated.

| Measure | Target |
|---|---|
| Input-to-visible edit (ordinary file, during a build) | p95 ≤ 32 ms; no UI stall > 100 ms |
| Structural reparse after an edit (3,000-line file, host) | p95 ≤ 10 ms, off the UI thread |
| Switch to an already open tab | p95 ≤ 100 ms |
| Quick-open / symbol query (warm) | first results p95 ≤ 200 ms; incomplete index states labeled |
| Cold launch to editable empty workspace | ≤ 3 s |
| Open existing repo | editable ≤ 3 s after selecting the path; Expert may finish later |
| Cancel owned build/test | immediate UI acknowledgment; graceful terminate then bounded escalation; no owned processes left |
| Idle footprint (UI + host, excluding BEAM and Expert) | ≤ 300 MiB; revise only with measurements |
| Runtime refresh (500-process fixture) | results within ~1 s without blocking the editor; timeout/degraded state beyond fixture scale |
| ExUnit event → rendered result | p95 ≤ 250 ms |
| Soak | 2-hour dogfood session or 100 run/cancel/reopen cycles: no lost edits, no unbounded process or memory growth |

No claims of being faster than other IDEs without a matched workload comparison.

### 9.2 Trust model and failure modes

**Trust states** (per canonical project root):

| Capability | Untrusted | Trusted |
|---|---|---|
| Open, edit, save, search, syntax highlighting, ST-01, provisional NV-01, Git status | Yes | Yes |
| Read static toolchain declarations | Yes | Yes |
| Hex search and docs browsing | Yes | Yes |
| Run version managers, start Expert, format, project probe | No | Yes |
| Mix tasks, tests, runtime sessions, add dependency | No | Yes, each still an explicit action where MX-03/PK-02 require |

The trust prompt explains that `mix.exs`, config files, formatter plugins, version-manager configuration and macros can all execute code. Revoking trust stops the project's owned processes.

**Failure handling:**

- No secrets in crash reports, saved run configs, logs or telemetry by default. If secret persistence is ever offered, it uses OS secret storage; environment values are masked in the UI.
- Only owned processes (§1.3) are terminated. User-launched processes and `epmd` are never killed.
- User work survives UI, host, Expert and probe crashes and external changes. Autosave is opt-in; recovery snapshots are independent of saving.
- Formatting and builds are queued against the relevant document version or build root.
- Distinguish tool not installed, out-of-window version, compile failed, server crashed, timeout, canceled and stale. Every error offers recovery or raw output.
- Offline: everything except Hex, Expert download and remote docs works. Downloads and update checks are explicit.
- Sign releases where required, publish checksums and third-party notices; review redistribution rights for CodeMirror, xterm.js, grammars, the helper and any downloaded Expert binary.

---

## 10. Milestones and sequencing

No dates. Milestones run in order; each ends with a usable end-to-end flow on macOS, Linux and Windows. Cross-platform work happens in every milestone, not in hardening. Checkpoints marked ◆ are states worth using daily if work pauses there.

| Milestone | Exit criteria |
|---|---|
| A — Architecture spikes | Gate A results recorded per OS (§8.2); three-OS CI and packaging skeleton; capability matrix generated from CI; toolchain window cells fixed; contract generation and document delta protocol working; ST-01 proof; Expert provisioning; ExUnit formatter and runtime helper connection proofs; trust plan. |
| B — Dependable editing shell ◆ | Open/save/recover, tabs/splits, syntax, structural index, search/palette, keyboard, watcher, file-conflict tests. A usable syntax-aware editor for simple libraries. |
| C — Real Elixir workflow ◆ | Trust flow, project probe and umbrellas, Application browser, toolchain doctor, Expert, formatting, Mix job runner, IEx/terminal, error navigation, basic Git. Daily driver for a real Phoenix project. |
| C2 — Package explorer (W12) | Package search, versioned docs, app/version selection, insertion preview, real Mix resolution, lock diff, rollback, refresh. |
| D — ExUnit cockpit (W2) ◆ | Discovery, per-test runs, streaming results, failures, both rerun actions, cancellation, umbrella fixtures. |
| E — BEAM workspace (W1) | Helper launch, bounded supervision/process inspector, term view, source navigation, node list, detach/crash recovery, instrumentation safety tests. |
| F — Alpha hardening | Private packages and release gates on all three OSes, performance/soak, recovery, security and license review, onboarding, dogfooding on representative projects, 5–10 invited Elixir developers. No public release and no product licensing decision required. |

The full P0 set defines the alpha. The ◆ checkpoints are fallback states if work stalls, not a reduced alpha. Risks concentrate in editor and PTY quality on all three OSes, WebKitGTK behavior, packaging, version coverage, ExUnit and helper injection, and safe dependency editing.

### 10.1 First implementation tickets

Start with a working thin slice, not a design system or plugin platform.

| Ticket | Deliverable | Definition of done |
|---|---|---|
| A-01 | Repository, ADR template, CI | Private repo; reproducible build; macOS/Linux/Windows CI; format/lint/test targets; capability matrix skeleton generated from CI. |
| A-02 | Shell/editor spike | CodeMirror + lezer-elixir; two tabs, open/save, dirty state; HEEx approach chosen (ED-03); IME and Unicode checks; latency measured on all three OSes, WebKitGTK included. |
| A-03 | PTY/child-process spike | Start `iex`, evaluate, Ctrl+C, stop; assert no owned processes remain (watchers counted, `epmd` excluded) on all three OSes. |
| A-04 | Toolchain doctor and window | Resolve explicit/inherited/version-manager toolchains; fix the matrix cells (§2.4); detect whether Mix locks concurrent compilation; confirm JSON encoding availability for the probe. |
| A-05 | Expert proof | Consent, download, checksum, cache; handshake; didOpen/didChange from host versions; completion, definition, diagnostics without blocking the UI. |
| A-06 | ExUnit event proof | Injected formatter per Elixir minor; run/test events and seed over the framed channel; no project edits. |
| A-07 | Runtime helper proof | Erlang helper via `-pa`/`-s`; loopback + token; payload encoding decided; bounded children list and one state snapshot; detach cleanup; no firewall prompts. |
| A-08 | Decision record | Gate A results per OS; D1–D7; §13.2 decisions with measurements; §13.3 answers. |
| A-09 | Structural index proof | tree-sitter in host; incremental reparse on host versions; modules/functions/clauses/tests/`deps` literal extracted from fixtures; reparse budget met. |
| A-10 | Contracts and deltas | Rust→TypeScript generation in CI; document delta protocol with hash check and resync. |
| B-01 | Document lifecycle | Host-canonical buffers, save/undo/redo, conflict handling, recovery after simulated crash. |
| B-02 | Workspace navigator + palette | Open root, ignored folders, quick-open, searchable commands. |
| B-03 | Framed channel library | Handshake, token auth, cancellation, frame and queue limits, crash isolation; shared by helper and formatter. |
| C-01 | Mix app model | Untrusted provisional detection; trust gate; probe; re-probe on change. |
| C-02 | Expert integration | Definition, hover, completion, diagnostics, stale-result cancellation, restart. |
| C-03 | Build/run dock | Compile/test/arbitrary Mix configs; status; clickable frames; raw output. |
| C-04 | Formatting | Expert formatting with `mix format` stdin fallback; failure leaves buffer unchanged. |
| C-05 | Hex discovery and docs | Package search, release selection, cache/freshness states, isolated docs webview; default requirement verified against hex.pm. No dependency mutation. |
| C-06 | Dependency edit planner | Target app, release, requirement, scope; `deps` literal insertion matching style; non-literal fallback; fixtures. |
| C-07 | Dependency fetch and rollback | Snapshot, Mix resolution, real lock diff, rollback rules (W12 step 8), Expert/project refresh. |
| C-08 | Application browser | NV-01 from MX-01 + ST-01. |
| D-01 | Test discovery/result model | ST-01 discovery; runtime reconciliation; source versions. |
| D-02 | Gutter/palette runner | Run test/describe/file/suite; remember target; cancel; both rerun actions. |
| D-03 | Failure cockpit | Assertion and stack panel, bounded diff, copy reproduction. |
| E-01 | Runtime session management | Instrumented vs plain launch, session identity, stop/detach. |
| E-02 | Supervisor/process model | Bounded refresh per §8.8.2, identity and state transitions, omitted counts. |
| E-03 | State inspector | Lazy bounded term viewer; explicit request; timeout; missing process. |
| E-04 | Runtime/source navigation | Compiled-source association with staleness label. |
| E-05 | Node list | §8.8.4; unnamed VM, disconnect/reconnect, generations; verify no connections or RPC issued. |
| F-01 | Packaging/doctor | Clean installs and first-run paths on all three OSes; matrix verified. |
| F-02 | Regression suite | End-to-end journeys, cancellation, redaction, crash recovery, concurrency, performance report. |
| F-03 | Alpha feedback loop | Release notes, known limitations, issue template, diagnostics export (§11.3). |

---

## 11. Acceptance test plan

### 11.1 Fixture matrix

Minimal deterministic fixtures in the repo, supplemented by permitted open-source projects after license review.

1. **Library:** aliases/imports, multiple modules per file, nested modules, multiple clauses, guards, protocol, behaviour, macros, docs, specs, compile error, ExUnit normal and macro-generated tests.
2. **Parse:** incomplete code mid-edit, heredocs, sigils with all delimiter kinds, interpolation nesting, `~H` inside `.ex`, partial HEEx tags; large-file fixture for budgets.
3. **Phoenix:** router, controller, context, schema, HEEx and LiveView component with attr/slot, verified routes, tests, a dependency formatter plugin, esbuild/tailwind watchers. DB-free subset for smoke tests.
4. **OTP:** supervision tree, DynamicSupervisor, registered and unregistered GenServers, message bursts, controlled dev crash/restart, slow state call, large nested state, application shutdown.
5. **Umbrella:** multiple apps with dependencies, duplicate test names in distinct modules, multiple formatter configs, app and root tasks.
6. **Path/platform:** spaces and non-ASCII filenames, symlinks/junctions, Windows paths, external source changes, process-kill behavior, `epmd` started by a named node.
7. **Distributed dev fixture:** two or more named local instances with preconfigured connections; visible and hidden peers; lifecycle transitions and reconnect; assertion that observation creates no new connections. Unnamed instance remains usable.
8. **Package fixtures:** simple `deps` list, umbrella child target, comments, trailing-comma styles, already-declared package, conditional/concatenated/helper-built deps, conflicting constraint, retired or missing release/docs, network failure, external edit during fetch, lock changes, cancellation; recorded metadata or a local fixture server in CI.
9. **Fault fixtures:** malformed LSP messages, helper crash, delayed responses, out-of-window toolchain, dependency install failure, test compilation failure, huge output, canceled jobs, document hash mismatch.

### 11.2 End-to-end release gates

| Gate | User action | Passing behavior |
|---|---|---|
| G1 | Open a previously untouched Mix project | Files editable immediately; structural index and provisional Application view populate; trust state clear; after trust, definitions and formatting work once Expert is ready. |
| G2 | Edit broken code and recover | Typing stays within budget; diagnostics map correctly; the fix clears stale results. |
| G3 | Go from module to implementation and docs | Correct source or an explicit unknown; back navigation restores position. |
| G4 | Run a Phoenix or Mix app + IEx | Correct env/app/cwd; console works; stop leaves no owned processes (§1.3). |
| G5 | Click a failing test, inspect, rerun | Correct test, seed and command; both rerun actions behave per TE-04; canceled run not shown as pass; frames navigate correctly. |
| G6 | Inspect OTP supervision and state | Source links per §8.8.3; dead/restarted PIDs handled; limits and timeouts visible; UI never blocks. |
| G7 | Kill Expert and the host's children during an edit | Unsaved text intact; restart possible; stale responses discarded. |
| G8 | Externally change a dirty file | No data loss; compare/reload/keep offered. |
| G9 | Open an untrusted project | Nothing executes: no version manager, Expert, probe, compile or helper; untrusted capabilities per §9.2 work. |
| G10 | Large outputs and repeated jobs | Memory and queue caps hold; no owned-process leaks; truncation visible. |
| G11 | Clean install on each OS | Documented toolchain setup; open/run/test without manual configuration; all P0 gates pass. |
| G12 | Inspect secrets in the state fixture | Masking applied; explicit reveal; nothing persisted or logged by default; limitations documented. |
| G13 | Node list with unnamed and distributed dev nodes | Behavior exactly per §8.8.4; no connection or RPC issued. |
| G14 | Search Hex, read versioned docs, add a dependency to an umbrella app | Correct app and requirement; preview matches the applied insertion; real Mix and lock result; installed release navigable; non-literal deps fall back without editing. |
| G15 | Open untrusted package docs; cancel and fail a fetch | Docs have no IPC or filesystem access; rollback follows W12 step 8; no silent file rewrite. |
| G16 | Review the capability matrix | No `untested` cells; every † capability unavailable in a cell shows its reason in the UI. |

**Release blocker:** missing P0 behavior on any of the three OSes; an `untested` matrix cell; any reproducible data loss, silent wrong-file edit, hidden project execution, runaway tracing, owned-process leak, unsafe secret persistence, or a canceled/failed run shown as passing. Less severe gaps ship as documented limitations with a fallback.

### 11.3 Alpha success criteria

- 5–10 invited Elixir developers in a private alpha (no public distribution), covering as many OSes as recruitment allows. They open their own Mix projects and complete an edit → format → test → fix loop without switching editors.
- At least one representative OTP or Phoenix project demonstrates W1 (including the node list on a dev fixture) and W2 beyond toy code; W12 adds a real public package to a selected app.
- Metrics (time to first run, first successful definition jump, failure-to-rerun time, toolchain misconfiguration count, crashes, data-loss reports, weekly return) are recorded locally. Testers can export a diagnostics bundle (metrics, logs, capability results; no source or secrets) and share it voluntarily.
- Interview each tester: What made them return? What required a second IDE? Which feature saves real time? Which observation was inaccurate? What would make them uninstall?
- Identify one repeated workflow where this IDE is materially more useful than the tester's current setup. No adoption claims until verified.

---

## 12. Risk register and deliberate exclusions

| Risk | Mitigation |
|---|---|
| Building a text editor becomes a multi-year project | Mature editor component; structural parsing via tree-sitter, not a hand-written parser |
| Linux WebKitGTK underperforms (latency, IME, rendering) | Measured first in Gate A; failure path in §8.2 |
| Expert changes or lacks capabilities (release-candidate stage when checked) | Pinned release; capability matrix; provider-neutral LSP client |
| Lezer and tree-sitter grammars disagree | Shared conformance corpus in CI; host tree authoritative for structure |
| Dynamic Elixir and macros defeat static analysis | Origin labels (syntactic/semantic/observed); compiler evidence where available |
| Platform complexity (PTY, packaging, version managers) | Three-OS CI and smoke tests from A-01; toolchain doctor |
| Few Windows testers | CI plus scripted Windows VM smoke tests (§2.4) |
| Build contention | MX-05 queueing; Mix lock detection |
| Runtime introspection degrades the target | Erlang helper, explicit limits (§8.8.2), local only, overhead measured |
| State/log payloads expose secrets | Payloads off by default, explicit reveal, truncation, retention controls, no production attach |
| Helper/formatter protocol drifts across versions | Handshake, versioned schemas, per-cell fixtures |
| Feature creep across Phoenix/Ecto/Oban/Erlang | Framework adapters after the core; no support claims without fixtures |
| Too much complexity visible | Edit-first workspace, contextual controls, progressive disclosure |
| Editor work crowds out differentiation | W1/W2/W12 slices and external feedback before W3–W11 |
| Licensing and distribution obligations | Third-party review before packaging; product licensing deferred (D2) |

### Anti-goals

- Re-implement Mix, Hex, OTP, Git, a terminal emulator or a general language server for their own sake.
- Make static analysis sound or pretend dynamic code has exhaustive static navigation.
- Ship a visual programming language or replace ordinary source code.
- Capture every BEAM message, promise deterministic replay, or treat production instrumentation as safe because it only reads.
- Build another general-purpose extension ecosystem.
- Depend on AI to explain what compiler and runtime evidence can show directly. Any later AI assistance consumes labeled evidence and is opt-in.

---

## 13. Decisions and roadmap

### 13.0 Decision authority (founder instruction, 18 December 2026)

- **The lead agent (Claude) has authority to make decisions** about this project without the founder's input, including those this spec or `tickets.md` assigns to the founder.
- **Research before deciding.** Before making a decision, research the tradeoffs and document them in a decision record (`docs/adr/`): the alternatives considered, how each one scores against the priorities below, what was chosen, and why. A decision without a record is not a decision.
- **Priorities, in order:** 1. **performance**, 2. **developer experience** (for the people building Iridis and for its users), 3. **UI polish**. When they conflict, the higher one wins unless the record explains why not.
- **Founder override.** The founder can overrule any decision and ask for a specific ticket to be changed. An overruled decision's record is marked *superseded*, with the founder's reason, and the work follows the new direction.
- Decisions the founder previously confirmed (D1–D7) stand unless the lead agent records a reason to reopen one; reopening follows the same rule.

### 13.1 Confirmed product decisions (revision 0.3)

**Frontend:** Svelte + CodeMirror 6 + Tauri for alpha; Rust host keeps a later native Rust GUI path open.

Confirmed by the founder on 17 December 2026. Changes require an explicit scope decision.

| ID | Decision | Confirmed choice | Consequence for alpha |
|---|---|---|---|
| D1 | Development platforms | **macOS, Linux, Windows simultaneously** | One codebase; three-OS CI, packaging and P0 validation from the first spike. |
| D2 | Distribution and licensing | **Private alpha; licensing later** | No published source or broad distribution; third-party obligations still met. |
| D3 | Breakpoint debugging | **Post-alpha** | IEx, OTP inspector, node list and ExUnit workflow first. |
| D4 | Distributed node inspection | **Observe existing connections only** | §8.8.4; explicit authorized dev sampling later. |
| D5 | Package management | **Search, docs and add in alpha** | W12 alpha; upgrade/remove, private registries and Git/path deps later. Default requirement per W12 step 5. |
| D6 | Initial distribution | **Private alpha, 5–10 Elixir developers** | Invite-only after quality gates; local-first, no mandatory telemetry. |
| D7 | Elixir compatibility | **Current stable and compatible previous versions** | Window rule in §2.4 (pending §13.3); concrete cells fixed in A-04. |

### 13.2 Engineering decisions (revision 0.4)

Each is validated by the listed ticket; a failed validation follows the §8.2 failure path.

| Decision | Validated by |
|---|---|
| Host-canonical document store, UI-originated deltas with hash check and resync | A-10, B-01 |
| tree-sitter-elixir/heex in host (ST-01); lezer-elixir in UI; custom Rust parser only if the corpus shows a need | A-02, A-09 |
| No long-lived Brain in alpha; trust-gated project probe | A-04, C-01 |
| Expert pinned, downloaded with consent, checksum-verified; ElixirLS not integrated in alpha | A-05 |
| Erlang runtime helper via `-pa`/`-s`; loopback framed channel with one-time token | A-07, B-03 |
| ExUnit formatter compiled per Elixir minor, injected via code path and `--formatter` | A-06 |
| Rust types as contract source of truth; generated TypeScript | A-10 |
| Plain-file persistence; SQLite deferred | — |
| xterm.js renderer with native PTY backend | A-03 |
| Lists and trees in alpha; graph library chosen when a graph view is scheduled | — |
| Hex default requirement follows the hex.pm snippet convention | C-05 |
| No product name commitment; branding in parallel | — |

### 13.3 For founder confirmation

None of these blocks Phase A.

1. **Toolchain window rule (§2.4)** as the concrete meaning of D7: Elixir N and N−1, each with its two newest supported OTP majors, one pinned Expert release.
2. **No long-lived Brain in alpha (§8.1).** Reintroduced when W3/W7 need it.
3. **Windows validated by CI and VM smoke tests** rather than tester coverage (§2.4).

### 13.4 Post-alpha roadmap

- **Preview 1:** harden W1/W2/W12; evaluate DAP integration based on alpha demand; Dialyzer/Credo; route explorer and HEEx navigation; focused xref; authorized remote node samples; Hex update/remove/advisories; context inspector callers and tests.
- **Preview 2:** flight recorder on a selected dev process; opt-in distributed call/task correlation; logger/telemetry correlation; test trace pilot; LiveView source annotations; bounded ETS view; graph views.
- **Preview 3+:** clause microscope, pipe flow, LiveView event/assign timeline, macro lens, Ecto workbench, architecture rules, failure lab. Prototype each independently before committing to a release.

### 13.5 First private alpha demonstration

A five-to-eight-minute workflow on a fixture and, where possible, a real app:

1. Open a Mix project; show the trust prompt, correct app/toolchain, Application browser and semantic navigation.
2. Edit a GenServer or Phoenix context, format, navigate to a caller or dependency doc.
3. Run a test from the gutter; a deliberate assertion fails.
4. Inspect the failure, diff and seed, fix the source, rerun the same test.
5. Start the local app; open its supervision tree, select a worker and inspect state.
6. Trigger a controlled dev failure, refresh, observe the replacement process and return to source.
7. In a named local dev fixture, view the node list and an observed disconnect/reconnect; unsampled peers show no metrics.
8. Search Hex, read version-specific docs, preview addition to the correct app, resolve via Mix and navigate the installed release.

Working functionality only; no animation or mocked screenshots in its place.

---

## 14. Implementation references and validation notes

Checked 17 December 2026. Revision 0.4 added the parser references and rechecked Expert's release status and `mix hex.search`. These are starting points, not feature-completeness claims; pin versions and recheck release-specific docs before implementation.

- Expert, official Elixir language server: https://github.com/expert-lsp/expert (release-candidate stage when checked).
- ElixirLS language server and DAP: https://github.com/elixir-lsp/elixir-ls (post-alpha adapter and debugger candidate).
- VS Code ElixirLS integration: https://github.com/elixir-lsp/vscode-elixir-ls (existing general-editor tooling; differentiation must go beyond repackaging it).
- tree-sitter-elixir: https://github.com/elixir-lang/tree-sitter-elixir (Rust crate `tree-sitter-elixir`).
- tree-sitter-heex: https://github.com/phoenixframework/tree-sitter-heex (Rust crate `tree-sitter-heex`).
- lezer-elixir: https://www.npmjs.com/package/lezer-elixir (derived from tree-sitter-elixir).
- Elixir Code and compiler tracers: https://hexdocs.pm/elixir/Code.html (including `Code.fetch_docs`).
- Mix formatter: https://hexdocs.pm/mix/Mix.Tasks.Format.html
- Mix tests: https://hexdocs.pm/mix/Mix.Tasks.Test.html (locations, filters, seed, formatter; verify per version).
- ExUnit: https://hexdocs.pm/ex_unit/ExUnit.html
- Mix xref: https://hexdocs.pm/mix/Mix.Tasks.Xref.html
- Mix.Project: https://hexdocs.pm/mix/Mix.Project.html (`in_project/4` for the project probe).
- Elixir Supervisor: https://hexdocs.pm/elixir/Supervisor.html
- Erlang sys: https://www.erlang.org/doc/apps/stdlib/sys.html
- Erlang trace: https://www.erlang.org/doc/apps/kernel/trace.html (session API availability is OTP-version-dependent).
- Phoenix.Component: https://hexdocs.pm/phoenix_live_view/Phoenix.Component.html
- Elixir Node: https://hexdocs.pm/elixir/Node.html
- Erlang net_kernel: https://www.erlang.org/doc/apps/kernel/net_kernel.html
- Erlang erpc: https://www.erlang.org/doc/apps/kernel/erpc.html (later authorized dev inspection only).
- Hex API specification: https://github.com/hexpm/specifications/blob/main/endpoints.md (verify schemas and rate limits).
- Hex package tasks: https://hexdocs.pm/hex/Mix.Tasks.Hex.Package.html (`mix hex.package search` for package names).
- Hex documentation search: https://hexdocs.pm/hex/Mix.Tasks.Hex.Search.html (`mix hex.search` searches docs; feature-detect per Hex version).
- Mix dependencies: https://hexdocs.pm/mix/Mix.Tasks.Deps.html, https://hexdocs.pm/mix/Mix.Tasks.Deps.Get.html, https://hexdocs.pm/mix/Mix.Tasks.Deps.Update.html
- Hex audit/outdated tools: https://hexdocs.pm/hex/api-reference.html (later opt-in lifecycle tools).

---

## 15. The north star

The IDE should start as a real daily editor with a great test and dependency workflow and a live picture of OTP and node connectivity. Eventually it should become the place an Elixir developer goes to answer questions about their system, from a single pattern to a distributed application.

Build the smallest version that earns the right to do the larger things.
