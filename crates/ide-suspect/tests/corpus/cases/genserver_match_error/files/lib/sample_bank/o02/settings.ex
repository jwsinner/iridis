defmodule SampleBank.O02.Settings do
  @moduledoc false

  use GenServer

  def crash do
    {:ok, pid} = GenServer.start(__MODULE__, %{limit: 10}, name: __MODULE__)
    GenServer.cast(pid, :currency)
    Process.sleep(300)
  end

  @impl true
  def init(s), do: {:ok, s}

  @impl true
  def handle_cast(:currency, s) do
    {:ok, c} = Map.fetch(s, :currency)
    {:noreply, Map.put(s, :shown, c)}
  end
end
