%% Modules that exist only in memory, for the debug engine (DBG-08; ADRs 0610-0612).
%%
%% ExUnit test modules are compiled from `.exs` files and loaded from memory: there is no
%% `.beam` to recompile with `beam_debug_info` (iridis_dbg_compile reads the module's code
%% from its `.beam`). In a "Debug test" run an Elixir compiler tracer hands each such
%% module's bytecode here as it is defined (its `on_module` event, ADR 0610); the engine then
%% instruments from those bytes exactly as from a `.beam`, and loads them back on restore.
%%
%% A breakpoint in a module that is not compiled yet cannot name it as an atom (host
%% strings never become atoms, ADR 0525): the engine keeps it here by name and line
%% (`add_pending/3`), and `put/2` arms it in the engine as soon as the module is defined, in
%% the compiling process, before ExUnit can run a test of it.
%%
%% The run's barrier (ADR 0611): the IDE's ExUnit formatter waits in its `init` (which holds
%% the ExUnit runner) until the IDE has sent its breakpoints (`ready/0`, from the engine's
%% TEST_READY) and every test file of the run is compiled (`file_done/1`, from the tracer),
%% so the first test runs with every breakpoint armed.
%%
%% OTP-only, like the engine (ADR 0526). One public ETS table, owned by a process that
%% does nothing else; every operation is a few ETS calls in the caller's process, so the
%% engine never waits for this module and this module never waits for itself. Started only
%% in a debug test run: by the formatter's boot, or by the engine's first SET_PENDING or
%% TEST_READY if those come first (ADR 0980); without it every function is a no-op.
%%
%% Recompiled breakpoint modules (DBG-09; ADR 0914). The Phoenix code reloader and IEx's
%% `recompile` compile in the app's own VM, and the request that triggered the reload runs
%% the new code as soon as the compile returns: the engine's tick (1 s) would re-arm the
%% breakpoints after that request has gone by. While some module holds a breakpoint, this
%% module is also an Elixir compiler tracer (`trace/2`, in `Code`'s global `tracers`, which
%% Mix's compile.elixir keeps): at a breakpoint module's `on_module` event, in the process
%% that compiles it (Mix's compile has not loaded it yet; the `.beam` on disk is written
%% later), the engine instruments the new code from those bytes, loads it, and re-resolves
%% its breakpoints before the compile goes on. Bytes it is already instrumented from (a
%% test module this module's `put/2` armed in the same compile) are left alone. Every other event returns at once; with no breakpoint the
%% tracer is not installed at all. The engine owns the table of watched modules
%% (`reload_watch/1`), so it goes away with the engine.
-module(iridis_dbg_capture).

-export([start/0, put/2, lookup/1, file_done/1, ready/0, await/2,
         add_pending/3, remove_pending/2, pending_view/3, info/0]).
-export([trace/2, reload_watch/1, reload_check/0, reload_installed/0]).
-export([init/1]).

-define(TAB, iridis_dbg_capture).
%% Bytecode kept at most (the run's test modules; one file is usually < 1 MiB).
-define(MAX_BYTES, 64 * 1024 * 1024).
%% Pending breakpoints kept at most (the engine's own breakpoint limit).
-define(MAX_PENDING, 4096).
%% How long arming one pending breakpoint may take (instrumenting recompiles the module).
-define(ARM_MS, 30000).
%% Wake-up period of a waiting barrier (it is also woken by every change).
-define(POLL_MS, 50).

%% ---------------------------------------------------------------------------------------
%% Setup

%% Creates the table (idempotent). Never raises.
-spec start() -> ok | {error, term()}.
start() ->
    case erlang:whereis(?MODULE) of
        undefined ->
            Ref = make_ref(),
            {Pid, MRef} = spawn_monitor(?MODULE, init, [{self(), Ref}]),
            receive
                {Ref, Reply} ->
                    erlang:demonitor(MRef, [flush]),
                    Reply;
                {'DOWN', MRef, process, Pid, Why} ->
                    {error, Why}
            after 5000 ->
                exit(Pid, kill),
                erlang:demonitor(MRef, [flush]),
                {error, timeout}
            end;
        _ ->
            ok
    end.

-spec init({pid(), reference()}) -> ok.
init({Parent, Ref}) ->
    try register(?MODULE, self()) of
        true ->
            _ = ets:new(?TAB, [named_table, public, set, {read_concurrency, true}]),
            true = ets:insert(?TAB, {bytes, 0}),
            Parent ! {Ref, ok},
            owner()
    catch
        error:badarg ->
            %% Another caller started it first.
            Parent ! {Ref, ok},
            ok
    end.

owner() ->
    receive
        _ -> owner()
    end.

table() ->
    ets:whereis(?TAB) =/= undefined.

%% The table, created now if the formatter's boot has not got to it yet (ADR 0980). Only
%% the engine's SET_PENDING and TEST_READY call this, and a host sends those only to a
%% debug test run. The runtime helper starts before the formatter's boot hook (`-s` flags
%% run in order), and the IDE sends its breakpoints as soon as the helper connects: they
%% can arrive before Iridis.ExUnit.Debug.boot/0 has started this module. They were dropped
%% then (and the barrier waited 60 s for a TEST_READY it had already been sent).
ensure() ->
    table() orelse (start() =:= ok andalso table()).

%% ---------------------------------------------------------------------------------------
%% Bytecode

%% The bytecode of module M, just defined (called by the compiler tracer, in the process
%% that compiles M). Pending breakpoints of M are armed before this returns. Never raises.
-spec put(module(), binary()) -> ok | skipped.
put(M, Bin) when is_atom(M), is_binary(Bin) ->
    try
        case table() of
            false ->
                ok;
            true ->
                Size = byte_size(Bin),
                Old = case ets:lookup(?TAB, {mod, M}) of
                          [{_, B}] -> byte_size(B);
                          [] -> 0
                      end,
                case ets:update_counter(?TAB, bytes, {2, Size - Old}) of
                    N when N > ?MAX_BYTES ->
                        _ = ets:update_counter(?TAB, bytes, {2, Old - Size}),
                        skipped;
                    _ ->
                        Name = atom_to_binary(M, utf8),
                        true = ets:insert(?TAB, [{{mod, M}, Bin}, {{name, Name}, M}]),
                        arm(Name, M)
                end
        end
    catch
        _:_ -> ok
    end;
put(_, _) ->
    ok.

%% The captured bytecode of M (iridis_dbg_compile, for a module without a `.beam`).
-spec lookup(module()) -> {ok, binary()} | error.
lookup(M) ->
    try ets:lookup(?TAB, {mod, M}) of
        [{_, Bin}] -> {ok, Bin};
        [] -> error
    catch
        error:badarg -> error
    end.

%% Every pending breakpoint of the module named Name that the running engine set, armed in
%% it now (it answers each and reports it with BREAKPOINT_RESOLVED). Entries of an engine
%% that is gone are dropped: its owner re-sends its breakpoints when it attaches again.
arm(Name, M) ->
    Keys = ets:select(?TAB, [{{{pending, Name, '_'}, '_', '_'}, [], ['$_']}]),
    Agent = iridis_dbg:whereis(),
    lists:foreach(
      fun({Key, Spec, Owner}) ->
              case ets:take(?TAB, Key) of
                  [_] when Owner =:= Agent, is_pid(Agent) ->
                      {pending, _, Line} = Key,
                      _ = iridis_dbg:call(Agent, {arm_pending, M, Line, Spec}, ?ARM_MS),
                      ok;
                  _ ->
                      %% Taken by the engine itself (it saw M first), or a stale entry.
                      ok
              end
      end, Keys),
    ok.

%% ---------------------------------------------------------------------------------------
%% Pending breakpoints (called by the engine, iridis_dbg)

%% Keeps a breakpoint at Line of the module named Name (a binary: the module may not
%% exist yet); Spec is the engine's (scope and options), handed back when it arms. `{captured, M}` when M is already defined: the caller sets it as usual.
%% `pending` otherwise (in a VM where nothing calls put/2 it then never arms).
-spec add_pending(binary(), pos_integer(), term()) -> pending | {captured, module()}.
add_pending(Name, Line, Spec) when is_binary(Name), is_integer(Line) ->
    case ensure() of
        false ->
            pending;
        true ->
            Key = {pending, Name, Line},
            Count = ets:select_count(?TAB, [{{{pending, '_', '_'}, '_', '_'}, [], [true]}]),
            case Count >= ?MAX_PENDING andalso not ets:member(?TAB, Key) of
                true ->
                    pending;
                false ->
                    true = ets:insert(?TAB, {Key, Spec, self()}),
                    %% Insert first, then look: put/2 does the reverse, so one of the two
                    %% always sees the other (and only the one that takes the key arms it).
                    case ets:lookup(?TAB, {name, Name}) of
                        [{_, M}] ->
                            case ets:take(?TAB, Key) of
                                [_] -> {captured, M};
                                [] -> pending
                            end;
                        [] ->
                            pending
                    end
            end
    end.

-spec remove_pending(binary(), pos_integer()) -> boolean().
remove_pending(Name, Line) ->
    try ets:take(?TAB, {pending, Name, Line}) of
        [_] -> true;
        [] -> false
    catch
        error:badarg -> false
    end.

%% A pending breakpoint as the engine reports breakpoints (`bp_view`): the module by name,
%% unverified until it is compiled.
-spec pending_view(binary(), pos_integer(), term()) -> map().
pending_view(Name, Line, Scope) ->
    #{module => Name, requested_line => Line, line => undefined, status => unverified,
      reason => not_loaded, functions => [], scope => Scope, hits => 0}.

%% ---------------------------------------------------------------------------------------
%% Recompiled breakpoint modules (DBG-09)

-define(RELOAD_TAB, iridis_dbg_reload).
%% The longest a compile waits for the engine to instrument one recompiled module (it then
%% goes on, and the engine's tick re-arms the module within a second).
-define(RELOAD_MS, 5000).

%% Elixir compiler tracer ("Compilation tracers" in `Code`). Called for every event of every
%% compile in the VM while installed; all but a watched module's `on_module` return at once.
%% Never raises: a failure here must never fail the user's compile.
-spec trace(term(), map()) -> ok.
trace({on_module, Bin, _}, #{module := M}) when is_atom(M), is_binary(Bin) ->
    try ets:member(?RELOAD_TAB, M) of
        true -> reloaded(M, Bin);
        false -> ok
    catch
        _:_ -> ok
    end;
trace(_Event, _Env) ->
    ok.

%% Hands the new bytecode of M to the engine and waits (bounded) until it has instrumented
%% it. The reply goes to a monitor alias, so a late one is dropped, never left behind in the
%% compiling process's mailbox.
reloaded(M, Bin) ->
    case iridis_dbg:whereis() of
        Agent when is_pid(Agent), Agent =/= self() ->
            MRef = erlang:monitor(process, Agent, [{alias, reply_demonitor}]),
            Agent ! {iridis_dbg_reloaded, M, Bin, MRef},
            receive
                {MRef, _} -> ok;
                {'DOWN', MRef, process, _, _} -> ok
            after ?RELOAD_MS ->
                erlang:demonitor(MRef, [flush]),
                ok
            end;
        _ ->
            ok
    end.

%% The engine's breakpoint modules (called by the engine, which owns the table): the tracer
%% is installed while there is one, removed when there is none. Never raises.
-spec reload_watch([module()]) -> ok.
reload_watch(Ms) ->
    try
        case {ets:whereis(?RELOAD_TAB), Ms} of
            {undefined, []} ->
                ok;
            {undefined, _} ->
                _ = ets:new(?RELOAD_TAB, [named_table, protected, set, {read_concurrency, true}]),
                true = ets:insert(?RELOAD_TAB, [{M} || M <- Ms]),
                tracer(true);
            {_, []} ->
                true = ets:delete_all_objects(?RELOAD_TAB),
                tracer(false);
            {_, _} ->
                true = ets:delete_all_objects(?RELOAD_TAB),
                true = ets:insert(?RELOAD_TAB, [{M} || M <- Ms]),
                tracer(true)
        end
    catch
        _:_ -> ok
    end.

%% The engine's tick: a compile that started before the tracer was installed puts the
%% previous `tracers` back when it ends (Mix's compile.elixir restores the options it set),
%% so the tracer is installed again if a breakpoint module is watched.
-spec reload_check() -> ok.
reload_check() ->
    try ets:info(?RELOAD_TAB, size) of
        N when is_integer(N), N > 0 -> tracer(true);
        _ -> ok
    catch
        _:_ -> ok
    end.

%% Whether the tracer is in `Code`'s tracers (tests, diagnostics).
-spec reload_installed() -> boolean().
reload_installed() ->
    case tracers() of
        {ok, Ts} -> lists:member(?MODULE, Ts);
        error -> false
    end.

%% Adds or removes this module in the global `tracers`, after the user's own. Only in a VM
%% where Elixir runs; elsewhere nothing compiles Elixir code.
tracer(On) ->
    case tracers() of
        {ok, Ts} ->
            Has = lists:member(?MODULE, Ts),
            case {On, Has} of
                {true, false} -> put_tracers(Ts ++ [?MODULE]);
                {false, true} -> put_tracers(Ts -- [?MODULE]);
                _ -> ok
            end;
        error ->
            ok
    end.

tracers() ->
    case code:is_loaded('Elixir.Code') =/= false andalso erlang:whereis(elixir_config) =/= undefined of
        true ->
            try 'Elixir.Code':get_compiler_option(tracers) of
                Ts when is_list(Ts) -> {ok, Ts};
                _ -> error
            catch
                _:_ -> error
            end;
        false ->
            error
    end.

put_tracers(Ts) ->
    try 'Elixir.Code':put_compiler_option(tracers, Ts) of
        _ -> ok
    catch
        _:_ -> ok
    end.

%% ---------------------------------------------------------------------------------------
%% The run's barrier

%% A source file finished compiling (the tracer's `stop` event).
-spec file_done(binary() | string()) -> ok.
file_done(File) ->
    try
        case table() of
            false -> ok;
            true ->
                true = ets:insert(?TAB, {{file, norm(File)}}),
                wake()
        end
    catch
        _:_ -> ok
    end.

%% The IDE has sent every breakpoint it holds (TEST_READY; requests are handled in order).
-spec ready() -> boolean().
ready() ->
    case ensure() of
        false ->
            false;
        true ->
            true = ets:insert(?TAB, {ready}),
            wake(),
            true
    end.

%% Waits until ready/0 was called and each of Files (paths as the run's command names
%% them, relative to its directory) has finished compiling, or Timeout ms pass. Then the
%% engine retries every breakpoint whose module was not loadable yet (the IDE sets them
%% while the VM boots, before Mix has put the project on the code path), so project code
%% is armed too when this returns.
-spec await([binary() | string()], non_neg_integer()) ->
          ok | {timeout, #{ready := boolean(), missing := [binary()]}}.
await(Files, Timeout) ->
    case table() of
        false ->
            ok;
        true ->
            Want = [norm(F) || F <- Files],
            Deadline = erlang:monotonic_time(millisecond) + Timeout,
            Me = {waiter, self()},
            true = ets:insert(?TAB, {Me}),
            Result = try await_1(Want, Deadline)
                     after ets:delete(?TAB, Me)
                     end,
            case iridis_dbg:whereis() of
                Agent when is_pid(Agent) ->
                    arm_findable(),
                    _ = iridis_dbg:call(Agent, {modules_changed, all}, ?ARM_MS),
                    Result;
                _ ->
                    Result
            end
    end.

%% Arms each pending breakpoint whose module can be found now: the IDE sent it while the VM
%% booted, before Mix put the project's code on the path.
arm_findable() ->
    Names = lists:usort([N || {{pending, N, _}, _, _} <-
                                  ets:select(?TAB, [{{{pending, '_', '_'}, '_', '_'}, [], ['$_']}])]),
    lists:foreach(
      fun(Name) ->
              case iridis_dbg_channel:module_atom(Name) of
                  {ok, M} -> arm(Name, M);
                  error -> ok
              end
      end, Names).

await_1(Want, Deadline) ->
    Ready = ets:member(?TAB, ready),
    Done = [F || {{file, F}} <- ets:match_object(?TAB, {{file, '_'}})],
    Missing = [W || W <- Want, not lists:any(fun(D) -> same_file(W, D) end, Done)],
    case Ready andalso Missing =:= [] of
        true ->
            ok;
        false ->
            Left = Deadline - erlang:monotonic_time(millisecond),
            case Left =< 0 of
                true ->
                    {timeout, #{ready => Ready, missing => Missing}};
                false ->
                    receive
                        {?MODULE, wake} -> ok
                    after min(Left, ?POLL_MS) -> ok
                    end,
                    await_1(Want, Deadline)
            end
    end.

wake() ->
    _ = [P ! {?MODULE, wake} || {{waiter, P}} <- ets:match_object(?TAB, {{waiter, '_'}})],
    ok.

%% A compiled file (absolute) is the wanted one (as the command names it): the same path,
%% or it ends with "/" and the wanted relative path.
same_file(Want, Done) ->
    Want =:= Done orelse
        (byte_size(Done) > byte_size(Want) andalso
         binary:part(Done, byte_size(Done) - byte_size(Want) - 1, byte_size(Want) + 1)
             =:= <<"/", Want/binary>>).

%% Forward slashes, no "./" prefix; case-insensitive on Windows.
norm(F) ->
    B = unicode:characters_to_binary(F),
    S = binary:replace(B, <<"\\">>, <<"/">>, [global]),
    T = case S of
            <<"./", Rest/binary>> -> Rest;
            _ -> S
        end,
    case os:type() of
        {win32, _} -> string:lowercase(T);
        _ -> T
    end.

%% What is kept (tests, diagnostics).
-spec info() -> map().
info() ->
    case table() of
        false ->
            #{started => false};
        true ->
            #{started => true,
              modules => [M || {{mod, M}, _} <- ets:match_object(?TAB, {{mod, '_'}, '_'})],
              bytes => ets:lookup_element(?TAB, bytes, 2),
              pending => [{N, L} || {{pending, N, L}, _, _}
                                        <- ets:match_object(?TAB, {{pending, '_', '_'}, '_', '_'})],
              files => [F || {{file, F}} <- ets:match_object(?TAB, {{file, '_'}})],
              ready => ets:member(?TAB, ready)}
    end.
