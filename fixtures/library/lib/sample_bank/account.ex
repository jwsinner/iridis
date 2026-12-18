defmodule SampleBank.Account do
  @moduledoc """
  One process per account holder, registered in `SampleBank.Registry`.
  """

  use GenServer, restart: :transient

  import SampleBank.Macros, only: [is_amount: 1]

  alias SampleBank.{Ledger, Money}

  @type holder :: String.t()

  ## Client API

  def start_link(opts) do
    holder = Keyword.fetch!(opts, :holder)
    GenServer.start_link(__MODULE__, opts, name: via(holder))
  end

  @doc "Current balance."
  @spec balance(holder()) :: Money.t()
  def balance(holder), do: GenServer.call(via(holder), :balance)

  @doc "Deposits a positive number of cents."
  @spec deposit(holder(), pos_integer()) :: :ok | {:error, :invalid_amount}
  def deposit(holder, cents) when is_amount(cents) and cents > 0 do
    GenServer.call(via(holder), {:deposit, cents})
  end

  def deposit(_holder, _cents), do: {:error, :invalid_amount}

  @doc "Withdraws a positive number of cents if the balance covers it."
  @spec withdraw(holder(), pos_integer()) ::
          :ok | {:error, :insufficient_funds | :invalid_amount}
  def withdraw(holder, cents) when is_amount(cents) and cents > 0 do
    GenServer.call(via(holder), {:withdraw, cents})
  end

  def withdraw(_holder, _cents), do: {:error, :invalid_amount}

  @doc false
  def apply_interest(holder, rate_bps), do: GenServer.call(via(holder), {:interest, rate_bps})

  @doc "Holder name of an account process."
  def holder(pid) when is_pid(pid), do: GenServer.call(pid, :holder)

  defp via(holder), do: {:via, Registry, {SampleBank.Registry, holder}}

  ## Server callbacks

  @impl true
  def init(opts) do
    state = %{
      holder: Keyword.fetch!(opts, :holder),
      balance: Keyword.get(opts, :balance, Money.new(0))
    }

    {:ok, state}
  end

  @impl true
  def handle_call(:balance, _from, state), do: {:reply, state.balance, state}
  def handle_call(:holder, _from, state), do: {:reply, state.holder, state}

  def handle_call({:deposit, cents}, _from, state) do
    {:ok, balance} = Money.add(state.balance, Money.new(cents, state.balance.currency))
    Ledger.record({:deposit, state.holder, cents})
    {:reply, :ok, %{state | balance: balance}}
  end

  def handle_call({:withdraw, cents}, _from, state) do
    case Money.subtract(state.balance, cents) do
      {:ok, balance} ->
        Ledger.record({:withdraw, state.holder, cents})
        {:reply, :ok, %{state | balance: balance}}

      {:error, _reason} = error ->
        {:reply, error, state}
    end
  end

  def handle_call({:interest, rate_bps}, _from, state) do
    {:reply, :ok, %{state | balance: Money.interest(state.balance, rate_bps)}}
  end
end
