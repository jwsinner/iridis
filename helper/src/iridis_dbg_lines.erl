%% Elixir line fidelity on the debug copy (DBG-06; ADRs 0870-0876).
%%
%% Runs on an Elixir module's Erlang forms before the break-on-raise rewrite and the
%% compiler's `sys_coverage:beam_debug_info/1`, which puts a `debug_line` before each body
%% expression and call argument whose line is new in its clause. The pass changes no
%% evaluation, only where those lines go:
%%
%%   * Pipeline stages (ADR 0871): `a |> f() |> g(x)` arrives as `g(f(a), x)`; a call (or a
%%     `case`) whose first argument starts before it in the source is a stage. A chain of
%%     stages becomes a block that binds the head and each stage's result to a temporary
%%     (`_iridis@pN`, hidden like the compiler's own variables) and returns the last one.
%%     Arguments are still evaluated left to right, so the order is the original's; each
%%     stage on its own line gets its own line, in pipeline order, and the stop at a stage
%%     shows the value going into it. `analyse` maps the temporaries to their stage.
%%   * Clause heads (ADR 0872): a clause whose body starts on a later line gets a marker at
%%     its head line (`case`, `receive`, `try`, `with ... else`, a multi-clause `fn`), so a
%%     breakpoint there stops when that clause is taken.
%%   * Bodies whose first expression is a literal (`:ok`, `nil`) carry the line of the
%%     construct around them in the forms (Elixir literals have no metadata). Their real
%%     line comes from the source file (ADR 0873): parsed only when a module has such a
%%     body, matched by the exact position of the clause's `->`, of the `def`'s name, or of
%%     an `if`/`unless`; a source that no longer matches gives no marker.
%%   * A pair or a list (no position of its own in Elixir's AST) takes its first element's
%%     line when that is later, a tuple whose annotation is its parent's (or line 0) too; a
%%     `case` scrutinee (`cond` and `if` conditions, comprehension filters), elements of
%%     tuples, lists and maps that start on a later line are wrapped in a block, so they
%%     get their own line; `x =` above a `case`, `cond`, `if` or `receive` takes its line
%%     (ADR 0874).
%%
%% Markers are `generated` atoms in a body: the compiler drops them and keeps the line.
%% Patterns and guards are never touched. Code a macro brought from another file
%% (`location: :keep`, after a `-file` attribute) is left as it is. Plain Erlang, OTP only
%% (ADR 0526); compiled with OTP 27 like the rest of the helper, used only on OTP 29+.
-module(iridis_dbg_lines).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([rewrite/2, stage/1, kind_at/3]).

%% Stage temporaries per source function: literal atoms, so no atom is made at run time.
-define(PIPE_VARS,
        ['_iridis@p1', '_iridis@p2', '_iridis@p3', '_iridis@p4', '_iridis@p5', '_iridis@p6',
         '_iridis@p7', '_iridis@p8', '_iridis@p9', '_iridis@p10', '_iridis@p11', '_iridis@p12',
         '_iridis@p13', '_iridis@p14', '_iridis@p15', '_iridis@p16', '_iridis@p17', '_iridis@p18',
         '_iridis@p19', '_iridis@p20', '_iridis@p21', '_iridis@p22', '_iridis@p23', '_iridis@p24',
         '_iridis@p25', '_iridis@p26', '_iridis@p27', '_iridis@p28', '_iridis@p29', '_iridis@p30',
         '_iridis@p31', '_iridis@p32', '_iridis@p33', '_iridis@p34', '_iridis@p35', '_iridis@p36',
         '_iridis@p37', '_iridis@p38', '_iridis@p39', '_iridis@p40', '_iridis@p41', '_iridis@p42',
         '_iridis@p43', '_iridis@p44', '_iridis@p45', '_iridis@p46', '_iridis@p47', '_iridis@p48',
         '_iridis@p49', '_iridis@p50', '_iridis@p51', '_iridis@p52', '_iridis@p53', '_iridis@p54',
         '_iridis@p55', '_iridis@p56', '_iridis@p57', '_iridis@p58', '_iridis@p59', '_iridis@p60',
         '_iridis@p61', '_iridis@p62', '_iridis@p63', '_iridis@p64']).
%% A source file larger than this is not parsed (literal bodies keep the forms' lines).
-define(MAX_SOURCE, 4194304).

-record(s, {
          %% Free temporaries of the current source function.
          pool = [] :: [atom()],
          %% The current source function, as iridis_dbg_vars names it ({Name, Arity}).
          def = undefined,
          %% #{Def => #{VarName => Stage}}.
          pipes = #{} :: map(),
          %% #{{Def, Line} => Kind}: what the pass made breakable on a line.
          kinds = #{} :: map(),
          %% The source index: {lazy, Path} | none | map().
          src = none,
          %% Statistics for the measurements: stages, heads, literal bodies, wrapped.
          n = #{stages => 0, heads => 0, bodies => 0, wrapped => 0} :: map()
         }).

%% ---------------------------------------------------------------------------------------
%% Entry

%% rewrite(Forms, Source) -> {Forms1, #{pipes, kinds, counts}}; Source is the module's
%% source path (a binary) or undefined. Never fails: a function whose rewrite fails keeps
%% its forms.
-spec rewrite([erl_parse:abstract_form()], binary() | undefined) -> {list(), map()}.
rewrite(Forms, Source) ->
    Src = case Source of
              B when is_binary(B), byte_size(B) > 0 -> {lazy, B};
              _ -> none
          end,
    {Out, S} = forms(Forms, main_file(Forms), on, #s{src = Src}, []),
    {Out, #{pipes => S#s.pipes, kinds => S#s.kinds, counts => S#s.n}}.

main_file([{attribute, _, file, {F, _}} | _]) -> F;
main_file([_ | T]) -> main_file(T);
main_file([]) -> undefined.

%% Functions after a `-file` attribute for another file are a macro's (`location: :keep`):
%% left as they are, as sys_coverage leaves them.
forms([{attribute, _, file, {F, _}} = A | T], Main, _Sw, S, Acc) ->
    forms(T, Main, case F =:= Main of true -> on; false -> off end, S, [A | Acc]);
forms([{function, A, Name, Ar, Cs} = Fn | T], Main, on, S0, Acc) ->
    S1 = S0#s{pool = ?PIPE_VARS, def = def_key(Name, Ar)},
    {Fn1, S} = try
                   {Cs1, Sx} = lists:mapfoldl(fun fclause/2, S1, Cs),
                   {{function, A, Name, Ar, Cs1}, Sx}
               catch
                   _:_ -> {Fn, S0}
               end,
    forms(T, Main, on, S, [Fn1 | Acc]);
forms([F | T], Main, Sw, S, Acc) ->
    forms(T, Main, Sw, S, [F | Acc]);
forms([], _Main, _Sw, S, Acc) ->
    {lists:reverse(Acc), S}.

%% As iridis_dbg_vars:def_key/1 names a source function.
def_key(Name, Ar) -> {atom_to_binary(Name, utf8), Ar}.

%% ---------------------------------------------------------------------------------------
%% Clauses

%% A function clause: its head is the `def` line (a breakpoint there moves to the body);
%% only a literal body on a later line needs the source.
fclause({clause, A, Ps, Gs, Body0}, S0) ->
    {Body, S1} = body(Body0, A, S0),
    {Placed, S} = literal_body(Body, A, {def, pos(A)}, S1),
    {{clause, A, Ps, Gs, Placed}, S}.

%% Clauses of case, receive and try (Kind = case), of funs (Kind = {fn, FunAnno}) and of an
%% `if`'s case (Kind = {'if', Line}).
clauses(Cs, Kind, S) ->
    lists:mapfoldl(fun(C, Sx) -> clause(C, Kind, Sx) end, S, Cs).

clause({clause, A, Ps, Gs, Body0}, {'if', IfLine}, S0) ->
    {Body1, S1} = body(Body0, A, S0),
    Branch = case Ps of
                 [{atom, _, B}] when B =:= false; B =:= nil -> falsy;
                 _ -> truthy
             end,
    {Body2, S2} = literal_body(Body1, A, {'if', IfLine, Branch}, S1),
    {{clause, A, Ps, Gs, Body2}, S2};
clause({clause, A, Ps, Gs, Body0}, Kind, S0) ->
    {Body1, S1} = body(Body0, A, S0),
    Gen = erl_anno:generated(A),
    {Body2, S2} = case Gen of
                      true -> {Body1, S1};
                      false -> literal_body(Body1, A, {arrow, pos(A)}, S1)
                  end,
    Head = head_line(A, Ps),
    First = first_line(Body2),
    %% A fun clause whose head is on the fun's own line is the line's code: a marker there
    %% would stop in the fun as well as on the line (DBG-13's double stop).
    OwnLine = case Kind of
                  {fn, FA} -> Head > line(FA);
                  _ -> true
              end,
    {Body3, S3} = case not Gen andalso OwnLine andalso Head > 0 andalso First > Head of
                      true -> {[marker(Head) | Body2], note(Head, clause, bump(heads, S2))};
                      false -> {Body2, S2}
                  end,
    {{clause, A, Ps, Gs, Body3}, S3}.

%% A clause's head line: its annotation's, or its patterns' when they start later (the
%% clauses of a `with`'s `else` carry the `with`'s position on 1.20).
head_line(A, Ps) ->
    Own = line(A),
    case earliest(Ps, none, A) of
        {L, _} when L > Own -> L;
        _ -> Own
    end.

%% The first body expression is a literal on the clause's line (Elixir literals have no
%% line of their own): it takes its line from the source. Literals cannot raise, so the new
%% annotation changes no stack trace.
literal_body([E | Rest] = Body, A, Key, S0) ->
    Head = line(A),
    case Head > 0 andalso is_literal(E) andalso max_line(E, 0) =< Head of
        true ->
            case source_line(Key, E, S0) of
                {L, S1} when is_integer(L), L > Head ->
                    E1 = setelement(2, E, erl_anno:set_location(L, element(2, E))),
                    {[E1 | Rest], note(L, body, bump(bodies, S1))};
                {_, S1} ->
                    {Body, S1}
            end;
        false ->
            {Body, S0}
    end;
literal_body(Body, _A, _Key, S) ->
    {Body, S}.

%% A body expression the compiler drops, whose line sys_coverage turns into a debug_line.
marker(L) ->
    {atom, erl_anno:set_generated(true, erl_anno:new(L)), ok}.

%% ---------------------------------------------------------------------------------------
%% Expressions

body(Es, Parent, S) ->
    lists:mapfoldl(fun(E, Sx) -> expr(fix_body(E, Parent), Sx) end, S, Es).

%% `kind =` above a `case`, `cond`, `if` or `receive` on the next line: the compiler gives
%% the match's line only. Binding a variable cannot fail, so the match takes the branch's
%% line (one stop, where the work starts; a breakpoint on the `kind =` line moves there);
%% another pattern keeps its line (a MatchError names it) and the branch gets its own.
expr({match, A, P, E}, S0) ->
    {E1, S1} = expr(fix_line(E, A), S0),
    BA = case E1 of
             {'case', X, _, _} -> X;
             {'receive', X, _} -> X;
             {'receive', X, _, _, _} -> X;
             _ -> none
         end,
    L = start_line(E1),
    case BA =/= none andalso ?TRY(erl_anno:generated(BA)) =:= false
        andalso L > line(A) of
        true when element(1, P) =:= var ->
            A1 = erl_anno:set_location(loc(earliest(E1, none)), A),
            {{match, A1, P, E1}, note(L, branch, bump(wrapped, S1))};
        true ->
            {E2, S} = wrap(E1, A, branch, S1),
            {{match, A, P, E2}, S};
        false ->
            {{match, A, P, E1}, S1}
    end;
expr({call, _, _, [_ | _]} = C, S0) ->
    case chain(C) of
        [_, _ | _] = Chain -> pipeline(Chain, S0);
        _ -> call(C, S0)
    end;
expr({call, _, _, []} = C, S) ->
    call(C, S);
expr({'case', A, Scrut, Cs} = C, S0) ->
    case chain(C) of
        [_, _ | _] = Chain ->
            pipeline(Chain, S0);
        _ ->
            {Scrut1, S1} = expr(Scrut, S0),
            {Scrut2, S2} = condition(Scrut1, A, S1),
            Kind = case if_like(A, Cs) of
                       true -> {'if', line(A)};
                       false -> 'case'
                   end,
            {Cs1, S3} = clauses(Cs, Kind, S2),
            {{'case', A, Scrut2, Cs1}, S3}
    end;
expr({'receive', A, Cs}, S0) ->
    {Cs1, S} = clauses(Cs, 'case', S0),
    {{'receive', A, Cs1}, S};
expr({'receive', A, Cs, T, After}, S0) ->
    {Cs1, S1} = clauses(Cs, 'case', S0),
    {T1, S2} = expr(T, S1),
    {After1, S3} = body(After, A, S2),
    {{'receive', A, Cs1, T1, After1}, S3};
expr({'try', A, B, Cs, Catch, After}, S0) ->
    {B1, S1} = body(B, A, S0),
    {Cs1, S2} = clauses(Cs, 'case', S1),
    {Catch1, S3} = clauses(Catch, 'case', S2),
    {After1, S4} = body(After, A, S3),
    {{'try', A, B1, Cs1, Catch1, After1}, S4};
expr({'fun', A, {clauses, Cs}}, S0) ->
    {Cs1, S} = clauses(Cs, {fn, A}, S0),
    {{'fun', A, {clauses, Cs1}}, S};
expr({named_fun, A, N, Cs}, S0) ->
    {Cs1, S} = clauses(Cs, {fn, A}, S0),
    {{named_fun, A, N, Cs1}, S};
expr({block, A, Es}, S0) ->
    {Es1, S} = body(Es, A, S0),
    {{block, A, Es1}, S};
expr({tuple, A, Es}, S0) ->
    {Es1, S} = elements(Es, A, S0),
    {{tuple, A, Es1}, S};
expr({cons, A, H, T}, S0) ->
    {[H1], S1} = elements([H], A, S0),
    {T1, S2} = expr(T, S1),
    {{cons, A, H1, T1}, S2};
expr({map, A, Fs}, S0) ->
    {Fs1, S} = fields(Fs, A, S0),
    {{map, A, Fs1}, S};
expr({map, A, M, Fs}, S0) ->
    {M1, S1} = expr(M, S0),
    {Fs1, S2} = fields(Fs, A, S1),
    {{map, A, M1, Fs1}, S2};
expr({op, A, Op, L, R}, S0) ->
    {L1, S1} = expr(L, S0),
    {R1, S2} = expr(R, S1),
    {{op, A, Op, L1, R1}, S2};
expr({op, A, Op, X}, S0) ->
    {X1, S} = expr(X, S0),
    {{op, A, Op, X1}, S};
expr({'catch', A, E}, S0) ->
    {E1, S} = expr(E, S0),
    {{'catch', A, E1}, S};
expr({bin, A, Es}, S0) ->
    {Es1, S} = lists:mapfoldl(fun({bin_element, BA, V, Sz, Ts}, Sx) ->
                                      {V1, Sy} = expr(V, Sx),
                                      {{bin_element, BA, V1, Sz, Ts}, Sy};
                                 (X, Sx) -> {X, Sx}
                              end, S0, Es),
    {{bin, A, Es1}, S};
expr({Comp, A, E, Qs}, S0) when Comp =:= lc; Comp =:= bc; Comp =:= mc ->
    %% Generators' patterns and filters stay as they are: a filter that is a guard
    %% expression is evaluated as a guard, which a block would change.
    {E1, S1} = expr(E, S0),
    {Qs1, S2} = lists:mapfoldl(fun({G, GA, P, X}, Sx)
                                     when G =:= generate; G =:= b_generate;
                                          G =:= m_generate; G =:= generate_strict;
                                          G =:= b_generate_strict; G =:= m_generate_strict ->
                                       {X1, Sy} = expr(X, Sx),
                                       {{G, GA, P, X1}, Sy};
                                  (F, Sx) ->
                                       {F, Sx}
                               end, S1, Qs),
    {{Comp, A, E1, Qs1}, S2};
expr(E, S) ->
    {E, S}.

%% The case an `if`/`unless` expands to: at the `if`'s line, without a column, every clause
%% generated, each matching a boolean, nil or anything.
if_like(A, Cs) ->
    element(2, pos(A)) =:= none andalso Cs =/= [] andalso
        lists:all(fun({clause, CA, [P], [], _}) ->
                          erl_anno:generated(CA) andalso
                              case P of
                                  {atom, _, X} -> X =:= true orelse X =:= false orelse X =:= nil;
                                  {var, _, _} -> true;
                                  _ -> false
                              end;
                     (_) -> false
                  end, Cs).

call({call, A, Fn, Args}, S0) ->
    {Fn1, S1} = case Fn of
                    {remote, RA, M, F} ->
                        {M1, Sx} = expr(M, S0),
                        {F1, Sy} = expr(F, Sx),
                        {{remote, RA, M1, F1}, Sy};
                    _ ->
                        expr(Fn, S0)
                end,
    {Args1, S2} = lists:mapfoldl(fun(X, Sx) -> expr(fix_line(X, A), Sx) end, S1, Args),
    {{call, A, Fn1, Args1}, S2}.

%% A condition (the scrutinee of a `case`: `cond`, `if`, a comprehension filter) gets its own
%% line when it starts on a later line than the `case`.
condition(Scrut, A, S) ->
    case is_atomic(Scrut) of
        true -> {Scrut, S};
        false -> wrap(Scrut, A, condition, S)
    end.

%% Elements of a tuple, list or map that start on a later line than the construct.
elements(Es, A, S0) ->
    lists:mapfoldl(fun(E, Sx) ->
                           {E1, Sy} = expr(fix_line(E, A), Sx),
                           case is_atomic(E1) of
                               true -> {E1, Sy};
                               false -> wrap(E1, A, element, Sy)
                           end
                   end, S0, Es).

fields(Fs, A, S0) ->
    lists:mapfoldl(fun({Kind, FA, K, V}, Sx) when Kind =:= map_field_assoc;
                                                  Kind =:= map_field_exact ->
                           {K1, Sy} = expr(K, Sx),
                           {[V1], Sz} = elements([V], A, Sy),
                           {{Kind, FA, K1, V1}, Sz};
                      (F, Sx) ->
                           {F, Sx}
                   end, S0, Fs).

wrap(E, ParentA, Kind, S) ->
    L = start_line(E),
    case L > 0 andalso L > line(ParentA) of
        true -> {{block, anno_of(E), [E]}, note(L, Kind, bump(wrapped, S))};
        false -> {E, S}
    end.

anno_of(E) when is_tuple(E), tuple_size(E) >= 2 -> element(2, E);
anno_of(_) -> erl_anno:new(0).

is_atomic({atom, _, _}) -> true;
is_atomic({integer, _, _}) -> true;
is_atomic({float, _, _}) -> true;
is_atomic({char, _, _}) -> true;
is_atomic({nil, _}) -> true;
is_atomic({var, _, _}) -> true;
is_atomic({string, _, _}) -> true;
is_atomic(_) -> false.

%% ---------------------------------------------------------------------------------------
%% Pipelines

%% The stages of the pipeline ending at E, head first: [Head, Stage1, ..., E]. A call (or
%% a `case` with clauses of its own) is a stage when its first argument starts before it in
%% the source: the shape `a |> f()` leaves after Elixir expands the pipe. Anything else
%% gives [E].
chain(E) ->
    case input(E) of
        {ok, In} -> chain(In) ++ [E];
        none -> [E]
    end.

input({call, A, Fn, [First | _]}) ->
    case not erl_anno:generated(A) andalso stage_callee(Fn, First, A) andalso
        starts_before(First, A) of
        true -> {ok, First};
        false -> none
    end;
input({'case', A, Scrut, Cs}) ->
    %% A `cond` after the first condition is a case at the condition's arrow, with that
    %% arrow's clause: not a pipe. `a && b` and `m.key` expand to generated clauses.
    UserClause = lists:any(fun({clause, CA, _, _, _}) -> not erl_anno:generated(CA) end, Cs)
        andalso not lists:any(fun({clause, CA, _, _, _}) -> CA =:= A end, Cs),
    case not erl_anno:generated(A) andalso UserClause andalso starts_before(Scrut, A) of
        true -> {ok, Scrut};
        false -> none
    end;
input(_) ->
    none.

%% Function names only: operators compiled to calls (`a =~ b`) start with their left
%% operand. `m[:k]` is `Access.get(m, :k)` at the bracket: not a stage on one line.
stage_callee({remote, _, {atom, _, 'Elixir.Access'}, {atom, _, get}}, First, A) ->
    start_line(First) < line(A);
stage_callee({remote, _, _, {atom, _, F}}, _, _) -> identifier(F);
stage_callee({atom, _, F}, _, _) -> identifier(F);
stage_callee({'fun', _, {clauses, _}}, _, _) -> true;
stage_callee({var, _, _}, _, _) -> true;
stage_callee(_, _, _) -> false.

identifier(F) ->
    case atom_to_list(F) of
        [C | Rest] when (C >= $a andalso C =< $z) orelse C =:= $_ ->
            lists:all(fun(X) -> (X >= $a andalso X =< $z) orelse (X >= $A andalso X =< $Z)
                                    orelse (X >= $0 andalso X =< $9) orelse X =:= $_
                                    orelse X =:= $? orelse X =:= $!
                      end, Rest);
        _ ->
            false
    end.

%% Does E start strictly before the position of annotation A? Positions without a column
%% compare by line only.
starts_before(E, A) ->
    case {earliest(E, none), pos(A)} of
        {none, _} -> false;
        {_, {0, _}} -> false;
        {{L1, _}, {L2, _}} when L1 < L2 -> true;
        {{L, C1}, {L, C2}} when is_integer(C1), is_integer(C2) -> C1 < C2;
        _ -> false
    end.

%% The first source position in E (generated annotations and line 0 skipped). A node's
%% annotation is its second element; the annotation itself is not walked (its column is
%% not a line).
earliest(T, Best) ->
    earliest(T, Best, none).

%% Skip: an annotation that does not count (a parent's, inherited by literals).
earliest(T, Best, Skip) when is_tuple(T), tuple_size(T) >= 2 ->
    A = element(2, T),
    case is_anno(A) of
        true ->
            B1 = case A =/= Skip andalso anno_pos(A) of
                     {L, _} = P when L > 0 -> min_pos(P, Best);
                     _ -> Best
                 end,
            earliest(tl(tl(tuple_to_list(T))), B1, Skip);
        false ->
            earliest(tl(tuple_to_list(T)), Best, Skip)
    end;
earliest([H | T], Best, Skip) -> earliest(T, earliest(H, Best, Skip), Skip);
earliest(_, Best, _) -> Best.

anno_pos(A) ->
    case is_anno(A) andalso not ?TRY(erl_anno:generated(A)) of
        true -> pos(A);
        false -> none
    end.

min_pos(P, none) -> P;
min_pos({L1, _} = P, {L2, _}) when L1 < L2 -> P;
min_pos({L, C1} = P, {L, C2}) when is_integer(C1), (C2 =:= none orelse C1 < C2) -> P;
min_pos(_, Best) -> Best.

%% [Head, S1, ..., Sk] -> a block binding each value to a temporary, returning the last.
%% Each stage's own arguments are rewritten as usual; the head is rewritten as an
%% expression. With too few temporaries left, the calls stay nested.
pipeline([Head | Stages], S0) ->
    Need = length(Stages) + case is_atomic(Head) of true -> 0; false -> 1 end,
    case length(S0#s.pool) >= Need of
        false ->
            nested([Head | Stages], S0);
        true ->
            {Head1, S1} = expr(Head, S0),
            Labels = [label(St) || St <- Stages],
            HeadLine = start_line(Head),
            Total = length(Stages),
            {Prefix, In, S2} =
                case is_atomic(Head1) of
                    true ->
                        {[], Head1, S1};
                    false ->
                        head_bind(Head1, HeadLine, Total, S1)
                end,
            {Binds, Last, S3} =
                lists:foldl(
                  fun({I, St, Label}, {Acc, Prev, Sx}) ->
                          {St1, Sy} = stage_expr(St, Prev, Sx),
                          {V, Sz} = take_var(Sy),
                          SA = anno_of(St),
                          L = line(SA),
                          Sw = add_stage(V, #{stage => I, line => L, head => HeadLine,
                                              stages => Total, label => Label},
                                         note(L, stage, bump(stages, Sz))),
                          {Acc ++ [{match, SA, {var, SA, V}, St1}], {var, SA, V}, Sw}
                  end, {[], In, S2}, lists:zip3(lists:seq(1, Total), Stages, Labels)),
            %% The block's own line is its first binding's: sys_coverage gives the block a
            %% line too, and the last stage's would come first.
            [First | _] = Prefix ++ Binds,
            {{block, element(2, First), Prefix ++ Binds ++ [Last]}, S3}
    end.

head_bind(Head, HeadLine, Total, S0) ->
    {V, S1} = take_var(S0),
    S = add_stage(V, #{stage => 0, line => HeadLine, head => HeadLine,
                       stages => Total, label => label_head(Head)}, S1),
    HA = anno_of(Head),
    {[{match, HA, {var, HA, V}, Head}], {var, HA, V}, S}.

%% A stage with its input replaced by the previous stage's temporary.
stage_expr({call, A, Fn, [_ | Rest]}, Prev, S0) ->
    {{call, A, Fn1, Rest1}, S} = call({call, A, Fn, Rest}, S0),
    {{call, A, Fn1, [Prev | Rest1]}, S};
stage_expr({'case', A, _, Cs}, Prev, S0) ->
    {Cs1, S} = clauses(Cs, 'case', S0),
    {{'case', A, Prev, Cs1}, S}.

%% Out of temporaries: the nested form, rewritten inside.
nested([Head | Stages], S0) ->
    {Head1, S1} = expr(Head, S0),
    lists:foldl(fun(St, {Prev, Sx}) -> stage_expr(St, Prev, Sx) end, {Head1, S1}, Stages).

take_var(#s{pool = [V | Rest]} = S) -> {V, S#s{pool = Rest}}.

add_stage(V, Stage, #s{def = D, pipes = P} = S) ->
    Mine = maps:get(D, P, #{}),
    S#s{pipes = P#{D => Mine#{atom_to_binary(V, utf8) => Stage}}}.

%% A stage's name as compiled: `Enum.map`, `:lists.reverse`, `helper`, `fn`, `case`.
label({call, _, {remote, _, {atom, _, M}, {atom, _, F}}, _}) ->
    <<(module_name(M))/binary, ".", (atom_to_binary(F, utf8))/binary>>;
label({call, _, {remote, _, _, {atom, _, F}}, _}) ->
    <<"_.", (atom_to_binary(F, utf8))/binary>>;
label({call, _, {atom, _, F}, _}) ->
    atom_to_binary(F, utf8);
label({call, _, {var, _, V}, _}) ->
    case iridis_dbg_vars:elixir_name(atom_to_binary(V, utf8)) of
        {N, _} -> <<N/binary, ".()">>;
        _ -> <<"fn">>
    end;
label({call, _, _, _}) ->
    <<"fn">>;
label({'case', _, _, _}) ->
    <<"case">>.

label_head({call, _, _, _} = C) -> label(C);
label_head({'case', _, _, _}) -> <<"case">>;
label_head(_) -> <<"value">>.

module_name(M) ->
    case atom_to_binary(M, utf8) of
        <<"Elixir.", Rest/binary>> -> Rest;
        Erl -> <<":", Erl/binary>>
    end.

%% ---------------------------------------------------------------------------------------
%% Lines

pos(A) ->
    case ?TRY(erl_anno:location(A)) of
        {L, C} when is_integer(L), is_integer(C) -> {L, C};
        L when is_integer(L) -> {L, none};
        _ -> {0, none}
    end.

line(A) ->
    case pos(A) of
        {L, _} when L > 0 -> L;
        _ -> 0
    end.

is_anno(A) when is_integer(A) -> true;
is_anno({L, C}) when is_integer(L), is_integer(C) -> true;
is_anno(A) when is_list(A) -> lists:keymember(location, 1, A);
is_anno(_) -> false.

%% A tuple Elixir built without metadata carries its parent's annotation (or line 0): it
%% takes the position of its first element that has one of its own. A list does too, but
%% only as a body expression (inside, each cell's head is compared with the list's line).
%% A pair and a list have no position of their own in Elixir's AST: their annotation is
%% whatever the enclosing expression passed down (the `def`'s `do`, a call's), so it says
%% nothing when an element starts on a later line. A `{:{}, Meta, _}` tuple has its own.
fix_line({tuple, A, [_, _] = Es} = T, Parent) ->
    fix_anno(T, A, Parent, Es, inherited);
fix_line({tuple, A, Es} = T, Parent) ->
    fix_anno(T, A, Parent, Es, own);
fix_line(T, _) ->
    T.

fix_body({cons, A, H, _} = T, Parent) ->
    fix_anno(T, A, Parent, H, inherited);
fix_body(T, Parent) ->
    fix_line(T, Parent).

fix_anno(T, A, Parent, Kids, Pos) ->
    Own = line(A),
    %% Literal elements carry the same inherited annotation: they say nothing.
    case {Own =:= 0 orelse A =:= Parent, Pos, earliest(Kids, none, A)} of
        {true, _, {L, _} = P} when L > 0, L >= Own ->
            setelement(2, T, erl_anno:set_location(loc(P), A));
        {false, inherited, {L, _} = P} when L > Own ->
            setelement(2, T, erl_anno:set_location(loc(P), A));
        _ ->
            T
    end.

loc({L, none}) -> L;
loc({L, C}) -> {L, C}.

%% The line an expression starts on (its earliest position), 0 when unknown.
start_line(E) ->
    case earliest(E, none) of
        {L, _} when L > 0 -> L;
        _ -> 0
    end.

%% The line of a body's first expression, as sys_coverage will see it.
first_line([E | _]) ->
    case E of
        {atom, A, ok} ->
            case erl_anno:generated(A) of
                true -> line(A);
                false -> max(line(A), start_line(E))
            end;
        _ when is_tuple(E), tuple_size(E) >= 2 ->
            case line(element(2, E)) of
                0 -> start_line(E);
                L -> L
            end;
        _ -> 0
    end;
first_line(_) ->
    0.

max_line(T, M) when is_tuple(T), tuple_size(T) >= 2 ->
    case is_anno(element(2, T)) of
        true -> max_line(tl(tl(tuple_to_list(T))), max(M, line(element(2, T))));
        false -> max_line(tl(tuple_to_list(T)), M)
    end;
max_line([H | T], M) -> max_line(T, max_line(H, M));
max_line(_, M) -> M.

%% A literal value: what Elixir builds without metadata.
is_literal({atom, _, _}) -> true;
is_literal({integer, _, _}) -> true;
is_literal({float, _, _}) -> true;
is_literal({char, _, _}) -> true;
is_literal({nil, _}) -> true;
is_literal({string, _, _}) -> true;
is_literal({bin, _, Es}) ->
    lists:all(fun({bin_element, _, V, _, _}) -> is_literal(V); (_) -> false end, Es);
is_literal({tuple, _, Es}) -> lists:all(fun is_literal/1, Es);
is_literal({cons, _, H, T}) -> is_literal(H) andalso is_literal(T);
is_literal({map, _, Fs}) ->
    lists:all(fun({map_field_assoc, _, K, V}) -> is_literal(K) andalso is_literal(V);
                 (_) -> false
              end, Fs);
is_literal({op, _, '-', X}) -> is_literal(X);
is_literal(_) -> false.

bump(K, #s{n = N} = S) -> S#s{n = N#{K := maps:get(K, N) + 1}}.

note(L, Kind, #s{def = D, kinds = K} = S) ->
    case is_map_key({D, L}, K) of
        true -> S;
        false -> S#s{kinds = K#{{D, L} => Kind}}
    end.

%% ---------------------------------------------------------------------------------------
%% Source lines of literal bodies (ADR 0873)

%% {Line | none, S}: the source line of a body whose first expression is literal E.
%% Key: {arrow, Pos} (a `->` clause), {def, Pos} (a `def` name), {'if', Line, Branch}.
source_line(Key, E, #s{src = {lazy, Path}} = S) ->
    source_line(Key, E, S#s{src = index(Path)});
source_line(_, _, #s{src = none} = S) ->
    {none, S};
source_line(Key, E, #s{src = Idx} = S) ->
    {match_source(Key, E, Idx), S}.

match_source({K, P}, E, Idx) when K =:= arrow; K =:= def ->
    case maps:find({K, P}, Idx) of
        {ok, {Line, Lit}} -> same_literal(E, Lit, Line);
        error -> none
    end;
match_source({'if', Line, Branch}, E, Idx) ->
    case maps:find({'if', Line}, Idx) of
        {ok, #{Branch := {BLine, Lit}}} -> same_literal(E, Lit, BLine);
        _ -> none
    end;
match_source(_, _, _) ->
    none.

%% The forms' literal must be the source's: a source edited since the build is ignored.
same_literal(E, Lit, Line) ->
    case same(E, Lit) of
        true -> Line;
        false -> none
    end.

same({atom, _, A}, A) -> true;
same({integer, _, I}, I) -> true;
same({float, _, F}, F) -> true;
same({char, _, C}, C) -> true;
same({nil, _}, []) -> true;
same({bin, _, _}, B) when is_binary(B) -> true;
same({tuple, _, Es}, T) when is_tuple(T), tuple_size(T) =:= length(Es) -> true;
same({cons, _, _, _}, L) when is_list(L) -> true;
same({map, _, _}, map) -> true;
same({op, _, '-', X}, N) when is_number(N) -> same(X, -N);
same(_, any) -> true;
same(_, _) -> false.

%% #{{arrow, Pos} | {def, Pos} => {BodyLine, Literal}, {'if', Line} => #{do, else}} from
%% the source with every literal's position (Code.string_to_quoted/2's literal_encoder).
index(Path) ->
    case ?TRY(read_source(Path)) of
        {ok, Text} ->
            Opts = [{columns, true}, {token_metadata, true},
                    {literal_encoder, fun(L, M) -> {ok, {'__block__', M, [L]}} end},
                    {emit_warnings, false}],
            case ?TRY('Elixir.Code':string_to_quoted(Text, Opts)) of
                {ok, Ast} -> ?TRY(walk(Ast, #{}));
                _ -> #{}
            end;
        _ ->
            #{}
    end.

read_source(Path) ->
    case erlang:function_exported('Elixir.Code', string_to_quoted, 2) orelse
        code:ensure_loaded('Elixir.Code') =:= {module, 'Elixir.Code'} of
        true ->
            case file:read_file_info(Path) of
                {ok, Info} when element(2, Info) =< ?MAX_SOURCE ->
                    file:read_file(Path);
                _ ->
                    error
            end;
        false ->
            error
    end.

walk({'->', Meta, [_Args, Body]} = N, Idx) when is_list(Meta) ->
    walk_kids(N, add_body({arrow, meta_pos(Meta)}, Body, Idx));
walk({D, _, [Head, Kw]} = N, Idx) when D =:= def; D =:= defp; D =:= defmacro; D =:= defmacrop ->
    Idx1 = case {def_name(Head), kw(do, Kw)} of
               {{ok, P}, {ok, Body}} -> add_body({def, P}, Body, Idx);
               _ -> Idx
           end,
    walk_kids(N, Idx1);
walk({If, Meta, [_Cond, Kw]} = N, Idx) when (If =:= 'if' orelse If =:= unless), is_list(Meta) ->
    Idx1 = case lists:keyfind(line, 1, Meta) of
               {line, L} ->
                   Do = body_of(kw(do, Kw)),
                   Else = body_of(kw('else', Kw)),
                   %% unless: the do block runs when the condition is false or nil.
                   {T, F} = case If of
                                'if' -> {Do, Else};
                                unless -> {Else, Do}
                            end,
                   case maps:is_key({'if', L}, Idx) of
                       true -> Idx#{{'if', L} => #{}};
                       false ->
                           Both = [{truthy, T}, {falsy, F}],
                           Idx#{{'if', L} => maps:from_list([X || {_, V} = X <- Both, V =/= none])}
                   end;
               false ->
                   Idx
           end,
    walk_kids(N, Idx1);
walk(N, Idx) ->
    walk_kids(N, Idx).

walk_kids({_, _, Args} = N, Idx) when is_list(Args), tuple_size(N) =:= 3 ->
    lists:foldl(fun walk/2, walk_head(element(1, N), Idx), Args);
walk_kids(L, Idx) when is_list(L) ->
    lists:foldl(fun walk/2, Idx, L);
walk_kids({A, B}, Idx) ->
    walk(B, walk(A, Idx));
walk_kids(_, Idx) ->
    Idx.

walk_head(H, Idx) when is_tuple(H) -> walk(H, Idx);
walk_head(_, Idx) -> Idx.

def_name({'when', _, [Call | _]}) -> def_name(Call);
def_name({Name, Meta, Args}) when is_atom(Name), is_list(Meta),
                                  is_list(Args) orelse is_atom(Args) ->
    case meta_pos(Meta) of
        {L, _} = P when is_integer(L) -> {ok, P};
        _ -> error
    end;
def_name(_) -> error.

%% A keyword list's value whose (encoded) key is K.
kw(K, Kw) when is_list(Kw) ->
    case [V || {Key, V} <- Kw, unencode(Key) =:= K] of
        [V | _] -> {ok, V};
        [] -> error
    end;
kw(_, _) -> error.

unencode({'__block__', _, [A]}) when is_atom(A) -> A;
unencode(A) -> A.

body_of({ok, Body}) ->
    case first_expr(Body) of
        {ok, Line, Lit} -> {Line, Lit};
        error -> none
    end;
body_of(error) ->
    none.

add_body(Key, Body, Idx) ->
    case first_expr(Body) of
        {ok, Line, Lit} -> Idx#{Key => {Line, Lit}};
        error -> Idx
    end.

%% The first expression of a body, when it is an encoded literal: {ok, Line, Value}.
first_expr({'__block__', Meta, [Lit]}) when is_list(Meta) ->
    case lists:keyfind(line, 1, Meta) of
        {line, L} -> {ok, L, literal_value(Lit)};
        false -> error
    end;
first_expr({'__block__', _, [First | _]}) ->
    first_expr(First);
first_expr({'{}', Meta, _}) ->
    line_lit(Meta, any);
first_expr({'%{}', Meta, _}) ->
    line_lit(Meta, map);
first_expr({'-', Meta, [{'__block__', _, [N]}]}) when is_number(N) ->
    line_lit(Meta, -N);
first_expr(_) ->
    error.

line_lit(Meta, Lit) when is_list(Meta) ->
    case lists:keyfind(line, 1, Meta) of
        {line, L} -> {ok, L, Lit};
        false -> error
    end;
line_lit(_, _) -> error.

literal_value(L) when is_list(L) -> L;
literal_value({_, _} = T) -> T;
literal_value(X) -> X.

meta_pos(Meta) ->
    case {lists:keyfind(line, 1, Meta), lists:keyfind(column, 1, Meta)} of
        {{line, L}, {column, C}} -> {L, C};
        {{line, L}, false} -> {L, none};
        _ -> none
    end.

%% ---------------------------------------------------------------------------------------
%% Queries

%% The stage of a temporary of source function Def (iridis_dbg_vars).
-spec stage(binary()) -> {ok, pos_integer()} | none.
stage(<<"_iridis@p", N/binary>>) ->
    case ?TRY(binary_to_integer(N)) of
        I when is_integer(I), I > 0 -> {ok, I};
        _ -> none
    end;
stage(_) ->
    none.

%% What the pass made of Line in Def: stage | clause | body | condition | element | none.
-spec kind_at(map(), {binary(), arity()}, pos_integer()) -> atom().
kind_at(#{kinds := K}, Def, Line) -> maps:get({Def, Line}, K, none);
kind_at(_, _, _) -> none.
