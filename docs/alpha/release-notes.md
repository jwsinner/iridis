# Iridis alpha: release notes

Thanks for trying Iridis. This is an early alpha, open to anyone who wants to try it.
Things will break, and we want to hear when they do: open an issue at
<https://github.com/jwsinner/iridis/issues>.

## What Iridis is

Iridis is a desktop IDE built for Elixir and the BEAM. It is native, not Electron or a
web view, and its features build on what the runtime offers: processes, supervision trees,
hot code loading and macros. It reads your project the way Mix does and uses the same
toolchain you use in the terminal.

- **Fast to open.** A project shows its tree and your last file in about a tenth of a
  second on a laptop. Indexing and the language server catch up in the background.
- **Safe with code you didn't write.** A folder you haven't trusted runs nothing: no
  `mix`, no compile-time macros, no formatter plugins, no language server. You can still
  browse, edit, save and search it. Views that would run code, such as Debug, Tests and
  Run, say so up front and offer Trust Folder… instead.
- **Your toolchain.** Iridis finds Elixir and Erlang/OTP from `.tool-versions`,
  `mise.toml`, asdf, mise or `PATH`. If none is found, Help → Elixir Toolchain… can install
  one in your home directory.
- **Steady over a working day.** In a 2-hour session of edits, saves, test runs and
  searches on a real Phoenix project, memory, open files, threads and child processes all
  stayed flat (measured on Linux).

