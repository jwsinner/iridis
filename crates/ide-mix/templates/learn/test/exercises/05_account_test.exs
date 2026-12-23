defmodule LearnElixir.AccountTest do
  # Exercise 5: structs. Your answer goes in lib/learn_elixir/account.ex.
  # Guide: https://hexdocs.pm/elixir/structs.html
  use ExUnit.Case, async: true

  alias LearnElixir.Account

  test "new/1 opens an account with a balance of 0" do
    assert %Account{owner: "Ada", balance: 0} = Account.new("Ada")
  end

  test "deposit/2 adds to the balance" do
    account = Account.new("Ada") |> Account.deposit(50) |> Account.deposit(25)
    assert account.balance == 75
  end

  test "withdraw/2 takes from the balance when there is enough" do
    account = Account.deposit(Account.new("Ada"), 50)
    assert {:ok, %Account{balance: 20}} = Account.withdraw(account, 30)
  end

  test "withdraw/2 refuses to go below zero" do
    account = Account.deposit(Account.new("Ada"), 10)
    assert Account.withdraw(account, 30) == {:error, :insufficient_funds}
  end
end
