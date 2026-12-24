# 1138 — Gutter change markers treat `\r\n` and `\n` alike for a path git converts endings for, and only then

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch K2, under spec §13.0 · **Tickets:** hardening K2 (carried over from batch L, ADR 1120 "Not done") · **Related:** ADRs 0814, 1120

## Context
ADR 1120 put the diff view and staging in checkout form. The gutter's markers did not
follow. They hash each buffer row and each base line (the index or `HEAD` blob in worktree
form) and diff the hashes, with `\r` as part of a line. A file whose endings differ from
the checkout form, under a conversion, was marked as one changed hunk over every line.
Examples: an LF file under `autocrlf=true` or `eol=crlf`, or a CRLF file under
`autocrlf=input` or `text=auto`. `git diff` shows only the real changes there.

Without a conversion (`autocrlf=false` and no attributes, or `-text`), `git diff` does show
every line, and the markers must too.

The markers update incrementally on every keystroke (`LineMarkers::update` re-hashes only
the touched rows). Running gix's filter pipeline on the buffer there is not an option.

## Decision
1. **`read_base` asks git's own pipeline whether endings matter for the path.** With the
   same pipeline and index it reads the base with, it puts `a\nb\n` and `a\r\nb\r\n` in
   checkout form; when both come out the same, the path is `eol_blind`. One exception:
   with automatic conversion (detected by a text with a lone CR, which automatic
   conversion leaves alone) and an index blob that has a CR, git's "safer autocrlf" rule
   converts nothing (ADR 1120). There the path is not blind. gix applies that rule for
   `text=auto` but not for `core.autocrlf` alone, so it is checked here.
2. **`BaseLines::with_eol(bytes, eol_blind)`.** In an `eol_blind` base, a line ending in
   `\r\n` hashes as if it ended in `\n`, on both sides. A `\r` elsewhere, and a missing last
   line break, still count. Lines without a CR take the same one-shot hash as before, so
   the cost is a branch per line. A CRLF line costs a streaming hash. A `\r` at the end of a
   rope chunk is held back until the next chunk shows whether `\n` follows.
3. Reverting or staging a hunk is unchanged: it works on the diff in checkout form (ADR 1120).

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. An `eol_blind` flag per base, probed with git's pipeline** | Two tiny conversions per base read; a branch per hashed line | Markers agree with `git diff` in all 52 cells tested | No sea of markers after `mix format` on Windows | A future gix change to the safer-autocrlf rule is caught by the 52-cell test |
| B. Convert the buffer to checkout form before hashing | A pipeline run over the whole file per keystroke | Exact | — | Breaks the incremental update and the hot path budget |
| C. Always ignore `\r` | — | Wrong without a conversion: an LF→CRLF rewrite would show nothing, while `git diff` and the commit show every line | Misleading | — |
| D. Leave it (main) | — | 16 of 52 cells wrong | Every line marked | — |

## Tests
- `crates/ide-git/tests/writes.rs::gutter_markers_agree_with_git_diff_under_every_eol_setting`.
  It covers `core.autocrlf` false, true or input × no attribute, `* text=auto`, `*.ex eol=crlf`
  or `*.ex -text` × LF or CRLF committed × the file on disk in those endings or flipped. It
  adds the two "CRLF committed before the setting" repositories, flipped and not. The
  markers' added and removed counts must equal `git diff --numstat`. On main, 16 of 52
  cells failed, each with "markers +30 -30 in 1 hunks, git diff +2 -2".
- `crates/ide-git/src/lines.rs::eol_blind_hashes`: bytes and rope hashes agree, across chunks.
