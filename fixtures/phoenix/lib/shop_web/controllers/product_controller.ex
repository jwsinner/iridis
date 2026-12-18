defmodule ShopWeb.ProductController do
  use ShopWeb, :controller

  alias Shop.Catalog

  def index(conn, _params) do
    products = Catalog.list_products()

    case get_format(conn) do
      "json" -> json(conn, %{data: Enum.map(products, &Map.take(&1, [:id, :name, :price_cents]))})
      _ -> render(conn, :index, products: products)
    end
  end

  def show(conn, %{"id" => id}) do
    render(conn, :show, product: Catalog.get_product!(id))
  end

  def new(conn, _params) do
    render(conn, :new, changeset: Catalog.change_product())
  end

  def create(conn, %{"product" => params}) do
    case Catalog.create_product(params) do
      {:ok, product} ->
        conn
        |> put_flash(:info, "Created #{product.name}.")
        |> redirect(to: ~p"/products/#{product.id}")

      {:error, %Ecto.Changeset{} = changeset} ->
        conn
        |> put_status(:unprocessable_entity)
        |> render(:new, changeset: changeset)
    end
  end
end
