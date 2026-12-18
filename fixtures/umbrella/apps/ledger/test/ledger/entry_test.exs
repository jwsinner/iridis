defmodule Ledger.EntryTest do
  use ExUnit.Case, async: true

  alias Ledger.Entry

  # Same name as LedgerTest's and NotifyTest's test: identity needs module and file.
  test "formats amount" do
    assert Ledger.format_amount(Entry.signed(Entry.new(:deposit, 250))) == "2.50"
  end

  test "rejects negative amounts" do
    assert_raise FunctionClauseError, fn -> Entry.new(:deposit, -1) end
  end
end
