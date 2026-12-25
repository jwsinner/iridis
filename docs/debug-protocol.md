# Debug engine protocol (schema version 1)

The BEAM debug engine (`helper/src/iridis_dbg*.erl`, ticket DBG-02) is separable from Iridis
(ADR 0526). Its interface is Erlang functions and messages, documented here. Transports map
it:

- **The runtime helper's framed channel** (`iridis_dbg_channel`; ADRs 0493, 0525): method
  and event numbers, ETF payloads and error codes are given in each table below.
- **Others** (a DAP adapter, a test driver) call the same API. ADR 0526 sketches DAP.

Decisions: ADRs 0491–0493, 0520–0526; steps (DBG-04) 0560–0566. Requirements: OTP 29 or later and an emulator started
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
| `Breakpoint` | `#{module, requested_line, line, status, reason, functions, scope, hits}`; `status` is `verified` \| `moved` \| `unverified` \| `pending` \| `unresolved`; `line` is the resolved line or `undefined`; `functions` the `[{F, A}]` that have the line; `reason` an atom when not verified (below). DBG-06: `generated => #{macro, line}` when only code a macro generated holds the resolved line (`verified` or `moved`; ADR 0876) |
| `Paused` | `#{pid, mfa, line, reason => breakpoint, t_hit, breakpoint => #{module, line}, registered_name, initial_call, message_queue_len}`; `t_hit` is `os:system_time(nanosecond)` when the guard received the hit; `initial_call` is the `{M, F, A}` the process was started as (proc_lib's `'$initial_call'`, else the VM's; DBG-10). A step's stop has `reason => step` and `step => #{kind, from, t_step}` instead of `breakpoint` (`from`: the stepping process whose step into continued here, else `undefined`; `t_step`: when the step started) |
| `StepKind` | `over` \| `into` \| `out` \| `run_to` |
| `Frame` | `#{frame, mfa, line, file}` plus `vars => [Var]` for the frame whose variables were asked for; `generated => #{macro, line, file, file_line}` when a macro defined the function (DBG-05: `macro` the module whose `quote` defined it, `line` the macro call's line; `file`, `file_line` with `location: :keep`) |
| `Var` | `#{name, value, slot, rebound}`: `name` the Elixir name (binary); `value` a preview (binary, ≤ 480 bytes + `...`); `slot` `{x, N}` \| `{y, N}` \| `literal`; `rebound` how many earlier versions of the name the entry lists. DBG-05: `history => [Preview]` the earlier versions' previews, newest first (≤ 8); `macro => Module` for a macro's hygienic variable (two `tmp`s are then different variables). DBG-06: a pipeline stage's value is a `Var` named `\|>N` with `pipe => #{stage, stages, line, head, label}` (`stage` 0 is the pipeline's first value, 1..`stages` what each stage returned; `line` the stage's, `head` the pipeline's first line; `label` the stage's function, `Enum.map`; ADR 0878), listed after the variables, by pipeline and stage |
| `Options` (DBG-05) | in `Breakpoint` when set: `condition`, `log` (the sources), `hit_count => {ge \| eq \| every, N}`, `count` (hits counted for the hit count), `errors`, `last_error`, `logged`, `log_dropped` |
| `Result` (DBG-05) | `#{id, ok => true, expr, us, preview, value, masked, truncated, remaining}` (`value` bounded and masked as STATE's, ADR 0102; `id` names it for VALUE) or `#{ok => false, expr, us, kind, message}`; `kind` `syntax` \| `compile` \| `error` \| `exit` \| `throw` \| `timeout` \| `unreadable` \| `crashed` |

Unverified reasons: `not_in_function`, `no_code_at_or_after_line`, `not_loaded`,
`stale_beam` (the loaded code is not the `.beam` on disk, nor the engine's own marked copy of
it; ADR 1310), `otp_module`, `elixir_module`
(a module of Elixir's own applications: elixir, logger, eex, ex_unit, iex, mix; ADR 1143),
`on_load` (the module has `-on_load` or `-nifs`: reloading it would re-run its on_load;
ADR 1143), `debugger_module`, `preloaded`, `cover_compiled`, `no_beam_file`,
`no_debug_info`, `unreadable_beam`, `compile_failed`, `load_failed`. Pending reason:
`old_code_in_use`.

## Requests

| Request | Channel method | Channel params (ETF map) | Answer `{ok, Map}` |
|---|---|---|---|
| `info` | `0x0301` DEBUG_INFO | — | `#{schema, guard, agent, started_ms, otp_release, breakpoints => [Breakpoint], modules => [module()], pending => [#{module, op, pids, since_ms}], paused => [Paused], stepping => [#{pid, kind, t_step}], hits, filtered, features => [atom()]}`. Over the channel this is also the attach. `features` lists what the engine can do (ADR 0550): `line_breakpoints`, `process_scope`, `continue`, `frames`, `detach`, `modules_changed`, `step`, `run_to_cursor` now; later engines add `pause`, `evaluate`, `watches`, `conditions`, `log_points`, `hit_counts`, `value_pages`, `pipeline_stages`, `mailbox`, `callers`, `hold_callers`, `message_scope`, `break_on_raise`, `crash_events`, `call_history`. Hosts ignore names they do not know; an answer without the key is treated as the first six. |
| `{set_breakpoint, M, Line, Scope}` | `0x0302` BREAKPOINT_SET | `module` (binary), `line`, `scope` (`any` default) | `Breakpoint` plus `set_us` and `instrument_us => #{chunk, compile, load}`. Instruments the module if needed. Setting the same `{M, Line}` again replaces its scope. |
| `{clear_breakpoint, M, Line}` | `0x0303` BREAKPOINT_CLEAR | `module`, `line` (the requested line) | `#{cleared, restored}`; `restored` is `true` (disk code back), `false` (other breakpoints remain, or not instrumented) or `pending`; with `kept => in_use \| linger` when the module stays instrumented for a paused process, a step, or a recent step (ADR 0561) |
| `list_breakpoints` | `0x0304` BREAKPOINT_LIST | — | `#{breakpoints => [Breakpoint]}` |
| `{continue, Pid}` | `0x0305` CONTINUE | `pid` | `#{pid}`; on a stepping process it cancels the step: `#{pid, step_cancelled => true}` and STEP_ENDED |
| `{frames, Pid, top \| FrameNo}` | `0x0306` FRAMES | `pid`, `frame` (`top` default) | `#{frames => [Frame], omitted, approximate}`; only the asked frame has `vars` |
| `paused` | `0x0307` PAUSED | — | `#{paused => [Paused]}` |
| `detach` | `0x0308` DEBUG_DETACH | — | `#{resumed, restored => [module()], pending => [module()]}`; the agent then exits. `pending` modules (a process still runs their original code) are restored by `iridis_dbg_restorer` once it leaves it, with no deadline; the next agent takes them over at start and lists them in DEBUG_INFO's `pending` with `op => restore` (ADR 1310) |
| `{modules_changed, all \| [M]}` | `0x0309` MODULES_CHANGED | `modules` (`all` default, or names as binaries) | `#{modules}`; re-checks the named breakpoint modules now (the IDE's "compiled" notice) instead of at the next 1 s tick |
| `{step, Pid, over \| into \| out}` | `0x030A` STEP | `pid`, `kind` | `#{pid, kind, depth, lines, follow, instrumented => [module()]}`; the paused process resumes running the step (RESUMED `reason => step`), and stops at its next line for it (ADR 0560). `lines` and `follow` count the temporary lines; `instrumented` lists modules a step into instrumented for this step (ADR 0562) |
| `{run_to, Pid, M, Line}` | `0x030B` RUN_TO | `pid`, `module`, `line` | `#{pid, kind => run_to, module, requested_line, line, status}`; `status` `verified` \| `moved`: the process runs to that line (any depth); `unverified` (with `reason`, as for breakpoints): nothing to run to, the process stays paused |
| `{set_breakpoint, M, Line, Scope, Options}` (DBG-05) | `0x0302` BREAKPOINT_SET | also `condition`, `log` (binaries ≤ 4,096 bytes), `hit_count` (> 0), `hit_mode` (`ge` default, `eq`, `every`) | `Breakpoint` with its options. A condition or a log message needs evaluation on (`evaluation_off` otherwise); a syntax error is kept and reported at the first hit |
| `{options, #{evaluate}}` (DBG-05) | `0x030F` DEBUG_OPTIONS | `evaluate` (boolean) | `#{evaluate}`. Off at attach: the host turns it on for a trusted project only (ADR 0573) |
| `{evaluate, Pid, top \| FrameNo, [Source], Opts}` (DBG-05) | `0x030D` EVALUATE | `pid`, `frame` (`top` default), `exprs` (1–64 binaries ≤ 64 KiB) or `expr`, `timeout_ms` (default 5,000, at most 60,000) | `#{results => [Result]}` in the order of `exprs`. Each runs in its own new process with the frame's binding and the module's environment at the line (ADRs 0570, 0571); the paused process runs nothing |
| `{value, Pid, {result, Id} \| {var, Frame, Name, Macro}, Req}` (DBG-05) | `0x030E` VALUE | `pid`; `result` (an id), or `name` with `frame` and `macro` (module name binary); `path` (≤ 64 STATE path steps), `offset`, `elems`, `depth`, `bin`, `budget` | `#{value, masked, truncated, remaining}`: the subterm at `path`, or with `offset` > 0 a page of it, bounded and masked (a page into a secret pair is refused) |
| `{step_options, Map}` | `0x030C` STEP_OPTIONS | `project_root` (binary ≤ 4,096 bytes; omitted: the VM's working directory), `packages` (≤ 1,024 binaries ≤ 255 bytes), `linger_ms` (0–600,000; default 30,000) | `#{root, packages, linger_ms}`; replaces the step policy: what a step into may instrument (ADR 0564) and how long modules stay instrumented after their last use (ADR 0561) |
| `{set_breakpoint, M, Line, {message, Target, Spec, Source}}` (DBG-07) | `0x0302` BREAKPOINT_SET | `scope` = `{message, Target, Spec, Source}`: `Target` a local pid or `{name, Binary}`, `Spec` the pattern encoded by `ide-debug::pattern` (`any`, `{atom, B}`, `{int, I}`, `{bin, B}`, `{tuple, [Spec]}`, `{list, [Spec], Tail}`, `{map, [{Key, Spec}]}`, `{struct, B, [{Key, Spec}]}`), `Source` the pattern's text | as BREAKPOINT_SET. Stops only the target, and only while it handles (in `handle_call/3`, `handle_cast/2` or `handle_info/2`) a message matching `Spec`; atoms are compared by text. With options, the hit count counts in-scope hits only (ADR 0601) |
| `{beam, {mailbox, Pid, Offset, Limit}}` (DBG-07) | `0x0320` MAILBOX | `pid`, `offset` (0), `limit` (100, at most 500) | `#{pid, total, messages => [#{index, kind, from, preview}], registered_name, links, monitors, monitored_by, monitor_names, status}`; `kind` is `call \| cast \| system \| exit \| down \| io \| timer \| info`; previews are bounded and masked (ADR 0604). Any local process, paused or not; never runs it |
| `{beam, {callers, [Pid]}}` (DBG-07) | `0x0321` CALLERS | `pids` (≤ 64 local pids) | `#{servers => [#{pid, paused_ms, callers => [Caller]}]}`; `Caller` = `#{pid, registered_name, initial_call, timeout_ms \| infinity, waited_ms, exact, queued, request, remaining_ms, held}`, soonest to time out first (ADR 0607) |
| `{beam, {hold_callers, Pid, Bool}}` (DBG-07) | `0x0322` HOLD_CALLERS | `pid` (paused, for `true`), `hold` | `#{pid, hold, held => [Pid]}`: the callers waiting on `pid` are suspended (they cannot time out) until it answers them, the hold is off, or 30 s after it resumed |
| `{beam, {options, Map}}` (DBG-07) | `0x0323` BEAM_OPTIONS | `break_on_raise` (false), `raise_notices` (true), `crash_events` (true) | `#{break_on_raise, raise_notices, crash_events}` (ADRs 0602, 0603, 0606) |
| `{beam, {history_start, [Pid]}}` (DBG-07) | `0x0324` HISTORY_START | `pids` (≤ 16 at a time) | `#{recording => [Pid], modules, setup_us}`: calls, returns and exceptions of project functions in those processes, the last 1,000 per process (ADR 0605) |
| `{beam, {history_stop, all \| [Pid]}}` (DBG-07) | `0x0325` HISTORY_STOP | `pids` (omitted: all) | `#{stopped => [Pid], recording => [Pid]}` (what is still recorded); the rings stay readable |
| `{beam, {history, Pid, Before, Limit}}` (DBG-07) | `0x0326` HISTORY | `pid`, `before` (a sequence number; omitted: the latest), `limit` (200, at most 500) | `#{pid, total, kept, recording, more, events => [#{seq, t, kind => call \| return \| exception, mfa, depth, preview}]}`, oldest first |
| `{set_pending, Name, Line, Scope, none \| Options}` (DBG-08) | `0x0340` BREAKPOINT_SET_PENDING | as BREAKPOINT_SET (options included) | A module that is loaded or on the code path: as BREAKPOINT_SET. Otherwise the breakpoint waits by name (no atom is made) and the answer is `Breakpoint` with `module` as a binary, `status => unverified`, `reason => not_loaded`; it is armed (BREAKPOINT_RESOLVED) when a debug test run's tracer defines the module, or at the run's barrier when the module is found (ADR 0611) |
| `{clear_pending, Name, M \| undefined, Line}` (DBG-08) | `0x0341` BREAKPOINT_CLEAR_PENDING | `module`, `line` | Drops the waiting entry; clears as BREAKPOINT_CLEAR when the module exists |
| `test_ready` (DBG-08) | `0x0342` TEST_READY | — | `#{ready}`: the host has sent every breakpoint; a debug test run's first test may start (ADR 0611) |

Errors:

| Reason | Channel code |
|---|---|
| `not_paused` (also: STEP or RUN_TO on a process that is not paused) | `0x8008` NOT_PAUSED |
| `bad_scope`, `too_many_breakpoints` (4,096), `bad_request` | `0x8005` BAD_REQUEST |
| `{already_exists, Holder}` from `start/2` | `0x8007` DEBUGGER_BUSY, detail `#{holder => Pid}` |
| module name not found (channel only) | `0x8001` NOT_FOUND |
| pid of another node (channel only) | `0x8004` NOT_LOCAL |
| `evaluation_off` (DBG-05: EVALUATE, or a condition or log message, while evaluation is off) | `0x8009` EVALUATION_OFF |
| `gone`, `no_variable`, `unavailable`, `too_large`, `no_frame` (VALUE) | `0x800A` NO_VALUE |
| `changed` (VALUE: the path no longer leads anywhere) | `0x8006` STATE_CHANGED |
| `raise_stop` (DBG-07: STEP or RUN_TO on a process stopped at a raise) | `9` FAILED, message "a process stopped at a raise can only continue" |
| `too_many` (HISTORY_START past 16 recorded processes) | `0x8005` BAD_REQUEST |
| `beam_unavailable` (DBG-07: the watcher or the recorder is not running) | `9` FAILED |
| `internal`, `agent_down`, `timeout` | `9` FAILED |

## Events

| Event | Channel event | Map |
|---|---|---|
| `{stopped, Map}` | `0x0401` STOPPED | `Paused` plus `frames => [Frame]` (the top frame with `vars`, at most 64 frames), `frames_omitted`, `approximate`, `t_sent` |
| `{resumed, Map}` | `0x0402` RESUMED | `#{pid, reason => continue}`, or `#{pid, reason => step, step => StepKind}` when it resumed to run a step |
| `{process_exited, Map}` | `0x0403` PROCESS_EXITED | `#{pid, reason}`: a paused process died; `#{pid, reason, stepping => true}`: a stepping process died (its step ended); over the channel `reason` is bounded |
| `{breakpoint_resolved, Map}` | `0x0404` BREAKPOINT_RESOLVED | `Breakpoint`: a pending load finished, a waiting module loaded, or a reloaded module was re-instrumented |
| `{instrument_pending, Map}` | `0x0405` INSTRUMENT_PENDING | `#{module, op => instrument \| restore, pids}`: old code of the module still runs in those processes (at most 16 listed); retried each second, never purged |
| `{step_continued, Map}` | `0x0406` STEP_CONTINUED | `#{pid, to, mfa, line}`: `pid`'s step into continued in process `to` (a GenServer handling its call, an Agent running its fun, a task it started), which stopped at `mfa`/`line`; a STOPPED for `to` follows with `step => #{kind => into, from => pid}`; `pid` runs on with its own step (ADR 0563) |
| `{step_ended, Map}` | `0x0407` STEP_ENDED | `#{pid, reason => cancelled}`: a step ended without a stop (CONTINUE on the stepping process) |
| `{log, Map}` (DBG-05) | `0x0408` LOG | `#{module, line, pid, text, t}`: a log point's message (masked); at most 1,000 a second, the rest counted in the breakpoint's `log_dropped` |
| `{breakpoint_error, Map}` (DBG-05) | `0x0409` BREAKPOINT_ERROR | `#{module, line, pid, kind => condition \| log, message, errors}`: a condition or log message failed. A failed condition also stops the process: its `Paused` has `condition_error => Message` |
| `{raised, Map}` (DBG-07) | `0x0420` RAISED | `#{pid, mfa, class, kind, message, preview, registered_name, t}`: an exception left an uninstrumented project function (a raise notice; at most 20 a second, one per exception and process) |
| `{crashed, Map}` (DBG-07) | `0x0421` CRASHED | `#{pid, registered_name, initial_call, class, kind, message, reason, stack => [#{mfa, file, line}], last_message, history => [Event], t}`: a project process died of an exception; `history` is the last 200 events when it was recorded |
| `{history_stopped, Map}` (DBG-07) | `0x0422` HISTORY_STOPPED | `#{pids, reason => overload, rate}`: recording stopped on its own (more than 50,000 events a second, or a backlog over 20,000 messages) |

### Values, evaluation and conditions (DBG-05)

ADRs 0570–0577. Features in `info` (ADR 0550): `evaluate`, `watches`, `conditions`,
`log_points`, `hit_counts`, `value_pages`; DBG-08 adds `test_modules` (the three requests
above, ADRs 0610–0611).

- **Never in the paused process.** Each expression, condition and log message runs in a
  new short-lived process with the frame's binding, killed at its deadline (5 s for
  EVALUATE; 1 s for a condition, which then counts as a condition error). The reader that
  copied the paused frame at the stop keeps the copy while the process stays paused, and
  evaluations and value pages read from it, so the paused process is not suspended again:
  its reductions do not change (ADR 0570).
- **The environment at the line.** `__MODULE__`, and the file's `alias`, `import`,
  `require` and `use` directives in scope at the line, `use` expanded (ADR 0571). Private
  functions are not callable.
- **Masking (ADR 0572).** A result whose expression ends in a secret name is masked
  whole; other results, value pages and watch values are masked by key; error and log
  messages are built from masked copies, and strings the binding holds under secret names
  are redacted wherever they appear in a result, a message or a log line.
- **Conditions, hit counts, log points (ADR 0574).** A condition is compiled once per
  breakpoint (a fun of the variables it reads) and run per hit in a new process; false
  resumes the process. A condition that fails stops the process with the error and emits
  BREAKPOINT_ERROR. The hit count counts the hits whose condition held: `ge` stops from
  the N-th on, `eq` at the N-th only, `every` at every N-th. A log point (with a `log`
  message) logs and never stops.
- **Trust (ADR 0573).** Evaluation is off until DEBUG_OPTIONS turns it on. The host does
  that only for a trusted project and turns it off when the trust is revoked.

### Line fidelity (DBG-06)

ADRs 0870–0881. Feature in `info` (ADR 0550): `pipeline_stages`. No new method or event:
the line pass (`iridis_dbg_lines`) runs inside instrumenting, and its results reach the
host in `Var`'s `pipe` and `Breakpoint`'s `generated`.

- **What is breakable.** Each pipeline stage on its own line (in pipeline order); `case`,
  `cond`, `receive`, `try`, `with … else` and multi-clause `fn` clause heads whose body
  starts on a later line (the stop is when that clause is taken); bodies whose first
  expression is a literal (`:ok`, from the source file); `cond` conditions, `case`
  subjects and comprehension filters on lines of their own; elements of tuples, lists and
  maps on lines of their own; a `case`, `cond`, `if` or `receive` on the line after the
  `x =` it binds (that stop replaces the `=` line's). One-line `fn` and capture bodies are
  breakable since DBG-13.
- **Stage values.** Each stage's result is bound to a temporary of the debug copy
  (`_iridis@pN`); evaluation order is unchanged. Temporaries are not part of an
  evaluation's binding; a stage's value is masked when its label is a secret name.
- **The breakable-line table.** `iridis_dbg:call(Agent, {lines, Module}, Timeout)` (Erlang
  API, for tests and tools; not on the wire, ADR 0875) answers `{ok, #{module, exact,
  lines => [#{line, functions, kind, label, generated}]}}`; `kind` is `line` (the
  compiler's), `stage`, `clause`, `body`, `condition`, `element` or `branch`. Asking
  instruments the module like a step does (it lingers, then the disk code is back).
- **Not changed.** Code a macro brought from another file (`location: :keep`) keeps its
  lines; Erlang modules are not rewritten.

### BEAM-only (DBG-07)

ADRs 0600–0609. Features in `info` (ADR 0550): `mailbox`, `callers`, `hold_callers`,
`message_scope`, `break_on_raise`, `crash_events`, `call_history`. Methods
`0x0320`–`0x032F` and events `0x0420`–`0x042F` belong to these parts
(`iridis_dbg_channel_beam`).

- **Mailbox (ADR 0604).** Read with `process_info/2` by a short-lived worker; the process
  never runs. `$gen_call` and `$gen_cast` show their request and sender, `system`
  messages theirs, `EXIT` and `DOWN` their reason. A queue over 50,000 messages is
  counted, not copied.
- **Callers (ADR 0607).** Processes in `gen:do_call/4` that monitor the paused server.
  The watcher traces `receive` of `$gen_call` on paused servers (its own trace session),
  so a call made after the pause has its exact arrival (`exact => true`); for a call made
  before the pause, `waited_ms` is a lower bound (the time since the pause). Holding
  suspends the callers; they are resumed when their reply arrives, when the hold is
  turned off, 30 s after the server resumed, or when the watcher exits.
- **Message scope (ADR 0601).** The watcher traces the target's `handle_call/3`,
  `handle_cast/2` and `handle_info/2` with a match spec that sends only the message
  (never the state); at a hit the agent asks which message is being handled
  (`trace:delivered/2` first, so the answer is exact, at most 250 ms).
- **Break on raise (ADR 0602).** Instrumented modules get a raise point before each
  `raise`, `throw` and `exit` call (lines `Line + K * 0x200000`, enabled only while break on
  raise is on). The stop has `reason => raise` and `raise => #{class, kind, message,
  preview, caught_by}`; its frames show the site's line and hide the raise point's own
  variable (`_iridis@rN`). STEP and RUN_TO are refused there (`raise_stop`).
- **Raise notices, crash events, history (ADRs 0603, 0605, 0606).** The recorder
  (`iridis_dbg_trace`) has one OTP 27+ trace session per feature, so they never see each
  other's patterns or the user's `:dbg`. New and reloaded modules are armed on a 1 s
  tick: a raise in a module loaded less than a second earlier can go unnoticed. Crash
  events come from a logger handler (`iridis_dbg_crash`) and, for recorded processes, a
  monitor, merged for 100 ms.
- **Masking.** Mailbox, caller, history and crash previews use the agent's secret
  predicate (the helper's `is_secret/1`, as in DBG-05): secret map keys, struct fields
  and keyword keys show `"*****"`.
- **Recompiles in the VM (DBG-09, ADRs 0914, 0915).** While some module has a breakpoint,
  the agent puts `iridis_dbg_capture` in Elixir's global compiler tracers. At
  `{on_module, Bytes, _}` for such a module (Phoenix's code reloader, IEx `recompile`), the
  compiling process hands the bytes to the agent and waits (at most 5 s) while it
  instruments them, loads the copy and re-resolves the module's breakpoints
  (BREAKPOINT_RESOLVED). The new code never runs uninstrumented. A compile in another OS
  process is caught by MODULES_CHANGED or the 1 s tick, as before. No wire change.

### Debug test runs and detach (hardening AD)

- **Test processes wait while something is paused (ADR 1313).** In a VM running ExUnit
  (its `ExUnit.Server` table exists), while any process is paused the agent suspends the
  test's and `setup_all`'s processes that are not paused themselves (ADR 1340: see below
  for steps). Their
  `receive … after` timers (`assert_receive`, written timeouts, `refute_receive`,
  `GenServer.call`) do not run meanwhile. They are resumed when no process is paused, and
  at detach. `iridis_dbg:holds_tests/0` says whether the VM has that table; the
  formatter raises `assert_receive`'s default wait (ADR 0985) only when it does not.
- **Modules left instrumented (ADR 1310).** Every instrumented copy carries the attribute
  `iridis_dbg_disk_md5`, the module MD5 of the disk code it was made from. A module whose
  loaded code is such a copy of the current `.beam` is instrumented by adopting it (the
  same recompile gives the same binary, so nothing is loaded), not refused as `stale_beam`.
  A module still pending restore at detach goes to `iridis_dbg_restorer` (no deadline;
  it checks the blocking processes once a second and logs at `notice`, domain
  `[iridis, debugger]`), and the next agent takes it over.
- **Test-only fault hook (ADR 1312).** The persistent term `{iridis_dbg, fault}`, a list
  of points, makes them raise (`tick`: the agent's 1 s tick; `tick_after_hold`: the same
  tick after its test-hold work, ADR 1341; `after_let_go`: right after held tests in the
  middle of a code load were let go, ADR 1412). A tick that raised is armed again.

### Holding tests while stepping, and the restorer's hand-over (hardening AG)

- **Who holds the tests (ADR 1340).** Every paused process, and every process whose step
  started less than 2 s ago (`?STEP_HOLD_MS`). A test process is held whenever some
  *other* process holds the tests, so a test stepping over or into a `GenServer.call`
  waits as long as the server is paused, and stepping the process a test waits for costs
  the test none of its wait. A step never holds the stepping process itself, and a step
  that runs longer than 2 s releases the tests until the next stop.
- **Re-holding is outside the message's `try` (ADR 1341).** The tick only marks a re-sync
  due; the suspends happen after the message, so a raise loses none of them.
- **Pending restores in the agent (ADR 1342)** follow the restorer's rule: while the
  processes that blocked the last try still run the old code (checked on their own
  stacks), the restore, whose soft purge checks every process, waits; it is tried anyway
  every 30 s, or every 5 s when no such process is known.
- **Hand-over to the restorer (ADR 1343).** Detach sends the modules to
  `iridis_dbg_restorer` with a monitor and waits for its acknowledgement; a restorer that
  exits without one (it was leaving) is replaced and the hand-over tried again. A new
  agent's take is acknowledged too (`{Ref, taken}`); one that gave up waiting sends
  `{Ref, cancel}`, and the restorer keeps the modules. A restorer unregisters before it
  leaves, and takes a hand-over that reached it first.
- **Detach releases the tests last (ADR 1344):** after the guard has resumed the paused
  processes and freed the debugger slot.

### A test held in a load, and stepping tests (hardening AJ)

- **First loads (ADR 1370).** A module the agent instruments (a breakpoint, a step into,
  the line table) that is not loaded yet is loaded by a loader process, never by the
  agent: the code server makes every load of a module wait while one process loads it,
  and that process may be a held test. While the agent waits, it resumes the held tests
  that are in the middle of a code load (they are held again after the message). After
  1 s it stops waiting: the breakpoint is `unverified` with `not_loaded` and the tick tries
  again (waiting 100 ms for the same loader).
- **A stepping test (ADR 1371)** next to another stop is held only while it waits (status
  `waiting`, not in `erts_internal:breakpoint/4`, `timer:sleep/1` or
  `'Elixir.Process':sleep/1`): a step over its own lines or a sleep runs, a step over a
  call to a paused server or `Task.await` on a paused task waits as long as the pause.
  How, since hardening AN (below).

### Holding a stepping test (hardening AN)

- **The rule (ADR 1410).** While another process holds the tests, a stepping test is
  suspended only while it is blocked in a `receive`, so its timer runs only while it runs;
  it is let go as soon as a message reaches it; if it blocks again without having taken a
  message, it is suspended again at once.
- **How.** The agent looks at each stepping test every 5 ms (`?STEP_LOOK_MS`), that process
  alone (ADR 1411). Blocked in the same place at two looks in a row without having run (at
  most `?LOOK_REDS` reductions between them), it is suspended, and the answer to a
  `process_info/2` sent after the suspend (which describes it suspended: one process's
  signals to another arrive in order) must show the same function, queue length and
  reductions, or it is let go at once. Held, it is let go when a look finds its queue
  grew; a `running` trace in the session `iridis_dbg_hold` then watches it until its next
  `out` (or the next look), and goes off before it is asked anything (a traced process
  asked for its queue is scheduled to answer, another event): blocked with no fewer
  messages, it is held again at once; blocked after it took one, it is a new wait. Its
  status is asked alone (asked with its queue length, a process answers itself and reads
  `running`). The session is made when first needed and
  destroyed at detach; it does not touch the agent's other trace sessions.
- **The hold's record (ADR 1412)** (held set, re-sync mark, stepping states, timer,
  session) is in the agent's process dictionary under `iridis_dbg_hold`, outside the state
  a raising message drops; every suspend and resume is recorded with it.

### Steps (DBG-04)

ADRs 0560–0566.

- **Only a paused process steps.** Only it resumes. Every other process keeps running, and
  other paused processes stay paused.
- **Temporary lines.** A step enables temporary lines and stops the process at the first
  one it reaches, at the right depth. Depth is the `<breakpoint>` frame's number.

  | Kind | Lines | Stops at |
  |---|---|---|
  | over | the current function's family (`def` and lifted funs) and the instrumented callers' families | depth ≤ the start depth |
  | out | the same lines as over | depth < the start depth |
  | into | the over lines, plus the family and the line's call targets | any depth |
  | run to | the resolved line | any depth |

- **What ends a step.**
  - A user breakpoint hit on the way ends the step with a normal breakpoint stop.
  - CONTINUE cancels the step, with STEP_ENDED.
  - The process's exit gives PROCESS_EXITED with `stepping => true`.
  - A step that never reaches one of its lines leaves the process running, still
    stepping.
- **Line counts.** Temporary lines are reference-counted and shared with breakpoints.
- **Module retention.** A module stays instrumented while a breakpoint, a temporary line
  or a paused process's frame is in it. After that it lingers for `linger_ms` (ADR 0561).
- **Step into.**
  - It finds its targets from the line's calls: static calls, funs held in variables (read
    from the frame), funs passed as arguments, and `GenServer.call` servers (their
    `handle_call/3`).
  - It instruments their modules on the way when the step policy allows: project code, or
    an opted-in package (ADRs 0562, 0564).
  - Another process continues the step only if it works for the stepping process:
    `'$callers'`, or `gen`'s `From` on its stack. This is one-shot and lasts 5 s
    (ADR 0563).

## Variable names

From the compiler's names (ADR 0492): `_name@N` → `name` (the highest `N` is current; the
others count in `rebound`), `__name@N` → `_name`, `_N` hidden except inside capture funs
(`&Map.get(&1, id)`) where it is `&N`, Erlang variables unchanged. Sorted by name.

## Host side (`ide-debug`, DBG-03)

The typed client of this protocol over the runtime helper channel. Decisions: ADRs
0530–0536.

- **Wire:** `ide_debug::wire` (method and event numbers, `SCHEMA = 1`, request encoders:
  module names as binaries, `pid` written back with node, numbers and creation).
- **Decoding:** `ide_debug::decode`, with explicit `Limits` (payload 4 MiB, 256 frames, 256
  variables per frame, 8 KiB per text, 1 MiB total text, 4,096 list items).
  - An oversized payload is refused before parsing.
  - Invalid ETF and wrong shapes are typed errors; the session counts them and continues.
  - Unknown keys and events are ignored (additive schema).
  - Cuts are marked (`truncated`, `omitted`). Fuzzed with proptest (`tests/fuzz.rs`).
- **Delivery:** events reach `ide-debug` through the helper channel's DEBUG lane. It is
  lossless and never waits for the UI's poll, and the helper writes it ahead of bulk
  answers (`docs/protocol/runtime-helper.md`).
- **Ordering:** answers and events carry the helper's sequence number. Per breakpoint and
  per paused process, the model applies only inputs newer than the one that last changed
  it. So a `pending` BREAKPOINT_SET answer after its BREAKPOINT_RESOLVED, or a CONTINUE
  answer after the process stopped again, never undoes the newer state.
- **Session:** `DebugSession` (one per `RuntimeRun`) has two threads: `iridis-debug` owns
  the model and `iridis-debug-wait` decodes answers. The UI reads an immutable
  `DebugSnapshot` (lock-free `ArcSwap`), and `notify` asks for a redraw after each publish.
  - Commands return at once; at most 8 DEBUG requests are in flight.
  - The paused set is non-stop: any number of processes up to 4,096, each with its decoded
    stop, frames and `StopTiming` (t_hit and t_sent from the VM; lane pop and model time
    on the host).
- **Breakpoint store:** keyed by editor file and line. The module comes from the workspace
  index (`ide_debug::locate::module_at_line`), with scopes any, process or registered name.
  - Each module's source is checked once per link with SOURCE (E-04): `Matches`,
    `OtherFile` or `Unknown`.
  - The engine keeps the disk beam's compile-info `source` on instrumented code, so the
    link survives instrumentation.
- **Links:** each bind (a new helper connection, or attach after detach) increments the
  session's link.
  - Handles carry the link, and an old handle is `Stale`.
  - A bind sends DEBUG_INFO, then a BREAKPOINT_SET for each stored breakpoint, pipelined.
    Each breakpoint then reports `Rearm::Same` or `Changed`.
  - When the connection ends, the state is `Lost` and the paused set is cleared: the
    engine resumed everyone.
- **Not available:** no capability bit 6 gives `Unavailable`, and nothing is sent.
  DEBUGGER_BUSY gives `Busy { holder }`.
- **Features (DBG-10, ADR 0550):** `DebugSnapshot.features` is the engine's `features` list
  as a bitset (`ide_debug::features::Features`). It is `NONE` until attached, and
  `SCHEMA_1` when the engine sent no list. The UI enables or disables each command and tab
  by it.
- **Refused breakpoints (DBG-10):** a BREAKPOINT_SET that fails is `Failed`. The usual
  cause is a module not yet on the code path: the breakpoint was set while Mix was still
  starting the VM. The next MODULES_CHANGED sends it again. The UI sends one when a debug
  run's app is up (`RuntimeEvent::Ready`), and after each compile.

### Steps (host API, DBG-04)

ADR 0566. These are the calls DBG-10's step buttons use. Each takes a paused
`ProcessHandle` and returns at once. Like `resume`, a call is refused with `NotPaused` or
`Stale`.

```rust
session.step_over(h)?;
session.step_into(h)?;
session.step_out(h)?;
session.run_to(h, &file, line)?;                 // module from the file's index spans
session.run_to_module(h, &file, line, module)?;  // when the caller knows it
session.set_step_packages(vec!["phoenix".into()])?; // also SessionConfig::step_packages
session.resume(h)?;                              // on a stepping handle: cancels its step
```

- **Snapshot.** `snapshot.stepping` lists the processes running a step: `Stepping {handle,
  kind, since_ns, continued_in}`. Look one up with `snapshot.stepping(h)`.
  - A process is either paused or stepping, never both.
  - A step's stop is a normal `Paused` with `stop.paused.reason == StopReason::Step` and
    `stop.paused.step == Some(StepInfo {kind, from, t_step_ns})`. Its `breakpoint` is
    `None`.
  - `continued_in` is the process a step into continued in ("continued in process X").
    That process is paused, and its `StepInfo.from` names the stepping process.
- **Options.** STEP_OPTIONS is sent lazily before a link's first STEP or RUN_TO. It
  carries `SessionConfig.project_root` and the step packages. An engine without it answers
  UNKNOWN_METHOD, which is ignored.
- **Errors.** A refused run to cursor (`unverified`) leaves the process paused and sets
  `last_error` to `Failed { method: RUN_TO, message: "that line cannot be stopped at
  (reason)" }`.

### Values (host API, DBG-05)

ADR 0576. Each call returns at once; answers show in the snapshot.

```rust
let cfg = SessionConfig { trust: Some(project.clone()), ..SessionConfig::default() };
session.set_trust(Some(project))?;    // later grant or revoke (None); ADR 0578
let id = session.evaluate(h, None, "Map.keys(conn.params)")?;   // EvalId; frame None = top
let w = session.add_watch("conn.request_path")?;                 // WatchId
session.remove_watch(w)?;
session.set_breakpoint_with(file, line, module, Scope::Any, BreakpointOptions {
    condition: Some("user.id == 42".into()),
    hit_count: Some(HitCount { mode: HitMode::AtLeast, n: 3 }),
    log_message: None,                                           // Some(..): log, never stop
})?;
session.set_breakpoint_options(&file, line, options)?;
let t = session.fetch_value(h, ValueTarget::Var { frame: None, name: "conn".into(),
                                                  macro_module: None }, req.path, req.offset)?;
```

- **Snapshot.** `snapshot.evaluation` is `EvalGate::{Untrusted, Waiting, On}`.
  `snapshot.watches` lists the watch expressions; `snapshot.logs` the latest 1,000 log
  lines (`LogLine {breakpoint, pid, message, t_ns}`).
  - Per paused process: `p.eval(id)` (`Evaluation {id, frame, expr, state}`),
    `p.watch(w)` and `p.value(t)` (`ValueAnswer {token, target, path, offset, result}`).
    They belong to that stop: a new stop of the process starts empty, and its watches are
    evaluated again in its top frame.
  - `EvalState` is `Pending`, `Done(EvalResult)`, `Failed(CommandError)` or `Skipped` (a
    stop's watches are not evaluated while more than 256 requests are queued).
  - `EvalOutcome::Value {preview, value: TermPart}` pages in a
    `TermView<TermPart>` like a process state: `TermView::new(value)`, then for a Cut or
    More row `fetch_value(h, ValueTarget::Result(result.id), req.path, req.offset)` and
    `view.attach(&req, part)`.
  - Breakpoints have `options: BreakpointOptions` and `report: BpReport {count, errors,
    last_error, logged, log_dropped}`. A stop whose condition failed has
    `stop.paused.condition_error`.
  - Variables have `macro_module` and `FrameSet::history_of(var)`; frames have
    `generated: Option<Generated {macro_module, line, file, file_line}>`.
  - DBG-06: a pipeline stage's value is a `Var` with `stage: Some(Stage {index, count,
    line, head, label})`; breakpoints have `generated: Option<(macro module, call line)>`
    when only macro-generated code holds the line.
- **Trust.** `SessionConfig::trust` (an `ide_mix::TrustedProject`). Without it, or once it
  is revoked, `evaluate`, and options with a condition or a log message, fail with
  `Failed { code: Some(EVALUATION_OFF) }`; hit counts and value pages of variables still
  work (no user code runs). The session sends DEBUG_OPTIONS `evaluate => true` at each
  attach, before the breakpoints, and `false` as soon as it sees the trust revoked.

### BEAM-only (host API, DBG-07)

ADR 0608. Each call returns at once; answers show in `snapshot.beam` (`BeamState`).

```rust
session.set_breakpoint_with(file, line, module, Scope::Message {
    target: MessageTarget::Name("Elixir.Shop.Cart".into()),
    pattern: "{:add, _item}".into(),            // ide_debug::pattern; refused when it does not parse
}, BreakpointOptions::default())?;
session.mailbox(h, 0, 100)?;                    // snapshot.beam.mailbox(h.pid)
session.callers(vec![h])?;                      // snapshot.beam.callers: (CallersMsg, received_ns)
session.hold_callers(h, true)?;                 // snapshot.beam.holds(h.pid)
session.set_beam_options(BeamOptions { break_on_raise: true, ..BeamOptions::default() })?;
session.history_start(vec![h])?;                // snapshot.beam.records(h.pid)
session.history(h, None, 200)?;                 // snapshot.beam.history(h.pid)
session.history_stop(None)?;
session.dismiss_notice(Some(id))?;              // None: all
```

- **Notices.** `snapshot.beam.notices` (at most 64, newest last): `Notice {id, link,
  received_ns, kind}` with `NoticeKind::{Raised, Crashed, HistoryStopped}`.
- **Stops at a raise.** `stop.paused.reason == StopReason::Raise` and
  `stop.paused.raise: Option<RaiseInfo>`; `step_*` and `run_to` fail with
  `Failed { message: "a process stopped at a raise can only continue" }`.
- **Options** are kept across attaches: the session sends BEAM_OPTIONS after each attach
  when they differ from the defaults.

