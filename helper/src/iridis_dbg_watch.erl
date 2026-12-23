%% The watcher (DBG-07; ADRs 0600, 0601): what paused GenServers' callers are doing, holding
%% them, and which message a GenServer is handling. One per agent, registered
%% `iridis_dbg_watch`, with its own trace session (OTP 27+ `trace`, isolated from the
%% user's `:dbg` and from every other session; ADR 0603):
%%
%%   * `receive` on paused processes, with a match spec that lets only `'$gen_call'`
%%     messages through: when each caller's request arrived, so a caller's time left before
%%     its `GenServer.call` timeout is exact for calls made after the pause (and a lower
%%     bound, the time since the pause, for calls made before it);
%%   * `call` with `arity` on the targets of message-scoped breakpoints, with a pattern on
%%     their callback module's `handle_call/3`, `handle_cast/2` and `handle_info/2` whose
%%     match spec sends only the first argument (the message, never the state): at a hit,
%%     `trace:delivered/2` makes sure the last one has arrived, so the answer is exact.
%%
%% Holding callers ("pause the callers too") suspends them with
%% `erlang:suspend_process/1`: a suspended `gen:do_call` cannot time out, and a reply that
%% arrived meanwhile is still received when it is resumed (a `receive ... after` checks the
%% mailbox before its timeout). They are resumed when their reply arrives after the server
%% resumes, after 30 s at the latest, when the hold is turned off, or when this process
%% exits (the VM undoes a dead process's suspensions).
%%
%% "Their reply arrives" means the reply itself (or the server's 'DOWN') is in the caller's
%% mailbox: the call's monitor reference is taken when the caller is suspended (from the
%% `'$gen_call'` the server received, or from the caller's `gen:do_call/4` frame), so the
%% answer does not depend on when this process hears that the server resumed. The server
%% runs (and may reply) before then: a mailbox length taken at the resume could already
%% count the reply, and the caller stayed suspended for 30 s (DBG-14, ADR 0760).
%%
%% OTP 29+ only (the agent starts it); compiled with OTP 27.
-module(iridis_dbg_watch).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([start/2, init/3, handling/1, targets/1, callers/4]).

-define(NAME, iridis_dbg_watch).
-define(TICK_MS, 1000).
-define(POLL_MS, 10).
%% A held caller whose server resumed is released by then even without a reply.
-define(RELEASE_MS, 30000).
%% Answer for the message being handled, at a hit (the agent waits this long at most).
-define(HANDLING_MS, 250).
%% Longest a breakpoint request waits for its targets to be armed (then it answers anyway).
-define(TARGETS_MS, 5000).
-define(MAX_ARRIVALS, 10000).
-define(MAX_MAILBOX_READ, 50000).
-define(CALLBACKS, [{handle_call, 3}, {handle_cast, 2}, {handle_info, 2}]).

-record(w, {
    agent :: pid(),
    secret :: fun(),
    session :: term(),
    %% Server => #{t0 => ms, arrivals => #{Caller => ms}, hold => boolean()}
    paused = #{} :: map(),
    %% Caller => Server: suspended by us
    held = #{} :: map(),
    %% Caller => #{ref => call monitor reference | undefined, seen => mailbox length}: what a
    %% caller suspended by us waits for, and how much of its mailbox has been searched
    waits = #{} :: map(),
    %% Caller => #{server, until => ms}: held, server resumed
    releasing = #{} :: map(),
    %% Message-scope targets as the breakpoints name them
    targets = [] :: list(),
    %% Pid => #{module, md5, last => {ok, Msg} | none}
    tracked = #{} :: map(),
    %% trace:delivered/2 ref => {Pid, ReplyTo, Tag}
    queries = #{} :: map(),
    poll = undefined :: reference() | undefined
}).

-spec start(pid(), fun()) -> {ok, pid()} | {error, term()}.
start(Agent, Secret) ->
    Ref = make_ref(),
    {Pid, MRef} = spawn_monitor(?MODULE, init, [Agent, Secret, {self(), Ref}]),
    receive
        {Ref, Reply} ->
            erlang:demonitor(MRef, [flush]),
            case Reply of
                ok -> {ok, Pid};
                Error -> Error
            end;
        {'DOWN', MRef, process, Pid, Reason} ->
            {error, {watch_down, Reason}}
    after 5000 ->
        exit(Pid, kill),
        erlang:demonitor(MRef, [flush]),
        {error, watch_timeout}
    end.

-spec init(pid(), fun(), {pid(), reference()}) -> ok.
init(Agent, Secret, {Parent, Ref}) ->
    process_flag(message_queue_data, off_heap),
    _ = put(iridis_dbg_secret, Secret),
    case ?TRY(register(?NAME, self())) of
        true ->
            erlang:monitor(process, Agent),
            S = trace:session_create(?NAME, self(), []),
            _ = trace:recv(S, [{['_', '_', {'$gen_call', '_', '_'}], [], []}], []),
            Parent ! {Ref, ok},
            erlang:start_timer(?TICK_MS, self(), tick),
            loop(#w{agent = Agent, secret = Secret, session = S});
        _ ->
            Parent ! {Ref, {error, already_running}},
            ok
    end.

%% Arms the message-scope targets and returns once they are traced (DBG-14, ADR 0762):
%% the agent answers a breakpoint request after this, so a breakpoint shown as set is in
%% force for the next message. Setting trace patterns waits for every scheduler, which took
%% up to 0.4 s under heavy load; a hit meanwhile found nothing traced and did not stop.
-spec targets(list()) -> ok.
targets(Targets) ->
    case erlang:whereis(?NAME) of
        W when is_pid(W) ->
            Ref = erlang:monitor(process, W),
            W ! {targets, Targets, self(), Ref},
            receive
                {iridis_dbg_targets, Ref} -> erlang:demonitor(Ref, [flush]), ok;
                {'DOWN', Ref, process, W, _} -> ok
            after ?TARGETS_MS ->
                erlang:demonitor(Ref, [flush]),
                ok
            end;
        _ ->
            ok
    end.

%% The message Pid is handling (the first argument of its last callback), asked at a hit.
-spec handling(pid()) -> {ok, term()} | none.
handling(Pid) ->
    case erlang:whereis(?NAME) of
        W when is_pid(W) ->
            Tag = make_ref(),
            W ! {handling, Pid, self(), Tag},
            receive
                {iridis_dbg_handling, Tag, Reply} -> Reply
            after ?HANDLING_MS ->
                none
            end;
        _ ->
            none
    end.

loop(W0) ->
    receive
        Msg ->
            case ?TRY(handle(Msg, W0)) of
                stop -> ok;
                #w{} = W -> loop(W);
                _ -> loop(W0)
            end
    end.

handle({trace, Server, 'receive', {'$gen_call', {Caller, Tag}, _}}, W) when is_pid(Caller) ->
    arrived(Server, Caller, Tag, W);
handle({trace, Pid, call, {_M, F, A}, Msg}, #w{tracked = T} = W) when is_map_key(Pid, T) ->
    case lists:member({F, A}, ?CALLBACKS) of
        true ->
            #{Pid := Tr} = T,
            W#w{tracked = T#{Pid := Tr#{last := {ok, Msg}}}};
        false ->
            W
    end;
handle({trace_delivered, _Pid, Ref}, W) ->
    case maps:take(Ref, W#w.queries) of
        {{Pid, ReplyTo, Tag}, Qs} ->
            Last = case maps:find(Pid, W#w.tracked) of
                       {ok, #{last := L}} -> L;
                       error -> none
                   end,
            ReplyTo ! {iridis_dbg_handling, Tag, Last},
            W#w{queries = Qs};
        error ->
            W
    end;
handle({handling, Pid, ReplyTo, Tag}, W) ->
    case is_map_key(Pid, W#w.tracked) of
        true ->
            case ?TRY(trace:delivered(W#w.session, Pid)) of
                Ref when is_reference(Ref) ->
                    W#w{queries = (W#w.queries)#{Ref => {Pid, ReplyTo, Tag}}};
                _ ->
                    ReplyTo ! {iridis_dbg_handling, Tag, none},
                    W
            end;
        false ->
            ReplyTo ! {iridis_dbg_handling, Tag, none},
            W
    end;
handle({paused, Pid, T0}, W) ->
    _ = ?TRY(trace:process(W#w.session, Pid, true, ['receive'])),
    %% Callers held through an earlier pause and not yet released stay held.
    {Back, Releasing} = maps:fold(fun(C, #{server := S}, {B, R}) when S =:= Pid -> {[C | B], R};
                                     (C, V, {B, R}) -> {B, R#{C => V}}
                                  end, {[], #{}}, W#w.releasing),
    Held = maps:merge(W#w.held, maps:from_keys(Back, Pid)),
    W#w{paused = (W#w.paused)#{Pid => #{t0 => T0, arrivals => #{}, hold => Back =/= []}},
        held = Held, releasing = Releasing};
handle({resumed, Pid}, W) ->
    _ = ?TRY(trace:process(W#w.session, Pid, false, ['receive'])),
    Now = now_ms(),
    {Mine, Others} = maps:fold(fun(C, S, {M, O}) when S =:= Pid -> {[C | M], O};
                                  (C, S, {M, O}) -> {M, O#{C => S}}
                               end, {[], #{}}, W#w.held),
    Rel = maps:from_list([{C, #{server => Pid, until => Now + ?RELEASE_MS}} || C <- Mine]),
    %% The server already runs: replies that came first release their callers now.
    arm_poll(release_due(W#w{paused = maps:remove(Pid, W#w.paused), held = Others,
                             releasing = maps:merge(W#w.releasing, Rel)}));
handle({targets, Ts, ReplyTo, Ref}, W) ->
    W1 = sync_targets(W#w{targets = Ts}),
    ReplyTo ! {iridis_dbg_targets, Ref},
    W1;
handle({callers, Servers, ReplyTo, Tag}, W) ->
    Snap = [{S, maps:get(S, W#w.paused, undefined)} || S <- Servers],
    _ = spawn(?MODULE, callers, [Snap, W#w.held, W#w.secret, {ReplyTo, Tag}]),
    W;
handle({hold, Server, true, ReplyTo, Tag}, W) ->
    case maps:find(Server, W#w.paused) of
        {ok, P} ->
            W1 = lists:foldl(fun(C, Acc) -> hold(Server, C, undefined, Acc) end,
                             W#w{paused = (W#w.paused)#{Server := P#{hold := true}}},
                             callers_of(Server)),
            reply(ReplyTo, Tag, {ok, #{pid => Server, hold => true,
                                       held => held_of(Server, W1)}}),
            W1;
        error ->
            reply(ReplyTo, Tag, {error, not_paused}),
            W
    end;
handle({hold, Server, false, ReplyTo, Tag}, W) ->
    W1 = release_server(Server, W),
    W2 = case maps:find(Server, W1#w.paused) of
             {ok, P} -> W1#w{paused = (W1#w.paused)#{Server := P#{hold := false}}};
             error -> W1
         end,
    reply(ReplyTo, Tag, {ok, #{pid => Server, hold => false, held => []}}),
    W2;
handle({timeout, Ref, poll}, #w{poll = Ref} = W) ->
    arm_poll(release_due(W#w{poll = undefined}));
handle({timeout, _, tick}, W) ->
    erlang:start_timer(?TICK_MS, self(), tick),
    sync_targets(W#w{paused = maps:filter(fun(P, _) -> is_process_alive(P) end, W#w.paused)});
handle({'DOWN', _, process, Agent, _}, #w{agent = Agent} = W) ->
    shutdown(W);
handle({stop, Agent}, #w{agent = Agent} = W) ->
    shutdown(W);
handle(_, W) ->
    W.

reply(ReplyTo, Tag, Result) ->
    ReplyTo ! {iridis_dbg_reply, Tag, Result},
    ok.

shutdown(W) ->
    [?TRY(erlang:resume_process(C)) || C <- maps:keys(W#w.waits)],
    _ = ?TRY(trace:session_destroy(W#w.session)),
    stop.

now_ms() ->
    erlang:monotonic_time(millisecond).

%% ---------------------------------------------------------------------------------------
%% Callers

arrived(Server, Caller, Tag, W) ->
    case maps:find(Server, W#w.paused) of
        {ok, #{arrivals := A, hold := Hold} = P} ->
            A1 = case is_map_key(Caller, A) orelse map_size(A) >= ?MAX_ARRIVALS of
                     true -> A;
                     false -> A#{Caller => now_ms()}
                 end,
            W1 = W#w{paused = (W#w.paused)#{Server := P#{arrivals := A1}}},
            case Hold of
                true -> hold(Server, Caller, call_ref(Tag), W1);
                false -> W1
            end;
        error ->
            W
    end.

%% Suspends Caller, noting what its reply will look like: Ref, the call's monitor reference
%% (known from the `'$gen_call'` the server received), or read from its `gen:do_call/4` frame.
hold(Server, Caller, Ref0, W) ->
    case is_map_key(Caller, W#w.held) orelse Caller =:= self() orelse Caller =:= W#w.agent
         orelse Caller =:= Server of
        true ->
            W;
        false ->
            case ?TRY(erlang:suspend_process(Caller)) of
                true ->
                    Ref = case Ref0 of
                              undefined -> frame_ref(Caller);
                              _ -> Ref0
                          end,
                    Wait = #{ref => Ref, seen => queue_len(Caller)},
                    W#w{held = (W#w.held)#{Caller => Server},
                        waits = (W#w.waits)#{Caller => Wait}};
                _ ->
                    W
            end
    end.

%% A `'$gen_call'` tag's monitor reference: `[alias | Mref]` (OTP 24+, with a timeout) or
%% `Mref` (`infinity`).
call_ref([alias | Ref]) when is_reference(Ref) -> Ref;
call_ref(Ref) when is_reference(Ref) -> Ref;
call_ref(_) -> undefined.

%% The monitor reference live in a caller's `gen:do_call/4` frame (its only reference: the
%% others are the timeout, the server and nils), or undefined.
frame_ref(C) ->
    case iridis_dbg_step:stack(C, 4) of
        {ok, Stack} ->
            case [[R || {value, R} <- Slots, is_reference(R)]
                  || {_, #{function := {gen, do_call, 4}}, #{slots := Slots}} <- Stack] of
                [[R] | _] -> R;
                _ -> undefined
            end;
        error ->
            undefined
    end.

%% Whether a held caller's reply (or its server's 'DOWN') is in its mailbox: true, false
%% (with what was searched) or gone. The mailbox is read only when it grew. A caller whose
%% call is unknown goes on any message that came after it was suspended.
replied(C, #{ref := Ref, seen := Seen} = Wait) ->
    case queue_len(C) of
        undefined -> gone;
        N when not is_integer(Seen); N =< Seen -> {false, Wait};
        _ when Ref =:= undefined -> true;
        N when N > ?MAX_MAILBOX_READ -> true;
        N ->
            case ?TRY(erlang:process_info(C, messages)) of
                {messages, Ms} ->
                    case lists:any(fun(M) -> is_reply(M, Ref) end, Ms) of
                        true -> true;
                        false -> {false, Wait#{seen := N}}
                    end;
                _ ->
                    gone
            end
    end.

is_reply({[alias | Ref], _}, Ref) -> true;
is_reply({Ref, _}, Ref) -> true;
is_reply({'DOWN', Ref, process, _, _}, Ref) -> true;
is_reply(_, _) -> false.

held_of(Server, W) ->
    [C || C := S <- W#w.held, S =:= Server].

release_server(Server, W) ->
    {Mine, Others} = maps:fold(fun(C, S, {M, O}) when S =:= Server -> {[C | M], O};
                                  (C, S, {M, O}) -> {M, O#{C => S}}
                               end, {[], #{}}, W#w.held),
    {Done, Rel} = maps:fold(fun(C, #{server := S}, {D, R}) when S =:= Server -> {[C | D], R};
                               (C, V, {D, R}) -> {D, R#{C => V}}
                            end, {[], #{}}, W#w.releasing),
    [?TRY(erlang:resume_process(C)) || C <- Mine ++ Done],
    W#w{held = Others, releasing = Rel, waits = maps:without(Mine ++ Done, W#w.waits)}.

release_due(W) ->
    Now = now_ms(),
    {Rel, Waits} =
        maps:fold(fun(C, #{until := Until} = V, {R, Ws}) ->
                          Wait = maps:get(C, Ws, #{ref => undefined, seen => undefined}),
                          case replied(C, Wait) of
                              gone ->
                                  {R, maps:remove(C, Ws)};
                              {false, Wait1} when Now < Until ->
                                  {R#{C => V}, Ws#{C => Wait1}};
                              _ ->
                                  _ = ?TRY(erlang:resume_process(C)),
                                  {R, maps:remove(C, Ws)}
                          end
                  end, {#{}, W#w.waits}, W#w.releasing),
    W#w{releasing = Rel, waits = Waits}.

arm_poll(#w{poll = undefined, releasing = R} = W) when map_size(R) > 0 ->
    W#w{poll = erlang:start_timer(?POLL_MS, self(), poll)};
arm_poll(W) ->
    W.

queue_len(P) ->
    case ?TRY(erlang:process_info(P, message_queue_len)) of
        {message_queue_len, N} -> N;
        _ -> undefined
    end.

%% Processes waiting in `gen:do_call` (GenServer.call, Agent, gen_statem calls) on Server:
%% they monitor it for the length of the call.
callers_of(Server) ->
    case ?TRY(erlang:process_info(Server, monitored_by)) of
        {monitored_by, Ps} ->
            [P || P <- Ps, is_pid(P), P =/= self(),
                  ?TRY(erlang:process_info(P, current_function))
                      =:= {current_function, {gen, do_call, 4}}];
        _ ->
            []
    end.

%% A worker per CALLERS request: reads stacks (each caller suspended for a moment) and the
%% server's mailbox without holding up the watcher.
-spec callers([{pid(), map() | undefined}], map(), fun(), {pid(), term()}) -> ok.
callers(Snap, Held, Secret, {ReplyTo, Tag}) ->
    _ = put(iridis_dbg_secret, Secret),
    Now = now_ms(),
    Reply = try {ok, #{servers => [server_view(S, P, Held, Now) || {S, P} <- Snap]}}
            catch _:_ -> {error, internal}
            end,
    reply(ReplyTo, Tag, Reply).

server_view(Server, Paused, Held, Now) ->
    Callers = callers_of(Server),
    Queue = case queue_len(Server) of
                N when is_integer(N), N =< ?MAX_MAILBOX_READ ->
                    case ?TRY(erlang:process_info(Server, messages)) of
                        {messages, Ms} -> Ms;
                        _ -> []
                    end;
                _ ->
                    []
            end,
    {PausedMs, Arrivals, Hold} = case Paused of
                                     #{t0 := T0, arrivals := A, hold := H} -> {Now - T0, A, H};
                                     _ -> {undefined, #{}, false}
                                 end,
    Views = [caller_view(C, Queue, PausedMs, Arrivals, Held, Now) || C <- Callers],
    #{pid => Server, paused_ms => PausedMs, hold => Hold,
      callers => lists:sort(fun(A, B) -> sort_key(A) =< sort_key(B) end, Views)}.

sort_key(#{remaining_ms := R}) when is_integer(R) -> R;
sort_key(_) -> 1 bsl 62.

caller_view(C, Queue, PausedMs, Arrivals, Held, Now) ->
    Timeout = caller_timeout(C),
    {Waited, Exact} = case maps:find(C, Arrivals) of
                          {ok, T} -> {Now - T, true};
                          error -> {PausedMs, false}
                      end,
    Req = [R || {'$gen_call', {From, _}, R} <- Queue, From =:= C],
    Remaining = case {Timeout, Waited} of
                    {T1, W1} when is_integer(T1), is_integer(W1) -> T1 - W1;
                    _ -> undefined
                end,
    #{pid => C, registered_name => registered_name(C), initial_call => initial_call(C),
      timeout_ms => Timeout, waited_ms => Waited, exact => Exact,
      queued => Req =/= [],
      request => case Req of
                     [R1 | _] -> iridis_dbg_beam:preview(R1, 240);
                     [] -> undefined
                 end,
      held => is_map_key(C, Held), remaining_ms => Remaining}.

%% The caller's timeout: the only integer live in its `gen:do_call/4` frame (its other
%% values are the monitor reference and the server); a call without one waits forever.
caller_timeout(C) ->
    case iridis_dbg_step:stack(C, 4) of
        {ok, Stack} ->
            case [Slots || {_, #{function := {gen, do_call, 4}}, #{slots := Slots}} <- Stack] of
                [Slots | _] ->
                    case [T || {value, T} <- Slots, is_integer(T), T >= 0] of
                        [T | _] -> T;
                        [] -> infinity
                    end;
                [] ->
                    unknown
            end;
        error ->
            unknown
    end.

registered_name(P) ->
    case ?TRY(erlang:process_info(P, registered_name)) of
        {registered_name, N} when is_atom(N) -> N;
        _ -> undefined
    end.

initial_call(Pid) ->
    case ?TRY(erlang:process_info(Pid, [{dictionary, '$initial_call'}, initial_call])) of
        [{{dictionary, '$initial_call'}, {M, F, A}}, _] when is_atom(M), is_atom(F) -> {M, F, A};
        [_, {initial_call, {M, F, A}}] when is_atom(M), is_atom(F) -> {M, F, A};
        _ -> undefined
    end.

%% ---------------------------------------------------------------------------------------
%% Message-scope targets

sync_targets(W) ->
    Want = maps:from_list([{P, M} || T <- W#w.targets, P <- resolve(T),
                                     {ok, M} <- [callback_module(P)]]),
    S = W#w.session,
    %% Gone or changed targets: off.
    Tracked0 = maps:filter(fun(P, #{module := M}) ->
                                   case maps:find(P, Want) of
                                       {ok, M} -> true;
                                       _ -> _ = ?TRY(trace:process(S, P, false, [call, arity])),
                                            false
                                   end
                           end, W#w.tracked),
    Mods = lists:usort(maps:values(Want)),
    Gone = lists:usort([M || _ := #{module := M} <- W#w.tracked]) -- Mods,
    [?TRY(trace:function(S, {M, F, A}, false, [local])) || M <- Gone, {F, A} <- ?CALLBACKS],
    %% Patterns do not survive a reload (instrumenting the module is one): re-applied when
    %% the module's MD5 changed.
    Md5s = maps:from_list([{M, ?TRY(erlang:get_module_info(M, md5))} || M <- Mods]),
    Old = maps:from_list([{M, Md5} || _ := #{module := M, md5 := Md5} <- Tracked0]),
    [[?TRY(trace:function(S, {M, F, A}, [{'_', [], [{message, {hd, '$_'}}]}], [local]))
      || {F, A} <- ?CALLBACKS]
     || M <- Mods, maps:get(M, Old, none) =/= maps:get(M, Md5s)],
    Tracked = maps:fold(fun(P, M, Acc) ->
                                case maps:find(P, Acc) of
                                    {ok, Tr} -> Acc#{P := Tr#{md5 := maps:get(M, Md5s)}};
                                    error ->
                                        _ = ?TRY(trace:process(S, P, true, [call, arity])),
                                        Acc#{P => #{module => M, md5 => maps:get(M, Md5s),
                                                    last => none}}
                                end
                        end, Tracked0, Want),
    W#w{tracked = Tracked}.

%% The module whose handle_call/3, handle_cast/2 and handle_info/2 a server runs: a
%% GenServer's own (`'$initial_call'` is `{Mod, init, 1}`), or `Elixir.Agent.Server` for an
%% Elixir Agent, which replaces `'$initial_call'` with its start function's.
callback_module(P) ->
    case iridis_dbg_step:server_module(P, node()) of
        {ok, _, M} -> {ok, M};
        none -> agent(P)
    end.

agent(P) ->
    case ?TRY(erlang:process_info(P, [initial_call, current_stacktrace])) of
        [{initial_call, {proc_lib, init_p, 5}}, {current_stacktrace, Stack}] when is_list(Stack) ->
            case erlang:module_loaded('Elixir.Agent.Server')
                andalso lists:any(fun({gen_server, _, _, _}) -> true; (_) -> false end, Stack) of
                true -> {ok, 'Elixir.Agent.Server'};
                false -> none
            end;
        _ ->
            none
    end.

resolve(P) when is_pid(P) ->
    case is_process_alive(P) of
        true -> [P];
        false -> []
    end;
resolve({name, N}) ->
    [P || A <- registered(), atom_to_binary(A, utf8) =:= N, P <- [erlang:whereis(A)],
          is_pid(P)];
resolve(_) ->
    [].
