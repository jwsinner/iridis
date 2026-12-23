defmodule ShopWeb.ProductLive.Show do
  use ShopWeb, :live_view

  @impl true
  def mount(%{"id" => id}, _session, socket) do
    {:ok, assign(socket, :id, id)}
  end

  @impl true
  def render(assigns) do
    ~H"""
    <Layouts.app flash={@flash}>
      <.header>
        Product {@id}
        <:subtitle>Details</:subtitle>
      </.header>
      <.link navigate={~p"/products/#{@id}/reviews"}>Reviews</.link>
      <.link navigate={~p"/live/products/#{@id}/edit"}>Edit</.link>
    </Layouts.app>
    """
  end
end
