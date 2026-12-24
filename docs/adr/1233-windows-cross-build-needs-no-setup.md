# 1233 — The Linux cross-build of the Windows demo needs only Docker and rustup: shaders committed, image built from a Dockerfile, cargo-xwin in the image

**Status:** accepted. Amends ADR 0280 (it now commits the shaders, its option G). Amended by ADR 1237: the base image, LLVM and the MSVC CRT/SDK are now pinned, and other hosts are refused.
**Date:** 2026-12-24 · **Decided by:** implementing agent for ticket WX-01, under spec §13.0 · **Tickets:** WX-01 · **Related:** ADRs 0280, 0281, 1210, 1211, 1234

## Context
Until now, building the Windows zip on Linux took four manual steps before
`cargo xtask demo windows`: a hand-made Docker image (`iridis-xwin:spike`), `cargo-xwin` in
`~/.cargo/bin`, the `x86_64-pc-windows-msvc` rustup target, and a download of the published
zip to extract GPUI's 16 D3D11 shaders from its exe (`demo shaders --from`). The founder
found this too complicated. The Linux package is one command (`demo linux` builds its own
image from `xtask/docker/linux-package.Dockerfile`). The repo is now public, and most
people who build the zip will do it on Windows (ADR 1234). The Linux path stays for the
lead, and it should need no setup either.

## Research
- **Shaders.** The 16 `.cso` files total 72 KB. They are fxc's output for
  `gpui_renderer_d3d11` 0.3.0's `shaders.hlsl` (Apache-2.0). The demo zip's
  `THIRD-PARTY-NOTICES.txt` already says so under that crate (`xtask/src/notices.rs`).
  ADR 0280 kept them out of git for reviewability. But every build already re-verifies
  them structurally (module, stage, resources, signatures, vertex-pixel link;
  `dxbc.rs`), and any Windows-built exe with this pin reproduces them. A native Windows
  build (ADR 1234) now compares its own fxc output with them on every run.
- **Line endings.** `fixtures/` is `* -text`. A `.gitattributes` in the shader folder
  (`* -text`, `*.cso binary`) keeps a `core.autocrlf=true` checkout from touching
  `SHA256SUMS`, and the build checks the hashes in any case.
- **cargo-xwin.** 0.25.0 (the version used for every demo so far) has a static musl
  release binary on GitHub (3.8 MB tarball, published SHA-256
  `0f09f9df…3016a85`, verified). Installing it in the image means the host needs none.
  `cargo install` in the image would need Rust there too, plus a few minutes of compiling.
  cargo looks up subcommands in `PATH` order (with `$CARGO_HOME/bin` only added when not
  on `PATH`), so putting `/usr/local/bin` first makes the image's copy win over any
  cargo-xwin in the mounted `~/.cargo/bin`.
- **Image recipe.** `docker image history iridis-xwin:spike`: Ubuntu 24.04, `clang-18
  lld-18 llvm-18 ca-certificates build-essential cmake pkg-config vkd3d-compiler`, and
  links for `clang-cl`, `lld-link` and `llvm-lib/rc/ar/dlltool/ranlib`. The Linux
  Dockerfile doesn't pin its base by digest, so this one doesn't either. `curl` is added
  for the cargo-xwin download.
- **Target.** `rustup target list --installed`, run in the repo root, answers for the
  pinned toolchain, and `rustup target add` installs the target there.
- **Worktrees.** A worktree's `.git` points outside the Docker mounts, so ide-ui's build
  script saw no git and embedded `unknown`. `demo linux` already passes `IRIDIS_COMMIT`.

## Alternatives

| Option | 1. Performance | 2. Developer experience | 3. UI polish | Other risks |
|---|---|---|---|---|
| **A. Commit the shaders (checked by `SHA256SUMS` and the table); image from a hashed Dockerfile with cargo-xwin's checksummed release binary; add the rustup target when missing** | Same bytes as fxc `/O3`; no change to the app | One command; the first run builds the image (1–2 min) | Same rendering | 72 KB of binaries in git; one download from GitHub at image build |
| B. Keep downloading the published zip for the shaders | Same | Needs `gh` and a published release; breaks if the release is replaced or removed | Same | The release is the only copy |
| C. `cargo install cargo-xwin` into the target dir on the host | Same | A few minutes of compiling the first time; the host must build it | Same | Its build dependencies move with crates.io |
| D. Install cargo-xwin into `~/.cargo/bin` | Same | Changes the user's machine without asking | Same | Version drift with their own installs |

## Decision
Option A.
- `xtask/assets/d3d11-shaders/gpui_renderer_d3d11-0.3.0/` holds the 16 files, their
  `SHA256SUMS` and a README that gives the source and licence. It is the default for
  `--shaders` and for `demo shaders --out`. `load_shader_dir` checks the sums (CRLF
  tolerated) and then the table.
- `xtask/docker/windows-cross.Dockerfile` is tagged `iridis-windows-cross:<sha256[..12]>`
  and built when missing (`linux::ensure_image_from`, shared with `demo linux`). The
  container's `PATH` has `/usr/local/bin` before `~/.cargo/bin`. `--image` still
  overrides (`iridis-xwin:spike` keeps working: its cargo-xwin then comes from
  `~/.cargo/bin`).
- Before the build, the missing target is added with `rustup target add`, and the
  command prints what it does.
- `--host` checks that `cargo-xwin` is on `PATH` and says what to do if it isn't.
- The build passes `IRIDIS_COMMIT`, as `demo linux` does.
- On a renderer pin change (version or `shaders.hlsl` hash), both builds stop with the
  three steps (dxbc.rs, a Windows build, `demo shaders --from`). The steps are also in
  build-windows-locally.md.

## Reasoning
1. **Performance.** No change to the app: the exe embeds the same fxc bytes as before.
2. **Developer experience.** Docker and rustup are the only prerequisites, as for
   `demo linux`. No download of a previous release is needed, so a fresh clone builds.
   The image is rebuilt only when its Dockerfile changes.
3. **UI polish.** Same shaders, same rendering.

ADR 0280's objection to G was reviewability. It is answered by the checks on every
build and by the native build's comparison. The published exe is no longer the only copy.

## Tests
`demo::tests::the_committed_shaders_are_found_and_verified`,
`checksums_catch_a_changed_missing_or_extra_file_and_accept_crlf`,
`a_renderer_pin_change_says_what_to_do`, `the_cross_build_image_is_tagged_by_its_dockerfile`,
`a_missing_windows_target_is_added_and_a_present_one_left` (a fake `rustup` script logs its
calls; the real target is not removed). On the real build: a clean cross-build with the
image this code built, checked against the published exe (progress entry 2026-12-24, WX-01).

## How to overrule
Delete the asset folder and pass `--shaders-from <exe>` again, or pass `--image
iridis-xwin:spike` to use the old image.
