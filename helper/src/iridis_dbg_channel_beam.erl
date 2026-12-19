%% DEBUG methods and events of the BEAM-only parts (DBG-07; ADR 0600), beside
%% iridis_dbg_channel, which hands them here: methods 0x0320-0x032F, events 0x0420-0x042F.
%% Message schema: docs/debug-protocol.md ("BEAM-only").
-module(iridis_dbg_channel_beam).

-export([decode/2, encode_event/1, result/1, scope/1]).

-define(M_MAILBOX, 16#0320).
-define(M_CALLERS, 16#0321).
-define(M_HOLD_CALLERS, 16#0322).
-define(M_BEAM_OPTIONS, 16#0323).
-define(M_HISTORY_START, 16#0324).
-define(M_HISTORY_STOP, 16#0325).
-define(M_HISTORY, 16#0326).

-define(EV_RAISED, 16#0420).
-define(EV_CRASHED, 16#0421).
-define(EV_HISTORY_STOPPED, 16#0422).

-define(E_UNKNOWN_METHOD, 5).
-define(E_FAILED, 9).
-define(E_NOT_FOUND, 16#8001).
-define(E_NOT_LOCAL, 16#8004).
-define(E_BAD_REQUEST, 16#8005).

-spec decode(non_neg_integer(), map()) -> {ok, term()} | {error, non_neg_integer(), binary()}.
decode(?M_MAILBOX, P) ->
    with_pid(P, fun(Pid) ->
                        Off = maps:get(offset, P, 0),
                        Lim = maps:get(limit, P, 100),
                        case is_integer(Off) andalso Off >= 0 andalso is_integer(Lim)
                             andalso Lim > 0 andalso Lim =< 500 of
                            true -> {ok, {beam, {mailbox, Pid, Off, Lim}}};
                            false -> {error, ?E_BAD_REQUEST, <<"offset >= 0, limit 1..500">>}
                        end
                end);
decode(?M_CALLERS, P) ->
    case maps:get(pids, P, undefined) of
        L when is_list(L), length(L) =< 64 ->
            case lists:all(fun local_pid/1, L) of
                true -> {ok, {beam, {callers, L}}};
                false -> {error, ?E_BAD_REQUEST, <<"pids must be local pids">>}
            end;
        _ ->
            {error, ?E_BAD_REQUEST, <<"pids (at most 64) are required">>}
    end;
decode(?M_HOLD_CALLERS, P) ->
    with_pid(P, fun(Pid) ->
                        case maps:get(hold, P, undefined) of
                            B when is_boolean(B) -> {ok, {beam, {hold_callers, Pid, B}}};
                            _ -> {error, ?E_BAD_REQUEST, <<"hold (boolean) is required">>}
                        end
                end);
decode(?M_BEAM_OPTIONS, P) ->
    Opts = maps:with([break_on_raise, raise_notices, crash_events], P),
    case lists:all(fun is_boolean/1, maps:values(Opts)) of
        true -> {ok, {beam, {options, Opts}}};
        false -> {error, ?E_BAD_REQUEST, <<"options are booleans">>}
    end;
decode(?M_HISTORY_START, P) ->
    case maps:get(pids, P, undefined) of
        L when is_list(L), length(L) =< 16 ->
            case lists:all(fun local_pid/1, L) of
                true -> {ok, {beam, {history_start, L}}};
                false -> {error, ?E_BAD_REQUEST, <<"pids must be local pids">>}
            end;
        _ ->
            {error, ?E_BAD_REQUEST, <<"pids (at most 16) are required">>}
    end;
decode(?M_HISTORY_STOP, P) ->
    case maps:get(pids, P, all) of
        all -> {ok, {beam, {history_stop, all}}};
        L when is_list(L), length(L) =< 64 ->
            {ok, {beam, {history_stop, [X || X <- L, is_pid(X)]}}};
        _ -> {error, ?E_BAD_REQUEST, <<"pids must be all or a list">>}
    end;
decode(?M_HISTORY, P) ->
    with_pid(P, fun(Pid) ->
                        Before = maps:get(before, P, latest),
                        Lim = maps:get(limit, P, 200),
                        case (Before =:= latest orelse is_integer(Before))
                             andalso is_integer(Lim) andalso Lim > 0 andalso Lim =< 500 of
                            true -> {ok, {beam, {history, Pid, Before, Lim}}};
                            false -> {error, ?E_BAD_REQUEST,
                                      <<"before (latest or a sequence number), limit 1..500">>}
                        end
                end);
decode(_, _) ->
    {error, ?E_UNKNOWN_METHOD, <<"unknown method">>}.

local_pid(P) -> is_pid(P) andalso node(P) =:= node().

with_pid(P, F) ->
    case maps:get(pid, P, undefined) of
        Pid when is_pid(Pid), node(Pid) =:= node() -> F(Pid);
        Pid when is_pid(Pid) -> {error, ?E_NOT_LOCAL, <<"the process is on another node">>};
        _ -> {error, ?E_BAD_REQUEST, <<"pid is required">>}
    end.

%% A breakpoint scope of this part: {message, Target, Pattern, Source}.
-spec scope(term()) -> {ok, term()} | error.
scope({message, Target, Spec, Src} = S) ->
    case iridis_dbg_beam:valid_scope(S) of
        true -> {ok, {message, Target, Spec, Src}};
        false -> error
    end;
scope(_) ->
    error.

-spec encode_event(term()) -> {ok, non_neg_integer(), binary()} | error.
encode_event({raised, M}) -> {ok, ?EV_RAISED, term_to_binary(M)};
encode_event({crashed, M}) -> {ok, ?EV_CRASHED, term_to_binary(M)};
encode_event({history_stopped, M}) -> {ok, ?EV_HISTORY_STOPPED, term_to_binary(M)};
encode_event(_) -> error.

%% Error results of these requests, or none.
-spec result(term()) -> {error, non_neg_integer(), binary(), iodata()} | none.
result({error, noproc}) -> err(?E_NOT_FOUND, <<"no such process">>);
result({error, too_many}) -> err(?E_BAD_REQUEST, <<"at most 16 processes are recorded at once">>);
result({error, beam_unavailable}) -> err(?E_FAILED, <<"this part of the debugger is not running">>);
result({error, raise_stop}) ->
    err(?E_FAILED, <<"a process stopped at a raise can only continue">>);
result(_) -> none.

err(Code, Msg) -> {error, Code, Msg, term_to_binary(#{})}.
