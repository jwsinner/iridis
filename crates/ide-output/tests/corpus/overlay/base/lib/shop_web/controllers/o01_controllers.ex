defmodule ShopWeb.OrderController do
  use ShopWeb, :controller

  def checkout(conn, %{"id" => id}) do
    json(conn, Shop.Orders.checkout!(id))
  end
end

defmodule ShopWeb.SessionController do
  use ShopWeb, :controller

  def create(conn, %{"email" => email, "password" => _password}) do
    json(conn, %{ok: true, email: email})
  end
end

defmodule ShopWeb.CartController do
  use ShopWeb, :controller

  def show(conn, _params), do: json(conn, %{items: Shop.Cart.count()})

  def crash(conn, %{"kind" => "coupon"}) do
    Shop.Cart.apply_coupon("WINTER25")
    json(conn, %{sent: "apply_coupon"})
  end

  def crash(conn, %{"kind" => "quantity"}) do
    Shop.Cart.set_quantity("SKU-0007", -1)
    json(conn, %{sent: "set_quantity"})
  end

  def crash(conn, %{"kind" => "remove"}) do
    json(conn, %{removed: Shop.Cart.remove_item("SKU-9999")})
  end
end

defmodule ShopWeb.StoreController do
  use ShopWeb, :controller

  alias Shop.Store

  def n1(conn, _params), do: render_products(conn, Store.products_with_reviews_n1(5))
  def preload(conn, _params), do: render_products(conn, Store.products_with_reviews_preload(5))
  def join(conn, _params), do: render_products(conn, Store.products_with_reviews_join(5))

  defp render_products(conn, products) do
    json(conn, %{
      data:
        for p <- products do
          %{id: p.id, name: p.name, reviews: Enum.map(p.reviews, &Map.take(&1, [:id, :rating]))}
        end
    })
  end
end
