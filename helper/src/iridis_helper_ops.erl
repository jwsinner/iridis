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

-export([inline/2, run/3, deadline/2, bad_request/0]).

-define(M_INFO, 16#0101).
-define(M_APPLICATIONS, 16#0102).
-define(M_CHILDREN, 16#0103).
-define(M_PROCESSES, 16#0104).
-define(M_STATE, 16#0105).
-define(M_NODES, 16#0106).

-define(E_TIMEOUT, 7).
-define(E_FAILED, 9).
-define(E_NOT_FOUND, 16#8001).
-define(E_NOT_SUPPORTED, 16#8002).
-define(E_TOO_LARGE, 16#8003).
-define(E_NOT_LOCAL, 16#8004).
-define(E_BAD_REQUEST, 16#8005).

-define(SCHEMA, 1).
-define(VSN, <<"0.1.0">>).

%% Spec §8.8.2 defaults, plus the scale guards.
-define(PROCESS_ROWS, 2000).
-define(CHILDREN, 500).
-define(STATE_TIMEOUT, 2000).
-define(RESPONSE_BUDGET, 1048576).
-define(CALL_TIMEOUT, 5000).
-define(MAX_CHILDREN, 10000).
-define(MAX_STATE_MEMORY, 67108864).
-define(REF_LIMIT, 8).

bad_request() -> ?E_BAD_REQUEST.

%% Operations answered directly by the connection process.
-spec inline(non_neg_integer(), map()) -> {reply, term()} | worker | unknown.
inline(?M_NODES, Params) -> {reply, catching(fun() -> nodes_snapshot(Params) end)};
inline(M, _) when M >= ?M_INFO, M =< ?M_STATE -> worker;
inline(_, _) -> unknown.

%% How long a worker may run before the connection process kills it (ms).
-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(?M_STATE, P) -> int(timeout, P, ?STATE_TIMEOUT, 1, 60000) + 1000;
deadline(_, P) -> int(timeout, P, ?CALL_TIMEOUT, 1, 60000) + 1000.

-spec run(non_neg_integer(), map(), non_neg_integer()) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(Method, Params, _HostMax) ->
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
op(?M_STATE, P) -> state(P).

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
       limits => #{process_rows => ?PROCESS_ROWS, children => ?CHILDREN,
                   state_timeout_ms => ?STATE_TIMEOUT, depth => 8, elements => 100,
                   binary_bytes => 4096, response_bytes => ?RESPONSE_BUDGET,
                   max_children => ?MAX_CHILDREN, max_state_memory => ?MAX_STATE_MEMORY}}}.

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
    Rows = [{App, bin(Desc), bin(Vsn), top_supervisor(App)} || {App, Desc, Vsn} <- Kept],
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
    {ok, Omitted > 0, #{children => Rows, total => length(All), omitted => Omitted}}.

child_row({Id, Child, Type, Modules}) ->
    {Name, Sup} = case is_pid(Child) of
                      true -> {registered_name(Child), is_supervisor(Child)};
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

%% ---------------------------------------------------------------------------------------
%% PROCESSES: metadata rows for a bounded set of PIDs.

processes(P) ->
    Limit = int(limit, P, ?PROCESS_ROWS, 1, 100000),
    Refs = int(refs_limit, P, ?REF_LIMIT, 0, 1000),
    Budget = int(budget, P, ?RESPONSE_BUDGET, 1024, 16777216),
    Pids = case maps:get(pids, P, all) of
               all -> erlang:processes();
               L when is_list(L) -> L;
               _ -> fail(?E_BAD_REQUEST, "pids must be `all` or a list", [])
           end,
    Total = length(Pids),
    {Kept, _} = take(Pids, Limit),
    erase(iridis_behaviours),
    {Rows, Count} = rows(Kept, Refs, Budget, [], 0),
    Omitted = Total - Count,
    {ok, Omitted > 0, #{rows => Rows, total => Total, omitted => Omitted}}.

rows([], _Refs, _Budget, Acc, N) ->
    {lists:reverse(Acc), N};
rows([Pid | Rest], Refs, Budget, Acc, N) ->
    Row = row(Pid, Refs),
    case Budget - erlang:external_size(Row) of
        Left when Left >= 0 -> rows(Rest, Refs, Left, [Row | Acc], N + 1);
        _ -> {lists:reverse(Acc), N}
    end.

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
    {Bounded, #{truncated := Trunc, masked := Masked}} =
        iridis_helper_term:bound(State, Opts#{mask => Mask}),
    {ok, Trunc,
     #{pid => Pid, behaviour => Behaviour, module => module(IC), state => Bounded,
       truncated => Trunc, masked => Masked, memory => Mem, elapsed_us => Elapsed}}.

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
%% NODES: the node list snapshot (RT-04, spec §8.8.4). BIFs only: no net_kernel calls, no
%% connections, no cookies.

nodes_snapshot(P) ->
    Limit = int(limit, P, 1000, 1, 100000),
    {Visible, OV} = take(erlang:nodes(visible), Limit),
    {Hidden, OH} = take(erlang:nodes(hidden), Limit),
    {ok, OV + OH > 0,
     #{node => node(), alive => is_alive(), visible => Visible, hidden => Hidden,
       omitted => OV + OH}}.
