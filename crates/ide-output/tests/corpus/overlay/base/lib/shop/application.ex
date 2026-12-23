defmodule Shop.Application do
  @moduledoc false
  use Application

  @impl true
  def start(_type, _args) do
    # O-01 corpus overlay: Shop.Cart (a supervised GenServer with a large state) and,
    # when O01_DB=1, the Postgres repo.
    repo = if System.get_env("O01_DB") == "1", do: [Shop.Repo], else: []

    children =
      repo ++
        [
          {Phoenix.PubSub, name: Shop.PubSub},
          Shop.Catalog,
          Shop.Cart,
          ShopWeb.Endpoint
        ]

    Supervisor.start_link(children, strategy: :one_for_one, name: Shop.Supervisor)
  end

  @impl true
  def config_change(changed, _new, removed) do
    ShopWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
