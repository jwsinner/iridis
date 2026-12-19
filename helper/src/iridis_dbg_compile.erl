%% On-demand instrumentation (DBG-02, ADR 0492, ADR 0523).
%%
%% A module gets `beam_debug_info` only while it holds a breakpoint: it is recompiled from
%% its own debug_info chunk and hot-loaded, and the exact `.beam` it came from is loaded back
%% when its last breakpoint goes. Nothing else on the node is touched.
%%
%%   * Elixir modules (`elixir_erl` backend): the compiler's `sys_coverage:beam_debug_info/1`
%%     pass, plus a `debug_line` at the start of every fun clause body the pass left without
%%     one (one-line `fn`s and captures become breakable), then `v3_core` and `from_core`,
%%     the route Elixir itself takes, so the pass does not run twice.
%%   * Erlang-source modules (records, imports): `compile:forms/2` with `beam_debug_info`.
%%   * Loading uses `code:soft_purge/1` only. If old code of the module is still running in
%%     some process, the operation is `{pending, Pids}` and is retried later; a process is
%%     never killed (`code:purge/1` is never called).
%%   * The loaded code must be the code on disk (MD5): instrumenting a stale `.beam` would
%%     silently load different code than the one running.
%%   * A module without a `.beam` (an ExUnit test module compiled from `.exs` in a debug
%%     test run, DBG-08) is instrumented from the bytecode the compiler tracer captured
%%     (iridis_dbg_capture), under the same MD5 rule, and those bytes are loaded back on
%%     restore.
%%
%% Refused: OTP's own modules (the agent and the helper run them, and a breakpoint there could
%% deadlock the debugger), the helper's modules, preloaded and cover-compiled modules.
%% Only called on OTP 29+ (iridis_dbg:available/0).
-module(iridis_dbg_compile).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([instrument/2, restore/1, is_current/1, old_code_pids/1, module_file/1]).

-define(IS_ENTRY(C), element(1, C) =:= clause andalso
                     element(4, C) =:= [[{call, element(2, C),
                                          {remote, element(2, C), {atom, element(2, C), fake},
                                           {atom, element(2, C), is_beam_bif_info}}, []}]]).
%% Pids listed for a pending load.
-define(MAX_PIDS, 16).

%% The record of an instrumented module, kept by the agent.
%%   module      the module
%%   file        the .beam path (code:which/1); "" for captured bytecode
%%   disk_bin    its bytes (or the captured bytecode), loaded back on restore
%%   disk_md5    module MD5 of the disk code (equal to the loaded code's when instrumented)
%%   bin, md5    the instrumented binary and its module MD5
%%   source      the source path from the disk beam's compile_info
%%   analysis    iridis_dbg_table:analyse/1 of the forms
%%   backend     elixir_erl | erl_abstract_code | ...
%%   us          #{chunk, compile, load} microseconds

-spec module_file(module()) -> {ok, file:filename()} | {error, atom()}.
module_file(M) ->
    case code:ensure_loaded(M) of
        {module, M} ->
            case code:which(M) of
                File when is_list(File), File =/= "" -> allowed(M, File);
                preloaded -> {error, preloaded};
                cover_compiled -> {error, cover_compiled};
                _ -> {error, no_beam_file}
            end;
        _ ->
            {error, not_loaded}
    end.

allowed(M, File) ->
    Root = code:root_dir(),
    case lists:prefix("iridis_", atom_to_list(M)) of
        true -> {error, debugger_module};
        false ->
            case lists:prefix(filename:join(Root, "lib") ++ "/", File)
                 orelse lists:prefix(filename:join(Root, "erts"), File) of
                true -> {error, otp_module};
                false -> {ok, File}
            end
    end.

%% Opts: extra compiler options (`beam_debug_stack` by default, so dead variables stay
%% readable; the cost stays in this module and ends with its last breakpoint).
-spec instrument(module(), [atom()]) ->
          {ok, map()} | {pending, [pid()]} | {error, atom()}.
instrument(M, Opts) ->
    T0 = erlang:monotonic_time(microsecond),
    case module_code(M) of
        {ok, File, Code} ->
            case read(M, Code) of
                {ok, DiskBin, DiskMd5, Backend, Data, Source} ->
                    T1 = erlang:monotonic_time(microsecond),
                    case recompile(M, Backend, Data, source_opt(Source) ++ Opts) of
                        {ok, Bin, Analysis} ->
                            T2 = erlang:monotonic_time(microsecond),
                            case load(M, File, Bin) of
                                ok ->
                                    T3 = erlang:monotonic_time(microsecond),
                                    {ok, #{module => M, file => File, disk_bin => DiskBin,
                                           disk_md5 => DiskMd5, bin => Bin,
                                           md5 => erlang:get_module_info(M, md5),
                                           source => Source, analysis => Analysis,
                                           backend => Backend,
                                           us => #{chunk => T1 - T0, compile => T2 - T1,
                                                   load => T3 - T2}}};
                                Other ->
                                    Other
                            end;
                        Error ->
                            Error
                    end;
                Error ->
                    Error
            end;
        Error ->
            Error
    end.

