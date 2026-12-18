defmodule Dist.Counter do
  @moduledoc "A registered GenServer other nodes can call: `GenServer.call({Dist.Counter, node}, :bump)`."
  use GenServer

  def start_link(opts), do: GenServer.start_link(__MODULE__, 0, opts)

  @impl true
  def init(n), do: {:ok, n}

  @impl true
  def handle_call(:bump, _from, n), do: {:reply, n + 1, n + 1}
  def handle_call(:value, _from, n), do: {:reply, n, n}
end
