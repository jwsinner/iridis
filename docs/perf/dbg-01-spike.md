# DBG-01 — Debugger spike: measurements

Ticket DBG-01, ADRs 0490–0495. Prototype: `spikes/dbg-01/` (Erlang agent `agent/iridis_dbg.erl`,
client `client/dbgctl.erl`, benches `bench/`, OTP 28 crash reproducer `repro/`).

**Machine:** the Linux development machine (16 hardware threads), shared with other agents.
Each table gives the load average during its runs. Medians are over repeated runs, as stated
for each table. **Toolchains:** OTP 29.2 with Elixir 1.20.5, OTP 28.5.0.10 with Elixir 1.20.5
(`~/.local/iridis-toolchains`). The agent's beams are compiled with OTP 28's `erlc`.

## How the prototype runs

```sh
S=<scratch>; erlc -o $S/ebin spikes/dbg-01/agent/*.erl
# a copy of fixtures/phoenix with deps fetched; the esbuild/tailwind watchers are emptied
# in the copy's config/dev.exs, because they would download binaries
cd <copy> && PORT=4791 IRIDIS_DBG_PORT=4792 \
  ERL_AFLAGS="+D -pa $S/ebin -s iridis_dbg start" mix phx.server &
escript spikes/dbg-01/client/dbgctl.erl scenario 4792 4791 50
```

The agent is loaded the same way as the E-phase helper (ADR 0105: `ERL_AFLAGS -pa/-s`). It
registers as the node's `erl_debugger` and listens on 127.0.0.1. The client is a separate OS
process standing in for the IDE. Frames are `{packet,4}` + ETF. The scenario does the
following:

1. Sets a breakpoint at `ShopWeb.ProductController` line 7 (`index/2`). The module is
   instrumented on demand: recompiled from its own debug_info chunk with `beam_debug_info`
   and hot-loaded.
2. `GET /api/products`. The request process stops; the stack and Elixir-named variables are
   printed.
3. While that process is paused, 20 concurrent `GET /products/1` requests are served (all
   200), and the paused process's mailbox and its blocked callers are read.
4. Step into (lands in `Shop.Catalog.list_products/0`, which is instrumented on the way),
   step out (back in `index/2` at line 9), step over (line 10), continue (the request returns
   200).
5. N measured rounds of request → stop → step over → continue.
6. A process-scoped breakpoint whose scope is a pid that never runs the action: every
   request hits the line and is resumed by the filter.
7. Cross-process: a breakpoint at `Shop.Catalog` line 33, scoped to the catalog `Agent`'s
   pid, inside the one-line capture `&Map.get(&1, id)` that `Agent.get/2` runs in the Agent's
   own process. The Agent stops there. Requests that need the catalog block on it, and the
   agent lists them as callers waiting in `gen:do_call`. The paused Agent's mailbox shows
   their `$gen_call` messages. An unrelated `GET /products/new` is still served. After
   continue, all of them return 200.

Excerpt of one run (`dbgctl` output; dependency frames trimmed):

```text
== break Elixir.ShopWeb.ProductController:7
   instrumented on demand: #{beam_bytes => 7240,chunk_us => 1586,compile_us => 9098,load_us => 620,recompiled => true}
== GET /api/products (hits the breakpoint)
   stopped <0.633.0> at line 7 (breakpoint); hit->event sent 6.694 ms, hit->client 6.754 ms
   #ShopWeb.ProductController.index/2  product_controller.ex:7
       _params = %{}
       conn = %Plug.Conn{adapter: {Bandit.Adapter, :...}, ..., path_info: ["api", "products"], ...}
   #ShopWeb.ProductController.action/2  product_controller.ex:1
       conn_before = %Plug.Conn{...}
   #ShopWeb.ProductController.phoenix_controller_pipeline/2  product_controller.ex:1
       action = :index
   #Phoenix.Router.__call__/5  router.ex:428  ... 13 more dependency frames
== while <0.633.0> is paused: 20 concurrent GET /products/1 (show, no breakpoint)
   statuses [200], latency median 27.5 ms max 27.6 ms
== step into (line 7 calls Shop.Catalog.list_products/0)
   stopped in {'Elixir.Shop.Catalog',list_products,0} line 28 (step) after 7.220 ms
== step out
   stopped in {'Elixir.ShopWeb.ProductController',index,2} line 9 after 1.091 ms
       products = [%Shop.Catalog.Product{id: 1, name: "Keyboard", ...}, ...]
== step over
   stopped at line 10 after 0.851 ms
== cross-process: break Shop.Catalog:33 scoped to the Agent <0.283.0>
   stopped <0.283.0> in {'Elixir.Shop.Catalog','-get_product!/1-fun-0-',2} line 33
       id = 1
   unrelated GET /products/new while the Agent is paused: 200
   callers blocked in a call to the paused Agent (5 s default timeout): [<0.645.0>,<0.646.0>,<0.653.0>,<0.655.0>]
   paused Agent's mailbox: 3 messages, first: {'$gen_call',{<0.653.0>,[alias|#Ref<...>]},{get,#Fun<Elixir.Shop.Catalog.1.92586012>}}
```

