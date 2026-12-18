//! Deterministic generator for the large Elixir file fixtures (spec §11.1 item 2, ticket
//! A-03, ADR 0182): `parse-3k`, `large-file-10k`, `large-file` (≥ 50k lines) and
//! `large-file-200k`.
//!
//! Std-only on purpose: it is compiled into `xtask` (which writes the files into the
//! fixture cache, `cargo xtask fixtures fetch`) and included with `#[path]` by benchmarks
//! and tests that want the text in memory (inside the Valgrind container, too). The same
//! spec always yields the same bytes on every OS and Rust version: a SplitMix64 stream,
//! no hash maps, no floating point. `fixtures/manifest.toml` pins each output's SHA-256 and
//! `xtask`'s tests check it, so a change to this file that changes the output fails until
//! the manifest (and `GENERATOR_VERSION`) is bumped on purpose.
//!
//! Output: whole modules, picked by the seed from nine shapes seen in Phoenix projects
//! (context, Ecto schema, GenServer, function component with `attr`/`slot` and `~H`,
//! protocol and implementation, behaviour with an exception, `__using__` macro module,
//! ExUnit test module, a utility module dense in sigils, binaries, comprehensions and
//! nested interpolation). Every file must parse without error or missing nodes in
//! tree-sitter-elixir and identically in ide-index's scanner (ide-index's
//! `tests/fixtures_gen.rs`).

#![allow(dead_code)] // each includer uses a subset

use std::fmt::Write as _;

/// Bumped whenever the generated text changes; part of the cache key.
pub const GENERATOR_VERSION: u32 = 1;

/// One generated fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spec {
    /// Fixture name as used in `perf/budgets.toml` and `fixtures/manifest.toml`.
    pub name: &'static str,
    /// File name inside the fixture's cache directory.
    pub file: &'static str,
    /// PRNG seed.
    pub seed: u64,
    /// The output has at least this many lines (whole modules; it ends with a newline).
    pub min_lines: usize,
}

/// `index.reparse` (p95 ≤ 2 ms on a 3k-line file).
pub const PARSE_3K: Spec = Spec {
    name: "parse-3k",
    file: "parse_3k.ex",
    seed: 3_000,
    min_lines: 3_000,
};
/// `edit.open` (cached 10k-line file to first highlighted paint).
pub const LARGE_FILE_10K: Spec = Spec {
    name: "large-file-10k",
    file: "large_file_10k.ex",
    seed: 10_000,
    min_lines: 10_000,
};
/// `edit.input` and the spec's "large-file fixture" (≥ 50k lines).
pub const LARGE_FILE: Spec = Spec {
    name: "large-file",
    file: "large_file_50k.ex",
    seed: 50_000,
    min_lines: 50_000,
};
/// The 200k-line stress file (ticket A-03).
pub const LARGE_FILE_200K: Spec = Spec {
    name: "large-file-200k",
    file: "large_file_200k.ex",
    seed: 200_000,
    min_lines: 200_000,
};

/// Every generated file fixture.
pub const ALL: [Spec; 4] = [PARSE_3K, LARGE_FILE_10K, LARGE_FILE, LARGE_FILE_200K];

/// The spec named `name`, if it is a generated file fixture.
pub fn spec(name: &str) -> Option<Spec> {
    ALL.into_iter().find(|s| s.name == name)
}

/// The fixture's text.
pub fn generate(spec: &Spec) -> String {
    generate_lines(spec.seed, spec.min_lines)
}

/// Elixir source of at least `min_lines` lines, deterministic in `seed`.
pub fn generate_lines(seed: u64, min_lines: usize) -> String {
    let mut out = String::with_capacity(min_lines * 34);
    let mut rng = Rng(seed ^ 0x1D15_C0DE);
    let mut lines = 0usize;
    let mut i = 0usize;
    while lines < min_lines {
        let before = out.len();
        let kind = rng.below(KINDS);
        module(&mut out, &mut rng, kind, i);
        out.push('\n');
        lines += out.as_bytes()[before..]
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        i += 1;
    }
    out
}

