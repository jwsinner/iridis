defmodule SampleBank.O02.Wallet do
  @moduledoc false

  alias SampleBank.{Ledger, Money}

  def empty, do: Money.new(0)
end
