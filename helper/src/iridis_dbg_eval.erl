%% Elixir evaluation with a binding, in a short-lived process (DBG-05; ADRs 0570-0573).
%%
%% The engine for "evaluate in frame", watches, breakpoint conditions and log points, and
%% meant to be reused by C-20 (evaluate in the running app): nothing here knows a paused
%% process, a frame or a transport. A caller gives Elixir source, a binding (Elixir names
%% as binaries => values) and where the code is (file, module, line); it gets the value or
%% a message, never an exception.
%%
%%   * Never in the caller: eval/3 runs the code in a new process and kills it at the
%%     deadline. The debug agent goes further: it spawns the process itself, so a paused
%%     process is never asked to run anything (iridis_dbg).
%%   * Compiled once: prepare/2 parses the source and lists the variables it reads;
%%     compile/3 turns it into a fun of exactly those variables (`fn conn, id -> ... end`)
%%     under the environment of the code's position; calling the fun costs well under a
%%     microsecond for a simple condition, so a breakpoint condition is not re-expanded at
%%     every hit.
%%   * The environment (ADR 0571): `__MODULE__` is the module, and the `alias`, `import`,
%%     `require` and `use` directives of the source file in scope at the line (module body
%%     and enclosing blocks, before the line) are applied in order; a `use` is expanded and
%%     the directives its `__using__` injects are applied too. A directive that fails is
%%     skipped, so the rest still applies. Private functions of the module are not callable
%%     (as in IEx.pry).
%%   * Atoms: the parser creates the atoms the user typed (as IEx does; evaluation runs
%%     only in trusted folders, ADR 0573); this module itself never turns text into atoms.
%%     Variable names of the binding are matched by text against the parsed variables.
%%   * Secrets (ADR 0572): a result whose expression ends in a secret name (`password`,
%%     `user.token`, `opts[:api_key]`, `Map.get(m, :secret)`) is masked whole; other results
%%     are masked by key when rendered or bounded. Log templates mask such interpolations
%%     without evaluating them. Error messages are formatted from masked copies. And the
%%     values the binding holds under secret names (`password = "hunter2"`, a map's
%%     `:api_token`) are redacted wherever they show up as text: an evaluation's preview,
%%     its value's strings, an error message (`raise inspect(account)`), a log message
%%     (secrets/1, redact/2).
%%   * Diagnostics (warnings, compile errors) are captured, never printed on the VM's
%%     standard error.
%%
%% Plain Erlang compiled with OTP 27; calls Elixir's `Code`, `Macro`, `Kernel` and
%% `Exception` at run time (Elixir 1.15 or later), so it is only useful in a VM that runs
%% Elixir; without Elixir every entry point answers `{error, #{kind => no_elixir}}`.
-module(iridis_dbg_eval).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([eval/3, prepare/2, compile/3, run/2, env/3, env/4, mask_text/2, log_text/1,
         secret_expr/2, message/3, preview/2, secrets/1, redact/2]).

%% Directives applied at most, and `use` expansion depth.
-define(MAX_DIRECTIVES, 256).
-define(USE_DEPTH, 4).
%% Message and log text bounds (bytes).
-define(MESSAGE_BYTES, 2000).
-define(LOG_BYTES, 4096).
-define(DEFAULT_TIMEOUT, 5000).
%% Secret values collected from a binding: at most this many, of 4 to 4,096 bytes, found
%% within this many nodes.
-define(MAX_SECRETS, 64).
-define(SECRET_NODES, 20000).
-define(REDACT_NODES, 20000).

-type prepared() :: #{kind := expr | log, quoted := term(), refs := [atom()],
                      masked := boolean(), source := binary()}.
-export_type([prepared/0]).

