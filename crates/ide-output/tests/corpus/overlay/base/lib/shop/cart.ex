defmodule Shop.Cart.Owner do
  @moduledoc "The cart's owner (a struct inside the cart state)."
  defstruct [:id, :email, :name, :password, roles: [], address: %{}]
end

defmodule Shop.Cart.State do
  @moduledoc "The cart state: secrets before the 200-item list, so inspect shows them."
  defstruct [:id, :owner, :api_token, :settings, :totals, items: []]
end

defmodule Shop.Cart do
  @moduledoc """
  A supervised GenServer with a large state: a struct, ~200 line items, nested maps and
  secret-named fields (seeded canaries for the console masking test).
  """
  use GenServer

  def start_link(_opts), do: GenServer.start_link(__MODULE__, :ok, name: __MODULE__)

  def apply_coupon(code), do: GenServer.cast(__MODULE__, {:apply_coupon, code})
  def set_quantity(sku, qty), do: GenServer.cast(__MODULE__, {:set_quantity, sku, qty})
  def remove_item(sku), do: GenServer.call(__MODULE__, {:remove_item, sku})
  def count, do: GenServer.call(__MODULE__, :count)

  @impl true
  def init(:ok) do
    items =
      for i <- 1..200 do
        %{
          sku: "SKU-" <> String.pad_leading(Integer.to_string(i), 4, "0"),
          qty: rem(i, 5) + 1,
          price_cents: 199 + i * 7,
          tags: if(rem(i, 3) == 0, do: ["sale"], else: [])
        }
      end

    {:ok,
     %Shop.Cart.State{
       id: "cart-7c1f",
       owner: %Shop.Cart.Owner{
         id: 42,
         email: "alice@example.com",
         name: "Alice Example",
         password: "O01CANARY-pass-22b8",
         roles: [:customer, :beta],
         address: %{line1: "1 Example Street", city: "Springfield", country: "GB"}
       },
       api_token: "O01CANARY-state-7f3a",
       settings: %{
         currency: "EUR",
         locale: "en-GB",
         storage: %{database_url: "ecto://shop:O01CANARY-url-91c2@localhost/shop_dev", pool: 5},
         flags: %{express_checkout: true, gift_wrap: false}
       },
       totals: %{subtotal_cents: 0, tax: %{rate: 0.2, region: "EU"}, discount: nil},
       items: items
     }}
  end

  @impl true
  def handle_cast({:apply_coupon, code}, state) do
    discount = Shop.Pricing.coupon!(code, state.totals)
    {:noreply, put_in(state.totals.discount, discount)}
  end

  def handle_cast({:set_quantity, sku, qty}, state) do
    items = Enum.map(state.items, &update_line(&1, sku, qty))
    {:noreply, %{state | items: items}}
  end

  @impl true
  def handle_call({:remove_item, sku}, _from, state) do
    {:ok, item} = find_item(state.items, sku)
    {:reply, item, %{state | items: List.delete(state.items, item)}}
  end

  def handle_call(:count, _from, state), do: {:reply, length(state.items), state}

  defp find_item(items, sku) do
    case Enum.find(items, &(&1.sku == sku)) do
      nil -> :error
      item -> {:ok, item}
    end
  end

  defp update_line(%{sku: sku} = line, sku, qty), do: Shop.Pricing.with_quantity(line, qty)
  defp update_line(line, _sku, _qty), do: line
end
