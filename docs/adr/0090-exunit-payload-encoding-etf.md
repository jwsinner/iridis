# 0090 — ExUnit event payloads: Erlang external term format

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11, under spec §13.0 (lead agent reviews) · **Tickets:** A-11 (input to A-12)

## Context
The framed channel (ADR 0061) carries opaque payloads and announces an encoding in HELLO:
raw, Erlang external term format (ETF) or JSON. Tickets.md makes the encoding A-12's formal
decision (with a benchmark), but the ExUnit formatter needs one now. Both are available in
every cell of the window: `:erlang.term_to_binary/1` is a BIF in every OTP; Elixir's `JSON`
module exists from 1.18 (ADR 0050). The encoder runs **inside the user's test VM**, next to
the user's tests, so its cost is added to every test run; the decoder runs on the host.

## Research
Payloads are the formatter's real `test_finished` maps (`Iridis.ExUnit.Event.encode/1` on a
synthetic `%ExUnit.Test{}`): a passed test (351 B ETF / 357 B JSON) and a failed assertion
with a 3-frame stacktrace and a map on the left (1,740 B / 1,734 B). Elixir side measured
with `:timer.tc` over 20,000 iterations; Rust side with a release-build loop over 200,000
iterations (i7-11850H, Linux; scratch harness, numbers informational per tickets §3.5).

| | Passed (1.20/OTP 29) | Failed (1.20/OTP 29) | Passed (1.19/OTP 27) | Failed (1.19/OTP 27) |
|---|---:|---:|---:|---:|
| `:erlang.term_to_binary/1` | 1.6 µs | 2.9 µs | 1.3 µs | 4.2 µs |
| JSON: convert atoms/tuples + `JSON.encode_to_iodata!/1` | 8.8 + 14.8 = 23.5 µs | 33.6 + 36.7 = 70.4 µs | 24.9 µs | 90.5 µs |
| Host: ETF → `Event` (this crate's decoder, typed) | 0.72 µs | 2.1 µs | | |
| Host: JSON → `serde_json::Value` (untyped; typed mapping not included) | 1.25 µs | 3.7 µs | | |

A suite of 1,000 tests sends ~2,000 events (`test_started` + `test_finished`): JSON would
add ~45 ms of CPU to the user's test VM per 1,000 tests; ETF ~3 ms. Size is equal.

Other facts: JSON cannot carry tuples or atoms, so every payload needs a conversion pass
(that is the "convert" cost) and a naming convention for types; `JSON.encode!` raises on
invalid UTF-8 (captured logs can contain arbitrary bytes), so the formatter would have to
scrub binaries first; ETF carries bytes as bytes and the host decides (`from_utf8_lossy`).
The runtime helper (A-12) sends Erlang terms (state snapshots with pids, refs, tuples), for
which ETF is the natural shape; one encoding means one host decoder.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **ETF (`term_to_binary`), host decoder in Rust** | Cheapest in the user's VM (~1.6 µs/event, BIF); host decode 0.7 µs, borrowing atoms and binaries (no per-string allocation) | No conversion code in Elixir; schema is plain maps; host needs a ~300-line bounded decoder (written, fuzz-style tests) instead of serde derive; payloads not human-readable in a packet dump | Arbitrary bytes in logs survive | Decoder must reject hostile input without panicking or allocating (tested: lengths are checked against the remaining input) |
| JSON (`JSON` module, serde_json on the host) | 15–25× the encode cost in the user's VM (~45 ms CPU per 1,000 tests); host decode ~2× | serde derive on the host; readable payloads; but a conversion pass and type conventions in Elixir | Invalid UTF-8 must be scrubbed first (lossy before the host sees it) | `JSON` absent before Elixir 1.18 (outside the window today) |
| ETF from the formatter, JSON from the helper | — | Two decoders, two conventions | — | Drift |

## Decision
ExUnit protocol payloads are ETF (`Encoding::ETF`, HELLO `encoding` = 1). The host decoder
is `ide_exunit::etf` (integers up to i64, floats, atoms, binaries, lists, charlists, tuples,
maps; rejects pids, refs, funs, compressed terms, improper lists, nesting beyond 32).

## Reasoning
Performance first: the encoder runs in the user's test VM, and ETF is a BIF costing a
fifteenth of JSON's encode-plus-conversion; host decoding is faster too. Developer
experience: the formatter shapes plain Elixir maps with no conversion layer; the cost moves
to a small, well-tested Rust decoder, which A-12 can reuse. JSON's readability is not worth
the run-time cost; a debug dump can render decoded `Event`s instead.

## Consequences
- A-12 can reuse `ide_exunit::etf` (move it to `ide-runtime` when the helper lands, so both
  users share it) or override this decision with its own benchmark; the channel itself is
  unaffected either way.
- The decoder is part of the attack surface of an authenticated local peer only (the token
  gates the channel), but it is still written to never panic and never allocate from a
  declared length.

## How to overrule
Switch the formatter's `pack/2` to `JSON.encode_to_iodata!/1` with a conversion pass, set
HELLO `encoding` to 2, and decode with serde in `ide_exunit::event`; the schema (ADR 0091)
maps onto JSON objects one-to-one (atoms become strings, tuples become arrays).