%% ---------------------------------------------------------------------------------------
%% The whole thing, in a new process (C-20's entry point)

%% Evaluates Source with Binding ([{Name :: binary(), Value}]) at Opts' position
%% (`file`, `module`, `line`) in a new process; `timeout` (ms, default 5,000) kills it.
%% `text` (C-20) is the file's text when it differs from the disk (an unsaved buffer): the
%% directives in scope are read from it. `secret` is the masking predicate (default
%% iridis_dbg_vars:is_secret/1). {ok, #{value, masked, us}} | {error, #{kind, message}}; a
%% syntax error also has the `line` and `column` (in Source) the parser stopped at.
-spec eval(binary(), [{binary(), term()}], map()) -> {ok, map()} | {error, map()}.
eval(Source, Binding, Opts) ->
    Timeout = maps:get(timeout, Opts, ?DEFAULT_TIMEOUT),
    Parent = self(),
    Ref = make_ref(),
    {Pid, MRef} = spawn_monitor(
                    fun() ->
                            _ = put(iridis_dbg_secret, maps:get(secret, Opts, fun iridis_dbg_vars:is_secret/1)),
                            Parent ! {Ref, eval_here(Source, Binding, Opts)}
                    end),
    receive
        {Ref, R} ->
            erlang:demonitor(MRef, [flush]),
            R;
        {'DOWN', MRef, process, Pid, Why} ->
            {error, #{kind => crashed, message => message(exit, Why, [])}}
    after Timeout ->
        exit(Pid, kill),
        erlang:demonitor(MRef, [flush]),
        {error, #{kind => timeout,
                  message => iolist_to_binary(io_lib:format("evaluation timed out after ~b ms",
                                                            [Timeout]))}}
    end.

eval_here(Source, Binding, Opts) ->
    case prepare(expr, Source) of
        {ok, P} ->
            Env = case env(maps:get(file, Opts, undefined), maps:get(module, Opts, undefined),
                           maps:get(line, Opts, 1), maps:get(text, Opts, undefined)) of
                      {ok, E, _} -> E;
                      {error, _} = Err -> Err
                  end,
            case Env of
                {error, _} = Error ->
                    Error;
                _ ->
                    Names = [atom_to_binary(A, utf8) || A <- maps:get(refs, P)],
                    Params = [{A, V} || {A, N} <- lists:zip(maps:get(refs, P), Names),
                                        {Nb, V} <- Binding, Nb =:= N],
                    case compile(P, [A || {A, _} <- Params], Env) of
                        {ok, Fun} ->
                            Hidden = secrets(Binding),
                            T0 = erlang:monotonic_time(microsecond),
                            case run(Fun, [V || {_, V} <- Params]) of
                                {ok, V} -> {ok, #{value => redact(V, Hidden),
                                                  masked => maps:get(masked, P),
                                                  us => erlang:monotonic_time(microsecond) - T0}};
                                Error -> redact(Error, Hidden)
                            end;
                        Error ->
                            Error
                    end
            end;
        Error ->
            Error
    end.

%% ---------------------------------------------------------------------------------------
%% Parse

%% Kind expr: an Elixir expression. Kind log: a log point's template, text with `#{...}`
%% interpolations (each shown as itself when a string, else `inspect`ed, masked).
-spec prepare(expr | log, binary()) -> {ok, prepared()} | {error, map()}.
prepare(Kind, Source) when is_binary(Source) ->
    case elixir() of
        false ->
            {error, #{kind => no_elixir, message => <<"Elixir is not loaded in this VM">>}};
        true ->
            case parse(Kind, Source) of
                {ok, Quoted, Masked} ->
                    {ok, #{kind => Kind, quoted => Quoted, refs => refs(Quoted),
                           masked => Masked, source => Source}};
                {error, Msg, Pos} ->
                    {error, maps:merge(#{kind => syntax, message => Msg}, Pos)};
                {error, Msg} ->
                    {error, #{kind => syntax, message => Msg}}
            end
    end.

elixir() ->
    erlang:function_exported('Elixir.Code', string_to_quoted, 2)
        orelse code:ensure_loaded('Elixir.Code') =:= {module, 'Elixir.Code'}.

parse(expr, Source) ->
    case quoted(Source) of
        {ok, Q} -> {ok, Q, secret_expr(Q, secret_fun())};
        Error -> Error
    end;
parse(log, Source) ->
    case template(Source, [], <<>>) of
        {ok, Parts} ->
            Secret = secret_fun(),
            Q = lists:foldr(
                  fun({text, T}, Acc) -> [T | Acc];
                     ({expr, E}, Acc) ->
                          Seg = case secret_expr(E, Secret) of
                                    true -> <<"*****">>;
                                    false -> {{'.', [], [?MODULE, log_text]}, [], [E]}
                                end,
                          [{'::', [], [Seg, {binary, [], nil}]} | Acc]
                  end, [], Parts),
            {ok, {'<<>>', [], Q}, false};
        Error ->
            Error
    end.

quoted(Source) ->
    try 'Elixir.Code':string_to_quoted(Source, [{file, <<"evaluate">>}, {columns, true}]) of
        {ok, Q} -> {ok, Q};
        {error, {Meta, Msg, Token}} ->
            {error, cut(iolist_to_binary([text(Msg), text(Token)])), position(Meta)}
    catch
        C:R:S -> {error, message(C, R, S)}
    end.

%% Where the parser stopped: #{line, column} (1-based, in the source) when it says.
position(Meta) when is_list(Meta) ->
    maps:from_list([{K, V} || K <- [line, column], {K1, V} <- Meta, K1 =:= K, is_integer(V)]);
position(_) ->
    #{}.

text(B) when is_binary(B) -> B;
text({A, B}) -> [text(A), text(B)];
text(L) when is_list(L) -> unicode:characters_to_binary(L);
text(A) when is_atom(A) -> atom_to_binary(A, utf8);
text(T) -> io_lib:format("~0tp", [T]).

%% "x is #{x}" -> [{text, <<"x is ">>}, {expr, Quoted}]; braces nest, strings inside an
%% interpolation are skipped.
template(<<>>, Acc, Lit) ->
    {ok, lists:reverse(lit(Lit, Acc))};
template(<<"#{", Rest/binary>>, Acc, Lit) ->
    case close(Rest, 0, <<>>) of
        {ok, Expr, After} ->
            case quoted(Expr) of
                {ok, Q} -> template(After, [{expr, Q} | lit(Lit, Acc)], <<>>);
                {error, Msg, _Pos} -> {error, Msg};
                Error -> Error
            end;
        error ->
            {error, <<"missing } in the log message">>}
    end;
template(<<C/utf8, Rest/binary>>, Acc, Lit) ->
    template(Rest, Acc, <<Lit/binary, C/utf8>>);
template(<<C, Rest/binary>>, Acc, Lit) ->
    template(Rest, Acc, <<Lit/binary, C>>).

lit(<<>>, Acc) -> Acc;
lit(L, Acc) -> [{text, L} | Acc].

close(<<"}", Rest/binary>>, 0, E) -> {ok, E, Rest};
close(<<"}", Rest/binary>>, D, E) -> close(Rest, D - 1, <<E/binary, "}">>);
close(<<"{", Rest/binary>>, D, E) -> close(Rest, D + 1, <<E/binary, "{">>);
close(<<"\"", Rest/binary>>, D, E) ->
    {Str, After} = string_body(Rest, <<>>),
    close(After, D, <<E/binary, "\"", Str/binary>>);
close(<<C, Rest/binary>>, D, E) -> close(Rest, D, <<E/binary, C>>);
close(<<>>, _, _) -> error.

string_body(<<"\\", C, Rest/binary>>, Acc) -> string_body(Rest, <<Acc/binary, "\\", C>>);
string_body(<<"\"", Rest/binary>>, Acc) -> {<<Acc/binary, "\"">>, Rest};
string_body(<<C, Rest/binary>>, Acc) -> string_body(Rest, <<Acc/binary, C>>);
string_body(<<>>, Acc) -> {Acc, <<>>}.

%% The variables the code reads (atoms the parser made), sorted, without special forms
%% (`__MODULE__`) and `_`.
refs(Q) ->
    lists:usort(refs(Q, [])).

refs({Name, Meta, Ctx}, Acc) when is_atom(Name), is_list(Meta), is_atom(Ctx) ->
    case atom_to_list(Name) of
        "_" -> Acc;
        "__" ++ _ = N ->
            case lists:suffix("__", N) of
                true -> Acc;
                false -> [Name | Acc]
            end;
        _ -> [Name | Acc]
    end;
refs({A, _Meta, Args}, Acc) when is_list(Args) ->
    refs(Args, refs(A, Acc));
refs({A, B}, Acc) ->
    refs(B, refs(A, Acc));
refs([H | T], Acc) ->
    refs(T, refs(H, Acc));
refs(_, Acc) ->
    Acc.

%% ---------------------------------------------------------------------------------------
%% Secrets

%% The strings a binding holds under secret names: the values of secret-named variables,
%% of secret map keys and struct fields, of secret keyword keys (with everything inside
%% them). Binaries of 4 to 4,096 bytes; at most ?MAX_SECRETS.
-spec secrets([{binary(), term()}]) -> [binary()].
secrets(Binding) ->
    F = secret_fun(),
    {Acc, _} = lists:foldl(
                 fun({Name, V}, {A, N}) ->
                         case secret(F, strip(Name)) of
                             true -> all_strings(V, A, N);
                             false -> under_secrets(V, F, A, N)
                         end
                 end, {[], ?SECRET_NODES}, Binding),
    lists:sublist(lists:usort(Acc), ?MAX_SECRETS).

strip(<<"_", N/binary>>) -> strip(N);
strip(N) -> N.

under_secrets(_, _, A, N) when N =< 0 -> {A, N};
under_secrets(V, F, A, N) when is_map(V) ->
    maps:fold(fun(K, X, {A0, N0}) ->
                      case secret(F, K) of
                          true -> all_strings(X, A0, N0 - 1);
                          false -> under_secrets(X, F, A0, N0 - 1)
                      end
              end, {A, N}, V);
under_secrets([{K, X} | T], F, A, N) when is_atom(K) ->
    {A1, N1} = case secret(F, K) of
                   true -> all_strings(X, A, N - 1);
                   false -> under_secrets(X, F, A, N - 1)
               end,
    under_secrets(T, F, A1, N1);
under_secrets([H | T], F, A, N) ->
    {A1, N1} = under_secrets(H, F, A, N - 1),
    under_secrets(T, F, A1, N1);
under_secrets(V, F, A, N) when is_tuple(V) ->
    under_secrets(tuple_to_list(V), F, A, N - 1);
under_secrets(_, _, A, N) ->
    {A, N - 1}.

all_strings(_, A, N) when N =< 0 -> {A, N};
all_strings(B, A, N) when is_binary(B), byte_size(B) >= 4, byte_size(B) =< 4096 -> {[B | A], N - 1};
all_strings(V, A, N) when is_map(V) -> all_strings(maps:values(V), A, N - 1);
all_strings([H | T], A, N) ->
    {A1, N1} = all_strings(H, A, N - 1),
    all_strings(T, A1, N1);
all_strings(V, A, N) when is_tuple(V) -> all_strings(tuple_to_list(V), A, N - 1);
all_strings(_, A, N) -> {A, N - 1}.

%% Term with every occurrence of the Secrets in its binaries replaced by `*****`
%% (bounded: at most ?REDACT_NODES nodes are visited).
-spec redact(term(), [binary()]) -> term().
redact(T, []) ->
    T;
redact(T, Secrets) ->
    P = binary:compile_pattern(Secrets),
    {Out, _} = redact(T, P, ?REDACT_NODES),
    Out.

redact(T, _P, N) when N =< 0 -> {T, N};
redact(B, P, N) when is_binary(B) ->
    case binary:match(B, P) of
        nomatch -> {B, N - 1};
        _ -> {binary:replace(B, P, <<"*****">>, [global]), N - 1}
    end;
redact([H | T], P, N) ->
    {H1, N1} = redact(H, P, N - 1),
    {T1, N2} = redact(T, P, N1),
    {[H1 | T1], N2};
redact(M, P, N) when is_map(M) ->
    maps:fold(fun(K, V, {Acc, N0}) ->
                      {V1, N1} = redact(V, P, N0 - 1),
                      {Acc#{K => V1}, N1}
              end, {#{}, N}, M);
redact(T, P, N) when is_tuple(T) ->
    {L, N1} = redact(tuple_to_list(T), P, N - 1),
    {list_to_tuple(L), N1};
redact(T, _P, N) ->
    {T, N - 1}.

secret_fun() ->
    case get(iridis_dbg_secret) of
        F when is_function(F, 1) -> F;
        _ -> fun iridis_dbg_vars:is_secret/1
    end.

secret(F, K) ->
    try F(K) =:= true catch _:_ -> false end.

%% Does the expression end in a secret name? `password`, `user.password`,
%% `opts[:token]`, `Map.get(m, :api_key)`, `Keyword.fetch!(o, :secret)`, `x |> Map.get(:k)`.
-spec secret_expr(term(), fun((term()) -> boolean())) -> boolean().
secret_expr({Name, Meta, Ctx}, F) when is_atom(Name), is_list(Meta), is_atom(Ctx) ->
    secret(F, Name);
secret_expr({{'.', _, [_, Key]}, _, []}, F) when is_atom(Key) ->
    secret(F, Key);
secret_expr({{'.', _, ['Elixir.Access', get]}, _, [_, Key | _]}, F) ->
    literal_key(Key, F);
secret_expr({{'.', _, [{'__aliases__', _, [Mod]}, Fun]}, _, Args}, F)
  when (Mod =:= 'Map' orelse Mod =:= 'Keyword') andalso is_list(Args) ->
    case {lists:member(Fun, [get, fetch, 'fetch!', get_lazy, pop]), Args} of
        {true, [_, Key | _]} -> literal_key(Key, F);
        _ -> false
    end;
secret_expr({'|>', _, [_, {Call, M, Args}]}, F) when is_list(Args) ->
    secret_expr({Call, M, [piped | Args]}, F);
secret_expr({'__block__', _, [_ | _] = Es}, F) ->
    secret_expr(lists:last(Es), F);
secret_expr(_, _) ->
    false.

literal_key(K, F) when is_atom(K); is_binary(K) -> secret(F, K);
literal_key(_, _) -> false.

%% ---------------------------------------------------------------------------------------
%% Environment

%% The environment for code at File:Line in Module (ADR 0571). Module and File may be
%% undefined (then only Kernel). {ok, Env, #{directives, skipped}} | {error, map()}.
-spec env(binary() | undefined, module() | undefined, pos_integer()) ->
          {ok, term(), map()} | {error, map()}.
env(File, Module, Line) ->
    env(File, Module, Line, undefined).

%% env/3 with the file's Text when it is not the disk's (an unsaved buffer; C-20).
-spec env(binary() | undefined, module() | undefined, pos_integer(), binary() | undefined) ->
          {ok, term(), map()} | {error, map()}.
env(File, Module, Line, Text) ->
    case elixir() of
        false ->
            {error, #{kind => no_elixir, message => <<"Elixir is not loaded in this VM">>}};
        true ->
            {Env0, _} = quiet(fun() ->
                                      'Elixir.Code':env_for_eval(
                                        [{line, Line}]
                                        ++ [{file, File} || is_binary(File)]
                                        ++ [{module, Module} || is_atom(Module), Module =/= undefined])
                              end),
            Directives = case is_binary(File) andalso is_atom(Module) andalso Module =/= undefined of
                             true -> directives(File, Module, Line, Text);
                             false -> []
                         end,
            {Env, {Applied, Skipped}} =
                lists:foldl(fun(D, {E, Acc}) -> apply_directive(D, E, ?USE_DEPTH, Acc) end,
                            {Env0, {0, 0}}, Directives),
            {ok, Env, #{directives => Applied, skipped => Skipped}}
    end.

%% Runs F with diagnostics captured (not printed): {Result, Diagnostics}.
quiet(F) ->
    'Elixir.Code':with_diagnostics(F).

apply_directive(_D, Env, _Depth, {N, S}) when N + S >= ?MAX_DIRECTIVES ->
    {Env, {N, S + 1}};
apply_directive({use, _, _} = D, Env, Depth, Acc) when Depth > 0 ->
    case expand(D, Env) of
        {ok, Expanded} -> apply_block(Expanded, Env, Depth - 1, Acc);
        error -> {Env, skip(Acc)}
    end;
apply_directive({{'.', _, [_, '__using__']}, _, _} = D, Env, Depth, Acc) when Depth > 0 ->
    case expand(D, Env) of
        {ok, Expanded} -> apply_block(Expanded, Env, Depth - 1, Acc);
        error -> {Env, skip(Acc)}
    end;
apply_directive({Dir, _, _} = D, Env, _Depth, {N, S} = Acc)
  when Dir =:= alias; Dir =:= import; Dir =:= require ->
    try quiet(fun() -> 'Elixir.Code':eval_quoted_with_env(D, [], Env) end) of
        {{_, _, Env1}, _} -> {Env1, {N + 1, S}};
        _ -> {Env, skip(Acc)}
    catch
        _:_ -> {Env, skip(Acc)}
    end;
apply_directive(_, Env, _, Acc) ->
    {Env, Acc}.

skip({N, S}) -> {N, S + 1}.

expand(D, Env) ->
    try quiet(fun() -> 'Elixir.Macro':expand_once(D, Env) end) of
        {D, _} -> error;
        {E, _} -> {ok, E}
    catch
        _:_ -> error
    end.

%% The directives at the top level of an expansion (a block, or one form).
apply_block({'__block__', _, Forms}, Env, Depth, Acc) when is_list(Forms) ->
    lists:foldl(fun(F, {E, A}) -> apply_block(F, E, Depth, A) end, {Env, Acc}, Forms);
apply_block(Form, Env, Depth, Acc) ->
    apply_directive(Form, Env, Depth, Acc).

%% The `alias`, `import`, `require` and `use` forms in scope at Line in Module's
%% `defmodule` of File: those of the module body before the line, then those of each block
%% that encloses the line (a `def` body, a `case` clause...), before it.
directives(File, Module, Line, Given) ->
    Read = case Given of
               B when is_binary(B) -> {ok, B};
               _ -> file:read_file(File)
           end,
    case Read of
        {ok, Text} ->
            try 'Elixir.Code':string_to_quoted(Text, [{file, File}, {token_metadata, true},
                                                      {columns, true}]) of
                {ok, Ast} ->
                    case find_module(Ast, atom_to_binary(Module, utf8), <<"Elixir">>, Line) of
                        {ok, Body} -> scope(Body, Line);
                        none -> []
                    end;
                _ ->
                    []
            catch
                _:_ -> []
            end;
        _ ->
            []
    end.

%% The do-block of `defmodule Name` (nested names are their parent's plus their own) that
%% holds Line.
find_module({defmodule, _, [{'__aliases__', _, Parts}, [{{'__block__', _, [do]}, Body}]]} = T,
            Want, Parent, Line) ->
    find_module_1(T, Parts, Body, Want, Parent, Line);
find_module({defmodule, _, [{'__aliases__', _, Parts}, [{do, Body}]]} = T, Want, Parent, Line) ->
    find_module_1(T, Parts, Body, Want, Parent, Line);
find_module(T, Want, Parent, Line) when is_tuple(T) ->
    find_module(tuple_to_list(T), Want, Parent, Line);
find_module([H | Rest], Want, Parent, Line) ->
    case find_module(H, Want, Parent, Line) of
        {ok, _} = Found -> Found;
        none -> find_module(Rest, Want, Parent, Line)
    end;
find_module(_, _, _, _) ->
    none.

find_module_1(T, Parts, Body, Want, Parent, Line) ->
    case lists:all(fun is_atom/1, Parts) of
        false ->
            none;
        true ->
            Name = iolist_to_binary([Parent | [[".", atom_to_binary(P, utf8)] || P <- Parts]]),
            case find_module(Body, Want, Name, Line) of
                {ok, _} = Inner ->
                    Inner;
                none ->
                    {Lo, Hi} = extent(T),
                    case Name =:= Want andalso Lo =< Line andalso Line =< Hi of
                        true -> {ok, Body};
                        false -> none
                    end
            end
    end.

scope({'__block__', _, Forms}, Line) when is_list(Forms) ->
    scope_forms(Forms, Line, []);
scope(Form, Line) ->
    scope_forms([Form], Line, []).

scope_forms([], _Line, Acc) ->
    lists:reverse(Acc);
scope_forms([F | Rest], Line, Acc) ->
    {Lo, Hi} = extent(F),
    if
        Hi < Line ->
            scope_forms(Rest, Line, case directive(F) of
                                        true -> [F | Acc];
                                        false -> Acc
                                    end);
        Lo =< Line ->
            lists:reverse(Acc) ++ inner(F, Line);
        true ->
            lists:reverse(Acc)
    end.

directive({D, M, Args}) when (D =:= alias orelse D =:= import orelse D =:= require
                              orelse D =:= use), is_list(M), is_list(Args) ->
    true;
directive(_) ->
    false.

%% The directives in scope at Line inside form F: in its blocks and `->` clause bodies.
inner({'__block__', _, Forms}, Line) when is_list(Forms) ->
    scope_forms(Forms, Line, []);
inner({'->', _, [_Args, Body]}, Line) ->
    scope(Body, Line);
inner({_, _, Args} = F, Line) when is_list(Args) ->
    case [C || C <- children(F), contains(C, Line)] of
        [C | _] -> inner(C, Line);
        [] -> []
    end;
inner(T, Line) when is_tuple(T); is_list(T) ->
    case [C || C <- children(T), contains(C, Line)] of
        [C | _] -> inner(C, Line);
        [] -> []
    end;
inner(_, _) ->
    [].

children({_, _, Args}) when is_list(Args) -> Args;
children({A, B}) -> [A, B];
children(L) when is_list(L) -> L;
children(_) -> [].

contains(C, Line) ->
    {Lo, Hi} = extent(C),
    Lo =< Line andalso Line =< Hi.

%% The first and last line a form covers (its metadata, `end:` included).
extent(T) ->
    case ext(T, {infinity, 0}) of
        {infinity, _} -> {0, -1};
        E -> E
    end.

ext({_, Meta, Args}, Acc) when is_list(Meta) ->
    ext(Args, meta(Meta, Acc));
ext({A, B}, Acc) ->
    ext(B, ext(A, Acc));
ext([H | T], Acc) ->
    ext(T, ext(H, Acc));
ext(_, Acc) ->
    Acc.

meta(Meta, Acc) ->
    lists:foldl(fun({line, L}, {Lo, Hi}) when is_integer(L) -> {min(Lo, L), max(Hi, L)};
                   ({K, M}, A) when (K =:= 'end' orelse K =:= closing orelse K =:= do
                                     orelse K =:= end_of_expression), is_list(M) ->
                        meta(M, A);
                   (_, A) -> A
                end, Acc, Meta).

%% ---------------------------------------------------------------------------------------
%% Compile and run

%% `fn p1, p2 -> code end` under Env, as a fun of the given variables (a subset of the
%% prepared refs, in that order). {ok, Fun} | {error, #{kind => compile, message}}.
-spec compile(prepared(), [atom()], term()) -> {ok, function()} | {error, map()}.
compile(#{quoted := Q}, Params, Env) ->
    Fn = {fn, [], [{'->', [], [[{P, [], nil} || P <- Params], Q]}]},
    Caught = fun() ->
                     try 'Elixir.Code':eval_quoted_with_env(Fn, [], Env) of
                         {F, _, _} when is_function(F) -> {ok, F}
                     catch
                         C:R:S -> {caught, C, R, S}
                     end
             end,
    case ?TRY(quiet(Caught)) of
        {{ok, F}, _} ->
            {ok, F};
        {{caught, C, R, S}, Diags} ->
            {error, #{kind => compile, message => diagnostic(Diags, C, R, S)}};
        _ ->
            {error, #{kind => compile, message => <<"the expression could not be compiled">>}}
    end.

diagnostic(Diags, C, R, S) ->
    case [M || #{severity := error, message := M} <- Diags, is_binary(M)] of
        [M | _] -> cut(M);
        [] -> message(C, R, S)
    end.

%% Calls the compiled fun with the values of its variables. {ok, V} | {error, #{kind,
%% message}} (`kind` error | throw | exit).
-spec run(function(), [term()]) -> {ok, term()} | {error, map()}.
run(Fun, Values) ->
    try erlang:apply(Fun, Values) of
        V -> {ok, V}
    catch
        C:R:S -> {error, #{kind => C, message => message(C, R, S)}}
    end.

%% "** (KeyError) key :a not found in: %{...}", from a masked copy of the reason.
-spec message(atom(), term(), list()) -> binary().
message(C, R, S) ->
    Masked = iridis_dbg_vars:mask(R),
    _ = code:ensure_loaded('Elixir.Exception'),
    Text = case erlang:function_exported('Elixir.Exception', format_banner, 3) of
               true ->
                   try 'Elixir.Exception':format_banner(C, Masked, prune(S))
                   catch _:_ -> fallback(C, Masked)
                   end;
               false ->
                   fallback(C, Masked)
           end,
    cut(Text).

%% The stack below the evaluation (erl_eval, elixir internals) says nothing to the user.
prune(S) ->
    lists:takewhile(fun({M, _, _, _}) -> M =/= erl_eval andalso M =/= elixir andalso M =/= ?MODULE;
                       (_) -> true
                    end, S).

fallback(C, R) ->
    iolist_to_binary(io_lib:format("** (~p) ~0tP", [C, R, 12])).

cut(B) when byte_size(B) =< ?MESSAGE_BYTES -> B;
cut(B) -> <<(binary:part(B, 0, ?MESSAGE_BYTES))/binary, "...">>.

%% A log point's interpolation: strings as they are, anything else inspected (masked).
-spec log_text(term()) -> binary().
log_text(V) when is_binary(V) ->
    case unicode:characters_to_binary(V) of
        V -> mask_text(V, ?LOG_BYTES);
        _ -> preview(V, ?LOG_BYTES)
    end;
log_text(V) ->
    preview(V, ?LOG_BYTES).

%% A string as a log shows it: URL passwords hidden is the helper's job; here, only bounded.
-spec mask_text(binary(), pos_integer()) -> binary().
mask_text(B, Max) when byte_size(B) =< Max -> B;
mask_text(B, Max) -> <<(binary:part(B, 0, Max))/binary, "...">>.

%% `inspect` of a masked copy, bounded.
-spec preview(term(), pos_integer()) -> binary().
preview(V, Max) ->
    Text = iridis_dbg_vars:render_bounded(V, Max),
    Text.
