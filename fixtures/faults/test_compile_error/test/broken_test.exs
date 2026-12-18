defmodule BrokenTest do
  use ExUnit.Case

  # Parses, but does not compile: Fine.missing/0 is undefined and `nope` is unbound.
  test "never runs" do
    assert Fine.missing() == nope
  end
end
