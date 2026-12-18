defmodule Declared.MixProject do
  use Mix.Project

  def project do
    [app: :declared, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  # Adding :jason again must route to this declaration instead of inserting a duplicate.
  defp deps do
    [
      {:jason, "~> 1.2", only: [:dev, :test]},
      {:plug, ">= 1.14.0 and < 2.0.0", override: true},
      {:local_lib, path: "../simple"},
      {:forked, git: "https://example.invalid/forked.git", tag: "v1.0.0"}
    ]
  end
end
