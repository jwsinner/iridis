defmodule SampleBank.O02.Counter do
  @moduledoc false

  use GenServer

  def crash do
    {:ok, pid} = GenServer.start(__MODULE__, 0, name: __MODULE__)
    GenServer.cast(pid, {:bump, :two})
    Process.sleep(300)
  end

  @impl true
  def init(n), do: {:ok, n}

  @impl true
  def handle_cast({:bump, step}, n), do: {:noreply, bump(n, step) + 0}

  defp bump(n, step) when is_integer(step), do: n + step
  defp bump(n, :one), do: n + 1
end
