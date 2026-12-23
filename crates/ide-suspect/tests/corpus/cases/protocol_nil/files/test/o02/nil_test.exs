defmodule SampleBank.O02.NilTest do
  use ExUnit.Case, async: true

  test "no entries" do
    assert SampleBank.O02.Sums.total(nil) == 0
  end
end
