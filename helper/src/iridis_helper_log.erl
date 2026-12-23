%% Readable output (ticket O-01; ADRs 0797-0799): a Logger handler that tells the IDE how
%% each log event the console shows was formatted, so the console's readable view gets
%% exact entries (where a message ends, its level, metadata the format leaves out, a crash
%% report's state and last message as bounded, masked terms) instead of guessing from text.
%%
%% Methods 0x03E0-0x03EF, capability bit 9 (512), every VM the IDE starts with the helper,
%% OTP 27+:
%%
%%   LOG_START  0x03E0  Installs the handler `iridis_helper_log` with the default handler's
%%                      level, filters and formatter, so it sees exactly the events the
%%                      console prints and formats them the same way. Starts the collector.
%%   LOG_READ   0x03E1  Records after a sequence number (at most `limit`); waits (long poll)
%%                      up to `wait` ms when there are none, then answers within 20 ms of
%%                      the first one.
%%   LOG_STOP   0x03E2  Removes the handler and stops the collector.
%%
%% Events 0x04E0-0x04EF are reserved; none is sent (reads are polled, so a flood costs the
%% host nothing it did not ask for).
%%
%% The handler runs in the process that logs, as every handler does: it formats the event
%% with the default handler's formatter as it is at that moment (Elixir's Logger replaces
%% it when its application starts, after the helper loaded, so a copy taken at LOG_START
%% would format differently from the console), takes the first
%% line and the line count, a few metadata values and, for a crash report, the bounded and
%% masked state and last message (iridis_helper_term:bound/2, DBG-07's masking), and sends
%% that small record to the collector with `nosuspend`. When the collector is behind by
%% ?QUEUE_MAX messages the record is counted and dropped instead. The collector keeps the
%% newest ?RING records. Nothing here can raise into the logging process: every step is
%% wrapped, and logger removes a handler that raises.
-module(iridis_helper_log).

-export([caps/0, inline/1, deadline/2, run/3]).
-export([log/2, adding_handler/1, removing_handler/1]).
-export([collector/1]).

-define(CAP_LOG, 512).
-define(M_LOG_START, 16#03E0).
-define(M_LOG_READ, 16#03E1).
-define(M_LOG_STOP, 16#03E2).

-define(ID, iridis_helper_log).
-define(COLLECTOR, iridis_helper_log_collector).
-define(E_BAD_REQUEST, 16#8005).
-define(E_FAILED, 9).

-define(RING, 20000).
-define(QUEUE_MAX, 5000).
-define(READ_WAIT_MAX, 10000).
-define(READ_LIMIT_MAX, 4096).
-define(COALESCE_MS, 20).
-define(FIRST_MAX, 4096).

-define(TRY(E), (try E catch _:_ -> '$iridis_log_error' end)).

-spec caps() -> non_neg_integer().
caps() -> ?CAP_LOG.

-spec inline(non_neg_integer()) -> worker | unknown.
inline(M) when M >= ?M_LOG_START, M =< ?M_LOG_STOP -> worker;
inline(_) -> unknown.

-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(?M_LOG_READ, P) -> int(wait, P, 0, 0, ?READ_WAIT_MAX) + 3000;
deadline(_, _) -> 5000.

-spec run(non_neg_integer(), map(), term()) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(Method, Params, _Cache) ->
    try op(Method, Params) of
        Term -> {ok, false, term_to_binary(Term)}
    catch
        throw:{error, _, _, _} = E -> E;
        _:_ -> {error, ?E_FAILED, <<"log request failed">>, <<>>}
    end.

fail(Fmt, Args) ->
    throw({error, ?E_BAD_REQUEST, iolist_to_binary(io_lib:format(Fmt, Args)), <<>>}).

int(K, P, Default, Lo, Hi) ->
    case maps:get(K, P, Default) of
        V when is_integer(V) -> max(Lo, min(Hi, V));
        _ -> fail("parameter ~p must be an integer", [K])
    end.

%% ---------------------------------------------------------------------------------------
%% Requests

op(?M_LOG_START, _P) ->
    Collector = ensure_collector(),
    Default = case logger:get_handler_config(default) of
                  {ok, C} -> C;
                  _ -> #{}
              end,
    Formatter = maps:get(formatter, Default, {logger_formatter, #{}}),
    Config = #{level => maps:get(level, Default, all),
               filters => maps:get(filters, Default, []),
               filter_default => maps:get(filter_default, Default, log),
               formatter => Formatter,
               config => #{collector => Collector}},
    _ = ?TRY(logger:remove_handler(?ID)),
    case logger:add_handler(?ID, ?MODULE, Config) of
        ok -> #{installed => true, default => Default =/= #{}};
        {error, _} -> #{installed => false, default => Default =/= #{}}
    end;
op(?M_LOG_READ, P) ->
    After = int('after', P, 0, 0, 1 bsl 62),
    Limit = int(limit, P, 1024, 1, ?READ_LIMIT_MAX),
    Wait = int(wait, P, 0, 0, ?READ_WAIT_MAX),
    case whereis(?COLLECTOR) of
        undefined ->
            #{records => [], next => After, dropped => 0, running => false};
        C ->
            Ref = erlang:monitor(process, C),
            C ! {read, self(), Ref, After, Limit, Wait},
            receive
                {Ref, Answer} ->
                    erlang:demonitor(Ref, [flush]),
                    Answer#{running => true};
                {'DOWN', Ref, process, _, _} ->
                    #{records => [], next => After, dropped => 0, running => false}
            after Wait + 2000 ->
                erlang:demonitor(Ref, [flush]),
                #{records => [], next => After, dropped => 0, running => true}
            end
    end;
op(?M_LOG_STOP, _P) ->
    _ = ?TRY(logger:remove_handler(?ID)),
    case whereis(?COLLECTOR) of
        undefined -> ok;
        C -> exit(C, shutdown)
    end,
    #{stopped => true};
op(M, _) ->
    fail("unknown log method ~p", [M]).

%% ---------------------------------------------------------------------------------------
%% The handler (runs in the logging process)

-spec adding_handler(map()) -> {ok, map()}.
adding_handler(Config) -> {ok, Config}.

-spec removing_handler(map()) -> ok.
removing_handler(_Config) -> ok.

-spec log(map(), map()) -> ok.
log(Event, #{formatter := Own, config := #{collector := C}}) ->
    _ = ?TRY(case erlang:process_info(C, message_queue_len) of
                 {message_queue_len, N} when N < ?QUEUE_MAX ->
                     {FMod, FConf} = current_formatter(Own),
                     Rec = record(Event, FMod, FConf),
                     erlang:send(C, {record, Rec}, [nosuspend]);
                 {message_queue_len, _} ->
                     C ! dropped;
                 _ ->
                     ok
             end),
    ok;
log(_, _) ->
    ok.

%% The default handler's formatter now (one ETS lookup), else the one copied at LOG_START.
current_formatter(Own) ->
    case logger:get_handler_config(default) of
        {ok, #{formatter := {M, Conf}}} when is_atom(M) -> {M, Conf};
        _ -> Own
    end.

record(Event = #{level := Level, meta := Meta}, FMod, FConf) ->
    Text = unicode:characters_to_binary(FMod:format(Event, FConf)),
    {First, Lines} = first_and_count(Text),
    R0 = #{first => First, lines => Lines, level => Level},
    R1 = meta(Meta, R0),
    report(Event, R1).

first_and_count(Text) ->
    Lines = length(binary:matches(Text, <<"\n">>)),
    Trailing = byte_size(Text) > 0 andalso binary:last(Text) =:= $\n,
    Count = case Trailing of
                true -> max(1, Lines);
                false -> Lines + 1
            end,
    First = case binary:match(Text, <<"\n">>) of
                {P, _} -> binary:part(Text, 0, min(P, ?FIRST_MAX));
                nomatch -> binary:part(Text, 0, min(byte_size(Text), ?FIRST_MAX))
            end,
    {First, Count}.

meta(Meta, R) ->
    R1 = case maps:get(request_id, Meta, undefined) of
             Id when is_binary(Id), byte_size(Id) =< 256 -> R#{request_id => Id};
             _ -> R
         end,
    R2 = case maps:get(application, Meta, undefined) of
             A when is_atom(A), A =/= undefined -> R1#{application => A};
             _ -> R1
         end,
    R3 = case maps:get(mfa, Meta, undefined) of
             {M, _F, _Ar} when is_atom(M) -> R2#{module => M};
             _ -> R2
         end,
    R4 = case {maps:get(file, Meta, undefined), maps:get(line, Meta, undefined)} of
             {F, L} when is_list(F), is_integer(L) ->
                 R3#{file => unicode:characters_to_binary(F), line => L};
             {F, L} when is_binary(F), is_integer(L) -> R3#{file => F, line => L};
             _ -> R3
         end,
    case maps:get(pid, Meta, undefined) of
        P when is_pid(P) -> R4#{pid => list_to_binary(pid_to_list(P))};
        _ -> R4
    end.

-define(BOUND, #{depth => 8, elems => 100, bin => 1024, budget => 262144, mask => true}).

report(#{msg := {report, #{label := {gen_server, terminate}} = Rep}}, R) ->
    R1 = R#{report => gen_server_terminate},
    R2 = bounded(state, maps:get(state, Rep, undefined), R1),
    R3 = bounded(last_message, maps:get(last_message, Rep, undefined), R2),
    case maps:get(name, Rep, undefined) of
        N when is_atom(N) -> R3#{name => N};
        _ -> R3
    end;
report(#{msg := {report, #{label := {proc_lib, crash}}}}, R) ->
    R#{report => crash_report};
report(#{msg := {report, #{label := {supervisor, _}}}}, R) ->
    R#{report => supervisor_report};
report(#{msg := {report, #{label := {'Elixir.Task.Supervisor', terminating}}}}, R) ->
    R#{report => task_terminate};
report(_, R) ->
    R.

bounded(_Key, undefined, R) ->
    R;
bounded(Key, Term, R) ->
    case ?TRY(iridis_helper_term:bound(Term, ?BOUND)) of
        {Bounded, #{masked := M, truncated := T}} ->
            R#{Key => #{value => Bounded, masked => M, truncated => T}};
        _ ->
            R
    end.

%% ---------------------------------------------------------------------------------------
%% The collector: a ring of records and the waiting reads.

ensure_collector() ->
    case whereis(?COLLECTOR) of
        undefined ->
            Conn = whereis(iridis_helper),
            Pid = spawn(?MODULE, collector, [Conn]),
            try register(?COLLECTOR, Pid) of
                true -> Pid
            catch
                error:badarg ->
                    exit(Pid, kill),
                    whereis(?COLLECTOR)
            end;
        Pid ->
            Pid
    end.

-record(c, {seq = 0 :: non_neg_integer(),
            ring = queue:new() :: queue:queue(),
            size = 0 :: non_neg_integer(),
            dropped = 0 :: non_neg_integer(),
            waiter = none :: none | {pid(), reference(), non_neg_integer(), pos_integer(),
                                     reference() | none, reference() | none}}).

-spec collector(pid() | undefined) -> no_return().
collector(Conn) ->
    %% Nothing outlives the connection.
    case Conn of
        P when is_pid(P) -> erlang:monitor(process, P);
        _ -> ok
    end,
    process_flag(message_queue_data, off_heap),
    loop(#c{}).

loop(C) ->
    receive
        {record, Rec} ->
            loop(maybe_answer(push(Rec, C)));
        dropped ->
            loop(C#c{dropped = C#c.dropped + 1});
        {read, From, Ref, After, Limit, Wait} ->
            loop(read(From, Ref, After, Limit, Wait, C));
        {wait_over, TRef} ->
            loop(answer_if(TRef, C));
        {'DOWN', _, process, _, _} ->
            _ = ?TRY(logger:remove_handler(?ID)),
            exit(normal);
        _ ->
            loop(C)
    end.

push(Rec, C = #c{seq = S, ring = Q, size = N}) ->
    S1 = S + 1,
    Q1 = queue:in(Rec#{seq => S1}, Q),
    case N + 1 > ?RING of
        true -> C#c{seq = S1, ring = element(2, queue:out(Q1)), dropped = C#c.dropped + 1};
        false -> C#c{seq = S1, ring = Q1, size = N + 1}
    end.

%% Records up to `After` reached the host: they are not kept any longer.
acknowledge(After, C = #c{ring = Q, size = N}) ->
    case queue:peek(Q) of
        {value, #{seq := S}} when S =< After ->
            acknowledge(After, C#c{ring = queue:drop(Q), size = N - 1});
        _ ->
            C
    end.

after_(After, Limit, #c{ring = Q}) ->
    L = [R || R = #{seq := S} <- queue:to_list(Q), S > After],
    lists:sublist(L, Limit).

answer(From, Ref, After, Limit, C) ->
    Recs = after_(After, Limit, C),
    Next = case Recs of
               [] -> max(After, C#c.seq);
               _ -> maps:get(seq, lists:last(Recs))
           end,
    From ! {Ref, #{records => Recs, next => Next, dropped => C#c.dropped}},
    C#c{waiter = none}.

read(From, Ref, After, Limit, Wait, C) ->
    C0 = cancel_waiter(acknowledge(After, C)),
    case C0#c.seq > After orelse Wait =:= 0 of
        true ->
            answer(From, Ref, After, Limit, C0);
        false ->
            TRef = make_ref(),
            erlang:send_after(Wait, self(), {wait_over, TRef}),
            C0#c{waiter = {From, Ref, After, Limit, TRef, none}}
    end.

%% A new record for a waiting read: answer after ?COALESCE_MS, with what came by then.
maybe_answer(C = #c{waiter = {From, Ref, After, Limit, TRef, none}}) ->
    _ = TRef,
    CRef = make_ref(),
    erlang:send_after(?COALESCE_MS, self(), {wait_over, CRef}),
    C#c{waiter = {From, Ref, After, Limit, TRef, CRef}};
maybe_answer(C) ->
    C.

answer_if(T, C = #c{waiter = {From, Ref, After, Limit, TRef, CRef}})
  when T =:= TRef; T =:= CRef ->
    answer(From, Ref, After, Limit, C);
answer_if(_, C) ->
    C.

cancel_waiter(C = #c{waiter = {From, Ref, After, _, _, _}}) ->
    %% A newer read replaces it: the old one gets an empty answer now.
    From ! {Ref, #{records => [], next => After, dropped => C#c.dropped}},
    C#c{waiter = none};
cancel_waiter(C) ->
    C.
