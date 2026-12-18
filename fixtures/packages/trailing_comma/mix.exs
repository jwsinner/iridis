defmodule TrailingComma.MixProject do
  use Mix.Project

  def project do
    [app: :trailing_comma, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  defp deps do
    [
      {:jason, "~> 1.4"},
      {:plug, "~> 1.16"},
    ]
  end
end
