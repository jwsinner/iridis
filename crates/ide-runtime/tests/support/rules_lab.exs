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
