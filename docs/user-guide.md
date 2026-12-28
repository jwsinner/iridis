# Iridis user guide

Iridis is a desktop IDE for Elixir and the BEAM. This guide explains how to open a
project, run it, test it, debug it and find your way around its code, on Windows, Linux
and macOS. Keys are written for Windows and Linux; the [keyboard
shortcuts](#keyboard-shortcuts) table lists the macOS keys.

What the alpha does not do yet is in the README's [known issues](../README.md#known-issues);
the [full list](alpha/known-limitations.md) is generated from the project's tickets.

## Contents

1. [Installing](#installing)
2. [Opening a project](#opening-a-project)
3. [Elixir and the language server](#elixir-and-the-language-server)
4. [Finding your way](#finding-your-way)
5. [Editing](#editing)
6. [Running your app](#running-your-app)
7. [Tests](#tests)
8. [Reading errors](#reading-errors)
9. [The debugger](#the-debugger)
10. [The runtime view](#the-runtime-view)
11. [Refactoring and the macro viewer](#refactoring-and-the-macro-viewer)
12. [Phoenix, HEEx and Ecto; Credo and Dialyzer](#phoenix-heex-and-ecto-credo-and-dialyzer)
13. [Git](#git)
14. [Hex packages, new projects and generators](#hex-packages-new-projects-and-generators)
15. [Vim mode and coming from Neovim](#vim-mode-and-coming-from-neovim)
16. [Settings, themes and the keymap](#settings-themes-and-the-keymap)
17. [Keyboard shortcuts](#keyboard-shortcuts)
18. [Troubleshooting and reporting a problem](#troubleshooting-and-reporting-a-problem)

## Installing

Downloads are on the [latest release](https://github.com/jwsinner/iridis/releases/latest).
Iridis supports Elixir 1.19 and 1.20 on Erlang/OTP 27, 28 and 29. You do not need Elixir to
install it; you can set Elixir up later from inside the IDE.

### Linux

The package runs on x86-64 Linux with glibc 2.35 or newer: Ubuntu 22.04 and later, Debian
12, Fedora 36 and later, Linux Mint 21, Pop!_OS 22.04, Arch and openSUSE Tumbleweed. It
does not run on Alpine (musl), NixOS or arm64; on arm64, build from source. Paste this into
a terminal:

```sh
curl -fLO https://github.com/jwsinner/iridis/releases/latest/download/Iridis-linux-x86_64.tar.gz
tar xzf Iridis-linux-x86_64.tar.gz
./Iridis-linux-x86_64/install.sh
```

The script asks for no password and writes only inside your home folder. If a system
library is missing, it prints the command that installs it (for example
`sudo apt install libxkbcommon-x11-0`) and stops without installing anything; run that
command, then `install.sh` again. Otherwise it copies Iridis to `~/.local/opt/iridis/`,
puts an `iridis` command in `~/.local/bin`, adds Iridis to your app menu, and prints the
command that opens the sample project. It warns if it finds no Vulkan driver.

If the shell then says `iridis: command not found`, `~/.local/bin` is not on your `PATH`
yet. Use `~/.local/bin/iridis` for now, or add `export PATH="$HOME/.local/bin:$PATH"` to
`~/.profile` and open a new terminal (on some systems, log out and back in).

To try Iridis without installing it, run `./Iridis-linux-x86_64/iridis`. To update,
download the new package and run its `install.sh`; your settings, tabs and recovery data
stay. To uninstall, run `~/.local/opt/iridis/current/uninstall.sh`. It keeps your settings
and logs; delete `~/.local/state/iridis` and `~/.cache/iridis` to remove those too.

### Windows

Iridis runs on Windows 10 and 11 (x86-64) with a GPU that supports Direct3D 11.

1. Download
   [Iridis-windows-x86_64.zip](https://github.com/jwsinner/iridis/releases/latest/download/Iridis-windows-x86_64.zip).
2. Right-click the zip and choose **Extract All…**. Iridis does not run from inside the
   zip.
3. In the extracted folder, double-click `iridis.exe`.

The build is not signed yet, so the first time, SmartScreen says it protected your PC.
Click **More info**, then **Run anyway**. Nothing is installed; delete the folder to remove
Iridis.

### macOS

There is no macOS download yet. The code builds for macOS but has not been tested on a Mac.
To try it anyway, [build it on your Mac](demo/build-macos-locally.md).

## Opening a project

Press Ctrl+O and pick the project folder. From a terminal:

```sh
iridis                     # the folder you used last
iridis ~/code/my_app       # a project folder
iridis lib/my_app.ex:42    # a file, at line 42
```

On Windows the command is `iridis.exe C:\path\to\my_app`.

Each download includes `sample_project`, a small OTP application with tests, to try
things on before you use your own code. On Windows it opens by itself the first time you
start Iridis. On Linux, `install.sh` prints the command that opens it.

After that, Iridis starts in the last folder you opened. Reopening a project brings back
its tabs with their cursors and scroll positions, the navigator tab and panels, the
expanded folders and any split editor groups.

### Trusted folders and Restricted Mode

Opening a folder never runs anything in it. A project's `mix.exs`, config files, formatter
plugins, version-manager files and macros all run code when a tool reads them, so Iridis
waits until you trust the folder.

A folder you have not trusted opens behind a dialog, **Trust this folder?**, that shows
what would run. **Trust Folder** remembers the folder and every folder inside it, then
starts the project's toolchain and the language server; the status bar shows Trusted.
**Open in Restricted Mode**, Escape or closing the dialog keeps it restricted; the status
bar shows Restricted Mode, and clicking it brings the dialog back.

In Restricted Mode you can browse, edit, save and search, use the Application view, read
routes, templates and schemas, search Hex and rename symbols. Iridis does not start
Elixir, Mix, the language server or a version manager, and the Elixir version in the
status bar is marked "(not verified)". Views that would run code, such as Run, Tests and
Debug, say so and offer **Trust Folder…**.

To take trust back, click Trusted in the status bar and choose **Revoke Trust**, or run
**Revoke Trust for This Folder**. Iridis asks before it stops anything that is running.
**Manage Trusted Folders…** lists every trusted folder. A project made with **New
Project…** opens trusted.

## Elixir and the language server

Iridis uses the Elixir and Erlang/OTP your project asks for in `.tool-versions` or
`mise.toml` (through asdf or mise), or the ones on your `PATH`. On macOS it also finds
Homebrew's Elixir when started from Finder. The version is shown at the right of the
status bar, for example "Elixir 1.20.5 · OTP 29.2".

### Set Up Elixir

If no Elixir or Erlang/OTP is found, a banner offers **Set Up Elixir…**. It opens the
toolchain doctor, which is also under **Elixir Toolchain…** in Help and the palette, and
behind the toolchain item in the status bar. It shows what was found and where, what the
project asks for, and whether the language server supports it.

**Install Elixir … on Erlang/OTP …** shows the plan first: each download (official
builds), where it goes (`~/.elixir-install`) and how it is checked (SHA-256). **Download
and Install** needs no administrator rights, and **Cancel** leaves nothing behind. Iridis
then installs Hex and Rebar if they are missing and uses the new toolchain for everything
it starts. Your shell files and `PATH` change only if you click **Add to my shell
profile…**, which shows the exact lines and writes them when you click **Add These
Lines**.

### The language server

Hover, completion, definitions, references and diagnostics come from
[Expert](https://github.com/expert-lsp/expert). The first time you trust a folder, Iridis
asks before it downloads Expert, and checks the download against its published SHA-256.
After that, Expert starts in the background whenever you open a trusted folder. Editing
never waits for it.

The status bar shows Expert's state: *starting*, the step it is on (*Building my_app*),
*ready*, or *crashed: restarting in N s*. Iridis restarts a crashed Expert with a growing
wait, up to 15 seconds, and stops after 5 crashes in a row. *Engine failed. Restart?* and
*looks stuck. Restart?* restart it when clicked. Click the item for details and a
**Restart Expert** button. The first build of a large project can take a minute or more;
until then, hover and completion stay empty.

## Finding your way

The navigator on the left has tabs for Files, Application, Search, Tests, Changes and
Packages. Ctrl+B shows or hides it.

**Go to File** (Ctrl+P) searches file names with fuzzy matching. **Go to Symbol**
(Ctrl+Shift+O or Ctrl+T) searches modules and functions in the project and its
dependencies: `sbad` finds `SampleBank.Account.deposit/2`.

The **command palette** (Ctrl+Shift+P or F1) lists every command with its key, and matches
aliases such as `theme`, `trust` or `repl`. A command that cannot run yet is greyed and
says why. In any list or panel, press `?` for the keys that work there, or press Ctrl+K
Ctrl+S anywhere.

**Find in Project** (Ctrl+Shift+F) searches every file, including unsaved text in open
tabs. The buttons in the search field turn on match case (**Aa**), whole word (**W**) and
regular expressions (**.\***). **Files to include** takes globs such as `lib/**, *.ex`.
`deps/` is skipped unless you tick **Include deps/**. To replace, type the replacement and
click **Preview Replace**: each change has its own checkbox, and **Replace N** applies the
ticked ones. Open files change in the editor, unsaved, and a file that changed after the
search is left alone. With regular expressions on, `$1` and `${name}` insert groups.

F12, or Ctrl+click, goes to a definition, including into `deps/` and Elixir's own source,
which open read-only. Alt+Left goes back. Shift+F12 lists references in the References
tab. Rest the mouse on a name for its docs and spec, or press Ctrl+K Ctrl+I. Breadcrumbs
above the editor show the module, the function and which clause the cursor is in.

The **Application view** (Ctrl+Shift+A) shows the project as Mix sees it: applications,
modules and tests, functions with arity and clause counts, then each clause head. Type in
its filter to narrow it. Its header says "Provisional · read from files" until Mix has
read the project in a trusted folder, then "Mix · dev". Once the language server has built
the project, functions that macros generated appear in italics with a macro tag.

## Editing

The editor highlights Elixir and HEEx (`.heex` files and `~H` sigils), matches brackets
and `do`/`end` pairs, auto-pairs brackets and quotes, indents after `do`, `fn` and `->`,
and folds modules, functions and literals. Ctrl+Alt+Up and Ctrl+Alt+Down add cursors.
**Toggle Line Numbers**, **Toggle Whitespace**, **Toggle Indent Guides**, **Toggle Inline
Diagnostics** and **Toggle Soft Wrap** apply to every editor and are kept.

**Completion** opens as you type, or with Ctrl+Space. Inserting a function fills in its
arguments and selects the first. Tab and Enter both accept by default; run **Completion:
Accept with Tab Only** or **Completion: Accept with Enter Only** to change that.

**Format Document** (Shift+Alt+F) and **Format Selection** (Ctrl+K Ctrl+F) use the
project's own formatter, including `import_deps` and plugins, as one undoable edit. They
need a trusted folder and never compile the project. **Toggle Format on Save** turns on
formatting when you save; a file that cannot be formatted is saved as typed, and **Show
Formatter Output** says why.

Ctrl+/ toggles a comment: `#` in Elixir, `<%!-- --%>` in `.heex` files and `~H`.

### Split editors

Ctrl+\ (**Split Editor Right**) and Ctrl+K Ctrl+\ (**Split Editor Down**) open another
editor group, as does dragging a tab to an edge of the editor area. Each group has its own
tabs. A file open in two groups shares its text and undo history, with a cursor in each.
Ctrl+1, Ctrl+2 and Ctrl+3, or Ctrl+K and an arrow, move focus; Ctrl+Alt+Left and
Ctrl+Alt+Right move a tab to the next group. A tab's right-click menu has **Close Other
Tabs**, **Close Tabs to the Left**, **Close Tabs to the Right** and **Pin Tab**.

![Two editor groups side by side](demo/img/b08-two-groups-dark.png)

### Saving, recovery and changes on disk

If a file changed on disk since you opened it, Ctrl+S asks whether to **Overwrite**,
**Reload from Disk** or **Cancel**. Iridis keeps a snapshot of unsaved text about once a
second. After a crash, the next start offers **Restore**, **Discard** or **Decide Later**,
and **Restore Unsaved Changes…** asks again later.

When another program changes an open file and you have no unsaved edits, the tab takes the
change as one edit, so Ctrl+Z brings back the text from before. If you do have unsaved
edits, a bar offers **Reload**, **Keep mine** or **Compare**. Files with CRLF line endings
keep them. Files that are not UTF-8 text open read-only.

### Deleting files

Del in Files sends the file or folder to the Trash (the Recycle Bin on Windows) without a
dialog, and the status bar offers **Undo**. Ctrl+Z in Files also brings it back, with its
tabs and unsaved changes, for the last 20 deletes within 10 minutes. **Delete
Permanently…** (Shift+Del) asks first, and so does any delete where there is no trash. The
palette also has **New File…**, **New Folder…** and **Rename…** (F2 in Files).

## Running your app

These commands need a trusted folder.

**Run** (the play button in the toolbar) starts `mix phx.server` in a Phoenix project or
`mix run --no-halt` otherwise, with a small read-only helper in the VM that lets the
runtime view look inside. **Run in IEx** starts `iex -S mix` in the Console tab. **Run
Plain (without the runtime helper)** starts the app without the helper. The Console tab
has **Stop** and **Detach**; Detach removes the helper and leaves the app running.

Save a file while the app runs and the app picks up the change without a restart; the VM
keeps its state. In Phoenix the run header shows *saved · next request*, then *reloaded*.
In IEx, press Ctrl+Alt+R (**Recompile in IEx**); it sends `recompile` only at an idle
prompt.

The Run tab lists this session's test runs and Mix tasks with the exact command, its
state, a **Stop** button and its output. Runs that need the same build directory wait
their turn, and a run waits while a `mix` in your terminal holds the build. **Mix:
Compile**, **Mix: Get Dependencies** and **Mix: Run Task…** run there. **Warm-Up on
Open…** can fetch and compile the project at low priority when you open it; your own runs
always go first.

### The terminal

Ctrl+\` opens the Terminal tab and Ctrl+Shift+\` opens another. In a trusted folder the
shell starts in the project with the project's Elixir first on `PATH`. Ctrl+Shift+C copies
and Ctrl+Shift+V pastes. Ctrl+click `lib/foo.ex:12` or a stack frame to open it. **Run
Configurations…** saves a Mix task, IEx session or program with its environment; variables
that look like credentials are masked, never saved, and asked for once per session. Agent
tools such as Claude Code run in the terminal like any other program, and Iridis picks up
the files they change.

## Tests

The Tests view lists ExUnit tests by app, file, module and `describe`, read from the test
files before any run. Run them from the view's header (**Run All**, **Rerun Failed**,
**Stop**), from a row, from the palette (**Run Test at Cursor**, **Run Tests in Current
File**, **Rerun All Failed Tests**), or by clicking the marker in a test file's gutter. If
files are unsaved, Iridis offers **Save All and Run** or **Run Without Saving**.

A run is green only when the tests passed and every result arrived. Otherwise it says "No
tests ran", "Results incomplete", or "interrupted" for a test whose VM stopped.

Click a failed test to open Test Results: the assertion, the **left** and **right** values
with their differences highlighted, the stack with your frames first, and the output
captured while it ran. **Rerun test (seed N)** reruns it with the same seed, and **Copy
reproduction** copies the `mix test` command. **Stale on save**, in the Tests header, runs
`mix test --stale` after each save; it is off by default.

New to Elixir? **New Project…** has a **Learn Elixir** card that creates nine exercises
(patterns, guards, pipes, maps, structs, `with`, a GenServer, a supervisor and,
optionally, a Phoenix route) as failing tests. The Tests view counts how many you solved.

## Reading errors

The Console, the Run tab, test logs and generator output show entries rather than raw
lines. A Phoenix request is one row with its verb, path, status and time; click it for its
params, logs and queries, with a hint when one query repeats (N+1). A GenServer crash is a
card with the process, the reason, the last message and the state as a searchable tree.
Stack traces show your frames and fold the rest. Repeated entries collapse with a count,
and in a compile cascade the first error is marked as the likely cause. Secrets are
masked. **Raw** shows the original text. **Paste as Readable Output** and **Open Last
Error in Readable View** do the same for copied text and the terminal.

![Three compile errors as readable entries, the first marked as the likely cause](demo/img/o01-compile-cascade-dark.png)

### Go to Suspect and quick fixes

Press F4, or click **Go to Suspect** on a failed test, a crash card, an output entry, a
Problems row or the "Recompile failed" banner. Iridis opens the line to look at, with a
card that says what failed and how sure it is: **certain** when the compiler or runtime
said so, **likely**, with the reason, when it is a heuristic. For a
`FunctionClauseError`, the card compares each clause with the arguments and highlights
the pattern or guard that failed, without running your code.

The card lists fixes where there is one: a misspelled name, an unused variable, alias or
import, a deprecation, a missing alias or `end`, a missing dependency, a missing clause, a
private function, or using the actual value in a failed assertion. Ctrl+. lists quick
fixes at the cursor, then refactorings; Alt+Enter applies the compiler's own suggestion.
Nothing changes until you apply a preview: each fix opens a diff, and **Apply** writes it
as one undo step. The suggestions come from what Elixir printed, the stack, the parse and
the index; no AI is involved.

Hold the mouse over a squiggle for the message and, for common errors, a short "In plain
words" explanation. Problems (Ctrl+Shift+M) lists everything by file. Most diagnostics
appear when you save.

## The debugger

The debugger needs OTP 29 and a trusted folder. On OTP 27 and 28 its commands are not
offered, and the Debug view offers **Open Toolchain…**. Only the paused process stops; the
rest of the system keeps running. Attaching to remote nodes is not in this alpha.

### Breakpoints

Click left of a line number, or press F9. A red dot means the breakpoint is set, a grey
ring that it could not be set (its tooltip says why), and an amber dashed ring that it is
waiting for its module to load. Right-click a
dot for **Condition**, **Log Message** (logs `#{expr}` and keeps running), **Hit Count**,
and **Stop In**, which limits it to one process, a registered name, or a GenServer
handling a message that matches a pattern such as `{:add, _item}`. Breakpoints move with
their code as you edit and are set at the new line when you save. Breakpoints in Elixir's
own modules and in modules with `@on_load` or NIFs are refused, with the reason.

### Starting and stepping

Press F5, click the **Debug** button (the bug) next to Run, or run **Debug App**. If the
app is already running from Run or Run in IEx, Debug attaches to it: same VM, same state,
no restart. Breakpoints stay set when Phoenix or IEx reloads the code. If the VM was
started without the debugger (Run Plain, or **Toggle Debugger on Launch** off), the Debug
view offers **Restart with Debugging**.

When a process stops, the editor marks its line, and the Debug view lists Paused
Processes, the Call Stack (your frames first) and Variables in Elixir syntax. Values also
appear at the ends of lines. F10 steps over, F11 steps into, Shift+F11 steps out, Ctrl+F10
runs to the cursor and F5 continues. Shift+F5 stops the app; **Detach** leaves it running.
Each pipeline stage, each `case`, `cond` and `with … else` clause head (when taken),
`if`/`else` branches and one-line `fn`s are places you can stop.

![Paused in a GenServer, with its mailbox open](demo/img/dbg07-mailbox-light.png)

### Evaluate, watches and BEAM views

Type an expression in the line under the Debug view's tabs and press Enter. It runs in the
selected frame, in a separate process, and the result goes to the Console tab. The Watches
tab evaluates its expressions at every stop. Passwords and tokens stay masked.

Mailbox lists the paused process's queued messages, its links and monitors. Callers lists
processes waiting in `GenServer.call` on it, with a countdown; **Hold** keeps their calls
from timing out while you look. **Break on Raise** (the lightning toggle) pauses where an
exception is raised. A crash in one of your processes shows a notice with the reason and
stack. History's **Record** keeps the last 1,000 calls, returns and exceptions of your
functions in the selected process.

### Debugging one test

Alt+click a test's gutter marker, or right-click it and choose **Debug Test**. While any
process is paused, the test waits too, so `assert_receive` and your own timeouts do not
fail because you were looking.

### IntelliJ keys

To use IntelliJ's debugger keys instead, add these lines to `keymap.txt`:

```
f9 DebugContinue
f8 DebugStepOver
f7 DebugStepInto
shift-f8 DebugStepOut
alt-f9 DebugRunToCursor
ctrl-f2 DebugStop
ctrl-f8 ToggleBreakpoint
shift-f9 DebugApp
```

## The runtime view

With the app running from Run or Run in IEx, run **Show Runtime** or click **Runtime** in
the Console. The header shows the node, the OTP, ERTS and Elixir versions and the uptime.
Iridis never starts distribution or connects to a node itself.

Supervision shows the applications and their supervision trees, with a badge on children
that restarted. Processes lists up to 2,000 processes with memory, mailbox length and
reductions; click a function to open its source. Nodes lists connected nodes. Select a
process and click **Inspect State** for a bounded, read-only snapshot of its state. Values
under secret-looking keys are masked until you click **Reveal**, and snapshots are never
written to disk.

The **Graph** switch in Supervision draws the tree as cards. Drag to pan, scroll or `=`
and `-` to zoom, `0` to fit, and `/` to search. **Filter** hides nodes by application,
kind, mailbox size or recent restarts. **Colour** tints cards by memory, reductions or
mailbox length. **Links** draws the selected process's links and monitors. Restarted cards
flash with the old PID, and crashed ones turn red with the reason. Drag cards to rearrange
them; the layout is saved with the project. Right-click a card for **Go to Source** or
**Kill Process…**, which asks first and works only for an app started with Run in `dev`.

### Evaluate and trace

Select an expression and press Ctrl+Shift+Enter (**Evaluate Selection**); with no
selection, the line is evaluated. It runs with the file's aliases and imports, even
unsaved ones, and the result opens under the code. It runs in the app started with Run,
otherwise in the IEx session, otherwise in a scratch VM that has your code but does not
start the app. The chip in the result's header shows which; **Evaluate: Choose Target…**
picks another. This works on OTP 27 and later.

Right-click in a function and choose **Trace Calls** to record each call. The Calls tab
lists the time, process, arguments, result and duration, with a link to the caller. A
trace stops by itself after 100 calls or 30 seconds; **Trace Again** restarts it.

![Tracing calls to a controller action](demo/img/c20-trace-dark.png)

## Refactoring and the macro viewer

### Rename

Put the cursor on a module, function or variable and press Shift+F6 or F2, or choose
**Rename…** from the right-click menu. The preview updates as you type, with a row per
file. A module rename covers aliases, structs, `import`, `require`, `use`,
`@behaviour`, tests, config and HEEx, and moves the file to match. A function rename
covers every clause and arity, pipes, captures, `@spec` and `defdelegate`. A variable
rename stays in its scope.

Iridis never edits a place it cannot prove is affected. Places such as a call inside a
`quote` or an atom passed to `apply/3` are listed under **May Also Be Affected** for you
to check. **Apply N Files** writes exactly the diff, unsaved edits included. **Undo** (or
**Undo Last Refactoring**) restores every file and moves files back; if you edited a file
since, Iridis asks first. Renames work in Restricted Mode.

### Restructure

Ctrl+. opens **Refactor This…**, which lists what applies at the cursor and says why the
rest do not: **Convert Pipe to Nested Calls**, **Convert to Pipe**, **Extract Function…**,
**Inline Variable**, **Extract Module Attribute…** and **Introduce Alias**. Each shows a
preview and applies as one undo step.

![Preview of Convert Pipe to Nested Calls](demo/img/c19-pipe-preview.png)

### The macro viewer

Ctrl+Shift+X opens a panel that shows the code a macro generates. With the cursor on a
call such as `use MyAppWeb, :controller` or `schema`, it shows the expansion with the
module's real aliases and imports. **One More Level**, **One Level Less** and **Expand
Fully** step through the levels. With the cursor inside a `defmacro`, the panel expands a
real call from the project (**Example Call** lists others) and follows your edits to the
`quote` as you type. Point at an `unquote` to highlight what it produced. Variables the
macro introduced are underlined in blue, the caller's in green, and `var!` in amber.

![The macro viewer expanding a use call](demo/img/c18-call-site.png)

Expansion runs your project's macros, so it needs a trusted, compiled project. It runs in
a separate scratch VM, never in your app, and stops any expansion that takes more than 5
seconds.

## Phoenix, HEEx and Ecto; Credo and Dialyzer

### Routes, HEEx and Ecto

**Phoenix: Show Routes** lists every route with its verb, path, handler, pipelines and the
number of `~p` paths that use it, read from your router. Enter opens the action, and
**Find Uses** lists the `~p` paths that point at a route. **Check with mix phx.routes**
confirms the list with Mix.

In HEEx, F12 on `<.component>`, an attribute or a slot goes to its declaration, and on
`~p"/path"` to its route. Completion offers components, their attributes and slots. An
unknown or missing attribute is flagged as you type and listed under Phoenix in Problems.

**Ecto: Show Schemas** shows each schema's table, fields, associations, embeds, changesets
and migrations. The Migrations tab shows each migration's status, with **Migrate**, **Roll
Back One…** and **New Migration…**; each shows the exact command and asks before it runs,
in `dev` only. Routes, HEEx and schemas work in Restricted Mode; the Mix commands need a
trusted folder.

### Credo and Dialyzer

If the project depends on `credo`, saving a file runs Credo on it. Its issues appear in
Problems and as squiggles, with each check's explanation. Alt+Enter disables a check for
that line. **Run Credo** checks the whole project, **Credo Filter** narrows by category
and priority, and **Toggle Credo on Save** turns the save check off.

**Run Dialyzer** is in the palette and the Problems toolbar. The first run builds the PLT,
with progress in the status bar; later runs reuse it.

## Git

Iridis runs your installed `git` (2.26 or later), so hooks, signing and credential helpers
behave as in your terminal. In a folder you have not trusted, hooks do not run, and the
commit box says so.

The status bar shows the branch, ahead and behind counts and the number of changed files.
Coloured bars beside the line numbers mark added, changed and deleted lines; click one for
the diff, and Alt+F5 and Shift+Alt+F5 move between changes.

The Changes view (Ctrl+Shift+G) lists staged and unstaged files. Stage or discard a file,
a hunk (the **+** in the diff's gutter) or selected lines (**Stage Selected Lines**).
Write a message and press Ctrl+Enter to commit, or tick **Amend**. Discarding an untracked
file sends it to the trash. Click the branch name at the top of the view to switch
branches or **Create Branch…**. **Fetch**, **Pull** and **Push** are in the view's **…**
menu and run in a Terminal tab, where git asks for anything it needs.

**Git: Toggle Blame** shows the date and author beside each run of lines; click one to
open its commit. **Git Log** and **Git: File History** list commits.

## Hex packages, new projects and generators

### Hex packages

Open the Packages view (the box icon) or run **Add Dependency…**, and type to search
hex.pm. Pick a package, its release, the requirement and the environments, then click
**Preview Change** to see the exact edit to `mix.exs`. **Add Dependency** makes the edit
as one undoable change and runs `mix deps.get`; it never compiles. If the fetch fails or
you cancel it, Iridis offers to restore `mix.exs` and `mix.lock`. **Remove Dependency…**
(right-click a package) shows the edit, the places your code uses the package and what
`mix.lock` will drop before anything changes.

### New Project

**New Project…**, on the welcome screen or in the palette, creates a Phoenix
(`mix phx.new`) or Elixir (`mix new`) project from a page of options and packages. It
shows the exact command before it runs. If Hex, Rebar or a generator is missing, nothing installs
until you click its button. A cancel or a failure leaves nothing behind.

### Generators

**Generate…** in the palette, or **New** in a folder's right-click menu, opens a form for
LiveView, HTML, JSON, Context, Schema, Authentication, Migration or Igniter tasks.
**Preview** runs the generator on a scratch copy of the project and shows every new and
edited file in one diff, including the routes Phoenix tells you to paste. Untick what you
do not want; **Apply** writes the rest as one step, and **Undo Last Generator** takes it
back.

## Vim mode and coming from Neovim

Vim mode is off by default. Turn it on with **Toggle Vim Mode** in the palette or the "Use
Vim keys?" switch on the first-run sheet. It has normal, insert, visual and replace modes,
operators, counts, registers, macros, `/` search and `:s`, Elixir text objects (`ie` and
`ae` for `do … end` blocks), `gd`, `K`, `]d` and a Space leader in the LazyVim style.
Ctrl+S, Ctrl+P and Ctrl+Shift+P keep working. Your own `nmap` and `imap` lines go in
`keymap.txt`. [vim-mode.md](alpha/vim-mode.md) lists what works and what is missing.

**Import from Neovim…** brings your mappings, leader and options across. With your
consent it runs Neovim headless, with downloads blocked and a 10-second limit, or it reads
your `init.lua` without running anything. You tick what to keep, and it goes into
`keymap.txt` as one block you can import again. [neovim.md](alpha/neovim.md) maps
Telescope, LSP keys, file trees and splits to Iridis.

## Settings, themes and the keymap

To change the theme, use command palette → **Theme: Light**, **Theme: Dark** or **Theme:
Follow System**. Ctrl+=, Ctrl+- and Ctrl+0 zoom the interface and the editor together.

To edit settings, press Ctrl+, or run **Open Settings File**. These lines apply as soon as
you save:

| Line | Meaning |
|---|---|
| `ui.theme system` | `system`, `light` or `dark` |
| `ui.font_family …` | interface font |
| `ui.font_size 13` | interface text size in pixels, 10 to 22 |
| `editor.font_family …` | code font |
| `editor.font_size 13` | code size in pixels, 8 to 32 |

The file ends with a commented list of every other setting, with its default and the
palette command that changes it. Those apply at the next start.

To change keys, run **Open Keymap File**. It opens `keymap.txt`, next to the settings
file. Each line is `<keys> <action> [context]`, for example `ctrl-e QuickOpen`, or
`ctrl-p none` to free a key. The file lists every action. Changes apply at the next start.

| What | Windows | Linux | macOS |
|---|---|---|---|
| Settings, keymap, sessions, recovery | `%LOCALAPPDATA%\Iridis\` | `~/.local/state/iridis/` | `~/Library/Application Support/Iridis/` |
| Logs | `%LOCALAPPDATA%\Iridis\logs\` | `~/.local/state/iridis/logs/` | `~/Library/Application Support/Iridis/logs/` |
| Elixir installed by Iridis | `%USERPROFILE%\.elixir-install\` | `~/.elixir-install/` | `~/.elixir-install/` |

Caches and the downloaded language server are in `~/.cache/iridis/` on Linux and
`~/Library/Caches/Iridis/` on macOS.

## Keyboard shortcuts

| Action | Windows and Linux | macOS |
|---|---|---|
| Command palette | Ctrl+Shift+P, F1 | ⇧⌘P, F1 |
| Go to File | Ctrl+P | ⌘P |
| Go to Symbol | Ctrl+Shift+O, Ctrl+T | ⇧⌘O, ⌘T |
| Open folder | Ctrl+O | ⌘O |
| Save / close tab | Ctrl+S / Ctrl+W | ⌘S / ⌘W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab | ⌃Tab / ⌃⇧Tab |
| Undo / redo | Ctrl+Z / Ctrl+Y | ⌘Z / ⇧⌘Z |
| Find in file / in project | Ctrl+F / Ctrl+Shift+F | ⌘F / ⇧⌘F |
| Go to definition / back | F12 or Ctrl+click / Alt+Left | F12 or ⌘-click / ⌃- |
| Find references | Shift+F12 | ⇧F12 |
| Completion / hover | Ctrl+Space / Ctrl+K Ctrl+I | ⌃Space / ⌘K ⌘I |
| Problems | Ctrl+Shift+M | ⇧⌘M |
| Toggle line comment | Ctrl+/ | ⌘/ |
| Format document / selection | Shift+Alt+F / Ctrl+K Ctrl+F | command palette |
| Toggle navigator | Ctrl+B | ⌘B |
| Files / Application view | Ctrl+Shift+E / Ctrl+Shift+A | ⇧⌘E / ⇧⌘A |
| Changes / commit | Ctrl+Shift+G / Ctrl+Enter | ⇧⌘G / ⌘↩ |
| Next / previous change | Alt+F5 / Shift+Alt+F5 | ⌥F5 / ⌥⇧F5 |
| Split editor right / down | Ctrl+\ / Ctrl+K Ctrl+\ | ⌃⌘\ / ⌘K ⌘\ |
| Focus editor group 1, 2, 3 | Ctrl+1, Ctrl+2, Ctrl+3 | ⌘1, ⌘2, ⌘3 |
| Terminal / new terminal | Ctrl+\` / Ctrl+Shift+\` | ⌃\` / ⌃⇧\` |
| Terminal copy / paste | Ctrl+Shift+C / Ctrl+Shift+V | ⌘C / ⌘V |
| Rename symbol | Shift+F6, F2 | ⇧F6, F2 |
| Quick fixes and Refactor This | Ctrl+. | ⌘. |
| Apply suggested fix | Alt+Enter | ⌥↩ |
| Go to Suspect | F4 | F4 |
| Macro viewer | Ctrl+Shift+X | ⇧⌘X |
| Evaluate Selection | Ctrl+Shift+Enter | ⇧⌘↩ |
| Recompile in IEx | Ctrl+Alt+R | ⌃⌥R |
| Toggle breakpoint | F9 | ⌘\ |
| Debug: continue or start / stop | F5 / Shift+F5 | ⌃⌘Y / ⇧⌘. |
| Debug: step over / into / out | F10 / F11 / Shift+F11 | F6 / F7 / F8 |
| Debug: run to cursor / Debug view | Ctrl+F10 / Ctrl+Shift+D | ⌃⌘C / ⇧⌘Y |
| Delete in Files | Del | ⌘⌫ |
| Keys for the current view | ?, Ctrl+K Ctrl+S | ?, ⌘K ⌘S |
| Zoom in / out / reset | Ctrl+= / Ctrl+- / Ctrl+0 | ⌘= / ⌘- / ⌘0 |
| Settings file / quit | Ctrl+, / Ctrl+Q | ⌘, / ⌘Q |

In pickers, Up and Down (or Ctrl+N and Ctrl+P) move, Enter picks and Escape closes. Escape
in any panel returns to the editor. On a Mac laptop, function keys need fn unless you set
them as standard function keys. ⌃Space is also macOS's shortcut for switching input
sources; if completion does not open, turn it off in **System Settings → Keyboard →
Keyboard Shortcuts → Input Sources**.

## Troubleshooting and reporting a problem

### Linux

Iridis draws with Vulkan. If the window stays black or Iridis does not start, install your
GPU's Vulkan driver: `mesa-vulkan-drivers` on Ubuntu, Debian and Fedora, or NVIDIA's own
driver. In a virtual machine without 3D acceleration, Iridis uses Mesa's software Vulkan,
and on Ubuntu 22.04 and Debian 12 the window may stay black. If Iridis closes
unexpectedly, start it from a terminal with `iridis` to see the error.

When the system's file-watch limit is reached, the status bar says **File watching
limited**, and changes in unwatched folders show when the window regains focus. Click the
item to copy the command that raises the limit.

### Windows

SmartScreen warns about the unsigned build: choose **More info**, then **Run anyway**. If
an Erlang installed by the toolchain doctor reports a missing
`vcruntime140.dll`, run `vc_redist.exe` from the new Erlang folder once, then reopen the
project.

### Logs

**Open Log Folder** (in Help or the palette) opens the logs: `iridis.log` for this session
and `iridis.previous.log` for the one before.

### Export Diagnostics

**Export Diagnostics…** collects what a bug report needs into one zip file: the Iridis
version and commit, your OS and GPU, the toolchain report, the recent performance trace,
the logs and your settings. On macOS it is in the Help menu; on Windows and Linux, use the
**?** button at the right of the toolbar or the palette.

Before you save, Iridis shows every file in the archive and its exact text. Secrets
(tokens, passwords, keys, cookies), e-mail addresses, your user and computer names, and
your project and home paths are replaced with placeholders such as `<redacted>`,
`<project>` and `~`. Read the files; if anything is there you would rather not share, do
not attach the zip. **Save Archive…** writes it to Downloads by default. Iridis never
uploads anything.

### Opening an issue

Open an issue at <https://github.com/jwsinner/iridis/issues/new/choose> using the bug
template ([its fields](alpha/issue-template.md)). Say what you did, what you expected and
what happened, attach the diagnostics zip, and name your system; on Linux, include the
distribution and desktop, for example "Ubuntu 24.04, GNOME on Wayland". A small project
that shows the problem helps most.
