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
| K: editor and Vim mode | ZED-01, JB-21 (reload keeps the cursor and undo); VIM-01–08; ZED-06 (HEEx comments); VSC-13, JB-14, VIM-05, ZED-10 (CRLF); VSC-07, JB-07, ZED-07 (long lines); VSC-25, JB-35 (encodings); VSC-17, VSC-26 | Next |
| L: Mix, toolchain, processes and git | IEX-01, IEX-06, IEX-09, IEX-10, IEX-18; ELS-03, ELS-05–11; JB-18, JB-22–28; VSC-18, VSC-23; ZED-09, ZED-19, ZED-30, ZED-33, ZED-36, ZED-38, ZED-43; EXP-08 | Done on Linux (ADRs 1120–1129); verdicts below; Mac and Windows checks in the demo READMEs |
| Founder's Mac and Windows | VSC-09, VSC-27, JB-09, JB-20, VIM-03, VIM-04, ZED-03–05, ZED-08 and the list below | Waiting on the founder |

Each batch records, per class, the test that failed on main and passes after the fix. Its progress entry lists the classes it closed.

### Batch L verdicts
| Class | Verdict after batch L | Test |
|---|---|---|
| IEX-01 | Exposed, fixed (ADR 1121) | `ide-mix` `toolchain::tests::asdf_exec_env_gives_children_the_versions_mix_home` |
| IEX-06, ELS-03 | Immune, now tested | gated `ide-mix/tests/odd_paths.rs` |
| IEX-09 | Covered | gated `ide-mix/tests/probe.rs::umbrella_root_and_app_with_the_same_name` |
| IEX-10 | Exposed (patched OTP versions), fixed (ADR 1122) | `version::tests::otp_versions_as_installs_write_them`, `toolchain::tests::install_layouts_resolve_statically` |
| IEX-18 | Immune, now tested | `jobs::tests::a_prompting_task_ends_at_once_with_the_question_shown` |
| ELS-05, ELS-09 | Covered | `ide-mix/tests/format.rs` (batch I) |
| ELS-06, JB-28 | Exposed (decoy marker), fixed (ADR 1122) | `toolchain::tests::noisy_login_shell_gives_the_exact_path` |
| ELS-07, JB-27, ZED-43 | Covered, now end to end | crash case `phoenix-orphans` (kill -9 with stubborn watchers; quit) |
| ELS-08 | Covered | `ide-exunit/tests/elixir.rs`, `phase_d.rs` |
| ELS-10 | Exposed (misleading reason), fixed (ADR 1128) | `lint::tests::an_unwritable_plt_folder_is_the_reason_given`, gated `lint.rs::an_unwritable_plt_folder_fails_fast_with_the_reason` |
| ELS-11 | Immune (each job is a fresh VM) | — |
| JB-18 | Exposed, fixed (ADR 1124) | `ide-git/tests/writes.rs::a_stale_index_lock_is_reported_and_removable`, crash case `mid-commit` |
| JB-22 | Immune, now tested (ADR 1127) | `run_config::tests::environment_values_survive_save_load_and_spawn` |
| JB-23 | Covered | `writes.rs::hooks_that_stage_files_and_case_only_renames_commit` (case-insensitive part: Mac) |
| JB-24 | Exposed, fixed (ADR 1120) | `writes.rs::one_hunk_stages_one_line_under_every_eol_setting` |
| JB-25 | Covered; dirty files inside a submodule not shown by design (ADR 0223) | `discovery.rs::hidden_worktrees_and_edited_submodules` |
| JB-26 | Immune (network ops in the terminal; pipe mode has no prompt) | `writes.rs::signing_failures_and_hangs_are_reported` |
| VSC-18 | Covered | `writes.rs::odd_names_and_a_project_below_the_root_work_end_to_end` |
| VSC-23 | Hardened (inode identity, ADR 1129); Mac check | `ide-fs` `ops::tests::case_only_renames_go_there_and_back` |
| ZED-09 | Covered | `ide-lsp` `tests::stop_is_bounded_when_the_server_ignores_shutdown_and_sigterm` (2.3 s) |
| ZED-19 | Immune (signal state reset) | `ide-proc/tests/unix.rs::pty_program_crashing_ends_promptly_with_clean_signal_state` |
| ZED-30 | Exposed (huge untracked file read whole), fixed (ADR 1129) | `writes.rs::a_huge_untracked_file_is_not_read_for_its_diff` |
| ZED-33 | Immune to the stale message; a draft typed during a commit was wiped, fixed (ADR 1125) | crash case `mid-commit` |
| ZED-36 | Exposed, fixed (ADR 1123) | `ide-term/tests/env.rs::terminal_children_start_without_shlvl_or_ide_settings` |
| ZED-38 | Covered; Mac check | `launch_env` `finder_launch_gets_homebrew_paths_d_and_a_locale` |
| EXP-08 | Exposed, fixed (ADR 1126) | `provision::tests::old_versions_are_cleaned_and_the_pin_kept` |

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
- **Case-only renames (batch L):** rename `école.ex` to `École.ex` and back in Files with the file open; then commit a case-only rename of a tracked file (git with `core.ignorecase=true` does not see it: use `git mv` in the terminal).

**Windows**
- **Input:**
  - AltGr `{ [ @` in normal mode and in the terminal.
  - The Microsoft IME.
- **Files and git:**
  - A checkout with git `autocrlf=true`, then the Vim-mode journey and Enter.
  - With `autocrlf=true`, change two lines far apart and stage one hunk from CHANGES: one line staged (batch L, ADR 1120).
  - Quit while `mix phx.server` runs in a run tab: no `erl.exe`, `esbuild.exe` or `node.exe` left, port 4000 free (batch L).
  - Renaming or deleting folders while a project is open.
  - Other editors' saves failing with error 1175.
- **Terminal:** resize, and Ctrl+C.
- **Display:**
  - Minimise and restore.
  - Remote Desktop.
  - The oldest supported Windows 10.
  - Monitors with mixed DPI, and 125 % scaling.
- **Neovim:** a config in `%LOCALAPPDATA%\nvim` is found.
