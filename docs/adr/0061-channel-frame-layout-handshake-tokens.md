# 0061 — Framed channel: frame layout, limits, handshake and tokens

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-11a, under spec §13.0 (lead agent reviews) · **Tickets:** A-11a (used by A-11, A-12)

## Context
Spec §8.5 fixes loopback TCP, an ephemeral port, a one-time token in environment variables,
child-initiated connection with the token in its first frame, length-prefixed frames, and a
requirement list (handshake, request and cancellation IDs, timeouts, structured errors,
run/session IDs and sequence numbers, maximum frame size, truncated/dropped markers, detach,
reconnect, validation). Payload encoding (ETF or JSON) is A-12's decision, so the envelope
must work for either. The peers are an Erlang helper (oldest OTP in the window) and an Elixir
formatter, both BEAM code.

## Research
- Erlang `gen_tcp` option `{packet, 4}`: the VM prepends/strips a 4-byte **big-endian** length
  that excludes itself, and `{packet_size, N}` makes the VM reject longer packets. Binary
  pattern syntax is big-endian by default.
- Spec §8.8.2: total response size 1 MiB; terms are bounded by the child before encoding, but
  the encoded size is only approximately known before encoding.
- OS CSPRNG via `getrandom` 0.4.4 (MIT/Apache-2.0; Linux `getrandom(2)`, macOS
  `getentropy`, Windows `ProcessPrng`), no other dependencies on these targets.
- `binary:decode_hex/1` exists only from OTP 24; env vars are strings anyway.
- `subtle` (BSD-3-Clause) offers constant-time equality; a fixed-length 64-byte XOR fold with
  `std::hint::black_box` gives the same property for this one comparison (476 Ir measured).
- Per-frame overhead matters most for ~200-byte test events: 20 bytes is 10%.

## Alternatives

### D1. Length prefix

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **u32 big-endian, excludes itself (= `{packet,4}`)** | One byte swap per frame | The BEAM does framing and size limits natively | — | 4 GiB theoretical max (limited far lower) |
| u32 little-endian | Saves one `bswap` | Helper must frame by hand (`{packet,raw}` + buffering) | — | Framing bugs in Erlang code |
| Varint | 1–3 bytes saved | Hand-written framing on both sides | — | Harder to validate before reading |

### D2. Envelope

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Fixed 16-byte binary header (kind, flags, method u16, id u32, seq u64) + opaque payload** | O(1) decode, ~176 Ir per frame, routing without touching the payload, zero allocations | One binary pattern in Erlang; either payload encoding fits | — | 20 B per frame |
| Envelope inside the payload (`{"v":1,"id":…}` as in spec §8.5's illustration) | Every frame parsed in full on the host (~µs for JSON) to route it | Familiar | — | Ties the channel to one encoding |
| TLV header | Flexible | More parsing and validation code | — | — |

### D3. Maximum payload

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Default 2 MiB (each side announces its own), ceiling 64 MiB, 512 B before authentication** | Worst-case per-connection memory bounded (see ADR 0062); 1 MiB responses fit with headroom | Children learn the exact limit in WELCOME and bound against it | Large snapshots arrive instead of failing | — |
| Exactly 1 MiB | Same | A child bounding approximately can exceed it and lose the connection | Confusing failures | — |
| 16 MiB default | More memory held by in-flight responses | — | — | 16 × in-flight memory |

### D4. Token

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **32 bytes from the OS CSPRNG (getrandom), 64 lowercase hex chars in the env and on the wire, constant-time XOR fold, single-use, rotated by WELCOME** | Once per connection | No decoding on the child; one tiny dependency | — | — |
| UUID v4 | Same | Extra crate; 122 bits | — | — |
| Raw 32 bytes on the wire | Same | Child must hex-decode (OTP 24+ helper) | — | — |
| `subtle::ConstantTimeEq` | Same | Extra dependency for ten lines | — | — |

### D5. Handshake contents and failure behaviour

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **Fixed binary HELLO (magic, version range, protocol ID and version, capabilities u64, max payload, encoding byte, token, agent) and WELCOME (version, protocol version, max payload, capabilities ∩, session ID, generation, max in flight, reconnect token); silent close for unauthenticated peers, ERROR for authenticated mismatches** | Parsed once | Parseable before the encoding is known; clear errors for a misconfigured but legitimate child | RT-01 can say exactly why instrumentation is off | — |
| Handshake in the payload encoding | Same | Chicken-and-egg with encoding negotiation | — | — |
| Errors for every rejection | Same | Slightly easier debugging | — | Gives unauthenticated local processes an oracle |

### D6. Sequence numbers
Per-direction u64, starting at 0 for HELLO/WELCOME, +1 per frame, validated strictly (gap or
repeat = protocol error). u32 would wrap after five days at 10k/s; strict validation catches
child bugs early. Discarded messages do not consume numbers (DROPPED reports them).

## Decision
As marked in bold. Channel version 1; constants in `crates/ide-runtime/src/channel/frame.rs`
and `handshake.rs`; byte-level specification in `docs/protocol/framed-channel.md`.

## Reasoning
Performance first: a fixed binary header decodes in constant time with no allocation and lets
the host route frames without decoding payloads; measured encode 2.3× and decode 3.9× of the
instruction floor, both a few dozen nanoseconds. Developer experience: matching `{packet,4}`
removes framing code from both Elixir and Erlang children, and binary patterns read like the
spec. The 2 MiB default trades a little bounded memory for robustness against approximate
bounding. UI polish: structured, specific errors for legitimate misconfiguration. Accepted:
20 bytes of header per frame (10% of a small event; 2.2 MB/s at 10k events/s is nothing for
loopback).

## Consequences
- A-11 and A-12 assign their protocol IDs, method numbers and capability bits, and choose the
  encoding byte; the channel needs no change for either encoding.
- Child implementations test against the byte examples in the protocol document (the same
  bytes are asserted in `tests/wire_examples.rs`).

## How to overrule
Changing the frame or handshake layout is a channel version bump (new `CHANNEL_VERSION`,
negotiated through HELLO's version range); update `frame.rs`, `handshake.rs`, the protocol
document and its byte examples together.
