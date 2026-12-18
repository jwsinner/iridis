defmodule SampleBank do
  @moduledoc """
  Public API of the sample bank.

      iex> SampleBank.Money.new(150) |> to_string()
      "1.50 USD"

  Accounts are processes; see `SampleBank.Account`.
  """

  alias SampleBank.{Account, AccountSupervisor, Ledger, Money}

  @typedoc "An account holder's identifier."
  @type holder :: String.t()

  @doc "Opens an account for `holder` with an optional opening balance in cents."
  @spec open_account(holder(), non_neg_integer()) :: {:ok, pid()} | {:error, term()}
  def open_account(holder, opening_cents \\ 0) when is_binary(holder) do
    AccountSupervisor.start_account(holder, Money.new(opening_cents))
  end

  @doc "Current balance of `holder`."
  defdelegate balance(holder), to: Account

  @doc "Deposits `cents` into the account of `holder`."
  defdelegate deposit(holder, cents), to: Account

  @doc "Withdraws `cents`; fails without overdraft."
  defdelegate withdraw(holder, cents), to: Account

  @doc "Moves money between two accounts."
  @spec transfer(holder(), holder(), pos_integer()) :: :ok | {:error, atom()}
  def transfer(from, to, cents)

  def transfer(same, same, _cents), do: {:error, :same_account}

  def transfer(from, to, cents) when is_integer(cents) and cents > 0 do
    with :ok <- Account.withdraw(from, cents),
         :ok <- Account.deposit(to, cents) do
      Ledger.record({:transfer, from, to, cents})
    end
  end

  def transfer(_from, _to, _cents), do: {:error, :invalid_amount}

  @doc "All ledger entries, oldest first."
  @spec history() :: [Ledger.entry()]
  def history, do: Ledger.entries()
end
