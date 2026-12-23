defmodule Shop.Store do
  @moduledoc "Products and reviews in Postgres (the N+1 and its preload fix)."
  import Ecto.Query

  alias Shop.Repo
  alias Shop.Store.{Product, Review}

  def list_products(limit), do: Repo.all(from p in Product, order_by: p.id, limit: ^limit)

  def reviews_for(%Product{id: id}),
    do: Repo.all(from r in Review, where: r.product_id == ^id, order_by: r.id)

  @doc "The N+1: one query for the products, then one per product."
  def products_with_reviews_n1(limit) do
    for product <- list_products(limit), do: %{product | reviews: reviews_for(product)}
  end

  @doc "Preload in a second query."
  def products_with_reviews_preload(limit) do
    Repo.all(from p in Product, order_by: p.id, limit: ^limit, preload: :reviews)
  end

  @doc "Preload through a join: a single query."
  def products_with_reviews_join(limit) do
    ids = from p in Product, order_by: p.id, limit: ^limit, select: p.id

    Repo.all(
      from p in Product,
        where: p.id in subquery(ids),
        left_join: r in assoc(p, :reviews),
        order_by: [p.id, r.id],
        preload: [reviews: r]
    )
  end
end
