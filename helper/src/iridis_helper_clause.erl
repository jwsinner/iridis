%% Clause matcher (ticket O-02, ADR 0858): which clause of a function failed for given
%% arguments, and which argument or guard made it fail, for a FunctionClauseError the
%% output did not explain (a GenServer crash, a request; ExUnit prints its own blame).
%%
%% Method 0x0400, capability bit 10 (1024), every VM the IDE starts with the helper:
%%
%%   CLAUSE_MATCH  0x0400  #{module => <<"Shop.Cart">>, function => <<"add">>,
%%                           args => [<<"%Shop.Cart{items: []}">>, <<":two">>]}
%%                         -> #{status => ok, clauses => [#{line, args, guard, has_guard}]}
%%                         where `args` holds `true | false | unknown` per argument and
%%                         `guard` is `true | false | unknown`. Other statuses:
%%                         not_loaded, stale (the .beam on disk is not the loaded code),
%%                         no_debug_info, no_function (with `arities`), no_elixir.
%%
%% Events 0x0500-0x050F are reserved for O-02; none is sent.
%%
%% It runs no code of the app, and creates no atoms:
%%   * the module must already be loaded (code:is_loaded/1; nothing is loaded, so no
%%     `on_load` runs). Its clauses come from the .beam's debug_info chunk read with
%%     beam_lib, translated by the backend that wrote it, which must be Elixir's
%%     (elixir_erl) or Erlang's (erl_abstract_code): anything else is not called;
%%   * the arguments are the text Elixir printed, read by Code.string_to_quoted/2 with a
%%     `static_atoms_encoder` (every atom, alias and name stays a binary), then turned
%%     into terms here: a printed atom becomes the atom only when the function's clauses
%%     name it; any other matches only variables and is compared by name. The module and
%%     function are found by name among the loaded modules and the debug info's forms. What cannot be read (`#PID<...>`, `...`, a sigil, a call) is an
%%     opaque value: it matches a variable, and anything else is `unknown`;
%%   * patterns are matched here, by a three-valued matcher; guards are evaluated here,
%%     calling only `erlang` functions that are guard BIFs, type tests or operators
%%     (erl_internal), on values with no opaque part. Anything else is `unknown`.
%% Bounds: each argument's text at most ?ARG_MAX bytes, ?ARGS_MAX arguments, ?NODES_MAX
%% term nodes in all; the worker's heap is capped (?HEAP_WORDS, killed beyond) and the
%% request has a ?DEADLINE ms deadline (the dispatcher kills the worker after it).
-module(iridis_helper_clause).

-export([caps/0, inline/1, deadline/2, run/3]).
-export([match/3]).

