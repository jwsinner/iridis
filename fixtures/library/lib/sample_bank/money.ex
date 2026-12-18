defmodule SampleBank.Money do
  @moduledoc """
  Integer cents with a currency. No floats anywhere.
  """

  import SampleBank.Macros, only: [is_amount: 1]

  @enforce_keys [:cents]
  defstruct cents: 0, currency: :USD

  @typedoc "Supported ISO currency codes."
  @type currency :: :USD | :EUR | :GBP
  @type t :: %__MODULE__{cents: integer(), currency: currency()}

  @doc "Builds an amount of `cents` in `currency` (USD by default)."
  @spec new(integer(), currency()) :: t()
  def new(cents, currency \\ :USD) when is_integer(cents) do
    %__MODULE__{cents: cents, currency: currency}
  end

  @doc "Adds two amounts of the same currency."
  @spec add(t(), t()) :: {:ok, t()} | {:error, :currency_mismatch}
  def add(%__MODULE__{currency: c} = a, %__MODULE__{currency: c} = b),
    do: {:ok, %__MODULE__{a | cents: a.cents + b.cents}}

  def add(%__MODULE__{}, %__MODULE__{}), do: {:error, :currency_mismatch}

  @doc "Subtracts `amount` cents; never goes below zero."
  @spec subtract(t(), non_neg_integer()) :: {:ok, t()} | {:error, :insufficient_funds}
  def subtract(%__MODULE__{cents: cents} = money, amount)
      when is_amount(amount) and amount <= cents do
    {:ok, %{money | cents: cents - amount}}
  end

  def subtract(%__MODULE__{}, amount) when is_amount(amount), do: {:error, :insufficient_funds}

  @doc "Applies `rate_bps` basis points of interest, rounding down."
  @spec interest(t(), non_neg_integer()) :: t()
  def interest(%__MODULE__{cents: cents} = money, rate_bps) when is_amount(rate_bps) do
    %{money | cents: cents + div(cents * rate_bps, 10_000)}
  end

  @doc "Renders `1.50 USD`."
  @spec to_string(t()) :: String.t()
  def to_string(%__MODULE__{cents: cents, currency: currency}) do
    sign = if cents < 0, do: "-", else: ""
    abs_cents = abs(cents)
    "#{sign}#{div(abs_cents, 100)}.#{pad(rem(abs_cents, 100))} #{currency}"
  end

  defp pad(n) when n < 10, do: "0" <> Integer.to_string(n)
  defp pad(n), do: Integer.to_string(n)
end

defimpl String.Chars, for: SampleBank.Money do
  def to_string(money), do: SampleBank.Money.to_string(money)
end
