defmodule ShopWeb.IridisReceiveTest do
  # Copied into the fixture by test_run_elixir.rs (ADRs 0985, 1313): waits for a sender
  # paused at a breakpoint (lines 7 and 17), and a message that never comes.
  use ExUnit.Case, async: false

  def pong(to) do
    send(to, :pong)
  end

  test "assert_receive waits for a paused sender" do
    me = self()
    spawn(fn -> pong(me) end)
    assert_receive :pong
  end

  def pong_late(to) do
    send(to, :pong_late)
  end

  test "a written timeout waits for a paused sender too" do
    me = self()
    spawn(fn -> pong_late(me) end)
    assert_receive :pong_late, 200
  end

  test "a message that never comes fails at the default wait" do
    assert_receive :never_sent
  end
end
