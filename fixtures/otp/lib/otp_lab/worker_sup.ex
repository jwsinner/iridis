defmodule OtpLab.WorkerSup do
  @moduledoc "DynamicSupervisor with N unregistered workers."
  use DynamicSupervisor

  def start_link(n) do
    with {:ok, pid} <- DynamicSupervisor.start_link(__MODULE__, :ok, name: __MODULE__) do
      for i <- 1..n//1, do: {:ok, _} = DynamicSupervisor.start_child(pid, {OtpLab.Worker, i})
      {:ok, pid}
    end
  end

  @impl true
  def init(:ok), do: DynamicSupervisor.init(strategy: :one_for_one)
end

defmodule OtpLab.Worker do
  @moduledoc "An unregistered GenServer."
  use GenServer

  def start_link(i), do: GenServer.start_link(__MODULE__, i)

  @impl true
  def init(i), do: {:ok, %{id: i, seen: 0}}

  @impl true
  def handle_cast(:ping, state), do: {:noreply, %{state | seen: state.seen + 1}}
end
