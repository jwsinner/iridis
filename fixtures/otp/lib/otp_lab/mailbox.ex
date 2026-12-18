defmodule OtpLab.Mailbox do
  @moduledoc "Receives a burst of messages it handles slowly, so its queue is non-empty."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  @impl true
  def init(:ok) do
    for i <- 1..50, do: send(self(), {:job, i})
    {:ok, 0}
  end

  @impl true
  def handle_info({:job, _}, n) do
    Process.sleep(1_000)
    {:noreply, n + 1}
  end
end
