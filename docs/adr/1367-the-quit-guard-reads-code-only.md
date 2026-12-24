# 1367 — The quit guard reads code only, and finds every quit on a line

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch AI, under spec §13.0 · **Tickets:** hardening AI (independent review of batch AF, finding 5c) · **Amends:** ADR 1334 (decision 1) · **Related:** ADR 1300

## Context
ADR 1300 marks every quit Iridis starts; a unit test fails on any other quit in `ide-ui`'s
sources (`system_end::tests::every_quit_goes_through_system_end`). ADR 1334's matcher cut
each line at the first `//`, removed whitespace and looked for `.quit()` and `App::quit`.
The review found spellings it missed and text it flagged wrongly. Main's matcher (3fee10b),
run on them:

| Spelling | Main | Should be |
|---|---|---|
| `cx.open_url("https://example.com"); cx.quit();` (the URL's `//` cut the line) | 0 | 1 |
| `use gpui_kit::App as A; let f = A::quit;` | 0 | 1 |
| `cx.update(<App>::quit);` | 0 | 1 |
| `/* cx.quit() */` | 1 | 0 |
| `"press q to cx.quit()"` | 1 | 0 |
| `self.terminal.quit();` | 1 | 0 |

**Verdict: confirmed.** Nothing in `ide-ui` quits another way today: the new guard finds
nothing either.

## Decision
1. **Code only:** line comments, nested block comments, string, raw string and character
   literals are blanked first (newlines kept, so line numbers stay right; lifetimes are told
   from character literals).
2. **Every match counts:** `.quit(` on any receiver, and `::quit` after any path that is not
   `system_end` (an alias's `A::quit`, `<App>::quit`, `gpui_kit::App::quit`), not followed by
   an identifier character (`quit_app` is not a quit).
3. **Receivers known not to be GPUI's** are allowed by name (`NOT_APP`: `terminal`); none
   is used in `ide-ui` today.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A small lexer that blanks comments and literals (chosen)** | Test only | Every spelling above is right | — | A quit through a macro or a function pointer named otherwise is still missed |
| B. Parse with `syn` and resolve paths | — | Exact, aliases included | — | A new dev-dependency for one test |
| C. Keep ADR 1334's matcher | — | Misses three spellings | — | A quit that keeps dirty text as at a system end |

## Tests
- `system_end::tests::the_quit_guard_sees_every_spelling` (ADR 1334's cases and the table's,
  plus a quote in a char, lifetimes, an escaped quote, a raw string, a definition).
- `system_end::tests::every_quit_goes_through_system_end` passes on the branch.
