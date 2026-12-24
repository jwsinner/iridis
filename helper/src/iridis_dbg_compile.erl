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
%%     silently load different code than the one running. The one exception is our own
%%     instrumented copy of that disk code, left loaded by an earlier session (a process
%%     still ran the original code when it detached, or the agent was killed): every copy
%%     carries the disk code's MD5 in an `iridis_dbg_disk_md5` attribute, so a new agent
%%     adopts it (ADR 1310). The same recompile gives the same code, so adopting loads
%%     nothing.
%%   * A module without a `.beam` (an ExUnit test module compiled from `.exs` in a debug
%%     test run, DBG-08) is instrumented from the bytecode the compiler tracer captured
%%     (iridis_dbg_capture), under the same MD5 rule, and those bytes are loaded back on
%%     restore.
%%
%% Refused: OTP's and Elixir's own modules (the agent and the helper run them, and a
%% breakpoint there could deadlock the debugger), the helper's modules, preloaded and
%% cover-compiled modules, and modules with `-on_load` or `-nifs` (reloading re-runs the
%% on_load, which NIF libraries refuse; ADR 1143).
%% Only called on OTP 29+ (iridis_dbg:available/0).
-module(iridis_dbg_compile).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([instrument/2, instrument_bin/4, restore/1, is_current/1, old_code_pids/1,
         runs_old_code/2, module_file/1, debug_warnings/2]).

-define(IS_ENTRY(C), element(1, C) =:= clause andalso
                     element(4, C) =:= [[{call, element(2, C),
                                          {remote, element(2, C), {atom, element(2, C), fake},
                                           {atom, element(2, C), is_beam_bif_info}}, []}]]).
%% Pids listed for a pending load.
-define(MAX_PIDS, 16).
%% The attribute every instrumented copy carries: the module MD5 of the disk code it was
%% made from (ADR 1310).
-define(DISK_MARK, iridis_dbg_disk_md5).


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
                false ->
                    case elixir_lib() of
                        {ok, Lib} ->
                            case lists:prefix(Lib ++ "/", File) of
                                true -> {error, elixir_module};
                                false -> {ok, File}
                            end;
                        error ->
                            {ok, File}
                    end
            end
    end.

%% Elixir's own applications (elixir, logger, eex, ex_unit, iex, mix) live side by side
%% under one directory, usually outside OTP's root. Their modules are refused like OTP's
%% (ADR 1143): the agent's instrumenting, evaluation, previews and the helper run them, and
%% every process that logs runs Logger's, so a breakpoint there could pause the debugger's
%% own work or every process of the node (IEX-03, IEX-13).
elixir_lib() ->
    case code:lib_dir(elixir) of
        Dir when is_list(Dir) -> {ok, filename:dirname(Dir)};
        _ -> error
    end.

%% Opts: extra compiler options (`beam_debug_stack` by default, so dead variables stay
%% readable; the cost stays in this module and ends with its last breakpoint).
-spec instrument(module(), [atom()]) ->
          {ok, map()} | {pending, [pid()]} | {error, atom()}.
instrument(M, Opts) ->
    T0 = erlang:monotonic_time(microsecond),
    case module_code(M) of
        {ok, File, Code} ->
            instrument_code(M, File, Code, Opts, T0);
        Error ->
            Error
    end.

%% instrument/2 from Bin, the bytecode Elixir has just compiled for M in this VM (the
%% compiler tracer's `on_module`, DBG-09; ADR 0914). Mix compiles to disk and loads lazily:
%% at that point M is not loaded (Mix purged and deleted the old code and its `.beam`
%% before compiling it) and the new `.beam` is written only when the whole compile ends.
%% So the instrumented copy is made from Bin, and Bin is what restore/1 loads back (the
%% bytes Mix then writes). Loaded already (`c/1`, `Code.compile_string`: Elixir loads as it
%% defines), the loaded code must be Bin (MD5), as for a `.beam`. Never OTP's or the
%% helper's modules. Hint is the `.beam` path for code:which/1 when M is not loaded (its
%% path before the reload), else "".
-spec instrument_bin(module(), binary(), file:filename(), [atom()]) ->
          {ok, map()} | {pending, [pid()]} | {error, atom()}.