Supported in this alpha: Elixir 1.19 and 1.20, on OTP 27, 28 and 29, with
[Expert](https://github.com/expert-lsp/expert) 0.2.6 as the language server.

| Platform | Download | Testing so far |
|---|---|---|
| Linux, x86-64, glibc 2.35 or newer | `Iridis-linux-x86_64.tar.gz`, installed with one command and no password | Every build: Ubuntu 22.04 and 24.04, Debian 12, Fedora |
| Windows 10 and 11, x86-64 | `Iridis-windows-x86_64.zip`, runs from the folder | Built from the same code; far fewer hours of real use than Linux |
| macOS, Apple silicon | None yet; [build it on your Mac](../demo/build-macos-locally.md) | The code builds for macOS but hasn't been run on a Mac yet |
| Linux, arm64 | None; build from source | Not tested |

## What works

### The editor

The basics are in place: tabs, project search and replace, Go to File and Go to
Symbol, the command palette, go to definition, references, hover docs, completion,
diagnostics, `mix format` on save, a file tree with git status, light and dark themes, and
a keymap you can edit. When you reopen a project, its tabs and cursors come back.
Everything is reachable from the keyboard: the Show commands (Show Tests, Show Problems
and the rest) put the keyboard in their panel, Escape from any panel returns to the
editor, and every icon-only button has a tooltip with its key.

Delete moves files to the trash; Undo brings them back. Del in Files (⌘⌫ on macOS) sends
the file or folder to the Trash or Recycle Bin without a dialog, and the status bar
offers Undo. Ctrl/Cmd+Z in Files works too, for the last 20 deletes or 10 minutes. Its
tabs come back with any unsaved changes. Git Discard sends untracked files to the trash
the same way. Where there is no trash, such as a network drive, Iridis asks before
deleting permanently. Unsaved text in a deleted file's tab is never thrown away: when the
10 minutes pass, or you quit, Iridis keeps it, and **Restore Unsaved Changes…** (or the next
start) brings it back. If an Undo can't put a file back, Undo stays there to try again.

When another program changes an open file (`mix format` in the terminal, `git checkout`,
a generator), the editor takes the change as one edit. Your cursor stays on its code, and
Ctrl/Cmd+Z brings back the text from before. Files with Windows (CRLF) line endings keep
them: Enter, paste, snippets, Vim's `o`, `p` and `J`, refactorings, Replace in Files and
generators all add CRLF lines. After a crash, Restore puts your unsaved text back. If the
file changed on disk since, the tab says so and offers Compare, Reload and Keep mine before
anything is saved. If two windows, or two crashes, left text for the same file, every
version is kept and the newest is offered first. Keys you type while a file reloads are
never lost: the tab asks again instead. Files whose names are close to the 255-byte limit
save like any other. Files that aren't UTF-8 text open read-only, and the status bar says
what they are (UTF-16, binary). A diff with lines over 10,000 characters shows them
shortened, so minified files no longer freeze the view.

The window opens where you left it, fitted to the screens you have now. `iridis
lib/app.ex:42` opens the file at line 42. On Linux, when the system's file-watch limit is
reached, the status bar says **File watching limited**. Changes in the folders it could not
watch show when the window regains focus, and a click copies the command that raises the
limit. A project folder that was deleted and made again is watched again. Changes to a
linked file outside the project reload its tab. Temporary files left by a save that a crash
cut short are cleaned up at the next open: copies identical to the file are removed, and
anything else goes to the trash. Find in Files says how many files it skipped (binary or
UTF-16, too large, unreadable). Removed dependencies leave Go to Symbol and completion, even
before `mix deps.clean --unused`.

Refresh Project, opening another folder, quitting and closing the window ask first when
they would cut something short: a terminal running a command (in the foreground, in the
background, or `exec`ed in place of the shell), the app or IEx, a test run, the debugger or
a dependency fetch. The question names what ends, and Cancel keeps it all; when you quit
with unsaved files too, it is one question for both. With nothing running nothing is asked.
A quit from the Dock brings Iridis forward first if it was hidden or minimized. When the
system ends Iridis instead (logging out, shutting down, `kill`, `docker stop`, closing the
terminal that started it), nothing is asked: the text you typed, up to the last keystroke,
is kept and offered at the next start, and settings you just changed are saved. A save
still running then finishes, and the next start does not mistake it for someone else's
change. However it ends, Iridis is gone within about 4 seconds, even if a save hangs on a
network drive. Unsaved text in a file you renamed comes back to the file's new name.
A file renamed while Iridis is rereading it is followed to its new name, and one renamed
while it is being saved ends saved under the new name, also when another program moved it
in the last moment of the save (Linux and macOS). The copy that save made under the old
name goes to the Trash, so nothing is ever removed for good; a file you keep under the old
name (a link, another copy) is left alone. When two
windows start Expert together, the second waits for the first's engine build ("Expert:
waiting for another window") instead of breaking it, for at most about 2 minutes if the
first one's start stops making progress. If Expert's engine does fail to start, the status
bar says "Expert: engine failed. Restart?" rather than "ready", and a click restarts it;
when Expert brings its engine back by itself, the status goes back to ready.

### Headline features

- **A debugger built for the BEAM.** Breakpoints, stepping (over, into, out, run to cursor)
  and variables, with Elixir names. Only the paused process stops; the rest of the system
  keeps running. There are conditional, hit-count and log breakpoints, and you can evaluate
  in a frame. It also has views only the BEAM can offer: a process's mailbox, callers
  about to time out (you can hold them), breakpoints scoped to one process or one
  message, break on raise, crash reports and call history. You can also debug a single
  test. Every Elixir line you would break on stops: each pipeline stage, with the value it
  returned at the end of its line and in Variables; `case`, `cond` and `with … else` clause
  heads, stopping only when the clause is taken; `if`/`else` branches; comprehension
  filters and bodies; one-line `fn`s. A line only a macro's code holds says which macro.
  Debug attaches to the app you started with Run or Run in IEx, without a restart, and
  breakpoints stay armed when Phoenix or IEx `recompile` reloads the code (Toggle
  Debugger on Launch turns this off). Breakpoints move with their code as you add or
  remove lines, and are armed at the new line when you save. In a debug test run,
  the test waits while any process is paused, so a test waiting for a message from a
  paused process doesn't fail (`assert_receive`, written timeouts and `refute_receive`
  alike), stepping into or over a `GenServer.call` from the test while the server is
  paused doesn't time the call out (also while other messages, such as PubSub or
  telemetry, keep reaching the test), stepping over the test's own lines works while a
  task it started is paused, and an `assert_receive` whose message never comes fails at
  its usual wait.
  Detaching tells you when a module stays instrumented because a process still runs its
  original code, and the next session can still break in it. Breakpoints in Elixir's own modules, and in modules
  that run code when they load (`@on_load`, NIFs), are refused with the reason, so
  nothing reloads them behind your back. The debugger needs OTP 29.
- **Safe refactoring.** Rename a module (and its file), a function at every arity, or a
  variable. Restructure with pipe ↔ call, extract function, inline variable, extract
  attribute and introduce alias. Every change is previewed across files, and one undo
  reverts it all. Iridis never edits a place it can't prove is affected; it lists those
  separately for you to check. Keys: Shift+F6 or F2 to rename, Ctrl+. (⌘. on macOS) for
  Refactor This.
- **Macro viewer.** See what the macro under your cursor expands to as you type, at the
  call site or inside the `defmacro`. Ctrl+Shift+X (⇧⌘X).
- **Live reload, no restart.** Save a file and the running Phoenix app or IEx session
  picks up the change. The VM keeps its state. Ctrl+Alt+R (⌃⌥R) recompiles in IEx.
