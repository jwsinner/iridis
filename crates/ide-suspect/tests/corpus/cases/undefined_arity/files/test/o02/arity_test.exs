defmodule SampleBank.O02.ArityTest do
  use ExUnit.Case, async: true

  test "wrong arity" do
    assert {:ok, _} = apply(SampleBank.Money, :add, [SampleBank.Money.new(1)])
  end
end
