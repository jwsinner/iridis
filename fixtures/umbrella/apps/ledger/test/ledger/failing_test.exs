defmodule Ledger.FailingTest do
  # Deliberately failing tests for the IDE's ExUnit integration (ticket A-11). Excluded by
  # test_helper.exs; run with `mix test --include iridis_failing`.
  use ExUnit.Case, async: true

  require Logger

  @moduletag :iridis_failing

  alias Ledger.Entry

  test "assertion with left and right" do
    assert Ledger.total([Entry.new(:deposit, 10)]) == 11
  end

  test "raises" do
    raise ArgumentError, "ledger is closed"
  end

  test "throws" do
    throw({:unexpected, :value})
  end

  test "exits" do
    exit(:shutdown_on_purpose)
  end

  @tag capture_log: true
  test "fails with captured logs" do
    Logger.error("ledger write failed: disk full")
    assert false, "see the captured log"
  end

  test "seeded randomness" do
    # ExUnit seeds :rand per test from the suite seed, module and test name, so this value is
    # the same on every run with the same seed (spec TE-04).
    value = :rand.uniform(1_000_000)
    IO.puts("seeded random value: #{value}")
    assert value < 0
  end

  test "passes among failures" do
    assert Ledger.total([]) == 0
  end
end
