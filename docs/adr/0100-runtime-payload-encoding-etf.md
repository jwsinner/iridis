# 0100 — Runtime helper payloads in Erlang external term format (agrees with ADR 0090)

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-12, under spec §13.0 (lead agent reviews) · **Tickets:** A-12 (input to RT-01..RT-04)

## Context
Ticket A-12 asks for a measured choice of payload encoding for the runtime helper: helper
encode time, bytes on the wire, host decode time, for ETF and JSON. A-11 already chose ETF
for ExUnit events (ADR 0090: 1.6 µs vs 23.5 µs per event inside the VM). The runtime
helper's payloads are different in shape: few, large responses (a state snapshot of up to
1 MiB, 2,000 process rows) instead of many small events, and they carry arbitrary user
terms whose types matter (atom vs binary vs charlist, pid, tuple vs list, map with non-string
keys), plus truncation markers. The helper is plain Erlang (spec §8.8.1), so a JSON encoder
means OTP's `json` module (OTP 27+) and a type-tagging pass first, since JSON has no atoms,
tuples, pids or non-string keys.

## Research
Benchmark: `helper/bench/iridis_helper_bench.erl` (in-VM side) and
`crates/ide-runtime/examples/payload_bench.rs` (host side; runs the Erlang side, then
decodes what it wrote). Two payloads, both bounded by the helper's real code first:

- **state**: a synthetic large GenServer state (nested maps, lists of tuples, binaries,
  charlists, pids, a struct-like map) bounded to the 1 MiB budget by
  `iridis_helper_term:bound/2` (16,234 nodes after bounding);
- **procs**: 2,000 process metadata rows as `processes/1` builds them (42,008 nodes).

JSON form: every term becomes a type-tagged array (`["a","name"]`, `["t",[...]]`,
`["m",[[k,v],...]]`, `["p",node,id,serial,creation]`, binaries as `"s"`/base64 `"x"`), the
minimum that keeps the types the UI must show. Host JSON decode is `serde_json` into
`serde_json::Value` (a lower bound: turning that into typed rows costs more); ETF decode is
`TermTree::decode` (the real decoder) and, for procs, the full decode into typed
`ProcessList`. Median of 50 (Erlang) / 200 (Rust) iterations, release build, i7-11850H.

| Payload / cell | ETF bytes | JSON bytes | ETF encode | JSON tag + encode | Host ETF decode | Host JSON decode |
|---|---|---|---|---|---|---|
| state, OTP 29 | 101,421 | 197,330 | 178.7 µs | 846.9 µs tag + 1,653 µs = 2,499.9 µs | 183.5 µs | 2,363.8 µs |
| procs, OTP 29 | 294,041 | 479,137 | 401 µs | 7,632.5 µs | 452 µs (typed rows: 575.9 µs) | 5,359.7 µs |
| state, OTP 27 | 101,421 | 197,330 | 140.8 µs | 3,136.8 µs | 174.1 µs | 2,253.5 µs |
| procs, OTP 27 | 294,041 | 479,137 | 319.7 µs | 7,870.3 µs | 440.9 µs (typed: 584.9 µs) | 5,388.1 µs |

For scale, the work that happens either way: bounding the state takes 976.5 µs and
building the 2,000 rows 3,489 µs (OTP 29). With ETF, encoding is 10–18% of the helper's
time per request; with JSON it would be 70–220%.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **ETF (`term_to_binary`), arena decoder in Rust (`TermTree`)** | 14–19× cheaper to encode, 1.6–1.9× fewer bytes, 12–13× cheaper to decode than JSON; the helper's encode is one BIF call | One decoder shared with A-11's event decoder idea; types survive without a tagging scheme; the golden file (`tests/data/golden.etf`) pins the schema on both sides | Exact types (atom vs string, tuple vs list, pid) for the state viewer | We own a decoder for hostile input: bounded by length checks, depth limit, proptests and truncation/mutation tests |
| JSON via OTP `json` with type tags | 2.5–7.9 ms per response inside the user's VM, on a scheduler the app uses | Readable in a packet dump; `serde` on the host | Same, once tags are decoded | Needs OTP 27+ `json` (fine), a tagging pass maintained in two languages |
| JSON, untagged | Cheaper than tagged JSON but still slower than ETF | — | Loses atoms vs strings, tuples, pids: the state viewer would show wrong types | Ambiguous: `"ok"` vs `:ok` |

## Decision
ETF for every runtime helper payload (requests and responses, protocol 2, encoding byte
`ETF` in HELLO). Requests from the IDE are written by `EtfWriter` and decoded by the helper
with `binary_to_term(_, [safe])` (no new atoms). I agree with A-11's ADR 0090: the
snapshot benchmarks point the same way, by a wider margin.

## Reasoning
1. Performance: the helper runs inside the user's VM, so its cost is the user's cost; JSON
   would make encoding the most expensive step of every refresh (procs: 7.6 ms vs 0.4 ms)
   and double the bytes. Host decode is also an order of magnitude cheaper.
2. Developer experience: no tagging scheme to keep in sync; the Erlang side is
   `term_to_binary/1`.
3. UI polish: exact types and markers let the viewer render `:ok`, `"ok"`, `'ok'` and `{}`
   distinctly and show truncation precisely.

## Consequences
- `ide_runtime::helper::term` owns the decoder; its robustness tests (`tests/term.rs`)
  cover every truncation of the golden payload, byte mutations, hostile lengths and
  nesting.
- Debugging needs a decoder (`erl -eval 'binary_to_term(...)'` or the test helpers), not a
  text viewer.

## How to overrule
Switch the encoding byte to JSON in `channel_config`, add the tagging pass to the helper and
a `serde` model on the host; the request/response types in `protocol.rs` stay, only their
decoders change. Expect the numbers above.
