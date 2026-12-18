defmodule HelperBuilt.MixProject do
  use Mix.Project

  @plug_libs ~w(plug plug_crypto)a

  def project do
    [app: :helper_built, version: "0.1.0", elixir: "~> 1.18", deps: deps()]
  end

  defp deps do
    Enum.map(@plug_libs, &{&1, ">= 0.0.0"}) ++ [dep(:jason)]
  end

  defp dep(name), do: {name, "~> 1.4"}
end
