defmodule ShopWeb.ConnCase do
  @moduledoc "Test case for controller and LiveView tests."
  use ExUnit.CaseTemplate

  using do
    quote do
      @endpoint ShopWeb.Endpoint

      use ShopWeb, :verified_routes

      import Plug.Conn
      import Phoenix.ConnTest
      import ShopWeb.ConnCase
    end
  end

  setup _tags do
    {:ok, conn: Phoenix.ConnTest.build_conn()}
  end
end
