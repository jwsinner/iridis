defmodule LearnElixir do
  @moduledoc """
  Learn Elixir in Iridis: short exercises, each one a failing test.

  Run the tests (Command Palette → Run All Tests), pick a red one in the test cockpit,
  and make it pass by editing the function it names. README.md lists the exercises and
  the guide page for each.
  """

  @guide "https://hexdocs.pm/elixir/"

  @exercises %{
    1 => {"Pattern matching", "lib/learn_elixir/patterns.ex", @guide <> "pattern-matching.html"},
    2 =>
      {"Function clauses and guards", "lib/learn_elixir/clauses.ex",
       @guide <> "modules-and-functions.html"},
    3 => {"Pipes and Enum", "lib/learn_elixir/pipes.ex", @guide <> "enumerable-and-streams.html"},
    4 => {"Maps", "lib/learn_elixir/inventory.ex", @guide <> "keywords-and-maps.html"},
    5 => {"Structs", "lib/learn_elixir/account.ex", @guide <> "structs.html"},
    6 =>
      {"Tagged tuples and with", "lib/learn_elixir/signup.ex",
       @guide <> "docs-tests-and-with.html"},
    7 => {"Processes and GenServer", "lib/learn_elixir/counter.ex", @guide <> "genservers.html"},
    8 =>
      {"A Phoenix route", "lib/learn_elixir_web/controllers/hello_controller.ex",
       "https://hexdocs.pm/phoenix/routing.html"}
  }

  @doc "The title, file and guide page of exercise `number`."
  def exercise(number), do: Map.fetch!(@exercises, number)

  defmodule NotSolvedYet do
    @moduledoc "Raised by an exercise that is still waiting for its answer."
    defexception [:message, :exercise, :function]

    @impl true
    def exception(opts) do
      number = Keyword.fetch!(opts, :exercise)
      function = Keyword.fetch!(opts, :function)
      {title, file, guide} = LearnElixir.exercise(number)

      message = """
      exercise #{number} (#{title}) is not solved yet.
      Write #{function} in #{file}, save, and run the test again.
      Guide: #{guide}
      """

      %__MODULE__{message: message, exercise: number, function: function}
    end
  end

  @doc """
  Raises `LearnElixir.NotSolvedYet` for exercise `number`, naming the function to write.
  Every unsolved function calls it: replace the call with your answer.
  """
  @spec todo!(pos_integer(), String.t()) :: no_return()
  def todo!(number, function) do
    # Leave this function out of the stacktrace, so it starts where your code was called.
    {:current_stacktrace, [_info, _todo | caller]} = Process.info(self(), :current_stacktrace)
    reraise NotSolvedYet, [exercise: number, function: function], caller
  end
end
