# 0004 — Gate A decision record

**Status:** accepted: Gate A passed with tracked gaps; Phase B tickets are `ready`  
**Date:** 2026-12-18 · **Decided by:** lead agent (Claude) under spec §13.0 (A-14 was a founder decision; §13.0 delegates it) · **Tickets:** A-01–A-14

## Context
A-14 records the Phase A results per OS and the decisions Phase A was meant to settle, then
moves the Phase B tickets from `blocked` to `ready`. It also answers tickets.md §9, which was
addressed to the founder.

## Results per ticket and OS

"CI" means a hosted GitHub Actions runner; "local" means the Linux development machine.
Linux GUI numbers come from Xvfb with software rendering and aren't representative of a GPU.

| Ticket | Linux | Windows | macOS | Evidence |
|---|---|---|---|---|
| A-01 repo, CI, guardrails | ✅ | ✅ CI build+test | ✅ CI build+test | ADRs 0005, 0006 |
| A-02 perf harness | ✅ | ✅ compiles | ✅ compiles | ADRs 0040–0042 |
| A-03 comparator baselines | ❌ not started | ❌ | ❌ | see Gaps |
| A-04 GPUI spike shell | ✅ all 9 features (Xvfb) | ✅ release build, package, launch markers on CI | ⚠️ not built | ADRs 0003, 0030–0034 |
| A-05 Tauri fallback | not run (no P0 failure in A-04) | | | |
| A-07 process supervision, PTY | ✅ incl. real epmd + iex BREAK | ✅ CI tests | ✅ CI tests | ADR 0011 |
| A-08 toolchain, window | ✅ 4 cells + out-of-window | ✅ `.bat` resolution on CI | ⚠️ compile only | ADRs 0050, 0051 |
| A-09 Expert + LSP | ✅ 4 cells | ✅ CI (download over SChannel, tests) | ⚠️ compile only | ADRs 0080–0082 |
| A-10 structural index | ✅ `index.reparse` p95 0.74 ms (≤ 2) | ✅ CI tests | ✅ CI tests | ADRs 0008–0010 |
| A-10b cold scanner | ✅ `index.cold` 2.8× floor (≤ 3×) | ✅ CI tests | ✅ CI tests | ADRs 0070–0072 |
| A-11a framed channel | ✅ 1–3.9× floor, 0 allocs | ✅ CI tests | ✅ CI tests | ADRs 0060–0063 |
| A-11 ExUnit formatter | ✅ 4 cells | ✅ CI (1 cell) | ⚠️ not run | ADRs 0090–0094 |
| A-12 runtime helper | ✅ 4 cells | ✅ CI (1 cell; node list not run) | ⚠️ not run; firewall unverified | ADRs 0100–0106 |
| A-13 time-to-work | ✅ s1 207 ms (2.44× floor), `launch.cold` 86 ms | ✅ CI: `launch.cold` 189 ms, s1 369 ms (1.5× floor) | ⚠️ not run | ADRs 0110–0112 |

## Decisions Phase A had to settle

| Decision | Outcome | Record |
|---|---|---|
| Frontend (A-06) | **GPUI + gpui-kit, confirmed.** No P0 item failed; measured launch and s1 are inside budget on the Windows runner. ADR 0003 moves from provisional to accepted, with the unmeasured items below as tracked risks. | 0003 |
| Supported cells | Elixir 1.20 on OTP 29/28, Elixir 1.19 on OTP 28/27; Hex 2.8.0 | 0050 |
| Expert pin | v0.2.6 | 0050 |
| Payload encoding (helper and formatter) | Erlang external term format | 0090, 0100 |
| Code loading into project VMs | `ERL_AFLAGS` with a boot hook / preload, because Mix's code-path pruning defeats `ELIXIR_ERL_OPTIONS -pa` | 0092, 0105 |
| Cold scanner (T7) | Purpose-built scanner for the cold workspace index; tree-sitter for open buffers | 0070–0072 |
| Rust toolchain | 1.100.1 | 0020 |

## Answers to tickets.md §9

Each is a lead decision the founder can overrule.

1. **Comparators (T4):** keep VS Code + Expert, Zed + Expert, IntelliJ IDEA + its Elixir
   plugin. They cover the three editor architectures a user would compare Iridis with
   (Electron, native Rust, JVM). No additions: more comparators cost measurement time without
   changing which budget is binding.
2. **Reference machines:** the Linux development machine is the Linux reference (recorded in
   `perf/machines.md`). The macOS and Windows machines' hardware can only come from the
   founder; until then the hosted runners stand in, labelled as such. Neither is proposed as
   an always-on runner: that needs the founder's hardware and is not urgent.
3. **Cold launch target:** ≤ 500 ms to an interactive window stays a **hard** target. It is
   achievable with margin (86 ms Linux, 189 ms on a 2-vCPU Windows runner), so making it a
   goal would only loosen a budget we already meet.
4. **Stale tests on save (T6): promoted into the alpha** as opt-in P0 **TE-05**. Save →
   feedback is a headline metric (tickets §3.2) and `mix test --stale` is the cheapest way to
   cut `s2f.test`; the A-11 runner (`RunRequest::new(cwd, args)`) already passes arbitrary `mix test` arguments, so `--stale` needs no new plumbing. Ticket D-04 carries it.
5. **Frontend:** confirmed (above).
6. **Licensing direction:** unchanged: decided before the repository becomes public or the
   first outside tester receives source. Nothing in Phase B depends on it, and §2's guardrails
   keep every option open. Deciding now would be deciding without information.
7. **Contributor policy:** unchanged: decided before the first outside contribution; none is
   expected during Phase B.

## Gaps carried forward (tracked, not blocking Phase B)

| Gap | Why it doesn't block | Where it's handled |
|---|---|---|
| A-03 comparator baselines not measured | `ttw.*`/`s2f.*` budgets stay unset; absolute budgets (`launch.cold`, `edit.*`, `index.*`) are set | Run before the C milestone exits; needs real GPUs, so the founder's machines (Tier 3) |
| `edit.input` external measurement, `mem.idle` on a real GPU, 50k/200k-line files | B-02 measures `edit.input`/`edit.open` internally; GUI RSS 196 MiB (debug, software) vs 150 MiB budget needs a release build on a GPU | B-02, then a Tier 3 run |
| IME (CJK, dead keys), screen readers, Wayland, fractional scaling | P0 (UX-03) but needs real desktops | Founder machines; a C-milestone exit criterion |
| macOS: no GUI build or Elixir-dependent runs yet | Core crates build and test on macOS CI | Add macOS to the demo workflow and to the exunit/runtime jobs (one cell) |
| Linux priority restore needs RLIMIT_NICE | Only affects C-05's Expert deprioritization on Linux | C-05 |
| Unix owned trees survive an IDE crash | Windows Job Objects already handle it | A follow-up to A-07, before F. *Closed by [ADR 0211](0211-unix-crash-cleanup-reaper.md) (reaper process); `setsid` descendants by [ADR 0210](0210-unix-owned-trees-include-setsid-descendants.md)* |

## Consequences
- tickets.md: Phase B tickets move to `ready`; T6 is adopted (TE-05 via D-04).
- ADR 0003 status: accepted (confirmed by this record).
- The spec 0.5 edits listed in tickets.md §8 are now due; they include the two loading
  deviations (§8.7, §8.8.1) recorded during Phase A.

## How to overrule
Each §9 answer can be overruled independently. Overruling the frontend confirmation means
running A-05 and revisiting ADR 0003; the core crates are unaffected (T9).
