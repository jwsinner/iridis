defmodule ShopWeb.ProductHTML do
  use ShopWeb, :html

  alias Shop.Catalog.Product

  embed_templates "product_html/*"

  attr :changeset, Ecto.Changeset, required: true
  attr :action, :string, required: true

  def product_form(assigns) do
    ~H"""
    <.form :let={f} for={@changeset} action={@action} as={:product}>
      <.input field={f[:name]} label="Name" />
      <.input field={f[:price_cents]} type="number" label="Price (cents)" />
      <.button>Save</.button>
    </.form>
    """
  end

  def price(product), do: Product.price(product)
end
