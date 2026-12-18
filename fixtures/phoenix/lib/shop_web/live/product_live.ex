defmodule ShopWeb.ProductLive.Index do
  @moduledoc "Live product list: updates when another session creates a product."
  use ShopWeb, :live_view

  alias Shop.Catalog

  @impl true
  def mount(_params, _session, socket) do
    if connected?(socket), do: Catalog.subscribe()

    {:ok,
     socket
     |> assign(:page_title, "Products")
     |> assign(:form, to_form(Catalog.change_product(), as: :product))
     |> stream(:products, Catalog.list_products())}
  end

  @impl true
  def handle_event("validate", %{"product" => params}, socket) do
    changeset = Catalog.change_product(%Catalog.Product{}, params)
    {:noreply, assign(socket, :form, to_form(changeset, action: :validate, as: :product))}
  end

  def handle_event("save", %{"product" => params}, socket) do
    case Catalog.create_product(params) do
      {:ok, _product} ->
        {:noreply,
         socket
         |> put_flash(:info, "Saved")
         |> assign(:form, to_form(Catalog.change_product(), as: :product))}

      {:error, changeset} ->
        {:noreply, assign(socket, :form, to_form(changeset, as: :product))}
    end
  end

  @impl true
  def handle_info({:product_created, product}, socket) do
    {:noreply, stream_insert(socket, :products, product)}
  end

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash}>
      <.header>Live products</.header>
      <ul id="live-products" phx-update="stream">
        <li :for={{dom_id, product} <- @streams.products} id={dom_id}>
          <.link navigate={~p"/products/#{product.id}"}>{product.name}</.link>
        </li>
      </ul>
      <.form for={@form} id="product-form" phx-change="validate" phx-submit="save">
        <.input field={@form[:name]} label="Name" />
        <.input field={@form[:price_cents]} type="number" label="Price (cents)" />
        <.button phx-disable-with="Saving...">Save</.button>
      </.form>
    </Layouts.app>
    """
  end
end
