%% Iridis runtime helper: connection process (spec §8.8.1).
%%
%% Loaded into the user's development VM with `-pa "<dir>"` and started with
%% `-s iridis_helper start`, both appended to ERL_AFLAGS by the IDE (ADR 0105: erlexec quotes
%% ERL_AFLAGS identically on every OS, and the modules are loaded here at boot, before Mix
%% prunes code paths); never part of the user's dependencies or releases. Reads IRIDIS_RUNTIME_PORT and IRIDIS_RUNTIME_TOKEN,
%% connects to the IDE over the framed channel (docs/protocol/framed-channel.md), and serves
%% the read-only operations in iridis_helper_ops. Plain Erlang, no Elixir dependency,
%% compiled with the oldest OTP in the supported window (27) so one build serves every cell.
%%
%% Process architecture (ADR 0101): one connection process, registered as `iridis_helper`,
%% owns the socket, the node monitor subscription and a table of request workers. Each
%% request runs in its own unlinked, monitored worker process, which computes, bounds and
%% encodes the answer and exits with it; the connection process frames and sends it. A
%% worker is killed on CANCEL, on its deadline, on DETACH and when the connection ends, so
%% late replies from the target (e.g. a `sys:get_state` that answers after the timeout) go
%% to a dead process and never accumulate in a long-lived mailbox.
%%
%% Failure policy: nothing here can stop the user's application. `start/0` never raises
%% (init would abort the boot); the helper is not linked to anything; any failure to
%% connect is printed as one line on standard_error and the VM keeps running uninstrumented.
-module(iridis_helper).

-export([start/0, init/1]).

-define(PREFIX, "IRIDIS_RUNTIME").
-define(PROTOCOL, 2).
-define(PROTOCOL_VSN, 1).
%% Capability bits: 1 = node monitor events, 2 = state snapshots, 4 = process metadata,
%% 8 = incremental refresh (CHILDREN `if_unchanged`, PROCESSES `delta`; ADR 0292),
%% 16 = SOURCE (ADR 0295), 32 = STATE `path`/`offset` (ADR 0294); 64 = DEBUG methods, set
%% only on OTP 29+ with `+D` (iridis_dbg:available/0; ADR 0525). Scratch VMs add 128
%% (macro viewer, iridis_helper_scratch, ADR 0500). 256 = evaluate and trace (C-20,
%% iridis_helper_live, ADR 0640): OTP 27+ trace sessions, every VM, no `+D` needed.
%% 512 = readable output's Logger handler (O-01, iridis_helper_log, ADR 0797): every VM.
%% 1024 = the clause matcher (O-02, iridis_helper_clause, ADR 0858): every VM.
-define(CAPS, 63).
-define(CAP_DEBUG, 64).
%% Largest payload accepted from the host. Requests are small maps.
-define(MAX_PAYLOAD, 65536).
-define(ENCODING_ETF, 1).
-define(VSN, <<"0.2.0">>).

-define(KIND_HELLO, 1).
-define(KIND_WELCOME, 2).
-define(KIND_REQUEST, 3).
-define(KIND_RESPONSE, 4).
-define(KIND_ERROR, 5).
-define(KIND_EVENT, 6).
-define(KIND_CANCEL, 7).
-define(KIND_DROPPED, 8).
-define(KIND_DETACH, 9).

-define(E_PROTOCOL, 1).
-define(E_UNKNOWN_METHOD, 5).
-define(E_CANCELLED, 6).
-define(E_TIMEOUT, 7).
-define(E_BUSY, 8).
-define(E_FAILED, 9).
-define(E_RESPONSE_TOO_LARGE, 10).

%% Answers at least this large are bulk: queued debug events are sent before them (ADR 0530).
-define(BULK_BYTES, 65536).

