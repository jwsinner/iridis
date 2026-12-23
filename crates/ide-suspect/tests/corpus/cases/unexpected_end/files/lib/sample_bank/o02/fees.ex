defmodule SampleBank.O02.Fees do
  @moduledoc false

  def fee(cents) when cents > 1000 do
    div(cents, 100)
  end
  end

  def flat, do: 25
end
