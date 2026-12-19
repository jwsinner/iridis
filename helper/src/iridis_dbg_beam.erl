%% BEAM-only debugging (DBG-07; ADRs 0600-0609): mailboxes, waiting callers, message-scoped
%% breakpoints, break on raise, and the glue between the agent (`iridis_dbg`) and its two
%% helpers, the watcher (`iridis_dbg_watch`: paused servers' callers, held callers, the
%% message a GenServer handles) and the recorder (`iridis_dbg_trace`: raise notices, crash
%% events, call history).
%%
%% Everything here runs in the agent or in a short-lived worker it spawns; nothing runs user
%% code. Previews are rendered by preview/2 below, a pure Elixir-style printer with the
%% agent's secret predicate, a depth, element and byte budget (ADR 0604): mailboxes, call
%% history and crash reports can hold large terms (a `Plug.Conn`), and rendering them must
%% neither call `Inspect` nor cost more than the budget.
%%
%% Break on raise (ADR 0602): instrumented modules get a breakable raise point before each
%% raise call (rewrite/1), enabled only while break on raise is on.
%%
%% OTP 29+ with `+D` only (iridis_dbg:available/0); compiled with OTP 27 like the rest of the
%% helper (ADR 0106). Host strings never become atoms: atoms in patterns are matched by text.
-module(iridis_dbg_beam).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([start/2, stop/1, request/4, policy/2, after_request/2, paused/1, resumed/1,
         sync_raises/2, is_raise_line/1, raise_point/1, raise_site/4, raise_stopped/2,
         frames/1, valid_scope/1, in_scope/2, match/2, rewrite/1, preview/1, preview/2,
         preview/3, message_kind/1, mailbox/5, kind_of/1, exception_message/1, exception/2,
         project_module/2, analyse/1]).
%% A mailbox longer than this is counted, not copied (`process_info(_, messages)` copies the
%% whole queue: there is no bounded read).
-define(MAX_MAILBOX_READ, 50000).
-define(MAX_PAGE, 500).
%% Pattern specs: nesting and size.
-define(MAX_SPEC_DEPTH, 16).
-define(MAX_SPEC_NODES, 256).
%% Preview budget: nesting, elements per collection, bytes.
-define(P_DEPTH, 6).
-define(P_ELEMS, 20).
-define(P_BYTES, 480).

%% ---------------------------------------------------------------------------------------
%% Lifecycle (called by the agent)

