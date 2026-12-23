%% Debugger frames and Elixir variables (DBG-02, ADR 0492, ADR 0524).
%%
%% Runs in a short-lived reader process the agent spawns for each stop or FRAMES request,
%% never in the agent: rendering previews calls `Kernel.inspect/2`, and with it user
%% `Inspect` implementations, which may be slow, raise, or even call the paused process.
%% The reader sends the raw frames to the agent first (no user code has run yet), then the
%% rendered ones; the agent kills a reader that takes too long and renders the raw frames
%% itself with the pure fallback (`io_lib`), so a stop is always reported.
%%
%% Reading: the paused process is suspended only while its stack is copied
%% (`erl_debugger:stack_frames/2` with a small `MaxTermSize`); top-frame values that are
%% larger are read once more with a preview bound, then the process is released at once
%% (it stays paused at its breakpoint). Suspensions die with the reader.
%%
%% Names (ADR 0492): `_name@N` -> `name`, the highest `N` in the entry is the current
%% binding and the others are counted as `rebound`; `__name@N` -> `_name`; compiler
%% temporaries `_N` are hidden, except in capture funs where they are `&N`; Erlang variables
%% are kept. Values whose name, or whose map or struct key, looks secret are masked
%% (ADR 0103): by the predicate in the context's `secret` (the helper passes its own,
%% `iridis_helper_term:is_secret/1`), else by is_secret/1 here. OTP only (ADR 0526).
-module(iridis_dbg_vars).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([read/3, finish/2, elixir_name/1, name_vars/2, name_vars/3, render/1, fallback/1,
         is_secret/1, mask/1, render_bounded/2, binding/4, value/5, held_binding/5, held_value/6, select/3, answer/1, masked_answer/0, walk/3, page/3]).

%% Words copied per slot when the whole stack is read, and for a top-frame preview.
-define(SLOT_WORDS, 512).
-define(PREVIEW_WORDS, 65536).
-define(MAX_FRAMES, 64).
-define(MAX_VARS, 64).
-define(PREVIEW_BYTES, 480).
-define(MASK_NODES, 4000).
%% Earlier versions of a rebound name listed with their previews (DBG-05).
-define(MAX_HISTORY, 8).
%% Values copied for evaluation and value pages (words): above it a value is not copied.
-define(EVAL_WORDS, 4194304).

