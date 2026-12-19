%% Stepping helpers (DBG-04; ADRs 0492, 0560-0563): what a step needs to know about a paused
%% process and its code, read without running any user code.
%%
%% Steps are process-scoped temporary line breakpoints plus a stack-depth check (ADR 0492);
%% the agent (`iridis_dbg`) owns the step state and the reference-counted temporary lines.
%% This module answers its questions:
%%
%%   * the stack of a paused process (suspended only while it is copied) and its depth: the
%%     number of the VM's `<breakpoint>` frame, which counts every frame below it, the
%%     current function's included even on a line where it has no frame of its own yet
%%     (`frame_size => none` in the debug info);
%%   * what a step into the current line may enter: the calls the line's debug entry lists
%%     (a variable's fun resolved from its runtime value, as `edb` does with `fun_info`),
%%     funs the line names or passes, and GenServer calls with the server they reach;
%%   * whether another process that hits a followed line works for the stepping process:
%%     it handles that process's `gen` call (the caller's `From` is on its stack), or it is
%%     a task the process started (`'$callers'`);
%%   * which modules a step may instrument on the way: project code always, a dependency
%%     only when the IDE opted its package in (OTP's own modules never; ADR 0523).
%%
%% OTP only (ADR 0526). Only called on OTP 29+ with `+D` (iridis_dbg:available/0).
-module(iridis_dbg_step).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([stack/2, depth/1, depth_of/1, frames/1, top_entry/2, var_value/3, fun_target/1,
         server_module/2, works_for/2, allowed/3, policy/1, project/2]).

%% Slot values copied with the stack when a step is prepared (funs and pids fit).
-define(WORDS, 64).
%% A larger fun is read again up to this size.
-define(PEEK_WORDS, 65536).
%% Words per slot when another process's stack is searched for the caller's `From`.
-define(FROM_WORDS, 32).

%% ---------------------------------------------------------------------------------------
%% Stacks

%% The stack of a paused process, slot values up to `Words` (`?WORDS` when `default`).
-spec stack(pid(), non_neg_integer() | default) -> {ok, list()} | error.
stack(Pid, default) ->
    stack(Pid, ?WORDS);
stack(Pid, Words) ->
    suspended(Pid, fun() -> erl_debugger:stack_frames(Pid, Words) end).

suspended(Pid, Read) ->
    case ?TRY(erlang:suspend_process(Pid)) of
        true ->
            try Read() of
                L when is_list(L) -> {ok, L};
                _ -> error
            catch
                _:_ -> error
            after
                ?TRY(erlang:resume_process(Pid))
            end;
        _ ->
            error
    end.

%% The depth of the code at a breakpoint: the `<breakpoint>` frame's number (frames are
%% numbered from the bottom of the stack).
-spec depth(list()) -> non_neg_integer().
depth(Stack) ->
    case [No || {No, '<breakpoint>', _} <- Stack] of
        [N | _] -> N;
        [] -> length(Stack)
    end.

%% A paused process's depth (one stack walk without values).
-spec depth_of(pid()) -> non_neg_integer() | error.
depth_of(Pid) ->
    case stack(Pid, 0) of
        {ok, S} -> depth(S);
        error -> error
    end.

