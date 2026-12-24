# Journeys, crash recovery and the soak (F-03a)

Three commands drive the real IDE through its GUI and check the results. They check what a
user would see, and they also check the disk, git and the process table.

| Command | What it does | Time |
|---|---|---|
| `cargo xtask journeys` | Scripted user journeys (below) and a redaction scan | ~6 min |
| `cargo xtask crash` | Kills the IDE, Expert or the app VM mid-work, restarts, checks | ~2 min |
| `cargo xtask soak --hours 2` | Hours of the whole IDE (editor, terminals, Vim, groups, generators, git, bulk changes, the debugger, runtime views, IEx) against leak thresholds | as asked |

**Common options:**

| Option | Effect |
|---|---|
| `--only a,b` | Run only the named journeys, cases or soak areas |
| `--skip a,b` | The soak only: run all areas but these |
| `--exe <path>` | Skip the build. The binary must be a debug `iridis` built with `--features driver` |
| `--no-xvfb` | Use the current display |
| `--keep` | Keep the work directory: projects, data, logs, `state.json`, failure screenshots |
| `--work <dir>` | Where to work. Default `<target>/journeys/<command>`, wiped at start |

Each command writes `report.md` and `report.json`, with the load average, into the work
directory. It exits non-zero on any failure, and prints the step log and the last probe
state. A failed journey also leaves `failure.png` (Linux, needs ImageMagick `import`).

## How it works

- **Input.** The gpui-kit in-process driver (`GPUI_KIT_DRIVER=stdin`, debug builds with
  the `driver` feature) clicks, types and presses keys by element id. Clickable rows and
  cards need `.test_support()` to be visible to it (ADR 0622).
- **Observation.** The journey probe (`IRIDIS_JOURNEY_STATE`, ADR 0620) writes the app's
  state as JSON:
  - trust;
  - tabs and buffers;
  - keyboard focus;
  - tests;
  - the run and its reload badge;
  - owned processes;
  - notices;
  - since hardening batch B (ADR 0950), the alpha features' views: editor groups, blame,
    Problems, the suspect card, the readable console and RUN dock, the graph, CHANGES,
    the Phoenix view, Vim's command line, the keys sheet and confirmations.
- **Checks** come from both the probe and the outside:
  - files on disk byte for byte;
  - `git status`;
  - every descendant process gone after quit or a kill, the system `epmd` excepted;
  - the app's log.
- **Isolation.** Each journey copies its fixture into the work directory and runs
  `git init`. `IRIDIS_DATA_DIR` is per run.
- **No network.** Hex answers come from `IRIDIS_HEX_RECORDED` and a local Hex repository
  built by `crates/ide-hex/tests/support/fake_hex.exs`, served by the harness. The phoenix
  fixtures use `HEX_OFFLINE=1` and the `~/.hex` cache. hex.pm is never contacted. The
  local repository's environment sets `HEX_OFFLINE=0` and `HEX_MIRROR` to itself, so the
  suite also passes when the shell exports `HEX_OFFLINE=1` (ADR 0958).
- **Owned processes only.** Crash cases kill by pid the IDE, or a descendant of the IDE
  found in the process table.

**Prerequisites:**
- Elixir and OTP on `PATH` (`. ~/.local/iridis-toolchains/env.sh`).
- `phoenix-with-deps` fetched (`cargo xtask fixtures fetch phoenix-with-deps`) for
  big-project, mid-generate and the soak.
- `~/.hex` holding the phoenix fixture's packages (one `mix deps.get` online, once).

## Journeys

