defmodule Notify do
  @moduledoc "Builds notification texts for ledger entries."

  alias Ledger.Entry

  @doc "A one-line notification for an entry."
  @spec message(Entry.t()) :: String.t()
  def message(%Entry{kind: kind, amount: amount}) do
    "#{kind}: #{Ledger.format_amount(amount)}"
  end
end
