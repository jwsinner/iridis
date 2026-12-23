%% The recorder (DBG-07; ADRs 0603, 0605, 0606, 0607): raise notices, crash events and the
%% bounded call history. One per agent, registered `iridis_dbg_trace`; it sends its events
%% to the agent's owner itself (`{iridis_dbg_event, Agent, Event}`), so a burst of them never
%% queues behind the agent's hits.
%%
%% Trace sessions (OTP 27+ `trace`): each feature has its own, so they never see each other's
%% patterns, and none of them touches the user's `:dbg` (the legacy session) or theirs:
%%
%%   history   `call` + `monotonic_timestamp` on the selected processes only; every function
%%             of every loaded project module traced with `exception_trace` (calls, returns
%%             and exceptions), except functions that loop by tail calls, traced for calls
%%             only (a return trace would keep every iteration's frame). A ring of the last
%%             1,000 events per process, rendered to previews as they arrive (no terms kept).
%%             More than ?MAX_RATE events a second, or a backlog, stops it (HISTORY_STOPPED).
%%   raise     `call` on every process, and on each uninstrumented project function that
%%             raises itself, `{message, false}` + `exception_trace`: no call messages, an
%%             `exception_from` when an exception leaves it (caught or not). Its normal returns
%%             cost a message too, so a function returning more than ?MAX_RETURNS times a
%%             second is untraced. Instrumented modules pause at the raise instead
%%             (iridis_dbg_beam). One notice per exception and process (deduplicated as it
%%             leaves several traced frames), at most ?MAX_NOTICES a second.
%%             A module loaded while it is on is traced by the loader before any of its code
%%             runs (`on_load`, every function), so a raise right after a lazy load or a
%%             reload is seen; the module's first event (or the tick) narrows it to its own
%%             raising functions, or untraces it when it is not the project's (DBG-13,
%%             ADR 0651), keeping those traced throughout (DBG-14, ADR 0764).
%%
%%   calls     (C-20, ADRs 0642, 0643) one session per call trace: meta patterns on the
%%             traced functions (no process flags: setting `call` on every process cost every
%%             request ~0.25 ms, traced or not), `exception_trace` with a
%%             `{message, {Id, caller_line}}` tag (tail loops: calls only). Bounded entries (args, return or exception, caller, timing) rendered to
%%             previews as they arrive; stops by itself after N calls (waiting up to
%%             ?DRAIN_MS for the last calls' returns), after T ms, above a call rate or a
%%             backlog. Readers long-poll by revision (calls_read/5).
%%
%% Crash events come from a logger handler (iridis_dbg_crash, nothing to pay until something
%% crashes) and, for processes whose history is recorded, from a monitor; both are merged for
%% ?MERGE_MS, so a crash is one event with its reason, stack, last message and history.
%%
%% History, raise notices and crash events: OTP 29+ (the debug agent starts the engine).
%% Call traces: OTP 27+ (trace sessions), in any VM with the runtime helper, without `+D`
%% (iridis_helper_live starts its own engine, registered under another name). Compiled
%% with OTP 27.
-module(iridis_dbg_trace).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

%% The API (ADR 0603): a trace engine with no tie to the debugger's agent beyond `Agent`, the
%% pid whose exit ends it and that its events name. C-20 (tracing in the running app) starts
%% one the same way. Asynchronous: `From = {ReplyTo, Tag}` gets `{iridis_dbg_reply, Tag, R}`;
%% events go to `Owner` as `{iridis_dbg_event, Agent, {raised | crashed | history_stopped, Map}}`.
-export([start/3, start/4, stop/2, options/2, policy/2, history_start/3, history_stop/3,
         history/5, raise_stopped/3]).
%% Call traces (C-20; ADR 0642).
-export([calls_start/3, calls_stop/3, calls_read/6]).
-export([init/5]).

-define(NAME, iridis_dbg_trace).
-define(RING, 1000).
-define(MAX_RECORDED, 16).
-define(MAX_KEPT, 64).
%% History events a second before recording stops; backlog checked every ?CHECK_EVERY.
-define(MAX_RATE, 50000).
-define(MAX_BACKLOG, 20000).
-define(CHECK_EVERY, 1024).
-define(MAX_RETURNS, 1000).
-define(MAX_NOTICES, 20).
-define(DEDUPE_MS, 2000).
-define(MERGE_MS, 100).
%% New and reloaded modules are armed on this tick: a scan of the loaded modules' MD5s
%% (erlang:loaded/0, about 0.4 ms for 1,300 modules; code:all_loaded/0 costs 4 ms). The raise
%% session also arms them as they load (on_load, ADR 0651).
-define(TICK_MS, 1000).
%% The raise session's pattern: no call message, an exception_from (and a return_from).
-define(RAISE_MS, [{'_', [], [{message, false}, {exception_trace}]}]).
%% Crash events carry the last events of the history.
-define(CRASH_HISTORY, 200).
-define(PREVIEW, 160).
%% Call traces (ADR 0642): at most this many at once, finished ones kept for reading, and the
%% bounds a request is clamped to.
-define(MAX_CALL_TRACES, 4).
-define(KEEP_FINISHED, 8).
-define(MAX_CALLS, 1000).
-define(MAX_CALLS_MS, 300000).
-define(MAX_CALLS_RATE, 5000).
-define(CALLS_PREVIEW, 480).
%% After the N-th call: how long the last calls' returns are waited for.
-define(DRAIN_MS, 1000).
%% A reader's answer waits this long for more changes (one answer per burst).
-define(COALESCE_MS, 20).
%% Trace messages waiting in the engine's mailbox before every call trace stops.
-define(CALLS_BACKLOG, 20000).
-define(CALLS_CHECK_EVERY, 256).

-record(h, {
    agent :: pid(),
    owner :: pid(),
    secret :: fun(),
    policy = #{root => undefined, packages => []} :: map(),
    %% history session, or undefined when nothing is recorded
    hist = undefined :: term(),
    %% Module => MD5 traced in the history session
    hist_mods = #{} :: map(),
    %% Pid => #{mon, ring => queue, n => total, seq => last, depth}
    rec = #{} :: map(),
    %% Pid => ring of a process no longer recorded (stopped or dead), at most ?MAX_KEPT
    kept = #{} :: map(),
    kept_order = [] :: [pid()],
    %% {Second, Count} of history events
    rate = {0, 0} :: {integer(), non_neg_integer()},
    events = 0 :: non_neg_integer(),
    %% raise session, or undefined when raise notices are off
    raise = undefined :: term(),
    %% Module => {MD5, [{F, A}] traced}: every module the raise session has narrowed
    raise_mods = #{} :: map(),
    %% {M, F, A} => {Second, Returns}; untraced ones => true
    returns = #{} :: map(),
    %% Pid => {Reason, ms}: the last exception noticed (or paused at) per process
    seen = #{} :: map(),
    notices = {0, 0} :: {integer(), non_neg_integer()},
    crash = false :: boolean(),
    %% Pid => #{info, timer, down}: a crash being merged
    crashes = #{} :: map(),
    %% Module => {MD5, Project :: boolean(), Analysis}
    cache = #{} :: map(),
    tick = undefined :: reference() | undefined,
    %% Call traces (ADR 0642): Id => trace map (calls_new/4); Pid => stack of
    %% {Id, {M, F, A}, Seq | ignore, Ts} for calls whose return is awaited.
    calls = #{} :: map(),
    stacks = #{} :: map(),
    calls_next = 1 :: pos_integer(),
    calls_msgs = 0 :: non_neg_integer()
}).

-spec start(pid(), pid(), fun()) -> {ok, pid()} | {error, term()}.
start(Agent, Owner, Secret) ->
    start(Agent, Owner, Secret, #{}).

%% Opts: `name` (default iridis_dbg_trace), the name the engine registers under: a VM can
%% run the debugger's engine and C-20's side by side, each with its own sessions.
-spec start(pid(), pid(), fun(), map()) -> {ok, pid()} | {error, term()}.
start(Agent, Owner, Secret, Opts) ->
    Ref = make_ref(),
    Name = maps:get(name, Opts, ?NAME),
    {Pid, MRef} = spawn_monitor(?MODULE, init, [Agent, Owner, Secret, Name, {self(), Ref}]),
    receive
        {Ref, Reply} ->
            erlang:demonitor(MRef, [flush]),
            case Reply of
                ok -> {ok, Pid};
                Error -> Error
            end;
        {'DOWN', MRef, process, Pid, Reason} ->
            {error, {trace_down, Reason}}
    after 5000 ->
        exit(Pid, kill),
        erlang:demonitor(MRef, [flush]),
        {error, trace_timeout}
    end.

%% Ends the recorder started by Agent (its trace sessions are destroyed).
-spec stop(pid(), pid()) -> ok.
stop(T, Agent) ->
    T ! {stop, Agent},
    ok.

%% Options: raise_notices, crash_events (booleans).
-spec options(pid(), map()) -> ok.
options(T, Opts) ->
    T ! {options, Opts},
    ok.

%% Which modules and processes are the project's: #{root, packages} (the step policy's).
-spec policy(pid(), map()) -> ok.
policy(T, Policy) ->
    T ! {policy, Policy},
    ok.

%% Record the call history of Pids (local, at most 16 at a time): {ok, #{recording => [Pid]}}.
-spec history_start(pid(), [pid()], {pid(), term()}) -> ok.
history_start(T, Pids, {ReplyTo, Tag}) ->
    T ! {history_start, Pids, ReplyTo, Tag},
    ok.

%% Stop recording Pids (or all); their rings stay readable.
-spec history_stop(pid(), [pid()] | all, {pid(), term()}) -> ok.
history_stop(T, Which, {ReplyTo, Tag}) ->
    T ! {history_stop, Which, ReplyTo, Tag},
    ok.

%% A page of Pid's history: up to Lim events before sequence number Before (or latest).
-spec history(pid(), pid(), integer() | latest, pos_integer(), {pid(), term()}) -> ok.
history(T, Pid, Before, Lim, {ReplyTo, Tag}) ->
    T ! {history, Pid, Before, Lim, ReplyTo, Tag},
    ok.

%% Pid stopped at a raise (a breakpoint did): skip the notice its frames would give.
-spec raise_stopped(pid(), pid(), term()) -> ok.
raise_stopped(T, Pid, Reason) ->
    T ! {raise_stopped, Pid, Reason},
    ok.

%% Call trace Spec (ADR 0642): #{module, function ('_' for the module), arity ('_' for
%% any), max_calls, max_ms, max_rate, preview}. {ok, #{id, functions, loops, setup_us}}.
-spec calls_start(pid(), map(), {pid(), term()}) -> ok.
calls_start(T, Spec, {ReplyTo, Tag}) ->
    T ! {calls_start, Spec, ReplyTo, Tag},
    ok.

%% Stops call trace Id (its entries stay readable): {ok, Summary}.
-spec calls_stop(pid(), pos_integer(), {pid(), term()}) -> ok.
calls_stop(T, Id, {ReplyTo, Tag}) ->
    T ! {calls_stop, Id, ReplyTo, Tag},
    ok.

%% Entries of call trace Id changed after revision After (new calls, and calls that
%% returned since), at most Lim, oldest change first. With none yet and the trace running,
%% the answer waits up to Wait ms for some (then ?COALESCE_MS more, so a burst is one
%% answer). {ok, #{id, rev, more, entries, state, reason, calls, ...}}.
-spec calls_read(pid(), pos_integer(), non_neg_integer(), pos_integer(), non_neg_integer(),
                 {pid(), term()}) -> ok.
calls_read(T, Id, After, Lim, Wait, {ReplyTo, Tag}) ->
    T ! {calls_read, Id, After, Lim, Wait, ReplyTo, Tag},
    ok.

-spec init(pid(), pid(), fun(), atom(), {pid(), reference()}) -> ok.
init(Agent, Owner, Secret, Name, {Parent, Ref}) ->
    process_flag(message_queue_data, off_heap),
    %% Low priority: a traced process's trace messages make this process runnable in the
    %% traced process's run queue, ahead of whoever it answers next; at normal priority the
    %% history's previews were paid by the traced call's caller (+10 µs a call, ADR 0605).
    %% Under sustained load the backlog guard stops recording instead.
    process_flag(priority, low),
    _ = put(iridis_dbg_secret, Secret),
    case ?TRY(register(Name, self())) of
        true ->
            erlang:monitor(process, Agent),
            Parent ! {Ref, ok},
            loop(arm(#h{agent = Agent, owner = Owner, secret = Secret}));
        _ ->
            Parent ! {Ref, {error, already_running}},
            ok
    end.

loop(H0) ->
    receive
        Msg ->
            case ?TRY(handle(Msg, H0)) of
                stop -> ok;
                #h{} = H -> loop(H);
                _ -> loop(H0)
            end
    end.

arm(#h{tick = undefined} = H) ->
    H#h{tick = erlang:start_timer(?TICK_MS, self(), tick)};
arm(H) ->
    H.

%% Call trace events, then the history's: they are the bulk. Which session sent an event is
%% told by its shape, never guessed (DBG-14, ADR 0761): call traces' meta events carry
%% `{Mega, Sec, Micro}` timestamps (and calls their trace's Id), the history's are integers
%% (`monotonic_timestamp`), and raise notices have none (`{trace, ...}`).
handle({trace_ts, Pid, call, {M, F, Args}, {Id, Caller}, Ts}, H) when is_integer(Id) ->
    calls_guard(calls_call(Id, Pid, {M, F, length(Args)}, Args, Caller, Ts, H));
handle({trace_ts, Pid, return_from, MFA, Value, Ts}, H) when is_tuple(Ts) ->
    calls_guard(calls_return(Pid, MFA, {return, Value}, Ts, H));
handle({trace_ts, Pid, exception_from, MFA, {Class, Value}, Ts}, H) when is_tuple(Ts) ->
    calls_guard(calls_return(Pid, MFA, {exception, Class, Value}, Ts, H));
handle({trace_ts, Pid, call, {M, F, Args}, Ts}, H) ->
    history(Pid, Ts, call, {M, F, length(Args)}, Args, H);
handle({trace_ts, Pid, return_from, MFA, Value, Ts}, H) ->
    history(Pid, Ts, return, MFA, Value, H);
handle({trace_ts, Pid, exception_from, MFA, {Class, Value}, Ts}, H) ->
    history(Pid, Ts, exception, MFA, {Class, Value}, H);
handle({trace, _Pid, return_from, MFA, _Value}, H) ->
    returned(MFA, H);
handle({trace, Pid, exception_from, MFA, {Class, Value}}, H) ->
    notice(Pid, MFA, Class, Value, H);
handle({raise_stopped, Pid, Reason}, H) ->
    H#h{seen = (H#h.seen)#{Pid => {Reason, now_ms()}}};
handle({iridis_dbg_crash, Pid, Info}, H) ->
    crash_report(Pid, Info, H);
handle({'DOWN', _, process, Agent, _}, #h{agent = Agent} = H) ->
    shutdown(H);
handle({'DOWN', MRef, process, Pid, Reason}, H) ->
    down(MRef, Pid, Reason, H);
handle({timeout, _, {crash, Pid}}, H) ->
    emit_crash(Pid, H);
handle({timeout, Ref, tick}, #h{tick = Ref} = H) ->
    arm(tick(H#h{tick = undefined}));
handle({options, Opts}, H) ->
    H1 = case maps:find(crash_events, Opts) of
             {ok, true} -> crash_on(H);
             {ok, false} -> crash_off(H);
             error -> H
         end,
    case maps:find(raise_notices, Opts) of
        {ok, true} -> raise_on(H1);
        {ok, false} -> raise_off(H1);
        error -> H1
    end;
handle({policy, Policy}, H) ->
    H1 = H#h{policy = Policy, cache = #{}},
    case H1#h.crash of
        true -> crash_on(H1);
        false -> H1
    end;
handle({history_start, Pids, ReplyTo, Tag}, H) ->
    {Reply, H1} = history_start(Pids, H),
    reply(ReplyTo, Tag, Reply),
    H1;
handle({history_stop, Which, ReplyTo, Tag}, H) ->
    {Reply, H1} = history_stop(Which, H),
    reply(ReplyTo, Tag, Reply),
    H1;
handle({history, Pid, Before, Lim, ReplyTo, Tag}, H) ->
    reply(ReplyTo, Tag, history_page(Pid, Before, Lim, H)),
    H;
handle({calls_start, Spec, ReplyTo, Tag}, H) ->
    {Reply, H1} = calls_new(Spec, H),
    reply(ReplyTo, Tag, Reply),
    H1;
handle({calls_stop, Id, ReplyTo, Tag}, H) ->
    case maps:find(Id, H#h.calls) of
        {ok, C} ->
            H1 = calls_finish(Id, stopped, H),
            reply(ReplyTo, Tag, {ok, calls_summary(maps:get(Id, H1#h.calls, C))}),
            H1;
        error ->
            reply(ReplyTo, Tag, {error, not_found}),
            H
    end;
handle({calls_read, Id, After, Lim, Wait, ReplyTo, Tag}, H) ->
    calls_read_1(Id, After, Lim, Wait, {ReplyTo, Tag}, H);
handle({timeout, _, {calls_time, Id}}, H) ->
    calls_finish(Id, time, H);
handle({timeout, _, {calls_drain, Id}}, H) ->
    calls_finish(Id, calls, H);
handle({timeout, _, {calls_flush, Id}}, H) ->
    calls_flush(Id, H);
handle({timeout, _, {calls_wait, Id, Ref}}, H) ->
    calls_wait_expired(Id, Ref, H);
handle({stop, Agent}, #h{agent = Agent} = H) ->
    shutdown(H);
handle(_, H) ->
    H.

reply(ReplyTo, Tag, Result) ->
    ReplyTo ! {iridis_dbg_reply, Tag, Result},
    ok.

event(Kind, Map, #h{owner = Owner, agent = Agent}) ->
    Owner ! {iridis_dbg_event, Agent, {Kind, Map}},
    ok.

shutdown(H) ->
    _ = H#h.crash andalso crash_off(H),
    [?TRY(trace:session_destroy(S)) || S <- [H#h.hist, H#h.raise], S =/= undefined],
    [?TRY(trace:session_destroy(S)) || #{session := S} <- maps:values(H#h.calls),
                                        S =/= undefined],
    stop.

now_ms() ->
    erlang:monotonic_time(millisecond).

second() ->
    erlang:monotonic_time(second).

%% ---------------------------------------------------------------------------------------
%% Project modules

%% Loaded project modules, with their analysis (iridis_dbg_beam:analyse/1), cached by MD5.
project_modules(H) ->
    Policy = H#h.policy,
    lists:foldl(
      fun(M, {Acc, Cache}) ->
              Md5 = ?TRY(erlang:get_module_info(M, md5)),
              case maps:find(M, H#h.cache) of
                  {ok, {Md5, false, _} = E} ->
                      {Acc, Cache#{M => E}};
                  {ok, {Md5, true, An} = E} ->
                      {[{M, Md5, An} | Acc], Cache#{M => E}};
                  _ ->
                      case iridis_dbg_beam:project_module(M, Policy) of
                          false ->
                              {Acc, Cache#{M => {Md5, false, none}}};
                          true ->
                              An = iridis_dbg_beam:analyse(M),
                              {[{M, Md5, An} | Acc], Cache#{M => {Md5, true, An}}}
                      end
              end
      end, {[], #{}}, erlang:loaded()).

%% Compiled with `beam_debug_info` (instrumented by the agent): it has breakable lines.
instrumented(M) ->
    case ?TRY(erl_debugger:breakpoints(M)) of
        {ok, ByFun} -> lists:any(fun(Ls) -> map_size(Ls) > 0 end, maps:values(ByFun));
        _ -> false
    end.

tick(H00) ->
    H0 = calls_tick(H00),
    H1 = case H0#h.hist of
             undefined -> H0;
             _ -> hist_patterns(H0)
         end,
    H2 = case H1#h.raise of
             undefined -> H1;
             _ -> raise_patterns(H1)
         end,
    {S, _} = H2#h.rate,
    Now = now_ms(),
    Seen = maps:filter(fun(_, {_, T}) -> Now - T < ?DEDUPE_MS end, H2#h.seen),
    Returns = maps:filter(fun(_, true) -> true;
                             (_, {Sec, _}) -> Sec >= S - 1
                          end, H2#h.returns),
    H2#h{seen = Seen, returns = Returns}.

%% ---------------------------------------------------------------------------------------
%% History

history_start(Pids, H0) ->
    T0 = erlang:monotonic_time(microsecond),
    Live = [P || P <- Pids, is_process_alive(P), P =/= self(), P =/= H0#h.agent],
    case map_size(maps:without(Live, H0#h.rec)) + length(Live) > ?MAX_RECORDED of
        true ->
            {{error, too_many}, H0};
        false ->
            H1 = case H0#h.hist of
                     undefined ->
                         S = trace:session_create(iridis_dbg_history, self(), []),
                         hist_patterns(H0#h{hist = S, hist_mods = #{}});
                     _ ->
                         H0
                 end,
            S1 = H1#h.hist,
            Rec = lists:foldl(
                    fun(P, Acc) when is_map_key(P, Acc) -> Acc;
                       (P, Acc) ->
                            _ = ?TRY(trace:process(S1, P, true, [call, monotonic_timestamp])),
                            {Ring, N, Seq} = case maps:find(P, H1#h.kept) of
                                                 {ok, #{ring := R0, n := N0, seq := Q0}} -> {R0, N0, Q0};
                                                 error -> {queue:new(), 0, 0}
                                             end,
                            Acc#{P => #{mon => erlang:monitor(process, P), ring => Ring, n => N,
                                        seq => Seq, depth => 0}}
                    end, H1#h.rec, Live),
            Kept = maps:without(Live, H1#h.kept),
            H2 = H1#h{rec = Rec, kept = Kept, kept_order = H1#h.kept_order -- Live},
            {{ok, #{recording => maps:keys(Rec), modules => map_size(H2#h.hist_mods),
                    setup_us => erlang:monotonic_time(microsecond) - T0}}, H2}
    end.

hist_patterns(H) ->
    {Mods, Cache} = project_modules(H),
    S = H#h.hist,
    Old = H#h.hist_mods,
    New = lists:foldl(
            fun({M, Md5, An}, Acc) ->
                    case maps:get(M, Old, none) of
                        Md5 -> Acc#{M => Md5};
                        _ ->
                            Loops = case An of
                                        {ok, _, L} -> L;
                                        _ -> []
                                    end,
                            _ = ?TRY(trace:function(S, {M, '_', '_'},
                                                    [{'_', [], [{exception_trace}]}], [local])),
                            [?TRY(trace:function(S, {M, F, A}, [{'_', [], []}], [local]))
                             || {F, A} <- Loops],
                            %% Generated reflection (Logger and the runtime call these while a
                            %% process crashes): noise in a history.
                            [?TRY(trace:function(S, {M, F, A}, false, [local]))
                             || {F, A} <- [{module_info, 0}, {module_info, 1}, {'__info__', 1}]],
                            Acc#{M => Md5}
                    end
            end, #{}, Mods),
    H#h{hist_mods = New, cache = Cache}.

history_stop(Which, H0) ->
    Pids = case Which of
               all -> maps:keys(H0#h.rec);
               L -> [P || P <- L, is_map_key(P, H0#h.rec)]
           end,
    H1 = lists:foldl(fun(P, Acc) -> unrecord(P, Acc) end, H0, Pids),
    {{ok, #{stopped => Pids, recording => maps:keys(H1#h.rec)}}, maybe_close(H1)}.

unrecord(P, H) ->
    case maps:take(P, H#h.rec) of
        {#{mon := Mon} = R, Rec} ->
            erlang:demonitor(Mon, [flush]),
            _ = ?TRY(trace:process(H#h.hist, P, false, [call, monotonic_timestamp])),
            keep(P, R, H#h{rec = Rec});
        error ->
            H
    end.

keep(P, R, H) ->
    Order = [P | lists:delete(P, H#h.kept_order)],
    {Order1, Drop} = case length(Order) > ?MAX_KEPT of
                         true -> lists:split(?MAX_KEPT, Order);
                         false -> {Order, []}
                     end,
    H#h{kept = maps:without(Drop, (H#h.kept)#{P => maps:remove(mon, R)}), kept_order = Order1}.

maybe_close(#h{rec = Rec, hist = S} = H) when map_size(Rec) =:= 0, S =/= undefined ->
    _ = ?TRY(trace:session_destroy(S)),
    H#h{hist = undefined, hist_mods = #{}};
maybe_close(H) ->
    H.

history(Pid, Ts, Kind, MFA, Data, H0) ->
    case maps:find(Pid, H0#h.rec) of
        {ok, #{ring := Ring0, n := N, seq := Seq, depth := D} = R} ->
            {D1, Depth} = case Kind of
                              call -> {D + 1, D};
                              _ -> {max(0, D - 1), max(0, D - 1)}
                          end,
            Preview = case Kind of
                          call -> args_preview(Data);
                          return -> iridis_dbg_beam:preview(Data, ?PREVIEW);
                          exception -> exception_preview(Data)
                      end,
            Ev = {Seq + 1, Ts, Kind, MFA, Depth, Preview},
            Ring1 = queue:in(Ev, Ring0),
            Ring = case N >= ?RING of
                       true -> queue:drop(Ring1);
                       false -> Ring1
                   end,
            H = H0#h{rec = (H0#h.rec)#{Pid := R#{ring := Ring, n := N + 1, seq := Seq + 1,
                                                  depth := D1}}},
            guard_rate(H);
        error ->
            H0
    end.

args_preview(Args) ->
    Inner = iridis_dbg_beam:preview(Args, ?PREVIEW),
    %% `[a, b]` -> `(a, b)`
    case Inner of
        <<"[", Rest/binary>> when byte_size(Rest) > 0 ->
            case binary:last(Rest) of
                $] -> <<"(", (binary:part(Rest, 0, byte_size(Rest) - 1))/binary, ")">>;
                _ -> <<"(", Rest/binary>>
            end;
        _ -> Inner
    end.

exception_preview({Class, Value}) ->
    <<(atom_to_binary(Class, utf8))/binary, " ", (iridis_dbg_beam:preview(Value, ?PREVIEW))/binary>>.

guard_rate(#h{events = E} = H) ->
    Sec = second(),
    Rate = case H#h.rate of
               {Sec, C} -> {Sec, C + 1};
               _ -> {Sec, 1}
           end,
    H1 = H#h{rate = Rate, events = E + 1},
    Over = element(2, Rate) > ?MAX_RATE
        orelse ((E + 1) rem ?CHECK_EVERY =:= 0 andalso
                element(2, erlang:process_info(self(), message_queue_len)) > ?MAX_BACKLOG),
    case Over of
        true ->
            Pids = maps:keys(H1#h.rec),
            H2 = lists:foldl(fun(P, Acc) -> unrecord(P, Acc) end, H1, Pids),
            event(history_stopped, #{pids => Pids, reason => overload,
                                     rate => element(2, Rate)}, H2),
            maybe_close(H2);
        false ->
            H1
    end.

%% Page of Pid's history: up to Lim events before sequence number Before (or the latest),
%% oldest first.
history_page(Pid, Before, Lim, H) ->
    {R, Recording} = case maps:find(Pid, H#h.rec) of
                         {ok, R0} -> {R0, true};
                         error -> {maps:get(Pid, H#h.kept, none), false}
                     end,
    case R of
        none ->
            {ok, #{pid => Pid, total => 0, events => [], more => false, recording => false}};
        #{ring := Ring, n := N} ->
            All = queue:to_list(Ring),
            Eligible = case Before of
                           latest -> All;
                           B -> [E || E <- All, element(1, E) < B]
                       end,
            Len = length(Eligible),
            Page = lists:nthtail(max(0, Len - Lim), Eligible),
            {ok, #{pid => Pid, total => N, kept => queue:len(Ring), recording => Recording,
                   more => Len > Lim, events => [event_view(E) || E <- Page]}}
    end.

event_view({Seq, Ts, Kind, MFA, Depth, Preview}) ->
    #{seq => Seq, t => Ts, kind => Kind, mfa => MFA, depth => Depth, preview => Preview}.

ring_tail(Pid, H) ->
    R = case maps:find(Pid, H#h.rec) of
            {ok, R0} -> R0;
            error -> maps:get(Pid, H#h.kept, none)
        end,
    case R of
        #{ring := Ring, n := N} ->
            All = queue:to_list(Ring),
            {[event_view(E) || E <- lists:nthtail(max(0, length(All) - ?CRASH_HISTORY), All)], N};
        none ->
            {[], 0}
    end.

%% ---------------------------------------------------------------------------------------
%% Raise notices

raise_on(#h{raise = undefined} = H) ->
    S = trace:session_create(iridis_dbg_raise, self(), []),
    _ = ?TRY(trace:process(S, all, true, [call, arity])),
    %% Never the recorder: what it calls (beam_disasm on a first analysis) must not trace back
    %% to it.
    _ = ?TRY(trace:process(S, self(), false, [call, arity])),
    %% Modules loaded from now on: traced in full by the loader, before their code runs
    %% (ADR 0651); raise_known/2 narrows each at its first event.
    _ = ?TRY(trace:function(S, on_load, ?RAISE_MS, [local])),
    raise_patterns(H#h{raise = S, raise_mods = #{}, returns = #{}});
raise_on(H) ->
    H.

raise_off(#h{raise = undefined} = H) ->
    H;
raise_off(#h{raise = S} = H) ->
    _ = ?TRY(trace:session_destroy(S)),
    H#h{raise = undefined, raise_mods = #{}}.

%% On the tick: project modules loaded or reloaded since their last narrowing.
raise_patterns(H0) ->
    {Mods, Cache} = project_modules(H0),
    lists:foldl(
      fun({M, Md5, An}, H) ->
              case maps:find(M, H#h.raise_mods) of
                  {ok, {Md5, _}} -> H;
                  _ -> raise_narrow(M, Md5, true, An, H)
              end
      end, H0#h{cache = Cache}, Mods).

%% The raising functions of the code of M now loaded, narrowing it first if this is its
%% first event since it loaded (the loader traced every function: on_load).
raise_known(M, H0) ->
    Md5 = ?TRY(erlang:get_module_info(M, md5)),
    case maps:find(M, H0#h.raise_mods) of
        {ok, {Md5, Keep}} ->
            {Keep, H0};
        _ ->
            {Project, An, Cache} = classify(M, Md5, H0),
            H = raise_narrow(M, Md5, Project, An, H0#h{cache = Cache}),
            {_, Keep} = maps:get(M, H#h.raise_mods),
            {Keep, H}
    end.

%% Whether M is the project's, with its analysis, from the cache or worked out once.
classify(M, Md5, #h{cache = Cache} = H) ->
    case maps:find(M, Cache) of
        {ok, {Md5, Project, An}} ->
            {Project, An, Cache};
        _ ->
            case iridis_dbg_beam:project_module(M, H#h.policy) of
                true ->
                    An = iridis_dbg_beam:analyse(M),
                    {true, An, Cache#{M => {Md5, true, An}}};
                false ->
                    {false, none, Cache#{M => {Md5, false, none}}}
            end
    end.

%% Only the uninstrumented project module's own raising functions stay traced (not those
%% that loop by tail calls or return too often). Everything else is untraced, after the
%% kept ones are traced: the loader may have traced every function.
raise_narrow(M, Md5, Project, An, H) ->
    S = H#h.raise,
    Keep = case {Project andalso not instrumented(M), An} of
               {true, {ok, Raises, Loops}} ->
                   [{F, A} || {F, A} <- Raises -- Loops, not is_map_key({M, F, A}, H#h.returns)];
               _ ->
                   []
           end,
    narrow_patterns(S, M, Keep),
    H#h{raise_mods = (H#h.raise_mods)#{M => {Md5, Keep}}}.

%% Never a moment with a kept function untraced (DBG-14, ADR 0764): untracing the module and
%% then tracing the kept ones again left them untraced for as long as the second call took
%% (it waits for every scheduler), and a raise in that window had no notice. So the kept
%% functions are traced first and the others untraced one by one, only those still traced
%% (the loader's on_load pattern traced them all). Nothing to keep: the module at once.
narrow_patterns(S, M, []) ->
    _ = ?TRY(trace:function(S, {M, '_', '_'}, false, [local])),
    ok;
narrow_patterns(S, M, Keep) ->
    [?TRY(trace:function(S, {M, F, A}, ?RAISE_MS, [local])) || {F, A} <- Keep],
    Fs = case ?TRY(erlang:get_module_info(M, functions)) of
             L when is_list(L) -> L;
             _ -> []
         end,
    [?TRY(trace:function(S, {M, F, A}, false, [local]))
     || {F, A} <- Fs -- Keep, traced(S, {M, F, A})],
    ok.

traced(S, MFA) ->
    case ?TRY(trace:info(S, MFA, traced)) of
        {traced, local} -> true;
        {traced, global} -> true;
        _ -> false
    end.

%% A traced function returned normally: counted; one that returns too often is untraced.
returned({M, F, A} = MFA, H0) ->
    {Keep, H} = raise_known(M, H0),
    case lists:member({F, A}, Keep) of
        true -> count_return(MFA, H);
        %% Traced by the loader only, and untraced now.
        false -> H
    end;
returned(_, H) ->
    H.

count_return(MFA, H) ->
    Sec = second(),
    case maps:get(MFA, H#h.returns, {Sec, 0}) of
        true ->
            H;
        {Sec, N} when N >= ?MAX_RETURNS ->
            _ = ?TRY(trace:function(H#h.raise, MFA, false, [local])),
            H#h{returns = (H#h.returns)#{MFA => true}};
        {Sec, N} ->
            H#h{returns = (H#h.returns)#{MFA => {Sec, N + 1}}};
        _ ->
            H#h{returns = (H#h.returns)#{MFA => {Sec, 1}}}
    end.

%% An exception left a traced function: a notice when that function raises itself (a frame
%% the loader traced that the exception only passed through, or a module not the project's,
%% is not one).
notice(Pid, {M, F, A} = MFA, Class, Value, H0) ->
    {Keep, H} = raise_known(M, H0),
    case lists:member({F, A}, Keep) of
        true -> notice_1(Pid, MFA, Class, Value, H);
        false -> H
    end;
notice(_, _, _, _, H) ->
    H.

notice_1(Pid, MFA, Class, Value, H) ->
    Now = now_ms(),
    Dup = case maps:find(Pid, H#h.seen) of
              {ok, {V, T}} -> V =:= Value andalso Now - T < ?DEDUPE_MS;
              error -> false
          end,
    Sec = second(),
    {S0, C0} = H#h.notices,
    Count = case S0 of
                Sec -> C0;
                _ -> 0
            end,
    H1 = H#h{seen = (H#h.seen)#{Pid => {Value, Now}}},
    case Dup orelse Count >= ?MAX_NOTICES of
        true ->
            H1;
        false ->
            {Kind, Msg} = iridis_dbg_beam:exception(Class, Value),
            event(raised, #{pid => Pid, mfa => MFA, class => Class,
                            kind => Kind, message => Msg,
                            preview => iridis_dbg_beam:preview(Value),
                            registered_name => registered_name(Pid),
                            t => os:system_time(nanosecond)}, H1),
            H1#h{notices = {Sec, Count + 1}}
    end.

registered_name(P) ->
    case ?TRY(erlang:process_info(P, registered_name)) of
        {registered_name, N} when is_atom(N) -> N;
        _ -> undefined
    end.

%% ---------------------------------------------------------------------------------------
%% Crashes

crash_on(H) ->
    _ = iridis_dbg_crash:install(self(), H#h.policy),
    H#h{crash = true}.

crash_off(H) ->
    _ = iridis_dbg_crash:remove(self()),
    H#h{crash = false}.

%% A report from the logger handler (sent from the crashing process, before it exits).
crash_report(Pid, Info, #h{crash = true} = H) ->
    case maps:find(Pid, H#h.crashes) of
        {ok, C} ->
            H#h{crashes = (H#h.crashes)#{Pid := C#{info := maps:merge(maps:get(info, C), Info)}}};
        error ->
            Timer = erlang:start_timer(?MERGE_MS, self(), {crash, Pid}),
            H#h{crashes = (H#h.crashes)#{Pid => #{info => Info, timer => Timer}}}
    end;
crash_report(_, _, H) ->
    H.

down(MRef, Pid, Reason, H0) ->
    case maps:find(Pid, H0#h.rec) of
        {ok, #{mon := MRef}} ->
            H = unrecord_dead(Pid, H0),
            case abnormal(Reason) andalso H#h.crash of
                true ->
                    Info = #{reason => Reason, class => exit},
                    case maps:find(Pid, H#h.crashes) of
                        {ok, C} ->
                            %% The handler's report came first: it has more to say.
                            H#h{crashes = (H#h.crashes)#{Pid := C#{info := maps:merge(Info, maps:get(info, C))}}};
                        error ->
                            Timer = erlang:start_timer(?MERGE_MS, self(), {crash, Pid}),
                            H#h{crashes = (H#h.crashes)#{Pid => #{info => Info, timer => Timer}}}
                    end;
                false ->
                    H
            end;
        _ ->
            H0
    end.

unrecord_dead(Pid, H) ->
    case maps:take(Pid, H#h.rec) of
        {R, Rec} -> maybe_close(keep(Pid, R, H#h{rec = Rec}));
        error -> H
    end.

abnormal(normal) -> false;
abnormal(shutdown) -> false;
abnormal({shutdown, _}) -> false;
abnormal(_) -> true.

emit_crash(Pid, H) ->
    case maps:take(Pid, H#h.crashes) of
        {#{info := Info}, Crashes} ->
            {History, Total} = ring_tail(Pid, H),
            Reason = maps:get(reason, Info, undefined),
            Class = maps:get(class, Info, exit),
            {Kind, Msg} = iridis_dbg_beam:exception(Class, Reason),
            Ev = #{pid => Pid,
                   registered_name => maps:get(registered_name, Info, undefined),
                   initial_call => maps:get(initial_call, Info, undefined),
                   class => Class, kind => Kind, message => Msg,
                   reason => iridis_dbg_beam:preview(Reason),
                   stack => stack_view(maps:get(stack, Info, [])),
                   last_message => case maps:find(last_message, Info) of
                                       {ok, M} -> iridis_dbg_beam:preview(M);
                                       error -> undefined
                                   end,
                   source => maps:get(source, Info, monitor),
                   history => History, history_total => Total,
                   t => os:system_time(nanosecond)},
            event(crashed, Ev, H),
            H#h{crashes = Crashes};
        error ->
            H
    end.

stack_view(Stack) when is_list(Stack) ->
    [frame_view(F) || F <- lists:sublist(Stack, 32), is_tuple(F)];
stack_view(_) ->
    [].

frame_view({M, F, A, Loc}) when is_atom(M), is_atom(F) ->
    Arity = case A of
                N when is_integer(N) -> N;
                L when is_list(L) -> length(L)
            end,
    #{mfa => {M, F, Arity},
      file => case proplists:get_value(file, Loc) of
                  P when is_list(P) -> unicode:characters_to_binary(P);
                  _ -> undefined
              end,
      line => case proplists:get_value(line, Loc) of
                  Ln when is_integer(Ln) -> Ln;
                  _ -> undefined
              end};
frame_view(_) ->
    #{mfa => undefined, file => undefined, line => undefined}.

%% ---------------------------------------------------------------------------------------
%% Call traces (C-20; ADRs 0642, 0643)
%%
%% A trace map: #{id, session, module, function, arity, spec, patterns => [{F, A}],
%% loops => [{F, A}], md5, max, max_ms, max_rate, preview, state => running | draining |
%% stopped, reason, n (calls recorded), seen (calls seen, the drained ones too), rev,
%% entries => #{Seq => Entry}, log => gb_tree(Rev => Seq), rate => {Second, Count},
%% waiters => [{ReplyTo, Tag, After, Lim, Ref, Timer}], flush => Timer | undefined,
%% timer, started (monotonic ms), stopped_at, pending (recorded calls awaiting a return)}.

calls_new(Spec, H) ->
    T0 = erlang:monotonic_time(microsecond),
    Running = [I || I := #{state := S} <- H#h.calls, S =/= stopped],
    case length(Running) >= ?MAX_CALL_TRACES of
        true ->
            {{error, too_many}, H};
        false ->
            M = maps:get(module, Spec),
            F = maps:get(function, Spec, '_'),
            A = maps:get(arity, Spec, '_'),
            case calls_functions(M, F, A) of
                [] ->
                    {{error, no_function}, H};
                Funs ->
                    Id = H#h.calls_next,
                    Loops = case iridis_dbg_beam:analyse(M) of
                                {ok, _, L} -> [FA || FA <- L, lists:member(FA, Funs)];
                                _ -> []
                            end,
                    S = trace:session_create(iridis_calls, self(), []),
                    calls_arm(S, Id, M, Funs, Loops),
                    Max = clamp(maps:get(max_calls, Spec, 100), 1, ?MAX_CALLS),
                    MaxMs = clamp(maps:get(max_ms, Spec, 30000), 100, ?MAX_CALLS_MS),
                    C = #{id => Id, session => S, module => M, function => F, arity => A,
                          patterns => Funs, loops => Loops,
                          md5 => ?TRY(erlang:get_module_info(M, md5)),
                          max => Max, max_ms => MaxMs,
                          max_rate => clamp(maps:get(max_rate, Spec, 1000), 1, ?MAX_CALLS_RATE),
                          preview => clamp(maps:get(preview, Spec, ?CALLS_PREVIEW), 64, 4096),
                          state => running, reason => undefined, n => 0, seen => 0, rev => 0,
                          entries => #{}, log => gb_trees:empty(), rate => {0, 0},
                          waiters => [], flush => undefined, pending => 0,
                          timer => erlang:start_timer(MaxMs, self(), {calls_time, Id}),
                          started => now_ms(), stopped_at => undefined},
                    H1 = arm(H#h{calls = (H#h.calls)#{Id => C}, calls_next = Id + 1}),
                    {{ok, #{id => Id, functions => [{Fx, Ax} || {Fx, Ax} <- Funs],
                            loops => Loops, max_calls => Max, max_ms => MaxMs,
                            setup_us => erlang:monotonic_time(microsecond) - T0}},
                     calls_evict(H1)}
            end
    end.

clamp(V, Lo, Hi) when is_integer(V) -> max(Lo, min(Hi, V));
clamp(_, Lo, _) -> Lo.

%% The functions of a loaded module that a trace of {M, F, A} covers ('_' for any),
%% without generated reflection.
calls_functions(M, F, A) ->
    case ?TRY(M:module_info(functions)) of
        Fs when is_list(Fs) ->
            [{Fx, Ax} || {Fx, Ax} <- Fs,
                         F =:= '_' orelse Fx =:= F,
                         A =:= '_' orelse Ax =:= A,
                         not lists:member({Fx, Ax}, [{module_info, 0}, {module_info, 1},
                                                    {'__info__', 1}]),
                         not is_generated(Fx)];
        _ ->
            []
    end.

%% Compiler-generated functions (`-fun-…`, `-inlined-…`) are traced as part of their
%% parent's calls, never on their own.
is_generated(Name) ->
    case atom_to_binary(Name, utf8) of
        <<"-", _/binary>> -> true;
        _ -> false
    end.

%% The trace patterns, meta (ADR 0643): any process's calls are traced without trace flags on
%% the processes, so nothing else in the VM pays. Calls carry {Id, caller_line}; every
%% function's return or exception is traced, except tail loops (calls only: a return trace
%% would keep every iteration's frame, ADR 0605). Meta messages carry `erlang:now/0`-style
%% timestamps (µs).
calls_arm(S, Id, M, Funs, Loops) ->
    Tag = {message, {{Id, {caller_line}}}},
    [?TRY(trace:function(S, {M, Fx, Ax},
                         case lists:member({Fx, Ax}, Loops) of
                             true -> [{'_', [], [Tag]}];
                             false -> [{'_', [], [{exception_trace}, Tag]}]
                         end, [meta]))
     || {Fx, Ax} <- Funs],
    ok.

%% A trace timestamp in µs: {Mega, Sec, Micro} (meta, `timestamp`) or ns (monotonic).
ts_us({Mega, Sec, Micro}) -> (Mega * 1000000 + Sec) * 1000000 + Micro;
ts_us(Ns) when is_integer(Ns) -> Ns div 1000.

%% On the engine's tick: a traced module that was reloaded lost its patterns; arm it again
%% (its functions may have changed). Dead processes' awaited returns are dropped.
calls_tick(#h{calls = Cs} = H) when map_size(Cs) =:= 0 ->
    H;
calls_tick(H) ->
    Calls = maps:map(
              fun(_, #{state := stopped} = C) -> C;
                 (Id, #{module := M, md5 := Md5, session := S, function := F, arity := A} = C) ->
                      case ?TRY(erlang:get_module_info(M, md5)) of
                          Md5 -> C;
                          New when is_binary(New) ->
                              Funs = calls_functions(M, F, A),
                              Loops = case iridis_dbg_beam:analyse(M) of
                                          {ok, _, L} -> [FA || FA <- L, lists:member(FA, Funs)];
                                          _ -> []
                                      end,
                              calls_arm(S, Id, M, Funs, Loops),
                              C#{md5 := New, patterns := Funs, loops := Loops};
                          _ -> C
                      end
              end, H#h.calls),
    Stacks = maps:filter(fun(P, _) -> is_process_alive(P) end, H#h.stacks),
    H#h{calls = Calls, stacks = Stacks}.

calls_call(Id, Pid, MFA, Args, Caller, Ts, H) ->
    case maps:find(Id, H#h.calls) of
        {ok, #{state := running} = C0} ->
            Sec = second(),
            {Rate, C1} = case maps:get(rate, C0) of
                             {Sec, K} -> {K + 1, C0#{rate := {Sec, K + 1}}};
                             _ -> {1, C0#{rate := {Sec, 1}}}
                         end,
            case Rate > maps:get(max_rate, C1) of
                true ->
                    calls_finish(Id, rate, H#h{calls = (H#h.calls)#{Id := C1}});
                false ->
                    N = maps:get(n, C1) + 1,
                    Rev = maps:get(rev, C1) + 1,
                    Bytes = maps:get(preview, C1),
                    Returns = not lists:member(drop_mod(MFA), maps:get(loops, C1)),
                    E = #{seq => N, pid => Pid, mfa => MFA, t => ts_us(Ts) * 1000,
                          args => calls_args(Args, Bytes),
                          caller => caller_view(Caller),
                          result => case Returns of
                                        true -> pending;
                                        false -> untraced
                                    end,
                          us => undefined, rev => Rev},
                    C2 = C1#{n := N, seen := maps:get(seen, C1) + 1, rev := Rev,
                             entries := (maps:get(entries, C1))#{N => E},
                             log := gb_trees:insert(Rev, N, maps:get(log, C1)),
                             pending := maps:get(pending, C1) + case Returns of
                                                                     true -> 1;
                                                                     false -> 0
                                                                 end},
                    H1 = case Returns of
                             true -> push(Pid, {Id, MFA, N, Ts}, H);
                             false -> H
                         end,
                    C3 = calls_changed(Id, C2),
                    case N >= maps:get(max, C3) of
                        true -> calls_drain(Id, C3, H1);
                        false -> H1#h{calls = (H1#h.calls)#{Id := C3}}
                    end
            end;
        {ok, #{state := draining, loops := Loops} = C} ->
            %% After the N-th call: not recorded, but its return must not be taken for an
            %% outer recorded call's.
            C1 = C#{seen := maps:get(seen, C) + 1},
            H1 = H#h{calls = (H#h.calls)#{Id := C1}},
            case lists:member(drop_mod(MFA), Loops) of
                true -> H1;
                false -> push(Pid, {Id, MFA, ignore, Ts}, H1)
            end;
        _ ->
            H
    end.

drop_mod({_, F, A}) -> {F, A}.

push(Pid, Frame, #h{stacks = St} = H) ->
    H#h{stacks = St#{Pid => [Frame | maps:get(Pid, St, [])]}}.

calls_args(Args, Bytes) ->
    Inner = iridis_dbg_beam:preview(Args, Bytes),
    case Inner of
        <<"[", Rest/binary>> when byte_size(Rest) > 0 ->
            case binary:last(Rest) of
                $] -> <<"(", (binary:part(Rest, 0, byte_size(Rest) - 1))/binary, ")">>;
                _ -> <<"(", Rest/binary>>
            end;
        _ -> Inner
    end.

%% `caller_line`: {M, F, A, {File, Line}} (OTP 26+), or `undefined`.
caller_view({M, F, A, {File, Line}}) when is_atom(M), is_atom(F) ->
    #{mfa => {M, F, A},
      file => case File of
                  L when is_list(L) -> unicode:characters_to_binary(L);
                  B when is_binary(B) -> B;
                  _ -> undefined
              end,
      line => case Line of
                  N when is_integer(N) -> N;
                  _ -> undefined
              end};
caller_view({M, F, A, _}) when is_atom(M), is_atom(F) ->
    #{mfa => {M, F, A}, file => undefined, line => undefined};
caller_view({M, F, A}) when is_atom(M), is_atom(F) ->
    #{mfa => {M, F, A}, file => undefined, line => undefined};
caller_view(_) ->
    undefined.

%% A return or exception of a traced call: the innermost awaited call of the process (calls
%% nest strictly: traced returns keep their frames). One with no awaited call (its trace
%% stopped, or its process's stack was dropped) is nobody's.
calls_return(Pid, MFA, Result, Ts, H) ->
    case maps:get(Pid, H#h.stacks, []) of
        [{Id, MFA, Seq, T0} | Rest] ->
            Stacks = case Rest of
                         [] -> maps:remove(Pid, H#h.stacks);
                         _ -> (H#h.stacks)#{Pid := Rest}
                     end,
            H1 = H#h{stacks = Stacks},
            case {Seq, maps:find(Id, H1#h.calls)} of
                {ignore, _} -> H1;
                {_, {ok, #{entries := Es} = C}} when is_map_key(Seq, Es) ->
                    #{rev := Old} = E0 = maps:get(Seq, Es),
                    Rev = maps:get(rev, C) + 1,
                    Bytes = maps:get(preview, C),
                    E = E0#{result := result_view(Result, Bytes),
                            us := max(0, ts_us(Ts) - ts_us(T0)), rev := Rev},
                    Log = gb_trees:insert(Rev, Seq, gb_trees:delete_any(Old, maps:get(log, C))),
                    C1 = C#{entries := Es#{Seq := E}, rev := Rev, log := Log,
                            pending := max(0, maps:get(pending, C) - 1)},
                    C2 = calls_changed(Id, C1),
                    H2 = H1#h{calls = (H1#h.calls)#{Id := C2}},
                    case maps:get(state, C2) =:= draining andalso maps:get(pending, C2) =:= 0 of
                        true -> calls_finish(Id, calls, H2);
                        false -> H2
                    end;
                _ -> H1
            end;
        _ ->
            H
    end.

result_view({return, V}, Bytes) ->
    {return, iridis_dbg_beam:preview(V, Bytes)};
result_view({exception, Class, V}, Bytes) ->
    {Kind, Msg} = iridis_dbg_beam:exception(Class, V),
    {exception, Class, Kind, Msg, iridis_dbg_beam:preview(V, Bytes)}.

%% The N-th call was recorded: new calls are not, the awaited returns are, for ?DRAIN_MS.
calls_drain(Id, C, H) ->
    case maps:get(pending, C) of
        0 ->
            calls_finish(Id, calls, H#h{calls = (H#h.calls)#{Id := C}});
        _ ->
            erlang:start_timer(?DRAIN_MS, self(), {calls_drain, Id}),
            H#h{calls = (H#h.calls)#{Id := C#{state := draining}}}
    end.

%% Ends a call trace: its session goes (its patterns with it), its awaited returns are
%% dropped, its readers answered.
calls_finish(Id, Reason, H) ->
    case maps:find(Id, H#h.calls) of
        {ok, #{state := stopped}} ->
            H;
        {ok, #{session := S, timer := Timer} = C} ->
            _ = ?TRY(trace:session_destroy(S)),
            _ = erlang:cancel_timer(Timer),
            Stacks = maps:filtermap(
                       fun(_, Frames) ->
                               case [Fr || Fr <- Frames, element(1, Fr) =/= Id] of
                                   [] -> false;
                                   Keep -> {true, Keep}
                               end
                       end, H#h.stacks),
            C1 = C#{state := stopped, reason := Reason, session := undefined,
                    stopped_at := now_ms(), rev := maps:get(rev, C) + 1},
            calls_flush(Id, H#h{calls = (H#h.calls)#{Id := C1}, stacks = Stacks});
        error ->
            H
    end.

%% At most ?KEEP_FINISHED stopped traces are kept (the oldest go).
calls_evict(H) ->
    Done = lists:sort([I || I := #{state := stopped} <- H#h.calls]),
    case length(Done) > ?KEEP_FINISHED of
        true ->
            Drop = lists:sublist(Done, length(Done) - ?KEEP_FINISHED),
            H#h{calls = maps:without(Drop, H#h.calls)};
        false ->
            H
    end.

%% Every ?CALLS_CHECK_EVERY trace messages: a backlog stops every call trace.
calls_guard(#h{calls_msgs = N} = H) ->
    H1 = H#h{calls_msgs = N + 1},
    case (N + 1) rem ?CALLS_CHECK_EVERY =:= 0 andalso
         element(2, erlang:process_info(self(), message_queue_len)) > ?CALLS_BACKLOG of
        true ->
            lists:foldl(fun(Id, Acc) -> calls_finish(Id, overload, Acc) end, H1,
                        [I || I := #{state := S} <- H1#h.calls, S =/= stopped]);
        false ->
            H1
    end.

%% Something changed: readers get it within ?COALESCE_MS.
calls_changed(Id, #{waiters := [_ | _], flush := undefined} = C) ->
    C#{flush := erlang:start_timer(?COALESCE_MS, self(), {calls_flush, Id})};
calls_changed(_Id, C) ->
    C.

calls_flush(Id, H) ->
    case maps:find(Id, H#h.calls) of
        {ok, #{waiters := Ws, flush := F} = C} ->
            _ = is_reference(F) andalso erlang:cancel_timer(F),
            C1 = C#{waiters := [], flush := undefined},
            [begin
                 _ = erlang:cancel_timer(Timer),
                 reply(R, Tag, {ok, calls_page(C1, After, Lim)})
             end || {R, Tag, After, Lim, _Ref, Timer} <- Ws],
            H#h{calls = (H#h.calls)#{Id := C1}};
        error ->
            H
    end.

calls_read_1(Id, After, Lim0, Wait, {ReplyTo, Tag}, H) ->
    Lim = clamp(Lim0, 1, ?MAX_CALLS),
    case maps:find(Id, H#h.calls) of
        error ->
            reply(ReplyTo, Tag, {error, not_found}),
            H;
        {ok, #{rev := Rev, state := State} = C} when Rev > After; State =:= stopped; Wait =< 0 ->
            reply(ReplyTo, Tag, {ok, calls_page(C, After, Lim)}),
            H;
        {ok, C} ->
            Ref = make_ref(),
            Timer = erlang:start_timer(min(Wait, 10000), self(), {calls_wait, Id, Ref}),
            Ws = [{ReplyTo, Tag, After, Lim, Ref, Timer} | maps:get(waiters, C)],
            H#h{calls = (H#h.calls)#{Id := C#{waiters := Ws}}}
    end.

calls_wait_expired(Id, Ref, H) ->
    case maps:find(Id, H#h.calls) of
        {ok, #{waiters := Ws} = C} ->
            {Mine, Rest} = lists:partition(fun(W) -> element(5, W) =:= Ref end, Ws),
            [reply(R, Tag, {ok, calls_page(C, After, Lim)})
             || {R, Tag, After, Lim, _, _} <- Mine],
            H#h{calls = (H#h.calls)#{Id := C#{waiters := Rest}}};
        error ->
            H
    end.

%% Entries changed after revision After, oldest change first, at most Lim.
calls_page(C, After, Lim) ->
    It = gb_trees:iterator_from(After + 1, maps:get(log, C)),
    {Seqs, Last, More} = take_log(It, Lim, [], After),
    Es = maps:get(entries, C),
    Next = case More of
               true -> Last;
               false -> max(Last, maps:get(rev, C))
           end,
    (calls_summary(C))#{rev => Next, more => More,
                        entries => [entry_view(maps:get(S, Es)) || S <- Seqs],
                        %% Entries' `t` is Unix ns already (meta timestamps are system time).
                        offset_ns => 0}.

take_log(It, 0, Acc, Last) ->
    {lists:reverse(Acc), Last, gb_trees:next(It) =/= none};
take_log(It, N, Acc, Last) ->
    case gb_trees:next(It) of
        none -> {lists:reverse(Acc), Last, false};
        {Rev, Seq, It1} -> take_log(It1, N - 1, [Seq | Acc], Rev)
    end.

calls_summary(C) ->
    #{id => maps:get(id, C), module => maps:get(module, C), function => maps:get(function, C),
      arity => maps:get(arity, C), state => maps:get(state, C), reason => maps:get(reason, C),
      calls => maps:get(n, C), seen => maps:get(seen, C), max_calls => maps:get(max, C),
      max_ms => maps:get(max_ms, C), pending => maps:get(pending, C),
      elapsed_ms => case maps:get(stopped_at, C) of
                        undefined -> now_ms() - maps:get(started, C);
                        At -> At - maps:get(started, C)
                    end}.

entry_view(#{seq := Seq, pid := Pid, mfa := MFA, t := T, args := Args, caller := Caller,
             result := R, us := Us}) ->
    #{seq => Seq, pid => Pid, mfa => MFA, t => T, args => Args, caller => Caller,
      result => R, us => Us}.
