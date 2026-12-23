# Runtime helper protocol (protocol 2, version 1)

The IDE and the Erlang runtime helper (`helper/`, spec §8.8) talk over the framed channel
(`docs/protocol/framed-channel.md`). This document fixes what goes inside the frames.
Decisions: ADRs 0100–0106 and 0291–0295 (Phase E additions). Host implementation: `crates/ide-runtime/src/helper/`. Helper:
`helper/src/iridis_helper*.erl`.

## Session

| Item | Value |
|---|---|
| Environment | `IRIDIS_RUNTIME_PORT`, `IRIDIS_RUNTIME_TOKEN` (unset by the helper after reading), `IRIDIS_RUNTIME_ERL_AFLAGS` (restore value, ADR 0105) |
| HELLO protocol / version | 2 / 1 |
| HELLO encoding | ETF (ADR 0100); the host accepts no other |
| HELLO capabilities | bit 0 node events, bit 1 state snapshots, bit 2 process metadata (helper 0.1.0 sends 7); bit 3 incremental refresh (CHILDREN `if_unchanged`, PROCESSES `delta`), bit 4 SOURCE, bit 5 STATE `path`/`offset` (helper 0.2.0 sends 63); bit 6 DEBUG methods, sent only on OTP 29+ with `+D` (DBG-02, ADR 0525); bit 7 scratch methods (C-18, ADR 0500), sent only by a helper started with `IRIDIS_RUNTIME_SCRATCH=1` (the macro viewer's scratch VM), never in the user's own runs; bit 8 live methods (evaluate and trace, C-20, ADR 0640), sent on OTP 27+ (trace sessions) in every VM the IDE starts, without `+D`; bit 9 log methods (readable output, O-01, ADR 0797), sent in every VM the IDE starts; bit 10 the clause matcher (O-02, ADR 0858), sent in every VM the IDE starts. The host uses an operation only if the bit is in both sides' sets |
| HELLO agent | `iridis_helper/<vsn> OTP-<release>` |
| Reconnect | not allowed (a new attach is a new listener and token) |
| Overflow policy (host → GUI) | drop newest with DROPPED markers; responses are never dropped |

The helper sends no requests in version 1; the host answers any with `UNKNOWN_METHOD`.

## Payloads

Every REQUEST payload is an ETF map with atom keys. The helper decodes it with
`binary_to_term(_, [safe])`: a request that would create an atom (e.g. a PID of an unknown
node) is `BAD_REQUEST`. Unknown keys are ignored; integer parameters are clamped to the
ranges below. Every RESPONSE payload is an ETF term; the frame's TRUNCATED flag is set when
anything in it was bounded. Arbitrary user terms (state, child ids) are bounded by
`iridis_helper_term` and may contain markers (see *Markers*).

Targets: a local PID, or `{name, <<"Registered.Name">>}` (matched by text against
`registered()`, never converted to an atom). A PID of another node is `NOT_LOCAL`; the
helper never contacts other nodes.

### Methods

| ID | Name | Params (default, range) | Response |
|---|---|---|---|
| `0x0101` | INFO | — | `#{schema => 1, helper_vsn, node, alive, dist => #{started, name_type, name_domain}, otp_release, erts_vsn, elixir_vsn (binary or undefined), uptime_ms, system_time_ms, os_pid, process_count, process_limit, debugger => native \| no_plus_d \| otp_too_old \| unavailable (DBG-02), limits => #{…}}` |
| `0x0102` | APPLICATIONS | `timeout` (5000 ms), `limit` (500, 1–5000) | `#{apps => [{App, Desc, Vsn, TopSupervisorPid \| undefined, TopRegisteredName \| undefined}], omitted}` (0.2.0 adds the fifth element; 0.1.0 rows have four) |
| `0x0103` | CHILDREN | `target`, `limit` (500), `max_children` (10,000), `confirm` (false), `timeout` (5000 ms), `if_unchanged` (a `stamp`; bit 3) | `#{children => [{Id, Child, Type, Modules, RegisteredName \| undefined, IsSupervisor}], total, omitted, stamp, pid}`; `Child` is a PID, `undefined`, `restarting`; with `if_unchanged` equal to the supervisor's current stamp: `#{unchanged => true, stamp, pid}` |
| `0x0104` | PROCESSES | `pids` (`all` or a list), `limit` (2,000), `refs_limit` (8 links/monitors kept per row), `budget` (1 MiB), `delta => #{stream (0–15), base}` (bit 3) | `#{rows => [Row], total, omitted}`; with `delta`: also `delta` (true when relative to `from`), `from`, `base` (name of this answer), `same` (rows not sent), `gone => [Pid]` |
| `0x0105` | STATE | `target`, `timeout` (2000 ms), `depth` (8), `elems` (100), `bin` (4096), `budget` (1 MiB), `max_memory` (64 MiB), `confirm`, `unmask`, `path` (≤ 64 steps), `offset` (bit 5) | `#{pid, behaviour, module, state, truncated, masked, memory, elapsed_us, remaining}`; `state` is the subterm at `path` (a page from `offset` when it is a collection); `remaining` counts elements after the page |
| `0x0106` | NODES | `limit` (1000) | `#{node, alive, visible => [Node], hidden => [Node], omitted}` |
| `0x0107` | SOURCE | `modules => [Name]`, `functions => [{Module, Function, Arity}]` (names as binaries, ≤ 64 each; bit 4) | `#{modules => [{Module, Status, Object, Source, ObjectMtime, Line}], functions => [{Module, Function, Arity, Line}]}`; `Status` is `loaded \| modified \| removed` (`code:module_status/1`) or `not_loaded`; `Object` a path, `preloaded`, `cover_compiled` or `non_existing`; `Source` the compiled source path or `undefined`; `ObjectMtime` POSIX seconds; lines from the EEP 48 documentation chunk or `undefined` |

A process row is `{Pid, RegisteredName, CurrentFunction, InitialCall, Status,
MessageQueueLen, Memory, Reductions, NLinks, Links, NMonitors, Monitors, Parent,
Behaviour}`; `InitialCall` prefers `'$initial_call'` from the dictionary; `Parent` is the
first `'$ancestors'` entry; `Behaviour` is `gen_server | gen_statem | gen_event | supervisor
| undefined`. A process that died before it was sampled is `{Pid, dead}`; a remote PID in
`pids` is `{Pid, not_local}`. Rows stop when the budget is used (`omitted` counts the rest).

Guards (spec §8.8.2 "refuse targets beyond the fixture-tested scale unless the user
explicitly confirms"): CHILDREN sends `count_children` first and answers `TOO_LARGE` with
detail `#{count, limit}` above `max_children`; STATE answers `TOO_LARGE` with
`#{memory, limit}` for processes above `max_memory`. Both accept `confirm => true`.
CHILDREN and STATE only call processes whose behaviour is known without contacting them
(ADR 0101), else `NOT_SUPPORTED`.

### Incremental refresh (bit 3, ADR 0292)

- **CHILDREN.** `stamp` is the supervisor's reduction count read after it settles (a
  signal-path `process_info` item as a barrier, then the cheap reductions read; repeated until
  two reads differ by exactly the one reduction the barrier costs). Supervisors trap exits
  and change their children only while running, so an unchanged count means unchanged
  children. The check reads one cheap item and runs before anything that would bump the
  count; on a mismatch the answer is a full one with the new stamp.
- **PROCESSES.** Per stream the helper keeps, in an ETS table owned by the connection
  process, the `base` of its last answer and a `{Reductions, MessageQueueLen}` stamp per PID
  it sent. A request naming that base gets only the rows whose stamp changed (re-read after
  the row, so the helper's own reads do not count as changes), plus `gone` (PIDs the host
  has that died or fell out of the selection); any other base gets a full answer. The host
  applies an answer only if `from` is the base it holds. Rows cut by the budget are not
  recorded. Signal-path `process_info` items (current function, memory, links, monitors,
  dictionary) cost the target one reduction, so a full read by another stream or tool makes
  the listed rows travel once more.
- The cache table is deleted on DETACH and when the connection ends.

### Scratch methods (bit 7, ADR 0500)

Only in the macro viewer's scratch VM (`mix run --no-start --no-compile --no-deps-check
--no-halt -e ':iridis_helper_scratch.loaded()'` with `IRIDIS_RUNTIME_SCRATCH=1`, which the
helper reads and unsets at boot). Everywhere else they answer UNKNOWN_METHOD. Both run in a
request worker that the connection process kills at its deadline.

| ID | Name | Params | Response |
|---|---|---|---|
| `0x0501` | MACRO_PREPARE | `source` (the expander, `helper/elixir/iridis_scratch.ex`), `hash` | `#{schema => 1, elixir => Version, hash}`. Waits (up to 55 s) for the `-e` callback (Mix has loaded the project), then compiles the source in memory; idempotent by `hash`. A compile failure is `FAILED` with the reason. Deadline 60 s |
| `0x0502` | MACRO_EXPAND | `caller => #{path, text \| text_file}` and `line`, `column` (one-based, characters), or `typed => Call` with `macro_name`; `macro => #{path, text \| text_file}` (authoring), `target` (module name), `steps`, `full`, `kernel`, `timeout` (5000 ms, 100–60000; also the deadline) | `NOT_SUPPORTED` before PREPARE. Else `#{schema, status => ok, text, marked, markers => [{Id, node \| head, L, C, CloseL, CloseC}], annotations => [{Id, Kind}], unquotes => [{Id, L, C, EndL, EndC}], call => #{line, column, end_line, end_column, module, name, source}, levels, more, errors, timings => #{macro_us, caller_us, expand_us, format_us, total_us}}` or `#{schema, status => error, error => #{phase, message, file, line, column, call_line, call_column, stack}}` (ADRs 0501–0503) |

`text_file` names a file the host wrote in its scratch directory for buffers over 48 KiB.

### Live methods (bit 8, ADRs 0640–0648)

Evaluate and trace in the VM the IDE started (the running app, an IEx session, the macro
viewer's scratch VM; C-20). OTP 27+ (trace sessions), no `+D` needed. Each runs in a
request worker, so deadlines and CANCEL apply. The host sends them only for a trusted
folder (ADR 0641); the helper has no way to check that.

| ID | Name | Params | Response |
|---|---|---|---|
| `0x0360` | EVAL | `source` (≤ 64 KiB), `file`, `module`, `line`, `text` (the unsaved buffer, ≤ 4 MiB), `timeout` (5000 ms, 1–60000; deadline + 2 s), bounds `depth`, `elems`, `bin`, `budget` | `#{ok => true, handle, preview, masked, us, total_us, …}` plus the value's first page (DBG-04's variable shape), or `#{ok => false, kind => syntax \| compile \| error \| throw \| exit \| timeout \| crashed \| no_elixir \| failed, message, line, column}`. The value stays in a keeper process (≤ 32 per connection, oldest dropped; ADR 0648) |
| `0x0361` | EVAL_VALUE | `handle`, `path` (≤ 64 steps), `offset`, `elems` (100), bounds | A page of the kept value at `path`, bounded and masked. NOT_FOUND when the value is no longer kept |
| `0x0362` | EVAL_RELEASE | `handles` (a list, or `all`) | `#{released => N}` |
| `0x0363` | TRACE_START | `module`, `function` (absent: all), `arity` (absent: all), `max_calls` (100, ≤ 1000), `max_ms` (30000, 100–300000), `max_rate` (1000/s, ≤ 5000), `preview` (480 bytes, 64–4096) | `#{id, functions => [{Name, Arity}], loops => [{Name, Arity}] (tail loops: calls only, no return), max_calls, max_ms, setup_us}`. NOT_FOUND for no such module or function; NOT_SUPPORTED beyond 4 running traces (ADR 0642) |
| `0x0364` | TRACE_STOP | `id` | The trace's summary (below) |
| `0x0365` | TRACE_READ | `id`, `after` (a revision), `limit` (200, ≤ 1000), `wait` (0, ≤ 10000 ms; deadline + 3 s) | `#{id, module, function, arity, state => running \| stopped, reason => calls \| time \| rate \| overload \| stopped, calls, seen, max_calls, max_ms, pending, elapsed_ms, rev, more, entries => [#{seq, pid, mfa, t, args, caller, result, us}]}`: the entries changed after `after`, oldest change first. With none and the trace running, the read waits for a change (answered at most once per 20 ms burst) or for `wait` (ADR 0644) |

Call traces use meta patterns in a trace session of their own, with no process flags (ADR
0643): an untraced request pays nothing. A call's entry is written at the call (args, the
caller's pid and line) and updated by its return or exception (`result`, `us`).

### Log methods (bit 9, ADRs 0797–0799)

Readable output's Logger handler (O-01): it tells the IDE how each log event the console
prints was formatted, so the console's readable view gets exact entries. Each runs in a
request worker, so deadlines and CANCEL apply (LOG_READ's deadline is its `wait` + 3 s).

| ID | Name | Params | Response |
|---|---|---|---|
| `0x03E0` | LOG_START | none | `#{installed => boolean(), default => boolean()}`. Installs handler `iridis_helper_log` with the default handler's level, filters and filter_default, and starts the collector (a ring of 20,000 records, monitoring the connection). Each event is formatted with the default handler's formatter as it is when the event is logged |
| `0x03E1` | LOG_READ | `after` (a sequence number), `limit` (1024, ≤ 4096), `wait` (0, ≤ 10000 ms; deadline + 3 s) | `#{records => [#{seq, first, lines, level, request_id, application, module, file, line, pid, report, name, state, last_message}], next, dropped, running}`: records after `after`, oldest first. `first` is the formatted text's first line (≤ 4096 bytes), `lines` its line count; `state` and `last_message` (gen_server terminate reports only) are terms bounded to depth 8, 100 elements, 1,024-byte binaries and 256 KiB, masked (ADR 0799). With none, the read waits up to `wait`, answering within 20 ms of the first new record. `dropped` counts records lost to the ring or to backpressure (5,000 queued) |
| `0x03E2` | LOG_STOP | none | `#{stopped => true}`: removes the handler and stops the collector |

`0x03E3`–`0x03EF` are reserved. Events `0x04E0`–`0x04EF` are reserved for log events and
not sent: reads are polled.

### Clause methods (bit 10, ADR 0858)

The clause matcher (O-02): for a `FunctionClauseError` the output did not explain (a
GenServer crash, a request), which clause head failed for the printed arguments, and which
argument or the guard made it fail. It runs in a request worker whose heap is capped
(4,000,000 words, killed beyond) with a 3 s deadline. It runs no code of the app: the
module must already be loaded (nothing is loaded, so no `on_load` runs); its clauses come
from the `.beam`'s debug info, translated only by `elixir_erl` or `erl_abstract_code`;
patterns are matched and guards evaluated by the helper's own three-valued matcher, which
calls only `erlang` guard BIFs, type tests and operators, on values with no opaque part. It
creates no atoms: the arguments are read with `Code.string_to_quoted/2` and a static atoms
encoder, and an atom that does not exist matches only a variable. The host sends it only
for a trusted folder (`RuntimeClient::clause_match` takes the grant).

| ID | Name | Params | Response |
|---|---|---|---|
| `0x0400` | CLAUSE_MATCH | `module` (binary, `Shop.Cart` or `:lists`), `function` (binary), `args` (≤ 32 binaries of ≤ 16 KiB: the arguments as Elixir printed them) | `#{status => ok, clauses => [#{line, args => [true \| false \| unknown], guard => true \| false \| unknown, has_guard}]}`, one entry per clause in order (`guard` is `true` without one, `unknown` when an argument failed). Or `#{status => not_loaded \| stale \| no_debug_info \| no_elixir}` (`stale`: the `.beam` on disk is not the loaded code), or `#{status => no_function, arities => [..]}`. Values it cannot read (`#PID<…>`, `...`, sigils, more than 20,000 nodes) are opaque: they match a variable and make anything else `unknown` |

`0x0401`–`0x040F` are reserved. Events `0x0500`–`0x050F` are reserved for O-02 and not
sent.

### DEBUG methods and events

Requests `0x0301`–`0x03FF` (except `0x0360`–`0x036F`, the live methods above, and
`0x03E0`–`0x03EF`, the log methods) and events `0x0401`–`0x04FF` (except `0x0460`–`0x046F`,
reserved for live events, and `0x04E0`–`0x04EF`, reserved for log events), with capability
bit 6, are the debug engine's: `docs/debug-protocol.md` (ADRs 0525, 0526). Errors `0x8007` DEBUGGER_BUSY
and `0x8008` NOT_PAUSED are theirs.

Delivery (DBG-03, ADR 0530):
- **Helper:** before it writes an answer of 64 KiB or more, the connection process writes
  every debug event already in its mailbox. A stop that arrives while a PROCESSES worker
  builds a 2 MiB answer goes out first. The answer's sequence number comes after those
  events.
- **Host:** events `0x0401`–`0x04FF` bypass the incoming queue and its drop policy. They
  go into a lossless lane (1024 items, 16 MiB) that `ide-debug` consumes on its own
  thread (`RuntimeSession::take_debug_lane`).
  - A full lane stops the reader: TCP pushes back and nothing is dropped.
  - The lane ends when the connection ends.
  - Until the lane is taken, `take_debug_events()` drains it, keeping at most 4,096
    events and counting the rest (`debug_events_overflow`).
- **Ordering:** DEBUG answers keep their sequence number (`RuntimeClient::debug_call`), so
  the session orders them against the events (`docs/debug-protocol.md`, host side).

### Events

| ID | Name | Payload |
|---|---|---|
| `0x0201` | NODE_UP | `{node_up, Node, visible \| hidden}` |
| `0x0202` | NODE_DOWN | `{node_down, Node, visible \| hidden, Reason}` (`Reason` bounded; `nodedown` means connectivity was lost, not that the peer crashed) |

NODES is answered by the connection process itself, so its RESPONSE's sequence number
orders it with the events: the host applies events with a smaller sequence number before
the snapshot and the rest after it (`RuntimeSession::nodes`).

### Errors

Channel codes (framed-channel.md) plus application codes:

| Code | Name | Meaning |
|---|---|---|
| 6 | CANCELLED | The host cancelled; the worker was killed |
| 7 | TIMEOUT | The target or the application controller did not answer in time; the worker was killed (late replies die with it) |
| 9 | FAILED | The operation crashed; the reason is not sent (it may contain state) |
| 10 | RESPONSE_TOO_LARGE | The encoded response exceeds the host's `max_payload` |
| `0x8001` | NOT_FOUND | Dead PID, unregistered name, process exited during the call |
| `0x8002` | NOT_SUPPORTED | Not a supervisor (CHILDREN) / not an idle OTP behaviour process (STATE) |
| `0x8003` | TOO_LARGE | Beyond the scale guard; repeat with `confirm` |
| `0x8004` | NOT_LOCAL | PID of another node |
| `0x8005` | BAD_REQUEST | Malformed parameters |
| `0x8006` | STATE_CHANGED | A STATE `path` or `offset` no longer exists in the fresh snapshot (the state changed since the view was built) |

ERROR detail, where present, is an ETF map.

## Markers

Bounded terms are ordinary terms in which a cut part is replaced by a tuple whose first
element is `'$iridis'` (ADR 0102):

| Marker | Meaning |
|---|---|
| `{'$iridis', more, Kind, Partial, Omitted}` | tuple/list/map cut to its first elements |
| `{'$iridis', depth, Kind, Size}` | subterm below the depth limit |
| `{'$iridis', budget, Kind, Size}` | subterm dropped, byte budget used up |
| `{'$iridis', binary, Prefix, Size}` | binary above the byte limit |
| `{'$iridis', bitstring, Prefix, Bits}` | bitstring above the byte limit |
| `{'$iridis', bigint, Bytes}` | integer too large to send |
| `{'$iridis', 'fun', M, F, A}` | fun (environment never copied) |
| `{'$iridis', masked, Kind}` | value of a secret-named field (ADR 0103) |
| `{'$iridis', masked_url, Redacted}` | URL with its password replaced by `*****` |
| `{'$iridis', escaped, Tuple}` | user tuple that itself starts with `'$iridis'` |

`Kind` is one of `atom integer float binary bitstring list tuple map pid port reference
fun`. The host decodes markers into `Term` variants; an unrecognised marker shape stays a
plain tuple.

## Versioning

Additive changes (new optional params, new response keys, new methods, new events, new
marker kinds) keep version 1: decoders ignore unknown keys, and the IDE checks the
capability bit or `helper_vsn` before using a newer method. Removing or retyping a field
is a new protocol version, negotiated in HELLO. The golden payload
`crates/ide-runtime/tests/data/golden.etf` pins the marker encoding.
