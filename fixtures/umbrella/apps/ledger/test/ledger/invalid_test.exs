defmodule Ledger.InvalidTest do
  # setup_all fails, so every test here is reported as invalid (ticket A-11). Excluded by
  # test_helper.exs; run with `mix test --include iridis_failing`.
  use ExUnit.Case, async: true

  @moduletag :iridis_failing

  setup_all do
    # Read at runtime so the type checker does not flag an always-failing callback.
    if Application.get_env(:ledger, :setup_all_ok, false),
      do: :ok,
      else: raise("setup_all failed on purpose")
  end

  test "never runs (invalid) one" do
    assert true
  end

  test "never runs (invalid) two" do
    assert true
  end
end
