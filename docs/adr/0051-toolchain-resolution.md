# 0051 — Toolchain resolution: order, version managers, shims, trust, login shell

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-08, under spec §13.0 (lead agent reviews) · **Tickets:** A-08 (used by A-04 status bar, A-09, C-01, C-02, C-05)

## Context
MX-02 and §8.4: resolve `elixir`, `erl`, `mix` by explicit paths, inherited environment or a
version manager (mise, asdf); record versions and provenance; diagnose missing and
out-of-window tools; never substitute another runtime silently. §9.2 and C-01: untrusted
projects read static declarations only and spawn nothing; running a version manager is
trust-gated. GUI launches may have a different `PATH` from a terminal. ADR 0011: every
toolchain process goes through `ide-proc`. Needed decisions: what to run and when, how to
invoke each manager, how to handle shims, what untrusted resolution can know, the login-shell
check, and which declaration files count.

## Research
- **Static version facts** (this machine; hex.pm OTP/Elixir builds, and the layouts of
  Homebrew, Debian, kerl/asdf/mise installs and the Windows installers): Elixir writes
  `<root>/VERSION` and `{vsn,"1.20.5"}` in `<root>/lib/elixir/ebin/elixir.app`; OTP writes
  `<root>/releases/start_erl.data` (`16.4.0.9 28`) and `<root>/releases/28/OTP_VERSION`
  (`28.5.0.10`). Executables sit at `<root>/bin/` (Elixir) and `<root>/bin/` or
  `<root>/erts-<v>/bin/` (OTP), reached through symlinks on Homebrew and Debian. Only the OTP
  release Elixir was compiled with is not on disk in a stable form.
- **Boot cost:** `elixir -e 'IO.puts(1)'` 154 ms wall (690 ms CPU) on this machine. The
  untrusted (files-only) resolution measured 0.15–0.3 ms; the trusted one 200–230 ms
  (dominated by the probe). On the hosted Windows runner: 6 ms untrusted, 409 ms trusted, with
  `elixir.bat` found through `PATHEXT` and the probe passing through `cmd.exe` intact.
- **`elixir` finds `erl` on `PATH`** (`ERL_EXEC="erl"` in `bin/elixir`; `"%ERTS_BIN%erl.exe"`
  in `elixir.bat`), and `mix` is `#!/usr/bin/env elixir`. So the child `PATH` decides which
  OTP and Elixir actually run: resolution must hand callers a `PATH` with the resolved bin
  directories first.
- **mise 2026.12.11** (installed to `~/.local/bin` from the release binary, SHA-256 checked;
  local toolchains registered with `mise link`): `mise env --json` returns `PATH` with the
  real install bin directories plus `MIX_HOME`/`MIX_ARCHIVES` (its Elixir backend keeps Hex
  per install), 12 ms. `mise ls --current --json` returns per tool `version`,
  `requested_version`, `install_path`, `source.{type,path}`, `installed`. A plain `[tools]`
  `mise.toml` needed no `mise trust`; one with an `[env]` template made both commands fail
  with "Config files in … are not trusted. Trust them with `mise trust`". In one directory
  `mise.toml` beat `.tool-versions`. mise keeps alias links in `installs/<tool>/` (`1.19 ->
  ./1.19.7-otp-28`, `latest`). Shims are symlinks to the `mise` binary in
  `<data>/shims`.
- **asdf** (docs and shims of 0.16+): `asdf which <cmd>` prints the real path; resolution is
  static (`.tool-versions` nearest-first, then `$HOME/.tool-versions`, `ASDF_<TOOL>_VERSION`);
  installs in `$ASDF_DATA_DIR/installs/<plugin>/<version>`; shims are scripts calling
  `asdf exec`. Exact versions only (plus `latest`, `ref:`, `path:`, `system`).
- **Windows:** Elixir ships `elixir.bat`, `mix.bat`, `iex.bat` (and extension-less Unix
  scripts that must not be picked); OTP ships `erl.exe`. `std::fs::canonicalize` returns
  `\\?\C:\…` paths, which `cmd.exe`/`%~dp0` in `elixir.bat` do not handle. `elixir.bat`
  passes `%*` to `erl.exe` after its own loop, with delayed expansion on during the loop.
  Scoop installs `<name>.exe` shims with a `<name>.shim` file (`path = "…"`).
