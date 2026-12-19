%% DEBUG methods on the runtime helper's framed channel (DBG-02; ADRs 0493, 0525, 0526).
%%
%% The only module that knows both the debug engine (`iridis_dbg`, OTP-only) and the helper.
%% It turns a DEBUG request's method and ETF parameter map into an engine request, the
%% engine's results and events into ETF payloads, method numbers and error codes, and gives
%% the engine the helper's secret-name predicate. A DAP adapter or another transport would
%% be a module like this one, beside it; the engine does not change.
%%
%% Host strings never become atoms (the helper imports no atom-making BIF): a module name is
%% matched by text against the loaded modules, else taken from the .beam of that name on
%% the code path (`beam_lib:info/1` reads the module's own atom from the file; ADR 0525).
%% Message schema: docs/debug-protocol.md (version 1).
-module(iridis_dbg_channel).

-export([submit/4, await/0, encode_event/1, decode/2, module_atom/1]).

-define(M_DEBUG_INFO, 16#0301).
-define(M_BREAKPOINT_SET, 16#0302).
-define(M_BREAKPOINT_CLEAR, 16#0303).
-define(M_BREAKPOINT_LIST, 16#0304).
-define(M_CONTINUE, 16#0305).
-define(M_FRAMES, 16#0306).
-define(M_PAUSED, 16#0307).
-define(M_DEBUG_DETACH, 16#0308).
-define(M_MODULES_CHANGED, 16#0309).
-define(M_STEP, 16#030A).
-define(M_RUN_TO, 16#030B).
-define(M_STEP_OPTIONS, 16#030C).
-define(M_EVALUATE, 16#030D).
-define(M_VALUE, 16#030E).
-define(M_DEBUG_OPTIONS, 16#030F).
%% Test modules (DBG-08, ADR 0611): 0x0340-0x034F.
-define(M_BREAKPOINT_SET_PENDING, 16#0340).
-define(M_BREAKPOINT_CLEAR_PENDING, 16#0341).
-define(M_TEST_READY, 16#0342).

-define(EV_STOPPED, 16#0401).
-define(EV_RESUMED, 16#0402).
-define(EV_PROCESS_EXITED, 16#0403).
-define(EV_BREAKPOINT_RESOLVED, 16#0404).
-define(EV_INSTRUMENT_PENDING, 16#0405).
-define(EV_STEP_CONTINUED, 16#0406).
-define(EV_STEP_ENDED, 16#0407).
-define(EV_LOG, 16#0408).
-define(EV_BREAKPOINT_ERROR, 16#0409).

-define(E_UNKNOWN_METHOD, 5).
-define(E_FAILED, 9).
-define(E_NOT_FOUND, 16#8001).
-define(E_NOT_LOCAL, 16#8004).
-define(E_BAD_REQUEST, 16#8005).
-define(E_DEBUGGER_BUSY, 16#8007).
-define(E_STATE_CHANGED, 16#8006).
-define(E_NOT_PAUSED, 16#8008).
-define(E_EVALUATION_OFF, 16#8009).
-define(E_NO_VALUE, 16#800A).
-define(E_TIMEOUT, 7).

-type wire_error() :: {error, non_neg_integer(), binary(), iodata()}.

%% Called by the connection process (`Conn`, the engine's owner): decodes the request,
%% starts the engine if needed and hands it the request; the engine answers `Worker`, which
%% runs await/0. Never raises.
-spec submit(pid(), pid(), non_neg_integer(), map()) -> ok | wire_error().
submit(Conn, Worker, Method, Params) ->
    try decode(Method, Params) of
        {ok, Req} ->
            case iridis_dbg:start(Conn, #{secret => fun iridis_helper_term:is_secret/1,
                                          bound => fun iridis_helper_term:bound/2}) of
                {ok, Agent} ->
                    ok = iridis_dbg:request(Agent, Req, Worker, Method),
                    Worker ! {iridis_dbg_agent, Agent},
                    ok;
                {error, {already_exists, Holder}} ->
                    err(?E_DEBUGGER_BUSY, <<"another debugger is registered on this node">>,
                        #{holder => Holder});
                {error, unavailable} ->
                    err(?E_UNKNOWN_METHOD, <<"unknown method">>, #{});
                {error, _} ->
                    err(?E_FAILED, <<"the debugger could not start">>, #{})
            end;
        {error, Code, Msg} ->
            err(Code, Msg, #{})
    catch
        _:_ -> err(?E_FAILED, <<"the debugger could not start">>, #{})
    end.

err(Code, Msg, Detail) -> {error, Code, Msg, term_to_binary(Detail)}.

%% The body of a DEBUG request's worker.
-spec await() -> {ok, boolean(), binary()} | wire_error().
await() ->
    receive
        {iridis_dbg_agent, Agent} ->
            MRef = erlang:monitor(process, Agent),
            receive
                {iridis_dbg_reply, _Tag, Result} ->
                    result(Result);
                {'DOWN', MRef, process, Agent, _} ->
                    receive
                        {iridis_dbg_reply, _Tag, Result} -> result(Result)
                    after 0 ->
                        err(?E_FAILED, <<"the debugger stopped">>, #{})
                    end
            end
    end.

result({ok, Map}) -> {ok, false, term_to_binary(Map)};
result({error, not_paused}) -> err(?E_NOT_PAUSED, <<"the process is not paused">>, #{});
result({error, bad_scope}) ->
    err(?E_BAD_REQUEST, <<"scope must be any, a local pid or {name, Name}">>, #{});
result({error, too_many_breakpoints}) -> err(?E_BAD_REQUEST, <<"too many breakpoints">>, #{});
result({error, bad_request}) -> err(?E_BAD_REQUEST, <<"malformed debug request">>, #{});
result({error, evaluation_off}) ->
    err(?E_EVALUATION_OFF, <<"evaluation, conditions and log points are off (the folder is not trusted)">>, #{});
result({error, gone}) -> err(?E_NO_VALUE, <<"the value is gone (the process resumed)">>, #{});
result({error, no_variable}) -> err(?E_NO_VALUE, <<"no such variable in this frame">>, #{});
result({error, unavailable}) -> err(?E_NO_VALUE, <<"the variable is not available in this frame">>, #{});
result({error, too_large}) -> err(?E_NO_VALUE, <<"the value is too large to copy">>, #{});
result({error, no_frame}) -> err(?E_NO_VALUE, <<"no such frame">>, #{});
result({error, running}) -> err(?E_NOT_PAUSED, <<"the process is not paused">>, #{});
result({error, dead}) -> err(?E_NOT_PAUSED, <<"the process exited">>, #{});
result({error, changed}) -> err(?E_STATE_CHANGED, <<"the selected part no longer exists">>, #{});
result({error, timeout}) -> err(?E_TIMEOUT, <<"reading the value timed out">>, #{});
result({error, _} = E) ->
    case iridis_dbg_channel_beam:result(E) of
        none -> err(?E_FAILED, <<"internal debugger error">>, #{});
        Wire -> Wire
    end.

%% Engine event -> {ok, Method, Payload}.
-spec encode_event(term()) -> {ok, non_neg_integer(), binary()} | error.
encode_event({stopped, M}) -> {ok, ?EV_STOPPED, term_to_binary(M)};
encode_event({resumed, M}) -> {ok, ?EV_RESUMED, term_to_binary(M)};
encode_event({process_exited, #{reason := R} = M}) ->
    {ok, ?EV_PROCESS_EXITED, term_to_binary(M#{reason := iridis_helper_term:bound_small(R)})};
encode_event({breakpoint_resolved, M}) -> {ok, ?EV_BREAKPOINT_RESOLVED, term_to_binary(M)};
encode_event({instrument_pending, M}) -> {ok, ?EV_INSTRUMENT_PENDING, term_to_binary(M)};
encode_event({step_continued, M}) -> {ok, ?EV_STEP_CONTINUED, term_to_binary(M)};
encode_event({step_ended, M}) -> {ok, ?EV_STEP_ENDED, term_to_binary(M)};
encode_event({log, M}) -> {ok, ?EV_LOG, term_to_binary(M)};
encode_event({breakpoint_error, M}) -> {ok, ?EV_BREAKPOINT_ERROR, term_to_binary(M)};
encode_event(E) -> iridis_dbg_channel_beam:encode_event(E).

%% Method + parameter map -> engine request.
-spec decode(non_neg_integer(), map()) -> {ok, iridis_dbg:request()} | {error, non_neg_integer(), binary()}.
decode(?M_DEBUG_INFO, _) -> {ok, info};
decode(?M_BREAKPOINT_LIST, _) -> {ok, list_breakpoints};
decode(?M_PAUSED, _) -> {ok, paused};
decode(?M_DEBUG_DETACH, _) -> {ok, detach};
decode(?M_BREAKPOINT_SET, P) ->
    with_module(P, fun(M, L) ->
                           case {scope(maps:get(scope, P, any)), bp_options(P)} of
                               {{ok, S}, {ok, none}} -> {ok, {set_breakpoint, M, L, S}};
                               {{ok, S}, {ok, O}} -> {ok, {set_breakpoint, M, L, S, O}};
                               {error, _} -> {error, ?E_BAD_REQUEST,
                                              <<"scope must be any, a local pid or {name, Name}">>};
                               {_, error} -> {error, ?E_BAD_REQUEST,
                                              <<"condition and log (binaries of at most 4,096 bytes), "
                                                "hit_count (positive integer), hit_mode (ge, eq or every)">>}
                           end
                   end);
decode(?M_DEBUG_OPTIONS, P) ->
    case maps:get(evaluate, P, undefined) of
        B when is_boolean(B) -> {ok, {options, #{evaluate => B}}};
        undefined -> {ok, {options, #{}}};
        _ -> {error, ?E_BAD_REQUEST, <<"evaluate must be a boolean">>}
    end;
decode(?M_EVALUATE, P) ->
    with_pid(P, fun(Pid) ->
                        Exprs = case {maps:get(exprs, P, undefined), maps:get(expr, P, undefined)} of
                                    {L, _} when is_list(L) -> L;
                                    {undefined, E} when is_binary(E) -> [E];
                                    _ -> bad
                                end,
                        Timeout = maps:get(timeout_ms, P, 5000),
                        case {frame(P), Exprs} of
                            {{ok, F}, [_ | _]} when length(Exprs) =< 64, is_integer(Timeout), Timeout > 0 ->
                                case lists:all(fun(E) -> is_binary(E) andalso byte_size(E) =< 65536 end, Exprs) of
                                    true -> {ok, {evaluate, Pid, F, Exprs, #{timeout_ms => Timeout}}};
                                    false -> bad_eval()
                                end;
                            _ ->
                                bad_eval()
                        end
                end);
decode(?M_VALUE, P) ->
    with_pid(P, fun(Pid) ->
                        case {value_ref(P), value_req(P)} of
                            {{ok, Ref}, {ok, Req}} -> {ok, {value, Pid, Ref, Req}};
                            _ -> {error, ?E_BAD_REQUEST,
                                  <<"name (with frame, macro) or result, path (at most 64 steps), "
                                    "offset and bounds">>}
                        end
                end);
decode(?M_BREAKPOINT_CLEAR, P) ->
    with_module(P, fun(M, L) -> {ok, {clear_breakpoint, M, L}} end);
decode(?M_CONTINUE, P) ->
    with_pid(P, fun(Pid) -> {ok, {continue, Pid}} end);
decode(?M_FRAMES, P) ->
    with_pid(P, fun(Pid) ->
                        case maps:get(frame, P, top) of
                            top -> {ok, {frames, Pid, top}};
                            N when is_integer(N), N >= 0 -> {ok, {frames, Pid, N}};
                            _ -> {error, ?E_BAD_REQUEST, <<"frame must be top or an integer">>}
                        end
                end);
decode(?M_STEP, P) ->
    with_pid(P, fun(Pid) ->
                        case maps:get(kind, P, undefined) of
                            K when K =:= over; K =:= into; K =:= out -> {ok, {step, Pid, K}};
                            _ -> {error, ?E_BAD_REQUEST, <<"kind must be over, into or out">>}
                        end
                end);
decode(?M_RUN_TO, P) ->
    with_pid(P, fun(Pid) -> with_module(P, fun(M, L) -> {ok, {run_to, Pid, M, L}} end) end);
decode(?M_STEP_OPTIONS, P) ->
    Root = maps:get(project_root, P, undefined),
    Packages = maps:get(packages, P, []),
    Linger = maps:get(linger_ms, P, undefined),
    case (Root =:= undefined orelse (is_binary(Root) andalso byte_size(Root) =< 4096))
         andalso is_list(Packages) andalso length(Packages) =< 1024
         andalso lists:all(fun(B) -> is_binary(B) andalso byte_size(B) =< 255 end, Packages)
         andalso (Linger =:= undefined orelse
                  (is_integer(Linger) andalso Linger >= 0 andalso Linger =< 600000)) of
        true -> {ok, {step_options, #{project_root => Root, packages => Packages,
                                      linger_ms => Linger}}};
        false -> {error, ?E_BAD_REQUEST,
                  <<"project_root (binary), packages (binaries), linger_ms (0..600000)">>}
    end;
decode(?M_MODULES_CHANGED, P) ->
    case maps:get(modules, P, all) of
        all -> {ok, {modules_changed, all}};
        L when is_list(L), length(L) =< 1024 ->
            {ok, {modules_changed, [M || B <- L, {ok, M} <- [loaded(B)]]}};
        _ -> {error, ?E_BAD_REQUEST, <<"modules must be all or a list of names">>}
    end;
decode(?M_BREAKPOINT_SET_PENDING, P) ->
    %% A module that is loaded or on the code path is set as usual; one that is not (a test
    %% module compiled when the run starts, or project code before Mix has put it on the
    %% path) waits by name: no atom is made from the host's text.
    with_name(P, fun(B, L) ->
                         case {scope(maps:get(scope, P, any)), bp_options(P), module_atom(B)} of
                             {{ok, S}, {ok, none}, {ok, M}} -> {ok, {set_breakpoint, M, L, S}};
                             {{ok, S}, {ok, O}, {ok, M}} -> {ok, {set_breakpoint, M, L, S, O}};
                             {{ok, S}, {ok, O}, error} -> {ok, {set_pending, B, L, S, O}};
                             {error, _, _} ->
                                 {error, ?E_BAD_REQUEST,
                                  <<"scope must be any, a local pid or {name, Name}">>};
                             {_, error, _} ->
                                 {error, ?E_BAD_REQUEST,
                                  <<"condition and log (binaries of at most 4,096 bytes), "
                                    "hit_count (positive integer), hit_mode (ge, eq or every)">>}
                         end
                 end);
decode(?M_BREAKPOINT_CLEAR_PENDING, P) ->
    with_name(P, fun(B, L) ->
                         case module_atom(B) of
                             {ok, M} -> {ok, {clear_pending, B, M, L}};
                             error -> {ok, {clear_pending, B, undefined, L}}
                         end
                 end);
decode(?M_TEST_READY, _) ->
    {ok, test_ready};
decode(M, P) when M >= 16#0320, M =< 16#032F ->
    iridis_dbg_channel_beam:decode(M, P);
decode(_, _) ->
    {error, ?E_UNKNOWN_METHOD, <<"unknown method">>}.

bp_options(P) ->
    Cond = maps:get(condition, P, undefined),
    Log = maps:get(log, P, undefined),
    Hit = maps:get(hit_count, P, undefined),
    Mode = maps:get(hit_mode, P, ge),
    Src = fun(undefined) -> true;
             (B) -> is_binary(B) andalso byte_size(B) > 0 andalso byte_size(B) =< 4096
          end,
    case Src(Cond) andalso Src(Log)
         andalso (Hit =:= undefined orelse (is_integer(Hit) andalso Hit > 0 andalso Hit < 1 bsl 40))
         andalso (Mode =:= ge orelse Mode =:= eq orelse Mode =:= every) of
        false ->
            error;
        true ->
            O = maps:from_list([{condition, Cond} || Cond =/= undefined]
                               ++ [{log, Log} || Log =/= undefined]
                               ++ [{hit_count, {Mode, Hit}} || Hit =/= undefined]),
            case map_size(O) of
                0 -> {ok, none};
                _ -> {ok, O}
            end
    end.

bad_eval() ->
    {error, ?E_BAD_REQUEST,
     <<"exprs (1 to 64 binaries of at most 64 KiB), frame (top or an integer), timeout_ms">>}.

frame(P) ->
    case maps:get(frame, P, top) of
        top -> {ok, top};
        N when is_integer(N), N >= 0 -> {ok, N};
        _ -> error
    end.

value_ref(P) ->
    case {maps:get(result, P, undefined), maps:get(name, P, undefined), frame(P)} of
        {Id, _, _} when is_integer(Id), Id > 0 -> {ok, {result, Id}};
        {undefined, N, {ok, F}} when is_binary(N), byte_size(N) =< 255 ->
            case maps:get(macro, P, undefined) of
                undefined -> {ok, {var, F, N, none}};
                B when is_binary(B) ->
                    case loaded(B) of
                        {ok, M} -> {ok, {var, F, N, M}};
                        error -> error
                    end;
                _ -> error
            end;
        _ -> error
    end.

value_req(P) ->
    Path = maps:get(path, P, []),
    Offset = maps:get(offset, P, 0),
    Ints = [{K, maps:get(K, P)} || K <- [elems, depth, bin, budget], is_map_key(K, P)],
    case is_list(Path) andalso length(Path) =< 64 andalso lists:all(fun step/1, Path)
         andalso is_integer(Offset) andalso Offset >= 0
         andalso lists:all(fun({_, V}) -> is_integer(V) andalso V > 0 end, Ints) of
        true -> {ok, maps:from_list([{path, Path}, {offset, Offset} | Ints])};
        false -> error
    end.

step({elem, I}) -> is_integer(I) andalso I >= 0;
step({key, {atom, T}}) -> is_binary(T);
step({key, {bin, B}}) -> is_binary(B);
step({key, {int, I}}) -> is_integer(I);
step({key, {pos, I}}) -> is_integer(I) andalso I >= 0;
step(_) -> false.

with_name(P, F) ->
    case {maps:get(module, P, undefined), maps:get(line, P, undefined)} of
        {B, L} when is_binary(B), byte_size(B) > 0, byte_size(B) =< 255,
                    is_integer(L), L > 0, L < 16#1000000 ->
            F(B, L);
        _ ->
            {error, ?E_BAD_REQUEST, <<"module (binary) and line (positive integer) are required">>}
    end.

with_module(P, F) ->
    case {maps:get(module, P, undefined), maps:get(line, P, undefined)} of
        {B, L} when is_binary(B), byte_size(B) > 0, byte_size(B) =< 255,
                    is_integer(L), L > 0, L < 16#1000000 ->
            case module_atom(B) of
                {ok, M} -> F(M, L);
                error -> {error, ?E_NOT_FOUND, <<"no such module on the code path">>}
            end;
        _ ->
            {error, ?E_BAD_REQUEST, <<"module (binary) and line (positive integer) are required">>}
    end.

with_pid(P, F) ->
    case maps:get(pid, P, undefined) of
        Pid when is_pid(Pid), node(Pid) =:= node() -> F(Pid);
        Pid when is_pid(Pid) -> {error, ?E_NOT_LOCAL, <<"the process is on another node">>};
        _ -> {error, ?E_BAD_REQUEST, <<"pid is required">>}
    end.

scope(any) -> {ok, any};
scope(Pid) when is_pid(Pid), node(Pid) =:= node() -> {ok, Pid};
scope({name, N}) when is_binary(N), byte_size(N) =< 255 -> {ok, {name, N}};
scope(S) -> iridis_dbg_channel_beam:scope(S).

%% The module named B when it is loaded or its `.beam` is on the code path (no atom is made
%% otherwise). Also used by iridis_dbg_capture.
-spec module_atom(binary()) -> {ok, module()} | error.
module_atom(B) ->
    case loaded(B) of
        {ok, M} -> {ok, M};
        error ->
            case binary:match(B, [<<"/">>, <<"\\">>, <<0>>]) of
                nomatch ->
                    case code:where_is_file(binary_to_list(B) ++ ".beam") of
                        non_existing -> error;
                        Path -> from_beam(B, Path)
                    end;
                _ ->
                    error
            end
    end.

from_beam(B, Path) ->
    case beam_lib:info(Path) of
        Info when is_list(Info) ->
            case lists:keyfind(module, 1, Info) of
                {module, M} ->
                    case atom_to_binary(M, utf8) =:= B of
                        true -> {ok, M};
                        false -> error
                    end;
                false -> error
            end;
        _ ->
            error
    end.

%% A loaded module whose name is B.
loaded(B) when is_binary(B) ->
    case [M || {M, _} <- code:all_loaded(), atom_to_binary(M, utf8) =:= B] of
        [M | _] -> {ok, M};
        [] -> error
    end;
loaded(_) ->
    error.
