defmodule OneLine.MixProject do
  use Mix.Project

  def project do
    [app: :one_line, version: "0.1.0", elixir: "~> 1.18", deps: [{:jason, "~> 1.4"}, {:plug, "~> 1.16"}]]
  end
end
