%% Debug engine (DBG-02; ADRs 0491-0493, 0520-0526): non-stop line breakpoints on OTP's
%% `erl_debugger`, as plain Erlang messages and functions.
%%
%% Separable from Iridis (ADR 0526): the engine modules (`iridis_dbg`, `iridis_dbg_guard`,
%% `iridis_dbg_compile`, `iridis_dbg_table`, `iridis_dbg_vars`, `iridis_dbg_step`) depend only
%% on OTP (kernel,
%% stdlib, compiler) and never encode bytes or know a transport. The runtime helper's
%% framed channel reaches them through one adapter, `iridis_dbg_channel`; a DAP adapter or
%% another transport would sit beside it. The message schema is `docs/debug-protocol.md`.
%%
%% API (all requests are asynchronous; call/3 is a synchronous convenience):
%%
%%   start(Owner, Opts)            -> {ok, Agent} | {error, {already_exists, Holder}}
%%                                    | {error, Reason}
%%   request(Agent, Req, ReplyTo, Tag) -> ok
%%       ReplyTo later receives {iridis_dbg_reply, Tag, Result}
%%   call(Agent, Req, Timeout)     -> Result
%%
%%   Req ::= info | list_breakpoints | paused | detach
%%         | {set_breakpoint, module(), Line, Scope}   Scope ::= any | pid() | {name, binary()}
%%         | {set_breakpoint, module(), Line, Scope, BpOpts}
%%             BpOpts ::= #{condition => binary(), log => binary(),
%%                          hit_count => {ge | eq | every, pos_integer()}}
%%         | {clear_breakpoint, module(), Line}
%%         | {continue, pid()} | {frames, pid(), top | FrameNo}
%%         | {modules_changed, all | [module()]}
%%         | {step, pid(), over | into | out} | {run_to, pid(), module(), Line}
%%         | {step_options, #{project_root => binary(), packages => [binary()],
%%                            linger_ms => non_neg_integer()}}
%%         | {evaluate, pid(), top | FrameNo, [binary()], #{timeout_ms => pos_integer()}}
%%         | {value, pid(), {var, top | FrameNo, binary(), module() | none} | {result, Id},
%%            #{path, offset, elems, depth, bin, budget}}
%%         | {options, #{evaluate => boolean()}}
%%         | {set_pending, Name :: binary(), Line, Scope, none | BpOpts}
%%         | {clear_pending, Name, module() | undefined, Line}
%%         | {arm_pending, module(), Line, {Scope, none | BpOpts}} | test_ready   (DBG-08)
%%   Result ::= {ok, map()} | {error, Reason :: atom()}
%%
%%   The owner receives {iridis_dbg_event, Agent, Event}:
%%   Event ::= {stopped, map()} | {resumed, map()} | {process_exited, map()}
%%           | {breakpoint_resolved, map()} | {instrument_pending, map()}
%%           | {step_continued, map()} | {step_ended, map()}
%%           | {log, map()} | {breakpoint_error, map()}
%%
%% Lifecycle. One agent per node (registered `iridis_dbg`), started by its owner (for the
%% helper: the connection process, on the IDE's first DEBUG request) together with the
%% guard (iridis_dbg_guard), which is registered as the node's `erl_debugger` and holds every
%% paused process's resume fun. On `detach`, and when the owner goes away, the agent disables
%% every line, resumes every paused process, loads the disk code of every module it
%% instrumented, frees the debugger slot and exits. If the agent itself dies, the guard
%% resumes what it holds and frees the slot. A process is never left paused without its
%% owner. Requests are handled in the order the agent receives them.
%%
%% Only modules holding breakpoints are instrumented (iridis_dbg_compile). A hit by a process
%% that no breakpoint on that line scopes in is resumed at once; the others stop, alone.
%%
%% Steps (DBG-04; ADRs 0492, 0560-0563) resume one paused process with reference-counted
%% temporary lines that only it stops at, plus a stack-depth check: step over stops on a
%% line of the current function or an instrumented caller at the same depth or less (deeper
%% recursion runs on), step out only at less, step into also at any line of the call
%% targets (project code instrumented on the way), run-to-cursor at one line. A step into a
%% line that hands work to another process (a GenServer call, an Agent or Task fun) follows
%% it: the first process working for the stepping one that runs the followed lines stops
%% there, and a `step_continued` event says so. Every other process keeps running.
%%
%% Values (DBG-05; ADRs 0570-0574): conditions and log points are decided by a short-lived
%% process the agent spawns per hit (iridis_dbg_eval, with the frame's binding read by
%% iridis_dbg_vars:binding/4), never by the paused process or the agent; a condition that
%% fails or errs is never ignored (the process stops with the error, and a
%% `breakpoint_error` event says so). Evaluation in a frame runs in its own process per
%% expression, which keeps its result for value pages until the paused process resumes.
%% Evaluation, conditions and log points are off until the IDE turns them on (`options`,
%% only for trusted folders: ADR 0573).
%%
%% Gate: OTP 29 or later and `erl_debugger:supported()` (the emulator started with `+D`).
%% On OTP 27/28 available/0 is false and no code here calls `erl_debugger`. Compiled with
%% OTP 27 like the rest of the helper (ADR 0106).
-module(iridis_dbg).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).
%% A process paused at a raise (DBG-07) can only continue: the raise happens next.
%% Raise points' lines (iridis_dbg_beam:is_raise_line/1).
-define(RAISE_OFF, 16#200000).
-define(RAISE_STOP(Pid, St), (element(1, map_get(why, map_get(Pid, St#st.paused))) =:= raise)).

-export([available/0, status/0, start/2, whereis/0, request/4, call/3, holds_tests/0]).
-export([init/4, restorer/1, reader/3, decide/3, evaluator/3, value_reader/3]).

-export_type([request/0, result/0, event/0, scope/0]).

-type scope() :: any | pid() | {name, binary()}.
-type request() :: info | list_breakpoints | paused | detach
                 | {set_breakpoint, module(), pos_integer(), scope()}
                 | {clear_breakpoint, module(), pos_integer()}
                 | {continue, pid()}
                 | {frames, pid(), top | non_neg_integer()}
                 | {modules_changed, all | [module()]}
                 | {step, pid(), over | into | out}
                 | {run_to, pid(), module(), pos_integer()}
                 | {step_options, map()}
                 | {set_breakpoint, module(), pos_integer(), scope(), map()}
                 | {evaluate, pid(), top | non_neg_integer(), [binary()], map()}
                 | {value, pid(), tuple(), map()}
                 | {options, map()}
                 | {set_pending, binary(), pos_integer(), scope(), none | map()}
                 | {clear_pending, binary(), module() | undefined, pos_integer()}
                 | {arm_pending, module(), pos_integer(), {scope(), none | map()}}
                 | {lines, module()}
                 | test_ready.
-type result() :: {ok, map()} | {error, atom()}.
-type event() :: {stopped | resumed | process_exited | breakpoint_resolved
                  | instrument_pending | step_continued | step_ended | log
                  | breakpoint_error, map()}.

%% Version of the message schema (docs/debug-protocol.md); additive changes keep it.
-define(SCHEMA, 1).
%% What this engine can do, in `info` (docs/debug-protocol.md, "Features"; ADR 0550): the
%% IDE greys out the rest. Tickets that add a request add its name here.
-define(FEATURES, [line_breakpoints, process_scope, continue, frames, detach,
                   modules_changed, step, run_to_cursor, evaluate, watches, conditions,
                   log_points, hit_counts, value_pages,
                   %% DBG-07 (iridis_dbg_beam)
                   mailbox, callers, hold_callers, message_scope, break_on_raise, crash_events,
                   call_history,
                   %% DBG-08
                   test_modules,
                   %% DBG-06 (iridis_dbg_lines)
                   pipeline_stages]).
%% A condition or log point that has not been decided by then is an error (ADR 0574). The
%% bound is for running them; reading the frame and compiling (a first hit) get
%% ?DECIDE_PREP_MS, so a slow compile on a busy machine is not the expression's fault
%% (DBG-13, ADR 0653).
-define(DECIDE_MS, 1000).
-define(DECIDE_PREP_MS, 10000).
%% Evaluation in a frame: default and largest timeout.
-define(EVAL_MS, 5000).
-define(EVAL_MAX_MS, 60000).
%% Value pages of variables are read within this.
-define(VALUE_MS, 2000).
%% Results kept per paused process (older ones are dropped), environments cached.
-define(MAX_RESULTS, 64).
-define(MAX_ENVS, 64).
%% Log events sent per second at most; the rest are counted (`log_dropped`).
-define(LOG_RATE, 1000).
%% Retry pending loads and check breakpoint modules' MD5 this often (ADR 0492).
-define(TICK_MS, 1000).
%% A reader that has not rendered its previews by then is replaced by the pure fallback.
-define(RENDER_MS, 300).
-define(READ_MS, 2000).
-define(MAX_BREAKPOINTS, 4096).
%% Modules left instrumented after a detach (a process still runs their original code) are
%% restored by `iridis_dbg_restorer` once those processes leave it, however long that takes
%% (ADR 1310): each period it checks only the processes that blocked the last attempt, and
%% tries the restore (whose soft purge checks every process) when they are clear, or at the
%% latest every ?RESTORE_FULL_MS.
-define(RESTORER, iridis_dbg_restorer).
-define(RESTORE_POLL_MS, 1000).
-define(RESTORE_FULL_MS, 30000).
%% With no blocking process known (old code held only by a fun or a literal), the restore
%% is tried this often.
-define(RESTORE_IDLE_MS, 5000).
%% ExUnit's table of the running test processes (ExUnit.OnExitHandler, Elixir 1.18-1.20).
-define(EXUNIT_TAB, 'Elixir.ExUnit.Server').
%% A step started from a pause holds the tests like the pause did, for at most this long
%% (ADR 1340): stepping the process a test waits for costs the test none of its wait, and
%% a step that never reaches a line holds nothing for long.
-define(STEP_HOLD_MS, 2000).
%% A stepping test process is held only while it is blocked in a `receive` (ADRs 1371,
%% 1410): next to another paused process it is looked at this often, to hold it once it
%% was seen blocked at two looks in a row, and to let it go when a message reached it.
-define(STEP_LOOK_MS, 5).
%% A blocked process answers a look that asks for its message queue itself, which costs it
%% a reduction, as a suspend does (measured on OTP 29.2): up to this many since the last
%% look, it has not run.
-define(LOOK_REDS, 2).
%% The first load of a module runs in a process of the agent's (ADR 1370): the agent waits
%% for it this long (?LOAD_RETRY_MS when that loader still runs from an earlier try), and
%% looks every ?LOAD_POLL_MS for held tests in the middle of a load, which it lets go.
-define(LOAD_WAIT_MS, 1000).
-define(LOAD_RETRY_MS, 100).
-define(LOAD_POLL_MS, 10).
%% A module instrumented for steps (no breakpoint of its own) is restored once no step has
%% used it for this long: consecutive steps do not recompile it each time (ADR 0562).
-define(STEP_LINGER_MS, 30000).
-define(LINGER(St), maps:get(linger_ms, St#st.policy, ?STEP_LINGER_MS)).
%% A followed line (step into a call that another process serves) waits this long for that
%% process, the default `GenServer.call` timeout.
-define(FOLLOW_MS, 5000).

-record(st, {
    owner :: pid(),
    guard :: pid(),
    started :: integer(),
    %% Options: secret => fun((term()) -> boolean()) (masking of previews)
    opts = #{} :: map(),
    %% {Module, RequestedLine} => breakpoint (see bp_view/2)
    bps = #{} :: map(),
    %% Module => instrumented-module record (iridis_dbg_compile)
    mods = #{} :: map(),
    %% Module => iridis_dbg_table:table()
    tables = #{} :: map(),
    %% Decider contexts by module, with the table they were made from (DBG-05).
    dctx = #{} :: map(),
    %% Module => #{op => instrument | restore, pids => [pid()], since => ms}
    pending = #{} :: map(),
    %% Module => Reason: breakpoints wait for it to load (or to match its .beam)
    waiting = #{} :: map(),
    %% Pid => #{mfa, line, t_hit, mon, bp, sent => boolean()}
    paused = #{} :: map(),
    %% Reader pid => #{mon, pid, purpose => stop | {frames, ReplyTo, Tag}, raw, timer}
    readers = #{} :: map(),
    hits = 0 :: non_neg_integer(),
    filtered = 0 :: non_neg_integer(),
    tick = undefined :: reference() | undefined,
    %% Pid => step (see step/3): #{kind, depth, over, into, lines, mon, t_step}
    steps = #{} :: map(),
    %% Pid => #{lines, until, t_step}: lines another process may continue Pid's step in
    follows = #{} :: map(),
    %% {Module, Line} => references from steps and follows (temporary lines)
    temp = #{} :: map(),
    %% Module => when a step last used it (ms): candidates for the linger restore
    step_mods = #{} :: map(),
    %% What a step into may instrument (iridis_dbg_step:policy/1)
    policy = #{root => undefined, packages => [], linger_ms => ?STEP_LINGER_MS} :: map(),
    %% DBG-05. Evaluation, conditions and log points allowed (`options`, ADR 0573).
    eval = false :: boolean(),
    %% Decider pid => #{mon, timer, pid, mfa, line, t, key, vsn}: a condition or log point
    %% being decided for a hit
    deciders = #{} :: map(),
    %% Evaluator pid => #{mon, timer, pid, req, index, id, done}: one expression of an
    %% EVALUATE; it keeps its result afterwards
    evals = #{} :: map(),
    %% Request ref => #{reply => {ReplyTo, Tag}, left, results => #{Index => map()}}
    eval_reqs = #{} :: map(),
    %% Result id => #{keeper, pid}
    results = #{} :: map(),
    %% Value reader pid => #{mon, timer, reply => {ReplyTo, Tag}}
    aux = #{} :: map(),
    %% {Module, Line} => Elixir env (iridis_dbg_eval:env/3)
    envs = #{} :: map(),
    next_id = 1 :: pos_integer(),
    %% {Second, Count}: log events sent this second
    logs = {0, 0} :: {integer(), non_neg_integer()},
    %% BEAM-only parts (DBG-07): iridis_dbg_beam:start/2
    beam = #{} :: map(),
    %% Breakpoint modules the compiler tracer watches (DBG-09, iridis_dbg_capture), sorted
    reload = [] :: [module()],
    %% Module => {Pid, Monitor}: a first load the agent stopped waiting for (ADR 1370)
    loads = #{} :: #{module() => {pid(), reference()}}
}).

%% The test holds of a debug test run (ADRs 1313, 1340, 1411, 1412), kept in the agent's
%% process dictionary under ?HOLD_KEY, outside the state a raising message drops.
-define(HOLD_KEY, iridis_dbg_hold).
-record(hold, {
    %% The test processes this agent suspended (once each)
    held = #{} :: #{pid() => true},
    %% The {paused, stepping} sizes the holds were chosen for, or `resync`
    for = {0, 0} :: {non_neg_integer(), non_neg_integer()} | resync,
    %% Stepping tests next to another process that holds the tests (step_look/2):
    %% {look, none | {Function, QueueLength, Reductions}} while they run or were seen
    %% blocked once, {held, QueueLength, Reductions}, or {watch, QueueLength} let go
    steps = #{} :: #{pid() => tuple()},
    %% When the first hold of a step in flight runs out, with nothing paused (ADR 1340)
    until = undefined :: integer() | undefined,
    %% {Timer, At}: the next look at the stepping tests, or `until`
    timer = undefined :: {reference(), integer()} | undefined,
    %% The trace session that watches stepping tests let go (`running`), made when needed
    session = undefined :: term()
}).

%% ---------------------------------------------------------------------------------------
%% Gate

-spec available() -> boolean().
available() ->
    status() =:= native.

%% native | no_plus_d (OTP 29+ without `+D`) | otp_too_old (OTP 27/28) | unavailable
-spec status() -> native | no_plus_d | otp_too_old | unavailable.
status() ->
    case ?TRY(list_to_integer(erlang:system_info(otp_release))) of
        N when is_integer(N), N >= 29 ->
            case code:ensure_loaded(erl_debugger) of
                {module, erl_debugger} ->
                    case ?TRY(erl_debugger:supported()) of
                        true -> native;
                        false -> no_plus_d;
                        _ -> unavailable
                    end;
                _ ->
                    unavailable
            end;
        N when is_integer(N) ->
            otp_too_old;
        _ ->
            unavailable
    end.

%% ---------------------------------------------------------------------------------------
%% API

%% Starts the node's agent for Owner, or returns the running one. Opts: `secret`, a
%% predicate on map keys and variable names whose values previews mask (default: a small
%% built-in list, iridis_dbg_vars:is_secret/1). Never raises; waits at most 5 s.
-spec start(pid(), map()) -> {ok, pid()} | {error, term()}.
start(Owner, Opts) ->
    case available() of
        false ->
            {error, unavailable};
        true ->
            case erlang:whereis(?MODULE) of
                Pid when is_pid(Pid) ->
                    {ok, Pid};
                undefined ->
                    Ref = make_ref(),
                    {Pid, MRef} = spawn_monitor(?MODULE, init, [Owner, Opts, self(), Ref]),
                    receive
                        {Ref, Reply} ->
                            erlang:demonitor(MRef, [flush]),
                            Reply;
                        {'DOWN', MRef, process, Pid, _} ->
                            {error, agent_down}
                    after 5000 ->
                        exit(Pid, kill),
                        erlang:demonitor(MRef, [flush]),
                        {error, agent_timeout}
                    end
            end
    end.

-spec whereis() -> pid() | undefined.
whereis() ->
    erlang:whereis(?MODULE).

%% Asynchronous: the answer arrives as {iridis_dbg_reply, Tag, result()}.
-spec request(pid(), request(), pid(), term()) -> ok.
request(Agent, Req, ReplyTo, Tag) ->
    Agent ! {iridis_dbg_request, Req, ReplyTo, Tag},
    ok.

-spec call(pid(), request(), timeout()) -> result().
call(Agent, Req, Timeout) ->
    Tag = make_ref(),
    MRef = erlang:monitor(process, Agent),
    request(Agent, Req, self(), Tag),
    receive
        {iridis_dbg_reply, Tag, Result} ->
            erlang:demonitor(MRef, [flush]),
            Result;
        {'DOWN', MRef, process, Agent, _} ->
            receive
                {iridis_dbg_reply, Tag, Result} -> Result
            after 0 -> {error, agent_down}
            end
    after Timeout ->
        erlang:demonitor(MRef, [flush]),
        {error, timeout}
    end.

%% ---------------------------------------------------------------------------------------
%% Agent

-spec init(pid(), map(), pid(), reference()) -> ok.
init(Owner, Opts, Parent, Ref) ->
    process_flag(message_queue_data, off_heap),
    %% Previews rendered here (a reader that timed out) mask with the owner's predicate too.
    _ = put(iridis_dbg_secret, maps:get(secret, Opts, fun iridis_dbg_vars:is_secret/1)),
    case iridis_dbg_guard:start() of
        {ok, Guard, _Session} ->
            case ?TRY(register(?MODULE, self())) of
                true ->
                    erlang:monitor(process, Owner),
                    erlang:monitor(process, Guard),
                    Parent ! {Ref, {ok, self()}},
                    St0 = #st{owner = Owner, guard = Guard, opts = Opts,
                              started = erlang:system_time(millisecond),
                              beam = iridis_dbg_beam:start(Owner, Opts)},
                    loop(adopt_restores(take_restorer(), St0));
                _ ->
                    Guard ! {stop, self(), self()},
                    Parent ! {Ref, {error, race}},
                    ok
            end;
        Error ->
            Parent ! {Ref, Error},
            ok
    end.

loop(St0) ->
    receive
        Msg ->
            case handle(Msg, St0) of
                {continue, St} -> loop(hold_tests(St));
                stop -> ok
            end
    end.

%% Every message is handled under a try: a bug costs that message, not the session. A hit
%% whose handling failed is resumed, so it never stays paused.
handle(Msg, St) ->
    try handle_1(Msg, St)
    catch
        _:_ ->
            case Msg of
                {iridis_dbg_hit, Pid, _, _, _} -> resume_quiet(Pid, St);
                {iridis_dbg_decided, D, _} -> decided_crash(D, St);
                {iridis_dbg_request, _, ReplyTo, Tag} -> reply(ReplyTo, Tag, {error, internal});
                {iridis_dbg_reloaded, _, _, Alias} -> Alias ! {Alias, ok};
                _ -> ok
            end,
            {continue, rearm_after_crash(Msg, St)}
    end.

%% A tick whose work raised: `St` is the state from before it, whose `tick` still names the
%% timer that just fired, and arm_tick/1 arms only when there is none. Without this the
%% tick stopped for the session: pending restores and loads, the linger restore, re-arming
%% after a reload and the compiler tracer were never retried (ADR 1312).
rearm_after_crash({timeout, Ref, tick}, #st{tick = Ref} = St) ->
    arm_tick(St#st{tick = undefined});
rearm_after_crash(_Msg, St) ->
    St.

handle_1({iridis_dbg_hit, Pid, MFA, Line, T}, St) ->
    {continue, hit(Pid, MFA, Line, T, St)};
handle_1({iridis_dbg_request, detach, ReplyTo, Tag}, St) ->
    Summary = detach(St),
    reply(ReplyTo, Tag, {ok, Summary}),
    stop;
handle_1({iridis_dbg_request, Req, ReplyTo, Tag}, St0) ->
    {Reply, St1} = try request(Req, {ReplyTo, Tag}, St0)
                  catch error:function_clause -> {{error, bad_request}, St0}
                  end,
    ok = iridis_dbg_beam:after_request(Req, St1#st.bps),
    St = sync_reload(St1#st{beam = iridis_dbg_beam:sync_raises(maps:keys(St1#st.mods), St1#st.beam)}),
    case Reply of
        noreply -> ok;
        _ -> reply(ReplyTo, Tag, Reply)
    end,
    {continue, St};
handle_1({iridis_dbg_raw, R, Raw}, St) ->
    {continue, reader_raw(R, Raw, St)};
handle_1({iridis_dbg_rendered, R, Result}, St) ->
    {continue, reader_done(R, Result, St)};
handle_1({timeout, _, {reader, R}}, St) ->
    {continue, reader_timeout(R, St)};
handle_1({iridis_dbg_decided, D, Result}, St) ->
    {continue, decided(D, Result, St)};
handle_1({iridis_dbg_deciding, D}, St) ->
    {continue, deciding(D, St)};
handle_1({timeout, _, {decider, D}}, St) ->
    {continue, decider_failed(D, decider_timeout(D, St), St)};
handle_1({iridis_dbg_evaluated, E, Result, Env}, St) ->
    {continue, evaluated(E, Result, Env, St)};
handle_1({timeout, _, {evaluator, E}}, St) ->
    {continue, evaluator_failed(E, timeout, St)};
handle_1({timeout, _, {aux, A}}, St) ->
    {continue, aux_timeout(A, St)};
handle_1({iridis_dbg_aux_done, A}, St) ->
    {continue, aux_done(A, St)};
handle_1({timeout, Ref, tick}, #st{tick = Ref} = St) ->
    ok = fault(tick),
    %% The tests are re-held after the message (hold_tests/1 in loop/1, outside the try):
    %% a raise later in this tick then loses no suspend it made (ADR 1341).
    St1 = arm_tick(resync_hold(tick(all, St#st{tick = undefined}))),
    ok = fault(tick_after_hold),
    ok = iridis_dbg_capture:reload_check(),
    {continue, sync_reload(St1#st{beam = iridis_dbg_beam:sync_raises(maps:keys(St1#st.mods), St1#st.beam)})};
handle_1({timeout, Ref, hold}, St) ->
    %% The stepping tests are looked at (ADR 1410), or a step's hold ran out (ADR 1340).
    ok = hold_timeout(Ref),
    {continue, St};
handle_1({trace, Pid, Kind, _}, St) when Kind =:= in; Kind =:= out ->
    %% A stepping test that was let go was scheduled (ADR 1410).
    ok = hold_event(Pid, Kind),
    {continue, St};
handle_1({iridis_dbg_reloaded, M, Bin, Alias}, St) ->
    %% A breakpoint module was just recompiled in this VM (the compiler tracer waits in the
    %% compiling process until this answer).
    St1 = arm_tick(reloaded(M, Bin, St)),
    Alias ! {Alias, ok},
    {continue, sync_reload(St1#st{beam = iridis_dbg_beam:sync_raises(maps:keys(St1#st.mods), St1#st.beam)})};
handle_1({'DOWN', _, process, Pid, _}, #st{owner = Pid} = St) ->
    _ = detach(St),
    stop;
handle_1({'DOWN', _, process, Pid, _}, #st{guard = Pid} = St) ->
    %% The guard holds the resume funs; without it nothing can be resumed or reported.
    _ = detach(St),
    stop;
handle_1({'DOWN', MRef, process, Pid, Reason}, St) ->
    {continue, down(MRef, Pid, Reason, St)};
handle_1(_Other, St) ->
    {continue, St}.

reply(ReplyTo, Tag, Result) ->
    ReplyTo ! {iridis_dbg_reply, Tag, Result},
    ok.

event(Kind, Map, #st{owner = Owner}) ->
    Owner ! {iridis_dbg_event, self(), {Kind, Map}},
    ok.

%% ---------------------------------------------------------------------------------------
%% Requests

%% Test modules (DBG-08; ADRs 0610, 0611): a breakpoint in a module that is not defined yet
%% (an ExUnit test module, compiled from `.exs` when the run starts) waits by name in
%% iridis_dbg_capture, which arms it (arm_pending) in the compiling process as soon as the
%% module exists; TEST_READY tells the run's barrier the IDE has sent every breakpoint.
request({set_pending, Name, Line, Scope, Opts}, From, St)
  when is_binary(Name), is_integer(Line), Line > 0, Opts =:= none orelse is_map(Opts) ->
    case valid_scope(Scope) of
        false ->
            {{error, bad_scope}, St};
        true ->
            case iridis_dbg_capture:add_pending(Name, Line, {Scope, Opts}) of
                {captured, M} -> request(set_request(M, Line, Scope, Opts), From, St);
                pending -> {{ok, iridis_dbg_capture:pending_view(Name, Line, Scope)}, St}
            end
    end;
request({clear_pending, Name, M, Line}, From, St) when is_binary(Name), is_integer(Line) ->
    Was = iridis_dbg_capture:remove_pending(Name, Line),
    case is_atom(M) andalso M =/= undefined of
        true -> request({clear_breakpoint, M, Line}, From, St);
        false -> {{ok, #{cleared => Was}}, St}
    end;
request({arm_pending, M, Line, {Scope, Opts}}, From, St0) when is_atom(M), is_integer(Line) ->
    {Reply, St} = request(set_request(M, Line, Scope, Opts), From, St0),
    case Reply of
        {ok, _} -> event(breakpoint_resolved, bp_view({M, Line}, maps:get({M, Line}, St#st.bps)), St);
        _ -> ok
    end,
    {Reply, St};
%% The breakable-line table of M (DBG-06, ADR 0875): instruments M like a step does (it
%% lingers, then the disk code is back) unless it already is. Erlang API only (C-20, tests):
%% #{module, exact, lines => [#{line, functions, kind, label, generated}]}.
request({lines, M}, _From, St0) when is_atom(M) ->
    {St1, Why} = case maps:is_key(M, St0#st.mods) of
                     true -> {St0, undefined};
                     false -> step_instrument(M, St0)
                 end,
    case {maps:find(M, St1#st.mods), ?TRY(erl_debugger:breakpoints(M))} of
        {{ok, #{analysis := Analysis}}, {ok, ByFun}} ->
            Exact = case maps:find(M, St1#st.tables) of
                        {ok, #{exact := E}} -> E;
                        error -> false
                    end,
            {{ok, #{module => M, exact => Exact,
                    lines => iridis_dbg_table:lines(ByFun, Analysis)}}, St1};
        _ ->
            {{error, case Why of
                         undefined -> not_loaded;
                         _ -> Why
                     end}, St1}
    end;
request(test_ready, _From, St) ->
    {{ok, #{ready => iridis_dbg_capture:ready()}}, St};
request(info, _From, St) ->
    {{ok, #{schema => ?SCHEMA,
            guard => St#st.guard,
            agent => self(),
            started_ms => St#st.started,
            otp_release => list_to_binary(erlang:system_info(otp_release)),
            features => ?FEATURES,
            evaluate => St#st.eval,
            breakpoints => [bp_view(K, B) || K := B <- St#st.bps],
            modules => maps:keys(St#st.mods),
            pending => [pending_view(M, P) || M := P <- St#st.pending],
            paused => [stop_view(Pid, P) || Pid := P <- St#st.paused],
            stepping => [step_view(Pid, S) || Pid := S <- St#st.steps],
            hits => St#st.hits,
            filtered => St#st.filtered}}, St};
request({set_breakpoint, M, Line, Scope}, _From, St) when is_atom(M), is_integer(Line), Line > 0 ->
    set_bp(M, Line, Scope, #{}, St);
request({set_breakpoint, M, Line, Scope, Opts}, _From, St)
  when is_atom(M), is_integer(Line), Line > 0, is_map(Opts) ->
    case bp_options(Opts, St) of
        {ok, BpOpts} -> set_bp(M, Line, Scope, BpOpts, St);
        {error, _} = E -> {E, St}
    end;
request({options, Opts}, _From, St) when is_map(Opts) ->
    Eval = maps:get(evaluate, Opts, St#st.eval) =:= true,
    {{ok, #{evaluate => Eval}}, St#st{eval = Eval}};
request({evaluate, Pid, Which, Exprs, Opts}, From, St)
  when is_pid(Pid), Which =:= top orelse (is_integer(Which) andalso Which >= 0),
       is_list(Exprs), Exprs =/= [], length(Exprs) =< 64, is_map(Opts) ->
    case {St#st.eval, maps:find(Pid, St#st.paused)} of
        {false, _} -> {{error, evaluation_off}, St};
        {true, error} -> {{error, not_paused}, St};
        {true, {ok, P}} -> evaluate(Pid, P, Which, Exprs, Opts, From, St)
    end;
request({value, Pid, {result, Id}, Req}, {ReplyTo, Tag}, St) when is_pid(Pid), is_map(Req) ->
    case maps:find(Id, St#st.results) of
        {ok, #{keeper := K, pid := Pid}} ->
            K ! {iridis_dbg_value, Req, ReplyTo, Tag},
            {noreply, St};
        _ ->
            {{error, gone}, St}
    end;
request({value, Pid, {var, Which, Name, Macro}, Req}, From, St)
  when is_pid(Pid), is_binary(Name), is_map(Req),
       Which =:= top orelse (is_integer(Which) andalso Which >= 0) ->
    case maps:find(Pid, St#st.paused) of
        {ok, P} -> {noreply, spawn_value_reader(Pid, P, Which, {Name, Macro}, Req, From, St)};
        error -> {{error, not_paused}, St}
    end;
request({clear_breakpoint, M, Line}, _From, St) when is_atom(M), is_integer(Line) ->
    clear_bp(M, Line, St);
request(list_breakpoints, _From, St) ->
    {{ok, #{breakpoints => [bp_view(K, B) || K := B <- St#st.bps]}}, St};
request({continue, Pid}, _From, St) when is_pid(Pid) ->
    case maps:is_key(Pid, St#st.paused) of
        true ->
            {{ok, #{pid => Pid}}, resume(Pid, continue, St)};
        false when is_map_key(Pid, St#st.steps) ->
            %% Continue while stepping: the step is cancelled and the process runs on.
            event(step_ended, #{pid => Pid, reason => cancelled}, St),
            {{ok, #{pid => Pid, step_cancelled => true}}, end_step(Pid, St)};
        false ->
            {{error, not_paused}, St}
    end;
request({beam, Req}, From, St) ->
    Ctx = #{paused => St#st.paused,
            secret => maps:get(secret, St#st.opts, fun iridis_dbg_vars:is_secret/1)},
    {Reply, Beam} = iridis_dbg_beam:request(Req, From, St#st.beam, Ctx),
    {Reply, St#st{beam = Beam}};
request({step, Pid, Kind}, _From, St)
  when is_pid(Pid), Kind =:= over orelse Kind =:= into orelse Kind =:= out ->
    case maps:is_key(Pid, St#st.paused) of
        true when ?RAISE_STOP(Pid, St) -> {{error, raise_stop}, St};
        true -> step(Pid, Kind, St);
        false -> {{error, not_paused}, St}
    end;
request({run_to, Pid, M, Line}, _From, St)
  when is_pid(Pid), is_atom(M), is_integer(Line), Line > 0 ->
    case maps:is_key(Pid, St#st.paused) of
        true when ?RAISE_STOP(Pid, St) -> {{error, raise_stop}, St};
        true -> run_to(Pid, M, Line, St);
        false -> {{error, not_paused}, St}
    end;
request({step_options, Opts}, _From, St) when is_map(Opts) ->
    Policy = iridis_dbg_step:policy(Opts),
    ok = iridis_dbg_beam:policy(Policy, St#st.beam),
    {{ok, Policy}, St#st{policy = Policy}};
request({frames, Pid, Which}, {ReplyTo, Tag}, St)
  when is_pid(Pid), Which =:= top orelse (is_integer(Which) andalso Which >= 0) ->
    case maps:is_key(Pid, St#st.paused) of
        true ->
            W = case Which of
                    top -> top;
                    N -> {frame, N}
                end,
            {noreply, spawn_reader(Pid, W, {frames, ReplyTo, Tag}, St)};
        false ->
            {{error, not_paused}, St}
    end;
request(paused, _From, St) ->
    {{ok, #{paused => [stop_view(Pid, P) || Pid := P <- St#st.paused]}}, St};
request({modules_changed, Which}, _From, St0) when Which =:= all; is_list(Which) ->
    St = arm_tick(tick(Which, St0)),
    {{ok, #{modules => maps:keys(St#st.mods)}}, St}.

%% The SET request of a pending breakpoint (DBG-08), with its options when it has any.
set_request(M, Line, Scope, none) -> {set_breakpoint, M, Line, Scope};
set_request(M, Line, Scope, Opts) -> {set_breakpoint, M, Line, Scope, Opts}.

valid_scope(any) -> true;
valid_scope(Pid) when is_pid(Pid) -> node(Pid) =:= node();
valid_scope({name, N}) when is_binary(N) -> byte_size(N) =< 255;
valid_scope(S) -> iridis_dbg_beam:valid_scope(S).

%% ---------------------------------------------------------------------------------------
%% Breakpoints

set_bp(M, Line, Scope, BpOpts, St0) ->
    case valid_scope(Scope) of
        false ->
            {{error, bad_scope}, St0};
        true when map_size(St0#st.bps) >= ?MAX_BREAKPOINTS,
                  not is_map_key({M, Line}, St0#st.bps) ->
            {{error, too_many_breakpoints}, St0};
        true ->
            T0 = erlang:monotonic_time(microsecond),
            Key = {M, Line},
            Old = maps:without([condition, log, hit_count, count, errors, last_error,
                                compiled, logged, log_dropped],
                               maps:get(Key, St0#st.bps, #{})),
            Bp = maps:merge(Old#{scope => Scope, status => unresolved, line => undefined,
                                 functions => [], reason => undefined,
                                 vsn => maps:get(vsn, Old, 0) + 1}, BpOpts),
            St1 = St0#st{bps = (St0#st.bps)#{Key => Bp}},
            St2 = ensure_module(M, St1),
            St3 = resolve_module(M, St2, false),
            Us = erlang:monotonic_time(microsecond) - T0,
            View = bp_view(Key, maps:get(Key, St3#st.bps)),
            Instr = case maps:find(M, St3#st.mods) of
                        {ok, #{us := I}} -> I;
                        error -> #{}
                    end,
            {{ok, View#{set_us => Us, instrument_us => Instr}}, arm_tick(St3)}
    end.

clear_bp(M, Line, St0) ->
    Key = {M, Line},
    case maps:take(Key, St0#st.bps) of
        error ->
            {{ok, #{cleared => false}}, St0};
        {Bp, Bps} ->
            St1 = St0#st{bps = Bps},
            ok = sync_line(M, maps:get(line, Bp, undefined), St1),
            Now = erlang:monotonic_time(millisecond),
            Linger = ?LINGER(St1),
            Kept = case module_in_use(M, St1) of
                       true ->
                           in_use;
                       false ->
                           case maps:find(M, St1#st.step_mods) of
                               {ok, Used} when Now - Used < Linger -> linger;
                               _ -> false
                           end
                   end,
            case Kept of
                false ->
                    {Restored, St2} = release_module(M, St1),
                    {{ok, #{cleared => true, restored => Restored}}, St2};
                _ ->
                    %% A paused process is in its code or a step uses it (or did recently):
                    %% restored once nothing has used it for the linger (linger/1, ADR 0561).
                    StepMods = maps:put(M, Now, St1#st.step_mods),
                    {{ok, #{cleared => true, restored => false, kept => Kept}},
                     arm_tick(St1#st{step_mods = StepMods})}
            end
    end.

%% A resolved line stays enabled while some breakpoint resolves to it, or a step or a
%% follow holds a reference to it (temporary lines, ADR 0560).
sync_line(_M, undefined, _St) -> ok;
sync_line(M, L, St) ->
    Want = is_map_key({M, L}, St#st.temp) orelse
        lists:any(fun({{Mx, _}, #{line := Lx, status := S}}) ->
                          Mx =:= M andalso Lx =:= L andalso (S =:= verified orelse S =:= moved)
                  end, maps:to_list(St#st.bps)),
    case maps:is_key(M, St#st.mods) of
        true -> _ = ?TRY(erl_debugger:breakpoint(M, L, Want)), ok;
        false -> ok
    end.

%% Instrument M unless it already is (and is still the loaded code).
ensure_module(M, St) ->
    case maps:find(M, St#st.mods) of
        {ok, Info} ->
            case iridis_dbg_compile:is_current(Info) of
                true -> St#st{pending = cancel_restore(M, St#st.pending)};
                false -> instrument(M, St#st{mods = maps:remove(M, St#st.mods),
                                             tables = maps:remove(M, St#st.tables)})
            end;
        error ->
            case maps:find(M, St#st.pending) of
                {ok, #{op := instrument}} -> St;
                _ -> instrument(M, St)
            end
    end.

cancel_restore(M, Pending) ->
    case maps:find(M, Pending) of
        {ok, #{op := restore}} -> maps:remove(M, Pending);
        _ -> Pending
    end.

instrument(M, St0) ->
    {Result, St} = compile_loaded(M, St0),
    case Result of
        {ok, Info} ->
            Table = iridis_dbg_table:build(M, maps:get(bin, Info)),
            St#st{mods = (St#st.mods)#{M => Info}, tables = (St#st.tables)#{M => Table},
                  pending = maps:remove(M, St#st.pending), waiting = maps:remove(M, St#st.waiting)};
        {pending, Pids} ->
            Since = case maps:find(M, St#st.pending) of
                        {ok, #{since := S}} -> S;
                        error -> erlang:system_time(millisecond)
                    end,
            New = not is_map_key(M, St#st.pending),
            _ = New andalso event(instrument_pending,
                                  #{module => M, op => instrument, pids => Pids}, St),
            St#st{pending = (St#st.pending)#{M => #{op => instrument, pids => Pids, since => Since}}};
        {error, Reason} ->
            St#st{waiting = (St#st.waiting)#{M => Reason}}
    end.

%% iridis_dbg_compile:instrument/2, once M is loaded (first_load/2).
compile_loaded(M, St0) ->
    case first_load(M, St0) of
        {ok, St} -> {iridis_dbg_compile:instrument(M, [beam_debug_stack]), St};
        {Error, St} -> {Error, St}
    end.

%% The first load of a module that is not loaded yet (ADR 1370). The code server lets one
%% process load a module at a time and makes every other load of it wait; the loading
%% process may be a test the agent holds, suspended between the code server's answer and
%% its `load_ok`, so a load in the agent would wait for good (and with it every request,
%% the continue that would end the hold included). So the load runs in a process of its
%% own. While it waits, held tests in the middle of a load are let go (they are held again
%% after this message, once their load is done); after ?LOAD_WAIT_MS the agent stops
%% waiting (`not_loaded`: the tick tries again, waiting ?LOAD_RETRY_MS for the same loader).
first_load(M, St) ->
    case erlang:module_loaded(M) of
        true ->
            {ok, St#st{loads = maps:remove(M, St#st.loads)}};
        false ->
            Now = erlang:monotonic_time(millisecond),
            {Loader, Wait} =
                case maps:find(M, St#st.loads) of
                    {ok, {Pid, _} = L} ->
                        case is_process_alive(Pid) of
                            true -> {L, ?LOAD_RETRY_MS};
                            false -> {loader(M), ?LOAD_WAIT_MS}
                        end;
                    error ->
                        {loader(M), ?LOAD_WAIT_MS}
                end,
            await_load(M, Loader, Now + Wait, Wait =:= ?LOAD_WAIT_MS,
                       St#st{loads = maps:remove(M, St#st.loads)})
    end.

loader(M) ->
    spawn_monitor(fun() -> exit({iridis_dbg_loaded, ?TRY(code:ensure_loaded(M))}) end).

await_load(M, {Pid, Mon} = Loader, Until, First, St) ->
    receive
        {'DOWN', Mon, process, Pid, {iridis_dbg_loaded, {module, M}}} ->
            {ok, St};
        {'DOWN', Mon, process, Pid, _} ->
            {{error, not_loaded}, St}
    after ?LOAD_POLL_MS ->
            St1 = let_loading_tests_go(St),
            case erlang:monotonic_time(millisecond) >= Until of
                true ->
                    _ = First andalso
                        log(notice, "Iridis debugger: ~ts is still loading after ~b ms; its "
                            "breakpoints arm once it is loaded.", [name(M), ?LOAD_WAIT_MS]),
                    {{error, not_loaded}, St1#st{loads = (St1#st.loads)#{M => Loader}}};
                false ->
                    await_load(M, Loader, Until, First, St1)
            end
    end.

%% Held tests in the middle of a code load (the code server's client functions, or the
%% error handler's load of an undefined function's module) run again; the next hold_tests/1
%% chooses them again.
let_loading_tests_go(St) ->
    H = hold(),
    case [T || T := _ <- H#hold.held, loading(T)] of
        [] ->
            St;
        Go ->
            %% Recorded at once, outside #st (ADR 1412): if this message raises later, the
            %% re-sync still comes after it.
            _ = [unhold_pid(T) || T <- Go],
            H1 = hold(),
            put_hold(H1#hold{for = resync,
                             steps = maps:merge(H1#hold.steps,
                                                maps:with(Go, #{T => {look, none} || T := _ <- H1#hold.steps}))}),
            ok = fault(after_let_go),
            St
    end.

loading(Pid) ->
    case ?TRY(erlang:process_info(Pid, current_stacktrace)) of
        {current_stacktrace, Stack} ->
            lists:any(fun({Mod, _, _, _}) ->
                              Mod =:= code orelse Mod =:= code_server orelse Mod =:= error_handler;
                         (_) ->
                              false
                      end, Stack);
        _ ->
            false
    end.

%% M was just recompiled by Elixir in this VM (the Phoenix code reloader, IEx's
%% `recompile`; DBG-09, ADR 0914): instrument the new code from its bytes and load it
%% before anything runs it (Mix would load the new `.beam` lazily, at the first call), then
%% re-resolve M's breakpoints (each gets a BREAKPOINT_RESOLVED).
reloaded(M, Bin, St0) ->
    case lists:member(M, St0#st.reload) andalso not unchanged(M, Bin, St0) of
        false ->
            St0;
        true ->
            Hint = case maps:find(M, St0#st.mods) of
                       {ok, #{file := F}} when is_list(F) -> F;
                       _ ->
                           case code:where_is_file(atom_to_list(M) ++ ".beam") of
                               F when is_list(F) -> F;
                               _ -> ""
                           end
                   end,
            St = St0#st{mods = maps:remove(M, St0#st.mods), tables = maps:remove(M, St0#st.tables),
                        envs = maps:filter(fun({Mx, _}, _) -> Mx =/= M end, St0#st.envs)},
            St1 = case iridis_dbg_compile:instrument_bin(M, Bin, Hint, [beam_debug_stack]) of
                      {ok, Info} ->
                          Table = iridis_dbg_table:build(M, maps:get(bin, Info)),
                          St#st{mods = (St#st.mods)#{M => Info},
                                tables = (St#st.tables)#{M => Table},
                                pending = maps:remove(M, St#st.pending),
                                waiting = maps:remove(M, St#st.waiting)};
                      {pending, _} ->
                          %% Our old copy still runs somewhere (a paused process): the tick
                          %% instruments the module once it is free.
                          instrument(M, St);
                      {error, Reason} ->
                          St#st{waiting = (St#st.waiting)#{M => Reason}}
                  end,
            resolve_module(M, St1, true, true)
    end.

%% Bin is the code M is instrumented from and our copy is still loaded (a test module that
%% DBG-08's capture armed a moment ago, in the same compile): nothing to redo.
unchanged(M, Bin, St) ->
    case maps:find(M, St#st.mods) of
        {ok, #{disk_md5 := Disk} = Info} ->
            Md5 = try beam_lib:md5(Bin) of
                      {ok, {_, X}} -> X;
                      _ -> undefined
                  catch
                      _:_ -> undefined
                  end,
            Md5 =:= Disk andalso iridis_dbg_compile:is_current(Info);
        error ->
            false
    end.

%% The compiler tracer watches the modules that hold a breakpoint (installed while there is
%% one).
sync_reload(St) ->
    Want = lists:usort([M || {M, _} <- maps:keys(St#st.bps)]),
    case Want =:= St#st.reload of
        true ->
            St;
        false ->
            ok = iridis_dbg_capture:reload_watch(Want),
            St#st{reload = Want}
    end.

%% Resolve every breakpoint of M against its current state; enable resolved lines. With
%% Notify, a BREAKPOINT_RESOLVED event goes out for each breakpoint whose view changed (or
%% all of them when Force).
resolve_module(M, St, Notify) ->
    resolve_module(M, St, Notify, false).

resolve_module(M, St0, Notify, Force) ->
    Keys = [K || {Mx, _} = K <- maps:keys(St0#st.bps), Mx =:= M],
    ByFun = case maps:is_key(M, St0#st.mods) of
                true ->
                    case ?TRY(erl_debugger:breakpoints(M)) of
                        {ok, B} -> B;
                        _ -> #{}
                    end;
                false -> none
            end,
    Analysis = case maps:find(M, St0#st.mods) of
                   {ok, #{analysis := A}} -> A;
                   error -> #{}
               end,
    lists:foldl(
      fun({_, Line} = Key, St) ->
              Old = maps:get(Key, St#st.bps),
              New = resolve_one(M, Line, Old, ByFun, Analysis, St),
              St1 = St#st{bps = (St#st.bps)#{Key := New}},
              %% Old line off first (unless shared), then the new one on.
              ok = sync_line(M, maps:get(line, Old, undefined), St1),
              ok = sync_line(M, maps:get(line, New, undefined), St1),
              Changed = Force orelse maps:without([hits], Old) =/= maps:without([hits], New),
              _ = Notify andalso Changed andalso
                  event(breakpoint_resolved, bp_view(Key, New), St1),
              St1
      end, resync_temp(M, St0), Keys).

%% Temporary lines of M on again (M was instrumented anew: its lines start disabled).
resync_temp(M, St) ->
    _ = [sync_line(M, L, St) || {Mx, L} := _ <- St#st.temp, Mx =:= M],
    St.

resolve_one(M, Line, Bp, ByFun, Analysis, St) ->
    case ByFun of
        none ->
            case maps:find(M, St#st.pending) of
                {ok, #{op := instrument}} ->
                    Bp#{status => pending, line => undefined, functions => [],
                        reason => old_code_in_use};
                _ ->
                    Bp#{status => unverified, line => undefined, functions => [],
                        reason => maps:get(M, St#st.waiting, not_loaded)}
            end;
        _ ->
            case iridis_dbg_table:resolve(Line, ByFun, Analysis) of
                {S, L, Fs} -> Bp#{status => S, line => L, functions => Fs, reason => undefined,
                                  generated => iridis_dbg_table:generated_by(Fs, Analysis)};
                {unverified, Why} -> Bp#{status => unverified, line => undefined,
                                         functions => [], reason => Why,
                                         generated => undefined}
            end
    end.

%% No breakpoint left in M: back to the disk code (zero cost again).
release_module(M, St0) ->
    release_module(M, none, St0).

%% Prev: the pending restore this retries (from the tick), whose event was already sent:
%% the same processes in the way send no new one.
release_module(M, Prev, St0) ->
    St = St0#st{step_mods = maps:remove(M, St0#st.step_mods)},
    Pending = maps:remove(M, St#st.pending),
    Waiting = maps:remove(M, St#st.waiting),
    case maps:find(M, St#st.mods) of
        error ->
            {false, St#st{pending = Pending, waiting = Waiting}};
        {ok, Info} ->
            case iridis_dbg_compile:restore(Info) of
                ok ->
                    {true, St#st{mods = maps:remove(M, St#st.mods),
                                 tables = maps:remove(M, St#st.tables),
                                 pending = Pending, waiting = Waiting}};
                {pending, Pids} ->
                    Since = case Prev of
                                #{pids := Pids, since := S} -> S;
                                _ ->
                                    event(instrument_pending,
                                          #{module => M, op => restore, pids => Pids}, St),
                                    erlang:system_time(millisecond)
                            end,
                    Tried = erlang:monotonic_time(millisecond),
                    {pending, arm_tick(St#st{pending = Pending#{M => #{op => restore, pids => Pids,
                                                                     since => Since,
                                                                     tried => Tried}},
                                             waiting = Waiting})};
                {error, _} ->
                    {false, St#st{mods = maps:remove(M, St#st.mods),
                                  tables = maps:remove(M, St#st.tables),
                                  pending = Pending, waiting = Waiting}}
            end
    end.

%% Once a second while there is something to watch (and on MODULES_CHANGED): retry pending
%% loads and waiting modules, re-instrument breakpoint modules that someone reloaded, and
%% restore modules steps no longer use.
tick(all, St0) ->
    tick_1(all, linger(expire_follows(St0)));
tick(Which, St0) ->
    tick_1(Which, St0).

tick_1(Which, St0) ->
    In = fun(M) -> Which =:= all orelse lists:member(M, Which) end,
    Now = erlang:monotonic_time(millisecond),
    St1 = maps:fold(
            fun(M, #{op := restore} = Prev, St) when is_map_key(M, St#st.mods) ->
                    case In(M) andalso restore_due(maps:get(M, St#st.mods), Prev, Now) of
                        false -> St;
                        true ->
                            {_, S} = release_module(M, Prev, St#st{pending = maps:remove(M, St#st.pending)}),
                            S
                    end;
               (M, #{op := instrument}, St) ->
                    case In(M) of
                        false -> St;
                        true ->
                            S = instrument(M, St),
                            case maps:is_key(M, S#st.mods) of
                                true -> resolve_module(M, S, true, true);
                                false -> S
                            end
                    end;
               (M, _, St) ->
                    St#st{pending = maps:remove(M, St#st.pending)}
            end, St0, St0#st.pending),
    St2 = maps:fold(
            fun(M, _Reason, St) ->
                    case In(M) of
                        false -> St;
                        true ->
                            S = instrument(M, St#st{waiting = maps:remove(M, St#st.waiting)}),
                            resolve_module(M, S, true)
                    end
            end, St1, St1#st.waiting),
    maps:fold(
      fun(M, Info, St) ->
              case In(M) andalso not is_map_key(M, St#st.pending)
                   andalso not iridis_dbg_compile:is_current(Info) of
                  false -> St;
                  true ->
                      %% Reloaded by the Phoenix code reloader or a recompile: our code is
                      %% gone, and so are its breakpoints. Instrument the new code.
                      S = instrument(M, St#st{mods = maps:remove(M, St#st.mods),
                                              tables = maps:remove(M, St#st.tables)}),
                      resolve_module(M, S, true, true)
              end
      end, St2, St2#st.mods).

arm_tick(#st{tick = undefined} = St) ->
    case map_size(St#st.mods) + map_size(St#st.pending) + map_size(St#st.waiting)
        + map_size(St#st.follows) + held_count() of
        0 -> St;
        _ -> St#st{tick = erlang:start_timer(?TICK_MS, self(), tick)}
    end;
arm_tick(St) ->
    St.

%% Test-only fault injection (ADR 1312): the persistent term `{iridis_dbg, fault}`, a list
%% of points, makes those points raise, so a test can show the agent survives a failing
%% tick. Never set outside tests; one persistent_term read a second.
fault(Point) ->
    case lists:member(Point, persistent_term:get({iridis_dbg, fault}, [])) of
        true -> error({iridis_dbg_fault, Point});
        false -> ok
    end.

%% ---------------------------------------------------------------------------------------
%% Test processes wait while something is paused (debug test runs, ADRs 1313, 1340, 1371,
%% 1410-1412)
%%
%% A test that waits for a message (`assert_receive`, `refute_receive`, a written timeout,
%% `GenServer.call`'s 5 s) from a process paused at a breakpoint would time out while the
%% user looks around. While some process is paused, or a step started from a pause less
%% than ?STEP_HOLD_MS ago, the agent suspends the run's test processes (ExUnit's table of
%% them; the test's and setup_all's) other than that process and the paused ones; their
%% `receive ... after` timers do not run while they are suspended. A held test in the
%% middle of a code load is let go while the agent waits for a load (first_load/2, ADR
%% 1370). They are resumed when nothing holds them, and at detach once the paused
%% processes are; if the agent dies, the VM undoes its suspends. Outside a debug test run
%% the table does not exist.
%%
%% A stepping test next to another stop keeps this rule (ADR 1410): it is suspended only
%% while it is blocked in a `receive` (not while it runs its own lines, sleeps, or has not
%% left the breakpoint yet), so its timer runs only while it runs.
%%   - Looked at every ?STEP_LOOK_MS (that process alone), it is suspended once it was seen
%%     blocked in the same place, without having run, at two looks in a row (calls that are
%%     answered sooner are never held), and the suspend is checked: the next answer about
%%     a process comes after the suspend took effect, so a process that ran or got a
%%     message in between is let go at once.
%%   - Held, it is let go as soon as a look finds a message reached it (a suspended process
%%     gets no scheduling and no trace events, so a look is the only way to know). Let go,
%%     a scheduling trace (`running`, a session of its own) watches it until it blocks: if
%%     it blocks again without having taken a message (a message its `receive` ignores) it
%%     is suspended again at once, so a stray message costs its timer the few microseconds
%%     it takes to look at it.
%%
%% The hold's state is in the process dictionary, not in #st (ADR 1412): handle/2 drops a
%% message's #st when the message raises, and a suspend or resume made before the raise
%% must not be forgotten with it. Every suspend and resume of a test goes through
%% hold_pid/1 and unhold_pid/1, which record it at once.

%% Whether this VM runs ExUnit tests whose processes the agent can hold (the formatter asks:
%% without it, it raises `assert_receive`'s default wait instead, ADR 0985).
-spec holds_tests() -> boolean().
holds_tests() ->
    ets:whereis(?EXUNIT_TAB) =/= undefined.

hold() ->
    case get(?HOLD_KEY) of
        #hold{} = H -> H;
        _ -> #hold{}
    end.

put_hold(H) ->
    _ = put(?HOLD_KEY, H),
    ok.

held_count() ->
    map_size((hold())#hold.held).

%% Suspends T once (asynchronous: the agent never waits on it) and records it.
hold_pid(T) ->
    H = hold(),
    case is_map_key(T, H#hold.held) of
        true ->
            true;
        false ->
            case ?TRY(erlang:suspend_process(T, [asynchronous])) of
                true -> put_hold(H#hold{held = (H#hold.held)#{T => true}}), true;
                _ -> false
            end
    end.

unhold_pid(T) ->
    H = hold(),
    case maps:take(T, H#hold.held) of
        {_, Held} ->
            put_hold(H#hold{held = Held}),
            _ = ?TRY(erlang:resume_process(T)),
            ok;
        error ->
            ok
    end.

%% After every message, outside handle/2's try: re-chosen only when the number of paused or
%% stepping processes changed, or a re-sync is due (each tick while something is held or
%% paused, when a step's hold runs out, after a held test was let go), so a burst of hits
%% costs a map_size each.
hold_tests(St) ->
    H = hold(),
    case {map_size(St#st.paused), map_size(St#st.steps)} of
        Key when Key =:= H#hold.for ->
            St;
        {0, 0} = Key when map_size(H#hold.held) =:= 0, map_size(H#hold.steps) =:= 0 ->
            put_hold(H#hold{for = Key}),
            St;
        _ ->
            sync_hold(St)
    end.

%% A re-sync is due at the next hold_tests/1.
resync_hold(#st{paused = P, steps = S} = St) ->
    H = hold(),
    _ = map_size(P) + map_size(S) + map_size(H#hold.held) > 0
        andalso put_hold(H#hold{for = resync}),
    St.

%% Who holds the tests: every paused process, and every process whose step started from a
%% pause less than ?STEP_HOLD_MS ago (ADR 1340). A test process is held when some *other*
%% process holds the tests, so a step alone never holds the stepping test itself. A
%% stepping test next to another holder is held only while it is blocked (step_look/2).
sync_hold(St) ->
    Now = erlang:monotonic_time(millisecond),
    Fresh = [P || P := #{hold_until := U} <- St#st.steps, U > Now],
    Holders = maps:keys(St#st.paused) ++ Fresh,
    {Want, Stepping} =
        case Holders of
            [] -> {#{}, #{}};
            _ -> wanted(test_pids(), Holders, St)
        end,
    Was = (hold())#hold.steps,
    _ = [unwatch(T) || T := {watch, _} <- Was, not is_map_key(T, Stepping)],
    Steps = maps:merge(#{T => {look, none} || T := _ <- Stepping}, maps:with(maps:keys(Stepping), Was)),
    put_hold((hold())#hold{steps = Steps}),
    Keep = maps:merge(Want, #{T => true || T := {held, _, _} <- Steps}),
    _ = [unhold_pid(T) || T := _ <- (hold())#hold.held, not is_map_key(T, Keep)],
    _ = [hold_pid(T) || T := _ <- Want],
    %% With nothing paused, the tests are held for the steps in flight only: choose again
    %% when the first of those holds runs out.
    Until = case map_size(St#st.paused) =:= 0 andalso held_count() > 0 andalso Fresh =/= [] of
                true -> lists:min([maps:get(hold_until, maps:get(P, St#st.steps)) || P <- Fresh]);
                false -> undefined
            end,
    put_hold((hold())#hold{for = {map_size(St#st.paused), map_size(St#st.steps)}, until = Until}),
    ok = arm_hold_timer(Now),
    arm_tick(St).

%% The test processes to hold whatever they do, and the stepping ones next to another
%% holder (held only while blocked).
wanted(Tests, Holders, St) ->
    lists:foldl(
      fun(T, {Want, Stepping} = Acc) ->
              case is_map_key(T, St#st.paused) orelse Holders =:= [T] of
                  true -> Acc;
                  false when is_map_key(T, St#st.steps) -> {Want, Stepping#{T => true}};
                  false -> {Want#{T => true}, Stepping}
              end
      end, {#{}, #{}}, Tests).

%% One timer: the next look at the stepping tests, or when a step's hold runs out.
arm_hold_timer(Now) ->
    H = hold(),
    Ats = [U || U <- [H#hold.until], U =/= undefined]
        ++ [Now + ?STEP_LOOK_MS || map_size(H#hold.steps) > 0],
    case Ats of
        [] ->
            ok;
        _ ->
            Next = lists:min(Ats),
            case H#hold.timer of
                {_, At} when At =< Next ->
                    ok;
                Old ->
                    _ = case Old of
                            {Ref, _} -> erlang:cancel_timer(Ref);
                            undefined -> ok
                        end,
                    Ref1 = erlang:start_timer(max(0, Next - Now), self(), hold),
                    put_hold(H#hold{timer = {Ref1, Next}})
            end
    end.

hold_timeout(Ref) ->
    H = hold(),
    case H#hold.timer of
        {Ref, _} ->
            Now = erlang:monotonic_time(millisecond),
            Due = H#hold.until =/= undefined andalso H#hold.until =< Now,
            put_hold(H#hold{timer = undefined,
                            until = case Due of true -> undefined; false -> H#hold.until end,
                            for = case Due of true -> resync; false -> H#hold.for end}),
            _ = [step_state(T, step_look(T, S)) || T := S <- H#hold.steps],
            arm_hold_timer(Now);
        _ ->
            ok
    end.

%% A scheduling event of a stepping test that was let go: it may be blocked again.
hold_event(T, out) ->
    case maps:find(T, (hold())#hold.steps) of
        {ok, {watch, Q}} -> step_state(T, after_watch(T, Q, event));
        _ -> ok
    end;
hold_event(_T, _) ->
    ok.

step_state(T, S) ->
    H = hold(),
    case is_map_key(T, H#hold.steps) of
        true -> put_hold(H#hold{steps = (H#hold.steps)#{T := S}});
        false -> ok
    end.

%% A look at a stepping test next to another holder.
step_look(T, {look, Seen}) ->
    case {blocked(T), Seen} of
        {{F, Q, R}, {F, Q, R0}} when R - R0 =< ?LOOK_REDS -> try_hold(T, F, Q, R);
        {{_, _, _} = Now, _} -> {look, Now};
        {false, _} -> {look, none}
    end;
step_look(T, {held, Q, _} = S) ->
    %% Suspended, it runs nothing: only a message changes what it would do.
    case ?TRY(erlang:process_info(T, message_queue_len)) of
        {message_queue_len, Q} -> S;
        {message_queue_len, Q2} -> let_go(T, Q2);
        _ -> S
    end;
step_look(T, {watch, Q}) ->
    after_watch(T, Q, look).

%% Blocked in a `receive` that is not a sleep, and not at the breakpoint it was resumed
%% from: {Function, QueueLength, Reductions}. The status is asked alone, which the VM
%% answers from the process's own state; asked with the queue length, the process answers
%% itself, and then reads `running` while it does (measured on OTP 29.2).
blocked(T) ->
    case ?TRY(erlang:process_info(T, status)) of
        {status, waiting} ->
            case ?TRY(erlang:process_info(T, [current_function, message_queue_len, reductions])) of
                [{current_function, F}, {message_queue_len, Q}, {reductions, R}]
                  when F =/= {erts_internal, breakpoint, 4}, F =/= {timer, sleep, 1},
                       F =/= {'Elixir.Process', sleep, 1} ->
                    {F, Q, R};
                _ ->
                    false
            end;
        _ ->
            false
    end.

%% Suspends a stepping test seen blocked with {F, Q, R}. The answer about it that follows
%% the suspend reflects it suspended (one process's signals to another arrive in order):
%% the same place and queue, and no reductions but the suspend's and the look's, say it
%% was suspended in the wait it was seen in; else it ran or got a message in between, and
%% is let go.
try_hold(T, F, Q, R) ->
    case hold_pid(T) of
        true ->
            case ?TRY(erlang:process_info(T, [current_function, message_queue_len, reductions])) of
                [{current_function, F}, {message_queue_len, Q}, {reductions, R2}] when R2 - R =< ?LOOK_REDS ->
                    {held, Q, R2};
                [_, {message_queue_len, Q2}, _] ->
                    let_go(T, Q2);
                _ ->
                    {held, Q, R}
            end;
        false ->
            {look, none}
    end.

%% A message reached a held stepping test: it runs, watched until it blocks again.
let_go(T, Q) ->
    ok = watch(T),
    ok = unhold_pid(T),
    {watch, Q}.

%% Let go with Q messages, T was scheduled out (`event`) or a look came first. The trace
%% goes off first: asking a traced process for its queue schedules it, which is another
%% event (measured: 8,298 events in 20 ms). Blocked again without having taken a message,
%% it waits as before and is held again at once; blocked after it took one, it is a new
%% wait (held after two looks). Not blocked at an event (preempted, or busy with signals),
%% it is watched again until the next look; not blocked at a look, it runs its own code.
after_watch(T, Q, Why) ->
    ok = unwatch(T),
    case blocked(T) of
        {F, Q2, R} when Q2 >= Q -> try_hold(T, F, Q2, R);
        {_, _, _} = Now -> {look, Now};
        false when Why =:= event -> ok = watch(T), {watch, Q};
        false -> {look, none}
    end.

%% Without a session (none could be made), the next look takes the event's place.
watch(T) ->
    H = hold(),
    S = case H#hold.session of
            undefined ->
                case ?TRY(trace:session_create(?HOLD_KEY, self(), [])) of
                    '$iridis_dbg_error' ->
                        undefined;
                    New ->
                        put_hold(H#hold{session = New}),
                        New
                end;
            S0 ->
                S0
        end,
    _ = S =/= undefined andalso ?TRY(trace:process(S, T, true, [running])),
    ok.

unwatch(T) ->
    case (hold())#hold.session of
        undefined -> ok;
        S -> _ = ?TRY(trace:process(S, T, false, [running])), ok
    end.

%% Detach: every held test runs again, nothing is watched.
release_tests() ->
    H = hold(),
    _ = [unwatch(T) || T := {watch, _} <- H#hold.steps],
    _ = [unhold_pid(T) || T := _ <- H#hold.held],
    _ = case H#hold.session of
            undefined -> ok;
            S -> ?TRY(trace:session_destroy(S))
        end,
    _ = case H#hold.timer of
            {Ref, _} -> erlang:cancel_timer(Ref);
            undefined -> ok
        end,
    _ = erase(?HOLD_KEY),
    ok.

test_pids() ->
    case ets:whereis(?EXUNIT_TAB) of
        undefined ->
            [];
        _ ->
            Self = self(),
            case ?TRY(ets:select(?EXUNIT_TAB, [{{'$1', '_', '_'}, [{is_pid, '$1'}], ['$1']}])) of
                Pids when is_list(Pids) -> [P || P <- Pids, node(P) =:= node(), P =/= Self];
                _ -> []
            end
    end.

%% ---------------------------------------------------------------------------------------
%% Hits and stops

hit(Pid, {M, _, _} = MFA, Line, T, St0) ->
    St = St0#st{hits = St0#st.hits + 1},
    case is_reader(Pid, St) orelse maps:is_key(Pid, St#st.paused) of
        true ->
            resume_quiet(Pid, St),
            St;
        false when Line >= ?RAISE_OFF ->
            raise_hit(Pid, Line, T, St);
        false ->
            case matching_bp(Pid, M, Line, St) of
                {ok, Key} ->
                    case maps:get(Key, St#st.bps) of
                        #{condition := _} = Bp -> consider(Pid, MFA, Line, T, Key, Bp, St);
                        #{log := _} = Bp -> consider(Pid, MFA, Line, T, Key, Bp, St);
                        #{hit_count := _} -> counted(Pid, MFA, Line, T, Key, none, St);
                        _ ->
                            %% A breakpoint on the way ends a step there.
                            pause(Pid, MFA, Line, T, {breakpoint, Key}, end_step(Pid, St))
                    end;
                none ->
                    continue_hit(Pid, MFA, Line, T, St)
            end
    end.

%% A hit that no breakpoint stops: a step's line, a followed line, or nothing (resumed).
continue_hit(Pid, MFA, Line, T, St) ->
    case maps:find(Pid, St#st.steps) of
        {ok, Step} -> step_hit(Pid, Step, MFA, Line, T, St);
        error -> follow_hit(Pid, MFA, Line, T, St)
    end.

filtered(Pid, St) ->
    resume_quiet(Pid, St),
    St#st{filtered = St#st.filtered + 1}.

%% The agent's own helpers (readers, deciders, evaluators, value readers) never stop at a
%% breakpoint: code an evaluation calls runs through.
is_reader(Pid, St) ->
    maps:is_key(Pid, St#st.readers) orelse maps:is_key(Pid, St#st.deciders)
        orelse maps:is_key(Pid, St#st.evals) orelse maps:is_key(Pid, St#st.aux).

matching_bp(Pid, M, Line, St) ->
    Cands = lists:sort([K || {{Mx, _} = K, #{line := L, status := S, scope := Sc}} <- maps:to_list(St#st.bps),
                             Mx =:= M, L =:= Line, S =:= verified orelse S =:= moved,
                             in_scope(Sc, Pid)]),
    case Cands of
        [K | _] -> {ok, K};
        [] -> none
    end.

in_scope(any, _) -> true;
in_scope(Pid, Pid) -> true;
in_scope({name, N}, Pid) ->
    case ?TRY(erlang:process_info(Pid, registered_name)) of
        {registered_name, A} -> atom_to_binary(A, utf8) =:= N;
        _ -> false
    end;
in_scope({message, _, _, _} = Sc, Pid) -> iridis_dbg_beam:in_scope(Sc, Pid);
in_scope(_, _) -> false.

%% A hit at a raise point (DBG-07, ADR 0602): pause at the raise site, or run on.
raise_hit(Pid, Line, T, St) ->
    case iridis_dbg_beam:raise_site(Pid, Line, St#st.tables, St#st.beam) of
        {ok, #{mfa := MFA, line := Site} = Info} ->
            pause(Pid, MFA, Site, T, {raise, Info}, end_step(Pid, St));
        skip ->
            resume_quiet(Pid, St),
            St
    end.

%% Why ::= {breakpoint, Key} | {breakpoint, Key, ConditionError} | {step, Kind, From, TStep}
%%      | {raise, Info}
pause(Pid, MFA, Line, T, {breakpoint, Key, Error}, St0) ->
    St = pause(Pid, MFA, Line, T, {breakpoint, Key}, St0),
    St#st{paused = maps:update_with(Pid, fun(P) -> P#{condition_error => Error} end, St#st.paused)};
pause(Pid, {M, _, _} = MFA, Line, T, Why, St0) ->
    Mon = erlang:monitor(process, Pid),
    {Key, Bps} = case Why of
                     {breakpoint, K} ->
                         {K, maps:update_with(K, fun(B) -> B#{hits => maps:get(hits, B, 0) + 1} end,
                                              St0#st.bps)};
                     _ ->
                         {{M, Line}, St0#st.bps}
                 end,
    St1 = St0#st{bps = Bps,
                 paused = (St0#st.paused)#{Pid => #{mfa => MFA, line => Line, t_hit => T,
                                                    mon => Mon, bp => Key, sent => false,
                                                    why => Why, mods => [M]}}},
    ok = iridis_dbg_beam:paused(Pid),
    spawn_reader(Pid, top, stop, St1).

spawn_reader(Pid, Which, Purpose, St) ->
    %% The reader then holds what it copied while the process stays paused (ADR 0570).
    Ctx = #{which => Which, tables => St#st.tables, hold => true,
            secret => maps:get(secret, St#st.opts, fun iridis_dbg_vars:is_secret/1),
            analyses => maps:map(fun(_, #{analysis := A}) -> A end, St#st.mods),
            sources => maps:map(fun(_, #{source := S}) -> S end, St#st.mods)},
    {R, Mon} = spawn_monitor(?MODULE, reader, [self(), Pid, Ctx]),
    Timer = erlang:start_timer(?READ_MS, self(), {reader, R}),
    St#st{readers = (St#st.readers)#{R => #{mon => Mon, pid => Pid, purpose => Purpose,
                                            raw => none, timer => Timer}}}.

-spec reader(pid(), pid(), map()) -> ok.
reader(Agent, Pid, Ctx) ->
    iridis_dbg_vars:read(Agent, Pid, Ctx).

reader_raw(R, Raw, St) ->
    case maps:find(R, St#st.readers) of
        {ok, Rd} ->
            %% Rendering runs user Inspect code: give it a short, separate deadline.
            erlang:cancel_timer(maps:get(timer, Rd)),
            Timer = erlang:start_timer(?RENDER_MS, self(), {reader, R}),
            St#st{readers = (St#st.readers)#{R := Rd#{raw := Raw, timer := Timer}}};
        error ->
            St
    end.

reader_done(R, Result, St) ->
    case maps:take(R, St#st.readers) of
        {#{mon := Mon, timer := Timer} = Rd, Readers} ->
            erlang:demonitor(Mon, [flush]),
            erlang:cancel_timer(Timer),
            deliver(Rd, Result, add_holder(R, Rd, Result, St#st{readers = Readers}));
        error ->
            St
    end.

reader_timeout(R, St) ->
    case maps:take(R, St#st.readers) of
        {#{mon := Mon, raw := Raw} = Rd, Readers} ->
            exit(R, kill),
            erlang:demonitor(Mon, [flush]),
            Result = case Raw of
                         none -> unreadable;
                         _ -> iridis_dbg_vars:finish(Raw, fun iridis_dbg_vars:fallback/1)
                     end,
            deliver(Rd, Result, St#st{readers = Readers});
        error ->
            St
    end.

deliver(#{purpose := {frames, ReplyTo, Tag}}, Result, St) ->
    case Result of
        #{frames := Fs} -> reply(ReplyTo, Tag, {ok, Result#{frames := iridis_dbg_beam:frames(Fs)}});
        _ -> reply(ReplyTo, Tag, {error, not_paused})
    end,
    St;
deliver(#{purpose := stop, pid := Pid}, Result, St) ->
    case maps:find(Pid, St#st.paused) of
        {ok, #{sent := false} = P} ->
            Frames = case Result of
                         #{frames := _} -> Result;
                         _ -> #{frames => [], omitted => 0, approximate => true}
                     end,
            Ev = (stop_view(Pid, P))#{frames => iridis_dbg_beam:frames(maps:get(frames, Frames)),
                                       frames_omitted => maps:get(omitted, Frames),
                                       approximate => maps:get(approximate, Frames),
                                       t_sent => os:system_time(nanosecond)},
            event(stopped, Ev, St),
            %% The modules on its stack stay instrumented while it is paused, so a step from
            %% here finds its lines even if their breakpoints are cleared meanwhile.
            Mods = lists:usort([Mx || #{mfa := {Mx, _, _}} <- maps:get(frames, Frames)]
                               ++ maps:get(mods, P, [])),
            St#st{paused = (St#st.paused)#{Pid := P#{sent := true, mods => Mods}}};
        _ ->
            St
    end.

%% A reader that rendered a paused process's frame keeps the copy for evaluations and value
%% pages of that frame (`top` and its number); one that is not needed is stopped.
add_holder(R, #{pid := Pid, purpose := Purpose}, Result, St) ->
    Vars = case Result of
               #{frames := Fs} -> [No || #{frame := No, vars := _} <- Fs];
               _ -> []
           end,
    case {maps:find(Pid, St#st.paused), Vars} of
        {{ok, P}, [No | _]} ->
            Keys = case Purpose of
                       stop -> [top, No];
                       _ -> [No]
                   end,
            Old = maps:get(holders, P, #{}),
            New = maps:merge(Old, maps:from_keys(Keys, R)),
            stop_holders(maps:values(Old) -- maps:values(New)),
            St#st{paused = (St#st.paused)#{Pid := P#{holders => New}}};
        _ ->
            R ! stop,
            St
    end.

holder(#{holders := H}, Which) ->
    maps:get(case Which of
                 {frame, N} -> N;
                 top -> top
             end, H, none);
holder(_, _) ->
    none.

stop_holders(Rs) ->
    [R ! stop || R <- lists:usort(Rs)],
    ok.

paused_view(Pid, #{mfa := MFA, line := Line, t_hit := T, bp := {M, Req}}) ->
    #{pid => Pid, mfa => MFA, line => Line, reason => breakpoint, t_hit => T,
      breakpoint => #{module => M, line => Req},
      registered_name => case ?TRY(erlang:process_info(Pid, registered_name)) of
                             {registered_name, N} -> N;
                             _ -> undefined
                         end,
      message_queue_len => case ?TRY(erlang:process_info(Pid, message_queue_len)) of
                               {message_queue_len, N} -> N;
                               _ -> 0
                           end,
      initial_call => initial_call(Pid)}.

%% What the process was started as: proc_lib's `'$initial_call'` (GenServer, Task, Agent:
%% the callback module) when set, else the VM's initial call; `undefined` once it is gone.
initial_call(Pid) ->
    case ?TRY(erlang:process_info(Pid, [{dictionary, '$initial_call'}, initial_call])) of
        [{{dictionary, '$initial_call'}, {M, F, A}}, _] when is_atom(M), is_atom(F) ->
            {M, F, A};
        [_, {initial_call, {M, F, A}}] when is_atom(M), is_atom(F) ->
            {M, F, A};
        _ ->
            undefined
    end.

%% A stop as the protocol shows it: a step's stop has `reason => step` and a `step` map
%% instead of a `breakpoint`.
stop_view(Pid, #{why := {step, Kind, From, TStep}} = P) ->
    V = maps:remove(breakpoint, paused_view(Pid, P)),
    V#{reason => step, step => #{kind => Kind, from => From, t_step => TStep}};
stop_view(Pid, #{why := {raise, Info}} = P) ->
    V = maps:remove(breakpoint, paused_view(Pid, P)),
    V#{reason => raise, raise => maps:remove(frame, Info)};
stop_view(Pid, #{condition_error := E} = P) ->
    (paused_view(Pid, P))#{condition_error => E};
stop_view(Pid, P) ->
    paused_view(Pid, P).

step_view(Pid, #{kind := Kind, t_step := T}) ->
    #{pid => Pid, kind => Kind, t_step => T}.

pending_view(M, #{op := Op, pids := Pids, since := S}) ->
    #{module => M, op => Op, pids => Pids, since_ms => S}.

bp_view({M, Req}, Bp) ->
    V0 = #{module => M, requested_line => Req,
           line => maps:get(line, Bp, undefined),
           status => maps:get(status, Bp, unresolved),
           reason => maps:get(reason, Bp, undefined),
           functions => maps:get(functions, Bp, []),
           scope => maps:get(scope, Bp, any),
           hits => maps:get(hits, Bp, 0)},
    %% The resolved line is only in code a macro generated (DBG-06, ADR 0876).
    V = case {maps:get(status, Bp, unresolved), maps:get(generated, Bp, undefined)} of
            {S, G} when is_map(G), (S =:= verified orelse S =:= moved) -> V0#{generated => G};
            _ -> V0
        end,
    %% Options (DBG-05) only when set: `condition` and `log` are the sources as given.
    lists:foldl(fun({K, Get}, Acc) ->
                        case maps:find(K, Bp) of
                            {ok, X} -> Acc#{K => Get(X)};
                            error -> Acc
                        end
                end, V, [{condition, fun source_of/1}, {log, fun source_of/1},
                         {hit_count, fun(H) -> H end}, {count, fun(C) -> C end},
                         {errors, fun(E) -> E end}, {last_error, fun(E) -> E end},
                         {logged, fun(L) -> L end}, {log_dropped, fun(L) -> L end}]).

source_of(#{source := S}) -> S;
source_of({error, S, _}) -> S;
source_of(S) -> S.

resume(Pid, Why, St) ->
    resume(Pid, Why, #{}, St).

resume(Pid, Why, Extra, St) ->
    case maps:take(Pid, St#st.paused) of
        {#{mon := Mon} = P, Paused} ->
            erlang:demonitor(Mon, [flush]),
            stop_holders(maps:values(maps:get(holders, P, #{}))),
            St#st.guard ! {resume, self(), Pid},
            ok = iridis_dbg_beam:resumed(Pid),
            event(resumed, Extra#{pid => Pid, reason => Why}, St),
            drop_results(Pid, St#st{paused = Paused});
        error ->
            St
    end.

resume_quiet(Pid, St) ->
    St#st.guard ! {resume, self(), Pid},
    ok.

down(MRef, Pid, Reason, St) ->
    case maps:find(Pid, St#st.paused) of
        {ok, #{mon := MRef} = P} ->
            stop_holders(maps:values(maps:get(holders, P, #{}))),
            St#st.guard ! {forget, self(), Pid},
            ok = iridis_dbg_beam:resumed(Pid),
            event(process_exited, #{pid => Pid, reason => Reason}, St),
            drop_results(Pid, St#st{paused = maps:remove(Pid, St#st.paused)});
        _ when is_map_key(Pid, St#st.deciders) ->
            decider_failed(Pid, iridis_dbg_eval:message(exit, Reason, []), St);
        _ when is_map_key(Pid, St#st.evals) ->
            evaluator_failed(Pid, {crashed, Reason}, St);
        _ when is_map_key(Pid, St#st.aux) ->
            aux_down(Pid, St);
        _ ->
            case {maps:find(Pid, St#st.readers), maps:find(Pid, St#st.steps)} of
                {{ok, #{mon := MRef}}, _} ->
                    %% The reader crashed: report what we have, never lose the stop.
                    reader_timeout(Pid, St);
                {_, {ok, #{mon := MRef}}} ->
                    %% It exited while stepping.
                    event(process_exited, #{pid => Pid, reason => Reason, stepping => true}, St),
                    end_step(Pid, St);
                _ ->
                    St
            end
    end.

%% ---------------------------------------------------------------------------------------
%% Steps (DBG-04; ADRs 0492, 0560-0563)
%%
%% A step resumes one paused process with temporary lines only it stops at:
%%   over   the current source function (its lifted funs included) and every instrumented
%%          caller frame's, at a depth =< the start depth;
%%   out    the same lines, at a depth < the start depth;
%%   into   the step over's caller lines (=< depth), plus at any depth: the current function
%%          and every call target of the line (instrumented on the way when it is project
%%          code or an opted-in package); funs handed to other processes and the
%%          `handle_call/3` of a GenServer the line calls are followed (follow_hit/5);
%%   run_to one line, at any depth.
%% A breakpoint hit on the way ends the step there. Lines are reference-counted across
%% steps and follows and stay enabled while a user breakpoint resolves to them.

step(Pid, Kind, St0) ->
    TStep = os:system_time(nanosecond),
    case iridis_dbg_step:stack(Pid, default) of
        {ok, Stack} ->
            {D0, _, _, User} = Frames = iridis_dbg_step:frames(Stack),
            case User of
                [{_, {M, F, A}, Line, _} | Callers] ->
                    {Family, FamilyFuns} = family(M, {F, A}),
                    CallerLines = lists:append([element(1, family(Mc, {Fc, Ac}))
                                                || {_, {Mc, Fc, Ac}, _, _} <- Callers,
                                                   is_map_key(Mc, St0#st.mods)]),
                    {Over, Into, Follow, Instrumented, St1} =
                        case Kind of
                            into ->
                                {Targets, TFollow, Ins, S} =
                                    into_targets(Pid, Frames, M, Line, St0),
                                {CallerLines, Family ++ Targets, FamilyFuns ++ TFollow, Ins, S};
                            _ ->
                                {Family ++ CallerLines, [], [], [], St0}
                        end,
                    Step = #{kind => Kind, depth => D0, over => set(Over), into => set(Into),
                             t_step => TStep},
                    St2 = start_follow(Pid, set(Follow), TStep, St1),
                    St3 = start_step(Pid, Step, St2),
                    {{ok, #{pid => Pid, kind => Kind, depth => D0,
                            lines => map_size(maps:merge(set(Over), set(Into))),
                            follow => length(lists:usort(Follow)),
                            instrumented => Instrumented}}, St3};
                [] ->
                    {{error, not_paused}, St0}
            end;
        error ->
            {{error, not_paused}, St0}
    end.

run_to(Pid, M, Line, St0) ->
    TStep = os:system_time(nanosecond),
    {St1, Why} = case maps:is_key(M, St0#st.mods) of
                     true -> {St0, undefined};
                     false -> step_instrument(M, St0)
                 end,
    Resolution = case maps:find(M, St1#st.mods) of
                     {ok, #{analysis := Analysis}} ->
                         case ?TRY(erl_debugger:breakpoints(M)) of
                             {ok, ByFun} -> iridis_dbg_table:resolve(Line, ByFun, Analysis);
                             _ -> {unverified, not_loaded}
                         end;
                     error ->
                         {unverified, case Why of
                                          undefined -> not_loaded;
                                          _ -> Why
                                      end}
                 end,
    case Resolution of
        {S, L, _} when S =:= verified; S =:= moved ->
            Step = #{kind => run_to, depth => 0, over => #{}, into => #{{M, L} => true},
                     t_step => TStep},
            {{ok, #{pid => Pid, kind => run_to, module => M, requested_line => Line,
                    line => L, status => S}}, start_step(Pid, Step, St1)};
        {unverified, Reason} ->
            %% Nothing to run to: the process stays paused.
            {{ok, #{pid => Pid, kind => run_to, module => M, requested_line => Line,
                    line => undefined, status => unverified, reason => Reason}}, St1}
    end.

set(Lines) ->
    maps:from_list([{K, true} || K <- Lines]).

%% The lines of the source function FA of M belongs to (its lifted funs included), as
%% {AllLines, FunLines} of {M, Line}.
family(M, FA) ->
    case ?TRY(erl_debugger:breakpoints(M)) of
        {ok, ByFun} when is_map(ByFun) ->
            {All, Funs} = iridis_dbg_table:family_lines(iridis_dbg_table:def_of(FA, ByFun), ByFun),
            {[{M, L} || L <- All], [{M, L} || L <- Funs]};
        _ ->
            {[], []}
    end.

%% What a step into the top frame's line may enter: {IntoLines, FollowLines, Instrumented,
%% St}. Static calls from the line's debug entry; a variable's fun from its value;
%% funs the forms name or pass on the line; the server of a GenServer call.
into_targets(Pid, Frames, M, Line, St0) ->
    {_, _, _, [{_, MFA, _, _} | _]} = Frames,
    Entry = case maps:find(M, St0#st.tables) of
                {ok, Table} ->
                    case iridis_dbg_step:top_entry(Frames, Table) of
                        {ok, E} -> E;
                        none -> #{}
                    end;
                error ->
                    #{}
            end,
    Vars = maps:get(vars, Entry, []),
    Value = fun(Name) ->
                    case lists:keyfind(Name, 1, Vars) of
                        {_, Src} -> iridis_dbg_step:var_value(Pid, Frames, Src);
                        false -> error
                    end
            end,
    FromFun = fun(V) ->
                      case iridis_dbg_step:fun_target(V) of
                          none -> [];
                          Target -> [{follow, Target}]
                      end
              end,
    Calls = lists:append(
              [case C of
                   {Mod, F, A} when is_atom(Mod), is_atom(F), is_integer(A) -> [{call, {Mod, F, A}}];
                   {F, A} when is_atom(F), is_integer(A) -> [{call, {M, F, A}}];
                   Name when is_binary(Name) ->
                       case Value(Name) of
                           {ok, V} -> FromFun(V);
                           error -> []
                       end;
                   _ -> []
               end || C <- maps:get(calls, Entry, [])]),
    Analysis = case maps:find(M, St0#st.mods) of
                   {ok, #{analysis := An}} -> An;
                   error -> #{}
               end,
    Refs = lists:append(
             [case R of
                  {local_fun, F, A} -> [{follow, {M, F, A}}];
                  {remote_fun, Mod, F, A} -> [{follow, {Mod, F, A}}];
                  {var, Name} ->
                      case Value(Name) of
                          {ok, V} -> FromFun(V);
                          error -> []
                      end;
                  {gen_call, Server} ->
                      S = case Server of
                              {atom, Name} -> {ok, Name};
                              {var, Name} -> Value(Name);
                              other -> error
                          end,
                      case S of
                          {ok, SV} ->
                              case iridis_dbg_step:server_module(SV, node()) of
                                  {ok, _SPid, Mod} -> [{server, {Mod, handle_call, 3}}];
                                  none -> []
                              end;
                          error -> []
                      end
              end || R <- iridis_dbg_table:refs_at(Analysis, Line)]),
    _ = MFA,
    lists:foldl(
      fun({How, {Mod, F, A}}, {Into, Follow, Ins, St}) ->
              {Ok, St1, New} = case maps:is_key(Mod, St#st.mods) of
                                   true ->
                                       {true, St, []};
                                   false ->
                                       %% allowed/3 reads M's .beam path: loaded first
                                       %% (first_load/2, ADR 1370).
                                       {Loaded, S0} = first_load(Mod, St),
                                       case Loaded =:= ok andalso
                                           iridis_dbg_step:allowed(Mod, S0#st.policy, S0#st.mods) of
                                           true ->
                                               {S1, _} = step_instrument(Mod, S0),
                                               {maps:is_key(Mod, S1#st.mods), S1, [Mod]};
                                           false ->
                                               {false, S0, []}
                                       end
                               end,
              case Ok of
                  false ->
                      {Into, Follow, Ins, St1};
                  true ->
                      Lines = target_lines(Mod, F, A),
                      Ins1 = [X || X <- New, maps:is_key(X, St1#st.mods)] ++ Ins,
                      case How of
                          call -> {Lines ++ Into, Follow, Ins1, St1};
                          follow -> {Lines ++ Into, Lines ++ Follow, Ins1, St1};
                          server -> {Into, Lines ++ Follow, Ins1, St1}
                      end
              end
      end, {[], [], [], St0}, lists:usort(Calls ++ Refs)).

%% The lines a call to M:F/A runs first: the function's family (`any` arity: every
%% function named F, a lifted fun whose arity includes its captured variables).
target_lines(M, F, any) ->
    case ?TRY(erl_debugger:breakpoints(M)) of
        {ok, ByFun} when is_map(ByFun) ->
            lists:append([element(1, family(M, FA)) || {Fx, _} = FA <- maps:keys(ByFun), Fx =:= F]);
        _ ->
            []
    end;
target_lines(M, F, A) ->
    element(1, family(M, {F, A})).

%% Instrument M for a step (no breakpoint of its own): a failure or a pending load means
%% the step does not enter it, and nothing waits or retries. Returns {St, Reason}.
step_instrument(M, St0) ->
    {Result, St} = compile_loaded(M, St0),
    case Result of
        {ok, Info} ->
            Table = iridis_dbg_table:build(M, maps:get(bin, Info)),
            Now = erlang:monotonic_time(millisecond),
            {arm_tick(St#st{mods = (St#st.mods)#{M => Info}, tables = (St#st.tables)#{M => Table},
                            step_mods = (St#st.step_mods)#{M => Now}}), undefined};
        {pending, _} ->
            {St, old_code_in_use};
        {error, Reason} ->
            {St, Reason}
    end.

start_step(Pid, #{over := Over, into := Into} = Step0, St0) ->
    Lines = maps:keys(maps:merge(Over, Into)),
    St1 = temp_add(Lines, St0),
    Mon = erlang:monitor(process, Pid),
    %% The tests stay held while this step runs, for at most ?STEP_HOLD_MS (ADR 1340).
    Step = Step0#{lines => Lines, mon => Mon,
                  hold_until => erlang:monotonic_time(millisecond) + ?STEP_HOLD_MS},
    St2 = St1#st{steps = (St1#st.steps)#{Pid => Step}},
    resume(Pid, step, #{step => maps:get(kind, Step)}, St2).

%% The step of Pid is over (it stopped, was cancelled, or the process exited).
end_step(Pid, St) ->
    case maps:take(Pid, St#st.steps) of
        {#{lines := Lines, mon := Mon}, Steps} ->
            erlang:demonitor(Mon, [flush]),
            temp_del(Lines, St#st{steps = Steps});
        error ->
            St
    end.

%% A stepping process hit a line: stop if it is one of its step's lines at the right depth.
step_hit(Pid, #{kind := Kind, depth := D0, into := Into, over := Over, t_step := TStep},
         {M, _, _} = MFA, Line, T, St) ->
    K = {M, Line},
    Stop = is_map_key(K, Into) orelse
        (is_map_key(K, Over) andalso
         case iridis_dbg_step:depth_of(Pid) of
             D when is_integer(D), Kind =:= out -> D < D0;
             D when is_integer(D) -> D =< D0;
             _ -> false
         end),
    case Stop of
        true -> pause(Pid, MFA, Line, T, {step, Kind, undefined, TStep}, end_step(Pid, St));
        false -> filtered(Pid, St)
    end.

%% A process that is not stepping hit a line no breakpoint stops it at: is it continuing a
%% step into (a GenServer handling the stepping process's call, an Agent running its fun,
%% a task it started)? One-shot: the first such process stops, with `step_continued`.
follow_hit(Pid, {M, _, _} = MFA, Line, T, St0) ->
    K = {M, Line},
    Now = erlang:monotonic_time(millisecond),
    Cands = lists:sort([From || From := #{lines := Ls, until := U} <- St0#st.follows,
                                U >= Now, is_map_key(K, Ls), From =/= Pid]),
    case [From || From <- Cands, iridis_dbg_step:works_for(Pid, From)] of
        [From | _] ->
            #{t_step := TStep} = maps:get(From, St0#st.follows),
            St1 = end_follow(From, St0),
            event(step_continued, #{pid => From, to => Pid, mfa => MFA, line => Line}, St1),
            pause(Pid, MFA, Line, T, {step, into, From, TStep}, St1);
        [] ->
            filtered(Pid, St0)
    end.

start_follow(_Pid, Lines, _TStep, St) when map_size(Lines) =:= 0 ->
    St;
start_follow(Pid, Lines, TStep, St0) ->
    St1 = end_follow(Pid, St0),
    Keys = maps:keys(Lines),
    St2 = temp_add(Keys, St1),
    Until = erlang:monotonic_time(millisecond) + ?FOLLOW_MS,
    arm_tick(St2#st{follows = (St2#st.follows)#{Pid => #{lines => Lines, until => Until,
                                                         t_step => TStep}}}).

end_follow(Pid, St) ->
    case maps:take(Pid, St#st.follows) of
        {#{lines := Lines}, Follows} -> temp_del(maps:keys(Lines), St#st{follows = Follows});
        error -> St
    end.

expire_follows(St) ->
    Now = erlang:monotonic_time(millisecond),
    lists:foldl(fun end_follow/2, St, [P || P := #{until := U} <- St#st.follows, U < Now]).

%% Reference counts of temporary lines; a line goes on with its first reference and off
%% with its last, unless a user breakpoint resolves to it (sync_line/3).
temp_add(Lines, St0) ->
    lists:foldl(fun({M, L} = K, St) ->
                        case maps:find(K, St#st.temp) of
                            {ok, N} ->
                                St#st{temp = (St#st.temp)#{K := N + 1}};
                            error ->
                                St1 = St#st{temp = (St#st.temp)#{K => 1}},
                                ok = sync_line(M, L, St1),
                                St1
                        end
                end, St0, Lines).

temp_del(Lines, St0) ->
    Now = erlang:monotonic_time(millisecond),
    lists:foldl(fun({M, L} = K, St) ->
                        StepMods = case maps:is_key(M, St#st.step_mods) of
                                       true -> (St#st.step_mods)#{M := Now};
                                       false -> St#st.step_mods
                                   end,
                        case maps:find(K, St#st.temp) of
                            {ok, 1} ->
                                St1 = St#st{temp = maps:remove(K, St#st.temp), step_mods = StepMods},
                                ok = sync_line(M, L, St1),
                                St1;
                            {ok, N} ->
                                St#st{temp = (St#st.temp)#{K := N - 1}, step_mods = StepMods};
                            error ->
                                St
                        end
                end, St0, Lines).

%% Does a breakpoint, a step or a paused process (a frame on its stack) still need M
%% instrumented?
module_in_use(M, St) ->
    lists:any(fun({Mx, _}) -> Mx =:= M end, maps:keys(St#st.bps))
        orelse lists:any(fun({Mx, _}) -> Mx =:= M end, maps:keys(St#st.temp))
        orelse lists:any(fun(#{mods := Ms}) -> lists:member(M, Ms);
                            (_) -> false
                         end, maps:values(St#st.paused)).

%% Modules steps instrumented and no longer use: restored after the linger (`linger_ms` of
%% the step options, ?STEP_LINGER_MS by default).
linger(St0) ->
    Now = erlang:monotonic_time(millisecond),
    Linger = ?LINGER(St0),
    maps:fold(fun(M, Used, St) ->
                      case module_in_use(M, St) of
                          true ->
                              St#st{step_mods = (St#st.step_mods)#{M := Now}};
                          false when Now - Used >= Linger ->
                              {_, S} = release_module(M, St),
                              S;
                          false ->
                              St
                      end
              end, St0, St0#st.step_mods).

%% ---------------------------------------------------------------------------------------
%% Breakpoint options: conditions, hit counts, log points (DBG-05; ADRs 0572, 0574)

%% The options of a BREAKPOINT_SET, checked: sources are parsed now (a syntax error is kept
%% and shown at every hit, never dropped), hit counts are {ge | eq | every, N}.
bp_options(Opts, St) ->
    Cond = maps:get(condition, Opts, undefined),
    Log = maps:get(log, Opts, undefined),
    Hit = maps:get(hit_count, Opts, undefined),
    NeedsEval = Cond =/= undefined orelse Log =/= undefined,
    case {NeedsEval andalso not St#st.eval, valid_hit(Hit)} of
        {true, _} ->
            {error, evaluation_off};
        {_, false} ->
            {error, bad_request};
        {false, true} ->
            case {src_ok(Cond), src_ok(Log)} of
                {true, true} ->
                    {ok, maps:from_list(
                           [{condition, prepared(expr, Cond)} || Cond =/= undefined]
                           ++ [{log, prepared(log, Log)} || Log =/= undefined]
                           ++ [{hit_count, Hit} || Hit =/= undefined]
                           ++ [{count, 0}, {errors, 0}, {compiled, #{}}])};
                _ ->
                    {error, bad_request}
            end
    end.

src_ok(undefined) -> true;
src_ok(B) -> is_binary(B) andalso byte_size(B) > 0 andalso byte_size(B) =< 4096.

valid_hit(undefined) -> true;
valid_hit({Mode, N}) -> (Mode =:= ge orelse Mode =:= eq orelse Mode =:= every)
                            andalso is_integer(N) andalso N > 0;
valid_hit(_) -> false.

prepared(Kind, Src) ->
    case iridis_dbg_eval:prepare(Kind, Src) of
        {ok, P} -> P;
        {error, #{message := Msg}} -> {error, Src, Msg}
    end.

%% A hit on a breakpoint with a condition or a log point: a decider process reads the
%% binding and runs them; the paused process waits at its breakpoint meanwhile.
consider(Pid, {M, _, _} = MFA, Line, T, Key, Bp, St) ->
    Cond = maps:get(condition, Bp, undefined),
    Log = maps:get(log, Bp, undefined),
    case first_error(Cond, Log) of
        {error, Kind, Msg} ->
            bp_error(Pid, MFA, Line, T, Key, Kind, Msg, St);
        none ->
            Names = lists:usort([atom_to_binary(A, utf8) || #{refs := Rs} <- [Cond, Log], A <- Rs]),
            Compiled = maps:get(compiled, Bp, #{}),
            %% The environment is only needed to compile (the first hit, usually).
            Env = case map_size(Compiled) of
                      0 -> maps:get({M, Line}, St#st.envs, undefined);
                      _ -> undefined
                  end,
            {DCtx, St1} = decide_ctx(M, St),
            Plan = #{names => Names, condition => Cond, log => Log,
                     compiled => Compiled, env => Env,
                     module => M, line => Line, ctx => DCtx},
            {D, Mon} = spawn_monitor(?MODULE, decide, [self(), Pid, Plan]),
            %% Nothing compiled yet (a first hit): the decider compiles first, then says so
            %% (iridis_dbg_deciding) and the run's bound starts. Otherwise no extra message.
            Running = map_size(Compiled) > 0,
            Ms = case Running of
                     true -> ?DECIDE_MS;
                     false -> ?DECIDE_PREP_MS
                 end,
            Timer = erlang:start_timer(Ms, self(), {decider, D}),
            St1#st{deciders = (St#st.deciders)#{D => #{mon => Mon, timer => Timer, pid => Pid,
                                                      mfa => MFA, line => Line, t => T,
                                                      key => Key, vsn => maps:get(vsn, Bp, 0),
                                                      running => Running}}}
    end.

first_error({error, _, Msg}, _) -> {error, condition, Msg};
first_error(_, {error, _, Msg}) -> {error, log, Msg};
first_error(_, _) -> none.

%% The context a decider, an evaluator or a value reader reads frames with: only the given
%% modules' tables, so a spawn copies little.
eval_ctx(Mods, St) ->
    Pick = fun(Map) -> maps:with(Mods, Map) end,
    #{tables => Pick(St#st.tables),
      analyses => maps:map(fun(_, #{analysis := A}) -> A end, Pick(St#st.mods)),
      sources => maps:map(fun(_, #{source := S}) -> S end, Pick(St#st.mods)),
      secret => maps:get(secret, St#st.opts, fun iridis_dbg_vars:is_secret/1),
      bound => maps:get(bound, St#st.opts, undefined)}.

%% A decider's context: what reading the top frame's variables needs and no more, since
%% it is copied at every hit (a false condition's cost, docs/perf/dbg-05-values.md).
%% Made once per module instrumentation (the table is compared by identity).
decide_ctx(M, St) ->
    Table = maps:get(M, St#st.tables, none),
    case maps:find(M, St#st.dctx) of
        {ok, {T, Ctx}} when T =:= Table ->
            {Ctx, St};
        _ ->
            Ctx0 = eval_ctx([M], St),
            Ctx = Ctx0#{lean => true,
                        analyses => maps:map(fun(_, A) -> maps:with([captures, hygiene], A) end,
                                             maps:get(analyses, Ctx0))},
            {Ctx, St#st{dctx = (St#st.dctx)#{M => {Table, Ctx}}}}
    end.

%% The decider's body: {iridis_dbg_decided, self(), #{condition, log, compiled, env}} to the
%% agent. `condition` is true | false | {error, Msg}; `log` is none | {ok, Text} | {error, Msg}.
-spec decide(pid(), pid(), map()) -> ok.
decide(Agent, Pid, #{names := Names, ctx := Ctx} = Plan) ->
    _ = put(iridis_dbg_secret, maps:get(secret, Ctx)),
    Result =
        case iridis_dbg_vars:binding(Pid, top, Names, Ctx) of
            {ok, Binding, Info} ->
                Ctx1 = #{binding => Binding, info => Info, plan => Plan, env => maps:get(env, Plan)},
                %% Compiled first (the module's environment is read on a first hit); the
                %% agent's DECIDE_MS bound starts when the code runs (ADR 0653).
                C0 = maps:get(compiled, Plan),
                {CondP, Ctx2, C1} = prepare_part(maps:get(condition, Plan), condition, Ctx1, C0),
                {LogP, Ctx3, C2} = prepare_part(maps:get(log, Plan), log, Ctx2, C1),
                _ = map_size(C2) > map_size(C0) andalso (Agent ! {iridis_dbg_deciding, self()}),
                CondR = run_prepared(CondP),
                LogR = case truthy(CondR) of
                           true -> run_prepared(LogP);
                           false -> none
                       end,
                %% Text that may show a secret value of the binding is redacted (ADR 0572);
                %% a false condition never pays for it.
                Hide = fun(X) -> iridis_dbg_eval:redact(X, iridis_dbg_eval:secrets(Binding)) end,
                #{condition => case CondR of
                                   none -> true;
                                   {ok, V} -> truthy(V);
                                   E -> Hide(E)
                               end,
                  log => case LogR of
                             {ok, Text} when is_binary(Text) -> {ok, Hide(Text)};
                             {ok, Other} -> {ok, Hide(iridis_dbg_eval:log_text(Other))};
                             none -> none;
                             Else -> Hide(Else)
                         end,
                  compiled => C2, env => maps:get(env, Ctx3)};
            {error, Why} ->
                #{condition => {error, unreadable(Why)}, log => none,
                  compiled => maps:get(compiled, Plan), env => undefined}
        end,
    Agent ! {iridis_dbg_decided, self(), Result},
    ok.

unreadable(running) -> <<"the process is not paused">>;
unreadable(dead) -> <<"the process exited">>;
unreadable(_) -> <<"the frame's variables could not be read">>.

truthy({ok, V}) -> truthy(V);
truthy(none) -> true;
truthy(false) -> false;
truthy(nil) -> false;
truthy({error, _}) -> false;
truthy(_) -> true.

%% Prepares one part (condition or log) for the binding, compiling it for this set of
%% variables first if needed (the compiled fun is cached by the agent).
%% {none | {run, Fun, Args} | {error, Msg}, Ctx, Compiled}.
prepare_part(undefined, _Kind, Ctx, Compiled) ->
    {none, Ctx, Compiled};
prepare_part(#{refs := Refs} = P, Kind, #{binding := Binding} = Ctx, Compiled) ->
    Params = [{A, V} || A <- Refs, {N, V} <- Binding, N =:= atom_to_binary(A, utf8)],
    Key = {Kind, [A || {A, _} <- Params]},
    Args = [V || {_, V} <- Params],
    case maps:find(Key, Compiled) of
        {ok, Fun} ->
            {{run, Fun, Args}, Ctx, Compiled};
        error ->
            {Env, Ctx1} = env_of(Ctx),
            case iridis_dbg_eval:compile(P, [A || {A, _} <- Params], Env) of
                {ok, Fun} ->
                    {{run, Fun, Args}, Ctx1, Compiled#{Key => Fun}};
                {error, #{message := Msg}} ->
                    {{error, too_large_hint(Msg, Ctx1)}, Ctx1, Compiled}
            end
    end.

%% Runs a prepared part: none | {ok, V} | {error, Msg}.
run_prepared({run, Fun, Args}) ->
    case iridis_dbg_eval:run(Fun, Args) of
        {ok, V} -> {ok, V};
        {error, #{message := M}} -> {error, M}
    end;
run_prepared(Other) ->
    Other.

%% "undefined variable "conn"" when the variable is only too large to copy says so.
too_large_hint(Msg, #{info := #{too_large := [_ | _] = Big}}) ->
    iolist_to_binary([Msg, " (too large to copy: ", lists:join(", ", Big), ")"]);
too_large_hint(Msg, _) ->
    Msg.

env_of(#{env := Env} = Ctx) when Env =/= undefined ->
    {Env, Ctx};
env_of(#{plan := #{module := M, line := Line, ctx := C}} = Ctx) ->
    File = maps:get(M, maps:get(sources, C, #{}), undefined),
    case iridis_dbg_eval:env(File, M, Line) of
        {ok, Env, _} -> {Env, Ctx#{env := Env}};
        {error, _} -> {undefined_env(), Ctx}
    end.

undefined_env() ->
    case iridis_dbg_eval:env(undefined, undefined, 1) of
        {ok, Env, _} -> Env;
        _ -> undefined
    end.

decided(D, Result, St0) ->
    case maps:take(D, St0#st.deciders) of
        {#{mon := Mon, timer := Timer, pid := Pid, mfa := {M, _, _} = MFA, line := Line, t := T,
           key := Key, vsn := Vsn}, Ds} ->
            erlang:demonitor(Mon, [flush]),
            erlang:cancel_timer(Timer),
            St1 = cache_env({M, Line}, maps:get(env, Result, undefined),
                            cache_compiled(Key, Vsn, maps:get(compiled, Result, #{}),
                                           St0#st{deciders = Ds})),
            case maps:get(condition, Result) of
                {error, Msg} ->
                    bp_error(Pid, MFA, Line, T, Key, decision_kind(Key, St1), Msg, St1);
                false ->
                    continue_hit(Pid, MFA, Line, T, St1);
                true ->
                    counted(Pid, MFA, Line, T, Key, maps:get(log, Result, none), St1)
            end;
        error ->
            St0
    end.

%% The decider read the frame and compiled (a first hit): its code runs now, within
%% DECIDE_MS.
deciding(D, St) ->
    case maps:find(D, St#st.deciders) of
        {ok, #{timer := Timer} = Dc} ->
            erlang:cancel_timer(Timer),
            New = erlang:start_timer(?DECIDE_MS, self(), {decider, D}),
            St#st{deciders = (St#st.deciders)#{D := Dc#{timer := New, running := true}}};
        error ->
            St
    end.

decider_timeout(D, St) ->
    case maps:find(D, St#st.deciders) of
        {ok, #{running := false}} ->
            <<"the breakpoint's expression could not be read or compiled within 10 s">>;
        _ ->
            <<"the breakpoint's expression did not finish within 1000 ms">>
    end.

%% A decider that crashed or timed out: an error of the condition, or of the log message
%% when the breakpoint has no condition.
decider_failed(D, Msg, St0) ->
    case maps:take(D, St0#st.deciders) of
        {#{mon := Mon, timer := Timer, pid := Pid, mfa := MFA, line := Line, t := T, key := Key}, Ds} ->
            exit(D, kill),
            erlang:demonitor(Mon, [flush]),
            erlang:cancel_timer(Timer),
            bp_error(Pid, MFA, Line, T, Key, decision_kind(Key, St0), Msg, St0#st{deciders = Ds});
        error ->
            St0
    end.

%% What a failed decision is (ADR 0653): the condition's error when the breakpoint has one
%% (the process stops with it, ADR 0574), else the log message's (reported; a log point
%% never stops the process, even when its message cannot be worked out).
decision_kind(Key, St) ->
    case maps:find(Key, St#st.bps) of
        {ok, #{condition := _}} -> condition;
        {ok, #{log := _}} -> log;
        _ -> condition
    end.

decided_crash(D, St) ->
    _ = decider_failed(D, <<"internal debugger error">>, St),
    ok.

cache_compiled(Key, Vsn, Compiled, St) ->
    case maps:find(Key, St#st.bps) of
        {ok, #{vsn := Vsn} = Bp} -> St#st{bps = (St#st.bps)#{Key := Bp#{compiled => Compiled}}};
        _ -> St
    end.

cache_env(_K, undefined, St) -> St;
cache_env(K, Env, St) ->
    Envs = case map_size(St#st.envs) >= ?MAX_ENVS of
               true -> #{};
               false -> St#st.envs
           end,
    St#st{envs = Envs#{K => Env}}.

%% The condition passed (or there is none): the hit count decides, then the log point logs
%% (and never pauses) or the process stops.
counted(Pid, MFA, Line, T, Key, LogR, St0) ->
    Bp = maps:get(Key, St0#st.bps),
    N = maps:get(count, Bp, 0) + 1,
    St1 = St0#st{bps = (St0#st.bps)#{Key := Bp#{count => N}}},
    Pass = case maps:get(hit_count, Bp, undefined) of
               undefined -> true;
               {ge, H} -> N >= H;
               {eq, H} -> N =:= H;
               {every, H} -> N rem H =:= 0
           end,
    case {Pass, maps:is_key(log, Bp), LogR} of
        {false, _, _} ->
            continue_hit(Pid, MFA, Line, T, St1);
        {true, false, _} ->
            pause(Pid, MFA, Line, T, {breakpoint, Key}, end_step(Pid, St1));
        {true, true, {ok, Text}} ->
            continue_hit(Pid, MFA, Line, T, log(Pid, Key, Text, St1));
        {true, true, {error, Msg}} ->
            %% A log point never pauses; its error is reported.
            continue_hit(Pid, MFA, Line, T, record_error(Pid, Key, log, Msg, St1));
        {true, true, none} ->
            continue_hit(Pid, MFA, Line, T, St1)
    end.

log(Pid, {M, Req} = Key, Text, St) ->
    Now = erlang:monotonic_time(second),
    {Sec, Count} = case St#st.logs of
                       {Now, C} -> {Now, C};
                       _ -> {Now, 0}
                   end,
    Bp = maps:get(Key, St#st.bps),
    case Count < ?LOG_RATE of
        true ->
            event(log, #{module => M, line => Req, pid => Pid, text => Text,
                         t => os:system_time(nanosecond)}, St),
            St#st{logs = {Sec, Count + 1},
                  bps = (St#st.bps)#{Key := Bp#{logged => maps:get(logged, Bp, 0) + 1}}};
        false ->
            St#st{logs = {Sec, Count},
                  bps = (St#st.bps)#{Key := Bp#{log_dropped => maps:get(log_dropped, Bp, 0) + 1}}}
    end.

%% A condition that failed: the process stops there with the error (never skipped), and
%% the breakpoint reports it.
bp_error(Pid, MFA, Line, T, Key, Kind, Msg, St0) ->
    St1 = record_error(Pid, Key, Kind, Msg, St0),
    case Kind of
        condition -> pause(Pid, MFA, Line, T, {breakpoint, Key, Msg}, end_step(Pid, St1));
        log -> continue_hit(Pid, MFA, Line, T, St1)
    end.

record_error(Pid, {M, Req} = Key, Kind, Msg, St) ->
    case maps:find(Key, St#st.bps) of
        {ok, Bp} ->
            N = maps:get(errors, Bp, 0) + 1,
            event(breakpoint_error, #{module => M, line => Req, pid => Pid, kind => Kind,
                                      message => Msg, errors => N}, St),
            St#st{bps = (St#st.bps)#{Key := Bp#{errors => N, last_error => Msg}}};
        error ->
            St
    end.

%% ---------------------------------------------------------------------------------------
%% Evaluate in frame (DBG-05; ADR 0570)

%% One evaluator process per expression: it reads the frame's binding itself, evaluates,
%% answers, and keeps the value for VALUE requests until the paused process resumes.
evaluate(Pid, P, Which, Exprs, Opts, {ReplyTo, Tag}, St0) ->
    Timeout = case maps:get(timeout_ms, Opts, ?EVAL_MS) of
                  N when is_integer(N), N > 0 -> min(N, ?EVAL_MAX_MS);
                  _ -> ?EVAL_MS
              end,
    Ref = make_ref(),
    Mods = maps:get(mods, P, []),
    {M, _, _} = maps:get(mfa, P),
    Envs = maps:filter(fun({Mx, _}, _) -> lists:member(Mx, Mods) end, St0#st.envs),
    Ctx = eval_ctx(lists:usort([M | Mods]), St0),
    {St, _} = lists:foldl(
                fun(Expr, {S, I}) ->
                        Id = S#st.next_id,
                        Prepared = case is_binary(Expr) andalso byte_size(Expr) =< 65536 of
                                       true -> iridis_dbg_eval:prepare(expr, Expr);
                                       false -> {error, #{kind => syntax, message => <<"expression too large">>}}
                                   end,
                        W = case Which of top -> top; F -> {frame, F} end,
                        Job = #{pid => Pid, which => W, holder => holder(P, W),
                                prepared => Prepared, expr => Expr, id => Id, ctx => Ctx,
                                envs => Envs},
                        {E, Mon} = spawn_monitor(?MODULE, evaluator, [self(), Job, #{}]),
                        Timer = erlang:start_timer(Timeout, self(), {evaluator, E}),
                        {S#st{next_id = Id + 1,
                              evals = (S#st.evals)#{E => #{mon => Mon, timer => Timer, pid => Pid,
                                                           req => Ref, index => I, id => Id,
                                                           expr => Expr, done => false,
                                                           timeout => Timeout}}},
                         I + 1}
                end, {St0, 0}, Exprs),
    {noreply, St#st{eval_reqs = (St#st.eval_reqs)#{Ref => #{reply => {ReplyTo, Tag},
                                                            left => length(Exprs),
                                                            results => #{}}}}}.

%% The evaluator's body.
-spec evaluator(pid(), map(), map()) -> ok.
evaluator(Agent, #{pid := Pid, which := Which, prepared := Prepared, expr := Expr, id := Id,
                   ctx := Ctx, envs := Envs} = Job, _) ->
    _ = put(iridis_dbg_secret, maps:get(secret, Ctx)),
    AMon = erlang:monitor(process, Agent),
    T0 = erlang:monotonic_time(microsecond),
    {Answer, Value, EnvOut} =
        case Prepared of
            {error, #{kind := K, message := Msg}} ->
                {#{ok => false, kind => K, message => Msg}, none, undefined};
            {ok, #{refs := Refs} = P} ->
                Names = [atom_to_binary(A, utf8) || A <- Refs],
                case iridis_dbg_vars:held_binding(maps:get(holder, Job, none), Pid, Which, Names, Ctx) of
                    {ok, Binding, #{mfa := {M, _, _}, line := Line} = Info} ->
                        {Env, Out} = case maps:find({M, Line}, Envs) of
                                         {ok, E} -> {E, undefined};
                                         error ->
                                             File = maps:get(M, maps:get(sources, Ctx, #{}), undefined),
                                             case iridis_dbg_eval:env(File, M, Line) of
                                                 {ok, E, _} -> {E, {{M, Line}, E}};
                                                 _ -> {undefined_env(), undefined}
                                             end
                                     end,
                        Params = [{A, V} || A <- Refs, {N, V} <- Binding, N =:= atom_to_binary(A, utf8)],
                        Hidden = iridis_dbg_eval:secrets(Binding),
                        case iridis_dbg_eval:compile(P, [A || {A, _} <- Params], Env) of
                            {ok, Fun} ->
                                case iridis_dbg_eval:run(Fun, [V || {_, V} <- Params]) of
                                    {ok, V0} ->
                                        %% Secret values of the binding never show as text.
                                        V = iridis_dbg_eval:redact(V0, Hidden),
                                        Masked = maps:get(masked, P),
                                        {shown(V, Masked, Ctx), {V, Masked}, Out};
                                    {error, #{kind := K, message := Msg}} ->
                                        {#{ok => false, kind => K,
                                           message => iridis_dbg_eval:redact(Msg, Hidden)}, none, Out}
                                end;
                            {error, #{kind := K, message := Msg}} ->
                                {#{ok => false, kind => K,
                                   message => too_large_hint(Msg, #{info => Info})}, none, Out}
                        end;
                    {error, Why} ->
                        {#{ok => false, kind => unreadable, message => unreadable(Why)}, none, undefined}
                end
        end,
    Us = erlang:monotonic_time(microsecond) - T0,
    Agent ! {iridis_dbg_evaluated, self(), Answer#{expr => Expr, id => Id, us => Us}, EnvOut},
    keep(AMon, Value, Ctx).

%% A result as the IDE gets it: an `inspect` preview and a bounded copy (masked).
shown(_V, true, _Ctx) ->
    (iridis_dbg_vars:masked_answer())#{ok => true, preview => <<"*****">>};
shown(V, false, Ctx) ->
    Bounded = iridis_dbg_vars:select(V, #{}, bound_ctx(Ctx)),
    Bounded#{ok => true, preview => iridis_dbg_vars:render_bounded(V, 4096)}.

bound_ctx(#{bound := B} = Ctx) when is_function(B, 2) -> Ctx;
bound_ctx(Ctx) -> maps:remove(bound, Ctx).

%% Keeps the result for VALUE requests; ends with the agent or on `stop`.
keep(AMon, Value, Ctx) ->
    receive
        {iridis_dbg_value, Req, ReplyTo, Tag} ->
            R = case Value of
                    none -> {error, gone};
                    {_, true} -> {ok, iridis_dbg_vars:masked_answer()};
                    {V, false} -> iridis_dbg_vars:answer(iridis_dbg_vars:select(V, Req, bound_ctx(Ctx)))
                end,
            ReplyTo ! {iridis_dbg_reply, Tag, R},
            keep(AMon, Value, Ctx);
        {'DOWN', AMon, process, _, _} ->
            ok;
        stop ->
            ok
    end.

evaluated(E, Answer, Env, St0) ->
    case maps:find(E, St0#st.evals) of
        {ok, #{done := false, timer := Timer, pid := Pid, id := Id} = Ev} ->
            erlang:cancel_timer(Timer),
            St1 = case Env of
                      {K, X} -> cache_env(K, X, St0);
                      _ -> St0
                  end,
            St2 = case maps:get(ok, Answer, false) of
                      true -> keep_result(Id, E, Pid, St1);
                      false -> St1
                  end,
            finish_eval(Ev, Answer, St2#st{evals = (St2#st.evals)#{E := Ev#{done := true}}});
        _ ->
            St0
    end.

evaluator_failed(E, Why, St0) ->
    case maps:take(E, St0#st.evals) of
        {#{done := true, id := Id, mon := Mon}, Evals} ->
            %% A keeper went away: its result is gone.
            erlang:demonitor(Mon, [flush]),
            St0#st{evals = Evals, results = maps:remove(Id, St0#st.results)};
        {#{mon := Mon, timer := Timer, id := Id, expr := Expr, timeout := Tmo} = Ev, Evals} ->
            exit(E, kill),
            erlang:demonitor(Mon, [flush]),
            erlang:cancel_timer(Timer),
            Answer = case Why of
                         timeout ->
                             #{ok => false, kind => timeout,
                               message => iolist_to_binary(io_lib:format(
                                                             "the evaluation did not finish within ~b ms",
                                                             [Tmo]))};
                         {crashed, R} ->
                             #{ok => false, kind => crashed,
                               message => iridis_dbg_eval:message(exit, R, [])}
                     end,
            finish_eval(Ev, Answer#{expr => Expr, id => Id}, St0#st{evals = Evals});
        error ->
            St0
    end.

finish_eval(#{req := Ref, index := I}, Answer, St) ->
    case maps:find(Ref, St#st.eval_reqs) of
        {ok, #{reply := {ReplyTo, Tag}, left := Left, results := Rs}} ->
            Rs1 = Rs#{I => Answer},
            case Left - 1 of
                0 ->
                    reply(ReplyTo, Tag, {ok, #{results => [R || _ := R <- maps:iterator(Rs1, ordered)]}}),
                    St#st{eval_reqs = maps:remove(Ref, St#st.eval_reqs)};
                L ->
                    St#st{eval_reqs = (St#st.eval_reqs)#{Ref := #{reply => {ReplyTo, Tag},
                                                                 left => L, results => Rs1}}}
            end;
        error ->
            St
    end.

%% At most ?MAX_RESULTS per paused process: the oldest keepers are stopped.
keep_result(Id, E, Pid, St) ->
    Results = (St#st.results)#{Id => #{keeper => E, pid => Pid}},
    Mine = lists:sort([I || I := #{pid := P} <- Results, P =:= Pid]),
    case length(Mine) > ?MAX_RESULTS of
        true ->
            [Old | _] = Mine,
            #{keeper := K} = maps:get(Old, Results),
            K ! stop,
            St#st{results = maps:remove(Old, Results)};
        false ->
            St#st{results = Results}
    end.

%% The paused process resumed or exited: its results and pending evaluations go.
drop_results(Pid, St) ->
    Gone = [E || E := #{pid := P} <- St#st.evals, P =:= Pid],
    lists:foldl(fun(E, S) ->
                        case maps:get(E, S#st.evals) of
                            #{done := true, mon := Mon, id := Id} ->
                                erlang:demonitor(Mon, [flush]),
                                E ! stop,
                                S#st{evals = maps:remove(E, S#st.evals),
                                     results = maps:remove(Id, S#st.results)};
                            #{} ->
                                evaluator_failed(E, {crashed, <<"the process resumed">>}, S)
                        end
                end, St, Gone).

%% ---------------------------------------------------------------------------------------
%% Value pages of variables (DBG-05; ADRs 0294, 0570)

spawn_value_reader(Pid, P, Which, Var, Req, {ReplyTo, Tag}, St) ->
    {M, _, _} = maps:get(mfa, P),
    Ctx = eval_ctx(lists:usort([M | maps:get(mods, P, [])]), St),
    W = case Which of top -> top; F -> {frame, F} end,
    Job = #{pid => Pid, which => W, var => Var, holder => holder(P, W), req => Req, ctx => Ctx, reply => {ReplyTo, Tag}},
    {A, Mon} = spawn_monitor(?MODULE, value_reader, [self(), Job, #{}]),
    Timer = erlang:start_timer(?VALUE_MS, self(), {aux, A}),
    St#st{aux = (St#st.aux)#{A => #{mon => Mon, timer => Timer, reply => {ReplyTo, Tag}}}}.

-spec value_reader(pid(), map(), map()) -> ok.
value_reader(Agent, #{pid := Pid, which := Which, var := Var, req := Req, ctx := Ctx,
                      reply := {ReplyTo, Tag}} = Job, _) ->
    _ = put(iridis_dbg_secret, maps:get(secret, Ctx)),
    R = iridis_dbg_vars:held_value(maps:get(holder, Job, none), Pid, Which, Var, Req, bound_ctx(Ctx)),
    ReplyTo ! {iridis_dbg_reply, Tag, R},
    Agent ! {iridis_dbg_aux_done, self()},
    ok.

aux_done(A, St) ->
    case maps:take(A, St#st.aux) of
        {#{mon := Mon, timer := Timer}, Aux} ->
            erlang:demonitor(Mon, [flush]),
            erlang:cancel_timer(Timer),
            St#st{aux = Aux};
        error ->
            St
    end.

aux_timeout(A, St) ->
    case maps:take(A, St#st.aux) of
        {#{mon := Mon, reply := {ReplyTo, Tag}}, Aux} ->
            exit(A, kill),
            erlang:demonitor(Mon, [flush]),
            reply(ReplyTo, Tag, {error, timeout}),
            St#st{aux = Aux};
        error ->
            St
    end.

aux_down(A, St) ->
    case maps:take(A, St#st.aux) of
        {#{timer := Timer, reply := {ReplyTo, Tag}}, Aux} ->
            erlang:cancel_timer(Timer),
            %% It answered before it exited, unless it crashed: then this is the answer.
            reply(ReplyTo, Tag, {error, internal}),
            St#st{aux = Aux};
        error ->
            St
    end.

%% ---------------------------------------------------------------------------------------
%% Detach: lines off, everyone resumed, disk code back, slot freed.

detach(St) ->
    ok = iridis_dbg_beam:stop(St#st.beam),
    ok = iridis_dbg_capture:reload_watch([]),
    maps:foreach(fun(M, _) ->
                         case ?TRY(erl_debugger:breakpoints(M)) of
                             {ok, ByFun} ->
                                 [?TRY(erl_debugger:breakpoint(M, L, false))
                                  || _ := Ls <- ByFun, L := true <- Ls];
                             _ -> ok
                         end
                 end, St#st.mods),
    maps:foreach(fun(R, _) -> exit(R, kill) end, St#st.readers),
    [exit(R, kill) || _ := P <- St#st.paused, R <- maps:values(maps:get(holders, P, #{}))],
    [exit(P, kill) || P <- maps:keys(St#st.deciders) ++ maps:keys(St#st.evals)
                          ++ maps:keys(St#st.aux)],
    Resumed = maps:size(St#st.paused),
    Guard = St#st.guard,
    GMon = erlang:monitor(process, Guard),
    Guard ! {stop, self(), self()},
    receive
        {iridis_dbg_guard_stopped, Guard} -> ok;
        {'DOWN', GMon, process, Guard, _} -> ok
    after 2000 -> ok
    end,
    erlang:demonitor(GMon, [flush]),
    %% The held tests run again only now that the paused processes are (ADR 1344): before,
    %% a test with little of its wait left could time out in the gap.
    ok = release_tests(),
    Results = [{M, iridis_dbg_compile:restore(Info)} || M := Info <- St#st.mods],
    Left = [{Info, Pids} || {M, {pending, Pids}} <- Results, Info <- [maps:get(M, St#st.mods)]],
    ok = start_restorer(Left),
    _ = ?TRY(unregister(?MODULE)),
    #{resumed => Resumed,
      restored => [M || {M, ok} <- Results],
      pending => [M || {M, {pending, _}} <- Results]}.

%% ---------------------------------------------------------------------------------------
%% Modules left instrumented (ADR 1310)
%%
%% A module whose original code a process still runs at detach (a `receive` loop spawned
%% from it, a process sleeping in it) cannot get its disk code back yet: that would purge
%% code in use, and the engine never kills a process. The restorer, a small process of its
%% own registered as `iridis_dbg_restorer`, restores it as soon as those processes leave
%% the old code, however long that takes, and logs what it is waiting for. The next agent
%% takes its modules over at start (take_restorer/0): they are its own instrumented
%% modules again, pending restore, so their breakpoints work at once and the restore goes on
%% in its tick. A copy no restorer holds (the agent was killed) is adopted by its mark when
%% a breakpoint is set in it (iridis_dbg_compile).

start_restorer([]) ->
    ok;
start_restorer(Left) ->
    hand_over(Left, 3).

%% The modules go to the registered restorer, or to a new one, and it acknowledges them
%% (ADR 1343). A restorer that exits without acknowledging (it was leaving: its list had
%% just emptied, or another restorer won the name) is seen to go, and the hand-over is tried
%% again, so no module is lost in the gap. One that is alive but busy past 2 s still has
%% the modules in its mailbox.
hand_over(Left, 0) ->
    log(warning, "Iridis debugger: no restorer took ~p; they stay instrumented.",
        [[name(M) || {#{module := M}, _} <- Left]]),
    ok;
hand_over(Left, N) ->
    Pid = case erlang:whereis(?RESTORER) of
              undefined -> spawn(?MODULE, restorer, [new]);
              P -> P
          end,
    MRef = erlang:monitor(process, Pid),
    Pid ! {iridis_dbg_restore, Left, self(), MRef},
    receive
        {MRef, ok} ->
            erlang:demonitor(MRef, [flush]),
            ok;
        {'DOWN', MRef, process, Pid, _} ->
            hand_over(Left, N - 1)
    after 2000 ->
            erlang:demonitor(MRef, [flush]),
            ok
    end.

%% A new restorer: registered, or gone at once when another one has the name (the agent
%% handing it modules sees it go and hands them to that one).
-spec restorer(new) -> ok.
restorer(new) ->
    case ?TRY(register(?RESTORER, self())) of
        true -> restore_loop([]);
        _ -> ok
    end.

%% Entries {Info, Pids that blocked the last try, when it was tried (ms)}.
restore_loop(Entries) ->
    receive
        {iridis_dbg_restore, More, From, Ref} ->
            restore_loop(Entries ++ accept(More, From, Ref));
        {iridis_dbg_take, From, Ref} ->
            take(From, Ref, Entries)
    after ?RESTORE_POLL_MS ->
            Now = erlang:monotonic_time(millisecond),
            case lists:filtermap(fun(E) -> restore_try(E, Now) end, Entries) of
                [] -> leave([]);
                Left -> restore_loop(Left)
            end
    end.

accept(More, From, Ref) ->
    From ! {Ref, ok},
    log_left(More),
    Now = erlang:monotonic_time(millisecond),
    [{I, P, Now} || {I, P} <- More].

%% Done, or taken over: the name goes first. A hand-over already in the mailbox is taken
%% (this restorer then goes on, unregistered, until it is done); one sent after that finds
%% this process gone and is tried again (hand_over/2).
leave(Entries) ->
    _ = case erlang:whereis(?RESTORER) =:= self() of
            true -> ?TRY(unregister(?RESTORER));
            false -> ok
        end,
    receive
        {iridis_dbg_restore, More, From, Ref} -> restore_loop(Entries ++ accept(More, From, Ref))
    after 0 ->
            case Entries of
                [] -> ok;
                _ -> restore_loop(Entries)
            end
    end.

%% A new agent takes the modules over (ADR 1310). They are its own only once it says it
%% got them (ADR 1343): one that gave up waiting (this restorer was slow) says so, or says
%% nothing, and they stay here.
take(From, Ref, Entries) ->
    MRef = erlang:monitor(process, From),
    From ! {Ref, [I || {I, _, _} <- Entries]},
    receive
        {Ref, taken} ->
            erlang:demonitor(MRef, [flush]),
            %% Unregistered, so a detach of that agent starts a new restorer.
            leave([]);
        {Ref, cancel} ->
            erlang:demonitor(MRef, [flush]),
            restore_loop(Entries);
        {'DOWN', MRef, process, From, _} ->
            restore_loop(Entries)
    after 5000 ->
            erlang:demonitor(MRef, [flush]),
            restore_loop(Entries)
    end.

restore_try({#{module := M} = Info, Pids, Tried} = E, Now) ->
    case restore_wait(M, Pids, Tried, Now) of
        true ->
            {true, E};
        false ->
            case iridis_dbg_compile:restore(Info) of
                {pending, Pids1} ->
                    {true, {Info, Pids1, Now}};
                ok ->
                    log(info, "Iridis debugger: ~ts has its original code back.", [name(M)]),
                    false;
                {error, Why} ->
                    log(warning, "Iridis debugger: ~ts could not get its original code back (~p).",
                        [name(M), Why]),
                    false
            end
    end.

%% The restorer's rule, and the agent's tick's for its pending restores (ADR 1342): a
%% restore (whose soft purge checks every process) waits while the processes that blocked
%% the last try still run the old code (each one's own stack only), and is tried anyway every
%% ?RESTORE_FULL_MS, or every ?RESTORE_IDLE_MS when no such process is known.
restore_wait(M, Pids, Tried, Now) ->
    case Pids of
        [] -> Now - Tried < ?RESTORE_IDLE_MS;
        _ -> Now - Tried < ?RESTORE_FULL_MS andalso iridis_dbg_compile:runs_old_code(M, Pids)
    end.

%% A pending restore in the tick: due by restore_wait/4, or at once when the module was
%% reloaded by someone else (nothing to wait for: restore/1 then only forgets it).
restore_due(Info, #{pids := Pids, tried := Tried}, Now) ->
    not iridis_dbg_compile:is_current(Info)
        orelse not restore_wait(maps:get(module, Info), Pids, Tried, Now);
restore_due(_Info, _Prev, _Now) ->
    true.

log_left(Left) ->
    [log(notice, "Iridis debugger: ~ts stays instrumented after the debugger detached: "
                 "~b process(es) still run its original code (~p). It gets its original code "
                 "back when they leave it; no process is stopped.",
         [name(M), length(Pids), Pids])
     || {#{module := M}, Pids} <- Left],
    ok.

log(Level, Format, Args) ->
    _ = ?TRY(logger:log(Level, Format, Args, #{domain => [iridis, debugger]})),
    ok.

name(M) ->
    case atom_to_binary(M, utf8) of
        <<"Elixir.", Rest/binary>> -> Rest;
        B -> B
    end.

%% At start: the restorer's modules, if one is running (it then exits).
take_restorer() ->
    case erlang:whereis(?RESTORER) of
        undefined ->
            [];
        Pid ->
            Ref = make_ref(),
            MRef = erlang:monitor(process, Pid),
            Pid ! {iridis_dbg_take, self(), Ref},
            receive
                {Ref, Infos} ->
                    erlang:demonitor(MRef, [flush]),
                    Pid ! {Ref, taken},
                    Infos;
                {'DOWN', MRef, process, Pid, _} ->
                    []
            after 2000 ->
                %% It keeps them, and restores them itself (ADR 1343).
                erlang:demonitor(MRef, [flush]),
                Pid ! {Ref, cancel},
                []
            end
    end.

%% The taken modules are this agent's again, pending restore: breakpoints set in them use
%% the loaded copy, and the tick retries the restore while none is set.
adopt_restores(Infos, St0) ->
    Now = erlang:system_time(millisecond),
    Tried = erlang:monotonic_time(millisecond),
    arm_tick(lists:foldl(
               fun(#{module := M, bin := Bin} = Info, St) ->
                       case iridis_dbg_compile:is_current(Info) of
                           false ->
                               St;
                           true ->
                               Pids = iridis_dbg_compile:old_code_pids(M),
                               St#st{mods = (St#st.mods)#{M => Info},
                                     tables = (St#st.tables)#{M => iridis_dbg_table:build(M, Bin)},
                                     pending = (St#st.pending)#{M => #{op => restore, pids => Pids,
                                                                       since => Now,
                                                                       tried => Tried}}}
                       end
               end, St0, Infos)).
