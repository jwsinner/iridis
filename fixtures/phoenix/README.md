# Phoenix fixture

Spec §11.1 item 3, small and hand-written (ticket A-03). The large real-world Phoenix
project is `phoenix-with-deps` (hexpm, fetched; `fixtures/manifest.toml`).

A Phoenix 1.8 / LiveView 1.2 shop with no database: the `Shop.Catalog` context keeps its
products in an `Agent`, so the app compiles, runs and passes its tests anywhere (the
"DB-free subset for smoke tests"). `mix.lock` is committed; `deps/` is not.

```sh
cp -r fixtures/phoenix /tmp/shop && cd /tmp/shop
mix deps.get && mix test             # 9 tests, all pass (Elixir 1.20.5 / OTP 29.2)
mix phx.server                       # http://localhost:4000 (watchers need network once)
```

| Spec item | Where |
|---|---|
| Router (browser and API pipelines, `resources`, `live`) | `lib/shop_web/router.ex` |
| Controller (HTML and JSON, flash, redirect, 422) | `lib/shop_web/controllers/product_controller.ex` |
| Context | `lib/shop/catalog.ex` (plus an exception with `plug_status`) |
| Schema and changeset | `lib/shop/catalog/product.ex` (`embedded_schema`) |
| HEEx templates | `lib/shop_web/controllers/product_html/*.html.heex`, `components/layouts/root.html.heex` |
| Function components with `attr`/`slot` (slot attributes, `:global`, `values:`) | `lib/shop_web/components/core_components.ex`, `ProductHTML.product_form/1` |
| LiveView with `~H`, streams, PubSub, forms | `lib/shop_web/live/product_live.ex` |
| Verified routes (`~p`) | controller, templates, tests |
| Tests (context, controller, LiveView) | `test/` |
| Dependency formatter plugin | `.formatter.exs` (`Phoenix.LiveView.HTMLFormatter`, `import_deps`) |
| esbuild and tailwind watchers | `config/dev.exs` |

Nothing here needs a secret: the `secret_key_base` values in `config/dev.exs` and
`config/test.exs` are spelled-out placeholders for local use only.
