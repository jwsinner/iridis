# Umbrella fixture

Spec §11.1 item 5: an umbrella with two apps (`ledger`, and `notify`, which depends on
`ledger` in the umbrella), duplicate test names in distinct modules, two formatter
configurations (`apps/notify/.formatter.exs` sets a different line length), and app and
root `mix test` runs.

```sh
mix test                               # from the root: runs both apps, all pass
cd apps/notify && mix test             # one app
mix test --include iridis_failing      # adds the deliberately failing tests
```

What the tests exercise (ticket A-11, the ExUnit formatter):

- **Passing, skipped, excluded:** every app has passing tests and a `@tag :skip` test. Tests
  tagged `:iridis_failing` are excluded by each app's `test_helper.exs`, so a plain
  `mix test` passes and reports them as excluded.
- **Failing** (only with `--include iridis_failing`): an `assert ==` failure with
  left/right values, a raised exception, a throw, an exit, a failure with captured logs, a
  struct comparison, and a test whose randomness comes from the ExUnit seed.
- **Invalid:** `Ledger.InvalidTest` fails in `setup_all`, so its tests are invalid.
- **Duplicate names:** `test "formats amount"` exists in `LedgerTest`,
  `Ledger.EntryTest` and `NotifyTest`; `Notify.GeneratedTest` defines three tests on one
  line (a comprehension).
- **Project formatters:** `apps/notify/test/test_helper.exs` configures
  `formatters: [ExUnit.CLIFormatter, Notify.CountingFormatter]`; the counting formatter
  prints `notify-counting-formatter: N tests` at the end of the suite, so a test can check
  that project formatters still run when the IDE adds its own.

Nothing in this fixture needs the network: it has no dependencies outside the umbrella.
