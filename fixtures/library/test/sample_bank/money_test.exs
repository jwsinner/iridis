defmodule SampleBank.MoneyTest do
  use ExUnit.Case, async: true

  import SampleBank.Macros

  alias SampleBank.Money

  describe "new/2" do
    test "defaults to USD" do
      assert %Money{cents: 5, currency: :USD} = Money.new(5)
    end

    test "accepts a currency" do
      assert Money.new(5, :EUR).currency == :EUR
    end
  end

  describe "add/2" do
    test "adds amounts in the same currency" do
      assert {:ok, %Money{cents: 30}} = Money.add(Money.new(10), Money.new(20))
    end

    test "refuses mixed currencies" do
      assert {:error, :currency_mismatch} = Money.add(Money.new(1), Money.new(1, :EUR))
    end
  end

  describe "subtract/2" do
    test "fails on insufficient funds" do
      assert {:error, :insufficient_funds} = Money.subtract(Money.new(1), 2)
    end
  end

  @cases [{0, "0.00 USD"}, {5, "0.05 USD"}, {1_234, "12.34 USD"}, {-250, "-2.50 USD"}]

  describe "to_string/1" do
    # Generated tests: one per row, names built by interpolation.
    for {cents, text} <- @cases do
      @cents cents
      @text text
      test "formats #{cents} cents as #{text}" do
        assert to_string(Money.new(@cents)) == @text
      end
    end
  end

  test "is_amount/1 accepts non-negative integers only" do
    assert is_amount(0)
    refute is_amount(-1)
    refute is_amount(1.5)
  end

  @tag :skip
  test "converts between currencies"
end
