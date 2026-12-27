# Contributing to Iridis

Thanks for your interest. Iridis is an early alpha that changes quickly, so a short conversation first saves everyone time.

## Reporting bugs

Use the [bug template](https://github.com/jwsinner/iridis/issues/new/choose). Attach the zip from the toolbar's **?** → **Export Diagnostics…**: it redacts your user name and paths, and shows you every file before you save it.

## Before a pull request

- **For anything bigger than a small fix, open an issue first** and describe what you want to change. Work in flight may already cover it, or affect it.
- **Run `just check` before you push:** fmt, clippy, tests, guardrails and `cargo deny`. There is no hosted CI, so this is the check.
- **Write down decisions.** Behaviour and design decisions are recorded as [decision records](docs/adr/). If your change makes one, add an ADR using the format of the recent ones.
- **Keep to the performance budgets** in `perf/budgets.toml`. Speed comes first in this project.

## Code you bring in

Everything in Iridis must be compatible with Apache-2.0. In particular:

- **No GPL, LGPL, AGPL or SSPL code**, including ports and translations. That includes the GPL crates and source of Zed (its Apache-2.0 GPUI crates are fine), and the source of Vim, Neovim, IdeaVim and VSCodeVim. Their documentation, and running them to compare behaviour, are fine.
- **New dependencies need a licence `deny.toml` allows.** `cargo deny check` enforces this.
- **Git is run as a program only.** Don't link it as a library.

## Sign your commits (DCO)

Every commit needs a `Signed-off-by:` line, which `git commit -s` adds. It means you certify the [Developer Certificate of Origin 1.1](https://developercertificate.org/): you wrote the change, or otherwise have the right to submit it under the project's licence.

## Licence of contributions

Contributions are licensed under the [Apache License 2.0](LICENSE), as section 5 of the licence describes. There is no separate contributor agreement.
