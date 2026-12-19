# Iridis macro viewer: the expander that runs in the scratch VM (ticket C-18, ADRs 0500-0504).
#
# Compiled into the scratch VM by the MACRO_PREPARE request (the host embeds this file and
# sends it once per VM); never loaded into the user's own running app. Requests arrive from
# iridis_helper_scratch.erl as maps with atom keys and answer plain terms (maps, tuples,
# binaries, integers and atoms defined here), which the helper encodes as ETF.
#
# One expansion:
#
# 1. Authoring mode only: the edited macro module (unsaved buffer) is parsed, every
#    `unquote`/`unquote_splicing` inside a `quote` is wrapped in `IridisScratch.Mark.tag/2`
#    with the index of that unquote (ADR 0502), and the module is compiled in memory.
# 2. The caller (a file, a real call site or a synthetic module around a typed call) is
#    parsed; the calls around the cursor are the candidates. Its modules are evaluated with
#    `IridisScratch.Tracer` (ADR 0501): when the compiler reaches the chosen candidate the
#    tracer has the caller's real `__ENV__` (aliases, imports, requires, the open module) and
#    expands there, while the module is still open. Compilation continues until it leaves the
#    call (so errors in the generated code are reported) and is then abandoned with a throw.
# 3. Levels: the root call is expanded once, then outermost macro calls level by level
#    (`auto`: the macro's own layers; `steps`; `full`), with aliases, imports and requires
#    threaded through blocks.
# 4. The result is printed twice, once clean and once with marker calls around unquoted
#    fragments, variables and resolved aliases; the host aligns the two (ADR 0503).
# 5. Modules defined by the request are restored from the code path, so every request sees
#    the project's compiled code plus its own buffers only. The edited macro module is the
#    exception (C-18b, ADR 0582): it stays loaded ("warm") until a request needs the code
#    path's version, and each of its quotes runs as a template, so an edit to a quote's
#    literal code changes data, not code, and costs no compile at all.

defmodule IridisScratch.Mark do
  @moduledoc false

  # Tags the AST an `unquote` produced with the index of that unquote. Nodes with metadata
  # carry it there; literals are wrapped in a one-element block (unwrapped before any further
  # expansion and when printing).
  def tag(id, {a, meta, b}) when is_list(meta), do: {a, [{:iridis_u, id} | meta], b}
  def tag(id, other), do: {:__block__, [iridis_u: id, iridis_lit: true], [other]}

  def tag_list(id, list) when is_list(list), do: Enum.map(list, &tag(id, &1))
  def tag_list(_id, other), do: other

  # Removes literal wrappers (the metadata tags are harmless and stay).
  def unwrap(ast) do
    Macro.prewalk(ast, fn
      {:__block__, meta, [lit]} = node ->
        if Keyword.get(meta, :iridis_lit), do: lit, else: node

      node ->
        node
    end)
  end
end

defmodule IridisScratch.State do
  @moduledoc false

  # State kept between requests (each request runs in its own short-lived worker): the warm
  # macro module and the quote templates, in a public ETS table owned by a process started
  # once per VM by `prepare/0`.

  @table :iridis_scratch_state

  def start do
    case :ets.whereis(@table) do
      :undefined ->
        parent = self()

        pid =
          spawn(fn ->
            :ets.new(@table, [:named_table, :public, :set, read_concurrency: true])
            send(parent, {:iridis_state, self()})

            receive do
              :stop -> :ok
            end
          end)

        receive do
          {:iridis_state, ^pid} -> :ok
        after
          5000 -> :ok
        end

      _ ->
        :ok
    end
  end

  def get(key) do
    case :ets.whereis(@table) do
      :undefined -> nil
      _ ->
        case :ets.lookup(@table, key) do
          [{_, v}] -> v
          [] -> nil
        end
    end
  end

  def put(key, value) do
    if :ets.whereis(@table) != :undefined, do: :ets.insert(@table, {key, value})
    :ok
  end

  def delete(key) do
    if :ets.whereis(@table) != :undefined, do: :ets.delete(@table, key)
    :ok
  end
end

defmodule IridisScratch.Tpl do
  @moduledoc false

  # A quote of the edited macro module, run as a template (ADR 0582). The module is
  # compiled with `build(qid, values)` where the source had `quote do ... end`; `values` are
  # its unquotes' values (computed by the compiled code, in source order) and the template
  # is the quote itself with each unquote replaced by a variable. Evaluating that quote in
  # the quote's own environment gives the same AST the compiled quote gives (aliases,
  # imports and hygiene come from the same env), so the template can change without a
  # compile. The environment is kept here at compile time rather than compiled in as a
  # `__ENV__` literal (that costs ~0.7 ms of compile per quote).
  defmacro build(qid, values) do
    env = %{__CALLER__ | tracers: [], lexical_tracker: nil, function: nil}
    IridisScratch.State.put({:env, qid}, env)

    quote do
      IridisScratch.Tpl.run(unquote(qid), unquote(values))
    end
  end

  def run(qid, values) when is_integer(qid) and is_list(values) do
    case {IridisScratch.State.get({:tpl, qid}), IridisScratch.State.get({:env, qid})} do
      {{tpl, names}, %Macro.Env{} = env} ->
        {ast, _} = Code.eval_quoted(tpl, Enum.zip(names, values), env)
        ast

      _ ->
        raise "Iridis: the macro viewer lost a quote template (#{qid}); edit again"
    end
  end
end

defmodule IridisScratch.Tracer do
  @moduledoc false

  def trace({:on_module, _bytecode, _}, env) do
    Process.put(:iridis_defined, [env.module | Process.get(:iridis_defined, [])])
    :ok
  end

  def trace({kind, meta, module, name, arity}, env)
      when kind in [:remote_macro, :imported_macro] do
    IridisScratch.Macro.on_macro(meta, module, name, arity, env)
  end

  def trace({:local_macro, meta, name, arity}, env) do
    IridisScratch.Macro.on_macro(meta, env.module, name, arity, env)
  end

  def trace(event, _env) when is_tuple(event) and tuple_size(event) >= 2 do
    case elem(event, 1) do
      meta when is_list(meta) -> IridisScratch.Macro.on_event(meta)
      _ -> :ok
    end
  end

  def trace(_event, _env), do: :ok
end

