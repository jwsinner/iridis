# Build the Windows demo zip

`cargo xtask demo windows` makes `Iridis-demo-windows-x86_64.zip`: `iridis.exe`, `README.md`
(this folder's `README-windows.md`, CRLF), `THIRD-PARTY-NOTICES.txt` from `cargo xtask notices`
([ADR 0281](../adr/0281-third-party-notices-xtask.md)), Iridis' own `LICENSE` and `NOTICE`
([ADR 1432](../adr/1432-the-packages-carry-iridis-licence.md)) and `sample_project/`
(`fixtures/library`). It is the same command on Windows and on Linux. On Windows it builds
natively ([ADR 1234](../adr/1234-demo-windows-builds-natively-on-windows.md)). On Linux it
cross-builds in Docker ([ADR 0280](../adr/0280-local-windows-demo-cross-build.md),
[ADR 1233](../adr/1233-windows-cross-build-needs-no-setup.md)). No GitHub Actions are involved.

## Build on Windows

### You need

- Windows 10 or 11 on an x64 PC, with [Git for Windows](https://git-scm.com/download/win).
  An ARM64 PC works too: see "ARM64 PCs" below.
- [rustup](https://rustup.rs) (`rustup-init.exe`, default options). The pinned Rust version
  comes from `rust-toolchain.toml` and installs itself on the first `cargo` command. Its
  host must be MSVC (the default). If you chose the GNU (MinGW) host, the command stops and
  tells you to run `rustup set default-host x86_64-pc-windows-msvc`
  ([ADR 1238](../adr/1238-the-windows-checks-know-preview-gnu-and-arm64.md)).
- Visual Studio Build Tools 2022 (free) with the **Desktop development with C++**
  workload. It brings the MSVC compiler and linker and the Windows SDK, whose `fxc.exe`
  compiles GPUI's shaders. From PowerShell:

  ```powershell
  winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
  ```

  Or download it from <https://visualstudio.microsoft.com/downloads/> (under "Tools for
  Visual Studio"), tick "Desktop development with C++" and install. If you already have
  Visual Studio with C++, you need nothing more (a Preview install counts). rustup's
  installer offers to install the same workload.
- About 6 GB free for the build (the release target folder), plus about 7 GB for the
  Build Tools. A first build compiles about 500 crates; later builds of a new commit
  rebuild only what changed.

You don't need a Developer Command Prompt, Docker, cargo-xwin or any shader files.

### Build

In PowerShell or Command Prompt (a clean checkout of the commit you want):

```powershell
git clone https://github.com/jwsinner/iridis.git
cd iridis
cargo xtask demo windows
```

It first prints what it found:

```
rust: x86_64-pc-windows-msvc standard library installed
MSVC: C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\…\link.exe
Windows SDK: C:\Program Files (x86)\Windows Kits\10\bin\10.0.…\x64\fxc.exe
```

Then it runs `cargo build --release --locked --target x86_64-pc-windows-msvc -p ide-ui`,
checks the exe, and writes:

- `target\demo\Iridis-demo-windows-x86_64.zip`
- `target\demo\Iridis-demo-windows-x86_64.build.txt` (the commit, the zip's SHA-256 and
  the check results)

If something is missing, it stops before building and says what. When the Build Tools
would fix it, it also prints the install command above. Without the Build Tools at all,
`cargo xtask` itself can't link, and Rust says `linker 'link.exe' not found`. The fix is
the same.

### ARM64 PCs

rustup installs the ARM64 Rust toolchain there (`aarch64-pc-windows-msvc`), which builds
the build scripts for ARM64. They need the ARM64 C++ tools as well as the x64 ones. In the
Visual Studio Installer, choose Modify, then Individual components, and tick "MSVC v143 -
VS 2022 C++ ARM64/ARM64EC build tools (Latest)". Or use the x64 toolchain, which Windows
runs emulated: `rustup set default-host x86_64-pc-windows-msvc`. The command checks for
this and says the same.

Options: `--target-dir <dir>` (default `target`), `--out <dir>` (default `target\demo`),
`--reference <exe>` (also compare with another exe, such as the last published one), and
`--allow-dirty` (package uncommitted changes; the zip then matches no commit).

### Notes for Windows checkouts

- `core.autocrlf=true` (Git for Windows' default) is fine. The README gets CRLF either way,
  the sample project is `-text` in git (byte-exact), and the shader files are `-text`.
- Paths with spaces (`C:\Users\First Last\…`) are fine.
- If the build fails with a path that is too long, clone to a short path such as
  `C:\src\iridis`, or enable long paths (`git config --global core.longpaths true`, and
  "Enable Win32 long paths" in Group Policy).
- Privacy: the build maps your user folder, `.cargo`, `.rustup`, the checkout and the target
  folder to neutral names in Rust's paths ([ADR 1211](../adr/1211-linux-binary-checks.md)).
  The check then scans the exe for your user folder and user name (`USERPROFILE`,
  `USERNAME`). If it prints `WARNING privacy`, the exe still holds one (probably a C file's
  path, which MSVC can't remap). Send that line before publishing the zip.

## Cross-build on Linux

### You need

- An x86_64 Linux machine with Docker, and [rustup](https://rustup.rs). Nothing else.
  The command refuses other machines before starting: an ARM64 one (the image's cargo-xwin
  is the x86_64 release binary) and a Mac (its Rust toolchain can't run in a Linux
  container).
- On the first run, the command builds the image `iridis-windows-cross:<hash>` from
  `xtask/docker/windows-cross.Dockerfile`: Ubuntu 24.04 pinned by digest, LLVM 18.1.3
  pinned by version (`clang-cl`, `lld-link`, `llvm-lib`, `llvm-rc`), and cargo-xwin
  0.25.0, checked against its published SHA-256
  ([ADR 1237](../adr/1237-the-cross-build-pins-what-it-downloads.md)). This takes 1–2
  minutes and about 1.2 GB. It adds the `x86_64-pc-windows-msvc` target to the pinned
  toolchain if it is missing (`rustup target add`, printed). cargo-xwin then downloads
  the MSVC CRT 14.44.17.14 and Windows SDK 10.0.26100 libraries into `~/.cache/cargo-xwin`
  (about 1.2 GB, under Microsoft's licence,
  [ADR 0280](../adr/0280-local-windows-demo-cross-build.md)). These are the versions the
  published zip was built with. If that folder already holds other versions, the command
  stops: cargo-xwin would use them as they are. Point `XWIN_CACHE_DIR` at an empty folder,
  or move the old one aside.
- About 6 GB free for the release target folder.

### Build

```sh
cargo xtask demo windows
# → target/demo/Iridis-demo-windows-x86_64.zip (+ .build.txt with commit, sha256, checks)
```

A clean build on the 16-core dev machine took 6 min 10 s. That included building the
image and downloading the CRT/SDK into an empty cache (51 s), with a load average of 4–26
from other work and the crate registry already there. The compile itself took 4 min 17 s. A rebuild of the same commit takes
seconds. GPUI's D3D11 shaders can't be compiled on Linux (`fxc.exe`
runs only on Windows), so the build uses the 16 `.cso` files committed in
`xtask/assets/d3d11-shaders/gpui_renderer_d3d11-0.3.0/`. They were taken from an exe built
on Windows (see the README there), and the command checks them against `SHA256SUMS` and
the shader table before each build.

Options: `--target-dir <dir>` (default `target/xwin`), `--out <dir>`, `--reference <exe>`,
`--allow-dirty`, `--shaders <dir>` (other `.cso` files), `--shaders-from <exe>` (extract
them from this exe first), `--image <name>` (another image with `clang-cl`, `lld-link` and
`llvm-lib`; cargo-xwin then comes from the image or `~/.cargo/bin`), and `--host` (run
`cargo xwin` on this machine without Docker; needs cargo-xwin and LLVM installed). Run
`cargo xtask demo check <exe> [--reference <exe>]` to check an exe on its own.

## When the gpui pin moves

Both builds refuse to run if ide-ui's Windows build no longer uses `gpui_renderer_d3d11`
0.3.0 with the `shaders.hlsl` the shader table was written for. The message lists these
steps:

1. In `xtask/src/demo/dxbc.rs`, set `RENDERER_VERSION` and `SHADERS_HLSL_SHA256` (the SHA-256
   of the new crate's `src/shaders.hlsl`). Update `SPECS` if its modules or resources
   changed.
2. On Windows, run `cargo xtask demo windows --allow-dirty`. fxc compiles the new shaders,
   and the check maps them onto the new table.
3. Run `cargo xtask demo shaders --from target\x86_64-pc-windows-msvc\release\iridis.exe`
   (on Windows, or on Linux with that exe). It writes
   `xtask/assets/d3d11-shaders/gpui_renderer_d3d11-<new version>/`. Move the README.md
   across, delete the old folder and commit.

## What it checks

- **Shaders:** every file is a DXBC model 4.1 release shader from Microsoft's compiler, and is
  the module and stage its name says. The command checks this by its bound resources, its
  signatures and the vertex-to-pixel link. On Linux, the exe must embed exactly the
  committed bytes. On Windows, the shaders the build compiled must map onto the same 16
  names, and any difference from the committed files is a warning.
- **Exe:** PE32+ x86-64, Windows GUI subsystem, no debug CRT DLLs, and the gpui application
  manifest (PerMonitorV2, Common Controls 6). With `--reference`, it also checks for the same
  DLL set, the same manifest and the same shaders, and reports the size ratio.
- **Privacy:** no trace of the home folder or user name, in UTF-8 or UTF-16. On Windows
  the scan also looks for the home folder with `/`, in `file://` URIs, as Git Bash writes
  it (`/c/Users/…`) and as its 8.3 name, in any case. There the user name counts only after
  `\` or before `@` and a machine name
  ([ADR 1236](../adr/1236-check-private-matches-the-user-name-where-it-names-the-account.md)).
  This is a warning.
- **Zip:** reads back to its inputs (CRC-checked). Entries get the commit time, so a given exe
  always zips to the same bytes.

Only Windows can show that the exe starts, creates a D3D11 device and renders. Wine isn't
used.

## Known-good shaders (gpui_renderer_d3d11 0.3.0, fxc 10.1 `/O3`, from demo-latest 5cd3cca)

```
4e167bf4b29b43f14313ff68bc1235591f3adc9f86715c44d88675ba78e15d75  monochrome_sprite_ps.cso
637793909a5a2dd6825b72b580d86e502ec63a15b6d7a36d9a79664e392257e8  monochrome_sprite_vs.cso
d52a2b66a8c2cfad17289865aa8c65003d76fe32879eb6e557ad65517667190a  opaque_quad_ps.cso
1fd22f9436042b8916b38e658c78cc18eaa0ccee5093742659902fe39c4ba752  opaque_quad_vs.cso
12a1012f22b74f2d48e68e74744e5e7672612eb83a61ed6f499192f254e9f249  path_tile_ps.cso
79ff904d312ff73a92d0fc7766e607b9ec86b7d04640b4e166400311e7df2336  path_tile_vs.cso
3bc27e4084e69eab2bdb58b020c5114356f842267afcaa260f0bd1f77ca5a42e  polychrome_sprite_ps.cso
b0875a62ee246383dc0a40f05a846d6e25575ffa7743092a381ccfb7a7973eab  polychrome_sprite_vs.cso
0cc99a25d4e452feaec79258077a7509af22d05526eaeb01ec8ff48164db5c69  quad_ps.cso
abe2bf54dc042b53832f43eb5b15823f3d6da8fd7ebed13c3dc8b6beb4810886  quad_vs.cso
60fbcaa3cd056d1a0c1cafc7e84e778c9c39591114ec9ebd0c2015ecc1a00a8b  shadow_ps.cso
1732c5fd49234042fd72102eaeb77358f73caa82e4bd50ec662eac2ce87e1bba  shadow_vs.cso
46ee84ccad77ecd4162371176c369a83792a091d9134c91ba0c5085008c6cef2  subpixel_sprite_ps.cso
637793909a5a2dd6825b72b580d86e502ec63a15b6d7a36d9a79664e392257e8  subpixel_sprite_vs.cso
3dcd52dfd7758da76d6e09427e884307a30d224958e72162d1f2fefdde5f169d  underline_ps.cso
c6af2a765d6b4865424043d862245194369b580afbdf92bf3e9673307dfd7d61  underline_vs.cso
```

`subpixel_sprite_vs` and `monochrome_sprite_vs` are the same bytes:
`subpixel_sprite_vertex` calls `monochrome_sprite_vertex`.
