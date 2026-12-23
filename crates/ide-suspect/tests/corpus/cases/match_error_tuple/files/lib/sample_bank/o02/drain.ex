defmodule SampleBank.O02.Drain do
  @moduledoc false

  def withdraw_all(money, cents) do
    {:ok, left} = SampleBank.Money.subtract(money, cents)
    left
  end
end
