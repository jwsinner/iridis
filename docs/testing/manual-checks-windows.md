# Manual checks on Windows

This is the maintainers' checklist for Windows: each section is a manual test of a feature or
fix, with the steps and what to look for. It was the Windows package's README until
2026-12-28 (ADR 1434). For how to use Iridis, see the [user guide](../user-guide.md).

Screenshots referenced as `docs/demo/img/…` are in [../demo/img](../demo/img/).

Iridis is an IDE for Elixir. This is a test build: please break it and tell us how.

It has the editor (with Vim mode, editor groups and a Neovim import), project search, git
(stage, commit, blame, branches), Hex packages and the toolchain doctor, and, in a trusted
folder, the language server (Expert), ExUnit runs with a failure panel, Mix tasks, a
terminal, Run and Run in IEx, the runtime view and supervision graph, readable output with
Go to Suspect, Credo and Dialyzer, and the debugger. Each has a section below. It makes no
stability promises yet.

## Run it

1. Unzip `Iridis-demo-windows-x86_64.zip` anywhere (for example `Downloads\Iridis`).
2. Double-click `iridis.exe`. It opens the bundled `sample_project` (a small OTP app,
   `sample_bank`) because that folder sits next to the exe.
3. To open your own project, press **Ctrl+O** and pick its folder, or run
   `iridis.exe C:\path\to\your_app` from a terminal. Iridis remembers the last folder you
   opened, and uses it at the next start when no `sample_project` is beside the exe.

Windows SmartScreen may warn that the app is unrecognized, because the exe is unsigned. Choose
**More info → Run anyway**. Nothing is installed. Delete the folder to remove the app;
logs live in `%LOCALAPPDATA%\Iridis\logs`.

Requirements: Windows 10 or 11 on x86_64, with a GPU that supports Direct3D 11 (any machine
from the last decade). Elixir is optional: if `elixir` is on your `PATH`, the status bar shows
its version.

## Restricted Mode and trust

Opening a folder never runs anything in it. A folder you haven't trusted opens behind a
dialog, **Trust this folder?**, that shows the folder and says what would run
(`docs/demo/img/u01-trust-dark.png`). The tree and the file load behind it. In restricted
mode you can browse, edit, save, search and use the outline and Application view. Iridis
doesn't start Elixir, Mix, Expert or any version manager (`.tool-versions`, `mise.toml`) for
that folder. The status bar shows **⚠ Restricted Mode**, and the Elixir version found on
`PATH` carries "(not verified)".

- **Trust Folder** remembers the folder (and every folder inside it) and starts the project's
  toolchain and the language server (Expert). The status bar turns to **✓ Trusted**, and the
  Elixir version is checked by running it. The first time, Iridis asks before downloading
  Expert.
- **Open in Restricted Mode** (it has the focus, so Enter picks it), Esc or closing the
  dialog keep the folder restricted. Click **Restricted Mode** in the status bar to see the
  dialog again; Run, tests, Mix tasks and Restart Expert also bring it back instead of
  failing.
- **What is restricted mode?** shows what is allowed with and without trust.
- To take trust back, click **Trusted** in the status bar and choose **Revoke Trust**, or use
  **Revoke Trust for This Folder** in the palette. If something of the project is running
  (the language server), Iridis asks first and stops it. **Manage Trusted Folders…** in the
  palette lists every trusted folder with a Revoke button
  (`docs/demo/img/trusted-folders.png`).
- Trusted folders are stored in `%LOCALAPPDATA%\Iridis\trust.json`. If that file is
  damaged, every folder is treated as untrusted and Iridis offers to reset it. Trusting or
  revoking in one window applies to other Iridis windows when you switch to them.

The bundled `sample_project` opens restricted too. Click **Trust Folder** to see the
toolchain verified and Expert start.

## Setting up Elixir from Iridis

If neither Elixir nor Erlang/OTP is found, a banner says so: **Set Up Elixir…** opens the
toolchain doctor (also from the palette, **Elixir Toolchain…**, or by clicking the
toolchain item at the right of the status bar,
`docs/demo/img/toolchain-doctor-missing.png`). It shows what was found and from where,
what the project's `.tool-versions` or `mise.toml` asks for, and whether Expert supports it.

