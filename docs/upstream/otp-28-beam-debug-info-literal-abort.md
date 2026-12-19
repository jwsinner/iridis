# Upstream report draft: OTP 28 aborts loading `beam_debug_info` code under `+D`

Status: **draft, not filed.** The founder files it. Written 2026-12-19 by the lead (DBG-01 follow-up).

## Before filing: a closely related issue exists

[erlang/otp#10557](https://github.com/erlang/otp/issues/10557) ("Invalid code can be generated
with +beam_debug_info", OTP 28, label `team:VM, bug`). Its cases:
- `+slim` drops the `DbgB` chunk;
- unused functions leave dangling `debug_line` references;
- both crash or assert on load under `+D`.

It was **closed on 2026-02-26**, and the maintainer commented: *"I only plan to fix this for
OTP 29."* Our crash is probably the same class of bug, but it appears differently:
- **Where it fails:** a release-emulator abort in `beam_file.c` (`beamfile_get_literal(): illegal literal index`), not a segfault or a debug-emulator assertion.
- **What triggers it:** ordinary compiler output, with no `+slim` and no unused functions.

It does not reproduce on OTP 29.2.

**Recommended:** post the text below as a comment on #10557 rather than as a new issue. It records
that OTP 28 users can hit this through ordinary Elixir output, with a reproducer, in case the
fix is ever backported. A new issue would likely be closed as a duplicate, fixed in 29.

Either way, Iridis does not depend on it: the debugger requires OTP 29 (ADR 0491).

## Text to post

> **Another OTP 28 variant: `beamfile_get_literal(): illegal literal index` abort, from Elixir-generated code**
>
> On OTP 28.5.0.10 (x86_64 Linux, JIT), loading a module compiled with `beam_debug_info`
> aborts the emulator when it is started with `+D`. No `+slim` is involved, and the module
> has no unused functions:
>
> ```
> beam/beam_file.c:1496:beamfile_get_literal(): Internal error: illegal literal index
> ```
>
> The exit status is 134. The same binary loads fine without `+D`. On OTP 29.2 with `+D`,
> compiling the same forms and loading them works.
>
> The forms are what Elixir 1.20.5 generates for this module, taken from its debug_info
> chunk via the `erlang_v1` backend with `-file`, `-compile` and `-spec` removed:
>
> ```elixir
> defmodule Q5 do
>   def text(n) do
>     Enum.reduce(1..n, <<>>, fn i, acc ->
>       line = "row #{i}: " <> Integer.to_string(i * i)
>       acc <> line
>     end)
>   end
> end
> ```
>
> Dropping either Elixir's generated `__info__/1`, which is all line 0, or `text/1` makes it
> load. Pretty-printing the forms to `.erl` and compiling with `erlc +beam_debug_info` also
> loads. So the trigger seems to involve the annotations as Elixir emits them: line-0
> functions next to a fun.
>
> **Reproducer.** A standalone escript with the abstract forms embedded; Elixir is not needed.
> Its emulator flag line is `%%! +D`. Run `escript otp28_dbg_literal_abort.escript`:
>
> ```
> OTP 28, debugger supported: true
> compiled 'Elixir.Q5' (1540 bytes)
> beam/beam_file.c:1496:beamfile_get_literal(): Internal error: illegal literal index
> ```
>
> On OTP 29.2:
>
> ```
> OTP 29, debugger supported: true
> compiled 'Elixir.Q5' (1608 bytes)
> load: {module,'Elixir.Q5'}
> ```
>
> (escript attached)

## Attachment

`spikes/dbg-01/repro/otp28_dbg_literal_abort.escript` is self-contained: OTP only, about 120
lines. The original Elixir reproducer is `spikes/dbg-01/repro/otp28_literal_crash.ex`.

## Verified here (2026-12-19)

| Toolchain | `+D` | Result |
|---|---|---|
| OTP 28.5.0.10 | yes | abort, exit 134 |
| OTP 28.5.0.10 | no | `load: {module,'Elixir.Q5'}` |
| OTP 29.2 | yes | `load: {module,'Elixir.Q5'}` |

Plain Erlang sources tried and not reproducing: a hand-written equivalent of `text/1`, an
`__info__/1`-style function with a binary literal, and line-0 forms next to a fun. Further
minimisation was not pursued.
