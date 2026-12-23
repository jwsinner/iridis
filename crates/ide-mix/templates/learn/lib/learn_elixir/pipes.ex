defmodule LearnElixir.Pipes do
  @moduledoc """
  Exercise 3: pipes and `Enum`.

  `|>` passes the value on its left as the first argument of the call on its right, so a
  series of steps reads top to bottom:

      "  Hello  "
      |> String.trim()
      |> String.downcase()
      #=> "hello"

  `Enum` works on lists, maps and ranges: `Enum.map/2` transforms each element,
  `Enum.filter/2` keeps some, `Enum.sum/1` adds them up. `&(&1 * 2)` is a short way to
  write `fn x -> x * 2 end`.

  Make the tests in test/exercises/03_pipes_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/enumerable-and-streams.html#the-pipe-operator
  - Reference: https://hexdocs.pm/elixir/Enum.html
  """

  @doc """
  Turns a title into a URL slug: trimmed, lower case, words joined by dashes.

      slugify("  Learn Elixir Today ")
      #=> "learn-elixir-today"

  Hint: `String.trim/1`, `String.downcase/1`, `String.split/1` and `Enum.join/2`, piped.
  """
  def slugify(_title), do: LearnElixir.todo!(3, "slugify/1")

  @doc """
  The sum of the squares of the even numbers in a list.

      sum_of_even_squares([1, 2, 3, 4])
      #=> 20

  Hint: `Enum.filter/2` with `&(rem(&1, 2) == 0)`, then `Enum.map/2`, then `Enum.sum/1`.
  """
  def sum_of_even_squares(_numbers), do: LearnElixir.todo!(3, "sum_of_even_squares/1")
end
