defmodule LearnElixir.Patterns do
  @moduledoc """
  Exercise 1: pattern matching.

  In Elixir, `=` does not assign: it *matches*. The left side is a pattern, and the
  match binds the variables in it, or raises `MatchError` when the shapes differ:

      {:ok, contents} = {:ok, "hello"}   # contents is now "hello"
      [first | rest] = [1, 2, 3]         # first is 1, rest is [2, 3]

  Function heads are patterns too, so a function can take its arguments apart before
  its body runs. Several clauses of one function are tried from top to bottom.

  Make the tests in test/exercises/01_patterns_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/pattern-matching.html
  - Reference: https://hexdocs.pm/elixir/patterns-and-guards.html
  """

  @doc """
  Says hello to a person given as a map with a `:name` key.

      greet(%{name: "Ada", born: 1815})
      #=> "Hello, Ada!"

  Hint: match the map in the head, `def greet(%{name: name})`. A map pattern matches any
  map that has at least those keys. Build the string with interpolation: `"Hello, \#{name}!"`.
  """
  def greet(_person), do: LearnElixir.todo!(1, "greet/1")

  @doc """
  Swaps the two elements of a pair.

      swap({:left, :right})
      #=> {:right, :left}
  """
  def swap(_pair), do: LearnElixir.todo!(1, "swap/1")

  @doc """
  The first element of a list, or `nil` for an empty list.

  Hint: write two clauses, one for `[]` and one for `[first | _rest]`. The underscore
  says "I don't need this value".
  """
  def first(_list), do: LearnElixir.todo!(1, "first/1")
end
