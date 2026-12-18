defmodule Notify.FailingTest do
  # Deliberately failing tests for the IDE's ExUnit integration (ticket A-11). Excluded by
  # test_helper.exs; run with `mix test --include iridis_failing`.
  use ExUnit.Case

  @moduletag :iridis_failing

  alias Ledger.Entry

  test "struct comparison" do
    assert Entry.new(:deposit, 5, "rent") == Entry.new(:deposit, 5, "food")
  end

  test "formats amount" do
    assert Notify.message(Entry.new(:deposit, 1)) == "deposit: 1.00"
  end
end
