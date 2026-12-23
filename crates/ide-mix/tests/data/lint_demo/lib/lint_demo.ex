defmodule LintDemo do
  @moduledoc """
  A tiny project with one Credo issue and one Dialyzer warning, for C-22's tests.
  """

  alias LintDemo.Prices

  @doc "The total of `items`, as a string."
  @spec total([{String.t(), pos_integer()}]) :: String.t()
  def total(items) do
    items
    |> Enum.map(fn {_name, cents} -> cents end)
    |> Enum.sum()
    |> IO.inspect()
    |> Prices.format()
  end
end