instrument_bin(M, Bin, Hint, Opts) ->
    T0 = erlang:monotonic_time(microsecond),
    Loaded = code:is_loaded(M) =/= false,
    File = case code:which(M) of
               F when is_list(F), F =/= "" -> F;
               _ when Loaded -> "";
               _ -> Hint
           end,
    Check = case File of
                "" ->
                    case lists:prefix("iridis_", atom_to_list(M)) of
                        true -> {error, debugger_module};
                        false -> ok
                    end;
                _ ->
                    case allowed(M, File) of
                        {ok, _} -> ok;
                        Error -> Error
                    end
            end,
    case Check of
        ok when Loaded -> instrument_code(M, File, Bin, Opts, T0);
        ok -> instrument_read(M, File, beam_md5(M, Bin), Opts, T0);
        Error2 -> Error2
    end.

beam_md5(M, Bin) ->
    case beam_lib:md5(Bin) of
        {ok, {M, Md5}} -> chunks(M, Bin, Md5);
        _ -> {error, unreadable_beam}
    end.

instrument_code(M, File, Code, Opts, T0) ->
    instrument_read(M, File, read(M, Code), Opts, T0).

instrument_read(M, File, Read, Opts, T0) ->
    case Read of
        {ok, DiskBin, DiskMd5, Backend, Data, Source} ->
            T1 = erlang:monotonic_time(microsecond),
            case recompile(M, Backend, Data, Source, DiskMd5, source_opt(Source) ++ Opts) of
                {ok, Bin, Analysis} ->
                    T2 = erlang:monotonic_time(microsecond),
                    case load_unless_loaded(M, File, Bin, DiskMd5) of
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
                DiskMd5 ->
                    chunks(M, DiskBin, DiskMd5);
                _ ->
                    %% Not the disk code; unless it is our instrumented copy of it, left by
                    %% an earlier session (ADR 1310).
                    case marked(M) of
                        DiskMd5 -> chunks(M, DiskBin, DiskMd5);
                        _ -> {error, stale_beam}
                    end
            end;
        _ ->
            {error, unreadable_beam}
    end.

%% The disk MD5 the loaded code of M was instrumented from, or `none` (not our copy).
marked(M) ->
    case ?TRY(erlang:get_module_info(M, attributes)) of
        As when is_list(As) ->
            case lists:keyfind(?DISK_MARK, 1, As) of
                {?DISK_MARK, [Md5]} when is_binary(Md5) -> Md5;
                _ -> none
            end;
        _ ->
            none
    end.

%% The copy of the forms that carries the mark, right after `-module`.
mark_forms(Forms, DiskMd5) ->
    case lists:splitwith(fun(F) -> element(1, F) =/= attribute orelse element(3, F) =/= module end,
                         Forms) of
        {Before, [{attribute, A, module, _} = Mod | After]} ->
            Before ++ [Mod, {attribute, A, ?DISK_MARK, DiskMd5} | After];
        _ ->
            Forms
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

