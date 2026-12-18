# 0135 — Trust prompt as a non-modal banner; Application view states provisional → probed → file mode; revoke flow

**Status:** accepted (UI part to be implemented by the lead agent's C-01/C-03 UI work)  
**Superseded in part:** the banner prompt is replaced by a modal dialog ([ADR 0455](0455-trust-prompt-as-a-modal-dialog.md), founder decision, 2026-12-18); the trust model is unchanged.  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-01/C-02, under spec §13.0 (lead agent reviews) · **Tickets:** C-01 (UI part), C-03

## Context
C-01 needs a trust flow in the GUI; C-02 gives the Application view two sources of truth
(files, then Mix). Spec §9.2: the prompt explains that `mix.exs`, config files, formatter
plugins, version-manager configuration and macros can execute code; revoking stops the
project's owned processes. G1: files editable immediately, trust state clear. Law 4 and
§1.3: fact origins are labeled where they affect trust in the information. This agent may
not edit `crates/ide-ui` (another agent is changing it), so the contract is written down
for the lead agent; the full text is in `crates/ide-mix/README.md` §GUI integration.

## Research
- VS Code: modal "Do you trust the authors?" on first open, then a "Restricted Mode"
  banner and status-bar item; users widely report the modal as an interruption and click
  through it. JetBrains: a modal "Trust and open project?" before the project opens
  (blocks everything until answered).
- Iridis can do everything useful before trust (editing, ST-01, provisional view), so a
  blocking question buys nothing and delays `ttw.s1`.
- Probe ≈ 0.3 s: a spinner that appears at once would flash on every probe.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Non-modal banner + status-bar trust item; never blocks editing; banner text per §9.2; trust state always visible** | `ttw.s1` unaffected (no dialog before the window) | One click to trust when the user is ready | Calm, explicit, informative | A user may never trust and wonder why tests do not run: every disabled command explains why |
| Modal dialog on open (VS Code, JetBrains) | Delays first paint/interaction | Forces a decision before the user has looked at the code | Interruptive; trains click-through | Click-through defeats the warning |
| Silent restricted mode, trust only via settings | Same as banner | Hard to discover | Unclear state (fails G1 "trust state clear") | — |

| Application view while probing | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Show provisional at once, swap in the probed model in place (expansion kept), spinner only after 150 ms, failures keep provisional apps with an error row** | Nothing waits on the probe | One model type to render | No flash, no collapse, honest labels | — |
| Empty view until probed | Blank for ≈ 0.3 s (and forever when untrusted) | — | Jumpy | Fails MX-01 for untrusted projects |

## Decision
As in the bold rows, specified in `crates/ide-mix/README.md` §GUI integration:
opening (no spawn before trust; replace the status bar's `probe_elixir` call with a
static `resolve(Request::untrusted(root))`), the banner text and placement, the five
Application view states with their labels, the revoke entry points, confirmation (count
from `TrustStore::preview_revoke(..).to_stop(&audit)`), stopping through the held
`OwnedProcess`/`Session` handles, and `reload()` on focus for revocations made in another
window.

## Reasoning
Performance: no dialog before the first frame; nothing in the UI waits for the probe.
Developer experience: the user decides with the code in front of them; disabled actions
say how to enable them. UI polish: one calm banner, origin labels that match what the
data is, no flicker on transitions.

## Consequences
Lead agent: schedule the UI part of C-01 (banner, status-bar item, revoke command,
settings list) and fold the view states into C-03. Until then the demo GUI runs
`elixir -e` on open (a G9 gap noted in ADR 0131).

## How to overrule
Prefer a modal: show the same text in a dialog on first open of an untrusted root; the
`ide-mix` API is unchanged.
