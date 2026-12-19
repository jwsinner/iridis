# Debug engine protocol (schema version 1)

The BEAM debug engine (`helper/src/iridis_dbg*.erl`, ticket DBG-02) is separable from Iridis
(ADR 0526). Its interface is Erlang functions and messages, documented here. Transports map
it:

- **The runtime helper's framed channel** (`iridis_dbg_channel`; ADRs 0493, 0525): method
  and event numbers, ETF payloads and error codes are given in each table below.
- **Others** (a DAP adapter, a test driver) call the same API. ADR 0526 sketches DAP.

Decisions: ADRs 0491–0493, 0520–0526. Requirements: OTP 29 or later and an emulator started
with `+D` (`iridis_dbg:available/0`). On anything else the engine does not start, the
helper's capability bit 6 is absent and every DEBUG method is UNKNOWN_METHOD.

## Versioning

`schema` (in the `info` answer) is 1. Changes are additive (ADR 0104): new requests, new
events, new keys in maps. Consumers ignore unknown keys and events. Removing or retyping a
field is a new schema version.

## API

```erlang
iridis_dbg:available() -> boolean().
iridis_dbg:status()    -> native | no_plus_d | otp_too_old | unavailable.
iridis_dbg:start(Owner :: pid(), Opts :: #{secret => fun((term()) -> boolean())})
    -> {ok, Agent :: pid()} | {error, {already_exists, Holder :: pid()}} | {error, term()}.
iridis_dbg:request(Agent, Request, ReplyTo :: pid(), Tag :: term()) -> ok.
    %% ReplyTo receives {iridis_dbg_reply, Tag, Result}
iridis_dbg:call(Agent, Request, Timeout) -> Result.
iridis_dbg:whereis() -> pid() | undefined.
```

- One agent per node, registered as `iridis_dbg`; `start/2` returns the running one.
- The agent monitors `Owner`. When the owner exits, the agent detaches (as `detach` below).
- Requests are handled in the order the agent receives them.
- Events go to the owner as `{iridis_dbg_event, Agent, Event}`.
- `Result` is `{ok, Map}` or `{error, Reason}`.
- `secret` is the masking predicate for previews (keys and variable names); default
  `iridis_dbg_vars:is_secret/1`.

Common shapes:

| Name | Shape |
|---|---|
| `Scope` | `any` \| `pid()` (local) \| `{name, Binary}` (registered name, matched by text at each hit) |
| `Breakpoint` | `#{module, requested_line, line, status, reason, functions, scope, hits}`; `status` is `verified` \| `moved` \| `unverified` \| `pending` \| `unresolved`; `line` is the resolved line or `undefined`; `functions` the `[{F, A}]` that have the line; `reason` an atom when not verified (below) |
| `Paused` | `#{pid, mfa, line, reason => breakpoint, t_hit, breakpoint => #{module, line}, registered_name, message_queue_len}`; `t_hit` is `os:system_time(nanosecond)` when the guard received the hit |
| `Frame` | `#{frame, mfa, line, file}` plus `vars => [Var]` for the frame whose variables were asked for |
| `Var` | `#{name, value, slot, rebound}`: `name` the Elixir name (binary); `value` a preview (binary, ≤ 480 bytes + `...`); `slot` `{x, N}` \| `{y, N}` \| `literal`; `rebound` how many earlier versions of the name the entry lists |

Unverified reasons: `not_in_function`, `no_code_at_or_after_line`, `not_loaded`,
`stale_beam` (the loaded code is not the `.beam` on disk), `otp_module`, `debugger_module`,
`preloaded`, `cover_compiled`, `no_beam_file`, `no_debug_info`, `unreadable_beam`,
`compile_failed`, `load_failed`. Pending reason: `old_code_in_use`.

## Requests

| Request | Channel method | Channel params (ETF map) | Answer `{ok, Map}` |
|---|---|---|---|
| `info` | `0x0301` DEBUG_INFO | — | `#{schema, guard, agent, started_ms, otp_release, breakpoints => [Breakpoint], modules => [module()], pending => [#{module, op, pids, since_ms}], paused => [Paused], hits, filtered}`. Over the channel this is also the attach. |
| `{set_breakpoint, M, Line, Scope}` | `0x0302` BREAKPOINT_SET | `module` (binary), `line`, `scope` (`any` default) | `Breakpoint` plus `set_us` and `instrument_us => #{chunk, compile, load}`. Instruments the module if needed. Setting the same `{M, Line}` again replaces its scope. |
| `{clear_breakpoint, M, Line}` | `0x0303` BREAKPOINT_CLEAR | `module`, `line` (the requested line) | `#{cleared, restored}`; `restored` is `true` (disk code back), `false` (other breakpoints remain, or not instrumented) or `pending` |
| `list_breakpoints` | `0x0304` BREAKPOINT_LIST | — | `#{breakpoints => [Breakpoint]}` |
| `{continue, Pid}` | `0x0305` CONTINUE | `pid` | `#{pid}` |
| `{frames, Pid, top \| FrameNo}` | `0x0306` FRAMES | `pid`, `frame` (`top` default) | `#{frames => [Frame], omitted, approximate}`; only the asked frame has `vars` |
| `paused` | `0x0307` PAUSED | — | `#{paused => [Paused]}` |
| `detach` | `0x0308` DEBUG_DETACH | — | `#{resumed, restored => [module()], pending => [module()]}`; the agent then exits |
| `{modules_changed, all \| [M]}` | `0x0309` MODULES_CHANGED | `modules` (`all` default, or names as binaries) | `#{modules}`; re-checks the named breakpoint modules now (the IDE's "compiled" notice) instead of at the next 1 s tick |

Errors:

| Reason | Channel code |
|---|---|
| `not_paused` | `0x8008` NOT_PAUSED |
| `bad_scope`, `too_many_breakpoints` (4,096), `bad_request` | `0x8005` BAD_REQUEST |
| `{already_exists, Holder}` from `start/2` | `0x8007` DEBUGGER_BUSY, detail `#{holder => Pid}` |
| module name not found (channel only) | `0x8001` NOT_FOUND |
| pid of another node (channel only) | `0x8004` NOT_LOCAL |
| `internal`, `agent_down`, `timeout` | `9` FAILED |

## Events

| Event | Channel event | Map |
|---|---|---|
| `{stopped, Map}` | `0x0401` STOPPED | `Paused` plus `frames => [Frame]` (the top frame with `vars`, at most 64 frames), `frames_omitted`, `approximate`, `t_sent` |
| `{resumed, Map}` | `0x0402` RESUMED | `#{pid, reason => continue}` |
| `{process_exited, Map}` | `0x0403` PROCESS_EXITED | `#{pid, reason}`: a paused process died; over the channel `reason` is bounded |
| `{breakpoint_resolved, Map}` | `0x0404` BREAKPOINT_RESOLVED | `Breakpoint`: a pending load finished, a waiting module loaded, or a reloaded module was re-instrumented |
| `{instrument_pending, Map}` | `0x0405` INSTRUMENT_PENDING | `#{module, op => instrument \| restore, pids}`: old code of the module still runs in those processes (at most 16 listed); retried each second, never purged |

## Variable names

From the compiler's names (ADR 0492): `_name@N` → `name` (the highest `N` is current; the
others count in `rebound`), `__name@N` → `_name`, `_N` hidden except inside capture funs
(`&Map.get(&1, id)`) where it is `&N`, Erlang variables unchanged. Sorted by name.
