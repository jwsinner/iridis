%% Debugger line tables (DBG-02, ADR 0492, ADR 0522).
%%
%% `code:get_debug_info/1` lists a module's `debug_line` entries (line, variables in
%% registers, frame size, calls) in code order, without saying which function each belongs
%% to; one source line can hold several (a function and the one-line fun inside it). The
%% disassembly of the loaded binary lists each function's `debug_line` instructions with
%% the same indices, so zipping the two gives the exact table
%% `{Function, Arity, Line} => [Entry]`. If the two disagree, every entry is filed under
%% `{any, any, Line}` and lookups are marked approximate.
%%
%% Also here, from the module's abstract forms: each function's line extent (to move a
%% breakpoint on a non-breakable line to the next breakable line of the same function) and
%% the lines of capture funs (`&Map.get(&1, id)`, where the compiler's `_1` is `&1`).
%%
%% One adapter per OTP major for the `get_debug_info` shape (`entries/2`). Plain Erlang;
%% compiled with OTP 27 like the rest of the helper, called only on OTP 29+.
-module(iridis_dbg_table).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([build/2, lookup/4, analyse/1, resolve/3, parent/1, in_family/2, capture_line/3,
         def_of/2, family_lines/2, refs_at/2, lines/2, generated_by/2]).

-type entry() :: #{vars := [{binary(), term()}], frame_size := non_neg_integer() | none,
                   calls := list()}.
-type table() :: #{exact := boolean(), lines := #{{atom(), arity() | any, pos_integer()} => [entry()]}}.

-export_type([table/0]).

%% ---------------------------------------------------------------------------------------
%% The exact table

%% `M` is loaded from `Bin` (the instrumented binary).
-spec build(module(), binary()) -> table().
build(M, Bin) ->
    Entries = entries(erlang:system_info(otp_release), M),
    Owners = try owners(Bin) catch _:_ -> error end,
    case Owners of
        Os when is_list(Os), length(Os) =:= length(Entries) ->
            Lines = lists:foldl(
                      fun({{_, {F, A}}, {Ln, E}}, Acc) -> add({F, A, Ln}, E, Acc) end,
                      #{}, lists:zip(Os, Entries)),
            #{exact => true, lines => Lines};
        _ ->
            Lines = lists:foldl(fun({Ln, E}, Acc) -> add({any, any, Ln}, E, Acc) end,
                                #{}, Entries),
            #{exact => false, lines => Lines}
    end.

add(K, E, Acc) ->
    maps:update_with(K, fun(Es) -> Es ++ [E] end, [E], Acc).

%% OTP 29: `[{Line, #{vars, frame_size, calls}}]`. Unknown shapes give no entries, so the
%% stop still shows frames, without variables.
entries("29", M) -> entries_29(M);
entries(_, M) -> entries_29(M).

entries_29(M) ->
    case ?TRY(code:get_debug_info(M)) of
        L when is_list(L) ->
            [{Ln, norm(I)} || {Ln, I} <- L, is_integer(Ln), is_map(I)];
        _ ->
            []
    end.

norm(I) ->
    #{vars => [V || {N, _} = V <- maps:get(vars, I, []), is_binary(N)],
      frame_size => maps:get(frame_size, I, none),
      calls => maps:get(calls, I, [])}.

%% Each `debug_line` instruction of kind `line`, with its function, ordered by index.
owners(Bin) ->
    {beam_file, _, _, _, _, Funs} = beam_disasm:file(Bin),
    lists:keysort(1, [{Idx, {F, A}} || {function, F, A, _, Is} <- Funs,
                                       {debug_line, {atom, line}, _, Idx, _} <- Is]).

%% The entry for a stop or a frame. `Slots` is the frame's Y-slot count (or `none` for the
%% top function when it has no frame) and `XCount` the X registers saved at the breakpoint:
%% when one line has several entries in the same function, the one whose frame size and
%% registers fit is chosen. Returns {Entry, Exact} or none.
-spec lookup(table(), {atom(), atom(), arity()}, pos_integer(), {term(), non_neg_integer()}) ->
          {entry(), boolean()} | none.
