defmodule ShopWeb.ReviewController do
  use ShopWeb, :controller

  def index(conn, _params), do: text(conn, "reviews")
  def new(conn, _params), do: text(conn, "new review")
  def create(conn, _params), do: text(conn, "created")
  def show(conn, %{"id" => id}), do: text(conn, "review " <> id)
  def delete(conn, _params), do: text(conn, "deleted")
end

defmodule ShopWeb.AccountController do
  use ShopWeb, :controller

  def show(conn, _params), do: text(conn, "account")
  def edit(conn, _params), do: text(conn, "edit account")
  def update(conn, _params), do: text(conn, "updated")
end

defmodule ShopWeb.Admin.ReviewController do
  use ShopWeb, :controller

  def index(conn, _params), do: text(conn, "admin reviews")
  def delete(conn, _params), do: text(conn, "admin deleted")
end

defmodule ShopWeb.DevController do
  use ShopWeb, :controller

  def mailbox(conn, _params), do: text(conn, "mailbox")
  def test_only(conn, _params), do: text(conn, "test only")
end

defmodule ShopWeb.HealthPlug do
  @behaviour Plug
  import Plug.Conn

  def init(opts), do: opts
  def call(conn, _opts), do: send_resp(conn, 200, "ok")
end
