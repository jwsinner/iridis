defmodule Iridis.ExUnit.Event do
  @moduledoc false
  # Encodes ExUnit formatter events as the Iridis ExUnit protocol, version 1 (protocol ID 1,
  # payloads in Erlang external term format; ADRs 0090 and 0091). Every payload is a map
  # with atom keys and plain values (binaries, integers, atoms, lists, maps) and is bounded:
  # no raw user terms, application Inspect implementations only with limits. A payload that
  # was cut lists the cut fields under :truncated, and the frame's TRUNCATED flag is set.

  # Event methods (the frame's `method` field).
  @vm_started 1
  @suite_started 2
  @suite_finished 3
  @module_started 4
  @module_finished 5
  @test_started 6
  @test_finished 7
  @max_failures_reached 8
  @sigquit 9
  @formatter_error 10
  @suite_aborted 11

  # Bounds (bytes unless noted).
  @inspect_opts [limit: 50, printable_limit: 4_096, pretty: true, width: 80]
  @max_term 8_192
  @max_message 8_192
  @max_formatted 16_384
  @max_logs 65_536
  @max_failures 8
  @max_frames 32
  @max_tags 32
  @max_tag_value 256
  @max_module_tests 2_000
  @max_filters 64

  # Tags ExUnit sets itself; sent as their own fields or not at all.
  @internal_tags [
    :file,
    :line,
    :module,
    :test,
    :async,
    :registered,
    :describe,
    :describe_line,
    :test_type,
    :doctest,
    :doctest_line,
    :doctest_data,
    :test_pid,
    :parameterize
  ]

  @doc false
  def vm_started do
    payload = %{
      v: 1,
      at_us: now(),
      elixir: System.version(),
      otp: List.to_string(:erlang.system_info(:otp_release)),
      os_pid: List.to_string(:os.getpid())
    }

    {@vm_started, payload}
  end

  @doc false
  # Returns {method, payload_map} or :ignore.
  def encode({:suite_started, opts}) do
    {@suite_started,
     %{
       at_us: now(),
       seed: opts[:seed],
       max_cases: opts[:max_cases],
       max_failures: inspect_small(opts[:max_failures]),
       include: filters(opts[:include]),
       exclude: filters(opts[:exclude]),
       only_test_ids: only_test_ids(opts[:only_test_ids]),
       trace: opts[:trace] == true,
       timeout: inspect_small(opts[:timeout]),
       cwd: cwd(),
       app: mix_app(),
       test_location_relative_path: string_or_nil(opts[:test_location_relative_path]),
       repeat_until_failure: opts[:repeat_until_failure]
     }}
  end

  def encode({:suite_finished, times}) do
    {@suite_finished,
     %{at_us: now(), run_us: times[:run], async_us: times[:async], load_us: times[:load]}}
  end

  def encode({:module_started, %ExUnit.TestModule{} = m}) do
    {tests, cut?} = take(m.tests, @max_module_tests)

    tests =
      Enum.map(tests, fn t ->
        %{name: Atom.to_string(t.name), line: t.tags[:line], describe: t.tags[:describe]}
      end)

    payload = %{
      at_us: now(),
      module: inspect(m.name),
      file: string_or_nil(m.file),
      setup_all: Map.get(m, :setup_all?) == true,
      test_count: length(m.tests),
      tests: tests
    }

    {@module_started, mark(payload, cut?, :tests)}
  end

  def encode({:module_finished, %ExUnit.TestModule{} = m}) do
    base = %{at_us: now(), module: inspect(m.name), file: string_or_nil(m.file)}

    case m.state do
      {:failed, failures} ->
        {list, truncated} = failures(failures, [])

        formatted =
          safe(fn ->
            ExUnit.Formatter.format_test_all_failure(m, failures, 1, 100, &plain/2)
          end)

        {formatted, truncated} = bounded(formatted, @max_formatted, truncated, :formatted)

        payload =
          Map.merge(base, %{state: :failed, failures: list, formatted: formatted})

        {@module_finished, with_truncated(payload, truncated)}

      {:skipped, reason} ->
        {@module_finished, Map.merge(base, %{state: :skipped, reason: text(reason)})}

      _ ->
        {@module_finished, Map.put(base, :state, :ok)}
    end
  end

  def encode({:test_started, %ExUnit.Test{} = t}) do
    {@test_started, Map.put(identity(t), :at_us, now())}
  end

  def encode({:test_finished, %ExUnit.Test{} = t}) do
    {state, reason, failures} =
      case t.state do
        nil -> {:passed, nil, nil}
        {:failed, failures} -> {:failed, nil, failures}
        {:skipped, msg} -> {:skipped, text(msg), nil}
        {:excluded, msg} -> {:excluded, text(msg), nil}
        {:invalid, module} -> {:invalid, "setup_all failed in #{inspect(module.name)}", nil}
        other -> {:unknown, inspect_small(other), nil}
      end

    {tags, truncated} = tags(t.tags, [])
    {logs, truncated} = logs(t.logs, truncated)

    {failure_list, formatted, truncated} =
      case failures do
        nil ->
          {[], nil, truncated}

        failures ->
          {list, truncated} = failures(failures, truncated)

          formatted =
            safe(fn -> ExUnit.Formatter.format_test_failure(t, failures, 1, 100, &plain/2) end)

          {formatted, truncated} = bounded(formatted, @max_formatted, truncated, :formatted)
          {list, formatted, truncated}
      end

    payload =
      t
      |> identity()
      |> Map.merge(%{
        at_us: now(),
        state: state,
        reason: reason,
        time_us: t.time,
        tags: tags,
        logs: logs,
        failures: failure_list,
        formatted: formatted
      })

    {@test_finished, with_truncated(payload, truncated)}
  end

  def encode(:max_failures_reached), do: {@max_failures_reached, %{at_us: now()}}

  def encode({:sigquit, current}) do
    {running, cut?} = take(List.wrap(current), 100)

    running =
      Enum.map(running, fn
        %ExUnit.Test{} = t -> identity(t)
        %ExUnit.TestModule{} = m -> %{module: inspect(m.name), file: string_or_nil(m.file)}
        _ -> %{}
      end)

    {@sigquit, mark(%{at_us: now(), running: running}, cut?, :running)}
  end

  def encode(_other), do: :ignore

  @doc false
  # The suite's formatter died before the suite finished: `:shutdown` when Mix stopped the
  # runner because a test file failed to load.
  def suite_aborted(reason) do
    {@suite_aborted, %{at_us: now(), reason: inspect_small(reason)}}
  end

  @doc false
  # The finish of `t` when encode/1 raised on it: identity, state and duration, and for a
  # failed test one failure saying what could not be encoded, plus ExUnit's own text when
  # that can be made. Marked truncated, so the IDE shows the details were cut.
  def test_finished_fallback(%ExUnit.Test{} = t, kind, reason) do
    {state, failures, formatted} =
      case t.state do
        nil ->
          {:passed, [], nil}

        {:failed, failures} ->
          note = "<iridis: this failure could not be encoded: #{banner(kind, reason)}>"

          failure = %{
            kind: "error",
            exception: nil,
            message: note,
            assertion: nil,
            stacktrace: []
          }

          formatted =
            safe(fn -> ExUnit.Formatter.format_test_failure(t, failures, 1, 100, &plain/2) end)

          {formatted, _} = bounded(formatted, @max_formatted, [], :formatted)
          {:failed, [failure], formatted}

        {:skipped, _} ->
          {:skipped, [], nil}

        {:excluded, _} ->
          {:excluded, [], nil}

        {:invalid, _} ->
          {:invalid, [], nil}

        _ ->
          {:unknown, [], nil}
      end

    payload =
      t
      |> identity()
      |> Map.merge(%{
        at_us: now(),
        state: state,
        reason: nil,
        time_us: t.time,
        tags: [],
        logs: "",
        failures: failures,
        formatted: formatted,
        truncated: [:failures]
      })

    {@test_finished, payload}
  end

  defp banner(kind, reason) do
    bounded_text(safe(fn -> Exception.format_banner(kind, reason) end), 512)
  end

  @doc false
  def formatter_error(kind, reason) do
    {@formatter_error,
     %{at_us: now(), message: bounded_text(Exception.format_banner(kind, reason), @max_message)}}
  end

  # -------------------------------------------------------------------------------------
  # Pieces

  defp identity(%ExUnit.Test{} = t) do
    %{
      module: inspect(t.module),
      name: Atom.to_string(t.name),
      description: string_or_nil(Map.get(t, :description)),
      describe: string_or_nil(t.tags[:describe]),
      file: string_or_nil(t.tags[:file]),
      line: t.tags[:line],
      test_type: t.tags[:test_type],
      async: t.tags[:async] == true
    }
  end

  defp failures(failures, truncated) do
    {list, cut?} = take(List.wrap(failures), @max_failures)
    truncated = if cut?, do: [:failures | truncated], else: truncated

    Enum.map_reduce(list, truncated, fn {kind, reason, stack}, truncated ->
      failure(kind, reason, stack, truncated)
    end)
  end

  defp failure(kind, reason, stack, truncated) do
    {frames, cut?} = take(List.wrap(stack), @max_frames)
    truncated = if cut?, do: [:stacktrace | truncated], else: truncated

    base = %{
      kind: kind_name(kind),
      stacktrace: Enum.map(frames, &frame/1),
      exception: nil,
      message: nil,
      assertion: nil
    }

    cond do
      is_exception(reason) ->
        {message, truncated} =
          bounded(safe(fn -> Exception.message(reason) end), @max_message, truncated, :message)

        base = %{base | exception: inspect(reason.__struct__), message: message}

        case reason do
          %ExUnit.AssertionError{} = a ->
            {assertion, truncated} = assertion(a, truncated)
            {%{base | assertion: assertion}, truncated}

          _ ->
            {base, truncated}
        end

      true ->
        {message, truncated} = term(reason, truncated, :message)
        {%{base | message: message}, truncated}
    end
  end

  defp assertion(%ExUnit.AssertionError{} = a, truncated) do
    no_value = ExUnit.AssertionError.no_value()
    {expr, truncated} = code(a.expr, no_value, truncated)
    {left, truncated} = maybe_term(a.left, no_value, truncated, :left)
    {right, truncated} = maybe_term(a.right, no_value, truncated, :right)
    {doctest, truncated} = code(a.doctest, no_value, truncated)

    {%{
       message: text(a.message),
       expr: expr,
       left: left,
       right: right,
       doctest: doctest,
       context: inspect_small(Map.get(a, :context))
     }, truncated}
  end

  defp code(value, no_value, truncated) do
    cond do
      value == no_value ->
        {nil, truncated}

      is_binary(value) ->
        bounded(value, @max_term, truncated, :expr)

      true ->
        bounded(safe(fn -> Macro.to_string(value) end), @max_term, truncated, :expr)
    end
  end

  defp maybe_term(value, no_value, truncated, field) do
    if value == no_value, do: {nil, truncated}, else: term(value, truncated, field)
  end

  defp term(value, truncated, field) do
    bounded(safe(fn -> inspect(value, @inspect_opts) end), @max_term, truncated, field)
  end

  # Frames as raised: stacktraces built by hand (`reraise e, [...]`) can carry a binary
  # file, a missing location or other shapes; each becomes a frame, never a crash (IEX-15).
  defp frame({module, function, arity_or_args, location})
       when is_atom(module) and is_atom(function) do
    %{
      module: inspect(module),
      function: Atom.to_string(function),
      arity: arity(arity_or_args),
      file: location_file(location),
      line: location_line(location),
      app: app(module)
    }
  end

  defp frame({fun, arity_or_args, location}) when is_function(fun) do
    %{
      module: nil,
      function: inspect_small(fun),
      arity: arity(arity_or_args),
      file: location_file(location),
      line: location_line(location),
      app: nil
    }
  end

  defp frame(other), do: %{module: nil, function: inspect_small(other), arity: nil}

  defp arity(a) when is_integer(a), do: a
  defp arity(args) when is_list(args), do: length(args)
  defp arity(_), do: nil

  defp location_file(location) when is_list(location) do
    case List.keyfind(location, :file, 0) do
      {:file, file} when is_binary(file) -> valid_prefix(file)
      {:file, file} when is_list(file) -> safe(fn -> List.to_string(file) end)
      _ -> nil
    end
  end

  defp location_file(_), do: nil

  defp location_line(location) when is_list(location) do
    case List.keyfind(location, :line, 0) do
      {:line, line} when is_integer(line) -> line
      _ -> nil
    end
  end

  defp location_line(_), do: nil

  defp app(module) do
    case :application.get_application(module) do
      {:ok, app} -> Atom.to_string(app)
      :undefined -> nil
    end
  end

  defp tags(tags, truncated) do
    user = tags |> Map.drop(@internal_tags) |> Enum.sort()
    {list, cut?} = take(user, @max_tags)
    truncated = if cut?, do: [:tags | truncated], else: truncated

    Enum.map_reduce(list, truncated, fn {k, v}, truncated ->
      value =
        safe(fn -> inspect(v, limit: 10, printable_limit: @max_tag_value, width: :infinity) end)

      {value, truncated} = bounded(value, @max_tag_value, truncated, :tags)
      {{to_string(k), value}, truncated}
    end)
  end

  defp logs(logs, truncated) when is_binary(logs) and byte_size(logs) > @max_logs do
    # Keep the end: the lines next to the failure.
    tail = binary_part(logs, byte_size(logs) - @max_logs, @max_logs)
    {valid_suffix(tail), [:logs | truncated]}
  end

  defp logs(logs, truncated) when is_binary(logs), do: {logs, truncated}
  defp logs(_, truncated), do: {"", truncated}

  defp filters(nil), do: []

  defp filters(list) when is_list(list) do
    list
    |> Enum.take(@max_filters)
    |> Enum.map(fn
      {k, v} -> "#{k}:#{if is_binary(v), do: v, else: inspect_small(v)}"
      k -> to_string(k)
    end)
  end

  defp filters(_), do: []

  defp only_test_ids(nil), do: nil
  defp only_test_ids(ids), do: Enum.count(ids)

  defp cwd do
    case File.cwd() do
      {:ok, dir} -> dir
      _ -> nil
    end
  end

  defp mix_app do
    safe(fn ->
      if Code.ensure_loaded?(Mix.Project) and Mix.Project.get() != nil do
        case Mix.Project.config()[:app] do
          nil -> nil
          app -> Atom.to_string(app)
        end
      end
    end)
  end

  # -------------------------------------------------------------------------------------
  # Bounding helpers

  # The formatter callback for ExUnit.Formatter: plain text, no colors, no diff markup.
  # A FunctionClauseError's blame keeps ExUnit's no-colour marks (`-is_map(item)-`): they
  # are the evidence of which part of each clause failed (O-02, ADR 0857).
  defp plain(:diff_enabled?, _), do: false
  defp plain(:blame_diff, value), do: "-" <> value <> "-"
  defp plain(_key, value), do: value

  defp kind_name(kind) when is_atom(kind), do: Atom.to_string(kind)
  defp kind_name({:EXIT, _pid}), do: "EXIT"
  defp kind_name(other), do: inspect_small(other)

  defp text(nil), do: nil
  defp text(s) when is_binary(s), do: bounded_text(s, @max_message)
  defp text(other), do: inspect_small(other)

  defp string_or_nil(nil), do: nil
  defp string_or_nil(s) when is_binary(s), do: s
  defp string_or_nil(other), do: to_string(other)

  defp inspect_small(nil), do: nil
  defp inspect_small(v), do: inspect(v, limit: 10, printable_limit: 256, width: :infinity)

  defp bounded(nil, _max, truncated, _field), do: {nil, truncated}

  defp bounded(s, max, truncated, field) when byte_size(s) > max do
    {valid_prefix(binary_part(s, 0, max)), [field | truncated]}
  end

  defp bounded(s, _max, truncated, _field), do: {s, truncated}

  defp bounded_text(s, max) do
    {s, _} = bounded(s, max, [], :text)
    s
  end

  defp valid_prefix(bin), do: trim_invalid(bin, 0)

  defp trim_invalid(bin, n) when n < 4 do
    if String.valid?(bin),
      do: bin,
      else: trim_invalid(binary_part(bin, 0, max(byte_size(bin) - 1, 0)), n + 1)
  end

  defp trim_invalid(bin, _), do: bin

  defp valid_suffix(bin) do
    Enum.reduce_while(0..3, bin, fn _, b ->
      if String.valid?(b),
        do: {:halt, b},
        else: {:cont, binary_part(b, 1, max(byte_size(b) - 1, 0))}
    end)
  end

  defp take(list, max) do
    case Enum.split(list, max) do
      {head, []} -> {head, false}
      {head, _rest} -> {head, true}
    end
  end

  defp mark(payload, false, _field), do: payload
  defp mark(payload, true, field), do: Map.put(payload, :truncated, [field])

  defp with_truncated(payload, []), do: payload
  defp with_truncated(payload, fields), do: Map.put(payload, :truncated, Enum.uniq(fields))

  defp safe(fun) do
    try do
      fun.()
    rescue
      e -> "<iridis: could not format: #{inspect(e.__struct__)}>"
    catch
      _, _ -> "<iridis: could not format>"
    end
  end

  defp now, do: System.os_time(:microsecond)
end
