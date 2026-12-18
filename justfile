# Iridis task runner. `just check` is Tier 0 (tickets.md §3.5).

set windows-shell := ["pwsh", "-NoLogo", "-Command"]

default: check

# Tier 0: everything a PR must pass locally.
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    cargo test -p ide-perf --features trace
    cargo xtask check-hot
    cargo xtask matrix --check
    cargo deny check
    cargo xtask perf check-budgets
    cargo xtask perf check-waivers
    cargo xtask check-macos

# Run the Iridis desktop app (debug).
run *ARGS:
    cargo run -p ide-ui -- {{ARGS}}

# Instruction counts for benches/instr_*.rs, head vs base (Tier 0 locally; perf/README.md).
bench-instr *ARGS:
    cargo xtask bench instr {{ARGS}}

# Wall-clock micro-benchmarks, head vs base (authoritative only on the perf runner).
bench-wall *ARGS:
    cargo xtask bench wall {{ARGS}}

# Tier 3: end-to-end scenarios (perf/e2e.toml) -> perf/results/<os>/ (perf/README.md).
perf-e2e *ARGS:
    cargo xtask perf-e2e {{ARGS}}
