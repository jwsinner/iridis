# Captures the compiler's, the runtime's and ExUnit's own words for the errors N-01
# explains (ADR 0693), into the fixture files `tests/explain.rs` reads.
#
#     . ~/.local/iridis-toolchains/env.sh          # or any Elixir on PATH
#     elixir crates/ide-mix/tests/explain/capture.exs crates/ide-mix/tests/explain/elixir-$(elixir -e 'IO.write System.version()').txt
#
# - compiler: each case is one file compiled alone with
#   `Kernel.ParallelCompiler.compile(files, return_diagnostics: true)`; the record is each
#   diagnostic's `message` and `severity`, as Mix and the language server receive them.
# - runtime: each case runs in `try`; the record is `inspect(e.__struct__)` and
#   `Exception.message(e)`, as Iridis's ExUnit formatter sends them to the test cockpit.
# - exunit: each case is a failing ExUnit test run in this VM with a formatter that keeps
#   the same fields, plus the assertion's message and code for `ExUnit.AssertionError`.
#
# Run it once per toolchain (the fixtures are Elixir 1.19.7 / OTP 28 and Elixir 1.20.5 /
# OTP 29, the 1.20 one with `mix run` in a Learn Elixir project created with the Phoenix
# exercise, so Phoenix's NoRouteError is recorded too).
#
# The file names under /tmp are replaced by `nofile/<case>.ex`, so captures from different
# machines compare equal.

[out] = System.argv()
{:ok, _} = Application.ensure_all_started(:ex_unit)

dir = Path.join(System.tmp_dir!(), "iridis-explain-#{System.unique_integer([:positive])}")
File.mkdir_p!(dir)

compiler = [
  missing_end: """
  defmodule Greeter do
    def hello(name) do
      "Hello, " <> name
  end
  """,
  unexpected_end: """
  defmodule Greeter do
    def hello(name) do
      "Hello, " <> name
    end
    end
  end
  """,
  undefined_local_function: """
  defmodule Greeter do
    def hello(name), do: greeting(name)
  end
  """,
  undefined_remote_function: """
  defmodule Greeter do
    def shout(name), do: String.upcse(name)
  end
  """,
  undefined_module: """
  defmodule Greeter do
    def hello(name), do: Welcome.say(name)
  end
  """,
  missing_alias: """
  defmodule Learn.Pipes do
    def shout(text), do: String.upcase(text)
  end

  defmodule Learn.Greeter do
    def hello(name), do: Pipes.shout(name)
  end
  """,
  undefined_struct: """
  defmodule Greeter do
    def new(name), do: %Person{name: name}
  end
  """,
  undefined_variable: """
  defmodule Greeter do
    def hello(name), do: "Hello, " <> nmae
  end
  """,
  pin_undefined: """
  defmodule Greeter do
    def same?(value) do
      match?(^expected, value)
    end
  end
  """,
  key_literal: """
  defmodule Greeter do
    def hello do
      person = %{name: "Ada"}
      "Hello, " <> person.nmae
    end
  end
  """,
  clause_literal: """
  defmodule Greeter do
    def area({:square, side}), do: side * side
    def circle, do: area({:circle, 2})
  end
  """,
  unused_variable: """
  defmodule Greeter do
    def hello(name, greeting), do: "Hello, " <> name
  end
  """
]

runtime = [
  function_clause: fn ->
    defmodule Shapes do
      def area({:square, side}), do: side * side
    end

    Shapes.area({:circle, 2})
  end,
  match: fn ->
    {:ok, contents} = Function.identity({:error, :enoent})
    contents
  end,
  pin_match: fn ->
    expected = 1
    ^expected = Function.identity(2)
  end,
  pin_case: fn ->
    expected = :ok

    case Function.identity(:error) do
      ^expected -> :same
    end
  end,
  undefined_remote_function: fn -> apply(String, :upcse, ["ada"]) end,
  undefined_module: fn -> apply(Welcome, :say, ["ada"]) end,
  undefined_private: fn ->
    defmodule Secret do
      def visible, do: hidden()
      defp hidden, do: :ok
    end

    apply(Secret, :hidden, [])
  end,
  key_dot: fn ->
    person = Function.identity(%{name: "Ada"})
    person.nmae
  end,
  key_fetch: fn -> Map.fetch!(Function.identity(%{name: "Ada"}), :nmae) end,
  key_update: fn ->
    person = Function.identity(%{name: "Ada"})
    %{person | nmae: "Grace"}
  end,
  protocol_enumerable: fn -> Enum.map(Function.identity(42), &(&1 * 2)) end,
  arithmetic: fn -> Function.identity(1) + Function.identity("1") end,
  interpolate_tuple: fn -> "position: #{Function.identity({1, 2})}" end
]

