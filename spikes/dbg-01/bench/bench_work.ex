# DBG-01: CPU-bound workloads for the +D / beam_debug_info overhead measurements.
defmodule DbgBench.Work do
  def fib(0), do: 0
  def fib(1), do: 1

  def fib(n) do
    a = fib(n - 1)
    b = fib(n - 2)
    a + b
  end

  # list/map heavy: pattern matching, rebinding, pipelines, comprehensions
  def orders(n) do
    orders =
      for i <- 1..n do
        %{id: i, qty: rem(i, 7) + 1, price: rem(i * 31, 997), tag: if(rem(i, 3) == 0, do: :gift, else: :std)}
      end

    totals =
      orders
      |> Enum.filter(fn %{tag: tag} -> tag == :std end)
      |> Enum.map(fn order ->
        total = order.qty * order.price
        total = if total > 2000, do: total - div(total, 10), else: total
        {order.id, total}
      end)
      |> Map.new()

    Enum.reduce(totals, 0, fn {_id, t}, acc -> acc + t end)
  end

  # binaries and strings
  def text(n) do
    Enum.reduce(1..n, <<>>, fn i, acc ->
      line = "row #{i}: " <> Integer.to_string(i * i)

      case rem(i, 100) do
        0 -> <<>>
        _ -> acc <> String.upcase(line)
      end
    end)
    |> byte_size()
  end

  # a hot line for the filtered-breakpoint cost (line numbers are used by run.exs)
  def hot(0, acc), do: acc

  def hot(n, acc) do
    acc = acc + rem(n, 3)
    hot(n - 1, acc)
  end
end