%% Beam state, kept in the agent's record: #{watch, trace, raise, notices, crash (booleans),
%% armed => #{Module => MD5}: modules whose raise points are on}.
-spec start(pid(), map()) -> map().
start(Owner, Opts) ->
    Secret = maps:get(secret, Opts, fun iridis_dbg_vars:is_secret/1),
    Watch = case ?TRY(iridis_dbg_watch:start(self(), Secret)) of
                {ok, W} -> W;
                _ -> undefined
            end,
    Trace = case ?TRY(iridis_dbg_trace:start(self(), Owner, Secret)) of
                {ok, T} -> T;
                _ -> undefined
            end,
    %% Crash events are on by default: they cost nothing until a process crashes.
    _ = Trace =/= undefined andalso
        ?TRY(iridis_dbg_trace:options(Trace, #{crash_events => true})) =:= ok,
    #{watch => Watch, trace => Trace, raise => false, notices => true, crash => true,
      armed => #{}}.

-spec stop(map()) -> ok.
stop(Beam) ->
    _ = sync_raises([], Beam#{raise := false}),
    [?TRY(P ! {stop, self()}) || K <- [watch, trace], P <- [maps:get(K, Beam, undefined)],
                                 is_pid(P)],
    ok.

%% The step policy's project root also says which modules and processes are the project's
%% for raise notices, crash events and the call history.
-spec policy(map(), map()) -> ok.
policy(Policy, Beam) ->
    case maps:get(trace, Beam, undefined) of
        T when is_pid(T) -> iridis_dbg_trace:policy(T, Policy);
        _ -> ok
    end.

%% After a breakpoint request (DBG-08's pending ones too): the watcher follows the
%% message-scope targets.
-spec after_request(term(), map()) -> ok.
after_request(Req, Bps) when element(1, Req) =:= set_breakpoint;
                             element(1, Req) =:= clear_breakpoint;
                             element(1, Req) =:= set_pending;
                             element(1, Req) =:= clear_pending;
                             element(1, Req) =:= arm_pending ->
    case erlang:whereis(iridis_dbg_watch) of
        W when is_pid(W) ->
            Targets = lists:usort([T || _ := #{scope := {message, T, _, _}} <- Bps]),
            W ! {targets, Targets},
            ok;
        _ ->
            ok
    end;
after_request(_, _) ->
    ok.

-spec paused(pid()) -> ok.
paused(Pid) ->
    notify({paused, Pid, erlang:monotonic_time(millisecond)}).

-spec resumed(pid()) -> ok.
resumed(Pid) ->
    notify({resumed, Pid}).

notify(Msg) ->
    case erlang:whereis(iridis_dbg_watch) of
        W when is_pid(W) -> W ! Msg, ok;
        _ -> ok
    end.

%% ---------------------------------------------------------------------------------------
%% Requests: {beam, Req} to the agent.
%%
%%   {mailbox, Pid, Offset, Limit} | {callers, [Pid]} | {hold_callers, Pid, boolean()}
%%   | {options, #{break_on_raise, raise_notices, crash_events}}
%%   | {history_start, [Pid]} | {history_stop, [Pid] | all}
%%   | {history, Pid, Before :: integer() | latest, Limit}
%%
%% Ctx: #{paused => the agent's paused map, secret => predicate}.

-spec request(term(), {pid(), term()}, map(), map()) -> {term(), map()}.
request({mailbox, Pid, Off, Lim}, {ReplyTo, Tag}, Beam, #{secret := Secret})
  when is_pid(Pid), is_integer(Off), Off >= 0, is_integer(Lim), Lim > 0 ->
    _ = spawn(?MODULE, mailbox, [Pid, Off, min(Lim, ?MAX_PAGE), Secret, {ReplyTo, Tag}]),
    {noreply, Beam};
request({callers, Pids}, {ReplyTo, Tag}, Beam, _Ctx)
  when is_list(Pids), length(Pids) =< 64 ->
    Ps = [P || P <- Pids, is_pid(P)],
    to(watch, fun(W) -> W ! {callers, Ps, ReplyTo, Tag}, ok end, Beam);
request({hold_callers, Pid, Hold}, {ReplyTo, Tag}, Beam, #{paused := Paused})
  when is_pid(Pid), is_boolean(Hold) ->
    case is_map_key(Pid, Paused) orelse not Hold of
        true -> to(watch, fun(W) -> W ! {hold, Pid, Hold, ReplyTo, Tag}, ok end, Beam);
        false -> {{error, not_paused}, Beam}
    end;
request({options, Opts}, _From, Beam0, _Ctx) when is_map(Opts) ->
    Get = fun(K, Old) ->
                  case maps:get(K, Opts, Old) of
                      B when is_boolean(B) -> B;
                      _ -> Old
                  end
          end,
    Raise = Get(break_on_raise, maps:get(raise, Beam0)),
    Notices = Get(raise_notices, maps:get(notices, Beam0)),
    Crash = Get(crash_events, maps:get(crash, Beam0)),
    Beam = Beam0#{raise := Raise, notices := Notices, crash := Crash},
    _ = case maps:get(trace, Beam) of
            T when is_pid(T) ->
                iridis_dbg_trace:options(T, #{raise_notices => Raise andalso Notices,
                                              crash_events => Crash});
            _ -> ok
        end,
    {{ok, #{break_on_raise => Raise, raise_notices => Notices, crash_events => Crash}},
     Beam};
request({history_start, Pids}, {ReplyTo, Tag}, Beam, _Ctx)
  when is_list(Pids), length(Pids) =< 16 ->
    Local = [P || P <- Pids, is_pid(P), node(P) =:= node()],
    to(trace, fun(T) -> iridis_dbg_trace:history_start(T, Local, {ReplyTo, Tag}) end, Beam);
request({history_stop, Which}, {ReplyTo, Tag}, Beam, _Ctx)
  when Which =:= all; is_list(Which) ->
    to(trace, fun(T) -> iridis_dbg_trace:history_stop(T, Which, {ReplyTo, Tag}) end, Beam);
request({history, Pid, Before, Lim}, {ReplyTo, Tag}, Beam, _Ctx)
  when is_pid(Pid), Before =:= latest orelse is_integer(Before),
       is_integer(Lim), Lim > 0 ->
    Page = min(Lim, ?MAX_PAGE),
    to(trace, fun(T) -> iridis_dbg_trace:history(T, Pid, Before, Page, {ReplyTo, Tag}) end,
       Beam).

to(Key, Send, Beam) ->
    case maps:get(Key, Beam, undefined) of
        P when is_pid(P) ->
            case is_process_alive(P) of
                true -> ok = Send(P), {noreply, Beam};
                false -> {{error, beam_unavailable}, Beam}
            end;
        _ ->
            {{error, beam_unavailable}, Beam}
    end.

%% ---------------------------------------------------------------------------------------
%% Mailbox (a worker per request; the paused process is never touched beyond
%% process_info/2, which reads its queue without running it)

-spec mailbox(pid(), non_neg_integer(), pos_integer(), fun(), {pid(), term()}) -> ok.
mailbox(Pid, Off, Lim, Secret, {ReplyTo, Tag}) ->
    _ = put(iridis_dbg_secret, Secret),
    Reply = try mailbox_view(Pid, Off, Lim)
            catch _:_ -> {error, internal}
            end,
    ReplyTo ! {iridis_dbg_reply, Tag, Reply},
    ok.

mailbox_view(Pid, Off, Lim) ->
    Items = [message_queue_len, links, monitors, monitored_by, trap_exit, status,
             registered_name],
    case erlang:process_info(Pid, Items) of
        undefined ->
            {error, noproc};
        Info ->
            [{message_queue_len, Len}, {links, Links}, {monitors, Mons},
             {monitored_by, MonBy}, {trap_exit, Trap}, {status, Status},
             {registered_name, Name}] = Info,
            {Msgs, Read} = case Len =< ?MAX_MAILBOX_READ of
                               true ->
                                   case erlang:process_info(Pid, messages) of
                                       {messages, Ms} -> {page(Ms, Off, Lim), true};
                                       _ -> {[], false}
                                   end;
                               false ->
                                   {[], false}
                           end,
            Views = [(message_kind(M))#{index => I} || {I, M} <- Msgs],
            {ok, #{pid => Pid, total => Len, offset => Off, messages => Views, read => Read,
                   registered_name => case Name of [] -> undefined; _ -> Name end,
                   links => [L || L <- Links, is_pid(L)],
                   ports => length([L || L <- Links, is_port(L)]),
                   monitors => [P || {process, P} <- Mons, is_pid(P)],
                   monitor_names => [atom_to_binary(N, utf8)
                                     || {process, {N, _Node}} <- Mons, is_atom(N)],
                   monitored_by => [P || P <- MonBy, is_pid(P)],
                   trap_exit => Trap, status => Status}}
    end.

page(Ms, Off, Lim) ->
    page(Ms, 0, Off, Lim, []).

page(_, _, _, 0, Acc) -> lists:reverse(Acc);
page([], _, _, _, Acc) -> lists:reverse(Acc);
page([_ | T], I, Off, Lim, Acc) when I < Off -> page(T, I + 1, Off, Lim, Acc);
page([M | T], I, Off, Lim, Acc) -> page(T, I + 1, Off, Lim - 1, [{I, M} | Acc]).

%% What a message is, in OTP's terms: a GenServer call or cast with who sent it, a system
%% message (sys), an exit signal or monitor message turned message, an I/O request, a timer
%% message, or anything else ("info").
-spec message_kind(term()) -> map().
message_kind({'$gen_call', {From, _}, Req}) when is_pid(From) ->
    #{kind => call, from => From, preview => preview(Req)};
message_kind({'$gen_call', _, Req}) ->
    #{kind => call, preview => preview(Req)};
message_kind({'$gen_cast', Req}) ->
    #{kind => cast, preview => preview(Req)};
message_kind({system, {From, _}, Req}) when is_pid(From) ->
    #{kind => system, from => From, preview => preview(Req)};
message_kind({system, _, Req}) ->
    #{kind => system, preview => preview(Req)};
message_kind({'EXIT', From, Reason}) when is_pid(From); is_port(From) ->
    #{kind => exit, from => From, preview => preview(Reason)};
message_kind({'DOWN', _Ref, process, From, Reason}) when is_pid(From) ->
    #{kind => down, from => From, preview => preview(Reason)};
message_kind({'DOWN', _Ref, process, {Name, _Node}, Reason}) when is_atom(Name) ->
    #{kind => down, preview => preview(Reason)};
message_kind({io_request, From, _, Req}) when is_pid(From) ->
    #{kind => io, from => From, preview => preview(Req)};
message_kind({timeout, Ref, Msg}) when is_reference(Ref) ->
    #{kind => timer, preview => preview(Msg)};
message_kind(M) ->
    #{kind => info, preview => preview(M)}.

%% ---------------------------------------------------------------------------------------
%% Break on raise (ADR 0602)
%%
%% Every module the agent instruments is recompiled with each `erlang:error/1,2,3`,
%% `erlang:throw/1`, `erlang:exit/1` and `erlang:raise/3` call, `erlang:error(R, ...)`, written
%% as
%%
%%     begin '_iridis@rN' = R, '_iridis@rN', erlang:error('_iridis@rN', ...) end
%%
%% where the middle expression carries a line past the source's (the raise point: the site's
%% line plus ?RAISE_OFF times the class), so `beam_debug_info` gives it a breakable line of
%% its own with the reason bound and every variable of the site described. While break on
%% raise is on, the agent enables those lines in its instrumented modules; a hit there is a
%% stop at the raise site, with its variables, before the exception exists. When it is off
%% the cost is one move on the raise path only. Raise points never take a breakpoint or a step
%% (iridis_dbg_table) and never reach the IDE (frames/1). The variables are hidden like the
%% compiler's (`_name@vsn` with a non-numeric version); a pool of literal names keeps atoms
%% from being made.

-define(RAISE_OFF, 16#200000).
-define(RAISE_VARS, ['_iridis@r1', '_iridis@r2', '_iridis@r3', '_iridis@r4', '_iridis@r5', '_iridis@r6', '_iridis@r7', '_iridis@r8',
                '_iridis@r9', '_iridis@r10', '_iridis@r11', '_iridis@r12', '_iridis@r13', '_iridis@r14', '_iridis@r15', '_iridis@r16',
                '_iridis@r17', '_iridis@r18', '_iridis@r19', '_iridis@r20', '_iridis@r21', '_iridis@r22', '_iridis@r23', '_iridis@r24',
                '_iridis@r25', '_iridis@r26', '_iridis@r27', '_iridis@r28', '_iridis@r29', '_iridis@r30', '_iridis@r31', '_iridis@r32',
                '_iridis@r33', '_iridis@r34', '_iridis@r35', '_iridis@r36', '_iridis@r37', '_iridis@r38', '_iridis@r39', '_iridis@r40',
                '_iridis@r41', '_iridis@r42', '_iridis@r43', '_iridis@r44', '_iridis@r45', '_iridis@r46', '_iridis@r47', '_iridis@r48',
                '_iridis@r49', '_iridis@r50', '_iridis@r51', '_iridis@r52', '_iridis@r53', '_iridis@r54', '_iridis@r55', '_iridis@r56',
                '_iridis@r57', '_iridis@r58', '_iridis@r59', '_iridis@r60', '_iridis@r61', '_iridis@r62', '_iridis@r63', '_iridis@r64']).

-spec is_raise_line(term()) -> boolean().
is_raise_line(L) -> is_integer(L) andalso L >= ?RAISE_OFF.

%% The source line and class of a raise point's line.
-spec raise_point(pos_integer()) -> {pos_integer(), error | throw | exit}.
raise_point(L) ->
    {L rem ?RAISE_OFF, case L div ?RAISE_OFF of
                           2 -> throw;
                           3 -> exit;
                           _ -> error
                       end}.

%% Raise points on or off in the agent's instrumented modules, as break on raise says.
%% Called after each request and tick; a module is (re)armed when its code changed.
-spec sync_raises([module()], map()) -> map().
sync_raises(Mods, #{raise := true} = Beam) ->
    Armed0 = maps:get(armed, Beam, #{}),
    Armed = maps:from_list(
              [{M, Md5} || M <- Mods, Md5 <- [?TRY(erlang:get_module_info(M, md5))],
                           maps:get(M, Armed0, none) =:= Md5 orelse arm(M, true)]),
    Beam#{armed => Armed};
sync_raises(_Mods, Beam) ->
    case maps:get(armed, Beam, #{}) of
        A when map_size(A) =:= 0 ->
            Beam;
        A ->
            [arm(M, false) || M := Md5 <- A, ?TRY(erlang:get_module_info(M, md5)) =:= Md5],
            Beam#{armed => #{}}
    end.

arm(M, On) ->
    case ?TRY(erl_debugger:breakpoints(M)) of
        {ok, ByFun} ->
            Lines = lists:usort([L || _ := Ls <- ByFun, L := _ <- Ls, is_raise_line(L)]),
            [?TRY(erl_debugger:breakpoint(M, L, On)) || L <- Lines],
            true;
        _ ->
            false
    end.

%% A process at a raise point: {ok, Info} with the site's MFA and source line, the class,
%% the exception's kind and message (a struct's `message` field when it is a binary: no user
%% code), a preview of the reason, and the handler that will catch it (the first frame below
%% that holds a `catch`); skip when break on raise is off or the stack cannot be read (the
%% process runs on).
-spec raise_site(pid(), pos_integer(), map(), map()) -> {ok, map()} | skip.
raise_site(Pid, Line, Tables, #{raise := true}) ->
    case iridis_dbg_step:stack(Pid, 64) of
        {ok, Stack} ->
            case iridis_dbg_step:frames(Stack) of
                {_, _, _, [{_No, {M, _, _} = MFA, _, _} | Below]} = Frames ->
                    {Site, Class} = raise_point(Line),
                    Reason = reason(Pid, Frames, maps:get(M, Tables, none)),
                    Base = #{mfa => MFA, line => Site, class => Class,
                             caught_by => caught_by(Below)},
                    {ok, case Reason of
                             {ok, R} ->
                                 _ = raise_stopped(Pid, R),
                                 {Kind, Msg} = exception(Class, R),
                                 Base#{kind => Kind, message => Msg, preview => preview(R)};
                             error ->
                                 Base#{kind => undefined, message => undefined,
                                       preview => <<"(not readable)">>}
                         end};
                _ ->
                    skip
            end;
        error ->
            skip
    end;
raise_site(_Pid, _Line, _Tables, _Beam) ->
    skip.

%% The reason: the raise variable of the top frame (the last one bound, if several).
reason(_Pid, _Frames, none) ->
    error;
reason(Pid, Frames, Table) ->
    case iridis_dbg_step:top_entry(Frames, Table) of
        {ok, #{vars := Vs}} ->
            case lists:sort([{raise_var(N), Src} || {N, Src} <- Vs, raise_var(N) > 0]) of
                [] -> error;
                Sorted -> iridis_dbg_step:var_value(Pid, Frames, element(2, lists:last(Sorted)))
            end;
        none ->
            error
    end.

raise_var(<<"_iridis@r", N/binary>>) ->
    case string:to_integer(N) of
        {I, <<>>} when is_integer(I) -> I;
        _ -> 0
    end;
raise_var(N) when is_atom(N) ->
    raise_var(atom_to_binary(N, utf8));
raise_var(_) ->
    0.

caught_by([]) ->
    undefined;
caught_by([{_No, _MFA, _Line, Slots} | Rest]) ->
    case [C || {'catch', C} <- Slots] of
        [#{function := {_, _, _} = F} = C | _] -> #{mfa => F, line => maps:get(line, C, undefined)};
        [_ | _] -> #{mfa => undefined, line => undefined};
        [] -> caught_by(Rest)
    end.

%% The recorder skips the notice an uninstrumented caller's frame would give for this raise.
-spec raise_stopped(pid(), term()) -> ok.
raise_stopped(Pid, Reason) ->
    case erlang:whereis(iridis_dbg_trace) of
        T when is_pid(T) -> iridis_dbg_trace:raise_stopped(T, Pid, Reason);
        _ -> ok
    end.

%% `Elixir.ArgumentError` for an exception struct, the record-like tag of a tuple, else the
%% term's type.
-spec kind_of(term()) -> binary() | undefined.
kind_of(#{'__struct__' := S}) when is_atom(S) -> atom_to_binary(S, utf8);
kind_of(A) when is_atom(A) -> atom_to_binary(A, utf8);
kind_of(T) when is_tuple(T), tuple_size(T) > 0, is_atom(element(1, T)) ->
    atom_to_binary(element(1, T), utf8);
kind_of(_) -> undefined.

-spec exception_message(term()) -> binary() | undefined.
exception_message(#{'__exception__' := true, message := M}) when is_binary(M) ->
    cut(M, 2000);
exception_message(#{'__struct__' := S, '__exception__' := true} = E) ->
    struct_message(atom_to_binary(S, utf8), E);
exception_message(_) ->
    undefined.

%% The kind and message of an exception as an Elixir developer reads them: in a VM that
%% runs Elixir, an Erlang error is named by the exception Elixir turns it into (`{badkey,
%% K}` is a `KeyError`, as Logger prints it), with that exception's message built from
%% previews (no user code: no `message/1`, no Inspect implementations). Elsewhere, and for
%% throws and exits, the reason's own tag.
-spec exception(atom(), term()) -> {binary() | undefined, binary() | undefined}.
exception(error, R) when not is_map(R) ->
    case erlang:module_loaded('Elixir.Kernel') andalso erlang_error(R) of
        {Kind, Msg} -> {<<"Elixir.", Kind/binary>>, Msg};
        _ -> {kind_of(R), undefined}
    end;
exception(_Class, R) ->
    {kind_of(R), exception_message(R)}.

erlang_error(badarg) -> {<<"ArgumentError">>, <<"argument error">>};
erlang_error(badarith) ->
    {<<"ArithmeticError">>, <<"bad argument in arithmetic expression">>};
erlang_error(system_limit) -> {<<"SystemLimitError">>, <<"a system limit has been reached">>};
erlang_error(function_clause) -> {<<"FunctionClauseError">>, <<"no function clause matching">>};
erlang_error(undef) -> {<<"UndefinedFunctionError">>, <<"undefined function">>};
erlang_error({badkey, K}) -> {<<"KeyError">>, <<"key ", (preview(K, 240))/binary, " not found">>};
erlang_error({badmap, T}) -> {<<"BadMapError">>, <<"expected a map, got: ", (preview(T, 240))/binary>>};
erlang_error({badmatch, T}) ->
    {<<"MatchError">>, <<"no match of right hand side value: ", (preview(T, 240))/binary>>};
erlang_error({case_clause, T}) ->
    {<<"CaseClauseError">>, <<"no case clause matching: ", (preview(T, 240))/binary>>};
erlang_error({try_clause, T}) ->
    {<<"TryClauseError">>, <<"no try clause matching: ", (preview(T, 240))/binary>>};
erlang_error({with_clause, T}) ->
    {<<"WithClauseError">>, <<"no with clause matching: ", (preview(T, 240))/binary>>};
erlang_error({badfun, T}) ->
    {<<"BadFunctionError">>, <<"expected a function, got: ", (preview(T, 240))/binary>>};
erlang_error({badarity, {F, Args}}) when is_function(F), is_list(Args) ->
    {<<"BadArityError">>, <<(preview(F, 120))/binary, " called with ",
                            (integer_to_binary(length(Args)))/binary, " argument(s)">>};
erlang_error(_) -> false.

%% Messages of Elixir's own exceptions whose `message` field is empty (computed by
%% `message/1`, which the helper does not call).
struct_message(<<"Elixir.KeyError">>, #{key := K}) ->
    <<"key ", (preview(K, 240))/binary, " not found">>;
struct_message(<<"Elixir.MatchError">>, #{term := T}) ->
    <<"no match of right hand side value: ", (preview(T, 240))/binary>>;
struct_message(<<"Elixir.CaseClauseError">>, #{term := T}) ->
    <<"no case clause matching: ", (preview(T, 240))/binary>>;
struct_message(<<"Elixir.BadMapError">>, #{term := T}) ->
    <<"expected a map, got: ", (preview(T, 240))/binary>>;
struct_message(Kind, #{module := M, function := F, arity := A})
  when (Kind =:= <<"Elixir.FunctionClauseError">> orelse
        Kind =:= <<"Elixir.UndefinedFunctionError">>),
       is_atom(M), is_atom(F), is_integer(A) ->
    Fun = <<(module_name(M))/binary, ".", (atom_to_binary(F, utf8))/binary, "/",
            (integer_to_binary(A))/binary>>,
    case Kind of
        <<"Elixir.FunctionClauseError">> -> <<"no function clause matching in ", Fun/binary>>;
        _ -> <<"function ", Fun/binary, " is undefined or private">>
    end;
struct_message(_, _) ->
    undefined.

%% Frames as the IDE sees them: a raise point's line is its site's, its variables hidden.
-spec frames(list()) -> list().
frames(Frames) ->
    [frame(F) || F <- Frames].

frame(#{line := L} = F) when is_integer(L), L >= ?RAISE_OFF ->
    frame(F#{line := element(1, raise_point(L))});
frame(#{vars := Vs} = F) when is_list(Vs) ->
    F#{vars := [V || V <- Vs, not hidden_var(V)]};
frame(F) ->
    F.

hidden_var(#{name := <<"_iridis@", _/binary>>}) -> true;
hidden_var(_) -> false.

%% ---------------------------------------------------------------------------------------
%% Raise rewrite (iridis_dbg_compile, on the forms of every module it instruments)

-spec rewrite(list()) -> list().
rewrite(Forms) ->
    Local = local_raises(Forms),
    [case F of
         {function, A, N, Ar, Cs} -> {function, A, N, Ar, element(1, rw(Cs, {Local, ?RAISE_VARS}))};
         _ -> F
     end || F <- Forms].

%% The auto-imported raise BIFs a module calls without `erlang:` (Erlang source only: Elixir
%% always calls them remotely): not when it defines one itself or turns off its auto-import.
local_raises(Forms) ->
    Defined = [{N, A} || {function, _, N, A, _} <- Forms],
    NoAuto = lists:append([no_auto(C) || {attribute, _, compile, C} <- Forms]),
    case lists:member(all, NoAuto) of
        true -> [];
        false -> [FA || FA <- [{error, 1}, {error, 2}, {error, 3}, {throw, 1}, {exit, 1},
                               {raise, 3}],
                        not lists:member(FA, Defined), not lists:member(FA, NoAuto)]
    end.

no_auto(no_auto_import) -> [all];
no_auto({no_auto_import, L}) when is_list(L) -> L;
no_auto(L) when is_list(L) -> lists:append([no_auto(X) || X <- L]);
no_auto(_) -> [].

%% rw(Term, {Local, FreeNames}) -> {Term, {Local, FreeNames}}; names are per function.
rw({call, A, {remote, _, {atom, _, erlang}, {atom, _, F}} = Fn, Args}, Acc0) ->
    {Args1, Acc} = rw(Args, Acc0),
    raise_call(A, Fn, F, Args1, Acc);
rw({call, A, {atom, _, F} = Fn, Args}, {Local, _} = Acc0) ->
    {Args1, Acc} = rw(Args, Acc0),
    case lists:member({F, length(Args)}, Local) of
        true -> raise_call(A, Fn, F, Args1, Acc);
        false -> {{call, A, Fn, Args1}, Acc}
    end;
rw(T, Acc0) when is_tuple(T) ->
    {L, Acc} = rw(tuple_to_list(T), Acc0),
    {list_to_tuple(L), Acc};
rw([H | T], Acc0) ->
    {H1, Acc1} = rw(H, Acc0),
    {T1, Acc} = rw(T, Acc1),
    {[H1 | T1], Acc};
rw(X, Acc) ->
    {X, Acc}.

raise_call(A, Fn, error, [R | Rest], Acc) when length(Rest) =< 2 ->
    point(A, 1, R, fun(V) -> {call, A, Fn, [V | Rest]} end, Acc);
raise_call(A, Fn, throw, [R], Acc) ->
    point(A, 2, R, fun(V) -> {call, A, Fn, [V]} end, Acc);
raise_call(A, Fn, exit, [R], Acc) ->
    point(A, 3, R, fun(V) -> {call, A, Fn, [V]} end, Acc);
raise_call(A, Fn, raise, [C, R, S], Acc) ->
    K = case C of
            {atom, _, throw} -> 2;
            {atom, _, exit} -> 3;
            _ -> 1
        end,
    point(A, K, R, fun(V) -> {call, A, Fn, [C, V, S]} end, Acc);
raise_call(A, Fn, _F, Args, Acc) ->
    {{call, A, Fn, Args}, Acc}.

point(A, K, R, Call, {Local, [Name | Names]} = Acc) ->
    case erl_anno:line(A) of
        L when is_integer(L), L > 0, L < ?RAISE_OFF ->
            V = {var, A, Name},
            Point = {var, erl_anno:new(L + K * ?RAISE_OFF), Name},
            {{block, A, [{match, A, V, R}, Point, Call(V)]}, {Local, Names}};
        _ ->
            {Call(R), Acc}
    end;
point(_A, _K, R, Call, {_, []} = Acc) ->
    {Call(R), Acc}.

%% ---------------------------------------------------------------------------------------
%% Message scope: a breakpoint that stops only the GenServer Target, and only while it
%% handles a message matching a pattern (ADR 0601).
%%
%% Scope ::= {message, Target :: pid() | {name, binary()}, Spec, Source :: binary()}
%% Spec ::= any | {var, binary()} | {atom, binary()} | {int, integer()} | {float, float()}
%%        | {bin, binary()} | {tuple, [Spec]} | {list, [Spec], Spec | nil}
%%        | {map, [{Key, Spec}]} | {pin_any}         Key ::= {atom | int | bin, _}
%% The host parses the Elixir pattern (`{:add, _}`); atoms are compared by their text, so a
%% pattern never creates one.

-spec valid_scope(term()) -> boolean().
valid_scope({message, Target, Spec, Src}) when is_binary(Src), byte_size(Src) =< 1024 ->
    valid_target(Target) andalso spec_size(Spec, 0, 0) =/= error;
valid_scope(_) ->
    false.

valid_target(P) when is_pid(P) -> node(P) =:= node();
valid_target({name, N}) when is_binary(N) -> byte_size(N) =< 255;
valid_target(_) -> false.

%% Nodes counted, or error.
spec_size(_, D, _) when D > ?MAX_SPEC_DEPTH -> error;
spec_size(_, _, N) when N > ?MAX_SPEC_NODES -> error;
spec_size(any, _, N) -> N + 1;
spec_size({var, B}, _, N) when is_binary(B) -> N + 1;
spec_size({atom, B}, _, N) when is_binary(B) -> N + 1;
spec_size({int, I}, _, N) when is_integer(I) -> N + 1;
spec_size({float, F}, _, N) when is_float(F) -> N + 1;
spec_size({bin, B}, _, N) when is_binary(B) -> N + 1;
spec_size({tuple, L}, D, N) when is_list(L) -> specs(L, D + 1, N + 1);
spec_size({list, L, nil}, D, N) when is_list(L) -> specs(L, D + 1, N + 1);
spec_size({list, L, T}, D, N) when is_list(L) ->
    case specs(L, D + 1, N + 1) of
        error -> error;
        N1 -> spec_size(T, D + 1, N1)
    end;
spec_size({map, KVs}, D, N) when is_list(KVs) ->
    case lists:all(fun({K, _}) -> valid_key(K); (_) -> false end, KVs) of
        true -> specs([S || {_, S} <- KVs], D + 1, N + 1 + length(KVs));
        false -> error
    end;
spec_size(_, _, _) -> error.

specs([], _D, N) -> N;
specs([S | T], D, N) ->
    case spec_size(S, D, N) of
        error -> error;
        N1 when N1 > ?MAX_SPEC_NODES -> error;
        N1 -> specs(T, D, N1)
    end.

valid_key({atom, B}) -> is_binary(B);
valid_key({int, I}) -> is_integer(I);
valid_key({bin, B}) -> is_binary(B);
valid_key(_) -> false.

%% Called by the agent for each candidate breakpoint with this scope when Pid hits its line.
-spec in_scope(term(), pid()) -> boolean().
in_scope({message, Target, Spec, _}, Pid) ->
    is_target(Target, Pid) andalso
        case iridis_dbg_watch:handling(Pid) of
            {ok, Msg} -> match(Spec, Msg);
            none -> false
        end;
in_scope(_, _) ->
    false.

is_target(Pid, Pid) -> true;
is_target({name, N}, Pid) ->
    case ?TRY(erlang:process_info(Pid, registered_name)) of
        {registered_name, A} -> atom_to_binary(A, utf8) =:= N;
        _ -> false
    end;
is_target(_, _) -> false.

-spec match(term(), term()) -> boolean().
match(any, _) -> true;
match({var, _}, _) -> true;
match({atom, B}, V) -> is_atom(V) andalso atom_to_binary(V, utf8) =:= B;
match({int, I}, V) -> V =:= I;
match({float, F}, V) -> V == F andalso is_float(V);
match({bin, B}, V) -> V =:= B;
match({tuple, Ss}, V) ->
    is_tuple(V) andalso tuple_size(V) =:= length(Ss)
        andalso all_match(Ss, tuple_to_list(V));
match({list, Ss, Tail}, V) -> match_list(Ss, Tail, V);
match({map, KVs}, V) when is_map(V) ->
    lists:all(fun({K, S}) ->
                      case map_find(K, V) of
                          {ok, X} -> match(S, X);
                          error -> false
                      end
              end, KVs);
match(_, _) -> false.

all_match([], []) -> true;
all_match([S | Ss], [V | Vs]) -> match(S, V) andalso all_match(Ss, Vs);
all_match(_, _) -> false.

match_list([], nil, []) -> true;
match_list([], nil, _) -> false;
match_list([], Tail, V) -> match(Tail, V);
match_list([S | Ss], Tail, [V | Vs]) -> match(S, V) andalso match_list(Ss, Tail, Vs);
match_list(_, _, _) -> false.

map_find({atom, B}, M) ->
    %% By text: the map's atom keys are compared, never made.
    case [V || K := V <- M, is_atom(K), atom_to_binary(K, utf8) =:= B] of
        [V | _] -> {ok, V};
        [] -> error
    end;
map_find({int, I}, M) -> maps:find(I, M);
map_find({bin, B}, M) -> maps:find(B, M).

%% ---------------------------------------------------------------------------------------
%% Project modules (raise notices, crash events, history): compiled from a source under the
%% project root, not from its deps/ or _build/ (iridis_dbg_step's rule), never the helper's.

-spec project_module(module(), map()) -> boolean().
project_module(M, Policy) ->
    case atom_to_binary(M, utf8) of
        <<"iridis_", _/binary>> -> false;
        _ -> ?TRY(iridis_dbg_step:project(M, Policy)) =:= true
    end.

%% A module's functions as {RaiseSites, TailLoops}: those that call a raise BIF themselves,
%% and those that can reach themselves by tail calls only (tracing their returns would keep
%% every iteration's frame: ADR 0605). From the loaded module's object code (beam_disasm),
%% `error` when it cannot be read.
-spec analyse(module()) -> {ok, [{atom(), arity()}], [{atom(), arity()}]} | error.
analyse(M) ->
    case ?TRY(code:get_object_code(M)) of
        {M, Bin, _} -> analyse_bin(M, Bin);
        _ ->
            case code:which(M) of
                F when is_list(F) ->
                    case file:read_file(F) of
                        {ok, Bin} -> analyse_bin(M, Bin);
                        _ -> error
                    end;
                _ -> error
            end
    end.

analyse_bin(M, Bin) ->
    case ?TRY(beam_disasm:file(Bin)) of
        {beam_file, M, _, _, _, Code} ->
            Funs = [{{N, A}, Is} || {function, N, A, _, Is} <- Code],
            Raises = [FA || {FA, Is} <- Funs, lists:any(fun is_raise/1, Is)],
            Edges = maps:from_list([{FA, lists:usort([T || I <- Is, T <- tail_target(M, I)])}
                                    || {FA, Is} <- Funs]),
            Loops = [FA || {FA, _} <- Funs, reaches(FA, Edges)],
            {ok, Raises, Loops};
        _ ->
            error
    end.

is_raise({I, _, {extfunc, erlang, F, A}})
  when I =:= call_ext; I =:= call_ext_only ->
    raise_bif(F, A);
is_raise({call_ext_last, _, {extfunc, erlang, F, A}, _}) ->
    raise_bif(F, A);
is_raise(_) ->
    false.

raise_bif(error, A) -> A >= 1 andalso A =< 3;
raise_bif(throw, 1) -> true;
raise_bif(exit, 1) -> true;
raise_bif(raise, 3) -> true;
raise_bif(_, _) -> false.

tail_target(M, {call_only, _, {M, F, A}}) -> [{F, A}];
tail_target(M, {call_last, _, {M, F, A}, _}) -> [{F, A}];
tail_target(M, {call_ext_only, _, {extfunc, M, F, A}}) -> [{F, A}];
tail_target(M, {call_ext_last, _, {extfunc, M, F, A}, _}) -> [{F, A}];
tail_target(_, _) -> [].

reaches(FA, Edges) ->
    reaches(maps:get(FA, Edges, []), FA, Edges, #{}).

reaches([], _Goal, _Edges, _Seen) -> false;
reaches([Goal | _], Goal, _Edges, _Seen) -> true;
reaches([X | Rest], Goal, Edges, Seen) when is_map_key(X, Seen) ->
    reaches(Rest, Goal, Edges, Seen);
reaches([X | Rest], Goal, Edges, Seen) ->
    reaches(maps:get(X, Edges, []) ++ Rest, Goal, Edges, Seen#{X => true}).

%% ---------------------------------------------------------------------------------------
%% Previews: Elixir syntax, no user code (ADR 0604)

-spec preview(term()) -> binary().
preview(T) ->
    preview(T, ?P_BYTES, secret_fun()).

-spec preview(term(), pos_integer()) -> binary().
preview(T, Bytes) ->
    preview(T, Bytes, secret_fun()).

-spec preview(term(), pos_integer(), fun()) -> binary().
preview(T, Bytes, Secret) ->
    {Io, Left} = p(T, ?P_DEPTH, Bytes, Secret),
    Out = iolist_to_binary(Io),
    case Left < 0 of
        true -> <<(cut(Out, Bytes))/binary, "...">>;
        false -> Out
    end.

secret_fun() ->
    case get(iridis_dbg_secret) of
        F when is_function(F, 1) -> F;
        _ -> fun iridis_dbg_vars:is_secret/1
    end.

secret(Secret, K) ->
    try Secret(K) =:= true
    catch _:_ -> false
    end.

%% p(Term, Depth, Budget, Secret) -> {iodata(), BudgetLeft}; a negative budget means cut.
p(_, _, B, _) when B =< 0 -> {[], B};
p(_, 0, B, _) -> {<<"...">>, B - 3};
p(T, _, B, _) when is_atom(T) -> out(atom(T), B);
p(T, _, B, _) when is_integer(T) -> out(integer_to_binary(T), B);
p(T, _, B, _) when is_float(T) -> out(float_to_binary(T, [short]), B);
p(T, _, B, _) when is_binary(T) -> out(string(T, B), B);
p(T, _, B, _) when is_bitstring(T) ->
    out(<<"<<...", (integer_to_binary(bit_size(T)))/binary, " bits>>">>, B);
p(T, _, B, _) when is_pid(T) ->
    out(<<"#PID", (strip_brackets(pid_to_list(T)))/binary>>, B);
p(T, _, B, _) when is_port(T) ->
    out(<<"#Port", (strip_brackets(port_to_list(T)))/binary>>, B);
p(T, _, B, _) when is_reference(T) ->
    out(<<"#Reference", (strip_brackets(ref_to_list(T)))/binary>>, B);
p(T, _, B, _) when is_function(T) ->
    {module, M} = erlang:fun_info(T, module),
    {name, N} = erlang:fun_info(T, name),
    {arity, A} = erlang:fun_info(T, arity),
    out(iolist_to_binary(["#Function<", module_name(M), ".", atom_to_binary(N, utf8), "/",
                          integer_to_binary(A), ">"]), B);
p(T, D, B, S) when is_tuple(T), tuple_size(T) =< ?P_ELEMS ->
    seq(<<"{">>, tuple_to_list(T), <<"}">>, D, B, S, fun p/4);
p(T, D, B, S) when is_tuple(T) ->
    %% Only what is printed is copied out (a large tuple is cut at P_ELEMS anyway).
    Head = [element(I, T) || I <- lists:seq(1, ?P_ELEMS + 1)],
    seq(<<"{">>, Head, <<"}">>, D, B, S, fun p/4);
p([], _, B, _) -> out(<<"[]">>, B);
p(T, D, B, S) when is_list(T) ->
    case keyword(T) of
        true -> seq(<<"[">>, T, <<"]">>, D, B, S, fun(KV, D1, B1, S1) -> kw(KV, D1, B1, S1) end);
        false -> list(T, D, B, S)
    end;
p(#{'__struct__' := Mod} = T, D, B, S) when is_atom(Mod) ->
    Fields = [KV || {K, _} = KV <- map_head(T, ?P_ELEMS + 3),
                    K =/= '__struct__', K =/= '__exception__'],
    {Head, B1} = out([<<"%">>, module_name(Mod), <<"{">>], B),
    {Body, B2} = items(Fields, D, B1, S, fun(KV, D1, Bx, S1) -> kw(KV, D1, Bx, S1) end),
    {Tail, B3} = out(<<"}">>, B2),
    {[Head, Body, Tail], B3};
p(T, D, B, S) when is_map(T) ->
    KVs = map_head(T, ?P_ELEMS + 1),
    case lists:all(fun({K, _}) -> is_atom(K) andalso simple_atom(K) end, KVs) of
        true ->
            seq(<<"%{">>, KVs, <<"}">>, D, B, S, fun(KV, D1, B1, S1) -> kw(KV, D1, B1, S1) end);
        false ->
            seq(<<"%{">>, KVs, <<"}">>, D, B, S, fun(KV, D1, B1, S1) -> arrow(KV, D1, B1, S1) end)
    end;
p(_, _, B, _) ->
    out(<<"?">>, B).

out(Bin, B) ->
    {Bin, B - iolist_size(Bin)}.

%% The first N pairs of a map without copying the rest: a small map (flatmap, at most 32
%% keys) in key order, as Elixir's inspect prints it; a larger one in the map's own order
%% (inspect prints those unordered too). The cost is bounded by N, not the map's size: a
%% GenServer state of 100k keys previews as fast as one of ten.
map_head(M, N) when map_size(M) =< 32 ->
    lists:sublist(lists:sort(maps:to_list(M)), N);
map_head(M, N) ->
    map_take(maps:next(maps:iterator(M)), N, []).

map_take(none, _, Acc) -> lists:reverse(Acc);
map_take(_, 0, Acc) -> lists:reverse(Acc);
map_take({K, V, I}, N, Acc) -> map_take(maps:next(I), N - 1, [{K, V} | Acc]).

seq(Open, Items, Close, D, B, S, F) ->
    {O, B1} = out(Open, B),
    {Body, B2} = items(Items, D, B1, S, F),
    {C, B3} = out(Close, B2),
    {[O, Body, C], B3}.

items(Items, D, B, S, F) ->
    items(Items, D, B, S, F, 0, []).

items([], _D, B, _S, _F, _N, Acc) ->
    {lists:reverse(Acc), B};
items(_, _D, B, _S, _F, _N, Acc) when B =< 0 ->
    {lists:reverse(Acc), B};
items(_, _D, B, _S, _F, N, Acc) when N >= ?P_ELEMS ->
    {lists:reverse([<<", ...">> | Acc]), B - 5};
items([X | Rest], D, B, S, F, N, Acc) ->
    {Sep, B1} = case N of
                    0 -> {<<>>, B};
                    _ -> out(<<", ">>, B)
                end,
    {Io, B2} = F(X, D - 1, B1, S),
    items(Rest, D, B2, S, F, N + 1, [Io, Sep | Acc]).

%% Key-value pairs whose key is a simple atom print as `key: value`; secret keys mask.
kw({K, V}, D, B, S) when is_atom(K) ->
    Key = case simple_atom(K) of
              true -> <<(atom_to_binary(K, utf8))/binary, ": ">>;
              false -> <<(atom(K))/binary, " => ">>
          end,
    {KIo, B1} = out(Key, B),
    {VIo, B2} = value(K, V, D, B1, S),
    {[KIo, VIo], B2};
kw(KV, D, B, S) ->
    arrow(KV, D, B, S).

arrow({K, V}, D, B, S) ->
    {KIo, B1} = p(K, D, B, S),
    {A, B2} = out(<<" => ">>, B1),
    {VIo, B3} = value(K, V, D, B2, S),
    {[KIo, A, VIo], B3}.

value(K, V, D, B, S) ->
    case (is_atom(K) orelse is_binary(K)) andalso V =/= nil andalso V =/= undefined
         andalso secret(S, K) of
        true -> out(<<"\"*****\"">>, B);
        false -> p(V, D, B, S)
    end.

keyword(L) ->
    keyword(L, 0).

keyword([], N) -> N > 0;
keyword([{K, _} | T], N) when is_atom(K), N < 64 -> keyword(T, N + 1);
keyword(_, _) -> false.

%% Proper lists element by element; an improper tail prints as `| tail`.
list(L, D, B, S) ->
    {O, B1} = out(<<"[">>, B),
    {Body, B2} = list_items(L, D, B1, S, 0, []),
    {C, B3} = out(<<"]">>, B2),
    {[O, Body, C], B3}.

list_items([], _D, B, _S, _N, Acc) -> {lists:reverse(Acc), B};
list_items(_, _D, B, _S, _N, Acc) when B =< 0 -> {lists:reverse(Acc), B};
list_items(_, _D, B, _S, N, Acc) when N >= ?P_ELEMS -> {lists:reverse([<<", ...">> | Acc]), B - 5};
list_items([X | Rest], D, B, S, N, Acc) ->
    {Sep, B1} = case N of
                    0 -> {<<>>, B};
                    _ -> out(<<", ">>, B)
                end,
    {Io, B2} = p(X, D - 1, B1, S),
    list_items(Rest, D, B2, S, N + 1, [Io, Sep | Acc]);
list_items(Tail, D, B, S, _N, Acc) ->
    {Bar, B1} = out(<<" | ">>, B),
    {Io, B2} = p(Tail, D - 1, B1, S),
    {lists:reverse([Io, Bar | Acc]), B2}.

atom(nil) -> <<"nil">>;
atom(true) -> <<"true">>;
atom(false) -> <<"false">>;
atom(A) ->
    case atom_to_binary(A, utf8) of
        <<"Elixir.", Rest/binary>> when Rest =/= <<>> -> Rest;
        Text ->
            case simple_atom(A) of
                true -> <<":", Text/binary>>;
                false -> <<":", (quoted(Text))/binary>>
            end
    end.

module_name(M) ->
    case atom_to_binary(M, utf8) of
        <<"Elixir.", Rest/binary>> -> Rest;
        Text -> <<":", Text/binary>>
    end.

simple_atom(A) ->
    case atom_to_binary(A, utf8) of
        <<C, Rest/binary>> when (C >= $a andalso C =< $z) orelse C =:= $_ ->
            simple_rest(Rest);
        _ -> false
    end.

simple_rest(<<>>) -> true;
simple_rest(<<C>>) when C =:= $?; C =:= $! -> true;
simple_rest(<<C, Rest/binary>>) when (C >= $a andalso C =< $z); (C >= $A andalso C =< $Z);
                                     (C >= $0 andalso C =< $9); C =:= $_; C =:= $@ ->
    simple_rest(Rest);
simple_rest(_) -> false.

%% A printable UTF-8 binary as an Elixir string (cut to the budget), else `<<1, 2, ...>>`.
string(Bin, B) ->
    Max = max(0, min(byte_size(Bin), B)),
    Head = binary:part(Bin, 0, Max),
    case printable(Head) of
        true ->
            Esc = quoted(cut(Head, Max)),
            case Max < byte_size(Bin) of
                true -> <<Esc/binary, "...">>;
                false -> Esc
            end;
        false ->
            N = min(byte_size(Bin), 16),
            Bytes = lists:join(<<", ">>, [integer_to_binary(X) || <<X>> <= binary:part(Bin, 0, N)]),
            Tail = case N < byte_size(Bin) of
                       true -> <<", ...">>;
                       false -> <<>>
                   end,
            iolist_to_binary([<<"<<">>, Bytes, Tail, <<">>">>])
    end.

printable(B) ->
    case unicode:characters_to_list(B) of
        L when is_list(L) -> lists:all(fun printable_char/1, L);
        {incomplete, L, _} -> lists:all(fun printable_char/1, L);
        _ -> false
    end.

printable_char(C) when C >= 32, C =/= 127 -> true;
printable_char(C) -> C =:= $\n orelse C =:= $\t orelse C =:= $\r orelse C =:= 27.

quoted(Text) ->
    <<"\"", (<< <<(esc(C))/binary>> || <<C>> <= Text >>)/binary, "\"">>.

esc($") -> <<"\\\"">>;
esc($\\) -> <<"\\\\">>;
esc($\n) -> <<"\\n">>;
esc($\t) -> <<"\\t">>;
esc($\r) -> <<"\\r">>;
esc(27) -> <<"\\e">>;
esc(C) -> <<C>>.

%% "#Ref<0.1.2.3>" -> <<"<0.1.2.3>">>
strip_brackets([$< | _] = L) -> list_to_binary(L);
strip_brackets([_ | Rest]) -> strip_brackets(Rest);
strip_brackets([]) -> <<>>.

%% Cut to at most N bytes without splitting a UTF-8 sequence.
cut(B, N) when byte_size(B) =< N -> B;
cut(B, N) ->
    Head = binary:part(B, 0, N),
    case unicode:characters_to_binary(Head) of
        Ok when is_binary(Ok) -> Ok;
        {_, Ok, _} when is_binary(Ok) -> Ok;
        _ -> Head
    end.
