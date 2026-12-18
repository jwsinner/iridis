defmodule NotLiteral.MixProject do
  use Mix.Project

  def project, do: [app: :not_literal, version: "0.1.0", deps: deps()]

  defp deps do
    base = [{:jason, "~> 1.4"}]

    if System.get_env("WITH_DOCS") do
      base ++ [{:ex_doc, "~> 0.34", only: :dev}]
    else
      base
    end
  end
end
