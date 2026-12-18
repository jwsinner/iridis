defmodule LedgerTest do
  use ExUnit.Case, async: true
  doctest Ledger

  alias Ledger.Entry

  test "formats amount" do
    assert Ledger.format_amount(1234) == "12.34"
    assert Ledger.format_amount(-5) == "-0.05"
  end

  describe "total/1" do
    test "sums entries" do
      assert Ledger.total([Entry.new(:deposit, 10), Entry.new(:withdrawal, 4)]) == 6
    end

    test "is zero for no entries" do
      assert Ledger.total([]) == 0
    end
  end

  @tag :skip
  test "skipped on purpose" do
    flunk("never runs")
  end
end
