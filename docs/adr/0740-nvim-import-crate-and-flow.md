# 0740 — The Neovim import is a GPUI-free crate (`ide-nvim`) behind a `Target` trait; the app supplies what it has

**Status:** accepted
**Date:** 2026-12-23 · **Decided by:** implementing agent for V-02, under spec §13.0 · **Tickets:** V-02 · **Related:** ADRs 0678 (Vim lines in keymap.txt), 0673, 0681, 0685, 0741-0750

## Context
V-02 imports a Neovim user's mappings, leader and options into V-01's keymap.txt format.
The work has four parts that have nothing to do with GPUI: running Neovim and reading what
it reports, reading init.lua/init.vim without Neovim, translating mappings into Iridis
actions or keys, and writing the keymap block. Only the consent and report dialog is UI. The
translation must be checked against real configs (LazyVim, kickstart.nvim, an init.vim) in
golden tests, and ide-ui's tests only run in Docker (ADR 0371's build image), which makes a
golden loop slow.

## Research
- V-01's parser (`vim/mapping.rs`), Ex commands (`vim/ex.rs`), key notation (`vim/keys.rs`)
  and defaults live in ide-ui; the translator needs to ask them four questions: is this an
  action, does Vim mode run this Ex command, do these keys parse, and what is the default
  here.
- ide-proc already owns every child process (ADR 0011); ide-ui has the app's supervisor.
- A crate with ide-proc, serde and serde_json builds and tests on the host in seconds;
  ide-ui's test binary takes minutes in Docker.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| A. All in ide-ui | same | golden edits need a Docker build each time | same | ide-ui grows by ~4k lines of non-UI code |
| B. A crate that depends on ide-ui's Vim modules | same | would pull GPUI into the crate | same | dependency cycle |
| C. A crate with a `Target` trait; the app implements it; a replica in the crate's tests | same | goldens run on the host with no GPUI; the app's test checks the same goldens | same | the replica could drift from the app (caught by ide-ui's test) |

## Decision
C. `crates/ide-nvim` has `locate` (find `nvim` and the config folder), `run` (the owned
headless run, ADR 0741-0742), `model` (the dump), `statics` (the reader without Neovim, ADR
0747), `table` and `translate` (ADR 0744), and `report` (the text report and the keymap
block, ADR 0745). `translate(dump, &dyn Target)` asks the app what it has. ide-ui's
`nvim_import::AppTarget` answers from the live action list, `vim::ex_ok`,
`vim::keys::parse`, `mapping::defaults`, a table of the IDE's Ctrl keys outside macOS, and
the user's own keymap.txt lines. `crates/ide-nvim/tests/support` has a replica that reads
the action list and Vim defaults out of ide-ui's sources. Both run the same fixtures and must
produce the same golden files.

## Reasoning
1. Performance: nothing changes at runtime. The crate is only used when the user asks for an
   import, and all of its work runs off the UI thread.
2. Developer experience: changing a rule and blessing the goldens takes seconds on the host.
   The app's test (`nvim_import::tests`) stops the replica from drifting, because a
   difference fails the ide-ui suite and names the line.
3. UI polish: none.

## Consequences
- ide-ui depends on ide-nvim. ide-nvim depends on ide-proc, serde and serde_json, which are
  already in the tree.
- A new V-01 action or default changes the goldens. Bless them with
  `IRIDIS_BLESS=1 cargo test -p ide-nvim --test fixtures` and read the diff.

## How to overrule
Move the modules into ide-ui (`nvim_import/`) and run the goldens there; the API does not
change.
