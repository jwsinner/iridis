defmodule SampleBank.O02.Sums do
  @moduledoc false

  def total(entries) do
    sum = Enum.sum(entries)
    sum
  end
end