/// The `index.reparse` stress shape (docs/perf/a-03-fixtures.md finding 1, ADR 0200): one
/// module of `functions` functions, each `def fN(x) do case x do y -> y end end`. Every
/// `case` clause body forks a GLR stack version in tree-sitter-elixir; unpatched, the cost of
/// a one-character edit grows with the square of `functions`. Not a fixture in the manifest
/// (no seed, nothing cached); benchmarks and tests generate it in memory.
pub fn case_heavy(functions: usize) -> String {
    let mut out = String::with_capacity(functions * 60 + 32);
    out.push_str("defmodule CaseHeavy do\n");
    for i in 0..functions {
        let _ = write!(
            out,
            "  def f{i}(x) do\n    case x do\n      y -> y\n    end\n  end\n\n"
        );
    }
    out.push_str("end\n");
    out
}

/// SplitMix64: tiny, fast, and the same everywhere.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len())]
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

const AREAS: &[&str] = &[
    "Accounts",
    "Billing",
    "Catalog",
    "Inventory",
    "Shipping",
    "Notifications",
    "Reports",
    "Search",
    "Identity",
    "Payments",
    "Scheduling",
    "Audit",
];
const NOUNS: &[&str] = &[
    "account", "invoice", "order", "user", "session", "ledger", "report", "payment", "customer",
    "product", "shipment", "token", "channel", "message", "event", "policy", "budget", "metric",
    "address", "coupon", "review", "upload", "webhook", "tenant",
];
const VERBS: &[&str] = &[
    "fetch",
    "build",
    "validate",
    "normalize",
    "render",
    "publish",
    "apply",
    "compute",
    "merge",
    "split",
    "encode",
    "decode",
    "schedule",
    "notify",
    "archive",
    "refresh",
];
const FIELDS: &[(&str, &str)] = &[
    ("name", ":string"),
    ("email", ":string"),
    ("status", "Ecto.Enum, values: [:draft, :active, :archived]"),
    ("amount", ":decimal"),
    ("quantity", ":integer"),
    ("starts_at", ":utc_datetime"),
    ("metadata", ":map, default: %{}"),
    ("tags", "{:array, :string}, default: []"),
    ("confirmed", ":boolean, default: false"),
    ("notes", ":string"),
];

const KINDS: usize = 9;

