defmodule Iridis.ExUnit.Debug do
  @moduledoc false
  # "Debug test" runs (DBG-08; ADRs 0610-0612). The IDE starts `mix test <file>:<line>
  # --trace` with `+D`, the runtime helper (whose debug engine the IDE attaches to) and
  # `IRIDIS_EXUNIT_DEBUG` = the run's test files, one per line.
  #
  #   * boot/0 (from Iridis.ExUnit.Boot, before Mix starts) starts the :elixir application
  #     early and installs this module as a compiler tracer, so no test file can be compiled
  #     before it is in place.
  #   * trace/2 turns `debug_info` on for test files (Mix compiles them without it), hands
  #     each module defined in one to the engine (`:iridis_dbg_capture.put/2`, which arms its
  #     pending breakpoints before ExUnit can run it) and reports each compiled file.
  #   * await/0 runs in the formatter's `init`, which holds the ExUnit runner: the first test
  #     starts once the IDE has sent its breakpoints and the run's files are compiled.
  #     While some process is paused, the engine holds the test's processes, so no wait of
  #     theirs runs out (ADR 1313); only where it cannot, `assert_receive`'s default wait
  #     goes up instead (ADR 0985).
  #
  # Nothing here runs unless the variable is set, and nothing may raise.

  # The engine's capture module comes with the runtime helper (loaded at boot in a debug run).
  @compile {:no_warn_undefined, [:iridis_dbg_capture, :iridis_dbg]}

  @var ~c"IRIDIS_EXUNIT_DEBUG"
  @key {__MODULE__, :files}
  # A test file compiles in well under this; past it the run goes on without the barrier
  # (and says so) rather than hang.
  @await_ms 60_000

  @doc false
  def boot do
    case :os.getenv(@var) do
      false ->
        :ok

      value ->
        # Child VMs the tests start are not debug runs.
        :os.unsetenv(@var)

        files =
          for f <- :string.split(value, ~c"\n", :all),
              f != [],
              do: :unicode.characters_to_binary(f)

        :persistent_term.put(@key, files)

        case :code.ensure_loaded(:iridis_dbg_capture) do
          {:module, _} -> :iridis_dbg_capture.start()
          _ -> :ok
        end

        {:ok, _} = :application.ensure_all_started(:elixir)
        Code.put_compiler_option(:tracers, [__MODULE__ | Code.get_compiler_option(:tracers)])
        :ok
    end
  end

  # A test that waits for a message from a process paused at a breakpoint must not fail at
  # ExUnit's 100 ms while the user looks around. The engine suspends the test's processes
  # while any process is paused, so their timers stand still (ADR 1313): every wait keeps
  # its length, and a message that never comes still fails at once. Only if the engine
  # cannot (ExUnit's table of test processes is not there), `assert_receive`'s default wait
  # goes up to this (never down), as before (ADR 0985). The test's own timeout is already
  # off (`--trace`, ADR 0612).
  @receive_ms 300_000

  defp receive_timeout do
    if holds_tests?() do
      :ok
    else
      case Application.fetch_env(:ex_unit, :assert_receive_timeout) do
        {:ok, ms} when is_integer(ms) and ms < @receive_ms ->
          Application.put_env(:ex_unit, :assert_receive_timeout, @receive_ms)

        _ ->
          :ok
      end
    end
  catch
    _, _ -> :ok
  end

  defp holds_tests? do
    :iridis_dbg.holds_tests() == true
  catch
    _, _ -> false
  end

  @doc false
  def enabled?, do: :persistent_term.get(@key, nil) != nil

  # Compiler tracer (Code "Compilation tracers"). Called for every event of every compile
  # in the VM: everything but the three clauses below returns at once.
  @doc false
  def trace(:start, %{file: file}) do
    if test_file?(file), do: Code.put_compiler_option(:debug_info, true)
    :ok
  end

  def trace({:on_module, bytecode, _}, %{module: module, file: file}) do
    if test_file?(file), do: safely(fn -> :iridis_dbg_capture.put(module, bytecode) end)
    :ok
  end

  def trace(:stop, %{file: file}) do
    if test_file?(file), do: safely(fn -> :iridis_dbg_capture.file_done(file) end)
    :ok
  end

  def trace(_event, _env), do: :ok

  # A script compiled once ExUnit runs: the test files (`mix.exs` and `test_helper.exs` come
  # before ExUnit.Server, or are evaluated, not compiled).
  defp test_file?(file) do
    is_binary(file) and String.ends_with?(file, ".exs") and Process.whereis(ExUnit.Server) != nil
  end

  # A failure here must never fail the user's compile.
  defp safely(fun) do
    try do
      fun.()
    catch
      _, _ -> :ok
    end
  end

  @doc false
  def await do
    case :persistent_term.get(@key, nil) do
      nil ->
        :ok

      files ->
        receive_timeout()

        try do
          case :iridis_dbg_capture.await(files, @await_ms) do
            :ok ->
              :ok

            {:timeout, %{ready: ready, missing: missing}} ->
              why =
                if ready,
                  do: "#{Enum.join(missing, ", ")} did not compile",
                  else: "the debugger did not attach"

              IO.puts(
                :stderr,
                "Iridis: #{why} within #{div(@await_ms, 1000)} s; the tests run, " <>
                  "breakpoints in test modules may not stop"
              )
          end
        catch
          _, _ -> :ok
        end
    end
  end
end
