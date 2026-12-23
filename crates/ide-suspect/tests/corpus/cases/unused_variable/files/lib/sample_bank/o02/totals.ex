defmodule SampleBank.O02.Totals do
  @moduledoc false

  def total(items, discount), do: Enum.sum(items)
end
