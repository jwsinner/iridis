# Framed channel — wire format, version 1

**Status:** implemented on the host side (ticket A-11a, `crates/ide-runtime/src/channel/`).
**Users:** the ExUnit formatter (spec §8.7, ticket A-11) and the Erlang runtime helper
(spec §8.8, ticket A-12). **Decisions:** ADR 0060 (threads), 0061 (frame layout, limits,
handshake, tokens), 0062 (backpressure, reconnect, stale handles).

This document is the contract for implementing the **child** side (the program the IDE
starts: a test VM or a dev VM). The Rust reference child is
`ide_runtime::channel::client::TestClient`; the byte examples in §11 are checked by
`crates/ide-runtime/tests/wire_examples.rs`, and child implementations should test against
the same bytes.

Terms: **host** = the IDE; **child** = the formatter or helper; **MUST/SHOULD/MAY** as in
RFC 2119. All integers are **unsigned big-endian**. Byte offsets are from the start of the
structure being described.

## 1. What the channel does and does not define

The channel defines framing, the handshake, request/response correlation, cancellation,
sequence numbers, error frames, DROPPED markers, the TRUNCATED flag, detach and reconnect.
It does **not** look inside payloads: message meaning (method numbers, payload contents)
and the payload encoding (Erlang external term format or JSON, decided in A-12) belong to
the application protocol. An application protocol has a 16-bit **protocol ID** and a 16-bit
**protocol version**, both announced in HELLO and checked by the host.

## 2. Transport and connection setup

1. The host listens on **`127.0.0.1`**, on an ephemeral port, and starts the child with two
   environment variables. The variable prefix is chosen per user so a formatter and a helper
   can coexist in one VM (e.g. `IRIDIS_EXUNIT`, `IRIDIS_RUNTIME`; default
   `IRIDIS_CHANNEL`):

   | Variable | Value |
   |---|---|
   | `<PREFIX>_PORT` | Decimal TCP port, e.g. `49731` |
   | `<PREFIX>_TOKEN` | 64 lowercase hex characters (32 bytes from the OS CSPRNG) |

2. The child **SHOULD** read both variables once and then remove them from its environment
   (`os:unsetenv/1`), so processes it spawns do not inherit them. The token is single-use
   anyway (§5.4), but removing it closes the window before the child connects.
3. The child connects to `127.0.0.1:<port>` (never `localhost`, which may resolve to `::1`),
   **SHOULD** set `TCP_NODELAY`, and sends HELLO (§5.1) as its **first frame**, within the
   host's authentication deadline (default **5 s** from accept).
4. The host answers with WELCOME (§5.2) or closes the socket. After WELCOME both sides may
   send any frame allowed in §4.

Loopback TCP is used on all three OSes; binding loopback does not trigger firewall prompts
(to be verified on all OSes by A-12).

## 3. Frame layout

```text
offset  size  field
0       4     length    bytes that follow this field (header + payload); >= 16
4       1     kind      §4
5       1     flags     bit 0 = TRUNCATED; bits 1-7 reserved, MUST be 0
6       2     method    application-defined method or event type; 0 in control frames
8       4     id        request ID; 0 = none
12      8     seq       per-direction sequence number (§6)
20      ..    payload   length - 16 bytes
```

- Overhead: **20 bytes per frame**. The 4-byte length is exactly Erlang's `{packet, 4}`
  framing (the length excludes itself), so a BEAM child never parses lengths by hand.
