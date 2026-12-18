defmodule ShopWeb.Router do
  use ShopWeb, :router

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

  scope "/", ShopWeb do
    pipe_through :browser

    get "/", ProductController, :index
    resources "/products", ProductController, only: [:index, :show, :new, :create]
    live "/live/products", ProductLive.Index, :index
  end

  scope "/api", ShopWeb do
    pipe_through :api
    get "/products", ProductController, :index
  end
end
