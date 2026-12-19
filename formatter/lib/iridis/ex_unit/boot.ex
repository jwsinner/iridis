defmodule Iridis.ExUnit.Boot do
  @moduledoc false
  # Runs inside the test VM before Elixir starts, through `-s Elixir.Iridis.ExUnit.Boot start`
  # in ERL_AFLAGS (ADR 0092). It must never raise: a crash here would stop the VM from
  # booting. Only Erlang and pure Elixir calls: the :elixir application is not started yet
  # (a debug run starts it here, last: Iridis.ExUnit.Debug.boot/0).

  @port ~c"IRIDIS_EXUNIT_PORT"
  @token ~c"IRIDIS_EXUNIT_TOKEN"
  @restore ~c"IRIDIS_EXUNIT_ERL_AFLAGS"

  @doc false
  def start do
    try do
      restore_erl_aflags()
      port = :os.getenv(@port)
      token = :os.getenv(@token)
      # Processes the tests spawn (System.cmd, :peer) must not inherit the channel.
      :os.unsetenv(@port)
      :os.unsetenv(@token)

      # Mix prunes code paths before compiling (`prune_code_paths`), which removes our -pa
      # directory. Modules already loaded stay loaded, so load them all now.
      for m <- [
            Iridis.ExUnitFormatter,
            Iridis.ExUnit.Channel,
            Iridis.ExUnit.Event,
            Iridis.ExUnit.Debug
          ] do
        :code.ensure_loaded(m)
      end

      if is_list(port) and is_list(token) do
        Iridis.ExUnit.Channel.start(port, token)
      end

      # A "Debug test" run (DBG-08): the compiler tracer goes in before anything compiles.
      Iridis.ExUnit.Debug.boot()
    catch
      _, _ -> :ok
    end

    :ok
  end

  # The host appended our flags to ERL_AFLAGS and saved the original value: "1" followed by
  # the value, or "0" if it was unset. Put it back so child VMs do not load the formatter.
  defp restore_erl_aflags do
    case :os.getenv(@restore) do
      [?1 | original] -> :os.putenv(~c"ERL_AFLAGS", original)
      [?0] -> :os.unsetenv(~c"ERL_AFLAGS")
      _ -> :ok
    end

    :os.unsetenv(@restore)
  end
end
