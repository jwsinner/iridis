defmodule SampleBank.O02.ClauseTest do
  use ExUnit.Case, async: true

  test "a negative amount" do
    assert {:error, _} = SampleBank.Money.subtract(SampleBank.Money.new(5), -1)
  end
end
