defmodule ShopWeb.Router do
  use ShopWeb, :router

  alias ShopWeb.Admin

  pipeline :browser do
    plug :accepts, ["html"]
    plug :fetch_session
    plug :fetch_live_flash
    plug :put_root_layout, html: {ShopWeb.Layouts, :root}
    plug :protect_from_forgery
    plug :put_secure_browser_headers
  end

  pipeline :api do
    plug :accepts, ["json"]
  end

  pipeline :admin do
    plug :put_secure_browser_headers
  end

  scope "/", ShopWeb do
    pipe_through :browser

    get "/", ProductController, :index
    resources "/products", ProductController, only: [:index, :show, :new, :create] do
      resources "/reviews", ReviewController, except: [:edit, :update]
    end

    resources "/account", AccountController, singleton: true, only: [:show, :edit, :update]
    live "/live/products", ProductLive.Index, :index

    live_session :store, on_mount: [] do
      live "/live/products/:id", ProductLive.Show, :show
      live "/live/products/:id/edit", ProductLive.Show, :edit
    end
  end

  scope "/admin", as: :admin do
    pipe_through [:browser, :admin]

    resources "/reviews", Admin.ReviewController, only: [:index, :delete], param: "review_id"
  end

  scope "/api", ShopWeb, as: :api do
    pipe_through :api
    get "/products", ProductController, :index

    for prefix <- ["/", "/v2"] do
      scope prefix do
        get "/reviews/:id", ReviewController, :show
      end
    end

    match :*, "/*path", ProductController, :not_found
  end

  forward "/health", ShopWeb.HealthPlug, mode: :plain

  if Mix.env() == :dev do
    scope "/dev" do
      pipe_through :browser
      get "/mailbox", ShopWeb.DevController, :mailbox
    end
  end

  if Mix.env() == :test do
    get "/test-only", ShopWeb.DevController, :test_only
  end
end
