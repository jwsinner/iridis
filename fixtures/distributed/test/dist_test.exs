defmodule DistTest do
  use ExUnit.Case

  test "an unnamed instance runs and records nothing" do
    refute Node.alive?()
    assert Dist.Peers.events() == []
  end

  test "the counter counts" do
    assert GenServer.call(Dist.Counter, :bump) == GenServer.call(Dist.Counter, :value)
  end
end