%% The module's code: its `.beam` (path and bytes), or for a module loaded from memory the
%% bytecode captured when it was compiled (path "", as Elixir loads it).
module_code(M) ->
    case module_file(M) of
        {ok, File} ->
            case file:read_file(File) of
                {ok, Bin} -> {ok, File, Bin};
                _ -> {error, unreadable_beam}
            end;
        {error, no_beam_file} = Error ->
            case iridis_dbg_capture:lookup(M) of
                {ok, Bin} -> {ok, "", Bin};
                error -> Error
            end;
        Error ->
            Error
    end.

read(M, DiskBin) ->
    case beam_lib:md5(DiskBin) of
        {ok, {M, DiskMd5}} ->
            case erlang:get_module_info(M, md5) of
                DiskMd5 -> chunks(M, DiskBin, DiskMd5);
                _ -> {error, stale_beam}
            end;
        _ ->
            {error, unreadable_beam}
    end.

chunks(M, DiskBin, DiskMd5) ->
    case ?TRY(beam_lib:chunks(DiskBin, [debug_info, compile_info])) of
        {ok, {M, [{debug_info, {debug_info_v1, Backend, Data}}, {compile_info, CI}]}}
          when Data =/= none ->
            Source = case proplists:get_value(source, CI) of
                         S when is_list(S) -> unicode:characters_to_binary(S);
                         _ -> undefined
                     end,
            {ok, DiskBin, DiskMd5, Backend, Data, Source};
        _ ->
            {error, no_debug_info}
    end.