- **Login shell:** VS Code reads the shell environment with `$SHELL -i -l -c` and a timeout;
  zsh reads `.zprofile` with `-l` and `.zshrc` only with `-i`, where most `PATH` and
  `mise activate` lines live. csh/tcsh do not accept `-l` with `-c`.
- **elixir_buildpack.config** (Heroku/Gigalixir) declares deploy versions; no local tool
  selects a toolchain from it.

## Alternatives

### D1. What to run, and when

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Files first (always), then one `elixir -e` probe for trusted projects only** | Untrusted resolve ≈ 0.2 ms, zero spawns; trusted adds one boot (≈ 150 ms, off the UI thread) | Status bar shows versions immediately even before trust; probe confirms it runs and reads compiled-with OTP and JSON in one boot | Versions visible at once | Untrusted versions are unverified (labelled "from files") |
| B. `elixir --version` + `erl -noshell -eval` + `mix --version` | Three boots (≈ 450 ms) | Familiar output | — | Spawns in untrusted projects (breaks C-01) |
| C. Files only, never run anything | Fastest | Cannot detect a broken install, compiled-with OTP or JSON | — | Silent breakage until the first job |

### D2. Resolution order (method `auto`, the default)

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Explicit setting if configured; else a version manager if declarations exist (mise for `mise.toml` or `MISE_*` variables, asdf for `ASDF_*`; for `.tool-versions` whichever is installed, both → whichever's shims come first on `PATH`, else mise); else inherited `PATH`; shims on `PATH` resolved through their manager; trusted and nothing found → login-shell `PATH` (warned)** | Manager run only when declared | Matches what the user's terminal does in the project | Provenance per tool | Heuristic for `.tool-versions` with both managers |
| B. Always inherited `PATH` unless configured | Fastest | Wrong toolchain for most mise/asdf users launched from a GUI (no shims on `PATH`) | — | — |
| C. Always ask the user | — | Friction on every project | Dialogs | — |

### D3. Invoking mise and asdf (trusted only)

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. mise: `mise env --json` (PATH + variables) and `mise ls --current --json` (provenance, installed flag), cwd = project; asdf: `asdf which elixir` / `asdf which erl`. Never override the manager's own trust (`mise trust`): report it with the command to run** | ≈ 25 ms for mise; asdf Go ≈ ms, shell asdf ≈ 100 ms each | Gets mise's `MIX_HOME` etc. so Mix finds the user's Hex; authoritative provenance | Clear fix text | Two spawns for mise |
| B. `mise which`/`mise where` per tool | 3–4 spawns | Misses mise's environment (Hex under `MIX_HOME`) | — | — |
| C. Run every job through `mise exec --` | One extra process per job, forever | — | — | Version manager on every hot path |
| D. Pass `MISE_TRUSTED_CONFIG_PATHS` to bypass `mise trust` | Same as A | One less step | — | Silently overrides another tool's security decision |

### D4. Untrusted projects and version managers

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Map declarations to install directories without running the manager (exact name; for mise also fuzzy `1.19` → newest `1.19.*`, `latest`, alias links; `path:`/`ref:`/`system`)** | Files only | Shows the right versions and paths before trust; same paths as trusted in tests | — | Exotic mise features (backends, `MISE_ENV` files) only resolved once trusted |
| B. Report only the declared strings | — | "1.19" without knowing what is installed | Less informative | — |

### D5. Shims

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Detect (manager shims dir; link to `mise`; `asdf exec` in a `shims` script; Scoop `.shim`), resolve to the real binary via the manager (trusted) or its install dirs (untrusted); keep both paths in the record** | One spawn saved per job (no shim indirection); one `stat`/small read to detect | Real paths in the doctor and job records | "via asdf shim" in the report | — |
| B. Run shims as-is | Shim overhead per job (asdf shell shims ≈ 100 ms) | Version depends on cwd at run time | — | — |

### D6. Login-shell `PATH` (macOS, Linux)

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `$SHELL -l -i -c 'printf …"$PATH"…'` with markers and a ≤ 10 s timeout, only when trusted and `elixir`/`erl` is missing, or on explicit request; use it for missing tools with a warning; report differences** | Zero cost in the common case | Fixes the macOS Dock-launch case like VS Code, but visibly | Explains the difference | Interactive rc files may print noise (markers handle it) or hang (timeout, tree killed) |
| B. Always read the login shell at startup | Shell startup (100 ms–1 s) on every launch | — | — | Runs user rc files for every project |
| C. Never; tell the user to configure paths | — | Common failure left to the user | — | — |

### D7. Declaration files

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `.tool-versions`, `mise.toml` and its variants (`.mise.toml`, `mise.local.toml`, `.config/mise.toml`, …), global `~/.tool-versions` and mise `config.toml`, `MISE_/ASDF_<TOOL>_VERSION`; not `elixir_buildpack.config`** | A few `stat`s per ancestor | What local tools actually use | — | — |
| B. Also `elixir_buildpack.config` | — | Would show deploy versions as if local | Misleading | — |

## Decision
D1 A, D2 A, D3 A, D4 A, D5 A, D6 A, D7 A. Further rules:
- Relative and empty `PATH` entries are skipped; the current directory is never searched.
  On Windows `PATHEXT` is honoured per directory (`elixir` finds `elixir.bat`, never the
  extension-less script); bin-directory siblings are looked up as `.exe`, `.bat`, `.cmd`.
- Paths are canonicalized with the Windows verbatim prefix removed (`search::real_path`).
- `mix` and `iex` are taken from the `elixir` installation's bin directory; one found
  elsewhere is a `SplitInstall` warning.
- The probe is `elixir -e <code>` whose code avoids `"`, `%`, `!`, `^`, `&`, `|`, `<`, `>`
  (strings via `~s()`), output one tab-separated tagged line; cwd = temp dir.
- Helpers run in exactly the resolved environment (`HostEnv::command`), and toolchain commands
  get `Toolchain::env` (`PATH` = resolved bin dirs + the manager's or inherited `PATH`, plus
  manager variables). Job records show variable names only; the doctor text shows `PATH` and
  only the names of other variables.
- Elixir compiled with a newer OTP major than it runs on is an error; with an older one a
  warning (works; a matching build is recommended).

## Reasoning
Performance first: in the common case (untrusted at open, or trusted with a cached answer
later) resolution is sub-millisecond and spawns nothing, and the trusted path costs one VM boot
instead of three. Running jobs with real binaries instead of shims removes a per-job
indirection. Developer experience: auto mode does what the user's terminal does in that
directory, including mise's Hex location; problems come with a fix and copyable text; the
macOS GUI-launch case is handled without the user configuring anything, but it is always
reported, so no runtime is substituted silently. The accepted risks are the `.tool-versions`
heuristic when both managers are installed (the user can set the method explicitly) and that
static mise resolution covers the common configurations only (trusted resolution is exact).

## Consequences
- **A-04 GUI:** `ide_mix::toolchain::probe_elixir(Duration)` and `ElixirProbe` are unchanged in
  shape; `Found.otp` is now the full OTP version (`29.2`). Preferred: call
  `ide_mix::resolve(&supervisor, &Request::new(Some(root), trust))` on a background thread,
  show `Toolchain::summary()` in the status bar and `diagnostic_text()` behind "Copy
  diagnostics"; `ElixirProbe::from_toolchain` maps the result for existing code.
- **C-01:** passes `Trust` from its store; `Toolchain::spawned` and the supervisor audit log
  show 0 spawns for untrusted projects (tested).
- **C-02, C-05, A-09:** build every toolchain command with `Toolchain::command(kind)`.
- **Caching** (follow-up, not needed for budgets yet): a trusted result can be cached keyed by
  the resolved paths and the mtimes of `elixir.app` and `OTP_VERSION`.
- The login-shell check is Unix-only; Windows has no equivalent problem (GUI and console
  processes share the user environment).

## How to overrule
- Never use the login shell: default `LoginShell::Never` in `Request::new`.
- Always run shims: drop the `detect_shim` branch in `toolchain::Ctx::search_path`.
- Prefer asdf for `.tool-versions`: change `auto_manager`.
- Bypass `mise trust`: add `MISE_TRUSTED_CONFIG_PATHS=<project>` in `manager_cmd` (not
  recommended).

## Revisions
