defmodule Ledger do
  @moduledoc """
  Sums ledger entries.

      iex> Ledger.total([Ledger.Entry.new(:deposit, 5), Ledger.Entry.new(:withdrawal, 2)])
      3
  """

  alias Ledger.Entry

  @doc "Total of the entries: deposits minus withdrawals."
  @spec total([Entry.t()]) :: integer
  def total(entries), do: Enum.reduce(entries, 0, &(Entry.signed(&1) + &2))

  @doc "Formats an amount in cents as `12.34`."
  @spec format_amount(integer) :: String.t()
  def format_amount(cents) when is_integer(cents) do
    sign = if cents < 0, do: "-", else: ""
    cents = abs(cents)

    "#{sign}#{div(cents, 100)}.#{cents |> rem(100) |> Integer.to_string() |> String.pad_leading(2, "0")}"
  end
end
