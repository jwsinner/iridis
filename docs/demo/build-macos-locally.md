# Build Iridis on a Mac

The macOS package is built **on a Mac**, with one command
([ADR 0374](../adr/0374-demo-macos-app-bundle.md)). It can't be cross-built on Linux the
way the Windows zip is (ADR 0280): linking needs Apple's SDK, which Apple licenses for
Apple hardware only, and GPUI's Metal shaders need Xcode's compiler
([ADR 0371](../adr/0371-metal-shaders-build-time.md)). On Linux,
`cargo xtask check-macos` type-checks and lints all macOS code instead
([ADR 0373](../adr/0373-check-macos-from-linux.md)).

## Step by step

You need an Apple Silicon Mac with macOS 12 Monterey or later, and about 10 GB free.

**1. Xcode** (for GPUI's Metal shaders, and the C compiler and macOS SDK the build needs).
Install it from the App Store, open it once to accept the licence, then run in Terminal:

```sh
sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer
xcodebuild -downloadComponent MetalToolchain   # Xcode 26 and later; harmless if already there
```

Don't want Xcode? The Command Line Tools are enough (`xcode-select --install`). Then add
`--runtime-shaders` to the build command in step 4. The app then compiles its shaders each
time it starts, so its startup numbers are not the real ones.

**2. Rust** (rustup; the repository pins the exact toolchain and rustup fetches it by
itself):

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
```

**3. Elixir and Erlang/OTP** (to use the language features, tests and Run; the editor works
without them). Either Homebrew:

```sh
brew install elixir        # installs erlang too
```

or your version manager (asdf or mise) as you already use it. Iridis finds Homebrew's
Elixir even when you start it from Finder. With asdf or mise it follows your project's
`.tool-versions` or `mise.toml`. Or skip this step and let Iridis install them (the README in the package
explains **Set Up Elixir…**).

**4. Build** (from a clone of the repository):

```sh
git clone https://github.com/jwsinner/iridis.git && cd iridis
cargo xtask demo macos --smoke
```

The first build downloads crates and takes several minutes. Later builds are faster.
`--smoke` starts the finished app once on the sample project, waits until a file is
visible, quits, and prints the startup times. A window flashes up; that is expected.
The command stops early, with the exact fix, if Xcode, the Metal compiler or the Rust
toolchain is missing.

Among the checks it prints, a line `WARNING privacy: the binary holds this Mac's home
folder or user name` should no longer appear: the build replaces your home folder's path in
the source locations it records, as the Linux and Windows builds do
([ADR 1211](../adr/1211-linux-binary-checks.md)). Please tell us if you see it, with the
example it prints.

The result is in `target/demo/`:

- `Iridis-macos-arm64/Iridis.app`, with `README.md`, `THIRD-PARTY-NOTICES.txt`, `LICENSE`, `NOTICE` and
  `sample_project/` next to it;
- `Iridis-macos-arm64.zip`, the same folder zipped (for another Mac);
- `Iridis-macos-arm64.build.txt`, with the commit and what was checked.

To update later: `git pull && cargo xtask demo macos --smoke`.

Then start it:

```sh
open target/demo/Iridis-macos-arm64/Iridis.app
```

The package's README (`target/demo/Iridis-macos-arm64/README.md`) covers the first run.

## Reference

You need:
- Xcode, with the Metal toolchain (`xcodebuild -downloadComponent MetalToolchain` on
  Xcode 26+). The Command Line Tools alone are enough with `--runtime-shaders`.
- rustup. `rust-toolchain.toml` pins 1.100.1, and rustup installs it on first use. For
  `--arch x86_64` or `universal`, also run `rustup target add x86_64-apple-darwin`.
- A clean working tree (or `--allow-dirty`).

```sh
cargo xtask demo macos --smoke
# → target/demo/Iridis-macos-arm64/{Iridis.app, README.md, THIRD-PARTY-NOTICES.txt, LICENSE, NOTICE, sample_project/}
#   target/demo/Iridis-macos-arm64.zip  (ditto, keeps modes and the signature)
#   target/demo/Iridis-macos-arm64.build.txt
```

| Option | Effect |
|---|---|
| `--arch arm64\|x86_64\|universal` | Default: the Mac's own architecture. `universal` builds both and joins them with `lipo` |
| `--runtime-shaders` | ide-ui feature `macos-runtime-shaders`: no Xcode needed, the shaders compile at every app start (slower startup; `IridisShaders = runtime` in Info.plist) |
| `--smoke` | After packaging, start the app on the sample project (fresh `IRIDIS_DATA_DIR`), wait for `editor.file_visible` (60 s at most), report `ui.first_frame` and `editor.file_visible` |
| `--out <dir>` | Where the package goes (default `target/demo`) |
| `--allow-dirty` | Package uncommitted changes |

### What it does and checks

1. **Refuses a dirty tree**, like `demo windows`.
2. **Prerequisites, in seconds:** `xcode-select -p`; `xcrun --sdk macosx --show-sdk-path`;
   the Rust targets installed; a one-line Metal kernel compiled with the flags GPUI's build
   script uses (`xcrun -sdk macosx metal -mmacosx-version-min=12.0`). Each failure prints
   the exact fix.
3. **Build:** `MACOSX_DEPLOYMENT_TARGET=12.0 cargo build --release --locked -p ide-ui
   --target <triple>` (thin LTO, as `[profile.release]` says).
4. **Binary:** `lipo -archs` as requested; `otool -l` minos 12.0; `otool -L` only
   `/usr/lib` and `/System/Library` (it warns if anything else, such as a Homebrew dylib,
   is linked).
5. **Bundle:** `Iridis.app/Contents/Info.plist` (`dev.iridis.Iridis`, version, minimum
   macOS 12.0, Retina, developer-tools category, `IridisCommit`, `IridisShaders`),
   `MacOS/iridis` (0755), and `Resources/` with `THIRD-PARTY-NOTICES.txt`, `LICENSE` and `NOTICE`. `plutil -lint`
   checks the plist.
6. **Signature:** `codesign --force --sign - --timestamp=none`, then
   `codesign --verify --strict`. That's ad-hoc, which is enough on the Mac that built it.
   Developer ID and notarization are F-01.
7. **Zip** with `ditto -c -k --sequesterRsrc --keepParent`, then the optional smoke run, then
   `.build.txt`.

The plist text, the package layout and the file modes are pure functions in
`xtask/src/demo/macos.rs`, unit-tested on Linux (`cargo test -p xtask macos`).

## On Linux: `cargo xtask check-macos`

```sh
rustup target add aarch64-apple-darwin          # Rust's std only, no Apple SDK
cargo xtask check-macos                         # clippy -D warnings, workspace + all targets,
                                                # then ide-ui with macos-runtime-shaders
cargo xtask check-macos --target x86_64-apple-darwin
```

It writes three small shell scripts to `<target>/check-macos/stub/`, and uses
`<target>/check-macos` as its target directory:
- `cc` writes an empty file at `-o` and reads nothing, so no SDK header is ever touched;
- `ar` writes an empty archive;
- `rustc-wrapper` creates empty `shaders.metallib` / `stitched_shaders.metal` files in
  `gpui_platform_apple`'s `OUT_DIR`. Its build script only works on a macOS host.

`SDKROOT` points at an empty directory, and `MACOSX_DEPLOYMENT_TARGET` is 12.0. `cargo
check` never links, so this type-checks every Rust crate for darwin. It doesn't check
linking, the C code, the shaders, or anything at run time. Status on 2026-12-18: clean on
both targets.

## First-build troubleshooting

None of these could be tried on Linux. Most likely first:

| Symptom | Cause and fix |
|---|---|
| `the Metal shader compiler does not work` (from the xtask), or `cannot execute tool 'metal' due to missing Metal Toolchain` (from cargo) | Only the CLT, or Xcode 26 without its Metal component. Install Xcode, `sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer`, `xcodebuild -downloadComponent MetalToolchain`; or build with `--runtime-shaders` |
| `xcrun: error: invalid active developer path` | No CLT: `xcode-select --install` |
| `You have not agreed to the Xcode license agreements` | `sudo xcodebuild -license accept` |
| `metal: error: … -mmacosx-version-min` or a deployment-target warning | The SDK is older than macOS 12. Update Xcode / the CLT |
| Linker errors naming `-lutil`, `-framework …` | The SDK is broken or mismatched: `xcrun --show-sdk-path` must print an existing `MacOSX*.sdk`. Try `sudo xcode-select --reset` |
| Undefined symbol for `ide_proc::sys::unix::reaper::INIT` at link time | Fixed on main (founder's report, 2026-12-18): Apple's linker moves `__mod_init_func` entries into `__init_offsets` and drops the section, so the static had no address. `start()` now refers to the constructor function `init` instead. `git pull` and rebuild |
| `error[E0463]: can't find crate for std` for x86_64 | `rustup target add x86_64-apple-darwin` (only for `--arch x86_64`/`universal`) |
| `otool -L` warning about a non-system library | Some build script found a Homebrew library (for example via `pkg-config`). Report it: the app would not run on a Mac without that library |
| Smoke run times out | Look at `target/demo/macos-work/smoke-data/logs/iridis.log`. Common causes: no Metal device (a VM without GPU passthrough), a crash at startup (`~/Library/Logs/DiagnosticReports/iridis-*.ips`) |
| App opens but the window is blank or garbled | With `--runtime-shaders`: a shader compile error is in the log. Otherwise: the GPU, the macOS version and a screenshot, please |
| "Iridis is damaged" / "cannot be opened" on another Mac | Quarantine from the download: Privacy & Security → Open Anyway, or `xattr -dr com.apple.quarantine Iridis.app` |
| Status bar says "Elixir not found" when started from Finder | Read the log's "launch environment" line (ADR 0370). If Elixir lives somewhere not listed there (for example the official installer's `~/.elixir-install`), trust the folder: Iridis then asks your login shell. C-14 covers the rest |
| No Expert download | The asset for `macos-aarch64` is `expert_darwin_arm64` (SHA-256 pinned in `capabilities/matrix.toml`). The log has the URL and the error. TLS on macOS uses the system trust store (native-tls) |

