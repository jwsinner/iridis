%% Debugger guard (DBG-02, ADR 0521): the process registered as the node's `erl_debugger`.
%%
%% A process that hits an enabled line breakpoint waits in `erts_internal:breakpoint/4` for
%% a message only its `Resume` fun can send. Whoever holds that fun is the only way to wake
%% the process, so it lives here, in a process small enough to be obviously correct, and not
%% in the agent (`iridis_dbg`), which compiles code, reads stacks and talks to the IDE:
%%
%%   * every `{debugger_event, Session, {breakpoint, Pid, MFA, Line, Resume}}` is recorded
%%     (Pid => Resume) before it is forwarded to the agent as `{iridis_dbg_hit, ...}`;
%%   * the agent resumes a process by asking the guard (`{resume, Pid}`); the fun is called
%%     exactly once, so no stray resume message ever reaches a user process;
%%   * when the agent goes away for any reason (detach, lost IDE connection, a bug, `kill`),
%%     the guard resumes every process it holds, unregisters as the node's debugger and
%%     exits. A process is never left paused without an IDE.
%%
%% Hits by the agent itself are resumed at once (it must never wait on itself). The guard
%% runs no user code, compiles nothing and calls only BIFs, so it cannot hit a breakpoint.
%% Only called on OTP 29+ with `+D` (iridis_dbg:available/0); never on OTP 27/28.
-module(iridis_dbg_guard).

%% `catch Expr` is deprecated from OTP 29; the helper builds warning-free on 27 and later.
-define(TRY(E), (try E catch _:_ -> '$iridis_dbg_error' end)).

-export([start/0, init/1]).

%% {ok, Guard, Session} | {error, {already_exists, Holder}} | {error, Reason}.
%% Called by the agent when it starts; the guard monitors the caller (the agent).
-spec start() -> {ok, pid(), integer()} | {error, term()}.
start() ->
    Agent = self(),
    Ref = make_ref(),
    {Guard, MRef} = spawn_monitor(?MODULE, init, [{Agent, Ref}]),
    receive
        {Ref, Reply} ->
            erlang:demonitor(MRef, [flush]),
            case Reply of
                {ok, Session} -> {ok, Guard, Session};
                Error -> Error
            end;
        {'DOWN', MRef, process, Guard, Reason} ->
            {error, {guard_down, Reason}}
    after 5000 ->
        exit(Guard, kill),
        erlang:demonitor(MRef, [flush]),
        {error, guard_timeout}
    end.

-spec init({pid(), reference()}) -> ok.
init({Agent, Ref}) ->
    case erl_debugger:register(self()) of
        {ok, Session} ->
            AMRef = erlang:monitor(process, Agent),
            Agent ! {Ref, {ok, Session}},
            loop(Agent, AMRef, Session, #{});
        {error, already_exists} ->
            Agent ! {Ref, {error, {already_exists, erl_debugger:whereis()}}},
            ok
    end.

loop(Agent, AMRef, Session, Held) ->
    receive
        {debugger_event, Session, {breakpoint, Pid, MFA, Line, Resume}} when Pid =:= Agent ->
            %% The agent must never wait on itself (it would deadlock the debugger).
            _ = MFA, _ = Line,
            _ = ?TRY(Resume()),
            loop(Agent, AMRef, Session, Held);
        {debugger_event, Session, {breakpoint, Pid, MFA, Line, Resume}} ->
            T = os:system_time(nanosecond),
            Agent ! {iridis_dbg_hit, Pid, MFA, Line, T},
            loop(Agent, AMRef, Session, Held#{Pid => Resume});
        {resume, Agent, Pid} ->
            loop(Agent, AMRef, Session, resume(Pid, Held));
        {forget, Agent, Pid} ->
            %% The process died while paused: nothing to wake.
            loop(Agent, AMRef, Session, maps:remove(Pid, Held));
        {stop, Agent, From} ->
            stop(Session, Held),
            From ! {iridis_dbg_guard_stopped, self()},
            drain();
        {'DOWN', AMRef, process, Agent, _} ->
            stop(Session, Held),
            drain();
        _ ->
            loop(Agent, AMRef, Session, Held)
    end.

resume(Pid, Held) ->
    case maps:take(Pid, Held) of
        {Resume, Rest} ->
            _ = ?TRY(Resume()),
            Rest;
        error ->
            Held
    end.

%% Wake everything first, then free the node's debugger slot: a process that hits a line
%% after this sees no debugger and runs on (`erts_internal:breakpoint/4`).
%% Events sent just before the slot was freed may still be on their way: drain them until
%% the mailbox has been quiet for a moment, so none of those processes waits forever.
stop(Session, Held) ->
    maps:foreach(fun(_Pid, Resume) -> ?TRY(Resume()) end, Held),
    _ = ?TRY(erl_debugger:unregister(self(), Session)),
    ok.

drain() ->
    receive
        {debugger_event, _, {breakpoint, _Pid, _MFA, _Line, Resume}} ->
            _ = ?TRY(Resume()),
            drain()
    after 200 ->
        ok
    end.
