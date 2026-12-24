# Issue mining: bugs other IDEs already had

Three research passes (2026-12-24) read the public issue trackers of other editors and Elixir tools. Each pass grouped the issues into **bug classes** that could also hit Iridis, judged Iridis's exposure from its code (and from probes on scratch copies), and proposed a test for each. Decision and method: [ADR 1100](../../adr/1100-issue-mining-from-other-ides.md).

| Catalogue | Sources | Classes | Titles scanned / read in full |
|---|---|---:|---:|
| [vscode-elixir-ls-expert.md](vscode-elixir-ls-expert.md) | microsoft/vscode, elixir-lsp/vscode-elixir-ls, elixir-lsp/elixir-ls, expert-lsp/expert | 50 (VSC, ELS, EXP) | ~1,050 / 132 |
| [zed-vscodevim.md](zed-vscodevim.md) | zed-industries/zed (issue text only, no source), vscodevim/Vim | 66 (ZED, VIM) | ~2,360 / 179 |
| [jetbrains-intellij-elixir.md](jetbrains-intellij-elixir.md) | JetBrains YouTrack (IJPL, IDEA), KronicDeth/intellij-elixir | 55 (JB, IEX) | ~1,670 / 149 |

Every summary is in the researcher's own words, with the issue linked. No code was copied from any of these projects.

## Verdicts
- **Exposed**: the code or a probe shows the bug.
- **Likely**: the design makes it probable.
- **Covered**: a named test already guards it.
- **Immune**: the design rules it out.
- **Unknown**: it can't be judged on Linux.

## What happens to the classes
Classes found by more than one pass are listed once, in the row of the batch that takes them.

| Batch | Classes | Status |
|---|---|---|
| H: file safety | VSC-01–06, VSC-08, VSC-11, VSC-14; JB-01–05, JB-08, JB-11–13, JB-15–17; ZED-02 | Done on Linux (ADRs 1070–1079, [file-safety.md](../file-safety.md)), except JB-17 (no sweep of stale temporary files); Mac and Windows checks in the demo READMEs |
| I: language server and Expert | EXP-01–07, EXP-09–11; ELS-01, ELS-02; JB-36; IEX-17 | Merged (ADRs 1080–1086) |
| J: delete to trash, with Undo (founder's request) | JB-06, VSC-19 | Merged (ADRs 1090–1093) |
| K1: the text model | ZED-01, JB-21 (reload keeps the cursor and undo); ZED-44, ZED-26; VSC-13, JB-14, VIM-05, ZED-10 (CRLF); VSC-25, JB-35, ZED-42 (encodings); VSC-07, JB-07, ZED-07, VIM-14 (long lines); ZED-14, VSC-17, VSC-26; ZED-41 | Done on Linux (ADRs 1110–1115), table below; Windows and Mac checks in the demo READMEs |
| K2: Vim mode | VIM-01–04, VIM-06–08; ZED-06 (HEEx comments) | Next |
| L: Mix, toolchain, processes and git | IEX-01, IEX-06, IEX-09, IEX-10, IEX-18; ELS-03, ELS-06–10; JB-18, JB-22–28; VSC-18 | Queued |
| Founder's Mac and Windows | VSC-09, VSC-27, JB-09, JB-20, VIM-03, VIM-04, ZED-03–05, ZED-08 and the list below | Waiting on the founder |

Each batch records, per class, the test that failed on main and passes after the fix. Its progress entry lists the classes it closed.

### Batch K1, per class

| Class | Verdict | Test (how it failed on main) |
|---|---|---|
| ZED-01, JB-21 | Exposed, fixed (ADR 1110) | journey `reload-keeps-undo` (main: "the reload moved the cursor: line Some(1), want 33"); unit tests in `ide-ui` `editor/reload.rs` |
| ZED-44 | Covered | `ide-doc/tests/edits.rs::undo_back_to_saved_text_is_clean_after_refresh`; the journey's step 4 |
| ZED-26 | Covered | `ide-doc` `saves_refuse_to_overwrite_external_changes` (touch); the journey's steps 5–6 (touch, identical rewrite by rename) |
| VSC-13, JB-14, ZED-10 | Exposed, fixed (ADR 1112) | journey `crlf-line-endings` (main: the pasted lines stayed LF); `ide-search` `a_multi_line_replacement_takes_each_files_line_ending`; `ide-refactor` `extract_function_in_a_crlf_file_keeps_crlf`; `ide-mix` `a_generator_edit_of_a_crlf_file_adds_crlf_lines` (each left bare LFs on main) |
| VIM-05 | Exposed, fixed (ADR 1112) | `ide-ui` `vim::tests::crlf_files_keep_their_line_endings` (main: ≥ 47 of 84 runs wrong, e.g. `$x` deleted the `\r`) |
| VSC-25, JB-35, ZED-42 | Immune or Covered for data loss; notice added (ADR 1113) | `ide-doc/tests/encodings.rs` (5 tests; pass on main except the new `NotText` API) |
| VSC-07, JB-07, ZED-07 | Exposed in the diff view, fixed with a cap; editor typing linear in the line (ADR 1114) | perf-edit `IRIDIS_PERF_EDIT_LONG` (main: Compare on a 2 MB line stalled the UI thread 1.7 s); `ide-ui` `diff_view::tests::long_lines_are_shortened_in_the_view_only` |
| VIM-14 | Covered | perf-edit Vim runs with a 1 MB line: same cost as Vim off |
| VSC-17 | Exposed, fixed (ADR 1115) | crash case `mid-edit-changed-on-disk` (main: no conflict, a save would overwrite) |
| ZED-14 | Covered | `ide-doc/tests/encodings.rs::a_snapshot_from_the_first_release_format_is_read` |
| VSC-26 | Immune | no untitled tabs (ADR 0152) |
| ZED-41 | Immune | the `mix format` fallback writes a file; LSP edits are structured |

## Checks only the founder can run
**Mac**
- **Input:**
  - On a German layout in Vim normal mode: `f{`, `di[`, `@a`, and the dead key `^`.
  - Option characters typed in IEx.
  - The Pinyin input method in normal mode.
- **System behaviour:**
  - Clipboard privacy set to "Ask", then `p`.
  - Sleep and wake with the app open.
  - Idle battery use, and `pmset -g assertions`.
  - Opening `~` as a project raises no privacy prompts.
- **Files:**
  - Saving inside iCloud Drive.
  - A file named with decomposed Unicode reloads correctly.
  - A Finder tag survives a save.
- **Launched from the Dock:** a Homebrew Neovim import works, and a mise-only `PATH` is found.

**Windows**
- **Input:**
  - AltGr `{ [ @` in normal mode and in the terminal.
  - The Microsoft IME.
- **Files and git:**
  - A checkout with git `autocrlf=true`, then the Vim-mode journey and Enter.
  - Renaming or deleting folders while a project is open.
  - Other editors' saves failing with error 1175.
- **Terminal:** resize, and Ctrl+C.
- **Display:**
  - Minimise and restore.
  - Remote Desktop.
  - The oldest supported Windows 10.
  - Monitors with mixed DPI, and 125 % scaling.
- **Neovim:** a config in `%LOCALAPPDATA%\nvim` is found.
