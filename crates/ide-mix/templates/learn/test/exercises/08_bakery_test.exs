defmodule LearnElixir.BakeryTest do
  # Exercise 8: supervisors. Your answer goes in lib/learn_elixir/bakery.ex.
  # Guide: https://hexdocs.pm/elixir/supervisor-and-application.html
  #
  # These tests kill the bakery's workers, as Kill Process does in the graph, and check
  # your answers against which workers come back with a new PID.
  use ExUnit.Case, async: false

  alias LearnElixir.{Bakery, Oven, Pantry, Till}

  test "strategy/0 is the strategy the bakery's supervisor runs with" do
    # A supervisor's state is a record: its third element is the strategy.
    assert Bakery.strategy() == elem(:sys.get_state(Bakery), 2)
  end

  test "restarted_when/1 knows who restarts when the pantry crashes" do
    assert Bakery.restarted_when(Pantry) == crash(Pantry)
  end

  test "restarted_when/1 knows who restarts when the oven crashes" do
    assert Bakery.restarted_when(Oven) == crash(Oven)
  end

  test "restarted_when/1 knows who restarts when the till crashes" do
    assert Bakery.restarted_when(Till) == crash(Till)
  end

  # Kills `worker` and returns the workers that came back with a new PID, in start order.
  defp crash(worker) do
    before = pids()
    pid = before[worker]
    ref = Process.monitor(pid)
    Process.exit(pid, :kill)
    assert_receive {:DOWN, ^ref, :process, ^pid, :killed}
    # The supervisor handles the crash before it answers this call.
    now = pids()
    for w <- Bakery.children(), now[w] != before[w], do: w
  end

  defp pids do
    Map.new(Supervisor.which_children(Bakery), fn {id, pid, _, _} -> {id, pid} end)
  end
end