- **Test cockpit.** Run or debug a test from the gutter. Read the assertion's diff. Rerun
  what failed, or let the stale tests run on save. A run is green only when tests passed
  and every result arrived: "No tests ran" when the selection matched none, "Results
  incomplete" when a result was lost. Rerun Test finds the test again after you edit the
  file, and refuses one you renamed. Run Without Saving picks the test the cursor is in by
  its name, so an unsaved edit above it never runs its neighbour. A test that was running
  when its test VM stopped (a `System.halt`, a crash) shows as interrupted, not as its
  earlier result.
- **Runtime view.** Browse the running app's supervision tree and process table, which
  update incrementally, and inspect a process's state. Jump from a process to its
  source.
- **Supervision graph.** Switch the runtime view's supervision tree to a graph you can
  pan, zoom, search and filter, colour by memory, reductions or mailbox, and rearrange
  (your layout is saved with the project). Restarts flash with the old PID, crashed
  processes turn red with the reason, and big DynamicSupervisors fold into one card.
  Kill a worker from the context menu and watch its supervisor bring it back. Links
  draws the links and monitors of the selected process and of everything under it (the
  first 1,000 on screen when there are more).
- **Readable output.** The run console, the RUN dock, generator and New Project logs, and
  test logs show entries, not lines. A Phoenix request is one row (verb, path, status,
  time, its queries and DB time) that opens to its params, logs and queries, with an N+1
  hint. A GenServer crash is a card: the process, the reason, the last message, the
  state folded into a searchable tree, and its restarts. Stack traces show your frames
  and fold the rest ("+9 frames in deps and Elixir"). Repeated lines collapse with a
  count. In a compile cascade, the first error is marked as the likely cause. Secrets
  are masked. The raw text is always one click away (**Raw**). The palette also has
  **Paste as Readable Output** and **Open Last Error in Readable View**, for the
  terminal.
- **Evaluate and trace in the running app.** Select an expression and press
  Ctrl+Shift+Enter (⇧⌘↩) to evaluate it in your running app or IEx; the result appears
  under the code. Trace Calls records each call to a function, with its arguments, result
  and caller, and stops by itself after 100 calls or 30 seconds.
- **Git without leaving the editor.** CHANGES lists staged and unstaged files; stage or
  discard a file, a hunk or a few lines (from the diff view's gutter or a selection, or at
  the cursor), write a message and commit with Ctrl+Enter (⌘↩), or amend. Iridis runs your
  installed `git`, so your hooks, signing and credential helpers work as in your terminal.
  Toggle Blame shows who changed each line and when, in every split group that shows the
  file; click a line for its commit. Switch
  and create branches with ahead/behind counts; Fetch, Pull and Push run in a TERMINAL tab.
  In a folder you haven't trusted, git hooks don't run, and the commit box says so.
  Staging a hunk stages just that hunk under any `core.autocrlf` or `.gitattributes`
  line-ending setting, and the gutter marks the same lines `git diff` shows. If a crashed git left `.git/index.lock` behind, the error says so,
  and Git: Remove Stale Index Lock clears it once no git is running. On a network drive, in
  WSL (or with Iridis running inside WSL), on a VirtualBox shared folder, with a dev
  container, or when Iridis itself runs in a Flatpak or a container, a git
  Iridis can't see might hold the lock, so it keeps it and tells you which file to delete.
  Stage All works when a listed file was deleted a moment before.