## Verifiable only on a Mac

- The release build links (frameworks, `libutil`'s `openpty`), and tree-sitter's C
  compiles with Apple clang.
- GPUI's Metal shaders compile (build time) or compile at startup (`--runtime-shaders`),
  and the window renders. Retina, multiple displays, full screen.
- `codesign --verify` passes, and a Finder double-click opens the app without a Gatekeeper
  prompt.
- The menu bar (Iridis and Edit menus), ⌘Q asking about unsaved files, ⌘H. All palette
  shortcuts work and are labelled ⌘/⇧/⌥/⌃.
- Finder launch: the "launch environment" log line, Homebrew's Elixir found in restricted
  mode, IEx in the CONSOLE handles non-ASCII (`LC_CTYPE`), no login shell started for a
  Homebrew install.
- Process supervision: owned trees killed on stop and on IDE exit (process groups,
  `proc_listallpids`), Expert at background priority while user jobs run
  (`PRIO_DARWIN_BG`), the crash reaper.
- The PTY (IEx): `openpty`, resize, ⌘V paste.
- FSEvents watching: external edits appear in the tree; renames.
- Expert: download (`expert_darwin_arm64`), checksum, exec permission, start, and Burrito's
  extraction on first run.
- Paths: `~/Library/Application Support/Iridis`, `~/Library/Caches/Iridis`. Case-insensitive
  APFS with the trust store and the search filters.
- About / Performance: resident memory. `--smoke`'s `ui.first_frame` and
  `editor.file_visible`: the first macOS numbers for `launch.cold` and `ttw.*`.
