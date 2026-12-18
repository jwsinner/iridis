# Test support for crates/ide-runtime/tests/phase_e.rs, run as
# `mix run --no-halt <this file>` in fixtures/otp. Keeps writing a status file (ETF, written
# to a temp name and renamed) and executes commands the test appends to a command file, one
# per line, each exactly once; `done` in the status counts the commands executed so far.
#
# The status loop reads only "cheap" process facts (no signal-path process_info items such
# as current_function or memory), so it does not bump other processes' reductions and does
# not disturb the helper's incremental refresh (ADR 0292); it never calls a supervisor.
# Expensive facts are gathered only by the `probe` command.
#
# Commands:
#   kill <registered name>     Process.exit(pid, :kill) (a supervised restart)
#   kill_worker <k>            kill the k-th worker of OtpLab.WorkerSup (1-based)
#   stop_worker <k>            DynamicSupervisor.terminate_child of the k-th worker
#   add_workers <n>            start n more workers
#   dist_start <name>          Node.start(name, :shortnames)
#   probe                      measure the helper (processes, ETS cache, memory, reductions)

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

helper_mods = [:iridis_helper, :iridis_helper_ops, :iridis_helper_term]

helper_procs = fn ->
  for p <- Process.list(),
      {:initial_call, {m, _, _}} <- [Process.info(p, :initial_call)],
      m in helper_mods,
      do: p
end

worker = fn k ->
  DynamicSupervisor.which_children(OtpLab.WorkerSup)
  |> Enum.map(fn {_, pid, _, _} -> pid end)
  |> Enum.sort()
  |> Enum.at(k - 1)
end

probe = fn ->
  procs = helper_procs.()
  info = Enum.map(procs, &Process.info(&1, [:memory, :reductions]))
  word = :erlang.system_info(:wordsize)

  ets =
    Enum.find_value(:ets.all(), 0, fn t ->
      if :ets.info(t, :name) == :iridis_helper_cache, do: :ets.info(t, :memory) * word
    end)

  code =
    helper_mods
    |> Enum.filter(&:code.is_loaded/1)
    |> Enum.map(fn m ->
      case :code.which(m) do
        path when is_list(path) ->
          case File.stat(List.to_string(path)) do
            {:ok, st} -> st.size
            _ -> 0
          end

        _ ->
          0
      end
    end)
    |> Enum.sum()

  %{
    helper_procs: length(procs),
    # Calls WorkerSup (bumps its reductions): only measured on request.
    workers: DynamicSupervisor.count_children(OtpLab.WorkerSup).active,
    helper_memory: Enum.sum(for i <- info, i != nil, do: i[:memory]),
    helper_reductions: Enum.sum(for i <- info, i != nil, do: i[:reductions]),
    helper_ets: ets,
    helper_cache: ets != 0,
    helper_loaded: Enum.filter(helper_mods, &:code.is_loaded/1) |> length(),
    helper_code_bytes: code,
    env_port: System.get_env("IRIDIS_RUNTIME_PORT") != nil,
    env_token: System.get_env("IRIDIS_RUNTIME_TOKEN") != nil,
    probed_at: System.monotonic_time(:millisecond)
  }
end

run = fn line ->
  case String.split(line, " ", trim: true) do
    ["kill", name] ->
      Process.exit(Process.whereis(String.to_atom(name)), :kill)
      %{}

    ["kill_worker", k] ->
      Process.exit(worker.(String.to_integer(k)), :kill)
      %{}

    ["stop_worker", k] ->
      :ok = DynamicSupervisor.terminate_child(OtpLab.WorkerSup, worker.(String.to_integer(k)))
      %{}

    ["add_workers", n] ->
      for i <- 1..String.to_integer(n),
          do: {:ok, _} = DynamicSupervisor.start_child(OtpLab.WorkerSup, {OtpLab.Worker, -i})

      %{}

    ["dist_start", name] ->
      {:ok, _} = Node.start(String.to_atom(name), :shortnames)
      %{}

    ["probe"] ->
      probe.()
  end
end

status = System.fetch_env!("IRIDIS_STATUS")
cmds = System.fetch_env!("IRIDIS_CMD")

Stream.iterate({0, 0, probe.()}, fn {i, done, extra} ->
  lines =
    case File.read(cmds) do
      {:ok, text} -> String.split(text, "\n", trim: true)
      _ -> []
    end

  {done, extra} =
    lines
    |> Enum.drop(done)
    |> Enum.reduce({done, extra}, fn l, {d, e} -> {d + 1, Map.merge(e, run.(l))} end)

  write.(
    status,
    Map.merge(extra, %{
      i: i,
      done: done,
      alive: Node.alive?(),
      node: node(),
      helper: Process.whereis(:iridis_helper) != nil,
      config: Process.whereis(OtpLab.Config),
      processes: :erlang.system_info(:process_count)
    })
  )

  Process.sleep(50)
  {i + 1, done, extra}
end)
|> Stream.run()
