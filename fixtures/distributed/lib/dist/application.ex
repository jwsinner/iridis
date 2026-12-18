defmodule Dist.Application do
  @moduledoc false
  use Application

  @impl true
  def start(_type, _args) do
    children = [Dist.Peers, {Dist.Counter, name: Dist.Counter}]
    Supervisor.start_link(children, strategy: :one_for_one, name: Dist.Supervisor)
  end
end
