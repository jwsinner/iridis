# 0414 — Run configurations: per project in app data, secret values never written, asked once per session

**Status:** accepted
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-06, under spec §13.0 · **Tickets:** C-06 (MX-04; spec §9.2 "no secrets in saved run configs")

## Context
MX-04 asks for named run configurations: a Mix task, `iex -S mix`, or a custom program,
with environment and working directory. Projects need secrets in the environment (API
tokens, database URLs with passwords). §9.2: no secrets in saved run configs; if secret
persistence is ever offered it uses OS secret storage; environment values are masked.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. TOML per project in the app-data directory (`run-configs/<hash of root>.toml`, atomic write); each variable is plain (saved) or secret (name saved, value never); secret values asked for in a masked prompt the first time a run needs them, kept in memory (`SessionSecrets`, no `Debug` of values) until the folder closes or Iridis quits** | Load once, off the UI thread | Nothing in the repository to leak or commit; names that look like credentials (`*TOKEN*`, `*SECRET*`, `*PASSWORD*`, `*_KEY`, `scheme://user:pass@`) start as secret | One prompt per session per configuration | Re-entering values after restart (keychain later) |
| B. `.iridis/run.toml` in the project | Same | Shareable with the team | — | Secrets one `git add` away from a commit |
| C. OS keychain now | Same | No re-entry | — | Three keychain APIs (macOS Keychain, Windows Credential Manager, Secret Service) and their prompts; later, behind the same `SessionSecrets` interface |
| D. Read `.env` files | — | Familiar to some | — | Reads a secrets file on behalf of project code; not §9.2's model |

## Decision
Option A (`ide_mix::run_config`). The loader drops any value written next to
`secret = true` (a hand-edited file cannot smuggle one in). The file records the project
root and refuses a file for another root. Running needs trust (`command_spec` checks the
token) and goes through the job queue: Mix tasks hold the build root until exit, IEx and
servers until boot (`BootWatch`: the IEx prompt, or the first non-compiler line).
Custom programs are looked up on the toolchain's PATH, without a shell.

## Consequences
- Tests: `secrets_are_never_written` (and the round-trip, hand-edited and other-root
  cases) in `ide-mix`; the G4 gated test runs an IEx configuration with a secret through a
  PTY and checks the value reaches the VM while the saved file has none.
- Deferred: OS keychain storage (opt-in), sharing configurations through the project.
