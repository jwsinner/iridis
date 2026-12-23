defmodule Shop.Repo.Migrations.CreateProductsAndReviews do
  use Ecto.Migration

  def change do
    create table(:products) do
      add :name, :string, null: false
      add :price_cents, :integer, null: false
      timestamps()
    end

    create table(:reviews) do
      add :rating, :integer, null: false
      add :body, :text
      add :product_id, references(:products, on_delete: :delete_all), null: false
      timestamps()
    end

    create index(:reviews, [:product_id])
  end
end
