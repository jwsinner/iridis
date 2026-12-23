# Test support for crates/ide-debug/tests/session_elixir.rs (DBG-03), stepping_elixir.rs
# (DBG-04) and values_elixir.rs (DBG-05), run as
# `mix run --no-start --no-halt --no-compile <this file>` in a copy of fixtures/phoenix whose
# VM was started with `+D`. Starts the shop with its HTTP endpoint on PORT, then keeps
# writing a status file (ETF, written to a temp name and renamed) and executes commands the
# test appends to a command file, one per line, each exactly once; `done` counts the
# commands executed.
#
# Commands:
#   spawn_idle <n>             n more idle processes (rows for a large PROCESSES answer)
#   reattach <port> <token>    kill the runtime helper's connection process (a lost
#                              connection), wait for the debug agent to wind down, then
#                              start a new helper connecting to <port> with <token>
#   stepping_start             start Shop.Stepping's GenServer and Agent (DBG-04)
#   run <scenario> <arg...>    run Shop.Stepping.run(scenario, arg) in a new process
#                              (`Pipes.f`: Shop.Stepping.Pipes.run(f, arg)); <arg> is an
#                              Elixir literal. `runs` counts finished runs and
#                              `results` lists them ("scenario: inspect(result)"), newest
#                              first; `last_pid` is the new process's pid
#   reductions <id> <serial>   `reductions` of the local process <0.id.serial> (DBG-05)
#   beam <command> <arg...>    Shop.BeamLab.cmd(command, arg) (DBG-07, beam_elixir.rs);
#                              <arg> is an Elixir literal
#   lines <Module>             the debug engine's breakable-line table of Elixir.<Module>
#                              (DBG-06, lines_elixir.rs), as `lines: [...]`

Application.put_env(:phoenix, :serve_endpoints, true, persistent: true)
{:ok, _} = Application.ensure_all_started(:shop)

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

wait_gone = fn name ->
  Enum.reduce_while(1..500, :timeout, fn _, acc ->
    case Process.whereis(name) do
      nil ->
        {:halt, :ok}

      _ ->
        Process.sleep(10)
        {:cont, acc}
    end
  end)
end

run = fn line ->
  case String.split(line, " ", trim: true) do
    ["spawn_idle", n] ->
      n = String.to_integer(n)
      for _ <- 1..n, do: spawn(fn -> receive do: (:never -> :ok) end)
      %{processes: :erlang.system_info(:process_count)}

    ["reattach", port, token] ->
      old = Process.whereis(:iridis_helper)
      ref = Process.monitor(old)
      Process.exit(old, :kill)

      receive do
        {:DOWN, ^ref, _, _, _} -> :ok
      end

      agent = wait_gone.(:iridis_dbg)
      System.put_env("IRIDIS_RUNTIME_PORT", port)
      System.put_env("IRIDIS_RUNTIME_TOKEN", token)
      :ok = :iridis_helper.start()
      %{reattached: agent}

    ["reductions", id, serial] ->
      pid = :c.pid(0, String.to_integer(id), String.to_integer(serial))
      {:reductions, r} = Process.info(pid, :reductions)
      %{reductions: r}

    ["stepping_start"] ->
      :ok = Shop.Stepping.ensure_started()
      %{stepping: :ok}

    ["beam", command | arg] ->
      {arg, _} = Code.eval_string(Enum.join(arg, " "))
      Shop.BeamLab.cmd(String.to_atom(command), arg)

    ["lines", module] ->
      m = Module.concat([module])

      case :iridis_dbg.call(:iridis_dbg.whereis(), {:lines, m}, 30_000) do
        {:ok, %{lines: lines, exact: exact}} -> %{lines: lines, exact: exact}
        {:error, why} -> %{lines_error: why}
      end

    ["run", scenario | arg] ->
      {arg, _} = Code.eval_string(Enum.join(arg, " "))

      {module, scenario} =
        case String.split(scenario, ".") do
          [f] -> {Shop.Stepping, f}
          [m, f] -> {Module.concat(Shop.Stepping, m), f}
        end

      scenario = String.to_atom(scenario)
      pid = spawn(fn -> module.run(scenario, arg) end)
      %{last_pid: pid}
  end
end

# Shop.Stepping.run/2 reports each finished run here.
Process.register(self(), :stepping_lab)

drain = fn extra ->
  Stream.repeatedly(fn ->
    receive do
      {:stepping_done, _pid, scenario, result} -> {scenario, result}
    after
      0 -> nil
    end
  end)
  |> Enum.take_while(& &1)
  |> Enum.reduce(extra, fn {scenario, result}, e ->
    line = "#{scenario}: #{inspect(result)}"

    e
    |> Map.update(:runs, 1, &(&1 + 1))
    |> Map.update(:results, [line], &[line | &1])
  end)
end

status = System.fetch_env!("IRIDIS_STATUS")
cmds = System.fetch_env!("IRIDIS_CMD")

Stream.iterate({0, 0, %{}}, fn {i, done, extra} ->
  lines =
    case File.read(cmds) do
      {:ok, text} -> String.split(text, "\n", trim: true)
      _ -> []
    end

  {done, extra} =
    lines
    |> Enum.drop(done)
    |> Enum.reduce({done, extra}, fn l, {d, e} -> {d + 1, Map.merge(e, run.(l))} end)

  extra = drain.(extra)
  write.(status, Map.merge(extra, %{i: i, done: done}))
  Process.sleep(50)
  {i + 1, done, extra}
end)
|> Stream.run()
