defmodule OtpLab.Big do
  @moduledoc "Large nested state: exceeds every bound of spec §8.8.2."
  use GenServer

  def start_link(_), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  @impl true
  def init(:ok) do
    deep = Enum.reduce(1..12, :bottom, fn i, acc -> %{level: i, next: acc} end)

    {:ok,
     %{
       list: Enum.to_list(1..5_000),
       rows: for(i <- 1..300, do: %{id: i, name: "row #{i}", tags: Enum.to_list(1..50)}),
       deep: deep,
       blob: :binary.copy("x", 100_000),
       map: Map.new(1..500, &{&1, &1 * 2}),
       tuple: List.to_tuple(Enum.to_list(1..200))
     }}
  end
end