recompile(M, Backend, Data, Source, DiskMd5, Opts0) ->
    %% `no_iridis_lines` leaves out the line fidelity pass (DBG-06; for comparisons).
    Lines = not lists:member(no_iridis_lines, Opts0),
    Opts = Opts0 -- [no_iridis_lines],
    try checked_forms(M, Backend, Data) of
        {error, on_load} ->
            {error, on_load};
        {ok, Forms00, Names} ->
            Forms0 = mark_forms(Forms00, DiskMd5),
            Analysis0 = maps:merge(iridis_dbg_table:analyse(Forms0), Names),
            %% Pipeline stages, clause heads and literal bodies get their lines (DBG-06,
            %% ADR 0870); Elixir modules only.
            {Forms, Analysis} =
                case Backend =:= elixir_erl andalso Lines of
                    true ->
                        T0 = erlang:monotonic_time(microsecond),
                        {F1, Info} = iridis_dbg_lines:rewrite(Forms0, Source),
                        Us = erlang:monotonic_time(microsecond) - T0,
                        {F1, maps:merge(Analysis0, Info#{lines_us => Us})};
                    false ->
                        {Forms0, Analysis0}
                end,
            %% Raises pass through the break-on-raise hook (DBG-07, ADR 0602).
            Hooked = iridis_dbg_beam:rewrite(Forms),
            Res = case Backend of
                      elixir_erl -> elixir_compile(Hooked, [no_auto_import | Opts]);
                      _ -> compile:forms(Hooked, [beam_debug_info, binary, return_errors,
                                                 no_spawn_compiler_process | Opts])
                  end,
            case Res of
                {ok, M, Bin} -> {ok, Bin, Analysis};
                {ok, M, Bin, Warnings} -> {ok, Bin, Analysis#{warnings => Warnings}};
                _ -> {error, compile_failed}
            end;
        _ ->
            {error, no_debug_info}
    catch
        _:_ -> {error, compile_failed}
    end.

%% forms/3, refusing a module with `-on_load` or `-nifs`: loading it again re-runs its
%% on_load (and so `erlang:load_nif/2`), which NIF libraries refuse and which repeats its
%% side effects, so it is never reloaded (IEX-02, ADR 1143).
checked_forms(M, Backend, Data) ->
    case forms(M, Backend, Data) of
        {ok, Forms, _} = Ok ->
            case [A || {attribute, _, A, _} <- Forms, A =:= on_load orelse A =:= nifs] of
                [] -> Ok;
                _ -> {error, on_load}
            end;
        Other ->
            Other
    end.

%% The module's Erlang forms, and for Elixir modules the names of what macros brought
%% (ADR 0570): `hygiene`, the hygienic macro variables per source function clause, and
%% `generated`, the functions a macro defined, with the macro and its call site.
forms(M, elixir_erl = Backend, {elixir_v1, Map, Specs} = Data) ->
    case ?TRY(mark(Map)) of
        {Marked, Occ} when is_map(Marked) ->
            case Backend:debug_info(erlang_v1, M, {elixir_v1, Marked, Specs}, []) of
                {ok, Forms0} ->
                    {Forms, Hyg} = unmark(Forms0, Occ),
                    {ok, Forms, #{hygiene => Hyg, generated => generated(Map)}};
                Other ->
                    Other
            end;
        _ ->
            plain_forms(M, Backend, Data)
    end;
forms(M, Backend, Data) ->
    plain_forms(M, Backend, Data).

plain_forms(M, Backend, Data) ->
    case Backend:debug_info(erlang_v1, M, Data, []) of
        {ok, Forms} -> {ok, Forms, #{}};
        Other -> Other
    end.

%% Hygienic variables (an Elixir variable whose context is a macro module, not nil) compile
%% to `_N`, like the compiler's temporaries. Each occurrence gets a sentinel column, so its
%% Erlang variable can be found in the translated forms; unmark/2 puts the column back.
-define(MARK, 900000000).

mark(#{definitions := Defs} = Map) ->
    {Defs1, {_, Occ}} = mark_t(Defs, {0, #{}}),
    {Map#{definitions := Defs1}, Occ}.

mark_t({Name, Meta, Ctx} = V, {N, Occ} = Acc)
  when is_atom(Name), is_list(Meta), is_atom(Ctx), Ctx =/= nil ->
    case lists:keymember(version, 1, Meta) andalso not compiler_context(Ctx) of
        true ->
            Col = case lists:keyfind(column, 1, Meta) of
                      {column, C} -> C;
                      false -> undefined
                  end,
            Meta1 = lists:keystore(column, 1, Meta, {column, ?MARK + N}),
            {{Name, Meta1, Ctx}, {N + 1, Occ#{N => {atom_to_binary(Name, utf8), Ctx, Col}}}};
        false ->
            {V, Acc}
    end;
mark_t(T, Acc) when is_tuple(T) ->
    {L, Acc1} = mark_t(tuple_to_list(T), Acc),
    {list_to_tuple(L), Acc1};
mark_t([H | T], Acc) ->
    {H1, Acc1} = mark_t(H, Acc),
    {T1, Acc2} = mark_t(T, Acc1),
    {[H1 | T1], Acc2};
mark_t(X, Acc) ->
    {X, Acc}.

%% The compiler's own variables (the `&1` of a capture is `{'_&', _, elixir_fn}`) are not a
%% macro's: they keep the plain `_N` naming, where a capture shows `&N`.
compiler_context(Ctx) ->
    case atom_to_binary(Ctx, utf8) of
        <<"elixir_", _/binary>> -> true;
        _ -> false
    end.

%% The forms with the sentinel columns put back, and #{{Name, Arity} => [{Lo, Hi,
%% #{ErlVar => {ElixirName, Macro}}}]} per function clause (names as binaries).
unmark(Forms, Occ) ->
    lists:mapfoldl(
      fun({function, A, F, Ar, Clauses}, Acc) ->
              {Cs, Hs} = lists:unzip([clause(C, Occ) || C <- Clauses]),
              Key = {atom_to_binary(F, utf8), Ar},
              Acc1 = case [H || {_, _, Hm} = H <- Hs, map_size(Hm) > 0] of
                         [] -> Acc;
                         Kept -> Acc#{Key => Kept}
                     end,
              {{function, A, F, Ar, Cs}, Acc1};
         (Form, Acc) ->
              {Form, Acc}
      end, #{}, Forms).

clause({clause, A, _, _, _} = C, Occ) ->
    Lo = ?TRY(erl_anno:line(A)),
    {C1, {Hi, H}} = unmark_t(C, Occ, {Lo, #{}}),
    {C1, {Lo, Hi, H}}.

unmark_t({var, A, Name} = V, Occ, {Hi, H} = Acc) when is_atom(Name) ->
    case ?TRY(erl_anno:column(A)) of
        Col when is_integer(Col), Col >= ?MARK, is_map_key(Col - ?MARK, Occ) ->
            {Ex, Ctx, Orig} = maps:get(Col - ?MARK, Occ),
            Line = erl_anno:line(A),
            A1 = case Orig of
                     undefined -> erl_anno:set_location(Line, A);
                     _ -> erl_anno:set_location({Line, Orig}, A)
                 end,
            {{var, A1, Name}, {max(Hi, Line), H#{atom_to_binary(Name, utf8) => {Ex, Ctx}}}};
        _ ->
            {V, line_acc(A, Acc)}
    end;
unmark_t(T, Occ, Acc) when is_tuple(T), tuple_size(T) >= 2 ->
    {L, Acc1} = unmark_t(tuple_to_list(T), Occ, line_acc(element(2, T), Acc)),
    {list_to_tuple(L), Acc1};
unmark_t([H | T], Occ, Acc) ->
    {H1, Acc1} = unmark_t(H, Occ, Acc),
    {T1, Acc2} = unmark_t(T, Occ, Acc1),
    {[H1 | T1], Acc2};
unmark_t(X, _Occ, Acc) ->
    {X, Acc}.

line_acc(A, {Hi, H}) ->
    case ?TRY(erl_anno:file(A)) of
        undefined ->
            case ?TRY(erl_anno:line(A)) of
                L when is_integer(L), L > Hi -> {L, H};
                _ -> {Hi, H}
            end;
        _ ->
            {Hi, H}
    end.

%% Functions a macro defined: their definition's meta names the macro (`context`) and the
%% call site (`line`; `file` when the macro kept its own location).
generated(#{definitions := Defs}) ->
    maps:from_list(
      [{{atom_to_binary(F, utf8), A},
        maps:from_list([{macro, Ctx}, {line, proplists:get_value(line, Meta, 0)}]
                       ++ case lists:keyfind(file, 1, Meta) of
                              {file, {File, FLine}} when is_binary(File); is_list(File) ->
                                  [{file, unicode:characters_to_binary(File)}, {file_line, FLine}];
                              _ -> []
                          end)}
       || {{F, A}, _Kind, Meta, _} <- Defs, is_list(Meta),
          {context, Ctx} <- [lists:keyfind(context, 1, Meta)], is_atom(Ctx), Ctx =/= nil]).

elixir_compile(Forms0, Extra) ->
    {ok, Forms1} = sys_coverage:beam_debug_info(Forms0),
    {Forms2, _} = lists:mapfoldl(fun fun_lines/2, max_index(Forms1, 0), Forms1),
    Opts = [beam_debug_info, binary, return_errors, no_spawn_compiler_process | Extra],
    {ok, Core, CoreWs} = v3_core:module(Forms2, Opts),
    case compile:forms(Core, [from_core, no_core_prepare | Opts]) of
        {ok, M, Bin, Ws} -> {ok, M, Bin, CoreWs ++ Ws};
        Other -> Other
    end.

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

%% The warnings the compiler gives for M's debug copy (with Opts as instrument/2 takes them;
%% `no_iridis_lines` leaves out DBG-06's pass), nothing loaded: the check that the line
%% fidelity pass adds none (ADR 0877).
-spec debug_warnings(module(), [atom()]) -> {ok, list()} | {error, atom()}.
debug_warnings(M, Opts) ->
    case module_code(M) of
        {ok, _File, Code} ->
            case read(M, Code) of
                {ok, _, DiskMd5, Backend, Data, Source} ->
                    case recompile(M, Backend, Data, Source, DiskMd5,
                                   source_opt(Source) ++ [return_warnings | Opts]) of
                        {ok, _Bin, Analysis} -> {ok, maps:get(warnings, Analysis, [])};
                        Error -> Error
                    end;
                Error ->
                    Error
            end;
        Error ->
            Error
    end.

%% The instrumented copy Bin, unless the loaded code already is that copy: an earlier
%% session's copy of the same disk code, adopted (read/2) without a load, so a process still
%% running the original code (the old code) is no obstacle (ADR 1310). Only then is Bin's
%% MD5 computed: when the disk code is loaded, as usual, Bin is loaded at once.
load_unless_loaded(M, File, Bin, DiskMd5) ->
    Loaded = ?TRY(erlang:get_module_info(M, md5)),
    case Loaded =/= DiskMd5 andalso is_binary(Loaded) andalso beam_lib:md5(Bin) of
        {ok, {M, Loaded}} ->
            %% Lines the earlier session left on (its agent was killed) go off; the agent
            %% turns on those its breakpoints resolve to.
            _ = case ?TRY(erl_debugger:breakpoints(M)) of
                    {ok, ByFun} ->
                        [?TRY(erl_debugger:breakpoint(M, L, false))
                         || _ := Ls <- ByFun, L := true <- Ls];
                    _ -> []
                end,
            ok;
        _ ->
            load(M, File, Bin)
    end.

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

%% Does any of Pids still run the old code of M? Cheap (each process's own stack only): the
%% restorer asks this before the next soft_purge, which checks every process.
-spec runs_old_code(module(), [pid()]) -> boolean().
runs_old_code(M, Pids) ->
    lists:any(fun(P) -> ?TRY(erlang:check_process_code(P, M)) =:= true end, Pids).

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
