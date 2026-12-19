%% DBG-01 spike: a non-stop BEAM debugger agent on OTP 28+ `erl_debugger`.
%%
%% NOT production code (ADR 0490-0494). It answers the spike's questions:
%%   * instrument on demand: a module gets `beam_debug_info` only when a breakpoint is set
%%     in it, by recompiling its own debug_info chunk (Elixir `elixir_v1` or Erlang
%%     abstract code) and hot-loading the result; nothing else on the node is touched;
%%   * non-stop: only the process that hits a breakpoint pauses; the agent filters
%%     breakpoints by process and resumes every other hit at once;
%%   * stepping as process-scoped temporary breakpoints plus a stack-depth check;
%%   * Elixir names for the BEAM's `_name@N` variables (latest version wins).
%%
%% Loaded with `-pa <dir>` and started with `-s iridis_dbg start` (the helper's ERL_AFLAGS
%% route, ADR 0105) in an emulator started with `+D`. Listens on 127.0.0.1:IRIDIS_DBG_PORT
%% (no token: spike only) and speaks `{packet,4}` frames of ETF:
%%   client -> agent  {Ref, Command}
%%   agent  -> client {reply, Ref, Result} | {event, Event}
-module(iridis_dbg).

-export([start/0, start/1]).
-export([instrument/1, instrument/2, frames/1, elixir_vars/1, elixir_name/1]).

-define(MAX_TERM, 4096).
-define(IS_ENTRY(C), element(1, C) =:= clause andalso
                     element(4, C) =:= [[{call, element(2, C),
                                          {remote, element(2, C), {atom, element(2, C), fake},
                                           {atom, element(2, C), is_beam_bif_info}}, []}]]).

-record(st, {
    session,
    sock = undefined,
    %% user breakpoints: {M, L} => #{pid => any | pid()}
    bps = #{},
    %% active steps: Pid => #{kind, depth, lines, targets}
    steps = #{},
    %% {M, L} => number of steps that need the line enabled
    step_lines = #{},
    %% Pid => #{resume, mfa, line, reason}
    paused = #{},
    %% M => #{Line => DebugInfo}
    dbg = #{},
    %% hits resumed at once because they were not ours (filtered)
    filtered = 0
}).

%% ---------------------------------------------------------------------------------------
%% Start

start() ->
    Port = list_to_integer(os:getenv("IRIDIS_DBG_PORT", "4711")),
    case start(Port) of
        ok -> ok;
        Err -> io:format(standard_error, "iridis_dbg: not started: ~p~n", [Err])
    end.

start(Port) ->
    Parent = self(),
    Ref = make_ref(),
    _ = spawn(fun() -> init(Port, Parent, Ref) end),
    receive
        {Ref, Res} -> Res
    after 5000 -> {error, timeout}
    end.

