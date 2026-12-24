defmodule ShopWeb.IridisStepCallTest do
  # Copied into the fixture by test_run_elixir.rs (hardening AG, ADR 1340): the test steps
  # into or over a GenServer call while the server is paused, and a sender steps over a
  # line that takes 300 ms while the test waits in `assert_receive`. The tests find their
  # lines by the `#` markers, so keep each marker unique.
  use ExUnit.Case, async: false

  setup do
    Shop.Stepping.ensure_started()
  end

  test "a call stepped into waits while the server is paused" do
    v = GenServer.call(Shop.Stepping.Counter, {:add, 1}, 1000) # step-into
    assert is_integer(v)
  end

  test "a call stepped over waits while the server is paused" do
    v = GenServer.call(Shop.Stepping.Counter, {:add, 2}, 1000) # step-over
    assert is_integer(v)
  end

  def slow_pong(to) do
    Process.sleep(300) # slow line
    send(to, :slow_pong)
  end

  test "a step in the sender holds the test" do
    me = self()
    spawn(fn -> slow_pong(me) end)
    assert_receive :slow_pong
  end
end
