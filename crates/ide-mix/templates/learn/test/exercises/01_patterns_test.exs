defmodule LearnElixir.PatternsTest do
  # Exercise 1: pattern matching. Your answer goes in lib/learn_elixir/patterns.ex.
  # Guide: https://hexdocs.pm/elixir/pattern-matching.html
  use ExUnit.Case, async: true

  alias LearnElixir.Patterns

  test "greet/1 says hello to the :name in a map" do
    assert Patterns.greet(%{name: "Ada", born: 1815}) == "Hello, Ada!"
  end

  test "swap/1 swaps a pair" do
    assert Patterns.swap({:left, :right}) == {:right, :left}
  end

  test "first/1 returns the first element, or nil for an empty list" do
    assert Patterns.first([3, 2, 1]) == 3
    assert Patterns.first([]) == nil
  end
end
