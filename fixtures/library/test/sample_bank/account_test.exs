defmodule SampleBank.AccountTest do
  use ExUnit.Case, async: false

  alias SampleBank.Account

  setup do
    holder = "acct-#{System.unique_integer([:positive])}"
    {:ok, pid} = SampleBank.open_account(holder, 500)
    %{holder: holder, pid: pid}
  end

  test "registers the process under the holder name", %{holder: holder, pid: pid} do
    assert [{^pid, _value}] = Registry.lookup(SampleBank.Registry, holder)
    assert Account.holder(pid) == holder
  end

  test "applies interest in basis points", %{holder: holder} do
    assert :ok = Account.apply_interest(holder, 100)
    assert Account.balance(holder).cents == 505
  end
end
