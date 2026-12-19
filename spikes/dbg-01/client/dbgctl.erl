%% DBG-01 spike client: drives iridis_dbg over its {packet,4} ETF socket from another OS
%% process (standing in for the IDE) and runs the acceptance scenario against the Phoenix
%% fixture (docs/perf/dbg-01-spike.md). Run with no arguments for the subcommands.
-module(dbgctl).
-mode(compile).
-export([main/1]).

-define(CTRL, 'Elixir.ShopWeb.ProductController').

main(["scenario", AgentPort, HttpPort | Rest]) ->
    N = case Rest of [I] -> list_to_integer(I); [] -> 30 end,
    {ok, _} = application:ensure_all_started(inets),
    S = connect(list_to_integer(AgentPort)),
    Http = "http://127.0.0.1:" ++ HttpPort,
    scenario(S, Http, N);
main(["instrument-app", AgentPort, App]) ->
    S = connect(list_to_integer(AgentPort)),
    Rs = call(S, {instrument_app, list_to_atom(App)}),
    Re = [{M, R} || {M, #{recompiled := true} = R} <- Rs],
    Tot = fun(K) -> lists:sort([maps:get(K, R) || {_, R} <- Re]) end,
    All = lists:sort([maps:get(chunk_us, R) + maps:get(compile_us, R) + maps:get(load_us, R)
                      || {_, R} <- Re]),
    io:format("instrumented ~b of ~b modules; per module (chunk+compile+load) median ~.1f ms, "
              "p95 ~.1f ms, max ~.1f ms, total ~.1f ms; compile total ~.1f ms~n",
              [length(Re), length(Rs), median(All) / 1000,
               lists:nth(max(1, round(0.95 * length(All))), All) / 1000,
               lists:last(All) / 1000, lists:sum(All) / 1000,
               lists:sum(Tot(compile_us)) / 1000]),
    Slow = lists:sublist(lists:reverse(lists:keysort(2, [{M, maps:get(compile_us, R) div 1000}
                                                         || {M, R} <- Re])), 3),
    io:format("slowest compiles (ms): ~p~n", [Slow]),
    RR = [{M, call(S, {restore, M})} || {M, _} <- Re],
    Restores = lists:sort([U || {_, #{restore_us := U}} <- RR]),
    Refused = [M || {M, R} <- RR, not is_map(R)],
    io:format("restore from disk: median ~.2f ms, total ~.1f ms; refused (a process still "
              "runs the previous version): ~p~n",
              [median(Restores) / 1000, lists:sum(Restores) / 1000, Refused]),
    halt(0);
main(["break", AgentPort, M, L | Scope]) ->
    S = connect(list_to_integer(AgentPort)),
    Filter = case Scope of
                 ["dummy"] -> spawn(fun() -> receive stop -> ok end end);
                 [] -> any
             end,
    io:format("~p~n", [call(S, {break, list_to_atom(M), list_to_integer(L), Filter})]),
    %% keep the connection (and the dummy pid) alive while the load runs
    timer:sleep(infinity);
main(["instrument-only", AgentPort, App]) ->
    S = connect(list_to_integer(AgentPort)),
    Rs = call(S, {instrument_app, list_to_atom(App)}),
    io:format("~b modules instrumented~n", [length([x || {_, #{recompiled := true}} <- Rs])]),
    halt(0);
main(_) ->
    io:format("usage: dbgctl.erl scenario <agent port> <http port> [iterations]~n"
              "       dbgctl.erl instrument-app <agent port> <app>   (time, then restore)~n"
              "       dbgctl.erl instrument-only <agent port> <app>~n"
              "       dbgctl.erl break <agent port> <module> <line> [dummy]~n"),
    halt(2).

connect(Port) ->
    {ok, S} = gen_tcp:connect({127, 0, 0, 1}, Port, [binary, {packet, 4}, {active, false},
                                                     {nodelay, true}]),
    S.

call(S, Cmd) ->
    Ref = make_ref(),
    ok = gen_tcp:send(S, term_to_binary({Ref, Cmd})),
    wait_reply(S, Ref).

wait_reply(S, Ref) ->
    {ok, Bin} = gen_tcp:recv(S, 0, 10000),
    case binary_to_term(Bin) of
        {reply, Ref, R} -> R;
        {event, Ev} -> self() ! {queued_event, Ev}, wait_reply(S, Ref)
    end.

wait_event(S) ->
    receive {queued_event, Ev} -> {Ev, os:system_time(nanosecond)}
    after 0 ->
        {ok, Bin} = gen_tcp:recv(S, 0, 15000),
        T = os:system_time(nanosecond),
        {event, Ev} = binary_to_term(Bin),
        {Ev, T}
    end.

get_async(Url) ->
    Accept = case string:find(Url, "/api/") of
                 nomatch -> "text/html";
                 _ -> "application/json"
             end,
    Parent = self(),
    spawn(fun() ->
                  T0 = erlang:monotonic_time(microsecond),
                  R = httpc:request(get, {Url, [{"accept", Accept}]},
                                    [{timeout, 60000}], []),
                  T1 = erlang:monotonic_time(microsecond),
                  Status = case R of
                               {ok, {{_, Code, _}, _, _}} -> Code;
                               Err -> Err
                           end,
                  Parent ! {http, Url, Status, T1 - T0}
          end).

http_wait() ->
    receive {http, Url, Status, Us} -> {Url, Status, Us} after 60000 -> timeout end.

scenario(S, Http, N) ->
    Line = 7,
    io:format("== break ~s:~b~n", [?CTRL, Line]),
    {ok, Instr} = call(S, {break, ?CTRL, Line}),
    io:format("   instrumented on demand: ~p~n", [Instr]),

    io:format("== GET /api/products (hits the breakpoint)~n"),
    get_async(Http ++ "/api/products"),
    {{stopped, Ev}, TRecv} = wait_event(S),
    #{pid := Pid, line := L, t_hit := THit, t_sent := TSent, frames := Frames} = Ev,
    io:format("   stopped ~p at line ~b (~p); hit->event sent ~.3f ms, hit->client ~.3f ms~n",
              [Pid, L, maps:get(reason, Ev), (TSent - THit) / 1.0e6, (TRecv - THit) / 1.0e6]),
    print_frames(Frames),

    io:format("== while ~p is paused: 20 concurrent GET /products/1 (show, no breakpoint)~n",
              [Pid]),
    [get_async(Http ++ "/products/1") || _ <- lists:seq(1, 20)],
    Others = [http_wait() || _ <- lists:seq(1, 20)],
    Codes = lists:usort([C || {_, C, _} <- Others]),
    Lat = lists:sort([Us || {_, _, Us} <- Others]),
    io:format("   statuses ~w, latency median ~.1f ms max ~.1f ms~n",
              [Codes, median(Lat) / 1000, lists:last(Lat) / 1000]),
    io:format("   paused process mailbox: ~p~n", [call(S, {mailbox, Pid})]),
    io:format("   callers waiting on it: ~p~n", [call(S, {waiting_callers, Pid})]),

    io:format("== step into (line 7 calls Shop.Catalog.list_products/0)~n"),
    T0 = os:system_time(nanosecond),
    {ok, Info} = call(S, {step, into, Pid}),
    {{stopped, Ev2}, T2} = wait_event(S),
    io:format("   step armed ~p~n   stopped in ~p line ~b (~p) after ~.3f ms~n",
              [Info, maps:get(mfa, Ev2), maps:get(line, Ev2), maps:get(reason, Ev2),
               (T2 - T0) / 1.0e6]),
    print_frames(lists:sublist(maps:get(frames, Ev2), 2)),

    io:format("== step out~n"),
    T5 = os:system_time(nanosecond),
    {ok, _} = call(S, {step, out, Pid}),
    {{stopped, Ev5}, T6} = wait_event(S),
    io:format("   stopped in ~p line ~b after ~.3f ms~n",
              [maps:get(mfa, Ev5), maps:get(line, Ev5), (T6 - T5) / 1.0e6]),
    print_frames(lists:sublist(maps:get(frames, Ev5), 1)),

    io:format("== step over~n"),
    T3 = os:system_time(nanosecond),
    {ok, _} = call(S, {step, over, Pid}),
    {{stopped, Ev3}, T4} = wait_event(S),
    io:format("   stopped at line ~b after ~.3f ms~n", [maps:get(line, Ev3), (T4 - T3) / 1.0e6]),
    print_frames(lists:sublist(maps:get(frames, Ev3), 1)),

    io:format("== continue~n"),
    ok = call(S, {continue, Pid}),
    io:format("   first request finished: ~p~n", [http_wait()]),

    io:format("== ~b measured rounds: request -> stop -> step over -> continue~n", [N]),
    Rounds = [round(S, Http, Pid) || _ <- lists:seq(1, N)],
    report("hit -> event sent (agent, incl. frames+vars)", [A || {A, _, _, _} <- Rounds]),
    report("hit -> client received", [B || {_, B, _, _} <- Rounds]),
    report("step over command -> client received stop", [C || {_, _, C, _} <- Rounds]),
    report("continue command -> reply", [D || {_, _, _, D} <- Rounds]),

    ok = call(S, {clear, ?CTRL, Line}),
    io:format("== process-scoped breakpoint (scope: a pid that never runs the action)~n"),
    Dummy = spawn(fun() -> receive stop -> ok end end),
    {ok, _} = call(S, {break, ?CTRL, Line, Dummy}),
    Filtered = timed_requests(Http, 200),
    ok = call(S, {clear, ?CTRL, Line}),
    Plain = timed_requests(Http, 200),
    io:format("   GET /api/products x200 sequential: filtered-hit median ~.3f ms, "
              "no-breakpoint median ~.3f ms~n", [median(Filtered) / 1000, median(Plain) / 1000]),
    cross_process(S, Http),
    io:format("   stats: ~p~n", [call(S, stats)]),
    halt(0).

%% A breakpoint inside the fun that Shop.Catalog.get_product!/1 hands to Agent.get/2: it runs
%% in the Agent's process, so the breakpoint is scoped to that pid. Requests that need the
%% catalog block on the paused Agent; the agent reports them as callers about to time out.
cross_process(S, Http) ->
    Cat = 'Elixir.Shop.Catalog',
    AgentPid = call(S, {whereis, Cat}),
    io:format("== cross-process: break Shop.Catalog:33 scoped to the Agent ~p~n", [AgentPid]),
    {ok, I} = call(S, {break, Cat, 33, AgentPid}),
    io:format("   instrumented: ~p~n", [I]),
    get_async(Http ++ "/products/1"),
    {{stopped, Ev}, _} = wait_event(S),
    io:format("   stopped ~p in ~p line ~b~n",
              [maps:get(pid, Ev), maps:get(mfa, Ev), maps:get(line, Ev)]),
    print_frames(lists:sublist(maps:get(frames, Ev), 1)),
    [get_async(Http ++ "/products/1") || _ <- lists:seq(1, 3)],
    timer:sleep(200),
    get_async(Http ++ "/products/new"),
    io:format("   unrelated GET /products/new while the Agent is paused: ~p~n", [http_wait()]),
    Callers = call(S, {waiting_callers, AgentPid}),
    io:format("   callers blocked in a call to the paused Agent (5 s default timeout): ~p~n",
              [Callers]),
    {_, [{message_queue_len, QL}, {messages, Msgs}]} = {x, call(S, {mailbox, AgentPid})},
    io:format("   paused Agent's mailbox: ~b messages, first: ~P~n",
              [QL, case Msgs of [M | _] -> M; [] -> none end, 8]),
    ok = call(S, {continue, AgentPid}),
    %% the three queued calls stop again in the fun; continue each
    [begin {{stopped, _}, _} = wait_event(S), ok = call(S, {continue, AgentPid}) end
     || _ <- lists:seq(1, 3)],
    ok = call(S, {clear, Cat, 33}),
    Done = [http_wait() || _ <- lists:seq(1, 4)],
    io:format("   after continue: ~p~n", [[C || {_, C, _} <- Done]]).

round(S, Http, _) ->
    get_async(Http ++ "/api/products"),
    {{stopped, #{pid := P, t_hit := TH, t_sent := TS}}, TR} = wait_event(S),
    T0 = os:system_time(nanosecond),
    {ok, _} = call(S, {step, over, P}),
    {{stopped, _}, T1} = wait_event(S),
    T2 = os:system_time(nanosecond),
    ok = call(S, {continue, P}),
    T3 = os:system_time(nanosecond),
    {_, 200, _} = http_wait(),
    {(TS - TH) / 1.0e6, (TR - TH) / 1.0e6, (T1 - T0) / 1.0e6, (T3 - T2) / 1.0e6}.

timed_requests(Http, N) ->
    lists:sort([begin get_async(Http ++ "/api/products"), {_, 200, Us} = http_wait(), Us end
                || _ <- lists:seq(1, N)]).

print_frames(Frames) ->
    lists:foreach(
      fun(#{mfa := {M, F, A}, line := L, vars := Vars, file := File}) ->
              io:format("   #~s.~s/~b  ~s:~p~n", [strip(M), F, A, base(File), L]),
              [io:format("       ~s = ~s~s~n",
                         [Name, V, case Sh of 0 -> ""; _ -> io_lib:format("   (rebound, ~b earlier)", [Sh]) end])
               || #{name := Name, value := V, shadowed := Sh} <- Vars]
      end, Frames).

strip(M) ->
    case atom_to_list(M) of
        "Elixir." ++ R -> R;
        R -> R
    end.

base(undefined) -> "?";
base(F) -> filename:basename(F).

median(L) -> lists:nth((length(L) + 1) div 2, lists:sort(L)).

report(Label, Xs) ->
    S = lists:sort(Xs),
    P95 = lists:nth(max(1, round(0.95 * length(S))), S),
    io:format("   ~s: median ~.3f ms, p95 ~.3f ms, max ~.3f ms (n=~b)~n",
              [Label, median(S), P95, lists:last(S), length(S)]).
