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
%%         | {clear_breakpoint, module(), Line}
%%         | {continue, pid()} | {frames, pid(), top | FrameNo}
%%         | {modules_changed, all | [module()]}
%%         | {step, pid(), over | into | out} | {run_to, pid(), module(), Line}
%%         | {step_options, #{project_root => binary(), packages => [binary()],
%%                            linger_ms => non_neg_integer()}}
%%   Result ::= {ok, map()} | {error, Reason :: atom()}
%%
%%   The owner receives {iridis_dbg_event, Agent, Event}:
%%   Event ::= {stopped, map()} | {resumed, map()} | {process_exited, map()}
%%           | {breakpoint_resolved, map()} | {instrument_pending, map()}
%%           | {step_continued, map()} | {step_ended, map()}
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

-export([available/0, status/0, start/2, whereis/0, request/4, call/3]).
-export([init/4, restorer/1, reader/3]).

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
                 | {step_options, map()}.
-type result() :: {ok, map()} | {error, atom()}.
-type event() :: {stopped | resumed | process_exited | breakpoint_resolved
                  | instrument_pending | step_continued | step_ended, map()}.

%% Version of the message schema (docs/debug-protocol.md); additive changes keep it.
-define(SCHEMA, 1).
%% What this engine can do, in `info` (docs/debug-protocol.md, "Features"): the IDE greys
%% out the rest. Tickets that add a request add its name here (ADR 0550).
-define(FEATURES, [line_breakpoints, process_scope, continue, frames, detach,
                   modules_changed, step, run_to_cursor,
                   %% DBG-07 (iridis_dbg_beam)
                   mailbox, callers, hold_callers, message_scope, break_on_raise, crash_events,
                   call_history]).
