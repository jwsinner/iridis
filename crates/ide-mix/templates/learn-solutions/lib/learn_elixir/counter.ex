defmodule LearnElixir.Counter do
  @moduledoc false

  use GenServer

  def start_link(initial \\ 0), do: GenServer.start_link(__MODULE__, initial)

  def increment(counter), do: GenServer.cast(counter, :increment)

  def value(counter), do: GenServer.call(counter, :value)

  @impl true
  def init(initial), do: {:ok, initial}

  @impl true
  def handle_cast(:increment, count), do: {:noreply, count + 1}

  @impl true
  def handle_call(:value, _from, count), do: {:reply, count, count}
end
