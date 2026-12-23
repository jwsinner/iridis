defmodule LearnElixir.Clauses do
  @moduledoc """
  Exercise 2: function clauses and guards.

  A function can have several clauses. Elixir runs the first one whose pattern matches
  and whose guard (the `when ...` part) is true:

      def kind(n) when is_integer(n) and n > 0, do: :positive
      def kind(0), do: :zero

  If no clause matches, the call raises `FunctionClauseError`. That is often what you
  want: the function says plainly which inputs it accepts.

  Make the tests in test/exercises/02_clauses_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/modules-and-functions.html
  - Reference: https://hexdocs.pm/elixir/patterns-and-guards.html#guards
  """

  @doc """
  `:negative`, `:zero` or `:positive` for a number. Anything else is not accepted.

  Hint: one clause per answer, with guards such as `when is_number(n) and n < 0`.
  """
  def sign(_number), do: LearnElixir.todo!(2, "sign/1")

  @doc """
  FizzBuzz: `"Fizz"` for multiples of 3, `"Buzz"` for multiples of 5, `"FizzBuzz"` for
  multiples of both, and the number itself as a string otherwise.

  Hint: `rem(n, 3) == 0` is allowed in a guard. Put the most specific clause first.
  `Integer.to_string/1` turns 7 into "7".
  """
  def fizzbuzz(_n), do: LearnElixir.todo!(2, "fizzbuzz/1")
end
