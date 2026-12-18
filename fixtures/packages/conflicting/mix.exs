defmodule Conflicting.MixProject do
  use Mix.Project

  def project do
    [app: :conflicting, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  # plug_cowboy 1.x requires plug ~> 1.3.3 or ~> 1.4: no version satisfies both.
  defp deps do
    [
      {:plug, "~> 1.16"},
      {:plug_cowboy, "~> 1.0"}
    ]
  end
end
