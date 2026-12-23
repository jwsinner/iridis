defmodule LearnElixir.Account do
  @moduledoc """
  Exercise 5: structs.

  A struct is a map with a fixed set of keys and a name, defined in a module with
  `defstruct`. The struct below has an `owner` and a `balance` that starts at 0.

      account = %LearnElixir.Account{owner: "Ada"}
      account.balance                       #=> 0
      %{account | balance: 10}              # a copy with a new balance

  The update syntax `%{account | balance: ...}` only changes keys the struct has, so a
  typo is caught at once. A pattern like `%LearnElixir.Account{balance: balance}` matches
  only this struct. Inside the module, `%__MODULE__{}` is the same thing.

  Make the tests in test/exercises/05_account_test.exs pass.

  - Guide: https://hexdocs.pm/elixir/structs.html
  - Reference: https://hexdocs.pm/elixir/Kernel.html#defstruct/1
  """

  defstruct owner: nil, balance: 0

  @doc "A new account for `owner`, with a balance of 0."
  def new(_owner), do: LearnElixir.todo!(5, "new/1")

  @doc """
  Adds a positive `amount` to the balance and returns the updated account.

  Hint: `def deposit(%__MODULE__{} = account, amount) when amount > 0`, then the update
  syntax.
  """
  def deposit(_account, _amount), do: LearnElixir.todo!(5, "deposit/2")

  @doc """
  Takes `amount` from the balance: `{:ok, account}`, or `{:error, :insufficient_funds}`
  when the balance is too low. The account in the error case is unchanged.

  Hint: match the balance in the head, `%__MODULE__{balance: balance} = account`, and
  compare it with `amount` in a guard. Two clauses: enough money, and not enough.
  """
  def withdraw(_account, _amount), do: LearnElixir.todo!(5, "withdraw/2")
end
