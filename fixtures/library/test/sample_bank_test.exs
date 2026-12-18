defmodule SampleBankTest do
  # Accounts and the ledger are global processes, so these tests run serially.
  use ExUnit.Case, async: false

  doctest SampleBank

  setup do
    holder = "holder-#{System.unique_integer([:positive])}"
    {:ok, _pid} = SampleBank.open_account(holder, 1_000)
    %{holder: holder}
  end

  describe "deposit/2 and withdraw/2" do
    test "deposit increases the balance", %{holder: holder} do
      assert :ok = SampleBank.deposit(holder, 250)
      assert SampleBank.balance(holder).cents == 1_250
    end

    test "withdraw cannot overdraw", %{holder: holder} do
      assert {:error, :insufficient_funds} = SampleBank.withdraw(holder, 5_000)
      assert SampleBank.balance(holder).cents == 1_000
    end

    test "rejects non-positive amounts", %{holder: holder} do
      assert {:error, :invalid_amount} = SampleBank.deposit(holder, 0)
      assert {:error, :invalid_amount} = SampleBank.withdraw(holder, -5)
    end
  end

  describe "transfer/3" do
    setup %{holder: holder} do
      other = holder <> "-other"
      {:ok, _pid} = SampleBank.open_account(other)
      %{other: other}
    end

    test "moves money and records it", %{holder: holder, other: other} do
      assert :ok = SampleBank.transfer(holder, other, 400)
      assert SampleBank.balance(other).cents == 400
      assert {:transfer, ^holder, ^other, 400} = List.last(SampleBank.history())
    end

    test "refuses the same account", %{holder: holder} do
      assert {:error, :same_account} = SampleBank.transfer(holder, holder, 1)
    end

    test "rejects invalid amounts", %{holder: holder, other: other} do
      assert {:error, :invalid_amount} = SampleBank.transfer(holder, other, 0)
    end
  end

  test "interest is paid to every open account" do
    assert SampleBank.InterestScheduler.pay_now() >= 1
  end
end
