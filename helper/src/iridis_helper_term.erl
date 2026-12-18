%% Bounded, type-preserving copies of arbitrary terms (spec §8.8.2), made before encoding.
%%
%% The output is an ordinary Erlang term (so it encodes with term_to_binary/1 and keeps ETF's
%% type tags: atoms, integers, floats, binaries, tuples, lists, maps, pids, ports, refs) in
%% which anything that exceeds a limit is replaced by a marker tuple whose first element is
%% the atom '$iridis' (ADR 0102):
%%
%%   {'$iridis', more, Kind, Partial, Omitted}  collection (tuple | list | map) cut to its
%%                                              first elements; Partial has the same kind
%%   {'$iridis', depth, Kind, Size}             subterm below the depth limit
%%   {'$iridis', budget, Kind, Size}            subterm dropped because the response byte
%%                                              budget was used up
%%   {'$iridis', binary, Prefix, Size}          binary above the byte limit (Prefix kept)
%%   {'$iridis', bitstring, Prefix, Bits}       bitstring above the byte limit
%%   {'$iridis', bigint, Bytes}                 integer whose encoding exceeds the byte limit
%%   {'$iridis', 'fun', Module, Name, Arity}    fun (its environment is never copied out)
%%   {'$iridis', masked, Kind}                  value of a secret-named field (G12)
%%   {'$iridis', masked_url, Redacted}          binary with a URL password replaced
%%   {'$iridis', escaped, Tuple}                a user tuple that itself starts with
%%                                              '$iridis', so markers stay unambiguous
%%
%% Size is bounded in one pass: every node gets a fair share of its parent's remaining byte
%% budget (unused share flows to later siblings), so a large state shows all of its top-level
%% structure with deep parts cut evenly, instead of the first branch in full and nothing
%% else. Costs are estimated from erlang:external_size/1 for leaves plus header sizes; the
%% encoded result stays within the budget plus a small constant.
%%
%% Never converts strings to atoms, never calls Inspect, format_status or any user code.
-module(iridis_helper_term).

-export([bound/2, bound_small/1, defaults/0, is_secret/1]).

-define(TAG, '$iridis').
%% Smallest budget share worth descending into; also a marker's approximate size.
-define(MIN_ITEM, 32).

-record(l, {depth :: pos_integer(), elems :: pos_integer(), bin :: non_neg_integer(),
            mask :: boolean()}).

%% Spec §8.8.2 defaults.
-spec defaults() -> map().
defaults() ->
    #{depth => 8, elems => 100, bin => 4096, budget => 1048576, mask => true}.

