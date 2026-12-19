defmodule Q5 do
  def text(n) do
    Enum.reduce(1..n, <<>>, fn i, acc ->
      line = "row #{i}: " <> Integer.to_string(i * i)
      acc <> line
    end)
  end
end
