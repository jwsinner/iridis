defmodule ShopWeb.IridisStepCallTest do
  # Copied into the fixture by test_run_elixir.rs (hardening AG, ADR 1340): the test steps
  # into or over a GenServer call while the server is paused, and a sender steps over a
  # line that takes 300 ms while the test waits in `assert_receive`. Hardening AJ (ADR
  # 1371): the test steps over its own lines while a task it started is paused. Hardening
  # AN (ADR 1410): a call stepped over while messages the call ignores keep arriving. The
  # tests find their lines by the `#` markers, so keep each marker unique.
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

  test "a call stepped over waits while the server is paused, ticks arriving" do
    {:ok, tick} = :timer.send_interval(20, :tick)
    v = GenServer.call(Shop.Stepping.Counter, {:add, 3}, 200) # ticks-call
    {:ok, :cancel} = :timer.cancel(tick)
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

  def task_work(n) do
    n * 2 # task line
  end

  test "a step in the test runs while a task is paused" do
    task = Task.async(fn -> task_work(1) end)
    Process.sleep(50) # test sleep line
    b = Enum.sum(1..100_000) # busy line
    v = Task.await(task) # await line
    assert v == 2 and b > 0 # assert line
  end
end
