# 1166 — A Packages row keeps its lock whole and drops the rest whole

**Status:** accepted
**Date:** 2026-12-24 · **Decided by:** implementing agent for hardening batch O, under spec §13.0 · **Tickets:** hardening O (U-01 polish, from batches F and G) · **Related:** ADR 1040 (design rule 8)

## Context
An installed row read "name ~> 1.2 · locked 1.7.0", one truncated string. With a long
name at 1280×720 the lock was cut: "phoenix_live_reload ~> 1.2 · locked 1..."
(`docs/demo/img/ho-packages-before.png`). The version actually installed was the part
that went.

## Decision
The row's fields are in priority order:
1. the lock, "locked 1.7.0", never cut;
2. the requirement, "· ~> 1.2";
3. in an umbrella, the declaring app, "· shop_web".

Fields 2 and 3 give way whole, the app first (design rule 8). They sit in a wrapping box,
one row high and clipped, whose empty first item keeps the first line. So a field that
does not fit wraps onto the hidden line instead of being cut, and no measuring is needed.
Its separator goes with it. A dependency with no lock yet shows its requirement first.
The tooltip has the whole line.

The lock comes first, which changes the order on every row. With the requirement first,
a dropped requirement would leave its box's width as a gap between the name and the
lock. A box shrinks in proportion; it does not vanish. With the lock first, what is left
over falls at the row's end, where nothing shows.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Lock first, the rest dropped whole by wrapping (chosen)** | Layout only | The installed version is always shown | Whole fields, no gap | The order differs from `mix.exs` |
| B. Keep the order, drop the requirement whole | Layout only | Same | A gap where the requirement was | — |
| C. Measure each row and choose fields | A canvas per row and an extra frame | Same | Same as A in the old order | Hysteresis per row |
| D. Truncate the requirement | — | — | Cuts "~> 1.…" | Against rule 8 |

## Tests
- `crates/ide-ui/src/hex_ui/mod.rs::tests::installed_rows_put_the_lock_first` checks the
  fields and their separators.
- `docs/demo/img/ho-packages-{before,after}.png` (1280×720, light). Checked in both themes
  and both sizes.
