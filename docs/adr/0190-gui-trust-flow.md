# 0190 — GUI trust flow: store opened before the UI, nothing resolved without a folder, banner + status item, revoke, Expert download consent

**Status:** accepted  
**Superseded in part:** the banner prompt is replaced by a modal dialog ([ADR 0455](0455-trust-prompt-as-a-modal-dialog.md), founder decision, 2026-12-18); the trust model is unchanged.  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the C-01 GUI lane, under spec §13.0 (lead agent reviews) · **Tickets:** C-01 (GUI part), G9

## Context
ADR 0131 made "untrusted runs nothing" true in the core crates, but the GUI still ran
`elixir -e` from the status bar whenever a folder opened (`toolchain::probe_elixir`, A-04),
and its only trust was the perf-only `IRIDIS_TRUST_FOR_PERF` switch. ADR 0135 and
`crates/ide-mix/README.md` §GUI integration specify the banner, status item, Application view
states and revoke flow; this ADR records how the GUI implements them and the choices those
documents left open. Priorities: performance (nothing may delay `ttw.s1`), developer
experience, UI polish.

## Research
- **Startup cost.** `TrustStore::open` is one read and `serde_json` parse of a few hundred
  bytes, and `get` is a canonicalize (a few syscalls) plus a scan: tens of microseconds. Done
  in `main()` before `gpui_kit::application()`, beside the existing session read.
- **Writes.** `trust`/`revoke` re-read the file and write it atomically with `fsync` (file
  and directory). On Linux ext4 that is a few milliseconds; on Windows `FlushFileBuffers` can
  take tens of milliseconds. Over one frame, so it can't run on the UI thread.
- **What a "no project" probe touches.** `Trust::NoProject` resolution runs the user's
  `elixir` in the IDE's working directory. When the IDE is started from a terminal inside a
  project (`cd proj && iridis` with an empty session), a mise or asdf shim reads that
  directory's `.tool-versions` or `mise.toml`, so an untrusted project's version-manager
  configuration would run. The welcome screen gains little from showing a version.
- **Expert download.** Spec §9.2: "Downloads and update checks are explicit." ADR 0081:
  without `DownloadConsent::Given` a missing Expert fails with
  `Failure::Provision(ConsentRequired { version, url })`, and the session can be restarted
  with consent (`Session::grant_download_consent`). Before this change every trusted session
  passed `Given`, which was acceptable only because only perf runs were trusted.
- **Icons.** gpui-kit's default asset bundle (`gpui_kit::assets::Assets`, 107 icons) has no
  shield icon. The full Lucide catalog (`AllAssets`) embeds about 1,600 SVGs.
- **Revoking.** `Revocation::to_stop(&audit)` lists running jobs recorded under the grant or
  with a working directory inside the root. Expert is spawned through the token by ide-lsp,
  so it is listed, and the GUI holds its `Session`. Toolchain resolution, the project probe
  and the formatter compile are short, bounded by timeouts, and their handles live inside
  ide-mix or ide-exunit.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Store opened in `main()`; `Arc<Mutex<Store>>`; lookups on the UI thread, writes on the background executor** | Trusted folders start the pipeline during UI init (as before); no fsync on the UI thread | One owner, one lock; testable without a window | Clicks stay responsive | The lock is never held across an await |
| `Rc<RefCell<Store>>`, writes on the UI thread | Same startup | Simpler | A 10–50 ms stall on Windows per click | — |
| Store opened by the workspace after the window | Trusted pipeline starts ~UI init (~90 ms) later | — | — | `ttw.s3`/`s4` regress |