fn camel(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut up = true;
    for c in s.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.push(c.to_ascii_uppercase());
            up = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Writes `tpl` with `${key}` placeholders replaced from `vars`.
fn emit(o: &mut String, tpl: &str, vars: &[(&str, &str)]) {
    let mut rest = tpl;
    while let Some(at) = rest.find("${") {
        o.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let end = after.find('}').expect("closed placeholder");
        let key = &after[..end];
        let val = vars
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
            .unwrap_or_else(|| panic!("unknown placeholder {key}"));
        o.push_str(val);
        rest = &after[end + 1..];
    }
    o.push_str(rest);
}

fn module(o: &mut String, r: &mut Rng, kind: usize, i: usize) {
    let area = r.pick(AREAS);
    let noun = r.pick(NOUNS);
    let n = i.to_string();
    let module = format!("Fixture.{area}.{}{n}", camel(noun));
    let plural = format!("{noun}s");
    let noun_camel = camel(noun);
    let vars: [(&str, &str); 6] = [
        ("mod", &module),
        ("area", area),
        ("noun", noun),
        ("Noun", &noun_camel),
        ("nouns", &plural),
        ("i", &n),
    ];
    match kind {
        0 => context(o, r, &vars),
        1 => schema(o, r, &vars),
        2 => genserver(o, r, &vars),
        3 => component(o, r, &vars),
        4 => protocol(o, r, &vars),
        5 => behaviour(o, r, &vars),
        6 => macros(o, r, &vars),
        7 => test_module(o, r, &vars),
        _ => utility(o, r, &vars),
    }
}

fn context(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod} do
  @moduledoc """
  The ${area} context: ${nouns} and their lifecycle.

  Functions here are the public boundary; schemas stay private to the context.

      iex> ${mod}.change_${noun}(%{}).valid?
      false
  """

  import Ecto.Query, warn: false
  alias Fixture.Repo
  alias Fixture.${area}.${Noun}

  @doc """
  Returns the list of ${nouns}, newest first.

  ## Options

    * `:limit` - the maximum number of rows (default `50`)
    * `:status` - only rows with this status
  """
  @spec list_${nouns}(keyword()) :: [${Noun}.t()]
  def list_${nouns}(opts \\ []) do
    limit = Keyword.get(opts, :limit, 50)

    ${Noun}
    |> where([x], x.inserted_at > ago(30, "day"))
    |> maybe_status(opts[:status])
    |> order_by(desc: :inserted_at)
    |> limit(^limit)
    |> Repo.all()
  end

  defp maybe_status(query, nil), do: query
  defp maybe_status(query, status), do: where(query, [x], x.status == ^status)

  @doc "Gets a single ${noun}. Raises if it does not exist."
  def get_${noun}!(id), do: Repo.get!(${Noun}, id)

  @doc "Creates a ${noun}."
  def create_${noun}(attrs \\ %{}) do
    %${Noun}{}
    |> ${Noun}.changeset(attrs)
    |> Repo.insert()
  end

  def update_${noun}(%${Noun}{} = ${noun}, attrs) do
    ${noun}
    |> ${Noun}.changeset(attrs)
    |> Repo.update()
  end

  def delete_${noun}(%${Noun}{} = ${noun}), do: Repo.delete(${noun})

  def change_${noun}(%${Noun}{} = ${noun} \\ %${Noun}{}, attrs \\ %{}) do
    ${Noun}.changeset(${noun}, attrs)
  end
"###,
        v,
    );
    let verbs = 1 + r.below(4);
    for _ in 0..verbs {
        let verb = r.pick(VERBS);
        emit(
            o,
            r###"
  @doc """
  Runs `${verb}` over every ${noun} in `ids` inside one transaction.
  Returns `{:ok, count}` or the first error.
  """
  @spec ${verb}_${nouns}([integer()]) :: {:ok, non_neg_integer()} | {:error, term()}
  def ${verb}_${nouns}(ids) when is_list(ids) do
    Repo.transaction(fn ->
      ids
      |> Enum.map(&get_${noun}!/1)
      |> Enum.reduce_while(0, fn ${noun}, acc ->
        case do_${verb}(${noun}) do
          {:ok, _} -> {:cont, acc + 1}
          {:error, reason} -> {:halt, Repo.rollback(reason)}
        end
      end)
    end)
  end

  defp do_${verb}(%${Noun}{status: :archived}), do: {:error, :archived}
  defp do_${verb}(${noun}), do: update_${noun}(${noun}, %{notes: "${verb} at #{DateTime.utc_now()}"})
"###,
            &[v, &[("verb", verb)]].concat(),
        );
    }
    o.push_str("end\n");
}

fn schema(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod} do
  @moduledoc false
  use Ecto.Schema
  import Ecto.Changeset

  @type t :: %__MODULE__{}
  @primary_key {:id, :binary_id, autogenerate: true}
  @foreign_key_type :binary_id

  schema "${area}_${nouns}" do
