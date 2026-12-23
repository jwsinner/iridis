defmodule LearnElixir.PipesTest do
  # Exercise 3: pipes and Enum. Your answer goes in lib/learn_elixir/pipes.ex.
  # Guide: https://hexdocs.pm/elixir/enumerable-and-streams.html
  use ExUnit.Case, async: true

  alias LearnElixir.Pipes

  test "slugify/1 makes a URL slug" do
    assert Pipes.slugify("  Learn Elixir Today ") == "learn-elixir-today"
    assert Pipes.slugify("Pipes") == "pipes"
  end

  test "sum_of_even_squares/1 squares the even numbers and adds them up" do
    assert Pipes.sum_of_even_squares([1, 2, 3, 4]) == 20
    assert Pipes.sum_of_even_squares([]) == 0
  end
end
