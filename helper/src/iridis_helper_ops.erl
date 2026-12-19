%% Read-only operations of the runtime helper (spec §8.8.2), protocol 2 version 1.
%%
%% Every operation is a REQUEST whose payload is an ETF map of parameters (decoded with
%% `binary_to_term(_, [safe])`) and whose RESPONSE is an ETF term; the schema is versioned
%% by the protocol version in HELLO (docs/protocol/runtime-helper.md, ADR 0104). Operations
%% run in a per-request worker process (iridis_helper), except the node-list snapshot, which
%% runs in the connection process so it is ordered with node up/down events.
%%
%% Never: start distribution, connect to nodes, issue RPC, read cookies (spec §8.8.4); send
%% requests to processes that are not known to speak the protocol of the request (a
%% `which_children` call to a plain GenServer would crash it); convert host strings to atoms.
-module(iridis_helper_ops).

-export([inline/2, run/3, run/4, deadline/2, bad_request/0]).

-define(M_INFO, 16#0101).
-define(M_APPLICATIONS, 16#0102).
-define(M_CHILDREN, 16#0103).
-define(M_PROCESSES, 16#0104).
-define(M_STATE, 16#0105).
-define(M_NODES, 16#0106).
-define(M_SOURCE, 16#0107).

-define(E_TIMEOUT, 7).
-define(E_FAILED, 9).
-define(E_NOT_FOUND, 16#8001).
-define(E_NOT_SUPPORTED, 16#8002).
-define(E_TOO_LARGE, 16#8003).
-define(E_NOT_LOCAL, 16#8004).
-define(E_BAD_REQUEST, 16#8005).
-define(E_STATE_CHANGED, 16#8006).

-define(SCHEMA, 1).
-define(VSN, <<"0.2.0">>).

%% Spec §8.8.2 defaults, plus the scale guards.
-define(PROCESS_ROWS, 2000).
-define(CHILDREN, 500).
-define(STATE_TIMEOUT, 2000).
-define(RESPONSE_BUDGET, 1048576).
-define(CALL_TIMEOUT, 5000).
-define(MAX_CHILDREN, 10000).
-define(MAX_STATE_MEMORY, 67108864).
-define(REF_LIMIT, 8).
%% SOURCE: modules and functions per request.
-define(SOURCE_LIMIT, 64).
%% Incremental PROCESSES streams per session (ADR 0292).
-define(STREAMS, 16).
%% Readers of a PROCESSES answer's rows, and the row count from which more than one is used.
-define(ROW_READERS, 4).
-define(PARALLEL_ROWS, 256).

%% Incremental PROCESSES walk state (ADR 0292).
-record(d, {refs, budget, old, new, gone = [], rows = [], sent = 0, same = 0}).

bad_request() -> ?E_BAD_REQUEST.

%% Operations answered directly by the connection process.
-spec inline(non_neg_integer(), map()) -> {reply, term()} | worker | unknown.
inline(?M_NODES, Params) -> {reply, catching(fun() -> nodes_snapshot(Params) end)};
inline(M, _) when M >= ?M_INFO, M =< ?M_STATE -> worker;
inline(?M_SOURCE, _) -> worker;
inline(_, _) -> unknown.

%% How long a worker may run before the connection process kills it (ms).
-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(?M_STATE, P) -> int(timeout, P, ?STATE_TIMEOUT, 1, 60000) + 1000;
deadline(_, P) -> int(timeout, P, ?CALL_TIMEOUT, 1, 60000) + 1000.

-spec run(non_neg_integer(), map(), non_neg_integer()) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(Method, Params, HostMax) ->
    run(Method, Params, HostMax, none).

%% `Cache` is the connection's ETS table for incremental PROCESSES streams, or `none`.
-spec run(non_neg_integer(), map(), non_neg_integer(), ets:tid() | none) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(Method, Params, _HostMax, Cache) ->
    put(iridis_cache, Cache),
    catching(fun() -> op(Method, Params) end).

catching(F) ->
    try F() of
        {ok, Truncated, Term} -> {ok, Truncated, term_to_binary(Term)};
        {error, _, _, _} = E -> E
    catch
        throw:{error, _, _, _} = E -> E
    end.

op(?M_INFO, _P) -> info();
op(?M_APPLICATIONS, P) -> applications(P);
op(?M_CHILDREN, P) -> children(P);
op(?M_PROCESSES, P) -> processes(P);
op(?M_STATE, P) -> state(P);
op(?M_SOURCE, P) -> source(P).

fail(Code, Fmt, Args) -> fail(Code, Fmt, Args, #{}).
fail(Code, Fmt, Args, Detail) ->
    throw({error, Code, iolist_to_binary(io_lib:format(Fmt, Args)), term_to_binary(Detail)}).

int(K, P, Default, Lo, Hi) ->
    case maps:get(K, P, Default) of
        V when is_integer(V) -> max(Lo, min(Hi, V));
        _ -> fail(?E_BAD_REQUEST, "parameter ~p must be an integer", [K])
    end.

bool(K, P) -> maps:get(K, P, false) =:= true.

%% ---------------------------------------------------------------------------------------
%% INFO: identity of the VM for RT-01.

info() ->
    {ok, false,
     #{schema => ?SCHEMA,
       helper_vsn => ?VSN,
       node => node(),
       alive => is_alive(),
       dist => dist_state(),
       otp_release => bin(erlang:system_info(otp_release)),
       erts_vsn => bin(erlang:system_info(version)),
       elixir_vsn => elixir_vsn(),
       uptime_ms => element(1, erlang:statistics(wall_clock)),
       system_time_ms => erlang:system_time(millisecond),
       os_pid => bin(os:getpid()),
       process_count => erlang:system_info(process_count),
       process_limit => erlang:system_info(process_limit),
       %% native | no_plus_d | otp_too_old | unavailable (DBG-02, ADR 0525; additive key)
       debugger => debugger_status(),
       limits => #{process_rows => ?PROCESS_ROWS, children => ?CHILDREN,
                   state_timeout_ms => ?STATE_TIMEOUT, depth => 8, elements => 100,
                   binary_bytes => 4096, response_bytes => ?RESPONSE_BUDGET,
                   max_children => ?MAX_CHILDREN, max_state_memory => ?MAX_STATE_MEMORY}}}.

debugger_status() ->
    case catch iridis_dbg:status() of
        S when is_atom(S) -> S;
        _ -> unavailable
    end.

%% The helper starts before Elixir does (its -s runs first), so the elixir application may
%% not be loaded yet: read the version from elixir.app on the code path instead.
elixir_vsn() ->
    case application:get_key(elixir, vsn) of
        {ok, V} -> bin(V);
        _ ->
            case code:where_is_file("elixir.app") of
                non_existing -> undefined;
                Path ->
                    case file:consult(Path) of
                        {ok, [{application, elixir, Props}]} ->
                            bin(proplists:get_value(vsn, Props, ""));
                        _ -> undefined
                    end
            end
    end.

%% net_kernel:get_state/0 (OTP 25+) is a local query; only the non-secret keys are kept.
dist_state() ->
    case catch net_kernel:get_state() of
        #{started := _} = M -> maps:with([started, name_type, name_domain], M);
        _ -> #{started => no}
    end.

bin(B) when is_binary(B) -> B;
bin(L) when is_list(L) ->
    case unicode:characters_to_binary(L) of
        B when is_binary(B) -> B;
        _ -> <<>>
    end;
bin(_) -> <<>>.

%% ---------------------------------------------------------------------------------------
%% APPLICATIONS: running applications and their top supervisors.

applications(P) ->
    Timeout = int(timeout, P, ?CALL_TIMEOUT, 1, 60000),
    Apps = case catch application:which_applications(Timeout) of
               L when is_list(L) -> L;
               _ -> fail(?E_TIMEOUT, "application controller did not answer", [])
           end,
    Limit = int(limit, P, 500, 1, 5000),
    {Kept, Omitted} = take(Apps, Limit),
    %% Rows may grow at the end (ADR 0104): the top supervisor's registered name is the
    %% 5th element (E-02's tree labels it; registered_name needs no signal to the process).
    Rows = [begin
                Top = top_supervisor(App),
                TopName = case is_pid(Top) of
                              true -> registered_name(Top);
                              false -> undefined
                          end,
                {App, bin(Desc), bin(Vsn), Top, TopName}
            end || {App, Desc, Vsn} <- Kept],
    {ok, Omitted > 0, #{apps => Rows, omitted => Omitted}}.

top_supervisor(App) ->
    case application_controller:get_master(App) of
        Master when is_pid(Master) ->
            case catch application_master:get_child(Master) of
                {Pid, _Mod} when is_pid(Pid) -> Pid;
                _ -> undefined
            end;
        _ ->
            undefined
    end.

take(List, Limit) ->
    case length(List) of
        N when N =< Limit -> {List, 0};
        N -> {lists:sublist(List, Limit), N - Limit}
    end.

%% ---------------------------------------------------------------------------------------
%% CHILDREN: one supervisor expansion.

children(P) ->
    Pid = resolve(maps:get(target, P, undefined)),
    Timeout = int(timeout, P, ?CALL_TIMEOUT, 1, 60000),
    Limit = int(limit, P, ?CHILDREN, 1, 100000),
    Max = int(max_children, P, ?MAX_CHILDREN, 1, 100000000),
    %% Incremental refresh (ADR 0292): a supervisor's children change only when it runs
    %% (it traps exits, so a child's exit is a message it must handle), and running costs
    %% reductions. If its reductions still equal the stamp of the host's last full answer,
    %% nothing changed: answer without calling it. `reductions` is read without signalling
    %% the process, so the check neither disturbs nor changes it (the supervisor check
    %% below reads its dictionary, which does; so it comes after). Nothing is sent to the
    %% process on this path.
    %% Our own reads of the supervisor since (a PROCESSES row, the supervisor check when
    %% its parent was listed) moved its reductions too; `only_probed` tells those apart.
    case maps:get(if_unchanged, P, undefined) of
        Stamp when is_integer(Stamp) ->
            R = reductions(Pid),
            case R =:= Stamp orelse only_probed(Pid, Stamp, R) of
                true -> {ok, false, #{unchanged => true, stamp => Stamp, pid => Pid}};
                false -> children_1(Pid, P, Timeout, Limit, Max)
            end;
        _ ->
            children_1(Pid, P, Timeout, Limit, Max)
    end.

children_1(Pid, P, Timeout, Limit, Max) ->
    is_supervisor(Pid) orelse
        fail(?E_NOT_SUPPORTED, "~p is not a supervisor", [Pid]),
    %% which_children cannot paginate: count first and refuse targets beyond the tested
    %% scale unless the user confirmed (spec §8.8.2).
    Counts = call(Pid, count_children, Timeout),
    Total = proplists:get_value(specs, Counts, 0),
    Total =< Max orelse bool(confirm, P) orelse
        fail(?E_TOO_LARGE, "supervisor has ~b children (more than ~b); confirm to list them",
             [Total, Max], #{count => Total, limit => Max}),
    All = call(Pid, which_children, Timeout),
    {Kept, Omitted} = take(All, Limit),
    Rows = [child_row(C) || C <- Kept],
    {ok, Omitted > 0, #{children => Rows, total => length(All), omitted => Omitted,
                        stamp => settled_reductions(Pid), pid => Pid}}.

%% Reductions read by the caller (no signal to the target; does not change them).
reductions(Pid) ->
    case erlang:process_info(Pid, reductions) of
        {reductions, R} -> R;
        undefined -> fail(?E_NOT_FOUND, "process not found", [])
    end.

%% The stamp after our own calls. The target is still finishing them (and may garbage
%% collect a large reply) when the reply arrives, so read until it is idle: a
%% process_info signal item (current_function) is handled by the target and costs it
%% exactly one reduction, so two barrier+read rounds that differ by exactly one mean it did
%% nothing else in between. Gives up after a few rounds (a busy supervisor): the stamp then
%% just fails to match next time, which costs one full answer, never a wrong one.
settled_reductions(Pid) ->
    settled_reductions(Pid, barrier_read(Pid), 8).

settled_reductions(_Pid, R, 0) ->
    R;
settled_reductions(Pid, R, N) ->
    case barrier_read(Pid) of
        R1 when R1 =:= R + 1 -> R1;
        R1 -> settled_reductions(Pid, R1, N - 1)
    end.

barrier_read(Pid) ->
    _ = erlang:process_info(Pid, current_function),
    case erlang:process_info(Pid, reductions) of
        {reductions, R} -> R;
        undefined -> 0
    end.

child_row({Id, Child, Type, Modules}) ->
    %% Only children whose spec says `supervisor` are checked (and offered for expansion):
    %% the check reads the child's process dictionary, which signals the child, costs ~2 us
    %% and bumps its reductions (ADR 0292). The CHILDREN op itself still refuses a target
    %% that is not a supervisor.
    {Name, Sup} = case is_pid(Child) of
                      true when Type =:= supervisor -> {registered_name(Child), probed_is_supervisor(Child)};
                      true -> {registered_name(Child), false};
                      false -> {undefined, false}
                  end,
    {iridis_helper_term:bound_small(Id), Child, Type,
     iridis_helper_term:bound_small(Modules), Name, Sup}.

registered_name(Pid) ->
    case erlang:process_info(Pid, registered_name) of
        {registered_name, N} when is_atom(N) -> N;
        _ -> undefined
    end.

call(Pid, Request, Timeout) ->
    try
        gen_server:call(Pid, Request, Timeout)
    catch
        exit:{timeout, _} -> fail(?E_TIMEOUT, "~p did not answer within ~b ms", [Pid, Timeout]);
        exit:{noproc, _} -> fail(?E_NOT_FOUND, "process not found", []);
        exit:{Reason, _} when Reason =:= normal; Reason =:= shutdown; Reason =:= killed ->
            fail(?E_NOT_FOUND, "process exited", []);
        exit:_ -> fail(?E_FAILED, "~p did not answer the request", [Pid])
    end.

%% Supervisors (Erlang supervisor, Elixir Supervisor, DynamicSupervisor, PartitionSupervisor,
%% Task.Supervisor, Registry) all carry {supervisor, Module, 1} as '$initial_call'.
is_supervisor(Pid) ->
    case erlang:process_info(Pid, {dictionary, '$initial_call'}) of
        {_, {supervisor, _, _}} -> true;
        _ -> false
    end.

%% [`is_supervisor/1`] of a child being listed, recorded as one of our own reads.
probed_is_supervisor(Pid) ->
    R0 = quiet_reductions(Pid),
    Sup = is_supervisor(Pid),
    Sup andalso probed(get(iridis_cache), Pid, R0, quiet_reductions(Pid)),
    Sup.

%% ---------------------------------------------------------------------------------------
%% Our own reads of supervisors (P-07, ADR 0395).
%%
%% A CHILDREN stamp is the supervisor's reductions. Reading a process's signal items costs
%% it exactly one reduction (see settled_reductions/1), so a PROCESSES row of the
%% supervisor, or the supervisor check when its parent is listed, moves the stamp although
%% its children did not change: the GUI refreshes the tree and the process table together,
%% so every incremental tree refresh listed most supervisors again. Per supervisor, the
%% connection's cache keeps {From, To}: reductions moved from From to To by our reads alone.
%% A read extends the run only if the reductions it saw before and after differ by exactly
%% one (the read itself) and the run ended where this read started; anything else ends the
%% run. A stamp inside the run, with the reductions still at its end, means the supervisor
%% has not run since the stamp except for our reads. A read racing with the check can only
%% make it miss (a full answer), never claim a change that happened did not.

%% Reductions read without a signal to the process; `undefined` for a dead process.
quiet_reductions(Pid) ->
    case erlang:process_info(Pid, reductions) of
        {reductions, R} -> R;
        undefined -> undefined
    end.

probed(none, _Pid, _R0, _R1) ->
    ok;
probed(undefined, _Pid, _R0, _R1) ->
    ok;
probed(Tab, Pid, R0, R1) when is_integer(R0), R1 =:= R0 + 1 ->
    Key = {probed, Pid},
    case ets:lookup(Tab, Key) of
        [{_, From, R0}] -> ets:insert(Tab, {Key, From, R1});
        _ -> ets:insert(Tab, {Key, R0, R1})
    end,
    ok;
probed(_Tab, _Pid, R, R) ->
    ok;
probed(Tab, Pid, _R0, _R1) ->
    ets:delete(Tab, {probed, Pid}),
    ok.

only_probed(Pid, Stamp, R) ->
    case get(iridis_cache) of
        Tab when Tab =:= none; Tab =:= undefined -> false;
        Tab ->
            case ets:lookup(Tab, {probed, Pid}) of
                [{_, From, To}] -> From =< Stamp andalso Stamp =< To andalso R =:= To;
                [] -> false
            end
    end.

%% ---------------------------------------------------------------------------------------
%% PROCESSES: metadata rows for a bounded set of PIDs.

processes(P) ->
    Limit = int(limit, P, ?PROCESS_ROWS, 1, 100000),
    Refs = int(refs_limit, P, ?REF_LIMIT, 0, 1000),
    Budget = int(budget, P, ?RESPONSE_BUDGET, 1024, 16777216),
    {Total, Kept} = case maps:get(pids, P, all) of
                        all -> first_processes(Limit);
                        L when is_list(L) -> {length(L), element(1, take(L, Limit))};
                        _ -> fail(?E_BAD_REQUEST, "pids must be `all` or a list", [])
                    end,
    erase(iridis_behaviours),
    case delta_stream(maps:get(delta, P, undefined)) of
        none ->
            {Rows, Count} = rows(read_rows(Kept, Refs, false), Budget, [], 0),
            Omitted = Total - Count,
            {ok, Omitted > 0, #{rows => Rows, total => Total, omitted => Omitted}};
        {Tab, Stream, Old} ->
            delta(Tab, Stream, Old, Kept, Total, Refs, Budget)
    end.

%% The first `Limit` processes and how many there are. OTP 28+ walks the process table with
%% an iterator and stops after `Limit` (0.1 ms for 2,000 of 10,000 processes);
%% `erlang:processes/0` lists all of them first (1.5 ms; P-07, ADR 0394). Both go in
%% process-table order, so the rows are the same.
first_processes(Limit) ->
    Erlang = erlang,
    try Erlang:processes_iterator() of
        It -> {erlang:system_info(process_count), take_iter(It, Limit, [])}
    catch
        error:undef ->
            All = erlang:processes(),
            {length(All), element(1, take(All, Limit))}
    end.

take_iter(_It, 0, Acc) ->
    lists:reverse(Acc);
take_iter(It, N, Acc) ->
    Erlang = erlang,
    case Erlang:processes_next(It) of
        {Pid, It1} -> take_iter(It1, N - 1, [Pid | Acc]);
        none -> lists:reverse(Acc)
    end.

rows([], _Budget, Acc, N) ->
    {lists:reverse(Acc), N};
rows([Row | Rest], Budget, Acc, N) ->
    case Budget - erlang:external_size(Row) of
        Left when Left >= 0 -> rows(Rest, Left, [Row | Acc], N + 1);
        _ -> {lists:reverse(Acc), N}
    end.

%% Rows of many processes are read by up to ?ROW_READERS processes in parallel (P-07,
%% ADR 0394). A row's signal items (current function, dictionary, memory, links,
%% monitors) wait for the target to handle the signal, ~3 us per process, so one reader is
%% bound by those waits rather than by a CPU: 2,000 rows take ~6.7 ms in one reader and
%% ~3.6 ms in four. The readers are linked to this request's worker, so a cancel or deadline
%% that kills it kills them. Each row comes back in its PID's place, so answers are the same
%% as from one reader. `Stamped`: also the stamp read right after the row (delta answers).
read_rows(Pids, Refs, Stamped) ->
    Tab = get(iridis_cache),
    Read = fun(Pid) -> read_row(Tab, Pid, Refs, Stamped) end,
    case length(Pids) of
        N when N < ?PARALLEL_ROWS ->
            [Read(Pid) || Pid <- Pids];
        N ->
            Readers = max(1, min(?ROW_READERS, erlang:system_info(schedulers_online))),
            Size = (N + Readers - 1) div Readers,
            Parent = self(),
            Tags = [begin
                        Tag = make_ref(),
                        spawn_link(fun() -> Parent ! {Tag, read_chunk(Read, Chunk)} end),
                        Tag
                    end || Chunk <- chunks(Pids, Size)],
            lists:append([receive
                              {Tag, {ok, Rows}} -> Rows;
                              {Tag, {raise, C, R, St}} -> erlang:raise(C, R, St)
                          end || Tag <- Tags])
    end.

%% A row, recorded as one of our reads if it is a supervisor's (`Tab`: the connection's
%% cache). `Stamped`: with the stamp read after it.
read_row(Tab, Pid, Refs, Stamped) ->
    R0 = case is_pid(Pid) andalso node(Pid) =:= node() of
             true -> quiet_reductions(Pid);
             false -> undefined
         end,
    Row = row(Pid, Refs),
    Stamp = Stamped andalso tuple_size(Row) > 2 andalso stamp(Pid),
    case tuple_size(Row) > 2 andalso element(tuple_size(Row), Row) =:= supervisor of
        true ->
            R1 = case Stamp of
                     {R, _} -> R;
                     _ -> quiet_reductions(Pid)
                 end,
            probed(Tab, Pid, R0, R1);
        false ->
            ok
    end,
    case Stamped of
        true -> {Row, Stamp};
        false -> Row
    end.

%% A reader's rows, or what it raised (a host-supplied non-PID fails the request).
read_chunk(Read, Chunk) ->
    try
        {ok, [Read(Pid) || Pid <- Chunk]}
    catch
        C:R:St -> {raise, C, R, St}
    end.

chunks([], _Size) ->
    [];
chunks(L, Size) when length(L) =< Size ->
    [L];
chunks(L, Size) ->
    {A, B} = lists:split(Size, L),
    [A | chunks(B, Size)].

%% Incremental PROCESSES (ADR 0292). The host names a stream (0-15) and the `base` of the
%% last answer it applied for it; the helper keeps, per stream, the base and a stamp
%% {Reductions, QueueLen} per PID it sent. A process whose stamp is unchanged has not run
%% and has received nothing since, so its row is unchanged: it is not sent (and not read
%% beyond two items that need no signal to the process, ~0.1 us instead of ~4 us). A base
%% the helper does not hold (first request, a lost answer, a race with another request on
%% the stream) gets a full answer, so host and helper never disagree about what the host
%% has. Rows cut by the byte budget are not recorded, so they are sent again next time.
delta_stream(#{stream := S} = D) when is_integer(S), S >= 0, S < ?STREAMS ->
    case get(iridis_cache) of
        undefined -> none;
        none -> none;
        Tab ->
            Base = maps:get(base, D, 0),
            Old = case ets:lookup(Tab, {stamps, S}) of
                      [{_, B, Map}] when B =:= Base, is_integer(Base), Base > 0 -> {Base, Map};
                      _ -> {0, none}
                  end,
            {Tab, S, Old}
    end;
delta_stream(_) ->
    none.

delta(Tab, Stream, {FromBase, Old0}, Kept, Total, Refs, Budget) ->
    %% The stamps of the PIDs still selected (maps:with/2 is a BIF) are the starting point of
    %% the new stamp map, so an unchanged row costs a lookup and two cheap process_info
    %% items, and nothing is rebuilt for it.
    {Old, Gone0} = case Old0 of
                       none -> {none, []};
                       _ ->
                           Present = maps:with(Kept, Old0),
                           {Present, [Pid || Pid <- maps:keys(Old0), not maps:is_key(Pid, Present)]}
                   end,
    D0 = #d{refs = Refs, budget = Budget, old = Old,
            new = case Old of none -> #{}; _ -> Old end, gone = Gone0},
    %% Which rows are sent in full (unknown, or the stamp moved) is decided first; those
    %% rows are then read in parallel, and the answer is assembled in the selection's order.
    Marked = [{Pid, changed(Pid, Old)} || Pid <- Kept],
    Read = read_rows([Pid || {Pid, true} <- Marked], Refs, true),
    D = delta_rows(Marked, Read, D0),
    Base = erlang:unique_integer([positive]),
    true = ets:insert(Tab, {{stamps, Stream}, Base, D#d.new}),
    Omitted = Total - D#d.sent - D#d.same,
    {ok, Omitted > 0,
     #{rows => lists:reverse(D#d.rows), total => Total, omitted => Omitted,
       delta => Old =/= none, from => FromBase, base => Base, same => D#d.same,
       gone => D#d.gone}}.

%% Whether `Pid`'s row is sent in full: the host does not have it, or its stamp moved.
changed(_Pid, none) ->
    true;
changed(Pid, Old) ->
    case maps:find(Pid, Old) of
        {ok, Stamp} -> stamp(Pid) =/= Stamp;
        error -> true
    end.

delta_rows([], _Read, D) ->
    D;
delta_rows([{_Pid, false} | Rest], Read, D) ->
    delta_rows(Rest, Read, D#d{same = D#d.same + 1});
delta_rows([{Pid, true} | Rest], [Got | Read], D) ->
    delta_rows(Rest, Read, delta_full(Pid, Got, D)).

%% A row that is sent in full, with its stamp read after the row: reading the row's signal
%% items cost the process one reduction. Once the byte budget is used up no further row is
%% sent (as in the full answer), but unchanged rows still count: they cost nothing and stay
%% valid on the host. A row not recorded (dead, not local, over budget) is dropped from the
%% stamps and, if the host had it, reported as gone.
delta_full(Pid, _Got, D = #d{budget = 0}) ->
    drop(Pid, D);
delta_full(Pid, {Row, Stamp}, D = #d{budget = Budget}) ->
    case Budget - erlang:external_size(Row) of
        Left when Left >= 0 ->
            D1 = D#d{budget = Left, rows = [Row | D#d.rows], sent = D#d.sent + 1},
            case Stamp of
                {_, _} = St -> D1#d{new = (D1#d.new)#{Pid => St}};
                _ -> drop(Pid, D1)
            end;
        _ ->
            drop(Pid, D#d{budget = 0})
    end.

drop(Pid, D = #d{old = Old, new = New}) ->
    case Old =/= none andalso maps:is_key(Pid, Old) of
        true -> D#d{new = maps:remove(Pid, New), gone = [Pid | D#d.gone]};
        false -> D
    end.

stamp(Pid) when is_pid(Pid) ->
    case node(Pid) =:= node() andalso erlang:process_info(Pid, [reductions, message_queue_len]) of
        [{reductions, R}, {message_queue_len, Q}] -> {R, Q};
        _ -> undefined
    end;
stamp(_) ->
    undefined.

-define(ROW_ITEMS, [registered_name, current_function, {dictionary, '$initial_call'},
                    initial_call, status, message_queue_len, memory, reductions, links,
                    monitors, {dictionary, '$ancestors'}]).

row(Pid, Refs) when is_pid(Pid) ->
    case node(Pid) =:= node() of
        false -> {Pid, not_local};
        true ->
            case erlang:process_info(Pid, ?ROW_ITEMS) of
                undefined -> {Pid, dead};
                [{_, Reg}, {_, Cur}, {_, IC}, {_, IC0}, {_, Status}, {_, MQ}, {_, Mem},
                 {_, Reds}, {_, Links}, {_, Mons}, {_, Anc}] ->
                    Initial = case IC of
                                  {_, _, _} -> IC;
                                  _ -> IC0
                              end,
                    {Pid, reg(Reg), Cur, Initial, Status, MQ, Mem, Reds,
                     length(Links), lists:sublist(Links, Refs),
                     length(Mons), [mon(M) || M <- lists:sublist(Mons, Refs)],
                     parent(Anc), behaviour(Cur, IC)}
            end
    end;
row(Other, _Refs) ->
    fail(?E_BAD_REQUEST, "not a pid: ~0P", [Other, 4]).

reg([]) -> undefined;
reg(N) -> N.

mon({process, P}) -> P;
mon({port, P}) -> P;
mon({_, Other}) -> iridis_helper_term:bound_small(Other).

parent([A | _]) -> A;
parent(_) -> undefined.

%% gen_server | gen_statem | gen_event | supervisor | undefined, without touching the
%% process: its '$initial_call' and current function, else the behaviours its initial
%% module declares (for a busy or hibernating process).
behaviour(_Cur, {supervisor, _, _}) -> supervisor;
behaviour({gen_server, _, _}, _) -> gen_server;
behaviour({gen_statem, _, _}, _) -> gen_statem;
behaviour({gen_event, _, _}, _) -> gen_event;
behaviour(_Cur, {M, init, 1}) when is_atom(M) -> declared(M);
behaviour(_, _) -> undefined.

declared(M) ->
    Cache = case get(iridis_behaviours) of
                undefined -> #{};
                C -> C
            end,
    case Cache of
        #{M := B} -> B;
        _ ->
            B = declared_1(M),
            put(iridis_behaviours, Cache#{M => B}),
            B
    end.

declared_1(M) ->
    case erlang:module_loaded(M) of
        false -> undefined;
        true ->
            Attrs = try M:module_info(attributes) catch _:_ -> [] end,
            Bs = lists:append([V || {K, V} <- Attrs, K =:= behaviour orelse K =:= behavior, is_list(V)]),
            pick(Bs)
    end.

pick(Bs) ->
    Has = fun(X) -> lists:member(X, Bs) end,
    case {Has(gen_server) orelse Has('Elixir.GenServer'), Has(gen_statem),
          Has(supervisor) orelse Has('Elixir.Supervisor'), Has(gen_event)} of
        {true, _, _, _} -> gen_server;
        {_, true, _, _} -> gen_statem;
        {_, _, true, _} -> supervisor;
        {_, _, _, true} -> gen_event;
        _ -> undefined
    end.

%% ---------------------------------------------------------------------------------------
%% STATE: one bounded sys:get_state snapshot (RT-03).

state(P) ->
    Pid = resolve(maps:get(target, P, undefined)),
    Timeout = int(timeout, P, ?STATE_TIMEOUT, 1, 60000),
    MaxMem = int(max_memory, P, ?MAX_STATE_MEMORY, 0, 1 bsl 40),
    Info = erlang:process_info(Pid, [memory, current_function, {dictionary, '$initial_call'}]),
    Info =:= undefined andalso fail(?E_NOT_FOUND, "process not found", []),
    [{_, Mem}, {_, Cur}, {_, IC}] = Info,
    erase(iridis_behaviours),
    Behaviour = behaviour(Cur, IC),
    Behaviour =:= undefined andalso
        fail(?E_NOT_SUPPORTED,
             "~p is not an idle gen_server, gen_statem, gen_event or supervisor process", [Pid]),
    %% The state is copied into this worker: refuse huge processes unless confirmed.
    Mem =< MaxMem orelse bool(confirm, P) orelse
        fail(?E_TOO_LARGE, "process uses ~b bytes (more than ~b); confirm to snapshot it",
             [Mem, MaxMem], #{memory => Mem, limit => MaxMem}),
    T0 = erlang:monotonic_time(microsecond),
    State = try
                sys:get_state(Pid, Timeout)
            catch
                exit:{timeout, _} ->
                    fail(?E_TIMEOUT, "state call timed out after ~b ms", [Timeout],
                         #{timeout_ms => Timeout});
                exit:{noproc, _} -> fail(?E_NOT_FOUND, "process not found", []);
                exit:{Reason, _} when Reason =:= normal; Reason =:= shutdown; Reason =:= killed ->
                    fail(?E_NOT_FOUND, "process exited", []);
                exit:_ -> fail(?E_FAILED, "sys:get_state failed for ~p", [Pid])
            end,
    Elapsed = erlang:monotonic_time(microsecond) - T0,
    Opts = maps:with([depth, elems, bin, budget], P),
    Mask = not bool(unmask, P),
    Path = case maps:get(path, P, []) of
               L when is_list(L), length(L) =< 64 -> L;
               _ -> fail(?E_BAD_REQUEST, "path must be a list of at most 64 steps", [])
           end,
    Offset = int(offset, P, 0, 0, 1 bsl 40),
    %% Lazy expansion (ADR 0294): `path` selects a subterm of this fresh snapshot and
    %% `offset` the first element of a page of a collection; the bounds apply to what is
    %% selected. A value under a secret-named key stays masked when reached by a path.
    {Sub, PathMasked} = case walk(State, Path, Mask) of
                            %% Paging into {secret_key, Value} would show Value unmasked.
                            {ok, {K, _} = Pair} when Mask, Offset > 0 ->
                                case iridis_helper_term:is_secret(K) of
                                    true -> {masked, true};
                                    false -> {Pair, false}
                                end;
                            {ok, T} -> {T, false};
                            masked -> {masked, true};
                            changed ->
                                fail(?E_STATE_CHANGED,
                                     "the state changed: the selected part no longer exists", [])
                        end,
    {Selected, Remaining} = case {PathMasked, Offset} of
                                {true, _} -> {Sub, 0};
                                {false, 0} -> {Sub, 0};
                                {false, _} -> page(Sub, Offset, elems(P))
                            end,
    {Bounded, #{truncated := Trunc, masked := Masked}} =
        case PathMasked of
            true -> {{'$iridis', masked, term}, #{truncated => false, masked => 1}};
            false -> iridis_helper_term:bound(Selected, Opts#{mask => Mask})
        end,
    {ok, Trunc orelse Remaining > 0,
     #{pid => Pid, behaviour => Behaviour, module => module(IC), state => Bounded,
       truncated => Trunc, masked => Masked, memory => Mem, elapsed_us => Elapsed,
       remaining => Remaining}}.

elems(P) -> int(elems, P, 100, 1, 100000).

%% Path steps: {elem, I} (0-based) into a tuple or list; {key, K} into a map, where K is
%% {atom, Text}, {bin, Bytes}, {int, I} or {pos, I} (position in maps:iterator/1 order,
%% for keys of other types). Atom keys are matched by text: host strings never become
%% atoms (spec §8.8.2).
walk(T, [], _Mask) ->
    {ok, T};
walk(T, [{elem, I} | Rest], Mask) when is_tuple(T), is_integer(I), I >= 0, I < tuple_size(T) ->
    case Mask andalso tuple_size(T) =:= 2 andalso I =:= 1 andalso
         iridis_helper_term:is_secret(element(1, T)) of
        true -> masked;
        false -> walk(element(I + 1, T), Rest, Mask)
    end;
walk(T, [{elem, I} | Rest], Mask) when is_list(T), is_integer(I), I >= 0 ->
    case nth(T, I) of
        {ok, X} -> walk(X, Rest, Mask);
        error -> changed
    end;
walk(T, [{key, K} | Rest], Mask) when is_map(T) ->
    case find_key(maps:iterator(T), K, 0) of
        {ok, Key, V} ->
            case Mask andalso iridis_helper_term:is_secret(Key) of
                true -> masked;
                false -> walk(V, Rest, Mask)
            end;
        error ->
            changed
    end;
walk(_, _, _) ->
    changed.

nth([X | _], 0) -> {ok, X};
nth([_ | T], I) -> nth(T, I - 1);
nth(_, _) -> error.

find_key(It, Spec, Pos) ->
    case maps:next(It) of
        none -> error;
        {K, V, It1} ->
            case key_matches(K, Spec, Pos) of
                true -> {ok, K, V};
                false -> find_key(It1, Spec, Pos + 1)
            end
    end.

key_matches(K, {atom, Text}, _) when is_atom(K), is_binary(Text) -> atom_to_binary(K, utf8) =:= Text;
key_matches(K, {bin, B}, _) when is_binary(K) -> K =:= B;
key_matches(K, {int, I}, _) when is_integer(K) -> K =:= I;
key_matches(_, {pos, I}, Pos) -> I =:= Pos;
key_matches(_, _, _) -> false.

%% Elements [Offset, Offset + N) of a collection, and how many follow them. Maps page in
%% maps:iterator/1 order without `__struct__` (it is shown with the first page).
page(T, Offset, N) when is_list(T) ->
    case skip(T, Offset) of
        {ok, Tail} ->
            {Page, Rest} = split_n(Tail, N, []),
            {Page, count_proper(Rest, 0)};
        error -> fail(?E_STATE_CHANGED, "the state changed: the list is shorter now", [])
    end;
page(T, Offset, N) when is_tuple(T) ->
    Size = tuple_size(T),
    Offset =< Size orelse fail(?E_STATE_CHANGED, "the state changed: the tuple is smaller now", []),
    Last = min(Size, Offset + N),
    {list_to_tuple([element(I, T) || I <- lists:seq(Offset + 1, Last)]), Size - Last};
page(T, Offset, N) when is_map(T) ->
    Size = map_size(T) - case maps:is_key('__struct__', T) of true -> 1; false -> 0 end,
    Offset =< Size orelse fail(?E_STATE_CHANGED, "the state changed: the map is smaller now", []),
    Pairs = map_page(maps:iterator(T), Offset, N, []),
    {maps:from_list(Pairs), Size - Offset - length(Pairs)};
page(_, _, _) ->
    fail(?E_STATE_CHANGED, "the state changed: the selected part is not a collection", []).

skip(L, 0) -> {ok, L};
skip([_ | T], I) -> skip(T, I - 1);
skip(_, _) -> error.

split_n(Rest, 0, Acc) -> {lists:reverse(Acc), Rest};
split_n([H | T], N, Acc) -> split_n(T, N - 1, [H | Acc]);
split_n(Rest, _, Acc) -> {lists:reverse(Acc), Rest}.

count_proper([_ | T], N) -> count_proper(T, N + 1);
count_proper(_, N) -> N.

map_page(_It, _Skip, 0, Acc) -> lists:reverse(Acc);
map_page(It, Skip, N, Acc) ->
    case maps:next(It) of
        none -> lists:reverse(Acc);
        {'__struct__', _, It1} -> map_page(It1, Skip, N, Acc);
        {_K, _V, It1} when Skip > 0 -> map_page(It1, Skip - 1, N, Acc);
        {K, V, It1} -> map_page(It1, 0, N - 1, [{K, V} | Acc])
    end.

module({supervisor, M, _}) -> M;
module({M, _, _}) when is_atom(M) -> M;
module(_) -> undefined.

%% A local PID or a registered name given as text. Names are matched against the
%% registered atoms by text, never converted (spec §8.8.2).
resolve(Pid) when is_pid(Pid) ->
    node(Pid) =:= node() orelse
        fail(?E_NOT_LOCAL, "~p belongs to another node; the helper never contacts other nodes", [Pid]),
    is_process_alive(Pid) orelse fail(?E_NOT_FOUND, "process not found", []),
    Pid;
resolve({name, Name}) when is_binary(Name) ->
    case [whereis(N) || N <- registered(), atom_to_binary(N, utf8) =:= Name] of
        [Pid] when is_pid(Pid) -> Pid;
        _ -> fail(?E_NOT_FOUND, "no process is registered as ~ts", [Name])
    end;
resolve(_) ->
    fail(?E_BAD_REQUEST, "target must be a pid or {name, Binary}", []).

%% ---------------------------------------------------------------------------------------
%% SOURCE: where loaded modules and functions come from (spec §8.8.3, ADR 0295).
%%
%% Params: `modules => [Name]` and `functions => [{Module, Function, Arity}]`, names as
%% binaries, at most 64 each. Names are matched against the loaded modules by text (no atom
%% is created). Per module: the compiled source path (compile info), the object code path
%% (code:which/1), and code:module_status/1, which compares the loaded code with the beam on
%% disk (`modified`: the VM runs older code than the last compile), plus the beam's mtime.
%% Function lines come from the module's documentation chunk (EEP 48; Elixir writes an
%% entry, with its line, for every public function, including @impl callbacks).

source(P) ->
    Mods = names(maps:get(modules, P, []), "modules"),
    Funs = case maps:get(functions, P, []) of
               L when is_list(L), length(L) =< ?SOURCE_LIMIT -> L;
               _ -> fail(?E_BAD_REQUEST, "functions must be a list of at most ~b", [?SOURCE_LIMIT])
           end,
    FunMods = [M || {M, _, _} <- Funs, is_binary(M)],
    Wanted = maps:from_list([{N, true} || N <- Mods ++ FunMods]),
    Loaded = maps:from_list([{B, M} || M <- erlang:loaded(),
                                       B <- [atom_to_binary(M, utf8)],
                                       maps:is_key(B, Wanted)]),
    ModRows = [module_row(N, maps:get(N, Loaded, undefined)) || N <- Mods],
    FunRows = [fun_row(F, Loaded) || F <- Funs],
    {ok, false, #{modules => ModRows, functions => FunRows}}.

names(L, What) when is_list(L), length(L) =< ?SOURCE_LIMIT ->
    [N || N <- L, is_binary(N) orelse fail(?E_BAD_REQUEST, "~s must be binaries", [What])];
names(_, What) ->
    fail(?E_BAD_REQUEST, "~s must be a list of at most ~b names", [What, ?SOURCE_LIMIT]).

module_row(Name, undefined) ->
    {Name, not_loaded, undefined, undefined, undefined, undefined};
module_row(_Name, M) ->
    Which = case code:which(M) of
                W when is_list(W) -> bin(W);
                W when is_atom(W) -> W  % preloaded | cover_compiled | non_existing
            end,
    Status = try code:module_status(M) catch _:_ -> unknown end,
    Source = try proplists:get_value(source, M:module_info(compile)) of
                 S when is_list(S) -> bin(S);
                 _ -> undefined
             catch _:_ -> undefined
             end,
    Mtime = case is_binary(Which) andalso file:read_file_info(Which, [{time, posix}]) of
                {ok, Info} -> element(6, Info);  % #file_info.mtime
                _ -> undefined
            end,
    {M, Status, Which, Source, Mtime, module_line(M)}.

fun_row({ModB, FunB, Arity}, Loaded) when is_binary(ModB), is_binary(FunB), is_integer(Arity) ->
    case maps:get(ModB, Loaded, undefined) of
        undefined -> {ModB, FunB, Arity, not_loaded};
        M -> {M, FunB, Arity, fun_line(M, FunB, Arity)}
    end;
fun_row(_, _) ->
    fail(?E_BAD_REQUEST, "functions must be {Module, Function, Arity} with binary names", []).

%% EEP 48 docs of M, read once per request (the chunk is on disk; ~0.1-2 ms per module).
docs(M) ->
    Key = {iridis_docs, M},
    case get(Key) of
        undefined ->
            D = try code:get_doc(M) of
                    {ok, Docs} -> Docs;
                    _ -> none
                catch _:_ -> none
                end,
            put(Key, D),
            D;
        D -> D
    end.

module_line(M) ->
    case docs(M) of
        {docs_v1, Anno, _, _, _, _, _} -> anno_line(Anno);
        _ -> undefined
    end.

fun_line(M, FunB, Arity) ->
    case docs(M) of
        {docs_v1, _, _, _, _, _, Entries} ->
            case [Anno || {{Kind, F, A}, Anno, _, _, _} <- Entries,
                          Kind =:= function orelse Kind =:= macro, A =:= Arity,
                          atom_to_binary(F, utf8) =:= FunB] of
                [Anno | _] -> anno_line(Anno);
                [] -> undefined
            end;
        _ -> undefined
    end.

anno_line(Anno) ->
    try erl_anno:line(Anno) of
        L when is_integer(L), L > 0 -> L;
        _ -> undefined
    catch _:_ -> undefined
    end.

%% ---------------------------------------------------------------------------------------
%% NODES: the node list snapshot (RT-04, spec §8.8.4). BIFs only: no net_kernel calls, no
%% connections, no cookies.

nodes_snapshot(P) ->
    Limit = int(limit, P, 1000, 1, 100000),
    {Visible, OV} = take(erlang:nodes(visible), Limit),
    {Hidden, OH} = take(erlang:nodes(hidden), Limit),
    {ok, OV + OH > 0,
     #{node => node(), alive => is_alive(), visible => Visible, hidden => Hidden,
       omitted => OV + OH}}.
