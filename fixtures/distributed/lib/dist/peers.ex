defmodule Dist.Peers do
  @moduledoc """
  Connects to the configured peers once at start, then only records `nodeup`/`nodedown`
  (visible and hidden) without reconnecting by itself: reconnects come from the peers'
  own start-up, so an observer can check that looking creates no new connections.
  """
  use GenServer
  require Logger

  def start_link(_), do: GenServer.start_link(__MODULE__, [], name: __MODULE__)

  @doc "Events seen so far, oldest first: `{:nodeup | :nodedown, node, :visible | :hidden}`."
  def events, do: GenServer.call(__MODULE__, :events)

  @impl true
  def init([]) do
    if Node.alive?() do
      :ok = :net_kernel.monitor_nodes(true, node_type: :all)
      for peer <- Application.get_env(:dist, :connect, []), do: Node.connect(peer)
    end

    {:ok, []}
  end

  @impl true
  def handle_call(:events, _from, events), do: {:reply, Enum.reverse(events), events}

  @impl true
  def handle_info({kind, node, info}, events) when kind in [:nodeup, :nodedown] do
    type = Keyword.get(info, :node_type, :visible)
    Logger.info("#{kind} #{node} (#{type})")
    {:noreply, [{kind, node, type} | events]}
  end
end