defmodule IridisScratch.Macro do
  @moduledoc false

  @schema 1
  @max_levels 16
  @max_nodes 200_000
  @max_markers 4000
  @max_text 524_288
  @not_vars [:__MODULE__, :__ENV__, :__DIR__, :__CALLER__, :__STACKTRACE__, :...]

  # ---------------------------------------------------------------------------------------
  # Entry points (called from iridis_helper_scratch)

  def prepare do
    Code.compiler_options(ignore_module_conflict: true)

    # The edited module's definition (its body, not its functions) is evaluated rather than
    # compiled to BEAM where Elixir offers it (1.18+): ~1 ms less per compile (ADR 0582).
    if Map.has_key?(Code.compiler_options(), :module_definition) do
      Code.put_compiler_option(:module_definition, :interpreted)
    end

    IridisScratch.State.start()
    %{schema: @schema, elixir: System.version()}
  end

  def expand(req) when is_map(req) do
    t0 = now()
    Process.put(:iridis_defined, [])

    try do
      run(req, t0)
    catch
      :throw, {:iridis_error, err} -> error_reply(err, t0)
    after
      restore_defined()
    end
  end

  # ---------------------------------------------------------------------------------------
  # The pipeline

  defp run(req, t0) do
    opts = %{
      mode: mode_of(req),
      steps: int(req, :steps, 0),
      kernel: Map.get(req, :kernel) == true,
      line: int(req, :line, 1),
      column: int(req, :column, 1)
    }

    {unquotes, macro_mod, t1} = compile_macro_module(Map.get(req, :macro))
    {caller_file, caller_text, line, column} = caller_of(req, opts)
    caller_ast = parse!(caller_text, caller_file, :caller_parse)
    modules = module_forms(caller_ast)
    candidates = candidates(caller_ast, line, column)

    if candidates == [] do
      throw({:iridis_error, %{phase: :no_call, message: "no macro call at the cursor"}})
    end

    pref = preferred(candidates, line, column)
    target = Map.get(req, :target) |> module_atom() || macro_mod

    state = %{
      candidates: List.to_tuple(candidates),
      preferred: pref,
      found: nil,
      fallback: nil,
      done_line: nil,
      opts: opts,
      target: target
    }

    Process.put(:iridis_state, state)
    env = %{Code.env_for_eval(file: caller_file, line: 1) | tracers: [IridisScratch.Tracer]}

    {outcome, diags} =
      Code.with_diagnostics([log: false], fn ->
        try do
          Enum.each(modules, &Code.eval_quoted_with_env(&1, [], env))
          :completed
        catch
          :throw, {:iridis_done} -> :done
          :throw, {:iridis_error, _} = e -> throw(e)
          kind, reason -> {:raised, kind, reason, __STACKTRACE__}
        end
      end)

    t2 = now()
    st = Process.get(:iridis_state)
    found = st.found || st.fallback

    case {found, outcome} do
      {nil, {:raised, kind, reason, stack}} ->
        throw({:iridis_error, raised(:caller_compile, kind, reason, stack, caller_file, diags)})

      {nil, _} ->
        throw({:iridis_error, %{phase: :no_call, message: "no macro call at the cursor"}})

      {%{error: err}, _} ->
        throw({:iridis_error, err})

      {found, _} ->
        generated_errors =
          case outcome do
            {:raised, kind, reason, stack} ->
              [raised(:generated, kind, reason, stack, caller_file, diags)]

            _ ->
              []
          end

        diag_errors =
          for d <- diags, d.severity == :error, in_call?(d, found.call_range) do
            diag(d)
          end

        render_reply(found, unquotes, generated_errors ++ diag_errors, %{
          macro_us: t1 - t0,
          caller_us: t2 - t1,
          t0: t0,
          caller_text: caller_text
        })
    end
  end

  # The call as written (its first lines), from the caller's text and the call's range.
  defp call_source(text, {l, c, el, ec}) when is_binary(text) and l > 0 and el >= l do
    lines = text |> String.split("\n") |> Enum.slice(l - 1, min(el - l + 1, 6))

    case lines do
      [] ->
        nil

      [only] when el == l ->
        String.slice(only, (c - 1)..(ec - 2)//1)

      [first | rest] ->
        Enum.join([String.slice(first, (c - 1)..-1//1) | rest], "\n") |> String.slice(0, 400)
    end
  end

  defp call_source(_, _), do: nil

  defp mode_of(req) do
    cond do
      Map.get(req, :full) == true -> :full
      int(req, :steps, 0) > 0 -> :steps
      true -> :auto
    end
  end

  # The caller: a file (with the cursor), a real call site, or a typed call.
  defp caller_of(req, opts) do
    case Map.get(req, :typed) do
      typed when is_binary(typed) and typed != "" ->
        mod = Map.get(req, :macro_name, "IridisScratch.Nothing")
        text = synthetic(mod, typed)
        {"iridis_example.ex", text, 4, 3}

      _ ->
        caller = Map.get(req, :caller, %{})
        file = Map.get(caller, :path, "nofile")
        text = source_text(caller, file)
        {file, text, opts.line, opts.column}
    end
  end

  defp synthetic(mod, typed) do
    # Line 4, column 3 is the typed call (`require` and `import` make both forms work).
    import_line =
      if String.contains?(typed, mod <> "."), do: "  # remote call", else: "  import #{mod}"

    "defmodule IridisScratch.Example do\n  require #{mod}\n" <>
      import_line <> "\n  " <> String.replace(typed, "\n", "\n  ") <> "\nend\n"
  end

  # Inline text, a copy the host wrote (long buffers), or the file itself.
  defp source_text(m, file) do
    case m do
      %{text: t} when is_binary(t) -> t
      %{text_file: f} when is_binary(f) -> read!(f)
      _ -> read!(file)
    end
  end

  defp read!(file) do
    case File.read(file) do
      {:ok, text} -> text
      {:error, why} -> throw({:iridis_error, %{phase: :caller_parse, message: "cannot read #{file}: #{:file.format_error(why)}"}})
    end
  end

  defp parse!(text, file, phase) do
    case Code.string_to_quoted(text,
           file: file,
           columns: true,
           token_metadata: true,
           emit_warnings: false
         ) do
      {:ok, ast} ->
        ast

      {:error, {meta, msg, token}} ->
        {line, col} = pos(meta)
        message = message_text(msg) <> message_text(token)

        throw({:iridis_error,
               %{phase: phase, message: message, file: file, line: line, column: col}})
    end
  end

  defp message_text({a, b}), do: message_text(a) <> message_text(b)
  defp message_text(b) when is_binary(b), do: b
  defp message_text(l) when is_list(l), do: List.to_string(l)
  defp message_text(other), do: inspect(other)

  defp pos(meta) when is_list(meta), do: {Keyword.get(meta, :line, 0), Keyword.get(meta, :column, 0)}
  defp pos(line) when is_integer(line), do: {line, 0}
  defp pos(_), do: {0, 0}

  # Only module definitions are evaluated: top-level code of a script never runs.
  defp module_forms({:__block__, _, exprs}), do: Enum.flat_map(exprs, &module_forms/1)
  defp module_forms({:defmodule, _, _} = m), do: [m]
  defp module_forms(_), do: []

  # ---------------------------------------------------------------------------------------
  # Authoring mode: compile the edited macro module with tagged unquotes

  # A call-site request sees the code path's modules: a warm edited module goes back first.
  defp compile_macro_module(nil) do
    cool_down()
    {[], nil, now()}
  end

  defp compile_macro_module(%{} = m) do
    file = Map.get(m, :path, "nofile")
    text = source_text(m, file)
    ast = parse!(text, file, :macro_parse)
    Process.put(:iridis_unquotes, [])
    Process.put(:iridis_uid, 0)
    marked = mark_quotes(ast, 0)
    unquotes = Process.get(:iridis_unquotes) |> Enum.reverse()
    Process.put(:iridis_qid, 0)
    Process.put(:iridis_tpls, [])
    forms = marked |> module_forms() |> Enum.map(&templates/1)
    tpls = Process.get(:iridis_tpls)
    # The templates are data: in place before any code that may run a quote (a module body
    # can, while it compiles).
    for {qid, tpl} <- tpls, do: IridisScratch.State.put({:tpl, qid}, tpl)
    key = {file, skeleton_hash(forms)}

    case warm() do
      %{key: ^key} ->
        # Same code, other templates: nothing to compile.
        {unquotes, first_module(ast), now()}

      old ->
        IridisScratch.State.delete(:warm)
        old_mods = if old, do: old.modules, else: []
        Process.put(:iridis_defined, [])
        env = %{Code.env_for_eval(file: file, line: 1) | tracers: [IridisScratch.Tracer]}

        {res, diags} =
          Code.with_diagnostics([log: false], fn ->
            try do
              Enum.each(forms, &Code.eval_quoted_with_env(fast(&1), [], env))
              :ok
            catch
              kind, reason -> {:raised, kind, reason, __STACKTRACE__}
            end
          end)

        defined = Process.get(:iridis_defined, []) |> Enum.uniq()

        case res do
          :ok ->
            md5s = for mod <- defined, do: {mod, md5(mod)}
            IridisScratch.State.put(:warm, %{key: key, modules: defined, md5: md5s})
            # A module the old text defined and this one does not: the code path's again.
            restore(old_mods -- defined)
            Process.put(:iridis_defined, [])
            {unquotes, first_module(ast), now()}

          {:raised, kind, reason, stack} ->
            # Restored at the end of the request (`restore_defined/0`).
            Process.put(:iridis_defined, Enum.uniq(old_mods ++ defined))
            throw({:iridis_error, raised(:macro_compile, kind, reason, stack, file, diags)})
        end
    end
  end

  # The warm module, if it is still the one loaded (a caller compile can have replaced it).
  defp warm do
    case IridisScratch.State.get(:warm) do
      %{md5: md5s} = w ->
        if Enum.all?(md5s, fn {mod, h} -> md5(mod) == h end), do: w, else: nil

      _ ->
        nil
    end
  end

  defp cool_down do
    case IridisScratch.State.get(:warm) do
      %{modules: mods} ->
        IridisScratch.State.delete(:warm)
        restore(mods)

      _ ->
        :ok
    end
  end

  defp md5(mod) do
    if :code.is_loaded(mod) != false, do: mod.module_info(:md5), else: nil
  end

  # The Erlang compiler's SSA optimisations cost ~2 ms per compile and buy nothing for code
  # that only expands macros (ADR 0582). The templates' macro needs its module required.
  defp fast({:defmodule, meta, [name, [{:do, body} | rest]]}) do
    attr = {:@, [], [{:compile, [], [[:no_ssa_opt]]}]}
    req = {:require, [], [IridisScratch.Tpl]}

    body =
      case body do
        {:__block__, bm, exprs} -> {:__block__, bm, [attr, req | exprs]}
        other -> {:__block__, [], [attr, req, other]}
      end

    {:defmodule, meta, [name, [{:do, body} | rest]]}
  end

  defp fast(other), do: other

  # Quotes as templates (ADR 0582). Walks code; a quote whose options do not change how its
  # body is read becomes `IridisScratch.Tpl.build(qid, __ENV__, [values])`, its body (with
  # each depth-1 unquote replaced by a variable) the template. The unquotes' own
  # expressions are code again, so their quotes are templates too.
  defp templates({:quote, meta, args} = q) when is_list(args) do
    case quote_parts(args) do
      {opts, body} when is_list(opts) ->
        if Enum.all?(opts, fn {k, _} -> k in [:location, :line, :generated, :context] end) do
          # An unquote's expression can hold a quote of its own: keep the outer list.
          outer = Process.get(:iridis_tvals)
          Process.put(:iridis_tvals, [])
          body = tpl_body(body, 1)
          values = Process.get(:iridis_tvals) |> Enum.reverse()
          Process.put(:iridis_tvals, outer)
          qid = Process.get(:iridis_qid)
          Process.put(:iridis_qid, qid + 1)
          names = for i <- 0..(length(values) - 1)//1, do: tvar(i)
          tpl = {:quote, meta, if(opts == [], do: [[do: body]], else: [opts, [do: body]])}
          Process.put(:iridis_tpls, [{qid, {tpl, names}} | Process.get(:iridis_tpls)])
          {{:., [], [IridisScratch.Tpl, :build]}, [line: Keyword.get(meta, :line, 0)],
           [qid, values]}
        else
          q
        end

      _ ->
        q
    end
  end

  defp templates({a, meta, args}) when is_list(args),
    do: {templates(a), meta, Enum.map(args, &templates/1)}

  defp templates({a, b}), do: {templates(a), templates(b)}
  defp templates(list) when is_list(list), do: Enum.map(list, &templates/1)
  defp templates(other), do: other

  defp quote_parts(args) do
    case args do
      [[do: b]] -> {[], b}
      [o, [do: b]] when is_list(o) -> {o, b}
      _ -> nil
    end
  end

  # A quote body (`depth` 1). Its unquotes become variables; their expressions are
  # collected (templated themselves) in source order.
  defp tpl_body({kind, meta, [expr]}, 1) when kind in [:unquote, :unquote_splicing] do
    value = templates(expr)
    vals = Process.get(:iridis_tvals)
    Process.put(:iridis_tvals, [value | vals])
    {kind, meta, [{tvar(length(vals)), [], nil}]}
  end

  # A quote inside the body: literal, unquoting off (as in `mark_quotes/2`).
  defp tpl_body({:quote, _meta, args} = q, _depth) when is_list(args), do: q

  defp tpl_body({a, meta, args}, depth) when is_list(args),
    do: {tpl_body(a, depth), meta, Enum.map(args, &tpl_body(&1, depth))}

  defp tpl_body({a, b}, depth), do: {tpl_body(a, depth), tpl_body(b, depth)}
  defp tpl_body(list, depth) when is_list(list), do: Enum.map(list, &tpl_body(&1, depth))
  defp tpl_body(other, _depth), do: other

  defp tvar(i), do: String.to_atom("iridis_u" <> Integer.to_string(i))

  # The compiled code's identity: the forms with the templates' bodies left out and without
  # the metadata that only records where tokens were (columns, closing brackets, `do`/`end`
  # positions). Lines stay (stack traces and `__ENV__` carry them), and so does every other
  # key: `no_parens` tells `map.field` from `mod.fun()`.
  @positions [:column, :closing, :do, :end, :end_of_expression, :newlines, :last, :parens]

  defp skeleton_hash(forms) do
    skel = strip(forms)
    {:erlang.phash2(skel, 4_294_967_296), :erlang.phash2({:iridis, skel}, 4_294_967_296)}
  end

  defp strip({a, meta, args}) when is_list(meta),
    do: {strip(a), Keyword.drop(meta, @positions), strip(args)}

  defp strip({a, b}), do: {strip(a), strip(b)}
  defp strip(list) when is_list(list), do: Enum.map(list, &strip/1)
  defp strip(other), do: other

  defp first_module({:__block__, _, [h | _]}), do: first_module(h)
  defp first_module({:defmodule, _, [name | _]}), do: module_atom(name)
  defp first_module(_), do: nil

  # Walks code (depth 0) and quote bodies (depth 1). Only unquotes that belong to the quote
  # being evaluated by the macro are tagged; their argument is code again. A quote inside a
  # quote body is literal code with unquoting off (Elixir's own rule), so it is left alone.
  defp mark_quotes({:quote, _meta, args} = q, depth) when is_list(args) and depth >= 1, do: q

  defp mark_quotes({:quote, meta, args}, depth) when is_list(args) do
    {opts, body} =
      case args do
        [[do: _] = b] -> {[], b}
        [o, [do: _] = b] when is_list(o) -> {o, b}
        [o, b] when is_list(o) -> {o, b}
        [kw] when is_list(kw) ->
          if Keyword.keyword?(kw) and Keyword.has_key?(kw, :do),
            do: {Keyword.delete(kw, :do), [do: Keyword.get(kw, :do)]},
            else: {nil, args}

        other -> {nil, other}
      end

    cond do
      opts == nil ->
        {:quote, meta, args}

      Keyword.get(opts, :unquote) == false ->
        {:quote, meta, args}

      true ->
        body = mark_quotes(body, depth + 1)
        {:quote, meta, if(opts == [], do: [body], else: [opts, body])}
    end
  end

  defp mark_quotes({kind, meta, [expr]}, 1) when kind in [:unquote, :unquote_splicing] do
    id = Process.get(:iridis_uid)
    Process.put(:iridis_uid, id + 1)
    {l, c} = pos(meta)
    {el, ec} = closing(meta, l, c + 8)
    Process.put(:iridis_unquotes, [{id, l, c, el, ec} | Process.get(:iridis_unquotes)])
    fun = if kind == :unquote, do: :tag, else: :tag_list
    inner = mark_quotes(expr, 0)
    {kind, meta, [{{:., [], [IridisScratch.Mark, fun]}, [], [id, inner]}]}
  end

  defp mark_quotes({a, meta, args}, depth) when is_list(args) do
    {mark_quotes(a, depth), meta, Enum.map(args, &mark_quotes(&1, depth))}
  end

  defp mark_quotes({a, b}, depth), do: {mark_quotes(a, depth), mark_quotes(b, depth)}
  defp mark_quotes(list, depth) when is_list(list), do: Enum.map(list, &mark_quotes(&1, depth))
  defp mark_quotes(other, _depth), do: other

  # The position just after the closing parenthesis (exclusive end), else a guess.
  defp closing(meta, l, c) do
    case Keyword.get(meta, :closing) do
      [_ | _] = cm -> {Keyword.get(cm, :line, l), Keyword.get(cm, :column, c) + 1}
      _ -> {l, c}
    end
  end

  # ---------------------------------------------------------------------------------------
  # Candidates: the calls whose range contains the cursor, outermost first

  defp candidates(ast, line, col) do
    {_, acc} = collect(ast, {line, col}, [])
    Enum.reverse(acc)
  end

  defp collect({form, meta, args} = node, cur, acc) when is_list(meta) and is_list(args) do
    acc =
      case call_info(node) do
        {name, name_start} ->
          start = node_start(node)
          stop = node_end(node, start)

          if within?(cur, start, stop) do
            name_len = String.length(Atom.to_string(name))
            {nl, nc} = name_start

            [
              %{
                node: node,
                start: start,
                stop: stop,
                name: name,
                on_name: within?(cur, name_start, {nl, nc + name_len}),
                key: {Keyword.get(meta, :line), Keyword.get(meta, :column)}
              }
              | acc
            ]
          else
            acc
          end

        nil ->
          acc
      end

    acc =
      case form do
        f when is_tuple(f) -> elem(collect(f, cur, acc), 1)
        _ -> acc
      end

    {node, Enum.reduce(args, acc, fn a, acc -> elem(collect(a, cur, acc), 1) end)}
  end

  defp collect({a, b}, cur, acc) do
    {_, acc} = collect(a, cur, acc)
    collect(b, cur, acc)
  end

  defp collect(list, cur, acc) when is_list(list) do
    {list, Enum.reduce(list, acc, fn a, acc -> elem(collect(a, cur, acc), 1) end)}
  end

  defp collect(other, _cur, acc), do: {other, acc}

  # {name, position of the name} for calls (local or remote), nil for anything else.
  defp call_info({name, meta, args}) when is_atom(name) and is_list(args) do
    if name in [:__block__, :__aliases__, :{}, :%{}, :<<>>, :fn, :->, :., :__MODULE__] do
      nil
    else
      {name, {Keyword.get(meta, :line, 0), Keyword.get(meta, :column, 0)}}
    end
  end

  defp call_info({{:., _, [_mod, name]}, meta, args}) when is_atom(name) and is_list(args) do
    {name, {Keyword.get(meta, :line, 0), Keyword.get(meta, :column, 0)}}
  end

  defp call_info(_), do: nil

  defp node_start({{:., _, [mod, _]}, meta, _}) do
    case mod do
      {_, m, _} when is_list(m) -> min_pos(pos(m), pos(meta))
      _ -> pos(meta)
    end
  end

  defp node_start({_, meta, _}), do: pos(meta)

  # The furthest position metadata reaches inside a node.
  defp node_end(node, start), do: far(node, start)

  defp far({form, meta, args}, acc) when is_list(meta) do
    acc = max_pos(acc, pos(meta))
    acc = Enum.reduce([:closing, :end, :end_of_expression], acc, fn k, acc ->
      case Keyword.get(meta, k) do
        [_ | _] = m -> max_pos(acc, pos(m))
        _ -> acc
      end
    end)

    acc = if is_tuple(form), do: far(form, acc), else: acc
    if is_list(args), do: Enum.reduce(args, acc, &far/2), else: acc
  end

  defp far({a, b}, acc), do: far(b, far(a, acc))
  defp far(list, acc) when is_list(list), do: Enum.reduce(list, acc, &far/2)
  defp far(_, acc), do: acc

  defp max_pos({l1, _} = a, {l2, _}) when l1 > l2, do: a
  defp max_pos({l, c1} = a, {l, c2}) when c1 >= c2, do: a
  defp max_pos({0, _} = a, _), do: a
  defp max_pos(_, b), do: b

  defp min_pos({0, _}, b), do: b
  defp min_pos(a, {0, _}), do: a
  defp min_pos(a, b), do: if(a <= b, do: a, else: b)

  defp within?({l, c}, {sl, sc}, {el, ec}) do
    {l, c} >= {sl, sc} and {l, c} <= {el, ec}
  end

  # The innermost candidate under the cursor's name token, else the innermost one.
  defp preferred(cands, _line, _col) do
    indexed = Enum.with_index(cands)

    case Enum.filter(indexed, fn {c, _} -> c.on_name end) do
      [] -> length(cands) - 1
      on -> on |> List.last() |> elem(1)
    end
  end

  # ---------------------------------------------------------------------------------------
  # Tracer callbacks (run in the compiling process)

  def on_macro(meta, module, name, _arity, env) do
    case Process.get(:iridis_state) do
      %{found: nil} = st ->
        key = {Keyword.get(meta, :line), Keyword.get(meta, :column)}
        st = maybe_finish(st, event_pos(meta))

        case find_candidate(st, key, name) do
          nil ->
            Process.put(:iridis_state, st)

          ix ->
            c = elem(st.candidates, ix)

            # Kernel macros (`defmodule`, `def`, `if`, ...) are chosen only with the cursor on
            # their name: a blank line inside a module is not a request to expand `defmodule`.
            user_macro = module != Kernel or name == :use

            cond do
              ix == st.preferred and (c.on_name or user_macro) ->
                found = expand_at(c, module, env, st)
                Process.put(:iridis_state, %{st | found: found, done_line: elem(c.stop, 0)})

              user_macro ->
                # A fallback (an enclosing macro call): the innermost one seen wins.
                found = expand_at(c, module, env, st)
                Process.put(:iridis_state, %{st | fallback: found})

              true ->
                Process.put(:iridis_state, st)
            end
        end

      %{done_line: dl} = st when is_integer(dl) ->
        _ = maybe_finish(st, event_pos(meta))
        :ok

      _ ->
        :ok
    end

    :ok
  end

  def on_event(meta) do
    case Process.get(:iridis_state) do
      %{} = st -> maybe_finish(st, event_pos(meta))
      _ -> :ok
    end

    :ok
  end

  # Abandons the compile once it is past the chosen call (or past the preferred candidate
  # with a fallback in hand).
  defp maybe_finish(st, {line, _}) when is_integer(line) and line > 0 do
    cond do
      is_integer(st.done_line) and line > st.done_line ->
        throw({:iridis_done})

      st.found == nil and st.fallback != nil and
          line > elem(elem(st.candidates, st.preferred).stop, 0) ->
        throw({:iridis_done})

      true ->
        st
    end
  end

  defp maybe_finish(st, _), do: st

  # Code generated with `location: :keep` carries another file's lines: never a reason to stop.
  defp event_pos(meta) do
    if Keyword.has_key?(meta, :keep) or Keyword.has_key?(meta, :file),
      do: {0, 0},
      else: {Keyword.get(meta, :line, 0), Keyword.get(meta, :column, 0)}
  end

  defp find_candidate(st, key, name) do
    n = tuple_size(st.candidates)

    Enum.find(0..(n - 1)//1, fn i ->
      c = elem(st.candidates, i)
      c.key == key and c.name == name
    end)
  end

  # Expands the candidate with the caller's env, while its module is open.
  defp expand_at(c, module, env, st) do
    env = %{env | tracers: []}
    node = c.node
    t = now()

    result =
      try do
        root = Macro.expand_once(node, env)

        if root === node do
          {:error, %{phase: :expand, message: "#{c.name} is not a macro here"}}
        else
          {:ok, levels(root, env, st, module, node)}
        end
      catch
        :throw, {:iridis_expand_error, kind, reason, stack, at, at_env} ->
          {kind, reason, stack} = raw_error(at, at_env) || {kind, reason, stack}
          {:error, raised(:expand, kind, reason, stack, env.file, [], at)}

        kind, reason ->
          {kind, reason, stack} = raw_error(node, env) || {kind, reason, __STACKTRACE__}
          {:error, raised(:expand, kind, reason, stack, env.file, [], node)}
      end

    {sl, sc} = c.start
    {el, ec} = c.stop
    base = %{call: node, call_range: {sl, sc, el, ec}, module: module, name: c.name, env: env, expand_us: now() - t}

    case result do
      {:ok, {ast, levels, more}} -> Map.merge(base, %{ast: ast, levels: levels, more: more})
      {:error, err} -> Map.put(base, :error, Map.merge(err, %{call_line: sl, call_column: sc}))
    end
  end

  # ---------------------------------------------------------------------------------------
  # Levels

  defp levels(root, env, st, module, node) do
    filter =
      case st.opts.mode do
        :auto -> {:target, st.target || auto_target(module, node, env)}
        _ -> if st.opts.kernel, do: :all_kernel, else: :all
      end

    max =
      case st.opts.mode do
        :steps -> st.opts.steps - 1
        _ -> @max_levels
      end

    {ast, done} = step(root, env, filter, max, 1)

    more =
      try do
        elem(walk(ast, env, if(st.opts.kernel, do: :all_kernel, else: :all)), 2)
      catch
        _, _ -> true
      end

    {ast, done, more}
  end

  # `use Foo` belongs to Foo; any other macro to its own module.
  defp auto_target(Kernel, {:use, _, [mod | _]}, env), do: expand_alias(mod, env)
  defp auto_target(module, _node, _env), do: module

  defp step(ast, _env, _filter, max, done) when max <= 0, do: {ast, done}

  defp step(ast, env, filter, max, done) do
    if size(ast) > @max_nodes do
      {ast, done}
    else
      case walk(ast, env, filter) do
        {_, _, false} -> {ast, done}
        {next, _, true} -> step(next, env, filter, max - 1, done + 1)
      end
    end
  end

  defp size(ast) do
    {_, n} = Macro.prewalk(ast, 0, fn n, acc -> {n, acc + 1} end)
    n
  end

  # One level: every outermost macro call the filter allows is expanded once; aliases,
  # imports and requires in blocks reach the statements after them.
  defp walk({:quote, _, _} = q, env, _f), do: {q, env, false}

  defp walk({:__block__, meta, exprs}, env, f) when is_list(exprs) do
    if Keyword.get(meta, :iridis_lit) do
      {{:__block__, meta, exprs}, env, false}
    else
      {exprs, env, ch} =
        Enum.reduce(exprs, {[], env, false}, fn e, {acc, env, ch} ->
          {e, env, ch2} = walk(e, env, f)
          {[e | acc], env, ch or ch2}
        end)

      {{:__block__, meta, Enum.reverse(exprs)}, env, ch}
    end
  end

  defp walk({form, meta, [arg | rest]} = node, env, _f) when form in [:alias, :import, :require] do
    {node, define(form, meta, arg, rest, env), false}
  end

  defp walk({form, meta, args} = node, env, f) when is_list(args) do
    case try_expand(node, env, f) do
      {:expanded, new} ->
        {new, env, true}

      :no ->
        {form2, ch1} =
          if is_tuple(form) do
            {x, _, c} = walk(form, env, f)
            {x, c}
          else
            {form, false}
          end

        {args2, ch2} =
          Enum.map_reduce(args, false, fn a, ch ->
            {x, _, c} = walk(a, env, f)
            {x, ch or c}
          end)

        {{form2, meta, args2}, env, ch1 or ch2}
    end
  end

  defp walk({a, b}, env, f) do
    {a, _, c1} = walk(a, env, f)
    {b, _, c2} = walk(b, env, f)
    {{a, b}, env, c1 or c2}
  end

  defp walk(list, env, f) when is_list(list) do
    {l, ch} =
      Enum.map_reduce(list, false, fn a, ch ->
        {x, _, c} = walk(a, env, f)
        {x, ch or c}
      end)

    {l, env, ch}
  end

  defp walk(other, env, _f), do: {other, env, false}

  defp define(form, meta, arg, rest, env) do
    mod = expand_alias(IridisScratch.Mark.unwrap(arg), env)
    opts = case rest do
      [o] when is_list(o) -> IridisScratch.Mark.unwrap(o)
      _ -> []
    end

    if mod != nil do
      try do
        res =
          case form do
            :alias -> Macro.Env.define_alias(env, meta, mod, literal_opts(opts, [:as, :warn]))
            :import -> Macro.Env.define_import(env, meta, mod, literal_opts(opts, [:only, :except, :warn]))
            :require -> Macro.Env.define_require(env, meta, mod, literal_opts(opts, [:as, :warn]))
          end

        case res do
          {:ok, env} -> env
          _ -> env
        end
      rescue
        _ -> env
      catch
        _, _ -> env
      end
    else
      env
    end
  end

  defp literal_opts(opts, keys) do
    for {k, v} <- opts, k in keys, Macro.quoted_literal?(v) do
      case {k, v} do
        {:as, {:__aliases__, _, parts}} -> {k, Module.concat(parts)}
        _ -> {k, v}
      end
    end
  rescue
    _ -> []
  end

  defp expand_alias({:__aliases__, _, _} = a, env) do
    case Macro.expand(a, env) do
      m when is_atom(m) -> m
      _ -> nil
    end
  rescue
    _ -> nil
  end

  defp expand_alias(m, _env) when is_atom(m), do: m
  defp expand_alias(_, _), do: nil

  defp try_expand(node, env, filter) do
    case owner(node, env) do
      nil ->
        :no

      owner ->
        if allowed?(filter, owner, node, env) do
          plain = IridisScratch.Mark.unwrap(node)

          new =
            try do
              Macro.expand_once(plain, env)
            catch
              kind, reason -> throw({:iridis_expand_error, kind, reason, __STACKTRACE__, plain, env})
            end

          if new === plain, do: :no, else: {:expanded, new}
        else
          :no
        end
    end
  end

  # Elixir replaces a failing macro's own stack frame with "expanding macro" (no file, no
  # line). Calling the macro's function directly once more gives the raw stack, so the error
  # points at the line in the macro's source.
  defp raw_error(node, env) do
    with mod when mod != nil <- owner(node, env),
         {name, args} <- name_args(node),
         {:ok, fun} <- existing_atom("MACRO-" <> Atom.to_string(name)),
         true <- function_exported?(mod, fun, length(args) + 1) do
      try do
        _ = apply(mod, fun, [env | args])
        nil
      catch
        kind, reason -> {kind, reason, __STACKTRACE__}
      end
    else
      _ -> nil
    end
  end

  defp name_args({name, _, args}) when is_atom(name) and is_list(args), do: {name, args}
  defp name_args({{:., _, [_, name]}, _, args}) when is_atom(name) and is_list(args), do: {name, args}
  defp name_args(_), do: nil

  defp existing_atom(s) do
    {:ok, String.to_existing_atom(s)}
  rescue
    _ -> :error
  end

  defp owner({name, _meta, args}, env) when is_atom(name) and is_list(args) do
    arity = length(args)

    if Macro.special_form?(name, arity) do
      nil
    else
      case Macro.Env.lookup_import(env, {name, arity}) do
        [{:macro, mod} | _] -> mod
        _ -> nil
      end
    end
  rescue
    _ -> nil
  end

  defp owner({{:., _, [mod_ast, fun]}, _meta, args}, env) when is_atom(fun) and is_list(args) do
    mod = expand_alias(IridisScratch.Mark.unwrap(mod_ast), env)

    if mod != nil and Code.ensure_loaded?(mod) and
         macro_exported?(mod, fun, length(args)) do
      mod
    else
      nil
    end
  rescue
    _ -> nil
  end

  defp owner(_, _), do: nil

  defp allowed?(:all_kernel, _owner, _node, _env), do: true
  defp allowed?(:all, Kernel, {:use, _, _}, _env), do: true
  defp allowed?(:all, Kernel, _node, _env), do: false
  defp allowed?(:all, _owner, _node, _env), do: true
  defp allowed?({:target, nil}, _, _, _), do: false
  defp allowed?({:target, t}, Kernel, {:use, _, [mod | _]}, env), do: expand_alias(IridisScratch.Mark.unwrap(mod), env) == t
  defp allowed?({:target, t}, owner, _node, _env), do: owner == t

  # ---------------------------------------------------------------------------------------
  # Printing and markers (ADR 0503)

  defp render_reply(found, unquotes, errors, t) do
    tr = now()
    fmt = formatter_opts(found.env.file)
    ast = found.ast
    Process.put(:iridis_mid, 0)
    Process.put(:iridis_ann, [])
    ctx = %{vars: true, env: found.env}
    pairs = Enum.map(statements(ast), &prepare(&1, ctx))
    annotations = Process.get(:iridis_ann) |> Enum.reverse()
    cleans = Enum.map(pairs, &to_text(elem(&1, 0), fmt))
    markeds = Enum.map(pairs, &to_text(elem(&1, 1), fmt))

    {text, marked_text, markers} =
      if Enum.all?(cleans, &match?({:ok, _}, &1)) do
        texts = Enum.map(cleans, &elem(&1, 1))
        text = join(texts, texts)

        cond do
          byte_size(text) > @max_text ->
            {binary_part(text, 0, @max_text) <> "\n# … output truncated", "", []}

          Enum.all?(markeds, &match?({:ok, _}, &1)) ->
            m = join(Enum.map(markeds, &elem(&1, 1)), texts)
            {text, m, find_markers(m)}

          true ->
            {text, "", []}
        end
      else
        {inspect(IridisScratch.Mark.unwrap(ast), pretty: true, limit: :infinity), "", []}
      end

    invalid =
      case Macro.validate(IridisScratch.Mark.unwrap(ast)) do
        :ok -> []
        {:error, bad} -> [%{phase: :invalid_ast, message: "the macro returned invalid code: " <> inspect(bad, limit: 20), line: elem(found.call_range, 0), column: elem(found.call_range, 1)}]
      end

    {cl, cc, cel, cec} = found.call_range
    tend = now()

    %{
      schema: @schema,
      status: :ok,
      text: text,
      marked: marked_text,
      markers: markers,
      annotations: annotations,
      unquotes: unquotes,
      call: %{
        line: cl,
        column: cc,
        end_line: cel,
        end_column: cec,
        module: atom_text(found.module),
        name: Atom.to_string(found.name),
        source: call_source(t.caller_text, found.call_range) || Macro.to_string(found.call) |> String.slice(0, 200)
      },
      levels: found.levels,
      more: found.more,
      errors: invalid ++ errors,
      timings: %{
        macro_us: t.macro_us,
        caller_us: t.caller_us,
        expand_us: found.expand_us,
        format_us: tend - tr,
        total_us: tend - t.t0
      }
    }
  end

  defp formatter_opts(file) do
    lwp =
      case :persistent_term.get({__MODULE__, :lwp}, nil) do
        nil ->
          l =
            try do
              {_, opts} = Mix.Tasks.Format.formatter_for_file(file)
              Keyword.get(opts, :locals_without_parens, [])
            rescue
              _ -> []
            catch
              _, _ -> []
            end

          :persistent_term.put({__MODULE__, :lwp}, l)
          l

        l ->
          l
      end

    [locals_without_parens: lwp]
  end

  # A block at the top prints without its parentheses, one statement per line; nested
  # untagged blocks are spliced (the same code: blocks do not scope).
  defp statements({:__block__, meta, exprs}) when is_list(exprs) and is_list(meta) do
    if Keyword.get(meta, :iridis_u) || Keyword.get(meta, :iridis_lit),
      do: [{:__block__, meta, exprs}],
      else: Enum.flat_map(exprs, &statements/1)
  end

  defp statements(other), do: [other]

  # Statements joined by a newline, or a blank line around multi-line ones (decided on the
  # clean texts, so both texts get the same separators).
  defp join(parts, cleans) do
    pairs = Enum.zip(parts, cleans)

    {out, _} =
      Enum.reduce(pairs, {[], nil}, fn {p, c}, {acc, prev} ->
        sep =
          cond do
            prev == nil -> ""
            String.contains?(prev, "\n") or String.contains?(c, "\n") -> "\n\n"
            true -> "\n"
          end

        {[p, sep | acc], c}
      end)

    out |> Enum.reverse() |> IO.iodata_to_binary()
  end

  defp to_text(ast, opts) do
    {:ok,
     ast
     |> Code.quoted_to_algebra(opts)
     |> Inspect.Algebra.format(98)
     |> IO.iodata_to_binary()}
  rescue
    _ -> :error
  catch
    _, _ -> :error
  end

  defp new_marker(kind) do
    id = Process.get(:iridis_mid)

    if id >= @max_markers do
      nil
    else
      Process.put(:iridis_mid, id + 1)
      Process.put(:iridis_ann, [{id, kind} | Process.get(:iridis_ann)])
      id
    end
  end

  defp wrap(nil, node), do: node
  defp wrap(id, node), do: {:__ir__, [], [id, node]}

  # Returns {clean, marked}. `ctx.vars`: whether variable-shaped nodes are variables here.
  defp prepare({:__block__, meta, [lit]}, ctx) when is_list(meta) do
    if Keyword.get(meta, :iridis_lit) do
      {c, m} = prepare(lit, ctx)
      {c, wrap(new_marker({:unquote, Keyword.get(meta, :iridis_u)}), m)}
    else
      prepare_call({:__block__, meta, [lit]}, ctx)
    end
  end

  # A literal wrapper as a call's name (`def unquote(name)(...)`): the whole call is marked
  # as a head marker; the host maps it to the name.
  defp prepare({{:__block__, hm, [name]}, meta, args}, ctx) when is_atom(name) and is_list(args) and is_list(hm) do
    if Keyword.get(hm, :iridis_lit) do
      {c, m} = prepare_call({name, meta, args}, ctx)
      id = new_marker({:unquote, Keyword.get(hm, :iridis_u)})
      {c, if(id, do: {:__ih__, [], [id, m]}, else: m)}
    else
      prepare_call({{:__block__, hm, [name]}, meta, args}, ctx)
    end
  end

  defp prepare({name, meta, c} = var, ctx) when is_atom(name) and is_list(meta) and is_atom(c) do
    u = Keyword.get(meta, :iridis_u)

    m =
      if ctx.vars and name not in @not_vars do
        counter =
          case Keyword.get(meta, :counter) do
            {_, n} when is_integer(n) -> n
            n when is_integer(n) -> n
            _ -> 0
          end

        wrap(new_marker({:var, Atom.to_string(name), atom_text(c), counter}), var)
      else
        var
      end

    {var, if(u, do: wrap(new_marker({:unquote, u}), m), else: m)}
  end

  defp prepare({:__aliases__, meta, parts} = node, ctx) when is_list(parts) do
    written = if Enum.all?(parts, &is_atom/1), do: Enum.map_join(parts, ".", &Atom.to_string/1), else: nil
    resolved = resolve_alias(node, meta, ctx)
    u = Keyword.get(meta, :iridis_u)

    {c, m} =
      case resolved do
        r when is_atom(r) and r != nil and written != nil ->
          rt = atom_text(r)

          if rt != written do
            {r, wrap(new_marker({:alias, written, rt}), r)}
          else
            {node, node}
          end

        _ ->
          {node, node}
      end

    {c, if(u, do: wrap(new_marker({:unquote, u}), m), else: m)}
  end

  # A definition's head: a bare name (`def name do`) is the function's name, not a variable.
  defp prepare({d, meta, [head | rest]}, ctx)
       when d in [:def, :defp, :defmacro, :defmacrop, :defguard, :defguardp, :defdelegate] and
              is_list(meta) do
    {ch, mh} = prepare_head(head, ctx)
    pairs = Enum.map(rest, &prepare(&1, ctx))
    clean = {d, meta, [ch | Enum.map(pairs, &elem(&1, 0))]}
    marked = {d, meta, [mh | Enum.map(pairs, &elem(&1, 1))]}
    tag(clean, marked, meta)
  end

  defp prepare({:@, meta, args}, ctx) when is_list(args) do
    prepare_call({:@, meta, args}, %{ctx | vars: false})
  end

  defp prepare({:"::", meta, [l, r]}, ctx) do
    {cl, ml} = prepare(l, ctx)
    {cr, mr} = prepare(r, %{ctx | vars: false})
    tag({:"::", meta, [cl, cr]}, {:"::", meta, [ml, mr]}, meta)
  end

  defp prepare({:&, meta, [{:/, m2, [name, arity]}]} = node, ctx) do
    case name do
      {n, _, c} when is_atom(n) and is_atom(c) -> {node, node}
      _ -> prepare_call({:&, meta, [{:/, m2, [name, arity]}]}, ctx)
    end
  end

  defp prepare({:quote, _meta, _args} = q, _ctx), do: {q, q}

  defp prepare({:var!, meta, [_ | _]} = node, ctx) do
    {c, m} = prepare_call({:var!, Keyword.delete(meta, :iridis_u), elem(node, 2)}, %{ctx | vars: false})
    name =
      case node do
        {:var!, _, [{n, _, _} | _]} when is_atom(n) -> Atom.to_string(n)
        _ -> "?"
      end

    {c, tag_meta(wrap(new_marker({:var_bang, name}), m), meta)}
  end

  defp prepare({:__block__, meta, exprs}, ctx) when is_list(meta) and is_list(exprs) do
    prepare_call({:__block__, meta, splice(exprs)}, ctx)
  end

  defp prepare({_, meta, args} = node, ctx) when is_list(meta) and is_list(args) do
    prepare_call(node, ctx)
  end

  defp prepare({a, b}, ctx) do
    {ca, ma} =
      case a do
        {:__block__, hm, [k]} when is_atom(k) and is_list(hm) ->
          if Keyword.get(hm, :iridis_lit), do: {k, k}, else: prepare(a, ctx)

        _ ->
          prepare(a, ctx)
      end

    {cb, mb} = prepare(b, ctx)
    {{ca, cb}, {ma, mb}}
  end

  defp prepare(list, ctx) when is_list(list) do
    pairs = Enum.map(list, &prepare(&1, ctx))
    {Enum.map(pairs, &elem(&1, 0)), Enum.map(pairs, &elem(&1, 1))}
  end

  defp prepare(other, _ctx), do: {other, other}

  defp prepare_call({form, meta, args}, ctx) do
    {cf, mf} = if is_atom(form), do: {form, form}, else: prepare(form, ctx)

    pairs = Enum.map(args, &prepare(&1, ctx))
    clean = {cf, meta, Enum.map(pairs, &elem(&1, 0))}
    marked = {mf, meta, Enum.map(pairs, &elem(&1, 1))}
    tag(clean, marked, meta)
  end

  defp prepare_head({:when, m, [h | guards]}, ctx) do
    {ch, mh} = prepare_head(h, ctx)
    pairs = Enum.map(guards, &prepare(&1, ctx))
    tag({:when, m, [ch | Enum.map(pairs, &elem(&1, 0))]}, {:when, m, [mh | Enum.map(pairs, &elem(&1, 1))]}, m)
  end

  defp prepare_head({name, meta, c} = h, _ctx) when is_atom(name) and is_list(meta) and is_atom(c) do
    {h, tag_meta(h, meta)}
  end

  defp prepare_head(h, ctx), do: prepare(h, ctx)

  # Nested blocks without tags are the same code spliced into their parent.
  defp splice(exprs) do
    Enum.flat_map(exprs, fn
      {:__block__, m, es} when is_list(m) and is_list(es) ->
        if Keyword.get(m, :iridis_u) || Keyword.get(m, :iridis_lit), do: [{:__block__, m, es}], else: splice(es)

      e ->
        [e]
    end)
  end

  defp tag_meta(marked, meta) do
    case Keyword.get(meta, :iridis_u) do
      nil -> marked
      u -> wrap(new_marker({:unquote, u}), marked)
    end
  end

  defp tag(clean, marked, meta) do
    case Keyword.get(meta, :iridis_u) do
      nil -> {clean, marked}
      u -> {clean, wrap(new_marker({:unquote, u}), marked)}
    end
  end

  defp resolve_alias(node, meta, ctx) do
    case Keyword.get(meta, :alias) do
      a when is_atom(a) and a not in [nil, false] ->
        a

      _ ->
        try do
          case Macro.expand(node, ctx.env) do
            m when is_atom(m) -> m
            _ -> nil
          end
        rescue
          _ -> nil
        catch
          _, _ -> nil
        end
    end
  end

  # Marker calls in the printed marked text, with their positions (codepoint columns).
  defp find_markers(text) do
    case Code.string_to_quoted(text, columns: true, token_metadata: true, emit_warnings: false) do
      {:ok, ast} ->
        {_, acc} =
          Macro.prewalk(ast, [], fn
            {kind, meta, [id, _]} = n, acc when kind in [:__ir__, :__ih__] and is_integer(id) ->
              case Keyword.get(meta, :closing) do
                [_ | _] = c ->
                  {n,
                   [
                     {id, if(kind == :__ih__, do: :head, else: :node), Keyword.get(meta, :line),
                      Keyword.get(meta, :column), Keyword.get(c, :line), Keyword.get(c, :column)}
                     | acc
                   ]}

                _ ->
                  {n, acc}
              end

            n, acc ->
              {n, acc}
          end)

        Enum.reverse(acc)

      _ ->
        []
    end
  end

  # ---------------------------------------------------------------------------------------
  # Errors

  defp raised(phase, kind, reason, stack, file, diags, at \\ nil) do
    exception = Exception.normalize(kind, reason, stack)

    message =
      case kind do
        :error -> Exception.message(exception)
        _ -> Exception.format_banner(kind, reason, stack)
      end

    {line, col, efile} = error_location(exception, stack, diags, file)

    base = %{
      phase: phase,
      message: String.slice(message, 0, 4000),
      file: efile,
      line: line,
      column: col,
      stack: frames(stack)
    }

    case at do
      {_, meta, _} when is_list(meta) ->
        {l, c} = pos(meta)
        Map.merge(base, %{call_line: l, call_column: c})

      _ ->
        base
    end
  end

  defp error_location(exception, stack, diags, file) do
    from_exception =
      case exception do
        %{line: l, file: f} when is_integer(l) and l > 0 -> {l, Map.get(exception, :column) || 0, f || file}
        _ -> nil
      end

    from_diag =
      Enum.find_value(diags, fn d ->
        if d.severity == :error do
          {l, c} = position(d.position)
          {l, c, d.file || file}
        end
      end)

    from_stack =
      Enum.find_value(stack, fn
        {m, _f, _a, loc} when is_list(loc) ->
          case {Keyword.get(loc, :file), Keyword.get(loc, :line)} do
            {f, l} when is_list(f) and is_integer(l) ->
              if user_module?(m), do: {l, 0, Path.expand(List.to_string(f))}

            _ ->
              nil
          end

        _ ->
          nil
      end)

    from_exception || from_diag || from_stack || {0, 0, file}
  end

  # Frames of the project or its deps (not Elixir, Erlang/OTP or this expander).
  defp user_module?(m) when is_atom(m) do
    case Atom.to_string(m) do
      "Elixir.IridisScratch" <> _ -> false
      "Elixir." <> _ ->
        case :code.which(m) do
          path when is_list(path) ->
            path = List.to_string(path)
            not String.starts_with?(path, List.to_string(:code.root_dir())) and
              not String.starts_with?(path, Path.dirname(List.to_string(:code.lib_dir(:elixir))))

          _ ->
            true
        end

      _ -> false
    end
  end

  defp user_module?(_), do: false

  defp position({l, c}), do: {l, c}
  defp position(l) when is_integer(l), do: {l, 0}
  defp position(_), do: {0, 0}

  # The macro's frames: up to the expander's own (the compiler's below are noise).
  defp frames(stack) do
    stack
    |> Enum.take_while(fn
      {m, _, _, _} when is_atom(m) -> not String.starts_with?(Atom.to_string(m), "Elixir.IridisScratch")
      _ -> true
    end)
    |> Enum.take(12)
    |> Enum.map(fn
      {m, f, a, loc} ->
        arity = if is_list(a), do: length(a), else: a
        file = case Keyword.get(loc, :file) do
          nil -> ""
          f -> List.to_string(f)
        end
        {atom_text(m), atom_text(f), arity, file, Keyword.get(loc, :line, 0)}

      _ ->
        {"", "", 0, "", 0}
    end)
  end

  defp diag(d) do
    {l, c} = position(d.position)
    %{phase: :generated, message: String.slice(d.message, 0, 4000), file: d.file, line: l, column: c}
  end

  defp in_call?(d, {sl, _sc, el, _ec}) do
    {l, _} = position(d.position)
    l >= sl and l <= el
  end

  defp error_reply(err, t0) do
    err = Map.put_new(err, :line, 0) |> Map.put_new(:column, 0) |> Map.put_new(:file, "")

    %{
      schema: @schema,
      status: :error,
      error: err,
      timings: %{total_us: now() - t0}
    }
  end

  # ---------------------------------------------------------------------------------------
  # Restoring the code path's modules

  defp restore_defined do
    restore(Process.get(:iridis_defined, []))
    Process.put(:iridis_defined, [])
    :ok
  end

  defp restore(mods) do
    for m <- Enum.uniq(mods), is_atom(m) do
      :code.purge(m)
      :code.delete(m)
      :code.purge(m)

      case :code.which(m) do
        path when is_list(path) -> :code.load_file(m)
        _ -> :ok
      end
    end

    :ok
  end

  # ---------------------------------------------------------------------------------------
  # Small helpers

  defp now, do: System.monotonic_time(:microsecond)

  defp int(map, key, default) do
    case Map.get(map, key) do
      v when is_integer(v) -> v
      _ -> default
    end
  end

  defp module_atom(nil), do: nil
  defp module_atom(m) when is_atom(m), do: m
  defp module_atom({:__aliases__, _, parts}) do
    if Enum.all?(parts, &is_atom/1), do: Module.concat(parts), else: nil
  end
  defp module_atom(b) when is_binary(b) do
    try do
      String.to_existing_atom("Elixir." <> b)
    rescue
      _ -> nil
    end
  end
  defp module_atom(_), do: nil

  defp atom_text(nil), do: nil
  defp atom_text(a) when is_atom(a) do
    case Atom.to_string(a) do
      "Elixir." <> rest -> rest
      other -> other
    end
  end
  defp atom_text(other), do: inspect(other)
end