| No folder open | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Resolve nothing; the status bar shows no toolchain until a folder opens** | Nothing spawned at startup | No special case | Welcome screen has no version line | — |
| Keep the `NoProject` probe (ADR 0131's escape hatch) | One `elixir -e` (~150 ms CPU) | — | Version shown on the welcome screen | Runs an untrusted project's version manager when started inside it (see Research) |

| Expert download | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Consent prompt on `ConsentRequired` ("Download Expert <version>?" with the URL), `Given` only for the perf store** | No change once cached | One click once per machine | Explicit, explains what Expert is for | — |
| Trusting implies consent | Saves one click | — | — | Violates §9.2 "downloads are explicit" |

| Trust-state icons | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Default-bundle `TriangleAlert` (restricted, warning colour) and `CircleCheck` (trusted)** | No asset growth | Nothing to maintain | Clear, if not the conventional shield | — |
| Switch to `AllAssets` for `ShieldAlert`/`ShieldCheck` | +~0.7 MB embedded | One line | Conventional shield | Larger binary for two icons |
| Own asset source with two extra SVGs | Small | A second asset source | Shield | Copied SVGs to track |

## Decision
- `crate::trust::Store` wraps `TrustStore`: `open(startup_root)` (the app-data `trust.json`;
  with `IRIDIS_DATA_DIR`, inside it), `get`, `trust`, `revoke`, `preview_revoke`, `reload`,
  `records`, `record_for`, `reset`. A damaged or newer file is never written: every folder
  is untrusted, trusting is refused with the reason, and a startup dialog offers **Reset**
  (`TrustStore::recover`, which moves the file aside). The workspace holds it as
  `trust::Shared`.
- **G9 in the GUI:** `main()` asks the store about the startup folder. Only a
  `TrustedProject` starts `services::Pipeline` (resolve, ExUnit formatter, Expert):
  `Pipeline::start(token, consent)` cannot be called without one. An untrusted folder gets
  `services::static_toolchain` (`Request::untrusted`: `PATH` lookup and declarations), shown
  as "Elixir 1.20.5 · OTP 29.2 (not verified)". With no folder open, nothing is resolved.
  `crates/ide-ui/src/g9.rs` drives the open path with tripwires and checks the audit log and
  the process table.
- **Perf runs:** `IRIDIS_TRUST_FOR_PERF=1` makes the store an in-memory one, never the
  user's store. (A throwaway file in the temp directory was tried first: its `trust` write
  fsyncs on the main thread before the toolchain thread starts, which put 4–45 ms on
  `ttw.s1.warm` and the IDE part of `ttw.s3`/`s4` that a user's trusted folder never pays;
  see `docs/perf/c-01-gui.md`.) The startup folder is trusted in it through
  `Store::trust`, the call the banner's button makes. Expert download consent is given only
  in this mode. This replaces `services::perf_trust`.
- **Prompt:** the non-modal banner of ADR 0135, with the wording of
  `crates/ide-mix/README.md` §2. It shows the canonical root and sets code spans with
  `StyledText` highlights. The buttons are **Trust folder**, **Keep restricted** (hides the
  banner for this folder and session) and **What is restricted mode?** (expands the §9.2
  table). The status-bar item reads "Restricted", "Trusted" or "Trusted (via `<ancestor>`)".
  Clicked, it re-shows the banner (restricted) or opens a details dialog with **Revoke
  Trust** (trusted). Palette commands: **Trust This Folder**, **Revoke Trust for This
  Folder**, **Manage Trusted Folders…** (every root, "trusted since `<date>`", Revoke).
- **Trusting** writes the store off the UI thread, then `ProjectServices::open(root,
  Some(token))` starts the pipeline. **Revoking** asks first when `to_stop` is non-empty
  ("This stops N running processes for this project…"). The store write kills every token,
  so nothing new can start. The session's Expert is then stopped off the UI thread and the
  services reopen untrusted (static toolchain, banner back). When the window gains focus the
  store is re-read on the background executor: revocations from another window are handled
  like a revoke, with a notice, and a root trusted elsewhere switches to the trusted flow.
- **Expert download:** as in the bold row.

## Reasoning
Performance: the trust lookup costs microseconds before the UI, so a trusted folder's
toolchain work still overlaps UI init, and an untrusted one starts nothing: about 150 ms of
CPU and a process less than the old status-bar probe. Store writes never block a frame.
Developer experience: the rule lives in types (`Pipeline::start` takes the token). The
perf path goes through the same `Store::trust` as a click, so perf runs exercise the real
code. The G9 test needs no window. UI polish: one calm banner that names exactly what can
execute, trust state always in the status bar, revocation confirmed only when something
would stop, and an explicit download prompt.

Deviations: from ADR 0131, the GUI no longer uses the `NoProject` status-bar probe (reason
in Research). From ADR 0135, the status item uses warning and check icons instead of a
shield (asset bundle), and "Keep restricted" lasts for the folder and session, as specified.

## Consequences
- The Windows demo opens `sample_project` restricted. The README tells users to click
  **Trust folder** to see the toolchain verified and Expert start.
- Gaps, handed to the owners: (1) the project probe, toolchain resolution and the formatter
  compile run inside ide-mix and ide-exunit, so the GUI holds no handle and can't stop them
  on revoke. They are short and timeout-bounded, and can start nothing new once revoked.
  Request for ide-mix: a cancel handle for `probe::run`. (2) A trusted-folders section in
  settings waits for B-07; the dialog stands in.
- Disabled-command tooltips ("Trust this folder to run project code") come with the first
  executing commands in the palette (C-05/C-06). Today no palette command runs project code.

## How to overrule
Modal prompt: show the banner's text in `window.open_dialog` on the first open of an
untrusted root (`workspace_trust.rs`). Status-bar probe without a folder: call
`ide_mix::toolchain::probe_elixir_with(&services::supervisor(), …)` from `Workspace::new`
when `startup.folder` is `None`. Implicit Expert consent: return `DownloadConsent::Given`
from `trust::expert_consent`.
