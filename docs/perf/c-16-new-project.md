# C-16 New Project wizard: performance

Measured 2026-12-18/19 on the shared Linux machine (i7-11850H, 16 threads, Ubuntu 24.04)
under load from other lanes. Elixir 1.20.5 / OTP 29.2, phx_new 1.8.19, igniter_new 0.5.35.
Decisions are in ADRs 0480–0487. C-16 adds no budget and nothing to the open path
(`launch.cold`, `ttw.s1`): the wizard is built on first use, and everything it reads runs on
workers.

## Opening the wizard

The `new_project.open` log line: from the action to the page's first frame. Debug build,
Xvfb with llvmpipe, in the `iridis-linux-run` image, six openings:

| Measure | Values |
|---|---|
| Action → first frame of the page | 50.5, 52.9, 56.0, 57.7, 82.2 (loaded) ms |
| Toolchain (no project) + archives + Rebar3, on a worker | 187–231 ms (746 ms under load) |
| `mix help phx.new` read and parsed, on a worker, once per generator version | 283–367 ms (969 ms under load) |
| `mix help igniter.new`, when an installer package is picked | 333 ms (995 ms under load) |

The page draws at once with "Looking for Elixir…"; the toolchain line, the archive list and
the flags' enabled state arrive a few hundred ms later. The second opening in a session reuses
the cached toolchain and help.

## Generating

| Project | Time | Where measured |
|---|---|---|
| `mix new <app> --sup` | 274–375 ms; `mix test` in it 496–611 ms | gated test, 6 runs |
| `mix new shop_core --sup` from the page | 0.3 s, then opened trusted | GUI (driver) |
| `mix phx.new` (five option sets, `--no-install`) | 376–463 ms each | gated test |
| `mix igniter.new shop --with phx.new --with-args="--database postgres --no-version-check" --install oban --yes --no-installer-version-check` | 58.2 s (fetches the dependencies from hex.pm, compiles them, runs Oban's installer) | GUI (driver), network |
| `mix test` in that project (PostgreSQL 17 in container `c16-pg`) | 5 passed; 31 s the first time (compile), 0.7 s after | `mix test` |
| `mix local.rebar --force` from the Required row | about 6 s (a download) | GUI |
| Cancel during a running generator | the run ends ~30 ms after Cancel; the staging folder is gone | gated test |

Planning the command, the tree prediction and name validation run on every keystroke on
the UI thread and are microseconds (string work over at most a few dozen entries).

## Checks

- `cargo xtask perf check-budgets`: see the progress entry (run on this branch).
- No paired launch runs: the startup path is unchanged. The only additions outside the
  wizard are one action, one palette entry, a welcome-screen button and one embedded icon
  (`folder-plus`, a few hundred bytes).