**Install Elixir … on Erlang/OTP …** shows the plan first
(`docs/demo/img/toolchain-install-confirm.png`): Erlang's `otp_win64_<version>.zip` from
`github.com/erlang/otp`, Elixir's zip from `github.com/elixir-lang/elixir`, both into
`%USERPROFILE%\.elixir-install\installs\…` (the official installer's layout), each checked
by SHA-256. **Download and Install** shows progress (`toolchain-installing.png`); **Cancel**
leaves nothing behind. No administrator rights are needed, with one exception: Erlang needs
the Microsoft Visual C++ runtime (`vcruntime140.dll`), which most PCs already have. If yours
does not, the result says to run `vc_redist.exe` from the new Erlang folder once (Windows
asks for administrator rights), then reopen the project. Iridis then uses the new
toolchain for everything it starts, and installs Hex and Rebar if they are missing.

Nothing in your environment changes unless you click **Add to my shell profile…**, which
shows the two folders it would put first in your user `Path`, and does it only when you
click **Add These Lines**. New terminals then find `elixir` and `mix`. **Remove** takes them
out again.

What to check on Windows (please report each):
1. In a new Windows user account with no Elixir, open `sample_project`: the banner appears;
   install from the doctor; trust the folder; **Run All Tests** passes.
2. With Elixir already installed (the official installer, Chocolatey or Scoop), the doctor
   shows it as found and Iridis uses it.
3. **Add to my shell profile…**, then a new PowerShell window: `elixir --version` works.

## Creating a new project

**New Project…** on the welcome screen or in the palette (Ctrl+Shift+P) opens one page in
the editor area, laid out like start.spring.io (`docs/demo/img/c16-wizard-phoenix.png`):
- **Template:** Phoenix (`mix phx.new`) or Elixir (`mix new`). **Project:** name, module
  and location; mistakes are shown under the field as you type, and **Create** says why it
  is disabled. **Options:** each checkbox shows the generator flag it sets.
- **Packages:** search hex.pm or pick from the suggestions. A package that ships an Igniter
  installer (Oban, for one) gets a green **Igniter installer** badge and is set up by it
  through `mix igniter.new` (`docs/demo/img/c16-packages.png`). Others are added to
  `mix.exs`.
- **Preview:** the exact command that will run, then "Trust and open", then `mix deps.get`
  if needed, and the files the generator will write.
- **Toolchain:** if Hex, Rebar3 or the `phx_new` / `igniter_new` generator is missing, a
  **Required** row shows the exact command; nothing installs until you click its button
  (`docs/demo/img/c16-prerequisites.png`). Without Elixir, **Set Up Elixir…** opens the
  toolchain doctor.
- **Create** (or Enter in a field) runs the command (through `mix.bat`), with its output on
  the page (`docs/demo/img/c16-running.png`). The project is built in a hidden folder next
  to the target and moved into place at the end, so **Cancel** or a failure leaves nothing
  behind. The new project then opens trusted, with no trust dialog
  (`docs/demo/img/c16-created.png`).

Please check on Windows:
1. A Phoenix project with PostgreSQL and Oban (needs the network; about a minute), then
   **Run All Tests** with a local PostgreSQL (user `postgres` / password `postgres`).
2. An Elixir library with "Supervision tree" ticked: **Run All Tests** passes.
3. **Cancel** while a Phoenix project is generating: nothing is left in the folder (a
   virus scanner holding a file can delay the cleanup by a second).

## Generators: preview before they write (C-17)

**Generate…** in the palette (Ctrl+Shift+P), **New ▸ LiveView Resource… / Migration… / Other
Generator…** on a folder in Files (`docs/demo/img/c17-files-new.png`), or the wand button in
the Application view's header (`docs/demo/img/c17-app-view.png`) opens the Generate page in
the editor area. Right-clicking `lib/shop/catalog` fills in the `Catalog` context.
- **The form** (`docs/demo/img/c17-form.png`): pick LiveView, HTML, JSON, Context, Schema,
  Authentication, Migration or an Igniter/other task. Fill in the context, schema and table
  (the table follows the schema until you edit it), then the fields. Each field gets a type
  from a list (`references`, `array` and `enum` ask for their extra part). The options are
  checkboxes, each showing the flag it sets. The command box shows exactly what will run,
  and a mistake is shown next to its field once you type.
- **Preview** (or Enter in a field) runs the generator in a scratch copy of the project.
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
- **On Windows** the scratch copy links `deps\` with directory symlinks. Without the symlink
  privilege (Developer Mode off), it copies them instead, and the first preview is slower.

Please check on Windows:
1. In `fixtures/phoenix` (trusted), **Generate LiveView Resource…** with `Catalog`, `Item`,
   `items`, fields `name:string` and `price:decimal`. **Preview**, then look at the diff,
   **Apply**, read Next Steps, then **Undo**. `git status` is clean again.
2. **Generate Authentication…**, **Preview**, **Apply** with `router.ex` open in a tab: the
   tab updates and has no unsaved dot.
3. Edit a generated file after applying, then **Undo**: Iridis asks before leaving that file
   alone.
4. Tell us if anything is missing compared with IntelliJ's or RubyMine's generator dialogs.

## What works

- **Window and theme.** The window is titled Iridis and starts in a dark theme. Light/dark is in
  the command palette.
- **Files navigator.** A virtualized tree of the project
  (`docs/demo/img/files-dimmed.png`). `.git` is hidden. Files your `.gitignore` ignores,
  `deps` and `_build` are shown dimmed, and `deps`/`_build` carry a badge. Their contents load
  when you expand them. Click a folder to expand or collapse it, and a file to open it. In
  the tree, arrow keys move the selection, ← and → collapse and expand, Enter opens, F2
  renames and Del deletes.
- **The tree follows the disk.** Files created, renamed or deleted outside Iridis appear
  within a moment, without losing what you had expanded. If an open file changes on disk
  and you have no unsaved edits, it reloads by itself. If you do have unsaved edits, a bar
  says so and offers **Reload**, **Keep mine** or **Compare**
  (`docs/demo/img/changed-on-disk.png`): Iridis never replaces your unsaved text by itself.
  **Compare** shows the file on disk next to your edits, with the same two choices
  (`docs/demo/img/compare-changed-on-disk.png`). A file renamed on disk stays open under
  its new name, and a deleted one is shown struck through.
- **File operations** in the palette: **New File…** (type `accounts/ledger.ex` to create the
  folder too), **New Folder…**, **Rename…**, **Move to Trash** and **Delete Permanently…**. They
  act on the selected entry in Files, or on the open file. Move to Trash sends it to the
  Recycle Bin with an Undo (see "Delete to the Recycle Bin and Undo" below); Delete
  Permanently says how many files and folders it removes and asks first
  (`docs/demo/img/delete-confirm.png`). Right-click an entry for the same commands
  plus **Reveal in File Manager**, **Copy Path**, **Copy Relative Path** and, for a changed
  file, **Open Changes** (`docs/demo/img/files-context-menu.png`).
- **The navigator's tabs are icons** (Files, Application, Search, Tests, Changes,
  Packages); hover one for its name and shortcut. The open one's name is written next to
  them.
- **Reopening a project puts you back where you were**: the same files in the same order,
  the active one in front, each with its cursor, selection and scroll position, the same
  navigator tab, bottom panel and expanded folders. Iridis saves this about a second after
  you change something, and when you quit.
- **Git** (also in restricted mode: Iridis reads the repository itself and never runs `git`
  or writes to `.git`):
  - The status bar shows the branch (or the commit when detached, "no commits" for a new
    repository), an operation in progress such as **REBASING**, ahead/behind counts, and
    how many files changed. Click it to see the changes.
  - Files shows changed files in colour with a letter (M modified, A added, U untracked,
    D deleted, R renamed, C conflict) and a dot on folders that contain changes
    (`docs/demo/img/git-files-badges.png`).
  - **CHANGES** (Ctrl+Shift+G) lists every changed file with git's two status letters
    (staged, then unstaged) (`docs/demo/img/git-changes.png`). Click one for its diff; right-click for the staged diff, the
    file, or Files. Staging and committing stay in your terminal.
  - Open files show coloured bars next to the line numbers (green added, blue modified, red
    mark where lines were deleted) and marks in the scrollbar; they follow your typing.
    Click a bar for the diff at that place; **Go to Next Change** (Alt+F5) and **Go to
    Previous Change** (Shift+Alt+F5) jump between them.
  - The diff view (`docs/demo/img/git-diff.png`) shows the index against your file
    (unsaved edits included) side by side or unified, with **Copy as Patch** and **Open
    File**; Esc closes it. **Git: Open Staged Changes** shows `HEAD` against the index.
- **Packages** (the box icon, or **Search Hex Packages** / **Add Dependency…** in the
  palette): type to search hex.pm (`docs/demo/img/hex-search.png`). Each row says whether
  the package is already in your project. With an empty search box the list shows your
  declared dependencies, with buttons to open their source in `deps/` and their docs on
  HexDocs. Every list says when its data was fetched, and when you are offline it says it
  shows older data.
  - Click a package for its description, licences, links and downloads, then choose the
    release (retired and pre-releases are marked), the requirement (checked as you type;
    **Exact** pins it), `only:` environments, **Runtime**, and, in an umbrella, which app's
    `mix.exs`. **Preview Change** shows exactly what changes in `mix.exs`
    (`docs/demo/img/hex-add-preview.png`). Preview Change, **Add Dependency** and **Cancel**
    sit in a bar at the bottom of the view that does not scroll, so the button is always in
    view after the preview (`docs/demo/img/hex-add-footer.png`). If the package is already declared it shows you
    where; if your `deps` is built in a way Iridis will not edit, it gives you the line to
    copy and points at the places it could go.
  - **Add Dependency** (trusted folders only; in restricted mode the button offers to trust
    the folder) makes the edit in the open `mix.exs` as one undoable change and saves it,
    or writes the file if it is not open. Unsaved edits in `mix.exs` are saved first. It
    then runs `mix deps.get` through the job queue, and the editor area shows the fetch:
    the command, its state ("Queued", "Waiting for Mix", "Running `mix deps.get` in …"),
    elapsed time, **Cancel**, and the output as it arrives
    (`docs/demo/img/fetch-running.png`). It never compiles.
    - **When it succeeds**, it lists what changed in `mix.lock` ("+ ex_doc 0.40.5",
      "~ jason 1.4.4 → 1.4.5"), with **Show mix.lock diff** for the exact text. Each
      installed package has **Open source** and **Docs**, and **Compile** is offered as a
      separate step (`docs/demo/img/fetch-resolved.png`, `docs/demo/img/fetch-lock-diff.png`).
      Expert, the Application view and PACKAGES pick up the new dependency.
    - **When it fails or you cancel it**, "Undo the change" offers **Restore mix.exs (undo
      the added dependency)** and **Restore mix.lock**. A file is only offered for restore
      if nothing but this operation changed it (`docs/demo/img/fetch-failed-rollback.png`,
      `docs/demo/img/fetch-restored.png`). If you or another tool changed it since, it says
      so, shows what changed, and leaves it alone (`docs/demo/img/fetch-rollback-conflict.png`).
      Downloaded files are listed and kept, never deleted. Nothing is restored unless you
      click.
    - Escape or × hides the fetch. **Show Dependency Fetch** in the palette brings it back
      until the next one.
  - **Removing a dependency** (trusted folders only). Use the **−** box icon at the end of an
    INSTALLED row, right-click the row and choose **Remove Dependency…**
    (`docs/demo/img/hex-remove-menu.png`), or **Remove…** at the top of a declared package's
    view (`docs/demo/img/hex-package-remove.png`). The editor area then shows the removal
    before anything changes (`docs/demo/img/hex-remove-confirm.png`):
    - **Change to mix.exs:** the exact edit. Usually that is one deleted line. Comments
      stay, and so do the other entries, byte for byte. In an umbrella, **From** picks
      which app's `mix.exs`. If your `deps` is built by code (`if`, `++`, a helper), nothing
      is edited, and buttons take you to the declaration to remove it by hand.
    - **Use in project code:** how many references to the package's modules your code
      has, in which files, and the first five places (click one to open it). If there are
      any, the button says **Remove Anyway**.
    - **mix.lock:** whether another dependency still needs it, so it stays locked
      (`docs/demo/img/hex-remove-still-needed.png`), or which entries
      `mix deps.unlock --unused` should drop.
    - **Also delete deps/<name>** runs `mix deps.clean <name>` afterwards
      (`docs/demo/img/hex-remove-clean.png`). It is offered only when nothing else
      needs that folder. Otherwise `deps/` is left as it is.
    - **Remove Dependency** edits `mix.exs` (one undoable change, saved) and runs
      `mix deps.unlock --unused` through the job queue. The fetch view then shows the
      `mix.lock` changes (`docs/demo/img/hex-removed.png`). If the command fails or you
      cancel, **Restore mix.exs (put the dependency back)** and **Restore mix.lock** follow
      the same rules as for adding. Removing never needs the network.
- **Editor.** Tabs show a dirty dot for unsaved changes, and undoing back to the saved
  text clears it. Middle-click a tab to close it. Highlighting uses tree-sitter in three
  modes:
  - Elixir for `.ex` and `.exs`.
  - HEEx for `.heex`, and inside `~H` sigils.
  - Plain text for everything else.

  The editor has line numbers, indent guides, undo/redo, multi-cursor (Ctrl+Alt+↑/↓) and
  search (Ctrl+F). Long lines don't wrap.
- **Elixir editing.** In `.ex`/`.exs` files:
  - **Breadcrumbs** above the editor show where the cursor is: file › module › `function/arity`
    › clause *n* of *m* and its head (`docs/demo/img/breadcrumbs.png`). They follow typing.
  - **Bracket matching**: the pair around the cursor is framed (`( [ { <<`, `do`/`fn` … `end`).
  - **Toggle line comment**: Ctrl+/ adds or removes `# ` on the selected lines.
  - **Auto-pairing** of `( [ { " '` (not inside strings and comments), and **indentation**
    after `do`, `fn`, `->`, `else`/`rescue`/… and opening brackets.
  - **Folding** of modules, functions, `fn`, multi-line lists/maps and heredocs (gutter
    arrows; Fold All / Unfold All in the palette).
- **Large files** open fast: a 10k-line file shows highlighted in ~10 ms and a 50k-line file
  in ~12 ms (Linux software rendering); the rest of a big file is parsed in the background
  and gets highlighting a moment later.
- **Unsaved work survives a crash.** Unsaved text is snapshotted about once a second. If
  Iridis is killed or crashes, the next start asks to **Restore**, **Discard** or **Decide
  Later** (`docs/demo/img/recovery-dialog.png`). Restore puts the text back unsaved; Undo
  returns to the file on disk. "Restore Unsaved Changes…" in the palette asks again.
- **Saving is safe.** Ctrl+S saves. If the file changed on disk since you opened it, Iridis
  asks whether to **Overwrite**, **Reload from Disk** or **Cancel**. It never overwrites a
  file silently. Closing a tab or the window with unsaved changes asks first.
- **Quick open** (Ctrl+P) does fuzzy file search. Matches in the file name rank above matches
  spread over the path, and typing stays fast on projects with tens of thousands of files.
  It works as soon as the window opens, before you open a file.

  ![Quick open](../demo/img/quick-open.png)
- **Command palette** (Ctrl+Shift+P or F1) lists every command with its shortcut, and matches
  aliases: try `theme`, `outline`, `perf`, `trust`, `repl` or `console`. A row found through
  an alias shows that alias in grey ("— repl").
- **Commands that can't run yet are greyed, not hidden.** They say why on the row: **Open
  IEx** says "Trust this folder to run project code" in restricted mode, and "Comes with the
  runtime console (not in this build)" once trusted. Pressing Enter on one shows the reason in the
  status bar.

  ![Palette: "repl" finds Open IEx, disabled in restricted mode](../demo/img/palette-alias-disabled.png)
- **Application view.** The second navigator tab, APPLICATION, implements spec §3.2 (NV-01).
  - Its tree is applications → Modules / Tests → modules → `function/arity` with clause
    counts → clauses. An umbrella lists each app under `apps/`, and modules outside every
    app go under "Other files".
  - The line under the header says where the apps come from. **Provisional · read from
    files** means Iridis read `mix.exs` without running it, in restricted mode or before
    Mix answers. An app marked "guessed" has a name, paths or dependencies that weren't
    written literally (hover for which). In a trusted folder, Mix reads the project in the
    background ("Reading project with Mix…",
    `docs/demo/img/application-view-probing.png`), and the line becomes **Mix · dev**.
    Saving `mix.exs`, `mix.lock`, a config file or `.tool-versions` reads it again.
  - If Mix can't load the project, a warning says why, with **Show details** (Mix's output)
    and **Retry**; the apps read from files stay
    (`docs/demo/img/application-view-probe-failed.png`). A folder without `mix.exs` offers
    to open the subfolders that have one.
  - The tree comes from the workspace index (the one Go to Symbol uses), so it is there
    about 30 ms after the first file shows on a small project and ~60 ms after on
    phoenix-with-deps (1,262 modules, 6,818 functions). `deps/` is not listed.
  - Click a module to open it: its functions appear with arity and clause counts, and a
    function with several clauses opens to one row per clause head
    (`docs/demo/img/c03-library-tree.png`). A module shows its file name only when the
    name doesn't imply it.
  - **Filter** (the field under the header, or Ctrl+F in the view): type part of a module
    or function name. `acc.dep` finds `SampleBank.Account.deposit/2`
    (`docs/demo/img/c03-filter.png`).
  - **Keyboard:** Ctrl+Shift+A focuses the view; Up/Down move; Right opens an entry or
    moves into it; Left closes it or goes to its parent; Enter opens the source; Escape
    clears the filter.
  - An umbrella lists each app under `apps/` (`docs/demo/img/c03-umbrella.png`).
  - Entries are **syntactic**: they come from parsing, not compilation. In a trusted
    folder, once Expert has built the project, functions and modules that macros made
    (and the source doesn't show) appear in italics with a **macro** tag; they open at the
    macro call (`docs/demo/img/c03-macro-functions.png`).
  - Nested modules, `defprotocol`, and `defimpl` (shown as `Proto.Type`) are listed as parsed.

    ![Application view: a module open, a function with two clauses](../demo/img/c03-library-tree.png)
- **Go to symbol** (Ctrl+Shift+O or Ctrl+T) does fuzzy search over modules and functions.
  `sbad` finds `SampleBank.Account.deposit/2`.
- **Find in Project** (Ctrl+Shift+F, or the navigator's third tab, SEARCH) searches every
  file of the folder, including unsaved text in open tabs.
  - Results stream in as they're found, grouped by file. Click a line to jump to it.
  - The buttons in the search field turn on **Aa** (match case; when it is off, an
    all-lowercase query ignores case and a query with a capital letter matches case exactly), **W** (whole word) and **.\*** (regular
    expression).
  - **Files to include** takes globs such as `lib/**, *.ex`.
  - `deps/` is skipped unless you tick **Include deps/**. `_build/` and `.git` are always
    skipped.

  ![Project search](../demo/img/project-search.png)
- **Replace in Project.** Type a replacement, then **Preview Replace**. Each change shows
  the old text struck through in red and the new text in green. Every change has its own
  checkbox, and each file has a checkbox for all of its changes. **Replace N** applies the
  ticked changes.
  - Open files change in the editor, unsaved. One Ctrl+Z undoes all of a file's
    replacements.
  - Closed files are written to disk.
  - A file that changed after the search is not touched. It is listed at the top with the
    reason, for example "changed on disk since the search". Search again to include it.
  - With `.*` on, `$1` and `${name}` in the replacement insert capture groups.

  ![Replace preview](../demo/img/project-replace-preview.png)
- **Status bar.** It shows:
  - project, file path and line:column
  - language
  - trust state: **Restricted** or **Trusted** (see "Restricted Mode and trust")
  - Elixir toolchain: version and OTP release, or "Elixir not found". In a trusted folder it
    is checked by running Elixir in the background (it never blocks the UI). In restricted
    mode it is the version found on `PATH`, marked "(not verified)".
- **Language features (trusted folders, Expert).** The first time, Iridis asks before it
  downloads Expert (the download is checked against its published SHA-256). After that,
  Expert starts in the background when you open a trusted folder. The status bar shows
  what it is doing: *starting*, the step it is busy with (for example *Building
  sample_bank*), *ready*, or *crashed: restarting in N s*. Click it for details and a
  **Restart Expert** button. Editing never waits for Expert.
  - **Diagnostics.** Save a file and errors and warnings appear as squiggles, with an icon
    in the gutter. Hover a squiggle for the message. **Problems** (Ctrl+Shift+M, or click
    the error/warning counts in the status bar) lists them per file. Click one to jump
    there. While you type, squiggles move with the text, and those on text you changed
    disappear. A file you have edited since Expert checked it is marked "edited since
    Expert checked it".

    ![Squiggles, gutter icons and the Problems list](../demo/img/c04-diagnostics-problems.png)
  - **Hover.** Rest the mouse on a function or module to see its documentation and spec
    (Ctrl+K Ctrl+I at the cursor).

    ![Hover documentation](../demo/img/c04-hover.png)
  - **Completion** opens as you type a name or after `.` (Ctrl+Space to open it
    yourself). Use ↑/↓, Enter or Tab, and Esc. Items narrow on every keystroke, with the
    same fuzzy matching as Go to File. Inserting a function fills in its arguments and
    selects the first one.

    ![Completion after Money.](../demo/img/c04-completion.png)
  - **Go to definition**: F12, or Ctrl+click a name, including into `deps/` and Elixir's
    own source. **Alt+Left** goes back.

    ![F12 on JasonV.encode_to_iodata! opens deps/jason_v](../demo/img/c04-definition-into-deps.png)
  - **Find references**: Shift+F12 lists every use in the **References** tab of the bottom
    panel, grouped by file. Click one to jump there.

    ![References](../demo/img/c04-references.png)
  - If Expert crashes, Iridis restarts it after a short wait (longer each time, up to 15 s;
    it stops after 5 crashes in a row). The details show the reason and Expert's last
    output.

    ![Expert status after a crash](../demo/img/c04-expert-status-crash.png)
- **Formatting** (trusted folders; `.ex`, `.exs`, `.heex`). **Format Document**
  (Shift+Alt+F) formats the file with the project's own formatter: `.formatter.exs`,
  umbrella `subdirectories`, `import_deps` and plugins. The change is one edit, so one
  Ctrl+Z undoes it. The cursor stays on the code it was on, and the view does not jump.
  **Format Selection** (Ctrl+K Ctrl+F) formats only the selected lines, or the cursor's
  line. The status bar says what changed and who formatted it: Expert when it is ready, or
  a short `mix format` run (about half a second) while Expert is still starting.

  ![Format Document: five changes, by Expert](../demo/img/c07-format-document.png)
  ![Format Selection: only line 13 changed](../demo/img/c07-format-selection.png)

  - **Format on save** is off by default; turn it on with **Toggle Format on Save** in the
    palette (it is remembered). Ctrl+S then formats and saves, and the stale-tests run (if
    on) runs once, on the formatted file. If the file cannot be formatted (it doesn't parse,
    a dependency the formatter imports is not fetched, a plugin is not compiled), it is
    saved as you typed it, and the status bar says why. **Show Formatter Output** in the
    palette shows the formatter's full message. Save All does not format.

    ![Saved without formatting: the file does not parse](../demo/img/c07-format-on-save-unparsable.png)
  - Formatting never compiles your project. If `.formatter.exs` uses a plugin from a
    dependency that isn't compiled yet, run **Mix: Compile** first.
- **Tests (ExUnit).** The navigator's fourth tab, **TESTS**, lists the project's tests:
  app → test file → module → `describe` → test.
  - The tree is read from the test files as soon as the folder opens, before any run and in
    restricted mode too ("from source"). Tests ExUnit generates (a `for` loop, `doctest`) show
    a placeholder, "generated: names known after a run", until a run names them; they then
    appear labelled **runtime**. After a run the badge says **source + last run**, each test
    shows its result and duration, and modules, describes and files show the worst result
    below them. Results that came from an older version of the file say "outdated".

    ![Tests before a run](../demo/img/tests-navigator-before-run.png)
    ![Tests after a run: one failure, runtime-discovered doctests](../demo/img/tests-navigator-after-run.png)
  - **Run** from the header (**Run All**, **Rerun Failed**, **Stop**), from a row's ▷ button
    or its right-click menu, from the palette (**Run All Tests**, **Run Test at Cursor**,
    **Run Tests in Current File**, **Rerun All Failed Tests**, **Rerun Last Test Run**,
    **Stop Test Run**), or from the **gutter**: test files show an icon on each module,
    `describe` and test line (▷ never ran, then the result), and clicking it runs that line.
    If files are unsaved, Iridis offers **Save All and Run**, **Run Without Saving** or
    **Cancel** first.

    ![Gutter markers; the RUN dock shows the exact command a gutter click ran](../demo/img/tests-gutter-run.png)
  - Results stream in while the run goes: a 5,000-test suite updates the tree at frame rate
    without slowing typing. The status bar shows progress, then "Tests: N failing" or "all
    passed"; click it to open the run.
  - In restricted mode every run action is greyed with the reason ("Trust this folder to run
    project code").

    ![Run All disabled in restricted mode](../demo/img/tests-run-disabled-untrusted.png)
  - **Test results.** Click a failed test to open **TEST RESULTS** in the bottom panel: the
    test, its file and line (click to open), duration and seed; the assertion's code; the
    **left** and **right** values (ExUnit's words) with the parts that differ highlighted;
    the stack frames (your project's frames bold and clickable, dependency frames clickable
    when the file exists, Elixir/OTP dimmed); the log and console output captured while it
    ran. **Rerun test (seed N)** and **Rerun original run** reuse the seed (hover for the exact
    command); **Copy reproduction** copies `cd … && MIX_ENV=test mix test … --seed N` for a
    terminal. **Rerun All Failed** is at the top.

    ![Failure panel with a struct diff](../demo/img/tests-failure-panel.png)
  - **Stale tests on save** (the checkbox in the TESTS header, or **Toggle Stale Tests on
    Save** in the palette) runs `mix test --stale` a moment after you save an `.ex`/`.exs`
    file. It is **off by default**, only works in trusted folders, never gets in the way of a
    run you start (yours goes first), and stays on after a restart once you turn it on.
    Results of these runs are marked "stale run" in the tree.

    ![Stale on save, still on after a restart](../demo/img/tests-stale-setting.png)
- **RUN dock.** The bottom panel's **RUN** tab (a dot while something runs) lists the test runs
  and Mix tasks of this session, newest first. The selected one shows the exact command
  (**Copy**), the folder it runs in and its build directory, its state and elapsed time, a
  **Cancel** (queued) or **Stop** button, and its output (the start of very long output is cut,
  and a line says how much). Finished entries keep the exit code, duration, time spent queued
  or waiting for Mix, the Elixir/OTP version and the names (not values) of the environment
  variables Iridis set.
  - Runs and Mix tasks that need the same build directory wait their turn ("Queued").
  - If another `mix` (for example in a terminal) holds the build directory, the run says
    **Waiting for Mix (the build directory held by process N)** until it gets it.
  - While your build or tests run, Expert steps back ("Expert yields to your build"), so
    completion may be a little slower until it ends.

    ![Waiting for a mix compile started in a terminal](../demo/img/run-dock-waiting-for-mix.png)
- **Mix commands** (trusted folders, palette): **Mix: Compile**, **Mix: Get Dependencies**
  and **Mix: Run Task…** (type a task and its arguments, for example `ecto.migrate` or
  `hex.outdated`). They run in the RUN dock through the same queue, from the umbrella app of
  the open file when there is one, and offer to save unsaved files first.

  ![mix compile in the RUN dock](../demo/img/run-dock-mix-compile.png)
- **Warm-up on open** (opt-in, trusted folders only; palette **Warm-Up on Open…**). When on,
  opening a project fetches missing dependencies and compiles it at low priority in the
  background, so your first Run or test finds it built (`docs/demo/img/warm-settings.png`).
  The dialog also has "Also compile the test environment", "Fetch missing dependencies" and
  a per-folder choice: use the setting, always, or never.
  - The status bar says what it is doing ("Warming up: compiling (dev)…") and then "Warmed
    up (dev) in 22.7 s" (`docs/demo/img/warm-compiling.png`, `docs/demo/img/warm-done.png`).
    A failure stays there as a warning that opens the output. Click the item to see the job.
  - Warm-up jobs are muted rows in the RUN dock ("Warm-up: compile (dev)", "Running at low
    priority"). **Cancel warm-up** stops all of it (`docs/demo/img/warm-run-dock.png`).
  - **Your own Run or test always goes first.** A run started during a warm-up says
    "Queued (next) · the warm-up finishes or makes way for it". The warm-up then either
    pauses ("Paused for your build") or, when it is nearly done, finishes at normal
    priority, whichever gets your run going sooner.
- **Terminal, run configurations and stack-frame links** (C-06; ADRs 0410–0415):
  - **Ctrl+`** (or **Show Terminal** in the palette) opens the **TERMINAL** tab. In a
    trusted folder a shell starts in the project folder with the project's Elixir and
    Erlang first on `PATH` (PowerShell 7 if installed, else Windows PowerShell, else
    `cmd.exe`). **+ Terminal** or **Ctrl+Shift+`** opens another tab; × closes one (and
    stops what runs in it). Ctrl+` again hides the panel when the terminal has focus.
  - Full-screen programs work (try `vim` or `less` from Git for Windows, or `edit`).
    Select with the mouse (double-click: word, triple: line, Alt+drag: block),
    **Ctrl+Shift+C** copies, **Ctrl+Shift+V** or Shift+Insert pastes, Ctrl+Shift+A selects
    all. The wheel scrolls the history (Shift+PageUp/PageDown/Home/End too); a badge
    shows where you are, and once more than 10,000 lines went by it says "older output
    dropped".

    ![A stack trace in the terminal; Ctrl+click opened the frame at money.ex line 23](../demo/img/terminal-link-open.png)
  - **Links:** in a terminal, Ctrl+click `lib/foo.ex:12`, `(app 0.1.0) lib/x.ex:3: Mod.fun/2`,
    `deps/...` or `(stdlib 8.1.3) erl_eval.erl:1048` frames (they underline while Ctrl is
    held). In the RUN dock and the CONSOLE's app output they are underlined: a plain click
    opens them. Project files open for editing; dependency, Elixir and OTP sources open
    read-only, and the status bar says which.

    ![Frames underlined in the RUN dock's output of a Mix task](../demo/img/run-dock-links.png)
  - **Run Configurations…** (palette, or the button in the TERMINAL tab): name a Mix task,
    an IEx session (`iex -S mix …`) or a program, with a folder and environment variables.
    A variable whose name or value looks like a credential (TOKEN, SECRET, PASSWORD, `_KEY`,
    `user:pass@` in a URL) is ticked **secret**: its value is masked, never saved, and asked
    for once per session when you run it. **Run** starts it in its own tab with **Stop** and
    **Restart**; Mix tasks wait for other builds of the project first.

    ![The run configuration editor with a secret variable](../demo/img/terminal-run-config.png)
  - **Restricted Mode:** in an untrusted folder the TERMINAL tab starts nothing by itself.
    **Start Terminal** gives you your own shell, without Iridis's toolchain `PATH`, marked
    "untrusted"; run configurations are disabled. Revoking trust stops the terminals started
    while it was trusted.

    ![The TERMINAL tab in an untrusted folder](../demo/img/terminal-untrusted.png)
- **Running your app and looking inside it** (trusted folders; palette **Run**, **Run in
  IEx**, **Run Plain (without the runtime helper)**, **Show Runtime**, **Stop App**):
  - **Run** starts `mix phx.server` (Phoenix projects) or `mix run --no-halt` with a small,
    read-only Iridis helper loaded into the VM. **Run in IEx** starts `iex -S mix` in the
    **CONSOLE** tab, in the same terminal as the TERMINAL tab (below): type at the prompt,
    use the arrow keys for history, Ctrl+C, select with the mouse, copy with Ctrl+Shift+C,
    paste with Ctrl+Shift+V, Ctrl+click a `lib/x.ex:12` frame to open it. **Run Plain** starts the same command without the helper. The
    CONSOLE tab shows the app's output (a dot while it runs), with Stop and Detach (detach
    removes the helper and leaves the app running).

    ![IEx in the CONSOLE tab; above it, a child restarted after it was killed from IEx](../demo/img/runtime-restart-badge.png)
  - **Show Runtime** (or **Runtime** in the CONSOLE) opens the runtime view in the editor
    area. The header shows the run's state with a coloured dot, the node name (or
    "distribution disabled"), the OTP, ERTS and Elixir versions and the uptime. If the
    helper could not attach, a banner says why, and the app keeps running.
  - **Supervision** lists the running applications and their supervision trees. Click an
    arrow, or double-click a row, to open a supervisor. Very large supervisors ask before
    listing ("N children: confirm to list") and show the first 500 ("… N more"). Children
    that restarted since the last refresh get a "↻ n" badge (hover it for the previous PID).
    Rows that changed are tinted. **Refresh** updates what is open. Nothing refreshes by
    itself.

    ![Supervision tree](../demo/img/runtime-supervision.png)
  - **Processes** lists up to 2,000 processes: name, PID, current function (click it for
    the source), memory, mailbox and reductions. Search by name, PID or function. The
    table loads when you open the tab and on Refresh, never in the background.

    ![Process table](../demo/img/runtime-processes.png)
  - **Nodes** shows this VM's node and the nodes connected to it
    (`docs/demo/img/runtime-nodes.png`). Iridis never starts distribution or connects to a
    node itself.
  - Select a process for its details, then **Inspect State** for a bounded, read-only
    snapshot of its state. Open nested values with the arrows, "load" the parts that were
    cut, or **Expand all**. Values under secret-looking keys (password, token, api_key…)
    are masked: "N values masked (best-effort)". **Reveal** shows them for this snapshot
    only. Snapshots are never written to disk or to the log. **Open Source** (and the
    "source" links) opens the module's file at its definition. Elixir and OTP sources open
    read-only.

    ![State inspector with masked values](../demo/img/runtime-inspector-masked.png)

    Open Source on `OtpLab.Vault`: `docs/demo/img/runtime-open-source.png`.
  - In a folder you have not trusted, the Run buttons are disabled and offer **Trust
    Folder…** (`docs/demo/img/runtime-untrusted.png`).
- **About / Performance** (palette) shows startup timings, project-walk timings, the
  Application view's last build (modules, functions, time), and where the log file is.

## Refactoring (C-19)

Rename and restructure Elixir code with a preview of every file it changes, applied as one
step that one Undo puts back, file moves included. It works in restricted mode too: nothing
runs, Iridis only reads and writes your files.
- **Rename** the module, function or variable under the cursor: **Shift+F6 (or F2)**, **Rename…**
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
- **Restructure** with **Ctrl+.** (Refactor This…, `docs/demo/img/c19-refactor-this.png`),
  the right-click **Refactor ▸** submenu, or the palette. The list puts what applies at the
  cursor first and says why the rest do not:
  - **Convert Pipe to Nested Calls** (`docs/demo/img/c19-pipe-preview.png`) and **Convert to
    Pipe**, laid out as `mix format` would;
  - **Extract Function…** (select statements or an expression; the variables it uses
    become parameters);
  - **Inline Variable**;
  - **Extract Module Attribute…** (select a literal);
  - **Introduce Alias** (cursor on `A.B.C`).

Please check on your PC:
1. In the `phoenix-with-deps` fixture (`cargo xtask fixtures fetch phoenix-with-deps`) or any Phoenix app, open
   `lib/hexpm/accounts/organizations.ex`, put the cursor on `Organizations` in the
   `defmodule` line, press **Shift+F6** and type `Teams`. Look through the preview, **Apply**,
   then check that `mix compile --warnings-as-errors` passes. Then **Undo**: `git status`
   is clean again.
2. Rename a function that has unsaved edits in its file: after **Apply**, the tab has no
   unsaved dot; after **Undo**, the dot and your edits are back.
3. **Ctrl+.** on a `|>` line: **Convert Pipe to Nested Calls**, then **Convert to Pipe**
   gives the original back.
4. Tell us what IntelliJ's refactoring dialog does that this does not.

## Macro viewer

**Ctrl+Shift+X** (or *Macro Viewer: Toggle* in the palette) opens a panel to the right of
the editor. It shows the Elixir code a macro generates, and follows the cursor and your
unsaved edits.

- **At a call.** Put the cursor on a macro call, for example `use ShopWeb, :controller`,
  `schema`/`embedded_schema`, `field`, a `test`, or your own macro. The panel shows the
  call's expansion with the module's real aliases, imports and requires. By default it
  shows *the macro's own layers*: the macros its code uses are expanded, but the Kernel's
  (`def`, `if`) are not. Use the header buttons, or the palette's *One More Level*, *One
  Level Less* and *Expand Fully*, to step through `expand_once` levels.

  ![Call site](../demo/img/c18-call-site.png)

- **While writing a macro.** Put the cursor inside a `defmacro`, or inside a function with
  a `quote` in a module that defines macros (Phoenix's `def controller do quote do …`). The
  panel picks a real call of that macro from the project. *Example Call* lists the calls;
  click one, or type your own call in the box. Edit the macro's `quote` body, and the
  panel follows as you type: each key's expansion shows up a frame or two later, with no
  wait for you to stop typing. You don't need to save.
  - Each `unquote(...)` that produced output is framed in the editor. Point at it to light
    up what it produced in the panel, or point at output in the panel to light up its
    `unquote`. The footer names the unquote and its line.

  ![Authoring: an unquote and its output](../demo/img/c18-authoring-hover.png)

  ![Editing Phoenix's controller/0 live](../demo/img/c18-phoenix-authoring.png)

- **Hygiene.** Variables the macro introduced are underlined blue: the caller can't see
  them. Variables from the caller are green, and `var!` (the macro reaching into the
  caller) is amber. Point at one to see its module and counter. Aliases tell you the
  module they resolved to.

  ![Ecto embedded_schema with hygiene](../demo/img/c18-schema-hygiene.png)

- **Errors.** A macro that raises, or generates code that doesn't compile, shows an error
  card with the message, a link to the line, and the top stack frames. That line is
  underlined in the editor. The last good expansion stays, dimmed.

  ![A macro that raises](../demo/img/c18-error.png)

- **Where it runs.** Expansion runs your project's macros, so it needs a trusted folder.
  In restricted mode the panel says so and offers **Trust Folder…**; nothing runs
  (`docs/demo/img/c18-untrusted.png`). It also needs a compiled project (`_build`); if
  there isn't one, the panel offers **Compile**.
  - The code runs in a separate *scratch* Elixir VM started for this purpose, never in
    your running app. Its status shows in the panel's footer.
  - An expansion that takes longer than 5 seconds is stopped, and the VM restarts by
    itself. *Restart the Scratch VM* in the palette also restarts it.
- **What to check:**
  - In `sample_project`, put the cursor in `defconst`'s `quote` in
    `lib/sample_bank/macros.ex`. Point at `unquote(name)`, then change `unquote(value)` to
    `-unquote(value)` and watch the panel follow.
  - In a Phoenix app, put the cursor on `use MyAppWeb, :controller` and step one level at
    a time.

## Debugger (DBG-10)

Breakpoints, a non-stop view of every paused process, stepping, and values right in the
code. The debugger is Iridis's own engine inside your app's VM (OTP 29's native
debugger), so it needs Elixir on **OTP 29 or newer** and a trusted folder.
- **Breakpoints:** click left of a line number, or press **F9** on the line. The dot shows
  what the VM made of it:
  - a red dot: verified;
  - a red dot with a notch: moved to the next line that can stop, which shows a small ring
    (the tooltip names it);
  - a grey ring: unverified, with the reason in its tooltip
    (`docs/demo/img/dbg10-gutter-tooltip-dark.png`);
  - an amber dashed ring: on its way, or waiting for its module to load. A breakpoint set
    before Debug waits like this while the app starts, without an error in the status bar
    (DBG-13).

  Right-click a dot to edit it (`docs/demo/img/dbg10-breakpoint-editor-dark.png`). The
  condition, log message and hit count fields are there, but stay disabled until the
  engine supports them.
- **Start:** the **Debug** button (the bug) next to Run, **Debug** in a run
  configuration, or the palette's *Debug App*. This starts `mix phx.server` (or your run)
  with the debugger on. On OTP 27/28, the Debug view says so and offers **Open
  Toolchain…** (`docs/demo/img/dbg10-needs-otp29-dark.png`). In restricted mode nothing
  runs (`docs/demo/img/dbg10-untrusted-dark.png`).
- **When a process stops** (`docs/demo/img/dbg10-stopped-dark.png`, `-light.png`):
  - the editor opens its line with a blue band and arrow;
  - the bottom **Debug** view lists **Paused Processes**, by registered name or initial
    call, with how long each has been paused;
  - the **Call Stack** shows your frames first, collapses dependency and OTP frames
    ("12 frames in Phoenix, Plug"), and labels generated ones;
  - **Variables** shows values in Elixir syntax as a tree that opens lazily (a 10,000-item
    list opens instantly).
  - Values also show at the ends of lines in the editor. Click a frame to open its source;
    dependency and OTP sources open read-only.
- **Non-stop:** other requests keep running. When another process pauses, the status bar
  and the panel say so, and its row gets a dot. Your selection stays where it is
  (`docs/demo/img/dbg10-two-paused-dark.png`).
- **Stepping** (`docs/demo/img/dbg10-step-dark.png`): **F10** Step Over, **F11** Step
  Into, **Shift+F11** Step Out, **Ctrl+F10** Run to Cursor (also in the editor's
  right-click menu, `docs/demo/img/dbg10-context-menu-dark.png`, and
  `docs/demo/img/dbg10-run-to-cursor-light.png`).
  - **F5** continues the selected process (or starts Debug).
  - **Shift+F5** stops the app; **Detach** (toolbar) leaves it running without the
    debugger.
  - While a step runs, the stack says "Running Step Over…".
  - A Step Into that enters a GenServer call continues in the server process. Iridis
    selects that process, says "Step Into continued in …", and badges its row "from step".
- **Evaluate, watches, conditions and log points** (DBG-05). These run code from your
  folder, so they need it trusted. Hit counts work everywhere.
  - Type an expression in the line under the Debug view's tabs and press Enter. It runs
    in the selected frame, in a separate process, so the paused process is not touched.
    The **Console** tab keeps each result or error, and the log points' messages
    (`docs/demo/img/dbg05-console-dark.png`).
  - **Watches** tab: expressions evaluated in the top frame at every stop
    (`docs/demo/img/dbg05-watches-light.png`).
  - A result or a watch value with parts opens as a tree: click its row (DBG-13). Its
    levels open at once. "… 400 more" and cut parts load from the paused process when
    clicked.
  - Right-click a breakpoint's dot to edit it:
    - **Condition:** stop only when it is true. The dot gets an `=`.
    - **Log Message:** log `#{expr}` and keep running. The dot becomes a diamond, and
      the messages go to the Console tab.
    - **Hit Count:** From hit, Only hit or Every N.
    - A condition that fails stops the process and says why. The dot shows `!`, and the
      error is in its tooltip and the Breakpoints tab.
  - Passwords and tokens stay `*****` in results, watches and log lines.
- **Not yet** (shown greyed out, waiting for the engine): Pause, Mailbox and Callers
  (DBG-07), History.
- **IntelliJ keys instead:** add these lines to `keymap.txt` (*Open Keymap File*):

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

Please check on your PC:
1. In `fixtures/phoenix` (trusted, OTP 29), set a breakpoint on line 7 of
   `lib/shop_web/controllers/product_controller.ex` and press **F5**. Open
   http://localhost:4000/products: the browser waits, and Iridis shows the stop.
2. Press **F10** twice: the band moves to line 9, then line 11, and `products` appears at
   the end of line 7. Then press **F5**: the page loads.
3. Reload the page in two browser tabs: two processes are paused, and the second is
   announced without taking your selection.
4. Tell us how this compares with IntelliJ's or Visual Studio's debugger: what is missing,
   what is in the way, and how quickly each stop and step appears.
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
11. Tell us how the console, the watches and the breakpoint editor compare with IntelliJ's
    Evaluate Expression, Watches and breakpoint conditions and log points.
12. Stop the app, keep a breakpoint on line 7 and press **F5**. While Mix starts, the dot
    is an amber dashed ring and the status bar shows no "no such module" message. Once the
    app is up, the dot turns red.
13. While paused, evaluate `Enum.to_list(1..500)` and click its row. It opens with `[0] 1`
    to `[99] 100` and "… 400 more". Click that row: 100 more load. Add the watch
    `conn.req_headers`; at the next stop click its row to open the headers.
14. Stop at line 9, click line 11 and press **Ctrl+F10**. Line 6 still shows
    `_params: %{}` at its end (`docs/demo/img/dbg13-inline-after-click-dark.png`). If it
    is ever missing, tell us what you did just before.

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
  in your other modules shows a notice instead, also when the module loaded just before
  the raise (DBG-13).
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
2. Start Debug, open http://localhost:4000/products and click **Keyboard**. The catalog's
   Agent stops at line 33, not the request: the request is waiting for it.
3. Open the **Callers** tab. The request process counts down from 5 s with a bar. Press
   **Hold** before it runs out, wait 10 seconds, then continue: the page loads. Without
   Hold, the same wait ends with the request crashing on its timeout. Try it.
4. Paused again, click **Mouse** in a second browser tab. The **Mailbox** tab lists one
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
   **F9** and press **F5**. Open http://localhost:4000/products/new: it stops on
   line 17.
2. Press **F10** three times: the band moves to 18, 19 and 20. Lines 17, 18 and 19 end
   with `→ #Ecto.Changeset<…>`, and the Variables tab lists `|> Changeset.cast`,
   `|> Changeset.validate_required` and `|> Changeset.validate_length` under a rule after
   `attrs` and `product`. Press **F5**: the form loads.
3. Remove it. In `lib/shop_web/controllers/product_controller.ex`, set a breakpoint on
   line 30 (`{:error, %Ecto.Changeset{} = changeset} ->`). Submit the New Product form with
   the name `x`: it stops on line 30 with `changeset` in Variables. Submit it again with a
   valid name and price: no stop.
4. Set a breakpoint on line 33 of `lib/shop/catalog.ex`, open
   http://localhost:4000/products and click **Keyboard**. It stops in `get_product!/1`. Press **F5**: it
   stops on line 33 again, inside `&Map.get(&1, id)`, in the catalog Agent's process.
5. Hover a breakpoint on line 2 of the controller (`use ShopWeb, :controller`): the tooltip
   ends "In code the Phoenix.Controller.Pipeline macro generated, called on line 2".
6. Tell us how stepping through a pipeline reads next to IntelliJ's stream debugger or
   Xcode's variables view, and whether any line you tried to break on still moved.

Engine check, in the shell of "Debugger engine check" above:

```powershell
cargo test --release -p ide-debug --test lines_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `2 passed`. It compares the variables module's breakable lines with a snapshot,
steps a four-stage pipeline (1, 2, 3, then 4 stage values), stops on clause heads only when
taken, and runs the fixture's tests with every module instrumented (`DBG06 instrumented 28
of 28; failed []; warnings []`). Please send the whole output, pass or fail.

## Debug one test (DBG-08)

Every test can run under the debugger, and its breakpoints stop in the test itself as
well as in the code it calls.

- **From the gutter:** left-click a test's marker to run it, as before. **Alt+click** debugs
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

Please check on your PC:
1. In `fixtures/phoenix` (trusted, OTP 29), open
   `test/shop_web/controllers/product_controller_test.exs`. Click line 5's number to set
   a breakpoint. In `lib/shop_web/controllers/product_controller.ex`, set one on line 7.
2. Back in the test file, right-click the marker on line 4 and choose
   *Debug Test 'GET /products lists products'*. The Debug view says *Starting the Test
   with the Debugger*, then stops on line 5 of the test.
3. Press **F5**: it stops on line 7 of the controller, with `conn` in Variables.
   Press **F5** again: the test passes and turns green in the Tests view and the
   gutter.
4. **Alt+click** the same marker: it stops on line 5 again. Wait more than a minute and then
   continue: the test still passes (no timeout).
5. Debug it once more and press **Stop** (Shift+F5) while it is paused. The run ends as
   *cancelled* within a second, and no `beam.smp` process is left (Task Manager, Details).
6. In the Tests view, hover the test's row: a bug button appears next to Run. Right-click
   the row: *Debug test GET /products lists products* is under *Run …*.
7. Tell us how this compares with debugging a test in IntelliJ or Visual Studio.

## Evaluate and trace in the running app (C-20)

Run Elixir from the editor in the VM Iridis started, and watch a function's calls as they
happen. It works on OTP 27 and later, with or without the debugger.

- **Evaluate Selection (Ctrl+Shift+Enter):** select an expression and press Ctrl+Shift+Enter. With no selection,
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

Please check on Windows:
1. Open `fixtures/phoenix` (trusted) and press **Run**. Wait until the Application view
   shows the app.
2. Open `lib/shop_web/controllers/product_controller.ex`. On line 7, select
   `Catalog.list_products()` and press **Ctrl+Shift+Enter**. A card shows a list of 3 products, with
   the time it took. Expand the list, then one product. Press Escape.
3. Type `Shop.Catalog.list_products() |> length()` on a new line, select it and press
   **Ctrl+Shift+Enter**: the card shows `3`. Undo the line.
4. Select `Catalog.get_product!(id)` on line 16 and press **Ctrl+Shift+Enter**: the card shows a
   error (`id` is not defined here) and the expression is underlined in red.
5. Right-click inside `index` (line 6) and choose *Trace Calls*. The Calls tab opens and a
   pulse icon appears on line 6. Open http://localhost:4000/products in your browser and
   reload it (F5) a few times: each load adds a row with `conn` and the return.
   Click a row and then *Called from*.
6. Click the pulse icon on line 6: the popover shows the last calls. Click **Stop**. The
   icon greys out and the Calls tab says why the trace stopped.
7. Start the trace again and do not reload for 30 seconds: it stops by itself
   (*reached its time limit*).
8. Stop the app. On a new line, select `Enum.map(1..5, &(&1 * 2))` and press
   **Ctrl+Shift+Enter**: it runs in the scratch VM (the chip says *Scratch VM*) and shows
   `[2, 4, 6, 8, 10]`. Undo the line.
9. Open a copy of the fixture that you do not trust and press **Ctrl+Shift+Enter**: the card says
   the folder is not trusted, and nothing runs (no new `erl.exe` process).
10. Tell us how this compares with evaluating in the IntelliJ or VS Code debug console.

## Interactive supervision graph (E-06)

The runtime view's Supervision tab has a **Tree | Graph** switch. The graph shows the
same supervision tree as the list, laid out as a tidy tree you can pan, zoom, search,
filter, colour and rearrange. Switching between them keeps the selection.

- **Moving around:** drag the background, or scroll on a trackpad, to pan. The mouse
  wheel, a pinch, Ctrl+scroll or `=` / `-` zoom, and `0` fits the tree. The minimap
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

Please check on Windows:
1. Open `fixtures\otp` (trusted) and press **Run**. Open **Show Runtime**, then
   Supervision, select `OtpLab.Config` in the list and click **Graph**. `otp_lab` is
   open, the system applications are folded ("+1"), and `OtpLab.Config` is still
   selected.
2. Turn the mouse wheel and drag the background: the graph zooms and pans smoothly;
   labels appear when you zoom in. Press `0` to fit. Click in the minimap to jump.
3. Press `/` and type `vault`: `OtpLab.Vault` is highlighted and the rest is dimmed.
   Press Enter, then Escape: the search is cleared and `OtpLab.Vault` stays selected.
4. **Colour → Memory**: the cards are tinted, `OtpLab.Big` is the hottest, and the
   legend shows the range.
5. Right-click `OtpLab.Config` → *Kill Process…* → **Kill**. The card flashes once with
   "restarted · was <0.…>" (its old PID), and the badge shows `↻ 1`.
6. Drag `OtpLab.Machine` to the side. Stop the app, press **Run** again and open the
   graph: the card is where you left it. Click **Reset Layout**: it goes back.
7. Select `OtpLab.Mailbox` and click **Links**: its links and monitors are drawn.
8. With Narrator on (Ctrl+Win+Enter), move with the arrow keys: Narrator reads each
   node's name, kind and position.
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
  shows the line before and after: press **Alt+Enter** (*Apply Suggested Fix*)
  to apply it. A failed test with one of these errors gets the same note in TEST
  RESULTS. The assertion's values are now labelled **left** and **right**, as ExUnit
  labels them.
- **Keys for This View:** press **?** in a list or panel, or **Ctrl+K Ctrl+S**
  anywhere (in the editor `?` types a `?`). The sheet lists the keys for where the focus
  is, then those that work everywhere, from your keymap as it is now.
- **First-run sheet:** a **New to Elixir?** section points at the Learn Elixir project,
  the macro viewer, Evaluate Selection and the runtime view.

Please check on your Windows PC:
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
   **Alt+Enter**: it becomes `String.upcase("a")`, and
   **Ctrl+Z** undoes it in one step.
5. Type `x = 1` in a function and save: the unused-variable warning explains itself and
   offers `_x`. Delete an `end` and save: the explanation says a `do` lost its `end` and where to look.
6. In a test, write `expected = 1` and then `assert ^expected = 2`. Run it: TEST
   RESULTS shows an **In plain words** note about the pinned variable under the
   assertion.
7. Click in the Files tree and press **?**: the sheet is titled **Keys for Files** and
   lists F2, Delete and the workspace keys. Press **Ctrl+K Ctrl+S** in the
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
  in Readable View** (Ctrl+Shift+P) opens its last error as entries. **Paste as Readable
  Output** opens copied text the same way.
- The palette has every control: **Output: Readable or Raw**, **Output: Errors Only**,
  **Output: Show Only New**, **Output: Filter by Level**, **Output: Pause or Resume**,
  **Output: Follow** and **Output: Search**.

Please check on your PC:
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
7. Copy a stack trace from anywhere, run **Paste as Readable Output** (Ctrl+Shift+P): it opens
   as entries in a tab.
8. In the terminal, run `mix test` with a failing test, then **Open Last Error in
   Readable View**.
9. Note how it feels when the server logs fast (no stutter, new lines within a blink).

## Help, Export Diagnostics and the first-run sheet (F-05a)

- **First launch:** once the project (or the welcome page) is on screen, a sheet titled
  *Welcome to the Iridis alpha* lists the headline features and the keys worth knowing,
  read from the live keymap (Ctrl+Shift+P, Ctrl+P, F12 …). **Get Started** or Escape
  closes it; it doesn't come back. The toolbar's **?** button → *What's New and
  Shortcuts* opens it again.
- **The ? button** at the right end of the toolbar opens Help: *What's New and
  Shortcuts*, *Export Diagnostics…*, *Open Log Folder*, *Elixir Toolchain…*, *About /
  Performance*. All of them are in the command palette too.
- **Export Diagnostics…** opens a page in the editor area. It lists every file the archive
  will hold, with its size and what was redacted, and shows the exact text of the
  selected file. **Save Archive…** asks where to save
  `iridis-diagnostics-YYYYMMDD-HHMM.zip` (Downloads by default), then offers **Show in
  Folder**. Nothing is uploaded.

Please check on Windows:
1. Start fresh: quit Iridis, move `%LOCALAPPDATA%\Iridis\settings.txt` aside (or remove
   its `ui.whats_new_seen` line), and open a project. The sheet appears after the project
   and your last file are shown. Its keys read Ctrl+…, never ⌘.
2. Close it, quit and relaunch: no sheet. **?** → What's New and Shortcuts: it opens.
3. **?** → Export Diagnostics…. In about.txt, *GPU* names your graphics card, and *GPU
   driver* its driver. In system.txt, *OS* reads "Windows 11 Pro 24H2 (build 26100.…)"
   or similar (Windows 10 reports itself as such).
4. In toolchain.txt and the logs, paths under `C:\Users\<you>` show as `~` and your
   project as `<project>`. Your user name and PC name must not appear anywhere. Tell us
   about anything personal that remains.
5. **Save Archive…**, then **Show in Folder**. Open the zip in Explorer: the same files and
   text as the preview.
6. Escape closes the page. Up and Down move through the files.

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| Go to file | Ctrl+P |
| Command palette | Ctrl+Shift+P, F1 |
| Go to symbol | Ctrl+Shift+O, Ctrl+T |
| Go to definition / back | F12 (or Ctrl+click) / Alt+Left |
| Find references | Shift+F12 |
| Completion / hover | Ctrl+Space / Ctrl+K Ctrl+I |
| Problems panel | Ctrl+Shift+M |
| Open folder | Ctrl+O |
| Save | Ctrl+S |
| Close tab | Ctrl+W |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab (also Ctrl+PgDn / Ctrl+PgUp) |
| Toggle line comment | Ctrl+/ |
| Format document / selection | Shift+Alt+F / Ctrl+K Ctrl+F |
| Toggle navigator | Ctrl+B |
| Show files / Application view | Ctrl+Shift+E / Ctrl+Shift+A |
| Show changes (git) | Ctrl+Shift+G |
| Next / previous change | Alt+F5 / Shift+Alt+F5 |
| Find in project | Ctrl+Shift+F |
| Find in file | Ctrl+F |
| Show / hide terminal, new terminal | Ctrl+` / Ctrl+Shift+` |
| Macro viewer | Ctrl+Shift+X |
| Evaluate Selection | Ctrl+Shift+Enter |
| Rename symbol / Refactor This (in the editor) | Shift+F6 or F2 / Ctrl+. |
| Debug: continue (or start) / stop | F5 / Shift+F5 |
| Debug: step over / into / out, run to cursor | F10 / F11 / Shift+F11, Ctrl+F10 |
| Toggle breakpoint / Debug view | F9 / Ctrl+Shift+D |
| Terminal copy / paste / select all | Ctrl+Shift+C / Ctrl+Shift+V / Ctrl+Shift+A |
| Undo / redo | Ctrl+Z / Ctrl+Y |
| Zoom in / out / reset | Ctrl+= / Ctrl+- / Ctrl+0 |
| Settings file | Ctrl+, |
| Quit | Ctrl+Q |

In pickers, use ↑/↓ (or Ctrl+N and Ctrl+P), PgUp/PgDn, Enter and Esc.

## Appearance, fonts and your own shortcuts

Iridis follows Windows' light or dark app mode and uses the system fonts (Segoe UI
Variable for the interface, Cascadia Mono or Consolas for code; nothing is bundled). The
toolbar under the title bar has the project and branch on the left, **Search files and
commands** (Ctrl+P) in the middle, Run, Run All Tests and the panel toggles on the right.

- **Theme:** command palette → *Theme: Light*, *Theme: Dark* or *Theme: Follow System*.
- **Size:** Ctrl+= / Ctrl+- / Ctrl+0 zoom the interface and the editor together.
- **Settings file** (Ctrl+, or *Open Settings File*): `%LOCALAPPDATA%\Iridis\settings.txt`.
  Saving it applies these at once:

  | Line | Meaning |
  |---|---|
  | `ui.theme system` | `system`, `light` or `dark` |
  | `ui.font_family Segoe UI` | interface font (default: Segoe UI Variable) |
  | `ui.font_size 13` | interface text size in px, 10–22 |
  | `editor.font_family Consolas` | code font (default: Cascadia Mono) |
  | `editor.font_size 13` | code size in px, 8–32 |

  The file ends with a commented list of every other setting, its default first and the
  palette command that changes it, for example
  `debug.enable_on_launch on|off [Toggle Debugger on Launch]`. Those apply when Iridis
  next starts.

- **Shortcuts** (*Open Keymap File*): `keymap.txt` next to it, one binding per line,
  `<keys> <action> [context]`, for example `ctrl-e QuickOpen`, or `ctrl-p none` to free a
  key. The file lists every action. It applies when Iridis next starts.

## Save and reload without restarting (C-10)

1. Open `fixtures/phoenix` (trusted), start the app's run (`mix phx.server`), and open
   http://localhost:4000/products.
2. Edit a template or controller and save. The run's header shows *saved · next request*.
   Reload the page: the change appears, the header shows *reloaded*, and the VM was never
   restarted.
3. Start IEx (from the Run dock or a terminal tab), edit a module, save, then press Ctrl+Alt+R
   (Recompile in IEx). It sends `recompile` only at an idle `iex>` prompt.

## Debugger engine check (DBG-02, pending on Windows)

This checks the debugger's engine (see "Debugger" above for the UI) on your PC, with
the same gated test as on Linux. You need a checkout with Rust (as in
`build-windows-locally.md`), Elixir 1.20.5 on OTP 29 first on `PATH` (the C-14 install, or
your own), and Hex packages in your local cache (run `mix deps.get` once in a copy of
`fixtures/phoenix`; the test itself never contacts hex.pm).

```powershell
elixir --version                     # must say "compiled with Erlang/OTP 29"
$env:IRIDIS_ELIXIR_TESTS = "1"
cargo test -p ide-runtime --test debug_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `3 passed`, and a `PERF debug.instrument … p95=… ms` line (the budget is 100 ms).
Please send the whole output, pass or fail. On OTP 27/28 the same command passes with only
the "no debugger" checks.

Then the debug session (DBG-03), in the same shell, with a release build:

```powershell
cargo test --release -p ide-debug --test session_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `3 passed`, with `debug.break` and `debug.step` lines (budgets: p95 10 ms and
15 ms), a priority line saying how many stops overlapped the PROCESSES answer, and
`re-armed 4 breakpoints`. Please send the whole output.

Then stepping (DBG-04), in the same shell. The `debug.step` line above is now a real step
over.

```powershell
cargo test --release -p ide-debug --test stepping_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `1 passed`, with 17 `ok` lines: one per step scenario, the two processes stepping
at once, and run to an unbreakable line. Each `ok` line ends with the stops it saw. After
them comes a small table of step latencies. Please send the whole output, pass or fail.

Then variables and evaluation (DBG-05), in the same shell.

```powershell
cargo test --release -p ide-debug --test values_elixir -- --ignored --nocapture --test-threads=1
```

Expected: `4 passed`. It checks the variables table (rebinding with earlier values, a
macro's own `tmp` beside yours), `Map.keys(conn.params)` and `get_format(conn)` in the
Phoenix controller while the paused process's reductions stay the same, that passwords
and tokens stay `*****` in results, pages, watches and log lines, and conditions, hit
counts and log points. Near the top it prints `per hit: false condition … us, hit count
only … us, log point … us` (about 23, 2 and 79 µs here). Please send the whole output,
pass or fail.

## Delete to the Recycle Bin and Undo (hardening J)

Deleting in Iridis now moves things to the Recycle Bin, and you can take it back.
Please check:

1. Open a project on a local drive (C: or another fixed disk) and a file in it, for
   example `lib\…\money.ex`. Type a few characters but don't save.
2. Click the file in **Files** and press **Del**. There is no dialog: the file's tab
   closes, the file leaves the tree, and the status bar says "Moved money.ex to the
   Recycle Bin" with an **Undo** after it.
3. Open the Recycle Bin on the desktop: `money.ex` is there, with its original location.
4. Back in Iridis, with **Files** still selected, press **Ctrl+Z**. The file goes back
   where it was and leaves the Recycle Bin. Its tab reopens with your unsaved characters
   (the tab shows the unsaved dot), and there is no "changed on disk" banner.
5. Click into the editor and press **Ctrl+Z**: this undoes your typing, not a delete.
6. Delete a folder with a file of it open: all its tabs close, and one Ctrl+Z brings the
   folder and the tabs back.
7. Delete a file, create a new file with the same name, then press Ctrl+Z in Files.
   Iridis asks: **Keep Both** restores it as "name (restored).ex"; **Replace** moves the
   new one to the Recycle Bin first.
8. **Shift+Del** (Delete Permanently…) still asks and says it cannot be undone.
9. Optional: a file on a network drive or a USB stick should ask "Delete Permanently" and
   say it is on a drive without a Recycle Bin, instead of deleting at once. A huge folder
   that doesn't fit in the Recycle Bin gets Windows' own "delete permanently?" warning.

Please report anything that differs. These steps are the first run of this code on
Windows: it is type-checked on Linux, not run there.

## Known limitations

- **Terminal:** no search in the terminal, no IME composition (type with a plain keyboard
  layout), links that wrap onto a second row are not detected, and OSC 8 hyperlinks are not
  supported yet. Secret values are asked for again after a restart (no keychain yet). Test
  runs and Mix tasks in the RUN dock take no input (they can be stopped; use a run
  configuration for interactive tasks). Test commands have no keyboard shortcuts yet (use the palette,
  the TESTS header or the gutter).
- **Runtime view:** one app run per window. The runtime view shows nothing for a run
  started outside Iridis. Remote nodes are listed but never sampled.
- **Tests:** ExUnit only (no coverage, no partitioned runs, no per-test history). The failure
  panel's diff compares the printed values token by token, not as Elixir terms. "Stale tests
  on save" uses saved files only.
- **Language features need a trusted folder** and Expert. Expert builds the project the
  first time, which can take a minute or more on a large project with many dependencies.
  Until it is ready, hover and completion stay empty, and the status bar says what it is
  doing. Diagnostics come from Expert's build, so most appear when you save. Rename,
  code actions and signature help are not wired up yet. Tab moving through a
  completion's later arguments is not supported (the first one is selected).
- **The Application view is syntactic first.** It comes from the workspace index
  (`ide-index`): modules, protocols and implementations, then functions with arity. Clause
  counts appear when you first open a module (its file is parsed then). It follows an open
  file a moment after you stop typing, and files changed on disk with the index.
  Macro-generated entries appear only in a trusted folder after Expert's build. The filter
  doesn't search clause heads or `deps/` (Go to Symbol does search `deps/`).
- **No compare view yet** for a file that changed on disk while you edited it: choose
  Reload or Keep mine. There is no right-click menu in Files yet; use the palette or F2/Del.
- **Editing gaps:** typing `end` doesn't dedent the line; Enter after `do` doesn't insert
  `end` (planned); in CRLF files new lines are LF (existing line endings are kept). HEEx files
  get no auto-pair context, and the first `.heex` file you open costs a short pause.
- **One window.** Editor groups split it (B-08), but there is no second window. The navigator's
  width is not remembered.
- **Git is read-only**: no staging, committing, branches or blame in Iridis yet; use a
  terminal. Gutter bars have no hover preview (click them for the diff).
- **Adding a dependency** handles one package at a time, and one fetch per window. There is
  no "update" or "remove dependency" yet: edit `mix.exs` and run **Mix: Get Dependencies**.
  Docs of installed dependencies open on HexDocs in your browser.
- **Warm-up on open** compiles `dev` (and `test` if asked) of the whole project. In an
  umbrella it compiles from the root. It does not pre-start Expert's own build.
- **Project search** shows at most 20,000 matches and skips binary files and files over
  32 MB. There is no "replace" for a single result from the results list yet; use the
  preview's checkboxes.
- **Large files on Windows are unmeasured.** The numbers above are from Linux with a software
  renderer; files beyond 50k lines haven't been tried.
- **Not measured on Windows yet:** IME composition (CJK, dead keys), screen readers and
  fractional scaling. Reports are especially welcome here.
- Files that aren't valid UTF-8 open read-only.
- **Native dialogs are unstyled.** The confirmation dialogs (save, conflict) are the plain
  Windows task dialogs.

## Completions: Tab or Enter (C-21)

1. In an Elixir file, start typing `def` inside a module and wait for the completion menu.
2. Press **Tab**. The completion goes in. `end` lines up under the `def` line, and the
   function name is selected.
3. Press Tab where no menu is open. It indents, as before.
4. To choose the keys, open the Command Palette and run "Completion: Accept with Tab
   Only", "… Enter Only" or "… Tab or Enter" (the default). With Tab only, Enter closes the
   menu and starts a new line. The choice is kept after a restart.

## Vim mode (V-01)

1. Open the Command Palette (Ctrl+Shift+P) and run **Toggle Vim Mode**, or switch on "Use
   Vim keys?" on the first-run sheet. The status bar's left end now says **NORMAL**, and
   the cursor is a block.
2. In a Phoenix controller, try `dae` on a `def` line: the whole function goes. `u` brings
   it back in one step, and Edit → Undo agrees.
3. `ciw`, type a word, `Esc`, then `w.`: the change repeats on the next word.
4. `/render` Enter, `n`, `N`; `:noh` Enter clears the highlight. `:%s/conn/c/g` shows the
   match count as you type it.
5. `gd` goes to the definition, `K` shows the hover, `]d` the next problem. `Space f f`
   opens the file picker.
6. Ctrl+S, Ctrl+P and Ctrl+Shift+P still do what they did. `:w` saves and `:q` closes the
   tab.
7. Your own mappings go in keymap.txt in Vim notation (`imap jk <Esc>`). See
   docs/alpha/vim-mode.md for the list, and for what is not there yet.

## Neovim import (V-02)

You need Neovim (0.9 or later) with a config in `%LOCALAPPDATA%\nvim`. LazyVim or
kickstart.nvim make a good test. Without Neovim, use step 6.

1. Open the Command Palette (Ctrl+Shift+P) and run **Import from Neovim…**. On a first run, the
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
7. Optional, to see the time limit: copy your config to `%LOCALAPPDATA%\nvim-hang`, add
   `while true do end` as the first line of its init.lua, start Iridis from a terminal
   after `set NVIM_APPNAME=nvim-hang`, and import. After 10 seconds the report says Neovim
   did not finish, and Iridis reads init.lua instead.

## Editor groups (B-08)

1. Open a Phoenix controller and press Ctrl+\ (or run **Split Editor Right**). A second
   group opens on the right with the same file. Only the focused group's active tab has the
   accent underline. Click into each group: each has its own cursor and scroll position.
2. Type in one group. The other shows each keystroke. Ctrl+Z undoes in either group, one
   step per change, as with one view.
3. Run **Split Editor Down** (Ctrl+K Ctrl+\) for a third group. Press Ctrl+K and an arrow key
   to move focus, and Ctrl+1, Ctrl+2 and Ctrl+3 to jump to a group.
4. Drag a divider. It highlights under the pointer. Double-click it to make the groups equal
   again, or run **Reset Group Sizes**.
5. Drag a tab onto another group. Over an edge, the half that will become a new group lights
   up; over the middle, the whole group does. Drop it. Ctrl+Alt+Left and Ctrl+Alt+Right move the tab to the group
   on that side.
6. Right-click a tab. Check Close Other Tabs, Close Tabs to the Left and to the Right, Pin
   Tab, Split Right and Split Down. A pinned tab moves to the front, shows a pin, and the
   close commands keep it.
7. Close a group's last tab. The group closes and its neighbour takes the space.
8. With three groups open, close the window and reopen the project. The groups, their tabs and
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

You need git 2.26 or later (Git for Windows has it). Use a throwaway clone with a remote you
can push to (a local bare repository works: `git init --bare ~/c09b-origin.git`, then
`git remote add origin ~/c09b-origin.git` and `git push -u origin main`).

1. Open the clone, trust it (**Trust This Folder** in the palette), and change two places
   in one file and one line in another. Open CHANGES from the navigator rail. The files are
   under **Changes**.
2. Click a file: the diff opens. Click the **+** at the first hunk's gutter: that hunk moves
   to **Staged Changes** and the diff refreshes; the second hunk stays unstaged. Select one
   added line of the second hunk and click **Stage Selected Lines**.
3. Type a message in the box above the lists and press Ctrl+Enter. The outcome under the box
   says "Committed <id>: <message>". **Staged Changes** is empty; the file's unstaged lines
   and the other file stay under **Changes** (`git status` in the TERMINAL agrees). Run `git log -1 --stat` in the TERMINAL: only the staged lines are in it.
4. Tick **Amend**: the box fills with the last message. Change it and click **Amend**.
   `git log -1` shows the new message; `git log --oneline | wc -l` is unchanged.
5. Hover a file in **Changes**: Open File, Discard Changes… and Stage buttons appear. Discard
   asks first; with unsaved edits in that file's tab it refuses and says why.
6. Open a file and run **Git: Toggle Blame** (Ctrl+Shift+P). A column left of the line numbers
   shows date and author per run of lines, with a coloured bar (recent warm, old cool).
   Hover it for the commit's summary; click it: the commit opens in the diff view at that
   file. Type a line: it shows "Not Committed Yet"; save: the blame is read again.
7. Click the branch name at the top of CHANGES: the branch picker lists branches with
   ↑ahead ↓behind and their upstream. **Create Branch…**, type `c09b-test`, Enter: the title
   bar shows the new branch. Switch back to `main` from the picker.
8. From the **…** menu in CHANGES: **Push**. A TERMINAL tab named "git push" shows git's own
   output; a push of a new branch sets its upstream. If your remote needs a password, git's
   own credential helper (Git Credential Manager) answers or git asks in that tab; Iridis never sees it.
   **Fetch** and **Pull** work the same way.
9. **Git Log** and **Git: File History** in the palette list commits; picking one opens it.
10. Untrusted folder: clone again into a new folder, add a `.git/hooks/pre-commit` that
    writes a file (`#!/bin/sh` then `touch /tmp/c09b-hook-ran`; Git for Windows runs it with its own sh), and open it without trusting. The commit box says "Untrusted folder: git hooks
    will not run." Commit: the hook does not run, and the outcome names it as skipped.
    Trust the folder and commit again: the hook runs.
11. Signing: with `commit.gpgsign true` and Gpg4win's key and pinentry (or `gpg.format ssh` with your key in the OpenSSH agent), commit. Iridis either commits signed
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

1. Open `lib/lint_demo.ex` and save it (Ctrl+S). Within about a second, Problems (open it
   with Ctrl+Shift+M) lists **Credo 1**: `IoInspect` at line 14, a warning, with the status
   "Credo: 1 issue in the saved file · …". The `|> IO.inspect()` is underlined in the editor.
2. Hover the underline. The popover names the check (IoInspect · Credo · Warning · high
   priority), shows Credo's own explanation, the fix "Disable IoInspect for This Line" with
   its key, and a HexDocs link.
3. Click the Problems row. The details pane on the right shows the same, with a fix button.
   Press Alt+Enter on the line (or the button): `# credo:disable-for-next-line …` is inserted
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
    nothing compiled, run **Run Credo** and force-quit Iridis (Task Manager → End task) while the RUN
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
   palette (Ctrl+Shift+P). The Phoenix view opens in the editor area on **Routes**: one row per
   route with verb, path, handler (controller and action, or LiveView), pipelines and the
   count of `~p` uses. The `resources "/products", … only: [...]` line gives four rows in
   Phoenix's order. A banner says "Restricted Mode: read from the source only."
2. Type `live` in the filter (Ctrl+F): the LiveView row and the endpoint's socket rows
   stay. Clear it, click a row and press Enter: the controller action (or the LiveView's `mount`)
   opens. The detail strip under the table has **Defined in**, **Route at** (the router
   line) and **Find Uses**. Find Uses lists the `~p` uses of that path in REFERENCES.
3. In a template or `~H` with `~p"/products/#{p}"`, press F12 (or Ctrl+click) on the path: the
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
   (Ctrl+Shift+M) lists it under **Phoenix**. Remove a required attribute from a call: "missing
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

Make a scratch copy of the learning fixture (`Copy-Item -Recurse fixtures\library $HOME\o02-demo`), then add each case's files to it as
the steps say (for example `Copy-Item -Recurse -Force crates\ide-suspect\tests\corpus\cases\unused_variable\files\* $HOME\o02-demo\`). Open the copy and trust it. Wait for
"Expert: ready" in the status bar.

1. **Quick fixes first.** Add `unused_variable` and open `lib/sample_bank/o02/totals.ex`.
   Put the cursor on line 4 (`discount` is underlined) and press Ctrl+.. The list
   is titled "Quick fixes and refactorings…". It shows **Rename to `_discount`** first,
   with a ✓ and "certain · compiler", then Expert's quick fixes, then the refactorings
   (Rename…, Inline Variable, and so on). Press Enter: a preview opens with the diff and
   nothing is changed yet. Press **Apply**: the line changes and the status bar says
   "Ctrl+Z undoes it". One Ctrl+Z restores the line.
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
   the error, then press F4. `lib/sample_bank/o02/greeter.ex` opens at line 6 with the
   card: "likely", and "Why likely: the `end` on line 9 is left of line 4's `do`…". The fix
   is **Insert `end` after line 6**. Press Enter to preview, then Enter to apply.
   `mix compile` now succeeds.
4. **The failed-recompile banner.** Run **Run in IEx** (the copy from step 3, which now
   compiles). Delete the `end` you inserted, then save. Live reload recompiles; if it
   doesn't, press Ctrl+Alt+R. The console shows a red banner:
   - "Recompile failed: lib/sample_bank/o02/greeter.ex:9, missing `end` (likely after line
     6)";
   - "The app keeps running its old code until a compile succeeds.";
   - **Go to Suspect** and **Fix…** buttons.

   Fix… opens the preview. After Apply, the next recompile succeeds and the banner goes.
5. **Problems.** Undo step 1's fix, so `totals.ex` has its warning again. Open Problems
   (Ctrl+Shift+M) and click the Expert row. The details pane has
   **Go to Suspect** and an "In plain words" note for the warning.
6. **From pasted output.** Copy `crates/ide-suspect/tests/corpus/cases/missing_dependency/elixir-1.20.5.log`
   to the clipboard. Run **Paste as Readable Output**, then click **Go to Suspect** on
   the error row. `export.ex:4` opens, with **Add Dependency `jason`…** and **Mix: Get
   Dependencies**.
7. **Untrusted.** Open another copy without trusting it, and do step 6 there. The card
   and the preview work. Mix: Get Dependencies is disabled, with "Trust this folder to run
   Mix tasks".
8. **Keys.** Up, Down, Enter and Escape work in the card. F4 with nothing to go to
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

- **Debug** is the toolbar's bug button, F5 when nothing is paused, the **Debug** button in the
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
- **Toggle Debugger on Launch** (Ctrl+Shift+P) turns `+D` on launches off or on. It is saved,
  and applies from the next launch. Run configurations that start the app
  (`mix phx.server`, `mix run --no-halt`, `iex -S mix`) get the flag too. Your own
  `ERL_AFLAGS` are kept: `+D` goes in front of them.

Please check on your PC:
1. In `fixtures/phoenix` (trusted, OTP 29), press **Run** (the toolbar's play button). Wait for
   "Running ShopWeb.Endpoint" in the Console. Run `curl http://127.0.0.1:4000/api/products`
   a few times: it answers at once.
2. Open `lib/shop_web/controllers/product_controller.ex` and set a breakpoint on line 7
   (click the line number, or F9). The status bar says "Breakpoint kept: Debug (F5)
   attaches to the running app, no restart". `curl` still answers at once.
3. Click **Debug** in the Console header. The Debug view says "Attached", and `curl` now
   stops on line 7 with `conn` in Variables. The Console shows the same run as before: the
   app was not restarted. Press F5 to continue; `curl` gets its answer.
4. Change line 10's `%{data:` to `%{reloaded: 1, data:` and save. Run `curl` again: the
   same request stops on line 7 (Phoenix recompiled the controller for it). Continue: the
   answer ends with `"reloaded":1`. Undo the change.
   Then put the cursor at the end of line 6 (`def index(conn, _params) do`) and press
   Enter twice: the breakpoint moves to line 9 with its code, and its tooltip says
   "Moved with your edit from line 7". Save (Ctrl+S) and `curl` again: it stops on line 9.
   Continue, undo the two lines and save: the breakpoint is back on line 7.
5. **Stop** (Shift+F5), then run **Toggle Debugger on Launch** from the palette (status bar:
   "Debugger on launch: off …"). Press **Run**, then **Debug**. The Debug view says
   "The App Runs Without the Debugger" and why. Click **Restart with Debugging**: the app
   restarts and `curl` stops on line 7. Turn the setting back on.
6. Optional: Run in IEx, then Debug. The breakpoint stops a `curl`; in IEx, `recompile`
   after an edit keeps it armed.
7. Tell us how this compares with attaching a debugger to a running app in Visual Studio or VS Code.

- Screenshots from Linux, both themes:
  - `img/dbg09-console-debug-*.png`: a Run with the Console's Debug button and the
    breakpoint hint;
  - `img/dbg09-attach-*.png`: the Debug view on a running app, **Attach Debugger**;
  - `img/dbg09-stop-after-reload-*.png`: the request that reloaded the controller, stopped
    at the breakpoint in the new code;
  - `img/dbg09-restart-*.png`: the setting was off, **Restart with Debugging**.

## Performance numbers to look at

Open **About / Performance** from the palette after startup. It shows the time from process
start (`main()`) to:

- the first frame
- the project tree being visible
- the Application view being populated
- the first file being visible

The same lines are in `%LOCALAPPDATA%\Iridis\logs\iridis.log`. The targets are ≤ 500 ms to an
interactive window (`launch.cold`) and ≤ 150 MiB idle memory (tickets.md §3.2). We'd love your
numbers from a real Windows machine: the Linux numbers we have come from a software renderer.

For reference, on Linux (debug build, software renderer) the first frame comes at 110 ms
after start, and the project tree and outline at about 320 ms. See ADR 0030 for the full
table.

## File safety: saves never destroy a file (hardening H)

Every save goes through one writer (ADRs 1070–1079). On Windows a save renames a new file
over the old one. If another program holds the file (a virus scanner, an indexer, another
editor), Iridis retries for about 150 ms and then writes the file in place from a complete
copy. Each check takes a minute; report any that fails, with the file's path.

1. **A file held by another program.** Open a project file in Notepad++ or Word (or run
   `powershell -c "$f=[IO.File]::Open('<file>','Open','Read','Read'); Read-Host"` in a
   terminal, which holds it without delete sharing). Edit and save it in Iridis. The save
   succeeds, the file has the new text, and no `.<name>.iridis-save-*` file is left in the
   folder. If the program blocks writes entirely, you get "… is in use by another program",
   the tab stays modified, and the file is unchanged.
2. **Read-only attribute.** Right-click → Properties → Read-only on a file, then edit and
   save in Iridis. You get "… is read-only" with **Make Writable and Save**. It saves, and
   the attribute is cleared.
3. **Full drive.** On a small USB stick or a VHD near full, open a project, paste a large
   block into a file and save. You get "Couldn't save …: the disk is full", the tab stays
   modified, and the file on the stick is still its old text, not cut short.
4. **Two windows.** Run `iridis.exe <project>` twice. Type unsaved text in the first and
   wait 2 s. The second window offers no recovery.
5. **Settings from a newer build.** Change the first line of
   `%LOCALAPPDATA%\Iridis\settings.txt` to `iridis-settings 2`, start Iridis and toggle Vim
   mode. A notice says the file can't be read, the file is unchanged, and `settings.txt.bak`
   is next to it. Put the line back afterwards.

Not carried on Windows (known limitations): the file's own ACL, alternate data streams,
and the hidden and system attributes are those of a new file after a save by rename.

## Mix, toolchain, processes and git (hardening L)

Batch L checked how Mix, the toolchain, child processes and git behave (ADRs 1120–1129).
Report any check that fails, with what the status bar or CHANGES said.

1. **One hunk with `autocrlf=true`.** In a repository with `git config core.autocrlf
   true` (Git for Windows' default), change two lines far apart in a committed `.ex` file.
   Stage one hunk from CHANGES. Then `git diff --cached --numstat` shows `1 1`, not the
   whole file.
2. **Quit with Phoenix running.** Start the Phoenix server from Run, then quit Iridis.
   Task Manager shows no `erl.exe`, `esbuild.exe`, `tailwindcss.exe` or `node.exe` left
   from the project, and `netstat -ano | findstr :4000` is empty.
3. **Paths with spaces and non-ASCII.** Copy a project to `C:\Users\<you>\My Projects\café app`,
   open it, trust it, then Compile, run a test, Format Document and Run Credo. All work.
4. **Stale lock.** With a project open, create an empty `.git\index.lock`, wait 5 s, then
   stage a file in CHANGES. The message names `index.lock`. Run **Git: Remove Stale Index
   Lock** from the palette, then stage again: it works.

## Line endings, reloads and recovery (hardening K1)

On Windows, git's `core.autocrlf=true` checks files out with CRLF line endings. Every edit
now adds lines with the file's own ending, and a file another program rewrites reloads as
one edit you can undo (ADRs 1110–1115). Each check takes a minute; report any that fails.

1. **CRLF, typing and paste.** `git config --global core.autocrlf true`, clone or check
   out a project again, and open `lib/<app>.ex`. Press Enter at the end of a line and
   type; paste three lines copied from Notepad; save. In a terminal,
   `git diff --stat` shows only the lines you changed, not the whole file, and
   `git ls-files --eol lib/<app>.ex` still says `w/crlf`.
2. **CRLF in Vim mode.** Toggle Vim Mode in the same file: `o` and type, `O` and type,
   `A` and type, `J`, `yyp`, `$x`, then `:w`. `$x` deletes the last visible character,
   not the line break; `J` joins with one space. `git diff` shows exactly those lines.
3. **Reload keeps your place.** Open a file, put the cursor on line 40, then add three
   lines at the top of the same file in Notepad and save there. The tab reloads with the
   cursor still on the same code (now line 43).
   Ctrl+Z brings the text from before the reload back (the tab shows unsaved changes);
   Ctrl+Y puts the reloaded text back.
4. **Restore over a changed file.** Type unsaved text in a file, end Iridis from Task
   Manager, add a line to the same file in Notepad and save it, then start Iridis and
   choose Restore. The tab shows "changed on disk" with Compare, Reload and Keep mine, the
   status bar says the file changed since, and the file on disk still has Notepad's line
   until you choose Keep mine and save.
5. **A UTF-16 file.** In PowerShell 5.1, `"hello" | Out-File u16.txt` (UTF-16 with a BOM)
   inside the project, then open it. It opens read-only and the status bar says it is
   UTF-16, not UTF-8.

## Vim keys, keyboards and HEEx comments (hardening K2)

Windows reports AltGr as Ctrl+Alt. Vim normal mode and the terminal now take the character
the layout typed (ADRs 1132–1133). Add the layouts in Settings > Time & language >
Language & region, and switch with Win+Space. Turn on Vim mode with **Toggle Vim Mode** in
the palette (Ctrl+Shift+P). Report any step that fails, with the layout's name.

1. **German (QWERTZ).** In Vim normal mode on `%{a: [1, 2]}`: `f{` (AltGr+7), `ci[`
   (AltGr+8) then `x` and Esc, `r@` (AltGr+Q), and `/\` (AltGr+ß) then Enter all work
   on the character. No Ctrl or Alt command runs instead.
2. **French (AZERTY), Swiss German, Polish (programmer's).** French: `f#` (AltGr+3) and
   `f{` (AltGr+4). Swiss: `f@` (AltGr+2) and `f[` (AltGr+ü). Polish: `fą` (AltGr+A) moves to `ą`.
3. **US-International dead keys.** In normal mode, `"` then Space, then `a` and `yy`, yanks
   the line into register `a` (`"ap` puts it). Nothing is typed into the file. In insert
   mode, `'` then `e` types `é`.
4. **Terminal.** In a terminal tab running `iex`, on the German layout, type `%{a: [1 | 2]}`, `~r/\d+/`
   and `\`. They arrive as typed.
5. **Microsoft Pinyin.** Switch to it and, in normal mode, press `j` and `k`. Known
   (VIM-09): the candidate window may open. Text it commits is taken as keys, so it must
   not be typed into the file. In insert mode, `nihao` then Space types `你好`.
6. **Your Ctrl keys win.** Add `ctrl-w CloseTab Editor` to keymap.txt (**Open Keymap File**)
   and save. In Vim normal mode, Ctrl+W closes the tab. Remove the line:
   Ctrl+W is Vim's window prefix again.
7. **HEEx comments.** In a `.heex` file, Ctrl+/ on `<div>x</div>` gives
   `<%!-- <div>x</div> --%>`, and Ctrl+/ again restores it.
8. **Gutter markers with `core.autocrlf=true`.** Check out a project with
   `core.autocrlf=true` and open a file. Have `mix format` (or a tool) rewrite it with LF
   endings; Iridis reloads it. The gutter marks only the lines `git diff` shows, not every line.

## Debugger, test runner and run output (hardening M)

Batch M checked that test results tell the truth, that run output stays bounded, and what
the debugger instruments (ADRs 1140–1146). Report any check that fails, with what TEST
RESULTS or the debugger panel said.

1. **Odd test names through `mix.bat`.** Add a test named
   `test "50% off & \"quoted\" ^caret ünï"` and run it from the gutter. TEST RESULTS
   shows exactly 1 test run. Then Rerun Test on it: again exactly that test.
2. **Paths in a run configuration.** Create a Mix configuration with the task `run` and
   the arguments `priv\seeds.exs C:\Users\<you>\it's here.txt`. Save it, open it again
   and save it unchanged. The arguments are unchanged.
3. **Five debug runs in a row.** Debug the Phoenix app, open a page that hits a
   breakpoint, Continue, then stop the run. Do it five times. Each run stops at the
   breakpoint. Afterwards Task Manager shows no `erl.exe` from the project, and
   `netstat -ano | findstr :4000` is empty.
4. **Elixir's own modules.** With the Elixir installer's layout
   (`C:\Program Files\Elixir`), open `lib\elixir\lib\enum.ex` from the install and
   click the gutter inside `def count` while debugging. The breakpoint is refused as
   Elixir's own module.

## Files, windows and the terminal (hardening N)

Batch N tested watching, links, the index, the language server's positions and the
terminal's output on Linux (ADRs 1150–1159). These checks need Windows. Report any that
fails, with what the status bar said.

1. **Renaming folders.** With a project open and a file from `lib/<app>/` in a tab, rename
   `lib/<app>/` to `lib/<app>_x/` in Explorer, then back. Both renames work; the tree
   follows. Then save a file from the project in Notepad while it is open in Iridis: no
   error 1175 or "file in use".
2. **A folder the terminal is in.** Open a terminal tab, `cd lib`, then try to rename `lib`
   in Explorer. Windows refuses (the shell's current folder): expected, as in every IDE.
   `cd ..` and the rename works.
3. **ConPTY.** In a terminal tab, type `dir` immediately after it opens: the first
   keystroke arrives. Run `cls`: the screen clears. Resize the panel while `dir /s C:\Windows`
   scrolls: no garbled lines after it ends. Run `ping -t localhost` and press Ctrl+C: it
   stops within a second.
4. **A binary flood.** `type C:\Windows\System32\notepad.exe` in a terminal tab. The window
   keeps redrawing, Ctrl+C stops it, and Iridis's memory in Task Manager stays under a few
   hundred MB.
5. **Window place.** Resize and move the window, quit, start again: same place and size.
   Maximise, quit, start: maximised. With a second monitor, put the window there, quit,
   unplug the monitor, start: it opens on the main monitor, wholly visible, title bar
   included.
6. **Mixed DPI.** A 4K monitor at 150 % and a 1080p one at 100 %: drag the window from one to
   the other. Text stays sharp and the window keeps a sensible size on each.
7. **Minimise, Remote Desktop.** Minimise and restore: no black flash, no crash. Connect over
   Remote Desktop with Iridis open: it redraws.
8. **Fonts.** In the settings file (Ctrl+,), set `editor.font_family` to a name that is not
   installed and save: the editor falls back to Cascadia Mono or Consolas, never to
   invisible text.
9. **Neovim.** With Neovim from winget, Scoop or Chocolatey and a config in
   `%LOCALAPPDATA%\nvim\init.lua`, run **Import Neovim Config**: it finds `nvim.exe` and the
   config.
10. **A long path.** Make `lib\` + a folder chain over 260 characters with a `.ex` file at
    the end (`git config core.longpaths true` first if git complains). Find in Files finds
    text in it.

## Follow-ups and polish (hardening O)

Batch O fixed follow-ups from batches L and M and six polish items (ADRs 1160–1169).
Report any check that fails, with a screenshot.

1. **Two Dialyzer runs at once.** Open two projects that depend on `dialyxir`, each in its
   own window, after deleting the `dialyxir_erlang-*.plt` files in your Mix home
   (`%USERPROFILE%\.mix` by default). Click Run Dialyzer in both within a second. One
   builds the shared PLTs. The other says "waiting for another run to finish the shared
   PLTs…" and then runs. Both finish with their warnings. The lock file is
   `%LOCALAPPDATA%\Iridis\cache\locks\dialyzer-plt.lock`; nothing stays locked after
   quitting.
2. **Text cut at the right place** (1280×720, 100 % and 125 % scaling): a breakpoint in a
   deep path keeps `file.ex:7`; in Packages, `phoenix_live_reload` shows "locked 1.7.0"
   whole; the Runtime header's "…" sits right after the last field shown.
3. **Run Without Saving through `mix.bat`.** Type a comment line above a test named
   `test "50% off & ^caret"` without saving, and run it with Run Without Saving. Exactly
   that test runs, picked by its name.

## Data safety (hardening Q)

Batch Q fixed nine ways to lose or corrupt files or unsaved text found by a review (ADRs
1180–1188). Report any check that fails, with a screenshot.

1. **Hard links stay one file.** In a project folder, `mklink /H linked.ex money.ex` (in
   `cmd`). Open `money.ex`, type a line and save. Open `linked.ex`: it has the line too
   (before this batch it kept the old text). Then, in a checkout of the repository, run
   `cargo test -p ide-write --test faults hard_links` and see it pass.
2. **A stale `index.lock` in WSL.** In WSL, `git clone` a small repository into your Linux
   home and `touch .git/index.lock`. Open the folder in Iridis through
   `\\wsl.localhost\<distro>\home\<you>\…`. Commit: it says the repository is locked.
   **Git: Remove Stale Index Lock** keeps the lock, and the message says the repository is
   in WSL and to delete the file yourself. The same on a mapped network drive (`net use`)
   names a network drive. On `C:` the command removes the lock.
3. **Unsaved text in a trashed file.** Type in a file without saving, select it in Files,
   press Del, and quit at once (Alt+F4). Iridis quits without asking. Start it again: the
   recovery dialog offers the file; Restore and Ctrl+S write it back.
4. **A long file name.** Create a file whose name is 240 characters (PowerShell:
   `New-Item ("n" * 240 + ".ex")`), open it, type and save: it saves, and no temporary
   file stays in the folder.
## Text model, Vim and LSP positions (hardening R)

Batch R fixed 13 findings of an independent review (ADRs 1190–1198). Linux runs every step
below in tests and the `crlf-line-endings` journey; these need Windows. Report any step that
fails, with the layout's name and a screenshot.

1. **Alt+Shift is Meta** (US layout). In a terminal tab, run `cat -v`, then press
   Alt+Shift+8, Alt+Shift+1 and Alt+; and Enter. It shows `^[*^[!^[;`. Ctrl+C ends it.
   AltGr characters on the German layout (AltGr+7 `{`) still arrive as typed.
2. **Meta in Vim.** Add `nmap <M-*> dd` to keymap.txt (**Open Keymap File**) and save. In
   normal mode, Alt+Shift+8 deletes the line. Remove the line from keymap.txt afterwards.
3. **Non-ASCII text in a CRLF file** (`core.autocrlf=true` checkout). With Vim off, type
   `é 👍🏽 漢字` (Win+. opens the emoji panel; the Microsoft Pinyin IME types `漢字`). Press
   Left once and Enter: `字` moves to the next line. With Vim on, `A` then `ñ🇫🇷`, Esc, `x`:
   the whole flag goes. Save; `git diff` shows CRLF line endings only.
## Vim repeats, Replace mode and long macros (hardening U)

Batch U fixed 7 findings of a review of batch R and 4 its tests found (ADRs 1220–1229).
Linux runs these in tests and the `vim-mode` and `crlf-line-endings` journeys; the input
method steps need Windows. Report any step that fails, with the layout's name and a
screenshot.

1. **Replace mode with an input method.** Turn on Vim mode and add the Microsoft Pinyin
   IME. On a line `abcd`, press `0R`, type `hanzi` and pick `汉字`: it replaces `ab` (since
   hardening Z the text being composed shows as you type). Press Backspace twice: `ab` comes
   back. Esc.
2. **Marks after a commit.** On a line below, `ma`, then go up and `A`, type `汉字` with
   the IME, Esc. `` `a `` goes back to the marked line, not to the file's start.
3. **A long macro stays live.** On a line, `qaA!` Esc `q`, then `20000@a`. The window keeps
   painting, and Esc stops the run within a second with a few `!` added; `u` takes them
   back.
4. **A CRLF file** (`core.autocrlf=true` checkout): `o`, type `x`, Esc, `k.` gives two `x`
   lines; save, and `git diff` shows CRLF line endings only.

## A long session (hardening P)

Batch P made the soak run the whole IDE on Linux (ADRs 1170–1171). The soak does not run
on Windows, so these checks are by hand, with Task Manager's Details tab showing the
Handles and Threads columns for `iridis.exe`. Report the numbers before and after.

1. **Terminals.** Open 10 terminal tabs; in one run `for /L %i in (1,1,200000) do @echo %i`;
   close all but one. Iridis's handles come back to within ~20 of where they started, and
   no `conhost.exe` or `OpenConsole.exe` children stay for the closed tabs (Process
   Explorer shows the tree).
2. **IEx and the runtime.** Run a project in IEx, evaluate `1 + 1`, Stop App; then Run,
   open the runtime view and the supervision graph, Refresh, close, Stop App. Do this five
   times. Afterwards no `erl.exe` or `werl.exe` is left besides Expert's, and the thread
   count is the same as after the first time.
3. **The debugger.** Set a breakpoint in a test, Debug it, Step Over, Continue, Stop. Five
   times: the handle and thread counts settle.
4. **A branch switch with many files open.** Open 30 files across two split groups, run
   `git checkout <another branch>` in a terminal, then back. No tab stays dirty.

## Review of batch Q (hardening S)

Batch S fixed the rest of the review of batch Q (ADRs 1200–1204). Report any check that
fails, with a screenshot.

1. **Iridis inside WSL keeps a stale `index.lock`.** Run the Linux build of Iridis inside
   WSL 2 (WSLg), with a repository in your WSL home, and `touch .git/index.lock`. Commit:
   it says the repository is locked. **Git: Remove Stale Index Lock** keeps the lock, and
   the message says Iridis runs in WSL, where programs on Windows can use the repository.
   Repeat with Iridis started as `env -u WSL_DISTRO_NAME iridis` (without the variable):
   the same message.
2. **A killed Credo run leaves nothing in the project.** Run **Run Credo** and, while it
   runs, end Iridis in Task Manager (End task on `iridis.exe`). No `erl.exe` or
   `beam.smp.exe` is left, and no `erl_crash.dump` appears in the project. Do it five times.
3. **Open Settings File while the settings are locked.** In PowerShell, hold the lock for
   15 s:
   `$f=[IO.File]::Open("$env:LOCALAPPDATA\Iridis\settings.lock",'OpenOrCreate','ReadWrite','ReadWrite'); $f.Lock(0,1); Start-Sleep 15; $f.Close()`
   (or the folder in `IRIDIS_DATA_DIR`). Press Ctrl+, in Iridis at once: the window keeps
   drawing, and the settings file opens when the 15 s are up.

## Review of batches P and S (hardening W)

Batch W fixed the review of batches P and S (ADRs 1240–1243). Report any check that fails,
with a screenshot.

1. **A file another program keeps rewriting.** Open a project and a file in it, say
   `notes.txt` (a few thousand lines), and leave it unedited. In PowerShell, rewrite it
   for 20 s:
   `1..2000 | % { Set-Content notes.txt ((1..3000 | % { "line $_" }) + "rewrite $_"); Start-Sleep -Milliseconds 10 }`.
   Iridis keeps drawing and typing in another tab stays smooth; Task Manager shows its
   memory steady; when the loop ends the tab shows `rewrite 2000` at the end, not dirty.
2. **Settings locked by another Iridis.** Hold the lock for 60 s as in "Review of batch Q"
   step 3 (`Start-Sleep 60`). In Iridis press Ctrl+, about 20 times, then Ctrl+= eight
   times and Ctrl+- four times. The window keeps drawing; after a second the status bar says
   it is waiting for another Iridis to finish with the settings; a file changed by another
   program meanwhile still reloads. When the lock is free the settings file opens once, and
   it has `editor.font_size` 17 (the last zoom: 13 + 8 − 4). Ctrl+0 resets it.
## Refresh, focus and two Expert windows (hardening V)

Batch V made Refresh Project ask before it ends work, kept the focus on a file just opened
from Go to File, and made two Experts take turns building their engine (ADRs 1230–1232).
Linux runs these in the `new-project` journey and a gated Expert test; these need Windows.
Report any step that fails, with a screenshot.

1. **Refresh asks while a terminal works.** In a terminal tab run `ping -n 600 127.0.0.1`,
   then Refresh Project (Command Palette). A dialog "Refresh Project?" says "Refresh
   Project ends 1 terminal." Cancel: the ping goes on. Refresh Project again, Refresh: the
   folder reopens and the tab is gone. With only an idle shell, Refresh Project reopens at
   once, without a question. (On Windows the check is whether the terminal's job holds a
   process besides the shell and console hosts.)
2. **Refresh with the app running.** Run the project in IEx, then Refresh Project: the
   question names "stops the IEx session". Cancel keeps IEx and its state.
3. **Go to File after a fetch.** Add a dependency with the fetch panel, and while it
   finishes press Ctrl+P, pick a file and type at once: the letters go into the file.
4. **Two windows, one engine cache.** Quit Iridis, delete
   `%LOCALAPPDATA%\expert\Cache\<version>` (Expert rebuilds it), then open two projects in
   two windows within a few seconds of each other. The second window's status bar says
   "Expert: waiting for another window" until the first's engine has started, then
   "Expert: ready"; Go to Definition works in both.

## Leaving a folder while work runs (hardening X)

Batch X made Open Folder, Quit and the window's close button ask before they end running
work, in one question with unsaved files (ADRs 1250–1252). Linux runs these in the
`leave-asks-first` and `rename-during-read` journeys; the close button needs Windows.
Report any step that fails, with a screenshot.

1. **The close button.** In a terminal tab run `ping -n 600 127.0.0.1`, then click the
   window's ×. A dialog "Close Iridis?" says "Closing Iridis ends 1 terminal." Cancel:
   Iridis stays and the ping goes on. Close: Iridis quits, and Task Manager shows no
   `PING.EXE`.
2. **Quit with unsaved text.** Type in a file without saving, start the ping again, then
   Ctrl+Q. One dialog "Quit Iridis?" names "You have 1 unsaved file." and "Quitting ends 1
   terminal."; no system dialog follows it. Save All saves the file and quits. With only
   unsaved text, Ctrl+Q shows the system dialog as before.
3. **Open Folder.** With the ping running, Ctrl+O and pick another folder: "Open Another
   Folder?" says "Opening another folder ends 1 terminal." Cancel keeps the folder; Open
   opens the other one and ends the ping.
4. **A background job.** In PowerShell run `Start-Process -NoNewWindow ping -ArgumentList
   '-n','600','127.0.0.1'` (the prompt comes back), then Ctrl+Q: the question still names
   the terminal.

## Review of batches W and V (hardening Y)

Batch Y fixed the review of batches W and V (ADRs 1260–1264). Linux runs these in tests
and the `new-project` journey; these need Windows. Report any step that fails, with a
screenshot.

1. **The keyboard after adding a dependency.** In a new project, add `jason` from
   Packages (Preview Change, Apply). As soon as the fetch panel shows, press Ctrl+P, type
   `test`, press Enter and type a letter: the test file opens and the letter goes into it.
   Repeat three times (Remove the dependency in between), once while the PC is busy.
2. **Expert's engine comes back by itself.** With a project open and "Expert: ready", end
   the newer of Expert's two `erl.exe` processes in Task Manager (the engine node). Within
   a few seconds the status bar shows Expert's work, then "Expert: ready" again, and Go to
   Definition works without Restart Expert.
3. **Where the engine lock lives.** With a project open, `%LOCALAPPDATA%\expert\Cache`
   holds `iridis-engine.lock` (Erlang's cache folder; with `LOCALAPPDATA` unset Expert and
   Iridis both use `%APPDATA%\expert\Cache`).

## Build the zip on your PC (WX-01, pending on Windows)

You can now build this zip yourself on Windows with one command. Please try it once and
send the output. You need [rustup](https://rustup.rs) and Visual Studio Build Tools 2022
with "Desktop development with C++". The full steps are in
`docs/demo/build-windows-locally.md` in the repository.

```powershell
git clone https://github.com/jwsinner/iridis.git
cd iridis
cargo xtask demo windows
```

Expected:
1. Three lines first: `rust: … standard library installed` (or `added`), `MSVC: …` and
   `Windows SDK: …\fxc.exe`.
2. After the build (the first one takes a while), `shaders: 16 DXBC blobs embedded, all 16
   names byte-identical to the committed fxc output`. A `WARNING … differ` line instead
   means your SDK's fxc made different bytes. That is still a working exe, but please send
   the line.
3. No `WARNING privacy` line. If there is one, send it: it means the exe still holds your
   user folder or user name.
4. `wrote …\target\demo\Iridis-demo-windows-x86_64.zip`. Unzip it somewhere else and start
   `iridis.exe`. It should open `sample_project` as the published zip does.

If you skip the Build Tools, the command should stop before building, name what is
missing and print the `winget` line that installs it.

### Checks added by WX-02 (ADRs 1236 and 1238)

These need a Windows PC. Where a step expects a message, the command should print it
before the build starts. Report any step that behaves differently, with the full output.

1. **Privacy check.** In the checkout, run `cargo xtask check-private`. Expected: `… tracked
   files: no home folder or user name of this machine`, even if your Windows user name is an
   ordinary word (Mark, Will, Grace). Then run `whoami > who.txt`, then `cargo xtask
   check-private --file who.txt`. Expected: one trace, your `machine\name`. Delete
   `who.txt`.
2. **GNU host (optional).** Run `rustup set default-host x86_64-pc-windows-gnu`, then
   `cargo xtask demo windows`. Expected: "the Rust toolchain is x86_64-pc-windows-gnu, a
   GNU (MinGW) one" with the `rustup set default-host x86_64-pc-windows-msvc` line, and no
   `rustup target add`. Run that line to switch back.
3. **Visual Studio Preview only (if you have it).** On a PC where the C++ tools are
   installed only through Visual Studio Preview, the `MSVC:` line should show the Preview
   folder, and the build should go ahead.
4. **ARM64 PC (if you have one).** Without "MSVC v143 - VS 2022 C++ ARM64/ARM64EC build
   tools", the message should name that component and
   `rustup set default-host x86_64-pc-windows-msvc`. With the component installed, the build
   should go ahead.

## Vim Replace mode with an input method (hardening Z)

Batch Z fixed 5 findings of a review of batch U and one its tests found (ADRs 1270–1274).
Linux runs the Vim ones in tests and the `vim-mode` journey (a click during a long macro);
the input method steps need Windows. Report any step that fails, with the IME's name and a
screenshot.

1. **The composition shows in Replace mode.** Turn on Vim mode and add the Microsoft Pinyin
   IME. On a line `abcd`, press `0R` and type `hanzi`: the letters being composed show at
   the cursor. Pick `汉字`: it replaces `ab`. Press Backspace twice: `ab` comes back. Esc.
2. **Backspace and Enter while composing** belong to the IME: `0R`, type `han`, Backspace
   shrinks the composition and leaves the line alone; Enter commits it, which replaces
   characters; the line is not split.
3. **Microsoft Japanese IME.** On `abcd`, `0R`, type `kanji`, Space to convert, Enter to
   accept: the two characters replace `ab`. Esc, `u` takes it back in one step.
4. **An emoji with a skin tone.** Win+. (the emoji panel), pick 👍🏽 while `R` is on a line
   `abc`: it replaces `a` only. Backspace: `a` comes back.
5. **A click stops a long macro.** On a line, `qaA!` Esc `q`, then `20000@a`, and click
   another line while it runs: the run stops, the caret goes where you clicked, and that
   line gets no `!`. The mouse wheel during a run scrolls and does not stop it.

## Review of batches X and Y (hardening AA)

Batch AA fixed a review of batches X and Y (ADRs 1280–1284). Linux runs these in tests and
the `leave-asks-first` and `rename-during-read` journeys. Report any step that fails, with
a screenshot.

1. **One question at a time.** With `ping -n 600 127.0.0.1` running in a terminal, press
   Ctrl+Q, then click the window's × and press Ctrl+O: only the one "Quit Iridis?" dialog
   shows. Cancel, then Ctrl+Q again asks once more.
2. **Two renames while a file reloads.** With a clean file open, in PowerShell run
   `Rename-Item a.ex b.ex; Start-Sleep 2; Rename-Item b.ex c.ex` in its folder. The tab
   ends on `c.ex`; Ctrl+S saves `c.ex` and creates no `b.ex`.
3. **Signing out or shutting down does not ask (known, not changed).** With the ping
   running and unsaved text, sign out: Windows ends Iridis without its question (GPUI
   answers the system's end-of-session query itself, ADR 1280). When you sign back in and
   start Iridis, the unsaved text is offered back from the recovery snapshots. Report if it
   is not.

## Vim macros (hardening AB)

Batch AB fixed 4 findings of a review of batch Z (ADRs 1290–1293). Linux runs them in
tests and the `vim-mode` journey; the click step goes through Windows' own mouse code.
Report any step that fails, with a screenshot.

1. **A click outside the editor stops a long macro.** On a line, `qaA!` Esc `q`, then
   `20000@a`, and while it runs click the empty part of the file tree (below the last
   file): the text stops changing within a second. Click in the editor, `u` takes the `!`
   back.
2. **A macro with an IDE action runs to the end.** Add the line `nmap Q input::MoveDown` to
   keymap.txt (Settings → Open Keymap File) and open a file of at least 20 lines. `:6`, then
   `qcQ6GA!` Esc `q`, `u`, `300@c`: the run ends after about half a second with no "Macro
   interrupted", and the file has 300 more `!`. `u` takes them all back in one step.

## When the system ends Iridis (hardening AC)

Batch AC (ADR 1300) keeps the work when Windows ends Iridis at a sign-out, restart or
shutdown: GPUI still answers the system's question itself, so nothing is asked, but every
unsaved file's text is written to its recovery snapshot first, the session and settings are
written, and then Iridis stops its processes. This replaces step 3 of the batch AA list
above. Linux runs the same path in `cargo xtask crash` (`display-gone-mid-edit`: GPUI
quitting by itself); Windows is built for it unseen (xwin clippy). Report any step that
fails, with a screenshot and Iridis's log (Help → Open Log Folder).

1. **Sign out with unsaved text.** Type a line in a file without saving and, within a
   second, sign out (Start → your account → Sign out). Sign back in and start Iridis: the
   unsaved text is offered, the last line included. Restore puts it back. The log of the
   ended session (Help → Open Log Folder, the previous `iridis.log`) has a line
   "system end: … kept for the next start".
2. **Restart with work running.** With `ping -n 600 127.0.0.1` in an Iridis terminal, the
   app running (Run) and unsaved text, restart Windows. After it comes back, Task Manager
   shows no `ping`, `erl` or `beam.smp` left from Iridis, and the text is offered.
3. **Settings just changed.** Press Ctrl+= (zoom in) and sign out at once. After signing
   back in, Iridis starts at the larger size.
4. **An ordinary quit is unchanged.** Ctrl+Q with unsaved text asks, as before; Don't Save
   quits and the next start offers nothing.

## Vim Replace mode (hardening AE)

Batch AE fixed the findings of a review of batch AB (ADRs 1320–1324). Linux runs them in
tests and the `vim-mode` journey; the click and the input method go through Windows' own
mouse and input code. Report any step that fails, with a screenshot.

1. **Backspace after a click in Replace mode.** On a line `abcd` with a line `efgh` below,
   `0R`, type `XY`, then click between `f` and `g` on the next line and press Backspace:
   the caret moves left and no text changes. Type `Z`: it replaces `f`. Backspace: `f` comes
   back. Esc, `u` takes it all back.
2. **Replace mode with an input method, then Backspace.** Add Microsoft Pinyin (Settings →
   Time & language → Language & region). On a line `abcdef`, `0R`, type `ni` and pick 你:
   it replaces `a`. Backspace: `a` comes back, and nothing else changes. Esc.

## Review of the system end (hardening AF)

Batch AF (ADRs 1331–1333) keeps every unsaved file at the end of a session, however many,
within one time limit. Linux runs it in `cargo xtask crash` (`sigterm-many-dirty`); the
Windows end of a session runs the same code unseen (xwin clippy). Report any step that
fails, with a screenshot and Iridis's log.

1. **Many unsaved files.** Open a project, open 20 or more of its `.ex` files (Quick Open,
   one by one), then Find in Project (Ctrl+Shift+F) a word they all have, type a
   replacement, Preview Replace, then Replace. Without saving, sign out at once. Sign back
   in and start Iridis: the question offers every one of those files ("Restore unsaved
   changes to N files?"), and the previous log's "system end: N unsaved file(s) kept"
   line has the same N.
2. **A save in flight.** Type in a file on a slow or network drive, press Ctrl+S and sign
   out at once. After signing back in: the file holds the saved text, or the next start
   offers it; never neither.

## Review of the system end (hardening AI)

Batch AI (ADRs 1360–1367) fixes the review findings of batch AF. Linux runs them in `cargo
xtask crash`; the Windows end of a session runs the same code unseen (xwin clippy). Report
any step that fails, with a screenshot and Iridis's log.

1. **A renamed file with unsaved edits, then a sign-out.** Type a line in a file without
   saving, wait two seconds, rename it in Iridis (Rename…, F2), wait two seconds more and
   sign out. Sign back in and start Iridis: the question names the new file (not "deleted
   since"); Restore puts the line into the renamed file and Ctrl+S writes it. No file with
   the old name comes back.
2. **A save in flight at a sign-out.** In a file on a network drive or a USB stick, press
   Ctrl+S, type one more line and sign out at once. After signing back in: the file holds
   the saved text, the line typed after it is offered, and the row does **not** say "the
   file changed on disk since".
3. **The end is bounded.** With a file open from a network share that you then disconnect
   (unplug the cable, or stop the share), press Ctrl+S in it and sign out at once. Windows
   should not show "Iridis is preventing you from signing out" for more than a few seconds:
   Iridis ends itself within about 4 seconds. Its log (`iridis.log`) ends with "system end:
   still running 4.0 s after a quit Iridis did not start …: exiting now", or a clean end.

## Saves and moves (hardening AM)

Batch AM (ADRs 1400–1404) fixes the review findings of batch AK. Linux runs them in
`ide-doc`'s `tests/strays.rs` and the crash case `move-mid-save`; NTFS's case-insensitive
names, its file ids and the Recycle Bin run unseen here (xwin clippy). On Windows a save
does not see a move inside its own write (ADR 1402): it relies on the watcher's rename.
Report any step that fails, with a screenshot and Iridis's log.

1. **A case-only rename never loses the file.** Open `Money.ex`, type a line, press Ctrl+S
   and at once, in PowerShell, `Rename-Item Money.ex money.ex`. When the save ends: the
   folder holds the file under one of the names, **with the line**; nothing is in the
   Recycle Bin; the tab has no unsaved dot.
2. **Another program's move during a save.** On a network share or a slow USB stick, open a
   file of a few MB, type a line, press Ctrl+S and at once `Move-Item a.ex b.ex` in
   PowerShell. Either the tab ends at `b.ex`, clean, with the line (no `a.ex` left, or the
   copy under the old name in the Recycle Bin, where Restore works), or, if the move was not
   seen, the tab stays at `a.ex` with the line and `b.ex` keeps the old text: say which, and
   attach Iridis's log. A file must never be lost either way.
3. **A file you keep under the old name stays.** As in step 2, but put a new file at the old
   name right after the move (`Copy-Item b.ex a.ex`): `a.ex` is still there afterwards.

## Review of the system end (hardening AK)

Batch AK (ADRs 1380–1384) fixes the review findings of batch AI. Linux runs them in `cargo
xtask crash` (`rename-mid-save`, `sigterm-mid-save`); the Windows exit at once and Windows'
own rename and file-sharing rules run unseen (xwin clippy). Report any step that fails,
with a screenshot and Iridis's log.

1. **The end's exit at once.** As in the hardening AI step 3: open a file from a network
   share, disconnect the share, press Ctrl+S in that file and sign out at once. Iridis must
   be gone within about 5 seconds (no "Iridis is preventing you from signing out" after
   that). After signing back in: Iridis's log (`iridis.log`) ends with "system end: still
   running 4.0 s after …: exiting now", or a clean end; Event Viewer → Windows Logs →
   Application has **no** "Application Error" or Windows Error Reporting entry for
   `iridis.exe` at that time (the exit is `TerminateProcess`, not a crash).
2. **A rename while a save is running.** In a file on a network share (or a slow USB stick),
   type a line, press Ctrl+S and at once rename the file in Files (F2, a new name, Enter).
   When the save ends: the tab shows the new name and no unsaved dot, the renamed file has
   the line, and **no file with the old name** is in the folder (refresh Explorer). No
   question about the old name is asked.

## Vim Ctrl-o (hardening AH)

Batch AH fixed the findings of a review of batch AE (ADRs 1350–1358). Linux runs them in
tests and the `vim-mode` journey; an input method's text goes through Windows' own input
code, which the journey cannot drive. Report any step that fails, with a screenshot.

1. **An input method's text right after Ctrl-o.** Add Microsoft Pinyin (Settings →
   Time & language → Language & region). On a line `xyz` with a line `xyz`
   below, with your usual keyboard, `0i`, type `a`, then Ctrl-o `l`. Switch to Pinyin
   (Win+Space), type `ni` and pick 你: the line reads `ax你yz`. Esc, then `j0.`: the second
   line reads `你xyz` (not `axyz`). `u` twice takes both 你 back.

## Vim Ctrl-o (hardening AL)

Batch AL fixed the findings of a review of batch AH (ADRs 1390–1396). Linux runs them in
tests and the `vim-mode` journey; going to another tab from insert mode runs through the
language server and the window's own tab code on Windows, so try it there. Report any step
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
and the editor's own undo steps from the Windows keyboard are worth trying there. Report any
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

## Third-party software

Iridis is built on open-source components. Their licences and notices are in
`THIRD-PARTY-NOTICES.txt`, next to `iridis.exe`.

Iridis itself is licensed under the Apache License 2.0: see `LICENSE` and `NOTICE`, next
to the third-party notices.

## Reporting issues

Open an issue at <https://github.com/jwsinner/iridis/issues> with the bug template (its
fields are in `docs/alpha/issue-template.md`). **? → Export Diagnostics…** collects the version, OS,
GPU, toolchain report, trace, logs and settings into one zip you can review first (see
above). Otherwise, include:

- what you did, what you expected, and what happened (a screenshot helps);
- your Windows version, and your GPU if it's a rendering problem;
- `%LOCALAPPDATA%\Iridis\logs\iridis.log`. The palette command **Open Log Folder** opens it.
  The previous run's log is next to it as `iridis.previous.log`.

Overruling a design decision works the same way. Name the ADR in `docs/adr/` (this demo's
decisions are 0030–0034), and say what you'd rather have.
