# Learn Elixir in Iridis

Short exercises, each one a failing test. Make the tests pass and you have written
real Elixir: pattern matching, pipes, maps and structs, error handling, a GenServer
and a supervisor.

## How to work

1. **Run the tests:** Command Palette → **Run All Tests**. The test cockpit shows each
   exercise and how many you have solved.
2. **Pick the first red test.** Its message names the function to write and the file it
   is in, with a link to the guide page that explains the idea.
3. **Read the module's docs** at the top of that file (or hover over its name), write
   your answer in place of the `LearnElixir.todo!(...)` call, and save.
4. **Run the test again** from the gutter next to it, or rerun all failed tests.

Stuck on an error? Hover over the red underline: Iridis explains the common ones in
plain words. To try a line of code on its own, select it and use **Evaluate
Selection**. Open IEx (Command Palette → **Open IEx**) to play with your modules.

## The exercises

| # | Topic | Your code | Guide |
|---|---|---|---|
| 1 | Pattern matching | `lib/learn_elixir/patterns.ex` | [Pattern matching](https://hexdocs.pm/elixir/pattern-matching.html) |
| 2 | Function clauses and guards | `lib/learn_elixir/clauses.ex` | [Modules and functions](https://hexdocs.pm/elixir/modules-and-functions.html) |
| 3 | Pipes and Enum | `lib/learn_elixir/pipes.ex` | [Enumerables and streams](https://hexdocs.pm/elixir/enumerable-and-streams.html) |
| 4 | Maps | `lib/learn_elixir/inventory.ex` | [Keyword lists and maps](https://hexdocs.pm/elixir/keywords-and-maps.html) |
| 5 | Structs | `lib/learn_elixir/account.ex` | [Structs](https://hexdocs.pm/elixir/structs.html) |
| 6 | Tagged tuples and `with` | `lib/learn_elixir/signup.ex` | [Using with](https://hexdocs.pm/elixir/docs-tests-and-with.html#using-with) |
| 7 | Processes and GenServer | `lib/learn_elixir/counter.ex` | [Client-server with GenServer](https://hexdocs.pm/elixir/genservers.html) |
| 8 | Supervisors | `lib/learn_elixir/bakery.ex` | [Supervisor and Application](https://hexdocs.pm/elixir/supervisor-and-application.html) |
<!-- iridis:phoenix --> | 9 | A Phoenix route | `lib/learn_elixir_web/router.ex` | [Phoenix routing](https://hexdocs.pm/phoenix/routing.html) |

The tests are in `test/exercises/`, one file per exercise. Read them: they are the
specification, and ExUnit is worth knowing too.

Exercise 8 is best started in the running app: **Run** the project, open the runtime
view (**Show Runtime**), switch SUPERVISION to **Graph**, and kill one of the bakery's
workers to see which ones its supervisor restarts.

<!-- iridis:phoenix --> Exercise 9 uses Phoenix, fetched from hex.pm when the project was created.
<!-- iridis:no-phoenix --> There is one more exercise, a Phoenix route. It needs Phoenix from hex.pm, so it was
<!-- iridis:no-phoenix --> left out: create another Learn Elixir project with the Phoenix exercise turned on to
<!-- iridis:no-phoenix --> try it.

## Where to go next

- The [Elixir getting started guide](https://hexdocs.pm/elixir/introduction.html), from
  the beginning.
- [Mix and OTP](https://hexdocs.pm/elixir/introduction-to-mix.html): supervisors,
  applications and more processes.
- [Phoenix](https://hexdocs.pm/phoenix/overview.html), when you are ready for the web.
