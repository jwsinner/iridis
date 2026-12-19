# Test support for crates/ide-debug/tests/session_elixir.rs (DBG-03), run as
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
  end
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

  write.(status, Map.merge(extra, %{i: i, done: done}))
  Process.sleep(50)
  {i + 1, done, extra}
end)
|> Stream.run()
