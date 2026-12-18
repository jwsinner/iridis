defmodule Ledger.Entry do
  @moduledoc "One ledger entry."

  @enforce_keys [:kind, :amount]
  defstruct [:kind, :amount, memo: nil]

  @type kind :: :deposit | :withdrawal
  @type t :: %__MODULE__{kind: kind, amount: non_neg_integer, memo: String.t() | nil}

  @doc "Builds an entry."
  @spec new(kind, non_neg_integer, String.t() | nil) :: t
  def new(kind, amount, memo \\ nil) when kind in [:deposit, :withdrawal] and amount >= 0 do
    %__MODULE__{kind: kind, amount: amount, memo: memo}
  end

  @doc "The entry's effect on the balance."
  @spec signed(t) :: integer
  def signed(%__MODULE__{kind: :deposit, amount: a}), do: a
  def signed(%__MODULE__{kind: :withdrawal, amount: a}), do: -a
end
