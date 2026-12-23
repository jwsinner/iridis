defmodule SampleBank.O02.CaseTest do
  use ExUnit.Case, async: true

  test "an unknown kind" do
    assert SampleBank.O02.Kinds.rate(:brokerage) == 0
  end
end
