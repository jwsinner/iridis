defmodule LearnElixir.Clauses do
  @moduledoc false

  def sign(n) when is_number(n) and n < 0, do: :negative
  def sign(n) when is_number(n) and n == 0, do: :zero
  def sign(n) when is_number(n), do: :positive

  def fizzbuzz(n) when rem(n, 15) == 0, do: "FizzBuzz"
  def fizzbuzz(n) when rem(n, 3) == 0, do: "Fizz"
  def fizzbuzz(n) when rem(n, 5) == 0, do: "Buzz"
  def fizzbuzz(n), do: Integer.to_string(n)
end