%% The instrumented code keeps the disk beam's compile_info `source`, so the module's source
%% link (E-04's SOURCE, the IDE's check of a breakpoint's file) survives instrumentation.
source_opt(S) when is_binary(S) -> [{source, unicode:characters_to_list(S)}];
source_opt(_) -> [].

recompile(M, Backend, Data, Opts) ->
    try Backend:debug_info(erlang_v1, M, Data, []) of
        {ok, Forms} ->
            Analysis = iridis_dbg_table:analyse(Forms),
            Res = case Backend of
                      elixir_erl -> elixir_compile(Forms, [no_auto_import | Opts]);
                      _ -> compile:forms(Forms, [beam_debug_info, binary, return_errors,
                                                 no_spawn_compiler_process | Opts])
                  end,
            case Res of
                {ok, M, Bin} -> {ok, Bin, Analysis};
                {ok, M, Bin, _Warnings} -> {ok, Bin, Analysis};
                _ -> {error, compile_failed}
            end;
        _ ->
            {error, no_debug_info}
    catch
        _:_ -> {error, compile_failed}
    end.

elixir_compile(Forms0, Extra) ->
    {ok, Forms1} = sys_coverage:beam_debug_info(Forms0),
    {Forms2, _} = lists:mapfoldl(fun fun_lines/2, max_index(Forms1, 0), Forms1),
    Opts = [beam_debug_info, binary, return_errors, no_spawn_compiler_process | Extra],
    {ok, Core, _} = v3_core:module(Forms2, Opts),
    compile:forms(Core, [from_core, no_core_prepare | Opts]).

max_index({debug_line, _, I}, M) when is_integer(I) -> max(I, M);
max_index(T, M) when is_tuple(T) -> max_index(tuple_to_list(T), M);
max_index([H | T], M) -> max_index(T, max_index(H, M));
max_index(_, M) -> M.

%% Only funs the pass instrumented (they start with its fake entry clause): v3_core takes a
%% first clause whose body starts with `debug_line` to be that entry clause.
fun_lines({'fun', A, {clauses, [Entry | Cs]}}, I0) when ?IS_ENTRY(Entry) ->
    {Cs1, I} = lists:mapfoldl(fun fun_clause/2, I0, Cs),
    {{'fun', A, {clauses, [Entry | Cs1]}}, I};
fun_lines({named_fun, A, N, [Entry | Cs]}, I0) when ?IS_ENTRY(Entry) ->
    {Cs1, I} = lists:mapfoldl(fun fun_clause/2, I0, Cs),
    {{named_fun, A, N, [Entry | Cs1]}, I};
fun_lines(T, I0) when is_tuple(T) ->
    {L, I} = fun_lines(tuple_to_list(T), I0),
    {list_to_tuple(L), I};
fun_lines(L, I0) when is_list(L) ->
    lists:mapfoldl(fun fun_lines/2, I0, L);
fun_lines(X, I) ->
    {X, I}.

fun_clause({clause, A, Ps, Gs, [{debug_line, _, _} | _] = B}, I0) ->
    {B1, I} = fun_lines(B, I0),
    {{clause, A, Ps, Gs, B1}, I};
fun_clause({clause, A, Ps, Gs, [E | _] = B}, I0) ->
    I1 = I0 + 1,
    {B1, I} = fun_lines(B, I1),
    {{clause, A, Ps, Gs, [{debug_line, erl_anno:line(element(2, E)), I1} | B1]}, I};
fun_clause(C, I) ->
    {C, I}.

%% soft_purge, then load: never kills a process. `false` from soft_purge means old code
%% of M is still running somewhere.
load(M, File, Bin) ->
    case code:soft_purge(M) of
        false ->
            {pending, old_code_pids(M)};
        true ->
            case code:load_binary(M, File, Bin) of
                {module, M} -> ok;
                {error, not_purged} -> {pending, old_code_pids(M)};
                {error, _} -> {error, load_failed}
            end
    end.

%% Back to the disk code. If the module was reloaded by someone else since (the Phoenix code
%% reloader, a recompile), the loaded code is already not ours and is left alone.
-spec restore(map()) -> ok | {pending, [pid()]} | {error, atom()}.
restore(#{module := M, file := File, disk_bin := DiskBin} = Info) ->
    case is_current(Info) of
        false ->
            ok;
        true ->
            case load(M, File, DiskBin) of
                ok ->
                    case erlang:get_module_info(M, md5) =:= maps:get(disk_md5, Info) of
                        true -> ok;
                        false -> {error, restore_mismatch}
                    end;
                Other ->
                    Other
            end
    end.

%% Is the instrumented code still the module's current code?
-spec is_current(map()) -> boolean().
is_current(#{module := M, md5 := Md5}) ->
    code:is_loaded(M) =/= false andalso ?TRY(erlang:get_module_info(M, md5)) =:= Md5.

-spec old_code_pids(module()) -> [pid()].
old_code_pids(M) ->
    case erlang:check_old_code(M) of
        false -> [];
        true -> old_code_pids(M, erlang:processes(), [], 0)
    end.

old_code_pids(_M, [], Acc, _) -> lists:reverse(Acc);
old_code_pids(_M, _, Acc, N) when N >= ?MAX_PIDS -> lists:reverse(Acc);
old_code_pids(M, [P | Ps], Acc, N) ->
    case ?TRY(erlang:check_process_code(P, M)) of
        true -> old_code_pids(M, Ps, [P | Acc], N + 1);
        _ -> old_code_pids(M, Ps, Acc, N)
    end.