-define(EV_NODE_UP, 16#0201).
-define(EV_NODE_DOWN, 16#0202).

-define(HDR(Kind, Flags, Method, Id, Seq), Kind:8, Flags:8, Method:16, Id:32, Seq:64).
%% 0x0360-0x036F are evaluate and trace (C-20; iridis_helper_live), not the debugger's.
-define(IS_LIVE(M), (M >= 16#0360 andalso M =< 16#036F)).
-define(IS_LOG(M), (M >= 16#03E0 andalso M =< 16#03EF)).
-define(IS_CLAUSE(M), (M >= 16#0400 andalso M =< 16#040F)).
-define(IS_DEBUG(M), (M >= 16#0301 andalso M =< 16#03FF andalso not ?IS_LIVE(M)
                      andalso not ?IS_LOG(M))).

-record(st, {
    sock :: gen_tcp:socket(),
    %% Next sequence number this side sends; the next one expected from the host.
    seq = 1 :: non_neg_integer(),
    rseq = 1 :: non_neg_integer(),
    host_max :: non_neg_integer(),
    max_workers :: pos_integer(),
    %% Request ID => {WorkerPid, MonitorRef, DeadlineTimerRef, Method}.
    workers = #{} :: #{non_neg_integer() => {pid(), reference(), reference(), non_neg_integer()}},
    %% Monitor ref => request ID (to route DOWN messages).
    by_mon = #{} :: #{reference() => non_neg_integer()},
    monitoring = false :: boolean(),
    %% Public ETS table owned by this process: the stamps of incremental PROCESSES streams
    %% (ADR 0292). Deleted on detach and with this process, so nothing outlives the session.
    cache = none :: ets:tid() | none
}).

%% Entry point for `-s iridis_helper start`. Runs inside init during boot: must return
%% quickly and must never raise.
-spec start() -> ok.
start() ->
    try
        start_1()
    catch
        Class:Reason ->
            report(io_lib:format("not started (~p:~0P)", [Class, Reason, 8]))
    end,
    ok.

start_1() ->
    restore_erl_aflags(),
    PortVar = ?PREFIX ++ "_PORT",
    TokenVar = ?PREFIX ++ "_TOKEN",
    case {os:getenv(PortVar), os:getenv(TokenVar)} of
        {Port, Token} when is_list(Port), is_list(Token) ->
            %% Child processes the user's code spawns must not inherit the token.
            os:unsetenv(PortVar),
            os:unsetenv(TokenVar),
            case whereis(?MODULE) of
                undefined ->
                    %% Load every helper module now: Mix may later prune code paths it
                    %% does not know about, and the helper must keep working.
                    [{module, _} = code:ensure_loaded(M) || M <- modules()],
                    ok = iridis_helper_scratch:enable(),
                    _ = iridis_helper_live:keys(),
                    Pid = spawn(?MODULE, init, [{Port, Token}]),
                    %% Registration can only fail if another helper raced us.
                    catch register(?MODULE, Pid),
                    ok;
                _ ->
                    ok
            end;
        _ ->
            %% Not launched by the IDE (e.g. a VM the user's code started with an
            %% inherited ERL_AFLAGS): stay silent and do nothing.
            ok
    end.

%% The IDE appended our flags to ERL_AFLAGS and saved the original value in
%% IRIDIS_RUNTIME_ERL_AFLAGS: "1" followed by the value, or "0" if it was unset. Put it back so
%% VMs the user's code starts do not load the helper.
restore_erl_aflags() ->
    Var = ?PREFIX ++ "_ERL_AFLAGS",
    case os:getenv(Var) of
        [$1 | Original] -> os:putenv("ERL_AFLAGS", Original);
        "0" -> os:unsetenv("ERL_AFLAGS");
        _ -> ok
    end,
    os:unsetenv(Var).

modules() -> [iridis_helper, iridis_helper_ops, iridis_helper_term, iridis_helper_scratch,
              iridis_dbg, iridis_dbg_guard, iridis_dbg_compile, iridis_dbg_table, iridis_dbg_vars,
              iridis_dbg_step, iridis_dbg_lines, iridis_dbg_eval, iridis_dbg_beam, iridis_dbg_watch,
              iridis_dbg_trace, iridis_dbg_crash, iridis_dbg_channel_beam,
              iridis_dbg_channel,
              iridis_dbg_capture, iridis_helper_live, iridis_helper_log,
              iridis_helper_clause].

caps() ->
    Base = ?CAPS bor iridis_helper_scratch:caps() bor iridis_helper_live:caps()
        bor iridis_helper_log:caps() bor iridis_helper_clause:caps(),
    case catch iridis_dbg:available() of
        true -> Base bor ?CAP_DEBUG;
        _ -> Base
    end.

report(Text) ->
    catch io:put_chars(standard_error, ["iridis_helper: ", Text, "\n"]),
    ok.

%% ---------------------------------------------------------------------------------------
%% Connection

-spec init({string(), string()}) -> ok.
init({PortS, TokenS}) ->
    case connect(PortS, TokenS) of
        {ok, St0} ->
            St = St0#st{cache = ets:new(iridis_helper_cache, [set, public])},
            St1 = monitor_nodes(St),
            ok = inet:setopts(St1#st.sock, [{active, once}]),
            loop(St1);
        {error, Why} ->
            report(["not connected, the application runs uninstrumented: ", Why])
    end.

connect(PortS, TokenS) ->
    try
        Port = list_to_integer(PortS),
        true = Port > 0 andalso Port < 65536,
        Token = list_to_binary(TokenS),
        64 = byte_size(Token),
        Opts = [binary, {packet, 4}, {packet_size, 16 + ?MAX_PAYLOAD}, {active, false},
                {nodelay, true}, {send_timeout, 10000}, {send_timeout_close, true}],
        case gen_tcp:connect({127, 0, 0, 1}, Port, Opts, 5000) of
            {ok, S} -> handshake(S, Token);
            {error, E} -> {error, io_lib:format("connect to 127.0.0.1:~b failed (~p)", [Port, E])}
        end
    catch
        _:_ -> {error, "invalid IRIDIS_RUNTIME_PORT or IRIDIS_RUNTIME_TOKEN"}
    end.

handshake(S, Token) ->
    Agent = iolist_to_binary(["iridis_helper/", ?VSN, " OTP-", erlang:system_info(otp_release)]),
    Hello = <<"IRCH", 1:16, 1:16, ?PROTOCOL:16, ?PROTOCOL_VSN:16, (caps()):64, ?MAX_PAYLOAD:32,
              ?ENCODING_ETF:8, 0:24, Token/binary, Agent/binary>>,
    case gen_tcp:send(S, <<?HDR(?KIND_HELLO, 0, 0, 0, 0), Hello/binary>>) of
        ok ->
            case gen_tcp:recv(S, 0, 10000) of
                {ok, <<?HDR(?KIND_WELCOME, 0, 0, 0, 0), 1:16, ?PROTOCOL_VSN:16, HostMax:32,
                       _Caps:64, _Session:64, _Gen:32, MaxInFlight:32, _Reconnect:64/binary>>} ->
                    {ok, #st{sock = S, host_max = HostMax,
                             max_workers = max(1, min(MaxInFlight, 64))}};
                {ok, <<?HDR(?KIND_ERROR, 0, 0, 0, _), Code:16, Len:16, Msg:Len/binary, _/binary>>} ->
                    gen_tcp:close(S),
                    {error, io_lib:format("rejected by the IDE (code ~b: ~ts)", [Code, Msg])};
                {ok, _} ->
                    gen_tcp:close(S),
                    {error, "unexpected handshake reply"};
                {error, closed} ->
                    {error, "the IDE closed the connection (stale or wrong token)"};
                {error, E} ->
                    gen_tcp:close(S),
                    {error, io_lib:format("handshake failed (~p)", [E])}
            end;
        {error, E} ->
            gen_tcp:close(S),
            {error, io_lib:format("handshake send failed (~p)", [E])}
    end.

%% Subscribe to node up/down for the node list (spec §8.8.4). This does not start
%% distribution: on an unnamed VM it succeeds and simply never fires until the user's own
%% code starts distribution.
monitor_nodes(St) ->
    case catch net_kernel:monitor_nodes(true, [{node_type, all}, nodedown_reason]) of
        ok -> St#st{monitoring = true};
        _ -> St
    end.

unmonitor_nodes(#st{monitoring = true}) ->
    catch net_kernel:monitor_nodes(false, [{node_type, all}, nodedown_reason]),
    ok;
unmonitor_nodes(_) ->
    ok.

loop(St) ->
    try handle(St) of
        {continue, St1} -> loop(St1);
        {stop, St1} -> shutdown(St1)
    catch
        throw:{closed, St1} -> shutdown(St1)
    end.

handle(St = #st{sock = S}) ->
    receive
        {tcp, S, Frame} ->
            case frame(Frame, St) of
                {ok, St1} ->
                    _ = inet:setopts(S, [{active, once}]),
                    {continue, St1};
                {stop, St1} ->
                    {stop, St1}
            end;
        {tcp_closed, S} ->
            %% The IDE went away without DETACH (crashed or killed).
            {stop, St};
        {tcp_error, S, _} ->
            {stop, St};
        {'DOWN', MRef, process, _, Reason} ->
            {continue, worker_done(MRef, Reason, St)};
        {timeout, TRef, {deadline, Id}} ->
            {continue, deadline(Id, TRef, St)};
        {nodeup, Node, Info} ->
            {continue, event(?EV_NODE_UP, {node_up, Node, node_type(Info)}, St)};
        {nodedown, Node, Info} ->
            Reason = iridis_helper_term:bound_small(proplists:get_value(nodedown_reason, Info)),
            {continue, event(?EV_NODE_DOWN, {node_down, Node, node_type(Info), Reason}, St)};
        {iridis_dbg_event, _Agent, Event} ->
            {continue, debug_event(Event, St)};
        _Other ->
            {continue, St}
    end.

%% A debug engine event (iridis_dbg), framed by its channel adapter.
debug_event(Event, St) ->
    case iridis_dbg_channel:encode_event(Event) of
        {ok, Method, Payload} -> send(?KIND_EVENT, 0, Method, 0, Payload, St);
        error -> St
    end.

%% Debug events go ahead of bulk answers (ADR 0530): before a large answer is written, the
%% debug events already in the mailbox are sent, so a stop never waits behind a
%% PROCESSES or STATE answer that was ready at the same time. Frames are atomic on the
%% wire: an event that arrives while a bulk answer is being written follows it.
debug_first({ok, _Truncated, Payload}, St) ->
    case iolist_size(Payload) >= ?BULK_BYTES of
        true -> flush_debug_events(St);
        false -> St
    end;
debug_first(_, St) ->
    St.

flush_debug_events(St) ->
    receive
        {iridis_dbg_event, _Agent, Event} -> flush_debug_events(debug_event(Event, St))
    after 0 ->
        St
    end.

node_type(Info) ->
    case proplists:get_value(node_type, Info) of
        hidden -> hidden;
        _ -> visible
    end.

shutdown(St = #st{sock = S}) ->
    kill_workers(St),
    unmonitor_nodes(St),
    drop_cache(St),
    catch gen_tcp:close(S),
    ok.

drop_cache(#st{cache = none}) -> ok;
drop_cache(#st{cache = Tab}) ->
    try ets:delete(Tab) catch _:_ -> ok end,
    ok.

kill_workers(#st{workers = W}) ->
    maps:foreach(
        fun(_Id, {Pid, MRef, TRef, _}) ->
            exit(Pid, kill),
            erlang:demonitor(MRef, [flush]),
            erlang:cancel_timer(TRef)
        end,
        W).

%% One frame from the host. Sequence numbers are validated strictly (§6).
frame(<<?HDR(Kind, Flags, Method, Id, Seq), Payload/binary>>, St = #st{rseq = Seq}) ->
    St1 = St#st{rseq = Seq + 1},
    case Kind of
        ?KIND_REQUEST when Id =/= 0, Flags band 16#fe =:= 0 -> request(Method, Id, Payload, St1);
        ?KIND_CANCEL when Id =/= 0 -> {ok, cancel(Id, St1)};
        ?KIND_EVENT -> {ok, St1};
        ?KIND_DROPPED -> {ok, St1};
        ?KIND_DETACH ->
            kill_workers(St1),
            unmonitor_nodes(St1),
            drop_cache(St1),
            St2 = St1#st{workers = #{}, monitoring = false, cache = none},
            {stop, send(?KIND_DETACH, 0, 0, 0, <<0:16>>, St2)};
        ?KIND_ERROR when Id =:= 0 -> {stop, St1};
        _ -> protocol_error(St1)
    end;
frame(_, St) ->
    protocol_error(St).

protocol_error(St) ->
    Msg = <<"protocol error">>,
    {stop, send(?KIND_ERROR, 0, 0, 0, <<?E_PROTOCOL:16, (byte_size(Msg)):16, Msg/binary>>, St)}.

request(Method, Id, Payload, St = #st{workers = W, by_mon = ByMon}) ->
    case maps:is_key(Id, W) of
        true ->
            %% Duplicate outstanding ID: the host broke the contract.
            protocol_error(St);
        false when map_size(W) >= St#st.max_workers ->
            {ok, error_reply(Id, ?E_BUSY, <<"too many requests in flight">>, <<>>, St)};
        false ->
            case decode_params(Payload) of
                {ok, Params} when ?IS_DEBUG(Method) ->
                    debug_request(Method, Id, Params, St);
                {ok, Params} ->
                    case inline(Method, Params) of
                        {reply, Result} ->
                            {ok, reply(Id, Result, St)};
                        worker ->
                            HostMax = St#st.host_max,
                            Cache = St#st.cache,
                            {Pid, MRef} =
                                spawn_monitor(fun() ->
                                    exit({iridis_result, run(Method, Params, HostMax, Cache)})
                                end),
                            Deadline = deadline(Method, Params),
                            TRef = erlang:start_timer(Deadline, self(), {deadline, Id}),
                            {ok, St#st{workers = W#{Id => {Pid, MRef, TRef, Method}},
                                       by_mon = ByMon#{MRef => Id}}};
                        unknown ->
                            {ok, error_reply(Id, ?E_UNKNOWN_METHOD, <<"unknown method">>, <<>>, St)}
                    end;
                error ->
                    {ok, error_reply(Id, iridis_helper_ops:bad_request(), <<"malformed request parameters">>, <<>>, St)}
            end
    end.

%% Scratch methods (0x05xx) exist only in a scratch VM (iridis_helper_scratch); everything
%% else is iridis_helper_ops, unchanged.
inline(Method, _Params) when Method >= 16#0500, Method < 16#0600 ->
    iridis_helper_scratch:inline(Method);
inline(Method, _Params) when ?IS_LIVE(Method) ->
    iridis_helper_live:inline(Method);
inline(Method, _Params) when ?IS_LOG(Method) ->
    iridis_helper_log:inline(Method);
inline(Method, _Params) when ?IS_CLAUSE(Method) ->
    iridis_helper_clause:inline(Method);
inline(Method, Params) ->
    iridis_helper_ops:inline(Method, Params).

run(Method, Params, _HostMax, _Cache) when Method >= 16#0500, Method < 16#0600 ->
    iridis_helper_scratch:run(Method, Params);
run(Method, Params, _HostMax, Cache) when ?IS_LIVE(Method) ->
    iridis_helper_live:run(Method, Params, Cache);
run(Method, Params, _HostMax, Cache) when ?IS_LOG(Method) ->
    iridis_helper_log:run(Method, Params, Cache);
run(Method, Params, _HostMax, Cache) when ?IS_CLAUSE(Method) ->
    iridis_helper_clause:run(Method, Params, Cache);
run(Method, Params, HostMax, Cache) ->
    iridis_helper_ops:run(Method, Params, HostMax, Cache).

deadline(Method, Params) when Method >= 16#0500, Method < 16#0600 ->
    iridis_helper_scratch:deadline(Method, Params);
deadline(Method, Params) when ?IS_LIVE(Method) ->
    iridis_helper_live:deadline(Method, Params);
deadline(Method, Params) when ?IS_LOG(Method) ->
    iridis_helper_log:deadline(Method, Params);
deadline(Method, Params) when ?IS_CLAUSE(Method) ->
    iridis_helper_clause:deadline(Method, Params);
deadline(Method, Params) ->
    iridis_helper_ops:deadline(Method, Params).
%% DEBUG methods (ADR 0525): the debug engine's agent holds the breakpoint state, so it
%% answers them, in the order they arrived (iridis_dbg_channel decodes them and sends them
%% to it from here); a worker of the usual kind waits for its answer, so deadlines, CANCEL
%% and the in-flight limit apply unchanged. Without the capability they are unknown.
debug_request(Method, Id, Params, St = #st{workers = W, by_mon = ByMon}) ->
    case catch iridis_dbg:available() of
        true ->
            {Pid, MRef} = spawn_monitor(fun() -> exit({iridis_result, iridis_dbg_channel:await()}) end),
            case iridis_dbg_channel:submit(self(), Pid, Method, Params) of
                ok ->
                    Deadline = iridis_helper_ops:deadline(Method, Params),
                    TRef = erlang:start_timer(Deadline, self(), {deadline, Id}),
                    {ok, St#st{workers = W#{Id => {Pid, MRef, TRef, Method}},
                               by_mon = ByMon#{MRef => Id}}};
                {error, Code, Msg, Detail} ->
                    exit(Pid, kill),
                    erlang:demonitor(MRef, [flush]),
                    {ok, error_reply(Id, Code, Msg, Detail, St)}
            end;
        _ ->
            {ok, error_reply(Id, ?E_UNKNOWN_METHOD, <<"unknown method">>, <<>>, St)}
    end.

%% Request parameters are ETF maps. `safe` refuses to create atoms (or funs), so nothing
%% the host sends can grow the atom table; host-supplied names are matched against
%% existing atoms by text instead (iridis_helper_ops:resolve/1).
decode_params(<<>>) ->
    {ok, #{}};
decode_params(Payload) ->
    try binary_to_term(Payload, [safe]) of
        M when is_map(M) -> {ok, M};
        _ -> error
    catch
        _:_ -> error
    end.

cancel(Id, St = #st{workers = W}) ->
    case maps:take(Id, W) of
        {{Pid, MRef, TRef, _}, W1} ->
            exit(Pid, kill),
            erlang:demonitor(MRef, [flush]),
            erlang:cancel_timer(TRef),
            St1 = St#st{workers = W1, by_mon = maps:remove(MRef, St#st.by_mon)},
            error_reply(Id, ?E_CANCELLED, <<"cancelled">>, <<>>, St1);
        error ->
            %% Already answered: the host discards whatever arrives (§7).
            St
    end.

deadline(Id, TRef, St = #st{workers = W}) ->
    case maps:take(Id, W) of
        {{Pid, MRef, TRef, _}, W1} ->
            exit(Pid, kill),
            erlang:demonitor(MRef, [flush]),
            St1 = St#st{workers = W1, by_mon = maps:remove(MRef, St#st.by_mon)},
            error_reply(Id, ?E_TIMEOUT, <<"the helper's time limit for this request expired">>, <<>>, St1);
        _ ->
            St
    end.

worker_done(MRef, Reason, St = #st{by_mon = ByMon, workers = W}) ->
    case maps:take(MRef, ByMon) of
        {Id, ByMon1} ->
            {{_, _, TRef, Method}, W1} = maps:take(Id, W),
            erlang:cancel_timer(TRef),
            St1 = St#st{workers = W1, by_mon = ByMon1},
            case Reason of
                {iridis_result, Result} ->
                    reply(Id, Result, debug_first(Result, St1));
                _ ->
                    %% Never echo the crash reason: it may contain process state.
                    Msg = iolist_to_binary(io_lib:format("internal helper error in method 0x~4.16.0b", [Method])),
                    error_reply(Id, ?E_FAILED, Msg, <<>>, St1)
            end;
        error ->
            St
    end.

reply(Id, {ok, Truncated, Payload}, St = #st{host_max = Max}) ->
    case iolist_size(Payload) =< Max of
        true ->
            Flags = case Truncated of true -> 1; false -> 0 end,
            send(?KIND_RESPONSE, Flags, 0, Id, Payload, St);
        false ->
            error_reply(Id, ?E_RESPONSE_TOO_LARGE, <<"response exceeds the host's maximum payload">>, <<>>, St)
    end;
reply(Id, {error, Code, Msg, Detail}, St) ->
    error_reply(Id, Code, Msg, Detail, St).

error_reply(Id, Code, Msg, Detail, St) ->
    send(?KIND_ERROR, 0, 0, Id, [<<Code:16, (byte_size(Msg)):16>>, Msg, Detail], St).

event(Method, Term, St) ->
    send(?KIND_EVENT, 0, Method, 0, term_to_binary(Term), St).

%% Sends one frame. The socket has `{send_timeout, 10000}` and `{send_timeout_close, true}`:
%% a host that stops reading for 10 s ends the connection instead of blocking the helper
%% (or growing a queue) forever; the application keeps running uninstrumented.
send(Kind, Flags, Method, Id, Payload, St = #st{sock = S, seq = Seq}) ->
    case gen_tcp:send(S, [<<?HDR(Kind, Flags, Method, Id, Seq)>>, Payload]) of
        ok -> St#st{seq = Seq + 1};
        {error, _} -> throw({closed, St})
    end.
