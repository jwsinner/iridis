# ide-toolchain

The toolchain doctor and installer for Iridis (ticket C-14): finds Elixir and Erlang/OTP,
explains what was found, installs a prebuilt, checksum-verified pair per user when asked,
and makes resolution use it for every process the IDE starts. UI-independent; every
process goes through `ide_proc::Supervisor` (ADR 0011). Not a hot crate.

| Module | What | Decisions |
|---|---|---|
| `platform` | OS, arch, glibc → which prebuilt builds load here; unsupported cases with the way out | ADR 0381 |
| `catalog` | Download URLs per platform, 27 pinned SHA-256 digests, the publishers' version and checksum lists | ADR 0381 |
| `request` | What the project asks for: `.tool-versions`, `mise.toml`, `.elixir-version` (files only) | ADR 0383 |
| `compat` | Elixir ↔ OTP compatibility table, Expert support | ADR 0383 |
| `select` | Which pair to install for a request | ADR 0383 |
| `net` | `Fetcher` trait, `HttpFetcher` (ureq, as ADR 0081), `FakeFetcher` for tests | ADR 0380 |
| `extract` | tar.gz and zip extraction with path checks (no `..`, no absolute paths, symlinks stay inside) | ADR 0382 |
| `layout` | The official installer's layout (`~/.elixir-install/installs/{otp,elixir}/…`), install markers | ADR 0382 |
| `install` | Plan, then run: lock, download + verify, extract, configure, commit by rename, check, Hex; rollback on any failure or cancel | ADR 0382, 0387 |
| `resolve` | ADR 0051 resolution with a fallback to a pair in the install directory | ADR 0385 |
| `doctor` | The doctor's model: health, rows, mismatches, Expert, actions; copyable text | ADR 0384 |
| `profile` | "Add to my shell profile": exact lines, marked block, backup, remove; Windows user `Path` | ADR 0386 |

**Rules.** Nothing is downloaded or installed without the user's click (the GUI shows the
plan first). An untrusted project's version files only change which pair is suggested
(G9); detection for an untrusted project spawns nothing. Installing never edits a shell
file; `profile` does, only on its own click. A failed or cancelled install leaves nothing
behind.

## Using it

```rust,no_run
use ide_mix::{HostEnv, toolchain::Request};
use ide_toolchain::{doctor, install, net::HttpFetcher, platform, Cancel, Installer, Layout, Requested};

let sup = ide_proc::Supervisor::new();
let env = HostEnv::current();
let layout = Layout::from_env(&env).expect("a home directory");
let project = std::path::Path::new("/home/me/sample_bank");

// Detect (files only for an untrusted project; ~0.4 ms).
let tc = ide_toolchain::resolve::resolve(&sup, &Request::untrusted(project), Some(&layout));
let requested = Requested::discover(Some(project), &env);
let platform = platform::current();
let report = doctor::report(&doctor::Input {
    toolchain: &tc,
    installs: &layout.discover(),
    layout: Some(&layout),
    requested: &requested,
    platform: &platform,
});

// After the user clicked Install and confirmed the plan:
if let Some(doctor::Action::Install { selection, .. }) = report.actions.first() {
    let p = platform.as_ref().expect("supported platform");
    let plan = install::plan(selection, p, &layout, &layout.discover());
    let fetcher = HttpFetcher::new();
    let outcome = Installer {
        fetcher: &fetcher,
        sup: &sup,
        platform: p,
        cancel: Cancel::new(),
        check: true,
        timeout: std::time::Duration::from_secs(300),
        hex: true,
        env: env.clone(),
    }
    .run(&plan, &mut |progress| println!("{progress:?}"))?;
    println!("installed: {:?}", outcome.installed);
}
# Ok::<(), ide_toolchain::InstallError>(())
```

`IRIDIS_TOOLCHAIN_ROOT` replaces `~/.elixir-install` (tests, perf runs).

## Tests

- `cargo test -p ide-toolchain`: version files, selection, compatibility, catalog parsing
  and pins, extraction safety, the whole install with a fake downloader and a fake OTP
  tree (success, checksum mismatch, cancel, failed check after commit, reuse of an
  official install, missing checksum, busy lock, leftovers), resolution fallback, doctor,
  shell profile edits.
- `IRIDIS_NET_TESTS=1 cargo test -p ide-toolchain --test net -- --nocapture`: every pin
  against the publishers' lists, and a clean-account install on Linux into a scratch HOME
  with a bare `PATH`, then `mix test` on `fixtures/library` through the trusted fallback.
  `IRIDIS_NET_TESTS_KEEP=<dir>` keeps the scratch HOME.
- `cargo run --release -p ide-toolchain --example detect -- <project>`: detection cost.
