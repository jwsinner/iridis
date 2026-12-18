defmodule OtpLab.Slow do
  @moduledoc "Always busy: system messages wait, so `sys:get_state` times out."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  @impl true
  def init(:ok) do
    send(self(), :work)
    {:ok, %{rounds: 0}}
  end

  @impl true
  def handle_info(:work, state) do
    Process.sleep(3_000)
    send(self(), :work)
    {:noreply, %{state | rounds: state.rounds + 1}}
  end
end