| Journey | Steps | Checks |
|---|---|---|
| `failure-cockpit` | library fixture: add a buggy function and a test; Run Tests in Current File; Show Test Results; click the location and Open assertion; fix; Rerun All Failed; Run All Tests with a slow test, then Stop | the first failure is shown unselected; the location opens the `test` line and Open assertion the assert line; the rerun passes; a cancelled run never shows "passed" |
| `new-project` | open an empty folder untrusted; New Project (Mix) in it; search jason in PACKAGES, Preview, Add; a test using Jason; Run All Tests; Run in IEx; edit; save; Recompile; Stop; `git init`, `add` and `commit` in the TERMINAL; `sleep 600` in the terminal, then Refresh Project, Cancel, Refresh Project, Refresh, and Refresh Project again with nothing running. Runs with `IRIDIS_JOURNEY_LATE_FOCUS_CHECK=1` (ADR 1231) | `mix.exs` and `mix.lock` hold jason 1.4.5 (local Hex); tests pass; no "loaded the change" before the edit, one after Recompile; nothing left after Stop; the commit holds the files; the status bar finds the new repository; Go to File keeps the focus on the file opened; Refresh Project asks "Refresh Project ends 1 terminal.", Cancel keeps the tab and the folder, Refresh reopens once and ends it, and with nothing running it reopens without asking (ADR 1230) |
| `big-project` | phoenix-with-deps, trusted from the dialog; Find in Project; Rename Module (Shift+F6) `Hexpm.Accounts.Organizations` to `Hexpm.Accounts.Teams`; Apply; Undo; Format Document | every reference renamed, the file moved and its tab following it; Undo leaves `git status` clean; the formatted text lands on disk and only that file changed |
| `runtime-view` | otp fixture: Run; Show Runtime; PROCESSES; filter; select; Inspect State; Refresh; Stop | the tree and the table fill; the inspector shows state; no "reloaded" badge on a fresh run; no owned process left |
| `vim-mode` | library fixture; Toggle Vim Mode; `:5`, `dd`, `u`, `A` and `.`, `uu`, `:w`, `/`; Import from Neovim… reading a scratch `init.lua`; `o`, `jk` | normal mode after `u` (ADR 0952); one undo step per change; `:w` writes the buffer; keymap.txt holds the import block; the editor has the keyboard after the dialog (ADR 0956); the imported `jk` leaves insert mode without a restart |
| `learn-elixir` | empty folder, untrusted; New Project → Learn Elixir (Phoenix exercise off); Show Tests; `?`; Run All Tests; solve exercise 1; Run All Tests | the project opens trusted with README.md and exercise 1; the strip starts at 0 solved and ends at 1; `?` in TESTS opens the workspace's keys, not the editor's; Ctrl+K Ctrl+S in the editor opens the editor's (ADR 0957 was found here) |
| `editor-groups` | Split Right; type; undo; Split Down; Pin Tab; Close Other Tabs; Move Tab to Group Right; close a group's tabs; quit; start with the folder alone | both views show each keystroke and one undo restores both; the pin survives Close Other Tabs; an emptied group closes; the layout and pins come back (ADR 0953) |
| `supervision-graph` | otp fixture: Run; Show Runtime; Graph; search `vault`; Enter; Escape; Up; Workers only | the match lit and the rest dimmed; Enter selects it; Escape clears the search and keeps the selection; Up moves it; the filter applies. Behaviour only (batch A owns the details pane and links) |
| `readable-output` | an app that logs 3,000 lines, crashes a GenServer whose state holds a secret-named field, raises deep in Enum; Run; Show Console; Errors Only; Raw; Pause | every flood line counted; the crash card's state shows `**masked**`, never the value; frames folded; Errors Only hides the flood; Raw and back; Pause and Resume; nothing left after Stop |
| `git-workflow` | library fixture with a local bare remote; two hunks in one file and one in another; Stage Hunk; Commit; Amend; Toggle Blame; Create Branch; Switch Branch; Push; a commit from elsewhere; Pull; Git Log | only the staged hunk is committed, by the journey's generic identity; Amend replaces the message; blame shows commits and an edited line as not committed (behaviour only); push and pull reach and come from the bare remote; the unstaged change survives the pull |
| `credo` | lint_demo with deps from the Hex cache; save; Apply Suggested Fix; undo; delete the line; Run Credo | IoInspect in Problems at its line; the status names Credo's result; the fix inserts the disable comment and one undo removes it; the entry goes with the line; the project run ends with no issues |
| `phoenix-view` | phoenix fixture, untrusted then trusted; Show Routes; filter; click a route; F12 on `<.header>`; an undefined attribute; Show Schemas; Roll Back One…; Cancel | routes from the source; the click opens the action; F12 opens `def header`; the attribute warning under Phoenix and gone after undo; the schema listed; the confirmation names `mix ecto.rollback --step 1` and Cancel runs nothing |
| `go-to-suspect` | library fixture plus O-02's corpus files; Run Tests in Current File; F4; Run in IEx; delete an `end`; save; Recompile in IEx; F4; Enter; Apply; undo; redo | the FunctionClauseError card: certain, both clauses, Add a clause; the "Recompile failed" banner; Insert `end` first; the preview leaves the file alone; Apply restores it; one undo and one redo |
| `reload-keeps-undo` | library fixture; the cursor on `subtract`; another program writes three header lines and changes line 3; Ctrl+Z; redo; type and undo; unsaved text; `touch`; the same bytes through a rename | the reload is one edit and the cursor stays on its code (three lines down); undo brings the old text back, dirty; redo is clean again, by content (ZED-44); a touch and an identical rewrite show no banner and keep the text (ZED-26; ADR 1110) |
| `crlf-line-endings` | library fixture with `money.ex` made CRLF; Enter; two lines copied from LF `account.ex` and pasted; Vim `o`, `O`, `A`, `J`, `yyp`; save | the saved file has no bare LF and holds each change with CRLF (ADR 1112) |
| `leave-asks-first` | library fixture, trusted; `sleep 600` in the terminal; the window's × (`WM_DELETE_WINDOW` from the harness, X11 only), Cancel; Open Folder onto another folder (the `open-folder` driver command), Cancel, Open; the × with nothing running; a second start with unsaved text: Ctrl+Q, Cancel, the ×, Save All; a third: Ctrl+Q, Quit | each way of leaving asks first and names what ends; with unsaved files one question names both; Cancel keeps the app, the tab, the `sleep` and the text; the answers that go ahead end the `sleep`, save when asked and leave no process; with nothing running the × closes at once (ADRs 1250, 1251) |
| `rename-during-read` | library fixture; `account.ex` open and clean; another program changes it and the reload gate holds its reread; the file is renamed to `account_moved.ex`; the gate opens; type; save | the tab follows the rename with the other program's text; the save writes `account_moved.ex` and does not recreate `account.ex` (ADR 1252) |
| `redaction` | scans every run's data directory and logs; the alpha journeys also read their views' text from the probe | no seeded canary anywhere (ADR 0624); no environment canary in Problems, the suspect card, CHANGES or the console (ADR 0954) |