init(Port, Parent, Ref) ->
    case erl_debugger:supported() of
        false ->
            Parent ! {Ref, {error, not_started_with_plus_D}};
        true ->
            {ok, Session} = erl_debugger:register(self()),
            true = register(iridis_dbg, self()),
            {ok, L} = gen_tcp:listen(Port, [binary, {packet, 4}, {active, false},
                                            {ip, {127, 0, 0, 1}}, {reuseaddr, true},
                                            {nodelay, true}]),
            Me = self(),
            _ = spawn_link(fun() -> accept(L, Me) end),
            Parent ! {Ref, ok},
            loop(#st{session = Session})
    end.

accept(L, Agent) ->
    {ok, S} = gen_tcp:accept(L),
    ok = gen_tcp:controlling_process(S, Agent),
    Agent ! {client, S},
    accept(L, Agent).

%% ---------------------------------------------------------------------------------------
%% Agent loop

loop(#st{session = Session} = St0) ->
    receive
        {debugger_event, Session, {breakpoint, Pid, MFA, Line, Resume}} ->
            T = os:system_time(nanosecond),
            loop(on_hit(Pid, MFA, Line, Resume, T, St0));
        {client, S} ->
            ok = inet:setopts(S, [{active, true}]),
            loop(St0#st{sock = S});
        {tcp, S, Bin} ->
            {Ref, Cmd} = binary_to_term(Bin),
            {Reply, St} = try command(Cmd, St0)
                          catch C:E:Stk -> {{error, {C, E, Stk}}, St0}
                          end,
            ok = gen_tcp:send(S, term_to_binary({reply, Ref, Reply})),
            loop(St);
        {tcp_closed, _} ->
            loop(St0#st{sock = undefined});
        {'DOWN', _, process, Pid, _} ->
            loop(forget(Pid, St0));
        _Other ->
            loop(St0)
    end.

%% A process hit an enabled line. Decide: ours (pause and tell the client) or not (resume).
on_hit(Pid, {M, _, _} = MFA, Line, Resume, T, St0) ->
    case step_match(Pid, M, Line, St0) of
        {stop, St1} ->
            pause(Pid, MFA, Line, Resume, step, T, St1);
        continue ->
            Resume(),
            St0;
        no_step ->
            case maps:find({M, Line}, St0#st.bps) of
                {ok, #{pid := P}} when P =:= any; P =:= Pid ->
                    pause(Pid, MFA, Line, Resume, breakpoint, T, St0);
                _ ->
                    Resume(),
                    St0#st{filtered = St0#st.filtered + 1}
            end
    end.

pause(Pid, MFA, Line, Resume, Reason, T, St0) ->
    _ = erlang:monitor(process, Pid),
    {Frames, St1} = frames(Pid, St0),
    Ev = #{pid => Pid, mfa => MFA, line => Line, reason => Reason,
           t_hit => T, t_sent => os:system_time(nanosecond), frames => Frames},
    send_event({stopped, Ev}, St1),
    St1#st{paused = maps:put(Pid, #{resume => Resume, mfa => MFA, line => Line,
                                    reason => Reason}, St1#st.paused)}.

send_event(_Ev, #st{sock = undefined}) -> ok;
send_event(Ev, #st{sock = S}) -> gen_tcp:send(S, term_to_binary({event, Ev})).

%% ---------------------------------------------------------------------------------------
%% Commands

command({break, M, Line}, St) -> command({break, M, Line, any}, St);
command({break, M, Line, PidFilter}, St0) ->
    {Instr, St1} = ensure_instrumented(M, St0),
    case erl_debugger:breakpoint(M, Line, true) of
        ok ->
            {{ok, Instr}, St1#st{bps = maps:put({M, Line}, #{pid => PidFilter}, St1#st.bps)}};
        Err ->
            {Err, St1}
    end;
command({clear, M, Line}, St0) ->
    St = St0#st{bps = maps:remove({M, Line}, St0#st.bps)},
    sync_line(M, Line, St),
    {ok, St};
command({continue, Pid}, St) ->
    resume(Pid, St);
command({step, Kind, Pid}, St0) ->
    case maps:find(Pid, St0#st.paused) of
        error -> {{error, not_paused}, St0};
        {ok, _} ->
            {Res, St1} = prepare_step(Kind, Pid, St0),
            {_, St2} = resume(Pid, St1),
            {Res, St2}
    end;
command({frames, Pid}, St0) ->
    {F, St} = frames(Pid, St0),
    {F, St};
command({mailbox, Pid}, St) ->
    {erlang:process_info(Pid, [message_queue_len, messages]), St};
command({waiting_callers, Pid}, St) ->
    {waiting_callers(Pid), St};
command(paused, St) ->
    {maps:map(fun(_, V) -> maps:remove(resume, V) end, St#st.paused), St};
command({instrument_app, App}, St0) ->
    {ok, Mods} = application:get_key(App, modules),
    {Rs, St} = lists:mapfoldl(fun(M, S) ->
                                      {R, S1} = ensure_instrumented(M, S),
                                      {{M, R}, S1}
                              end, St0, Mods),
    {Rs, St};
command({restore, M}, St) ->
    {restore(M), St#st{dbg = maps:remove(M, St#st.dbg)}};
command({whereis, Name}, St) ->
    {whereis(Name), St};
command(stats, St) ->
    {#{filtered => St#st.filtered, bps => St#st.bps,
       step_lines => St#st.step_lines}, St};
command({instrument, M}, St) ->
    ensure_instrumented(M, St);
command(Other, St) ->
    {{error, {unknown, Other}}, St}.

resume(Pid, St) ->
    case maps:take(Pid, St#st.paused) of
        {#{resume := R}, Paused} ->
            R(),
            {ok, St#st{paused = Paused}};
        error ->
            {{error, not_paused}, St}
    end.

forget(Pid, St0) ->
    St1 = St0#st{paused = maps:remove(Pid, St0#st.paused)},
    drop_step(Pid, St1).

%% ---------------------------------------------------------------------------------------
%% Instrumenting on demand

%% A module is debuggable when erl_debugger reports breakable lines for it.
ensure_instrumented(M, St) ->
    case code:ensure_loaded(M) of
        {module, M} ->
            case has_lines(M) of
                true -> {#{recompiled => false}, St};
                false ->
                    R = instrument(M),
                    {R, St#st{dbg = maps:remove(M, St#st.dbg)}}
            end;
        Err ->
            {Err, St}
    end.

has_lines(M) ->
    case erl_debugger:breakpoints(M) of
        {ok, ByFun} -> lists:any(fun(Ls) -> map_size(Ls) > 0 end, maps:values(ByFun));
        _ -> false
    end.

%% Recompile M from its own debug_info chunk with beam_debug_info and hot-load it.
instrument(M) -> instrument(M, [beam_debug_stack]).

%% Opts: extra compiler options, e.g. [beam_debug_stack] (keep dead variables readable).
instrument(M, Opts) ->
    T0 = erlang:monotonic_time(microsecond),
    File = code:which(M),
    {ok, {M, [{debug_info, {debug_info_v1, Backend, Data}}]}} =
        beam_lib:chunks(File, [debug_info]),
    {ok, Forms} = Backend:debug_info(erlang_v1, M, Data, []),
    T1 = erlang:monotonic_time(microsecond),
    {ok, M, Bin, _Warnings} =
        case Backend of
            %% Elixir: the v3_core route Elixir itself takes, plus breakable one-line funs
            elixir_erl -> debug_compile(Forms, [no_auto_import | Opts]);
            %% Erlang source (records, imports): the compiler's normal pipeline
            _ -> compile:forms(Forms, [beam_debug_info, binary, return,
                                       no_spawn_compiler_process | Opts])
        end,
    T2 = erlang:monotonic_time(microsecond),
    %% Old code still running in a process would make load_binary fail; never kill it.
    _ = code:soft_purge(M),
    {module, M} = code:load_binary(M, File, Bin),
    put({loaded_bin, M}, Bin),
    T3 = erlang:monotonic_time(microsecond),
    #{recompiled => true, chunk_us => T1 - T0, compile_us => T2 - T1, load_us => T3 - T2,
      beam_bytes => byte_size(Bin)}.

%% The compiler's own beam_debug_info pass (sys_coverage) puts one `debug_line` per source
%% line per function, and a fun inherits the enclosing function's lines: a one-line `fn`
%% or capture (`&Map.get(&1, id)`) runs in another process with no breakable line. So: run
%% that pass ourselves, add a `debug_line` at the start of every fun clause body that has
%% none, then go through Core Erlang (`v3_core`, as Elixir itself does) and compile
%% `from_core`, so the compiler does not run the pass a second time.
debug_compile(Forms0, Extra) ->
    {ok, Forms1} = sys_coverage:beam_debug_info(Forms0),
    put(dbg_idx, max_index(Forms1, 0)),
    Forms2 = [fun_lines_walk(F) || F <- Forms1],
    Opts = [beam_debug_info, binary, return, no_spawn_compiler_process | Extra],
    {ok, Core, _} = v3_core:module(Forms2, Opts),
    compile:forms(Core, [from_core, no_core_prepare | Opts]).

max_index({debug_line, _, I}, M) -> max(I, M);
max_index(T, M) when is_tuple(T) -> max_index(tuple_to_list(T), M);
max_index([H | T], M) -> max_index(T, max_index(H, M));
max_index(_, M) -> M.

%% Only funs the pass instrumented (they start with its fake entry clause): v3_core takes
%% a first clause whose body starts with `debug_line` to be that entry clause.
fun_lines_walk({'fun', A, {clauses, [Entry | Cs]}}) when ?IS_ENTRY(Entry) ->
    {'fun', A, {clauses, [Entry | [fun_clause(C) || C <- Cs]]}};
fun_lines_walk({named_fun, A, N, [Entry | Cs]}) when ?IS_ENTRY(Entry) ->
    {named_fun, A, N, [Entry | [fun_clause(C) || C <- Cs]]};
fun_lines_walk(T) when is_tuple(T) -> list_to_tuple(fun_lines_walk(tuple_to_list(T)));
fun_lines_walk(L) when is_list(L) -> [fun_lines_walk(E) || E <- L];
fun_lines_walk(X) -> X.

fun_clause({clause, A, Ps, Gs, [{debug_line, _, _} | _] = B}) ->
    {clause, A, Ps, Gs, fun_lines_walk(B)};
fun_clause({clause, A, Ps, Gs, [E | _] = B}) ->
    I = get(dbg_idx) + 1,
    put(dbg_idx, I),
    {clause, A, Ps, Gs, [{debug_line, erl_anno:line(element(2, E)), I} | fun_lines_walk(B)]}.

%% code:get_debug_info/1 lists `line` debug entries in code order without saying which
%% function each belongs to, and one line can hold several (a function and its one-line
%% fun). The disassembly lists each function's debug_line instructions with the same
%% index order, so zipping the two gives {Function, Arity, Line} -> entry.
debug_table(M) ->
    Info = try code:get_debug_info(M) catch _:_ -> none end,
    %% the loaded code differs from the file when we recompiled it: use what we loaded
    Code = case get({loaded_bin, M}) of
               undefined -> code:which(M);
               Bin -> Bin
           end,
    case is_list(Info) of
        false -> #{};
        true -> debug_table(Info, Code)
    end.

debug_table(Info, Code) ->
    {beam_file, _, _, _, _, Funs} = beam_disasm:file(Code),
    Owners = lists:keysort(1, [{Idx, {F, A}} || {function, F, A, _, Is} <- Funs,
                                                {debug_line, {atom, line}, _, Idx, _} <- Is]),
    case length(Owners) =:= length(Info) of
        true ->
            maps:from_list([{{F, A, Ln}, I} || {{_, {F, A}}, {Ln, I}} <- lists:zip(Owners, Info)]);
        false ->
            maps:from_list([{{any, any, Ln}, I} || {Ln, I} <- lists:reverse(Info)])
    end.

%% Back to the code on disk (no breakpoints left in M): zero cost again.
restore(M) ->
    T0 = erlang:monotonic_time(microsecond),
    case code:soft_purge(M) of
        false ->
            %% never kill: report it and let the IDE retry when those processes move on
            {error, {old_code_in_use, [P || P <- erlang:processes(),
                                            erlang:check_process_code(P, M) =:= true]}};
        true ->
            erase({loaded_bin, M}),
            {module, M} = code:load_file(M),
            #{restore_us => erlang:monotonic_time(microsecond) - T0}
    end.

%% ---------------------------------------------------------------------------------------
%% Stepping: temporary breakpoints scoped to one process, plus a stack-depth check.

prepare_step(Kind, Pid, St0) ->
    {Raw, _} = raw_frames(Pid),
    User = user_frames(Raw),
    Depth = length(User),
    Funs = [MFA || {_, #{function := MFA}, _} <- User],
    {Here, Callers} = case Funs of
                          [H | Cs] -> {[H], Cs};
                          [] -> {[], []}
                      end,
    Targets = case Kind of
                  into -> call_targets(User, St0);
                  _ -> []
              end,
    LineFuns = case Kind of
                   over -> Here ++ Callers;
                   into -> Here ++ Callers ++ Targets;
                   out -> Callers
               end,
    Lines = lists:usort([{M, L} || {M, F, A} <- LineFuns, L <- fun_lines(M, F, A)]),
    TargetLines = lists:usort([{M, L} || {M, F, A} <- Targets, L <- fun_lines(M, F, A)]),
    St1 = St0#st{steps = maps:put(Pid, #{kind => Kind, depth => Depth,
                                         lines => sets:from_list(Lines),
                                         target_lines => sets:from_list(TargetLines)},
                                  St0#st.steps)},
    St2 = lists:foldl(fun({M, L}, S) -> enable_step_line(M, L, S) end, St1, Lines),
    {{ok, #{depth => Depth, lines => length(Lines), targets => Targets}}, St2}.

%% Step into: the calls the debug info lists for the current line, instrumented if needed.
call_targets([{_, #{function := {M, _, _} = Here, line := Line}, _} | _], St) ->
    Calls = case dbg_line(Here, Line, St) of
                {ok, #{calls := Cs}, _} -> Cs;
                _ -> []
            end,
    lists:usort(lists:filtermap(
        fun({Mod, F, A}) when is_atom(Mod), is_atom(F) -> target(Mod, F, A);
           ({F, A}) when is_atom(F) -> target(M, F, A);
           (_) -> false
        end, Calls));
call_targets(_, _) -> [].

target(M, F, A) ->
    %% Only project code is instrumented on step-in (spike: anything under the cwd).
    case code:which(M) of
        File when is_list(File) ->
            {ok, Cwd} = file:get_cwd(),
            case lists:prefix(Cwd, File) of
                true ->
                    _ = has_lines(M) orelse is_map(catch instrument(M)),
                    {true, {M, F, A}};
                false -> false
            end;
        _ -> false
    end.

fun_lines(M, F, A) ->
    case erl_debugger:breakpoints(M, F, A) of
        {ok, Ls} -> maps:keys(Ls);
        _ -> []
    end.

enable_step_line(M, L, St) ->
    N = maps:get({M, L}, St#st.step_lines, 0),
    _ = N =:= 0 andalso erl_debugger:breakpoint(M, L, true),
    St#st{step_lines = maps:put({M, L}, N + 1, St#st.step_lines)}.

drop_step(Pid, St0) ->
    case maps:take(Pid, St0#st.steps) of
        error -> St0;
        {#{lines := Lines}, Steps} ->
            St1 = St0#st{steps = Steps},
            lists:foldl(
              fun({M, L}, S) ->
                      N = maps:get({M, L}, S#st.step_lines) - 1,
                      SL = case N of
                               0 -> maps:remove({M, L}, S#st.step_lines);
                               _ -> maps:put({M, L}, N, S#st.step_lines)
                           end,
                      S1 = S#st{step_lines = SL},
                      sync_line(M, L, S1),
                      S1
              end, St1, sets:to_list(Lines))
    end.

%% A line stays enabled while a user breakpoint or a step needs it.
sync_line(M, L, St) ->
    Want = maps:is_key({M, L}, St#st.bps) orelse maps:is_key({M, L}, St#st.step_lines),
    _ = erl_debugger:breakpoint(M, L, Want),
    ok.

step_match(Pid, M, Line, St0) ->
    case maps:find(Pid, St0#st.steps) of
        error -> no_step;
        {ok, #{kind := Kind, depth := D0, lines := Lines, target_lines := TL}} ->
            case sets:is_element({M, Line}, Lines) of
                false ->
                    no_step;
                true ->
                    {Raw, _} = raw_frames(Pid),
                    D = length(user_frames(Raw)),
                    Stop = case Kind of
                               over -> D =< D0;
                               out -> D < D0;
                               into -> D =< D0 orelse sets:is_element({M, Line}, TL)
                           end,
                    case Stop of
                        true -> {stop, drop_step(Pid, St0)};
                        %% deeper (recursion, a call): not where the step ends
                        false -> continue
                    end
            end
    end.

%% ---------------------------------------------------------------------------------------
%% Frames and variables

raw_frames(Pid) ->
    true = erlang:suspend_process(Pid),
    try {erl_debugger:stack_frames(Pid, ?MAX_TERM), ok}
    after true = erlang:resume_process(Pid)
    end.

%% Frames below the VM's own breakpoint frames, top first; the X registers saved in the
%% `<breakpoint>` frame belong to the top user frame.
user_frames(Raw) when is_list(Raw) ->
    {_, User} = split_bp(Raw),
    [F || {_, #{function := _}, _} = F <- User];
user_frames(_) -> [].

split_bp(Raw) ->
    case lists:splitwith(fun({_, Fun, _}) -> Fun =/= '<breakpoint>' end, Raw) of
        {_, [{_, '<breakpoint>', #{slots := X}} | User]} -> {X, User};
        {User, []} -> {[], User}
    end.

frames(Pid) ->
    {F, _} = frames(Pid, #st{}),
    F.

frames(Pid, St0) ->
    case raw_frames(Pid) of
        {running, _} -> {running, St0};
        {Raw, _} ->
            {XRegs, User0} = split_bp(Raw),
            User = [F || {_, #{function := _}, _} = F <- User0],
            {Out, St, _} = lists:foldl(
                fun({No, #{function := {M, _, _} = MFA, line := L}, #{slots := Y}}, {Acc, S0, Top}) ->
                        X = case Top of true -> XRegs; false -> [] end,
                        {Vars, S1} = frame_vars(MFA, L, X, Y, S0),
                        {[#{frame => No, mfa => MFA, line => L, file => source(M),
                            vars => Vars} | Acc], S1, false}
                end, {[], St0, true}, User),
            {lists:reverse(Out), St}
    end.

frame_vars(MFA, L, X, Y, St0) ->
    case dbg_line(MFA, L, St0) of
        {ok, #{vars := Vars}, St} ->
            Raw = [{Name, slot(Src, X, Y)} || {Name, Src} <- Vars],
            {elixir_vars(Raw), St};
        {error, St} ->
            {[], St}
    end.

slot({x, N}, X, _) -> nth(N, X);
slot({y, N}, _, Y) -> nth(N, Y);
slot({value, V}, _, _) -> {value, V}.

nth(N, L) when N < length(L) -> lists:nth(N + 1, L);
nth(_, _) -> unavailable.

dbg_line({M, F, A}, L, St) ->
    Map = case maps:find(M, St#st.dbg) of
              {ok, Mp} -> Mp;
              error -> debug_table(M)
          end,
    St1 = St#st{dbg = maps:put(M, Map, St#st.dbg)},
    case maps:find({F, A, L}, Map) of
        {ok, I} -> {ok, I, St1};
        error ->
            case maps:find({any, any, L}, Map) of
                {ok, I} -> {ok, I, St1};
                error -> {error, St1}
            end
    end.

%% `_conn@1` -> conn; `__ignored@1` -> _ignored; `_2` (compiler temporary) hidden;
%% rebinding `_id@1`, `_id@2` -> `id` is the highest version, older ones are listed as
%% shadowed. Erlang variables (`Name`) are kept as they are.
elixir_vars(Raw) ->
    Named = [{elixir_name(N), V} || {N, V} <- Raw],
    Visible = [{Name, Vsn, V} || {{Name, Vsn}, V} <- Named, Name =/= hidden],
    Latest = lists:foldl(fun({Name, Vsn, V}, Acc) ->
                                 case maps:find(Name, Acc) of
                                     {ok, {Old, _, _}} when Old >= Vsn -> Acc;
                                     {ok, {_, _, Sh}} -> maps:put(Name, {Vsn, V, Sh + 1}, Acc);
                                     error -> maps:put(Name, {Vsn, V, 0}, Acc)
                                 end
                         end, #{}, Visible),
    lists:sort([#{name => Name, value => render(V), version => Vsn, shadowed => Sh}
                || Name := {Vsn, V, Sh} <- Latest]).

elixir_name(<<"_", Rest/binary>>) ->
    case binary:split(Rest, <<"@">>) of
        [Name, Vsn] -> {Name, binary_to_integer(Vsn)};
        [_] -> {hidden, 0}
    end;
elixir_name(Erlang) -> {Erlang, 0}.

render({value, V}) ->
    case erlang:function_exported('Elixir.Kernel', inspect, 2) of
        true -> 'Elixir.Kernel':inspect(V, [{limit, 20}, {printable_limit, 120}]);
        false -> iolist_to_binary(io_lib:format("~0tP", [V, 20]))
    end;
render({too_large, Size}) -> iolist_to_binary(io_lib:format("<~b words, fetch lazily>", [Size]));
render({'catch', _}) -> <<"<catch>">>;
render(unavailable) -> <<"<not available in this frame>">>.

%% From the .beam on disk: a module recompiled from its debug_info chunk has no source.
source(M) ->
    case get({source, M}) of
        undefined ->
            Src = read_source(M),
            put({source, M}, Src),
            Src;
        Src -> Src
    end.

read_source(M) ->
    case code:which(M) of
        File when is_list(File) ->
            case beam_lib:chunks(File, [compile_info]) of
                {ok, {M, [{compile_info, I}]}} -> proplists:get_value(source, I);
                _ -> undefined
            end;
        _ -> undefined
    end.

%% ---------------------------------------------------------------------------------------
%% BEAM-only: who is blocked in a call to a paused process (they will time out).

waiting_callers(Paused) ->
    lists:filtermap(
      fun(P) ->
              case erlang:process_info(P, [current_function, monitors]) of
                  [{current_function, {gen, do_call, 4}}, {monitors, Ms}] ->
                      case lists:member({process, Paused}, Ms) of
                          true -> {true, P};
                          false -> false
                      end;
                  _ -> false
              end
      end, erlang:processes()).
