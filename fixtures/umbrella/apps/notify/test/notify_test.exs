defmodule NotifyTest do
  use ExUnit.Case, async: true

  alias Ledger.Entry

  # Same name as LedgerTest's and Ledger.EntryTest's test.
  test "formats amount" do
    assert Notify.message(Entry.new(:deposit, 1050)) == "deposit: 10.50"
  end

  describe "message/1" do
    test "withdrawal" do
      assert Notify.message(Entry.new(:withdrawal, 5)) == "withdrawal: 0.05"
    end
  end

  @tag :skip
  test "skipped on purpose" do
    flunk("never runs")
  end
end
