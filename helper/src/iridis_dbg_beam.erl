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
%% Break on raise (ADR 0602). Instrumented modules (iridis_dbg_compile) are recompiled with
%% every `erlang:error/1,2,3`, `erlang:raise/3`, `erlang:throw/1` and `erlang:exit/1` call
%% passing its reason through `iridis_dbg_hook:raised(Class, Reason)`, which returns the
%% reason and costs one remote call on the raise path only. The hook module is generated
%% here at run time with `beam_debug_info` (the helper itself is built with OTP 27, which has
%% no such option) and holds the one permanent line breakpoint, enabled only while break on
%% raise is on. A hit there pauses the process at the frame below the hook: the raise site,
%% with its variables. Hook frames never reach the IDE (strip/1).
%%
%% OTP 29+ with `+D` only (iridis_dbg:available/0); compiled with OTP 27 like the rest of the
%% helper (ADR 0106). Host strings never become atoms: atoms in patterns are matched by text.
-module(iridis_dbg_beam).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([start/2, stop/1, request/4, policy/2, after_request/2, paused/1, resumed/1,
         raise_site/2, raise_stopped/2, is_hook/1, strip/1, which/1, valid_scope/1,
         in_scope/2, match/2, rewrite/1, preview/2, preview/3, message_kind/1,
         mailbox/5, kind_of/1, exception_message/1, project_module/2, analyse/1]).

-define(HOOK, iridis_dbg_hook).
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

%% Beam state, kept in the agent's record: #{watch, trace, hook => Line | none,
%% raise => boolean(), notices => boolean(), crash => boolean()}.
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
    Hook = case ?TRY(hook()) of
               {ok, L} -> L;
               _ -> none
           end,
    %% Crash events are on by default: they cost nothing until a process crashes.
    _ = Trace =/= undefined andalso
        ?TRY(iridis_dbg_trace:options(Trace, #{crash_events => true})) =:= ok,
    #{watch => Watch, trace => Trace, hook => Hook, raise => false, notices => true,
      crash => true}.

-spec stop(map()) -> ok.
stop(Beam) ->
    _ = set_hook(Beam, false),
    [?TRY(P ! {stop, self()}) || K <- [watch, trace], P <- [maps:get(K, Beam, undefined)],
                                 is_pid(P)],
    ok.

%% The step policy's project root also says which modules and processes are the project's
%% for raise notices, crash events and the call history.
-spec policy(map(), map()) -> ok.
policy(Policy, Beam) ->
    case maps:get(trace, Beam, undefined) of
        T when is_pid(T) -> T ! {policy, Policy}, ok;
        _ -> ok
    end.

%% After a breakpoint request: the watcher follows the message-scope targets.
-spec after_request(term(), map()) -> ok.
after_request(Req, Bps) when element(1, Req) =:= set_breakpoint;
                             element(1, Req) =:= clear_breakpoint ->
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
    to(watch, {callers, [P || P <- Pids, is_pid(P)], ReplyTo, Tag}, Beam);
request({hold_callers, Pid, Hold}, {ReplyTo, Tag}, Beam, #{paused := Paused})
  when is_pid(Pid), is_boolean(Hold) ->
    case is_map_key(Pid, Paused) orelse not Hold of
        true -> to(watch, {hold, Pid, Hold, ReplyTo, Tag}, Beam);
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
    Hooked = set_hook(Beam, Raise),
    _ = case maps:get(trace, Beam) of
            T when is_pid(T) ->
                iridis_dbg_trace:options(T, #{raise_notices => Raise andalso Notices,
                                              crash_events => Crash});
            _ -> ok
        end,
    {{ok, #{break_on_raise => Raise andalso Hooked, raise_notices => Notices,
            crash_events => Crash, hook => Hooked}}, Beam};
request({history_start, Pids}, {ReplyTo, Tag}, Beam, _Ctx)
  when is_list(Pids), length(Pids) =< 16 ->
    to(trace, {history_start, [P || P <- Pids, is_pid(P), node(P) =:= node()], ReplyTo, Tag},
       Beam);
request({history_stop, Which}, {ReplyTo, Tag}, Beam, _Ctx)
  when Which =:= all; is_list(Which) ->
    to(trace, {history_stop, Which, ReplyTo, Tag}, Beam);
request({history, Pid, Before, Lim}, {ReplyTo, Tag}, Beam, _Ctx)
  when is_pid(Pid), Before =:= latest orelse is_integer(Before),
       is_integer(Lim), Lim > 0 ->
    to(trace, {history, Pid, Before, min(Lim, ?MAX_PAGE), ReplyTo, Tag}, Beam).

