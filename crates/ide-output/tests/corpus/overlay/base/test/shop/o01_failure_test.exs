defmodule Shop.O01FailureTest do
  use ExUnit.Case, async: false
  require Logger

  test "order total adds up the lines" do
    lines = [%{qty: 2, price_cents: 100}, %{qty: 1, price_cents: 250}]
    assert Shop.Orders.total(lines) == 500
  end

  test "checkout of order 1001" do
    assert %{total_cents: _} = Shop.Orders.checkout!("1001")
  end

  @tag :capture_log
  test "importer reports the rows it skipped" do
    Logger.warning("importer: skipped row 3 (missing sku)")
    Logger.error("importer: row 7 rejected: price_cents must be greater than 0")
    rows = [:ok, :ok, :skipped]
    assert Enum.count(rows, &(&1 == :ok)) == 3
  end
end
