# Neovim import fixtures (V-02)

Three configs, each with what a real Neovim reported for it and what the import makes of it:

| Folder | Config | Licence | Source |
|---|---|---|---|
| `lazyvim/` | The LazyVim starter, unchanged | Apache-2.0 (`config/LICENSE`) | github.com/LazyVim/starter at 803bc181d7c0d6d5eeba9274d9be49b287294d99; the LazyVim plugin it installs was 855de2264b7522ee0946c75127acc2ddca674e1b |
| `kickstart/` | kickstart.nvim's `init.lua`, unchanged | MIT (`config/LICENSE.md`) | github.com/nvim-lua/kickstart.nvim at 33f589f6116566c8d520f34a5528331f51134a4f |
| `initvim/` | A hand-written Vim-script `init.vim` (Iridis's own) | the repository's | written for these tests |

Only the config files are here: no plugins and no Neovim. The dumps hold what Neovim reported
about each mapping, which includes up to eight lines of the Lua function behind it (the import
reads them to tell what a mapping does). Those excerpts come from LazyVim, lazy.nvim, snacks.nvim,
flash.nvim and LuaSnip (Apache-2.0), gitsigns.nvim, mini.nvim, mini.ai, telescope.nvim and
blink.cmp (MIT), and Neovim's runtime (Apache-2.0). No GPL plugin contributed an excerpt
(bufferline.nvim's mappings are command strings); re-check this list when re-capturing.

Each folder has:

- `config/`: the config folder (`~/.config/nvim`);
- `dump.json`: what `src/dump.lua` wrote when Neovim ran that config, redacted (paths become
  `$CONFIG`, `$DATA`, `$STATE`, `$CACHE`, `$VIMRUNTIME` and `~`, the blocking proxy's port
  becomes `<proxy>`, and the run time is dropped);
- `report.golden` and `keymap.golden`: the import report and the keymap.txt block for that dump;
- `static.report.golden` and `static.keymap.golden` (kickstart and init.vim): the same from the
  static reader, with no Neovim;
- `lazyvim/coverage.golden`: how many of LazyVim's leader mappings land on an Iridis action,
  and every miss with its reason.

`cargo test -p ide-nvim --test fixtures` checks all of them with no Neovim and no network. ide-ui
runs the same dumps through the app's own target and must match the same goldens.

## How the dumps were captured

On 2026-12-23, with Neovim 0.13.0 (the official Linux x86-64 release archive) on Linux:

1. Each config was copied into a scratch home and its plugins were installed once, with network,
   by starting Neovim on it (`nvim --headless "+Lazy! sync" +qa` for LazyVim; kickstart's
   `vim.pack` installs on first start). The init.vim config needs no plugins.
2. The dumps were then captured with the import's own runner, through the gated test:

   ```sh
   IRIDIS_BLESS=1 \
   IRIDIS_NVIM=/path/to/nvim \
   IRIDIS_NVIM_FIXTURE_HOMES=/path/to/homes \
   cargo test -p ide-nvim --test fixtures recapture -- --nocapture
   ```

   `IRIDIS_NVIM_FIXTURE_HOMES` holds `lazyvim/data`, `kickstart/data` and `initvim/data` (the
   installed plugins from step 1). The test copies each committed `config/` into a temporary
   folder, points `XDG_CONFIG_HOME` at it, runs the import (downloads blocked, as for users),
   and writes the redacted dump.

Without `IRIDIS_BLESS=1` the same test re-captures and checks that the fresh dump still gives the
committed goldens; with neither variable set it is skipped. Rewrite the goldens after a change to
the translation with `IRIDIS_BLESS=1 cargo test -p ide-nvim --test fixtures` and read the diff.

The dump script was also run by hand on Neovim 0.9.5 and 0.11.7 (the init.vim config, and the
`run::tests::real_nvim_hang_and_guard` test with `IRIDIS_NVIM` set). LazyVim and kickstart need
Neovim 0.11 and 0.12 or later.
