%% Crash events (DBG-07; ADR 0606): a logger handler, at level `error`, that recognises the
%% reports OTP and Elixir write when a process dies of an exception and passes a compact
%% summary to the recorder (`iridis_dbg_trace`, which merges it with the process's history
%% and sends CRASHED). It costs nothing until something logs an error, and never raises
%% (logger would remove it).
%%
%%   gen_server terminate  (GenServer, Agent; domain [otp])     reason, stack, last message
%%   proc_lib crash        (when SASL reports pass the filters)  class, reason, stack
%%   Task terminating      (Elixir's Task, Task.Supervisor)      reason, stack, function
%%   "Error in process"    (a plain spawn; written by the VM)    reason, stack
%%
%% Only crashes of project processes count: the process's initial call, or a module on the
%% crash stack, is project code (iridis_dbg_beam:project_module/2). The handler runs in the
%% process that logs (the crashing one, except for the VM's report), so it reads that
%% process's own dictionary.
-module(iridis_dbg_crash).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([install/2, remove/1, log/2, classify/2]).

-define(ID, iridis_dbg_crash).

-spec install(pid(), map()) -> ok | {error, term()}.
install(Tracer, Policy) ->
    Config = #{tracer => Tracer, policy => Policy},
    case ?TRY(logger:add_handler(?ID, ?MODULE, #{level => error, config => Config})) of
        ok -> ok;
        {error, {already_exist, _}} -> ?TRY(logger:update_handler_config(?ID, config, Config));
        Other -> {error, Other}
    end.

%% Removes the handler if Tracer installed it: a VM can run more than one recorder (the
%% debugger's and C-20's, ADR 0642), and one that stops must not take the other's crash
%% events with it (DBG-14, ADR 0761).
-spec remove(pid()) -> ok.
remove(Tracer) ->
    case ?TRY(logger:get_handler_config(?ID)) of
        {ok, #{config := #{tracer := Tracer}}} -> _ = ?TRY(logger:remove_handler(?ID)), ok;
        _ -> ok
    end.

%% logger handler callback.
-spec log(map(), map()) -> ok.
log(Event, #{config := #{tracer := T, policy := Policy}}) ->
    _ = ?TRY(case classify(Event, self()) of
                 {ok, Pid, Info} ->
                     case project(Info, Policy) of
                         true -> T ! {iridis_dbg_crash, Pid, Info#{source => logger}};
                         false -> ok
                     end;
                 none ->
                     ok
             end),
    ok;
log(_, _) ->
    ok.

%% {ok, Pid, Info} for a crash report, else none. Info: reason, class, stack, last_message,
%% registered_name, initial_call (what is known).
-spec classify(map(), pid()) -> {ok, pid(), map()} | none.
classify(#{msg := {report, #{label := {gen_server, terminate}} = R}}, Self) ->
    {Reason, Stack} = split(maps:get(reason, R, undefined)),
    {ok, Self, own(Self, #{reason => Reason, stack => Stack, class => class(Stack),
                           last_message => maps:get(last_message, R, undefined)})};
classify(#{msg := {report, #{label := {proc_lib, crash}, report := [Info | _]}}}, _Self)
  when is_list(Info) ->
    case proplists:get_value(pid, Info) of
        Pid when is_pid(Pid) ->
            {Class, Reason, Stack} = case proplists:get_value(error_info, Info) of
                                         {C, Rs, St} -> {C, Rs, St};
                                         _ -> {exit, undefined, []}
                                     end,
            {ok, Pid, #{reason => Reason, stack => Stack, class => Class,
                        registered_name => case proplists:get_value(registered_name, Info) of
                                               N when is_atom(N), N =/= [] -> N;
                                               _ -> undefined
                                           end,
                        initial_call => mfa(proplists:get_value(initial_call, Info))}};
        _ ->
            none
    end;
classify(#{msg := {report, #{label := {'Elixir.Task.Supervisor', terminating}, report := R}}},
         Self) when is_map(R) ->
    {Reason, Stack} = split(maps:get(reason, R, undefined)),
    {ok, Self, own(Self, #{reason => Reason, stack => Stack, class => class(Stack)})};
classify(#{msg := {Format, [Pid, _Node, Value]}}, _Self) when is_pid(Pid), is_list(Format) ->
    case lists:prefix("Error in process", Format) of
        true ->
            {Reason, Stack} = split(Value),
            {ok, Pid, #{reason => Reason, stack => Stack, class => class(Stack)}};
        false ->
            none
    end;
classify(_, _) ->
    none.

split({Reason, [{M, F, A, L} | _] = Stack}) when is_atom(M), is_atom(F), is_list(L),
                                                 is_integer(A) orelse is_list(A) ->
    {Reason, Stack};
split(Reason) ->
    {Reason, []}.

class([]) -> exit;
class(_) -> error.

own(Self, Info) ->
    Name = case ?TRY(erlang:process_info(Self, registered_name)) of
               {registered_name, N} when is_atom(N) -> N;
               _ -> undefined
           end,
    Init = case get('$initial_call') of
               {M, F, A} when is_atom(M) -> {M, F, A};
               _ -> undefined
           end,
    Info#{registered_name => Name, initial_call => Init}.

mfa({M, F, A}) when is_atom(M), is_atom(F) -> {M, F, if is_list(A) -> length(A); true -> A end};
mfa(_) -> undefined.

project(Info, Policy) ->
    Mods = [M || {M, _, _} <- [maps:get(initial_call, Info, undefined)], is_atom(M)]
        ++ [M || {M, _, _, _} <- lists:sublist(maps:get(stack, Info, []), 16), is_atom(M)],
    lists:any(fun(M) -> iridis_dbg_beam:project_module(M, Policy) end, lists:usort(Mods)).
