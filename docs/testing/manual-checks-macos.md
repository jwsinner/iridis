# Manual checks on macOS

This is the maintainers' checklist for macOS: each section is a manual test of a feature or
fix, with the steps and what to look for. It was the macOS package's README until
2026-12-28 (ADR 1434). For how to use Iridis, see the [user guide](../user-guide.md).

Screenshots referenced as `docs/demo/img/…` are in [../demo/img](../demo/img/).

This is the Iridis test build made on your own Mac. It has the same features as the Windows
build: the editor (with Vim mode), project search, git, Hex packages, and, in a trusted
folder, Expert, ExUnit runs with a failure panel, Mix tasks, a terminal, Run in IEx, the
runtime view and the debugger. The full tour is in
[README-windows.md](manual-checks-windows.md). Everything there applies here, with the macOS
shortcuts below. It makes no stability promises yet. Please break it and tell us how.

This is the first time Iridis runs on macOS. The macOS code was type-checked on Linux, but
nothing has run on a Mac yet. Your first build and first launch are the test.

## Build it (once per update)

You need an Apple Silicon Mac with macOS 12 Monterey or later, and about 10 GB free.

**1. Xcode** (for GPUI's Metal shaders, and the C compiler and macOS SDK the build needs).
Install it from the App Store, open it once to accept the licence, then run in Terminal:

```sh
sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer
xcodebuild -downloadComponent MetalToolchain   # Xcode 26 and later; harmless if already there
```

Don't want Xcode? The Command Line Tools are enough (`xcode-select --install`). Then add
`--runtime-shaders` to the build command in step 4. The app then compiles its shaders each
time it starts, so its startup numbers are not the real ones.

**2. Rust** (rustup; the repository pins the exact toolchain and rustup fetches it by
itself):

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
```

**3. Elixir and Erlang/OTP** (to use the language features, tests and Run; the editor works
without them). Either Homebrew:

```sh
brew install elixir        # installs erlang too
```

or your version manager (asdf or mise) as you already use it. Iridis finds Homebrew's
Elixir even when you start it from Finder. With asdf or mise it follows your project's
`.tool-versions` or `mise.toml`. Or skip this step and let Iridis install them (see
[Setting up Elixir from Iridis](#setting-up-elixir-from-iridis)).

**4. Build** (from a clone of the repository):

```sh
git clone https://github.com/jwsinner/iridis.git && cd iridis
cargo xtask demo macos --smoke
```

The first build downloads crates and takes several minutes. Later builds are faster.
`--smoke` starts the finished app once on the sample project, waits until a file is
visible, quits, and prints the startup times. A window flashes up; that is expected.
The command stops early, with the exact fix, if Xcode, the Metal compiler or the Rust
toolchain is missing.

Among the checks it prints, a line `WARNING privacy: the binary holds this Mac's home
folder or user name` should no longer appear: the build replaces your home folder's path in
the source locations it records, as the Linux and Windows builds do
([ADR 1211](../adr/1211-linux-binary-checks.md)). Please tell us if you see it, with the
example it prints.

The result is in `target/demo/`:

- `Iridis-demo-macos-arm64/Iridis.app`, with `README.md`, `THIRD-PARTY-NOTICES.txt`, `LICENSE`, `NOTICE` and
  `sample_project/` next to it;
- `Iridis-demo-macos-arm64.zip`, the same folder zipped (for another Mac);
- `Iridis-demo-macos-arm64.build.txt`, with the commit and what was checked.

To update later: `git pull && cargo xtask demo macos --smoke`.

## Run it

```sh
open target/demo/Iridis-demo-macos-arm64/Iridis.app
```

Or double-click `Iridis.app` in Finder. Started from Finder, Iridis opens the
`sample_project` folder next to it, a small OTP app (`sample_bank`). Move the whole folder
anywhere you like. If `Iridis.app` is on its own (for example in `/Applications`), Iridis
opens the folder you used last, or asks for one. To open your own project, press **⌘O**, or
run `open -a target/demo/Iridis-demo-macos-arm64/Iridis.app --args ~/code/my_app`. The
`--args` matters: dropping a folder on the app's icon is not supported yet.

The app is signed ad hoc (no Apple developer certificate), which is fine on the Mac that
built it. If you copy the zip to another Mac through a browser or AirDrop, macOS blocks the
first launch. Go to **System Settings → Privacy & Security** and click **Open Anyway**, or
run `xattr -dr com.apple.quarantine Iridis.app`.

Nothing is installed outside these places:
- `~/Library/Application Support/Iridis/`: logs (`logs/iridis.log`), trusted folders
  (`trust.json`), sessions and unsaved-text snapshots;
- `~/Library/Caches/Iridis/`: caches, and the Expert download in `expert/` (Iridis asks
  before downloading it);
- `~/.elixir-install/`: only if you click Install in the toolchain doctor (below).

## Restricted Mode and trust

These work as on Windows. Opening a folder never runs anything in it. A folder you haven't
trusted opens behind a **Trust this folder?** dialog: **Trust Folder** lets Iridis start
Elixir, Mix and Expert for it; **Open in Restricted Mode** (focused, so Return picks it), Esc
or closing the dialog keep it restricted, and **Restricted Mode** in the status bar brings
the dialog back. The bundled `sample_project` opens restricted too: click
**Trust Folder** to see the toolchain checked and Expert start (the first time, Iridis asks
before downloading Expert for macOS arm64, checked against its SHA-256).

## Setting up Elixir from Iridis

If neither Elixir nor Erlang/OTP is found, a banner says so: **Set Up Elixir…** opens the
toolchain doctor (also from the palette, **Elixir Toolchain…**, or by clicking the
toolchain item at the right of the status bar). It shows what was found and from where
(Homebrew, asdf, mise, `PATH`, `~/.elixir-install`), what the project's `.tool-versions` or
`mise.toml` asks for, and whether Expert supports it.

**Install Elixir … on Erlang/OTP …** shows the plan first: each download (Erlang from
`github.com/erlef/otp_builds`, Elixir from `github.com/elixir-lang/elixir`), where it goes
(`~/.elixir-install/installs/…`, the official installer's layout), and how it is checked
(SHA-256, pinned in Iridis for the supported versions). **Download and Install** takes
about 10 seconds on a fast connection (~80 MB); **Cancel** at any point leaves nothing
behind. Iridis then installs Hex and Rebar into `~/.mix` if they are missing, and uses the
new toolchain for everything it starts. No administrator password, no Homebrew, nothing
compiled.

Nothing in your shell files changes. To get `elixir` and `mix` in Terminal too, click
**Add to my shell profile…**: it shows the exact lines for `~/.zshrc` (and bash or fish
if you use them) and writes them only when you click **Add These Lines**, keeping the old
file as `~/.zshrc.iridis-backup`. **Remove** takes them out again.

What to check on your Mac (please report each):
1. With no Elixir anywhere (or in a new macOS user account), open `sample_project`: the
   banner appears; install from the doctor; trust the folder; **Run All Tests** passes.
2. With Homebrew's Elixir, the doctor shows it as found ("Ready"), offers no install,
   and Iridis uses it.
3. **Add to my shell profile…** then a new Terminal window: `elixir --version` works.
4. Files Iridis downloads itself carry no quarantine flag, so Gatekeeper should not stop
   `erl` or `beam.smp`. If macOS blocks them anyway, please send the exact message.

## Warm-up on open, adding and removing dependencies

These work as described in README-windows.md ("Warm-up on open", and "Packages" → "Add
Dependency" and "Removing a dependency").
- **Warm-up on open:** open **Warm-Up on Open…** from the palette (⇧⌘P) and tick "Warm up
  on open". The next time a trusted project opens, the status bar shows "Warming up:
  compiling (dev)…" and then "Warmed up". A Run or test you start meanwhile goes first.
- **Adding a dependency:** **Add Dependency** in the package view now also runs
  `mix deps.get` and shows the result in the editor area. On success it shows the
  `mix.lock` changes and a **Compile** button. On failure it offers to restore `mix.exs`
  and `mix.lock`.
- **The Add Dependency button you could not find:** Preview Change, **Add Dependency** and
  Cancel now sit in a bar at the bottom of the package view that never scrolls away
  (`docs/demo/img/hex-add-footer.png`).
- **Removing a dependency:** in PACKAGES, hover an installed row and click the **−** box
  icon, or right-click (two-finger click) the row and choose **Remove Dependency…**. A declared package's
  view also has **Remove…** at the top. Before anything changes, you see the `mix.exs`
  edit, the references in your code ("2 references to jason's modules in 2 files" with the
  places), and what happens to `mix.lock`. **Remove Dependency** (or **Remove Anyway**)
  then runs `mix deps.unlock --unused` and shows the lock changes. Tick **Also delete
  deps/<name>** to run `mix deps.clean` too. Escape closes the view.
- **Please check:** remove a dependency your code uses (the warning should list where),
  then one nothing uses with **Also delete deps/…** ticked. Tell us if the **−** icon or
  the menu is hard to find.
- All of these need Elixir and Erlang on the `PATH` that Iridis sees (ADR 0370).

## Creating a new project

**File → New Project…**, the **New Project…** button on the welcome screen, or **New
Project…** in the palette (⇧⌘P) opens one page in the editor area, laid out like
start.spring.io (`docs/demo/img/c16-wizard-phoenix.png`):
- **Template:** Phoenix (`mix phx.new`) or Elixir (`mix new`). **Project:** name, module
  and location; mistakes are shown under the field as you type, and **Create** says why it
  is disabled. **Options:** each checkbox shows the generator flag it sets.
- **Packages:** search hex.pm or pick from the suggestions. A package that ships an Igniter
  installer (Oban, for one) gets a green **Igniter installer** badge and is set up by it
  (config, supervision tree, migration) through `mix igniter.new`
  (`docs/demo/img/c16-packages.png`). Others are added to `mix.exs`.
- **Preview:** the exact command that will run, then "Trust and open", then `mix deps.get`
  if needed, and the files the generator will write.
- **Toolchain:** if Hex, Rebar3 or the `phx_new` / `igniter_new` generator is missing, a
  **Required** row shows the exact command; nothing installs until you click its button
  (`docs/demo/img/c16-prerequisites.png`). Without Elixir, **Set Up Elixir…** opens the
  toolchain doctor.
- **Create** (or Return in a field) runs the command, with its output on the page
  (`docs/demo/img/c16-running.png`). The project is built in a hidden folder next to the
  target and moved into place at the end, so **Cancel** or a failure leaves nothing behind.
  The new project then opens trusted: no trust dialog (`docs/demo/img/c16-created.png`).

Please check on your Mac:
1. A Phoenix project with PostgreSQL and Oban (needs the network; about a minute). Start
   Postgres (`brew services start postgresql`, user `postgres` / password `postgres`, or edit
   `config/test.exs`), then **Run All Tests** in the new project.
2. An Elixir library with "Supervision tree" ticked: **Run All Tests** passes.
3. Press **Cancel** while a Phoenix project is generating: nothing is left in the folder.
4. Tell us if anything you expected from IntelliJ or start.spring.io is missing.

## Generators: preview before they write (C-17)

**Generate…** in the palette (⇧⌘P), **New ▸ LiveView Resource… / Migration… / Other
Generator…** on a folder in Files (`docs/demo/img/c17-files-new.png`), or the wand button in
the Application view's header (`docs/demo/img/c17-app-view.png`) opens the Generate page in
the editor area. Right-clicking `lib/shop/catalog` fills in the `Catalog` context.
- **The form** (`docs/demo/img/c17-form.png`): pick LiveView, HTML, JSON, Context, Schema,
  Authentication, Migration or an Igniter/other task. Fill in the context, schema and table
  (the table follows the schema until you edit it), then the fields. Each field gets a type
  from a list (`references`, `array` and `enum` ask for their extra part). The options are
  checkboxes, each showing the flag it sets. The command box shows exactly what will run,
  and a mistake is shown next to its field once you type.
- **Preview** (or Return in a field) runs the generator in a scratch copy of the project.
  Your folder is not touched (`docs/demo/img/c17-running.png`). If the generator asks a
  question, it appears as a card with Yes / No / an answer box
  (`docs/demo/img/c17-prompt.png`).
- **Changes** (`docs/demo/img/c17-preview.png`): every new and edited file with +/− counts,
  and one diff below. Click a file to jump to it, and untick a file to leave it out. The
  routes Phoenix tells you to paste are added to `router.ex` for you and shown in the diff
  (`docs/demo/img/c17-router-diff.png`). Untick **Routes** in Next Steps to add them by
  hand instead.
- **Apply N Files** writes exactly the bytes in the diff, as one step. Open tabs update in
  place and stay clean (`docs/demo/img/c17-router-editor.png`). **Next Steps** lists what
  the generator said to do: migrate, add routes, run `deps.get`
  (`docs/demo/img/c17-steps.png`, `docs/demo/img/c17-applied.png`).
- **Undo** (on the page, or **Undo Last Generator** in the palette) restores the edited
  files and deletes the new ones and their empty folders (`docs/demo/img/c17-undone.png`).
  A file you changed after applying is never overwritten. Iridis lists such files and asks
  first. **Redo** writes the same bytes again.
- **Authentication** (`phx.gen.auth`): `docs/demo/img/c17-auth-form.png`,
  `docs/demo/img/c17-auth-preview.png` (20 new files, 6 edited),
  `docs/demo/img/c17-auth-applied.png`.
- **Unsaved edits and trust.** A file with unsaved edits that the generator would change is
  marked, and **Save All** is offered before applying. In a folder you have not trusted,
  nothing runs: the button says **Trust Folder…**.

Please check on your Mac:
1. In `fixtures/phoenix` (trusted), **Generate LiveView Resource…** with `Catalog`, `Item`,
   `items`, fields `name:string` and `price:decimal`. **Preview**, then look at the diff,
   **Apply**, read Next Steps, then **Undo**. `git status` is clean again.
2. **Generate Authentication…**, **Preview**, **Apply** with `router.ex` open in a tab: the
   tab updates and has no unsaved dot.
3. Edit a generated file after applying, then **Undo**: Iridis asks before leaving that file
   alone.
4. Tell us if anything is missing compared with IntelliJ's or RubyMine's generator dialogs.

## Application view

It works as described in README-windows.md ("Application view"): apps → modules →
`function/arity` with clause counts → clause heads, from the workspace index, with a
filter and keyboard navigation. On the Mac: ⇧⌘A focuses it, ⌘F focuses its filter,
Escape clears it, the arrow keys move and open, Return opens the source. In a trusted
folder, entries that macros made appear in italics with a **macro** tag once Expert has
built the project. What to check: open `sample_project`, press ⇧⌘A, open a module, type
in the filter; trust the folder and, after Expert is ready, look for *macro* entries
(`SampleBank.InterestScheduler.max_rate_bps/0`, made by `defconst`: `docs/demo/img/c03-macro-maxrate.png`).

## Terminal, run configurations and links

These work as described in README-windows.md ("Terminal, run configurations and stack-frame
links"), with Mac keys:
- **⌃`** (Control, as in VS Code) shows the **TERMINAL** tab; **⌃⇧`** opens another. The
  shell is your login shell (`$SHELL -l`, as Terminal.app does), in the project folder, with
  the project's Elixir and Erlang put first on `PATH`.
- **⌘C** copies the selection, **⌘V** pastes, **⌘A** selects all. **⌘-click** a
  `lib/foo.ex:12` frame to open it (underlined while ⌘ is held). Plain click in the RUN
  dock and the CONSOLE's app output.
- **Please check:** in a new terminal tab, run `which elixir` and `elixir --version`. They
  should name the toolchain shown in the status bar. If they name Homebrew's
  (`/opt/homebrew/bin/elixir`), your login profile (`/etc/zprofile`'s `path_helper` or
  `brew shellenv` in `~/.zprofile`) moved it ahead of the project's: tell us (ADR 0411
  defers the fix). Also try `vim`, `htop` (if installed) and `less` on a long file, a
  selection with the mouse and ⌘C/⌘V, and a run configuration with a secret variable.

## Save and reload without restarting (C-10)

1. Open `fixtures/phoenix` (trusted), start the app's run (`mix phx.server`), and open
   http://localhost:4000/products.
2. Edit a template or controller and save. The run's header shows *saved · next request*.
   Reload the page: the change appears, the header shows *reloaded*, and the VM was never
   restarted.
3. Start IEx (from the Run dock or a terminal tab), edit a module, save, then press ⌘⌥R
   (Recompile in IEx). It sends `recompile` only at an idle `iex>` prompt.

## Debugger engine check (DBG-02, pending on macOS)

This checks the debugger's engine (see "Debugger" below for the UI) on your Mac, with
the same gated test as on Linux. You need a checkout with Rust (as in
`build-macos-locally.md`), Elixir 1.20.5 on OTP 29 first on `PATH` (the C-14 install, or
your own), and Hex packages in your local cache (run `mix deps.get` once in a copy of
`fixtures/phoenix`; the test itself never contacts hex.pm).

```sh
elixir --version                     # must say "compiled with Erlang/OTP 29"
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-runtime --test debug_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `3 passed`, and a `PERF debug.instrument … p95=… ms` line (the budget is 100 ms).
Please send the whole output, pass or fail. On OTP 27/28 the same command passes with only
the "no debugger" checks.

Then the debug session (DBG-03), in the same shell, with a release build:

```sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test session_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `3 passed`, with `debug.break` and `debug.step` lines (budgets: p95 10 ms and
15 ms), a priority line saying how many stops overlapped the PROCESSES answer, and
`re-armed 4 breakpoints`. Please send the whole output.

Then stepping (DBG-04), in the same shell. The `debug.step` line above is now a real step
over.

```sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test stepping_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `1 passed`, with 17 `ok` lines: one per step scenario, the two processes stepping
at once, and run to an unbreakable line. Each `ok` line ends with the stops it saw. After
them comes a small table of step latencies. Please send the whole output, pass or fail.

Then variables and evaluation (DBG-05), in the same shell.

```sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test values_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `4 passed`. It checks the variables table (rebinding with earlier values, a
macro's own `tmp` beside yours), `Map.keys(conn.params)` and `get_format(conn)` in the
Phoenix controller while the paused process's reductions stay the same, that passwords
and tokens stay `*****` in results, pages, watches and log lines, and conditions, hit
counts and log points. Near the top it prints `per hit: false condition … us, hit count
only … us, log point … us` (about 23, 2 and 79 µs here). Please send the whole output,
pass or fail.

## Refactoring (C-19)

Rename and restructure Elixir code with a preview of every file it changes, applied as one
step that one Undo puts back, file moves included. It works in restricted mode too: nothing
runs, Iridis only reads and writes your files.
- **Rename** the module, function or variable under the cursor: **⇧F6 (or F2)**, **Rename…**
  in the editor's right-click menu (`docs/demo/img/c19-context-menu.png`), or **Rename
  Symbol…** in the palette.
  - The name field starts with the current name. For a module, its last part is selected
    (`docs/demo/img/c19-rename-start.png`).
  - The preview follows as you type (`docs/demo/img/c19-rename-module.png`): how many files,
    changes and moves, every file as a row (`organizations.ex → teams.ex` for a move) and
    one diff below. Click a row to jump to its diff, and untick a row to leave the file out.
- **What a rename covers:**
  - **Modules:** every alias (also `as:` and `alias A.{B, C}`), struct, `import`,
    `require`, `use` and `@behaviour`, plus tests, config, HEEx and, with the tick on,
    strings, docs and comments. Aliases that a `use` brings in (Phoenix's
    `use MyAppWeb, :controller`) are followed too. The file moves to match the new name,
    and the test module and its file can follow (ticks).
  - **Functions** (`docs/demo/img/c19-rename-function.png`): every clause and arity,
    calls, pipes, captures, `@spec`, `import … only:` and `defdelegate`.
  - **Variables:** within their scope.
- **Never a silent edit.** What Iridis cannot prove is listed under **May Also Be Affected**
  and left alone: a call inside a `quote`, an atom that may name the function
  (`apply/3`), a template component with the same name. Click a row to go there. A rename
  that would break code is refused with the reason (`docs/demo/img/c19-conflict.png`: a
  name the module already defines).
- **Unsaved edits are included** (`docs/demo/img/c19-unsaved.png`): the row says "unsaved:
  Apply saves it". Apply writes the change with your edits, and the tab is clean. Undo gives
  the tab its unsaved text back.
- **Apply N Files** writes exactly the diff (`docs/demo/img/c19-applied.png`). A moved file's
  tab follows it (`docs/demo/img/c19-moved-tab.png`). **Undo** (on the page, or **Undo Last
  Refactoring** in the palette) restores every file and moves files back
  (`docs/demo/img/c19-undone.png`). A file you edited after applying is never overwritten:
  Iridis asks first.
- **Restructure** with **⌘.** (Refactor This…, `docs/demo/img/c19-refactor-this.png`),
  the right-click **Refactor ▸** submenu, or the palette. The list puts what applies at the
  cursor first and says why the rest do not:
  - **Convert Pipe to Nested Calls** (`docs/demo/img/c19-pipe-preview.png`) and **Convert to
    Pipe**, laid out as `mix format` would;
  - **Extract Function…** (select statements or an expression; the variables it uses
    become parameters);
  - **Inline Variable**;
  - **Extract Module Attribute…** (select a literal);
  - **Introduce Alias** (cursor on `A.B.C`).

Please check on your Mac:
1. In the `phoenix-with-deps` fixture (`cargo xtask fixtures fetch phoenix-with-deps`) or any Phoenix app, open
   `lib/hexpm/accounts/organizations.ex`, put the cursor on `Organizations` in the
   `defmodule` line, press **⇧F6** and type `Teams`. Look through the preview, **Apply**,
   then check that `mix compile --warnings-as-errors` passes. Then **Undo**: `git status`
   is clean again.
2. Rename a function that has unsaved edits in its file: after **Apply**, the tab has no
   unsaved dot; after **Undo**, the dot and your edits are back.
3. **⌘.** on a `|>` line: **Convert Pipe to Nested Calls**, then **Convert to Pipe**
   gives the original back.
4. Tell us what IntelliJ's refactoring dialog does that this does not.

## Macro viewer

It works as described in README-windows.md ("Macro viewer"), with **⇧⌘X** to toggle it.
- Cursor on a macro call (`use ShopWeb, :controller`, `embedded_schema`, your own macro):
  the panel shows its expansion with the module's real aliases and imports, and steps
  through levels (`docs/demo/img/c18-call-site.png`).
- Cursor inside a `defmacro`, or a `quote` helper of a `__using__` (Phoenix's
  `def controller do quote do …`): the panel expands a real call of it from your project,
  or one you type.
  - Edit the `quote` body without saving, and the panel follows as you type, a frame or
    two behind each key (`docs/demo/img/c18-phoenix-authoring.png`).
  - Point at an `unquote(...)` to light up what it produced, and the other way round
    (`docs/demo/img/c18-authoring-hover.png`).
- Hygiene colours: the macro's variables blue, the caller's green, `var!` amber
  (`docs/demo/img/c18-schema-hygiene.png`).
- Errors show as a card with a link to the line (`docs/demo/img/c18-error.png`).
- Trusted folders only (`docs/demo/img/c18-untrusted.png`). The code runs in a separate
  scratch VM, never your app.
- **Please check** on the Mac:
  - how long the first expansion takes after ⇧⌘X (the scratch VM starting, ~1 s here);
  - that typing in a `quote` body stays smooth while the panel is open;
  - that the panel's text and colours read well in both light and dark.

## Debugger (DBG-10)

It works as described in README-windows.md ("Debugger"), with Xcode's keys:

| Action | Key |
|---|---|
| Continue (or start Debug) | ⌃⌘Y |
| Step Over / Into / Out | F6 / F7 / F8 |
| Run to Cursor | ⌃⌘C (also in the editor's right-click menu) |
| Toggle Breakpoint | ⌘\ |
| Stop | ⇧⌘. (⌘. is Refactor This) |
| Show the Debug view | ⇧⌘Y |

- It needs Elixir on **OTP 29 or newer** and a trusted folder. On OTP 27/28 the Debug view
  offers **Open Toolchain…** (`docs/demo/img/dbg10-needs-otp29-dark.png`).
- Screenshots: `docs/demo/img/dbg10-stopped-dark.png` (a stop), `dbg10-step-light.png`
  (after Step Over), `dbg10-two-paused-dark.png` (non-stop),
  `dbg10-breakpoint-editor-light.png` (right-click a breakpoint). The breakpoint editor's
  Condition, Log Message and Hit Count, the Watches tab and the Console tab are DBG-05's
  (README-windows.md, "Debugger").
- DBG-13: results and watch values open as trees, a breakpoint set before Debug waits
  without an error while the app starts, and raise notices cover modules loaded just
  before the raise. Check steps 12–14 of README-windows.md ("Debugger"), with ⌃⌘C for Run
  to Cursor.
- **IntelliJ keys instead:** add these lines to `keymap.txt` (*Open Keymap File*):

  ```
  alt-cmd-r DebugContinue
  f8 DebugStepOver
  f7 DebugStepInto
  shift-f8 DebugStepOut
  alt-f9 DebugRunToCursor
  cmd-f2 DebugStop
  cmd-f8 ToggleBreakpoint
  ctrl-d DebugApp
  ```

Please check on your Mac:
1. In `fixtures/phoenix` (trusted, OTP 29), set a breakpoint on line 7 of
   `lib/shop_web/controllers/product_controller.ex` and press **⌃⌘Y**. Open
   http://localhost:4000/products: Safari waits, and Iridis shows the stop.
2. Press **F6** twice: the band moves to line 9, then line 11. Then **⌃⌘Y**: the page
   loads.
3. Reload the page in two Safari tabs: two processes are paused, and the second is
   announced without taking your selection.
4. Tell us how the stop, the stack and the variables read next to Xcode's debug area, in
   light and dark.
5. Right-click the dot on line 7 and type the **Condition** `conn.params["page"] == "2"`,
   then press Enter. The dot gets an `=`. Open /products: it does not stop. Open
   /products?page=2: it stops.
6. While it is paused, type `Map.keys(conn.params)` in the line under the Debug view's
   tabs and press Enter. The **Console** tab opens with `Map.keys(conn.params) = ["page"]`.
   Hover the row for the whole value and how long it took.
7. In the **Watches** tab, add `conn.request_path`. It shows `"/products"` now and at
   every later stop.
8. Right-click line 9, set the **Log Message** `format #{get_format(conn)}` and press
   Enter. The dot becomes a diamond. Reload the page: it does not wait, and the Console
   tab shows `format html` with a diamond.
9. Change line 7's condition to `conn.nope == 1`. At the next request it stops anyway,
   and a notice says "Breakpoint condition failed". The dot shows `!`, and its tooltip and
   the Breakpoints tab show the error.
10. Revoke the folder's trust. The console line and the Condition and Log Message
   fields now say the folder must be trusted. Hit Count still works.
11. Tell us how the console, the watches and the breakpoint editor compare with Xcode's
    (`po` in the debug console, breakpoint conditions and actions).

## Debugger: BEAM-only (DBG-07)

What only the BEAM can show, in the same Debug view (OTP 29, a trusted folder):
- **Mailbox** tab: the selected paused process's queued messages. Each shows its kind
  (call, cast, system, exit, down), its sender and a preview, plus the process's links
  and monitors. Secret fields show `*****`, as in Variables.
- **Callers** tab: the processes waiting in `GenServer.call` on the paused process,
  soonest to time out first. Each has a live countdown and a bar against its timeout
  (5 s by default). **Hold** pauses them too, so their calls do not time out while you
  look. **Release** (or continuing) lets them go.
- **Stop In** (right-click a breakpoint's dot): **Any Process**, **This Process** (the
  one selected in the Debug view), **Named** (a registered name such as `Shop.Cart`), or
  **Handling**: a GenServer, by name or the selected process, while it handles a message
  that matches an Elixir pattern such as `{:add, _item}`. The dot's tooltip says the
  scope in words.
- **Break on Raise** (the toolbar's lightning toggle): a process pauses where an
  exception is raised, with that line's variables, in modules that have breakpoints (or
  a recent step). Such a stop can only continue, and its row shows the exception. A raise
  in your other modules shows a notice instead.
- **Crashes:** when one of your processes crashes, a notice says so. Click it for the
  reason and the stack, and, when its history was recorded, its last calls.
- **History** tab: **Record** keeps the last 1,000 calls, returns and exceptions of your
  functions in the selected process. Recording costs a few microseconds per call (ADR
  0605), only in the recorded processes. Your own `:dbg` and `:recon_trace` sessions keep
  working beside it.

Screenshots: `docs/demo/img/dbg07-callers-dark.png` (the catalog's Agent paused, two
requests counting down), `dbg07-mailbox-light.png` (the second request's queued call),
`dbg07-raise-dark.png` (a stop at a `raise`, the step buttons off).

Please check, in `fixtures/phoenix` (trusted, OTP 29):
1. Right-click line 33 of `lib/shop/catalog.ex`. Under **Stop In**, choose **Handling**,
   type `Shop.Catalog` as the GenServer and `{:get, _}` as the pattern, and press
   **Done**. Hover the dot: "… while Shop.Catalog handles {:get, _}".
2. Press **⌃⌘Y**, open http://localhost:4000/products and click **Keyboard**. The catalog's
   Agent stops at line 33, not the request: the request is waiting for it.
3. Open the **Callers** tab. The request process counts down from 5 s with a bar. Press
   **Hold** before it runs out, wait 10 seconds, then continue: the page loads. Without
   Hold, the same wait ends with the request crashing on its timeout. Try it.
4. Paused again, click **Mouse** in a second Safari tab. The **Mailbox** tab lists one
   **call** from the second request, `{:get, #Function<…>}`.
5. In the **History** tab, press **Record**, continue, and load a product page again. The
   Agent's calls of `Shop.Catalog` functions are listed, newest last.
6. Remove line 33's breakpoint, add a plain one on line 36, and turn on **Break on Raise**
   in the toolbar. Open http://localhost:4000/products/12345: it stops at line 36.
   Continue: it stops at line 33 on the `raise`, with `id = 12345` in Variables and
   "Shop.Catalog.NotFound: product 12345 not found" on the process row. The step buttons
   are disabled. Continue: the 404 page.
7. Remove the breakpoints, wait half a minute (a module stays instrumented 30 s after its
   last breakpoint), and open /products/12345 again. There is no stop, but a notice says
   `Shop.Catalog.NotFound` was raised in `Shop.Catalog.get_product!/1`.
8. Tell us how the Mailbox, Callers and History tabs read in light and dark, next to
   what you would use today (`:observer`, `:sys.get_state`, `:dbg`).
## Debugger: line fidelity (DBG-06)

Every line you would break on now stops, and a pipeline shows each stage's value:
- **Pipelines:** each stage on its own line is a stop, in order. When it returns, its value
  shows at the end of its line as `→ value`, and the Variables tab lists the values after
  your variables: `|> Changeset.cast :17 = #Ecto.Changeset<…>` (hover a row for which stage
  of which pipeline it is). They are the debugger's, not variables of your code, so the
  console cannot name them.
- **Clause heads:** a breakpoint on `{:error, reason} ->` (in `case`, `cond`, `with … else`,
  `receive`, `try`, a multi-line `fn`) stops only when that clause is taken, with its
  variables bound. `else` branches of `if` and bodies that start with a literal (`:ok`)
  stop too, as do `cond` conditions, comprehension filters and bodies, and the last line of
  a function that ends in `{x, y}`.
- **`kind =` above `case`:** the statement stops once, on the `case` line.
- **Code a macro generated** (`use`, a router's `get`): the breakpoint's tooltip names the
  macro and the line of its call.

Screenshots: `docs/demo/img/dbg06-pipeline-dark.png` / `-light.png` (a four-stage
pipeline stepped to its end, each stage's value at its line), `dbg06-clause-head-*.png`
(a stop on a `case` clause head), `dbg06-one-line-fn-*.png` (a stop inside a one-line
`fn`).

Please check, in `fixtures/phoenix` (trusted, OTP 29):
1. Open `lib/shop/catalog/product.ex`, set a breakpoint on line 17 (`|> cast(…)`) with
   **⌘\** and press **⌃⌘Y**. Open http://localhost:4000/products/new: it stops on
   line 17.
2. Press **F6** three times: the band moves to 18, 19 and 20. Lines 17, 18 and 19 end
   with `→ #Ecto.Changeset<…>`, and the Variables tab lists `|> Changeset.cast`,
   `|> Changeset.validate_required` and `|> Changeset.validate_length` under a rule after
   `attrs` and `product`. Press **⌃⌘Y**: the form loads.
3. Remove it. In `lib/shop_web/controllers/product_controller.ex`, set a breakpoint on
   line 30 (`{:error, %Ecto.Changeset{} = changeset} ->`). Submit the New Product form with
   the name `x`: it stops on line 30 with `changeset` in Variables. Submit it again with a
   valid name and price: no stop.
4. Set a breakpoint on line 33 of `lib/shop/catalog.ex`, open
   http://localhost:4000/products and click **Keyboard**. It stops in `get_product!/1`. Press **⌃⌘Y**: it
   stops on line 33 again, inside `&Map.get(&1, id)`, in the catalog Agent's process.
5. Hover a breakpoint on line 2 of the controller (`use ShopWeb, :controller`): the tooltip
   ends "In code the Phoenix.Controller.Pipeline macro generated, called on line 2".
6. Tell us how stepping through a pipeline reads next to IntelliJ's stream debugger or
   Xcode's variables view, and whether any line you tried to break on still moved.

Engine check, in the shell of "Debugger engine check" above:

```sh
IRIDIS_ELIXIR_TESTS=1 cargo test --release -p ide-debug --test lines_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `2 passed`. It compares the variables module's breakable lines with a snapshot,
steps a four-stage pipeline (1, 2, 3, then 4 stage values), stops on clause heads only when
taken, and runs the fixture's tests with every module instrumented (`DBG06 instrumented 28
of 28; failed []; warnings []`). Please send the whole output, pass or fail.

## Debug one test (DBG-08)

Every test can run under the debugger, and its breakpoints stop in the test itself as
well as in the code it calls.

- **From the gutter:** left-click a test's marker to run it, as before. **⌥-click** debugs
  it. **Right-click** the marker for a menu with *Run Test '…'* and *Debug Test '…'*.
  Module and `describe` lines work the same way.
- **From the Tests view:** hover a row (or select it) for the bug button next to Run, or
  right-click the row for *Debug …*.
- It runs the test's own command (`mix test path:line --trace`) with the debugger. Before
  the first test starts, it waits until your breakpoints are armed. ExUnit's timeouts are
  off while you are paused (`--trace` also runs tests one at a time). While any process
  is paused, the test itself waits too, so a process paused at a breakpoint does not fail
  the test waiting for its message (`assert_receive`, a timeout you wrote such as
  `assert_receive msg, 500`, and `refute_receive` alike); an `assert_receive` whose
  message never comes fails at its usual wait. Stepping into or over a `GenServer.call`
  in the test while the server is paused does not time out the call either, and stepping
  the process the test waits for costs it none of its wait (steps up to 2 s). Stepping
  over the test's own lines works while another process, such as a task it started, is
  paused, and a call stepped over keeps waiting while other messages (PubSub, telemetry,
  `:timer.send_interval`) reach the test. Results still go to the Tests view and the Run
  dock.
- **Stop** (the Debug view, or the Tests view's Stop) resumes everything, then ends the
  run; the VM exits.
- It needs OTP 29 and a trusted folder. On OTP 27/28 the Debug view explains this and
  offers **Open Toolchain…**, as the app's Debug button does.

Please check on your Mac:
1. In `fixtures/phoenix` (trusted, OTP 29), open
   `test/shop_web/controllers/product_controller_test.exs`. Click line 5's number to set
   a breakpoint. In `lib/shop_web/controllers/product_controller.ex`, set one on line 7.
2. Back in the test file, right-click the marker on line 4 and choose
   *Debug Test 'GET /products lists products'*. The Debug view says *Starting the Test
   with the Debugger*, then stops on line 5 of the test.
3. Press **⌃⌘Y**: it stops on line 7 of the controller, with `conn` in Variables.
   Press **⌃⌘Y** again: the test passes and turns green in the Tests view and the
   gutter.
4. **⌥-click** the same marker: it stops on line 5 again. Wait more than a minute and then
   continue: the test still passes (no timeout).
5. Debug it once more and press **Stop** (⇧⌘.) while it is paused. The run ends as
   *cancelled* within a second, and no `beam.smp` process is left (Activity Monitor).
6. In the Tests view, hover the test's row: a bug button appears next to Run. Right-click
   the row: *Debug test GET /products lists products* is under *Run …*.
7. Tell us how this compares with debugging a test in Xcode (the diamond's context menu).

## Evaluate and trace in the running app (C-20)

Run Elixir from the editor in the VM Iridis started, and watch a function's calls as they
happen. It works on OTP 27 and later, with or without the debugger.

- **Evaluate Selection (⇧⌘↩):** select an expression and press ⇧⌘↩. With no selection,
  the cursor's line is evaluated. It runs with the file's aliases and imports, even ones
  you have not saved yet. The result shows as a card under the expression. Click a row's
  arrow to open a list, map or struct; large values load as you expand them. Escape, or
  any edit to that file, closes the card. An error shows in the card, and the expression
  gets a red squiggle.
- **Where it runs:** in the app (**Run**), else in the IEx session (**Run in IEx**), else
  in the macro viewer's scratch VM, which has your code but does not start the app. The
  chip in the card's header shows the target. Click it, or use *Evaluate: Choose
  Target…* in the palette, to pick one. When the VM runs with a `MIX_ENV` other than
  `dev`, or a custom run configuration started it, Iridis asks once before the first
  evaluation there.
- **Trace Calls:** right-click in a function and choose *Trace Calls*, or use the palette,
  or right-click a line number and use *Trace Calls* in the breakpoint editor.
  - A pulse icon marks the function's first line while it is traced. Click it for the
    last calls, Stop, and Show Calls.
  - The **Calls** tab in the bottom dock lists every call: when it happened, the process,
    the arguments, the return value or the exception, and how long it took. Select a row
    for the details and a link to the caller's line.
  - A trace stops by itself after 100 calls or 30 seconds. *Trace Again* starts the same
    trace once more.
- Nothing runs in a folder you have not trusted: the card says so, and Trace Calls says
  so in the status bar.
- Screenshots from Linux, in both themes: `img/c20-eval-*.png` (a value, expanded),
  `img/c20-error-*.png`, `img/c20-trace-*.png` (the gutter popover and the Calls tab),
  `img/c20-calls-*.png` and `img/c20-untrusted-*.png`.

Please check on your Mac:
1. Open `fixtures/phoenix` (trusted) and press **Run**. Wait until the Application view
   shows the app.
2. Open `lib/shop_web/controllers/product_controller.ex`. On line 7, select
   `Catalog.list_products()` and press **⇧⌘↩**. A card shows a list of 3 products, with
   the time it took. Expand the list, then one product. Press Escape.
3. Type `Shop.Catalog.list_products() |> length()` on a new line, select it and press
   **⇧⌘↩**: the card shows `3`. Undo the line.
4. Select `Catalog.get_product!(id)` on line 16 and press **⇧⌘↩**: the card shows a
   error (`id` is not defined here) and the expression is underlined in red.
5. Right-click inside `index` (line 6) and choose *Trace Calls*. The Calls tab opens and a
   pulse icon appears on line 6. Open http://localhost:4000/products in Safari and
   reload it (⌘R) a few times: each load adds a row with `conn` and the return.
   Click a row and then *Called from*.
6. Click the pulse icon on line 6: the popover shows the last calls. Click **Stop**. The
   icon greys out and the Calls tab says why the trace stopped.
7. Start the trace again and do not reload for 30 seconds: it stops by itself
   (*reached its time limit*).
8. Stop the app. On a new line, select `Enum.map(1..5, &(&1 * 2))` and press
   **⇧⌘↩**: it runs in the scratch VM (the chip says *Scratch VM*) and shows
   `[2, 4, 6, 8, 10]`. Undo the line.
9. Open a copy of the fixture that you do not trust and press **⇧⌘↩**: the card says
   the folder is not trusted, and nothing runs (no new `beam.smp` process).
10. Tell us how this compares with evaluating in the Xcode debugger console or a playground.

## Interactive supervision graph (E-06)

The runtime view's Supervision tab has a **Tree | Graph** switch. The graph shows the
same supervision tree as the list, laid out as a tidy tree you can pan, zoom, search,
filter, colour and rearrange. Switching between them keeps the selection.

- **Moving around:** drag the background, or scroll on a trackpad, to pan. The mouse
  wheel, a pinch, ⌘scroll or `=` / `-` zoom, and `0` fits the tree. The minimap
  (bottom right) shows where you are: click or drag in it. The arrow keys move along the
  tree (to the parent, the first child, the siblings). Space opens or closes a
  supervisor, Enter opens the state inspector, `F` focuses the selected subtree, and
  Escape steps back (search, then focus, then selection).
- **Big supervisors:** a supervisor with 32 or more children (WorkerSup when the lab runs
  with `OTP_LAB_WORKERS=10000`) shows them as one stacked card with the count and an
  activity strip. Double-click it (or press Space) to open the first 50; **More…** opens
  the next 50.
- **Search and filter:** press `/` and type a name, registered name, module, PID or
  application. Matches are highlighted, everything else is dimmed, and Enter jumps to the
  first match. **Filter** hides nodes by application, kind (supervisor / worker), mailbox
  over 10, 100 or 1,000, or "restarted in the last 5 minutes".
- **Colour:** colours the cards by memory, reductions per second or mailbox length,
  with a legend. It reads the process table (one PROCESSES request).
- **Rearrange:** drag a card (and its subtree) where you want it. Positions are saved
  for the project, by application and child ID, so they survive a restart of the app and
  of Iridis. **Reset Layout** (toolbar) puts everything back; right-click → *Unpin* does
  it for one card. The orientation button switches top-down / left-to-right.
- **Links:** the Links button draws the selected node's links (blue) and monitors
  (amber), with processes outside the tree placed around it.
- **Live:** when a child restarts, its card flashes amber with "restarted · was
  <previous PID>" (and the count from the second restart on). A crashed child is red,
  and holding the mouse over it shows the exit reason from the console. **Auto-refresh** (toolbar, off by default) refreshes every 1,
  2 or 5 seconds while the graph is on screen.
- **Actions:** click selects (the details pane follows), Enter or a double-click on a
  worker opens the state inspector, a double-click on a supervisor opens or closes it.
  Right-click for *Copy PID*, *Go to Source*, *Focus This Subtree* and *Kill
  Process…*. Kill asks first, and only works for an app started with **Run** in `dev`
  in a trusted folder.
- Screenshots from Linux, in both themes: `img/e06-overview-*.png`,
  `img/e06-search-*.png`, `img/e06-metric-*.png` and `img/e06-flash-*.png`.

Please check on your Mac:
1. Open `fixtures/otp` (trusted) and press **Run**. Open **Show Runtime**, then
   Supervision, select `OtpLab.Config` in the list and click **Graph**. `otp_lab` is
   open, the system applications are folded ("+1"), and `OtpLab.Config` is still
   selected.
2. Pinch, and scroll with two fingers: the graph zooms and pans smoothly; labels appear
   when you zoom in. Press `0` to fit. Click in the minimap to jump.
3. Press `/` and type `vault`: `OtpLab.Vault` is highlighted and the rest is dimmed.
   Press Enter, then Escape: the search is cleared and `OtpLab.Vault` stays selected.
4. **Colour → Memory**: the cards are tinted, `OtpLab.Big` is the hottest, and the
   legend shows the range.
5. Right-click `OtpLab.Config` → *Kill Process…* → **Kill**. The card flashes once with
   "restarted · was <0.…>" (its old PID), and the badge shows `↻ 1`.
6. Drag `OtpLab.Machine` to the side. Stop the app, press **Run** again and open the
   graph: the card is where you left it. Click **Reset Layout**: it goes back.
7. Select `OtpLab.Mailbox` and click **Links**: its links and monitors are drawn.
8. With VoiceOver on (⌘F5), move with the arrow keys: VoiceOver reads each node's name,
   kind and position.
9. Tell us how it compares with Observer's Applications tab.

## Learn while you work (N-01)

For people new to Elixir: a practice project, plain-language explanations of common
errors, and a sheet of the keys that work where you are. If you come from Neovim, start
with `docs/alpha/neovim.md`.

- **Learn Elixir project:** *File → New Project* has a **Learn Elixir** card below the
  generators. It writes a small project with nine exercises: pattern matching, guards,
  pipes, maps, structs, `with`, a GenServer, a supervisor (done in the supervision graph)
  and, with **Phoenix route exercise** checked, a Phoenix route. Each exercise is a
  failing test. The project needs no network; the
  Phoenix exercise uses the packages already in your Hex cache.
- **Progress:** TESTS shows **Learn Elixir · N of 9 solved** with a bar. Click it for
  the list: each exercise with its state, and links to its guide and API pages. Click
  an exercise to open the file to edit.
- **In plain words:** hold the mouse over an error's squiggle. Below the compiler's
  message, the popover explains it in a short paragraph, with links. When the compiler
  suggested the fix (a misspelled function, a missing alias, an unused variable), it
  shows the line before and after: press **⌥↩** (*Apply Suggested Fix*)
  to apply it. A failed test with one of these errors gets the same note in TEST
  RESULTS. The assertion's values are now labelled **left** and **right**, as ExUnit
  labels them.
- **Keys for This View:** press **?** in a list or panel, or **⌘K ⌘S**
  anywhere (in the editor `?` types a `?`). The sheet lists the keys for where the focus
  is, then those that work everywhere, from your keymap as it is now.
- **First-run sheet:** a **New to Elixir?** section points at the Learn Elixir project,
  the macro viewer, Evaluate Selection and the runtime view.

Please check on your Mac:
1. *File → New Project*, click **Learn Elixir**. The name becomes `learn_elixir`.
   Leave **Phoenix route exercise** checked if it is enabled. Click **Create**. The
   project opens with `README.md` and `lib/learn_elixir/patterns.ex` in tabs. With
   Phoenix, dependencies are fetched first.
2. Open TESTS. It shows **Learn Elixir · 0 of 9 solved** (8 without Phoenix). Click
   **Run All**. Every exercise fails. Click a failed test: TEST RESULTS says
   "exercise 1 (Pattern matching) is not solved yet", the file to edit and the guide.
3. In `patterns.ex`, replace the body of `greet/1` with
   `def greet(%{name: name}), do: "Hello, #{name}!"`. Write `swap/1` and `first/1` the
   same way, using the hints in the file. Save, then run the file's tests again
   (the ▷ in the gutter). The strip says **1 of 9 solved**, and exercise 1 has a green
   check.
4. In any function, type `String.upcse("a")` and save. Hold the mouse over the
   squiggle: the popover says **In plain words: `String.upcse/1` doesn't exist**, and
   shows the line before and after. Put the cursor on that line and press
   **⌥↩**: it becomes `String.upcase("a")`, and
   **⌘Z** undoes it in one step.
5. Type `x = 1` in a function and save: the unused-variable warning explains itself and
   offers `_x`. Delete an `end` and save: the explanation says a `do` lost its `end` and where to look.
6. In a test, write `expected = 1` and then `assert ^expected = 2`. Run it: TEST
   RESULTS shows an **In plain words** note about the pinned variable under the
   assertion.
7. Click in the Files tree and press **?**: the sheet is titled **Keys for Files** and
   lists F2, Delete and the workspace keys. Press **⌘K ⌘S** in the
   editor: **Keys for Editor**.
8. Read `docs/alpha/neovim.md` and tell us what is wrong or missing.

## Readable output (O-01)

The runtime console, the job output of generators and New Project, and the test logs
show **entries, not lines**: one row per log entry, crash report, compile error or
Phoenix request, with the noise folded. The raw text is kept as it came: the
**Readable | Raw** switch at the left of the toolbar shows it, and the copy button
copies it.

- **Stack traces:** your project's frames are shown and clickable; frames in deps,
  Elixir and OTP fold to **+9 frames in deps and Elixir**. The first project frame is the
  entry's link.
- **Big terms:** `inspect` output folds to one line; click it to open a tree you can
  search (**Expand All** opens every level). Changeset errors read `field: message`.
  Secrets (passwords, tokens, `api_key` and the like) are masked everywhere but Raw.
- **Crash cards:** a GenServer crash shows the process and its name, the reason, the
  last message, the state (folded) and the stack, with **Show Process** while the app
  runs. Supervisor restart reports are attached (**restarted 3 times**).
- **Less repetition:** identical entries collapse into one with a count and first and
  last time; a compile warning repeated on each recompile shows once. In a compile
  cascade the first error is marked **likely cause** and the rest are grouped under it.
- **Phoenix and Ecto:** one row per request: verb, path, status, time, and the queries
  and DB time. A request that raised is red and opens its error. Click a row to see its
  params, logs and queries; the same query run many times in one request gets **N+1**.
- **Filters:** **Filter** (level, errors only, show only new, application) and the
  search field. After each save a **Saved** marker splits the output, and **Show Only
  New** hides what came before. **Pause** holds the view (a badge counts new entries);
  **Follow** jumps to the end.
- **Explanations:** an error N-01 knows gets an explanation card, as in the problem
  popover.
- **Terminal and pasted text:** the terminal keeps `file:line` links; **Open Last Error
  in Readable View** (⇧⌘P) opens its last error as entries. **Paste as Readable
  Output** opens copied text the same way.
- The palette has every control: **Output: Readable or Raw**, **Output: Errors Only**,
  **Output: Show Only New**, **Output: Filter by Level**, **Output: Pause or Resume**,
  **Output: Follow** and **Output: Search**.

Please check on your Mac:
1. Open `fixtures/phoenix` (trust it) and **Run** `mix phx.server`. The console shows
   one row per startup entry. Open `http://localhost:4000/` and reload a few times:
   each request is one row, **GET /** with status and time. Click one: params and the
   log lines under it.
2. Add `raise "boom"` to a controller action, save, and reload the page. The request
   row is red; click it to open the error. Its trace shows the controller frame as a
   link, and **+N frames in deps and Elixir** below it. Click the link: the editor opens
   at the line.
3. Click **Raw**: the original text, line for line. Click **Readable** to go back.
4. In a GenServer started with a `name:`, add
   `def handle_cast(:crash, s), do: raise "crash"` and give it a big state. Cast `:crash` from the runtime REPL. A crash card shows the name, reason,
   last message and **state** folded. Click the state: a tree; type in its search.
   Click **Show Process**.
5. Delete an `end` in a module and save. The first error is marked **likely cause**
   and the others are grouped under it. Put the `end` back and save: a **Saved**
   marker appears; **Filter → Show Only New** hides everything before it.
6. Click **Pause** while the server logs, reload the page twice, and see the badge
   count; click **Pause** again to resume.
7. Copy a stack trace from anywhere, run **Paste as Readable Output** (⇧⌘P): it opens
   as entries in a tab.
8. In the terminal, run `mix test` with a failing test, then **Open Last Error in
   Readable View**.
9. Note how it feels when the server logs fast (no stutter, new lines within a blink).

## Help, Export Diagnostics and the first-run sheet (F-05a)

- **First launch:** once the project (or the welcome page) is on screen, a sheet titled
  *Welcome to the Iridis alpha* lists the headline features and the keys worth knowing.
  Keys come from the live keymap in macOS notation (⌘, ⇧, ⌥, ⌃); a line in `keymap.txt`
  changes what the sheet shows. **Get Started** or Escape closes it, and it doesn't come
  back on the next launch. Help → **What's New and Shortcuts** opens it again.
- **Help menu:** after Edit. *What's New and Shortcuts*, *Export Diagnostics…*, *Open Log
  Folder*, *Elixir Toolchain…*, *About / Performance*. Typing in the Help menu's search
  field finds the other menus' items too (AppKit's own).
- **Export Diagnostics…** opens a page in the editor area. It lists every file the archive
  will hold, with its size and what was redacted, and shows the exact text of the
  selected file. **Save Archive…** asks where to save
  `iridis-diagnostics-YYYYMMDD-HHMM.zip` (Downloads by default), then offers **Show in
  Finder**. Nothing is uploaded.

Please check on your Mac:
1. Start with a fresh data folder: quit Iridis, move
   `~/Library/Application Support/Iridis/settings.txt` aside (or remove its
   `ui.whats_new_seen` line), and open a project. The sheet appears after the project
   and your last file are shown, never before. The shortcuts read ⇧⌘P, ⌘P, ⌘T, F12, ⌘.
   and so on, with no "Ctrl".
2. Close it, quit and relaunch: no sheet. Help → What's New and Shortcuts: it opens.
3. Help → Export Diagnostics…. The list shows README.txt, about.txt, system.txt,
   toolchain.txt, trace.json, logs/iridis.log (and iridis.previous.log after a second
   launch), settings.txt. In about.txt, *Commit* is the build's short hash and *GPU* names
   your Mac's GPU (Apple M-series). In system.txt, *OS* reads like "macOS 15.2 (24C101)".
4. Look through toolchain.txt and the logs: your user name, your Mac's name and your
   project's path must not appear. You should see `~`, `<project>`, `<host>` instead.
   Tell us about anything personal that remains.
5. **Save Archive…** to the Desktop, then **Show in Finder**. Open the zip: it holds the
   same files with the same text as the preview.
6. Escape closes the page. ↑ and ↓ move through the files.

## Keyboard shortcuts on macOS

| Action | Shortcut |
|---|---|
| Go to file | ⌘P |
| Command palette | ⇧⌘P, F1 |
| Go to symbol | ⇧⌘O, ⌘T |
| Go to definition / back | F12 (or ⌘-click) / ⌃- |
| Find references | ⇧F12 |
| Completion / hover | ⌃Space / ⌘K ⌘I |
| Problems panel | ⇧⌘M |
| Open folder | ⌘O |
| Save | ⌘S |
| Close tab | ⌘W |
| Next / previous tab | ⌃Tab / ⌃⇧Tab |
| Toggle line comment | ⌘/ |
| Toggle navigator | ⌘B |
| Show files / Application view | ⇧⌘E / ⇧⌘A |
| Show changes (git) | ⇧⌘G |
| Next / previous change | ⌥F5 / ⌥⇧F5 |
| Find in project / in file | ⇧⌘F / ⌘F |
| Undo / redo | ⌘Z / ⇧⌘Z |
| Rename / delete in Files | F2 / ⌘⌫ |
| Show / hide terminal, new terminal | ⌃` / ⌃⇧` |
| Macro viewer | ⇧⌘X |
| Evaluate Selection | ⇧⌘↩ |
| Rename symbol / Refactor This (in the editor) | ⇧F6 or F2 / ⌘. |
| Debug: continue (or start) / stop | ⌃⌘Y / ⇧⌘. |
| Debug: step over / into / out, run to cursor | F6 / F7 / F8, ⌃⌘C |
| Toggle breakpoint / Debug view | ⌘\ / ⇧⌘Y |
| Terminal copy / paste / select all | ⌘C / ⌘V / ⌘A |
| Zoom in / out / reset | ⌘= / ⌘- / ⌘0 |
| Settings file | ⌘, |
| Hide / quit | ⌘H / ⌘Q |

The command palette, the toolbar and the navigator tooltips show these Mac shortcuts
(and your own, once you rebind them; see below). F-keys on a laptop need **fn** unless you have set them as
standard function keys. ⌃Space is also macOS's default "previous input source" shortcut:
if completion doesn't open, turn that off in System Settings → Keyboard → Keyboard
Shortcuts → Input Sources. In the terminals (TERMINAL tab, Run in IEx), ⌘C copies and ⌘V pastes.

## Appearance, fonts and your own shortcuts

Iridis follows macOS's light or dark appearance and uses the system fonts (San Francisco
for the interface, SF Mono for code; nothing is bundled). The title bar is the toolbar:
project and branch on the left, **Search files and commands** (⌘P) in the middle, Run,
Run All Tests and the panel toggles on the right.

- **Theme:** command palette → *Theme: Light*, *Theme: Dark* or *Theme: Follow System*.
- **Size:** ⌘= / ⌘- / ⌘0 zoom the interface and the editor together.
- **Settings file** (⌘, or *Open Settings File*): `~/Library/Application Support/Iridis/settings.txt`.
  Saving it applies these at once:

  | Line | Meaning |
  |---|---|
  | `ui.theme system` | `system`, `light` or `dark` |
  | `ui.font_family Helvetica Neue` | interface font (default: the system font) |
  | `ui.font_size 13` | interface text size in px, 10–22 |
  | `editor.font_family Menlo` | code font (default: SF Mono) |
  | `editor.font_size 13` | code size in px, 8–32 |

  The file ends with a commented list of every other setting, its default first and the
  palette command that changes it, for example
  `debug.enable_on_launch on|off [Toggle Debugger on Launch]`. Those apply when Iridis
  next starts.

- **Shortcuts** (*Open Keymap File*): `keymap.txt` next to it, one binding per line,
  `<keys> <action> [context]`, for example `cmd-e QuickOpen`, or `cmd-p none` to free a key.
  The file lists every action. It applies when Iridis next starts.

## Performance numbers to look at

Open **About / Performance** from the palette (⇧⌘P, type "perf"). It shows the time from
process start to the first frame, the project tree, the outline and the first visible file,
plus resident memory. Resident memory is not the "Memory" column of Activity Monitor (that
column is the physical footprint). The targets are ≤ 500 ms to an interactive window and
≤ 150 MiB idle (tickets.md §3.2).

To send us a startup trace, run this in Terminal from the repository folder. The app starts,
writes the trace when the file is visible, and quits:

```sh
P=target/demo/Iridis-demo-macos-arm64
IRIDIS_TRACE=$HOME/Desktop/iridis-trace.json IRIDIS_TRACE_EXIT_AFTER=editor.file_visible \
  "$P/Iridis.app/Contents/MacOS/iridis" "$P/sample_project" "$P/sample_project/lib/sample_bank.ex"
```

Send `~/Desktop/iridis-trace.json` (it opens in `chrome://tracing` or ui.perfetto.dev). Run
it two or three times: the first run after a build is a cold start. Started this way, the app
inherits Terminal's environment. Started from Finder, it gets the PATH and locale fixes of
ADR 0370 instead, and the log says so ("launch environment: appended to PATH …").

## Completions: Tab or Enter (C-21)

1. In an Elixir file, start typing `def` inside a module and wait for the completion menu.
2. Press **Tab**. The completion goes in. `end` lines up under the `def` line, and the
   function name is selected.
3. Press Tab where no menu is open. It indents, as before.
4. To choose the keys, open the Command Palette and run "Completion: Accept with Tab
   Only", "… Enter Only" or "… Tab or Enter" (the default). With Tab only, Enter closes the
   menu and starts a new line. The choice is kept after a restart.

## Vim mode (V-01)

1. Open the Command Palette (⇧⌘P) and run **Toggle Vim Mode**, or switch on "Use
   Vim keys?" on the first-run sheet. The status bar's left end now says **NORMAL**, and
   the cursor is a block.
2. In a Phoenix controller, try `dae` on a `def` line: the whole function goes. `u` brings
   it back in one step, and Edit → Undo agrees.
3. `ciw`, type a word, `Esc`, then `w.`: the change repeats on the next word.
4. `/render` Enter, `n`, `N`; `:noh` Enter clears the highlight. `:%s/conn/c/g` shows the
   match count as you type it.
5. `gd` goes to the definition, `K` shows the hover, `]d` the next problem. `Space f f`
   opens the file picker.
6. ⌘S, ⌘P and ⇧⌘P still do what they did; Ctrl-d, Ctrl-u, Ctrl-v and Ctrl-r are Vim's. `:w` saves and `:q` closes the
   tab.
7. Your own mappings go in keymap.txt in Vim notation (`imap jk <Esc>`). See
   docs/alpha/vim-mode.md for the list, and for what is not there yet.

## Neovim import (V-02)

You need Neovim (0.9 or later) with a config in `~/.config/nvim`. LazyVim or kickstart.nvim
make a good test. Without Neovim, use step 6.

1. Open the Command Palette (⇧⌘P) and run **Import from Neovim…**. On a first run, the
   first-run sheet also has an "Import from Neovim…" link under "Use Vim keys?" when Iridis
   finds Neovim or a config.
2. The dialog shows the exact command it will run and your config folder, and says that
   downloads are blocked, the folder is put back, and it stops after 10 seconds. Click
   **Run Neovim**. Within a few seconds a report appears, listing:
   - your leader;
   - your options;
   - mappings on an Iridis action (≈ marks the nearest action);
   - mappings imported as keys;
   - "Show the N skipped, and why".
   Check that blocked downloads are listed under Notes for a LazyVim config.
3. Untick a row or two, then click **Save N to keymap.txt**, with "Turn on Vim mode" ticked.
   The status bar says how many mappings were imported, and Vim mode is on. With LazyVim,
   `Space f f`, `Space s g` and `Space g g` work at once, with no restart.
4. Run **Open Keymap File**. There is one block between `# >>> Imported from Neovim` and
   `# <<< End of the Neovim import`. The rows you unticked are inside it as comments, and
   your own lines are below it.
5. Run the import again and save. The block is replaced and nothing else in the file
   changes.
6. Without Neovim: in the dialog, choose **Read init.lua**, **Paste Config…** or **Open
   File…**. The report says it was read without Neovim.
7. Optional, to see the time limit: copy your config to `~/.config/nvim-hang`, add
   `while true do end` as the first line of its init.lua, start Iridis from a terminal with
   `NVIM_APPNAME=nvim-hang`, and import. After 10 seconds the report says Neovim did not
   finish, and Iridis reads init.lua instead.

## Editor groups (B-08)

1. Open a Phoenix controller and press ⌃⌘\ (or run **Split Editor Right**). A second
   group opens on the right with the same file. Only the focused group's active tab has the
   accent underline. Click into each group: each has its own cursor and scroll position.
2. Type in one group. The other shows each keystroke. ⌘Z undoes in either group, one
   step per change, as with one view.
3. Run **Split Editor Down** (⌘K ⌘\) for a third group. Press ⌘K and an arrow key
   to move focus, and ⌘1, ⌘2 and ⌘3 to jump to a group.
4. Drag a divider. It highlights under the pointer. Double-click it to make the groups equal
   again, or run **Reset Group Sizes**.
5. Drag a tab onto another group. Over an edge, the half that will become a new group lights
   up; over the middle, the whole group does. Drop it. ⌃⌘← and ⌃⌘→ move the tab to the group
   on that side.
6. Right-click a tab. Check Close Other Tabs, Close Tabs to the Left and to the Right, Pin
   Tab, Split Right and Split Down. A pinned tab moves to the front, shows a pin, and the
   close commands keep it.
7. Close a group's last tab. The group closes and its neighbour takes the space.
8. With three groups open, quit (⌘Q) and reopen the project. The groups, their tabs and
   their sizes come back.
9. In a group, go to the definition (F12) of a call into another file. It opens in that
   group, unless another group already shows the file; then that group is focused.
10. In Vim mode, `:vsp` and `:sp` split, `Ctrl-w h/j/k/l` move between groups, `Ctrl-w w`
    cycles, `Ctrl-w q` closes the view, `Ctrl-w o` closes the other groups and `Ctrl-w =`
    makes them equal.
11. Run **Toggle Line Numbers**, **Toggle Whitespace**, **Toggle Indent Guides**, **Toggle
    Inline Diagnostics** and **Toggle Soft Wrap**. Each applies to every group at once, and
    is kept after a restart.

- Screenshots from Linux: `img/b08-two-groups-*.png` and `img/b08-three-groups-*.png` (both
  themes), `img/b08-tab-drag-dark.png` (the drop preview) and `img/b08-after-drop-dark.png`.

## Git: stage, commit, blame, branches (C-09b)

You need git 2.26 or later (the Xcode Command Line Tools or Homebrew have it). Use a throwaway clone with a remote you
can push to (a local bare repository works: `git init --bare ~/c09b-origin.git`, then
`git remote add origin ~/c09b-origin.git` and `git push -u origin main`).

1. Open the clone, trust it (**Trust This Folder** in the palette), and change two places
   in one file and one line in another. Open CHANGES from the navigator rail. The files are
   under **Changes**.
2. Click a file: the diff opens. Click the **+** at the first hunk's gutter: that hunk moves
   to **Staged Changes** and the diff refreshes; the second hunk stays unstaged. Select one
   added line of the second hunk and click **Stage Selected Lines**.
3. Type a message in the box above the lists and press ⌘↩. The outcome under the box
   says "Committed <id>: <message>". **Staged Changes** is empty; the file's unstaged lines
   and the other file stay under **Changes** (`git status` in the TERMINAL agrees). Run `git log -1 --stat` in the TERMINAL: only the staged lines are in it.
4. Tick **Amend**: the box fills with the last message. Change it and click **Amend**.
   `git log -1` shows the new message; `git log --oneline | wc -l` is unchanged.
5. Hover a file in **Changes**: Open File, Discard Changes… and Stage buttons appear. Discard
   asks first; with unsaved edits in that file's tab it refuses and says why.
6. Open a file and run **Git: Toggle Blame** (⇧⌘P). A column left of the line numbers
   shows date and author per run of lines, with a coloured bar (recent warm, old cool).
   Hover it for the commit's summary; click it: the commit opens in the diff view at that
   file. Type a line: it shows "Not Committed Yet"; save: the blame is read again.
7. Click the branch name at the top of CHANGES: the branch picker lists branches with
   ↑ahead ↓behind and their upstream. **Create Branch…**, type `c09b-test`, Enter: the title
   bar shows the new branch. Switch back to `main` from the picker.
8. From the **…** menu in CHANGES: **Push**. A TERMINAL tab named "git push" shows git's own
   output; a push of a new branch sets its upstream. If your remote needs a password, git's
   own credential helper (osxkeychain) answers or git asks in that tab; Iridis never sees it.
   **Fetch** and **Pull** work the same way.
9. **Git Log** and **Git: File History** in the palette list commits; picking one opens it.
10. Untrusted folder: clone again into a new folder, add a `.git/hooks/pre-commit` that
    writes a file (`touch /tmp/c09b-hook-ran`, made executable), and open it without trusting. The commit box says "Untrusted folder: git hooks
    will not run." Commit: the hook does not run, and the outcome names it as skipped.
    Trust the folder and commit again: the hook runs.
11. Signing: with `commit.gpgsign true` and a GPG key and pinentry-mac (or `gpg.format ssh` with your key in the agent), commit. Iridis either commits signed
    (`git log --show-signature -1`) or shows "Signing the commit failed" with git's words. It
    never waits for ever: Cancel under the box stops it.
12. External commands still refresh the view: `git add -A` in the TERMINAL moves the files to
    **Staged Changes** within a moment.

Screenshots (Linux): `docs/demo/img/c09b-changes-*.png`, `c09b-blame-*.png`,
`c09b-branches-*.png`, `c09b-commit-*.png`. Decisions: ADRs 0810–0827.

## Credo and Dialyzer (C-22)

Use a project that depends on `credo` and `dialyxir` (the fixture
`crates/ide-mix/tests/data/lint_demo` has one Credo issue and one Dialyzer warning; run
`mix deps.get` in it first), and trust the folder.

1. Open `lib/lint_demo.ex` and save it (⌘S). Within about a second, Problems (open it
   with ⇧⌘M) lists **Credo 1**: `IoInspect` at line 14, a warning, with the status
   "Credo: 1 issue in the saved file · …". The `|> IO.inspect()` is underlined in the editor.
2. Hover the underline. The popover names the check (IoInspect · Credo · Warning · high
   priority), shows Credo's own explanation, the fix "Disable IoInspect for This Line" with
   its key, and a HexDocs link.
3. Click the Problems row. The details pane on the right shows the same, with a fix button.
   Press ⌥↩ on the line (or the button): `# credo:disable-for-next-line …` is inserted
   above it at the same indent. Undo it.
4. Delete the `|> IO.inspect()` line and save. Credo's entry disappears.
5. Run **Run Credo** from the command palette or the Problems toolbar: the whole project is
   checked, and the run appears in the RUN dock with its output.
6. Open **Credo Filter** in the Problems toolbar. Tick a category or a priority: only those
   Credo entries stay (the counts are in the menu). "Show Every Category and Priority" resets
   it. Click the **Expert**, **Credo** and **Dialyzer** chips to hide and show each source.
7. Run **Run Dialyzer**. The first run builds the PLT: the toolbar and the status bar say
   "Building PLT 1 of 3 · Erlang", then Elixir, then deps, with module counts (one to four
   minutes). When it is done, Problems lists **Dialyzer 1**: `invalid_contract` at
   `lib/lint_demo/prices.ex:11`. The info row above the list says success typings are not
   proofs. Run it again: "PLT cached", a few seconds.
8. Start Dialyzer again and press **Cancel** in the toolbar: it stops within a second.
9. Run the tests (the TESTS view) and save a file at the same time: Credo waits for the test
   run and checks the file afterwards.
10. Run **Toggle Credo on Save**: saves no longer run Credo (Run Credo still does). Toggle it
    back on.
11. Open a folder you have not trusted that depends on Credo. Saving runs nothing, and the
    Run buttons are disabled with "Trust this folder to run project code".
12. **A first run cut short.** In a fresh copy of `lint_demo` with `mix deps.get` done but
    nothing compiled, run **Run Credo** and force-quit Iridis (Activity Monitor → Force Quit) while the RUN
    dock says it compiles the dependencies. Reopen the folder and run **Run Credo** again.
    Either Credo finishes as usual, or the Credo row in Problems says "failed: the dependency
    erlex did not compile" and has a **Rebuild erlex** button, whose tooltip says what was
    left half written. Click it: the rebuild runs in the RUN dock, and Credo runs again
    and lists `IoInspect`.

- Screenshots from Linux, both themes: `img/c22-problems-*.png` (Credo and Dialyzer entries
  and the details pane), `img/c22-filter-*.png` (the Credo Filter menu),
  `img/c22-dialyzer-*.png` (a Dialyzer entry's details), `img/c22-squiggle-*.png` (the
  popover) and `img/c22-plt-progress-*.png`.

## Phoenix routes, HEEx and Ecto (C-23)

Routes, HEEx navigation and the schema browser are read from the source, so steps 1–6 also
work in a folder you have not trusted. Steps 7–10 run Mix and need a trusted Phoenix
project with `ecto_sql` and a running dev database (a project from New Project → Phoenix
with Postgres, after `mix ecto.create`).

1. Open `fixtures/phoenix` **without trusting it** and run **Phoenix: Show Routes** from the
   palette (⇧⌘P). The Phoenix view opens in the editor area on **Routes**: one row per
   route with verb, path, handler (controller and action, or LiveView), pipelines and the
   count of `~p` uses. The `resources "/products", … only: [...]` line gives four rows in
   Phoenix's order. A banner says "Restricted Mode: read from the source only."
2. Type `live` in the filter (⌘F): the LiveView row and the endpoint's socket rows
   stay. Clear it, click a row and press Enter: the controller action (or the LiveView's `mount`)
   opens. The detail strip under the table has **Defined in**, **Route at** (the router
   line) and **Find Uses**. Find Uses lists the `~p` uses of that path in REFERENCES.
3. In a template or `~H` with `~p"/products/#{p}"`, press F12 (or ⌘-click) on the path: the
   router opens at `resources "/products"`.
4. In `lib/shop_web/controllers/product_html/index.html.heex` (or any template), F12 on
   `<.header>` opens `def header` in `core_components.ex`. F12 on an attribute name opens
   its `attr` line, and on `<:actions>` its `slot` line. `<.link>` opens `Phoenix.Component`
   in `deps/` when the deps are fetched.
5. Inside `<.input ` type a space: completion lists the component's attributes, required
   ones first, with type and default (`field`, `label`, `type` …). After `<.` it lists
   components, after `<:` the slots.
6. Write `<.input fild={@f} />` and pause: within a moment a warning underlines it,
   `undefined attribute "fild" for component ShopWeb.CoreComponents.input/1`, and Problems
   (⇧⌘M) lists it under **Phoenix**. Remove a required attribute from a call: "missing
   required attribute …". Fix it: the entry goes.
7. Trust the folder and press **Check with mix phx.routes**. The line above the table
   reads "Running mix phx.routes…", then "Matches mix phx.routes (N routes)". Rows Mix
   confirmed are marked. In a generated app, the `live_dashboard` row (a library macro) and the
   rows under `if Application.compile_env(:app, :dev_routes)` say so, with Mix's
   expansion listed under the macro row.
8. In the trusted Phoenix project with Ecto, run **Ecto: Show Schemas**: each schema with its
   table, fields (foreign keys and timestamps marked as implied), associations, embeds,
   changesets and the migrations that touch its table. Each is a link.
9. Open the **Migrations** tab. The status is read once ("Shop.Repo · N migrations, all up
   (mix ecto.migrations)"); each row has an up or down badge. Click **Roll Back One…**: a
   dialog shows "Iridis runs this command in the project folder:", the command
   `MIX_ENV=dev mix ecto.rollback --step 1`, which migration it reverts, and a warning.
   Press **Roll Back**: the run appears in the RUN dock, and the status is read again with
   that migration down. Press **Migrate (1)…** and confirm: all up again.
10. **New Migration…** opens the generator dialog for `mix ecto.gen.migration`. In an untrusted
    folder the Check, Refresh, Roll Back and Migrate buttons are disabled with the reason,
    and nothing runs.

- Screenshots from Linux, both themes: `img/c23-routes-*.png` (routes confirmed by Mix),
  `img/c23-schemas-*.png` (a schema's detail), `img/c23-migrations-*.png` (status),
  `img/c23-migrations-confirm-*.png` (the rollback confirmation),
  `img/c23-heex-completion-*.png` (attribute completion) and `img/c23-heex-problems-dark.png`
  (component-call warnings in Problems).

## Actionable errors: Go to Suspect and quick fixes (O-02)

Make a scratch copy of the learning fixture (`cp -R fixtures/library ~/o02-demo`), then add each case's files to it as
the steps say (for example `cp -R crates/ide-suspect/tests/corpus/cases/unused_variable/files/. ~/o02-demo/`). Open the copy and trust it. Wait for
"Expert: ready" in the status bar.

1. **Quick fixes first.** Add `unused_variable` and open `lib/sample_bank/o02/totals.ex`.
   Put the cursor on line 4 (`discount` is underlined) and press ⌘.. The list
   is titled "Quick fixes and refactorings…". It shows **Rename to `_discount`** first,
   with a ✓ and "certain · compiler", then Expert's quick fixes, then the refactorings
   (Rename…, Inline Variable, and so on). Press Enter: a preview opens with the diff and
   nothing is changed yet. Press **Apply**: the line changes and the status bar says
   "⌘Z undoes it". One ⌘Z restores the line.
2. **A FunctionClauseError.** Add `function_clause_test`, open `test/o02/clause_test.exs`
   and run **Run Tests in Current File**. In TEST RESULTS, click **Go to Suspect**. The test's
   line 5 opens, with a card at the top right:
   - "certain";
   - the two arguments;
   - both clauses of `SampleBank.Money.subtract/2`, each with a red cross and "the guard
     is false", the failing guard highlighted (the first clause's guard is on its second
     line);
   - the fixes "Add a clause of `subtract/2` for these arguments" (likely) and "Go to the
     clauses of `subtract/2`";
   - "In plain words".

   Use Up and Down to choose a fix, and Enter to preview it. Escape closes the card.
3. **A missing `end`.** Add `missing_end_def`. In a TERMINAL tab, run `mix compile`, wait for
   the error, then press F4 (fn F4 on a laptop keyboard). `lib/sample_bank/o02/greeter.ex` opens at line 6 with the
   card: "likely", and "Why likely: the `end` on line 9 is left of line 4's `do`…". The fix
   is **Insert `end` after line 6**. Press Enter to preview, then Enter to apply.
   `mix compile` now succeeds.
4. **The failed-recompile banner.** Run **Run in IEx** (the copy from step 3, which now
   compiles). Delete the `end` you inserted, then save. Live reload recompiles; if it
   doesn't, press ⌃⌥R. The console shows a red banner:
   - "Recompile failed: lib/sample_bank/o02/greeter.ex:9, missing `end` (likely after line
     6)";
   - "The app keeps running its old code until a compile succeeds.";
   - **Go to Suspect** and **Fix…** buttons.

   Fix… opens the preview. After Apply, the next recompile succeeds and the banner goes.
5. **Problems.** Undo step 1's fix, so `totals.ex` has its warning again. Open Problems
   (⇧⌘M) and click the Expert row. The details pane has
   **Go to Suspect** and an "In plain words" note for the warning.
6. **From pasted output.** Copy `crates/ide-suspect/tests/corpus/cases/missing_dependency/elixir-1.20.5.log`
   to the clipboard. Run **Paste as Readable Output**, then click **Go to Suspect** on
   the error row. `export.ex:4` opens, with **Add Dependency `jason`…** and **Mix: Get
   Dependencies**.
7. **Untrusted.** Open another copy without trusting it, and do step 6 there. The card
   and the preview work. Mix: Get Dependencies is disabled, with "Trust this folder to run
   Mix tasks".
8. **Keys.** Up, Down, Enter and Escape work in the card. F4 (fn F4 on a laptop keyboard) with nothing to go to
   says so in the status bar.
9. **Secrets stay masked.** Add `function_clause_secret`, open
   `test/o02/secret_clause_test.exs` and run **Run Tests in Current File**. In TEST
   RESULTS the failure shows `password: **masked**`, and **Go to Suspect** opens line 5
   with a card whose arguments show `password: **masked**`. The fixes do not contain the
   password either.

- Screenshots from Linux, both themes:
  - `img/o02-ctrl-dot-*.png`: the list with quick fixes first;
  - `img/o02-function-clause-*.png`: the clauses, with the failing guard highlighted;
  - `img/o02-function-clause-secret-*.png`: a `password:` argument masked on the card (ADR 1000);
  - `img/o02-recompile-failed-*.png` and `img/o02-recompile-suspect-*.png`: the banner, and
    its Go to Suspect;
  - `img/o02-missing-end-card-*.png`, `img/o02-fix-preview-*.png` and
    `img/o02-fix-undone-*.png`: the card, the preview, and the file after one undo.

## Debug the running app (DBG-09)

On OTP 29, **Run** and **Run in IEx** now start the VM with the debugger engine on (`+D`).
Nothing is attached and no breakpoint stops a plain Run. When you want to debug, **Debug**
attaches to the app that is already running: same VM, same state, no restart.

- **Debug** is the toolbar's bug button, ⌃⌘Y when nothing is paused, the **Debug** button in the
  Console header, or **Attach Debugger** in the Debug view. The status bar says
  "Debugger attached to the running app (no restart)".
- If you set a breakpoint while only Run is going, the status bar says once that Debug
  attaches without a restart.
- When the app was code-reloaded (Phoenix's code reloader on a request, or IEx
  `recompile`), the modules with breakpoints are instrumented again before the new code
  runs, and the breakpoints stay at their lines.
- When the VM cannot take the debugger (the setting below is off, Run Plain, OTP 27/28,
  or the helper is not connected), the Debug view says why and offers
  **Restart with Debugging**. It restarts the same kind of run (IEx stays IEx) and keeps
  your breakpoints.
- **Breakpoints follow your edits.** Lines added or removed above a breakpoint move it
  with its code at once. The VM still runs the saved file, so until you save, the
  breakpoint's tooltip says where it moved from, and the engine keeps it at the old line.
  Saving re-arms it at the new line. Reverting the file, or closing it without saving,
  puts it back.
- **Toggle Debugger on Launch** (⇧⌘P) turns `+D` on launches off or on. It is saved,
  and applies from the next launch. Run configurations that start the app
  (`mix phx.server`, `mix run --no-halt`, `iex -S mix`) get the flag too. Your own
  `ERL_AFLAGS` are kept: `+D` goes in front of them.

Please check on your Mac:
1. In `fixtures/phoenix` (trusted, OTP 29), press **Run** (the toolbar's play button). Wait for
   "Running ShopWeb.Endpoint" in the Console. Run `curl http://127.0.0.1:4000/api/products`
   a few times: it answers at once.
2. Open `lib/shop_web/controllers/product_controller.ex` and set a breakpoint on line 7
   (click the line number, or `⌘\`). The status bar says "Breakpoint kept: Debug (⌃⌘Y)
   attaches to the running app, no restart". `curl` still answers at once.
3. Click **Debug** in the Console header. The Debug view says "Attached", and `curl` now
   stops on line 7 with `conn` in Variables. The Console shows the same run as before: the
   app was not restarted. Press ⌃⌘Y to continue; `curl` gets its answer.
4. Change line 10's `%{data:` to `%{reloaded: 1, data:` and save. Run `curl` again: the
   same request stops on line 7 (Phoenix recompiled the controller for it). Continue: the
   answer ends with `"reloaded":1`. Undo the change.
   Then put the cursor at the end of line 6 (`def index(conn, _params) do`) and press
   Enter twice: the breakpoint moves to line 9 with its code, and its tooltip says
   "Moved with your edit from line 7". Save (⌘S) and `curl` again: it stops on line 9.
   Continue, undo the two lines and save: the breakpoint is back on line 7.
5. **Stop** (⇧⌘.), then run **Toggle Debugger on Launch** from the palette (status bar:
   "Debugger on launch: off …"). Press **Run**, then **Debug**. The Debug view says
   "The App Runs Without the Debugger" and why. Click **Restart with Debugging**: the app
   restarts and `curl` stops on line 7. Turn the setting back on.
6. Optional: Run in IEx, then Debug. The breakpoint stops a `curl`; in IEx, `recompile`
   after an edit keeps it armed.
7. Tell us how this compares with attaching a debugger to a running app in Xcode (Debug → Attach to Process).

- Screenshots from Linux, both themes:
  - `img/dbg09-console-debug-*.png`: a Run with the Console's Debug button and the
    breakpoint hint;
  - `img/dbg09-attach-*.png`: the Debug view on a running app, **Attach Debugger**;
  - `img/dbg09-stop-after-reload-*.png`: the request that reloaded the controller, stopped
    at the breakpoint in the new code;
  - `img/dbg09-restart-*.png`: the setting was off, **Restart with Debugging**.

## Delete to the Trash and Undo (hardening J)

Deleting in Iridis now moves things to the Finder Trash, and you can take it back.
Please check:

1. Open a project and a file in it, for example `lib/…/money.ex`. Type a few characters
   but don't save.
2. Click the file in **Files** and press **⌘⌫**. There is no dialog: the file's tab
   closes, the file leaves the tree, and the status bar says "Moved money.ex to the Trash"
   with an **Undo** after it.
3. Open the Trash in the Dock: `money.ex` is there.
4. Back in Iridis, with **Files** still selected, press **⌘Z** (or **Edit → Undo**). The
   file goes back where it was and leaves the Trash. Its tab reopens with your unsaved
   characters (the tab shows the unsaved dot), and there is no "changed on disk" banner.
5. Click into the editor and press **⌘Z**: this undoes your typing, not a delete.
6. Delete a folder with a file of it open: all its tabs close, and one ⌘Z brings the folder
   and the tabs back.
7. Delete a file, create a new file with the same name, then press ⌘Z in Files. Iridis
   asks: **Keep Both** restores it as "name (restored).ex"; **Replace** moves the new one
   to the Trash first.
8. **⌥⌘⌫** (Delete Permanently…) still asks and says it cannot be undone.
9. Optional: a file on a network share or a USB stick without a Trash should ask
   "Delete Permanently" and say why, instead of deleting at once.

Known: Finder's **Put Back** isn't offered for items Iridis trashed (Finder keeps that
record only for its own deletes; VS Code has the same limit). Drag the item out of the
Trash instead, or use Iridis's Undo, which works for the last 20 deletes or 10 minutes.

## File safety: saves never destroy a file (hardening H)

Every save goes through one writer (ADRs 1070–1079). Each check takes a minute; report any
that fails, with the file's path and what Finder or `ls -l@e` shows.

1. **Symlinked file.** In Terminal: `mkdir -p ~/hh-dots && mv <project>/lib/<app>/x.ex
   ~/hh-dots/ && ln -s ~/hh-dots/x.ex <project>/lib/<app>/x.ex`. Open `x.ex` from the tree,
   type a line, ⌘S. `ls -l <project>/lib/<app>/x.ex` still shows `->`, and
   `~/hh-dots/x.ex` has the line.
2. **Finder tag and quarantine.** Give a file a Finder tag (right-click → Tags → Red),
   open it in Iridis, edit, ⌘S. The tag is still there (`xattr -l` lists
   `com.apple.metadata:_kMDItemUserTags`).
3. **Case variant.** APFS is case-insensitive: open `lib/foo.ex` from the tree, then
   ⌘P `lib/Foo.ex` or a stack-trace link with the other case. One tab, not two.
4. **iCloud Drive.** Open a project inside iCloud Drive, edit, ⌘S several times quickly,
   then quit at once. No "unsaved changes" question, and the file has the last text.
5. **Read-only file.** `chmod a-w <file>`, then edit and ⌘S in Iridis. You get "… is
   read-only" with **Make Writable and Save**. It saves, and `ls -l` shows `-rw-`. Then try
   Finder's Get Info → Locked on another file: Make Writable doesn't clear that flag, so
   the save should fail with a message, the tab staying modified and the file unchanged.
   Tell us if it does anything else.
6. **Hard link.** `ln <project>/lib/<app>/x.ex ~/hh-x.ex`. Edit and save in Iridis.
   `cat ~/hh-x.ex` shows the edit, and `ls -li` shows one inode for both names.
7. **Two windows.** Run `iridis <project>` twice. Type unsaved text in the first and wait
   2 s. The second window offers no recovery.

Remove `~/hh-dots`, `~/hh-x.ex` and the tag afterwards.

## Mix, toolchain, processes and git (hardening L)

Batch L checked how Mix, the toolchain, child processes and git behave (ADRs 1120–1129).
Linux runs everything below in tests; these checks need a Mac. Report any that fails,
with what the status bar or CHANGES said.

1. **Dock launch with mise only.** Remove `asdf` and Homebrew's `elixir` from your PATH
   setup, keep mise (`mise use -g elixir erlang`), quit Iridis and start it from the Dock.
   The toolchain is found, with mise named as the source.
2. **asdf's Mix home.** With asdf's Elixir plugin, run `mix local.hex --force` in a
   terminal, then start Iridis from the Dock and run Compile on a project with Hex
   dependencies. No "Shall I install Hex?" appears in the output.
3. **Case-only rename.** In Files, rename `lib/<app>/école.ex` (create it first) to
   `École.ex` with the file open, then rename it back. The tab follows both times, and no
   "already exists" error appears. Then rename a tracked `Foo.ex` to `foo.ex` in Files.
   CHANGES shows nothing, because git (with `core.ignorecase=true`) does not see a
   case-only rename. Run `git mv Foo.ex foo.ex` in the terminal: CHANGES then shows the
   rename, and Git: Commit commits it.
4. **Killed IDE, Phoenix running.** Start the Phoenix server from Run, then
   `kill -9 $(pgrep -x iridis)`. Within 15 s `lsof -i :4000` is empty and
   `pgrep -f 'esbuild|tailwind|beam.smp'` lists nothing of the project's.
5. **Stale lock.** With a project open, `touch .git/index.lock` in the terminal, wait 5 s,
   then stage a file in CHANGES. The message names `index.lock`. Run **Git: Remove Stale
   Index Lock** from the palette, then stage again: it works.

## Line endings, reloads and recovery (hardening K1)

Linux runs these as GUI journeys (`reload-keeps-undo`, `crlf-line-endings`, the crash case
`mid-edit-changed-on-disk`; ADRs 1110–1115). On the Mac, check the keys and the Finder side.
Report any that fails.

1. **Reload keeps your place.** Open a file, put the cursor on line 40, then in Terminal
   add three lines at the top (`printf '# a\n# b\n# c\n' | cat - f.ex > t && mv t f.ex`).
   The cursor stays on the same code (now line 43). Cmd+Z brings the old text back (the
   tab shows unsaved changes); Cmd+Shift+Z puts the reloaded text back and the tab is clean.
2. **CRLF file.** `printf 'defmodule A do\r\n  def a, do: 1\r\nend\r\n' > lib/crlf.ex`, open
   it, press Return after `do` and type, paste two lines from TextEdit, save. `file
   lib/crlf.ex` says "with CRLF line terminators" and `grep -c $'[^\r]$' lib/crlf.ex` is 0.
3. **Restore over a changed file.** Type unsaved text in a file, Force Quit Iridis (⌥⌘⎋),
   add a line to the same file in TextEdit and save, then start Iridis and choose Restore.
   The tab shows "changed on disk" with Compare, Reload and Keep mine; the file keeps
   TextEdit's line until you choose Keep mine and save.

## Vim keys, keyboards and HEEx comments (hardening K2)

Linux tests these on synthetic key events (ADRs 1130–1139). The Mac's keyboard layouts and
input methods can only be checked on the Mac. Add the layouts in System Settings >
Keyboard > Text Input > Input Sources, and switch with the menu bar's input menu. Turn on
Vim mode with **Toggle Vim Mode** in the Command Palette (⇧⌘P). Report any step that fails,
with the layout's name.

1. **German layout, Vim normal mode.** On `%{a: [1, 2]}`, `f{` (Option+8) moves to `{`,
   `ci[` (Option+5) then `x<Esc>` gives `%{a: [x]}`, and `r@` (Option+L) replaces a
   character with `@`. Nothing is inserted, and no `<M-…>` appears in the status bar.
2. **French and ABC Extended.** French: `f|`, `f\` and `f[`, each typed the way the layout
   types the character, move to it. ABC Extended: Option+E then `e` in insert mode types
   `é`; in normal mode the same two keys type nothing into the file.
3. **Dead keys in normal mode.** On the German layout, `^` then Space moves to the first
   non-blank (the `^` motion). Nothing is typed into the file.
4. **Terminal.** In a terminal tab running `iex`, on the German layout, type
   `%{a: [1 | 2]}` and `~r/\d+/`. They arrive as typed; nothing becomes `ESC {`.
5. **Pinyin.** Add Pinyin – Simplified, switch to it, and in normal mode press `j` and
   `k`. The cursor moves and no candidate window opens. In insert mode, `nihao` then
   Space types `你好`. Press Esc: one `u` removes it.
6. **Macros and undo.** In a `.ex` file with five short lines, `qaA;<Esc>jq` then `10@a`:
   the run stops at the last line, and one `u` takes away the four `;` the run added.
   `qbA(foo<Esc>jq@b` puts in `(foo)` on the next line, with the auto-paired `)`.
7. **HEEx comments.** In a `.heex` file, Cmd+/ on `<div>x</div>` gives
   `<%!-- <div>x</div> --%>`, and Cmd+/ again restores it. In a `.ex` file, inside a
   `~H"""` sigil, `gcc` in Vim mode gives the same; on the `def` line it gives `# `.
8. **Block cursor (VIM-10, known limits).** On an empty line in normal mode there is no
   block cursor, only the mode badge. On `|>` with a ligature font, the block covers the
   first character of the ligature. Report anything else, such as a block one cell off
   on a line with emoji or CJK text.

## Debugger, test runner and run output (hardening M)

Batch M checked that test results tell the truth, that run output stays bounded, and what
the debugger instruments (ADRs 1140–1146). Linux runs everything below in tests; these
checks need a Mac. Report any that fails, with what the status bar, TEST RESULTS or the
debugger panel said.

1. **Elixir's own modules.** With Homebrew's Elixir (or asdf or mise), start Debug on a
   project. Open `$(brew --prefix elixir)/lib/elixir/lib/enum.ex` with File → Open, and
   click the gutter on a line inside `def count`. The breakpoint is refused and says
   "Elixir's own modules cannot have breakpoints". A breakpoint in your own code still
   stops.
2. **Five debug runs in a row.** Debug the Phoenix app, open a page that hits a
   breakpoint, Continue, then stop the run. Do it five times. Each run stops at the
   breakpoint. Afterwards Activity Monitor shows no `beam.smp` from the project, and
   `lsof -i :4000` is empty.
3. **Rerun after an edit.** Run a test file, add three lines above a test, save, then
   use Rerun Test on that test in TEST RESULTS. Exactly that test runs. Rename the test,
   save, and Rerun Test again: it says the test is no longer in its file.

## Files, windows and idle use (hardening N)

Batch N tested watching, links, the index, the language server's positions and the
terminal's output on Linux (ADRs 1150–1159). These checks need a Mac. Each takes a few
minutes; report any that fails, with what the status bar said.

1. **Opening `~`.** Open your home folder as a project. No privacy prompt for Desktop,
   Documents or Downloads appears until you open one of them in Files. `Library` shows
   unloaded.
2. **Open-file limit.** Start Iridis from the Dock, open a project and wait for the
   language server. Then run `grep 'open-file limit' ~/Library/Application\ Support/Iridis/logs/*.log`:
   it says "raised from 256 to 10240".
3. **iCloud Drive.** Put a copy of a project in iCloud Drive, open it, and save one file 20
   times while you type (Cmd+S each time). No save takes longer than a moment, no
   `.iridis-save-` file stays in Finder, and the file in Finder has your last text.
4. **A linked config.** `ln -s ~/dotfiles/x.exs config/x.exs` (any file outside the
   project), open `config/x.exs`, change `~/dotfiles/x.exs` in TextEdit and save there. The
   tab reloads within a second.
5. **Window place.** Move the window to a second display and resize it, quit, unplug that
   display, and start Iridis. It opens on the built-in display, wholly visible. Plug the
   display back in, move the window there, quit and start again: it opens there. Then
   make it full screen, quit and start: it opens full screen.
6. **Sleep and wake.** With a project open and a terminal running `iex`, close the lid for
   a minute, open it. The window redraws, typing works, and the terminal still answers.
7. **Idle.** Open a project, wait a minute, then run `pmset -g assertions | grep -i iridis`
   (nothing should hold the Mac awake) and look at Activity Monitor's Energy tab for a
   minute: Iridis stays near 0 % CPU and "Preventing Sleep" says No.
8. **Clipboard privacy.** In System Settings › Privacy & Security, set Paste from Other Apps
   to Ask for Iridis (macOS 16 and later). Copy text in Safari, then paste in Iridis: the
   question appears, and either answer leaves Iridis working.
9. **Fonts.** In the settings file (⌘,), set `editor.font_family` to a variable font
   (Commit Mono, Recursive or Monaspace, if installed) and save, then to a name that is not
   installed and save. The first draws normally; the second falls back to SF Mono, never
   to invisible text.
10. **Neovim from the Dock.** With Neovim from Homebrew (or MacPorts) and a config in
    `~/.config/nvim/init.lua`, start Iridis from the Dock and run **Import Neovim Config**.
    It finds `nvim` and the config.
11. **Retina and scaled displays.** On an external 1080p display at "Larger Text" scaling,
    text is sharp, not blurry, in the editor and the terminal.

## Follow-ups and polish (hardening O)

Batch O fixed follow-ups from batches L and M and six polish items (ADRs 1160–1169).
Linux runs everything below in tests and screenshots; these checks need a Mac. Report any
that fails, with a screenshot.

1. **Two Dialyzer runs at once.** Open two projects that depend on `dialyxir`, each in its
   own window, in a fresh `MIX_HOME` (or after deleting the `dialyxir_erlang-*.plt` files
   in it). Click Run Dialyzer in both within a second. One builds the shared PLTs. The
   other's toolbar says "waiting for another run to finish the shared PLTs…" until the
   first reaches its own PLT, and then it runs. Both finish with their warnings. Cancel
   during the wait stops it at once.
2. **Text cut at the right place** (1280×720 window, Retina and not):
   - a breakpoint in a deep path shows the start of the path and `file.ex:7`, cut in the
     middle;
   - in Packages, `phoenix_live_reload` shows "locked 1.7.0" whole;
   - the Runtime header's "…" sits right after the last field shown.
3. **Run Without Saving.** Type a comment line above a test without saving, put the
   cursor in that test and run it, choosing Run Without Saving. Exactly that test runs,
   and the run says it was picked by its name.

## Data safety (hardening Q)

Batch Q fixed nine ways to lose or corrupt files or unsaved text found by a review (ADRs
1180–1188). Linux runs everything below in tests and journeys; these checks need a Mac.
Report any that fails, with a screenshot.

1. **Unsaved text in a trashed file.** Type in a file without saving, select it in Files
   and press ⌘⌫. Quit at once (⌘Q): Iridis quits without asking. Start it again: the
   recovery dialog offers the file ("the file was deleted since"); Restore puts the text in
   a tab, and ⌘S writes the file back.
2. **A stale `index.lock` on a network drive.** Clone a small repository onto an SMB share
   (Finder → Go → Connect to Server), open it, and create `.git/index.lock` in Terminal
   (`touch .git/index.lock`). Commit something in Iridis: it says the repository is locked.
   Run **Git: Remove Stale Index Lock**: the lock is kept, and the message says the
   repository is on a shared drive (smbfs) and to delete the file yourself. Delete it in
   Terminal, and the commit works. Repeat on the Mac's own disk: there the command removes
   the lock.
3. **A project with a dev container.** In a local repository with a `.devcontainer/`
   folder, do the same: the lock is kept, and the message names the dev container.
4. **A long file name.** In Terminal, `touch "$(printf 'n%.0s' {1..240}).ex"` in a project.
   Open it, type, and press ⌘S: it saves. Nothing named `.nnn…~…` stays in the folder.
## Text model, Vim and LSP positions (hardening R)

Batch R fixed 13 findings of an independent review (ADRs 1190–1198). Linux runs every step
below in tests and the `crlf-line-endings` journey; these need a Mac. Report any that fails,
with a screenshot.

1. **Option still composes.** On the US layout, in a terminal tab running `cat -v`,
   Option+Shift+8 types `°` (not `^[*`). On the German layout, Option+5 types `[`.
2. **Non-ASCII text.** With Vim off, type `é 👍🏽 漢字` (Ctrl+Cmd+Space opens the emoji
   picker; Pinyin types `漢字`). Press Left once and Enter: `字` moves to the next line.
   With Vim on, `A` then `ñ🇫🇷`, Esc, `x`: the whole flag goes, and the cursor never sits
   inside a character.
3. **Decomposed accents.** A file named with decomposed Unicode (as Finder saves names)
   holding `é` typed as `e` and U+0301: in Vim, `A<Esc>x` deletes the whole `é`.
## Vim repeats, Replace mode and long macros (hardening U)

Batch U fixed 7 findings of a review of batch R and 4 its tests found (ADRs 1220–1229).
Linux runs these in tests and the `vim-mode` and `crlf-line-endings` journeys; the input
method steps need a Mac. Report any that fails, with a screenshot.

1. **Replace mode with an input method.** Turn on Vim mode and add Pinyin (System
   Settings, Keyboard, Input Sources). On a line `abcd`, press `0R`, type `hanzi` with
   Pinyin and pick `汉字`: it replaces `ab` (since hardening Z the text being composed shows
   as you type). Press Backspace twice: `ab` comes back. Esc.
2. **Marks after a commit.** On a line below, `ma`, then go up and `A`, type `汉字` with
   Pinyin, Esc. `` `a `` goes back to the marked line, not to the file's start.
3. **A long macro stays live.** On a line, `qaA!` Esc `q`, then `20000@a`. The window keeps
   painting, and Esc stops the run within a second with a few `!` added; `u` takes them
   back.
4. **Dead keys in Replace mode.** On the US International (or ABC Extended) layout, `R`,
   then Option+E then E types `é` over the character under the cursor.

## A long session (hardening P)

Batch P made the soak run the whole IDE and judge ptys, watches, threads and child
processes by kind on Linux (ADRs 1170–1171). On a Mac only the memory, handle and thread
totals are read. These checks need a Mac; report the numbers.

1. **The soak on a Mac.** On a Mac left alone for the run, after "Build it":

   ```sh
   cargo xtask fixtures fetch phoenix-with-deps
   cargo xtask soak --minutes 30 --skip debugger,runtime,iex --keep --work /tmp/iridis-soak
   cargo xtask soak --minutes 30 --only debugger,runtime,iex --keep --work /tmp/iridis-soak-lab
   ```

   Two runs, so only one Iridis window is driven at a time. Send both `report.md` files
   (in each work folder). A failure names the area and the cycle.
2. **Terminals by hand.** Open 10 terminal tabs, run `seq 1 400000` in one and
   `head -c 200000 /dev/zero | tr '\0' '\a'` in another, then close all but one. In
   Activity Monitor, Iridis's memory comes back to within ~50 MB of where it started, and
   `lsof -p <pid> | grep -c /dev/ttys` shows one pty per open tab.
3. **IEx and the runtime.** Run a project in IEx, evaluate `1 + 1`, Stop App; then Run,
   open the runtime view and the supervision graph, Refresh, close, Stop App. Do this five
   times. `pgrep -lf beam.smp` lists only Expert's VMs afterwards, and Activity Monitor's
   thread count for Iridis is the same after the fifth time as after the first.
4. **A branch switch with many files open.** Open 30 files across two split groups, run
   `git checkout <another branch>` in a terminal, then back. No tab stays dirty, and the
   window stays responsive while the files reload.

## Review of batch Q (hardening S)

Batch S fixed the rest of the review of batch Q (ADRs 1200–1204). Linux runs everything in
tests and journeys; these checks need a Mac.

1. **A killed Credo run leaves nothing in the project.** In a project with Credo, run
   **Run Credo** and, while it runs, kill Iridis in Terminal (`kill -9 <pid>`, from
   `pgrep -x iridis`). Within a few seconds no `beam.smp` is left (`pgrep beam.smp`), and
   `ls` shows no new `erl_crash.dump` in the project. Do it five times. If a dump appears,
   send its first three lines (`head -3 erl_crash.dump`).
2. **Open Settings File while the settings are locked.** In Terminal, hold the lock for 15 s:
   `python3 -c 'import fcntl,time; f=open("<data>/settings.lock","a"); fcntl.flock(f,fcntl.LOCK_EX); time.sleep(15)'`
   (`<data>` is `~/Library/Application Support/Iridis`, or `$IRIDIS_DATA_DIR`). Press ⌘, in
   Iridis at once: the window keeps drawing (hover the tabs, scroll a file), and the settings
   file opens when the 15 s are up.
3. **Recovery on a disk without hard links.** Format a USB stick as ExFAT, start Iridis with
   `IRIDIS_DATA_DIR=/Volumes/<stick>/iridis-data`, type in a file without saving and wait 5 s.
   Kill Iridis (`kill -9`), start it again with the same variable: the recovery dialog offers
   the text, and Restore puts it back.

## Review of batches P and S (hardening W)

Batch W fixed the review of batches P and S (ADRs 1240–1243). Linux runs everything in
tests and journeys; these checks need a Mac.

1. **A file another program keeps rewriting.** Open a project and a file in it, say
   `notes.txt`, unedited. In Terminal rewrite it for 20 s:
   `for i in $(seq 2000); do { seq 3000; echo "rewrite $i"; } > notes.txt; sleep 0.01; done`.
   Iridis keeps drawing and typing in another tab stays smooth; Activity Monitor shows its
   memory steady; when the loop ends the tab ends in `rewrite 2000`, not dirty.
2. **Settings locked by another Iridis.** Hold the lock for 60 s as in "Review of batch Q"
   step 2 (`time.sleep(60)`). Press ⌘, about 20 times, then ⌘= eight times and ⌘- four times.
   The window keeps drawing; after a second the status bar says it is waiting for another
   Iridis to finish with the settings; a file changed by another program meanwhile still
   reloads. When the lock is free the settings file opens once, with `editor.font_size 17`
   (13 + 8 − 4). ⌘0 resets it.
3. **Parallels shared folders (if you use Parallels).** In a Linux VM under Parallels, run the
   Linux build of Iridis on a repository in a shared folder (`/media/psf/...`) and
   `touch .git/index.lock`. **Git: Remove Stale Index Lock** keeps the lock, and the message
   says the repository is on a shared drive.
## Refresh, focus and two Expert windows (hardening V)

Batch V made Refresh Project ask before it ends work, kept the focus on a file just opened
from Go to File, and made two Experts take turns building their engine (ADRs 1230–1232).
Linux runs these in the `new-project` journey and a gated Expert test; these need a Mac.
Report any step that fails, with a screenshot.

1. **Refresh asks while a terminal works.** In a terminal tab run `sleep 600`, then
   Refresh Project (Command Palette, ⇧⌘P). A dialog "Refresh Project?" says "Refresh Project
   ends 1 terminal." Cancel: the tab still runs `sleep`. Refresh Project again, Refresh:
   the folder reopens and the tab is gone. With only an idle shell (no command running),
   Refresh Project reopens at once, without a question. (On macOS the check is the pty's
   foreground process group.)
2. **Refresh with the app running.** Run the project in IEx, then Refresh Project: the
   question names "stops the IEx session". Cancel keeps IEx and its state (`x = 1`, then
   `x` still answers 1).
3. **Go to File after a fetch.** Add a dependency with the fetch panel (or Mix: Get
   Dependencies), and while it finishes press Cmd+P, pick a file and type at once: the
   letters go into the file.
4. **Two windows, one engine cache.** Quit Iridis, delete
   `~/Library/Caches/expert/<version>` (Expert rebuilds it), then open two projects in
   two windows within a few seconds of each other. The second window's status bar says
   "Expert: waiting for another window" until the first's engine has started, then
   "Expert: ready"; Go to Definition works in both. `~/Library/Caches/expert` holds an
   `iridis-engine.lock` file.

## Leaving a folder while work runs (hardening X)

Batch X made Open Folder, Quit and the window's close button ask before they end running
work, in one question with unsaved files (ADRs 1250–1252). Linux runs these in the
`leave-asks-first` and `rename-during-read` journeys; the close button and the menu need a
Mac. Report any step that fails, with a screenshot.

1. **The close button.** In a terminal tab run `sleep 600`, then click the window's red
   close button. A dialog "Close Iridis?" says "Closing Iridis ends 1 terminal." Cancel:
   Iridis stays and `sleep` still runs. Close: Iridis quits, and `ps aux | grep "sleep 600"`
   finds nothing.
2. **Quit from the menu with unsaved text.** Type in a file without saving, run `sleep 600`
   in a terminal, then Iridis → Quit Iridis (⌘Q). One dialog "Quit Iridis?" names "You have
   1 unsaved file." and "Quitting ends 1 terminal."; no system sheet follows it. Save All
   saves the file and quits. With only unsaved text (nothing running), ⌘Q shows the system
   sheet as before.
3. **Open Folder.** With `sleep 600` running, ⌘O and pick another folder: "Open Another
   Folder?" says "Opening another folder ends 1 terminal." Cancel keeps the folder; Open
   opens the other one and ends `sleep`. With only an idle shell, ⌘O opens at once.
4. **A background job and `exec`.** In a terminal run `sleep 600 &` (the prompt comes back),
   then ⌘Q: the question still names the terminal. The same after `exec sleep 600`.

## Review of batches W and V (hardening Y)

Batch Y fixed the review of batches W and V (ADRs 1260–1264). Linux runs these in tests
and the `new-project` journey; these need a Mac. Report any step that fails, with a
screenshot.

1. **The keyboard after adding a dependency.** In a new project, add `jason` from
   Packages (Preview Change, Apply). As soon as the fetch panel shows, press ⌘P, type
   `test`, press ↩ and type a letter: the test file opens and the letter goes into it.
   Repeat three times (Remove the dependency in between), once while the Mac is busy
   (a build in Terminal).
2. **Expert's engine comes back by itself.** With a project open and "Expert: ready", find
   the two `beam.smp` processes Expert runs in Activity Monitor and quit the newer one (the
   engine node; Force Quit). Within a few seconds the status bar shows Expert's work, then
   "Expert: ready" again (never stuck on "engine failed" while it works), and Go to
   Definition works without Restart Expert.
3. **A second window while the first's engine start hangs.** Hard to stage: if you ever see
   "Expert: waiting for another window" for more than about 2 minutes with no Expert work
   in the first window, report it with both windows' logs.

## Vim Replace mode with an input method (hardening Z)

Batch Z fixed 5 findings of a review of batch U and one its tests found (ADRs 1270–1274).
Linux runs the Vim ones in tests and the `vim-mode` journey (a click during a long macro);
the input method steps need a Mac, as only macOS sends Enter to the input method by whether
the editor shows a composition. Report any step that fails, with the input source's name
and a screenshot.

1. **The composition shows in Replace mode.** Turn on Vim mode and add Pinyin (System
   Settings, Keyboard, Input Sources). On a line `abcd`, press `0R` and type `hanzi`: the
   letters being composed show, underlined, at the cursor. Pick `汉字`: it replaces `ab`.
   Press Backspace twice: `ab` comes back. Esc.
2. **Enter and Backspace go to the input method while composing.** On `abcd`, `0R`, type
   `han` with Pinyin, then Backspace: the composition shrinks to `ha`, and `abcd` is
   unchanged. Press Enter: Pinyin commits the letters `ha` (or what it shows), which
   replace `ab`; the line is not split. Esc.
3. **Kotoeri (Japanese - Romaji).** On `abcd`, `0R`, type `kanji`, press Space to convert,
   then Enter to accept: the two characters replace `ab`; one more Enter (no composition
   now) splits the line as Replace mode's Enter does. Esc, `u` takes it all back in one step.
4. **An emoji with a skin tone.** Ctrl+Cmd+Space, pick 👍🏽 while `R` is on a line `abc`:
   it replaces `a` only. Backspace: `a` comes back.
5. **A click stops a long macro.** On a line, `qaA!` Esc `q`, then `20000@a`, and click
   another line while it runs: the run stops (status "Macro interrupted"), the caret goes
   where you clicked, and that line gets no `!`. Scrolling with the trackpad during a run
   does not stop it.

## Review of batches X and Y (hardening AA)

Batch AA fixed a review of batches X and Y (ADRs 1280–1284). Linux runs the in-app parts
in tests and the `leave-asks-first` and `rename-during-read` journeys; the quit from
outside Iridis exists only on a Mac and is built for it unseen (`check-macos` type-checks
it). Report any step that fails, with a screenshot and Iridis's log (Help → Open Log
Folder).

1. **Quit from the Dock asks first.** Type in a file without saving and run `sleep 600` in
   a terminal. Right-click Iridis in the Dock → Quit. The same "Quit Iridis?" dialog as ⌘Q
   names "You have 1 unsaved file." and "Quitting ends 1 terminal." Cancel: Iridis stays,
   the text and `sleep` are kept, and Iridis still answers clicks and keys (menus work).
   Dock → Quit again, Save All: the file is saved and Iridis quits.
2. **An idle Iridis quits at once.** Nothing unsaved, no terminal running anything: Dock →
   Quit quits with no question, as before. The same with `osascript -e 'quit app "Iridis"'`
   from Terminal.
3. **Log out with work running.** With `sleep 600` in a terminal, Apple menu → Log Out,
   confirm. Iridis shows its question in front. Cancel: the logout stops and macOS says
   Iridis cancelled it. Log out again and choose Quit: Iridis quits and the logout goes on.
   Then leave the question unanswered: after macOS's own wait the logout is cancelled and
   the Mac keeps working (it does not hang); the question is still there and answers.
4. **Log out with an idle Iridis.** Nothing running, nothing unsaved: the logout is not held
   up by Iridis.
5. **One question at a time.** With `sleep 600` running, press ⌘Q, then click the red close
   button and press ⌘O: only the one "Quit Iridis?" dialog shows. Cancel, then ⌘Q again
   asks once more (the first question did not block later ones).
6. **Two renames while a file reloads** (Linux runs it; a Mac check of the watcher): with
   a clean file open, in Terminal `mv a.ex b.ex; sleep 2; mv b.ex c.ex` in its folder. The
   tab ends on `c.ex`; ⌘S saves `c.ex` and creates no `b.ex`.

## Vim macros and Replace mode (hardening AB)

Batch AB fixed 4 findings of a review of batch Z (ADRs 1290–1293). Linux runs them in
tests and the `vim-mode` journey; the window-wide click and the Character Viewer step go
through each platform's own mouse and input code. Report any step that fails, with a
screenshot.

1. **A click outside the editor stops a long macro.** On a line, `qaA!` Esc `q`, then
   `20000@a`, and while it runs click the empty part of the file tree (below the last
   file): the text stops changing within a second. Click in the editor, `u` takes the `!`
   back.
2. **A macro with an IDE action runs to the end.** Add the line `nmap Q input::MoveDown` to
   keymap.txt (Settings → Open Keymap File) and open a file of at least 20 lines. `:6`, then
   `qcQ6GA!` Esc `q`, `u`, `300@c`: the run ends after about half a second with no "Macro
   interrupted", and the file has 300 more `!`. `u` takes them all back in one step.
3. **Replace mode after half a flag.** On a line `abc`, `0R`, then insert REGIONAL
   INDICATOR SYMBOL LETTER D from the Character Viewer (Ctrl+Cmd+Space, search
   "regional"): it replaces `a`. Type `x`: it replaces `b`, not `c`. Backspace twice:
   `abc` comes back. Esc.

## When the system ends Iridis (hardening AC)

Batch AC (ADRs 1300–1301) keeps the work when something other than you ends Iridis, and
brings a Dock quit's question forward. Linux runs the signal and display cases in
`cargo xtask crash` (`sigterm-mid-edit`, `sighup-mid-edit`, `display-gone-mid-edit`); the
Mac parts are built for it unseen (`check-macos`). Report any step that fails, with a
screenshot and Iridis's log (Help → Open Log Folder).

1. **A Dock quit while Iridis is hidden.** Type in a file without saving, press ⌘H. Dock →
   right-click Iridis → Quit: Iridis comes back and shows "Quit Iridis?" in front. Cancel.
2. **Minimized, then behind another app.** Minimize the window (⌘M), Dock → Quit: the
   window comes back from the Dock and asks. Cancel. Click another app's window so it
   covers Iridis, Dock → Quit: Iridis comes to the front and asks. Cancel.
3. **`kill` from Terminal.** With unsaved text typed a moment before, `sleep 600` in an
   Iridis terminal and the app running (Run), in Terminal.app run
   `kill $(pgrep -x iridis)` (or the name of the binary in the app bundle). Iridis closes
   within a second or two without asking; `pgrep -fl "sleep 600"` and `pgrep -fl beam`
   show nothing of Iridis's. Start Iridis: the unsaved text is offered, the last keystrokes
   included.
4. **Ctrl+C in the Terminal that started it.** Start Iridis from Terminal
   (`/Applications/Iridis.app/Contents/MacOS/<binary>`), type without saving, press Ctrl+C
   in that Terminal: Iridis closes; the text is offered at the next start. Ctrl+C pressed
   again a second or more later closes it at once (batch AF, ADR 1330).
5. **An ordinary quit is unchanged.** ⌘Q with nothing running quits at once; with
   `sleep 600` it asks, as before.

## Vim macros and Replace mode (hardening AE)

Batch AE fixed the findings of a review of batch AB (ADRs 1320–1324). Linux runs them in
tests and the `vim-mode` journey; the focusing click and the input method go through
macOS's own mouse and input code. Report any step that fails, with a screenshot.

1. **Backspace after a click in Replace mode.** On a line `abcd` with a line `efgh` below,
   `0R`, type `XY`, then click between `f` and `g` on the next line and press Backspace:
   the caret moves left and no text changes. Type `Z`: it replaces `f`. Backspace: `f` comes
   back. Esc, `u` takes it all back.
2. **Replace mode with an input method, then Backspace.** Add Pinyin (System Settings →
   Keyboard → Input Sources). On a line `abcdef`, `0R`, type `ni` and pick 你 from the
   candidates: it replaces `a`. Backspace: `a` comes back, and nothing else changes. Esc.
3. **A focusing click stops a long macro (kept, ADR 1324).** On a line, `qaA!` Esc `q`,
   then `20000@a`, and while it runs Cmd+Tab to another app, then click in the Iridis
   editor to bring it back: the run stops ("Macro interrupted"). Again with Cmd+Tab back
   instead of a click: the run goes on to its end or until you click. `u` takes the `!`
   back.

## Review of the system end (hardening AF)

Batch AF (ADRs 1330–1333) fixes the review findings of batch AC. Linux runs them in `cargo
xtask crash` (`sighup-twice-mid-edit`, `sigterm-then-sighup-mid-edit`,
`terminal-closed-mid-edit`, `sigterm-many-dirty`); the Mac runs the same code unseen
(`check-macos`). Report any step that fails, with a screenshot and Iridis's log.

1. **Close the Terminal window Iridis was started from.** In Terminal.app (zsh), start
   Iridis (`/Applications/Iridis.app/Contents/MacOS/<binary>`), type a line in a file without
   saving and, within a second, close that Terminal window (⌘W, then Terminate). Iridis
   closes without asking. Start it again: the line is offered. Its log has "SIGHUP … already
   ending" if the shell and the system both sent the hangup.
2. **The same in iTerm2 or another terminal**, if you use one: the line is offered.
3. **Many unsaved files.** Open 20 or more files of a project, Find in Project (⌘⇧F) a word
   they all have, Preview Replace, Replace, then `kill $(pgrep -x <binary>)` from another
   Terminal at once. The next start offers every one of them.

## Review of the system end (hardening AI)

Batch AI (ADRs 1360–1367) fixes the review findings of batch AF. Linux runs them in `cargo
xtask crash` (`rename-mid-edit`, `sigterm-mid-save`, `sigint-again-mid-end`,
`sigterm-hung-keep`, `display-gone-hung-save`); the Mac runs the same code unseen
(`check-macos`). Report any step that fails, with a screenshot and Iridis's log.

1. **A renamed file with unsaved edits.** Type a line in a file without saving, wait two
   seconds, rename the file (Rename…, F2) to a new name, wait two seconds more, then
   `kill -9 $(pgrep -x <binary>)` from Terminal. Start Iridis: the question names the new
   file (not "deleted since"); Restore puts the line into the renamed file, and ⌘S writes
   it. No file with the old name comes back.
2. **A save in flight at a logout.** Press ⌘S in a file on a slow volume (an SMB share, a
   USB stick), type one more line and, at once, `kill $(pgrep -x <binary>)` from Terminal.
   Start Iridis: the line typed after the save is offered, and the row does **not** say
   "the file changed on disk since".
3. **Ctrl+C again.** Start Iridis from Terminal, press Ctrl+C in that Terminal, wait a
   second and press Ctrl+C again: Iridis is gone at once if it was still ending; its log ends
   with "system end: SIGINT again: exiting now" (or a clean end, if it had already
   finished).

## Saves and moves (hardening AM)

Batch AM (ADRs 1400–1404) fixes the review findings of batch AK. Linux runs them in
`ide-doc`'s `tests/strays.rs` and the crash case `move-mid-save`; APFS's case-insensitive
names, `F_GETPATH` and the Finder Trash run unseen here (`check-macos`). Report any step
that fails, with a screenshot and Iridis's log.

1. **A case-only rename never loses the file.** On the Mac's own disk (APFS,
   case-insensitive), open `Money.ex`, type a line, press ⌘S and at once, in Terminal,
   `mv Money.ex money.ex`. When the save ends: the folder (`ls`) holds the file under one
   of the names, **with the line**; nothing is in the Trash; the tab has no unsaved dot.
2. **Another program's move during a save is followed.** Open a file, type a line, and from
   Terminal run `sleep 0.3; mv lib/a.ex lib/b.ex` just before pressing ⌘S (try a few times
   so the move lands while the save runs, a file of a few MB helps). The tab ends at
   `b.ex`, clean, `b.ex` has the line, and no `a.ex` is in the folder. If a copy was made
   under the old name, it is in the Trash (Finder → Trash → `a.ex`, Put Back works), and
   Iridis's log says "was moved to … inside its save's write: followed".
3. **A link you keep under the old name stays.** `mv a.ex b.ex; ln -s b.ex a.ex` in
   Terminal while a save of `a.ex` runs (as in step 2): the link `a.ex` is still there
   afterwards (`ls -l`).

## Review of the system end (hardening AK)

Batch AK (ADRs 1380–1384) fixes the review findings of batch AI. Linux runs them in `cargo
xtask crash` (`rename-mid-save`, `sigterm-mid-save`); the Mac's file watcher (FSEvents)
reports renames its own way, unseen here (`check-macos`). Report any step that fails, with a
screenshot and Iridis's log.

1. **A rename while a save is running.** In a file on a slow volume (an SMB share, a USB
   stick), type a line, press ⌘S and at once rename the file in Files (Rename…, a new name,
   Return). When the save ends: the tab shows the new name and no unsaved dot, the renamed
   file has the line, and **no file with the old name** is in the folder (`ls` in
   Terminal). No question about the old name is asked.
2. **The same with `git mv`.** With a file open and unsaved, press ⌘S and, within a second,
   `git mv` it to a new name from Terminal: the tab follows the new name, clean, and the old
   name does not come back.

## Vim Ctrl-o (hardening AH)

Batch AH fixed the findings of a review of batch AE (ADRs 1350–1358). Linux runs them in
tests and the `vim-mode` journey; an input method's text goes through macOS's own input
code, which the journey cannot drive. Report any step that fails, with a screenshot.

1. **An input method's text right after Ctrl-o.** Add Pinyin (System Settings →
   Keyboard → Input Sources). On a line `xyz` with a line `xyz`
   below, with the U.S. input source, `0i`, type `a`, then Ctrl-o `l`. Switch to Pinyin
   (the input menu in the menu bar), type `ni` and pick 你: the line reads `ax你yz`. Esc, then `j0.`: the second
   line reads `你xyz` (not `axyz`). `u` twice takes both 你 back.

## Vim Ctrl-o (hardening AL)

Batch AL fixed the findings of a review of batch AH (ADRs 1390–1396). Linux runs them in
tests and the `vim-mode` journey; going to another tab from insert mode runs through the
language server and the window's own tab code on macOS, so try it there. Report any step
that fails, with a screenshot.

1. **Ctrl-o `:e` keeps inserting in the new tab.** In `lib/sample_bank/money.ex` of the
   `library` sample, `0i`, Ctrl-o, then `:e mix.exs` and Enter. The badge reads INSERT in
   the `mix.exs` tab; type `Z`: it goes in at the caret. Esc, `u`.
2. **Ctrl-o `gd` keeps inserting where it lands.** Once Expert reads "ready", put the caret
   on a call to a function of another module, `i`, Ctrl-o, `gd`. The definition opens with
   the badge reading INSERT; type `Z`: it goes in there. Esc, `u`. On a function of the same
   file the caret moves and the insert goes on there.
3. **A long macro after Ctrl-o.** In normal mode `qajkq`, then `0i`, Ctrl-o, `20000@a`: the
   badge is back to INSERT within a few seconds (as long as `20000@a` alone), and a typed
   key goes in at the line's start.

## Vim Ctrl-o, read-only tabs and undo (hardening AO)

Batch AO fixed the findings of a review of batch AL (ADRs 1420–1424). Linux runs them in
tests and the `vim-mode` journey; clicking another tab, a file the toolchain opens read-only
and the editor's own undo steps from the macOS keyboard are worth trying there. Report any
step that fails, with a screenshot.

1. **A tab clicked after Ctrl-o `:w` is in normal mode.** In `lib/sample_bank/money.ex` of
   the `library` sample, with `mix.exs` open in another tab: `i`, type `a`, Ctrl-o, `:w`
   and Enter (the badge reads INSERT again). Click the `mix.exs` tab: the badge reads NORMAL,
   and `x` deletes a character there. The same after Ctrl-o `gd` on a function of the same
   file, once Expert reads "ready".
2. **A read-only file refuses a change and nothing moves.** Once Expert reads "ready", `gd`
   on `Enum.map` opens Elixir's own source, read-only. There `jjma`, `gg`, `dd`: the status
   bar says `E21: Cannot make changes, the file is read-only` and the text stays; `'a` goes
   to the line you marked. `i` stays in normal mode. (If no Elixir source opens, skip this
   step.)
3. **`u` takes back one change.** On a line ending in `]`: `A`, type `Q`, Esc, `x`. Then `A`,
   type `a`, Backspace twice, type `y`, Esc. `u` brings the `]` back, a second `u` brings back
   `]Q`, a third `u` the `]` alone. Then `0qaxPxq`, `@a`: one `u` takes back the `@a`.

## Known limitations on macOS

Everything under "Known limitations" in README-windows.md applies. In addition:

- **First macOS run.** Rendering, IME, trackpad scrolling, Retina and multi-monitor
  scaling, full screen and the menu bar are untested. Reports are especially welcome here.
- **No app icon** yet (the generic one is shown), no Developer ID signature, no
  notarization (F-01).
- **File watching** uses FSEvents (through the `notify` crate). Reopening a project
  re-checks the saved tree by stat calls, as on Linux. Replaying FSEvents since the last
  close is not done yet (ADR 0301).
- **Toolchains only your shell rc sets up** (a custom `PATH` line in `~/.zshrc`, `MIX_HOME`)
  are found only in a trusted folder, through your login shell, with a warning in the
  toolchain details. Homebrew, MacPorts, Nix, asdf and mise are found without that.
- Quitting the last window quits the app (unlike most Mac apps).

## Third-party software

Iridis is built on open-source components. Their licences and notices are in
`THIRD-PARTY-NOTICES.txt` next to the app and inside it
(`Iridis.app/Contents/Resources/`).

Iridis itself is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE`, next
to the third-party notices.

## Reporting issues

Open an issue at <https://github.com/jwsinner/iridis/issues> with the bug template (its
fields are in `docs/alpha/issue-template.md`). **Help → Export Diagnostics…** collects the version, OS,
GPU, toolchain report, trace, logs and settings into one zip you can review first (see
above). Otherwise, include:

- what you did, what you expected and what happened (a screenshot helps: ⇧⌘4);
- your macOS version and Mac model (Apple menu → About This Mac);
- `~/Library/Application Support/Iridis/logs/iridis.log` (the palette's **Open Log Folder**
  opens it; the previous run's log is `iridis.previous.log`);
- the `.build.txt` next to the zip, and the output of the build command if it failed.

To overrule a design decision, name the ADR in `docs/adr/` (the macOS ones are 0370–0374)
and say what you'd rather have.
