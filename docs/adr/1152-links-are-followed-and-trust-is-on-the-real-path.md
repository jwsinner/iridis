# 1152 — Links: a kept link's target outside the project is watched, linked folders load, and trust is decided on the real path

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (ZED-25, JB-19, VSC-24, JB-32) · **Related:** ADRs 0130, 0301

## Context
- **ZED-25.** A project file that is a link to a file outside the project (dotfiles, a shared
  config) was watched at the link's folder only. A change to the target reported nothing, so
  the open editor kept old text.
- **JB-19.** A linked folder was listed but, on Linux, loading it opened the link with
  `O_NOFOLLOW` and failed: "loading the link did not walk it".
- **VSC-24, JB-32.** `TrustStore` canonicalised a path only when it existed. A path that did
  not exist yet below a link out of the trusted folder (`trusted/vendor/sub`, with `vendor`
  a link to an untrusted folder) was checked lexically and was trusted.

## Decision
- When a file is kept (open in an editor) and its canonical target lies outside the
  canonical root, the service watches the target too. A change there is reported as
  `Modified(<the link's path>)`, and the watch is armed again after a rename-based save.
- A folder entry that is a link is opened with `open_follow`, so it loads like any folder.
  The walk still never follows links on its own (no cycles).
- `canonical_or_lexical` canonicalises the deepest part of the path that exists and then
  applies the rest. `..` pops a component. So a link anywhere along the path decides trust
  by its real target.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Watch kept links' targets; follow a link only when asked; canonical prefix for trust** | One watch per open linked file | Linked configs and folders behave like local ones | — | None found |
| B. Follow every link during the walk | Can walk huge or cyclic trees | — | — | Cycles; walks outside the project |
| C. Refuse links | — | Breaks dotfile setups and monorepos | — | — |

## Consequences
- **Tests:** `ide-fs/tests/edges.rs::a_kept_link_to_a_file_outside_reports_its_changes` and
  `a_symlinked_folder_is_listed_loads_on_request_and_is_watched`;
  `ide-mix/src/trust/tests.rs::links_never_carry_trust_across_folders`.
- **On main:** "change 1 of the real file was not reported for the link"; "loading the link
  did not walk it"; `!s.is_trusted(&trusted.join("vendor/sub"))` failed.
