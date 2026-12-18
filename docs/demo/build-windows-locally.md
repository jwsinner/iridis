# Build the Windows demo locally

The Windows demo zip (`Iridis-demo-windows-x86_64.zip`) is built on Linux, with no Windows machine
and no GitHub Actions ([ADR 0280](../adr/0280-local-windows-demo-cross-build.md)). It has the
layout `.github/workflows/demo.yml` used: `iridis.exe`, `README.md` (this folder's
`README-windows.md`, CRLF) and `sample_project/` (`fixtures/library`), plus
`THIRD-PARTY-NOTICES.txt` from `cargo xtask notices` ([ADR 0281](../adr/0281-third-party-notices-xtask.md)).

## You need

- Docker and the `iridis-xwin:spike` image (Ubuntu 24.04 with `clang-18 lld-18 llvm-18`, plus
  `clang-cl`, `lld-link`, `llvm-lib` and `llvm-rc` links). Its recipe is in
  `docs/research/frontend-gpui-windows.md` §1.4.
- On the host: `cargo-xwin` in `~/.cargo/bin`, the `x86_64-pc-windows-msvc` target for the
  pinned toolchain, and the xwin CRT/SDK cache in `~/.cache/cargo-xwin` (1.2 GB, downloaded
  on first use under Microsoft's licence).
- Any Windows-built `iridis.exe` with the current gpui pin, such as the last published demo or
  a zip this command made. It provides GPUI's D3D11 shader bytecode, because `fxc.exe` only
  runs on Windows.
- About 3 GB free: the release target directory is 2.7 GB. A clean build took 2 min 11 s on
  the 16-core dev machine with the registry already downloaded.

## Build

```sh
# 1. Once per gpui pin: take the 16 .cso files out of a Windows-built exe.
mkdir -p /tmp/demo-ref && gh release download demo-latest -R jwsinner/iridis -p '*.zip' -D /tmp/demo-ref
unzip -o /tmp/demo-ref/Iridis-demo-windows-x86_64.zip iridis.exe -d /tmp/demo-ref
cargo xtask demo shaders --from /tmp/demo-ref/iridis.exe

# 2. For any commit (clean working tree): cross-build, check, package.
cargo xtask demo windows --reference /tmp/demo-ref/iridis.exe
# → target/demo/Iridis-demo-windows-x86_64.zip (+ .build.txt with commit, sha256, checks)
```

Options: `--shaders <dir>`, `--target-dir <dir>` (default `target/xwin`), `--out <dir>`,
`--image <name>`, `--host` (run `cargo xwin` without Docker), `--allow-dirty`. Run
`cargo xtask demo check <exe> --reference <exe>` to check an exe on its own.

`demo windows` refuses to run if ide-ui's Windows build no longer uses
`gpui_renderer_d3d11` 0.3.0 with the `shaders.hlsl` the mapping was written for. In that case,
compile the 16 files once with fxc on Windows (research doc §1.4), and update the table in
`xtask/src/demo/dxbc.rs`.

## What it checks

- **Shaders:** every file is a DXBC model 4.1 release shader from Microsoft's compiler, and is
  the module and stage its name says. The command checks this by its bound resources, its
  signatures and the vertex-to-pixel link. The exe it built embeds exactly these bytes.
- **Exe:** PE32+ x86-64, Windows GUI subsystem, no debug CRT DLLs, and the gpui application
  manifest (PerMonitorV2, Common Controls 6). With `--reference`, it also checks for the same
  DLL set, the same manifest and the same shaders, and reports the size ratio.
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
