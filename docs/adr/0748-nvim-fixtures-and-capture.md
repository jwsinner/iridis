# 0748 — Fixtures: LazyVim starter, kickstart.nvim and a hand-written init.vim, dumped once by a real Neovim, redacted, re-captured by a gated test

**Status:** accepted. Lead note (2026-12-23, V-02 merge): the `fixtures/manifest.toml` entry below was applied unchanged.
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0740, 0741, 0750

## Context
The ticket asks for fixtures from LazyVim (Apache-2.0), kickstart.nvim (MIT) and a
hand-written init.vim. The real Neovim dump is to be captured once as JSON, with notes on how
it was captured, so normal tests need neither Neovim nor network. A gated test re-captures
when Neovim is available. Only the needed config files may be copied, with their licences,
and real paths and names must be redacted. Neovim must never be bundled.

## Research
Sources:
- LazyVim/starter at 803bc181d7c0d6d5eeba9274d9be49b287294d99 (the LazyVim plugin it
  installed was 855de2264b7522ee0946c75127acc2ddca674e1b);
- kickstart.nvim at 33f589f6116566c8d520f34a5528331f51134a4f, which uses `vim.pack` and needs
  Neovim 0.12 or later.

The dump was captured with Neovim 0.13.0. The dump script was also checked on 0.9.5 and
0.11.7.

Callback excerpts in the dumps (up to 8 lines each) come from:
- Apache-2.0: LazyVim, lazy.nvim, snacks.nvim, flash.nvim, LuaSnip and Neovim's runtime;
- MIT: gitsigns.nvim, mini.nvim, mini.ai, telescope.nvim and blink.cmp.

No GPL plugin contributed an excerpt. bufferline.nvim (GPL-3.0) is in LazyVim's set, but its
maps are command strings with no body.

## Decision
- `crates/ide-nvim/tests/data/<name>/config/` holds the config files only (LazyVim's
  `init.lua`, `lua/config/*`, `lua/plugins/example.lua`, `lazy-lock.json`, `lazyvim.json`
  and `LICENSE`; kickstart's `init.lua`, `nvim-pack-lock.json` and `LICENSE.md`; the
  init.vim).
- `dump.json` is the runner's output, redacted by `Dump::redact`: the stdpath folders become
  `$CONFIG` `$DATA` `$STATE` `$CACHE` `$VIMRUNTIME` and the home folder `~`, and the paths
  block is dropped. `to_fixture_json` sorts the output, drops the run time and turns the
  proxy port into `<proxy>`.
- Goldens per fixture: `report.golden` and `keymap.golden`. kickstart and init.vim also have
  `static.report.golden` and `static.keymap.golden`, and `lazyvim/coverage.golden` holds the
  coverage. `IRIDIS_BLESS=1` rewrites them.
- `fixtures::recapture` runs when `IRIDIS_NVIM` and `IRIDIS_NVIM_FIXTURE_HOMES` (plugin data
  installed once) are set. It copies each config to a temporary `XDG_CONFIG_HOME` and runs
  the import's own runner with downloads blocked. With `IRIDIS_BLESS=1` it rewrites the
  dumps; otherwise it checks the fresh dump against the goldens.
- `run::tests::real_nvim_hang_and_guard` (gated on `IRIDIS_NVIM`) checks the 10 s stop on an
  infinite loop and the config guard.
- `tests/data/README.md` records the sources, licences, dates and commands.

**Proposed `fixtures/manifest.toml` entry** (lead-only file; not edited here):

```toml
[[fixture]]
name = "nvim-import-configs"
kind = "committed"
path = "crates/ide-nvim/tests/data"
spec = "V-02 (ADR 0748)"
description = "LazyVim starter @ 803bc181 and kickstart.nvim @ 33f589f6 config files, a hand-written init.vim, the JSON each produced under Neovim 0.13.0 (paths redacted), and the import's golden reports, keymap blocks and LazyVim coverage; re-captured by IRIDIS_NVIM=<nvim> IRIDIS_NVIM_FIXTURE_HOMES=<homes> cargo test -p ide-nvim --test fixtures recapture"
licence = "LazyVim starter Apache-2.0; kickstart.nvim MIT; callback excerpts Apache-2.0/MIT (see tests/data/README.md); init.vim and goldens LicenseRef-Proprietary (Iridis)"
size = "29 files, 520 KB"
budgets = []
produced_by = "committed"
```

The fields follow the hex-search-http-client entry, and `xtask/src/fixtures.rs` is the
schema.

## Reasoning
1. Performance: the fixtures are about 520 KB of JSON and text, read only by tests.
2. Developer experience: normal runs need no Neovim and no network. A re-capture is one
   command, and its README says how.
3. UI polish: the goldens are readable reports, so a reviewer sees what a user would.

## Consequences
- The excerpt licence check must be redone on a re-capture (README).
- No plugin code or Neovim binary is in the repository; the plugin homes live in a scratch
  folder.

## How to overrule
Replace the dumps with hand-written JSON (losing realism), or drop the excerpts from the
dump (losing translation accuracy; see ADR 0744).