## Break, step and continue latency (Phoenix fixture, OTP 29.2)

Three runs of the scenario with 50 measured rounds each, at load average 11–13. Times are
`os:system_time(nanosecond)` in the VM and in the client. Both run on the same host, so the
clocks agree.

| Interval | run 1 p50 / p95 | run 2 p50 / p95 | run 3 p50 / p95 |
|---|---|---|---|
| Hit → stop event sent (agent: suspend, stack frames, Elixir variables, `inspect` previews) | 0.131 / 0.180 ms | 0.132 / 0.193 ms | 0.146 / 0.206 ms |
| **Hit → stop event received by the client process** | **0.202 / 0.309 ms** | **0.215 / 0.307 ms** | **0.230 / 0.393 ms** |
| **Step over command → next stop received** (runs `Catalog.list_products/0`) | **0.870 / 0.967 ms** | **0.854 / 1.565 ms** | **0.927 / 2.085 ms** |
| Continue command → reply | 0.039 / 0.085 ms | 0.042 / 0.119 ms | 0.049 / 0.192 ms |

One-off steps in the same runs:

| Step | Times |
|---|---|
| First stop in a freshly started VM (cold: disassembly for the debug table, 17 frames' `.beam` source lookups) | 6.5–8.1 ms. ADR 0492 moves this work to the moment the breakpoint is set. |
| Step into `Shop.Catalog.list_products/0`, instrumenting `Shop.Catalog` on the way | 7.0–7.8 ms |
| Step out | 0.95–1.09 ms |

## Overhead with no breakpoints

### CPU-bound microbenchmark (`spikes/dbg-01/bench`)

`bench/overhead.sh`: each variant runs in its own VM, and the variants are interleaved over 7
rounds (OTP 29.2) at load average 1.2–3.7. The table gives the median in µs of 15 timed runs
after 3 warm-ups, then the median over rounds. "dbg" means the module was recompiled by the
agent with `beam_debug_info`. "dbg+stack" adds `beam_debug_stack`, which keeps dead
variables readable. The JIT stays on under `+D` (`emu_flavor` = `jit`).

| Workload | plain | plain, `+D` | dbg, `+D` | dbg+stack, `+D` |
|---|---|---|---|---|
| `fib(27)` (calls) | 1,524 | 1,520 (−0.3%) | 1,828 (+20%) | 1,936 (+27%) |
| `orders(200_000)` (maps, comprehension, pipeline, fns) | 41,804 | 42,370 (+1.4%) | 44,109 (+5.5%) | 45,856 (+9.7%) |
| `text(20_000)` (binaries, interpolation) | 8,292 | 8,222 (−0.8%) | 8,003 (−3.5%) | 8,208 (−1.0%) |
| `hot(1_000_000)` (tail-recursive loop) | 2,312 | 2,295 (−0.7%) | 2,301 (−0.5%) | 11,621 (**+403%**) |

- **`+D` alone costs nothing measurable:** all four workloads are within ±1.4%, which is
  noise.
- **`beam_debug_info` costs 0–20%** in the module that has it.
- **`beam_debug_stack` turns tight tail-recursive loops into frame-allocating code (5×).**
  It is applied only to modules that hold a breakpoint (ADR 0492).

**A breakpoint filtered by process scope** costs 0.77 µs per hit: 20,000 hits take
15,668 µs, against 232 µs for the same loop with no breakpoint. Each hit is a message to the
agent plus `Resume()`. All 240,000 hits were counted as filtered.

### Phoenix requests

`bench/httpload.erl`: 8 keep-alive connections for 10 s against `GET /api/products`. The
server runs in dev mode with the code reloader. Each round restarts the server and runs the
four configurations in order. 3 rounds, load average 1.6–11.

| Configuration | req/s per round | median req/s | p50 latency (median) | p99 latency (median) |
|---|---|---|---|---|
| A: no `+D` | 1,435.6 / 1,141.7 / 1,543.7 | 1,435.6 | 5.29 ms | 8.71 ms |
| B: `+D` + agent loaded and registered | 1,454.4 / 1,054.3 / 1,546.3 | 1,454.4 | 5.28 ms | 8.17 ms |
| C: B + all 14 project modules instrumented (no breakpoints) | 1,424.6 / 1,103.1 / 1,531.0 | 1,424.6 | 5.34 ms | 9.10 ms |
| D: C + a process-filtered breakpoint on the action's first line (hit and resumed every request) | 1,503.5 / 1,331.7 / 1,550.6 | 1,503.5 | 5.22 ms | 6.93 ms |

All four configurations are within the noise of this loaded machine, and D ran last in each
round. At request level, `+D`, debug-compiled project code and a filtered breakpoint on the
request path cost nothing measurable. One request takes about 5 ms; a filtered hit adds
about 1 µs.

## Instrumenting on demand and restoring

The modules of each application are instrumented in the running Phoenix VM (OTP 29.2) by the
agent's `instrument_app`. Times cover reading the chunk, compiling and loading, per module.
Load average 2.5–3.7.

| Application | Modules | Median | p95 | Max (module) | Total |
|---|---|---|---|---|---|
| shop (project) | 14 | 5.8 ms | 29.4 ms | 38.9 ms (`ShopWeb.CoreComponents`) | 155 ms |
| phoenix | 93 | 10.5 ms | 91 ms | 205 ms (`Phoenix.Controller`) | 2.39 s |
| phoenix_live_view | 79 | 9.6 ms | 291 ms | 366 ms (`Phoenix.LiveView.Channel`) | 4.09 s |
| plug (includes the Erlang-source `plug_multipart`) | 63 | 4.5 ms | 48.9 ms | 302 ms (`Plug.Debugger`) | 1.07 s |
| bandit | 77 | 4.0 ms | 64.3 ms | 111 ms | 1.07 s |
| ecto | 104 | 6.2 ms | 135 ms | 508 ms (`Ecto.Query.Planner`) | 3.29 s |
| jason | 28 | 3.1 ms | 604 ms | 1,164 ms (`Jason.Decoder`) | 1.93 s |

- **Restoring a module from its `.beam`** (no breakpoint left) takes a median of 2.1–2.5 ms
  per module.
- **One restore was refused:** `Bandit.Clock`, whose process still ran the previous version
  of the module. The agent never purges code that a process is still running; see ADR 0492.
- **One instrumented module:** `ShopWeb.ProductController` took 0.7–1.6 ms to read the
  chunk, 9–13 ms to compile and 0.5–0.6 ms to load, and its beam is 7.2 KB.

## Compile time and size of a project-wide debug build (for comparison)

This uses `ERL_COMPILER_OPTIONS="[beam_debug_info,beam_debug_stack,{parse_transform,iridis_dbg_pt}]"`.
Without a parse transform, Elixir compiles through `v3_core` and skips the pass that inserts
the debug lines (ADR 0490).

| Build | Normal | Debug | Load |
|---|---|---|---|
| `mix compile --force`, project (13 files), 5 interleaved rounds | 0.668–0.687 s (median 0.675) | 0.629–0.641 s (median 0.634, −6%) | 4.8–5.3 |
| `mix deps.compile --force`, 2 rounds | 44.6 s, 22.0 s | 29.7 s, 18.7 s | 26–28 (noisy) |
| Size, project ebin | 264 KB | 288 KB (+9%) | — |
| Size, deps `lib/` | 12 MB | 15 MB (+25%) | — |

Debug builds compile no slower, because the optimisation passes are off. On-demand
instrumentation is still preferred (ADR 0492): a build-wide debug build costs 0–27% at
runtime in every module, and up to 5× in loops.

## What all-stop would cost (`edb`'s model)

`edb` suspends every process on the node, except an exclusion list, at every stop and step.
The same suspend and resume of all processes, measured on OTP 29.2:

| Processes | Suspend all | Resume all |
|---|---|---|
| 542 | 0.88 ms | 1.12 ms |
| 10,042 | 10.8 ms | 18.7 ms |

That adds about 2–30 ms to every stop and every step. It also stops the rest of the
application, which the non-stop acceptance forbids.

## OTP 28.5.0.10: loading `beam_debug_info` Elixir code aborts the emulator

Under `+D` on OTP 28.5.0.10, loading some Elixir modules compiled with `beam_debug_info`
aborts the VM:

```text
beam/beam_file.c:1496:beamfile_get_literal(): Internal error: illegal literal index
```

- **Compile route does not matter:** it happens with the compiler's standard route and with
  the agent's route alike.
- **Reproducer:** `spikes/dbg-01/repro/otp28_literal_crash.ex`, a `fn` with string
  interpolation and concatenation inside `Enum.reduce/3`.
- **Where it does not happen:** without `+D`, the same bytes load and run. On OTP 29.2 under
  `+D` they load and run as well. A hand-written Erlang equivalent loads on both.
- **Upstream:** not checked; the reproducer is ready to send.
- **What else differs in OTP 28:**
  - `code:get_debug_info/1` returns `{Line, {FrameSize, Vars}}` (no `calls`), against 29's
    map `#{frame_size, vars, calls}`.
  - The `DbgB` chunk layout changed.
  - The `erl_debugger` module itself is identical in 28.5.0.10 and 29.2.
