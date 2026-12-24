# 1083 — Formatting edits are checked for words and bracket balance before they apply

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch I, under spec §13.0 · **Tickets:** hardening I (EXP-04) · **Related:** ADRs 0364, 0082

## Context
The session already ties formatting edits to the version they were computed for:
- a request at an old version fails before it is sent;
- an edit while the request is in flight turns the answer into `Stale`;
- the edits are spliced into the session's own copy at that version.

That leaves one failure. The server's copy of the document has drifted from Iridis's while
the version numbers still agree, for example through a dropped notification or a bug
applying incremental changes. The server then computes edits for text that is not the
user's. Spliced into the user's text, they garble it: lines duplicated or lost, a stray
bracket. Reports against Expert and Lexical describe this (expert-lsp/expert#83, #694,
#309). Format on save writes the result to disk.

The brief asked for the result to be rechecked, for example that it still parses. The
first try compared the sorted words of the old and new texts and parsed both with
tree-sitter. On the 10k-line file in `examples/format_overhead.rs` that cost 96 ms p50 and
111 ms p95. That took `format.time` to 114 ms p95 against a budget of 16 ms (ADR 0364).

## Decision
`apply_formatting` checks the edits themselves, not the whole result. The check is in
`crates/ide-lsp/src/sanity.rs`. The text the edits remove and the text they insert must
agree on two things:
- **The same words.** The words are runs of ASCII letters, digits, `_` and non-ASCII
  characters, case folded, without sigil names. Both sides must hold the same multiset,
  compared as a count, sum and xor of per-word hashes. A formatter moves whitespace,
  brackets, commas and quotes. It never adds, drops or repeats a name, keyword, number or
  word of a string or comment. Plugins that reorder (class sorting, alias sorting) keep the
  multiset.
- **The same bracket balance** for `()`, `[]`, `{}` and `<>`. A formatter adds parentheses
  only in pairs.

If the check fails, the session does three things:
- It answers `LspError::OutOfSync` with the reason, for example "its edits change words,
  dropping `def`, `do`, `f`". The UI already treats any Expert error other than `Stale` by
  formatting with `mix format`, which works on the exact buffer.
- It logs a warning.
- If the server is ready, it sends `didClose` and then `didOpen` at the same version and
  text. That brings the server's copy back in line.

Checked against Elixir's own formatter, with Elixir 1.20.5 and 1,500 `.ex` and `.exs`
files from Expert's engine source and its dependencies. Each file was messed up in three
ways and then formatted:
- indentation stripped;
- re-wrapped at 40 columns;
- digit groups and `~c` sigils undone.

That gave 4,066 changed pairs, and the check accepted every one. Digit grouping
(`1000000` → `1_000_000`) is the one word change the formatter makes; the first version
rejected it until digit groups were joined. A garble was then simulated by doubling or
dropping the middle line of each formatted result. The check caught 6,276 of 6,720 (93 %).
The misses were lines with no word and no bracket, such as a heredoc's closing `"""`
or a lone `:/,`.

The cost now follows the size of the change. Measured on the 10k-line file, with a
2976-edit answer of 385 KB:
- the check adds about 2 ms;
- the answer decode, check and splice take 3.9 ms p95 (1.8 ms without the check);
- `format.time` is 7.3 ms p95 (5.3 ms without the check);
- a five-line change is 1.1 ms p95.

The figures were measured with the example, on a host that was busy at the time.

## Alternatives considered
- **Parse the result with tree-sitter (the brief's example).** This was too slow on large
  files, as above. It also misses lines that are duplicated or lost but still parse.
- **Parse only small files.** That leaves large files, where garbling costs the most,
  unchecked.
- **Ask the server for its copy and compare.** LSP has no such request.
- **Resend the document before every format.** That costs a full `didOpen` each time and
  only narrows the race; it does not remove it.

## Consequences
- The user gets no pop-up. The warning goes to Expert's log, and the file still comes
  back formatted, by `mix format`. A notice for a result the user still gets would only be
  noise. If `mix format` fails too, its own error is shown, as before.
- A formatter that really rewrites words fails the check. Examples are Styler's rewrites,
  `migrate: true`, and a plugin that adds or removes text. Those files are then formatted
  with `mix format`, which gives the same result through the project's own formatter. The
  only cost is the time of a `mix format` run.
- Edits that only move words between lines still pass. A drift that happens to remove and
  insert the same words in a different order is not caught. That is unlikely for a real
  drift, which moves whole lines.
- Hash collisions could let a garble through. With a 64-bit sum, xor and count, the chance
  is negligible.
- Tests:
  - `sanity::tests`;
  - `formatting_from_a_drifted_copy_is_discarded_and_the_document_resent` (fails on main,
    where the garbled text was applied);
  - the existing `formatting_applies_edits_in_utf16_and_handles_null_and_stale`, whose
    edits still pass.
