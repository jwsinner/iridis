defmodule LearnElixirWeb.HelloController do
  @moduledoc false

  use Phoenix.Controller, formats: [:text]

  def show(conn, %{"name" => name}), do: text(conn, "Hello, #{String.capitalize(name)}!")
end