"###,
        v,
    );
    let n = 3 + r.below(6);
    let start = r.below(FIELDS.len());
    let mut names = Vec::new();
    for k in 0..n {
        let (f, ty) = FIELDS[(start + k) % FIELDS.len()];
        let _ = writeln!(o, "    field :{f}, {ty}");
        names.push(f);
    }
    emit(
        o,
        r###"    belongs_to :owner, Fixture.Accounts.User
    has_many :events, Fixture.Audit.Event, foreign_key: :subject_id

    timestamps(type: :utc_datetime)
  end

  @required ~w(${first})a
"###,
        &[v, &[("first", names[0])]].concat(),
    );
    o.push_str("  @optional ~w(");
    for (k, f) in names.iter().enumerate().skip(1) {
        if k > 1 {
            o.push(' ');
        }
        o.push_str(f);
    }
    o.push_str(")a\n");
    emit(
        o,
        r###"
  @doc false
  def changeset(${noun}, attrs) do
    ${noun}
    |> cast(attrs, @required ++ @optional)
    |> validate_required(@required)
    |> validate_length(:${first}, max: 160)
    |> unique_constraint([:owner_id, :${first}], name: :${nouns}_owner_${first}_index)
    |> prepare_changes(fn changeset ->
      if get_change(changeset, :${first}) do
        put_change(changeset, :updated_at, DateTime.truncate(DateTime.utc_now(), :second))
      else
        changeset
      end
    end)
  end
end
"###,
        &[v, &[("first", names[0])]].concat(),
    );
}

fn genserver(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    let interval = (1 + r.below(60)) * 1000;
    let interval = interval.to_string();
    emit(
        o,
        r###"defmodule ${mod} do
  @moduledoc """
  Keeps the hot ${nouns} in memory and refreshes them every ${interval} ms.
  """
  use GenServer
  require Logger

  @interval ${interval}

  defstruct entries: %{}, hits: 0, misses: 0, timer: nil

  ## Client

  def start_link(opts) do
    GenServer.start_link(__MODULE__, opts, name: Keyword.get(opts, :name, __MODULE__))
  end

  @spec lookup(GenServer.server(), term()) :: {:ok, term()} | :error
  def lookup(server \\ __MODULE__, key), do: GenServer.call(server, {:lookup, key})

  def put(server \\ __MODULE__, key, value), do: GenServer.cast(server, {:put, key, value})

  ## Server

  @impl true
  def init(opts) do
    Process.flag(:trap_exit, true)
    state = %__MODULE__{entries: Map.new(Keyword.get(opts, :seed, []))}
    {:ok, schedule(state), {:continue, :warm}}
  end

  @impl true
  def handle_continue(:warm, state) do
    Logger.debug("warming #{map_size(state.entries)} ${nouns}")
    {:noreply, state}
  end

  @impl true
  def handle_call({:lookup, key}, _from, %{entries: entries} = state) do
    case entries do
      %{^key => value} -> {:reply, {:ok, value}, %{state | hits: state.hits + 1}}
      %{} -> {:reply, :error, %{state | misses: state.misses + 1}}
    end
  end

  @impl true
  def handle_cast({:put, key, value}, state) do
    {:noreply, update_in(state.entries, &Map.put(&1, key, value))}
  end

  @impl true
  def handle_info(:refresh, state) do
    entries =
      for {key, value} <- state.entries, not expired?(value), into: %{} do
        {key, value}
      end

    {:noreply, schedule(%{state | entries: entries})}
  end

  def handle_info({:EXIT, _pid, reason}, state) do
    Logger.warning("linked process exited: #{inspect(reason)}")
    {:noreply, state}
  end

  @impl true
  def terminate(_reason, %{timer: timer}) do
    if timer, do: Process.cancel_timer(timer)
    :ok
  end

  defp schedule(state), do: %{state | timer: Process.send_after(self(), :refresh, @interval)}

  defp expired?(%{expires_at: at}), do: DateTime.compare(at, DateTime.utc_now()) == :lt
  defp expired?(_), do: false
end
"###,
        &[v, &[("interval", &interval)]].concat(),
    );
}

