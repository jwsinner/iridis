# 1236 — The privacy scan matches a Windows user name only where it names the account, and finds the home folder in URIs, Git Bash paths and its 8.3 name

**Status:** accepted. Amends ADRs 1211, 1234 and 1235 (the scan they share). Amended 2026-12-24 by the lead after the review of WX-02: a Windows home is also searched with doubled backslashes (JSON, LSP captures, Rust `{:?}`), and every home also in the URI spelling of the `url` crate and Elixir's `URI.encode`, which leave `'()!$&*+,;=@` unencoded.
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket WX-02, under spec §13.0 · **Tickets:** WX-02 · **Related:** ADRs 1211, 1234, 1235

## Context
`linux::private_traces` is the scan behind `cargo xtask check-private` (every batch runs
it; there a trace is an error) and the binary checks of `demo linux`, `demo windows`,
`demo check` and `demo macos`. A reviewer found that a Windows home turned on case folding
for the user name as well as for the path. The user name is then searched as a whole word
without case, and on Windows it is a display name. With a Windows identity for `Mark`
(`HOME='C:\Users\<name>' USER=<name>`) on this repository, `check-private` on main reports 417 traces (`E20: Mark not set`, Vim
marks). `Will` gives 171, `Rust` 357 and `Grace` 75. A Windows contributor with one of
these names could not pass the check. The scan also missed forms of the profile that
Windows tools write: `file:///c%3A/Users/First%20Last/…` (VS Code and LSP URIs), Git Bash's
`/c/Users/…`, and the 8.3 short name (`C:\Users\FIRSTL~1`, in `TEMP` and in old tools'
output).

## Research
- **Where a Windows user name appears without its profile path:** `whoami` gives
  `desktop-1\alice` (lower case, after `\`). Git Bash's prompt is `Alice@DESKTOP-1 MINGW64 ~`
  (before `@` and a machine name). Paths on other drives look like `D:\Alice\…`. Captures
  of PowerShell and cmd show the profile path itself.
- **Where a Unix login appears:** the old htop capture (`git show
  9061386:crates/ide-term/tests/captures/htop.bin`) holds the login 5 times, in the USER
  column between spaces, and the home folder 0 times. So on Unix the bare word is the only
  way to find it. Unix logins are lower case and usually not words. A login that is a
  word (`mark`: 297 traces here) still collides; see Consequences.
- **E-mail addresses** (`test@example.invalid`, 7 hits for a user `Test`) look like
  `name@`. A Git Bash host name has no `.`, and an e-mail domain does.
- **8.3 names:** `GetShortPathNameW` (kernel32) gives the short form, or the same path when
  8.3 names are off for the volume. It fails for a path that doesn't exist. No crate is
  needed: one `extern "system"` declaration, Windows only.
- **Speed:** the scan reads 2,566 tracked files (74 MB). Searching each form as its own
  pass, ten needles on Windows, took the debug-built xtask 7.5–8.4 s. A single pass with a
  table of the needles' first bytes takes 1.7–1.8 s (main: 3.8–4.7 s). On Unix it takes
  0.48–0.50 s (main: 1.5–1.8 s). Measured paired and alternating at load 5.6–6.6 on this
  machine.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Fold case for the home folder only. On Windows, the user name counts only after `\` or before `@` and a host name. Unix keeps the exact-case whole word. Add the URI, Git Bash and 8.3 forms. One pass for all needles** | 2–3x faster than main | No false hits for the names tried; a hit tells you how to check the home folder alone | — | A Windows name written bare in a test or doc is missed |
| B. Keep folding, but compare the user name with its case on Windows | Same as main | `Mark not set` still hits for `Mark` | — | Still blocks common names |
| C. Leave the user name out on Windows | Fastest | No false hits | — | Misses `whoami` and Git Bash prompts in captures |
| D. Allow-list words per user | Same | Each contributor edits a list in a public repo | — | The list itself names them |

## Decision
Option A, in `xtask/src/demo/linux.rs`.
- `Identity` holds the home forms, the user name and whether the home is a Windows
  path. `build_identity()` reads the environment, as before, and on Windows adds the 8.3
  name (`short_path`, `GetShortPathNameW`). Every caller passes the `Identity`.
- **Home forms:** as given. A Windows home is also searched with `/`, percent-encoded
  (`C:/Users/First%20Last`), with the drive's colon encoded (`C%3A/Users/…`) and as Git
  Bash writes it (`/c/Users/…`). Each form is also searched for the 8.3 name, without case.
  A Unix home is also searched percent-encoded when that differs. Each form is searched
  as UTF-8 and as UTF-16LE.
- **User name:** at least 4 letters and not a common account name, as before. On Unix it
  must be a whole word with its case. On Windows it must be a whole word, matched without
  case, after `\`, or before `@` and a host name (letters, digits, `-`, `_`, then no `.`).
- `find_any` finds every needle in one pass, using a table of the needles' first bytes.
- `check-private` takes `--file <path>` (repeatable) to scan given files instead of the
  tracked ones, for a capture before it is committed. A failure ends with: if the user
  name is an ordinary word, look at each hit, and run again with `USER` (`USERNAME` on
  Windows) set to `user` to check the home folder alone.

## Reasoning
1. **Performance.** `check-private` runs in every batch, and the scan runs on every demo
   binary. One pass is 2–3 times faster than main, even with the extra forms.
2. **Developer experience.** A Windows contributor named Mark, Will or Grace can pass the
   check, which on main they could not. The forms Windows tools actually write are found.
   Captures with `whoami` or a Git Bash prompt are still caught.

## Tests
`linux::tests::a_windows_user_name_that_is_a_word_counts_only_where_it_names_the_account`
(on main, `Mark` in `E20: Mark not set` and `alex` in `Alex Crichton` were 1 hit each),
`private_traces_find_a_windows_profile_in_a_uri_git_bash_and_its_short_name` (on main, the
URI gave 0 hits), `short_path_is_none_for_a_missing_folder_and_off_windows`, and the
updated `private_traces_find_a_windows_profile_in_any_case_separator_and_utf16`.
`check_private::tests::scan_names_each_trace_and_skips_missing_files`. On the real
repository, `check-private` is clean here. With a Windows identity (`HOME='C:\Users\<name>'
USER=<name>`) it is clean for Mark, alex, Will, Grace, Rust, Test, John, Emma, David, Mike,
Chris, Anna, James, Peter, Paul and Sarah. `Bob` and `jdoe` still hit, correctly: test data
holds `C:\Users\Bob` and `C:\Users\jdoe`. `check-private --file` on the old htop capture
reports its 5 places.

## Consequences
- A Unix login that is an ordinary word (`mark`, `will`) still gives false hits. The
  htop case shows that the bare word is needed on Unix. The message tells such a
  contributor how to check the home folder alone.
- A Windows user name written bare (`by Mark`) is no longer found. Its profile path still
  is.

## How to overrule
Make `names_account` in `private_traces` always true, so a Windows name counts as a bare
word again, or drop forms from `Identity::with_short_home`.
