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
| K1: the text model | ZED-01, JB-21 (reload keeps the cursor and undo); ZED-44, ZED-26; VSC-13, JB-14, VIM-05, ZED-10 (CRLF); VSC-25, JB-35, ZED-42 (encodings); VSC-07, JB-07, ZED-07, VIM-14 (long lines); ZED-14, VSC-17, VSC-26; ZED-41 | Merged (ADRs 1110–1115) |
| K2: Vim mode, keyboard decoding and HEEx comments | VIM-01–04, VIM-06–13, VIM-15–22; VSC-09, JB-09, ZED-05 (Option and AltGr); ZED-06 (HEEx comments); batch L's gutter item (ADR 1120) | Merged (ADRs 1130–1139) |
| L: Mix, toolchain, processes and git | IEX-01, IEX-06, IEX-09, IEX-10, IEX-18; ELS-03, ELS-05–11; JB-18, JB-22–28; VSC-18, VSC-23; ZED-09, ZED-19, ZED-30, ZED-33, ZED-36, ZED-38, ZED-43; EXP-08 | Merged (ADRs 1120–1129); verdicts below; Mac and Windows checks in the demo READMEs |
| M: debugger, test runner and run output | IEX-02, IEX-03, IEX-08, IEX-11–16, IEX-19; ELS-04, ELS-08, ELS-09 (test routing); JB-29–31 | Merged (ADRs 1140–1146); verdicts below; Mac and Windows checks in the demo READMEs |
| O: follow-ups of batches L and M, and U-01 polish | JB-29 (Run Without Saving), JB-31 (cursor down), JB-25 (folders of nested repositories), ELS-10 (concurrent PLT builds) | Done on Linux (ADRs 1160–1169); verdicts below; Mac and Windows checks in the demo READMEs |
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

### Batch K2, per class

Tests are in `crates/ide-ui/src/vim/tests/k2.rs` unless named otherwise. Each Vim test cites its `:help` tag.

