defmodule Comments.MixProject do
  use Mix.Project

  def project do
    [app: :comments, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  # Run "mix help deps" to learn about dependencies.
  defp deps do
    [
      # JSON
      {:jason, "~> 1.4"},
      # {:poison, "~> 6.0"},  <- commented out, must not count as declared
      {:plug, "~> 1.16"}
      # trailing comment after the last entry
    ]
  end
end
