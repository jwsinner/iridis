defmodule SampleBank.O02.MatchTest do
  use ExUnit.Case, async: true

  test "too much" do
    assert SampleBank.O02.Drain.withdraw_all(SampleBank.Money.new(1), 5)
  end
end
