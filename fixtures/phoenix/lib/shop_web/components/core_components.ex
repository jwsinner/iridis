defmodule ShopWeb.CoreComponents do
  @moduledoc """
  Core UI components: `header/1`, `table/1`, `input/1`, `button/1`, `flash/1`, each with
  declared `attr`s and `slot`s.
  """
  use Phoenix.Component

  attr :class, :string, default: nil
  slot :inner_block, required: true
  slot :subtitle
  slot :actions

  def header(assigns) do
    ~H"""
    <header class={["flex items-center justify-between gap-6", @class]}>
      <div>
        <h1 class="text-lg font-semibold">{render_slot(@inner_block)}</h1>
        <p :if={@subtitle != []} class="text-sm">{render_slot(@subtitle)}</p>
      </div>
      <div class="flex-none">{render_slot(@actions)}</div>
    </header>
    """
  end

  attr :id, :string, required: true
  attr :rows, :list, required: true
  attr :row_click, :any, default: nil, doc: "a function of the row, e.g. `JS.navigate/1`"

  slot :col, required: true do
    attr :label, :string
  end

  def table(assigns) do
    ~H"""
    <table id={@id} class="table">
      <thead>
        <tr>
          <th :for={col <- @col}>{col[:label]}</th>
        </tr>
      </thead>
      <tbody>
        <tr :for={row <- @rows} id={"#{@id}-#{row.id}"} phx-click={@row_click && @row_click.(row)}>
          <td :for={col <- @col}>{render_slot(col, row)}</td>
        </tr>
      </tbody>
    </table>
    """
  end

  attr :field, Phoenix.HTML.FormField, required: true
  attr :label, :string, default: nil
  attr :type, :string, default: "text", values: ~w(text number email password)
  attr :rest, :global, include: ~w(autocomplete disabled min max step)

  def input(assigns) do
    assigns = assign(assigns, :errors, Enum.map(assigns.field.errors, &translate_error/1))

    ~H"""
    <div class="field">
      <label for={@field.id}>{@label}</label>
      <input type={@type} name={@field.name} id={@field.id} value={@field.value} {@rest} />
      <p :for={msg <- @errors} class="error">{msg}</p>
    </div>
    """
  end

  attr :type, :string, default: "submit"
  attr :rest, :global
  slot :inner_block, required: true

  def button(assigns) do
    ~H"""
    <button type={@type} class="btn" {@rest}>{render_slot(@inner_block)}</button>
    """
  end

  attr :flash, :map, required: true
  attr :kind, :atom, values: [:info, :error], required: true

  def flash(assigns) do
    ~H"""
    <div :if={msg = Phoenix.Flash.get(@flash, @kind)} role="alert" class={"flash flash-#{@kind}"}>
      {msg}
    </div>
    """
  end

  def translate_error({msg, opts}) do
    Enum.reduce(opts, msg, fn {key, value}, acc ->
      String.replace(acc, "%{#{key}}", fn _ -> to_string(value) end)
    end)
  end
end
