defmodule Shop.Pricing do
  @moduledoc "Pricing rules (raise from a couple of calls deep)."

  def line_total(%{qty: qty, price_cents: price}) when is_integer(qty) and qty > 0,
    do: qty * price

  def with_quantity(line, qty) when is_integer(qty) and qty > 0, do: %{line | qty: qty}

  def coupon!("SAVE10", %{subtotal_cents: subtotal}), do: div(subtotal, 10)
  def coupon!(code, _totals), do: raise("coupon #{inspect(code)} has expired")
end

defmodule Shop.Orders do
  @moduledoc "Orders: checkout walks the lines through Shop.Pricing."

  @orders %{
    "1001" => %{id: 1001, lines: [%{sku: "SKU-0001", qty: 2, price_cents: 4900}, %{sku: "SKU-0002", qty: nil, price_cents: 1900}]},
    "1002" => %{id: 1002, lines: [%{sku: "SKU-0003", qty: 1, price_cents: 18900}]}
  }

  def checkout!(id) do
    order = Map.fetch!(@orders, id)
    lines = build_lines(order.lines)
    reserve_stock!(order)
    %{id: order.id, lines: lines, total_cents: Enum.sum(Enum.map(lines, & &1.total_cents))}
  end

  def total(lines), do: lines |> Enum.map(&Shop.Pricing.line_total/1) |> Enum.sum()

  defp build_lines(lines) do
    Enum.map(lines, fn line -> Map.put(line, :total_cents, Shop.Pricing.line_total(line)) end)
  end

  defp reserve_stock!(order) do
    Enum.each(order.lines, fn line ->
      if line.sku == "SKU-0003",
        do: raise("stock reservation failed for #{line.sku} (order #{order.id}): warehouse offline")
    end)
  end
end
