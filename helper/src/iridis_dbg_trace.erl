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
%%             ADR 0651).
%%
%% Crash events come from a logger handler (iridis_dbg_crash, nothing to pay until something
%% crashes) and, for processes whose history is recorded, from a monitor; both are merged for
%% ?MERGE_MS, so a crash is one event with its reason, stack, last message and history.
%%
%% OTP 29+ only (the agent starts it); compiled with OTP 27.
-module(iridis_dbg_trace).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

%% The API (ADR 0603): a trace engine with no tie to the debugger's agent beyond `Agent`, the
%% pid whose exit ends it and that its events name. C-20 (tracing in the running app) starts
%% one the same way. Asynchronous: `From = {ReplyTo, Tag}` gets `{iridis_dbg_reply, Tag, R}`;
%% events go to `Owner` as `{iridis_dbg_event, Agent, {raised | crashed | history_stopped, Map}}`.
-export([start/3, stop/2, options/2, policy/2, history_start/3, history_stop/3, history/5,
         raise_stopped/3]).
-export([init/4]).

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
    tick = undefined :: reference() | undefined
}).

-spec start(pid(), pid(), fun()) -> {ok, pid()} | {error, term()}.
start(Agent, Owner, Secret) ->
    Ref = make_ref(),
    {Pid, MRef} = spawn_monitor(?MODULE, init, [Agent, Owner, Secret, {self(), Ref}]),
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

-spec init(pid(), pid(), fun(), {pid(), reference()}) -> ok.
init(Agent, Owner, Secret, {Parent, Ref}) ->
    process_flag(message_queue_data, off_heap),
    %% Low priority: a traced process's trace messages make this process runnable in the
    %% traced process's run queue, ahead of whoever it answers next; at normal priority the
    %% history's previews were paid by the traced call's caller (+10 µs a call, ADR 0605).
    %% Under sustained load the backlog guard stops recording instead.
    process_flag(priority, low),
    _ = put(iridis_dbg_secret, Secret),
    case ?TRY(register(?NAME, self())) of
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

%% History events first: they are the bulk.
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
    _ = crash_off(H),
    [?TRY(trace:session_destroy(S)) || S <- [H#h.hist, H#h.raise], S =/= undefined],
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

tick(H0) ->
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
%% that loop by tail calls or return too often). Everything else is untraced first: the
%% loader may have traced every function.
raise_narrow(M, Md5, Project, An, H) ->
    S = H#h.raise,
    Keep = case {Project andalso not instrumented(M), An} of
               {true, {ok, Raises, Loops}} ->
                   [{F, A} || {F, A} <- Raises -- Loops, not is_map_key({M, F, A}, H#h.returns)];
               _ ->
                   []
           end,
    _ = ?TRY(trace:function(S, {M, '_', '_'}, false, [local])),
    [?TRY(trace:function(S, {M, F, A}, ?RAISE_MS, [local])) || {F, A} <- Keep],
    H#h{raise_mods = (H#h.raise_mods)#{M => {Md5, Keep}}}.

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
    _ = iridis_dbg_crash:remove(),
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
