# GPUI D3D11 shaders for the Linux cross-build

These 16 `.cso` files are the D3D11 shader bytecode of `gpui_renderer_d3d11` 0.3.0. They were
compiled by Microsoft's `fxc.exe` (10.1, `/O3`, models `vs_4_1` and `ps_4_1`) from that crate's
`src/shaders.hlsl`, which is part of GPUI and licensed under Apache-2.0. The demo zip's
`THIRD-PARTY-NOTICES.txt` already covers them under `gpui_renderer_d3d11` (see
`xtask/src/notices.rs`).

Only the Linux cross-build (`cargo xtask demo windows` on Linux) uses them: `fxc.exe` runs
only on Windows, and gpui's build script takes precompiled files from `GPUI_SHADERS_DIR`.
A build on Windows compiles the shaders itself and compares its result with these files.

They were taken from the `demo-latest` exe built on Windows from 5cd3cca, with
`cargo xtask demo shaders --from iridis.exe`. `SHA256SUMS` lists their hashes. Each build
checks the hashes, that every file is a DXBC shader for the module and stage its name says,
and that the exe embeds exactly these bytes (ADRs 0280 and 1233).

When the gpui pin moves to another `gpui_renderer_d3d11`, `demo windows` stops and prints
the steps: update the table in `xtask/src/demo/dxbc.rs`, then make a new folder named after
the new version with `cargo xtask demo shaders --from <iridis.exe built on Windows>`.
