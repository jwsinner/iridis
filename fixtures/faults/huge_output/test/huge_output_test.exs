defmodule HugeOutputTest do
  use ExUnit.Case

  @lines String.to_integer(System.get_env("HUGE_LINES", "200000"))

  test "prints a lot" do
    line = String.duplicate("x", 96)
    for i <- 1..@lines, do: IO.puts("#{i} #{line}")
    assert true
  end
end
