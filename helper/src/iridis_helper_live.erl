%% Evaluate and trace in the running app (ticket C-20; ADRs 0640-0648).
%%
%% Methods 0x0360-0x036F, capability bit 8 (256), in every VM the IDE starts with the helper
%% (the running app, an IEx session, the macro viewer's scratch VM), on OTP 27+ and without
%% `+D`. The host sends them only for a folder it trusts (ADR 0641): untrusted folders start
%% no VM at all, and the host's API needs the folder's trust token for each request.
%%
%%   EVAL        0x0360  Elixir source evaluated at a file position (DBG-05's engine,
%%                       iridis_dbg_eval:eval/3, in a new process with a deadline). The value
%%                       stays in a keeper process for EVAL_VALUE; the answer is a bounded,
%%                       masked first view of it.
%%   EVAL_VALUE  0x0361  A part of a kept value (path, page), bounded and masked.
%%   EVAL_RELEASE 0x0362 Drops kept values (by handle, or all).
%%   TRACE_START 0x0363  Starts a call trace (DBG-07's engine, iridis_dbg_trace, its `calls`
%%                       kind, in an engine of its own registered as iridis_live_trace).
%%   TRACE_STOP  0x0364  Stops one.
%%   TRACE_READ  0x0365  The trace's changed entries after a revision; waits (long poll) up
%%                       to `wait` ms when there are none.
%%
%% Each request runs in the connection's usual worker (iridis_helper): deadlines and CANCEL
%% apply. Keepers and the trace engine monitor the connection process, so nothing outlives
%% the session. Host strings never become atoms (ADR 0525): a module or function is found
%% by name among those that exist, which yields its own atom.
-module(iridis_helper_live).

-export([caps/0, inline/1, deadline/2, run/3, keys/0]).
-export([keeper/3]).

-define(CAP_LIVE, 256).

-define(M_EVAL, 16#0360).
-define(M_EVAL_VALUE, 16#0361).
-define(M_EVAL_RELEASE, 16#0362).
-define(M_TRACE_START, 16#0363).
-define(M_TRACE_STOP, 16#0364).
-define(M_TRACE_READ, 16#0365).

-define(E_FAILED, 9).
-define(E_NOT_FOUND, 16#8001).
-define(E_NOT_SUPPORTED, 16#8002).
-define(E_BAD_REQUEST, 16#8005).

-define(EVAL_TIMEOUT, 5000).
-define(EVAL_MAX_TIMEOUT, 60000).
%% Kept values per connection; the oldest keeper stops beyond this.
-define(MAX_KEPT, 32).
-define(MAX_SOURCE, 65536).
-define(MAX_TEXT, 4194304).
-define(PREVIEW, 4096).
-define(TRACE_NAME, iridis_live_trace).
-define(READ_WAIT_MAX, 10000).

-spec caps() -> non_neg_integer().
caps() ->
    case erlang:function_exported(trace, session_create, 3)
        orelse code:ensure_loaded(trace) =:= {module, trace} of
        true -> ?CAP_LIVE;
        false -> 0
    end.

%% The keys requests use (they must exist as atoms before `binary_to_term(_, [safe])`).
-spec keys() -> [atom()].
keys() ->
    [source, file, module, line, text, timeout, depth, elems, bin, budget, handle, handles,
     path, offset, function, arity, max_calls, max_ms, max_rate, preview, id, 'after', limit,
     wait, all, elem, key, atom, int, pos].

-spec inline(non_neg_integer()) -> worker | unknown.
inline(M) when M >= ?M_EVAL, M =< ?M_TRACE_READ ->
    case caps() of
        0 -> unknown;
        _ -> worker
    end;
inline(_) ->
    unknown.

-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(?M_EVAL, P) -> int(timeout, P, ?EVAL_TIMEOUT, 1, ?EVAL_MAX_TIMEOUT) + 2000;
deadline(?M_TRACE_READ, P) -> int(wait, P, 0, 0, ?READ_WAIT_MAX) + 3000;
deadline(_, _) -> 5000.

-spec run(non_neg_integer(), map(), ets:tid() | none) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(Method, Params, Cache) ->
    try op(Method, Params, Cache) of
        {ok, Truncated, Term} -> {ok, Truncated, term_to_binary(Term)}
    catch
        throw:{error, _, _, _} = E -> E
    end.

fail(Code, Fmt, Args) ->
    throw({error, Code, iolist_to_binary(io_lib:format(Fmt, Args)), term_to_binary(#{})}).

int(K, P, Default, Lo, Hi) ->
    case maps:get(K, P, Default) of
        V when is_integer(V) -> max(Lo, min(Hi, V));
        _ -> fail(?E_BAD_REQUEST, "parameter ~p must be an integer", [K])
    end.

bin(K, P, Max) ->
    case maps:get(K, P, undefined) of
        B when is_binary(B), byte_size(B) =< Max -> B;
        undefined -> undefined;
        _ -> fail(?E_BAD_REQUEST, "parameter ~p must be a binary of at most ~b bytes", [K, Max])
    end.

conn() ->
    case whereis(iridis_helper) of
        P when is_pid(P) -> P;
        _ -> self()
    end.

bound_opts(P) ->
    maps:with([depth, elems, bin, budget], P).

%% ---------------------------------------------------------------------------------------
%% EVAL

op(?M_EVAL, P, Cache) ->
    Source = case bin(source, P, ?MAX_SOURCE) of
                 undefined -> fail(?E_BAD_REQUEST, "EVAL needs source", []);
                 S -> S
             end,
    Timeout = int(timeout, P, ?EVAL_TIMEOUT, 1, ?EVAL_MAX_TIMEOUT),
    Opts = #{timeout => Timeout,
             secret => fun iridis_helper_term:is_secret/1,
             file => bin(file, P, 4096),
             module => module_atom(bin(module, P, 1024), Cache),
             line => int(line, P, 1, 1, 1 bsl 30),
             text => bin(text, P, ?MAX_TEXT)},
    Handle = erlang:unique_integer([positive, monotonic]),
    Ref = make_ref(),
    Self = self(),
    T0 = erlang:monotonic_time(microsecond),
    %% The keeper evaluates (in a process of its own, killed at the deadline) and keeps
    %% the value; it is not linked to this worker, which the connection may kill.
    K = spawn(?MODULE, keeper, [conn(), {Self, Ref}, {Source, Opts, bound_opts(P)}]),
    MRef = erlang:monitor(process, K),
    receive
        {Ref, {ok, Answer}} ->
            erlang:demonitor(MRef, [flush]),
            keep(Cache, Handle, K),
            {ok, maps:get(truncated, Answer, false),
             Answer#{ok => true, handle => Handle,
                     total_us => erlang:monotonic_time(microsecond) - T0}};
        {Ref, {error, Err}} ->
            erlang:demonitor(MRef, [flush]),
            {ok, false, maps:merge(#{ok => false, kind => failed, message => <<>>}, Err)};
        {'DOWN', MRef, process, K, _} ->
            {ok, false, #{ok => false, kind => crashed,
                          message => <<"the evaluation stopped unexpectedly">>}}
    end;

%% ---------------------------------------------------------------------------------------
%% EVAL_VALUE / EVAL_RELEASE

op(?M_EVAL_VALUE, P, Cache) ->
    Handle = int(handle, P, 0, 0, 1 bsl 62),
    Path = case maps:get(path, P, []) of
               L when is_list(L), length(L) =< 64 -> L;
               _ -> fail(?E_BAD_REQUEST, "path must be a list of at most 64 steps", [])
           end,
    Req = (bound_opts(P))#{path => Path, offset => int(offset, P, 0, 0, 1 bsl 40),
                           elems => int(elems, P, 100, 1, 100000)},
    case keeper_of(Cache, Handle) of
        none ->
            fail(?E_NOT_FOUND, "the value is no longer kept: evaluate again", []);
        K ->
            Ref = make_ref(),
            MRef = erlang:monitor(process, K),
            K ! {value, Req, self(), Ref},
            receive
                {Ref, {ok, Part}} ->
                    erlang:demonitor(MRef, [flush]),
                    {ok, maps:get(truncated, Part, false), Part};
                {Ref, {error, changed}} ->
                    erlang:demonitor(MRef, [flush]),
                    fail(?E_NOT_FOUND, "no such part of the value", []);
                {'DOWN', MRef, process, K, _} ->
                    fail(?E_NOT_FOUND, "the value is no longer kept: evaluate again", [])
            after 5000 ->
                erlang:demonitor(MRef, [flush]),
                fail(?E_FAILED, "the value's keeper did not answer", [])
            end
    end;

op(?M_EVAL_RELEASE, P, Cache) ->
    Hs = case maps:get(handles, P, all) of
             all -> all;
             L when is_list(L) -> [H || H <- L, is_integer(H)];
             _ -> fail(?E_BAD_REQUEST, "handles must be a list or all", [])
         end,
    {ok, false, #{released => release(Cache, Hs)}};

%% ---------------------------------------------------------------------------------------
%% TRACE_START / TRACE_STOP / TRACE_READ

op(?M_TRACE_START, P, _Cache) ->
    M = case module_atom(bin(module, P, 1024), none) of
            undefined -> fail(?E_NOT_FOUND, "no such module on the code path", []);
            Mod -> Mod
        end,
    case code:ensure_loaded(M) of
        {module, M} -> ok;
        _ -> fail(?E_NOT_FOUND, "module ~ts could not be loaded", [atom_to_binary(M, utf8)])
    end,
    F = case bin(function, P, 1024) of
            undefined -> '_';
            Name ->
                %% The function's own atom, from the loaded module (no atom is made).
                case [Fn || {Fn, _} <- M:module_info(functions),
                            atom_to_binary(Fn, utf8) =:= Name] of
                    [Fn | _] -> Fn;
                    [] -> fail(?E_NOT_FOUND, "~ts has no function ~ts",
                               [atom_to_binary(M, utf8), Name])
                end
        end,
    A = case maps:get(arity, P, undefined) of
            undefined -> '_';
            N when is_integer(N), N >= 0, N =< 255 -> N;
            _ -> fail(?E_BAD_REQUEST, "arity must be 0-255", [])
        end,
    Spec = #{module => M, function => F, arity => A,
             max_calls => int(max_calls, P, 100, 1, 1000),
             max_ms => int(max_ms, P, 30000, 100, 300000),
             max_rate => int(max_rate, P, 1000, 1, 5000),
             preview => int(preview, P, 480, 64, 4096)},
    case engine_call(fun(T, From) -> iridis_dbg_trace:calls_start(T, Spec, From) end, 5000) of
        {ok, Info} -> {ok, false, Info};
        {error, too_many} -> fail(?E_NOT_SUPPORTED, "at most 4 call traces run at once", []);
        {error, no_function} -> fail(?E_NOT_FOUND, "nothing to trace: no such function", []);
        {error, Why} -> fail(?E_FAILED, "the trace did not start (~0tp)", [Why])
    end;

op(?M_TRACE_STOP, P, _Cache) ->
    Id = int(id, P, 0, 0, 1 bsl 40),
    case engine_call(fun(T, From) -> iridis_dbg_trace:calls_stop(T, Id, From) end, 5000) of
        {ok, Summary} -> {ok, false, Summary};
        {error, not_found} -> fail(?E_NOT_FOUND, "no such trace", []);
        {error, Why} -> fail(?E_FAILED, "the trace did not stop (~0tp)", [Why])
    end;

op(?M_TRACE_READ, P, _Cache) ->
    Id = int(id, P, 0, 0, 1 bsl 40),
    After = int('after', P, 0, 0, 1 bsl 62),
    Lim = int(limit, P, 200, 1, 1000),
    Wait = int(wait, P, 0, 0, ?READ_WAIT_MAX),
    case engine_call(fun(T, From) -> iridis_dbg_trace:calls_read(T, Id, After, Lim, Wait, From) end,
                     Wait + 2000) of
        {ok, Page} -> {ok, maps:get(more, Page, false), Page};
        {error, not_found} -> fail(?E_NOT_FOUND, "no such trace", []);
        {error, Why} -> fail(?E_FAILED, "the trace could not be read (~0tp)", [Why])
    end;

op(_, _, _) ->
    fail(?E_BAD_REQUEST, "unknown live method", []).

%% Calls the connection's trace engine, starting it first if needed (it ends with the
%% connection: its Agent is the connection process).
engine_call(F, Timeout) ->
    case engine() of
        {ok, T} ->
            Tag = make_ref(),
            MRef = erlang:monitor(process, T),
            ok = F(T, {self(), Tag}),
            receive
                {iridis_dbg_reply, Tag, R} ->
                    erlang:demonitor(MRef, [flush]),
                    R;
                {'DOWN', MRef, process, T, Why} ->
                    {error, {engine_down, Why}}
            after Timeout ->
                erlang:demonitor(MRef, [flush]),
                {error, timeout}
            end;
        Error ->
            Error
    end.

engine() ->
    case whereis(?TRACE_NAME) of
        T when is_pid(T) ->
            {ok, T};
        undefined ->
            Conn = conn(),
            case iridis_dbg_trace:start(Conn, Conn, fun iridis_helper_term:is_secret/1,
                                        #{name => ?TRACE_NAME}) of
                {ok, T} -> {ok, T};
                {error, already_running} ->
                    case whereis(?TRACE_NAME) of
                        T when is_pid(T) -> {ok, T};
                        _ -> {error, no_engine}
                    end;
                Error -> Error
            end
    end.

%% "Elixir.Shop.Catalog" as the module's own atom, never a new one (ADR 0525: the helper
%% imports no atom-making BIF): a loaded module (erlang:loaded/0, ~0.4 ms), else a `.beam`
%% of that name on the code path (iridis_dbg_channel:module_atom/1, whose beam_lib:info
%% gives the atom). EVAL caches hits in the connection's cache table, so an evaluation in
%% the same module costs one lookup; otherwise undefined.
module_atom(undefined, _Cache) ->
    undefined;
module_atom(Name, Cache) when Cache =/= none ->
    case ets:lookup(Cache, {live_module, Name}) of
        [{_, M}] ->
            M;
        [] ->
            case module_atom(Name, none) of
                undefined -> undefined;
                M -> ets:insert(Cache, {{live_module, Name}, M}), M
            end
    end;
module_atom(Name, none) ->
    case [M || M <- erlang:loaded(), atom_to_binary(M, utf8) =:= Name] of
        [M | _] ->
            M;
        [] ->
            case iridis_dbg_channel:module_atom(Name) of
                {ok, M} -> M;
                error -> undefined
            end
    end.

%% ---------------------------------------------------------------------------------------
%% Keepers: one process per kept value, registered in the connection's cache table by
%% handle, at most ?MAX_KEPT (the oldest stops first).

keep(none, _Handle, K) ->
    K ! stop,
    ok;
keep(Cache, Handle, K) ->
    true = ets:insert(Cache, {{live_value, Handle}, K}),
    Kept = lists:sort(ets:select(Cache, [{{{live_value, '$1'}, '$2'}, [], [{{'$1', '$2'}}]}])),
    case length(Kept) - ?MAX_KEPT of
        N when N > 0 ->
            [begin
                 ets:delete(Cache, {live_value, H}),
                 P ! stop
             end || {H, P} <- lists:sublist(Kept, N)],
            ok;
        _ ->
            ok
    end.

keeper_of(none, _) ->
    none;
keeper_of(Cache, Handle) ->
    case ets:lookup(Cache, {live_value, Handle}) of
        [{_, K}] -> K;
        [] -> none
    end.

release(none, _) ->
    0;
release(Cache, all) ->
    Ks = ets:select(Cache, [{{{live_value, '$1'}, '$2'}, [], ['$1']}]),
    release(Cache, Ks);
release(Cache, Hs) ->
    lists:foldl(fun(H, N) ->
                        case ets:take(Cache, {live_value, H}) of
                            [{_, K}] -> K ! stop, N + 1;
                            [] -> N
                        end
                end, 0, Hs).

%% Evaluates, answers From, then keeps the value for EVAL_VALUE until `stop` or the
%% connection ends.
-spec keeper(pid(), {pid(), reference()}, {binary(), map(), map()}) -> ok.
keeper(Conn, {From, Ref}, {Source, Opts, Bounds}) ->
    CMon = erlang:monitor(process, Conn),
    _ = put(iridis_dbg_secret, maps:get(secret, Opts)),
    Ctx = #{bound => fun iridis_helper_term:bound/2},
    case iridis_dbg_eval:eval(Source, [], Opts) of
        {ok, #{value := V, masked := Masked} = R} ->
            Shown = case Masked of
                        true ->
                            (iridis_dbg_vars:masked_answer())#{preview => <<"*****">>};
                        false ->
                            B = iridis_dbg_vars:select(V, Bounds, Ctx),
                            B#{preview => iridis_dbg_vars:render_bounded(V, ?PREVIEW)}
                    end,
            From ! {Ref, {ok, Shown#{us => maps:get(us, R, 0)}}},
            keep_loop(CMon, {V, Masked}, Ctx);
        {error, Err} ->
            From ! {Ref, {error, Err}},
            ok
    end.

keep_loop(CMon, {V, Masked} = Kept, Ctx) ->
    receive
        {value, Req, ReplyTo, Ref} ->
            R = case Masked of
                    true -> {ok, iridis_dbg_vars:masked_answer()};
                    false -> iridis_dbg_vars:answer(iridis_dbg_vars:select(V, Req, Ctx))
                end,
            ReplyTo ! {Ref, R},
            keep_loop(CMon, Kept, Ctx);
        {'DOWN', CMon, process, _, _} ->
            ok;
        stop ->
            ok
    end.
