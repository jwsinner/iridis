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
| H: file safety | VSC-01–06, VSC-08, VSC-11, VSC-14; JB-01–05, JB-08, JB-11–13, JB-15–17; ZED-02 | Done on Linux (ADRs 1070–1079, [file-safety.md](../file-safety.md)); JB-17 done in batch N (ADR 1151); Mac and Windows checks in the demo READMEs |
| I: language server and Expert | EXP-01–07, EXP-09–11; ELS-01, ELS-02; JB-36; IEX-17 | Merged (ADRs 1080–1086) |
| J: delete to trash, with Undo (founder's request) | JB-06, VSC-19 | Merged (ADRs 1090–1093) |
| K1: the text model | ZED-01, JB-21 (reload keeps the cursor and undo); ZED-44, ZED-26; VSC-13, JB-14, VIM-05, ZED-10 (CRLF); VSC-25, JB-35, ZED-42 (encodings); VSC-07, JB-07, ZED-07, VIM-14 (long lines); ZED-14, VSC-17, VSC-26; ZED-41 | Merged (ADRs 1110–1115) |
| K2: Vim mode, keyboard decoding and HEEx comments | VIM-01–04, VIM-06–13, VIM-15–22; VSC-09, JB-09, ZED-05 (Option and AltGr); ZED-06 (HEEx comments); batch L's gutter item (ADR 1120) | Merged (ADRs 1130–1139) |
| N: files, index, language server edges, terminal output, platforms, resource use | VSC-12, VSC-15, VSC-16, VSC-20–22, VSC-24; ZED-03, ZED-04, ZED-08 (clipboard stall), ZED-12, ZED-13 (output), ZED-15–18, ZED-20–25, ZED-27–29, ZED-31, ZED-32, ZED-34, ZED-35, ZED-37, ZED-39, ZED-40; JB-17, JB-19, JB-20, JB-32–34; IEX-04, IEX-05, IEX-07 | Merged (ADRs 1150–1159) |
| L: Mix, toolchain, processes and git | IEX-01, IEX-06, IEX-09, IEX-10, IEX-18; ELS-03, ELS-05–11; JB-18, JB-22–28; VSC-18, VSC-23; ZED-09, ZED-19, ZED-30, ZED-33, ZED-36, ZED-38, ZED-43; EXP-08 | Merged (ADRs 1120–1129); verdicts below; Mac and Windows checks in the demo READMEs |
| M: debugger, test runner and run output | IEX-02, IEX-03, IEX-08, IEX-11–16, IEX-19; ELS-04, ELS-08, ELS-09 (test routing); JB-29–31 | Merged (ADRs 1140–1146); verdicts below; Mac and Windows checks in the demo READMEs |
| O: follow-ups of batches L and M, and U-01 polish | JB-29 (Run Without Saving), JB-31 (cursor down), JB-25 (folders of nested repositories), ELS-10 (concurrent PLT builds) | Merged (ADRs 1160–1169); verdicts below; Mac and Windows checks in the demo READMEs |
| Q: data-safety review (not issue-mined: nine findings of an independent review of batches H–O, named Q-1 to Q-9) | Q-1 kept tabs, Q-2 held snapshots, Q-3 failed Undo, Q-4 recovery claim, Q-5 long names, Q-6 hidden git and `index.lock`, Q-7 Windows hard links, Q-8 typing during a reload, Q-9 settings lock | Merged (ADRs 1180–1189, and 1147 from its review); verdicts below; Mac and Windows steps in the demo READMEs |
| R: review of the text model, Vim, keyboard decoding and LSP positions | VIM-05, ZED-10, VIM-11, ZED-05, VSC-09, ZED-06, ZED-39 reopened by an independent review (13 findings) | Merged (ADRs 1190–1198); verdicts below; Mac and Windows checks in the demo READMEs |
| P: the soak runs the whole IDE | ZED-15 (the gaps ADR 1158 listed) | Merged (ADRs 1170–1173); verdicts below; Mac and Windows checks in the demo READMEs |
| LX-01: the Linux package (packaging, not issue-mined) | No catalogued class: none of the three catalogues has an install or packaging class. The checks it adds are the binary checks and container install tests of ADRs 1211 and 1213 | Done on Linux (ADRs 1210–1213); the macOS build's new privacy warning is a founder check in README-macos.md |
| WX-01: the Windows zip in one command (packaging, not issue-mined) | No catalogued class, as for LX-01. It adds a native Windows build with a prerequisite check (ADR 1234), and the Linux cross-build needs no setup (committed shaders, its own image; ADR 1233). The privacy scan now covers Windows profiles and UTF-16 | Done; the native build is a founder check ("Build the zip on your PC" in README-windows.md) |
| WX-02: review of WX-01 and `check-private` (packaging, not issue-mined) | No catalogued class: three review findings. (1) The privacy scan's Windows user-name false positives and missed home forms (ADR 1236). (2) The cross-build's unpinned base image, LLVM and MSVC CRT/SDK, and ARM64 hosts (ADR 1237). (3) The native checks' Preview, GNU-host, ARM64 and help-text faults (ADR 1238). Each was fixed and tested on Linux | Done; the Windows-only parts are founder checks ("Checks added by WX-02" in README-windows.md) |
| U: review of batch R (the Vim insert record, CRLF repeats, HEEx comments, macros) | VIM-07, VIM-08, VIM-05, ZED-10, VIM-22, VIM-04, VIM-02, ZED-06 reopened by the review after the hotfix 49924b6 (7 findings), and 4 more found by the honest simulator | Merged (ADRs 1220–1229); verdicts below; Mac and Windows checks in the demo READMEs |
| W: review of batches P and S (disk rereads, crash dumps, settings writes, hidden git) | No catalogued class: five review findings, W-1 to W-5 | Merged (ADRs 1240–1243); verdicts below |
| V: findings of batch P's soak and the lead's checks (Refresh Project, focus, Expert cache) | ELS-10 (shared cache) and two unclassed findings | Merged (ADRs 1230–1232); verdicts below; Mac and Windows checks in the demo READMEs |
| X: the other ways of leaving a folder, and two findings of the review of W and V | No catalogued class (data loss on leaving a folder) | Merged (ADRs 1250–1252); verdicts below; Mac and Windows checks in the demo READMEs |
| Y: review of batches W and V (the Expert engine lock, engine failed, settings writes, focus on an undrawn view, `/proc` reads) | No catalogued class: five review findings and the lead's `new-project` failure | Merged (ADRs 1260–1264); verdicts below; Mac and Windows checks in the demo READMEs |
| Z: review of batch U (Replace mode and clusters, own/skipped edit order, IME commit placement, input during sliced runs, Replace composition) | VIM-11, VIM-04, VIM-02 reopened by the review (5 findings), and one more its tests found | Merged (ADRs 1270–1274); verdicts below; Mac and Windows checks in the demo READMEs |
| AA: review of batches X and Y (a quit from outside Iridis on macOS, a rename renamed again during a read, a retaken engine lock after a second failure, the CPU signal with short-lived workers, stacked leave questions, wrapped shells) | No catalogued class: six review findings | Merged (ADRs 1280–1284); verdicts below; Mac and Windows checks in the demo READMEs |
| AB: review of batch Z (a sliced run stopped by its own IDE actions, the engine's undo in the event queue, expected events that never come, Replace mode after a lone regional indicator) | VIM-02, VIM-11 reopened by the review (4 findings) | Merged (ADRs 1290–1293); verdicts below; Mac and Windows checks in the demo READMEs |
| AC: the system ends Iridis (logout, shutdown, `SIGTERM`, `SIGHUP`, the display gone, Windows' end of a session), and two review findings of batch AA (a Dock quit's question unseen, an OS quit left unanswered) | No catalogued class: ADR 1280's "not done" and two review findings | Done on the branch (ADRs 1300–1301); verdicts below; Mac and Windows checks in the demo READMEs |
| AD: review of the debugger and the test runner (a module left instrumented after detach, a crashed VM's test keeping its pass, a tick that stopped, `assert_receive`'s 5 minutes) | No catalogued class: four review findings, AD-1 to AD-4 | Merged (ADRs 1310–1313); verdicts below; no platform-only part |
| AE: review of batch AB (Backspace in Replace mode after the caret moved, Replace mode's `<C-w>`/`<C-u>`, `.` after an insert with `<C-o>`, the focusing click on macOS) | VIM-02, VIM-11 reopened by the review (4 findings), and two more its tests found | Merged (ADRs 1320–1324); verdicts below; Mac and Windows checks in the demo READMEs |
| AF: review of batch AC (a closed terminal's two `SIGHUP`s, more than 16 unsaved files, the recovery folder released per window, the snapshots' budget, the quit guard) | No catalogued class: five review findings | Merged (ADRs 1330–1334); verdicts below; Mac and Windows checks in the demo READMEs |
| AG: review of batch AD (a stepping test not held, a raise after holding, adopted modules' per-second scans, restorer hand-over races, detach order, a compile failure wiping a pass) | No catalogued class: six review findings | Merged (ADRs 1340–1345); verdicts below |
| AI: review of batch AF (a moved file's snapshot, a save in flight at a system end, the logger's lock on the ways out, ends with no signal unbounded, an older failed snapshot, kept tabs' count, the quit guard, two crash-case gaps) | No catalogued class: six review findings and two gaps | Merged (ADRs 1360–1367); verdicts below; Mac and Windows checks in the demo READMEs |
| AH: review of batch AE (`<C-o>` at the line's end, `<C-o>:` and `<C-o>/`, an input method after `<C-o>`, the badge after `<C-o>o`, a count on `R`, `".` after an empty insert, Replace mode's `<C-u>` and the undo cap) | VIM-07, VIM-09, VIM-11 reopened by the review (7 findings), and two more its tests found | Merged (ADRs 1350–1358); verdicts below; Mac and Windows checks in the demo READMEs |
| AK: review of batch AI (a save finished after its file moved, the Windows budget exit, the slow-save hook, raw strings in the quit guard) | No catalogued class: four review findings, and a put-off rename dropped after a save | Merged (ADRs 1380–1384); verdicts below; Mac and Windows checks in the demo READMEs |
| AJ: review of batch AG (a test held while it loads a module, a stepping test held while it runs its own lines) | No catalogued class: two review findings | Merged (ADRs 1370–1371); verdicts below |
| AL: review of batch AH (`.` of `R` on a shorter line, `u` after a change that came back to its start, a multi-line put after `<C-o>`, `<C-o>` then a long macro, marks after a counted insert, nested `<C-o>`, `<C-o>` opening another tab) | VIM-02, VIM-11 reopened by the review (7 findings), and three older bugs its tests found | Merged (ADRs 1390–1396); verdicts below; Mac and Windows checks in the demo READMEs |
| AM: review of batch AK (the stray at the old name: same file, a user's link or copy, Save As then an older save, a restamped Save As, a move inside the write, a second move) | No catalogued class: six review findings (data loss) | Merged (ADRs 1400–1404); verdicts below; Mac and Windows checks in the demo READMEs |
| AO: review of batch AL (marks on a read-only tab, Insert after a later tab switch, `u` after joined Backspaces, macro runs that came back to their start, `@:` ordering) | VIM-02, VIM-11 reopened by the review (4 findings), and one more its tests found | Merged (ADRs 1420–1424); verdicts below; Mac and Windows checks in the demo READMEs |
| AN: review of batch AJ (a stray message breaking a stepping test's hold, a raise after a let-go, polls costing the whole hold, a reply racing the suspend) | No catalogued class: four review findings | Merged (ADRs 1410–1412); verdicts below |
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

### Batch N, per class

| Class | Verdict | Test (how it failed on main) |
|---|---|---|
| VSC-12 | Exposed (a limit was logged once, then changes were silently missed), fixed (ADR 1150) | `ide-fs/tests/edges.rs::past_the_watch_limit_the_state_lasts_and_a_rescan_catches_up` (new API: the limit state, `rescan`) |
| VSC-16 | Exposed, fixed (ADR 1150) | `edges.rs::a_root_that_comes_back_as_a_new_folder_is_watched_again` (main: "a file created in the returned root was not seen"); `editor::disk_mark_tests` (a file back on disk clears its deleted mark) |
| ZED-23 | Exposed (open-file limit 256 on macOS; `~` walked whole), fixed (ADR 1150); macOS prompts: Mac check | `ide-proc/tests/nofile.rs::a_low_open_file_limit_is_raised_but_never_lowered`; `fsws::tests::a_home_folder_starts_with_its_big_and_private_folders_unloaded` |
| ZED-24 | Covered (saves run on the background executor; ADR 1074); stray temp files now swept (ADR 1151); iCloud: Mac check | crash case `mid-save` (stale copies planted and aged; the restart removes the identical one and trashes the cut-short one) |
| JB-17 | Exposed, fixed (ADR 1151) | `delete::sweep::tests::stale_copies_go_and_everything_else_stays`, `only_iridis_names_parse` |
| ZED-25 | Exposed (a link's target outside the project was not watched), fixed (ADR 1152) | `edges.rs::a_kept_link_to_a_file_outside_reports_its_changes` (main: "change 1 of the real file was not reported for the link") |
| JB-19 | Exposed, fixed (ADR 1152) | `edges.rs::a_symlinked_folder_is_listed_loads_on_request_and_is_watched` (main: "loading the link did not walk it") |
| VSC-24, JB-32 | Exposed (a path not yet created below a link out of a trusted folder was trusted), fixed (ADR 1152) | `ide-mix` `trust::tests::links_never_carry_trust_across_folders` (main: `!is_trusted(trusted/vendor/sub)` failed) |
| ZED-32 | Exposed (terminal links stopped at `(`, `[`, `#` and spaces; `file:line` refused on the command line), fixed (ADR 1153) | `ide-term` `links::tests::odd_file_names_link_and_resolve` (main: failed at its first case); `paths::tests::command_line_names_and_positions_open` |
| VSC-15 | Exposed (one fixed temp name for the session file), fixed (ADR 1154) | `ide-fs` `session::tests::concurrent_saves_each_land_whole` (main: 445 of 800 saves failed) |
| ZED-12 | Immune on our side (notify opens folders with all share flags; std opens files with all share flags; reads close their handles); Windows check | review; demo README |
| IEX-04 | Exposed, fixed (ADR 1155) | `ide-index/tests/deps_in_use.rs::a_removed_dependency_leaves_the_index_and_transitive_ones_stay` (main: "the removed dependency is indexed: […"C"…]") |
| IEX-05 | Exposed (the whole template reparsed per keystroke: 35 ms at 10,000 lines), capped at 64 KiB (ADR 1155) | `ide-index/tests/pathological.rs::large_heex_templates_highlight_in_linear_time` |
| IEX-07 | Immune, now tested: every case linear on a 512 KiB stack | `pathological.rs` (5 more tests, fixed seeds) |
| JB-33 | Covered | `depcache.rs::corrupt_or_partial_entries_are_discarded_and_rewritten`, `warm_open.rs::damaged_or_foreign_files_are_not_trusted` |
| JB-34 | Covered | `ide-search/tests/search.rs` (16 tests) |
| VSC-20 | Covered for results; the counts were not shown, now they are (ADR 1155) | `search.rs::utf16_deleted_and_very_long_paths_are_counted_or_found`; `search_panel::tests::the_status_line_counts_files_left_out` |
| ZED-39 | Exposed (a lone CR shifted every later line sent to Expert), fixed (ADR 1156) | `ide-lsp` `pos::tests::a_lone_cr_ends_an_lsp_line_but_not_a_row` (main: `TextPos { line: 2 }` for row 1) |
| ZED-40 | Covered | `ide-lsp` `crash_mid_request_restarts_and_reopens`; crash case `kill-expert` |
| VSC-21 | Covered, now measured (ADR 1159) | `ide-term/tests/flood.rs` (32 MiB: 43.7 MiB/s, worst slice 1.5 ms) |
| ZED-29 | Immune for output (linear scanner); key repeat is batch K2's | `links::tests::pathological_lines_scan_in_linear_time` |
| ZED-35 | Covered: accents join their cell, ZWJ emoji take their parts' cells (wcwidth) | `conformance.rs::graphemes_keep_their_text_and_the_cursor_agrees` |
| VSC-22, ZED-13 | Unknown (Windows); output side reviewed | Windows check |
| ZED-20, ZED-21 | Exposed (nothing remembered; 1360 × 860 with no display info), fixed (ADR 1157); X11 multi-monitor: one root rectangle (upstream) | `window_fit::tests` (4 new) |
| ZED-18 | Covered (falls back and logs); now end to end | journey `save-then-quit` (starts with missing UI and code fonts) |
| ZED-08 | Likely, upstream: GPUI's X11 read can block up to 4 s; Iridis reads only on an explicit paste | review (ADR 1157); Linux X11 check |
| ZED-37 | Covered on Linux; Windows and macOS branches now tested on Linux, more install places (ADR 1157) | `ide-nvim` `locate::tests::windows_and_macos_places` |
| ZED-22 | Exposed (ide-fs's debounce thread woke every 100 ms), fixed (ADR 1158) | `ide-fs/tests/idle.rs::an_idle_workspace_does_not_wake_up` (main: 20 wakeups in 2 s); whole-app numbers in ADR 1158 |
| ZED-31 | Measured, no regression (ADR 1158) | paired `edit.input` runs |
| ZED-15 | Covered for what the soak did then; its gaps listed (ADR 1158). Batch P closed the gaps: see "Batch P, per class" | soak |
| ZED-03, ZED-04, ZED-16, ZED-17, ZED-27, ZED-28, ZED-34, JB-20 | Unknown off Linux | founder checks |

### Batch P, per class

| Class | Verdict | Test (how it failed on main) |
|---|---|---|
| ZED-15 (memory and resources over a long session) | Covered on Linux for every area the soak runs (ADR 1170); allocator retention after tabs close and reloads, fixed (ADR 1172); no leak in Iridis found (ADR 1171) | the 2-hour soak (ADR 1171); `memory::tests::a_release_waits_for_quiet_but_not_for_ever` (new deadline); IME composition and multi-day runs are still Unknown |
| ZED-15, the bell flood | Immune (the bell is one flag, `take_bell`), now soaked: 200,000 bells a cycle | soak `terminal` area |
| Stage All after a file vanished (found by the soak) | Exposed, fixed (ADR 1173) | `ide-git/tests/writes.rs::paths_gone_since_the_status_still_stage_the_rest` (main: "fatal: pathspec 'lib/made.ex' did not match any files") |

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

### Batch Y verdicts (review of batches W and V)
Every finding was verified first, and each was Exposed. "Main" is main's code (d283bc0) with only this branch's test hooks (the engine times in the session options, `Event::EngineRecovered`, the journey's slow-open switch).

| Finding | Verdict after batch Y | Test (how it failed on main) |
|---|---|---|
| Y-1 (a hung engine start holds the per-user engine lock 10 min; Expert's own engine restart is not covered) | Exposed (Expert 0.2.6 restarts its engine node in-process on `{:nodedown, _}`, read from its release), fixed (ADR 1260) | `ide-lsp` `tests::a_hung_engine_start_lets_the_lock_go` (main: "timed out waiting for ready"), `tests::an_engine_restart_in_the_same_expert_takes_the_lock_again` (main: "timed out waiting for the second session waits"), `tests::a_working_engine_start_keeps_the_lock`; gated `expert.rs::two_experts_build_one_engine_cache_in_turn` |
| Y-2 ("engine failed" never clears while the same Expert runs) | Exposed, fixed (ADR 1261) | `tests::a_failed_engine_that_starts_again_is_reported_running` (main: "timed out waiting for the engine runs again") |
| Y-3 (a panicking settings change loses every change written with it) | Exposed, fixed (ADR 1262) | `settings::tests::a_panicking_change_loses_only_itself` (main: no `settings.txt` written, `NotFound`) |
| Y-4 (focus left on a view that is never drawn) | Exposed: the lead's `new-project` failure ("aux=\"fetch\" focus=\"unrendered\" active=…/mix.exs"), reproduced every time with the journey's `IRIDIS_JOURNEY_SLOW_OPEN_MS=300`; the picker never opened (Ctrl+P went nowhere), not a separate bug; fixed (ADR 1264) | journey `new-project` (main 2 of 2 failed with the lead's state, load 7–8); `focus_lost_tests::a_focused_handle_still_not_drawn_a_frame_later_is_lost` |
| Y-5 (`hidepid` missed on non-UTF-8 `/proc/mounts`; a relative `XDG_CACHE_HOME`) | Exposed, fixed (ADR 1263); Erlang's `basedir` does take a relative `XDG_CACHE_HOME` as it is (checked with OTP 29) | `unseen::tests::mounts_that_are_not_utf8_are_still_read`, `a_read_cut_inside_a_character_keeps_the_lines_before` (main: `Host.text` gave `None`); `engine::tests::the_cache_folder_is_erlangs_user_cache` (main asserted `~/.cache/expert` for `XDG_CACHE_HOME=rel`) |

### Batch W verdicts (review of batches P and S)
Every finding was verified first, and each was Exposed. "Main" is main's code with only this branch's test hooks (the probe's disk-read counts, the slow-read file, the journey steps).

| Finding | Verdict after batch W | Test |
|---|---|---|
| W-1 (a reload that lost a race reads again without limit; reads pile up under a file that keeps changing) | Exposed, fixed (ADR 1240) | journey `reload-keeps-undo` step 10 (main: "6 in flight at once", 53 started in 5 s; branch: at most 1, 13 started) |
| W-2 (`ERL_CRASH_DUMP_SECONDS=0` on Mix tasks the user picks) | Exposed, fixed (ADR 1241) | `jobs::tests::unix::user_chosen_mix_tasks_keep_the_crash_dump_and_tooling_writes_none` (main: `Task("test")`, left `Some(Some("0"))`, right `None`) |
| W-3 (each Open Settings click and settings change parks an executor thread on a lock that never frees) | Exposed, fixed (ADR 1242) | journey `reload-keeps-undo` step 8 (main: "background work stopped while Open Settings File and zoom waited for the settings lock", with 18 extra clicks, and with the 20 zoom steps alone); `settings::tests::changes_wait_for_the_lock_on_one_thread_and_land_in_order` |
| W-4 (quick zoom steps written in any order) | Exposed by reading and in a model of main's pipeline (200 of 200 rounds wrong with the lock held); the journey's one run on main kept the last; fixed by construction (ADR 1242) | journey `reload-keeps-undo` step 8 (the file holds the last of 20 steps); the settings test above |
| W-5 (Parallels `prl_fs`, `/proc` with `hidepid`) | Exposed, fixed (ADR 1243) | `unseen::tests::parallels_shared_folders_are_shared` (main: `prl_fs` unknown), `unseen::tests::proc_hiding_other_users_processes_is_a_place_with_unseen_programs` (main: "hidepid=2: not detected") |

### Batch S verdicts (review of batch Q)
Every finding was verified first and each was Exposed; each test below failed on main (main's code with only this branch's test hooks where the test needs them).

| Finding | Verdict after batch S | Test |
|---|---|---|
| S-1 (a killed Credo run leaves `erl_crash.dump` in the project) | Exposed, cause found: not the kill order but the IDE's death closing the VM's output pipes before the reaper's SIGTERM lands; fixed for Iridis's tool VMs (ADR 1200) | crash case `mid-credo` under load (main 11 of 20 failed, branch 0 of 22); `jobs::tests::unix::tool_jobs_write_no_crash_dump_and_test_runs_keep_the_default` (main: `Task("credo")` had no `ERL_CRASH_DUMP_SECONDS`); gated `ide-mix/tests/lint.rs::credo_whose_output_closes_leaves_no_crash_dump` |
| S-2 (Open Settings blocks the UI thread on `settings.lock`) | Exposed, fixed (ADR 1201) | journey `reload-keeps-undo` step 8 (main: "the window stopped answering while another holder had the settings lock (10381 ms)") |
| S-3 (a reload older than a save puts stale text in the buffer, clean) | Exposed, fixed (ADR 1204) | journey `reload-keeps-undo` step 9 (without the fix: "the buffer is not the saved file: dirty false, has the other program's line true, has the saved line false") |
| S-4 (a held snapshot replaced where hard links are not supported) | Exposed, fixed (ADR 1203) | `recovery::tests::without_hard_links_a_held_snapshot_taken_meanwhile_is_not_replaced` (main: "the other triage's snapshot was replaced") |
| S-5 (WSL, VirtualBox shared folders and WSL 1 drvfs not seen as places with unseen programs) | Exposed, fixed (ADR 1202); WSL 1 drvfs is covered by the WSL check | `unseen::tests::wsl_is_a_place_with_unseen_programs`, `unseen::tests::virtualbox_shared_folders_are_shared` (main: "WSL_DISTRO_NAME: not detected", `vboxsf` unknown); Windows-with-WSL founder check |

### Batch Q verdicts
Every finding was verified first: each was Exposed, and each test below failed on main (main's code swapped back for the run where the test needs this branch's hooks).

| Finding | Verdict after batch Q | Test |
|---|---|---|
| Q-1 (unsaved text in kept tabs dropped at quit, at the end of the Undo window, and Git Discard's guard missing a folder's files) | Exposed, fixed (ADR 1180) | journey `trash-undo` steps 6 and 7 ("the Undo window ended and the unsaved text was dropped", "the next start offered nothing" on main); `ide-doc/tests/recovery.rs::close_keeping_keeps_the_unsaved_text`; `editor/git_marks.rs::files_under_a_discarded_folder_count` |
| Q-2 (a held snapshot replaced by another of the same file) | Exposed, fixed (ADR 1181) | `recovery.rs::held_snapshots_of_one_file_are_all_kept` ("a held text was deleted" on main) |
| Q-3 (a failed Undo of Move to Trash orphans its kept tabs) | Exposed, fixed (ADR 1182) | journey `trash-undo` step 5 ("a failed restore lost its Undo: undoable 0" on main) |
| Q-4 (a folder being claimed taken as dead) | Exposed, fixed (ADR 1183) | `recovery.rs::a_folder_being_claimed_is_not_taken` (the claim failed with `NotFound` on main) |
| Q-5 (long file names can't be saved) | Exposed, fixed (ADR 1184) | `ide-write/tests/faults.rs::a_file_with_a_long_name_can_be_saved` ("File name too long" on main); `sweep::tests::shortened_copies_of_long_names_are_matched_to_their_file` |
| Q-6 (a stale `index.lock` check blind to a git outside the process table) | Exposed in the run container, fixed by refusing there (ADR 1185) | crash case `mid-commit` ("removed the lock from inside a container" on main); `lock::removal_tests::a_lock_a_git_could_hold_unseen_is_kept`; network drives and WSL are founder checks |
| Q-7 (Windows hard links split on save) | Exposed by reading (the Windows branch never checked links), fixed (ADR 1186) | `ide-write/tests/faults.rs::hard_links_stay_one_file`, now also on Windows: a founder check |
| Q-8 (keys typed during a reload thrown away) | Exposed, fixed (ADR 1187) | journey `reload-keeps-undo` step 7 ("the reload threw away text typed while it read" on main) |
| Q-9 (two settings read-modify-writes without `settings.lock`) | Exposed, fixed (ADR 1188) | `workspace_chrome.rs::the_key_list_waits_for_the_settings_lock`, `nvim_import/view.rs::the_keymap_import_waits_for_the_settings_lock` (each "… was lost" on main) |

### Batch R verdicts
An independent review found 13 bugs in classes earlier batches had closed. Each was
confirmed by a test that failed on main 68c4638 and passes now.

| Class | Verdict after batch R | Test (how it failed on main) |
|---|---|---|
| VIM-05, ZED-10 (CRLF) | Exposed again, fixed (ADRs 1190, 1192): carets between `\r` and `\n`; `=G` left the last break LF; linewise put after an unbroken last line left `\r`; insert `<C-w>`/`<C-u>`/`<C-h>` at a line start left `\r`; `3o` and `o.` made blank lines | `vim::tests::hr::every_case_table_gives_the_same_result_on_crlf_text` (main: 12 of 478 runs); `reindenting_a_crlf_file_keeps_crlf` (main: `…  end\nend`); `a_linewise_put_after_the_last_line_leaves_no_cr` (main: 12 failed, `ddp` gave `b\r\na\r`); `insert_deletes_at_a_line_start_take_the_whole_break` (main: `ab\rcd`); `editor::line_endings::tests::the_converted_span_covers_every_break_the_edit_made`; journey `crlf-line-endings` (non-ASCII step) |
| VIM-11 (graphemes) | Exposed again, fixed (ADRs 1190, 1191, 1193): Esc after a combining mark or skin tone, Replace-mode Backspace, visual `r`, charwise `p`, counted `r`, `~` and `gv` after an edit split clusters or panicked | `leaving_insert_mode_steps_back_over_a_whole_cluster` (main: panicked); `replace_mode_backspace_puts_back_the_whole_cluster` (main: 3 of 3); `replace_put_and_case_work_on_clusters` (main: 7 of 7, `vr-` on a ZWJ family gave five dashes); `gv_after_an_edit_follows_the_text` (main: panicked); `random_keys_over_hard_texts_never_panic_or_split_a_cluster` (main: 312 of 384 runs failed) |
| ZED-05, VSC-09 (Option and AltGr) | Exposed on Windows (Alt+Shift+digit and Alt+punctuation lost Meta), fixed (ADR 1197); Windows check | `ide-term` `keys::tests::alt_shift_digits_and_punctuation_stay_meta` (main: `[42]` for Alt+Shift+8, want `[27, 42]`); `vim::keys` tests (`<M-*>`) |
| ZED-06 (HEEx comments) | Exposed (`gc` nested `<%!-- <%!-- a --%> --%>`; the unit test asserted a wrong output), fixed (ADR 1198) | `ide-index` `editing::tests` HEEx cases (main: `<%!-- <%!-- a --%> --%>\n<%!-- b --%>`) |
| ZED-39 (LSP positions) | Exposed for edits between `\r` and `\n` (an insert there; a reload from CRLF to LF), fixed (ADR 1196) | `ide-lsp` `pos::tests::the_servers_text_follows_every_edit` (proptest; main: server `…€a\r\na`, editor `…€\ra\na`); `a_change_between_cr_and_lf_is_widened` |
| A recursive macro that never fails (no class) | Exposed (the replay kept the input; no message), fixed (ADR 1195) | `a_runaway_macro_stops_and_gives_the_keys_back` (main: no error); `esc_or_ctrl_c_interrupts_a_running_macro` (main: the replay ran to the end) |

### Batch V verdicts
Three findings from batch P's soak and the lead's merge checks (ADR 1171). Each was
Exposed; each test below failed on main's code (swapped back where the test needs this
branch's hooks) and passes now.

| Finding | Verdict after batch V | Test (how it failed on main) |
|---|---|---|
| Refresh Project ends terminals and the run without asking (data loss) | Exposed, fixed: it asks first while something works (ADR 1230) | journey `new-project`, step "refresh project while the terminal runs a command" (main's refresh: the question never came, the `sleep 600` terminal ended); `ide-proc/tests/unix.rs::pty_says_when_its_shell_runs_a_command`; `workspace_refresh::tests` |
| A closing panel takes the focus from a file just opened (Go to File after the fetch panel) | Exposed, fixed (ADR 1231): the next-frame focus check ran before the new editor was drawn | journey `new-project` with `IRIDIS_JOURNEY_LATE_FOCUS_CHECK` (main: "lib/f03a_app.ex active and focused: not reached within 60 s … focus=\"workspace\""); `workspace.rs` `focus_lost_tests::a_closing_view_never_takes_the_focus_from_an_editor_just_focused` (main: `!focus_lost(Some(&1), Some((&2, false)))` failed) |
| Two Experts build one engine cache at once; the loser says "ready" (ELS-style shared-cache race, like ELS-10) | Exposed, fixed for Iridis's own Experts (ADR 1232); another editor's Expert is not covered | gated `ide-lsp/tests/expert.rs::two_experts_build_one_engine_cache_in_turn` (main: 2 of 18 rounds lost the engine, "Engine build script exited with status: 1", definition never answered, nothing reported); `engine::tests`, `tests::a_second_session_on_the_cache_folder_waits_for_the_first_engine`, `tests::an_engine_failure_in_the_log_is_reported_and_frees_the_lock`, `services.rs::expert_state_tests::a_failed_engine_never_shows_as_ready` |

### Batch AO verdicts (review of batch AL)
A read-only review of batch AL found 4 items and an ordering question (`@:` inside a macro);
fixing the third found that the caret after `u` could stay on a line break. Each defect was
confirmed by a test that failed on main 808e794 (the new tests run before any fix, on main's
code and simulator with only the simulator's new read-only, tab-click and definition
helpers) and passes now. Every case
runs with engine and native typing, on LF and CRLF text; expected texts are Vim 9.1's, run
as a program under tmux. Tests are in `crates/ide-ui/src/vim/tests/hao.rs`.

| Class | Verdict after batch AO | Test (how it failed on main) |
|---|---|---|
| VIM-07 (marks, jumps, `gv` on a read-only tab) | Exposed (a refused `dd` above `'a` moved it a line; no `E21`), fixed (ADR 1421) | `marks_jumps_and_gv_stay_when_a_read_only_tab_refuses_the_edit` (main: 36 of the first 36 runs; `jjma`, `ggdd'a` went to `b`); the random-keys test toggles read-only |
| VIM-07 (a tab switch after `<C-o>:w`) | Exposed (the other tab started in insert mode: `x` typed `x`), fixed (ADR 1422) | `a_later_tab_switch_after_a_ctrl_o_command_that_stayed_is_normal_mode` (main: failed, `x¦xyz <INSERT>` for `¦yz`); founder step "hardening AO" |
| VIM-07 (`u` after Backspaces the editor joined) | Exposed (the changes before it were folded into its step: `uu` gave `x`, Vim `xQ`), fixed by counting the editor's undo steps (ADR 1420) | `u_after_a_change_with_joined_backspaces_keeps_the_changes_before_it` (main: 20 of 32); oracle `undo_after_changes_that_pass_their_start_matches_vim` (21 Vim results); journey `vim-mode` step "u after Backspaces the editor joined, …" |
| VIM-07 (a macro run that came back to its start) | Exposed (the run took three `u`), fixed (ADR 1420) | `a_macro_run_that_comes_back_to_its_start_is_one_undo_step` (main: 16 of 24); the same journey step |
| VIM-07 (`@:` in a macro or after `<C-o>`) | Exposed (ran after the macro's later keys), fixed (ADR 1423) | `at_colon_in_a_macro_runs_where_it_stands` (main: 8 of 8) |
| VIM-07 (the caret after `u` at a line's end) | Found while fixing ADR 1420 (`ab¦`, Vim `a¦b`), fixed (ADR 1424) | `u_that_takes_back_text_at_a_line_end_leaves_the_caret_on_a_character` (12 of 20 with the fix's line removed) |
| Known differences | New: the caret after `u` when the change began elsewhere on the line; a refused `d` still writes the register; Edit → Undo mid-insert can leave the insert as more than one step | `docs/alpha/vim-mode.md` |

### Batch AL verdicts (review of batch AH)
A read-only review of batch AH found 7 items; the random-keys test, with batch AL's keys,
found two panics from before (a counted `R` ending in a line break at the text's end, a
block's keywords next to a wide character), and fixing finding 7 found that a mapped IDE
action never ended `<C-o>`. Each defect was confirmed by a test that failed on main e655727
(the branch's tests against main's `vim/engine.rs`, `vim/insert.rs`, `vim/ops.rs`,
`vim/text.rs`, `vim/textobj.rs` and `editor/vim_keys.rs`) and passes now. Tests are in
`crates/ide-ui/src/vim/tests/hal.rs` unless named otherwise.

| Class | Verdict after batch AL | Test (how it failed on main) |
|---|---|---|
| VIM-11 (`.` of `R` on a shorter line) | Exposed (the line break and the next line were replaced), fixed (ADR 1390) | `dot_of_r_on_a_shorter_line_keeps_the_line_break_and_the_next_line` (main: 28 of 32, `Rabcd<Esc>j0.` on `wxyzw\nqr\nst` gave `abcdw\nabc¦dt`); property test `dot_of_any_replace_changes_only_its_own_line` (main: 52 runs); journey `vim-mode` step "<C-o> then a long macro, and . of R on a shorter line" (main: failed) |
| VIM-07 (`u` after a change that came back to its start) | Exposed (text typed and deleted came back: `¦azabc`), fixed (ADR 1391) | `u_after_a_change_never_brings_back_text_it_typed_and_deleted` (main: 26 failed) |
| VIM-07 (a multi-line put after `<C-o>`) | Exposed (the insert started after the text), fixed (ADR 1392) | `a_multi_line_put_after_ctrl_o_starts_the_insert_before_it` (main: 32 of 40); `hah::ctrl_o_commands_match_vim`, 30 more Vim results (main: 32 of 560) |
| VIM-07 (`<C-o>` then a long macro: perf) | Exposed (quadratic: 54.8 s against 0.31 s alone), fixed (ADR 1393) | `ctrl_o_then_a_long_macro_takes_as_long_as_the_macro` (bound `plain × 4 + 2 s`); journey `vim-mode`, `<C-o>20000@a` timed beside `20000@a` |
| VIM-07 (`'.`, `'^` after a counted insert or `R`) | Exposed (past the copies), fixed (ADR 1394) | `marks_after_a_counted_insert_or_r_are_where_vim_puts_them` (main: 80 failed) |
| VIM-07 (`<C-o>@a` of a macro with `<C-o>` or an insert) | Exposed (keys lost, `QxaZbcd`; no insert after the macro's own), fixed (ADR 1393) | `ctrl_o_then_a_macro_with_inserts_of_its_own_comes_back_to_the_insert` (main: 14 failed); the random-keys test checks frames against markers after every key |
| VIM-07 (`<C-o>` then a command that opens a tab; `<C-o>gd`) | Exposed (normal mode in the new tab: `Z` ran as a command; `<C-o>gd` never came back to insert), fixed (ADR 1395) | `ctrl_o_then_a_command_that_opens_another_tab_goes_on_inserting_there` (main: failed, `¦xyz\nwv` for `¦Zxyz\nwv`); founder step "Vim Ctrl-o (hardening AL)" |
| VIM-11 (panics found by the random keys) | Exposed (an edit whose end came before its start; a slice inside `🇩`), fixed (ADR 1396) | `a_counted_r_ending_in_a_line_break_at_the_end_of_the_text` (main: 12 of 12 panicked); `a_keyword_block_next_to_a_wide_character_never_panics` (main: panicked) |
| Known differences | Kept: `<C-r>` right after a change that came to nothing (gpui-base cannot drop redo); `u` after such a change one fewer than Vim; new: `'.` after `2iaé` | `docs/alpha/vim-mode.md` |

### Batch AH verdicts
A read-only review of batch AE found 7 items; fixing them found two more (`<C-o>` then `.` or
a macro, and a jump inside a character, by the random-keys test). Each defect was confirmed
by a test that failed on main b7975ba (the branch's tests against main's `vim/engine.rs`,
`vim/insert.rs`, `vim/ops.rs`, `vim/text.rs` and `editor/vim_keys.rs`) and passes now. Tests
are in `crates/ide-ui/src/vim/tests/hah.rs` unless named otherwise.

| Class | Verdict after batch AH | Test (how it failed on main) |
|---|---|---|
| VIM-07 (`<C-o>` at the line's end) | Exposed (the insert started before the last character after `D`, `dw`, `$`, a put; from past the end the caret stayed past it for the command), fixed (ADR 1350) | `a_ctrl_o_command_that_ends_at_the_line_end_starts_the_insert_after_it` (main: 100 of 132, `ia<C-o>Db<Esc>` gave `ba`); `ctrl_o_commands_match_vim`, 110 Vim results (main: 204 of 440); journey `vim-mode` step "<C-o> at the line's end, <C-o>: and <C-o>o" (main: 8 of 8, `zq` for `qz`) |
| VIM-07 (`<C-o>:`, `<C-o>/`) | Exposed (normal mode after the command line, badge `(INSERT)`, typed text ran as commands), fixed (ADR 1351) | `ctrl_o_then_a_command_line_returns_to_insert_mode` (main: 40 of 40) |
| VIM-09 (an input method after `<C-o>`) | Exposed (its text was taken as the insert's starting text: `.` and `u` missed it), fixed (ADR 1352); the simulator now syncs as the app does | `text_an_input_method_commits_right_after_ctrl_o_is_part_of_the_insert` (main: 20 of 24); founder step "Vim Ctrl-o (hardening AH)" |
| VIM-07 (`<C-o>` with its own insert) | Exposed (badge `(INSERT)` in normal mode, Esc kept from the IDE), fixed (ADR 1353) | `a_ctrl_o_command_that_starts_its_own_insert_ends_with_its_esc`; `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` (main: 186 runs) |
| VIM-11 (a count on `R`) | Exposed (ignored), fixed (ADR 1354) | `a_count_on_r_repeats_the_text_replacing` (main: 32 of 36) |
| VIM-07 (`".`, `'.` after an empty insert) | Exposed (emptied and moved), fixed (ADR 1355) | `an_empty_insert_after_ctrl_o_keeps_the_dot_register_and_mark` (main: 28 of 40) |
| VIM-11 (Replace `<C-u>`, the undo cap) | Exposed (1200 steps for 600 characters; the collapse failed and `u` brought one back), fixed: one edit, amends ADR 1321 (ADR 1356) | `ctrl_u_in_replace_mode_after_many_characters_is_one_edit` |
| VIM-07 (`<C-o>` then `.` or `@a`; found here) | Exposed (their keys were typed as text), fixed (ADR 1357) | `ctrl_o_then_dot_or_a_macro_runs_their_keys_as_commands` (main: 20 of 20) |
| VIM-11 (graphemes: a jump inside a character; found by the random keys) | Exposed (a caret inside 👍 handed to the editor), fixed (ADR 1358) | `a_jump_back_never_lands_inside_a_character` |
| Known differences | Listed: `<C-o>.` repeats the text typed before `<C-o>`; `u` after a change that came to nothing | `docs/alpha/vim-mode.md` |

### Batch AE verdicts
A read-only review of batch AB found 5 items; fixing the first found one more (Replace mode's
`<C-w>`/`<C-u>`) and a simulator gap. Each defect was confirmed by a test that failed on main
f6cd33a (the branch's tests against main's `vim/engine.rs`, `vim/insert.rs` and
`editor/vim_keys.rs`) and passes now. Tests are in `crates/ide-ui/src/vim/tests/hae.rs`
unless named otherwise.

| Class | Verdict after batch AE | Test (how it failed on main) |
|---|---|---|
| VIM-11 (Replace mode, Backspace after a move) | Exposed (the stacks of replaced and joined clusters were kept across arrow keys, `<C-o>`, clicks and jumps, so Backspace wrote them over the user's text; `<C-o>` came back in insert mode), fixed (ADR 1320) | `backspace_in_replace_mode_after_the_caret_moved_only_moves` (main: 76 of 88, `RX<Right><BS>` gave `Xacd`, an accent then `<Right><BS>` gave `éebc`); journey `vim-mode` step "Backspace after a move in Replace mode only moves" |
| VIM-11 (Replace mode's `<C-w>`, `<C-u>`; found here) | Exposed (they deleted the typed text, the replaced characters were gone, and a later Backspace wrote a stale one over text), fixed (ADR 1321) | `ctrl_w_and_ctrl_u_in_replace_mode_put_back_what_was_replaced` (main: 28 of 28, `RXY<C-w>` on `xx abcd ef` gave `xx cd ef`) |
| VIM-07 (`.` after `<C-o>`) | Exposed (the insert started again where the caret was before `<C-o>u`'s undo, the undo's event was taken for typing, and `.` kept the command the insert began with: it deleted text the insert never touched), fixed (ADR 1322) | `dot_after_an_insert_with_ctrl_o_repeats_only_what_was_typed_after_it` (main: 32 of 40, `Ac<C-o>ud<Esc>j.` turned `wv` into `wd` and a line break); `dot_after_ctrl_o_never_deletes_text_the_insert_did_not_touch` (main: 242 of 648) |
| Docs: the caret inside a cluster | Exposed (vim-mode.md said the cursor never rests inside one; ADR 1293 lets Replace mode's own caret), fixed | `docs/alpha/vim-mode.md` |
| VIM-02 (macros), the focusing click on macOS | Kept by decision: it moves the caret or acts like any click (gpui-fast-macos marks it `first_mouse`, nothing reads that) (ADR 1324) | founder step "Vim macros and Replace mode (hardening AE)" in README-macos.md |
| Test harness (simulator undo steps; found here) | The simulator coalesced Backspace into typing, making a step that changed nothing, so its collapse failed and lost text the app keeps; fixed in the simulator (ADR 1323) | `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` with the new keys |
| Standing defence | The random-keys test moves the caret inside Replace sessions (arrows, `<C-o>l`, `<C-o>u`, a click) and checks that a Backspace right after leaves the text as it was; it also types `<C-w>`, `<C-u>` and `<C-o>` inserts followed by `.` | `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` (main: 32 of 384) |

### Batch AB verdicts
A read-only review of batch Z found 4 defects. Each was confirmed by a test that failed on
main 7104cd3 and passes now. Tests are in `crates/ide-ui/src/vim/tests/hab.rs` unless named
otherwise.

| Class | Verdict after batch AB | Test (how it failed on main) |
|---|---|---|
| VIM-02 (macros), sliced runs | Exposed (a run's own deferred IDE action moved the caret at a slice's pause, taken for a click: "Macro interrupted"; a click outside the editor did not stop a run), fixed (ADR 1290) | journey `vim-mode` steps `macro_action` (main: 12 of 300 runs) and `macro_click_outside` (main: 1,215 of 20,000 runs, still going) |
| Marks (`:help mark-motions`), adapter event order | Exposed (the engine's `u` and `<C-r>` made events nobody expected, so the rest of the run matched one place off), fixed (ADR 1291) | `undo_and_redo_in_one_run_leave_what_the_keys_typed_one_at_a_time_leave` (main: 30 of 44); `a_macro_with_undo_in_it_keeps_marks_and_one_undo_step` (main: 4 of 28) |
| Marks, IDE edits after the keys | Exposed (a collapse of more than 1,000 steps expected events for undos that found nothing; an IDE edit after it was passed over), fixed (ADR 1292) | `an_ide_edit_after_a_collapse_that_could_not_reach_the_start_moves_marks` (main: 4 of 4) |
| VIM-11 (Replace mode, clusters) | Exposed (a lone regional indicator before `X🇺` snapped the caret, so the next character and Backspace acted on the wrong one; a character joining a cluster from before `R` could not be taken back), fixed (ADR 1293) | `replace_mode_after_a_lone_regional_indicator` (main: 14 of 14); `replace_mode_lone_regional_indicators_then_backspaces_give_the_text_back` (main: 62 of 168) |
| Standing defence | The random-keys test slices native runs and delivers `]d`'s caret move at the end of the update; it types undo inside macros and lone regional indicators, in Replace mode too | `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` |

### Batch Z verdicts
A read-only review of batch U found 5 defects; writing their tests found one more. Each of the
first four, and the sixth, was confirmed by a test that failed on main 148ed63 and passes now;
the fifth is platform-only and was confirmed by reading gpui-fast's macOS input code. Tests are
in `crates/ide-ui/src/vim/tests/hz.rs` unless named otherwise.

| Class | Verdict after batch Z | Test (how it failed on main) |
|---|---|---|
| VIM-11, VIM-04 (Replace mode, input methods) | Exposed (a committed cluster of several characters replaced one character each; a typed combining mark too), fixed (ADR 1270) | `replace_mode_takes_a_cluster_of_several_characters_as_one` (main: 48 failed, `ef` for `abcdef` with the family then Backspace); `replace_mode_then_as_many_backspaces_gives_the_text_back` (main: every multi-character input failed) |
| Marks (`:help mark-motions`), adapter event order | Exposed (`.` of `cw`: marks followed a collapse's undo; mark inside 漢, `` d`a `` panicked), fixed (ADR 1271) | `marks_after_dot_of_cw_in_a_file_with_a_collapse` (main: 4 panicked) |
| VIM-07, VIM-04 (`.` after an input method's commit) | Exposed (a commit matching the text after the caret was narrowed right of it and dropped from `.` and counts), fixed (ADR 1272) | `dot_and_counts_after_a_commit_next_to_matching_text` (main: 36 of 44 failed, `xa¦bay` for `3i` of `ab`) |
| VIM-07 (`.` after typing next to matching text; found here) | Exposed (`a` typed before `a` recorded as "replace one with `aa`", so `.` overwrote the next character), fixed (ADR 1272) | same test, "typed" cases (main: `.` on `xy` gave `aay`, not `axy`) |
| VIM-02 (macros), sliced runs | Exposed (a click mid-run moved where the rest of the run edited; a commit in insert mode went ahead of the macro), fixed (ADR 1273) | journey `vim-mode` click step (main: "the macro went on at the clicked line 16") |
| VIM-04 (composition in Replace mode) | Plausible on macOS (Enter during a composition reached Vim when no marked text was shown), confirmed by reading `gpui-fast-macos`; Windows and Linux route by their own composition state. Fixed (ADR 1274); Mac and Windows checks | founder steps "Vim Replace mode with an input method (hardening Z)" |
| Standing defence | The fuzz test also commits clusters (ZWJ family, skin tone, flag, accent, CJK, `a`, `é`), in Replace mode too | `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` |

### Batch U verdicts
The review of batch R found 7 bugs; the Vim test simulator, made to send edits in the app's
order (ADR 1220), found 4 more. Each was confirmed by a test that failed on main 49924b6
(the new simulator run over main's engine and editor code) and passes now. Tests are in
`crates/ide-ui/src/vim/tests/hu.rs` unless named otherwise.

| Class | Verdict after batch U | Test (how it failed on main) |
|---|---|---|
| VIM-07, VIM-08 (`.` repeats what was inserted) | Exposed again, fixed (ADR 1221): an IDE edit mid-insert left the start and the starting text out of step; Backspace past the start moved the start | `an_ide_edit_mid_insert_leaves_what_dot_repeats` (main: 20 failed, `xy = 1\nxy¦zq`); `backspace_past_the_insert_start_then_dot` (main: 14 failed, `ayc\nab¦y`); journey `crlf-line-endings` (Backspace then `.`) |
| VIM-05, ZED-10 (CRLF) | Exposed again, fixed (ADRs 1222, 1223): `o` then `.` and `3o` joined lines; putting back the same text in a mixed file looped without end; `u` after `dd` came back | `o_then_dot_and_a_counted_o_in_a_crlf_file` (main: 16 failed, `a\r\nx\r\n\r\n¦xx\r\nb`); `hr::every_case_table_gives_the_same_result_on_crlf_text` (main: 5 of 475); `putting_back_the_same_text_in_a_mixed_file_settles` (main: never settled); `undo_bringing_back_a_bare_lf_line_stays_undone` (main: `b\r\nc`); journey `crlf-line-endings` (main: "o then k. made two lines" not reached) |
| VIM-22 (held keys) | Exposed again in the app's order, fixed (ADR 1226) | `k2::mapping_counts_noremap_and_held_keys` (main, honest simulator: `j¦xab` for `a¦xjb`) |
| VIM-04 (input methods) | Exposed in Replace mode and for marks, fixed (ADRs 1227, 1229); Mac and Windows checks | `replace_mode_takes_an_input_methods_text_as_typed` (main: 10 failed, `¦漢abc`); `an_input_methods_commit_in_insert_mode_keeps_marks` (main: `gv` gave `¦漢ab\ncd\nef`) |
| VIM-11 (Replace mode) | Exposed (Enter then Backspace), fixed (ADR 1227) | `replace_mode_enter_then_backspace` (main: 6 failed, `¦xabc`) |
| Block `$A` repeated (no class) | Exposed, fixed (ADR 1225) | `dot_after_a_block_append_at_line_ends_leaves_the_caret_on_the_text` (main: 12 failed, caret on the break) |
| VIM-02 (macros) | Exposed (a long macro froze the window; Esc could not reach it), fixed (ADR 1228) | journey `vim-mode` long-macro step (main: no reply to `type b` within 90 s during `20000@b`) |
| ZED-06 (HEEx comments) | Exposed (two comments around markup unwrapped as one), fixed (ADR 1224) | `ide-index` `editing::tests::two_comments_around_markup_are_not_one_comment` (main: `a --%> <p>x</p> <%!-- b`) |
| Standing defence | The fuzz test also types Backspace before the start then `.`, `o` then `.`, `3o`, Replace-mode Enter and Backspace, and IDE edits between keys (ADR 1220) | `hr::random_keys_over_hard_texts_never_panic_or_split_a_cluster` |

### Batch X verdicts
The other ways of leaving a folder (ADR 1230's "Not done") and two findings of the review
of batches V and W. Each was Exposed; each test failed on main's code (swapped back where
the test needs this branch's hooks: the `open-folder` driver command) and passes now.

| Finding | Verdict after batch X | Test (how it failed on main) |
|---|---|---|
| The window's × ends a running terminal command, the app, tests, the debugger or a fetch without asking (data loss) | Exposed, fixed (ADR 1250) | journey `leave-asks-first` run 1 (main: "the quit question: the app exited (exit status: 0) while waiting"; the `sleep 600` ended) |
| Open Folder (and the outline's project links, New Project's folder) ends the same work without asking | Exposed, fixed (ADR 1250) | journey `leave-asks-first` run 1, Open Folder alone (main: "Open Folder asks first: not reached within 60 s", the other folder open at once) |
| Quit with work running asks only about unsaved files; two questions would be needed | Exposed, fixed: one question names both (ADR 1250) | journey `leave-asks-first` runs 2 and 3 (main: "the quit question: not reached within 60 s", only GPUI's unsaved-files prompt); `workspace_leave::tests`, `workspace_refresh::tests::every_way_of_leaving_names_itself` |
| Open Recent | Immune: Iridis has no recent-folders command | the command list (`actions.rs`) and the macOS menu (`macos.rs`) have no recent-folders command; the only "recent" is Git Log's alias |
| A background job, `exec cmd` or a shell without job control reads as idle (review finding 1) | Exposed, fixed (ADR 1251) | `ide-proc/tests/unix.rs::pty_counts_background_exec_and_no_job_control_commands` (main: "not counted as running a command: [\"background job\", \"exec\", \"no job control\"]") |
| A rename reported while a tab's read is in flight is dropped; the tab says deleted and a save recreates the old name (review finding 2) | Exposed, fixed (ADR 1252) | journey `rename-during-read` (main: "the tab follows the rename: not reached within 60 s", the tab on `account.ex`, deleted on disk) |

### Batch AM verdicts (review of batch AK)
Each finding was verified first. "Main" is main's code (3e7996d): its `ide-doc` with only
this branch's new tests (`tests/strays.rs`, the trash setter left out), or its driver build
with only this branch's test hook (`IRIDIS_JOURNEY_MOVE_IN_SAVE`) run by the new crash case.
No case-insensitive file system is available without root here (no FUSE `ciopfs`), so the
case-only rename is simulated by a linked folder, as the reviewer did.

| Finding | Verdict after batch AM | Test (how it failed on main) |
|---|---|---|
| 1. The stray check removes the only copy when the old and new names are the same file (case-only rename on APFS/NTFS, an alias path) | Confirmed in `ide-doc` (latent in the app), fixed (ADR 1400): a save records the identity of the file it wrote; a stray is put away only if the old name is a regular file with that identity and one name, the new path is not that file, and it holds exactly the save's bytes and time | `tests/strays.rs::the_moved_file_under_its_old_name_is_never_put_away` (main: "the only copy was removed") |
| 2. A file the user leaves at the old name is removed (a hard link, a symlink, a fresh file with the same bytes and a coarse time) | Confirmed, fixed with 1 (ADR 1400); a stray of ours now goes to the trash, never `remove_file`, and is left and reported when the trash cannot take it | `a_hard_link_left_at_the_old_name_is_kept` (main: "the user's hard link a.ex was removed"), `a_symlink_left_at_the_old_name_is_kept` ("the user's link a.ex was removed"), `a_fresh_file_with_the_strays_bytes_and_time_is_kept` ("a file someone wrote at a.ex was removed") |
| 3. Save As, then an older Ctrl+S finishing, removes the original | Confirmed (API only), fixed (ADR 1401): saves are numbered at capture; one captured before a recorded Save As records and moves nothing | `an_older_save_ending_after_a_save_as_leaves_the_original` (main: "the original a.ex was removed") |
| 4. A restamped save inherits `save_as` and puts the document back at a moved Save As's name | Confirmed (API only), fixed (ADR 1404): the restamped result takes its kind from its own job | `a_restamped_save_is_not_a_save_as` (main: "the document went back to c.ex") |
| 5. A move inside the save's write (under ~50 ms before its rename) is never followed: the watcher drops the pair once the old name exists again; FSEvents never pairs | Confirmed, fixed (ADR 1402) on Linux and macOS: the safe writer holds the original while it writes and, after its rename, sees that it still has a name and where; the tab follows a move within the project. Windows: unchanged (founder check) | `ide-doc` `a_move_inside_the_write_is_seen_by_the_save` (main: "the document stayed at a.ex"); crash case `move-mid-save`, 20 ms hold (main with only the hook: "the tab did not end clean at the new name (at money.ex, dirty false); a file is left at the old name (holding the saved text); the moved file lacks the saved text") |
| 6. A second move during the follow-up: the settle drops a third `Moved`; `Document::save` drops a second with `let _` | Plausible on main (neither could see a second move there), reachable with 5; fixed (ADR 1403): both chase up to `MOVES_CHASED` (8), then say so, nothing recorded or removed | `a_file_that_moves_twice_during_a_save_is_chased` (main: the document stayed at `a.ex`), `a_file_that_keeps_moving_is_chased_a_bounded_number_of_times` |

### Batch AK verdicts (review of batch AI)
Each finding was verified first. "Main" is main's code (e655727): its driver build run by
this branch's crash cases (and, for the in-app move during a save, main's build with only
this branch's test hook), its `ide-doc` with only this branch's new tests, or main's code
under the new unit test.

| Finding | Verdict after batch AK | Test (how it failed on main) |
|---|---|---|
| 1. A save that ends after its file moved puts the document back on the old path (snapshot, next save); a write that lands after the move leaves a stray file at the old name | Confirmed (older code), fixed (ADRs 1380, 1382): only a Save As moves a document; a moved save records nothing and is made again where the file is (no write if the move took the bytes), our stray removed if still exactly ours; a save that failed because the file moved first is made there without a question; a rename the watcher reported during the save is followed when it ends | `ide-doc` `a_save_finished_after_its_file_moved_keeps_the_new_path` (main: "doc path after finish_save: Some(…/a.ex)"), `a_save_written_after_its_file_moved_leaves_no_stray_file` (main: the same, `a.ex` made again); crash case `rename-mid-save` (main: "the save asked a question or never ended (dirty true); the renamed file lacks the saved text; the next start offered unsaved text for a saved file"; main with only the new hook: the tab stayed at `money.ex`, made again with the saved text, next to `money_renamed.ex` with the old text) |
| 2. Windows: the budget's exit at once is `ExitProcess`, whose DLL process-detach can hang on a lock a killed thread held | Plausible (Microsoft's `ExitProcess` documentation), fixed (ADR 1381): `TerminateProcess` on Iridis itself | Windows only: xwin clippy; founder steps in `README-windows.md` ("Review of the system end (hardening AK)") |
| 3. The slow-save hook never puts a save in flight that the system end must wait for | Confirmed, fixed (ADR 1383): the save is held inside its write with its lock taken (`ide-write`'s before-rename hook, driver builds only); the settle logs its wait | crash case `sigterm-mid-save` (main: "the save was never held inside its write; the end settled no save in flight; the held save never finished its write", `SIGTERM` to exit 0.20 s; now the end waits ~1.8 s for the save mid-write, exit 0, the newer text offered with no warning) |
| 4. The quit guard's stripper misses byte and C raw strings (`br"\"` hides the code after it) | Confirmed (test-only), fixed (ADR 1384) | `system_end::tests::the_quit_guard_sees_every_spelling` (main's stripper blanked `cx.quit()` after `br"\"`, `br#"x\"#` and `cr"\"`: 0 found, 1 expected) |

### Batch AI verdicts (review of batch AF)
Each finding was verified first. "Main" is main's code (3fee10b): its driver build with only
this branch's new crash cases and test hooks (`IRIDIS_JOURNEY_STALL_END`,
`IRIDIS_JOURNEY_SLOW_SAVE_MS`), its `ide-doc` with only this branch's new tests, or main's
code run by the new unit test.

| Finding | Verdict after batch AI | Test (how it failed on main) |
|---|---|---|
| 1. A dirty file moved or renamed still counts as kept, but its snapshot names the old path: the next start offers it as deleted, Restore makes the old file again | Confirmed (older than AF), fixed (ADR 1360): `set_path` marks the snapshot stale, the next tick rewrites it | `ide-doc` `a_moved_document_snapshot_names_its_new_path` (main: "snapshot path after move = Some(…/a.ex) (doc now at …/b.ex)"); crash case `rename-mid-edit` (main: "10 s after the rename the snapshot still named the old path; the text was restored for …/money.ex, not the renamed file; Restore and save made the old file again") |
| 2. A save in flight at a system end leaves a false "changed on disk since" at the next start | Confirmed (new in AF; the store was also closed before the settle, so the save was never recorded), fixed (ADR 1361): the save finishes into its document, its snapshot is written again with the saved stamp | `ide-doc` `a_save_finished_after_the_snapshot_leaves_no_disk_change` (main: `disk_changed` Some(true)); crash case `sigterm-mid-save` (main: "the next start said the file changed on disk since … though only Iridis's own save changed it") |
| 3. Both ways out (the budget, Ctrl+C again) go through the logger's lock | Confirmed, fixed (ADR 1366): a bounded last word on its own thread, without the lock, then `_exit`; the signal thread never logs | `system_end::unix::tests::the_budget_exits_while_a_log_write_is_stuck` (main's way out: "the budget did not exit in 10 s while a log write was stuck") |
| 4. Ends with no signal (the display gone, Windows' end of session, the driver's quit) have no time limit; a blocking `send` into a full writer queue | Confirmed with a test hook (by reading for a real hung save), fixed (ADR 1365): every system end arms the 4 s budget; clean documents close without waiting (ADR 1363) | crash case `display-gone-hung-save` (main: "the exit took 20.2 s after the display going away; exit status 0, expected code 1"); `ide-doc` `close_without_waiting_does_not_wait_for_a_stuck_writer` |
| 5a. An older version's failed snapshot stops the current one | Confirmed, fixed (ADR 1362): failures per (document, version) | `ide-doc` `snapshot_all_retries_at_the_current_version_after_an_older_write_failed` (main: the current text never written, `snapshot_all` false) |
| 5b. Kept tabs (`held/`) count as kept once queued | Confirmed by reading (no acknowledgement existed), fixed (ADR 1364): the writer acknowledges keeps, only written ones count | `ide-doc` `a_held_text_counts_only_once_written` (new API; main had nothing to count) |
| 5c. The quit guard misses a URL's `//`, aliases, `<App>::quit`, and flags comments, strings, `terminal.quit()` | Confirmed, fixed (ADR 1367): comments and literals blanked, every quit on a line, `::quit` after any path | `system_end::tests::the_quit_guard_sees_every_spelling` (main's matcher wrong on 6 of 7 new spellings) |
| 6. Gaps: Ctrl+C again during an end; the budget during a keep that hangs | Covered now (passed on main too: the signal path had both) | crash cases `sigint-again-mid-end` (exit 130 at 1.6 s, the newest text offered) and `sigterm-hung-keep` (exit 143 at 4.1 s, nothing torn, the last snapshot offered whole) |

### Batch AF verdicts (review of batch AC)
Each finding was verified first. "Main" is main's code (d0ffff7): its driver build run by
this branch's new crash cases, and its `ide-doc` with only this branch's new tests.

| Finding | Verdict after batch AF | Test (how it failed on main) |
|---|---|---|
| 1. Closing the terminal Iridis was started from loses the newest text: bash's `SIGHUP` and the kernel's arrive ms apart, and "a second signal exits at once" took the second | Exposed, fixed (ADR 1330): once ending, `SIGHUP` and `SIGTERM` are ignored; only `SIGINT` 1 s or more after the first exits at once | crash cases `sighup-twice-mid-edit` and `sigterm-then-sighup-mid-edit` (main: "the app ended by the signal itself (exit status: 129); the next start offered no unsaved text"); `terminal-closed-mid-edit`, `bash -i` in a pty (main: the same in 2 runs of 3); `system_end::unix::tests::only_ctrl_c_pressed_again_exits_at_once` |
| 2. More than 16 dirty files: 16 kept, and the log said all | Exposed, fixed (ADR 1331) | `ide-doc` `snapshot_all_writes_every_dirty_document_past_the_queue` (main: "snapshot_all said true; 16 of 40 on disk"); crash case `sigterm-many-dirty`, a project-wide replace in 40 open files (main: "17 of 40 unsaved files kept for the next start") |
| 3. Two windows: the first one releases the shared recovery folder before the second writes; failed writes counted as kept | Latent (one workspace window per process), fixed (ADR 1332): released once after every window. A failed write counted as kept: exposed, fixed | `ide-doc` `snapshot_all_reports_a_write_that_failed` (main: "snapshot_all said the text was written; on disk: false") |
| 4. The snapshots' 1.5 s is per window and can be waited twice; a hung save in flight blocks them | Confirmed for the double wait, plausible by reading for the save; fixed (ADR 1333): one deadline, snapshots before the settle | `ide-doc` `snapshot_all_waits_at_most_its_timeout` (main: "snapshot_all(500ms) took 1.000299887s") |
| 5. The quit guard sees only `cx.quit()`; the UI driver's own quit counts as a system end | Guard: exposed (main's matcher finds 1 of 6 spellings), fixed (ADR 1334). Driver quit: kept as a system end, documented (no hook tells it apart; the safe side) | `system_end::tests::the_quit_guard_sees_every_spelling` |

### Batch AC verdicts (the system ends Iridis; review of batch AA)
"Main" is main's code (709f94b) with only this branch's new crash cases.

| Class | Verdict after batch AC | Test (how it failed on main) |
|---|---|---|
| `SIGTERM` (logout, `kill`, `docker stop`): text typed in the last second or two | Exposed, fixed (ADR 1300) | crash case `sigterm-mid-edit` (main: "the restored text lacks `# hac typed just before the SIGTERM`"; the app ended by signal 15) |
| `SIGTERM`: a settings change waiting for `settings.lock` | Exposed, fixed (ADR 1300) | `sigterm-mid-edit` (main: "settings.txt lost the zoom step (ui.font_size None, was 13)") |
| `SIGTERM`: owned processes (BEAMs, PTYs, Expert) left running | Covered by the crash reaper (ADR 0211); with the fix the quit hooks stop them | `sigterm-mid-edit` (main and now: "every owned process gone" within 2 ms of the exit, 21 processes) |
| `SIGTERM`: a half-written file | Immune (every writer uses a temporary name) | `sigterm-mid-edit` checks the project byte for byte and the data folder for temporary files (main and now: none) |
| `SIGHUP` (the terminal that started Iridis closed) and `SIGINT` | Exposed, fixed (ADR 1300); a signal ignored at start (`nohup`) stays ignored | crash case `sighup-mid-edit` (main: "the next start offered no unsaved text"); `system_end::unix::tests::a_signal_ignored_at_start_stays_ignored` |
| The display going away under Iridis (an X11 logout) | Exposed, fixed (ADR 1300): a quit GPUI starts by itself is a system end | crash case `display-gone-mid-edit` (main: "the next start offered no unsaved text") |
| Windows sign-out, restart, shutdown (`WM_ENDSESSION`) | Exposed by reading (gpui-fast-windows 0.1.23 runs its quit hooks, nothing kept the text), fixed (ADR 1300) by the same unmarked-quit path; asking first is not done | `system_end::tests` (Linux); xwin clippy; founder steps "When the system ends Iridis (hardening AC)" in `docs/demo/README-windows.md` |
| macOS `SIGTERM` | Fixed with Linux (ADR 1300) | `check-macos`; founder steps in `docs/demo/README-macos.md` |
| AA review A: a Dock quit or logout asks in a window nobody sees (hidden, minimized, behind) | Exposed by reading (nothing activates the app or window), fixed (ADR 1301) | `check-macos`; founder steps 1–2 in "When the system ends Iridis (hardening AC)", `README-macos.md` |
| AA review B: a quit question closed in code leaves the OS quit unanswered | Exposed by reading (gpui-component's `close_dialog` skips `on_close`; latent), fixed (ADR 1301) | `workspace_leave::tests::a_question_closed_unseen_is_settled_once` |

### Batch AA verdicts (review of batches X and Y)
Each finding was verified first. "Main" is main's code (7104cd3) with only this branch's
test additions (the journeys' new steps, the tests' shortened engine times).

| Finding | Verdict after batch AA | Test (how it failed on main) |
|---|---|---|
| AA-1 (macOS: Quit from the Dock, logout, restart and a quit Apple event skip the question) | Exposed by reading (gpui-fast-macos 0.1.23's delegate has no `applicationShouldTerminate:`), fixed (ADR 1280): the method is added at startup and answers `NSTerminateLater` for a quit Apple event only; Mac check. Windows (`WM_QUERYENDSESSION` answered TRUE by GPUI) and Linux (no session-manager protocol, no `SIGTERM` handler) have the same gap: recorded, not changed | `cargo xtask check-macos` (type-checks and clippies it); founder steps "Review of batches X and Y (hardening AA)" in `docs/demo/README-macos.md` |
| AA-2 (a rename followed after a held read lands on a name that no longer exists; a save makes a stray file) | Exposed, fixed (ADR 1282) | journey `rename-during-read`, second part (main: "the tab follows both renames: not reached within 60 s", the tab on `account_b.ex`, "deleted on disk false") |
| AA-3 (a retaken engine lock is kept when the restarted engine fails too) | Exposed, fixed (ADR 1281) | `ide-lsp` `tests::a_second_failed_engine_start_lets_the_retaken_lock_go` (main: "timed out waiting for ready") |
| AA-4 (the CPU signal reads a busy multi-process build as idle when a worker ends between samples) | Exposed, fixed (ADR 1281): reaped children's times counted, a falling total is busy | `engine::tests::a_falling_cpu_total_is_busy` (main: failed at "a worker ended between samples"); `watchdog::tests::stat_ticks_count_reaped_children` (main's sum: `Some(300)` for `Some(1800)`) |
| AA-5 (a second Quit, ×, or Open Folder while a leave question is open stacks another question and writes the session again) | Exposed, fixed (ADR 1283) | journey `leave-asks-first` part 3 (main: "2 more question(s) while the quit question was open"); `workspace_leave::tests::one_way_of_leaving_at_a_time` |
| AA-6 (false "busy": prompt helpers, wrapped shells, `/bin/sh` → `dash`) | Partly exposed. A Nix `.<shell>-wrapped` root: fixed (ADR 1284). `/bin/sh` → `dash`: not on Linux (`comm` is `sh`, checked); on macOS `/bin/sh` `exec`s bash, not done. Prompt helpers (`gitstatusd` under zsh subshells, zsh-async workers): kept busy, as telling them from a real background job would guess | `ide-proc/tests/unix.rs::pty_a_wrapped_shell_at_its_prompt_is_idle` (main: "the wrapped shell at its prompt counted as running a command") |

### Batch AN verdicts (review of batch AJ: the debugger holding a stepping test)
Each finding was verified first. "Main" is main's code (808e794) with only this branch's
test additions (main's `iridis_dbg.beam` in a test binary built from this tree); for AN-2,
main's agent with only the new test-only fault point `after_let_go` added.

| Finding | Verdict after batch AN | Test (how it failed on main) |
|---|---|---|
| AN-1 (any message to a held stepping test lets it go, even one its `receive` ignores; it runs until the next look, about 10 ms, so its timer runs in every gap and it times out while the server it waits on is still paused) | Exposed, a regression from AG/AJ; fixed (ADR 1410): a stepping test is suspended only while blocked (two 5 ms looks, the suspend checked after it took effect), let go when a look finds a message reached it, watched by a `running` trace until it blocks again and held again at once if it took nothing | gated `ide-runtime/tests/debug_rules_elixir.rs::a_stepping_test_waiting_next_to_a_pause_lets_stray_messages_pass` (a stray every 20 ms, `after 500`; main: timed out about 4 s in, now free 9–35 ms in 4 s and not timed out in 9 s, 20 of 20); gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_over_a_call_waits_while_other_messages_arrive` (`:timer.send_interval(20, :tick)`, `GenServer.call(…, 200)`, server paused 5 s; main: `exited in: GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200) ** (EXIT) time out` after 2.1 s) |
| AN-2 (held tests let go during a first load are dropped from `held` inside the message's `try`; a raise later in the message brings the old `held` back, so they are never suspended again and run free for the rest of the pause) | Exposed (ADR 1370's path, the case ADR 1341 meant to prevent); fixed (ADR 1412): the hold's record lives in the agent's process dictionary, written with each suspend and resume; a let-go marks a re-sync there | gated `debug_rules_elixir.rs::a_raise_after_a_held_test_was_let_go_holds_it_again` (main with the fault point: `waiting` for 3 s while the call stayed paused; now `suspended` again in 20 ms) |
| AN-3 (each look at a stepping test ran the whole hold sync: an ETS select and list checks quadratic in the tests, every 10 ms while it ran, every 100 ms while held) | Exposed (perf); fixed (ADR 1411): a look touches only the stepping test; held and wanted sets are maps | gated `debug_rules_elixir.rs::a_stepping_test_costs_the_agent_little_next_to_many_held_tests` (500 held tests, agent reductions in 3 s; main: no step 95 k, stepping over a sleep 8.69 M, held in its step 1.02 M; now 33 k, 61 k, 47–57 k) |
| AN-4 (plausible: a stepping test seen waiting gets its reply just before the asynchronous suspend takes effect, and stays held looking unchanged) | Not reproduced (0 stuck in 2,000 answered calls on main); closed by construction (ADR 1410): the answer to a `process_info/2` sent after the suspend describes the process suspended, so one that ran or got a message in between is let go at once. While testing it, main's 100 ms look made a step over 100 calls to a running process take 5 s | gated `debug_rules_elixir.rs::a_stepping_test_calling_a_running_process_is_let_go_at_each_answer` (100 calls answered in 3–12 ms each; main: 4.96–5.75 s a step, over the 3 s bound; now 0.85–1.11 s, 20 of 20 twice) |

### Batch AJ verdicts (review of batch AG: the debugger holding test processes)
Each finding was verified first. "Main" is main's code (4126357) with only this branch's
test additions (main's `iridis_dbg.beam` in a test binary built from this tree).

| Finding | Verdict after batch AJ | Test (how it failed on main) |
|---|---|---|
| AJ-1 (a test held between the code server's answer to its first load of a module and its `load_ok` keeps the module's loading slot; the agent's own load of that module, for a breakpoint or a step into, waits behind it for good: the session deadlocks) | Exposed (before AG too; AG made it likelier), fixed (ADR 1370): first loads run in a loader process; while the agent waits, held tests in the middle of a load are let go; after 1 s it answers `not_loaded` | gated `ide-runtime/tests/debug_rules_elixir.rs::a_test_held_while_it_loads_a_module_does_not_block_the_agent` (main: the breakpoint and the continue timed out, the agent stuck in `code_server:call/1 ← code:ensure_loaded/1 ← iridis_dbg_compile:module_file/1 ← … ← iridis_dbg:set_bp/5`, the test still suspended); `a_load_that_cannot_finish_does_not_block_the_agent` (a load held by a process that is not a test; main: the breakpoint timed out, now `not_loaded` in 1.0 s and armed once it loads) |
| AJ-2 (with another process paused, a test stepping over its own line is held too, so the step never reaches its line until the other process continues) | Exposed, a regression from AG; fixed (ADR 1371): a stepping test is held only while it waits (not in the breakpoint, not sleeping), let go when a message reaches it | gated `debug_rules_elixir.rs::a_test_stepping_while_another_process_is_paused_reaches_its_lines` (main: 60 of 60 steps `suspended`); gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_while_a_task_is_paused_runs_its_lines` (main: "no stop at line 41 within 3s") |
| AG residual (a test suspended in the middle of an on-demand load) | Reproduced and fixed as AJ-1 | — |

### Batch AG verdicts (review of batch AD: holding test processes, the restorer)
Each finding was verified first. "Main" is main's code (b7975ba) with only this branch's
test additions; for AG-2, main's agent with only the test-only fault point added.

| Finding | Verdict after batch AG | Test (how it failed on main) |
|---|---|---|
| AG-1 (a stepping test is never held: stepping into or over a `GenServer.call` from a test times out while the server is paused; stepping the sender releases every test) | Exposed, a regression from AD; fixed (ADR 1340): a test is held whenever another process is paused or stepping from a pause less than 2 s ago | gated `ide-debug/tests/test_run_elixir.rs::a_test_stepping_into_a_genserver_call_waits_while_the_server_is_paused` and `…_over_…` (main: `** (exit) exited in: GenServer.call(…, 1000)`); `a_step_in_the_sender_keeps_the_test_held` (main: "no matching message after 100ms") |
| AG-2 (a tick that raises after the test-hold work loses its suspends; the test stays suspended after resume) | Exposed with the fault point, fixed (ADR 1341): the tick only marks a re-sync; suspends happen outside the `try` | gated `ide-runtime/tests/debug_rules_elixir.rs::a_tick_that_raised_after_holding_a_test_leaves_it_resumable` (main with the point: `suspended` after the continue) |
| AG-3 (taken-over modules cost a soft purge and a process scan per module per second) | Exposed, fixed (ADR 1342): the tick uses the restorer's rule; 100k processes, 3 modules: CPU 11.3–12.6 s per 10 s to 32 ms | gated `debug_rules_elixir.rs::adopted_modules_are_not_purged_every_second` (main: 8 and 6 soft purges in 3 s) |
| AG-4 (a hand-over to a leaving restorer, or a take that gave up, orphans modules) | Exposed (both, with a stand-in and a suspended restorer), fixed (ADR 1343): monitored, acknowledged hand-over and take | gated `debug_rules_elixir.rs::a_restorer_that_was_leaving_loses_no_module` and `a_restorer_too_slow_for_the_next_agent_keeps_its_modules` (main: the disk code never came back) |
| AG-5 (detach releases the tests before the guard resumes the paused processes) | Exposed, fixed (ADR 1344) | gated `debug_rules_elixir.rs::detach_releases_the_tests_after_the_paused_processes` (main: the held test ran with the debugger slot still `taken`) |
| AG-6 (a compile failure elsewhere replaces a running async test's pass with Interrupted) | Exposed, fixed (ADR 1345): `StartupFailed` keeps the earlier result | `ide-exunit/tests/catalog.rs::a_compile_failure_elsewhere_keeps_a_running_tests_earlier_result` (main: `(Interrupted, RunSeq(1))` for `(Passed, RunSeq(0))`) |
| Residual (a test suspended mid on-demand code load could keep the code server waiting) | Not verified, recorded (ADR 1340) | — |

### Batch AD verdicts (review of the debugger and the test runner)
Each finding was verified first. "Main" is main's code (222f2fb) with only this branch's
test additions; for AD-3, main's agent with only the test-only fault hook added.

| Finding | Verdict after batch AD | Test (how it failed on main) |
|---|---|---|
| AD-1 (a module whose original code a process still runs at detach stays instrumented for good; the next session's breakpoints there are `stale_beam`) | Exposed, fixed (ADR 1310): the restorer has no deadline and checks only the blocking processes, the next agent takes its modules over, every debug copy carries its disk MD5 and a later agent adopts it; the Detached state names such modules | gated `ide-runtime/tests/debug_rules_elixir.rs::a_module_left_instrumented_at_detach_is_taken_over_and_restored` (main: the second session's breakpoint `unverified`, `stale_beam`; the disk code never came back after the loop ended 32 s after the detach); `ide-debug/tests/session.rs::detach_names_the_modules_it_left_instrumented` |
| AD-2 (a test that halts or crashes the VM keeps its earlier "passed") | Exposed, fixed (ADR 1311): a test running when a run that was not cancelled ended is Interrupted, replacing its earlier result; cancelled runs unchanged | `ide-exunit/tests/catalog.rs::a_test_that_killed_the_vm_loses_its_earlier_pass` (main: `(Passed, RunSeq(0))` for `(Interrupted, RunSeq(1))`) |
| AD-3 (one raise in the agent's 1 s tick stops the tick for the session) | Exposed with a test-only fault hook (the mechanism was certain; no natural raise found), fixed (ADR 1312): the catch arms the tick again | gated `ide-runtime/tests/debug_rules_elixir.rs::a_tick_that_raised_keeps_ticking` (main with the hook: no stop in the reloaded module, "the tick re-instrumented it") |
| AD-4 (debug test runs raise `assert_receive`'s default wait to 5 minutes; with `--trace` a failing one looks hung) | Exposed, fixed (ADR 1313): while a process is paused the agent suspends the test's processes, so the default stays as configured, and written timeouts wait too | gated `ide-debug/tests/test_run_elixir.rs::a_message_that_never_comes_fails_at_once_in_a_debug_run` (main: not failed within 60 s) and `a_written_timeout_waits_while_the_sender_is_paused` (main: "no matching message after 200ms") |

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
  - Vim Replace mode with Pinyin and with the Character Viewer: the composition shows while typing, a commit replaces one character per character it gives, Backspace gives the text back, and Enter during a composition only confirms it (batch Z, ADR 1274).
  - Vim Replace mode with a lone regional indicator from the Character Viewer: the next character replaces the next one, and Backspace gives the text back (batch AB, ADR 1293).
  - A click in the file tree during `20000@a` stops the run, and a macro with a keymap.txt `nmap` to an editor action runs to its end (batch AB, ADR 1290).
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
  - Alt+Shift+8 in the terminal (`cat -v` shows `^[*`) and Alt+Shift+8 in Vim normal mode with `nmap <M-*> dd` in keymap.txt (batch R, ADR 1197).
  - The Microsoft IME.
  - Vim Replace mode with the Microsoft Pinyin IME and the emoji panel (Win+.): the composition shows while typing, a commit replaces one character per character it gives, and Backspace gives the text back (batch Z, ADR 1274).
  - A click in the file tree during `20000@a` stops the run, and a macro with a keymap.txt `nmap` to an editor action runs to its end (batch AB, ADR 1290).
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
