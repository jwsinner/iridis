# Iridis task runner. `just check` is Tier 0 (tickets.md §3.5).

set windows-shell := ["pwsh", "-NoLogo", "-Command"]

default: check

# Tier 0: everything a PR must pass locally.
check:
    cargo fmt --all --check
    cargo clippy --workspace --all-targets -- -D warnings
    cargo test --workspace
    cargo xtask check-hot
    cargo xtask matrix --check
    cargo deny check

# Run the Iridis desktop app (debug).
run *ARGS:
    cargo run -p ide-ui -- {{ARGS}}

# Tier 3: end-to-end performance scenarios (stub until A-02/A-13).
perf-e2e:
    @echo "perf-e2e: not implemented yet (tickets A-02, A-13)"
