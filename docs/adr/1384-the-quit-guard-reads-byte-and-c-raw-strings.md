# 1384 — The quit guard reads byte and C raw strings

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AK, under spec §13.0 · **Tickets:** hardening AK (independent review of batch AI, finding 4) · **Amends:** ADR 1367 · **Related:** ADR 1334

## Context
The quit guard (ADRs 1334, 1367) blanks comments and literals in ide-ui's sources before it
counts calls to GPUI's quit, so only `system_end::quit` ends Iridis. Its stripper took a raw
string only after an `r` that no identifier character precedes. In `br"…"` and `br#"…"#`
(byte raw strings) and `cr"…"` (C raw strings) the `r` follows `b` or `c`, so the stripper
read the literal as an ordinary string, where `\` escapes: `br"\"` (one backslash, a valid
literal) then hid every character after it up to the next quote, code included. A
`cx.quit()` there was not seen.

Verified on main (e655727): main's `code_only` blanked `cx.quit()` after `br"\"`,
`br#"x\"#` and `cr"\"` (a standalone copy of it printed `let s = br` followed by blanks);
the new assertions in `system_end::tests::the_quit_guard_sees_every_spelling` fail with it
(0 quits found, 1 expected). **Verdict: confirmed** (test-only; no such literal is in ide-ui
today).

## Decision
A raw string starts at an `r` that follows no identifier character, **or** follows a `b` or
`c` that itself follows none, when `#`s and a `"` come next. Inside it a `\` is no escape;
it ends at `"` and as many `#`s. `b"…"` byte strings stay ordinary strings (escapes apply).
A name such as `br` or `abr` is code.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Recognise the `b`/`c` prefixes in the stripper (chosen)** | Test-only | Small, local | — | — |
| B. Parse with `syn` | Test-only | A full parser for one guard; `syn` is not a dev-dependency of ide-ui | — | A new dependency |
| C. Forbid byte raw strings in ide-ui | — | A rule to remember | — | — |

## Tests
`system_end::tests::the_quit_guard_sees_every_spelling`: `br"\"; cx.quit();`,
`br#"x\"#; cx.quit();` and `cr"\"; cx.quit();` find one quit (main: none); `br"cx.quit()"` and
`b"cx.quit()"` none; `let br = 1; cx.quit();` and `let abr = r"x"; cx.quit();` one each.