%% Ctx: #{tables => #{M => Table}, analyses => #{M => Analysis}, sources => #{M => Bin}}.
%% Which: top (the event's top frame, with variables) | {frame, N} (one frame's variables).
%% Sends {iridis_dbg_raw, self(), Result} then {iridis_dbg_rendered, self(), Result} to
%% Agent, where Result is #{frames, omitted, approximate} | running | dead.
-spec read(pid(), pid(), map()) -> ok.
read(Agent, Pid, #{which := Which} = Ctx) ->
    _ = put(iridis_dbg_secret, maps:get(secret, Ctx, fun is_secret/1)),
    Raw = raw(Pid, Which, Ctx),
    Agent ! {iridis_dbg_raw, self(), Raw},
    Agent ! {iridis_dbg_rendered, self(), finish(Raw, fun render/1)},
    case maps:get(hold, Ctx, false) of
        true -> hold(erlang:monitor(process, Agent), Raw, Ctx);
        false -> ok
    end.

%% A reader the agent keeps (DBG-05, ADR 0570): it holds the frame it copied while the
%% process stays paused, and serves evaluation bindings and value pages from that copy, so
%% evaluating in the frame does not suspend the paused process again (a suspension costs
%% it a reduction). Values above the copy's bound are answered `fallback`: the caller reads
%% them from the process.
hold(AMon, Raw, Ctx) ->
    receive
        {iridis_dbg_binding, Want, From, Ref} ->
            From ! {Ref, binding_in(Raw, Want)},
            hold(AMon, Raw, Ctx);
        {iridis_dbg_value_of, Var, Req, Extra, From, Ref} ->
            From ! {Ref, value_in(Raw, Var, Req, maps:merge(Ctx, Extra))},
            hold(AMon, Raw, Ctx);
        {'DOWN', AMon, process, _, _} ->
            ok;
        stop ->
            ok
    end.

%% binding/4 and value/5 served by a holder when there is one (and it has the values),
%% else read from the process.
-spec held_binding(pid() | none, pid(), top | {frame, non_neg_integer()}, all | [binary()], map()) ->
          {ok, [{binary(), term()}], map()} | {error, atom()}.
held_binding(Holder, Pid, Which, Want, Ctx) ->
    case ask(Holder, fun(Ref) -> {iridis_dbg_binding, Want, self(), Ref} end) of
        {ok, _, _} = R -> R;
        _ -> binding(Pid, Which, Want, Ctx)
    end.

held_value(Holder, Pid, Which, Var, Req, Ctx) ->
    Extra = maps:with([bound], Ctx),
    case ask(Holder, fun(Ref) -> {iridis_dbg_value_of, Var, Req, Extra, self(), Ref} end) of
        R when R =:= fallback; R =:= none -> value(Pid, Which, Var, Req, Ctx);
        {error, no_frame} -> value(Pid, Which, Var, Req, Ctx);
        R -> R
    end.

ask(none, _) ->
    none;
ask(Holder, Msg) ->
    Mon = erlang:monitor(process, Holder),
    Ref = make_ref(),
    Holder ! Msg(Ref),
    receive
        {Ref, R} -> erlang:demonitor(Mon, [flush]), R;
        {'DOWN', Mon, process, _, _} -> none
    after 1000 ->
            erlang:demonitor(Mon, [flush]),
            none
    end.

raw(Pid, Which, Ctx) ->
    case ?TRY(erlang:suspend_process(Pid)) of
        true ->
            try erl_debugger:stack_frames(Pid, maps:get(slot_words, Ctx, ?SLOT_WORDS)) of
                running -> running;
                Stack when is_list(Stack) -> frames(Pid, Stack, Which, Ctx)
            after
                ?TRY(erlang:resume_process(Pid))
            end;
        _ ->
            dead
    end.

%% Frames below the VM's own `<breakpoint>` frame, top first; the X registers saved in that
%% frame belong to the top user frame.
frames(Pid, Stack, Which, Ctx) ->
    {BpNo, XRegs, Below} = split_bp(Stack),
    User = [F || {_, #{function := {_, _, _}}, _} = F <- Below],
    {Kept, Omitted} = take(User, ?MAX_FRAMES),
    Want = case Which of
               top -> case Kept of
                          [{No, _, _} | _] -> No;
                          [] -> none
                      end;
               {frame, N} -> N
           end,
    Top = case Kept of
              [{TopNo, _, _} | _] -> TopNo;
              [] -> none
          end,
    {Frames, Approx} =
        lists:mapfoldl(
          fun({No, #{function := {M, F, A} = MFA} = Fn, #{slots := Slots}}, Ap) ->
                  Line = maps:get(line, Fn, undefined),
                  %% `lean` (a decider's binding read): no labels, only the variables.
                  Base = case maps:get(lean, Ctx, false) of
                             true -> #{frame => No, mfa => MFA, line => Line};
                             false -> generated(M, {F, A}, Ctx,
                                                #{frame => No, mfa => MFA, line => Line,
                                                  file => source(M, Ctx)})
                         end,
                  case No =:= Want of
                      false ->
                          {Base, Ap};
                      true ->
                          X = case No =:= Top of
                                  true -> XRegs;
                                  false -> none
                              end,
                          %% A failure here costs the variables, never the stop.
                          {Vars, Exact} = try vars(Pid, {M, F, A}, Line, No, BpNo, X, Slots, Ctx)
                                          catch _:_ -> {[], false}
                                          end,
                          {Base#{vars => Vars}, Ap orelse not Exact}
                  end
          end, false, Kept),
    #{frames => Frames, omitted => Omitted, approximate => Approx}.

%% A function a macro defined (`use Phoenix.Controller`'s `action/2`): labelled with the
%% macro and its call site (ADR 0570).
generated(M, FA, Ctx, Base) ->
    Analysis = maps:get(M, maps:get(analyses, Ctx, #{}), #{}),
    case maps:find(def_key(FA), maps:get(generated, Analysis, #{})) of
        {ok, G} -> Base#{generated => G};
        error -> Base
    end.

%% {Name, Arity} of the source function (a lifted fun's parent), the name as a binary.
def_key({F, A} = FA) ->
    case iridis_dbg_table:parent(FA) of
        {fn, {Name, Ar}} -> {unicode:characters_to_binary(Name), Ar};
        def -> {atom_to_binary(F, utf8), A}
    end.

split_bp(Stack) ->
    case lists:splitwith(fun({_, Fn, _}) -> Fn =/= '<breakpoint>' end, Stack) of
        {_, [{No, '<breakpoint>', #{slots := X}} | Below]} -> {No, X, Below};
        {Below, []} -> {none, none, Below}
    end.

take(L, N) when length(L) =< N -> {L, 0};
take(L, N) -> {lists:sublist(L, N), length(L) - N}.

vars(_Pid, _MFA, undefined, _No, _BpNo, _X, _Slots, _Ctx) ->
    {[], false};
vars(Pid, {M, F, A} = MFA, Line, No, BpNo, X, Slots, #{tables := Tables} = Ctx) ->
    case maps:find(M, Tables) of
        error ->
            {[], false};
        {ok, Table} ->
            Ys = [S || S <- Slots, not is_catch(S)],
            Fit = {case X of
                       none -> length(Ys);
                       _ when Ys =:= [] -> none;
                       _ -> length(Ys)
                   end,
                   case X of
                       none -> 0;
                       _ -> length(X)
                   end},
            case iridis_dbg_table:lookup(Table, MFA, Line, Fit) of
                none ->
                    {[], false};
                {#{vars := Vs}, Exact} ->
                    Analysis = maps:get(M, maps:get(analyses, Ctx, #{}), #{}),
                    Capture = iridis_dbg_table:capture_line(Analysis, {F, A}, Line),
                    Hyg = hygiene(Analysis, {F, A}, Line),
                    Want = maps:get(want, Ctx, all),
                    Peek = maps:get(peek_words, Ctx, ?PREVIEW_WORDS),
                    Raw = [{Name, case wanted(Name, Want) of
                                      true -> value(Pid, Src, No, BpNo, X, Ys, Peek);
                                      false -> {skipped, Src}
                                  end} || {Name, Src} <- Vs],
                    Pipes = maps:get(def_key({F, A}), maps:get(pipes, Analysis, #{}), #{}),
                    {name_vars(Raw, Capture, Hyg, Pipes), Exact}
            end
    end.

is_catch({'catch', _}) -> true;
is_catch(_) -> false.

%% Hygienic macro variables of the clause of FA that holds Line: Erlang name => {Elixir
%% name, macro module} (iridis_dbg_compile marks them, ADR 0570).
hygiene(Analysis, FA, Line) ->
    Clauses = maps:get(def_key(FA), maps:get(hygiene, Analysis, #{}), []),
    case [H || {Lo, Hi, H} <- Clauses, Line >= Lo, Line =< Hi] of
        [H | _] -> H;
        [] -> #{}
    end.

%% Is the Erlang variable Name one of the wanted Elixir names? A pipeline stage's
%% temporary is wanted by its shown name (`|>3`).
wanted(_Name, all) -> true;
wanted(Name, Want) ->
    case iridis_dbg_lines:stage(Name) of
        {ok, I} -> lists:member(stage_name(I), Want);
        none -> wanted_elixir(Name, Want)
    end.

wanted_elixir(Name, Want) ->
    case elixir_name(Name) of
        {N, _} -> lists:member(N, Want);
        _ -> false
    end.

%% {Value, Slot}: Value is {value, V} | {too_large, Words} | unavailable.
value(_Pid, {value, V}, _No, _BpNo, _X, _Ys, _Peek) ->
    {{value, V}, literal};
value(Pid, {x, N} = S, _No, BpNo, X, _Ys, Peek) when is_list(X), N < length(X) ->
    {bigger(Pid, BpNo, N, lists:nth(N + 1, X), Peek), S};
value(Pid, {y, N} = S, No, _BpNo, _X, Ys, Peek) when N < length(Ys) ->
    {bigger(Pid, No, N, lists:nth(N + 1, Ys), Peek), S};
value(_Pid, S, _No, _BpNo, _X, _Ys, _Peek) ->
    {unavailable, S}.

%% A value above the stack read's bound gets one more read with the larger bound.
bigger(Pid, FrameNo, Slot, {too_large, Words}, Peek) when Words =< Peek, FrameNo =/= none ->
    case ?TRY(erl_debugger:peek_stack_frame_slot(Pid, FrameNo, Slot, Peek + 1)) of
        {value, _} = V -> V;
        _ -> {too_large, Words}
    end;
bigger(_Pid, _FrameNo, _Slot, V, _Peek) ->
    V.

%% Elixir names for one frame's variables, sorted by name.
-spec name_vars([{binary(), {term(), term()}}], boolean()) -> [map()].
name_vars(Raw, Capture) ->
    name_vars(Raw, Capture, #{}).

%% Hyg: Erlang name => {Elixir name, macro module} for hygienic variables a macro brought
%% (shown with `macro => Module`). Every version of a name the entry lists counts in
%% `rebound`; the earlier versions' values are its `history`, newest first.
-spec name_vars([{binary(), {term(), term()}}], boolean(), map()) -> [map()].
name_vars(Raw, Capture, Hyg) ->
    name_vars(Raw, Capture, Hyg, #{}).

%% Pipes: the frame's pipeline temporaries (iridis_dbg_lines, DBG-06): each is shown as
%% `|>N` with `pipe => #{stage, line, head, stages, label}` (stage 0 is the head), after the
%% variables; they are not part of an evaluation's binding.
-spec name_vars([{binary(), {term(), term()}}], boolean(), map(), map()) -> [map()].
name_vars(Raw0, Capture, Hyg, Pipes) ->
    {Stages, Raw} = lists:partition(fun({N, _}) -> is_map_key(N, Pipes) end, Raw0),
    Vars = name_vars_1(Raw, Capture, Hyg),
    StageVars = lists:sort(
                  fun(#{pipe := A}, #{pipe := B}) ->
                          {maps:get(head, A), maps:get(stage, A)}
                              =< {maps:get(head, B), maps:get(stage, B)}
                  end,
                  [#{name => stage_name(I), value => Value, slot => Slot, rebound => 0,
                     pipe => maps:get(N, Pipes)}
                   || {N, {Value, Slot}} <- Stages, {ok, I} <- [iridis_dbg_lines:stage(N)]]),
    {Kept, _} = take(StageVars, max(0, ?MAX_VARS - length(Vars))),
    Vars ++ Kept.

stage_name(I) -> <<"|>", (integer_to_binary(I))/binary>>.

name_vars_1(Raw, Capture, Hyg) ->
    Named = [{case maps:find(N, Hyg) of
                  {ok, {Ex, Mac}} -> {macro, Ex, Mac, macro_vsn(N)};
                  error -> elixir_name(N)
              end, V} || {N, V} <- Raw],
    Visible = lists:filtermap(
                fun({{capture, I}, V}) when Capture -> {true, {{<<"&", (integer_to_binary(I))/binary>>, none}, 0, V}};
                   ({{capture, _}, _}) -> false;
                   ({hidden, _}) -> false;
                   ({{macro, Ex, Mac, Vsn}, V}) -> {true, {{Ex, Mac}, Vsn, V}};
                   ({{Name, Vsn}, V}) -> {true, {{Name, none}, Vsn, V}}
                end, Named),
    Latest = lists:foldl(
               fun({Key, Vsn, V}, Acc) ->
                       case maps:find(Key, Acc) of
                           {ok, {Old, OldV, H}} when Old >= Vsn -> Acc#{Key := {Old, OldV, [{Vsn, V} | H]}};
                           {ok, {Old, OldV, H}} -> Acc#{Key := {Vsn, V, [{Old, OldV} | H]}};
                           error -> Acc#{Key => {Vsn, V, []}}
                       end
               end, #{}, Visible),
    Sorted = lists:sort([{Name, Mac, Vsn, V, H} || {Name, Mac} := {Vsn, V, H} <- Latest]),
    {Kept, _} = take(Sorted, ?MAX_VARS),
    [with_macro(Mac, with_history(H, #{name => Name, value => Value, slot => Slot,
                                        rebound => length(H)}))
     || {Name, Mac, _Vsn, {Value, Slot}, H} <- Kept].

macro_vsn(<<"_", Digits/binary>>) ->
    case ?TRY(binary_to_integer(Digits)) of
        N when is_integer(N) -> N;
        _ -> 0
    end;
macro_vsn(_) -> 0.

with_macro(none, V) -> V;
with_macro(Mac, V) -> V#{macro => Mac}.

with_history([], V) -> V;
with_history(H, V) ->
    {Kept, _} = take([Val || {_, {Val, _}} <- lists:reverse(lists:keysort(1, H))], ?MAX_HISTORY),
    V#{history => Kept}.

%% `_conn@1` -> {<<"conn">>, 1}; `__ignored@1` -> {<<"_ignored">>, 1}; `_2` -> {capture, 2}
%% (a temporary, or `&2` inside a capture); `Erlang` -> {<<"Erlang">>, 0}.
-spec elixir_name(binary()) -> {binary(), non_neg_integer()} | {capture, pos_integer()} | hidden.
elixir_name(<<"_", Rest/binary>>) ->
    case last_at(Rest) of
        [Name, Vsn] when Name =/= <<>> ->
            case ?TRY(binary_to_integer(Vsn)) of
                N when is_integer(N) -> {Name, N};
                _ -> hidden
            end;
        [Digits] ->
            case ?TRY(binary_to_integer(Digits)) of
                N when is_integer(N), N > 0 -> {capture, N};
                _ -> hidden
            end;
        _ ->
            hidden
    end;
elixir_name(<<>>) ->
    hidden;
elixir_name(Erlang) ->
    {Erlang, 0}.

last_at(B) ->
    case binary:matches(B, <<"@">>) of
        [] -> [B];
        Ms ->
            {Pos, 1} = lists:last(Ms),
            [binary:part(B, 0, Pos), binary:part(B, Pos + 1, byte_size(B) - Pos - 1)]
    end.

%% ---------------------------------------------------------------------------------------
%% Rendering

-spec finish(term(), fun((term()) -> binary())) -> term().
finish(#{frames := Frames} = R, Render) ->
    R#{frames := [case F of
                      #{vars := Vs} ->
                          F#{vars := [history(V#{value := preview(secret_name(V), Val, Render)},
                                              Render)
                                      || #{value := Val} = V <- Vs]};
                      _ ->
                          F
                  end || F <- Frames]};
finish(Other, _) ->
    Other.

%% The name a value is masked by: a pipeline stage's by its function (`fetch_token`).
secret_name(#{pipe := #{label := L}}) -> L;
secret_name(#{name := N}) -> N.

history(#{history := H, name := Name} = V, Render) ->
    V#{history := [preview(Name, X, Render) || X <- H]};
history(V, _) ->
    V.

preview(Name, {value, V}, Render) ->
    case secret(strip(Name)) of
        true -> <<"*****">>;
        false -> Render(V)
    end;
preview(_Name, {too_large, Words}, _) ->
    iolist_to_binary(io_lib:format("<large term, ~b words>", [Words]));
preview(_Name, unavailable, _) ->
    <<"<not available in this frame>">>;
preview(_Name, {skipped, _}, _) ->
    <<"<not read>">>.

strip(<<"_", N/binary>>) -> strip(N);
strip(N) -> N.

secret(K) ->
    F = case get(iridis_dbg_secret) of
            undefined -> fun is_secret/1;
            Fun -> Fun
        end,
    try F(K) =:= true
    catch _:_ -> false
    end.

%% Built-in default: a key or name containing one of these words (case and `_`/`-`
%% ignored). The helper passes its fuller list (ADR 0103).
-spec is_secret(term()) -> boolean().
is_secret(K) when is_atom(K) -> is_secret(atom_to_binary(K, utf8));
is_secret(K) when is_binary(K), byte_size(K) =< 64 ->
    N = << <<(lower(C))>> || <<C>> <= K, C =/= $_, C =/= $-, C =/= $. >>,
    binary:match(N, [<<"password">>, <<"passwd">>, <<"secret">>, <<"token">>,
                     <<"apikey">>, <<"privatekey">>, <<"credential">>, <<"cookie">>,
                     <<"signingsalt">>, <<"encryptionsalt">>]) =/= nomatch;
is_secret(_) -> false.

lower(C) when C >= $A, C =< $Z -> C + 32;
lower(C) -> C.

%% Previews: `Kernel.inspect/2` (limit 20, printable_limit 120) on a copy with secret-keyed
%% fields masked; the Erlang format when Elixir is not loaded.
-spec render(term()) -> binary().
render(V) ->
    Masked = mask(V),
    Text = case erlang:function_exported('Elixir.Kernel', inspect, 2) of
               true ->
                   try 'Elixir.Kernel':inspect(Masked, [{limit, 20}, {printable_limit, 120}])
                   catch _:_ -> fallback(Masked)
                   end;
               false ->
                   fallback(Masked)
           end,
    cut(Text).

%% `inspect` of a masked copy, cut to Max bytes (evaluation results, log points).
-spec render_bounded(term(), pos_integer()) -> binary().
render_bounded(V, Max) ->
    Masked = mask(V),
    Text = case erlang:function_exported('Elixir.Kernel', inspect, 2) of
               true ->
                   try 'Elixir.Kernel':inspect(Masked, [{limit, 50}, {printable_limit, Max}])
                   catch _:_ -> fallback(Masked)
                   end;
               false ->
                   fallback(Masked)
           end,
    cut(Text, Max).

%% No user code: used by the agent when a reader timed out.
-spec fallback(term()) -> binary().
fallback(V) ->
    cut(iolist_to_binary(io_lib:format("~0tP", [V, 12]))).

cut(B) -> cut(B, ?PREVIEW_BYTES).

cut(B, Max) when is_binary(B), byte_size(B) =< Max -> B;
cut(B, Max) when is_binary(B) ->
    Head = binary:part(B, 0, Max),
    %% Do not cut a UTF-8 sequence in half.
    Valid = case unicode:characters_to_binary(Head) of
                Ok when is_binary(Ok) -> Ok;
                {_, Ok, _} -> Ok
            end,
    <<Valid/binary, "...">>;
cut(Other, Max) ->
    cut(iolist_to_binary(io_lib:format("~0tP", [Other, 12])), Max).

-spec mask(term()) -> term().
mask(V) ->
    {Out, _} = mask(V, 6, ?MASK_NODES),
    Out.

mask(V, _D, N) when N =< 0 -> {V, N};
mask(V, 0, N) -> {V, N};
mask(V, D, N) when is_map(V) ->
    maps:fold(fun(K, X, {Acc, N0}) ->
                      case secret(K) andalso X =/= nil
                           andalso X =/= undefined of
                          true -> {Acc#{K => <<"*****">>}, N0 - 1};
                          false ->
                              {X1, N1} = mask(X, D - 1, N0 - 1),
                              {Acc#{K => X1}, N1}
                      end
              end, {V, N}, V);
mask([{K, X} | T], D, N) when is_atom(K) ->
    {H1, N1} = case secret(K) of
                   true -> {{K, <<"*****">>}, N - 1};
                   false ->
                       {X1, Nx} = mask(X, D - 1, N - 1),
                       {{K, X1}, Nx}
               end,
    {T1, N2} = mask(T, D, N1),
    {[H1 | T1], N2};
mask([H | T], D, N) ->
    {H1, N1} = mask(H, D - 1, N - 1),
    {T1, N2} = mask(T, D, N1),
    {[H1 | T1], N2};
mask(V, D, N) when is_tuple(V), tuple_size(V) =< 16 ->
    {L, N1} = mask(tuple_to_list(V), D, N),
    {list_to_tuple(L), N1};
mask(V, _D, N) ->
    {V, N}.

%% ---------------------------------------------------------------------------------------

source(M, #{sources := S}) when is_map_key(M, S) -> maps:get(M, S);
source(M, _) ->
    case ?TRY(M:module_info(compile)) of
        CI when is_list(CI) ->
            case proplists:get_value(source, CI) of
                P when is_list(P) -> unicode:characters_to_binary(P);
                _ -> undefined
            end;
        _ ->
            undefined
    end.

%% ---------------------------------------------------------------------------------------
%% Values for evaluation and value pages (DBG-05)

%% The values of the Elixir variables Want (binaries; `all`) of frame Which of the paused
%% Pid, copied whole up to ?EVAL_WORDS words each; only those are copied. Runs in the
%% caller (a short-lived process the agent spawned), with the paused process suspended
%% while its stack is read. Hygienic macro variables are not part of a binding.
%% {ok, [{Name, Value}], #{mfa, line, too_large => [Name]}} | {error, running | dead | no_frame}.
-spec binding(pid(), top | {frame, non_neg_integer()}, all | [binary()], map()) ->
          {ok, [{binary(), term()}], map()} | {error, atom()}.
binding(Pid, Which, Want, Ctx) ->
    Ctx1 = Ctx#{slot_words => 0, peek_words => ?EVAL_WORDS, want => Want},
    case raw(Pid, Which, Ctx1) of
        #{frames := _} = Raw ->
            case binding_in(Raw, all) of
                fallback -> {error, no_frame};
                R -> R
            end;
        running -> {error, running};
        _ -> {error, dead}
    end.

%% The binding from a copied frame; `fallback` when a wanted value was too large for it.
binding_in(#{frames := Frames}, Want) ->
    case [F || #{vars := _} = F <- Frames] of
        [#{vars := Vs, mfa := MFA, line := Line} | _] ->
            Plain = [V || #{name := N} = V <- Vs, not is_map_key(macro, V),
                          not is_map_key(pipe, V),
                          Want =:= all orelse lists:member(N, Want)],
            Big = [N || #{name := N, value := {too_large, _}} <- Plain],
            case Big =/= [] andalso Want =/= all of
                true ->
                    fallback;
                false ->
                    {ok, [{N, X} || #{name := N, value := {value, X}} <- Plain],
                     #{mfa => MFA, line => Line, too_large => Big}}
            end;
        [] ->
            {error, no_frame}
    end;
binding_in(_, _) ->
    {error, no_frame}.

%% One variable's value at Path (ADR 0294's steps), a page from Offset when Offset > 0,
%% bounded by Bound (`fun(Term, Opts) -> {Bounded, #{truncated, masked}}`, the transport's;
%% iridis_helper_term:bound/2 over the helper channel). A secret-named variable, or a path
%% through a secret key, answers the masked marker.
%% {ok, #{value, truncated, masked, remaining}} | {error, Reason}.
-spec value(pid(), top | {frame, non_neg_integer()}, {binary(), module() | none}, map(), map()) ->
          {ok, map()} | {error, atom()}.
value(Pid, Which, {Name, Macro}, Req, Ctx) ->
    Ctx1 = Ctx#{slot_words => 0, peek_words => ?EVAL_WORDS,
                want => case Macro of none -> [Name]; _ -> all end},
    case raw(Pid, Which, Ctx1) of
        #{frames := _} = Raw ->
            case value_in(Raw, {Name, Macro}, Req, Ctx) of
                fallback -> {error, too_large};
                R -> R
            end;
        running -> {error, running};
        _ -> {error, dead}
    end.

value_in(#{frames := Frames}, {Name, Macro}, Req, Ctx) ->
    Vs = lists:append([Vs0 || #{vars := Vs0} <- Frames]),
    Match = [V || #{name := N} = V <- Vs, N =:= Name, maps:get(macro, V, none) =:= Macro],
    case Match of
        [#{value := {value, X}} = V | _] ->
            case secret(strip(secret_name(V))) of
                true -> {ok, masked_answer()};
                false -> answer(select(X, Req, Ctx))
            end;
        [#{value := {too_large, _}} | _] -> fallback;
        [_ | _] -> {error, unavailable};
        [] -> {error, no_variable}
    end;
value_in(_, _, _, _) ->
    {error, no_frame}.

%% #{error => changed}: the path or page no longer exists in the value.
-spec answer(map()) -> {ok, map()} | {error, atom()}.
answer(#{error := E}) -> {error, E};
answer(M) -> {ok, M}.

masked_answer() ->
    #{value => {'$iridis', masked, term}, truncated => false, masked => 1, remaining => 0}.

%% The part of V that Req (`path`, `offset`, `elems`, bounds) selects, bounded.
select(V, Req, Ctx) ->
    Path = maps:get(path, Req, []),
    Offset = maps:get(offset, Req, 0),
    Elems = maps:get(elems, Req, 100),
    case walk(V, Path, true) of
        masked ->
            masked_answer();
        changed ->
            #{error => changed};
        {ok, Sub} when Offset > 0 ->
            %% Paging into {secret_key, Value} would show Value unmasked.
            case is_tuple(Sub) andalso tuple_size(Sub) =:= 2 andalso secret(element(1, Sub)) of
                true ->
                    masked_answer();
                false ->
                    case page(Sub, Offset, Elems) of
                        {ok, Page, Remaining} -> bounded(Page, Remaining, Req, Ctx);
                        changed -> #{error => changed}
                    end
            end;
        {ok, Sub} ->
            bounded(Sub, 0, Req, Ctx)
    end.

bounded(T, Remaining, Req, Ctx) ->
    Bound = maps:get(bound, Ctx, fun default_bound/2),
    Opts = maps:with([depth, elems, bin, budget], Req),
    {B, #{truncated := Tr, masked := M}} = Bound(T, Opts#{mask => true}),
    #{value => B, truncated => Tr orelse Remaining > 0, masked => M, remaining => Remaining}.

%% Without a transport's bound: masked by key, uncut.
default_bound(T, _Opts) ->
    {mask(T), #{truncated => false, masked => 0}}.

%% Path steps (ADR 0294): {elem, I} into a tuple or list; {key, {atom, Text} | {bin, B} |
%% {int, I} | {pos, I}} into a map. Atom keys are matched by text. With Mask, a step through
%% a secret key (or into a secret `{key, value}` pair's value) answers `masked`.
-spec walk(term(), list(), boolean()) -> {ok, term()} | masked | changed.
walk(T, [], _Mask) ->
    {ok, T};
walk(T, [{elem, I} | Rest], Mask) when is_tuple(T), is_integer(I), I >= 0, I < tuple_size(T) ->
    case Mask andalso tuple_size(T) =:= 2 andalso I =:= 1 andalso secret(element(1, T)) of
        true -> masked;
        false -> walk(element(I + 1, T), Rest, Mask)
    end;
walk(T, [{elem, I} | Rest], Mask) when is_list(T), is_integer(I), I >= 0 ->
    case nth(T, I) of
        {ok, X} -> walk(X, Rest, Mask);
        error -> changed
    end;
walk(T, [{key, K} | Rest], Mask) when is_map(T) ->
    case find_key(maps:iterator(T), K, 0) of
        {ok, Key, V} ->
            case Mask andalso secret(Key) of
                true -> masked;
                false -> walk(V, Rest, Mask)
            end;
        error ->
            changed
    end;
walk(_, _, _) ->
    changed.

nth([X | _], 0) -> {ok, X};
nth([_ | T], I) -> nth(T, I - 1);
nth(_, _) -> error.

find_key(It, Spec, Pos) ->
    case maps:next(It) of
        none -> error;
        {K, V, It1} ->
            case key_matches(K, Spec, Pos) of
                true -> {ok, K, V};
                false -> find_key(It1, Spec, Pos + 1)
            end
    end.

key_matches(K, {atom, Text}, _) when is_atom(K), is_binary(Text) -> atom_to_binary(K, utf8) =:= Text;
key_matches(K, {bin, B}, _) when is_binary(K) -> K =:= B;
key_matches(K, {int, I}, _) when is_integer(K) -> K =:= I;
key_matches(_, {pos, I}, Pos) -> I =:= Pos;
key_matches(_, _, _) -> false.

%% Elements [Offset, Offset + N) of a collection and how many follow (maps in iterator
%% order, without a struct's `__struct__`).
-spec page(term(), non_neg_integer(), pos_integer()) -> {ok, term(), non_neg_integer()} | changed.
page(T, Offset, N) when is_list(T) ->
    case skip(T, Offset) of
        {ok, Tail} ->
            {Page, Rest} = split_n(Tail, N, []),
            {ok, Page, count_proper(Rest, 0)};
        error -> changed
    end;
page(T, Offset, N) when is_tuple(T), Offset =< tuple_size(T) ->
    Last = min(tuple_size(T), Offset + N),
    {ok, list_to_tuple([element(I, T) || I <- lists:seq(Offset + 1, Last)]), tuple_size(T) - Last};
page(T, Offset, N) when is_map(T) ->
    Size = map_size(T) - case maps:is_key('__struct__', T) of true -> 1; false -> 0 end,
    case Offset =< Size of
        true ->
            Pairs = map_page(maps:iterator(T), Offset, N, []),
            {ok, maps:from_list(Pairs), Size - Offset - length(Pairs)};
        false ->
            changed
    end;
page(_, _, _) ->
    changed.

skip(L, 0) -> {ok, L};
skip([_ | T], I) -> skip(T, I - 1);
skip(_, _) -> error.

split_n(Rest, 0, Acc) -> {lists:reverse(Acc), Rest};
split_n([H | T], N, Acc) -> split_n(T, N - 1, [H | Acc]);
split_n(Rest, _, Acc) -> {lists:reverse(Acc), Rest}.

count_proper([_ | T], N) -> count_proper(T, N + 1);
count_proper(_, N) -> N.

map_page(_It, _Skip, 0, Acc) ->
    lists:reverse(Acc);
map_page(It, Skip, N, Acc) ->
    case maps:next(It) of
        none -> lists:reverse(Acc);
        {'__struct__', _, It1} -> map_page(It1, Skip, N, Acc);
        {_, _, It1} when Skip > 0 -> map_page(It1, Skip - 1, N, Acc);
        {K, V, It1} -> map_page(It1, 0, N - 1, [{K, V} | Acc])
    end.
