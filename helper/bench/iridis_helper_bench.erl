%% Payload-encoding benchmark for ADR 0100 (not shipped; compiled on demand by
%% `cargo run --release -p ide-runtime --example payload_bench`).
%%
%% Builds two representative payloads, bounds them exactly as the helper does, and encodes
%% each as ETF (term_to_binary) and as JSON (a type-tagged conversion, since JSON has no
%% atoms, tuples, pids or non-UTF-8 binaries, then json:encode/1 from OTP 27+). Prints
%% helper-side times and writes the encoded payloads for the Rust side to decode.
%%
%%   state: a typical GenServer state after bounding (accounts with structs, histories,
%%          binaries, pids, refs, nested maps), about 100-200 KB
%%   procs: the PROCESSES response for 2,000 processes (spec §8.8.2 default rows)
%%
%% Also writes golden.etf: a small bounded term with every marker kind, decoded by
%% crates/ide-runtime/tests/term.rs (fixture test on both sides of the schema).
-module(iridis_helper_bench).

-export([main/1, golden/0]).

main([OutDir]) ->
    Dir = atom_to_list(OutDir),
    State = state(),
    {Bounded, _} = iridis_helper_term:bound(State, #{}),
    Pids = [spawn(fun() -> receive stop -> ok end end) || _ <- lists:seq(1, 2000)],
    {ok, _, ProcsBin} = iridis_helper_ops:run(16#0104, #{pids => Pids, limit => 2000}, 1 bsl 21),
    Procs = binary_to_term(ProcsBin),
    BoundUs = time(fun() -> iridis_helper_term:bound(State, #{}) end, 50),
    RowsUs = time(fun() -> iridis_helper_ops:run(16#0104, #{pids => Pids, limit => 2000}, 1 bsl 21) end, 20),
    report(Dir, "state", Bounded),
    report(Dir, "procs", Procs),
    io:format("bound_state_us ~.1f~nbuild_rows_us ~.1f (incl. ETF encode)~n", [BoundUs, RowsUs]),
    ok = file:write_file(filename:join(Dir, "golden.etf"), term_to_binary(golden())),
    [P ! stop || P <- Pids],
    halt().

report(Dir, Name, Term) ->
    Etf = term_to_binary(Term),
    Json = iolist_to_binary(json:encode(tag(Term))),
    EtfUs = time(fun() -> term_to_binary(Term) end, 200),
    TagUs = time(fun() -> tag(Term) end, 50),
    JsonUs = time(fun() -> json:encode(tag(Term)) end, 50),
    ok = file:write_file(filename:join(Dir, Name ++ ".etf"), Etf),
    ok = file:write_file(filename:join(Dir, Name ++ ".json"), Json),
    io:format("~s etf_bytes ~b json_bytes ~b etf_encode_us ~.1f json_tag_us ~.1f json_total_us ~.1f~n",
              [Name, byte_size(Etf), byte_size(Json), EtfUs, TagUs, JsonUs]).

time(F, N) ->
    _ = F(),
    {Us, _} = timer:tc(fun() -> loop(F, N) end),
    Us / N.

loop(_, 0) -> ok;
loop(F, N) -> _ = F(), loop(F, N - 1).

%% A plausible application state: 60 accounts, each an Elixir-style struct with a history.
state() ->
    Owner = self(),
    Accounts = maps:from_list(
        [{iolist_to_binary(["acct-", integer_to_list(I)]),
          #{'__struct__' => 'Elixir.Bank.Account',
            id => I,
            holder => iolist_to_binary(["Holder Name ", integer_to_list(I)]),
            balance => #{'__struct__' => 'Elixir.Money', cents => I * 1234, currency => 'USD'},
            opened_at => {{2026, 12, I rem 28 + 1}, {12, 0, 0}},
            history => [{deposit, I * 10 + K, erlang:system_time()} || K <- lists:seq(1, 40)],
            tags => [vip, active, <<"note">>],
            owner => Owner,
            ref => make_ref(),
            limits => #{daily => 100000, monthly => 2000000, ratio => 0.25}}}
         || I <- lists:seq(1, 60)]),
    #{accounts => Accounts,
      config => [{pool_size, 10}, {timeout, 5000}, {name, <<"bank">>}],
      queue => {[], []},
      log => [iolist_to_binary(["event ", integer_to_list(I)]) || I <- lists:seq(1, 500)],
      blob => binary:copy(<<"0123456789abcdef">>, 512),
      counters => list_to_tuple(lists:seq(1, 64)),
      started => erlang:monotonic_time()}.

%% Every marker kind, plus plain values (decoded by tests/term.rs).
golden() ->
    T = #{list => lists:seq(1, 150),
          deep => {a, {b, {c, {d, {e, {f, {g, {h, {i}}}}}}}}},
          bin => binary:copy(<<"x">>, 5000),
          password => <<"hunter2">>,
          url => <<"ecto://u:pw@h/db">>,
          opts => [{api_key, "k"}, {port, 80}],
          tag => {'$iridis', fake},
          'fun' => fun lists:map/2,
          improper => [1, 2 | 3],
          big => 1 bsl 100000,
          int => -5,
          float => 1.5,
          bignum => 1 bsl 70,
          bits => <<1:3>>,
          map => maps:from_list([{I, I} || I <- lists:seq(1, 120)]),
          tuple => list_to_tuple(lists:seq(1, 130)),
          utf8 => <<"héllo"/utf8>>,
          atom => 'Elixir.Foo.Bar',
          pid => list_to_pid("<0.10.0>")},
    element(1, iridis_helper_term:bound(T, #{})).

%% ---------------------------------------------------------------------------------------
%% JSON form: every term becomes a type-tagged array, e.g. ["a","name"], ["t",[...]],
%% ["m",[[k,v],...]], ["p",node,id,serial,creation]; binaries are UTF-8 strings ("s") or
%% base64 ("x"). Markers stay tuples (tagged as such).

tag(A) when is_atom(A) -> [<<"a">>, atom_to_binary(A)];
tag(I) when is_integer(I), abs(I) < 1 bsl 53 -> I;
tag(I) when is_integer(I) -> [<<"i">>, integer_to_binary(I)];
tag(F) when is_float(F) -> [<<"f">>, F];
tag(B) when is_binary(B) ->
    case unicode:characters_to_binary(B) of
        B -> [<<"s">>, B];
        _ -> [<<"x">>, base64:encode(B)]
    end;
tag(B) when is_bitstring(B) ->
    <<Bytes/binary>> = <<B/bitstring, 0:(8 - bit_size(B) rem 8)>>,
    [<<"bits">>, base64:encode(Bytes), bit_size(B)];
tag(T) when is_tuple(T) -> [<<"t">>, [tag(X) || X <- tuple_to_list(T)]];
tag(L) when is_list(L) -> list(L, []);
tag(M) when is_map(M) -> [<<"m">>, [[tag(K), tag(V)] || {K, V} <- maps:to_list(M)]];
tag(P) when is_pid(P) ->
    <<131, 88, Rest/binary>> = term_to_binary(P),
    {Node, <<Id:32, Serial:32, Creation:32>>} = node_atom(Rest),
    [<<"p">>, Node, Id, Serial, Creation];
tag(R) when is_reference(R) -> [<<"r">>, base64:encode(term_to_binary(R))];
tag(P) when is_port(P) -> [<<"o">>, base64:encode(term_to_binary(P))];
tag(F) when is_function(F) -> [<<"fun">>].

list([H | T], Acc) -> list(T, [tag(H) | Acc]);
list([], Acc) -> [<<"l">>, lists:reverse(Acc)];
list(Tail, Acc) -> [<<"l">>, lists:reverse(Acc), tag(Tail)].

node_atom(<<119, N, Name:N/binary, Rest/binary>>) -> {Name, Rest};
node_atom(<<118, N:16, Name:N/binary, Rest/binary>>) -> {Name, Rest}.
