%% Scratch-VM operations of the runtime helper: the macro viewer (ticket C-18, ADR 0500).
%%
%% Enabled only when the IDE starts a scratch VM for the macro viewer: it sets
%% IRIDIS_RUNTIME_SCRATCH=1 next to the channel variables, and `enable/0` (called by
%% iridis_helper at boot) reads and unsets it. In every other VM, the user's own runs
%% included, these methods do not exist (UNKNOWN_METHOD) and the capability bit is not sent:
%% the helper the user's application gets stays read-only (spec §8.8.4).
%%
%% MACRO_PREPARE compiles the expander (helper/elixir/iridis_scratch.ex, embedded in the IDE
%% and sent once per VM); MACRO_EXPAND runs one expansion in the request's worker process,
%% which the connection process kills on its deadline or on CANCEL (the kill switch for a
%% macro that loops; the IDE then restarts the VM).
-module(iridis_helper_scratch).

-export([enable/0, enabled/0, loaded/0, caps/0, inline/1, deadline/2, run/2]).

-define(VAR, "IRIDIS_RUNTIME_SCRATCH").
-define(CAP_SCRATCH, 128).

-define(M_MACRO_PREPARE, 16#0501).
-define(M_MACRO_EXPAND, 16#0502).

-define(E_FAILED, 9).
-define(E_NOT_SUPPORTED, 16#8002).
-define(E_BAD_REQUEST, 16#8005).

-define(PREPARE_TIMEOUT, 60000).
-define(EXPAND_TIMEOUT, 5000).

-spec enable() -> ok.
enable() ->
    case os:getenv(?VAR) of
        "1" ->
            os:unsetenv(?VAR),
            persistent_term:put({?MODULE, on}, true),
            _ = keys(),
            ok;
        false ->
            ok;
        _ ->
            os:unsetenv(?VAR),
            ok
    end.

%% Called by the scratch VM's `mix run -e` once the project and its code paths are loaded.
%% The helper attaches earlier, while Elixir is still booting, so MACRO_PREPARE waits for this.
-spec loaded() -> ok.
loaded() ->
    persistent_term:put({?MODULE, loaded}, true),
    ok.

wait_loaded(Ms) when Ms =< 0 ->
    false;
wait_loaded(Ms) ->
    case persistent_term:get({?MODULE, loaded}, false) of
        true ->
            true;
        false ->
            timer:sleep(20),
            wait_loaded(Ms - 20)
    end.

-spec enabled() -> boolean().
enabled() -> persistent_term:get({?MODULE, on}, false).

-spec caps() -> non_neg_integer().
caps() ->
    case enabled() of
        true -> ?CAP_SCRATCH;
        false -> 0
    end.

%% Request parameters are decoded with `binary_to_term(_, [safe])` before they reach us: every
%% key the host sends must already be an atom. Listing them here puts them in this module's
%% atom table, so they exist once the helper is loaded.
keys() ->
    [source, hash, caller, path, text, text_file, line, column, steps, full, kernel, macro, typed,
     macro_name, target, timeout].

-spec inline(non_neg_integer()) -> worker | unknown.
inline(M) when M =:= ?M_MACRO_PREPARE; M =:= ?M_MACRO_EXPAND ->
    case enabled() of
        true -> worker;
        false -> unknown
    end;
inline(_) ->
    unknown.

%% How long a worker may run before the connection process kills it (ms).
-spec deadline(non_neg_integer(), map()) -> pos_integer().
deadline(?M_MACRO_PREPARE, _P) -> ?PREPARE_TIMEOUT;
deadline(_, P) ->
    case maps:get(timeout, P, ?EXPAND_TIMEOUT) of
        T when is_integer(T) -> max(100, min(60000, T));
        _ -> ?EXPAND_TIMEOUT
    end.

-spec run(non_neg_integer(), map()) ->
          {ok, boolean(), binary()} | {error, non_neg_integer(), binary(), iodata()}.
run(?M_MACRO_PREPARE, #{source := Src, hash := Hash}) when is_binary(Src), is_integer(Hash) ->
    case persistent_term:get({?MODULE, expander}, none) of
        Hash ->
            {ok, false, term_to_binary(prepared(Hash))};
        _ ->
            case wait_loaded(?PREPARE_TIMEOUT - 5000) of
                true -> prepare(Src, Hash);
                false ->
                    {error, ?E_FAILED, <<"the project did not finish loading">>,
                     term_to_binary(#{})}
            end
    end;
run(?M_MACRO_PREPARE, _) ->
    {error, ?E_BAD_REQUEST, <<"MACRO_PREPARE needs source and hash">>, term_to_binary(#{})};
run(?M_MACRO_EXPAND, P) ->
    case persistent_term:get({?MODULE, expander}, none) of
        none ->
            {error, ?E_NOT_SUPPORTED, <<"the expander is not prepared">>, term_to_binary(#{})};
        _ ->
            Reply = 'Elixir.IridisScratch.Macro':expand(P),
            {ok, false, term_to_binary(Reply)}
    end.

prepare(Src, Hash) ->
    try
        _ = 'Elixir.Code':compile_string(Src, <<"iridis_scratch.ex">>),
        persistent_term:put({?MODULE, expander}, Hash),
        {ok, false, term_to_binary(prepared(Hash))}
    catch
        Class:Reason:Stack ->
            Msg = iolist_to_binary(io_lib:format("the expander did not compile (~p: ~0P at ~0P)",
                                                 [Class, Reason, 12,
                                                  lists:sublist(Stack, 3), 20])),
            {error, ?E_FAILED, Msg, term_to_binary(#{})}
    end.

prepared(Hash) ->
    Info = 'Elixir.IridisScratch.Macro':prepare(),
    Info#{hash => Hash}.