- **Vim mode.** Turn it on from the first-run sheet, the palette (Toggle Vim Mode) or
  `editor.vim on` in settings. Normal, insert, visual and replace modes; motions,
  operators, counts, dot-repeat, registers, macros, marks, `/` search and `:s`; Elixir
  text objects (`ie`/`ae` for `do … end` blocks); `gd`, `gr`, `K`, `]d`/`[d` and a
  Space leader in the LazyVim style. Your own `nmap`/`imap` lines go in keymap.txt.
  A macro run is one undo step and stops at the first failing command; one that never
  fails stops after 200,000 steps and says so, and Esc, Ctrl-C or a click stops a running
  one; the window keeps painting while a long one runs, and what you type meanwhile waits
  for it. `.` repeats what you typed, Backspace past where the insert began included, and
  not a format or reload that landed meanwhile. Replace mode takes an input method's text
  as typed and shows it while it is composed. In Replace mode Backspace, Ctrl-w and Ctrl-u
  put back what you replaced, and after an arrow key, a click or Ctrl-o they only move.
  Ctrl-o in insert mode is an undo step of its own, and `.` after it repeats what you typed
  after it, as in Vim. After Ctrl-o's command (`D`, `$`, `p`, a `:` command, a search)
  you type where Vim would, also when it opens another tab (`:e`, `gd`), and a count on
  `R` repeats the text; `.` of an `R` never runs into the next line, and Ctrl-o then a long
  macro takes as long as the macro; a tab you go to later starts in normal mode. A
  read-only file refuses a change with `E21` and nothing moves (marks, the cursor, the
  mode). `u` takes back one change and no more, also when its Backspaces went past where it
  began or a macro came back to the text it started on. Accents, emoji, flags and
  CJK characters are one character each for every command, Replace mode included, and
  a CRLF line break is one line break. Replays put in
  what auto-pairs and completion put in while recording. Characters typed with Option or
  AltGr (`{`, `@`, `\` on German, French, Swiss or Polish layouts) work in normal mode and
  in the terminal, Alt+Shift keys stay Meta on Windows (Alt+Shift+8 is `<M-*>`), and dead
  keys or an input method don't type into the file outside
  insert mode. `*` works on `valid?` and `save!`. Ctrl keys you bind in keymap.txt stay
  yours. Details: [vim-mode.md](vim-mode.md).
- **HEEx comments.** Toggle Comment (and Vim's `gc`) uses `<%!-- --%>` in `.heex` files and
  inside `~H`, and `#` in Elixir code. HEEx comments don't nest, so a line that already
  holds `--%>` stays as it is (two comments around markup included), and a notice says
  how many lines were left alone.
- **Split editors.** Split right or down (Ctrl+\, ⌃⌘\ on macOS; the tab's right-click
  menu; or drag a tab to an edge) into editor groups, each with its own tabs. One file can
  be open in two groups, each with its own cursor and scroll, sharing its text and undo.
  Ctrl+K and an arrow, or Ctrl+1/2/3, moves focus; drag the dividers to resize. The layout
  comes back when you reopen the project. In Vim mode, `:sp`, `:vsp` and `Ctrl-w` work on
  the groups. Also new: Close Other Tabs, Close Tabs to the Left/Right, Pin Tab, and
  toggles for line numbers, whitespace, indent guides, inline diagnostics and soft wrap.
- **Credo and Dialyzer in Problems.** If your project depends on `credo`, saving a file
  runs Credo on it in the background. Its issues show in Problems and as squiggles, with
  each check's own explanation (from the installed package's docs), filters by category
  and priority, and Alt+Enter (⌥↩) to disable the check for that line in the comment
  style your project already uses. Run Dialyzer from the palette or the Problems toolbar.
  The first run builds the PLT, with progress in the status bar; later runs reuse it.
  Two projects never build the shared PLTs at the same time: the second waits, and says
  so.
  Saves never hold up a test run, and nothing runs in a folder you haven't trusted.
  Iridis's own tool runs (Credo, Dialyzer, its Mix jobs, Expert) never leave an
  `erl_crash.dump` in your project, even if Iridis is closed or killed under them. Set
  `ERL_CRASH_DUMP` yourself if you want their dumps. Mix tasks you pick or type yourself
  (tests, migrations, generators, `run`, your own tasks) keep the usual crash dump, as in a
  terminal.
- **Phoenix routes, HEEx and Ecto.** Phoenix: Show Routes lists every route with its verb,
  path, controller or LiveView, action and pipelines, read from your router. Enter opens
  the action, and Find Uses lists the `~p` paths that point at it. Check with
  `mix phx.routes` confirms the list. In HEEx, F12 on `<.component>`, an attribute or a
  slot goes to its declaration, and `~p"/path"` goes to its route. Completion offers a
  component's attributes and slots, and an unknown or missing attribute is flagged as you
  type, worded as Phoenix words it. Ecto: Show Schemas shows fields, associations, embeds,
  changesets and migrations. The Migrations tab shows each migration's status, with Migrate,
  Roll Back One and New Migration, each shown as the exact command and confirmed before it
  runs (dev only). Routes, HEEx and schemas work in a folder you haven't trusted; the Mix
  commands don't run there.