%% Retry pending loads and check breakpoint modules' MD5 this often (ADR 0492).
-define(TICK_MS, 1000).
%% A reader that has not rendered its previews by then is replaced by the pure fallback.
-define(RENDER_MS, 300).
-define(READ_MS, 2000).
-define(MAX_BREAKPOINTS, 4096).
%% How long modules left instrumented after a detach are retried.
-define(RESTORE_RETRY_MS, 30000).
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
    %% BEAM-only parts (DBG-07): iridis_dbg_beam:start/2
    beam = #{} :: map()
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
                    loop(#st{owner = Owner, guard = Guard, opts = Opts,
                             started = erlang:system_time(millisecond),
                             beam = iridis_dbg_beam:start(Owner, Opts)});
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
                {continue, St} -> loop(St);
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
                {iridis_dbg_request, _, ReplyTo, Tag} -> reply(ReplyTo, Tag, {error, internal});
                _ -> ok
            end,
            {continue, St}
    end.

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
    St = St1#st{beam = iridis_dbg_beam:sync_raises(maps:keys(St1#st.mods), St1#st.beam)},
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
handle_1({timeout, Ref, tick}, #st{tick = Ref} = St) ->
    St1 = arm_tick(tick(all, St#st{tick = undefined})),
    {continue, St1#st{beam = iridis_dbg_beam:sync_raises(maps:keys(St1#st.mods), St1#st.beam)}};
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

request(info, _From, St) ->
    {{ok, #{schema => ?SCHEMA,
            guard => St#st.guard,
            agent => self(),
            started_ms => St#st.started,
            otp_release => list_to_binary(erlang:system_info(otp_release)),
            features => ?FEATURES,
            breakpoints => [bp_view(K, B) || K := B <- St#st.bps],
            modules => maps:keys(St#st.mods),
            pending => [pending_view(M, P) || M := P <- St#st.pending],
            paused => [stop_view(Pid, P) || Pid := P <- St#st.paused],
            stepping => [step_view(Pid, S) || Pid := S <- St#st.steps],
            hits => St#st.hits,
            filtered => St#st.filtered}}, St};
request({set_breakpoint, M, Line, Scope}, _From, St) when is_atom(M), is_integer(Line), Line > 0 ->
    set_bp(M, Line, Scope, St);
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

valid_scope(any) -> true;
valid_scope(Pid) when is_pid(Pid) -> node(Pid) =:= node();
valid_scope({name, N}) when is_binary(N) -> byte_size(N) =< 255;
valid_scope(S) -> iridis_dbg_beam:valid_scope(S).

%% ---------------------------------------------------------------------------------------
%% Breakpoints

set_bp(M, Line, Scope, St0) ->
    case valid_scope(Scope) of
        false ->
            {{error, bad_scope}, St0};
        true when map_size(St0#st.bps) >= ?MAX_BREAKPOINTS,
                  not is_map_key({M, Line}, St0#st.bps) ->
            {{error, too_many_breakpoints}, St0};
        true ->
            T0 = erlang:monotonic_time(microsecond),
            Key = {M, Line},
            Old = maps:get(Key, St0#st.bps, #{}),
            Bp = Old#{scope => Scope, status => unresolved, line => undefined,
                      functions => [], reason => undefined},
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

instrument(M, St) ->
    case iridis_dbg_compile:instrument(M, [beam_debug_stack]) of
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
                {S, L, Fs} -> Bp#{status => S, line => L, functions => Fs, reason => undefined};
                {unverified, Why} -> Bp#{status => unverified, line => undefined,
                                         functions => [], reason => Why}
            end
    end.

%% No breakpoint left in M: back to the disk code (zero cost again).
release_module(M, St0) ->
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
                    event(instrument_pending, #{module => M, op => restore, pids => Pids}, St),
                    {pending, arm_tick(St#st{pending = Pending#{M => #{op => restore, pids => Pids,
                                                                     since => erlang:system_time(millisecond)}},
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
    St1 = maps:fold(
            fun(M, #{op := restore}, St) when is_map_key(M, St#st.mods) ->
                    case In(M) of
                        false -> St;
                        true ->
                            {_, S} = release_module(M, St#st{pending = maps:remove(M, St#st.pending)}),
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
        + map_size(St#st.follows) of
        0 -> St;
        _ -> St#st{tick = erlang:start_timer(?TICK_MS, self(), tick)}
    end;
arm_tick(St) ->
    St.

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
                    %% A breakpoint on the way ends a step there.
                    pause(Pid, MFA, Line, T, {breakpoint, Key}, end_step(Pid, St));
                none ->
                    case maps:find(Pid, St#st.steps) of
                        {ok, Step} -> step_hit(Pid, Step, MFA, Line, T, St);
                        error -> follow_hit(Pid, MFA, Line, T, St)
                    end
            end
    end.

filtered(Pid, St) ->
    resume_quiet(Pid, St),
    St#st{filtered = St#st.filtered + 1}.

is_reader(Pid, St) ->
    maps:is_key(Pid, St#st.readers).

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

%% Why ::= {breakpoint, Key} | {step, Kind, From :: pid() | undefined, TStep}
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
    Ctx = #{which => Which, tables => St#st.tables,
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
            deliver(Rd, Result, St#st{readers = Readers});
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
stop_view(Pid, P) ->
    paused_view(Pid, P).

step_view(Pid, #{kind := Kind, t_step := T}) ->
    #{pid => Pid, kind => Kind, t_step => T}.

pending_view(M, #{op := Op, pids := Pids, since := S}) ->
    #{module => M, op => Op, pids => Pids, since_ms => S}.

bp_view({M, Req}, Bp) ->
    #{module => M, requested_line => Req,
      line => maps:get(line, Bp, undefined),
      status => maps:get(status, Bp, unresolved),
      reason => maps:get(reason, Bp, undefined),
      functions => maps:get(functions, Bp, []),
      scope => maps:get(scope, Bp, any),
      hits => maps:get(hits, Bp, 0)}.

resume(Pid, Why, St) ->
    resume(Pid, Why, #{}, St).

resume(Pid, Why, Extra, St) ->
    case maps:take(Pid, St#st.paused) of
        {#{mon := Mon}, Paused} ->
            erlang:demonitor(Mon, [flush]),
            St#st.guard ! {resume, self(), Pid},
            ok = iridis_dbg_beam:resumed(Pid),
            event(resumed, Extra#{pid => Pid, reason => Why}, St),
            St#st{paused = Paused};
        error ->
            St
    end.

resume_quiet(Pid, St) ->
    St#st.guard ! {resume, self(), Pid},
    ok.

down(MRef, Pid, Reason, St) ->
    case maps:find(Pid, St#st.paused) of
        {ok, #{mon := MRef}} ->
            St#st.guard ! {forget, self(), Pid},
            ok = iridis_dbg_beam:resumed(Pid),
            event(process_exited, #{pid => Pid, reason => Reason}, St),
            St#st{paused = maps:remove(Pid, St#st.paused)};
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
                                       case iridis_dbg_step:allowed(Mod, St#st.policy, St#st.mods) of
                                           true ->
                                               {S1, _} = step_instrument(Mod, St),
                                               {maps:is_key(Mod, S1#st.mods), S1, [Mod]};
                                           false ->
                                               {false, St, []}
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
step_instrument(M, St) ->
    case iridis_dbg_compile:instrument(M, [beam_debug_stack]) of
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
    Step = Step0#{lines => Lines, mon => Mon},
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
%% Detach: lines off, everyone resumed, disk code back, slot freed.

detach(St) ->
    ok = iridis_dbg_beam:stop(St#st.beam),
    maps:foreach(fun(M, _) ->
                         case ?TRY(erl_debugger:breakpoints(M)) of
                             {ok, ByFun} ->
                                 [?TRY(erl_debugger:breakpoint(M, L, false))
                                  || _ := Ls <- ByFun, L := true <- Ls];
                             _ -> ok
                         end
                 end, St#st.mods),
    maps:foreach(fun(R, _) -> exit(R, kill) end, St#st.readers),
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
    Results = [{M, iridis_dbg_compile:restore(Info)} || M := Info <- St#st.mods],
    Left = [Info || {M, {pending, _}} <- Results, Info <- [maps:get(M, St#st.mods)]],
    _ = Left =/= [] andalso is_pid(spawn(?MODULE, restorer,
                                         [{Left, erlang:monotonic_time(millisecond) + ?RESTORE_RETRY_MS}])),
    _ = ?TRY(unregister(?MODULE)),
    #{resumed => Resumed,
      restored => [M || {M, ok} <- Results],
      pending => [M || {M, {pending, _}} <- Results]}.

%% Modules whose old code was still running at detach: retried for a while, never purged.
-spec restorer({[map()], integer()}) -> ok.
restorer({[], _}) ->
    ok;
restorer({Infos, Deadline}) ->
    case erlang:monotonic_time(millisecond) > Deadline of
        true ->
            ok;
        false ->
            timer:sleep(250),
            restorer({[I || I <- Infos, element(1, iridis_dbg_compile:restore(I)) =:= pending],
                      Deadline})
    end.
