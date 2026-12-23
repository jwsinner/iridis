defmodule Shop.Catalog do
  @moduledoc """
  The Catalog context. Products live in an `Agent` (no database), so the fixture runs
  anywhere.
  """
  use Agent

  alias Shop.Catalog.Product

  @topic "catalog"

  def start_link(_opts) do
    seed =
      for {name, price} <- [{"Keyboard", 4900}, {"Mouse", 1900}, {"Monitor", 18900}],
          into: %{} do
        id = System.unique_integer([:positive, :monotonic])
        {id, %Product{id: id, name: name, price_cents: price}}
      end

    Agent.start_link(fn -> seed end, name: __MODULE__)
  end

  @doc "Lists products ordered by name."
  @spec list_products() :: [Product.t()]
  def list_products do
    __MODULE__
    |> Agent.get(&Map.values/1)
    |> Enum.sort_by(& &1.name, sort_order)
  end

  @doc "Gets a product; raises `Shop.Catalog.NotFound` when it doesn't exist."
  def get_product!(id) when is_integer(id) do
    Agent.get(__MODULE__, &Map.get(&1, product_id)) || raise Shop.Catalog.NotFound, id: id
  end

  def get_product!(id) when is_binary(id), do: id |> String.to_integer() |> get_product!()

  @doc "Creates a product from params; broadcasts `{:product_created, product}`."
  def create_product(attrs) do
    with {:ok, product} <- attrs |> Product.changeset() |> Ecto.Changeset.apply_action(:insert) do
      product = %{product | id: System.unique_integer([:positive, :monotonic])}
      Agent.update(__MODULE__, &Map.put(&1, product.id, product))
      Phoenix.PubSub.broadcast(Shop.PubSub, topic, {:product_created, product})
      {:ok, product}
    end
  end

  def change_product(product \\ %Product{}, attrs \\ %{}), do: Product.changeset(product, attrs)

  def subscribe, do: Phoenix.PubSub.subscribe(Shop.PubSub, @topic)
end

defmodule Shop.Catalog.NotFound do
  defexception [:id, plug_status: 404]

  @impl true
  def message(%{id: id}), do: "product #{id} not found"
end
