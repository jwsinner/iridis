# File safety: what each fault test proves

Hardening batch H (ADRs 1070–1079) puts every write to a user's file through one crate,
`ide-write`, and covers it with fault-injection tests. Each test below failed on main, or
guards a path that had no test, and passes now. Run them all with:

```sh
cargo test -p ide-write -p ide-doc -p ide-search -p ide-fs -p ide-mix -p ide-hex -p ide-git -p ide-toolchain
```

`ide-ui`'s tests run in the GUI build image. The GUI cases run under `cargo xtask journeys`
and `cargo xtask crash` (see [journeys-and-soak.md](journeys-and-soak.md)).

## How faults are injected, with no privileges
- **A full disk** is `RLIMIT_FSIZE` set below the new file's size, with `SIGXFSZ` ignored,
  so the write fails with `EFBIG` as it would with `ENOSPC`. Set in a child copy of the test
  binary (`ide_write::fault::in_child`), so the limit can't touch other tests.
- **A refused rename, a write that fails after n bytes, an in-place write that fails after
  n bytes, a hook just before the rename:** `ide-write`'s `fault-inject` feature, keyed by
  path. It's off in the product and turned on only in dev-dependencies.
- **A read-only file or folder:** `chmod`. These tests are skipped when run as root, where
  `chmod` doesn't stop writes.
- **Links, hard links, groups, attributes:** created in the test's own temporary folder. ACLs
  are checked only where `setfacl` exists, and the test reports when it's skipped.

## `crates/ide-write/tests/faults.rs` (the writer itself)
| Test | Proves |
|---|---|
| `a_file_size_limit_leaves_the_original` | a write that doesn't fit fails, and the file keeps every original byte |
| `a_full_disk_leaves_the_original` | an injected `StorageFull` or `QuotaExceeded` does the same and leaves no temporary file; the unit test `describe_names_the_common_failures` checks the messages |
| `a_refused_rename_rewrites_in_place_from_a_full_copy` | when the rename is refused (Windows sharing violations), the file is written in place: same inode, a shorter text leaves no tail |
| `an_in_place_write_that_fails_keeps_the_full_copy` | if the in-place write fails part-way, the full copy is kept and the error names it |
| `the_target_is_old_until_the_rename` | a reader sees the whole old file until the rename, never a partial new one |
| `concurrent_writes_never_mix` | 8 threads × 25 writes to one file: the file is always one writer's whole text; no temporary file is left |
| `symlinks_are_followed_and_kept` | absolute, relative and two-hop links write their target and stay links; a dangling link creates its target; a loop is an error |
| `hard_links_stay_one_file` | both names see the new text; if the in-place write fails, a rename makes this name whole |
| `read_only_files_are_refused_until_made_writable` | a write-protected file is refused untouched, with an error the UI recognises; `make_writable` then lets it save |
| `a_read_only_folder_fails_without_touching_the_file` | no temporary file can be made: the save fails, the file is unchanged |
| `modes_groups_and_new_files` | mode and group survive; new files get the umask's mode, and generators' scripts are executable; a folder isn't a file |
| `extended_attributes_and_acls_survive` | `user.*` attributes survive a save (ACLs too, where `setfacl` exists) |

## `crates/ide-doc/tests/save_safety.rs` (editor saves)
| Test | Proves (main's failure) |
|---|---|
| `a_save_that_does_not_fit_keeps_the_original` | a full disk fails the save and keeps the file (main: the file became the first 32,768 bytes of the new text) |
| `a_save_through_a_symlink_writes_the_target`, `a_save_as_through_a_dangling_symlink_creates_the_target` | links stay links (main: replaced by a regular file) |
| `a_hard_linked_file_keeps_every_name` | both names see the save (main: the other name kept the old text) |
| `mode_and_extended_attributes_survive_a_save` | mode and `user.*` attributes kept (main: the attribute was dropped) |
| `a_read_only_file_is_refused` | `PermissionDenied`, nothing written (main: saved over it) |
| `a_read_only_folder_fails_the_save_and_keeps_the_file` | refused, file unchanged (main: wrote in place after the failed temporary file) |
| `sequential_saves_captured_before_either_ran_do_not_conflict`, `an_older_save_that_ends_last_does_not_overwrite_a_newer_one` | a save never conflicts with the document's own previous save, and an older one never wins (main: a conflict) |
| `concurrent_saves_of_one_document_stress` | 300 rounds of two overlapping saves: the newest text on disk, the stamp in step (main: 596 bad results) |
| `a_save_waits_for_the_one_in_flight` | a hook holds save A before its rename: save B waits, the disk keeps the old text until A lands |
| `running_a_finished_save_again_writes_nothing` | the same inode, and a conflict after a real external change |
| `a_read_caught_mid_write_is_never_stamped_unchanged` | the stamp describes the bytes read (main: a 61,440-byte read stamped as 0 bytes) |
| `a_same_length_change_with_a_coarse_time_is_seen` | whole-second times (FAT, HFS+, SMB) don't hide a same-length change |

## Other writers
| Test | Proves |
|---|---|
| `ide-search/tests/search.rs` `replace_on_a_full_disk_keeps_the_closed_file`, `replace_through_a_symlink_keeps_the_link`, `replace_refuses_a_read_only_file` | Replace in Files on a file no editor holds: whole or untouched, links kept, read-only listed as a conflict (main: the file became a prefix of the new text) |
| `safe_write_full_disk_keeps_the_file`, `safe_write_symlink_and_read_only` in `ide-mix` (generators), `ide-hex` (`mix.exs`), `ide-fs` (conflict-checked writes), `ide-git` (discard), `ide-toolchain` (shell profiles) | each writer goes through `ide-write`: full disk, link and read-only cases |
| `ide-fs/src/stamp.rs` `a_same_length_change_with_a_coarse_time_conflicts` | JB-04 for conflict-checked writes |
| `ide-fs/tests/watch.rs` `a_kept_file_outside_the_tree_survives_atomic_replaces` | three atomic replaces of a file outside the tree are all reported (main: the second wasn't) |
| `ide-ui` `settings::an_unreadable_file_is_kept_and_backed_up`, `two_writers_lose_neither_change`, `a_symlinked_settings_file_stays_a_link` | settings are never reset by a build that can't read them; two writers lose nothing |
| `ide-ui` `recovery::a_running_instance_keeps_its_snapshots` | a second Iridis doesn't take the first one's unsaved text |
| `ide-ui` `editor::file_safety_tests` | the large-file threshold; a link, its target and `a/../b` open as one tab |

## GUI cases
| Case | Proves |
|---|---|
| journey `save-then-quit` | a symlinked file, Ctrl+S, then quit at once: no "unsaved changes" question, the target has the text, the link is still a link, no temporary files left |
| crash `mid-save` | `SIGKILL` right after Ctrl+S on a 16 MB file: the file is the old text or the new one, whole; the restart is clean |

## On the founder's machines
- **macOS:** see `docs/demo/README-macos.md`, "File safety".
- **Windows:** see `docs/demo/README-windows.md`, "File safety".
