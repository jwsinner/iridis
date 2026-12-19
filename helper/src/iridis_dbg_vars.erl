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

-export([read/3, finish/2, elixir_name/1, name_vars/2, render/1, fallback/1, is_secret/1]).

%% Words copied per slot when the whole stack is read, and for a top-frame preview.
-define(SLOT_WORDS, 512).
-define(PREVIEW_WORDS, 65536).
-define(MAX_FRAMES, 64).
-define(MAX_VARS, 64).
-define(PREVIEW_BYTES, 480).
-define(MASK_NODES, 4000).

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
    ok.

raw(Pid, Which, Ctx) ->
    case ?TRY(erlang:suspend_process(Pid)) of
        true ->
            try erl_debugger:stack_frames(Pid, ?SLOT_WORDS) of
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
                  Base = #{frame => No, mfa => MFA, line => Line, file => source(M, Ctx)},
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
                    Capture = iridis_dbg_table:capture_line(
                                maps:get(M, maps:get(analyses, Ctx, #{}), #{}), {F, A}, Line),
                    Raw = [{Name, value(Pid, Src, No, BpNo, X, Ys)} || {Name, Src} <- Vs],
                    {name_vars(Raw, Capture), Exact}
            end
    end.

is_catch({'catch', _}) -> true;
is_catch(_) -> false.

%% {Value, Slot}: Value is {value, V} | {too_large, Words} | unavailable.
value(_Pid, {value, V}, _No, _BpNo, _X, _Ys) ->
    {{value, V}, literal};
value(Pid, {x, N} = S, _No, BpNo, X, _Ys) when is_list(X), N < length(X) ->
    {bigger(Pid, BpNo, N, lists:nth(N + 1, X)), S};
value(Pid, {y, N} = S, No, _BpNo, _X, Ys) when N < length(Ys) ->
    {bigger(Pid, No, N, lists:nth(N + 1, Ys)), S};
value(_Pid, S, _No, _BpNo, _X, _Ys) ->
    {unavailable, S}.

%% A value above the stack read's bound gets one more read with the preview bound.
bigger(Pid, FrameNo, Slot, {too_large, Words}) when Words =< ?PREVIEW_WORDS, FrameNo =/= none ->
    case ?TRY(erl_debugger:peek_stack_frame_slot(Pid, FrameNo, Slot, ?PREVIEW_WORDS + 1)) of
        {value, _} = V -> V;
        _ -> {too_large, Words}
    end;
bigger(_Pid, _FrameNo, _Slot, V) ->
    V.

%% Elixir names for one frame's variables, sorted by name.
-spec name_vars([{binary(), {term(), term()}}], boolean()) -> [map()].
name_vars(Raw, Capture) ->
    Named = [{elixir_name(N), V} || {N, V} <- Raw],
    Visible = lists:filtermap(
                fun({{capture, I}, V}) when Capture -> {true, {<<"&", (integer_to_binary(I))/binary>>, 0, V}};
                   ({{capture, _}, _}) -> false;
                   ({hidden, _}) -> false;
                   ({{Name, Vsn}, V}) -> {true, {Name, Vsn, V}}
                end, Named),
    Latest = lists:foldl(
               fun({Name, Vsn, V}, Acc) ->
                       case maps:find(Name, Acc) of
                           {ok, {Old, OldV, Sh}} when Old >= Vsn -> Acc#{Name := {Old, OldV, Sh + 1}};
                           {ok, {_, _, Sh}} -> Acc#{Name := {Vsn, V, Sh + 1}};
                           error -> Acc#{Name => {Vsn, V, 0}}
                       end
               end, #{}, Visible),
    Sorted = lists:sort([{Name, Vsn, V, Sh} || Name := {Vsn, V, Sh} <- Latest]),
    {Kept, _} = take(Sorted, ?MAX_VARS),
    [#{name => Name, value => Value, slot => Slot, rebound => Sh}
     || {Name, _Vsn, {Value, Slot}, Sh} <- Kept].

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
                          F#{vars := [V#{value := preview(Name, Val, Render)}
                                      || #{name := Name, value := Val} = V <- Vs]};
                      _ ->
                          F
                  end || F <- Frames]};
finish(Other, _) ->
    Other.

preview(Name, {value, V}, Render) ->
    case secret(strip(Name)) of
        true -> <<"*****">>;
        false -> Render(V)
    end;
preview(_Name, {too_large, Words}, _) ->
    iolist_to_binary(io_lib:format("<large term, ~b words>", [Words]));
preview(_Name, unavailable, _) ->
    <<"<not available in this frame>">>.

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

%% No user code: used by the agent when a reader timed out.
-spec fallback(term()) -> binary().
fallback(V) ->
    cut(iolist_to_binary(io_lib:format("~0tP", [V, 12]))).

cut(B) when is_binary(B), byte_size(B) =< ?PREVIEW_BYTES -> B;
cut(B) when is_binary(B) ->
    Head = binary:part(B, 0, ?PREVIEW_BYTES),
    %% Do not cut a UTF-8 sequence in half.
    Valid = case unicode:characters_to_binary(Head) of
                Ok when is_binary(Ok) -> Ok;
                {_, Ok, _} -> Ok
            end,
    <<Valid/binary, "...">>;
cut(Other) ->
    cut(iolist_to_binary(io_lib:format("~0tP", [Other, 12]))).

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
