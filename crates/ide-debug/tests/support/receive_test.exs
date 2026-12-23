defmodule ShopWeb.IridisReceiveTest do
  # Copied into the fixture copy by test_run_elixir.rs (ADR 0985): a test whose
  # `assert_receive` waits while the process that sends paused at a breakpoint (line 7).
  use ExUnit.Case, async: false

  def pong(to) do
    send(to, :pong)
  end

  test "assert_receive waits for a paused sender" do
    me = self()
    spawn(fn -> pong(me) end)
    assert_receive :pong
  end
end
