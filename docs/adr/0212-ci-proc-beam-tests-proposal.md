# 0212 — CI runs ide-proc's real-BEAM tests on Linux and macOS (proposal)

**Status:** proposed (protected path `.github/workflows/ci.yml`; the lead applies it or rejects it)  
**Date:** 2026-12-18 · **Decided by:** implementing agent for the A-07 follow-up, under spec §13.0 · **Tickets:** A-07 · **Related:** ADRs 0210, 0211

## Context
ADRs 0210 and 0211 come with two kinds of test.
- **Stand-ins** (`sh`, `perl`, a copy of `sleep` named `epmd`) in `crates/ide-proc/tests/unix.rs`.
  They run in every `cargo test --workspace`: the `linux` job on pull requests and the
  `cross-os` job on macos-15 after merges and weekly. The crash test
  `ide_crash_leaves_no_owned_process` is one of them, so macOS already covers it, after
  the merge.
- **Real-BEAM tests** in `crates/ide-proc/tests/elixir.rs`
  (`port_program_ignoring_eof_is_stopped_with_its_node`,
  `ide_crash_with_a_beam_leaves_no_owned_process`). They are `#[ignore]`d and gated on
  `IRIDIS_ELIXIR_TESTS=1`. No CI job runs any of `ide-proc`'s Elixir tests, on any OS.
  macOS has no Elixir job at all, because `erlef/setup-beam` supports only Ubuntu and
  Windows.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Linux: one step in the existing `toolchain` job (cell elixir-1.20/otp-29). macOS: a new path-filtered `proc-macos` job with Homebrew Erlang, running the stand-ins and the two real-BEAM tests** | Linux: about 10 s on a job that already has a BEAM. macOS: one hosted job, only when ide-proc changes | Regressions in the `erl_child_setup` handling show up on the pull request on Linux, and on macOS as soon as ide-proc changes | — | Homebrew's Erlang version floats (informational, not a toolchain cell) |
| B. Linux step only | Cheapest | macOS real-BEAM behaviour (kqueue `NOTE_EXIT`, `proc_pidinfo` start times) only ever checked with stand-ins | — | — |
| C. Nothing | — | Real-BEAM checks stay manual | — | — |

## Proposal (exact text)
In the `changes` job: a new output and filter, and the new key in every loop.

```yaml
    outputs:
      # ... existing outputs ...
      proc: ${{ steps.diff.outputs.proc }}
```

```sh
          proc='^(crates/ide-proc/|\.github/workflows/ci\.yml|Cargo\.lock)'
```

- `pull_request`: `for k in toolchain lsp exunit runtime fixtures proc; do`
- `push`: `for k in lsp exunit runtime fixtures proc; do`
- `workflow_dispatch`: `for k in toolchain lsp exunit runtime proc; do`
- weekly (`*)` branch): append `emit proc true`

In the `toolchain` job, after the "Project probe" step:

```yaml
      - name: ide-proc with a real BEAM (port programs, IDE crash; ADRs 0210, 0211)
        if: matrix.cell == 'elixir-1.20/otp-29'
        env:
          IRIDIS_ELIXIR_TESTS: "1"
        run: >-
          cargo test -p ide-proc --test elixir -- --ignored --nocapture --test-threads=1
          port_program_ignoring_eof ide_crash_with_a_beam
```

A new job:

```yaml
  proc-macos:
    needs: changes
    if: needs.changes.outputs.proc == 'true'
    name: ide-proc (macos-15, Homebrew Erlang)
    runs-on: macos-15
    timeout-minutes: 20
    steps:
      - uses: actions/checkout@v4
      - run: brew install erlang
      - uses: dtolnay/rust-toolchain@master
        with:
          toolchain: "1.100.1"
      - uses: Swatinem/rust-cache@v2
        with:
          shared-key: ide-proc-macos
      - name: Owned trees, setsid descendants, IDE crash (stand-ins)
        run: cargo test -p ide-proc --test unix -- --nocapture
      - name: The same with a real BEAM
        env:
          IRIDIS_ELIXIR_TESTS: "1"
        run: >-
          cargo test -p ide-proc --test elixir -- --ignored --nocapture --test-threads=1
          port_program_ignoring_eof ide_crash_with_a_beam
```

## Decision (proposed)
A.

## Reasoning
1. **Performance.** The tests are cheap: about 1 s for each crash test, and 3 s for the
   forced stop of a stubborn port. Hosted macOS minutes cost the most, so the macOS job runs
   only when ide-proc, the workflow or the lockfile change.
2. **Developer experience.** The setsid and crash behaviour on macOS is the part this lane
   could only compile-check. A pull-request-time macOS run is the cheapest way to find out
   if the kqueue path or the `__mod_init_func` constructor misbehaves.
3. **UI polish.** None.

## How to overrule
Apply only the Linux step (B), or neither (C). The tests run locally with the commands in
`crates/ide-proc/tests/elixir.rs`.
