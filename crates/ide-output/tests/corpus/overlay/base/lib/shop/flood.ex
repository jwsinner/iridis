defmodule Shop.Flood do
  @moduledoc """
  Logs at full speed from several processes for `ms` milliseconds (a real log flood; the
  :logger handler's own overload protection decides what reaches the console).
  """
  require Logger

  def run(workers \\ 4, ms \\ 4000) do
    deadline = System.monotonic_time(:millisecond) + ms

    1..workers
    |> Enum.map(fn w -> Task.async(fn -> worker(w, 1, deadline, ms) end) end)
    |> Task.await_many(:infinity)

    Process.sleep(500)
    :ok
  end

  defp worker(w, i, deadline, ms) do
    left = deadline - System.monotonic_time(:millisecond)

    if left > 0 do
      request(w, i, left < ms * 0.6 and left > ms * 0.3)
      worker(w, i + 1, deadline, ms)
    end
  end

  defp request(w, i, middle?) do
    request_id = "F" <> Base.encode16(<<w::8, i::24, :erlang.phash2({w, i}, 65_536)::16>>)
    Logger.metadata(request_id: request_id)
    Logger.info("GET /api/products/#{i}")
    Logger.debug("Processing with ShopWeb.ProductController.show/2")
    Logger.debug("cache lookup products:#{i} miss=#{rem(i, 4) == 0}")

    cond do
      w == 2 and middle? and rem(i, 15) == 0 ->
        try do
          Shop.Pricing.line_total(%{qty: Application.get_env(:shop, :flood_qty), price_cents: i})
        rescue
          e -> Logger.error(Exception.format(:error, e, __STACKTRACE__))
        end

      rem(i, 25) == 0 ->
        Logger.warning("slow upstream inventory call took #{100 + rem(i, 400)}ms (worker #{w})")

      true ->
        :ok
    end

    Logger.info("Sent 200 in #{rem(i * 37, 900) + 100}µs")
  end
end
