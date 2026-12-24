# Test support for crates/ide-runtime/tests/debug_rules_elixir.rs (hardening M, ADRs 1143,
# 1144), run as `mix run --no-halt <this file>` in the test's small project, its VM started
# with `+D`. Replaces Rules.Mocked in memory (as Mimic and Mox do), then executes commands
# the test appends to a command file, one per line, each exactly once, and writes a status
# file (ETF, written to a temp name and renamed); `done` counts the commands executed.
#
# Commands:
#   loads    how many times Rules.LoadOnce's on_load ran
#   call     a new process calls Rules.Plain.f(1) and records the result
#   result   the last recorded result
#   mocked   what Rules.Mocked answers now
#   reload   loads Rules.Plain's .beam again (after the test recompiled it)
#   sources  a line inside a function of Enum and of Logger
#   loopy    starts a process that loops in Rules.Loopy's code (a `receive` loop)
#   loopy_stop  ends that loop
#   loopy_disk  whether Rules.Loopy's loaded code is its .beam's
#   work     a new process calls Rules.Loopy.work(1) and records the result
#   work_result  the last recorded result of work
#   fault_tick / fault_none  makes the debug agent's tick raise, or not (ADR 1312's hook)
#   kill_agent  kills the debug agent (its guard resumes everyone and frees the slot)

Code.put_compiler_option(:ignore_module_conflict, true)
Code.compile_string("defmodule Rules.Mocked do\n  def who, do: :mock\nend\n")

write = fn path, term ->
  tmp = path <> ".tmp"
  File.write!(tmp, :erlang.term_to_binary(term))
  File.rename!(tmp, path)
end

run = fn line ->
  case String.split(line, " ", trim: true) do
    ["loads"] ->
      Code.ensure_loaded!(Rules.LoadOnce)
      %{loads: :persistent_term.get(:rules_loads, 0)}

    ["call"] ->
      spawn(fn -> :persistent_term.put(:rules_result, Rules.Plain.f(1)) end)
      %{called: true}

    ["result"] ->
      %{result: :persistent_term.get(:rules_result, nil)}

    ["mocked"] ->
      %{mocked: Rules.Mocked.who()}

    ["reload"] ->
      :code.soft_purge(Rules.Plain)
      {:module, Rules.Plain} = :code.load_file(Rules.Plain)
      %{reloaded: true}

    ["loopy"] ->
      :persistent_term.put(:loopy, Rules.Loopy.start())
      %{loopy: true}

    ["loopy_stop"] ->
      pid = :persistent_term.get(:loopy)
      ref = Process.monitor(pid)
      send(pid, :stop)

      receive do
        {:DOWN, ^ref, _, _, _} -> :ok
      after
        5000 -> raise "the loop did not stop"
      end

      %{loopy: false}

    ["loopy_disk"] ->
      {:ok, {_, md5}} = :beam_lib.md5(:code.which(Rules.Loopy))
      %{loopy_disk: Rules.Loopy.module_info(:md5) == md5}

    ["work"] ->
      spawn(fn -> :persistent_term.put(:loopy_result, Rules.Loopy.work(1)) end)
      %{worked: true}

    ["work_result"] ->
      %{work_result: :persistent_term.get(:loopy_result, nil)}

    ["fault_tick"] ->
      :persistent_term.put({:iridis_dbg, :fault}, [:tick])
      %{fault: true}

    ["fault_none"] ->
      :persistent_term.erase({:iridis_dbg, :fault})
      %{fault: false}

    ["kill_agent"] ->
      agent = :erlang.whereis(:iridis_dbg)
      ref = Process.monitor(agent)
      Process.exit(agent, :kill)

      receive do
        {:DOWN, ^ref, _, _, _} -> :ok
      end

      # The guard frees the node's debugger slot once the agent is gone.
      Stream.repeatedly(fn -> Process.sleep(10) end)
      |> Enum.find(fn _ -> :erl_debugger.whereis() == :undefined end)

      %{killed: true}

    ["sources"] ->
      # The line of the first expression of a function's first clause, from the module's
      # own debug info (the installed Elixir's sources may not be on disk).
      line = fn m, f, a ->
        {:ok, {_, [debug_info: {:debug_info_v1, backend, data}]}} =
          :beam_lib.chunks(:code.which(m), [:debug_info])

        {:ok, forms} = backend.debug_info(:erlang_v1, m, data, [])

        Enum.find_value(forms, 0, fn
          {:function, _, ^f, ^a, [{:clause, _, _, _, [expr | _]} | _]} ->
            :erl_anno.line(elem(expr, 1))

          _ ->
            nil
        end)
      end

      %{enum: line.(Enum, :count, 1), logger: line.(Logger, :enable, 1)}
  end
end

status = System.fetch_env!("IRIDIS_STATUS")
cmd = System.fetch_env!("IRIDIS_CMD")
write.(status, %{done: 0})

Stream.repeatedly(fn -> Process.sleep(20) end)
|> Enum.reduce({0, %{done: 0}}, fn _, {seen, st} ->
  lines = cmd |> File.read!() |> String.split("\n", trim: true)

  if length(lines) > seen do
    st =
      lines
      |> Enum.drop(seen)
      |> Enum.reduce(st, fn l, acc ->
        Map.merge(acc, run.(l)) |> Map.update!(:done, &(&1 + 1))
      end)

    write.(status, st)
    {length(lines), st}
  else
    {seen, st}
  end
end)
