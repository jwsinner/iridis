defmodule Shop.Reports do
  @moduledoc "Sales reports (carries two warnings for the compile corpus)."
  require Logger

  def daily(products) do
    started_at = System.monotonic_time()
    total = Enum.reduce(products, 0, fn p, acc -> acc + p.price_cents end)
    Logger.warn("daily report total=#{total}")
    total
  end
end
