# 0081 — Expert provisioning: ureq on each OS's TLS stack, verified per-version cache

**Status:** accepted  
**Date:** 2026-12-18 · **Decided by:** implementing agent for A-09, under spec §13.0 (lead agent reviews) · **Tickets:** A-09 (used by C-01, C-08, F-02)

## Context
Spec §8.3: download the pinned Expert release on first trusted open, only with explicit
consent; verify its checksum; cache it per version; let users point to their own binary;
offline use needs a cached or user-provided binary. Tickets §2: Expert is downloaded at
runtime, never bundled; every dependency must be on the license allowlist. ADR 0050 pinned
v0.2.6 with per-platform SHA-256 in `capabilities/matrix.toml`, mirrored by
`ide_mix::window::EXPERT` with a drift test. Choices: where the crate reads the pin, the HTTP
client, the TLS backend per OS, the cache layout and when to re-verify.

## Research
- **Assets**: one self-contained Burrito binary per platform, 45–60 MB
  (`expert_linux_amd64` is 50 826 200 bytes), served from GitHub release URLs that redirect
  to a CDN. Download measured here: 1.5 s.
- **ureq 3.6** (MIT/Apache-2.0): blocking, small; features `rustls-no-provider`,
  `native-tls-no-default`, `platform-verifier`; per-read idle timeout; follows redirects;
  honors `HTTPS_PROXY`/`NO_PROXY`. Its default `rustls` feature pulls **aws-lc-rs** (needs
  cmake, and NASM on Windows) and **webpki-roots** (CDLA-Permissive-2.0, not on the allowlist).
- **reqwest 0.12** is already linked by the GUI (gpui-kit-assets), but async: blocking mode
  starts a tokio runtime per client and adds hyper/tokio to `ide-lsp`'s own build and tests.
- **ring 0.17** (Apache-2.0/ISC) compiles C and assembly with `cc`: fine on every native
  build (the GUI already links it on all OSes), but from this Linux host
  `cargo check --target x86_64-pc-windows-msvc` fails (`lib.exe` missing) and
  `--target aarch64-apple-darwin` fails (no macOS SDK headers). With `cargo xwin` the Windows
  check works.
- **native-tls** on Windows is SChannel (`schannel`, MIT) and on macOS Security.framework
  (`security-framework`, MIT/Apache-2.0): bindings only, no C compile, OS certificate store
  and enterprise roots.
- **rustls-platform-verifier 0.7** on Linux is rustls-native-certs + webpki; it also depends
  on `webpki-root-certs` (CDLA) for wasm32, which `cargo deny` (all targets) rejects.
  `rustls-native-certs 0.8` (Apache-2.0/ISC/MIT) gives the same trust store directly.
- **rustls 0.23.48** deprecates `crypto::ring::default_provider` (no post-quantum key
  exchange). Integrity of the download comes from the pinned SHA-256, not TLS.
- **sha2 0.11** (MIT/Apache-2.0): ~1 GB/s with SHA-NI; hashing while streaming costs nothing
  extra. Re-hashing a 50 MB cached binary on every start would cost ~50–150 ms.
- Expert itself extracts its runtime on first run (Burrito, ~141 MB under
  `~/.local/share/.burrito` on Linux) and builds its engine per Elixir/ERTS pair under
  `:filename.basedir(:user_cache, "expert")` (~29 MB each). Those are Expert's caches, not
  ours.

## Alternatives

### D1. Where `ide-lsp` reads the pin

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `ide_mix::EXPERT` (the runtime copy of matrix.toml, guarded by ide-mix's drift test)** | Constants, zero cost | One source of truth (matrix.toml) and one runtime copy, already tested | — | — |
| B. `include_str!` matrix.toml + parse in `ide-lsp` | TOML parse at first use | A second parser of the same table | — | Two runtime copies of the pin |

### D2. HTTP client and TLS

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. ureq; native-tls on Windows/macOS; rustls + ring + OS roots on Linux** | Network-bound; small code | Cross-checks from Linux work without C toolchains; no runtime; OS trust stores everywhere | Works behind corporate TLS-inspecting proxies (OS roots) | Two TLS paths (the SChannel path is exercised by the `expert-windows` CI job's real download; the macOS Security.framework path only by cross-checks and users) |
| B. ureq + rustls + ring everywhere | Same | One TLS path; cross-checks need `cargo xwin` and fail for macOS | Same if OS roots are loaded | ring's C build on every target |
| C. reqwest blocking | Runtime thread per client | Heavier `ide-lsp` builds/tests | Same | Pulls tokio/hyper into a sync core crate |
| D. Spawn the system `curl` through ide-proc | Same | No TLS crates at all; but depends on curl being installed (minimal Linux images lack it) and on parsing its output | Progress from file size polling | An external tool as a hard requirement |

### D3. Cache layout and verification

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. `<OS cache>/iridis/expert/<version>/<asset>`; stream into `.<asset>.<pid>.part` while hashing; fsync; rename only if the digest matches; a present final file is verified by construction** | Startup is one `stat`; hash computed during the download | Versions side by side; a pin change downloads the new one, old ones stay usable for rollback | — | A user who edits the cached file bypasses the check (they can already run anything as themselves); `verify_file` re-hashes for the doctor |
| B. Re-hash on every start | +50–150 ms per start | — | — | — |
| C. Store in the app's data dir next to settings | — | Not a cache: survives cache cleanup, never reclaimed | — | — |

## Decision
D1 A, D2 A, D3 A.

- `provision::locate` (no network, one `stat` per candidate): user binary (a setting; must
  exist, used as is, no checksum since it is not the pinned release) → cached pinned binary
  → none. `provision::provision` additionally downloads, **only** with
  `DownloadConsent::Given`; without consent it returns `ConsentRequired { version, url }`.
  Offline with nothing cached is `Network { url, message }`; every error's `Display` names
  the way out (consent, own binary, retry).
- Default cache root: `$XDG_CACHE_HOME` or `~/.cache` on Linux, `~/Library/Caches` on
  macOS, `%LOCALAPPDATA%` on Windows, then `iridis/expert`.
- Timeouts: resolve 15 s, connect 20 s, first response byte 30 s, idle read 60 s; no total
  limit (slow links finish). Body limit 512 MB. Progress callback per 256 KB chunk; it can
  cancel.
- Two installers racing (two IDE windows): the rename of the loser fails only if Windows
  holds the running file; then the winner's (verified) file is used.

## Reasoning
Performance: startup costs one `stat`; verification happens during the download, never
again. Developer experience: no C toolchain or runtime for `ide-lsp`'s own builds; cross-OS
`cargo check` works from the Linux machine; one source of truth for the pin. UI polish: the
consent prompt can name the version and URL; enterprise users get OS roots on every OS. The
ring deprecation (no post-quantum key exchange) is accepted: the payload's integrity is the
SHA-256 pin, and a recorded-traffic attack on a public binary reveals nothing.

## Consequences
- C-01 (trust flow) shows the consent prompt when `locate` returns `None`, then starts the
  session with consent (or calls `Session::grant_download_consent`).
- C-08/F-02: the doctor can call `verify_file`; third-party notices include ureq, rustls,
  ring, native-tls, sha2 and their dependencies (all on the allowlist; `cargo deny` passes).
- Changing the pin (ADR 0050 process) needs no code change here.

## How to overrule
Switching TLS backends is a `Cargo.toml` change plus `provision::tls_config`. Re-hashing on
start is one call to `verify_file` in `locate`.
