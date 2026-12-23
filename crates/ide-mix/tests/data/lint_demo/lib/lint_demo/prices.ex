defmodule LintDemo.Prices do
  @moduledoc "Formats prices."

  @doc "Formats `cents` as euros."
  @spec format(non_neg_integer()) :: String.t()
  def format(cents) when is_integer(cents) do
    "€#{div(cents, 100)}.#{cents |> rem(100) |> Integer.to_string() |> String.pad_leading(2, "0")}"
  end

  @doc "The price of `cents` with tax, in cents."
  @spec with_tax(non_neg_integer()) :: atom()
  def with_tax(cents), do: round(cents * 1.21)
end