- **Errors that take you to the line and offer the fix.** Press F4 (Go to Suspect), or
  click Go to Suspect on a failed test, a crash card, an output entry, a Problems row or
  the "Recompile failed" banner. Iridis opens the line to look at and a card that says
  what failed, how sure it is (**certain** when the compiler or runtime said so,
  **likely** with the reason when it is a heuristic), and the fixes. For a
  FunctionClauseError the card shows each clause against the arguments, with the failing
  argument or guard highlighted; the comparison never runs your code. Fixes cover "did
  you mean", unused variables, aliases and imports, deprecations, a missing alias or
  `end`, a missing dependency, an error tuple that needs a `case`, a missing clause, a
  private function, and "use the actual value as expected" for a failed assertion. Each
  fix opens a preview first and applies as one undo step. Values under a secret name
  (`password:`, `token:`, `api_key:` and the like) are masked on the card, in TEST
  RESULTS and on crash cards, as in the debugger. A value holding one is never written
  into a test. Ctrl+. (⌘.) now lists quick
  fixes first, Iridis's and Expert's, then refactorings. No AI is involved: every
  suggestion comes from what Elixir printed, the stack, the parse or the index.
- **Import from Neovim.** Bring your Neovim mappings, leader and options. Iridis runs
  your Neovim headless, with your consent, downloads blocked and a 10-second limit, or reads
  your init.lua without running anything. You tick what to keep, and it goes into keymap.txt
  as one block you can re-import. LazyVim, Telescope, fzf-lua, snacks, neo-tree, oil,
  gitsigns, trouble, conform, neotest and the built-in LSP keys map to Iridis's actions:
  on a stock LazyVim, 97 of its 162 leader keys land on an Iridis action, and the import
  report names what each of the rest is waiting for.
  Details: [neovim.md](neovim.md#importing-your-neovim-config).
- **New to Elixir?** New Project → Learn Elixir creates a small project of nine
  exercises (patterns, guards, pipes, maps, structs, `with`, a GenServer, a supervisor
  and, optionally, a Phoenix route) as failing tests; TESTS shows how many you've solved. Common errors
  carry a plain-language explanation in the problem popover and under each test failure,
  and Alt+Enter (⌥↩) applies a safe fix where there is one. Press `?` for the keys of the
  view you're in. Coming from Neovim? See [neovim.md](neovim.md).
- **Generators, previewed.** `phx.gen.*`, `ecto.gen.migration` and Igniter tasks run on a
  scratch copy first. You see the diff, untick files you don't want, and apply the rest
  as one undoable step. The copy keeps your `.env` and `config/*.secret.exs` only while
  a preview runs.
- **New Project.** Mix, Phoenix and Igniter projects from a set of options, in the spirit
  of Spring Initializr. Iridis shows the exact command before it runs it.
- **Hex packages.** Search Hex, read a package's docs, and add or remove a dependency.
  Iridis previews the `mix.exs` edit and rolls it back if the fetch fails.

On the first launch, a short sheet lists these features and the keys worth knowing. You
can open it again from Help → What's New and Shortcuts.

## What doesn't work yet

The full list, generated from our tickets, is in
[known-limitations.md](known-limitations.md). The main gaps:

- **Builds are not signed.** On macOS, right-click the app and choose Open the first time.
  On Windows, SmartScreen asks once.
- **Not in this alpha:** attaching the debugger to remote nodes.
- **No built-in AI agent panel yet.** Claude Code, Codex and other agent CLIs run in the
  integrated terminal, and Iridis picks up the files they change. An agent panel and an
  Iridis tool server that agents can query are planned after the alpha.
- **Checked on Linux first.** Many features have been tested on Linux and are waiting
  for their macOS and Windows checks. Please report anything that behaves differently on
  your platform.
- **The debugger needs OTP 29.** On OTP 27 and 28 the debugger's commands are not
  offered; everything else works.
- **Rename comes from Iridis, not the language server.** Expert 0.2.6 has no rename, so
  Iridis uses its own engine. Anything it can't prove is listed for you to check rather
  than edited.

## Reporting issues

1. **Help → Export Diagnostics…** collects what we need into one zip file: the Iridis
   version and commit, your OS and GPU, the toolchain report, the recent performance trace,
   the logs and your settings. On macOS it's in the Help menu; elsewhere, use the **?**
   button at the right of the toolbar, or "Export Diagnostics" in the command palette.
2. Before you save the zip, Iridis shows every file in it, exactly as it will be written.
   Secrets (tokens, passwords, keys, cookies), e-mail addresses, your user and computer
   names, and your project and home paths are replaced with placeholders such as
   `<redacted>`, `<project>` and `~`. Read the files. If you see anything you would rather
   not share, don't attach the zip, or tell us what to cut.
3. Iridis never uploads anything. You attach the zip to the issue yourself.
4. Open an issue using the alpha issue template ([issue-template.md](issue-template.md)).
   Say what you did, what you expected, and what happened instead. A small project that
   shows the problem helps most.

For a crash, the previous session's log is in the archive as `logs/iridis.previous.log`.
Help → Open Log Folder shows where the logs are.
