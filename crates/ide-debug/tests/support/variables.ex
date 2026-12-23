# DBG-05 variables fixture. The gated test `crates/ide-debug/tests/values_elixir.rs`
# copies it into its copy of fixtures/phoenix as lib/shop/variables.ex and asserts the
# names and values at fixed lines, so every line stays where it is: append new code at the
# end.
#
# Each scenario is a function the lab script runs in a fresh process
# (`run Vars.<f> <arg>` runs `Shop.Stepping.Vars.run(f, arg)`).
defmodule Shop.Stepping.Vars.Macros do
  @moduledoc false

  # A hygienic variable: `tmp` here is not the caller's `tmp`.
  defmacro twice(e) do
    quote do
      tmp = unquote(e)
      tmp + tmp
    end
  end

  # An unhygienic one: the caller gets `leaked`.
  defmacro leak(e) do
    quote do
      var!(leaked) = unquote(e) * 10
    end
  end
end

defmodule Shop.Stepping.Vars.Account do
  @moduledoc false
  defstruct [:name, :password, :api_token, :role]
end

defmodule Shop.Stepping.Vars do
  @moduledoc false
  require Shop.Stepping.Vars.Macros, as: Macros
  alias Shop.Stepping.Vars.Account

  def run(scenario, arg) do
    result = apply(__MODULE__, scenario, [arg])
    send(:stepping_lab, {:stepping_done, self(), scenario, result})
    result
  end

  # Rebinding: x is bound three times.
  def rebinding(x) do
    x = x + 1
    x = x * 2
    y = x - 1
    {x, y}
  end

  # A pipeline into one variable.
  def pipeline(list) do
    total =
      list
      |> Enum.map(&(&1 * 2))
      |> Enum.filter(&(&1 > 2))
      |> Enum.sum()

    total + length(list)
  end

  # case / cond / with.
  def branches(n) do
    kind =
      case n do
        0 -> :zero
        m when m < 0 -> :neg
        m -> {:pos, m}
      end

    size =
      cond do
        n > 100 -> :big
        true -> :small
      end

    with {:pos, p} <- kind,
         q = p * 3 do
      {kind, size, q}
    else
      other -> {other, size}
    end
  end

  # A comprehension: the body runs in its own (lifted) function.
  def comprehension(n) do
    pairs =
      for i <- 1..n, j <- [i * 10], rem(i, 2) == 1 do
        {i, j}
      end

    length(pairs)
  end

  # Variables from macros: a hygienic `tmp` beside the user's `tmp`, and `leaked`.
  def macros(x) do
    tmp = x + 1
    y = Macros.twice(tmp)
    Macros.leak(y)
    z = leaked + tmp
    {y, z}
  end

  # Secrets: masked by name, field and keyword key.
  def secrets(name) do
    account = %Account{name: name, password: "hunter2", api_token: "tok-123", role: :admin}
    password = account.password
    opts = [user: name, secret: "s3", page: 1]
    {account.name, byte_size(password), opts}
  end

  # Large values, paged lazily.
  def large(n) do
    list = Enum.to_list(1..n)
    map = Map.new(list, &square/1)
    {length(list), map_size(map)}
  end

  # Costs: a loop with a breakpoint on its body (`timed/1` reports the loop's time).
  def timed(n) do
    {us, acc} = :timer.tc(fn -> loop(n, 0) end)
    {us, acc}
  end

  defp loop(0, acc), do: acc

  defp loop(n, acc) do
    acc = acc + n
    loop(n - 1, acc)
  end

  # Not a `&{&1, &1 * &1}` on line 115: an anonymous function is a function of its own on
  # its line, so a breakpoint there would stop again in it once per element (DBG-13).
  defp square(x), do: {x, x * x}
end

defmodule Shop.Stepping.Lines do
  @moduledoc false
  # DBG-06 line fidelity (crates/ide-debug/tests/lines_elixir.rs asserts its breakable-line
  # table, so lines stay where they are: append new code at the end).

  def run(scenario, arg) do
    result = apply(__MODULE__, scenario, [arg])
    send(:stepping_lab, {:stepping_done, self(), scenario, result})
    result
  end

  # A four-stage pipeline, one stage per line.
  def stages(list) do
    joined =
      list
      |> Enum.map(&(&1 * 3))
      |> Enum.filter(&(rem(&1, 2) == 1))
      |> Enum.map(&Integer.to_string/1)
      |> Enum.join(",")

    {joined, length(list)}
  end

  # Clause heads and their bodies: `case`, `cond`, `if`/`else`, `with`/`else`.
  def heads(n) do
    kind =
      case rem(n, 3) do
        0 ->
          :fizz

        r when r == 1 ->
          {:one, r}

        _ ->
          :other
      end

    size =
      cond do
        n > 100 ->
          :big

        true ->
          :small
      end

    sign =
      if n >= 0 do
        :pos
      else
        :neg
      end

    with {:one, r} <- kind,
         true <- r > 0 do
      {kind, size, sign}
    else
      _ ->
        {:no, size, sign}
    end
  end

  # A one-line anonymous function and capture.
  def one_line(list) do
    doubled = Enum.map(list, fn x -> x * 2 end)
    Enum.map(doubled, &(&1 + 1))
  end

  # A comprehension's filter and body on lines of their own.
  def comprehension(n) do
    for i <- 1..n,
        rem(i, 2) == 1 do
      i * i
    end
  end
end