## Crash cases

| Case | Kill | Then |
|---|---|---|
| `mid-edit` | the IDE, 2.5 s after unsaved typing (the fixture's dependencies fetched first, offline, so Expert writes no `mix.lock` of its own; ADR 0959) | project unchanged; all owned processes reaped; the restart offers Restore; the text comes back unsaved; Save writes it |
| `mid-edit-changed-on-disk` | the IDE, 2.5 s after unsaved typing; then another program adds a line to the file | Restore brings the text back with the changed-on-disk banner and a notice saying so; the file is not written; Keep mine and Save write the restored text (VSC-17; ADR 1115) |
| `kill-expert` | Expert, while text is unsaved | text intact; Expert restarts with a new pid and is ready; Save works |
| `kill-runtime-vm` | the app's `beam.smp`, which hosts the runtime helper | the run shows it exited; Run attaches again; Stop leaves nothing |
| `mid-generate` | the IDE while `mix phx.gen.live` runs in the scratch copy | project byte-identical; reaped; after a restart Preview runs again and Apply writes the files |
| `mid-fetch` | the IDE while Mix downloads a tarball the local Hex server stalls | `mix.exs` holds the whole edit; `mix.lock` untouched; reaped; Mix: Get Dependencies fetches it after the restart |
| `mid-commit` | the IDE while git runs a slow pre-commit hook of a Commit from CHANGES | reaped, the hook included; HEAD unchanged; the change still staged; no `index.lock` left; after a restart CHANGES shows it staged and Commit makes the commit |
| `mid-credo` | the IDE while `mix credo` checks the project (dependencies compiled) | reaped; project byte-identical; after a restart Run Credo finds the issue again |

## The soak

`cargo xtask soak --hours 2` is spec §9.1's two-hour session. Add `--minutes 30` for a
short proof.

It runs two IDEs, each with its own Xvfb on Linux, on scratch copies (the fixtures are never
touched):

- **The main IDE** opens `phoenix-with-deps` (hex.pm's app) trusted, with Expert.
- **The lab IDE** opens a copy of the `library` fixture with its dev-only dependencies
  removed and one extra test (`test/soak_debug_test.exs`). It has its own cache folder
  (`XDG_CACHE_HOME`), so its Expert builds its engine apart from the main IDE's. hex.pm's tests and app need
  PostgreSQL, and its dev server installs esbuild and Tailwind from the network. The
  debugger, the runtime views and IEx therefore run in the lab, offline and with no
  database (ADR 1170).

**One cycle** (about 3 minutes) runs each area once, in this order:

| Area | IDE | What it does |
|---|---|---|
| `editor` | main | Edits a rotating file and saves (the disk must equal the buffer), undoes and saves. Runs that area's tests, cancelling every third run (without PostgreSQL they fail to start, which still exercises the job queue). Searches. Every fifth cycle, Refresh Project; that reopens the folder and ends its terminals, so the next pass starts a new long-lived shell. Nothing runs then, so it does not ask first (ADR 1230). |
| `terminal` | main | One long-lived shell answers each cycle. Three more tabs open; one prints ~2.7 MB (`seq 1 400000`). All three close again. |
| `vim` | main | Vim mode on. Motions, a recorded macro played twice, `:s`, then undo step by step. Vim off. The file on disk is unchanged. |
| `groups` | main | Split Right with 15 files, Split Down with 15 more. Tabs move between groups and close, and the groups are joined again. |
| `generate` | main | A migration previewed, applied and undone. A module renamed across the project and undone. The diff view opened and closed. Blame toggled on and off. |
| `git` | main | Stage and commit a change to `SOAK.md`. With 10 files open, switch to a branch that rewrites 40 files, and back. No tab may be left dirty. |
| `bulk` | main | With 10 files open, 40 files are rewritten from outside (half replaced by rename, half in place), then restored by `git checkout`. |
| `debugger` | lab | A breakpoint, Debug on a test, Step Over, Continue, Stop. |
| `runtime` | lab | Run the app; the runtime view's tree, the supervision graph, Refresh, close; Stop App. |
| `iex` | lab | Run in IEx, evaluate an expression that writes a file, Stop App. |

`--only a,b` runs only the named areas; `--skip a,b` runs all but those. Without a lab
area, the lab IDE is not started. An area that fails fails the run, and the report names
the area and the cycle.

Some steps use commands the driver build alone takes: Debug on the test at the cursor,
closing a terminal tab by id, and closing the aux view. The harness writes them to
`state.json.cmd`, and the probe runs them on the UI thread. Everything else goes through
the GUI.

**Samples.** Every 30 s a sampler thread reads both IDEs from outside:

- RSS, anonymous RSS and the live heap (glibc);
- open handles by kind: ptys, pipes, sockets, inotify, GPU devices, other anonymous, files;
- inotify watches (from `fdinfo`);
- threads by name, with trailing digits folded (`llvmpipe-0` to `llvmpipe-15` count as `llvmpipe-#`);
- descendants by kind (shells, Expert, other BEAMs, git, other) and their memory;
- anonymous memory by kind of mapping (`smaps`, below);
- the memory of the IDE's own X server, for window resources (windows, presented
  images, shared memory). Under Xvfb the renderer runs on Mesa's software driver inside
  Iridis, so GPU textures and buffers are in Iridis's own anonymous memory.

They go to `samples.csv` (main) and `samples-lab.csv`, with the area running at the time.
Around each area the driving thread takes the same readings, after 15 s for children to
be reaped, into `areas.csv`. Each cycle ends with 20 s idle and one more reading into
`cycles.csv`.

**Judged.** After a warm-up (20 % of the run, at least 5 minutes on a run of an hour or
more), the soak fits least-squares slopes and judges them against these thresholds. Growth
that settles, such as caches filling, therefore passes. Both IDEs are judged. Memory,
handles and threads are judged on the 30 s samples. Watches and ptys are judged on the
cycle-end readings, because a terminal pass holds a pty per open tab and a sample can land
in one. A run with fewer than 3 cycle ends after the warm-up uses the samples instead.

| Series | Threshold | Since |
|---|---|---|
| IDE RSS | ≤ 64 MiB/h | ADR 0625 |
| IDE anonymous RSS (Linux; informational on macOS) | ≤ 64 MiB/h | ADR 1060 |
| IDE open handles | ≤ 30 /h | ADR 0625 |
| IDE threads | ≤ 10 /h | ADR 0625 |
| inotify watches at cycle ends (Linux) | ≤ 30 /h | ADR 1170 |
| pty handles at cycle ends (Linux) | ≤ 4 /h | ADR 1170 |
| Descendant processes at a cycle's end | ≤ count at the first cycle end after the warm-up + 2 | ADR 0625 |
| Shells, BEAMs and Expert at a cycle's end, each | ≤ its count then + 1 | ADR 1170 |

The run also fails on:

- a lost edit;
- an area that failed;
- a crash;
- a failed quit;
- owned processes left behind;
- a dirty `git status` at the end;
- a canary hit.

**Informational** in the report:

- each area's mean change per pass (anonymous memory, handles, ptys, watches, threads,
  children) and the slopes of the readings taken after it;
