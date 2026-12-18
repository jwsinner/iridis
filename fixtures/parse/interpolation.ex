defmodule Parse.Interpolation do
  def nested(x) do
    "outer #{"middle #{"inner #{x}"}"} end"
  end

  def braces_inside(map) do
    "value: #{inspect(%{a: map[:a], b: "}"})} done"
  end

  def charlists(x), do: [~c"a#{x}b", 'old #{x} style']

  def atoms(x), do: [:"quoted #{x} atom", :plain, :"with space"]

  def keyword_interp(x), do: ["#{x}": 1]

  def after_all, do: :ok
end
