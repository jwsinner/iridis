defmodule LearnElixir.Inventory do
  @moduledoc false

  def count(stock, item), do: Map.get(stock, item, 0)

  def add(stock, item, quantity), do: Map.update(stock, item, quantity, &(&1 + quantity))

  def total(stock), do: stock |> Map.values() |> Enum.sum()
end
