%% Debug engine (DBG-02; ADRs 0491-0493, 0520-0526): non-stop line breakpoints on OTP's
%% `erl_debugger`, as plain Erlang messages and functions.
%%
%% Separable from Iridis (ADR 0526): the engine modules (`iridis_dbg`, `iridis_dbg_guard`,
%% `iridis_dbg_compile`, `iridis_dbg_table`, `iridis_dbg_vars`) depend only on OTP (kernel,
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
%%   Result ::= {ok, map()} | {error, Reason :: atom()}
%%
%%   The owner receives {iridis_dbg_event, Agent, Event}:
%%   Event ::= {stopped, map()} | {resumed, map()} | {process_exited, map()}
%%           | {breakpoint_resolved, map()} | {instrument_pending, map()}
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
%% Gate: OTP 29 or later and `erl_debugger:supported()` (the emulator started with `+D`).
%% On OTP 27/28 available/0 is false and no code here calls `erl_debugger`. Compiled with
%% OTP 27 like the rest of the helper (ADR 0106).
-module(iridis_dbg).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([available/0, status/0, start/2, whereis/0, request/4, call/3]).
-export([init/4, restorer/1, reader/3]).

-export_type([request/0, result/0, event/0, scope/0]).

-type scope() :: any | pid() | {name, binary()}.
-type request() :: info | list_breakpoints | paused | detach
                 | {set_breakpoint, module(), pos_integer(), scope()}
                 | {clear_breakpoint, module(), pos_integer()}
                 | {continue, pid()}
                 | {frames, pid(), top | non_neg_integer()}
                 | {modules_changed, all | [module()]}.
-type result() :: {ok, map()} | {error, atom()}.
-type event() :: {stopped | resumed | process_exited | breakpoint_resolved
                  | instrument_pending, map()}.

%% Version of the message schema (docs/debug-protocol.md); additive changes keep it.
-define(SCHEMA, 1).
%% Retry pending loads and check breakpoint modules' MD5 this often (ADR 0492).
-define(TICK_MS, 1000).
%% A reader that has not rendered its previews by then is replaced by the pure fallback.
-define(RENDER_MS, 300).
-define(READ_MS, 2000).
-define(MAX_BREAKPOINTS, 4096).
%% How long modules left instrumented after a detach are retried.
-define(RESTORE_RETRY_MS, 30000).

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
    tick = undefined :: reference() | undefined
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
                             started = erlang:system_time(millisecond)});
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
    {Reply, St} = try request(Req, {ReplyTo, Tag}, St0)
                  catch error:function_clause -> {{error, bad_request}, St0}
                  end,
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
    {continue, arm_tick(tick(all, St#st{tick = undefined}))};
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
            breakpoints => [bp_view(K, B) || K := B <- St#st.bps],
            modules => maps:keys(St#st.mods),
            pending => [pending_view(M, P) || M := P <- St#st.pending],
            paused => [paused_view(Pid, P) || Pid := P <- St#st.paused],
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
        true -> {{ok, #{pid => Pid}}, resume(Pid, continue, St)};
        false -> {{error, not_paused}, St}
    end;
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
    {{ok, #{paused => [paused_view(Pid, P) || Pid := P <- St#st.paused]}}, St};
request({modules_changed, Which}, _From, St0) when Which =:= all; is_list(Which) ->
    St = arm_tick(tick(Which, St0)),
    {{ok, #{modules => maps:keys(St#st.mods)}}, St}.

valid_scope(any) -> true;
valid_scope(Pid) when is_pid(Pid) -> node(Pid) =:= node();
valid_scope({name, N}) when is_binary(N) -> byte_size(N) =< 255;
valid_scope(_) -> false.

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
            case [K || {Mx, _} = K <- maps:keys(Bps), Mx =:= M] of
                [] ->
                    {Restored, St2} = release_module(M, St1),
                    {{ok, #{cleared => true, restored => Restored}}, St2};
                _ ->
                    {{ok, #{cleared => true, restored => false}}, St1}
            end
    end.

%% A resolved line stays enabled while some breakpoint resolves to it.
sync_line(_M, undefined, _St) -> ok;
sync_line(M, L, St) ->
    Want = lists:any(fun({{Mx, _}, #{line := Lx, status := S}}) ->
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
      end, St0, Keys).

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
release_module(M, St) ->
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
%% loads and waiting modules, and re-instrument breakpoint modules that someone reloaded.
tick(Which, St0) ->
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
    case map_size(St#st.mods) + map_size(St#st.pending) + map_size(St#st.waiting) of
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
        false ->
            case matching_bp(Pid, M, Line, St) of
                {ok, Key} -> pause(Pid, MFA, Line, T, Key, St);
                none ->
                    resume_quiet(Pid, St),
                    St#st{filtered = St#st.filtered + 1}
            end
    end.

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
in_scope(_, _) -> false.

pause(Pid, MFA, Line, T, Key, St0) ->
    Mon = erlang:monitor(process, Pid),
    Bps = maps:update_with(Key, fun(B) -> B#{hits => maps:get(hits, B, 0) + 1} end, St0#st.bps),
    St1 = St0#st{bps = Bps,
                 paused = (St0#st.paused)#{Pid => #{mfa => MFA, line => Line, t_hit => T,
                                                    mon => Mon, bp => Key, sent => false}}},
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
        #{frames := _} -> reply(ReplyTo, Tag, {ok, Result});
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
            Ev = (paused_view(Pid, P))#{frames => maps:get(frames, Frames),
                                       frames_omitted => maps:get(omitted, Frames),
                                       approximate => maps:get(approximate, Frames),
                                       t_sent => os:system_time(nanosecond)},
            event(stopped, Ev, St),
            St#st{paused = (St#st.paused)#{Pid := P#{sent := true}}};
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
                           end}.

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
    case maps:take(Pid, St#st.paused) of
        {#{mon := Mon}, Paused} ->
            erlang:demonitor(Mon, [flush]),
            St#st.guard ! {resume, self(), Pid},
            event(resumed, #{pid => Pid, reason => Why}, St),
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
            event(process_exited, #{pid => Pid, reason => Reason}, St),
            St#st{paused = maps:remove(Pid, St#st.paused)};
        _ ->
            case maps:find(Pid, St#st.readers) of
                {ok, #{mon := MRef}} ->
                    %% The reader crashed: report what we have, never lose the stop.
                    reader_timeout(Pid, St);
                _ ->
                    St
            end
    end.

%% ---------------------------------------------------------------------------------------
%% Detach: lines off, everyone resumed, disk code back, slot freed.

detach(St) ->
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