- the slopes of the second half of the run;
- per hour, on a run of more than an hour;
- the smaps kinds;
- the thread names whose count grew.

An area whose own readings rise pass after pass is the first place to look.

**Full length.** On an idle machine:

```sh
. ~/.local/iridis-toolchains/env.sh
cargo xtask soak --hours 2 --keep --work /tmp/iridis-soak
```

Then read `/tmp/iridis-soak/report.md` and `/tmp/iridis-soak/soak/samples.csv`.

**Reading the memory series.** On Linux the samples also hold two readings from the
journey probe:

- `anon_kib`: anonymous RSS, without the binary's evictable text;
- `heap_kib` (glibc): the bytes malloc has handed out.

How to read them:

- **A leak:** `heap_kib` grows.
- **Allocator retention:** RSS grows while `heap_kib` stays flat. ADR 0625 found this:
  glibc kept ~16 MiB of free pages per Refresh Project. Iridis now calls `malloc_trim(0)`
  15 s after each folder open and each test run.
- **Allocator spread:** anonymous RSS grows in the thread arenas of `smaps.csv` (below)
  while `heap_kib` stays flat. Hardening batch G found this: ~75 threads had used 103
  glibc arenas, each keeping its own part-used pages. Iridis now limits glibc to 2 arenas
  (ADR 1061).

