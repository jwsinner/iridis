defmodule LearnElixir.ClausesTest do
  # Exercise 2: function clauses and guards. Your answer goes in lib/learn_elixir/clauses.ex.
  # Guide: https://hexdocs.pm/elixir/modules-and-functions.html
  use ExUnit.Case, async: true

  alias LearnElixir.Clauses

  test "sign/1 tells negative, zero and positive numbers apart" do
    assert Clauses.sign(-5) == :negative
    assert Clauses.sign(0) == :zero
    assert Clauses.sign(2.5) == :positive
  end

  test "sign/1 accepts only numbers (no clause matches a string)" do
    assert_raise FunctionClauseError, fn -> Clauses.sign("1") end
  end

  test "fizzbuzz/1 follows the rules" do
    assert Enum.map(1..6, &Clauses.fizzbuzz/1) == ["1", "2", "Fizz", "4", "Buzz", "Fizz"]
    assert Clauses.fizzbuzz(15) == "FizzBuzz"
  end
end
