defprotocol SampleBank.Formattable do
  @moduledoc "One-line rendering for statement entries."
  @fallback_to_any true

  @doc "Formats `value` for a statement line."
  @spec format(t) :: String.t()
  def format(value)
end

defimpl SampleBank.Formattable, for: SampleBank.Money do
  def format(money), do: SampleBank.Money.to_string(money)
end

defimpl SampleBank.Formattable, for: Tuple do
  def format({:deposit, holder, cents}), do: "#{holder} +#{cents}"
  def format({:withdraw, holder, cents}), do: "#{holder} -#{cents}"
  def format({:transfer, from, to, cents}), do: "#{from} -> #{to} #{cents}"
  def format(other), do: inspect(other)
end

defimpl SampleBank.Formattable, for: Any do
  def format(value), do: inspect(value)
end
