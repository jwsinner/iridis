# ide-term

The terminal core behind Iridis's TERMINAL tab, IEx sessions and run configurations
(ticket C-06; ADRs 0410–0415). No GPUI: the window's view is `ide-ui/src/terminal`.

| Module | What it does |
|---|---|
| `emu` | `Emu`: an `alacritty_terminal` 0.26 screen (Apache-2.0; ADR 0410). Feeds bytes, collects replies (DSR, DA, OSC colour and size queries), title, clipboard (OSC 52 copy only), bell; resize with reflow; scrollback bounded (10,000 lines by default) with a count of dropped lines; selection; `snapshot` into a reused `Frame` that rebuilds only damaged rows and swaps a row only when its hash changed |
| `session` | `Session`: reader and writer threads on a PTY's two ends (ide-proc owns the PTY). Feeds in 16 KiB slices under a fair lock, wakes the view after each chunk, calls an optional tap (boot detection, the runtime's helper line) |
| `keys` | xterm key encoding (modified cursor and tilde keys, application cursor mode), paste (bracketed; C0 controls stripped otherwise), SGR/X10 mouse reports, wheel as arrow keys on the alternate screen, focus reports |
| `shell` | The user's shell (`$SHELL`, passwd, `/bin/sh`; login on macOS; pwsh, powershell, `%ComSpec%` on Windows) and the terminal environment (`TERM`, `COLORTERM`, `TERM_PROGRAM`); ADR 0411 |
| `links` | `path:line[:col]` stack-frame links (with the `(app vsn)` prefix) found in a row, resolved against the project, umbrella apps, deps and the toolchain's sources, classified workspace / dependency / toolchain / other; ADR 0413 |

Hot-path rules: the crate follows `perf/hot-clippy.toml` (its `clippy.toml` is a copy);
listing it in `perf/hot-crates.toml` is proposed in ADR 0416.

## Tests

```sh
cargo test -p ide-term                     # unit + 18 conformance tests on captured sequences
IRIDIS_ELIXIR_TESTS=1 cargo test -p ide-term --test g4 -- --ignored   # G4: IEx run config in a PTY
cargo run --release -p ide-term --example throughput        # alacritty vs vt100, MB/s
cargo run -p ide-term --example capture -- out.bin 24 80 'w800;s:q!\r;w300' -- vim   # record a program
```

`tests/captures/*.bin` were recorded at 24×80 from vim, htop, less and IEx with the
`capture` example (the emulator answers the programs' queries while recording).
