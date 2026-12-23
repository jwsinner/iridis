# 0742 — Running the user's Neovim: ask once with the exact command, block downloads, guard the config folder, stop at 10 s

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0011 (owned processes), 0740, 0741, 0749

## Context
Running `nvim --headless` runs the user's config and every plugin it loads. A plugin
manager can clone or update plugins, Mason can download servers, and treesitter can compile
parsers. A config can also prompt, loop, or write into its own folder (lazy-lock.json). The
ticket asks Iridis to ask once and say exactly what will run, to offer a paste/open-file
path, to stop after 10 s, to detect hangs and network attempts, report them, and never hang
the IDE.

## Research
- With `http_proxy`, `https_proxy`, `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `all_proxy`
  pointing at a local listener that refuses every request, lazy.nvim's git, curl,
  treesitter's downloads and Mason's registry fetches all failed at once. The listener sees
  `CONNECT github.com:443` (or the absolute URL) and records the host:
  `api.github.com, api.mason-registry.dev, github.com` for LazyVim and kickstart.
- `GIT_TERMINAL_PROMPT=0` stops git from asking for credentials. With `SSH_CONNECTION` set,
  LazyVim sets `clipboard` to "" (its OSC 52 rule), so the run removes `SSH_*`, and also
  `NVIM` and `NVIM_LISTEN_ADDRESS` (a terminal inside Neovim) and `NO_PROXY`.
- ide-proc's `wait_timeout` and `stop(grace 0)` end the process group, so git and curl
  children go too. Tested with an `init.lua` that loops forever: stopped at 10.0 s on
  0.9.5, 0.11.7 and 0.13.0 (`run::tests::real_nvim_hang_and_guard`).
- A grandchild that left the group could keep stderr open, so the stderr reader is joined
  with a 500 ms timeout.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. Run with no network block | same | plugins may install or update during an import | surprising | changes the user's plugin state |
| B. A sandbox (namespaces, seatbelt, AppContainer) | heavy, per OS | three implementations | same | out of scope for the alpha |
| C. A refusing proxy plus a snapshot of the config folder, put back afterwards | one listener thread for the run | portable, tested | the report lists blocked hosts and restored files | a tool that ignores proxy variables still reaches the network |

## Decision
C, with consent:
- **Consent.** The dialog shows the exact command line (`run::command_line`) and the config
  folder. It says the config and its plugins run, that downloads are blocked, that the
  folder is put back, and that the run stops after 10 s. Next to it are the options that run
  nothing: read init.lua, paste a config, or open a file. Nothing runs until the user clicks
  "Run Neovim", and nothing is saved until the report's Save.
- **Network.** A `127.0.0.1:0` listener answers 403 and records hosts; the six proxy
  variables point at it. When the listener cannot start, port 9 is used, which nothing
  listens on.
- **Config guard.** Before the run, `Guard::take` snapshots the config folder: up to 4000
  files, 4 MiB each, 32 MiB in all, skipping `.git`. Afterwards a changed file is written
  back and a new file or folder is removed. A partial snapshot never removes anything. Each
  restoration is a report note ("lazy-lock.json was changed and has been put back").
- **Time.** Ten seconds (`run::TIMEOUT`). Then the process tree is stopped, the report says
  the run did not finish and why that usually happens, and, when init.lua or init.vim exists,
  it is read without running and that report is shown instead.
- **Isolation.** The working folder is a fresh temporary folder (no project `.nvim.lua`);
  swap and ShaDa are off (`-n -i NONE`). Stdin and stdout are null and stderr is capped at
  64 KiB.

## Reasoning
1. Performance: the run happens off the UI thread and is bounded. The IDE never waits on it.
2. Developer experience: the user knows what will run before it does, and can always import
   without running anything.
3. UI polish: blocked downloads and restored files appear as plain notes, not as errors.

## Consequences
- A plugin that downloads without honouring proxy variables (a raw socket) is not blocked.
  The report cannot list such a download either. This is noted in docs/alpha/vim-mode.md.
- Files in `stdpath("data")` and `stdpath("state")` (plugin folders, logs) are not guarded;
  with downloads blocked they change little.

## How to overrule
Drop the proxy (`run.rs`) and the guard (`guard.rs`). The consent text in `view.rs` then
needs to change too.
