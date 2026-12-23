defmodule LearnElixirWeb.Router do
  @moduledoc false

  use Phoenix.Router

  get("/hello/:name", LearnElixirWeb.HelloController, :show)
end