lookup(#{exact := Exact, lines := Lines}, {_, F, A}, Line, Fit) ->
    Key = case Exact of
              true -> {F, A, Line};
              false -> {any, any, Line}
          end,
    case maps:find(Key, Lines) of
        {ok, [E]} -> {E, Exact};
        {ok, Es} -> {best(Es, Fit), false};
        error -> none
    end.

best(Es, {Slots, XCount}) ->
    Fits = [E || E <- Es, fits(E, Slots, XCount)],
    case Fits of
        [E | _] -> E;
        [] -> hd(Es)
    end.

fits(#{frame_size := FS, vars := Vs}, Slots, XCount) ->
    (FS =:= Slots orelse Slots =:= any)
        andalso lists:all(fun({_, {x, N}}) -> N < XCount;
                             (_) -> true
                          end, Vs).

%% ---------------------------------------------------------------------------------------
%% Function extents and capture funs, from the abstract forms

%% #{extents => #{{F, A} => {Lo, Hi}}, captures => #{{F, A} => [{Lo, Hi}]},
%%   refs => #{Line => [Ref]}}
%%
%% `refs` are what a step into a line may enter besides the calls the debug info lists
%% (DBG-04, ADR 0561): funs named on the line (`&helper/1`, `&Mod.f/1`), variables passed to
%% calls (their runtime value may be a fun another process runs), and GenServer calls with
%% their server argument.
%%   Ref ::= {local_fun, F, A} | {remote_fun, M, F, A} | {var, Name :: binary()}
%%         | {gen_call, {atom, atom()} | {var, binary()} | other}
-spec analyse([erl_parse:abstract_form()]) -> map().
analyse(Forms) ->
    lists:foldl(
      fun({function, Anno, F, A, Clauses}, #{extents := E, captures := C, refs := R} = Acc) ->
              Lo = line(Anno),
              Hi = max_line(Clauses, Lo),
              Caps = captures(Clauses, []),
              Acc#{extents := E#{{F, A} => {Lo, Hi}},
                   captures := case Caps of
                                   [] -> C;
                                   _ -> C#{{F, A} => Caps}
                               end,
                   refs := refs(Clauses, R)};
         (_, Acc) ->
              Acc
      end, #{extents => #{}, captures => #{}, refs => #{}}, Forms).

refs({call, Anno, Callee, Args} = T, Acc0) when is_list(Args) ->
    Acc = case own_line(Anno) of
              0 ->
                  Acc0;
              L ->
                  Acc1 = case gen_call(Callee, Args) of
                             {ok, Server} -> add_ref(L, {gen_call, Server}, Acc0);
                             none -> Acc0
                         end,
                  lists:foldl(fun({var, _, V}, A) when is_atom(V), V =/= '_' ->
                                      add_ref(L, {var, atom_to_binary(V, utf8)}, A);
                                 (_, A) -> A
                              end, Acc1, Args)
          end,
    refs(tuple_to_list(T), Acc);
refs({'fun', Anno, {function, F, A}}, Acc) when is_atom(F), is_integer(A) ->
    add_ref(own_line(Anno), {local_fun, F, A}, Acc);
refs({'fun', Anno, {function, {atom, _, M}, {atom, _, F}, {integer, _, A}}}, Acc) ->
    add_ref(own_line(Anno), {remote_fun, M, F, A}, Acc);
refs(T, Acc) when is_tuple(T) -> refs(tuple_to_list(T), Acc);
refs([H | T], Acc) -> refs(T, refs(H, Acc));
refs(_, Acc) -> Acc.

gen_call({remote, _, {atom, _, M}, {atom, _, call}}, [Server | Rest])
  when (M =:= 'Elixir.GenServer' orelse M =:= gen_server), length(Rest) =< 2 ->
    {ok, case Server of
             {atom, _, Name} -> {atom, Name};
             {var, _, V} when is_atom(V) -> {var, atom_to_binary(V, utf8)};
             _ -> other
         end};
gen_call(_, _) ->
    none.

%% This file's line of an annotation (0 for code a macro brought from another file).
own_line(Anno) ->
    case is_anno(Anno) andalso ?TRY(erl_anno:file(Anno)) =:= undefined of
        true -> line(Anno);
        false -> 0
    end.

add_ref(0, _, Acc) -> Acc;
add_ref(L, Ref, Acc) ->
    maps:update_with(L, fun(Rs) -> case lists:member(Ref, Rs) of
                                       true -> Rs;
                                       false -> [Ref | Rs]
                                   end
                        end, [Ref], Acc).

line(Anno) ->
    case ?TRY(erl_anno:line(Anno)) of
        L when is_integer(L), L > 0 -> L;
        _ -> 0
    end.

%% Code a macro brought from another file (`location: :keep`) carries that file in its
%% annotation; its lines are not this file's and do not widen the extent. The annotation
%% itself is not walked: a `{Line, Column}` pair's column is not a line (DBG-06).
max_line(T, M) when is_tuple(T), tuple_size(T) >= 2 ->
    A = element(2, T),
    case is_anno(A) of
        true ->
            M1 = case ?TRY(erl_anno:file(A)) =:= undefined of
                     true -> max(M, line(A));
                     false -> M
                 end,
            max_line(tl(tl(tuple_to_list(T))), M1);
        false ->
            max_line(tl(tuple_to_list(T)), M)
    end;
max_line([H | T], M) -> max_line(T, max_line(H, M));
max_line(_, M) -> M.

is_anno(A) when is_integer(A) -> true;
is_anno({L, C}) when is_integer(L), is_integer(C) -> true;
is_anno(A) when is_list(A) -> lists:keymember(location, 1, A);
is_anno(_) -> false.

%% Elixir compiles `&Map.get(&1, id)` to `fun(_1) -> ... end`: one clause whose parameters
%% are exactly `_1.._K`. Inside such a fun, `_N` is `&N`.
captures({'fun', Anno, {clauses, [{clause, _, Ps, [], Body}]}} = T, Acc) when Ps =/= [] ->
    Acc1 = case is_capture(Ps, 1) of
               true -> [{line(Anno), max_line(Body, line(Anno))} | Acc];
               false -> Acc
           end,
    captures(tuple_to_list(T), Acc1);
captures(T, Acc) when is_tuple(T) -> captures(tuple_to_list(T), Acc);
captures([H | T], Acc) -> captures(T, captures(H, Acc));
captures(_, Acc) -> Acc.

is_capture([], _) -> true;
is_capture([{var, _, V} | Rest], N) ->
    case atom_to_list(V) of
        [$_ | Digits] ->
            case ?TRY(list_to_integer(Digits)) of
                N -> is_capture(Rest, N + 1);
                _ -> false
            end;
        _ -> false
    end;
is_capture(_, _) -> false.

%% Is `Line` of the (lifted) function `F/A` inside a capture fun?
-spec capture_line(map(), {atom(), arity()}, pos_integer()) -> boolean().
capture_line(#{captures := C}, FA, Line) ->
    case parent(FA) of
        {fn, {Name, Arity}} ->
            lists:any(fun({Lo, Hi}) -> Line >= Lo andalso Line =< Hi end,
                      lists:append([Rs || {F, A} := Rs <- C, A =:= Arity,
                                          atom_to_list(F) =:= Name]));
        _ ->
            false
    end;
capture_line(_, _, _) ->
    false.

%% '-get_product!/1-fun-0-' -> {fn, {"get_product!", 1}} (the parent's name as text: the
%% helper never creates or looks up atoms from strings); other names -> def.
-spec parent({atom(), arity()}) -> {fn, {string(), arity()}} | def.
parent({F, _A}) ->
    case atom_to_list(F) of
        [$- | Rest] ->
            case string:split(Rest, "-fun-", trailing) of
                [Head, _N] ->
                    case string:split(Head, "/", trailing) of
                        [Name, Ar] ->
                            case ?TRY(list_to_integer(Ar)) of
                                Arity when is_integer(Arity) -> {fn, {Name, Arity}};
                                _ -> def
                            end;
                        _ -> def
                    end;
                _ -> def
            end;
        _ ->
            def
    end.

%% Is FA the function Of itself, or a fun lifted out of it?
-spec in_family({atom(), arity()}, {atom(), arity()}) -> boolean().
in_family(FA, FA) -> true;
in_family(FA, {OfF, OfA}) -> parent(FA) =:= {fn, {atom_to_list(OfF), OfA}}.

%% The source function a function belongs to: itself, or the function a fun was lifted out
%% of (when `ByFun` has it).
-spec def_of({atom(), arity()}, map()) -> {atom(), arity()}.
def_of(FA, ByFun) ->
    case parent(FA) of
        {fn, {Name, Ar}} ->
            case [D || {F, A} = D <- maps:keys(ByFun), A =:= Ar, atom_to_list(F) =:= Name] of
                [D | _] -> D;
                [] -> FA
            end;
        def ->
            FA
    end.

%% The breakable lines of source function `Def` and of every fun lifted out of it, as
%% {AllLines, FunLines} (FunLines: those in lifted funs only). `ByFun` is
%% `erl_debugger:breakpoints(M)`'s map.
-spec family_lines({atom(), arity()}, map()) -> {[pos_integer()], [pos_integer()]}.
family_lines(Def, ByFun0) ->
    ByFun = source_lines(ByFun0),
    lists:foldl(fun({FA, Ls}, {All, Funs}) ->
                        case in_family(FA, Def) of
                            false -> {All, Funs};
                            true when FA =:= Def -> {maps:keys(Ls) ++ All, Funs};
                            true -> {maps:keys(Ls) ++ All, maps:keys(Ls) ++ Funs}
                        end
                end, {[], []}, maps:to_list(ByFun)).

%% The step-into references the forms name on `Line` (see analyse/1).
-spec refs_at(map(), pos_integer()) -> list().
refs_at(#{refs := R}, Line) -> maps:get(Line, R, []);
refs_at(_, _) -> [].

%% ---------------------------------------------------------------------------------------
%% Breakpoint line resolution

next_line(_Line, [], _ByFun) ->
    {unverified, no_code_at_or_after_line};
next_line(Line, [Inner | Outer], ByFun) ->
    Family = [FA || FA <- maps:keys(ByFun), in_family(FA, Inner)],
    Later = lists:usort([L || FA <- Family, L <- maps:keys(maps:get(FA, ByFun)), L > Line]),
    case Later of
        [Next | _] ->
            {moved, Next, lists:sort([FA || FA := Ls <- ByFun, maps:is_key(Next, Ls)])};
        [] ->
            next_line(Line, Outer, ByFun)
    end.

%% `ByFun` is `erl_debugger:breakpoints(M)`'s map. A breakable `Line` is verified (every
%% function that has it, a function and its one-line fun alike, is enabled by one
%% `erl_debugger:breakpoint/3`). Otherwise the line moves to the next breakable line of the
%% innermost source function whose extent holds it, lifted funs included, as JetBrains
%% does; else it is unverified with the reason.
-spec resolve(pos_integer(), #{{atom(), arity()} => #{pos_integer() => boolean()}}, map()) ->
          {verified | moved, pos_integer(), [{atom(), arity()}]} | {unverified, atom()}.
resolve(Line, ByFun0, Analysis) ->
    ByFun = source_lines(ByFun0),
    Here = [FA || FA := Ls <- ByFun, maps:is_key(Line, Ls)],
    case Here of
        [_ | _] ->
            {verified, Line, lists:sort(Here)};
        [] ->
            Extents = maps:get(extents, Analysis, #{}),
            Holding = lists:sort([{Hi - Lo, FA} || FA := {Lo, Hi} <- Extents,
                                                    Line >= Lo, Line =< Hi]),
            case Holding of
                [] ->
                    {unverified, not_in_function};
                _ ->
                    %% Innermost first; a wrapper at the same lines (Phoenix components'
                    %% `header/1` around `header (overridable 1)`) has nothing after them.
                    next_line(Line, [FA || {_, FA} <- Holding], ByFun)
            end
    end.

%% ---------------------------------------------------------------------------------------
%% The breakable-line table (DBG-06, ADR 0875)

%% Every breakable source line of the module, in order: the functions that hold it (a
%% source function and the funs lifted out of it), what made it breakable (`line`, the
%% compiler's; `stage`, `clause`, `body`, `condition`, `element`, `branch`:
%% iridis_dbg_lines'), a pipeline stage's label, and the macro when only code a macro
%% generated holds it.
-spec lines(map(), map()) -> [map()].
lines(ByFun0, Analysis) ->
    ByFun = source_lines(ByFun0),
    Add = fun(FA) -> fun(L, A) -> maps:update_with(L, fun(Fs) -> [FA | Fs] end, [FA], A) end end,
    ByLine = lists:foldl(fun({FA, Ls}, Acc) -> lists:foldl(Add(FA), Acc, maps:keys(Ls)) end,
                         #{}, maps:to_list(ByFun)),
    Pipes = maps:get(pipes, Analysis, #{}),
    [line_entry(L, lists:sort(Fs), Analysis, Pipes) || {L, Fs} <- lists:sort(maps:to_list(ByLine))].

line_entry(L, Fs, Analysis, Pipes) ->
    Defs = lists:usort([def_name(FA) || FA <- Fs]),
    Kind = case [K || D <- Defs, K <- [iridis_dbg_lines:kind_at(Analysis, D, L)], K =/= none] of
               [K | _] -> K;
               [] -> line
           end,
    Base = #{line => L, functions => Fs, kind => Kind},
    B1 = case Kind of
             stage ->
                 case [Lbl || D <- Defs,
                              #{line := SL, label := Lbl, stage := I}
                                  <- maps:values(maps:get(D, Pipes, #{})),
                              SL =:= L, I > 0] of
                     [Lbl | _] -> Base#{label => Lbl};
                     [] -> Base
                 end;
             _ ->
                 Base
         end,
    case generated_by(Fs, Analysis) of
        undefined -> B1;
        G -> B1#{generated => G}
    end.

%% {Name, Arity} of the source function FA belongs to, the name as a binary.
def_name(FA) ->
    case parent(FA) of
        {fn, {Name, Ar}} -> {unicode:characters_to_binary(Name), Ar};
        def -> {atom_to_binary(element(1, FA), utf8), element(2, FA)}
    end.

%% #{macro, line} when every function in Fs was defined by a macro (iridis_dbg_compile's
%% `generated`, ADR 0570), else undefined.
-spec generated_by([{atom(), arity()}], map()) -> map() | undefined.
generated_by([], _) ->
    undefined;
generated_by(Fs, Analysis) ->
    Gen = maps:get(generated, Analysis, #{}),
    case [maps:get(def_name(FA), Gen, none) || FA <- Fs] of
        [#{macro := Mac} = G | Rest] ->
            case lists:all(fun(#{macro := M2}) -> M2 =:= Mac; (_) -> false end, Rest) of
                true -> maps:with([macro, line], G);
                false -> undefined
            end;
        _ ->
            undefined
    end.

%% Without the raise points (DBG-07, iridis_dbg_beam:rewrite/1): lines past the source's,
%% never a breakpoint's or a step's.
source_lines(ByFun) ->
    maps:map(fun(_, Ls) -> maps:filter(fun(L, _) -> not iridis_dbg_beam:is_raise_line(L) end, Ls)
             end, ByFun).