| Class | Verdict | Test (how it failed on main) |
|---|---|---|
| VIM-01 | Exposed, fixed (ADR 1130) | `a_macro_run_is_one_undo_step` (main: one `u` after `4@a` undid one line); `a_long_macro_run_undoes_past_the_editor_undo_cap` (main: the text before `1400@a` was out of reach) |
| VIM-02 | Exposed, fixed (ADR 1130) | `a_macro_stops_at_the_first_failure` (main: 5 of 6 cases wrong; `5@a` with `j` on the last line typed `!!!!`, the recursive macro ran to the 200,000-step guard); `a_failure_ends_a_repeat_cleanly` Covered |
| VIM-03, VSC-09, JB-09, ZED-05 | Exposed, fixed on all platforms in the decoder (ADR 1132); Mac and Windows checks | `ide-term` `keys::tests::option_and_altgr_characters_are_sent_as_typed` (main: German Mac `{` sent `ESC {`); `vim::keys::tests::option_and_altgr_characters_are_characters` (main: `<M-8>`) |
| VIM-04 | Exposed, fixed (ADR 1133); Mac and Windows checks | `text_committed_in_normal_mode_is_keys` (main: committed text could only reach the editor) |
| VIM-06 | Exposed, fixed (ADR 1134) | `a_mapping_prefix_times_out_into_its_keys` (main: a normal or visual prefix never timed out) |
| VIM-07, VIM-08 | Exposed for macros, fixed (ADR 1131); `.` Covered | `a_macro_puts_in_what_its_recording_put_in` (main: the replay gave `y(foo` without the auto-paired `)`); `keys_held_for_a_mapping_are_recorded_once` (main: `Ajxjx<Esc>j`); `dot_puts_in_what_the_insert_put_in` Covered |
| VIM-09 | Partly fixed (ADR 1133): committed text is keys, macOS input methods do not take printable keys in normal mode; Windows and Linux input methods still compose (upstream) | `text_committed_in_normal_mode_is_keys`; manual steps |
| VIM-10 | Missing feature (relative numbers); block cursor on an empty line and on ligatures is a manual check | Not done |
| VIM-11 | Exposed, fixed (ADR 1135) | `graphemes_wide_characters_and_tabs` (main: 14 of 14 wrong, e.g. `x` on `e\u{301}` left the accent) |
| VIM-12 | Exposed, fixed (ADR 1134) | `ctrl_keys_the_keymap_binds_stay_the_ides` (main: `ctrl-w CloseTab` was Vim's `Ctrl-w`) |
| VIM-13 | Exposed, fixed (ADR 1136) | `arrow_keys_in_insert_mode_break_undo` (main: `u` after `iab<Left>c` removed everything) |
| VIM-15 | Covered | `vim::tests::completion_menu_keys`; arrows stay the menu's (ADR 1134) |
| VIM-16 | Covered | `visual_put_and_registers` |
| VIM-17 | Covered, one case Exposed and fixed (ADR 1139) | `substitute_escapes` (main: 1 of 14, `\v(\a)(\d)` matched nothing) |
| VIM-18 | Covered; a count with an auto-pair Exposed, fixed (ADR 1131) | `counted_edits`; `a_count_repeats_what_auto_pairs_put_in` (before the fix: `2A(` gave `a(())`) |
| VIM-19 | Covered | `edges_of_the_buffer` |
| VIM-20 | Exposed, fixed (ADR 1139) | `searches_and_star_on_elixir_names` (main: 5 of 8, `*` on `valid?` and `save!` found nothing) |
| VIM-21 | Covered | `undo_after_substitute_join_and_block_insert` |
| VIM-22 | Exposed (held key typed after an arrow), fixed (ADR 1136) | `mapping_counts_noremap_and_held_keys` (main: `aj¦xb`) |
| ZED-06 | Exposed, fixed (ADR 1137) | `heex_lines_comment_with_heex_comments`; `ide-index` `editing::tests::heex_comment_toggle_wraps_and_unwraps`, `comment_style_follows_the_sigil` (main: `# <div>x</div>`) |
| ADR 1120's gutter item | Exposed, fixed (ADR 1138) | `ide-git/tests/writes.rs::gutter_markers_agree_with_git_diff_under_every_eol_setting` (main: 16 of 52 cells marked every line) |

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

### Batch O verdicts
| Class | Verdict after batch O | Test |
|---|---|---|
| JB-29 (Run Without Saving) | Exposed (an unsaved edit above a test ran its neighbour: real Mix ran `test c` for `test b`), fixed (ADR 1160) | `ide-exunit/tests/catalog.rs::run_without_saving_selects_the_test_the_cursor_is_in`; gated `truth.rs::run_without_saving_runs_the_test_the_cursor_is_in` |
| JB-31 (cursor down) | Exposed (lines below a redraw lost on `ESC [ B`), fixed (ADR 1161); the readable view now takes a redraw's last frame | `runtime_ui/log.rs` `hardening_o::cursor_down_after_a_redraw_keeps_the_lines_below`; `readable/feed.rs::the_log_feed_takes_the_last_frame_of_a_redraw` |
| JB-25 (folders of nested repositories) | Exposed (`.worktrees/b` where git lists `.worktrees/`), fixed (ADR 1162) | `ide-git/tests/status_parity.rs::folders_holding_only_nested_repositories_collapse_as_git_does` |
| ELS-10 (concurrent PLT builds) | Exposed (two first runs built the shared PLTs at once, into the same files), fixed for Iridis's own runs (ADR 1163); a terminal `mix dialyzer` is not covered | `lint::tests::the_shared_plts_are_done_once_the_project_plt_is_worked_on`; gated `ide-mix/tests/lint.rs::two_first_runs_build_the_shared_plts_once` |

### Batch M verdicts
| Class | Verdict after batch M | Test |
|---|---|---|
| IEX-16 | Exposed (a run where nothing ran was a pass), fixed (ADR 1140) | `rerun.rs` `a_finished_suite_where_nothing_ran_is_not_a_pass`; gated `ide-exunit/tests/truth.rs::nothing_ran_halts_exotic_failures_and_broken_setup_are_never_a_pass` |
| IEX-15 | Exposed (unencodable failures lost the finish; the run passed), fixed (ADR 1140) | `rerun.rs` `lost_unknown_or_module_failures_are_never_a_pass`; gated `truth.rs` (9 exotic failures) |
| JB-29 | Exposed (Rerun Test ran another test after an edit), fixed (ADR 1141) | `ide-exunit/tests/catalog.rs::rerun_test_follows_edits_and_refuses_a_renamed_test`; gated `truth.rs::every_target_and_rerun_selects_exactly_on_odd_names_and_shapes` |
| ELS-08 | Exposed (two modules in one file: a wider selection without a note), fixed (ADR 1141) | `catalog.rs::several_modules_in_one_file_select_exactly_or_say_so`; gated `truth.rs` |
| ELS-09 (test routing) | Covered, now tested | gated `truth.rs::umbrella_apps_with_a_shared_prefix_route_to_their_app` |
| IEX-08 | Immune on Unix, now tested; Windows check | gated `truth.rs` (quotes, newline, Unicode, regex, interpolation, `--help`) |
| JB-30 | Covered by design (spans marked not alone), now tested | `rerun.rs` `overlapping_tests_are_never_given_each_others_output_as_their_own` |
| JB-31 | Exposed (an endless line unbounded; cursor-up redraws flooded), fixed (ADR 1142) | `runtime_ui/log.rs` `hardening_m::*`, `ide-output` `clean.rs` `hardening_m::an_endless_line_is_cut_into_bounded_lines` |
| Stdin in pipe-mode runs | Immune (stdin is the null device), now tested | gated `ide-proc/tests/elixir.rs::a_pipe_mode_program_reading_stdin_sees_end_of_file_and_finishes` |
| IEX-11 | Exposed (the form lost backslashes and apostrophes; IEx options mangled into Mix arguments), fixed (ADR 1146) | `terminal/run_ui.rs` `every_argument_survives_the_form_unchanged`, `iex_options_before_s_mix_are_refused_with_the_way_out` |
| IEX-12 | Immune (no distribution), now tested on named nodes | gated `ide-runtime/tests/debug_rules_elixir.rs::named_nodes_with_their_own_epmd_debug_five_times_in_a_row` |
| ELS-04 | Covered, now tested (five runs in a row; a node killed while paused fails at once) | gated `ide-debug/tests/session_elixir.rs::five_debug_runs_in_a_row_each_stop_on_phoenix`, `debug_rules_elixir.rs` |
| IEX-13, IEX-03 | Exposed (Elixir's own modules were instrumented), fixed (ADR 1143); mocks Immune | gated `debug_rules_elixir.rs::what_is_instrumented_and_stale_state` |
| IEX-02 | Exposed (`@on_load` ran again on reload), fixed (ADR 1143) | gated `debug_rules_elixir.rs::what_is_instrumented_and_stale_state` |
| IEX-14 | Covered, now tested (a cleared breakpoint never stops; a recompile re-arms on new code) | gated `debug_rules_elixir.rs::what_is_instrumented_and_stale_state` |
| IEX-19 | Covered; decided: once per stop, only while kept (ADR 1145) | `ide-debug/tests/values.rs::a_watch_runs_once_per_stop_and_only_while_it_exists` |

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
- **Debugger (batch M):** with Homebrew's Elixir, a breakpoint in Elixir's own code (open `$(brew --prefix elixir)/lib/elixir/lib/enum.ex` and click the gutter inside `def count`) is refused as Elixir's own module; five debug runs of the Phoenix app in a row each stop, and Activity Monitor shows no `beam.smp` left.
- **Two Dialyzer runs at once (batch O):** two windows, a fresh `MIX_HOME`, Run Dialyzer in both: the second waits for the shared PLTs, then both finish.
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
  - Test names with `%`, `^`, `&`, quotes and Unicode run exactly from the gutter and from Rerun Test through `mix.bat` (batch M).
  - Two Dialyzer runs at once in two windows: the second waits for the shared PLTs (the lock under `%LOCALAPPDATA%\Iridis\cache\locks`), then both finish (batch O).
  - Other editors' saves failing with error 1175.
- **Terminal:** resize, and Ctrl+C.
- **Display:**
  - Minimise and restore.
  - Remote Desktop.
  - The oldest supported Windows 10.
  - Monitors with mixed DPI, and 125 % scaling.
- **Neovim:** a config in `%LOCALAPPDATA%\nvim` is found.