to(Key, Msg, Beam) ->
    case maps:get(Key, Beam, undefined) of
        P when is_pid(P) ->
            case is_process_alive(P) of
                true -> P ! Msg, {noreply, Beam};
                false -> {{error, unavailable}, Beam}
            end;
        _ ->
            {{error, unavailable}, Beam}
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
%% Break on raise

-spec is_hook(module()) -> boolean().
is_hook(M) -> M =:= ?HOOK.

%% The hook module, generated once per node and never unloaded: instrumented modules call
%% it, and they may outlive an agent (restores wait for old code to finish).
hook() ->
    case erlang:module_loaded(?HOOK) of
        true -> hook_line();
        false -> load_hook()
    end.

load_hook() ->
    case compile:forms(hook_forms(), [beam_debug_info, binary, return_errors,
                                      no_spawn_compiler_process]) of
        {ok, ?HOOK, Bin} ->
            case code:load_binary(?HOOK, "iridis_dbg_hook.erl", Bin) of
                {module, ?HOOK} -> hook_line();
                _ -> error
            end;
        _ ->
            error
    end.

%% raised(Class, Reason) -> pass(Class, Reason), Reason.   (the breakpoint: line 3)
hook_forms() ->
    [{attribute, 1, module, ?HOOK},
     {attribute, 1, export, [{raised, 2}, {pass, 2}]},
     {function, 2, raised, 2,
      [{clause, 2, [{var, 2, 'Class'}, {var, 2, 'Reason'}], [],
        [{call, 3, {remote, 3, {atom, 3, ?HOOK}, {atom, 3, pass}},
          [{var, 3, 'Class'}, {var, 3, 'Reason'}]},
         {var, 4, 'Reason'}]}]},
     {function, 5, pass, 2, [{clause, 5, [{var, 5, '_'}, {var, 5, '_'}], [], [{atom, 5, ok}]}]}].

hook_line() ->
    case ?TRY(erl_debugger:breakpoints(?HOOK)) of
        {ok, #{{raised, 2} := Lines}} when map_size(Lines) > 0 ->
            {ok, lists:min(maps:keys(Lines))};
        _ ->
            error
    end.

%% Returns whether the hook's line is now as asked.
set_hook(#{hook := Line}, On) when is_integer(Line) ->
    ?TRY(erl_debugger:breakpoint(?HOOK, Line, On)) =:= ok;
set_hook(_, _) ->
    false.

%% A process stopped at the hook: where it raised. {ok, Info} with the site's frame number,
%% MFA and line, the class, the exception's kind and message (a struct's `message` field when
%% it is a binary: no user code), a preview of the reason, and the handler that will catch
%% it (the first frame below the site that holds a `catch`), or skip (break on raise is off,
%% or the stack cannot be read: the process runs on).
-spec raise_site(pid(), map()) -> {ok, map()} | skip.
raise_site(Pid, #{raise := true}) ->
    case iridis_dbg_step:stack(Pid, 64) of
        {ok, Stack} ->
            {_Depth, _BpNo, _X, User} = Frames = iridis_dbg_step:frames(Stack),
            case [F || {_, {M, _, _}, _, _} = F <- User, M =/= ?HOOK] of
                [{No, MFA, Line, _} | Below] ->
                    Class = case iridis_dbg_step:var_value(Pid, Frames, {x, 0}) of
                                {ok, C} when is_atom(C) -> C;
                                _ -> error
                            end,
                    Reason = case iridis_dbg_step:var_value(Pid, Frames, {x, 1}) of
                                 {ok, R} -> {ok, R};
                                 error -> error
                             end,
                    Base = #{frame => No, mfa => MFA, line => Line,
                             class => class_name(Class), caught_by => caught_by(Below)},
                    {ok, case Reason of
                             {ok, R1} ->
                                 _ = raise_stopped(Pid, R1),
                                 Base#{kind => kind_of(R1), message => exception_message(R1),
                                       preview => preview(R1)};
                             error ->
                                 Base#{kind => undefined, message => undefined,
                                       preview => <<"(too large to read)">>}
                         end};
                [] ->
                    skip
            end;
        error ->
            skip
    end;
raise_site(_Pid, _Beam) ->
    skip.

class_name(error) -> error;
class_name(throw) -> throw;
class_name(exit) -> exit;
class_name(_) -> error.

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
        T when is_pid(T) -> T ! {raise_stopped, Pid, Reason}, ok;
        _ -> ok
    end.

