# SampleBank

A small OTP application used as the Iridis sample project and as the library fixture for
the structural index (spec §11.1 item 1).

It models bank accounts as GenServers under a DynamicSupervisor, records every movement in
a ledger process, and pays interest on a timer.

```sh
mix test            # runs offline: all dependencies are dev-only
iex -S mix          # then: SampleBank.open_account("alice", 100)
```

What the fixture exercises: aliases and imports, several modules in one file, nested
modules, multi-clause functions with guards, default arguments, a protocol with
implementations, a behaviour with `@callback`s, GenServers and a supervisor, macros
(`__using__` and a guard), `@spec`/`@type`, docs and doctests, and ExUnit `describe`/`test`
blocks including tests generated in a comprehension.

Not compilable on purpose: nothing. Broken and mid-edit code lives in `fixtures/parse/`.