%% {Depth, BpNo, XRegs, UserFrames}: frames below `<breakpoint>`, top first, as
%% {FrameNo, MFA, Line, Slots}; the X registers saved at the breakpoint belong to the top.
-spec frames(list()) -> {non_neg_integer(), non_neg_integer() | none, list() | none, list()}.
frames(Stack) ->
    {BpNo, X, Below} =
        case lists:splitwith(fun({_, Fn, _}) -> Fn =/= '<breakpoint>' end, Stack) of
            {_, [{No, '<breakpoint>', #{slots := Xs}} | B]} -> {No, Xs, B};
            {B, []} -> {none, none, B}
        end,
    User = [{No, MFA, maps:get(line, Fn, undefined), maps:get(slots, I, [])}
            || {No, #{function := {_, _, _} = MFA} = Fn, I} <- Below],
    {depth(Stack), BpNo, X, User}.

%% The debug entry (`#{vars, calls, frame_size}`) of the top frame, from the module's table.
-spec top_entry({non_neg_integer(), non_neg_integer() | none, list() | none, list()}, map()) ->
          {ok, map()} | none.
top_entry({_, _, X, [{_, MFA, Line, Slots} | _]}, Table) when is_integer(Line) ->
    Ys = [S || S <- Slots, not is_catch(S)],
    Fit = {case Ys of
               [] when X =/= none -> none;
               _ -> length(Ys)
           end,
           case X of
               none -> 0;
               _ -> length(X)
           end},
    case iridis_dbg_table:lookup(Table, MFA, Line, Fit) of
        {E, _Exact} -> {ok, E};
        none -> none
    end;
top_entry(_, _) ->
    none.

is_catch({'catch', _}) -> true;
is_catch(_) -> false.

%% The value of a top-frame variable's source (`{x, N}`, `{y, N}`, `{value, V}`).
-spec var_value(pid(), {non_neg_integer(), non_neg_integer() | none, list() | none, list()},
                term()) -> {ok, term()} | error.
var_value(_Pid, _Frames, {value, V}) ->
    {ok, V};
var_value(Pid, {_, BpNo, X, _}, {x, N}) when is_list(X), N < length(X) ->
    slot_value(Pid, BpNo, N, lists:nth(N + 1, X));
var_value(Pid, {_, _, _, [{No, _, _, Slots} | _]}, {y, N}) when N < length(Slots) ->
    slot_value(Pid, No, N, lists:nth(N + 1, Slots));
var_value(_, _, _) ->
    error.

slot_value(_Pid, _No, _N, {value, V}) ->
    {ok, V};
slot_value(Pid, No, N, {too_large, Words}) when is_integer(No), Words =< ?PEEK_WORDS ->
    case suspended(Pid, fun() ->
                                case erl_debugger:peek_stack_frame_slot(Pid, No, N, ?PEEK_WORDS + 1) of
                                    {value, V} -> [V];
                                    _ -> none
                                end
                        end) of
        {ok, [V]} -> {ok, V};
        _ -> error
    end;
slot_value(_, _, _, _) ->
    error.

%% What calling a fun value runs: {M, F, A} for `&Mod.f/1`, {M, Name, any} for a fun
%% lifted out of M (its lines are those of the function named Name, whatever its arity
%% with the captured variables).
-spec fun_target(term()) -> {module(), atom(), arity() | any} | none.
fun_target(F) when is_function(F) ->
    case ?TRY(erlang:fun_info(F, type)) of
        {type, external} ->
            {module, M} = erlang:fun_info(F, module),
            {name, N} = erlang:fun_info(F, name),
            {arity, A} = erlang:fun_info(F, arity),
            {M, N, A};
        {type, local} ->
            {module, M} = erlang:fun_info(F, module),
            {name, N} = erlang:fun_info(F, name),
            {M, N, any};
        _ ->
            none
    end;
fun_target(_) ->
    none.

%% The callback module of the GenServer a `GenServer.call` reaches: `Server` is a pid or a
%% registered name (`{global, _}` and `{via, _, _}` are not followed). Never calls the
%% server: proc_lib's `'$initial_call'` names its module.
-spec server_module(term(), node()) -> {ok, pid(), module()} | none.
server_module(Name, Node) when is_atom(Name) ->
    case erlang:whereis(Name) of
        Pid when is_pid(Pid) -> server_module(Pid, Node);
        _ -> none
    end;
server_module(Pid, Node) when is_pid(Pid), node(Pid) =:= Node ->
    case ?TRY(erlang:process_info(Pid, {dictionary, '$initial_call'})) of
        {{dictionary, '$initial_call'}, {M, init, 1}} when is_atom(M) -> {ok, Pid, M};
        _ -> none
    end;
server_module(_, _) ->
    none.

%% Does P (paused at a breakpoint) work for From? It handles From's `gen` call (a
%% GenServer, an Agent: the caller's `{From, Tag}` is held in a `gen_server` frame), or it
%% is a task From started (`'$callers'`).
-spec works_for(pid(), pid()) -> boolean().
works_for(P, From) ->
    callers(P, From) orelse from_on_stack(P, From).

callers(P, From) ->
    case ?TRY(erlang:process_info(P, {dictionary, '$callers'})) of
        {{dictionary, '$callers'}, Cs} when is_list(Cs) -> lists:member(From, Cs);
        _ -> false
    end.

from_on_stack(P, From) ->
    case stack(P, ?FROM_WORDS) of
        {ok, Stack} ->
            lists:any(fun({_, _, #{slots := Slots}}) ->
                              lists:any(fun({value, {F, _}}) -> F =:= From;
                                           (_) -> false
                                        end, Slots);
                         (_) -> false
                      end, Stack);
        error ->
            false
    end.

%% ---------------------------------------------------------------------------------------
%% Which code a step may instrument on the way

%% Policy from the IDE (STEP_OPTIONS): `project_root` (binary; default the VM's working
%% directory) and `packages` (dependency application names, as binaries, opted in).
-spec policy(map()) -> map().
policy(Opts) ->
    Root = case maps:get(project_root, Opts, undefined) of
               B when is_binary(B), byte_size(B) > 0 -> B;
               _ -> undefined
           end,
    Packages = [P || P <- maps:get(packages, Opts, []), is_binary(P)],
    Linger = case maps:get(linger_ms, Opts, undefined) of
                 N when is_integer(N), N >= 0, N =< 600000 -> N;
                 _ -> 30000
             end,
    #{root => Root, packages => Packages, linger_ms => Linger}.

%% May a step instrument M? Already instrumented: yes. Otherwise M must be instrumentable
%% (not OTP's, not the debugger's; ADR 0523) and be project code (compiled from a source
%% under the project root, not under its `deps/` or `_build/`) or belong to an opted-in
%% package.
-spec allowed(module(), map(), map()) -> boolean().
allowed(M, _Policy, Mods) when is_map_key(M, Mods) ->
    true;
allowed(M, Policy, _Mods) ->
    case iridis_dbg_compile:module_file(M) of
        {ok, _} -> project(M, Policy) orelse opted_in(M, Policy);
        _ -> false
    end.

project(M, Policy) ->
    Root = case maps:get(root, Policy, undefined) of
               undefined ->
                   case file:get_cwd() of
                       {ok, Cwd} -> Cwd;
                       _ -> undefined
                   end;
               R -> R
           end,
    case {Root, source(M)} of
        {undefined, _} -> false;
        {_, undefined} -> false;
        {_, Src} ->
            RootParts = parts(Root),
            SrcParts = parts(Src),
            lists:prefix(RootParts, SrcParts)
                andalso not lists:prefix(RootParts ++ [<<"deps">>], SrcParts)
                andalso not lists:prefix(RootParts ++ [<<"_build">>], SrcParts)
    end.

opted_in(M, #{packages := [_ | _] = Packages}) ->
    case ?TRY(application:get_application(M)) of
        {ok, App} -> lists:member(atom_to_binary(App, utf8), Packages);
        _ -> false
    end;
opted_in(_, _) ->
    false.

source(M) ->
    case ?TRY(M:module_info(compile)) of
        CI when is_list(CI) ->
            case proplists:get_value(source, CI) of
                P when is_list(P) -> P;
                _ -> undefined
            end;
        _ ->
            undefined
    end.

%% Path components as binaries; case-insensitive on Windows.
parts(Path) ->
    Ps = [unicode:characters_to_binary(P) || P <- filename:split(Path)],
    case os:type() of
        {win32, _} -> [string:lowercase(P) || P <- Ps];
        _ -> Ps
    end.
