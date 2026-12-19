#!/bin/bash
# DBG-01: interleaved overhead rounds. usage: overhead.sh <rounds> <out.tsv>
# Needs the bench module in $EBIN_BENCH and iridis_dbg in $EBIN_AGENT.
set -e
cd "$(dirname "$0")"
for r in $(seq 1 "$1"); do
  elixir -pa "$EBIN_BENCH" -pa "$EBIN_AGENT" run.exs plain
  elixir --erl "+D" -pa "$EBIN_BENCH" -pa "$EBIN_AGENT" run.exs plain
  elixir --erl "+D" -pa "$EBIN_BENCH" -pa "$EBIN_AGENT" run.exs dbg
  elixir --erl "+D" -pa "$EBIN_BENCH" -pa "$EBIN_AGENT" run.exs dbgstack
  elixir --erl "+D" -pa "$EBIN_BENCH" -pa "$EBIN_AGENT" run.exs filtered
done | tee "$2"