- **Maximum payload.** Each side announces the largest payload it accepts: the child in
  HELLO (`max_payload`), the host in WELCOME (default **2 MiB = 2,097,152 bytes**; the
  host's configurable ceiling is 64 MiB). A sender **MUST NOT** send a larger payload;
  bound the term first (spec §8.8.2) and set TRUNCATED, or answer with
  `RESPONSE_TOO_LARGE`. A receiver that sees a larger declared length closes the connection
  after an ERROR `FRAME_TOO_LARGE` (2), without reading or buffering the payload.
- **Before authentication** the host accepts at most **512 payload bytes** (HELLO is at most
  348); anything larger is dropped silently.
- A declared length below 16, an unknown kind or a reserved flag bit is a protocol error
  (§9.2).

## 4. Frame kinds

| Kind | Name | Direction | `id` | `method` | Payload |
|---:|---|---|---|---|---|
| 1 | HELLO | child → host, first frame only | 0 | 0 | §5.1 |
| 2 | WELCOME | host → child, once | 0 | 0 | §5.2 |
| 3 | REQUEST | either | ≠ 0, chosen by the sender | method | application |
| 4 | RESPONSE | either | the request's ID | 0 (ignored) | application |
| 5 | ERROR | either | the request's ID, or 0 for a connection error | 0 | §9.1 |
| 6 | EVENT | either | 0 | event type | application |
| 7 | CANCEL | either | the sender's own request ID | 0 | empty |
| 8 | DROPPED | either | 0 | method of the dropped messages, 0 = mixed | `count` u64 |
| 9 | DETACH | either | 0 | 0 | `reason` u16 (0 = normal); empty is accepted as 0 |

TRUNCATED (flag bit 0) is meaningful on REQUEST, RESPONSE and EVENT: the sender bounded the
payload (elements, depth or bytes were elided, spec §8.8.2). It **MUST** be set whenever a
payload is incomplete; the IDE shows it ("exceeding any limit is visible, never silent").

## 5. Handshake

### 5.1 HELLO payload (child → host), 92 + agent bytes

```text
offset  size  field
0       4     magic             "IRCH" = 49 52 43 48
4       2     min_version       lowest channel version the child speaks (1)
6       2     max_version       highest channel version the child speaks (1)
8       2     protocol          application protocol ID
10      2     protocol_version  application protocol version
12      8     capabilities      application capability bits the child supports
20      4     max_payload       largest payload the child accepts from the host
24      1     encoding          0 = raw, 1 = Erlang external term format, 2 = JSON
25      3     reserved          0
28      64    token             <PREFIX>_TOKEN, as the 64 ASCII characters
92      0-256 agent             UTF-8, for diagnostics, e.g. "iridis_helper/0.1 OTP-28"
```

The HELLO frame header has `kind` 1, `flags` 0, `method` 0, `id` 0, `seq` 0.

### 5.2 WELCOME payload (host → child), 96 bytes

```text
offset  size  field
0       2     version           channel version in use (the highest both speak)
2       2     protocol_version  accepted application protocol version
4       4     max_payload       largest payload the host accepts
8       8     capabilities      in effect: host's bits AND child's bits
16      8     session_id        random, stable across reconnects of this session (run ID)
24      4     generation        1 for the first connection, +1 per reconnect
28      4     max_in_flight     requests the child may have outstanding towards the host
32      64    reconnect_token   single-use token for the next reconnect (ASCII hex)
```

The WELCOME frame header has `kind` 2 and `seq` 0. After WELCOME, the child **MUST** use
the negotiated `version`, respect `max_payload` and `max_in_flight`, and keep
`reconnect_token` in memory only (never log it).

### 5.3 What the host checks, and how it fails

| Check, in order | On failure |
|---|---|
| First frame arrives within the deadline, is HELLO with `flags`/`method`/`id`/`seq` 0, payload ≤ 512 bytes | close, no reply |
| HELLO payload length 92–348, magic, reserved bytes 0, agent is UTF-8 | close, no reply |
| Token matches (constant-time comparison) | close, no reply |
| A channel version in `[min_version, max_version]` ∩ `[1, 1]` | ERROR `UNSUPPORTED_VERSION` (3), close |
| `protocol`, `protocol_version` and `encoding` accepted | ERROR `UNSUPPORTED_PROTOCOL` (4), close |

Unauthenticated peers never get a reply (no oracle). A rejected but authenticated attempt
(version or protocol mismatch) does **not** consume the token. A child that receives ERROR
instead of WELCOME **MUST** give up and report why (spec §8.8.1: the app keeps running
uninstrumented).

### 5.4 Tokens are single-use

A token is consumed by the WELCOME it earns. The environment token works once; each
WELCOME carries a fresh `reconnect_token` for the next connection, which again works once.
Reusing any consumed token is treated as a wrong token (silent close).

## 6. Sequence numbers

Each direction numbers its frames independently: HELLO and WELCOME are `seq` 0; every later
frame in that direction is the previous `seq` + 1, starting at 1. A gap or repeat is a
protocol error. Sequence numbers restart on every connection; `(session_id, generation,
seq)` identifies a frame within a session. Messages the sender discarded (§8) do not
consume sequence numbers.

## 7. Requests, responses, cancellation, timeouts

- The requester chooses the `id` (≠ 0, unique among its own outstanding requests; the host
  counts up from 1). IDs of the two directions are independent.
- The receiver **MUST** answer every REQUEST **exactly once**, with RESPONSE or ERROR
  carrying the same `id`, also after a CANCEL. An answer to an unknown ID is a protocol
  error.
- **CANCEL** asks the receiver to stop work on request `id`. The receiver answers with
  ERROR `CANCELLED` (6) if it stopped, or with the normal answer if it had already finished.
  The requester discards whatever answer arrives.
- **Timeouts** are the requester's: the host gives each request a deadline; on expiry it
  sends CANCEL and reports a timeout locally. The request still counts against the host's
  in-flight limit until the child's answer arrives, so a child that never answers runs the
  host into `Busy` instead of growing its state. Receiver-side limits (e.g. the helper's
  2 s `sys:get_state` timeout, spec §8.8.2) are reported with ERROR `TIMEOUT` (7).
- **In-flight limits.** The child may have at most WELCOME's `max_in_flight` requests
  outstanding towards the host; exceeding it is a protocol error. The host limits its own
  outstanding requests (default 16) locally.

## 8. Events, markers and backpressure

- **EVENT** frames carry unsolicited messages (test events, `node.down`, …) and have no
  answer.
- **Every queue is bounded, on both sides.** A slow consumer never causes unbounded memory
  growth.
- **Host side.** The host reads into a bounded queue (default 1024 items and 4 MiB). When it
  is full, depending on the session's policy (ADR 0062), the host either **stops reading**
  the socket (default; lossless; TCP flow control then pushes back on the child) or
  **discards** EVENTs and delivers one DROPPED marker in their place. REQUESTs that do not
  fit are answered with ERROR `BUSY` (8). RESPONSEs are never dropped.
- **Child side.** When the socket does not accept data (the host stopped reading), the child
  **MUST NOT** buffer without bound. It either blocks (acceptable for the ExUnit formatter:
  slowing the test run is better than losing results), or keeps a bounded queue and, when
  that is full, discards messages and sends **DROPPED** with the number discarded (and their
  method, or 0 if mixed) before the next message it does send. In Erlang, use
  `{send_timeout, T}` with `{send_timeout_close, false}`, or a bounded queue in the sending
  process; never an unbounded mailbox.
- **DROPPED** payload: `count` (u64). Repeated markers add up.

## 9. Errors

### 9.1 ERROR payload

```text
offset  size  field
0       2     code
2       2     message_len
4       n     message       UTF-8, human readable, no secrets
4+n     ..    detail        optional, in the session's encoding (application-defined)
```

### 9.2 Codes

| Code | Name | Meaning |
|---:|---|---|
| 1 | `PROTOCOL` | Malformed frame, unexpected kind, bad sequence number, unknown response ID, wrong control payload length. Connection-level (`id` 0); the sender closes. |
| 2 | `FRAME_TOO_LARGE` | Declared payload above the receiver's maximum. Connection-level; the sender closes. |
| 3 | `UNSUPPORTED_VERSION` | No channel version in common (handshake). |
| 4 | `UNSUPPORTED_PROTOCOL` | Protocol ID, protocol version or encoding not accepted (handshake). |
| 5 | `UNKNOWN_METHOD` | The request's method is unknown. |
| 6 | `CANCELLED` | The request was cancelled. |
| 7 | `TIMEOUT` | The receiver's own time limit expired. |
| 8 | `BUSY` | Queue full or too many requests; retry later. |
| 9 | `FAILED` | The request failed; message and detail say why. |
| 10 | `RESPONSE_TOO_LARGE` | The answer would exceed the requester's `max_payload` even after bounding. |
| 0x8000–0xFFFF | application | Defined by the application protocol. |

An ERROR with `id` 0 is a connection-level error: the receiver closes the connection.

## 10. Detach, close and reconnect

- **Clean detach.** Either side sends DETACH (reason 0 = normal) and then sends nothing
  else. The receiver fails or abandons its outstanding work (the helper removes its
  monitors, spec §8.8.1), answers with its own DETACH if it has not sent one, and closes.
  The initiator closes after the peer's DETACH or after its own timeout. Outstanding
  requests on either side fail.
- **Crash.** A socket close without DETACH means the peer is gone (the VM crashed or was
  killed). The host fails outstanding requests and reports it; spec §8.8.1 applies.
- **Reconnect.** A child whose connection broke while it keeps running **MAY** reconnect
  with the last `reconnect_token` and a fresh HELLO. The host then closes the previous
  connection, increments the generation, and invalidates everything belonging to the old
  generation: its outstanding requests fail as stale, events it had already received are
  still delivered (on the old connection, followed by a "superseded" close), and every
  handle of the old generation is rejected. The child
  **MUST** treat its own outstanding requests and in-flight state of the old connection as
  lost and resend what is still needed (e.g. a fresh snapshot).
- The host stops accepting reconnects when it no longer needs the session (e.g. after a
  one-shot test run).

## 11. Byte-level examples

One session of a runtime helper (protocol 2, version 1, ETF) with token
`00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff`. Frames are listed in
the order they could occur; each direction has its own `seq`.

**HELLO** (child seq 0), 129 bytes: length `0x7d` = 125 = 16 + 109; magic; versions 1–1;
protocol 2; protocol version 1; capabilities 3; max payload 1 MiB; encoding 1 (ETF); token;
agent `iridis_helper/0.1`.

```text
00 00 00 7d  01 00 00 00  00 00 00 00  00 00 00 00 00 00 00 00
49 52 43 48  00 01 00 01  00 02 00 01  00 00 00 00 00 00 00 03
00 10 00 00  01  00 00 00
30 30 31 31 32 32 33 33 34 34 35 35 36 36 37 37 38 38 39 39 61 61 62 62 63 63 64 64 65 65 66 66
30 30 31 31 32 32 33 33 34 34 35 35 36 36 37 37 38 38 39 39 61 61 62 62 63 63 64 64 65 65 66 66
69 72 69 64 69 73 5f 68 65 6c 70 65 72 2f 30 2e 31
```

**WELCOME** (host seq 0), 116 bytes: version 1; protocol version 1; max payload 2 MiB
(`00 20 00 00`); capabilities 1; session `0123456789abcdef`; generation 1; max in flight
16; reconnect token `ffeeddccbbaa99887766554433221100…`.

```text
00 00 00 70  02 00 00 00  00 00 00 00  00 00 00 00 00 00 00 00
00 01  00 01  00 20 00 00  00 00 00 00 00 00 00 01  01 23 45 67 89 ab cd ef
00 00 00 01  00 00 00 10
66 66 65 65 64 64 63 63 62 62 61 61 39 39 38 38 37 37 36 36 35 35 34 34 33 33 32 32 31 31 30 30
66 66 65 65 64 64 63 63 62 62 61 61 39 39 38 38 37 37 36 36 35 35 34 34 33 33 32 32 31 31 30 30
```

**EVENT** (child seq 1), method `0x0010`, payload `term_to_binary(ok)` on OTP 26+
(`83 77 02 6f 6b`):

```text
00 00 00 15  06 00 00 10  00 00 00 00  00 00 00 00 00 00 00 01  83 77 02 6f 6b
```

**REQUEST** (host seq 1), id 1, method `0x0101`, payload `{"limit":500}` (JSON shown only
because it is readable; the encoding is A-12's decision):

```text
00 00 00 1d  03 00 01 01  00 00 00 01  00 00 00 00 00 00 00 01
7b 22 6c 69 6d 69 74 22 3a 35 30 30 7d
```

**REQUEST** (host seq 2), id 2, method `0x0102`, payload `{}`; then **CANCEL** (host seq 3)
of id 2:

```text
00 00 00 12  03 00 01 02  00 00 00 02  00 00 00 00 00 00 00 02  7b 7d
00 00 00 10  07 00 00 00  00 00 00 02  00 00 00 00 00 00 00 03
```

**RESPONSE** (child seq 2) to id 1 with TRUNCATED set (flags `01`), payload `[]`:

```text
00 00 00 12  04 01 00 00  00 00 00 01  00 00 00 00 00 00 00 02  5b 5d
```

**ERROR** (child seq 3) answering the cancelled id 2: code 6 (`CANCELLED`), message length
9, `cancelled`, no detail:

```text
00 00 00 1d  05 00 00 00  00 00 00 02  00 00 00 00 00 00 00 03
00 06  00 09  63 61 6e 63 65 6c 6c 65 64
```

**DROPPED** (child seq 4): 12 messages of method `0x0010` discarded:

```text
00 00 00 18  08 00 00 10  00 00 00 00  00 00 00 00 00 00 00 04  00 00 00 00 00 00 00 0c
```

**DETACH** (child seq 5), reason 0:

```text
00 00 00 12  09 00 00 00  00 00 00 00  00 00 00 00 00 00 00 05  00 00
```

## 12. Implementing the child in Erlang

`{packet, 4}` does the framing; binary patterns do the rest. Sketch (no error handling):

```erlang
-define(HDR(Kind, Flags, Method, Id, Seq), Kind:8, Flags:8, Method:16, Id:32, Seq:64).

connect(Prefix) ->
    Port = list_to_integer(os:getenv(Prefix ++ "_PORT")),
    Token = list_to_binary(os:getenv(Prefix ++ "_TOKEN")),     % 64 bytes
    os:unsetenv(Prefix ++ "_PORT"), os:unsetenv(Prefix ++ "_TOKEN"),
    MaxPayload = 1 bsl 20,
    {ok, S} = gen_tcp:connect({127,0,0,1}, Port,
                              [binary, {packet, 4}, {packet_size, 16 + MaxPayload},
                               {active, false}, {nodelay, true},
                               {send_timeout, 5000}, {send_timeout_close, false}], 5000),
    Agent = <<"iridis_helper/0.1">>,
    Hello = <<"IRCH", 1:16, 1:16, ?PROTOCOL:16, ?PROTOCOL_VSN:16, ?CAPS:64,
              MaxPayload:32, 1:8, 0:24, Token/binary, Agent/binary>>,
    ok = gen_tcp:send(S, <<?HDR(1, 0, 0, 0, 0), Hello/binary>>),
    {ok, <<?HDR(2, 0, 0, 0, 0), 1:16, _PVsn:16, HostMax:32, Caps:64, Session:64,
           Gen:32, MaxInFlight:32, Reconnect:64/binary>>} = gen_tcp:recv(S, 0, 5000),
    #{sock => S, seq => 1, host_max => HostMax, caps => Caps, session => Session,
      generation => Gen, max_in_flight => MaxInFlight, reconnect => Reconnect}.

event(Method, Term, #{sock := S, seq := Seq} = St) ->
    ok = gen_tcp:send(S, [<<?HDR(6, 0, Method, 0, Seq)>>, term_to_binary(Term)]),
    St#{seq := Seq + 1}.

handle(<<?HDR(3, _F, Method, Id, _Seq), Payload/binary>>, St) -> request(Method, Id, Payload, St);
handle(<<?HDR(7, 0, 0, Id, _Seq)>>, St)                         -> cancel(Id, St);
handle(<<?HDR(9, 0, 0, 0, _Seq), _Reason/binary>>, St)          -> detach(St).
```

Notes for the child:

- Validate the host's `seq` (+1 per frame) and frame kinds, as the host does.
- Check `iolist_size/1` of an encoded payload against WELCOME's `max_payload` before
  sending; if it is too large, bound further and set TRUNCATED, or answer
  `RESPONSE_TOO_LARGE`.
- Untrusted strings from the host are never converted to atoms (spec §8.8.2).
- If HELLO is answered with ERROR, or the socket closes, report the reason and keep the
  application running uninstrumented (spec §8.8.1).

## 13. Versioning

This is channel version 1. A future version may add kinds, flags or header fields; peers
negotiate with HELLO's `[min_version, max_version]` and WELCOME's `version`. Within
version 1, unknown kinds and flags are errors, so additions always come with a version
bump. Application protocols version themselves through `protocol_version` and
`capabilities` without touching the channel version.
