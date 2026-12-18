# 0240 — Expert always starts with UTF-8 file names: `ELIXIR_ERL_OPTIONS=+fnu`, and on Unix a UTF-8 `LC_CTYPE` (or `LC_ALL`) when the inherited one is not

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for C-04, under spec §13.0 (lead agent reviews) · **Tickets:** C-04 (part 8)

## Context
A-13 finding 5 and ADR 0112: in an environment without a UTF-8 locale (containers, `LANG=C`
services, some CI images), `elixir` prints a warning that the VM's native file-name
encoding is latin1. Expert 0.2.6 reads the project runtime's version output to find
Elixir/OTP, cannot parse the extra line, and never starts the project's engine. Expert
initializes, but definitions, hover, completion and diagnostics never answer. The perf
harness worked around it in its own environment, but the IDE must not depend on the
user's locale.

## Research
- The warning comes from `elixir`'s launcher when `erl +fnl` (latin1) is in effect, which
  the VM chooses from `LC_ALL` → `LC_CTYPE` → `LANG` on Unix. `+fnu` (UTF-8 file names) can
  be passed through `ELIXIR_ERL_OPTIONS`, which `elixir` appends to `erl`'s arguments, so it
  reaches every `elixir`/`mix` Expert starts (its engine node and the build).
- Without `+fn…`, setting a UTF-8 `LC_CTYPE` is enough on Linux and macOS. `C.UTF-8` exists
  on every glibc/musl distribution we target (the run image has only `C`, `C.utf8` and
  `POSIX`); macOS has no `C.UTF-8` but always has `en_US.UTF-8`. Windows uses UTF-16 file
  names and has no such switch.
- `LC_ALL`, when set, overrides `LC_CTYPE`. Setting `LC_ALL` ourselves would also change
  messages and collation, so it is set only when the inherited `LC_ALL` is what selects
  the non-UTF-8 ctype.
- **Measured** with the real Expert 0.2.6 (`crates/ide-lsp/tests/expert.rs`,
  `non_utf8_locale`, `LC_ALL=C LC_CTYPE=C LANG=C` in the toolchain environment): with the
  fix, the first definition answered **2.885 s** after start. With the fix disabled
  (negative control), the test failed after **60.5 s**: the definition never answered.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `+fnu` in `ELIXIR_ERL_OPTIONS` (appended, unless a `+fn…` flag is already there) plus a UTF-8 ctype on Unix when the effective one is not** | Nothing measurable (two env vars) | Applies wherever Expert is launched (`ExpertLauncher`), unit-tested rules, one real-Expert test | Language features work in any locale | Changes `LC_CTYPE` of Expert's process tree only |
| B. Only `+fnu` | Same | Same | Same | `elixir` may still warn from other locale checks on some systems |
| C. Document "use a UTF-8 locale" | — | Every user hits it once | Broken features, no error shown | Silent failure |
| D. Patch or fork Expert's version parsing | — | A fork to maintain | Same as A | Upstream change |

## Decision
Option A, in `ide_lsp::launch::utf8_env` (called by `ExpertLauncher::launch`, after the
toolchain environment is applied, so the toolchain's own variables are what is inspected).
Only Expert's process tree is affected; nothing in the IDE process changes. An existing
`+fnl`/`+fna` in `ELIXIR_ERL_OPTIONS` is respected: the user asked for it.

## Consequences
- Tests: three unit tests for the rules (`locale_tests`), and `non_utf8_locale` with the
  real Expert (run with `IRIDIS_EXPERT_TESTS=1`).
- ADR 0112's harness workaround is no longer needed for Expert. It stays for the
  harness's own `elixir` calls.
- No deviation from earlier ADRs. No outside implementation followed.