-spec bound(term(), map()) -> {term(), #{truncated := boolean(), masked := non_neg_integer()}}.
bound(Term, Opts0) ->
    Opts = maps:merge(defaults(), Opts0),
    L = #l{depth = clamp(maps:get(depth, Opts), 1, 64),
           elems = clamp(maps:get(elems, Opts), 1, 100000),
           bin = clamp(maps:get(bin, Opts), 0, 1048576),
           mask = maps:get(mask, Opts) =/= false},
    Budget = clamp(maps:get(budget, Opts), 64, 16777216),
    {Out, _Cost, {T, M}} = b(Term, 0, Budget, L, {false, 0}),
    {Out, #{truncated => T, masked => M}}.

%% For small diagnostic terms (child IDs, nodedown reasons).
-spec bound_small(term()) -> term().
bound_small(Term) ->
    element(1, bound(Term, #{depth => 3, elems => 16, bin => 256, budget => 1024})).

clamp(V, Lo, Hi) when is_integer(V) -> max(Lo, min(Hi, V));
clamp(_, Lo, _) -> Lo.

cut({_, M}) -> {true, M}.
masked({T, M}) -> {T, M + 1}.

%% b(Term, Depth, Budget, Limits, Acc) -> {Bounded, EstimatedCost, Acc}
b(T, _D, B, L, Acc) when is_binary(T) ->
    binary(T, B, L, Acc);
b(T, _D, B, L, Acc) when is_bitstring(T) ->
    Lim = min(L#l.bin, max(0, B - ?MIN_ITEM)),
    case byte_size(T) =< Lim of
        true -> {T, byte_size(T) + 7, Acc};
        false ->
            <<P:Lim/binary, _/bitstring>> = T,
            {{?TAG, bitstring, P, bit_size(T)}, Lim + ?MIN_ITEM, cut(Acc)}
    end;
b(T, _D, B, L, Acc) when is_integer(T) ->
    C = erlang:external_size(T) - 1,
    if
        C > L#l.bin; C > B, C > ?MIN_ITEM -> {{?TAG, bigint, C}, ?MIN_ITEM, cut(Acc)};
        true -> {T, C, Acc}
    end;
b(T, _D, _B, _L, Acc) when is_function(T) ->
    {module, M} = erlang:fun_info(T, module),
    {name, N} = erlang:fun_info(T, name),
    {arity, A} = erlang:fun_info(T, arity),
    {{?TAG, 'fun', M, N, A}, ?MIN_ITEM + 8, Acc};
b(T, D, B, L, Acc) when is_tuple(T) ->
    tuple(T, D, B, L, Acc);
b(T, D, B, L, Acc) when is_list(T) ->
    list(T, D, B, L, Acc);
b(T, D, B, L, Acc) when is_map(T) ->
    map(T, D, B, L, Acc);
b(T, _D, B, _L, Acc) ->
    %% atom, float, pid, port, reference
    C = erlang:external_size(T) - 1,
    case C =< B orelse C =< ?MIN_ITEM of
        true -> {T, C, Acc};
        false -> {{?TAG, budget, kind(T), 1}, ?MIN_ITEM, cut(Acc)}
    end.

binary(T, B, L, Acc0) ->
    {T1, Acc} = case L#l.mask of
                    true -> mask_url(T, Acc0);
                    false -> {T, Acc0}
                end,
    Size = byte_size(T),
    Lim = min(L#l.bin, max(0, B - ?MIN_ITEM)),
    case T1 of
        {masked_url, R} when byte_size(R) =< Lim ->
            {{?TAG, masked_url, R}, byte_size(R) + ?MIN_ITEM, Acc};
        {masked_url, _} ->
            {{?TAG, masked, binary}, ?MIN_ITEM, Acc};
        _ when Size =< Lim ->
            {T, Size + 5, Acc};
        _ ->
            %% Copy the prefix so the response does not pin a large refc binary.
            {{?TAG, binary, binary:copy(binary:part(T, 0, Lim)), Size},
             Lim + ?MIN_ITEM, cut(Acc)}
    end.

tuple(T, D, _B, L, Acc) when D >= L#l.depth ->
    {{?TAG, depth, tuple, tuple_size(T)}, ?MIN_ITEM, cut(Acc)};
tuple(T, D, B, L, Acc) when tuple_size(T) > 0, element(1, T) =:= ?TAG ->
    {Out, C, Acc1} = tuple_items(T, D, B - ?MIN_ITEM, L, Acc),
    {{?TAG, escaped, Out}, C + ?MIN_ITEM, Acc1};
tuple({K, V}, D, B, L = #l{mask = true}, Acc) when is_atom(K); is_binary(K) ->
    %% Keyword lists, proplists and records-as-pairs: {password, "..."}.
    case secret(K, L) of
        true ->
            {Kb, KC, Acc1} = b(K, D + 1, B, L, Acc),
            {{Kb, {?TAG, masked, kind(V)}}, KC + ?MIN_ITEM, masked(Acc1)};
        false ->
            tuple_items({K, V}, D, B, L, Acc)
    end;
tuple(T, D, B, L, Acc) ->
    tuple_items(T, D, B, L, Acc).

tuple_items(T, D, B, L, Acc) ->
    N = tuple_size(T),
    K = take(N, B - 5, L),
    case K of
        0 when N > 0 ->
            {{?TAG, budget, tuple, N}, ?MIN_ITEM, cut(Acc)};
        _ ->
            {Items, C, Acc1} = items([element(I, T) || I <- lists:seq(1, K)], D + 1, B - 5, L, Acc),
            Out = list_to_tuple(Items),
            more(tuple, Out, N - K, C + 5, Acc1)
    end.

list([], _D, _B, _L, Acc) ->
    {[], 1, Acc};
list(T, D, _B, L, Acc) when D >= L#l.depth ->
    {{?TAG, depth, list, count(T, 0)}, ?MIN_ITEM, cut(Acc)};
list(T, D, B, L, Acc) ->
    {Prefix, Tail, N} = split(T, L#l.elems + 1),
    K = take(N, B - 6, L),
    case K of
        0 ->
            {{?TAG, budget, list, N + count(Tail, 0)}, ?MIN_ITEM, cut(Acc)};
        _ ->
            {Kept, _} = lists:split(K, Prefix),
            {Items, C, Acc1} = items(Kept, D + 1, B - 6, L, Acc),
            case K =:= N andalso not is_list(Tail) of
                true ->
                    %% Improper list that fits: keep its (bounded) tail.
                    {TailB, TC, Acc2} = b(Tail, D + 1, max(0, B - 6 - C), L, Acc1),
                    {improper(Items, TailB), C + TC + 6, Acc2};
                false ->
                    Omitted = (N - K) + count(Tail, 0),
                    more(list, Items, Omitted, C + 6, Acc1)
            end
    end.

improper([X], Tail) -> [X | Tail];
improper([X | Rest], Tail) -> [X | improper(Rest, Tail)].

%% Up to Max elements of a possibly improper list, the rest, and how many were taken.
split(L, Max) -> split(L, Max, [], 0).
split([H | T], Max, Acc, N) when N < Max -> split(T, Max, [H | Acc], N + 1);
split(Rest, _Max, Acc, N) -> {lists:reverse(Acc), Rest, N}.

count([_ | T], N) -> count(T, N + 1);
count(_, N) -> N.

map(T, D, _B, L, Acc) when D >= L#l.depth ->
    {{?TAG, depth, map, map_size(T)}, ?MIN_ITEM, cut(Acc)};
map(T, D, B, L, Acc) ->
    N = map_size(T),
    K = take(N, B - 5, L),
    case K of
        0 when N > 0 ->
            {{?TAG, budget, map, N}, ?MIN_ITEM, cut(Acc)};
        _ ->
            %% Keep an Elixir struct's __struct__ key even when the map is cut.
            Pairs = case maps:find('__struct__', T) of
                        {ok, S} when K < N -> [{'__struct__', S} | next(maps:iterator(T), K - 1, '__struct__')];
                        _ -> next(maps:iterator(T), K, none)
                    end,
            {Out, C, Acc1} = pairs(Pairs, D + 1, B - 5, L, length(Pairs), [], 0, Acc),
            more(map, maps:from_list(Out), N - K, C + 5, Acc1)
    end.

next(_It, 0, _Skip) -> [];
next(It, K, Skip) ->
    case maps:next(It) of
        none -> [];
        {Skip, _V, It1} -> next(It1, K, Skip);
        {Key, V, It1} -> [{Key, V} | next(It1, K - 1, Skip)]
    end.

pairs([], _D, _B, _L, _Left, Out, C, Acc) ->
    {Out, C, Acc};
pairs([{K, V} | Rest], D, B, L, Left, Out, C, Acc) ->
    Share = (B - C) div Left,
    {Kb, KC, Acc1} = b(K, D, Share, L, Acc),
    {Vb, VC, Acc2} = case L#l.mask andalso secret(K, L) of
                         true -> {{?TAG, masked, kind(V)}, ?MIN_ITEM, masked(Acc1)};
                         false -> b(V, D, max(0, Share - KC), L, Acc1)
                     end,
    pairs(Rest, D, B, L, Left - 1, [{Kb, Vb} | Out], C + KC + VC, Acc2).

%% Bounds items left to right, each with a fair share of what is left.
items(Items, D, B, L, Acc) ->
    items(Items, D, B, L, length(Items), [], 0, Acc).

items([], _D, _B, _L, _Left, Out, C, Acc) ->
    {lists:reverse(Out), C, Acc};
items([X | Rest], D, B, L, Left, Out, C, Acc) ->
    Share = max(0, B - C) div Left,
    {Xb, XC, Acc1} = b(X, D, Share, L, Acc),
    items(Rest, D, B, L, Left - 1, [Xb | Out], C + XC, Acc1).

%% How many of N elements to keep: the element limit, and no more than the budget can give
%% a minimal share each.
take(N, B, L) ->
    min(min(N, L#l.elems), max(0, B) div ?MIN_ITEM).

more(_Kind, Out, 0, C, Acc) -> {Out, C, Acc};
more(Kind, Out, Omitted, C, Acc) -> {{?TAG, more, Kind, Out, Omitted}, C + ?MIN_ITEM, cut(Acc)}.

kind(T) when is_atom(T) -> atom;
kind(T) when is_integer(T) -> integer;
kind(T) when is_float(T) -> float;
kind(T) when is_binary(T) -> binary;
kind(T) when is_bitstring(T) -> bitstring;
kind(T) when is_list(T) -> list;
kind(T) when is_tuple(T) -> tuple;
kind(T) when is_map(T) -> map;
kind(T) when is_pid(T) -> pid;
kind(T) when is_port(T) -> port;
kind(T) when is_reference(T) -> reference;
kind(T) when is_function(T) -> 'fun'.

%% ---------------------------------------------------------------------------------------
%% Secret masking (spec §8.8.2, G12; ADR 0103). Best-effort, by field name only.

%% Field-name fragments, matched against the name lowercased with `_`, `-`, `.` and spaces
%% removed (so `api_key`, `apiKey`, `API-KEY` all match "apikey").
secret_words() ->
    [<<"password">>, <<"passwd">>, <<"passphrase">>, <<"pwd">>, <<"secret">>, <<"token">>,
     <<"apikey">>, <<"privatekey">>, <<"privkey">>, <<"accesskey">>, <<"authkey">>,
     <<"signingkey">>, <<"encryptionkey">>, <<"credential">>, <<"cookie">>,
     <<"authorization">>, <<"bearer">>, <<"salt">>].

-spec is_secret(term()) -> boolean().
is_secret(K) ->
    secret(K, #l{depth = 1, elems = 1, bin = 0, mask = true}).

secret(K, L) when is_atom(K) -> secret_name(atom_to_binary(K, utf8), L);
secret(K, L) when is_binary(K), byte_size(K) =< 64 -> secret_name(K, L);
secret(_, _) -> false.

secret_name(Name, _L) ->
    binary:match(normalize(Name, <<>>), pattern()) =/= nomatch.

%% Compiled once per worker process (a request), on first use.
pattern() ->
    case get(iridis_secret_pattern) of
        undefined ->
            P = binary:compile_pattern(secret_words()),
            put(iridis_secret_pattern, P),
            P;
        P ->
            P
    end.

normalize(<<C, R/binary>>, Acc) when C >= $A, C =< $Z -> normalize(R, <<Acc/binary, (C + 32)>>);
normalize(<<C, R/binary>>, Acc) when C =:= $_; C =:= $-; C =:= $.; C =:= $\s -> normalize(R, Acc);
normalize(<<C, R/binary>>, Acc) -> normalize(R, <<Acc/binary, C>>);
normalize(<<>>, Acc) -> Acc.

%% `scheme://user:password@host...` -> password replaced by `*****` (first URL only).
mask_url(Bin, Acc) when byte_size(Bin) < 8 ->
    {Bin, Acc};
mask_url(Bin, Acc) ->
    case binary:match(Bin, <<"://">>) of
        nomatch ->
            {Bin, Acc};
        {P, 3} ->
            Start = P + 3,
            Rest = binary:part(Bin, Start, byte_size(Bin) - Start),
            End = case binary:match(Rest, [<<"/">>, <<"?">>, <<"#">>, <<" ">>]) of
                      nomatch -> byte_size(Rest);
                      {E, _} -> E
                  end,
            Auth = binary:part(Rest, 0, End),
            case binary:matches(Auth, <<"@">>) of
                [] ->
                    {Bin, Acc};
                Ats ->
                    {At, 1} = lists:last(Ats),
                    UserInfo = binary:part(Auth, 0, At),
                    case binary:match(UserInfo, <<":">>) of
                        {C, 1} when C + 1 < At ->
                            Before = binary:part(Bin, 0, Start + C + 1),
                            After = binary:part(Bin, Start + At, byte_size(Bin) - Start - At),
                            {{masked_url, <<Before/binary, "*****", After/binary>>}, masked(Acc)};
                        _ ->
                            {Bin, Acc}
                    end
            end
    end.
