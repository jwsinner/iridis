# Iridis formatter runner (spec ED-05, ticket C-07, ADR 0360).
#
# Run by the IDE for trusted projects only, in the Mix project's root, with MIX_ENV set:
#
#     elixir -r format.exs -e 'IridisFormat.main(System.argv())' <file> <out.json> < buffer
#
# Reads the unsaved buffer of <file> from stdin and formats it exactly as
# `mix format --stdin-filename <file> -` in this directory would: through
# Mix.Tasks.Format.formatter_for_file/2, so the right .formatter.exs applies (umbrella
# `subdirectories`, `import_deps`, `plugins`). Unlike the task it never compiles anything
# (on any supported Elixir; `mix format --no-compile` exists from 1.20 only), never starts
# Mix listeners, and writes its result to <out.json> only, so whatever mix.exs prints cannot
# corrupt the formatted text. A formatter plugin that is not compiled is reported, not
# skipped. Standard library only (JSON exists in every supported cell, ADR 0050).

defmodule IridisFormat do
  @moduledoc false

  def main([file, out | _]) do
    input = IO.binread(:stdio, :eof)
    input = if is_binary(input), do: input, else: ""

    result =
      try do
        {:ok, _} = Application.ensure_all_started(:mix)
        Mix.Local.append_archives()
        Mix.Local.append_paths()

        Mix.Project.in_project(:iridis_format_root, ".", fn module ->
          if module == nil, do: throw(:no_project)

          loader = fn plugins ->
            # Dependencies' code paths, without compiling, checking or starting anything.
            Mix.Task.run("loadpaths", ["--no-compile", "--no-listeners", "--no-deps-check"])

            case Enum.reject(plugins, &Code.ensure_loaded?/1) do
              [] -> plugins
              missing -> throw({:plugins, Enum.map(missing, &inspect/1)})
            end
          end

          {formatter, _opts} = Mix.Tasks.Format.formatter_for_file(file, plugin_loader: loader)

          try do
            %{"ok" => true, "text" => formatter.(input)}
          rescue
            e in [SyntaxError, TokenMissingError, MismatchedDelimiterError] ->
              %{
                "ok" => false,
                "kind" => "syntax",
                "exception" => inspect(e.__struct__),
                "line" => Map.get(e, :line),
                "column" => Map.get(e, :column),
                "message" => Map.get(e, :description) || Exception.message(e),
                "detail" => Exception.message(e)
              }
          end
        end)
      catch
        :no_project ->
          %{"ok" => false, "kind" => "no_project", "message" => "no mix.exs here"}

        {:plugins, missing} ->
          %{"ok" => false, "kind" => "plugin", "plugins" => missing, "message" => ""}

        kind, reason ->
          message =
            case {kind, reason} do
              {:error, %{__exception__: true} = e} -> Exception.message(e)
              {k, r} -> Exception.format_banner(k, r)
            end

          missing_dep =
            Regex.run(~r/Unknown dependency :(\w+) given to :import_deps/, message,
              capture: :all_but_first
            )

          detail =
            Exception.format(kind, reason, __STACKTRACE__) |> String.slice(0, 6000)

          case missing_dep do
            [dep] ->
              %{"ok" => false, "kind" => "missing_dep", "dep" => dep, "message" => message}

            _ ->
              %{"ok" => false, "kind" => "other", "message" => message, "detail" => detail}
          end
      end

    tmp = out <> ".tmp"
    File.write!(tmp, JSON.encode!(result))
    File.rename!(tmp, out)
    System.halt(0)
  end
end