fn component(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod} do
  @moduledoc "Function components for ${nouns}."
  use Phoenix.Component
  alias Phoenix.LiveView.JS

  attr :${noun}, :map, required: true
  attr :class, :string, default: nil
  attr :rest, :global, include: ~w(disabled form)
  slot :inner_block, required: true
  slot :action, doc: "buttons shown in the header" do
    attr :label, :string
  end

  def ${noun}_card(assigns) do
    ~H"""
    <div id={"${noun}-#{@${noun}.id}"} class={["card", @class]} {@rest}>
      <header class="flex items-center gap-2">
        <h2 class="text-lg">{@${noun}.name}</h2>
        <button :for={action <- @action} phx-click={JS.push("act", value: %{id: @${noun}.id})}>
          {action.label}
        </button>
      </header>
      <%= render_slot(@inner_block) %>
    </div>
    """
  end

  attr :rows, :list, default: []
  attr :empty, :string, default: "No ${nouns} yet."

  def ${noun}_table(assigns) do
    ~H"""
    <table :if={@rows != []}>
      <tr :for={row <- @rows}>
        <td>{row.name}</td>
        <td class={if row.confirmed, do: "ok", else: "pending"}>{row.status}</td>
      </tr>
    </table>
    <p :if={@rows == []} class="empty">{@empty}</p>
    """
  end
"###,
        v,
    );
    if r.chance(50) {
        emit(
            o,
            r###"
  def toggle(js \\ %JS{}, id) do
    js
    |> JS.toggle(to: "##{id}", in: {"ease-out duration-200", "opacity-0", "opacity-100"})
    |> JS.toggle_class("open", to: "##{id}-button")
  end
"###,
            v,
        );
    }
    o.push_str("end\n");
}

fn protocol(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defprotocol ${mod}.Exportable do
  @moduledoc "Turns ${nouns} into rows for CSV export."
  @fallback_to_any true

  @spec to_row(t()) :: [String.t()]
  def to_row(value)
end

defimpl ${mod}.Exportable, for: Map do
  def to_row(map) do
    map
    |> Enum.sort_by(fn {k, _} -> to_string(k) end)
    |> Enum.map(fn {_k, v} -> to_string(v) end)
  end
end

defimpl ${mod}.Exportable, for: Any do
  def to_row(%_{} = struct), do: struct |> Map.from_struct() |> @protocol.to_row()
  def to_row(other), do: [inspect(other)]
end
"###,
        v,
    );
    if r.chance(60) {
        emit(
            o,
            r###"
defmodule ${mod}.Export do
  @moduledoc false
  alias ${mod}.Exportable

  @separator ","

  def csv(rows, headers) do
    [headers | Enum.map(rows, &Exportable.to_row/1)]
    |> Enum.map_join("\n", fn cells -> Enum.map_join(cells, @separator, &escape/1) end)
  end

  defp escape(cell) do
    if String.contains?(cell, [@separator, "\"", "\n"]) do
      ~s("#{String.replace(cell, "\"", "\"\"")}")
    else
      cell
    end
  end
end
"###,
            v,
        );
    }
}

fn behaviour(o: &mut String, _r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod}.Error do
  @moduledoc false
  defexception [:reason, :${noun}, message: "${noun} adapter failed"]

  @impl true
  def message(%{reason: reason, ${noun}: ${noun}}) do
    "could not process ${noun} #{inspect(${noun})}: #{inspect(reason)}"
  end
end

defmodule ${mod}.Adapter do
  @moduledoc """
  Behaviour for ${noun} delivery adapters.
  """

  @callback deliver(map(), keyword()) :: {:ok, term()} | {:error, ${mod}.Error.t()}
  @callback name() :: String.t()
  @optional_callbacks name: 0

  @doc "Delivers through `adapter`, raising on failure."
  def deliver!(adapter, ${noun}, opts \\ []) do
    case adapter.deliver(${noun}, opts) do
      {:ok, result} ->
        result

      {:error, %${mod}.Error{} = error} ->
        raise error

      other ->
        raise ${mod}.Error, reason: {:unexpected, other}, ${noun}: ${noun}
    end
  rescue
    e in [ArgumentError, KeyError] ->
      reraise ${mod}.Error, [reason: e, ${noun}: ${noun}], __STACKTRACE__
  after
    :telemetry.execute([:fixture, :${noun}, :deliver], %{count: 1}, %{adapter: adapter})
  end
