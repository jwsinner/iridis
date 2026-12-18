defmodule ShopWeb.Layouts do
  @moduledoc "The root and app layouts."
  use ShopWeb, :html

  embed_templates "layouts/*"

  attr :flash, :map, required: true
  slot :inner_block, required: true

  def app(assigns) do
    ~H"""
    <main class="px-4 py-8">
      <.flash kind={:info} flash={@flash} />
      <.flash kind={:error} flash={@flash} />
      {render_slot(@inner_block)}
    </main>
    """
  end
end
