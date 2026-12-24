defmodule Iridis.ExUnitFormatter do
  @moduledoc """
  ExUnit formatter that streams structured test events to the Iridis IDE.

  The IDE starts `mix test` with this module on the code path and adds it with
  `--formatter Iridis.ExUnitFormatter` next to the project's own formatters, so console
  output is unchanged (spec §8.7; ADRs 0090–0094). Events go over the framed channel
  (`docs/protocol/framed-channel.md`) to the IDE, encoded as Erlang terms (protocol 1,
  version 1; the schema is `crates/ide-exunit/src/event.rs`).

  Without the IDE's environment (`IRIDIS_EXUNIT_PORT`, `IRIDIS_EXUNIT_TOKEN`) the formatter
  does nothing. If the IDE disconnects mid-run, events are discarded and the run goes on.
  """
  use GenServer

  alias Iridis.ExUnit.{Channel, Event}

  # Frames sent between two waits for the channel, bounding its mailbox (framed-channel.md
  # §8: a child never buffers without bound; the formatter blocks instead).
  @sync_every 128
  @sync_timeout 35_000

  @impl true
  def init(_opts) do
    # A "Debug test" run holds the ExUnit runner here until the IDE's breakpoints are
    # armed, test modules included (DBG-08); a no-op otherwise.
    Iridis.ExUnit.Debug.await()
    chan = Process.whereis(Channel.name())

    if chan do
      register_at_exit(chan)
      Channel.formatter(chan, self())
    end

    {:ok, %{chan: chan, unsynced: 0}}
  end

  @impl true
  def handle_cast(_event, %{chan: nil} = state), do: {:noreply, state}

  def handle_cast(event, state) do
    case encode(event) do
      :ignore ->
        {:noreply, state}

      {method, flags, payload} ->
        :ok = Channel.event(state.chan, method, flags, payload)
        {:noreply, maybe_sync(%{state | unsynced: state.unsynced + 1}, event)}
    end
  end

  @impl true
  def terminate(_reason, %{chan: chan}) when is_pid(chan) do
    Channel.sync(chan, @sync_timeout)
    :ok
  end

  def terminate(_reason, _state), do: :ok

  defp maybe_sync(state, {:suite_finished, _}) do
    Channel.sync(state.chan, @sync_timeout)
    %{state | unsynced: 0}
  end

  defp maybe_sync(%{unsynced: n} = state, _event) when n >= @sync_every do
    Channel.sync(state.chan, @sync_timeout)
    %{state | unsynced: 0}
  end

  defp maybe_sync(state, _event), do: state

  defp encode(event) do
    try do
      case Event.encode(event) do
        :ignore -> :ignore
        {method, payload} -> pack(method, payload)
      end
    catch
      kind, reason ->
        # A test's finish must still arrive with its state (failed stays failed), even when
        # some part of its failure could not be encoded (IEX-15, ADR 1140).
        {method, payload} =
          case event do
            {:test_finished, %ExUnit.Test{} = t} -> fallback(t, kind, reason)
            _ -> Event.formatter_error(kind, reason)
          end

        pack(method, payload)
    end
  end

  defp fallback(t, kind, reason) do
    try do
      Event.test_finished_fallback(t, kind, reason)
    catch
      kind2, reason2 -> Event.formatter_error(kind2, reason2)
    end
  end

  defp pack(method, payload) do
    flags = if Map.has_key?(payload, :truncated), do: 1, else: 0
    {method, flags, :erlang.term_to_binary(payload)}
  end

  # Once per VM (an umbrella runs one suite per app): detach cleanly when the VM exits.
  defp register_at_exit(chan) do
    key = {__MODULE__, :at_exit}

    if :persistent_term.get(key, false) == false do
      :persistent_term.put(key, true)
      System.at_exit(fn _status -> Channel.detach(chan, 1_500) end)
    end
  end
end
