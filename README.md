# Iridis

An Elixir-first development environment (working name). Private alpha in development.

- Specification: [docs/spec/spec.md](docs/spec/spec.md)
- Build tickets: [docs/spec/tickets.md](docs/spec/tickets.md)
- Decision records: [docs/adr/](docs/adr/)
- Progress log: [docs/progress.md](docs/progress.md)

## Building

Requires the Rust toolchain pinned in `rust-toolchain.toml` and [`just`](https://github.com/casey/just).

```sh
just check   # Tier 0: fmt, clippy, tests, guardrails, cargo-deny
just run     # run the desktop app
```