-define(CAP_CLAUSE, 1024).
-define(M_CLAUSE_MATCH, 16#0400).
-define(E_BAD_REQUEST, 16#8005).
-define(E_FAILED, 9).

-define(DEADLINE, 3000).
-define(ARG_MAX, 16384).
-define(ARGS_MAX, 32).
-define(NODES_MAX, 20000).
-define(HEAP_WORDS, 4000000).
-define(ENC, '$iridis_enc').
-define(OPAQUE, '__iridis_opaque__').
-define(MORE, <<"__iridis_more__">>).

-spec caps() -> non_neg_integer().
caps() -> ?CAP_CLAUSE.

-spec inline(non_neg_integer()) -> worker | unknown.
inline(?M_CLAUSE_MATCH) -> worker;
inline(_) -> unknown.

-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(_, _) -> ?DEADLINE.

-spec run(non_neg_integer(), map(), term()) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(?M_CLAUSE_MATCH, P, _Cache) ->
    _ = process_flag(max_heap_size, #{size => ?HEAP_WORDS, kill => true,
                                      error_logger => false}),
    try request(P) of
        Term -> {ok, false, term_to_binary(Term)}
    catch
        throw:{error, _, _, _} = E -> E;
        _:_ -> {error, ?E_FAILED, <<"clause match failed">>, <<>>}
    end;
run(_, _, _) ->
    {error, ?E_FAILED, <<"unknown clause method">>, <<>>}.

fail(Text) -> throw({error, ?E_BAD_REQUEST, Text, <<>>}).

request(P) when is_map(P) ->
    Mod = case maps:get(module, P, undefined) of
              M when is_binary(M), byte_size(M) > 0, byte_size(M) < 512 -> M;
              _ -> fail(<<"module must be a binary">>)
          end,
    Fun = case maps:get(function, P, undefined) of
              F when is_binary(F), byte_size(F) > 0, byte_size(F) < 512 -> F;
              _ -> fail(<<"function must be a binary">>)
          end,
    Args = case maps:get(args, P, undefined) of
               A when is_list(A), length(A) =< ?ARGS_MAX ->
                   [case X of
                        X when is_binary(X), byte_size(X) =< ?ARG_MAX -> X;
                        _ -> fail(<<"each argument must be a binary of at most 16 KiB">>)
                    end || X <- A];
               _ -> fail(<<"args must be a list of at most 32 binaries">>)
           end,
    match(Mod, Fun, Args);
request(_) ->
    fail(<<"parameters must be a map">>).

%% ---------------------------------------------------------------------------------------
%% The request, as a function (the gated test calls it directly too).

-spec match(binary(), binary(), [binary()]) -> map().
match(ModText, FunText, ArgTexts) ->
    case loaded(full_name(ModText)) of
        {ok, M} -> match_loaded(M, FunText, ArgTexts);
        error -> #{status => not_loaded}
    end.

full_name(<<$:, Erl/binary>>) -> Erl;
full_name(<<"Elixir.", _/binary>> = Full) -> Full;
full_name(Text) -> <<"Elixir.", Text/binary>>.

%% Names are compared as text, never turned into atoms (the helper imports no atom
%% conversion; helper_elixir checks it): the module is found among the loaded ones.
loaded(Name) ->
    case [M || {M, _} <- code:all_loaded(), atom_to_binary(M, utf8) =:= Name] of
        [M | _] -> {ok, M};
        [] -> error
    end.

match_loaded(M, F, ArgTexts) ->
    case code:is_loaded(M) of
        {file, File} when is_list(File) -> match_file(M, F, File, ArgTexts);
        _ -> #{status => not_loaded}
    end.

match_file(M, F, File, ArgTexts) ->
    Loaded = try erlang:get_module_info(M, md5) catch _:_ -> undefined end,
    case beam_lib:md5(File) of
        {ok, {M, Loaded}} -> match_forms(M, F, File, ArgTexts);
        {ok, _} -> #{status => stale};
        _ -> #{status => not_loaded}
    end.

match_forms(M, F, File, ArgTexts) ->
    case forms(M, File) of
        {ok, Forms} ->
            Arity = length(ArgTexts),
            Named = [{A1, Cs} || {function, _, F1, A1, Cs} <- Forms,
                                 atom_to_binary(F1, utf8) =:= F],
            case [Cs || {A1, Cs} <- Named, A1 =:= Arity] of
                [Clauses] -> match_clauses(Clauses, ArgTexts);
                _ -> #{status => no_function, arities => lists:usort([A || {A, _} <- Named])}
            end;
        Status -> #{status => Status}
    end.

%% Only the two backends that ship with the toolchain are called (a .beam names its own;
%% another one would be the app's code).
forms(M, File) ->
    case beam_lib:chunks(File, [debug_info]) of
        {ok, {M, [{debug_info, {debug_info_v1, Backend, Data}}]}}
          when Backend =:= elixir_erl; Backend =:= erl_abstract_code ->
            case catch Backend:debug_info(erlang_v1, M, Data, []) of
                {ok, Forms} when is_list(Forms) -> {ok, Forms};
                _ -> no_debug_info
            end;
        _ -> no_debug_info
    end.

match_clauses(Clauses, ArgTexts) ->
    case code:which('Elixir.Code') of
        non_existing -> #{status => no_elixir};
        _ ->
            put(nodes, ?NODES_MAX),
            put(atoms, atoms(Clauses, #{<<"nil">> => nil, <<"true">> => true,
                                        <<"false">> => false})),
            R = make_ref(),
            Values = [value(T, R) || T <- ArgTexts],
            #{status => ok, clauses => [clause(C, Values, R) || C <- Clauses]}
    end.

clause({clause, Anno, Pats, Guards, _Body}, Values, R) ->
    {Results, Bs} = lists:foldl(
                      fun({P, V}, {Acc, Bs0}) ->
                              {Res, Bs1} = m(P, V, Bs0, R),
                              {[Res | Acc], Bs1}
                      end, {[], #{}}, lists:zip(Pats, Values)),
    Args = lists:reverse(Results),
    Guard = case Guards of
                [] -> true;
                _ ->
                    case lists:member(false, Args) of
                        true -> unknown;
                        false -> guards(Guards, Bs, R)
                    end
            end,
    #{line => erl_anno:line(Anno), args => Args, guard => Guard, has_guard => Guards =/= []}.

%% ---------------------------------------------------------------------------------------
%% Values: the printed text as a term. Atoms that exist are atoms; one that does not is
%% {R, atom, Name}; what cannot be read is {R, opaque}; a map printed with `...` holds the
%% key {R, open}; a list printed with `...` ends in an opaque tail.

value(Text, R) ->
    try
        Clean = clean(Text),
        Enc = fun(S, _Meta) -> {ok, {?ENC, S, 0, 0}} end,
        case 'Elixir.Code':string_to_quoted(Clean, [{static_atoms_encoder, Enc},
                                                   {existing_atoms_only, true},
                                                   {columns, false}]) of
            {ok, Ast} -> term(Ast, R);
            _ -> {R, opaque}
        end
    catch
        _:_ -> {R, opaque}
    end.

%% `#Name<...>` (a PID, a function, a custom inspect) would start a comment: it becomes
%% an opaque name. `...}` (a truncated map) becomes a marker key, since `...` may not
%% follow keywords. Strings are copied as they are.
clean(Bin) -> iolist_to_binary(clean(Bin, [])).

clean(<<>>, Acc) -> lists:reverse(Acc);
clean(<<$", Rest/binary>>, Acc) ->
    {Str, After} = string_body(Rest, [$"]),
    clean(After, [Str | Acc]);
clean(<<$#, C, _/binary>> = B, Acc) when C >= $A, C =< $Z ->
    case skip_angle(B) of
        {ok, After} -> clean(After, [atom_to_binary(?OPAQUE) | Acc]);
        error -> throw(unreadable)
    end;
clean(<<$#, _/binary>>, _) -> throw(unreadable);
clean(<<"...", Rest/binary>>, Acc) ->
    case first_non_space(Rest) of
        $} -> clean(Rest, [<<?MORE/binary, ": 0">> | Acc]);
        _ -> clean(Rest, [<<"...">> | Acc])
    end;
clean(<<C, Rest/binary>>, Acc) -> clean(Rest, [C | Acc]).

string_body(<<$\\, C, Rest/binary>>, Acc) -> string_body(Rest, [C, $\\ | Acc]);
string_body(<<$", Rest/binary>>, Acc) -> {lists:reverse([$" | Acc]), Rest};
string_body(<<C, Rest/binary>>, Acc) -> string_body(Rest, [C | Acc]);
string_body(<<>>, _) -> throw(unreadable).

skip_angle(<<$#, Rest/binary>>) ->
    case name_then_angle(Rest) of
        {ok, After} -> angle(After, 1);
        error -> error
    end.

name_then_angle(<<$<, Rest/binary>>) -> {ok, Rest};
name_then_angle(<<C, Rest/binary>>)
  when C >= $A, C =< $Z; C >= $a, C =< $z; C >= $0, C =< $9; C =:= $_; C =:= $. ->
    name_then_angle(Rest);
name_then_angle(_) -> error.

angle(Rest, 0) -> {ok, Rest};
angle(<<"=>", Rest/binary>>, D) -> angle(Rest, D);
angle(<<$", Rest/binary>>, D) ->
    {_, After} = string_body(Rest, []),
    angle(After, D);
angle(<<$#, C, _/binary>> = B, D) when C >= $A, C =< $Z ->
    case skip_angle(B) of
        {ok, After} -> angle(After, D);
        error -> error
    end;
angle(<<$>, Rest/binary>>, D) -> angle(Rest, D - 1);
angle(<<_, Rest/binary>>, D) -> angle(Rest, D);
angle(<<>>, _) -> error.

first_non_space(<<C, Rest/binary>>) when C =:= $\s; C =:= $\n; C =:= $\t -> first_non_space(Rest);
first_non_space(<<C, _/binary>>) -> C;
first_non_space(<<>>) -> eof.

count() ->
    case get(nodes) of
        N when N > 0 -> put(nodes, N - 1);
        _ -> throw(too_large)
    end.

term(Ast, R) ->
    try t(Ast, R)
    catch throw:too_large -> {R, opaque}
    end.

t(X, _) when is_integer(X); is_float(X); is_binary(X) -> count(), X;
t(X, _) when X =:= nil; X =:= true; X =:= false -> count(), X;
t({?ENC, Name, 0, 0}, R) -> count(), atom_or(Name, R);
t({'__aliases__', _, Parts}, R) ->
    count(),
    case alias_name(Parts) of
        {ok, Name} -> atom_or(<<"Elixir.", Name/binary>>, R);
        error -> {R, opaque}
    end;
t(L, R) when is_list(L) -> count(), list(L, R);
t({A, B}, R) -> count(), {t(A, R), t(B, R)};
t({'{}', _, Es}, R) when is_list(Es) -> count(), list_to_tuple([t(E, R) || E <- Es]);
t({'%{}', _, Kvs}, R) when is_list(Kvs) -> count(), map(Kvs, R);
t({'%', _, [Alias, {'%{}', _, Kvs}]}, R) when is_list(Kvs) ->
    count(),
    Map = map(Kvs, R),
    case t(Alias, R) of
        Mod when is_atom(Mod) -> Map#{'__struct__' => Mod};
        Other -> Map#{'__struct__' => Other}
    end;
t({'-', _, [N]}, _) when is_number(N) -> count(), -N;
t({'+', _, [N]}, _) when is_number(N) -> count(), N;
t({'<<>>', _, Parts}, R) when is_list(Parts) ->
    count(),
    case lists:all(fun(P) -> is_binary(P) orelse (is_integer(P) andalso P >= 0 andalso P < 256) end,
                   Parts) of
        true -> iolist_to_binary(Parts);
        false -> {R, opaque}
    end;
t({sigil_c, _, [{'<<>>', _, [S]}, []]}, R) when is_binary(S) ->
    count(),
    case unicode:characters_to_list(S) of
        L when is_list(L) -> L;
        _ -> {R, opaque}
    end;
t(_, R) -> count(), {R, opaque}.

%% A printed atom is the atom only when the clauses name it (a pattern or guard literal);
%% any other can match nothing but a variable, so its name is enough: {R, atom, Name}.
atom_or(Name, R) ->
    case get(atoms) of
        #{Name := A} -> A;
        _ -> {R, atom, Name}
    end.

atoms({atom, _, A}, Acc) when is_atom(A) -> Acc#{atom_to_binary(A, utf8) => A};
atoms(T, Acc) when is_tuple(T) -> atoms(tuple_to_list(T), Acc);
atoms([H | T], Acc) -> atoms(T, atoms(H, Acc));
atoms(_, Acc) -> Acc.

alias_name(Parts) ->
    try {ok, iolist_to_binary(lists:join(<<".">>, [N || {?ENC, N, 0, 0} <- Parts]))}
    catch _:_ -> error
    end.

%% `[a, b | t]` and `[a, ...]`.
list([], _) -> [];
list([{'|', _, [H, T]}], R) -> [t(H, R) | t(T, R)];
list([{'...', _, _}], R) -> {R, opaque};
list([H | T], R) -> [t(H, R) | list(T, R)].

map(Kvs, R) ->
    lists:foldl(fun({{?ENC, Name, 0, 0}, _}, Acc) when Name =:= ?MORE -> Acc#{{R, open} => true};
                   ({K, V}, Acc) -> Acc#{t(K, R) => t(V, R)};
                   (_, Acc) -> Acc#{{R, open} => true}
                end, #{}, Kvs).

%% ---------------------------------------------------------------------------------------
%% Patterns, three-valued: true, false or unknown (an opaque part decides it).

m({var, _, '_'}, _, Bs, _) -> {true, Bs};
m({var, _, V}, X, Bs, R) ->
    case Bs of
        #{V := Y} -> {eq(X, Y, R), Bs};
        _ -> {true, Bs#{V => X}}
    end;
m({match, _, A, B}, X, Bs, R) ->
    {Ra, Bs1} = m(A, X, Bs, R),
    {Rb, Bs2} = m(B, X, Bs1, R),
    {and3(Ra, Rb), Bs2};
m(_, {R, opaque}, Bs, R) -> {unknown, Bs};
m({atom, _, A}, X, Bs, _) -> {X =:= A, Bs};
m({integer, _, I}, X, Bs, _) -> {X =:= I, Bs};
m({char, _, I}, X, Bs, _) -> {X =:= I, Bs};
m({float, _, F}, X, Bs, _) -> {is_float(X) andalso X == F, Bs};
m({string, _, S}, X, Bs, R) -> {eq(X, S, R), Bs};
m({nil, _}, X, Bs, _) -> {X =:= [], Bs};
m({op, _, '-', {integer, _, I}}, X, Bs, _) -> {X =:= -I, Bs};
m({op, _, '-', {float, _, F}}, X, Bs, _) -> {is_float(X) andalso X == -F, Bs};
m({cons, _, H, T}, [XH | XT], Bs, R) ->
    {Rh, Bs1} = m(H, XH, Bs, R),
    {Rt, Bs2} = m(T, XT, Bs1, R),
    {and3(Rh, Rt), Bs2};
m({cons, _, _, _}, _, Bs, _) -> {false, Bs};
m({tuple, _, Ps}, X, Bs, R) when is_tuple(X) ->
    case top_marker(X, R) orelse tuple_size(X) =/= length(Ps) of
        true -> {false, Bs};
        false -> all(Ps, tuple_to_list(X), Bs, R)
    end;
m({tuple, _, _}, _, Bs, _) -> {false, Bs};
m({map, _, Fields}, X, Bs, R) when is_map(X) ->
    Open = maps:is_key({R, open}, X),
    lists:foldl(
      fun(_, {false, _} = Acc) -> Acc;
         ({map_field_exact, _, K, P}, {Acc, Bs0}) ->
              case ge(K, Bs0, R) of
                  {v, Key} ->
                      case maps:find(Key, X) of
                          {ok, Y} ->
                              {Res, Bs1} = m(P, Y, Bs0, R),
                              {and3(Acc, Res), Bs1};
                          error when Open -> {and3(Acc, unknown), Bs0};
                          error -> {false, Bs0}
                      end;
                  _ -> {and3(Acc, unknown), Bs0}
              end;
         (_, {Acc, Bs0}) -> {and3(Acc, unknown), Bs0}
      end, {true, Bs}, Fields);
m({map, _, _}, _, Bs, _) -> {false, Bs};
m({bin, _, Elems}, X, Bs, R) when is_binary(X) -> bin(Elems, X, Bs, R);
m({bin, _, _}, _, Bs, _) -> {false, Bs};
m(_, _, Bs, _) -> {unknown, Bs}.

all(Ps, Xs, Bs, R) ->
    lists:foldl(fun(_, {false, _} = Acc) -> Acc;
                   ({P, X}, {Acc, Bs0}) ->
                        {Res, Bs1} = m(P, X, Bs0, R),
                        {and3(Acc, Res), Bs1}
                end, {true, Bs}, lists:zip(Ps, Xs)).

%% Binary patterns: literal byte segments, then at most a final `binary` rest.
bin([], <<>>, Bs, _) -> {true, Bs};
bin([], _, Bs, _) -> {false, Bs};
bin([{bin_element, _, {string, _, S}, default, default} | Rest], X, Bs, R) ->
    case lists:all(fun(C) -> is_integer(C) andalso C >= 0 andalso C < 256 end, S) of
        true ->
            Lit = list_to_binary(S),
            N = byte_size(Lit),
            case X of
                <<Lit:N/binary, After/binary>> -> bin(Rest, After, Bs, R);
                _ -> {false, Bs}
            end;
        false -> {unknown, Bs}
    end;
bin([{bin_element, _, {integer, _, I}, default, default} | Rest], X, Bs, R) ->
    case X of
        <<I, After/binary>> -> bin(Rest, After, Bs, R);
        _ -> {false, Bs}
    end;
bin([{bin_element, _, V, default, [T]}], X, Bs, R) when T =:= binary; T =:= bits; T =:= bytes ->
    m(V, X, Bs, R);
bin(_, _, Bs, _) -> {unknown, Bs}.

eq(X, Y, R) ->
    case marker(X, R) orelse marker(Y, R) of
        false -> X =:= Y;
        true -> unknown
    end.

and3(false, _) -> false;
and3(_, false) -> false;
and3(true, true) -> true;
and3(_, _) -> unknown.

%% Whether a term holds a marker (opaque part, unknown atom, open map).
marker({R, opaque}, R) -> true;
marker({R, atom, _}, R) -> true;
marker({R, open}, R) -> true;
marker(T, R) when is_tuple(T) -> lists:any(fun(E) -> marker(E, R) end, tuple_to_list(T));
marker([H | T], R) -> marker(H, R) orelse marker(T, R);
marker(M, R) when is_map(M) ->
    maps:fold(fun(K, V, Acc) -> Acc orelse marker(K, R) orelse marker(V, R) end, false, M);
marker(_, _) -> false.

%% Whether a term holds a part that is not known (opaque, or a map printed with `...`).
vague({R, opaque}, R) -> true;
vague({R, open}, R) -> true;
vague(T, R) when is_tuple(T) -> lists:any(fun(E) -> vague(E, R) end, tuple_to_list(T));
vague([H | T], R) -> vague(H, R) orelse vague(T, R);
vague(M, R) when is_map(M) ->
    maps:fold(fun(K, V, Acc) -> Acc orelse vague(K, R) orelse vague(V, R) end, false, M);
vague(_, _) -> false.

%% ---------------------------------------------------------------------------------------
%% Guards: `;`-separated alternatives of `,`-separated tests. A test that raises makes
%% its alternative false, as in the VM.

guards(Alts, Bs, R) ->
    lists:foldl(fun(_, true) -> true;
                   (Alt, Acc) ->
                        case alt(Alt, Bs, R) of
                            true -> true;
                            false -> Acc;
                            unknown -> unknown
                        end
                end, false, Alts).

alt(Tests, Bs, R) ->
    lists:foldl(fun(_, false) -> false;
                   (E, Acc) -> and3(Acc, truth(ge(E, Bs, R)))
                end, true, Tests).

truth({v, true}) -> true;
truth({v, _}) -> false;
truth(fail) -> false;
truth(unknown) -> unknown.

%% {v, Term} | unknown | fail
ge({var, _, V}, Bs, _) ->
    case Bs of
        #{V := X} -> {v, X};
        _ -> unknown
    end;
ge({atom, _, A}, _, _) -> {v, A};
ge({integer, _, I}, _, _) -> {v, I};
ge({char, _, I}, _, _) -> {v, I};
ge({float, _, F}, _, _) -> {v, F};
ge({string, _, S}, _, _) -> {v, S};
ge({nil, _}, _, _) -> {v, []};
ge({bin, _, Elems}, _, _) ->
    case [S || {bin_element, _, {string, _, S}, default, default} <- Elems] of
        Ss when length(Ss) =:= length(Elems) ->
            try {v, list_to_binary(Ss)} catch _:_ -> unknown end;
        _ -> unknown
    end;
ge({cons, _, H, T}, Bs, R) -> build(fun([X, Y]) -> [X | Y] end, [H, T], Bs, R);
ge({tuple, _, Es}, Bs, R) -> build(fun list_to_tuple/1, Es, Bs, R);
ge({op, _, 'andalso', A, B}, Bs, R) ->
    case ge(A, Bs, R) of
        {v, false} -> {v, false};
        {v, true} -> ge(B, Bs, R);
        {v, _} -> fail;
        fail -> fail;
        unknown ->
            case ge(B, Bs, R) of
                {v, false} -> {v, false};
                _ -> unknown
            end
    end;
ge({op, _, 'orelse', A, B}, Bs, R) ->
    case ge(A, Bs, R) of
        {v, true} -> {v, true};
        {v, false} -> ge(B, Bs, R);
        {v, _} -> fail;
        fail -> fail;
        unknown ->
            case ge(B, Bs, R) of
                {v, true} -> {v, true};
                _ -> unknown
            end
    end;
ge({op, _, Op, A}, Bs, R) -> call(Op, [A], Bs, R);
ge({op, _, Op, A, B}, Bs, R) -> call(Op, [A, B], Bs, R);
ge({call, _, {remote, _, {atom, _, erlang}, {atom, _, F}}, Args}, Bs, R) -> call(F, Args, Bs, R);
%% Erlang source writes guard BIFs as local calls (they are auto-imported).
ge({call, _, {atom, _, F}, Args}, Bs, R) -> call(F, Args, Bs, R);
ge(_, _, _) -> unknown.

build(Make, Es, Bs, R) ->
    case args(Es, Bs, R) of
        {ok, Vs} -> {v, Make(Vs)};
        Other -> Other
    end.

args(Es, Bs, R) ->
    lists:foldr(fun(_, fail) -> fail;
                   (E, Acc) ->
                        case {ge(E, Bs, R), Acc} of
                            {fail, _} -> fail;
                            {unknown, _} -> unknown;
                            {{v, _}, unknown} -> unknown;
                            {{v, V}, {ok, Vs}} -> {ok, [V | Vs]}
                        end
                end, {ok, []}, Es).

call(F, Es, Bs, R) ->
    Arity = length(Es),
    case allowed(F, Arity) of
        false -> unknown;
        true ->
            case args(Es, Bs, R) of
                {ok, Vs} -> apply_guard(F, Vs, R);
                Other -> Other
            end
    end.

allowed(F, A) ->
    erl_internal:guard_bif(F, A) orelse erl_internal:type_test(F, A)
        orelse erl_internal:arith_op(F, A) orelse erl_internal:comp_op(F, A)
        orelse erl_internal:bool_op(F, A).

%% A type test on a value that is itself a marker: an unknown atom is an atom; an opaque
%% value could be anything. A container with a marker inside still has its type.
apply_guard(F, [{R, atom, _}], R) ->
    case erl_internal:type_test(F, 1) of
        true -> {v, F =:= is_atom};
        false -> unknown
    end;
apply_guard(F, [X, Y], R) when F =:= '=:='; F =:= '=='; F =:= '=/='; F =:= '/=' ->
    %% An atom the clauses do not name is compared by name (a guard BIF may return one).
    Same = F =:= '=:=' orelse F =:= '==',
    case {top_marker(X, R), top_marker(Y, R)} of
        {false, false} -> plain(F, [X, Y], R);
        _ ->
            case {X, Y} of
                {{R, atom, A}, {R, atom, B}} -> {v, (A =:= B) =:= Same};
                {{R, atom, _}, _} -> unknown_atom_vs(X, Y, Same, R);
                {_, {R, atom, _}} -> unknown_atom_vs(Y, X, Same, R);
                _ -> unknown
            end
    end;
apply_guard(F, Vs, R) -> plain(F, Vs, R).

unknown_atom_vs({R, atom, Name}, Other, Same, R) when is_atom(Other) ->
    {v, (atom_to_binary(Other, utf8) =:= Name) =:= Same};
unknown_atom_vs(_, Other, Same, R) ->
    case marker(Other, R) of
        true -> unknown;
        false -> {v, not Same}
    end.

%% A BIF runs on values it sees exactly: no opaque part, no open map, no marker as an
%% argument itself. An atom the clauses do not name may sit inside one (its marker is a
%% distinct term, so sizes, keys and equality are exact), but not for an ordering.
plain(F, [X | Rest] = Vs, R) ->
    Typed = erl_internal:type_test(F, length(Rest) + 1)
        andalso Rest =:= [] andalso not top_marker(X, R)
        andalso F =/= is_record,
    Order = lists:member(F, ['<', '>', '=<', '>=']),
    Exact = not lists:any(fun(V) ->
                                  top_marker(V, R) orelse vague(V, R)
                                      orelse (Order andalso marker(V, R))
                          end, Vs),
    case Typed orelse Exact of
        true ->
            try {v, erlang:apply(erlang, F, Vs)}
            catch _:_ -> fail
            end;
        false -> unknown
    end;
plain(_, [], _) -> unknown.

top_marker({R, opaque}, R) -> true;
top_marker({R, atom, _}, R) -> true;
top_marker(_, _) -> false.
