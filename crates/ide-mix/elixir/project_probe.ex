# Iridis project probe (spec §8.4, ticket C-02, ADR 0133).
#
# Run by the IDE, for trusted projects only, with the project root as the working directory
# and MIX_ENV set by the IDE. The IDE compiles this file once per toolchain into its cache
# and then runs `elixir -pa <cache> -e 'IridisProjectProbe.main(System.argv())' <out.json>`
# (crates/ide-mix/src/project/probe.rs). By hand:
#
#     elixir -r project_probe.ex -e 'IridisProjectProbe.main(System.argv())' out.json
#
# It starts Mix, evaluates the project's mix.exs (and each umbrella child's) with
# Mix.Project.in_project, and writes one JSON document to <out.json>. It never compiles the
# project, never loads config, never starts the application and never writes inside the
# project. Output goes to the file only, so anything mix.exs prints on stdout or stderr
# cannot corrupt the result.
#
# Standard library only (JSON exists in every supported cell, ADR 0050). The schema is
# versioned by "schema"; additive fields keep the number, anything else bumps it (ADR 0133).

defmodule IridisProjectProbe do
  @moduledoc false

  # Writes the result for the project in the current directory to `out`, then halts.
  def main([out | _]) do
    schema = 1
    max_detail = 4000
    t0 = System.monotonic_time(:microsecond)

    # Dependency options with a natural JSON form; other options are sent as Elixir source.
    typed_options = [:only, :runtime, :optional, :in_umbrella, :override, :path, :git, :github]

    # Plain JSON for literals; anything else as {"expr": inspected}.
    scalar = fn
      v when is_binary(v) -> if String.valid?(v), do: v, else: %{"expr" => inspect(v)}
      v when is_boolean(v) or is_nil(v) or is_number(v) -> v
      v when is_atom(v) -> Atom.to_string(v)
      v -> %{"expr" => inspect(v)}
    end

    json = fn
      [] ->
        []

      [_ | _] = v ->
        # A printable list is a charlist: keep its source form. Nested lists likewise.
        if List.ascii_printable?(v) do
          %{"expr" => inspect(v)}
        else
          Enum.map(v, fn x -> if is_list(x), do: %{"expr" => inspect(x)}, else: scalar.(x) end)
        end

      v ->
        scalar.(v)
    end

    option = fn {k, v} ->
      if k in typed_options,
        do: {Atom.to_string(k), json.(v)},
        else: {Atom.to_string(k), %{"expr" => inspect(v)}}
    end

    dep = fn
      {name, req} when is_atom(name) and is_binary(req) ->
        %{"name" => Atom.to_string(name), "requirement" => req, "options" => %{}}

      {name, opts} when is_atom(name) and is_list(opts) ->
        %{
          "name" => Atom.to_string(name),
          "requirement" => nil,
          "options" => Map.new(opts, option)
        }

      {name, req, opts} when is_atom(name) and is_list(opts) ->
        %{
          "name" => Atom.to_string(name),
          "requirement" => if(is_binary(req) or is_nil(req), do: req, else: inspect(req)),
          "options" => Map.new(opts, option)
        }

      other ->
        %{"invalid" => inspect(other)}
    end

    deps = fn config -> config |> Keyword.get(:deps, []) |> List.wrap() |> Enum.map(dep) end

    strings = fn
      list, default when is_list(list) ->
        if Enum.all?(list, &is_binary/1), do: list, else: default

      _, default ->
        default
    end

    app = fn config, path ->
      %{
        "name" => to_string(config[:app]),
        "path" => path,
        "version" => json.(config[:version]),
        "elixirc_paths" => strings.(config[:elixirc_paths], ["lib"]),
        "erlc_paths" => strings.(config[:erlc_paths], ["src"]),
        "test_paths" => strings.(config[:test_paths], ["test"]),
        "deps" => deps.(config)
      }
    end

    environments = fn config ->
      dir = Path.dirname(Path.expand(config[:config_path] || "config/config.exs"))

      from_files =
        case File.ls(dir) do
          {:ok, files} ->
            for f <- files,
                Path.extname(f) == ".exs",
                f not in ["config.exs", "runtime.exs"],
                do: Path.rootname(f)

          _ ->
            []
        end

      Enum.sort(Enum.uniq([to_string(Mix.env()) | from_files]))
    end

    preferred_envs = fn module, config ->
      cli =
        if function_exported?(module, :cli, 0),
          do: Keyword.get(module.cli(), :preferred_envs, []),
          else: []

      (Keyword.get(config, :preferred_cli_env, []) ++ cli)
      |> Map.new(fn {task, env} -> {to_string(task), to_string(env)} end)
    end

    describe = fn root ->
      {:ok, _} = Application.ensure_all_started(:mix)

      Mix.Project.in_project(:iridis_probe_root, ".", fn module ->
        if module == nil, do: throw({:no_project, root})
        config = Mix.Project.config()
        umbrella? = Mix.Project.umbrella?()
        rel = fn path -> Path.relative_to(path, root) end

        apps =
          if umbrella? do
            Mix.Project.apps_paths()
            |> Enum.sort()
            |> Enum.map(fn {name, path} ->
              Mix.Project.in_project(name, path, fn _ -> app.(Mix.Project.config(), path) end)
            end)
          else
            [app.(config, ".")]
          end

        %{
          "ok" => true,
          "root" => root,
          "mix_env" => to_string(Mix.env()),
          "project_module" => inspect(module),
          "umbrella" => umbrella?,
          "apps_path" => if(umbrella?, do: config[:apps_path]),
          "apps" => apps,
          "build_path" => rel.(Mix.Project.build_path()),
          "deps_path" => rel.(Mix.Project.deps_path()),
          "lockfile" => rel.(Path.expand(config[:lockfile] || "mix.lock")),
          "config_path" => rel.(Path.expand(config[:config_path] || "config/config.exs")),
          "environments" => environments.(config),
          "preferred_envs" => preferred_envs.(module, config),
          "root_deps" => if(umbrella?, do: deps.(config), else: [])
        }
      end)
    end

    failure = fn kind, message, stacktrace ->
      detail = stacktrace |> Exception.format_stacktrace() |> String.slice(0, max_detail)
      %{"ok" => false, "error" => %{"kind" => kind, "message" => message, "detail" => detail}}
    end

    root = File.cwd!()

    result =
      try do
        if File.regular?("mix.exs"), do: describe.(root), else: throw({:no_project, root})
      rescue
        e -> failure.("exception", Exception.message(e), __STACKTRACE__)
      catch
        {:no_project, root} -> failure.("no_project", "No mix.exs in " <> root, [])
        :exit, reason -> failure.("exit", "exit: " <> inspect(reason), [])
        kind, value -> failure.(to_string(kind), inspect(value), [])
      end

    result =
      Map.merge(result, %{
        "schema" => schema,
        "elixir" => System.version(),
        "otp" => System.otp_release(),
        "eval_us" => System.monotonic_time(:microsecond) - t0
      })

    tmp = out <> ".tmp"
    File.write!(tmp, JSON.encode!(result))
    File.rename!(tmp, out)
    System.halt(if(result["ok"], do: 0, else: 2))
  end

  def main(_) do
    IO.puts(:stderr, "usage: IridisProjectProbe.main([output_json])")
    System.halt(64)
  end
end
