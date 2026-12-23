defmodule SampleBank.O02.AssertTest do
  use ExUnit.Case, async: true

  test "renders cents" do
    assert SampleBank.Money.to_string(SampleBank.Money.new(150)) == "1.5 USD"
  end
end
