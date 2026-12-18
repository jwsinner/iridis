defmodule MultilineTuple.MixProject do
  use Mix.Project

  def project do
    [app: :multiline_tuple, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  # Removing an element must take its whole tuple, every line of it, and nothing else.
  defp deps do
    [
      {:jason, "~> 1.4"},
      {:phoenix_live_view,
       github: "phoenixframework/phoenix_live_view", branch: "main", override: true},
      # Test-only helpers.
      {:plug, "~> 1.16", only: [:dev, :test], runtime: false},
      {:telemetry, "~> 1.0"}
    ]
  end
end