end
"###,
        v,
    );
}

fn macros(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod}.DSL do
  @moduledoc """
  A small DSL: `use ${mod}.DSL` and declare `rule/2` entries.
  """

  defmacro __using__(opts) do
    quote location: :keep do
      import unquote(__MODULE__), only: [rule: 2]
      Module.register_attribute(__MODULE__, :rules, accumulate: true)
      @prefix unquote(Keyword.get(opts, :prefix, "${noun}"))
      @before_compile unquote(__MODULE__)
    end
  end

  defmacro rule(name, do: block) when is_atom(name) do
    fun = :"rule_#{name}"

    quote do
      @rules unquote(name)
      def unquote(fun)(var!(input)), do: unquote(block)
    end
  end

  defmacro __before_compile__(env) do
    rules = env.module |> Module.get_attribute(:rules) |> Enum.reverse()

    quote do
      def rules, do: unquote(rules)
      def prefix, do: @prefix
    end
  end
end

defmodule ${mod} do
  @moduledoc false
  use ${mod}.DSL, prefix: "${area}"
"###,
        v,
    );
    let n = 2 + r.below(4);
    for k in 0..n {
        let verb = r.pick(VERBS);
        let k = k.to_string();
        emit(
            o,
            r###"
  rule :${verb}_${k} do
    input
    |> Map.get(:${noun}, %{})
    |> Map.update(:count, ${k}, &(&1 + ${k}))
  end
"###,
            &[v, &[("verb", verb), ("k", &k)]].concat(),
        );
    }
    o.push_str("end\n");
}

fn test_module(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod}Test do
  use ExUnit.Case, async: true
  import ExUnit.CaptureLog

  alias Fixture.${area}

  doctest Fixture.${area}

  setup context do
    ${noun} = %{id: System.unique_integer([:positive]), name: "${noun} #{context.test}"}
    {:ok, ${noun}: ${noun}}
  end

  describe "list_${nouns}/1" do
    test "returns rows newest first", %{${noun}: ${noun}} do
      assert [%{id: id} | _] = [${noun}]
      assert id == ${noun}.id
    end

    @tag :slow
    test "honours the limit" do
      rows = for i <- 1..10, do: %{id: i}
      assert length(Enum.take(rows, 3)) == 3
      refute Enum.empty?(rows)
    end
  end
"###,
        v,
    );
    let n = 1 + r.below(5);
    for k in 0..n {
        let verb = r.pick(VERBS);
        let k = k.to_string();
        emit(
            o,
            r###"
  test "${verb} #${k} handles errors", %{${noun}: ${noun}} do
    log =
      capture_log(fn ->
        assert {:error, :invalid} = {:error, :invalid}
        assert_raise ArgumentError, ~r/bad ${noun}/, fn -> raise ArgumentError, "bad ${noun}" end
      end)

    assert log == ""
    assert %{name: "${noun} " <> _} = ${noun}
  end
"###,
            &[v, &[("verb", verb), ("k", &k)]].concat(),
        );
    }
    o.push_str("end\n");
}

