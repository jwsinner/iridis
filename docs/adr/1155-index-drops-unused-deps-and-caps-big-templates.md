# 1155 — The index skips dependencies the project no longer uses; pathological source is tested; templates over 64 KiB keep the sigil's colouring; search says what it skipped

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch N, under spec §13.0 · **Tickets:** hardening N (IEX-04, IEX-05, IEX-07, JB-33, JB-34, VSC-20) · **Related:** ADRs 0330, 0711, 1114

## Context
- **IEX-04.** A dependency removed from `mix.exs` stays in `deps/` until `mix deps.clean
  --unused`. The index walked every folder in `deps/`, so the removed library's modules were
  still offered in completion and Go to Symbol. On main the test found
  `["A", "App", "App.MixProject", "B", "C", …]` with `C` removed.
- **IEX-07.** Deep nesting, huge literals, unterminated strings and heredocs, NUL bytes and
  random text had no test. A lexer, parser or extractor that recursed per level or
  backtracked would hang or overflow the stack.
- **IEX-05.** Large `~H` templates: the HEEx layer is reparsed whole when the file changes.
  Release build, per keystroke at the template's end: 1,000 lines 3.3 ms; 10,000 lines
  35 ms; 50,000 lines 199 ms. Its first highlight took 2.6 / 31.8 / 162 ms.
- **VSC-20.** Search skipped UTF-16 files as binary and files it could not read without a
  word, so a search could look complete when it was not.

## Decision
- `ide_index::deps_in_use(root)` collects the literal deps of the root's and `apps/*`'s
  `mix.exs`. It follows `mix.lock` entries' own dependencies for Hex packages, and reads
  `deps/<app>/mix.exs` for git and path ones. The walk skips folders in `deps/` that are not
  in that set. When anything is not known for sure, it returns `None` and every folder is
  indexed as before. That covers deps computed by code, an unlocked name that is not an
  umbrella sibling, and a `rebar.config` dependency.
- Pathological inputs get fixed-seed tests on a 512 KiB stack thread, with time budgets (15×
  in debug builds). No change was needed: every case is linear.
- `HEEX_MAX_BYTES` = 64 KiB. A bigger template keeps the Elixir layer's string colouring and
  costs no template parse: at 10,000 lines, 3.2 ms per keystroke instead of 35 ms. What is
  left is the Elixir layer re-lexing the one sigil token, which is linear. 64 KiB is about
  1,600 lines of markup, 5 ms per keystroke at a load of 30.
- The search status line adds "· N binary or UTF-16 files skipped", "· N files over the size
  limit skipped" and "· N files could not be read".

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Static deps from `mix.exs` and the lock, all deps when unsure** | Fewer files indexed | Completion stops offering removed libraries | — | A dep used only by a `deps/<x>` that is not locked keeps all (safe side) |
| B. Run `mix deps` to ask | A BEAM per open | Exact | — | Runs code in untrusted projects (G9) |
| C. Index everything (main) | — | Wrong suggestions | — | — |

| Templates | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. A 64 KiB cap** | Bounded per keystroke | Huge templates lose tag colours | String colour, as before HEEx support | — |
| B. Incremental HEEx reparse (keep the old template text, compute the edit, `tree.edit`) | Per keystroke ≈ the edit's size | Full colours at any size | Best | New code in a hot path during the hardening window. Proposed for after it |
| C. Highlight on a background thread | Off the UI thread | Colours lag | Flicker | A bigger change |

## Consequences
- **Tests:** `ide-index/tests/deps_in_use.rs` (2 tests); `ide-index/tests/pathological.rs`
  (6 tests: `deep_nesting_stays_on_a_small_stack`, `huge_literals_are_linear`,
  `unterminated_strings_at_the_top_of_a_large_file`, `nul_and_control_bytes`,
  `seeded_random_text`, `large_heex_templates_highlight_in_linear_time`);
  `ide-search/tests/search.rs::utf16_deleted_and_very_long_paths_are_counted_or_found`;
  `search_panel::tests::the_status_line_counts_files_left_out`.
- **JB-33** stays Covered by `depcache.rs::corrupt_or_partial_entries_are_discarded_and_rewritten`
  and `warm_open.rs::damaged_or_foreign_files_are_not_trusted`. **JB-34** stays Covered by
  `ide-search/tests/search.rs`.
- **Not done:** incremental HEEx reparse (option B). A UTF-16 search would need decoding
  and offset mapping; the files are counted, not searched.
