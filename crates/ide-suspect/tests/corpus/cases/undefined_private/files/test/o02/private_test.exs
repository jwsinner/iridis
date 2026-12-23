defmodule SampleBank.O02.PrivateTest do
  use ExUnit.Case, async: true

  test "calls a private function" do
    assert :ok = apply(SampleBank.O02.Secret, :hidden, [])
  end
end