fn utility(o: &mut String, r: &mut Rng, v: &[(&str, &str)]) {
    emit(
        o,
        r###"defmodule ${mod}.Codec do
  @moduledoc ~S"""
  Encodes ${nouns} into a compact binary frame:

      <<version::8, kind::8, size::32, payload::binary-size(size)>>

  Escapes like \n stay literal in this ~S heredoc.
  """

  @version 1
  @kinds %{${noun}: 1, batch: 2, ping: 3}
  @words ~w(alpha beta gamma delta)a
  @pattern ~r{^(?<area>[a-z_]+)/(?<id>\d+)$}i
  @epoch ~U[2024-01-01 00:00:00Z]
  @launch ~D[2024-03-15]

  @spec encode(atom(), binary()) :: binary()
  def encode(kind, payload) when is_map_key(@kinds, kind) and is_binary(payload) do
    <<@version::8, Map.fetch!(@kinds, kind)::8, byte_size(payload)::32, payload::binary>>
  end

  def decode(<<@version::8, kind::8, size::32, payload::binary-size(size), rest::binary>>) do
    {:ok, {kind, payload}, rest}
  end

  def decode(<<version::8, _::binary>>) when version != @version, do: {:error, {:version, version}}
  def decode(_incomplete), do: {:more, 6}

  def parse_ref(ref) do
    case Regex.named_captures(@pattern, ref) do
      %{"area" => area, "id" => id} -> {String.to_existing_atom(area), String.to_integer(id)}
      nil -> :error
    end
  end

  def label(value) do
    cond do
      is_integer(value) and value in 0..9 -> "digit #{value}"
      is_integer(value) -> "number #{value |> Integer.to_string() |> String.pad_leading(6, "0")}"
      is_atom(value) and value in @words -> "word :#{value}"
      is_binary(value) -> "text #{inspect(String.slice(value, 0..7//1))}"
      true -> "other"
    end
  end

  def greeting(user, opts \\ []) do
    name = Keyword.get(opts, :name, user[:name] || "friend")
    "Hello #{name}, you have #{length(user[:items] || [])} item#{if length(user[:items] || []) == 1, do: "", else: "s"} (#{"since #{Date.to_iso8601(@launch)}"})"
  end

  def checksum(data) do
    for <<byte <- data>>, reduce: 0 do
      acc -> Bitwise.band(acc * 31 + byte, 0xFFFF_FFFF)
    end
  end

  def chars, do: [?a, ?\n, ?\s, ?{, ~c"charlist", ~c'single']

  def numbers do
    [0x1F, 0o17, 0b1010, 1_000_000, 3.14, 1.0e-3, -42, +7]
  end

  def sigils do
    [
      ~s(parens #{1 + 1}),
      ~s[brackets],
      ~s{braces},
      ~s<angles>,
      ~s|pipes|,
      ~s/slashes/,
      ~s"quotes",
      ~s'apostrophes',
      ~S(no #{interpolation}),
      ~w[one two three]s,
      ~r/a+b*/u,
      ~c"""
      charlist heredoc
      """
    ]
  end

  def safe_div(a, b) do
    try do
      {:ok, div(a, b)}
    rescue
      ArithmeticError -> {:error, :zero}
    catch
      :exit, reason -> {:error, {:exit, reason}}
    else
      {:ok, 0} -> {:ok, :nothing}
      other -> other
    end
  end

  def await_${noun}(ref, timeout \\ 5_000) do
    receive do
      {^ref, {:ok, ${noun}}} -> ${noun}
      {^ref, {:error, _} = error} -> error
      {:DOWN, ^ref, :process, _pid, reason} -> {:error, {:down, reason}}
    after
      timeout -> {:error, :timeout}
    end
  end

  def since_epoch(%DateTime{} = at), do: DateTime.diff(at, @epoch, :second)

  def keys(map) when is_map(map), do: map |> Map.keys() |> Enum.sort(&(to_string(&1) <= to_string(&2)))

  def handlers do
    [
      &String.upcase/1,
      &(&1 <> "!"),
      fn
        nil -> :none
        x when is_list(x) -> {:list, length(x)}
        x -> {:value, x}
      end
    ]
  end
"###,
        v,
    );
    if r.chance(50) {
        emit(
            o,
            r###"
  def quoted_atoms, do: [:"with space", :"${noun}-#{1}", :ok?, :done!, :<>, :"Elixir.${area}"]

  def update(%{${noun}: inner} = outer, key, value) do
    %{outer | ${noun}: %{inner | key => value}}
  end
"###,
            v,
        );
    }
    o.push_str("end\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_long_enough() {
        let a = generate_lines(7, 2_000);
        let b = generate_lines(7, 2_000);
        assert_eq!(a, b);
        assert!(a.lines().count() >= 2_000);
        assert_ne!(a, generate_lines(8, 2_000));
        assert!(a.ends_with("end\n\n"));
    }
}
