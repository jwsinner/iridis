defmodule SampleBank.Application do
  @moduledoc false

  use Application

  @impl true
  def start(_type, _args) do
    children = [
      {Registry, keys: :unique, name: SampleBank.Registry},
      SampleBank.Ledger,
      SampleBank.AccountSupervisor,
      {SampleBank.InterestScheduler, interval: :timer.minutes(1), rate_bps: 25}
    ]

    opts = [strategy: :one_for_one, name: SampleBank.Supervisor]
    Supervisor.start_link(children, opts)
  end
end
