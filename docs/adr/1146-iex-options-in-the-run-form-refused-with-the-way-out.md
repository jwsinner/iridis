# 1146 — The run configuration form keeps every argument, and refuses IEx options it cannot keep

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch M, under spec §13.0 · **Tickets:** hardening M (IEX-11) · **Related:** ADRs 1127

## Context
IEX-11: run configurations mangle `iex` options. The form shows a configuration's
arguments as one line (`join`) and splits it back on save (`split_args`). On main:
- **Quoting.** `join` quoted only words with whitespace and escaped only `"`.
  `C:\Users\me\.iex.exs` came back as `C:Usersme.iex.exs`. An apostrophe (`it's`) opened a
  quote that swallowed the rest of the line. Opening a configuration and saving it
  unchanged changed it. Typing a Windows path lost its backslashes even the first time:
  `split_args` took every `\` as an escape, so `priv\seeds.exs` became `privseeds.exs`
  (in the run form and in Run Mix Task).
- **IEx options.** An IEx configuration is `iex -S mix <args>`: its arguments go after
  `mix`. Typing `iex --sname dev --cookie c -S mix phx.server` stripped nothing, because
  the line did not start with `iex -S mix`. It ran `iex -S mix iex --sname dev …`, which
  makes Mix look for a task named `iex`.

## Decision
1. **`join` quotes** a word that is empty or has whitespace, `'`, `"` or `\`, and escapes
   `"` and `\` inside the quotes. `split_args` gives back the same words.
2. **A backslash is kept unless it escapes.** In double quotes `\` escapes `"` and `\`
   (as in a POSIX shell); outside quotes it escapes a quote or whitespace. Before anything
   else it is kept, so `C:\Users\me`, `priv\seeds.exs` and `\\server\share` stay as
   typed. This differs from a POSIX shell outside quotes, where `\x` is `x`. No run
   configuration has a reason to rely on that.
3. **IEx options before `-S mix` are refused** with the way out: "Use a Custom
   configuration for IEx options: program iex, arguments {opts} -S mix … (an IEx
   configuration's arguments go after mix, so {opts} cannot be kept here)". A leading
   `iex -S mix` or `-S mix` is still stripped as before.

Giving `Command::Iex` its own IEx options would change the saved configuration model, a
feature in the hardening window (ADR 0711). The Custom configuration already runs any
`iex` command line.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Quote fully; refuse IEx options with the way out** | — | Saving unchanged keeps the configuration; a clear message instead of a broken run | One message | Users must use Custom for `--sname` |
| B. Add IEx options to `Command::Iex` | — | Most direct | A new field | Model and file format change: a feature |
| C. Silently move the options | — | Surprising | — | Guessing which words are IEx's |
| D. Leave it (main) | — | Arguments lost on save; mangled runs | — | — |

## Tests
`crates/ide-ui/src/terminal/run_ui.rs`:
- `every_argument_survives_the_form_unchanged` failed on main. A Windows path, an
  apostrophe, a backslash, quotes, an empty argument, Unicode and an `--erl` string all
  round-trip now.
- `iex_options_before_s_mix_are_refused_with_the_way_out`.

`crates/ide-ui/src/workspace_tests.rs::tests::backslashes_are_kept_unless_they_escape`: on
main, `priv\seeds.exs` became `privseeds.exs`.
