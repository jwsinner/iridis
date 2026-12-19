%% DBG-01: minimal keep-alive HTTP/1.1 load generator (no wrk/ab on the machine).
%% escript httpload.erl <port> <path> <connections> <seconds>
%% Prints: requests/s, p50 and p99 latency in microseconds.
-module(httpload).
-mode(compile).
-export([main/1]).

main([Port, Path, Conns, Secs]) ->
    P = list_to_integer(Port),
    N = list_to_integer(Conns),
    D = list_to_integer(Secs) * 1000,
    Me = self(),
    Deadline = erlang:monotonic_time(millisecond) + D,
    _ = [spawn_link(fun() -> conn(Me, P, Path, Deadline) end) || _ <- lists:seq(1, N)],
    Lats = lists:sort(lists:append([receive {done, L} -> L end || _ <- lists:seq(1, N)])),
    Count = length(Lats),
    io:format("~.1f\t~b\t~b\t~b~n", [Count / (D / 1000), pct(Lats, 0.5), pct(Lats, 0.99), Count]).

pct(L, Q) -> lists:nth(max(1, round(Q * length(L))), L).

conn(Parent, Port, Path, Deadline) ->
    {ok, S} = gen_tcp:connect({127, 0, 0, 1}, Port, [binary, {packet, http_bin}, {active, false},
                                                     {nodelay, true}]),
    Req = ["GET ", Path, " HTTP/1.1\r\nhost: 127.0.0.1\r\naccept: application/json\r\n\r\n"],
    Parent ! {done, loop(S, Req, Deadline, [])}.

loop(S, Req, Deadline, Acc) ->
    case erlang:monotonic_time(millisecond) >= Deadline of
        true -> gen_tcp:close(S), Acc;
        false ->
            T0 = erlang:monotonic_time(microsecond),
            ok = gen_tcp:send(S, Req),
            {ok, {http_response, _, 200, _}} = gen_tcp:recv(S, 0, 30000),
            Len = headers(S, 0),
            ok = inet:setopts(S, [{packet, raw}]),
            {ok, _} = gen_tcp:recv(S, Len, 30000),
            ok = inet:setopts(S, [{packet, http_bin}]),
            T1 = erlang:monotonic_time(microsecond),
            loop(S, Req, Deadline, [T1 - T0 | Acc])
    end.

headers(S, Len) ->
    case gen_tcp:recv(S, 0, 30000) of
        {ok, {http_header, _, 'Content-Length', _, V}} -> headers(S, binary_to_integer(V));
        {ok, {http_header, _, _, _, _}} -> headers(S, Len);
        {ok, http_eoh} -> Len
    end.