# With Phoenix loaded (`mix run capture.exs <out>` in a project that depends on it):
# the router's error for a path it has no route for.
runtime =
  if Code.ensure_loaded?(Phoenix.Router) do
    defmodule CaptureWeb.Router do
      use Phoenix.Router
      get "/", CaptureWeb.PageController, :index
    end

    runtime ++
      [
        phoenix_no_route: fn ->
          Plug.Test.conn(:get, "/hello/ada") |> CaptureWeb.Router.call(CaptureWeb.Router.init([]))
        end
      ]
  else
    runtime
  end

exunit = [
  pin_assert: """
  expected = 1
  assert ^expected = Function.identity(2)
  """,
  equal_assert: """
  assert Function.identity("hello") == "Hello"
  """
]

record = fn io, id, from, fields, message ->
  IO.write(io, "## #{id}\nfrom: #{from}\n")
  for {k, v} <- fields, v != nil, do: IO.write(io, "#{k}: #{v}\n")
  IO.write(io, "message:\n#{String.trim_trailing(message)}\n##end\n\n")
end

clean = fn text, file, id -> String.replace(text, file, "nofile/#{id}.ex") end

{:ok, io} = File.open(out, [:write, :utf8])
phoenix =
  case Application.spec(:phoenix, :vsn) do
    nil -> ""
    vsn -> " / Phoenix #{vsn}"
  end

IO.write(io, "# Elixir #{System.version()} / OTP #{System.otp_release()}#{phoenix} (capture.exs)\n\n")

for {id, source} <- compiler do
  file = Path.join(dir, "#{id}.ex")
  File.write!(file, source)

  {errors, info} =
    case Kernel.ParallelCompiler.compile([file], return_diagnostics: true) do
      {:ok, _mods, info} -> {[], info}
      {:error, errors, info} -> {errors, info}
    end

  diags = errors ++ info.compile_warnings ++ info.runtime_warnings

  diags
  |> Enum.reject(&String.contains?(&1.message, "cannot compile module"))
  |> Enum.with_index()
  |> Enum.each(fn {d, i} ->
    suffix = if i == 0, do: "", else: ".#{i}"
    record.(io, "compiler.#{id}#{suffix}", "compiler", [severity: d.severity], clean.(d.message, file, id))
  end)

  :code.purge(Greeter)
  :code.delete(Greeter)
end

for {id, f} <- runtime do
  ExUnit.CaptureIO.capture_io(:stderr, fn ->
    try do
      f.()
      raise "case #{id} did not raise"
    rescue
      e ->
        record.(io, "runtime.#{id}", "runtime", [exception: inspect(e.__struct__)], Exception.message(e))
    end
  end)
end

defmodule Capture.Formatter do
  use GenServer
  def init(opts), do: {:ok, opts}

  def handle_cast({:test_finished, %ExUnit.Test{name: name, state: {:failed, failures}}}, s) do
    for {_kind, e, _stack} <- failures, do: send(s[:to], {:failure, name, e})
    {:noreply, s}
  end

  def handle_cast(_, s), do: {:noreply, s}
end

ExUnit.start(autorun: false, formatters: [Capture.Formatter], to: self())
ExUnit.configure(formatters: [Capture.Formatter], to: self(), seed: 0)

body =
  Enum.map_join(exunit, "\n", fn {id, code} ->
    "  test #{inspect(Atom.to_string(id))} do\n#{code}\n  end"
  end)

Code.compile_string("defmodule CaptureTest do\n  use ExUnit.Case\n#{body}\nend\n")

ExUnit.CaptureIO.capture_io(fn -> ExUnit.run() end)

failures =
  for _ <- exunit do
    receive do
      {:failure, name, e} -> {name, e}
    after
      5000 -> raise "missing ExUnit failure"
    end
  end

for {id, _} <- exunit do
  {_, e} = Enum.find(failures, fn {name, _} -> name == :"test #{id}" end)

  fields =
    case e do
      %ExUnit.AssertionError{} ->
        [
          exception: inspect(e.__struct__),
          assertion: String.replace(to_string(e.message), "\n", "\\n"),
          expr: Macro.to_string(e.expr)
        ]

      _ ->
        [exception: inspect(e.__struct__)]
    end

  record.(io, "exunit.#{id}", "exunit", fields, Exception.message(e))
end

File.close(io)
File.rm_rf!(dir)
IO.puts("wrote #{out}")
