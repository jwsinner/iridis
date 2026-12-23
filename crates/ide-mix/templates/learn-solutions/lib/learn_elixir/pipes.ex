defmodule LearnElixir.Pipes do
  @moduledoc false

  def slugify(title) do
    title
    |> String.trim()
    |> String.downcase()
    |> String.split()
    |> Enum.join("-")
  end

  def sum_of_even_squares(numbers) do
    numbers
    |> Enum.filter(&(rem(&1, 2) == 0))
    |> Enum.map(&(&1 * &1))
    |> Enum.sum()
  end
end
