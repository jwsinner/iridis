defmodule ParseWeb.Components do
  @moduledoc "HEEx inside .ex: function components."

  use Phoenix.Component

  attr :items, :list, default: []
  slot :inner_block

  def list(assigns) do
    ~H"""
    <ul class="list">
      <li :for={item <- @items} class={if item.done, do: "done"}>
        {item.title} <%= item.note %>
      </li>
    </ul>
    {render_slot(@inner_block)}
    """
  end

  def inline(assigns), do: ~H|<span>{@label}</span>|

  def partial(assigns) do
    ~H"""
    <div class="unfinished
      <p>tag not closed
    """
  end

  defp not_heex, do: ~s"<div>not a template</div>"
end