**Where the anonymous memory is (Linux, ADR 1060).** The soak starts the IDE with
`GLIBC_TUNABLES=glibc.mem.decorate_maps=1`, so glibc 2.39 names its mappings, and at each
sample it sums `/proc/<pid>/smaps` by kind into `smaps.csv`:

| Column | What it holds |
|---|---|
| `brk_heap_kib` | the main arena (the main thread's small blocks) |
| `arenas_kib` | the other threads' arenas: each 64 MiB heap block whose first mapping glibc named |
| `malloc_mmap_kib` | blocks above malloc's mmap threshold |
| `stacks_kib` | thread stacks |
| `other_anon_kib` | anonymous mappings outside malloc: GPU and renderer buffers, JIT code, libraries' pools |
| `shared_kib` | resident shared memory (memfd, SysV, devices); not in RssAnon |
| `file_private_kib` | file mappings' copied-on-write pages |

The report adds a table of each kind's value after the warm-up, at the end, and its slope,
and the number of thread arenas. `smaps-growth.txt` lists the 40 mappings (an arena counts
as one) that grew most between the first sample after the warm-up and the last.

**Per hour.** A run of more than an hour also reports the RSS, anonymous and heap slopes of
each clock hour, the first from the warm-up's end, so a slope that is slowing shows.

For a shorter attribution loop, run 20–40 minutes and read `smaps.csv`:

```sh
cargo xtask soak --minutes 30 --keep --work /tmp/iridis-soak
```

To try an allocator setting without a rebuild, export it for the run: glibc reads
`GLIBC_TUNABLES` (for example `glibc.malloc.arena_max=2`) and Iridis leaves an arena limit
set there, or in `MALLOC_ARENA_MAX`, alone.

## Results (F-03a, 2026-12-22, Linux, debug build under Xvfb)

Load averages were 30–55 throughout, from parallel builds and agents on the same machine.

**Journeys** (load 51): all pass.

| Journey | Time |
|---|---:|
| failure-cockpit | 34 s |
| new-project | 31 s |
| big-project | 14 s, Expert already cached; 87 s on a cold cache |
| runtime-view | 7 s |
| redaction | pass |

**Crash cases** (load 39): all pass.

| Case | Time |
|---|---:|
| mid-edit | 6 s (14 owned processes at the kill, all reaped) |
| kill-expert | 16 s |
| kill-runtime-vm | 5 s |
| mid-generate | 29 s (14 at the kill) |
| mid-fetch | 10 s (16 at the kill) |
| redaction | pass |

**Soak** (25 minutes each, ADR 0625):

| Build | Load | Cycles | IDE RSS slope | Anonymous RSS | Live heap | Result |
|---|---:|---:|---:|---:|---:|---|
| before ADR 0625 | 26 | 45 | 522.8 MiB/h | — | — | fail |
| trim after opens | 31 | 41 | 238.2 MiB/h | 238.9 MiB/h | 11.5 MiB/h | fail |
| trim after opens and test runs | 15 | 47 | −170.3 MiB/h | 79.1 MiB/h (28.1 from 10 min) | 6.0 MiB/h | pass |

In every run, handles, threads and owned processes were flat. There was no lost edit,
and every quit was clean.

The negative RSS slope comes from the host evicting the debug binary's file pages under
memory pressure. On a busy machine, read the anonymous series beside RSS.

The 2-hour run has not been done here (see hardening batch G below).

## Results (hardening batch B, 2026-12-23, Linux, debug build under Xvfb)

Every run used `iridis-linux-run:spike` with `HEX_OFFLINE=1` exported (ADR 0958). The
journeys and the crash cases ran at the same time, beside other agents' builds. Loads are
the one-minute averages at the end of each run.

**Final round, after the last fix:** three full runs of each command; every journey and
crash case passed 3 of 3.

| Journey | Times (s) |
|---|---|
| failure-cockpit | 30, 28, 32 |
| new-project | 30, 26, 25 |
| big-project | 17, 29, 29 |
| runtime-view | 8, 5, 7 |
| vim-mode | 11, 9, 9 |
| editor-groups | 15, 13, 14 |
| learn-elixir | 29, 24, 24 |
| supervision-graph | 9, 6, 6 |
| readable-output | 14, 13, 13 |
| git-workflow | 28, 27, 27 |
| credo | 17, 22, 23 |
| phoenix-view | 14, 16, 16 |
| go-to-suspect | 35, 63, 63 (Expert and the IEx recompile under load) |
| redaction | pass ×3 |

Journeys load: 22, 28, 29.

| Crash case | Times (s) |
|---|---|
| mid-edit | 8, 6, 7 |
| kill-expert | 15, 6, 17 |
| kill-runtime-vm | 7, 5, 7 |
| mid-generate | 40, 34, 43 |
| mid-fetch | 11, 10, 11 |
| mid-commit | 9, 8, 10 (`index.lock` never left) |
| mid-credo | 14, 12, 25 |
| redaction | pass ×3 |

Crash load: 37, 32, 53. Between 9 and 24 owned processes were running at each kill, and
all of them were reaped.

**The round before** (three runs each, load 11–67) passed everything except one run each
of `learn-elixir` and `mid-edit`. Both were harness races, fixed at their cause (ADR 0959).
An earlier, aborted round failed `new-project` and `mid-fetch`, because an exported
`HEX_OFFLINE=1` reached the local Hex repository's Mix (ADR 0958).

## Results (hardening batch G, 2026-12-23, Linux, debug build under Xvfb)

**Journeys and crash cases** (`iridis-linux-run:spike`, `HEX_OFFLINE=1`, beside the 2-hour
soak, load 6–16): journeys 13/13 and crash cases 8/8, redaction pass both, on the branch
head's binary and on the one before the first-view change.

| Journey | Time (s) | Crash case | Time (s) |
|---|---:|---|---:|
| failure-cockpit | 30 | mid-edit | 6 |
| new-project | 26 | kill-expert | 8 |
| big-project | 31 | kill-runtime-vm | 5 |
| runtime-view | 6 | mid-generate | 18 |
| vim-mode | 8 | mid-fetch | 8 |
| editor-groups | 14 | mid-commit | 9 |
| learn-elixir | 23 | mid-credo | 12 |
| supervision-graph | 6 | mid-credo-deps | 14 |
| readable-output | 12 | | |
| git-workflow | 28 | | |
| credo | 16 | | |
| phoenix-view | 14 | | |
| go-to-suspect | 35 | | |

**Soak, 40 minutes each** (main's binary, the arena limit set through `GLIBC_TUNABLES`;
warm-up 480 s; the three side by side, ADR 1061):

| glibc arenas | Load | Anonymous RSS after warm-up → end | Anonymous slope | RSS slope | Live heap slope |
|---|---:|---:|---:|---:|---:|
| default (8 per core; 103 used) | 65 | 232 → 302 MiB | 90.7 MiB/h | 92.3 MiB/h (fail) | 4.5 MiB/h |
| 4 | 14 | 136 → 159 MiB | 30.3 MiB/h | 32.2 MiB/h | 0.0 MiB/h |
| 2 | 48 | 140 → 139 MiB | −0.8 MiB/h | −0.3 MiB/h | 1.8 MiB/h |

**Soak, 2 hours** (`--minutes 120`, the branch with 2 arenas, against the lead's run of main;
ADR 1061 has the full table): **pass**.

| | Lead, main | Batch G |
|---|---:|---:|
| anonymous RSS after warm-up → end | 100 → 416 MiB | 105 → 105 MiB |
| RSS / anonymous / heap slope after warm-up | 47.3 / 46.0 / 0.8 MiB/h | 1.3 / 1.4 / 0.8 MiB/h |
| hour 1 (1440–3600 s) | 104.6 / 96.5 / 1.2 MiB/h | −0.4 / −0.4 / 1.6 MiB/h |
| hour 2 (3600–7200 s) | 36.4 / 37.2 / 0.4 MiB/h | −1.3 / −1.7 / 0.7 MiB/h |

244 cycles (81 test runs cancelled), 233 samples, 1 thread arena throughout. Handles,
threads and owned processes were flat; there were no lost edits and redaction passed.

## Platforms

| | Linux | macOS | Windows |
|---|---|---|---|
| `journeys` | yes (Xvfb started when there is no `$DISPLAY`) | expected to run natively; not run by F-03a (no Mac here) | builds; reaping checks skipped (no parent pid from `tasklist`); not run |
| `crash` | yes | expected (SIGKILL, `ps`); not run | no: exits with a message (needs Unix signals) |
| `soak` | yes | expected (`ps`/`lsof` for usage); not run | no: exits with a message |
| failure screenshots | Xvfb + ImageMagick `import` | no | no |

On Linux without Xvfb on the host, run inside the project's run image. F-03a used
`iridis-linux-run:spike`, which has Xvfb, git, ps and ImageMagick, with the repo and
`$HOME` mounted.

## Notes for writing journeys

- **Wait for state, never for time.** The driver answers a key before the window has
  handled it. A slow frame (the debug build under Xvfb's software renderer, especially
  with a busy terminal on screen) leaves keys queued. `wait_typed` and `save_checked` wait
  for the text in the buffer before saving.
- **Wait for focus.** `go_to_file` waits for `focus == "editor"`. Typing into a view that
  does not have focus types nowhere: that is what ADR 0623's bugs looked like.
- **Make new clickable elements observable**, with a role and `.test_support()` (ADR
  0622). Click table rows by their name (`click_left`) when the centre is a link.
