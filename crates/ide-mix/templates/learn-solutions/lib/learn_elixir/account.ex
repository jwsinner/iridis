defmodule LearnElixir.Account do
  @moduledoc false

  defstruct owner: nil, balance: 0

  def new(owner), do: %__MODULE__{owner: owner}

  def deposit(%__MODULE__{} = account, amount) when amount > 0 do
    %{account | balance: account.balance + amount}
  end

  def withdraw(%__MODULE__{balance: balance} = account, amount) when amount <= balance do
    {:ok, %{account | balance: balance - amount}}
  end

  def withdraw(%__MODULE__{}, _amount), do: {:error, :insufficient_funds}
end