%% `Elixir.ArgumentError` for an exception struct, the record-like tag of a tuple, else the
%% term's type.
-spec kind_of(term()) -> binary() | undefined.
kind_of(#{'__struct__' := S, '__exception__' := true}) when is_atom(S) -> atom_to_binary(S, utf8);
kind_of(#{'__struct__' := S}) when is_atom(S) -> atom_to_binary(S, utf8);
kind_of(A) when is_atom(A) -> atom_to_binary(A, utf8);
kind_of(T) when is_tuple(T), tuple_size(T) > 0, is_atom(element(1, T)) ->
    atom_to_binary(element(1, T), utf8);
kind_of(_) -> undefined.

-spec exception_message(term()) -> binary() | undefined.
exception_message(#{'__exception__' := true, message := M}) when is_binary(M) ->
    cut(M, 2000);
exception_message(_) ->
    undefined.

%% Frames as the IDE sees them: the hook's own never.
-spec strip(list()) -> list().
strip(Frames) ->
    [F || F <- Frames, not is_hook_frame(F)].

is_hook_frame(#{mfa := {?HOOK, _, _}}) -> true;
is_hook_frame(_) -> false.

%% Which frame a raise stop reads as `top`: the site.
-spec which(term()) -> top | {frame, non_neg_integer()}.
which({raise, #{frame := No}}) -> {frame, No};
which(_) -> top.

%% ---------------------------------------------------------------------------------------
%% Raise rewrite (iridis_dbg_compile, on the forms of every module it instruments)

-spec rewrite(list()) -> list().
rewrite(Forms) ->
    case erlang:module_loaded(?HOOK) of
        false ->
            Forms;
        true ->
            Local = local_raises(Forms),
            [case F of
                 {function, A, N, Ar, Cs} -> {function, A, N, Ar, rw(Cs, Local)};
                 _ -> F
             end || F <- Forms]
    end.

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

rw({call, A, {remote, _, {atom, _, erlang}, {atom, _, F}} = Fn, Args}, L) ->
    raise_call(A, Fn, F, rw(Args, L));
rw({call, A, {atom, _, F} = Fn, Args}, L) ->
    case lists:member({F, length(Args)}, L) of
        true -> raise_call(A, Fn, F, rw(Args, L));
        false -> {call, A, Fn, rw(Args, L)}
    end;
rw(T, L) when is_tuple(T) ->
    list_to_tuple(rw(tuple_to_list(T), L));
rw([H | T], L) ->
    [rw(H, L) | rw(T, L)];
rw(X, _) ->
    X.

raise_call(A, Fn, error, [R | Rest]) when length(Rest) =< 2 ->
    {call, A, Fn, [hooked(A, {atom, A, error}, R) | Rest]};
raise_call(A, Fn, throw, [R]) ->
    {call, A, Fn, [hooked(A, {atom, A, throw}, R)]};
raise_call(A, Fn, exit, [R]) ->
    {call, A, Fn, [hooked(A, {atom, A, exit}, R)]};
raise_call(A, Fn, raise, [C, R, S]) ->
    %% The class is passed on as written when it is an atom or a variable (evaluating it
    %% twice is then harmless), else as `error`.
    Class = case C of
                {atom, _, _} -> C;
                {var, _, _} -> C;
                _ -> {atom, A, error}
            end,
    {call, A, Fn, [C, hooked(A, Class, R), S]};
raise_call(A, Fn, _F, Args) ->
    {call, A, Fn, Args}.

hooked(A, Class, R) ->
    {call, A, {remote, A, {atom, A, ?HOOK}, {atom, A, raised}}, [Class, R]}.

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
p(T, D, B, S) when is_tuple(T) ->
    seq(<<"{">>, tuple_to_list(T), <<"}">>, D, B, S, fun p/4);
p([], _, B, _) -> out(<<"[]">>, B);
p(T, D, B, S) when is_list(T) ->
    case keyword(T) of
        true -> seq(<<"[">>, T, <<"]">>, D, B, S, fun(KV, D1, B1, S1) -> kw(KV, D1, B1, S1) end);
        false -> list(T, D, B, S)
    end;
p(#{'__struct__' := Mod} = T, D, B, S) when is_atom(Mod) ->
    Fields = lists:sort([{K, V} || K := V <- T, K =/= '__struct__', K =/= '__exception__']),
    {Head, B1} = out([<<"%">>, module_name(Mod), <<"{">>], B),
    {Body, B2} = items(Fields, D, B1, S, fun(KV, D1, Bx, S1) -> kw(KV, D1, Bx, S1) end),
    {Tail, B3} = out(<<"}">>, B2),
    {[Head, Body, Tail], B3};
p(T, D, B, S) when is_map(T) ->
    KVs = lists:sort(maps:to_list(T)),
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

strip_brackets([$< | Rest]) -> list_to_binary([$< | Rest]);
strip_brackets(L) -> list_to_binary(L).

%% Cut to at most N bytes without splitting a UTF-8 sequence.
cut(B, N) when byte_size(B) =< N -> B;
cut(B, N) ->
    Head = binary:part(B, 0, N),
    case unicode:characters_to_binary(Head) of
        Ok when is_binary(Ok) -> Ok;
        {_, Ok, _} when is_binary(Ok) -> Ok;
        _ -> Head
    end.
