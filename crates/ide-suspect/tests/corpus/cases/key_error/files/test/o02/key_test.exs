defmodule SampleBank.O02.KeyTest do
  use ExUnit.Case, async: true

  test "the holder's name" do
    assert SampleBank.O02.Names.holder_name(%{holder: "ada", balance: 0}) == "Ada"
  end
end
